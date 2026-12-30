//! Port of app/screen_pulls_pull_loading.c: reading the pull request, its board row, catalog, sessions, description and
//! conversation, and what of them is saved.

use super::actions::row_actions;
use super::internal::*;
use super::list_loading::pulls_read;
use super::pull_details::{pull_details_load, pull_details_reset};
use super::pull_issue_projects::issue_projects_load;
use super::pull_preview::run_resume;
use super::pull_reviews::reviews_load;
use crate::common::{now_seconds, pulls_note_failure, pulls_note_success};
use crate::screens::Cx;
use crate::store::{self, Request, RequestOptions, with_store};
use briareus_core::api::ApiClient;
use briareus_core::board::{
    PullSummary, pull_summaries_parse, pull_summary_parse, stack_position_branches, stack_position_json, stack_position_parse,
    stack_position_restore,
};
use briareus_core::json::{Json, NULL};
use briareus_core::models::sessions_parse;
use std::sync::Arc;

/// The board's row for it: the one read this visit, else the one it was opened with (C `screen_pulls_board_row`).
pub(crate) fn board_row(s: &PullScreen) -> Option<&PullSummary> {
    if s.row_read { s.row.as_ref() } else { s.row.as_ref().or(s.summary.as_ref()) }
}

/// Whether it is open: its own read's state, or while unread whether the board lists it (C `screen_pulls_is_open`).
pub(crate) fn is_open(s: &PullScreen) -> bool {
    if s.pr.is_null() { board_row(s).is_some() } else { s.pr.get("state").str() == Some("open") }
}

// MARK: - Shared helpers of the pull request's modules

/// The connection a request goes out on now (C `g_store.client`), to tell its answer from another connection's.
pub(crate) fn current_client() -> Option<Arc<ApiClient>> {
    with_store(|s| s.client.clone())
}

/// Whether `client` is still the store's connection (C `req->client == g_store.client`).
pub(crate) fn same_client(client: &Option<Arc<ApiClient>>) -> bool {
    with_store(|s| match (client, s.client.as_ref()) {
        (Some(a), Some(b)) => Arc::ptr_eq(a, b),
        (None, None) => true,
        _ => false,
    })
}

/// C `store_call(op, args, timeout, s, done, tag, &slot)`.
pub(crate) fn send(op: &str, args: Json, timeout_ms: i32, tag: i32, done: impl FnOnce(Request) + 'static) -> store::RequestHandle {
    store::call_with(op, args, timeout_ms, RequestOptions { tag, ..Default::default() }, done)
}

/// C `cache_store(g_store.cache, value, key)`.
pub(crate) fn cache_store(value: &Json, key: &str) {
    if let Some(cache) = with_store(|s| s.cache.clone()) {
        cache.store(value, key);
    }
}

/// C `cache_value(g_store.cache, key)`.
pub(crate) fn cache_value(key: &str) -> Option<Json> {
    with_store(|s| s.cache.clone()).and_then(|c| c.value(key))
}

/// `{repo, pr}`, the arguments of the pull request's own reads.
pub(crate) fn pull_args(s: &PullScreen) -> Json {
    let mut args = Json::object();
    args.set_str("repo", Some(&s.project.repo));
    args.set_num("pr", s.number as f64);
    args
}

fn saved_key(s: &PullScreen) -> String {
    format!("pull:{}#{}", s.project.repo, s.number)
}

/// Saves what was read of it, so it opens with it next time (C `screen_pulls_save_pull`).
pub(crate) fn save_pull(s: &PullScreen) {
    if s.pr.is_null() {
        return;
    }
    let mut saved = Json::object();
    saved.set("pr", s.pr.clone());
    saved.set("row", board_row(s).map_or(Json::Null, |row| row.raw.clone()));
    saved.set("stack", s.stack.as_ref().map_or(Json::Null, stack_position_json));
    if let Some(body) = &s.body {
        saved.set_str("body", Some(body));
    }
    if let Some(author) = &s.body_author {
        saved.set_str("bodyAuthor", Some(author));
    }
    cache_store(&saved, &saved_key(s));
}

/// The errands under the pull request, from the catalog and its row (C `rebuild_actions`).
fn rebuild_actions(s: &mut PullScreen) {
    s.actions.clear();
    if !is_open(s) || s.pr.get("headRef").str().is_none() {
        return;
    }
    let failed = s.pr.get("checks").get("failed").int_or(0);
    let mut actions = row_actions(&s.catalog, board_row(s), failed);
    // ▶ Run is the Run tab here.
    if let Some(i) = actions.iter().position(|a| a.id == "run") {
        actions.remove(i);
    }
    s.actions = actions;
}

