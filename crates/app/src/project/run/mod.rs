//! Port of app/project_run.c: a project's Run tab (see `internal` for what it shows). Its parts: `address` (the
//! browser's toolbar and address bar, shared with the pull request's Run tab, and the tab's layout, header and
//! placement), `retry` (the wait for a page that does not answer yet, shared as well).

mod address;
pub(crate) mod internal;
pub(crate) mod retry;

pub use address::{RunAddress, run_address_free, run_address_place, run_browser_bar};
pub use internal::ProjectRun;
pub use retry::PreviewRetry;

use crate::app;
use crate::doc::Doc;
use crate::project::{ProjectTab, TabHost, relayout};
use crate::screens::{Cx, HeaderInfo};
use crate::store::{self, Request, is_pending, request_error_into};
use crate::theme::open_web_url;
use briareus_core::board::{run_log_add, run_log_add_events, run_log_clear, run_profiles_parse, run_session_preparing_branch, run_session_serving_branch, safe_web_url};
use briareus_core::json::Json;
use briareus_core::strutil::utf8_to_wide;
use internal::*;
use windows::Win32::Foundation::{POINT, RECT};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, KillTimer, MF_CHECKED, MF_STRING, SetTimer, TPM_RETURNCMD, TPM_RIGHTALIGN, TPM_TOPALIGN,
    TrackPopupMenu,
};
use windows::core::PCWSTR;

/// The action numbers the tab uses from its `action_base` (C `PROJECT_RUN_ACTIONS`).
pub const ACTIONS: i32 = 7;

/// Whether this token may use the tab (C `project_run_offered`).
pub fn offered() -> bool {
    store::can_manage() && store::supports("serve_branch")
}

impl ProjectRun {
    /// C `PROJECT_RUN_ACTIONS`.
    pub const ACTIONS: i32 = ACTIONS;

    /// C `project_run_new`: the tab for `repo`, its actions from `action_base` up, `timer` and `retry_timer` ids free on
    /// the host's pane window.
    pub fn new(repo: &str, host: TabHost<ProjectRun>, action_base: i32, timer: usize, retry_timer: usize) -> ProjectRun {
        ProjectRun {
            repo: repo.to_string(),
            host,
            base: action_base,
            timer,
            url: None,
            session: None,
            profile: None,
            want: None,
            asked: None,
            branch: None,
            serve_error: None,
            delete_error: None,
            busy: false,
            pending: false,
            sessions_read: false,
            deleting: false,
            profiles: Vec::new(),
            profiles_read: false,
            log_session: None,
            log: Default::default(),
            web: None,
            web_rc: RECT::default(),
            retry: PreviewRetry::new(retry_timer),
            shown: false,
            address: RunAddress::default(),
            access_id: None,
            access_secret: None,
            access_suffix: None,
            access_read: false,
            req_run: None,
            req_profiles: None,
            req_log: None,
            req_sessions: None,
            req_delete: None,
            req_access: None,
        }
    }

    /// Whether the served page answers, unless the run is being served again.
    fn follow_page(&mut self, cx: &Cx) {
        if !self.busy {
            self.retry.follow(cx, self.url.as_deref(), self.web.as_ref());
        }
    }

    /// The browser reported a change: lay the tab out again while its host is on top (C `project_run_web_changed`).
    pub(crate) fn web_changed(&mut self, cx: &Cx) {
        self.follow_page(cx);
        if cx.pane().and_then(|p| p.top()).is_some_and(|top| top == *cx.screen()) {
            relayout(cx);
        }
    }

    /// Reads the setup's console every 1.5 s while the branch is being served (C `project_run_timer_on`).
    pub(crate) fn timer_on(&self, cx: &Cx, on: bool) {
        let Some(hwnd) = cx.hwnd() else { return };
        // SAFETY: the tab's own timer on its host pane's window.
        unsafe {
            if on {
                SetTimer(Some(hwnd), self.timer, LOG_EVERY_MS, None);
            } else {
                let _ = KillTimer(Some(hwnd), self.timer);
            }
        }
    }

    /// The session the tab shows: the one serving it, else the one being prepared for it (C `project_run_target`).
    pub(crate) fn target(&self) -> Option<&str> {
        self.session.as_deref().or(self.log_session.as_deref())
    }

    /// The profile shown as chosen: the one picked, else the one served, else the project's default
    /// (C `project_run_shown_profile`).
    pub(crate) fn shown_profile(&self) -> Option<&str> {
        self.want.as_deref().or(self.profile.as_deref()).or(self.profiles.first().map(String::as_str))
    }

