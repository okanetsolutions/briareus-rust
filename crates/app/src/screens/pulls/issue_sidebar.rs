//! Port of app/screen_pulls_issue_sidebar.c: the issue's sidebar, as GitHub's: what can be done here, then who and
//! what it is filed under.

use super::internal::*;
use super::pull_sidebar::{side_edit_button, side_heading, side_project, side_projects_none};
use crate::common::{doc_label_chips, doc_linked_row};
use crate::doc::{ButtonStyle, Doc};
use crate::store;
use crate::theme::{DT_END_ELLIPSIS, DT_SINGLELINE, DT_WORDBREAK, FontId, format_relative, px, theme};
use briareus_core::board::{board_link_is_foreign, issue_is_epic, safe_web_url};

impl IssueScreen {
    fn side_actions(&self, doc: &mut Doc, c: Col, count: &mut i32) {
        if self.is_closed() {
            return;
        }
        let (start, close) = (store::supports("start_session"), store::supports("close_issue"));
        if !start && !close {
            return;
        }
        let t = theme();
        side_heading(doc, c, count, if self.busy { "Actions \u{B7} starting\u{2026}" } else { "Actions" });
        if start && issue_is_epic(&self.issue) {
            let text = "An epic is worked by an orchestrator, one sub-issue at a time. Start it from the web dashboard, where its models are picked, or start one of its sub-issues here.";
            doc.text(c.x, c.w, text, FontId::Caption, t.secondary, DT_WORDBREAK);
        } else if start {
            let label = if self.busy { "Starting\u{2026}" } else { "Start a session on this issue" };
            doc.button(c.x, c.w, label, ButtonStyle::Prominent, ACT_ISSUE_START, 0, !self.busy && !self.uncertain);
            doc.space(px(8));
            let text = if self.run_active() {
                "A session is already working on this issue; it is listed under Sessions. A second one is a paid agent doing the same work."
            } else if self.open_pulls() > 0 {
                "A pull request is already answering this issue. A second session is a paid agent working on the same thing."
            } else {
                "The session reads the issue, implements it on a branch of its own and opens a pull request closing it. It runs a paid agent on this project\u{2019}s configured model."
            };
            doc.text(c.x, c.w, text, FontId::Caption, t.secondary, DT_WORDBREAK);
        }
        if close {
            if start {
                doc.space(px(12));
            }
            let label = if self.closing { "Closing\u{2026}" } else { "Close issue \u{25BE}" };
            doc.button(c.x, c.w, label, ButtonStyle::Bordered, ACT_ISSUE_CLOSE, 0, !self.closing);
            doc.space(px(8));
            let text = if self.open_pulls() > 0 {
                "Closes it on GitHub now. The pull requests answering it stay open; merging one later will not close it again."
            } else {
                "Closes it on GitHub, as completed or as not planned, with a comment first if you write one."
            };
            doc.text(c.x, c.w, text, FontId::Caption, t.secondary, DT_WORDBREAK);
        }
    }

    fn side_projects(&self, doc: &mut Doc, c: Col, count: &mut i32) {
        let Some(detail) = &self.detail else { return };
        let projects = detail.get("projects");
        side_heading(doc, c, count, "Projects");
        for (i, p) in projects.items().iter().enumerate() {
            if i > 0 {
                doc.space(px(10));
            }
            side_project(doc, c, p, None, ACT_ISSUE_PROJECT, i as isize);
        }
        if projects.count() == 0 {
            side_projects_none(doc, c, detail.get("projectsError").str());
        }
    }

    /// C `screen_pulls_issue_layout_sidebar`.
    pub(crate) fn layout_sidebar(&self, doc: &mut Doc, c: Col) {
        let t = theme();
        let issue = &self.issue;
        let repo = self.project.repo.as_str();
        let mut count = 0;
        self.side_actions(doc, c, &mut count);
        side_heading(doc, c, &mut count, "Assignees");
        for (i, a) in issue.assignees.iter().enumerate() {
            if i > 0 {
                doc.space(px(4));
            }
            doc.text(c.x, c.w, a, FontId::FootnoteSemibold, t.ink, DT_SINGLELINE | DT_END_ELLIPSIS);
        }
        if issue.assignees.is_empty() {
            doc.text(c.x, c.w, "No one", FontId::Caption, t.secondary, DT_SINGLELINE);
        }
        if self.editable() {
            side_edit_button(doc, c, "Edit assignees \u{25BE}", ACT_ISSUE_ASSIGNEES, !self.editing);
        }
        side_heading(doc, c, &mut count, "Labels");
        if !issue.labels.is_empty() {
            doc_label_chips(doc, c.x, c.w, &issue.labels, t.canvas);
        } else {
            doc.text(c.x, c.w, "None yet", FontId::Caption, t.secondary, DT_SINGLELINE);
        }
        if self.editable() {
            side_edit_button(doc, c, "Edit labels\u{2026}", ACT_ISSUE_LABELS, !self.editing);
        }
        if let Some(detail) = &self.detail {
            let ty = detail.get("type").str();
            side_heading(doc, c, &mut count, "Type");
            let (font, color) = if ty.is_some() { (FontId::Footnote, t.ink) } else { (FontId::Caption, t.secondary) };
            doc.text(c.x, c.w, ty.unwrap_or("No type"), font, color, DT_SINGLELINE | DT_END_ELLIPSIS);
        }
        self.side_projects(doc, c, &mut count);
        side_heading(doc, c, &mut count, "Milestone");
        let (font, color) = if issue.milestone.is_some() { (FontId::Footnote, t.ink) } else { (FontId::Caption, t.secondary) };
        doc.text(c.x, c.w, issue.milestone.as_deref().unwrap_or("No milestone"), font, color, DT_WORDBREAK);
        side_heading(doc, c, &mut count, "Relationships");
        if let Some(parent) = &issue.parent {
            doc.text(c.x, c.w, "Parent issue", FontId::Caption, t.secondary, DT_SINGLELINE);
            doc.space(px(2));
            let linked = !board_link_is_foreign(parent, repo) || parent.url.as_deref().is_some_and(safe_web_url);
            doc_linked_row(doc, c.x, c.w, parent, repo, if linked { ACT_ISSUE_PARENT } else { 0 }, 0);
        } else {
            doc.text(c.x, c.w, "None yet", FontId::Caption, t.secondary, DT_SINGLELINE);
        }
        side_heading(doc, c, &mut count, "Development");
        let open_pulls = self.open_pulls();
        if open_pulls > 0 {
            let text = if open_pulls == 1 {
                "Successfully merging this pull request may close this issue."
            } else {
                "Successfully merging one of these pull requests may close this issue."
            };
            doc.text(c.x, c.w, text, FontId::Caption, t.secondary, DT_WORDBREAK);
            doc.space(px(6));
        } else if issue.pulls.is_empty() {
            doc.text(c.x, c.w, "No pull request yet", FontId::Caption, t.secondary, DT_SINGLELINE);
        }
        for (i, pull) in issue.pulls.iter().enumerate() {
            let foreign = board_link_is_foreign(pull, repo) || !store::supports("pull");
            if i > 0 {
                doc.space(px(2));
            }
            let action = if !foreign || pull.url.as_deref().is_some_and(safe_web_url) { ACT_ISSUE_PULL } else { 0 };
            doc_linked_row(doc, c.x, c.w, pull, repo, action, i as isize);
        }
        if let Some(updated) = issue.updated_at {
            side_heading(doc, c, &mut count, "Updated");
            doc.text(c.x, c.w, &format_relative(updated), FontId::Footnote, t.ink, DT_SINGLELINE);
        }
    }
}
