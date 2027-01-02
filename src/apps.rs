//! Ứng dụng đang mở, ứng dụng đã ghim, danh sách đã cài và biểu tượng của chúng.
//! Các việc phải hỏi Windows Shell chạy trong một tiến trình phụ, xem `Shell`.
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use crate::jump::{self, Deed};
use crate::helper::{get, get_num, get_text, put, From, Helper};
use std::io::{BufWriter, Read, Write};
use std::sync::mpsc::{channel, Receiver, Sender};
use windows::core::{Interface, Result, BOOL, HSTRING, PWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Storage::EnhancedStorage::{PKEY_AppUserModel_ID, PKEY_FileDescription, PKEY_Link_TargetParsingPath};
use windows::Win32::System::Com::*;
use windows::Win32::System::Diagnostics::Debug::{SetThreadErrorMode, SEM_FAILCRITICALERRORS, THREAD_ERROR_MODE};
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Shell::PropertiesSystem::{IPropertyStore, SHGetPropertyStoreForWindow};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

/// Danh tính của một ứng dụng: mã AUMID nếu có, và file chạy (chữ thường).
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Id { pub aumid: Option<String>, pub exe: String }

impl Id {
    pub fn same(&self, o: &Self) -> bool {
        match (&self.aumid, &o.aumid) {
            (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
            _ => !self.exe.is_empty() && self.exe == o.exe,
        }
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct Pin {
    pub name: String,
    /// Đưa cho Shell để mở: file .lnk, file .exe hoặc shell:AppsFolder\...
    pub path: String,
    pub id: Id,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Icon { pub w: u32, pub h: u32, pub px: Vec<u8> }

pub enum Ask { Pins(PathBuf), Installed, Icon(String, i32),
    /// Hình xem trước của nội dung file, trả lời như Icon.
    Thumb(String, i32),
    Open(String),
    /// Ứng dụng này làm được những gì, và làm một việc trong đó (kèm file chạy của nó).
    Jump(String, Id),
    Do(String, String, Deed),
    /// Chạy bằng quyền quản trị, và mở bảng thuộc tính.
    Admin(String),
    About(String),
    /// Mở các file bằng ứng dụng có đường dẫn và file chạy này.
    With(String, String, Vec<PathBuf>),
    /// Cho người dùng chọn một thư mục, bắt đầu từ thư mục này.
    Folder(String) }
pub enum Got {
    Jump(String, Vec<Deed>),
    Folder(Option<String>),
    Pins(Vec<Pin>),
    Installed(Vec<Pin>),
    Icon(String, Option<String>, Option<Icon>),
    Opened(bool),
    /// Tiến trình phụ đã dừng khi còn việc.
    Gone,
}

/// Hỏi Windows Shell trong tiến trình phụ: Shell nạp hàng chục MB thư viện và không trả lại,
/// đôi khi còn kéo theo tiện ích lỗi của phần mềm khác.
pub struct Shell(Helper<Got>);

impl Shell {
    pub fn new(hwnd: HWND, msg: u32) -> Self {
        fn read(r: &mut From) -> Option<Got> { read_got(r) }
        Self(Helper::new(vec!["--shell".into()], read, hwnd, msg))
    }

    pub fn ask(&mut self, a: Ask) {
        self.0.ask(&match a {
            Ask::Pins(p) => format!("P0\t{}\n", p.display()),
            Ask::Installed => "L0\t\n".into(),
            Ask::Icon(p, px) => format!("I{px}\t{p}\n"),
            Ask::Thumb(p, px) => format!("T{px}\t{p}\n"),
            Ask::Open(p) => format!("O0\t{p}\n"),
            Ask::Jump(p, id) => format!("J0\t{p}\t{}\t{}\n", id.aumid.unwrap_or_default(), id.exe),
            Ask::Do(p, exe, d) => { let mut b = Vec::new(); let _ = jump::write(&mut b, &[d]); format!("D0\t{p}\t{exe}\t{}\n", b.iter().map(|b| format!("{b:02x}")).collect::<String>()) }
            Ask::Admin(p) => format!("A0\t{p}\n"),
            Ask::About(p) => format!("Q0\t{p}\n"),
            Ask::With(p, exe, v) => format!("W0\t{p}\t{exe}{}\n", v.iter().map(|f| format!("\t{}", f.display())).collect::<String>()),
            Ask::Folder(p) => format!("F0\t{p}\n"),
        });
    }

    pub fn next(&mut self) -> Option<Got> { self.0.next().map(|g| g.unwrap_or(Got::Gone)) }
    pub fn idle(&self) -> bool { self.0.idle() }
    pub fn rest(&mut self) { self.0.rest(); }
    pub fn kill(&mut self) { self.0.kill(); }
}

fn put_pins(w: &mut impl Write, v: &[Pin]) -> std::io::Result<()> {
    w.write_all(&(v.len() as u32).to_le_bytes())?;
    for p in v { for s in [&p.name, &p.path, p.id.aumid.as_ref().unwrap_or(&String::new()), &p.id.exe] { put(w, s.as_bytes())?; } }
    Ok(())
}

fn write_got(w: &mut impl Write, g: &Got) -> std::io::Result<()> {
    match g {
        Got::Pins(v) => { w.write_all(b"P")?; put_pins(w, v)?; }
        Got::Installed(v) => { w.write_all(b"L")?; put_pins(w, v)?; }
        Got::Jump(p, v) => { w.write_all(b"J")?; put(w, p.as_bytes())?; jump::write(w, v)?; }
        Got::Opened(ok) => w.write_all(&[b'O', *ok as u8])?,
        Got::Folder(p) => { w.write_all(b"F")?; put(w, p.as_deref().unwrap_or("").as_bytes())?; }
        Got::Icon(p, n, i) => {
            w.write_all(b"I")?;
            put(w, p.as_bytes())?;
            put(w, n.as_deref().unwrap_or("").as_bytes())?;
            w.write_all(&i.as_ref().map_or(0, |i| i.w).to_le_bytes())?;
            put(w, i.as_ref().map_or(&[], |i| &i.px))?;
        }
        Got::Gone => {}
    }
    w.flush()
}

fn get_pins(r: &mut impl Read) -> Option<Vec<Pin>> {
    (0..get_num(r)?).map(|_| {
        let (name, path, aumid, exe) = (get_text(r)?, get_text(r)?, get_text(r)?, get_text(r)?);
        Some(Pin { name, path, id: Id { aumid: Some(aumid).filter(|a| !a.is_empty()), exe } })
    }).collect()
}

fn read_got(r: &mut impl Read) -> Option<Got> {
    let mut tag = [0];
    r.read_exact(&mut tag).ok()?;
    Some(match tag[0] {
        b'P' => Got::Pins(get_pins(r)?),
        b'L' => Got::Installed(get_pins(r)?),
        b'O' => { r.read_exact(&mut tag).ok()?; Got::Opened(tag[0] != 0) }
        b'J' => Got::Jump(get_text(r)?, jump::read(r)?),
        b'F' => Got::Folder(Some(get_text(r)?).filter(|p| !p.is_empty())),
        b'I' => {
            let (path, name, w, px) = (get_text(r)?, get_text(r)?, get_num(r)?, get(r)?);
            let h = if w > 0 { px.len() as u32 / 4 / w } else { 0 };
            Got::Icon(path, Some(name).filter(|n| !n.is_empty()), (w > 0 && h > 0 && px.len() as u32 == w * h * 4).then_some(Icon { w, h, px }))
        }
        _ => return None,
    })
}

/// Phần chạy trong tiến trình phụ: đọc từng dòng yêu cầu cho tới khi đường vào đóng.
pub fn serve() {
    unsafe { let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE); }
    let mut out = BufWriter::new(std::io::stdout().lock());
    // Hộp hỏi quyền và bảng thuộc tính đứng đợi người dùng, nên mỗi cái một luồng.
    let mut waits = Vec::new();
    for l in std::io::stdin().lines().map_while(|l| l.ok()) {
        let Some((head, arg)) = l.split_once('\t') else { continue };
        let g = unsafe {
            match head.as_bytes()[0] {
                b'P' => Got::Pins(pins(Path::new(arg))),
                b'L' => Got::Installed(installed().unwrap_or_default()),
                b'O' => Got::Opened(launch(arg, "")),
                b'W' => Got::Opened(open_with(arg)),
                b'J' => {
                    let mut p = arg.split('\t').map(String::from);
                    let (path, code, exe) = (p.next().unwrap_or_default(), p.next(), p.next().unwrap_or_default());
                    let v = jump::list(&path, &Id { aumid: code.filter(|c| !c.is_empty()), exe });
                    Got::Jump(path, v)
                }
                b'D' => Got::Opened(act(arg).unwrap_or(false)),
                k @ (b'A' | b'Q') => {
                    let p = arg.to_string();
                    waits.push(std::thread::spawn(move || {
                        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
                        if k == b'A' { jump::admin(&p) } else { jump::about(&p) }
                    }));
                    Got::Opened(true)
                }
                b'F' => Got::Folder(folder(arg).ok()),
                k => Got::Icon(arg.into(), name(arg), icon(arg, head[1..].parse().unwrap_or(48), if k == b'T' { SIIGBF_RESIZETOFIT } else { SIIGBF_ICONONLY }).ok()),
            }
        };
        if write_got(&mut out, &g).is_err() { break; }
    }
    for w in waits { let _ = w.join(); }
}

/// Đường dẫn, file chạy, rồi việc cần làm viết bằng số hệ 16.
unsafe fn act(arg: &str) -> Option<bool> {
    let mut p = arg.split('\t');
    let (path, exe, hex) = (p.next()?, p.next()?, p.next()?);
    let b: Vec<u8> = hex.as_bytes().chunks_exact(2).map(|c| u8::from_str_radix(std::str::from_utf8(c).ok()?, 16).ok()).collect::<Option<_>>()?;
    Some(jump::run(jump::read(&mut &b[..])?.first()?, path, exe))
}

/// Hộp chọn thư mục của Windows.
unsafe fn folder(from: &str) -> Result<String> {
    let d: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
    d.SetOptions(d.GetOptions()? | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM)?;
    d.SetTitle(&windows::core::HSTRING::from(tr!("Chọn nơi lưu", "Choose where to save")))?;
    if let Ok(i) = SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(if from.is_empty() { "shell:My Pictures" } else { from }), None) { let _ = d.SetFolder(&i); }
    d.Show(None)?;
    Ok(take(d.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?))
}

pub unsafe fn take(p: PWSTR) -> String {
    let s = p.to_string().unwrap_or_default();
    CoTaskMemFree(Some(p.0.cast()));
    s
}

unsafe fn aumid(store: &IPropertyStore) -> Option<String> {
    let v = store.GetValue(&PKEY_AppUserModel_ID).ok()?;
    Some(v.to_string()).filter(|s| !s.is_empty())
}

/// Tên để hiện: với file chạy, dùng phần mô tả thay vì tên file.
unsafe fn name(path: &str) -> Option<String> {
    let item: IShellItem2 = SHCreateItemFromParsingName(&HSTRING::from(path), None).ok()?;
    if path.ends_with(".exe") {
        if let Ok(s) = item.GetString(&PKEY_FileDescription) { return Some(take(s)).filter(|s| !s.trim().is_empty()); }
    }
    Some(take(item.GetDisplayName(SIGDN_NORMALDISPLAY).ok()?))
}

/// Windows giữ biểu tượng cũ của một file chạy kể cả khi file đã bị thay, nên sau khi cập nhật vẫn thấy
/// logo cũ. File vừa đổi so với lần chạy trước thì bảo Windows đọc lại biểu tượng, một lần thôi.
pub fn renew_icon(dir: &Path) {
    let Some(now) = std::env::current_exe().ok().and_then(|p| {
        let m = std::fs::metadata(&p).ok()?;
        let at = m.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs();
        Some(format!("{}\n{at} {}\n", p.display(), m.len()))
    }) else { return };
    let file = dir.join("build.txt");
    if std::fs::read_to_string(&file).is_ok_and(|old| old == now) { return; }
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST | SHCNF_FLUSH, None, None); }
    let _ = std::fs::create_dir_all(dir).and_then(|_| std::fs::write(file, now));
}

unsafe fn icon(path: &str, px: i32, how: SIIGBF) -> Result<Icon> {
    let item: IShellItemImageFactory = SHCreateItemFromParsingName(&HSTRING::from(path), None)?;
    let bmp = item.GetImage(SIZE { cx: px, cy: px }, how)?;
    let mut b = BITMAP::default();
    GetObjectW(bmp.into(), std::mem::size_of::<BITMAP>() as i32, Some((&raw mut b).cast()));
    let (w, h) = (b.bmWidth, b.bmHeight.abs());
    let mut out = vec![0u8; (w * h * 4) as usize];
    let mut bi = BITMAPINFO { bmiHeader: BITMAPINFOHEADER {
        biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, ..Default::default()
    }, ..Default::default() };
    let dc = GetDC(None);
    GetDIBits(dc, bmp, 0, h as u32, Some(out.as_mut_ptr().cast()), &mut bi, DIB_RGB_COLORS);
    ReleaseDC(None, dc);
    let _ = DeleteObject(bmp.into());
    // Biểu tượng kiểu cũ không có kênh trong suốt.
    if out.chunks_exact(4).all(|p| p[3] == 0) { out.chunks_exact_mut(4).for_each(|p| p[3] = 255); }
    // Bảo đảm màu đã nhân alpha, nếu không viền sẽ bị sáng.
    if out.chunks_exact(4).any(|p| p[..3].iter().any(|c| *c > p[3])) {
        for p in out.chunks_exact_mut(4) { let a = p[3] as u32; for c in &mut p[..3] { *c = (*c as u32 * a / 255) as u8; } }
    }
    Ok(Icon { w: w as u32, h: h as u32, px: out })
}

/// Danh sách riêng nếu người dùng đã sửa trên thanh này, nếu chưa thì theo taskbar.
unsafe fn pins(file: &Path) -> Vec<Pin> {
    if let Ok(t) = std::fs::read_to_string(file) { return t.lines().filter(|l| !l.trim().is_empty()).filter_map(|l| pin(l.trim())).collect(); }
    let Some(base) = std::env::var_os("APPDATA") else { return Vec::new() };
    let dir = PathBuf::from(base).join("Microsoft\\Internet Explorer\\Quick Launch\\User Pinned\\TaskBar");
    let mut links: Vec<(usize, PathBuf)> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("lnk"))).map(|p| (0, p)).collect();
    let order = taskbar_order();
    for (at, p) in &mut links {
        let name: Vec<u8> = p.file_name().unwrap_or_default().to_string_lossy().encode_utf16().flat_map(u16::to_le_bytes).collect();
        *at = order.windows(name.len().max(1)).position(|w| w == name).unwrap_or(usize::MAX);
    }
    links.sort();
    links.into_iter().filter_map(|(_, p)| pin(&p.to_string_lossy())).collect()
}

