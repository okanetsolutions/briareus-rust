//! Port of app/screen_pulls_issue_body.c: the issue's page (its title and state, its description, an epic's
//! sub-issues, the conversations on it) with the timeline and sidebar beside it, and its header.

use super::internal::*;
use super::issue::issue_detail_new;
use super::pull::pull_detail_new;
use super::pull_badges::{col_box, col_make, doc_flow, doc_pill, flow_add, flow_new, section_box};
use super::pull_conversation::comment_begin;
use super::pull_header::toolbar_width;
use crate::app;
use crate::common::{doc_epic_progress, doc_issue_row, doc_linked_row, doc_session_row, pulls_retry_deadline};
use crate::doc::{ButtonSpec, ButtonStyle, Doc};
use crate::screens::{Cx, HeaderButton, HeaderInfo};
use crate::store;
use crate::theme::{
    Color, DT_SINGLELINE, DT_WORDBREAK, FontId, format_cost, format_event_time, format_relative, open_web_url, px, theme,
};
use briareus_core::board::{
    BoardLink, IssueSummary, board_link_is_foreign, issue_is_epic, issue_open_sub_issues, issues_find, pulls_find, safe_web_url,
};
use briareus_core::markdown::visible_markdown;
use briareus_core::models::board_date_parse;

impl IssueScreen {
    /// A conversation on it is still working (C `screen_pulls_issue_run_active`).
    pub(crate) fn run_active(&self) -> bool {
        self.runs.iter().any(|r| r.is_active())
    }

    /// What the conversations on this issue spent, each counted with the workers it ordered; `None` when none was
    /// priced.
    fn runs_cost(&self) -> Option<f64> {
        let costs: Vec<f64> = self
            .runs
            .iter()
            .filter_map(|r| r.raw.get("usage").get("costUsd").num().or_else(|| r.raw.get("costUsd").num()))
            .collect();
        (!costs.is_empty()).then(|| costs.iter().sum())
    }

    /// The pull requests still open among those linked to it; the full read lists merged and closed ones too
    /// (C `screen_pulls_issue_open_pulls`).
    pub(crate) fn open_pulls(&self) -> usize {
        self.issue.pulls.iter().filter(|p| p.state.as_deref().is_none_or(|s| s == "open")).count()
    }

    /// An issue of this repository opens here, from its board row when it has one; any other on GitHub
    /// (C `screen_pulls_issue_open_link`).
    pub(crate) fn open_link(&self, cx: &Cx, link: &BoardLink) {
        if !board_link_is_foreign(link, &self.project.repo) {
            if let Some(row) = issues_find(&self.board_issues, link.number) {
                app::push_from(cx.screen(), issue_detail_new(&self.project, row));
                return;
            }
            if store::supports("issue") {
                let bare = IssueSummary { number: link.number, title: link.title.clone(), url: link.url.clone(), ..Default::default() };
                app::push_from(cx.screen(), issue_detail_new(&self.project, &bare));
                return;
            }
        }
        open_web_url(link.url.as_deref().unwrap_or(""));
    }

    /// C `screen_pulls_issue_open_pull`.
    pub(crate) fn open_pull(&self, cx: &Cx, link: &BoardLink) {
        if board_link_is_foreign(link, &self.project.repo) || !store::supports("pull") {
            open_web_url(link.url.as_deref().unwrap_or(""));
        } else {
            let row = pulls_find(&self.board_pulls, link.number);
            app::push_from(cx.screen(), pull_detail_new(&self.project, link.number, None, row));
        }
    }

    /// The state pill: GitHub's green Open, purple Closed, and grey for one closed as not planned or a duplicate.
    fn state(&self) -> (&'static str, Color) {
        let t = theme();
        let detail = self.detail.as_ref();
        let mut state = detail.and_then(|d| d.get("state").str());
        let mut reason = detail.and_then(|d| d.get("stateReason").str());
        if self.closed {
            state = Some("closed");
            reason = self.closed_reason.as_deref();
        }
        if state == Some("closed") {
            let aside = matches!(reason, Some("not_planned" | "duplicate"));
            return ("closed", if aside { t.muted } else { t.accent });
        }
        // Off the board and not read on its own (yet): it may well be closed.
        if self.detail.is_none() && self.gone {
            return ("not on the board", t.muted);
        }
        ("open", t.ok)
    }

    /// C `screen_pulls_issue_is_closed`.
    pub(crate) fn is_closed(&self) -> bool {
        self.state().0 == "closed"
    }

