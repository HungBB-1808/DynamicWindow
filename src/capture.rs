//! Chụp phần màn hình phía sau các mặt kính lỏng (Desktop Duplication).
//!
//! Windows chỉ cho mỗi tiến trình một lượt chụp trên một màn hình, nên đảo, thanh ứng dụng và
//! các bảng dùng chung `Feed`; mỗi nơi giữ một `Capture` là ảnh nền của riêng mình. Không nơi
//! nào cần nền mới thì việc chụp dừng hẳn, ảnh cũ vẫn dùng được.
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::sync::mpsc::{channel, Receiver, Sender, TryRecvError};
use std::time::{Duration, Instant};
use windows::core::{Interface, Result};
use windows::Win32::Foundation::{E_FAIL, RECT};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;

/// Mất quyền chụp (màn hình khoá, đổi độ phân giải...) thì bao lâu sau mới thử lại.
const RETRY: Duration = Duration::from_millis(500);

struct Region {
    tex: ID3D11Texture2D,
    view: ID3D11ShaderResourceView,
    /// Vùng cần chụp, tính theo góc trên trái của màn hình.
    area: RECT,
    /// Số khung nền đã nhận.
    frames: Cell<u32>,
    live: Cell<bool>,
    /// Có nền mới mà chủ chưa lấy.
    news: Cell<bool>,
}

/// Ảnh nền của một mặt kính. Bỏ đi thì việc chụp cũng dừng nếu không còn ai cần.
pub struct Capture(Rc<Region>, Rc<RefCell<Feed>>);

impl Capture {
    pub fn view(&self) -> &ID3D11ShaderResourceView { &self.0.view }
    /// Đã có ảnh nền để vẽ chưa.
    pub fn ready(&self) -> bool { self.0.frames.get() > 0 }
    pub fn live(&self) -> bool { self.0.live.get() }
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.0.live.set(false);
        self.1.borrow_mut().rest();
    }
}

struct Held(IDXGIOutputDuplication);
// Các đối tượng này của Windows dùng được từ mọi luồng.
unsafe impl Send for Held {}

/// Trả khung hình về cho Windows. Lệnh đó đứng chờ tới lúc màn hình rảnh, có khi vài chục mili giây lúc máy
/// bận, nên để một luồng khác chờ thay: mọi chuyển động của đảo và của thanh đều nằm trên luồng chính.
struct Giver { give: Sender<Held>, done: Receiver<bool>, busy: bool }

impl Giver {
    fn start() -> Self {
        let ((give, held), (tell, done)) = (channel::<Held>(), channel());
        let _ = std::thread::Builder::new().stack_size(64 << 10).spawn(move || for h in held {
            let ok = unsafe { h.0.ReleaseFrame().is_ok() };
            // Bỏ phần của luồng này trước khi báo xong, để bên kia mở được lượt chụp mới.
            drop(h);
            if tell.send(ok).is_err() { return; }
        });
        Self { give, done, busy: false }
    }

    fn give(&mut self, d: IDXGIOutputDuplication) -> bool { self.busy = self.give.send(Held(d)).is_ok(); self.busy }

    /// Khung trước trả xong chưa; `None` là còn đang trả.
    fn free(&mut self) -> Option<bool> {
        if !self.busy { return Some(true); }
        let r = match self.done.try_recv() { Ok(ok) => Some(ok), Err(TryRecvError::Empty) => None, Err(TryRecvError::Disconnected) => Some(false) };
        self.busy = r.is_none();
        r
    }

    fn settle(&mut self) { if std::mem::take(&mut self.busy) { let _ = self.done.recv_timeout(RETRY); } }
}

/// Lượt chụp dùng chung của một màn hình.
#[derive(Default)]
pub struct Feed {
    dupl: Option<IDXGIOutputDuplication>,
    giver: Option<Giver>,
    regions: Vec<Weak<Region>>,
    /// Khung kế tiếp là khung đầu của lượt chụp: luôn đủ cả màn hình.
    whole: bool,
    retry: Option<Instant>,
    rects: Vec<RECT>,
}

