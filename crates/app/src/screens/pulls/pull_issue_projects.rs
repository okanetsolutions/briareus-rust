//! Port of app/screen_pulls_pull_issue_projects.c: the projects of the issues the pull request closes, as GitHub's
//! sidebar shows them: what was saved of each at once, then each issue read again, one at a time.

use super::internal::*;
use super::list::saved_issue_key;
use super::pull_loading::{board_row, cache_store, cache_value, send};
use crate::screens::Cx;
use crate::store::{self, Request};
use briareus_core::api::ApiErrorKind;
use briareus_core::board::{board_link_is_foreign, board_link_parse};
use briareus_core::json::{Json, NULL};

/// The issues the Development item lists that are in this repository: the board's row first, else the pull request's own.
fn linked_issues(s: &PullScreen) -> Vec<i32> {
    let repo = s.project.repo.as_str();
    if let Some(row) = board_row(s).filter(|r| !r.issues.is_empty()) {
        return row.issues.iter().filter(|l| !board_link_is_foreign(l, repo)).map(|l| l.number).take(LINKED_ISSUES_MAX).collect();
    }
    s.pr.get("issues")
        .items()
        .iter()
        .filter_map(board_link_parse)
        .filter(|l| !board_link_is_foreign(l, repo))
        .map(|l| l.number)
        .take(LINKED_ISSUES_MAX)
        .collect()
}

fn linked_issue_entry(number: i32, issue: &Json) -> Json {
    let mut e = Json::object();
    e.set_num("number", number as f64);
    e.set("projects", issue.get("projects").clone());
    if let Some(error) = issue.get("projectsError").str() {
        e.set_str("projectsError", Some(error));
    }
    e
}

fn issue_projects_done(s: &mut PullScreen, cx: &Cx, req: Request) {
    // Throttling stops the round with this issue unread, so it and the rest are read on the next poll rather than
    // hitting the limit again.
    if req.error.as_ref().is_some_and(|e| e.kind == ApiErrorKind::Http && e.status == 429) {
        return;
    }
    let number = req.args.get("issue").num().unwrap_or(0.0) as i32;
    let entry = if req.ok {
        let result = req.result.as_ref().unwrap_or(&NULL);
        cache_store(result, &saved_issue_key(&s.project.repo, number));
        linked_issue_entry(number, result.get("issue"))
    } else {
        // One that cannot be read keeps what was shown of it, if anything; the others still show.
        s.issue_projects
            .as_ref()
            .and_then(|shown| shown.items().iter().find(|e| e.get("number").int_or(0) == number).cloned())
            .unwrap_or(Json::Null)
    };
    s.issue_incoming.get_or_insert_with(Json::array).push(entry);
    issue_projects_next(s, cx);
}

/// Reads the next linked issue, or, once they are all in, shows what they said.
fn issue_projects_next(s: &mut PullScreen, cx: &Cx) {
    let numbers = linked_issues(s);
    // A list that changed partway, as when the board's row replaces the saved one, starts the round again on it.
    if s.issue_round != numbers {
        s.issue_round = numbers.clone();
        s.issue_incoming = Some(Json::array());
    }
    let at = s.issue_incoming.as_ref().map_or(0, Json::count);
    if at < numbers.len() {
        let mut args = Json::object();
        args.set_num("issue", numbers[at] as f64);
        args.set_str("repo", Some(&s.project.repo));
        s.req_issue = Some(send(
            "issue",
            args,
            0,
            TAG_ISSUE,
            cx.deliver(|s: &mut PullScreen, cx, req: Request| {
                s.req_issue = None;
                issue_projects_done(s, cx, req);
            }),
        ));
        return;
    }
    let mut done = Json::array();
    if let Some(incoming) = s.issue_incoming.take() {
        for e in incoming.items().iter().filter(|e| !e.is_null()) {
            done.push(e.clone());
        }
    }
    s.issue_projects = Some(done);
    s.issues_read = true;
    cx.relayout();
}

/// The linked issues' projects: what was saved of them at once, then each issue read again
/// (C `screen_pulls_issue_projects_load`).
pub(crate) fn issue_projects_load(s: &mut PullScreen, cx: &Cx) {
    if s.req_issue.is_some() || !store::supports("issue") {
        return;
    }
    let numbers = linked_issues(s);
    // Read once per visit, unless the issues it links have changed since.
    if s.issues_read && s.issue_round == numbers {
        return;
    }
    s.issues_read = false;
    // A pull request that no longer links any issue drops the projects it showed.
    if numbers.is_empty() {
        if s.issue_projects.take().is_some() {
            cx.relayout();
        }
        return;
    }
    if s.issue_projects.is_none() {
        let mut saved_all = Json::array();
        for &n in &numbers {
            if let Some(saved) = cache_value(&saved_issue_key(&s.project.repo, n)) {
                saved_all.push(linked_issue_entry(n, saved.get("issue")));
            }
        }
        if saved_all.count() > 0 {
            s.issue_projects = Some(saved_all);
        }
    }
    // A round throttled partway carries on where it stopped.
    if s.issue_incoming.is_none() {
        s.issue_incoming = Some(Json::array());
    }
    issue_projects_next(s, cx);
}
