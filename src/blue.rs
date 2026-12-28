//! Danh sách thiết bị Bluetooth: xem, nối, ngắt và ghép thiết bị mới. Luồng này chỉ sống khi danh
//! sách đang mở.
//!
//! Windows không có lệnh chung để nối một thiết bị đã ghép; chỉ loa và tai nghe nhận lệnh, qua
//! trình điều khiển âm thanh. Chuột, bàn phím... tự nối khi được bật lên.
use crate::log;
use std::collections::HashMap;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use windows::core::{Interface, GUID, HSTRING, PWSTR};
use windows::Devices::Enumeration::*;
use windows::Foundation::{IReference, TypedEventHandler};
use windows::Win32::Foundation::*;
use windows::Win32::Media::Audio::*;
use windows::Win32::Media::KernelStreaming::*;
use windows::Win32::System::Com::*;
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
use windows_collections::IIterable;

/// Mã của thiết bị vật lý mà một loa thuộc về.
const CONTAINER: PROPERTYKEY = PROPERTYKEY { fmtid: GUID::from_u128(0x8c7ed206_3f8a_4827_b3ab_ae9e1faefc6c), pid: 2 };
const PROTOCOLS: &str = "(System.Devices.Aep.ProtocolId:=\"{e0cbf06c-cd8b-4647-bb8a-263b43f0f974}\" OR System.Devices.Aep.ProtocolId:=\"{bb7bb05e-5972-42b5-94fc-76eaa7084d49}\")";
const LINKED: &str = "System.Devices.Aep.IsConnected";
const BOX: &str = "System.Devices.Aep.ContainerId";
const MAJOR: &str = "System.Devices.Aep.Bluetooth.Cod.Major";
const MINOR: &str = "System.Devices.Aep.Bluetooth.Cod.Minor";
const LOOKS: &str = "System.Devices.Aep.Bluetooth.Le.Appearance.Category";
const DETAIL: &str = "System.Devices.Aep.Bluetooth.Le.Appearance.Subcategory";

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Sort { Audio, Phone, Computer, Keys, Mouse, Other }

impl Sort {
    pub fn icon(self) -> &'static str { match self { Self::Audio => "\u{E7F6}", Self::Phone => "\u{E8EA}", Self::Computer => "\u{E7F8}", Self::Keys => "\u{E765}", Self::Mouse => "\u{E962}", Self::Other => "\u{E702}" } }
}

#[derive(Clone, PartialEq, Debug)]
pub struct Gear { pub id: String, pub name: String, pub sort: Sort, pub on: bool }

#[derive(Clone, PartialEq, Debug, Default)]
pub struct View {
    pub mine: Vec<Gear>,
    /// Thiết bị lạ đang ở gần, chỉ có khi đang tìm.
    pub near: Vec<Gear>,
    pub looking: bool,
    pub seeking: bool,
    /// Đang nối, ngắt hoặc ghép thiết bị này.
    pub busy: Option<String>,
    /// Hai bên phải thấy cùng một mã.
    pub pin: Option<String>,
    pub fault: Option<String>,
}

enum Ask { Read, Link(String, bool), Seek(bool), Near(DeviceInformation), Gone(String), Pair(String), Pin(String), Agree(bool), Paired(Result<(), String>), Linked(Result<(), String>), Close }

pub struct Blue { ask: Sender<Ask>, got: Receiver<View> }

impl Blue {
    pub fn start(hwnd: HWND, msg: u32) -> Self {
        let ((ask, asked), (tell, got)) = (channel(), channel());
        let (h, own) = (hwnd.0 as isize, ask.clone());
        std::thread::spawn(move || {
            unsafe { let _ = CoInitializeEx(None, COINIT_MULTITHREADED); }
            let send = |v: &View| { let ok = tell.send(v.clone()).is_ok(); unsafe { let _ = PostMessageW(Some(HWND(h as _)), msg, WPARAM(0), LPARAM(0)); } ok };
            // Kịch bản thử không được đụng tới thiết bị thật.
            if std::env::var_os("DW_QUICK").is_some() { drop(own); pretend(asked, send) } else { work(own, asked, send) }
        });
        Self { ask, got }
    }
    pub fn read(&self) { let _ = self.ask.send(Ask::Read); }
    pub fn link(&self, id: &str, on: bool) { let _ = self.ask.send(Ask::Link(id.into(), on)); }
    pub fn seek(&self, on: bool) { let _ = self.ask.send(Ask::Seek(on)); }
    pub fn pair(&self, id: &str) { let _ = self.ask.send(Ask::Pair(id.into())); }
    /// Trả lời câu hỏi hai mã có giống nhau không.
    pub fn agree(&self, yes: bool) { let _ = self.ask.send(Ask::Agree(yes)); }
    pub fn next(&self) -> Option<View> { self.got.try_iter().last() }
}

