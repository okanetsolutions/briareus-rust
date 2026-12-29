//! Port of app/screen_pulls_pull_reviews.c: reading and polling the Code reviews tab, opening and closing a review,
//! its keys and back.

use super::internal::*;
use super::pull_review_decisions::review_decisions_load;
use super::pull_review_outcome::review_outcome_take;
use super::pull_review_writes::{review_approvals_load, review_approvals_reset, reviews_writing};
use crate::doc::Doc;
use crate::pane::Pane;
use crate::screens::{Cx, Screen};
use crate::store::{self, Request};
use briareus_core::code_reviews::{code_review_find, code_review_finding, code_review_id, code_reviews_parse};
use briareus_core::json::{Json, NULL};
use briareus_core::review_outcome::ReviewOutcomeSource;
use std::sync::Arc;
use windows::Win32::UI::Input::KeyboardAndMouse::{VK_DOWN, VK_END, VK_HOME, VK_NEXT, VK_PRIOR, VK_RETURN, VK_UP};
use windows::Win32::UI::WindowsAndMessaging::DestroyWindow;

fn review_time(s: &PullScreen) -> i64 {
    match s.reviews.clock {
        Some(clock) => clock(),
        None => std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64),
    }
}

/// What the reviews shown are for: the server, the token's device, permission and projects, the repository, whether the
/// server reads code reviews, and the pull request.
fn scope(s: &PullScreen) -> String {
    let supported = if store::supports("code_reviews") { "supported" } else { "unsupported" };
    let (server, id, permission, repos) = store::with_store(|st| {
        (st.server.clone().unwrap_or_default(), st.device.id.clone(), st.device.permission.clone(), st.device.repos.clone())
    });
    let mut key = format!("{server}|{id}|{permission}|{}|{supported}|{}", s.project.repo, s.number);
    for repo in repos {
        key.push('|');
        key.push_str(&repo);
    }
    key
}

fn same_client(a: Option<&Arc<briareus_core::api::ApiClient>>) -> bool {
    store::with_store(|st| match (a, st.client.as_ref()) {
        (Some(a), Some(b)) => Arc::ptr_eq(a, b),
        (None, None) => true,
        _ => false,
    })
}

/// Drops the reviews read, cancelling the read and any write, and destroys the reason box (C
/// `screen_pulls_reviews_clear`).
pub(crate) fn reviews_clear(s: &mut PullScreen) {
    if let Some(reason) = s.reviews.reason.take() {
        // SAFETY: our own child Edit; a stale handle fails harmlessly.
        let _ = unsafe { DestroyWindow(reason) };
    }
    // Dropping the slots cancels their requests; the approvals card destroys its note box as it goes.
    s.reviews = PullReviews::default();
}

/// Drops what was read for another connection or scope; true when what is kept is this connection's and it reads code
/// reviews (C `screen_pulls_reviews_sync`).
pub(crate) fn reviews_sync(s: &mut PullScreen) -> bool {
    let now = scope(s);
    if !same_client(s.reviews.client.as_ref()) || s.reviews.scope.as_deref() != Some(now.as_str()) {
        let (visible, clock) = (s.reviews.visible, s.reviews.clock);
        reviews_clear(s);
        s.reviews.visible = visible;
        s.reviews.clock = clock;
        review_approvals_reset(s);
        s.reviews.scope = Some(now);
        s.reviews.client = store::with_store(|st| st.client.clone());
    }
    s.reviews.client.is_some() && store::supports("code_reviews")
}

/// The first finding a review registered, or 0 when it has none.
fn first_finding(review: &Json) -> i64 {
    code_review_id(review.get("findings").at(0))
}

/// Whether a request's answer is for the reviews shown: the same connection, token, server and pull request
/// (C `screen_pulls_reviews_current`). A Rust `Request` does not carry its client; every request of the tab went out
/// on `reviews.client`, since `reviews_sync` drops them all whenever that changes, so the client kept stands for it.
pub(crate) fn reviews_current(s: &PullScreen, _req: &Request) -> bool {
    same_client(s.reviews.client.as_ref()) && s.reviews.scope.as_deref() == Some(scope(s).as_str())
}

fn done(s: &mut PullScreen, cx: &Cx, req: Request) {
    if !reviews_current(s, &req) {
        reviews_sync(s);
        cx.relayout();
        return;
    }
    let now = review_time(s);
    let r = &mut s.reviews;
    r.read = true;
    if !req.ok {
        store::request_error_into(&mut r.error, &req);
        if let Some(retry) = req.error.as_ref().map(|e| e.retry_after).filter(|&t| t > 0.0) {
            r.retry_at = now + retry.ceil() as i64;
        }
        cx.relayout();
        return;
    }
    let answer = req.result.as_ref().unwrap_or(&NULL);
    let Some(items) = code_reviews_parse(answer) else {
        r.error = Some("The server returned an invalid code review list.".to_string());
        cx.relayout();
        return;
    };
    r.error = None;
    r.save_error = None;
    review_outcome_take(r, answer, ReviewOutcomeSource::FromRead);
    // A review no longer among the latest 20 gives way to the table, which selects the newest.
    let gone = code_review_find(&items, r.review_id).is_none();
    if gone {
        r.review_id = code_review_id(items.at(0));
    }
    let review = code_review_find(&items, r.review_id).unwrap_or(&NULL);
    let reset_finding = code_review_finding(review, r.finding_id).is_none();
    let first = first_finding(review);
    r.items = Some(items);
    if gone {
        review_close(s, cx);
    }
    if reset_finding {
        let r = &mut s.reviews;
        r.finding_id = first;
        r.reset_inspector = true;
        r.reveal_row = true;
    }
    cx.relayout();
}

