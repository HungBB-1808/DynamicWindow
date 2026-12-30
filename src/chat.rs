//! Gửi file hoặc chữ qua Messenger đang mở trong trình duyệt hoặc qua Zalo, bằng UI Automation:
//! đọc các cuộc trò chuyện gần đây, mở đúng người đã chọn, dán và nhấn gửi.
//! Chạy trong tiến trình phụ `--chat`. Không lưu gì ra đĩa.
//!
//! Quy tắc: thà dừng lại và báo còn hơn gửi nhầm. Trước khi dán và trước khi nhấn gửi đều kiểm
//! tra lại cửa sổ, người nhận và ô đang được gõ. Zalo không có mã cho từng người, nên hai cuộc
//! trò chuyện trùng tên thì không cho chọn.
use crate::helper::{get, get_num, get_text, put, From, Helper};
use crate::shelf::{self, Item};
use crate::apps::{self, Icon};
use crate::face;
use crate::own::{self, Own};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::io::{BufWriter, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use windows::core::{w, Interface, BOOL, BSTR, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

pub const BROWSERS: [&str; 6] = ["msedge.exe", "chrome.exe", "brave.exe", "browser.exe", "vivaldi.exe", "opera.exe"];
const MAX_PEOPLE: usize = 12;

#[derive(Clone, PartialEq, Debug)]
pub struct Person {
    pub id: String,
    pub name: String,
    /// Có cuộc trò chuyện khác cùng tên và không có cách nào phân biệt.
    pub twin: bool,
}

/// Chỉ biết tên, chưa biết mã.
const UNKNOWN: &str = "?";
impl Person { pub fn named(name: &str) -> Self { Self { id: UNKNOWN.into(), name: name.into(), twin: false } } }

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Site { Messenger, Zalo }

impl Site {
    pub fn name(self) -> &'static str { match self { Self::Messenger => "Messenger", Self::Zalo => "Zalo" } }
    pub fn key(self) -> char { match self { Self::Messenger => 'M', Self::Zalo => 'Z' } }
}

pub enum Got { Ready(bool),
    /// Người nhắn gần đây, và ảnh đại diện của từng người nếu thấy.
    People(Vec<Person>, Vec<Option<Icon>>),
    /// Những dòng chưa đọc: người, chữ, ảnh, và đã tới bao nhiêu phút nếu trang có ghi.
    Unread(Vec<(String, String, Option<Icon>, Option<u32>)>),
    Sent, Failed(String), Gone }

pub struct Chat(Helper<Got>);

fn escape(s: &str) -> String { s.replace('\r', "").replace('\n', "\u{1}").replace('\t', "\u{2}") }
fn unescape(s: &str) -> String { s.replace('\u{1}', "\n").replace('\u{2}', "\t") }

impl Chat {
    /// `test`: chỉ dùng khi chạy thử, thay Messenger bằng một địa chỉ trên máy này.
    pub fn new(hwnd: HWND, msg: u32, test: Option<String>) -> Self {
        Self(Helper::new(["--chat".to_string()].into_iter().chain(test).collect(), read, hwnd, msg))
    }
    /// Messenger có đang mở không. Không đổi thẻ trình duyệt.
    pub fn check(&mut self) { self.0.ask("R\n"); }
    pub fn people(&mut self, on: Site) { self.0.ask(&format!("L{}\n", on.key())); }
    pub fn send(&mut self, on: Site, to: &Person, items: &[Item]) {
        let mut s = format!("S{}\t{}\t{}", on.key(), to.id, escape(&to.name));
        for i in items { s += &match &i.text { Some(t) => format!("\tT{}", escape(t)), None => format!("\tF{}", i.path.display()) }; }
        self.0.ask(&(s + "\n"));
    }
    /// Mở cuộc trò chuyện cho người dùng xem.
    pub fn open(&mut self, on: Site, to: &Person) { self.0.ask(&format!("O{}\t{}\t{}\n", on.key(), to.id, escape(&to.name))); }
    /// Đọc các tin chưa đọc trên Messenger trong cửa sổ riêng.
    pub fn peek(&mut self) { self.0.ask("U\n"); }
    pub fn next(&mut self) -> Option<Got> { self.0.next().map(|g| g.unwrap_or(Got::Gone)) }
    pub fn idle(&self) -> bool { self.0.idle() }
    pub fn rest(&mut self) { self.0.rest(); }
}

fn put_icon(w: &mut impl Write, f: &Option<Icon>) -> std::io::Result<()> {
    w.write_all(&f.as_ref().map_or(0, |i| i.w).to_le_bytes())?;
    put(w, f.as_ref().map_or(&[], |i| &i.px))
}
fn get_icon(r: &mut impl std::io::Read) -> Option<Option<Icon>> {
    let (w, px) = (get_num(r)?, get(r)?);
    Some((w > 0 && px.len() as u64 == w as u64 * w as u64 * 4).then_some(Icon { w, h: w, px }))
}

fn write(w: &mut impl Write, g: &Got) -> std::io::Result<()> {
    match g {
        Got::Ready(ok) => w.write_all(if *ok { b"Y" } else { b"N" })?,
        Got::Sent => w.write_all(b"S")?,
        Got::Gone => {}
        Got::Failed(e) => { w.write_all(b"E")?; put(w, e.as_bytes())?; }
        Got::Unread(v) => {
            w.write_all(b"U")?;
            w.write_all(&(v.len() as u32).to_le_bytes())?;
            for (who, text, f, age) in v {
                put(w, who.as_bytes())?;
                put(w, text.as_bytes())?;
                put_icon(w, f)?;
                w.write_all(&age.unwrap_or(u32::MAX).to_le_bytes())?;
            }
        }
        Got::People(v, f) => {
            w.write_all(b"L")?;
            w.write_all(&(v.len() as u32).to_le_bytes())?;
            for (p, f) in v.iter().zip(f) {
                put(w, p.id.as_bytes())?;
                put(w, p.name.as_bytes())?;
                w.write_all(&[p.twin as u8])?;
                put_icon(w, f)?;
            }
        }
    }
    w.flush()
}

fn read(r: &mut From) -> Option<Got> { read_from(r) }
fn read_from(r: &mut impl std::io::Read) -> Option<Got> {
    let mut tag = [0];
    r.read_exact(&mut tag).ok()?;
    Some(match tag[0] {
        b'Y' => Got::Ready(true),
        b'N' => Got::Ready(false),
        b'S' => Got::Sent,
        b'E' => Got::Failed(get_text(r)?),
        b'U' => {
            let mut v = Vec::new();
            for _ in 0..get_num(r)? { v.push((get_text(r)?, get_text(r)?, get_icon(r)?, Some(get_num(r)?).filter(|n| *n != u32::MAX))); }
            Got::Unread(v)
        }
        b'L' => {
            let (mut v, mut f) = (Vec::new(), Vec::new());
            for _ in 0..get_num(r)? {
                v.push(Person { id: get_text(r)?, name: get_text(r)?, twin: { r.read_exact(&mut tag).ok()?; tag[0] != 0 } });
                f.push(get_icon(r)?);
            }
            Got::People(v, f)
        }
        _ => return None,
    })
}

/// Phần đường dẫn sau tên miền nếu địa chỉ đúng là trang chat; so tên miền chính xác để
/// trang giả mạo không lọt vào.
fn page<'a>(url: &'a str, test: Option<&str>) -> Option<&'a str> {
    let rest = url.strip_prefix("https://").or_else(|| test.and(url.strip_prefix("http://")))?;
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    let path = path.split(['?', '#']).next().unwrap_or("");
    let on = |d: &str| host == d || host.strip_suffix(d).is_some_and(|s| s.ends_with('.'));
    let inbox = path == "messages" || path.starts_with("messages/");
    let ok = match test { Some(t) => host == t && inbox, None => on("messenger.com") || (on("facebook.com") && inbox) };
    ok.then_some(path)
}

/// Cửa sổ này có chỗ nào đang lộ ra trên màn hình không.
fn seen(h: HWND) -> bool {
    unsafe {
        let mut r = RECT::default();
        if IsIconic(h).as_bool() || GetWindowRect(h, &mut r).is_err() { return false; }
        let (w, t) = (r.right - r.left, r.bottom - r.top);
        [(2, 2), (1, 1), (3, 1), (1, 3), (3, 3)].iter().any(|(x, y)| GetAncestor(WindowFromPoint(POINT { x: r.left + w * x / 4, y: r.top + t * y / 4 }), GA_ROOT) == h)
    }
}

/// Cửa sổ đang được dùng ngầm, hoặc là cửa sổ riêng của đảo.
pub fn borrowed(h: HWND) -> bool { own::is(h) || unsafe { !GetPropW(h, MARK).is_invalid() } }

/// Mã cuộc trò chuyện: phần sau `/t/`.
fn thread(url: &str, test: Option<&str>) -> Option<String> {
    let mut parts = page(url, test)?.split('/').skip_while(|p| *p != "t").skip(1);
    parts.next().filter(|id| !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '.')).map(Into::into)
}

/// Chữ dành cho trình đọc màn hình, không phải tên người.
fn is_name(s: &str) -> bool {
    let l = s.trim().to_lowercase();
    !l.is_empty() && !["unread", "tin nhắn chưa đọc", "chưa đọc", "active", "đang hoạt động", "online"].iter().any(|b| l.starts_with(b)) && l.chars().any(char::is_alphanumeric)
}

/// Tên gọi ngắn này có phải của người tên đầy đủ kia không: tiêu đề trang chỉ ghi "Sơn".
pub fn goes_by(full: &str, short: &str) -> bool {
    let (f, s) = (full.to_lowercase(), short.to_lowercase());
    let f: Vec<&str> = f.split_whitespace().collect();
    // Nhóm chưa đặt tên thì mang tên các thành viên.
    if full.contains(',') || f.contains(&"và") || f.contains(&"and") { return false; }
    !s.trim().is_empty() && s.split_whitespace().all(|w| f.contains(&w))
}

fn is_unread(s: &str) -> bool { let l = s.trim().to_lowercase(); ["unread", "tin nhắn chưa đọc", "chưa đọc"].iter().any(|b| l.starts_with(b)) }

/// Chữ của tin mới nhất trong phần còn lại của một dòng: bỏ dấu chấm giữa và giờ.
fn preview(rest: &[&str]) -> String {
    let time = |s: &str| { let l = s.to_lowercase(); l.chars().count() <= 9 && l.starts_with(|c: char| c.is_ascii_digit()) && !l.contains(' ') || ["phút", "giờ", "ngày", "tuần", "năm"].iter().any(|u| l.split(' ').nth(1) == Some(u) && l.split(' ').count() == 2) };
    rest.iter().find(|s| s.chars().any(char::is_alphanumeric) && !is_unread(s) && !time(s)).or(rest.iter().find(|s| !s.trim().is_empty() && **s != "·")).map(|s| s.to_string()).unwrap_or_default()
}

