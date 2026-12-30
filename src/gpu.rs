//! Thiết bị đồ hoạ, cây hình ảnh và việc vẽ một khung.
use crate::capture::{Capture, Feed};
use crate::media::ART;
use crate::ui::R;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use windows::core::{w, Interface, Result, BOOL, PCWSTR};
use windows::System::DispatcherQueueController;
use windows::Win32::Foundation::{E_FAIL, HANDLE, HMODULE, HWND, RECT};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Graphics::Gdi::HMONITOR;
use windows::Win32::System::WinRT::Composition::{ICompositorDesktopInterop, ICompositorInterop};
use windows::Win32::System::WinRT::*;
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::*;
use windows_numerics::{Matrix3x2, Vector2};

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Params {
    pub canvas: [f32; 2],
    pub center: [f32; 2],
    pub half: [f32; 2],
    pub radius: f32,
    pub liquid: f32,
    pub scale: f32,
    pub frost_tint: f32,
    pub open: f32,
    /// 0 viên thuốc, 1 giọt nước.
    pub drop: f32,
    /// Cho nội dung vẽ tràn ra ngoài thân kính (trừ phía dưới) bao nhiêu pixel.
    pub bleed: f32,
    pub _pad: [f32; 3],
}

#[derive(Clone, Copy, PartialEq)]
pub enum Font { Small, SmallRight, Big, Title, Body, BodyBold, BodyRight, Chip, Icon, IconSmall, IconBig, Mid, IconTiny, Tiny, Tag }

pub type Bitmap = ID2D1Bitmap1;

pub struct Gpu {
    pub dev: ID3D11Device,
    pub ctx: ID3D11DeviceContext,
    pub output: IDXGIOutput,
    factory: IDXGIFactory2,
    vs: ID3D11VertexShader,
    ps: ID3D11PixelShader,
    cbuf: ID3D11Buffer,
    sampler: ID3D11SamplerState,
    d2d: ID2D1DeviceContext,
    brush: ID2D1SolidColorBrush,
    fonts: Vec<IDWriteTextFormat>,
    write: IDWriteFactory,
    /// Ảnh bìa đã đưa lên GPU, kèm dữ liệu gốc để biết khi nào đổi.
    art: RefCell<Option<(Arc<Vec<u8>>, ID2D1BitmapBrush)>>,
    round: ID2D1StrokeStyle,
    compositor: Compositor,
    feed: Rc<RefCell<Feed>>,
}

/// Mặt vẽ gắn với một cửa sổ.
pub struct Surface {
    swap: IDXGISwapChain2,
    pub waitable: HANDLE,
    /// Lớp kính mờ của Windows nằm dưới lớp tự vẽ, và khung cắt của nó.
    frost: Option<(SpriteVisual, RectangleClip)>,
    pub size: (u32, u32),
    // Giữ sống trong suốt thời gian cửa sổ tồn tại.
    _target: DesktopWindowTarget,
}

pub fn dispatcher_queue() -> Result<DispatcherQueueController> {
    unsafe {
        CreateDispatcherQueueController(DispatcherQueueOptions {
            dwSize: std::mem::size_of::<DispatcherQueueOptions>() as u32,
            threadType: DQTYPE_THREAD_CURRENT,
            apartmentType: DQTAT_COM_NONE,
        })
    }
}

/// Card đồ hoạ đang nối với màn hình này. Trên laptop hai card, dùng đúng card đó
/// thì chụp nền được và không đánh thức card rời.
unsafe fn find_output(mon: HMONITOR) -> Result<(IDXGIAdapter1, IDXGIOutput)> {
    let factory: IDXGIFactory1 = CreateDXGIFactory1()?;
    let mut i = 0;
    while let Ok(adapter) = factory.EnumAdapters1(i) {
        let mut j = 0;
        while let Ok(out) = adapter.EnumOutputs(j) {
            if out.GetDesc()?.Monitor == mon { return Ok((adapter, out)); }
            j += 1;
        }
        i += 1;
    }
    Err(E_FAIL.into())
}

