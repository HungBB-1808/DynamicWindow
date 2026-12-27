//! Cửa sổ thông báo do ứng dụng tự vẽ, không đi qua Windows: của Zalo, và của trình duyệt khi
//! Windows không nhận thông báo của nó. Không hỏi đều đặn: Windows báo khi có cửa sổ vừa hiện,
//! chỉ khi đó mới đọc, và chỉ đọc đúng loại cửa sổ này.
use crate::apps::{self, Icon};
use crate::chat::{below, ident, part, tidy, words, BROWSERS};
use crate::face;
use std::cell::RefCell;
use std::collections::HashMap;
use std::time::{Duration, Instant};
use windows::core::{w, BSTR, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::*;

thread_local! { static NEW: RefCell<Vec<isize>> = const { RefCell::new(Vec::new()) }; }

/// Mọi cửa sổ của trình duyệt và Zalo đều thuộc lớp này.
const CLASS: PCWSTR = w!("Chrome_WidgetWin_1");
/// Tên cửa sổ Zalo giả khi chạy thử.
const FAKE: &str = "DW Zalo Bao";

unsafe extern "system" fn shown(_: HWINEVENTHOOK, _: u32, h: HWND, object: i32, _: i32, _: u32, _: u32) {
    if object != OBJID_WINDOW.0 || h.is_invalid() { return; }
    let mut b = [0u16; 32];
    let n = GetClassNameW(h, &mut b).max(0) as usize;
    if b[..n] != *CLASS.as_wide() { return; }
    NEW.with_borrow_mut(|v| if !v.contains(&(h.0 as isize)) { v.push(h.0 as isize); });
}

#[derive(PartialEq, Clone, Debug)]
pub struct Words { pub who: String, pub text: String }

pub struct Note {
    /// Tên miền của trang; None là Zalo.
    pub site: Option<String>,
    pub exe: String,
    pub words: Words,
    pub face: Option<Icon>,
}

/// Khi nào thì chữ đọc được là một tin mới. Cửa sổ của Zalo được dùng lại cho mọi tin, và phần
/// trợ năng có thể còn giữ chữ của tin trước trong chốc lát.
#[derive(Default)]
struct Fresh { shown: Option<Instant>, last: Option<Words>, maybe: Option<Words> }

impl Fresh {
    fn take(&mut self, now: Words, at: Instant) -> Option<Words> {
        // Đọc hai lần giống nhau mới tin.
        if self.maybe.replace(now.clone()).as_ref() != Some(&now) { return None; }
        // Vẫn là chữ cũ: chỉ là tin mới nếu cửa sổ vừa hiện lại và chữ không đổi sau một lúc.
        if self.last.as_ref() == Some(&now) && self.shown.is_none_or(|t| at < t + Duration::from_millis(900)) { return None; }
        self.shown = None;
        self.last = Some(now.clone());
        Some(now)
    }
}

struct Open { exe: String, fresh: Fresh, tries: u32 }

pub struct Popups {
    hook: HWINEVENTHOOK,
    uia: Option<IUIAutomation>,
    open: HashMap<isize, Open>,
    /// Tin cuối của những cửa sổ đang ẩn nhưng sẽ được dùng lại.
    last: HashMap<isize, Words>,
    test: bool,
}

impl Popups {
    /// Luồng gọi hàm này phải nhận tin nhắn của Windows.
    pub fn new(test: bool) -> Self {
        let hook = unsafe { SetWinEventHook(EVENT_OBJECT_SHOW, EVENT_OBJECT_SHOW, None, Some(shown), 0, 0, WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS) };
        Self { hook, uia: None, open: HashMap::new(), last: HashMap::new(), test }
    }

    /// Bao lâu nữa cần gọi `poll`; None là chờ tới khi có cửa sổ hiện ra.
    pub fn next(&self) -> Option<Duration> {
        if self.open.is_empty() { return None; }
        let quick = self.open.values().any(|o| o.fresh.shown.is_some());
        Some(Duration::from_millis(if quick { 150 } else { 400 }))
    }

    pub fn poll(&mut self) -> Vec<Note> {
        for h in NEW.take() {
            // Bộ nhớ của các cửa sổ đã huỷ.
            self.last.retain(|h, _| unsafe { IsWindow(Some(HWND(*h as _))) }.as_bool());
            let Some(exe) = notice(HWND(h as _), self.test) else { continue };
            let fresh = Fresh { shown: Some(Instant::now()), last: self.last.remove(&h), maybe: None };
            self.open.insert(h, Open { exe, fresh, tries: 0 });
        }
        if self.open.is_empty() { return Vec::new(); }
        if self.uia.is_none() {
            self.uia = unsafe { CoCreateInstance::<_, IUIAutomation>(&CUIAutomation8, None, CLSCTX_INPROC_SERVER) }.ok();
            if let Some(u) = self.uia.as_ref().and_then(|u| windows::core::Interface::cast::<IUIAutomation2>(u).ok()) {
                unsafe { let _ = (u.SetConnectionTimeout(1000), u.SetTransactionTimeout(1500)); }
            }
        }
        let Some(uia) = &self.uia else { return Vec::new() };
        let mut out = Vec::new();
        let last = &mut self.last;
        self.open.retain(|h, o| {
            let hwnd = HWND(*h as _);
            if !unsafe { IsWindowVisible(hwnd) }.as_bool() {
                if let Some(w) = o.fresh.last.take() { last.insert(*h, w); }
                return false;
            }
            o.tries += 1;
            let zalo = is_zalo(&o.exe, hwnd, self.test);
            let Some((site, words, pic)) = (if zalo { zalo_words(uia, hwnd) } else { web_words(uia, hwnd) }) else { return o.tries < 60 };
            if let Some(words) = o.fresh.take(words, Instant::now()) {
                // Ảnh tải chậm hơn chữ một chút.
                let mut face = None;
                for _ in 0..if pic.is_some() { 4 } else { 0 } {
                    face = pic.as_ref().and_then(|r| face::shot(hwnd)?.cut(r));
                    if face.is_some() { break; }
                    std::thread::sleep(Duration::from_millis(120));
                }
                out.push(Note { site, exe: o.exe.clone(), words, face });
            }
            true
        });
        out
    }
}

impl Drop for Popups { fn drop(&mut self) { unsafe { let _ = UnhookWinEvent(self.hook); } } }

fn is_zalo(exe: &str, h: HWND, test: bool) -> bool { if test { apps::title(h).contains(FAKE) } else { exe.ends_with("\\zalo.exe") } }

/// File chạy của cửa sổ này nếu nó trông giống một thông báo.
fn notice(h: HWND, test: bool) -> Option<String> {
    unsafe {
        if !IsWindowVisible(h).as_bool() { return None; }
        let mut r = RECT::default();
        GetWindowRect(h, &mut r).ok()?;
        let k = GetDpiForWindow(h).max(96) as f32 / 96.0;
        let (w, t) = ((r.right - r.left) as f32 / k, (r.bottom - r.top) as f32 / k);
        if test && apps::title(h).contains(FAKE) { return Some(apps::exe(h)); }
        // Zalo: 352x82, hoặc cỡ tự chọn cho lời nhắc. Trình duyệt: luôn rộng 360.
        if !(300.0..380.0).contains(&w) || !(50.0..460.0).contains(&t) { return None; }
        let exe = apps::exe(h);
        let web = (w - 360.0).abs() < 3.0 && WINDOW_EX_STYLE(GetWindowLongW(h, GWL_EXSTYLE) as u32).contains(WS_EX_NOACTIVATE)
            && BROWSERS.iter().any(|b| exe.rsplit('\\').next() == Some(b));
        (web || is_zalo(&exe, h, test)).then_some(exe)
    }
}

type Read = (Option<String>, Words, Option<RECT>);

fn zalo_words(uia: &IUIAutomation, h: HWND) -> Option<Read> {
    let all = part(uia, &unsafe { uia.ElementFromHandle(h) }.ok()?, "zbg")?;
    let find = |id: &str| below(&all, 4, &|e| ident(e) == id).into_iter().next();
    let say = |id: &str| find(id).map(|e| tidy(&words(&e))).unwrap_or_default();
    let who = say("zname");
    let pic = find("zavatar").and_then(|e| unsafe { e.CachedBoundingRectangle() }.ok());
    (!who.is_empty()).then(|| (None, Words { who, text: say("zbody") }, pic))
}

fn web_words(uia: &IUIAutomation, h: HWND) -> Option<Read> {
    unsafe {
        let root = uia.ElementFromHandle(h).ok()?;
        let name = |class: &str| {
            let c = uia.CreatePropertyCondition(UIA_ClassNamePropertyId, &VARIANT::from(BSTR::from(class))).ok()?;
            Some(root.FindFirst(TreeScope_Descendants, &c).ok()?.CurrentName().ok()?.to_string())
        };
        // Dòng tên miền do trình duyệt ghi, trang không sửa được.
        let site = name("NotificationHeaderView")?;
        let all = name("NotificationView")?;
        let (who, text) = all.split_once('\n').unwrap_or((&all, ""));
        Some((Some(site), Words { who: tidy(who), text: tidy(text) }, None)).filter(|r| !r.1.who.is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_message_is_told_once_even_when_the_window_is_reused() {
        let w = |t: &str| Words { who: "Mẹ".into(), text: t.into() };
        let t0 = Instant::now();
        let at = |ms| t0 + Duration::from_millis(ms);
        let mut f = Fresh { shown: Some(t0), ..Default::default() };
        assert_eq!(f.take(w("a"), at(0)), None);
        assert_eq!(f.take(w("a"), at(150)), Some(w("a")));
        for i in 1..9 { assert_eq!(f.take(w("a"), at(150 + i * 400)), None); }
        // Tin thứ hai tới khi cửa sổ vẫn đang hiện.
        assert_eq!((f.take(w("b"), at(4000)), f.take(w("b"), at(4400))), (None, Some(w("b"))));
        // Hiện lại: lúc đầu còn chữ cũ, rồi mới tới chữ mới.
        let mut f = Fresh { shown: Some(at(9000)), last: Some(w("b")), maybe: None };
        for i in 0..3 { assert_eq!(f.take(w("b"), at(9000 + i * 150)), None); }
        assert_eq!((f.take(w("c"), at(9450)), f.take(w("c"), at(9600))), (None, Some(w("c"))));
        // Nhắn lại đúng chữ cũ vẫn là một tin.
        let mut f = Fresh { shown: Some(at(20000)), last: Some(w("c")), maybe: None };
        let n = (0..20).filter(|i| f.take(w("c"), at(20000 + i * 150)).is_some()).count();
        assert_eq!(n, 1);
    }
}
