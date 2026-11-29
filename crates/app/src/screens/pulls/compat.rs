//! TODO(wave3): wire. common.rs, dialogs.rs and dialog_action_runtime.rs still take the `crate::wire::board` shim's
//! types while the wire agent moves them to `briareus_core::board`. This family uses core's types; these wrappers
//! convert at those calls only. Once wire lands, call the shared functions directly and delete this module.

#![allow(dead_code)]

use crate::doc::{ButtonSpec, Doc};
use crate::screens::ScreenRef;
use crate::theme::Color;
use crate::wire::board as w;
use briareus_core::board as c;
use briareus_core::models::RuntimeChoice;
use windows::Win32::Foundation::HWND;

fn label(l: &c::PullLabel) -> w::PullLabel {
    w::PullLabel { name: l.name.clone(), color: l.color.clone() }
}
fn labels(l: &[c::PullLabel]) -> Vec<w::PullLabel> {
    l.iter().map(label).collect()
}
pub(crate) fn link(l: &c::BoardLink) -> w::BoardLink {
    w::BoardLink {
        number: l.number,
        title: l.title.clone(),
        url: l.url.clone(),
        repo: l.repo.clone(),
        state: l.state.clone(),
        state_reason: l.state_reason.clone(),
        draft: l.draft,
        labels: labels(&l.labels),
    }
}
pub(crate) fn pull(p: &c::PullSummary) -> w::PullSummary {
    w::PullSummary {
        number: p.number,
        title: p.title.clone(),
        url: p.url.clone(),
        branch: p.branch.clone(),
        base_branch: p.base_branch.clone(),
        author: p.author.clone(),
        draft: p.draft,
        assignees: p.assignees.clone(),
        reviewers: p.reviewers.iter().map(|r| w::Reviewer { user: r.user.clone(), state: r.state.clone() }).collect(),
        labels: labels(&p.labels),
        issues: p.issues.iter().map(link).collect(),
        mergeable: p.mergeable.clone(),
        checks: p.checks.clone(),
        review_decision: p.review_decision.clone(),
        recommended: p.recommended.clone(),
        updated_at: p.updated_at,
        raw: p.raw.clone(),
    }
}
pub(crate) fn issue(i: &c::IssueSummary) -> w::IssueSummary {
    w::IssueSummary {
        number: i.number,
        title: i.title.clone(),
        url: i.url.clone(),
        author: i.author.clone(),
        milestone: i.milestone.clone(),
        assignees: i.assignees.clone(),
        labels: labels(&i.labels),
        comments: i.comments,
        created_at: i.created_at,
        updated_at: i.updated_at,
        parent: i.parent.as_ref().map(link),
        sub_issues: i.sub_issues,
        sub_issues_done: i.sub_issues_done,
        pulls: i.pulls.iter().map(link).collect(),
    }
}
pub(crate) fn stack(s: &c::StackPosition) -> w::StackPosition {
    w::StackPosition {
        position: s.position,
        total: s.total,
        partial: s.partial,
        base: s.base.clone(),
        chain: s
            .chain
            .iter()
            .map(|i| w::StackItem { number: i.number, title: Some(i.title.clone()), branch: i.branch.clone(), depth: i.depth, draft: i.draft })
            .collect(),
    }
}
pub(crate) fn action(a: &c::BoardAction) -> w::BoardAction {
    w::BoardAction {
        id: a.id.clone(),
        label: a.label.clone(),
        hint: a.hint.clone(),
        has_input: a.has_input,
        input: w::ActionInput { label: a.input.label.clone(), placeholder: a.input.placeholder.clone(), required: a.input.required },
        binary: a.binary.clone(),
        advertised: a.advertised,
    }
}
fn review_status(s: c::ReviewStatus) -> w::ReviewStatus {
    match s {
        c::ReviewStatus::None => w::ReviewStatus::None,
        c::ReviewStatus::Approved => w::ReviewStatus::Approved,
        c::ReviewStatus::ChangesRequested => w::ReviewStatus::ChangesRequested,
        c::ReviewStatus::Feedback => w::ReviewStatus::Feedback,
        c::ReviewStatus::Requested => w::ReviewStatus::Requested,
    }
}

// MARK: - The shared calls

/// `common::doc_pull_row` with core types.
#[allow(clippy::too_many_arguments)]
pub(crate) fn doc_pull_row(
    doc: &mut Doc,
    x: i32,
    w: i32,
    p: &c::PullSummary,
    s: Option<&c::StackPosition>,
    repo: &str,
    issue_status: Option<&[Option<&str>]>,
    act: i32,
    arg: isize,
    buttons: &[ButtonSpec],
    running: bool,
) {
    let st = s.map(stack);
    crate::common::doc_pull_row(doc, x, w, &pull(p), st.as_ref(), repo, issue_status, act, arg, buttons, running);
}
/// `common::doc_issue_row_foldable` with core types.
#[allow(clippy::too_many_arguments)]
pub(crate) fn doc_issue_row_foldable(
    doc: &mut Doc,
    x: i32,
    w: i32,
    i: &c::IssueSummary,
    repo: &str,
    nested: bool,
    act: i32,
    arg: isize,
    fold_action: i32,
    folded: bool,
) {
    crate::common::doc_issue_row_foldable(doc, x, w, &issue(i), repo, nested, act, arg, fold_action, folded);
}
#[allow(clippy::too_many_arguments)]
pub(crate) fn doc_issue_row(doc: &mut Doc, x: i32, w: i32, i: &c::IssueSummary, repo: &str, nested: bool, act: i32, arg: isize) {
    crate::common::doc_issue_row(doc, x, w, &issue(i), repo, nested, act, arg);
}
pub(crate) fn doc_epic_progress(doc: &mut Doc, x: i32, w: i32, i: &c::IssueSummary) {
    crate::common::doc_epic_progress(doc, x, w, &issue(i));
}
pub(crate) fn doc_label_chips(doc: &mut Doc, x: i32, w: i32, l: &[c::PullLabel], background: Color) {
    crate::common::doc_label_chips(doc, x, w, &labels(l), background);
}
pub(crate) fn label_color(l: &c::PullLabel) -> Color {
    crate::common::label_color(&label(l))
}
pub(crate) fn review_glyph(s: c::ReviewStatus) -> (char, Color) {
    crate::common::review_glyph(review_status(s))
}
#[allow(clippy::too_many_arguments)]
pub(crate) fn doc_linked_row(doc: &mut Doc, x: i32, w: i32, l: &c::BoardLink, repo: &str, act: i32, arg: isize) {
    crate::common::doc_linked_row(doc, x, w, &link(l), repo, act, arg);
}
#[allow(clippy::too_many_arguments)]
pub(crate) fn doc_linked_row_status(doc: &mut Doc, x: i32, w: i32, l: &c::BoardLink, repo: &str, status: Option<&str>, act: i32, arg: isize) {
    crate::common::doc_linked_row_status(doc, x, w, &link(l), repo, status, act, arg);
}
/// `dialogs::dialog_action_input` with a core action.
pub(crate) fn dialog_action_input(owner: HWND, source: &ScreenRef, repo: &str, a: &c::BoardAction, number: i32) -> Option<String> {
    crate::dialogs::dialog_action_input(owner, source, repo, &action(a), number)
}
/// `dialog_action_runtime::dialog_action_runtime` with a core action.
pub(crate) fn dialog_action_runtime(owner: HWND, source: &ScreenRef, repo: &str, a: &c::BoardAction) -> Option<RuntimeChoice> {
    crate::dialog_action_runtime::dialog_action_runtime(owner, source, repo, &action(a))
}