/// Trạng thái Messenger ghi cạnh tin đang tải lên: "Đang gửi...".
fn is_sending(s: &str) -> bool { ["sending", "đang gửi"].contains(&s.trim().trim_end_matches(['.', '…']).to_lowercase().as_str()) }

/// Tin cuối của dòng này tới từ bao nhiêu phút trước, làm tròn xuống như trang ghi. Giờ đứng sau chữ của
/// tin, nên tìm từ cuối lên.
fn age(rest: &[&str]) -> Option<u32> {
    rest.iter().rev().find_map(|s| {
        let l = s.trim().to_lowercase();
        if ["vừa xong", "bây giờ", "now", "just now"].contains(&l.as_str()) { return Some(0); }
        let unit = l.trim_start_matches(|c: char| c.is_ascii_digit());
        let n = l[..l.len() - unit.len()].parse::<u32>().ok()?;
        let each = match unit.trim() {
            "m" | "min" | "mins" | "minute" | "minutes" | "phút" => 1,
            "h" | "hr" | "hrs" | "hour" | "hours" | "giờ" => 60,
            "d" | "day" | "days" | "ngày" => 1440,
            "w" | "week" | "weeks" | "tuần" => 10_080,
            "y" | "year" | "years" | "năm" => 525_600,
            _ => return None,
        };
        n.checked_mul(each)
    })
}

/// Chỗ có ảnh đại diện: hình vuông nằm giữa mép trái của dòng và chữ.
fn beside(row: &RECT, text: i32) -> Option<RECT> {
    let (gap, high) = (text - row.left, row.bottom - row.top);
    if gap < 36 || high < 36 { return None; }
    // Facebook chừa hai bên khoảng 10 và 12 trên 70 phần.
    let side = (gap * 48 / 70).min(high);
    let (x, y) = (row.left + (gap - side) * 10 / 22, (row.top + row.bottom - side) / 2);
    Some(RECT { left: x, top: y, right: x + side, bottom: y + side })
}

fn blank(s: &str) -> bool { s.chars().all(|c| c.is_whitespace() || matches!(c, '\u{FFFC}' | '\u{200B}' | '\u{FEFF}' | '\0')) }

type Res<T> = Result<T, String>;

/// Hỏi lại đều đặn tới khi có kết quả hoặc hết giờ.
fn until<T>(ms: u64, mut f: impl FnMut() -> Option<T>) -> Option<T> {
    let end = Instant::now() + Duration::from_millis(ms);
    loop {
        if let Some(v) = f() { return Some(v); }
        if Instant::now() >= end { return None; }
        std::thread::sleep(Duration::from_millis(80));
    }
}

pub struct Web {
    uia: IUIAutomation,
    test: Option<String>,
    owner: HWND,
    /// Cửa sổ đang được dùng ngầm; trả về như cũ khi xong mỗi yêu cầu.
    veil: RefCell<Option<Veil>>,
    /// Thẻ trình duyệt người dùng đang xem trước khi mình chuyển sang thẻ Messenger.
    tab: RefCell<Option<IUIAutomationElement>>,
    /// Mở ra cho người dùng xem, không phải dùng ngầm.
    show: Cell<bool>,
    /// Trình duyệt chưa đăng nhập Facebook.
    out: Cell<bool>,
    /// Cửa sổ riêng, giữ tới khi tiến trình này xong việc.
    own: RefCell<Option<Own>>,
}

/// Dấu đặt trên cửa sổ đang bị làm trong suốt, giữ kiểu cũ của nó. Nhờ dấu này mà tiến trình khác
/// trả lại được nếu tiến trình gửi bị tắt ngang.
const MARK: PCWSTR = w!("DynamicWindows.Veil");

/// Mượn một cửa sổ mà không để ai thấy: trong suốt hoàn toàn, chuột đi xuyên qua. Khi huỷ thì
/// thu nhỏ lại hoặc trả về đúng lớp cũ, rồi mới hiện lại.
struct Veil { hwnd: HWND, folded: bool, wide: bool, above: Vec<HWND> }

const HELD: isize = 1 << 40;
const FOLDED: isize = 1 << 41;
const WIDE: isize = 1 << 42;
/// Cửa sổ vốn đã có lớp (Zalo như vậy): độ mờ cũ nằm ở 8 bit từ `ALPHA`, không được gỡ kiểu có lớp.
const LAYERED: isize = 1 << 43;
const ALPHA: u32 = 44;
/// Vừa được đưa lên lớp trên cùng, phải đưa xuống lại.
const RAISED: isize = 1 << 39;

/// Cửa sổ thu nhỏ này khi mở lại thì phóng to hết màn hình.
unsafe fn wide(h: HWND) -> bool {
    let mut p = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
    GetWindowPlacement(h, &mut p).is_ok() && p.flags.contains(WPF_RESTORETOMAXIMIZED)
}

/// Thu nhỏ lại, giữ cả việc trước đó nó đang phóng to: Windows quên điều này khi mở mà không kích hoạt.
unsafe fn fold(h: HWND, wide: bool) {
    let mut p = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
    let _ = GetWindowPlacement(h, &mut p);
    p.showCmd = SW_SHOWMINNOACTIVE.0 as u32;
    if wide { p.flags |= WPF_RESTORETOMAXIMIZED; }
    let _ = SetWindowPlacement(h, &p);
    // Chờ hết chuyển động thu nhỏ của Windows, nếu không nó sẽ loé lên.
    std::thread::sleep(Duration::from_millis(350));
}

impl Veil {
    fn new(h: HWND) -> Self {
        unsafe {
            let v = Self { hwnd: h, folded: IsIconic(h).as_bool(), wide: wide(h), above: over(h) };
            // Đang được dùng thì để yên: làm nó biến mất trước mắt còn khó chịu hơn.
            if GetForegroundWindow() == h { return v; }
            let old = GetWindowLongPtrW(h, GWL_EXSTYLE);
            let mut mark = HELD | if v.folded { FOLDED } else { 0 } | if v.wide { WIDE } else { 0 };
            if old & WS_EX_LAYERED.0 as isize != 0 {
                let (mut a, mut f) = (255u8, LAYERED_WINDOW_ATTRIBUTES_FLAGS(0));
                let _ = GetLayeredWindowAttributes(h, None, Some(&mut a), Some(&mut f));
                mark |= LAYERED | (if f.contains(LWA_ALPHA) { a } else { 255 } as isize) << ALPHA;
            }
            let raise = old & WS_EX_TOPMOST.0 as isize == 0;
            if raise { mark |= RAISED; }
            let marked = SetPropW(h, MARK, Some(HANDLE(mark as _))).is_ok();
            if marked {
                SetWindowLongPtrW(h, GWL_EXSTYLE, old | WS_EX_LAYERED.0 as isize);
                let _ = SetLayeredWindowAttributes(h, COLORREF(0), 0, LWA_ALPHA);
            }
            // Bị che kín thì trang web ngừng cập nhật, nên phải nằm trên cùng. Windows không cho
            // vượt lên cửa sổ đang được dùng, trừ khi vào hẳn lớp luôn ở trên. Lên lớp đó trước rồi mới
            // mở ra: hiệu ứng cửa sổ của đảo chừa lớp này, nếu không nó chiếu cả cửa sổ trong suốt.
            let up = || { let _ = SetWindowPos(h, Some(if raise && marked { HWND_TOPMOST } else { HWND_TOP }), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE); };
            up();
            if v.folded { let _ = ShowWindow(h, SW_SHOWNOACTIVATE); up(); }
            // Trình duyệt chỉ xét lại mình có bị che không khi có cửa sổ mở, đóng hay thu nhỏ;
            // đổi thứ tự thì nó không biết, và trang bị che thì không cho đọc.
            if marked { NotifyWinEvent(EVENT_SYSTEM_MINIMIZEEND, h, OBJID_WINDOW.0, 0); }
            v
        }
    }
}

impl Drop for Veil {
    fn drop(&mut self) {
        let h = self.hwnd;
        unsafe {
            // Thu nhỏ khi còn ở lớp trên cùng, cũng để hiệu ứng cửa sổ không chạy theo.
            let ours = GetForegroundWindow() != h;
            if ours && self.folded { fold(h, self.wide); }
            lower(h);
            if ours && !self.folded { sink(h, &self.above); }
            unveil(h);
        }
    }
}

/// Các cửa sổ thường đang hiện nằm trên cửa sổ này, trừ cửa sổ con của chính nó.
unsafe fn over(h: HWND) -> Vec<HWND> {
    let (mut at, mut v) = (h, Vec::new());
    while let Ok(a) = GetWindow(at, GW_HWNDPREV) {
        if IsWindowVisible(a).as_bool() && !IsIconic(a).as_bool() && !topmost(a) && GetAncestor(a, GA_ROOTOWNER) != h { v.push(a); }
        at = a;
    }
    v
}

/// Đưa cửa sổ xuống dưới mọi cửa sổ từng nằm trên nó. Không lấy một cửa sổ làm mốc: có thứ, như
/// lớp phủ của card đồ hoạ, tự nhảy lên trên và sẽ kéo theo.
unsafe fn sink(h: HWND, above: &[HWND]) {
    let (mut at, mut last) = (h, None);
    while let Ok(n) = GetWindow(at, GW_HWNDNEXT) {
        if above.contains(&n) { last = Some(n); }
        at = n;
    }
    if let Some(a) = last { let _ = SetWindowPos(h, Some(a), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE); }
}

unsafe fn topmost(h: HWND) -> bool { GetWindowLongPtrW(h, GWL_EXSTYLE) & WS_EX_TOPMOST.0 as isize != 0 }

