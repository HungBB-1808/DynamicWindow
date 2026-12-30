//! Cửa sổ chảy ra từ biểu tượng của nó trên thanh khi mở, và chảy ngược vào đó khi thu nhỏ.
//!
//! Cửa sổ thuộc về ứng dụng khác nên không uốn chính nó được: nhờ Windows giấu nó đi trong nửa giây,
//! chiếu hình sống của nó lên một lớp phủ trong suốt, cắt thành vài chục dải ngang rồi nắn mỗi dải
//! thành một hình thang. Các dải nối nhau thành cái phễu cong từ cửa sổ xuống biểu tượng. Card đồ hoạ
//! của Windows làm hết phần vẽ, không chép điểm ảnh nào. Cả đường bay được giao trước cho Windows, nên
//! máy có đang bận mở file nặng thì hình vẫn trôi đều. Mọi thứ nằm trên vài luồng riêng, mỗi luồng lo một
//! cửa sổ và chỉ thức khi có cửa sổ mở hoặc thu nhỏ. Không làm được thì thôi hẳn, để hiệu ứng có sẵn của
//! Windows chạy.
use crate::chat::borrowed;
use crate::gpu::smooth;
use crate::log;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ffi::c_void;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering::Relaxed};
use std::sync::mpsc::{channel, Sender};
use std::time::{Duration, Instant};
use windows::core::{w, Interface, Result, BOOL, GUID, HRESULT, PCSTR, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::DirectComposition::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromRect, MONITORINFO, MONITOR_DEFAULTTONEAREST};
use windows::Win32::System::Com::*;
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW};
use windows::Win32::System::Threading::{GetCurrentThread, GetCurrentThreadId, SetThreadPriority, THREAD_PRIORITY_HIGHEST};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows_numerics::Matrix4x4;

const SHELL: GUID = GUID::from_u128(0xC2F03A33_21F5_47FA_B4BB_156362A2F239);
const VIEWS: GUID = GUID::from_u128(0x1841C6D7_4F9D_42C0_AF41_8747538F10E5);
/// Dấu trên cửa sổ đang bị giấu, để tiến trình canh gác hiện nó lại nếu đảo tắt ngang.
const MARK: PCWSTR = w!("DynamicWindowsBloom");
/// Cửa sổ mới cần một chút thời gian mới có mặt trong danh sách của Windows.
const FIND: Duration = Duration::from_millis(60);
/// Đợi ứng dụng từ Microsoft Store vẽ xong nhiều nhất bao lâu.
const SLOWEST: Duration = Duration::from_millis(2500);
const SETTLE: Duration = Duration::from_millis(12);
const WATCH: Duration = Duration::from_millis(90);
/// Chờ Windows thu nhỏ xong hẳn rồi mới đụng vào cửa sổ.
const PARKED: Duration = Duration::from_millis(25);
/// Cả đường bay, tính bằng giây: khi mở ra, và khi thu vào.
const OUT: f32 = 0.52;
const IN: f32 = 0.46;
/// Dài hơn mức này nghĩa là có gì đó không ổn: hiện cửa sổ ra ngay.
const LONGEST: Duration = Duration::from_millis(1800);

/// Ứng dụng nặng trả lời chậm thì hình đứng đợi ở chỗ cửa sổ nhiều nhất bấy lâu.
const HOLD: Duration = Duration::from_millis(3000);
/// Mỗi đoạn của đường bay dài chừng này giây, bên trong là đường cong bậc ba.
const PIECE: f32 = 0.022;
/// Số cửa sổ bay được cùng lúc.
const LINES: usize = 3;

/// Các cửa sổ đang bay. Chúng bị giấu với mọi chương trình, nhưng trên thanh thì vẫn là đang mở.
static NOW: [AtomicIsize; LINES] = [const { AtomicIsize::new(0) }; LINES];
/// Hình đã lên màn hình, cửa sổ thật có biến mất cũng không ai thấy.
static COVERED: [AtomicBool; LINES] = [const { AtomicBool::new(false) }; LINES];
fn line_of(h: HWND) -> Option<usize> { NOW.iter().position(|n| n.load(Relaxed) == h.0 as isize && !h.is_invalid()) }
/// Có cửa sổ nào đang bay không.
pub fn busy() -> bool { NOW.iter().any(|n| n.load(Relaxed) != 0) }
pub fn growing(h: HWND) -> bool { line_of(h).is_some() }

/// Chỗ của cửa sổ, và bề dày viền trong suốt của nó.
type Place = (RECT, (i32, i32));
thread_local!(static SEEN: RefCell<HashMap<isize, Place>> = RefCell::new(HashMap::new()));
/// Ghi lại chỗ của cửa sổ đang dùng. Tới lúc Windows báo thu nhỏ thì đã không hỏi được nữa.
pub fn seen(h: HWND) {
    if unsafe { IsIconic(h).as_bool() } { return; }
    let Ok(r) = frame(h) else { return };
    SEEN.with_borrow_mut(|m| {
        if m.len() > 80 { m.retain(|h, _| unsafe { IsWindow(Some(HWND(*h as _))).as_bool() }); }
        m.insert(h.0 as isize, (r, rim(h)));
    });
}

/// Tắt riêng hiệu ứng thu nhỏ có sẵn của một cửa sổ, hoặc trả lại.
fn native(h: HWND, on: bool) {
    let off = BOOL::from(!on);
    unsafe { let _ = DwmSetWindowAttribute(h, DWMWA_TRANSITIONS_FORCEDISABLED, (&raw const off).cast(), 4); }
}

/// Danh sách cửa sổ của Windows, nơi duy nhất cho giấu và hiện cửa sổ của ứng dụng khác.
struct Views(*mut c_void);

impl Views {
    fn new() -> Result<Self> {
        unsafe {
            let s: IServiceProvider = CoCreateInstance(&SHELL, None, CLSCTX_LOCAL_SERVER)?;
            let mut p = std::ptr::null_mut();
            (Interface::vtable(&s).QueryService)(s.as_raw(), &VIEWS, &VIEWS, &mut p).ok()?;
            Ok(Self(p))
        }
    }

