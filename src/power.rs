//! Khoá, ngủ, đăng xuất, khởi động lại, tắt máy.
//!
//! Không bao giờ ép đóng ứng dụng: còn việc chưa lưu thì Windows dừng lại hỏi, như khi tắt từ menu Start.
use crate::log;
use std::os::windows::process::CommandExt;
use std::process::Command;
use std::time::Duration;
use windows::core::{Error, Result};
use windows::Win32::Foundation::*;
use windows::Win32::Security::*;
use windows::Win32::System::Power::*;
use windows::Win32::System::Shutdown::LockWorkStation;
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken, CREATE_NO_WINDOW};
use windows::Win32::UI::WindowsAndMessaging::*;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Do { Lock, Sleep, Leave, Restart, Off }

impl Do {
    pub fn glyph(self) -> &'static str {
        match self { Do::Lock => "\u{E72E}", Do::Sleep => "\u{E708}", Do::Leave => "\u{F3B1}", Do::Restart => "\u{E777}", Do::Off => "\u{E7E8}" }
    }

    pub fn name(self) -> &'static str {
        match self {
            Do::Lock => tr!("Khoá", "Lock"),
            Do::Sleep => tr!("Ngủ", "Sleep"),
            Do::Leave => tr!("Đăng xuất", "Sign out"),
            Do::Restart => tr!("Khởi động lại", "Restart"),
            Do::Off => tr!("Tắt máy", "Shut down"),
        }
    }
}

/// Máy ngủ kiểu cũ (S1 tới S3), hay kiểu mới chỉ cần tắt màn hình là tự ngủ.
fn sleeps() -> (bool, bool) {
    let mut c = SYSTEM_POWER_CAPABILITIES::default();
    if !unsafe { GetPwrCapabilities(&mut c) } { return (false, false); }
    (c.SystemS1 || c.SystemS2 || c.SystemS3, c.AoAc)
}

/// Những việc máy này làm được. Khoá đứng đầu, vì lỡ tay bấm vào cũng không mất gì.
pub fn choices() -> Vec<Do> {
    let sleep = sleeps() != (false, false);
    [Do::Lock, Do::Sleep, Do::Leave, Do::Restart, Do::Off].into_iter().filter(|d| *d != Do::Sleep || sleep).collect()
}

/// Windows chỉ cho ngủ khi tiến trình đã bật quyền này lên.
fn allow() -> Result<()> {
    unsafe {
        let mut t = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY, &mut t)?;
        let mut p = TOKEN_PRIVILEGES { PrivilegeCount: 1, ..Default::default() };
        p.Privileges[0].Attributes = SE_PRIVILEGE_ENABLED;
        let r = LookupPrivilegeValueW(None, SE_SHUTDOWN_NAME, &mut p.Privileges[0].Luid).and_then(|_| AdjustTokenPrivileges(t, false, Some(&p), 0, None, None));
        // Thiếu quyền thì lệnh trên vẫn báo xong, chỉ mã lỗi là khác.
        let left = GetLastError();
        let _ = CloseHandle(t);
        r?;
        if left == ERROR_NOT_ALL_ASSIGNED { Err(Error::from(left.to_hresult())) } else { Ok(()) }
    }
}

fn command(args: &[&str]) -> std::io::Result<()> {
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
    let out = Command::new(std::path::Path::new(&root).join("System32\\shutdown.exe")).args(args).creation_flags(CREATE_NO_WINDOW.0).output()?;
    if out.status.success() { Ok(()) } else { Err(std::io::Error::other(format!("shutdown {args:?}: {}", out.status))) }
}

/// `hwnd` là cửa sổ bất kỳ của mình, để nhờ Windows tắt màn hình.
pub fn run(what: Do, hwnd: HWND) {
    // Bản chạy thử không được tắt máy của người đang dùng.
    if std::env::args().any(|a| a == "--debug") && std::env::var_os("DW_POWER").is_none() { return log::line(&format!("Nguồn (chỉ thử): {what:?}")); }
    let h = hwnd.0 as isize;
    std::thread::spawn(move || {
        let done = match what {
            Do::Lock => unsafe { LockWorkStation() }.map_err(|e| e.to_string()),
            Do::Sleep => {
                // Đợi tay rời phím và chuột, không thì máy vừa ngủ đã thức.
                std::thread::sleep(Duration::from_millis(600));
                if sleeps().1 {
                    unsafe { PostMessageW(Some(HWND(h as _)), WM_SYSCOMMAND, WPARAM(SC_MONITORPOWER as usize), LPARAM(2)) }.map_err(|e| e.to_string())
                } else {
                    allow().map_err(|e| e.to_string()).and_then(|_| if unsafe { SetSuspendState(false, false, false) } { Ok(()) } else { Err(Error::from_thread().to_string()) })
                }
            }
            Do::Leave => command(&["/l"]).map_err(|e| e.to_string()),
            Do::Restart => command(&["/r", "/t", "0"]).map_err(|e| e.to_string()),
            // Có "/hybrid" thì lần bật sau nhanh như khi tắt từ menu Start.
            Do::Off => command(&["/s", "/hybrid", "/t", "0"]).map_err(|e| e.to_string()),
        };
        if let Err(e) = done { log::line(&format!("Không làm được việc {what:?}: {e}")); }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_slip_lands_on_something_harmless() {
        let v = choices();
        assert_eq!((v[0], v[v.len() - 1]), (Do::Lock, Do::Off));
        assert!(allow().is_ok());
    }
}
