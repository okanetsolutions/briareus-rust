//! Port of app/canvas.cpp and app/canvas.h: where the app draws. Direct2D on the GPU, with text laid out by
//! DirectWrite. Panes own a canvas bound to their window; the few GDI windows left (the main window's background,
//! the dialogs' frames and buttons) borrow one for a paint with [`Canvas::begin_dc`].
//!
//! Measuring needs no canvas: the DirectWrite factory is per thread and the free functions below use it, so a Doc
//! lays out (and tests measure) without a window.
//!
//! Coordinates are whole pixels, as the screens lay them out: every target runs at 96 DPI so a DIP is a pixel, and the
//! fonts are sized in pixels for the real DPI (`theme_set_dpi`). The factories, the fonts, the width cache and the
//! borrowed GDI canvas are per thread: Direct2D's single-threaded factory and every COM object made from it belong to
//! the thread that made them.

use crate::theme::{
    Color, DT_BOTTOM, DT_CENTER, DT_END_ELLIPSIS, DT_EXPANDTABS, DT_NOCLIP, DT_PATH_ELLIPSIS, DT_RIGHT, DT_SINGLELINE,
    DT_VCENTER, DT_WORD_ELLIPSIS, DT_WORDBREAK, FONT_COUNT, FontId, Picture, TextFlags, px,
};
use std::cell::{Cell, RefCell};
use std::mem::ManuallyDrop;
use windows::Win32::Foundation::{D2DERR_RECREATE_TARGET, HWND, RECT};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D_SIZE_F, D2D_SIZE_U, D2D1_ALPHA_MODE_IGNORE, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F,
    D2D1_FIGURE_BEGIN_HOLLOW, D2D1_FIGURE_END_OPEN, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{ExcludeClipRect, GetDC, HDC, InvalidateRect, ReleaseDC, SelectClipRgn};
use windows::Win32::UI::WindowsAndMessaging::GetClientRect;
use windows::core::{BOOL, Interface, PCWSTR, w};

/// A point as Direct2D takes it. The numerics crate behind the type is not a dependency of the app, so the value is
/// made from a struct that has one.
macro_rules! point {
    ($x:expr, $y:expr) => {{
        let mut e = D2D1_ELLIPSE::default();
        e.point.X = $x;
        e.point.Y = $y;
        e.point
    }};
}
/// A translation matrix, made the same way as `point!`.
macro_rules! translation {
    ($dx:expr, $dy:expr) => {{
        let mut m = D2D1_LAYER_PARAMETERS::default().maskTransform;
        m.M11 = 1.0;
        m.M12 = 0.0;
        m.M21 = 0.0;
        m.M22 = 1.0;
        m.M31 = $dx;
        m.M32 = $dy;
        m
    }};
}

/// A part of a picture as the target holds it: pictures larger than a GPU texture are kept in tiles.
#[derive(Default)]
struct PictureTile {
    key: u64,
    x: i32,
    y: i32,
    bitmap: Option<ID2D1Bitmap>,
    bytes: usize,
    stamp: u32,
    drawn: bool,
}
const PICTURE_TILES: usize = 32;
const PICTURE_TILE_SIDE: i32 = 4096;
const PICTURE_BUDGET: usize = 384 * 1024 * 1024;
const MAX_CLIPS: i32 = 32;

/// A surface to draw on: a window's client area (`for_window`) or a GDI paint borrowed for a moment (`begin_dc`).
pub struct Canvas {
    /// What draw_picture uploaded, least recently drawn first to go.
    tiles: [PictureTile; PICTURE_TILES],
    /// Counts draw_picture calls.
    stamp: u32,
    /// A pane's window, or `None` for the borrowed GDI canvas.
    hwnd: Option<HWND>,
    /// Owned; bound to the window's DC (or the borrowed DC) for each frame. Both kinds of canvas draw through a DC
    /// render target.
    rt: Option<ID2D1DCRenderTarget>,
    /// The window's DC while a frame is open.
    window_dc: HDC,
    /// [`keep`](Canvas::keep) clipped the window's DC this frame.
    kept: bool,
    brush: Option<ID2D1SolidColorBrush>,
    /// The target draws colour glyphs (emoji), Windows 8.1 and later.
    color_fonts: bool,
    clips: i32,
    /// Bit n: clip n is a rounded layer rather than an axis-aligned clip.
    layers: u32,
}

impl Canvas {
    fn empty(hwnd: Option<HWND>) -> Canvas {
        Canvas {
            tiles: std::array::from_fn(|_| PictureTile::default()),
            stamp: 0,
            hwnd,
            rt: None,
            window_dc: HDC::default(),
            kept: false,
            brush: None,
            color_fonts: false,
            clips: 0,
            layers: 0,
        }
    }
}

// MARK: - Factories

#[derive(Default)]
struct Factories {
    started: bool,
    d2d: Option<ID2D1Factory>,
    dw: Option<IDWriteFactory>,
}

/// One DirectWrite text format and the metrics that go with it.
#[derive(Clone)]
struct Font {
    format: IDWriteTextFormat,
    ellipsis: Option<IDWriteInlineObject>,
    /// GDI's tmHeight and tmAscent, so lines keep the heights the layouts expect.
    line_h: i32,
    baseline: i32,
    space_w: f32,
}

/// Words repeat across a transcript and every layout measures them again, so their widths are kept.
struct WidthEntry {
    hash: u32,
    font: FontId,
    text: Box<[u16]>,
    width: i32,
}
const WIDTH_CACHE: usize = 1 << 14;
const WIDTH_CACHE_MAX_LEN: usize = 128;

thread_local! {
    static FACTORIES: RefCell<Factories> = RefCell::new(Factories::default());
    static FONTS: RefCell<Vec<Option<Font>>> = RefCell::new(vec![None; FONT_COUNT]);
    /// Set once the theme has made this thread's fonts (or begun to): measuring before that makes them.
    static FONTS_READY: Cell<bool> = const { Cell::new(false) };
    static WIDTHS: RefCell<Vec<Option<WidthEntry>>> = const { RefCell::new(Vec::new()) };
    /// Round-capped and dotted, made once per thread.
    static STROKES: RefCell<[Option<ID2D1StrokeStyle>; 2]> = const { RefCell::new([None, None]) };
    /// One canvas over GDI device contexts serves every borrowed paint; they never nest. `None` while lent out.
    static DC_CANVAS: RefCell<Option<Canvas>> = const { RefCell::new(None) };
}

