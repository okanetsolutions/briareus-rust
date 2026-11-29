//! Port of app/theme.c and app/theme.h: the dashboard's own look, dark or light as Windows' app mode says. Its palette
//! (canvas, sidebar, raise, field, sunken, line, ink, muted, accent), its pixel sizes for Segoe UI and Cascadia Code,
//! the composite drawing helpers the screens share (text, glyphs, status dots, badges, chips), and formatting.
//! The colours and type are briareus-contracts' tokens, in [`crate::tokens`].
//!
//! Primitive drawing lives on [`Canvas`] (canvas.rs); this module adds the composite helpers as a second `impl Canvas`
//! block, so every drawing call reads `cv.draw_text(..)`, `cv.fill_rect(..)`. Measuring needs no canvas.
//!
//! The palette is per UI thread (each test thread has its own): read it with [`theme()`], which copies it. So are the
//! DPI and the fonts made for it, GDI's and DirectWrite's.

use crate::canvas::{Canvas, canvas_set_font, canvas_startup, font_height, text_width};
use crate::tokens::{self, TextStyle, TokenPalette};
use briareus_core::strutil::{utf8_to_wide, wide_to_utf8};
use std::cell::{Cell, RefCell};
use std::sync::OnceLock;
use windows::Win32::Foundation::{FILETIME, HANDLE, HWND, RECT, SYSTEMTIME};
use windows::Win32::Graphics::Gdi::{
    CLEARTYPE_QUALITY, CreateFontIndirectW, DEFAULT_CHARSET, DeleteObject, GetDC, GetTextFaceW, GetTextMetricsW, HFONT,
    HGDIOBJ, LOGFONTW, OUT_TT_PRECIS, ReleaseDC, SelectObject, TEXTMETRICW,
};
use windows::core::{BOOL, PCWSTR, w};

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

/// The GDI fonts of a thread, deleted with it (each test thread makes its own, and GDI's handles are few).
struct GdiFonts {
    built: bool,
    fonts: [HFONT; FONT_COUNT],
    /// edit_line_height's answers, measured once per font.
    edit_heights: [i32; FONT_COUNT],
}
impl GdiFonts {
    fn delete(&mut self) {
        for f in &mut self.fonts {
            if !f.is_invalid() {
                // SAFETY: a font this thread made and no DC still has selected.
                let _ = unsafe { DeleteObject(HGDIOBJ(f.0)) };
            }
            *f = HFONT::default();
        }
        self.edit_heights = [0; FONT_COUNT];
    }
}
impl Drop for GdiFonts {
    fn drop(&mut self) {
        self.delete();
    }
}

thread_local! {
    static THEME: Cell<Palette> = Cell::new(Palette::default());
    static DPI: Cell<i32> = const { Cell::new(96) };
    static GDI: RefCell<GdiFonts> =
        RefCell::new(GdiFonts { built: false, fonts: [HFONT::default(); FONT_COUNT], edit_heights: [0; FONT_COUNT] });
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

/// Windows' "Choose your app mode": dark unless the user picked light (or the value is missing, as before Windows 10).
fn system_prefers_dark() -> bool {
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
    let (mut light, mut size) = (0u32, 4u32);
    // SAFETY: a DWORD-sized buffer and its size, both on the stack.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut light as *mut u32 as *mut core::ffi::c_void),
            Some(&mut size),
        )
    };
    status.is_err() || light == 0
}

