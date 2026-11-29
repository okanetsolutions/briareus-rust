//! Port of app/screen_pulls_pull_review_security.c: a security pass in full on the Code reviews tab: the pull request's
//! as its own block under the review outcome, and an opened review's own as a section folded under its result. Both
//! say the result under the policy, the risk tier that made the pass required, the stage and head it covered, how its
//! findings stand, why it is not clean and the findings it recorded, then what it examined per risk category and the
//! earlier claims it checked. The words and tones are briareus_core::review_security's.

use super::internal::*;
use super::pull_reviews_table::review_badge;
use crate::doc::Doc;
use crate::review_outcome_card::{review_fact_draw, review_line_draw, review_reasons_draw, review_tone_color};
use crate::theme::{Color, DT_SINGLELINE, DT_WORDBREAK, FontId, px, theme};
use briareus_core::code_reviews::code_review_id;
use briareus_core::json::Json;
use briareus_core::review_outcome::{ReviewSecurity, review_security_line, review_security_shown, review_security_tone};
use briareus_core::review_security::{
    review_security_category_line, review_security_category_title, review_security_category_tone, review_security_claim_line,
    review_security_claim_tone, review_security_claims_line, review_security_entry_location, review_security_findings_line,
    review_security_of_review, review_security_risk_note, review_security_scope_line,
};

fn caption(doc: &mut Doc, c: Col, text: &str) {
    doc.space(px(10));
    doc.text(c.ix, c.iw, text, FontId::CaptionSemibold, theme().secondary, DT_SINGLELINE);
}

/// Each finding the pass recorded: its severity and title, where it is, and the earlier claim it raises again.
fn entries(doc: &mut Doc, c: Col, sec: &ReviewSecurity) {
    if sec.entries.is_empty() {
        return;
    }
    let t = theme();
    let recorded = sec.recorded.max(sec.entries.len() as i32);
    caption(doc, c, &format!("Findings the pass recorded ({recorded})"));
    for e in &sec.entries {
        doc.space(px(4));
        if let Some(severity) = &e.severity {
            review_badge(doc, c.ix, c.iw, severity, true, t.canvas);
        }
        doc.text(c.ix, c.iw, &e.title, FontId::FootnoteSemibold, t.ink, DT_WORDBREAK);
        let location = review_security_entry_location(e);
        let again = e.claim.as_ref().map(|claim| format!("Raises {claim} again"));
        review_line_draw(doc, c.ix, c.iw, location.as_deref(), FontId::Caption, t.muted);
        review_line_draw(doc, c.ix, c.iw, again.as_deref(), FontId::Caption, t.secondary);
    }
}

/// The risk tier, the stage and head, how the findings stand, why, and the findings recorded.
fn overview(doc: &mut Doc, c: Col, sec: &ReviewSecurity) {
    let t = theme();
    review_line_draw(doc, c.ix, c.iw, review_security_risk_note(sec).as_deref(), FontId::Footnote, t.secondary);
    review_line_draw(doc, c.ix, c.iw, review_security_scope_line(sec).as_deref(), FontId::Caption, t.muted);
    review_line_draw(doc, c.ix, c.iw, review_security_findings_line(sec).as_deref(), FontId::Footnote, t.ink);
    review_line_draw(doc, c.ix, c.iw, review_security_claims_line(sec).as_deref(), FontId::Footnote, t.secondary);
    review_reasons_draw(doc, c.ix, c.iw, &sec.reasons, px(4));
    entries(doc, c, sec);
}

/// What the pass examined per risk category, the earlier claims it checked, and what an incremental pass widened to.
fn coverage(doc: &mut Doc, c: Col, sec: &ReviewSecurity) {
    let t = theme();
    for category in &sec.categories {
        doc.space(px(6));
        let title = review_security_category_title(category);
        let line = review_security_category_line(category);
        review_fact_draw(doc, c.ix, c.iw, &title, &line, review_security_category_tone(category));
        review_line_draw(doc, c.ix, c.iw, category.assessment.as_deref(), FontId::Footnote, t.secondary);
    }
    if !sec.claims.is_empty() {
        caption(doc, c, "Earlier claims checked");
    }
    for claim in &sec.claims {
        doc.space(px(4));
        let color = review_tone_color(review_security_claim_tone(claim));
        doc.text(c.ix, c.iw, &review_security_claim_line(claim), FontId::Footnote, color, DT_WORDBREAK);
    }
    let Some(widened) = &sec.widened else { return };
    doc.space(px(8));
    review_line_draw(doc, c.ix, c.iw, Some(&format!("Widened to: {widened}")), FontId::Footnote, t.secondary);
}

fn examined(sec: &ReviewSecurity) -> bool {
    !sec.categories.is_empty() || !sec.claims.is_empty() || sec.widened.is_some()
}

/// A disclosure line; ACT_REVIEW_SECURITY with `arg` folds or unfolds it.
fn toggle(doc: &mut Doc, c: Col, open: bool, title: &str, f: FontId, color: Color, arg: i64) {
    let i = doc.label(c.ix, c.iw, if open { '\u{E70D}' } else { '\u{E76C}' }, title, f, color);
    if let Some(it) = doc.item_mut(i) {
        it.action = ACT_REVIEW_SECURITY;
        it.arg = arg as isize;
        it.hand = true;
    }
}

/// The pull request's block, while the project asks for a pass at all; nothing from an older server
/// (C `screen_pulls_review_security`).
pub(crate) fn review_security(s: &PullScreen, doc: &mut Doc, c: Col) {
    let Some(o) = s.reviews.outcome.as_ref().filter(|o| review_security_shown(&o.security)) else { return };
    let sec = &o.security;
    let t = theme();
    let pad = px(12);
    let bx = doc.box_begin(c.ix, c.iw, pad, t.canvas, t.line, px(8));
    let inside = Col { x: c.x, w: c.w, ix: c.ix + pad, iw: c.iw - 2 * pad };
    review_fact_draw(doc, inside.ix, inside.iw, "Security", &review_security_line(sec), review_security_tone(sec));
    doc.space(px(4));
    overview(doc, inside, sec);
    if examined(sec) {
        doc.space(px(10));
        toggle(doc, inside, s.reviews.security_open, "What the pass examined", FontId::Footnote, t.ink, 0);
        let inner = Col { x: inside.x, w: inside.w, ix: inside.ix + px(22), iw: inside.iw - px(22) };
        if s.reviews.security_open {
            coverage(doc, inner, sec);
        }
    }
    doc.box_end(bx, pad);
    if let Some(it) = doc.item_mut(bx) {
        it.hover_fill = false;
    }
    doc.space(px(14));
}

/// An opened review's own pass, "Security review · Failed · required", unfolded while `security_id` names the review
/// (C `screen_pulls_review_security_of`).
pub(crate) fn review_security_of(s: &PullScreen, doc: &mut Doc, c: Col, review: &Json) {
    let Some(sec) = review_security_of_review(review) else { return };
    let id = code_review_id(review);
    let open = s.reviews.security_id == id;
    let title = format!("Security review \u{b7} {}", review_security_line(&sec));
    doc.space(px(10));
    toggle(doc, c, open, &title, FontId::SubheadlineSemibold, review_tone_color(review_security_tone(&sec)), id);
    if open {
        let inner = Col { x: c.x, w: c.w, ix: c.ix + px(22), iw: c.iw - px(22) };
        doc.space(px(8));
        overview(doc, inner, &sec);
        if !sec.categories.is_empty() {
            caption(doc, inner, "Coverage");
        }
        coverage(doc, inner, &sec);
    }
}
