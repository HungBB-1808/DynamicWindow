//! Bố cục và nội dung của đảo. Toạ độ theo đơn vị 96 DPI, gốc là góc trên trái viên thuốc.
use crate::gpu::{smooth, Bitmap, Font, Painter};
use crate::media::Track;
use crate::strip::{self, Strip};
use crate::timer::Timer;
use std::time::Instant;

pub const OPEN_W: f32 = 384.0;
pub const DROP_W: f32 = 98.0;
pub const DROP_H: f32 = 41.0;
const PAD: f32 = 20.0;
const GAP: f32 = 12.0;
const HEAD: f32 = 66.0;
const MUSIC: f32 = 68.0;
const SLIDER: f32 = 36.0;
const TIMER: f32 = 34.0;
/// Khay giữ tạm: ô vuông, chữ bên dưới, và số ô nhìn thấy (chưa tính ô "tất cả").
const SHELF: f32 = 66.0;
const TILE: f32 = 48.0;
const TILES: usize = 5;
/// Số phút của các nút hẹn giờ nhanh.
pub const PRESETS: [u64; 4] = [5, 15, 25, 45];

const WHITE: [f32; 3] = [1.0, 1.0, 1.0];
const DARK: [f32; 3] = [0.10, 0.11, 0.13];
const GREEN: [f32; 3] = [0.30, 0.85, 0.45];
const RED: [f32; 3] = [1.0, 0.33, 0.30];
const AMBER: [f32; 3] = [1.0, 0.72, 0.25];

// Mã biểu tượng của Segoe Fluent Icons / Segoe MDL2 Assets.
const PLAY: &str = "\u{E768}";
const PAUSE: &str = "\u{E769}";
const PREV: &str = "\u{E892}";
const NEXT: &str = "\u{E893}";
const VOLUME: &str = "\u{E767}";
const MUTE: &str = "\u{E74F}";
const BRIGHT: &str = "\u{E706}";
const WATCH: &str = "\u{E916}";
const CLOSE: &str = "\u{E711}";
const NOTE: &str = "\u{E8D6}";
const NOTE_FILE: &str = "\u{E8A5}";
pub const TRAY: &str = "\u{E7B8}";
pub const DONE: &str = "\u{E73E}";
pub const WARN: &str = "\u{E7BA}";
pub const SEND: &str = "\u{E724}";

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Hit { Prev, Play, Next, Mute, Volume, Brightness, Preset(usize), TimerToggle, TimerAdd, TimerStop,
    /// Ô trên hàng chọn, một mục trên khay, và cả khay.
    Cell(usize), Item(usize), All }

/// Thứ đang hiện trên viên thuốc thu gọn.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Compact { Clock, Music, Timer, Volume, Brightness, TimeUp, Note }

impl Compact {
    fn width(self) -> f32 {
        match self {
            Self::Clock => 136.0,
            Self::Music => 244.0,
            Self::Timer => 106.0,
            Self::Volume | Self::Brightness => 214.0,
            Self::TimeUp => 156.0,
            Self::Note => 0.0,
        }
    }
}

/// Lời nhắn ngắn trên viên thuốc: biểu tượng, chữ, bề rộng chữ, có phải lỗi không.
pub struct Say { pub icon: &'static str, pub text: String, pub w: f32, pub bad: bool }

/// Một mục trên khay: tên và ảnh nhỏ (kèm cỡ thật) nếu đã có.
pub struct Tile { pub name: String, pub pic: Option<(Bitmap, f32, f32)> }

pub struct Model {
    pub time: String,
    pub date: String,
    /// Phần trăm pin, có đang cắm sạc không.
    pub battery: Option<(u8, bool)>,
    pub track: Option<Track>,
    pub volume: Option<(f32, bool)>,
    pub brightness: Option<u8>,
    pub timer: Timer,
    pub show_timer: bool,
    /// Nút đang được rê chuột tới, và đang bị nhấn không.
    pub hot: Option<(Hit, bool)>,
    pub say: Say,
    pub shelf: Vec<Tile>,
    /// Đang chọn nơi gửi hoặc người nhận: thay cho bảng thường.
    pub strip: Option<Strip>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct R { pub x: f32, pub y: f32, pub w: f32, pub h: f32 }

impl R {
    const fn new(x: f32, y: f32, w: f32, h: f32) -> Self { Self { x, y, w, h } }
    pub fn has(&self, x: f32, y: f32) -> bool { x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h }
    pub fn inset(&self, d: f32) -> Self { Self::new(self.x + d, self.y + d, self.w - 2.0 * d, self.h - 2.0 * d) }
}

impl Model {
    fn sliders_y(&self) -> f32 { HEAD + if self.track.is_some() { MUSIC + GAP } else { 0.0 } }
    fn has_sliders(&self) -> bool { self.volume.is_some() || self.brightness.is_some() }
    pub fn compact_width(&self, k: Compact) -> f32 {
        match k {
            Compact::Note => (self.say.w + 56.0).clamp(120.0, OPEN_W),
            Compact::Clock if !self.shelf.is_empty() => k.width() + 34.0,
            _ => k.width(),
        }
    }

