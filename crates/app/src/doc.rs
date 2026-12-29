//! Port of app/doc.c and app/doc.h: a screen's content as a list of laid-out items, measured once per width, painted
//! with a scroll offset, hit-tested for clicks, selectable and searchable as text.
//!
//! A screen's `layout` receives a `&mut Doc` already begun at the content width: it stacks items at the running cursor
//! `doc.y` (each `text`, `rich`, `button`, ... advances it) or places them at explicit rectangles (`add`, `text_at`).
//! Coordinates are content coordinates: x from the pane's margin, y from the top of the scrolled page. Item indices
//! (`usize`) are stable until the next layout. C's `-1` for "none" is `None`.
//!
//! Text is measured with canvas.rs's free functions (no canvas during layout) and laid out in runs ([`Rich`]) that
//! paint, select and search as one; offsets into an item's plain text are UTF-16 units, as the C's `wchar_t` were.
//
// CONTRACT (app-foundation skeleton): the public items below are fixed; private fields and helpers are the port's.

use crate::canvas::{font_height, measure_text, text_width, textw_extent, textw_fit, Canvas};
use crate::theme::{
    blend, draw_badge, draw_chip, px, rgb, theme, Color, FontId, TextFlags, DT_BOTTOM, DT_CENTER, DT_EDITCONTROL,
    DT_END_ELLIPSIS, DT_EXPANDTABS, DT_LEFT, DT_NOCLIP, DT_PATH_ELLIPSIS, DT_RIGHT, DT_SINGLELINE, DT_TOP, DT_VCENTER,
    DT_WORDBREAK, DT_WORD_ELLIPSIS,
};
use briareus_core::markdown::{
    md_block_images, md_inline, md_parse, md_plain, md_table_source, MdBlock, MdBlockKind, MdImage, MdSpan, SPAN_BOLD,
    SPAN_CODE, SPAN_ITALIC, SPAN_LINK, SPAN_STRIKE,
};
use std::any::Any;
use windows::Win32::Foundation::RECT;

/// How an item is painted. `Custom` is a screen's own painter; the other variants are the doc's built-in kinds (the
/// port adds them; screens never construct them, and their payloads have private fields so they cannot).
#[non_exhaustive]
#[derive(Default)]
pub enum Paint {
    /// Nothing is painted (a hit area, a tooltip target).
    #[default]
    None,
    /// `paint(doc, item, cv, rc)`, with `rc` the item's rectangle in canvas coordinates. Capture what it draws.
    Custom(ItemPaint),
    /// Built in: the item's text drawn by DrawText with its font, colour and flags (text with an ellipsis).
    Text,
    /// Built in: the runs in the item's `sel` (rich text, text items, code lines, table cells), with find matches
    /// and the selection behind them.
    Runs,
    /// Built in: a rounded box in the item's fill, border and radius (`box_begin`), tinted when hovered or pressed.
    Box,
    /// Built in: a 1px line in the item's colour along its top.
    Rule,
    /// Built in: a glyph before the runs in `sel` (`label`).
    Label(LabelData),
    /// Built in: a field label's help glyph (`field_label`).
    Help,
    /// Built in: a button (`button`, `button_row`).
    Button(ButtonData),
    /// Built in: a segmented picker (`segments`).
    Segments(SegmentData),
    /// Built in: a "Label: value" row (`labeled`).
    Labeled(LabeledData),
    /// Built in: a line of badges and chips (`badges`).
    Badges(BadgesData),
    /// Built in: a Markdown code block's header, with its language and copy glyph.
    CodeHeader(CodeData),
    /// Built in: a Markdown quote's bar.
    QuoteBar,
    /// Built in: a Markdown task item's box, checked when the item's arg is non-zero.
    TaskBox,
    /// Built in: a Markdown table's grid (its cells are `Runs` items over it).
    Table(TableData),
    /// Built in: a Markdown table's "Copy table" button.
    TableCopy,
}

/// A custom painter: the doc (for `item_hovered`, `pressed`), the item, the canvas, and the item's on-canvas rect.
pub type ItemPaint = Box<dyn Fn(&Doc, &Item, &mut Canvas, &RECT)>;

/// One word (with its trailing spaces) of one span on one line. `start` and `len` place it in the plain text, in
/// UTF-16 units.
#[derive(Clone, Debug, Default)]
struct Run {
    x: i32,
    y: i32,
    /// Advance, trailing spaces and padding included.
    w: i32,
    /// Width without the trailing spaces, padding included.
    wt: i32,
    h: i32,
    /// A code span's padding on each side.
    pad: i32,
    line: usize,
    start: usize,
    len: usize,
    font: FontId,
    color: Color,
    code: bool,
    link: bool,
    strike: bool,
    url: Option<String>,
    text: Vec<u16>,
}

/// Text laid out in runs, for painting and selecting (C `Rich`). Private to the doc.
#[derive(Clone, Debug, Default)]
pub struct Rich {
    runs: Vec<Run>,
    height: i32,
    /// The text without markup, what a selection copies.
    plain: Vec<u16>,
    line_y: Vec<i32>,
    line_h: Vec<i32>,
    line_start: Vec<usize>,
    /// A single line, clipped to its item.
    single: bool,
}

/// One laid-out item (C `Item`).
#[derive(Default)]
pub struct Item {
    /// In content coordinates.
    pub rc: RECT,
    /// 0 when the item is not clickable. See `ACTION_*`; screens use values from 1000 up.
    pub action: i32,
    pub arg: isize,
    pub paint: Paint,
    /// A screen's own payload, read back in its handlers (`item.data.as_ref()?.downcast_ref::<T>()`).
    pub data: Option<Box<dyn Any>>,
    /// The item's text: what find and copy see, and what tests find it by.
    pub text: Option<String>,
    pub font: FontId,
    pub color: Color,
    pub flags: TextFlags,
    pub fill: Color,
    pub border: Color,
    pub radius: i32,
    /// A hovered clickable item is tinted.
    pub hover_fill: bool,
    /// Hand cursor.
    pub hand: bool,
    /// A screen's own marker, such as the bottom anchor.
    pub id: i32,
    /// A table cell, joined to one beside it with a tab when copied and kept even when empty.
    pub cell: bool,
    /// Shown in a tooltip while the item is hovered.
    pub tip: Option<String>,
    /// A press that moves carries it to the screen's `drag` instead of clicking it (a board's card).
    pub drag: bool,
    /// What `ACTION_COPY_CODE` copies (C passed the string as `arg`).
    pub copy: Option<String>,
    /// The item's text in runs, relative to `rc`, when it can be selected.
    pub(crate) sel: Option<Rich>,
    /// This item's find matches: `doc.matches[match_first..match_first + match_count]`.
    pub(crate) match_first: usize,
    pub(crate) match_count: usize,
}

/// A character position: an item and a UTF-16 offset into its plain text.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct DocPos {
    pub item: usize,
    pub offset: usize,
}

/// Items that scroll on their own inside a window of the page, as a board's column does. See [`Doc::region`].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DocRegion {
    pub first: usize,
    pub last: usize,
    pub view: RECT,
    pub bottom: i32,
    pub scroll: i32,
    pub max: i32,
}

/// A run of a code line in one colour, as byte offsets into the line.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DocSpan {
    pub start: usize,
    pub len: usize,
    pub color: Color,
}

/// A button's look.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ButtonStyle {
    #[default]
    Prominent,
    Bordered,
    Plain,
    Destructive,
}

/// A small button with a glyph before its text, as the board's errand buttons; each is its own clickable item.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ButtonSpec {
    /// '\0' for none.
    pub glyph: char,
    pub text: String,
    pub style: ButtonStyle,
    pub action: i32,
    pub arg: isize,
    pub enabled: bool,
}

/// One badge or chip of a line of them. See [`Doc::badges`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BadgeSpec {
    /// '\0' for none.
    pub glyph: char,
    pub text: String,
    pub color: Color,
    pub chip: bool,
}

/// A label's glyph (see [`Paint::Label`]).
pub struct LabelData {
    glyph: char,
    glyph_font: FontId,
    glyph_w: i32,
}

/// A button's state (see [`Paint::Button`]).
pub struct ButtonData {
    style: ButtonStyle,
    enabled: bool,
    compact: bool,
    /// Kept as the C keeps it; the C painter does not draw it.
    #[allow(dead_code)]
    glyph: char,
}

/// A segmented picker's titles and choice (see [`Paint::Segments`]).
pub struct SegmentData {
    titles: Vec<String>,
    selected: Option<usize>,
    enabled: bool,
    arg_base: isize,
}

/// A labeled row's value (see [`Paint::Labeled`]).
pub struct LabeledData {
    value: String,
    value_color: Color,
    label_w: i32,
}

/// A line of badges, each at its rectangle relative to the item (see [`Paint::Badges`]).
pub struct BadgesData {
    specs: Vec<BadgeSpec>,
    rects: Vec<RECT>,
    background: Color,
}

/// A code block's language (see [`Paint::CodeHeader`]); the code itself is the item's `copy`.
pub struct CodeData {
    language: Option<String>,
}

/// A table's grid (see [`Paint::Table`]): column lefts, row tops and heights relative to the item.
pub struct TableData {
    rows: usize,
    cols: usize,
    col_x: Vec<i32>,
    row_y: Vec<i32>,
    row_h: Vec<i32>,
}

/// Standard actions items may carry; screens use values from 1000 up.
pub const ACTION_NONE: i32 = 0;
pub const ACTION_OPEN_LINK: i32 = 1;
pub const ACTION_COPY_CODE: i32 = 2;
/// Hovered for its tip; a click does nothing.
pub const ACTION_TIP: i32 = 3;

/// Lays out a picture a Markdown block links to, under the block at the cursor: `(doc, x, w, image)`.
pub type PictureLayout = Box<dyn FnMut(&mut Doc, i32, i32, &MdImage)>;

/// The document (C `Doc`). Fields the pane and screens read are public; the rest is the port's.
#[derive(Default)]
pub struct Doc {
    pub items: Vec<Item>,
    /// Content width.
    pub width: i32,
    /// Content width before reserving a sidebar scrollbar, for fixed bands.
    pub full_width: i32,
    /// Column width whose right edge hosts the page scrollbar.
    pub scroll_width: i32,
    /// The running cursor for stacked items.
    pub y: i32,
    /// Widest item, for horizontal scrolling.
    pub content_width: i32,
    /// The hovered item.
    pub hover: Option<usize>,
    /// The pressed item.
    pub pressed: Option<usize>,
    /// The text selection's ends, in either order; `None` when there is none.
    pub sel_anchor: Option<DocPos>,
    pub sel_focus: Option<DocPos>,
    /// The mouse is dragging the selection.
    pub selecting: bool,
    /// The find query, as UTF-16.
    pub query: Vec<u16>,
    pub matches: Vec<DocPos>,
    pub match_current: usize,
    /// Items [0, pin_last) pinned at the view's top over [0, pin_bottom); none when 0.
    pub pin_last: usize,
    pub pin_bottom: i32,
    pub regions: Vec<DocRegion>,
    /// Lays out the pictures a Markdown block links to (see [`PictureLayout`]); `None`, as `begin` leaves it, shows
    /// none. A screen that fetches pictures sets it in its layout.
    pub picture: Option<PictureLayout>,
    /// Items that follow the scroll, as CSS `position: sticky`; none when equal.
    sticky_first: usize,
    sticky_last: usize,
    /// The content y they stop at, and how far they are moved now.
    sticky_limit: i32,
    sticky_shift: i32,
    /// The group's own scroll inside its window, and how far it can go; the scroll survives layouts.
    sticky_scroll: i32,
    sticky_max: i32,
    /// The window the group shows through, in content coordinates.
    sticky_view: RECT,
    /// How far the pinned band is moved now.
    pin_shift: i32,
    /// The regions the last layout had, whose scroll the next one keeps.
    kept_regions: Vec<DocRegion>,
    /// The carried box and the items inside it, painted as an empty slot; none when equal.
    drag_first: usize,
    drag_last: usize,
}