/// Dữ liệu nhị phân Explorer dùng để nhớ thứ tự ghim; tên các file .lnk nằm trong đó theo thứ tự.
unsafe fn taskbar_order() -> Vec<u8> {
    use windows::core::w;
    use windows::Win32::System::Registry::*;
    let key = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Taskband");
    let mut n = 0;
    let _ = RegGetValueW(HKEY_CURRENT_USER, key, w!("Favorites"), RRF_RT_REG_BINARY, None, None, Some(&mut n));
    let mut v = vec![0u8; n as usize];
    if n > 0 && RegGetValueW(HKEY_CURRENT_USER, key, w!("Favorites"), RRF_RT_REG_BINARY, None, Some(v.as_mut_ptr().cast()), Some(&mut n)) != ERROR_SUCCESS { v.clear(); }
    v
}

pub unsafe fn pin(path: &str) -> Option<Pin> {
    let item: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(path), None).ok()?;
    let name = take(item.GetDisplayName(SIGDN_NORMALDISPLAY).ok()?);
    let name = name.strip_suffix(".lnk").or(name.strip_suffix(".exe")).unwrap_or(&name).to_string();
    let mut id = Id::default();
    if let Some(a) = path.strip_prefix("shell:AppsFolder\\") {
        id.aumid = Some(a.into());
    } else if path.to_lowercase().ends_with(".lnk") {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        link.cast::<IPersistFile>().ok()?.Load(&HSTRING::from(path), STGM_READ).ok()?;
        id.aumid = link.cast::<IPropertyStore>().ok().and_then(|s| aumid(&s));
        let mut b = [0u16; 1024];
        if link.GetPath(&mut b, std::ptr::null_mut(), 0).is_ok() {
            id.exe = String::from_utf16_lossy(&b[..b.iter().position(|c| *c == 0).unwrap_or(0)]).to_lowercase();
        }
    } else {
        id.exe = path.to_lowercase();
    }
    if id.exe.is_empty() && id.aumid.as_deref() == Some(EXPLORER) { id.exe = explorer(); }
    Some(Pin { name, path: path.into(), id })
}

