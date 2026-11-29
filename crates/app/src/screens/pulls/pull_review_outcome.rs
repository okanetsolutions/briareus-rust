//! Port of app/screen_pulls_pull_review_outcome.c: what the reviews amount to, kept from the last answer and drawn as
//! the outcome card. TODO(pulls): port. The signatures below are the family's contract; the bodies are stand-ins.

#[allow(unused_imports)]
use super::internal::*;
use crate::doc::Doc;
use crate::screens::Cx;
use briareus_core::json::Json;
use briareus_core::review_outcome::ReviewOutcomeSource;

/// Folds an answer's outcome into what is kept (C `screen_pulls_review_outcome_take`).
pub(crate) fn review_outcome_take(_r: &mut PullReviews, _answer: &Json, _source: ReviewOutcomeSource) {}

/// C `screen_pulls_review_outcome_clear`.
pub(crate) fn review_outcome_clear(r: &mut PullReviews) {
    briareus_core::review_outcome::review_outcome_drop(&mut r.outcome_state, &mut r.outcome);
}

/// The outcome card above the reviews (C `screen_pulls_review_outcome`).
pub(crate) fn review_outcome(_s: &mut PullScreen, _cx: &Cx, _doc: &mut Doc, _c: Col) {}
