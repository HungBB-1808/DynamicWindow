//! Bảng điều khiển nhanh mở từ thanh ứng dụng: Wi-Fi, Bluetooth, âm lượng, độ sáng.
//! Hỏi và đổi trạng thái sóng có thể mất cả giây nên làm ở một luồng riêng; luồng đó ngủ, chỉ
//! thức khi có lệnh hoặc khi Windows báo mạng hay Bluetooth vừa đổi.
use crate::capture::{Capture, Poll};
use crate::gpu::{smooth, Font, Gpu, Painter, Params, Surface};
use crate::log;
use crate::spring::Spring;
use crate::ui::R;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::sync::mpsc::{channel, Receiver, Sender};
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
            (None, Wave::Wifi) if self.net == Net::Wired => "Mạng dây".into(),
            (None, _) => "Không có".into(),
            (Some(false), _) => "Đang tắt".into(),
            (_, Wave::Wifi) => match &self.net { Net::Wifi(n, _) => n.clone(), Net::Wired => "Đang dùng mạng dây".into(), Net::None => "Chưa kết nối".into() },
            (_, Wave::Bluetooth) => match self.devices.len() { 0 => "Đang bật".into(), 1 => self.devices[0].clone(), n => format!("{n} thiết bị") },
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
                if !send(Err(format!("Windows không cho {} {}", if on { "bật" } else { "tắt" }, if w == Wave::Wifi { "Wi-Fi" } else { "Bluetooth" }))) { break; }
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
const INNER: f32 = W - 2.0 * PAD;
const WHITE: [f32; 3] = [1.0; 3];
const DARK: [f32; 3] = [0.10, 0.11, 0.13];
const BLUE: [f32; 3] = [0.04, 0.52, 1.0];
const RED: [f32; 3] = [1.0, 0.50, 0.46];

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Hit { Toggle(Wave), List(Wave), Cast, Shot, Tray, Settings, Mute, Volume, Bright }

#[derive(PartialEq)]
pub enum Ev { Move(i32, i32), Down(i32, i32), Up(i32, i32), Wheel(i32), Leave, Close }