const EXPLORER: &str = "Microsoft.Windows.Explorer";

pub fn explorer() -> String { format!("{}\\explorer.exe", std::env::var("WINDIR").unwrap_or("C:\\Windows".into())).to_lowercase() }

/// Mọi thứ có trong menu Start.
pub unsafe fn installed() -> Result<Vec<Pin>> {
    let folder: IShellItem = SHCreateItemFromParsingName(windows::core::w!("shell:AppsFolder"), None)?;
    let list: IEnumShellItems = folder.BindToHandler(None, &BHID_EnumItems)?;
    let mut v = Vec::new();
    loop {
        let mut one = [None];
        let mut n = 0;
        if list.Next(&mut one, Some(&mut n)).is_err() || n == 0 { break; }
        let Some(i) = one[0].take() else { break };
        let (Ok(name), Ok(id)) = (i.GetDisplayName(SIGDN_NORMALDISPLAY), i.GetDisplayName(SIGDN_PARENTRELATIVEPARSING)) else { continue };
        let (name, id) = (take(name), take(id));
        if !worth_listing(&name, &id) { continue; }
        v.push(Pin { name, path: format!("shell:AppsFolder\\{id}"), id: Id { aumid: Some(id), exe: String::new() } });
    }
    Ok(v)
}

/// Bỏ các lối tắt gỡ cài đặt, tài liệu và trang web lẫn trong menu Start.
fn worth_listing(name: &str, id: &str) -> bool {
    let (n, id) = (name.to_lowercase(), id.to_lowercase());
    !(id.starts_with("http") || n.starts_with("uninstall") || n.starts_with("gỡ cài") || n.contains("readme")
        || [".url", ".txt", ".chm", ".html", ".htm", ".pdf"].iter().any(|e| id.ends_with(e)))
}

