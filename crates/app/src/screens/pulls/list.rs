//! Port of app/screen_pulls.c: the board screen itself. TODO(pulls): port.

#[allow(unused_imports)]
use super::internal::*;
use crate::doc::Doc;
use crate::screens::{Cx, Screen, ScreenRef};
use briareus_core::json::Json;
use briareus_core::models::Project;

/// Where the issue screen keeps its read of issue `number`, which the board and the pull request screen share.
pub(crate) fn saved_issue_key(repo: &str, number: i32) -> String {
    format!("issue:{repo}#{number}")
}

/// An issue's Status on the first of its project boards that gives it one; `None` on none.
pub(crate) fn issue_project_status(issue: &Json) -> Option<&str> {
    issue.get("projects").items().iter().find_map(|p| p.get("status").str_nonempty())
}

impl Screen for PullsScreen {
    fn layout(&mut self, _cx: &Cx, _doc: &mut Doc) {}
}

/// C `pulls_screen_new`: a project's board, id "pulls:<repo>".
pub fn new(project: &Project) -> ScreenRef {
    let s = PullsScreen { project: project.clone(), ..Default::default() };
    ScreenRef::new(Some(&format!("pulls:{}", project.repo)), s)
}
