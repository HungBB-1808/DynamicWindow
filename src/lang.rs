//! Ngôn ngữ gõ: những thứ đã cài trên máy, thứ đang dùng, và đổi sang thứ khác.
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Globalization::*;
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows::Win32::System::Registry::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::TextServices::*;
use windows::Win32::UI::WindowsAndMessaging::*;

#[derive(Clone, PartialEq, Debug, Default)]
pub struct Tongue {
    /// Mã ngắn như EN, VI; tên bằng chính thứ tiếng đó; và kiểu gõ, ví dụ Telex.
    pub tag: String,
    pub name: String,
    pub note: String,
    pub on: bool,
    lang: u16,
    /// Bộ gõ, hoặc bố cục phím khi `tip` là sai.
    tip: bool,
    ids: (windows::core::GUID, windows::core::GUID),
    hkl: isize,
}

impl Tongue {
    pub fn is(&self, o: &Tongue) -> bool { (self.lang, self.tip, self.ids, self.hkl) == (o.lang, o.tip, o.ids, o.hkl) }
    pub fn code(&self) -> u16 { self.lang }
}

fn locale(lang: u16, what: u32) -> String {
    unsafe {
        let (mut name, mut b) = ([0u16; 85], [0u16; 85]);
        if LCIDToLocaleName(lang as u32, Some(&mut name), 0) == 0 { return String::new(); }
        let n = GetLocaleInfoEx(PCWSTR(name.as_ptr()), what, Some(&mut b));
        String::from_utf16_lossy(&b[..(n - 1).max(0) as usize])
    }
}

pub fn tag(lang: u16) -> String { locale(lang, LOCALE_SISO639LANGNAME).to_uppercase() }

/// Windows Server 2022 trả "Tiếng" với dấu sắc tách khỏi chữ ê, vẽ ra bị lệch: ghép lại.
fn joined(t: &str) -> String {
    let (w, mut b): (Vec<u16>, _) = (t.encode_utf16().collect(), [0u16; 256]);
    let n = unsafe { NormalizeString(NormalizationC, &w, Some(&mut b)) };
    if n > 0 { String::from_utf16_lossy(&b[..n as usize]) } else { t.into() }
}

/// Tên ngôn ngữ, viết hoa chữ đầu.
fn name(lang: u16) -> String {
    let t = joined(&locale(lang, LOCALE_SNATIVELANGUAGENAME));
    let mut c = t.chars();
    c.next().map_or(String::new(), |f| f.to_uppercase().chain(c).collect())
}

fn text(key: &str, value: PCWSTR) -> Option<String> {
    let (mut b, mut n) = ([0u16; 128], 256u32);
    let r = unsafe { RegGetValueW(HKEY_LOCAL_MACHINE, &HSTRING::from(key), value, RRF_RT_REG_SZ, None, Some(b.as_mut_ptr().cast()), Some(&mut n)) };
    (r == ERROR_SUCCESS).then(|| String::from_utf16_lossy(&b).trim_end_matches('\0').to_string())
}

const LAYOUTS: &str = "SYSTEM\\CurrentControlSet\\Control\\Keyboard Layouts";

/// Mã bố cục phím ứng với một HKL. Bố cục đặc biệt chỉ mang số thứ tự, phải dò trong registry.
fn layout(hkl: isize) -> String {
    let high = (hkl as u32) >> 16;
    if high & 0xF000 != 0xF000 { return format!("{high:08X}"); }
    let mut found = String::new();
    unsafe {
        let mut k = HKEY::default();
        if RegOpenKeyExW(HKEY_LOCAL_MACHINE, &HSTRING::from(LAYOUTS), None, KEY_READ, &mut k) != ERROR_SUCCESS { return found; }
        for i in 0.. {
            let (mut b, mut n) = ([0u16; 32], 32u32);
            if RegEnumKeyExW(k, i, Some(windows::core::PWSTR(b.as_mut_ptr())), &mut n, None, None, None, None) != ERROR_SUCCESS { break; }
            let id = String::from_utf16_lossy(&b[..n as usize]);
            if text(&format!("{LAYOUTS}\\{id}"), w!("Layout Id")).and_then(|t| u32::from_str_radix(&t, 16).ok()) == Some(high & 0xFFF) { found = id; break; }
        }
        let _ = RegCloseKey(k);
    }
    found
}

/// Ngôn ngữ của cửa sổ đang gõ.
pub fn now() -> u16 {
    unsafe {
        let mut g = GUITHREADINFO { cbSize: std::mem::size_of::<GUITHREADINFO>() as u32, ..Default::default() };
        let _ = GetGUIThreadInfo(0, &mut g);
        let h = if g.hwndFocus.is_invalid() { GetForegroundWindow() } else { g.hwndFocus };
        GetKeyboardLayout(GetWindowThreadProcessId(h, None)).0 as u16
    }
}

unsafe fn manager() -> windows::core::Result<ITfInputProcessorProfileMgr> { CoCreateInstance(&CLSID_TF_InputProcessorProfiles, None, CLSCTX_INPROC_SERVER) }

