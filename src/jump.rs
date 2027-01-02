//! Những việc một ứng dụng làm được, như khi bấm chuột phải vào nó trên taskbar của Windows: mục riêng
//! ứng dụng tự khai (cửa sổ ẩn danh, bản ghi mới...), file mở gần đây, chạy bằng quyền quản trị.
//! Chạy trong tiến trình phụ hỏi Shell. Tên file chỉ đi qua bộ nhớ, không ghi ra đâu cả.
use crate::apps::{explorer, fold, launch, open_with, pin, take, target, Id};
use crate::helper::{get, get_num, get_text, put};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use windows::core::{Interface, Result, GUID, HSTRING, PCSTR, PCWSTR, PWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Storage::EnhancedStorage::{PKEY_AppUserModel_IsDestListSeparator, PKEY_Title};
use windows::Win32::Storage::Packaging::Appx::GetPackagePathByFullName;
use windows::Win32::System::Com::*;
use windows::Win32::UI::Shell::Common::IObjectArray;
use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum What {
    /// Tên của một nhóm.
    Head,
    /// Lối tắt do ứng dụng khai, và lối tắt mở cửa sổ mới.
    Link, New,
    /// File mở gần đây.
    File,
    /// Chạy được bằng quyền quản trị.
    Admin,
    /// Có file chạy để chỉ ra chỗ.
    Place,
    /// Ứng dụng từ Store: có trang cài đặt riêng trong Windows.
    Store,
}
const ALL: [What; 7] = [What::Head, What::Link, What::New, What::File, What::Admin, What::Place, What::Store];

#[derive(Clone, PartialEq, Debug)]
pub struct Deed { pub what: What, pub name: String, pub data: Vec<u8> }

impl Deed { fn new(what: What, name: impl Into<String>, data: impl Into<Vec<u8>>) -> Self { Self { what, name: name.into(), data: data.into() } } }

/// Nhiều nhất bấy nhiêu mục trong một nhóm.
const MOST: usize = 10;

pub fn write(w: &mut impl Write, v: &[Deed]) -> std::io::Result<()> {
    w.write_all(&(v.len() as u32).to_le_bytes())?;
    for d in v { w.write_all(&[ALL.iter().position(|a| *a == d.what).unwrap() as u8])?; put(w, d.name.as_bytes())?; put(w, &d.data)?; }
    Ok(())
}

pub fn read(r: &mut impl Read) -> Option<Vec<Deed>> {
    (0..get_num(r)?).map(|_| {
        let mut k = [0];
        r.read_exact(&mut k).ok()?;
        Some(Deed { what: *ALL.get(k[0] as usize)?, name: get_text(r)?, data: get(r)? })
    }).collect()
}

/// Những gì biết chắc mà không phải hỏi ai, dùng khi Shell trả lời chậm.
pub fn basic(path: &str, exe: &str) -> Vec<Deed> {
    let mut v = Vec::new();
    if exe.is_empty() || exe == explorer() || path.contains('!') { return v; }
    v.push(Deed::new(What::Admin, "", ""));
    v.push(Deed::new(What::Place, "", exe));
    v
}

pub unsafe fn list(path: &str, id: &Id) -> Vec<Deed> {
    let store = path.strip_prefix("shell:AppsFolder\\").filter(|i| i.contains('!'));
    let exe = if id.exe.is_empty() && store.is_none() { target(path).unwrap_or_default() } else { id.exe.clone() };
    let code = id.aumid.clone().unwrap_or_else(|| code_of(&exe));
    let mut v = listed(&code, &exe);
    match store {
        Some(i) => {
            if trusted(path, i) { v.push(Deed::new(What::Admin, "", "")); }
            v.push(Deed::new(What::Store, "", i.split('!').next().unwrap_or("")));
        }
        None => v.extend(basic(path, &exe.to_lowercase())),
    }
    v
}

/// Danh sách ứng dụng tự khai; không khai gì thì là các file mở gần đây, đúng như Windows làm.
unsafe fn listed(code: &str, exe: &str) -> Vec<Deed> {
    if code.is_empty() { return Vec::new(); }
    let file = PathBuf::from(std::env::var_os("APPDATA").unwrap_or_default()).join(format!("Microsoft\\Windows\\Recent\\CustomDestinations\\{:x}.customDestinations-ms", hash(code)));
    let Ok(d) = std::fs::read(file) else { return recent(code, true) };
    let (mut v, mut tasks) = (Vec::new(), Vec::new());
    let mut at = Bytes(&d);
    let Some([_, groups, _]) = at.num().and_then(|a| Some([a, at.num()?, at.num()?])) else { return v };
    for _ in 0..groups.min(32) {
        match at.num() {
            Some(0) => {
                let Some(name) = at.text() else { break };
                let Some((links, whole)) = at.links() else { break };
                let links: Vec<Deed> = links.into_iter().filter_map(|l| deed(&l, exe)).take(MOST).collect();
                if !links.is_empty() { v.push(Deed::new(What::Head, plain(&name), "")); v.extend(links); }
                if !whole { break; }
            }
            Some(1) => { let Some(k) = at.num() else { break }; v.extend(recent(code, k != 1)); }
            Some(2) => {
                let Some((links, whole)) = at.links() else { break };
                tasks.extend(links.into_iter().filter_map(|l| deed(&l, exe)).take(MOST + 5));
                if !whole { break; }
            }
            _ => break,
        }
        // Mỗi nhóm khép lại bằng một dấu cố định.
        if at.num() != Some(0xBABF_FBAB) { break; }
    }
    if !tasks.is_empty() { v.push(Deed::new(What::Head, "", "")); v.extend(tasks); }
    v
}

/// Đọc dần một file mà không bao giờ ra khỏi phần có thật của nó.
struct Bytes<'a>(&'a [u8]);

