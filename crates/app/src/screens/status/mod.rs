//! Port of app/screen_status.c and its parts: Status, the sessions that need their person (answered in place), the
//! ones that work, and the pull requests waiting on a person (approved in place), polled while shown.
//!
//! - `internal.rs` (screen_status_internal.h): the state and action numbers.
//! - `mod.rs` (screen_status.c): reads, header, actions, polling, lifecycle.
//! - `questions.rs` (screen_status_questions.c): confirming each ask and sending replies, with the uncertainty
//!   interlock kept in the store across reopening.
//! - `approvals.rs` (screen_status_approvals.c): the approvals asked for in place.
//! - `view.rs` (screen_status_view.c): the layout and the native reply boxes.
//! - `review_cards.rs`: TODO(wave3) stand-in for the pulls family's review_outcome_card and review_approvals_card.

mod approvals;
pub(crate) mod internal;
mod questions;
pub(crate) mod review_cards;
mod view;

pub use internal::{StatusApproval, StatusCard, StatusScreen};

use super::{Cx, HeaderButton, HeaderInfo, Screen, ScreenFlags, ScreenKind, ScreenRef};
use crate::app;
use crate::screens;
use crate::session_cache;
use crate::store::{self, Request};
use crate::theme::open_web_url;
use briareus_core::json::Json;
use briareus_core::models::{Project, Session, projects_parse, sessions_parse};
use briareus_core::pull_attention::pull_attention_parse;
use briareus_core::session_overview::{SessionState, session_needs_you, session_overview, session_question_identity, session_state, transcript_pending_question};
use internal::*;
use windows::Win32::Foundation::{HWND, POINT, RECT};

pub const KIND: ScreenKind = ScreenKind::Status;

/// C `status_screen_new`.
pub fn new() -> ScreenRef {
    let mut s = StatusScreen { client: store::with_store(|st| st.client.clone()), ..Default::default() };
    if let Some(saved) = cache_value("projects")
        && let Some(projects) = projects_parse(&saved)
    {
        s.projects = projects;
        s.loaded = true;
    }
    // Reads start on visibility.
    s.rebuild_without_pane();
    ScreenRef::new(Some("status"), s)
}

fn retry_after(req: &Request) -> f64 {
    req.error.as_ref().map_or(-1.0, |e| e.retry_after)
}

fn same_session(a: &Session, b: &Session) -> bool {
    a.id() == b.id() && a.repo() == b.repo()
}

fn json_equal(a: Option<&Json>, b: Option<&Json>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => a.equal(b),
        (None, None) => true,
        _ => false,
    }
}

impl StatusScreen {
    fn card_for(&mut self, session: &Session) -> usize {
        if let Some(i) = self.cards.iter().position(|c| same_session(&c.session, session)) {
            return i;
        }
        let mut c = StatusCard { session: session.clone(), ..Default::default() };
        if session_state(session) == SessionState::Waiting {
            let saved = cache_lines(&format!("transcript:{}", session.id()));
            c.transcript.append(&saved);
        }
        self.cards.push(c);
        self.cards.len() - 1
    }

    fn invalidate_card(&mut self, index: usize) {
        self.cards[index].confirmed = false;
        if store::is_pending(&self.question_read) && self.reading_card == index {
            self.question_read = None;
        }
        if store::is_pending(&self.check_read) && self.sending_card == index {
            self.check_read = None;
            self.cards[index].error = Some("The question changed or was answered. Your reply was not sent.".to_string());
        }
    }

    fn rebuild_cards(&mut self) {
        self.action_first = self.action_next;
        self.actions.clear();
        for c in &mut self.cards {
            c.present = false;
        }
        self.overview = session_overview(&self.sessions);
        for i in 0..self.sessions.len() {
            let session = self.sessions[i].clone();
            if session.raw.get("parentId").str_nonempty().is_some() {
                continue;
            }
            if !session_needs_you(&session) && session_state(&session) != SessionState::Working {
                continue;
            }
            let index = self.card_for(&session);
            let identity = session_question_identity(&session);
            if !json_equal(Some(&identity), self.cards[index].identity.as_ref()) {
                self.invalidate_card(index);
                // The saved transcript is still useful for its cursor; only a new server read may confirm the ask.
                self.cards[index].answered = false;
                self.cards[index].identity = Some(identity);
            }
            let c = &mut self.cards[index];
            c.session = session;
            c.present = true;
        }
        for i in 0..self.cards.len() {
            if !self.cards[i].present {
                self.invalidate_card(i);
            }
        }
        // Finish the current scan before starting another polling pass.
        if !store::is_pending(&self.question_read) && self.next_question >= self.cards.len() {
            self.next_question = 0;
        }
    }

