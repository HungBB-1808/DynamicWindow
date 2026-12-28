//! Bảng mở từ thanh ứng dụng: điều khiển nhanh, danh sách Wi-Fi, Bluetooth, thông báo và lịch.
//! Các trang nằm chung một tấm kính, đổi trang thì tấm kính tự co giãn.
//! Hỏi và đổi trạng thái sóng có thể mất cả giây nên làm ở một luồng riêng; luồng đó ngủ, chỉ
//! thức khi có lệnh hoặc khi Windows báo mạng hay Bluetooth vừa đổi.
use crate::words::english;
use crate::blue::{self, Blue};
use crate::apps::Icon;
use crate::dock::Pic;
use crate::glass::Glass;
use crate::gpu::{smooth, Font, Gpu, Painter, Params, Surface};
use crate::icons::{Entry, Press};
use crate::lang::Tongue;
use crate::log;
use crate::notes::{self, Notes};
use crate::spring::Spring;
use crate::ui::{wrap, R};
use crate::wifi::{self, Lock, Wifi};
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows::core::{w, Result};
use windows::Devices::Bluetooth::{BluetoothConnectionStatus, BluetoothDevice, BluetoothLEDevice};
use windows::Devices::Enumeration::DeviceInformation;
use windows::Devices::Radios::{Radio, RadioAccessStatus, RadioKind, RadioState};
use windows::Networking::Connectivity::{NetworkInformation, NetworkStatusChangedEventHandler};
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Wave { Wifi, Bluetooth }

#[derive(Clone, PartialEq, Debug, Default)]
pub enum Net { #[default] None, Wired, Wifi(String, u8) }

/// None là máy không có loại sóng đó.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Status { pub wifi: Option<bool>, pub bluetooth: Option<bool>, pub net: Net, pub devices: Vec<String> }

impl Status {
    /// Biểu tượng mạng, và có đang nối không.
    pub fn net_icon(&self) -> (&'static str, bool) {
        match &self.net {
            Net::Wired => ("\u{E839}", true),
            Net::Wifi(_, bars) => (match bars { 0 | 1 => "\u{E872}", 2 => "\u{E873}", 3 => "\u{E874}", _ => "\u{E701}" }, true),
            Net::None => ("\u{E701}", false),
        }
    }

    fn note(&self, w: Wave) -> String {
        let on = match w { Wave::Wifi => self.wifi, Wave::Bluetooth => self.bluetooth };
        match (on, w) {
            (None, Wave::Wifi) if self.net == Net::Wired => tr!("Mạng dây", "Wired").into(),
            (None, _) => tr!("Không có", "None").into(),
            (Some(false), _) => tr!("Đang tắt", "Off").into(),
            (_, Wave::Wifi) => match &self.net { Net::Wifi(n, _) => n.clone(), Net::Wired => tr!("Đang dùng mạng dây", "Using a wired network").into(), Net::None => tr!("Chưa kết nối", "Not connected").into() },
            (_, Wave::Bluetooth) => match self.devices.len() { 0 => tr!("Đang bật", "On").into(), 1 => self.devices[0].clone(), n => trf!("{n} thiết bị", "{n} devices") },
        }
    }
}

enum Ask {
    /// Đọc lại: 0 chỉ mạng, 1 thêm thiết bị đang nối, 2 tìm lại cả bộ thu phát còn thiếu.
    Read(u8),
    Set(Wave, bool),
}

/// Đầu dây tới luồng hỏi trạng thái.
pub struct Radios { ask: Sender<Ask>, got: Receiver<std::result::Result<Status, String>> }

impl Radios {
    pub fn start(hwnd: HWND, msg: u32) -> Self {
        let ((ask, asked), (tell, got)) = (channel(), channel());
        let (h, own) = (hwnd.0 as isize, ask.clone());
        std::thread::spawn(move || work(h, msg, own, asked, tell));
        let _ = ask.send(Ask::Read(2));
        Self { ask, got }
    }
    /// `all`: đọc cả tên thiết bị, dùng khi mở bảng.
    pub fn read(&self, all: bool) { let _ = self.ask.send(Ask::Read(if all { 2 } else { 0 })); }
    pub fn set(&self, w: Wave, on: bool) { let _ = self.ask.send(Ask::Set(w, on)); }
    pub fn next(&self) -> Option<std::result::Result<Status, String>> { self.got.try_recv().ok() }
}

fn kind(w: Wave) -> RadioKind { match w { Wave::Wifi => RadioKind::WiFi, Wave::Bluetooth => RadioKind::Bluetooth } }

fn network() -> Net {
    let Ok(p) = NetworkInformation::GetInternetConnectionProfile() else { return Net::None };
    if !p.IsWlanConnectionProfile().unwrap_or(false) { return Net::Wired; }
    Net::Wifi(p.ProfileName().map(|n| n.to_string()).unwrap_or_default(), p.GetSignalBars().and_then(|b| b.Value()).unwrap_or(4))
}

/// Tên các thiết bị Bluetooth đang nối.
fn devices() -> Vec<String> {
    let link = BluetoothConnectionStatus::Connected;
    let mut out: Vec<String> = Vec::new();
    for q in [BluetoothDevice::GetDeviceSelectorFromConnectionStatus(link), BluetoothLEDevice::GetDeviceSelectorFromConnectionStatus(link)].into_iter().flatten() {
        let Ok(all) = DeviceInformation::FindAllAsyncAqsFilter(&q).and_then(|o| o.join()) else { continue };
        for n in all.into_iter().filter_map(|d| d.Name().ok()).map(|n| n.to_string()) { if !n.is_empty() && !out.contains(&n) { out.push(n); } }
    }
    out
}

fn work(hwnd: isize, msg: u32, own: Sender<Ask>, asked: Receiver<Ask>, tell: Sender<std::result::Result<Status, String>>) {
    unsafe { let _ = CoInitializeEx(None, COINIT_MULTITHREADED); }
    let send = |s| { let ok = tell.send(s).is_ok(); unsafe { let _ = PostMessageW(Some(HWND(hwnd as _)), msg, WPARAM(0), LPARAM(0)); } ok };
    // Kịch bản thử không được đụng tới sóng thật của máy.
    if std::env::var_os("DW_QUICK").is_some() { return pretend(asked, send); }
    let poke = |deep: u8| { let own = own.clone(); move || { let _ = own.send(Ask::Read(deep)); } };
    let net = poke(0);
    let token = NetworkInformation::NetworkStatusChanged(&NetworkStatusChangedEventHandler::new(move |_| { net(); Ok(()) })).ok();
    let mut radios: Vec<(Radio, i64)> = Vec::new();
    let mut last = Status::default();
    let mut failed = false;
    while let Ok(mut a) = asked.recv() {
        // Windows thường báo vài lần liền cho một thay đổi: gộp lại.
        if let Ask::Read(mut deep) = a {
            std::thread::sleep(Duration::from_millis(60));
            a = loop {
                match asked.try_recv() { Ok(Ask::Read(x)) => deep = deep.max(x), Ok(set) => break set, Err(_) => break Ask::Read(deep) }
            };
        }
        if let Ask::Set(w, on) = a {
            let r = Radio::RequestAccessAsync().and_then(|o| o.join()).and_then(|ok| {
                if ok != RadioAccessStatus::Allowed { return Ok(ok); }
                let Some(r) = radios.iter().find(|r| r.0.Kind().is_ok_and(|k| k == kind(w))) else { return Ok(RadioAccessStatus::Unspecified) };
                r.0.SetStateAsync(if on { RadioState::On } else { RadioState::Off })?.join()
            });
            if !matches!(r, Ok(RadioAccessStatus::Allowed)) {
                log::line(&format!("Windows không cho đổi {w:?}: {r:?}"));
                if !send(Err(trf!("Windows không cho {} {}", "Windows won't {} {}", if on { tr!("bật", "turn on") } else { tr!("tắt", "turn off") }, if w == Wave::Wifi { "Wi-Fi" } else { "Bluetooth" }))) { break; }
            }
        }
        let deep = match a { Ask::Read(d) => d, Ask::Set(..) => 1 };
        if radios.is_empty() || deep == 2 && (last.wifi.is_none() || last.bluetooth.is_none()) {
            match Radio::GetRadiosAsync().and_then(|o| o.join()) {
                Ok(v) => {
                    for (r, t) in radios.drain(..) { let _ = r.RemoveStateChanged(t); }
                    radios = v.into_iter().map(|r| {
                        let f = poke(1);
                        let t = r.StateChanged(&windows::Foundation::TypedEventHandler::new(move |_, _| { f(); Ok(()) })).unwrap_or(0);
                        (r, t)
                    }).collect();
                }
                Err(e) => if !std::mem::replace(&mut failed, true) { log::line(&format!("Không đọc được trạng thái sóng: {e}")); },
            }
        }
        let on = |k: Wave| radios.iter().find(|r| r.0.Kind().is_ok_and(|x| x == kind(k))).map(|r| r.0.State().is_ok_and(|s| s == RadioState::On));
        let bluetooth = on(Wave::Bluetooth);
        let devices = match (bluetooth, deep) { (Some(true), 1..) => devices(), (Some(true), 0) => std::mem::take(&mut last.devices), _ => Vec::new() };
        last = Status { wifi: on(Wave::Wifi), bluetooth, net: network(), devices };
        if !send(Ok(last.clone())) { break; }
    }
    if let Some(t) = token { let _ = NetworkInformation::RemoveNetworkStatusChanged(t); }
    for (r, t) in radios { let _ = r.RemoveStateChanged(t); }
}

fn pretend(asked: Receiver<Ask>, send: impl Fn(std::result::Result<Status, String>) -> bool) {
    let full = Status { wifi: Some(true), bluetooth: Some(true), net: Net::Wifi("Nhà Mình 5G".into(), 3), devices: vec!["Tai nghe Lê".into()] };
    let mut s = full.clone();
    while let Ok(a) = asked.recv() {
        match a {
            Ask::Read(_) => {}
            Ask::Set(Wave::Wifi, on) => { s.wifi = Some(on); s.net = if on { full.net.clone() } else { Net::None }; }
            Ask::Set(Wave::Bluetooth, on) => { s.bluetooth = Some(on); s.devices = if on { full.devices.clone() } else { Vec::new() }; }
        }
        if !send(Ok(s.clone())) { return; }
    }
}

/// Sau khi tự chỉnh độ sáng, bao lâu thì tin lại số Windows báo.
const SETTLE: Duration = Duration::from_millis(800);
/// Chừa quanh bảng để đổ bóng.
const EDGE: f32 = 40.0;
const W: f32 = 372.0;
const PAD: f32 = 16.0;
const GAP: f32 = 10.0;
const TILE: f32 = 58.0;
const SMALL: f32 = 62.0;
const BAR: f32 = 38.0;
/// Bảng ứng dụng chạy ngầm: mỗi biểu tượng một ô vuông.
const CELL: f32 = 46.0;
/// Bề ngang của bảng đổi ngôn ngữ.
const SWITCH: f32 = 252.0;
const INNER: f32 = W - 2.0 * PAD;
/// Dòng tiêu đề của các trang con.
const HEAD: f32 = 58.0;
const ROW: f32 = 54.0;
const FOOT: f32 = 42.0;
/// Phần xổ ra dưới một dòng.
const MORE: f32 = 46.0;
/// Lịch: tiêu đề, tên thứ, và một tuần.
const MONTH: f32 = 36.0;
const DAYS: f32 = 22.0;
const WEEK: f32 = 30.0;
/// Cao nhất của danh sách và của cả bảng.
const LIST: f32 = 324.0;
const NOTES: f32 = 262.0;
const TALL: f32 = 620.0;
/// Bề ngang chữ của một thông báo.
const NOTE_W: f32 = INNER - 70.0;
const WHITE: [f32; 3] = [1.0; 3];
const DARK: [f32; 3] = [0.10, 0.11, 0.13];
const BLUE: [f32; 3] = [0.04, 0.52, 1.0];
const RED: [f32; 3] = [1.0, 0.50, 0.46];

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Page { Home, Wifi, Blue, Bell, Lang, Tray, Switch }

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Hit { Toggle(Wave), List(Wave), Cast, Shot, Tray, Settings, Mute, Volume, Bright,
    Back, More, Row(usize), Near(usize), Field, Eye, Go, Seek, Yes, No, Allow,
    /// Bỏ một thông báo, bỏ hết, và lật lịch.
    Gone(usize), Clear, Turn(i32),
    /// Một ứng dụng chạy ngầm.
    Icon(usize) }

#[derive(PartialEq)]
pub enum Ev { Move(i32, i32), Down(i32, i32), Up(i32, i32), Right(i32, i32), Wheel(i32), Char(char), Key(u16), Leave, Close }

#[derive(Clone, PartialEq, Debug)]
pub enum Act { Close, Set(Wave, bool), Volume(f32), Mute, Bright(u8), Open(String), Cast, Tray, Icon(u32, Press), Lang(Tongue) }

thread_local!(static EVENTS: RefCell<VecDeque<Ev>> = const { RefCell::new(VecDeque::new()) });

pub fn next_event() -> Option<Ev> { EVENTS.with_borrow_mut(|q| q.pop_front()) }

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let push = |e: Ev| EVENTS.with_borrow_mut(|q| match (q.back_mut(), &e) {
        (Some(last @ Ev::Move(..)), Ev::Move(..)) => *last = e,
        _ => q.push_back(e),
    });
    let (x, y) = (lp.0 as i16 as i32, (lp.0 >> 16) as i16 as i32);
    match msg {
        WM_KEYDOWN => push(Ev::Key(wp.0 as u16)),
        WM_CHAR => for c in char::decode_utf16([wp.0 as u16]).flatten() { push(Ev::Char(c)); },
        WM_MOUSEMOVE => {
            let mut t = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
            let _ = TrackMouseEvent(&mut t);
            push(Ev::Move(x, y));
        }
        windows::Win32::UI::Controls::WM_MOUSELEAVE => push(Ev::Leave),
        WM_LBUTTONDOWN => { SetCapture(hwnd); push(Ev::Down(x, y)); }
        WM_LBUTTONUP => { let _ = ReleaseCapture(); push(Ev::Up(x, y)); }
        WM_RBUTTONUP => push(Ev::Right(x, y)),
        WM_MOUSEWHEEL => push(Ev::Wheel((wp.0 >> 16) as i16 as i32)),
        WM_ACTIVATE if wp.0 & 0xffff == 0 => push(Ev::Close),
        WM_CLOSE => push(Ev::Close),
        _ => return DefWindowProcW(hwnd, msg, wp, lp),
    }
    LRESULT(0)
}

