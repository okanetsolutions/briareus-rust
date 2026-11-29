//! Port of app/screen_pulls_pull_sidebar.c: GitHub's sidebar (actions, checks, reviewers, assignees, labels,
//! development, projects) and the pieces the issue's sidebar shares. TODO(pulls): port. The signatures below are the
//! family's contract; the bodies are stand-ins.

#[allow(unused_imports)]
use super::internal::*;
use crate::doc::Doc;
use crate::screens::Cx;
use briareus_core::json::Json;

/// A sidebar section's heading, a rule above every one but the first; counts them in `count`
/// (C `screen_pulls_side_heading`).
pub(crate) fn side_heading(_doc: &mut Doc, _c: Col, _count: &mut i32, _title: &str) {}

/// A section's edit button (C `screen_pulls_side_edit_button`).
pub(crate) fn side_edit_button(_doc: &mut Doc, _c: Col, _text: &str, _action: i32, _enabled: bool) {}

/// One project the item is on, with its Status and fields; `from` names the issue it comes through
/// (C `screen_pulls_side_project`).
pub(crate) fn side_project(_doc: &mut Doc, _c: Col, _p: &Json, _from: Option<&str>, _action: i32, _arg: isize) {}

/// "None yet", or why GitHub would not say (C `screen_pulls_side_projects_none`).
pub(crate) fn side_projects_none(_doc: &mut Doc, _c: Col, _refused: Option<&str>) {}

/// The pull request's sidebar (C `screen_pulls_layout_sidebar`).
pub(crate) fn layout_sidebar(_s: &mut PullScreen, _cx: &Cx, _doc: &mut Doc, _c: Col) {}
