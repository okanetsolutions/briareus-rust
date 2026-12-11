//! Port of app/screen_projects*.c: the sidebar. Its root lists the projects with their conversations' counts
//! (`screen_projects.c`, here); a project opens its conversations (`sessions.rs`, with ☑ Select and the bulk actions
//! in `bulk.rs`); both draw the strip and the foot (`toolbar.rs`) and their rows (`rows.rs`); `cache.rs` takes a
//! conversation out of the saved lists; `internal.rs` is screen_projects_internal.h.

mod bulk;
mod cache;
pub(crate) mod internal;
mod rows;
pub mod sessions;
mod toolbar;

pub use internal::{
    ACT_ALL, ACT_BACK, ACT_BOARD, ACT_BULK_CLOSE, ACT_BULK_DELETE, ACT_DASHBOARD, ACT_DELETE_ALL, ACT_FINDINGS, ACT_FOLD_SESSION, ACT_MAIL,
    ACT_NEW, ACT_OPEN_PROJECT, ACT_OPEN_SESSION, ACT_PICK, ACT_PIN_SESSION, ACT_SELECT, ACT_SELECT_ALL, ACT_SETTINGS, ACT_SIGN_OUT, ACT_SSH,
    ACT_STATUS, ACT_WHATSAPP, TIMER_POLL, status_count, waiting,
};
#[cfg(test)]
pub(crate) use internal::ID_SESSION_SEARCH;
pub use sessions::{SessionsScreen, forget as sessions_forget};
pub(crate) use toolbar::sign_out;
pub use toolbar::{sidebar_common_action, sidebar_footer_height, sidebar_footer_paint, sidebar_top};

use super::{Cx, Screen, ScreenKind, ScreenRef};
use crate::app;
use crate::canvas::Canvas;
use crate::common::Poller;
use crate::doc::Doc;
use crate::pane::Pane;
use crate::session_cache;
use crate::session_feed::SessionFeed;
use crate::sidebar_footer_controls::FooterRects;
use crate::{slack_approvals, ssh_approvals};
use crate::store::{self, Request, Slot};
use crate::theme::{DT_END_ELLIPSIS, DT_SINGLELINE, DT_WORDBREAK, FontId, px, theme};
use briareus_core::json::Json;
use briareus_core::models::{Project, projects_json, projects_parse, sessions_parse};
use internal::{cache_store, cache_value, set_status_count, set_waiting};
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::UI::Controls::DRAWITEMSTRUCT;

pub const KIND: ScreenKind = ScreenKind::Projects;

/// The sidebar's root (C `ProjectsScreen`).
#[derive(Default)]
pub struct ProjectsScreen {
    pub projects: Vec<Project>,
    /// Per project: how many conversations, and whether one is working.
    pub counts: Vec<i32>,
    pub busy: Vec<bool>,
    pub loaded: bool,
    pub error: Option<String>,
    req: Slot,
    req_sessions: Slot,
    poller: Poller,
    feed: Option<SessionFeed>,
    reload_counts: bool,
    footer: FooterRects,
}

/// C `projects_screen_new`: the sidebar's root.
pub fn new() -> ScreenRef {
    ScreenRef::new(Some("projects"), ProjectsScreen::default())
}

/// The projects the sidebar lists, as its root last read them; empty before (C `projects_list`).
pub fn projects_list() -> Vec<Project> {
    let Some(root) = app::sidebar_pane().and_then(|p| p.root()) else { return Vec::new() };
    root.with_as(|s: &mut ProjectsScreen, _| s.projects.clone()).unwrap_or_default()
}

/// Takes the counts again against the live project list, and lays the sidebar out again
/// (C `screen_projects_recount`).
pub fn recount(sidebar: Option<&Pane>) {
    let Some(root) = sidebar.and_then(Pane::root) else { return };
    let counted = root.with_as(|s: &mut ProjectsScreen, _| s.count()).is_some();
    if !counted {
        return;
    }
    if let Some(pane) = root.pane() {
        pane.relayout();
    }
    if let Some(top) = sidebar.and_then(Pane::top)
        && top != root
        && let Some(pane) = top.pane()
    {
        pane.relayout();
    }
}

/// The approvals or the saved conversations changed: the sidebar's Findings and Status counts are taken again
/// (C `projects_recount_findings`).
pub fn recount_findings() {
    recount(app::sidebar_pane().as_ref());
}

impl ProjectsScreen {
    /// What the saved lists say about each project's conversations, before the server is asked (C `projects_count`).
    fn count(&mut self) {
        self.counts = vec![0; self.projects.len()];
        self.busy = vec![false; self.projects.len()];
        for (i, p) in self.projects.iter().enumerate() {
            let Some(sessions) = cache_value(&format!("sessions:{}", p.repo)).as_ref().and_then(sessions_parse) else { continue };
            self.counts[i] = sessions.len() as i32;
            self.busy[i] = sessions.iter().any(|s| s.is_active());
        }
        set_waiting(ssh_approvals::badge() + slack_approvals::badge());
        set_status_count(session_cache::status_waiting(&self.projects));
    }

