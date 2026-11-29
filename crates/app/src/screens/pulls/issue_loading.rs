//! Port of app/screen_pulls_issue_loading.c: the issue screen's reads (the board beside it, the issue's own read, its
//! timeline and the conversations on it) and what each answer changes.

use super::internal::*;
use super::list_loading::{list_retry_arm, pulls_read};
use crate::common::{now_seconds, pulls_note_failure, pulls_note_success};
use crate::screens::Cx;
use crate::store::{self, Request, request_error_into, with_store};
use briareus_core::api::{ApiClient, ApiErrorKind};
use briareus_core::board::{board_link_is_foreign, board_link_parse, issue_summaries_parse, issue_summary_parse, pull_summaries_parse};
use briareus_core::issue_pages::board_lists_every_issue;
use briareus_core::json::Json;
use briareus_core::models::{Session, sessions_parse};
use std::sync::Arc;

/// The connection a request goes out on, to drop its answer once another replaced it (C `req->client`).
pub(crate) type Client = Option<Arc<ApiClient>>;

pub(crate) fn current_client() -> Client {
    with_store(|s| s.client.clone())
}

/// C `req->client == g_store.client`.
pub(crate) fn same_client(client: &Client) -> bool {
    with_store(|s| match (&s.client, client) {
        (Some(a), Some(b)) => Arc::ptr_eq(a, b),
        _ => false,
    })
}

/// The answer is still for this connection, and the token may still make the call.
fn current(req: &Request, client: &Client) -> bool {
    same_client(client) && store::supports(&req.operation)
}

fn save(value: &Json, key: &str) {
    if let Some(cache) = with_store(|s| s.cache.clone()) {
        cache.store(value, key);
    }
}

/// What the cache holds under `key` (the saved board, the issue's read, its timeline).
pub(crate) fn saved_value(key: &str) -> Option<Json> {
    with_store(|s| s.cache.clone()).and_then(|c| c.value(key))
}

impl IssueScreen {
    /// Takes the board's answer: its rows, and this issue's own row when it is still there and its full read is not.
    /// A saved board only fills in (C `screen_pulls_issue_board_show`).
    pub(crate) fn board_show(&mut self, board: &Json, saved: bool) {
        self.board_issues = issue_summaries_parse(board.get("issues"));
        self.board_pulls = pull_summaries_parse(board.get("pulls"));
        let mut found = false;
        for row in board.get("issues").items() {
            if row.get("number").num().map(|n| n as i32) != Some(self.issue.number) {
                continue;
            }
            found = true;
            if !saved
                && self.detail.is_none()
                && let Some(fresh) = issue_summary_parse(row)
            {
                self.issue = fresh;
            }
            break;
        }
        // A board GitHub refused the issues of, or one cut short, says nothing about this one.
        if !saved {
            self.gone = !found && board_lists_every_issue(board);
        }
        self.board_read = true;
    }

    /// Takes the issue's own read: the row it shares with the board, and all the board does not carry
    /// (C `screen_pulls_issue_detail_show`).
    pub(crate) fn detail_show(&mut self, issue: &Json) {
        let Some(fresh) = issue_summary_parse(issue) else { return };
        if fresh.number != self.issue.number {
            return;
        }
        self.issue = fresh;
        self.detail = Some(issue.clone());
        self.gone = false;
        self.subs = issue.get("subIssues").get("items").items().iter().filter_map(board_link_parse).collect();
    }

    /// C `screen_pulls_issue_timeline_show`.
    pub(crate) fn timeline_show(&mut self, result: &Json, first: bool) {
        if first || self.events.is_none() {
            self.events = Some(Json::array());
        }
        if let Some(events) = &mut self.events {
            for e in result.get("events").items() {
                events.push(e.clone());
            }
        }
        self.next_page = result.get("nextPage").int_or(0);
    }

    /// Where `what` ("issue", "issue-timeline") of this issue is saved (C `screen_pulls_issue_cache_key`).
    pub(crate) fn cache_key(&self, what: &str) -> String {
        format!("{what}:{}#{}", self.project.repo, self.issue.number)
    }

    fn timeline_done(&mut self, cx: &Cx, req: Request, client: &Client) {
        self.req_timeline = None;
        if !current(&req, client) {
            return;
        }
        if !req.ok {
            request_error_into(&mut self.timeline_error, &req);
        } else {
            let first = req.args.get("page").int_or(1) <= 1;
            let result = req.result.clone().unwrap_or_default();
            self.timeline_show(&result, first);
            if first {
                self.timeline_seen = self.timeline_want.clone();
                save(&result, &self.cache_key("issue-timeline"));
            }
            self.timeline_read = true;
            self.timeline_error = None;
        }
        cx.relayout();
    }

    /// Reads page `page` of the timeline (C `screen_pulls_issue_timeline_load`).
    pub(crate) fn timeline_load(&mut self, cx: &Cx, page: i32) {
        if !store::supports("issue_timeline") {
            return;
        }
        self.req_timeline = None;
        let mut a = Json::object();
        a.set_num("issue", self.issue.number as f64);
        a.set_str("repo", Some(&self.project.repo));
        a.set_num("page", page as f64);
        let client = current_client();
        let done = cx.deliver(move |s: &mut IssueScreen, cx: &Cx, req: Request| s.timeline_done(cx, req, &client));
        self.req_timeline = Some(store::call("issue_timeline", a, 0, done));
    }