fn pull_finish_poll(s: &mut PullScreen, cx: &Cx) {
    if s.req_pull.is_some() {
        return;
    }
    rebuild_actions(s);
    save_pull(s);
    s.poller.finished(s.error.is_some(), -1.0);
    cx.relayout();
}

fn body_done(s: &mut PullScreen, cx: &Cx, req: Request) {
    s.body_read = true;
    if req.ok {
        let pr = req.result.as_ref().unwrap_or(&NULL).get("pr");
        s.body = Some(pr.get("body").str_or("").to_string());
        if let Some(author) = pr.get("author").str() {
            s.body_author = Some(author.to_string());
        }
        save_pull(s);
    }
    cx.relayout();
}

fn conv_done(s: &mut PullScreen, cx: &Cx, req: Request) {
    let Some(k) = CONV_FEED_KINDS.iter().position(|f| f.op == req.operation) else { return };
    let f = &mut s.conv[k];
    if !req.ok {
        store::request_error_into(&mut f.error, &req);
        f.incoming = None;
        f.read = true;
        cx.relayout();
        return;
    }
    let result = req.result.as_ref().unwrap_or(&NULL);
    let incoming = f.incoming.get_or_insert_with(Json::array);
    for row in result.get(CONV_FEED_KINDS[k].field).items() {
        incoming.push(row.clone());
    }
    if let Some(next) = result.get("nextPage").num()
        && next > req.args.get("page").int_or(1) as f64
    {
        conv_page(s, cx, k, next as i32);
        return;
    }
    f.items = f.incoming.take();
    f.read = true;
    f.error = None;
    cx.relayout();
}

fn conv_page(s: &mut PullScreen, cx: &Cx, k: usize, page: i32) {
    let mut args = pull_args(s);
    args.set_num("page", page as f64);
    s.conv[k].req = Some(send(
        CONV_FEED_KINDS[k].op,
        args,
        0,
        TAG_CONV,
        cx.deliver(move |s: &mut PullScreen, cx, req: Request| {
            s.conv[k].req = None;
            conv_done(s, cx, req);
        }),
    ));
}

/// Reads the comments, reviews and line comments afresh; what was read stays shown until the new lists are in
/// (C `screen_pulls_conv_load`).
pub(crate) fn conv_load(s: &mut PullScreen, cx: &Cx) {
    for k in 0..CONV_FEEDS {
        if s.conv[k].req.is_some() || !store::supports(CONV_FEED_KINDS[k].op) {
            continue;
        }
        s.conv[k].incoming = Some(Json::array());
        conv_page(s, cx, k, 1);
    }
}

/// C `screen_pulls_conv_cancel`.
pub(crate) fn conv_cancel(s: &mut PullScreen) {
    for feed in &mut s.conv {
        feed.req = None;
    }
}

fn pull_done(s: &mut PullScreen, cx: &Cx, req: Request) {
    if !req.ok {
        store::request_error_into(&mut s.error, &req);
        pull_finish_poll(s, cx);
        return;
    }
    let pr = req.result.as_ref().unwrap_or(&NULL).get("pr");
    if !s.pr.is_null() && ["headSha", "baseRef"].iter().any(|key| pr.get(key).str() != s.pr.get(key).str()) {
        pull_details_reset(s);
    }
    s.pr = pr.clone();
    pull_details_load(s, cx);
    s.error = None;
    // The description is its own read, once per visit and on refresh.
    if s.pr.get("body").str().is_none() && !s.body_read && s.req_body.is_none() && store::supports("pull_description") {
        let args = pull_args(s);
        s.req_body = Some(send(
            "pull_description",
            args,
            0,
            TAG_BODY,
            cx.deliver(|s: &mut PullScreen, cx, req: Request| {
                s.req_body = None;
                body_done(s, cx, req);
            }),
        ));
    }
    issue_projects_load(s, cx);
    pull_finish_poll(s, cx);
}

fn rows_done(s: &mut PullScreen, cx: &Cx, req: Request, client: &Option<Arc<ApiClient>>) {
    if !same_client(client) || !store::supports(&req.operation) {
        return;
    }
    let repo = s.project.repo.clone();
    if req.ok {
        pulls_note_success(&repo);
    } else {
        if let Some(error) = &req.error {
            pulls_note_failure(&repo, error, now_seconds());
        }
        return;
    }
    // A pull request the board no longer lists has been merged or closed, and its row went with it.
    s.row = None;
    let result = req.result.as_ref().unwrap_or(&NULL);
    let rows = pull_summaries_parse(result.get("pulls"));
    if let Some(row) = rows.iter().find(|r| r.number == s.number) {
        s.row = Some(row.clone());
        // Its place in a stack, with the branches of the rows it is built on; a row no longer stacked drops the overview.
        let mut stack = stack_position_parse(row.raw.get("stack"), result.get("stacks"));
        if let Some(stack) = &mut stack {
            stack_position_branches(stack, &rows);
        }
        s.stack = stack;
    }
    s.row_read = true;
    rebuild_actions(s);
    issue_projects_load(s, cx);
    cx.relayout();
}

