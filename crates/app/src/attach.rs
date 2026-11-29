//! Port of app/attach.c and app/attach.h: files for the next message, as the dashboard's composer takes them: an image
//! pasted from the clipboard, encoded as PNG, or files copied in Explorer and pasted or dropped, read from disk. The
//! reading and encoding happen off the UI thread.
//!
//! A selection owns metadata only; the bytes are loaded for one reserved chip at a time ([`attach_file_read`]).

use crate::store;
use briareus_core::api::API_UPLOAD_LIMIT;
use std::cell::{Cell, RefCell};
use std::ffi::OsString;
use std::io::Read;
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use windows::Win32::Foundation::{HANDLE, HGLOBAL, HWND};
use windows::Win32::Graphics::Gdi::{
    BI_BITFIELDS, BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, BITMAPV5HEADER, DIB_RGB_COLORS, GetDC, GetDIBits, GetObjectW,
    HBITMAP, HGDIOBJ, ReleaseDC,
};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_ContainerFormatPng, GUID_WICPixelFormat32bppBGRA, IWICBitmapFrameEncode, IWICImagingFactory,
    WICBitmapEncoderNoCache,
};
use windows::Win32::System::Com::StructuredStorage::{CreateStreamOnHGlobal, IPropertyBag2};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, STREAM_SEEK_END, STREAM_SEEK_SET};
use windows::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard};
use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
use windows::Win32::System::Ole::{CF_BITMAP, CF_DIB, CF_DIBV5, CF_HDROP, CF_TEXT, CF_UNICODETEXT, CLIPBOARD_FORMAT};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::UI::Shell::{DragFinish, DragQueryFileW, HDROP};

/// A side longer than this is not taken from the clipboard.
const MAX_SIDE: i32 = 16384;
/// What one read asks of the disk.
pub(crate) const CHUNK: usize = 1 << 20;

/// One file of a selection (C `AttachFile`): its name, and where its bytes come from: a path, or an image's pixels.
#[derive(Clone, Debug, Default)]
pub struct AttachFile {
    pub name: String,
    /// The bytes, once read ([`attach_file_read`]).
    pub bytes: Option<Vec<u8>>,
    pub len: usize,
    pub path: Option<PathBuf>,
    /// An image: 32-bit BGRA rows, top-down.
    pub pixels: Option<Vec<u8>>,
    pub width: i32,
    pub height: i32,
}

/// "12 KB" or "1.3 MB" (C `format_file_size`).
pub fn format_file_size(bytes: usize) -> String {
    if bytes >= 1024 * 1024 {
        return format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0));
    }
    let kb = bytes.div_ceil(1024);
    format!("{} KB", kb.max(1))
}

// MARK: - The selection

type AttachDone = Box<dyn FnMut(Vec<AttachFile>, Option<String>)>;

struct AttacherInner {
    done: RefCell<Option<AttachDone>>,
    retired: Cell<bool>,
    pending: Cell<usize>,
    cancelled: Arc<AtomicBool>,
}

/// Checks the metadata of what a paste, a drop or the 📎 dialog brought, on a worker (C `Attacher`). Dropping it
/// cancels the checks; a late selection finishes into nothing.
pub struct Attacher(Rc<AttacherInner>);

/// What a worker is given: the paths, or an image's pixels.
#[derive(Default)]
struct Job {
    paths: Vec<PathBuf>,
    pixels: Option<(Vec<u8>, i32, i32)>,
}

/// What a worker hands back.
struct Checked {
    files: Vec<AttachFile>,
    errors: String,
}

fn refuse(errors: &mut String, name: &str, why: &str) {
    if !errors.is_empty() {
        errors.push('\n');
    }
    errors.push_str(&format!("{name} {why}."));
}

