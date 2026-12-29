//! Nội dung kéo vào đảo, khay giữ tạm, và kéo từ khay ra ngoài.
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::fs;
use std::io::Write;
use std::mem::{size_of, ManuallyDrop};
use std::path::{Path, PathBuf};
use windows::core::{implement, w, Error, Ref, Result, BOOL, GUID, HRESULT, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::Memory::*;
use windows::Win32::System::Ole::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::SystemServices::{MK_LBUTTON, MODIFIERKEYS_FLAGS};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

/// Số mục tối đa trên khay và trong một lần kéo.
const MAX: usize = 20;
/// Không nhận ảnh hay file tải từ web lớn hơn mức này.
const MAX_BYTES: u64 = 200 << 20;

/// Một file, hoặc một đoạn chữ (đã được ghi ra file .txt để kéo đi đâu cũng được).
#[derive(Clone, PartialEq, Debug)]
pub struct Item { pub path: PathBuf, pub text: Option<String> }

impl Item {
    pub fn name(&self) -> String {
        match &self.text {
            Some(t) => t.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(80).collect(),
            None => self.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
        }
    }
    pub fn image(&self) -> bool {
        let e = self.path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
        ["png", "jpg", "jpeg", "gif", "webp", "bmp", "avif", "heic", "tif", "tiff", "svg"].contains(&e.as_str())
    }
}

/// Tên gọi chung của những thứ đang cầm.
pub fn title(v: &[Item]) -> String {
    match v { [one] => one.name(), _ => trf!("{} mục", "{} items", v.len()) }
}

#[derive(PartialEq, Debug)]
pub enum Ev {
    /// Tên của thứ đang được kéo vào.
    Enter(String),
    /// Vị trí chuột trên màn hình.
    Over(i32, i32),
    Leave,
    Drop(i32, i32, Vec<Item>),
}

thread_local!(static EVENTS: RefCell<VecDeque<Ev>> = const { RefCell::new(VecDeque::new()) });
// Việc kéo thả trên thanh ứng dụng có hàng đợi riêng.
thread_local!(static BAR: RefCell<VecDeque<Ev>> = const { RefCell::new(VecDeque::new()) });
thread_local! {
    /// Chỗ chuột đang đứng có nhận được không; vòng lặp chính cập nhật.
    pub static ACCEPT: Cell<bool> = const { Cell::new(true) };
    /// Đang kéo từ chính khay ra.
    static OURS: Cell<bool> = const { Cell::new(false) };
}

pub fn next_event() -> Option<Ev> { EVENTS.with_borrow_mut(|q| q.pop_front()) }
pub fn next_bar() -> Option<Ev> { BAR.with_borrow_mut(|q| q.pop_front()) }
fn push(bar: bool, e: Ev) {
    if bar { &BAR } else { &EVENTS }.with_borrow_mut(|q| match (q.back_mut(), &e) {
        (Some(last @ Ev::Over(..)), Ev::Over(..)) => *last = e,
        _ => q.push_back(e),
    });
}

pub struct Shelf { file: PathBuf, own: PathBuf, pub items: Vec<Item> }

impl Shelf {
    pub fn load(dir: &Path) -> Self {
        let (file, own) = (dir.join("shelf.txt"), dir.join("shelf"));
        let items: Vec<Item> = fs::read_to_string(&file).unwrap_or_default().lines().map(PathBuf::from).filter(|p| p.exists()).take(MAX).map(|path| {
            let note = path.starts_with(&own) && path.extension().is_some_and(|e| e == "txt");
            Item { text: if note { fs::read_to_string(&path).ok() } else { None }, path }
        }).collect();
        // Dọn các bản tạm của lần chạy trước không còn trên khay. Chỉ trong thư mục riêng này.
        for f in fs::read_dir(&own).into_iter().flatten().flatten() {
            if !items.iter().any(|i| i.path == f.path()) { let _ = fs::remove_file(f.path()); }
        }
        Self { file, own, items }
    }

    pub fn folder(&self) -> &Path { &self.own }

    pub fn add(&mut self, new: &[Item]) {
        for n in new {
            self.items.retain(|i| i.path != n.path);
            self.items.insert(0, n.clone());
        }
        self.items.truncate(MAX);
        self.save();
    }

    /// Bỏ khỏi khay; file gốc của người dùng không bị đụng tới.
    pub fn remove(&mut self, gone: &[Item]) {
        self.items.retain(|i| !gone.contains(i));
        self.save();
    }

    fn save(&self) {
        let t: String = self.items.iter().map(|i| format!("{}\n", i.path.display())).collect();
        if let Err(e) = fs::write(&self.file, t) { crate::log::line(&format!("Không lưu được khay: {e}")); }
    }
}

/// Tên file hợp lệ trên Windows.
fn clean(name: &str) -> String {
    let s: String = name.chars().map(|c| if c.is_control() || "<>:\"/\\|?*".contains(c) { ' ' } else { c }).collect();
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    let (stem, ext) = match s.rsplit_once('.') { Some((a, b)) if b.len() <= 8 && !b.contains(' ') => (a, format!(".{b}")), _ => (s.as_str(), String::new()) };
    let stem: String = stem.chars().take(80).collect();
    let stem = stem.trim_matches([' ', '.']);
    let base = stem.split('.').next().unwrap_or("").to_uppercase();
    let device = ["CON", "PRN", "AUX", "NUL"].contains(&base.as_str())
        || (base.len() == 4 && (base.starts_with("COM") || base.starts_with("LPT")) && base.ends_with(|c: char| c.is_ascii_digit()));
    match (stem.is_empty(), device) { (true, _) => trf!("tệp{ext}", "file{ext}"), (_, true) => format!("_{stem}{ext}"), _ => format!("{stem}{ext}") }
}

/// Mở file mới, thêm số nếu trùng tên. Không bao giờ ghi đè.
fn fresh(dir: &Path, name: &str) -> std::io::Result<(PathBuf, fs::File)> {
    fs::create_dir_all(dir)?;
    let name = clean(name);
    let (stem, ext) = match name.rsplit_once('.') { Some((a, b)) if !a.is_empty() => (a.to_string(), format!(".{b}")), _ => (name, String::new()) };
    let mut n = 1;
    loop {
        let p = dir.join(if n == 1 { format!("{stem}{ext}") } else { format!("{stem} ({n}){ext}") });
        match fs::OpenOptions::new().write(true).create_new(true).open(&p) {
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && n < 1000 => n += 1,
            r => return r.map(|f| (p, f)),
        }
    }
}

/// Chép hình và các file khác vào hai thư mục người dùng chọn; chưa chọn thì là Ảnh và Tải xuống.
/// Trả về tên nơi đã lưu.
pub fn save_copies(items: &[Item], own: [&Path; 2], test: Option<&Path>) -> std::io::Result<String> {
    // Thư mục đã chọn có thể vừa bị xoá, hoặc nằm trên ổ đã rút ra.
    let own = own.map(|p| Some(p).filter(|p| p.is_dir()));
    let pick = |i: &Item| own[if i.image() { 0 } else { 1 }];
    let known = |id: &GUID| unsafe {
        let p = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None)?;
        let s = p.to_string().map(PathBuf::from).map_err(|_| Error::from(E_FAIL));
        CoTaskMemFree(Some(p.0 as _));
        s
    };
    for i in items {
        let to = match (pick(i), test) { (Some(o), _) => o.to_path_buf(), (_, Some(t)) => t.to_path_buf(), _ => known(if i.image() { &FOLDERID_Pictures } else { &FOLDERID_Downloads })? };
        if i.path.is_dir() { return Err(std::io::Error::other("thư mục")); }
        let (p, mut out) = fresh(&to, &i.path.file_name().unwrap_or_default().to_string_lossy())?;
        if let Err(e) = fs::File::open(&i.path).and_then(|mut f| std::io::copy(&mut f, &mut out)) {
            drop(out);
            let _ = fs::remove_file(p);
            return Err(e);
        }
    }
    let mut places: Vec<String> = Vec::new();
    for (i, usual) in [(true, tr!("Ảnh", "Pictures")), (false, tr!("Tải xuống", "Downloads"))] {
        if !items.iter().any(|x| x.image() == i) { continue; }
        let p = own[if i { 0 } else { 1 }].map_or(usual.into(), |p| p.file_name().unwrap_or(p.as_os_str()).to_string_lossy().into_owned());
        if !places.contains(&p) { places.push(p); }
    }
    Ok(places.join(tr!(" và ", " and ")))
}