/// Creates the Direct2D and DirectWrite factories for this thread; false when Windows has neither.
pub fn canvas_startup() -> bool {
    FACTORIES.with(|cell| {
        let mut f = cell.borrow_mut();
        if !f.started {
            f.started = true;
            // SAFETY: plain factory creation; the factories are kept by this thread only.
            unsafe {
                f.d2d = D2D1CreateFactory::<ID2D1Factory>(D2D1_FACTORY_TYPE_SINGLE_THREADED, None).ok();
                f.dw = DWriteCreateFactory::<IDWriteFactory>(DWRITE_FACTORY_TYPE_SHARED).ok();
            }
        }
        f.d2d.is_some() && f.dw.is_some()
    })
}
fn d2d() -> Option<ID2D1Factory> {
    canvas_startup();
    FACTORIES.with(|f| f.borrow().d2d.clone())
}
fn dw() -> Option<IDWriteFactory> {
    canvas_startup();
    FACTORIES.with(|f| f.borrow().dw.clone())
}

/// Makes this thread's fonts, through the theme, the first time anything measures or draws text.
fn ensure_fonts() {
    if !FONTS_READY.with(Cell::get) {
        crate::theme::theme_set_dpi(crate::theme::theme_dpi());
        FONTS_READY.with(|r| r.set(true));
    }
}
fn font_of(f: FontId) -> Option<Font> {
    ensure_fonts();
    FONTS.with(|fonts| fonts.borrow()[f as usize].clone())
}

fn clear_width_cache() {
    WIDTHS.with(|w| w.borrow_mut().clear());
}

// MARK: - Measuring

/// The text up to its first NUL, as the C's wide strings end.
fn until_nul(text: &[u16]) -> &[u16] {
    text.iter().position(|&c| c == 0).map_or(text, |n| &text[..n])
}

fn layout_with(font: &Font, text: &[u16], max_w: f32, max_h: f32, wrap: bool) -> Option<IDWriteTextLayout> {
    let dw = dw()?;
    // SAFETY: the text and format outlive the call; the layout copies what it needs.
    unsafe {
        let l = dw.CreateTextLayout(text, &font.format, max_w, max_h).ok()?;
        let _ = l.SetWordWrapping(if wrap { DWRITE_WORD_WRAPPING_WRAP } else { DWRITE_WORD_WRAPPING_NO_WRAP });
        Some(l)
    }
}
fn layout(f: FontId, text: &[u16], max_w: f32, max_h: f32, wrap: bool) -> Option<IDWriteTextLayout> {
    layout_with(&font_of(f)?, text, max_w, max_h, wrap)
}
/// Widths are rounded up, so a box sized to its text never trims it.
fn whole(w: f32) -> i32 {
    (w - 0.01).ceil() as i32
}
fn metrics(l: &IDWriteTextLayout) -> Option<DWRITE_TEXT_METRICS> {
    let mut m = DWRITE_TEXT_METRICS::default();
    // SAFETY: a live layout writing into a local.
    unsafe { l.GetMetrics(&mut m) }.ok().map(|_| m)
}

fn measure_width(f: FontId, text: &[u16]) -> i32 {
    if text.is_empty() {
        return 0;
    }
    layout(f, text, 100000.0, 100000.0, false).and_then(|l| metrics(&l)).map_or(0, |m| whole(m.widthIncludingTrailingWhitespace))
}

/// Width of the UTF-16 text, measured by DirectWrite.
pub fn textw_extent(f: FontId, text: &[u16]) -> i32 {
    let text = until_nul(text);
    if text.is_empty() {
        return 0;
    }
    if text.len() > WIDTH_CACHE_MAX_LEN {
        return measure_width(f, text);
    }
    let mut h = 2166136261u32 ^ f as u32;
    for &c in text {
        h = (h ^ c as u32).wrapping_mul(16777619);
    }
    let slot = (h as usize) & (WIDTH_CACHE - 1);
    let hit = WIDTHS.with(|w| {
        let w = w.borrow();
        w.get(slot).and_then(Option::as_ref).filter(|e| e.hash == h && e.font == f && *e.text == *text).map(|e| e.width)
    });
    if let Some(width) = hit {
        return width;
    }
    let width = measure_width(f, text);
    WIDTHS.with(|w| {
        let mut w = w.borrow_mut();
        if w.is_empty() {
            w.resize_with(WIDTH_CACHE, || None);
        }
        w[slot] = Some(WidthEntry { hash: h, font: f, text: text.into(), width });
    });
    width
}

/// The width before each character boundary, `out[0...len]`. The inside of a cluster has its end's width, so a fit
/// never stops inside one.
fn prefix_widths(f: FontId, text: &[u16]) -> Vec<f32> {
    let len = text.len();
    let mut out = vec![0f32; len + 1];
    let Some(l) = layout(f, text, 100000.0, 100000.0, false) else { return out };
    let mut count = 0u32;
    // SAFETY: a size query, then a buffer of that many clusters; the layout is live.
    unsafe {
        let _ = l.GetClusterMetrics(None, &mut count);
        let mut clusters = vec![DWRITE_CLUSTER_METRICS::default(); count.max(1) as usize];
        if l.GetClusterMetrics(Some(&mut clusters[..count as usize]), &mut count).is_ok() {
            let (mut pos, mut x) = (0usize, 0f32);
            for c in clusters.iter().take(count as usize) {
                if pos >= len {
                    break;
                }
                let end = x + c.width;
                for k in 1..c.length as usize {
                    if pos + k <= len {
                        out[pos + k] = end;
                    }
                }
                x = end;
                pos += c.length as usize;
                if pos <= len {
                    out[pos] = x;
                }
            }
            while pos < len {
                out[pos + 1] = x;
                pos += 1;
            }
        }
    }
    out
}

/// How many of the first UTF-16 units fit in `width`; a cluster (a surrogate pair, an accent) is never split.
pub fn textw_fit(f: FontId, text: &[u16], width: i32) -> usize {
    let text = until_nul(text);
    if text.is_empty() {
        return 0;
    }
    let w = prefix_widths(f, text);
    let mut k = text.len();
    while k > 0 && whole(w[k]) > width {
        k -= 1;
    }
    k
}

/// Width of UTF-16 text (up to a NUL, if any).
pub fn textw_width(text: &[u16], f: FontId) -> i32 {
    textw_extent(f, text)
}
/// Width of UTF-8 text.
pub fn text_width(text: &str, f: FontId) -> i32 {
    let w: Vec<u16> = text.encode_utf16().collect();
    textw_extent(f, &w)
}
/// A line's height for the font, at the current DPI.
pub fn font_height(f: FontId) -> i32 {
    font_of(f).map_or(0, |font| font.line_h)
}

