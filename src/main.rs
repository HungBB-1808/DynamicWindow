//! Đảo động cho Windows 11.
//!
//! Hai cửa sổ: `view` chỉ để hiển thị (chuột đi xuyên qua), `touch` vô hình và khớp
//! viên thuốc để nhận chuột. Khi đứng yên, vòng lặp ngủ hẳn, không vẽ gì.
#![windows_subsystem = "windows"]

// Đứng đầu vì các phần sau dùng macro của nó.
#[macro_use]
mod words;

mod answer;
mod apps;
mod bloom;
mod blue;
mod capture;
mod chat;
mod config;
mod dock;
mod face;
mod glass;
mod gpu;
mod helper;
mod icons;
mod keys;
mod lang;
mod launcher;
mod log;
mod logo;
mod mail;
mod media;
mod jump;
mod menu;
mod options;
mod notes;
mod origin;
mod own;
mod popup;
mod power;
mod preview;
mod quick;
mod reply;
mod settings;
mod setup;
mod share;
mod shelf;
mod spring;
mod strip;
mod system;
mod taskbar;
mod timer;
mod tray;
mod ui;
mod update;
mod wifi;

use capture::Capture;
use config::{Align, Config, Dock as Bar, Glass, MAX_GAP};
use dock::{Dock, Spot};
use gpu::{smooth, Gpu, Params, Surface};
use icons::Icons;
use media::{Cmd, Media};
use spring::Spring;
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::fmt::Write as _;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};
use system::Audio;
use settings::{Action, Facts};
use taskbar::Taskbar;
use timer::Timer;
use tray::Tray;
use ui::{Compact, Hit, Model, MAX_OPEN_H, DROP_H, DROP_W, OPEN_W, PRESETS};
use windows::core::{w, Result, BOOL, HSTRING, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Media::Audio::{PlaySoundW, SND_ALIAS, SND_ASYNC};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED, COINIT_MULTITHREADED};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Ole::OleInitialize;
use windows::Win32::System::Power::*;
use windows::Win32::System::Registry::*;
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::SystemServices::GUID_VIDEO_CURRENT_MONITOR_BRIGHTNESS;
use windows::Win32::System::Threading::{CreateMutexW, GetCurrentThread, SetThreadPriority, WaitForSingleObject, INFINITE, THREAD_PRIORITY_ABOVE_NORMAL};
use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::*;

// Kích thước theo đơn vị 96 DPI.
const IDLE_H: f32 = 34.0;
/// Phần phồng thêm khi rê chuột tới.
const SWELL: (f32, f32) = (12.0, 4.0);
/// Cách mép trái hoặc phải màn hình khi đảo không nằm giữa.
const SIDE: f32 = 14.0;
const OPEN_RADIUS: f32 = 38.0;
const MARGIN: f32 = 44.0;

/// Rời chuột bao lâu thì đảo tự thu lại.
const CLOSE_AFTER: Duration = Duration::from_millis(650);
/// Lâu hơn khi đang chọn người nhận, vì đóng nhầm thì phải làm lại.
const CLOSE_CHOICE: Duration = Duration::from_millis(1800);
/// Taskbar thật hiện lại bao lâu khi được gọi tạm.
const PEEK_FOR: Duration = Duration::from_secs(20);
/// Giữ sẵn ảnh nền bao lâu sau khi thu gọn.
const KEEP_CAPTURE: Duration = Duration::from_millis(1500);

/// Thời gian hiện mức âm lượng, độ sáng sau lần đổi cuối.
const HUD_FOR: Duration = Duration::from_millis(1600);
const TIME_UP_FOR: Duration = Duration::from_secs(30);
/// Sau khi tạm dừng nhạc, giọt nước giữ nút phát bao lâu rồi mới hiện giờ.
const RESUME_FOR: Duration = Duration::from_secs(120);
/// Kéo bao xa thì đảo thành giọt nước hoàn toàn.
const PULL: f32 = 46.0;

// Hai tin nhắn thử nghiệm, chỉ có tác dụng khi chạy với --debug.
const WM_SNAP: u32 = WM_APP + 1;
const WM_TEST: u32 = WM_APP + 2;
const WM_MEDIA: u32 = WM_APP + 3;
const WM_VOLUME: u32 = WM_APP + 4;
const WM_DEVICE: u32 = WM_APP + 5;
const WM_TRAY: u32 = WM_APP + 6;
const WM_SETTINGS: u32 = WM_APP + 7;
/// Có trả lời từ tiến trình phụ; chỉ để đánh thức vòng lặp.
const WM_CHAT: u32 = WM_APP + 8;
const WM_UPDATE: u32 = WM_APP + 60;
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
    Settings,
    TrayLost,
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

// Tên cửa sổ, cũng là khoá để chỉ một bản chạy. Bản thử nghiệm dùng tên riêng.
const REAL_NAME: PCWSTR = w!("DynamicWindows");
const TEST_NAME: PCWSTR = w!("DynamicWindows.Test");
thread_local!(static NAME: Cell<PCWSTR> = const { Cell::new(REAL_NAME) });
thread_local!(static TRAY_LOST: Cell<u32> = const { Cell::new(u32::MAX) });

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
        WM_TRAY => match lp.0 as u32 {
            WM_LBUTTONUP => push(Ev::Settings),
            WM_RBUTTONUP => push(Ev::Menu),
            _ => {}
        },
        WM_SETTINGS => push(Ev::Settings),
        _ if msg == TRAY_LOST.get() => push(Ev::TrayLost),
        WM_CLOSE => PostQuitMessage(0),
        _ => return DefWindowProcW(hwnd, msg, wp, lp),
    }
    LRESULT(0)
}

unsafe extern "system" fn on_window_event(_: HWINEVENTHOOK, event: u32, hwnd: HWND, object: i32, _: i32, _: u32, _: u32) {
    if event == EVENT_SYSTEM_FOREGROUND {
        bloom::seen(hwnd);
        push(Ev::Foreground);
    } else if event == EVENT_SYSTEM_MINIMIZESTART {
        dock::leaving(hwnd);
    } else if object == OBJID_WINDOW.0 && hwnd == GetForegroundWindow() {
        bloom::seen(hwnd);
        push(Ev::Resized);
    }
}

struct Screen {
    mon: HMONITOR,
    /// Góc trên trái của vùng vẽ và của màn hình, theo pixel thật.
    origin: (i32, i32),
    mon_origin: (i32, i32),
    size: (u32, u32),
    scale: f32,
    align: Align,
    /// Từ mép neo của vùng vẽ tới mép đảo (pixel), khi đảo nằm lệch.
    side: f32,
}

impl Screen {
    fn same(&self, o: &Self) -> bool {
        (self.mon, self.origin, self.size, self.scale, self.align) == (o.mon, o.origin, o.size, o.scale, o.align)
    }

    /// Mép trái của đảo rộng `w` pixel, tính trong vùng vẽ.
    fn left(&self, w: f32) -> f32 {
        let full = self.size.0 as f32;
        match self.align {
            Align::Left => self.side,
            Align::Center => (full - w) / 2.0,
            Align::Right => full - self.side - w,
        }
    }
}

