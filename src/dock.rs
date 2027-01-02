//! Thanh ứng dụng thay cho taskbar. Cùng cách làm với đảo: một cửa sổ chỉ để hiển thị,
//! một cửa sổ vô hình nhận chuột, và ngủ hẳn khi không có gì chuyển động.
use crate::apps::{self, Ask, Got, Icon, Id, Lister, Pin, Shell};
use crate::bloom::{self, Bloom, Way};
use crate::glass::Glass;
use crate::gpu::{Bitmap, Font, Gpu, Painter, Params, Surface};
use crate::icons::Icons;
use crate::keys::Keys;
use crate::lang::{self, Tongue};
use crate::launcher::{self, Launcher};
use crate::log;
use crate::jump::{self, Deed, What};
use crate::menu::Item;
use crate::options::{self, Pick, Target};
use crate::notes;
use crate::preview::{self, Preview};
use crate::shelf;
use crate::quick::{self, Levels, Page, Panel, Radios, Status};
use crate::spring::Spring;
use crate::ui::R;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};
use windows::core::{w, Result};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const ICON: f32 = 40.0;
const ZOOM: f32 = 54.0;
const GAP: f32 = 9.0;
const PAD: f32 = 11.0;
/// Nút trạng thái: ba biểu tượng nhỏ chung một khung.
const QUICK: f32 = 92.0;
const BAR: f32 = 58.0;
/// Từ đáy thanh tới đáy biểu tượng; dấu chấm "đang mở" nằm trong khoảng này.
const FOOT: f32 = 10.0;
/// Từ đáy thanh tới mép dưới màn hình.
const FLOAT: f32 = 8.0;
const CANVAS: (f32, f32) = (1200.0, 150.0);
/// Theo dõi nền thêm bao lâu sau khi có gì đó vừa đổi, rồi mới để ảnh đứng yên.
const LINGER: Duration = Duration::from_millis(2500);
/// Bảng đổi ngôn ngữ ở lại bao lâu sau lần bấm cuối.
const SHUT: Duration = Duration::from_millis(1000);
const HIDE_AFTER: Duration = Duration::from_millis(450);
/// Rê chuột trên biểu tượng bao lâu thì mở bảng xem trước, và rời ra bao lâu thì đóng.
const HOVER: Duration = Duration::from_millis(420);
const PART: Duration = Duration::from_millis(260);
/// Cầm file dừng trên biểu tượng bao lâu thì đưa cửa sổ của nó lên, để thả thẳng vào trong.
const LIFT_UP: Duration = Duration::from_millis(900);
/// Đợi Shell nhiều nhất bấy lâu rồi mở menu với những gì biết chắc.
const ANSWER: Duration = Duration::from_millis(700);
pub const WM_WORKER: u32 = WM_APP + 20;
const WM_BAR: u32 = WM_APP + 21;
const WM_TURN: u32 = WM_APP + 22;
const WM_START: u32 = WM_APP + 23;

const WHITE: [f32; 3] = [1.0; 3];
const AMBER: [f32; 3] = [1.0, 0.72, 0.25];

#[derive(PartialEq)]
pub enum Ev { Move(i32, i32), Leave, Down(i32), Up(i32), Middle(i32), Ask(i32), Menu(i32), Window(u32, isize), Worker, Turn(bool), Start }

thread_local!(static EVENTS: RefCell<VecDeque<Ev>> = const { RefCell::new(VecDeque::new()) });
thread_local!(static HOOK: Cell<u32> = const { Cell::new(u32::MAX) });
// Chỗ của biểu tượng ứng với từng cửa sổ, để trả lời ngay khi Windows hỏi lúc thu nhỏ.
thread_local!(static HOMES: RefCell<Vec<(isize, RECT)>> = const { RefCell::new(Vec::new()) });
// Hiệu ứng, và cửa sổ của thanh, để giấu cửa sổ ngay trong lúc Windows còn đứng chờ.
thread_local!(static FLY: RefCell<Option<(Bloom, HWND)>> = const { RefCell::new(None) });
/// Windows hỏi cửa sổ sắp thu nhỏ thì bay về đâu.
const HOME: usize = 5;

pub fn next_event() -> Option<Ev> { EVENTS.with_borrow_mut(|q| q.pop_front()) }

fn push(e: Ev) {
    EVENTS.with_borrow_mut(|q| match (q.back_mut(), &e) {
        (Some(last @ Ev::Move(..)), Ev::Move(..)) => *last = e,
        (Some(last), _) if *last == e && !matches!(e, Ev::Turn(_)) => {}
        _ => q.push_back(e),
    });
}

fn home_of(h: HWND) -> Option<RECT> { HOMES.with_borrow(|v| v.iter().find(|i| i.0 == h.0 as isize).map(|i| i.1)) }

/// Cho cửa sổ chảy ra từ biểu tượng, hoặc chảy ngược vào đó. `ask`: nhờ bên kia ra lệnh cho cửa sổ luôn.
fn fly(h: HWND, way: Way, ask: bool) -> bool {
    match (home_of(h), FLY.with_borrow(|f| f.clone())) { (Some(r), Some((b, under))) => b.turn(h, r, under, way, ask), _ => false }
}

/// Cửa sổ đang thu nhỏ bằng nút của chính nó: phủ hình lên trước.
pub fn leaving(h: HWND) { fly(h, Way::Away, false); }

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let (x, y) = (lp.0 as i16 as i32, (lp.0 >> 16) as i16 as i32);
    match msg {
        WM_MOUSEMOVE => {
            let mut t = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
            let _ = TrackMouseEvent(&mut t);
            push(Ev::Move(x, y));
        }
        WM_MOUSELEAVE => push(Ev::Leave),
        WM_LBUTTONDOWN => { SetCapture(hwnd); push(Ev::Down(x)); }
        WM_LBUTTONUP => { let _ = ReleaseCapture(); push(Ev::Up(x)); }
        WM_MBUTTONUP => push(Ev::Middle(x)),
        WM_RBUTTONDOWN => push(Ev::Ask(x)),
        WM_RBUTTONUP => push(Ev::Menu(x)),
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_WORKER => push(Ev::Worker),
        WM_TURN => push(Ev::Turn(wp.0 != 0)),
        WM_START => push(Ev::Start),
        WM_BAR => {}
        _ if msg == HOOK.get() && wp.0 == HOME => {
            // Tài liệu ghi RECT, nhưng Windows thật ra gửi và đọc bốn số 16 bit.
            let ask = lp.0 as *mut (isize, [i16; 4]);
            let h = HWND((*ask).0 as _);
            let Some(mut r) = home_of(h) else { return LRESULT(0) };
            // Trả lời một chỗ rỗng thì Windows bỏ luôn hiệu ứng của nó, chỉ còn hiệu ứng của mình.
            // Mở lại bằng Alt+Tab là chuyển cửa sổ chứ không phải mở ứng dụng, nên cũng không cần hiệu ứng nào.
            if FLY.with_borrow(|f| f.clone()).is_some_and(|(b, under)| !IsIconic(h).as_bool() || b.covers(h, r, under)) { r = RECT::default(); }
            (*ask).1 = [r.left, r.top, r.right, r.bottom].map(|v| v as i16);
            return LRESULT(1);
        }
        _ if msg == HOOK.get() => push(Ev::Window(wp.0 as u32, lp.0)),
        _ => return DefWindowProcW(hwnd, msg, wp, lp),
    }
    LRESULT(0)
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind { Search, App, Line, Tray, Lang, Quick, Bell }

struct Slot {
    kind: Kind,
    name: String,
    path: String,
    id: Id,
    pinned: bool,
    wins: Vec<HWND>,
    /// Cỡ hiện tại; 0 khi mới thêm hoặc sắp biến mất.
    size: Spring,
    /// Lệch ngang khi đang đổi chỗ, và nảy lên khi mở hoặc cần chú ý.
    shift: Spring,
    hop: Spring,
    alert: bool,
    /// Đang chờ ứng dụng mở lên, nảy tới lúc này là thôi.
    busy: Option<Instant>,
}

impl Slot {
    fn new(kind: Kind, name: &str, size: f32) -> Self {
        Self {
            kind, name: name.into(), path: String::new(), id: Id::default(), pinned: kind != Kind::App, wins: Vec::new(),
            size: Spring::at(size), shift: Spring::at(0.0), hop: Spring::at(0.0), alert: false, busy: None,
        }
    }
    /// Chiều cao; các nút khác đều vuông.
    fn tall(&self) -> f32 { if self.kind == Kind::Quick { ICON } else { self.size.x } }
    fn rest(&self) -> f32 { if self.kind == Kind::Line { 1.0 } else if self.kind == Kind::Quick { QUICK } else if self.pinned || !self.wins.is_empty() { ICON } else { 0.0 } }
    fn gap(&self) -> f32 { GAP * (self.size.x / self.rest().max(1.0)).clamp(0.0, 1.0) }
    /// Đưa file cho Zalo trên dòng lệnh không có tác dụng gì, nên việc này đi đường riêng.
    fn zalo(&self) -> bool { self.id.exe.ends_with("\\zalo.exe") || self.id.exe.is_empty() && self.name == "Zalo" }
    fn jump(&mut self) { self.hop.to(0.0, 0.42, 0.42); self.hop.v = 190.0; }
}

/// Tâm từng biểu tượng tính từ giữa thanh, và bề rộng thanh.
fn layout(sizes: impl Iterator<Item = (f32, f32)> + Clone) -> (Vec<f32>, f32) {
    let total: f32 = sizes.clone().map(|(s, g)| s + g).sum::<f32>() - GAP + 2.0 * PAD;
    let mut x = -total / 2.0 + PAD;
    (sizes.map(|(s, g)| { let c = x + s / 2.0; x += s + g; c }).collect(), total)
}