/// Rời lớp trên cùng nếu chính mình đã đưa nó lên đó.
unsafe fn lower(h: HWND) {
    if GetPropW(h, MARK).0 as isize & RAISED != 0 && topmost(h) {
        let _ = SetWindowPos(h, Some(HWND_NOTOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
    }
}

unsafe fn unveil(h: HWND) {
    let old = GetPropW(h, MARK);
    if old.is_invalid() { return; }
    lower(h);
    let old = old.0 as isize;
    let had = old & LAYERED != 0;
    let _ = SetLayeredWindowAttributes(h, COLORREF(0), if had { (old >> ALPHA) as u8 } else { 255 }, LWA_ALPHA);
    if !had {
        let now = GetWindowLongPtrW(h, GWL_EXSTYLE);
        SetWindowLongPtrW(h, GWL_EXSTYLE, now & !(WS_EX_LAYERED.0 as isize));
    }
    let _ = RemovePropW(h, MARK);
}

/// Hiện lại mọi cửa sổ còn mang dấu.
pub fn unveil_all() {
    unsafe extern "system" fn each(h: HWND, _: LPARAM) -> BOOL {
        let old = GetPropW(h, MARK).0 as isize;
        if old & FOLDED != 0 { fold(h, old & WIDE != 0); }
        unveil(h);
        true.into()
    }
    unsafe { let _ = EnumWindows(Some(each), LPARAM(0)); }
    own::close_all();
}

struct Tab { hwnd: HWND, doc: IUIAutomationElement }


/// Người mang tên này. Tên ngắn lấy từ tiêu đề thẻ thì chỉ nhận dòng đang có tin chưa đọc, hoặc
/// dòng mới nhất nếu không ai khác trùng tên: trong nhóm, tiêu đề ghi tên người gửi chứ không phải
/// tên nhóm, và trả lời riêng cho họ là gửi nhầm.
fn pick(mut all: Vec<Row>, name: &str) -> Res<Person> {
    let exact = all.iter().any(|r| r.who.name == name);
    let top = all.first().map(|r| r.who.id.clone());
    all.retain(|r| if exact { r.who.name == name } else { goes_by(&r.who.name, name) });
    if !exact {
        let alone = all.len() == 1 && all.first().map(|r| &r.who.id) == top.as_ref();
        if !alone { all.retain(|r| r.unread); }
    }
    if all.len() > 1 { return Err(tr!("Có người trùng tên nên chưa gửi", "Not sent: several people share this name").into()); }
    all.pop().map(|r| r.who).ok_or(tr!("Không chắc là ai trong danh sách, hãy mở Messenger", "Not sure who this is in the list. Open Messenger").into())
}

/// Một dòng trong danh sách trò chuyện của Messenger.
struct Row { who: Person, unread: bool, age: Option<u32>, text: String, pic: Option<RECT> }

/// Cửa sổ chính của Zalo. Khi chạy thử thì là một trang giả trong trình duyệt.
fn is_zalo(h: HWND, id: &apps::Id, test: bool) -> bool {
    if test { apps::title(h).contains("DW Zalo Thu") } else { id.exe.ends_with("\\zalo.exe") && apps::title(h) == "Zalo" }
}
pub fn zalo_window(test: bool) -> Option<HWND> {
    apps::windows(&mut HashMap::new()).into_iter().find(|(h, id)| is_zalo(*h, id, test)).map(|w| w.0)
}

/// Một khung chat đang mở, của trang nào cũng được.
trait Room {
    fn hwnd(&self) -> HWND;
    /// Mở cuộc trò chuyện với đúng người này.
    fn enter(&mut self, to: &Person) -> Res<()>;
    /// Cửa sổ trước mặt, người nhận và ô đang gõ đều đúng thì mới được bấm phím.
    fn safe(&self, to: &Person) -> bool;
    /// Đặt con trỏ vào ô soạn tin.
    fn aim(&self);
    fn empty(&self) -> bool;
    /// Số thứ đang có quanh ô soạn tin; tăng lên khi có tệp được đính kèm.
    fn load(&self) -> i32;
    /// Số tệp đang chờ gửi, nếu trang cho đếm.
    fn files(&self) -> Option<i32> { None }
    /// Bấm nút gửi của trang, khi phím Enter không có tác dụng.
    fn press(&self) -> bool { false }
    /// Lời trang báo ngay trên màn hình, như khi nó không nhận loại tệp này.
    fn alert(&self) -> Option<String> { None }
    /// Tin mới nhất của mình, nếu trang cho biết.
    fn mine(&self) -> Option<String>;
    fn landed(&self, words: bool, start: i32) -> bool;
    fn sent(&self, words: bool, start: i32, last: &Option<String>) -> bool;
}

fn focus(room: &impl Room, to: &Person) -> bool {
    until(2500, || {
        // Khung nhỏ của chính ứng dụng, như lời hỏi của trình duyệt, có thể vừa giành bàn phím.
        // Cửa sổ khác thì thôi: đó là người dùng tự chuyển đi.
        unsafe {
            let (h, now) = (room.hwnd(), GetForegroundWindow());
            if now != h && !now.is_invalid() && GetAncestor(now, GA_ROOTOWNER) == h { let _ = SetForegroundWindow(h); }
        }
        room.aim();
        std::thread::sleep(Duration::from_millis(60));
        room.safe(to).then_some(())
    }).is_some()
}

fn deliver(room: &mut impl Room, on: Site, owner: HWND, to: &Person, items: &[Item]) -> Res<()> {
    // Mở khung chat có thể đã kéo cửa sổ vô hình lên giữ bàn phím, nên phải nghe từ trước đó.
    let _ears = Ears::new(room.hwnd())?;
    room.enter(to)?;
    if typed() { return Err(tr!("Bạn vừa gõ phím nên chưa gửi", "Not sent: you were typing").into()); }
    if !room.empty() { return Err(tr!("Ô chat đang có tin viết dở nên chưa gửi", "Not sent: the chat has an unfinished message").into()); }
    // Tới đây mới cần bàn phím, để mượn trong thời gian ngắn nhất.
    hands_off()?;
    let h = room.hwnd();
    unsafe { let _ = SetForegroundWindow(h); }
    until(1500, || (unsafe { GetForegroundWindow() } == h).then_some(())).ok_or(trf!("Không dùng được cửa sổ {}", "Couldn't use the {} window", on.name()))?;
    if !focus(room, to) { return Err(tr!("Không vào được ô soạn tin", "Couldn't reach the message box").into()); }
    std::thread::sleep(Duration::from_millis(150));
    let (start, last) = (room.load(), room.mine());
    let words = items.iter().all(|i| i.text.is_some());
    let (quiet, mut refused) = (room.alert(), None);

    shelf::to_clipboard(owner, items).map_err(|_| tr!("Không chép được nội dung", "Couldn't copy the content"))?;
    hands_off()?;
    if !room.safe(to) || !room.empty() || typed() { return Err(tr!("Bạn vừa gõ phím nên chưa gửi", "Not sent: you were typing").into()); }
    keys(&[VK_CONTROL, VK_V]);
    // Dán xong thật rồi mới gửi: chữ đã vào ô, hoặc tệp đã hiện và không còn thay đổi.
    let (mut still, mut before, mut gone, mut again) = (0, start, false, false);
    let pasted_at = Instant::now();
    until(20_000, || {
        // Cửa sổ đang vô hình: phím người dùng gõ lúc này rơi vào ô chat, tuyệt đối không gửi đi.
        if typed() { return Some(()); }
        // Có trang gửi tệp ngay khi dán: lúc đó không được nhấn gửi thêm lần nữa.
        gone = last.is_some() && room.mine() != last;
        if gone { return Some(()); }
        let n = room.load();
        still = if n == before { still + 1 } else { 0 };
        before = n;
        let landed = room.landed(words, start);
        if !landed && pasted_at.elapsed() > Duration::from_millis(900) {
            // Lời báo có sẵn từ lần trước chỉ còn trong giây lát, còn thấy nữa là lời báo mới.
            refused = room.alert().filter(|a| quiet.as_ref() != Some(a) || pasted_at.elapsed() > Duration::from_secs(4));
            if refused.is_some() { return Some(()); }
        }
        // Trang bận có thể bỏ qua lần dán đầu.
        if !landed && !again && pasted_at.elapsed() > Duration::from_secs(6) && focus(room, to) && !typed() && !room.landed(words, start) {
            again = true;
            keys(&[VK_CONTROL, VK_V]);
        }
        // Các tệp hiện ra lần lượt: đếm được thì chờ đủ, không thì chờ yên hẳn.
        let calm = match room.files().filter(|_| landed && !words) { _ if again => 15, Some(n) if n as usize >= items.len() => 2, Some(_) => 25, None => 6 };
        (landed && (words && !again || still >= calm)).then_some(())
    }).ok_or(tr!("Chưa thấy tệp được đính kèm nên chưa gửi", "Not sent: the attachment didn't appear"))?;
    if gone { return Ok(()); }
    if let Some(a) = refused { return Err(format!("{}: {}", on.name(), a.chars().take(160).collect::<String>())); }
    // Lần dán đầu tới muộn thì mọi thứ bị đính kèm hai lần.
    if again && (words || room.files().is_none_or(|n| n as usize > items.len())) { return Err(trf!("Đã dán nhưng chưa gửi, xem lại {}", "Pasted but not sent. Check {}", on.name())); }
    let pasted = trf!("Bạn vừa gõ phím nên chưa gửi, xem lại {}", "Not sent: you were typing. Check {}", on.name());
    if typed() { return Err(pasted); }

    if !focus(room, to) { return Err(tr!("Đã dán, nhưng cửa sổ vừa đổi nên chưa gửi", "Pasted but not sent: the window changed").into()); }
    hands_off()?;
    if !room.safe(to) { return Err(tr!("Đã dán, nhưng cửa sổ vừa đổi nên chưa gửi", "Pasted but not sent: the window changed").into()); }
    if typed() { return Err(pasted); }
    keys(&[VK_RETURN]);
    // Vẫn còn nguyên trong ô thì nhấn lại, rồi bấm hẳn vào nút gửi. Đã gửi thì ô trống, nên không
    // bao giờ gửi hai lần.
    let (from, mut tries) = (Instant::now(), 0);
    until(12_000, || {
        if room.sent(words, start, &last) { return Some(()); }
        if tries < 2 && from.elapsed() > Duration::from_millis(2500 * (tries + 1)) && !typed() && room.landed(words, start) && focus(room, to) && !typed() {
            tries += 1;
            if tries == 1 || !room.press() { keys(&[VK_RETURN]); }
        }
        None
    }).ok_or(trf!("Đã nhấn gửi, hãy xem lại trên {}", "Send was pressed. Please check {}", on.name()))
}

impl Web {
    pub fn new(test: Option<String>) -> windows::core::Result<Self> {
        unsafe {
            let uia: IUIAutomation = CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)?;
            if let Ok(u) = uia.cast::<IUIAutomation2>() { let _ = (u.SetConnectionTimeout(2000), u.SetTransactionTimeout(3000)); }
            Ok(Self { uia, test, owner: shelf::owner()?, veil: RefCell::new(None), tab: RefCell::new(None), show: Cell::new(false), out: Cell::new(false), own: RefCell::default() })
        }
    }

    fn windows(&self) -> Vec<HWND> {
        apps::windows(&mut HashMap::new()).into_iter()
            .filter(|(h, id)| BROWSERS.iter().any(|b| id.exe.rsplit('\\').next() == Some(b)) && !is_zalo(*h, id, self.test.is_some())).map(|w| w.0).collect()
    }

    /// Tiêu đề trang có phải của Messenger không.
    fn titled(&self, s: &str) -> bool { s.to_lowercase().contains(if self.test.is_some() { "dw chat thu" } else { "messenger" }) }

    fn kind(&self, k: UIA_CONTROLTYPE_ID) -> windows::core::Result<IUIAutomationCondition> {
        unsafe { self.uia.CreatePropertyCondition(UIA_ControlTypePropertyId, &VARIANT::from(k.0)) }
    }

    /// Gốc của trang đang hiện và địa chỉ của nó. Tìm theo mã: trình duyệt còn có những khung rỗng
    /// cũng tự nhận là trang.
    fn doc(&self, h: HWND) -> Option<(IUIAutomationElement, String)> {
        unsafe {
            let c = self.uia.CreatePropertyCondition(UIA_AutomationIdPropertyId, &VARIANT::from(BSTR::from("RootWebArea"))).ok()?;
            let root = self.uia.ElementFromHandle(h).ok()?;
            let d = root.FindFirst(TreeScope_Descendants, &c).ok()?;
            let u = address(&d);
            if page(&u, self.test.as_deref()).is_none() && self.titled(&apps::title(h)) {
                // Trang phụ như thanh bên có thể đứng trước trang chính.
                let all = root.FindAll(TreeScope_Descendants, &c).ok()?;
                let hit = list(&all).map(|d| { let u = address(&d); (d, u) }).find(|(_, u)| page(u, self.test.as_deref()).is_some());
                if hit.is_some() { return hit; }
            }
            (!u.is_empty()).then_some((d, u))
        }
    }

    /// Các thẻ trên thanh thẻ của trình duyệt; không đi vào nội dung trang.
    fn tabs(&self, h: HWND) -> Vec<IUIAutomationElement> {
        let mut out = Vec::new();
        unsafe {
            let (Ok(root), Ok(all)) = (self.uia.ElementFromHandle(h), self.uia.CreateTrueCondition()) else { return out };
            let mut next = vec![root];
            for _ in 0..14 {
                let mut deeper = Vec::new();
                for e in next {
                    let Ok(kids) = e.FindAll(TreeScope_Children, &all) else { continue };
                    for k in list(&kids) {
                        match k.CurrentControlType() {
                            Ok(t) if t == UIA_TabItemControlTypeId => out.push(k),
                            Ok(t) if t == UIA_DocumentControlTypeId => {}
                            _ => deeper.push(k),
                        }
                    }
                }
                if !out.is_empty() || deeper.is_empty() || deeper.len() > 400 { break; }
                next = deeper;
            }
        }
        out
    }

    /// Tên của mọi thẻ trong cửa sổ này. `strip` giữ thanh thẻ để lần sau chỉ phải hỏi một câu.
    pub fn names(&self, h: HWND, strip: &mut Option<IUIAutomationElement>) -> Option<Vec<String>> {
        unsafe {
            if strip.is_none() { *strip = self.tabs(h).first().and_then(|t| self.uia.RawViewWalker().ok()?.GetParentElement(t).ok()); }
            let q = self.uia.CreateCacheRequest().ok()?;
            q.AddProperty(UIA_NamePropertyId).ok()?;
            let all = strip.as_ref()?.FindAllBuildCache(TreeScope_Children, &self.kind(UIA_TabItemControlTypeId).ok()?, &q);
            let v: Vec<String> = all.map(|a| list(&a).map(|t| t.CachedName().map(|n| n.to_string()).unwrap_or_default()).collect()).unwrap_or_default();
            if v.is_empty() { *strip = None; }
            (!v.is_empty()).then_some(v)
        }
    }

    /// Thẻ có thể là trang tin nhắn dù tiêu đề không ghi "Messenger": lúc có tin mới, trang nhấp
    /// nháy giữa "Sơn đã nhắn tin cho bạn" và "(1) Facebook".
    fn maybe(&self, name: &str) -> bool {
        let t = name.split(" - ").next().unwrap_or("").trim();
        let bare = t.strip_prefix('(').and_then(|r| r.split_once(')')).map_or(t, |c| c.1.trim()).to_lowercase();
        bare == if self.test.is_some() { "dw facebook" } else { "facebook" } || crate::mail::calling(t).is_some_and(|c| c.is_some())
    }

    /// Không có trang nào sẵn thì vẫn mở được cửa sổ riêng, miễn là trình duyệt đang chạy.
    fn ready(&self) -> bool { !self.windows().is_empty() }

    /// Trình duyệt để mở cửa sổ riêng: ưu tiên nơi đang mở Facebook.
    fn browser(&self) -> Option<String> {
        let all = self.windows();
        let ours = |n: &str| self.titled(n) || self.maybe(n) || n.to_lowercase().contains(if self.test.is_some() { "dw facebook" } else { "facebook" });
        let hit = all.iter().find(|h| ours(&apps::title(**h)))
            .or_else(|| all.iter().find(|h| self.tabs(**h).iter().any(|t| unsafe { t.CurrentName() }.is_ok_and(|n| ours(&n.to_string())))));
        hit.or(all.first()).map(|h| apps::exe(*h))
    }

    /// Vì sao không có trang tin nhắn nào để dùng.
    fn closed(&self) -> String {
        if self.windows().is_empty() { tr!("Hãy mở trình duyệt có đăng nhập Facebook", "Open the browser where you're signed in to Facebook").into() }
        else if self.out.get() { tr!("Hãy đăng nhập Facebook trong trình duyệt", "Sign in to Facebook in your browser").into() }
        else { tr!("Không mở được trang tin nhắn", "Couldn't open the messages page").into() }
    }

    /// Tìm trong nội dung đang hiện của các cửa sổ này. Trình duyệt chỉ bật phần trợ năng của
    /// trang sau khi được hỏi, nên lần đầu phải chờ.
    fn showing(&self, mut left: Vec<HWND>, ms: u64) -> Option<Tab> {
        until(ms, || {
            let mut hit = None;
            left.retain(|h| match self.doc(*h) {
                Some((doc, u)) => { if hit.is_none() && page(&u, self.test.as_deref()).is_some() { hit = Some(Tab { hwnd: *h, doc }); } false }
                None => true,
            });
            if left.is_empty() { Some(hit) } else { hit.map(Some) }
        }).flatten()
    }

    /// Trang Messenger để dùng. Cửa sổ người dùng đang nhìn thấy thì không đụng tới: làm nó biến
    /// mất rồi hiện lại, hay đổi sang người khác trước mắt họ, đều khó chịu. Khi đó dùng cửa sổ riêng.
    fn find(&self) -> Option<Tab> {
        let show = self.show.get();
        if !show {
            self.own.borrow_mut().take_if(|o| !o.alive());
            let own = self.own.borrow().as_ref().map(|o| o.0);
            if let Some(t) = own.and_then(|h| self.showing(vec![h], 3000)) { return Some(t); }
        }
        let (sure, rest): (Vec<HWND>, Vec<HWND>) = self.windows().into_iter().partition(|h| self.titled(&apps::title(*h)));
        let free = |v: &[HWND]| v.iter().copied().filter(|h| show || !seen(*h)).collect::<Vec<_>>();
        let (near, rest) = (free(&sure), free(&rest));
        if let Some(h) = near.iter().find(|h| unsafe { !IsIconic(**h).as_bool() }).or(near.first()) { self.borrow(*h); }
        if let Some(t) = self.showing(near, 3000) { return Some(t); }
        // Thẻ ghi rõ Messenger trước, rồi mới tới thẻ có thể là nó. Dùng ngầm thì chỉ lấy thẻ ghi rõ.
        for sure in [true, false].into_iter().take(1 + show as usize) {
            for h in &rest {
                let tabs = self.tabs(*h);
                let fits = |t: &&IUIAutomationElement| unsafe { t.CurrentName() }.is_ok_and(|n| { let n = n.to_string(); if sure { self.titled(&n) } else { !self.titled(&n) && self.maybe(&n) } });
                for t in tabs.iter().filter(fits).take(3) {
                    self.borrow(*h);
                    // Lần tìm trước trong cùng yêu cầu có thể đã chuyển sẵn sang thẻ này rồi.
                    let old = tabs.iter().find(|o| selected(o)).filter(|_| !selected(t)).cloned();
                    if old.is_some() && !select(t) { continue; }
                    let hit = self.showing(vec![*h], 3000);
                    if hit.is_some() { if old.is_some() { self.tab.replace(old); } return hit; }
                    if let Some(o) = old { select(&o); }
                }
            }
        }
        // Đang mở một cuộc trò chuyện thì tiêu đề có thể chỉ là tên người.
        if let Some(t) = self.showing(rest, if show { 1500 } else { 200 }) { return Some(t); }
        if show { return None; }
        if let Some(t) = self.browser().and_then(|b| self.private(&b)) { return Some(t); }
        // Đường cuối cùng: chính cửa sổ đang hiện.
        self.borrow(*sure.first()?);
        self.showing(sure, 3000)
    }

    /// Các tin chưa đọc, đọc trong cửa sổ riêng: không đụng tới thẻ hay cửa sổ nào của người dùng.
    fn peek(&self) -> Res<Vec<(String, String, Option<Icon>, Option<u32>)>> {
        self.own.borrow_mut().take_if(|o| !o.alive());
        let own = self.own.borrow().as_ref().map(|o| o.0);
        let h = match own { Some(h) => h, None => self.browser().and_then(|b| self.private(&b)).ok_or_else(|| self.closed())?.hwnd };
        // Danh sách hiện ra trước, dấu chưa đọc có thể tới sau một nhịp.
        let v = until(1500, || self.unread(h).filter(|v| !v.is_empty())).unwrap_or_default();
        Ok(v.into_iter().map(|(p, t, f, r)| (p.name, t, f, r)).collect())
    }

    /// Mở trang tin nhắn trong cửa sổ riêng. Trang soạn tin mới không tự mở cuộc trò chuyện nào, nên
    /// không làm ai thấy "Đã xem" ngoài người được gửi.
    fn private(&self, browser: &str) -> Option<Tab> {
        self.veil.take();
        let url = match &self.test { Some(t) => format!("http://{t}/messages/new/"), None => "https://www.facebook.com/messages/new/".into() };
        let test = self.test.as_deref();
        // Khi chạy thử phải có hồ sơ riêng, nếu không trang giả sẽ mở trong trình duyệt thật.
        let profile = match &self.test { Some(_) => Some(std::env::var("DW_CHAT_PROFILE").ok()?), None => None };
        let own = Own::open(browser, &url, profile.as_deref(), |h| match self.doc(h) {
            Some((doc, u)) if page(&u, test).is_some() => Some(self.rows(&Tab { hwnd: h, doc }).is_ok_and(|r| !r.is_empty())),
            // Chưa đăng nhập thì chờ thêm cũng vô ích.
            Some((_, u)) if u.contains("facebook.com/login") => { self.out.set(true); None }
            _ => Some(false),
        })?;
        self.out.set(false);
        let hwnd = own.0;
        self.own.replace(Some(own));
        self.doc(hwnd).map(|(doc, _)| Tab { hwnd, doc })
    }

    fn links(&self, t: &Tab) -> Vec<(String, IUIAutomationElement)> {
        unsafe {
            let Ok(c) = self.kind(UIA_HyperlinkControlTypeId) else { return Vec::new() };
            let Ok(q) = self.uia.CreateCacheRequest() else { return Vec::new() };
            let _ = q.AddProperty(UIA_ValueValuePropertyId);
            let Ok(all) = t.doc.FindAllBuildCache(TreeScope_Descendants, &c, &q) else { return Vec::new() };
            list(&all).filter_map(|e| {
                let u = e.GetCachedPropertyValue(UIA_ValueValuePropertyId).ok().and_then(|v| BSTR::try_from(&v).ok())?.to_string();
                Some((thread(&u, self.test.as_deref())?, e))
            }).collect()
        }
    }

    fn people(&self) -> Res<(Vec<Person>, Vec<Option<Icon>>)> {
        let t = self.find().ok_or_else(|| self.closed())?;
        let rows = until(4000, || self.rows(&t).ok().filter(|v| !v.is_empty())).ok_or(tr!("Không thấy cuộc trò chuyện nào trên trang", "No chats found on the page"))?;
        let faces = self.faces(t.hwnd, &rows.iter().map(|r| r.pic).collect::<Vec<_>>());
        Ok((rows.into_iter().map(|r| r.who).collect(), faces))
    }

    /// Các dòng trong danh sách trò chuyện.
    fn rows(&self, t: &Tab) -> Res<Vec<Row>> {
        // Trình duyệt giấu các đoạn chữ con của liên kết khỏi cây thường, chỉ còn ở cây đầy đủ.
        let (text, raw) = unsafe {
            self.kind(UIA_TextControlTypeId).and_then(|t| {
                let q = self.uia.CreateCacheRequest()?;
                q.AddProperty(UIA_NamePropertyId)?;
                q.AddProperty(UIA_BoundingRectanglePropertyId)?;
                q.SetTreeFilter(&self.uia.RawViewCondition()?)?;
                Ok((t, q))
            }).map_err(|e| e.message())?
        };
        let mut v: Vec<Row> = Vec::new();
        for (id, e) in self.links(t) {
            if v.len() >= MAX_PEOPLE { break; }
            if v.iter().any(|r| r.who.id == id) { continue; }
            let Ok(words) = (unsafe { e.FindAllBuildCache(TreeScope_Descendants, &text, &raw) }) else { continue };
            let words: Vec<(String, RECT)> = list(&words).filter_map(|w| unsafe { Some((tidy(&w.CachedName().ok()?.to_string()), w.CachedBoundingRectangle().ok()?)) }).collect();
            let Some(n) = words.iter().position(|w| is_name(&w.0)) else { continue };
            let all: Vec<&str> = words.iter().map(|w| w.0.as_str()).collect();
            // Ảnh nằm giữa mép trái của dòng và chữ đầu tiên, cách mỗi bên một khoảng nhỏ.
            let pic = unsafe { e.CurrentBoundingRectangle() }.ok().and_then(|r| beside(&r, words[n].1.left));
            v.push(Row { who: Person { id, name: words[n].0.clone(), twin: false }, unread: all.iter().any(|s| is_unread(s)), age: age(&all[n + 1..]), text: preview(&all[n + 1..]), pic });
        }
        Ok(v)
    }

    /// Ô soạn tin: ô nhập nằm thấp nhất trong trang, phía dưới nửa trang.
    fn composer(&self, t: &Tab) -> Option<(IUIAutomationElement, RECT)> {
        unsafe {
            let page = t.doc.CurrentBoundingRectangle().ok()?;
            let all = t.doc.FindAll(TreeScope_Descendants, &self.kind(UIA_EditControlTypeId).ok()?).ok()?;
            list(&all).filter_map(|e| { let r = e.CurrentBoundingRectangle().ok()?; Some((e, r)) })
                .filter(|(e, r)| r.bottom > r.top && r.top > (page.top + page.bottom) / 2 && e.CurrentIsKeyboardFocusable().is_ok_and(|b| b.as_bool()))
                .max_by_key(|(_, r)| r.top)
        }
    }

    /// Khung chat chứa ô soạn tin: phần lớn nhất bao quanh nó mà chưa chạm tới danh sách trò chuyện
    /// ở mép trái trang.
    fn pane(&self, t: &Tab, c: &IUIAutomationElement) -> Option<(IUIAutomationElement, RECT)> {
        unsafe {
            let page = t.doc.CurrentBoundingRectangle().ok()?;
            let walk = self.uia.ControlViewWalker().ok()?;
            let (mut at, mut best) = (c.clone(), None);
            for _ in 0..40 {
                at = walk.GetParentElement(&at).ok()?;
                let r = at.CurrentBoundingRectangle().ok()?;
                if r.left <= page.left + (page.right - page.left) / 50 { break; }
                if (r.bottom - r.top) * 5 >= (page.bottom - page.top) * 3 { best = Some((at.clone(), r)); }
            }
            best
        }
    }

    /// Đầu khung chat có ghi đúng tên người đã chọn không. Ô soạn tin hẹp lại khi cửa sổ nhỏ hoặc có
    /// bảng thông tin bên phải, nên phải so với cả khung chat chứ không phải với ô.
    fn headed(&self, t: &Tab, name: &str, c: &IUIAutomationElement, below: &RECT) -> bool {
        unsafe {
            let Ok(q) = self.uia.CreatePropertyCondition(UIA_NamePropertyId, &VARIANT::from(BSTR::from(name))) else { return false };
            let slack = (below.right - below.left) / 3;
            let (root, area) = match self.pane(t, c) {
                Some((e, r)) => (e, RECT { bottom: below.top.min(r.top + (r.bottom - r.top) / 4), ..r }),
                None => (t.doc.clone(), RECT { left: below.left - slack, top: i32::MIN, right: below.right, bottom: below.top }),
            };
            let Ok(all) = root.FindAll(TreeScope_Descendants, &q) else { return false };
            let ok = list(&all).any(|e| e.CurrentBoundingRectangle().is_ok_and(|r| r.right > r.left && r.bottom <= area.bottom && r.top >= area.top && r.left >= area.left && r.left < area.right));
            ok
        }
    }

    /// Phần chân khung chat chứa ô soạn tin, nơi ảnh đính kèm hiện ra.
    fn foot(&self, t: &Tab, c: &IUIAutomationElement) -> Option<IUIAutomationElement> {
        unsafe {
            let page = t.doc.CurrentBoundingRectangle().ok()?;
            let walk = self.uia.ControlViewWalker().ok()?;
            let mut at = c.clone();
            for _ in 0..12 {
                let Ok(up) = walk.GetParentElement(&at) else { break };
                let Ok(r) = up.CurrentBoundingRectangle() else { break };
                if (r.bottom - r.top) * 5 > (page.bottom - page.top) * 2 { break; }
                at = up;
            }
            Some(at)
        }
    }

    /// Số tệp đang chờ gửi: những nút và mục nằm phía trên dòng gõ chữ. Không đếm cả khung, vì có
    /// tệp thì Messenger lại giấu bớt các nút cạnh ô.
    fn attached(&self, t: &Tab) -> (i32, i32) {
        let Some((c, line)) = self.composer(t) else { return (0, 0) };
        let Some(foot) = self.foot(t, &c) else { return (0, 0) };
        let above = |k| unsafe {
            self.kind(k).and_then(|c| foot.FindAll(TreeScope_Descendants, &c))
                .map_or(0, |a| list(&a).filter(|e| e.CurrentBoundingRectangle().is_ok_and(|r| r.right > r.left && r.top + r.bottom < line.top * 2)).count() as i32)
        };
        (above(UIA_ButtonControlTypeId) + above(UIA_ImageControlTypeId), above(UIA_ListItemControlTypeId))
    }

    /// Nút gửi: nút ngoài cùng bên phải, cùng dòng với ô gõ.
    fn send_button(&self, t: &Tab) -> Option<(IUIAutomationElement, String)> {
        let (c, line) = self.composer(t)?;
        let foot = self.foot(t, &c)?;
        unsafe {
            let all = foot.FindAll(TreeScope_Descendants, &self.kind(UIA_ButtonControlTypeId).ok()?).ok()?;
            let (e, _) = list(&all).filter_map(|e| { let r = e.CurrentBoundingRectangle().ok()?; Some((e, r)) })
                .filter(|(_, r)| r.left >= line.right && r.bottom > line.top && r.right > r.left).max_by_key(|(_, r)| r.right)?;
            let n = e.CurrentName().ok()?.to_string();
            Some((e, n))
        }
    }

    /// Dùng ngầm cửa sổ này tới hết yêu cầu.
    fn borrow(&self, h: HWND) {
        if self.show.get() { return self.front(h); }
        if own::is(h) { return; }
        let mut v = self.veil.borrow_mut();
        if v.as_ref().is_none_or(|v| v.hwnd != h) { *v = Some(Veil::new(h)); }
    }
    fn front(&self, h: HWND) {
        unsafe {
            if IsIconic(h).as_bool() { let _ = ShowWindow(h, SW_RESTORE); }
            let _ = SetForegroundWindow(h);
        }
        until(1000, || (unsafe { GetForegroundWindow() } == h).then_some(()));
    }
    /// Trả mọi thứ về như trước yêu cầu.
    fn settle(&self) {
        let old = self.tab.take();
        if let Some(t) = old.filter(|_| !self.show.replace(false)) { select(&t); }
        self.show.set(false);
        self.veil.take();
    }

    /// Tìm mã của người chỉ biết tên. Trùng tên thì thôi.
    fn known(&self, on: Site, to: &Person) -> Res<Person> {
        if to.id != UNKNOWN || on == Site::Zalo { return Ok(to.clone()); }
        let t = self.find().ok_or_else(|| self.closed())?;
        let all = until(4000, || self.rows(&t).ok().filter(|v| !v.is_empty())).ok_or(tr!("Không thấy cuộc trò chuyện nào trên trang", "No chats found on the page"))?;
        pick(all, &to.name)
    }

    fn open(&self, on: Site, to: &Person) -> Res<()> {
        self.show.set(true);
        match on {
            Site::Messenger => {
                let tab = self.find().ok_or_else(|| self.closed())?;
                self.front(tab.hwnd);
                let to = self.known(on, to)?;
                Messenger { web: self, tab, like: None, moved: None }.enter(&to)
            }
            Site::Zalo => self.zalo()?.enter(to),
        }
    }

    fn send(&self, on: Site, to: &Person, items: Vec<Item>) -> Res<()> {
        let before = unsafe { GetForegroundWindow() };
        let (hwnd, r) = match on {
            Site::Messenger => {
                let tab = self.find().ok_or_else(|| self.closed())?;
                self.borrow(tab.hwnd);
                (tab.hwnd, deliver(&mut Messenger { web: self, tab, like: None, moved: None }, on, self.owner, to, &items))
            }
            Site::Zalo => { let mut z = self.zalo()?; (z.hwnd, deliver(&mut z, on, self.owner, to, &items)) }
        };
        // Trả bàn phím về cửa sổ cũ, trừ khi người dùng đã tự chuyển đi nơi khác.
        unsafe {
            if before != hwnd && GetForegroundWindow() == hwnd { own::focus_back(before); }
        }
        let left = || until(400, || (unsafe { GetForegroundWindow() } != hwnd || before == hwnd).then_some(())).is_some();
        // Cửa sổ cũ không còn thì nhường cho cửa sổ kế tiếp hoặc màn hình nền: cửa sổ mượn mà còn giữ
        // bàn phím thì sẽ bị hiện ra trước mặt người dùng.
        if !left() {
            let next = apps::windows(&mut HashMap::new()).into_iter().map(|w| w.0).find(|w| *w != hwnd && !borrowed(*w) && unsafe { !IsIconic(*w).as_bool() });
            unsafe { own::focus_back(next.unwrap_or_else(|| GetShellWindow())); }
            left();
        }
        r
    }

    fn part(&self, root: &IUIAutomationElement, id: &str) -> Option<IUIAutomationElement> { part(&self.uia, root, id) }

    /// Ảnh của từng vùng màn hình trong một cửa sổ. Ảnh chưa vẽ xong thì chờ một chút.
    fn faces(&self, h: HWND, at: &[Option<RECT>]) -> Vec<Option<Icon>> {
        let mut out: Vec<Option<Icon>> = at.iter().map(|_| None).collect();
        until(700, || {
            let s = face::shot(h)?;
            for (o, r) in out.iter_mut().zip(at) { if o.is_none() { *o = r.as_ref().and_then(|r| s.cut(r)); } }
            // Vài dòng cuối có thể nằm ngoài cửa sổ, nên không đợi đủ hết.
            (out.iter().filter(|o| o.is_some()).count() * 2 >= out.len()).then_some(())
        });
        out
    }

    /// Trang tin nhắn đang hiện trong cửa sổ này: những dòng chưa đọc, gồm người, chữ và chỗ có ảnh.
    /// None nếu cửa sổ đang hiện trang khác.
    pub fn unread(&self, h: HWND) -> Option<Vec<(Person, String, Option<Icon>, Option<u32>)>> {
        let (doc, u) = self.doc(h)?;
        page(&u, self.test.as_deref())?;
        let t = Tab { hwnd: h, doc };
        let v: Vec<Row> = self.rows(&t).ok()?.into_iter().filter(|r| r.unread).take(5).collect();
        let faces = if v.is_empty() { Vec::new() } else { self.faces(h, &v.iter().map(|r| r.pic).collect::<Vec<_>>()) };
        Some(v.into_iter().zip(faces).map(|(r, f)| (r.who, r.text, f, r.age)).collect())
    }

    /// Trang còn tin chưa gửi xong không.
    fn sending(&self, h: HWND) -> bool {
        unsafe {
            let (Some((doc, _)), Ok(q), Ok(c)) = (self.doc(h), self.uia.CreateCacheRequest(), self.kind(UIA_TextControlTypeId)) else { return false };
            let raw = self.uia.RawViewCondition().and_then(|r| q.SetTreeFilter(&r)).and_then(|_| q.AddProperty(UIA_NamePropertyId));
            let Ok(all) = raw.and_then(|_| doc.FindAllBuildCache(TreeScope_Descendants, &c, &q)) else { return false };
            let busy = list(&all).any(|e| e.CachedName().is_ok_and(|n| is_sending(&n.to_string())));
            busy
        }
    }

    /// Cửa sổ này có đang hiện trang tin nhắn không.
    pub fn inbox(&self, h: HWND) -> bool { self.doc(h).is_some_and(|(_, u)| page(&u, self.test.as_deref()).is_some()) }

    fn zalo(&self) -> Res<Zalo<'_>> {
        let hwnd = zalo_window(self.test.is_some()).ok_or(tr!("Zalo chưa mở", "Zalo isn't open"))?;
        self.borrow(hwnd);
        let found = until(4000, || unsafe {
            let c = self.uia.CreatePropertyCondition(UIA_AutomationIdPropertyId, &VARIANT::from(BSTR::from("RootWebArea"))).ok()?;
            let doc = self.uia.ElementFromHandle(hwnd).ok()?.FindFirst(TreeScope_Descendants, &c).ok()?;
            let z = Zalo { web: self, hwnd, doc };
            (!z.rows().is_empty()).then_some(z)
        });
        found.ok_or(tr!("Không thấy danh sách trò chuyện trong Zalo", "Couldn't find the chat list in Zalo").into())
    }

    fn callers(&self) -> Res<(Vec<Person>, Vec<Option<Icon>>)> {
        let z = self.zalo()?;
        let rows = z.rows();
        let at: Vec<Option<RECT>> = rows.iter().take(MAX_PEOPLE).map(|r| {
            let box_of = |e: &IUIAutomationElement| unsafe { e.CachedBoundingRectangle() }.ok();
            // Khung ngoài rộng hơn ảnh, nên ưu tiên khung ôm sát.
            let mut pics = below(&r.1, 4, &|e| has_class(e, "zavatar-container"));
            pics.extend(below(&r.1, 4, &|e| class_like(e, "avatar")));
            pics.iter().filter_map(box_of).find(|r| r.right - r.left >= 28 && r.bottom - r.top >= 28)
        }).collect();
        let faces = self.faces(z.hwnd, &at);
        Ok((rows.iter().take(MAX_PEOPLE).map(|(n, _)| Person { id: n.clone(), name: n.clone(), twin: rows.iter().filter(|m| m.0 == *n).count() > 1 }).collect(), faces))
    }
}