/// UTF-16 without a terminator: the units offsets count.
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

// MARK: - Rectangles

const fn rect(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
    RECT { left, top, right, bottom }
}
fn offset_rect(rc: &mut RECT, dx: i32, dy: i32) {
    rc.left += dx;
    rc.right += dx;
    rc.top += dy;
    rc.bottom += dy;
}
fn offset(rc: &RECT, dx: i32, dy: i32) -> RECT {
    let mut r = *rc;
    offset_rect(&mut r, dx, dy);
    r
}
/// `IntersectRect`: the overlap, `None` when it is empty.
fn intersect(a: &RECT, b: &RECT) -> Option<RECT> {
    let r = rect(a.left.max(b.left), a.top.max(b.top), a.right.min(b.right), a.bottom.min(b.bottom));
    (r.left < r.right && r.top < r.bottom).then_some(r)
}
fn in_view(v: &RECT, x: i32, y: i32) -> bool {
    x >= v.left && x < v.right && y >= v.top && y < v.bottom
}

// MARK: - Rich text

#[derive(Clone, Copy, PartialEq, Eq)]
enum Align {
    Left,
    Center,
    Right,
}

fn rich_font(base: FontId, flags: u32) -> FontId {
    if flags & SPAN_CODE != 0 {
        return if matches!(base, FontId::Footnote | FontId::Caption | FontId::Caption2) { FontId::MonoSmall } else { FontId::Mono };
    }
    if flags & SPAN_BOLD != 0 {
        return match base {
            FontId::Body => FontId::BodySemibold,
            FontId::Callout | FontId::Subheadline => FontId::SubheadlineSemibold,
            FontId::Footnote => FontId::FootnoteSemibold,
            FontId::Caption => FontId::CaptionSemibold,
            other => other,
        };
    }
    if flags & SPAN_ITALIC != 0 {
        return match base {
            FontId::Body => FontId::BodyItalic,
            FontId::Callout => FontId::CalloutItalic,
            FontId::Subheadline => FontId::SubheadlineItalic,
            other => other,
        };
    }
    base
}

/// Width of a run's text without its trailing spaces.
fn trimmed_width(f: FontId, text: &[u16]) -> i32 {
    let mut len = text.len();
    while len > 0 && text[len - 1] == u16::from(b' ') {
        len -= 1;
    }
    textw_extent(f, &text[..len])
}

struct RunStyle<'a> {
    font: FontId,
    color: Color,
    code: bool,
    link: bool,
    strike: bool,
    url: Option<&'a str>,
    line_h: i32,
    pad: i32,
}

impl Rich {
    /// Moves every run, as when text sits after a glyph or is centred vertically.
    fn offset(&mut self, dx: i32, dy: i32) {
        for run in &mut self.runs {
            run.x += dx;
            run.y += dy;
        }
        for y in &mut self.line_y {
            *y += dy;
        }
    }
    fn lines(&self) -> usize {
        self.line_y.len()
    }
    fn add_run(&mut self, st: &RunStyle, text: &[u16], start: usize, x: i32, line: usize, w: i32) -> i32 {
        self.runs.push(Run {
            x,
            line,
            w,
            h: st.line_h,
            pad: st.pad,
            font: st.font,
            color: st.color,
            code: st.code,
            link: st.link,
            strike: st.strike,
            url: if st.link { st.url.map(str::to_string) } else { None },
            start,
            len: text.len(),
            wt: trimmed_width(st.font, text) + st.pad * 2,
            text: text.to_vec(),
            y: 0,
        });
        w
    }
    /// The run's right edge furthest right (the cell's natural width).
    fn widest(&self) -> i32 {
        self.runs.iter().map(|r| r.x + r.w).max().unwrap_or(0).max(0)
    }
}

/// Breaks the text into word runs that fit `width`, line by line. `literal` text keeps its characters; otherwise it is
/// inline Markdown. `gap` is the space under each line; `align` places the lines in `align_w` (the wrap width when 0).
#[allow(clippy::too_many_arguments)]
fn rich_layout(source: &str, width: i32, base: FontId, color: Color, literal: bool, gap: i32, align: Align, align_w: i32) -> Rich {
    let th = theme();
    let mut r = Rich::default();
    let spans: Vec<MdSpan> =
        if literal { vec![MdSpan { flags: 0, text: source.to_string(), url: None, image: None }] } else { md_inline(source) };
    let mut x = 0;
    let mut line = 0usize;
    // Code span padding.
    let pad = px(3);
    r.line_start.push(0);
    let space = u16::from(b' ');
    let newline = u16::from(b'\n');
    for span in &spans {
        let code = span.flags & SPAN_CODE != 0;
        let link = span.flags & SPAN_LINK != 0 && span.url.is_some();
        let strike = span.flags & SPAN_STRIKE != 0;
        let font = rich_font(base, span.flags);
        let st = RunStyle {
            font,
            code,
            link,
            strike,
            color: if link { th.accent } else if strike { th.muted } else { color },
            url: span.url.as_deref(),
            pad: if code { pad } else { 0 },
            line_h: font_height(font) + if code { pad } else { 0 },
        };
        let text = wide(&span.text);
        let base_off = r.plain.len();
        r.plain.extend_from_slice(&text);
        let n = text.len();
        let mut p = 0;
        while p < n {
            if text[p] == newline {
                x = 0;
                line += 1;
                p += 1;
                r.line_start.push(base_off + p);
                continue;
            }
            // A word with its trailing spaces.
            let mut end = p;
            if st.code {
                while end < n && text[end] != newline {
                    end += 1;
                }
            } else {
                while end < n && text[end] != space && text[end] != newline {
                    end += 1;
                }
            }
            let fit_end = end;
            while end < n && text[end] == space {
                end += 1;
            }
            let mut len = end - p;
            let mut fit_len = fit_end - p;
            if fit_len == 0 && len > 0 {
                fit_len = len;
            }
            let fit = textw_extent(font, &text[p..p + fit_len]);
            let mut full = textw_extent(font, &text[p..p + len]);
            let extra = st.pad * 2;
            if x > 0 && x + fit + extra > width {
                x = 0;
                line += 1;
                r.line_start.push(base_off + p);
            }
            if fit + extra > width && fit_len > 1 {
                // Break a word longer than the line by characters.
                loop {
                    let k = textw_fit(font, &text[p..p + fit_len], width - extra).max(1);
                    if k >= fit_len {
                        break;
                    }
                    let w = textw_extent(font, &text[p..p + k]) + extra;
                    r.add_run(&st, &text[p..p + k], base_off + p, x, line, w);
                    p += k;
                    fit_len -= k;
                    len -= k;
                    x = 0;
                    line += 1;
                    r.line_start.push(base_off + p);
                }
                full = textw_extent(font, &text[p..p + len]);
            }
            x += r.add_run(&st, &text[p..p + len], base_off + p, x, line, full + extra);
            p = end;
        }
    }
    // Line heights, then run positions.
    let lines = line + 1;
    let base_h = font_height(base) + gap;
    r.line_h = vec![base_h; lines];
    for run in &r.runs {
        r.line_h[run.line] = r.line_h[run.line].max(run.h + gap);
    }
    let mut y = 0;
    r.line_y = Vec::with_capacity(lines);
    for &h in &r.line_h {
        r.line_y.push(y);
        y += h;
    }
    for run in &mut r.runs {
        run.y = r.line_y[run.line] + (r.line_h[run.line] - gap - run.h);
    }
    r.height = y;
    if align != Align::Left {
        let aw = if align_w > 0 { align_w } else { width };
        let mut line_w = vec![0; lines];
        for run in &r.runs {
            line_w[run.line] = line_w[run.line].max(run.x + run.wt);
        }
        for run in &mut r.runs {
            let shift = if align == Align::Center { (aw - line_w[run.line]) / 2 } else { aw - line_w[run.line] };
            if shift > 0 {
                run.x += shift;
            }
        }
    }
    r
}

fn selection_color() -> Color {
    let th = theme();
    blend(th.accent, th.background, if th.dark { 0.4 } else { 0.3 })
}

/// Tints the characters `from`...`to` of the plain text, line by line.
fn rich_highlight(cv: &mut Canvas, r: &Rich, from: usize, to: usize, rc: &RECT, color: Color) {
    for run in &r.runs {
        let s = from.max(run.start);
        let e = to.min(run.start + run.len);
        if s >= e {
            continue;
        }
        let a = textw_extent(run.font, &run.text[..s - run.start]);
        let b = textw_extent(run.font, &run.text[..e - run.start]);
        let x = rc.left + run.x + run.pad;
        let top = rc.top + r.line_y[run.line];
        let mut h = rect(x + a, top, x + b, top + r.line_h[run.line]);
        if r.single && h.right > rc.right {
            h.right = rc.right;
        }
        if h.right > h.left {
            cv.fill_rect(&h, color);
        }
    }
}

// MARK: - Text helpers

/// Text with an ellipsis is drawn by DrawText and cannot be selected; everything else is laid out in runs.
fn uses_runs(flags: TextFlags) -> bool {
    flags & (DT_END_ELLIPSIS | DT_PATH_ELLIPSIS | DT_WORD_ELLIPSIS) == 0
}

/// Tabs to the next multiple of eight columns.
fn expand_tabs(text: &str) -> String {
    let mut out = String::with_capacity(text.len() * 2);
    let mut col = 0usize;
    for c in text.chars() {
        if c == '\t' {
            let spaces = 8 - col % 8;
            out.extend(std::iter::repeat_n(' ', spaces));
            col += spaces;
        } else {
            out.push(c);
            col = if c == '\n' { 0 } else { col + 1 };
        }
    }
    out
}

/// A run of code with its tabs expanded to the next multiple of four from `*col`; `*col` follows.
fn expand_code_tabs(text: &str, col: &mut usize) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if c == '\t' {
            let spaces = 4 - *col % 4;
            out.extend(std::iter::repeat_n(' ', spaces));
            *col += spaces;
        } else {
            out.push(c);
            *col += 1;
        }
    }
    out
}