    fn cloak(&self, h: HWND, on: bool) -> Result<()> {
        type Find = unsafe extern "system" fn(*mut c_void, HWND, *mut *mut c_void) -> HRESULT;
        type Set = unsafe extern "system" fn(*mut c_void, u32, u32) -> HRESULT;
        unsafe {
            let slot = |o: *mut c_void, i: usize| *(*(o as *const *const *const c_void)).add(i);
            let mut v = std::ptr::null_mut();
            std::mem::transmute::<_, Find>(slot(self.0, 6))(self.0, h, &mut v).ok()?;
            if v.is_null() { return Err(E_FAIL.into()); }
            let r = std::mem::transmute::<_, Set>(slot(v, 12))(v, 1, if on { 2 } else { 0 });
            drop(windows::core::IUnknown::from_raw(v));
            r.ok()
        }
    }
}

impl Drop for Views { fn drop(&mut self) { unsafe { drop(windows::core::IUnknown::from_raw(self.0)); } } }

fn number(h: HWND, what: DWMWINDOWATTRIBUTE) -> u32 {
    let mut v = 0u32;
    unsafe { let _ = DwmGetWindowAttribute(h, what, (&raw mut v).cast(), 4); }
    v
}

/// Ứng dụng từ Microsoft Store nằm trong khung này. Khung được dựng sẵn ở dạng giấu, tới khi ứng dụng
/// vẽ xong mới hiện.
fn framed(h: HWND) -> bool {
    let mut b = [0u16; 32];
    let n = unsafe { GetClassNameW(h, &mut b) }.max(0) as usize;
    String::from_utf16_lossy(&b[..n]) == "ApplicationFrameWindow"
}

/// Cửa sổ này có hợp để bung ra không. Lớp phủ, màn chào thì để yên.
pub fn worthy(h: HWND) -> bool { framed(h) || shown(h) }

/// Có viền hoặc tiêu đề, và là cửa sổ chính của ứng dụng.
fn main_window(h: HWND) -> bool {
    unsafe {
        let (style, ex) = (GetWindowLongW(h, GWL_STYLE) as u32, WINDOW_EX_STYLE(GetWindowLongW(h, GWL_EXSTYLE) as u32));
        if style & WS_THICKFRAME.0 == 0 && style & WS_CAPTION.0 != WS_CAPTION.0 || ex.contains(WS_EX_TOPMOST) { return false; }
        ex.contains(WS_EX_APPWINDOW) || !(ex.contains(WS_EX_TOOLWINDOW) || ex.contains(WS_EX_NOACTIVATE) || GetWindow(h, GW_OWNER).is_ok_and(|o| !o.is_invalid()))
    }
}

fn shown(h: HWND) -> bool { main_window(h) && unsafe { IsWindowVisible(h).as_bool() && !IsIconic(h).as_bool() } && number(h, DWMWA_CLOAKED) == 0 }

fn large(h: HWND) -> bool {
    let mut r = RECT::default();
    unsafe { GetWindowRect(h, &mut r).is_ok() && r.right - r.left >= 160 && r.bottom - r.top >= 120 }
}

fn ready(h: HWND) -> bool { shown(h) && large(h) }

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Way { New, Back, Away }

struct Job {
    hwnd: HWND,
    /// Chỗ của biểu tượng.
    icon: RECT,
    /// Lớp phủ nằm ngay dưới cửa sổ này, để hình chui ra từ sau thanh.
    under: HWND,
    way: Way,
    /// Chỗ của cửa sổ trước khi thu nhỏ, nếu biết.
    was: Option<Place>,
    /// Còn phải tự ra lệnh cho cửa sổ mở lại hoặc thu nhỏ.
    ask: Cell<bool>,
    /// Hình đã lên màn hình, hỏng giữa chừng thì không diễn lại.
    seen: Cell<bool>,
}

impl Job {
    /// Bảo cửa sổ mở lại hoặc thu nhỏ, đúng một lần.
    fn go(&self) {
        if !self.ask.replace(false) { return; }
        unsafe {
            if self.way == Way::Away { let _ = ShowWindowAsync(self.hwnd, SW_MINIMIZE); return; }
            let _ = ShowWindowAsync(self.hwnd, SW_RESTORE);
            let _ = SetForegroundWindow(self.hwnd);
        }
    }
}
// HWND chỉ là một con số, dùng ở luồng nào cũng được.
unsafe impl Send for Job {}

#[derive(Clone)]
pub struct Bloom { lines: Rc<Vec<Line>>, last: (isize, Instant) }

struct Line { tell: Sender<Job>, thread: u32 }

impl Drop for Line { fn drop(&mut self) { unsafe { let _ = PostThreadMessageW(self.thread, WM_QUIT, WPARAM(0), LPARAM(0)); } } }

impl Line {
    fn start(at: usize) -> Self {
        let ((tell, jobs), (born, id)) = (channel::<Job>(), channel());
        std::thread::Builder::new().stack_size(256 << 10).spawn(move || {
            pump();
            let _ = born.send(unsafe { GetCurrentThreadId() });
            // Mỗi lần chỉ làm một chút, nhưng phải làm đúng lúc kể cả khi máy đang bận.
            unsafe { let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST); let _ = CoInitializeEx(None, COINIT_MULTITHREADED); }
            let make = |quiet: bool| Views::new().and_then(|v| Ok((v, Warp::new()?))).inspect_err(|e| if !quiet { log::line(&format!("Không dùng được hiệu ứng mở cửa sổ: {e}")) }).ok();
            // Dựng sẵn, để lần đầu cũng không khựng.
            let mut kit = make(true);
            let mut m = MSG::default();
            // Có một cửa sổ đang ẩn nên phải nhận tin nhắn của Windows, không được ngủ mê.
            while unsafe { GetMessageW(&mut m, None, 0, 0) }.0 > 0 {
                unsafe { DispatchMessageW(&m); }
                while let Ok(j) = jobs.try_recv() {
                    // Explorer khởi động lại thì danh sách cũ hỏng: lấy cái mới.
                    for _ in 0..2 {
                        if kit.is_none() { kit = make(false); }
                        let Some((v, w)) = &kit else { break };
                        if run(v, w, &j, &COVERED[at]).is_ok() { break; }
                        kit = None;
                        if j.seen.get() { break; }
                    }
                    j.go();
                    NOW[at].store(0, Relaxed);
                }
            }
        }).ok();
        Self { tell, thread: id.recv().unwrap_or(0) }
    }
}