/// A layout of `text` as DrawText would lay it out in a box `w` wide.
fn flags_layout(font: &Font, text: &[u16], w: f32, flags: TextFlags) -> Option<IDWriteTextLayout> {
    let single = flags & DT_SINGLELINE != 0;
    let l = layout_with(font, text, w.max(0.0), 100000.0, !single && flags & DT_WORDBREAK != 0)?;
    if flags & DT_EXPANDTABS != 0 {
        // SAFETY: a live layout.
        let _ = unsafe { l.SetIncrementalTabStop(font.space_w * 8.0) };
    }
    Some(l)
}

/// Height the text needs at `width`, wrapped (DT_ flags as for DrawText).
pub fn measure_text(text: &str, width: i32, f: FontId, flags: TextFlags) -> i32 {
    let Some(font) = font_of(f) else { return 0 };
    if flags & DT_SINGLELINE != 0 {
        return font.line_h;
    }
    let w: Vec<u16> = text.encode_utf16().collect();
    let mut h = font.line_h;
    if !w.is_empty() {
        let box_w = if width > 0 { width as f32 } else { 100000.0 };
        let flags = flags | if width > 0 { DT_WORDBREAK } else { 0 };
        if let Some(m) = flags_layout(&font, &w, box_w, flags).and_then(|l| metrics(&l))
            && m.height > 0.0
        {
            h = m.height.round() as i32;
        }
    }
    h
}

// MARK: - Fonts

/// The DirectWrite format behind a FontId; `size` is in pixels at the current DPI. `face` is a family name.
pub fn canvas_set_font(id: FontId, face: &str, size: f32, weight: i32, italic: bool) {
    FONTS_READY.with(|r| r.set(true));
    FONTS.with(|fonts| fonts.borrow_mut()[id as usize] = None);
    clear_width_cache();
    let Some(dw) = dw() else { return };
    let wface = briareus_core::strutil::utf8_to_wide(face);
    let style = if italic { DWRITE_FONT_STYLE_ITALIC } else { DWRITE_FONT_STYLE_NORMAL };
    let weight = DWRITE_FONT_WEIGHT(weight);
    // SAFETY: NUL-terminated strings that outlive each call; every object is released when dropped.
    let font = unsafe {
        let Ok(format) =
            dw.CreateTextFormat(PCWSTR(wface.as_ptr()), None, weight, style, DWRITE_FONT_STRETCH_NORMAL, size, w!("en-us"))
        else {
            return;
        };
        // Lines as GDI measured them: the ascent and descent rounded apart, no line gap.
        let (mut ascent, mut descent) = (size * 0.9, size * 0.25);
        let mut system: Option<IDWriteFontCollection> = None;
        if dw.GetSystemFontCollection(&mut system, false).is_ok()
            && let Some(system) = system
        {
            let (mut index, mut exists) = (0u32, BOOL(0));
            if system.FindFamilyName(PCWSTR(wface.as_ptr()), &mut index, &mut exists).is_ok()
                && exists.as_bool()
                && let Ok(family) = system.GetFontFamily(index)
                && let Ok(matched) = family.GetFirstMatchingFont(weight, DWRITE_FONT_STRETCH_NORMAL, style)
            {
                let mut m = DWRITE_FONT_METRICS::default();
                matched.GetMetrics(&mut m);
                if m.designUnitsPerEm > 0 {
                    ascent = size * m.ascent as f32 / m.designUnitsPerEm as f32;
                    descent = size * m.descent as f32 / m.designUnitsPerEm as f32;
                }
            }
        }
        let baseline = ascent.round() as i32;
        let line_h = baseline + descent.round() as i32;
        let _ = format.SetLineSpacing(DWRITE_LINE_SPACING_METHOD_UNIFORM, line_h as f32, baseline as f32);
        let ellipsis = dw.CreateEllipsisTrimmingSign(&format).ok();
        let mut font = Font { format, ellipsis, line_h, baseline, space_w: size / 4.0 };
        if let Some(m) = layout_with(&font, &[b' ' as u16], 1000.0, 1000.0, false).and_then(|l| metrics(&l)) {
            font.space_w = m.widthIncludingTrailingWhitespace;
        }
        font
    };
    FONTS.with(|fonts| fonts.borrow_mut()[id as usize] = Some(font));
}

// MARK: - Targets

fn target_properties() -> D2D1_RENDER_TARGET_PROPERTIES {
    // Opaque pixels, so text gets ClearType as on the rest of the desktop.
    D2D1_RENDER_TARGET_PROPERTIES {
        r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
        pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_IGNORE },
        dpiX: 96.0,
        dpiY: 96.0,
        usage: D2D1_RENDER_TARGET_USAGE_NONE,
        minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
    }
}

fn rectf(rc: &RECT) -> D2D_RECT_F {
    D2D_RECT_F { left: rc.left as f32, top: rc.top as f32, right: rc.right as f32, bottom: rc.bottom as f32 }
}