struct Messenger<'a> { web: &'a Web, tab: Tab,
    /// Tên của nút gửi lúc ô còn trống: khi đó nó là nút gửi lượt thích.
    like: Option<String>,
    /// Mã mà trang tự đổi sang khi mở đúng dòng của người này: có cuộc trò chuyện mang hai mã.
    moved: Option<String> }

impl Messenger<'_> {
    fn at(&self) -> Option<String> { thread(&address(&self.tab.doc), self.web.test.as_deref()) }
    fn here(&self, to: &Person) -> bool { self.at().as_ref() == Some(self.moved.as_ref().unwrap_or(&to.id)) }

    /// Bấm vào dòng của người này rồi chờ trang chuyển sang.
    fn turn_to(&mut self, to: &Person) -> Res<()> {
        let (w, old, fail) = (self.web, self.at(), tr!("Không mở được cuộc trò chuyện", "Couldn't open the chat"));
        let press = || {
            let link = w.links(&self.tab).into_iter().find(|(id, _)| *id == to.id).ok_or(tr!("Không còn thấy người này trong danh sách", "This person is no longer in the list"))?.1;
            if invoke(&link) { Ok(()) } else { Err(fail.to_string()) }
        };
        press()?;
        let (from, mut times, mut other) = (Instant::now(), 1, None::<(String, Instant)>);
        let moved = until(9000, || {
            let now = self.at();
            if now.as_ref() == Some(&to.id) { return Some(None); }
            match now.filter(|n| old.as_ref() != Some(n)) {
                // Tên ở đầu khung chat vẫn được đối chiếu sau đó, nên chỉ cần tên này là duy nhất.
                Some(n) => match &other {
                    Some((o, since)) if *o == n => if since.elapsed() > Duration::from_millis(800) { return Some(Some(n)); },
                    _ => other = Some((n, Instant::now())),
                },
                // Trang vừa mở có thể chưa kịp nhận lần bấm đầu.
                None if times < 3 && from.elapsed() > Duration::from_millis(2500 * times) => { times += 1; let _ = press(); }
                None => {}
            }
            None
        }).ok_or(fail)?;
        if moved.is_some() && w.rows(&self.tab)?.iter().filter(|r| r.who.name == to.name).count() != 1 {
            return Err(tr!("Không chắc đúng người nên chưa gửi", "Not sent: not sure it's the right person").into());
        }
        self.moved = moved;
        Ok(())
    }
}

