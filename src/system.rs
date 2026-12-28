//! Âm lượng, độ sáng và phát hiện ứng dụng toàn màn hình.
use windows::core::{implement, w, Result, BOOL, GUID, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Media::Audio::Endpoints::*;
use windows::Win32::Media::Audio::*;
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::IO::DeviceIoControl;
use windows::Win32::UI::WindowsAndMessaging::*;

/// Đánh dấu thay đổi âm lượng do chính đảo tạo ra.
const OURS: GUID = GUID::from_u128(0x6f0b_1c52_9a0e_4d6f_8f0b_3a52_77d1_c0de);

#[implement(IAudioEndpointVolumeCallback)]
struct OnVolume(isize, u32);

impl IAudioEndpointVolumeCallback_Impl for OnVolume_Impl {
    fn OnNotify(&self, d: *mut AUDIO_VOLUME_NOTIFICATION_DATA) -> Result<()> {
        unsafe {
            let ours = !d.is_null() && (*d).guidEventContext == OURS;
            PostMessageW(Some(HWND(self.0 as *mut _)), self.1, WPARAM(ours as usize), LPARAM(0))
        }
    }
}

#[implement(IMMNotificationClient)]
struct OnDevice(isize, u32);

impl IMMNotificationClient_Impl for OnDevice_Impl {
    fn OnDeviceStateChanged(&self, _: &PCWSTR, _: DEVICE_STATE) -> Result<()> { Ok(()) }
    fn OnDeviceAdded(&self, _: &PCWSTR) -> Result<()> { Ok(()) }
    fn OnDeviceRemoved(&self, _: &PCWSTR) -> Result<()> { Ok(()) }
    fn OnDefaultDeviceChanged(&self, flow: EDataFlow, role: ERole, _: &PCWSTR) -> Result<()> {
        if flow != eRender || role != eMultimedia { return Ok(()); }
        unsafe { PostMessageW(Some(HWND(self.0 as *mut _)), self.1, WPARAM(0), LPARAM(0)) }
    }
    fn OnPropertyValueChanged(&self, _: &PCWSTR, _: &PROPERTYKEY) -> Result<()> { Ok(()) }
}

pub struct Audio {
    list: IMMDeviceEnumerator,
    ep: Option<IAudioEndpointVolume>,
    on_volume: IAudioEndpointVolumeCallback,
    _on_device: IMMNotificationClient,
}

impl Audio {
    pub fn new(hwnd: HWND, volume_msg: u32, device_msg: u32) -> Result<Self> {
        unsafe {
            let h = hwnd.0 as isize;
            let list: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let on_device: IMMNotificationClient = OnDevice(h, device_msg).into();
            list.RegisterEndpointNotificationCallback(&on_device)?;
            let mut a = Self { list, ep: None, on_volume: OnVolume(h, volume_msg).into(), _on_device: on_device };
            a.rebind();
            Ok(a)
        }
    }

    /// Gắn vào loa mặc định hiện tại.
    pub fn rebind(&mut self) {
        unsafe {
            if let Some(e) = self.ep.take() { let _ = e.UnregisterControlChangeNotify(&self.on_volume); }
            self.ep = self.list.GetDefaultAudioEndpoint(eRender, eMultimedia).ok()
                .and_then(|d| d.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None).ok());
            if let Some(e) = &self.ep { let _ = e.RegisterControlChangeNotify(&self.on_volume); }
        }
    }

    /// (mức 0..1, đang tắt tiếng)
    pub fn get(&self) -> Option<(f32, bool)> {
        unsafe {
            let e = self.ep.as_ref()?;
            Some((e.GetMasterVolumeLevelScalar().ok()?, e.GetMute().ok()?.as_bool()))
        }
    }

    pub fn set(&self, v: f32) {
        let Some(e) = &self.ep else { return };
        unsafe {
            let _ = e.SetMasterVolumeLevelScalar(v.clamp(0.0, 1.0), &OURS);
            if v > 0.0 && e.GetMute().is_ok_and(|m| m.as_bool()) { let _ = e.SetMute(false, &OURS); }
        }
    }

    pub fn toggle_mute(&self) {
        if let (Some(e), Some((_, m))) = (&self.ep, self.get()) { unsafe { let _ = e.SetMute(!m, &OURS); } }
    }
}

