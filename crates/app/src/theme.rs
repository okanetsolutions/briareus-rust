//! Port of app/theme.c and app/theme.h: the dashboard's own look, dark or light as Windows' app mode says. Its palette
//! (canvas, sidebar, raise, field, sunken, line, ink, muted, accent), its pixel sizes for Segoe UI and Cascadia Code,
//! the composite drawing helpers the screens share (text, glyphs, status dots, badges, chips), and formatting.
//! The colours and type are briareus-contracts' tokens, in [`crate::tokens`].
//!
//! Primitive drawing lives on [`Canvas`] (canvas.rs); this module adds the composite helpers as a second `impl Canvas`
//! block, so every drawing call reads `cv.draw_text(..)`, `cv.fill_rect(..)`. Measuring needs no canvas.
//!
//! The palette is per UI thread (each test thread has its own): read it with [`theme()`], which copies it.
//
// CONTRACT (app-foundation skeleton): the signatures below are fixed; bodies marked `todo!` are filled by the port.

use crate::canvas::Canvas;
use std::cell::Cell;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Gdi::HFONT;

/// A Win32 COLORREF: 0x00BBGGRR.
pub type Color = u32;

/// `RGB(r, g, b)`.
pub const fn rgb(r: u8, g: u8, b: u8) -> Color {
    r as u32 | (g as u32) << 8 | (b as u32) << 16
}
/// A token's 0xRRGGBB as a COLORREF.
pub const fn rgb_hex(hex: u32) -> Color {
    rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

/// DrawText flags (`DT_*`), as `draw_text`, `measure_text` and the doc's text items take them. Same values as Win32.
pub type TextFlags = u32;
pub const DT_TOP: TextFlags = 0x0000;
pub const DT_LEFT: TextFlags = 0x0000;
pub const DT_CENTER: TextFlags = 0x0001;
pub const DT_RIGHT: TextFlags = 0x0002;
pub const DT_VCENTER: TextFlags = 0x0004;
pub const DT_BOTTOM: TextFlags = 0x0008;
pub const DT_WORDBREAK: TextFlags = 0x0010;
pub const DT_SINGLELINE: TextFlags = 0x0020;
pub const DT_EXPANDTABS: TextFlags = 0x0040;
pub const DT_NOCLIP: TextFlags = 0x0100;
pub const DT_CALCRECT: TextFlags = 0x0400;
pub const DT_NOPREFIX: TextFlags = 0x0800;
pub const DT_EDITCONTROL: TextFlags = 0x2000;
pub const DT_PATH_ELLIPSIS: TextFlags = 0x4000;
pub const DT_END_ELLIPSIS: TextFlags = 0x8000;
pub const DT_WORD_ELLIPSIS: TextFlags = 0x40000;

/// The palette (C `Palette theme`). The dashboard's colour names, then the same colours under the names the screens
/// grew up with.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Palette {
    pub canvas: Color,
    pub sidebar: Color,
    pub raise: Color,
    pub field: Color,
    pub sunken: Color,
    pub line: Color,
    pub line_strong: Color,
    pub ink: Color,
    pub muted: Color,
    pub accent: Color,
    pub accent_dim: Color,
    pub ok: Color,
    pub warn: Color,
    pub danger: Color,
    pub on_accent: Color,
    pub dot: Color,
    /// The pane scrollbar's thumb (`::-webkit-scrollbar-thumb`).
    pub thumb: Color,
    pub background: Color,
    pub surface: Color,
    pub elevated: Color,
    pub bubble: Color,
    pub border: Color,
    pub code: Color,
    pub success: Color,
    pub warning: Color,
    pub text: Color,
    pub secondary: Color,
    pub tertiary: Color,
    pub white: Color,
    pub dark: bool,
}

thread_local! {
    static THEME: Cell<Palette> = Cell::new(Palette::default());
    static DPI: Cell<i32> = const { Cell::new(96) };
}

/// The current palette (a copy). All zeros until [`theme_init`].
pub fn theme() -> Palette {
    THEME.with(Cell::get)
}
/// Replaces the palette; for theme.rs itself and tests.
pub fn set_theme(palette: Palette) {
    THEME.with(|t| t.set(palette));
}