/// Lays an item's text out in runs following its DT_ flags, so it paints and selects as one.
fn text_runs(it: &mut Item) {
    let flags = it.flags;
    let single = flags & DT_SINGLELINE != 0;
    let w = it.rc.right - it.rc.left;
    let h = it.rc.bottom - it.rc.top;
    let align = if flags & DT_CENTER != 0 {
        Align::Center
    } else if flags & DT_RIGHT != 0 {
        Align::Right
    } else {
        Align::Left
    };
    let source = it.text.as_deref().unwrap_or("");
    let mut text = if flags & DT_EXPANDTABS != 0 { expand_tabs(source) } else { source.to_string() };
    if single {
        text = text.replace('\n', " ");
    }
    let mut r = rich_layout(&text, if single { 100000 } else { w }, it.font, it.color, true, 0, align, w);
    r.single = single;
    if single {
        let dy = if flags & DT_VCENTER != 0 {
            (h - r.height) / 2
        } else if flags & DT_BOTTOM != 0 {
            h - r.height
        } else {
            0
        };
        if dy != 0 {
            r.offset(0, dy);
        }
    }
    it.sel = Some(r);
    it.paint = Paint::Runs;
}

fn button_height() -> i32 {
    // 18px line + 5px padding + 1px border, each side.
    font_height(FontId::Footnote) + px(12)
}
fn button_width(text: &str) -> i32 {
    px(10) * 2 + text_width(text, FontId::Footnote) + 2
}
fn segment_width(title: &str) -> i32 {
    px(6) * 2 + text_width(title, FontId::Caption2) + 2
}
/// Measured by the painters themselves so the layout matches what is drawn: (width, height).
fn badge_size(b: &BadgeSpec) -> (i32, i32) {
    if b.chip {
        draw_chip(None, 0, 0, &b.text, b.color, 0)
    } else {
        draw_badge(None, 0, 0, b.glyph, &b.text, b.color, 0)
    }
}

/// The region's bar thumb, in content coordinates; `None` while the region does not overflow.
fn region_thumb(r: &DocRegion) -> Option<RECT> {
    if r.max <= 0 {
        return None;
    }
    let track = r.view.bottom - r.view.top;
    let total = track + r.max;
    let h = (track * track / total).max(px(24));
    let y = r.view.top + (track - h) * r.scroll / r.max;
    Some(rect(r.view.right - px(7), y, r.view.right - px(1), y + h))
}

/// The character boundary nearest `x` within a run's text; `x` is from the text's left edge.
fn run_char_at(run: &Run, x: i32) -> usize {
    if x <= 0 || run.len == 0 {
        return 0;
    }
    let mut k = textw_fit(run.font, &run.text, x);
    if k < run.len {
        let a = textw_extent(run.font, &run.text[..k]);
        let b = textw_extent(run.font, &run.text[..k + 1]);
        if x > (a + b) / 2 {
            k += 1;
        }
    }
    k
}

/// The plain-text offset nearest a point relative to the runs' origin.
fn rich_hit(r: &Rich, x: i32, y: i32) -> usize {
    let lines = r.lines();
    if lines == 0 || y < r.line_y[0] {
        return 0;
    }
    let last = lines - 1;
    if y >= r.line_y[last] + r.line_h[last] {
        return r.plain.len();
    }
    let l = (0..lines).find(|&k| y < r.line_y[k] + r.line_h[k]).unwrap_or(last);
    let mut end: Option<&Run> = None;
    for run in r.runs.iter().filter(|run| run.line == l) {
        end = Some(run);
        if x < run.x + run.w {
            if x < run.x {
                return run.start;
            }
            return run.start + run_char_at(run, x - run.x - run.pad);
        }
    }
    match end {
        Some(end) => end.start + end.len,
        // A blank line.
        None => r.line_start.get(l).copied().unwrap_or(0),
    }
}

/// Case folding for find, as `CompareStringOrdinal(.., TRUE)`: each UTF-16 unit by its simple uppercase.
fn fold_unit(u: u16) -> u16 {
    let Some(c) = char::from_u32(u32::from(u)) else { return u };
    let mut upper = c.to_uppercase();
    match (upper.next(), upper.next()) {
        (Some(one), None) if (one as u32) <= 0xFFFF => one as u32 as u16,
        _ => u,
    }
}

fn is_wspace(u: u16) -> bool {
    char::from_u32(u32::from(u)).is_some_and(char::is_whitespace)
}

impl Doc {
    /// An empty document.
    pub fn new() -> Doc {
        Doc::default()
    }
    /// Clears the items and starts a layout at the given width.
    pub fn begin(&mut self, width: i32) {
        self.items.clear();
        self.width = width;
        self.y = 0;
        self.content_width = width;
        self.hover = None;
        self.pressed = None;
        self.scroll_width = width;
        self.full_width = width;
        self.sticky_first = 0;
        self.sticky_last = 0;
        self.sticky_limit = 0;
        self.sticky_shift = 0;
        self.pin_last = 0;
        self.pin_bottom = 0;
        self.pin_shift = 0;
        self.kept_regions = std::mem::take(&mut self.regions);
        self.drag_first = 0;
        self.drag_last = 0;
        self.picture = None;
    }
    /// Ends the layout: the find matches are found again in the new items.
    pub fn end(&mut self) {
        self.search_rebuild();
    }
    /// The item at `index`, if there is one.
    pub fn item(&self, index: usize) -> Option<&Item> {
        self.items.get(index)
    }
    /// The item at `index`, if there is one, to change.
    pub fn item_mut(&mut self, index: usize) -> Option<&mut Item> {
        self.items.get_mut(index)
    }
    /// The number of items.
    pub fn count(&self) -> usize {
        self.items.len()
    }
    /// True when `item` is the item under the mouse.
    pub fn item_hovered(&self, item: &Item) -> bool {
        self.hover.and_then(|h| self.items.get(h)).is_some_and(|h| std::ptr::eq(h, item))
    }
    /// True when `item` is the pressed item.
    pub fn item_pressed(&self, item: &Item) -> bool {
        self.pressed.and_then(|h| self.items.get(h)).is_some_and(|h| std::ptr::eq(h, item))
    }
    /// The content height: the cursor after the last stacked item.
    pub fn height(&self) -> i32 {
        self.y
    }
    /// The window the sticky group shows through, in content coordinates (C `doc->sticky_view`).
    pub fn sticky_view(&self) -> RECT {
        self.sticky_view
    }
    /// The sticky group's own scroll inside its window (C `doc->sticky_scroll`); it survives layouts.
    pub fn sticky_scroll(&self) -> i32 {
        self.sticky_scroll
    }
    /// Sets the sticky group's own scroll; the next `set_view` clamps it (C `doc->sticky_scroll = ..`).
    pub fn set_sticky_scroll(&mut self, scroll: i32) {
        self.sticky_scroll = scroll;
    }
    /// The sticky group's items, `[first, last)` (C `doc->sticky_first`, `sticky_last`).
    pub fn sticky_range(&self) -> (usize, usize) {
        (self.sticky_first, self.sticky_last)
    }
    /// How many regions the previous layout had, whose scroll this one keeps (C `doc->regions_kept`).
    pub fn regions_kept(&self) -> usize {
        self.kept_regions.len()
    }
    /// Forgets the scroll the previous layout's region `index` had, so the next `region` at that index starts at the
    /// top (C `doc->regions[index].scroll = 0` before laying it out).
    pub fn reset_region_scroll(&mut self, index: usize) {
        if let Some(r) = self.kept_regions.get_mut(index) {
            r.scroll = 0;
        }
    }