impl Drop for Blue {
    fn drop(&mut self) { let _ = self.ask.send(Ask::Close); }
}

fn wanted() -> IIterable<HSTRING> { [LINKED, BOX, MAJOR, MINOR, LOOKS, DETAIL].map(HSTRING::from).to_vec().into() }

fn get<T: windows::core::RuntimeType + 'static>(d: &DeviceInformation, key: &str) -> Option<T> {
    d.Properties().ok()?.Lookup(&HSTRING::from(key)).ok()?.cast::<IReference<T>>().ok()?.Value().ok()
}

/// Loại thiết bị theo mã của Bluetooth thường, hoặc của Bluetooth tiết kiệm điện.
/// Mã phụ cho biết bàn phím hay chuột.
fn sort((major, minor): (Option<u16>, Option<u16>), (looks, detail): (Option<u16>, Option<u16>)) -> Sort {
    match (major, looks) {
        (Some(4), _) | (_, Some(37 | 38 | 41 | 42)) => Sort::Audio,
        (Some(2), _) | (_, Some(1)) => Sort::Phone,
        (Some(1), _) | (_, Some(2)) => Sort::Computer,
        (Some(5), _) if minor.is_some_and(|m| m & 0x10 != 0) => Sort::Keys,
        (Some(5), _) if minor.is_some_and(|m| m & 0x20 != 0) => Sort::Mouse,
        (_, Some(15)) => match detail { Some(1) => Sort::Keys, Some(2) => Sort::Mouse, _ => Sort::Other },
        _ => Sort::Other,
    }
}

fn gear(d: &DeviceInformation) -> Option<Gear> {
    let name = d.Name().ok()?.to_string();
    if name.trim().is_empty() { return None; }
    Some(Gear { id: d.Id().ok()?.to_string(), name, sort: sort((get(d, MAJOR), get(d, MINOR)), (get(d, LOOKS), get(d, DETAIL))), on: get(d, LINKED).unwrap_or(false) })
}

/// Thiết bị dùng cả hai kiểu Bluetooth thì hiện hai lần cùng tên: gộp lại.
fn tidy(all: Vec<Gear>) -> Vec<Gear> {
    let mut out: Vec<Gear> = Vec::new();
    for g in all {
        match out.iter_mut().find(|o| o.name == g.name) {
            Some(o) => {
                let on = o.on || g.on;
                if o.sort == Sort::Other || g.sort == Sort::Audio { *o = g; }
                o.on = on;
            }
            None => out.push(g),
        }
    }
    out.sort_by_key(|g| !g.on);
    out
}

fn paired() -> windows::core::Result<Vec<DeviceInformation>> {
    let q = HSTRING::from(format!("{PROTOCOLS} AND System.Devices.Aep.IsPaired:=System.StructuredQueryType.Boolean#True"));
    Ok(DeviceInformation::FindAllAsyncWithKindAqsFilterAndAdditionalProperties(&q, &wanted(), DeviceInformationKind::AssociationEndpoint)?.join()?.into_iter().collect())
}

unsafe fn text(p: PWSTR) -> String { let s = p.to_string().unwrap_or_default(); CoTaskMemFree(Some(p.0.cast())); s }

