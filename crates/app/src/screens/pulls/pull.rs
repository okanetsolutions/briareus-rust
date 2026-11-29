//! Port of app/screen_pulls_pull.c: the pull request screen. TODO(pulls): port.

#[allow(unused_imports)]
use super::internal::*;
use crate::doc::Doc;
use crate::screens::{Cx, Screen, ScreenRef};
use briareus_core::board::{PullSummary, StackPosition};
use briareus_core::models::Project;

impl Screen for PullScreen {
    fn layout(&mut self, _cx: &Cx, _doc: &mut Doc) {}
}

/// C `pull_detail_screen_new`, id "pull:<repo>#<number>" (check the C for the exact id).
pub fn pull_detail_new(project: &Project, number: i32, stack: Option<&StackPosition>, summary: Option<&PullSummary>) -> ScreenRef {
    let s = PullScreen { project: project.clone(), number, stack: stack.cloned(), summary: summary.cloned(), ..Default::default() };
    ScreenRef::new(Some(&format!("pull:{}#{}", project.repo, number)), s)
}

/// C `pull_code_reviews_screen_new`: the pull request opened on its Code reviews tab.
pub fn pull_code_reviews_new(project: &Project, number: i32) -> ScreenRef {
    pull_detail_new(project, number, None, None)
}

/// The board's ▶ Run on a row: opens the pull request on its Run tab (C `screen_pulls_board_open_run`).
pub(crate) fn board_open_run(_s: &mut PullsScreen, _cx: &Cx, _index: usize) {}