/// Biểu tượng cách chuột `d` thì phóng to bao nhiêu: êm, và chỉ lan nhẹ sang hai bên.
fn zoom(d: f32) -> f32 {
    let t = (1.0 - d.abs() / (1.7 * (ICON + GAP))).clamp(0.0, 1.0);
    ICON + (ZOOM - ICON) * t * t * (3.0 - 2.0 * t)
}

pub enum Pic { Wait, Raw(Icon), Ready(Bitmap), None }

pub enum Action { Settings, Peek, Volume(f32), Mute, Bright(u8), Menu(Vec<Item>, POINT),
    /// Hỏi muốn gửi các file này cho ai trong Zalo.
    Zalo(Vec<shelf::Item>),
    /// Ứng dụng có tên này không mở được file vừa thả.
    Sorry(String) }

/// Đã hỏi ứng dụng này làm được gì. `open`: chuột đã thả, có trả lời là mở menu, trễ nhất là `by`.
struct Due { path: String, got: Option<Vec<Deed>>, open: Option<Target>, by: Instant }

pub struct Spot { pub mon: RECT, pub scale: f32 }

pub struct Dock {
    view: HWND,
    touch: HWND,
    surface: Surface,
    spot: Spot,
    dir: PathBuf,
    /// Tự ẩn; và có giữ chỗ ở đáy màn hình không.
    auto: bool,
    reserve: bool,
    shell: Shell,
    /// Hỏi riêng xem ứng dụng làm được gì: có treo thì cũng không cản việc mở ứng dụng.
    probe: Shell,
    lister: Lister,
    known: HashMap<isize, Id>,
    slots: Vec<Slot>,
    pics: HashMap<String, Pic>,
    active: HWND,
    /// Vị trí chuột tính từ giữa thanh.
    mouse: Option<f32>,
    /// (biểu tượng, vị trí lúc nhấn, đã kéo đi chưa)
    press: Option<(usize, f32, bool)>,
    hide: Spring,
    width: Spring,
    label: Spring,
    named: usize,
    full: bool,
    away: bool,
    hide_at: Option<Instant>,
    refresh_at: Option<Instant>,
    /// Lúc cho tiến trình hỏi Shell nghỉ.
    rest_at: Option<Instant>,
    placed: Cell<(i32, i32, i32, i32)>,
    glass: Glass,
    /// Còn theo dõi nền tới lúc này, và khi nào xem lại các cửa sổ nằm phía sau.
    until: Instant,
    look_at: Option<Instant>,
    behind: Vec<(isize, RECT)>,
    /// Thông báo mới nhất người dùng đã xem.
    read_to: i64,
    lit: bool,
    /// Menu đang mở cho ứng dụng nào, và menu còn đợi Shell trả lời.
    asked: Option<Target>,
    due: Option<Due>,
    pub launcher: Option<Launcher>,
    /// Danh sách ứng dụng của lần mở trước, để lần sau có ngay mà không phải đợi.
    apps: Vec<Pin>,
    /// Các ứng dụng ở trang đầu của bảng: giữ sẵn biểu tượng để lần sau mở ra là thấy.
    front: Vec<String>,
    /// Bảng điều khiển nhanh, chỉ tồn tại khi đang mở.
    pub panel: Option<Panel>,
    /// Bảng xem trước cửa sổ, cũng chỉ tồn tại khi đang mở.
    pub peek: Option<Preview>,
    /// Ứng dụng đang nằm dưới chuột, lúc mở bảng xem trước cho nó, và lúc đóng bảng.
    aim: Option<String>,
    aim_at: Option<Instant>,
    part_at: Option<Instant>,
    /// Đang có file được kéo ngang qua thanh.
    carry: bool,
    /// Ứng dụng vừa được giao file.
    gave: Option<String>,
    radios: Radios,
    status: Status,
    /// Nơi nhận biểu tượng của các ứng dụng chạy ngầm.
    icons: Option<Rc<Icons>>,
    /// Hiệu ứng mở cửa sổ từ biểu tượng.
    bloom: Option<Bloom>,
    /// Ngôn ngữ của cửa sổ đang gõ, và mã ngắn của nó.
    tongue: (u16, String),
    /// Vừa đổi sang cách gõ nào bằng phím, và lúc nào: các cửa sổ cần một chút thời gian mới theo kịp.
    turned: Option<(Tongue, Instant)>,
    turns: bool,
    /// Phím Windows bấm một mình thì mở bảng ứng dụng.
    start: bool,
    /// Chỉ có khi cần đón một trong hai việc trên.
    keys: Option<Keys>,
    /// Lúc bảng đổi ngôn ngữ tự đóng.
    shut_at: Option<Instant>,
    volume: Option<(f32, bool)>,
    bright: Option<u8>,
    animating: bool,
    dirty: bool,
    last: Instant,
    snap: Option<PathBuf>,
}

fn window(ex: WINDOW_EX_STYLE, r: (i32, i32, i32, i32)) -> Result<HWND> {
    unsafe {
        let inst: HINSTANCE = GetModuleHandleW(None)?.into();
        RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(wndproc), hInstance: inst, hCursor: LoadCursorW(None, IDC_ARROW)?, lpszClassName: w!("DynamicWindowsDock"), ..Default::default() });
        CreateWindowExW(ex | WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, w!("DynamicWindowsDock"), w!("DynamicWindows Dock"),
            WS_POPUP, r.0, r.1, r.2, r.3, None, None, Some(inst), None)
    }
}

impl Dock {
    pub fn new(gpu: &Gpu, spot: Spot, auto: bool, reserve: bool, dir: &Path, icons: Option<Rc<Icons>>) -> Result<Self> {
        unsafe {
            let m = spot.mon;
            let size = (((CANVAS.0 * spot.scale) as i32).min(m.right - m.left) & !1, (CANVAS.1 * spot.scale) as i32);
            let view = window(WS_EX_LAYERED | WS_EX_TRANSPARENT, ((m.left + m.right - size.0) / 2, m.bottom - size.1, size.0, size.1))?;
            let touch = window(WINDOW_EX_STYLE(0), (m.left, m.bottom, 1, 1)).inspect_err(|_| { let _ = DestroyWindow(view); })?;
            let surface = match gpu.surface(view, (size.0 as u32, size.1 as u32), true) {
                Ok(s) => s,
                Err(e) => { let _ = (DestroyWindow(view), DestroyWindow(touch)); return Err(e); }
            };
            if let Err(e) = shelf::listen(touch, dir, true) { log::line(&format!("Thanh không nhận được kéo thả: {e}")); }
            HOOK.set(RegisterWindowMessageW(w!("SHELLHOOK")));
            let _ = RegisterShellHookWindow(touch);
            let mut shell = Shell::new(touch, WM_WORKER);
            shell.ask(Ask::Pins(dir.join("dock.txt")));
            shell.ask(Ask::Installed);
            let slots = vec![Slot::new(Kind::Search, tr!("Ứng dụng và nguồn", "Apps and power"), ICON), Slot::new(Kind::Line, "", 1.0),
                Slot::new(Kind::Tray, tr!("Đang chạy ngầm", "Running in the background"), ICON), Slot::new(Kind::Quick, tr!("Wi-Fi, Bluetooth, âm thanh", "Wi-Fi, Bluetooth, sound"), QUICK), Slot::new(Kind::Bell, tr!("Thông báo và lịch", "Notifications and calendar"), ICON)];
            let at = ((m.left + m.right - size.0) / 2 - m.left, m.bottom - size.1 - m.top);
            let glass = Glass::new(view, RECT { left: at.0, top: at.1, right: at.0 + size.0, bottom: at.1 + size.1 });
            let mut d = Self {
                view, touch, surface, spot, dir: dir.into(), auto, reserve: false, shell, probe: Shell::new(touch, WM_WORKER), lister: Lister::start(touch, WM_WORKER), known: HashMap::new(), slots, pics: HashMap::new(),
                active: GetForegroundWindow(), mouse: None, press: None, hide: Spring::at(1.0), width: Spring::at(200.0), label: Spring::at(0.0), named: 0,
                full: false, away: false, hide_at: None, refresh_at: None, rest_at: None, placed: Cell::new((0, 0, 0, 0)), launcher: None, apps: Vec::new(), front: Vec::new(),
                glass, until: Instant::now(), look_at: Some(Instant::now()), behind: Vec::new(), read_to: notes::now(), lit: false, asked: None, due: None,
                panel: None, peek: None, aim: None, aim_at: None, part_at: None, carry: false, gave: None, radios: Radios::start(touch, WM_WORKER), status: Status::default(), icons, bloom: None, tongue: Default::default(), turned: None, turns: false, start: false, keys: None, shut_at: None, volume: None, bright: None,
                animating: true, dirty: true, last: Instant::now(), snap: None,
            };
            d.tongues();
            if reserve && !auto { d.reserve(); }
            d.reveal();
            // Tự ẩn thì vẫn ló ra một lúc, để người dùng biết nó ở đâu.
            if auto { d.hide_at = Some(Instant::now() + Duration::from_millis(1800)); }
            let _ = ShowWindow(touch, SW_SHOWNOACTIVATE);
            Ok(d)
        }
    }

    fn bar(&self) -> APPBARDATA {
        APPBARDATA { cbSize: std::mem::size_of::<APPBARDATA>() as u32, hWnd: self.touch, uCallbackMessage: WM_BAR, uEdge: ABE_BOTTOM, ..Default::default() }
    }

    /// Giữ chỗ ở đáy, để cửa sổ phóng to không nằm đè dưới thanh.
    pub fn reserve(&mut self) {
        let mut b = self.bar();
        let m = self.spot.mon;
        unsafe {
            if self.reserve { SHAppBarMessage(ABM_REMOVE, &mut b); }
            self.reserve = true;
            SHAppBarMessage(ABM_NEW, &mut b);
            let h = ((BAR + FLOAT + 4.0) * self.spot.scale) as i32;
            b.rc = RECT { left: m.left, top: m.bottom - h, right: m.right, bottom: m.bottom };
            SHAppBarMessage(ABM_QUERYPOS, &mut b);
            b.rc.top = b.rc.bottom - h;
            SHAppBarMessage(ABM_SETPOS, &mut b);
        }
        self.placed.set((0, 0, 0, 0));
        self.place();
    }