    /// C `screen_pulls_issue_editable`.
    pub(crate) fn editable(&self) -> bool {
        store::supports("update_issue") && !self.closed
    }

    fn detail_body(&self) -> Option<&str> {
        self.detail.as_ref().and_then(|d| d.get("body").str())
    }

    /// The title with its number, then the state pill and GitHub's sentence beside it: who opened it, when, its
    /// comments.
    fn layout_header(&self, doc: &mut Doc, c: Col) {
        let t = theme();
        let issue = &self.issue;
        let mut buttons = Vec::new();
        // The description is the issue's own read; without it an edit would start from nothing.
        if self.editable() {
            let text = if self.editing { "Saving\u{2026}" } else { "Edit" };
            let enabled = !self.editing && self.detail_body().is_some();
            buttons.push(ButtonSpec { glyph: '\0', text: text.into(), style: ButtonStyle::Bordered, action: ACT_ISSUE_EDIT, arg: 0, enabled });
        }
        if issue.url.as_deref().is_some_and(safe_web_url) {
            let text = "Open in GitHub \u{2197}";
            buttons.push(ButtonSpec { glyph: '\0', text: text.into(), style: ButtonStyle::Bordered, action: ACT_ISSUE_OPEN, arg: 0, enabled: true });
        }
        let bn = !buttons.is_empty();
        let tw = if bn { toolbar_width(&buttons) + px(2) } else { 0 };
        let beside = !bn || c.iw - tw - px(16) >= px(320);
        let top = doc.y;
        let mut buttons_bottom = top;
        if bn && beside {
            doc.y = top + px(3);
            doc.button_row(c.ix + c.iw - tw, tw, &buttons);
            buttons_bottom = doc.y;
            doc.y = top;
        } else if bn {
            doc.button_row(c.ix, c.iw, &buttons);
            doc.space(px(12));
        }
        let mut title = flow_new(crate::canvas::font_height(FontId::Title) + px(6));
        flow_add(&mut title, &format!("{} ", issue.title), FontId::Title, t.ink, false);
        flow_add(&mut title, &format!("#{}", issue.number), FontId::Title, t.muted, false);
        doc_flow(doc, c.ix, if bn && beside { c.iw - tw - px(16) } else { c.iw }, 0, title);
        if doc.y < buttons_bottom {
            doc.y = buttons_bottom;
        }
        doc.space(px(10));
        let (state, color) = self.state();
        let y = doc.y;
        let pw = doc_pill(doc, c.ix, y, state, color);
        let mut f = flow_new(px(26));
        if let Some(author) = &issue.author {
            flow_add(&mut f, &format!("{author} "), FontId::FootnoteSemibold, t.ink, false);
        }
        if let Some(created) = issue.created_at {
            let opened = if issue.author.is_some() { "opened this issue" } else { "Opened" };
            flow_add(&mut f, &format!("{opened} {} ", format_relative(created)), FontId::Footnote, t.muted, false);
        }
        if state == "closed"
            && let Some(closed_at) = self.detail.as_ref().and_then(|d| d.get("closedAt").str()).and_then(board_date_parse)
        {
            flow_add(&mut f, &format!("\u{B7} closed {} ", format_relative(closed_at)), FontId::Footnote, t.muted, false);
        }
        if issue.comments > 0 {
            let n = format!("\u{B7} {} comment{}", issue.comments, if issue.comments == 1 { "" } else { "s" });
            flow_add(&mut f, &n, FontId::Footnote, t.muted, false);
        }
        if !f.runs.is_empty() {
            doc_flow(doc, c.ix + pw + px(10), c.iw - pw - px(10), 0, f);
        }
        if doc.y < y + px(26) {
            doc.y = y + px(26);
        }
    }

    /// The opening comment: the issue's body as GitHub shows it (C `screen_pulls_issue_layout_body`).
    pub(crate) fn layout_body(&self, doc: &mut Doc, c: Col) {
        if !store::supports("issue") {
            return;
        }
        let t = theme();
        let issue = &self.issue;
        let what = if issue.author.is_some() { "opened" } else { "Description" };
        let when = match issue.created_at {
            Some(created) => format!("{what} \u{B7} {}", format_relative(created)),
            None => what.to_string(),
        };
        let h = CommentHeadData { author: issue.author.clone().unwrap_or_default(), when, ..Default::default() };
        let (bx, ix, iw) = comment_begin(doc, c, h, 0, 0);
        match &self.detail {
            None => {
                let text = if self.detail_error.is_some() { "The description could not be read." } else { "Loading the description\u{2026}" };
                doc.text(ix, iw, text, FontId::Callout, t.secondary, DT_WORDBREAK);
            }
            Some(_) => {
                let trimmed = visible_markdown(self.detail_body().unwrap_or(""));
                if !trimmed.is_empty() {
                    doc.markdown(ix, iw, &trimmed, FontId::Callout);
                } else {
                    doc.text(ix, iw, "No description provided.", FontId::CalloutItalic, t.secondary, DT_WORDBREAK);
                }
            }
        }
        doc.box_end(bx, px(16));
    }