impl Feed {
    pub fn add(feed: &Rc<RefCell<Feed>>, dev: &ID3D11Device, output: &IDXGIOutput, area: RECT) -> Result<Capture> {
        unsafe {
            let td = D3D11_TEXTURE2D_DESC {
                Width: (area.right - area.left) as u32,
                Height: (area.bottom - area.top) as u32,
                MipLevels: 0,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: (D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_RENDER_TARGET.0) as u32,
                CPUAccessFlags: 0,
                MiscFlags: D3D11_RESOURCE_MISC_GENERATE_MIPS.0 as u32,
            };
            let (mut tex, mut view) = (None, None);
            dev.CreateTexture2D(&td, None, Some(&mut tex))?;
            let tex = tex.unwrap();
            dev.CreateShaderResourceView(&tex, None, Some(&mut view))?;
            let r = Rc::new(Region { tex, view: view.unwrap(), area, frames: Cell::new(0), live: Cell::new(true), news: Cell::new(false) });
            let c = Capture(r, feed.clone());
            {
                let mut f = feed.borrow_mut();
                f.regions.push(Rc::downgrade(&c.0));
                f.begin(dev, output)?;
            }
            Ok(c)
        }
    }

    /// Bắt đầu lại, để khung đầu tiên có đủ cả màn hình: vùng vừa thêm chưa có ảnh nào, mà
    /// màn hình đang đứng yên thì Windows sẽ không đưa thêm khung.
    fn begin(&mut self, dev: &ID3D11Device, output: &IDXGIOutput) -> Result<()> {
        self.dupl = None;
        self.retry = Some(Instant::now() + RETRY);
        self.giver.get_or_insert_with(Giver::start).settle();
        unsafe {
            let dupl = output.cast::<IDXGIOutput1>()?.DuplicateOutput(dev)?;
            // Màn hình xoay cần xoay lại ảnh chụp; hiện chưa hỗ trợ nên dùng kính mờ.
            if !matches!(dupl.GetDesc().Rotation, DXGI_MODE_ROTATION_IDENTITY | DXGI_MODE_ROTATION_UNSPECIFIED) { return Err(E_FAIL.into()); }
            (self.dupl, self.whole, self.retry) = (Some(dupl), true, None);
        }
        Ok(())
    }

    /// Cho ảnh nền này chạy theo màn hình, hoặc đứng yên ở ảnh hiện có.
    pub fn run(&mut self, dev: &ID3D11Device, output: &IDXGIOutput, c: &Capture, on: bool) {
        if c.0.live.replace(on) == on { return; }
        if on { let _ = self.begin(dev, output); }
        self.rest();
    }

    /// Không còn ai cần nền mới thì thôi chụp.
    fn rest(&mut self) {
        self.regions.retain(|r| r.strong_count() > 0);
        if !self.regions.iter().filter_map(|r| r.upgrade()).any(|r| r.live.get()) { (self.dupl, self.retry) = (None, None); }
    }

    /// Lấy khung mới nếu có, không chờ. Trả về true nếu nền của `c` vừa đổi.
    pub fn poll(&mut self, dev: &ID3D11Device, output: &IDXGIOutput, ctx: &ID3D11DeviceContext, c: &Capture) -> bool {
        // Có cửa sổ đang bay thì cả hệ thống dồn sức cho nó: giữ nền cũ thêm nửa giây, còn hơn để thanh khựng.
        if c.ready() && crate::bloom::busy() { return c.0.news.replace(false); }
        if self.retry.is_some_and(|t| Instant::now() >= t) { let _ = self.begin(dev, output); }
        if self.dupl.is_some() && !self.next(ctx) { (self.dupl, self.retry) = (None, Some(Instant::now() + RETRY)); }
        c.0.news.replace(false)
    }

