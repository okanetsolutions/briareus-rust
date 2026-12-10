//! Port of app/screen_pulls_pull_reviews_layout.c: the Code reviews tab's layout: the table of reviews under the review
//! outcome, its security pass and the approvals card, or the page of the review opened from it with its findings table
//! and the inspector beside or below it.

use super::internal::*;
use super::pull_review_decisions::review_decisions_layout;
use super::pull_review_details::reviews_details;
use super::pull_review_outcome::review_outcome;
use super::pull_review_page::review_page;
use super::pull_review_security::review_security;
use super::pull_review_writes::{review_approvals_layout, review_approvals_layout_begin};
use super::pull_reviews::reviews_sync;
use super::pull_reviews_history::review_history;
use super::pull_reviews_table::reviews_table;
use crate::doc::{Doc, Paint};
use crate::screens::Cx;
use crate::theme::{DT_WORDBREAK, FontId, px, theme};
use briareus_core::code_reviews::code_review_find;
use briareus_core::json::Json;
use windows::Win32::Foundation::RECT;

/// Scrolls the table's region (the last laid out) to bring the selected finding into view, once after it was asked for.
fn reveal_selection(s: &mut PullScreen, doc: &mut Doc, first: usize, last: usize) {
    if !s.reviews.reveal_row {
        return;
    }
    s.reviews.reveal_row = false;
    let Some(view) = doc.regions.last().map(|r| r.view) else { return };
    let id = s.reviews.finding_id as isize;
    let Some(rc) = doc.items[first..last.min(doc.items.len())]
        .iter()
        .find(|it| it.action == ACT_REVIEW_FINDING && it.arg == id)
        .map(|it| it.rc)
    else {
        return;
    };
    let delta = if rc.top < view.top {
        rc.top - view.top
    } else if rc.bottom > view.bottom {
        rc.bottom - view.bottom
    } else {
        0
    };
    doc.region_wheel(view.left, view.top, delta);
}

/// The Code reviews tab: the table of reviews, or the findings of the one opened from it
/// (C `screen_pulls_layout_reviews`).
pub(crate) fn layout_reviews(s: &mut PullScreen, cx: &Cx, doc: &mut Doc, c: Col) {
    let t = theme();
    // Until the editor lays its reason box out again.
    s.reviews.reason_laid = false;
    review_approvals_layout_begin(s);
    if !reviews_sync(s) {
        doc.notice(
            c.ix,
            c.iw,
            "Stored code reviews are not supported by this server or token. Update the server or check project read access.",
        );
        review_approvals_layout(s, cx, doc, c.ix, c.iw);
        review_decisions_layout(&s.reviews, doc, c);
        return;
    }
    let r = &s.reviews;
    if let Some(error) = &r.save_error {
        doc.notice(c.ix, c.iw, error);
    }
    if let Some(error) = &r.error {
        doc.notice(c.ix, c.iw, error);
        let note = if r.items.is_some() {
            "Previous snapshot below; totals may be stale. F5 retries."
        } else {
            "Review results are unavailable. F5 retries."
        };
        doc.text(c.ix, c.iw, note, FontId::Footnote, t.secondary, DT_WORDBREAK);
    }
    let Some(items) = &r.items else {
        if r.error.is_none() {
            doc.loading(c.ix, c.iw, Some("Loading stored code reviews\u{2026}"));
        }
        review_approvals_layout(s, cx, doc, c.ix, c.iw);
        review_decisions_layout(&s.reviews, doc, c);
        return;
    };
    let review = if r.open { code_review_find(items, r.review_id).cloned() } else { None };
    let empty = items.count() == 0;
    if let Some(review) = review {
        review_page(s, cx, doc, c, &review);
        return;
    }
    // What the pull request's review amounts to, its security pass and the approvals it asks for head the table, and
    // the note when there is none yet.
    review_outcome(s, cx, doc, c);
    review_security(s, doc, c);
    review_approvals_layout(s, cx, doc, c.ix, c.iw);
    if empty {
        doc.text(c.ix, c.iw, "No stored code reviews.", FontId::Body, t.secondary, DT_WORDBREAK);
    } else {
        review_history(s, doc, c);
    }
    review_decisions_layout(&s.reviews, doc, c);
}

/// A review's findings table. On a wide pane the selected finding sits beside it: both share the viewport, scroll on
/// their own and end with the longer of the two. Otherwise the detail follows a bounded table
/// (C `screen_pulls_review_findings`). `review` is a clone, not borrowed from `s`.
pub(crate) fn review_findings(s: &mut PullScreen, cx: &Cx, doc: &mut Doc, c: Col, review: &Json) {
    let wide = c.iw >= px(1100);
    let (top, gap) = (doc.y, px(28));
    let (mut table, mut detail) = (c, c);
    if wide {
        table.iw = (c.iw - gap) / 2;
        detail.ix = table.ix + table.iw + gap;
        detail.iw = c.iw - table.iw - gap;
    }
    reviews_table(s, doc, table, review, true);
    let (first, body_top) = (doc.count(), doc.y);
    reviews_table(s, doc, table, review, false);
    let (last, bottom) = (doc.count(), doc.y);
    if !wide {
        // Only as tall as its rows, up to a bound that leaves the detail in reach.
        let height = (bottom - body_top).min(px(240));
        let view = RECT { left: table.ix, top: body_top, right: table.ix + table.iw, bottom: body_top + height };
        doc.region(first, last, &view, bottom);
        reveal_selection(s, doc, first, last);
        doc.y = view.bottom + px(20);
        reviews_details(s, doc, detail, review);
        s.reviews.reset_inspector = false;
        return;
    }
    doc.y = top;
    let detail_first = doc.count();
    reviews_details(s, doc, detail, review);
    let (detail_last, detail_bottom) = (doc.count(), doc.y);
    let viewport = cx.pane().map_or(RECT { left: 0, top: 0, right: doc.width, bottom: px(900) }, |p| p.content_rect());
    let height = (viewport.bottom - viewport.top - top - px(18)).max(px(240));
    let end = bottom.max(detail_bottom).min(top + height);
    let view = RECT { left: table.ix, top: body_top, right: table.ix + table.iw, bottom: end };
    doc.region(first, last, &view, bottom);
    reveal_selection(s, doc, first, last);
    // The inspector keeps its position on a background refresh, and starts at the top for another finding.
    let index = doc.regions.len();
    if s.reviews.reset_inspector && index < doc.regions_kept() {
        doc.reset_region_scroll(index);
    }
    let inspector = RECT { left: detail.ix, top, right: detail.ix + detail.iw, bottom: end };
    doc.region(detail_first, detail_last, &inspector, detail_bottom);
    // A fine divider separates the two reading surfaces without adding another card.
    let line = theme().line;
    let rule = RECT { left: detail.ix - gap / 2, top, right: detail.ix - gap / 2 + 1, bottom: end };
    let i = doc.add(&rule, Paint::Custom(Box::new(move |_, _, cv, rc| cv.fill_rect(rc, line))));
    if let Some(it) = doc.item_mut(i) {
        it.fill = line;
    }
    doc.y = end;
    s.reviews.reset_inspector = false;
}
