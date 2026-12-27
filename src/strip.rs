//! Hàng biểu tượng trượt theo chuột: chọn nơi gửi, chọn người nhận.
use crate::gpu::{smooth, Bitmap, Font, Painter};
use crate::spring::Spring;
use crate::ui::{OPEN_W, R};

pub const HEIGHT: f32 = 138.0;
const PAD: f32 = 20.0;
const VIEW: f32 = OPEN_W - 2.0 * PAD;
const PITCH: f32 = 76.0;
const TILE: f32 = 50.0;
const ZOOM: f32 = 60.0;
/// Trục giữa của hàng biểu tượng.
const MID: f32 = 76.0;
const WHITE: [f32; 3] = [1.0, 1.0, 1.0];
const AMBER: [f32; 3] = [1.0, 0.72, 0.25];

pub enum Face { Icon(&'static str), Word(String),
    /// Logo có sẵn hình dáng riêng, và ảnh đại diện hình tròn.
    Logo(Bitmap), Photo(Bitmap) }

pub struct Cell {
    pub label: String,
    pub face: Face,
    pub tint: [f32; 3],
    /// Vì sao lúc này không dùng được; None là dùng được.
    pub why: Option<String>,
    size: Spring,
    /// 0 chưa hiện, 1 đã vào chỗ.
    born: Spring,
}

impl Cell {
    pub fn new(label: &str, face: Face, tint: [f32; 3]) -> Self {
        Self { label: label.into(), face, tint, why: None, size: Spring::at(TILE), born: Spring::at(0.0) }
    }
}

pub struct Strip {
    pub title: String,
    cells: Vec<Cell>,
    pub over: Option<usize>,
    /// Bề rộng phần nội dung đã trượt sang trái.
    scroll: Spring,
}

impl Strip {
    pub fn new(title: String) -> Self { Self { title, cells: Vec::new(), over: None, scroll: Spring::at(0.0) } }

    /// Biểu tượng vào lần lượt từ phải, mỗi cái trễ hơn một chút.
    pub fn fill(&mut self, cells: Vec<Cell>) {
        self.cells = cells;
        self.over = None;
        self.scroll = Spring::at(0.0);
        for (i, c) in self.cells.iter_mut().enumerate() { c.born.to(1.0, 0.34 + 0.05 * i.min(6) as f32, 0.74); }
    }

    pub fn cell(&mut self, i: usize) -> Option<&mut Cell> { self.cells.get_mut(i) }
    pub fn usable(&self, i: usize) -> bool { self.cells.get(i).is_some_and(|c| c.why.is_none()) }
    pub fn len(&self) -> usize { self.cells.len() }

    fn full(&self) -> f32 { self.cells.len() as f32 * PITCH }
    /// Ít biểu tượng thì nằm giữa.
    fn start(&self) -> f32 { PAD + ((VIEW - self.full()) / 2.0).max(0.0) }

    /// Chuột càng gần mép nào thì hàng càng trượt để lộ phía đó.
    pub fn point(&mut self, at: Option<(f32, f32)>) {
        if let Some((x, _)) = at {
            let f = ((x - PAD - 44.0) / (VIEW - 88.0)).clamp(0.0, 1.0);
            self.scroll.to(f * (self.full() - VIEW).max(0.0), 0.30, 1.0);
        }
        self.over = at.and_then(|(x, y)| self.at(x, y));
        for (i, c) in self.cells.iter_mut().enumerate() {
            c.size.to(if self.over == Some(i) { ZOOM } else { TILE }, 0.24, 0.68);
        }
    }

    /// Tính theo đích của phép trượt, nên ô dưới chuột không đổi khi hàng còn đang chạy.
    pub fn at(&self, x: f32, y: f32) -> Option<usize> {
        if !(PAD - 10.0..OPEN_W - PAD + 10.0).contains(&x) || !(38.0..HEIGHT + 20.0).contains(&y) { return None; }
        let i = ((x - self.start() + self.scroll.target) / PITCH).floor();
        (i >= 0.0 && (i as usize) < self.cells.len()).then_some(i as usize)
    }

