//! Port of app/screen_pulls_issue.c: the issue screen, its writes (start a session, close, edit) and its lifecycle.

use super::actions::{assignees_edit, details_edit, labels_edit};
use super::internal::*;
use super::issue_loading::saved_value;
use super::list_issues::board_issue_closed;
use super::list_loading::{list_retry_arm, list_retry_fired, list_retry_stop};
use crate::app;
use crate::dialogs::dialog_text;
use crate::doc::Doc;
use crate::screens::{Cx, HeaderInfo, Screen, ScreenKind, ScreenRef};
use crate::store::{self, Request, request_error_into};
use crate::theme::{copy_to_clipboard, open_web_url};
use briareus_core::board::{IssueSummary, issue_prompt, safe_web_url};
use briareus_core::json::Json;
use briareus_core::models::{Project, Session};
use windows::Win32::Foundation::POINT;
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, MF_SEPARATOR, MF_STRING, TPM_LEFTALIGN, TPM_RETURNCMD, TPM_TOPALIGN, TrackPopupMenu,
};
use windows::core::{PCWSTR, w};

/// C `conversation_screen_new`. TODO(wave3): convo (screens::conversation takes no session yet).
fn conversation_screen_new(session: &Session) -> ScreenRef {
    crate::screens::placeholder(ScreenKind::Conversation, Some(&format!("conversation:{}", session.id())))
}

impl IssueScreen {
    fn start_done(&mut self, cx: &Cx, req: Request) {
        self.req = None;
        self.busy = false;
        if req.ok {
            // The new conversation joins the Sessions list on the way back.
            if store::supports("sessions") {
                self.req_runs = None;
                self.runs_load(cx);
            }
            if let Some(started) = req.result.as_ref().and_then(|r| Session::parse(r.get("session"))) {
                cx.relayout();
                app::push_from(cx.screen(), conversation_screen_new(&started));
                return;
            }
        } else {
            request_error_into(&mut self.write_error, &req);
            if req.outcome_unknown() {
                self.uncertain = true;
            }
        }
        cx.relayout();
    }

    fn close_done(&mut self, cx: &Cx, req: Request) {
        self.req_close = None;
        self.closing = false;
        if req.ok {
            self.closed = true;
            self.gone = false;
            let answered = req.result.as_ref().and_then(|r| r.get("issue").get("stateReason").dup_str());
            self.closed_reason = answered.or_else(|| req.args.get("reason").dup_str());
            self.write_error = None;
            // The board drops it, and the pages read past it drop it now; reading it again keeps the epic's counts true.
            board_issue_closed(cx.pane().as_ref(), &self.project.repo, self.issue.number);
            self.load(cx, true);
        } else {
            // Closing twice only restates the reason, so trying again is safe.
            request_error_into(&mut self.write_error, &req);
        }
        cx.relayout();
        cx.header_changed();
    }

    fn edit_done(&mut self, cx: &Cx, req: Request) {
        self.req_edit = None;
        self.editing = false;
        if req.ok {
            self.edit_error = None;
            // The title and description show as saved at once; reading it again brings the rest.
            let issue = req.result.as_ref().map(|r| r.get("issue").clone()).unwrap_or_default();
            if let Some(title) = issue.get("title").str() {
                self.issue.title = title.to_string();
            }
            if let Some(body) = issue.get("body").str()
                && req.args.get("body").is_set()
                && let Some(detail) = &mut self.detail
            {
                detail.set_str("body", Some(body));
            }
            // One already under way may have been read before the edit.
            self.req_detail = None;
            self.load(cx, true);
        } else {
            // An edit sets what it names, so trying again is safe.
            request_error_into(&mut self.edit_error, &req);
        }
        cx.relayout();
        cx.header_changed();
    }

    /// Sends `fields` as an edit of this issue.
    fn edit(&mut self, cx: &Cx, fields: Option<Json>) {
        let Some(mut fields) = fields else { return };
        if self.editing {
            return;
        }
        self.editing = true;
        self.edit_error = None;
        fields.set_num("issue", self.issue.number as f64);
        fields.set_str("repo", Some(&self.project.repo));
        let done = cx.deliver(|s: &mut IssueScreen, cx: &Cx, req: Request| s.edit_done(cx, req));
        self.req_edit = Some(store::call("update_issue", fields, 0, done));
        cx.relayout();
    }

