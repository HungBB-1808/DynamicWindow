//! Phần kính lỏng chung cho thanh ứng dụng, các bảng và menu: ảnh nền phía sau một cửa sổ, và
//! việc chuyển êm giữa kính mờ và kính lỏng.
use crate::capture::Capture;
use crate::gpu::{smooth, Gpu};
use crate::spring::Spring;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::UI::WindowsAndMessaging::*;

pub struct Glass {
    hwnd: HWND,
    /// Vùng của cửa sổ, tính theo góc trên trái của màn hình.
    area: RECT,
    cap: Option<Capture>,
    /// Không chụp được thì khi nào thử lại.
    retry: Option<Instant>,
    liquid: Spring,
}

impl Glass {
    pub fn new(hwnd: HWND, area: RECT) -> Self { Self { hwnd, area, cap: None, retry: None, liquid: Spring::at(0.0) } }

    /// `on`: dùng kính lỏng. `live`: nền chạy theo màn hình; không thì đứng yên ở ảnh hiện có, và
    /// cửa sổ lại hiện bình thường trong ảnh chụp màn hình của người dùng.
    pub fn set(&mut self, gpu: &Gpu, on: bool, live: bool) {
        if !on {
            if self.cap.take().is_some() { self.seen(true); }
            return;
        }
        match &self.cap {
            None => {
                if !live || self.retry.is_some_and(|t| Instant::now() < t) { return; }
                // Phải ẩn khỏi ảnh chụp trước, nếu không mặt kính sẽ khúc xạ chính nó.
                self.cap = if self.seen(false) { gpu.capture(self.area).ok() } else { None };
                if self.cap.is_none() { self.seen(true); self.retry = Some(Instant::now() + Duration::from_secs(3)); }
            }
            Some(c) if c.live() != live => {
                if live { self.seen(false); }
                gpu.run(c, live);
                if !live { self.seen(true); }
            }
            _ => {}
        }
    }

    fn seen(&self, yes: bool) -> bool {
        unsafe { SetWindowDisplayAffinity(self.hwnd, if yes { WDA_NONE } else { WDA_EXCLUDEFROMCAPTURE }).is_ok() }
    }

    /// Nền phía sau vừa đổi, cần vẽ lại?
    pub fn poll(&self, gpu: &Gpu) -> bool { self.cap.as_ref().filter(|c| c.live()).is_some_and(|c| gpu.poll(c)) }

    /// Đang theo dõi nền thì phải hỏi khung mới đều đặn.
    pub fn live(&self) -> bool { self.cap.as_ref().is_some_and(|c| c.live()) }

    /// Trả về true khi đã chuyển xong.
    pub fn step(&mut self, dt: f32, motion: bool) -> bool {
        self.liquid.to(if self.cap.as_ref().is_some_and(|c| c.ready()) { 1.0 } else { 0.0 }, 0.22, 1.0);
        if motion { self.liquid.step(dt); } else { self.liquid.snap(); }
        if !self.liquid.settled(0.002) { return false; }
        self.liquid.snap();
        true
    }

    /// Cần bắt đầu chuyển sang kính lỏng.
    pub fn turning(&self) -> bool { self.cap.as_ref().is_some_and(|c| c.ready()) != (self.liquid.target == 1.0) }

    pub fn amount(&self) -> f32 { if self.cap.is_some() { smooth(0.0, 1.0, self.liquid.x) } else { 0.0 } }

    pub fn back(&self) -> Option<&Capture> { self.cap.as_ref() }
}
