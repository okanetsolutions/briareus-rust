//! Port of app/screen_pulls_pull_review_page.c: a review opened from the Code reviews table: what identifies it, its
//! figures and summary, its own security pass, then its findings as a table of their own.

use super::internal::*;
use super::pull_review_details::review_about;
use super::pull_review_editor::{review_editor, review_handling};
use super::pull_review_security::review_security_of;
use super::pull_review_usage::review_amount;
use super::pull_reviews_layout::review_findings;
use super::pull_reviews_table::{review_badge, review_color, review_date};
use crate::canvas::{font_height, text_width};
use crate::doc::{BadgeSpec, ButtonSpec, ButtonStyle, Doc};
use crate::screens::Cx;
use crate::theme::{DT_SINGLELINE, DT_WORDBREAK, FontId, px, theme};
use briareus_core::code_reviews::{
    CodeReviewTotals, code_review_can_edit_findings, code_review_counts_compact, code_review_handling, code_review_head,
    code_review_id, code_review_totals,
};
use briareus_core::json::Json;
use briareus_core::stats::{StatNumber, StatTile};
use windows::Win32::Foundation::RECT;

fn offset_y(doc: &mut Doc, i: usize, h: i32) {
    if let Some(it) = doc.item_mut(i) {
        let dy = (h - (it.rc.bottom - it.rc.top)) / 2;
        it.rc.top += dy;
        it.rc.bottom += dy;
    }
}

/// The way back to the table, then the review's number and status; a narrow pane puts the title under the button.
fn heading(doc: &mut Doc, c: Col, r: &Json) {
    let t = theme();
    let mut top = doc.y;
    let back = ButtonSpec {
        glyph: '\0',
        text: "\u{2039} All reviews".to_string(),
        style: ButtonStyle::Bordered,
        action: ACT_REVIEW_BACK,
        arg: 0,
        enabled: true,
    };
    let button = doc.button_row(c.ix, c.iw, &[back]).unwrap_or(0);
    let mut brc = RECT::default();
    if let Some(it) = doc.item_mut(button) {
        it.tip = Some("Back to the table of code reviews (Backspace)".to_string());
        brc = it.rc;
    }
    let mut h = brc.bottom - top;
    let mut x = brc.right + px(14);
    let status = r.get("status").str().unwrap_or("");
    // A stopped review says whether its findings were handled; a running one is still writing them.
    let handling = if code_review_can_edit_findings(Some(r)) { code_review_handling(r) } else { None };
    let handled = handling == Some("handled");
    let badges = [
        BadgeSpec { glyph: '\0', text: status.to_string(), color: review_color(Some(status), false), chip: false },
        BadgeSpec {
            glyph: '\0',
            text: if handled { "Handled" } else { "Pending" }.to_string(),
            color: if handled { t.ok } else { t.secondary },
            chip: false,
        },
    ];
    let title = format!("Review #{}", code_review_id(r));
    let tw = text_width(&title, FontId::Title3) + px(2);
    let th = font_height(FontId::Title3);
    let bw = doc.badges_width(&badges[..1]);
    let hw = if handling.is_some() { doc.badges_width(&badges[1..]) + px(6) } else { 0 };
    if x + tw + px(10) + bw + hw > c.ix + c.iw {
        x = c.ix;
        top = doc.y + px(10);
        h = th;
    }
    let rc = RECT { left: x, top: top + (h - th) / 2, right: x + tw, bottom: top + (h - th) / 2 + th };
    doc.text_at(&rc, &title, FontId::Title3, t.ink, DT_SINGLELINE);
    doc.y = top;
    let i = review_badge(doc, x + tw + px(10), bw, status, false, t.canvas);
    offset_y(doc, i, h);
    if handling.is_some() {
        doc.y = top;
        let i = doc.badges(x + tw + px(10) + bw + px(6), hw, &badges[1..], t.canvas);
        offset_y(doc, i, h);
        if let Some(it) = doc.item_mut(i) {
            let text = format!("Handling: {}", badges[1].text);
            it.tip = Some(text.clone());
            it.text = Some(text);
            it.cell = true;
        }
    }
    doc.y = top + h;
}

