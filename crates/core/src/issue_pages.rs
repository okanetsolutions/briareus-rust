//! Port of core/issue_pages.c. The Issues tab past what the board lists. A board read from GitHub stops after its
//! first 100 open issues and says so (`issuesTruncated`); `issues` serves the rest from the server's mirror a page at
//! a time, in the board's order (most recently updated first). The board screen keeps one of these beside the board
//! and lists the board's issues followed by the ones read here.

use crate::board::{IssueSummary, issue_summary_parse, issues_find};
use crate::json::Json;

/// Rows a page asks for.
pub const ISSUE_PAGES_SIZE: i32 = 50;
/// How far each page reaches back before where the last one (or the board) ended: the list shifts between reads as
/// issues are opened, updated or closed, and a row pushed across the edge would otherwise be read by neither.
pub const ISSUE_PAGES_OVERLAP: i32 = 10;

/// The issues read past the board's, where the next page starts, and why the last read failed. A failed page is read
/// again from the same offset, so Load more doubles as Retry. The default is empty; [`issue_pages_clear`] empties it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct IssuePages {
    /// Each number once, in the server's order, as first seen.
    pub issues: Vec<IssueSummary>,
    /// Where the next page starts; not `answered` until a page does.
    pub next_offset: i32,
    pub answered: bool,
    /// The server said no page follows the last one read.
    pub ended: bool,
    /// The last page said the server's mirror stopped short of every open issue.
    pub mirror_cut: bool,
    /// Why the last read failed.
    pub error: Option<String>,
}

pub fn issue_pages_clear(pages: &mut IssuePages) {
    *pages = IssuePages::default();
}

/// Whether the board's answer lists every open issue, so one missing from it is no longer open: not when GitHub
/// refused its issues, nor when it stopped short (the rest are read a page at a time).
pub fn board_lists_every_issue(board: &Json) -> bool {
    !board.get("issuesError").is_set() && !board.get("issuesTruncated").bool_is(true)
}

/// The board stopped short of every open issue, and it could read them at all.
pub fn issue_pages_offered(board: &Json) -> bool {
    board.get("issuesTruncated").bool_is(true) && !board.get("issuesError").is_set()
}

/// Load more is offered while the board stopped short, the pages have not ended, and the server has `issues`
/// (`routed`).
pub fn issue_pages_can_load_more(pages: &IssuePages, board: &Json, routed: bool) -> bool {
    routed && issue_pages_offered(board) && !pages.ended
}

fn board_row_lists(board: &Json, number: i32) -> bool {
    board.get("issues").items().iter().any(|row| row.get("number").int_or(0) == number)
}

/// The board stopped short and nothing reads past it: the server has no `issues` (`routed`), or its pages ended with
/// the mirror itself cut or without a row the board lacks. The list then says it is cut.
pub fn issue_pages_cut_short(pages: &IssuePages, board: &Json, routed: bool) -> bool {
    if !issue_pages_offered(board) {
        return false;
    }
    if !routed {
        return true;
    }
    if !pages.ended {
        return false;
    }
    if pages.mirror_cut {
        return true;
    }
    pages.issues.iter().all(|i| board_row_lists(board, i.number))
}

/// Load more reads a failed page again.
pub fn issue_pages_retries(pages: &IssuePages) -> bool {
    pages.error.is_some()
}

/// Why the last read failed, while Load more is there to read it again.
pub fn issue_pages_retry_error<'a>(pages: &'a IssuePages, board: &Json, routed: bool) -> Option<&'a str> {
    if issue_pages_can_load_more(pages, board, routed) { pages.error.as_deref() } else { None }
}

/// The next page's arguments: after the rows the board lists, then wherever the last page said, but never further
/// inside the board's rows (which a newer board may hold more of) than [`ISSUE_PAGES_OVERLAP`] reaches back.
pub fn issue_pages_query(pages: &IssuePages, repo: &str, board: &Json) -> Json {
    let listed = board.get("issues").count() as i32;
    let from = if pages.answered && pages.next_offset > listed { pages.next_offset } else { listed };
    let offset = if from > ISSUE_PAGES_OVERLAP { from - ISSUE_PAGES_OVERLAP } else { 0 };
    let mut q = Json::object();
    q.set_str("repo", Some(repo));
    q.set_num("offset", offset as f64);
    q.set_num("limit", ISSUE_PAGES_SIZE as f64);
    q
}

/// A read is under way: the last failure goes, so progress shows rather than an old error.
pub fn issue_pages_reading(pages: &mut IssuePages) {
    pages.error = None;
}

/// Keeps the page's rows no earlier page holds, and where the next starts. Rows the board lists too are kept, so one a
/// newer board pushes off its first 100 stays listed. False, changing nothing, for an answer that is not a page.
pub fn issue_pages_receive(pages: &mut IssuePages, page: &Json) -> bool {
    let rows = page.get("issues");
    let next = page.get("nextOffset");
    let offset = next.int_or(-1);
    if !rows.is_array() {
        return false;
    }
    if !next.is_null() && offset < 0 {
        return false;
    }
    for row in rows.items() {
        let Some(issue) = issue_summary_parse(row) else { continue };
        if pages.issues.iter().any(|i| i.number == issue.number) {
            continue;
        }
        pages.issues.push(issue);
    }
    pages.answered = true;
    pages.ended = next.is_null();
    pages.next_offset = if pages.ended { 0 } else { offset };
    pages.mirror_cut = page.get("issuesTruncated").bool_is(true);
    issue_pages_reading(pages);
    true
}

/// The page could not be read; Load more reads it again from the same offset.
pub fn issue_pages_fail(pages: &mut IssuePages, error: &str) {
    pages.error = Some(error.to_string());
}

/// An issue the app closed: the board drops it on its next read, but a row read here stays until a refresh unless it
/// goes too.
pub fn issue_pages_drop(pages: &mut IssuePages, number: i32) {
    if let Some(i) = pages.issues.iter().position(|i| i.number == number) {
        pages.issues.remove(i);
    }
}

/// The board's issues followed by the ones read here that it does not list. A board that no longer stops short lists
/// every open issue itself, so what was read is left out.
pub fn issue_pages_listed<'a>(pages: &'a IssuePages, board: &Json, board_issues: &'a [IssueSummary]) -> Vec<&'a IssueSummary> {
    let mut out: Vec<&IssueSummary> = board_issues.iter().collect();
    if issue_pages_offered(board) {
        out.extend(pages.issues.iter().filter(|i| issues_find(board_issues, i.number).is_none()));
    }
    out
}