/// Các file thành tham số dòng lệnh. Dấu gạch chéo cuối (gốc ổ đĩa) phải viết đôi, không thì nó nuốt dấu nháy.
fn quoted(files: &[&str]) -> String {
    files.iter().map(|f| format!("\"{f}{}\"", if f.ends_with('\\') { "\\" } else { "" })).collect::<Vec<_>>().join(" ")
}

/// `arg`: đường dẫn ứng dụng, file chạy, rồi các file cần mở, cách nhau bằng dấu tab.
pub unsafe fn open_with(arg: &str) -> bool {
    let mut p = arg.split('\t');
    let (path, exe) = (p.next().unwrap_or(""), p.next().unwrap_or(""));
    let files: Vec<&str> = p.collect();
    let Some(first) = files.first() else { return false };
    if exe == explorer() {
        // File Explorer thì mở thư mục, hoặc chỉ ra chỗ của file.
        return if Path::new(first).is_dir() { launch(first, "") } else { launch(exe, &format!("/select,\"{first}\"")) };
    }
    match path.strip_prefix("shell:AppsFolder\\") {
        // Nhiều file khác loại thì có khi phải đưa từng cái.
        Some(id) if id.contains('!') => activate(id, &files).is_ok() || files.len() > 1 && files.iter().filter(|f| activate(id, &[**f]).is_ok()).count() > 0,
        Some(_) => { let exe = if exe.is_empty() { target(path).unwrap_or_default() } else { exe.into() }; !exe.is_empty() && launch(&exe, &quoted(&files)) }
        None => launch(path, &quoted(&files)),
    }
}

