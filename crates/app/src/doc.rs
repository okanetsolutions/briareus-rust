//! Port of app/doc.c and app/doc.h: a screen's content as a list of laid-out items, measured once per width, painted
//! with a scroll offset, hit-tested for clicks, selectable and searchable as text.
//!
//! A screen's `layout` receives a `&mut Doc` already begun at the content width: it stacks items at the running cursor
//! `doc.y` (each `text`, `rich`, `button`, ... advances it) or places them at explicit rectangles (`add`, `text_at`).
//! Coordinates are content coordinates: x from the pane's margin, y from the top of the scrolled page. Item indices
//! (`usize`) are stable until the next layout. C's `-1` for "none" is `None`.
//
// CONTRACT (app-foundation skeleton): the public items below are fixed; private fields and helpers are the port's.

use crate::canvas::Canvas;
use crate::theme::{Color, FontId, TextFlags};
use crate::wire::markdown::MdImage;
use std::any::Any;
use windows::Win32::Foundation::RECT;

/// How an item is painted. `Custom` is a screen's own painter; the other variants are the doc's built-in kinds (the
/// port adds them; screens never construct them).
#[non_exhaustive]
#[derive(Default)]
pub enum Paint {
    /// Nothing is painted (a hit area, a tooltip target).
    #[default]
    None,
    /// `paint(doc, item, cv, rc)`, with `rc` the item's rectangle in canvas coordinates. Capture what it draws.
    Custom(ItemPaint),
}

/// A custom painter: the doc (for `item_hovered`, `pressed`), the item, the canvas, and the item's on-canvas rect.
pub type ItemPaint = Box<dyn Fn(&Doc, &Item, &mut Canvas, &RECT)>;

/// Text laid out in runs, for painting and selecting (C `Rich`). Private to the doc.
#[derive(Debug, Default)]
pub struct Rich {
    _private: (),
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
}

impl Doc {
    pub fn new() -> Doc {
        Doc::default()
    }
    /// Clears the items and starts a layout at the given width.
    pub fn begin(&mut self, width: i32) {
        let _ = width;
        todo!("Doc::begin")
    }
    pub fn end(&mut self) {
        todo!("Doc::end")
    }
    pub fn item(&self, index: usize) -> Option<&Item> {
        self.items.get(index)
    }
    pub fn item_mut(&mut self, index: usize) -> Option<&mut Item> {
        self.items.get_mut(index)
    }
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
    pub fn height(&self) -> i32 {
        self.y
    }