impl Canvas {
    fn drop_pictures(&mut self) {
        for t in &mut self.tiles {
            t.bitmap = None;
            t.key = 0;
            t.bytes = 0;
        }
    }
    /// After a frame: a tile the frame did not draw is let go, so a picture scrolled away or closed holds no texture.
    fn sweep_pictures(&mut self) {
        for t in &mut self.tiles {
            if t.bitmap.is_some() && !t.drawn {
                t.bitmap = None;
                t.bytes = 0;
            }
            t.drawn = false;
        }
    }
    fn drop_target(&mut self) {
        self.drop_pictures();
        self.brush = None;
        self.rt = None;
    }
    fn make_brush(&mut self) -> bool {
        let Some(rt) = &self.rt else { return false };
        let black = D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 1.0 };
        // SAFETY: a live target.
        let Ok(brush) = (unsafe { rt.CreateSolidColorBrush(&black, None) }) else { return false };
        self.brush = Some(brush);
        self.color_fonts = rt.cast::<ID2D1DeviceContext>().is_ok();
        true
    }
    fn ensure_target(&mut self) -> bool {
        if self.rt.is_some() {
            return true;
        }
        let Some(d2d) = d2d() else { return false };
        // SAFETY: a live factory and properties on the stack.
        let Ok(rt) = (unsafe { d2d.CreateDCRenderTarget(&target_properties()) }) else { return false };
        self.rt = Some(rt);
        if !self.make_brush() {
            self.drop_target();
            return false;
        }
        true
    }

    /// A canvas drawing to a window's client area, clipped around its child windows; its target is made on the first
    /// paint.
    pub fn for_window(hwnd: HWND) -> Canvas {
        Canvas::empty(Some(hwnd))
    }
    /// Each frame binds the target at the window's current size, so a resize needs nothing more.
    pub fn resize(&mut self, width: i32, height: i32) {
        let _ = (width, height);
    }
    /// Starts a frame; false when there is no target to draw on.
    ///
    /// The frame reaches the window through its DC rather than an HWND render target: GDI clips the DC to the
    /// window's visible region, which WS_CLIPCHILDREN keeps clear of the screens' controls, so a frame never paints
    /// over an Edit.
    pub fn begin(&mut self) -> bool {
        let Some(hwnd) = self.hwnd else { return false };
        if !self.ensure_target() {
            return false;
        }
        let mut rc = RECT::default();
        // SAFETY: Win32 calls on the canvas's own window; the DC is released in `end` (or below on failure).
        unsafe {
            let _ = GetClientRect(hwnd, &mut rc);
            self.window_dc = GetDC(Some(hwnd));
            if self.window_dc.is_invalid() {
                return false;
            }
            let rt = self.rt.as_ref().expect("ensure_target made it");
            if rt.BindDC(self.window_dc, &rc).is_err() {
                ReleaseDC(Some(hwnd), self.window_dc);
                self.window_dc = HDC::default();
                return false;
            }
            rt.BeginDraw();
            rt.SetTransform(&translation!(0.0, 0.0));
        }
        self.clips = 0;
        self.layers = 0;
        true
    }
    /// Ends the frame and shows it; a lost GPU device is dropped and made again on the next paint.
    pub fn end(&mut self) {
        if self.rt.is_none() {
            return;
        }
        while self.clips > 0 {
            self.unclip();
        }
        self.sweep_pictures();
        let rt = self.rt.as_ref().expect("checked above");
        // SAFETY: a frame begun in `begin`; the DC it bound is released here.
        let result = unsafe { rt.EndDraw(None, None) };
        if let Some(hwnd) = self.hwnd
            && !self.window_dc.is_invalid()
        {
            // SAFETY: the DC `begin` got for this window; what `keep` clipped out is clipped in again first.
            unsafe {
                if self.kept {
                    SelectClipRgn(self.window_dc, None);
                }
                ReleaseDC(Some(hwnd), self.window_dc);
            }
        }
        self.window_dc = HDC::default();
        self.kept = false;
        if matches!(&result, Err(e) if e.code() == D2DERR_RECREATE_TARGET) {
            // The GPU was reset or changed: draw the frame again on a new target.
            self.drop_target();
            if let Some(hwnd) = self.hwnd {
                // SAFETY: asks the window to paint again.
                let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
            }
        }
    }
    /// Leaves `rc` (window coordinates) of a window canvas as the window last showed it: this frame's drawing does not
    /// reach it. Between `begin` and `end`; the frame reaches the window through the DC's clip, as the controls'
    /// rectangles stay clear.
    pub fn keep(&mut self, rc: &RECT) {
        if self.hwnd.is_none() || self.window_dc.is_invalid() {
            return;
        }
        // SAFETY: the DC `begin` got for this frame; `end` clips it in again before releasing it.
        unsafe {
            let _ = ExcludeClipRect(self.window_dc, rc.left, rc.top, rc.right, rc.bottom);
        }
        self.kept = true;
    }
    /// A canvas over a GDI device context for one paint, with (0, 0) at `rc`'s top left. End it with `end_dc`.
    pub fn begin_dc(hdc: HDC, rc: &RECT) -> Option<Canvas> {
        let mut cv = DC_CANVAS.with(|c| c.borrow_mut().take()).unwrap_or_else(|| Canvas::empty(None));
        if !cv.ensure_target() {
            DC_CANVAS.with(|c| *c.borrow_mut() = Some(cv));
            return None;
        }
        let rt = cv.rt.as_ref().expect("ensure_target made it");
        // SAFETY: the caller's DC is valid for the paint; the frame is ended in `end_dc`.
        unsafe {
            if rt.BindDC(hdc, rc).is_err() {
                DC_CANVAS.with(|c| *c.borrow_mut() = Some(cv));
                return None;
            }
            rt.BeginDraw();
            rt.SetTransform(&translation!(0.0, 0.0));
        }
        cv.clips = 0;
        cv.layers = 0;
        Some(cv)
    }
    /// Ends a borrowed paint; the canvas (and the pictures it holds) is kept for the next one.
    pub fn end_dc(mut self) {
        if self.rt.is_some() {
            while self.clips > 0 {
                self.unclip();
            }
            self.sweep_pictures();
            let rt = self.rt.as_ref().expect("checked above");
            // SAFETY: a frame begun in `begin_dc`.
            if matches!(unsafe { rt.EndDraw(None, None) }, Err(e) if e.code() == D2DERR_RECREATE_TARGET) {
                self.drop_target();
            }
        }
        DC_CANVAS.with(|c| *c.borrow_mut() = Some(self));
    }

    /// Clips drawing to a rectangle, in the canvas's own coordinates; clips nest.
    pub fn clip(&mut self, rc: &RECT) {
        let Some(rt) = &self.rt else { return };
        if self.clips >= MAX_CLIPS {
            return;
        }
        // SAFETY: inside a frame on a live target.
        unsafe { rt.PushAxisAlignedClip(&rectf(rc), D2D1_ANTIALIAS_MODE_ALIASED) };
        self.clips += 1;
    }
    /// Clips to a rounded rectangle, anti-aliased, as `overflow-hidden rounded-full` does.
    pub fn clip_round(&mut self, rc: &RECT, radius: i32) {
        if self.rt.is_none() || self.clips >= MAX_CLIPS {
            return;
        }
        let rr = D2D1_ROUNDED_RECT { rect: rectf(rc), radiusX: radius as f32, radiusY: radius as f32 };
        // SAFETY: a live factory.
        let shape = d2d().and_then(|d| unsafe { d.CreateRoundedRectangleGeometry(&rr) }.ok());
        let Some(shape) = shape else {
            self.clip(rc);
            return;
        };
        let Ok(mask) = shape.cast::<ID2D1Geometry>() else {
            self.clip(rc);
            return;
        };
        let params = D2D1_LAYER_PARAMETERS {
            contentBounds: D2D_RECT_F { left: -f32::MAX, top: -f32::MAX, right: f32::MAX, bottom: f32::MAX },
            geometricMask: ManuallyDrop::new(Some(mask)),
            maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
            maskTransform: translation!(0.0, 0.0),
            opacity: 1.0,
            opacityBrush: ManuallyDrop::new(None),
            layerOptions: D2D1_LAYER_OPTIONS_NONE,
        };
        let rt = self.rt.as_ref().expect("checked above");
        // SAFETY: inside a frame; the layer takes its own reference to the mask.
        unsafe { rt.PushLayer(&params, None::<&ID2D1Layer>) };
        // The parameters' reference is ours to let go.
        drop(ManuallyDrop::into_inner(params.geometricMask));
        self.layers |= 1 << self.clips;
        self.clips += 1;
    }
    /// Ends the innermost clip.
    pub fn unclip(&mut self) {
        let Some(rt) = &self.rt else { return };
        if self.clips <= 0 {
            return;
        }
        self.clips -= 1;
        // SAFETY: pops what clip or clip_round pushed in this frame.
        unsafe {
            if self.layers & (1 << self.clips) != 0 {
                rt.PopLayer();
                self.layers &= !(1 << self.clips);
            } else {
                rt.PopAxisAlignedClip();
            }
        }
    }
    /// Moves the origin: what is drawn at (0, 0) lands at (dx, dy).
    pub fn offset(&mut self, dx: i32, dy: i32) {
        if let Some(rt) = &self.rt {
            // SAFETY: a live target.
            unsafe { rt.SetTransform(&translation!(dx as f32, dy as f32)) };
        }
    }

    // MARK: - Shapes

    /// The target and the brush set to `c`, when the canvas can draw.
    fn paint(&self, c: Color) -> Option<(&ID2D1DCRenderTarget, &ID2D1SolidColorBrush)> {
        let (rt, brush) = (self.rt.as_ref()?, self.brush.as_ref()?);
        let color = D2D1_COLOR_F {
            r: (c & 0xFF) as f32 / 255.0,
            g: ((c >> 8) & 0xFF) as f32 / 255.0,
            b: ((c >> 16) & 0xFF) as f32 / 255.0,
            a: 1.0,
        };
        // SAFETY: a live brush.
        unsafe { brush.SetColor(&color) };
        Some((rt, brush))
    }
    fn ready(&self) -> bool {
        self.rt.is_some() && self.brush.is_some()
    }

    /// Fills a rectangle; an empty one draws nothing.
    pub fn fill_rect(&mut self, rc: &RECT, color: Color) {
        if rc.right <= rc.left || rc.bottom <= rc.top {
            return;
        }
        if let Some((rt, brush)) = self.paint(color) {
            // SAFETY: drawing inside a frame.
            unsafe { rt.FillRectangle(&rectf(rc), brush) };
        }
    }
    fn fill_round(&self, l: f32, t: f32, r: f32, b: f32, radius: f32, color: Color) {
        if r <= l || b <= t {
            return;
        }
        let radius = radius.min((r - l).min(b - t) / 2.0);
        let Some((rt, brush)) = self.paint(color) else { return };
        let rect = D2D_RECT_F { left: l, top: t, right: r, bottom: b };
        // SAFETY: drawing inside a frame.
        unsafe {
            if radius <= 0.0 {
                rt.FillRectangle(&rect, brush);
            } else {
                rt.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect, radiusX: radius, radiusY: radius }, brush);
            }
        }
    }
    /// A rounded rectangle in ill with a 1px order (the same colour for none); the radius is clamped to fit.
    pub fn fill_round_rect(&mut self, rc: &RECT, radius: i32, fill: Color, border: Color) {
        if !self.ready() {
            return;
        }
        // A 1px border is the outer shape in the border colour with the inner shape filled over it, so it stays crisp.
        let (l, t, r, b) = (rc.left as f32, rc.top as f32, rc.right as f32, rc.bottom as f32);
        if border == fill {
            self.fill_round(l, t, r, b, radius as f32, fill);
        } else {
            self.fill_round(l, t, r, b, radius as f32, border);
            self.fill_round(l + 1.0, t + 1.0, r - 1.0, b - 1.0, radius as f32 - 1.0, fill);
        }
    }
    /// A filled circle. Circles are centred on the middle of pixel (cx, cy) and span 2 × radius + 1 pixels, as the GDI+ ones did.
    pub fn fill_circle(&mut self, cx: i32, cy: i32, radius: i32, fill: Color) {
        let Some((rt, brush)) = self.paint(fill) else { return };
        let r = radius as f32 + 0.5;
        let e = D2D1_ELLIPSE { point: point!(cx as f32 + 0.5, cy as f32 + 0.5), radiusX: r, radiusY: r };
        // SAFETY: drawing inside a frame.
        unsafe { rt.FillEllipse(&e, brush) };
    }
    /// A ring width pixels thick inside the circle ill_circle would fill.
    pub fn stroke_circle(&mut self, cx: i32, cy: i32, radius: i32, color: Color, width: i32) {
        let Some((rt, brush)) = self.paint(color) else { return };
        let r = radius as f32 + 0.5 - width as f32 / 2.0;
        let e = D2D1_ELLIPSE { point: point!(cx as f32 + 0.5, cy as f32 + 0.5), radiusX: r, radiusY: r };
        // SAFETY: drawing inside a frame.
        unsafe { rt.DrawEllipse(&e, brush, width as f32, None::<&ID2D1StrokeStyle>) };
    }
    /// An arc of a ring centred on the stroke: degrees clockwise from three o'clock.
    pub fn stroke_arc(&mut self, cx: i32, cy: i32, radius: i32, color: Color, width: i32, start: f64, sweep: f64) {
        if sweep <= 0.0 {
            return;
        }
        let Some((rt, brush)) = self.paint(color) else { return };
        let (cxf, cyf, rf) = (cx as f64, cy as f64, radius as f64);
        if sweep >= 360.0 {
            let e = D2D1_ELLIPSE { point: point!(cx as f32, cy as f32), radiusX: radius as f32, radiusY: radius as f32 };
            // SAFETY: drawing inside a frame.
            unsafe { rt.DrawEllipse(&e, brush, width as f32, None::<&ID2D1StrokeStyle>) };
            return;
        }
        let rad = std::f64::consts::PI / 180.0;
        let a = point!((cxf + rf * (start * rad).cos()) as f32, (cyf + rf * (start * rad).sin()) as f32);
        let b = point!((cxf + rf * ((start + sweep) * rad).cos()) as f32, (cyf + rf * ((start + sweep) * rad).sin()) as f32);
        let Some(d2d) = d2d() else { return };
        // SAFETY: a geometry built and drawn inside a frame; each object is released when dropped.
        unsafe {
            let Ok(path) = d2d.CreatePathGeometry() else { return };
            let Ok(sink) = path.Open() else { return };
            sink.BeginFigure(a, D2D1_FIGURE_BEGIN_HOLLOW);
            sink.AddArc(&D2D1_ARC_SEGMENT {
                point: b,
                size: D2D_SIZE_F { width: radius as f32, height: radius as f32 },
                rotationAngle: 0.0,
                sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                arcSize: if sweep > 180.0 { D2D1_ARC_SIZE_LARGE } else { D2D1_ARC_SIZE_SMALL },
            });
            sink.EndFigure(D2D1_FIGURE_END_OPEN);
            let _ = sink.Close();
            rt.DrawGeometry(&path, brush, width as f32, None::<&ID2D1StrokeStyle>);
        }
    }
    /// Lines are 1px and leave out their last pixel, as GDI's LineTo does; straight ones are filled rectangles, so
    /// they stay sharp.
    pub fn draw_line(&mut self, x1: i32, y1: i32, x2: i32, y2: i32, color: Color) {
        if !self.ready() {
            return;
        }
        if y1 == y2 {
            let r = RECT { left: if x1 < x2 { x1 } else { x2 + 1 }, top: y1, right: if x1 < x2 { x2 } else { x1 + 1 }, bottom: y1 + 1 };
            self.fill_rect(&r, color);
            return;
        }
        if x1 == x2 {
            let r = RECT { left: x1, top: if y1 < y2 { y1 } else { y2 + 1 }, right: x1 + 1, bottom: if y1 < y2 { y2 } else { y1 + 1 } };
            self.fill_rect(&r, color);
            return;
        }
        let Some((rt, brush)) = self.paint(color) else { return };
        // SAFETY: drawing inside a frame.
        unsafe {
            rt.DrawLine(
                point!(x1 as f32 + 0.5, y1 as f32 + 0.5),
                point!(x2 as f32 + 0.5, y2 as f32 + 0.5),
                brush,
                1.0,
                None::<&ID2D1StrokeStyle>,
            )
        };
    }
    /// Three on, three off, as a browser dashes a 1px border.
    pub fn draw_dashed_line(&mut self, x1: i32, y1: i32, x2: i32, y2: i32, color: Color) {
        let _ = y2;
        let step = px(3).max(1);
        let mut x = x1;
        while x < x2 {
            let r = RECT { left: x, top: y1, right: (x + step).min(x2), bottom: y1 + 1 };
            self.fill_rect(&r, color);
            x += step * 2;
        }
    }
    /// A line `width` pixels thick with round ends, through the centres of its end pixels.
    pub fn draw_thick_line(&mut self, x1: i32, y1: i32, x2: i32, y2: i32, color: Color, width: i32) {
        let style = stroke_style(false);
        let Some((rt, brush)) = self.paint(color) else { return };
        // SAFETY: drawing inside a frame.
        unsafe {
            rt.DrawLine(
                point!(x1 as f32 + 0.5, y1 as f32 + 0.5),
                point!(x2 as f32 + 0.5, y2 as f32 + 0.5),
                brush,
                width as f32,
                style.as_ref(),
            )
        };
    }
    /// A checked checkbox's tick, drawn in the middle of its box.
    pub fn draw_check_mark(&mut self, rc: &RECT, color: Color) {
        let style = stroke_style(false);
        let Some((rt, brush)) = self.paint(color) else { return };
        // A tick in the middle of the box, as the dashboard's checked checkbox draws it: the font's ✓ sits by its
        // line box.
        let (w, h, x, y) = ((rc.right - rc.left) as f32, (rc.bottom - rc.top) as f32, rc.left as f32, rc.top as f32);
        let a = point!(x + w * 0.24, y + h * 0.52);
        let b = point!(x + w * 0.42, y + h * 0.70);
        let c = point!(x + w * 0.76, y + h * 0.32);
        let Some(d2d) = d2d() else { return };
        // SAFETY: a geometry built and drawn inside a frame.
        unsafe {
            let Ok(path) = d2d.CreatePathGeometry() else { return };
            let Ok(sink) = path.Open() else { return };
            sink.BeginFigure(a, D2D1_FIGURE_BEGIN_HOLLOW);
            sink.AddLine(b);
            sink.AddLine(c);
            sink.EndFigure(D2D1_FIGURE_END_OPEN);
            let _ = sink.Close();
            rt.DrawGeometry(&path, brush, (w * 0.13).max(1.5), style.as_ref());
        }
    }
    /// A 1px dotted outline of a rounded rectangle.
    pub fn stroke_dotted_round_rect(&mut self, rc: &RECT, radius: i32, color: Color) {
        let style = stroke_style(true);
        let Some((rt, brush)) = self.paint(color) else { return };
        let rect = D2D_RECT_F {
            left: rc.left as f32 + 0.5,
            top: rc.top as f32 + 0.5,
            right: rc.right as f32 - 0.5,
            bottom: rc.bottom as f32 - 0.5,
        };
        let rr = D2D1_ROUNDED_RECT { rect, radiusX: radius as f32, radiusY: radius as f32 };
        // SAFETY: drawing inside a frame.
        unsafe { rt.DrawRoundedRectangle(&rr, brush, 1.0, style.as_ref()) };
    }

    // MARK: - Pictures

    /// The slot for a tile: the one that holds it, else a free one, else the least recently drawn; over the budget,
    /// older tiles go as well. A slot that held another tile comes back empty.
    fn picture_slot(&mut self, key: u64, x: i32, y: i32, bytes: usize) -> usize {
        let stamp = self.stamp;
        let (mut found, mut oldest, mut held) = (None, 0usize, 0usize);
        for (i, t) in self.tiles.iter().enumerate() {
            if t.bitmap.is_some() && t.key == key && t.x == x && t.y == y {
                return i;
            }
            if t.bitmap.is_none() {
                found = found.or(Some(i));
                continue;
            }
            held += t.bytes;
            let o = &self.tiles[oldest];
            if o.bitmap.is_none() || stamp.wrapping_sub(t.stamp) > stamp.wrapping_sub(o.stamp) {
                oldest = i;
            }
        }
        for (i, t) in self.tiles.iter_mut().enumerate() {
            if held + bytes <= PICTURE_BUDGET {
                break;
            }
            if t.bitmap.is_none() || t.stamp == stamp {
                continue;
            }
            held -= t.bytes;
            t.bitmap = None;
            t.bytes = 0;
            found = found.or(Some(i));
        }
        found.unwrap_or_else(|| {
            let t = &mut self.tiles[oldest];
            t.bitmap = None;
            t.bytes = 0;
            oldest
        })
    }

    /// Draws the whole picture scaled into `rc`, smoothed when that is smaller than the picture.
    pub fn draw_picture(&mut self, picture: &Picture, rc: &RECT) {
        let p = picture;
        let has_pixels = p.width > 0 && p.height > 0 && p.pixels.len() >= p.width as usize * p.height as usize * 4;
        if !self.ready() || !has_pixels || rc.right <= rc.left || rc.bottom <= rc.top {
            return;
        }
        self.stamp = self.stamp.wrapping_add(1);
        let rt = self.rt.clone().expect("ready");
        // SAFETY: a live target.
        let mut side = unsafe { rt.GetMaximumBitmapSize() } as i32;
        if side <= 0 || side > PICTURE_TILE_SIDE {
            side = PICTURE_TILE_SIDE;
        }
        let sx = (rc.right - rc.left) as f32 / p.width as f32;
        let sy = (rc.bottom - rc.top) as f32 / p.height as f32;
        let dc = rt.cast::<ID2D1DeviceContext>().ok();
        let props = D2D1_BITMAP_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
            dpiX: 96.0,
            dpiY: 96.0,
        };
        let mut y = 0;
        while y < p.height {
            let mut x = 0;
            while x < p.width {
                let w = (p.width - x).min(side);
                let h = (p.height - y).min(side);
                let bytes = w as usize * h as usize * 4;
                let slot = self.picture_slot(p.key, x, y, bytes);
                let stamp = self.stamp;
                let t = &mut self.tiles[slot];
                if t.bitmap.is_none() {
                    let first = (y as usize * p.width as usize + x as usize) * 4;
                    let size = D2D_SIZE_U { width: w as u32, height: h as u32 };
                    // SAFETY: `first` and the pitch stay inside the pixels (checked above); the bitmap copies them.
                    match unsafe { rt.CreateBitmap(size, Some(p.pixels[first..].as_ptr().cast()), p.width as u32 * 4, &props) } {
                        Ok(b) => {
                            t.bitmap = Some(b);
                            t.key = p.key;
                            t.x = x;
                            t.y = y;
                            t.bytes = bytes;
                        }
                        Err(_) => {
                            x += side;
                            continue;
                        }
                    }
                }
                t.stamp = stamp;
                t.drawn = true;
                // Tiles meet on whole source pixels, so their scaled edges are computed from the same numbers.
                let to = D2D_RECT_F {
                    left: rc.left as f32 + x as f32 * sx,
                    top: rc.top as f32 + y as f32 * sy,
                    right: rc.left as f32 + (x + w) as f32 * sx,
                    bottom: rc.top as f32 + (y + h) as f32 * sy,
                };
                let bitmap = t.bitmap.as_ref().expect("made above");
                // SAFETY: drawing inside a frame.
                unsafe {
                    match &dc {
                        Some(dc) if sx < 0.99 || sy < 0.99 => {
                            dc.DrawBitmap(bitmap, Some(&to), 1.0, D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC, None, None)
                        }
                        _ => rt.DrawBitmap(bitmap, Some(&to), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None),
                    }
                }
                x += side;
            }
            y += side;
        }
    }

    // MARK: - Text

    /// Draws UTF-16 text (DT_ flags as for DrawText); returns the height drawn.
    pub fn draw_textw(&mut self, text: &[u16], rc: &mut RECT, f: FontId, color: Color, flags: TextFlags) -> i32 {
        let text = until_nul(text);
        if !self.ready() || text.is_empty() {
            return 0;
        }
        let Some(font) = font_of(f) else { return 0 };
        let single = flags & DT_SINGLELINE != 0;
        let one: Vec<u16>;
        let text = if single && text.iter().any(|&c| c == b'\r' as u16 || c == b'\n' as u16) {
            one = text.iter().map(|&c| if c == b'\r' as u16 || c == b'\n' as u16 { b' ' as u16 } else { c }).collect();
            &one[..]
        } else {
            text
        };
        let (w, h) = ((rc.right - rc.left) as f32, (rc.bottom - rc.top) as f32);
        let Some(l) = flags_layout(&font, text, w, flags) else { return 0 };
        // SAFETY: a live layout and trimming sign.
        unsafe {
            let align = if flags & DT_CENTER != 0 {
                DWRITE_TEXT_ALIGNMENT_CENTER
            } else if flags & DT_RIGHT != 0 {
                DWRITE_TEXT_ALIGNMENT_TRAILING
            } else {
                DWRITE_TEXT_ALIGNMENT_LEADING
            };
            let _ = l.SetTextAlignment(align);
            if flags & (DT_END_ELLIPSIS | DT_WORD_ELLIPSIS | DT_PATH_ELLIPSIS) != 0 {
                let granularity = if flags & DT_WORD_ELLIPSIS != 0 {
                    DWRITE_TRIMMING_GRANULARITY_WORD
                } else {
                    DWRITE_TRIMMING_GRANULARITY_CHARACTER
                };
                let mut trim = DWRITE_TRIMMING { granularity, delimiter: 0, delimiterCount: 0 };
                // A path keeps its last part (the file name) after the ellipsis.
                if flags & DT_PATH_ELLIPSIS != 0 {
                    trim.delimiter = '/' as u32;
                    trim.delimiterCount = 1;
                }
                let _ = l.SetTrimming(&trim, font.ellipsis.as_ref());
            }
        }
        let m = metrics(&l).unwrap_or_default();
        let text_h = m.height.round() as i32;
        let mut y = 0f32;
        if single && flags & DT_VCENTER != 0 {
            y = ((h as i32 - text_h) / 2) as f32;
        } else if single && flags & DT_BOTTOM != 0 {
            y = h - text_h as f32;
        }
        let overflows = m.left < -0.5
            || m.left + m.widthIncludingTrailingWhitespace > w + 0.5
            || y < 0.0
            || y + text_h as f32 > h + 0.5;
        let clip = flags & DT_NOCLIP == 0 && overflows;
        if clip {
            self.clip(rc);
        }
        let options = if self.color_fonts && wants_color(text) {
            D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT
        } else {
            D2D1_DRAW_TEXT_OPTIONS_NONE
        };
        if let Some((rt, brush)) = self.paint(color) {
            // SAFETY: drawing inside a frame.
            unsafe { rt.DrawTextLayout(point!(rc.left as f32, rc.top as f32 + y), &l, brush, options) };
        }
        if clip {
            self.unclip();
        }
        y as i32 + text_h
    }
}

