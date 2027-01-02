//! Menu chuột phải của một ứng dụng: gồm những mục nào, theo thứ tự nào.
use crate::apps::{explorer, title, Id};
use crate::jump::{Deed, What};
use crate::menu::{self, Item, HEAD};
use windows::core::w;
use windows::Win32::Foundation::*;
use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
use windows::Win32::System::Threading::{OpenProcess, TerminateProcess, PROCESS_TERMINATE};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_SHIFT};
use windows::Win32::UI::WindowsAndMessaging::*;

pub const OPEN: usize = 1;
pub const PIN: usize = 2;
pub const CLOSE: usize = 3;
pub const ADMIN: usize = 4;
pub const PLACE: usize = 5;
pub const ABOUT: usize = 6;
pub const STORE: usize = 7;
pub const REMOVE: usize = 8;
pub const QUIT: usize = 9;
pub const PEEK: usize = 10;
pub const SETTINGS: usize = 11;
pub const POWER: usize = 12;
/// Các công cụ của Windows, rồi các cửa sổ đang mở, rồi các mục của riêng ứng dụng.
const TOOL: usize = 20;
const WINDOW: usize = 100;
const DEED: usize = 200;
/// Nhiều nhất bấy nhiêu cửa sổ.
const WINDOWS: usize = 12;

/// Ứng dụng đang được hỏi.
#[derive(Clone, Default)]
pub struct Target {
    /// Bỏ trống là bấm vào chỗ không có ứng dụng nào.
    pub path: Option<String>,
    pub name: String,
    pub id: Id,
    pub wins: Vec<HWND>,
    pub pinned: bool,
    pub deeds: Vec<Deed>,
    pub at: POINT,
    /// Hỏi từ bảng ứng dụng, không phải từ biểu tượng trên thanh.
    pub far: bool,
}