fn wide(p: &Path) -> Vec<u16> { use std::os::windows::ffi::OsStrExt; p.as_os_str().encode_wide().chain([0]).collect() }

/// Danh sách file theo dạng CF_HDROP.
fn hdrop(paths: &[PathBuf]) -> Vec<u8> {
    let head = DROPFILES { pFiles: size_of::<DROPFILES>() as u32, fWide: true.into(), ..Default::default() };
    let mut v = unsafe { std::slice::from_raw_parts((&raw const head).cast::<u8>(), size_of::<DROPFILES>()) }.to_vec();
    for c in paths.iter().flat_map(|p| wide(p)).chain([0]) { v.extend(c.to_le_bytes()); }
    v
}
fn utf16(s: &str) -> Vec<u8> { s.replace("\r\n", "\n").replace('\n', "\r\n").encode_utf16().chain([0]).flat_map(|c| c.to_le_bytes()).collect() }

unsafe fn global(b: &[u8]) -> Result<HGLOBAL> {
    let h = GlobalAlloc(GMEM_MOVEABLE, b.len())?;
    let p = GlobalLock(h);
    if p.is_null() { return Err(E_OUTOFMEMORY.into()); }
    std::ptr::copy_nonoverlapping(b.as_ptr(), p.cast(), b.len());
    let _ = GlobalUnlock(h);
    Ok(h)
}