    pub fn differs(&self, s: &Spot) -> bool { self.spot.mon != s.mon || self.spot.scale != s.scale }

    /// Lưu khung kế tiếp ra file (chỉ dùng khi thử nghiệm).
    pub fn snap_to(&mut self, p: PathBuf) {
        if let Some(l) = &mut self.launcher { (l.snap, l.dirty) = (Some(p.with_file_name("search.bmp")), true); }
        if let Some(q) = &mut self.peek { (q.snap, q.dirty) = (Some(p.with_file_name("peek.bmp")), true); }
        if let Some(q) = &mut self.panel { (q.snap, q.dirty) = (Some(p.with_file_name("quick.bmp")), true); }
        self.snap = Some(p);
        self.dirty = true;
    }

    pub fn reserving(&self) -> bool { self.reserve }

    fn shown(&self) -> bool { self.hide.target == 0.0 }

    fn reveal(&mut self) {
        self.hide_at = None;
        if self.full || self.away || self.shown() { return; }
        self.hide.to(0.0, 0.42, 0.80);
        self.until = Instant::now() + LINGER;
        self.look_at = Some(Instant::now());
        self.wake();
        self.raise();
        self.place();
    }

    fn conceal(&mut self) {
        self.hide_at = None;
        self.hide.to(1.0, 0.34, 1.0);
        self.mouse = None;
        self.wake();
        self.place();
    }

    /// Nhường chỗ khi có ứng dụng toàn màn hình, hoặc khi taskbar thật tạm hiện ra.
    pub fn yield_to(&mut self, full: bool, away: bool) {
        if (full, away) == (self.full, self.away) { return; }
        (self.full, self.away) = (full, away);
        self.tongues();
        if full || away { (self.launcher, self.panel, self.peek) = (None, None, None); self.conceal(); } else if self.auto { self.place(); } else { self.reveal(); }
    }

    pub fn raise(&self) {
        if self.full || self.away { return; }
        for h in [self.view, self.touch] {
            unsafe { let _ = SetWindowPos(h, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE); }
        }
    }

    /// Vùng nhận chuột: khớp thanh khi đang hiện, một vạch mảnh sát đáy khi đang ẩn.
    fn place(&self) {
        let (m, s) = (self.spot.mon, self.spot.scale);
        let mid = (m.left + m.right) / 2;
        let r = if self.full || self.away {
            (m.left, m.bottom, 1, 1)
        } else if self.shown() {
            let inside = self.mouse.is_some();
            let half = ((self.rest_width() / 2.0 + if inside { 26.0 } else { 0.0 }) * s) as i32;
            let h = ((BAR + FLOAT + if inside { ZOOM - ICON + 2.0 } else { 0.0 }) * s) as i32;
            (mid - half, m.bottom - h, half * 2, h)
        } else {
            let half = (m.right - m.left) / 4;
            (mid - half, m.bottom - 2, half * 2, 2)
        };
        if self.placed.replace(r) != r {
            unsafe { let _ = SetWindowPos(self.touch, Some(HWND_TOPMOST), r.0, r.1, r.2, r.3, SWP_NOACTIVATE); }
        }
    }

    fn rest_width(&self) -> f32 { layout(self.slots.iter().map(|s| (s.rest(), if s.rest() > 0.0 { GAP } else { 0.0 }))).1 }

    /// Nhiều ứng dụng quá thì thu nhỏ cả thanh cho vừa màn hình.
    fn fit(&self) -> f32 {
        let room = (self.spot.mon.right - self.spot.mon.left) as f32 / self.spot.scale;
        ((room.min(CANVAS.0) - 60.0) / (self.rest_width() + 30.0)).min(1.0)
    }

    fn wake(&mut self) {
        if !self.animating { self.animating = true; self.last = Instant::now(); }
        self.dirty = true;
        unsafe { let _ = ShowWindow(self.view, SW_SHOWNOACTIVATE); }
    }

    /// Đổi toạ độ ngang trong cửa sổ chuột sang khoảng cách tới giữa thanh.
    fn local(&self, x: i32) -> f32 {
        let w = self.placed.get().2;
        (x as f32 - w as f32 / 2.0) / self.spot.scale / self.fit()
    }

    fn at(&self, x: f32) -> Option<usize> {
        let (c, _) = layout(self.slots.iter().map(|s| (s.size.x, s.gap())));
        self.slots.iter().zip(c).position(|(s, c)| s.kind != Kind::Line && s.size.x > 8.0 && (x - c).abs() <= (s.size.x + GAP) / 2.0)
    }

    pub fn handle(&mut self, e: Ev) -> Option<Action> {
        match e {
            Ev::Move(x, _) => {
                self.hide_at = None;
                if !self.shown() { self.reveal(); return None; }
                let x = self.local(x);
                let fresh = self.mouse.replace(x).is_none();
                if fresh { self.listen(); self.place(); self.until = Instant::now() + LINGER; }
                if let Some(i) = self.at(x) { self.named = i; }
                self.drag(x);
                self.hover(self.at(x));
                self.wake();
            }
            Ev::Leave => {
                if self.press.is_some_and(|p| p.2) { return None; }
                self.mouse = None;
                self.hover(None);
                self.until = Instant::now() + LINGER;
                self.place();
                self.wake();
                self.maybe_hide();
            }
            Ev::Down(x) => {
                let x = self.local(x);
                self.press = self.at(x).map(|i| (i, x, false));
                self.unpeek();
                self.wake();
            }
            Ev::Up(x) => {
                let (i, _, moved) = self.press.take()?;
                self.wake();
                if moved { self.slots[i].shift.to(0.0, 0.32, 0.8); self.save(); }
                else if self.at(self.local(x)) == Some(i) { self.click(i); }
            }
            Ev::Middle(x) => if let Some(i) = self.at(self.local(x)) {
                if self.slots[i].kind == Kind::App { self.unpeek(); self.open(i); }
            },
            Ev::Ask(x) => {
                self.unpeek();
                if let Some(s) = self.at(self.local(x)).map(|i| &self.slots[i]).filter(|s| s.kind == Kind::App) { let (p, id) = (s.path.clone(), s.id.clone()); self.ask_deeds(&p, &id); }
            }
            Ev::Menu(x) => return self.menu(self.at(self.local(x))),
            Ev::Window(code, h) => self.window_event(code, HWND(h as _)),
            Ev::Turn(back) => self.turn(back),
            Ev::Start => { if !self.full && !self.away { self.reveal(); self.search(false); } }
            Ev::Worker => {
                let mut mine = false;
                while let Some(w) = self.lister.next() { mine = true; self.arrange(w); }
                while let Some(r) = self.radios.next() { mine = true; self.radio(r); }
                // Mở ứng dụng từ một thông báo thì bảng cũng đóng lại.
                if let Some(p) = self.panel.as_mut().and_then(|p| p.listen()) { self.panel = None; self.shell.ask(Ask::Open(p)); self.closed(); }
                match (&self.icons, &mut self.panel) {
                    (Some(i), Some(p)) if p.page() == Page::Tray => { mine = true; p.icons(i.list()); }
                    (Some(i), _) => i.watch(self.touch, false),
                    _ => {}
                }
                let (mut sorry, mut menu) = (None, None);
                while let Some(g) = self.probe.next() {
                    mine = false;
                    if let Got::Jump(p, v) = g { menu = self.jumped(p, v).or(menu); }
                }
                while let Some(g) = self.shell.next() {
                    mine = false;
                    if let Got::Opened(ok) = g { sorry = self.gave.take().filter(|_| !ok); }
                    self.got(g);
                }
                if !mine && self.shell.idle() { self.rest_at = Some(Instant::now() + Duration::from_secs(3)); }
                return menu.or(sorry.map(Action::Sorry));
            }
        }
        None
    }

    /// Chuột vừa tới biểu tượng `i`, hoặc rời khỏi thanh. Bảng đang mở sẵn thì trượt sang ngay.
    fn hover(&mut self, i: Option<usize>) {
        if self.press.is_some() { return; }
        let i = i.filter(|i| self.slots[*i].kind == Kind::App && !self.slots[*i].wins.is_empty());
        let path = i.map(|i| self.slots[i].path.clone());
        if path.is_some() { self.part_at = None; }
        if path == self.aim { return; }
        let open = self.peek.as_ref().is_some_and(|p| !p.leaving());
        self.aim_at = path.is_some().then(|| Instant::now() + if self.carry { LIFT_UP } else if open { Duration::ZERO } else { HOVER });
        if path.is_none() && open { self.part_at = Some(Instant::now() + PART); }
        self.aim = path;
    }

    /// Cho bảng xem trước đi, và không mở lại tới khi chuột sang biểu tượng khác.
    fn unpeek(&mut self) {
        (self.aim_at, self.part_at) = (None, None);
        if let Some(p) = &mut self.peek { p.leave(); }
    }

    fn show_peek(&mut self) {
        self.aim_at = None;
        if self.carry {
            if let Some(h) = self.aim.as_ref().and_then(|p| self.slots.iter().find(|s| s.path == *p)).and_then(|s| s.wins.first()) { bring(*h); }
            return;
        }
        if self.launcher.is_some() || self.panel.is_some() || self.asked.is_some() || !self.shown() { return; }
        let Some(i) = self.aim.as_ref().and_then(|p| self.slots.iter().position(|s| s.kind == Kind::App && s.path == *p && !s.wins.is_empty())) else { return };
        if self.peek.as_ref().is_some_and(|p| !p.leaving() && p.path == self.slots[i].path) { return; }
        let (m, s) = (self.spot.mon, self.spot.scale);
        if self.peek.is_none() {
            match Preview::open(m, m.bottom - ((BAR + FLOAT + preview::LIFT) * s) as i32, s, self.rest_width()) {
                Ok(p) => self.peek = Some(p),
                Err(e) => return log::line(&format!("Không mở được bảng xem trước: {e}")),
            }
        }
        let (c, _) = layout(self.slots.iter().map(|s| (s.rest(), if s.rest() > 0.0 { GAP } else { 0.0 })));
        let x = (m.left + m.right) / 2 + (c[i] * s * self.fit()) as i32;
        if let Some(p) = &mut self.peek { p.aim(&self.slots[i].path, x, &self.slots[i].wins); }
        self.wake();
    }