/// Round-capped or dotted strokes, made once per thread.
fn stroke_style(dotted: bool) -> Option<ID2D1StrokeStyle> {
    let index = dotted as usize;
    if let Some(s) = STROKES.with(|s| s.borrow()[index].clone()) {
        return Some(s);
    }
    let d2d = d2d()?;
    let props = if dotted {
        D2D1_STROKE_STYLE_PROPERTIES {
            startCap: D2D1_CAP_STYLE_FLAT,
            endCap: D2D1_CAP_STYLE_FLAT,
            dashCap: D2D1_CAP_STYLE_FLAT,
            lineJoin: D2D1_LINE_JOIN_MITER,
            miterLimit: 10.0,
            dashStyle: D2D1_DASH_STYLE_CUSTOM,
            dashOffset: 0.0,
        }
    } else {
        D2D1_STROKE_STYLE_PROPERTIES {
            startCap: D2D1_CAP_STYLE_ROUND,
            endCap: D2D1_CAP_STYLE_ROUND,
            dashCap: D2D1_CAP_STYLE_FLAT,
            lineJoin: D2D1_LINE_JOIN_MITER,
            miterLimit: 10.0,
            dashStyle: D2D1_DASH_STYLE_SOLID,
            dashOffset: 0.0,
        }
    };
    const DOTS: [f32; 2] = [1.0, 1.0];
    // SAFETY: a live factory; the dashes are copied.
    let style = unsafe { d2d.CreateStrokeStyle(&props, if dotted { Some(&DOTS[..]) } else { None }) }.ok()?;
    STROKES.with(|s| s.borrow_mut()[index] = Some(style.clone()));
    Some(style)
}

