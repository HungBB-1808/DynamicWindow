//! Các thông báo đang chờ của mọi ứng dụng, và phép tính cho lịch tháng. Luồng đọc thông báo chỉ
//! sống khi bảng đang mở.
use crate::answer::{self, Way};
use crate::{log, origin};
use std::collections::HashMap;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::time::Duration;
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
use windows::Win32::System::SystemInformation::{GetLocalTime, GetSystemTimeAsFileTime};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
use windows::UI::Notifications::Management::{UserNotificationListener, UserNotificationListenerAccessStatus};
use windows::UI::Notifications::{KnownNotificationBindings, NotificationKinds, UserNotification};

/// Windows không báo thay đổi cho ứng dụng thường, nên phải đọc lại đều đặn khi bảng đang mở.
const EVERY: Duration = Duration::from_secs(2);

/// Lúc gửi của thông báo mới nhất, do luồng nhận tin ghi lại; để biết khi nào chuông có gì mới.
pub static NEWEST: AtomicI64 = AtomicI64::new(0);

pub fn newest() -> i64 { NEWEST.load(Ordering::Relaxed) }

#[derive(Clone, PartialEq, Debug)]
pub struct Note {
    pub id: u32,
    /// Mã ứng dụng, để lấy biểu tượng và để mở.
    pub app: String,
    /// Địa chỉ trang nếu là thông báo web.
    pub site: Option<String>,
    pub from: String,
    pub title: String,
    pub text: String,
    pub at: i64,
}

#[derive(Clone, PartialEq, Debug, Default)]
pub struct View { pub notes: Vec<Note>, pub looking: bool, pub denied: bool }

enum Ask { Drop(u32), Clear, Open(u32), Close }

pub struct Notes { ask: Sender<Ask>, got: Receiver<Got> }

pub enum Got { View(View), /** Mở theo cách thường: đường dẫn cho Shell. */ Open(String) }

impl Notes {
    pub fn start(hwnd: HWND, msg: u32) -> Self {
        let ((ask, asked), (tell, got)) = (channel(), channel());
        let h = hwnd.0 as isize;
        std::thread::spawn(move || {
            unsafe { let _ = CoInitializeEx(None, COINIT_MULTITHREADED); }
            let send = |g: Got| { let ok = tell.send(g).is_ok(); unsafe { let _ = PostMessageW(Some(HWND(h as _)), msg, WPARAM(0), LPARAM(0)); } ok };
            if std::env::var_os("DW_QUICK").is_some() { pretend(asked, send) } else { work(asked, send) }
        });
        Self { ask, got }
    }
    pub fn drop_one(&self, id: u32) { let _ = self.ask.send(Ask::Drop(id)); }
    pub fn clear(&self) { let _ = self.ask.send(Ask::Clear); }
    pub fn open(&self, id: u32) { let _ = self.ask.send(Ask::Open(id)); }
    pub fn next(&self) -> Option<Got> { self.got.try_recv().ok() }
}

impl Drop for Notes {
    fn drop(&mut self) { let _ = self.ask.send(Ask::Close); }
}

/// Đọc một thông báo, và cách gọi lại ứng dụng khi bấm vào.
fn read(n: &UserNotification) -> Option<(Note, Option<Way>)> {
    let id = n.Id().ok()?;
    let info = n.AppInfo();
    let app = info.as_ref().ok().and_then(|a| a.AppUserModelId().ok()).map(|a| a.to_string()).unwrap_or_default();
    let deep = origin::of(id);
    let app = if app.is_empty() { deep.as_ref().map(|o| o.app.clone()).unwrap_or_default() } else { app };
    let site = deep.as_ref().and_then(|o| o.site.clone()).or_else(|| origin::host(&app));
    let from = site.clone().or_else(|| info.ok().and_then(|a| a.DisplayInfo().ok()).and_then(|d| d.DisplayName().ok()).map(|s| s.to_string())).unwrap_or_default();
    let all = n.Notification().and_then(|n| n.Visual()).and_then(|v| v.GetBinding(&KnownNotificationBindings::ToastGeneric()?)).and_then(|b| b.GetTextElements()).ok()?;
    let mut lines = all.into_iter().filter_map(|t| t.Text().ok()).map(|s| s.to_string().split_whitespace().collect::<Vec<_>>().join(" ")).filter(|s| !s.is_empty());
    let title = lines.next()?;
    let text = lines.collect::<Vec<_>>().join(" ");
    let way = deep.and_then(|o| answer::way(&o.app, o.acts));
    Some((Note { id, app, site, from, title, text, at: n.CreationTime().map_or(0, |t| t.UniversalTime) }, way))
}

