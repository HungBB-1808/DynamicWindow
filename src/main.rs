//! Đảo động cho Windows 11.
//!
//! Hai cửa sổ: `view` chỉ để hiển thị (chuột đi xuyên qua), `touch` vô hình và khớp
//! viên thuốc để nhận chuột. Khi đứng yên, vòng lặp ngủ hẳn, không vẽ gì.
#![windows_subsystem = "windows"]

mod capture;
mod gpu;
mod media;
mod spring;
mod system;
mod timer;
mod ui;

use capture::{Capture, Poll};
use gpu::{smooth, Gpu, Params};
use media::{Cmd, Media};
use spring::Spring;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::fmt::Write as _;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use system::Audio;
use timer::Timer;
use ui::{Compact, Hit, Model, OPEN_W, PRESETS};
use windows::core::{w, Result, BOOL, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Media::Audio::{PlaySoundW, SND_ALIAS, SND_ASYNC};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Power::*;
use windows::Win32::System::Registry::*;
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::SystemServices::GUID_VIDEO_CURRENT_MONITOR_BRIGHTNESS;
use windows::Win32::System::Threading::{CreateMutexW, INFINITE};
use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

// Kích thước theo đơn vị 96 DPI.
const IDLE_H: f32 = 34.0;
/// Phần phồng thêm khi rê chuột tới.
const SWELL: (f32, f32) = (12.0, 4.0);
const MAX_OPEN_H: f32 = 250.0;
const TOP: f32 = 8.0;
const OPEN_RADIUS: f32 = 38.0;
const MARGIN: f32 = 44.0;

/// Rời chuột bao lâu thì đảo tự thu lại.
const CLOSE_AFTER: Duration = Duration::from_millis(650);
/// Giữ sẵn ảnh nền bao lâu sau khi thu gọn.
const KEEP_CAPTURE: Duration = Duration::from_millis(1500);

/// Thời gian hiện mức âm lượng, độ sáng sau lần đổi cuối.
const HUD_FOR: Duration = Duration::from_millis(1600);
const TIME_UP_FOR: Duration = Duration::from_secs(30);

// Hai tin nhắn thử nghiệm, chỉ có tác dụng khi chạy với --debug.
const WM_SNAP: u32 = WM_APP + 1;
const WM_TEST: u32 = WM_APP + 2;
const WM_MEDIA: u32 = WM_APP + 3;
const WM_VOLUME: u32 = WM_APP + 4;
const WM_DEVICE: u32 = WM_APP + 5;
const TIMER_CLOCK: usize = 1;

#[derive(PartialEq)]
enum Ev {
    /// Vị trí chuột trong cửa sổ `touch`, theo pixel.
    Move(i32, i32),
    Down(i32, i32),
    Up(i32, i32),
    Leave,
    Wheel(i32),
    Menu,
    Clock,
    Power,
    Brightness(u8),
    Volume { ours: bool },
    Device,
    Media,
    /// Đổi cửa sổ đang dùng, hoặc cửa sổ đó đổi kích thước.
    Foreground,
    Resized,
    Display,
    Theme,
    Snap,
    Test(usize),
}

thread_local!(static EVENTS: RefCell<VecDeque<Ev>> = const { RefCell::new(VecDeque::new()) });

fn push(e: Ev) {
    EVENTS.with_borrow_mut(|q| {
        // Chỉ vị trí chuột mới nhất là quan trọng; các tin khác không cần lặp lại.
        match (q.back_mut(), &e) {
            (Some(last @ Ev::Move(..)), Ev::Move(..)) => *last = e,
            (Some(last), _) if *last == e && !matches!(e, Ev::Wheel(_)) => {}
            _ => q.push_back(e),
        }
    });
}

/// Chỉ ghi lại sự kiện; vòng lặp chính xử lý, nên không bao giờ gọi lồng vào nhau.
unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let (x, y) = (lp.0 as i16 as i32, (lp.0 >> 16) as i16 as i32);
    match msg {
        WM_MOUSEMOVE => {
            let mut t = TRACKMOUSEEVENT {
                cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0,
            };
            let _ = TrackMouseEvent(&mut t);
            push(Ev::Move(x, y));
        }
        WM_MOUSELEAVE => push(Ev::Leave),
        WM_LBUTTONDOWN => { SetCapture(hwnd); push(Ev::Down(x, y)); }
        WM_LBUTTONUP => { let _ = ReleaseCapture(); push(Ev::Up(x, y)); }
        WM_MOUSEWHEEL => push(Ev::Wheel((wp.0 >> 16) as i16 as i32)),
        WM_RBUTTONUP => push(Ev::Menu),
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_TIMER => push(Ev::Clock),
        WM_POWERBROADCAST => {
            if wp.0 == PBT_POWERSETTINGCHANGE as usize {
                let p = lp.0 as *const POWERBROADCAST_SETTING;
                if !p.is_null() && (*p).PowerSetting == GUID_VIDEO_CURRENT_MONITOR_BRIGHTNESS {
                    push(Ev::Brightness((*p).Data[0].min(100)));
                }
            } else {
                push(Ev::Power);
            }
            return LRESULT(1);
        }
        WM_DISPLAYCHANGE | WM_DPICHANGED => push(Ev::Display),
        WM_SETTINGCHANGE => push(Ev::Theme),
        WM_MEDIA => push(Ev::Media),
        WM_VOLUME => push(Ev::Volume { ours: wp.0 != 0 }),
        WM_DEVICE => push(Ev::Device),
        WM_SNAP => push(Ev::Snap),
        WM_TEST => push(Ev::Test(wp.0)),
        WM_CLOSE => PostQuitMessage(0),
        _ => return DefWindowProcW(hwnd, msg, wp, lp),
    }
    LRESULT(0)
}

