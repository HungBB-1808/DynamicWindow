//! Nhật ký lỗi. Chỉ ghi sự cố và thông tin máy cần để tìm lỗi; không ghi tên bài hát,
//! tên cửa sổ hay bất cứ thứ gì người dùng đang làm.
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::OnceLock;
use windows::Win32::System::Diagnostics::Debug::{SetUnhandledExceptionFilter, EXCEPTION_POINTERS};
use windows::Win32::System::SystemInformation::GetLocalTime;

const LIMIT: u64 = 256 * 1024;
static FILE: OnceLock<PathBuf> = OnceLock::new();

pub fn start(dir: PathBuf) {
    let _ = fs::create_dir_all(&dir);
    let file = dir.join("log.txt");
    // Giữ một file cũ, để nhật ký không phình ra mãi.
    if fs::metadata(&file).is_ok_and(|m| m.len() > LIMIT) { let _ = fs::rename(&file, dir.join("log.old.txt")); }
    let _ = FILE.set(file);
    std::panic::set_hook(Box::new(|p| {
        let at = p.location().map(|l| format!("{}:{}", l.file().rsplit(['/', '\\']).next().unwrap_or(""), l.line()));
        let why = p.payload().downcast_ref::<&str>().map(|s| s.to_string())
            .or_else(|| p.payload().downcast_ref::<String>().cloned()).unwrap_or_default();
        line(&format!("SẬP tại {}: {why}", at.unwrap_or_default()));
    }));
    unsafe { SetUnhandledExceptionFilter(Some(on_crash)); }
}

pub fn line(text: &str) {
    let Some(f) = FILE.get() else { return };
    let t = unsafe { GetLocalTime() };
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(f) {
        let _ = writeln!(f, "{:04}-{:02}-{:02} {:02}:{:02}:{:02}  {text}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond);
    }
}

/// Lỗi cấp hệ thống, thường đến từ driver đồ hoạ.
unsafe extern "system" fn on_crash(e: *const EXCEPTION_POINTERS) -> i32 {
    if let Some(r) = e.as_ref().and_then(|e| e.ExceptionRecord.as_ref()) {
        line(&format!("SẬP mã {:#010x} tại {:p}", r.ExceptionCode.0, r.ExceptionAddress));
    }
    0 // để Windows xử lý tiếp như thường
}