impl Bytes<'_> {
    fn cut(&mut self, n: usize) -> Option<&[u8]> { let (a, b) = self.0.split_at_checked(n)?; self.0 = b; Some(a) }
    fn num(&mut self) -> Option<u32> { Some(u32::from_le_bytes(self.cut(4)?.try_into().ok()?)) }
    fn text(&mut self) -> Option<String> {
        let n = u16::from_le_bytes(self.cut(2)?.try_into().ok()?) as usize;
        Some(String::from_utf16_lossy(&self.cut(n * 2)?.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect::<Vec<_>>()))
    }
    /// Các lối tắt của một nhóm, và có đọc được trọn nhóm không.
    unsafe fn links(&mut self) -> Option<(Vec<Vec<u8>>, bool)> {
        let n = self.num()?;
        let mut v = Vec::new();
        for _ in 0..n.min(200) {
            let Some(kind) = self.cut(16) else { return Some((v, false)) };
            if kind != LINK { return Some((v, false)); }
            let Some((_, used)) = load(self.0) else { return Some((v, false)) };
            let Some(l) = self.cut(used) else { return Some((v, false)) };
            v.push(l.to_vec());
        }
        Some((v, true))
    }
}

/// Mã lớp của lối tắt, như nằm trong file.
const LINK: [u8; 16] = [1, 0x14, 2, 0, 0, 0, 0, 0, 0xC0, 0, 0, 0, 0, 0, 0, 0x46];

/// Dựng lại một lối tắt từ các byte của nó, và cho biết nó dài bao nhiêu.
unsafe fn load(b: &[u8]) -> Option<(IShellLinkW, usize)> {
    let s = SHCreateMemStream(Some(b))?;
    let l: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
    l.cast::<IPersistStream>().ok()?.Load(&s).ok()?;
    let mut at = 0;
    s.Seek(0, STREAM_SEEK_CUR, Some(&mut at)).ok()?;
    (at > 0 && at as usize <= b.len()).then_some((l, at as usize))
}

/// Tên có thể trỏ vào một thư viện: "@shell32.dll,-123".
unsafe fn plain(s: &str) -> String {
    if !s.starts_with('@') { return s.into(); }
    let mut b = [0u16; 512];
    if SHLoadIndirectString(&HSTRING::from(s), &mut b, None).is_err() { return String::new(); }
    String::from_utf16_lossy(&b[..b.iter().position(|c| *c == 0).unwrap_or(0)])
}