impl Room for Messenger<'_> {
    fn hwnd(&self) -> HWND { self.tab.hwnd }
    fn enter(&mut self, to: &Person) -> Res<()> {
        if !self.here(to) { self.turn_to(to)?; }
        let (w, t) = (self.web, &self.tab);
        // Địa chỉ có thể đổi trước nội dung: chờ tên ở đầu khung chat khớp mới làm tiếp.
        let c = until(6000, || w.composer(t).filter(|(c, r)| w.headed(t, &to.name, c, r))).ok_or(tr!("Không chắc đúng người nên chưa gửi", "Not sent: not sure it's the right person"))?.0;
        if w.foot(t, &c).is_none() { return Err(tr!("Không thấy khung soạn tin", "Couldn't find the message box").into()); }
        self.like = w.send_button(t).map(|b| b.1);
        Ok(())
    }
    fn safe(&self, to: &Person) -> bool {
        unsafe {
            if GetForegroundWindow() != self.tab.hwnd || !self.here(to) { return false; }
            let (Some((c, _)), Ok(f)) = (self.web.composer(&self.tab), self.web.uia.GetFocusedElement()) else { return false };
            self.web.uia.CompareElements(&c, &f).is_ok_and(|b| b.as_bool())
        }
    }
    fn aim(&self) { if let Some((c, _)) = self.web.composer(&self.tab) { unsafe { let _ = c.SetFocus(); } } }
    fn empty(&self) -> bool { self.web.composer(&self.tab).is_some_and(|(c, _)| blank(&written(&c))) }
    fn load(&self) -> i32 { self.web.attached(&self.tab).0 }
    fn files(&self) -> Option<i32> { Some(self.web.attached(&self.tab).1).filter(|n| *n > 0) }
    fn alert(&self) -> Option<String> {
        let w = self.web;
        unsafe {
            let q = w.uia.CreateCacheRequest().ok()?;
            for p in [UIA_NamePropertyId, UIA_ControlTypePropertyId] { q.AddProperty(p).ok()?; }
            q.SetTreeFilter(&w.uia.RawViewCondition().ok()?).ok()?;
            q.SetTreeScope(TreeScope_Subtree).ok()?;
            let c = w.uia.CreatePropertyCondition(UIA_AriaRolePropertyId, &VARIANT::from(BSTR::from("alert"))).ok()?;
            let all = self.tab.doc.FindAllBuildCache(TreeScope_Descendants, &c, &q).ok()?;
            // Khung báo lỗi có tiêu đề và nội dung; khung chỉ có một dòng là "Đang tải".
            let said = list(&all).find_map(|e| {
                let t: Vec<String> = below(&e, 25, &|k| k.CachedControlType().is_ok_and(|t| t == UIA_TextControlTypeId)).iter()
                    .map(|k| tidy(&k.CachedName().map(|n| n.to_string()).unwrap_or_default())).filter(|s| !blank(s)).collect();
                (t.len() > 1).then(|| t.into_iter().filter(|s| !s.ends_with(':')).collect::<Vec<_>>().join(" "))
            });
            said
        }
    }
    fn press(&self) -> bool { self.web.send_button(&self.tab).is_some_and(|(b, n)| self.like.as_ref().is_some_and(|l| *l != n) && invoke(&b)) }
    fn mine(&self) -> Option<String> { None }
    fn landed(&self, words: bool, start: i32) -> bool { if words { !self.empty() } else { self.load() > start } }
    fn sent(&self, words: bool, start: i32, _: &Option<String>) -> bool { self.empty() && (words || self.load() <= start) }
}