impl Gpu {
    pub fn new(mon: HMONITOR) -> Result<Self> {
        unsafe {
            let (adapter, output) = find_output(mon)?;
            let (mut dev, mut ctx) = (None, None);
            D3D11CreateDevice(&adapter, D3D_DRIVER_TYPE_UNKNOWN, HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_PREVENT_INTERNAL_THREADING_OPTIMIZATIONS,
                Some(&[D3D_FEATURE_LEVEL_11_0]), D3D11_SDK_VERSION, Some(&mut dev), None, Some(&mut ctx))?;
            let (dev, ctx) = (dev.unwrap(), ctx.unwrap());
            // Khung nền được trả lại từ một luồng khác.
            let _ = ctx.cast::<ID3D11Multithread>()?.SetMultithreadProtected(true);
            let dxgi: IDXGIDevice = dev.cast()?;

            let factory: IDXGIFactory2 = adapter.GetParent()?;
            let (mut vs, mut ps) = (None, None);
            dev.CreateVertexShader(include_bytes!(concat!(env!("OUT_DIR"), "/vs.cso")), None, Some(&mut vs))?;
            dev.CreatePixelShader(include_bytes!(concat!(env!("OUT_DIR"), "/ps.cso")), None, Some(&mut ps))?;
            let mut cbuf = None;
            dev.CreateBuffer(&D3D11_BUFFER_DESC {
                ByteWidth: std::mem::size_of::<Params>() as u32,
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
                ..Default::default()
            }, None, Some(&mut cbuf))?;
            let mut sampler = None;
            dev.CreateSamplerState(&D3D11_SAMPLER_DESC {
                Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR,
                AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
                AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
                AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
                MaxLOD: f32::MAX,
                ..Default::default()
            }, Some(&mut sampler))?;

            let d2d_factory: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let d2d = d2d_factory.CreateDevice(&dxgi)?.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
            d2d.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            let brush = d2d.CreateSolidColorBrush(&D2D1_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a: 1.0 }, None)?;
            let write: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let fonts = fonts(&write)?;
            let round = d2d_factory.cast::<ID2D1Factory>()?.CreateStrokeStyle(&D2D1_STROKE_STYLE_PROPERTIES {
                startCap: D2D1_CAP_STYLE_ROUND, endCap: D2D1_CAP_STYLE_ROUND, dashCap: D2D1_CAP_STYLE_ROUND, ..Default::default()
            }, None)?;

            Ok(Self {
                dev, ctx, output, factory, vs: vs.unwrap(), ps: ps.unwrap(), cbuf: cbuf.unwrap(), sampler: sampler.unwrap(),
                d2d, brush, fonts, write, art: RefCell::new(None), round, compositor: Compositor::new()?, feed: Rc::default(),
            })
        }
    }

    /// Tên card đồ hoạ, để ghi vào nhật ký.
    pub fn name(&self) -> String {
        unsafe {
            self.dev.cast::<IDXGIDevice>().and_then(|d| d.GetAdapter()).and_then(|a| a.GetDesc())
                .map(|d| String::from_utf16_lossy(&d.Description).trim_end_matches('\0').to_string()).unwrap_or_default()
        }
    }

    pub fn surface(&self, hwnd: HWND, size: (u32, u32), glass: bool) -> Result<Surface> { self.surface_at(hwnd, size, glass, true) }

    /// `top` là false thì chừa lớp trên của cửa sổ cho hình khác nằm đè lên.
    pub fn surface_at(&self, hwnd: HWND, size: (u32, u32), glass: bool, top: bool) -> Result<Surface> {
        unsafe {
            let desc = DXGI_SWAP_CHAIN_DESC1 {
                Width: size.0, Height: size.1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 2,
                Scaling: DXGI_SCALING_STRETCH,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
                AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
                Flags: DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT.0 as u32,
                ..Default::default()
            };
            let swap: IDXGISwapChain2 = self.factory.CreateSwapChainForComposition(&self.dev, &desc, None)?.cast()?;
            swap.SetMaximumFrameLatency(1)?;
            let waitable = swap.GetFrameLatencyWaitableObject();

            let compositor = &self.compositor;
            let target = compositor.cast::<ICompositorDesktopInterop>()?.CreateDesktopWindowTarget(hwnd, top)?;
            let root = compositor.CreateContainerVisual()?;
            let full = Vector2 { X: size.0 as f32, Y: size.1 as f32 };
            let surface = compositor.cast::<ICompositorInterop>()?.CreateCompositionSurfaceForSwapChain(&swap)?;
            let paint = compositor.CreateSpriteVisual()?;
            paint.SetSize(full)?;
            let sb = compositor.CreateSurfaceBrushWithSurface(&surface)?;
            sb.SetStretch(CompositionStretch::None)?;
            paint.SetBrush(&sb)?;
            root.Children()?.InsertAtTop(&paint)?;
            let mut frost = None;
            if glass {
                let on: i32 = 1;
                let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_HOSTBACKDROPBRUSH, (&raw const on).cast(), 4);
                let v = compositor.CreateSpriteVisual()?;
                v.SetSize(full)?;
                v.SetBrush(&compositor.CreateHostBackdropBrush()?)?;
                let clip = compositor.CreateRectangleClip()?;
                v.SetClip(&clip)?;
                root.Children()?.InsertAtBottom(&v)?;
                frost = Some((v, clip));
            }
            target.SetRoot(&root)?;
            Ok(Surface { swap, waitable, frost, size, _target: target })
        }
    }

    /// Bắt đầu theo dõi nền phía sau một mặt kính. Cửa sổ của mặt kính phải ẩn khỏi ảnh chụp trước.
    pub fn capture(&self, area: RECT) -> Result<Capture> {
        Feed::add(&self.feed, &self.dev, &self.output, area)
    }

    /// Nền phía sau vừa đổi không.
    pub fn poll(&self, c: &Capture) -> bool { self.feed.borrow_mut().poll(&self.dev, &self.output, &self.ctx, c) }

    pub fn run(&self, c: &Capture, on: bool) { self.feed.borrow_mut().run(&self.dev, &self.output, c, on); }

    /// Trả bộ nhớ tạm cho hệ thống khi đảo nghỉ.
    pub fn trim(&self) {
        unsafe {
            self.ctx.ClearState();
            self.ctx.Flush();
            if let Ok(d) = self.d2d.GetDevice() { d.ClearResources(0); }
            if let Ok(d) = self.dev.cast::<IDXGIDevice3>() { d.Trim(); }
        }
    }

    pub fn draw(&self, s: &Surface, p: &Params, bg: Option<&Capture>, snap: Option<&std::path::Path>, ui: impl FnOnce(&Painter)) -> Result<()> {
        unsafe {
            let (t, b) = (p.center[1] - p.half[1], p.center[1] + p.half[1]);
            if let Some((frost, c)) = &s.frost {
            // Thụt nửa pixel để lớp mờ không lòi ra ngoài viền.
            c.SetTop(t + 0.5)?;
            c.SetBottom(b - 0.5)?;
            let rad = Vector2 { X: p.radius, Y: p.radius };
            // Lớp mờ chỉ cắt được theo hình chữ nhật bo góc: với giọt nước, cho nó thu
            // thành nửa hình bầu dục nằm gọn bên trong.
            let mix = |a: f32, b: f32| a + (b - a) * p.drop;
            let inner = mix(p.half[0], p.half[0] * 0.5);
            c.SetLeft(p.center[0] - inner + 0.5)?;
            c.SetRight(p.center[0] + inner - 0.5)?;
            let low = Vector2 { X: mix(p.radius, inner), Y: mix(p.radius, p.half[1] * 1.8) };
            c.SetTopLeftRadius(rad)?;
            c.SetTopRightRadius(rad)?;
            c.SetBottomLeftRadius(low)?;
            c.SetBottomRightRadius(low)?;
            frost.SetIsVisible(p.liquid < 0.999)?;
            }

            let back: ID3D11Texture2D = s.swap.GetBuffer(0)?;
            let mut rtv = None;
            self.dev.CreateRenderTargetView(&back, None, Some(&mut rtv))?;
            let x = &self.ctx;
            x.UpdateSubresource(&self.cbuf, 0, None, (p as *const Params).cast(), 0, 0);
            x.OMSetRenderTargets(Some(&[rtv]), None);
            x.RSSetViewports(Some(&[D3D11_VIEWPORT {
                Width: s.size.0 as f32, Height: s.size.1 as f32, MaxDepth: 1.0, ..Default::default()
            }]));
            x.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            x.VSSetShader(&self.vs, None);
            x.PSSetShader(&self.ps, None);
            x.PSSetConstantBuffers(0, Some(&[Some(self.cbuf.clone())]));
            x.PSSetSamplers(0, Some(&[Some(self.sampler.clone())]));
            x.PSSetShaderResources(0, Some(&[bg.map(|c| c.view().clone())]));
            x.Draw(3, 0);
            x.OMSetRenderTargets(None, None);
            x.PSSetShaderResources(0, Some(&[None]));

            self.paint_ui(&back, p, ui)?;
            if let Some(path) = snap { self.save(&back, path)?; }
            s.swap.Present(1, DXGI_PRESENT(0)).ok()
        }
    }

    /// Vẽ một cửa sổ thường, nền một màu.
    pub fn panel(&self, s: &Surface, scale: f32, [r, g, b]: [f32; 3], ui: impl FnOnce(&Painter)) -> Result<()> {
        unsafe {
            let back: ID3D11Texture2D = s.swap.GetBuffer(0)?;
            let mut rtv = None;
            self.dev.CreateRenderTargetView(&back, None, Some(&mut rtv))?;
            if let Some(v) = &rtv { self.ctx.ClearRenderTargetView(v, &[r, g, b, 1.0]); }
            let half = [s.size.0 as f32 / 2.0, s.size.1 as f32 / 2.0];
            self.paint_ui(&back, &Params { center: half, half, scale, ..Default::default() }, ui)?;
            s.swap.Present(1, DXGI_PRESENT(0)).ok()
        }
    }

    unsafe fn paint_ui(&self, back: &ID3D11Texture2D, p: &Params, ui: impl FnOnce(&Painter)) -> Result<()> {
        let g = &self.d2d;
        let bmp = g.CreateBitmapFromDxgiSurface(&back.cast::<IDXGISurface>()?, Some(&D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: PIXELS, dpiX: 96.0, dpiY: 96.0,
            bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
            ..Default::default()
        }))?;
        g.SetTarget(&bmp);
        g.BeginDraw();
        let ([cx, cy], [hw, hh]) = (p.center, p.half);
        g.PushAxisAlignedClip(&D2D_RECT_F { left: cx - hw - p.bleed, top: cy - hh - p.bleed, right: cx + hw + p.bleed, bottom: cy + hh }, D2D1_ANTIALIAS_MODE_ALIASED);
        ui(&Painter { gpu: self, scale: p.scale, center: cx, top: cy - hh, half: hw });
        g.SetTransform(&place(1.0, 0.0, 0.0));
        g.PopAxisAlignedClip();
        let done = g.EndDraw(None, None);
        g.SetTarget(None);
        done
    }

    /// Vẽ một bản SVG thành ảnh vuông. Chỉ gọi ngoài lúc đang vẽ khung.
    pub fn svg(&self, text: &str, px: u32) -> Option<Bitmap> {
        unsafe {
            let g: ID2D1DeviceContext5 = self.d2d.cast().ok()?;
            let from = windows::Win32::UI::Shell::SHCreateMemStream(Some(text.as_bytes()))?;
            let size = px as f32;
            let doc = g.CreateSvgDocument(&from, D2D_SIZE_F { width: size, height: size }).ok()?;
            let b = g.CreateBitmap(D2D_SIZE_U { width: px, height: px }, None, 0,
                &D2D1_BITMAP_PROPERTIES1 { pixelFormat: PIXELS, dpiX: 96.0, dpiY: 96.0, bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET, ..Default::default() }).ok()?;
            g.SetTarget(&b);
            g.BeginDraw();
            g.Clear(None);
            g.SetTransform(&place(1.0, 0.0, 0.0));
            g.DrawSvgDocument(&doc);
            let done = g.EndDraw(None, None);
            g.SetTarget(None);
            done.ok().map(|_| b)
        }
    }

    /// Bề rộng của một dòng chữ, theo đơn vị 96 DPI.
    pub fn measure(&self, s: &str, f: Font) -> f32 {
        let t: Vec<u16> = s.encode_utf16().collect();
        let mut m = DWRITE_TEXT_METRICS::default();
        unsafe {
            let _ = self.write.CreateTextLayout(&t, &self.fonts[f as usize], 4000.0, 100.0).and_then(|l| l.GetMetrics(&mut m));
        }
        m.widthIncludingTrailingWhitespace
    }

    /// Đưa một ảnh BGRA đã nhân alpha lên GPU.
    pub fn bitmap(&self, w: u32, h: u32, px: &[u8]) -> Option<Bitmap> {
        unsafe {
            self.d2d.CreateBitmap(D2D_SIZE_U { width: w, height: h }, Some(px.as_ptr().cast()), w * 4,
                &D2D1_BITMAP_PROPERTIES1 { pixelFormat: PIXELS, dpiX: 96.0, dpiY: 96.0, ..Default::default() }).ok()
        }
    }

    /// Đưa ảnh bìa lên GPU nếu là ảnh mới.
    pub fn set_art(&self, data: Option<&Arc<Vec<u8>>>) {
        let mut slot = self.art.borrow_mut();
        let Some(d) = data else { *slot = None; return };
        if slot.as_ref().is_some_and(|(old, _)| Arc::ptr_eq(old, d)) { return; }
        *slot = unsafe {
            self.d2d.CreateBitmap(D2D_SIZE_U { width: ART, height: ART }, Some(d.as_ptr().cast()), ART * 4,
                &D2D1_BITMAP_PROPERTIES1 { pixelFormat: PIXELS, dpiX: 96.0, dpiY: 96.0, ..Default::default() })
                .and_then(|b| self.d2d.cast::<ID2D1RenderTarget>()?.CreateBitmapBrush(&b, None, None))
                .ok().map(|b| (d.clone(), b))
        };
    }

    /// Lưu khung vừa vẽ ra BMP 32 bit (chỉ dùng khi chạy với --debug).
    unsafe fn save(&self, back: &ID3D11Texture2D, path: &std::path::Path) -> Result<()> {
        let mut d = D3D11_TEXTURE2D_DESC::default();
        back.GetDesc(&mut d);
        d.Usage = D3D11_USAGE_STAGING;
        d.BindFlags = 0;
        d.MiscFlags = 0;
        d.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
        let mut st = None;
        self.dev.CreateTexture2D(&d, None, Some(&mut st))?;
        let st = st.unwrap();
        self.ctx.CopyResource(&st, back);
        let mut m = D3D11_MAPPED_SUBRESOURCE::default();
        self.ctx.Map(&st, 0, D3D11_MAP_READ, 0, Some(&mut m))?;
        let (w, h) = (d.Width as usize, d.Height as usize);
        let mut out = Vec::with_capacity(54 + w * h * 4);
        out.extend(b"BM");
        for v in [(54 + w * h * 4) as u32, 0, 54, 40, w as u32, (-(h as i32)) as u32, 1 | (32 << 16), 0, 0, 0, 0, 0, 0] {
            out.extend(v.to_le_bytes());
        }
        for y in 0..h {
            out.extend(std::slice::from_raw_parts((m.pData as *const u8).add(y * m.RowPitch as usize), w * 4));
        }
        self.ctx.Unmap(&st, 0);
        let _ = std::fs::write(path, out);
        Ok(())
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        unsafe { let _ = windows::Win32::Foundation::CloseHandle(self.waitable); }
    }
}

