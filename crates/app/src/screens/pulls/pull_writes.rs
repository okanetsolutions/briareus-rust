//! Port of app/screen_pulls_pull_writes.c: the pull request's writes: an errand's start, the merge, an edit of its
//! title, description, labels or assignees, and an update of its branch from its base. None is retried.

use super::actions::another_round;
use super::internal::*;
use super::pull_loading::{current_client, pull_load, save_pull, same_client, send, sessions_read};
use crate::app;
use crate::screens::Cx;
use crate::store::{self, Request, with_store};
use briareus_core::api::ApiClient;
use briareus_core::board::{BoardAction, board_action_arguments, board_action_operation, board_action_timeout_ms};
use briareus_core::json::{Json, NULL};
use briareus_core::models::RuntimeChoice;
use std::sync::Arc;

fn device_id() -> String {
    with_store(|s| s.device.id.clone())
}

fn start_done(s: &mut PullScreen, cx: &Cx, req: Request, client: Option<Arc<ApiClient>>) {
    s.busy = false;
    if !same_client(&client) || s.start_device.as_deref() != Some(device_id().as_str()) {
        cx.relayout();
        return;
    }
    if req.args.get("repo").str() != Some(s.project.repo.as_str()) || !store::can_manage() {
        cx.relayout();
        return;
    }
    if req.ok {
        s.write_error = None;
        // The pull request stays shown; the new session joins its runs.
        if store::supports("sessions") {
            s.req_sessions = None;
            sessions_read(s, cx);
        }
    } else {
        store::request_error_into(&mut s.write_error, &req);
        // A refusal is definite; anything else may have started the session.
        if req.outcome_unknown() {
            s.uncertain = true;
        }
    }
    cx.relayout();
    let again = current_client();
    let done = cx.deliver(move |s: &mut PullScreen, cx, req: Request| {
        s.req_start = None;
        start_done(s, cx, req, again);
    });
    if let Some(handle) = another_round(cx, &mut s.dialog_open, &req, TAG_START, done) {
        s.req_start = Some(handle);
        s.busy = true;
        s.start_device = Some(device_id());
        cx.relayout();
    }
}

/// Starts an errand on the pull request's branch, with its input and runtime (C `screen_pulls_start_action`).
pub(crate) fn start_action(s: &mut PullScreen, cx: &Cx, action: &BoardAction, input: Option<&str>, runtime: Option<&RuntimeChoice>) {
    let Some(branch) = s.pr.get("headRef").str().map(str::to_string) else { return };
    if s.busy || s.uncertain || !store::can_manage() {
        return;
    }
    if action.binary.as_deref().is_some_and(|b| !b.is_empty()) && runtime.is_none() {
        return;
    }
    s.start_device = Some(device_id());
    s.busy = true;
    let op = board_action_operation(action);
    let mut args = board_action_arguments(action, &s.project.repo, s.number, Some(&branch), input);
    if let Some(runtime) = runtime.filter(|r| r.provider_id != 0) {
        args.merge(&runtime.arguments());
    }
    let client = current_client();
    s.req_start = Some(send(
        op,
        args,
        board_action_timeout_ms(action),
        TAG_START,
        cx.deliver(move |s: &mut PullScreen, cx, req: Request| {
            s.req_start = None;
            start_done(s, cx, req, client);
        }),
    ));
    cx.relayout();
}

fn merge_done(s: &mut PullScreen, cx: &Cx, req: Request) {
    s.merging = false;
    if !req.ok {
        let t = req.error_text();
        s.merge_error = Some(if !req.outcome_unknown() {
            t
        } else {
            format!("{t} The merge may still have completed; check the state above before trying again.")
        });
    } else {
        s.merge_error = None;
    }
    s.req_pull = None;
    pull_load(s, cx);
    cx.relayout();
}

/// Merges it at the head last read, with `method` (C `screen_pulls_merge`).
pub(crate) fn merge(s: &mut PullScreen, cx: &Cx, method: &str) {
    let (Some(head), Some(base_ref)) = (s.pr.get("headSha").str(), s.pr.get("baseRef").str()) else { return };
    if s.merging {
        return;
    }
    let mut args = Json::object();
    args.set_str("repo", Some(&s.project.repo));
    args.set_num("pr", s.number as f64);
    args.set_str("headSha", Some(head));
    args.set_str("baseRef", Some(base_ref));
    args.set_str("method", Some(method));
    s.merging = true;
    s.merge_error = None;
    s.req_merge = Some(send(
        "merge_pull",
        args,
        0,
        TAG_MERGE,
        cx.deliver(|s: &mut PullScreen, cx, req: Request| {
            s.req_merge = None;
            merge_done(s, cx, req);
        }),
    ));
    cx.relayout();
}