fn work(asked: Receiver<Ask>, send: impl Fn(Got) -> bool) {
    let access = UserNotificationListener::Current().and_then(|l| Ok((l.RequestAccessAsync()?.join()?, l)));
    let Ok((UserNotificationListenerAccessStatus::Allowed, l)) = access else { send(Got::View(View { denied: true, ..Default::default() })); return };
    // Mỗi thông báo chỉ phải đọc kỹ một lần.
    let mut known: HashMap<u32, Option<(Note, Option<Way>)>> = HashMap::new();
    let mut last = None;
    loop {
        match l.GetNotificationsAsync(NotificationKinds::Toast).and_then(|o| o.join()) {
            Ok(all) => {
                let ids: Vec<u32> = all.into_iter().filter_map(|n| { let id = n.Id().ok()?; known.entry(id).or_insert_with(|| read(&n)); Some(id) }).collect();
                known.retain(|id, _| ids.contains(id));
            }
            Err(e) => log::line(&format!("Không đọc được thông báo: {e}")),
        }
        let mut notes: Vec<Note> = known.values().flatten().map(|k| k.0.clone()).collect();
        notes.sort_by_key(|n| std::cmp::Reverse((n.at, n.id)));
        let v = View { notes, ..Default::default() };
        if last.as_ref() != Some(&v) { if !send(Got::View(v.clone())) { return; } last = Some(v); }
        match asked.recv_timeout(EVERY) {
            Ok(Ask::Drop(id)) => { let _ = l.RemoveNotification(id); }
            Ok(Ask::Clear) => if l.ClearNotifications().is_err() { for id in known.keys() { let _ = l.RemoveNotification(*id); } },
            Ok(Ask::Open(id)) => {
                let Some(Some((n, way))) = known.get(&id) else { continue };
                // Ứng dụng tự mở đúng chỗ; không nhận thì mở ứng dụng theo cách thường.
                if !way.as_ref().is_some_and(|w| w.go(None).is_ok()) {
                    let at = n.site.as_ref().map_or(format!("shell:AppsFolder\\{}", n.app), |s| format!("https://{s}/"));
                    if !send(Got::Open(at)) { return; }
                }
                let _ = l.RemoveNotification(id);
            }
            Err(RecvTimeoutError::Timeout) => {}
            Ok(Ask::Close) | Err(_) => return,
        }
    }
}

fn pretend(asked: Receiver<Ask>, send: impl Fn(Got) -> bool) {
    let now = now();
    let note = |id, from: &str, app: &str, title: &str, text: &str, mins: i64| Note { id, app: app.into(), site: None, from: from.into(), title: title.into(), text: text.into(), at: now - mins * 600_000_000 };
    let mut v = View { notes: vec![
        note(1, "Ảnh", "Microsoft.Windows.Photos_8wekyb3d8bbwe!App", "Đã nhập xong 24 ảnh", "Các ảnh nằm trong thư mục Ảnh", 0),
        note(2, "Lịch", "Microsoft.WindowsCalculator_8wekyb3d8bbwe!App", "Họp nhóm thiết kế", "15:00 tới 16:00, phòng họp tầng ba. Nhớ mang theo bản vẽ mới nhất và danh sách việc còn lại của tuần này.", 12),
        note(3, "Cửa hàng", "Microsoft.WindowsStore_8wekyb3d8bbwe!App", "Đã cập nhật 3 ứng dụng", "", 95),
        note(4, "Bảo mật", "Microsoft.SecHealthUI_8wekyb3d8bbwe!SecHealthUI", "Không tìm thấy mối đe doạ nào", "Lần quét gần nhất kiểm tra 41 208 file", 60 * 26),
        note(5, "Ghi chú", "Microsoft.WindowsNotepad_8wekyb3d8bbwe!App", "Nhắc việc", "Gửi báo cáo", 60 * 50),
    ], ..Default::default() };
    if std::env::var("DW_QUICK").is_ok_and(|q| q == "denied") { v = View { denied: true, ..Default::default() }; }
    if !send(Got::View(v.clone())) { return; }
    while let Ok(a) = asked.recv() {
        match a { Ask::Close => return, Ask::Clear => v.notes.clear(), Ask::Drop(id) | Ask::Open(id) => v.notes.retain(|n| n.id != id) }
        if !send(Got::View(v.clone())) { return; }
    }
}