/// Loads the palette and the fonts (at the current DPI). Idempotent and per thread; screens and tests call it before
/// drawing. The fonts are made once per thread (`theme_set_dpi` makes them again).
pub fn theme_init() {
    canvas_startup();
    theme_refresh();
    if !GDI.with(|g| g.borrow().built) {
        theme_set_dpi(theme_dpi());
    }
}
/// Picks the dark or light palette from Windows' "Choose your app mode"; true when that changed the palette.
pub fn theme_refresh() -> bool {
    let dark = system_prefers_dark();
    let mut t = theme();
    let changed = t.canvas == 0 || dark != t.dark;
    t.dark = dark;
    // The colours come from briareus-contracts (tokens.rs): the dashboard's `@theme` block for dark, and for light the
    // same warm palette on paper, with the accents darkened to read on it.
    let p: &TokenPalette = if dark { &tokens::PALETTE_DARK } else { &tokens::PALETTE_LIGHT };
    t.canvas = rgb_hex(p.canvas);
    t.sidebar = rgb_hex(p.sidebar);
    t.raise = rgb_hex(p.raise);
    t.field = rgb_hex(p.field);
    t.sunken = rgb_hex(p.sunken);
    t.line = rgb_hex(p.line);
    t.line_strong = rgb_hex(p.line_strong);
    t.ink = rgb_hex(p.ink);
    t.muted = rgb_hex(p.muted);
    t.accent = rgb_hex(p.accent);
    t.accent_dim = rgb_hex(p.accent_dim);
    t.ok = rgb_hex(p.ok);
    t.warn = rgb_hex(p.warn);
    t.danger = rgb_hex(p.danger);
    t.on_accent = rgb_hex(p.on_accent);
    t.dot = rgb_hex(p.dot);
    t.thumb = rgb_hex(p.thumb);
    t.background = t.canvas;
    t.surface = t.raise;
    t.elevated = t.raise;
    t.bubble = t.raise;
    t.border = t.line;
    t.code = t.sunken;
    t.success = t.ok;
    t.warning = t.warn;
    t.text = t.ink;
    t.secondary = t.muted;
    // `text-muted/70`
    t.tertiary = blend(t.muted, t.canvas, 0.7);
    t.white = rgb(255, 255, 255);
    set_theme(t);
    changed
}

fn make_font(face: &str, pixels: i32, weight: i32, italic: bool) -> HFONT {
    let mut lf = LOGFONTW {
        lfHeight: -px(pixels),
        lfWeight: weight,
        lfItalic: italic as u8,
        lfCharSet: DEFAULT_CHARSET,
        lfQuality: CLEARTYPE_QUALITY,
        lfOutPrecision: OUT_TT_PRECIS,
        ..Default::default()
    };
    for (dst, src) in lf.lfFaceName.iter_mut().take(31).zip(face.encode_utf16()) {
        *dst = src;
    }
    // SAFETY: a filled-in LOGFONTW on the stack.
    unsafe { CreateFontIndirectW(&lf) }
}
/// A font for DirectWrite, which draws everything, and for GDI, which the Edit controls still use.
fn set_font(id: FontId, face: &str, pixels: i32, weight: i32, italic: bool) {
    let hfont = make_font(face, pixels, weight, italic);
    GDI.with(|g| g.borrow_mut().fonts[id as usize] = hfont);
    canvas_set_font(id, face, (pixels * theme_dpi()) as f32 / 96.0, weight, italic);
}