unsafe extern "system" fn on_window_event(_: HWINEVENTHOOK, event: u32, hwnd: HWND, object: i32, _: i32, _: u32, _: u32) {
    if event == EVENT_SYSTEM_FOREGROUND {
        push(Ev::Foreground);
    } else if object == OBJID_WINDOW.0 && hwnd == GetForegroundWindow() {
        push(Ev::Resized);
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Glass {
    /// Kính lỏng khi cắm sạc, kính mờ khi chạy pin.
    Auto,
    Frosted,
    Liquid,
}

struct Screen {
    mon: HMONITOR,
    /// Góc trên trái của vùng vẽ và của màn hình, theo pixel thật.
    origin: (i32, i32),
    mon_origin: (i32, i32),
    size: (u32, u32),
    scale: f32,
}

fn screen() -> Screen {
    unsafe {
        let mon = MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY);
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(mon, &mut mi);
        let (mut dx, mut dy) = (96, 96);
        let _ = GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
        let scale = dx as f32 / 96.0;
        let m = mi.rcMonitor;
        let w = (((OPEN_W + MARGIN * 2.0) * scale) as i32).min(m.right - m.left) & !1;
        let h = ((TOP + MAX_OPEN_H + MARGIN) * scale) as i32;
        Screen {
            mon,
            origin: (m.left + (m.right - m.left - w) / 2, m.top),
            mon_origin: (m.left, m.top),
            size: (w as u32, h as u32),
            scale,
        }
    }
}

struct App {
    view: HWND,
    touch: HWND,
    screen: Screen,
    gpu: Gpu,
    cap: Option<Capture>,
    /// Không thử chụp lại trước thời điểm này (sau khi lỗi).
    cap_retry: Instant,
    glass: Glass,
    ui: Model,
    media: Media,
    audio: Option<Audio>,
    on_ac: bool,
    transparency: bool,
    motion: bool,

    w: Spring,
    h: Spring,
    open: Spring,
    liquid: Spring,
    /// 0 đang hiện, 1 đã trượt lên khỏi màn hình.
    hide: Spring,
    /// Nội dung thu gọn hiện tại, nội dung trước đó, và độ chuyển giữa hai cái.
    kind: Compact,
    was: Compact,
    fade: Spring,
    /// Mức âm lượng hoặc độ sáng đang hiện tạm, và lúc tắt.
    hud: Option<(Compact, Instant)>,
    time_up: Option<Instant>,
    drag: Option<Hit>,
    pressed: bool,
    bright_set: Instant,
    /// Mức Windows báo về trong lúc kéo, áp dụng khi đã kéo xong.
    bright_late: Option<(u8, Instant)>,
    wheel: i32,
    /// Lần vẽ lại kế tiếp cho số đếm ngược hoặc thanh tiến độ.
    tick: Option<Instant>,
    /// Có ứng dụng toàn màn hình.
    hidden: bool,
    watch: Option<HWINEVENTHOOK>,
    inside: bool,
    opened: bool,
    close_at: Option<Instant>,
    release_at: Option<Instant>,
    last: Instant,
    animating: bool,
    dirty: bool,

    debug: Option<PathBuf>,
    snap: u32,
    want_snap: bool,
    stats: Vec<(f32, f32)>,
}

impl App {
    fn wants_liquid(&self) -> bool {
        self.transparency && match self.glass {
            Glass::Auto => self.on_ac,
            Glass::Frosted => false,
            Glass::Liquid => true,
        }
    }

    /// Đặt đích mới cho các lò xo theo trạng thái hiện tại.
    fn retarget(&mut self) {
        let (w, h) = self.shape();
        let open = if self.opened { 1.0 } else { 0.0 };
        if self.opened {
            // Bề ngang đi trước, bề dọc theo sau một nhịp: cảm giác chất lỏng.
            self.w.to(w, 0.40, 0.70);
            self.h.to(h, 0.47, 0.74);
            self.open.to(open, 0.42, 1.0);
        } else {
            self.w.to(w, 0.36, 0.80);
            self.h.to(h, 0.31, 0.84);
            self.open.to(open, 0.26, 1.0);
        }
        if !self.motion {
            for s in self.springs() { s.snap(); }
        }
        self.place_touch(w, h);
        self.wake();
    }

    /// Kích thước đích của đảo.
    fn shape(&self) -> (f32, f32) {
        if self.opened { return (OPEN_W, self.ui.open_height()); }
        let grow = if self.inside { SWELL } else { (0.0, 0.0) };
        (self.kind.width() + grow.0, IDLE_H + grow.1)
    }

    fn springs(&mut self) -> [&mut Spring; 6] {
        [&mut self.w, &mut self.h, &mut self.open, &mut self.liquid, &mut self.hide, &mut self.fade]
    }

    /// Trạng thái vừa đổi: chọn lại nội dung thu gọn và kích thước.
    fn sync(&mut self) {
        let kind = if self.time_up.is_some() { Compact::TimeUp }
            else if let Some((k, _)) = self.hud { k }
            else if self.ui.timer != Timer::Off { Compact::Timer }
            else if self.ui.track.as_ref().is_some_and(|t| t.playing) { Compact::Music }
            else { Compact::Clock };
        if kind != self.kind {
            (self.was, self.kind) = (self.kind, kind);
            self.fade = Spring::at(0.0);
            self.fade.to(1.0, 0.30, 1.0);
        }
        self.dirty = true;
        let (w, h) = self.shape();
        if (w, h) != (self.w.target, self.h.target) || self.fade.x < 1.0 { self.retarget(); }
        self.schedule();
    }

    /// Chỉ thức dậy mỗi giây khi có thứ đang chạy trên màn hình.
    fn schedule(&mut self) {
        let now = Instant::now();
        let bar = self.opened && self.ui.track.as_ref().is_some_and(|t| t.playing && t.progress().is_some());
        let half = bar.then(|| now + Duration::from_millis(500));
        self.tick = if self.hidden { None } else { self.ui.timer.next_change(now).into_iter().chain(half).min() };
    }

    fn show_hud(&mut self, k: Compact) {
        if self.opened || self.hidden { self.dirty = true; return; }
        self.hud = Some((k, Instant::now() + HUD_FOR));
        self.sync();
    }

    /// Đổi vị trí chuột sang toạ độ của bảng mở rộng.
    fn local(&self, x: i32, y: i32) -> (f32, f32) {
        let s = self.screen.scale;
        (x as f32 / s, y as f32 / s - TOP)
    }

    fn slide(&mut self, h: Hit, x: f32) {
        let v = self.ui.slider_value(h, x);
        if h == Hit::Volume { self.set_volume(v); } else { self.set_bright((v * 100.0).round() as u8); }
    }

    fn set_volume(&mut self, v: f32) {
        if let Some(a) = &self.audio { a.set(v); self.ui.volume = a.get(); }
        self.dirty = true;
    }

    fn set_bright(&mut self, pct: u8) {
        let pct = pct.clamp(1, 100);
        if self.ui.brightness.is_none_or(|b| b == pct) { return; }
        if system::set_brightness(pct).is_ok() {
            self.ui.brightness = Some(pct);
            self.bright_set = Instant::now();
        }
        self.dirty = true;
    }

    fn press(&mut self, h: Hit) {
        let now = Instant::now();
        match h {
            Hit::Prev => self.media.send(Cmd::Prev),
            Hit::Next => self.media.send(Cmd::Next),
            Hit::Play => self.media.send(Cmd::Toggle),
            Hit::Mute => if let Some(a) = &self.audio { a.toggle_mute(); self.ui.volume = a.get(); },
            Hit::Preset(i) => self.ui.timer = Timer::start(PRESETS[i], now),
            Hit::TimerAdd => self.ui.timer.add(Duration::from_secs(60)),
            Hit::TimerToggle => self.ui.timer.toggle(now),
            Hit::TimerStop => self.ui.timer = Timer::Off,
            Hit::Volume | Hit::Brightness => {}
        }
        self.sync();
    }

    fn set_open(&mut self, open: bool) {
        self.opened = open;
        self.close_at = None;
        self.ui.hot = None;
        self.drag = None;
        if open {
            self.hud = None;
            self.release_at = None;
            self.ensure_capture();
        }
        self.retarget();
        self.sync();
    }

    fn check_fullscreen(&mut self) {
        let full = system::fullscreen_on(self.screen.mon);
        if full == self.hidden { return; }
        self.hidden = full;
        if full {
            self.inside = false;
            self.hud = None;
            self.set_open(false);
            self.hide.to(1.0, 0.34, 1.0);
        } else {
            self.show_windows(SW_SHOWNOACTIVATE);
            self.hide.to(0.0, 0.45, 0.78);
            self.sync();
        }
        if !self.motion { self.hide.snap(); }
        self.wake();
    }

    /// Lên trên cả các cửa sổ "luôn trên cùng" khác.
    fn raise(&self) {
        if self.hidden { return; }
        for h in [self.view, self.touch] {
            unsafe { let _ = SetWindowPos(h, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE); }
        }
    }

    fn show_windows(&self, how: SHOW_WINDOW_CMD) {
        unsafe { let _ = (ShowWindow(self.view, how), ShowWindow(self.touch, how)); }
    }

    /// Theo dõi riêng ứng dụng đang dùng, để biết khi nó chuyển sang toàn màn hình.
    fn follow_foreground(&mut self) {
        unsafe {
            if let Some(h) = self.watch.take() { let _ = UnhookWinEvent(h); }
            let mut pid = 0;
            let tid = GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut pid));
            if tid == 0 { return; }
            let h = SetWinEventHook(EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_LOCATIONCHANGE, None, Some(on_window_event), pid, tid,
                WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS);
            if !h.is_invalid() { self.watch = Some(h); }
        }
    }

    fn wake(&mut self) {
        if !self.animating { self.last = Instant::now(); }
        self.animating = true;
    }

    fn place_touch(&self, w: f32, h: f32) {
        let s = self.screen.scale;
        let (pw, ph) = ((w * s) as i32, (h * s) as i32);
        let x = self.screen.origin.0 + (self.screen.size.0 as i32 - pw) / 2;
        // Kéo lên sát mép màn hình để hất chuột lên trên cùng cũng trúng đảo.
        let top = (TOP * s) as i32;
        unsafe {
            let _ = SetWindowPos(self.touch, Some(HWND_TOPMOST), x, self.screen.origin.1, pw, ph + top, SWP_NOACTIVATE);
        }
    }

    fn ensure_capture(&mut self) {
        if self.cap.is_some() || !self.wants_liquid() || Instant::now() < self.cap_retry { return; }
        // Ẩn khỏi ảnh chụp trước, nếu không đảo sẽ khúc xạ chính nó.
        let hidden = unsafe { SetWindowDisplayAffinity(self.view, WDA_EXCLUDEFROMCAPTURE).is_ok() };
        let (o, m, z) = (self.screen.origin, self.screen.mon_origin, self.screen.size);
        let (l, t) = (o.0 - m.0, o.1 - m.1);
        let area = RECT { left: l, top: t, right: l + z.0 as i32, bottom: t + z.1 as i32 };
        self.cap = if hidden { self.gpu.capture(area).ok() } else { None };
        if self.cap.is_none() {
            self.cap_retry = Instant::now() + Duration::from_secs(2);
            self.show_in_captures();
        }
    }

    fn show_in_captures(&self) {
        unsafe { let _ = SetWindowDisplayAffinity(self.view, WDA_NONE); }
    }

    fn release_capture(&mut self) {
        self.release_at = None;
        if self.cap.take().is_some() {
            self.show_in_captures();
            self.gpu.trim();
        }
    }

    fn poll_capture(&mut self) {
        let Some(cap) = self.cap.as_mut() else { return };
        match self.gpu.poll(cap) {
            Poll::Unchanged => {}
            Poll::Changed => self.dirty |= self.liquid.x > 0.0,
            Poll::Lost => {
                self.cap = None;
                self.cap_retry = Instant::now() + Duration::from_millis(500);
                self.show_in_captures();
                self.wake();
            }
        }
    }

    fn handle(&mut self, e: Ev) -> Result<()> {
        match e {
            Ev::Move(x, y) => {
                let (x, y) = self.local(x, y);
                if let Some(h) = self.drag { self.slide(h, x); return Ok(()); }
                self.close_at = None;
                if !self.inside {
                    self.inside = true;
                    self.release_at = None;
                    // Chuẩn bị ảnh nền ngay lúc rê chuột, để khi bấm không bị khựng.
                    self.ensure_capture();
                    if !self.opened { self.retarget(); }
                }
                let hot = if self.opened { self.ui.hit(x, y).map(|h| (h, false)) } else { None };
                if !self.pressed && hot != self.ui.hot { self.ui.hot = hot; self.dirty = true; }
            }
            Ev::Leave => self.leave(),
            Ev::Down(x, y) => {
                let (x, y) = self.local(x, y);
                self.pressed = true;
                self.ui.hot = if self.opened { self.ui.hit(x, y).map(|h| (h, true)) } else { None };
                if let Some((h @ (Hit::Volume | Hit::Brightness), _)) = self.ui.hot { self.drag = Some(h); self.slide(h, x); }
                self.dirty = true;
            }
            Ev::Up(x, y) => {
                self.pressed = false;
                let (x, y) = self.local(x, y);
                let began = self.ui.hot.take().map(|(h, _)| h);
                let dragged = self.drag.take().is_some();
                let now = if self.opened { self.ui.hit(x, y) } else { None };
                self.dirty = true;
                if dragged {
                } else if !self.opened && self.time_up.take().is_some() {
                    unsafe { let _ = PlaySoundW(None, None, SND_ASYNC); }
                    self.sync();
                } else if let Some(h) = began {
                    // Kéo chuột ra khỏi nút rồi thả thì không tính là bấm.
                    if now == Some(h) { self.press(h); }
                } else {
                    self.set_open(!self.opened);
                }
                self.ui.hot = now.map(|h| (h, false));
                // Đang giữ chuột thì Windows không báo rời, nên tự kiểm tra.
                let (w, h) = self.shape();
                if x < 0.0 || x >= w || y < -TOP || y >= h { self.leave(); }
            }
            Ev::Wheel(d) => {
                self.wheel += d;
                let steps = self.wheel / 40;
                self.wheel -= steps * 40;
                if steps == 0 { return Ok(()); }
                if matches!(self.ui.hot, Some((Hit::Brightness, _))) {
                    let b = self.ui.brightness.unwrap_or(50) as i32;
                    self.set_bright((b + steps * 2).clamp(1, 100) as u8);
                } else if let Some((v, _)) = self.ui.volume {
                    self.set_volume(v + steps as f32 * 0.01);
                    self.show_hud(Compact::Volume);
                }
            }
            Ev::Volume { ours } => {
                let new = self.audio.as_ref().and_then(|a| a.get());
                let changed = new != self.ui.volume;
                self.ui.volume = new;
                if changed && !ours { self.show_hud(Compact::Volume); }
            }
            Ev::Device => {
                if let Some(a) = &mut self.audio { a.rebind(); self.ui.volume = a.get(); }
                self.sync();
            }
            Ev::Brightness(v) => {
                let old = self.ui.brightness;
                // Đang kéo thì số của mình mới hơn số Windows báo về.
                let settle = self.bright_set + Duration::from_millis(800);
                if Instant::now() < settle { self.bright_late = Some((v, settle)); return Ok(()); }
                self.ui.brightness = Some(v);
                // Cảm biến ánh sáng đổi từng chút một: không làm phiền.
                if old.is_some_and(|o| o.abs_diff(v) >= 4) { self.show_hud(Compact::Brightness); } else { self.sync(); }
            }
            Ev::Media => { self.ui.track = self.media.track(); self.sync(); }
            Ev::Foreground => { self.follow_foreground(); self.check_fullscreen(); self.raise(); }
            Ev::Resized => self.check_fullscreen(),
            Ev::Menu => self.menu(),
            Ev::Clock => {
                self.refresh();
                self.raise();
            }
            Ev::Power => { self.refresh(); self.glass_changed(); }
            Ev::Theme => { (self.transparency, self.motion) = preferences(); self.glass_changed(); }
            Ev::Display => {
                // Cả hai cửa sổ đều nhận tin này, và nó cũng đến khi không có gì đổi.
                let s = screen();
                let old = &self.screen;
                if (s.mon, s.origin, s.size, s.scale) != (old.mon, old.origin, old.size, old.scale) { self.rebuild()?; }
            }
            Ev::Test(n) => if self.debug.is_some() {
                match n {
                    0 => self.rebuild()?,
                    // Hẹn giờ n giây.
                    _ => {
                        let total = Duration::from_secs(n as u64);
                        self.ui.timer = Timer::Running { end: Instant::now() + total, total };
                        self.sync();
                    }
                }
            },
            Ev::Snap => if self.debug.is_some() { self.want_snap = true; self.dirty = true; },
        }
        Ok(())
    }

    fn leave(&mut self) {
        self.inside = false;
        self.ui.hot = None;
        self.dirty = true;
        if self.opened { self.close_at = Some(Instant::now() + CLOSE_AFTER); } else { self.retarget(); }
    }

    fn glass_changed(&mut self) {
        if !self.wants_liquid() { self.release_capture(); } else if self.opened { self.ensure_capture(); }
        self.wake();
    }

    fn refresh(&mut self) {
        let (time, date, battery, ac, next) = read_status();
        self.on_ac = ac;
        if (&time, &date, battery) != (&self.ui.time, &self.ui.date, self.ui.battery) {
            (self.ui.time, self.ui.date, self.ui.battery) = (time, date, battery);
            self.dirty = true;
        }
        unsafe { SetTimer(Some(self.touch), TIMER_CLOCK, next, None); }
    }

    /// Đổi độ phân giải, DPI hoặc mất card đồ hoạ: dựng lại phần vẽ.
    fn rebuild(&mut self) -> Result<()> {
        // Ngay sau khi cập nhật driver, card đồ hoạ có thể chưa sẵn sàng: thử lại vài lần.
        for _ in 0..20 {
            if self.try_rebuild().is_ok() { return Ok(()); }
            std::thread::sleep(Duration::from_millis(500));
        }
        self.try_rebuild()
    }

    fn try_rebuild(&mut self) -> Result<()> {
        self.release_capture();
        self.screen = screen();
        let s = &self.screen;
        unsafe {
            let _ = SetWindowPos(self.view, Some(HWND_TOPMOST), s.origin.0, s.origin.1, s.size.0 as i32, s.size.1 as i32, SWP_NOACTIVATE);
        }
        // Một cửa sổ chỉ gắn được một cây hình ảnh, nên thay cửa sổ hiển thị luôn.
        let view = create_view(s, !self.hidden)?;
        match Gpu::new(view, s.mon, s.size) {
            Ok(gpu) => self.gpu = gpu,
            Err(e) => {
                unsafe { let _ = DestroyWindow(view); }
                return Err(e);
            }
        }
        unsafe { let _ = DestroyWindow(std::mem::replace(&mut self.view, view)); }
        self.retarget();
        Ok(())
    }

    fn menu(&mut self) {
        unsafe {
            let Ok(m) = CreatePopupMenu() else { return };
            let check = |g| if self.glass == g { MF_CHECKED } else { MF_UNCHECKED };
            let _ = AppendMenuW(m, check(Glass::Auto), 1, w!("Kính tự động (lỏng khi cắm sạc)"));
            let _ = AppendMenuW(m, check(Glass::Liquid), 2, w!("Luôn dùng kính lỏng"));
            let _ = AppendMenuW(m, check(Glass::Frosted), 3, w!("Chỉ dùng kính mờ"));
            let _ = AppendMenuW(m, MF_SEPARATOR, 0, PCWSTR::null());
            let _ = AppendMenuW(m, MF_STRING, 9, w!("Thoát"));
            let mut p = POINT::default();
            let _ = GetCursorPos(&mut p);
            let _ = SetForegroundWindow(self.touch);
            let pick = TrackPopupMenu(m, TPM_RETURNCMD | TPM_NONOTIFY, p.x, p.y, None, self.touch, None);
            let _ = DestroyMenu(m);
            match pick.0 {
                1 => self.glass = Glass::Auto,
                2 => self.glass = Glass::Liquid,
                3 => self.glass = Glass::Frosted,
                9 => PostQuitMessage(0),
                _ => return,
            }
        }
        self.glass_changed();
    }

    fn deadlines(&mut self) {
        let now = Instant::now();
        if self.close_at.is_some_and(|t| now >= t) {
            self.set_open(false);
        }
        if self.hud.is_some_and(|(_, t)| now >= t) {
            // Còn đang rê chuột thì giữ kích thước phồng, chỉ đổi nội dung.
            self.hud = None;
            self.sync();
        }
        if self.time_up.is_some_and(|t| now >= t) { self.time_up = None; self.sync(); }
        if self.ui.timer.running() && self.ui.timer.left(now).is_some_and(|l| l.is_zero()) {
            self.ui.timer = Timer::Off;
            self.time_up = Some(now + TIME_UP_FOR);
            unsafe { let _ = PlaySoundW(w!("Notification.Looping.Alarm"), None, SND_ALIAS | SND_ASYNC); }
            self.set_open(false);
        }
        if let Some((v, _)) = self.bright_late.filter(|b| now >= b.1) {
            (self.bright_late, self.ui.brightness, self.dirty) = (None, Some(v), true);
        }
        if self.tick.is_some_and(|t| now >= t) { self.dirty = true; self.schedule(); }
        if self.release_at.is_some_and(|t| now >= t) { self.release_capture(); }
    }

    /// Chờ bao lâu trước lần kiểm tra kế tiếp khi không có chuyển động.
    fn idle_wait(&self) -> u32 {
        let mut ms = INFINITE;
        if self.cap.is_some() && self.opened { ms = 16; }
        let end = match self.ui.timer { Timer::Running { end, .. } => Some(end), _ => None };
        for t in [self.close_at, self.release_at, self.hud.map(|h| h.1), self.time_up, self.tick, self.bright_late.map(|b| b.1), end].into_iter().flatten() {
            ms = ms.min(t.saturating_duration_since(Instant::now()).as_millis() as u32 + 1);
        }
        ms
    }

    fn frame(&mut self) -> Result<()> {
        let start = Instant::now();
        let real = (start - self.last).as_secs_f32();
        self.last = start;
        self.poll_capture();
        if self.animating {
            let dt = real.min(1.0 / 30.0);
            // Chỉ chuyển sang kính lỏng khi đã có ảnh nền không chứa chính đảo.
            let ready = self.opened && self.wants_liquid() && self.cap.as_ref().is_some_and(|c| c.frames > 0);
            self.liquid.to(if ready { 1.0 } else { 0.0 }, if ready { 0.22 } else { 0.30 }, 1.0);
            for s in self.springs() { s.step(dt); }
            let still = self.w.settled(0.05) && self.h.settled(0.05) && [self.open, self.liquid, self.hide, self.fade].iter().all(|s| s.settled(0.002));
            if still {
                for s in self.springs() { s.snap(); }
                self.animating = false;
                if self.hidden { self.show_windows(SW_HIDE); }
                if !self.opened && !self.inside && self.cap.is_some() {
                    self.release_at = Some(Instant::now() + KEEP_CAPTURE);
                }
            }
            self.dirty = true;
        }
        if std::mem::take(&mut self.dirty) { self.render()?; }

        if self.debug.is_some() {
            self.stats.push((real * 1000.0, start.elapsed().as_secs_f32() * 1000.0));
            if !self.animating { self.write_stats(); }
        }
        Ok(())
    }

    fn render(&mut self) -> Result<()> {
        let s = self.screen.scale;
        let (w, h) = (self.w.x.max(20.0) * s, self.h.x.max(20.0) * s);
        let open = self.open.x.clamp(0.0, 1.0);
        let p = Params {
            canvas: [self.screen.size.0 as f32, self.screen.size.1 as f32],
            center: [self.screen.size.0 as f32 / 2.0, TOP * s + h / 2.0 - self.hide.x * (TOP * s + h + 30.0 * s)],
            half: [w / 2.0, h / 2.0],
            radius: (h / 2.0).min(OPEN_RADIUS * s),
            liquid: if self.cap.is_some() { smooth(0.0, 1.0, self.liquid.x) } else { 0.0 },
            scale: s,
            frost_tint: if self.transparency { 0.58 } else { 0.94 },
            open,
            pad: 0.0,
        };
        let shot = match &self.debug {
            Some(dir) if std::mem::take(&mut self.want_snap) => {
                self.snap += 1;
                Some(dir.join(format!("snap{:02}.bmp", self.snap)))
            }
            _ => None,
        };
        self.gpu.set_art(self.ui.track.as_ref().and_then(|t| t.art.as_ref()));
        let (ui, kind, was, fade) = (&self.ui, self.kind, self.was, self.fade.x.clamp(0.0, 1.0));
        let drawn = self.gpu.draw(&p, self.cap.as_ref(), shot.as_deref(), |g| {
            let compact = 1.0 - smooth(0.0, 0.35, open);
            g.from_left();
            if kind != was { ui.draw_compact(g, was, w / s, h / s, compact * (1.0 - fade * 2.0)); }
            ui.draw_compact(g, kind, w / s, h / s, compact * (fade * 2.0 - 1.0).max(if kind == was { 1.0 } else { 0.0 }));
            // Phóng nhẹ vào vị trí để nội dung như nổi lên từ trong kính.
            g.centred(OPEN_W, 0.94 + 0.06 * smooth(0.45, 0.95, open));
            ui.draw_open(g, open);
        });
        match drawn {
            Ok(()) => Ok(()),
            // Card đồ hoạ bị reset (cập nhật driver, ngủ dậy): dựng lại một lần.
            Err(_) => self.rebuild(),
        }
    }

    fn write_stats(&mut self) {
        let Some(dir) = &self.debug else { return };
        // Khung đầu tính cả thời gian ngủ nên bỏ qua.
        let mut gaps: Vec<f32> = self.stats.iter().skip(1).map(|s| s.0).collect();
        let mut work: Vec<f32> = self.stats.iter().map(|s| s.1).collect();
        self.stats.clear();
        if gaps.len() < 20 { return; }
        gaps.sort_by(f32::total_cmp);
        work.sort_by(f32::total_cmp);
        let at = |v: &[f32], q: f32| v[((v.len() - 1) as f32 * q) as usize];
        let mut line = String::new();
        let _ = writeln!(line, "opened={} frames={} gap_ms p50={:.2} p99={:.2} max={:.2} | work_ms p50={:.2} p99={:.2} max={:.2}",
            self.opened, gaps.len() + 1, at(&gaps, 0.5), at(&gaps, 0.99), at(&gaps, 1.0), at(&work, 0.5), at(&work, 0.99), at(&work, 1.0));
        use std::io::Write;
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("frames.txt")) {
            let _ = f.write_all(line.as_bytes());
        }
    }
}

