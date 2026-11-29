//! Port of app/screen_pulls_pull_review_details.c: the inspector beside or below an opened review's findings table (the
//! selected finding in full), and the review's stored summary and record.

use super::internal::*;
use super::pull_review_writes::{review_can_edit, reviews_writing};
use super::pull_reviews_table::{line_range, review_color, review_date};
use crate::doc::{BadgeSpec, ButtonSpec, ButtonStyle, Doc};
use crate::theme::{DT_SINGLELINE, DT_WORDBREAK, FontId, px, theme};
use briareus_core::code_reviews::{
    code_review_finding, code_review_finding_is_security, code_review_id, code_review_location, code_review_usage,
    code_review_verdict, code_review_verification,
};
use briareus_core::json::Json;

fn nonempty<'a>(r: &'a Json, field: &str) -> Option<&'a str> {
    r.get(field).str().filter(|v| !v.is_empty())
}

fn metadata(doc: &mut Doc, c: Col, r: &Json, field: &str, label: &str) {
    let Some(v) = nonempty(r, field) else { return };
    doc.text(c.ix, c.iw, &format!("{label}: {v}"), FontId::Footnote, theme().secondary, DT_WORDBREAK);
}

fn date(doc: &mut Doc, c: Col, r: &Json, field: &str, label: &str) {
    let Some(raw) = nonempty(r, field) else { return };
    let text = format!("{label}: {}", review_date(r, field));
    let i = doc.text(c.ix, c.iw, &text, FontId::Caption, theme().secondary, DT_WORDBREAK);
    if let Some(it) = doc.item_mut(i) {
        it.tip = Some(raw.to_string());
    }
}

fn markdown(doc: &mut Doc, c: Col, r: &Json, field: &str, label: &str) {
    let Some(v) = nonempty(r, field) else { return };
    doc.section(c.ix, c.iw, label);
    doc.markdown(c.ix, c.iw, v, FontId::Footnote);
}

/// Change verdict, on a finding of a review that stopped running; held while a save is under way or its editor is open.
fn change_verdict(s: &PullScreen, doc: &mut Doc, c: Col, r: &Json, f: &Json) {
    if !review_can_edit(r) {
        return;
    }
    let open = s.reviews.editing.as_ref().is_some_and(|e| e.review_id == code_review_id(r) && e.finding_id == code_review_id(f));
    let button = ButtonSpec {
        glyph: '\u{E70F}',
        text: "Change verdict".to_string(),
        style: ButtonStyle::Bordered,
        action: ACT_REVIEW_EDIT,
        arg: code_review_id(f) as isize,
        enabled: !open && !reviews_writing(&s.reviews),
    };
    doc.button_row(c.ix, c.iw, &[button]);
    doc.space(px(10));
}

fn badge(text: &str, severity: bool) -> BadgeSpec {
    BadgeSpec { glyph: '\0', text: text.to_string(), color: review_color(Some(text), severity), chip: false }
}

fn finding_details(s: &PullScreen, doc: &mut Doc, c: Col, r: &Json, f: &Json) {
    let t = theme();
    let id = code_review_id(f);
    let label = match nonempty(f, "type") {
        Some(kind) => format!("Finding #{id} \u{b7} {kind}"),
        None => format!("Finding #{id}"),
    };
    doc.text(c.ix, c.iw, &label, FontId::CaptionSemibold, t.accent, DT_WORDBREAK);
    doc.space(px(6));
    doc.text(c.ix, c.iw, f.get("title").str_or(""), FontId::Title3, t.ink, DT_WORDBREAK);
    doc.space(px(10));
    let severity = f.get("severity").str_or("");
    let (verdict, verification) = (code_review_verdict(r, f), code_review_verification(r, f));
    let badges = [badge(severity, true), badge(verdict, false), badge(verification, false)];
    let shown = if verdict == verification { 2 } else { 3 };
    let i = doc.badges(c.ix, c.iw, &badges[..shown], t.canvas);
    if let Some(it) = doc.item_mut(i) {
        it.text = Some(format!("Severity: {severity} \u{b7} Verdict: {verdict} \u{b7} Verification: {verification}"));
    }
    // A finding that counts towards the review's security result says so.
    if code_review_finding_is_security(f) {
        doc.space(px(6));
        let security = BadgeSpec { glyph: '\u{E72E}', text: "Security".to_string(), color: t.warn, chip: false };
        let i = doc.badges(c.ix, c.iw, &[security], t.canvas);
        if let Some(it) = doc.item_mut(i) {
            it.text = Some("Security finding".to_string());
        }
    }
    doc.space(px(10));
    change_verdict(s, doc, c, r, f);
    if let Some(path) = nonempty(f, "filePath") {
        // The full source can be copied or inspected in the tooltip; line ranges never wrap mid-number.
        let i = doc.text(c.ix, c.iw, path, FontId::MonoSmall, t.secondary, DT_WORDBREAK);
        if let Some(it) = doc.item_mut(i) {
            it.tip = Some(code_review_location(f));
        }
        if let Some(lines) = line_range(f, "Lines ", "Line ") {
            doc.text(c.ix, c.iw, &lines, FontId::Caption, t.secondary, DT_SINGLELINE);
        }
    }
    markdown(doc, c, f, "body", "Finding");
    markdown(doc, c, f, "comments", "Verification rationale");
    doc.space(px(12));
    date(doc, c, f, "createdAt", "Registered");
    date(doc, c, f, "updatedAt", "Updated");
}

/// The selected finding of an open review, as the inspector beside or below its table shows it
/// (C `screen_pulls_reviews_details`).
pub(crate) fn reviews_details(s: &PullScreen, doc: &mut Doc, c: Col, review: &Json) {
    let Some(f) = code_review_finding(review, s.reviews.finding_id) else {
        doc.text(c.ix, c.iw, "Select a finding to read its details.", FontId::Body, theme().secondary, DT_WORDBREAK);
        return;
    };
    finding_details(s, doc, c, review, f);
}

/// The review's stored summary and the parts of its record the page does not otherwise show; exact usage stays
/// unrounded (C `screen_pulls_review_about`).
pub(crate) fn review_about(doc: &mut Doc, c: Col, review: &Json) {
    if let Some(summary) = nonempty(review, "summary") {
        doc.markdown(c.ix, c.iw, summary, FontId::Footnote);
        doc.space(px(10));
    }
    metadata(doc, c, review, "headSha", "Reviewed commit");
    metadata(doc, c, review, "effort", "Effort");
    let text = format!("Usage: {}", code_review_usage(review));
    doc.text(c.ix, c.iw, &text, FontId::Footnote, theme().secondary, DT_WORDBREAK);
    date(doc, c, review, "createdAt", "Started");
    date(doc, c, review, "completedAt", "Completed");
}