unsafe fn named(l: &IShellLinkW) -> String {
    let title = l.cast::<IPropertyStore>().and_then(|s| s.GetValue(&PKEY_Title)).map(|v| plain(&v.to_string())).unwrap_or_default();
    if !title.trim().is_empty() { return title; }
    let Ok(ids) = l.GetIDList() else { return String::new() };
    if ids.is_null() { return String::new(); }
    let name = SHCreateItemFromIDList::<IShellItem>(ids).and_then(|i| i.GetDisplayName(SIGDN_NORMALDISPLAY)).map(|s| take(s)).unwrap_or_default();
    CoTaskMemFree(Some(ids.cast()));
    name
}

/// Bỏ vạch ngăn, và bỏ mục trùng với thứ thanh đã có sẵn.
unsafe fn deed(b: &[u8], exe: &str) -> Option<Deed> {
    let (l, _) = load(b)?;
    if l.cast::<IPropertyStore>().and_then(|s| s.GetValue(&PKEY_AppUserModel_IsDestListSeparator)).is_ok_and(|v| bool::try_from(&v).unwrap_or(false)) { return None; }
    let name = named(&l);
    if name.trim().is_empty() { return None; }
    let (mut p, mut a) = ([0u16; 1024], [0u16; 1024]);
    let _ = (l.GetPath(&mut p, std::ptr::null_mut(), 0), l.GetArguments(&mut a));
    let text = |b: &[u16]| String::from_utf16_lossy(&b[..b.iter().position(|c| *c == 0).unwrap_or(0)]).trim().to_lowercase();
    let (p, a) = (text(&p), text(&a));
    let same = !p.is_empty() && p == exe.to_lowercase();
    let admin = l.cast::<IShellLinkDataList>().and_then(|d| d.GetFlags()).is_ok_and(|f| f & SLDF_RUNAS_USER.0 as u32 != 0);
    // PowerShell trỏ vào một lối tắt chứ không vào thẳng file chạy, mà lối tắt đó có khi đã mất.
    let same = same || admin && p.ends_with(".lnk") && pin(&p).is_none_or(|k| k.id.exe.is_empty() || k.id.exe == exe.to_lowercase());
    if same && admin && a.is_empty() { return None; }
    let new = same && (a.is_empty() || a.contains("new-window")) || ["new window", "cua so moi"].contains(&fold(&name).as_str());
    Some(Deed::new(if new { What::New } else { What::Link }, name, b))
}

/// File mở gần đây, hoặc nơi hay mở, theo Windows nhớ. Người dùng tắt mục này trong Windows thì ở đây cũng trống.
unsafe fn recent(code: &str, newest: bool) -> Vec<Deed> {
    let mut v = Vec::new();
    let Ok(l) = CoCreateInstance::<_, IApplicationDocumentLists>(&ApplicationDocumentLists, None, CLSCTX_INPROC_SERVER) else { return v };
    if l.SetAppID(&HSTRING::from(code)).is_err() { return v; }
    let Ok(all) = l.GetList::<IObjectArray>(if newest { ADLT_RECENT } else { ADLT_FREQUENT }, MOST as u32) else { return v };
    for i in 0..all.GetCount().unwrap_or(0).min(MOST as u32) {
        if let Ok(f) = all.GetAt::<IShellItem>(i) {
            let (Ok(n), Ok(p)) = (f.GetDisplayName(SIGDN_NORMALDISPLAY), f.GetDisplayName(SIGDN_DESKTOPABSOLUTEPARSING)) else { continue };
            v.push(Deed::new(What::File, take(n), take(p)));
        } else if let Ok(k) = all.GetAt::<IShellLinkW>(i) {
            let n = named(&k);
            if let Some(b) = bytes(&k).filter(|_| !n.trim().is_empty()) { v.push(Deed::new(What::Link, n, b)); }
        }
    }
    if !v.is_empty() { v.insert(0, Deed::new(What::Head, if newest { tr!("Gần đây", "Recent") } else { tr!("Hay mở", "Frequent") }, "")); }
    v
}