/// Bảo trình điều khiển âm thanh nối hoặc ngắt loa, tai nghe thuộc cùng thiết bị vật lý.
fn link(container: GUID, on: bool) -> windows::core::Result<()> {
    unsafe {
        let list: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let all = list.EnumAudioEndpoints(eAll, DEVICE_STATE(DEVICE_STATEMASK_ALL))?;
        let mut out = Err(ERROR_NOT_FOUND.into());
        for i in 0..all.GetCount()? {
            let one = |d: IMMDevice| -> windows::core::Result<()> {
                let v = d.OpenPropertyStore(STGM_READ)?.GetValue(&CONTAINER)?;
                // VT_CLSID: con trỏ tới GUID.
                let raw = &*(&raw const v).cast::<(u16, [u16; 3], *const GUID)>();
                if raw.0 != 72 || raw.2.is_null() || *raw.2 != container { return Err(ERROR_NOT_FOUND.into()); }
                let filter = list.GetDevice(&HSTRING::from(text(d.Activate::<IDeviceTopology>(CLSCTX_ALL, None)?.GetConnector(0)?.GetDeviceIdConnectedTo()?)))?;
                let ks: IKsControl = filter.Activate(CLSCTX_ALL, None)?;
                let ask = KSIDENTIFIER { Anonymous: KSIDENTIFIER_0 { Anonymous: KSIDENTIFIER_0_0 {
                    Set: KSPROPSETID_BtAudio, Id: if on { KSPROPERTY_ONESHOT_RECONNECT } else { KSPROPERTY_ONESHOT_DISCONNECT }.0 as u32, Flags: KSPROPERTY_TYPE_GET,
                } } };
                let mut n = 0;
                ks.KsProperty(&ask, size_of::<KSIDENTIFIER>() as u32, std::ptr::null_mut(), 0, &mut n)
            };
            let r = all.Item(i).and_then(one);
            if r.is_ok() || out.is_err() && r.as_ref().is_err_and(|e| e.code() != ERROR_NOT_FOUND.to_hresult()) { out = r; }
        }
        out
    }
}

struct Seek { w: DeviceWatcher, tokens: (i64, i64) }

impl Seek {
    fn start(tell: Sender<Ask>) -> windows::core::Result<Self> {
        let q = HSTRING::from(format!("{PROTOCOLS} AND System.Devices.Aep.CanPair:=System.StructuredQueryType.Boolean#True AND System.Devices.Aep.IsPaired:=System.StructuredQueryType.Boolean#False"));
        let w = DeviceInformation::CreateWatcherWithKindAqsFilterAndAdditionalProperties(&q, &wanted(), DeviceInformationKind::AssociationEndpoint)?;
        let gone = tell.clone();
        let a = w.Added(&TypedEventHandler::new(move |_, d: windows::core::Ref<DeviceInformation>| { if let Some(d) = d.as_ref() { let _ = tell.send(Ask::Near(d.clone())); } Ok(()) }))?;
        let r = w.Removed(&TypedEventHandler::new(move |_, d: windows::core::Ref<DeviceInformationUpdate>| { if let Some(d) = d.as_ref() { let _ = gone.send(Ask::Gone(d.Id()?.to_string())); } Ok(()) }))?;
        w.Start()?;
        Ok(Self { w, tokens: (a, r) })
    }
}

impl Drop for Seek {
    fn drop(&mut self) { let _ = (self.w.Stop(), self.w.RemoveAdded(self.tokens.0), self.w.RemoveRemoved(self.tokens.1)); }
}

