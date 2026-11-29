//! Port of app/screen_pulls_pull_badges.c: the boxes, columns, pills, stack overview and wrapped text runs the pull
//! request and issue screens share. TODO(pulls): port. The signatures below are the family's contract; the bodies are
//! stand-ins.

#[allow(unused_imports)]
use super::internal::*;
use crate::doc::{Doc, ItemPaint};
use crate::theme::{Color, FontId, px};
use briareus_core::json::Json;

/// The check counts ✓ n ● n ✕ n, painted into a custom item (C `screen_pulls_paint_counts`).
pub(crate) fn paint_counts(_d: CountsData) -> ItemPaint {
    Box::new(|_, _, _, _| {})
}

/// A section's box across `w` (C `screen_pulls_section_box`); close it with `doc.box_end`.
pub(crate) fn section_box(doc: &mut Doc, w: i32) -> usize {
    doc.box_begin(0, w, px(12), 0, 0, px(8))
}

/// C `screen_pulls_col_make`.
pub(crate) fn col_make(x: i32, w: i32) -> Col {
    Col { x, w, ix: x + px(12), iw: w - px(24) }
}

/// A box across the column (C `screen_pulls_col_box`).
pub(crate) fn col_box(doc: &mut Doc, c: Col) -> usize {
    doc.box_begin(c.x, c.w, px(12), 0, 0, px(8))
}

/// `.prv-state`: a filled pill at (`x`, `y`); its width (C `screen_pulls_doc_pill`).
pub(crate) fn doc_pill(_doc: &mut Doc, _x: i32, _y: i32, _text: &str, _color: Color) -> i32 {
    0
}

/// GitHub's stack button beside the state; its width (C `screen_pulls_doc_stack_pill`).
pub(crate) fn doc_stack_pill(_doc: &mut Doc, _x: i32, _y: i32, _text: &str, _open: bool) -> i32 {
    0
}

/// GitHub's stack popover under the title (C `screen_pulls_layout_stack_overview`).
pub(crate) fn layout_stack_overview(_s: &PullScreen, _doc: &mut Doc, _c: Col) {}

/// C `screen_pulls_flow_new`.
pub(crate) fn flow_new(line_h: i32) -> FlowData {
    FlowData { runs: Vec::new(), line_h }
}

/// Plain text goes in word by word, each word keeping its trailing space; a chip goes in whole (C `screen_pulls_flow_add`).
pub(crate) fn flow_add(_d: &mut FlowData, _text: &str, _font: FontId, _color: Color, _chip: bool) {}

/// Lays the runs out in `w`, the first line starting `indent` in, as one item; its index (C `screen_pulls_doc_flow`).
pub(crate) fn doc_flow(_doc: &mut Doc, _x: i32, _w: i32, _indent: i32, _d: FlowData) -> usize {
    0
}

/// A timeline event's round badge, painted into a custom item (C `screen_pulls_paint_event_badge`).
pub(crate) fn paint_event_badge(_b: EventBadge) -> ItemPaint {
    Box::new(|_, _, _, _| {})
}

/// C `screen_pulls_flow_strong`: `text` and a space, semibold; nothing for `None`.
pub(crate) fn flow_strong(_f: &mut FlowData, _text: Option<&str>) {}

/// C `screen_pulls_flow_muted`.
pub(crate) fn flow_muted(_f: &mut FlowData, _text: &str) {}

/// An issue or pull request an event points to: `#12 Its title`, or `owner/name#12` from another repository
/// (C `screen_pulls_flow_ref`).
pub(crate) fn flow_ref(_f: &mut FlowData, _r: &Json, _repo: &str) {}
