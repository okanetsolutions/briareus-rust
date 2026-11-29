//! Port of app/screen_pulls_pull_review_usage.c: a review's token and cost amounts in words. TODO(pulls): port. The
//! signature is the family's contract; the body is a stand-in.

use briareus_core::code_reviews::CodeReviewAmount;

/// C `screen_pulls_review_amount`.
pub(crate) fn review_amount(_amount: &CodeReviewAmount, _money: bool, _estimated: bool, _unpriced: usize) -> String {
    String::new()
}
