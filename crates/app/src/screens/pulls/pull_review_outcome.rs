//! Port of app/screen_pulls_pull_review_outcome.c: what the pull request's code review amounts to, at the top of the
//! Code reviews tab (review_outcome_card). The security pass and the approvals the change's risk asks for follow in
//! blocks of their own (pull_review_security and review_approvals_card).

use super::internal::*;
use crate::doc::Doc;
use crate::review_outcome_card::review_outcome_card;
use crate::screens::Cx;
use briareus_core::json::Json;
use briareus_core::review_outcome::{ReviewOutcomeSource, review_outcome_drop, review_outcome_keep};

/// Keeps the outcome and rounds `answer` carries, as `source` decides, beside the reviews
/// (C `screen_pulls_review_outcome_take`).
pub(crate) fn review_outcome_take(r: &mut PullReviews, answer: &Json, source: ReviewOutcomeSource) {
    review_outcome_keep(&mut r.outcome_state, &mut r.outcome, answer, source);
}

/// C `screen_pulls_review_outcome_clear`.
pub(crate) fn review_outcome_clear(r: &mut PullReviews) {
    review_outcome_drop(&mut r.outcome_state, &mut r.outcome);
}

/// The card, while the server has sent an outcome; nothing from an older server. The security pass has its own block
/// (C `screen_pulls_review_outcome`).
pub(crate) fn review_outcome(s: &mut PullScreen, _cx: &Cx, doc: &mut Doc, c: Col) {
    if let Some(outcome) = &s.reviews.outcome {
        review_outcome_card(doc, c.ix, c.iw, outcome, false);
    }
}