/// Các dạng dữ liệu đưa ra ngoài: danh sách file, và chữ nếu tất cả đều là chữ.
fn payload(items: &[Item]) -> (Vec<PathBuf>, Option<String>) {
    let text: Option<Vec<&str>> = items.iter().map(|i| i.text.as_deref()).collect();
    (items.iter().map(|i| i.path.clone()).collect(), text.map(|t| t.join("\n")))
}

/// `owner` phải là cửa sổ của tiến trình này, nếu không Windows từ chối dữ liệu.
pub fn to_clipboard(owner: HWND, items: &[Item]) -> Result<()> {
    let (paths, text) = payload(items);
    unsafe {
        // Phần mềm khác có thể đang giữ clipboard trong chốc lát.
        let mut tries = 0;
        while let Err(e) = OpenClipboard(Some(owner)) {
            tries += 1;
            if tries > 20 { return Err(e); }
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
        let r = EmptyClipboard().and_then(|_| {
            let (kind, bytes) = match &text { Some(t) => (CF_UNICODETEXT, utf16(t)), None => (CF_HDROP, hdrop(&paths)) };
            SetClipboardData(kind.0 as u32, Some(HANDLE(global(&bytes)?.0))).map(|_| ())
        });
        let _ = CloseClipboard();
        r
    }
}

fn wants(cf: u16, lindex: i32, tymed: TYMED) -> FORMATETC {
    FORMATETC { cfFormat: cf, ptd: std::ptr::null_mut(), dwAspect: DVASPECT_CONTENT.0, lindex, tymed: tymed.0 as u32 }
}
fn format(name: PCWSTR) -> u16 { unsafe { RegisterClipboardFormatW(name) as u16 } }

struct Medium(STGMEDIUM);
impl std::ops::Drop for Medium { fn drop(&mut self) { unsafe { ReleaseStgMedium(&mut self.0) } } }

unsafe fn has(d: &IDataObject, f: FORMATETC) -> bool { d.QueryGetData(&f) == S_OK }

/// Chép nội dung một vùng nhớ chung ra.
unsafe fn bytes(h: HGLOBAL) -> Vec<u8> {
    let (n, p) = (GlobalSize(h), GlobalLock(h) as *const u8);
    if p.is_null() { return Vec::new(); }
    let v = std::slice::from_raw_parts(p, n).to_vec();
    let _ = GlobalUnlock(h);
    v
}

unsafe fn text(d: &IDataObject) -> Option<String> {
    let m = Medium(d.GetData(&wants(CF_UNICODETEXT.0, -1, TYMED_HGLOBAL)).ok()?);
    let b: Vec<u16> = bytes(m.0.u.hGlobal).chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|c| *c != 0).collect();
    Some(String::from_utf16_lossy(&b).replace("\r\n", "\n")).filter(|s| !s.trim().is_empty())
}