    fn show(&mut self, value: &Json) {
        let Some(items) = projects_parse(value) else { return };
        self.projects = items;
        self.loaded = true;
        self.count();
    }

    fn count_done(&mut self, cx: &Cx, req: Request) {
        if req.ok
            && let Some(items) = req.result.as_ref().and_then(sessions_parse)
        {
            // One list for every project the token can see; each project's own rows are saved under its key.
            session_cache::save(&self.projects, &items);
        }
        self.count();
        if self.feed.is_none() {
            self.poller.finished(!req.ok, req.error.as_ref().map_or(-1.0, |e| e.retry_after));
        } else if !req.ok {
            self.reload_counts = true;
        }
        cx.relayout();
    }

    #[cfg(test)]
    pub(crate) fn counts_need_reload(&self) -> bool {
        self.reload_counts
    }

    fn load_counts(&mut self, cx: &Cx) {
        let done = cx.deliver(|s: &mut ProjectsScreen, cx: &Cx, req: Request| s.count_done(cx, req));
        self.req_sessions = Some(store::call("sessions", Json::object(), 0, done));
    }

    fn done(&mut self, cx: &Cx, req: Request) {
        let reload_counts = req.ok && std::mem::take(&mut self.reload_counts);
        if req.ok {
            if let Some(result) = &req.result {
                self.show(result);
            }
            self.error = None;
            cache_store(&projects_json(&self.projects), "projects");
            cx.relayout();
            // Every project's conversations, for the counts and the dots.
            if (self.feed.is_none() || reload_counts) && store::supports("sessions") {
                self.load_counts(cx);
                if self.feed.is_none() {
                    return;
                }
            }
        } else {
            store::request_error_into(&mut self.error, &req);
            self.loaded = true;
        }
        self.poller.finished(!req.ok, req.error.as_ref().map_or(-1.0, |e| e.retry_after));
        cx.relayout();
    }

    fn show_saved(&mut self, cx: &Cx) {
        if !self.loaded
            && let Some(saved) = cache_value("projects")
        {
            self.show(&saved);
            cx.relayout();
        }
    }

    fn load(&mut self, cx: &Cx) {
        self.show_saved(cx);
        if store::is_pending(&self.req) || store::is_pending(&self.req_sessions) {
            self.poller.finished(false, -1.0);
            return;
        }
        let done = cx.deliver(|s: &mut ProjectsScreen, cx: &Cx, req: Request| {
            s.req = None;
            s.done(cx, req)
        });
        self.req = Some(store::call("projects", Json::object(), 0, done));
    }
}

impl Screen for ProjectsScreen {
    fn flags(&self) -> super::ScreenFlags {
        super::ScreenFlags { effective_visibility: true, ..Default::default() }
    }

    fn destroy(&mut self, _cx: &Cx) {
        self.feed = None;
        self.req = None;
        self.req_sessions = None;
        self.poller.stop();
        self.footer.destroy();
    }

    fn layout(&mut self, cx: &Cx, doc: &mut Doc) {
        let t = theme();
        let w = doc.width;
        let selected = cx.pane().and_then(|p| p.selected_id());
        toolbar::sidebar_top(doc, selected.as_deref());
        if !store::can_manage() {
            doc.text(px(8), w - px(16), "\u{1F512} Read-only access", FontId::Caption, t.muted, DT_SINGLELINE | DT_END_ELLIPSIS);
            doc.space(px(8));
        }
        if let Some(error) = &self.error {
            doc.notice(px(8), w - px(16), error);
            doc.space(px(8));
        }
        if self.loaded && store::supports("sessions") {
            let h = px(rows::PROJECT_ROW_H);
            rows::doc_project_row(doc, w, "All", self.counts.iter().sum(), self.busy.iter().any(|b| *b), false, true, h, ACT_ALL, 0);
            doc.space(px(2));
        }
        for (i, p) in self.projects.iter().enumerate() {
            let count = self.counts.get(i).copied().unwrap_or(0);
            let busy = self.busy.get(i).copied().unwrap_or(false);
            rows::doc_project_row(doc, w, p.title(), count, busy, false, true, px(rows::PROJECT_ROW_H), ACT_OPEN_PROJECT, i as isize);
            doc.space(px(2));
        }
        if self.loaded && self.projects.is_empty() && self.error.is_none() {
            let empty = "No projects yet. Add one in Settings \u{2192} Projects.";
            doc.text(px(8), w - px(16), empty, FontId::Footnote, t.muted, DT_WORDBREAK);
        }
        if !self.loaded {
            doc.loading(0, w, Some("Loading projects\u{2026}"));
        }
        doc.space(px(8));
    }