fn font_exists(face: &str) -> bool {
    let f = make_font(face, 13, 400, false);
    let mut actual = [0u16; 32];
    // SAFETY: the screen DC is released and the font deleted before returning; the name buffer is ours.
    unsafe {
        let hdc = GetDC(None);
        let old = SelectObject(hdc, HGDIOBJ(f.0));
        GetTextFaceW(hdc, Some(&mut actual));
        SelectObject(hdc, old);
        let _ = DeleteObject(HGDIOBJ(f.0));
        ReleaseDC(None, hdc);
    }
    let n = actual.iter().position(|&c| c == 0).unwrap_or(actual.len());
    wide_to_utf8(&actual[..n]).to_lowercase() == face.to_lowercase()
}
/// The first family of a FONT_* list that is installed; the last is taken without asking.
fn first_font(families: &'static [&'static str]) -> &'static str {
    let mut i = 0;
    while i + 1 < families.len() && !font_exists(families[i]) {
        i += 1;
    }
    families[i]
}
/// The installed families for sans, mono, icons and emoji; the fonts installed do not change while the app runs.
fn families() -> &'static [&'static str; 4] {
    static FAMILIES: OnceLock<[&'static str; 4]> = OnceLock::new();
    FAMILIES.get_or_init(|| {
        [first_font(tokens::FONT_SANS), first_font(tokens::FONT_MONO), first_font(tokens::FONT_ICONS), first_font(tokens::FONT_EMOJI)]
    })
}
/// A TYPE_* text style in the sans or the mono family.
fn set_style(id: FontId, sans: &str, mono: &str, style: TextStyle) {
    set_font(id, if style.mono { mono } else { sans }, style.size, style.weight, style.italic);
}

/// Rebuilds the fonts for a DPI; the app has one DPI at a time, the main window's. An unusable DPI is 96.
pub fn theme_set_dpi(dpi: i32) {
    DPI.with(|d| d.set(if dpi > 0 { dpi } else { 96 }));
    GDI.with(|g| {
        let mut g = g.borrow_mut();
        g.delete();
        g.built = true;
    });
    // The dashboard's type at its own pixel sizes, from briareus-contracts: `--font-sans` is Segoe UI on Windows and
    // `--font-mono` Cascadia Code. Body text is 15px (`text-sm`), the smallest chrome 13px (`text-xs`), the sidebar
    // rows 14px, metadata 12px and 11px. The token weights 400/500/600 are FW_NORMAL, FW_MEDIUM and FW_SEMIBOLD.
    let [ui, mono, icons, emoji] = *families();
    use FontId as F;
    set_style(F::Body, ui, mono, tokens::TYPE_BODY);
    set_style(F::BodyMedium, ui, mono, tokens::TYPE_BODY_MEDIUM);
    set_style(F::BodySemibold, ui, mono, tokens::TYPE_BODY_SEMIBOLD);
    set_style(F::Headline, ui, mono, tokens::TYPE_HEADLINE);
    set_style(F::Subheadline, ui, mono, tokens::TYPE_SUBHEADLINE);
    set_style(F::SubheadlineSemibold, ui, mono, tokens::TYPE_SUBHEADLINE_SEMIBOLD);
    set_style(F::Title3, ui, mono, tokens::TYPE_TITLE3);
    set_style(F::LargeTitle, ui, mono, tokens::TYPE_LARGE_TITLE);
    set_style(F::Callout, ui, mono, tokens::TYPE_CALLOUT);
    set_style(F::Footnote, ui, mono, tokens::TYPE_FOOTNOTE);
    set_style(F::Caption, ui, mono, tokens::TYPE_CAPTION);
    set_style(F::CaptionMedium, ui, mono, tokens::TYPE_CAPTION_MEDIUM);
    set_style(F::CaptionSemibold, ui, mono, tokens::TYPE_CAPTION_SEMIBOLD);
    set_style(F::Caption2, ui, mono, tokens::TYPE_CAPTION2);
    set_style(F::BodyItalic, ui, mono, tokens::TYPE_BODY_ITALIC);
    set_style(F::CalloutItalic, ui, mono, tokens::TYPE_CALLOUT_ITALIC);
    set_style(F::FootnoteSemibold, ui, mono, tokens::TYPE_FOOTNOTE_SEMIBOLD);
    set_style(F::SubheadlineItalic, ui, mono, tokens::TYPE_SUBHEADLINE_ITALIC);
    set_style(F::Mono, ui, mono, tokens::TYPE_MONO);
    set_style(F::MonoSmall, ui, mono, tokens::TYPE_MONO_SMALL);
    set_style(F::MonoCaption2, ui, mono, tokens::TYPE_MONO_CAPTION2);
    // The icon and emoji sizes have no token: they are this client's own.
    set_font(F::Icon, icons, 14, 400, false);
    set_font(F::IconSmall, icons, 12, 400, false);
    set_font(F::IconLarge, icons, 20, 400, false);
    set_font(F::IconHuge, icons, 34, 400, false);
    set_style(F::SerifMonogram, ui, mono, tokens::TYPE_MONOGRAM);
    set_style(F::TinySemibold, ui, mono, tokens::TYPE_TINY_SEMIBOLD);
    set_style(F::Title, ui, mono, tokens::TYPE_TITLE);
    set_style(F::Stat, ui, mono, tokens::TYPE_STAT);
    set_font(F::Emoji, emoji, 13, 400, false);
    set_font(F::EmojiLarge, emoji, 15, 400, false);
    set_font(F::EmojiHuge, emoji, 26, 400, false);
}
/// The current DPI (96 until `theme_set_dpi`).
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
/// The GDI font, for the Edit controls that draw their own text. Made on first use on this thread.
pub fn font(id: FontId) -> HFONT {
    if !GDI.with(|g| g.borrow().built) {
        theme_set_dpi(theme_dpi());
    }
    GDI.with(|g| g.borrow().fonts[id as usize])
}
/// How tall an Edit control must be for one line of `font(id)`: GDI's cell for the font, which is taller than the
/// DirectWrite line `font_height` measures, so a box sized by that clips the descenders.
pub fn edit_line_height(id: FontId) -> i32 {
    let hfont = font(id);
    let cached = GDI.with(|g| g.borrow().edit_heights[id as usize]);
    let mut height = cached;
    if height == 0 && !hfont.is_invalid() {
        let mut tm = TEXTMETRICW::default();
        // SAFETY: the screen DC gets the font back out and is released before returning.
        unsafe {
            let hdc = GetDC(None);
            let old = SelectObject(hdc, HGDIOBJ(hfont.0));
            if GetTextMetricsW(hdc, &mut tm).as_bool() {
                height = tm.tmHeight;
            }
            SelectObject(hdc, old);
            ReleaseDC(None, hdc);
        }
        GDI.with(|g| g.borrow_mut().edit_heights[id as usize] = height);
    }
    height.max(font_height(id))
}
/// The `.dot` colours: running/queued in the accent, idle green, waiting amber, failed red, the rest grey.
pub fn theme_status_color(status: &str) -> Color {
    let t = theme();
    match tokens::status_role(Some(status)) {
        tokens::StatusRole::Active => t.accent,
        tokens::StatusRole::Idle => t.ok,
        tokens::StatusRole::Attention => t.warn,
        tokens::StatusRole::Failed => t.danger,
        tokens::StatusRole::Inactive => t.dot,
    }
}
/// `color` at `alpha` (0...1) over `background`, as the dashboard's translucent tints come out on its opaque surfaces.
pub fn blend(color: Color, background: Color, alpha: f64) -> Color {
    let alpha = alpha.clamp(0.0, 1.0);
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
// The primitives (rectangles, curves, lines, text) are Direct2D's, in canvas.rs; these are the dashboard's pieces
// built on them.

impl Canvas {
    /// Draws UTF-8 text; DT_ flags as for DrawText (alignment, single line, word break, ellipses, no clip). Returns
    /// the height drawn.
    pub fn draw_text(&mut self, text: &str, rc: &mut RECT, f: FontId, color: Color, flags: TextFlags) -> i32 {
        let w: Vec<u16> = text.encode_utf16().collect();
        self.draw_textw(&w, rc, f, color, flags)
    }
    /// A Segoe Fluent Icons glyph (or any character) centred in a rectangle.
    pub fn draw_glyph(&mut self, glyph: char, rc: &RECT, f: FontId, color: Color) {
        let mut buf = [0u16; 2];
        let text = glyph.encode_utf16(&mut buf);
        let mut r = *rc;
        self.draw_textw(text, &mut r, f, color, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
    }
    /// The dashboard's 7px `.dot`.
    pub fn draw_status_dot(&mut self, cx: i32, cy: i32, status: &str) {
        let color = theme_status_color(status);
        let r = px(tokens::LAYOUT_STATUS_DOT) / 2;
        self.fill_circle(cx, cy, r, color);
    }
}

/// A small bordered tag (`rounded-[5px] border px-1.5 text-[11px] font-semibold`) in a colour; returns its
/// (width, height). `None` for the canvas measures only. `glyph` '\0' for none.
pub fn draw_badge(cv: Option<&mut Canvas>, x: i32, y: i32, glyph: char, text: &str, color: Color, background: Color) -> (i32, i32) {
    let h = font_height(FontId::Caption2) + px(4);
    let has_glyph = glyph != '\0';
    let glyph_w = if has_glyph { px(11) } else { 0 };
    let text_w = text_width(text, FontId::Caption2);
    let w = px(6) * 2 + glyph_w + if has_glyph && !text.is_empty() { px(3) } else { 0 } + text_w + 2;
    if let Some(cv) = cv {
        let t = theme();
        let rc = RECT { left: x, top: y, right: x + w, bottom: y + h };
        cv.fill_round_rect(&rc, px(tokens::RADIUS_BADGE), background, if color == t.muted { t.line } else { color });
        let mut cx = x + px(6);
        if has_glyph {
            let g = RECT { left: cx, top: y, right: cx + glyph_w, bottom: y + h };
            cv.draw_glyph(glyph, &g, FontId::IconSmall, color);
            cx += glyph_w + px(3);
        }
        let mut tr = RECT { left: cx, top: y, right: cx + text_w + 2, bottom: y + h };
        cv.draw_text(text, &mut tr, FontId::Caption2, color, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
    }
    (w, h)
}
/// A GitHub label as the board draws it: `rounded-full border px-1.5 text-[11px]` in the label's colour; returns its
/// (width, height). `None` for the canvas measures only.
pub fn draw_chip(cv: Option<&mut Canvas>, x: i32, y: i32, name: &str, color: Color, background: Color) -> (i32, i32) {
    let h = font_height(FontId::Caption2) + px(4);
    let text_w = text_width(name, FontId::Caption2);
    let w = px(6) * 2 + text_w + 2;
    if let Some(cv) = cv {
        let rc = RECT { left: x, top: y, right: x + w, bottom: y + h };
        cv.fill_round_rect(&rc, h / 2, background, color);
        let mut t = RECT { left: x + px(6), top: y, right: x + w - px(4), bottom: y + h };
        cv.draw_text(name, &mut t, FontId::Caption2, color, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
    }
    (w, h)
}
/// The Claude-style working glyph for a tick.
pub fn working_glyph(tick: i32) -> &'static str {
    let n = tokens::WORKING_GLYPHS.len() as i32;
    tokens::WORKING_GLYPHS[tick.rem_euclid(n) as usize]
}
/// The working verb for a tick: it changes every `WORKING_VERB_TICKS`.
pub fn working_verb(tick: i32) -> &'static str {
    let n = tokens::WORKING_VERBS.len() as i32;
    // Division truncates toward zero, as in C.
    tokens::WORKING_VERBS[(tick / tokens::WORKING_VERB_TICKS).rem_euclid(n) as usize]
}

// MARK: - Formatting (times are Unix seconds)

fn now_seconds() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}
/// The local wall clock at `when`, with the offset of that date, not today's: daylight saving moves it.
fn to_local(when: i64) -> SYSTEMTIME {
    use windows::Win32::System::Time::{
        DYNAMIC_TIME_ZONE_INFORMATION, FileTimeToSystemTime, GetDynamicTimeZoneInformation, SystemTimeToTzSpecificLocalTimeEx,
    };
    let u = (when as u64).wrapping_mul(10_000_000).wrapping_add(116_444_736_000_000_000);
    let ft = FILETIME { dwLowDateTime: u as u32, dwHighDateTime: (u >> 32) as u32 };
    let (mut utc, mut local) = (SYSTEMTIME::default(), SYSTEMTIME::default());
    let mut tz = DYNAMIC_TIME_ZONE_INFORMATION::default();
    // SAFETY: plain structs on the stack.
    unsafe {
        let _ = FileTimeToSystemTime(&ft, &mut utc);
        GetDynamicTimeZoneInformation(&mut tz);
        if SystemTimeToTzSpecificLocalTimeEx(Some(&tz), &utc, &mut local).is_err() {
            local = utc;
        }
    }
    local
}
fn wide_buf(buf: &[u16]) -> String {
    let n = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    wide_to_utf8(&buf[..n])
}
fn time_part(st: &SYSTEMTIME) -> String {
    use windows::Win32::Globalization::{GetTimeFormatEx, TIME_NOSECONDS};
    let mut buf = [0u16; 64];
    // SAFETY: the user's default locale (NULL) and a buffer of 64.
    unsafe { GetTimeFormatEx(PCWSTR::null(), TIME_NOSECONDS, Some(st), PCWSTR::null(), Some(&mut buf)) };
    wide_buf(&buf)
}
fn date_part(st: &SYSTEMTIME, picture: PCWSTR) -> String {
    use windows::Win32::Globalization::{ENUM_DATE_FORMATS_FLAGS, GetDateFormatEx};
    let mut buf = [0u16; 64];
    // SAFETY: the user's default locale (NULL), a static picture and a buffer of 64.
    unsafe { GetDateFormatEx(PCWSTR::null(), ENUM_DATE_FORMATS_FLAGS(0), Some(st), picture, Some(&mut buf), PCWSTR::null()) };
    wide_buf(&buf)
}

/// When a message was logged, as the dashboard prints it: the clock time, after "MMM d, " on another day.
pub fn format_event_time(when: i64) -> String {
    let (st, now) = (to_local(when), to_local(now_seconds()));
    let clock = time_part(&st);
    if st.wYear == now.wYear && st.wMonth == now.wMonth && st.wDay == now.wDay {
        return clock;
    }
    format!("{}, {}", date_part(&st, w!("MMM d")), clock)
}
/// "now", "5m ago", "3h ago", "2d ago", "1w ago", "4mo ago", "1y ago"; without "ago" in the future.
pub fn format_relative(when: i64) -> String {
    let diff = (now_seconds() - when) as f64;
    let suffix = if diff >= 0.0 { " ago" } else { "" };
    let d = diff.abs();
    if d < 60.0 {
        "now".into()
    } else if d < 3600.0 {
        format!("{}m{suffix}", (d / 60.0) as i32)
    } else if d < 86400.0 {
        format!("{}h{suffix}", (d / 3600.0) as i32)
    } else if d < 7.0 * 86400.0 {
        format!("{}d{suffix}", (d / 86400.0) as i32)
    } else if d < 30.0 * 86400.0 {
        format!("{}w{suffix}", (d / (7.0 * 86400.0)) as i32)
    } else if d < 365.0 * 86400.0 {
        format!("{}mo{suffix}", (d / (30.0 * 86400.0)) as i32)
    } else {
        format!("{}y{suffix}", (d / (365.0 * 86400.0)) as i32)
    }
}
/// The two largest units: "1h 1m", "59m 59s", "0s"; negative is zero.
pub fn format_duration_ms(ms: f64) -> String {
    let total = ((ms / 1000.0) as i64).max(0);
    let (h, m, s) = (total / 3600, (total % 3600) / 60, total % 60);
    if h != 0 {
        format!("{h}h {m}m")
    } else if m != 0 {
        format!("{m}m {s}s")
    } else {
        format!("{s}s")
    }
}
/// "Jan 5, 2026" in the user's locale.
pub fn format_date_abbrev(when: i64) -> String {
    date_part(&to_local(when), w!("MMM d, yyyy"))
}
/// "m:ss"; negative is zero.
pub fn format_clock(seconds: i32) -> String {
    let s = seconds.max(0);
    format!("{}:{:02}", s / 60, s % 60)
}
/// "19.1M", "839.1M", "42.9k": a token count as the dashboard abbreviates it.
pub fn format_tokens(n: f64) -> String {
    // From where one decimal rounds up to 1000 of the smaller unit.
    if n >= 999.95e6 {
        format!("{:.1}B", n / 1e9)
    } else if n >= 999.95e3 {
        format!("{:.1}M", n / 1e6)
    } else if n >= 1e3 {
        format!("{:.1}k", n / 1e3)
    } else {
        format!("{}", n as i32)
    }
}
/// "$33.35": a cost.
pub fn format_cost(usd: f64) -> String {
    format!("${usd:.2}")
}

/// An http or https address with a host and nothing in it another reader could take for a different host.
/// TODO(wire): core::board (`safe_browser_url`).
fn safe_browser_url(value: &str) -> bool {
    let b = value.as_bytes();
    let host = if b.len() >= 8 && b[..8].eq_ignore_ascii_case(b"https://") {
        8
    } else if b.len() >= 7 && b[..7].eq_ignore_ascii_case(b"http://") {
        7
    } else {
        return false;
    };
    let end = b[host..].iter().position(|c| b"/?#".contains(c)).map_or(b.len(), |n| host + n);
    if end == host {
        return false;
    }
    !b[host..].iter().enumerate().any(|(i, &c)| c <= 32 || c == b'\\' || (c == b'@' && host + i < end))
}

/// Opens an http or https URL in the default browser; anything else is refused.
pub fn open_web_url(url: &str) {
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    if !safe_browser_url(url) {
        return;
    }
    let wide = utf8_to_wide(url);
    // SAFETY: NUL-terminated strings that outlive the call.
    unsafe { ShellExecuteW(None, w!("open"), PCWSTR(wide.as_ptr()), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL) };
}
/// Puts the text on the clipboard as Unicode text.
pub fn copy_to_clipboard(owner: HWND, text: &str) {
    use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData};
    use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
    const CF_UNICODETEXT: u32 = 13;
    let wide = utf8_to_wide(text);
    let bytes = wide.len() * 2;
    // SAFETY: the memory is `bytes` long and filled while locked; the clipboard owns it once SetClipboardData takes it,
    // and it is freed here otherwise.
    unsafe {
        let Ok(mem) = GlobalAlloc(GMEM_MOVEABLE, bytes) else { return };
        let p = GlobalLock(mem);
        if !p.is_null() {
            std::ptr::copy_nonoverlapping(wide.as_ptr(), p as *mut u16, wide.len());
            let _ = GlobalUnlock(mem);
        }
        if OpenClipboard(Some(owner)).is_ok() {
            let _ = EmptyClipboard();
            if SetClipboardData(CF_UNICODETEXT, Some(HANDLE(mem.0))).is_err() {
                let _ = windows::Win32::Foundation::GlobalFree(Some(mem));
            }
            let _ = CloseClipboard();
        } else {
            let _ = windows::Win32::Foundation::GlobalFree(Some(mem));
        }
    }
}
/// A title bar in the palette's colours.
pub fn theme_apply_window(hwnd: HWND) {
    use windows::Win32::Graphics::Dwm::{DWMWINDOWATTRIBUTE, DwmSetWindowAttribute};
    let t = theme();
    let dark = BOOL::from(t.dark);
    let (caption, text) = (t.sidebar, t.ink);
    // SAFETY: each attribute's value is on the stack, with its size. Older Windows refuse the ones they lack.
    unsafe {
        // DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_CAPTION_COLOR, DWMWA_TEXT_COLOR.
        let _ = DwmSetWindowAttribute(hwnd, DWMWINDOWATTRIBUTE(20), &dark as *const BOOL as *const _, 4);
        let _ = DwmSetWindowAttribute(hwnd, DWMWINDOWATTRIBUTE(35), &caption as *const u32 as *const _, 4);
        let _ = DwmSetWindowAttribute(hwnd, DWMWINDOWATTRIBUTE(36), &text as *const u32 as *const _, 4);
    }
}
/// Scrollbars and controls in the palette's mode, dark where Windows offers it.
pub fn theme_apply_control(hwnd: HWND) {
    use windows::Win32::UI::Controls::SetWindowTheme;
    let name = if theme().dark { w!("DarkMode_Explorer") } else { w!("Explorer") };
    // SAFETY: static strings.
    let _ = unsafe { SetWindowTheme(hwnd, name, PCWSTR::null()) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn browser_urls_are_http_or_https_with_a_host() {
        assert!(safe_browser_url("https://example.com/a?b#c"));
        assert!(safe_browser_url("HTTP://example.com"));
        assert!(safe_browser_url("https://example.com/a@b"));
        assert!(!safe_browser_url("https://"));
        assert!(!safe_browser_url("https:///path"));
        assert!(!safe_browser_url("file:///C:/Windows"));
        assert!(!safe_browser_url("javascript:alert(1)"));
        assert!(!safe_browser_url("https://user@example.com/"));
        assert!(!safe_browser_url("https://example.com/a b"));
        assert!(!safe_browser_url("https://example.com\\evil"));
    }

    #[test]
    fn badges_and_chips_measure_without_a_canvas() {
        theme_init();
        let (w, h) = draw_badge(None, 0, 0, '\0', "Open", theme().ok, theme().raise);
        assert_eq!(h, font_height(FontId::Caption2) + px(4));
        assert_eq!(w, px(6) * 2 + text_width("Open", FontId::Caption2) + 2);
        let (gw, gh) = draw_badge(None, 0, 0, '\u{E73E}', "Open", theme().ok, theme().raise);
        assert_eq!(gh, h);
        assert_eq!(gw, w + px(11) + px(3));
        let (cw, ch) = draw_chip(None, 0, 0, "bug", theme().danger, theme().raise);
        assert_eq!(ch, h);
        assert_eq!(cw, px(6) * 2 + text_width("bug", FontId::Caption2) + 2);
    }

    #[test]
    fn gdi_fonts_and_edit_heights_exist() {
        theme_init();
        assert!(!font(FontId::Body).is_invalid());
        assert!(edit_line_height(FontId::Body) >= font_height(FontId::Body));
        // theme_init again keeps what it made.
        let before = font(FontId::Mono);
        theme_init();
        assert_eq!(font(FontId::Mono), before);
    }
}