unsafe fn files(d: &IDataObject) -> Vec<PathBuf> {
    let Ok(m) = d.GetData(&wants(CF_HDROP.0, -1, TYMED_HGLOBAL)).map(Medium) else { return Vec::new() };
    let h = HDROP(m.0.u.hGlobal.0);
    (0..DragQueryFileW(h, u32::MAX, None).min(MAX as u32)).filter_map(|i| {
        let mut b = vec![0u16; DragQueryFileW(h, i, None) as usize + 1];
        let n = DragQueryFileW(h, i, Some(&mut b)) as usize;
        use std::os::windows::ffi::OsStringExt;
        (n > 0).then(|| std::ffi::OsString::from_wide(&b[..n]).into())
    }).collect()
}

/// Tên các file chưa có trên đĩa: ảnh kéo từ trình duyệt, tệp đính kèm trong thư.
/// Liên kết cũng tới dưới dạng file .url; lúc đó địa chỉ dạng chữ hữu ích hơn.
unsafe fn virtual_files(d: &IDataObject) -> Vec<String> {
    let Ok(m) = d.GetData(&wants(format(CFSTR_FILEDESCRIPTORW), -1, TYMED_HGLOBAL)).map(Medium) else { return Vec::new() };
    let b = bytes(m.0.u.hGlobal);
    if b.len() < 4 { return Vec::new(); }
    let n = u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize;
    b[4..].chunks_exact(size_of::<FILEDESCRIPTORW>()).take(n.min(MAX)).map(|c| {
        let f = std::ptr::read_unaligned(c.as_ptr().cast::<FILEDESCRIPTORW>());
        let name = { f.cFileName };
        String::from_utf16_lossy(&name[..name.iter().position(|c| *c == 0).unwrap_or(name.len())])
    }).filter(|n| !n.to_lowercase().ends_with(".url")).collect()
}

unsafe fn fetch(d: &IDataObject, i: usize, name: &str, dir: &Path) -> std::io::Result<PathBuf> {
    let cf = format(CFSTR_FILECONTENTS);
    let m = Medium(d.GetData(&wants(cf, i as i32, TYMED(TYMED_ISTREAM.0 | TYMED_HGLOBAL.0)))?);
    let (path, mut out) = fresh(dir, name)?;
    let done = if m.0.tymed == TYMED_HGLOBAL.0 as u32 {
        out.write_all(&bytes(m.0.u.hGlobal))
    } else if let (true, Some(s)) = (m.0.tymed == TYMED_ISTREAM.0 as u32, &*m.0.u.pstm) {
        let _ = s.Seek(0, STREAM_SEEK_SET, None);
        let (mut b, mut all) = (vec![0u8; 256 << 10], 0u64);
        loop {
            let mut n = 0;
            if let Err(e) = s.Read(b.as_mut_ptr().cast(), b.len() as u32, Some(&mut n)).ok() { break Err(e.into()); }
            if n == 0 { break if all > 0 { Ok(()) } else { Err(std::io::Error::other("rỗng")) }; }
            all += n as u64;
            if all > MAX_BYTES { break Err(std::io::Error::other("quá lớn")); }
            if let Err(e) = out.write_all(&b[..n as usize]) { break Err(e); }
        }
    } else { Err(std::io::Error::other("dạng lạ")) };
    drop(out);
    if let Err(e) = done { let _ = fs::remove_file(&path); return Err(e); }
    Ok(path)
}