/// Reads the reviews, again on `refresh` (C `screen_pulls_reviews_load`).
pub(crate) fn reviews_load(s: &mut PullScreen, cx: &Cx, refresh: bool) {
    let supported = reviews_sync(s);
    let tab_visible = super::pull_tabs_window::tab_visible(s, PR_TAB_CODE_REVIEWS);
    if s.reviews.visible && tab_visible && !reviews_writing(&s.reviews) {
        review_approvals_load(s, cx, refresh);
        review_decisions_load(s, cx, refresh);
    }
    if !supported {
        return;
    }
    let now = review_time(s);
    let r = &mut s.reviews;
    // A read waits for a write under way, which it could predate.
    if !r.visible || r.req.is_some() || reviews_writing(r) || r.retry_at > now {
        return;
    }
    if !tab_visible && !r.read {
        return;
    }
    if !refresh && (r.read || r.next_poll > now) {
        return;
    }
    let mut args = Json::object();
    args.set("repo", s.project.repo.as_str());
    args.set_num("pr", s.number as f64);
    r.next_poll = now + 30;
    r.req = Some(store::call(
        "code_reviews",
        args,
        0,
        cx.deliver(|s: &mut PullScreen, cx, req: Request| {
            s.reviews.req = None;
            done(s, cx, req);
        }),
    ));
}

/// The poller's tick: reads them again once their deadline passed, while the tab shows (C `screen_pulls_reviews_poll`).
pub(crate) fn reviews_poll(s: &mut PullScreen, cx: &Cx) {
    if !reviews_sync(s) {
        return;
    }
    if !s.reviews.visible || s.reviews.next_poll > review_time(s) {
        return;
    }
    if !super::pull_tabs_window::tab_visible(s, PR_TAB_CODE_REVIEWS) {
        return;
    }
    // Even completed-only or empty snapshots can gain reviews started elsewhere.
    reviews_load(s, cx, true);
}

/// The screen is (or stops being) on top (C `screen_pulls_reviews_visible`).
pub(crate) fn reviews_visible(s: &mut PullScreen, cx: &Cx, shown: bool) {
    s.reviews.visible = shown;
    if !shown {
        s.reviews.req = None;
        s.reviews.req_approvals = None;
        s.reviews.req_decisions = None;
        return;
    }
    reviews_load(s, cx, false);
    reviews_poll(s, cx);
}

/// Opens review `id`'s findings in the tab (C `screen_pulls_review_open`).
pub(crate) fn review_open(s: &mut PullScreen, cx: &Cx, id: i64) {
    let r = &mut s.reviews;
    let Some(review) = r.items.as_ref().and_then(|items| code_review_find(items, id)) else { return };
    // Opening the same review again keeps the finding last read in it. A review without findings shows its summary,
    // which stays unfolded when its first findings arrive.
    if code_review_finding(review, r.finding_id).is_none() {
        r.finding_id = first_finding(review);
    }
    if review.get("findings").count() == 0 {
        r.summary_id = id;
    }
    r.review_id = id;
    r.open = true;
    r.reveal_row = true;
    r.reset_inspector = true;
    let Some(pane) = cx.pane() else { return };
    r.list_scroll = pane.scroll_y();
    pane.scroll_to_top();
    pane.relayout();
}

/// Back to the table (C `screen_pulls_review_close`).
pub(crate) fn review_close(s: &mut PullScreen, cx: &Cx) {
    if !s.reviews.open {
        return;
    }
    s.reviews.open = false;
    // The table comes back where it was left; another tab, refreshed meanwhile, keeps its own place.
    let Some(pane) = cx.pane() else { return };
    if s.tab != PR_TAB_CODE_REVIEWS {
        return;
    }
    pane.relayout();
    pane.scroll_after_layout(s.reviews.list_scroll);
}

/// The header's back while a review is open: true when it closed it (C `screen_pulls_reviews_back`).
pub(crate) fn reviews_back(s: &mut PullScreen, cx: &Cx) -> bool {
    if s.tab != PR_TAB_CODE_REVIEWS || !s.reviews.open {
        return false;
    }
    review_close(s, cx);
    true
}

