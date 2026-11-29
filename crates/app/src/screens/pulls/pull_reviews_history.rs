//! Port of app/screen_pulls_pull_reviews_history.c: the Code reviews tab's table of reviews, with their usage and cost
//! and the totals under them.

use super::internal::*;
use super::pull_review_usage::review_amount;
use super::pull_reviews_table::{paint_review_row, review_date};
use crate::canvas::measure_text;
use crate::doc::{Doc, Paint};
use crate::theme::{DT_WORDBREAK, FontId, blend, px, theme};
use briareus_core::code_reviews::{
    CodeReviewAmount, code_review_can_edit_findings, code_review_counts_compact, code_review_handling, code_review_head,
    code_review_id, code_review_totals, code_review_usage, code_reviews_counts, code_reviews_totals,
};
use briareus_core::json::Json;
use windows::Win32::Foundation::RECT;

/// The columns' shares of the table, in percent; the last takes what is left before the chevron.
const WIDTHS: [i32; 8] = [12, 8, 15, 15, 17, 10, 10, 13];

fn field<'a>(r: &'a Json, key: &str, fallback: &'a str) -> &'a str {
    r.get(key).str().filter(|v| !v.is_empty()).unwrap_or(fallback)
}

/// One row: the header, a review (`id`, opening its findings) or the totals.
fn history_row(doc: &mut Doc, c: Col, cells: &[String; 8], header: bool, selected: bool, id: i64, r: Option<&Json>) {
    let t = theme();
    let (top, pad, trail) = (doc.y, px(10), px(32));
    let mut h = px(44);
    let font = if header { FontId::CaptionSemibold } else { FontId::Footnote };
    let mut cols = [0; 8];
    let mut used = 0;
    for i in 0..8 {
        cols[i] = if i == 7 { c.iw - trail - used } else { c.iw * WIDTHS[i] / 100 };
        used += cols[i];
        let want = measure_text(&cells[i], cols[i] - 2 * pad, font, DT_WORDBREAK) + 2 * pad;
        h = h.max(want);
    }
    let fill = if selected {
        blend(t.accent, t.canvas, 0.10)
    } else if header {
        t.raise
    } else {
        t.canvas
    };
    let bx = doc.box_begin(c.ix, c.iw, 0, fill, if selected { t.accent } else { t.line }, 0);
    if id != 0 {
        doc.box_action(bx, ACT_REVIEW_ROW, id as isize);
        if let Some(it) = doc.item_mut(bx) {
            it.paint = Paint::Custom(Box::new(paint_review_row));
        }
    }
    let mut x = c.ix;
    for (i, w) in cols.into_iter().enumerate() {
        let rc = RECT { left: x + pad, top: top + pad, right: x + w - pad, bottom: top + h - pad };
        let item = doc.text_at(&rc, &cells[i], font, if header { t.secondary } else { t.ink }, DT_WORDBREAK);
        let tip = match r {
            Some(r) if i == 0 => r.get("createdAt").str().map(str::to_string),
            Some(r) if i == 7 => Some(code_review_usage(r)),
            _ => Some(cells[i].clone()),
        };
        if let Some(it) = doc.item_mut(item) {
            it.cell = true;
            it.tip = tip;
        }
        x += w;
    }
    // A row opens its review's findings; the chevron at its end says so.
    if id != 0 {
        let chevron = RECT { left: c.ix + c.iw - trail, top, right: c.ix + c.iw - px(10), bottom: top + h };
        let muted = t.muted;
        doc.add(&chevron, Paint::Custom(Box::new(move |_, _, cv, rc| cv.draw_glyph('\u{E76C}', rc, FontId::IconSmall, muted))));
    }
    doc.y = top + h;
    doc.box_end(bx, 0);
}

/// The table of reviews, a row each, then their totals; a narrow pane scrolls it sideways
/// (C `screen_pulls_review_history`).
pub(crate) fn review_history(s: &PullScreen, doc: &mut Doc, c: Col) {
    let t = theme();
    let mut table = c;
    if table.iw < px(1200) {
        doc.text(
            c.ix,
            c.iw,
            "Open a review to read its findings. Scroll horizontally for usage and cost.",
            FontId::Caption,
            t.secondary,
            DT_WORDBREAK,
        );
        doc.space(px(6));
        table.iw = px(1200);
    }
    let headers =
        ["Date", "Status", "Review / commit", "Provider / model", "Findings", "Input tokens", "Output tokens", "Cost"]
            .map(str::to_string);
    history_row(doc, table, &headers, true, false, 0, None);
    let Some(items) = s.reviews.items.as_ref() else { return };
    let current = s.pr.get("headSha").str();
    for r in items.items() {
        let totals = code_review_totals(r);
        let sha: String = field(r, "headSha", "unknown").chars().take(10).collect();
        let context = format!("#{} \u{b7} {sha}\n{}", code_review_id(r), code_review_head(r, current));
        let provider = format!("{}\n{}", field(r, "provider", "Unknown provider"), field(r, "model", "Default model"));
        // A stopped review's status says whether its findings were handled.
        let handling = if code_review_can_edit_findings(Some(r)) { code_review_handling(r) } else { None };
        let status = match handling {
            Some(h) => format!("{}\n{}", field(r, "status", "unknown"), if h == "handled" { "Handled" } else { "Pending" }),
            None => field(r, "status", "unknown").to_string(),
        };
        let cells = [
            review_date(r, "createdAt"),
            status,
            context,
            provider,
            code_review_counts_compact(r),
            review_amount(&totals.input, false, false, 0),
            review_amount(&totals.output, false, false, 0),
            review_amount(&totals.cost, true, totals.estimated, totals.unpriced_turns),
        ];
        let id = code_review_id(r);
        history_row(doc, table, &cells, false, id == s.reviews.review_id, id, Some(r));
    }
    let totals = code_reviews_totals(items);
    let cells = [
        format!("Total\n{} displayed reviews", totals.reviews),
        String::new(),
        "Latest 20 stored reviews".to_string(),
        "Includes historical / dismissed".to_string(),
        format!("{} findings", totals.findings),
        review_amount(&totals.input, false, false, 0),
        review_amount(&totals.output, false, false, 0),
        review_amount(&totals.cost, true, totals.estimated, totals.unpriced_turns),
    ];
    history_row(doc, table, &cells, true, false, 0, None);
    let n = doc.count();
    // The findings total carries its severity and verdict breakdown.
    if let Some(found) = doc.item_mut(n - 4) {
        found.tip = Some(code_reviews_counts(items));
    }
    // Exact aggregate values stay available alongside abbreviated table cells.
    let amounts: [CodeReviewAmount; 3] = [totals.input, totals.output, totals.cost];
    for (i, a) in amounts.iter().enumerate() {
        if let Some(item) = doc.item_mut(n - 3 + i) {
            item.tip = Some(if a.known > 0 {
                format!("Known sum: {:.6} \u{b7} {} unknown reviews", a.value, a.unknown)
            } else {
                "Unknown".to_string()
            });
        }
    }
}
