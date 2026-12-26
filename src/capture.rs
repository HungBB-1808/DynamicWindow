//! Chụp phần màn hình phía sau đảo cho kính lỏng (Desktop Duplication).
use windows::core::{Interface, Result};
use windows::Win32::Foundation::{E_FAIL, RECT};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;

pub struct Capture {
    dupl: IDXGIOutputDuplication,
    tex: ID3D11Texture2D,
    pub view: ID3D11ShaderResourceView,
    /// Vùng cần chụp, tính theo góc trên trái của màn hình.
    area: RECT,
    /// Số khung nền đã nhận.
    pub frames: u32,
    rects: Vec<RECT>,
}

pub enum Poll {
    Unchanged,
    Changed,
    /// Mất quyền chụp (đổi độ phân giải, màn hình khoá...): phải tạo lại.
    Lost,
}

impl Capture {
    pub fn new(dev: &ID3D11Device, output: &IDXGIOutput, area: RECT) -> Result<Self> {
        unsafe {
            let dupl = output.cast::<IDXGIOutput1>()?.DuplicateOutput(dev)?;
            let desc = dupl.GetDesc();
            // Màn hình xoay cần xoay lại ảnh chụp; hiện chưa hỗ trợ nên dùng kính mờ.
            if !matches!(desc.Rotation, DXGI_MODE_ROTATION_IDENTITY | DXGI_MODE_ROTATION_UNSPECIFIED) {
                return Err(E_FAIL.into());
            }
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
            Ok(Self { dupl, tex, view: view.unwrap(), area, frames: 0, rects: Vec::new() })
        }
    }

    /// Lấy khung mới nếu có, không chờ.
    pub fn poll(&mut self, ctx: &ID3D11DeviceContext) -> Poll {
        unsafe {
            let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
            let mut res = None;
            match self.dupl.AcquireNextFrame(0, &mut info, &mut res) {
                Ok(()) => {}
                Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => return Poll::Unchanged,
                Err(_) => return Poll::Lost,
            }
            let mut out = Poll::Unchanged;
            let change = if info.LastPresentTime == 0 { Change::None }
                else if self.frames == 0 { Change::Real }
                else { self.change(info.TotalMetadataBufferSize) };
            if change != Change::None {
                if let Some(src) = res.as_ref().and_then(|r| r.cast::<ID3D11Texture2D>().ok()) {
                    let a = self.area;
                    let bx = D3D11_BOX {
                        left: a.left as u32, top: a.top as u32, front: 0,
                        right: a.right as u32, bottom: a.bottom as u32, back: 1,
                    };
                    ctx.CopySubresourceRegion(&self.tex, 0, 0, 0, 0, &src, 0, Some(&bx));
                    ctx.GenerateMips(&self.view);
                    self.frames += 1;
                    // Tiếng vọng vẫn được chép vào ảnh nền, nhưng không đáng để vẽ lại.
                    if change == Change::Real { out = Poll::Changed; }
                }
            }
            if self.dupl.ReleaseFrame().is_err() { return Poll::Lost; }
            out
        }
    }

    /// Khung này thay đổi gì ở vùng phía sau đảo?
    unsafe fn change(&mut self, meta: u32) -> Change {
        if meta == 0 { return Change::Real; }
        let size = std::mem::size_of::<RECT>();
        self.rects.resize(meta as usize / size + 1, RECT::default());
        let cap = (self.rects.len() * size) as u32;
        let mut used = 0;
        if self.dupl.GetFrameDirtyRects(cap, self.rects.as_mut_ptr(), &mut used).is_err() { return Change::Real; }
        // Còn dữ liệu ngoài dirty rect nghĩa là có vùng cuộn: coi như có thay đổi.
        if meta > used { return Change::Real; }
        classify(&self.area, &self.rects[..used as usize / size])
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Change {
    None,
    /// Chỉ là khung hình của chính đảo: Windows vẫn báo vùng cửa sổ của nó dù không cho
    /// chụp nội dung. Vẽ lại vì tin này sẽ thành vòng lặp không dứt.
    Echo,
    Real,
}

fn classify(area: &RECT, rects: &[RECT]) -> Change {
    let mut out = Change::None;
    for r in rects {
        if r == area { out = Change::Echo; continue; }
        // Tính cả phần chạm mép: thay đổi thật trùng lúc đảo vẽ sẽ bị gộp vào khung của
        // đảo, chỉ còn lộ ra phần nằm sát bên ngoài.
        if r.left <= area.right && r.right >= area.left && r.top <= area.bottom && r.bottom >= area.top { return Change::Real; }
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
        let area = r(926, 0, 1634, 453);
        assert_eq!(classify(&area, &[area]), Change::Echo);
        assert_eq!(classify(&area, &[area, r(564, 830, 746, 1206)]), Change::Echo);
        assert_eq!(classify(&area, &[r(564, 830, 746, 1206)]), Change::None);
        assert_eq!(classify(&area, &[r(1000, 100, 1100, 200)]), Change::Real);
        assert_eq!(classify(&area, &[area, r(206, 93, 926, 330)]), Change::Real);
    }
}
