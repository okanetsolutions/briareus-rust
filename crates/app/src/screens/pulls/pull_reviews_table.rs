//! Port of app/screen_pulls_pull_reviews_table.c: an opened review's findings table, and the badges, colours, dates
//! and row painting the Code reviews tab's tables share.

use super::internal::*;
use crate::canvas::{Canvas, font_height, measure_text};
use crate::doc::{BadgeSpec, Doc, Item, Paint};
use crate::theme::{
    Color, DT_END_ELLIPSIS, DT_PATH_ELLIPSIS, DT_SINGLELINE, DT_WORDBREAK, FontId, TextFlags, blend, format_event_time, px,
    theme,
};
use briareus_core::code_reviews::{
    code_review_finding_is_security, code_review_id, code_review_location, code_review_verdict, code_review_verification,
};
use briareus_core::json::Json;
use briareus_core::models::board_date_parse;
use windows::Win32::Foundation::RECT;

/// A record's text field, or "unknown" when it is missing or empty.
fn field<'a>(r: &'a Json, name: &str) -> &'a str {
    r.get(name).str().filter(|v| !v.is_empty()).unwrap_or("unknown")
}

/// A table cell at an explicit rectangle, its text in the tooltip.
#[allow(clippy::too_many_arguments)]
fn cell(doc: &mut Doc, x: i32, y: i32, w: i32, h: i32, text: &str, font: FontId, color: Color, flags: TextFlags) -> usize {
    let rc = RECT { left: x, top: y, right: x + w, bottom: y + h };
    let i = doc.text_at(&rc, text, font, color, flags);
    if let Some(it) = doc.item_mut(i) {
        it.cell = true;
        it.tip = Some(text.to_string());
    }
    i
}

/// The colour a severity, verdict, verification or status reads in (C `screen_pulls_review_color`).
pub(crate) fn review_color(text: Option<&str>, severity: bool) -> Color {
    let t = theme();
    match text.unwrap_or("") {
        "critical" | "high" => t.danger,
        "medium" | "pending" | "running" => t.warn,
        "fix" | "failed" => t.danger,
        "confirmed" | "completed" => t.ok,
        "optional" => t.accent,
        _ if severity => t.accent,
        _ => t.secondary,
    }
}

/// A severity or verdict badge across `w` at the cursor; its item says what it is, "Severity: high" (C
/// `screen_pulls_review_badge`). Returns the item.
pub(crate) fn review_badge(doc: &mut Doc, x: i32, w: i32, text: &str, severity: bool, background: Color) -> usize {
    let badge = BadgeSpec { glyph: '\0', text: text.to_string(), color: review_color(Some(text), severity), chip: false };
    let i = doc.badges(x, w, &[badge], background);
    // Keep descriptive names alongside the painted badge.
    let label = match text {
        "running" | "completed" | "failed" => "Status",
        _ if severity => "Severity",
        _ => "Verdict",
    };
    if let Some(it) = doc.item_mut(i) {
        let text = format!("{label}: {text}");
        it.tip = Some(text.clone());
        it.text = Some(text);
        it.cell = true;
    }
    i
}

/// A record's date field as the event times read, or "Unknown date" (C `screen_pulls_review_date`).
pub(crate) fn review_date(r: &Json, name: &str) -> String {
    match r.get(name).str().and_then(board_date_parse) {
        Some(when) => format_event_time(when),
        None => "Unknown date".to_string(),
    }
}

fn heading(doc: &mut Doc, c: Col) {
    let t = theme();
    let (top, pad, status, last) = (doc.y, px(10), px(78), px(112));
    let first = c.iw - status - last;
    let bx = doc.box_begin(c.ix, c.iw, 0, t.raise, t.line, 0);
    let (f, color) = (FontId::CaptionSemibold, t.secondary);
    cell(doc, c.ix + pad, top + pad, first - pad, px(18), "Finding / source", f, color, DT_SINGLELINE);
    cell(doc, c.ix + first, top + pad, status, px(18), "Severity", f, color, DT_SINGLELINE);
    cell(doc, c.ix + first + status, top + pad, last - pad, px(18), "Verdict", f, color, DT_SINGLELINE);
    doc.y = top + px(38);
    doc.box_end(bx, 0);
}