impl Bloom {
    pub fn start() -> Self { Self { lines: Rc::new((0..LINES).map(Line::start).collect()), last: (0, Instant::now()) } }

    /// Giao cho một luồng đang rảnh.
    fn send(&self, j: Job) -> bool {
        let Some(i) = NOW.iter().position(|n| n.load(Relaxed) == 0) else { return false };
        NOW[i].store(j.hwnd.0 as isize, Relaxed);
        COVERED[i].store(false, Relaxed);
        let l = &self.lines[i];
        let ok = l.tell.send(j).is_ok() && unsafe { PostThreadMessageW(l.thread, WM_NULL, WPARAM(0), LPARAM(0)) }.is_ok();
        if !ok { NOW[i].store(0, Relaxed); }
        ok
    }

    /// Cửa sổ mới.
    pub fn open(&mut self, hwnd: HWND, icon: RECT, under: HWND) {
        let h = hwnd.0 as isize;
        if growing(hwnd) || borrowed(hwnd) || self.last.0 == h && self.last.1.elapsed() < Duration::from_secs(2) { return; }
        self.last = (h, Instant::now());
        self.send(Job { hwnd, icon, under, way: Way::New, was: None, ask: Cell::new(false), seen: Cell::new(false) });
    }

    /// Cửa sổ sắp thu nhỏ hoặc mở lại. `ask`: luồng kia tự ra lệnh cho cửa sổ khi hình đã sẵn sàng, nên ở
    /// đây không phải chờ. Trả về true khi việc đã có nơi nhận.
    pub fn turn(&self, hwnd: HWND, icon: RECT, under: HWND, way: Way, ask: bool) -> bool {
        // Đang bay sẵn thì luồng kia tự thấy cửa sổ đổi ý và quay ngược hình lại.
        if growing(hwnd) { return !ask; }
        // Cửa sổ đang được mượn ngầm để gửi tin thì trong suốt, nhưng hình chiếu của nó thì không.
        if !main_window(hwnd) || borrowed(hwnd) { return false; }
        let was = SEEN.with_borrow(|m| m.get(&(hwnd.0 as isize)).copied());
        self.send(Job { hwnd, icon, under, way, was, ask: Cell::new(ask), seen: Cell::new(false) })
    }

    /// Windows đang hỏi cửa sổ thu nhỏ về đâu và đứng chờ. Hình thường đã dựng xong từ lúc nó báo trước
    /// vài mili giây; chưa xong thì nán lại một chút, chờ lâu hơn cũng vô ích vì mọi thứ đang bị khoá.
    pub fn covers(&self, hwnd: HWND, icon: RECT, under: HWND) -> bool {
        if !self.turn(hwnd, icon, under, Way::Away, false) { return false; }
        let (Some(i), since) = (line_of(hwnd), Instant::now()) else { return true };
        while !COVERED[i].load(Relaxed) && since.elapsed() < Duration::from_millis(12) { std::thread::sleep(Duration::from_micros(500)); }
        true
    }
}

/// Hiện lại cửa sổ bị giấu khi ra khỏi đây, bằng bất cứ đường nào.
struct Hidden<'a>(&'a Views, HWND);

impl Drop for Hidden<'_> {
    fn drop(&mut self) { if self.0.cloak(self.1, false).is_ok() || number(self.1, DWMWA_CLOAKED) == 0 { unsafe { let _ = RemovePropW(self.1, MARK); } } else { recover(); } }
}

/// Hiện lại mọi cửa sổ còn mang dấu.
pub fn recover() {
    unsafe extern "system" fn each(h: HWND, out: LPARAM) -> BOOL {
        if !GetPropW(h, MARK).is_invalid() { (*(out.0 as *mut Vec<HWND>)).push(h); }
        BOOL(1)
    }
    let mut v: Vec<HWND> = Vec::new();
    unsafe { let _ = EnumWindows(Some(each), LPARAM(&raw mut v as isize)); }
    if v.is_empty() { return; }
    unsafe { let _ = CoInitializeEx(None, COINIT_MULTITHREADED); }
    // Explorer có thể cũng đang khởi động lại, nên kiên nhẫn một chút.
    for _ in 0..20 {
        if let Ok(all) = Views::new() { v.retain(|h| unsafe { if IsWindow(Some(*h)).as_bool() && all.cloak(*h, false).is_err() { return true; } let _ = RemovePropW(*h, MARK); false }); }
        if v.is_empty() { return; }
        std::thread::sleep(Duration::from_millis(250));
    }
}

const EX: WINDOW_EX_STYLE = WINDOW_EX_STYLE(WS_EX_NOREDIRECTIONBITMAP.0 | WS_EX_LAYERED.0 | WS_EX_TOPMOST.0 | WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0);

fn window() -> Result<HWND> {
    unsafe {
        let inst: HINSTANCE = GetModuleHandleW(None)?.into();
        unsafe extern "system" fn plain(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT { DefWindowProcW(h, m, w, l) }
        RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(plain), hInstance: inst, lpszClassName: w!("DynamicWindowsBloom"), ..Default::default() });
        let h = CreateWindowExW(EX, w!("DynamicWindowsBloom"), None, WS_POPUP, 0, 0, 1, 1, None, None, Some(inst), None)?;
        SetLayeredWindowAttributes(h, COLORREF(0), 255, LWA_ALPHA)?;
        Ok(h)
    }
}

/// Nhận hết tin nhắn đang chờ của luồng này.
fn pump() {
    let mut m = MSG::default();
    unsafe {
        while PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() {
            if m.message == WM_QUIT { PostQuitMessage(0); return; }
            DispatchMessageW(&m);
        }
    }
}

