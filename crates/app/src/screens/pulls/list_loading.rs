//! Port of app/screen_pulls_list_loading.c: reading the board (`pulls`), its shared cooldown and retry, the runs, the
//! issue statuses, and the board's starts and merges.

use super::actions::another_round;
use super::internal::*;
use super::list::saved_issue_key;
use super::list::issue_project_status;
use super::list_header::{number_key, stack_filter_passes};
use super::list_issues::issue_pages_reset;
use crate::app;
use crate::common::{Poller, now_seconds, pulls_note_failure, pulls_note_success, pulls_retry_deadline, pulls_sync_time};
use crate::screens::Cx;
use crate::store::{self, Request, Slot, request_error_into};
use briareus_core::api::{ApiClient, ApiErrorKind};
use briareus_core::board::{
    BoardAction, BoardFilter, board_action_arguments, board_action_operation, board_action_timeout_ms, board_filter_opening,
    board_filter_passes, board_link_is_foreign, issue_summaries_parse, pull_board_row, pull_checks_failed, pull_conflicting,
    pull_summaries_parse,
};
use briareus_core::json::Json;
use briareus_core::models::{RuntimeChoice, Session, sessions_parse};
use std::sync::Arc;
use windows::Win32::UI::WindowsAndMessaging::{KillTimer, SetTimer, USER_TIMER_MAXIMUM};

// ACT_PULL_ACTION's argument: row * stride + errand

/// The connection requests go out on now (C `g_store.client`, which a `Request` carried as `req->client`).
pub(crate) fn current_client() -> Option<Arc<ApiClient>> {
    store::with_store(|s| s.client.clone())
}

/// Whether `client`, the one a request went out on, is still the store's (C `req->client == g_store.client`).
pub(crate) fn same_client(client: &Option<Arc<ApiClient>>) -> bool {
    store::with_store(|s| match (client, &s.client) {
        (Some(a), Some(b)) => Arc::ptr_eq(a, b),
        (None, None) => true,
        _ => false,
    })
}

fn poller_hwnd(poller: &Poller) -> Option<windows::Win32::Foundation::HWND> {
    poller.pane.as_ref().and_then(|p| p.upgrade()).map(|p| p.hwnd())
}

// A list deadline must not replace the timer for sessions/actions and issue details.

/// Disarms the list's retry timer (C `screen_pulls_list_retry_stop`).
pub(crate) fn list_retry_stop(poller: &mut Poller, armed: &mut bool) {
    if let Some(hwnd) = poller_hwnd(poller) {
        // SAFETY: the retry timer this module set on the poller's pane window.
        let _ = unsafe { KillTimer(Some(hwnd), TIMER_LIST_RETRY) };
    }
    *armed = false;
}

/// Arms a one-shot TIMER_LIST_RETRY for the repository's shared cooldown deadline, on the poller's pane
/// (C `screen_pulls_list_retry_arm`).
pub(crate) fn list_retry_arm(poller: &mut Poller, armed: &mut bool, repo: &str) {
    list_retry_stop(poller, armed);
    let seconds = pulls_retry_deadline(repo) - now_seconds();
    if !poller.running || !store::supports("pulls") || seconds <= 0 {
        return;
    }
    let Some(hwnd) = poller_hwnd(poller) else { return };
    // Win32 caps timer intervals; long deadlines are checked again when the timer fires.
    let delay = if seconds > (USER_TIMER_MAXIMUM / 1000) as i64 { USER_TIMER_MAXIMUM } else { (seconds * 1000) as u32 };
    // SAFETY: a timer on the poller's pane window, killed by `list_retry_stop`.
    *armed = unsafe { SetTimer(Some(hwnd), TIMER_LIST_RETRY, delay, None) } != 0;
}

/// True when `id` is the retry timer and the list should be read now (C `screen_pulls_list_retry_fired`).
pub(crate) fn list_retry_fired(poller: &mut Poller, armed: &mut bool, repo: &str, id: usize, paused: bool) -> bool {
    if id != TIMER_LIST_RETRY || !*armed {
        return false;
    }
    list_retry_stop(poller, armed);
    if !poller.running || !store::supports("pulls") {
        return false;
    }
    if now_seconds() < pulls_retry_deadline(repo) {
        list_retry_arm(poller, armed, repo);
        return false;
    }
    let pane = poller.pane.as_ref().and_then(|p| p.upgrade());
    if let Some(pane) = &pane {
        pane.header_changed();
    }
    if !store::with_store(|s| s.active) || paused {
        if let Some(pane) = &pane {
            // SAFETY: as in `list_retry_arm`.
            *armed = unsafe { SetTimer(Some(pane.hwnd()), TIMER_LIST_RETRY, 2000, None) } != 0;
        }
        return false;
    }
    true
}

