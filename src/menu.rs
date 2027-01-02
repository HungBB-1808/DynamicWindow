//! Menu chuột phải bằng kính lỏng, dùng chung cho đảo, biểu tượng khay và thanh ứng dụng.
use crate::glass::Glass;
use crate::gpu::{Font, Gpu, Params, Surface};
use crate::spring::Spring;
use crate::ui::R;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::time::Instant;
use windows::core::{w, Result};
use windows::Win32::Foundation::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const EDGE: f32 = 32.0;
const PAD: f32 = 7.0;
const ROW: f32 = 32.0;
/// Tên của một nhóm.
const NAME: f32 = 25.0;
const LINE: f32 = 9.0;
/// Chỗ cho ký hiệu đứng trước tên.
const GLYPH: f32 = 28.0;
const WHITE: [f32; 3] = [1.0; 3];

/// Một mục; mã 0 là vạch ngăn. Chữ đầu nằm trong vùng dành riêng thì là ký hiệu đứng trước tên.
pub type Item = (usize, String);
/// Mã của tên nhóm: chỉ để đọc, không bấm được.
pub const HEAD: usize = usize::MAX;

fn live(i: &Item) -> bool { i.0 != 0 && i.0 != HEAD }

fn split(s: &str) -> (Option<&str>, &str) {
    match s.chars().next() { Some(c) if ('\u{E000}'..='\u{F8FF}').contains(&c) => { let (a, b) = s.split_at(c.len_utf8()); (Some(a), b) } _ => (None, s) }
}

/// Chiều cao của menu có các mục này.
pub fn height(items: &[Item]) -> f32 { rows(items, 0.0).last().map_or(0.0, |r| r.y + r.h) + PAD }

#[derive(PartialEq)]
pub enum Ev { Move(i32, i32), Up(i32, i32), Key(u16), Close }

pub enum Act { Close, Pick(usize) }

thread_local!(static EVENTS: RefCell<VecDeque<Ev>> = const { RefCell::new(VecDeque::new()) });

pub fn next_event() -> Option<Ev> { EVENTS.with_borrow_mut(|q| q.pop_front()) }

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let push = |e| EVENTS.with_borrow_mut(|q| q.push_back(e));
    let (x, y) = (lp.0 as i16 as i32, (lp.0 >> 16) as i16 as i32);
    match msg {
        WM_KEYDOWN => push(Ev::Key(wp.0 as u16)),
        WM_MOUSEMOVE => push(Ev::Move(x, y)),
        WM_LBUTTONUP | WM_RBUTTONUP => push(Ev::Up(x, y)),
        WM_ACTIVATE if wp.0 & 0xffff == 0 => push(Ev::Close),
        WM_CLOSE => push(Ev::Close),
        _ => return DefWindowProcW(hwnd, msg, wp, lp),
    }
    LRESULT(0)
}

fn rows(items: &[Item], w: f32) -> Vec<R> {
    let mut y = PAD;
    items.iter().map(|i| { let h = match i.0 { 0 => LINE, HEAD => NAME, _ => ROW }; let r = R { x: PAD, y, w: w - 2.0 * PAD, h }; y += h; r }).collect()
}

pub struct Menu {
    hwnd: HWND,
    surface: Option<Surface>,
    glass: Glass,
    /// Dùng được kính lỏng ở màn hình này không.
    clear: bool,
    scale: f32,
    size: (u32, u32),
    items: Vec<Item>,
    wide: f32,
    inset: f32,
    tall: f32,
    /// Mọc lên trên con trỏ, hay xuống dưới.
    up: bool,
    pick: Option<usize>,
    open: Spring,
    pub snap: Option<std::path::PathBuf>,
    dirty: bool,
    animating: bool,
    last: Instant,
}

