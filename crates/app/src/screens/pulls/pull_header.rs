//! Port of app/screen_pulls_pull_header.c: the title, state and toolbar, and the tab row. TODO(pulls): port. The
//! signatures below are the family's contract; the bodies are stand-ins.

#[allow(unused_imports)]
use super::internal::*;
use crate::doc::{ButtonSpec, Doc};
use crate::screens::Cx;

/// The width a row of toolbar buttons takes (C `screen_pulls_toolbar_width`).
pub(crate) fn toolbar_width(_buttons: &[ButtonSpec]) -> i32 {
    0
}

/// Who opened it (C `screen_pulls_pull_author`).
pub(crate) fn pull_author(_s: &PullScreen) -> Option<&str> {
    None
}

/// Its description: `pull`'s, else the one `pull_files` read (C `screen_pulls_pull_body`).
pub(crate) fn pull_body(_s: &PullScreen) -> Option<&str> {
    None
}

/// The title block (C `screen_pulls_layout_header`).
pub(crate) fn layout_header(_s: &mut PullScreen, _cx: &Cx, _doc: &mut Doc, _c: Col) {}

/// Every conversation list it can read was read (C `screen_pulls_conv_read`).
pub(crate) fn conv_read(_s: &PullScreen) -> bool {
    false
}

/// The session the Run tab follows: the one serving it, else the one preparing it (C `screen_pulls_run_target`).
pub(crate) fn run_target(s: &PullScreen) -> Option<&str> {
    s.run_session.as_deref().or(s.log_session.as_deref())
}

/// The tab row (C `screen_pulls_layout_tabs`).
pub(crate) fn layout_tabs(_s: &mut PullScreen, _cx: &Cx, _doc: &mut Doc, _c: Col) {}