/// Checks a path by its opened handle too: the path can change between enumeration and opening (C `open_path`).
fn open_path(path: &Path) -> Result<(std::fs::File, usize), &'static str> {
    let Ok(attrs) = std::fs::metadata(path) else { return Err("could not be read") };
    if attrs.is_dir() {
        return Err("is a folder; attach its files");
    }
    // std opens with FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, as the C does.
    let Ok(file) = std::fs::File::open(path) else { return Err("could not be opened") };
    let Ok(info) = file.metadata() else { return Err("could not be read") };
    if info.is_dir() {
        return Err("is a folder; attach its files");
    }
    if !info.is_file() {
        return Err("is not a regular file");
    }
    let len = info.len();
    if len == 0 {
        return Err("is empty");
    }
    if len > API_UPLOAD_LIMIT as u64 {
        return Err("is larger than 500 MiB, the most a message takes");
    }
    Ok((file, len as usize))
}

fn file_name(path: &Path) -> String {
    path.file_name().map_or_else(|| path.to_string_lossy().into_owned(), |n| n.to_string_lossy().into_owned())
}

fn pasted_name() -> String {
    // SAFETY: plain query.
    let t = unsafe { GetLocalTime() };
    format!("pasted-{:04}{:02}{:02}{:02}{:02}{:02}.png", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond)
}

/// The worker (C `attach_work`).
fn check(job: Job, cancelled: &AtomicBool) -> Checked {
    let mut out = Checked { files: Vec::new(), errors: String::new() };
    for path in &job.paths {
        if cancelled.load(Ordering::SeqCst) {
            break;
        }
        let name = file_name(path);
        match open_path(path) {
            Ok((_, len)) => out.files.push(AttachFile { name, len, path: Some(path.clone()), ..Default::default() }),
            Err(why) => refuse(&mut out.errors, &name, why),
        }
    }
    if let Some((pixels, width, height)) = job.pixels
        && !cancelled.load(Ordering::SeqCst)
    {
        out.files.push(AttachFile { name: pasted_name(), pixels: Some(pixels), width, height, ..Default::default() });
    }
    out
}

impl Attacher {
    /// `done` runs on the UI thread with the files and the grouped refusals (C `attacher_new`).
    pub fn new(done: impl FnMut(Vec<AttachFile>, Option<String>) + 'static) -> Attacher {
        Attacher(Rc::new(AttacherInner {
            done: RefCell::new(Some(Box::new(done))),
            retired: Cell::new(false),
            pending: Cell::new(0),
            cancelled: Arc::new(AtomicBool::new(false)),
        }))
    }
    /// Metadata jobs still in progress, including jobs whose callback is running (C `attacher_pending`).
    pub fn pending(&self) -> bool {
        self.0.pending.get() > 0
    }

    fn finish(inner: &Rc<AttacherInner>, checked: Checked) {
        inner.pending.set(inner.pending.get().saturating_sub(1));
        let error = (!checked.errors.is_empty()).then_some(checked.errors);
        let taken = inner.done.borrow_mut().take();
        if let Some(mut done) = taken {
            done(checked.files, error);
            if !inner.retired.get() && inner.done.borrow().is_none() {
                *inner.done.borrow_mut() = Some(done);
            }
        }
    }

    fn start(&self, job: Job) {
        let inner = self.0.clone();
        inner.pending.set(inner.pending.get() + 1);
        let cancelled = inner.cancelled.clone();
        let back = inner.clone();
        if store::async_try_run(move || check(job, &cancelled), move |checked| Attacher::finish(&back, checked)) {
            return;
        }
        let mut checked = Checked { files: Vec::new(), errors: String::new() };
        refuse(&mut checked.errors, "The files", "could not be checked because the worker could not be started");
        Attacher::finish(&inner, checked);
    }

    /// Checks metadata by path, as the 📎 button's dialog names them (C `attacher_from_paths`).
    pub fn from_paths(&self, paths: &[PathBuf]) {
        if paths.is_empty() {
            return;
        }
        self.start(Job { paths: paths.to_vec(), pixels: None });
    }

