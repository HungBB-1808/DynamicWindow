//! Trả lời hoặc mở một tin qua chính thông báo của ứng dụng, đúng như khi bấm vào thông báo của
//! Windows. Nhờ vậy ứng dụng nào có ô trả lời trong thông báo thì đảo cũng trả lời được, không cần
//! biết trước đó là ứng dụng gì.
use std::path::PathBuf;
use windows::core::{GUID, HSTRING, PCWSTR, PWSTR};
use windows::Data::Xml::Dom::XmlDocument;
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::Storage::EnhancedStorage::PKEY_AppUserModel_ToastActivatorCLSID;
use windows::Win32::System::Com::*;
use windows::Win32::System::Registry::*;
use windows::Win32::UI::Notifications::{INotificationActivationCallback, NOTIFICATION_USER_INPUT_DATA};
use windows::Win32::UI::Shell::{IShellItem2, SHCreateItemFromParsingName};
use windows::Win32::UI::WindowsAndMessaging::{AllowSetForegroundWindow, ASFW_ANY};

/// System.AppUserModel.PackageInstallPath, không có sẵn trong thư viện.
const INSTALL_PATH: PROPERTYKEY = PROPERTYKEY { fmtid: GUID::from_u128(0x9F4C2855_9F79_4B39_A8D0_E1D42DE1D5F3), pid: 15 };

/// Những gì thông báo cho phép làm.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Acts {
    /// Tham số khi bấm vào thông báo.
    pub open: String,
    /// Tên ô nhập và tham số của nút gửi.
    pub reply: Option<(String, String)>,
}

/// Cách gọi lại ứng dụng.
#[derive(Clone, PartialEq, Debug)]
pub struct Way { pub app: String, pub clsid: GUID, pub acts: Acts }

/// Đọc ô trả lời và nút gửi từ nội dung thông báo.
pub fn acts(x: &XmlDocument) -> Acts {
    let get = |path: &str| x.SelectSingleNode(&HSTRING::from(path)).and_then(|n| n.InnerText()).map(|s| s.to_string()).unwrap_or_default();
    let field = get("/toast/actions/input[@type='text']/@id");
    // Nút gắn với ô nhập là nút gửi; không ghi rõ thì chỉ nhận khi có đúng một nút.
    let own = |f: &str| {
        if f.contains(['\'', '"']) { return None; }
        let at = format!("/toast/actions/action[@hint-inputId='{f}' and not(@activationType='protocol')]/@arguments");
        let one = "/toast[count(actions/action)=1]/actions/action[not(@activationType='protocol') and not(@activationType='system')]/@arguments";
        [at.as_str(), one].iter().map(|p| get(p)).find(|a| !a.is_empty())
    };
    let kind = get("/toast/@activationType");
    Acts { open: if kind == "protocol" { String::new() } else { get("/toast/@launch") }, reply: if field.is_empty() { None } else { own(&field).map(|a| (field, a)) } }
}

/// Tìm nơi nhận của ứng dụng: trong registry, ở lối tắt, hoặc trong gói cài.
pub fn way(app: &str, acts: Acts) -> Option<Way> {
    if acts == Acts::default() { return None; }
    let clsid = registered(app).or_else(|| installed(app))?;
    (clsid != GUID::zeroed()).then(|| Way { app: app.into(), clsid, acts })
}

fn guid(s: &str) -> Option<GUID> {
    let s = s.trim().trim_start_matches('{').trim_end_matches('}');
    let ok = s.len() == 36 && s.bytes().enumerate().all(|(i, b)| if [8, 13, 18, 23].contains(&i) { b == b'-' } else { b.is_ascii_hexdigit() });
    ok.then(|| GUID::from_u128(u128::from_str_radix(&s.replace('-', ""), 16).unwrap_or(0)))
}

fn registered(app: &str) -> Option<GUID> {
    let key = HSTRING::from(format!("Software\\Classes\\AppUserModelId\\{app}"));
    [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE].into_iter().find_map(|root| unsafe {
        let mut b = [0u16; 64];
        let mut n = size_of_val(&b) as u32;
        RegGetValueW(root, &key, windows::core::w!("CustomActivator"), RRF_RT_REG_SZ, None, Some(b.as_mut_ptr().cast()), Some(&mut n)).ok().ok()?;
        guid(String::from_utf16_lossy(&b).trim_end_matches('\0'))
    })
}