/// File chạy của một ứng dụng trong menu Start.
pub unsafe fn target(path: &str) -> Option<String> {
    let item: IShellItem2 = SHCreateItemFromParsingName(&HSTRING::from(path), None).ok()?;
    item.GetString(&PKEY_Link_TargetParsingPath).ok().map(|s| take(s)).filter(|s| !s.is_empty())
}

/// Ứng dụng từ Microsoft Store không mở bằng file chạy được, phải nhờ Windows gọi.
unsafe fn activate(id: &str, files: &[&str]) -> Result<()> {
    let m: IApplicationActivationManager = CoCreateInstance(&ApplicationActivationManager, None, CLSCTX_LOCAL_SERVER)?;
    let _ = CoAllowSetForegroundWindow(&m, None);
    let ids: Vec<_> = files.iter().map(|f| ILCreateFromPathW(&HSTRING::from(*f))).filter(|i| !i.is_null()).collect();
    let all = SHCreateShellItemArrayFromIDLists(&ids.iter().map(|i| i.cast_const()).collect::<Vec<_>>());
    for i in ids { ILFree(Some(i)); }
    let all = all?;
    if m.ActivateForFile(&HSTRING::from(id), &all, windows::core::w!("open")).is_ok() { return Ok(()); }
    // Như chọn trong "Mở bằng": tìm đúng ứng dụng này trong những ứng dụng nhận loại file đó.
    let ext = Path::new(files[0]).extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    let list = SHAssocEnumHandlers(&HSTRING::from(ext), ASSOC_FILTER_NONE)?;
    loop {
        let mut one = [None];
        let mut n = 0;
        if list.Next(&mut one, Some(&mut n)).is_err() || n == 0 { break; }
        let Some(h) = one[0].take() else { break };
        let own = h.cast::<IObjectWithAppUserModelID>().and_then(|o| o.GetAppID()).map(|a| take(a));
        if own.is_ok_and(|o| o.eq_ignore_ascii_case(id)) {
            let d: IDataObject = all.BindToHandler(None, &BHID_DataObject)?;
            return h.Invoke(&d);
        }
    }
    Err(E_FAIL.into())
}

