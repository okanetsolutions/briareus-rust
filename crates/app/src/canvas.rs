//! Port of app/canvas.cpp and app/canvas.h: where the app draws. Direct2D on the GPU, with text laid out by
//! DirectWrite. Panes own a canvas bound to their window; the few GDI windows left (the main window's background,
//! the dialogs' frames and buttons) borrow one for a paint with [`Canvas::begin_dc`].
//!
//! Measuring needs no canvas: the DirectWrite factory is per thread and the free functions below use it, so a Doc
//! lays out (and tests measure) without a window.
//
// CONTRACT (app-foundation skeleton): the signatures below are fixed; bodies are filled by the port. The skeleton's
// measuring functions return a crude fixed-pitch estimate so other modules can be developed against them.

use crate::theme::{Color, FontId, Picture, TextFlags};
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Gdi::HDC;

/// A surface to draw on: a window's client area (`for_window`) or a GDI paint borrowed for a moment (`begin_dc`).
pub struct Canvas {
    _private: (),
}

/// Creates the Direct2D and DirectWrite factories for this thread; false when Windows has neither.
pub fn canvas_startup() -> bool {
    todo!("canvas_startup")
}
/// The DirectWrite format behind a FontId; `size` is in pixels at the current DPI. `face` is a family name.
pub fn canvas_set_font(id: FontId, face: &str, size: f32, weight: i32, italic: bool) {
    let _ = (id, face, size, weight, italic);
    todo!("canvas_set_font")
}

// MARK: - Measuring (no canvas needed)

/// Height the text needs at `width`, wrapped (DT_ flags as for DrawText).
pub fn measure_text(text: &str, width: i32, f: FontId, flags: TextFlags) -> i32 {
    let _ = flags;
    let per_line = (width / 7).max(1) as usize;
    let lines = text.split('\n').map(|l| l.chars().count().div_ceil(per_line).max(1)).sum::<usize>();
    lines as i32 * font_height(f)
}
pub fn text_width(text: &str, f: FontId) -> i32 {
    let _ = f;
    text.chars().count() as i32 * 7
}
pub fn textw_width(text: &[u16], f: FontId) -> i32 {
    textw_extent(f, text)
}
/// A line's height for the font, at the current DPI.
pub fn font_height(f: FontId) -> i32 {
    let _ = f;
    16
}
/// Width of the UTF-16 text, measured by DirectWrite.
pub fn textw_extent(f: FontId, text: &[u16]) -> i32 {
    let _ = f;
    text.len() as i32 * 7
}
/// How many of the first UTF-16 units fit in `width`; a cluster (a surrogate pair, an accent) is never split.
pub fn textw_fit(f: FontId, text: &[u16], width: i32) -> usize {
    let _ = f;
    ((width.max(0) / 7) as usize).min(text.len())
}

// MARK: - Canvas

impl Canvas {
    /// A canvas drawing to a window's client area, clipped around its child windows; its target is made on the first
    /// paint.
    pub fn for_window(hwnd: HWND) -> Canvas {
        let _ = hwnd;
        todo!("Canvas::for_window")
    }
    pub fn resize(&mut self, width: i32, height: i32) {
        let _ = (width, height);
        todo!("Canvas::resize")
    }
    /// Starts a frame; false when there is no target to draw on.
    pub fn begin(&mut self) -> bool {
        todo!("Canvas::begin")
    }
    /// Ends the frame and shows it; a lost GPU device is dropped and made again on the next paint.
    pub fn end(&mut self) {
        todo!("Canvas::end")
    }
    /// A canvas over a GDI device context for one paint, with (0, 0) at `rc`'s top left. End it with `end_dc`.
    pub fn begin_dc(hdc: HDC, rc: &RECT) -> Option<Canvas> {
        let _ = (hdc, rc);
        todo!("Canvas::begin_dc")
    }
    pub fn end_dc(self) {
        todo!("Canvas::end_dc")
    }

    /// Clips drawing to a rectangle, in the canvas's own coordinates; clips nest.
    pub fn clip(&mut self, rc: &RECT) {
        let _ = rc;
        todo!("clip")
    }
    /// Clips to a rounded rectangle, anti-aliased, as `overflow-hidden rounded-full` does.
    pub fn clip_round(&mut self, rc: &RECT, radius: i32) {
        let _ = (rc, radius);
        todo!("clip_round")
    }
    /// Ends the innermost clip.
    pub fn unclip(&mut self) {
        todo!("unclip")
    }
    /// Moves the origin: what is drawn at (0, 0) lands at (dx, dy).
    pub fn offset(&mut self, dx: i32, dy: i32) {
        let _ = (dx, dy);
        todo!("offset")
    }

    // Primitives (theme.h's drawing functions, implemented in canvas.cpp).
    pub fn fill_rect(&mut self, rc: &RECT, color: Color) {
        let _ = (rc, color);
        todo!("fill_rect")
    }
    pub fn fill_round_rect(&mut self, rc: &RECT, radius: i32, fill: Color, border: Color) {
        let _ = (rc, radius, fill, border);
        todo!("fill_round_rect")
    }
    pub fn fill_circle(&mut self, cx: i32, cy: i32, radius: i32, fill: Color) {
        let _ = (cx, cy, radius, fill);
        todo!("fill_circle")
    }
    pub fn stroke_circle(&mut self, cx: i32, cy: i32, radius: i32, color: Color, width: i32) {
        let _ = (cx, cy, radius, color, width);
        todo!("stroke_circle")
    }
    /// An arc of a ring centred on the stroke: degrees clockwise from three o'clock.
    pub fn stroke_arc(&mut self, cx: i32, cy: i32, radius: i32, color: Color, width: i32, start: f64, sweep: f64) {
        let _ = (cx, cy, radius, color, width, start, sweep);
        todo!("stroke_arc")
    }
    pub fn draw_line(&mut self, x1: i32, y1: i32, x2: i32, y2: i32, color: Color) {
        let _ = (x1, y1, x2, y2, color);
        todo!("draw_line")
    }
    pub fn draw_dashed_line(&mut self, x1: i32, y1: i32, x2: i32, y2: i32, color: Color) {
        let _ = (x1, y1, x2, y2, color);
        todo!("draw_dashed_line")
    }
    /// A line `width` pixels thick with round ends, through the centres of its end pixels.
    pub fn draw_thick_line(&mut self, x1: i32, y1: i32, x2: i32, y2: i32, color: Color, width: i32) {
        let _ = (x1, y1, x2, y2, color, width);
        todo!("draw_thick_line")
    }
    /// A checked checkbox's tick, drawn in the middle of its box.
    pub fn draw_check_mark(&mut self, rc: &RECT, color: Color) {
        let _ = (rc, color);
        todo!("draw_check_mark")
    }
    /// A 1px dotted outline of a rounded rectangle.
    pub fn stroke_dotted_round_rect(&mut self, rc: &RECT, radius: i32, color: Color) {
        let _ = (rc, radius, color);
        todo!("stroke_dotted_round_rect")
    }
    /// Draws the whole picture scaled into `rc`, smoothed when that is smaller than the picture.
    pub fn draw_picture(&mut self, picture: &Picture, rc: &RECT) {
        let _ = (picture, rc);
        todo!("draw_picture")
    }
    /// Draws UTF-16 text (DT_ flags as for DrawText); returns the height drawn.
    pub fn draw_textw(&mut self, text: &[u16], rc: &mut RECT, f: FontId, color: Color, flags: TextFlags) -> i32 {
        let _ = (text, rc, f, color, flags);
        todo!("draw_textw")
    }
}