    /// Adds an item at an explicit rectangle without moving the cursor.
    pub fn add(&mut self, rc: &RECT, paint: Paint) -> usize {
        self.items.push(Item { rc: *rc, paint, color: theme().text, font: FontId::Body, ..Default::default() });
        if rc.right > self.content_width {
            self.content_width = rc.right;
        }
        self.items.len() - 1
    }
    /// Wrapped text stacked at the cursor; returns the item and advances.
    pub fn text(&mut self, x: i32, w: i32, text: &str, f: FontId, color: Color, flags: TextFlags) -> usize {
        let single = flags & DT_SINGLELINE != 0;
        let rc = rect(x, self.y, x + w, self.y + if single { font_height(f) } else { 0 });
        let i = self.text_at(&rc, text, f, color, flags | if single { 0 } else { DT_WORDBREAK | DT_EDITCONTROL });
        let it = &mut self.items[i];
        if !single {
            let h = match &it.sel {
                Some(r) => r.height,
                None => measure_text(text, w, f, flags & !DT_VCENTER),
            };
            it.rc.bottom = it.rc.top + h;
        }
        self.y = it.rc.bottom;
        i
    }
    /// Text at an explicit rectangle.
    pub fn text_at(&mut self, rc: &RECT, text: &str, f: FontId, color: Color, flags: TextFlags) -> usize {
        let i = self.add(rc, Paint::Text);
        let it = &mut self.items[i];
        it.text = Some(text.to_string());
        it.font = f;
        it.color = color;
        it.flags = flags;
        if uses_runs(flags) {
            text_runs(it);
        }
        i
    }
    /// One line of source code at `rc`, coloured span by span (none paints it in the text colour), selectable;
    /// tabs stop every four columns on a monospaced grid `advance` hundredths of a pixel wide.
    pub fn code_line(&mut self, rc: &RECT, text: &str, spans: &[DocSpan], f: FontId, advance: i32) -> usize {
        let i = self.add(rc, Paint::Runs);
        let mut r = Rich { single: true, ..Default::default() };
        let line_h = font_height(f);
        let mut col = 0usize;
        let whole = [DocSpan { start: 0, len: text.len(), color: theme().text }];
        let spans = if spans.is_empty() { &whole[..] } else { spans };
        for span in spans {
            if span.len == 0 {
                continue;
            }
            let Some(part) = text.get(span.start..span.start + span.len) else { continue };
            let from = col;
            let units = wide(&expand_code_tabs(part, &mut col));
            // On the grid: the run starts at its first column and ends where the next one starts, measuring nothing.
            let x = (from as i64 * advance as i64 / 100) as i32;
            let w = (col as i64 * advance as i64 / 100) as i32 - x;
            let start = r.plain.len();
            r.plain.extend_from_slice(&units);
            r.runs.push(Run {
                x,
                w,
                wt: w,
                h: line_h,
                font: f,
                color: span.color,
                start,
                len: units.len(),
                text: units,
                ..Default::default()
            });
        }
        r.line_y = vec![0];
        r.line_h = vec![line_h];
        r.line_start = vec![0];
        r.height = line_h;
        let dy = (rc.bottom - rc.top - line_h) / 2;
        if dy > 0 {
            r.offset(0, dy);
        }
        let it = &mut self.items[i];
        it.sel = Some(r);
        it.font = f;
        // Copied, an empty line keeps its place among the others.
        it.cell = true;
        i
    }
    /// Inline Markdown (bold, code, links) wrapped in `w`; advances. Links open on click.
    pub fn rich(&mut self, x: i32, w: i32, inline_markdown: &str, base: FontId, color: Color) -> usize {
        let r = rich_layout(inline_markdown, w, base, color, false, px(4), Align::Left, 0);
        let rc = rect(x, self.y, x + w, self.y + r.height);
        let i = self.add(&rc, Paint::Runs);
        let has_link = r.runs.iter().any(|run| run.link);
        self.y += r.height;
        let it = &mut self.items[i];
        it.sel = Some(r);
        it.text = Some(inline_markdown.to_string());
        if has_link {
            it.action = ACTION_OPEN_LINK;
            it.hand = true;
        }
        i
    }
    /// Block Markdown: paragraphs, headings, bullets, quotes, code with a copy button, tables, rules; advances. The
    /// pictures a block links to follow it when the document has a `picture` layout.
    pub fn markdown(&mut self, x: i32, w: i32, source: &str, base: FontId) {
        let th = theme();
        let blocks = md_parse(source);
        let gap = px(6);
        for (i, b) in blocks.iter().enumerate() {
            if i > 0 {
                self.space(gap);
            }
            // Where the block's text starts, and its pictures with it.
            let mut text_x = x;
            let text = b.text.as_deref().unwrap_or("");
            let marker = b.marker.as_deref().unwrap_or("");
            match b.kind {
                MdBlockKind::Paragraph => {
                    self.rich(x, w, text, base, th.text);
                }
                MdBlockKind::Heading => {
                    self.space(px(6));
                    self.rich(x, w, text, FontId::Title3, th.text);
                }
                MdBlockKind::Bullet => {
                    let indent = b.indent * px(16);
                    let top = self.y;
                    let marker_w;
                    if b.task != 0 {
                        // A task list item shows its box instead of a bullet.
                        marker_w = px(22);
                        let br = rect(x + indent + px(1), top + px(2), x + indent + px(15), top + px(16));
                        let bi = self.add(&br, Paint::TaskBox);
                        self.items[bi].arg = isize::from(b.task == 2);
                    } else {
                        marker_w = (text_width(marker, base) + px(8)).max(px(18));
                        let mr = rect(x + indent, top, x + indent + marker_w, top + font_height(base) + px(3));
                        self.text_at(&mr, marker, base, th.secondary, DT_LEFT | DT_BOTTOM | DT_SINGLELINE);
                    }
                    text_x = x + indent + marker_w;
                    self.rich(text_x, w - indent - marker_w, text, base, if b.task == 2 { th.secondary } else { th.text });
                }
                MdBlockKind::Quote => {
                    let top = self.y;
                    text_x = x + px(12);
                    self.rich(text_x, w - px(12), text, base, th.muted);
                    let bar = rect(x, top, x + px(2), self.y);
                    self.add(&bar, Paint::QuoteBar);
                }
                MdBlockKind::Code => {
                    let bx = self.box_begin(x, w, 0, th.sunken, th.line, px(8));
                    self.items[bx].hover_fill = false;
                    let header_h = font_height(FontId::MonoCaption2) + px(12);
                    let hr = rect(x, self.y, x + w, self.y + header_h);
                    let header = self.add(&hr, Paint::CodeHeader(CodeData { language: b.language.clone() }));
                    let hi = &mut self.items[header];
                    hi.action = ACTION_COPY_CODE;
                    hi.copy = Some(text.to_string());
                    hi.hand = true;
                    self.y += header_h;
                    self.space(px(6));
                    self.text(x + px(10), w - px(20), text, FontId::Mono, th.text, DT_WORDBREAK | DT_EXPANDTABS);
                    self.box_end(bx, px(10));
                }
                MdBlockKind::Rule => {
                    self.space(px(4));
                    self.rule(x, w);
                    self.space(px(4));
                }
                MdBlockKind::Table => self.table(x, w, b, base),
            }
            if let Some(mut picture) = self.picture.take() {
                for image in md_block_images(b) {
                    picture(self, text_x, x + w - text_x, &image);
                }
                // The callback may have set a layout of its own; that one wins.
                if self.picture.is_none() {
                    self.picture = Some(picture);
                }
            }
        }
    }

    /// A table sized to its content: columns take what their widest cell wants, then share the width that is left. A
    /// copy button above its right edge copies it as Markdown. The table item paints the grid; each cell is a text
    /// item over it, so it selects and copies like any other text.
    fn table(&mut self, x: i32, w: i32, b: &MdBlock, base: FontId) {
        let th = theme();
        let (rows, cols) = (b.rows, b.cols);
        if cols == 0 || b.cells.len() < rows * cols {
            return;
        }
        let pad = px(8);
        let cell_font = if base == FontId::Body { FontId::Callout } else { base };
        let font_of = |r: usize| if r == 0 { rich_font(cell_font, SPAN_BOLD) } else { cell_font };
        // Natural widths, measured unwrapped.
        let mut want = vec![0; cols];
        for r in 0..rows {
            for (c, want) in want.iter_mut().enumerate() {
                let probe = rich_layout(&b.cells[r * cols + c], 100000, font_of(r), th.text, false, px(3), Align::Left, 0);
                *want = (*want).max(probe.widest() + 2 * pad);
            }
        }
        let min_w = px(48);
        for want in &mut want {
            *want = (*want).max(min_w);
        }
        let total: i32 = want.iter().sum();
        if total > w {
            // Shrink the widest columns first; every column keeps at least a minimum.
            let flexible: i32 = want.iter().filter(|&&v| v > min_w).map(|&v| v - min_w).sum();
            let excess = total - w;
            for want in &mut want {
                if *want <= min_w || flexible <= 0 {
                    continue;
                }
                *want -= (excess as i64 * (*want - min_w) as i64 / flexible as i64) as i32;
            }
        }
        let mut col_x = Vec::with_capacity(cols);
        let mut cx = 0;
        for &v in &want {
            col_x.push(cx);
            cx += v;
        }
        let col_w = want;
        let table_w = cx.min(w);
        let mut cells: Vec<Rich> = Vec::with_capacity(rows * cols);
        let mut row_y = Vec::with_capacity(rows);
        let mut row_h = Vec::with_capacity(rows);
        let mut y = 1;
        for r in 0..rows {
            let mut h = 0;
            for (c, &cw) in col_w.iter().enumerate() {
                let cell_w = (cw - 2 * pad).max(px(16));
                let cell = rich_layout(&b.cells[r * cols + c], cell_w, font_of(r), th.text, false, px(3), Align::Left, 0);
                h = h.max(cell.height);
                cells.push(cell);
            }
            row_y.push(y);
            row_h.push(h + px(10));
            y += h + px(10) + 1;
        }
        let copy_w = text_width("Copy table", FontId::Caption) + px(30);
        let copy_h = font_height(FontId::Caption) + px(8);
        // A table narrower than the button lets it run past its right edge, so the label is not clipped.
        let copy_right = table_w.max(copy_w).min(w);
        let cr = rect((x + copy_right - copy_w).max(x), self.y, x + copy_right, self.y + copy_h);
        let ci = self.add(&cr, Paint::TableCopy);
        let copy = &mut self.items[ci];
        copy.copy = Some(md_table_source(b));
        copy.action = ACTION_COPY_CODE;
        copy.hand = true;
        self.y += copy_h + px(2);
        let rc = rect(x, self.y, x + table_w, self.y + y);
        let grid = TableData { rows, cols, col_x: col_x.clone(), row_y: row_y.clone(), row_h: row_h.clone() };
        self.add(&rc, Paint::Table(grid));
        for (k, mut cell) in cells.into_iter().enumerate() {
            let (r, c) = (k / cols, k % cols);
            let cell_w = col_w[c] - 2 * pad;
            let align = b.aligns.as_bytes().get(c).map_or('l', |&a| a as char);
            let shift = if align == 'l' {
                0
            } else {
                let widest = cell.widest();
                (if align == 'r' { cell_w - widest } else { (cell_w - widest) / 2 }).max(0)
            };
            // The item covers the whole row, its runs moved below the top padding, so a press there lands in this cell.
            cell.offset(0, px(5));
            let cell_rc = rect(
                rc.left + col_x[c] + pad + shift,
                rc.top + row_y[r],
                rc.left + col_x[c] + col_w[c] - pad,
                rc.top + row_y[r] + row_h[r],
            );
            let has_link = cell.runs.iter().any(|run| run.link);
            let ii = self.add(&cell_rc, Paint::Runs);
            let it = &mut self.items[ii];
            it.sel = Some(cell);
            it.cell = true;
            if has_link {
                it.action = ACTION_OPEN_LINK;
                it.hand = true;
            }
        }
        self.y += y;
    }