fn status_note(s: &mut PullsScreen, number: i32, issue: &Json) {
    let st = issue_project_status(issue).unwrap_or("").to_string();
    s.issue_status.set_str(&number_key(number), Some(&st));
}

/// What was saved of the linked issues not known yet, so the statuses show before they are read again.
fn status_restore(s: &mut PullsScreen) {
    let cache = store::with_store(|st| st.cache.clone());
    let mut found = Vec::new();
    for pull in &s.pulls {
        for l in &pull.issues {
            let known = board_link_is_foreign(l, &s.project.repo) || s.issue_status.get(&number_key(l.number)).str().is_some();
            if known {
                continue;
            }
            if let Some(saved) = cache.as_ref().and_then(|c| c.value(&saved_issue_key(&s.project.repo, l.number))) {
                found.push((l.number, saved));
            }
        }
    }
    for (number, saved) in found {
        status_note(s, number, saved.get("issue"));
    }
}

fn status_done(s: &mut PullsScreen, cx: &Cx, req: Request, client: &Option<Arc<ApiClient>>) {
    s.req_status = None;
    if !same_client(client) || !store::supports(&req.operation) {
        return;
    }
    let number = req.args.get("issue").int_or(0);
    // Throttling stops the round and leaves this issue unread, so it and the remaining reads wait for the
    // next poll rather than hitting the limit again.
    if req.error.as_ref().is_some_and(|e| e.kind == ApiErrorKind::Http && e.status == 429) {
        return;
    }
    s.status_read.set_bool(&number_key(number), true);
    if req.ok {
        let result = req.result.clone().unwrap_or_default();
        status_note(s, number, result.get("issue"));
        if let Some(cache) = store::with_store(|st| st.cache.clone()) {
            cache.store(&result, &saved_issue_key(&s.project.repo, number));
        }
        cx.relayout();
    }
    status_next(s, cx);
}

/// Reads the next linked issue not read this visit: those of the rows the filters show first, then the rest.
fn status_next(s: &mut PullsScreen, cx: &Cx) {
    if store::is_pending(&s.req_status) || !s.shown || !store::supports("issue") {
        return;
    }
    let mut next = 0;
    for pass in 0..2 {
        for (i, pull) in s.pulls.iter().enumerate() {
            if pass == 0 && (!board_filter_passes(&s.pull_filter, &pull_board_row(pull), None) || !stack_filter_passes(s, i)) {
                continue;
            }
            if let Some(l) = pull
                .issues
                .iter()
                .find(|l| !board_link_is_foreign(l, &s.project.repo) && s.status_read.get(&number_key(l.number)).is_null())
            {
                next = l.number;
                break;
            }
        }
        if next != 0 {
            break;
        }
    }
    if next == 0 {
        return;
    }
    let mut a = Json::object();
    a.set_num("issue", next as f64);
    a.set_str("repo", Some(&s.project.repo));
    let client = current_client();
    let done = cx.deliver(move |s: &mut PullsScreen, cx: &Cx, req: Request| status_done(s, cx, req, &client));
    s.req_status = Some(store::call("issue", a, 0, done));
}

fn pulls_show(s: &mut PullsScreen, result: &Json, saved: bool) {
    s.board = result.clone();
    s.synced_at = pulls_sync_time(result, saved, now_seconds());
    if !saved {
        s.board.set_num("_receivedAt", now_seconds() as f64);
    }
    s.pulls = pull_summaries_parse(result.get("pulls"));
    s.issues = issue_summaries_parse(result.get("issues"));
    if let Some(b) = s.board_tab.as_mut() {
        b.set_pulls(s.issues.clone(), s.pulls.clone());
    }
    // A saved board may be out of date about who has something open, so the server's first answer
    // opens the board again, unless the pickers were touched meanwhile.
    if s.has_opening {
        let rows: Vec<_> = s.pulls.iter().map(pull_board_row).collect();
        let filter = board_filter_opening(result.get("author").str_or(""), &rows);
        if s.pull_filter == s.opening {
            s.pull_filter = filter.clone();
        }
        if saved {
            s.opening = filter;
        } else {
            s.has_opening = false;
            s.opening = BoardFilter::default();
        }
    }
    if s.tab == TAB_ISSUES && s.issues.is_empty() && !result.get("issuesError").is_set() {
        s.tab = TAB_PULLS;
    }
    status_restore(s);
    s.loaded = true;
}