fn screen(cfg: &Config) -> Screen {
    let list = system::monitors();
    // Màn hình đã chọn bị rút ra thì tạm về màn hình chính.
    let mon = list.iter().find(|m| !cfg.monitor.is_empty() && m.0 == cfg.monitor).or(list.first()).map(|m| m.2);
    unsafe {
        let mon = mon.unwrap_or_else(|| MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY));
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(mon, &mut mi);
        let (mut dx, mut dy) = (96, 96);
        let _ = GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
        let scale = dx as f32 / 96.0 * cfg.size as f32 / 100.0;
        let m = mi.rcMonitor;
        // Vùng vẽ không được lấn sang màn hình bên cạnh, nên phía neo chỉ chừa đúng SIDE.
        let pads = if cfg.align == Align::Center { MARGIN * 2.0 } else { MARGIN + SIDE };
        let w = (((OPEN_W + pads) * scale) as i32).min(m.right - m.left) & !1;
        let h = (((MAX_GAP as f32 + MAX_OPEN_H + MARGIN) * scale) as i32).min(m.bottom - m.top);
        let x = match cfg.align {
            Align::Left => m.left,
            Align::Center => m.left + (m.right - m.left - w) / 2,
            Align::Right => m.right - w,
        };
        Screen { mon, origin: (x, m.top), mon_origin: (m.left, m.top), size: (w as u32, h as u32), scale, align: cfg.align, side: SIDE * scale }
    }
}

/// Đang giữ chuột trên đảo thu gọn hoặc giọt nước.
struct Pull {
    y: i32,
    /// Hình dạng lúc bắt đầu kéo, và hiện tại: 0 viên thuốc, 1 giọt nước.
    from: f32,
    at: f32,
    moved: bool,
}

