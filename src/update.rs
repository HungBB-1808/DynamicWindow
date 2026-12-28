//! Hỏi GitHub mỗi ngày một lần xem có bản mới không. Việc hỏi nằm trong một tiến trình phụ, xong là
//! thoát, nên phần mạng không chiếm bộ nhớ của đảo. Không gửi gì ngoài tên chương trình.
use std::process::{Command, Stdio};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::time::Duration;
use windows::core::{w, Result, HSTRING, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Networking::WinHttp::*;
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

pub const PAGE: &str = "https://github.com/HungBB-1808/DynamicWindow/releases/latest";
const HOST: &str = "api.github.com";
const PATH: &str = "/repos/HungBB-1808/DynamicWindow/releases/latest";
const FIRST: Duration = Duration::from_secs(30);
const EVERY: Duration = Duration::from_secs(24 * 3600);
const MOST: usize = 1 << 20;

/// Bỏ đi là luồng tự dừng.
pub struct Update { _alive: Sender<()>, got: Receiver<String> }

impl Update {
    pub fn start(hwnd: HWND, msg: u32) -> Self {
        let ((alive, end), (tell, got)) = (channel::<()>(), channel());
        let to = hwnd.0 as isize;
        // Bản thử không phải chờ.
        let mut wait = if std::env::var_os("DW_UPDATE").is_some() { Duration::from_secs(1) } else { FIRST };
        let _ = std::thread::Builder::new().stack_size(128 << 10).spawn(move || {
            while end.recv_timeout(wait) == Err(RecvTimeoutError::Timeout) {
                wait = EVERY;
                let out = std::env::current_exe().and_then(|e| Command::new(e).arg("--update").stdin(Stdio::null()).stderr(Stdio::null()).output());
                let Some(v) = out.ok().and_then(|o| String::from_utf8(o.stdout).ok()).map(|t| t.trim().to_string()) else { continue };
                if !newer(&v, env!("CARGO_PKG_VERSION")) { continue; }
                if tell.send(v).is_err() { break; }
                unsafe { let _ = PostMessageW(Some(HWND(to as _)), msg, WPARAM(0), LPARAM(0)); }
            }
        });
        Self { _alive: alive, got }
    }

    pub fn next(&self) -> Option<String> { self.got.try_recv().ok() }
}

/// Phần chạy trong tiến trình phụ: in số bản mới nhất, hoặc không in gì.
pub fn serve() {
    // Khi thử thì hỏi một máy chủ giả ở ngay máy này: "cổng/đường dẫn".
    let test = std::env::var("DW_UPDATE").ok().and_then(|t| { let (p, path) = t.split_once('/')?; Some((p.parse().ok()?, format!("/{path}"))) });
    let text = match test { Some((port, path)) => ask("127.0.0.1", port, &path, false), None => ask(HOST, 443, PATH, true) };
    if let Some(v) = text.ok().and_then(|t| tag(&t)) { print!("{v}"); }
}

struct Net(*mut core::ffi::c_void);
impl Drop for Net { fn drop(&mut self) { unsafe { let _ = WinHttpCloseHandle(self.0); } } }
impl Net { fn new(p: *mut core::ffi::c_void) -> Result<Self> { if p.is_null() { Err(windows::core::Error::from_thread()) } else { Ok(Self(p)) } } }

fn ask(host: &str, port: u16, path: &str, safe: bool) -> Result<String> {
    unsafe {
        let s = Net::new(WinHttpOpen(w!("DynamicWindows"), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, PCWSTR::null(), PCWSTR::null(), 0))?;
        WinHttpSetTimeouts(s.0, 10_000, 10_000, 10_000, 10_000)?;
        let c = Net::new(WinHttpConnect(s.0, &HSTRING::from(host), port, 0))?;
        let r = Net::new(WinHttpOpenRequest(c.0, w!("GET"), &HSTRING::from(path), PCWSTR::null(), PCWSTR::null(), std::ptr::null(), if safe { WINHTTP_FLAG_SECURE } else { WINHTTP_OPEN_REQUEST_FLAGS(0) }))?;
        let head: Vec<u16> = "Accept: application/vnd.github+json\r\n".encode_utf16().collect();
        WinHttpSendRequest(r.0, Some(&head), None, 0, 0, 0)?;
        WinHttpReceiveResponse(r.0, std::ptr::null_mut())?;
        let (mut code, mut n) = (0u32, 4u32);
        WinHttpQueryHeaders(r.0, WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER, PCWSTR::null(), Some((&raw mut code).cast()), &mut n, std::ptr::null_mut())?;
        if code != 200 { return Err(E_FAIL.into()); }
        let (mut all, mut b) = (Vec::new(), [0u8; 8192]);
        loop {
            let mut n = 0;
            WinHttpReadData(r.0, b.as_mut_ptr().cast(), b.len() as u32, &mut n)?;
            if n == 0 || all.len() > MOST { break; }
            all.extend_from_slice(&b[..n as usize]);
        }
        Ok(String::from_utf8_lossy(&all).into_owned())
    }
}

/// Số bản trong câu trả lời của GitHub. Chỉ nhận đúng dạng số, vì nó được hiện lên màn hình.
fn tag(json: &str) -> Option<String> {
    let t = json.split_once("\"tag_name\"")?.1.trim_start().strip_prefix(':')?.trim_start().strip_prefix('"')?;
    let t = t[..t.find('"')?].trim_start_matches('v');
    number(t).map(|_| t.to_string())
}

fn number(t: &str) -> Option<[u32; 3]> {
    let v: Vec<u32> = t.split('.').map(|p| p.parse().ok().filter(|_| p.len() < 6)).collect::<Option<_>>()?;
    v.try_into().ok()
}

fn newer(a: &str, b: &str) -> bool { matches!((number(a), number(b)), (Some(a), Some(b)) if a > b) }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_version_and_nothing_else() {
        assert_eq!(tag(r#"{"url":"x","tag_name": "v1.20.3","name":"DynamicWindows"}"#).as_deref(), Some("1.20.3"));
        for bad in ["", "{}", r#"{"tag_name":"v1.2"}"#, r#"{"tag_name":"<b>1.2.3"}"#, r#"{"tag_name":"v1.2.3-beta"}"#, r#"{"tag_name":"1.2.3"#] { assert_eq!(tag(bad), None, "{bad}"); }
    }

    #[test]
    fn compares_numbers_not_letters() {
        assert!(newer("0.10.0", "0.9.9") && newer("1.0.0", "0.99.99"));
        assert!(!newer("0.1.0", "0.1.0") && !newer("0.1.0", "0.2.0") && !newer("", "0.1.0"));
    }
}