/// Ghép thiết bị. Mã xác nhận được đưa ra bảng, và chờ người dùng trả lời.
fn pair(d: &DeviceInformation, tell: &Sender<Ask>, answer: Arc<Mutex<Option<Sender<bool>>>>) -> Result<(), String> {
    let run = || -> windows::core::Result<DevicePairingResultStatus> {
        let c = d.Pairing()?.Custom()?;
        let ask = tell.clone();
        let t = c.PairingRequested(&TypedEventHandler::new(move |_, e: windows::core::Ref<DevicePairingRequestedEventArgs>| {
            let Some(e) = e.as_ref() else { return Ok(()) };
            match e.PairingKind()? {
                DevicePairingKinds::ConfirmOnly => e.Accept(),
                DevicePairingKinds::DisplayPin => { let _ = ask.send(Ask::Pin(e.Pin()?.to_string())); e.Accept() }
                DevicePairingKinds::ConfirmPinMatch => {
                    let (yes, said) = channel();
                    *answer.lock().unwrap() = Some(yes);
                    let _ = ask.send(Ask::Pin(e.Pin()?.to_string()));
                    // Không trả lời nghĩa là không đồng ý.
                    if said.recv_timeout(Duration::from_secs(40)).unwrap_or(false) { e.Accept() } else { Ok(()) }
                }
                _ => Ok(()),
            }
        }))?;
        let r = c.PairAsync(DevicePairingKinds::ConfirmOnly | DevicePairingKinds::DisplayPin | DevicePairingKinds::ConfirmPinMatch).and_then(|o| o.join()).and_then(|r| r.Status());
        let _ = c.RemovePairingRequested(t);
        r
    };
    match run() {
        Ok(DevicePairingResultStatus::Paired | DevicePairingResultStatus::AlreadyPaired) => Ok(()),
        Ok(s) => { log::line(&format!("Không ghép được thiết bị Bluetooth: {}", s.0)); Err(tr!("Chưa ghép được. Hãy để thiết bị ở chế độ ghép đôi rồi thử lại", "Couldn't pair. Put the device in pairing mode and try again").into()) }
        Err(e) => { log::line(&format!("Không ghép được thiết bị Bluetooth: {e}")); Err(tr!("Windows không cho ghép thiết bị này", "Windows won't let this device pair").into()) }
    }
}

fn work(own: Sender<Ask>, asked: Receiver<Ask>, send: impl Fn(&View) -> bool) {
    let mut v = View { looking: true, ..Default::default() };
    let mut mine: Vec<DeviceInformation> = Vec::new();
    let mut near: HashMap<String, DeviceInformation> = HashMap::new();
    let mut seek: Option<Seek> = None;
    let answer: Arc<Mutex<Option<Sender<bool>>>> = Arc::default();
    let mut read = true;
    loop {
        if std::mem::take(&mut read) {
            match paired() {
                Ok(l) => { v.mine = tidy(l.iter().filter_map(gear).collect()); mine = l; }
                Err(e) => { log::line(&format!("Không đọc được thiết bị Bluetooth: {e}")); v.fault = Some(tr!("Windows không cho đọc danh sách thiết bị", "Windows won't share the device list").into()); }
            }
            v.looking = false;
        }
        v.near = tidy(near.values().filter_map(gear).filter(|g| !v.mine.iter().any(|m| m.name == g.name)).collect());
        v.near.sort_by(|a, b| a.name.cmp(&b.name));
        v.seeking = seek.is_some();
        if !send(&v) { return; }
        let Ok(a) = asked.recv() else { return };
        match a {
            Ask::Close => return,
            Ask::Read => read = true,
            Ask::Seek(on) => {
                near.clear();
                seek = if on { Seek::start(own.clone()).map_err(|e| log::line(&format!("Không tìm được thiết bị Bluetooth: {e}"))).ok() } else { None };
                v.fault = (on && seek.is_none()).then(|| tr!("Windows không cho tìm thiết bị mới", "Windows won't search for new devices").into());
            }
            Ask::Near(d) => if let Ok(id) = d.Id() { near.insert(id.to_string(), d); },
            Ask::Gone(id) => { near.remove(&id); }
            Ask::Link(id, on) => {
                v.fault = None;
                let Some(c) = mine.iter().find(|d| d.Id().is_ok_and(|i| i == id.as_str())).and_then(|d| get::<GUID>(d, BOX)) else { continue };
                v.busy = Some(id);
                let own = own.clone();
                std::thread::spawn(move || {
                    unsafe { let _ = CoInitializeEx(None, COINIT_MULTITHREADED); }
                    let r = link(c, on).map_err(|e| { log::line(&format!("Không {} được thiết bị Bluetooth: {e}", if on { "nối" } else { "ngắt" })); tr!("Thiết bị này tự nối khi bạn bật nó lên", "This device connects by itself when you turn it on").to_string() });
                    // Lệnh trả lời ngay, còn sóng thì cần thêm thời gian.
                    if r.is_ok() {
                        for _ in 0..10 {
                            std::thread::sleep(Duration::from_millis(700));
                            if paired().is_ok_and(|l| l.iter().any(|d| get::<GUID>(d, BOX) == Some(c) && get(d, LINKED) == Some(on))) { break; }
                        }
                    }
                    let _ = own.send(Ask::Linked(r));
                });
            }
            Ask::Linked(r) => { (v.busy, v.fault, read) = (None, r.err(), true); }
            Ask::Pair(id) => {
                let Some(d) = near.get(&id).cloned() else { continue };
                (v.busy, v.fault) = (Some(id), None);
                let (own, answer) = (own.clone(), answer.clone());
                std::thread::spawn(move || {
                    unsafe { let _ = CoInitializeEx(None, COINIT_MULTITHREADED); }
                    let r = pair(&d, &own, answer);
                    let _ = own.send(Ask::Paired(r));
                });
            }
            Ask::Pin(p) => v.pin = Some(p),
            Ask::Agree(yes) => { v.pin = None; if let Some(t) = answer.lock().unwrap().take() { let _ = t.send(yes); } }
            Ask::Paired(r) => {
                if let (true, Some(id)) = (r.is_ok(), &v.busy) { near.remove(id); }
                (v.busy, v.pin, v.fault, read) = (None, None, r.err(), true);
            }
        }
    }
}