/// Reads `pulls` for `repo` (past the server's cache when `fresh`) into `slot`, unless the shared cooldown holds it
/// back; true when sent. The shared list read gate also covers the older-server retry without refreshing ancillary
/// reads twice (C `screen_pulls_pulls_read`).
pub(crate) fn pulls_read(repo: &str, fresh: bool, done: impl FnOnce(Request) + 'static, slot: &mut Slot) -> bool {
    if store::is_pending(slot) || !store::supports("pulls") || now_seconds() < pulls_retry_deadline(repo) {
        return false;
    }
    let mut args = Json::object();
    args.set_str("repo", Some(repo));
    if fresh {
        args.set_str("fresh", Some("1"));
    }
    *slot = Some(store::call("pulls", args, 0, done));
    true
}

/// The board's own [`pulls_read`], completing in [`pulls_done`].
pub(crate) fn board_pulls_read(s: &mut PullsScreen, cx: &Cx, fresh: bool) -> bool {
    let client = current_client();
    let done = cx.deliver(move |s: &mut PullsScreen, cx: &Cx, req: Request| pulls_done(s, cx, req, &client));
    let repo = s.project.repo.clone();
    pulls_read(&repo, fresh, done, &mut s.req)
}

/// C `screen_pulls_pulls_done`.
fn pulls_done(s: &mut PullsScreen, cx: &Cx, req: Request, client: &Option<Arc<ApiClient>>) {
    s.req = None;
    if !same_client(client) || !store::supports(&req.operation) {
        s.poller.finished(false, -1.0);
        return;
    }
    if req.ok {
        pulls_note_success(&s.project.repo);
    }
    if !req.ok {
        // A server from before `fresh` refuses the argument it does not know.
        let old_server = req.error.as_ref().is_some_and(|e| e.kind == ApiErrorKind::Http && e.status == 400);
        if old_server && !req.args.get("fresh").is_null() {
            if !board_pulls_read(s, cx, false) {
                s.poller.finished(false, -1.0);
            }
            return;
        }
        if let Some(e) = &req.error {
            pulls_note_failure(&s.project.repo, e, now_seconds());
        }
        request_error_into(&mut s.error, &req);
        s.loaded = true;
    } else if s.fresh_pending {
        // A write or refresh requested a newer snapshot while this read was in flight.
        if board_pulls_read(s, cx, true) {
            s.fresh_pending = false;
            return;
        }
    } else {
        pulls_show(s, req.result.as_ref().unwrap_or(&Json::Null), false);
        s.error = None;
        if let Some(cache) = store::with_store(|st| st.cache.clone()) {
            cache.store(&s.board, &format!("pulls:{}", s.project.repo));
        }
        status_next(s, cx);
    }
    if !s.list_retry_read {
        s.poller.finished(false, -1.0);
    }
    s.list_retry_read = false;
    list_retry_arm(&mut s.poller, &mut s.list_retry_armed, &s.project.repo);
    cx.relayout();
    cx.header_changed();
}

fn board_actions_done(s: &mut PullsScreen, cx: &Cx, req: Request, client: &Option<Arc<ApiClient>>) {
    s.req_actions = None;
    if !same_client(client) || !store::supports(&req.operation) || !req.ok {
        return;
    }
    let result = req.result.unwrap_or_default();
    s.catalog = result.get("actions").clone();
    if let Some(cache) = store::with_store(|st| st.cache.clone()) {
        cache.store(&result, "actions");
    }
    cx.relayout();
}

fn runs_done(s: &mut PullsScreen, cx: &Cx, req: Request, client: &Option<Arc<ApiClient>>) {
    s.req_runs = None;
    if !same_client(client) || !store::supports(&req.operation) || !req.ok {
        return;
    }
    let Some(all) = req.result.as_ref().and_then(sessions_parse) else { return };
    s.runs = all;
    cx.relayout();
    // The header counts the project's sessions.
    cx.header_changed();
}

fn runs_load(s: &mut PullsScreen, cx: &Cx) {
    let mut a = Json::object();
    a.set_str("repo", Some(&s.project.repo));
    let client = current_client();
    let done = cx.deliver(move |s: &mut PullsScreen, cx: &Cx, req: Request| runs_done(s, cx, req, &client));
    s.req_runs = Some(store::call("sessions", a, 0, done));
}

/// How many of the project's conversations work on pull request `number` (C `screen_pulls_runs_on`).
pub(crate) fn runs_on(s: &PullsScreen, number: i32) -> usize {
    s.runs.iter().filter(|r| r.pull_number() == number).count()
}

