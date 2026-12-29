//! Cửa sổ cài đặt. Chỉ tồn tại khi đang mở, và vẽ chung thiết bị đồ hoạ với đảo.
use crate::config::{Align, Config, Dock, Glass, MAX_GAP, SIZES};
use crate::gpu::{Font, Gpu, Painter, Surface};
use crate::spring::Spring;
use crate::ui::R;
use crate::words::Lang;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::time::Instant;
use windows::core::{w, Result};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTONEAREST};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const W: f32 = 780.0;
const H: f32 = 714.0;
const EDGE: f32 = 24.0;
const COL: f32 = (W - EDGE * 2.0 - 16.0) / 2.0;
const ROW: f32 = 44.0;
const HEAD: f32 = 34.0;
const TOP: f32 = 14.0;
const SYSTEM: f32 = TOP + HEAD + ROW * 7.0 + 12.0;
const STYLE: WINDOW_STYLE = WINDOW_STYLE(WS_CAPTION.0 | WS_SYSMENU.0 | WS_MINIMIZEBOX.0);

pub enum Ev { Move(i32, i32), Leave, Click(i32, i32), Key(u16), Dpi(RECT), Paint, Close }

thread_local!(static EVENTS: RefCell<VecDeque<Ev>> = const { RefCell::new(VecDeque::new()) });

pub fn next_event() -> Option<Ev> { EVENTS.with_borrow_mut(|q| q.pop_front()) }

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let push = |e| EVENTS.with_borrow_mut(|q| q.push_back(e));
    let (x, y) = (lp.0 as i16 as i32, (lp.0 >> 16) as i16 as i32);
    match msg {
        WM_MOUSEMOVE => {
            let mut t = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
            let _ = TrackMouseEvent(&mut t);
            push(Ev::Move(x, y));
        }
        WM_MOUSELEAVE => push(Ev::Leave),
        WM_LBUTTONUP => push(Ev::Click(x, y)),
        WM_KEYDOWN => push(Ev::Key(wp.0 as u16)),
        WM_DPICHANGED => push(Ev::Dpi(*(lp.0 as *const RECT))),
        WM_CLOSE => push(Ev::Close),
        WM_ERASEBKGND => return LRESULT(1),
        WM_ACTIVATE => { push(Ev::Paint); return DefWindowProcW(hwnd, msg, wp, lp); }
        _ => return DefWindowProcW(hwnd, msg, wp, lp),
    }
    LRESULT(0)
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Item { Glass, Dock, Size, Align, Gap, Monitor, Music, Levels, Timer, Battery, Mail, Peek, Fullscreen, Droplet, Autostart, Log, Bloom, Turn, Start, Save, Files, Lang, Update, Reset }

