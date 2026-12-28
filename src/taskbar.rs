//! Cất taskbar của Windows đi và trả lại nguyên trạng.
//!
//! Đây là chỗ duy nhất chương trình thay đổi hệ thống, nên có ba lớp bảo vệ: trả lại khi
//! thoát, một tiến trình canh gác trả lại nếu chương trình bị tắt ngang, và một file ghi
//! trạng thái gốc để lần chạy sau không nhầm trạng thái đã sửa là trạng thái của người dùng.
use crate::log;
use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::System::Threading::{OpenProcess, WaitForSingleObject, INFINITE, PROCESS_SYNCHRONIZE};
use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const MAIN: PCWSTR = crate::icons::CLASS;
const OTHER: PCWSTR = w!("Shell_SecondaryTrayWnd");

thread_local!(static HIDING: Cell<bool> = const { Cell::new(false) });

fn bars() -> Vec<HWND> {
    let mut v = Vec::new();
    for class in [MAIN, OTHER] {
        let mut last = None;
        while let Ok(h) = unsafe { FindWindowExW(None, last, class, None) } {
            if !crate::icons::ours(h) { v.push(h); }
            last = Some(h);
        }
    }
    v
}

fn data() -> APPBARDATA {
    APPBARDATA { cbSize: std::mem::size_of::<APPBARDATA>() as u32, hWnd: crate::icons::real().unwrap_or_default(), ..Default::default() }
}

fn state() -> u32 { unsafe { SHAppBarMessage(ABM_GETSTATE, &mut data()) as u32 } }

fn set_state(s: u32) { unsafe { SHAppBarMessage(ABM_SETSTATE, &mut APPBARDATA { lParam: LPARAM(s as isize), ..data() }); } }

fn show(on: bool) {
    for h in bars() { unsafe { let _ = ShowWindow(h, if on { SW_SHOWNOACTIVATE } else { SW_HIDE }); } }
}

/// Explorer hay tự hiện lại taskbar, ví dụ khi bấm phím Windows: ẩn nó đi ngay.
unsafe extern "system" fn on_show(_: HWINEVENTHOOK, _: u32, hwnd: HWND, object: i32, _: i32, _: u32, _: u32) {
    if object == OBJID_WINDOW.0 && HIDING.get() && bars().contains(&hwnd) { let _ = ShowWindow(hwnd, SW_HIDE); }
}

pub struct Taskbar {
    /// Trạng thái tự ẩn mà người dùng đang đặt.
    old: u32,
    marker: PathBuf,
    guard: Option<Child>,
    hook: HWINEVENTHOOK,
}

impl Taskbar {
    pub fn hide(dir: &Path) -> Self {
        let marker = dir.join("taskbar.txt");
        // File còn sót lại nghĩa là lần trước chưa kịp trả: tin vào nó hơn trạng thái hiện tại.
        let old = std::fs::read_to_string(&marker).ok().and_then(|t| t.trim().parse().ok()).unwrap_or_else(state);
        let _ = std::fs::write(&marker, old.to_string());
        let guard = std::env::current_exe().and_then(|exe| {
            Command::new(exe).args(["--guard", &std::process::id().to_string(), &old.to_string()]).arg(&marker).spawn()
        });
        if let Err(e) = &guard { log::line(&format!("Không mở được tiến trình canh gác: {e}")); }
        let mut t = Self { old, marker, guard: guard.ok(), hook: HWINEVENTHOOK::default() };
        t.start();
        t
    }

    /// Ẩn, và theo dõi Explorer. Gọi lại khi Explorer khởi động lại.
    pub fn start(&mut self) {
        // Không canh gác được thì không ẩn: thà thừa một thanh còn hơn mất taskbar.
        if self.guard.is_none() { return; }
        self.unhook();
        HIDING.set(true);
        set_state(self.old | ABS_AUTOHIDE);
        show(false);
        unsafe {
            let mut pid = 0;
            let tid = GetWindowThreadProcessId(data().hWnd, Some(&mut pid));
            if tid != 0 {
                self.hook = SetWinEventHook(EVENT_OBJECT_SHOW, EVENT_OBJECT_SHOW, None, Some(on_show), pid, tid, WINEVENT_OUTOFCONTEXT);
            }
        }
    }

    /// Cho taskbar thật hiện lại tạm thời.
    pub fn peek(&mut self) {
        HIDING.set(false);
        set_state(self.old);
        show(true);
    }

    fn unhook(&mut self) {
        if !self.hook.is_invalid() { unsafe { let _ = UnhookWinEvent(self.hook); } }
        self.hook = HWINEVENTHOOK::default();
    }
}

impl Drop for Taskbar {
    fn drop(&mut self) {
        self.unhook();
        restore(self.old, &self.marker);
        if let Some(mut g) = self.guard.take() { let _ = g.kill(); let _ = g.wait(); }
    }
}

fn restore(old: u32, marker: &Path) {
    HIDING.set(false);
    set_state(old);
    show(true);
    let _ = std::fs::remove_file(marker);
}

/// Lần trước bị tắt ngang mà canh gác cũng không kịp trả (ví dụ mất điện).
pub fn recover(dir: &Path) {
    let marker = dir.join("taskbar.txt");
    if let Some(old) = std::fs::read_to_string(&marker).ok().and_then(|t| t.trim().parse().ok()) { restore(old, &marker); }
}

/// Phần chạy trong tiến trình canh gác: đợi chương trình chính kết thúc rồi trả taskbar.
pub fn guard(mut args: impl Iterator<Item = std::ffi::OsString>) {
    let mut num = || args.next()?.to_str()?.parse::<u32>().ok();
    let (Some(pid), Some(old)) = (num(), num()) else { return };
    let Some(marker) = args.next().map(PathBuf::from) else { return };
    unsafe {
        if let Ok(p) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) { WaitForSingleObject(p, INFINITE); }
    }
    crate::bloom::recover();
    if marker.exists() { restore(old, &marker); }
}