    /// A rounded box opened at the cursor and closed once its content is laid out; `pad` is inside it.
    pub fn box_begin(&mut self, x: i32, w: i32, pad: i32, fill: Color, border: Color, radius: i32) -> usize {
        let rc = rect(x, self.y, x + w, self.y + pad);
        let i = self.add(&rc, Paint::Box);
        let it = &mut self.items[i];
        it.fill = fill;
        it.border = border;
        it.radius = radius;
        it.hover_fill = true;
        self.y += pad;
        i
    }
    /// Closes a box at the cursor plus `pad`.
    pub fn box_end(&mut self, box_index: usize, pad: i32) {
        self.y += pad;
        if let Some(it) = self.items.get_mut(box_index) {
            it.rc.bottom = self.y;
        }
    }
    /// Makes a box clickable as a whole (a row).
    pub fn box_action(&mut self, box_index: usize, action: i32, arg: isize) {
        if let Some(it) = self.items.get_mut(box_index) {
            it.action = action;
            it.arg = arg;
            it.hand = true;
        }
    }
    /// Moves the cursor down by `h`.
    pub fn space(&mut self, h: i32) {
        self.y += h;
    }
    /// A 1px line in the border colour; advances.
    pub fn rule(&mut self, x: i32, w: i32) -> usize {
        let rc = rect(x, self.y, x + w, self.y + 1);
        let i = self.add(&rc, Paint::Rule);
        self.items[i].color = theme().border;
        self.y += 1;
        i
    }
    /// A custom-painted item stacked at the cursor.
    pub fn custom(&mut self, x: i32, w: i32, h: i32, paint: ItemPaint, action: i32, arg: isize) -> usize {
        let rc = rect(x, self.y, x + w, self.y + h);
        let i = self.add(&rc, Paint::Custom(paint));
        let it = &mut self.items[i];
        it.action = action;
        it.arg = arg;
        it.hand = action != 0;
        self.y += h;
        i
    }
    /// A form field's label in `color`; with `help`, a help glyph after it that shows `help` in a tooltip. Advances.
    pub fn field_label(&mut self, x: i32, w: i32, label: &str, color: Color, help: Option<&str>) -> usize {
        let flags = DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS;
        let Some(help) = help.filter(|h| !h.is_empty()) else {
            return self.text(x, w, label, FontId::Footnote, color, flags);
        };
        let size = px(18);
        let gap = px(4);
        let top = self.y;
        let lw = (text_width(label, FontId::Footnote) + 2).min(w - size - gap).max(0);
        let i = self.text(x, lw, label, FontId::Footnote, color, flags);
        let mid = (top + self.y) / 2;
        let r = rect(x + lw + gap, mid - size / 2, x + lw + gap + size, mid - size / 2 + size);
        let hi = self.add(&r, Paint::Help);
        let it = &mut self.items[hi];
        it.action = ACTION_TIP;
        // The hints' inline code reads as plain text in a tooltip.
        it.tip = Some(help.replace('`', ""));
        i
    }
    /// A glyph followed by text, in one colour; advances.
    pub fn label(&mut self, x: i32, w: i32, glyph: char, text: &str, f: FontId, color: Color) -> usize {
        let d = LabelData { glyph, glyph_font: FontId::IconSmall, glyph_w: px(16) };
        let mut r = rich_layout(text, w - d.glyph_w - px(6), f, color, true, 0, Align::Left, 0);
        r.offset(d.glyph_w + px(6), 0);
        let h = r.height;
        let rc = rect(x, self.y, x + w, self.y + h);
        let i = self.add(&rc, Paint::Label(d));
        let it = &mut self.items[i];
        it.sel = Some(r);
        it.text = Some(text.to_string());
        it.font = f;
        it.color = color;
        it.flags = DT_WORDBREAK | DT_EDITCONTROL;
        self.y += h;
        i
    }
    /// An error notice: danger colour, wrapped; advances.
    pub fn notice(&mut self, x: i32, w: i32, message: &str) -> usize {
        self.text(x, w, message, FontId::Footnote, theme().danger, DT_LEFT | DT_WORDBREAK)
    }
    /// A boxed error notice on a tinted background.
    pub fn notice_box(&mut self, x: i32, w: i32, message: &str) -> usize {
        let th = theme();
        let fill = blend(th.danger, th.canvas, 0.15);
        let bx = self.box_begin(x, w, px(10), fill, th.danger, px(8));
        self.items[bx].hover_fill = false;
        self.notice(x + px(12), w - px(24), message);
        self.box_end(bx, px(12));
        bx
    }
    /// A button sized to its text at (x, cursor); `w` 0 fits the text, -1 stretches to the doc width from x. Advances.
    #[allow(clippy::too_many_arguments)]
    pub fn button(&mut self, x: i32, w: i32, text: &str, style: ButtonStyle, action: i32, arg: isize, enabled: bool) -> usize {
        let plain = style == ButtonStyle::Plain;
        let h = if plain { font_height(FontId::Caption) + px(6) } else { button_height() };
        let tw = if plain { text_width(text, FontId::Caption) + px(2) } else { button_width(text) };
        let width = if w > 0 {
            w
        } else if w < 0 {
            self.width - x
        } else {
            tw
        };
        let rc = rect(x, self.y, x + width, self.y + h);
        let i = self.add(&rc, Paint::Button(ButtonData { style, enabled, compact: w <= 0, glyph: '\0' }));
        let it = &mut self.items[i];
        it.text = Some(text.to_string());
        if enabled {
            it.action = action;
            it.arg = arg;
            it.hand = true;
        }
        self.y += h;
        i
    }
    /// A line of small buttons laid out left to right, wrapping within `w`; advances. The first item, if any.
    pub fn button_row(&mut self, x: i32, w: i32, buttons: &[ButtonSpec]) -> Option<usize> {
        // `flex flex-wrap items-center gap-1.5`: the buttons wrap, 6px apart.
        let gap = px(6);
        let row_h = button_height();
        let (mut cx, mut cy) = (0, 0);
        let mut first = None;
        for b in buttons {
            let plain = b.style == ButtonStyle::Plain;
            let h = if plain { font_height(FontId::Caption) + px(6) } else { row_h };
            let bw = (if plain { text_width(&b.text, FontId::Caption) + px(2) } else { button_width(&b.text) }).min(w);
            if cx > 0 && cx + bw > w {
                cx = 0;
                cy += row_h + gap;
            }
            let top = self.y + cy + (row_h - h) / 2;
            let rc = rect(x + cx, top, x + cx + bw, top + h);
            let data = ButtonData { style: b.style, enabled: b.enabled, compact: true, glyph: b.glyph };
            let i = self.add(&rc, Paint::Button(data));
            let it = &mut self.items[i];
            it.text = Some(b.text.clone());
            if b.enabled {
                it.action = b.action;
                it.arg = b.arg;
                it.hand = true;
            }
            first.get_or_insert(i);
            cx += bw + gap;
        }
        if !buttons.is_empty() {
            self.y += cy + row_h;
        }
        first
    }
    /// A row of small toggle buttons (a segmented picker); `selected` is the chosen index. Advances. A click carries
    /// `arg_base + index` of the segment under the mouse (the pane resolves it with [`Doc::segment_arg`]).
    #[allow(clippy::too_many_arguments)]
    pub fn segments(&mut self, x: i32, w: i32, titles: &[&str], selected: Option<usize>, action: i32, arg_base: isize, enabled: bool) -> usize {
        let h = font_height(FontId::Caption2) + px(4);
        let total: i32 = titles.iter().enumerate().map(|(k, t)| segment_width(t) + if k > 0 { px(4) } else { 0 }).sum();
        let rc = rect(x, self.y, x + total.min(w), self.y + h);
        let data = SegmentData { titles: titles.iter().map(|t| t.to_string()).collect(), selected, enabled, arg_base };
        let i = self.add(&rc, Paint::Segments(data));
        let it = &mut self.items[i];
        it.fill = theme().raise;
        if enabled {
            it.action = action;
            it.arg = arg_base;
            it.hand = true;
        }
        self.y += h;
        i
    }
    /// The arg a click at content x on item `index` carries: a segmented picker's segment, else the item's arg.
    pub fn segment_arg(&self, index: usize, x: i32) -> isize {
        let Some(it) = self.items.get(index) else { return 0 };
        let Paint::Segments(d) = &it.paint else { return it.arg };
        if d.titles.is_empty() {
            return d.arg_base;
        }
        let mut cx = it.rc.left;
        let mut idx = d.titles.len() - 1;
        for (i, title) in d.titles.iter().enumerate() {
            let w = segment_width(title);
            if x < cx + w + px(2) {
                idx = i;
                break;
            }
            cx += w + px(4);
        }
        d.arg_base + idx as isize
    }
    /// A progress note ("Loading…" for `None`); advances.
    pub fn loading(&mut self, x: i32, w: i32, text: Option<&str>) -> usize {
        self.space(px(8));
        let i = self.text(x + px(8), w - px(16), text.unwrap_or("Loading\u{2026}"), FontId::Footnote, theme().muted, DT_LEFT);
        self.space(px(8));
        i
    }
    /// An empty-state note; advances. The glyph is not shown, as in the C.
    pub fn empty_state(&mut self, x: i32, w: i32, glyph: char, title: &str, detail: Option<&str>) -> usize {
        let _ = glyph;
        let muted = theme().muted;
        self.space(px(8));
        let first = self.text(x + px(8), w - px(16), title, FontId::Footnote, muted, DT_LEFT | DT_WORDBREAK);
        if let Some(detail) = detail {
            self.space(px(2));
            self.text(x + px(8), w - px(16), detail, FontId::Footnote, muted, DT_LEFT | DT_WORDBREAK);
        }
        self.space(px(8));
        first
    }
    /// A "Label: value" row with the value on the right; advances.
    pub fn labeled(&mut self, x: i32, w: i32, label: &str, value: &str, value_color: Color) -> usize {
        let label_w = text_width(label, FontId::Callout).min(w / 2);
        let h = measure_text(value, w - label_w - px(12), FontId::Callout, DT_WORDBREAK).max(font_height(FontId::Callout));
        let rc = rect(x, self.y, x + w, self.y + h);
        let i = self.add(&rc, Paint::Labeled(LabeledData { value: value.to_string(), value_color, label_w }));
        self.items[i].text = Some(label.to_string());
        self.y += h;
        i
    }
    /// A line of wrapped badges and chips, laid out left to right; advances.
    pub fn badges(&mut self, x: i32, w: i32, badges: &[BadgeSpec], background: Color) -> usize {
        let gap = px(5);
        let (mut cx, mut cy, mut row_h) = (0, 0, 0);
        let mut rects = Vec::with_capacity(badges.len());
        for b in badges {
            let (bw, h) = badge_size(b);
            let bw = bw.min(w);
            if cx > 0 && cx + bw > w {
                cx = 0;
                cy += row_h + gap;
                row_h = 0;
            }
            rects.push(rect(cx, cy, cx + bw, cy + h));
            cx += bw + gap;
            row_h = row_h.max(h);
        }
        let total = if badges.is_empty() { 0 } else { cy + row_h };
        let rc = rect(x, self.y, x + w, self.y + total);
        let i = self.add(&rc, Paint::Badges(BadgesData { specs: badges.to_vec(), rects, background }));
        self.y += total;
        i
    }
    /// The width a line of badges takes, for text laid beside them.
    pub fn badges_width(&self, badges: &[BadgeSpec]) -> i32 {
        badges.iter().enumerate().map(|(i, b)| badge_size(b).0 + if i > 0 { px(5) } else { 0 }).sum()
    }
    /// A section header in small caps style, as an inset grouped list has; advances.
    pub fn section(&mut self, x: i32, w: i32, title: &str) -> usize {
        self.space(px(12));
        let i = self.text(x, w, title, FontId::Caption, theme().muted, DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS);
        self.space(px(4));
        i
    }
    /// Drops the items from `count` on, as when a part of the page is laid out again.
    pub fn truncate(&mut self, count: usize) {
        self.items.truncate(count);
    }

    // MARK: - Sticky items

    fn sticky_active(&self) -> bool {
        self.sticky_first < self.sticky_last
    }
    fn pin_active(&self) -> bool {
        self.pin_last > 0
    }
    /// Whether item `i` is out of reach at content y: the pinned band covers the items scrolled beneath it, and the
    /// pinned items are only under the mouse within the band.
    fn pin_covered(&self, i: usize, y: i32) -> bool {
        self.pin_active() && ((i < self.pin_last) != (y < self.pin_shift + self.pin_bottom))
    }
    fn sticky_move(&mut self, shift: i32) {
        let delta = shift - self.sticky_shift;
        if delta == 0 {
            return;
        }
        for it in &mut self.items[self.sticky_first..self.sticky_last] {
            offset_rect(&mut it.rc, 0, delta);
        }
        self.sticky_shift = shift;
    }
    /// A sticky item scrolled out of the group's window at this content y.
    fn sticky_hidden(&self, i: usize, y: i32) -> bool {
        self.sticky_active()
            && i >= self.sticky_first
            && i < self.sticky_last
            && (y < self.sticky_view.top || y >= self.sticky_view.bottom)
    }

