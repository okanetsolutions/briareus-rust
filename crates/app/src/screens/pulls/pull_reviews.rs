//! Port of app/screen_pulls_pull_reviews.c: reading and polling the Code reviews tab, opening and closing a review,
//! its keys and back. TODO(pulls): port. The signatures below are the family's contract; the bodies are stand-ins.

#[allow(unused_imports)]
use super::internal::*;
use crate::screens::Cx;
use crate::store::Request;

/// Drops the reviews read, cancelling the read (C `screen_pulls_reviews_clear`).
pub(crate) fn reviews_clear(_s: &mut PullScreen) {}

/// Drops what was read for another connection or scope; true when what is kept is this connection's
/// (C `screen_pulls_reviews_sync`).
pub(crate) fn reviews_sync(_s: &mut PullScreen) -> bool {
    false
}

/// Whether a completion is the tab's read for this connection (C `screen_pulls_reviews_current`).
pub(crate) fn reviews_current(_s: &PullScreen, _req: &Request) -> bool {
    false
}

/// Reads the reviews, again on `refresh` (C `screen_pulls_reviews_load`).
pub(crate) fn reviews_load(_s: &mut PullScreen, _cx: &Cx, _refresh: bool) {}

/// The poller's tick: reads them again while a review runs (C `screen_pulls_reviews_poll`).
pub(crate) fn reviews_poll(_s: &mut PullScreen, _cx: &Cx) {}

/// The screen is (or stops being) on top (C `screen_pulls_reviews_visible`).
pub(crate) fn reviews_visible(_s: &mut PullScreen, _cx: &Cx, _shown: bool) {}

/// Opens review `id`'s findings in the tab (C `screen_pulls_review_open`).
pub(crate) fn review_open(_s: &mut PullScreen, _cx: &Cx, _id: i64) {}

/// Back to the table (C `screen_pulls_review_close`).
pub(crate) fn review_close(_s: &mut PullScreen, _cx: &Cx) {}

/// The header's back while a review is open: true when it closed it (C `screen_pulls_reviews_back`).
pub(crate) fn reviews_back(_s: &mut PullScreen, _cx: &Cx) -> bool {
    false
}

/// The table's and the findings' arrow keys, Enter and Escape; true when handled (C `screen_pulls_reviews_key`).
pub(crate) fn reviews_key(_s: &mut PullScreen, _cx: &Cx, _vk: u32, _ctrl: bool, _shift: bool) -> bool {
    false
}