pub fn launch(path: &str, with: &str) -> bool {
    let (p, a) = (HSTRING::from(path), HSTRING::from(with));
    let mut i = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        // Đưa file mà không được thì đảo tự báo, không để hộp thoại của Windows đứng chờ.
        fMask: SEE_MASK_NOASYNC | if with.is_empty() { 0 } else { SEE_MASK_FLAG_NO_UI },
        lpFile: windows::core::PCWSTR(p.as_ptr()), lpParameters: windows::core::PCWSTR(a.as_ptr()), nShow: SW_SHOWNORMAL.0, ..Default::default()
    };
    unsafe {
        // File chạy hỏng thì Windows cũng tự hiện hộp thoại, trừ khi luồng này nói trước là không cần.
        let mut old = THREAD_ERROR_MODE(0);
        let quiet = !with.is_empty() && SetThreadErrorMode(SEM_FAILCRITICALERRORS, Some(&mut old)).is_ok();
        let ok = ShellExecuteExW(&mut i).is_ok();
        if quiet { let _ = SetThreadErrorMode(old, None); }
        ok
    }
}

/// Các cửa sổ của ứng dụng khác đang nằm chồng lên vùng `r`, kèm chỗ của chúng.
pub fn behind(r: RECT) -> Vec<(isize, RECT)> {
    unsafe extern "system" fn each(h: HWND, out: LPARAM) -> BOOL {
        let (r, out) = &mut *(out.0 as *mut (RECT, Vec<(isize, RECT)>));
        if !IsWindowVisible(h).as_bool() || IsIconic(h).as_bool() { return BOOL(1); }
        // Lớp phủ trong suốt không nhận chuột thì không tính.
        if GetWindowLongW(h, GWL_EXSTYLE) as u32 & WS_EX_TRANSPARENT.0 != 0 { return BOOL(1); }
        let mut b = RECT::default();
        if DwmGetWindowAttribute(h, DWMWA_EXTENDED_FRAME_BOUNDS, (&raw mut b).cast(), size_of::<RECT>() as u32).is_err() { return BOOL(1); }
        if b.left >= r.right || b.right <= r.left || b.top >= r.bottom || b.bottom <= r.top { return BOOL(1); }
        let (mut cloaked, mut pid) = (0u32, 0);
        let _ = DwmGetWindowAttribute(h, DWMWA_CLOAKED, (&raw mut cloaked).cast(), 4);
        GetWindowThreadProcessId(h, Some(&mut pid));
        let mut name = [0u16; 32];
        let n = GetClassNameW(h, &mut name) as usize;
        if cloaked == 0 && pid != std::process::id() && !matches!(String::from_utf16_lossy(&name[..n]).as_str(), "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd") { out.push((h.0 as isize, b)); }
        BOOL(1)
    }
    let mut out = (r, Vec::new());
    unsafe { let _ = EnumWindows(Some(each), LPARAM(&raw mut out as isize)); }
    out.1
}

/// Các cửa sổ mà taskbar sẽ hiện, cửa sổ dùng gần nhất đứng đầu.
pub fn windows(known: &mut HashMap<isize, Id>) -> Vec<(HWND, Id)> {
    unsafe extern "system" fn each(h: HWND, out: LPARAM) -> BOOL {
        if eligible(h) { (*(out.0 as *mut Vec<HWND>)).push(h); }
        BOOL(1)
    }
    let mut v: Vec<HWND> = Vec::new();
    unsafe { let _ = EnumWindows(Some(each), LPARAM(&raw mut v as isize)); }
    known.retain(|k, _| v.iter().any(|h| h.0 as isize == *k));
    v.into_iter().map(|h| (h, known.entry(h.0 as isize).or_insert_with(|| unsafe { identify(h) }).clone())).collect()
}

/// Liệt kê cửa sổ trên một luồng riêng: có ứng dụng đang bận thì Windows trả lời chậm, có khi cả trăm mili
/// giây, mà luồng chính thì phải vẽ đều.
pub struct Lister { ask: Sender<()>, got: Receiver<Vec<(isize, Id)>>,
    /// Đang có một lượt chạy dở, và có ai hỏi thêm trong lúc đó không.
    busy: bool, more: bool }

impl Lister {
    pub fn start(tell: HWND, msg: u32) -> Self {
        let ((ask, asked), (give, got), tell) = (channel::<()>(), channel(), tell.0 as isize);
        let _ = std::thread::Builder::new().stack_size(256 << 10).spawn(move || {
            unsafe { let _ = CoInitializeEx(None, COINIT_MULTITHREADED); }
            let mut known = HashMap::new();
            for () in asked {
                let v = windows(&mut known).into_iter().map(|(h, id)| (h.0 as isize, id)).collect();
                if give.send(v).is_err() { return; }
                unsafe { let _ = PostMessageW(Some(HWND(tell as _)), msg, WPARAM(0), LPARAM(0)); }
            }
        });
        Self { ask, got, busy: false, more: false }
    }

    pub fn ask(&mut self) {
        if self.busy { self.more = true; } else { self.busy = self.ask.send(()).is_ok(); }
    }