pub type Project = unsafe extern "system" fn(HWND, HWND, u32, *const DWM_THUMBNAIL_PROPERTIES, *mut c_void, *mut *mut c_void, *mut isize) -> HRESULT;
pub type Measure = unsafe extern "system" fn(HWND, BOOL, *mut SIZE) -> HRESULT;

/// Hàm chiếu hình sống của một cửa sổ, và hàm hỏi cỡ của hình đó. Cả hai không có trong tài liệu, nên phải
/// tự tìm theo số.
pub fn tools() -> Result<(Project, Measure)> {
    unsafe {
        let lib = LoadLibraryW(w!("dwmapi.dll"))?;
        let find = |n: usize| GetProcAddress(lib, PCSTR(n as _)).ok_or_else(windows::core::Error::from_thread);
        Ok((std::mem::transmute::<unsafe extern "system" fn() -> isize, Project>(find(147)?), std::mem::transmute::<unsafe extern "system" fn() -> isize, Measure>(find(162)?)))
    }
}

/// Bộ đồ nghề để uốn hình cửa sổ.
struct Warp {
    dev: IDCompositionDesktopDevice, project: Project, measure: Measure,
    /// Lớp phủ tạo sẵn và để ẩn: trong lúc Windows thu nhỏ một cửa sổ thì không tạo được cửa sổ nào.
    spare: Cell<HWND>,
}

impl Drop for Warp { fn drop(&mut self) { unsafe { let _ = DestroyWindow(self.spare.get()); } } }

impl Warp {
    fn new() -> Result<Self> {
        unsafe {
            let (project, measure) = tools()?;
            Ok(Self { dev: DCompositionCreateDevice3(None::<&windows::core::IUnknown>)?, project, measure, spare: Cell::new(window()?) })
        }
    }

    /// Bây giờ, và lúc khung hình kế tiếp lên màn hình, tính bằng giây.
    fn clock(&self) -> Result<(f64, f64)> {
        let s = unsafe { self.dev.GetFrameStatistics()? };
        let hz = s.timeFrequency.max(1) as f64;
        Ok((s.currentTime as f64 / hz, s.nextEstimatedFrameTime.max(s.currentTime) as f64 / hz))
    }

    fn hz(&self) -> Result<f64> { Ok(unsafe { self.dev.GetFrameStatistics()? }.timeFrequency.max(1) as f64) }

    fn size(&self, h: HWND) -> SIZE { let mut z = SIZE::default(); unsafe { let _ = (self.measure)(h, BOOL(0), &mut z); } z }
}

/// Một dải ngang của cửa sổ: phép nắn của nó, và nó lấy từ hàng nào tới hàng nào.
struct Strip { shape: IDCompositionMatrixTransform3D, from: i32, to: i32, id: isize }

/// Đường bay đang đi: từ đâu, về phía nào, bắt đầu lúc nào.
#[derive(Clone, Copy)]
struct Course { from: f32, open: bool, at: f64 }

impl Course {
    /// 0 khi hình trùng khít cửa sổ, 1 khi đã nằm gọn trong biểu tượng.
    fn t(&self, now: f64) -> f32 { let s = (now - self.at).max(0.0) as f32; (self.from + if self.open { -s / OUT } else { s / IN }).clamp(0.0, 1.0) }
    fn end(&self) -> f32 { if self.open { 0.0 } else { 1.0 } }
    /// Còn bay bao nhiêu giây.
    fn left(&self) -> f32 { if self.open { self.from * OUT } else { (1.0 - self.from) * IN } }
}

/// Đường cong bậc ba đi qua hai điểm với độ dốc cho trước, dài `h` giây: hằng số, bậc nhất, bậc hai, bậc ba.
fn cubic(p: (f32, f32), m: (f32, f32), h: f32) -> [f32; 4] {
    let d = (p.1 - p.0) / h;
    [p.0, m.0, (3.0 * d - 2.0 * m.0 - m.1) / h, (m.0 + m.1 - 2.0 * d) / (h * h)]
}

/// Lớp phủ và những dải hình trên đó.
struct Stage<'a> { warp: &'a Warp, over: HWND, _target: IDCompositionTarget, fade: IDCompositionEffectGroup, strips: Vec<Strip>, size: SIZE, all: RECT }

/// Phần thứ `i` trong `n` phần của hình cỡ `size`, lấn sang phần dưới một chút để không hở khe.
fn part(i: i32, n: i32, size: SIZE, (x, y): (i32, i32)) -> (i32, i32, DWM_THUMBNAIL_PROPERTIES) {
    let (from, to) = (size.cy * i / n, (size.cy * (i + 1) / n + 1).min(size.cy));
    (from, to, DWM_THUMBNAIL_PROPERTIES {
        // Cờ cuối cho phép nắn trong không gian ba chiều.
        dwFlags: DWM_TNP_VISIBLE | DWM_TNP_RECTDESTINATION | DWM_TNP_RECTSOURCE | DWM_TNP_OPACITY | 0x400_0000,
        rcDestination: RECT { left: 0, top: 0, right: size.cx, bottom: to - from }, rcSource: RECT { left: x, top: y + from, right: x + size.cx, bottom: y + to },
        opacity: 255, fVisible: true.into(), ..Default::default()
    })
}

impl Drop for Stage<'_> {
    fn drop(&mut self) {
        unsafe {
            for s in &self.strips { let _ = DwmUnregisterThumbnail(s.id); }
            let _ = ShowWindow(self.over, SW_HIDE);
            if self.warp.spare.get().is_invalid() { self.warp.spare.set(self.over); } else { let _ = DestroyWindow(self.over); }
        }
    }
}

