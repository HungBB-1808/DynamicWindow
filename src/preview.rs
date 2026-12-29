//! Bảng xem trước các cửa sổ của một ứng dụng, hiện khi rê chuột vào biểu tượng của nó.
//!
//! Hình trong bảng là hình sống do Windows chiếu thẳng từ cửa sổ thật, không chép điểm ảnh nào. Nó nằm
//! trong một lớp riêng ngay trên mặt kính, cùng một cửa sổ. Bảng chỉ tồn tại khi đang mở.
use crate::bloom::{self, Measure, Project};
use crate::dock::Pic;
use crate::glass::Glass;
use crate::gpu::{Font, Gpu, Params, Surface};
use crate::spring::Spring;
use crate::ui::R;
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::time::Instant;
use windows::core::{w, Interface, Result, BOOL};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::DirectComposition::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

/// Chừa quanh bảng cho bóng đổ.
const EDGE: f32 = 32.0;
const PAD: f32 = 7.0;
/// Viền quanh hình trong mỗi ô, và hàng tên cửa sổ phía trên.
const RIM: f32 = 7.0;
const HEAD: f32 = 26.0;
/// Cỡ hình lớn nhất, và ô hẹp nhất.
const PIC: (f32, f32) = (216.0, 128.0);
const SLIM: f32 = 112.0;
/// Từ đáy bảng xuống tới thanh.
pub const LIFT: f32 = 10.0;
const WHITE: [f32; 3] = [1.0; 3];

pub enum Ev { Move(i32, i32), Leave, Up(i32, i32), Middle(i32, i32) }

pub enum Act { Pick(HWND), Shut(HWND) }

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
        WM_LBUTTONUP => push(Ev::Up(x, y)),
        WM_MBUTTONUP => push(Ev::Middle(x, y)),
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        _ => return DefWindowProcW(hwnd, msg, wp, lp),
    }
    LRESULT(0)
}

/// Chỗ của một cửa sổ trong bảng: cả ô, và hình bên trong. Gốc là góc trên trái của bảng.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Cell { all: R, pic: R }

impl Cell {
    fn cross(&self) -> R { R { x: self.all.x + self.all.w - HEAD, y: self.all.y + 1.0, w: HEAD - 2.0, h: HEAD - 2.0 } }
}

/// Xếp các cửa sổ cỡ `sizes` thành một hàng rộng không quá `room`: chật thì thu nhỏ hình, vẫn chật thì
/// bớt những cửa sổ cuối, là cửa sổ lâu chưa dùng nhất. Trả về các ô và cỡ của bảng.
fn arrange(sizes: &[(f32, f32)], room: f32) -> (Vec<Cell>, f32, f32) {
    let row = |sizes: &[(f32, f32)], k: f32| {
        let fit: Vec<(f32, f32)> = sizes.iter().map(|&(w, h)| {
            if w < 40.0 || h < 20.0 { return (PIC.0 * 0.7 * k, PIC.1 * 0.7 * k); }
            let s = (PIC.0 * k / w).min(PIC.1 * k / h).min(1.0);
            (w * s, h * s)
        }).collect();
        let tall = fit.iter().map(|f| f.1).fold(0.0, f32::max);
        let mut x = PAD;
        let cells: Vec<Cell> = fit.iter().map(|f| {
            let all = R { x, y: PAD, w: f.0.max(SLIM * k) + 2.0 * RIM, h: HEAD + tall + RIM };
            x += all.w;
            Cell { all, pic: R { x: all.x + (all.w - f.0) / 2.0, y: PAD + HEAD + (tall - f.1) / 2.0, w: f.0, h: f.1 } }
        }).collect();
        (cells, x + PAD, HEAD + tall + RIM + 2.0 * PAD)
    };
    let k = (0..=5).map(|i| 1.0 - i as f32 * 0.1).find(|k| row(sizes, *k).1 <= room).unwrap_or(0.5);
    let mut n = sizes.len();
    while n > 1 && row(&sizes[..n], k).1 > room { n -= 1; }
    row(&sizes[..n], k)
}

/// Đồ nghề chiếu hình cửa sổ. Không có thì bảng vẫn dùng được, chỉ thay hình bằng biểu tượng.
struct Lens { dev: IDCompositionDesktopDevice, project: Project, _target: IDCompositionTarget, root: IDCompositionVisual2, fade: IDCompositionEffectGroup, clip: IDCompositionRectangleClip }