impl Menu {
    pub fn open(gpu: &Gpu, at: POINT, mon: RECT, scale: f32, items: Vec<Item>, clear: bool) -> Result<Self> {
        let inset = if items.iter().any(|i| split(&i.1).0.is_some()) { GLYPH } else { 0.0 };
        let wide = items.iter().map(|i| gpu.measure(split(&i.1).1, if i.0 == HEAD { Font::Tag } else { Font::Body })).fold(130.0, f32::max).min(340.0) + 40.0 + inset;
        let tall = height(&items);
        let edge = (EDGE * scale) as i32;
        let (cw, ch) = (((wide + 2.0 * EDGE) * scale) as i32, ((tall + 2.0 * EDGE) * scale) as i32);
        let up = at.y + ch - 2 * edge > mon.bottom - edge / 2;
        let left = (at.x - edge).clamp(mon.left, (mon.right - cw).max(mon.left));
        let top = if up { at.y - ch + edge } else { at.y - edge }.clamp(mon.top, (mon.bottom - ch).max(mon.top));
        unsafe {
            let inst: HINSTANCE = GetModuleHandleW(None)?.into();
            RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(wndproc), hInstance: inst, hCursor: LoadCursorW(None, IDC_ARROW)?, lpszClassName: w!("DynamicWindowsMenu"), ..Default::default() });
            let hwnd = CreateWindowExW(WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOPMOST | WS_EX_TOOLWINDOW, w!("DynamicWindowsMenu"), w!("Menu"), WS_POPUP, left, top, cw, ch, None, None, Some(inst), None)?;
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = SetForegroundWindow(hwnd);
            let _ = SetFocus(Some(hwnd));
            EVENTS.with_borrow_mut(|q| q.clear());
            let area = RECT { left: left - mon.left, top: top - mon.top, right: left - mon.left + cw, bottom: top - mon.top + ch };
            let mut open = Spring::at(0.0);
            open.to(1.0, 0.24, 0.86);
            Ok(Self { hwnd, surface: None, glass: Glass::new(hwnd, area), clear, scale, size: (cw as u32, ch as u32), items, wide, inset, tall, up, pick: None, open, snap: None, dirty: true, animating: true, last: Instant::now() })
        }
    }

    fn at(&self, x: i32, y: i32) -> Option<usize> {
        let (x, y) = (x as f32 / self.scale - EDGE, y as f32 / self.scale - EDGE);
        rows(&self.items, self.wide).iter().zip(&self.items).position(|(r, i)| live(i) && r.has(x, y))
    }

    pub fn handle(&mut self, e: Ev) -> Option<Act> {
        match e {
            Ev::Close => return Some(Act::Close),
            Ev::Move(x, y) => { let p = self.at(x, y); if p != self.pick { (self.pick, self.dirty) = (p, true); } }
            Ev::Up(x, y) => {
                if let Some(i) = self.at(x, y) { return Some(Act::Pick(self.items[i].0)); }
                let (x, y) = (x as f32 / self.scale - EDGE, y as f32 / self.scale - EDGE);
                if !(0.0..self.wide).contains(&x) || !(0.0..self.tall).contains(&y) { return Some(Act::Close); }
            }
            Ev::Key(k) => match VIRTUAL_KEY(k) {
                VK_ESCAPE => return Some(Act::Close),
                VK_RETURN => return self.pick.map(|i| Act::Pick(self.items[i].0)),
                k @ (VK_DOWN | VK_UP) => {
                    let n = self.items.len();
                    let step = if k == VK_DOWN { 1 } else { n - 1 };
                    let mut i = self.pick.unwrap_or(if k == VK_DOWN { n - 1 } else { 0 });
                    for _ in 0..n { i = (i + step) % n; if live(&self.items[i]) { break; } }
                    (self.pick, self.dirty) = (Some(i), true);
                }
                _ => {}
            },
        }
        None
    }

    pub fn waitable(&self) -> Option<HANDLE> { self.surface.as_ref().filter(|_| self.dirty || self.animating).map(|s| s.waitable) }
    pub fn needs_surface(&self) -> bool { self.surface.is_none() }
    pub fn redraw(&mut self) { self.dirty = true; }

    pub fn poll(&mut self, gpu: &Gpu, liquid: bool) {
        self.glass.set(gpu, liquid && self.clear, true);
        self.dirty |= self.glass.poll(gpu);
        if self.glass.turning() && !self.animating { (self.animating, self.last) = (true, Instant::now()); }
    }

    pub fn frame(&mut self, gpu: &Gpu, tint: f32, motion: bool, liquid: bool) -> Result<()> {
        if self.surface.is_none() { self.surface = Some(gpu.surface(self.hwnd, self.size, true)?); }
        self.poll(gpu, liquid);
        let now = Instant::now();
        let dt = if self.animating { (now - self.last).as_secs_f32().min(1.0 / 30.0) } else { 0.0 };
        self.last = now;
        let calm = self.glass.step(dt, motion);
        if motion { self.open.step(dt); } else { self.open.snap(); }
        if self.open.settled(0.002) { self.open.snap(); }
        self.animating = !calm || self.open.x != 1.0;
        self.dirty = false;
        let (s, o, k) = (self.scale, self.open.x, self.surface.as_ref().unwrap());
        let half = [self.wide / 2.0 * s * (0.92 + 0.08 * o), self.tall / 2.0 * s * (0.84 + 0.16 * o)];
        let (t, b) = (EDGE * s, self.size.1 as f32 - EDGE * s);
        let p = Params {
            canvas: [self.size.0 as f32, self.size.1 as f32],
            center: [self.size.0 as f32 / 2.0, if self.up { b - half[1] } else { t + half[1] }],
            half, radius: 18.0 * s, scale: s, frost_tint: tint, open: 0.6, liquid: self.glass.amount(), ..Default::default()
        };
        let snap = self.snap.take();
        gpu.draw(k, &p, self.glass.back(), snap.as_deref(), |g| {
            let a = o.clamp(0.0, 1.0);
            g.centred(self.wide, 1.0);
            for (n, (r, i)) in rows(&self.items, self.wide).into_iter().zip(&self.items).enumerate() {
                if i.0 == 0 { g.rrect(R { x: r.x + 10.0, y: r.y + LINE / 2.0 - 0.5, w: r.w - 20.0, h: 1.0 }, 0.5, WHITE, 0.16 * a); continue; }
                if self.pick == Some(n) { g.rrect(r, 11.0, WHITE, 0.18 * a); }
                let (glyph, name) = split(&i.1);
                let at = R { x: r.x + 12.0 + self.inset, w: r.w - 20.0 - self.inset, ..r };
                if i.0 == HEAD { g.text(name, Font::Tag, R { x: r.x + 12.0, w: r.w - 20.0, y: r.y + 3.0, h: r.h - 3.0 }, WHITE, 0.6 * a); continue; }
                if let Some(s) = glyph { g.text(s, Font::IconSmall, R { x: r.x + 6.0, w: GLYPH, ..r }, WHITE, 0.85 * a); }
                g.text(name, Font::Body, at, WHITE, a);
            }
        })
    }
}

impl Drop for Menu {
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
    fn separators_are_thin_and_rows_do_not_overlap() {
        let r = rows(&[(1, "A".into()), (0, String::new()), (2, "B".into())], 200.0);
        assert_eq!((r[0].y, r[1].y, r[2].y, r[1].h), (PAD, PAD + ROW, PAD + ROW + LINE, LINE));
    }

    #[test]
    fn a_leading_symbol_is_not_part_of_the_name() {
        assert_eq!(split("\u{E7EF}Chạy"), (Some("\u{E7EF}"), "Chạy"));
        assert_eq!(split("Ảnh"), (None, "Ảnh"));
        assert!(!live(&(HEAD, "Gần đây".into())) && !live(&(0, String::new())) && live(&(1, "Mở".into())));
    }
}