impl<'a> Stage<'a> {
    /// Dựng mất cỡ chục mili giây; `tick` được gọi đều trong lúc đó.
    fn new(warp: &'a Warp, j: &Job, r: RECT, size: SIZE, edge: (i32, i32), tick: &dyn Fn()) -> Result<Self> {
        unsafe {
            if size.cx < 2 || size.cy < 2 { return Err(E_FAIL.into()); }
            let all = RECT { left: r.left.min(j.icon.left) - 40, top: r.top.min(j.icon.top) - 40, right: r.right.max(j.icon.right) + 40, bottom: r.bottom.max(j.icon.bottom) + 40 };
            // Khi mở, lớp phủ nhận chuột: bấm trúng lúc này mà lọt xuống cửa sổ phía sau thì cửa sổ mới bị che.
            let over = match warp.spare.replace(HWND::default()) { h if IsWindow(Some(h)).as_bool() => h, _ => window()? };
            SetWindowLongPtrW(over, GWL_EXSTYLE, (EX | if j.way == Way::Away { WS_EX_TRANSPARENT } else { WINDOW_EX_STYLE(0) }).0 as isize);
            let _ = SetWindowPos(over, None, all.left, all.top, all.right - all.left, all.bottom - all.top, SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOREDRAW);
            let make = || -> Result<_> {
                let target = warp.dev.CreateTargetForHwnd(over, true)?;
                let root: IDCompositionVisual2 = warp.dev.CreateVisual()?;
                let fade = warp.dev.CreateEffectGroup()?;
                root.SetEffect(&fade)?;
                root.SetBorderMode(DCOMPOSITION_BORDER_MODE_SOFT)?;
                target.SetRoot(&root)?;
                Ok((target, root, fade))
            };
            let (target, root, fade) = make().inspect_err(|_| { let _ = DestroyWindow(over); })?;
            let mut s = Self { warp, over, _target: target, fade, strips: Vec::new(), size, all };
            let n = (size.cy / 32).clamp(16, 44);
            for i in 0..n {
                tick();
                let (from, to, p) = part(i, n, size, edge);
                let (mut o, mut id) = (std::ptr::null_mut(), 0);
                (warp.project)(over, j.hwnd, 2, &p, warp.dev.as_raw(), &mut o, &mut id).ok()?;
                let picture: IDCompositionVisual = windows::core::IUnknown::from_raw(o).cast()?;
                let (holder, shape) = (warp.dev.CreateVisual()?, warp.dev.CreateMatrixTransform3D()?);
                s.strips.push(Strip { shape, from, to, id });
                holder.AddVisual(&picture, false, None)?;
                holder.SetEffect(&s.strips[i as usize].shape)?;
                root.AddVisual(&holder, false, None)?;
            }
            Ok(s)
        }
    }

    /// Cửa sổ đổi cỡ giữa chừng: nắn lại các dải đang có. Vùng phủ không đủ rộng thì phải dựng lớp khác.
    fn fit(&mut self, r: &RECT, size: SIZE, edge: (i32, i32)) -> bool {
        let a = &self.all;
        if size.cx < 2 || size.cy < 2 || r.left < a.left || r.top < a.top || r.right > a.right || r.bottom > a.bottom { return false; }
        let n = self.strips.len() as i32;
        for (i, s) in self.strips.iter_mut().enumerate() {
            let (from, to, p) = part(i as i32, n, size, edge);
            if unsafe { DwmUpdateThumbnailProperties(s.id, &p) }.is_err() { return false; }
            (s.from, s.to) = (from, to);
        }
        self.size = size;
        true
    }

    /// Phép nắn của một dải lúc hình ở `t`.
    fn shape(&self, s: &Strip, t: f32, win: [f32; 4], icon: [f32; 4]) -> Matrix4x4 {
        let h = self.size.cy as f32;
        trapezoid(self.size.cx as f32, (s.to - s.from) as f32, funnel(t, s.from as f32 / h, win, icon), funnel(t, s.to as f32 / h, win, icon))
    }

    fn near(&self, r: &RECT) -> [f32; 4] { [r.left - self.all.left, r.top - self.all.top, r.right - self.all.left, r.bottom - self.all.top].map(|v| v as f32) }

    /// Đặt hình đứng yên ở `t`.
    fn pose(&self, t: f32, win: &RECT, icon: &RECT) -> Result<()> {
        let (win, icon) = (self.near(win), self.near(icon));
        unsafe {
            for s in &self.strips { s.shape.SetMatrix(&self.shape(s, t, win, icon))?; }
            self.fade.SetOpacity2(1.0 - smooth(0.90, 1.0, t))?;
            self.warp.dev.Commit()
        }
    }

    /// Giao cả đường bay cho Windows tự chạy, bắt đầu đúng lúc `c.at`.
    fn fly(&self, c: &Course, win: &RECT, icon: &RECT) -> Result<()> {
        let left = c.left();
        if left < 0.001 { return self.pose(c.end(), win, icon); }
        let (win, icon) = (self.near(win), self.near(icon));
        let n = (left / PIECE).ceil().max(1.0) as usize;
        let (step, begin, speed) = (left / n as f32, (c.at * self.warp.hz()?) as i64, if c.open { -1.0 / OUT } else { 1.0 / IN });
        let at = |i: usize| if i == n { c.end() } else { c.from + speed * step * i as f32 };
        const E: f32 = 1.0 / 512.0;
        unsafe {
            // Giá trị và độ dốc ở từng mốc, rồi nối bằng các đường cong.
            let curve = |v: &[(f32, f32)]| -> Result<IDCompositionAnimation> {
                let a = self.warp.dev.CreateAnimation()?;
                a.SetAbsoluteBeginTime(begin)?;
                for (i, w) in v.windows(2).enumerate() {
                    let k = cubic((w[0].0, w[1].0), (w[0].1, w[1].1), step);
                    a.AddCubic((i as f32 * step) as f64, k[0], k[1], k[2], k[3])?;
                }
                a.End(left as f64, v[n].0)?;
                Ok(a)
            };
            let slope = |a: f32, b: f32, t: f32| (b - a) / ((t + E).min(1.0) - (t - E).max(0.0)) * speed;
            for s in &self.strips {
                let pick = |m: Matrix4x4| [m.M11, m.M21, m.M22, m.M24, m.M41, m.M42];
                let v: Vec<[(f32, f32); 6]> = (0..=n).map(|i| {
                    let t = at(i);
                    let [now, a, b] = [t, (t - E).max(0.0), (t + E).min(1.0)].map(|t| pick(self.shape(s, t, win, icon)));
                    std::array::from_fn(|k| (now[k], slope(a[k], b[k], t)))
                }).collect();
                s.shape.SetMatrix(&self.shape(s, c.from, win, icon))?;
                for (k, (row, col)) in [(0, 0), (1, 0), (1, 1), (1, 3), (3, 0), (3, 1)].into_iter().enumerate() {
                    let one: Vec<(f32, f32)> = v.iter().map(|m| m[k]).collect();
                    if one.iter().any(|p| p.0 != one[0].0) { s.shape.SetMatrixElement(row, col, &curve(&one)?)?; }
                }
            }
            let seen = |t: f32| 1.0 - smooth(0.90, 1.0, t);
            let v: Vec<(f32, f32)> = (0..=n).map(|i| { let t = at(i); (seen(t), slope(seen((t - E).max(0.0)), seen((t + E).min(1.0)), t)) }).collect();
            self.fade.SetOpacity(&curve(&v)?)?;
            self.warp.dev.Commit()
        }
    }
}

