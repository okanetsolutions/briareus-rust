//! Port of app/screen_pulls_pull_loading.c: reading the pull request, its board row, catalog, sessions, description and
//! conversation. TODO(pulls): port.

#[allow(unused_imports)]
use super::internal::*;
use briareus_core::board::PullSummary;

/// The board's row for it: the one read this visit, else the one it was opened with (C `screen_pulls_board_row`).
pub(crate) fn board_row(s: &PullScreen) -> Option<&PullSummary> {
    if s.row_read { s.row.as_ref() } else { s.row.as_ref().or(s.summary.as_ref()) }
}

/// Whether it is open: its own read's state, or while unread whether the board lists it (C `screen_pulls_is_open`).
pub(crate) fn is_open(s: &PullScreen) -> bool {
    if s.pr.is_null() { board_row(s).is_some() } else { s.pr.get("state").str() == Some("open") }
}
