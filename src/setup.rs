//! Bộ cài nằm ngay trong chương trình: file tải về có chữ "Setup" trong tên thì tự cài. Chỉ cài cho
//! tài khoản đang dùng nên không cần quyền quản trị. Gỡ như mọi ứng dụng khác, trong Cài đặt Windows.
use crate::config::{self, Config};
use crate::words;
use std::ffi::OsString;
use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, Instant};
use windows::core::{w, Interface, Result, BOOL, HSTRING, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Registry::*;
use windows::Win32::System::Threading::{OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE};
use windows::Win32::UI::Controls::*;
use windows::Win32::UI::Shell::{FOLDERID_LocalAppData, FOLDERID_Programs, IShellLinkW, SHGetKnownFolderPath, ShellLink, KF_FLAG_DEFAULT};
use windows::Win32::UI::WindowsAndMessaging::*;

const NAME: &str = "DynamicWindows";
const EXE: &str = "DynamicWindows.exe";
const VERSION: &str = env!("CARGO_PKG_VERSION");
/// Windows 10 bản 2004: bản đầu tiên cho ẩn lớp kính khỏi ảnh chụp của chính nó.
const OLDEST: u32 = 19041;

pub enum Job { Install { quiet: bool }, Remove { quiet: bool }, Sweep { pid: u32, quiet: bool } }

pub fn job(first: Option<&OsString>, rest: Option<&OsString>) -> Option<Job> {
    let quiet = rest.is_some_and(|a| a == "--quiet");
    match first {
        Some(a) if a == "--install" => Some(Job::Install { quiet }),
        Some(a) if a == "--uninstall" => Some(Job::Remove { quiet }),
        Some(a) if a == "--sweep" || a == "--sweep-quiet" => Some(Job::Sweep { pid: rest?.to_str()?.parse().ok()?, quiet: a == "--sweep-quiet" }),
        None if std::env::current_exe().ok().and_then(|e| e.file_name().map(|n| named(&n.to_string_lossy()))) == Some(true) => Some(Job::Install { quiet: false }),
        _ => None,
    }
}

fn named(file: &str) -> bool { file.to_lowercase().contains("setup") }

pub fn run(j: Job) {
    unsafe { let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED); }
    let place = Place::find();
    words::choose(Config::load(&place.settings).lang);
    let (quiet, r) = match j { Job::Install { quiet } => (quiet, install(&place, quiet)), Job::Remove { quiet } => (quiet, remove(&place, quiet)), Job::Sweep { pid, quiet } => (quiet, sweep(&place, pid, quiet)) };
    if let Err(e) = r {
        if !quiet { say(tr!("Chưa làm xong", "Something went wrong"), &e, TD_ERROR_ICON); }
        std::process::exit(1);
    }
}

type Done = std::result::Result<(), String>;

/// Những chỗ bộ cài đụng tới.
struct Place { dir: PathBuf, link: PathBuf, key: String, settings: PathBuf, test: bool }

impl Place {
    fn find() -> Self {
        let known = |id| unsafe { SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).map(|p| { let s = p.to_string().unwrap_or_default(); CoTaskMemFree(Some(p.0.cast())); PathBuf::from(s) }) }.unwrap_or_default();
        const KEYS: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\";
        // Khi thử thì mọi thứ nằm trong một thư mục riêng, không đụng tới bản đang dùng.
        if let Some(t) = std::env::var_os("DW_SETUP").map(PathBuf::from) {
            return Self { dir: t.join("app"), link: t.join("DynamicWindows.lnk"), key: format!("{KEYS}{NAME}.Test"), settings: t.join("settings"), test: true };
        }
        Self { dir: known(&FOLDERID_LocalAppData).join("Programs").join(NAME), link: known(&FOLDERID_Programs).join("DynamicWindows.lnk"), key: format!("{KEYS}{NAME}"), settings: config::folder(), test: false }
    }
    fn exe(&self) -> PathBuf { self.dir.join(EXE) }
}

