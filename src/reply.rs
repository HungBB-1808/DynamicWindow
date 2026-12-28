//! Ô gõ trả lời đặt đè lên đảo. Dùng ô nhập chuẩn của Windows để mọi bộ gõ tiếng Việt, dán và
//! chọn chữ đều chạy như thường. Chỉ tồn tại khi đang gõ.
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use windows::core::{w, Result, HSTRING};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::EM_SETCUEBANNER;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Ev { Send, Cancel }

thread_local!(static EVENTS: RefCell<VecDeque<Ev>> = const { RefCell::new(VecDeque::new()) });
thread_local!(static EDIT: Cell<isize> = const { Cell::new(0) });
thread_local!(static BRUSH: Cell<isize> = const { Cell::new(0) });

pub fn next_event() -> Option<Ev> { EVENTS.with_borrow_mut(|q| q.pop_front()) }
/// Bấm nút gửi thay cho Enter.
pub fn submit() { if EDIT.get() != 0 { push(Ev::Send); } }
fn push(e: Ev) { EVENTS.with_borrow_mut(|q| q.push_back(e)); }

const BACK: COLORREF = COLORREF(0x3A_30_2E);

/// Enter để gửi, Esc để thôi. Bộ gõ đang ghép chữ thì Windows báo mã phím khác, không lọt vào đây.
pub fn takes(m: &MSG) -> bool {
    if EDIT.get() == 0 || m.hwnd.0 as isize != EDIT.get() { return false; }
    let (enter, esc) = (m.wParam.0 == VK_RETURN.0 as usize, m.wParam.0 == VK_ESCAPE.0 as usize);
    if m.message == WM_KEYDOWN && (enter || esc) { push(if enter { Ev::Send } else { Ev::Cancel }); return true; }
    false
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_CTLCOLOREDIT => {
            let dc = HDC(wp.0 as _);
            SetTextColor(dc, COLORREF(0xFF_FF_FF));
            SetBkColor(dc, BACK);
            LRESULT(BRUSH.get())
        }
        WM_ERASEBKGND => {
            let mut r = RECT::default();
            let _ = GetClientRect(hwnd, &mut r);
            FillRect(HDC(wp.0 as _), &r, HBRUSH(BRUSH.get() as _));
            LRESULT(1)
        }
        WM_ACTIVATE if wp.0 & 0xffff == 0 => { if EDIT.get() != 0 { push(Ev::Cancel); } LRESULT(0) }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

pub struct Reply { hwnd: HWND, edit: HWND, font: HFONT, brush: HBRUSH }

impl Reply {
    pub fn open(at: RECT, scale: f32, hint: &str, draft: &str, hide: bool) -> Result<Self> {
        unsafe {
            let inst: HINSTANCE = GetModuleHandleW(None)?.into();
            // Đăng ký lại lần hai chỉ báo lỗi "đã có", không sao.
            RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(wndproc), hInstance: inst, hCursor: LoadCursorW(None, IDC_IBEAM)?, lpszClassName: w!("DynamicWindowsReply"), ..Default::default() });
            let brush = CreateSolidBrush(BACK);
            BRUSH.set(brush.0 as isize);
            let (w, h) = (at.right - at.left, at.bottom - at.top);
            let hwnd = CreateWindowExW(WS_EX_TOPMOST | WS_EX_TOOLWINDOW, w!("DynamicWindowsReply"), &windows::core::HSTRING::from(tr!("Trả lời", "Reply")), WS_POPUP, at.left, at.top, w, h, None, None, Some(inst), None)?;
            let r = CreateRoundRectRgn(0, 0, w + 1, h + 1, h, h);
            SetWindowRgn(hwnd, Some(r), false);
            // Không để kính lỏng chụp phải ô này.
            if hide { let _ = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE); }
            let px = |v: f32| (v * scale).round() as i32;
            let font = CreateFontW(-px(13.5), 0, 0, 0, FW_NORMAL.0 as i32, 0, 0, 0, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, CLEARTYPE_QUALITY, 0, w!("Segoe UI Variable Text"));
            let line = px(20.0);
            let edit = CreateWindowExW(WINDOW_EX_STYLE(0), w!("EDIT"), &HSTRING::from(draft), WS_CHILD | WS_VISIBLE | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
                px(13.0), (h - line) / 2, w - px(26.0), line, Some(hwnd), None, Some(inst), None);
            let edit = match edit { Ok(e) => e, Err(e) => { let _ = DestroyWindow(hwnd); let _ = (DeleteObject(font.into()), DeleteObject(brush.into())); return Err(e); } };
            SendMessageW(edit, WM_SETFONT, Some(WPARAM(font.0 as usize)), Some(LPARAM(0)));
            let hint = HSTRING::from(hint);
            SendMessageW(edit, EM_SETCUEBANNER, Some(WPARAM(1)), Some(LPARAM(hint.as_ptr() as isize)));
            let n = draft.encode_utf16().count();
            SendMessageW(edit, windows::Win32::UI::Controls::EM_SETSEL, Some(WPARAM(n)), Some(LPARAM(n as isize)));
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = SetForegroundWindow(hwnd);
            let _ = SetFocus(Some(edit));
            // Không chờ tới lượt vẽ kế tiếp mới thấy ô gõ.
            let _ = RedrawWindow(Some(hwnd), None, None, RDW_INVALIDATE | RDW_ERASE | RDW_ALLCHILDREN | RDW_UPDATENOW);
            EDIT.set(edit.0 as isize);
            EVENTS.with_borrow_mut(|q| q.clear());
            Ok(Self { hwnd, edit, font, brush })
        }
    }

    pub fn text(&self) -> String {
        unsafe {
            let mut b = vec![0u16; GetWindowTextLengthW(self.edit) as usize + 1];
            let n = GetWindowTextW(self.edit, &mut b);
            String::from_utf16_lossy(&b[..n as usize])
        }
    }
}

impl Drop for Reply {
    fn drop(&mut self) {
        EDIT.set(0);
        unsafe {
            let _ = DestroyWindow(self.hwnd);
            let _ = (DeleteObject(self.font.into()), DeleteObject(self.brush.into()));
        }
    }
}