/// The page offset that brings content rows [top, bottom) into view under the pinned header with the least scrolling,
/// 8px clear of either edge.
fn reveal_offset(pane: &Pane, top: i32, bottom: i32, pin_bottom: i32) -> i32 {
    let view = pane.content_rect();
    let scroll = pane.scroll_y();
    let height = view.bottom - view.top;
    if top < scroll + pin_bottom {
        return top - pin_bottom - crate::theme::px(8);
    }
    if bottom > scroll + height {
        return bottom - height + crate::theme::px(8);
    }
    scroll
}

/// Keeps the selected review row in view on the page, which lays the table out without a region of its own.
fn reveal_row(s: &mut PullScreen, cx: &Cx) {
    let Some(pane) = cx.pane() else { return };
    let mut d = Doc::new();
    d.begin(pane.content_width());
    s.layout(cx, &mut d);
    let id = s.reviews.review_id as isize;
    if let Some(it) = d.items.iter().find(|it| it.action == ACT_REVIEW_ROW && it.arg == id) {
        pane.scroll_after_layout(reveal_offset(&pane, it.rc.top, it.rc.bottom, d.pin_bottom));
    }
}

fn navigation_key(vk: u32) -> bool {
    [VK_UP, VK_DOWN, VK_HOME, VK_END].iter().any(|k| k.0 as u32 == vk)
}

fn index_of(records: &Json, id: i64) -> Option<usize> {
    records.items().iter().position(|r| code_review_id(r) == id)
}

/// Where a navigation key moves the selection among `count` rows; without one, it starts from an end.
fn step(at: Option<usize>, count: usize, vk: u32) -> usize {
    if vk == VK_HOME.0 as u32 || (at.is_none() && vk == VK_DOWN.0 as u32) {
        return 0;
    }
    let Some(at) = at.filter(|_| vk != VK_END.0 as u32) else { return count - 1 };
    if vk == VK_UP.0 as u32 {
        return at.saturating_sub(1);
    }
    if at + 1 < count { at + 1 } else { at }
}

/// Up/Down and Home/End select findings, keeping their table in view on the page.
fn finding_key(s: &mut PullScreen, cx: &Cx, vk: u32) -> bool {
    let r = &mut s.reviews;
    let Some(findings) = r.items.as_ref().and_then(|items| code_review_find(items, r.review_id)).map(|v| v.get("findings")) else {
        return false;
    };
    if findings.count() == 0 {
        return false;
    }
    r.finding_id = code_review_id(findings.at(step(index_of(findings, r.finding_id), findings.count(), vk)));
    r.reveal_row = true;
    r.reset_inspector = true;
    // The table's region keeps its place on the page whichever finding is selected.
    let Some(pane) = cx.pane() else { return true };
    pane.relayout();
    let table = pane.with_doc(|d| d.regions.first().map(|g| (g.view.top, g.view.bottom, d.pin_bottom)));
    if let Some((top, bottom, pin_bottom)) = table {
        pane.scroll_after_layout(reveal_offset(&pane, top, bottom, pin_bottom));
    }
    true
}

/// PageUp/PageDown page the wide inspector, which scrolls on its own beside the table.
fn inspector_key(cx: &Cx, vk: u32) -> bool {
    let Some(pane) = cx.pane() else { return false };
    let Some(view) = pane.with_doc(|d| d.regions.get(1).map(|g| g.view)) else { return false };
    let page = (view.bottom - view.top - crate::theme::px(32)).max(crate::theme::px(32));
    pane.region_wheel(view.left, view.top, if vk == VK_NEXT.0 as u32 { page } else { -page })
}

/// The table's and the findings' arrow keys, Enter and the inspector's paging; true when handled. Leaving an opened
/// review is the pane's back (`reviews_back`), so the header button and back keys agree (C `screen_pulls_reviews_key`).
pub(crate) fn reviews_key(s: &mut PullScreen, cx: &Cx, vk: u32, ctrl: bool, shift: bool) -> bool {
    if ctrl || shift || cx.pane().is_none() || s.tab != PR_TAB_CODE_REVIEWS {
        return false;
    }
    if !reviews_sync(s) || s.reviews.items.is_none() {
        return false;
    }
    if s.reviews.open {
        if vk == VK_PRIOR.0 as u32 || vk == VK_NEXT.0 as u32 {
            return inspector_key(cx, vk);
        }
        return navigation_key(vk) && finding_key(s, cx, vk);
    }
    // In the table, Up/Down and Home/End select a review and Enter opens its findings.
    let r = &mut s.reviews;
    let Some(items) = r.items.as_ref() else { return false };
    if vk == VK_RETURN.0 as u32 && code_review_find(items, r.review_id).is_some() {
        let id = r.review_id;
        review_open(s, cx, id);
        return true;
    }
    if !navigation_key(vk) || items.count() == 0 {
        return false;
    }
    r.review_id = code_review_id(items.at(step(index_of(items, r.review_id), items.count(), vk)));
    if let Some(pane) = cx.pane() {
        pane.relayout();
    }
    reveal_row(s, cx);
    true
}