unsafe fn bytes(l: &IShellLinkW) -> Option<Vec<u8>> {
    let s = SHCreateMemStream(None)?;
    l.cast::<IPersistStream>().ok()?.Save(&s, false).ok()?;
    let mut n = 0;
    s.Seek(0, STREAM_SEEK_CUR, Some(&mut n)).ok()?;
    s.Seek(0, STREAM_SEEK_SET, None).ok()?;
    let mut b = vec![0; n.min(1 << 20) as usize];
    s.Read(b.as_mut_ptr().cast(), b.len() as u32, None).ok().ok()?;
    Some(b)
}

/// Windows đặt tên file danh sách bằng CRC-64 của mã ứng dụng viết hoa.
fn hash(code: &str) -> u64 {
    let mut c = u64::MAX;
    for b in code.to_uppercase().encode_utf16().flat_map(u16::to_le_bytes) {
        c ^= b as u64;
        for _ in 0..8 { c = (c >> 1) ^ if c & 1 != 0 { 0x92C6_4265_D321_39A4 } else { 0 }; }
    }
    c
}

/// Mã Windows tự đặt cho ứng dụng không khai mã: đường dẫn, với thư mục quen thuộc thay bằng mã của nó.
unsafe fn code_of(exe: &str) -> String {
    for f in [&FOLDERID_System, &FOLDERID_SystemX86, &FOLDERID_ProgramFilesX64, &FOLDERID_ProgramFilesX86, &FOLDERID_Windows] {
        let Ok(p) = SHGetKnownFolderPath(f, KF_FLAG_DEFAULT, None) else { continue };
        if let Some(rest) = exe.to_lowercase().strip_prefix(&format!("{}\\", take(p).to_lowercase())) { return format!("{{{}}}\\{rest}", hyphens(f)); }
    }
    exe.into()
}

fn hyphens(g: &GUID) -> String { format!("{g:?}") }

unsafe fn context(path: &str) -> Result<IContextMenu> { SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(path), None)?.BindToHandler(None, &BHID_SFUIObject) }

/// Chỉ hỏi những mục chính. Hỏi cả menu thì Windows nạp thêm tiện ích mà phần mềm khác gắn vào Explorer,
/// và chỉ cần một cái hỏng là không bao giờ có trả lời.
const PLAIN: u32 = CMF_DEFAULTONLY;

/// Ứng dụng Store này có chạy ngoài khung cách ly không: chỉ những ứng dụng đó mới nâng quyền được. Đọc thẳng
/// bản kê khai của gói, vì hỏi menu của Windows thì có lúc nó đứng nửa giây.
unsafe fn trusted(path: &str, id: &str) -> bool {
    const FULL: PROPERTYKEY = PROPERTYKEY { fmtid: GUID::from_u128(0x9F4C2855_9F79_4B39_A8D0_E1D42DE1D5F3), pid: 21 };
    let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem2>(&HSTRING::from(path), None) else { return false };
    let Ok(full) = item.GetString(&FULL).map(|s| take(s)) else { return false };
    // Gói có thể để file chạy ở nơi khác, nhưng bản kê khai luôn nằm ở đây.
    let (mut b, mut n) = ([0u16; 1024], 1024);
    if GetPackagePathByFullName(&HSTRING::from(full), &mut n, Some(PWSTR(b.as_mut_ptr()))) != ERROR_SUCCESS { return false; }
    let root = String::from_utf16_lossy(&b[..(n as usize).saturating_sub(1).min(1024)]);
    std::fs::read(Path::new(&root).join("AppxManifest.xml")).is_ok_and(|t| full_trust(&String::from_utf8_lossy(&t), id.split_once('!').map_or("", |i| i.1)))
}

fn full_trust(manifest: &str, app: &str) -> bool {
    manifest.split("<Application ").skip(1).filter_map(|t| t.split_once('>')).map(|t| t.0)
        .find(|t| t.contains(&format!("Id=\"{app}\""))).is_some_and(|t| t.contains("\"Windows.FullTrustApplication\"") || t.contains("\"mediumIL\"") && !t.contains("\"windowsApp\""))
}

