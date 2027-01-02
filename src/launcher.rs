//! Bảng ứng dụng thay cho menu Start: ô tìm kiếm, các ứng dụng, và nút nguồn. Chỉ tồn tại khi đang mở.
use crate::apps::{alias, fold, score, Pin};
use crate::dock::Pic;
use crate::glass::Glass;
use crate::gpu::{smooth, Font, Gpu, Painter, Params, Surface};
use crate::power::{self, Do};
use crate::spring::Spring;
use crate::ui::R;
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::time::Instant;
use windows::core::{w, Result};
use windows::Win32::Foundation::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

/// Chừa quanh bảng để đổ bóng.
const EDGE: f32 = 40.0;
const W: f32 = 580.0;
const H: f32 = 452.0;
const PAD: f32 = 18.0;
const TOP: f32 = 76.0;
const COLS: usize = 6;
const ROWS: usize = 4;
const CELL: (f32, f32) = ((W - 2.0 * PAD) / COLS as f32, 90.0);
const WHITE: [f32; 3] = [1.0; 3];
/// Bảng co lại còn chừng này khi chọn cách tắt máy.
const LOW: f32 = 188.0;
/// Nút nguồn, cạnh ô gõ.
const PLUG: R = R { x: W - PAD - 44.0, y: PAD, w: 44.0, h: 44.0 };

#[derive(PartialEq)]
pub enum Ev { Char(char), Key(u16), Move(i32, i32), Click(i32, i32), Right(i32, i32), Wheel(i32), Close }

thread_local!(static EVENTS: RefCell<VecDeque<Ev>> = const { RefCell::new(VecDeque::new()) });

pub fn next_event() -> Option<Ev> { EVENTS.with_borrow_mut(|q| q.pop_front()) }

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let push = |e| EVENTS.with_borrow_mut(|q| q.push_back(e));
    let (x, y) = (lp.0 as i16 as i32, (lp.0 >> 16) as i16 as i32);
    match msg {
        WM_CHAR => for c in char::decode_utf16([wp.0 as u16]).flatten() { push(Ev::Char(c)); },
        WM_KEYDOWN => push(Ev::Key(wp.0 as u16)),
        WM_MOUSEMOVE => push(Ev::Move(x, y)),
        WM_LBUTTONUP => push(Ev::Click(x, y)),
        WM_RBUTTONUP => push(Ev::Right(x, y)),
        WM_MOUSEWHEEL => push(Ev::Wheel((wp.0 >> 16) as i16 as i32)),
        WM_ACTIVATE if wp.0 & 0xffff == 0 => push(Ev::Close),
        WM_CLOSE => push(Ev::Close),
        _ => return DefWindowProcW(hwnd, msg, wp, lp),
    }
    LRESULT(0)
}

pub enum Action { Open(String), Power(Do), Close,
    /// Hỏi ứng dụng này làm được gì, và chạy nó bằng quyền quản trị.
    Menu(Pin), Admin(Pin) }

struct App { pin: Pin, key: String, used: u32 }

pub struct Launcher {
    hwnd: HWND,
    surface: Option<Surface>,
    glass: Glass,
    scale: f32,
    query: String,
    apps: Vec<App>,
    ready: bool,
    shown: Vec<usize>,
    pick: usize,
    /// Hàng đầu tiên đang thấy.
    row: usize,
    scroll: Spring,
    open: Spring,
    at: (Spring, Spring),
    /// Bỏ qua vị trí chuột có sẵn lúc vừa mở.
    mouse: Option<(i32, i32)>,
    /// Đang chọn cách tắt máy, các cách có được, và chiều cao hiện giờ của bảng.
    power: bool,
    ways: Vec<Do>,
    way: usize,
    tall: Spring,
    /// Chuột đang nằm trên nút nguồn.
    plug: bool,
    /// Lưu khung kế tiếp ra file (chỉ dùng khi thử nghiệm).
    pub snap: Option<std::path::PathBuf>,
    pub dirty: bool,
    animating: bool,
    last: Instant,
}