/// The type styles (C `FontId`). `FONT_X` is `FontId::X` in UpperCamelCase.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[repr(u8)]
pub enum FontId {
    #[default]
    Body,
    BodyMedium,
    BodySemibold,
    Headline,
    Subheadline,
    SubheadlineSemibold,
    Title3,
    LargeTitle,
    Callout,
    Footnote,
    Caption,
    CaptionMedium,
    CaptionSemibold,
    Caption2,
    BodyItalic,
    CalloutItalic,
    FootnoteSemibold,
    SubheadlineItalic,
    Mono,
    MonoSmall,
    MonoCaption2,
    Icon,
    IconSmall,
    IconLarge,
    IconHuge,
    SerifMonogram,
    /// 10px: severity tags, badge counts.
    TinySemibold,
    /// 23px semibold: a pull request's title.
    Title,
    /// 22px semibold: dashboard tiles.
    Stat,
    /// The dashboard's glyphs (📊 🏙 ⚑ ✎ ⚡ ▶ …).
    Emoji,
    EmojiLarge,
    EmojiHuge,
}
pub const FONT_COUNT: usize = FontId::EmojiHuge as usize + 1;

impl FontId {
    pub const ALL: [FontId; FONT_COUNT] = [
        FontId::Body,
        FontId::BodyMedium,
        FontId::BodySemibold,
        FontId::Headline,
        FontId::Subheadline,
        FontId::SubheadlineSemibold,
        FontId::Title3,
        FontId::LargeTitle,
        FontId::Callout,
        FontId::Footnote,
        FontId::Caption,
        FontId::CaptionMedium,
        FontId::CaptionSemibold,
        FontId::Caption2,
        FontId::BodyItalic,
        FontId::CalloutItalic,
        FontId::FootnoteSemibold,
        FontId::SubheadlineItalic,
        FontId::Mono,
        FontId::MonoSmall,
        FontId::MonoCaption2,
        FontId::Icon,
        FontId::IconSmall,
        FontId::IconLarge,
        FontId::IconHuge,
        FontId::SerifMonogram,
        FontId::TinySemibold,
        FontId::Title,
        FontId::Stat,
        FontId::Emoji,
        FontId::EmojiLarge,
        FontId::EmojiHuge,
    ];
}

/// Loads the palette and the fonts (at the current DPI). Idempotent; screens and tests call it before drawing.
pub fn theme_init() {
    todo!("theme_init")
}
/// Picks the dark or light palette from Windows' "Choose your app mode"; true when that changed the palette.
pub fn theme_refresh() -> bool {
    todo!("theme_refresh")
}
/// Rebuilds the fonts for a DPI; the app has one DPI at a time, the main window's.
pub fn theme_set_dpi(dpi: i32) {
    DPI.with(|d| d.set(dpi));
}
pub fn theme_dpi() -> i32 {
    DPI.with(Cell::get)
}
/// Scales a 96-DPI length (`MulDiv(units, dpi, 96)`).
pub fn px(units: i32) -> i32 {
    let dpi = theme_dpi() as i64;
    let n = units as i64 * dpi;
    // MulDiv rounds half away from zero.
    (if n >= 0 { (n + 48) / 96 } else { (n - 48) / 96 }) as i32
}
/// The GDI font, for the Edit controls that draw their own text.
pub fn font(id: FontId) -> HFONT {
    let _ = id;
    todo!("font")
}
/// How tall an Edit control must be for one line of `font(id)` (GDI's cell, taller than `font_height`).
pub fn edit_line_height(id: FontId) -> i32 {
    let _ = id;
    todo!("edit_line_height")
}
/// The `.dot` colours: running/queued in the accent, idle green, waiting amber, failed red, the rest grey.
pub fn theme_status_color(status: &str) -> Color {
    let _ = status;
    todo!("theme_status_color")
}
/// `color` at `alpha` (0...1) over `background`.
pub fn blend(color: Color, background: Color, alpha: f64) -> Color {
    let channel = |shift: u32| {
        let c = ((color >> shift) & 0xFF) as f64;
        let b = ((background >> shift) & 0xFF) as f64;
        ((c * alpha + b * (1.0 - alpha)).round().clamp(0.0, 255.0) as u32) << shift
    };
    channel(0) | channel(8) | channel(16)
}