    fn rebuild_without_pane(&mut self) {
        let (sessions, missing) = session_cache::read(&self.projects);
        self.sessions = sessions;
        self.missing = missing;
        self.rebuild_cards();
    }

    /// C `status_rebuild`: the saved sessions of the projects, again.
    pub fn rebuild(&mut self, cx: &Cx) {
        self.rebuild_without_pane();
        cx.relayout();
        cx.header_changed();
    }

    fn live_snapshot(&mut self, cx: &Cx, items: &[Session], missing: usize) {
        let scoped: Vec<Session> =
            items.iter().filter(|i| self.projects.iter().any(|p| i.repo() == Some(p.repo.as_str()))).cloned().collect();
        self.sessions = scoped;
        self.missing = missing;
        self.rebuild_cards();
        cx.relayout();
        cx.header_changed();
    }

    fn sessions_done(&mut self, cx: &Cx, req: Request) {
        self.sessions_read = None;
        if !self.current() {
            return;
        }
        let items = if req.ok { req.result.as_ref().and_then(sessions_parse) } else { None };
        let ok = items.is_some();
        if let Some(items) = items {
            session_cache::save(&self.projects, &items);
            self.live_snapshot(cx, &items, 0);
            self.error = None;
        } else {
            self.error = Some(req.error_or_unexpected());
        }
        self.loaded = true;
        cx.relayout();
        self.questions_next(cx);
        screens::projects::recount_findings();
        self.poller.finished(!ok, retry_after(&req));
    }

    fn projects_done(&mut self, cx: &Cx, req: Request) {
        self.projects_read = None;
        if !self.current() {
            return;
        }
        let items = if req.ok { req.result.as_ref().and_then(projects_parse) } else { None };
        if let Some(items) = items {
            self.projects = items;
            if let Some(result) = &req.result {
                cache_store(result, "projects");
            }
            // Drop inaccessible projects immediately, even when the following sessions request fails.
            let sessions = std::mem::take(&mut self.sessions);
            self.live_snapshot(cx, &sessions, self.missing);
            let done = cx.deliver(|s: &mut StatusScreen, cx: &Cx, req: Request| s.sessions_done(cx, req));
            self.sessions_read = Some(store::call("sessions", Json::object(), 0, done));
        } else {
            self.error = Some(req.error_or_unexpected());
            self.loaded = true;
            self.poller.finished(true, retry_after(&req));
            cx.relayout();
        }
    }

    fn attention_now(&self) -> f64 {
        match self.clock {
            Some(clock) => clock() as f64,
            None => tick(),
        }
    }

    fn attention_done(&mut self, cx: &Cx, req: Request) {
        self.attention_read = None;
        if !self.current() {
            return;
        }
        let items = if req.ok { req.result.as_ref().and_then(pull_attention_parse) } else { None };
        let ok = items.is_some();
        if let Some(items) = items {
            self.attention_loaded = true;
            self.pulls = items;
            self.pulls_generation = self.pulls_generation.wrapping_add(1);
            self.attention_error = None;
            self.approvals_merge(cx);
        } else {
            self.attention_error = Some(req.error_or_unexpected());
        }
        let retry = retry_after(&req);
        if !ok && retry > 0.0 {
            self.attention_retry_until = self.attention_now() + retry * 1000.0;
        }
        self.attention_poller.finished(!ok, retry);
        cx.relayout();
    }