/// The reviewed commit, who reviewed it and when.
fn identity(s: &PullScreen, doc: &mut Doc, c: Col, r: &Json) {
    let sha = r.get("headSha").str().filter(|v| !v.is_empty());
    let provider = r.get("provider").str().filter(|v| !v.is_empty()).unwrap_or("Unknown provider");
    let model = r.get("model").str().filter(|v| !v.is_empty()).unwrap_or("Default model");
    let commit = sha.map_or_else(|| "Unknown commit".to_string(), |sha| sha.chars().take(10).collect());
    let head = code_review_head(r, s.pr.get("headSha").str());
    let line = format!("{commit} \u{b7} {head} \u{b7} {provider} \u{b7} {model} \u{b7} {}", review_date(r, "createdAt"));
    let i = doc.text(c.ix, c.iw, &line, FontId::Footnote, theme().secondary, DT_WORDBREAK);
    if let Some(it) = doc.item_mut(i) {
        it.tip = Some(sha.unwrap_or("The reviewed commit is unknown").to_string());
    }
}

/// As the table's cost cell words it: a known cost with unpriced turns is partial.
fn cost_detail(t: &CodeReviewTotals) -> String {
    let known = t.cost.known > 0;
    let mut parts: Vec<String> = Vec::new();
    if known && t.estimated {
        parts.push("estimated".to_string());
    }
    if known && t.unpriced_turns > 0 {
        parts.push("partial".to_string());
    }
    if t.unpriced_turns > 0 {
        parts.push(format!("{} unpriced turn{}", t.unpriced_turns, if t.unpriced_turns == 1 { "" } else { "s" }));
    }
    parts.join(" \u{b7} ")
}

/// What it found and what it cost, as the Resources tiles show figures; unknown usage stays Unknown.
fn figures(doc: &mut Doc, c: Col, r: &Json) {
    let t = code_review_totals(r);
    let counts = code_review_counts_compact(r);
    let none = if r.get("status").str() == Some("running") { "None registered yet" } else { "None registered" };
    let breakdown = counts.split_once('\n').map_or(none, |(_, rest)| rest);
    let tile = |label: &str, value: String, detail: String| StatTile {
        label: label.to_string(),
        value,
        detail,
        fraction: StatNumber::default(),
    };
    let tiles = [
        tile("Findings", t.findings.to_string(), breakdown.to_string()),
        tile("Input tokens", review_amount(&t.input, false, false, 0), String::new()),
        tile("Output tokens", review_amount(&t.output, false, false, 0), String::new()),
        tile("Cost", review_amount(&t.cost, true, false, 0), cost_detail(&t)),
    ];
    doc.stat_tiles(c.ix, c.iw, &tiles);
}

/// The stored summary and the rest of the review's record: folded under its findings, open when it found none.
fn about(s: &PullScreen, doc: &mut Doc, c: Col, r: &Json) {
    let title = if r.get("summary").str().is_none_or(str::is_empty) { "Review details" } else { "Review summary" };
    if r.get("findings").count() == 0 {
        doc.section(c.ix, c.iw, title);
        review_about(doc, c, r);
        return;
    }
    let open = s.reviews.summary_id == code_review_id(r);
    let glyph = if open { '\u{E70D}' } else { '\u{E76C}' };
    let i = doc.label(c.ix, c.iw, glyph, title, FontId::SubheadlineSemibold, theme().ink);
    if let Some(toggle) = doc.item_mut(i) {
        toggle.action = ACT_REVIEW_SUMMARY;
        toggle.hand = true;
    }
    if !open {
        return;
    }
    doc.space(px(8));
    let inner = Col { x: c.x, w: c.w, ix: c.ix + px(22), iw: c.iw - px(22) };
    review_about(doc, inner, r);
}

/// A review opened from the Code reviews table: its findings as a table of their own, under what identifies the review
/// (C `screen_pulls_review_page`). `review` is a clone, not borrowed from `s`.
pub(crate) fn review_page(s: &mut PullScreen, cx: &Cx, doc: &mut Doc, c: Col, review: &Json) {
    heading(doc, c, review);
    doc.space(px(6));
    identity(s, doc, c, review);
    review_handling(s, cx, doc, c, review);
    doc.space(px(14));
    figures(doc, c, review);
    doc.space(px(6));
    about(s, doc, c, review);
    review_security_of(s, doc, c, review);
    if review.get("findings").count() == 0 {
        return;
    }
    review_editor(s, cx, doc, c, review);
    doc.space(px(16));
    review_findings(s, cx, doc, c, review);
}