/// Chữ đang có trong bộ nhớ tạm, để dán mật khẩu.
fn pasted(hwnd: HWND) -> String {
    use windows::Win32::System::{DataExchange::*, Memory::*, Ole::CF_UNICODETEXT};
    unsafe {
        if OpenClipboard(Some(hwnd)).is_err() { return String::new(); }
        let s = GetClipboardData(CF_UNICODETEXT.0 as u32).ok().and_then(|h| {
            let m = HGLOBAL(h.0);
            let p = GlobalLock(m) as *const u16;
            if p.is_null() { return None; }
            let all = std::slice::from_raw_parts(p, GlobalSize(m) / 2);
            let s = String::from_utf16_lossy(all.split(|c| *c == 0).next().unwrap_or(&[]));
            let _ = GlobalUnlock(m);
            Some(s)
        });
        let _ = CloseClipboard();
        s.unwrap_or_default()
    }
}

/// Các nút của trang đầu. Không có độ sáng (máy bàn) thì bớt một hàng.
fn targets(volume: bool, bright: bool) -> Vec<(Hit, R)> {
    let half = (INNER - GAP) / 2.0;
    let quarter = (INNER - 3.0 * GAP) / 4.0;
    let mut v = Vec::with_capacity(11);
    for (i, w) in [Wave::Wifi, Wave::Bluetooth].into_iter().enumerate() {
        let x = PAD + i as f32 * (half + GAP);
        v.push((Hit::Toggle(w), R { x, y: PAD, w: half - 30.0, h: TILE }));
        v.push((Hit::List(w), R { x: x + half - 30.0, y: PAD, w: 30.0, h: TILE }));
    }
    let mut y = PAD + TILE + GAP;
    for (i, h) in [Hit::Cast, Hit::Shot, Hit::Tray, Hit::Settings].into_iter().enumerate() { v.push((h, R { x: PAD + i as f32 * (quarter + GAP), y, w: quarter, h: SMALL })); }
    y += SMALL + GAP;
    if volume {
        v.push((Hit::Mute, R { x: PAD, y, w: 38.0, h: BAR }));
        v.push((Hit::Volume, R { x: PAD, y, w: INNER, h: BAR }));
        y += BAR + GAP;
    }
    if bright { v.push((Hit::Bright, R { x: PAD, y, w: INNER, h: BAR })); }
    v
}

fn height(volume: bool, bright: bool) -> f32 { targets(volume, bright).last().map_or(0.0, |t| t.1.y + t.1.h) + PAD }