    /// The ▾ menu: why it is closed, and whether a comment goes first. Then a confirmation naming what stays open.
    fn close(&mut self, cx: &Cx, pt: POINT) {
        if self.closing || self.closed {
            return;
        }
        let Some(hwnd) = cx.hwnd() else { return };
        // SAFETY: a popup menu made, tracked and destroyed here, with static strings.
        let chosen = unsafe {
            let Ok(menu) = CreatePopupMenu() else { return };
            let _ = AppendMenuW(menu, MF_STRING, 1, w!("Close as completed"));
            let _ = AppendMenuW(menu, MF_STRING, 2, w!("Close as not planned"));
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            let _ = AppendMenuW(menu, MF_STRING, 3, w!("Close as completed with a comment\u{2026}"));
            let _ = AppendMenuW(menu, MF_STRING, 4, w!("Close as not planned with a comment\u{2026}"));
            let chosen = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_LEFTALIGN | TPM_TOPALIGN, pt.x, pt.y, None, hwnd, None);
            let _ = DestroyMenu(menu);
            chosen.0
        };
        if chosen < 1 {
            return;
        }
        let not_planned = chosen == 2 || chosen == 4;
        let mut comment = None;
        if chosen >= 3 {
            let caption = format!("Comment on #{} before closing it", self.issue.number);
            let Some(text) = dialog_text(app::dialog_owner(), &caption, "Comment", "Next", Some("")) else { return };
            comment = Some(text).filter(|c| !c.is_empty());
        }
        let open = self.issue.sub_issues - self.issue.sub_issues_done;
        let mut why = String::new();
        if open > 0 {
            why.push_str(&format!(
                "{open} of its sub-issues {} still open and stay{} open. ",
                if open == 1 { "is" } else { "are" },
                if open == 1 { "s" } else { "" }
            ));
        }
        if self.run_active() {
            why.push_str("A session is still working on it; closing does not stop it. ");
        }
        if comment.is_some() {
            why.push_str("Your comment is posted first.");
        }
        let title = format!("Close issue #{} as {}?", self.issue.number, if not_planned { "not planned" } else { "completed" });
        if !app::confirm(&title, &why, Some("Close issue"), false) || self.closed {
            return;
        }
        self.closing = true;
        self.write_error = None;
        let mut args = Json::object();
        args.set_num("issue", self.issue.number as f64);
        args.set_str("repo", Some(&self.project.repo));
        args.set_str("reason", Some(if not_planned { "not_planned" } else { "completed" }));
        if let Some(comment) = &comment {
            args.set_str("comment", Some(comment));
        }
        let done = cx.deliver(|s: &mut IssueScreen, cx: &Cx, req: Request| s.close_done(cx, req));
        self.req_close = Some(store::call("close_issue", args, 0, done));
        cx.relayout();
    }

    fn start(&mut self, cx: &Cx) {
        if self.busy || self.uncertain {
            return;
        }
        self.busy = true;
        let prompt = issue_prompt(&self.issue, &self.project.repo);
        let mut args = Json::object();
        args.set_str("repo", Some(&self.project.repo));
        args.set_str("prompt", Some(&prompt));
        args.set_str("activity", Some("issue"));
        let done = cx.deliver(|s: &mut IssueScreen, cx: &Cx, req: Request| s.start_done(cx, req));
        self.req = Some(store::call("start_session", args, 0, done));
        cx.relayout();
    }
}

impl Screen for IssueScreen {
    fn destroy(&mut self, _cx: &Cx) {
        self.req = None;
        self.req_board = None;
        self.req_runs = None;
        self.req_close = None;
        self.req_detail = None;
        self.req_timeline = None;
        self.poller.stop();
        list_retry_stop(&mut self.poller, &mut self.list_retry_armed);
        self.req_edit = None;
    }

    fn layout(&mut self, cx: &Cx, doc: &mut Doc) {
        self.layout_page(cx, doc);
    }

    fn header(&mut self, _cx: &Cx, info: &mut HeaderInfo) {
        self.header_info(info);
    }