fn install(p: &Place, quiet: bool) -> Done {
    let build = crate::windows_build().split('.').next().and_then(|b| b.parse().ok()).unwrap_or(u32::MAX);
    if build < OLDEST { return Err(tr!("Cần Windows 11, hoặc Windows 10 bản 2004 trở lên.", "Windows 11, or Windows 10 version 2004 or later, is required.").into()); }
    let had = p.exe().exists();
    let mut auto = config::autostart() || !had;
    if !quiet {
        let title = if had { trf!("Cập nhật lên DynamicWindows {}", "Update to DynamicWindows {}", VERSION) } else { trf!("Cài DynamicWindows {}", "Install DynamicWindows {}", VERSION) };
        let text = trf!("Đảo động và thanh ứng dụng kính lỏng cho Windows.\n\nChỉ cài cho tài khoản của bạn, không cần quyền quản trị:\n{}", "A liquid glass Dynamic Island and dock for Windows.\n\nInstalls for your account only, no administrator rights needed:\n{}", p.dir.display());
        // Lần đầu thì nói trước những gì sẽ đổi trong Windows.
        let text = if had { text } else { format!("{text}\n\n{}", tr!("Thanh ứng dụng sẽ thay chỗ taskbar của Windows, và tin nhắn đến được hiện trên đảo. Cả hai tắt được trong Cài đặt. Thoát hoặc gỡ thì taskbar trở lại.", "The dock takes the place of the Windows taskbar, and incoming messages show on the island. You can turn off both in Settings. The taskbar comes back when you quit or uninstall.")) };
        let Some(on) = ask(&title, &text, if had { tr!("Cập nhật", "Update") } else { tr!("Cài đặt", "Install") }, tr!("Tự chạy cùng Windows", "Start with Windows"), auto) else { return Ok(()) };
        auto = on;
    }
    let me = std::env::current_exe().and_then(std::fs::read).map_err(|e| e.to_string())?;
    stop(p.test)?;
    std::fs::create_dir_all(&p.dir).map_err(|e| e.to_string())?;
    // Ghi nội dung chứ không chép file, để bản cài không mang dấu "tải từ mạng" của file tải về.
    let fresh = p.dir.join("DynamicWindows.new");
    std::fs::write(&fresh, &me).map_err(|e| e.to_string())?;
    retry(|| std::fs::rename(&fresh, p.exe()))?;
    let _ = std::fs::write(p.dir.join("LICENSE.txt"), include_str!("../LICENSE"));
    let _ = std::fs::write(p.dir.join("THIRD-PARTY.txt"), include_str!("../THIRD-PARTY.txt"));
    shortcut(p).map_err(|e| e.message())?;
    register(p, me.len() as u32 / 1024);
    if !p.test && !quiet { config::set_autostart_at(&p.exe(), auto); }
    let mut c = Command::new(p.exe());
    if p.test { c.arg("--debug").arg(&p.settings); }
    c.current_dir(&p.dir).spawn().map(|_| ()).map_err(|e| e.to_string())
}

fn remove(p: &Place, quiet: bool) -> Done {
    let mut all = false;
    if !quiet {
        let Some(on) = ask(tr!("Gỡ DynamicWindows?", "Uninstall DynamicWindows?"), tr!("Taskbar của Windows sẽ trở lại như trước.", "The Windows taskbar will come back as it was."), tr!("Gỡ", "Uninstall"), tr!("Xoá cả cài đặt và nhật ký", "Also delete settings and logs"), false) else { return Ok(()) };
        all = on;
    }
    stop(p.test)?;
    if !p.test { config::set_autostart(false); }
    let _ = std::fs::remove_file(&p.link);
    unsafe { let _ = RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(&p.key)); }
    if all { let _ = std::fs::remove_dir_all(&p.settings); }
    // File đang chạy không tự xoá được, mà dời đi thì chỉ được trong cùng ổ đĩa. Nên để một bản sao
    // trong thư mục tạm, nơi Windows tự dọn, làm nốt sau khi bản này thoát.
    let temp = std::env::temp_dir();
    let copy = temp.join(format!("DynamicWindows-{}.exe", std::process::id()));
    std::env::current_exe().and_then(|me| std::fs::copy(me, &copy)).map_err(|e| e.to_string())?;
    Command::new(copy).arg(if quiet { "--sweep-quiet" } else { "--sweep" }).arg(std::process::id().to_string()).current_dir(temp).spawn().map(|_| ()).map_err(|e| e.to_string())
}