    fn timer_y(&self) -> f32 { self.sliders_y() + if self.has_sliders() { SLIDER + GAP } else { 0.0 } }
    fn shelf_y(&self) -> f32 { self.timer_y() + if self.show_timer { TIMER + GAP } else { 0.0 } }
    pub fn open_height(&self) -> f32 {
        if self.strip.is_some() { return strip::HEIGHT; }
        self.shelf_y() + if self.shelf.is_empty() { -GAP } else { SHELF } + PAD
    }
    fn tile(&self, i: usize) -> R {
        let pitch = (OPEN_W - 2.0 * PAD - TILE) / TILES as f32;
        R::new(PAD + i as f32 * pitch, self.shelf_y(), TILE, TILE)
    }

    /// Hai thanh trượt chia đôi hàng; chỉ có một thì chiếm cả hàng.
    fn slider(&self, second: bool) -> R {
        let full = OPEN_W - 2.0 * PAD;
        let both = self.volume.is_some() && self.brightness.is_some();
        let w = if both { (full - GAP) / 2.0 } else { full };
        R::new(PAD + if both && second { w + GAP } else { 0.0 }, self.sliders_y(), w, SLIDER)
    }

    pub fn targets(&self) -> Vec<(Hit, R)> {
        if let Some(s) = &self.strip { return (0..s.len()).map(|i| (Hit::Cell(i), R::new(0.0, 0.0, 0.0, 0.0))).collect(); }
        let mut v = Vec::with_capacity(18);
        for i in 0..self.shelf.len().min(TILES) { v.push((Hit::Item(i), self.tile(i))); }
        if self.shelf.len() > 1 { v.push((Hit::All, self.tile(TILES))); }
        if self.track.is_some() {
            let y = HEAD + 10.0;
            for (i, h) in [Hit::Prev, Hit::Play, Hit::Next].into_iter().enumerate() {
                v.push((h, R::new(OPEN_W - PAD - 114.0 + i as f32 * 38.0, y, 38.0, 38.0)));
            }
        }
        if self.volume.is_some() {
            let s = self.slider(false);
            v.push((Hit::Mute, R::new(s.x, s.y, 38.0, s.h)));
            v.push((Hit::Volume, s));
        }
        if self.brightness.is_some() { v.push((Hit::Brightness, self.slider(true))); }
        let (y, right) = (self.timer_y(), OPEN_W - PAD);
        if !self.show_timer {
        } else if self.timer == Timer::Off {
            for i in 0..4 { v.push((Hit::Preset(i), R::new(right - 50.0 * (4 - i) as f32 + 4.0, y, 46.0, TIMER))); }
        } else {
            v.push((Hit::TimerAdd, R::new(right - 142.0, y, 58.0, TIMER)));
            v.push((Hit::TimerToggle, R::new(right - 78.0, y, 36.0, TIMER)));
            v.push((Hit::TimerStop, R::new(right - 36.0, y, 36.0, TIMER)));
        }
        v
    }

    pub fn hit(&self, x: f32, y: f32) -> Option<Hit> {
        if let Some(s) = &self.strip { return s.at(x, y).map(Hit::Cell); }
        self.targets().into_iter().find(|(_, r)| r.has(x, y)).map(|(h, _)| h)
    }

    /// Mức 0..1 ứng với vị trí chuột trên thanh trượt.
    pub fn slider_value(&self, h: Hit, x: f32) -> f32 {
        let r = self.slider(h == Hit::Brightness);
        ((x - r.x) / r.w).clamp(0.0, 1.0)
    }