/// Một dòng trong danh sách của trang con.
#[derive(Clone, PartialEq, Debug)]
enum Line { Spot(usize), Gear(usize), Near(usize), Note(usize), Tongue(usize), Icons(usize), Title(&'static str), Say(String), Fault(String), Allow, Pin }

/// Phần đang xổ ra dưới mạng được chọn.
#[derive(Clone, Copy, PartialEq, Debug)]
enum More { Leave, Key, Windows }

pub struct Panel {
    hwnd: HWND,
    /// Nơi các luồng đọc danh sách báo tin.
    boss: (HWND, u32),
    surface: Option<Surface>,
    scale: f32,
    /// Bảng cao nhất được bao nhiêu trên màn hình này.
    room: f32,
    size: (u32, u32),
    glass: Glass,
    page: Page,
    root: Page,
    pub status: Status,
    wifi: Option<Wifi>,
    spots: wifi::View,
    blue: Option<Blue>,
    gears: blue::View,
    notes: Option<Notes>,
    bell: notes::View,
    tongues: Vec<Tongue>,
    icons: Vec<Entry>,
    /// Lần bấm trước vào một biểu tượng, để nhận ra bấm đúp.
    tapped: Option<(u32, Instant)>,
    /// Các dòng chữ của từng thông báo, đã ngắt cho vừa bề ngang.
    words: HashMap<u32, Vec<String>>,
    /// Mạng đang xổ ra, và mật khẩu đang gõ.
    pick: Option<String>,
    key: String,
    plain: bool,
    turn: i32,
    volume: Option<(f32, bool)>,
    bright: Option<u8>,
    /// Vừa tự đổi độ sáng: số của mình mới hơn số Windows báo về.
    bright_at: Option<Instant>,
    /// Số Windows báo trong lúc đó, áp dụng khi đã yên.
    bright_late: Option<u8>,
    /// Lý do vừa không bật tắt được.
    pub fault: Option<String>,
    hot: Option<Hit>,
    press: Option<Hit>,
    open: Spring,
    h: Spring,
    fade: Spring,
    scroll: Spring,
    /// Bề ngang của tấm kính; khung chứa nó thì rộng cố định.
    w: Spring,
    /// Lưu khung kế tiếp ra file (chỉ dùng khi thử nghiệm).
    pub snap: Option<std::path::PathBuf>,
    pub dirty: bool,
    animating: bool,
    last: Instant,
}

pub struct Levels { pub status: Status, pub volume: Option<(f32, bool)>, pub bright: Option<u8>, pub tongues: Vec<Tongue>, pub icons: Vec<Entry> }

impl Panel {
    /// `x` là chỗ bảng mọc lên, `foot` là mép dưới của bảng.
    pub fn open(x: i32, foot: i32, mon: RECT, scale: f32, page: Page, now: Levels, boss: (HWND, u32)) -> Result<Self> {
        let room = TALL.min((foot - mon.top) as f32 / scale - EDGE - 4.0);
        unsafe {
            let inst: HINSTANCE = GetModuleHandleW(None)?.into();
            RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(wndproc), hInstance: inst, hCursor: LoadCursorW(None, IDC_ARROW)?, lpszClassName: w!("DynamicWindowsQuick"), ..Default::default() });
            let (cw, ch) = (((W + 2.0 * EDGE) * scale) as i32, ((room + 2.0 * EDGE) * scale) as i32);
            let left = (x - cw / 2).clamp(mon.left, (mon.right - cw).max(mon.left));
            let top = foot - ch + (EDGE * scale) as i32;
            // Bảng đổi ngôn ngữ chỉ để nhìn: chuột đi xuyên qua, và người dùng vẫn gõ tiếp ở chỗ cũ.
            let quiet = page == Page::Switch;
            let ex = if quiet { WS_EX_NOACTIVATE | WS_EX_LAYERED | WS_EX_TRANSPARENT } else { WINDOW_EX_STYLE(0) };
            let hwnd = CreateWindowExW(ex | WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOPMOST | WS_EX_TOOLWINDOW, w!("DynamicWindowsQuick"), &windows::core::HSTRING::from(tr!("Điều khiển nhanh", "Quick controls")), WS_POPUP,
                left, top, cw, ch, None, None, Some(inst), None)?;
            let _ = ShowWindow(hwnd, if quiet { SW_SHOWNOACTIVATE } else { SW_SHOW });
            if !quiet { let _ = SetForegroundWindow(hwnd); let _ = SetFocus(Some(hwnd)); }
            EVENTS.with_borrow_mut(|q| q.clear());
            let area = RECT { left: left - mon.left, top: top - mon.top, right: left - mon.left + cw, bottom: top - mon.top + ch };
            let mut p = Self { hwnd, boss, surface: None, scale, room, size: (cw as u32, ch as u32), glass: Glass::new(hwnd, area), page, root: page, status: now.status,
                wifi: None, spots: Default::default(), blue: None, gears: Default::default(), notes: None, bell: Default::default(), tongues: now.tongues, icons: now.icons, tapped: None, words: HashMap::new(),
                pick: None, key: String::new(), plain: false, turn: 0, volume: now.volume, bright: now.bright, bright_at: None, bright_late: None, fault: None, hot: None, press: None,
                open: Spring::at(0.0), h: Spring::at(0.0), fade: Spring::at(1.0), scroll: Spring::at(0.0), w: Spring::at(W), snap: None, dirty: true, animating: true, last: Instant::now() };
            p.open.to(1.0, 0.34, 0.80);
            p.go(page);
            p.fade.snap();
            p.h = Spring::at(p.tall());
            p.w = Spring::at(p.wide());
            Ok(p)
        }
    }

    pub fn page(&self) -> Page { self.root }

    /// Sang trang khác. Luồng đọc danh sách của trang cũ dừng theo.
    fn go(&mut self, page: Page) {
        self.page = page;
        (self.wifi, self.blue, self.notes) = (None, None, None);
        (self.pick, self.plain, self.fault, self.hot, self.press) = (None, false, None, None, None);
        self.key.clear();
        self.scroll = Spring::at(0.0);
        self.fade = Spring::at(0.0);
        self.fade.to(1.0, 0.26, 1.0);
        let (h, m) = self.boss;
        match page {
            Page::Home | Page::Lang | Page::Tray | Page::Switch => {}
            Page::Wifi => { self.spots = wifi::View { looking: true, ..Default::default() }; if self.status.wifi != Some(false) { self.wifi = Some(Wifi::start(h, m)); } }
            Page::Blue => { self.gears = blue::View { looking: true, ..Default::default() }; if self.status.bluetooth != Some(false) { self.blue = Some(Blue::start(h, m)); } }
            Page::Bell => { self.bell = notes::View { looking: true, ..Default::default() }; self.notes = Some(Notes::start(h, m)); }
        }
        self.wake();
    }

    fn wake(&mut self) {
        if !self.animating { (self.animating, self.last) = (true, Instant::now()); }
        self.dirty = true;
    }

    /// Trạng thái sóng mới từ Windows.
    pub fn radio(&mut self, s: Status) {
        if self.status == s { return; }
        let old = std::mem::replace(&mut self.status, s);
        self.switched(old.wifi, old.bluetooth);
        if old.devices != self.status.devices { if let Some(b) = &self.blue { b.read(); } }
        self.wake();
    }

    /// Danh sách ứng dụng chạy ngầm vừa đổi, ví dụ UniKey chuyển từ E sang V.
    pub fn icons(&mut self, v: Vec<Entry>) { if self.icons != v { self.icons = v; self.wake(); } }

    pub fn tongues(&mut self, v: Vec<Tongue>) { self.tongues = v; self.wake(); }

    /// Khoá của từng hình cần có trên card đồ hoạ, kèm hình.
    pub fn faces(&self) -> Vec<(String, Arc<Icon>)> { if self.page == Page::Tray { self.icons.iter().filter_map(|e| Some((face(e), e.icon.clone()?))).collect() } else { Vec::new() } }

    /// Bật hoặc tắt sóng thì danh sách phải theo.
    fn switched(&mut self, wifi: Option<bool>, bluetooth: Option<bool>) {
        let was = match self.page { Page::Wifi => (wifi, self.status.wifi), Page::Blue => (bluetooth, self.status.bluetooth), _ => return };
        if was.0 != was.1 { let f = self.fault.take(); self.go(self.page); self.fault = f; }
    }

    /// Lấy tin từ các luồng đọc danh sách. Trả về thứ cần mở.
    pub fn listen(&mut self) -> Option<String> {
        let mut out = None;
        if let Some(v) = self.wifi.as_ref().and_then(|w| w.next()) {
            // Nối xong thì gập ô mật khẩu lại.
            if let Some(p) = &self.pick { if v.spots.iter().any(|s| s.on && s.name == *p) && !self.spots.spots.iter().any(|s| s.on && s.name == *p) || !v.spots.iter().any(|s| s.name == *p) { self.pick = None; self.key.clear(); } }
            if self.spots != v { self.spots = v; self.wake(); }
        }
        if let Some(v) = self.blue.as_ref().and_then(|b| b.next()) { if self.gears != v {
            // Câu hỏi về mã nằm trên cùng.
            if v.pin.is_some() && self.gears.pin.is_none() { self.scroll.to(0.0, 0.24, 1.0); }
            self.gears = v;
            self.wake();
        } }
        while let Some(g) = self.notes.as_ref().and_then(|n| n.next()) {
            match g {
                notes::Got::View(v) => { self.words.retain(|id, _| v.notes.iter().any(|n| n.id == *id)); self.bell = v; self.wake(); }
                notes::Got::Open(p) => out = Some(p),
            }
        }
        out
    }

    /// Mức mới từ bên ngoài, ví dụ người dùng bấm phím âm lượng.
    pub fn levels(&mut self, volume: Option<(f32, bool)>, bright: Option<u8>) {
        if self.press != Some(Hit::Volume) && self.volume.is_some() && volume.is_some() && self.volume != volume { (self.volume, self.dirty) = (volume, true); }
        if self.bright.is_some() && bright.is_some() { self.bright_late = bright; }
        self.settle();
    }

    /// Hết lúc đang tự chỉnh thì theo số Windows báo.
    pub fn settle(&mut self) {
        if self.press == Some(Hit::Bright) || self.bright_at.is_some_and(|t| t.elapsed() < SETTLE) { return; }
        self.bright_at = None;
        if let Some(b) = self.bright_late.take() { if self.bright != Some(b) { (self.bright, self.dirty) = (Some(b), true); } }
    }

    pub fn deadline(&self) -> Option<Instant> { self.bright_at.filter(|_| self.bright_late.is_some() && self.press != Some(Hit::Bright)).map(|t| t + SETTLE) }

    fn more(&self, i: usize) -> Option<More> {
        let s = self.spots.spots.get(i).filter(|s| self.pick.as_ref() == Some(&s.name))?;
        Some(if s.on { More::Leave } else if s.lock == Lock::Other && !s.saved { More::Windows } else { More::Key })
    }

