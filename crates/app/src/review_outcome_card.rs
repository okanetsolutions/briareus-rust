//! Port of app/review_outcome_card.c: what a pull request's code review amounts to, drawn as a card (the Mac's
//! ReviewOutcomeCard), and the pieces the review cards share: tones in the theme's colours, the server's reasons, titled
//! facts and optional lines. The Code reviews tab (screens::pulls) draws the card above the reviews, and Status
//! (screens::status) for a pull request waiting on a person's approval. The words and tones are
//! briareus_core::review_outcome's.

use crate::canvas::{font_height, text_width};
use crate::doc::{BadgeSpec, Doc};
use crate::theme::{Color, DT_SINGLELINE, DT_WORDBREAK, FontId, px, theme};
use briareus_core::review_outcome::{
    ReviewOutcome, ReviewOutcomeKind, ReviewReason, ReviewTone, review_outcome_ready_note, review_outcome_stale_note,
    review_outcome_status_note, review_outcome_title, review_outcome_tone, review_reason_is_note, review_reason_tone,
    review_reasons_listed, review_rounds_line, review_rounds_tone, review_security_line, review_security_shown,
    review_security_tone,
};
use windows::Win32::Foundation::RECT;

/// C `review_tone_color`.
pub fn review_tone_color(tone: ReviewTone) -> Color {
    let t = theme();
    match tone {
        ReviewTone::Running => t.accent,
        ReviewTone::Ok => t.ok,
        ReviewTone::Warn => t.warn,
        ReviewTone::Danger => t.danger,
        ReviewTone::Muted => t.secondary,
    }
}

fn outcome_glyph(kind: ReviewOutcomeKind) -> char {
    match kind {
        ReviewOutcomeKind::Passed => '\u{E73E}',
        ReviewOutcomeKind::ChangesRequired => '\u{E711}',
        ReviewOutcomeKind::Incomplete => '\u{E7BA}',
        ReviewOutcomeKind::Pending => '\u{E823}',
    }
}

/// The reasons that hold it back first, each in its tone, then the notes in grey; `gap` above them when there are
/// any (C `review_reasons_draw`).
pub fn review_reasons_draw(doc: &mut Doc, x: i32, w: i32, reasons: &[ReviewReason], gap: i32) {
    if reasons.is_empty() {
        return;
    }
    let listed = review_reasons_listed(reasons);
    doc.space(gap);
    let count = listed.len();
    for (i, reason) in listed.into_iter().enumerate() {
        let color = if review_reason_is_note(reason) { theme().secondary } else { review_tone_color(review_reason_tone(reason)) };
        doc.text(x, w, &reason.message, FontId::Footnote, color, DT_WORDBREAK);
        if i + 1 < count {
            doc.space(px(4));
        }
    }
}

/// Wrapped text, or nothing for `None` or an empty string (C `review_line_draw`).
pub fn review_line_draw(doc: &mut Doc, x: i32, w: i32, text: Option<&str>, f: FontId, color: Color) {
    if let Some(text) = text.filter(|t| !t.is_empty()) {
        doc.text(x, w, text, f, color, DT_WORDBREAK);
    }
}

/// A titled fact, "Security  Passed · required", on a line of its own (C `review_fact_draw`).
pub fn review_fact_draw(doc: &mut Doc, x: i32, w: i32, title: &str, value: &str, tone: ReviewTone) {
    let top = doc.y;
    let tw = text_width(title, FontId::FootnoteSemibold) + px(8);
    let t = RECT { left: x, top, right: x + tw, bottom: top + font_height(FontId::FootnoteSemibold) };
    doc.text_at(&t, title, FontId::FootnoteSemibold, theme().ink, DT_SINGLELINE);
    doc.y = top;
    doc.text(x + tw, w - tw, value, FontId::Footnote, review_tone_color(tone), DT_WORDBREAK);
    if doc.y < t.bottom {
        doc.y = t.bottom;
    }
}

fn heading(doc: &mut Doc, x: i32, w: i32, o: &ReviewOutcome) {
    let mut top = doc.y;
    let tw = text_width("Review outcome", FontId::FootnoteSemibold) + px(10);
    let badge = BadgeSpec {
        glyph: outcome_glyph(o.outcome),
        text: review_outcome_title(o.outcome).to_string(),
        color: review_tone_color(review_outcome_tone(o.outcome)),
        chip: false,
    };
    let bw = doc.badges_width(std::slice::from_ref(&badge));
    let h = font_height(FontId::FootnoteSemibold);
    let t = RECT { left: x, top, right: x + tw, bottom: top + h };
    doc.text_at(&t, "Review outcome", FontId::FootnoteSemibold, theme().ink, DT_SINGLELINE);
    doc.y = top;
    let canvas = theme().canvas;
    let i = doc.badges(x + tw, bw, std::slice::from_ref(&badge), canvas);
    if let Some(it) = doc.item_mut(i) {
        let text = format!("Review outcome: {}", badge.text);
        it.tip = Some(text.clone());
        it.text = Some(text);
        it.cell = true;
    }
    let mut bottom = doc.y.max(t.bottom);
    if o.rounds.present {
        let line = review_rounds_line(&o.rounds);
        let lw = text_width(&line, FontId::Caption) + px(2);
        let mut lx = x + w - lw;
        if lx < x + tw + bw + px(10) {
            lx = x;
            top = bottom + px(4);
        }
        let r = RECT { left: lx, top, right: lx + lw, bottom: top + font_height(FontId::Caption) };
        doc.text_at(&r, &line, FontId::Caption, review_tone_color(review_rounds_tone(&o.rounds)), DT_SINGLELINE);
        bottom = bottom.max(r.bottom);
    }
    doc.y = bottom;
}

/// The card, boxed across `w`, with space under it: the outcome and the rounds used, whether it is ready, stale or
/// still to reach GitHub, why, and with `security` the security pass in a line with its reasons (where no block of its
/// own shows) (C `review_outcome_card`).
pub fn review_outcome_card(doc: &mut Doc, x: i32, w: i32, outcome: &ReviewOutcome, security: bool) {
    let t = theme();
    let pad = px(12);
    let bx = doc.box_begin(x, w, pad, t.canvas, t.line, px(8));
    let (ix, iw) = (x + pad, w - 2 * pad);
    heading(doc, ix, iw, outcome);
    let status = review_outcome_status_note(outcome);
    let notes = [review_outcome_ready_note(outcome), review_outcome_stale_note(outcome), status.as_deref()];
    for note in notes.into_iter().flatten() {
        doc.space(px(6));
        doc.text(ix, iw, note, FontId::Footnote, t.secondary, DT_WORDBREAK);
    }
    review_reasons_draw(doc, ix, iw, &outcome.reasons, px(8));
    if security && review_security_shown(&outcome.security) {
        doc.space(px(8));
        let sec = &outcome.security;
        review_fact_draw(doc, ix, iw, "Security", &review_security_line(sec), review_security_tone(sec));
        review_reasons_draw(doc, ix, iw, &sec.reasons, px(2));
    }
    doc.box_end(bx, pad);
    if let Some(it) = doc.item_mut(bx) {
        it.hover_fill = false;
    }
    doc.space(px(14));
}