    pub fn draw_compact(&self, p: &Painter, kind: Compact, w: f32, h: f32, a: f32) {
        let a = a.clamp(0.0, 1.0);
        if a < 0.01 { return; }
        let (l, r) = (14.0, w - 14.0);
        let row = |x: f32, w: f32| R::new(x, 0.0, w.max(0.0), h);
        match kind {
            Compact::Clock => {
                p.text(&self.time, Font::Small, row(l, 60.0), WHITE, a);
                if !self.shelf.is_empty() {
                    let x = if self.battery.is_some() { l + 44.0 } else { r - 34.0 };
                    p.text(TRAY, Font::IconTiny, row(x, 14.0), AMBER, a);
                    p.text(&self.shelf.len().to_string(), Font::Small, row(x + 17.0, 20.0), AMBER, a);
                }
                if let Some((pct, ac)) = self.battery {
                    p.text(&format!("{pct}%"), Font::SmallRight, row(r - 71.0, 60.0), WHITE, a * 0.72);
                    p.circle(r - 3.0, h / 2.0, 3.0, battery_colour(pct, ac), a);
                }
            }
            Compact::Music => {
                let art = R::new(6.0, 6.0, h - 12.0, h - 12.0);
                self.art(p, art, 7.0, a);
                let x = art.x + art.w + 9.0;
                p.text(&self.time, Font::SmallRight, row(r - 40.0, 40.0), WHITE, a * 0.72);
                if let Some(t) = &self.track { p.text(&t.title, Font::Small, row(x, r - 48.0 - x), WHITE, a); }
            }
            Compact::Timer => {
                let now = Instant::now();
                p.ring(l + 7.0, h / 2.0, 7.5, 2.4, self.timer.fraction(now), AMBER, a);
                p.text(&self.timer.label(now), Font::SmallRight, row(l + 18.0, r - l - 18.0), AMBER, a);
            }
            Compact::Volume | Compact::Brightness => {
                let (icon, v) = self.level(kind == Compact::Brightness);
                p.text(icon, Font::IconSmall, row(8.0, 26.0), WHITE, a);
                let bar = R::new(42.0, h / 2.0 - 3.0, r - 42.0 - 40.0, 6.0);
                p.rrect(bar, 3.0, WHITE, a * 0.22);
                if v > 0.0 { p.rrect(R { w: (bar.w * v).max(6.0), ..bar }, 3.0, WHITE, a); }
                p.text(&format!("{:.0}%", v * 100.0), Font::SmallRight, row(r - 38.0, 38.0), WHITE, a * 0.8);
            }
            Compact::Note => {
                let c = if self.say.bad { AMBER } else { WHITE };
                p.text(self.say.icon, Font::IconSmall, row(11.0, 24.0), if self.say.bad { AMBER } else { GREEN }, a);
                p.text(&self.say.text, Font::Small, row(41.0, r - 41.0 + 4.0), c, a);
            }
            Compact::TimeUp => {
                p.text(WATCH, Font::IconSmall, row(10.0, 26.0), AMBER, a);
                p.text("Hết giờ!", Font::Small, row(44.0, r - 44.0), AMBER, a);
            }
        }
    }

    /// Thông tin duy nhất đủ chỗ trên giọt nước. `resume`: nhạc vừa tạm dừng, để sẵn nút phát.
    pub fn draw_drop(&self, p: &Painter, kind: Compact, resume: bool, h: f32, a: f32) {
        if a < 0.01 { return; }
        let at = R::new(0.0, 0.0, DROP_W, h * 0.74);
        let small = |s: &str, c| p.text(s, Font::Chip, at, c, a);
        match kind {
            Compact::Volume | Compact::Brightness => small(&format!("{:.0}%", self.level(kind == Compact::Brightness).1 * 100.0), WHITE),
            Compact::Timer => small(&self.timer.label(Instant::now()), AMBER),
            Compact::Music => p.text(PAUSE, Font::IconSmall, at, WHITE, a),
            _ if resume => p.text(PLAY, Font::IconSmall, at, WHITE, a),
            _ => small(&self.time, WHITE),
        }
    }