/// Lấy hẳn nội dung khi được thả.
unsafe fn take(d: &IDataObject, dir: &Path) -> Vec<Item> {
    let f = files(d);
    if !f.is_empty() { return f.into_iter().map(|path| Item { path, text: None }).collect(); }
    let v: Vec<Item> = virtual_files(d).iter().enumerate().filter_map(|(i, n)| match fetch(d, i, n, dir) {
        Ok(path) => Some(Item { path, text: None }),
        Err(e) => { crate::log::line(&format!("Không lấy được nội dung kéo vào: {e}")); None }
    }).collect();
    if !v.is_empty() { return v; }
    text(d).and_then(|t| {
        let name: String = t.split_whitespace().take(6).collect::<Vec<_>>().join(" ").replace('.', " ").chars().take(40).collect();
        let (path, mut f) = fresh(dir, &format!("{name}.txt")).ok()?;
        f.write_all(t.as_bytes()).ok()?;
        Some(Item { path, text: Some(t) })
    }).into_iter().collect()
}

/// Tên thứ đang kéo, chưa tải nội dung.
unsafe fn peek(d: &IDataObject) -> Option<String> {
    let mut names = files(d).iter().map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()).collect::<Vec<_>>();
    if names.is_empty() { names = virtual_files(d); }
    match names.as_slice() {
        [] if has(d, wants(CF_UNICODETEXT.0, -1, TYMED_HGLOBAL)) => text(d).map(|t| t.split_whitespace().take(12).collect::<Vec<_>>().join(" ")),
        [] => None,
        [one] => Some(one.clone()),
        v => Some(trf!("{} mục", "{} items", v.len())),
    }
}

/// Chỉ chép, không bao giờ nhận kiểu "di chuyển" để file gốc không bị xoá.
fn effect(allowed: DROPEFFECT, ok: bool) -> DROPEFFECT {
    [DROPEFFECT_COPY, DROPEFFECT_LINK].into_iter().find(|e| ok && allowed.0 & e.0 != 0).unwrap_or(DROPEFFECT_NONE)
}

#[implement(IDropTarget)]
struct Target {
    dir: PathBuf, useful: Cell<bool>,
    /// Của thanh ứng dụng: chỉ nhận file có thật trên đĩa. Bản tạm bị dọn ở lần chạy sau, mở ra sửa là mất.
    bar: bool,
}

impl IDropTarget_Impl for Target_Impl {
    fn DragEnter(&self, d: Ref<IDataObject>, _: MODIFIERKEYS_FLAGS, pt: &POINTL, e: *mut DROPEFFECT) -> Result<()> {
        let name = if OURS.get() { None } else { d.as_ref().filter(|d| !self.bar || unsafe { !files(d).is_empty() }).and_then(|d| unsafe { peek(d) }) };
        self.useful.set(name.is_some());
        ACCEPT.set(true);
        unsafe { *e = effect(*e, name.is_some()); }
        if let Some(n) = name { push(self.bar, Ev::Enter(n)); push(self.bar, Ev::Over(pt.x, pt.y)); }
        Ok(())
    }
    fn DragOver(&self, _: MODIFIERKEYS_FLAGS, pt: &POINTL, e: *mut DROPEFFECT) -> Result<()> {
        unsafe { *e = effect(*e, self.useful.get() && ACCEPT.get()); }
        if self.useful.get() { push(self.bar, Ev::Over(pt.x, pt.y)); }
        Ok(())
    }
    fn DragLeave(&self) -> Result<()> {
        if self.useful.replace(false) { push(self.bar, Ev::Leave); }
        Ok(())
    }
    fn Drop(&self, d: Ref<IDataObject>, _: MODIFIERKEYS_FLAGS, pt: &POINTL, e: *mut DROPEFFECT) -> Result<()> {
        let ok = self.useful.replace(false);
        unsafe { *e = effect(*e, ok); }
        if ok { push(self.bar, Ev::Drop(pt.x, pt.y, d.as_ref().map(|d| unsafe { take(d, &self.dir) }).unwrap_or_default())); }
        Ok(())
    }
}

