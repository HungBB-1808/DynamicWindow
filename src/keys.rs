//! Windows + phím cách đi lần lượt qua mọi ngôn ngữ gõ.
//!
//! Windows xếp ngôn ngữ theo lần dùng gần nhất, nên bấm từng cái một chỉ qua lại giữa hai thứ vừa dùng,
//! thứ ba không bao giờ tới lượt. Tổ hợp này Windows giữ riêng, chỉ còn cách đứng chặn trước nó. Vì vậy
//! phần này chỉ chạy khi máy có từ ba cách gõ trở lên, chỉ nhìn đúng phím cách lúc phím Windows đang
//! được giữ, và không ghi lại phím nào.
use crate::log;
use std::cell::Cell;
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

/// Dấu trên phím giả của chính mình.
const OURS: usize = 0x4457_4B31;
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

thread_local! {
    static EATEN: Cell<Option<Instant>> = const { Cell::new(None) };
    static TELL: Cell<(isize, u32)> = const { Cell::new((0, 0)) };
}

unsafe extern "system" fn hook(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let k = &*(lp.0 as *const KBDLLHOOKSTRUCT);
    if code == HC_ACTION as i32 && k.vkCode == VK_SPACE.0 as u32 && k.dwExtraInfo != OURS {
        let on = |v: VIRTUAL_KEY| GetAsyncKeyState(v.0 as i32) < 0;
        let mut eaten = EATEN.get();
        let act = decide(&mut eaten, matches!(wp.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN), on(VK_LWIN) || on(VK_RWIN), on(VK_CONTROL) || on(VK_MENU), Instant::now());
        EATEN.set(eaten);
        if act == Do::Turn {
            // Windows không thấy phím cách nên sẽ tưởng phím Windows được bấm một mình và mở Start:
            // gửi một phím không mang nghĩa gì để nó thôi.
            let key = |f| INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: VIRTUAL_KEY(0xE8), dwFlags: f, dwExtraInfo: OURS, ..Default::default() } } };
            SendInput(&[key(KEYBD_EVENT_FLAGS(0)), key(KEYEVENTF_KEYUP)], std::mem::size_of::<INPUT>() as i32);
            let (h, msg) = TELL.get();
            let _ = PostMessageW(Some(HWND(h as _)), msg, WPARAM(on(VK_SHIFT) as usize), LPARAM(0));
        }
        if act != Do::Pass { return LRESULT(1); }
    }
    CallNextHookEx(None, code, wp, lp)
}

/// Đang chặn cho tới khi bỏ đi.
pub struct Keys(u32);

impl Keys {
    /// Mỗi lần bấm thì `hwnd` nhận `msg`; wParam khác 0 là đi ngược.
    pub fn start(hwnd: HWND, msg: u32) -> Option<Self> {
        let (tell, id) = channel();
        let h = hwnd.0 as isize;
        // Luồng riêng, vì mọi phím trên máy đều đi qua đây: không được để nó chờ việc vẽ.
        std::thread::Builder::new().stack_size(64 << 10).spawn(move || unsafe {
            TELL.set((h, msg));
            let inst = GetModuleHandleW(None).ok().map(|m| m.into());
            let hook = match SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook), inst, 0) {
                Ok(k) => k,
                Err(e) => { log::line(&format!("Không nhận được Windows + phím cách: {e}")); return; }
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
    fn a_lost_key_up_does_not_swallow_later_spaces() {
        let (mut e, t) = (None, Instant::now());
        decide(&mut e, true, true, false, t);
        assert_eq!(decide(&mut e, true, false, false, t + REPEAT * 2), Do::Pass);
        assert_eq!(decide(&mut e, false, false, false, t + REPEAT * 2), Do::Pass);
    }
}
