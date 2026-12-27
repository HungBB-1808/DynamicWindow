//! Ai đã gửi một thông báo, và ảnh đi kèm.
//!
//! Windows cho đọc chữ của thông báo nhưng bỏ dòng tên miền do trình duyệt ghi, mà không có dòng đó
//! thì trang nào cũng giả làm Messenger được. Bản gốc nằm trong kho thông báo trên máy; ở đây chỉ
//! mở để đọc, đúng một dòng theo mã. Kho này không có tài liệu chính thức: đọc không được thì
//! coi như không biết, và tin đó bị bỏ qua.
use std::path::PathBuf;
use std::ffi::{c_char, c_int, c_void, CString};
use crate::answer::{acts, Acts};
use windows::core::{s, w, HSTRING};
use windows::Data::Xml::Dom::XmlDocument;
use windows::Win32::Foundation::{FreeLibrary, HMODULE};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};

type Ptr = *mut c_void;
const READONLY: c_int = 1;
const ROW: c_int = 100;

struct Lib(HMODULE);
impl Drop for Lib { fn drop(&mut self) { unsafe { let _ = FreeLibrary(self.0); } } }

pub struct Origin {
    /// Mã ứng dụng trong kho; Edge ghi luôn địa chỉ trang vào đây.
    pub app: String,
    /// Tên miền của trang nếu là thông báo web.
    pub site: Option<String>,
    /// File ảnh người gửi.
    pub image: Option<PathBuf>,
    /// Nút và ô nhập có trong thông báo.
    pub acts: Acts,
}

pub fn of(id: u32) -> Option<Origin> {
    let (xml, app) = row(id)?;
    let x = parse(&xml);
    Some(Origin { site: host(&app).or_else(|| site(x.as_ref()?)), image: x.as_ref().and_then(image), acts: x.as_ref().map(acts).unwrap_or_default(), app })
}

/// Edge đăng ký riêng cho từng trang: "...!<mã hồ sơ> https://www.facebook.com/".
pub fn host(app: &str) -> Option<String> {
    let (_, url) = app.rsplit_once(' ')?;
    let rest = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://").filter(|r| r.starts_with("127.0.0.1:")))?;
    Some(rest.split('/').next()?.to_lowercase()).filter(|h| !h.is_empty())
}

fn parse(xml: &str) -> Option<XmlDocument> {
    let x = XmlDocument::new().ok()?;
    x.LoadXml(&HSTRING::from(xml)).ok()?;
    Some(x)
}

/// Dòng ghi nguồn trong nội dung thông báo. Phải đọc như XML thật: chữ của trang có thể cố ý chứa
/// một đoạn trông giống dòng này.
fn site(x: &XmlDocument) -> Option<String> {
    let n = x.SelectSingleNode(&HSTRING::from("/toast/visual/binding/text[@placement='attribution']")).ok()?;
    Some(n.InnerText().ok()?.to_string().trim().to_string())
}

/// Ảnh nhỏ cạnh chữ, chỉ khi là file trên chính máy này.
fn image(x: &XmlDocument) -> Option<PathBuf> {
    let n = x.SelectSingleNode(&HSTRING::from("/toast/visual/binding/image[@placement='appLogoOverride']/@src")).ok()?;
    let s = n.InnerText().ok()?.to_string();
    let s = match s.strip_prefix("file:///") { Some(u) => decode(u).replace('/', "\\"), None => s };
    let b = s.as_bytes();
    (b.len() > 3 && b[0].is_ascii_alphabetic() && &b[1..3] == b":\\").then(|| s.into())
}