struct Zalo<'a> { web: &'a Web, hwnd: HWND, doc: IUIAutomationElement }

impl Zalo<'_> {
    /// Tên và nút của từng dòng đang có trong danh sách trò chuyện.
    fn rows(&self) -> Vec<(String, IUIAutomationElement)> {
        let Some(l) = self.web.part(&self.doc, "conversationList") else { return Vec::new() };
        below(&l, 5, &|e| has_class(e, "conv-item")).into_iter().filter_map(|item| {
            let label = below(&item, 1, &|e| has_class(e, "truncate") && !has_class(e, "conv-item-body__main")).into_iter().next()?;
            Some((tidy(&words(&label)), item)).filter(|r| !r.0.is_empty())
        }).collect()
    }

    /// Tên ở đầu khung chat, bỏ dòng trạng thái và nhãn phía dưới.
    fn title(&self) -> String {
        let Some(t) = self.web.part(&self.doc, "header").and_then(|h| below(&h, 4, &|e| has_class(e, "threadChat__title")).into_iter().next()) else { return String::new() };
        tidy(&kids(&t).iter().take_while(|k| !has_class(k, "subtitle")).map(words).collect::<String>())
    }
}

impl Room for Zalo<'_> {
    fn hwnd(&self) -> HWND { self.hwnd }
    fn enter(&mut self, to: &Person) -> Res<()> {
        let mut same: Vec<_> = self.rows().into_iter().filter(|r| r.0 == to.name).collect();
        if same.len() > 1 { return Err(tr!("Có người trùng tên nên chưa gửi", "Not sent: several people share this name").into()); }
        let row = same.pop().ok_or(tr!("Không còn thấy người này trong danh sách", "This person is no longer in the list"))?.1;
        if self.title() != to.name {
            if !invoke(&row) { return Err(tr!("Không mở được cuộc trò chuyện", "Couldn't open the chat").into()); }
            until(6000, || (self.title() == to.name).then_some(())).ok_or(tr!("Không chắc đúng người nên chưa gửi", "Not sent: not sure it's the right person"))?;
            // Đợi phần còn lại của khung chat đổi theo, rồi kiểm tra lại.
            std::thread::sleep(Duration::from_millis(400));
        }
        until(3000, || self.web.part(&self.doc, "richInput")).ok_or(tr!("Không thấy khung soạn tin", "Couldn't find the message box"))?;
        if self.title() == to.name { Ok(()) } else { Err(tr!("Không chắc đúng người nên chưa gửi", "Not sent: not sure it's the right person").into()) }
    }
    fn safe(&self, to: &Person) -> bool {
        unsafe {
            if GetForegroundWindow() != self.hwnd || self.title() != to.name { return false; }
            let (Ok(mut at), Ok(walk)) = (self.web.uia.GetFocusedElement(), self.web.uia.RawViewWalker()) else { return false };
            for _ in 0..8 {
                if at.CurrentAutomationId().is_ok_and(|i| i.to_string() == "richInput") { return true; }
                let Ok(up) = walk.GetParentElement(&at) else { return false };
                at = up;
            }
            false
        }
    }
    fn aim(&self) { if let Some(i) = self.web.part(&self.doc, "richInput") { unsafe { let _ = i.SetFocus(); } } }
    fn empty(&self) -> bool { self.web.part(&self.doc, "richInput").is_some_and(|i| has_class(&i, "empty")) }
    fn load(&self) -> i32 { self.web.part(&self.doc, "chat-box-input-container-id").map_or(0, |b| below(&b, 30, &|_| true).len() as i32) }
    fn mine(&self) -> Option<String> {
        let Some(v) = self.web.part(&self.doc, "messageViewScroll") else { return Some(String::new()) };
        let all = below(&v, 12, &|e| has_class(e, "me") && ident(e).starts_with("message-frame_"));
        Some(all.last().map(ident).unwrap_or_default())
    }
    fn landed(&self, words: bool, start: i32) -> bool { !self.empty() || (!words && self.load() > start) }
    /// Chỉ báo đã gửi khi thấy tin mới của mình.
    fn sent(&self, _: bool, _: i32, last: &Option<String>) -> bool { self.empty() && self.mine() != *last }
}