    fn detail_done(&mut self, cx: &Cx, req: Request, client: &Client) {
        self.req_detail = None;
        if !current(&req, client) {
            return;
        }
        if !req.ok {
            request_error_into(&mut self.detail_error, &req);
        } else {
            let result = req.result.clone().unwrap_or_default();
            self.detail_show(result.get("issue"));
            self.detail_error = None;
            save(&result, &self.cache_key("issue"));
            // The timeline is read again only when the issue has moved since; the later pages read stay until then.
            let updated = self.detail.as_ref().and_then(|d| d.get("updatedAt").dup_str());
            if !self.timeline_read || updated.is_none() || updated != self.timeline_seen {
                self.timeline_want = updated;
                self.timeline_load(cx, 1);
            }
        }
        cx.relayout();
        cx.header_changed();
    }

    fn run_matches(&self, run: &Session) -> bool {
        if run.repo() != Some(self.project.repo.as_str()) {
            return false;
        }
        if run.on_issue(self.issue.number) {
            return true;
        }
        let pr = run.pull_number();
        pr != 0 && self.issue.pulls.iter().any(|p| p.number == pr && !board_link_is_foreign(p, &self.project.repo))
    }

    /// C `screen_pulls_issue_runs_done`.
    fn runs_done(&mut self, cx: &Cx, req: Request, client: &Client) {
        self.req_runs = None;
        if !current(&req, client) {
            return;
        }
        if !req.ok {
            return;
        }
        let Some(all) = req.result.as_ref().and_then(sessions_parse) else { return };
        self.runs = all.into_iter().filter(|r| self.run_matches(r)).collect();
        cx.relayout();
    }

    /// Reads the project's conversations into `req_runs` (the C's `store_call("sessions", ..)` with
    /// `screen_pulls_issue_runs_done`).
    pub(crate) fn runs_load(&mut self, cx: &Cx) {
        let mut a = Json::object();
        a.set_str("repo", Some(&self.project.repo));
        let client = current_client();
        let done = cx.deliver(move |s: &mut IssueScreen, cx: &Cx, req: Request| s.runs_done(cx, req, &client));
        self.req_runs = Some(store::call("sessions", a, 0, done));
    }

    /// Reads the board into `req_board` through the shared cooldown; true when sent (C `screen_pulls_pulls_read` with
    /// `screen_pulls_issue_board_done`).
    pub(crate) fn board_read(&mut self, cx: &Cx, fresh: bool) -> bool {
        let client = current_client();
        let done = cx.deliver(move |s: &mut IssueScreen, cx: &Cx, req: Request| s.board_done(cx, req, &client));
        let repo = self.project.repo.clone();
        pulls_read(&repo, fresh, done, &mut self.req_board)
    }

    /// C `screen_pulls_issue_board_done`.
    fn board_done(&mut self, cx: &Cx, req: Request, client: &Client) {
        self.req_board = None;
        if !current(&req, client) {
            self.poller.finished(false, -1.0);
            return;
        }
        let repo = self.project.repo.clone();
        if req.ok {
            pulls_note_success(&repo);
        }
        if !req.ok {
            let refused_fresh = req.error.as_ref().is_some_and(|e| e.kind == ApiErrorKind::Http && e.status == 400)
                && !req.args.get("fresh").is_null();
            if refused_fresh {
                // An older server does not know `fresh`: read it as it is.
                if !self.board_read(cx, false) {
                    self.poller.finished(false, -1.0);
                }
                return;
            }
            if let Some(error) = &req.error {
                pulls_note_failure(&repo, error, now_seconds());
            }
            request_error_into(&mut self.load_error, &req);
        } else if self.fresh_pending {
            if self.board_read(cx, true) {
                self.fresh_pending = false;
                return;
            }
        } else {
            let result = req.result.clone().unwrap_or_default();
            self.board_show(&result, false);
            self.load_error = None;
            let mut saved = result;
            saved.set_num("_receivedAt", now_seconds() as f64);
            save(&saved, &format!("pulls:{repo}"));
        }
        if !self.list_retry_read {
            self.poller.finished(false, -1.0);
        }
        self.list_retry_read = false;
        list_retry_arm(&mut self.poller, &mut self.list_retry_armed, &repo);
        cx.relayout();
        cx.header_changed();
    }

    /// Reads the board (fresh past the server's cache when asked), the issue and its conversations
    /// (C `screen_pulls_issue_load`).
    pub(crate) fn load(&mut self, cx: &Cx, fresh: bool) {
        self.fresh_pending = self.fresh_pending || fresh;
        let pending = self.fresh_pending;
        if self.board_read(cx, pending) {
            self.fresh_pending = false;
        } else {
            self.poller.finished(false, -1.0);
        }
        let repo = self.project.repo.clone();
        list_retry_arm(&mut self.poller, &mut self.list_retry_armed, &repo);
        if store::supports("issue") && !store::is_pending(&self.req_detail) {
            let mut a = Json::object();
            a.set_num("issue", self.issue.number as f64);
            a.set_str("repo", Some(&repo));
            let client = current_client();
            let done = cx.deliver(move |s: &mut IssueScreen, cx: &Cx, req: Request| s.detail_done(cx, req, &client));
            self.req_detail = Some(store::call("issue", a, 0, done));
        }
        if store::supports("sessions") && !store::is_pending(&self.req_runs) {
            self.runs_load(cx);
        }
    }
}
