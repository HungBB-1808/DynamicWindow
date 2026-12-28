//! Cửa sổ Messenger riêng của đảo: mở bằng chính trình duyệt người dùng đang đăng nhập, khi không có
//! trang tin nhắn nào dùng được mà không làm phiền họ. Cửa sổ vô hình, không có trên taskbar, và
//! được đóng ngay khi xong việc.
use std::cell::RefCell;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use windows::core::{w, BOOL, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use crate::apps;

/// Dấu trên cửa sổ của mình, để tiến trình khác dọn được nếu tiến trình gửi bị tắt ngang.
const MARK: PCWSTR = w!("DynamicWindows.Own");
const STYLE: isize = (WS_EX_LAYERED.0 | WS_EX_TOOLWINDOW.0 | WS_EX_TRANSPARENT.0) as isize;

/// Chờ cửa sổ vẽ xong khung hình đầu rồi mới cho hiện lại.
const SETTLE: Duration = Duration::from_millis(300);
/// Chờ cửa sổ mới khai mã của nó lâu nhất chừng này.
const GIVE_BACK: Duration = Duration::from_millis(900);

#[derive(Default)]
struct Hunt { exe: String, old: Vec<isize>, got: Vec<isize>, shown: Vec<(isize, Instant)> }
thread_local! { static HUNT: RefCell<Hunt> = RefCell::default(); }

pub fn is(h: HWND) -> bool { unsafe { !GetPropW(h, MARK).is_invalid() } }

fn frames() -> Vec<isize> {
    unsafe extern "system" fn each(h: HWND, out: LPARAM) -> BOOL { (*(out.0 as *mut Vec<isize>)).push(h.0 as isize); true.into() }
    let mut v: Vec<isize> = Vec::new();
    unsafe { let _ = EnumWindows(Some(each), LPARAM(&raw mut v as isize)); }
    v
}

/// Che cửa sổ mới của trình duyệt ngay từ lúc vừa được tạo, trước khi nó kịp hiện.
unsafe extern "system" fn born(_: HWINEVENTHOOK, event: u32, h: HWND, object: i32, _: i32, _: u32, _: u32) {
    if object != OBJID_WINDOW.0 || h.is_invalid() { return; }
    HUNT.with_borrow_mut(|k| {
        let id = h.0 as isize;
        if k.old.contains(&id) { return; }
        if k.got.contains(&id) {
            if event == EVENT_OBJECT_SHOW { shown(k, h); }
            return;
        }
        // Bảng chọn, chú thích và cửa sổ con không có khung.
        let framed = GetWindowLongPtrW(h, GWL_STYLE) as u32 & (WS_CAPTION.0 | WS_CHILD.0) == WS_CAPTION.0;
        if !framed || GetWindow(h, GW_OWNER).is_ok() || apps::exe(h) != k.exe { return; }
        if SetPropW(h, MARK, Some(HANDLE(1 as _))).is_err() { return; }
        SetWindowLongPtrW(h, GWL_EXSTYLE, GetWindowLongPtrW(h, GWL_EXSTYLE) | STYLE);
        let _ = SetLayeredWindowAttributes(h, COLORREF(0), 0, LWA_ALPHA);
        k.got.push(id);
        if event == EVENT_OBJECT_SHOW { shown(k, h); }
    });
}

/// Không phải cửa sổ của mình: trả lại nguyên vẹn.
/// Khung hình đầu tiên vẫn lên màn hình dù cửa sổ đã trong suốt, nên ẩn hẳn cho tới khi nó vẽ xong.
unsafe fn shown(k: &mut Hunt, h: HWND) {
    let id = h.0 as isize;
    if k.shown.iter().any(|s| s.0 == id) { return; }
    k.shown.push((id, Instant::now()));
    let _ = ShowWindow(h, SW_HIDE);
}

fn forget(id: isize) { HUNT.with_borrow_mut(|k| { k.got.retain(|g| *g != id); k.shown.retain(|s| s.0 != id); k.old.push(id); }) }

unsafe fn give_back(h: HWND) {
    let _ = SetLayeredWindowAttributes(h, COLORREF(0), 255, LWA_ALPHA);
    let _ = ShowWindow(h, SW_HIDE);
    SetWindowLongPtrW(h, GWL_EXSTYLE, GetWindowLongPtrW(h, GWL_EXSTYLE) & !STYLE);
    let _ = RemovePropW(h, MARK);
    let _ = SetWindowPos(h, Some(HWND_NOTOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE);
    let _ = ShowWindow(h, SW_SHOW);
}

pub struct Own(pub HWND);

impl Own {
    /// Mở `https://site/path` và chờ tới khi trang sẵn sàng; `ready` trả về None là thôi không chờ nữa. `profile` chỉ dùng khi chạy thử, để
    /// không bao giờ mở trang giả trong trình duyệt thật.
    pub fn open(exe: &str, url: &str, profile: Option<&str>, ready: impl Fn(HWND) -> Option<bool>) -> Option<Self> {
        // Trình duyệt ghi địa chỉ của trang vào mã của cửa sổ kiểu ứng dụng.
        let site = url.split("://").nth(1)?.split(['/', ':']).next()?.to_lowercase();
        let mut run = Command::new(exe);
        if let Some(p) = profile { run.arg(format!("--user-data-dir={p}")); }
        run.arg(format!("--app={url}")).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        unsafe {
            let before = GetForegroundWindow();
            HUNT.set(Hunt { exe: exe.into(), old: frames(), ..Default::default() });
            let hook = SetWinEventHook(EVENT_OBJECT_CREATE, EVENT_OBJECT_SHOW, None, Some(born), 0, 0, WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS);
            let ran = !hook.is_invalid() && run.spawn().is_ok();
            let (end, mut asked) = (Instant::now() + Duration::from_secs(20), Instant::now());
            let (mut mine, mut placed, mut hit): (Option<HWND>, bool, bool) = (None, false, false);
            while ran && !hit && Instant::now() < end {
                MsgWaitForMultipleObjectsEx(None, 10, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
                let mut m = MSG::default();
                while PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() { DispatchMessageW(&m); }
                let seen = HUNT.with_borrow(|k| k.shown.clone());
                for (id, since) in &seen {
                    let h = HWND(*id as _);
                    if mine == Some(h) { continue; }
                    if mine.is_none() && apps::code(h).is_some_and(|c| c.to_lowercase().contains(&site)) { mine = Some(h); continue; }
                    // Cửa sổ người dùng tự mở đúng lúc này: trả lại. Máy bận thì mã tới chậm hơn cửa sổ,
                    // trả vội là cửa sổ riêng hiện ra trước mặt người dùng.
                    if since.elapsed() > GIVE_BACK { forget(*id); give_back(h); }
                }
                let Some(h) = mine else { continue };
                if !IsWindow(Some(h)).as_bool() { break; }
                // Cửa sổ mới giành bàn phím: trả lại ngay.
                if GetForegroundWindow() == h && !before.is_invalid() { focus_back(before); }
                if !placed {
                    if seen.iter().any(|s| s.0 == h.0 as isize && s.1.elapsed() < SETTLE) { continue; }
                    place(h);
                    placed = true;
                }
                if asked.elapsed() < Duration::from_millis(150) { continue; }
                let Some(r) = ready(h) else { break };
                hit = r;
                asked = Instant::now();
            }
            let _ = UnhookWinEvent(hook);
            for id in HUNT.take().got { if mine != Some(HWND(id as _)) { give_back(HWND(id as _)); } }
            // Trang không tải được thì đóng, không để nó hiện ra trước mặt người dùng.
            mine.map(Own).filter(|_| hit)
        }
    }
    pub fn alive(&self) -> bool { unsafe { IsWindow(Some(self.0)).as_bool() } }
}

impl Drop for Own { fn drop(&mut self) { unsafe { let _ = PostMessageW(Some(self.0), WM_CLOSE, WPARAM(0), LPARAM(0)); } } }

/// Đóng những cửa sổ riêng còn sót lại.
pub fn close_all() { for id in frames() { let h = HWND(id as _); if is(h) { drop(Own(h)); } } }

/// Đủ rộng để trang hiện cả danh sách tên, và nằm trên cùng: bị che thì trang ngừng cập nhật.
unsafe fn place(h: HWND) {
    let mut a = RECT::default();
    let _ = SystemParametersInfoW(SPI_GETWORKAREA, 0, Some((&raw mut a).cast()), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0));
    let (w, t) = (a.right - a.left, a.bottom - a.top);
    let _ = SetWindowPos(h, Some(HWND_TOPMOST), a.left + w / 10, a.top + t / 10, w * 8 / 10, t * 8 / 10, SWP_NOACTIVATE | SWP_SHOWWINDOW);
    NotifyWinEvent(EVENT_SYSTEM_MINIMIZEEND, h, OBJID_WINDOW.0, 0);
}

/// Người dùng vừa gõ phím thì Windows chỉ cho đổi cửa sổ sau một sự kiện của chính mình: gửi một
/// cử động chuột bằng không.
pub unsafe fn focus_back(to: HWND) {
    SendInput(&[INPUT { r#type: INPUT_MOUSE, ..Default::default() }], size_of::<INPUT>() as i32);
    let _ = SetForegroundWindow(to);
}