    /// Shows the served address, starting the browser again when the address changed.
    fn show_url(&mut self, cx: &Cx, url: &str) {
        if self.url.as_deref() != Some(url) {
            self.web = None;
            self.url = Some(url.to_string());
        }
        relayout(cx);
    }

    fn branch_from(&mut self, session: &Json) {
        if let Some(b) = session.get("startBranch").str_nonempty().or_else(|| session.get("branch").str_nonempty()) {
            self.branch = Some(b.to_string());
        }
    }

    // MARK: - The log

    fn follow(&mut self, session: &str) {
        if self.log_session.as_deref() == Some(session) {
            return;
        }
        self.log_session = Some(session.to_string());
        run_log_clear(&mut self.log);
    }

    fn log_events_done(&mut self, cx: &Cx, req: Request) {
        self.req_log = None;
        if !req.ok || req.args.get("sessionId").str() != self.log_session.as_deref() {
            return;
        }
        let result = req.result.unwrap_or(Json::Null);
        if run_log_add_events(&mut self.log, result.get("events")) {
            cx.relayout();
        }
    }

    /// While `serve_branch` prepares the session, its id is not known yet: the newest branch preview of the project is it.
    fn log_find_done(&mut self, _cx: &Cx, req: Request) {
        self.req_log = None;
        if !req.ok || self.session.is_some() {
            return;
        }
        if let Some(id) = req.result.as_ref().and_then(run_session_preparing_branch) {
            self.follow(&id);
        }
    }

    fn log_tick(&mut self, cx: &Cx) {
        if !self.busy {
            self.timer_on(cx, false);
            return;
        }
        if is_pending(&self.req_log) {
            return;
        }
        if let Some(session) = self.session.clone() {
            self.follow(&session);
        }
        if let Some(log_session) = self.log_session.clone().filter(|_| store::supports("session")) {
            let mut args = Json::object();
            args.set_str("sessionId", Some(&log_session));
            args.set_num("since", self.log.cursor);
            let done = self.host.deliver(cx, |p: &mut ProjectRun, cx, req: Request| p.log_events_done(cx, req));
            self.req_log = Some(store::call("session", args, 0, done));
        } else if self.session.is_none() && store::supports("sessions") {
            let mut args = Json::object();
            args.set_str("repo", Some(&self.repo));
            let done = self.host.deliver(cx, |p: &mut ProjectRun, cx, req: Request| p.log_find_done(cx, req));
            self.req_log = Some(store::call("sessions", args, 0, done));
        }
    }

    // MARK: - Serving

    fn run_done(&mut self, cx: &Cx, req: Request) {
        self.req_run = None;
        self.busy = false;
        let switched = req.args.get("sessionId").str().is_some();
        let asked = self.asked.take();
        if !req.ok {
            request_error_into(&mut self.serve_error, &req);
            let gone = req
                .error
                .as_ref()
                .is_some_and(|e| e.status == 404 || e.message.as_deref().is_some_and(|m| m.contains("no live workspace")));
            if switched && gone {
                // The session closed or expired, and its page with it: the next try prepares a new one.
                self.session = None;
                self.url = None;
                self.web = None;
            } else if switched {
                // A refused switch leaves the app serving what it served.
                self.want = self.profile.clone();
            }
        } else {
            let result = req.result.unwrap_or(Json::Null);
            let session = result.get("session");
            if let Some(id) = session.get("id").str() {
                self.session = Some(id.to_string());
            }
            self.branch_from(session);
            self.profile = result.get("profile").str().map(str::to_string);
            match result.get("url").str().filter(|u| safe_web_url(u)) {
                Some(url) => {
                    let same = self.url.as_deref() == Some(url);
                    self.show_url(cx, url);
                    // The same address after a restart is a new app behind it.
                    if same && let Some(web) = &self.web {
                        web.reload();
                    }
                }
                None => self.serve_error = Some("The server did not say where it serves the branch.".to_string()),
            }
            // A profile picked while this request was out, or a new session served with the default.
            if self.want.is_some() && self.session.is_some() && self.want != asked && self.want != self.profile {
                self.start(cx);
                return;
            }
        }
        self.follow_page(cx);
        relayout(cx);
    }

