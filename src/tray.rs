//! Biểu tượng dưới khay hệ thống.
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HINSTANCE, HWND};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

pub struct Tray(NOTIFYICONDATAW);

impl Tray {
    pub fn new(hwnd: HWND, msg: u32) -> Self {
        let mut d = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32, hWnd: hwnd, uID: 1,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP, uCallbackMessage: msg, ..Default::default()
        };
        for (to, c) in d.szTip.iter_mut().zip("DynamicWindows".encode_utf16()) { *to = c; }
        unsafe {
            let inst: HINSTANCE = GetModuleHandleW(None).map(Into::into).unwrap_or_default();
            // Số thứ tự của biểu tượng trong assets/app.rc.
            d.hIcon = LoadImageW(Some(inst), PCWSTR(1 as _), IMAGE_ICON, GetSystemMetrics(SM_CXSMICON), GetSystemMetrics(SM_CYSMICON), LR_DEFAULTCOLOR)
                .map(|h| HICON(h.0)).unwrap_or_default();
        }
        let t = Self(d);
        t.add();
        t
    }

    /// Gọi lại khi Explorer khởi động lại, vì khi đó mọi biểu tượng đều mất.
    pub fn add(&self) { unsafe { let _ = Shell_NotifyIconW(NIM_ADD, &self.0); } }
}

impl Drop for Tray {
    fn drop(&mut self) {
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &self.0);
            let _ = DestroyIcon(self.0.hIcon);
        }
    }
}

pub fn restart_message() -> u32 { unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) } }
