//! Biểu tượng của các ứng dụng chạy ngầm, những thứ Windows giấu sau mũi tên trên taskbar.
//!
//! Ứng dụng gửi biểu tượng tới cửa sổ đứng trước nhất mang tên "Shell_TrayWnd". Ở đây dựng một cửa
//! sổ ẩn cùng tên đứng trước cửa sổ của Explorer: nghe rồi chuyển nguyên vẹn mọi tin cho Explorer,
//! nên taskbar thật vẫn đủ biểu tượng, và đảo có tắt ngang thì ứng dụng quay về Explorer như cũ.
//! Cửa sổ nằm trên luồng riêng, để đảo có bận vẽ cũng không làm ứng dụng nào phải chờ.
use crate::apps::Icon;
use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use windows::core::{w, GUID, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

pub const CLASS: PCWSTR = w!("Shell_TrayWnd");
const MAGIC: u32 = 0x3475_3423;
/// Phần đầu tối thiểu của một tin: dấu, lệnh, rồi NOTIFYICONDATA tới hết szTip kiểu cũ.
const LEAST: usize = 8 + 24;
/// Âm lượng, micro, mạng, pin: đã có trên nút điều khiển nhanh.
const OURS: [u128; 4] = [
    0x7820ae73_23e3_4229_82c1_e41cb67d5b9c, 0x7820ae82_23e3_4229_82c1_e41cb67d5b9c,
    0x7820ae74_23e3_4229_82c1_e41cb67d5b9c, 0x7820ae75_23e3_4229_82c1_e41cb67d5b9c,
];

#[derive(Clone, PartialEq, Debug)]
pub struct Entry {
    hwnd: isize,
    id: u32,
    guid: u128,
    call: u32,
    version: u32,
    hidden: bool,
    pub tip: String,
    pub icon: Option<Arc<Icon>>,
    /// Số thứ tự của biểu tượng, và số lần đổi hình, để biết khi nào phải đưa lên card đồ hoạ lại.
    pub key: u32,
    pub turn: u32,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Press { Left, Double, Right }

/// Nội dung một tin từ ứng dụng.
#[derive(PartialEq, Debug)]
struct Note { what: u32, hwnd: isize, id: u32, flags: u32, call: u32, icon: isize, tip: Option<String>, state: Option<(u32, u32)>, version: u32, guid: u128 }

/// Đọc tin theo đúng khuôn 32 bit mà mọi ứng dụng, 32 hay 64 bit, đều dùng để gửi.
fn read(b: &[u8]) -> Option<Note> {
    let num = |at: usize| b.get(at..at + 4).map(|v| u32::from_le_bytes(v.try_into().unwrap()));
    if b.len() < LEAST || num(0)? != MAGIC { return None; }
    let size = (num(8)? as usize).min(b.len() - 8);
    // Trường nằm ngoài cỡ ứng dụng khai thì coi như không có.
    let num = |at: usize| (at + 4 <= size).then(|| num(8 + at)).flatten();
    let flags = num(12)?;
    let chars = if size >= 280 { 128 } else { 64 };
    let tip = (flags & NIF_TIP.0 != 0 && size >= 24 + 2 * chars).then(|| {
        let t: Vec<u16> = b[32..32 + 2 * chars].chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|c| *c != 0).collect();
        String::from_utf16_lossy(&t)
    });
    let guid = if flags & NIF_GUID.0 != 0 && size >= 952 {
        let g = &b[8 + 936..8 + 952];
        let v = |r: std::ops::Range<usize>| g[r].try_into().unwrap();
        GUID::from_values(num(936)?, u16::from_le_bytes([g[4], g[5]]), u16::from_le_bytes([g[6], g[7]]), v(8..16)).to_u128()
    } else { 0 };
    Some(Note {
        what: num_at(b, 4)?, hwnd: num(4)? as i32 as isize, id: num(8)?, flags, call: num(16)?, icon: num(20)? as i32 as isize, tip,
        state: (flags & NIF_STATE.0 != 0).then(|| Some((num(280)?, num(284)?))).flatten(), version: num(800).unwrap_or(0), guid,
    })
}

fn num_at(b: &[u8], at: usize) -> Option<u32> { b.get(at..at + 4).map(|v| u32::from_le_bytes(v.try_into().unwrap())) }

/// Áp một tin vào danh sách. Trả về có gì đáng vẽ lại không.
fn apply(all: &mut Vec<Entry>, n: Note, next: &mut u32, picture: impl Fn(isize) -> Option<Icon>) -> bool {
    let at = all.iter().position(|e| if n.guid != 0 { e.guid == n.guid } else { e.hwnd == n.hwnd && e.id == n.id && e.guid == 0 });
    let i = match (NOTIFY_ICON_MESSAGE(n.what), at) {
        (NIM_DELETE, Some(i)) => { all.remove(i); return true; }
        (NIM_SETVERSION, Some(i)) => { all[i].version = n.version; return false; }
        (NIM_ADD | NIM_MODIFY, Some(i)) => i,
        // Ứng dụng có mặt từ trước chỉ gửi tin sửa; vẫn đủ để nhận ra nó khi có hình.
        (NIM_ADD, None) => { *next += 1; all.push(Entry { hwnd: n.hwnd, id: n.id, guid: n.guid, call: 0, version: 0, hidden: false, tip: String::new(), icon: None, key: *next, turn: 0 }); all.len() - 1 }
        (NIM_MODIFY, None) if n.flags & NIF_ICON.0 != 0 && n.flags & NIF_MESSAGE.0 != 0 => { *next += 1; all.push(Entry { hwnd: n.hwnd, id: n.id, guid: n.guid, call: 0, version: 0, hidden: false, tip: String::new(), icon: None, key: *next, turn: 0 }); all.len() - 1 }
        _ => return false,
    };
    let e = &mut all[i];
    let old = e.clone();
    if n.what == NIM_ADD.0 { (e.hwnd, e.id) = (n.hwnd, n.id); }
    if n.flags & NIF_MESSAGE.0 != 0 { e.call = n.call; }
    if let Some(t) = n.tip { e.tip = t; }
    if let Some((s, m)) = n.state { if m & NIS_HIDDEN.0 != 0 { e.hidden = s & NIS_HIDDEN.0 != 0; } }
    if n.flags & NIF_ICON.0 != 0 {
        let new = picture(n.icon).map(Arc::new);
        if new != e.icon { e.icon = new; e.turn += 1; }
    }
    *e != old || at.is_none()
}

/// Điểm ảnh của một biểu tượng, kể cả loại cũ dùng mặt nạ.
fn pixels(h: isize) -> Option<Icon> {
    unsafe {
        let mut i = ICONINFO::default();
        GetIconInfo(HICON(h as _), &mut i).ok()?;
        let out = (|| {
            if i.hbmColor.is_invalid() { return None; }
            let mut b = BITMAP::default();
            if GetObjectW(i.hbmColor.into(), std::mem::size_of::<BITMAP>() as i32, Some((&raw mut b).cast())) == 0 { return None; }
            let (w, h) = (b.bmWidth, b.bmHeight);
            if !(1..=256).contains(&w) || !(1..=256).contains(&h) { return None; }
            let read = |bmp: HBITMAP| {
                let mut v = vec![0u8; (w * h * 4) as usize];
                let mut bi = BITMAPINFO { bmiHeader: BITMAPINFOHEADER { biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, ..Default::default() }, ..Default::default() };
                let dc = GetDC(None);
                let n = GetDIBits(dc, bmp, 0, h as u32, Some(v.as_mut_ptr().cast()), &mut bi, DIB_RGB_COLORS);
                ReleaseDC(None, dc);
                (n != 0).then_some(v)
            };
            let mut px = read(i.hbmColor)?;
            if px.chunks_exact(4).all(|p| p[3] == 0) {
                let mask = read(i.hbmMask)?;
                for (p, m) in px.chunks_exact_mut(4).zip(mask.chunks_exact(4)) { p[3] = if m[0] == 0 { 255 } else { 0 }; }
            }
            for p in px.chunks_exact_mut(4) { let a = p[3] as u32; for c in &mut p[..3] { *c = (*c as u32 * a / 255) as u8; } }
            Some(Icon { w: w as u32, h: h as u32, px })
        })();
        let _ = (DeleteObject(i.hbmColor.into()), DeleteObject(i.hbmMask.into()));
        out
    }
}

/// Dấu của các cửa sổ do chương trình này dựng, kể cả từ một bản khác đang chạy: không nhận ra
/// nhau thì hai bản sẽ chuyển tin qua lại mãi.
const MARK: PCWSTR = w!("DynamicWindowsTray");
pub fn ours(h: HWND) -> bool { unsafe { !GetPropW(h, MARK).is_invalid() } }

/// Taskbar thật của Explorer.
pub fn real() -> Option<HWND> {
    let mut last = None;
    unsafe {
        while let Ok(h) = FindWindowExW(None, last, CLASS, None) {
            if !ours(h) { return Some(h); }
            last = Some(h);
        }
    }
    None
}

#[derive(Default)]
struct Shared { all: Mutex<Vec<Entry>>, boss: AtomicIsize, watched: AtomicBool, hwnd: AtomicIsize }

struct Host { shared: Arc<Shared>, next: u32, msg: u32 }

thread_local!(static HOST: RefCell<Option<Host>> = const { RefCell::new(None) });

/// Chuyển cho Explorer và lấy câu trả lời của nó.
unsafe fn forward(msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let Some(h) = real() else { return LRESULT(0) };
    let mut out = 0usize;
    SendMessageTimeoutW(h, msg, wp, lp, SMTO_ABORTIFHUNG, 4000, Some(&mut out));
    LRESULT(out as isize)
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_COPYDATA => {
            let d = &*(lp.0 as *const COPYDATASTRUCT);
            // Hỏi Explorer trước: nó phải thấy đúng những gì ứng dụng gửi, theo đúng thứ tự.
            let r = forward(msg, wp, lp);
            if d.dwData != 1 || d.lpData.is_null() { return r; }
            let Some(n) = read(std::slice::from_raw_parts(d.lpData.cast(), d.cbData as usize)) else { return r };
            let added = n.what == NIM_ADD.0;
            let mut pid = 0;
            GetWindowThreadProcessId(HWND(n.hwnd as _), Some(&mut pid));
            if pid == GetCurrentProcessId() || OURS.contains(&n.guid) { return r; }
            HOST.with_borrow_mut(|h| if let Some(h) = h {
                let mut all = h.shared.all.lock().unwrap();
                let fresh = apply(&mut all, n, &mut h.next, pixels);
                drop(all);
                if fresh && h.shared.watched.load(Relaxed) { let _ = PostMessageW(Some(HWND(h.shared.boss.load(Relaxed) as _)), h.msg, WPARAM(0), LPARAM(0)); }
            });
            // Thêm lại một biểu tượng Explorer đã có thì nó báo lỗi; với ứng dụng thì vẫn là xong.
            if added { LRESULT(1) } else { r }
        }
        WM_COMMAND | WM_HOTKEY => { if let Some(h) = real() { let _ = PostMessageW(Some(h), msg, wp, lp); } LRESULT(0) }
        WM_USER.. => forward(msg, wp, lp),
        WM_CLOSE => { let _ = DestroyWindow(hwnd); LRESULT(0) }
        WM_DESTROY => {
            unsafe extern "system" fn each(h: HWND, name: PCWSTR, _: HANDLE, _: usize) -> windows::core::BOOL {
                if name.0 as usize >> 16 != 0 { let _ = RemovePropW(h, name); }
                true.into()
            }
            EnumPropsExW(hwnd, Some(each), LPARAM(0));
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

/// Ứng dụng còn tìm nút của mình trên taskbar qua các dấu gắn vào cửa sổ này, nên chép y theo.
unsafe fn mimic(hwnd: HWND) {
    let Some(h) = real() else { return };
    let mut r = RECT::default();
    let _ = GetWindowRect(h, &mut r);
    let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOACTIVATE);
    unsafe extern "system" fn each(_: HWND, name: PCWSTR, v: HANDLE, to: usize) -> windows::core::BOOL {
        if name.0 as usize >> 16 != 0 { let _ = SetPropW(HWND(to as _), name, Some(v)); }
        true.into()
    }
    EnumPropsExW(h, Some(each), LPARAM(hwnd.0 as isize));
}

pub struct Icons { shared: Arc<Shared>, thread: Option<std::thread::JoinHandle<()>> }

impl Icons {
    /// `call`: xin các ứng dụng đang chạy gửi lại biểu tượng, như khi Explorer vừa khởi động lại.
    pub fn start(msg: u32, call: bool) -> Self {
        let shared = Arc::new(Shared::default());
        let s = shared.clone();
        let (tell, ready) = std::sync::mpsc::channel();
        let thread = std::thread::Builder::new().stack_size(256 << 10).spawn(move || unsafe {
            let inst: HINSTANCE = GetModuleHandleW(None).map(Into::into).unwrap_or_default();
            RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(wndproc), hInstance: inst, lpszClassName: CLASS, ..Default::default() });
            let h = CreateWindowExW(WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, CLASS, None, WS_POPUP, 0, 0, 1, 1, None, None, Some(inst), None);
            if let Ok(h) = h {
                let _ = SetPropW(h, MARK, Some(HANDLE(1 as _)));
                for m in [WM_COPYDATA, WM_COMMAND] { let _ = ChangeWindowMessageFilterEx(h, m, MSGFLT_ALLOW, None); }
                HOST.set(Some(Host { shared: s.clone(), next: 0, msg }));
                mimic(h);
                s.hwnd.store(h.0 as isize, Relaxed);
            }
            let _ = tell.send(());
            if h.is_err() { return; }
            let mut m = MSG::default();
            while GetMessageW(&mut m, None, 0, 0).0 > 0 { DispatchMessageW(&m); }
        }).ok();
        let _ = ready.recv();
        let t = Self { shared, thread };
        if call && t.shared.hwnd.load(Relaxed) != 0 { t.call(); }
        t
    }

    /// Không gửi cho chính mình: với đảo, tin này nghĩa là Explorer thật vừa khởi động lại.
    fn call(&self) {
        unsafe extern "system" fn each(h: HWND, msg: LPARAM) -> windows::core::BOOL {
            let mut pid = 0;
            GetWindowThreadProcessId(h, Some(&mut pid));
            if pid != GetCurrentProcessId() { let _ = PostMessageW(Some(h), msg.0 as u32, WPARAM(0), LPARAM(0)); }
            true.into()
        }
        unsafe { let _ = EnumWindows(Some(each), LPARAM(crate::tray::restart_message() as isize)); }
    }

    fn hwnd(&self) -> HWND { HWND(self.shared.hwnd.load(Relaxed) as _) }

    /// Explorer hay đưa taskbar của nó lên trước; khi đó tin mới sẽ không tới đây nữa.
    pub fn keep(&self) {
        unsafe {
            if FindWindowW(CLASS, None).is_ok_and(|h| h == self.hwnd()) { return; }
            let _ = SetWindowPos(self.hwnd(), Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_ASYNCWINDOWPOS);
        }
    }

    /// Explorer vừa khởi động lại.
    pub fn renew(&self) { unsafe { mimic(self.hwnd()); } }

    /// Báo cho `boss` mỗi khi có thay đổi, chỉ trong lúc bảng đang mở.
    pub fn watch(&self, boss: HWND, on: bool) { self.shared.boss.store(boss.0 as isize, Relaxed); self.shared.watched.store(on, Relaxed); }

    /// Các biểu tượng đang có. Ứng dụng tắt ngang không kịp xoá biểu tượng thì xoá giúp.
    pub fn list(&self) -> Vec<Entry> {
        let mut all = self.shared.all.lock().unwrap();
        all.retain(|e| unsafe { IsWindow(Some(HWND(e.hwnd as _))).as_bool() });
        all.iter().filter(|e| !e.hidden && e.icon.is_some()).cloned().collect()
    }

    /// Bấm vào một biểu tượng, y như người dùng bấm trên taskbar.
    pub fn press(&self, key: u32, p: Press) -> windows::core::Result<()> {
        let Some(e) = self.shared.all.lock().unwrap().iter().find(|e| e.key == key).cloned() else { return Ok(()) };
        let h = HWND(e.hwnd as _);
        unsafe {
            let (mut pid, mut at) = (0, POINT::default());
            GetWindowThreadProcessId(h, Some(&mut pid));
            let _ = AllowSetForegroundWindow(pid);
            let _ = GetCursorPos(&mut at);
            for m in messages(p, e.version) {
                let (w, l) = pack(&e, m, at);
                PostMessageW(Some(h), e.call, w, l)?;
            }
        }
        Ok(())
    }
}

