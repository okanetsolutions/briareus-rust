//! Port of app/screen_pulls_actions.c: the errands' icons, prompts and buttons, the code review round question, the
//! GitHub login, and the assignee, label and details editors the board, the pull request and the issue share.
//! TODO(pulls): port. The signatures below are the family's contract; the bodies are stand-ins.

#[allow(unused_imports)]
use super::internal::*;
use crate::screens::Cx;
use crate::store::{Request, RequestHandle};
use briareus_core::board::{BoardAction, PullLabel, PullSummary};
use briareus_core::json::Json;
use briareus_core::models::RuntimeChoice;
use windows::Win32::Foundation::{HWND, POINT};

/// The glyph before an errand's label (C `screen_pulls_action_icon`).
pub(crate) fn action_icon(_id: &str) -> &'static str {
    ""
}

/// Asks what an errand needs before it starts: its input and, where it offers one, the runtime. `None` when cancelled
/// (C `screen_pulls_action_prompt`, which returned false). The caller re-checks it is still on top afterwards.
pub(crate) fn action_prompt(_cx: &Cx, _repo: &str, _a: &BoardAction, _number: i32) -> Option<(Option<String>, Option<RuntimeChoice>)> {
    None
}

/// The errands offered under a pull request (C `screen_pulls_row_actions`).
pub(crate) fn row_actions(_catalog: &Json, _pull: Option<&PullSummary>, _failed_checks: i32) -> Vec<BoardAction> {
    Vec::new()
}

/// From a start's failed completion: a code review refused at the project's round limit asks whether to run one more
/// round and, on a yes while the screen is still on top of its pane on the same connection, sends `req` once more with
/// `continueReview`, completing through `done` (with `tag`). The handle, for the caller's slot, when sent
/// (C `screen_pulls_another_round`).
pub(crate) fn another_round(_cx: &Cx, _dialog_open: &mut bool, _req: &Request, _tag: i32, _done: impl FnOnce(Request) + 'static) -> Option<RequestHandle> {
    None
}

/// The GitHub login the review list is for (C `screen_pulls_github_login`).
pub(crate) fn github_login() -> Option<String> {
    None
}

/// Asks for the GitHub login; true when it changed (C `screen_pulls_github_login_ask`).
pub(crate) fn github_login_ask() -> bool {
    false
}

/// The assignees menu at `pt`: the fields to save, or `None` (C `screen_pulls_assignees_edit`).
pub(crate) fn assignees_edit(_hwnd: HWND, _pt: POINT, _assignees: &[String], _number: i32) -> Option<Json> {
    None
}

/// The labels editor: the fields to save, or `None` (C `screen_pulls_labels_edit`).
pub(crate) fn labels_edit(_labels: &[PullLabel], _number: i32) -> Option<Json> {
    None
}

/// The title and description editor for `what` ("issue", "pull request"): the fields to save, or `None`
/// (C `screen_pulls_details_edit`).
pub(crate) fn details_edit(_what: &str, _number: i32, _title: &str, _body: &str) -> Option<Json> {
    None
}
