//! Danh sách mạng Wi-Fi quanh đây và việc nối mạng. Luồng này chỉ sống khi danh sách đang mở.
//!
//! Từ Windows 11 24H2, xem các mạng xung quanh cần quyền Vị trí, vì tên mạng cho biết máy ở đâu.
//! Mật khẩu người dùng gõ chỉ được đưa thẳng cho Windows, không ghi ra file hay nhật ký.
use crate::log;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant};
use windows::core::{GUID, HSTRING, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::NetworkManagement::WiFi::*;
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

/// Dò lại các mạng bao lâu một lần khi danh sách đang mở.
const SCAN: Duration = Duration::from_secs(12);
/// Quá lâu mà Windows không báo gì thì coi như không nối được.
const PATIENCE: Duration = Duration::from_secs(30);

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Lock {
    Open,
    /// Nối được chỉ với một mật khẩu.
    Password,
    /// Cần tài khoản hoặc kiểu bảo mật cũ: để Windows lo.
    Other,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Spot { pub name: String, pub bars: u8, pub lock: Lock, pub saved: bool, pub on: bool }

#[derive(Clone, PartialEq, Debug, Default)]
pub struct View {
    pub spots: Vec<Spot>,
    /// Chưa có kết quả lần đầu.
    pub looking: bool,
    /// Windows chưa cho xem các mạng xung quanh.
    pub denied: bool,
    pub joining: Option<String>,
    pub fault: Option<String>,
    /// Mạng đã lưu mà mật khẩu cũ không dùng được nữa.
    pub stuck: Option<String>,
}

enum Ask { Join(String, Option<String>), Leave, Event(u32, u32, String), Close }

pub struct Wifi { ask: Sender<Ask>, got: Receiver<View> }

impl Wifi {
    pub fn start(hwnd: HWND, msg: u32) -> Self {
        let ((ask, asked), (tell, got)) = (channel(), channel());
        let (h, own) = (hwnd.0 as isize, ask.clone());
        std::thread::spawn(move || {
            let send = |v: &View| { let ok = tell.send(v.clone()).is_ok(); unsafe { let _ = PostMessageW(Some(HWND(h as _)), msg, WPARAM(0), LPARAM(0)); } ok };
            // Kịch bản thử không được đụng tới mạng thật của máy.
            if std::env::var_os("DW_QUICK").is_some() { drop(own); pretend(asked, send) } else { work(own, asked, send) }
        });
        Self { ask, got }
    }
    /// `key` rỗng là dùng mật khẩu Windows đã lưu, hoặc mạng không khoá.
    pub fn join(&self, name: &str, key: Option<String>) { let _ = self.ask.send(Ask::Join(name.into(), key)); }
    pub fn leave(&self) { let _ = self.ask.send(Ask::Leave); }
    pub fn next(&self) -> Option<View> { self.got.try_iter().last() }
}

impl Drop for Wifi {
    fn drop(&mut self) { let _ = self.ask.send(Ask::Close); }
}

fn wide(s: &[u16]) -> String { String::from_utf16_lossy(s.split(|c| *c == 0).next().unwrap_or(&[])) }

fn lock(secured: bool, auth: DOT11_AUTH_ALGORITHM) -> Lock {
    match auth {
        DOT11_AUTH_ALGO_80211_OPEN if !secured => Lock::Open,
        DOT11_AUTH_ALGO_OWE => Lock::Open,
        DOT11_AUTH_ALGO_WPA_PSK | DOT11_AUTH_ALGO_RSNA_PSK | DOT11_AUTH_ALGO_WPA3_SAE => Lock::Password,
        _ => Lock::Other,
    }
}

/// Một mạng như Windows trả về, kèm những gì cần để nối.
#[derive(Clone)]
struct Found { spot: Spot, ssid: Vec<u8>, profile: String, auth: DOT11_AUTH_ALGORITHM, cipher: DOT11_CIPHER_ALGORITHM, quality: u32 }

/// Gộp các mục cùng tên, mạng đang nối đứng đầu, rồi tới mạng mạnh nhất.
fn tidy(all: Vec<Found>) -> Vec<Found> {
    let mut out: Vec<Found> = Vec::new();
    for f in all {
        if f.spot.name.trim().is_empty() { continue; }
        match out.iter_mut().find(|o| o.ssid == f.ssid) {
            Some(o) => {
                let (on, quality, bars) = (o.spot.on || f.spot.on, o.quality.max(f.quality), o.spot.bars.max(f.spot.bars));
                if o.profile.is_empty() && !f.profile.is_empty() { *o = f; }
                (o.spot.on, o.quality, o.spot.bars) = (on, quality, bars);
            }
            None => out.push(f),
        }
    }
    out.sort_by_key(|f| (!f.spot.on, std::cmp::Reverse(f.quality)));
    out
}

struct Radio { h: HANDLE, id: GUID, ear: *mut Sender<Ask> }

impl Drop for Radio {
    fn drop(&mut self) {
        unsafe {
            // Đóng xong thì Windows bảo đảm không gọi lại nữa.
            WlanRegisterNotification(self.h, WLAN_NOTIFICATION_SOURCE_NONE, true, None, None, None, None);
            WlanCloseHandle(self.h, None);
            drop(Box::from_raw(self.ear));
        }
    }
}

unsafe extern "system" fn heard(d: *mut L2_NOTIFICATION_DATA, ctx: *mut core::ffi::c_void) {
    if d.is_null() || ctx.is_null() || (*d).NotificationSource != WLAN_NOTIFICATION_SOURCE_ACM { return; }
    let (d, tell) = (&*d, &*(ctx as *const Sender<Ask>));
    let about = [wlan_notification_acm_connection_complete, wlan_notification_acm_connection_attempt_fail, wlan_notification_acm_disconnected].iter().any(|c| c.0 as u32 == d.NotificationCode);
    let (mut why, mut name) = (0, String::new());
    if about && !d.pData.is_null() && d.dwDataSize as usize >= size_of::<WLAN_CONNECTION_NOTIFICATION_DATA>() {
        let c = &*(d.pData as *const WLAN_CONNECTION_NOTIFICATION_DATA);
        (why, name) = (c.wlanReasonCode, wide(&c.strProfileName));
    }
    let _ = tell.send(Ask::Event(d.NotificationCode, why, name));
}

impl Radio {
    fn open(tell: Sender<Ask>) -> std::result::Result<Self, u32> {
        unsafe {
            let (mut v, mut h) = (0, HANDLE::default());
            let r = WlanOpenHandle(2, None, &mut v, &mut h);
            if r != 0 { return Err(r); }
            let mut s = Self { h, id: GUID::zeroed(), ear: Box::into_raw(Box::new(tell)) };
            let mut list = std::ptr::null_mut();
            let r = WlanEnumInterfaces(h, None, &mut list);
            if r != 0 { return Err(r); }
            let n = (*list).dwNumberOfItems;
            if n > 0 { s.id = (*list).InterfaceInfo[0].InterfaceGuid; }
            WlanFreeMemory(list.cast());
            if n == 0 { return Err(ERROR_NOT_FOUND.0); }
            WlanRegisterNotification(h, WLAN_NOTIFICATION_SOURCE_ACM, true, Some(heard), Some(s.ear.cast()), None, None);
            Ok(s)
        }
    }

    fn list(&self) -> std::result::Result<Vec<Found>, u32> {
        unsafe {
            let mut list = std::ptr::null_mut();
            let r = WlanGetAvailableNetworkList(self.h, &self.id, 0, None, &mut list);
            if r != 0 { return Err(r); }
            let all = std::slice::from_raw_parts((&raw const (*list).Network).cast::<WLAN_AVAILABLE_NETWORK>(), (*list).dwNumberOfItems as usize);
            let out = all.iter().filter(|n| n.dot11BssType == dot11_BSS_type_infrastructure).map(|n| {
                let ssid = n.dot11Ssid.ucSSID[..n.dot11Ssid.uSSIDLength.min(32) as usize].to_vec();
                let q = n.wlanSignalQuality;
                Found {
                    spot: Spot {
                        name: String::from_utf8_lossy(&ssid).into_owned(), bars: match q { 0..=25 => 1, 26..=50 => 2, 51..=75 => 3, _ => 4 },
                        lock: lock(n.bSecurityEnabled.as_bool(), n.dot11DefaultAuthAlgorithm),
                        saved: n.dwFlags & WLAN_AVAILABLE_NETWORK_HAS_PROFILE != 0, on: n.dwFlags & WLAN_AVAILABLE_NETWORK_CONNECTED != 0,
                    },
                    ssid, profile: wide(&n.strProfileName), auth: n.dot11DefaultAuthAlgorithm, cipher: n.dot11DefaultCipherAlgorithm, quality: q,
                }
            }).collect();
            WlanFreeMemory(list.cast());
            Ok(tidy(out))
        }
    }

    fn scan(&self) { unsafe { WlanScan(self.h, &self.id, None, None, None); } }

    fn connect(&self, profile: &str) -> u32 {
        let p = HSTRING::from(profile);
        let c = WLAN_CONNECTION_PARAMETERS { wlanConnectionMode: wlan_connection_mode_profile, strProfile: PCWSTR(p.as_ptr()), dot11BssType: dot11_BSS_type_infrastructure, ..Default::default() };
        unsafe { WlanConnect(self.h, &self.id, &c, None) }
    }
}

/// Hồ sơ mạng mới theo đúng dạng Windows đọc.
fn profile(name: &str, ssid: &[u8], auth: DOT11_AUTH_ALGORITHM, cipher: DOT11_CIPHER_ALGORITHM, key: Option<&str>) -> String {
    let esc = |s: &str| s.chars().filter(|c| !c.is_control()).map(|c| match c { '&' => "&amp;".into(), '<' => "&lt;".into(), '>' => "&gt;".into(), '"' => "&quot;".into(), '\'' => "&apos;".into(), c => c.to_string() }).collect::<String>();
    let kind = match auth { DOT11_AUTH_ALGO_WPA_PSK => "WPAPSK", DOT11_AUTH_ALGO_RSNA_PSK => "WPA2PSK", DOT11_AUTH_ALGO_WPA3_SAE => "WPA3SAE", DOT11_AUTH_ALGO_OWE => "OWE", _ => "open" };
    let code = if kind == "open" { "none" } else if cipher == DOT11_CIPHER_ALGO_TKIP { "TKIP" } else { "AES" };
    let hex: String = ssid.iter().map(|b| format!("{b:02X}")).collect();
    let key = key.map_or(String::new(), |k| format!("<sharedKey><keyType>passPhrase</keyType><protected>false</protected><keyMaterial>{}</keyMaterial></sharedKey>", esc(k)));
    format!("<?xml version=\"1.0\"?><WLANProfile xmlns=\"http://www.microsoft.com/networking/WLAN/profile/v1\"><name>{0}</name><SSIDConfig><SSID><hex>{hex}</hex><name>{0}</name></SSID></SSIDConfig>\
        <connectionType>ESS</connectionType><connectionMode>auto</connectionMode><MSM><security><authEncryption><authentication>{kind}</authentication><encryption>{code}</encryption><useOneX>false</useOneX></authEncryption>{key}</security></MSM></WLANProfile>", esc(name))
}

/// Mật khẩu có hợp lệ không, để báo ngay thay vì chờ Windows thử.
pub fn good_key(k: &str) -> bool { (8..=63).contains(&k.len()) || k.len() == 64 && k.bytes().all(|b| b.is_ascii_hexdigit()) }

struct Join { name: String, profile: String, fresh: bool, since: Instant }

fn work(own: Sender<Ask>, asked: Receiver<Ask>, send: impl Fn(&View) -> bool) {
    let mut v = View { looking: true, ..Default::default() };
    let radio = match Radio::open(own) {
        Ok(r) => r,
        Err(e) => {
            log::line(&format!("Không hỏi được Wi-Fi: mã {e}"));
            (v.looking, v.fault) = (false, Some(tr!("Máy này không có Wi-Fi, hoặc Windows chưa bật dịch vụ Wi-Fi", "This PC has no Wi-Fi, or the Windows Wi-Fi service is off").into()));
            send(&v);
            return;
        }
    };
    let mut found: Vec<Found> = Vec::new();
    let mut join: Option<Join> = None;
    let mut scan = Instant::now();
    let mut logged = false;
    loop {
        if Instant::now() >= scan { radio.scan(); scan = Instant::now() + SCAN; }
        match radio.list() {
            Ok(l) => { v.denied = false; v.looking &= l.is_empty(); found = l; }
            Err(e) => {
                v.denied = e == ERROR_ACCESS_DENIED.0;
                v.looking = false;
                if !std::mem::replace(&mut logged, true) { log::line(&format!("Không xem được các mạng xung quanh: mã {e}")); }
                found.clear();
            }
        }
        v.spots = found.iter().map(|f| f.spot.clone()).collect();
        v.joining = join.as_ref().map(|j| j.name.clone());
        if !send(&v) { return; }
        // Chờ lệnh, tin của Windows, hoặc tới hạn dò lại.
        loop {
            let ask = asked.recv_timeout(scan.saturating_duration_since(Instant::now())).ok();
            let mut change = Instant::now() >= scan;
            match ask {
                Some(Ask::Close) => return,
                Some(Ask::Leave) => { v.fault = None; let r = unsafe { WlanDisconnect(radio.h, &radio.id, None) }; if r != 0 { v.fault = Some(tr!("Windows chưa ngắt được mạng này", "Windows couldn't disconnect this network").into()); change = true; } }
                Some(Ask::Join(name, key)) => {
                    v.fault = None;
                    change = true;
                    let Some(f) = found.iter().find(|f| f.spot.name == name) else { continue };
                    let fresh = f.profile.is_empty();
                    let to = if fresh { name.clone() } else { f.profile.clone() };
                    let mut r = 0;
                    if fresh || key.is_some() {
                        let xml = HSTRING::from(profile(&to, &f.ssid, f.auth, f.cipher, key.as_deref()));
                        let mut why = 0;
                        r = unsafe { WlanSetProfile(radio.h, &radio.id, 0, &xml, PCWSTR::null(), true, None, &mut why) };
                        if r != 0 { log::line(&format!("Windows không nhận hồ sơ mạng: mã {r}, lý do {why}")); }
                    }
                    if r == 0 { r = radio.connect(&to); }
                    if r == 0 { join = Some(Join { name, profile: to, fresh, since: Instant::now() }); }
                    else {
                        if fresh { unsafe { WlanDeleteProfile(radio.h, &radio.id, &HSTRING::from(&to), None); } }
                        v.fault = Some(tr!("Windows không nối được mạng này", "Windows couldn't join this network").into());
                    }
                }
                Some(Ask::Event(code, why, name)) => {
                    let is = |c: WLAN_NOTIFICATION_ACM| c.0 as u32 == code;
                    change |= is(wlan_notification_acm_scan_complete) || is(wlan_notification_acm_disconnected);
                    let (done, fail) = (is(wlan_notification_acm_connection_complete), is(wlan_notification_acm_connection_attempt_fail));
                    if (done || fail) && join.as_ref().is_some_and(|j| j.profile == name) {
                        change = true;
                        let j = join.take().unwrap();
                        // Mạng vừa thêm mà không nối được thì bỏ, để lần sau được hỏi lại mật khẩu.
                        if fail || why != 0 {
                            log::line(&format!("Chưa nối được Wi-Fi: lý do {why}"));
                            if j.fresh { unsafe { WlanDeleteProfile(radio.h, &radio.id, &HSTRING::from(&j.profile), None); } }
                            v.stuck = Some(j.name.clone()).filter(|_| !j.fresh);
                            v.fault = Some(if j.fresh { tr!("Không nối được. Hãy xem lại mật khẩu", "Couldn't connect. Check the password").into() } else { trf!("Không nối được “{}”", "Couldn't connect to “{}”", j.name) });
                        }
                    } else { change |= done; }
                }
                None => if join.as_ref().is_some_and(|j| j.since.elapsed() > PATIENCE) {
                    let j = join.take().unwrap();
                    v.fault = Some(trf!("“{}” không trả lời", "“{}” isn't responding", j.name));
                },
            }
            if change { break; }
        }
    }
}

fn pretend(asked: Receiver<Ask>, send: impl Fn(&View) -> bool) {
    let spot = |name: &str, bars, lock, saved, on| Spot { name: name.into(), bars, lock, saved, on };
    let mut v = View { looking: true, ..Default::default() };
    if !send(&v) { return; }
    std::thread::sleep(Duration::from_millis(250));
    v.looking = false;
    v.denied = std::env::var("DW_QUICK").is_ok_and(|q| q == "denied");
    if !v.denied {
        v.spots = vec![spot("Nhà Mình 5G", 3, Lock::Password, true, true), spot("Quán Cà Phê Góc Phố", 4, Lock::Open, false, false), spot("Văn phòng tầng 3", 3, Lock::Password, true, false),
            spot("Hàng Xóm", 2, Lock::Password, false, false), spot("CongTy-NoiBo", 2, Lock::Other, false, false), spot("TP-LINK_2.4G", 1, Lock::Password, false, false), spot("Mạng có tên rất dài để xem có bị tràn ra ngoài không", 1, Lock::Password, false, false)];
    }
    if !send(&v) { return; }
    while let Ok(a) = asked.recv() {
        v.fault = None;
        match a {
            Ask::Leave => for s in &mut v.spots { s.on = false; },
            Ask::Join(name, key) => {
                v.joining = Some(name.clone());
                if !send(&v) { return; }
                std::thread::sleep(Duration::from_millis(900));
                v.joining = None;
                if key.as_deref() == Some("sai-mat-khau") { v.fault = Some(tr!("Không nối được. Hãy xem lại mật khẩu", "Couldn't connect. Check the password").into()); }
                else { for s in &mut v.spots { s.on = s.name == name; s.saved |= s.on; } v.spots.sort_by_key(|s| !s.on); }
            }
            Ask::Event(..) => {}
            Ask::Close => return,
        }
        if !send(&v) { return; }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(name: &str, q: u32, on: bool, profile: &str) -> Found {
        Found { spot: Spot { name: name.into(), bars: 1, lock: Lock::Password, saved: !profile.is_empty(), on }, ssid: name.as_bytes().to_vec(), profile: profile.into(), auth: DOT11_AUTH_ALGO_RSNA_PSK, cipher: DOT11_CIPHER_ALGO_CCMP, quality: q }
    }

    #[test]
    fn one_row_for_each_network() {
        let l = tidy(vec![found("A", 90, false, ""), found("B", 40, false, ""), found("B", 30, true, "B"), found("", 99, false, "")]);
        assert_eq!(l.iter().map(|f| (f.spot.name.as_str(), f.spot.on, f.spot.saved, f.quality)).collect::<Vec<_>>(), [("B", true, true, 40), ("A", false, false, 90)]);
    }

    #[test]
    fn passwords_cannot_break_the_profile() {
        let p = profile("A&B", b"A&B", DOT11_AUTH_ALGO_WPA3_SAE, DOT11_CIPHER_ALGO_CCMP, Some("a<b>&\"c'"));
        assert!(p.contains("<name>A&amp;B</name>") && p.contains("<hex>412642</hex>") && p.contains("a&lt;b&gt;&amp;&quot;c&apos;") && p.contains("WPA3SAE") && p.contains("<encryption>AES<"));
        let x = windows::Data::Xml::Dom::XmlDocument::new().unwrap();
        x.LoadXml(&HSTRING::from(p)).unwrap();
        assert!(!profile("A", b"A", DOT11_AUTH_ALGO_80211_OPEN, DOT11_CIPHER_ALGO_NONE, None).contains("sharedKey"));
        assert!(good_key("12345678") && !good_key("1234567") && !good_key(&"x".repeat(64)) && good_key(&"a".repeat(64)));
    }

    #[test]
    fn old_and_company_networks_are_left_to_windows() {
        assert_eq!((lock(false, DOT11_AUTH_ALGO_80211_OPEN), lock(true, DOT11_AUTH_ALGO_80211_OPEN), lock(true, DOT11_AUTH_ALGO_RSNA), lock(true, DOT11_AUTH_ALGO_WPA3_SAE)), (Lock::Open, Lock::Other, Lock::Other, Lock::Password));
    }

    /// Xem các mạng thật quanh máy, không nối gì. Chỉ chạy khi được gọi tên.
    #[test]
    #[ignore]
    fn sees_networks_here() {
        let w = Wifi::start(HWND::default(), 0);
        let end = Instant::now() + Duration::from_secs(6);
        let mut last = View::default();
        while let Ok(v) = w.got.recv_timeout(end.saturating_duration_since(Instant::now())) { last = v; }
        println!("{} mạng, đang nối {}, đã lưu {}, bị chặn {}, lỗi {:?}", last.spots.len(), last.spots.iter().filter(|s| s.on).count(), last.spots.iter().filter(|s| s.saved).count(), last.denied, last.fault);
        for s in &last.spots { println!("  {} chữ, {} vạch, {:?}", s.name.chars().count(), s.bars, s.lock); }
    }
}
