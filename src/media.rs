//! Bài hát đang phát, lấy từ trình điều khiển media của Windows (Spotify, trình duyệt...).
//!
//! Chạy trên luồng riêng và chỉ thức dậy khi có sự kiện hoặc lệnh.
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::core::{Interface, Result};
use windows::Foundation::TypedEventHandler;
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession as Session, GlobalSystemMediaTransportControlsSessionManager as Manager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
};
use windows::Storage::Streams::{DataReader, IRandomAccessStreamReference};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::SystemInformation::GetSystemTimeAsFileTime;
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

/// Cạnh ảnh bìa sau khi thu nhỏ (pixel).
pub const ART: u32 = 144;

#[derive(Clone)]
pub struct Track {
    pub title: String,
    pub artist: String,
    /// Mã của ứng dụng đang phát.
    pub app: String,
    pub playing: bool,
    /// Ảnh bìa ART x ART, BGRA đã nhân alpha.
    pub art: Option<Arc<Vec<u8>>>,
    pub length: Duration,
    position: Duration,
    at: Instant,
}

impl Track {
    pub fn progress(&self) -> Option<f32> {
        if self.length.is_zero() { return None; }
        let run = if self.playing { self.at.elapsed() } else { Duration::ZERO };
        Some(((self.position + run).as_secs_f32() / self.length.as_secs_f32()).clamp(0.0, 1.0))
    }
}

#[derive(PartialEq)]
pub enum Cmd { Session, Track, State, Toggle, Next, Prev, Quit }

pub struct Media {
    tx: Sender<Cmd>,
    now: Arc<Mutex<Option<Track>>>,
}

impl Media {
    /// `msg` được gửi tới `hwnd` mỗi khi có thay đổi.
    pub fn start(hwnd: HWND, msg: u32) -> Self {
        let (tx, rx) = channel();
        let now = Arc::new(Mutex::new(None));
        let (t, n, h) = (tx.clone(), now.clone(), hwnd.0 as isize);
        let _ = std::thread::Builder::new().name("media".into()).stack_size(256 * 1024).spawn(move || {
            unsafe { let _ = CoInitializeEx(None, COINIT_MULTITHREADED); }
            // Máy không có dịch vụ media (bản Windows N) thì đơn giản là không hiện nhạc.
            let _ = run(t, rx, &n, h, msg);
        });
        Self { tx, now }
    }

    pub fn send(&self, c: Cmd) { let _ = self.tx.send(c); }
    pub fn track(&self) -> Option<Track> { self.now.lock().unwrap().clone() }
}

impl Drop for Media {
    fn drop(&mut self) { let _ = self.tx.send(Cmd::Quit); }
}

struct Bound { s: Session, tokens: [i64; 3] }

impl Bound {
    fn new(s: Session, tx: &Sender<Cmd>) -> Result<Self> {
        let (a, b, c) = (tx.clone(), tx.clone(), tx.clone());
        let tokens = [
            s.MediaPropertiesChanged(&TypedEventHandler::new(move |_, _| { let _ = a.send(Cmd::Track); Ok(()) }))?,
            s.PlaybackInfoChanged(&TypedEventHandler::new(move |_, _| { let _ = b.send(Cmd::State); Ok(()) }))?,
            s.TimelinePropertiesChanged(&TypedEventHandler::new(move |_, _| { let _ = c.send(Cmd::State); Ok(()) }))?,
        ];
        Ok(Self { s, tokens })
    }
}

impl Drop for Bound {
    fn drop(&mut self) {
        let _ = self.s.RemoveMediaPropertiesChanged(self.tokens[0]);
        let _ = self.s.RemovePlaybackInfoChanged(self.tokens[1]);
        let _ = self.s.RemoveTimelinePropertiesChanged(self.tokens[2]);
    }
}