/// Mép trái, bề ngang và độ cao trên màn hình của một hàng nằm ở phần `v` của cửa sổ. Trước hết chân
/// cửa sổ thắt lại và chạm biểu tượng, rồi cả tấm trượt xuống theo cái phễu đó.
fn funnel(t: f32, v: f32, win: [f32; 4], icon: [f32; 4]) -> (f32, f32, f32) {
    let (pull, slide) = (smooth(0.0, 0.52, t), smooth(0.26, 1.0, t));
    let mix = |a: f32, b: f32, k: f32| a + (b - a) * k;
    let (top, foot) = (mix(win[1], icon[1], slide), mix(win[3], icon[3], pull));
    let y = mix(top, foot, v);
    let k = pull * smooth(win[1], icon[1].max(win[1] + 1.0), y);
    let (l, r) = (mix(win[0], icon[0], k), mix(win[2], icon[2], k));
    (l, (r - l).max(1.0), y)
}

/// Phép nắn hình chữ nhật `w`×`h` thành hình thang có hai đáy nằm ngang.
fn trapezoid(w: f32, h: f32, top: (f32, f32, f32), foot: (f32, f32, f32)) -> Matrix4x4 {
    let (a, b) = (top.1 / w, foot.1 / w);
    let g = (a / b - 1.0) / h;
    let q = 1.0 + g * h;
    let y = foot.2.max(top.2 + 0.25);
    Matrix4x4 { M11: a, M21: (foot.0 * q - top.0) / h, M22: (y * q - top.2) / h, M24: g, M33: 1.0, M41: top.0, M42: top.2, M44: 1.0, ..Default::default() }
}

/// Viền thật của cửa sổ, không kể phần trong suốt quanh nó.
fn frame(h: HWND) -> Result<RECT> {
    let mut r = RECT::default();
    unsafe { DwmGetWindowAttribute(h, DWMWA_EXTENDED_FRAME_BOUNDS, (&raw mut r).cast(), std::mem::size_of::<RECT>() as u32)?; }
    Ok(r)
}

/// Bề dày viền trong suốt bên trái và phía trên. Hình chiếu lấy gốc ở góc ngoài của viền này, nhưng cỡ
/// thì chỉ tính phần nhìn thấy, nên phải tự dời vào.
pub fn rim(h: HWND) -> (i32, i32) {
    let mut all = RECT::default();
    match (unsafe { GetWindowRect(h, &mut all) }, frame(h)) {
        (Ok(()), Ok(r)) => ((r.left - all.left).clamp(0, 40), (r.top - all.top).clamp(0, 40)),
        _ => (0, 0),
    }
}

