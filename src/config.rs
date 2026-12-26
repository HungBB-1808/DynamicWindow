//! Cài đặt của người dùng: lưu ở %APPDATA%\DynamicWindows\settings.txt.
use std::fs;
use std::path::{Path, PathBuf};
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::Registry::*;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Glass {
    /// Kính lỏng khi cắm sạc, kính mờ khi chạy pin.
    Auto,
    Liquid,
    Frosted,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Align { Left, Center, Right }

pub const SIZES: [u32; 4] = [85, 100, 115, 130];
pub const MAX_GAP: u32 = 24;

#[derive(Clone, PartialEq, Debug)]
pub struct Config {
    pub glass: Glass,
    /// Phần trăm so với cỡ chuẩn, một trong SIZES.
    pub size: u32,
    pub align: Align,
    /// Khoảng cách tới mép trên màn hình.
    pub gap: u32,
    /// Mã nhận dạng màn hình; rỗng là màn hình chính.
    pub monitor: String,
    pub music: bool,
    pub levels: bool,
    pub timer: bool,
    pub battery: bool,
    pub fullscreen: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self { glass: Glass::Auto, size: 100, align: Align::Center, gap: 8, monitor: String::new(),
            music: true, levels: true, timer: true, battery: true, fullscreen: true }
    }
}

impl Config {
    /// Dòng lạ hoặc giá trị sai thì bỏ qua và dùng mặc định, để file hỏng không làm app chết.
    pub fn parse(text: &str) -> Self {
        let mut c = Self::default();
        for l in text.lines() {
            let Some((k, v)) = l.split_once('=') else { continue };
            let v = v.trim();
            let flag = |old: bool| match v { "1" => true, "0" => false, _ => old };
            match k.trim() {
                "glass" => c.glass = match v { "liquid" => Glass::Liquid, "frosted" => Glass::Frosted, _ => Glass::Auto },
                "align" => c.align = match v { "left" => Align::Left, "right" => Align::Right, _ => Align::Center },
                "size" => if let Some(s) = v.parse().ok().filter(|s| SIZES.contains(s)) { c.size = s; },
                "gap" => if let Ok(g) = v.parse::<u32>() { c.gap = g.min(MAX_GAP); },
                "monitor" => c.monitor = v.into(),
                "music" => c.music = flag(c.music),
                "levels" => c.levels = flag(c.levels),
                "timer" => c.timer = flag(c.timer),
                "battery" => c.battery = flag(c.battery),
                "fullscreen" => c.fullscreen = flag(c.fullscreen),
                _ => {}
            }
        }
        c
    }

    pub fn text(&self) -> String {
        let glass = match self.glass { Glass::Auto => "auto", Glass::Liquid => "liquid", Glass::Frosted => "frosted" };
        let align = match self.align { Align::Left => "left", Align::Center => "center", Align::Right => "right" };
        format!("glass={glass}\nsize={}\nalign={align}\ngap={}\nmonitor={}\nmusic={}\nlevels={}\ntimer={}\nbattery={}\nfullscreen={}\n",
            self.size, self.gap, self.monitor, self.music as u8, self.levels as u8, self.timer as u8, self.battery as u8, self.fullscreen as u8)
    }

    pub fn load(dir: &Path) -> Self {
        fs::read_to_string(dir.join("settings.txt")).map(|t| Self::parse(&t)).unwrap_or_default()
    }

    /// Ghi ra file tạm rồi đổi tên, để mất điện giữa chừng cũng không hỏng file.
    pub fn save(&self, dir: &Path) -> std::io::Result<()> {
        fs::create_dir_all(dir)?;
        let tmp = dir.join("settings.tmp");
        fs::write(&tmp, self.text())?;
        fs::rename(tmp, dir.join("settings.txt"))
    }
}

pub fn folder() -> PathBuf {
    std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir).join("DynamicWindows")
}

const RUN: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
/// Nơi Task Manager ghi lại ứng dụng khởi động nào đã bị người dùng tắt.
const APPROVED: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\StartupApproved\\Run");
const NAME: PCWSTR = w!("DynamicWindows");

fn command() -> Option<String> {
    Some(format!("\"{}\"", std::env::current_exe().ok()?.display()))
}

pub fn autostart() -> bool {
    unsafe {
        if RegGetValueW(HKEY_CURRENT_USER, RUN, NAME, RRF_RT_REG_SZ, None, None, None) != ERROR_SUCCESS { return false; }
        let (mut v, mut n) = ([0u8; 12], 12u32);
        let r = RegGetValueW(HKEY_CURRENT_USER, APPROVED, NAME, RRF_RT_REG_BINARY, None, Some(v.as_mut_ptr().cast()), Some(&mut n));
        // Số lẻ nghĩa là đã tắt trong Task Manager.
        r != ERROR_SUCCESS || v[0] & 1 == 0
    }
}

pub fn set_autostart(on: bool) -> bool {
    unsafe {
        if !on { let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN, NAME); return !autostart(); }
        let Some(c) = command() else { return false };
        let c = HSTRING::from(c);
        let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, APPROVED, NAME);
        RegSetKeyValueW(HKEY_CURRENT_USER, RUN, NAME, REG_SZ.0, Some(c.as_ptr().cast()), (c.len() as u32 + 1) * 2) == ERROR_SUCCESS
    }
}

/// Nếu người dùng đã chuyển file chạy sang chỗ khác thì sửa lại đường dẫn.
pub fn refresh_autostart() {
    if autostart() { set_autostart(true); }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn survives_a_round_trip() {
        let c = Config { glass: Glass::Frosted, size: 115, align: Align::Right, gap: 3, monitor: r"\\?\DISPLAY#X=1".into(),
            music: false, levels: false, timer: true, battery: false, fullscreen: false };
        assert_eq!(Config::parse(&c.text()), c);
    }

    #[test]
    fn broken_files_fall_back_to_defaults() {
        assert_eq!(Config::parse(""), Config::default());
        assert_eq!(Config::parse("size=9999\nglass=??\nmusic=maybe\n\0\u{fffd}garbage\ngap=-4"), Config::default());
        assert_eq!(Config::parse("gap=500").gap, MAX_GAP);
    }
}