pub fn listen(hwnd: HWND, dir: &Path, bar: bool) -> Result<()> {
    let t: IDropTarget = Target { dir: dir.into(), useful: Cell::new(false), bar }.into();
    unsafe { RegisterDragDrop(hwnd, &t) }
}
pub fn stop(hwnd: HWND) { unsafe { let _ = RevokeDragDrop(hwnd); } }

#[implement(IDataObject)]
struct Source { paths: Vec<PathBuf>, text: Option<String> }

impl Source {
    fn data(&self, f: &FORMATETC) -> Option<Vec<u8>> {
        if f.tymed & TYMED_HGLOBAL.0 as u32 == 0 { return None; }
        if f.cfFormat == CF_HDROP.0 { return Some(hdrop(&self.paths)); }
        self.text.as_ref().filter(|_| f.cfFormat == CF_UNICODETEXT.0).map(|t| utf16(t))
    }
}

impl IDataObject_Impl for Source_Impl {
    fn GetData(&self, f: *const FORMATETC) -> Result<STGMEDIUM> {
        let b = self.data(unsafe { &*f }).ok_or(Error::from(DV_E_FORMATETC))?;
        Ok(STGMEDIUM { tymed: TYMED_HGLOBAL.0 as u32, u: STGMEDIUM_0 { hGlobal: unsafe { global(&b)? } }, pUnkForRelease: ManuallyDrop::new(None) })
    }
    fn GetDataHere(&self, _: *const FORMATETC, _: *mut STGMEDIUM) -> Result<()> { Err(E_NOTIMPL.into()) }
    fn QueryGetData(&self, f: *const FORMATETC) -> HRESULT { if self.data(unsafe { &*f }).is_some() { S_OK } else { DV_E_FORMATETC } }
    fn GetCanonicalFormatEtc(&self, _: *const FORMATETC, out: *mut FORMATETC) -> HRESULT { unsafe { (*out).ptd = std::ptr::null_mut(); } E_NOTIMPL }
    fn SetData(&self, _: *const FORMATETC, _: *const STGMEDIUM, _: BOOL) -> Result<()> { Err(E_NOTIMPL.into()) }
    fn EnumFormatEtc(&self, way: u32) -> Result<IEnumFORMATETC> {
        if way != DATADIR_GET.0 as u32 { return Err(E_NOTIMPL.into()); }
        let mut v = vec![wants(CF_HDROP.0, -1, TYMED_HGLOBAL)];
        if self.text.is_some() { v.push(wants(CF_UNICODETEXT.0, -1, TYMED_HGLOBAL)); }
        unsafe { SHCreateStdEnumFmtEtc(&v) }
    }
    fn DAdvise(&self, _: *const FORMATETC, _: u32, _: Ref<IAdviseSink>) -> Result<u32> { Err(OLE_E_ADVISENOTSUPPORTED.into()) }
    fn DUnadvise(&self, _: u32) -> Result<()> { Err(OLE_E_ADVISENOTSUPPORTED.into()) }
    fn EnumDAdvise(&self) -> Result<IEnumSTATDATA> { Err(OLE_E_ADVISENOTSUPPORTED.into()) }
}

/// Hình nhỏ bay theo chuột trong lúc kéo ra. Chuột đi xuyên qua nó.
struct Ghost(HWND);