    /// Các dòng của danh sách, kèm chỗ và chiều cao, tính từ đầu danh sách.
    fn lines(&self) -> Vec<(Line, f32, f32)> {
        let mut v = Vec::new();
        let mut y = 0.0;
        let mut add = |l: Line, h: f32| { v.push((l, y, h)); y += h; };
        match self.page {
            Page::Home => {}
            Page::Wifi => {
                if let Some(f) = self.fault.as_ref().or(self.spots.fault.as_ref()) { add(Line::Fault(f.clone()), 34.0); }
                if self.status.wifi == Some(false) { add(Line::Say(tr!("Wi-Fi đang tắt", "Wi-Fi is off").into()), 60.0); }
                else if self.spots.denied { add(Line::Say(tr!("Windows cần quyền Vị trí thì mới cho xem các mạng quanh đây", "Windows needs Location access to show nearby networks").into()), 60.0); add(Line::Allow, 46.0); }
                else if self.spots.spots.is_empty() && self.spots.fault.is_none() { add(Line::Say(if self.spots.looking { tr!("Đang tìm các mạng…", "Looking for networks…") } else { tr!("Không thấy mạng nào quanh đây", "No networks nearby") }.into()), 60.0); }
                else { for i in 0..self.spots.spots.len() { add(Line::Spot(i), ROW + if self.more(i).is_some() { MORE } else { 0.0 }); } }
            }
            Page::Blue => {
                if let Some(f) = self.fault.as_ref().or(self.gears.fault.as_ref()) { add(Line::Fault(f.clone()), 34.0); }
                if self.gears.pin.is_some() { add(Line::Pin, 96.0); }
                if self.status.bluetooth == Some(false) { add(Line::Say(tr!("Bluetooth đang tắt", "Bluetooth is off").into()), 60.0); return v; }
                if self.gears.mine.is_empty() && !self.gears.seeking { add(Line::Say(if self.gears.looking { tr!("Đang đọc các thiết bị…", "Reading devices…") } else { tr!("Chưa ghép thiết bị nào", "No paired devices") }.into()), 60.0); }
                for i in 0..self.gears.mine.len() { add(Line::Gear(i), ROW); }
                if self.gears.seeking { add(Line::Title(if self.gears.near.is_empty() { tr!("Đang tìm. Hãy bật chế độ ghép đôi trên thiết bị", "Searching. Turn on pairing mode on the device") } else { tr!("Ở gần đây", "Nearby") }), 32.0); }
                for i in 0..self.gears.near.len() { add(Line::Near(i), ROW); }
            }
            Page::Lang | Page::Switch => for i in 0..self.tongues.len() { add(Line::Tongue(i), ROW); },
            Page::Tray => {
                if self.icons.is_empty() { add(Line::Say(tr!("Không có ứng dụng nào chạy ngầm", "No apps running in the background").into()), CELL); }
                for i in 0..self.icons.len().div_ceil(across(self.icons.len())) { add(Line::Icons(i), CELL); }
            }
            Page::Bell => {
                if self.bell.denied { add(Line::Say(tr!("Windows chưa cho đọc thông báo", "Windows hasn't allowed reading notifications").into()), 48.0); add(Line::Allow, 46.0); }
                else if self.bell.notes.is_empty() { add(Line::Say(if self.bell.looking { tr!("Đang đọc thông báo…", "Reading notifications…") } else { tr!("Không có thông báo nào", "No notifications") }.into()), 60.0); }
                for (i, n) in self.bell.notes.iter().enumerate() {
                    let lines = self.words.get(&n.id).map_or(1, |w| w.len());
                    add(Line::Note(i), 52.0 + 17.0 * lines as f32);
                }
            }
        }
        v
    }

    fn foot(&self) -> f32 {
        match self.page {
            Page::Blue if self.status.bluetooth != Some(false) => FOOT + GAP,
            Page::Bell => MONTH + DAYS + WEEK * weeks(self.shown()) as f32 + 2.0 * GAP,
            _ => 0.0,
        }
    }

    /// Bảng gọn: không tên, không nút, chỉ có danh sách.
    fn bare(&self) -> bool { matches!(self.page, Page::Tray | Page::Switch) }

    fn pad(&self) -> f32 { if self.bare() { 9.0 } else { PAD } }

    /// Bề ngang tấm kính của trang này.
    fn wide(&self) -> f32 {
        match self.page {
            Page::Switch => SWITCH,
            Page::Tray if self.icons.is_empty() => 270.0,
            Page::Tray => across(self.icons.len()) as f32 * CELL + 2.0 * self.pad(),
            _ => W,
        }
    }

    /// Chỗ dành cho danh sách.
    fn list(&self) -> R {
        let all: f32 = self.lines().iter().map(|l| l.2).sum();
        let p = self.pad();
        let head = if self.bare() { p } else { HEAD };
        let most = if self.page == Page::Bell { NOTES } else { LIST }.min(self.room - head - self.foot() - p);
        R { x: p, y: head, w: self.wide() - 2.0 * p, h: all.min(most.max(ROW)) }
    }

    /// Tháng đang xem trên lịch.
    fn shown(&self) -> (i32, u32) { let (y, m, _) = notes::today(); notes::shift(y, m, self.turn) }

    fn tall(&self) -> f32 {
        if self.page == Page::Home { return height(self.volume.is_some(), self.bright.is_some()); }
        let l = self.list();
        l.y + l.h + self.foot() + self.pad()
    }

    fn reach(&self) -> f32 { (self.lines().iter().map(|l| l.2).sum::<f32>() - self.list().h).max(0.0) }

    /// Mọi chỗ bấm được. Cái đứng trước được ưu tiên.
    fn targets(&self) -> Vec<(Hit, R)> {
        if self.page == Page::Home { return targets(self.volume.is_some(), self.bright.is_some()); }
        let mut v = Vec::new();
        if self.root != self.page { v.push((Hit::Back, R { x: PAD - 6.0, y: 12.0, w: 36.0, h: 36.0 })); }
        let right = PAD + INNER;
        match self.page {
            Page::Wifi | Page::Blue => {
                let w = if self.page == Page::Wifi { Wave::Wifi } else { Wave::Bluetooth };
                v.push((Hit::Toggle(w), R { x: right - 46.0, y: 16.0, w: 46.0, h: 28.0 }));
                v.push((Hit::More, R { x: right - 88.0, y: 14.0, w: 32.0, h: 32.0 }));
            }
            Page::Lang => v.push((Hit::More, R { x: right - 32.0, y: 14.0, w: 32.0, h: 32.0 })),
            Page::Bell => if !self.bell.notes.is_empty() { v.push((Hit::Clear, R { x: right - 72.0, y: 15.0, w: 72.0, h: 30.0 })); },
            Page::Home | Page::Tray | Page::Switch => {}
        }
        let l = self.list();
        let mut add = |h: Hit, r: R| {
            // Phần đã cuộn khuất thì không bấm được.
            let (t, b) = (r.y.max(l.y), (r.y + r.h).min(l.y + l.h));
            if b > t { v.push((h, R { y: t, h: b - t, ..r })); }
        };
        for (line, y, h) in self.lines() {
            let r = R { x: l.x, y: l.y + y - self.scroll.target, w: l.w, h };
            match line {
                Line::Spot(i) => {
                    let b = R { y: r.y + ROW, h: 34.0, ..r };
                    match self.more(i) {
                        Some(More::Key) => { add(Hit::Eye, R { x: b.x + b.w - 116.0, w: 32.0, ..b }); add(Hit::Go, R { x: b.x + b.w - 74.0, w: 74.0, ..b }); add(Hit::Field, R { w: b.w - 82.0, ..b }); }
                        Some(_) => add(Hit::Go, b),
                        None => {}
                    }
                    add(Hit::Row(i), R { h: ROW, ..r });
                }
                Line::Gear(i) => add(Hit::Row(i), r),
                Line::Near(i) => add(Hit::Near(i), r),
                Line::Tongue(i) => add(Hit::Row(i), r),
                Line::Icons(k) => { let n = across(self.icons.len()); for i in (k * n..self.icons.len()).take(n) { add(Hit::Icon(i), R { x: r.x + (i % n) as f32 * CELL, w: CELL, ..r }); } }
                Line::Note(i) => { add(Hit::Gone(i), R { x: r.x + r.w - 32.0, y: r.y + 6.0, w: 28.0, h: 28.0 }); add(Hit::Row(i), r); }
                Line::Allow => add(Hit::Allow, R { x: r.x + 60.0, w: r.w - 120.0, h: 36.0, ..r }),
                Line::Pin => { let b = R { x: r.x + 10.0, y: r.y + 52.0, w: (r.w - 30.0) / 2.0, h: 34.0 }; add(Hit::No, b); add(Hit::Yes, R { x: b.x + b.w + 10.0, ..b }); }
                Line::Title(_) | Line::Say(_) | Line::Fault(_) => {}
            }
        }
        let y = l.y + l.h + GAP;
        match self.page {
            Page::Blue if self.status.bluetooth != Some(false) => v.push((Hit::Seek, R { x: PAD, y, w: INNER, h: FOOT - 4.0 })),
            Page::Bell => for (i, by) in [-1, 1].into_iter().enumerate() { v.push((Hit::Turn(by), R { x: right - 68.0 + i as f32 * 36.0, y: y + 4.0, w: 32.0, h: 30.0 })); },
            _ => {}
        }
        v
    }

    fn local(&self, x: i32, y: i32) -> (f32, f32) { (x as f32 / self.scale - EDGE - (W - self.w.x) / 2.0, y as f32 / self.scale - EDGE - (self.room - self.h.x)) }

    fn at(&self, x: f32, y: f32) -> Option<Hit> { self.targets().into_iter().find(|t| t.1.has(x, y)).map(|t| t.0) }

    fn slide(&mut self, h: Hit, x: f32) -> Option<Act> {
        self.level(h, (x - PAD) / INNER)
    }

    fn level(&mut self, h: Hit, v: f32) -> Option<Act> {
        self.dirty = true;
        let v = v.clamp(0.0, 1.0);
        if h == Hit::Volume { self.volume = Some((v, false)); return Some(Act::Volume(v)); }
        let pct = (v * 100.0).round().max(1.0) as u8;
        self.bright_at = Some(Instant::now());
        (self.bright.replace(pct) != Some(pct)).then_some(Act::Bright(pct))
    }