/// Emoji proper (📊 🗑, past the basic plane, or asked for with U+FE0F) draw in colour, as a browser draws them; the
/// symbols the app tints as glyphs (✳ ⏹ ✎ ☑) keep the text's colour, since emoji is not their default presentation.
fn wants_color(text: &[u16]) -> bool {
    text.iter().any(|&c| (0xD800..=0xDBFF).contains(&c) || c == 0xFE0F)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    #[test]
    fn text_width_grows_with_the_text() {
        crate::theme::theme_init();
        let a = text_width("a", FontId::Body);
        let ab = text_width("ab", FontId::Body);
        let long = text_width("a longer line of words", FontId::Body);
        assert!(a > 0);
        assert!(ab > a);
        assert!(long > ab);
        assert_eq!(text_width("", FontId::Body), 0);
        // The same text measures the same from the cache, and a larger font is wider.
        assert_eq!(text_width("a longer line of words", FontId::Body), long);
        assert!(text_width("a longer line of words", FontId::LargeTitle) > long);
        assert_eq!(textw_width(&wide("ab"), FontId::Body), ab);
        // A NUL ends the text, as a C string's would.
        let mut z = wide("ab");
        z.push(0);
        z.extend(wide("cdef"));
        assert_eq!(textw_extent(FontId::Body, &z), ab);
    }

    #[test]
    fn fonts_are_made_on_first_measure() {
        // No theme_init on this thread: measuring makes the fonts by itself.
        assert!(font_height(FontId::Body) > 0);
        assert!(text_width("x", FontId::Caption) > 0);
    }

    #[test]
    fn measure_text_wraps_at_the_width() {
        crate::theme::theme_init();
        let line = font_height(FontId::Body);
        assert!(line > 0);
        let text = "one two three four five six seven eight nine ten";
        assert_eq!(measure_text(text, 0, FontId::Body, 0), line);
        assert_eq!(measure_text(text, 40, FontId::Body, DT_SINGLELINE), line);
        let narrow = measure_text(text, 60, FontId::Body, DT_WORDBREAK);
        assert!(narrow >= line * 3, "{narrow} for lines of {line}");
        assert_eq!(measure_text("", 100, FontId::Body, DT_WORDBREAK), line);
        assert_eq!(measure_text("a\nb", 0, FontId::Body, 0), line * 2);
    }

    #[test]
    fn textw_fit_counts_what_fits() {
        crate::theme::theme_init();
        let text = wide("abcdefghij");
        assert_eq!(textw_fit(FontId::Body, &text, 100000), text.len());
        assert_eq!(textw_fit(FontId::Body, &text, 0), 0);
        assert_eq!(textw_fit(FontId::Body, &[], 100), 0);
        let four = textw_extent(FontId::Body, &text[..4]);
        assert_eq!(textw_fit(FontId::Body, &text, four), 4);
        assert!(textw_fit(FontId::Body, &text, four - 1) < 4);
    }

    #[test]
    fn textw_fit_never_splits_a_surrogate_pair() {
        crate::theme::theme_init();
        // "a😀b😀c": each emoji is a pair of UTF-16 units.
        let text = wide("a\u{1F600}b\u{1F600}c");
        assert_eq!(text.len(), 7);
        for width in 0..=textw_extent(FontId::Body, &text) + 2 {
            let k = textw_fit(FontId::Body, &text, width);
            assert!(k <= text.len());
            if k > 0 && k < text.len() {
                assert!(!(0xD800..=0xDBFF).contains(&text[k - 1]), "split a pair at {k} for width {width}");
                assert!(!(0xDC00..=0xDFFF).contains(&text[k]), "split a pair at {k} for width {width}");
            }
        }
        for font in [FontId::Emoji, FontId::Caption] {
            for width in 0..60 {
                let k = textw_fit(font, &text, width);
                assert!(k == text.len() || !(0xDC00..=0xDFFF).contains(&text[k]));
            }
        }
    }

    #[test]
    fn a_canvas_without_a_target_draws_nothing() {
        crate::theme::theme_init();
        let mut cv = Canvas::empty(None);
        assert!(!cv.begin());
        let mut rc = RECT { left: 0, top: 0, right: 10, bottom: 10 };
        cv.fill_rect(&rc, 0);
        cv.clip(&rc);
        cv.unclip();
        assert_eq!(cv.draw_textw(&wide("x"), &mut rc, FontId::Body, 0, 0), 0);
        cv.end();
    }
}