/// Whether one of them is under way (C `screen_pulls_run_active_on`).
pub(crate) fn run_active_on(s: &PullsScreen, number: i32) -> bool {
    s.runs.iter().any(|r| r.pull_number() == number && r.is_active())
}

/// Whether a code review of it is under way.
pub(crate) fn review_active_on(s: &PullsScreen, number: i32) -> bool {
    s.runs.iter().any(|r| r.pull_number() == number && r.is_active() && r.raw.get("activity").str() == Some("review"))
}

/// Reads the board (the saved one first), the errands' catalog and the project's conversations
/// (C `screen_pulls_pulls_load`).
pub(crate) fn pulls_load(s: &mut PullsScreen, cx: &Cx, fresh: bool) {
    let cache = store::with_store(|st| st.cache.clone());
    if !s.loaded {
        if let Some(saved) = cache.as_ref().and_then(|c| c.value(&format!("pulls:{}", s.project.repo))) {
            pulls_show(s, &saved, true);
            cx.relayout();
        }
        if s.catalog.count() == 0
            && let Some(acts) = cache.as_ref().and_then(|c| c.value("actions"))
        {
            s.catalog = acts.get("actions").clone();
        }
    }
    s.fresh_pending = s.fresh_pending || fresh;
    let fresh = s.fresh_pending;
    if board_pulls_read(s, cx, fresh) {
        s.fresh_pending = false;
    } else {
        s.poller.finished(false, -1.0);
    }
    list_retry_arm(&mut s.poller, &mut s.list_retry_armed, &s.project.repo);
    if store::can_manage() && store::supports("actions") && !store::is_pending(&s.req_actions) {
        let client = current_client();
        let done = cx.deliver(move |s: &mut PullsScreen, cx: &Cx, req: Request| board_actions_done(s, cx, req, &client));
        s.req_actions = Some(store::call("actions", Json::object(), 0, done));
    }
    if store::supports("sessions") && !store::is_pending(&s.req_runs) {
        runs_load(s, cx);
    }
}

/// A refresh of the board's own tabs: an uncertain start is checked by reading the list again, past the server's
/// cache, with the statuses and the issue pages read again after it (C `pulls_refresh`'s list part).
pub(crate) fn pulls_refresh_list(s: &mut PullsScreen, cx: &Cx) {
    // Refreshing is how an uncertain start is checked: its conversation is listed in the project if it began.
    s.uncertain = false;
    s.write_error = None;
    s.req_status = None;
    s.status_read = Json::object();
    issue_pages_reset(s);
    pulls_load(s, cx, true);
}

fn device_id() -> String {
    store::with_store(|st| st.device.id.clone())
}

fn board_start_done(s: &mut PullsScreen, cx: &Cx, req: Request, client: &Option<Arc<ApiClient>>) {
    s.req_start = None;
    s.busy = false;
    if !same_client(client) || s.start_device.as_deref() != Some(device_id().as_str()) {
        cx.relayout();
        return;
    }
    if req.args.get("repo").str() != Some(s.project.repo.as_str()) || !store::can_manage() {
        cx.relayout();
        return;
    }
    if req.ok {
        s.write_error = None;
        // The list stays shown; the new session joins the runs counted on its pull request, at once from the answer,
        // so the row says what the click did before the sessions are read again.
        if store::supports("sessions") {
            if let Some(started) = req.result.as_ref().and_then(|r| Session::parse(r.get("session"))) {
                s.runs.retain(|r| r.id() != started.id());
                s.runs.push(started);
            }
            s.req_runs = None;
            runs_load(s, cx);
        }
    } else {
        request_error_into(&mut s.write_error, &req);
        // A refusal is definite; anything else may have started the session.
        if req.outcome_unknown() {
            s.uncertain = true;
        }
    }
    cx.relayout();
    let again = current_client();
    let done = cx.deliver(move |s: &mut PullsScreen, cx: &Cx, req: Request| board_start_done(s, cx, req, &again));
    if let Some(handle) = another_round(cx, &mut s.dialog_open, &req, 0, done) {
        s.req_start = Some(handle);
        s.busy = true;
        s.start_device = Some(device_id());
        cx.relayout();
    }
}