    /// Serves the branch: the run's session again, with the picked profile, when there is one; else a new session,
    /// which the server serves with the project's default profile (switched afterwards when another was picked).
    pub(crate) fn start(&mut self, cx: &Cx) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.retry.stop(cx);
        self.serve_error = None;
        let mut args = Json::object();
        let op = match self.session.clone().filter(|_| store::supports("serve")) {
            Some(session) => {
                args.set_str("sessionId", Some(&session));
                if let Some(want) = &self.want {
                    args.set_str("profile", Some(want));
                }
                self.asked = self.want.clone();
                "serve"
            }
            None => {
                args.set_str("repo", Some(&self.repo));
                "serve_branch"
            }
        };
        let done = self.host.deliver(cx, |p: &mut ProjectRun, cx, req: Request| p.run_done(cx, req));
        self.req_run = Some(store::call(op, args, SERVE_TIMEOUT_MS, done));
        if let Some(asked) = &self.asked {
            run_log_add(&mut self.log, &format!("\u{25B6} Switching to profile {asked}"), false);
        }
        self.timer_on(cx, true);
        relayout(cx);
    }

    fn resume(&mut self, cx: &Cx) {
        if self.url.is_none() && !self.busy && self.serve_error.is_none() {
            self.start(cx);
        }
    }

    /// A Run already serving the branch (a branch preview with a serve link) is shown as it is.
    fn sessions_done(&mut self, cx: &Cx, req: Request) {
        self.req_sessions = None;
        self.sessions_read = true;
        if req.ok && self.url.is_none() && !self.busy {
            let result = req.result.unwrap_or(Json::Null);
            if let Some((id, url)) = run_session_serving_branch(&result) {
                self.session = Some(id.clone());
                for row in result.get("sessions").items() {
                    if row.get("id").str() == Some(id.as_str()) {
                        self.branch_from(row);
                    }
                }
                self.show_url(cx, &url);
            }
        }
        if self.pending {
            self.pending = false;
            self.resume(cx);
        }
        relayout(cx);
    }

    fn profiles_done(&mut self, cx: &Cx, req: Request) {
        self.req_profiles = None;
        if !req.ok {
            return;
        }
        self.profiles_read = true;
        self.profiles = run_profiles_parse(req.result.as_ref().unwrap_or(&Json::Null), &self.repo);
        relayout(cx);
    }

    /// C `project_run_open`: reads the profiles and the project's sessions once, then serves the branch unless a Run
    /// already serves it.
    pub(crate) fn open_tab(&mut self, cx: &Cx) {
        if !self.profiles_read && !is_pending(&self.req_profiles) && store::supports("projects") {
            let done = self.host.deliver(cx, |p: &mut ProjectRun, cx, req: Request| p.profiles_done(cx, req));
            self.req_profiles = Some(store::call("projects", Json::object(), 0, done));
        }
        // Until the project's sessions are read, a Run serving the branch may be among them.
        if !self.sessions_read && store::supports("sessions") {
            self.pending = true;
            if !is_pending(&self.req_sessions) {
                let mut args = Json::object();
                args.set_str("repo", Some(&self.repo));
                let done = self.host.deliver(cx, |p: &mut ProjectRun, cx, req: Request| p.sessions_done(cx, req));
                self.req_sessions = Some(store::call("sessions", args, 0, done));
            }
        } else {
            self.resume(cx);
        }
        if self.busy {
            self.timer_on(cx, true);
        }
        relayout(cx);
    }

    fn pick_profile(&mut self, cx: &Cx, pt: POINT) {
        if self.profiles.is_empty() {
            return;
        }
        let Some(hwnd) = cx.hwnd() else { return };
        let shown = self.shown_profile().map(str::to_string);
        // SAFETY: a popup menu made, tracked and destroyed here; its labels outlive the AppendMenuW calls that copy them.
        let chosen = unsafe {
            let Ok(menu) = CreatePopupMenu() else { return };
            for (i, name) in self.profiles.iter().enumerate() {
                let label = utf8_to_wide(&if i > 0 { name.clone() } else { format!("{name} (default)") });
                let flags = if shown.as_deref() == Some(name.as_str()) { MF_STRING | MF_CHECKED } else { MF_STRING };
                let _ = AppendMenuW(menu, flags, 1 + i, PCWSTR(label.as_ptr()));
            }
            let chosen = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTALIGN | TPM_TOPALIGN, pt.x, pt.y, None, hwnd, None);
            let _ = DestroyMenu(menu);
            chosen.0
        };
        if chosen >= 1 {
            self.choose_profile(cx, chosen as usize - 1);
        }
    }

    /// The profile at `index` was picked in the header's menu.
    pub(crate) fn choose_profile(&mut self, cx: &Cx, index: usize) {
        let Some(name) = self.profiles.get(index).cloned() else { return };
        if self.shown_profile() == Some(name.as_str()) {
            return;
        }
        self.want = Some(name);
        // While a request is out, its answer switches to the new pick.
        if !self.busy {
            self.start(cx);
        }
        relayout(cx);
    }

    // MARK: - Deleting

    /// The run's session was deleted, and the workspace serving it with it: opening the tab again prepares a new one.
    fn forget(&mut self, cx: &Cx) {
        self.req_run = None;
        self.req_log = None;
        self.busy = false;
        self.session = None;
        self.url = None;
        self.profile = None;
        self.asked = None;
        self.serve_error = None;
        self.log_session = None;
        run_log_clear(&mut self.log);
        self.web = None;
        self.retry.stop(cx);
        self.timer_on(cx, false);
    }

    fn reload(&mut self, cx: &Cx) {
        if self.retry.covers() {
            self.retry.again(cx, self.web.as_ref());
            relayout(cx);
        } else if let Some(web) = &self.web {
            web.reload();
        }
    }

    fn delete_done(&mut self, cx: &Cx, req: Request) {
        self.req_delete = None;
        self.deleting = false;
        let id = req.args.get("sessionId").str().map(str::to_string);
        if req.ok {
            self.delete_error = None;
            if id.is_some() && (id == self.session || id == self.log_session) {
                self.forget(cx);
            }
            // The sidebar drops the row now instead of at its next poll.
            if let Some(id) = &id {
                crate::screens::projects::sessions_forget(Some(&self.repo), id);
            }
        } else {
            request_error_into(&mut self.delete_error, &req);
        }
        relayout(cx);
    }

    fn delete_run(&mut self, cx: &Cx) {
        let Some(id) = self.target().map(str::to_string) else { return };
        if self.deleting || !store::supports("delete") {
            return;
        }
        let ok = app::confirm(
            "Delete this run?",
            "Its workspace stops serving the branch, and its conversation and transcript are deleted permanently.",
            Some("Delete"),
            true,
        );
        // The run may have changed while the dialog was open: delete the one asked about only if it is still shown.
        if ok && !self.deleting && self.target() == Some(id.as_str()) {
            self.deleting = true;
            self.delete_error = None;
            let mut args = Json::object();
            args.set_str("sessionId", Some(&id));
            let done = self.host.deliver(cx, |p: &mut ProjectRun, cx, req: Request| p.delete_done(cx, req));
            self.req_delete = Some(store::call("delete", args, 0, done));
            relayout(cx);
        }
    }
}

