//! Port of app/screen_browser_feed.c: the event stream, read on a thread of its own and shared with the screen. The
//! latest tabs and picture wait here until the view window takes them, and older ones are dropped.

use super::internal::{MAX_SIDE, WM_BROWSER_FEED};
use crate::store::StoreStream;
use briareus_core::api::ApiError;
use briareus_core::browser::base64_decode;
use briareus_core::json::Json;
use std::sync::{Arc, Mutex, MutexGuard};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppBGRA, IWICImagingFactory, IWICPalette, WICBitmapDitherTypeNone,
    WICBitmapPaletteTypeCustom, WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

/// The latest picture: BGRA rows, its pixel size and the page's CSS size.
pub(crate) struct Frame {
    pub pixels: Vec<u8>,
    pub pw: i32,
    pub ph: i32,
    pub fw: i32,
    pub fh: i32,
}

/// What the reader leaves for the screen (the C `Feed` fields under its lock).
#[derive(Default)]
struct FeedData {
    /// Told when something arrived (the view window, as an integer: HWND is not `Send`); `None` once the screen let go.
    notify: Option<isize>,
    /// A WM_BROWSER_FEED is on its way.
    posted: bool,
    /// The latest `tabs` event.
    tabs: Option<Json>,
    frame: Option<Frame>,
    /// An event came; `closed` came; the stream returned.
    heard: bool,
    closed: bool,
    ended: bool,
    error: Option<ApiError>,
}

struct Shared {
    data: Mutex<FeedData>,
    stream: Arc<StoreStream>,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, FeedData> {
        self.data.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// What the screen takes from the feed (C `drain_feed`'s locals).
pub(crate) struct Drained {
    pub tabs: Option<Json>,
    pub frame: Option<Frame>,
    pub heard: bool,
    pub closed: bool,
    pub ended: bool,
    pub error: Option<ApiError>,
}

/// The screen's hold on the feed; the reader thread holds the other. Dropping it lets go (C `screen_browser_feed_stop`).
pub(crate) struct Feed {
    shared: Arc<Shared>,
}

/// With the lock held.
fn post(d: &mut FeedData) {
    if !d.posted
        && let Some(notify) = d.notify
    {
        // SAFETY: posting to a window handle is safe even if it has gone; the result is only a failure.
        d.posted = unsafe { PostMessageW(Some(HWND(notify as *mut _)), WM_BROWSER_FEED, WPARAM(0), LPARAM(0)) }.is_ok();
    }
}

/// A PNG or JPEG frame as BGRA rows, or `None`.
fn decode_picture(wic: Option<&IWICImagingFactory>, bytes: &[u8]) -> Option<(Vec<u8>, i32, i32)> {
    let wic = wic?;
    if bytes.is_empty() || bytes.len() > u32::MAX as usize {
        return None;
    }
    // SAFETY: the factory belongs to this thread's apartment; every object made here is released when dropped, the
    // stream before the bytes it reads in place.
    unsafe {
        let stream = wic.CreateStream().ok()?;
        stream.InitializeFromMemory(bytes).ok()?;
        let decoder = wic.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand).ok()?;
        let frame = decoder.GetFrame(0).ok()?;
        let converter = wic.CreateFormatConverter().ok()?;
        converter
            .Initialize(&frame, &GUID_WICPixelFormat32bppBGRA, WICBitmapDitherTypeNone, None::<&IWICPalette>, 0.0, WICBitmapPaletteTypeCustom)
            .ok()?;
        let (mut width, mut height) = (0u32, 0u32);
        converter.GetSize(&mut width, &mut height).ok()?;
        if width == 0 || height == 0 || width > MAX_SIDE || height > MAX_SIDE {
            return None;
        }
        let mut pixels = vec![0u8; width as usize * height as usize * 4];
        converter.CopyPixels(std::ptr::null(), width * 4, &mut pixels).ok()?;
        Some((pixels, width as i32, height as i32))
    }
}

fn feed_event(shared: &Shared, wic: Option<&IWICImagingFactory>, event: &str, data: &[u8]) {
    match event {
        "frame" => {
            let Some(j) = Json::parse(data) else { return };
            let fw = j.get("width").int_or(0);
            let fh = j.get("height").int_or(0);
            let bytes = j.get("data").str().and_then(|b64| base64_decode(b64.as_bytes()));
            let Some((pixels, pw, ph)) = bytes.and_then(|b| decode_picture(wic, &b)) else { return };
            let mut d = shared.lock();
            d.frame = Some(Frame { pixels, pw, ph, fw: if fw > 0 { fw } else { pw }, fh: if fh > 0 { fh } else { ph } });
            d.heard = true;
            post(&mut d);
        }
        "tabs" => {
            let Some(j) = Json::parse(data) else { return };
            let mut d = shared.lock();
            d.tabs = Some(j);
            d.heard = true;
            post(&mut d);
        }
        "closed" => {
            let mut d = shared.lock();
            d.closed = true;
            post(&mut d);
        }
        _ => {}
    }
}

fn feed_thread(shared: Arc<Shared>) {
    // SAFETY: balanced by CoUninitialize below when it succeeded.
    let co = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    // SAFETY: COM is initialised on this thread; the factory is released before CoUninitialize.
    let wic: Option<IWICImagingFactory> = unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }.ok();
    let result = shared.stream.read(&mut |event, data| feed_event(&shared, wic.as_ref(), event, data));
    {
        let mut d = shared.lock();
        d.ended = true;
        d.error = result.err();
        post(&mut d);
    }
    drop(wic);
    if co.is_ok() {
        // SAFETY: undoes our own CoInitializeEx.
        unsafe { CoUninitialize() };
    }
}

impl Feed {
    /// C `screen_browser_feed_start`: opens the session's browser stream and reads it on a thread of its own, telling
    /// `notify` when something arrived. `None` when the stream cannot be opened.
    pub fn start(session_id: &str, notify: HWND) -> Option<Feed> {
        let mut args = Json::object();
        args.set_str("sessionId", Some(session_id));
        let stream = StoreStream::new("browser_stream", args).ok()?;
        let shared = Arc::new(Shared {
            data: Mutex::new(FeedData { notify: Some(notify.0 as isize), ..Default::default() }),
            stream,
        });
        let reader = shared.clone();
        std::thread::Builder::new().name("browser-feed".into()).spawn(move || feed_thread(reader)).ok()?;
        Some(Feed { shared })
    }

    /// Takes what arrived and clears the posted flag (C `drain_feed`'s locked part).
    pub fn drain(&self) -> Drained {
        let mut d = self.shared.lock();
        d.posted = false;
        Drained {
            tabs: d.tabs.take(),
            frame: d.frame.take(),
            heard: d.heard,
            closed: d.closed,
            ended: d.ended,
            error: d.error.clone(),
        }
    }
}

impl Drop for Feed {
    /// Lets go of the feed: nothing more is posted, and the read under way stops.
    fn drop(&mut self) {
        self.shared.lock().notify = None;
        self.shared.stream.cancel();
    }
}