#[derive(Clone, PartialEq, Debug)]
enum Kind {
    Choice(Vec<&'static str>, usize),
    Toggle(bool),
    /// Giá trị giữa hai nút lùi và tới.
    Step(String),
    Button(&'static str),
    /// Thư mục đang chọn; đã đổi khỏi mặc định thì có thêm nút trả về.
    Folder(String, bool),
}

struct Row { item: Item, label: &'static str, r: R, kind: Kind }

/// Dữ liệu hiển thị không nằm trong Config.
pub struct Facts {
    /// (mã, tên hiển thị); phần tử đầu là màn hình chính.
    pub monitors: Vec<(String, String)>,
    pub autostart: bool,
}

pub enum Action { Change(Config), Autostart(bool), OpenLog, PickFolder { files: bool }, Close }

fn rows(c: &Config, f: &Facts) -> Vec<Row> {
    use Kind::*;
    let glass = match c.glass { Glass::Auto => 0, Glass::Liquid => 1, Glass::Frosted => 2 };
    let align = match c.align { Align::Left => 0, Align::Center => 1, Align::Right => 2 };
    let size = SIZES.iter().position(|s| *s == c.size).unwrap_or(1);
    let monitor = f.monitors.iter().find(|m| m.0 == c.monitor).map_or(tr!("Đang không kết nối", "Not connected"), |m| m.1.as_str());
    let dock = match c.dock { Dock::Off => 0, Dock::Show => 1, Dock::Hide => 2 };
    let left = [
        (Item::Dock, tr!("Thanh ứng dụng", "Dock"), Choice(vec![tr!("Tắt", "Off"), tr!("Luôn hiện", "Always on"), tr!("Tự ẩn", "Auto-hide")], dock)),
        (Item::Glass, tr!("Kiểu kính", "Glass"), Choice(vec![tr!("Tự động", "Auto"), tr!("Lỏng", "Liquid"), tr!("Mờ", "Frosted")], glass)),
        (Item::Size, tr!("Kích thước", "Size"), Choice(vec![tr!("Nhỏ", "Small"), tr!("Vừa", "Medium"), tr!("Lớn", "Large"), tr!("Rất lớn", "Largest")], size)),
        (Item::Align, tr!("Vị trí", "Position"), Choice(vec![tr!("Trái", "Left"), tr!("Giữa", "Center"), tr!("Phải", "Right")], align)),
        (Item::Gap, tr!("Cách mép trên", "Top margin"), Step(format!("{}", c.gap))),
        (Item::Monitor, tr!("Màn hình", "Display"), Step(monitor.into())),
        (Item::Peek, tr!("Tự đọc nội dung tin Messenger", "Read Messenger messages automatically"), Toggle(c.peek)),
    ];
    let right = [
        (Item::Music, tr!("Nhạc đang phát", "Now playing"), Toggle(c.music)),
        (Item::Levels, tr!("Âm lượng và độ sáng", "Volume and brightness"), Toggle(c.levels)),
        (Item::Timer, tr!("Hẹn giờ", "Timer"), Toggle(c.timer)),
        (Item::Battery, tr!("Pin", "Battery"), Toggle(c.battery)),
        (Item::Mail, tr!("Tin nhắn đến", "Incoming messages"), Toggle(c.mail)),
        (Item::Fullscreen, tr!("Tự ẩn khi có ứng dụng toàn màn hình", "Hide for full-screen apps"), Toggle(c.fullscreen)),
        (Item::Droplet, tr!("Kéo đảo lên thành giọt nước", "Drag up to shrink to a droplet"), Toggle(c.droplet)),
    ];
    let folder = |p: &str, usual: &str| Folder(if p.is_empty() { usual.into() } else { short(p) }, !p.is_empty());
    let system = [
        (Item::Autostart, tr!("Tự chạy cùng Windows", "Start with Windows"), Toggle(f.autostart)),
        (Item::Log, tr!("Nhật ký lỗi", "Error log"), Button(tr!("Mở thư mục", "Open folder"))),
        (Item::Bloom, tr!("Cửa sổ bung ra từ biểu tượng", "Windows open from their icons"), Toggle(c.bloom)),
        (Item::Turn, tr!("Win + cách qua mọi ngôn ngữ", "Win + Space through all languages"), Toggle(c.turn)),
        (Item::Start, tr!("Phím Windows mở bảng ứng dụng", "Windows key opens the app panel"), Toggle(c.start)),
        (Item::Update, tr!("Báo khi có bản mới", "Tell me about updates"), Toggle(c.update)),
        (Item::Save, tr!("Lưu ảnh vào", "Save images to"), folder(&c.save_to, tr!("Ảnh (mặc định)", "Pictures (default)"))),
        (Item::Files, tr!("Lưu file vào", "Save files to"), folder(&c.save_files, tr!("Tải xuống (mặc định)", "Downloads (default)"))),
        (Item::Lang, tr!("Ngôn ngữ", "Language"), Choice(vec![tr!("Tự động", "Auto"), "Tiếng Việt", "English"], match c.lang { Lang::Auto => 0, Lang::Vi => 1, Lang::En => 2 })),
    ];
    let row = |x: f32, y: f32| move |(i, (item, label, kind)): (usize, (Item, &'static str, Kind))|
        Row { item, label, kind, r: R { x, y: y + i as f32 * ROW, w: COL, h: ROW } };
    let mut v: Vec<Row> = left.into_iter().enumerate().map(row(EDGE, TOP + HEAD)).collect();
    v.extend(right.into_iter().enumerate().map(row(EDGE + COL + 16.0, TOP + HEAD)));
    for (i, (item, label, kind)) in system.into_iter().enumerate() {
        v.push(Row { item, label, kind, r: R { x: EDGE + (i % 2) as f32 * (COL + 16.0), y: SYSTEM + HEAD + (i / 2) as f32 * ROW, w: COL, h: ROW } });
    }
    v.push(Row { item: Item::Reset, label: "", kind: Button(tr!("Đặt lại mặc định", "Reset to defaults")), r: R { x: W - EDGE - 170.0, y: H - 50.0, w: 170.0, h: 40.0 } });
    v
}

fn title() -> windows::core::HSTRING { tr!("Cài đặt DynamicWindows", "DynamicWindows Settings").into() }

/// Đường dẫn dài thì chỉ giữ ổ đĩa và thư mục cuối.
fn short(p: &str) -> String {
    let last = p.trim_end_matches('\\').rsplit('\\').next().unwrap_or(p);
    if p.chars().count() <= 26 || last == p { p.into() } else { format!("{}…\\{last}", p.get(..3).unwrap_or("")) }
}

impl Row {
    /// Các vùng bấm được, theo thứ tự.
    fn parts(&self) -> Vec<R> {
        let r = self.r;
        let mid = |w: f32, h: f32| R { x: r.x + r.w - 12.0 - w, y: r.y + (r.h - h) / 2.0, w, h };
        match &self.kind {
            Kind::Choice(o, _) => {
                let all = mid(224.0, 30.0);
                let w = all.w / o.len() as f32;
                (0..o.len()).map(|i| R { x: all.x + i as f32 * w, w, ..all }).collect()
            }
            Kind::Toggle(_) => vec![r],
            Kind::Step(_) => {
                let all = mid(224.0, 30.0);
                vec![R { w: 30.0, ..all }, R { x: all.x + all.w - 30.0, w: 30.0, ..all }]
            }
            Kind::Button(_) if self.label.is_empty() => vec![r.inset(4.0)],
            Kind::Button(_) => vec![mid(116.0, 30.0)],
            Kind::Folder(_, own) => {
                let all = mid(224.0, 30.0);
                if *own { vec![R { w: 190.0, ..all }, R { x: all.x + 194.0, w: 30.0, ..all }] } else { vec![all] }
            }
        }
    }
}

/// Bấm vào phần `part` của mục `item` thì xảy ra gì.
fn act(item: Item, part: usize, c: &Config, f: &Facts) -> Option<Action> {
    let mut n = c.clone();
    match item {
        Item::Glass => n.glass = [Glass::Auto, Glass::Liquid, Glass::Frosted][part],
        Item::Dock => n.dock = [Dock::Off, Dock::Show, Dock::Hide][part],
        Item::Size => n.size = SIZES[part],
        Item::Align => n.align = [Align::Left, Align::Center, Align::Right][part],
        Item::Gap => n.gap = if part == 0 { c.gap.saturating_sub(2) } else { (c.gap + 2).min(MAX_GAP) },
        Item::Monitor => {
            let len = f.monitors.len();
            let at = f.monitors.iter().position(|m| m.0 == c.monitor).unwrap_or(0);
            n.monitor = f.monitors.get((at + if part == 0 { len - 1 } else { 1 }) % len.max(1))?.0.clone();
        }
        Item::Music => n.music ^= true,
        Item::Levels => n.levels ^= true,
        Item::Timer => n.timer ^= true,
        Item::Battery => n.battery ^= true,
        Item::Mail => n.mail ^= true,
        Item::Peek => n.peek ^= true,
        Item::Fullscreen => n.fullscreen ^= true,
        Item::Droplet => n.droplet ^= true,
        Item::Autostart => return Some(Action::Autostart(!f.autostart)),
        Item::Bloom => n.bloom ^= true,
        Item::Turn => n.turn ^= true,
        Item::Start => n.start ^= true,
        Item::Lang => n.lang = [Lang::Auto, Lang::Vi, Lang::En][part],
        Item::Update => n.update ^= true,
        Item::Save | Item::Files if part == 0 => return Some(Action::PickFolder { files: item == Item::Files }),
        Item::Save => n.save_to.clear(),
        Item::Files => n.save_files.clear(),
        Item::Log => return Some(Action::OpenLog),
        Item::Reset => n = Config::default(),
    }
    (n != *c).then_some(Action::Change(n))
}

struct Palette { back: [f32; 3], card: ([f32; 3], f32), text: [f32; 3], accent: [f32; 3], on_accent: [f32; 3], knob: [f32; 3] }

const DARK: Palette = Palette { back: [0.11, 0.11, 0.13], card: ([1.0; 3], 0.055), text: [1.0; 3], accent: [0.62, 0.55, 1.0], on_accent: [0.08, 0.07, 0.14], knob: [1.0; 3] };
const LIGHT: Palette = Palette { back: [0.95, 0.95, 0.97], card: ([1.0; 3], 0.75), text: [0.08, 0.08, 0.10], accent: [0.36, 0.28, 0.86], on_accent: [1.0; 3], knob: [1.0; 3] };

pub struct Window {
    pub hwnd: HWND,
    surface: Option<Surface>,
    scale: f32,
    dark: bool,
    hot: Option<(Item, usize)>,
    /// Mục đang chọn bằng bàn phím.
    focus: Option<usize>,
    /// Vị trí của núm gạt và ô đang chọn, để trượt mượt.
    slide: Vec<Spring>,
    pub dirty: bool,
    pub animating: bool,
    last: Instant,
}

impl Window {
    pub fn open(gpu: &Gpu, dark: bool) -> Result<Self> {
        unsafe {
            let inst: HINSTANCE = GetModuleHandleW(None)?.into();
            // Đăng ký lại lần hai chỉ báo lỗi "đã có", không sao.
            RegisterClassW(&WNDCLASSW {
                lpfnWndProc: Some(wndproc), hInstance: inst, hCursor: LoadCursorW(None, IDC_ARROW)?,
                hIcon: LoadIconW(Some(inst), windows::core::PCWSTR(1 as _)).unwrap_or_default(),
                lpszClassName: w!("DynamicWindowsSettings"), ..Default::default()
            });
            let mut p = POINT::default();
            let _ = GetCursorPos(&mut p);
            let mon = MonitorFromPoint(p, MONITOR_DEFAULTTONEAREST);
            let (mut dpi, mut y) = (96, 96);
            let _ = GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dpi, &mut y);
            let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
            let _ = GetMonitorInfoW(mon, &mut mi);
            let a = mi.rcWork;
            // Màn hình quá nhỏ thì thu nhỏ nội dung cho vừa.
            let scale = (dpi as f32 / 96.0).min((a.right - a.left) as f32 / (W + 20.0)).min((a.bottom - a.top) as f32 / (H + 50.0));
            let (cw, ch) = ((W * scale) as i32, (H * scale) as i32);
            let mut r = RECT { left: 0, top: 0, right: cw, bottom: ch };
            AdjustWindowRectExForDpi(&mut r, STYLE, false, WS_EX_NOREDIRECTIONBITMAP, dpi)?;
            let (w, h) = (r.right - r.left, r.bottom - r.top);
            let hwnd = CreateWindowExW(WS_EX_NOREDIRECTIONBITMAP, w!("DynamicWindowsSettings"), &title(), STYLE,
                a.left + (a.right - a.left - w) / 2, a.top + (a.bottom - a.top - h) / 2, w, h, None, None, Some(inst), None)?;
            let mut s = Self { hwnd, surface: None, scale, dark, hot: None, focus: None, slide: Vec::new(), dirty: true, animating: false, last: Instant::now() };
            s.set_theme(dark);
            s.attach(gpu)?;
            Ok(s)
        }
    }

    /// Đổi thứ tiếng trên thanh tiêu đề.
    pub fn rename(&self) { unsafe { let _ = SetWindowTextW(self.hwnd, &title()); } }

    pub fn set_theme(&mut self, dark: bool) {
        self.dark = dark;
        self.dirty = true;
        let on = dark as i32;
        unsafe { let _ = DwmSetWindowAttribute(self.hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, (&raw const on).cast(), 4); }
    }

    /// Tạo lại mặt vẽ, khi mới mở, đổi DPI hoặc thay thiết bị đồ hoạ.
    pub fn attach(&mut self, gpu: &Gpu) -> Result<()> {
        // Một cửa sổ chỉ gắn được một cây hình ảnh: phải bỏ cái cũ trước.
        self.surface = None;
        self.surface = Some(gpu.surface(self.hwnd, ((W * self.scale) as u32, (H * self.scale) as u32), false)?);
        self.dirty = true;
        Ok(())
    }

    pub fn show(&self) {
        unsafe {
            let _ = ShowWindow(self.hwnd, if IsIconic(self.hwnd).as_bool() { SW_RESTORE } else { SW_SHOW });
            let _ = SetForegroundWindow(self.hwnd);
        }
    }

    pub fn waitable(&self) -> Option<HANDLE> {
        self.surface.as_ref().filter(|_| self.dirty || self.animating).map(|s| s.waitable)
    }

    pub fn handle(&mut self, e: Ev, c: &Config, f: &Facts, gpu: &Gpu) -> Option<Action> {
        let rows = rows(c, f);
        let find = |x: i32, y: i32| {
            let (x, y) = (x as f32 / self.scale, y as f32 / self.scale);
            rows.iter().find_map(|r| r.parts().iter().position(|p| p.has(x, y)).map(|i| (r.item, i)))
        };
        match e {
            Ev::Move(x, y) => {
                let hot = find(x, y);
                if hot != self.hot { self.hot = hot; self.dirty = true; }
            }
            Ev::Leave => { self.hot = None; self.dirty = true; }
            Ev::Click(x, y) => {
                self.focus = None;
                self.dirty = true;
                if let Some((i, p)) = find(x, y) { return act(i, p, c, f); }
            }
            Ev::Key(k) => return self.key(VIRTUAL_KEY(k), &rows, c, f),
            Ev::Dpi(r) => unsafe {
                let _ = SetWindowPos(self.hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
                // Đo lại phần bên trong khung, để không lệch dần sau nhiều lần đổi màn hình.
                let mut c = RECT::default();
                if GetClientRect(self.hwnd, &mut c).is_ok() && c.right > 0 { self.scale = (c.right as f32 / W).min(c.bottom as f32 / H); }
                if let Err(e) = self.attach(gpu) { crate::log::line(&format!("Không vẽ lại được cài đặt: {e}")); }
            },
            Ev::Paint => self.dirty = true,
            Ev::Close => return Some(Action::Close),
        }
        None
    }

    fn key(&mut self, k: VIRTUAL_KEY, rows: &[Row], c: &Config, f: &Facts) -> Option<Action> {
        let n = rows.len();
        let back = k == VK_UP || (k == VK_TAB && unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0);
        self.dirty = true;
        match k {
            VK_ESCAPE => return Some(Action::Close),
            VK_TAB | VK_UP | VK_DOWN => {
                self.focus = Some(match self.focus { None => if back { n - 1 } else { 0 }, Some(i) => (i + if back { n - 1 } else { 1 }) % n });
            }
            VK_SPACE | VK_RETURN | VK_LEFT | VK_RIGHT => {
                let r = &rows[self.focus?];
                let side = matches!(k, VK_LEFT | VK_RIGHT);
                let part = match (&r.kind, side) {
                    (Kind::Choice(o, at), true) => if k == VK_LEFT { at.checked_sub(1)? } else { Some(at + 1).filter(|i| *i < o.len())? },
                    (Kind::Step(_), true) => (k == VK_RIGHT) as usize,
                    (Kind::Toggle(_) | Kind::Button(_) | Kind::Folder(..), false) => 0,
                    _ => return None,
                };
                return act(r.item, part, c, f);
            }
            _ => {}
        }
        None
    }

    pub fn frame(&mut self, gpu: &Gpu, c: &Config, f: &Facts, motion: bool) -> Result<()> {
        let rows = rows(c, f);
        let now = Instant::now();
        let dt = if self.animating { (now - self.last).as_secs_f32().min(1.0 / 30.0) } else { 0.0 };
        self.last = now;
        let at = |r: &Row| match r.kind { Kind::Choice(_, i) => i as f32, Kind::Toggle(on) => on as u8 as f32, _ => 0.0 };
        if self.slide.len() != rows.len() { self.slide = rows.iter().map(|r| Spring::at(at(r))).collect(); }
        for (s, r) in self.slide.iter_mut().zip(&rows) {
            s.to(at(r), 0.30, 0.82);
            if !motion { s.snap(); }
            s.step(dt);
            if s.settled(0.002) { s.snap(); }
        }
        self.animating = self.slide.iter().any(|s| s.x != s.target);
        self.dirty = false;
        let Some(surface) = &self.surface else { return Ok(()) };
        let p = if self.dark { &DARK } else { &LIGHT };
        gpu.panel(surface, self.scale, p.back, |g| self.paint(g, p, &rows))
    }

    fn paint(&self, g: &Painter, p: &Palette, rows: &[Row]) {
        g.from_left();
        for (x, y, n, title) in [(EDGE, TOP, 7.0, tr!("Giao diện", "Appearance")), (EDGE + COL + 16.0, TOP, 7.0, tr!("Hiện trên đảo", "Shown on the island")), (EDGE, SYSTEM, 5.0, tr!("Hệ thống", "System")), (EDGE + COL + 16.0, SYSTEM, 5.0, "")] {
            g.text(title, Font::BodyBold, R { x: x + 4.0, y, w: COL, h: HEAD - 4.0 }, p.text, 0.95);
            g.rrect(R { x, y: y + HEAD, w: COL, h: n * ROW }, 10.0, p.card.0, p.card.1);
        }
        g.text(concat!("DynamicWindows ", env!("CARGO_PKG_VERSION")), Font::Body, R { x: EDGE + 4.0, y: H - 50.0, w: 300.0, h: 40.0 }, p.text, 0.55);
        for (i, r) in rows.iter().enumerate() {
            let parts = r.parts();
            let hot = |n: usize| self.hot == Some((r.item, n));
            g.text(r.label, Font::Body, R { x: r.r.x + 14.0, w: if matches!(r.kind, Kind::Toggle(_)) { COL - 80.0 } else { 120.0 }, ..r.r }, p.text, 0.92);
            match &r.kind {
                Kind::Choice(o, on) => {
                    let first = parts[0];
                    let all = R { w: first.w * parts.len() as f32, ..first };
                    g.rrect(all, 8.0, p.text, 0.08);
                    g.rrect(R { x: first.x + first.w * self.slide[i].x, ..first }.inset(2.0), 6.5, p.accent, 1.0);
                    for (n, (t, r)) in o.iter().zip(&parts).enumerate() {
                        // Chữ đổi màu theo đúng lúc ô chọn trượt tới.
                        let near = 1.0 - (self.slide[i].x - n as f32).abs().min(1.0);
                        if hot(n) && n != *on { g.rrect(r.inset(2.0), 6.5, p.text, 0.08); }
                        if near < 1.0 { g.text(t, Font::Mid, *r, p.text, 0.9 * (1.0 - near)); }
                        if near > 0.0 { g.text(t, Font::Mid, *r, p.on_accent, near); }
                    }
                }
                Kind::Toggle(_) => {
                    let t = R { x: r.r.x + COL - 12.0 - 42.0, y: r.r.y + (ROW - 22.0) / 2.0, w: 42.0, h: 22.0 };
                    let f = self.slide[i].x.clamp(0.0, 1.0);
                    g.rrect(t, 11.0, p.text, (if hot(0) { 0.26 } else { 0.18 }) * (1.0 - f));
                    g.rrect(t, 11.0, p.accent, f);
                    g.circle(t.x + 11.0 + 20.0 * self.slide[i].x, t.y + 11.0, if hot(0) { 8.0 } else { 7.2 }, p.knob, 1.0);
                }
                Kind::Step(value) => {
                    for (n, icon) in ["\u{E76B}", "\u{E76C}"].iter().enumerate() {
                        g.rrect(parts[n], 8.0, p.text, if hot(n) { 0.18 } else { 0.08 });
                        g.text(icon, Font::IconTiny, parts[n], p.text, 0.9);
                    }
                    g.text(value, Font::Mid, R { x: parts[0].x + 34.0, w: parts[1].x - parts[0].x - 38.0, ..parts[0] }, p.text, 0.9);
                }
                Kind::Folder(t, _) => {
                    for (n, b) in parts.iter().enumerate() { g.rrect(*b, 8.0, p.text, if hot(n) { 0.18 } else { 0.08 }); }
                    g.text("\u{E8B7}", Font::IconSmall, R { x: parts[0].x + 4.0, w: 28.0, ..parts[0] }, p.text, 0.8);
                    g.text(t, Font::Body, R { x: parts[0].x + 36.0, w: parts[0].w - 44.0, ..parts[0] }, p.text, 0.92);
                    if let Some(x) = parts.get(1) { g.text("\u{E777}", Font::IconTiny, *x, p.text, 0.9); }
                }
                Kind::Button(t) => {
                    g.rrect(parts[0], 8.0, p.text, if hot(0) { 0.18 } else { 0.08 });
                    g.text(t, Font::Mid, parts[0], p.text, 0.92);
                }
            }
            if self.focus == Some(i) { g.outline(r.r.inset(3.0), 8.0, 2.0, p.accent, 1.0); }
        }
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        self.surface = None;
        unsafe { let _ = DestroyWindow(self.hwnd); }
        EVENTS.with_borrow_mut(|q| q.clear());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts() -> Facts {
        Facts { monitors: vec![("".into(), "Màn hình chính".into()), ("a".into(), "Màn hình 2".into())], autostart: false }
    }

    #[test]
    fn controls_fit_the_window_without_overlapping() {
        let c = Config { save_to: "D:\\a".into(), save_files: "D:\\b".into(), ..Default::default() };
        let all: Vec<(Item, R)> = rows(&c, &facts()).iter().flat_map(|r| r.parts().into_iter().map(|p| (r.item, p)).collect::<Vec<_>>()).collect();
        for (i, (a, r)) in all.iter().enumerate() {
            assert!(r.x >= EDGE && r.x + r.w <= W - EDGE + 0.01 && r.y >= 0.0 && r.y + r.h <= H, "{a:?} {r:?}");
            for (b, s) in &all[i + 1..] {
                assert!(r.x + r.w <= s.x + 0.01 || s.x + s.w <= r.x + 0.01 || r.y + r.h <= s.y + 0.01 || s.y + s.h <= r.y + 0.01, "{a:?} {b:?}");
            }
        }
    }

    #[test]
    fn actions_change_only_what_was_clicked() {
        let (c, f) = (Config::default(), facts());
        let change = |i, p| match act(i, p, &c, &f) { Some(Action::Change(n)) => n, _ => panic!("{i:?}") };
        assert_eq!(change(Item::Glass, 2), Config { glass: Glass::Frosted, ..c.clone() });
        assert_eq!(change(Item::Music, 0), Config { music: false, ..c.clone() });
        // Lùi hay tới từ màn hình chính đều vòng sang màn hình còn lại.
        assert_eq!(change(Item::Monitor, 0).monitor, "a");
        assert_eq!(change(Item::Monitor, 1).monitor, "a");
        // Nút thứ hai của thư mục lưu trả về mặc định.
        let own = Config { save_to: "D:\\a".into(), ..c.clone() };
        assert!(matches!(act(Item::Save, 1, &own, &f), Some(Action::Change(n)) if n == c));
        assert!(matches!(act(Item::Save, 0, &own, &f), Some(Action::PickFolder { files: false })));
        let both = Config { save_files: "D:\\b".into(), ..own.clone() };
        assert!(matches!(act(Item::Files, 1, &both, &f), Some(Action::Change(n)) if n == own));
        assert!(matches!(act(Item::Files, 0, &both, &f), Some(Action::PickFolder { files: true })));
        assert_eq!((short("D:\\Ảnh").as_str(), short("C:\\Users\\ai đó\\Pictures\\Ảnh mẫu\\").as_str()), ("D:\\Ảnh", "C:\\…\\Ảnh mẫu"));
        // Bấm lại lựa chọn hiện tại thì không có gì đổi.
        assert!(act(Item::Glass, 0, &c, &f).is_none());
    }
}