fn pretend(asked: Receiver<Ask>, send: impl Fn(&View) -> bool) {
    let gear = |id: &str, name: &str, sort, on| Gear { id: id.into(), name: name.into(), sort, on };
    let mut v = View { looking: true, ..Default::default() };
    if !send(&v) { return; }
    std::thread::sleep(Duration::from_millis(200));
    v.looking = false;
    v.mine = vec![gear("1", "Tai nghe Lê", Sort::Audio, true), gear("2", "Chuột không dây", Sort::Mouse, true), gear("3", "Loa phòng khách", Sort::Audio, false), gear("4", "Điện thoại của Mai", Sort::Phone, false)];
    if !send(&v) { return; }
    while let Ok(a) = asked.recv() {
        v.fault = None;
        match a {
            Ask::Close => return,
            Ask::Seek(on) => { v.seeking = on; v.near = if on { vec![gear("9", "Bàn phím K380", Sort::Keys, false), gear("8", "Đồng hồ", Sort::Other, false)] } else { Vec::new() }; }
            Ask::Link(id, on) => {
                v.busy = Some(id.clone());
                if !send(&v) { return; }
                std::thread::sleep(Duration::from_millis(700));
                v.busy = None;
                for g in &mut v.mine { if g.id == id { g.on = on; } }
            }
            Ask::Pair(id) => { v.busy = Some(id); v.pin = Some("482 913".into()); }
            Ask::Agree(yes) => {
                v.pin = None;
                let id = v.busy.take();
                if let Some(i) = v.near.iter().position(|g| yes && Some(&g.id) == id.as_ref()) { let g = v.near.remove(i); v.mine.insert(0, Gear { on: true, ..g }); }
            }
            _ => {}
        }
        if !send(&v) { return; }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_row_for_each_device() {
        let g = |name: &str, sort, on| Gear { id: name.into(), name: name.into(), sort, on };
        let l = tidy(vec![g("Loa", Sort::Audio, false), g("Tai nghe", Sort::Other, true), g("Tai nghe", Sort::Audio, false)]);
        assert_eq!(l, [g("Tai nghe", Sort::Audio, true), g("Loa", Sort::Audio, false)]);
        let (no, s) = ((None, None), Some);
        assert_eq!([sort((s(4), s(1)), no), sort((s(5), s(16)), no), sort(no, (s(15), s(2))), sort(no, no)], [Sort::Audio, Sort::Keys, Sort::Mouse, Sort::Other]);
    }

    /// Đọc thiết bị thật, không nối hay ngắt gì. Chỉ chạy khi được gọi tên.
    #[test]
    #[ignore]
    fn sees_devices_here() {
        let all = paired().unwrap();
        println!("{} mục", all.len());
        for d in &all { if let Some(g) = gear(d) { println!("  {} chữ, {:?}, đang nối {}, có mã hộp {}", g.name.chars().count(), g.sort, g.on, get::<GUID>(d, BOX).is_some()); } }
    }
}