/// Mọi cách gõ người dùng đã thêm trong Windows. `lang` là ngôn ngữ đang dùng.
pub fn list(lang: u16) -> Vec<Tongue> {
    let mut v: Vec<Tongue> = Vec::new();
    unsafe {
        let Ok(m) = manager() else { return v };
        let names = windows::core::Interface::cast::<ITfInputProcessorProfiles>(&m).ok();
        let Ok(all) = m.EnumProfiles(0) else { return v };
        let (mut p, mut n) = ([TF_INPUTPROCESSORPROFILE::default()], 0);
        while all.Next(&mut p, &mut n).is_ok() && n == 1 {
            let p = &p[0];
            if p.dwFlags & TF_IPP_FLAG_ENABLED == 0 || p.catid != GUID_TFCAT_TIP_KEYBOARD { continue; }
            let tip = p.dwProfileType == TF_PROFILETYPE_INPUTPROCESSOR;
            let note = if tip { names.as_ref().and_then(|n| n.GetLanguageProfileDescription(&p.clsid, p.langid, &p.guidProfile).ok()).map(|b| b.to_string()) }
                else { text(&format!("{LAYOUTS}\\{}", layout(p.hkl.0 as isize)), w!("Layout Text")) };
            v.push(Tongue { tag: tag(p.langid), name: name(p.langid), note: note.unwrap_or_default(), on: p.dwFlags & TF_IPP_FLAG_ACTIVE != 0,
                lang: p.langid, tip, ids: (p.clsid, p.guidProfile), hkl: p.hkl.0 as isize });
        }
    }
    mark(&mut v, lang);
    v.sort_by(|a, b| (&a.name, &a.note).cmp(&(&b.name, &b.note)));
    v
}

/// Chỉ một dòng được đánh dấu. Cờ của Windows nói về luồng của mình, nên khi khác với cửa sổ đang
/// gõ thì tin vào ngôn ngữ của cửa sổ đó.
fn mark(v: &mut [Tongue], lang: u16) {
    let at = v.iter().position(|t| t.on && t.lang == lang).or_else(|| v.iter().position(|t| t.lang == lang));
    for (i, t) in v.iter_mut().enumerate() { t.on = Some(i) == at; }
}

/// Dòng kế tiếp theo đúng thứ tự danh sách, hết thì quay lại đầu. Chưa có dòng nào được đánh dấu thì lấy
/// dòng đầu.
pub fn step(v: &[Tongue], back: bool) -> usize {
    let n = v.len();
    v.iter().position(|t| t.on).map_or(0, |i| if back { i + n - 1 } else { i + 1 } % n)
}

/// Đánh dấu lại đúng dòng này.
pub fn pick(v: &mut [Tongue], t: &Tongue) {
    if !v.iter().any(|o| o.is(t)) { return; }
    for o in v { o.on = o.is(t); }
}

/// Đổi cho mọi cửa sổ. `h` là cửa sổ người dùng đang gõ trước khi mở bảng.
pub fn choose(t: &Tongue, h: HWND) -> windows::core::Result<()> {
    unsafe {
        let (kind, hkl) = if t.tip { (TF_PROFILETYPE_INPUTPROCESSOR, HKL::default()) } else { (TF_PROFILETYPE_KEYBOARDLAYOUT, HKL(t.hkl as _)) };
        manager()?.ActivateProfile(kind, t.lang, &t.ids.0, &t.ids.1, hkl, TF_IPPMF_FORSESSION | TF_IPPMF_DONTCARECURRENTINPUTLANGUAGE)?;
        // Ứng dụng kiểu cũ không theo lệnh trên thì phải nhờ chính nó đổi.
        let to = if t.tip { (t.lang as isize) << 16 | t.lang as isize } else { t.hkl };
        if IsWindow(Some(h)).as_bool() && GetKeyboardLayout(GetWindowThreadProcessId(h, None)).0 as u16 != t.lang { let _ = PostMessageW(Some(h), WM_INPUTLANGCHANGEREQUEST, WPARAM(0), LPARAM(to)); }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_short_and_native() {
        assert_eq!((tag(0x0409).as_str(), tag(0x042A).as_str(), tag(0x0411).as_str()), ("EN", "VI", "JA"));
        assert_eq!((name(0x042A).as_str(), name(0x0409).as_str()), ("Tiếng Việt", "English"));
        assert_eq!((joined("Tiê\u{301}ng Việt").as_str(), joined("").as_str()), ("Tiếng Việt", ""));
        assert_eq!(layout(0x0409_0409), "00000409");
    }

    #[test]
    fn exactly_one_row_is_marked() {
        let t = |lang, on| Tongue { lang, on, ..Default::default() };
        let mut v = vec![t(9, true), t(42, false), t(42, true)];
        mark(&mut v, 42);
        assert_eq!(v.iter().map(|t| t.on).collect::<Vec<_>>(), [false, false, true]);
        mark(&mut v, 9);
        assert_eq!(v.iter().map(|t| t.on).collect::<Vec<_>>(), [true, false, false]);
        mark(&mut v, 7);
        assert!(v.iter().all(|t| !t.on));
    }

    #[test]
    fn steps_through_every_tongue() {
        let mut v: Vec<Tongue> = [9, 42, 17].map(|lang| Tongue { lang, ..Default::default() }).into();
        assert_eq!(step(&v, false), 0);
        for (back, order) in [(false, [42, 17, 9]), (true, [17, 42, 9])] {
            let t = v[0].clone();
            pick(&mut v, &t);
            for lang in order { let t = v[step(&v, back)].clone(); assert_eq!(t.lang, lang); pick(&mut v, &t); }
        }
    }

    /// Chạy tay: in các ngôn ngữ của máy này.
    #[test]
    #[ignore]
    fn shows_this_machine() {
        unsafe { let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED); }
        println!("{:04X}", now());
        for t in list(now()) { println!("{t:?}"); }
    }
}