/// Phần cuối của việc gỡ, chạy từ bản sao: đợi bản gốc thoát rồi xoá các file đã cài.
fn sweep(p: &Place, pid: u32, quiet: bool) -> Done {
    unsafe { if let Ok(h) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) { WaitForSingleObject(h, 10_000); let _ = CloseHandle(h); } }
    if p.exe().exists() { retry(|| std::fs::remove_file(p.exe()))?; }
    for f in ["DynamicWindows.new", "LICENSE.txt", "THIRD-PARTY.txt"] { let _ = std::fs::remove_file(p.dir.join(f)); }
    // Chỉ xoá khi đã trống: người dùng có để gì của họ ở đây thì vẫn còn.
    let _ = std::fs::remove_dir(&p.dir);
    if !quiet { say(tr!("Đã gỡ DynamicWindows", "DynamicWindows was uninstalled"), "", TD_INFORMATION_ICON); }
    Ok(())
}

/// Bảo đảo đang chạy thoát đàng hoàng, để nó kịp trả lại taskbar.
fn stop(test: bool) -> Done {
    unsafe {
        let Ok(h) = FindWindowW(w!("DynamicWindowsIsland"), if test { crate::TEST_NAME } else { crate::REAL_NAME }) else { return Ok(()) };
        let mut pid = 0;
        GetWindowThreadProcessId(h, Some(&mut pid));
        let gone = OpenProcess(PROCESS_SYNCHRONIZE, false, pid);
        let _ = PostMessageW(Some(h), WM_CLOSE, WPARAM(0), LPARAM(0));
        if let Ok(p) = gone {
            let r = WaitForSingleObject(p, 10_000);
            let _ = CloseHandle(p);
            if r == WAIT_OBJECT_0 { return Ok(()); }
        }
        Err(tr!("DynamicWindows đang chạy và chưa thoát được. Hãy thoát nó rồi thử lại.", "DynamicWindows is still running. Quit it and try again.").into())
    }
}

/// Tiến trình phụ có thể còn giữ file thêm một lúc.
fn retry(mut f: impl FnMut() -> std::io::Result<()>) -> Done {
    let since = Instant::now();
    loop {
        match f() {
            Ok(()) => return Ok(()),
            Err(e) if since.elapsed() > Duration::from_secs(6) => return Err(e.to_string()),
            Err(_) => std::thread::sleep(Duration::from_millis(150)),
        }
    }
}

fn shortcut(p: &Place) -> Result<()> {
    unsafe {
        let l: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        l.SetPath(&HSTRING::from(p.exe().as_os_str()))?;
        l.SetWorkingDirectory(&HSTRING::from(p.dir.as_os_str()))?;
        l.cast::<IPersistFile>()?.Save(&HSTRING::from(p.link.as_os_str()), true)
    }
}

/// Mục trong danh sách ứng dụng đã cài của Windows.
fn register(p: &Place, size: u32) {
    let key = HSTRING::from(&p.key);
    let text = |n: PCWSTR, v: String| unsafe { let v = HSTRING::from(v); let _ = RegSetKeyValueW(HKEY_CURRENT_USER, &key, n, REG_SZ.0, Some(v.as_ptr().cast()), (v.len() as u32 + 1) * 2); };
    let num = |n: PCWSTR, v: u32| unsafe { let _ = RegSetKeyValueW(HKEY_CURRENT_USER, &key, n, REG_DWORD.0, Some((&raw const v).cast()), 4); };
    let exe = p.exe().display().to_string();
    text(w!("DisplayName"), NAME.into());
    text(w!("DisplayVersion"), VERSION.into());
    text(w!("Publisher"), "HungBB-1808".into());
    text(w!("DisplayIcon"), exe.clone());
    text(w!("InstallLocation"), p.dir.display().to_string());
    text(w!("UninstallString"), format!("\"{exe}\" --uninstall"));
    text(w!("QuietUninstallString"), format!("\"{exe}\" --uninstall --quiet"));
    text(w!("URLInfoAbout"), "https://github.com/HungBB-1808/DynamicWindow".into());
    num(w!("EstimatedSize"), size);
    num(w!("NoModify"), 1);
    num(w!("NoRepair"), 1);
}