/// Bỏ mã hoá %XX của địa chỉ file.
fn decode(u: &str) -> String {
    let (b, mut out, mut i) = (u.as_bytes(), Vec::new(), 0);
    while i < b.len() {
        let hex = (b[i] == b'%').then(|| u.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok())).flatten();
        out.push(hex.unwrap_or(b[i]));
        i += if hex.is_some() { 3 } else { 1 };
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Nội dung gốc và mã ứng dụng.
fn row(id: u32) -> Option<(String, String)> {
    let path = PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("Microsoft\\Windows\\Notifications\\wpndatabase.db");
    let path = CString::new(path.to_str()?).ok()?;
    unsafe {
        // Chỉ nạp khi cần rồi trả lại ngay.
        let lib = Lib(LoadLibraryExW(w!("winsqlite3.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?);
        macro_rules! f { ($n:literal, $t:ty) => { std::mem::transmute::<unsafe extern "system" fn() -> isize, $t>(GetProcAddress(lib.0, s!($n))?) } }
        let open = f!("sqlite3_open_v2", unsafe extern "system" fn(*const c_char, *mut Ptr, c_int, *const c_char) -> c_int);
        let wait = f!("sqlite3_busy_timeout", unsafe extern "system" fn(Ptr, c_int) -> c_int);
        let prepare = f!("sqlite3_prepare_v2", unsafe extern "system" fn(Ptr, *const c_char, c_int, *mut Ptr, *mut Ptr) -> c_int);
        let bind = f!("sqlite3_bind_int64", unsafe extern "system" fn(Ptr, c_int, i64) -> c_int);
        let step = f!("sqlite3_step", unsafe extern "system" fn(Ptr) -> c_int);
        let blob = f!("sqlite3_column_blob", unsafe extern "system" fn(Ptr, c_int) -> *const u8);
        let len = f!("sqlite3_column_bytes", unsafe extern "system" fn(Ptr, c_int) -> c_int);
        let done = f!("sqlite3_finalize", unsafe extern "system" fn(Ptr) -> c_int);
        let close = f!("sqlite3_close", unsafe extern "system" fn(Ptr) -> c_int);
        let (mut db, mut q, mut out) = (std::ptr::null_mut(), std::ptr::null_mut(), None);
        if open(path.as_ptr(), &mut db, READONLY, std::ptr::null()) == 0 {
            wait(db, 200);
            if prepare(db, c"SELECT n.Payload,h.PrimaryId FROM Notification n JOIN NotificationHandler h ON h.RecordId=n.HandlerId WHERE n.Id=?1".as_ptr(), -1, &mut q, std::ptr::null_mut()) == 0 {
                bind(q, 1, id as i64);
                if step(q) == ROW {
                    let text = |c: c_int| {
                        let (p, n) = (blob(q, c), len(q, c));
                        if p.is_null() || n <= 0 { String::new() } else { String::from_utf8_lossy(std::slice::from_raw_parts(p, n as usize)).into_owned() }
                    };
                    out = Some((text(0), text(1)));
                }
                done(q);
            }
        }
        // Mở lỗi thì vẫn phải đóng.
        if !db.is_null() { close(db); }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_text_cannot_fake_the_site() {
        let t = |body: &str, last: &str| site(&parse(&format!("<toast><visual><binding template='ToastGeneric'><text>An</text><text>{body}</text>{last}</binding></visual></toast>")).unwrap());
        let line = "<text placement=\"attribution\">evil.com</text>";
        assert_eq!(t("chào", "<text placement='attribution'>www.facebook.com</text>").as_deref(), Some("www.facebook.com"));
        assert_eq!(t("text placement=\"attribution\">facebook.com", line).as_deref(), Some("evil.com"));
        assert_eq!(t("&lt;text placement='attribution'&gt;facebook.com", line).as_deref(), Some("evil.com"));
        assert_eq!(t("chào", ""), None);
    }

    #[test]
    fn edge_writes_the_page_into_the_app_id() {
        let id = |u: &str| host(&format!("Microsoft.MicrosoftEdge.Stable_8wekyb3d8bbwe!CgdEZWZh_____AQ {u}"));
        assert_eq!(id("https://www.facebook.com/").as_deref(), Some("www.facebook.com"));
        assert_eq!(id("https://evil.com/ https://www.facebook.com.evil.com/").as_deref(), Some("www.facebook.com.evil.com"));
        assert_eq!(host("com.vng.zalo"), None);
        assert_eq!(host("MSEdge"), None);
    }

    #[test]
    fn pictures_come_only_from_this_machine() {
        let i = |s: &str| image(&parse(&format!("<toast><visual><binding template='ToastGeneric'><image placement='appLogoOverride' src='{s}'/></binding></visual></toast>")).unwrap());
        assert_eq!(i("file:///C:/T%E1%BA%A1m/a%20b.png"), Some("C:\\Tạm\\a b.png".into()));
        assert_eq!(i("C:\\a.png"), Some("C:\\a.png".into()));
        for bad in ["https://x/a.png", "\\\\may\\a.png", "file://may/a.png", ""] { assert_eq!(i(bad), None, "{bad}"); }
    }
}