    fn springs(&mut self) -> impl Iterator<Item = &mut Spring> {
        std::iter::once(&mut self.scroll).chain(self.cells.iter_mut().flat_map(|c| [&mut c.size, &mut c.born]))
    }
    pub fn step(&mut self, dt: f32) { for s in self.springs() { s.step(dt); } }
    pub fn snap(&mut self) { for s in self.springs() { s.snap(); } }
    pub fn settled(&mut self) -> bool {
        self.scroll.settled(0.05) && self.cells.iter().all(|c| c.size.settled(0.05) && c.born.settled(0.002))
    }

    pub fn draw(&self, p: &Painter, a: f32) {
        let why = self.over.and_then(|i| self.cells[i].why.as_deref());
        let (head, colour) = match why { Some(w) => (w, AMBER), None => (self.title.as_str(), WHITE) };
        p.text(head, Font::BodyBold, R { x: PAD, y: 13.0, w: VIEW, h: 22.0 }, colour, a);
        p.clipped(R { x: 6.0, y: 36.0, w: OPEN_W - 12.0, h: HEIGHT - 36.0 }, || for (i, c) in self.cells.iter().enumerate() {
            let born = c.born.x;
            let x = self.start() + (i as f32 + 0.5) * PITCH - self.scroll.x + (1.0 - born) * 46.0;
            // Mờ dần ở hai mép để hàng như chạy ra từ trong kính.
            let edge = smooth(4.0, 56.0, x) * smooth(4.0, 56.0, OPEN_W - x);
            let a = a * edge * born.clamp(0.0, 1.0) * if c.why.is_some() { 0.38 } else { 1.0 };
            if a < 0.01 { continue; }
            let s = c.size.x * (0.6 + 0.4 * born);
            p.zoomed(R { x: x - s / 2.0, y: MID - s / 2.0, w: s, h: s }, TILE, |r| {
                match &c.face {
                    Face::Logo(b) => return p.bitmap(b, r, a),
                    Face::Photo(b) => return p.photo(b, r, r.h / 2.0, a),
                    Face::Word(_) => p.circle(r.w / 2.0, r.h / 2.0, r.h / 2.0, c.tint, a),
                    Face::Icon(_) => p.rrect(r, r.h * 0.29, c.tint, a),
                }
                match &c.face {
                    Face::Icon(g) => p.text(g, Font::IconBig, r, WHITE, a),
                    Face::Word(w) => p.text(w, Font::Chip, r, WHITE, a),
                    _ => {}
                }
            });
            p.text(&c.label, Font::Tiny, R { x: x - PITCH / 2.0 + 2.0, y: 110.0, w: PITCH - 4.0, h: 18.0 }, WHITE, a * if self.over == Some(i) { 1.0 } else { 0.72 });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strip(n: usize) -> Strip {
        let mut s = Strip::new(String::new());
        s.fill((0..n).map(|_| Cell::new("x", Face::Icon("x"), WHITE)).collect());
        s
    }

    #[test]
    fn moving_across_reaches_every_cell_in_order() {
        for n in [1, 3, 6, 12] {
            let (mut s, mut seen) = (strip(n), Vec::new());
            for x in 10..375 {
                s.point(Some((x as f32, 76.0)));
                if let Some(i) = s.over { if seen.last() != Some(&i) { seen.push(i); } }
            }
            assert_eq!(seen, (0..n).collect::<Vec<_>>());
        }
    }

    #[test]
    fn ends_line_up_with_the_edges() {
        let mut s = strip(8);
        s.point(Some((OPEN_W - PAD, 76.0)));
        assert_eq!(s.scroll.target, 8.0 * PITCH - VIEW);
        s.point(Some((PAD, 76.0)));
        assert_eq!(s.scroll.target, 0.0);
    }
}