    fn action(&mut self, cx: &Cx, action: i32, arg: isize, pt: POINT) {
        let index = usize::try_from(arg).ok();
        match action {
            ACT_ISSUE_OPEN => open_web_url(self.issue.url.as_deref().unwrap_or("")),
            ACT_ISSUE_COPY => {
                if let (Some(url), Some(hwnd)) = (self.issue.url.as_deref().filter(|u| safe_web_url(u)), cx.hwnd()) {
                    copy_to_clipboard(hwnd, url);
                }
            }
            ACT_ISSUE_REFRESH => self.refresh(cx),
            ACT_ISSUE_CLOSE => self.close(cx, pt),
            ACT_ISSUE_EDIT => {
                let Some(body) = self.detail.as_ref().and_then(|d| d.get("body").dup_str()) else { return };
                if self.editing {
                    return;
                }
                let title = self.issue.title.clone();
                let fields = details_edit("issue", self.issue.number, &title, &body);
                self.edit(cx, fields);
            }
            ACT_ISSUE_ASSIGNEES | ACT_ISSUE_LABELS => {
                if self.editing {
                    return;
                }
                let number = self.issue.number;
                let labels = action == ACT_ISSUE_LABELS;
                let list = if labels {
                    labels_edit(&self.issue.labels, number)
                } else {
                    cx.hwnd().and_then(|hwnd| assignees_edit(hwnd, pt, &self.issue.assignees, number))
                };
                if let Some(list) = list {
                    let mut fields = Json::object();
                    fields.set(if labels { "labels" } else { "assignees" }, list);
                    self.edit(cx, Some(fields));
                }
                cx.relayout();
            }
            ACT_ISSUE_PARENT => {
                if let Some(parent) = &self.issue.parent {
                    self.open_link(cx, parent);
                }
            }
            ACT_ISSUE_SUB_LINK => {
                if let Some(link) = index.and_then(|i| self.subs.get(i)) {
                    self.open_link(cx, link);
                }
            }
            ACT_ISSUE_EVENT => {
                if let Some(e) = index.and_then(|i| self.events.as_ref().and_then(|e| e.as_array()).and_then(|a| a.get(i))) {
                    self.event_open(cx, e);
                }
            }
            ACT_ISSUE_PROJECT => {
                let url = index.and_then(|i| self.detail.as_ref().map(|d| d.get("projects").at(i).get("url").str_or("").to_string()));
                open_web_url(url.as_deref().unwrap_or(""));
            }
            ACT_ISSUE_MORE => {
                if self.next_page != 0 && !store::is_pending(&self.req_timeline) {
                    let page = self.next_page;
                    self.timeline_load(cx, page);
                    cx.relayout();
                }
            }
            ACT_ISSUE_SUB => {
                if let Some(row) = index.and_then(|i| self.board_issues.get(i)) {
                    app::push_from(cx.screen(), issue_detail_new(&self.project, row));
                }
            }
            ACT_ISSUE_RUN => {
                if let Some(run) = index.and_then(|i| self.runs.get(i)) {
                    app::push_from(cx.screen(), conversation_screen_new(run));
                }
            }
            ACT_ISSUE_PULL => {
                if let Some(pull) = index.and_then(|i| self.issue.pulls.get(i)) {
                    self.open_pull(cx, pull);
                }
            }
            ACT_ISSUE_CHECKED => {
                self.uncertain = false;
                self.write_error = None;
                cx.relayout();
            }
            ACT_ISSUE_START => self.start(cx),
            _ => {}
        }
    }

    fn timer(&mut self, cx: &Cx, id: usize) {
        let repo = self.project.repo.clone();
        if list_retry_fired(&mut self.poller, &mut self.list_retry_armed, &repo, id, false) {
            let fresh = self.fresh_pending;
            if self.board_read(cx, fresh) {
                self.fresh_pending = false;
                self.list_retry_read = true;
            }
            cx.header_changed();
            return;
        }
        if self.poller.fired(id) {
            self.req_runs = None;
            self.load(cx, false);
        }
    }

    fn visible(&mut self, cx: &Cx, shown: bool) {
        let repo = self.project.repo.clone();
        if shown {
            if let Some(pane) = cx.pane() {
                self.poller.start(&pane, TIMER_POLL, 45000);
            }
            list_retry_arm(&mut self.poller, &mut self.list_retry_armed, &repo);
        } else {
            self.poller.stop();
            list_retry_stop(&mut self.poller, &mut self.list_retry_armed);
            self.list_retry_read = false;
            self.req_board = None;
            self.req_runs = None;
            self.req_detail = None;
        }
    }

    fn refresh(&mut self, cx: &Cx) {
        self.req_runs = None;
        self.req_detail = None;
        // The timeline is read again with it.
        self.timeline_seen = None;
        self.edit_error = None;
        self.load(cx, true);
        cx.relayout();
        cx.header_changed();
    }

    fn activated(&mut self, cx: &Cx, active: bool) {
        if active {
            self.visible(cx, true);
        }
    }
}

/// C `issue_detail_screen_new`, id "issue:<repo>#<number>".
pub fn issue_detail_new(project: &Project, issue: &IssueSummary) -> ScreenRef {
    let mut s = IssueScreen { project: project.clone(), issue: issue.clone(), ..Default::default() };
    // The board as last saved fills the sub-issues and pull requests in before the first read answers.
    if let Some(saved) = saved_value(&format!("pulls:{}", project.repo)) {
        s.board_show(&saved, true);
    }
    // So does the issue's own read, body and timeline, as last seen.
    if store::supports("issue")
        && let Some(saved) = saved_value(&s.cache_key("issue"))
    {
        s.detail_show(saved.get("issue"));
    }
    if store::supports("issue_timeline")
        && let Some(saved) = saved_value(&s.cache_key("issue-timeline"))
    {
        s.timeline_show(&saved, true);
    }
    ScreenRef::new(Some(&format!("issue:{}#{}", project.repo, issue.number)), s)
}