    /// Trả về false khi mất quyền chụp.
    fn next(&mut self, ctx: &ID3D11DeviceContext) -> bool {
        let Some(dupl) = self.dupl.clone() else { return false };
        match self.giver.get_or_insert_with(Giver::start).free() { Some(true) => {} Some(false) => return false, None => return true }
        unsafe {
            let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
            let mut res = None;
            match dupl.AcquireNextFrame(0, &mut info, &mut res) {
                Ok(()) => {}
                Err(e) => return e.code() == DXGI_ERROR_WAIT_TIMEOUT,
            }
            if let (true, Some(src)) = (info.LastPresentTime != 0, res.as_ref().and_then(|r| r.cast::<ID3D11Texture2D>().ok())) {
                let known = !std::mem::take(&mut self.whole) && self.dirty(&dupl, info.TotalMetadataBufferSize);
                let regions: Vec<Rc<Region>> = self.regions.iter().filter_map(|r| r.upgrade()).collect();
                let ours: Vec<RECT> = regions.iter().map(|r| r.area).collect();
                for r in regions.iter().filter(|r| r.live.get()) {
                    let change = if known { classify(&r.area, &self.rects, &ours) } else { Change::Real };
                    if change == Change::None { continue; }
                    let a = r.area;
                    let bx = D3D11_BOX {
                        left: a.left as u32, top: a.top as u32, front: 0,
                        right: a.right as u32, bottom: a.bottom as u32, back: 1,
                    };
                    ctx.CopySubresourceRegion(&r.tex, 0, 0, 0, 0, &src, 0, Some(&bx));
                    ctx.GenerateMips(&r.view);
                    r.frames.set(r.frames.get() + 1);
                    // Tiếng vọng vẫn được chép vào ảnh nền, nhưng không đáng để vẽ lại.
                    if change == Change::Real { r.news.set(true); }
                }
            }
            drop(res);
            self.giver.as_mut().is_some_and(|g| g.give(dupl))
        }
    }

    /// Đọc các vùng vừa đổi vào `rects`; false khi không biết được đổi ở đâu.
    unsafe fn dirty(&mut self, dupl: &IDXGIOutputDuplication, meta: u32) -> bool {
        if meta == 0 { return false; }
        let size = std::mem::size_of::<RECT>();
        self.rects.resize(meta as usize / size + 1, RECT::default());
        let mut used = 0;
        if dupl.GetFrameDirtyRects((self.rects.len() * size) as u32, self.rects.as_mut_ptr(), &mut used).is_err() { return false; }
        self.rects.truncate(used as usize / size);
        // Còn dữ liệu ngoài dirty rect nghĩa là có vùng cuộn: coi như có thay đổi.
        meta <= used
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Change {
    None,
    /// Chỉ là khung hình của các mặt kính của mình: Windows vẫn báo vùng cửa sổ của chúng dù
    /// không cho chụp nội dung. Vẽ lại vì tin này sẽ thành vòng lặp không dứt.
    Echo,
    Real,
}

/// Vùng `area` có gì đổi không; `ours` là vùng cửa sổ của mọi mặt kính.
fn classify(area: &RECT, rects: &[RECT], ours: &[RECT]) -> Change {
    let mut out = Change::None;
    for r in rects {
        let near = r.left <= area.right && r.right >= area.left && r.top <= area.bottom && r.bottom >= area.top;
        if !near { continue; }
        if ours.contains(r) { out = Change::Echo; continue; }
        // Tính cả phần chạm mép: thay đổi thật trùng lúc đảo vẽ sẽ bị gộp vào khung của
        // đảo, chỉ còn lộ ra phần nằm sát bên ngoài.
        return Change::Real;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(left: i32, top: i32, right: i32, bottom: i32) -> RECT { RECT { left, top, right, bottom } }

    #[test]
    fn own_frames_do_not_count_as_background_changes() {
        // Số liệu ghi lại từ máy thật.
        let (area, bar) = (r(926, 0, 1634, 453), r(400, 400, 1200, 700));
        let see = |a: &RECT, rects: &[RECT]| classify(a, rects, &[area, bar]);
        assert_eq!(see(&area, &[area]), Change::Echo);
        assert_eq!(see(&area, &[area, r(564, 830, 746, 1206)]), Change::Echo);
        assert_eq!(see(&area, &[r(564, 830, 746, 1206)]), Change::None);
        assert_eq!(see(&area, &[r(1000, 100, 1100, 200)]), Change::Real);
        assert_eq!(see(&area, &[area, r(206, 93, 926, 330)]), Change::Real);
        // Mặt kính khác của mình vẽ chồng lên cũng không tính.
        assert_eq!(see(&area, &[bar]), Change::Echo);
        assert_eq!(see(&bar, &[area, r(410, 410, 420, 420)]), Change::Real);
    }
}
