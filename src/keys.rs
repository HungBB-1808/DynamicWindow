//! Windows + phím cách đi lần lượt qua mọi ngôn ngữ gõ, và phím Windows bấm một mình mở bảng ứng dụng.
//!
//! Windows xếp ngôn ngữ theo lần dùng gần nhất, nên bấm từng cái một chỉ qua lại giữa hai thứ vừa dùng,
//! thứ ba không bao giờ tới lượt. Cả hai thứ này Windows giữ riêng, chỉ còn cách đứng chặn trước nó. Phần
//! này chỉ xét phím cách lúc phím Windows đang được giữ (khi máy có từ ba cách gõ), và nhớ đúng một điều:
//! trong lúc giữ phím Windows có bấm thêm gì không. Không ghi lại phím nào. Tổ hợp khác đi thẳng tới Windows.
use crate::log;
use std::cell::Cell;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

/// Dấu trên phím giả của chính mình.
const OURS: usize = 0x4457_4B31;
/// Phím không mang nghĩa gì.
const DUMMY: VIRTUAL_KEY = VIRTUAL_KEY(0xE8);
/// Giữ phím thì bàn phím lặp lại trong khoảng này. Lâu hơn nghĩa là đã lỡ mất lúc nhả phím.
const REPEAT: Duration = Duration::from_millis(1100);

#[derive(Clone, Copy, PartialEq, Debug)]
enum Do { Pass, Eat, Turn }

/// `eaten`: lần cuối nuốt phím cách, nếu nó còn chưa được nhả.
fn decide(eaten: &mut Option<Instant>, down: bool, win: bool, other: bool, now: Instant) -> Do {
    let held = eaten.is_some_and(|t| now - t < REPEAT);
    if !down { return if eaten.take().is_some() { Do::Eat } else { Do::Pass }; }
    if held || win && !other { *eaten = Some(now); return if held { Do::Eat } else { Do::Turn }; }
    *eaten = None;
    Do::Pass
}

/// Phím Windows đang giữ, lần cuối nó báo xuống, và từ đó tới giờ có gì khác được bấm không.
type Held = Option<(u32, Instant, bool)>;

/// Phím Windows vừa đổi trạng thái. Trả về true khi nó vừa được bấm rồi nhả một mình.
fn alone(held: &mut Held, vk: u32, down: bool, clean: bool, now: Instant) -> bool {
    if down {
        *held = match held.take() {
            // Còn giữ thì bàn phím lặp lại phím cũ. Lâu quá là đã lỡ mất lúc nhả, ví dụ khi khoá máy.
            Some((k, t, a)) if now - t < REPEAT => Some((k, now, a && k == vk)),
            _ => Some((vk, now, clean)),
        };
        return false;
    }
    held.take().is_some_and(|(k, _, a)| a && k == vk && clean)
}

static TURNS: AtomicBool = AtomicBool::new(false);
static STARTS: AtomicBool = AtomicBool::new(false);

/// Đang đón những gì.
pub fn set(turns: bool, starts: bool) { TURNS.store(turns, Relaxed); STARTS.store(starts, Relaxed); }

thread_local! {
    static HELD: Cell<Held> = const { Cell::new(None) };
    static EATEN: Cell<Option<Instant>> = const { Cell::new(None) };
    static TELL: Cell<(isize, u32, u32)> = const { Cell::new((0, 0, 0)) };
}

unsafe extern "system" fn hook(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let k = &*(lp.0 as *const KBDLLHOOKSTRUCT);
    let on = |v: VIRTUAL_KEY| GetAsyncKeyState(v.0 as i32) < 0;
    let mine = code == HC_ACTION as i32 && k.dwExtraInfo != OURS;
    let (down, vk) = (matches!(wp.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN), k.vkCode);
    if mine && (vk == VK_LWIN.0 as u32 || vk == VK_RWIN.0 as u32) {
        // Hỏi cả nút chuột: số lẻ là có bấm từ lần hỏi trước. Phải hỏi đủ ba nút để xoá dấu cũ.
        let mice = [VK_LBUTTON, VK_RBUTTON, VK_MBUTTON].map(|v| GetAsyncKeyState(v.0 as i32));
        let clean = !on(VK_CONTROL) && !on(VK_MENU) && !on(VK_SHIFT) && mice.iter().all(|m| if down { *m >= 0 } else { *m == 0 });
        let mut held = HELD.get();
        let open = alone(&mut held, vk, down, clean, Instant::now());
        HELD.set(held);
        if open && STARTS.load(Relaxed) {
            // Nuốt lần nhả này rồi tự gửi lại, có một phím vô nghĩa đi trước để Windows không mở Start.
            let up = |v, f| INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: v, dwFlags: f, dwExtraInfo: OURS, ..Default::default() } } };
            let v = [up(DUMMY, KEYBD_EVENT_FLAGS(0)), up(DUMMY, KEYEVENTF_KEYUP), up(VIRTUAL_KEY(vk as u16), KEYEVENTF_KEYUP | KEYEVENTF_EXTENDEDKEY)];
            // Không gửi đủ thì để nguyên cho Windows, không để phím Windows bị kẹt.
            if SendInput(&v, std::mem::size_of::<INPUT>() as i32) == v.len() as u32 {
                let (h, _, msg) = TELL.get();
                let _ = PostMessageW(Some(HWND(h as _)), msg, WPARAM(0), LPARAM(0));
                return LRESULT(1);
            }
        }
    } else if mine && down {
        if let Some((w, t, _)) = HELD.get() { HELD.set(Some((w, t, false))); }
    }
    if mine && vk == VK_SPACE.0 as u32 && (TURNS.load(Relaxed) || EATEN.get().is_some()) {
        let mut eaten = EATEN.get();
        let act = decide(&mut eaten, down, on(VK_LWIN) || on(VK_RWIN), on(VK_CONTROL) || on(VK_MENU), Instant::now());
        EATEN.set(eaten);
        if act == Do::Turn {
            // Windows không thấy phím cách nên sẽ tưởng phím Windows được bấm một mình và mở Start:
            // gửi một phím không mang nghĩa gì để nó thôi.
            let key = |f| INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: DUMMY, dwFlags: f, dwExtraInfo: OURS, ..Default::default() } } };
            SendInput(&[key(KEYBD_EVENT_FLAGS(0)), key(KEYEVENTF_KEYUP)], std::mem::size_of::<INPUT>() as i32);
            let (h, msg, _) = TELL.get();
            let _ = PostMessageW(Some(HWND(h as _)), msg, WPARAM(on(VK_SHIFT) as usize), LPARAM(0));
        }
        if act != Do::Pass { return LRESULT(1); }
    }
    CallNextHookEx(None, code, wp, lp)
}