fn installed(app: &str) -> Option<GUID> {
    unsafe {
        let item: IShellItem2 = SHCreateItemFromParsingName(&HSTRING::from(format!("shell:AppsFolder\\{app}")), None).ok()?;
        if let Ok(g) = item.GetCLSID(&PKEY_AppUserModel_ToastActivatorCLSID) { return Some(g); }
        let dir = PathBuf::from(string(&item, &INSTALL_PATH)?);
        let x = XmlDocument::new().ok()?;
        x.LoadXml(&HSTRING::from(std::fs::read_to_string(dir.join("AppxManifest.xml")).ok()?.trim_start_matches('\u{feff}'))).ok()?;
        let id = app.split_once('!')?.1;
        if id.contains('\'') { return None; }
        let at = format!("//*[local-name()='Application' and @Id='{id}']//*[local-name()='ToastNotificationActivation']/@ToastActivatorCLSID");
        guid(&x.SelectSingleNode(&HSTRING::from(at)).ok()?.InnerText().ok()?.to_string())
    }
}

unsafe fn string(i: &IShellItem2, k: &PROPERTYKEY) -> Option<String> {
    let p: PWSTR = i.GetString(k).ok()?;
    let s = p.to_string().ok();
    CoTaskMemFree(Some(p.0.cast()));
    s.filter(|s| !s.is_empty())
}

impl Way {
    pub fn can_reply(&self) -> bool { self.acts.reply.is_some() }

    /// Gọi ứng dụng. `text` rỗng là chỉ mở. Có thể phải chờ ứng dụng khởi động, nên đừng gọi từ
    /// luồng vẽ.
    pub fn go(&self, text: Option<&str>) -> windows::core::Result<()> {
        let none = || windows::core::Error::from(windows::Win32::Foundation::E_INVALIDARG);
        let (args, field) = match (text, &self.acts.reply) {
            (Some(_), Some((f, a))) => (a.as_str(), Some(f)),
            (Some(_), None) => return Err(none()),
            (None, _) if self.acts.open.is_empty() => return Err(none()),
            (None, _) => (self.acts.open.as_str(), None),
        };
        unsafe {
            let to: INotificationActivationCallback = CoCreateInstance(&self.clsid, None, CLSCTX_LOCAL_SERVER)?;
            // Bấm vào thông báo thì ứng dụng được quyền hiện lên trước.
            if text.is_none() { let _ = AllowSetForegroundWindow(ASFW_ANY); }
            let (k, v) = (field.map(HSTRING::from).unwrap_or_default(), HSTRING::from(text.unwrap_or("")));
            let data = [NOTIFICATION_USER_INPUT_DATA { Key: PCWSTR(k.as_ptr()), Value: PCWSTR(v.as_ptr()) }];
            to.Activate(&HSTRING::from(&self.app), &HSTRING::from(args), if field.is_some() { &data } else { &[] })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(s: &str) -> Acts { let x = XmlDocument::new().unwrap(); x.LoadXml(&HSTRING::from(s)).unwrap(); acts(&x) }

    #[test]
    fn reply_box_is_found_in_the_notice() {
        let a = of("<toast launch='chat=1'><actions><input id='t' type='text'/><action content='Gửi' arguments='reply=1' hint-inputId='t' activationType='background'/><action content='Tắt' arguments='mute'/></actions></toast>");
        assert_eq!(a, Acts { open: "chat=1".into(), reply: Some(("t".into(), "reply=1".into())) });
        let one = of("<toast><actions><input id='t' type='text'/><action content='Gửi' arguments='r'/></actions></toast>");
        assert_eq!(one.reply, Some(("t".into(), "r".into())));
        // Không rõ nút nào là nút gửi thì không đoán.
        let two = of("<toast><actions><input id='t' type='text'/><action content='A' arguments='a'/><action content='B' arguments='b'/></actions></toast>");
        assert_eq!(two.reply, None);
        let snooze = of("<toast launch='x'><actions><input id='s' type='selection'/><action content='A' arguments='a' hint-inputId='s'/></actions></toast>");
        assert_eq!(snooze, Acts { open: "x".into(), reply: None });
        assert_eq!(of("<toast activationType='protocol' launch='https://a'/>"), Acts::default());
    }

    /// Tuỳ máy cài gì nên chỉ chạy khi được gọi tên.
    #[test]
    #[ignore]
    fn finds_apps_on_this_machine() {
        unsafe { let _ = CoInitializeEx(None, COINIT_MULTITHREADED); }
        let a = Acts { open: "x".into(), reply: None };
        for app in ["MSTeams_8wekyb3d8bbwe!MSTeams", "Chrome", "com.vng.zalo", "com.squirrel.Discord.Discord", "Cloudflare.CloudflareOne.WARP"] {
            println!("{app}: {:?}", way(app, a.clone()).map(|w| w.clsid));
        }
    }

    #[test]
    fn ids_are_checked() {
        assert_eq!(guid("{628ACE20-B77A-456F-A88D-547DB6CEEDD5}"), Some(GUID::from_u128(0x628ACE20_B77A_456F_A88D_547DB6CEEDD5)));
        for s in ["", "{}", "628ACE20B77A456FA88D547DB6CEEDD5", "éééééééééééééééééé"] { assert_eq!(guid(s), None, "{s}"); }
    }
}