pub enum Pick<'a> { Window(HWND), Deed(&'a Deed), Tool(&'static str), Own(usize) }

impl Target {
    pub fn has(&self, w: What) -> Option<&Deed> { self.deeds.iter().find(|d| d.what == w) }

    pub fn picked(&self, n: usize) -> Option<Pick<'_>> {
        Some(match n {
            DEED.. => Pick::Deed(self.deeds.get(n - DEED)?),
            WINDOW.. => Pick::Window(*self.wins.get(n - WINDOW)?),
            TOOL.. => Pick::Tool(TOOLS.get(n - TOOL)?.0),
            0 => return None,
            n => Pick::Own(n),
        })
    }

    /// Menu cao không quá `room`: thiếu chỗ thì bớt file gần đây trước, rồi tới danh sách cửa sổ.
    pub fn menu(&self, room: f32) -> Vec<Item> {
        let titles: Vec<String> = self.wins.iter().take(WINDOWS).map(|h| title(*h)).collect();
        let quit = !self.wins.is_empty() && self.killable() && unsafe { GetAsyncKeyState(VK_SHIFT.0 as i32) < 0 || allowed() || self.wins.iter().any(|h| IsHungAppWindow(*h).as_bool()) };
        let (mut each, mut wins) = (10, WINDOWS);
        loop {
            let v = self.items(&titles, each, wins, quit);
            if menu::height(&v) <= room || each == 0 && wins == 1 { return v; }
            if each > 3 { each -= 1; } else if wins > 4 { wins -= 1; } else if each > 0 { each -= 1; } else { wins -= 1; }
        }
    }

    fn items(&self, titles: &[String], each: usize, wins: usize, quit: bool) -> Vec<Item> {
        let mut v: Vec<Item> = titles.iter().take(wins).enumerate().map(|(n, t)| (WINDOW + n, short(t))).collect();
        let line = |v: &mut Vec<Item>| if v.last().is_some_and(|l| l.0 != 0) { v.push((0, String::new())); };
        line(&mut v);
        // Mỗi nhóm một tên; nhóm việc của ứng dụng thì không có tên và luôn hiện đủ.
        let (mut head, mut n, mut most) = (None, 0, each);
        for (i, d) in self.deeds.iter().enumerate() {
            match d.what {
                What::Head => { line(&mut v); (head, n, most) = (Some(&d.name).filter(|n| !n.is_empty()), 0, if d.name.is_empty() { usize::MAX } else { each }); }
                What::Link | What::File if n < most => {
                    if let Some(h) = head.take() { v.push((HEAD, short(h))); }
                    v.push((DEED + i, short(&d.name)));
                    n += 1;
                }
                _ => {}
            }
        }
        line(&mut v);
        v.push((OPEN, if self.wins.is_empty() { tr!("\u{E8A7}Mở", "\u{E8A7}Open") } else { tr!("\u{E8A7}Mở thêm cửa sổ", "\u{E8A7}New window") }.into()));
        if self.has(What::Admin).is_some() { v.push((ADMIN, tr!("\u{E7EF}Chạy bằng quyền quản trị", "\u{E7EF}Run as administrator").into())); }
        if self.has(What::Place).is_some() {
            v.push((PLACE, tr!("\u{E838}Mở vị trí file", "\u{E838}Open file location").into()));
            v.push((ABOUT, tr!("\u{E946}Thuộc tính", "\u{E946}Properties").into()));
        }
        if self.has(What::Store).is_some() { v.push((STORE, tr!("\u{E713}Cài đặt và gỡ ứng dụng", "\u{E713}App settings and uninstall").into())); }
        else if self.far && self.has(What::Place).is_some() { v.push((REMOVE, tr!("\u{E74D}Gỡ cài đặt…", "\u{E74D}Uninstall…").into())); }
        line(&mut v);
        v.push((PIN, if self.pinned { tr!("\u{E77A}Bỏ ghim", "\u{E77A}Unpin") } else { tr!("\u{E718}Ghim vào thanh", "\u{E718}Pin to dock") }.into()));
        if !self.wins.is_empty() { v.push((CLOSE, if self.wins.len() > 1 { tr!("\u{E8BB}Đóng tất cả cửa sổ", "\u{E8BB}Close all windows") } else { tr!("\u{E8BB}Đóng cửa sổ", "\u{E8BB}Close window") }.into())); }
        if quit { v.push((QUIT, tr!("\u{E7BA}Buộc dừng, mất phần chưa lưu", "\u{E7BA}End task, losing unsaved work").into())); }
        v
    }

    /// Buộc dừng File Explorer là mất cả nền màn hình; ứng dụng từ Store thì cửa sổ thuộc về một khung dùng chung.
    fn killable(&self) -> bool { self.id.exe != explorer() && !self.id.exe.ends_with("\\applicationframehost.exe") }

    pub fn kill(&self) -> bool {
        if !self.killable() { return false; }
        let mut pids: Vec<u32> = self.wins.iter().map(|h| unsafe { let mut p = 0; GetWindowThreadProcessId(*h, Some(&mut p)); p }).filter(|p| *p != 0 && *p != std::process::id()).collect();
        pids.sort();
        pids.dedup();
        pids.iter().filter(|p| unsafe {
            OpenProcess(PROCESS_TERMINATE, false, **p).is_ok_and(|h| { let ok = TerminateProcess(h, 1).is_ok(); let _ = CloseHandle(h); ok })
        }).count() == pids.len()
    }
}