/// Đoán chỗ cửa sổ nằm trước khi thu nhỏ, từ chỗ Windows sẽ trả nó về và cỡ `size` của hình đang có.
fn before(h: HWND, size: SIZE) -> RECT {
    let mut p = WINDOWPLACEMENT { length: std::mem::size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
    unsafe { let _ = GetWindowPlacement(h, &mut p); }
    let mut r = p.rcNormalPosition;
    if p.flags.contains(WPF_RESTORETOMAXIMIZED) {
        let mut m = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        unsafe { if GetMonitorInfoW(MonitorFromRect(&r, MONITOR_DEFAULTTONEAREST), &mut m).as_bool() { r = m.rcWork; } }
    }
    let left = (r.left + r.right - size.cx) / 2;
    RECT { left, top: r.top, right: left + size.cx, bottom: r.top + size.cy }
}

fn run(views: &Views, warp: &Warp, j: &Job, covered: &AtomicBool) -> Result<()> {
    let h = j.hwnd;
    let alive = || unsafe { IsWindow(Some(h)).as_bool() };
    let iconic = || unsafe { IsIconic(h).as_bool() };
    let mut begun = Instant::now();
    while j.way == Way::New && framed(h) && !ready(h) {
        if begun.elapsed() > SLOWEST || !alive() { return Ok(()); }
        std::thread::sleep(Duration::from_millis(3));
        pump();
    }
    begun = Instant::now();
    let hide = || -> Result<Hidden> {
        unsafe { let _ = SetPropW(h, MARK, Some(HANDLE(1 as _))); }
        let mut r = views.cloak(h, true);
        while r.is_err() && begun.elapsed() < FIND { std::thread::sleep(Duration::from_millis(1)); r = views.cloak(h, true); }
        match r {
            Ok(()) => Ok(Hidden(views, h)),
            Err(e) => { unsafe { let _ = RemovePropW(h, MARK); } Err(e) }
        }
    };
    let fits = |r: &RECT| r.right - r.left >= 160 && r.bottom - r.top >= 60;
    let mut hidden = None;
    unsafe {
        // Lên màn hình thật rồi mới bay, nên lúc dựng hình có chậm cũng không mất đoạn đầu.
        let show = |s: &Stage| {
            let _ = SetWindowPos(s.over, Some(j.under).filter(|u| IsWindow(Some(*u)).as_bool()).or(Some(HWND_TOPMOST)), 0, 0, 0, 0, SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW);
            j.seen.set(true);
        };
        let mut r = RECT::default();
        let mut stage = None;
        // Viền lúc thu nhỏ không hỏi được, nên dùng số đã ghi.
        let edge = || match j.was { Some((_, e)) if iconic() => e, _ => rim(h) };
        if j.way == Way::Away {
            // Đặt hình lên đúng chỗ cửa sổ rồi mới cho nó thu nhỏ, nên không có khung nào trống.
            // Lúc này ứng dụng đang bị giữ lại, hỏi cỡ của nó là đứng chờ nhau: tin vào chỗ đã ghi.
            r = match j.was { Some((r, _)) if iconic() => r, None if iconic() => before(h, warp.size(h)), _ => frame(h)? };
            if !fits(&r) { return Ok(()); }
            let s = Stage::new(warp, j, r, SIZE { cx: r.right - r.left, cy: r.bottom - r.top }, edge(), &|| {})?;
            s.pose(0.0, &r, &j.icon)?;
            show(&s);
            for _ in 0..2 { DwmFlush()?; }
            covered.store(true, Relaxed);
            // Tắt trước hiệu ứng có sẵn, nên chỉ thấy hiệu ứng của mình.
            if j.ask.get() { native(h, false); j.go(); }
            stage = Some(s);
        } else {
            hidden = Some(hide()?);
            // Cửa sổ luôn nằm trên cùng thì Windows nhận lệnh nhưng không giấu.
            if j.way == Way::New && number(h, DWMWA_CLOAKED) == 0 { return Ok(()); }
            if j.way == Way::Back {
                // Windows còn giữ hình cuối của cửa sổ đã thu nhỏ: bay luôn bằng hình đó, trong lúc ứng dụng
                // còn đang tỉnh dậy.
                let z = warp.size(h);
                r = match j.was { Some((r, _)) if (r.right - r.left, r.bottom - r.top) == (z.cx, z.cy) => r, _ => before(h, z) };
                if fits(&r) && iconic() { stage = Stage::new(warp, j, r, z, edge(), &|| {}).ok(); }
                // Có hình thì hình cất cánh xong mới gọi cửa sổ: lúc nó tỉnh dậy phải rảnh tay để giấu lại ngay.
                if let Some(s) = &stage { s.pose(1.0, &r, &j.icon)?; show(s); } else { j.go(); }
            }
            // Cửa sổ vừa được chọn làm cửa sổ đang dùng thì vài mili giây sau Explorer tự hiện nó ra:
            // giấu lại ngay, trước khi bận dựng lớp phủ. Không có hình cũ thì đợi tới khi nó mở lại xong.
            let since = Instant::now();
            while stage.is_none() && if j.way == Way::New { since.elapsed() < SETTLE } else { iconic() } {
                std::thread::sleep(Duration::from_micros(700));
                pump();
                if since.elapsed() > HOLD || !alive() { return Ok(()); }
                if number(h, DWMWA_CLOAKED) == 0 { views.cloak(h, true)?; if j.way == Way::New { break; } }
            }
        }
        // Có ứng dụng hiện cửa sổ bé xíu rồi mới nới ra, nên đợi một chút mới biết nó có đáng bay không.
        while j.way == Way::New && !large(h) {
            if begun.elapsed() > 2 * SETTLE || !alive() { return Ok(()); }
            std::thread::sleep(Duration::from_millis(1));
            pump();
        }
        let (mut start, mut again, mut parked, mut tried) = (Instant::now(), 0, iconic(), false);
        // Lần gần nhất cửa sổ hiện ra, kể cả quay ngược giữa chừng.
        let mut opened = start;
        let mut c = Course { from: if j.way == Way::Away { 0.0 } else { 1.0 }, open: j.way != Way::Away, at: f64::MAX };
        let (mut turn, mut front) = (true, GetForegroundWindow());
        loop {
            if !alive() || !IsWindowVisible(h).as_bool() { break; }
            let (now, next) = warp.clock()?;
            // Bấm giữa chừng thì hình quay ngược lại từ chỗ đang đứng. Nhìn thẳng vào cửa sổ, vì tin báo
            // của Windows tới trễ vài chục mili giây.
            if iconic() != parked {
                parked = !parked;
                if !parked { opened = Instant::now(); }
                if c.open == parked { c = Course { from: c.t(next), open: !parked, at: next }; (start, turn) = (Instant::now(), true); }
            }
            // Đã thu nhỏ thì giấu luôn, đằng nào cũng không ai thấy: người dùng có đổi ý giữa chừng thì
            // cửa sổ thật và hiệu ứng của Windows cũng không lộ ra sau hình của mình.
            if !c.open && !tried && parked && start.elapsed() > PARKED { tried = true; native(h, false); hidden = hide().ok(); }
            if c.open && hidden.is_none() { hidden = Some(hide()?); }
            if c.open && number(h, DWMWA_CLOAKED) == 0 {
                again += 1;
                if again > 8 || views.cloak(h, true).is_err() { break; }
            }
            pump();
            // Ứng dụng vừa dời hay đổi cỡ cửa sổ thì theo ngay. Vừa quay ngược thì Windows còn báo cỡ của lúc
            // thu nhỏ: hình đang có vẫn đúng, khoan nắn lại.
            let sure = stage.is_none() || j.way == Way::New || opened.elapsed() > WATCH;
            if !parked && sure {
                let q = frame(h)?;
                if q != r && fits(&q) { (r, turn) = (q, true); }
                let z = warp.size(h);
                if stage.as_ref().is_none_or(|s: &Stage| s.size != z) {
                    if !stage.as_mut().is_some_and(|s: &mut Stage| s.fit(&r, z, edge())) {
                        let s = Stage::new(warp, j, r, z, edge(), &|| if c.open && number(h, DWMWA_CLOAKED) == 0 { let _ = views.cloak(h, true); })?;
                        s.pose(c.t(next), &r, &j.icon)?;
                        show(&s);
                        // Đợi lớp mới lên màn hình rồi mới bỏ lớp cũ.
                        if stage.is_some() { for _ in 0..2 { DwmFlush()?; } }
                        stage = Some(s);
                    }
                    turn = true;
                }
            }
            if let (true, Some(s)) = (turn, &stage) {
                turn = false;
                if c.at == f64::MAX { warp.dev.WaitForCommitCompletion()?; start = Instant::now(); }
                let next = warp.clock()?.1;
                c = Course { from: if c.at == f64::MAX { c.from } else { c.t(next) }, at: next, ..c };
                s.fly(&c, &r, &j.icon)?;
                j.go();
            }
            // Bay xong. Ứng dụng nặng chưa mở lại kịp thì hình đứng đó thay cho nó, trừ khi người dùng đã
            // sang cửa sổ khác.
            let done = c.t(now) == c.end();
            let f = GetForegroundWindow();
            if f != front && !f.is_invalid() { front = f; if done && parked && f != h { break; } }
            if done && !(c.open && parked) || start.elapsed() > if c.open && parked { HOLD } else { LONGEST } { break; }
            // Explorer có thể hiện cửa sổ ra lần nữa. Canh dày trong lúc đầu để giấu lại trước khi kịp thấy.
            std::thread::sleep(Duration::from_millis(if c.open && (parked || opened.elapsed() < WATCH) { 1 } else { 4 }));
        }
        // Cửa sổ thật hiện ra bên dưới rồi mới bỏ lớp phủ, nếu không sẽ chớp một cái.
        let _ = DwmFlush();
        if hidden.take().is_some() { for _ in 0..2 { let _ = DwmFlush(); } }
        if j.way == Way::Away || tried { native(h, true); }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const WIN: [f32; 4] = [200.0, 100.0, 1200.0, 700.0];
    const ICON: [f32; 4] = [500.0, 900.0, 560.0, 960.0];

    #[test]
    fn starts_exactly_on_the_window_and_ends_inside_the_icon() {
        assert_eq!((funnel(0.0, 0.0, WIN, ICON), funnel(0.0, 1.0, WIN, ICON)), ((200.0, 1000.0, 100.0), (200.0, 1000.0, 700.0)));
        assert_eq!((funnel(1.0, 0.0, WIN, ICON), funnel(1.0, 1.0, WIN, ICON)), ((500.0, 60.0, 900.0), (500.0, 60.0, 960.0)));
    }

    /// Đặt hình của cửa sổ tên `DW_BLOOM_WIN` thấp hơn nó đúng 860 điểm ảnh trong hai giây, để đo xem có khớp không.
    #[test]
    #[ignore = "cần một cửa sổ thật đang mở"]
    fn holds_a_picture_below_its_window() {
        use windows::Win32::UI::HiDpi::*;
        unsafe {
            let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            let h = FindWindowW(None, &windows::core::HSTRING::from(std::env::var("DW_BLOOM_WIN").unwrap())).unwrap();
            let (warp, mut r) = (Warp::new().unwrap(), frame(h).unwrap());
            (r.top, r.bottom) = (r.top + 860, r.bottom + 860);
            let j = Job { hwnd: h, icon: RECT { left: 600, top: 1500, right: 660, bottom: 1560 }, under: HWND::default(), way: Way::Away, was: None, ask: Cell::new(false), seen: Cell::new(false) };
            let s = Stage::new(&warp, &j, r, warp.size(h), rim(h), &|| {}).unwrap();
            s.pose(0.0, &r, &j.icon).unwrap();
            let _ = SetWindowPos(s.over, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW);
            for _ in 0..200 { pump(); std::thread::sleep(Duration::from_millis(10)); }
        }
    }

    #[test]
    fn a_curve_passes_through_its_ends_at_the_given_slopes() {
        let k = cubic((3.0, 7.0), (2.0, -5.0), 0.5);
        let (at, slope) = (|x: f32| k[0] + x * (k[1] + x * (k[2] + x * k[3])), |x: f32| k[1] + x * (2.0 * k[2] + 3.0 * x * k[3]));
        assert!((at(0.0) - 3.0).abs() < 1e-5 && (at(0.5) - 7.0).abs() < 1e-5 && (slope(0.0) - 2.0).abs() < 1e-5 && (slope(0.5) + 5.0).abs() < 1e-4);
    }

    #[test]
    fn turning_back_starts_from_where_it_is() {
        let c = Course { from: 1.0, open: true, at: 10.0 };
        assert_eq!((c.t(9.0), c.t(10.0 + OUT as f64), c.t(99.0), c.end()), (1.0, 0.0, 0.0, 0.0));
        let mid = 10.0 + OUT as f64 / 2.0;
        let back = Course { from: c.t(mid), open: false, at: mid };
        assert!((back.t(mid) - 0.5).abs() < 1e-3 && (back.left() - IN / 2.0).abs() < 1e-3 && back.t(mid + 0.1) > back.t(mid));
    }

    #[test]
    fn narrows_downwards_and_never_folds_over() {
        for t in (0..=20).map(|i| i as f32 / 20.0) {
            let v: Vec<_> = (0..=30).map(|i| funnel(t, i as f32 / 30.0, WIN, ICON)).collect();
            assert!(v.windows(2).all(|w| w[1].2 >= w[0].2 && w[1].1 <= w[0].1 + 0.01), "{t}");
        }
        // Chân đã chạm biểu tượng thì đầu cửa sổ vẫn còn rộng: đó là cái phễu.
        assert!(funnel(0.52, 1.0, WIN, ICON).1 < 61.0 && funnel(0.52, 0.0, WIN, ICON).1 > 700.0);
    }

    #[test]
    fn trapezoid_puts_all_four_corners_in_place() {
        let m = trapezoid(800.0, 20.0, (10.0, 600.0, 50.0), (40.0, 500.0, 75.0));
        for (x, y, to) in [(0.0, 0.0, (10.0, 50.0)), (800.0, 0.0, (610.0, 50.0)), (0.0, 20.0, (40.0, 75.0)), (800.0, 20.0, (540.0, 75.0))] {
            let q = x * m.M14 + y * m.M24 + m.M44;
            let at = ((x * m.M11 + y * m.M21 + m.M41) / q, (x * m.M12 + y * m.M22 + m.M42) / q);
            assert!((at.0 - to.0).abs() < 0.01 && (at.1 - to.1).abs() < 0.01, "{at:?} {to:?}");
        }
    }
}