/// A decoded picture: 32-bit premultiplied BGRA rows, top-down. `key` names the pixels, so a canvas keeps what it sent
/// to the GPU for the next frame; pixels that change need a new key (picture.rs decodes and numbers them).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Picture {
    pub pixels: Vec<u8>,
    pub width: i32,
    pub height: i32,
    pub key: u64,
}

// MARK: - Composite drawing (theme.c)

impl Canvas {
    /// Draws UTF-8 text; DT_ flags as for DrawText (alignment, single line, word break, ellipses, no clip). Returns
    /// the height drawn.
    pub fn draw_text(&mut self, text: &str, rc: &mut RECT, f: FontId, color: Color, flags: TextFlags) -> i32 {
        let _ = (text, rc, f, color, flags);
        todo!("draw_text")
    }
    /// A Segoe Fluent Icons glyph (or any character) centred in a rectangle.
    pub fn draw_glyph(&mut self, glyph: char, rc: &RECT, f: FontId, color: Color) {
        let _ = (glyph, rc, f, color);
        todo!("draw_glyph")
    }
    /// The dashboard's 7px `.dot`.
    pub fn draw_status_dot(&mut self, cx: i32, cy: i32, status: &str) {
        let _ = (cx, cy, status);
        todo!("draw_status_dot")
    }
}

/// A small bordered tag (`rounded-[5px] border px-1.5 text-[11px] font-semibold`) in a colour; returns its
/// (width, height). `None` for the canvas measures only. `glyph` '\0' for none.
pub fn draw_badge(cv: Option<&mut Canvas>, x: i32, y: i32, glyph: char, text: &str, color: Color, background: Color) -> (i32, i32) {
    let _ = (cv, x, y, glyph, text, color, background);
    todo!("draw_badge")
}
/// A GitHub label as the board draws it: `rounded-full border px-1.5 text-[11px]`; returns its (width, height).
pub fn draw_chip(cv: Option<&mut Canvas>, x: i32, y: i32, name: &str, color: Color, background: Color) -> (i32, i32) {
    let _ = (cv, x, y, name, color, background);
    todo!("draw_chip")
}
/// The Claude-style working glyph for a tick.
pub fn working_glyph(tick: i32) -> &'static str {
    let _ = tick;
    todo!("working_glyph")
}
pub fn working_verb(tick: i32) -> &'static str {
    let _ = tick;
    todo!("working_verb")
}

// MARK: - Formatting (times are Unix seconds)

/// When a message was logged, as the dashboard prints it: the clock time.
pub fn format_event_time(when: i64) -> String {
    let _ = when;
    todo!("format_event_time")
}
pub fn format_relative(when: i64) -> String {
    let _ = when;
    todo!("format_relative")
}
pub fn format_duration_ms(ms: f64) -> String {
    let _ = ms;
    todo!("format_duration_ms")
}
pub fn format_date_abbrev(when: i64) -> String {
    let _ = when;
    todo!("format_date_abbrev")
}
pub fn format_clock(seconds: i32) -> String {
    let s = seconds.max(0);
    format!("{}:{:02}", s / 60, s % 60)
}
/// "19.1M", "839.1M", "42.9k": a token count as the dashboard abbreviates it.
pub fn format_tokens(n: f64) -> String {
    let _ = n;
    todo!("format_tokens")
}
/// "$33.35": a cost.
pub fn format_cost(usd: f64) -> String {
    format!("${usd:.2}")
}

/// Opens an http or https URL in the default browser; anything else is refused.
pub fn open_web_url(url: &str) {
    let _ = url;
    todo!("open_web_url")
}
pub fn copy_to_clipboard(owner: HWND, text: &str) {
    let _ = (owner, text);
    todo!("copy_to_clipboard")
}
/// A title bar in the palette's colours.
pub fn theme_apply_window(hwnd: HWND) {
    let _ = hwnd;
    todo!("theme_apply_window")
}
/// Scrollbars and controls in the palette's mode, dark where Windows offers it.
pub fn theme_apply_control(hwnd: HWND) {
    let _ = hwnd;
    todo!("theme_apply_control")
}