const PIXELS: D2D1_PIXEL_FORMAT = D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED };

fn place(k: f32, x: f32, y: f32) -> Matrix3x2 {
    Matrix3x2 { M11: k, M12: 0.0, M21: 0.0, M22: k, M31: x, M32: y }
}

/// Bút vẽ theo đơn vị 96 DPI.
pub struct Painter<'a> {
    gpu: &'a Gpu,
    scale: f32,
    /// Trục giữa, mép trên và nửa bề ngang viên thuốc (pixel).
    center: f32,
    top: f32,
    half: f32,
}

impl Painter<'_> {
    /// Gốc toạ độ ở mép trái viên thuốc.
    pub fn from_left(&self) {
        unsafe { self.gpu.d2d.SetTransform(&place(self.scale, self.center - self.half, self.top)); }
    }

    /// Nội dung rộng `w` nằm giữa viên thuốc, phóng theo tỉ lệ `k`.
    ///
    /// Không phóng thì đặt đúng vào lưới pixel: ở vị trí lẻ Direct2D phải tạo lại mọi nét chữ
    /// trong từng khung hình trượt, và khi GPU bận (đang xem video) driver Intel giữ luôn thêm
    /// 26 MB cho mỗi lần nạp như vậy.
    pub fn centred(&self, w: f32, k: f32) {
        let k = self.scale * k;
        let (x, y) = (self.center - w / 2.0 * k, self.top);
        let (x, y) = if k == self.scale { (x.round(), y.round()) } else { (x, y) };
        unsafe { self.gpu.d2d.SetTransform(&place(k, x, y)); }
    }

    fn colour(&self, [r, g, b]: [f32; 3], a: f32) -> &ID2D1SolidColorBrush {
        unsafe { self.gpu.brush.SetColor(&D2D1_COLOR_F { r, g, b, a }); }
        &self.gpu.brush
    }

    pub fn text(&self, s: &str, f: Font, r: R, c: [f32; 3], a: f32) {
        if r.w <= 0.0 { return; }
        let t: Vec<u16> = s.encode_utf16().collect();
        unsafe {
            self.gpu.d2d.DrawText(&t, &self.gpu.fonts[f as usize], &rect(r), self.colour(c, a),
                D2D1_DRAW_TEXT_OPTIONS_CLIP, DWRITE_MEASURING_MODE_NATURAL);
        }
    }

    /// Bề rộng của một dòng chữ.
    pub fn measure(&self, s: &str, f: Font) -> f32 { self.gpu.measure(s, f) }

    /// Ảnh luôn được xin đúng cỡ sẽ vẽ, nên lấy mẫu thường là đủ nét. Kiểu chất lượng cao bắt
    /// Direct2D nạp thêm hơn chục MB và không trả lại.
    pub fn bitmap(&self, b: &Bitmap, r: R, a: f32) {
        unsafe { self.gpu.d2d.DrawBitmap(b, Some(&rect(r)), a, D2D1_INTERPOLATION_MODE_LINEAR, None, None); }
    }

    /// Ảnh cắt theo góc bo `radius`; bằng nửa cạnh là hình tròn.
    pub fn photo(&self, b: &Bitmap, r: R, radius: f32, a: f32) {
        unsafe {
            let Ok(br) = self.gpu.d2d.cast::<ID2D1RenderTarget>().and_then(|t| t.CreateBitmapBrush(b, None, None)) else { return };
            br.SetTransform(&place(r.w / b.GetSize().width.max(1.0), r.x, r.y));
            br.SetOpacity(a);
            self.gpu.d2d.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: rect(r), radiusX: radius, radiusY: radius }, &br);
        }
    }

    /// Vẽ nội dung cỡ `base` phóng cho vừa ô vuông `r`, cả nét chữ cũng phóng theo.
    pub fn zoomed(&self, r: R, base: f32, f: impl FnOnce(R)) {
        let (k, mut m) = (r.w / base, Matrix3x2::default());
        unsafe {
            self.gpu.d2d.GetTransform(&mut m);
            self.gpu.d2d.SetTransform(&place(m.M11 * k, m.M31 + m.M11 * r.x, m.M32 + m.M22 * r.y));
            f(R { x: 0.0, y: 0.0, w: base, h: base });
            self.gpu.d2d.SetTransform(&m);
        }
    }

    pub fn rrect(&self, r: R, radius: f32, c: [f32; 3], a: f32) {
        unsafe {
            self.gpu.d2d.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: rect(r), radiusX: radius, radiusY: radius }, self.colour(c, a));
        }
    }

    pub fn outline(&self, r: R, radius: f32, width: f32, c: [f32; 3], a: f32) {
        unsafe {
            self.gpu.d2d.DrawRoundedRectangle(&D2D1_ROUNDED_RECT { rect: rect(r), radiusX: radius, radiusY: radius }, self.colour(c, a), width, None);
        }
    }

    pub fn circle(&self, x: f32, y: f32, r: f32, c: [f32; 3], a: f32) {
        unsafe {
            self.gpu.d2d.FillEllipse(&D2D1_ELLIPSE { point: Vector2 { X: x, Y: y }, radiusX: r, radiusY: r }, self.colour(c, a));
        }
    }

    /// Vòng tròn tiến độ, bắt đầu từ đỉnh, còn lại `f` (0..1).
    pub fn ring(&self, x: f32, y: f32, r: f32, width: f32, f: f32, c: [f32; 3], a: f32) {
        let g = &self.gpu.d2d;
        unsafe {
            g.DrawEllipse(&D2D1_ELLIPSE { point: Vector2 { X: x, Y: y }, radiusX: r, radiusY: r }, self.colour(c, a * 0.25), width, None);
            let n = (48.0 * f.clamp(0.0, 1.0)).ceil() as i32;
            let at = |i: i32| {
                let (s, c) = (-(i as f32 / n as f32) * f * std::f32::consts::TAU).sin_cos();
                Vector2 { X: x + r * s, Y: y - r * c }
            };
            let b = self.colour(c, 1.0);
            b.SetOpacity(a);
            for i in 0..n { g.DrawLine(at(i), at(i + 1), b, width, &self.gpu.round); }
            b.SetOpacity(1.0);
        }
    }

    pub fn clipped(&self, r: R, f: impl FnOnce()) {
        unsafe {
            self.gpu.d2d.PushAxisAlignedClip(&rect(r), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            f();
            self.gpu.d2d.PopAxisAlignedClip();
        }
    }

    /// Vẽ ảnh bìa; trả về false nếu chưa có ảnh.
    pub fn art(&self, r: R, radius: f32, a: f32) -> bool {
        let slot = self.gpu.art.borrow();
        let Some((_, b)) = slot.as_ref() else { return false };
        unsafe {
            b.SetTransform(&place(r.w / ART as f32, r.x, r.y));
            b.SetOpacity(a);
            self.gpu.d2d.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: rect(r), radiusX: radius, radiusY: radius }, b);
        }
        true
    }
}