    /// An epic's sub-issues: the open ones on the board drawn as the board draws them, every other one as a link
    /// (C `screen_pulls_issue_layout_subs`).
    pub(crate) fn layout_subs(&self, doc: &mut Doc, c: Col) {
        let t = theme();
        let issue = &self.issue;
        if !issue_is_epic(issue) {
            return;
        }
        let repo = self.project.repo.as_str();
        let open = issue.sub_issues - issue.sub_issues_done;
        doc.section(c.x, c.w, "Sub-issues");
        let done = format!("{} of {} completed", issue.sub_issues_done, issue.sub_issues);
        doc.text(c.x, c.w, &done, FontId::Caption, if open > 0 { t.secondary } else { t.success }, DT_SINGLELINE);
        doc.space(px(4));
        doc_epic_progress(doc, c.x, c.w, issue);
        doc.space(px(10));
        let rich = issue_open_sub_issues(&self.board_issues, issue.number, repo);
        for &k in &rich {
            doc_issue_row(doc, c.x, c.w, &self.board_issues[k], repo, true, ACT_ISSUE_SUB, k as isize);
            doc.space(px(8));
        }
        // The full read lists them all; those not drawn above go in one box of links, closed ones included.
        let rest: Vec<usize> = (0..self.subs.len())
            .filter(|&i| {
                let sub = &self.subs[i];
                !rich.iter().any(|&k| !board_link_is_foreign(sub, repo) && self.board_issues[k].number == sub.number)
            })
            .collect();
        if !rest.is_empty() {
            let bx = col_box(doc, c);
            for (k, &i) in rest.iter().enumerate() {
                let link = &self.subs[i];
                if k > 0 {
                    doc.space(px(4));
                }
                let linked = link.url.as_deref().is_some_and(safe_web_url) || store::supports("issue");
                doc_linked_row(doc, c.ix, c.iw, link, repo, if linked { ACT_ISSUE_SUB_LINK } else { 0 }, i as isize);
            }
            doc.box_end(bx, px(12));
        } else if rich.is_empty() {
            let bx = col_box(doc, c);
            let m = if open <= 0 {
                "Every sub-issue is closed. The epic itself stays open until it is closed on GitHub."
            } else if !self.board_read && self.detail.is_none() {
                "Reading the board\u{2026}"
            } else {
                "None of its open sub-issues is on this project\u{2019}s board."
            };
            doc.text(c.ix, c.iw, m, FontId::Callout, t.secondary, DT_WORDBREAK);
            doc.box_end(bx, px(12));
        }
        // Without the full read, the board is all there is: say what it cannot show.
        let drawn = rich.len() as i32;
        if self.detail.is_none() && open > 0 && drawn < open && self.board_read {
            let missing = open - drawn;
            let m = format!(
                "{missing} open sub-issue{} {} in another repository or past the issues the board reads; GitHub lists them all.",
                if missing == 1 { "" } else { "s" },
                if missing == 1 { "is" } else { "are" }
            );
            doc.space(px(6));
            doc.text(c.x, c.w, &m, FontId::Caption, t.secondary, DT_WORDBREAK);
        }
    }

    /// C `screen_pulls_issue_layout_runs`.
    pub(crate) fn layout_runs(&self, doc: &mut Doc, c: Col) {
        if self.runs.is_empty() {
            return;
        }
        let t = theme();
        doc.section(c.x, c.w, "Sessions");
        for (i, run) in self.runs.iter().enumerate() {
            doc_session_row(doc, c.x, c.w, run, ACT_ISSUE_RUN, i as isize, false, t.raise, 0);
            doc.space(px(6));
        }
        if let Some(cost) = self.runs_cost() {
            let n = self.runs.len();
            let text = format!(
                "{} spent across {n} session{}, their workers included",
                format_cost(cost),
                if n == 1 { "" } else { "s" }
            );
            doc.text(c.x, c.w, &text, FontId::Caption, t.secondary, DT_WORDBREAK);
        }
    }