    pub fn draw_open(&self, p: &Painter, a: f32) {
        let a = smooth(0.45, 0.95, a);
        if a < 0.01 { return; }
        if let Some(s) = &self.strip { return s.draw(p, a); }
        let (l, r) = (PAD, OPEN_W - PAD);
        p.text(&self.time, Font::Big, R::new(l, 12.0, 130.0, 46.0), WHITE, a);
        p.text(&self.date, Font::BodyRight, R::new(l + 110.0, 14.0, r - l - 110.0, 22.0), WHITE, a * 0.85);
        if let Some((pct, ac)) = self.battery {
            let s = if ac { format!("Đang sạc  {pct}%") } else { format!("Pin {pct}%") };
            p.text(&s, Font::SmallRight, R::new(l + 110.0, 35.0, r - l - 124.0, 20.0), WHITE, a * 0.65);
            p.circle(r - 4.0, 45.0, 3.5, battery_colour(pct, ac), a);
        }

        if let Some(t) = &self.track {
            let card = R::new(l, HEAD, r - l, MUSIC);
            p.rrect(card, 18.0, WHITE, a * 0.09);
            let art = R::new(card.x + 8.0, card.y + 8.0, 52.0, 52.0);
            self.art(p, art, 11.0, a);
            let (x, w) = (art.x + 63.0, card.w - 8.0 - 63.0 - 122.0);
            p.text(&t.title, Font::BodyBold, R::new(x, card.y + 9.0, w, 21.0), WHITE, a);
            p.text(&t.artist, Font::Body, R::new(x, card.y + 28.0, w, 19.0), WHITE, a * 0.7);
            if let Some(f) = t.progress() {
                let bar = R::new(x, card.y + 55.0, card.x + card.w - 14.0 - x, 3.0);
                p.rrect(bar, 1.5, WHITE, a * 0.2);
                p.rrect(R { w: (bar.w * f).max(3.0), ..bar }, 1.5, WHITE, a * 0.9);
            }
        }

        if self.volume.is_some() { self.draw_slider(p, false, a); }
        if self.brightness.is_some() { self.draw_slider(p, true, a); }

        let y = self.timer_y();
        let now = Instant::now();
        if !self.show_timer {
        } else if self.timer == Timer::Off {
            p.text(WATCH, Font::IconSmall, R::new(l, y, 22.0, TIMER), WHITE, a * 0.85);
            p.text("Hẹn giờ (phút)", Font::Body, R::new(l + 30.0, y, 114.0, TIMER), WHITE, a * 0.85);
        } else {
            p.ring(l + 12.0, y + TIMER / 2.0, 10.0, 3.0, self.timer.fraction(now), AMBER, a);
            p.text(&self.timer.label(now), Font::Title, R::new(l + 34.0, y, 120.0, TIMER), AMBER, a);
        }

        for (h, r) in self.targets() {
            let hot = self.hot.is_some_and(|(x, _)| x == h);
            let down = self.hot == Some((h, true));
            let lift = if down { 0.30 } else if hot { 0.20 } else { 0.0 };
            let r = if down { r.inset(1.0) } else { r };
            let (label, font) = match h {
                Hit::Prev => (PREV.into(), Font::Icon),
                Hit::Next => (NEXT.into(), Font::Icon),
                Hit::Play => (if self.track.as_ref().is_some_and(|t| t.playing) { PAUSE } else { PLAY }.into(), Font::IconBig),
                Hit::Preset(i) => (PRESETS[i].to_string(), Font::Chip),
                Hit::TimerAdd => ("+1 phút".into(), Font::Chip),
                Hit::TimerToggle => (if self.timer.running() { PAUSE } else { PLAY }.into(), Font::IconSmall),
                Hit::TimerStop => (CLOSE.into(), Font::IconSmall),
                Hit::Item(i) => { self.draw_tile(p, &self.shelf[i], r, lift, a); continue; }
                Hit::All => {
                    let n = self.shelf.len();
                    for d in [5.0, 0.0] { p.rrect(R::new(r.x + d, r.y + d - 2.0, r.w - 5.0, r.h - 5.0), 12.0, WHITE, a * (0.12 + lift * 0.5)); }
                    p.text(&if n > TILES { format!("+{}", n - TILES) } else { n.to_string() }, Font::Chip, r, WHITE, a);
                    p.text("Tất cả", Font::Tiny, R::new(r.x - 6.0, r.y + TILE + 1.0, r.w + 12.0, 17.0), WHITE, a * 0.72);
                    continue;
                }
                Hit::Mute | Hit::Volume | Hit::Brightness | Hit::Cell(_) => continue,
            };
            let base = if matches!(h, Hit::Prev | Hit::Play | Hit::Next) { 0.0 } else { 0.13 };
            if base + lift > 0.0 { p.rrect(r, r.h / 2.0, WHITE, a * (base + lift)); }
            p.text(&label, font, r, WHITE, a);
        }
    }