    /// Danh sách vừa có. Trong lúc đó có người hỏi nữa thì chạy thêm một lượt.
    pub fn next(&mut self) -> Option<Vec<(HWND, Id)>> {
        let v = self.got.try_recv().ok()?;
        self.busy = false;
        if std::mem::take(&mut self.more) { self.ask(); }
        Some(v.into_iter().map(|(h, id)| (HWND(h as _), id)).collect())
    }
}

unsafe fn eligible(h: HWND) -> bool {
    if !IsWindowVisible(h).as_bool() || GetWindowTextLengthW(h) == 0 { return false; }
    let ex = WINDOW_EX_STYLE(GetWindowLongW(h, GWL_EXSTYLE) as u32);
    if !ex.contains(WS_EX_APPWINDOW) {
        if ex.contains(WS_EX_TOOLWINDOW) || ex.contains(WS_EX_NOACTIVATE) { return false; }
        if GetWindow(h, GW_OWNER).is_ok_and(|o| !o.is_invalid()) { return false; }
    }
    let mut cloaked = 0u32;
    let _ = DwmGetWindowAttribute(h, DWMWA_CLOAKED, (&raw mut cloaked).cast(), 4);
    cloaked == 0 || crate::bloom::growing(h)
}

/// Mã AUMID mà cửa sổ tự khai.
pub fn code(h: HWND) -> Option<String> { unsafe { SHGetPropertyStoreForWindow::<IPropertyStore>(h).ok().and_then(|s| aumid(&s)) } }

pub unsafe fn identify(h: HWND) -> Id {
    let aumid = code(h);
    let exe = exe(h);
    // Cửa sổ thư mục không tự khai mã, nên gán đúng mã của biểu tượng ghim.
    let aumid = aumid.or_else(|| (exe == explorer()).then(|| EXPLORER.into()));
    Id { aumid, exe }
}

/// Tiêu đề các cửa sổ đang hiện của những ứng dụng được chọn. Chạy đều đặn nên chỉ hỏi file chạy
/// một lần cho mỗi cửa sổ.
pub fn titled(known: &mut HashMap<isize, bool>, want: impl Fn(&str) -> bool) -> Vec<(HWND, String, bool)> {
    unsafe extern "system" fn each(h: HWND, out: LPARAM) -> BOOL {
        if IsWindowVisible(h).as_bool() && GetWindowTextLengthW(h) > 0 { (*(out.0 as *mut Vec<HWND>)).push(h); }
        BOOL(1)
    }
    let mut v: Vec<HWND> = Vec::new();
    unsafe { let _ = EnumWindows(Some(each), LPARAM(&raw mut v as isize)); }
    known.retain(|k, _| v.iter().any(|h| h.0 as isize == *k));
    v.into_iter().filter(|h| *known.entry(h.0 as isize).or_insert_with(|| want(&exe(*h)))).map(|h| (h, title(h), unsafe { IsIconic(h).as_bool() })).collect()
}

/// File chạy của cửa sổ, chữ thường.
pub fn exe(h: HWND) -> String {
    let (mut pid, mut exe) = (0, String::new());
    unsafe {
        GetWindowThreadProcessId(h, Some(&mut pid));
        if let Ok(p) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) {
            let (mut b, mut n) = ([0u16; 1024], 1024);
            if QueryFullProcessImageNameW(p, PROCESS_NAME_WIN32, PWSTR(b.as_mut_ptr()), &mut n).is_ok() {
                exe = String::from_utf16_lossy(&b[..n as usize]).to_lowercase();
            }
            let _ = CloseHandle(p);
        }
    }
    exe
}

pub fn title(h: HWND) -> String {
    let mut b = [0u16; 256];
    let n = unsafe { GetWindowTextW(h, &mut b) };
    String::from_utf16_lossy(&b[..n.max(0) as usize])
}

/// Bỏ dấu và viết thường, để gõ "may tinh" cũng ra "Máy tính".
pub fn fold(s: &str) -> String {
    use windows::Win32::Globalization::{FoldStringW, MAP_COMPOSITE};
    let src: Vec<u16> = s.to_lowercase().encode_utf16().collect();
    if src.is_empty() { return String::new(); }
    let mut out = vec![0u16; src.len() * 4 + 8];
    let n = unsafe { FoldStringW(MAP_COMPOSITE, &src, Some(&mut out)) };
    String::from_utf16_lossy(&out[..n.max(0) as usize]).chars().filter(|c| !('\u{300}'..='\u{36f}').contains(c)).map(|c| if c == 'đ' { 'd' } else { c }).collect()
}

