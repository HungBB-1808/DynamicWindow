//! Logo thật của các ứng dụng. Ứng dụng có trên máy thì lấy biểu tượng của chính nó; dịch vụ web
//! không có file trên máy thì vẽ từ nét gốc. Logo thuộc về chủ của chúng, ở đây chỉ dùng để chỉ
//! đúng dịch vụ đó.
use crate::apps::{Ask, Icon, Shell};
use crate::gpu::{Bitmap, Gpu};
use std::collections::HashMap;

pub const MESSENGER: &str = "svg:messenger";
pub const FACEBOOK: &str = "svg:facebook";
pub const GMAIL: &str = "svg:gmail";
pub const ZALO: &str = "shell:AppsFolder\\com.vng.zalo";
/// Cỡ của logo trên ô chọn và của logo nhỏ ở góc ảnh đại diện.
pub const BIG: f32 = 60.0;
pub const SMALL: f32 = 16.0;

const BUBBLE: &str = r##"<path fill="#0866ff" d="M12 0C5.24 0 0 4.952 0 11.64c0 3.499 1.434 6.521 3.769 8.61a.96.96 0 0 1 .323.683l.065 2.135a.96.96 0 0 0 1.347.85l2.381-1.053a.96.96 0 0 1 .641-.046A13 13 0 0 0 12 23.28c6.76 0 12-4.952 12-11.64S18.76 0 12 0m6.806 7.44c.522-.03.971.567.63 1.094l-4.178 6.457a.707.707 0 0 1-.977.208l-3.87-2.504a.44.44 0 0 0-.49.007l-4.363 3.01c-.637.438-1.415-.317-.995-.966l4.179-6.457a.706.706 0 0 1 .977-.21l3.87 2.505c.15.097.344.094.491-.007l4.362-3.008a.7.7 0 0 1 .364-.13"/>"##;
const ROUND_F: &str = r##"<path fill="#0866ff" d="M9.101 23.691v-7.98H6.627v-3.667h2.474v-1.58c0-4.085 1.848-5.978 5.858-5.978.401 0 .955.042 1.468.103a8.68 8.68 0 0 1 1.141.195v3.325a8.623 8.623 0 0 0-.653-.036 26.805 26.805 0 0 0-.733-.009c-.707 0-1.259.096-1.675.309a1.686 1.686 0 0 0-.679.622c-.258.42-.374.995-.374 1.752v1.297h3.919l-.386 2.103-.287 1.564h-3.246v8.245C19.396 23.238 24 18.179 24 12.044c0-6.627-5.373-12-12-12s-12 5.373-12 12c0 5.628 3.874 10.35 9.101 11.647Z"/>"##;
const ENVELOPE: &str = r##"<path fill="#4285f4" d="M58 108h14V74L52 59v43c0 3.32 2.69 6 6 6"/><path fill="#34a853" d="M120 108h14c3.32 0 6-2.69 6-6V59l-20 15"/><path fill="#fbbc04" d="M120 48v26l20-15v-8c0-7.42-8.47-11.65-14.4-7.2"/><path fill="#ea4335" d="M72 74V48l24 18 24-18v26L96 92"/><path fill="#c5221f" d="M52 51v8l20 15V48l-5.6-4.2c-5.94-4.45-14.4-.22-14.4 7.2"/>"##;

/// Bản vẽ của logo, trên ô trắng bo góc hoặc để trần khi nhỏ.
fn svg(key: &str, tile: bool) -> Option<String> {
    // Hình, bề rộng của nó, và góc trên trái để hình nằm giữa ô vuông.
    let (art, wide, x, y) = match key {
        MESSENGER => (BUBBLE, 24.0, 0.0, -0.2),
        FACEBOOK => (ROUND_F, 24.0, 0.0, 0.0),
        GMAIL => (ENVELOPE, 88.0, 52.0, 31.0),
        _ => return None,
    };
    let (k, plate) = if tile { (40.0 / wide, r##"<rect width="64" height="64" rx="18.5" fill="#ffffff"/>"##) } else { (64.0 / wide, "") };
    let pad = if tile { 12.0 } else { 0.0 };
    Some(format!(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64">{plate}<g transform="translate({pad} {pad}) scale({k}) translate({} {})">{art}</g></svg>"#, -x, -y))
}

#[derive(Default)]
pub struct Logos(HashMap<(String, u32), Option<Bitmap>>);

impl Logos {
    /// Logo rộng `px`. Chưa có thì hỏi Windows, và trả về None cho tới khi `got` nhận được.
    pub fn get(&mut self, gpu: &Gpu, shell: &mut Shell, key: &str, px: u32, tile: bool) -> Option<Bitmap> {
        if let Some(b) = self.0.get(&(key.into(), px)) { return b.clone(); }
        let b = svg(key, tile).and_then(|s| gpu.svg(&s, px));
        if b.is_none() && !key.starts_with("svg:") { shell.ask(Ask::Icon(key.into(), px as i32)); }
        self.0.insert((key.into(), px), b.clone());
        b
    }
    /// Có đang chờ biểu tượng này không; có thì nhận lấy.
    pub fn got(&mut self, gpu: &Gpu, path: &str, icon: Option<&Icon>) -> bool {
        let mut wait: Vec<_> = self.0.iter_mut().filter(|(k, v)| k.0 == path && v.is_none()).collect();
        if wait.is_empty() { return false; }
        let Some(i) = icon else { return true };
        // Có thể đang chờ nhiều cỡ: ưu tiên đúng cỡ vừa nhận.
        wait.sort_by_key(|(k, _)| k.1.abs_diff(i.w));
        *wait[0].1 = gpu.bitmap(i.w, i.h, &i.px);
        true
    }
    pub fn forget(&mut self) { self.0.clear(); }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_services_without_a_program_are_drawn() {
        assert!(svg(MESSENGER, true).unwrap().contains("rect") && !svg(GMAIL, false).unwrap().contains("rect"));
        assert!(svg(ZALO, true).is_none());
    }
}