    fn action(&mut self, cx: &Cx, action: i32, arg: isize, _pt: POINT) {
        let pane = cx.pane();
        if sidebar_common_action(pane.as_ref(), action) {
            return;
        }
        if action == ACT_NEW {
            app::show_detail(sessions::new_session_screen_new(None, &self.projects));
            return;
        }
        if action == ACT_ALL && self.loaded && store::supports("sessions") {
            if let Some(pane) = pane {
                pane.push(sessions::all(&self.projects));
            }
            return;
        }
        if action == ACT_OPEN_PROJECT
            && let Some(p) = usize::try_from(arg).ok().and_then(|i| self.projects.get(i))
            && let Some(pane) = pane
        {
            pane.push(sessions::new(p));
        }
    }

    fn timer(&mut self, cx: &Cx, id: usize) {
        if let Some(feed) = self.feed.as_ref().filter(|feed| feed.timer == id) {
            if self.loaded && !store::is_pending(&self.req) && !store::is_pending(&self.req_sessions) {
                let batch = feed.drain();
                if batch.end.is_some() {
                    self.feed = None;
                    if let Some(pane) = cx.pane() {
                        self.poller.start(&pane, TIMER_POLL, 30000);
                    }
                } else if (batch.opened || batch.sessions_changed(None)) && store::supports("sessions") {
                    self.load_counts(cx);
                }
            }
            return;
        }
        if self.poller.fired(id) {
            self.load(cx);
        }
    }

    fn footer_height(&mut self, _cx: &Cx, width: i32) -> i32 {
        sidebar_footer_height(width)
    }

    fn footer_paint(&mut self, cx: &Cx, cv: &mut Canvas, rc: &RECT) {
        sidebar_footer_paint(cv, rc, &mut self.footer, false, true);
        if let Some(hwnd) = cx.hwnd() {
            self.footer.place(hwnd);
        }
    }

    fn footer_click(&mut self, cx: &Cx, pt: POINT) {
        let pane = cx.pane();
        if toolbar::player_click(pane.as_ref(), &self.footer, pt) {
            return;
        }
        toolbar::footer_click_common(pane.as_ref(), &self.footer, pt);
    }

    fn footer_press(&mut self, cx: &Cx, pt: POINT) -> bool {
        toolbar::player_press(cx.pane().as_ref(), &self.footer, pt)
    }

    fn footer_drag(&mut self, cx: &Cx, pt: POINT) {
        toolbar::player_drag(cx.pane().as_ref(), &self.footer, pt);
    }

    fn footer_wheel(&mut self, cx: &Cx, pt: POINT, delta: i32) -> bool {
        toolbar::player_wheel(cx.pane().as_ref(), &self.footer, pt, delta)
    }

    fn visible(&mut self, cx: &Cx, shown: bool) {
        if !shown {
            self.footer.hide();
        }
        if shown {
            self.show_saved(cx);
            self.count();
            self.feed = SessionFeed::start(cx, "events", Json::object());
            if let Some(pane) = cx.pane() {
                self.poller.start(&pane, TIMER_POLL, 30000);
            }
        } else {
            self.feed = None;
            self.poller.stop();
            self.req = None;
            self.req_sessions = None;
        }
    }

    fn command(&mut self, cx: &Cx, id: i32, code: i32, control: HWND) {
        if let Some(action) = FooterRects::command(id, code, control) {
            sidebar_common_action(cx.pane().as_ref(), action);
        }
    }

    fn draw_control(&mut self, cx: &Cx, item: &DRAWITEMSTRUCT) -> bool {
        cx.hwnd().is_some_and(|hwnd| self.footer.draw(hwnd, item))
    }

    fn key(&mut self, _cx: &Cx, vk: u32, ctrl: bool, shift: bool) -> bool {
        self.footer.key(vk, ctrl, shift)
    }

    fn refresh(&mut self, cx: &Cx) {
        self.req = None;
        self.req_sessions = None;
        self.reload_counts = true;
        self.load(cx);
    }

    fn activated(&mut self, cx: &Cx, active: bool) {
        if active && self.poller.running && let Some(pane) = cx.pane() {
            self.poller.start(&pane, TIMER_POLL, 30000);
        }
    }

    fn connection_changed(&mut self, cx: &Cx, offline: bool) {
        self.feed = SessionFeed::start(cx, "events", Json::object());
        if offline {
            if let Some(pane) = cx.pane() {
                self.poller.start(&pane, TIMER_POLL, 30000);
            }
        } else {
            self.load(cx);
        }
    }
}