fn rect(r: R) -> D2D_RECT_F {
    D2D_RECT_F { left: r.x, top: r.y, right: r.x + r.w, bottom: r.y + r.h }
}

/// Theo đúng thứ tự của enum Font. Cỡ chữ theo 96 DPI, phép phóng lo phần còn lại.
unsafe fn fonts(f: &IDWriteFactory) -> Result<Vec<IDWriteTextFormat>> {
    let mut set = None;
    f.GetSystemFontCollection(&mut set, false)?;
    let has = |name: PCWSTR| {
        let (mut i, mut ok) = (0, BOOL(0));
        set.as_ref().is_some_and(|s| s.FindFamilyName(name, &mut i, &mut ok).is_ok() && ok.as_bool())
    };
    // Windows 10 chưa có hai phông mới này.
    let words = if has(w!("Segoe UI Variable Display")) { w!("Segoe UI Variable Display") } else { w!("Segoe UI") };
    let icons = if has(w!("Segoe Fluent Icons")) { w!("Segoe Fluent Icons") } else { w!("Segoe MDL2 Assets") };
    let (reg, semi) = (DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD);
    let (lead, trail, mid) = (DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_TEXT_ALIGNMENT_CENTER);
    [
        (words, 13.5, semi, lead), (words, 12.5, reg, trail), (words, 38.0, semi, lead), (words, 20.0, semi, lead),
        (words, 13.0, reg, lead), (words, 14.5, semi, lead), (words, 14.0, semi, trail), (words, 13.0, semi, mid),
        (icons, 15.0, reg, mid), (icons, 14.0, reg, mid), (icons, 21.0, reg, mid),
        (words, 13.0, reg, mid), (icons, 10.0, reg, mid), (words, 11.5, reg, mid), (words, 11.5, reg, lead),
    ].into_iter().map(|(name, size, weight, align)| {
        let t = f.CreateTextFormat(name, None, weight, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size, w!("vi-VN"))?;
        t.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
        t.SetTextAlignment(align)?;
        t.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
        // Tên bài dài thì kết thúc bằng dấu ba chấm.
        let dots = f.CreateEllipsisTrimmingSign(&t)?;
        t.SetTrimming(&DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, delimiter: 0, delimiterCount: 0 }, &dots)?;
        Ok(t)
    }).collect()
}

pub fn smooth(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}