/// Người dùng đã bật "End task" cho taskbar trong phần cài đặt dành cho nhà phát triển.
unsafe fn allowed() -> bool {
    let (mut v, mut n) = (0u32, 4u32);
    RegGetValueW(HKEY_CURRENT_USER, w!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced\\TaskbarDeveloperSettings"), w!("TaskbarEndTask"), RRF_RT_REG_DWORD, None, Some((&raw mut v).cast()), Some(&mut n)).is_ok() && v != 0
}

fn short(t: &str) -> String {
    // Chữ trong vùng dành riêng là ký hiệu của menu, tên của ứng dụng thì không được lẫn vào.
    let t: String = t.chars().filter(|c| !c.is_control() && !('\u{E000}'..='\u{F8FF}').contains(c)).collect();
    if t.chars().count() > 46 { t.chars().take(44).collect::<String>() + "…" } else { t }
}

/// Công cụ của Windows hay cần tới, như khi bấm chuột phải vào nút Start. Dấu * là mở bằng quyền quản trị.
const TOOLS: [(&str, &str, &str); 9] = [
    ("taskmgr.exe", "\u{E9D9}Quản lý tác vụ", "\u{E9D9}Task Manager"),
    ("ms-settings:", "\u{E713}Cài đặt Windows", "\u{E713}Windows Settings"),
    ("ms-settings:appsfeatures", "\u{E71D}Ứng dụng đã cài", "\u{E71D}Installed apps"),
    ("", "", ""),
    ("wt.exe", "\u{E756}Terminal", "\u{E756}Terminal"),
    ("*wt.exe", "\u{E7EF}Terminal bằng quyền quản trị", "\u{E7EF}Terminal as administrator"),
    ("shell:::{2559a1f3-21d7-11d4-bdaf-00c04f60b9f0}", "\u{E768}Chạy lệnh…", "\u{E768}Run…"),
    ("devmgmt.msc", "\u{E772}Quản lý thiết bị", "\u{E772}Device Manager"),
    ("diskmgmt.msc", "\u{EDA2}Quản lý ổ đĩa", "\u{EDA2}Disk Management"),
];

/// Menu khi bấm vào chỗ không phải ứng dụng; nút tìm kiếm thì có thêm các công cụ.
pub fn general(tools: bool) -> Vec<Item> {
    let mut v: Vec<Item> = Vec::new();
    if tools {
        v.extend(TOOLS.iter().enumerate().map(|(i, t)| if t.0.is_empty() { (0, String::new()) } else { (TOOL + i, tr!(t.1, t.2).into()) }));
        v.push((0, String::new()));
    }
    v.push((POWER, tr!("\u{E7E8}Khoá, ngủ, tắt máy…", "\u{E7E8}Lock, sleep, shut down…").into()));
    v.push((PEEK, tr!("\u{E7B3}Hiện taskbar Windows trong 20 giây", "\u{E7B3}Show the Windows taskbar for 20 seconds").into()));
    v.push((SETTINGS, tr!("\u{E713}Cài đặt đảo và thanh…", "\u{E713}Island and dock settings…").into()));
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn deed(what: What, name: &str) -> Deed { Deed { what, name: name.into(), data: Vec::new() } }

    fn shell() -> Target {
        let mut deeds = vec![deed(What::Head, "Gần đây")];
        deeds.extend((0..10).map(|i| deed(What::File, &format!("f{i}"))));
        deeds.extend([deed(What::Head, ""), deed(What::Link, "ISE"), deed(What::New, "New window"), deed(What::Admin, ""), deed(What::Place, "")]);
        Target { path: Some("a.lnk".into()), deeds, ..Default::default() }
    }

    #[test]
    fn running_as_administrator_is_offered_when_possible() {
        let mut t = shell();
        let ids = |t: &Target| t.menu(9999.0).iter().map(|i| i.0).collect::<Vec<_>>();
        assert!(ids(&t).contains(&ADMIN) && ids(&t).contains(&PLACE) && !ids(&t).contains(&CLOSE));
        t.deeds.retain(|d| d.what != What::Admin);
        assert!(!ids(&t).contains(&ADMIN));
    }

    #[test]
    fn a_low_screen_drops_recent_files_but_never_the_actions() {
        let t = shell();
        let (tall, low) = (t.menu(9999.0), t.menu(400.0));
        assert!(menu::height(&low) <= 400.0 && low.len() < tall.len());
        for n in [OPEN, ADMIN, PLACE, ABOUT, PIN] { assert!(low.iter().any(|i| i.0 == n)); }
        assert!(low.iter().any(|i| i.1 == "ISE") && !low.iter().any(|i| i.1 == "New window"));
    }

    #[test]
    fn a_row_leads_back_to_what_it_shows() {
        let t = shell();
        for (n, name) in t.menu(9999.0) { if let Some(Pick::Deed(d)) = t.picked(n).filter(|_| n != HEAD) { assert_eq!(d.name, name); } }
        assert!(t.picked(0).is_none() && matches!(t.picked(TOOL), Some(Pick::Tool("taskmgr.exe"))));
    }

    #[test]
    fn no_separator_starts_or_ends_a_menu_or_stands_twice() {
        for v in [shell().menu(9999.0), Target::default().menu(9999.0), general(true), general(false)] {
            assert!(v[0].0 != 0 && v.last().unwrap().0 != 0 && v.windows(2).all(|p| p[0].0 != 0 || p[1].0 != 0));
        }
    }
}
