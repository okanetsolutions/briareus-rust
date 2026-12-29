//! Port of app/screen_pulls_pull_review_writes.c: the Code reviews tab's writes: Mark handled or Reopen a stopped
//! review, a finding's verdict overruled in the editor, and the owner side of the approvals card. Each answer is folded
//! into what is shown (core's code_reviews and review_outcome); none is retried.
//!
//! The approvals card is `crate::review_approvals_card`; the pull request screen reaches it only through the
//! `review_approvals_*` wrappers here, so its API stays this module's business.

use super::internal::*;
use super::pull_loading::pull_args;
use super::pull_review_decisions::{review_decision_can_edit, review_decisions_load};
use super::pull_review_outcome::review_outcome_take;
use super::pull_reviews::{reviews_current, reviews_load, reviews_sync};
use crate::doc::Doc;
use crate::review_approvals_card::{ApprovalHost, ApprovalSent};
use crate::screens::Cx;
use crate::store::{self, Request};
use briareus_core::code_reviews::{
    CODE_REVIEW_VERDICT_CHOICES, CODE_REVIEW_VERIFICATION_CHOICES, CodeReviewFindingEdit, CodeReviewHandlingAction,
    code_review_can_edit_findings, code_review_decision_args, code_review_decision_finding, code_review_decision_parse,
    code_review_find, code_review_finding, code_review_handling_args, code_reviews_allow_saving, code_reviews_replace_finding,
    code_reviews_replace_review,
};
use briareus_core::json::{Json, NULL};
use briareus_core::review_approvals::pull_approvals_parse;
use briareus_core::review_outcome::ReviewOutcomeSource;
use windows::Win32::Foundation::RECT;
use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;

/// What the review's handling button does: nothing where this token or server cannot change it
/// (C `screen_pulls_review_handling_action`).
pub(crate) fn review_handling_action(review: &Json) -> CodeReviewHandlingAction {
    if store::supports("update_code_review") {
        briareus_core::code_reviews::code_review_handling_action(review)
    } else {
        CodeReviewHandlingAction::None
    }
}

/// Whether this token may edit the review's findings (C `screen_pulls_review_can_edit`).
pub(crate) fn review_can_edit(review: &Json) -> bool {
    store::supports("update_code_review_finding") && code_review_can_edit_findings(Some(review))
}

/// The answer is for the reviews shown; otherwise they are read again for the connection that is current now.
fn answered(s: &mut PullScreen, cx: &Cx, req: &Request) -> bool {
    if reviews_current(s, req) {
        return true;
    }
    reviews_sync(s);
    cx.relayout();
    false
}

fn handling_done(s: &mut PullScreen, cx: &Cx, req: Request) {
    s.reviews.saving_review = 0;
    if !answered(s, cx, &req) {
        return;
    }
    let r = &mut s.reviews;
    if !req.ok {
        store::request_write_error_into(&mut r.save_error, &req);
    } else {
        // An answer that cannot be folded in is read again in full.
        let review = req.result.as_ref().map_or(&NULL, |j| j.get("review"));
        let folded = r.items.as_mut().is_some_and(|items| code_reviews_replace_review(items, review));
        if !folded {
            reviews_load(s, cx, true);
        }
    }
    cx.relayout();
}

fn verdict_done(s: &mut PullScreen, cx: &Cx, req: Request) {
    if !answered(s, cx, &req) {
        return;
    }
    let r = &mut s.reviews;
    if !req.ok {
        store::request_write_error_into(&mut r.edit_error, &req);
        cx.relayout();
        return;
    }
    let review = req.args.get("reviewId").num().unwrap_or(0.0) as i64;
    let finding = req.args.get("findingId").num().unwrap_or(0.0) as i64;
    let answer = req.result.as_ref().unwrap_or(&NULL);
    let folded = r.items.as_mut().is_some_and(|items| code_reviews_replace_finding(items, review, answer.get("finding")));
    if !folded {
        reviews_load(s, cx, true);
    }
    let r = &mut s.reviews;
    // A changed verdict or evidence changes the review outcome at once; the rounds stay as read.
    review_outcome_take(r, answer, ReviewOutcomeSource::FromVerdict);
    take_approval_requirement(r, answer);
    // The editor closes once the server took it; one opened on another finding meanwhile stays.
    if r.editing.as_ref().is_some_and(|e| e.finding_id == finding) {
        r.editing = None;
    }
    r.decisions = None;
    review_decisions_load(s, cx, true);
    cx.relayout();
}