/// Bây giờ, theo cách đếm của Windows.
pub fn now() -> i64 { let t = unsafe { GetSystemTimeAsFileTime() }; ((t.dwHighDateTime as i64) << 32) | t.dwLowDateTime as i64 }

/// Tên tháng tiếng Anh; tháng 12 đứng đầu để tra bằng số dư.
pub const MONTHS: [&str; 12] = ["December", "January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November"];

/// "Vừa xong", "5 phút", "3 giờ", "2 ngày".
pub fn ago(at: i64, now: i64) -> String {
    match (now - at).max(0) / 600_000_000 { 0 => tr!("Vừa xong", "Just now").into(), m @ 1..60 => trf!("{m} phút", "{m} min"), m @ 60..1440 => trf!("{} giờ", "{} hr", m / 60), m => trf!("{} ngày", "{} d", m / 1440) }
}

/// (năm, tháng, ngày) hôm nay.
pub fn today() -> (i32, u32, u32) { let t = unsafe { GetLocalTime() }; (t.wYear as i32, t.wMonth as u32, t.wDay as u32) }

/// Tháng cách tháng này `by` tháng.
pub fn shift(y: i32, m: u32, by: i32) -> (i32, u32) { let n = y * 12 + m as i32 - 1 + by; (n.div_euclid(12), n.rem_euclid(12) as u32 + 1) }

/// (cột của ngày mồng một, với Thứ Hai là 0; số ngày trong tháng).
pub fn month(y: i32, m: u32) -> (u32, u32) {
    let leap = y % 4 == 0 && (y % 100 != 0 || y % 400 == 0);
    let days = match m { 2 => 28 + leap as u32, 4 | 6 | 9 | 11 => 30, _ => 31 };
    // Công thức Sakamoto, 0 là Chủ Nhật.
    let t = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4][m as usize - 1];
    let z = if m < 3 { y - 1 } else { y };
    let sunday = (z + z / 4 - z / 100 + z / 400 + t + 1).rem_euclid(7);
    ((sunday as u32 + 6) % 7, days)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn months_start_on_the_right_day() {
        // 1/12/2026 là Thứ Ba, 1/2/2024 là Thứ Năm (năm nhuận), 1/3/2026 là Chủ Nhật.
        assert_eq!((month(2026, 12), month(2024, 2), month(2026, 3), month(2100, 2).1), ((1, 31), (3, 29), (6, 31), 28));
        assert_eq!((shift(2026, 12, 1), shift(2026, 1, -1), shift(2026, 5, -17)), ((2027, 1), (2025, 12), (2024, 12)));
    }

    #[test]
    fn times_read_naturally() {
        let m = 600_000_000;
        assert_eq!([0, 5 * m, 61 * m, 3000 * m, -m].map(|d| ago(0, d)), ["Vừa xong", "5 phút", "1 giờ", "2 ngày", "Vừa xong"]);
    }

    /// Đếm thông báo thật, không in nội dung. Chỉ chạy khi được gọi tên.
    #[test]
    #[ignore]
    fn sees_notes_here() {
        let n = Notes::start(HWND::default(), 0);
        match n.got.recv_timeout(Duration::from_secs(8)) { Ok(Got::View(v)) => println!("{} thông báo, bị chặn {}, có tên ứng dụng {}", v.notes.len(), v.denied, v.notes.iter().filter(|n| !n.from.is_empty()).count()), _ => panic!() }
    }
}