fn actions_done(s: &mut PullScreen, cx: &Cx, req: Request, client: &Option<Arc<ApiClient>>) {
    if !same_client(client) || !store::supports(&req.operation) || !req.ok {
        return;
    }
    let result = req.result.as_ref().unwrap_or(&NULL);
    s.catalog = result.get("actions").clone();
    cache_store(result, "actions");
    rebuild_actions(s);
    cx.relayout();
}

/// The project's sessions answered: the ones on this pull request are its runs (C `screen_pulls_sessions_done_pull`).
pub(crate) fn sessions_done_pull(s: &mut PullScreen, cx: &Cx, req: Request) {
    if !req.ok {
        return;
    }
    let Some(all) = sessions_parse(req.result.as_ref().unwrap_or(&NULL)) else { return };
    s.runs = all.into_iter().filter(|r| r.pull_number() == s.number).collect();
    s.runs_read = true;
    if s.run_pending {
        s.run_pending = false;
        run_resume(s, cx);
    }
    cx.relayout();
}

/// Reads the project's sessions into `req_sessions` (the C's repeated `store_call("sessions", ..)`).
pub(crate) fn sessions_read(s: &mut PullScreen, cx: &Cx) {
    let mut args = Json::object();
    args.set_str("repo", Some(&s.project.repo));
    s.req_sessions = Some(send(
        "sessions",
        args,
        0,
        TAG_SESSIONS,
        cx.deliver(|s: &mut PullScreen, cx, req: Request| {
            s.req_sessions = None;
            sessions_done_pull(s, cx, req);
        }),
    ));
}

/// Reads the pull request, what the board knows of it, the catalog and its sessions; what was saved shows meanwhile
/// (C `screen_pulls_pull_load`).
pub(crate) fn pull_load(s: &mut PullScreen, cx: &Cx) {
    reviews_load(s, cx, false);
    if s.pr.is_null() {
        if let Some(saved) = cache_value(&saved_key(s)) {
            s.pr = saved.get("pr").clone();
            if s.body.is_none()
                && let Some(body) = saved.get("body").str()
            {
                s.body = Some(body.to_string());
            }
            if s.body_author.is_none()
                && let Some(author) = saved.get("bodyAuthor").str()
            {
                s.body_author = Some(author.to_string());
            }
            if s.row.is_none() {
                s.row = pull_summary_parse(saved.get("row"));
            }
            if s.stack.is_none() {
                s.stack = stack_position_restore(saved.get("stack"));
            }
        }
        if s.catalog.count() == 0
            && let Some(acts) = cache_value("actions")
        {
            s.catalog = acts.get("actions").clone();
        }
        rebuild_actions(s);
        cx.relayout();
    }
    if s.req_pull.is_some() {
        return;
    }
    let args = pull_args(s);
    s.req_pull = Some(send(
        "pull",
        args,
        0,
        TAG_PULL,
        cx.deliver(|s: &mut PullScreen, cx, req: Request| {
            s.req_pull = None;
            pull_done(s, cx, req);
        }),
    ));
    // Invalidate pre-refresh rows even when a cooldown delays the replacement read.
    // Write completions call this same path to reconcile labels and assignees.
    s.req_rows = None;
    // What the board knows about this pull request beyond its own details.
    let repo = s.project.repo.clone();
    let client = current_client();
    let done = cx.deliver(move |s: &mut PullScreen, cx, req: Request| {
        s.req_rows = None;
        rows_done(s, cx, req, &client);
    });
    pulls_read(&repo, false, done, &mut s.req_rows);
    if store::can_manage() && store::supports("actions") {
        let client = current_client();
        s.req_actions = Some(send(
            "actions",
            Json::object(),
            0,
            TAG_ACTIONS,
            cx.deliver(move |s: &mut PullScreen, cx, req: Request| {
                s.req_actions = None;
                actions_done(s, cx, req, &client);
            }),
        ));
    }
    if store::supports("sessions") {
        sessions_read(s, cx);
    }
    if super::pull_tabs_window::tab_visible(s, PR_TAB_CONVERSATION) {
        conv_load(s, cx);
    }
}