impl Ghost {
    /// `px`: điểm ảnh BGRA đã nhân alpha.
    fn new(w: i32, h: i32, px: &[u8]) -> Option<Self> {
        unsafe {
            let ex = WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
            let g = Self(CreateWindowExW(ex, w!("Static"), None, WS_POPUP, 0, 0, w, h, None, None, None, None).ok()?);
            let bi = BITMAPINFO { bmiHeader: BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, ..Default::default() }, ..Default::default() };
            let mut bits = std::ptr::null_mut();
            let bmp = CreateDIBSection(None, &bi, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
            std::ptr::copy_nonoverlapping(px.as_ptr(), bits.cast(), px.len().min((w * h * 4) as usize));
            let dc = CreateCompatibleDC(None);
            let old = SelectObject(dc, bmp.into());
            let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, SourceConstantAlpha: 235, AlphaFormat: AC_SRC_ALPHA as u8, ..Default::default() };
            let _ = UpdateLayeredWindow(g.0, None, None, Some(&SIZE { cx: w, cy: h }), Some(dc), Some(&POINT::default()), COLORREF(0), Some(&blend), ULW_ALPHA);
            SelectObject(dc, old);
            let _ = (DeleteDC(dc), DeleteObject(bmp.into()));
            g.follow();
            let _ = ShowWindow(g.0, SW_SHOWNOACTIVATE);
            Some(g)
        }
    }
    fn follow(&self) {
        let mut p = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut p);
            let _ = SetWindowPos(self.0, Some(HWND_TOPMOST), p.x + 14, p.y + 18, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE);
        }
    }
}
impl std::ops::Drop for Ghost { fn drop(&mut self) { unsafe { let _ = DestroyWindow(self.0); } } }

#[implement(IDropSource)]
struct Hand(Option<Ghost>);

impl IDropSource_Impl for Hand_Impl {
    fn QueryContinueDrag(&self, esc: BOOL, keys: MODIFIERKEYS_FLAGS) -> HRESULT {
        if esc.as_bool() { DRAGDROP_S_CANCEL } else if keys.0 & MK_LBUTTON.0 == 0 { DRAGDROP_S_DROP } else { S_OK }
    }
    fn GiveFeedback(&self, _: DROPEFFECT) -> HRESULT {
        if let Some(g) = &self.0 { g.follow(); }
        DRAGDROP_S_USEDEFAULTCURSORS
    }
}

/// Kéo từ khay ra ngoài; chờ tới khi thả. Trả về true nếu có nơi đã nhận.
/// Không dùng SHDoDragDrop: nó nạp gần 20 MB thư viện Shell vào đảo.
pub fn drag_out(items: &[Item], look: Option<(u32, u32, &[u8])>) -> bool {
    let (paths, text) = payload(items);
    let d: IDataObject = Source { paths, text }.into();
    let hand: IDropSource = Hand(look.and_then(|(w, h, px)| Ghost::new(w as i32, h as i32, px))).into();
    let mut e = DROPEFFECT_NONE;
    OURS.set(true);
    let r = unsafe { DoDragDrop(&d, &hand, DROPEFFECT_COPY, &mut e) };
    OURS.set(false);
    r == DRAGDROP_S_DROP && e != DROPEFFECT_NONE
}

