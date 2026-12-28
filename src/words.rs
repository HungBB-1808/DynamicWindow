//! Tiếng Việt hoặc tiếng Anh. Mỗi câu viết đủ hai thứ tiếng ngay tại chỗ dùng, nên không thể sót.
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use windows::Win32::Globalization::{GetUserDefaultLocaleName, GetUserDefaultUILanguage};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyboardLayoutList, HKL};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Lang { Auto, Vi, En }

static ENGLISH: AtomicBool = AtomicBool::new(false);
pub fn english() -> bool { ENGLISH.load(Relaxed) }

/// Các tiến trình phụ mở ra sau đó dùng theo.
const PASS: &str = "DW_ENGLISH";

/// Chọn thứ tiếng. Trả về có đổi so với trước không.
pub fn choose(l: Lang) -> bool {
    let en = match l { Lang::Vi => false, Lang::En => true, Lang::Auto => !vietnamese() };
    std::env::set_var(PASS, if en { "1" } else { "0" });
    ENGLISH.swap(en, Relaxed) != en
}

/// Dùng trong tiến trình phụ.
pub fn inherit() { ENGLISH.store(std::env::var(PASS).is_ok_and(|v| v == "1"), Relaxed); }

/// Máy của người Việt hay để Windows tiếng Anh, nên xem cả vùng và bàn phím đã cài.
fn vietnamese() -> bool {
    const VI: u16 = 0x2A;
    let mut b = [0u16; 85];
    let n = unsafe { GetUserDefaultLocaleName(&mut b) }.max(1) as usize - 1;
    let place = String::from_utf16_lossy(&b[..n]).to_lowercase();
    let shown = unsafe { GetUserDefaultUILanguage() };
    shown & 0x3FF == VI || place.starts_with("vi") || place.ends_with("-vn") || keyboard(VI)
}

fn keyboard(lang: u16) -> bool {
    let mut b = [HKL::default(); 32];
    let n = unsafe { GetKeyboardLayoutList(Some(&mut b)) }.clamp(0, 32) as usize;
    b[..n].iter().any(|h| h.0 as usize as u16 & 0x3FF == lang)
}

/// Một câu cố định, hai thứ tiếng.
macro_rules! tr { ($vi:expr, $en:expr) => { if $crate::words::english() { $en } else { $vi } } }

/// Một câu có chỗ điền, như `format!`.
macro_rules! trf { ($vi:literal, $en:literal $(, $a:expr)* $(,)?) => { if $crate::words::english() { format!($en $(, $a)*) } else { format!($vi $(, $a)*) } } }