/// Phần tử có mã này, kèm sẵn cả cây con. Tìm trong cây đầy đủ vì nhiều vùng bị giấu khỏi cây thường.
pub fn part(uia: &IUIAutomation, root: &IUIAutomationElement, id: &str) -> Option<IUIAutomationElement> {
    unsafe {
        let q = uia.CreateCacheRequest().ok()?;
        for p in [UIA_NamePropertyId, UIA_ClassNamePropertyId, UIA_ControlTypePropertyId, UIA_AutomationIdPropertyId, UIA_BoundingRectanglePropertyId] { q.AddProperty(p).ok()?; }
        q.SetTreeFilter(&uia.RawViewCondition().ok()?).ok()?;
        q.SetTreeScope(TreeScope_Subtree).ok()?;
        let c = uia.CreatePropertyCondition(UIA_AutomationIdPropertyId, &VARIANT::from(BSTR::from(id))).ok()?;
        root.FindFirstBuildCache(TreeScope_Descendants, &c, &q).ok()
    }
}

fn kids(e: &IUIAutomationElement) -> Vec<IUIAutomationElement> { unsafe { e.GetCachedChildren() }.map(|a| list(&a).collect()).unwrap_or_default() }
pub fn ident(e: &IUIAutomationElement) -> String { unsafe { e.CachedAutomationId() }.map(|s| s.to_string()).unwrap_or_default() }
fn class_like(e: &IUIAutomationElement, c: &str) -> bool { unsafe { e.CachedClassName() }.is_ok_and(|s| s.to_string().contains(c)) }
fn has_class(e: &IUIAutomationElement, c: &str) -> bool { unsafe { e.CachedClassName() }.is_ok_and(|s| s.to_string().split_whitespace().any(|k| k == c)) }

/// Các phần tử thoả điều kiện, sâu tối đa `depth` tầng, theo thứ tự trên màn hình.
pub fn below(e: &IUIAutomationElement, depth: usize, want: &dyn Fn(&IUIAutomationElement) -> bool) -> Vec<IUIAutomationElement> {
    if depth == 0 { return Vec::new(); }
    kids(e).into_iter().flat_map(|k| {
        let inner = below(&k, depth - 1, want);
        let hit = want(&k);
        hit.then_some(k).into_iter().chain(inner).collect::<Vec<_>>()
    }).collect()
}

/// Chữ trong một nhánh, ghép theo thứ tự.
pub fn words(e: &IUIAutomationElement) -> String {
    // Có khung tự nhận là chữ nhưng để trống, chữ thật nằm bên trong.
    if unsafe { e.CachedControlType() }.is_ok_and(|t| t == UIA_TextControlTypeId) {
        let own = unsafe { e.CachedName() }.map(|n| n.to_string()).unwrap_or_default();
        if !own.is_empty() { return own; }
    }
    kids(e).iter().map(words).collect()
}

/// Bỏ các ký tự biểu tượng của phông chữ riêng (khoá, nhóm...) nằm lẫn trong tên.
pub fn tidy(s: &str) -> String { s.chars().filter(|c| !('\u{E000}'..='\u{F8FF}').contains(c)).collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ") }

fn invoke(e: &IUIAutomationElement) -> bool {
    unsafe { e.GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId).and_then(|p| p.Invoke()).is_ok() }
}

fn list(a: &IUIAutomationElementArray) -> impl Iterator<Item = IUIAutomationElement> + '_ {
    unsafe { (0..a.Length().unwrap_or(0)).filter_map(|i| a.GetElement(i).ok()) }
}

fn address(d: &IUIAutomationElement) -> String {
    unsafe { d.GetCurrentPropertyValue(UIA_ValueValuePropertyId).ok().and_then(|v| BSTR::try_from(&v).ok()).map(|b| b.to_string()).unwrap_or_default() }
}

/// Chữ đang có trong ô soạn tin. Ô trống thì trình duyệt trả về nhãn của ô, nên bỏ nhãn đi.
fn written(c: &IUIAutomationElement) -> String {
    let v = address(c);
    if !blank(&v) { return v; }
    unsafe {
        let label = c.CurrentName().map(|n| n.to_string()).unwrap_or_default();
        let t = c.GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId).and_then(|p| p.DocumentRange()?.GetText(400));
        t.map(|t| t.to_string()).ok().filter(|t| *t != label).unwrap_or_default()
    }
}

fn selected(t: &IUIAutomationElement) -> bool {
    unsafe { t.GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(UIA_SelectionItemPatternId).and_then(|p| p.CurrentIsSelected()).is_ok_and(|b| b.as_bool()) }
}
fn select(t: &IUIAutomationElement) -> bool {
    unsafe { t.GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(UIA_SelectionItemPatternId).and_then(|p| p.Select()).is_ok() }
}

/// Chờ người dùng nhả các phím bổ trợ và chuột, để phím mình gửi không bị ghép với phím họ đang giữ.
fn hands_off() -> Res<()> {
    until(3000, || [VK_CONTROL, VK_SHIFT, VK_MENU, VK_LWIN, VK_RWIN, VK_LBUTTON].iter().all(|k| unsafe { GetAsyncKeyState(k.0 as i32) } >= 0).then_some(()))
        .ok_or(tr!("Đang có phím được giữ nên chưa gửi", "Not sent: a key is being held down").into())
}

/// Đánh dấu phím do chính mình nhấn, để phân biệt với phím của người dùng.
const OURS: usize = 0x4457_4b59;
static STRAY: AtomicU64 = AtomicU64::new(0);
static TARGET: AtomicUsize = AtomicUsize::new(0);

/// Đếm số lần người dùng gõ phím vào cửa sổ đang mượn. Chỉ đếm, không xem là phím gì, và chỉ
/// nghe trong lúc gửi.
struct Ears(u32);