fn decision_done(s: &mut PullScreen, cx: &Cx, req: Request) {
    if !answered(s, cx, &req) {
        return;
    }
    let r = &mut s.reviews;
    if req.ok {
        let answer = req.result.as_ref().unwrap_or(&NULL);
        review_outcome_take(r, answer, ReviewOutcomeSource::FromVerdict);
        take_approval_requirement(r, answer);
        r.decision_edit = None;
        let folded = code_review_decision_parse(answer.get("decision")).is_some_and(|updated| {
            let Some(row) = r.decisions.as_mut().and_then(|rows| rows.iter_mut().find(|row| row.id == updated.id)) else {
                return false;
            };
            *row = updated;
            true
        });
        if !folded {
            r.decisions = None;
            review_decisions_load(s, cx, true);
        }
    } else {
        store::request_write_error_into(&mut r.decisions_error, &req);
    }
    cx.relayout();
}

pub(super) fn review_decision_save(s: &mut PullScreen, cx: &Cx, id: i64) {
    let r = &s.reviews;
    let Some((_, Some(verdict), verification)) = r.decision_edit.filter(|edit| edit.0 == id) else { return };
    let Some(verdict) = CODE_REVIEW_VERDICT_CHOICES[verdict] else { return };
    let verification = CODE_REVIEW_VERIFICATION_CHOICES[verification];
    if (verdict == "dismiss" && verification != Some("confirmed")) || (verdict == "optional" && verification.is_none()) {
        return;
    }
    let Some(rows) = &r.decisions else { return };
    let Some(row) = rows.iter().find(|row| row.id == id && review_decision_can_edit(row)) else { return };
    let governing_id = r.outcome_state.as_ref().and_then(|state| state.get("reviewOutcome").get("reviewId").num());
    let review = r.items.as_ref().map_or(&NULL, |items| {
        governing_id.map_or_else(|| items.at(0), |id| code_review_find(items, id as i64).unwrap_or(&NULL))
    });
    let finding = code_review_decision_finding(rows, row, review);
    if finding.is_some() && review.get("status").str() != Some("completed") {
        s.reviews.decisions_error = Some("Wait for this review to finish before changing its verdict.".into());
        return;
    }
    let current_reason = row.rationale.as_deref().filter(|_| row.verdict.as_deref() == Some(verdict));
    let label = if verdict == "fix" { "Reason (optional)" } else { "Reason" };
    s.dialog_open = true;
    let answer = crate::dialogs::dialog_text(cx.hwnd().unwrap_or_default(), "Change verdict", label, "Save verdict", current_reason);
    s.dialog_open = false;
    let Some(reason) = answer else { return };
    reviews_sync(s);
    if s.reviews.decision_edit.is_none() || !store::can_manage() || !store::supports("update_code_review_decision") {
        return;
    }
    if verdict != "fix" && reason.trim().is_empty() {
        s.reviews.decisions_error = Some("Enter the reason for this verdict.".into());
        return;
    }
    let args = code_review_decision_args(pull_args(s), id, finding, verdict, verification, &reason);
    s.reviews.decisions_error = None;
    send_write(s, cx, "update_code_review_decision", args, decision_done);
}

/// A write of the tab is under way, the approvals card's included: other writes and reads wait for it
/// (C `screen_pulls_reviews_writing`).
pub(crate) fn reviews_writing(r: &PullReviews) -> bool {
    r.req_write.is_some() || r.approvals.writing()
}

