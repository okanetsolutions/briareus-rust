//! Port of app/review_outcome_card.c: what a pull request's code review amounts to, drawn as a card, and the pieces
//! the review cards share. The Code reviews tab (screens::pulls) and Status (screens::status) draw it. TODO(pulls):
//! port. The signatures are the contract; the bodies are stand-ins.

use crate::doc::Doc;
use crate::theme::{Color, FontId, theme};
use briareus_core::review_outcome::{ReviewOutcome, ReviewReason, ReviewTone};

/// C `review_tone_color`.
pub fn review_tone_color(_tone: ReviewTone) -> Color {
    theme().muted
}

/// The reasons that hold it back first, each in its tone, then the notes in grey; `gap` above them when there are
/// any (C `review_reasons_draw`).
pub fn review_reasons_draw(_doc: &mut Doc, _x: i32, _w: i32, _reasons: &[ReviewReason], _gap: i32) {}

/// A titled fact, "Security  Passed · required", on a line of its own (C `review_fact_draw`).
pub fn review_fact_draw(_doc: &mut Doc, _x: i32, _w: i32, _title: &str, _value: &str, _tone: ReviewTone) {}

/// Wrapped text, or nothing for `None` or an empty string (C `review_line_draw`).
pub fn review_line_draw(_doc: &mut Doc, _x: i32, _w: i32, _text: Option<&str>, _f: FontId, _color: Color) {}

/// The card, boxed across `w`, with space under it (C `review_outcome_card`).
pub fn review_outcome_card(_doc: &mut Doc, _x: i32, _w: i32, _outcome: &ReviewOutcome, _security: bool) {}