    /// Checks the files of a drop, and finishes the drop (C `attacher_from_drop`).
    pub fn from_drop(&self, drop: HDROP) {
        let paths = drop_paths(drop);
        // SAFETY: the drop handle the shell gave the window, released once here.
        unsafe { DragFinish(drop) };
        if paths.is_empty() {
            return;
        }
        self.start(Job { paths, pixels: None });
    }

    /// Captures the clipboard's files or image and checks them on a worker; false when it held neither
    /// (C `attacher_from_clipboard`).
    pub fn from_clipboard(&self, owner: Option<HWND>) -> bool {
        if !clipboard_has_files() {
            return false;
        }
        // SAFETY: the clipboard is opened and closed on this thread around the reads.
        if unsafe { OpenClipboard(owner) }.is_err() {
            return false;
        }
        let mut job = Job::default();
        // Files copied in Explorer come first: an Explorer copy carries no image, and a browser's image no files.
        // SAFETY: handles the open clipboard owns, read before it is closed.
        unsafe {
            if let Ok(h) = GetClipboardData(CF_HDROP.0 as u32)
                && !h.is_invalid()
            {
                job.paths = drop_paths(HDROP(h.0));
            } else {
                if let Ok(h) = GetClipboardData(CF_DIBV5.0 as u32)
                    && !h.is_invalid()
                {
                    job.pixels = take_dibv5(h);
                }
                if job.pixels.is_none()
                    && let Ok(h) = GetClipboardData(CF_BITMAP.0 as u32)
                    && !h.is_invalid()
                {
                    job.pixels = take_bitmap(HBITMAP(h.0));
                }
            }
            let _ = CloseClipboard();
        }
        if job.paths.is_empty() && job.pixels.is_none() {
            return false;
        }
        self.start(job);
        true
    }
}

impl Drop for Attacher {
    /// C `attacher_free`.
    fn drop(&mut self) {
        self.0.retired.set(true);
        self.0.done.borrow_mut().take();
        self.0.cancelled.store(true, Ordering::SeqCst);
    }
}

// MARK: - What the UI thread takes

fn drop_paths(drop: HDROP) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    // SAFETY: a drop handle that stays valid for the calls; the buffers are sized as the shell asks.
    unsafe {
        let n = DragQueryFileW(drop, 0xFFFF_FFFF, None);
        for i in 0..n {
            let len = DragQueryFileW(drop, i, None) as usize;
            if len == 0 {
                continue;
            }
            let mut buf = vec![0u16; len + 1];
            let got = DragQueryFileW(drop, i, Some(&mut buf)) as usize;
            paths.push(PathBuf::from(OsString::from_wide(&buf[..got.min(len)])));
        }
    }
    paths
}

/// A 32-bit DIB with an alpha channel keeps it: an image copied from a browser may have a transparent background.
fn dibv5_has_rgba(hdr: &BITMAPV5HEADER, size: usize) -> bool {
    if size < size_of::<BITMAPV5HEADER>() || (hdr.bV5Size as usize) < size_of::<BITMAPV5HEADER>() {
        return false;
    }
    if hdr.bV5BitCount != 32 || hdr.bV5Planes != 1 || hdr.bV5Width <= 0 || hdr.bV5Height == 0 {
        return false;
    }
    if hdr.bV5AlphaMask != 0xFF00_0000 {
        return false;
    }
    if hdr.bV5Compression == BI_RGB {
        return true;
    }
    hdr.bV5Compression == BI_BITFIELDS && hdr.bV5RedMask == 0x00FF_0000 && hdr.bV5GreenMask == 0x0000_FF00 && hdr.bV5BlueMask == 0x0000_00FF
}