impl Ears {
    fn new(target: HWND) -> Res<Self> {
        unsafe extern "system" fn heard(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
            if code >= 0 && matches!(w.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN) && (*(l.0 as *const KBDLLHOOKSTRUCT)).dwExtraInfo != OURS
                && GetForegroundWindow().0 as usize == TARGET.load(Ordering::Relaxed) {
                STRAY.fetch_add(1, Ordering::Relaxed);
            }
            CallNextHookEx(None, code, w, l)
        }
        STRAY.store(0, Ordering::Relaxed);
        TARGET.store(target.0 as usize, Ordering::Relaxed);
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || unsafe {
            let hook = SetWindowsHookExW(WH_KEYBOARD_LL, Some(heard), None, 0);
            let _ = tx.send(hook.is_ok().then(|| windows::Win32::System::Threading::GetCurrentThreadId()));
            let Ok(hook) = hook else { return };
            let mut m = MSG::default();
            while GetMessageW(&mut m, None, 0, 0).0 > 0 {}
            let _ = UnhookWindowsHookEx(hook);
        });
        rx.recv().ok().flatten().map(Self).ok_or(tr!("Không theo dõi được bàn phím nên chưa gửi", "Not sent: couldn't watch the keyboard").into())
    }
}
impl Drop for Ears { fn drop(&mut self) { unsafe { let _ = PostThreadMessageW(self.0, WM_QUIT, WPARAM(0), LPARAM(0)); } } }

fn typed() -> bool { STRAY.load(Ordering::Relaxed) > 0 }

fn keys(k: &[VIRTUAL_KEY]) {
    let key = |vk: &VIRTUAL_KEY, up| INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT {
        wVk: *vk, wScan: unsafe { MapVirtualKeyW(vk.0 as u32, MAPVK_VK_TO_VSC) } as u16, dwFlags: if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) }, dwExtraInfo: OURS, ..Default::default() } } };
    let all: Vec<INPUT> = k.iter().map(|k| key(k, false)).chain(k.iter().rev().map(|k| key(k, true))).collect();
    unsafe { SendInput(&all, std::mem::size_of::<INPUT>() as i32); }
}

/// Lúc bắt đầu yêu cầu đang làm (mili giây), 0 là đang rảnh.
static BUSY: AtomicU64 = AtomicU64::new(0);

/// Phần chạy trong tiến trình phụ.
pub fn serve(test: Option<String>) {
    let begun = Instant::now();
    unsafe { let _ = CoInitializeEx(None, COINIT_MULTITHREADED); }
    // Trình duyệt treo thì đừng treo theo: đảo sẽ thấy tiến trình này dừng và báo lại.
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_secs(1));
        let b = BUSY.load(Ordering::Relaxed);
        if b > 0 && begun.elapsed().as_millis() as u64 > b + 70_000 { unveil_all(); std::process::exit(3); }
    });
    let web = Web::new(test);
    // Vừa gửi xong thì trang còn cần một lúc để chuyển tin đi, chưa được đóng ngay.
    let mut calm = Instant::now();
    let mut out = BufWriter::new(std::io::stdout().lock());
    for l in std::io::stdin().lines().map_while(|l| l.ok()) {
        BUSY.store(begun.elapsed().as_millis() as u64 + 1, Ordering::Relaxed);
        let mut p = l.split('\t');
        let g = match (&web, p.next()) {
            (Err(_), _) => Got::Failed(tr!("Windows không cho đọc trình duyệt", "Windows won't allow reading the browser").into()),
            (Ok(w), Some("R")) => Got::Ready(w.ready()),
            (Ok(w), Some("U")) => w.peek().map_or_else(Got::Failed, Got::Unread),
            (Ok(w), Some("LM")) => w.people().map_or_else(Got::Failed, |(v, f)| Got::People(v, f)),
            (Ok(w), Some("LZ")) => w.callers().map_or_else(Got::Failed, |(v, f)| Got::People(v, f)),
            (Ok(w), Some(k @ ("OM" | "OZ"))) => {
                let to = Person { id: p.next().unwrap_or("").into(), name: unescape(p.next().unwrap_or("")), twin: false };
                w.open(if k == "OZ" { Site::Zalo } else { Site::Messenger }, &to).map_or_else(Got::Failed, |_| Got::Sent)
            }
            (Ok(w), Some(k @ ("SM" | "SZ"))) => {
                let on = if k == "SZ" { Site::Zalo } else { Site::Messenger };
                let to = Person { id: p.next().unwrap_or("").into(), name: unescape(p.next().unwrap_or("")), twin: false };
                let items: Vec<Item> = p.filter_map(|s| match s.split_at_checked(1)? {
                    ("T", t) => Some(Item { path: PathBuf::new(), text: Some(unescape(t)) }),
                    (_, f) => Some(Item { path: f.into(), text: None }),
                }).collect();
                let files = items.iter().any(|i| i.text.is_none());
                let g = if to.id.is_empty() || to.name.is_empty() || items.is_empty() { Got::Failed(tr!("Thiếu người nhận", "No recipient").into()) }
                else { w.known(on, &to).and_then(|to| w.send(on, &to, items)).map_or_else(Got::Failed, |_| Got::Sent) };
                calm = Instant::now() + Duration::from_secs(if files { 20 } else { 5 });
                g
            }
            _ => continue,
        };
        if let Ok(w) = &web { w.settle(); }
        BUSY.store(0, Ordering::Relaxed);
        if write(&mut out, &g).is_err() { break; }
    }
    if let Some(h) = web.as_ref().ok().and_then(|w| w.own.borrow().as_ref().map(|o| o.0)) {
        std::thread::sleep(calm.saturating_duration_since(Instant::now()));
        // Mạng chậm thì tệp lớn còn đang tải lên: đóng lúc này là người kia không nhận được.
        until(180_000, || { std::thread::sleep(Duration::from_millis(700)); web.as_ref().is_ok_and(|w| !w.sending(h)).then_some(()) });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_real_messenger_pages_count() {
        for (u, id) in [
            ("https://www.facebook.com/messages/t/1234567890/", "1234567890"),
            ("https://www.facebook.com/messages/e2ee/t/77?x=1", "77"),
            ("https://www.messenger.com/t/555/", "555"),
        ] { assert_eq!(thread(u, None).as_deref(), Some(id), "{u}"); }
        for u in ["http://www.facebook.com/messages/t/1", "https://evil.com/www.facebook.com/messages/t/1", "https://notfacebook.com/messages/t/1",
            "https://facebook.com.evil.com/messages/t/1", "https://www.facebook.com/groups/t/1", "https://www.facebook.com/messages/t/", "http://127.0.0.1:81/messages/t/1"] {
            assert_eq!(thread(u, None), None, "{u}");
        }
        assert_eq!(thread("http://127.0.0.1:81/messages/t/1", Some("127.0.0.1:81")).as_deref(), Some("1"));
        assert_eq!(thread("https://www.facebook.com/messages/t/1", Some("127.0.0.1:81")), None);
    }

    #[test]
    fn short_names_need_an_unread_line() {
        let row = |id: &str, name: &str, unread| Row { who: Person { id: id.into(), name: name.into(), twin: false }, unread, age: None, text: String::new(), pic: None };
        let go = |v, n| pick(v, n).map(|p| p.id).ok();
        assert_eq!(go(vec![row("1", "Sơn Nguyễn", true), row("2", "Lê Sơn", false)], "Sơn").as_deref(), Some("1"));
        // Tin tới từ nhóm: dòng riêng của Sơn không có gì mới.
        assert_eq!(go(vec![row("3", "Nhóm lớp", true), row("1", "Sơn Nguyễn", false)], "Sơn"), None);
        assert_eq!(go(vec![row("3", "Mai, Sơn", true), row("1", "Sơn Nguyễn", false)], "Sơn"), None);
        // Trang tự mở cuộc mới nhất nên dòng đó hết đậm.
        assert_eq!(go(vec![row("1", "Sơn Nguyễn", false), row("3", "Nhóm lớp", true)], "Sơn").as_deref(), Some("1"));
        assert_eq!(go(vec![row("1", "Sơn Nguyễn", false), row("2", "Lê Sơn", false)], "Sơn"), None);
        assert_eq!(go(vec![row("1", "Sơn Nguyễn", true), row("2", "Lê Sơn", true)], "Sơn"), None);
        assert_eq!(go(vec![row("1", "Sơn", false), row("2", "Lê Sơn", true)], "Sơn").as_deref(), Some("1"));
        assert!(!goes_by("Sơna Lê", "Sơn") && goes_by("Lê Thị Hoa", "hoa") && !goes_by("Lê", ""));
    }

    #[test]
    fn answers_and_text_survive_the_pipe() {
        let v = vec![Person { id: "1".into(), name: "Nguyễn Văn A".into(), twin: true }];
        let mut b = Vec::new();
        let f = vec![Some(Icon { w: 1, h: 1, px: vec![1, 2, 3, 4] })];
        for g in [Got::People(v.clone(), f.clone()), Got::Ready(true), Got::Failed("lỗi".into()), Got::Sent] { write(&mut b, &g).unwrap(); }
        let mut r = &b[..];
        assert!(matches!(read_from(&mut r), Some(Got::People(p, i)) if p == v && i == f));
        assert!(matches!(read_from(&mut r), Some(Got::Ready(true))));
        assert!(matches!(read_from(&mut r), Some(Got::Failed(e)) if e == "lỗi"));
        assert!(matches!(read_from(&mut r), Some(Got::Sent)));
        assert_eq!(unescape(&escape("a\r\nb\tc")), "a\nb\tc");
    }

    #[test]
    fn screen_reader_words_are_not_names() {
        assert!(!is_name("Tin nhắn chưa đọc:") && !is_name("·") && is_name("Lớp 12A1"));
        assert_eq!(tidy("\u{E123} Nhóm  A\n"), "Nhóm A");
        assert!(is_unread("Tin nhắn chưa đọc:") && !is_unread("An"));
        assert_eq!(preview(&["·", "Mai đi học nhé", "·", "2 giờ"]), "Mai đi học nhé");
        assert_eq!(preview(&["5 phút", "12 con mèo", "3 giờ"]), "12 con mèo");
        assert_eq!(preview(&["2g", "👍"]), "2g");
        assert!(is_sending("Sending...") && is_sending("Đang gửi…") && !is_sending("Đang gửi hàng nhé") && !is_sending("Sent"));
        assert_eq!([age(&["Alo", "·", "2 phút"]), age(&["Alo", "1m"]), age(&["now"]), age(&["5m", "·", "3 giờ"]), age(&["2 con mèo", "15m"]), age(&["Alo", "1 ngày"]), age(&["3w"])],
            [Some(2), Some(1), Some(0), Some(180), Some(15), Some(1440), Some(30_240)]);
        assert_eq!((age(&["Alo"]), age(&["2 con mèo"]), age(&["99999999y"]), age(&[])), (None, None, None, None));
        assert!(blank("\u{FEFF}\n ") && !blank("chào"));
    }
}