    /// The page (C `screen_pulls_issue_layout`).
    pub(crate) fn layout_page(&mut self, cx: &Cx, doc: &mut Doc) {
        let t = theme();
        let w = doc.width;
        let (ix, iw) = (px(12), w - px(24));
        doc.space(px(14));
        if let Some(error) = &self.write_error {
            let b = section_box(doc, w);
            doc.notice(ix, iw, error);
            if self.uncertain {
                doc.space(px(6));
                let text = "The request may have completed. Check the project\u{2019}s conversations before starting another agent.";
                doc.text(ix, iw, text, FontId::Caption, t.secondary, DT_WORDBREAK);
                doc.space(px(8));
                doc.button(ix, 0, "I have checked", ButtonStyle::Bordered, ACT_ISSUE_CHECKED, 0, true);
            }
            doc.box_end(b, px(12));
            doc.space(px(10));
        }
        if let Some(error) = &self.edit_error {
            doc.notice(0, w, error);
            doc.space(px(10));
        }
        if let Some(error) = &self.detail_error {
            doc.notice(0, w, error);
            doc.space(px(10));
        }
        if let Some(error) = &self.load_error
            && Some(error) != self.detail_error.as_ref()
        {
            doc.notice(0, w, error);
            doc.space(px(10));
        }
        if self.closed {
            let b = section_box(doc, w);
            let text = if self.closed_reason.as_deref() == Some("not_planned") { "Closed as not planned" } else { "Closed as completed" };
            doc.label(ix, iw, '\u{E73E}', text, FontId::Callout, t.success);
            doc.space(px(4));
            let note = "It has left the board. Reopen it on GitHub if it was closed by mistake.";
            doc.text(ix, iw, note, FontId::Caption, t.secondary, DT_WORDBREAK);
            doc.box_end(b, px(12));
            doc.space(px(10));
        } else if self.gone && self.detail.is_none() {
            let b = section_box(doc, w);
            doc.label(ix, iw, '\u{E946}', "This issue is no longer on the board", FontId::Callout, t.text);
            doc.space(px(4));
            let note = "It was closed, or it is past the most recently updated issues the server reads. What is shown is how it was last seen.";
            doc.text(ix, iw, note, FontId::Caption, t.secondary, DT_WORDBREAK);
            doc.box_end(b, px(12));
            doc.space(px(10));
        }
        let head = Col { x: 0, w, ix: px(4), iw: w - px(8) };
        self.layout_header(doc, head);
        doc.space(px(18));
        if w >= px(880) {
            // Wide: the issue and its timeline on the left, GitHub's sidebar on the right.
            let side_w = (w * 26 / 100).clamp(px(240), px(320));
            let gap = px(28);
            let main = col_make(0, w - side_w - gap);
            let side = Col { x: w - side_w, w: side_w, ix: w - side_w, iw: side_w };
            let top = doc.y;
            self.layout_main(cx, doc, main);
            let main_bottom = doc.y;
            doc.y = top - px(14);
            self.layout_sidebar(doc, side);
            if doc.y < main_bottom {
                doc.y = main_bottom;
            }
        } else {
            self.layout_main(cx, doc, col_make(0, w));
            doc.space(px(6));
            let side = Col { x: px(4), w: w - px(8), ix: px(4), iw: w - px(8) };
            self.layout_sidebar(doc, side);
        }
        doc.space(px(16));
    }

    /// The header: its number, the repository (and when the list may be read again), copy and refresh
    /// (C `screen_pulls_issue_header`).
    pub(crate) fn header_info(&self, info: &mut HeaderInfo) {
        info.title = format!("#{}", self.issue.number);
        let retry = pulls_retry_deadline(&self.project.repo);
        info.subtitle = if retry > crate::common::now_seconds() {
            format!("{} \u{B7} list retry after {}", self.project.repo, format_event_time(retry))
        } else {
            self.project.repo.clone()
        };
        info.buttons.push(HeaderButton {
            glyph: '\u{E8C8}',
            action: ACT_ISSUE_COPY,
            enabled: self.issue.url.as_deref().is_some_and(safe_web_url),
            tip: Some("Copy the issue\u{2019}s link".into()),
            ..Default::default()
        });
        info.buttons.push(HeaderButton {
            glyph: '\u{E72C}',
            action: ACT_ISSUE_REFRESH,
            enabled: !store::is_pending(&self.req_board) && !store::is_pending(&self.req_detail),
            tip: Some("Read the issue from GitHub again".into()),
            ..Default::default()
        });
    }
}
