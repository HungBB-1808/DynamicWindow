//! Lò xo tắt dần, giải đúng công thức nên không phụ thuộc tần số quét.

#[derive(Clone, Copy)]
pub struct Spring {
    pub x: f32,
    pub v: f32,
    pub target: f32,
    /// Thời gian một nhịp dao động (giây): nhỏ là nhanh.
    response: f32,
    /// Dưới 1 thì nảy nhẹ, 1 là không nảy.
    damping: f32,
}

impl Spring {
    pub fn at(x: f32) -> Self {
        Self { x, v: 0.0, target: x, response: 0.4, damping: 1.0 }
    }

    pub fn to(&mut self, target: f32, response: f32, damping: f32) {
        (self.target, self.response, self.damping) = (target, response, damping);
    }

    pub fn snap(&mut self) {
        (self.x, self.v) = (self.target, 0.0);
    }

    pub fn step(&mut self, dt: f32) {
        let w = std::f32::consts::TAU / self.response;
        let z = self.damping.min(0.9999);
        let wd = w * (1.0 - z * z).sqrt();
        let a = self.x - self.target;
        let b = (self.v + z * w * a) / wd;
        let e = (-z * w * dt).exp();
        let (s, c) = (wd * dt).sin_cos();
        self.x = self.target + e * (a * c + b * s);
        self.v = e * ((b * wd - z * w * a) * c - (a * wd + z * w * b) * s);
    }

    pub fn settled(&self, eps: f32) -> bool {
        (self.x - self.target).abs() < eps && self.v.abs() < eps * 12.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(hz: f32, damping: f32, secs: f32) -> (Spring, f32) {
        let mut s = Spring::at(0.0);
        s.to(100.0, 0.4, damping);
        let mut peak = 0.0f32;
        for _ in 0..(hz * secs).round() as i32 {
            s.step(1.0 / hz);
            peak = peak.max(s.x);
        }
        (s, peak)
    }

    #[test]
    fn same_motion_at_any_refresh_rate() {
        let (a, b) = (run(60.0, 0.7, 0.2).0, run(240.0, 0.7, 0.2).0);
        assert!((a.x - b.x).abs() < 0.05, "{} {}", a.x, b.x);
        assert!((a.v - b.v).abs() < 1.0, "{} {}", a.v, b.v);
    }

    #[test]
    fn settles_on_target() {
        assert!(run(240.0, 0.7, 2.0).0.settled(0.05));
    }

    #[test]
    fn bounces_only_when_underdamped() {
        assert!(run(240.0, 0.7, 2.0).1 > 101.0);
        assert!(run(240.0, 1.0, 2.0).1 <= 100.01);
    }
}