/// Tên gốc của các việc Windows cho làm với mục này.
#[cfg(test)]
unsafe fn verbs(path: &str) -> Result<Vec<String>> {
    let c = context(path)?;
    let m = CreatePopupMenu()?;
    let mut v = Vec::new();
    if c.QueryContextMenu(m, 0, 1, 0x7fff, PLAIN).is_ok() {
        for i in 0..GetMenuItemCount(Some(m)) {
            let id = GetMenuItemID(m, i);
            if !(1..=0x7fff).contains(&id) { continue; }
            let mut b = [0u16; 128];
            if c.GetCommandString(id as usize - 1, GCS_VERBW, None, windows::core::PSTR(b.as_mut_ptr().cast()), 128).is_ok() {
                v.push(String::from_utf16_lossy(&b[..b.iter().position(|c| *c == 0).unwrap_or(0)]).to_lowercase());
            }
        }
    }
    let _ = DestroyMenu(m);
    Ok(v)
}

/// `verb` bỏ trống là việc mặc định.
unsafe fn invoke(c: &IContextMenu, verb: Option<&str>) -> Result<()> {
    let m = CreatePopupMenu()?;
    let r = (|| {
        c.QueryContextMenu(m, 0, 1, 0x7fff, PLAIN).ok()?;
        let name = verb.map(|v| std::ffi::CString::new(v).unwrap_or_default());
        let id = GetMenuDefaultItem(m, 0, GET_MENU_DEFAULT_ITEM_FLAGS(0));
        if name.is_none() && !(1..=0x7fff).contains(&id) { return Err(E_FAIL.into()); }
        let i = CMINVOKECOMMANDINFO {
            cbSize: std::mem::size_of::<CMINVOKECOMMANDINFO>() as u32, fMask: SEE_MASK_NOASYNC,
            lpVerb: name.as_ref().map_or(PCSTR((id as usize - 1) as *const u8), |n| PCSTR(n.as_ptr().cast())), nShow: SW_SHOWNORMAL.0, ..Default::default()
        };
        c.InvokeCommand(&i)
    })();
    let _ = DestroyMenu(m);
    r
}

/// Làm một mục trong danh sách.
pub unsafe fn run(d: &Deed, path: &str, exe: &str) -> bool {
    match d.what {
        What::Link | What::New => load(&d.data).is_some_and(|(l, _)| l.cast::<IContextMenu>().and_then(|c| invoke(&c, None)).is_ok()),
        What::File => open_with(&format!("{path}\t{exe}\t{}", String::from_utf8_lossy(&d.data))),
        What::Place => launch(&explorer(), &format!("/select,\"{}\"", String::from_utf8_lossy(&d.data))),
        What::Store => launch(&format!("ms-settings:appsfeatures-app?{}", family(&String::from_utf8_lossy(&d.data))), ""),
        What::Admin | What::Head => false,
    }
}

/// Mã gói, bỏ những chữ không thể có trong đó.
fn family(s: &str) -> String { s.chars().filter(|c| c.is_ascii_alphanumeric() || "._-".contains(*c)).collect() }

/// Người dùng bấm "Không" trong hộp hỏi của Windows thì không phải là lỗi.
pub unsafe fn admin(path: &str) -> bool {
    if path.starts_with("shell:AppsFolder\\") { return context(path).and_then(|c| invoke(&c, Some("runas"))).map_or_else(|e| e.code() == ERROR_CANCELLED.to_hresult(), |_| true); }
    verb(path, windows::core::w!("runas"), SEE_MASK_NOASYNC).map_or_else(|e| e.code() == ERROR_CANCELLED.to_hresult(), |_| true)
}

unsafe fn verb(path: &str, verb: PCWSTR, how: u32) -> Result<()> {
    let p = HSTRING::from(path);
    // Chạy file trong thư mục của chính nó, như khi mở từ Explorer.
    let dir = HSTRING::from(Path::new(path).parent().filter(|d| !path.to_lowercase().ends_with(".lnk") && d.is_dir()).map_or(String::new(), |d| d.display().to_string()));
    ShellExecuteExW(&mut SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32, fMask: how, lpVerb: verb, lpFile: PCWSTR(p.as_ptr()),
        lpDirectory: if dir.is_empty() { PCWSTR::null() } else { PCWSTR(dir.as_ptr()) }, nShow: SW_SHOWNORMAL.0, ..Default::default()
    })
}