impl Lens {
    fn new(over: HWND, project: Project) -> Result<Self> {
        unsafe {
            let dev: IDCompositionDesktopDevice = DCompositionCreateDevice3(None::<&windows::core::IUnknown>)?;
            let target = dev.CreateTargetForHwnd(over, true)?;
            let (root, fade, clip) = (dev.CreateVisual()?, dev.CreateEffectGroup()?, dev.CreateRectangleClip()?);
            root.SetEffect(&fade)?;
            root.SetClip(&clip)?;
            target.SetRoot(&root)?;
            Ok(Self { dev, project, _target: target, root, fade, clip })
        }
    }

    fn shoot(&self, over: HWND, from: HWND, size: SIZE, (w, h): (i32, i32), radius: f32) -> Result<Shot> {
        unsafe {
            let (x, y) = bloom::rim(from);
            let p = DWM_THUMBNAIL_PROPERTIES {
                dwFlags: DWM_TNP_VISIBLE | DWM_TNP_RECTDESTINATION | DWM_TNP_RECTSOURCE | DWM_TNP_OPACITY,
                rcDestination: RECT { left: 0, top: 0, right: w, bottom: h }, rcSource: RECT { left: x, top: y, right: x + size.cx, bottom: y + size.cy },
                opacity: 255, fVisible: true.into(), ..Default::default()
            };
            let (mut o, mut id) = (std::ptr::null_mut(), 0);
            (self.project)(over, from, 2, &p, self.dev.as_raw(), &mut o, &mut id).ok()?;
            let picture: IDCompositionVisual = windows::core::IUnknown::from_raw(o).cast().inspect_err(|_| { let _ = DwmUnregisterThumbnail(id); })?;
            let make = || -> Result<IDCompositionVisual2> {
                let (holder, clip) = (self.dev.CreateVisual()?, self.dev.CreateRectangleClip()?);
                round(&clip, [0.0, 0.0, w as f32, h as f32], radius)?;
                holder.SetClip(&clip)?;
                holder.SetBorderMode(DCOMPOSITION_BORDER_MODE_SOFT)?;
                holder.AddVisual(&picture, false, None)?;
                self.root.AddVisual(&holder, false, None)?;
                Ok(holder)
            };
            match make() { Ok(holder) => Ok(Shot { id, holder }), Err(e) => { let _ = DwmUnregisterThumbnail(id); Err(e) } }
        }
    }
}

unsafe fn round(c: &IDCompositionRectangleClip, [l, t, r, b]: [f32; 4], radius: f32) -> Result<()> {
    c.SetLeft2(l)?; c.SetTop2(t)?; c.SetRight2(r)?; c.SetBottom2(b)?;
    c.SetTopLeftRadiusX2(radius)?; c.SetTopLeftRadiusY2(radius)?; c.SetTopRightRadiusX2(radius)?; c.SetTopRightRadiusY2(radius)?;
    c.SetBottomLeftRadiusX2(radius)?; c.SetBottomLeftRadiusY2(radius)?; c.SetBottomRightRadiusX2(radius)?; c.SetBottomRightRadiusY2(radius)
}

struct Shot { id: isize, holder: IDCompositionVisual2 }

struct Card { hwnd: HWND, title: String, size: SIZE, cell: Cell, shot: Option<Shot> }

pub struct Preview {
    view: HWND,
    touch: HWND,
    surface: Option<Surface>,
    glass: Glass,
    lens: Option<Lens>,
    tools: Option<(Project, Measure)>,
    scale: f32,
    /// Mép trái và bề ngang của cửa sổ vẽ.
    left: i32,
    size: (u32, u32),
    /// Đáy bảng trên màn hình.
    foot: i32,
    /// Vùng nhận chuột (trái, trên, phải) trên màn hình, và chuột có đang ở trong đó không.
    grip: (i32, i32, i32),
    inside: bool,
    /// Đang xem ứng dụng nào.
    pub path: String,
    cards: Vec<Card>,
    /// Ô dưới chuột, và chuột có ở đúng nút đóng không.
    hot: Option<(usize, bool)>,
    /// Tâm (tính từ mép trái cửa sổ vẽ), bề ngang và chiều cao của bảng.
    mid: Spring,
    wide: Spring,
    tall: Spring,
    show: Spring,
    /// Nội dung mới hiện dần sau khi chuyển ứng dụng.
    fresh: Spring,
    pub dirty: bool,
    animating: bool,
    last: Instant,
    pub snap: Option<std::path::PathBuf>,
}