/// Hỏi có làm không, kèm một ô đánh dấu. None là thôi.
fn ask(title: &str, text: &str, yes: &str, tick: &str, on: bool) -> Option<bool> {
    let (title, text, yes, tick) = (HSTRING::from(title), HSTRING::from(text), HSTRING::from(yes), HSTRING::from(tick));
    let no = HSTRING::from(tr!("Thôi", "Cancel"));
    let buttons = [TASKDIALOG_BUTTON { nButtonID: 100, pszButtonText: PCWSTR(yes.as_ptr()) }, TASKDIALOG_BUTTON { nButtonID: IDCANCEL.0, pszButtonText: PCWSTR(no.as_ptr()) }];
    let mut c = dialog(&title, &text);
    (c.cButtons, c.pButtons, c.nDefaultButton) = (2, buttons.as_ptr(), 100);
    c.pszVerificationText = PCWSTR(tick.as_ptr());
    if on { c.dwFlags = c.dwFlags | TDF_VERIFICATION_FLAG_CHECKED; }
    let (mut pick, mut ticked) = (0, BOOL(0));
    unsafe { TaskDialogIndirect(&c, Some(&mut pick), None, Some(&mut ticked)).ok()?; }
    (pick == 100).then_some(ticked.as_bool())
}

fn say(title: &str, text: &str, icon: PCWSTR) {
    let (title, text) = (HSTRING::from(title), HSTRING::from(text));
    let mut c = dialog(&title, &text);
    c.dwFlags = TDF_ALLOW_DIALOG_CANCELLATION | TDF_SIZE_TO_CONTENT;
    c.Anonymous1.pszMainIcon = icon;
    c.dwCommonButtons = TDCBF_OK_BUTTON;
    unsafe { let _ = TaskDialogIndirect(&c, None, None, None); }
}

fn dialog(title: &HSTRING, text: &HSTRING) -> TASKDIALOGCONFIG {
    let mut c = TASKDIALOGCONFIG { cbSize: std::mem::size_of::<TASKDIALOGCONFIG>() as u32, dwFlags: TDF_ALLOW_DIALOG_CANCELLATION | TDF_SIZE_TO_CONTENT | TDF_USE_HICON_MAIN, ..Default::default() };
    c.pszWindowTitle = w!("DynamicWindows");
    c.pszMainInstruction = PCWSTR(title.as_ptr());
    c.pszContent = PCWSTR(text.as_ptr());
    unsafe {
        let inst = windows::Win32::System::LibraryLoader::GetModuleHandleW(None).map(|h| HINSTANCE(h.0)).unwrap_or_default();
        c.Anonymous1.hMainIcon = LoadImageW(Some(inst), PCWSTR(1 as _), IMAGE_ICON, 48, 48, LR_DEFAULTCOLOR).map(|h| HICON(h.0)).unwrap_or_default();
    }
    c
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_file_called_setup_installs_itself() {
        assert!(named("DynamicWindows-Setup-0.2.0.exe") && named("dynamicwindows-setup (1).exe"));
        assert!(!named("DynamicWindows.exe") && !named("dynamic-windows.exe"));
        let q = OsString::from("--quiet");
        assert!(matches!(job(Some(&"--uninstall".into()), Some(&q)), Some(Job::Remove { quiet: true })));
        assert!(matches!(job(Some(&"--install".into()), None), Some(Job::Install { quiet: false })));
        assert!(matches!(job(Some(&"--sweep-quiet".into()), Some(&"42".into())), Some(Job::Sweep { pid: 42, quiet: true })));
        assert!(job(Some(&"--sweep".into()), None).is_none() && job(Some(&"--debug".into()), None).is_none());
    }
}