    /// Adds an item at an explicit rectangle without moving the cursor.
    pub fn add(&mut self, rc: &RECT, paint: Paint) -> usize {
        let _ = (rc, paint);
        todo!("Doc::add")
    }
    /// Wrapped text stacked at the cursor; returns the item and advances.
    pub fn text(&mut self, x: i32, w: i32, text: &str, f: FontId, color: Color, flags: TextFlags) -> usize {
        let _ = (x, w, text, f, color, flags);
        todo!("Doc::text")
    }
    /// Text at an explicit rectangle.
    pub fn text_at(&mut self, rc: &RECT, text: &str, f: FontId, color: Color, flags: TextFlags) -> usize {
        let _ = (rc, text, f, color, flags);
        todo!("Doc::text_at")
    }
    /// One line of source code at `rc`, coloured span by span (none paints it in the text colour), selectable;
    /// tabs stop every four columns on a monospaced grid `advance` hundredths of a pixel wide.
    pub fn code_line(&mut self, rc: &RECT, text: &str, spans: &[DocSpan], f: FontId, advance: i32) -> usize {
        let _ = (rc, text, spans, f, advance);
        todo!("Doc::code_line")
    }
    /// Inline Markdown (bold, code, links) wrapped in `w`; advances. Links open on click.
    pub fn rich(&mut self, x: i32, w: i32, inline_markdown: &str, base: FontId, color: Color) -> usize {
        let _ = (x, w, inline_markdown, base, color);
        todo!("Doc::rich")
    }
    /// Block Markdown: paragraphs, headings, bullets, quotes, code with a copy button, tables, rules; advances.
    pub fn markdown(&mut self, x: i32, w: i32, source: &str, base: FontId) {
        let _ = (x, w, source, base);
        todo!("Doc::markdown")
    }
    /// A rounded box opened at the cursor and closed once its content is laid out; `pad` is inside it.
    pub fn box_begin(&mut self, x: i32, w: i32, pad: i32, fill: Color, border: Color, radius: i32) -> usize {
        let _ = (x, w, pad, fill, border, radius);
        todo!("Doc::box_begin")
    }
    pub fn box_end(&mut self, box_index: usize, pad: i32) {
        let _ = (box_index, pad);
        todo!("Doc::box_end")
    }
    /// Makes a box clickable as a whole (a row).
    pub fn box_action(&mut self, box_index: usize, action: i32, arg: isize) {
        let _ = (box_index, action, arg);
        todo!("Doc::box_action")
    }
    pub fn space(&mut self, h: i32) {
        self.y += h;
    }
    pub fn rule(&mut self, x: i32, w: i32) -> usize {
        let _ = (x, w);
        todo!("Doc::rule")
    }
    /// A custom-painted item stacked at the cursor.
    pub fn custom(&mut self, x: i32, w: i32, h: i32, paint: ItemPaint, action: i32, arg: isize) -> usize {
        let _ = (x, w, h, paint, action, arg);
        todo!("Doc::custom")
    }
    /// A form field's label in `color`; with `help`, a help glyph after it that shows `help` in a tooltip. Advances.
    pub fn field_label(&mut self, x: i32, w: i32, label: &str, color: Color, help: Option<&str>) -> usize {
        let _ = (x, w, label, color, help);
        todo!("Doc::field_label")
    }
    /// A glyph followed by text, in one colour; advances.
    pub fn label(&mut self, x: i32, w: i32, glyph: char, text: &str, f: FontId, color: Color) -> usize {
        let _ = (x, w, glyph, text, f, color);
        todo!("Doc::label")
    }
    /// An error notice: danger colour, wrapped; advances.
    pub fn notice(&mut self, x: i32, w: i32, message: &str) -> usize {
        let _ = (x, w, message);
        todo!("Doc::notice")
    }
    /// A boxed error notice on a tinted background.
    pub fn notice_box(&mut self, x: i32, w: i32, message: &str) -> usize {
        let _ = (x, w, message);
        todo!("Doc::notice_box")
    }
    /// A button sized to its text at (x, cursor); `w` 0 fits the text, -1 stretches to the doc width from x. Advances.
    #[allow(clippy::too_many_arguments)]
    pub fn button(&mut self, x: i32, w: i32, text: &str, style: ButtonStyle, action: i32, arg: isize, enabled: bool) -> usize {
        let _ = (x, w, text, style, action, arg, enabled);
        todo!("Doc::button")
    }
    /// A line of small buttons laid out left to right, wrapping within `w`; advances. The first item, if any.
    pub fn button_row(&mut self, x: i32, w: i32, buttons: &[ButtonSpec]) -> Option<usize> {
        let _ = (x, w, buttons);
        todo!("Doc::button_row")
    }
    /// A row of small toggle buttons (a segmented picker); `selected` is the chosen index. Advances. A click carries
    /// `arg_base + index` of the segment under the mouse (the pane resolves it with [`Doc::segment_arg`]).
    #[allow(clippy::too_many_arguments)]
    pub fn segments(&mut self, x: i32, w: i32, titles: &[&str], selected: Option<usize>, action: i32, arg_base: isize, enabled: bool) -> usize {
        let _ = (x, w, titles, selected, action, arg_base, enabled);
        todo!("Doc::segments")
    }
    /// The arg a click at content x on item `index` carries: a segmented picker's segment, else the item's arg.
    pub fn segment_arg(&self, index: usize, x: i32) -> isize {
        let _ = (index, x);
        todo!("Doc::segment_arg")
    }
    /// A progress note ("Loading…" for `None`); advances.
    pub fn loading(&mut self, x: i32, w: i32, text: Option<&str>) -> usize {
        let _ = (x, w, text);
        todo!("Doc::loading")
    }
    /// An empty-state note; advances.
    pub fn empty_state(&mut self, x: i32, w: i32, glyph: char, title: &str, detail: Option<&str>) -> usize {
        let _ = (x, w, glyph, title, detail);
        todo!("Doc::empty_state")
    }
    /// A "Label: value" row with the value on the right; advances.
    pub fn labeled(&mut self, x: i32, w: i32, label: &str, value: &str, value_color: Color) -> usize {
        let _ = (x, w, label, value, value_color);
        todo!("Doc::labeled")
    }
    /// A line of wrapped badges and chips, laid out left to right; advances.
    pub fn badges(&mut self, x: i32, w: i32, badges: &[BadgeSpec], background: Color) -> usize {
        let _ = (x, w, badges, background);
        todo!("Doc::badges")
    }
    /// The width a line of badges takes, for text laid beside them.
    pub fn badges_width(&self, badges: &[BadgeSpec]) -> i32 {
        let _ = badges;
        todo!("Doc::badges_width")
    }
    /// A section header in small caps style, as an inset grouped list has; advances.
    pub fn section(&mut self, x: i32, w: i32, title: &str) -> usize {
        let _ = (x, w, title);
        todo!("Doc::section")
    }
    /// Drops the items from `count` on, as when a part of the page is laid out again.
    pub fn truncate(&mut self, count: usize) {
        self.items.truncate(count);
    }