/// Cửa sổ ẩn để làm chủ clipboard trong tiến trình phụ.
pub fn owner() -> Result<HWND> {
    unsafe { CreateWindowExW(WINDOW_EX_STYLE(0), w!("Static"), None, WINDOW_STYLE(0), 0, 0, 0, 0, Some(HWND_MESSAGE), None, None, None) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_safe_and_never_overwrite() {
        assert_eq!(clean("a/b:c?.png"), "a b c .png".replace(" .", "."));
        assert_eq!(clean("..\\..\\x.exe"), "x.exe");
        assert_eq!(clean("CON.txt"), "_CON.txt");
        assert_eq!(clean("***"), "tệp");
        let d = std::env::temp_dir().join(format!("dw-test-{}", std::process::id()));
        let (a, b) = (fresh(&d, "x.png").unwrap().0, fresh(&d, "x.png").unwrap().0);
        assert_ne!(a, b);
        assert_eq!(b.file_name().unwrap(), "x (2).png");
        for f in [a, b] { fs::remove_file(f).unwrap(); }
        fs::remove_dir(d).unwrap();
    }

    #[test]
    fn never_accepts_a_move() {
        assert_eq!(effect(DROPEFFECT_MOVE, true), DROPEFFECT_NONE);
        assert_eq!(effect(DROPEFFECT(3), true), DROPEFFECT_COPY);
        assert_eq!(effect(DROPEFFECT_COPY, false), DROPEFFECT_NONE);
    }

    #[test]
    fn copies_go_where_the_user_chose() {
        let d = std::env::temp_dir().join(format!("dw-save-{}", std::process::id()));
        let (own, files, test, none) = (d.join("ảnh của tôi"), d.join("tệp"), d.join("khác"), PathBuf::new());
        for p in [&own, &files] { fs::create_dir_all(p).unwrap(); }
        for f in ["a.png", "b.txt", "c.pdf"] { fs::write(d.join(f), f).unwrap(); }
        let item = |f: &str| Item { path: d.join(f), text: None };
        assert_eq!(save_copies(&[item("a.png"), item("b.txt")], [&own, &none], Some(&test)).unwrap(), "ảnh của tôi và Tải xuống");
        assert!(own.join("a.png").exists() && test.join("b.txt").exists() && !own.join("b.txt").exists());
        assert_eq!(save_copies(&[item("a.png"), item("b.txt"), item("c.pdf")], [&none, &files], Some(&test)).unwrap(), "Ảnh và tệp");
        assert_eq!(fs::read_to_string(files.join("c.pdf")).unwrap(), "c.pdf");
        // Lưu lần nữa thì không đè lên file đã có.
        assert_eq!(save_copies(&[item("c.pdf")], [&none, &files], Some(&test)).unwrap(), "tệp");
        assert_eq!(fs::read_dir(&files).unwrap().count(), 3);
        // Chung một nơi thì chỉ nói một lần.
        assert_eq!(save_copies(&[item("a.png"), item("b.txt")], [&files, &files], Some(&test)).unwrap(), "tệp");
        // Thư mục đã chọn không còn thì về nơi mặc định, và không tự tạo lại nó.
        let gone = d.join("mất rồi");
        assert_eq!(save_copies(&[item("a.png"), item("c.pdf")], [&gone, &gone], Some(&test)).unwrap(), "Ảnh và Tải xuống");
        assert!(test.join("a.png").exists() && test.join("c.pdf").exists() && !gone.exists());
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn shelf_survives_a_restart_and_sweeps_only_its_own_folder() {
        let d = std::env::temp_dir().join(format!("dw-shelf-{}", std::process::id()));
        fs::create_dir_all(d.join("shelf")).unwrap();
        let (mine, stale, user) = (d.join("shelf\\note.txt"), d.join("shelf\\old.png"), d.join("user.png"));
        for f in [&mine, &stale, &user] { fs::write(f, "xin chào").unwrap(); }
        let mut s = Shelf::load(&d);
        assert!(!stale.exists() && !mine.exists() && user.exists());
        fs::write(&mine, "xin chào").unwrap();
        s.add(&[Item { path: user.clone(), text: None }, Item { path: mine.clone(), text: Some("xin chào".into()) }]);
        let mut s = Shelf::load(&d);
        assert_eq!(s.items.iter().map(|i| i.text.as_deref()).collect::<Vec<_>>(), [Some("xin chào"), None]);
        s.remove(&s.items.clone());
        assert!(user.exists() && Shelf::load(&d).items.is_empty());
        fs::remove_dir_all(d).unwrap();
    }
}