    fn typing(&self) -> bool { self.page == Page::Wifi && (0..self.spots.spots.len()).any(|i| self.more(i) == Some(More::Key)) }

    pub fn handle(&mut self, e: Ev) -> Option<Act> {
        match e {
            Ev::Close => return Some(Act::Close),
            Ev::Leave => if self.press.is_none() && self.hot.take().is_some() { self.dirty = true; },
            Ev::Move(x, y) => {
                let (x, y) = self.local(x, y);
                if let Some(h @ (Hit::Volume | Hit::Bright)) = self.press { return self.slide(h, x); }
                let hot = self.at(x, y);
                if hot != self.hot { (self.hot, self.dirty) = (hot, true); }
            }
            Ev::Down(x, y) => {
                let (x, y) = self.local(x, y);
                if !(0.0..self.w.x).contains(&x) || !(0.0..self.h.x).contains(&y) { return Some(Act::Close); }
                self.press = self.at(x, y);
                (self.fault, self.dirty) = (None, true);
                if let Some(h @ (Hit::Volume | Hit::Bright)) = self.press { return self.slide(h, x); }
            }
            Ev::Up(x, y) => {
                let (x, y) = self.local(x, y);
                let h = self.press.take()?;
                self.dirty = true;
                // Các lần đặt sát nhau có thể bị trình điều khiển bỏ qua: gửi lại mức cuối.
                if h == Hit::Bright { self.bright_at = Some(Instant::now()); return self.bright.map(Act::Bright); }
                if self.at(x, y) == Some(h) { let a = self.click(h); self.wake(); return a; }
            }
            Ev::Right(x, y) => {
                let (x, y) = self.local(x, y);
                if let Some(Hit::Icon(i)) = self.at(x, y) { return self.icons.get(i).map(|e| Act::Icon(e.key, Press::Right)); }
            }
            Ev::Wheel(d) if self.page != Page::Home => {
                let to = (self.scroll.target - d as f32 / 120.0 * 64.0).clamp(0.0, self.reach());
                self.scroll.to(to, 0.24, 1.0);
                self.hot = None;
                self.wake();
            }
            Ev::Wheel(d) => {
                let step = d as f32 / 120.0 * 0.04;
                let bright = self.hot == Some(Hit::Bright);
                let (h, now) = if bright { (Hit::Bright, self.bright? as f32 / 100.0) } else { (Hit::Volume, self.volume?.0) };
                return self.level(h, now + step);
            }
            Ev::Key(k) if k == VK_ESCAPE.0 => {
                if self.pick.take().is_some() { self.key.clear(); self.wake(); }
                else if self.page != self.root { self.go(self.root); }
                else { return Some(Act::Close); }
            }
            Ev::Key(k) if k == VK_RETURN.0 && self.typing() => { let a = self.click(Hit::Go); self.wake(); return a; }
            Ev::Key(_) => {}
            Ev::Char(c) => if self.typing() {
                match c {
                    '\u{8}' => { self.key.pop(); }
                    '\u{16}' => { let t = pasted(self.hwnd); self.key.extend(t.trim().chars().filter(|c| !c.is_control()).take(64)); }
                    c if !c.is_control() && self.key.len() < 64 => self.key.push(c),
                    _ => {}
                }
                self.dirty = true;
            },
        }
        None
    }

    fn click(&mut self, h: Hit) -> Option<Act> {
        Some(match h {
            Hit::Toggle(w) => {
                let old = (self.status.wifi, self.status.bluetooth);
                let on = match w { Wave::Wifi => &mut self.status.wifi, Wave::Bluetooth => &mut self.status.bluetooth };
                let new = !(*on)?;
                // Đổi ngay trên hình; Windows trả lời khác thì sửa lại sau.
                *on = Some(new);
                self.switched(old.0, old.1);
                Act::Set(w, new)
            }
            Hit::List(w) => { self.go(if w == Wave::Wifi { Page::Wifi } else { Page::Blue }); return None; }
            Hit::Back => { self.go(self.root); return None; }
            Hit::More => Act::Open(match self.page { Page::Wifi => "ms-settings:network-wifi", Page::Lang => "ms-settings:regionlanguage", _ => "ms-settings:bluetooth" }.into()),
            Hit::Allow => Act::Open(if self.page == Page::Bell { "ms-settings:privacy-notifications" } else { "ms-settings:privacy-location" }.into()),
            Hit::Settings => Act::Open("ms-settings:".into()),
            Hit::Shot => Act::Open("ms-screenclip:".into()),
            Hit::Cast => Act::Cast,
            Hit::Tray => Act::Tray,
            Hit::Icon(i) => {
                let key = self.icons.get(i)?.key;
                let twice = std::time::Duration::from_millis(unsafe { GetDoubleClickTime() } as u64);
                let again = self.tapped.take().is_some_and(|(k, t)| k == key && t.elapsed() < twice);
                if !again { self.tapped = Some((key, Instant::now())); }
                Act::Icon(key, if again { Press::Double } else { Press::Left })
            }
            Hit::Row(i) if self.page == Page::Lang => Act::Lang(self.tongues.get(i)?.clone()),
            Hit::Mute => { if let Some(v) = &mut self.volume { v.1 ^= true; } Act::Mute }
            Hit::Row(i) => { self.row(i); return None; }
            Hit::Go => return self.enter(),
            Hit::Eye => { self.plain ^= true; return None; }
            Hit::Seek => { if let Some(b) = &self.blue { b.seek(!self.gears.seeking); } return None; }
            Hit::Near(i) => { if let (Some(b), Some(g), None) = (&self.blue, self.gears.near.get(i), &self.gears.busy) { b.pair(&g.id); } return None; }
            Hit::Yes | Hit::No => { if let Some(b) = &self.blue { b.agree(h == Hit::Yes); } return None; }
            Hit::Gone(i) => { if let (Some(n), Some(t)) = (&self.notes, self.bell.notes.get(i)) { n.drop_one(t.id); } return None; }
            Hit::Clear => { if let Some(n) = &self.notes { n.clear(); } return None; }
            Hit::Turn(by) => { self.turn += by; return None; }
            Hit::Volume | Hit::Bright | Hit::Field => return None,
        })
    }

    /// Bấm vào một dòng của danh sách.
    fn row(&mut self, i: usize) {
        match self.page {
            Page::Wifi => {
                let Some(s) = self.spots.spots.get(i).cloned() else { return };
                self.key.clear();
                self.plain = false;
                if self.pick.as_ref() == Some(&s.name) { self.pick = None; return; }
                let ready = !s.on && (s.saved && self.spots.stuck.as_ref() != Some(&s.name) || s.lock == Lock::Open);
                self.pick = (!ready).then(|| s.name.clone());
                // Phần vừa xổ ra phải nằm trọn trong chỗ đang thấy.
                if let Some((_, y, h)) = self.lines().into_iter().find(|l| l.0 == Line::Spot(i)) {
                    let l = self.list().h;
                    let to = self.scroll.target.clamp((y + h - l).min(y).max(0.0), y);
                    self.scroll.to(to, 0.24, 1.0);
                }
                if ready && self.spots.joining.is_none() { if let Some(w) = &self.wifi { w.join(&s.name, None); } }
            }
            Page::Blue => if let (Some(b), Some(g), None) = (&self.blue, self.gears.mine.get(i), &self.gears.busy) {
                if g.sort == blue::Sort::Audio { b.link(&g.id, !g.on); }
            },
            Page::Bell => if let (Some(n), Some(t)) = (&self.notes, self.bell.notes.get(i)) { n.open(t.id); },
            Page::Home | Page::Lang | Page::Tray | Page::Switch => {}
        }
    }

    /// Nút của phần đang xổ ra.
    fn enter(&mut self) -> Option<Act> {
        let i = self.spots.spots.iter().position(|s| self.pick.as_ref() == Some(&s.name))?;
        match self.more(i)? {
            More::Windows => return Some(Act::Open("ms-settings:network-wifi".into())),
            More::Leave => { if let Some(w) = &self.wifi { w.leave(); } self.pick = None; }
            More::Key if !wifi::good_key(&self.key) => self.fault = Some(tr!("Mật khẩu Wi-Fi phải có ít nhất 8 ký tự", "Wi-Fi passwords have at least 8 characters").into()),
            More::Key => if self.spots.joining.is_none() { if let Some(w) = &self.wifi { w.join(&self.spots.spots[i].name, Some(self.key.clone())); } },
        }
        None
    }

    /// Biểu tượng ứng dụng cần có để vẽ các thông báo.
    pub fn wants(&self) -> Vec<String> { if self.page == Page::Bell { self.bell.notes.iter().map(icon).collect() } else { Vec::new() } }

    pub fn waitable(&self) -> Option<HANDLE> { self.surface.as_ref().filter(|_| self.dirty || self.animating).map(|s| s.waitable) }
    pub fn needs_surface(&self) -> bool { self.surface.is_none() }

    /// Lấy ảnh nền mới nếu có.
    pub fn poll(&mut self, gpu: &Gpu, liquid: bool) {
        self.glass.set(gpu, liquid, true);
        if self.glass.poll(gpu) { self.dirty = true; }
        if self.glass.turning() { self.wake(); }
    }