fn edit_done(s: &mut PullScreen, cx: &Cx, req: Request) {
    s.editing = false;
    if req.ok {
        s.edit_error = None;
        // The title and description show as saved at once; the labels and assignees come back with the board's row.
        let pr = req.result.as_ref().unwrap_or(&NULL).get("pr");
        let (title, body) = (pr.get("title").dup_str(), pr.get("body").dup_str());
        if let Some(title) = &title
            && s.pr.is_object()
        {
            s.pr.set_str("title", Some(title));
        }
        if let Some(body) = body
            && req.args.has_key("body")
        {
            if s.pr.get("body").str().is_some() {
                s.pr.set_str("body", Some(&body));
            }
            s.body = Some(body);
        }
        save_pull(s);
    } else {
        // An edit sets what it names, so trying again is safe.
        store::request_error_into(&mut s.edit_error, &req);
    }
    s.req_pull = None;
    pull_load(s, cx);
    cx.relayout();
}

/// Sends `fields` as an edit of this pull request (C `screen_pulls_pull_edit`).
pub(crate) fn pull_edit(s: &mut PullScreen, cx: &Cx, fields: Option<Json>) {
    let Some(mut fields) = fields else { return };
    if s.editing {
        return;
    }
    s.editing = true;
    s.edit_error = None;
    fields.set_str("repo", Some(&s.project.repo));
    fields.set_num("pr", s.number as f64);
    s.req_edit = Some(send(
        "update_pull",
        fields,
        0,
        TAG_EDIT,
        cx.deliver(|s: &mut PullScreen, cx, req: Request| {
            s.req_edit = None;
            edit_done(s, cx, req);
        }),
    ));
    cx.relayout();
}

fn update_branch_done(s: &mut PullScreen, cx: &Cx, req: Request) {
    s.updating_branch = false;
    if req.ok {
        s.merge_error = None;
        let base_ref = req.args.get("baseRef").str().unwrap_or("the base");
        s.branch_note = Some(format!("GitHub is merging {base_ref} into this branch; its new commit and checks show once it has."));
    } else {
        s.branch_note = None;
        let t = req.error_text();
        s.merge_error = Some(if !req.outcome_unknown() {
            t
        } else {
            format!("{t} The update may still have been made; refresh before trying again.")
        });
    }
    s.req_pull = None;
    pull_load(s, cx);
    cx.relayout();
}

/// Merges the base into the branch on GitHub, at the head and base last read, once asked (C `screen_pulls_update_branch`).
pub(crate) fn update_branch(s: &mut PullScreen, cx: &Cx) {
    let (Some(_), Some(base_ref)) = (s.pr.get("headSha").str(), s.pr.get("baseRef").str()) else { return };
    if s.updating_branch || s.merging {
        return;
    }
    let title = format!("Update the branch of #{}?", s.number);
    let message = format!(
        "GitHub merges the latest changes from {base_ref} into {}, as a new commit on the branch. A session working on it needs to pull before it pushes again.",
        s.pr.get("headRef").str().unwrap_or("its branch")
    );
    s.dialog_open = true;
    let ok = app::confirm(&title, &message, Some("Update branch"), false);
    s.dialog_open = false;
    // The pull request may have been read again while the dialog was open.
    let (Some(head), Some(base_ref)) = (s.pr.get("headSha").str(), s.pr.get("baseRef").str()) else { return };
    if !ok || s.updating_branch {
        return;
    }
    let mut args = Json::object();
    args.set_str("repo", Some(&s.project.repo));
    args.set_num("pr", s.number as f64);
    args.set_str("headSha", Some(head));
    args.set_str("baseRef", Some(base_ref));
    s.updating_branch = true;
    s.merge_error = None;
    s.branch_note = None;
    s.req_update_branch = Some(send(
        "update_pull_branch",
        args,
        0,
        TAG_UPDATE_BRANCH,
        cx.deliver(|s: &mut PullScreen, cx, req: Request| {
            s.req_update_branch = None;
            update_branch_done(s, cx, req);
        }),
    ));
    cx.relayout();
}