    /// File đang được kéo qua thanh, hoặc vừa thả xuống một biểu tượng.
    pub fn drag_event(&mut self, e: shelf::Ev) -> Option<Action> {
        match e {
            shelf::Ev::Enter(_) => { self.carry = true; self.press = None; self.unpeek(); }
            shelf::Ev::Over(x, _) => {
                self.hide_at = None;
                if !self.shown() { self.reveal(); shelf::ACCEPT.set(false); return None; }
                let x = self.local(x - self.placed.get().0);
                if self.mouse.replace(x).is_none() { self.place(); self.until = Instant::now() + LINGER; }
                let i = self.at(x).filter(|i| self.slots[*i].kind == Kind::App);
                shelf::ACCEPT.set(i.is_some());
                if let Some(i) = i { self.named = i; }
                self.hover(i);
                self.wake();
            }
            shelf::Ev::Leave => self.let_go(),
            shelf::Ev::Drop(x, _, items) => {
                let i = self.at(self.local(x - self.placed.get().0)).filter(|i| self.slots[*i].kind == Kind::App);
                self.let_go();
                let s = &mut self.slots[i?];
                if items.is_empty() { return None; }
                if s.zalo() { return Some(Action::Zalo(items)); }
                s.jump();
                if s.wins.is_empty() { s.busy = Some(Instant::now() + Duration::from_secs(6)); }
                self.gave = Some(s.name.clone());
                self.shell.ask(Ask::With(s.path.clone(), s.id.exe.clone(), items.into_iter().map(|i| i.path).collect()));
            }
        }
        None
    }

    fn let_go(&mut self) {
        (self.carry, self.mouse) = (false, None);
        self.hover(None);
        self.until = Instant::now() + LINGER;
        self.place();
        self.wake();
        self.maybe_hide();
    }

    pub fn peek_event(&mut self, e: preview::Ev) {
        self.part_at = if matches!(e, preview::Ev::Leave) { Some(Instant::now() + PART) } else { None };
        match self.peek.as_mut().and_then(|p| p.handle(e)) {
            Some(preview::Act::Pick(h)) => { self.unpeek(); focus(h); }
            Some(preview::Act::Shut(h)) => unsafe { let _ = PostMessageW(Some(h), WM_CLOSE, WPARAM(0), LPARAM(0)); },
            None => {}
        }
    }

    pub fn peek_frame(&mut self, gpu: &Gpu, tint: f32, motion: bool, liquid: bool) -> Result<()> {
        self.upload(gpu);
        let Some(p) = &mut self.peek else { return Ok(()) };
        p.frame(gpu, &self.pics, tint, motion, liquid)?;
        if p.gone() { self.peek = None; self.closed(); self.wake(); }
        Ok(())
    }

    /// Có cửa sổ vừa mở, đóng, đổi chỗ, hoặc hình nền vừa đổi: xem lại phía sau thanh có gì.
    pub fn stirred(&mut self) { if self.look_at.is_none() { self.look_at = Some(Instant::now() + Duration::from_millis(60)); } }

    /// Hình nền hoặc giao diện Windows vừa đổi.
    pub fn repaper(&mut self) { self.until = Instant::now() + LINGER; self.tongues(); }

    /// Chỉ cài một cách gõ thì không cần nút chọn, y như taskbar của Windows.
    fn tongues(&mut self) {
        self.listen();
        let n = lang::list(self.tongue.0).len();
        // Đang toàn màn hình, hoặc taskbar thật đang hiện, thì phím Windows là của Windows.
        let (turn, start) = (n > 2 && self.turns, self.start && !self.full && !self.away);
        crate::keys::set(turn, start);
        // Bản chạy thử không đụng tới bàn phím của người đang dùng máy, trừ khi được bảo.
        let own = !std::env::args().any(|a| a == "--debug") || std::env::var_os("DW_KEYS").is_some();
        if !turn && !self.start { self.keys = None; } else if self.keys.is_none() && own { self.keys = Keys::start(self.touch, WM_TURN, WM_START); }
        let need = n > 1;
        match self.slots.iter().position(|s| s.kind == Kind::Lang) {
            Some(i) => self.slots[i].pinned = need,
            None if need => {
                let at = self.slots.iter().position(|s| s.kind == Kind::Quick).unwrap_or(0);
                self.slots.insert(at, Slot::new(Kind::Lang, tr!("Ngôn ngữ gõ", "Input language"), ICON));
            }
            None => {}
        }
        self.wake();
    }

    fn listen(&mut self) {
        let l = lang::now();
        if l != 0 && l != self.tongue.0 { self.tongue = (l, lang::tag(l)); self.wake(); }
    }

    /// Windows + phím cách: sang cách gõ kế tiếp, và cho thấy đang ở đâu trong danh sách.
    fn turn(&mut self, back: bool) {
        let h = unsafe { GetForegroundWindow() };
        let mut v = lang::list(lang::now());
        if let Some((t, _)) = self.turned.as_ref().filter(|t| t.1.elapsed() < Duration::from_millis(1500)) { lang::pick(&mut v, t); }
        let Some(t) = v.get(lang::step(&v, back)).cloned() else { return };
        if let Err(e) = lang::choose(&t, h) { return log::line(&format!("Không đổi được ngôn ngữ gõ: {e}")); }
        lang::pick(&mut v, &t);
        self.tongue = (t.code(), t.tag.clone());
        self.turned = Some((t, Instant::now()));
        self.refresh_at = Some(Instant::now() + Duration::from_millis(400));
        self.wake();
        // Đang xem phim hay chơi game toàn màn hình thì chỉ đổi, không hiện gì. Bảng khác đang mở cũng để yên.
        if self.full { return; }
        match &mut self.panel {
            Some(p) if p.page() == Page::Switch => p.tongues(v),
            Some(_) => return,
            None => {
                let i = self.slots.iter().position(|s| s.kind == Kind::Lang).unwrap_or(0);
                self.show_panel(i, Page::Switch, v, Vec::new());
            }
        }
        self.shut_at = Some(Instant::now() + SHUT);
    }

    fn look(&mut self) {
        self.look_at = None;
        if !self.shown() { return; }
        let (m, s) = (self.spot.mon, self.spot.scale);
        let (mid, half) = ((m.left + m.right) / 2, (self.rest_width() / 2.0 * s) as i32);
        let new = apps::behind(RECT { left: mid - half, top: m.bottom - ((BAR + FLOAT) * s) as i32, right: mid + half, bottom: m.bottom - (FLOAT * s) as i32 });
        if new != self.behind { self.behind = new; self.until = Instant::now() + LINGER; }
    }

    /// Kính lỏng cần nền mới thì theo dõi màn hình; đứng yên thì giữ ảnh cũ và không tốn gì.
    pub fn backdrop(&mut self, gpu: &Gpu, liquid: bool) {
        let open = self.launcher.is_some() || self.panel.is_some() || self.peek.is_some() || self.asked.is_some();
        let live = self.shown() && (self.mouse.is_some() || open || !self.behind.is_empty() || Instant::now() < self.until);
        let was = self.glass.live();
        self.glass.set(gpu, liquid, live);
        // Khung cuối trước khi nghỉ có thể chỉ là tiếng vọng, đã chép nhưng chưa vẽ.
        if self.glass.poll(gpu) || was && !live { self.dirty = true; }
        if self.glass.turning() && self.shown() { self.wake(); }
        if let Some(p) = &mut self.panel { p.poll(gpu, liquid); }
        if let Some(p) = &mut self.peek { p.poll(gpu, liquid); }
        if let Some(l) = &mut self.launcher { l.poll(gpu, liquid); }
    }

    /// Bao lâu hỏi nền mới một lần: đều tay khi đang dùng, thưa hơn khi chỉ có cửa sổ nằm sau.
    pub fn pace(&self) -> Option<u32> {
        let busy = self.mouse.is_some() || self.launcher.is_some() || self.panel.is_some() || self.peek.is_some() || self.asked.is_some();
        self.glass.live().then_some(if busy { 16 } else { 33 })
    }

    /// Có đón Windows + phím cách không, và có đón phím Windows bấm một mình không.
    pub fn set_keys(&mut self, turns: bool, start: bool) { if (self.turns, self.start) != (turns, start) { (self.turns, self.start) = (turns, start); self.tongues(); } }

    pub fn set_bloom(&mut self, on: bool, motion: bool) {
        self.bloom = if !on || !motion { None } else { self.bloom.take().or_else(|| Some(Bloom::start())) };
        FLY.set(self.bloom.clone().map(|b| (b, self.view)));
        self.homes();
    }

    /// Chỗ của biểu tượng trên màn hình, đúng như đang vẽ. Thanh đang ẩn thì nằm ngay dưới mép.
    fn home(&self, i: Option<usize>) -> RECT {
        let (m, s) = (self.spot.mon, self.spot.scale * self.fit());
        let (c, _) = layout(self.slots.iter().map(|s| (s.size.x, s.gap())));
        let size = i.map_or(ICON, |i| self.slots[i].size.x.max(ICON * 0.8));
        let at = i.or_else(|| self.slots.iter().position(|s| s.kind == Kind::Line)).map_or(0.0, |i| c[i]);
        let x = (m.left + m.right) / 2 + (at * s) as i32;
        let half = (size * s / 2.0) as i32;
        let foot = if self.shown() { m.bottom - ((FLOAT + FOOT) * s) as i32 } else { m.bottom + 2 * half };
        RECT { left: x - half, top: foot - 2 * half, right: x + half, bottom: foot }
    }