    /// Items [first, last) follow the scroll down to `limit`, as a sidebar beside a long column (CSS sticky).
    pub fn sticky(&mut self, first: usize, last: usize, limit: i32) {
        let _ = (first, last, limit);
        todo!("Doc::sticky")
    }
    /// Items [0, last), laid out above `bottom`, stay at the top of the view as a fixed header.
    pub fn pin(&mut self, last: usize, bottom: i32) {
        let _ = (last, bottom);
        todo!("Doc::pin")
    }
    /// Items [first, last) scroll on their own inside `view` (content coordinates), as a board's column does.
    pub fn region(&mut self, first: usize, last: usize, view: &RECT, bottom: i32) {
        let _ = (first, last, view, bottom);
        todo!("Doc::region")
    }
    /// Scrolls the region under a content point by `dy`; false when there is none or it does not overflow.
    pub fn region_wheel(&mut self, x: i32, y: i32, dy: i32) -> bool {
        let _ = (x, y, dy);
        todo!("Doc::region_wheel")
    }
    /// The region whose bar is under a content point, with the bar's thumb top, for dragging it.
    pub fn region_thumb_at(&self, x: i32, y: i32) -> Option<(usize, i32)> {
        let _ = (x, y);
        todo!("Doc::region_thumb_at")
    }
    /// Scrolls region `r` so its thumb's top is at content y `thumb_top`.
    pub fn region_drag(&mut self, r: usize, thumb_top: i32) {
        let _ = (r, thumb_top);
        todo!("Doc::region_drag")
    }
    /// Moves the pinned and sticky items for the scroll offset and the visible height.
    pub fn set_view(&mut self, scroll_y: i32, view_height: i32) {
        let _ = (scroll_y, view_height);
        todo!("Doc::set_view")
    }
    /// Scrolls the sticky group by `dy` when the content point is over its window and it overflows.
    pub fn sticky_wheel(&mut self, x: i32, y: i32, dy: i32) -> bool {
        let _ = (x, y, dy);
        todo!("Doc::sticky_wheel")
    }

    /// Starts carrying `box_index` (a `box_begin` item) with the items inside it; `None` puts it back.
    pub fn drag(&mut self, box_index: Option<usize>) {
        let _ = box_index;
        todo!("Doc::drag")
    }
    /// Paints the carried box and what is inside it with its top left at (x, y), in the canvas's coordinates.
    pub fn paint_dragged(&self, cv: &mut Canvas, x: i32, y: i32) {
        let _ = (cv, x, y);
        todo!("Doc::paint_dragged")
    }
    pub fn paint(&self, cv: &mut Canvas, scroll_x: i32, scroll_y: i32, clip: &RECT) {
        let _ = (cv, scroll_x, scroll_y, clip);
        todo!("Doc::paint")
    }
    /// The topmost clickable item at a content point.
    pub fn hit(&self, x: i32, y: i32) -> Option<usize> {
        let _ = (x, y);
        todo!("Doc::hit")
    }
    /// The URL under a content point inside a rich item.
    pub fn link_at(&self, index: usize, x: i32, y: i32) -> Option<String> {
        let _ = (index, x, y);
        todo!("Doc::link_at")
    }
    /// Plain text of an item, for copying.
    pub fn item_plain_text(&self, index: usize) -> Option<String> {
        let _ = index;
        todo!("Doc::item_plain_text")
    }

    /// Case-insensitive find in the rendered text; `None` or empty clears it. Survives layouts.
    pub fn search(&mut self, query: Option<&str>) {
        let _ = query;
        todo!("Doc::search")
    }
    pub fn search_step(&mut self, backward: bool) {
        let _ = backward;
        todo!("Doc::search_step")
    }
    /// The first line of the current match, in content coordinates.
    pub fn search_rect(&self) -> Option<RECT> {
        todo!("Doc::search_rect")
    }

    /// The text position nearest a content point; `None` when the document has no text.
    pub fn position_at(&self, x: i32, y: i32) -> Option<DocPos> {
        let _ = (x, y);
        todo!("Doc::position_at")
    }
    /// The selectable text item under a content point.
    pub fn text_item_at(&self, x: i32, y: i32) -> Option<usize> {
        let _ = (x, y);
        todo!("Doc::text_item_at")
    }
    pub fn has_selection(&self) -> bool {
        todo!("Doc::has_selection")
    }
    pub fn clear_selection(&mut self) {
        todo!("Doc::clear_selection")
    }
    pub fn select_all(&mut self) {
        todo!("Doc::select_all")
    }
    /// Selects the word around a position.
    pub fn select_word(&mut self, pos: DocPos) {
        let _ = pos;
        todo!("Doc::select_word")
    }
    /// The selected text, items on separate lines.
    pub fn selection_text(&self) -> Option<String> {
        todo!("Doc::selection_text")
    }
}