/// A read under way may predate the write and would put back what it changes, so it gives way.
fn send_write(s: &mut PullScreen, cx: &Cx, call: &str, args: Json, done: fn(&mut PullScreen, &Cx, Request)) {
    let r = &mut s.reviews;
    r.req = None;
    r.req_approvals = None;
    r.req_decisions = None;
    r.save_error = None;
    r.edit_error = None;
    r.approvals.error = None;
    r.req_write = Some(store::call(
        call,
        args,
        0,
        cx.deliver(move |s: &mut PullScreen, cx, req: Request| {
            s.reviews.req_write = None;
            done(s, cx, req);
        }),
    ));
    cx.relayout();
}

/// Mark handled or Reopen on a review (C `screen_pulls_review_set_handled`).
pub(crate) fn review_set_handled(s: &mut PullScreen, cx: &Cx, review_id: i64) {
    let r = &s.reviews;
    let action = r
        .items
        .as_ref()
        .and_then(|items| code_review_find(items, review_id))
        .map_or(CodeReviewHandlingAction::None, review_handling_action);
    if reviews_writing(r) || action == CodeReviewHandlingAction::None {
        return;
    }
    s.reviews.saving_review = review_id;
    let args = code_review_handling_args(&s.project.repo, s.number, review_id, action);
    send_write(s, cx, "update_code_review", args, handling_done);
}

/// Opens the editor on a finding of the open review (C `screen_pulls_review_edit`).
pub(crate) fn review_edit(s: &mut PullScreen, cx: &Cx, finding_id: i64) {
    let r = &mut s.reviews;
    if reviews_writing(r) {
        return;
    }
    let Some(review) = r.items.as_ref().and_then(|items| code_review_find(items, r.review_id)) else { return };
    let Some(finding) = code_review_finding(review, finding_id) else { return };
    if !review_can_edit(review) {
        return;
    }
    r.editing = Some(CodeReviewFindingEdit::new(review, finding));
    r.edit_error = None;
    r.focus_reason = true;
    r.reason_for = 0;
    cx.relayout();
}

/// C `screen_pulls_review_edit_cancel`.
pub(crate) fn review_edit_cancel(s: &mut PullScreen, cx: &Cx) {
    let r = &mut s.reviews;
    if r.req_write.is_some() || r.editing.is_none() {
        return;
    }
    r.editing = None;
    r.edit_error = None;
    if let Some(pane) = cx.hwnd() {
        // SAFETY: focuses the pane's own window.
        let _ = unsafe { SetFocus(Some(pane)) };
    }
    cx.relayout();
}

/// C `screen_pulls_review_edit_save`.
pub(crate) fn review_edit_save(s: &mut PullScreen, cx: &Cx) {
    super::pull_review_editor::sync_reason(s);
    let r = &s.reviews;
    if reviews_writing(r) || !store::supports("update_code_review_finding") {
        return;
    }
    let Some(edit) = &r.editing else { return };
    if !r.items.as_ref().is_some_and(|items| code_reviews_allow_saving(items, edit)) {
        return;
    }
    let args = edit.args(&s.project.repo, s.number);
    send_write(s, cx, "update_code_review_finding", args, verdict_done);
}

// MARK: - The approvals card's owner side
//
// Another write of the tab's holds it back, its write makes a read under way give way, and its answer replaces the
// outcome, or only its approvals, keeping the rounds.

fn approval_done(s: &mut PullScreen, cx: &Cx, req: Request) {
    if !answered(s, cx, &req) {
        return;
    }
    match s.reviews.approvals.finish(cx, &req) {
        ApprovalSent::Landed => {
            let answer = req.result.as_ref().unwrap_or(&NULL);
            review_outcome_take(&mut s.reviews, answer, ReviewOutcomeSource::FromApproval);
            take_approval_requirement(&mut s.reviews, answer);
        }
        // A head that moved on or a review not current yet: read again, so Approve follows the head the server has.
        ApprovalSent::Stale => {
            s.reviews.approval_requirement = None;
            s.reviews.approvals_error = None;
            reviews_load(s, cx, true);
        }
        ApprovalSent::Failed => {}
    }
    cx.relayout();
}

fn take_approval_requirement(r: &mut PullReviews, answer: &Json) {
    if store::supports("pull_approvals") {
        r.approval_requirement = pull_approvals_parse(answer);
        r.approvals_error = None;
    }
}