/// Đặt độ sáng màn hình laptop. Mức hiện tại do Windows báo qua WM_POWERBROADCAST.
pub fn set_brightness(pct: u8) -> Result<()> {
    const SET: u32 = 0x0023_049C; // IOCTL_VIDEO_SET_DISPLAY_BRIGHTNESS
    unsafe {
        let lcd = CreateFileW(w!("\\\\.\\LCD"), GENERIC_READ.0 | GENERIC_WRITE.0, FILE_SHARE_READ | FILE_SHARE_WRITE, None,
            OPEN_EXISTING, FILE_FLAGS_AND_ATTRIBUTES(0), None)?;
        let data = [3u8, pct, pct]; // cả khi cắm sạc lẫn chạy pin
        let r = DeviceIoControl(lcd, SET, Some(data.as_ptr().cast()), 3, None, 0, None, None);
        let _ = CloseHandle(lcd);
        r
    }
}

/// Cửa sổ đang dùng có phủ kín màn hình `mon` không (game, video, trình chiếu)?
pub fn fullscreen_on(mon: HMONITOR) -> bool {
    unsafe {
        let h = GetForegroundWindow();
        if h.is_invalid() || !IsWindowVisible(h).as_bool() || MonitorFromWindow(h, MONITOR_DEFAULTTONULL) != mon { return false; }
        let (mut r, mut mi) = (RECT::default(), MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() });
        if GetWindowRect(h, &mut r).is_err() || !GetMonitorInfoW(mon, &mut mi).as_bool() { return false; }
        let m = mi.rcMonitor;
        if r.left > m.left || r.top > m.top || r.right < m.right || r.bottom < m.bottom { return false; }
        // Cửa sổ phóng to bình thường cũng phủ kín khi thanh tác vụ tự ẩn.
        let style = GetWindowLongW(h, GWL_STYLE) as u32;
        if IsZoomed(h).as_bool() && style & WS_CAPTION.0 == WS_CAPTION.0 { return false; }
        let mut cloaked = 0u32;
        let _ = DwmGetWindowAttribute(h, DWMWA_CLOAKED, (&raw mut cloaked).cast(), 4);
        if cloaked != 0 { return false; }
        let mut name = [0u16; 64];
        let n = GetClassNameW(h, &mut name) as usize;
        // Màn hình nền, menu Start, tìm kiếm, Alt+Tab.
        !matches!(String::from_utf16_lossy(&name[..n]).as_str(),
            "Progman" | "WorkerW" | "Windows.UI.Core.CoreWindow" | "XamlExplorerHostIslandWindow" | "ForegroundStaging"
            | "MultitaskingViewFrame" | "Shell_TrayWnd" | "DynamicWindowsIsland" | "DynamicWindowsDock" | "DynamicWindowsSearch" | "DynamicWindowsQuick" | "DynamicWindowsMenu")
    }
}

/// Các màn hình đang nối: (mã nhận dạng ổn định, tên hiển thị, handle). Màn hình chính đứng đầu.
pub fn monitors() -> Vec<(String, String, HMONITOR)> {
    unsafe extern "system" fn each(m: HMONITOR, _: HDC, _: *mut RECT, out: LPARAM) -> BOOL {
        (*(out.0 as *mut Vec<HMONITOR>)).push(m);
        BOOL(1)
    }
    let mut found: Vec<HMONITOR> = Vec::new();
    unsafe { let _ = EnumDisplayMonitors(None, None, Some(each), LPARAM(&raw mut found as isize)); }
    let mut list: Vec<(bool, i32, String, String, HMONITOR)> = found.into_iter().filter_map(|m| unsafe {
        let mut mi = MONITORINFOEXW::default();
        mi.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
        if !GetMonitorInfoW(m, (&raw mut mi).cast()).as_bool() { return None; }
        // Đường dẫn thiết bị không đổi khi rút ra cắm lại, khác với tên \\.\DISPLAY1.
        let mut dd = DISPLAY_DEVICEW { cb: std::mem::size_of::<DISPLAY_DEVICEW>() as u32, ..Default::default() };
        let _ = EnumDisplayDevicesW(PCWSTR(mi.szDevice.as_ptr()), 0, &mut dd, 1);
        let id = String::from_utf16_lossy(&dd.DeviceID).trim_end_matches('\0').to_string();
        let r = mi.monitorInfo.rcMonitor;
        Some((mi.monitorInfo.dwFlags & 1 != 0, r.left, id, format!("{}×{}", r.right - r.left, r.bottom - r.top), m))
    }).collect();
    list.sort_by_key(|m| (!m.0, m.1));
    list.into_iter().enumerate().map(|(i, m)| (m.2, trf!("Màn hình {} ({})", "Display {} ({})", i + 1, m.3), m.4)).collect()
}