/// Tên gọi tiếng Việt của các ứng dụng có sẵn, cho Windows chạy bằng tiếng Anh.
const ALIASES: [(&str, &str); 24] = [
    ("calculator", "may tinh"), ("camera", "may anh"), ("clock", "dong ho bao thuc"), ("calendar", "lich"),
    ("file explorer", "thu muc quan ly tep"), ("settings", "cai dat"), ("photos", "anh hinh anh"), ("paint", "ve tranh"),
    ("notepad", "ghi chu so tay"), ("sticky notes", "ghi chu dan"), ("snipping tool", "chup man hinh"), ("weather", "thoi tiet"),
    ("maps", "ban do"), ("mail", "thu dien tu"), ("microsoft store", "cua hang ung dung"), ("task manager", "quan ly tac vu"),
    ("control panel", "bang dieu khien"), ("voice recorder", "ghi am"), ("sound recorder", "ghi am"), ("media player", "nghe nhac xem phim"),
    ("magnifier", "kinh lup"), ("remote desktop connection", "dieu khien tu xa"), ("windows security", "bao mat diet virus"), ("character map", "ky tu dac biet"),
];

pub fn alias(name: &str) -> &'static str { ALIASES.iter().find(|a| a.0 == name).map_or("", |a| a.1) }

/// Điểm khớp giữa tên ứng dụng và chữ đang gõ (cả hai đã bỏ dấu); None là không khớp.
pub fn score(name: &str, q: &str) -> Option<i32> {
    if q.is_empty() { return Some(0); }
    if name.starts_with(q) { return Some(100); }
    let words: Vec<&str> = name.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
    if words.iter().any(|w| w.starts_with(q)) { return Some(80); }
    // Chữ cái đầu: "vsc" ra "Visual Studio Code".
    let first: String = words.iter().filter_map(|w| w.chars().next()).collect();
    if q.len() > 1 && first.starts_with(q) { return Some(70); }
    if name.contains(q) { return Some(50); }
    let mut rest = name.chars();
    (q.len() > 2 && q.chars().filter(|c| *c != ' ').all(|c| rest.any(|n| n == c))).then_some(20)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dropped_files_become_arguments() {
        assert_eq!(quoted(&[r"C:\Ảnh mèo.png", r"D:\a.txt"]), r#""C:\Ảnh mèo.png" "D:\a.txt""#);
        assert_eq!(quoted(&[r"D:\"]), r#""D:\\""#);
    }

    #[test]
    fn search_ignores_accents_and_understands_initials() {
        assert_eq!(fold("Máy Tính Đẹp"), "may tinh dep");
        let s = |n: &str, q: &str| score(&fold(n), &fold(q));
        assert!(s("Visual Studio Code", "vsc") > s("Visual Studio Code", "ode"));
        assert!(s("Máy tính", "may") > s("Xem máy", "may"));
        assert_eq!(s("Paint", "zalo"), None);
        assert_eq!(score(alias("calculator"), &fold("Máy tính")), Some(100));
    }

    #[test]
    fn web_apps_stay_apart_from_their_browser() {
        let id = |a: Option<&str>, e: &str| Id { aumid: a.map(Into::into), exe: e.into() };
        assert!(id(Some("MSEdge"), "msedge.exe").same(&id(Some("msedge"), "")));
        assert!(!id(Some("MSEdge"), "msedge.exe").same(&id(Some("MSEdge._crx_1"), "msedge.exe")));
        assert!(id(None, "code.exe").same(&id(Some("x"), "code.exe")));
        assert!(!id(None, "").same(&id(None, "")));
    }

    #[test]
    fn helper_messages_survive_the_pipe() {
        let pin = Pin { name: "Máy tính".into(), path: "a.lnk".into(), id: Id { aumid: None, exe: "a.exe".into() } };
        let mut b = Vec::new();
        write_got(&mut b, &Got::Pins(vec![pin.clone()])).unwrap();
        write_got(&mut b, &Got::Icon("x".into(), None, Some(Icon { w: 2, h: 1, px: vec![7; 8] }))).unwrap();
        write_got(&mut b, &Got::Opened(true)).unwrap();
        let mut r = &b[..];
        assert!(matches!(read_got(&mut r), Some(Got::Pins(v)) if v == [pin]));
        assert!(matches!(read_got(&mut r), Some(Got::Icon(p, None, Some(i))) if p == "x" && (i.w, i.h, i.px.len()) == (2, 1, 8)));
        assert!(matches!(read_got(&mut r), Some(Got::Opened(true))));
        assert!(read_got(&mut r).is_none());
    }

    #[test]
    fn hides_clutter() {
        assert!(!worth_listing("Uninstall X", "x") && !worth_listing("Trang chủ", "https://a.b") && worth_listing("Zalo", "com.vng.zalo"));
    }
}