    /// Items [first, last) follow the scroll down to `limit`, as a sidebar beside a long column (CSS sticky): they
    /// stay in view, and one taller than the view scrolls on its own inside a window the view's height, as GitHub's
    /// file tree does. The page needs room for that window: `limit` at least the group's top plus the view's height
    /// less 24px. One group per document; its own scroll survives layouts.
    pub fn sticky(&mut self, first: usize, last: usize, limit: i32) {
        let last = last.min(self.items.len());
        self.sticky_first = first;
        self.sticky_last = last.max(first);
        if self.sticky_first > self.items.len() {
            self.sticky_first = self.sticky_last;
        }
        self.sticky_limit = limit;
        self.sticky_shift = 0;
    }
    /// Items [0, last), laid out above `bottom`, stay at the top of the view as a fixed header: the rest scrolls
    /// beneath them, clipped at `bottom`, and a sticky group's window starts below them. One band per document.
    pub fn pin(&mut self, last: usize, bottom: i32) {
        self.pin_last = last.min(self.items.len());
        self.pin_bottom = bottom;
        self.pin_shift = 0;
    }

    // MARK: - Scrolling regions

    pub(crate) fn restore_region_scrolls(&mut self, scrolls: &[i32]) {
        for (index, &scroll) in scrolls.iter().take(self.regions.len()).enumerate() {
            self.region_scroll(index, scroll);
        }
    }

    fn region_scroll(&mut self, k: usize, scroll: i32) {
        let r = &mut self.regions[k];
        let scroll = scroll.min(r.max).max(0);
        let delta = r.scroll - scroll;
        if delta == 0 {
            return;
        }
        r.scroll = scroll;
        let (first, last) = (r.first, r.last);
        for it in &mut self.items[first..last] {
            offset_rect(&mut it.rc, 0, delta);
        }
    }
    /// Items [first, last) scroll on their own inside `view` (content coordinates), as a board's column does: clipped
    /// to it, with a thin bar at its right edge while they overflow. `bottom` is the content y they end at, padding
    /// included. A region keeps its scroll through layouts that lay it out at the same index.
    pub fn region(&mut self, first: usize, last: usize, view: &RECT, bottom: i32) {
        let last = last.min(self.items.len());
        let first = first.min(last);
        let index = self.regions.len();
        let kept = self.kept_regions.get(index).map_or(0, |r| r.scroll);
        self.regions.push(DocRegion { first, last, view: *view, bottom, scroll: 0, max: (bottom - view.bottom).max(0) });
        self.region_scroll(index, kept);
    }
    /// The region item `i` scrolls in.
    fn region_of(&self, i: usize) -> Option<&DocRegion> {
        self.regions.iter().find(|r| i >= r.first && i < r.last)
    }
    /// A region's item out of reach at a content point: the region shows it only through its window.
    fn region_hidden(&self, i: usize, x: i32, y: i32) -> bool {
        self.region_of(i).is_some_and(|r| !in_view(&r.view, x, y))
    }
    /// Scrolls the region under a content point by `dy`; false when there is none or it does not overflow.
    pub fn region_wheel(&mut self, x: i32, y: i32, dy: i32) -> bool {
        let Some(k) = self.regions.iter().position(|r| in_view(&r.view, x, y)) else { return false };
        if self.regions[k].max <= 0 {
            return false;
        }
        let scroll = self.regions[k].scroll + dy;
        self.region_scroll(k, scroll);
        true
    }
    /// The region whose bar is under a content point, with the bar's thumb top, for dragging it.
    pub fn region_thumb_at(&self, x: i32, y: i32) -> Option<(usize, i32)> {
        self.regions.iter().enumerate().find_map(|(k, r)| {
            let t = region_thumb(r)?;
            // A little wider than it is drawn, as it is thin.
            (x >= t.left - px(4) && x < t.right + px(2) && y >= t.top && y < t.bottom).then_some((k, t.top))
        })
    }
    /// Scrolls region `r` so its thumb's top is at content y `thumb_top`.
    pub fn region_drag(&mut self, r: usize, thumb_top: i32) {
        let Some(region) = self.regions.get(r) else { return };
        let Some(t) = region_thumb(region) else { return };
        let room = (region.view.bottom - region.view.top) - (t.bottom - t.top);
        if room > 0 {
            let scroll = (thumb_top - region.view.top) * region.max / room;
            self.region_scroll(r, scroll);
        }
    }
    /// Moves the pinned and sticky items for the scroll offset and the visible height; their rectangles stay in
    /// content coordinates.
    pub fn set_view(&mut self, scroll_y: i32, view_height: i32) {
        if self.pin_active() && scroll_y != self.pin_shift {
            let delta = scroll_y - self.pin_shift;
            for it in &mut self.items[..self.pin_last] {
                offset_rect(&mut it.rc, 0, delta);
            }
            self.pin_shift = scroll_y;
        }
        if !self.sticky_active() {
            self.sticky_scroll = 0;
            self.sticky_max = 0;
            return;
        }
        // The group's bounds where it was laid out.
        let group = &self.items[self.sticky_first..self.sticky_last];
        let mut top = group.iter().map(|it| it.rc.top).min().unwrap_or(0);
        let mut bottom = group.iter().map(|it| it.rc.bottom).max().unwrap_or(0);
        let left = group.iter().map(|it| it.rc.left).min().unwrap_or(0);
        let right = group.iter().map(|it| it.rc.right).max().unwrap_or(0);
        top -= self.sticky_shift;
        bottom -= self.sticky_shift;
        // The window keeps a 12px margin in the view and stops at the limit; the group scrolls inside it. Under a
        // pinned band it stays where it was laid out, below the band.
        let pad = px(12);
        let height = bottom - top;
        let head = if self.pin_active() { top.max(self.pin_bottom) } else { pad };
        let want = (view_height - head - pad).min(height).max(0);
        let mut win_top = scroll_y + head;
        if win_top > self.sticky_limit - want {
            win_top = self.sticky_limit - want;
        }
        if win_top < top {
            win_top = top;
        }
        let mut win_bottom = scroll_y + view_height - pad;
        if win_bottom > win_top + height {
            win_bottom = win_top + height;
        }
        if win_bottom > self.sticky_limit {
            win_bottom = self.sticky_limit;
        }
        if win_bottom < win_top {
            win_bottom = win_top;
        }
        self.sticky_max = height - (win_bottom - win_top);
        self.sticky_scroll = self.sticky_scroll.min(self.sticky_max).max(0);
        self.sticky_view = rect(left, win_top, right, win_bottom);
        self.sticky_move(win_top - top - self.sticky_scroll);
    }
    /// Scrolls the sticky group by `dy` when the content point is over its window and it overflows; false otherwise.
    pub fn sticky_wheel(&mut self, x: i32, y: i32, dy: i32) -> bool {
        if !self.sticky_active() || self.sticky_max <= 0 || !in_view(&self.sticky_view, x, y) {
            return false;
        }
        let s = (self.sticky_scroll + dy).min(self.sticky_max).max(0);
        self.sticky_move(self.sticky_shift - (s - self.sticky_scroll));
        self.sticky_scroll = s;
        true
    }

    // MARK: - Carrying a box

    /// Starts carrying `box_index` (a `box_begin` item) with the items inside it: its place shows an empty slot until
    /// the next layout or `drag(None)`.
    pub fn drag(&mut self, box_index: Option<usize>) {
        self.drag_first = 0;
        self.drag_last = 0;
        let Some(bx) = box_index.filter(|&b| b < self.items.len()) else { return };
        let b = self.items[bx].rc;
        let mut last = bx + 1;
        while let Some(it) = self.items.get(last) {
            let r = &it.rc;
            if r.left < b.left || r.right > b.right || r.top < b.top || r.bottom > b.bottom {
                break;
            }
            last += 1;
        }
        self.drag_first = bx;
        self.drag_last = last;
    }
    /// Paints the carried box and what is inside it with its top left at (x, y), in the canvas's coordinates.
    pub fn paint_dragged(&self, cv: &mut Canvas, x: i32, y: i32) {
        if self.drag_first >= self.drag_last {
            return;
        }
        let th = theme();
        let bx = &self.items[self.drag_first];
        let dx = x - bx.rc.left;
        let dy = y - bx.rc.top;
        // Lifted off the page: a shadow under it and the accent round it.
        let shadow = offset(&bx.rc, dx + px(3), dy + px(4));
        let shade = blend(rgb(0, 0, 0), th.canvas, 0.35);
        cv.fill_round_rect(&shadow, bx.radius, shade, shade);
        for i in self.drag_first..self.drag_last {
            let it = &self.items[i];
            let rc = offset(&it.rc, dx, dy);
            if i == self.drag_first {
                cv.fill_round_rect(&rc, it.radius, it.fill, th.accent);
            } else {
                self.paint_kind(i, cv, &rc);
            }
        }
    }

    // MARK: - Paint

