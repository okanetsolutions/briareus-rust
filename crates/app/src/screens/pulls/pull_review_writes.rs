//! Port of app/screen_pulls_pull_review_writes.c: Mark handled and Reopen, the finding editor's save, and the approvals
//! card's owner side. TODO(pulls): port. The signatures below are the family's contract; the bodies are stand-ins.
//!
//! The approvals card is `crate::review_approvals_card`; the pull request screen reaches it only through the
//! `review_approvals_*` wrappers here, so its API stays this module's business.

#[allow(unused_imports)]
use super::internal::*;
use crate::doc::Doc;
use crate::screens::Cx;
use briareus_core::code_reviews::CodeReviewHandlingAction;
use briareus_core::json::Json;
use windows::Win32::Foundation::RECT;

/// What the review's handling button does (C `screen_pulls_review_handling_action`).
pub(crate) fn review_handling_action(review: &Json) -> CodeReviewHandlingAction {
    briareus_core::code_reviews::code_review_handling_action(review)
}

/// Whether this token may edit the review's findings (C `screen_pulls_review_can_edit`).
pub(crate) fn review_can_edit(_review: &Json) -> bool {
    false
}

/// A write of the tab is under way, the approvals card's included: other writes and reads wait for it
/// (C `screen_pulls_reviews_writing`).
pub(crate) fn reviews_writing(r: &PullReviews) -> bool {
    r.req_write.is_some()
}

/// Mark handled or Reopen on a review (C `screen_pulls_review_set_handled`).
pub(crate) fn review_set_handled(_s: &mut PullScreen, _cx: &Cx, _review_id: i64) {}

/// Opens the editor on a finding of the open review (C `screen_pulls_review_edit`).
pub(crate) fn review_edit(_s: &mut PullScreen, _cx: &Cx, _finding_id: i64) {}

/// C `screen_pulls_review_edit_cancel`.
pub(crate) fn review_edit_cancel(_s: &mut PullScreen, _cx: &Cx) {}

/// C `screen_pulls_review_edit_save`.
pub(crate) fn review_edit_save(_s: &mut PullScreen, _cx: &Cx) {}

/// The approvals card starts with the reviews for this pull request (C `screen_pulls_review_approvals_init`).
pub(crate) fn review_approvals_init(_s: &mut PullScreen, _cx: &Cx) {}

/// One of the card's actions (ACT_REVIEW_APPROVALS..=ACT_REVIEW_APPROVALS_LAST); false for any other
/// (C `approval_form_action` on the tab's card).
pub(crate) fn review_approvals_action(_s: &mut PullScreen, _cx: &Cx, _action: i32, _arg: isize) -> bool {
    false
}

/// Before each layout (C `approval_form_layout_begin`).
pub(crate) fn review_approvals_layout_begin(_s: &mut PullScreen) {}

/// The card under the outcome, across `w` (C `approval_form_layout` on the tab's card).
pub(crate) fn review_approvals_layout(_s: &mut PullScreen, _cx: &Cx, _doc: &mut Doc, _x: i32, _w: i32) {}

/// Shows the card's note box where it was laid, or hides it (C `approval_form_place` on the tab's card).
pub(crate) fn review_approvals_place(_s: &mut PullScreen, _cx: &Cx, _content: Option<&RECT>, _scroll_y: i32, _shown: bool) {}