    pub fn frame(&mut self, gpu: &Gpu, pics: &HashMap<String, Pic>, tint: f32, motion: bool, liquid: bool) -> Result<()> {
        if self.surface.is_none() { self.surface = Some(gpu.surface(self.hwnd, self.size, true)?); }
        self.poll(gpu, liquid);
        if self.page == Page::Bell {
            for n in &self.bell.notes { self.words.entry(n.id).or_insert_with(|| if n.text.is_empty() { Vec::new() } else { wrap(&n.text, 2, NOTE_W, &|t| gpu.measure(t, Font::Body)) }); }
        }
        let now = Instant::now();
        let dt = if self.animating { (now - self.last).as_secs_f32().min(1.0 / 30.0) } else { 0.0 };
        self.last = now;
        let (tall, reach) = (self.tall(), self.reach());
        self.h.to(tall, 0.36, 0.84);
        self.w.to(self.wide(), 0.36, 0.84);
        if self.scroll.target > reach { self.scroll.to(reach, 0.24, 1.0); }
        let mut still = self.glass.step(dt, motion);
        for (s, eps) in [(&mut self.open, 0.002), (&mut self.fade, 0.004), (&mut self.h, 0.06), (&mut self.w, 0.06), (&mut self.scroll, 0.06)] {
            if motion { s.step(dt); } else { s.snap(); }
            if s.settled(eps) { s.snap(); } else { still = false; }
        }
        self.animating = !still;
        self.dirty = false;
        let (s, k, o) = (self.scale, self.surface.as_ref().unwrap(), self.open.x);
        // Bảng mọc lên từ thanh ứng dụng.
        let half = [self.w.x / 2.0 * s * (0.88 + 0.12 * o), self.h.x.min(self.room + 8.0) / 2.0 * s * (0.80 + 0.20 * o)];
        let p = Params {
            canvas: [k.size.0 as f32, k.size.1 as f32],
            center: [k.size.0 as f32 / 2.0, k.size.1 as f32 - EDGE * s - half[1] + (1.0 - o) * 18.0 * s],
            half, radius: if self.bare() { 22.0 } else { 28.0 } * s, scale: s, frost_tint: tint, open: 0.8, bleed: if self.page == Page::Tray { EDGE * s } else { 0.0 }, liquid: self.glass.amount(), ..Default::default()
        };
        let snap = self.snap.take();
        gpu.draw(k, &p, self.glass.back(), snap.as_deref(), |g| {
            let a = o.clamp(0.0, 1.0) * smooth(0.0, 1.0, self.fade.x);
            g.centred(self.w.x, 1.0);
            if self.page == Page::Home { self.paint(g, a) } else { self.paint_list(g, pics, a) }
        })
    }

    fn lift(&self, h: Hit) -> f32 { if self.press == Some(h) { 0.12 } else if self.hot == Some(h) { 0.06 } else { 0.0 } }

    fn paint(&self, g: &Painter, a: f32) {
        for (h, r) in self.targets() {
            let lift = self.lift(h);
            match h {
                Hit::Toggle(w) => {
                    let on = match w { Wave::Wifi => self.status.wifi, Wave::Bluetooth => self.status.bluetooth };
                    g.rrect(R { w: r.w + 30.0, ..r }, 20.0, WHITE, (0.12 + lift) * a);
                    let c = R { x: r.x + 10.0, y: r.y + 11.0, w: 36.0, h: 36.0 };
                    if on == Some(true) { g.rrect(c, 18.0, BLUE, a); } else { g.rrect(c, 18.0, WHITE, 0.14 * a); }
                    let icon = if w == Wave::Bluetooth { "\u{E702}" } else { self.status.net_icon().0 };
                    g.text(icon, Font::IconSmall, c, WHITE, if on.is_some() { a } else { 0.4 * a });
                    let t = R { x: c.x + 44.0, y: r.y + 10.0, w: r.w - 52.0, h: 20.0 };
                    g.text(if w == Wave::Wifi { "Wi-Fi" } else { "Bluetooth" }, Font::BodyBold, t, WHITE, a);
                    g.text(&self.status.note(w), Font::Small, R { y: r.y + 29.0, h: 18.0, ..t }, WHITE, 0.65 * a);
                }
                Hit::List(_) => {
                    if lift > 0.0 { g.rrect(r.inset(3.0), 14.0, WHITE, lift * 1.6 * a); }
                    g.text("\u{E76C}", Font::IconTiny, r, WHITE, 0.75 * a);
                }
                Hit::Cast | Hit::Shot | Hit::Tray | Hit::Settings => {
                    let (icon, name) = match h { Hit::Cast => ("\u{EBC6}", tr!("Chiếu hình", "Cast")), Hit::Shot => ("\u{E722}", tr!("Chụp hình", "Screenshot")), Hit::Tray => ("\u{E90E}", tr!("Taskbar gốc", "Taskbar")), _ => ("\u{E713}", tr!("Cài đặt", "Settings")) };
                    g.rrect(r, 18.0, WHITE, (0.12 + lift) * a);
                    g.text(icon, Font::Icon, R { y: r.y + 8.0, h: 26.0, ..r }, WHITE, a);
                    g.text(name, Font::Tiny, R { x: r.x + 2.0, w: r.w - 4.0, y: r.y + 38.0, h: 17.0 }, WHITE, 0.8 * a);
                }
                Hit::Volume | Hit::Bright => {
                    let (icon, v) = match (h, self.volume) {
                        (Hit::Bright, _) => ("\u{E706}", self.bright.unwrap_or(0) as f32 / 100.0),
                        (_, Some((v, false))) => ("\u{E767}", v),
                        _ => ("\u{E74F}", 0.0),
                    };
                    let hot = matches!((h, self.hot), (Hit::Volume, Some(Hit::Mute))) || lift > 0.0;
                    g.rrect(r, r.h / 2.0, WHITE, if hot { 0.20 } else { 0.14 } * a);
                    let at = R { x: r.x + 2.0, w: 38.0, ..r };
                    let pct = R { x: r.x + r.w - 56.0, w: 42.0, ..r };
                    let n = format!("{}", (v * 100.0).round());
                    g.text(icon, Font::IconSmall, at, WHITE, 0.9 * a);
                    g.text(&n, Font::BodyRight, pct, WHITE, 0.7 * a);
                    g.clipped(R { w: r.w * v, ..r }, || {
                        g.rrect(r, r.h / 2.0, WHITE, 0.92 * a);
                        g.text(icon, Font::IconSmall, at, DARK, a);
                        g.text(&n, Font::BodyRight, pct, DARK, 0.8 * a);
                    });
                }
                _ => {}
            }
        }
        if let Some(f) = &self.fault {
            let r = R { x: PAD, y: PAD, w: INNER, h: TILE };
            g.rrect(r, 20.0, [0.12, 0.07, 0.08], 0.94 * a);
            g.text(f, Font::Mid, r, RED, a);
        }
    }

    fn button(&self, g: &Painter, h: Hit, r: R, text: &str, strong: bool, a: f32) {
        let up = self.lift(h);
        if strong { g.rrect(r, r.h / 2.0, BLUE, (0.92 + up).min(1.0) * a); if up > 0.0 { g.rrect(r, r.h / 2.0, WHITE, up * a); } } else { g.rrect(r, r.h / 2.0, WHITE, (0.14 + up) * a); }
        g.text(text, Font::Mid, r, WHITE, a);
    }

    fn paint_list(&self, g: &Painter, pics: &HashMap<String, Pic>, a: f32) {
        let hits = self.targets();
        let spot = |h: Hit| hits.iter().find(|t| t.0 == h).map(|t| t.1);
        let name = match self.page { Page::Wifi => "Wi-Fi", Page::Blue => "Bluetooth", Page::Lang => tr!("Ngôn ngữ gõ", "Input language"), Page::Tray | Page::Switch => "", _ => tr!("Thông báo", "Notifications") };
        let x = if let Some(r) = spot(Hit::Back) {
            g.rrect(r.inset(2.0), 16.0, WHITE, (0.10 + self.lift(Hit::Back)) * a);
            g.text("\u{E72B}", Font::IconTiny, r, WHITE, 0.9 * a);
            r.x + r.w + 8.0
        } else { PAD + 4.0 };
        g.text(name, Font::Title, R { x, y: 14.0, w: 180.0, h: 32.0 }, WHITE, a);
        for w in [Wave::Wifi, Wave::Bluetooth] {
            let Some(r) = spot(Hit::Toggle(w)) else { continue };
            let on = match w { Wave::Wifi => self.status.wifi, Wave::Bluetooth => self.status.bluetooth };
            if on == Some(true) { g.rrect(r, r.h / 2.0, BLUE, a); } else { g.rrect(r, r.h / 2.0, WHITE, (0.20 + self.lift(Hit::Toggle(w))) * a); }
            g.circle(if on == Some(true) { r.x + r.w - 14.0 } else { r.x + 14.0 }, r.y + r.h / 2.0, 11.0, WHITE, if on.is_some() { a } else { 0.4 * a });
        }
        if let Some(r) = spot(Hit::More) {
            if self.lift(Hit::More) > 0.0 { g.rrect(r, 16.0, WHITE, self.lift(Hit::More) * 1.8 * a); }
            g.text("\u{E713}", Font::IconSmall, r, WHITE, 0.7 * a);
        }
        if let Some(r) = spot(Hit::Clear) { self.button(g, Hit::Clear, r, tr!("Xoá hết", "Clear all"), false, a); }

        let l = self.list();
        g.clipped(l, || for (line, y, h) in self.lines() {
            let r = R { x: l.x, y: l.y + y - self.scroll.x, w: l.w, h };
            if r.y + r.h < l.y || r.y > l.y + l.h { continue; }
            self.paint_line(g, pics, line, r, a);
        });
        // Còn nữa ở dưới thì có thanh cuộn mảnh.
        let reach = self.reach();
        if reach > 0.0 {
            let t = l.h * l.h / (l.h + reach);
            g.rrect(R { x: self.w.x - if self.bare() { 6.0 } else { 9.0 }, y: l.y + (l.h - t) * (self.scroll.x / reach).clamp(0.0, 1.0), w: 3.0, h: t }, 1.5, WHITE, 0.30 * a);
        }
        if let Some(r) = spot(Hit::Seek) { self.button(g, Hit::Seek, r, if self.gears.seeking { tr!("Dừng tìm", "Stop searching") } else { tr!("Tìm thiết bị mới", "Find new devices") }, false, a); }
        if self.page == Page::Bell { self.paint_month(g, l.y + l.h + GAP, a); }
        if self.page == Page::Tray { self.paint_name(g, a); }
    }