/// Starts errand `action` on pull request `number` (its head `branch`), with the `input` and `runtime` its prompt
/// asked for; a restricted CLI's errand needs a runtime (C `screen_pulls_board_start`).
pub(crate) fn board_start(
    s: &mut PullsScreen,
    cx: &Cx,
    number: i32,
    branch: &str,
    action: &BoardAction,
    input: Option<&str>,
    runtime: Option<&RuntimeChoice>,
) {
    if s.busy || s.uncertain || !store::can_manage() || branch.is_empty() {
        return;
    }
    if action.binary.as_deref().is_some_and(|b| !b.is_empty()) && runtime.is_none() {
        return;
    }
    s.start_device = Some(device_id());
    s.busy = true;
    s.starting_number = number;
    s.starting_id = Some(action.id.clone());
    let op = board_action_operation(action);
    let mut args = board_action_arguments(action, &s.project.repo, number, Some(branch), input);
    if let Some(rt) = runtime.filter(|rt| rt.provider_id != 0) {
        args.merge(&rt.arguments());
    }
    let client = current_client();
    let done = cx.deliver(move |s: &mut PullsScreen, cx: &Cx, req: Request| board_start_done(s, cx, req, &client));
    s.req_start = Some(store::call(op, args, board_action_timeout_ms(action), done));
    cx.relayout();
}

// Merging from the board: the row has no head commit, and the server merges only the head that was read, so the
// pull request is read first and merged at the head that read returns.
fn board_merge_done(s: &mut PullsScreen, cx: &Cx, req: Request) {
    s.req_merge = None;
    s.merging_number = 0;
    if !req.ok {
        let t = req.error_text();
        s.write_error = Some(if req.outcome_unknown() {
            format!("{t} The merge may still have completed; refresh before trying again.")
        } else {
            t
        });
    } else {
        s.write_error = None;
        if req.result.as_ref().is_some_and(|r| r.get("status").str() == Some("pending")) {
            s.write_error =
                Some("GitHub accepted the merge and is still finishing it; the pull request leaves the list once it lands.".to_string());
        }
    }
    pulls_load(s, cx, true);
    cx.relayout();
}

fn board_merge_read_done(s: &mut PullsScreen, cx: &Cx, req: Request) {
    s.req_merge = None;
    let result = req.result.clone().unwrap_or_default();
    let pr = result.get("pr");
    let (head, base_ref) = (pr.get("headSha").str(), pr.get("baseRef").str());
    let open = pr.get("state").str() == Some("open");
    let (Some(head), Some(base_ref), true, true) = (head, base_ref, open, req.ok) else {
        if !req.ok {
            request_error_into(&mut s.write_error, &req);
        } else {
            let why = if open { "The server did not say which commit to merge." } else { "This pull request is no longer open." };
            s.write_error = Some(why.to_string());
        }
        s.merging_number = 0;
        cx.relayout();
        return;
    };
    let mut args = Json::object();
    args.set_str("repo", Some(&s.project.repo));
    args.set_num("pr", s.merging_number as f64);
    args.set_str("headSha", Some(head));
    args.set_str("baseRef", Some(base_ref));
    args.set_str("method", Some("squash"));
    let done = cx.deliver(|s: &mut PullsScreen, cx: &Cx, req: Request| board_merge_done(s, cx, req));
    s.req_merge = Some(store::call("merge_pull", args, 0, done));
}

/// ↳ Merge on row `index`: asked first, then read for its head and squash-merged (C `screen_pulls_board_merge`).
pub(crate) fn board_merge(s: &mut PullsScreen, cx: &Cx, index: usize) {
    if index >= s.pulls.len() || s.merging_number != 0 || s.busy {
        return;
    }
    let pull = &s.pulls[index];
    let number = pull.number;
    let base = if pull.base_branch.is_empty() { "its base branch" } else { pull.base_branch.as_str() };
    let mut msg = format!("\u{201C}{}\u{201D} is squash-merged into {base} on GitHub.", pull.title);
    if pull_conflicting(pull) {
        msg.push_str("\n\nThis branch has conflicts that must be resolved before it can merge.");
    }
    if pull_checks_failed(pull) {
        msg.push_str("\n\nSome checks failed.");
    } else if matches!(pull.checks.as_deref(), Some("pending" | "expected")) {
        msg.push_str("\n\nSome checks are still running.");
    }
    let title = format!("Merge #{number}?");
    s.dialog_open = true;
    let ok = app::confirm(&title, &msg, Some("Merge"), true);
    s.dialog_open = false;
    if !ok || s.merging_number != 0 {
        return;
    }
    s.merging_number = number;
    s.write_error = None;
    let mut args = Json::object();
    args.set_str("repo", Some(&s.project.repo));
    args.set_num("pr", number as f64);
    let done = cx.deliver(|s: &mut PullsScreen, cx: &Cx, req: Request| board_merge_read_done(s, cx, req));
    s.req_merge = Some(store::call("pull", args, 0, done));
    cx.relayout();
}
