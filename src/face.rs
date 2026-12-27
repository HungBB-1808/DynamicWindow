//! Ảnh đại diện thật: cắt từ chính cửa sổ đang hiện người đó, hoặc từ ảnh đi kèm thông báo.
//! Chỉ nằm trong bộ nhớ.
use crate::apps::Icon;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Storage::Xps::{PrintWindow, PRINT_WINDOW_FLAGS};
use windows::Win32::UI::WindowsAndMessaging::GetWindowRect;

/// Cạnh ảnh sau khi thu nhỏ (pixel).
pub const SIDE: u32 = 90;
/// Lấy cả phần do card đồ hoạ vẽ; hằng này chưa có tên trong thư viện.
const FULL: PRINT_WINDOW_FLAGS = PRINT_WINDOW_FLAGS(2);

/// Hình của một cửa sổ, kể cả khi nó bị che hoặc đang trong suốt.
pub struct Shot { at: RECT, px: Vec<u8> }

pub fn shot(h: HWND) -> Option<Shot> {
    unsafe {
        let mut at = RECT::default();
        GetWindowRect(h, &mut at).ok()?;
        let (w, t) = (at.right - at.left, at.bottom - at.top);
        if w <= 0 || t <= 0 || w > 8000 || t > 8000 { return None; }
        let dc = CreateCompatibleDC(None);
        let bi = BITMAPINFO { bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -t, biPlanes: 1, biBitCount: 32, ..Default::default()
        }, ..Default::default() };
        let mut bits = std::ptr::null_mut();
        let mut px = None;
        if let Ok(b) = CreateDIBSection(Some(dc), &bi, DIB_RGB_COLORS, &mut bits, None, 0) {
            let old = SelectObject(dc, b.into());
            if PrintWindow(h, dc, FULL).as_bool() {
                let _ = GdiFlush();
                px = Some(std::slice::from_raw_parts(bits as *const u8, (w * t * 4) as usize).to_vec());
            }
            SelectObject(dc, old);
            let _ = DeleteObject(b.into());
        }
        let _ = DeleteDC(dc);
        px.map(|px| Shot { at, px })
    }
}

impl Shot {
    /// Hình vuông ở giữa vùng này của màn hình. None nếu nằm ngoài cửa sổ hoặc chưa có hình gì.
    pub fn cut(&self, r: &RECT) -> Option<Icon> {
        let (w, h) = (self.at.right - self.at.left, self.at.bottom - self.at.top);
        let side = (r.right - r.left).min(r.bottom - r.top);
        let (x, y) = ((r.left + r.right - side) / 2 - self.at.left, (r.top + r.bottom - side) / 2 - self.at.top);
        if side < 16 || x < 0 || y < 0 || x + side > w || y + side > h { return None; }
        let row = |j: i32| { let i = (((y + j) * w + x) * 4) as usize; &self.px[i..i + side as usize * 4] };
        let first = &row(0)[..3];
        if (0..side).all(|j| row(j).chunks_exact(4).all(|p| p[..3].iter().zip(first).all(|(a, b)| a.abs_diff(*b) < 6))) { return None; }
        // Thu nhỏ bằng trung bình cộng từng ô, đủ mịn cho ảnh nhỏ.
        let n = SIDE.min(side as u32);
        let mut px = Vec::with_capacity((n * n * 4) as usize);
        let span = |i: u32| { let a = i * side as u32 / n; (a, ((i + 1) * side as u32).div_ceil(n).max(a + 1)) };
        for j in 0..n {
            for i in 0..n {
                let ((x0, x1), (y0, y1)) = (span(i), span(j));
                let mut sum = [0u32; 3];
                for v in y0..y1 { let l = row(v as i32); for u in x0..x1 { for c in 0..3 { sum[c] += l[(u * 4) as usize + c] as u32; } } }
                px.extend(sum.map(|s| (s / ((x1 - x0) * (y1 - y0))) as u8));
                px.push(255);
            }
        }
        Some(Icon { w: n, h: n, px })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cuts_only_real_pictures_inside_the_window() {
        let (w, h) = (100, 60);
        let mut px = vec![200u8; w * h * 4];
        for y in 10..50 { for x in 10..50 { px[(y * w + x) * 4] = (x * 5) as u8; } }
        let s = Shot { at: RECT { left: 1000, top: 500, right: 1100, bottom: 560 }, px };
        let r = |l, t, n| RECT { left: 1000 + l, top: 500 + t, right: 1000 + l + n, bottom: 500 + t + n };
        let i = s.cut(&r(10, 10, 40)).unwrap();
        assert_eq!((i.w, i.h, i.px.len()), (40, 40, 6400));
        assert_eq!(i.px[0], 50);
        for bad in [r(60, 10, 30), r(80, 10, 40), r(-5, 0, 40), r(10, 10, 8)] { assert!(s.cut(&bad).is_none()); }
    }
}