    /// Tên của biểu tượng đang nằm dưới chuột, hoặc lý do vừa không bấm được, trong một nhãn nhỏ ngay
    /// trên nó, giống nhãn của thanh ứng dụng.
    fn paint_name(&self, g: &Painter, a: f32) {
        let Some(h @ Hit::Icon(i)) = self.hot else { return };
        let (Some(e), Some(c)) = (self.icons.get(i), self.targets().into_iter().find(|t| t.0 == h)) else { return };
        let name = self.fault.as_deref().unwrap_or(caption(&e.tip));
        let w = g.measure(name, Font::Mid).min(W - 24.0) + 22.0;
        let side = (W - self.w.x) / 2.0 + EDGE - 6.0;
        let x = (c.1.x + CELL / 2.0 - w / 2.0).clamp(-side, (self.w.x + side - w).max(-side));
        let r = R { x, y: c.1.y - 26.0, w, h: 28.0 };
        g.rrect(r, 9.0, [0.07, 0.075, 0.09], 0.95 * a);
        g.outline(r.inset(0.5), 8.5, 1.0, WHITE, 0.14 * a);
        g.text(name, Font::Mid, R { x: r.x + 6.0, w: r.w - 12.0, ..r }, WHITE, 0.95 * a);
    }

    /// Một mạng hoặc một thiết bị: biểu tượng tròn, tên, và dòng phụ.
    fn paint_row(&self, g: &Painter, h: Hit, r: R, icon: &str, on: bool, name: &str, note: &str, a: f32) {
        let up = self.lift(h);
        if up > 0.0 { g.rrect(R { y: r.y + 1.0, h: ROW - 2.0, ..r }, 16.0, WHITE, up * 1.5 * a); }
        let c = R { x: r.x + 8.0, y: r.y + 9.0, w: 36.0, h: 36.0 };
        if on { g.rrect(c, 18.0, BLUE, a); } else { g.rrect(c, 18.0, WHITE, 0.14 * a); }
        g.text(icon, Font::IconSmall, c, WHITE, a);
        let t = R { x: c.x + 46.0, y: r.y + 8.0, w: r.w - 90.0, h: 20.0 };
        g.text(name, Font::BodyBold, t, WHITE, a);
        g.text(note, Font::Tag, R { y: r.y + 28.0, h: 17.0, ..t }, WHITE, 0.62 * a);
    }

    fn paint_line(&self, g: &Painter, pics: &HashMap<String, Pic>, line: Line, r: R, a: f32) {
        match line {
            Line::Say(t) => {
                let lines = wrap(&t, 2, r.w - 40.0, &|t| g.measure(t, Font::Mid));
                let top = r.y + (r.h - 20.0 * lines.len() as f32) / 2.0;
                for (i, t) in lines.iter().enumerate() { g.text(t, Font::Mid, R { x: r.x + 10.0, y: top + 20.0 * i as f32, w: r.w - 20.0, h: 20.0 }, WHITE, 0.7 * a); }
            }
            Line::Title(t) => g.text(t, Font::Tag, R { x: r.x + 8.0, y: r.y + 8.0, w: r.w - 16.0, h: 20.0 }, WHITE, 0.62 * a),
            Line::Fault(t) => { g.rrect(R { h: 28.0, ..r }, 12.0, RED, 0.18 * a); g.text(&t, Font::Mid, R { x: r.x + 8.0, w: r.w - 16.0, h: 28.0, ..r }, WHITE, a); }
            Line::Allow => self.button(g, Hit::Allow, R { x: r.x + 60.0, w: r.w - 120.0, h: 36.0, ..r }, tr!("Mở phần cho phép", "Open permissions"), true, a),
            Line::Pin => {
                g.rrect(R { h: r.h - 6.0, ..r }, 16.0, WHITE, 0.12 * a);
                g.text(&trf!("Trên thiết bị có hiện mã {} không?", "Does the device show the code {}?", self.gears.pin.as_deref().unwrap_or("")), Font::Chip, R { x: r.x + 10.0, y: r.y + 14.0, w: r.w - 20.0, h: 24.0 }, WHITE, a);
                let b = R { x: r.x + 10.0, y: r.y + 52.0, w: (r.w - 30.0) / 2.0, h: 34.0 };
                self.button(g, Hit::No, b, tr!("Không", "No"), false, a);
                self.button(g, Hit::Yes, R { x: b.x + b.w + 10.0, ..b }, tr!("Đúng, ghép", "Yes, pair"), true, a);
            }
            Line::Spot(i) => {
                let s = &self.spots.spots[i];
                let icon = match s.bars { 0 | 1 => "\u{E872}", 2 => "\u{E873}", 3 => "\u{E874}", _ => "\u{E701}" };
                let note = if self.spots.joining.as_ref() == Some(&s.name) { tr!("Đang nối…", "Connecting…") } else if s.on { tr!("Đã kết nối", "Connected") }
                    else if self.spots.stuck.as_ref() == Some(&s.name) { tr!("Cần nhập lại mật khẩu", "Password needed again") } else if s.saved { tr!("Đã lưu", "Saved") }
                    else { match s.lock { Lock::Open => tr!("Không có mật khẩu", "Open network"), Lock::Password => tr!("Cần mật khẩu", "Password needed"), Lock::Other => tr!("Cần tài khoản", "Account needed") } };
                if self.more(i).is_some() { g.rrect(R { y: r.y + 1.0, h: r.h - 2.0, ..r }, 16.0, WHITE, 0.08 * a); }
                self.paint_row(g, Hit::Row(i), r, icon, s.on, &s.name, note, a);
                if s.lock != Lock::Open { g.text("\u{E72E}", Font::IconTiny, R { x: r.x + r.w - 34.0, y: r.y, w: 24.0, h: ROW }, WHITE, 0.6 * a); }
                let b = R { x: r.x + 8.0, y: r.y + ROW, w: r.w - 16.0, h: 34.0 };
                match self.more(i) {
                    Some(More::Leave) => self.button(g, Hit::Go, b, tr!("Ngắt kết nối", "Disconnect"), false, a),
                    Some(More::Windows) => self.button(g, Hit::Go, b, tr!("Nối trong Cài đặt Windows", "Connect in Windows Settings"), false, a),
                    Some(More::Key) => {
                        let f = R { w: b.w - 82.0, ..b };
                        g.rrect(f, 17.0, WHITE, 0.14 * a);
                        let shown = if self.plain { self.key.clone() } else { "•".repeat(self.key.chars().count()) };
                        let line = R { x: f.x + 14.0, w: f.w - 50.0, ..f };
                        if self.key.is_empty() { g.text(tr!("Mật khẩu", "Password"), Font::Body, line, WHITE, 0.5 * a); }
                        // Dài quá thì đẩy sang trái để luôn thấy phần đang gõ.
                        let long = g.measure(&shown, Font::Body);
                        let push = (long - line.w).max(0.0);
                        g.clipped(line, || g.text(&shown, Font::Body, R { x: line.x - push, w: long + 4.0, ..line }, WHITE, a));
                        g.rrect(R { x: line.x + long - push + 1.0, y: f.y + 9.0, w: 1.4, h: 16.0 }, 0.7, WHITE, 0.85 * a);
                        g.text(if self.plain { "\u{ED1A}" } else { "\u{E7B3}" }, Font::IconSmall, R { x: f.x + f.w - 36.0, w: 32.0, ..f }, WHITE, (0.65 + self.lift(Hit::Eye) * 3.0).min(1.0) * a);
                        let busy = self.spots.joining.is_some();
                        self.button(g, Hit::Go, R { x: b.x + b.w - 74.0, w: 74.0, ..b }, if busy { "…" } else { tr!("Nối", "Join") }, true, a);
                    }
                    None => {}
                }
            }
            Line::Gear(i) => {
                let d = &self.gears.mine[i];
                let audio = d.sort == blue::Sort::Audio;
                let note = if self.gears.busy.as_ref() == Some(&d.id) { if d.on { tr!("Đang ngắt…", "Disconnecting…") } else { tr!("Đang nối…", "Connecting…") } }
                    else { match (d.on, audio) { (true, true) => tr!("Đã kết nối, bấm để ngắt", "Connected, click to disconnect"), (true, false) => tr!("Đã kết nối", "Connected"), (false, true) => tr!("Bấm để nối", "Click to connect"), (false, false) => tr!("Tự nối khi thiết bị bật lên", "Connects when turned on") } };
                self.paint_row(g, Hit::Row(i), r, d.sort.icon(), d.on, &d.name, note, a);
            }
            Line::Near(i) => {
                let d = &self.gears.near[i];
                let note = if self.gears.busy.as_ref() == Some(&d.id) { tr!("Đang ghép…", "Pairing…") } else { tr!("Bấm để ghép", "Click to pair") };
                self.paint_row(g, Hit::Near(i), r, d.sort.icon(), false, &d.name, note, a);
            }
            Line::Tongue(i) => {
                let t = &self.tongues[i];
                self.paint_row(g, Hit::Row(i), r, "", t.on, &t.name, &t.note, a);
                g.text(&t.tag, Font::Chip, R { x: r.x + 8.0, y: r.y + 9.0, w: 36.0, h: 36.0 }, WHITE, a);
                if t.on { g.text("\u{E73E}", Font::IconSmall, R { x: r.x + r.w - 36.0, y: r.y, w: 24.0, h: ROW }, WHITE, 0.9 * a); }
            }
            Line::Icons(k) => { let n = across(self.icons.len()); for (i, e) in self.icons.iter().enumerate().skip(k * n).take(n) {
                let c = R { x: r.x + (i % n) as f32 * CELL, w: CELL, ..r };
                let up = self.lift(Hit::Icon(i));
                if up > 0.0 { g.rrect(c.inset(3.0), 13.0, WHITE, up * 2.4 * a); }
                // Vẽ gần cỡ gốc: phóng to một hình 16 điểm chỉ làm nó nhoè.
                let size = e.icon.as_ref().map_or(20.0, |p| (p.w as f32 / self.scale).clamp(20.0, 24.0)) * if self.press == Some(Hit::Icon(i)) { 0.92 } else { 1.0 };
                let at = R { x: c.x + (CELL - size) / 2.0, y: c.y + (CELL - size) / 2.0, w: size, h: size };
                if let Some(Pic::Ready(b)) = pics.get(&face(e)) { g.bitmap(b, at, a); }
            } }
            Line::Note(i) => {
                let n = &self.bell.notes[i];
                let over = [Hit::Row(i), Hit::Gone(i)].contains(&self.hot.unwrap_or(Hit::Field));
                g.rrect(R { h: r.h - 6.0, ..r }, 16.0, WHITE, (0.10 + self.lift(Hit::Row(i))) * a);
                let c = R { x: r.x + 10.0, y: r.y + 10.0, w: 32.0, h: 32.0 };
                match pics.get(&icon(n)) {
                    Some(Pic::Ready(b)) => g.bitmap(b, c, a),
                    _ => { g.rrect(c, 9.0, WHITE, 0.14 * a); g.text(&n.from.chars().take(1).collect::<String>().to_uppercase(), Font::Chip, c, WHITE, 0.9 * a); }
                }
                let t = R { x: c.x + 42.0, y: r.y + 7.0, w: NOTE_W, h: 16.0 };
                g.text(&n.from, Font::Tag, R { w: NOTE_W - 64.0, ..t }, WHITE, 0.6 * a);
                if over {
                    let b = R { x: r.x + r.w - 32.0, y: r.y + 6.0, w: 28.0, h: 28.0 };
                    if self.lift(Hit::Gone(i)) > 0.0 { g.rrect(b, 14.0, WHITE, 0.16 * a); }
                    g.text("\u{E711}", Font::IconTiny, b, WHITE, 0.85 * a);
                } else { g.text(&notes::ago(n.at, notes::now()), Font::SmallRight, R { x: r.x + r.w - 84.0, w: 74.0, ..t }, WHITE, 0.55 * a); }
                g.text(&n.title, Font::Small, R { y: r.y + 23.0, h: 19.0, ..t }, WHITE, a);
                for (k, w) in self.words.get(&n.id).into_iter().flatten().enumerate() { g.text(w, Font::Body, R { y: r.y + 41.0 + 17.0 * k as f32, h: 18.0, ..t }, WHITE, 0.78 * a); }
            }
        }
    }