    /// Paints item `i` at `rc`, its rectangle in canvas coordinates.
    fn paint_kind(&self, i: usize, cv: &mut Canvas, rc: &RECT) {
        let th = theme();
        let it = &self.items[i];
        match &it.paint {
            Paint::None => {}
            Paint::Custom(f) => f(self, it, cv, rc),
            Paint::Text => {
                let mut r = *rc;
                cv.draw_text(it.text.as_deref().unwrap_or(""), &mut r, it.font, it.color, it.flags);
            }
            Paint::Runs => self.rich_paint(Some(i), it.sel.as_ref(), cv, rc),
            Paint::Box => {
                let (mut fill, mut border) = (it.fill, it.border);
                if it.action != 0 && it.hover_fill && self.item_hovered(it) {
                    if it.border != it.fill {
                        border = th.accent_dim;
                    } else {
                        fill = th.raise;
                    }
                }
                if it.action != 0 && self.item_pressed(it) {
                    fill = blend(th.ink, fill, 0.06);
                }
                cv.fill_round_rect(rc, it.radius, fill, border);
            }
            Paint::Rule => cv.draw_line(rc.left, rc.top, rc.right, rc.top, it.color),
            Paint::Label(d) => {
                let g = rect(rc.left, rc.top, rc.left + d.glyph_w, rc.top + font_height(it.font) + px(2));
                cv.draw_glyph(d.glyph, &g, d.glyph_font, it.color);
                self.rich_paint(Some(i), it.sel.as_ref(), cv, rc);
            }
            Paint::Help => {
                cv.draw_glyph('\u{E9CE}', rc, FontId::IconSmall, if self.item_hovered(it) { th.ink } else { th.muted });
            }
            Paint::Button(d) => self.paint_button(it, d, cv, rc),
            Paint::Segments(d) => {
                let mut x = rc.left;
                for (k, title) in d.titles.iter().enumerate() {
                    let w = segment_width(title);
                    let mut seg = rect(x, rc.top, x + w, rc.bottom);
                    let selected = d.selected == Some(k);
                    let mut c = if selected { if k == 0 { th.danger } else { th.accent } } else { th.muted };
                    if !d.enabled {
                        c = blend(c, th.raise, 0.5);
                    }
                    let fill = if it.fill != 0 { it.fill } else { th.raise };
                    cv.fill_round_rect(&seg, px(4), fill, if selected { c } else { th.line });
                    cv.draw_text(title, &mut seg, FontId::Caption2, c, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
                    x += w + px(4);
                }
            }
            Paint::Labeled(d) => {
                let mut l = rect(rc.left, rc.top, rc.left + d.label_w, rc.bottom);
                let label = it.text.as_deref().unwrap_or("");
                cv.draw_text(label, &mut l, FontId::Callout, th.text, DT_LEFT | DT_TOP | DT_SINGLELINE | DT_END_ELLIPSIS);
                let mut v = rect(rc.left + d.label_w + px(12), rc.top, rc.right, rc.bottom);
                cv.draw_text(&d.value, &mut v, FontId::Callout, d.value_color, DT_RIGHT | DT_TOP | DT_WORDBREAK | DT_EDITCONTROL);
            }
            Paint::Badges(d) => {
                for (b, r) in d.specs.iter().zip(&d.rects) {
                    let (x, y) = (rc.left + r.left, rc.top + r.top);
                    if b.chip {
                        draw_chip(Some(cv), x, y, &b.text, b.color, d.background);
                    } else {
                        draw_badge(Some(cv), x, y, b.glyph, &b.text, b.color, d.background);
                    }
                }
            }
            Paint::CodeHeader(d) => {
                let mut l = rect(rc.left + px(12), rc.top, rc.right - px(40), rc.bottom);
                let language = d.language.as_deref().unwrap_or("code");
                let flags = DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS;
                cv.draw_text(language, &mut l, FontId::MonoCaption2, th.secondary, flags);
                let g = rect(rc.right - px(34), rc.top, rc.right - px(6), rc.bottom);
                if self.item_hovered(it) {
                    let tint = blend(th.text, th.code, 0.06);
                    cv.fill_round_rect(&g, px(6), tint, tint);
                }
                cv.draw_glyph('\u{E8C8}', &g, FontId::IconSmall, th.secondary);
                cv.draw_line(rc.left, rc.bottom - 1, rc.right, rc.bottom - 1, th.border);
            }
            Paint::QuoteBar => cv.fill_rect(&rect(rc.left, rc.top, rc.left + px(2), rc.bottom), th.line),
            Paint::TaskBox => {
                let checked = it.arg != 0;
                let border = if checked { th.accent } else { blend(th.text, th.background, 0.35) };
                cv.fill_round_rect(rc, px(3), if checked { th.accent } else { th.elevated }, border);
                if checked {
                    cv.draw_check_mark(rc, th.white);
                }
            }
            Paint::Table(t) => {
                // Header tint and a grid.
                for r in 0..t.rows {
                    let row = rect(rc.left, rc.top + t.row_y[r], rc.right, rc.top + t.row_y[r] + t.row_h[r]);
                    if r == 0 {
                        cv.fill_rect(&row, th.raise);
                    }
                    cv.draw_line(rc.left, row.bottom, rc.right, row.bottom, th.line);
                }
                cv.draw_line(rc.left, rc.top, rc.right, rc.top, th.border);
                for c in 0..=t.cols {
                    let x = if c < t.cols { rc.left + t.col_x[c] } else { rc.right - 1 };
                    cv.draw_line(x, rc.top, x, rc.bottom, th.border);
                }
            }
            Paint::TableCopy => {
                if self.item_hovered(it) {
                    cv.fill_round_rect(rc, px(6), th.raise, th.raise);
                }
                let g = rect(rc.left + px(4), rc.top, rc.left + px(22), rc.bottom);
                cv.draw_glyph('\u{E8C8}', &g, FontId::IconSmall, th.secondary);
                let mut l = rect(g.right + px(2), rc.top, rc.right - px(6), rc.bottom);
                cv.draw_text("Copy table", &mut l, FontId::Caption, th.secondary, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
            }
        }
    }

    fn paint_button(&self, it: &Item, d: &ButtonData, cv: &mut Canvas, rc: &RECT) {
        let th = theme();
        let hovered = self.item_hovered(it) && d.enabled;
        let pressed = self.item_pressed(it) && d.enabled;
        let (mut fill, border, mut text);
        match d.style {
            ButtonStyle::Prominent => {
                let c = if !d.enabled {
                    blend(th.accent, th.raise, 0.5)
                } else if hovered {
                    th.accent_dim
                } else {
                    th.accent
                };
                fill = c;
                border = c;
                text = th.on_accent;
            }
            ButtonStyle::Destructive => {
                fill = th.raise;
                border = if hovered { th.danger } else { th.line };
                text = if hovered { th.danger } else { th.ink };
            }
            ButtonStyle::Plain => {
                fill = if it.fill != 0 { it.fill } else { th.canvas };
                border = fill;
                text = th.accent;
            }
            ButtonStyle::Bordered => {
                fill = th.raise;
                border = if hovered { th.accent_dim } else { th.line };
                text = th.ink;
            }
        }
        if pressed {
            fill = blend(th.ink, fill, 0.08);
        }
        if !d.enabled && d.style != ButtonStyle::Prominent {
            text = th.muted;
        }
        let label = it.text.as_deref().unwrap_or("");
        if d.style == ButtonStyle::Plain {
            let mut t = *rc;
            cv.draw_text(label, &mut t, FontId::Caption, text, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
            if hovered {
                let tw = text_width(label, FontId::Caption);
                cv.draw_line(rc.left, rc.bottom - px(3), rc.left + tw, rc.bottom - px(3), text);
            }
            return;
        }
        cv.fill_round_rect(rc, px(7), fill, border);
        let mut t = rect(rc.left + px(10), rc.top, rc.right - px(10) + 2, rc.bottom);
        let align = if d.compact { DT_LEFT } else { DT_CENTER };
        cv.draw_text(label, &mut t, FontId::Footnote, text, align | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
    }

    /// Paints runs at `rc`, with the find matches and the selection behind them; `item` is `None` for runs that are
    /// not an item's.
    fn rich_paint(&self, item: Option<usize>, r: Option<&Rich>, cv: &mut Canvas, rc: &RECT) {
        let Some(r) = r else { return };
        let th = theme();
        for run in r.runs.iter().filter(|run| run.code) {
            let bg = rect(rc.left + run.x, rc.top + run.y, rc.left + run.x + run.wt, rc.top + run.y + run.h);
            cv.fill_round_rect(&bg, px(4), th.sunken, th.sunken);
        }
        if let Some(i) = item {
            let it = &self.items[i];
            for m in it.match_first..it.match_first + it.match_count {
                let Some(pos) = self.matches.get(m) else { break };
                let color = blend(th.warn, th.background, if m == self.match_current { 0.4 } else { 0.2 });
                rich_highlight(cv, r, pos.offset, pos.offset + self.query.len(), rc, color);
            }
            if let Some((from, to)) = self.item_selection(i) {
                rich_highlight(cv, r, from, to, rc, selection_color());
            }
        }
        for run in &r.runs {
            let mut rr = rect(rc.left + run.x + run.pad, rc.top + run.y, rc.left + run.x + run.w, rc.top + run.y + run.h);
            if r.single {
                if rr.left >= rc.right {
                    continue;
                }
                rr.right = rr.right.min(rc.right);
                cv.draw_textw(&run.text, &mut rr, run.font, run.color, DT_LEFT | DT_BOTTOM | DT_SINGLELINE);
            } else {
                cv.draw_textw(&run.text, &mut rr, run.font, run.color, DT_LEFT | DT_BOTTOM | DT_SINGLELINE | DT_NOCLIP);
            }
            let text_w = run.wt - run.pad * 2;
            if run.strike {
                let mid = rr.bottom - run.h / 2;
                cv.draw_line(rr.left, mid, rr.left + text_w, mid, run.color);
            }
            if run.link {
                let underline = blend(th.accent, th.background, 0.6);
                cv.draw_line(rr.left, rr.bottom - 1, rr.left + text_w, rr.bottom - 1, underline);
            }
        }
    }

    fn paint_item(&self, i: usize, cv: &mut Canvas, scroll_x: i32, scroll_y: i32, clip: &RECT) {
        let it = &self.items[i];
        let rc = offset(&it.rc, -scroll_x, -scroll_y);
        if rc.bottom < clip.top - px(4) || rc.top > clip.bottom + px(4) {
            return;
        }
        if rc.right < clip.left || rc.left > clip.right {
            return;
        }
        // A carried box leaves an empty slot behind.
        if i >= self.drag_first && i < self.drag_last {
            if i == self.drag_first {
                let th = theme();
                cv.fill_round_rect(&rc, it.radius, th.sunken, th.line);
            }
            return;
        }
        self.paint_kind(i, cv, &rc);
    }
    /// The items in [first, last) that scroll with the page; the regions' own are painted through their windows.
    fn paint_items(&self, cv: &mut Canvas, first: usize, last: usize, scroll_x: i32, scroll_y: i32, clip: &RECT) {
        for i in first..last.min(self.items.len()) {
            if self.regions.is_empty() || self.region_of(i).is_none() {
                self.paint_item(i, cv, scroll_x, scroll_y, clip);
            }
        }
    }
    fn paint_regions(&self, cv: &mut Canvas, scroll_x: i32, scroll_y: i32, clip: &RECT) {
        let th = theme();
        for r in &self.regions {
            let v = offset(&r.view, -scroll_x, -scroll_y);
            let Some(within) = intersect(&v, clip) else { continue };
            cv.clip(&within);
            for i in r.first..r.last.min(self.items.len()) {
                self.paint_item(i, cv, scroll_x, scroll_y, &within);
            }
            cv.unclip();
            if let Some(t) = region_thumb(r) {
                cv.fill_round_rect(&offset(&t, -scroll_x, -scroll_y), px(3), th.thumb, th.thumb);
            }
        }
    }
    /// Paints the items whose rectangles meet `clip` (canvas coordinates), the page scrolled by (scroll_x, scroll_y).
    pub fn paint(&self, cv: &mut Canvas, scroll_x: i32, scroll_y: i32, clip: &RECT) {
        if !self.pin_active() {
            self.paint_scrolled(cv, scroll_x, scroll_y, clip);
            return;
        }
        // The scrolling items show below the band, and the pinned ones within it.
        let mut below = *clip;
        below.top = below.top.max(self.pin_bottom);
        if below.top < below.bottom {
            cv.clip(&below);
            self.paint_scrolled(cv, scroll_x, scroll_y, &below);
            cv.unclip();
        }
        let mut band = *clip;
        band.bottom = band.bottom.min(self.pin_bottom);
        cv.clip(&band);
        self.paint_items(cv, 0, self.pin_last, scroll_x, scroll_y, &band);
        cv.unclip();
    }
    /// The items that scroll: all of them but the pinned band, the sticky group through its window.
    fn paint_scrolled(&self, cv: &mut Canvas, scroll_x: i32, scroll_y: i32, clip: &RECT) {
        let first = self.pin_last;
        let count = self.items.len();
        if !self.sticky_active() {
            self.paint_items(cv, first, count, scroll_x, scroll_y, clip);
            self.paint_regions(cv, scroll_x, scroll_y, clip);
            return;
        }
        self.paint_items(cv, first, self.sticky_first, scroll_x, scroll_y, clip);
        // The sticky group shows through its window, with a thin bar at its right edge while it overflows.
        let v = offset(&self.sticky_view, -scroll_x, -scroll_y);
        let within = intersect(&v, clip).unwrap_or_default();
        cv.clip(&v);
        self.paint_items(cv, self.sticky_first, self.sticky_last, scroll_x, scroll_y, &within);
        cv.unclip();
        if self.sticky_max > 0 {
            let track = v.bottom - v.top;
            let total = track + self.sticky_max;
            let thumb = (track * track / total).max(px(24));
            let y = v.top + (track - thumb) * self.sticky_scroll / self.sticky_max;
            let r = rect(v.right - px(6), y, v.right - px(1), y + thumb);
            let c = rgb(0x3C, 0x3B, 0x38);
            cv.fill_round_rect(&r, px(3), c, c);
        }
        self.paint_items(cv, self.sticky_last, count, scroll_x, scroll_y, clip);
        self.paint_regions(cv, scroll_x, scroll_y, clip);
    }

    // MARK: - Hit testing

    /// The topmost clickable item at a content point.
    pub fn hit(&self, x: i32, y: i32) -> Option<usize> {
        (0..self.items.len()).rev().find(|&i| {
            let it = &self.items[i];
            if it.action == 0 || self.sticky_hidden(i, y) || self.pin_covered(i, y) || self.region_hidden(i, x, y) {
                return false;
            }
            // Linked text is clickable on its links alone; the rest of it selects.
            in_view(&it.rc, x, y) && (it.action != ACTION_OPEN_LINK || self.link_at(i, x, y).is_some())
        })
    }
    /// The URL under a content point inside a rich item.
    pub fn link_at(&self, index: usize, x: i32, y: i32) -> Option<String> {
        let it = self.items.get(index)?;
        if !matches!(it.paint, Paint::Runs) {
            return None;
        }
        let r = it.sel.as_ref()?;
        r.runs.iter().find_map(|run| {
            let url = run.url.as_ref()?;
            let rx = it.rc.left + run.x;
            let ry = it.rc.top + run.y;
            (x >= rx && x < rx + run.w && y >= ry && y < ry + run.h + px(3)).then(|| url.clone())
        })
    }
    /// Plain text of an item, for copying; `None` when it has none.
    pub fn item_plain_text(&self, index: usize) -> Option<String> {
        let it = self.items.get(index)?;
        if let Some(r) = &it.sel {
            return Some(String::from_utf16_lossy(&r.plain));
        }
        let text = it.text.as_deref()?;
        Some(if matches!(it.paint, Paint::Runs) { md_plain(text) } else { text.to_string() })
    }

    // MARK: - Find

    fn search_rebuild(&mut self) {
        let old = self.matches.get(self.match_current).copied();
        self.matches.clear();
        self.match_current = 0;
        let query: Vec<u16> = self.query.iter().map(|&u| fold_unit(u)).collect();
        let qn = query.len();
        let mut restored = false;
        for i in 0..self.items.len() {
            let first = self.matches.len();
            let mut count = 0;
            if let Some(r) = self.items[i].sel.as_ref().filter(|r| qn > 0 && qn <= r.plain.len()) {
                let folded: Vec<u16> = r.plain.iter().map(|&u| fold_unit(u)).collect();
                let mut k = 0;
                while k + qn <= folded.len() {
                    if folded[k..k + qn] != query[..] {
                        k += 1;
                        continue;
                    }
                    let pos = DocPos { item: i, offset: k };
                    if !restored && old.is_none_or(|old| pos >= old) {
                        self.match_current = self.matches.len();
                        restored = true;
                    }
                    self.matches.push(pos);
                    count += 1;
                    k += qn;
                }
            }
            let it = &mut self.items[i];
            it.match_first = first;
            it.match_count = count;
        }
    }
    /// Case-insensitive find in the rendered text (including Markdown and code); `None` or empty clears it. Matches and
    /// the current position survive layouts, independently of the mouse selection.
    pub fn search(&mut self, query: Option<&str>) {
        self.query = wide(query.unwrap_or(""));
        self.matches.clear();
        self.search_rebuild();
    }
    /// Moves to the next match, or the previous one, wrapping around.
    pub fn search_step(&mut self, backward: bool) {
        let n = self.matches.len();
        if n == 0 {
            return;
        }
        self.match_current = (self.match_current + if backward { n - 1 } else { 1 }) % n;
    }
    /// The first line of the current match, in content coordinates.
    pub fn search_rect(&self) -> Option<RECT> {
        let pos = *self.matches.get(self.match_current)?;
        let it = self.items.get(pos.item)?;
        let r = it.sel.as_ref()?;
        let run = r.runs.iter().find(|run| pos.offset >= run.start && pos.offset < run.start + run.len)?;
        let mut rc = it.rc;
        rc.left += run.x + run.pad + textw_extent(run.font, &run.text[..pos.offset - run.start]);
        rc.right = rc.left + px(24);
        rc.top += r.line_y[run.line];
        rc.bottom = rc.top + r.line_h[run.line];
        Some(rc)
    }

    // MARK: - Selection
    //
    // Text items are selected with the mouse across items, as in a browser. The selection survives a layout at the
    // same items; the pane clears it when a screen changes.

    fn clamp_pos(&self, p: &mut DocPos) {
        p.offset = match &self.items[p.item].sel {
            None => 0,
            Some(r) => p.offset.min(r.plain.len()),
        };
    }
    /// The selection in document order, clamped to the items laid out; `None` when it is empty.
    fn selection_range(&self) -> Option<(DocPos, DocPos)> {
        let (mut s, mut e) = (self.sel_anchor?, self.sel_focus?);
        if s.item >= self.items.len() || e.item >= self.items.len() {
            return None;
        }
        if e < s {
            std::mem::swap(&mut s, &mut e);
        }
        self.clamp_pos(&mut s);
        self.clamp_pos(&mut e);
        (s < e).then_some((s, e))
    }
    /// The part of item `i`'s plain text that is selected.
    fn item_selection(&self, i: usize) -> Option<(usize, usize)> {
        let r = self.items.get(i)?.sel.as_ref()?;
        let (a, b) = self.selection_range()?;
        if i < a.item || i > b.item {
            return None;
        }
        let from = if i == a.item { a.offset } else { 0 };
        let to = if i == b.item { b.offset } else { r.plain.len() };
        (from < to).then_some((from, to))
    }

    /// The text position nearest a content point; `None` when the document has no text.
    pub fn position_at(&self, x: i32, y: i32) -> Option<DocPos> {
        // The item spanning y and nearest x; failing that, the nearest item above (its end) or below (its start).
        let mut best: Option<(usize, i32)> = None;
        for (i, it) in self.items.iter().enumerate() {
            if it.sel.is_none() || self.pin_covered(i, y) || self.region_hidden(i, x, y) || y < it.rc.top || y >= it.rc.bottom {
                continue;
            }
            let d = if x < it.rc.left {
                it.rc.left - x
            } else if x >= it.rc.right {
                x - it.rc.right + 1
            } else {
                0
            };
            if best.is_none_or(|(_, bd)| d < bd) {
                best = Some((i, d));
            }
        }
        if let Some((i, _)) = best {
            let it = &self.items[i];
            let r = it.sel.as_ref()?;
            return Some(DocPos { item: i, offset: rich_hit(r, x - it.rc.left, y - it.rc.top) });
        }
        for (i, it) in self.items.iter().enumerate() {
            if it.sel.is_none() {
                continue;
            }
            let d = if y < it.rc.top { it.rc.top - y } else { y - it.rc.bottom + 1 };
            if best.is_none_or(|(_, bd)| d < bd) {
                best = Some((i, d));
            }
        }
        let (i, _) = best?;
        let it = &self.items[i];
        let len = it.sel.as_ref().map_or(0, |r| r.plain.len());
        Some(DocPos { item: i, offset: if y < it.rc.top { 0 } else { len } })
    }
    /// The selectable text item under a content point.
    pub fn text_item_at(&self, x: i32, y: i32) -> Option<usize> {
        (0..self.items.len()).rev().find(|&i| {
            let it = &self.items[i];
            it.sel.is_some() && !self.pin_covered(i, y) && !self.region_hidden(i, x, y) && in_view(&it.rc, x, y)
        })
    }
    /// True when some text is selected.
    pub fn has_selection(&self) -> bool {
        self.selection_range().is_some()
    }
    /// Drops the selection.
    pub fn clear_selection(&mut self) {
        self.sel_anchor = None;
        self.sel_focus = None;
        self.selecting = false;
    }
    /// Selects every selectable item's text.
    pub fn select_all(&mut self) {
        let mut texts = self.items.iter().enumerate().filter_map(|(i, it)| it.sel.as_ref().map(|r| (i, r.plain.len())));
        let Some((first, first_len)) = texts.next() else { return };
        let (last, last_len) = texts.next_back().unwrap_or((first, first_len));
        self.sel_anchor = Some(DocPos { item: first, offset: 0 });
        self.sel_focus = Some(DocPos { item: last, offset: last_len });
    }
    /// Selects the word around a position.
    pub fn select_word(&mut self, pos: DocPos) {
        let Some(r) = self.items.get(pos.item).and_then(|it| it.sel.as_ref()) else { return };
        let p = &r.plain;
        let n = p.len();
        if n == 0 {
            return;
        }
        let o = pos.offset.min(n - 1);
        let space = is_wspace(p[o]);
        let newline = u16::from(b'\n');
        let (mut s, mut e) = (o, o + 1);
        while s > 0 && is_wspace(p[s - 1]) == space && p[s - 1] != newline {
            s -= 1;
        }
        while e < n && is_wspace(p[e]) == space && p[e] != newline {
            e += 1;
        }
        self.sel_anchor = Some(DocPos { item: pos.item, offset: s });
        self.sel_focus = Some(DocPos { item: pos.item, offset: e });
    }
    /// The selected text, items on separate lines: items side by side (a bullet and its text) join with a space,
    /// table cells with a tab. `None` when nothing is selected.
    pub fn selection_text(&self) -> Option<String> {
        let (a, b) = self.selection_range()?;
        let mut out: Vec<u16> = Vec::new();
        let mut prev_bottom = 0;
        let mut any = false;
        for (i, it) in self.items.iter().enumerate().take(b.item + 1).skip(a.item) {
            let Some(r) = &it.sel else { continue };
            let from = if i == a.item { a.offset } else { 0 };
            let to = if i == b.item { b.offset } else { r.plain.len() };
            // An empty table cell still takes its place, so the cells after it stay in their columns.
            if from >= to && !(it.cell && r.plain.is_empty()) {
                continue;
            }
            if any {
                let sep = if it.rc.top < prev_bottom - px(2) {
                    if it.cell { '\t' } else { ' ' }
                } else {
                    '\n'
                };
                out.push(sep as u16);
            }
            if from < to {
                out.extend_from_slice(&r.plain[from..to]);
            }
            prev_bottom = it.rc.bottom;
            any = true;
        }
        any.then(|| String::from_utf16_lossy(&out))
    }
}