/// A table row's box: hover changes its fill, never the selection outline (C `screen_pulls_paint_review_row`).
pub(crate) fn paint_review_row(doc: &Doc, it: &Item, cv: &mut Canvas, rc: &RECT) {
    let t = theme();
    let fill = if it.border != t.accent && doc.item_hovered(it) { t.raise } else { it.fill };
    cv.fill_round_rect(rc, 0, fill, it.border);
}

/// Opens a row's box at the cursor, clickable with `action` and `id`.
pub(crate) fn row_begin(doc: &mut Doc, c: Col, selected: bool, action: i32, id: i64) -> usize {
    let t = theme();
    let bg = if selected { blend(t.accent, t.canvas, 0.10) } else { t.canvas };
    let bx = doc.box_begin(c.ix, c.iw, 0, bg, if selected { t.accent } else { t.line }, 0);
    doc.box_action(bx, action, id as isize);
    if let Some(it) = doc.item_mut(bx) {
        it.paint = Paint::Custom(Box::new(paint_review_row));
    }
    bx
}

/// "12" or "12–18": a finding's line range, `prefix` naming it for the plural and the singular.
pub(crate) fn line_range(f: &Json, plural: &str, singular: &str) -> Option<String> {
    let start = f.get("startLine").num()?;
    Some(match f.get("endLine").num() {
        Some(end) if end != start => format!("{plural}{start:.0}\u{2013}{end:.0}"),
        _ => format!("{singular}{start:.0}"),
    })
}

fn finding_row(s: &PullScreen, doc: &mut Doc, c: Col, r: &Json, f: &Json) {
    let t = theme();
    let (top, pad, first) = (doc.y, px(10), c.iw - px(190));
    let title = field(f, "title");
    let max_title = 3 * font_height(FontId::FootnoteSemibold);
    let title_h = measure_text(title, first - 2 * pad, FontId::FootnoteSemibold, DT_WORDBREAK).min(max_title);
    let h = (title_h + px(52)).max(px(72));
    let selected = code_review_id(f) == s.reviews.finding_id;
    let bx = row_begin(doc, c, selected, ACT_REVIEW_FINDING, code_review_id(f));
    let flags = DT_WORDBREAK | DT_END_ELLIPSIS;
    cell(doc, c.ix + pad, top + pad, first - 2 * pad, title_h, title, FontId::FootnoteSemibold, t.ink, flags);
    let path = f.get("filePath").str();
    let base = match path {
        Some(p) => p.rsplit('/').next().unwrap_or(p),
        None => "No location",
    };
    let flags = DT_SINGLELINE | DT_PATH_ELLIPSIS;
    let i = cell(doc, c.ix + pad, top + h - px(40), first - 2 * pad, px(20), base, FontId::Caption, t.secondary, flags);
    if let Some(it) = doc.item_mut(i) {
        it.tip = Some(code_review_location(f));
    }
    if let Some(lines) = line_range(f, "", "") {
        cell(doc, c.ix + pad, top + h - px(22), first - 2 * pad, px(18), &lines, FontId::Caption, t.secondary, DT_SINGLELINE);
    }
    doc.y = top + pad;
    review_badge(doc, c.ix + first, px(72), field(f, "severity"), true, t.canvas);
    if code_review_finding_is_security(f) {
        cell(doc, c.ix + first, top + px(38), px(72), px(18), "Security", FontId::Caption, t.warn, DT_SINGLELINE);
    }
    doc.y = top + pad;
    let verdict = code_review_verdict(r, f);
    review_badge(doc, c.ix + first + px(78), px(102), verdict, false, t.canvas);
    let verification = code_review_verification(r, f);
    if verdict != verification {
        cell(doc, c.ix + first + px(78), top + px(38), px(102), px(30), verification, FontId::Caption, t.secondary, DT_WORDBREAK);
    }
    doc.y = top + h;
    doc.box_end(bx, 0);
}

/// The findings table's header row, or its rows (C `screen_pulls_reviews_table`).
pub(crate) fn reviews_table(s: &PullScreen, doc: &mut Doc, c: Col, review: &Json, header: bool) {
    if header {
        heading(doc, c);
        return;
    }
    for f in review.get("findings").items() {
        finding_row(s, doc, c, review, f);
    }
}
