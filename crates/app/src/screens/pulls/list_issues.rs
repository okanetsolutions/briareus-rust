//! Port of app/screen_pulls_list_issues.c: the board's Issues tab: the open issues the filters keep, sub-issues under
//! their epic, and, when the board listed only its first 100, Load more for the next page from `issues` (a failed one
//! read again), with why the last read failed. core/issue_pages.rs decides where each page starts and which rows it
//! adds.

use super::internal::*;
use super::list_header::current_filter_ref;
use super::list_loading::{current_client, same_client};
use crate::common::{card_rows, doc_card_begin, doc_card_end, doc_issue_row_foldable, doc_row_separator};
use super::list_view::doc_filter_note;
use crate::doc::{ButtonStyle, Doc};
use crate::pane::Pane;
use crate::screens::Cx;
use crate::store::{self, Request};
use crate::theme::{DT_LEFT, DT_WORDBREAK, FontId, px, theme};
use briareus_core::api::ApiClient;
use briareus_core::board::{IssueSummary, board_filter_passes, issue_board_row, issue_folds_contains, issues_folded, issues_nested};
use briareus_core::issue_pages::{
    issue_pages_can_load_more, issue_pages_clear, issue_pages_cut_short, issue_pages_drop, issue_pages_fail, issue_pages_listed,
    issue_pages_query, issue_pages_reading, issue_pages_receive, issue_pages_retries, issue_pages_retry_error,
};
use briareus_core::json::Json;
use std::sync::Arc;

/// The Issues tab's rows: the board's issues followed by those its pages read (C `screen_pulls_listed_issues`).
pub(crate) fn listed_issues(s: &PullsScreen) -> Vec<IssueSummary> {
    issue_pages_listed(&s.issue_pages, &s.board, &s.issues).into_iter().cloned().collect()
}

fn issue_pages_done(s: &mut PullsScreen, cx: &Cx, req: Request, client: &Option<Arc<ApiClient>>) {
    s.req_issue_pages = None;
    if !same_client(client) || !store::supports(&req.operation) {
        cx.relayout();
        return;
    }
    let received = req.ok && issue_pages_receive(&mut s.issue_pages, req.result.as_ref().unwrap_or(&Json::Null));
    if !received {
        issue_pages_fail(&mut s.issue_pages, &req.error_or_unexpected());
    }
    cx.relayout();
}

/// The next page, or the one that failed again. Reads only; trying again is always safe (C
/// `screen_pulls_issue_pages_load`).
pub(crate) fn issue_pages_load(s: &mut PullsScreen, cx: &Cx) {
    if store::is_pending(&s.req_issue_pages) || !issue_pages_can_load_more(&s.issue_pages, &s.board, store::supports("issues")) {
        return;
    }
    let args = issue_pages_query(&s.issue_pages, &s.project.repo, &s.board);
    issue_pages_reading(&mut s.issue_pages);
    let client = current_client();
    let done = cx.deliver(move |s: &mut PullsScreen, cx: &Cx, req: Request| issue_pages_done(s, cx, req, &client));
    s.req_issue_pages = Some(store::call("issues", args, 0, done));
    cx.relayout();
}

/// A refresh reads the board afresh; its pages start again after it (C `screen_pulls_issue_pages_reset`).
pub(crate) fn issue_pages_reset(s: &mut PullsScreen) {
    s.req_issue_pages = None;
    issue_pages_clear(&mut s.issue_pages);
}

/// An issue the issue screen closed leaves the loaded pages of its board, the root of the pane it was closed in,
/// which the board's next read would not drop (C `screen_pulls_board_issue_closed`).
pub(crate) fn board_issue_closed(pane: Option<&Pane>, repo: &str, number: i32) {
    let Some(root) = pane.and_then(Pane::root) else { return };
    let repo = repo.to_string();
    root.call(move |s, _cx| {
        if let Some(s) = s.as_any_mut().downcast_mut::<PullsScreen>()
            && s.project.repo == repo
        {
            issue_pages_drop(&mut s.issue_pages, number);
        }
    });
}