/// (hiệu ứng trong suốt, hiệu ứng chuyển động) theo Cài đặt Windows.
fn preferences() -> (bool, bool) {
    unsafe {
        let (mut v, mut n) = (1u32, 4u32);
        let _ = RegGetValueW(HKEY_CURRENT_USER, w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("EnableTransparency"), RRF_RT_REG_DWORD, None, Some((&raw mut v).cast()), Some(&mut n));
        let mut anim = BOOL(1);
        let _ = SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, Some((&raw mut anim).cast()), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0));
        (v != 0, anim.as_bool())
    }
}

/// (giờ, ngày, pin, có đang cắm điện, số mili giây tới phút kế tiếp)
fn read_status() -> (String, String, Option<(u8, bool)>, bool, u32) {
    let t = unsafe { GetLocalTime() };
    let day = ["Chủ Nhật", "Thứ Hai", "Thứ Ba", "Thứ Tư", "Thứ Năm", "Thứ Sáu", "Thứ Bảy"][t.wDayOfWeek as usize % 7];
    let mut ps = SYSTEM_POWER_STATUS::default();
    let known = unsafe { GetSystemPowerStatus(&mut ps).is_ok() };
    let ac = !known || ps.ACLineStatus != 0;
    let has_battery = known && ps.BatteryFlag & 128 == 0 && ps.BatteryLifePercent <= 100;
    (
        format!("{:02}:{:02}", t.wHour, t.wMinute),
        format!("{day}, {} tháng {}", t.wDay, t.wMonth),
        has_battery.then_some((ps.BatteryLifePercent, ac)),
        ac,
        60_050 - (t.wSecond as u32 * 1000 + t.wMilliseconds as u32).min(59_999),
    )
}