    /// Ghi lại chỗ của các biểu tượng cho lúc thu nhỏ.
    fn homes(&self) {
        let v = if self.bloom.is_none() || self.full || self.away { Vec::new() } else {
            self.slots.iter().enumerate().flat_map(|(i, s)| { let r = self.home(Some(i)); s.wins.iter().map(move |h| (h.0 as isize, r)) }).collect()
        };
        HOMES.set(v);
    }

    /// Cửa sổ mới của ứng dụng: cho nó lớn dần từ biểu tượng.
    fn grow(&mut self, h: HWND) {
        // Đã có trên thanh thì chỉ là chuyển qua lại.
        if self.bloom.is_none() || self.full || self.away || self.slots.iter().any(|s| s.wins.contains(&h)) || !bloom::worthy(h) { return; }
        let id = self.known.entry(h.0 as isize).or_insert_with(|| unsafe { apps::identify(h) }).clone();
        let i = self.slots.iter().position(|s| s.kind == Kind::App && s.id.same(&id));
        let mut from = self.home(i);
        // Mở ở màn hình khác thì đi lên từ giữa mép dưới của màn hình đó.
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        unsafe { let _ = GetMonitorInfoW(MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST), &mut mi); }
        let m = mi.rcMonitor;
        if m != self.spot.mon {
            let w = from.right - from.left;
            from = RECT { left: (m.left + m.right - w) / 2, top: m.bottom - w, right: (m.left + m.right + w) / 2, bottom: m.bottom };
        }
        if let Some(b) = &mut self.bloom { b.open(h, from, self.view); }
    }

    fn window_event(&mut self, code: u32, h: HWND) {
        const CREATED: u32 = 1;
        const DESTROYED: u32 = 2;
        const ACTIVE: u32 = 4;
        const TONGUE: u32 = 8;
        const RUDE: u32 = 0x8004;
        const FLASH: u32 = 0x8006;
        self.stirred();
        if let Some(i) = &self.icons { i.keep(); }
        match code {
            TONGUE => self.refresh_at = Some(Instant::now() + Duration::from_millis(60)),
            ACTIVE | RUDE => {
                // Windows gửi 0 khi vừa bấm lên chính các cửa sổ của mình: giữ nguyên.
                if h.is_invalid() { return; }
                self.active = h;
                for s in &mut self.slots { if s.wins.contains(&h) { s.alert = false; } }
                self.refresh_at = Some(Instant::now() + Duration::from_millis(60));
                self.dirty = true;
            }
            FLASH => {
                let active = self.active;
                if let Some(s) = self.slots.iter_mut().find(|s| s.wins.contains(&h)) {
                    if h != active && !std::mem::replace(&mut s.alert, true) { s.jump(); self.wake(); }
                }
            }
            CREATED => { self.grow(h); self.refresh_at = Some(Instant::now()); }
            DESTROYED => self.refresh_at = Some(Instant::now() + Duration::from_millis(60)),
            _ => {}
        }
    }

    fn got(&mut self, g: Got) {
        match g {
            Got::Pins(p) => {
                for (i, p) in p.into_iter().enumerate() {
                    let mut s = Slot::new(Kind::App, &p.name, 0.0);
                    (s.path, s.id, s.pinned) = (p.path, p.id, true);
                    self.want(&s.path);
                    self.slots.insert(1 + i, s);
                }
                self.refresh();
            }
            Got::Installed(v) => if v != self.apps || v.is_empty() {
                self.apps = v.clone();
                if let Some(l) = &mut self.launcher { l.fill(v, &self.dir); }
            },
            Got::Opened(true) | Got::Folder(_) | Got::Jump(..) => {}
            Got::Opened(false) => {
                log::line("Không mở được một ứng dụng từ thanh");
                for s in &mut self.slots { s.busy = None; }
            }
            Got::Gone => {
                log::line("Tiến trình hỏi Shell dừng giữa chừng");
                for p in self.pics.values_mut().filter(|p| matches!(p, Pic::Wait)) { *p = Pic::None; }
            }
            Got::Icon(path, name, icon) => {
                for s in self.slots.iter_mut().filter(|s| s.path == path && !s.pinned) {
                    if let Some(n) = &name { s.name = n.clone(); }
                }
                if icon.is_none() {
                    // AUMID không có trong menu Start: lấy biểu tượng từ file chạy.
                    let retry: Vec<String> = self.slots.iter_mut().filter(|s| s.path == path && !s.pinned && !s.id.exe.is_empty() && s.path != s.id.exe)
                        .map(|s| { s.path = s.id.exe.clone(); s.path.clone() }).collect();
                    for p in retry { self.want(&p); }
                }
                self.pics.insert(path, icon.map_or(Pic::None, Pic::Raw));
                if let Some(l) = &mut self.launcher { l.dirty = true; }
                if let Some(p) = &mut self.panel { p.dirty = true; }
                self.wake();
            }
        }
    }

    fn want(&mut self, path: &str) {
        if self.pics.contains_key(path) { return; }
        self.pics.insert(path.into(), Pic::Wait);
        self.shell.ask(Ask::Icon(path.into(), (ZOOM * self.spot.scale).ceil() as i32));
    }

    /// Đọc lại các cửa sổ đang mở và gom theo ứng dụng.
    fn refresh(&mut self) {
        self.refresh_at = None;
        self.listen();
        self.lister.ask();
    }

    /// Gom các cửa sổ vừa liệt kê theo ứng dụng.
    fn arrange(&mut self, wins: Vec<(HWND, Id)>) {
        self.known = wins.iter().map(|(h, id)| (h.0 as isize, id.clone())).collect();
        for s in &mut self.slots { s.wins.clear(); }
        for (h, id) in wins {
            if let Some(s) = self.slots.iter_mut().find(|s| s.kind == Kind::App && s.id.same(&id)) {
                s.wins.push(h);
                // Ghim bằng mã thì chưa biết file chạy, tới khi thấy cửa sổ của nó.
                if s.id.exe.is_empty() { s.id.exe = id.exe; }
                continue;
            }
            let mut s = Slot::new(Kind::App, &apps::title(h), 0.0);
            s.path = id.aumid.as_ref().map_or(id.exe.clone(), |a| format!("shell:AppsFolder\\{a}"));
            s.id = id;
            s.wins.push(h);
            self.want(&s.path);
            let at = self.slots.iter().position(|s| s.kind == Kind::Line).unwrap_or(0);
            self.slots.insert(at, s);
        }
        for s in &mut self.slots {
            if s.wins.is_empty() { s.alert = false; } else { s.busy = None; }
        }
        if let Some(p) = self.peek.as_mut().filter(|p| !p.leaving()) {
            match self.slots.iter().find(|s| s.kind == Kind::App && s.path == p.path && !s.wins.is_empty()) { Some(s) => p.update(&s.wins), None => p.leave() }
        }
        self.place();
        self.wake();
    }

    fn click(&mut self, i: usize) {
        let s = &self.slots[i];
        match s.kind {
            Kind::Search => return self.search(false),
            Kind::Quick => return self.quick(i, Page::Home),
            Kind::Bell => return self.quick(i, Page::Bell),
            Kind::Lang => return self.quick(i, Page::Lang),
            Kind::Tray => return self.quick(i, Page::Tray),
            Kind::Line => return,
            Kind::App => {}
        }
        if launcher::boss() { let p = s.path.clone(); return self.admin(&p); }
        match s.wins.iter().position(|h| *h == self.active) {
            _ if s.wins.is_empty() => self.open(i),
            // Đang dùng cửa sổ duy nhất: thu nhỏ. Có nhiều cửa sổ: sang cái lâu chưa dùng nhất.
            Some(_) if s.wins.len() == 1 => unsafe {
                if IsIconic(s.wins[0]).as_bool() { focus(s.wins[0]); } else { minimize(s.wins[0]); }
            },
            Some(_) => focus(*s.wins.last().unwrap()),
            None => focus(s.wins[0]),
        }
    }

    fn open(&mut self, i: usize) {
        let s = &mut self.slots[i];
        s.jump();
        if s.wins.is_empty() { s.busy = Some(Instant::now() + Duration::from_secs(6)); }
        let path = s.path.clone();
        self.start(&path);
    }

    fn start(&mut self, path: &str) {
        launcher::count(&self.dir, path);
        self.shell.ask(Ask::Open(path.into()));
    }

    /// `power`: vào thẳng phần tắt máy.
    fn search(&mut self, power: bool) {
        (self.panel, self.peek) = (None, None);
        if self.launcher.take().is_some() { return self.closed(); }
        let m = self.spot.mon;
        let foot = m.bottom - ((BAR + FLOAT + 10.0) * self.spot.scale) as i32;
        match Launcher::open((m.left + m.right) / 2, foot, m, self.spot.scale, power) {
            Ok(mut l) => {
                if !self.apps.is_empty() { l.fill(self.apps.clone(), &self.dir); }
                self.launcher = Some(l); self.shell.ask(Ask::Installed);
            }
            Err(e) => log::line(&format!("Không mở được tìm kiếm: {e}")),
        }
    }

    fn radio(&mut self, r: std::result::Result<Status, String>) {
        match r {
            Ok(s) => {
                if let Some(p) = &mut self.panel { p.radio(s.clone()); }
                if self.status != s { self.status = s; self.dirty = true; if self.shown() { self.wake(); } }
            }
            Err(why) => if let Some(p) = &mut self.panel { (p.fault, p.dirty) = (Some(why), true); },
        }
    }

    /// Âm lượng và độ sáng hiện giờ.
    pub fn levels(&mut self, volume: Option<(f32, bool)>, bright: Option<u8>) {
        if self.volume != volume { self.volume = volume; if self.shown() { self.wake(); } }
        self.bright = bright;
        if let Some(p) = &mut self.panel { p.levels(volume, bright); }
    }

    /// Đọc lại mạng, vì Windows không báo khi sóng mạnh yếu dần.
    pub fn refresh_net(&self) { if self.shown() { self.radios.read(false); } }

    /// Mở hoặc đóng một bảng: điều khiển nhanh, hoặc thông báo và lịch.
    fn quick(&mut self, i: usize, page: Page) {
        self.shut_at = None;
        if self.panel.take().is_some_and(|p| p.page() == page) { return self.closed(); }
        self.launcher = None;
        if page == Page::Bell { self.read_to = notes::newest().max(self.read_to); } else if page == Page::Home { self.radios.read(true); }
        self.listen();
        let tongues = if page == Page::Lang { lang::list(self.tongue.0) } else { Vec::new() };
        let icons = match &self.icons { Some(i) if page == Page::Tray => { i.watch(self.touch, true); i.list() } _ => Vec::new() };
        self.show_panel(i, page, tongues, icons);
    }

    /// Mở bảng mọc lên từ nút thứ `i`.
    fn show_panel(&mut self, i: usize, page: Page, tongues: Vec<Tongue>, icons: Vec<crate::icons::Entry>) {
        self.peek = None;
        let (m, s) = (self.spot.mon, self.spot.scale);
        let (c, _) = layout(self.slots.iter().map(|s| (s.rest(), if s.rest() > 0.0 { GAP } else { 0.0 })));
        let x = (m.left + m.right) / 2 + (c[i] * s * self.fit()) as i32;
        let foot = m.bottom - ((BAR + FLOAT + 10.0) * s) as i32;
        match Panel::open(x, foot, m, s, page, Levels { status: self.status.clone(), volume: self.volume, bright: self.bright, tongues, icons }, (self.touch, WM_WORKER)) {
            Ok(p) => self.panel = Some(p),
            Err(e) => log::line(&format!("Không mở được bảng điều khiển nhanh: {e}")),
        }
        self.wake();
    }

    pub fn panel_event(&mut self, e: quick::Ev) -> Option<Action> {
        use quick::Act;
        let act = self.panel.as_mut()?.handle(e)?;
        let out = match act {
            Act::Set(w, on) => { self.radios.set(w, on); return None; }
            Act::Volume(v) => return Some(Action::Volume(v)),
            Act::Mute => return Some(Action::Mute),
            Act::Bright(b) => return Some(Action::Bright(b)),
            Act::Close => None,
            Act::Open(url) => { self.shell.ask(Ask::Open(url)); None }
            Act::Cast => { chord(VK_K); None }
            Act::Tray => Some(Action::Peek),
            // Bảng tự đóng khi ứng dụng hiện cửa sổ hay menu của nó lên.
            Act::Icon(key, how) => {
                if self.icons.as_ref().is_some_and(|i| i.press(key, how).is_err()) {
                    if let Some(p) = &mut self.panel { (p.fault, p.dirty) = (Some(tr!("Ứng dụng này chạy với quyền quản trị nên không bấm từ đây được", "This app runs as administrator, so it can't be clicked from here").into()), true); }
                }
                return None;
            }
            Act::Lang(t) => {
                if let Err(e) = lang::choose(&t, self.active) { log::line(&format!("Không đổi được ngôn ngữ gõ: {e}")); }
                self.refresh_at = Some(Instant::now() + Duration::from_millis(120));
                None
            }
        };
        self.panel = None;
        self.closed();
        self.wake();
        out
    }

    pub fn panel_frame(&mut self, gpu: &Gpu, tint: f32, motion: bool, liquid: bool) -> Result<()> {
        let Some(mut q) = self.panel.take() else { return Ok(()) };
        for p in q.wants() { self.want(&p); }
        let faces = q.faces();
        self.pics.retain(|k, _| !k.starts_with("tray:") || faces.iter().any(|f| f.0 == *k));
        for (k, i) in faces { self.pics.entry(k).or_insert_with(|| Pic::Raw((*i).clone())); }
        self.upload(gpu);
        let r = q.frame(gpu, &self.pics, tint, motion, liquid);
        self.panel = Some(q);
        r
    }

    pub fn launcher_event(&mut self, e: launcher::Ev) -> Option<Action> {
        let l = self.launcher.as_mut()?;
        // Menu của nó vừa mở lên trên: bảng vẫn ở lại.
        if e == launcher::Ev::Close && self.asked.as_ref().is_some_and(|t| t.far) { return None; }
        match l.handle(e) {
            Some(launcher::Action::Menu(p)) => {
                let at = unsafe { let mut c = POINT::default(); let _ = GetCursorPos(&mut c); c };
                let s = self.slots.iter().find(|s| s.kind == Kind::App && (s.path == p.path || s.id.same(&p.id)));
                let t = Target { pinned: s.is_some_and(|s| s.pinned), wins: s.map_or(Vec::new(), |s| s.wins.clone()), path: Some(p.path), name: p.name, id: p.id, at, far: true, ..Default::default() };
                self.due = None;
                return self.want_menu(t);
            }
            Some(launcher::Action::Admin(p)) => { self.launcher = None; self.closed(); self.admin(&p.path); }
            Some(launcher::Action::Open(p)) => {
                self.launcher = None;
                match self.slots.iter().position(|s| s.path == p) {
                    Some(i) => self.open(i),
                    None => self.start(&p),
                }
                self.closed();
            }
            Some(launcher::Action::Power(p)) => { self.launcher = None; self.closed(); crate::power::run(p, self.touch); }
            Some(launcher::Action::Close) => { self.launcher = None; self.closed(); }
            None => {}
        }
        None
    }

    /// Bỏ biểu tượng chỉ dùng trong ô tìm kiếm.
    fn closed(&mut self) {
        self.rest_at = Some(Instant::now() + Duration::from_secs(1));
        self.maybe_hide();
        let keep: Vec<&String> = self.slots.iter().map(|s| &s.path).chain(&self.front).collect();
        self.pics.retain(|p, _| keep.contains(&p));
    }

    fn maybe_hide(&mut self) {
        if self.auto && self.shown() && self.mouse.is_none() && self.launcher.is_none() && self.panel.is_none() && self.peek.is_none() && self.asked.is_none() && self.due.as_ref().is_none_or(|d| d.open.is_none()) { self.hide_at = Some(Instant::now() + HIDE_AFTER); }
    }

    /// Kéo biểu tượng để đổi thứ tự.
    fn drag(&mut self, x: f32) {
        let Some((i, from, moved)) = self.press else { return };
        if self.slots[i].kind != Kind::App || !self.slots[i].pinned || (!moved && (x - from).abs() < 7.0) { return; }
        let (c, _) = layout(self.slots.iter().map(|s| (s.size.x, s.gap())));
        let step = ICON + GAP;
        let other = if x > c[i] + step * 0.55 { i + 1 } else if x < c[i] - step * 0.55 { i - 1 } else { i };
        let mut i = i;
        if other != i && self.slots.get(other).is_some_and(|s| s.kind == Kind::App && s.pinned) {
            // Biểu tượng bị vượt qua trượt sang chỗ mới thay vì nhảy.
            let d = if other > i { step } else { -step };
            self.slots.swap(i, other);
            self.slots[i].shift.x += d;
            self.slots[i].shift.to(0.0, 0.30, 0.82);
            i = other;
        }
        let (c, _) = layout(self.slots.iter().map(|s| (s.size.x, s.gap())));
        self.slots[i].shift.to(x - c[i], 0.05, 1.0);
        self.slots[i].shift.snap();
        self.press = Some((i, from, true));
        self.named = i;
    }

    fn save(&self) {
        let t: String = self.slots.iter().filter(|s| s.kind == Kind::App && s.pinned).map(|s| format!("{}\n", s.path)).collect();
        if let Err(e) = std::fs::write(self.dir.join("dock.txt"), t) { log::line(&format!("Không lưu được thanh ứng dụng: {e}")); }
    }

    /// Hỏi trước xem ứng dụng `i` làm được gì, để lúc thả chuột là có menu ngay.
    fn ask_deeds(&mut self, path: &str, id: &Id) {
        self.due = Some(Due { path: path.into(), got: None, open: None, by: Instant::now() });
        self.probe.ask(Ask::Jump(path.into(), id.clone()));
    }

    fn menu(&mut self, i: Option<usize>) -> Option<Action> {
        let at = unsafe { let mut p = POINT::default(); let _ = GetCursorPos(&mut p); p };
        self.hide_at = None;
        let Some(s) = i.map(|i| &self.slots[i]).filter(|s| s.kind == Kind::App) else {
            self.due = None;
            return self.show_menu(Target { at, far: false, ..Default::default() }, i.is_some_and(|i| self.slots[i].kind == Kind::Search));
        };
        self.want_menu(Target { path: Some(s.path.clone()), name: s.name.clone(), id: s.id.clone(), wins: s.wins.clone(), pinned: s.pinned, at, ..Default::default() })
    }

    /// Mở menu ngay nếu đã biết ứng dụng làm được gì, chưa thì đợi một chút.
    fn want_menu(&mut self, mut t: Target) -> Option<Action> {
        let path = t.path.clone()?;
        if self.due.as_ref().is_none_or(|d| d.path != path) { self.ask_deeds(&path, &t.id); }
        let d = self.due.as_mut()?;
        match d.got.take() {
            Some(v) => { t.deeds = v; self.due = None; self.show_menu(t, false) }
            None => { (d.open, d.by) = (Some(t), Instant::now() + ANSWER); None }
        }
    }

    fn jumped(&mut self, path: String, v: Vec<Deed>) -> Option<Action> {
        let d = self.due.as_mut().filter(|d| d.path == path)?;
        let Some(mut t) = d.open.take() else { d.got = Some(v); return None };
        self.due = None;
        t.deeds = v;
        self.show_menu(t, false)
    }

    /// Shell trả lời chậm quá thì mở menu với những gì biết chắc.
    pub fn late(&mut self) -> Option<Action> {
        if !self.due.as_ref().is_some_and(|d| d.open.is_some() && Instant::now() >= d.by) { return None; }
        log::line("Windows trả lời chậm khi hỏi một ứng dụng làm được gì");
        self.probe.kill();
        let mut t = self.due.take()?.open?;
        t.deeds = jump::basic(t.path.as_deref().unwrap_or(""), &t.id.exe);
        self.show_menu(t, false)
    }

    fn show_menu(&mut self, t: Target, tools: bool) -> Option<Action> {
        // Trong lúc đợi, bảng ứng dụng có thể đã đóng.
        if t.far && self.launcher.is_none() { return None; }
        let m = self.spot.mon;
        let v = if t.path.is_some() { t.menu((m.bottom - m.top) as f32 / self.spot.scale - 24.0) } else { options::general(tools) };
        if !t.far { self.launcher = None; }
        (self.panel, self.peek, self.aim_at) = (None, None, None);
        let at = t.at;
        self.asked = Some(t);
        Some(Action::Menu(v, at))
    }

    /// Menu vừa đóng lại, với mục được chọn nếu có.
    pub fn chosen(&mut self, pick: Option<usize>) -> Option<Action> {
        let t = self.asked.take()?;
        self.until = Instant::now() + LINGER;
        self.rest_at = Some(Instant::now() + Duration::from_secs(1));
        let what = pick.and_then(|n| t.picked(n));
        if t.far {
            // Bỏ menu, hoặc chỉ ghim, thì quay lại bảng ứng dụng; bấm ra ngoài hay đã chọn việc thì bảng cũng đóng.
            let ours = unsafe { let mut p = 0; GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut p)); p == std::process::id() };
            let stay = ours && matches!(what, None | Some(Pick::Own(options::PIN)));
            match &self.launcher { Some(l) if stay => l.front(), _ => { self.launcher = None; self.closed(); } }
        }
        let path = t.path.clone().unwrap_or_default();
        // Trong lúc menu mở, các biểu tượng có thể đã đổi chỗ.
        let slot = self.slots.iter().position(|s| s.kind == Kind::App && (s.path == path || t.far && s.id.same(&t.id)));
        match what {
            Some(Pick::Own(n)) => match n {
                options::PEEK => return Some(Action::Peek),
                options::SETTINGS => { self.maybe_hide(); return Some(Action::Settings); }
                options::POWER => { self.search(true); return None; }
                // Ứng dụng có cách riêng để mở cửa sổ mới thì dùng cách đó: nhiều ứng dụng mở lại chỉ hiện cửa sổ cũ.
                options::OPEN => match (t.has(What::New).filter(|_| !t.wins.is_empty()), slot) {
                    (Some(d), _) => self.shell.ask(Ask::Do(path, t.id.exe.clone(), d.clone())),
                    (None, Some(i)) => self.open(i),
                    (None, None) => self.start(&path),
                },
                options::PIN => self.pin(slot, &t),
                options::ADMIN => self.admin(&path),
                options::PLACE | options::STORE => if let Some(d) = t.has(if n == options::PLACE { What::Place } else { What::Store }) { self.shell.ask(Ask::Do(path, t.id.exe.clone(), d.clone())); },
                options::ABOUT => self.shell.ask(Ask::About(path)),
                options::REMOVE => self.shell.ask(Ask::Open("ms-settings:appsfeatures".into())),
                options::CLOSE => for h in &t.wins { unsafe {
                    // Cửa sổ chạy bằng quyền quản trị không nghe lời đóng từ ngoài: đưa nó lên để người dùng tự đóng.
                    if PostMessageW(Some(*h), WM_CLOSE, WPARAM(0), LPARAM(0)).is_err() { focus(*h); }
                } },
                options::QUIT => if !t.kill() { log::line("Không buộc dừng được một ứng dụng"); },
                _ => {}
            },
            Some(Pick::Window(h)) => focus(h),
            Some(Pick::Deed(d)) => self.shell.ask(Ask::Do(path, t.id.exe.clone(), d.clone())),
            Some(Pick::Tool(p)) => match p.strip_prefix('*') { Some(p) => self.shell.ask(Ask::Admin(p.into())), None => self.shell.ask(Ask::Open(p.into())) },
            None => {}
        }
        self.maybe_hide();
        None
    }

    fn admin(&mut self, path: &str) {
        launcher::count(&self.dir, path);
        self.shell.ask(Ask::Admin(path.into()));
    }

    /// Ghim hoặc bỏ ghim. Ghim mới thì đứng cuối nhóm đã ghim, bỏ ghim thì về đầu nhóm đang mở.
    fn pin(&mut self, slot: Option<usize>, t: &Target) {
        let s = match slot {
            Some(i) => { let mut s = self.slots.remove(i); s.pinned ^= true; s }
            None => {
                let mut s = Slot::new(Kind::App, &t.name, 0.0);
                (s.path, s.id, s.pinned) = (t.path.clone().unwrap_or_default(), t.id.clone(), true);
                self.want(&s.path);
                s
            }
        };
        let at = 1 + self.slots.iter().filter(|s| s.kind == Kind::App && s.pinned).count();
        self.slots.insert(at, s);
        self.save();
        self.place();
        self.wake();
    }

    /// Trả về true khi nên dọn bộ nhớ đồ hoạ.
    pub fn tick(&mut self) -> bool {
        let now = Instant::now();
        if self.refresh_at.is_some_and(|t| now >= t) { self.refresh(); }
        if self.look_at.is_some_and(|t| now >= t) { self.look(); }
        let lit = notes::newest() > self.read_to;
        if lit != self.lit { self.lit = lit; self.wake(); }
        if let Some(p) = &mut self.panel { p.settle(); if p.page() == Page::Bell { self.read_to = notes::newest().max(self.read_to); } }
        if self.aim_at.is_some_and(|t| now >= t) { self.show_peek(); }
        if self.part_at.is_some_and(|t| now >= t) { self.unpeek(); }
        if self.hide_at.is_some_and(|t| now >= t) { self.conceal(); }
        if self.shut_at.is_some_and(|t| now >= t) {
            // Còn giữ phím Windows thì còn đang chọn.
            let held = unsafe { GetAsyncKeyState(VK_LWIN.0 as i32) < 0 || GetAsyncKeyState(VK_RWIN.0 as i32) < 0 };
            self.shut_at = held.then(|| now + Duration::from_millis(150));
            if !held && self.panel.as_ref().is_some_and(|p| p.page() == Page::Switch) { self.panel = None; self.closed(); self.wake(); }
        }
        if self.rest_at.is_some_and(|t| now >= t) {
            self.rest_at = None;
            if self.launcher.is_none() && self.panel.is_none() && self.peek.is_none() {
                if self.shell.idle() { self.shell.rest(); }
                if self.probe.idle() { self.probe.rest(); }
                return true;
            }
        }
        false
    }

    pub fn deadline(&self) -> Option<Instant> { self.refresh_at.into_iter().chain(self.look_at).chain(self.hide_at).chain(self.rest_at).chain(self.shut_at).chain(self.aim_at).chain(self.part_at).chain(self.due.as_ref().filter(|d| d.open.is_some()).map(|d| d.by)).chain(self.panel.as_ref().and_then(|p| p.deadline())).min() }

    pub fn waitable(&self) -> Option<HANDLE> { (self.animating || self.dirty).then_some(self.surface.waitable) }

    pub fn frame(&mut self, gpu: &Gpu, tint: f32, motion: bool) -> Result<()> {
        let now = Instant::now();
        let dt = (now - self.last).as_secs_f32().min(1.0 / 30.0);
        self.last = now;
        let drag = self.press.filter(|p| p.2).map(|p| p.0);
        // Độ phóng tính theo bố cục lúc nghỉ, nên không rung khi thanh nở ra.
        let (rest, _) = layout(self.slots.iter().map(|s| (s.rest(), if s.rest() > 0.0 { GAP } else { 0.0 })));
        let mouse = self.mouse.filter(|_| motion && drag.is_none());
        for (i, s) in self.slots.iter_mut().enumerate() {
            let want = if s.rest() == ICON { mouse.map_or(ICON, |m| zoom(m - rest[i])) } else { s.rest() };
            s.size.to(want, if s.size.x < 20.0 || want == 0.0 { 0.38 } else { 0.20 }, if s.size.x < 20.0 { 0.72 } else { 0.95 });
            if s.busy.is_some_and(|b| now < b) { if s.hop.x.abs() < 0.3 && s.hop.v.abs() < 14.0 { s.jump(); } } else { s.busy = None; }
        }
        self.width.to(layout(self.slots.iter().map(|s| (s.size.target, if s.size.target > 0.0 { GAP } else { 0.0 }))).1, 0.24, 0.9);
        let over = mouse.and_then(|m| self.at(m)).filter(|i| !self.carry || self.slots[*i].kind == Kind::App);
        // Bảng xem trước đã có tên cửa sổ rồi.
        let peek = self.peek.as_ref().is_some_and(|p| !p.leaving());
        self.label.to(if over.is_some() && !peek { 1.0 } else { 0.0 }, 0.20, 1.0);
        let mut still = self.glass.step(dt, motion);
        {
            let held = drag;
            let all = self.slots.iter_mut().enumerate().flat_map(|(i, s)| {
                let shift = if Some(i) == held { None } else { Some(&mut s.shift) };
                [Some(&mut s.size), shift, Some(&mut s.hop)].into_iter().flatten()
            });
            for s in all.chain([&mut self.hide, &mut self.width, &mut self.label]) {
                if motion { s.step(dt); } else { s.snap(); }
                let eps = if s.target.abs() <= 1.0 && s.x.abs() <= 1.0 { 0.004 } else { 0.06 };
                if s.settled(eps) { s.snap(); } else { still = false; }
            }
        }
        if self.slots.iter().any(|s| s.busy.is_some()) { still = false; }
        self.slots.retain(|s| s.rest() > 0.0 || s.size.x > 0.5);
        self.animating = !still;
        self.dirty = false;
        self.upload(gpu);
        if still { self.homes(); }

        let (s, k) = (self.spot.scale * self.fit(), self.surface.size);
        let half = [self.width.x / 2.0 * s, BAR / 2.0 * s];
        let down = self.hide.x * (BAR + FLOAT + 26.0) * s;
        let p = Params {
            canvas: [k.0 as f32, k.1 as f32],
            center: [k.0 as f32 / 2.0, k.1 as f32 - FLOAT * s - half[1] + down],
            half, radius: 20.0 * s, scale: s, frost_tint: tint, open: 0.35, bleed: 90.0 * s, liquid: self.glass.amount(), ..Default::default()
        };
        let snap = self.snap.take();
        gpu.draw(&self.surface, &p, self.glass.back(), snap.as_deref(), |g| self.paint(g, over))?;
        if still && self.hide.x == 1.0 { unsafe { let _ = ShowWindow(self.view, SW_HIDE); } }
        Ok(())
    }

    fn paint(&self, g: &Painter, over: Option<usize>) {
        g.from_left();
        let (c, _) = layout(self.slots.iter().map(|s| (s.size.x, s.gap())));
        let mid = self.width.x / 2.0;
        let held = self.press.filter(|p| p.2).map(|p| p.0);
        // Biểu tượng đang kéo vẽ sau cùng để nằm trên.
        let order = (0..self.slots.len()).filter(|i| Some(*i) != held).chain(held);
        for i in order {
            let s = &self.slots[i];
            let x = mid + c[i] + s.shift.x;
            if s.kind == Kind::Line {
                g.rrect(R { x: x - 0.5, y: 14.0, w: 1.0, h: BAR - 28.0 }, 0.5, WHITE, 0.22);
                continue;
            }
            let press = self.press.is_some_and(|p| p.0 == i && !p.2);
            let size = s.size.x * if press { 0.92 } else { 1.0 };
            let show = (s.size.x / ICON).min(1.0);
            let r = R { x: x - size / 2.0, y: BAR - FOOT - s.size.x + (s.size.x - size) / 2.0 - s.hop.x.max(0.0), w: size, h: size };
            if s.kind == Kind::Quick { self.paint_quick(g, R { x: x - s.size.x / 2.0, y: BAR - FOOT - ICON, w: s.size.x, h: ICON }, press || self.panel.as_ref().is_some_and(|p| p.page() == Page::Home), over == Some(i)); continue; }
            let glyph = match s.kind { Kind::Search => "\u{E721}", Kind::Bell => "\u{EA8F}", Kind::Tray => "\u{E70E}", Kind::Lang => self.tongue.1.as_str(), _ => "" };
            if !glyph.is_empty() {
                g.rrect(r, size * 0.26, WHITE, 0.13);
                g.zoomed(r, ICON, |r| g.text(glyph, match s.kind { Kind::Lang => Font::Chip, Kind::Tray => Font::Icon, _ => Font::IconBig }, r, WHITE, 0.95));
                if s.kind == Kind::Bell && self.lit { g.circle(r.x + r.w * 0.76, r.y + r.h * 0.25, 4.0, [1.0, 0.27, 0.23], 1.0); }
                continue;
            }
            match self.pics.get(&s.path) {
                Some(Pic::Ready(b)) => g.bitmap(b, r, show),
                _ => {
                    g.rrect(r, size * 0.26, WHITE, 0.13 * show);
                    let first: String = s.name.chars().take(1).collect::<String>().to_uppercase();
                    g.zoomed(r, ICON, |r| g.text(&first, Font::Mid, r, WHITE, 0.9 * show));
                }
            }
            if !s.wins.is_empty() {
                let on = s.wins.contains(&self.active);
                let w = if on { 14.0 } else { 4.0 };
                g.rrect(R { x: x - w / 2.0, y: BAR - 6.0, w, h: 3.0 }, 1.5, if s.alert { AMBER } else { WHITE }, if on || s.alert { 0.95 } else { 0.6 } * show);
            }
        }
        let i = over.unwrap_or(self.named);
        if let Some(s) = self.slots.get(i).filter(|_| self.label.x > 0.01) {
            let name = if !self.carry { s.name.clone() } else if s.zalo() { trf!("Gửi qua {}", "Send with {}", s.name) } else { trf!("Mở bằng {}", "Open with {}", s.name) };
            let w = g.measure(&name, Font::Mid).min(260.0) + 22.0;
            let r = R { x: mid + c[i] - w / 2.0, y: BAR - FOOT - s.tall() - 38.0 + 4.0 * (1.0 - self.label.x), w, h: 28.0 };
            g.rrect(r, 9.0, [0.07, 0.075, 0.09], 0.93 * self.label.x);
            g.outline(r.inset(0.5), 8.5, 1.0, WHITE, 0.14 * self.label.x);
            g.text(&name, Font::Mid, R { x: r.x + 6.0, w: r.w - 12.0, ..r }, WHITE, 0.95 * self.label.x);
        }
    }

    /// Mạng, Bluetooth, âm lượng; thứ đang tắt thì mờ đi.
    fn paint_quick(&self, g: &Painter, r: R, on: bool, over: bool) {
        g.rrect(r, ICON * 0.26, WHITE, if on { 0.26 } else if over { 0.19 } else { 0.13 });
        let sound = match self.volume { Some((_, true)) | None => ("\u{E74F}", false), Some((v, _)) => (match (v * 100.0) as u32 { 0 => "\u{E992}", 1..=33 => "\u{E993}", 34..=66 => "\u{E994}", _ => "\u{E995}" }, true) };
        let w = (r.w - 10.0) / 3.0;
        for (i, (icon, lit)) in [self.status.net_icon(), ("\u{E702}", self.status.bluetooth == Some(true)), sound].into_iter().enumerate() {
            g.text(icon, Font::IconSmall, R { x: r.x + 5.0 + i as f32 * w, w, ..r }, WHITE, if lit { 0.95 } else { 0.38 });
        }
    }

    /// Đưa các biểu tượng vừa đọc được lên card đồ hoạ.
    fn upload(&mut self, gpu: &Gpu) {
        for p in self.pics.values_mut() {
            if let Pic::Raw(i) = p { *p = gpu.bitmap(i.w, i.h, &i.px).map_or(Pic::None, Pic::Ready); }
        }
    }

    pub fn launcher_frame(&mut self, gpu: &Gpu, tint: f32, motion: bool, liquid: bool) -> Result<()> {
        let Some(mut l) = self.launcher.take() else { return Ok(()) };
        let now = l.visible();
        for p in &now { self.want(p); }
        if l.fresh() { self.front = now; }
        self.upload(gpu);
        let r = l.frame(gpu, &self.pics, tint, motion, liquid);
        self.launcher = Some(l);
        r
    }
}