impl ProjectTab for ProjectRun {
    fn open(&mut self, cx: &Cx) {
        self.open_tab(cx);
    }

    fn refresh(&mut self, cx: &Cx) {
        // F5 reloads the page, as in a browser; with none up, it tries again.
        if self.web.is_some() {
            self.reload(cx);
            return;
        }
        if !self.busy {
            self.serve_error = None;
            self.start(cx);
        }
    }

    fn layout(&mut self, cx: &Cx, doc: &mut Doc, w: i32) {
        self.layout_tab(cx, doc, w);
    }

    fn header(&mut self, _cx: &Cx, info: &mut HeaderInfo) {
        self.header_tab(info);
    }

    fn place(&mut self, cx: &Cx, content: &RECT, scroll_y: i32, shown: bool) {
        self.place_tab(cx, content, scroll_y, shown);
    }

    fn action(&mut self, cx: &Cx, action: i32, _arg: isize, pt: POINT) -> bool {
        if action < self.base || action >= self.base + ACTIONS {
            return false;
        }
        match action - self.base {
            A_PROFILE => self.pick_profile(cx, pt),
            A_RELOAD => self.reload(cx),
            A_BACK => {
                if let Some(web) = &self.web {
                    web.back();
                }
            }
            A_FORWARD => {
                if let Some(web) = &self.web {
                    web.forward();
                }
            }
            A_BROWSER => {
                let url = self.web.as_ref().and_then(|w| w.url()).or(self.url.as_deref()).map(str::to_string);
                if let Some(url) = url {
                    open_web_url(&url);
                }
            }
            A_RETRY if self.retry.covers() => self.reload(cx),
            A_RETRY => self.start(cx),
            A_DELETE => self.delete_run(cx),
            _ => {}
        }
        true
    }

    fn timer(&mut self, cx: &Cx, id: usize) -> bool {
        if id == self.timer {
            self.log_tick(cx);
        } else if id == self.retry.timer {
            if self.retry.tick(cx, self.web.as_ref()) {
                relayout(cx);
            }
        } else {
            return false;
        }
        true
    }

    fn destroy(&mut self, cx: &Cx) {
        self.req_run = None;
        self.req_profiles = None;
        self.req_log = None;
        self.req_sessions = None;
        self.req_delete = None;
        self.req_access = None;
        self.timer_on(cx, false);
        self.retry.stop(cx);
        run_address_free(&mut self.address);
        self.web = None;
        run_log_clear(&mut self.log);
    }
}