#[derive(Clone, PartialEq, Debug)]
pub enum Act { Close, Set(Wave, bool), Volume(f32), Mute, Bright(u8), Open(&'static str), Cast, Tray }

thread_local!(static EVENTS: RefCell<VecDeque<Ev>> = const { RefCell::new(VecDeque::new()) });

pub fn next_event() -> Option<Ev> { EVENTS.with_borrow_mut(|q| q.pop_front()) }

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let push = |e: Ev| EVENTS.with_borrow_mut(|q| match (q.back_mut(), &e) {
        (Some(last @ Ev::Move(..)), Ev::Move(..)) => *last = e,
        _ => q.push_back(e),
    });
    let (x, y) = (lp.0 as i16 as i32, (lp.0 >> 16) as i16 as i32);
    match msg {
        WM_KEYDOWN if wp.0 as u16 == VK_ESCAPE.0 => push(Ev::Close),
        WM_MOUSEMOVE => {
            let mut t = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
            let _ = TrackMouseEvent(&mut t);
            push(Ev::Move(x, y));
        }
        windows::Win32::UI::Controls::WM_MOUSELEAVE => push(Ev::Leave),
        WM_LBUTTONDOWN => { SetCapture(hwnd); push(Ev::Down(x, y)); }
        WM_LBUTTONUP => { let _ = ReleaseCapture(); push(Ev::Up(x, y)); }
        WM_MOUSEWHEEL => push(Ev::Wheel((wp.0 >> 16) as i16 as i32)),
        WM_ACTIVATE if wp.0 & 0xffff == 0 => push(Ev::Close),
        WM_CLOSE => push(Ev::Close),
        _ => return DefWindowProcW(hwnd, msg, wp, lp),
    }
    LRESULT(0)
}

/// Các nút của bảng. Không có độ sáng (máy bàn) thì bớt một hàng.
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

pub struct Panel {
    hwnd: HWND,
    surface: Option<Surface>,
    scale: f32,
    h: f32,
    /// Vùng của cửa sổ trong màn hình, để chụp nền cho kính lỏng.
    area: RECT,
    cap: Option<Capture>,
    tried: bool,
    pub status: Status,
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
    liquid: Spring,
    /// Lưu khung kế tiếp ra file (chỉ dùng khi thử nghiệm).
    pub snap: Option<std::path::PathBuf>,
    pub dirty: bool,
    animating: bool,
    last: Instant,
}

impl Panel {
    /// `x` là chỗ bảng mọc lên, `foot` là mép dưới của bảng.
    pub fn open(x: i32, foot: i32, mon: RECT, scale: f32, status: Status, volume: Option<(f32, bool)>, bright: Option<u8>) -> Result<Self> {
        let h = height(volume.is_some(), bright.is_some());
        unsafe {
            let inst: HINSTANCE = GetModuleHandleW(None)?.into();
            RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(wndproc), hInstance: inst, hCursor: LoadCursorW(None, IDC_ARROW)?, lpszClassName: w!("DynamicWindowsQuick"), ..Default::default() });
            let (cw, ch) = (((W + 2.0 * EDGE) * scale) as i32, ((h + 2.0 * EDGE) * scale) as i32);
            let left = (x - cw / 2).clamp(mon.left, (mon.right - cw).max(mon.left));
            let top = (foot - ch + (EDGE * scale) as i32).max(mon.top);
            let hwnd = CreateWindowExW(WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOPMOST | WS_EX_TOOLWINDOW, w!("DynamicWindowsQuick"), w!("Điều khiển nhanh"), WS_POPUP,
                left, top, cw, ch, None, None, Some(inst), None)?;
            let mut open = Spring::at(0.0);
            open.to(1.0, 0.34, 0.80);
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = SetForegroundWindow(hwnd);
            let _ = SetFocus(Some(hwnd));
            EVENTS.with_borrow_mut(|q| q.clear());
            let area = RECT { left: left - mon.left, top: top - mon.top, right: left - mon.left + cw, bottom: top - mon.top + ch };
            Ok(Self { hwnd, surface: None, scale, h, area, cap: None, tried: false, status, volume, bright, bright_at: None, bright_late: None, fault: None, hot: None, press: None,
                open, liquid: Spring::at(0.0), snap: None, dirty: true, animating: true, last: Instant::now() })
        }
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

    fn targets(&self) -> Vec<(Hit, R)> { targets(self.volume.is_some(), self.bright.is_some()) }