    /// Pull requests waiting on a person are read beside the sessions, on servers that list them, at most every 30
    /// seconds unless a refresh asks (`force`) (C `status_attention_load`).
    pub fn attention_load(&mut self, cx: &Cx, force: bool) {
        if !self.current() || store::is_pending(&self.attention_read) || !store::supports("attention") {
            return;
        }
        let now = self.attention_now();
        if now < self.attention_retry_until {
            return;
        }
        if !force && self.attention_at != 0.0 && now - self.attention_at < 30000.0 {
            return;
        }
        self.attention_at = now;
        let done = cx.deliver(|s: &mut StatusScreen, cx: &Cx, req: Request| s.attention_done(cx, req));
        self.attention_read = Some(store::call("attention", Json::object(), 0, done));
    }

    /// A listed pull request opens on its Code reviews tab; one of a project this token no longer lists opens on
    /// GitHub (C `status_open_pull`).
    fn open_pull(&mut self, cx: &Cx, arg: isize) {
        let index = (arg & 0xFFFF) as usize;
        if !self.current() || ((arg >> 16) as u32) != (self.pulls_generation & 0xFFFF) || index >= self.pulls.len() {
            return;
        }
        let pull = &self.pulls[index];
        if let Some(project) = self.projects.iter().find(|p| p.repo == pull.repo) {
            app::push_from(cx.screen(), pull_code_reviews_screen_new(project, pull.number));
            return;
        }
        if let Some(href) = &pull.href {
            open_web_url(href);
        }
    }

    /// C `status_load`.
    pub fn load(&mut self, cx: &Cx) {
        self.attention_load(cx, false);
        if !self.current() || store::is_pending(&self.projects_read) || store::is_pending(&self.sessions_read) {
            return;
        }
        let done = cx.deliver(|s: &mut StatusScreen, cx: &Cx, req: Request| s.projects_done(cx, req));
        self.projects_read = Some(store::call("projects", Json::object(), 0, done));
    }

    fn send_cancelled(&mut self) {
        if store::is_pending(&self.write) {
            let index = self.sending_card;
            self.set_uncertain(index, true);
            self.cards[index].error =
                Some("Send cancelled locally; its outcome is unknown. Check the conversation before retrying.".to_string());
        }
        self.write = None;
    }

    /// The projects this screen reads sessions for.
    pub fn project_list(&self) -> &[Project] {
        &self.projects
    }
}

impl Screen for StatusScreen {
    fn flags(&self) -> ScreenFlags {
        ScreenFlags { detachable: true, ..Default::default() }
    }

    fn destroy(&mut self, cx: &Cx) {
        self.visible(cx, false);
        for c in &mut self.cards {
            for hwnd in [c.label.take(), c.edit.take()].into_iter().flatten() {
                // SAFETY: our own child controls.
                let _ = unsafe { windows::Win32::UI::WindowsAndMessaging::DestroyWindow(hwnd) };
            }
        }
        // Dropping the approvals cancels their reads and writes and destroys their note boxes.
        self.approvals.clear();
    }

    fn layout(&mut self, cx: &Cx, doc: &mut crate::doc::Doc) {
        self.layout_view(cx, doc);
    }

    fn header(&mut self, _cx: &Cx, info: &mut HeaderInfo) {
        info.title = "\u{25C9} Status".to_string();
        let current = self.current();
        let button = |glyph: u32, action: i32, tip: &str| HeaderButton {
            glyph: char::from_u32(glyph).unwrap_or('\0'),
            action,
            enabled: true,
            tip: Some(tip.to_string()),
            ..Default::default()
        };
        if current && store::supports("server_stats") {
            info.buttons.push(button(0xE9D9, STATUS_SERVER, "Server resources"));
        }
        if current && security_supported() {
            info.buttons.push(button(0xEA18, STATUS_SECURITY, "Security review of open pull requests"));
        }
        if current && store::supports("ci_stats") {
            info.buttons.push(button(0xE9D5, STATUS_CI, "CI/CD history"));
        }
        if current {
            info.subtitle =
                if self.loaded { "Answer questions and follow active sessions" } else { "Loading sessions\u{2026}" }.to_string();
        }
    }

