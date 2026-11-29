//! Port of app/picture.c and app/picture.h: picture files read into premultiplied BGRA pixels through the Windows
//! Imaging Component, for `Canvas::draw_picture`, scaled as they are read.

use crate::theme::Picture;
use std::sync::atomic::{AtomicU64, Ordering};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICBitmapFrameDecode, IWICBitmapSource, IWICImagingFactory,
    IWICPalette, WICBitmapDitherTypeNone, WICBitmapInterpolationModeFant, WICBitmapPaletteTypeCustom,
    WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize};
use windows::core::Interface;

/// The pixels a decoded picture may have; a larger file is scaled down to that.
pub const PICTURE_MAX_PIXELS: i64 = 32 * 1000 * 1000;
/// A side longer than this is not read at all.
const PICTURE_MAX_SIDE: u32 = 30000;

/// Numbers the decoded pictures, from 1, for `Picture::key`.
static NEXT_KEY: AtomicU64 = AtomicU64::new(0);

/// The size a `w` × `h` picture takes inside `max_w` × `max_h` (0: no limit), keeping its shape and never enlarged.
pub fn picture_fit(w: i32, h: i32, max_w: i32, max_h: i32) -> (i32, i32) {
    let mut scale = 1.0f64;
    if max_w > 0 && w > max_w {
        scale = max_w as f64 / w as f64;
    }
    if max_h > 0 && h as f64 * scale > max_h as f64 {
        scale = max_h as f64 / h as f64;
    }
    let out_w = ((w as f64 * scale + 0.5) as i32).max(1);
    let out_h = ((h as f64 * scale + 0.5) as i32).max(1);
    (out_w, out_h)
}

/// The size to decode a `w` × `h` file at.
fn decoded_size(w: i32, h: i32, max_w: i32, max_h: i32) -> (i32, i32) {
    let (mut out_w, mut out_h) = picture_fit(w, h, max_w, max_h);
    while out_w as i64 * out_h as i64 > PICTURE_MAX_PIXELS {
        (out_w, out_h) = picture_fit(out_w, out_h, out_w * 9 / 10, 0);
    }
    (out_w, out_h)
}

/// The frame's pixels through a converter and, when the size differs, a scaler; `None` when a step fails.
///
/// # Safety
/// `wic` and `frame` must be live objects of this thread's COM apartment.
unsafe fn read_pixels(wic: &IWICImagingFactory, frame: &IWICBitmapFrameDecode, full_w: i32, full_h: i32, w: i32, h: i32) -> Option<Vec<u8>> {
    // SAFETY: the caller guarantees the objects; each one made here is released when dropped.
    unsafe {
        let converter = wic.CreateFormatConverter().ok()?;
        converter
            .Initialize(frame, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None::<&IWICPalette>, 0.0, WICBitmapPaletteTypeCustom)
            .ok()?;
        let mut source: IWICBitmapSource = converter.cast().ok()?;
        if w != full_w || h != full_h {
            let scaler = wic.CreateBitmapScaler().ok()?;
            scaler.Initialize(&source, w as u32, h as u32, WICBitmapInterpolationModeFant).ok()?;
            source = scaler.cast().ok()?;
        }
        let mut pixels = vec![0u8; w as usize * h as usize * 4];
        source.CopyPixels(std::ptr::null(), w as u32 * 4, &mut pixels).ok()?;
        Some(pixels)
    }
}

/// What `picture_decode` read: the pixels, and the file's own size.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Decoded {
    pub picture: Picture,
    pub full_w: i32,
    pub full_h: i32,
}

/// Decodes a PNG, JPEG, GIF (its first frame), BMP or WebP file, on any thread. The picture is scaled down, keeping its
/// shape, to fit `max_w` × `max_h` (0: no such limit) and PICTURE_MAX_PIXELS; `full_w` × `full_h` is the file's own
/// size. `None` when Windows cannot read the file or a side of it is longer than 30000 pixels.
pub fn picture_decode(bytes: &[u8], max_w: i32, max_h: i32) -> Option<Decoded> {
    if bytes.is_empty() || bytes.len() > u32::MAX as usize {
        return None;
    }
    // A pool thread may already be in an apartment of another kind: COM is up either way, and only our own start is
    // undone.
    // SAFETY: balanced by CoUninitialize below when it succeeded.
    let co = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    // SAFETY: COM is initialised on this thread for the block; every object is released before CoUninitialize.
    let decoded = unsafe {
        (|| {
            let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
            let stream = wic.CreateStream().ok()?;
            // The stream reads `bytes` in place; it is dropped before they are.
            stream.InitializeFromMemory(bytes).ok()?;
            let decoder = wic.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand).ok()?;
            let frame = decoder.GetFrame(0).ok()?;
            let (mut width, mut height) = (0u32, 0u32);
            frame.GetSize(&mut width, &mut height).ok()?;
            if width == 0 || height == 0 || width > PICTURE_MAX_SIDE || height > PICTURE_MAX_SIDE {
                return None;
            }
            let (w, h) = decoded_size(width as i32, height as i32, max_w, max_h);
            let pixels = read_pixels(&wic, &frame, width as i32, height as i32, w, h)?;
            let key = NEXT_KEY.fetch_add(1, Ordering::Relaxed) + 1;
            Some(Decoded { picture: Picture { pixels, width: w, height: h, key }, full_w: width as i32, full_h: height as i32 })
        })()
    };
    if co.is_ok() {
        // SAFETY: undoes our own CoInitializeEx.
        unsafe { CoUninitialize() };
    }
    decoded
}