    fn local(&self, x: i32, y: i32) -> (f32, f32) { (x as f32 / self.scale - EDGE, y as f32 / self.scale - EDGE) }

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
                if !(0.0..W).contains(&x) || !(0.0..self.h).contains(&y) { return Some(Act::Close); }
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
                if self.at(x, y) == Some(h) { return self.click(h); }
            }
            Ev::Wheel(d) => {
                let step = d as f32 / 120.0 * 0.04;
                let bright = self.hot == Some(Hit::Bright);
                let (h, now) = if bright { (Hit::Bright, self.bright? as f32 / 100.0) } else { (Hit::Volume, self.volume?.0) };
                return self.level(h, now + step);
            }
        }
        None
    }

    fn click(&mut self, h: Hit) -> Option<Act> {
        Some(match h {
            Hit::Toggle(w) => {
                let on = match w { Wave::Wifi => &mut self.status.wifi, Wave::Bluetooth => &mut self.status.bluetooth };
                let new = !(*on)?;
                // Đổi ngay trên hình; Windows trả lời khác thì sửa lại sau.
                *on = Some(new);
                Act::Set(w, new)
            }
            Hit::List(Wave::Wifi) => Act::Open("ms-availablenetworks:"),
            Hit::List(Wave::Bluetooth) => Act::Open("ms-settings:bluetooth"),
            Hit::Settings => Act::Open("ms-settings:"),
            Hit::Shot => Act::Open("ms-screenclip:"),
            Hit::Cast => Act::Cast,
            Hit::Tray => Act::Tray,
            Hit::Mute => { if let Some(v) = &mut self.volume { v.1 ^= true; } Act::Mute }
            Hit::Volume | Hit::Bright => return None,
        })
    }

    pub fn waitable(&self) -> Option<HANDLE> { self.surface.as_ref().filter(|_| self.dirty || self.animating).map(|s| s.waitable) }
    pub fn needs_surface(&self) -> bool { self.surface.is_none() }
    /// Đang chụp nền thì phải hỏi khung mới đều đặn.
    pub fn watching(&self) -> bool { self.cap.is_some() }

    /// Lấy ảnh nền mới nếu có.
    pub fn poll(&mut self, gpu: &Gpu) {
        let Some(c) = &mut self.cap else { return };
        match gpu.poll(c) {
            Poll::Unchanged => {}
            Poll::Changed => self.dirty = true,
            Poll::Lost => { self.cap = None; self.liquid = Spring::at(0.0); self.dirty = true; }
        }
    }

    pub fn frame(&mut self, gpu: &Gpu, tint: f32, motion: bool, liquid: bool) -> Result<()> {
        if self.surface.is_none() {
            self.surface = Some(gpu.surface(self.hwnd, ((self.area.right - self.area.left) as u32, (self.area.bottom - self.area.top) as u32), true)?);
        }
        if liquid && !std::mem::replace(&mut self.tried, true) {
            // Phải ẩn khỏi ảnh chụp trước, nếu không bảng sẽ khúc xạ chính nó.
            unsafe {
                if SetWindowDisplayAffinity(self.hwnd, WDA_EXCLUDEFROMCAPTURE).is_ok() { self.cap = gpu.capture(self.area).ok(); }
                if self.cap.is_none() { let _ = SetWindowDisplayAffinity(self.hwnd, WDA_NONE); }
            }
        }
        self.poll(gpu);
        let now = Instant::now();
        let dt = if self.animating { (now - self.last).as_secs_f32().min(1.0 / 30.0) } else { 0.0 };
        self.last = now;
        self.liquid.to(if self.cap.as_ref().is_some_and(|c| c.frames > 0) { 1.0 } else { 0.0 }, 0.22, 1.0);
        let mut still = true;
        for s in [&mut self.open, &mut self.liquid] {
            if motion { s.step(dt); } else { s.snap(); }
            if s.settled(0.002) { s.snap(); } else { still = false; }
        }
        self.animating = !still;
        self.dirty = false;
        let (s, k, o) = (self.scale, self.surface.as_ref().unwrap(), self.open.x);
        // Bảng mọc lên từ thanh ứng dụng.
        let half = [W / 2.0 * s * (0.88 + 0.12 * o), self.h / 2.0 * s * (0.80 + 0.20 * o)];
        let p = Params {
            canvas: [k.size.0 as f32, k.size.1 as f32],
            center: [k.size.0 as f32 / 2.0, k.size.1 as f32 - EDGE * s - half[1] + (1.0 - o) * 18.0 * s],
            half, radius: 28.0 * s, scale: s, frost_tint: tint, open: 0.8,
            liquid: if self.cap.is_some() { smooth(0.0, 1.0, self.liquid.x) } else { 0.0 }, ..Default::default()
        };
        let snap = self.snap.take();
        gpu.draw(k, &p, self.cap.as_ref(), snap.as_deref(), |g| self.paint(g, o.clamp(0.0, 1.0)))
    }

    fn paint(&self, g: &Painter, a: f32) {
        g.centred(W, 0.94 + 0.06 * a);
        for (h, r) in self.targets() {
            let lift = if self.press == Some(h) { 0.12 } else if self.hot == Some(h) { 0.06 } else { 0.0 };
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
                    let (icon, name) = match h { Hit::Cast => ("\u{EBC6}", "Chiếu hình"), Hit::Shot => ("\u{E722}", "Chụp hình"), Hit::Tray => ("\u{E70E}", "Biểu tượng ẩn"), _ => ("\u{E713}", "Cài đặt") };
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
                Hit::Mute => {}
            }
        }
        if let Some(f) = &self.fault {
            let r = R { x: PAD, y: PAD, w: INNER, h: TILE };
            g.rrect(r, 20.0, [0.12, 0.07, 0.08], 0.94 * a);
            g.text(f, Font::Mid, r, RED, a);
        }
    }
}

impl Drop for Panel {
    fn drop(&mut self) {
        self.cap = None;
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