    fn action(&mut self, cx: &Cx, action: i32, arg: isize, _pt: POINT) {
        match action {
            STATUS_CI => {
                if self.current() && store::supports("ci_stats") {
                    app::push_from(cx.screen(), screens::ci::new());
                }
                return;
            }
            STATUS_SECURITY => {
                if self.current() && security_supported() {
                    app::push_from(cx.screen(), screens::security::new());
                }
                return;
            }
            STATUS_SERVER => {
                if self.current() && store::supports("server_stats") {
                    app::push_from(cx.screen(), screens::server_resources::new());
                }
                return;
            }
            STATUS_PULL => {
                self.open_pull(cx, arg);
                return;
            }
            _ => {}
        }
        if self.current() && self.approvals_action(cx, action, arg) {
            return;
        }
        if !self.current() || arg < self.action_first || arg >= self.action_next {
            return;
        }
        let Some(a) = self.actions.get((arg - self.action_first) as usize).copied() else { return };
        if a.card >= self.cards.len() || !self.cards[a.card].present {
            return;
        }
        if action == STATUS_OPEN {
            app::push_from(cx.screen(), conversation_screen_new(&self.cards[a.card].session));
            return;
        }
        if action == STATUS_RESOLVE {
            // Explicit acknowledgement of an uncertain write never resends the draft.
            self.set_uncertain(a.card, false);
            self.cards[a.card].confirmed = false;
            self.cards[a.card].error = None;
            self.load(cx);
            return;
        }
        let c = &self.cards[a.card];
        let Some(question) = transcript_pending_question(&c.transcript) else { return };
        if action == STATUS_OPTION {
            let label = question.raw.get("options").at(a.option.max(0) as usize).get("label").str_nonempty().map(str::to_string);
            let label = if a.option < 0 { None } else { label };
            self.send(cx, a.card, label.as_deref());
        } else if action == STATUS_SEND {
            let draft = c.draft.clone();
            self.send(cx, a.card, draft.as_deref());
        }
    }

    fn timer(&mut self, cx: &Cx, id: usize) {
        if !self.current() {
            self.controls_hide(cx);
            return;
        }
        if self.attention_poller.fired(id) {
            self.attention_load(cx, false);
            if !store::is_pending(&self.attention_read) {
                self.attention_poller.finished(false, -1.0);
            }
            return;
        }
        if !self.poller.fired(id) {
            return;
        }
        self.questions_next(cx);
        if store::is_pending(&self.projects_read) || store::is_pending(&self.sessions_read) {
            self.poller.finished(false, -1.0);
        } else {
            self.load(cx);
        }
    }

    fn visible(&mut self, cx: &Cx, shown: bool) {
        self.shown = shown;
        if shown && self.current() {
            if let Some(pane) = cx.pane() {
                self.poller.start(&pane, STATUS_POLL, 7000);
                if store::supports("attention") {
                    self.attention_poller.start(&pane, STATUS_ATTENTION_POLL, 30000);
                }
            }
            self.load(cx);
            self.approvals_merge(cx);
        } else {
            self.attention_poller.stop();
            if store::is_pending(&self.attention_read) {
                self.attention_at = 0.0;
            }
            self.poller.stop();
            self.projects_read = None;
            self.sessions_read = None;
            self.attention_read = None;
            self.cancel_questions();
            self.approvals_cancel(cx);
            self.send_cancelled();
            self.controls_hide(cx);
        }
    }

    fn activated(&mut self, cx: &Cx, active: bool) {
        if active {
            self.visible(cx, true);
        }
    }

    fn refresh(&mut self, cx: &Cx) {
        self.approval_notice = None;
        self.projects_read = None;
        self.sessions_read = None;
        self.attention_read = None;
        self.cancel_questions();
        for a in &mut self.approvals {
            a.stale = true;
        }
        self.attention_load(cx, true);
        self.load(cx);
    }

    fn place(&mut self, cx: &Cx, content: &RECT, scroll_y: i32) {
        self.place_controls(cx, content, scroll_y);
    }

    fn command(&mut self, cx: &Cx, id: i32, code: i32, control: HWND) {
        self.command_control(cx, id, code, control);
    }
}