impl Launcher {
    /// `x` là trục giữa, `foot` là mép dưới của bảng.
    pub fn open(x: i32, foot: i32, mon: RECT, scale: f32, power: bool) -> Result<Self> {
        unsafe {
            let inst: HINSTANCE = GetModuleHandleW(None)?.into();
            RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(wndproc), hInstance: inst, hCursor: LoadCursorW(None, IDC_ARROW)?, lpszClassName: w!("DynamicWindowsSearch"), ..Default::default() });
            let (cw, ch) = (((W + 2.0 * EDGE) * scale) as i32, ((H + 2.0 * EDGE) * scale) as i32);
            let (left, top) = ((x - cw / 2).max(mon.left), (foot - ch + (EDGE * scale) as i32).max(mon.top));
            let hwnd = CreateWindowExW(WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOPMOST | WS_EX_TOOLWINDOW, w!("DynamicWindowsSearch"), &windows::core::HSTRING::from(tr!("Tìm ứng dụng", "Search apps")), WS_POPUP,
                left, top, cw, ch, None, None, Some(inst), None)?;
            let mut open = Spring::at(0.0);
            open.to(1.0, 0.34, 0.80);
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = SetForegroundWindow(hwnd);
            let _ = SetFocus(Some(hwnd));
            EVENTS.with_borrow_mut(|q| q.clear());
            let area = RECT { left: left - mon.left, top: top - mon.top, right: left - mon.left + cw, bottom: top - mon.top + ch };
            Ok(Self {
                hwnd, surface: None, glass: Glass::new(hwnd, area), scale, query: String::new(), apps: Vec::new(), ready: false, shown: Vec::new(), pick: 0, row: 0,
                scroll: Spring::at(0.0), open, at: (Spring::at(0.0), Spring::at(0.0)), mouse: None, power, ways: power::choices(), way: 0, tall: Spring::at(if power { LOW } else { H }), plug: false, snap: None, dirty: true, animating: true, last: Instant::now(),
            })
        }
    }

    pub fn fill(&mut self, v: Vec<Pin>, dir: &Path) {
        let used = usage(dir);
        self.apps = v.into_iter().map(|pin| App { key: fold(&pin.name), used: used.get(&pin.path).copied().unwrap_or(0), pin }).collect();
        self.ready = true;
        self.search();
    }

    /// Xếp theo độ khớp, rồi theo số lần đã mở, rồi theo tên.
    fn search(&mut self) {
        let q = fold(self.query.trim());
        let mut v: Vec<(i32, usize)> = self.apps.iter().enumerate()
            .filter_map(|(i, a)| score(&a.key, &q).max(score(alias(&a.key), &q).map(|s| s - 5)).map(|s| (s + if q.is_empty() { 0 } else { (a.used as i32).min(25) }, i))).collect();
        v.sort_by(|a, b| b.0.cmp(&a.0).then(self.apps[b.1].used.cmp(&self.apps[a.1].used)).then_with(|| self.apps[a.1].key.cmp(&self.apps[b.1].key)));
        self.shown = v.into_iter().map(|x| x.1).collect();
        (self.pick, self.row) = (0, 0);
        self.scroll.to(0.0, 0.28, 1.0);
        self.dirty = true;
    }

    fn cell(&self, i: usize) -> R { R { x: PAD + (i % COLS) as f32 * CELL.0, y: TOP + (i / COLS) as f32 * CELL.1, w: CELL.0, h: CELL.1 } }

    fn select(&mut self, i: usize) {
        self.pick = i.min(self.shown.len().saturating_sub(1));
        let r = self.pick / COLS;
        self.row = self.row.clamp((r + 1).saturating_sub(ROWS), r);
        self.dirty = true;
    }

    /// Toạ độ chuột tính từ góc trên bên trái của bảng.
    fn local(&self, x: i32, y: i32) -> (f32, f32) { (x as f32 / self.scale - EDGE, y as f32 / self.scale - EDGE - (H - self.tall.x)) }

    fn button(&self, i: usize) -> R {
        let w = (W - 2.0 * PAD) / self.ways.len() as f32;
        R { x: PAD + i as f32 * w, y: TOP, w, h: LOW - TOP - 14.0 }
    }

    fn switch(&mut self, power: bool) { (self.power, self.way, self.dirty) = (power, 0, true); }

    fn find(&self, x: i32, y: i32) -> Option<usize> {
        let (x, y) = self.local(x, y);
        if self.power { return (0..self.ways.len()).find(|i| self.button(*i).has(x, y)); }
        if !(TOP..TOP + ROWS as f32 * CELL.1).contains(&y) || x < PAD || x >= W - PAD { return None; }
        let i = ((y - TOP) / CELL.1) as usize * COLS + ((x - PAD) / CELL.0) as usize + self.row * COLS;
        (i < self.shown.len()).then_some(i)
    }

    /// Lấy lại bàn phím sau khi menu đóng.
    pub fn front(&self) { unsafe { let _ = SetForegroundWindow(self.hwnd); let _ = SetFocus(Some(self.hwnd)); } }

    fn go(&self) -> Option<Action> {
        // Ctrl + Shift + Enter hoặc bấm chuột, như trong menu Start.
        if let Some(i) = self.shown.get(self.pick).filter(|_| !self.power && boss()) { return Some(Action::Admin(self.apps[*i].pin.clone())); }
        if self.power { return self.ways.get(self.way).map(|w| Action::Power(*w)); }
        if let Some(i) = self.shown.get(self.pick) { return Some(Action::Open(self.apps[*i].pin.path.clone())); }
        let q = self.query.trim();
        if q.is_empty() || !self.ready { return None; }
        let q: String = q.bytes().map(|b| if b.is_ascii_alphanumeric() { (b as char).to_string() } else { format!("%{b:02X}") }).collect();
        Some(Action::Open(format!("https://www.google.com/search?q={q}")))
    }

    pub fn handle(&mut self, e: Ev) -> Option<Action> {
        match e {
            Ev::Close => return Some(Action::Close),
            Ev::Char('\u{8}') => { self.query.pop(); self.search(); }
            Ev::Char('\u{7f}') => { self.query.clear(); self.search(); }
            // Gõ chữ là muốn tìm ứng dụng.
            Ev::Char(c) if !c.is_control() && self.query.chars().count() < 60 => { self.switch(false); self.query.push(c); self.search(); }
            Ev::Char(_) => {}
            Ev::Key(k) if self.power => match VIRTUAL_KEY(k) {
                VK_ESCAPE | VK_TAB | VK_UP => self.switch(false),
                VK_RETURN => return self.go(),
                VK_RIGHT => (self.way, self.dirty) = ((self.way + 1).min(self.ways.len() - 1), true),
                VK_LEFT => (self.way, self.dirty) = (self.way.saturating_sub(1), true),
                _ => {}
            },
            Ev::Key(k) => match VIRTUAL_KEY(k) {
                VK_TAB => self.switch(true),
                VK_ESCAPE => {
                    if self.query.is_empty() { return Some(Action::Close); }
                    self.query.clear();
                    self.search();
                }
                VK_RETURN => return self.go(),
                VK_RIGHT => self.select(self.pick + 1),
                VK_LEFT => self.select(self.pick.saturating_sub(1)),
                VK_DOWN => self.select(self.pick + COLS),
                VK_UP => self.select(if self.pick >= COLS { self.pick - COLS } else { self.pick }),
                _ => {}
            },
            Ev::Move(x, y) => if self.mouse.replace((x, y)).is_some_and(|m| m != (x, y)) {
                let (dx, dy) = self.local(x, y);
                let plug = PLUG.has(dx, dy);
                if plug != self.plug { (self.plug, self.dirty) = (plug, true); }
                if let Some(i) = self.find(x, y) {
                    let at = if self.power { &mut self.way } else { &mut self.pick };
                    if *at != i { (*at, self.dirty) = (i, true); }
                }
            },
            Ev::Click(x, y) => {
                let (dx, dy) = self.local(x, y);
                if !(0.0..W).contains(&dx) || !(0.0..self.tall.x).contains(&dy) { return Some(Action::Close); }
                if PLUG.has(dx, dy) { self.switch(!self.power); return None; }
                // Bảng còn đang co giãn thì các nút chưa đứng yên: chưa nhận, để không bấm nhầm vào tắt máy.
                if (self.tall.x - if self.power { LOW } else { H }).abs() > 6.0 { return None; }
                if let Some(i) = self.find(x, y) { *if self.power { &mut self.way } else { &mut self.pick } = i; return self.go(); }
                if !self.power && self.shown.is_empty() && dy > TOP { return self.go(); }
            }
            Ev::Right(x, y) => if let Some(i) = self.find(x, y).filter(|_| !self.power) {
                (self.pick, self.dirty) = (i, true);
                return Some(Action::Menu(self.apps[self.shown[i]].pin.clone()));
            },
            Ev::Wheel(_) if self.power => {}
            Ev::Wheel(d) => {
                let last = self.shown.len().div_ceil(COLS).saturating_sub(ROWS);
                self.row = if d > 0 { self.row.saturating_sub(1) } else { (self.row + 1).min(last) };
                self.dirty = true;
            }
        }
        None
    }

    /// Đang đứng ở trang đầu, chưa gõ gì.
    pub fn fresh(&self) -> bool { self.ready && self.query.is_empty() && self.row == 0 }

    /// Biểu tượng cần có để vẽ màn hình hiện tại.
    pub fn visible(&self) -> Vec<String> {
        self.shown.iter().skip(self.row * COLS).take(COLS * ROWS).map(|i| self.apps[*i].pin.path.clone()).collect()
    }

    pub fn waitable(&self) -> Option<HANDLE> { self.surface.as_ref().filter(|_| self.dirty || self.animating).map(|s| s.waitable) }

    pub fn needs_surface(&self) -> bool { self.surface.is_none() }

    /// Lấy ảnh nền mới nếu có.
    pub fn poll(&mut self, gpu: &Gpu, liquid: bool) {
        self.glass.set(gpu, liquid, true);
        self.dirty |= self.glass.poll(gpu);
        if self.glass.turning() && !self.animating { (self.animating, self.last) = (true, Instant::now()); }
    }

    pub fn frame(&mut self, gpu: &Gpu, pics: &HashMap<String, Pic>, tint: f32, motion: bool, liquid: bool) -> Result<()> {
        if self.surface.is_none() {
            let size = (((W + 2.0 * EDGE) * self.scale) as u32, ((H + 2.0 * EDGE) * self.scale) as u32);
            self.surface = Some(gpu.surface(self.hwnd, size, true)?);
        }
        self.poll(gpu, liquid);
        let now = Instant::now();
        let dt = if self.animating { (now - self.last).as_secs_f32().min(1.0 / 30.0) } else { 0.0 };
        self.last = now;
        let c = self.cell(self.pick);
        self.at.0.to(c.x, 0.18, 0.9);
        self.at.1.to(c.y, 0.18, 0.9);
        self.tall.to(if self.power { LOW } else { H }, 0.34, 0.88);
        self.scroll.to(self.row as f32 * CELL.1, 0.26, 1.0);
        let mut still = self.glass.step(dt, motion);
        for (s, eps) in [(&mut self.open, 0.002), (&mut self.scroll, 0.1), (&mut self.tall, 0.1), (&mut self.at.0, 0.1), (&mut self.at.1, 0.1)] {
            if motion { s.step(dt); } else { s.snap(); }
            if s.settled(eps) { s.snap(); } else { still = false; }
        }
        self.animating = !still;
        self.dirty = false;
        let (s, k) = (self.scale, self.surface.as_ref().unwrap());
        let o = self.open.x;
        // Bảng mọc lên từ thanh ứng dụng.
        let half = [W / 2.0 * s * (0.90 + 0.10 * o), self.tall.x / 2.0 * s * (0.86 + 0.14 * o)];
        let p = Params {
            canvas: [k.size.0 as f32, k.size.1 as f32],
            center: [k.size.0 as f32 / 2.0, k.size.1 as f32 - EDGE * s - half[1] + (1.0 - o) * 18.0 * s],
            half, radius: 28.0 * s, scale: s, frost_tint: tint, open: 0.8, liquid: self.glass.amount(), ..Default::default()
        };
        let snap = self.snap.take();
        gpu.draw(k, &p, self.glass.back(), snap.as_deref(), |g| self.paint(g, pics, o.clamp(0.0, 1.0)))
    }

    fn paint(&self, g: &Painter, pics: &HashMap<String, Pic>, a: f32) {
        g.centred(W, 1.0);
        // 0 là đang tìm ứng dụng, 1 là đang chọn cách tắt máy.
        let k = ((H - self.tall.x) / (H - LOW)).clamp(0.0, 1.0);
        let (all, low) = (a, a * smooth(0.5, 1.0, k));
        let lit = if self.power { 0.26 } else if self.plug { 0.20 } else { 0.11 };
        g.rrect(PLUG, 14.0, WHITE, lit * all);
        g.text("\u{E7E8}", Font::Icon, PLUG, WHITE, 0.9 * all);
        if low > 0.01 {
            g.text(tr!("Nguồn", "Power"), Font::Title, R { x: PAD + 8.0, y: PAD, w: 300.0, h: 44.0 }, WHITE, low);
            for (i, w) in self.ways.iter().enumerate() {
                let r = self.button(i);
                if i == self.way { g.rrect(r.inset(3.0), 16.0, WHITE, 0.14 * low); }
                let c = R { x: r.x + (r.w - 46.0) / 2.0, y: r.y + 12.0, w: 46.0, h: 46.0 };
                g.rrect(c, 23.0, WHITE, 0.13 * low);
                g.text(w.glyph(), Font::IconBig, c, WHITE, 0.95 * low);
                g.text(w.name(), Font::Mid, R { x: r.x, y: r.y + 64.0, w: r.w, h: 22.0 }, WHITE, 0.92 * low);
            }
        }
        let a = a * (1.0 - smooth(0.0, 0.5, k));
        if a < 0.01 { return; }
        let field = R { x: PAD, y: PAD, w: W - 2.0 * PAD - 54.0, h: 44.0 };
        g.rrect(field, 14.0, WHITE, 0.11 * a);
        g.text("\u{E721}", Font::IconSmall, R { x: field.x + 6.0, w: 32.0, ..field }, WHITE, 0.8 * a);
        let line = R { x: field.x + 44.0, w: field.w - 56.0, ..field };
        if self.query.is_empty() {
            g.text(tr!("Gõ tên ứng dụng, không cần dấu", "Type an app name"), Font::BodyBold, line, WHITE, 0.42 * a);
        } else {
            g.text(&self.query, Font::BodyBold, line, WHITE, a);
        }
        let caret = if self.query.is_empty() { 0.0 } else { g.measure(&self.query, Font::BodyBold).min(line.w) + 1.5 };
        g.rrect(R { x: line.x + caret - 1.0, y: field.y + 12.0, w: 1.6, h: 20.0 }, 0.8, WHITE, 0.85 * a);

        let grid = R { x: 0.0, y: TOP, w: W, h: (ROWS as f32 * CELL.1).min(self.tall.x - TOP - 14.0) };
        if self.shown.is_empty() {
            let t = if !self.ready { tr!("Đang tìm các ứng dụng…", "Looking for apps…").to_string() } else { trf!("Không có ứng dụng nào khớp. Nhấn Enter để tìm “{}” trên web.", "No matching apps. Press Enter to search the web for “{}”.", self.query.trim()) };
            g.text(&t, Font::Mid, R { h: 60.0, ..grid }, WHITE, 0.7 * a);
            return;
        }
        g.clipped(grid, || {
            let up = self.scroll.x;
            let sel = R { x: self.at.0.x, y: self.at.1.x - up, w: CELL.0, h: CELL.1 };
            g.rrect(sel.inset(3.0), 14.0, WHITE, 0.14 * a);
            let first = (up / CELL.1) as usize * COLS;
            for (n, i) in self.shown.iter().enumerate().skip(first).take(COLS * (ROWS + 1)) {
                let (c, app) = (self.cell(n), &self.apps[*i]);
                let y = c.y - up;
                let r = R { x: c.x + (CELL.0 - 42.0) / 2.0, y: y + 11.0, w: 42.0, h: 42.0 };
                match pics.get(&app.pin.path) {
                    Some(Pic::Ready(b)) => g.bitmap(b, r, a),
                    _ => g.rrect(r, 11.0, WHITE, 0.10 * a),
                }
                g.text(&app.pin.name, Font::Tiny, R { x: c.x + 5.0, y: y + 58.0, w: CELL.0 - 10.0, h: 20.0 }, WHITE, 0.88 * a);
            }
        });
    }
}

impl Drop for Launcher {
    fn drop(&mut self) {
        self.surface = None;
        unsafe { let _ = DestroyWindow(self.hwnd); }
        EVENTS.with_borrow_mut(|q| q.clear());
    }
}

/// Đang giữ Ctrl + Shift: muốn chạy bằng quyền quản trị.
pub fn boss() -> bool { unsafe { GetAsyncKeyState(VK_CONTROL.0 as i32) < 0 && GetAsyncKeyState(VK_SHIFT.0 as i32) < 0 } }

fn usage(dir: &Path) -> HashMap<String, u32> {
    std::fs::read_to_string(dir.join("usage.txt")).unwrap_or_default().lines()
        .filter_map(|l| l.split_once('\t')).filter_map(|(n, p)| Some((p.to_string(), n.parse().ok()?))).collect()
}

/// Nhớ ứng dụng nào hay được mở, chỉ lưu trên máy này.
pub fn count(dir: &Path, path: &str) {
    if path.starts_with("http") { return; }
    let mut u = usage(dir);
    *u.entry(path.into()).or_insert(0) += 1;
    let t: String = u.iter().map(|(p, n)| format!("{n}\t{p}\n")).collect();
    let _ = std::fs::write(dir.join("usage.txt"), t);
}