/// # Safety
/// `h` must be the clipboard's CF_DIBV5 global, valid while the clipboard is open.
unsafe fn take_dibv5(h: HANDLE) -> Option<(Vec<u8>, i32, i32)> {
    let global = HGLOBAL(h.0);
    // SAFETY: the caller guarantees the handle; the lock is released before returning.
    unsafe {
        let size = GlobalSize(global);
        let base = GlobalLock(global) as *const u8;
        if base.is_null() {
            return None;
        }
        let mut out = None;
        if size >= size_of::<BITMAPV5HEADER>() {
            let hdr = std::ptr::read_unaligned(base as *const BITMAPV5HEADER);
            if dibv5_has_rgba(&hdr, size) {
                let w = hdr.bV5Width;
                let hgt = hdr.bV5Height.abs();
                let bottom_up = hdr.bV5Height > 0;
                let offset = hdr.bV5Size as usize + hdr.bV5ClrUsed as usize * 4;
                let stride = w as usize * 4;
                if w <= MAX_SIDE && hgt <= MAX_SIDE && offset + stride * hgt as usize <= size {
                    let bits = std::slice::from_raw_parts(base.add(offset), stride * hgt as usize);
                    let mut px = vec![0u8; stride * hgt as usize];
                    for y in 0..hgt as usize {
                        let from = if bottom_up { hgt as usize - 1 - y } else { y };
                        px[y * stride..(y + 1) * stride].copy_from_slice(&bits[from * stride..(from + 1) * stride]);
                    }
                    // An alpha channel that is zero throughout is no channel: the image is opaque.
                    if !px.iter().skip(3).step_by(4).any(|a| *a != 0) {
                        px.iter_mut().skip(3).step_by(4).for_each(|a| *a = 255);
                    }
                    out = Some((px, w, hgt));
                }
            }
        }
        let _ = GlobalUnlock(global);
        out
    }
}

/// Any other bitmap, opaque, through GDI.
///
/// # Safety
/// `hbm` must be the clipboard's bitmap, valid while the clipboard is open.
unsafe fn take_bitmap(hbm: HBITMAP) -> Option<(Vec<u8>, i32, i32)> {
    // SAFETY: the caller guarantees the bitmap; the screen DC is released before returning.
    unsafe {
        let mut bm = BITMAP::default();
        let got = GetObjectW(HGDIOBJ(hbm.0), size_of::<BITMAP>() as i32, Some(&mut bm as *mut _ as *mut _));
        if got == 0 || bm.bmWidth <= 0 || bm.bmHeight <= 0 || bm.bmWidth > MAX_SIDE || bm.bmHeight > MAX_SIDE {
            return None;
        }
        let mut bi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: bm.bmWidth,
                biHeight: -bm.bmHeight,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let stride = bm.bmWidth as usize * 4;
        let mut px = vec![0u8; stride * bm.bmHeight as usize];
        let hdc = GetDC(None);
        let lines = GetDIBits(hdc, hbm, 0, bm.bmHeight as u32, Some(px.as_mut_ptr() as *mut _), &mut bi, DIB_RGB_COLORS);
        ReleaseDC(None, hdc);
        if lines != bm.bmHeight {
            return None;
        }
        // GetDIBits leaves the fourth byte as it found it.
        px.iter_mut().skip(3).step_by(4).for_each(|a| *a = 255);
        Some((px, bm.bmWidth, bm.bmHeight))
    }
}

fn available(format: CLIPBOARD_FORMAT) -> bool {
    // SAFETY: plain query.
    unsafe { IsClipboardFormatAvailable(format.0 as u32) }.is_ok()
}

/// True when the clipboard holds files copied in Explorer or an image (C `attach_clipboard_has_files`).
pub fn clipboard_has_files() -> bool {
    available(CF_HDROP) || available(CF_DIBV5) || available(CF_DIB) || available(CF_BITMAP)
}
/// C `attach_clipboard_has_text`.
pub fn clipboard_has_text() -> bool {
    available(CF_UNICODETEXT) || available(CF_TEXT)
}

// MARK: - Reading