struct App {
    share: share::Share,
    /// None khi người dùng tắt mục tin nhắn.
    inbox: Option<mail::Inbox>,
    /// Chỗ vừa nhấn chuột, theo toạ độ của bảng.
    press_at: (f32, f32),
    view: HWND,
    touch: HWND,
    screen: Screen,
    /// Thanh ứng dụng, và taskbar thật đang được cất đi. Thanh phải huỷ trước.
    dock: Option<Dock>,
    /// Nhận biểu tượng của các ứng dụng chạy ngầm; còn sống khi thanh được dựng lại.
    icons: Option<Rc<Icons>>,
    taskbar: Option<Taskbar>,
    peek_until: Option<Instant>,
    /// Menu chuột phải đang mở, và có phải của thanh ứng dụng không.
    menu: Option<(menu::Menu, bool)>,
    /// Có được phép ẩn taskbar thật không: bản thử nghiệm thì không, trừ khi yêu cầu.
    may_hide: bool,
    /// Mặt vẽ phải bị huỷ trước thiết bị đã tạo ra nó.
    surface: Surface,
    gpu: Gpu,
    cfg: Config,
    dir: PathBuf,
    settings: Option<settings::Window>,
    facts: Facts,
    tray: Tray,
    /// Đang canh bản mới, và số của bản mới nếu có.
    update: Option<update::Update>,
    fresh: Option<String>,
    cap: Option<Capture>,
    /// Không thử chụp lại trước thời điểm này (sau khi lỗi).
    cap_retry: Instant,
    ui: Model,
    /// None khi người dùng tắt mục nhạc.
    media: Option<Media>,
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
    drop: Spring,
    pull: Option<Pull>,
    resume_until: Option<Instant>,
    /// Mức âm lượng hoặc độ sáng đang hiện tạm, và lúc tắt.
    hud: Option<(Compact, Instant)>,
    time_up: Option<Instant>,
    drag: Option<Hit>,
    pressed: bool,
    /// Độ sáng Windows báo gần nhất, kể cả khi mục này đang tắt.
    bright: Option<u8>,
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
    /// Chỗ con trỏ đứng yên lúc thẻ báo tin bung ra.
    still: Option<(i32, i32)>,
    opened: bool,
    /// Đã mở bảng từ lần dọn bộ nhớ đồ hoạ trước.
    used: bool,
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
        self.transparency && match self.cfg.glass {
            Glass::Auto => self.on_ac,
            Glass::Frosted => false,
            Glass::Liquid => true,
        }
    }

    /// Đặt đích mới cho các lò xo theo trạng thái hiện tại.
    fn retarget(&mut self) {
        let (w, h) = self.shape();
        let open = if self.opened { 1.0 } else { 0.0 };
        self.drop.to(if self.dropped() { 1.0 } else { 0.0 }, 0.42, 0.72);
        if self.opened {
            self.used = true;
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
        self.resting(self.dropped())
    }

    /// Kích thước khi không mở: viên thuốc hoặc giọt nước.
    fn resting(&self, drop: bool) -> (f32, f32) {
        if drop { return if self.inside { (DROP_W + 8.0, DROP_H + 4.0) } else { (DROP_W, DROP_H) }; }
        let grow = if self.inside { SWELL } else { (0.0, 0.0) };
        (self.ui.compact_width(self.kind) + grow.0, IDLE_H + grow.1)
    }

    /// Giọt nước chỉ tự nở lại thành đảo khi hết giờ hoặc có lời nhắn, để không bị bỏ lỡ.
    fn dropped(&self) -> bool { self.cfg.droplet && self.cfg.dropped && !self.opened && self.time_up.is_none() && !matches!(self.hud, Some((Compact::Note, _))) }

    fn springs(&mut self) -> [&mut Spring; 7] {
        [&mut self.drop, &mut self.w, &mut self.h, &mut self.open, &mut self.liquid, &mut self.hide, &mut self.fade]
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

    /// Khoảng cách từ mép trên màn hình tới đảo.
    fn top(&self) -> f32 { if self.dropped() { 0.0 } else { self.cfg.gap as f32 } }

    /// Đổi vị trí chuột sang toạ độ của bảng mở rộng.
    fn local(&self, x: i32, y: i32) -> (f32, f32) {
        let s = self.screen.scale;
        (x as f32 / s, y as f32 / s - self.top())
    }

    /// Đảo bám theo chuột trong lúc kéo.
    fn pull_to(&mut self, y: i32) {
        let k = self.screen.scale;
        let Some(p) = &mut self.pull else { return };
        let up = (p.y - y) as f32 / k;
        if !p.moved && up.abs() < 5.0 { return; }
        p.moved = true;
        p.at = (p.from + up / PULL).clamp(0.0, 1.0);
        let at = p.at;
        let (a, b) = (self.resting(false), self.resting(true));
        self.drop.to(at, 0.14, 0.9);
        self.w.to(a.0 + (b.0 - a.0) * at, 0.14, 0.9);
        self.h.to(a.1 + (b.1 - a.1) * at, 0.14, 0.9);
        self.wake();
    }

    fn save(&self) {
        if let Err(e) = self.cfg.save(&self.dir) { log::line(&format!("Không lưu được cài đặt: {e}")); }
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

    fn media_cmd(&self, c: Cmd) {
        if let Some(m) = &self.media { m.send(c); }
    }

    fn press(&mut self, h: Hit) {
        let now = Instant::now();
        match h {
            Hit::Prev => self.media_cmd(Cmd::Prev),
            Hit::Next => self.media_cmd(Cmd::Next),
            Hit::Play => self.media_cmd(Cmd::Toggle),
            Hit::Mute => if let Some(a) = &self.audio { a.toggle_mute(); self.ui.volume = a.get(); },
            Hit::Preset(i) => self.ui.timer = Timer::start(PRESETS[i], now),
            Hit::TimerAdd => self.ui.timer.add(Duration::from_secs(60)),
            Hit::TimerToggle => self.ui.timer.toggle(now),
            Hit::TimerStop => self.ui.timer = Timer::Off,
            Hit::Volume | Hit::Brightness => {}
            Hit::Cell(i) => self.choose(i),
            Hit::Item(_) | Hit::All => self.offer_stored(h),
            Hit::Mail => self.open_mail(),
            Hit::Letter(i) => self.show_mail(i),
            Hit::Answer(i) => self.start_reply(i),
            Hit::Fold(i) => self.ui.spread = if self.ui.spread == Some(i) { None } else { Some(i) },
            Hit::Clear => self.clear_mail(),
            Hit::Post => reply::submit(),
        }
        self.sync();
    }

    fn set_open(&mut self, open: bool) { self.set_panel(open, false); }

    /// `banner`: chỉ mở thẻ báo tin thay cho cả bảng.
    fn set_panel(&mut self, open: bool, banner: bool) {
        self.opened = open;
        self.close_at = None;
        if self.ui.strip.is_some() { self.strip_closed(); }
        // Đang đóng thì giữ hàng biểu tượng tới khi đảo thu xong, để nó mờ đi chứ không biến mất.
        if open { (self.ui.strip, self.ui.mail_open, self.ui.banner, self.ui.wide, self.ui.spread) = (None, false, banner, false, None); }
        self.ui.hot = None;
        self.drag = None;
        if open {
            self.hud = None;
            self.release_at = None;
            self.ensure_capture();
        } else { self.banner(); }
        self.retarget();
        self.sync();
    }

    fn check_fullscreen(&mut self) {
        let full = system::fullscreen_on(self.screen.mon);
        if let Some(d) = &mut self.dock { d.yield_to(full, self.peek_until.is_some()); }
        let full = full && self.cfg.fullscreen;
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
            self.keep_mail();
            self.banner();
            self.sync();
        }
        if !self.motion { self.hide.snap(); }
        self.wake();
    }

    /// Lên trên cả các cửa sổ "luôn trên cùng" khác.
    fn raise(&self) {
        if let Some(d) = &self.dock { d.raise(); }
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
        // Đang kéo thì để yên cửa sổ nhận chuột, nếu không toạ độ sẽ nhảy.
        if self.pull.as_ref().is_some_and(|p| p.moved) { return; }
        let s = self.screen.scale;
        let (pw, ph) = ((w * s) as i32, (h * s) as i32);
        let x = self.screen.origin.0 + self.screen.left(pw as f32) as i32;
        // Kéo lên sát mép màn hình để hất chuột lên trên cùng cũng trúng đảo.
        let top = (self.top() * s) as i32;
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
        let had = self.cap.take().is_some();
        if had { self.show_in_captures(); }
        // Bảng vừa đóng để lại chữ và hình đã phóng trong bộ nhớ đồ hoạ.
        if had || std::mem::take(&mut self.used) { self.gpu.trim(); }
    }

    fn poll_capture(&mut self) {
        if self.cap.as_ref().is_some_and(|c| self.gpu.poll(c)) { self.dirty |= self.liquid.x > 0.0; }
    }

    fn handle(&mut self, e: Ev) -> Result<()> {
        match e {
            Ev::Move(x, y) => {
                if self.pull.is_some() { self.pull_to(y); if self.inside { return Ok(()); } }
                if self.opened && self.ui.banner && !self.inside {
                    let mut p = POINT::default();
                    unsafe { let _ = GetCursorPos(&mut p); }
                    if self.still == Some((p.x, p.y)) { return Ok(()); }
                }
                let (x, y) = self.local(x, y);
                if let Some(h) = self.drag { self.slide(h, x); return Ok(()); }
                if let (true, Some((h @ (Hit::Item(_) | Hit::All), _))) = (self.pressed, self.ui.hot) {
                    if (x - self.press_at.0).hypot(y - self.press_at.1) > 6.0 { return self.lift_out(h); }
                }
                self.close_at = None;
                if !self.inside {
                    self.inside = true;
                    self.release_at = None;
                    // Chuẩn bị ảnh nền ngay lúc rê chuột, để khi bấm không bị khựng.
                    self.ensure_capture();
                    if self.opened && self.ui.banner { self.ui.wide = self.ui.mail.first().is_some_and(|m| m.answer); self.retarget(); }
                    if !self.opened { self.retarget(); }
                }
                if self.opened { self.point(Some((x, y))); }
                let hot = if self.opened { self.ui.hit(x, y).map(|h| (h, false)) } else { None };
                if !self.pressed && hot != self.ui.hot { self.ui.hot = hot; self.dirty = true; }
            }
            Ev::Leave => self.leave(),
            Ev::Down(x, y) => {
                if !self.opened && self.cfg.droplet && self.time_up.is_none() {
                    let from = if self.dropped() { 1.0 } else { 0.0 };
                    self.pull = Some(Pull { y, from, at: from, moved: false });
                }
                let (x, y) = self.local(x, y);
                self.pressed = true;
                self.press_at = (x, y);
                self.ui.hot = if self.opened { self.ui.hit(x, y).map(|h| (h, true)) } else { None };
                if let Some((h @ (Hit::Volume | Hit::Brightness), _)) = self.ui.hot { self.drag = Some(h); self.slide(h, x); }
                self.dirty = true;
            }
            Ev::Up(x, y) => {
                self.pressed = false;
                if let Some(p) = self.pull.take().filter(|p| p.moved) {
                    self.cfg.dropped = p.at > 0.5;
                    self.save();
                    self.inside = false;
                    self.retarget();
                    return Ok(());
                }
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
                } else if self.dropped() && (self.kind == Compact::Music || self.resume_until.is_some()) {
                    self.media_cmd(Cmd::Toggle);
                } else {
                    self.set_open(!self.opened);
                }
                self.ui.hot = now.map(|h| (h, false));
                // Đang giữ chuột thì Windows không báo rời, nên tự kiểm tra.
                let (w, h) = self.shape();
                if x < 0.0 || x >= w || y < -self.top() || y >= h { self.leave(); }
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
                let new = self.read_volume();
                let changed = new != self.ui.volume;
                self.ui.volume = new;
                if changed && !ours { self.show_hud(Compact::Volume); }
                self.tell_dock();
            }
            Ev::Device => {
                if let Some(a) = &mut self.audio { a.rebind(); }
                self.ui.volume = self.read_volume();
                self.sync();
                self.tell_dock();
            }
            Ev::Brightness(v) => {
                let old = self.bright;
                self.bright = Some(v);
                self.tell_dock();
                if !self.cfg.levels { return Ok(()); }
                // Đang kéo thì số của mình mới hơn số Windows báo về.
                let settle = self.bright_set + Duration::from_millis(800);
                if Instant::now() < settle { self.bright_late = Some((v, settle)); return Ok(()); }
                self.ui.brightness = Some(v);
                // Cảm biến ánh sáng đổi từng chút một: không làm phiền.
                if old.is_some_and(|o| o.abs_diff(v) >= 4) { self.show_hud(Compact::Brightness); } else { self.sync(); }
            }
            Ev::Media => {
                let was = self.ui.track.as_ref().is_some_and(|t| t.playing);
                self.ui.track = self.media.as_ref().and_then(|m| m.track());
                self.find_player();
                match &self.ui.track {
                    Some(t) if !t.playing => if was { self.resume_until = Some(Instant::now() + RESUME_FOR); },
                    _ => self.resume_until = None,
                }
                self.sync();
            }
            Ev::Foreground => { self.follow_foreground(); self.check_fullscreen(); self.raise(); }
            Ev::Resized => { self.check_fullscreen(); if let Some(d) = &mut self.dock { d.stirred(); } }
            Ev::Menu => {
                let mut v = vec![(1, tr!("Cài đặt…", "Settings…").into()), (0, String::new()), (9, tr!("Thoát", "Quit").into())];
                if let Some(n) = &self.fresh { v.insert(0, (2, trf!("Tải bản {}…", "Get version {}…", n))); }
                self.show_menu(v, None);
            }
            Ev::Clock => {
                self.refresh();
                if let Some(d) = &self.dock { d.refresh_net(); }
                self.raise();
            }
            Ev::Power => { self.refresh(); self.glass_changed(); }
            Ev::Theme => {
                (self.transparency, self.motion) = preferences();
                self.glass_changed();
                self.set_bloom();
                if let Some(d) = &mut self.dock { d.repaper(); }
                if let Some(w) = &mut self.settings { w.set_theme(dark_mode()); }
            }
            Ev::Settings => self.open_settings(),
            Ev::TrayLost => {
                self.tray.add();
                if let Some(i) = &self.icons { i.renew(); }
                if self.peek_until.is_none() { if let Some(t) = &mut self.taskbar { t.start(); } }
                if let Some(d) = self.dock.as_mut().filter(|d| d.reserving()) { d.reserve(); }
            }
            Ev::Display => {
                // Cả hai cửa sổ đều nhận tin này, và nó cũng đến khi không có gì đổi.
                self.facts.monitors = monitor_names();
                if let Some(w) = &mut self.settings { w.dirty = true; }
                if !screen(&self.cfg).same(&self.screen) { self.rebuild(false)?; }
                if self.dock_moved() { self.reopen_dock(); }
            }
            Ev::Test(n) => if self.debug.is_some() {
                match n {
                    0 => self.rebuild(true)?,
                    1 => panic!("thử nhật ký"),
                    2 => if let Some(w) = &mut self.settings { w.set_theme(false); },
                    // Hẹn giờ n giây.
                    _ => {
                        let total = Duration::from_secs(n as u64);
                        self.ui.timer = Timer::Running { end: Instant::now() + total, total };
                        self.sync();
                    }
                }
            },
            Ev::Snap => if let Some(dir) = &self.debug {
                self.want_snap = true;
                self.dirty = true;
                if let Some(d) = &mut self.dock { d.snap_to(dir.join("dock.bmp")); }
                if let Some((m, _)) = &mut self.menu { m.snap = Some(dir.join("menu.bmp")); m.redraw(); }
            },
        }
        Ok(())
    }

    fn leave(&mut self) {
        if self.pull.as_ref().is_some_and(|p| p.moved) { return; }
        self.inside = false;
        self.ui.hot = None;
        self.dirty = true;
        self.point(None);
        if self.replying() { return; }
        if self.opened { self.close_at = Some(Instant::now() + if self.ui.strip.is_some() { CLOSE_CHOICE } else { CLOSE_AFTER }); } else { self.retarget(); }
    }

    fn glass_changed(&mut self) {
        if !self.wants_liquid() { self.release_capture(); } else if self.opened { self.ensure_capture(); }
        self.wake();
    }

    fn refresh(&mut self) {
        let (time, date, battery, ac, next) = read_status();
        let battery = battery.filter(|_| self.cfg.battery);
        self.on_ac = ac;
        if (&time, &date, battery) != (&self.ui.time, &self.ui.date, self.ui.battery) {
            (self.ui.time, self.ui.date, self.ui.battery) = (time, date, battery);
            self.dirty = true;
        }
        unsafe { SetTimer(Some(self.touch), TIMER_CLOCK, next, None); }
    }

    /// Đổi màn hình, kích thước, vị trí: tạo lại cửa sổ hiển thị. `lost`: phải thay cả
    /// thiết bị đồ hoạ (cập nhật driver, ngủ dậy...).
    fn rebuild(&mut self, lost: bool) -> Result<()> {
        // Ngay sau khi cập nhật driver, card đồ hoạ có thể chưa sẵn sàng: thử lại vài lần.
        for _ in 0..20 {
            match self.try_rebuild(lost) {
                Ok(()) => return Ok(()),
                Err(e) => log::line(&format!("Chưa dựng lại được phần vẽ: {e}")),
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        self.try_rebuild(true)
    }

    fn try_rebuild(&mut self, lost: bool) -> Result<()> {
        self.release_capture();
        let s = screen(&self.cfg);
        // Màn hình khác có thể nối với card đồ hoạ khác.
        let gpu = if lost || s.mon != self.screen.mon { Some(Gpu::new(s.mon)?) } else { None };
        let view = create_view(&s, !self.hidden)?;
        match gpu.as_ref().unwrap_or(&self.gpu).surface(view, s.size, true) {
            Ok(n) => self.surface = n,
            Err(e) => {
                unsafe { let _ = DestroyWindow(view); }
                return Err(e);
            }
        }
        if let Some(g) = gpu {
            if let Some(w) = &mut self.settings { let _ = w.attach(&g); }
            // Biểu tượng và mặt vẽ của thanh thuộc về thiết bị cũ.
            (self.dock, self.menu) = (None, None);
            self.gpu = g;
            self.share.forget_pics();
            self.shelf_changed();
            self.redo_faces();
        }
        unsafe { let _ = DestroyWindow(std::mem::replace(&mut self.view, view)); }
        self.screen = s;
        if self.dock.is_none() || self.dock_moved() { self.reopen_dock(); }
        self.retarget();
        self.raise();
        Ok(())
    }

    fn spot(&self) -> Spot { Spot { mon: monitor_rect(self.screen.mon), scale: self.screen.scale } }

    fn dock_moved(&self) -> bool {
        self.dock.as_ref().is_some_and(|d| d.differs(&self.spot()))
    }

    /// Mở, đóng hoặc dựng lại thanh ứng dụng theo cài đặt.
    fn reopen_dock(&mut self) {
        self.dock = None;
        self.peek_until = None;
        if self.cfg.dock == Bar::Off { (self.taskbar, self.icons) = (None, None); return; }
        if self.may_hide {
            match &mut self.taskbar { Some(t) => t.start(), None => self.taskbar = Some(Taskbar::hide(&self.dir)) }
        }
        // Khi thử nghiệm thì không động tới biểu tượng của các ứng dụng thật, trừ khi được yêu cầu.
        let test = std::env::var("DW_TRAY").ok();
        if self.icons.is_none() && (self.debug.is_none() || test.is_some()) { self.icons = Some(Rc::new(Icons::start(dock::WM_WORKER, self.debug.is_none() || test.as_deref() == Some("all")))); }
        match Dock::new(&self.gpu, self.spot(), self.cfg.dock == Bar::Hide, self.may_hide, &self.dir, self.icons.clone()) {
            Ok(d) => { self.dock = Some(d); self.set_bloom(); self.tell_dock(); }
            // Không có thanh thì phải trả taskbar lại ngay.
            Err(e) => { (self.taskbar, self.icons) = (None, None); log::line(&format!("Không mở được thanh ứng dụng: {e}")); }
        }
    }

    fn set_bloom(&mut self) {
        // Khi thử nghiệm thì không động tới cửa sổ thật của người dùng, trừ khi được yêu cầu.
        let on = self.cfg.bloom && (self.debug.is_none() || std::env::var_os("DW_BLOOM").is_some());
        if let Some(d) = &mut self.dock { d.set_bloom(on, self.motion); d.set_keys(self.cfg.turn, self.cfg.start); }
    }

    /// Cho thanh ứng dụng biết mức âm lượng và độ sáng hiện giờ.
    fn tell_dock(&mut self) {
        let volume = self.audio.as_ref().and_then(|a| a.get());
        if let Some(d) = &mut self.dock { d.levels(volume, self.bright); }
    }

    fn dock_event(&mut self, e: dock::Ev) { let a = self.dock.as_mut().and_then(|d| d.handle(e)); self.dock_action(a); }

    fn dock_action(&mut self, a: Option<dock::Action>) {
        match a {
            Some(dock::Action::Volume(v)) => { if let Some(a) = &self.audio { a.set(v); } self.ui.volume = self.read_volume(); self.tell_dock(); }
            Some(dock::Action::Mute) => { if let Some(a) = &self.audio { a.toggle_mute(); } self.ui.volume = self.read_volume(); self.tell_dock(); }
            Some(dock::Action::Bright(b)) => if system::set_brightness(b).is_ok() {
                self.bright_set = Instant::now();
                self.bright = Some(b);
                if self.cfg.levels { (self.ui.brightness, self.dirty) = (Some(b), true); }
                self.tell_dock();
            },
            Some(dock::Action::Settings) => self.open_settings(),
            Some(dock::Action::Menu(v, at)) => self.show_menu(v, Some(at)),
            Some(dock::Action::Zalo(v)) => self.give_zalo(v),
            Some(dock::Action::Sorry(name)) => self.say(ui::WARN, &trf!("{} không mở được file này", "{} can't open this file", name), true, 3.0),
            Some(dock::Action::Peek) => {
                if let Some(t) = &mut self.taskbar { t.peek(); }
                self.peek_until = Some(Instant::now() + PEEK_FOR);
                self.check_fullscreen();
            }
            None => {}
        }
    }

    fn tint(&self) -> f32 { if self.transparency { 0.58 } else { 0.94 } }

    /// `at`: menu của thanh, mở ở chỗ đã bấm; không có thì là menu của đảo, mở ở chỗ con trỏ.
    fn show_menu(&mut self, items: Vec<menu::Item>, at: Option<POINT>) {
        // Thanh vừa ghi nhớ mình hỏi menu nào, nên menu cũ của nó chỉ việc biến mất.
        if at.is_some() { self.menu = None; } else { self.close_menu(None); }
        let (bar, mut p) = (at.is_some(), at.unwrap_or_default());
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        // Biểu tượng khay có thể nằm ở màn hình khác; ở đó không chụp được nền nên dùng kính mờ.
        let mon = unsafe { if !bar { let _ = GetCursorPos(&mut p); } let m = MonitorFromPoint(p, MONITOR_DEFAULTTONEAREST); let _ = GetMonitorInfoW(m, &mut mi); m };
        match menu::Menu::open(&self.gpu, p, mi.rcMonitor, self.screen.scale, items, mon == self.screen.mon) {
            Ok(m) => self.menu = Some((m, bar)),
            Err(e) => { log::line(&format!("Không mở được menu: {e}")); self.menu_done(bar, None); }
        }
    }

    fn close_menu(&mut self, pick: Option<usize>) { if let Some((_, bar)) = self.menu.take() { self.menu_done(bar, pick); } }

    fn menu_done(&mut self, bar: bool, pick: Option<usize>) {
        if bar { let a = self.dock.as_mut().and_then(|d| d.chosen(pick)); return self.dock_action(a); }
        match pick {
            Some(1) => self.open_settings(),
            Some(2) => unsafe { ShellExecuteW(None, w!("open"), &HSTRING::from(update::PAGE), None, None, SW_SHOWNORMAL); },
            Some(9) => unsafe { PostQuitMessage(0) },
            _ => {}
        }
    }

    fn open_settings(&mut self) {
        if self.settings.is_none() {
            self.facts = Facts { monitors: monitor_names(), autostart: config::autostart() };
            match settings::Window::open(&self.gpu, dark_mode()) {
                Ok(w) => self.settings = Some(w),
                Err(e) => return log::line(&format!("Không mở được cài đặt: {e}")),
            }
        }
        if let Some(w) = &self.settings { w.show(); }
    }

    fn settings_event(&mut self, e: settings::Ev) -> Result<()> {
        let Some(w) = &mut self.settings else { return Ok(()) };
        match w.handle(e, &self.cfg, &self.facts, &self.gpu) {
            Some(Action::Change(c)) => self.apply(c)?,
            Some(Action::Autostart(on)) => {
                if !config::set_autostart(on) { log::line("Không đổi được mục tự chạy cùng Windows"); }
                self.facts.autostart = config::autostart();
            }
            Some(Action::PickFolder { files }) => {
                self.share.files = files;
                self.share.shell.ask(apps::Ask::Folder(if files { &self.cfg.save_files } else { &self.cfg.save_to }.clone()));
            }
            Some(Action::OpenLog) => unsafe {
                let dir = HSTRING::from(self.dir.as_os_str());
                ShellExecuteW(None, w!("open"), &dir, None, None, SW_SHOWNORMAL);
            },
            Some(Action::Close) => { self.settings = None; self.gpu.trim(); }
            None => {}
        }
        Ok(())
    }

    /// Dùng cài đặt mới ngay, và lưu lại.
    fn apply(&mut self, new: Config) -> Result<()> {
        if let Err(e) = new.save(&self.dir) { log::line(&format!("Không lưu được cài đặt: {e}")); }
        let old = std::mem::replace(&mut self.cfg, new);
        if let Some(w) = &mut self.settings { w.dirty = true; }
        if self.cfg.music != old.music {
            self.media = self.cfg.music.then(|| Media::start(self.touch, WM_MEDIA));
            self.ui.track = None;
        }
        let spoken = words::choose(self.cfg.lang);
        if spoken { self.facts.monitors = monitor_names(); if let Some(w) = &self.settings { w.rename(); } }
        self.load_features();
        self.refresh();
        if !screen(&self.cfg).same(&self.screen) { self.rebuild(false)?; }
        if self.cfg.glass != old.glass { self.glass_changed(); }
        if self.cfg.dock != old.dock || spoken { self.reopen_dock(); }
        self.set_bloom();
        self.check_fullscreen();
        self.sync();
        self.retarget();
        Ok(())
    }

    fn read_volume(&self) -> Option<(f32, bool)> {
        self.audio.as_ref().filter(|_| self.cfg.levels).and_then(|a| a.get())
    }

    fn load_features(&mut self) {
        self.ui.volume = self.read_volume();
        self.ui.brightness = self.bright.filter(|_| self.cfg.levels);
        if !self.cfg.levels { self.hud = None; }
        self.ui.show_timer = self.cfg.timer;
        self.load_mail();
        // Bản thử không ra mạng, trừ khi được bảo.
        let ask = self.cfg.update && (self.debug.is_none() || std::env::var_os("DW_UPDATE").is_some());
        if !ask { (self.update, self.fresh) = (None, None); } else if self.update.is_none() { self.update = Some(update::Update::start(self.touch, WM_UPDATE)); }
        if !self.cfg.timer { (self.ui.timer, self.time_up) = (Timer::Off, None); }
    }

    /// Có bản mới: nói một lần cho mỗi bản, sau đó chỉ còn mục trong menu.
    fn update_poll(&mut self) {
        let Some(v) = self.update.as_ref().and_then(|u| u.next()) else { return };
        let file = self.dir.join("told.txt");
        if std::fs::read_to_string(&file).is_ok_and(|t| t.trim() == v) { self.fresh = Some(v); return; }
        // Đang bận chuyện khác thì để lần sau, mục trong menu vẫn có.
        if !self.opened && self.hud.is_none() && !self.hidden {
            let _ = std::fs::write(file, &v);
            self.say("\u{E896}", &trf!("Có bản {}, bấm chuột phải để tải", "Version {} is out, right-click to get it", v), false, 7.0);
        }
        self.fresh = Some(v);
    }

    fn deadlines(&mut self) {
        let now = Instant::now();
        if self.close_at.is_some_and(|t| now >= t) {
            self.set_open(false);
        }
        if self.hud.is_some_and(|(_, t)| now >= t) {
            // Còn đang rê chuột thì giữ kích thước phồng, chỉ đổi nội dung.
            self.hud = None;
            self.banner();
            self.sync();
        }
        if self.time_up.is_some_and(|t| now >= t) { self.time_up = None; self.banner(); self.sync(); }
        if self.ui.timer.running() && self.ui.timer.left(now).is_some_and(|l| l.is_zero()) {
            self.ui.timer = Timer::Off;
            self.time_up = Some(now + TIME_UP_FOR);
            unsafe { let _ = PlaySoundW(w!("Notification.Looping.Alarm"), None, SND_ALIAS | SND_ASYNC); }
            self.set_open(false);
        }
        if let Some((v, _)) = self.bright_late.filter(|b| now >= b.1) {
            (self.bright_late, self.ui.brightness, self.dirty) = (None, Some(v), true);
        }
        if self.resume_until.is_some_and(|t| now >= t) { (self.resume_until, self.dirty) = (None, true); }
        if self.tick.is_some_and(|t| now >= t) { self.dirty = true; self.schedule(); }
        if self.release_at.is_some_and(|t| now >= t) { self.release_capture(); }
        if self.peek_until.is_some_and(|t| now >= t) {
            self.peek_until = None;
            if let Some(t) = &mut self.taskbar { t.start(); }
            self.check_fullscreen();
        }
        let late = self.dock.as_mut().and_then(|d| d.late());
        self.dock_action(late);
        // Trả bộ nhớ đồ hoạ sau khi Windows đã thật sự bỏ cửa sổ tìm kiếm.
        if self.dock.as_mut().is_some_and(|d| d.tick()) { self.gpu.trim(); }
    }

    /// Chờ bao lâu trước lần kiểm tra kế tiếp khi không có chuyển động.
    fn idle_wait(&self) -> u32 {
        let mut ms = INFINITE;
        if self.cap.is_some() && self.opened || self.menu.is_some() { ms = 16; }
        if let Some(p) = self.dock.as_ref().and_then(|d| d.pace()) { ms = ms.min(p); }
        let end = match self.ui.timer { Timer::Running { end, .. } => Some(end), _ => None };
        for t in [self.close_at, self.release_at, self.hud.map(|h| h.1), self.time_up, self.tick, self.resume_until, self.peek_until, self.dock.as_ref().and_then(|d| d.deadline()), self.bright_late.map(|b| b.1), end, self.mail_due()].into_iter().flatten() {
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
            let ready = self.opened && self.wants_liquid() && self.cap.as_ref().is_some_and(|c| c.ready());
            self.liquid.to(if ready { 1.0 } else { 0.0 }, if ready { 0.22 } else { 0.30 }, 1.0);
            for s in self.springs() { s.step(dt); }
            let motion = self.motion;
            let calm = self.ui.strip.as_mut().is_none_or(|s| { if motion { s.step(dt); } else { s.snap(); } s.settled() });
            let still = calm && self.w.settled(0.05) && self.h.settled(0.05) && [self.open, self.liquid, self.hide, self.fade, self.drop].iter().all(|s| s.settled(0.002));
            if still {
                for s in self.springs() { s.snap(); }
                self.animating = false;
                if let Some(s) = &mut self.ui.strip { s.snap(); }
                if !self.opened { (self.ui.strip, self.ui.mail_open, self.ui.banner, self.ui.wide, self.ui.spread) = (None, false, false, false, None); }
                if self.hidden { self.show_windows(SW_HIDE); }
                if !self.opened && !self.inside && (self.cap.is_some() || self.used) {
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
        let drop = self.drop.x.clamp(0.0, 1.0);
        let top = self.cfg.gap as f32 * s * (1.0 - drop);
        let open = self.open.x.clamp(0.0, 1.0);
        let p = Params {
            canvas: [self.screen.size.0 as f32, self.screen.size.1 as f32],
            center: [self.screen.left(w) + w / 2.0, top + h / 2.0 - self.hide.x * (top + h + 30.0 * s)],
            half: [w / 2.0, h / 2.0],
            radius: (h / 2.0).min(OPEN_RADIUS * s),
            liquid: if self.cap.is_some() { smooth(0.0, 1.0, self.liquid.x) } else { 0.0 },
            scale: s,
            frost_tint: self.tint(),
            open,
            drop,
            ..Default::default()
        };
        let shot = match &self.debug {
            Some(dir) if std::mem::take(&mut self.want_snap) => {
                self.snap += 1;
                Some(dir.join(format!("snap{:02}.bmp", self.snap)))
            }
            _ => None,
        };
        self.gpu.set_art(self.ui.track.as_ref().and_then(|t| t.art.as_ref()));
        let resume = self.resume_until.is_some();
        let (ui, kind, was, fade) = (&self.ui, self.kind, self.was, self.fade.x.clamp(0.0, 1.0));
        let drawn = self.gpu.draw(&self.surface, &p, self.cap.as_ref(), shot.as_deref(), |g| {
            let compact = (1.0 - smooth(0.0, 0.35, open)) * (1.0 - smooth(0.0, 0.45, drop));
            let small = (1.0 - smooth(0.0, 0.35, open)) * smooth(0.55, 0.95, drop);
            g.from_left();
            if kind != was { ui.draw_compact(g, was, w / s, h / s, compact * (1.0 - fade * 2.0)); }
            ui.draw_compact(g, kind, w / s, h / s, compact * (fade * 2.0 - 1.0).max(if kind == was { 1.0 } else { 0.0 }));
            g.centred(DROP_W, 1.0);
            if kind != was { ui.draw_drop(g, was, resume, h / s, small * (1.0 - fade * 2.0)); }
            ui.draw_drop(g, kind, resume, h / s, small * (fade * 2.0 - 1.0).max(if kind == was { 1.0 } else { 0.0 }));
            // Phóng nhẹ vào vị trí để nội dung như nổi lên từ trong kính.
            g.centred(OPEN_W, 0.94 + 0.06 * smooth(0.45, 0.95, open));
            ui.draw_open(g, open);
        });
        match drawn {
            Ok(()) => Ok(()),
            // Card đồ hoạ bị reset (cập nhật driver, ngủ dậy): dựng lại một lần.
            Err(e) => {
                log::line(&format!("Mất thiết bị đồ hoạ: {e}"));
                self.rebuild(true)
            }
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

/// Số bản build của Windows, ví dụ 26100.
fn windows_build() -> String {
    unsafe {
        let (mut b, mut n) = ([0u16; 16], 32u32);
        let _ = RegGetValueW(HKEY_LOCAL_MACHINE, w!("SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion"), w!("CurrentBuildNumber"),
            RRF_RT_REG_SZ, None, Some(b.as_mut_ptr().cast()), Some(&mut n));
        String::from_utf16_lossy(&b).trim_end_matches('\0').to_string()
    }
}

fn monitor_rect(m: HMONITOR) -> RECT {
    let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
    unsafe { let _ = GetMonitorInfoW(m, &mut mi); }
    mi.rcMonitor
}

fn monitor_names() -> Vec<(String, String)> {
    let mut v = vec![(String::new(), tr!("Màn hình chính", "Main display").to_string())];
    v.extend(system::monitors().into_iter().filter(|m| !m.0.is_empty()).map(|m| (m.0, m.1)));
    v
}

fn dark_mode() -> bool {
    unsafe {
        let (mut light, mut n) = (0u32, 4u32);
        let _ = RegGetValueW(HKEY_CURRENT_USER, w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("AppsUseLightTheme"), RRF_RT_REG_DWORD, None, Some((&raw mut light).cast()), Some(&mut n));
        light == 0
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
    let day = tr!(["Chủ Nhật", "Thứ Hai", "Thứ Ba", "Thứ Tư", "Thứ Năm", "Thứ Sáu", "Thứ Bảy"], ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"])[t.wDayOfWeek as usize % 7];
    let mut ps = SYSTEM_POWER_STATUS::default();
    let known = unsafe { GetSystemPowerStatus(&mut ps).is_ok() };
    let ac = !known || ps.ACLineStatus != 0;
    let has_battery = known && ps.BatteryFlag & 128 == 0 && ps.BatteryLifePercent <= 100;
    (
        format!("{:02}:{:02}", t.wHour, t.wMinute),
        if words::english() { format!("{day}, {} {}", notes::MONTHS[t.wMonth as usize % 12], t.wDay) } else { format!("{day}, {} tháng {}", t.wDay, t.wMonth) },
        has_battery.then_some((ps.BatteryLifePercent, ac)),
        ac,
        60_050 - (t.wSecond as u32 * 1000 + t.wMilliseconds as u32).min(59_999),
    )
}

fn create_window(ex: WINDOW_EX_STYLE, (x, y): (i32, i32), (w, h): (i32, i32)) -> Result<HWND> {
    unsafe {
        let ex = ex | WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
        let inst = GetModuleHandleW(None)?;
        CreateWindowExW(ex, w!("DynamicWindowsIsland"), NAME.get(), WS_POPUP, x, y, w, h, None, None, Some(inst.into()), None)
    }
}

fn create_view(s: &Screen, show: bool) -> Result<HWND> {
    let v = create_window(WS_EX_LAYERED | WS_EX_TRANSPARENT, s.origin, (s.size.0 as i32, s.size.1 as i32))?;
    if show { unsafe { let _ = ShowWindow(v, SW_SHOWNOACTIVATE); } }
    Ok(v)
}

fn main() {
    let mut args = std::env::args_os().skip(1);
    let first = args.next();
    words::inherit();
    if first.as_ref().is_some_and(|a| a == "--guard") { return taskbar::guard(args); }
    if first.as_ref().is_some_and(|a| a == "--shell") { return apps::serve(); }
    if first.as_ref().is_some_and(|a| a == "--chat") { return chat::serve(args.next().and_then(|a| a.into_string().ok())); }
    if first.as_ref().is_some_and(|a| a == "--update") { return update::serve(); }
    let rest = args.next();
    if let Some(j) = setup::job(first.as_ref(), rest.as_ref()) { return setup::run(j); }
    let debug = first.filter(|a| a == "--debug").and(rest).map(PathBuf::from);
    // Khi thử nghiệm, cài đặt và nhật ký nằm riêng, không đụng tới của người dùng.
    let dir = debug.clone().unwrap_or_else(config::folder);
    log::start(dir.clone());
    words::choose(Config::load(&dir).lang);
    if let Err(e) = run(debug, dir) {
        log::line(&format!("Dừng vì lỗi: {e}"));
        unsafe {
            MessageBoxW(None, &HSTRING::from(trf!("DynamicWindows không chạy được.\n\n{e}", "DynamicWindows couldn't start.\n\n{e}")), w!("DynamicWindows"), MB_ICONERROR);
        }
    }
}

fn run(debug: Option<PathBuf>, dir: PathBuf) -> Result<()> {
    unsafe {
        // Chỉ cho một đảo chạy. Mở lần nữa nghĩa là muốn chỉnh gì đó: hiện cài đặt.
        if debug.is_some() { NAME.set(TEST_NAME); }
        let lock = if debug.is_some() { w!("DynamicWindowsIsland.Test") } else { w!("DynamicWindowsIsland.One") };
        let _one = CreateMutexW(None, true, lock)?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            if let Ok(h) = FindWindowW(w!("DynamicWindowsIsland"), NAME.get()) {
                let mut pid = 0;
                GetWindowThreadProcessId(h, Some(&mut pid));
                let _ = AllowSetForegroundWindow(pid);
                let _ = PostMessageW(Some(h), WM_SETTINGS, WPARAM(0), LPARAM(0));
            }
            return Ok(());
        }
        // Manifest đã khai báo; gọi lại chỉ để phòng khi thiếu manifest.
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        // Máy bận thì vẫn vẽ đều: mỗi khung chỉ tốn một chút, lúc nghỉ thì không tốn gì.
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL);
        // Kéo thả cần OLE, không chỉ COM.
        OleInitialize(None)?;
        let _queue = gpu::dispatcher_queue()?;
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: GetModuleHandleW(None)?.into(),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            lpszClassName: w!("DynamicWindowsIsland"),
            ..Default::default()
        });
        TRAY_LOST.set(tray::restart_message());
        let cfg = Config::load(&dir);
        if cfg.dock == Bar::Off { taskbar::recover(&dir); }
        if debug.is_none() { config::refresh_autostart(); }
        // Phải xong trước khi thanh ứng dụng hỏi biểu tượng.
        if debug.is_none() || std::env::var_os("DW_ICON").is_some() { apps::renew_icon(&dir); }
        let screen = screen(&cfg);
        let view = create_view(&screen, true)?;
        let touch = create_window(WINDOW_EX_STYLE(0), screen.origin, (1, 1))?;
        let gpu = Gpu::new(screen.mon)?;
        let surface = gpu.surface(view, screen.size, true)?;
        log::line(&format!("Chạy bản {} | Windows build {} | {} | {}x{} @{:.0}%", env!("CARGO_PKG_VERSION"), windows_build(), gpu.name(),
            screen.size.0, screen.size.1, screen.scale * 100.0));
        let (time, date, battery, on_ac, _) = read_status();
        let audio = Audio::new(touch, WM_VOLUME, WM_DEVICE).ok();
        let ui = Model {
            mail: Vec::new(), unread: 0, mail_open: false, banner: false, wide: false, spread: None, answering: None,
            time, date, battery, track: None, player: None, volume: None, brightness: None,
            timer: Timer::Off, show_timer: true, hot: None,
            say: ui::Say { icon: ui::DONE, text: String::new(), w: 0.0, bad: false }, shelf: Vec::new(), strip: None,
        };
        let media = cfg.music.then(|| Media::start(touch, WM_MEDIA));
        // Windows báo ngay mức hiện tại sau khi đăng ký; máy bàn thì không báo gì.
        let _bright = RegisterPowerSettingNotification(HANDLE(touch.0), &GUID_VIDEO_CURRENT_MONITOR_BRIGHTNESS, DEVICE_NOTIFY_WINDOW_HANDLE);
        SetWinEventHook(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND, None, Some(on_window_event), 0, 0,
            WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS);
        SetWinEventHook(EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZESTART, None, Some(on_window_event), 0, 0, WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS);
        bloom::seen(GetForegroundWindow());
        let (transparency, motion) = preferences();
        let now = Instant::now();
        // Lần chạy trước bị tắt ngang giữa lúc gửi thì cửa sổ đang mượn vẫn còn trong suốt.
        chat::unveil_all();
        bloom::recover();
        let share = share::Share::new(touch, &dir, debug.is_some());
        let mut app = App {
            share, inbox: None, press_at: (0.0, 0.0),
            dock: None, icons: None, taskbar: None, peek_until: None, menu: None, may_hide: debug.is_none() || std::env::var_os("DW_TASKBAR").is_some(),
            view, touch, screen, surface, gpu, cfg, dir, settings: None, facts: Facts { monitors: Vec::new(), autostart: false }, tray: Tray::new(touch, WM_TRAY), update: None, fresh: None,
            cap: None, cap_retry: now, ui, media, audio, on_ac, transparency, motion,
            w: Spring::at(IDLE_H), h: Spring::at(IDLE_H), open: Spring::at(0.0), liquid: Spring::at(0.0),
            hide: Spring::at(0.0), kind: Compact::Clock, was: Compact::Clock, fade: Spring::at(1.0), drop: Spring::at(0.0), pull: None, resume_until: None, hud: None, time_up: None,
            drag: None, pressed: false, bright: None, bright_set: now - Duration::from_secs(5), bright_late: None, wheel: 0, tick: None, hidden: false, watch: None,
            inside: false, still: None, opened: false, used: false, close_at: None, release_at: None, last: now, animating: false, dirty: true,
            debug, snap: 0, want_snap: false, stats: Vec::new(),
        };
        app.load_features();
        app.shelf_changed();
        app.refresh();
        app.retarget();
        app.reopen_dock();
        let _ = ShowWindow(touch, SW_SHOWNOACTIVATE);
        push(Ev::Foreground);

        loop {
            let mut m = MSG::default();
            while PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() {
                if m.message == WM_QUIT { shelf::stop(touch); return Ok(()); }
                if reply::takes(&m) { continue; }
                let _ = TranslateMessage(&m);
                DispatchMessageW(&m);
            }
            while let Some(e) = EVENTS.with_borrow_mut(|q| q.pop_front()) { app.handle(e)?; }
            while let Some(e) = shelf::next_event() { app.drag_event(e); }
            while let Some(e) = shelf::next_bar() { let a = app.dock.as_mut().and_then(|d| d.drag_event(e)); app.dock_action(a); }
            app.share_poll();
            app.mail_poll();
            app.update_poll();
            while let Some(e) = settings::next_event() { app.settings_event(e)?; }
            while let Some(e) = dock::next_event() { app.dock_event(e); }
            while let Some(e) = launcher::next_event() {
                let a = app.dock.as_mut().and_then(|d| d.launcher_event(e));
                app.dock_action(a);
            }
            while let Some(e) = quick::next_event() { let a = app.dock.as_mut().and_then(|d| d.panel_event(e)); app.dock_action(a); }
            while let Some(e) = preview::next_event() { if let Some(d) = &mut app.dock { d.peek_event(e); } }
            while let Some(e) = menu::next_event() {
                match app.menu.as_mut().and_then(|m| m.0.handle(e)) { Some(menu::Act::Pick(n)) => app.close_menu(Some(n)), Some(menu::Act::Close) => app.close_menu(None), None => {} }
            }
            app.deadlines();
            // Nền phía sau thanh, các bảng và menu.
            let liquid = app.wants_liquid();
            if let Some(d) = &mut app.dock { d.backdrop(&app.gpu, liquid); }
            if let Some((m, _)) = &mut app.menu { m.poll(&app.gpu, liquid); }

            // Đợi màn hình sẵn sàng nhận khung mới cho từng cửa sổ đang cần vẽ, hoặc có sự kiện.
            let island = (app.animating || (app.dirty && !app.hidden)).then_some(app.surface.waitable);
            let panel = app.settings.as_ref().and_then(|w| w.waitable());
            let bar = app.dock.as_ref().and_then(|d| d.waitable());
            let find = app.dock.as_ref().and_then(|d| d.launcher.as_ref());
            let fresh = find.is_some_and(|l| l.needs_surface());
            let find = find.and_then(|l| l.waitable());
            let fast = app.dock.as_ref().and_then(|d| d.panel.as_ref());
            let fresh_fast = fast.is_some_and(|p| p.needs_surface());
            let fast = fast.and_then(|p| p.waitable());
            let peek = app.dock.as_ref().and_then(|d| d.peek.as_ref());
            let fresh_peek = peek.is_some_and(|p| p.needs_surface());
            let peek = peek.and_then(|p| p.waitable());
            let fresh_menu = app.menu.as_ref().is_some_and(|m| m.0.needs_surface());
            let list = app.menu.as_ref().and_then(|m| m.0.waitable());
            let wait: Vec<HANDLE> = island.into_iter().chain(panel).chain(bar).chain(find).chain(fast).chain(peek).chain(list).collect();
            let ms = if fresh || fresh_fast || fresh_peek || fresh_menu { 0 } else if wait.is_empty() { app.idle_wait() } else { 100 };
            let got = MsgWaitForMultipleObjectsEx(if wait.is_empty() { None } else { Some(&wait) }, ms, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
            // Lệnh chờ chỉ báo một cửa sổ mỗi lần, nên hỏi riêng cửa sổ còn lại. Hết giờ mà
            // chưa thấy tín hiệu thì cứ vẽ, để không bao giờ bị kẹt.
            let ready = |h: Option<HANDLE>| h.is_some_and(|h| {
                got == WAIT_TIMEOUT || wait.get(got.0 as usize) == Some(&h) || WaitForSingleObject(h, 0) == WAIT_OBJECT_0
            });
            let (draw_island, draw_panel, draw_bar, draw_find, draw_fast) = (ready(island), ready(panel), ready(bar), fresh || ready(find), fresh_fast || ready(fast));
            if draw_island { app.frame()?; } else if island.is_none() { app.poll_capture(); }
            if draw_panel {
                if let Some(w) = &mut app.settings {
                    if w.frame(&app.gpu, &app.cfg, &app.facts, app.motion).is_err() { app.rebuild(true)?; }
                }
            }
            let tint = app.tint();
            if fresh_menu || ready(list) {
                if let Some((m, _)) = &mut app.menu {
                    if m.frame(&app.gpu, tint, app.motion, liquid).is_err() { app.menu = None; app.rebuild(true)?; }
                }
            }
            if let Some(d) = &mut app.dock {
                let bar = if draw_bar { d.frame(&app.gpu, tint, app.motion) } else { Ok(()) };
                let find = if draw_find { d.launcher_frame(&app.gpu, tint, app.motion, liquid) } else { Ok(()) };
                let fast = if draw_fast { d.panel_frame(&app.gpu, tint, app.motion, liquid) } else { Ok(()) };
                let peek = if fresh_peek || ready(peek) { d.peek_frame(&app.gpu, tint, app.motion, liquid) } else { Ok(()) };
                if let Err(e) = bar.and(find).and(fast).and(peek) {
                    log::line(&format!("Không vẽ được thanh ứng dụng: {e}"));
                    app.rebuild(true)?;
                }
            }
        }
    }
}