/// Bảng thuộc tính nằm trong chính tiến trình gọi nó, nên phải ở lại tới khi người dùng đóng bảng.
pub unsafe fn about(path: &str) -> bool {
    let file = if path.starts_with("shell:") { target(path).unwrap_or_default() } else { path.into() };
    if file.is_empty() || verb(&file, windows::core::w!("properties"), SEE_MASK_INVOKEIDLIST | SEE_MASK_NOASYNC).is_err() { return false; }
    let (mut seen, mut idle) = (false, 0);
    while idle < if seen { 5 } else { 50 } {
        let mut m = MSG::default();
        while PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() { let _ = TranslateMessage(&m); DispatchMessageW(&m); }
        if showing() { (seen, idle) = (true, 0); } else { idle += 1; }
        MsgWaitForMultipleObjectsEx(None, 100, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
    }
    seen
}

/// Tiến trình này còn cửa sổ nào đang hiện không.
unsafe fn showing() -> bool {
    unsafe extern "system" fn each(h: HWND, out: LPARAM) -> windows::core::BOOL {
        let mut pid = 0;
        GetWindowThreadProcessId(h, Some(&mut pid));
        if pid == std::process::id() && IsWindowVisible(h).as_bool() { *(out.0 as *mut bool) = true; }
        true.into()
    }
    let mut on = false;
    let _ = EnumWindows(Some(each), LPARAM(&raw mut on as isize));
    on
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_files_are_named_as_windows_names_them() {
        assert_eq!(hash("Microsoft.Windows.Explorer"), 0xf01b4d95cf55d32a);
        assert_eq!(hash(&unsafe { code_of(&format!("{}\\System32\\notepad.exe", std::env::var("WINDIR").unwrap())) }), 0x9b9cdc69c1c24e2b);
    }

    #[test]
    fn broken_lists_never_read_past_the_end() {
        let mut b = Bytes(&[5, 0, 65, 0]);
        assert_eq!((b.text(), b.num()), (None, None));
        unsafe { assert!(Bytes(&[9, 0, 0, 0, 1, 2]).links().is_some_and(|(v, whole)| v.is_empty() && !whole)); }
    }

    #[test]
    fn deeds_survive_the_pipe() {
        let v = vec![Deed::new(What::Head, "Gần đây", ""), Deed::new(What::Link, "Cửa sổ ẩn danh", vec![0, 9, 10, 13, 255])];
        let mut b = Vec::new();
        write(&mut b, &v).unwrap();
        assert_eq!(read(&mut &b[..]), Some(v));
    }

    #[test]
    fn only_full_trust_store_apps_can_be_elevated() {
        let m = r#"<Applications><Application Id="App" Executable="a.exe" EntryPoint="Windows.FullTrustApplication"><x/></Application><Application Id="Two" EntryPoint="Two.App">"#;
        assert!(full_trust(m, "App") && !full_trust(m, "Two") && !full_trust(m, "Three"));
    }

    /// Bản kê khai có nói giống menu của chính Windows không, và đọc mất bao lâu, với mọi ứng dụng Store ở máy này.
    #[test]
    #[ignore]
    fn stores() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            for p in crate::apps::installed().unwrap().iter().filter(|p| p.path.contains('!')) {
                let t = std::time::Instant::now();
                let a = trusted(&p.path, p.path.strip_prefix("shell:AppsFolder\\").unwrap());
                let took = t.elapsed();
                let b = verbs(&p.path).is_ok_and(|v| v.iter().any(|v| v == "runas"));
                println!("APP {} {a} {} {took:?}", if a == b { "giong" } else { "KHAC" }, p.name);
            }
        }
    }

    /// In ra các mục của ứng dụng thật trên máy này, che tên file.
    #[test]
    #[ignore]
    fn show() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            for p in std::env::var("DW_SHOW").unwrap().split(';') {
                let t = std::time::Instant::now();
                let id = crate::apps::pin(p).map(|p| p.id).unwrap_or_default();
                let v = list(p, &id);
                println!("== {p} {:?} exe={} {:?}", id.aumid, id.exe, t.elapsed());
                let mut own = true;
                for d in v {
                    if d.what == What::Head { own = d.name.is_empty(); }
                    println!("   {:?} {} ({} byte)", d.what, if own || d.what == What::Head { d.name } else { "*".repeat(d.name.chars().count().min(12)) }, d.data.len());
                }
            }
        }
    }
}