impl Preview {
    /// `span`: bề ngang cả thanh; bảng có thể trượt tới bất cứ biểu tượng nào trên đó.
    pub fn open(mon: RECT, foot: i32, scale: f32, span: f32) -> Result<Self> {
        unsafe {
            let cw = (((span + 480.0).max(900.0) * scale) as i32).min(mon.right - mon.left) & !1;
            let ch = ((PIC.1 + HEAD + RIM + 2.0 * PAD + 2.0 * EDGE) * scale) as i32;
            let (left, top) = ((mon.left + mon.right - cw) / 2, foot + (EDGE * scale) as i32 - ch);
            let inst: HINSTANCE = GetModuleHandleW(None)?.into();
            RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(wndproc), hInstance: inst, hCursor: LoadCursorW(None, IDC_ARROW)?, lpszClassName: w!("DynamicWindowsPreview"), ..Default::default() });
            let make = |ex: WINDOW_EX_STYLE, x, y, w, h| CreateWindowExW(ex | WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                w!("DynamicWindowsPreview"), w!("Preview"), WS_POPUP, x, y, w, h, None, None, Some(inst), None);
            let view = make(WS_EX_LAYERED | WS_EX_TRANSPARENT, left, top, cw, ch)?;
            let touch = make(WINDOW_EX_STYLE(0), left, top, 1, 1).inspect_err(|_| { let _ = DestroyWindow(view); })?;
            let _ = SetLayeredWindowAttributes(view, COLORREF(0), 0, LWA_ALPHA);
            let _ = ShowWindow(view, SW_SHOWNOACTIVATE);
            EVENTS.with_borrow_mut(|q| q.clear());
            let area = RECT { left: left - mon.left, top: top - mon.top, right: left - mon.left + cw, bottom: top - mon.top + ch };
            Ok(Self {
                view, touch, surface: None, glass: Glass::new(view, area), lens: None, tools: bloom::tools().ok(), scale, left, size: (cw as u32, ch as u32), foot, grip: (0, 0, 0), inside: false,
                path: String::new(), cards: Vec::new(), hot: None, mid: Spring::at(0.0), wide: Spring::at(0.0), tall: Spring::at(0.0), show: Spring::at(0.0), fresh: Spring::at(0.0),
                dirty: true, animating: true, last: Instant::now(), snap: None,
            })
        }
    }

    /// Xem các cửa sổ `wins` của ứng dụng `path`, có biểu tượng nằm ở `x` trên màn hình.
    pub fn aim(&mut self, path: &str, x: i32, wins: &[HWND]) {
        let first = self.wide.x == 0.0;
        self.path = path.into();
        (self.hot, self.inside) = (None, false);
        self.drop_shots();
        self.cards.clear();
        self.mid.to((x - self.left) as f32 / self.scale, 0.30, 0.90);
        self.fill(wins);
        self.show.to(1.0, 0.20, 1.0);
        self.fresh = Spring::at(0.0);
        self.fresh.to(1.0, 0.22, 1.0);
        if first { for s in [&mut self.mid, &mut self.wide, &mut self.tall, &mut self.fresh] { s.snap(); } }
    }

    /// Có cửa sổ vừa mở thêm, đóng lại hoặc đổi tên. Các ô còn lại giữ nguyên thứ tự.
    pub fn update(&mut self, wins: &[HWND]) {
        let mut v: Vec<HWND> = self.cards.iter().map(|c| c.hwnd).filter(|h| wins.contains(h)).collect();
        let more: Vec<HWND> = wins.iter().copied().filter(|h| !v.contains(h)).collect();
        v.extend(more);
        self.fill(&v);
    }

    fn fill(&mut self, wins: &[HWND]) {
        let measure = |h: HWND| {
            let mut z = SIZE::default();
            if let Some((_, m)) = &self.tools { unsafe { let _ = m(h, BOOL(0), &mut z); } }
            z
        };
        let sizes: Vec<SIZE> = wins.iter().map(|h| measure(*h)).collect();
        let room = self.size.0 as f32 / self.scale - 2.0 * EDGE;
        let (cells, wide, tall) = arrange(&sizes.iter().map(|z| (z.cx as f32 / self.scale, z.cy as f32 / self.scale)).collect::<Vec<_>>(), room);
        let cards: Vec<Card> = wins.iter().zip(sizes).zip(cells).map(|((h, size), cell)| Card { hwnd: *h, title: crate::apps::title(*h), size, cell, shot: None }).collect();
        let same = cards.len() == self.cards.len() && cards.iter().zip(&self.cards).all(|(a, b)| a.hwnd == b.hwnd && a.cell == b.cell && a.size == b.size);
        if same {
            for (old, new) in self.cards.iter_mut().zip(cards) { old.title = new.title; }
        } else {
            self.drop_shots();
            self.cards = cards;
            self.hot = None;
        }
        self.wide.to(wide, 0.30, 0.90);
        self.tall.to(tall, 0.30, 0.90);
        // Bảng không lòi ra ngoài phần vẽ được.
        let (half, all) = (wide / 2.0 + EDGE / 2.0, self.size.0 as f32 / self.scale);
        self.mid.target = self.mid.target.clamp(half, (all - half).max(half));
        self.place();
        self.wake();
    }

    fn drop_shots(&mut self) {
        for s in self.cards.iter_mut().filter_map(|c| c.shot.take()) {
            unsafe {
                if let Some(l) = &self.lens { let _ = l.root.RemoveVisual(&s.holder); }
                let _ = DwmUnregisterThumbnail(s.id);
            }
        }
    }

    /// Góc trên trái và mép phải của bảng trên màn hình, lúc đã đứng yên.
    fn body(&self) -> (i32, i32, i32) {
        let s = self.scale;
        let (w, h) = ((self.wide.target * s) as i32, (self.tall.target * s) as i32);
        let x = self.left + (self.mid.target * s) as i32 - w / 2;
        (x, self.foot - h, x + w)
    }

    /// Vùng nhận chuột: cả bảng, kéo dài xuống sát thanh để chuột đi lên không bị hụt. Chuột đang ở trong
    /// thì vùng này không co lại, để đóng một cửa sổ xong bảng vẫn còn đó.
    fn place(&mut self) {
        let (b, g) = (self.body(), self.grip);
        self.grip = if self.inside { (b.0.min(g.0), b.1.min(g.1), b.2.max(g.2)) } else { b };
        let (l, t, r) = self.grip;
        unsafe { let _ = SetWindowPos(self.touch, Some(HWND_TOPMOST), l, t, r - l, self.foot + (LIFT * self.scale) as i32 - t, SWP_NOACTIVATE | SWP_SHOWWINDOW); }
    }

    fn wake(&mut self) {
        if !self.animating { (self.animating, self.last) = (true, Instant::now()); }
        self.dirty = true;
    }

    /// Mờ dần rồi biến mất.
    pub fn leave(&mut self) {
        if self.leaving() { return; }
        self.show.to(0.0, 0.16, 1.0);
        (self.hot, self.inside) = (None, false);
        unsafe { let _ = ShowWindow(self.touch, SW_HIDE); }
        self.wake();
    }

    pub fn leaving(&self) -> bool { self.show.target == 0.0 }
    pub fn gone(&self) -> bool { self.leaving() && self.show.x == 0.0 }

    fn at(&self, x: i32, y: i32) -> Option<(usize, bool)> {
        let b = self.body();
        let (x, y) = ((x + self.grip.0 - b.0) as f32 / self.scale, (y + self.grip.1 - b.1) as f32 / self.scale);
        self.cards.iter().position(|c| c.cell.all.has(x, y)).map(|i| (i, self.cards[i].cell.cross().has(x, y)))
    }

    pub fn handle(&mut self, e: Ev) -> Option<Act> {
        let hot = match e { Ev::Leave => None, Ev::Move(x, y) | Ev::Up(x, y) | Ev::Middle(x, y) => self.at(x, y) };
        let inside = !matches!(e, Ev::Leave);
        if std::mem::replace(&mut self.inside, inside) && !inside && !self.leaving() { self.place(); }
        if hot != self.hot { (self.hot, self.dirty) = (hot, true); }
        let (i, cross) = hot?;
        let h = self.cards[i].hwnd;
        match e {
            Ev::Up(..) if cross => Some(Act::Shut(h)),
            Ev::Up(..) => Some(Act::Pick(h)),
            Ev::Middle(..) => Some(Act::Shut(h)),
            _ => None,
        }
    }

    pub fn waitable(&self) -> Option<HANDLE> { self.surface.as_ref().filter(|_| self.dirty || self.animating).map(|s| s.waitable) }
    pub fn needs_surface(&self) -> bool { self.surface.is_none() }

    pub fn poll(&mut self, gpu: &Gpu, liquid: bool) {
        self.glass.set(gpu, liquid, true);
        self.dirty |= self.glass.poll(gpu);
        if self.glass.turning() { self.wake(); }
    }

    /// Gắn hình sống cho những ô chưa có.
    fn shoot(&mut self) {
        let Some((project, _)) = self.tools else { return };
        if self.lens.is_none() {
            match Lens::new(self.view, project) {
                Ok(l) => self.lens = Some(l),
                Err(e) => { crate::log::line(&format!("Không chiếu được hình cửa sổ: {e}")); self.tools = None; return; }
            }
        }
        let (l, s) = (self.lens.as_ref().unwrap(), self.scale);
        for c in self.cards.iter_mut().filter(|c| c.shot.is_none() && c.size.cx as f32 >= 40.0 * s && c.size.cy as f32 >= 20.0 * s) {
            let to = ((c.cell.pic.w * s).round() as i32, (c.cell.pic.h * s).round() as i32);
            c.shot = l.shoot(self.view, c.hwnd, c.size, to, 8.0 * s).ok();
            if c.shot.is_none() { c.size = SIZE::default(); }
        }
    }

    pub fn frame(&mut self, gpu: &Gpu, pics: &HashMap<String, Pic>, tint: f32, motion: bool, liquid: bool) -> Result<()> {
        if self.surface.is_none() { self.surface = Some(gpu.surface_at(self.view, self.size, true, false)?); }
        self.shoot();
        self.poll(gpu, liquid);
        let now = Instant::now();
        let dt = if self.animating { (now - self.last).as_secs_f32().min(1.0 / 30.0) } else { 0.0 };
        self.last = now;
        let mut still = self.glass.step(dt, motion);
        for (s, eps) in [(&mut self.mid, 0.05), (&mut self.wide, 0.05), (&mut self.tall, 0.05), (&mut self.show, 0.004), (&mut self.fresh, 0.004)] {
            if motion { s.step(dt); } else { s.snap(); }
            if s.settled(eps) { s.snap(); } else { still = false; }
        }
        self.animating = !still;
        self.dirty = false;
        let (s, o) = (self.scale, self.show.x.clamp(0.0, 1.0));
        let half = [self.wide.x / 2.0 * s, self.tall.x / 2.0 * s * (0.94 + 0.06 * o)];
        let foot = self.size.1 as f32 - EDGE * s;
        let center = [(self.mid.x * s).round(), foot - half[1]];
        let p = Params {
            canvas: [self.size.0 as f32, self.size.1 as f32],
            center, half, radius: 20.0 * s, scale: s, frost_tint: tint, open: 0.6, liquid: self.glass.amount(), ..Default::default()
        };
        // Nội dung xếp theo cỡ lúc nghỉ của bảng, nằm giữa bảng trong lúc bảng còn đang nới ra.
        let (wide, a) = (self.wide.target, self.fresh.x.clamp(0.0, 1.0));
        let at = [(center[0] - wide / 2.0 * s).round(), (center[1] - half[1]).round()];
        if let Some(l) = &self.lens {
            unsafe {
                round(&l.clip, [center[0] - half[0], center[1] - half[1], center[0] + half[0], center[1] + half[1]], 20.0 * s)?;
                l.fade.SetOpacity2(a)?;
                for (c, shot) in self.cards.iter().filter_map(|c| c.shot.as_ref().map(|s| (c, s))) {
                    shot.holder.SetOffsetX2(at[0] + (c.cell.pic.x * s).round())?;
                    shot.holder.SetOffsetY2(at[1] + (c.cell.pic.y * s).round())?;
                }
                l.dev.Commit()?;
            }
        }
        let snap = self.snap.take();
        gpu.draw(self.surface.as_ref().unwrap(), &p, self.glass.back(), snap.as_deref(), |g| {
            g.centred(wide, 1.0);
            for (i, c) in self.cards.iter().enumerate() {
                let (r, hot) = (c.cell.all, self.hot.filter(|h| h.0 == i));
                if hot.is_some() { g.rrect(r, 13.0, WHITE, 0.17 * a); }
                let cross = c.cell.cross();
                let end = if hot.is_some() { cross.x } else { r.x + r.w - RIM };
                g.text(&c.title, Font::Tag, R { x: r.x + RIM + 2.0, y: r.y, w: end - r.x - RIM - 4.0, h: HEAD }, WHITE, 0.92 * a);
                if let Some((_, on)) = hot {
                    if on { g.circle(cross.x + cross.w / 2.0, cross.y + cross.h / 2.0, 9.5, [1.0, 0.27, 0.23], a); }
                    g.text("\u{E8BB}", Font::IconTiny, cross, WHITE, if on { 1.0 } else { 0.8 } * a);
                }
                if c.shot.is_some() { g.outline(c.cell.pic.inset(-0.5), 8.5, 1.0, WHITE, 0.20 * a); continue; }
                // Không có hình, thường là cửa sổ được mở ra ở dạng thu nhỏ: thay bằng biểu tượng.
                g.rrect(c.cell.pic, 8.0, WHITE, 0.08 * a);
                let q = c.cell.pic;
                if let Some(Pic::Ready(b)) = pics.get(&self.path) { g.bitmap(b, R { x: q.x + q.w / 2.0 - 20.0, y: q.y + q.h / 2.0 - 20.0, w: 40.0, h: 40.0 }, a); }
            }
        })?;
        unsafe { let _ = SetLayeredWindowAttributes(self.view, COLORREF(0), (o * 255.0).round() as u8, LWA_ALPHA); }
        Ok(())
    }
}