    fn paint_month(&self, g: &Painter, y: f32, a: f32) {
        let (now, (year, month)) = (notes::today(), self.shown());
        g.rrect(R { x: PAD, y: y - 1.0, w: INNER, h: 1.0 }, 0.5, WHITE, 0.14 * a);
        g.text(&if english() { format!("{} {year}", notes::MONTHS[month as usize % 12]) } else { format!("Tháng {month}, {year}") }, Font::BodyBold, R { x: PAD + 8.0, y: y + 4.0, w: 200.0, h: 30.0 }, WHITE, a);
        for (i, by) in [-1, 1].into_iter().enumerate() {
            let r = R { x: PAD + INNER - 68.0 + i as f32 * 36.0, y: y + 4.0, w: 32.0, h: 30.0 };
            g.rrect(r.inset(1.0), 14.0, WHITE, (0.10 + self.lift(Hit::Turn(by))) * a);
            g.text(if by < 0 { "\u{E76B}" } else { "\u{E76C}" }, Font::IconTiny, r, WHITE, 0.9 * a);
        }
        let w = INNER / 7.0;
        for (i, d) in tr!(["T2", "T3", "T4", "T5", "T6", "T7", "CN"], ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"]).into_iter().enumerate() {
            g.text(d, Font::Tiny, R { x: PAD + i as f32 * w, y: y + MONTH, w, h: DAYS }, WHITE, 0.55 * a);
        }
        let (first, days) = notes::month(year, month);
        for d in 1..=days {
            let at = first + d - 1;
            let r = R { x: PAD + (at % 7) as f32 * w, y: y + MONTH + DAYS + (at / 7) as f32 * WEEK, w, h: WEEK };
            let here = (year, month, d) == now;
            if here { g.circle(r.x + w / 2.0, r.y + WEEK / 2.0, 14.0, BLUE, a); }
            g.text(&d.to_string(), if here { Font::Chip } else { Font::Mid }, r, WHITE, if here { 1.0 } else if at % 7 > 4 { 0.6 } else { 0.9 } * a);
        }
    }
}

/// Tên ngắn của một biểu tượng chạy ngầm: dòng đầu trong lời chú thích của nó.
fn caption(tip: &str) -> &str { tip.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or(tr!("Không tên", "Unnamed")) }

/// Số cột cho `n` biểu tượng: ít thì nằm một hàng, nhiều thì chọn cách xếp ít bỏ trống ô nhất.
fn across(n: usize) -> usize { if n <= 5 { n.max(1) } else { (4..=6).rev().min_by_key(|c| n.div_ceil(*c) * c - n).unwrap_or(5) } }

fn face(e: &Entry) -> String { format!("tray:{}:{}", e.key, e.turn) }

fn weeks((y, m): (i32, u32)) -> u32 { let (first, days) = notes::month(y, m); (first + days).div_ceil(7) }

/// Biểu tượng của ứng dụng gửi thông báo. Thông báo web thì lấy của trình duyệt.
fn icon(n: &notes::Note) -> String {
    let app = if n.site.is_some() { n.app.rsplit_once(' ').map_or(n.app.as_str(), |a| a.0).split('!').next().unwrap_or_default() } else { &n.app };
    format!("shell:AppsFolder\\{app}")
}

impl Drop for Panel {
    fn drop(&mut self) {
        self.surface = None;
        unsafe { let _ = DestroyWindow(self.hwnd); }
        EVENTS.with_borrow_mut(|q| q.clear());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buttons_stay_inside_and_do_not_overlap() {
        for (v, b) in [(true, true), (true, false), (false, false)] {
            let t = targets(v, b);
            for (i, (h, r)) in t.iter().enumerate() {
                assert!(r.x >= PAD && r.x + r.w <= W - PAD + 0.01 && r.y + r.h <= height(v, b) - PAD + 0.01, "{h:?}");
                for (g, s) in &t[i + 1..] {
                    if (*h, *g) == (Hit::Mute, Hit::Volume) { continue; }
                    assert!(r.x + r.w <= s.x + 0.01 || s.x + s.w <= r.x + 0.01 || r.y + r.h <= s.y || s.y + s.h <= r.y, "{h:?} {g:?}");
                }
            }
        }
    }

    #[test]
    fn background_apps_fill_a_neat_grid() {
        assert_eq!([1, 3, 5, 6, 7, 8, 9, 10, 12, 14, 18].map(across), [1, 3, 5, 6, 4, 4, 5, 5, 6, 5, 6]);
        for n in 1..40 { let c = across(n); assert!(c as f32 * CELL + 18.0 <= W && n.div_ceil(c) * c - n <= 3, "{n}"); }
    }

    #[test]
    fn notes_say_what_is_connected() {
        let mut s = Status { wifi: Some(true), bluetooth: Some(true), net: Net::Wifi("Nhà".into(), 4), devices: vec!["Tai nghe".into()] };
        assert_eq!((s.note(Wave::Wifi).as_str(), s.note(Wave::Bluetooth).as_str()), ("Nhà", "Tai nghe"));
        s.devices.push("Chuột".into());
        (s.wifi, s.net) = (Some(false), Net::None);
        assert_eq!((s.note(Wave::Wifi).as_str(), s.note(Wave::Bluetooth).as_str(), s.net_icon().1), ("Đang tắt", "2 thiết bị", false));
        assert_eq!(Status { net: Net::Wired, ..Default::default() }.note(Wave::Wifi), "Mạng dây");
    }

    /// Đọc sóng thật của máy, không đổi gì. Chỉ chạy khi được gọi tên.
    #[test]
    #[ignore]
    fn reads_this_machine() {
        let r = Radios::start(HWND::default(), 0);
        let s = r.got.recv_timeout(Duration::from_secs(8)).unwrap().unwrap();
        println!("wifi {:?}, bluetooth {:?}, mạng {}, {} thiết bị", s.wifi, s.bluetooth, match s.net { Net::None => "không", Net::Wired => "dây", Net::Wifi(..) => "wifi" }, s.devices.len());
        // Đặt lại đúng trạng thái đang có: không đổi gì, nhưng cho biết Windows có cho phép không.
        if let Some(on) = s.bluetooth { r.set(Wave::Bluetooth, on); println!("được phép đổi: {}", r.got.recv_timeout(Duration::from_secs(8)).unwrap().is_ok()); }
    }
}