fn layout_more(s: &PullsScreen, doc: &mut Doc, w: i32) {
    let routed = store::supports("issues");
    if let Some(error) = issue_pages_retry_error(&s.issue_pages, &s.board, routed) {
        doc.notice(0, w, error);
        doc.space(px(6));
    }
    if issue_pages_can_load_more(&s.issue_pages, &s.board, routed) {
        let reading = store::is_pending(&s.req_issue_pages);
        let label = if reading {
            "Loading\u{2026}"
        } else if issue_pages_retries(&s.issue_pages) {
            "Retry"
        } else {
            "Load more"
        };
        doc.button(0, 0, label, ButtonStyle::Bordered, ACT_MORE_ISSUES, 0, !reading);
        doc.space(px(8));
    }
    if issue_pages_cut_short(&s.issue_pages, &s.board, routed) {
        let note = "This repository has more open issues; only the most recently updated are listed.";
        doc.text(0, w, note, FontId::Caption, theme().muted, DT_WORDBREAK);
    }
}

/// The Issues tab: one card, "Issues (n)" with the filters' `note` in its header, holding the listed issues the
/// filters keep, nested under their epics and folded as the board keeps them, then Load more (C
/// `screen_pulls_issues_layout`; it counts the rows the filters keep itself).
pub(crate) fn issues_layout(s: &PullsScreen, doc: &mut Doc, w: i32, note: Option<String>) {
    let t = theme();
    if let Some(refused) = s.board.get("issuesError").str() {
        let bx = doc.box_begin(0, w, px(10), t.raise, t.line, px(10));
        if let Some(it) = doc.item_mut(bx) {
            it.hover_fill = false;
        }
        let why = "GitHub would not read this repository\u{2019}s issues with the project\u{2019}s GitHub account (or GITHUB_TOKEN fallback). A fine-grained token needs Issues: read. The pull requests are unaffected.";
        doc.text(px(12), w - px(24), why, FontId::Footnote, t.muted, DT_WORDBREAK);
        doc.space(px(6));
        doc.notice(px(12), w - px(24), refused);
        doc.box_end(bx, px(10));
        return;
    }
    let filter = current_filter_ref(s);
    let listed = listed_issues(s);
    let map: Vec<usize> = (0..listed.len()).filter(|&i| board_filter_passes(filter, &issue_board_row(&listed[i]), None)).collect();
    let visible: Vec<IssueSummary> = map.iter().map(|&i| listed[i].clone()).collect();
    let mut nested = issues_nested(&visible, &s.project.repo);
    issues_folded(&mut nested, &visible, &s.issue_folds);
    let (card, header) = doc_card_begin(doc, 0, w, &format!("Issues ({})", map.len()));
    doc_filter_note(doc, &header, note, true);
    let (rx, rw) = card_rows(0, w);
    for (n, row) in nested.iter().enumerate() {
        if n > 0 {
            doc_row_separator(doc, rx, rw);
        }
        let depth = row.depth.min(4);
        let indent = depth * px(24);
        let at = map[row.index];
        let fold_action = if row.children > 0 { ACT_FOLD_ISSUE } else { 0 };
        let folded = issue_folds_contains(&s.issue_folds, visible[row.index].number);
        doc_issue_row_foldable(doc, rx + indent, rw - indent, &listed[at], &s.project.repo, depth > 0, ACT_OPEN_ISSUE, at as isize, fold_action, folded);
    }
    if s.loaded && map.is_empty() && s.error.is_none() {
        let text = if listed.is_empty() { "No open issues." } else { "No issues match the filters." };
        doc.space(px(10));
        doc.text(rx + px(14), rw - px(28), text, FontId::Footnote, t.muted, DT_LEFT);
        doc.space(px(10));
    }
    if !s.loaded {
        doc.loading(rx, rw, Some("Loading pull requests\u{2026}"));
    }
    doc_card_end(doc, card);
    doc.space(px(10));
    layout_more(s, doc, w);
}