impl Drop for Preview {
    fn drop(&mut self) {
        self.drop_shots();
        (self.lens, self.surface) = (None, None);
        unsafe { let _ = (DestroyWindow(self.touch), DestroyWindow(self.view)); }
        EVENTS.with_borrow_mut(|q| q.clear());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_keep_their_shape_and_stay_inside_their_cells() {
        let (v, wide, tall) = arrange(&[(1600.0, 900.0), (600.0, 1200.0), (0.0, 0.0)], 2000.0);
        assert_eq!(v.len(), 3);
        assert!((v[0].pic.w / v[0].pic.h - 16.0 / 9.0).abs() < 0.01 && (v[1].pic.h / v[1].pic.w - 2.0).abs() < 0.01);
        for c in &v {
            assert!(c.pic.x >= c.all.x + RIM - 0.01 && c.pic.x + c.pic.w <= c.all.x + c.all.w - RIM + 0.01);
            assert!(c.pic.y >= PAD + HEAD - 0.01 && c.pic.y + c.pic.h <= tall - PAD - RIM + 0.01);
        }
        assert!((v[2].all.x + v[2].all.w + PAD - wide).abs() < 0.01);
    }

    #[test]
    fn many_windows_shrink_first_and_then_drop_the_oldest() {
        let one = (1600.0, 900.0);
        let (few, ..) = arrange(&[one; 3], 1000.0);
        let (some, wide, _) = arrange(&[one; 6], 1000.0);
        assert!(some.len() == 6 && wide <= 1000.0 && some[0].pic.w < few[0].pic.w);
        let (lots, wide, _) = arrange(&[one; 30], 1000.0);
        assert!(lots.len() < 30 && lots.len() > 6 && wide <= 1000.0);
        assert_eq!(arrange(&[one], 10.0).0.len(), 1);
    }

    #[test]
    fn a_small_window_is_never_enlarged() {
        let (v, ..) = arrange(&[(100.0, 60.0)], 1000.0);
        assert_eq!((v[0].pic.w, v[0].pic.h), (100.0, 60.0));
    }
}
