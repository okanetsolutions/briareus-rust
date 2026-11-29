//! Port of app/screen_pulls_list_issues.c: the Issues tab, its pages past the board's cut, and closing an issue on it.
//! TODO(pulls): port. The signatures below are the family's contract; the bodies are stand-ins.

#[allow(unused_imports)]
use super::internal::*;
use crate::pane::Pane;

/// An issue the issue screen closed leaves the board under it in `pane` (C `screen_pulls_board_issue_closed`).
pub(crate) fn board_issue_closed(_pane: Option<&Pane>, _repo: &str, _number: i32) {}