fn messages(p: Press, version: u32) -> Vec<u32> {
    let mut v = match p { Press::Left => vec![WM_LBUTTONDOWN, WM_LBUTTONUP], Press::Double => vec![WM_LBUTTONDBLCLK, WM_LBUTTONUP], Press::Right => vec![WM_RBUTTONDOWN, WM_RBUTTONUP] };
    if version >= 3 { match p { Press::Left => v.push(NIN_SELECT), Press::Right => v.push(WM_CONTEXTMENU), Press::Double => {} } }
    v
}

/// Từ bản 4, toạ độ nằm trong wParam và số biểu tượng nằm chung với tin nhắn.
fn pack(e: &Entry, m: u32, at: POINT) -> (WPARAM, LPARAM) {
    if e.version >= 4 { (WPARAM((at.x as u16 as usize) | (at.y as u16 as usize) << 16), LPARAM((m & 0xFFFF | e.id << 16) as i32 as isize)) }
    else { (WPARAM(e.id as usize), LPARAM(m as isize)) }
}

impl Drop for Icons {
    fn drop(&mut self) {
        unsafe { let _ = PostMessageW(Some(self.hwnd()), WM_CLOSE, WPARAM(0), LPARAM(0)); }
        if let Some(t) = self.thread.take().filter(|_| self.shared.hwnd.load(Relaxed) != 0) { let _ = t.join(); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packet(what: u32, flags: u32, tip: &str, state: (u32, u32)) -> Vec<u8> {
        let mut b = vec![0u8; 8 + 956];
        let mut put = |at: usize, v: u32| b[at..at + 4].copy_from_slice(&v.to_le_bytes());
        for (at, v) in [(0, MAGIC), (4, what), (8, 956), (12, 0x1234), (16, 7), (20, flags), (24, 0x8001), (28, 0x55), (8 + 280, state.0), (8 + 284, state.1), (8 + 800, 4)] { put(at, v); }
        for (i, c) in tip.encode_utf16().enumerate() { b[32 + 2 * i..34 + 2 * i].copy_from_slice(&c.to_le_bytes()); }
        b
    }
    fn dot(h: isize) -> Option<Icon> { Some(Icon { w: 1, h: 1, px: vec![h as u8; 4] }) }

    #[test]
    fn follows_an_icon_through_its_life() {
        let (mut all, mut next) = (Vec::new(), 0);
        let mut go = |all: &mut Vec<Entry>, b: Vec<u8>| apply(all, read(&b).unwrap(), &mut next, dot);
        assert!(go(&mut all, packet(NIM_ADD.0, 7, "UniKey – bật", (0, 0))));
        assert_eq!((all[0].hwnd, all[0].id, all[0].call, all[0].tip.as_str(), all[0].hidden), (0x1234, 7, 0x8001, "UniKey – bật", false));
        go(&mut all, packet(NIM_SETVERSION.0, 0, "", (0, 0)));
        assert_eq!(all[0].version, 4);
        assert!(!go(&mut all, packet(NIM_MODIFY.0, 2, "", (0, 0))), "cùng một hình thì không vẽ lại");
        assert!(go(&mut all, packet(NIM_MODIFY.0, 8, "", (1, 1))) && all[0].hidden && all[0].tip == "UniKey – bật");
        assert!(go(&mut all, packet(NIM_DELETE.0, 0, "", (0, 0))) && all.is_empty());
    }

    #[test]
    fn finds_icons_by_guid_when_they_have_one() {
        let mut b = packet(NIM_ADD.0, NIF_GUID.0 | 7, "Âm lượng", (0, 0));
        // Volume của Windows, đúng thứ tự byte như trong bộ nhớ.
        b[8 + 936..8 + 952].copy_from_slice(&[0x73, 0xae, 0x20, 0x78, 0xe3, 0x23, 0x29, 0x42, 0x82, 0xc1, 0xe4, 0x1c, 0xb6, 0x7d, 0x5b, 0x9c]);
        assert!(OURS.contains(&read(&b).unwrap().guid));
    }

    #[test]
    fn ignores_broken_packets() {
        assert!(read(&[]).is_none() && read(&[0; 900]).is_none());
        let mut b = packet(NIM_ADD.0, 7, "x", (0, 0));
        b.truncate(40);
        assert_eq!(read(&b).unwrap().tip, None);
    }

    #[test]
    fn clicks_match_what_each_version_expects() {
        let mut e = Entry { hwnd: 1, id: 7, guid: 0, call: 2, version: 0, hidden: false, tip: String::new(), icon: None, key: 1, turn: 0 };
        assert_eq!(pack(&e, WM_LBUTTONUP, POINT { x: 3, y: 4 }), (WPARAM(7), LPARAM(WM_LBUTTONUP as isize)));
        e.version = 4;
        assert_eq!(pack(&e, WM_CONTEXTMENU, POINT { x: 3, y: 4 }), (WPARAM(3 | 4 << 16), LPARAM((WM_CONTEXTMENU | 7 << 16) as isize)));
        assert_eq!((messages(Press::Right, 0).len(), messages(Press::Right, 3).len()), (2, 3));
    }
}