    fn draw_tile(&self, p: &Painter, t: &Tile, r: R, lift: f32, a: f32) {
        p.rrect(r, 12.0, WHITE, a * (0.10 + lift * 0.6));
        match &t.pic {
            Some((b, w, h)) => {
                let k = (r.w - 8.0) / w.max(*h);
                let (w, h) = (w * k, h * k);
                p.bitmap(b, R::new(r.x + (r.w - w) / 2.0, r.y + (r.h - h) / 2.0, w, h), a);
            }
            None => p.text(NOTE_FILE, Font::Icon, r, WHITE, a * 0.8),
        }
        p.text(&t.name, Font::Tiny, R::new(r.x - 6.0, r.y + TILE + 1.0, r.w + 12.0, 17.0), WHITE, a * 0.72);
    }

    fn level(&self, bright: bool) -> (&'static str, f32) {
        if bright { return (BRIGHT, self.brightness.unwrap_or(0) as f32 / 100.0); }
        match self.volume {
            Some((v, false)) => (VOLUME, v),
            _ => (MUTE, 0.0),
        }
    }

    fn draw_slider(&self, p: &Painter, bright: bool, a: f32) {
        let r = self.slider(bright);
        let (icon, v) = self.level(bright);
        let hot = matches!((bright, self.hot), (true, Some((Hit::Brightness, _))) | (false, Some((Hit::Volume | Hit::Mute, _))));
        p.rrect(r, r.h / 2.0, WHITE, a * if hot { 0.20 } else { 0.14 });
        let at = R::new(r.x + 2.0, r.y, 36.0, r.h);
        p.text(icon, Font::IconSmall, at, WHITE, a * 0.9);
        // Phần đầy che lên phần rỗng; biểu tượng đổi màu theo đúng mép che.
        let fill = R { w: r.w * v, ..r };
        p.clipped(fill, || {
            p.rrect(r, r.h / 2.0, WHITE, a * 0.92);
            p.text(icon, Font::IconSmall, at, DARK, a);
        });
    }

    fn art(&self, p: &Painter, r: R, radius: f32, a: f32) {
        if self.track.as_ref().is_some_and(|t| t.art.is_some()) && p.art(r, radius, a) { return; }
        p.rrect(r, radius, WHITE, a * 0.16);
        p.text(NOTE, Font::IconSmall, r, WHITE, a * 0.8);
    }
}

fn battery_colour(pct: u8, ac: bool) -> [f32; 3] {
    match pct {
        _ if ac => GREEN,
        0..=20 => RED,
        _ => WHITE,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model() -> Model {
        Model { time: String::new(), date: String::new(), battery: None, track: None, volume: Some((0.5, false)),
            brightness: Some(50), timer: Timer::Off, show_timer: true, hot: None,
            say: Say { icon: DONE, text: String::new(), w: 0.0, bad: false }, strip: None,
            shelf: (0..7).map(|_| Tile { name: String::new(), pic: None }).collect() }
    }

    #[test]
    fn targets_stay_inside_and_do_not_overlap() {
        for running in [false, true] {
            let mut m = model();
            if running { m.timer = Timer::start(5, Instant::now()); }
            let t = m.targets();
            for (i, (h, r)) in t.iter().enumerate() {
                assert!(r.x >= PAD && r.x + r.w <= OPEN_W - PAD + 0.01 && r.y + r.h <= m.open_height(), "{h:?} {r:?}");
                for (g, s) in &t[i + 1..] {
                    // Nút tắt tiếng cố ý nằm trên thanh âm lượng.
                    if (*h, *g) == (Hit::Mute, Hit::Volume) { continue; }
                    assert!(r.x + r.w <= s.x || s.x + s.w <= r.x || r.y + r.h <= s.y || s.y + s.h <= r.y, "{h:?} {g:?}");
                }
            }
        }
    }

    #[test]
    fn slider_maps_ends_and_uses_full_row_when_alone() {
        let mut m = model();
        assert_eq!(m.slider_value(Hit::Volume, 0.0), 0.0);
        assert_eq!(m.slider_value(Hit::Brightness, OPEN_W), 1.0);
        m.brightness = None;
        assert!((m.slider_value(Hit::Volume, OPEN_W / 2.0) - 0.5).abs() < 0.001);
    }
}