/// Reads `len` bytes in chunks of at most [`CHUNK`], stopping when `stop` is set; `None` on a short read or a stop.
pub(crate) fn read_chunks(reader: &mut dyn Read, len: usize, stop: &AtomicBool) -> Option<Vec<u8>> {
    let mut bytes = vec![0u8; len];
    let mut got = 0;
    while got < len && !stop.load(Ordering::SeqCst) {
        let want = (len - got).min(CHUNK);
        match reader.read(&mut bytes[got..got + want]) {
            Ok(0) | Err(_) => break,
            Ok(n) => got += n,
        }
    }
    (got == len && !stop.load(Ordering::SeqCst)).then_some(bytes)
}

/// The pixels as a PNG file, through WIC (C `encode_png`). COM must be initialized on the thread.
pub(crate) fn encode_png(pixels: &[u8], w: i32, h: i32) -> Option<Vec<u8>> {
    let stride = w as u32 * 4;
    if w <= 0 || h <= 0 || pixels.len() < stride as usize * h as usize {
        return None;
    }
    // SAFETY: COM objects of this thread, released when dropped; the buffers outlive the calls.
    unsafe {
        let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        let stream = CreateStreamOnHGlobal(HGLOBAL::default(), true).ok()?;
        let encoder = wic.CreateEncoder(&GUID_ContainerFormatPng, std::ptr::null()).ok()?;
        encoder.Initialize(&stream, WICBitmapEncoderNoCache).ok()?;
        let mut frame: Option<IWICBitmapFrameEncode> = None;
        let mut props: Option<IPropertyBag2> = None;
        encoder.CreateNewFrame(&mut frame, &mut props).ok()?;
        let frame = frame?;
        frame.Initialize(props.as_ref()).ok()?;
        frame.SetSize(w as u32, h as u32).ok()?;
        let mut format = GUID_WICPixelFormat32bppBGRA;
        frame.SetPixelFormat(&mut format).ok()?;
        if format != GUID_WICPixelFormat32bppBGRA {
            return None;
        }
        frame.WritePixels(h as u32, stride, &pixels[..stride as usize * h as usize]).ok()?;
        frame.Commit().ok()?;
        encoder.Commit().ok()?;
        let mut end = 0u64;
        stream.Seek(0, STREAM_SEEK_END, Some(&mut end)).ok()?;
        if end == 0 || end as usize > API_UPLOAD_LIMIT {
            return None;
        }
        stream.Seek(0, STREAM_SEEK_SET, None).ok()?;
        let mut bytes = vec![0u8; end as usize];
        let mut read = 0u32;
        let hr = stream.Read(bytes.as_mut_ptr() as *mut _, end as u32, Some(&mut read));
        if hr.is_err() || read as u64 != end {
            return None;
        }
        Some(bytes)
    }
}

/// Worker only: rechecks the current file, then reads bounded chunks, or encodes the pasted image; the error, or
/// `None` (C `attach_file_read`). A stop leaves no bytes and no error.
pub fn attach_file_read(file: &mut AttachFile, stop: &AtomicBool) -> Option<String> {
    if stop.load(Ordering::SeqCst) {
        return None;
    }
    let mut why = None;
    if let Some(path) = file.path.clone() {
        match open_path(&path) {
            Err(e) => why = Some(e),
            Ok((mut f, len)) => {
                let bytes = read_chunks(&mut f, len, stop);
                // Writers may keep the file open; reject short reads or a changed length.
                let same = f.metadata().is_ok_and(|m| m.len() == len as u64);
                match bytes {
                    Some(bytes) if same && !stop.load(Ordering::SeqCst) => {
                        file.bytes = Some(bytes);
                        file.len = len;
                    }
                    _ => why = Some("could not be read"),
                }
            }
        }
    } else if let Some(pixels) = file.pixels.take() {
        match encode_png(&pixels, file.width, file.height) {
            Some(bytes) => {
                file.len = bytes.len();
                file.bytes = Some(bytes);
            }
            None => why = Some("could not be encoded as PNG"),
        }
    }
    why.map(|why| format!("{} {why}.", file.name))
}