fn run(tx: Sender<Cmd>, rx: Receiver<Cmd>, now: &Mutex<Option<Track>>, hwnd: isize, msg: u32) -> Result<()> {
    let mgr = Manager::RequestAsync()?.join()?;
    let t = tx.clone();
    let watch = mgr.CurrentSessionChanged(&TypedEventHandler::new(move |_, _| { let _ = t.send(Cmd::Session); Ok(()) }))?;
    let mut bound: Option<Bound> = None;
    let mut raw: Vec<u8> = Vec::new();
    let _ = tx.send(Cmd::Session);
    while let Ok(first) = rx.recv() {
        // Đổi bài thường bắn cả chùm sự kiện: gộp lại xử lý một lần.
        let mut cmds = vec![first];
        while let Ok(c) = rx.try_recv() { if !cmds.contains(&c) || matches!(c, Cmd::Next | Cmd::Prev) { cmds.push(c); } }
        if cmds.contains(&Cmd::Quit) { break; }
        if cmds.contains(&Cmd::Session) {
            bound = mgr.GetCurrentSession().ok().and_then(|s| Bound::new(s, &tx).ok());
        }
        let next = bound.as_ref().and_then(|b| {
            for c in &cmds {
                let _ = match c {
                    Cmd::Toggle => b.s.TryTogglePlayPauseAsync().and_then(|o| o.join()),
                    Cmd::Next => b.s.TrySkipNextAsync().and_then(|o| o.join()),
                    Cmd::Prev => b.s.TrySkipPreviousAsync().and_then(|o| o.join()),
                    _ => Ok(true),
                };
            }
            let old = now.lock().unwrap().clone();
            let reload = old.is_none() || cmds.contains(&Cmd::Session) || cmds.contains(&Cmd::Track);
            read(&b.s, if reload { None } else { old.as_ref() }, old.as_ref(), &mut raw).ok()
        }).filter(|t| !t.title.is_empty());
        *now.lock().unwrap() = next;
        unsafe { let _ = PostMessageW(Some(HWND(hwnd as *mut _)), msg, WPARAM(0), LPARAM(0)); }
    }
    let _ = mgr.RemoveCurrentSessionChanged(watch);
    Ok(())
}

/// `keep`: giữ nguyên tên bài và ảnh, chỉ đọc lại trạng thái phát.
fn read(s: &Session, keep: Option<&Track>, old: Option<&Track>, raw: &mut Vec<u8>) -> Result<Track> {
    let playing = s.GetPlaybackInfo()?.PlaybackStatus()? == Status::Playing;
    let (mut position, mut length) = (Duration::ZERO, Duration::ZERO);
    if let Ok(t) = s.GetTimelineProperties() {
        let span = |v: windows::Foundation::TimeSpan| Duration::from_nanos(v.Duration.max(0) as u64 * 100);
        length = span(t.EndTime()?);
        position = span(t.Position()?);
        let ft = unsafe { GetSystemTimeAsFileTime() };
        let clock = ((ft.dwHighDateTime as i64) << 32) | ft.dwLowDateTime as i64;
        let age = clock - t.LastUpdatedTime()?.UniversalTime;
        // Một số ứng dụng để trống mốc cập nhật: khi đó bỏ qua độ trễ.
        if playing && (0..864_000_000_000).contains(&age) { position += Duration::from_nanos(age as u64 * 100); }
    }
    let at = Instant::now();
    if let Some(k) = keep { return Ok(Track { playing, length, position, at, ..k.clone() }); }
    let p = s.TryGetMediaPropertiesAsync()?.join()?;
    let art = match p.Thumbnail().and_then(|t| bytes(&t)) {
        Ok(b) if b == *raw && old.is_some_and(|o| o.art.is_some()) => old.and_then(|o| o.art.clone()),
        Ok(b) => { let a = decode(&b, ART).ok().map(Arc::new); *raw = b; a }
        Err(_) => { raw.clear(); None }
    };
    Ok(Track { title: p.Title()?.to_string(), artist: p.Artist()?.to_string(), app: s.SourceAppUserModelId().map(|a| a.to_string()).unwrap_or_default(), playing, art, length, position, at })
}

fn bytes(r: &IRandomAccessStreamReference) -> Result<Vec<u8>> {
    let st = r.OpenReadAsync()?.join()?;
    let reader = DataReader::CreateDataReader(&st)?;
    let n = reader.LoadAsync(st.Size()?.min(12 << 20) as u32)?.join()?;
    let mut v = vec![0; n as usize];
    reader.ReadBytes(&mut v)?;
    Ok(v)
}

/// Giải mã, cắt vuông ở giữa và thu nhỏ.
pub fn decode(data: &[u8], side: u32) -> Result<Vec<u8>> {
    unsafe {
        let f: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let st = f.CreateStream()?;
        st.InitializeFromMemory(data)?;
        let frame = f.CreateDecoderFromStream(&st, std::ptr::null(), WICDecodeMetadataCacheOnDemand)?.GetFrame(0)?;
        let (mut w, mut h) = (0, 0);
        frame.GetSize(&mut w, &mut h)?;
        let short = w.min(h).max(1);
        let (sw, sh) = ((w * side).div_ceil(short), (h * side).div_ceil(short));
        let sc = f.CreateBitmapScaler()?;
        sc.Initialize(&frame, sw, sh, WICBitmapInterpolationModeFant)?;
        let cv = f.CreateFormatConverter()?;
        cv.Initialize(&sc, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)?;
        let mut out = vec![0; (side * side * 4) as usize];
        let rc = WICRect { X: ((sw - side) / 2) as i32, Y: ((sh - side) / 2) as i32, Width: side as i32, Height: side as i32 };
        cv.cast::<IWICBitmapSource>()?.CopyPixels(&rc, side * 4, &mut out)?;
        Ok(out)
    }
}