impl Drop for Dock {
    fn drop(&mut self) {
        (self.launcher, self.panel, self.peek) = (None, None, None);
        unsafe {
            if self.reserve { SHAppBarMessage(ABM_REMOVE, &mut self.bar()); }
            shelf::stop(self.touch);
            let _ = DeregisterShellHookWindow(self.touch);
            let _ = DestroyWindow(self.touch);
            let _ = DestroyWindow(self.view);
        }
        EVENTS.with_borrow_mut(|q| q.clear());
        FLY.set(None);
        HOMES.set(Vec::new());
    }
}

fn minimize(h: HWND) {
    if !fly(h, Way::Away, true) { unsafe { let _ = ShowWindowAsync(h, SW_MINIMIZE); } }
}

pub fn focus(h: HWND) {
    unsafe {
        if IsIconic(h).as_bool() {
            if fly(h, Way::Back, true) { return; }
            let _ = ShowWindowAsync(h, SW_RESTORE);
        }
        let _ = SetForegroundWindow(h);
    }
}

/// Đưa cửa sổ lên trong lúc chuột còn đang cầm file của ứng dụng khác. Lúc này Windows thường không cho
/// đổi cửa sổ đang dùng, nên ít nhất cũng phải để nó nằm trên các cửa sổ khác.
fn bring(h: HWND) {
    unsafe {
        focus(h);
        if GetForegroundWindow() == h || GetWindowLongW(h, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0 != 0 { return; }
        for z in [HWND_TOPMOST, HWND_NOTOPMOST] { let _ = SetWindowPos(h, Some(z), 0, 0, 0, 0, SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_ASYNCWINDOWPOS); }
    }
}

/// Phím Windows + một phím, để mở phần chiếu hình của Windows.
fn chord(k: VIRTUAL_KEY) {
    let key = |vk, up| INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: vk, dwFlags: if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) }, ..Default::default() } } };
    unsafe { SendInput(&[key(VK_LWIN, false), key(k, false), key(k, true), key(VK_LWIN, true)], std::mem::size_of::<INPUT>() as i32); }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icons_are_centred_and_never_overlap() {
        let sizes = [ICON, 1.0, ZOOM, ICON];
        let (c, w) = layout(sizes.iter().map(|s| (*s, GAP)));
        assert!((c[0] - ICON / 2.0 - PAD + w / 2.0).abs() < 0.01 && (w / 2.0 - PAD - c[3] - ICON / 2.0).abs() < 0.01);
        for i in 1..4 { assert!((c[i] - c[i - 1] - sizes[i] / 2.0 - sizes[i - 1] / 2.0 - GAP).abs() < 0.01); }
    }

    #[test]
    fn zoom_peaks_under_the_mouse_and_fades_out() {
        assert_eq!(zoom(0.0), ZOOM);
        assert!(zoom(20.0) > zoom(49.0) && zoom(49.0) > ICON);
        assert_eq!(zoom(-90.0), ICON);
    }
}