fn create_window(ex: WINDOW_EX_STYLE, (x, y): (i32, i32), (w, h): (i32, i32)) -> Result<HWND> {
    unsafe {
        let ex = ex | WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
        let inst = GetModuleHandleW(None)?;
        CreateWindowExW(ex, w!("DynamicWindowsIsland"), w!("DynamicWindows"), WS_POPUP, x, y, w, h, None, None, Some(inst.into()), None)
    }
}

fn create_view(s: &Screen, show: bool) -> Result<HWND> {
    let v = create_window(WS_EX_LAYERED | WS_EX_TRANSPARENT, s.origin, (s.size.0 as i32, s.size.1 as i32))?;
    if show { unsafe { let _ = ShowWindow(v, SW_SHOWNOACTIVATE); } }
    Ok(v)
}

fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let debug = match args.next().as_deref() {
        Some("--debug") => args.next().map(PathBuf::from),
        _ => None,
    };
    unsafe {
        // Chỉ cho một đảo chạy.
        let _one = CreateMutexW(None, true, w!("DynamicWindowsIsland.One"))?;
        if GetLastError() == ERROR_ALREADY_EXISTS { return Ok(()); }
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2)?;
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let _queue = gpu::dispatcher_queue()?;
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: GetModuleHandleW(None)?.into(),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            lpszClassName: w!("DynamicWindowsIsland"),
            ..Default::default()
        });
        let screen = screen();
        let view = create_view(&screen, true)?;
        let touch = create_window(WINDOW_EX_STYLE(0), screen.origin, (1, 1))?;
        let gpu = Gpu::new(view, screen.mon, screen.size)?;
        let (time, date, battery, on_ac, _) = read_status();
        let audio = Audio::new(touch, WM_VOLUME, WM_DEVICE).ok();
        let ui = Model {
            time, date, battery, track: None, volume: audio.as_ref().and_then(|a| a.get()), brightness: None,
            timer: Timer::Off, hot: None,
        };
        let media = Media::start(touch, WM_MEDIA);
        // Windows báo ngay mức hiện tại sau khi đăng ký; máy bàn thì không báo gì.
        let _bright = RegisterPowerSettingNotification(HANDLE(touch.0), &GUID_VIDEO_CURRENT_MONITOR_BRIGHTNESS, DEVICE_NOTIFY_WINDOW_HANDLE);
        SetWinEventHook(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND, None, Some(on_window_event), 0, 0,
            WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS);
        let (transparency, motion) = preferences();
        let now = Instant::now();
        let mut app = App {
            view, touch, screen, gpu, cap: None, cap_retry: now, glass: Glass::Auto, ui, media, audio, on_ac, transparency, motion,
            w: Spring::at(IDLE_H), h: Spring::at(IDLE_H), open: Spring::at(0.0), liquid: Spring::at(0.0),
            hide: Spring::at(0.0), kind: Compact::Clock, was: Compact::Clock, fade: Spring::at(1.0), hud: None, time_up: None,
            drag: None, pressed: false, bright_set: now - Duration::from_secs(5), bright_late: None, wheel: 0, tick: None, hidden: false, watch: None,
            inside: false, opened: false, close_at: None, release_at: None, last: now, animating: false, dirty: true,
            debug, snap: 0, want_snap: false, stats: Vec::new(),
        };
        app.refresh();
        app.retarget();
        let _ = ShowWindow(touch, SW_SHOWNOACTIVATE);
        push(Ev::Foreground);

        loop {
            let mut m = MSG::default();
            while PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() {
                if m.message == WM_QUIT { return Ok(()); }
                let _ = TranslateMessage(&m);
                DispatchMessageW(&m);
            }
            while let Some(e) = EVENTS.with_borrow_mut(|q| q.pop_front()) { app.handle(e)?; }
            app.deadlines();

            if app.animating || (app.dirty && !app.hidden) {
                // Đợi màn hình sẵn sàng nhận khung mới, hoặc có sự kiện.
                let r = MsgWaitForMultipleObjectsEx(Some(&[app.gpu.waitable]), 100, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
                if r != WAIT_EVENT(WAIT_OBJECT_0.0 + 1) { app.frame()?; }
            } else {
                MsgWaitForMultipleObjectsEx(None, app.idle_wait(), QS_ALLINPUT, MWMO_INPUTAVAILABLE);
                app.poll_capture();
            }
        }
    }
}