/// Đang chặn cho tới khi bỏ đi.
pub struct Keys(u32);

impl Keys {
    /// Windows + phím cách thì `hwnd` nhận `turn`, wParam khác 0 là đi ngược. Phím Windows một mình thì nhận `open`.
    pub fn start(hwnd: HWND, turn: u32, open: u32) -> Option<Self> {
        let (tell, id) = channel();
        let h = hwnd.0 as isize;
        // Luồng riêng, vì mọi phím trên máy đều đi qua đây: không được để nó chờ việc vẽ.
        std::thread::Builder::new().stack_size(64 << 10).spawn(move || unsafe {
            TELL.set((h, turn, open));
            let inst = GetModuleHandleW(None).ok().map(|m| m.into());
            let hook = match SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook), inst, 0) {
                Ok(k) => k,
                Err(e) => { log::line(&format!("Không đón được phím Windows: {e}")); return; }
            };
            let mut m = MSG::default();
            let _ = PeekMessageW(&mut m, None, 0, 0, PM_NOREMOVE);
            let _ = tell.send(GetCurrentThreadId());
            while GetMessageW(&mut m, None, 0, 0).0 > 0 { DispatchMessageW(&m); }
            let _ = UnhookWindowsHookEx(hook);
        }).ok()?;
        id.recv().ok().map(Self)
    }
}

impl Drop for Keys { fn drop(&mut self) { unsafe { let _ = PostThreadMessageW(self.0, WM_QUIT, WPARAM(0), LPARAM(0)); } } }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_space_with_the_windows_key_is_taken() {
        let (mut e, t) = (None, Instant::now());
        assert_eq!((decide(&mut e, true, false, false, t), decide(&mut e, false, false, false, t)), (Do::Pass, Do::Pass));
        assert_eq!(decide(&mut e, true, true, true, t), Do::Pass);
        assert_eq!(decide(&mut e, true, true, false, t), Do::Turn);
        // Giữ phím không đổi thêm, kể cả khi phím Windows đã nhả trước.
        assert_eq!(decide(&mut e, true, true, false, t + REPEAT / 2), Do::Eat);
        assert_eq!(decide(&mut e, true, false, false, t + REPEAT), Do::Eat);
        assert_eq!((decide(&mut e, false, false, false, t + REPEAT), e), (Do::Eat, None));
    }

    #[test]
    fn the_windows_key_counts_only_when_pressed_alone() {
        let (mut h, t, ms) = (None, Instant::now(), Duration::from_millis);
        assert!(!alone(&mut h, 91, true, true, t) && alone(&mut h, 91, false, true, t + ms(80)));
        // Giữ lâu, bàn phím lặp lại.
        for i in 0..5 { alone(&mut h, 91, true, true, t + ms(500 * i)); }
        assert!(alone(&mut h, 91, false, true, t + ms(2100)));
        // Có phím khác, có phím Ctrl từ đầu, hay phím Windows bên kia.
        alone(&mut h, 91, true, true, t);
        h = h.map(|(k, t, _)| (k, t, false));
        assert!(!alone(&mut h, 91, false, true, t));
        alone(&mut h, 91, true, false, t);
        assert!(!alone(&mut h, 91, false, true, t));
        alone(&mut h, 91, true, true, t);
        alone(&mut h, 92, true, true, t);
        assert!(!alone(&mut h, 92, false, true, t) && !alone(&mut h, 91, false, true, t));
        // Khoá máy bằng Windows + L thì không thấy lúc nhả; lần bấm sau vẫn phải ăn.
        h = Some((91, t, false));
        alone(&mut h, 91, true, true, t + REPEAT);
        assert!(alone(&mut h, 91, false, true, t + REPEAT));
    }

    #[test]
    fn a_lost_key_up_does_not_swallow_later_spaces() {
        let (mut e, t) = (None, Instant::now());
        decide(&mut e, true, true, false, t);
        assert_eq!(decide(&mut e, true, false, false, t + REPEAT * 2), Do::Pass);
        assert_eq!(decide(&mut e, false, false, false, t + REPEAT * 2), Do::Pass);
    }
}