pub(super) fn review_approvals_load(s: &mut PullScreen, cx: &Cx, refresh: bool) {
    let r = &s.reviews;
    if !store::supports("pull_approvals") || r.req_approvals.is_some()
        || (!refresh && (r.approval_requirement.is_some() || r.approvals_error.is_some()))
    {
        return;
    }
    let args = pull_args(s);
    s.reviews.req_approvals = Some(store::call("pull_approvals", args, 0, cx.deliver(|s: &mut PullScreen, cx, req: Request| {
        s.reviews.req_approvals = None;
        if !answered(s, cx, &req) || !store::supports("pull_approvals") {
            return;
        }
        let requirement = req.result.as_ref().filter(|_| req.ok).and_then(pull_approvals_parse);
        s.reviews.approvals_error = requirement.is_none().then(|| req.error_or_unexpected());
        s.reviews.approval_requirement = requirement;
        cx.relayout();
    })));
}

/// The card starts with the reviews for this pull request, without a pane yet (what `review_approvals_init` does;
/// `reviews_sync` calls it whenever it starts the reviews again).
pub(crate) fn review_approvals_reset(s: &mut PullScreen) {
    let (repo, number) = (s.project.repo.clone(), s.number);
    s.reviews.approvals.init(&repo, number, ACT_REVIEW_APPROVALS, false);
}

/// The approvals card starts with the reviews for this pull request (C `screen_pulls_review_approvals_init`).
pub(crate) fn review_approvals_init(s: &mut PullScreen, _cx: &Cx) {
    review_approvals_reset(s);
}

/// One of the card's actions (ACT_REVIEW_APPROVALS..=ACT_REVIEW_APPROVALS_LAST); false for any other
/// (C `approval_form_action` on the tab's card).
pub(crate) fn review_approvals_action(s: &mut PullScreen, cx: &Cx, action: i32, arg: isize) -> bool {
    let PullReviews { approvals, approval_requirement, outcome, req, req_approvals, save_error, edit_error, req_write, .. } = &mut s.reviews;
    let requirement = approval_requirement.as_ref().filter(|_| store::supports("pull_approvals"));
    let host = ApprovalHost {
        approvals: requirement.or_else(|| outcome.as_ref().map(|o| &o.approvals)),
        busy: req_write.is_some(),
        show_requirement: requirement.is_some(),
    };
    approvals.action(cx, action, arg, host, |call, args| {
        // A read under way may predate the write and gives way.
        *req = None;
        *req_approvals = None;
        *save_error = None;
        *edit_error = None;
        store::call(
            call,
            args,
            0,
            cx.deliver(|s: &mut PullScreen, cx, req: Request| approval_done(s, cx, req)),
        )
    })
}

/// Before each layout (C `approval_form_layout_begin`).
pub(crate) fn review_approvals_layout_begin(s: &mut PullScreen) {
    s.reviews.approvals.layout_begin();
}

/// The card under the outcome, across `w` (C `approval_form_layout` on the tab's card).
pub(crate) fn review_approvals_layout(s: &mut PullScreen, _cx: &Cx, doc: &mut Doc, x: i32, w: i32) {
    let PullReviews { approvals, approval_requirement, approvals_error, outcome, req_write, req_approvals, .. } = &mut s.reviews;
    let requirement = approval_requirement.as_ref().filter(|_| store::supports("pull_approvals"));
    if store::supports("pull_approvals") {
        if let Some(error) = approvals_error {
            doc.notice(x, w, error);
        } else if req_approvals.is_some() {
            doc.loading(x, w, Some("Loading approvals…"));
        }
    }
    let host = ApprovalHost {
        approvals: requirement.or_else(|| outcome.as_ref().map(|o| &o.approvals)),
        busy: req_write.is_some(),
        show_requirement: requirement.is_some(),
    };
    approvals.layout(doc, x, w, &host);
}

/// Shows the card's note box where it was laid, or hides it (C `approval_form_place` on the tab's card).
pub(crate) fn review_approvals_place(s: &mut PullScreen, cx: &Cx, content: Option<&RECT>, scroll_y: i32, shown: bool) {
    s.reviews.approvals.place(cx, content, scroll_y, shown);
}
