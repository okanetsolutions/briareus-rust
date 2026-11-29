//! Port of app/screen_pulls_issue.c: the issue screen. TODO(pulls): port.

#[allow(unused_imports)]
use super::internal::*;
use crate::doc::Doc;
use crate::screens::{Cx, Screen, ScreenRef};
use briareus_core::board::IssueSummary;
use briareus_core::models::Project;

impl Screen for IssueScreen {
    fn layout(&mut self, _cx: &Cx, _doc: &mut Doc) {}
}

/// C `issue_detail_screen_new`, id "issue:<repo>#<number>".
pub fn issue_detail_new(project: &Project, issue: &IssueSummary) -> ScreenRef {
    let s = IssueScreen { project: project.clone(), issue: issue.clone(), ..Default::default() };
    ScreenRef::new(Some(&format!("issue:{}#{}", project.repo, issue.number)), s)
}
