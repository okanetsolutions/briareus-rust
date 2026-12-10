//! Port of app/screen_projects_sessions.c: inside a project, its conversations, each orchestrator's workers nested
//! under it and foldable, with ☑ Select and the bulk Close and Delete (bulk.rs).

use super::internal::*;
use super::rows::{BACK_ROW_H, PROJECT_ROW_H, doc_dashboard_session_row, doc_project_row, paint_back_row};
use super::toolbar::{player_drag, player_press, player_wheel, sidebar_common_action, sidebar_top};
use super::{cache, projects_list, recount_findings};
use crate::app;
use crate::canvas::Canvas;
use crate::common::Poller;
use crate::doc::Doc;
use crate::screens::{Cx, Screen, ScreenFlags, ScreenRef};
use crate::session_feed::SessionFeed;
use crate::sidebar_footer_controls::FooterRects;
use crate::store::{self, Request, Slot};
use crate::theme::{DT_LEFT, DT_WORDBREAK, FontId, px, theme};
use briareus_core::json::Json;
use briareus_core::models::{Project, Session, sessions_json, sessions_parse};
use briareus_core::session_tree::{SessionFolds, SessionNode, sessions_folded, sessions_nested};
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::UI::Controls::DRAWITEMSTRUCT;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_CONTROL, VK_ESCAPE};

/// A project's conversations in the sidebar (C `SessionsScreen`).
#[derive(Default)]
pub struct SessionsScreen {
    pub project: Project,
    pub sessions: Vec<Session>,
    pub loaded: bool,
    pub error: Option<String>,
    pub(crate) req: Slot,
    pub(crate) req_bulk: Slot,
    pub(crate) poller: Poller,
    pub(crate) feed: Option<SessionFeed>,
    pub(crate) footer: FooterRects,
    pub select_mode: bool,
    pub picked: Vec<String>,
    /// The orchestrators whose workers are hidden.
    pub folds: SessionFolds,
    /// A bulk close or delete works through the picked conversations one at a time.
    pub(crate) queue: Vec<String>,
    pub(crate) queue_done: usize,
    pub(crate) queue_delete: bool,
    pub bulk_error: Option<String>,
    /// The bulk bar's parts as last painted (C's static `g_bulk`).
    pub(crate) bulk: super::bulk::BulkRects,
}

/// C `sessions_screen_new`: the project is copied.
pub fn new(project: &Project) -> ScreenRef {
    let id = format!("sessions:{}", project.repo);
    ScreenRef::new(Some(&id), SessionsScreen { project: project.clone(), ..Default::default() })
}

/// The pull request board of the project (C `screen_projects_board_screen`: `pulls_screen_new(project)`).
pub fn board_screen(project: &Project) -> ScreenRef {
    crate::screens::pulls::new(project)
}

/// C `conversation_screen_new(session)`.
fn conversation_screen_new(session: &Session) -> ScreenRef {
    crate::screens::conversation::new(session)
}

/// C `new_session_screen_new(project, projects)`.
pub(crate) fn new_session_screen_new(project: Option<&Project>, projects: &[Project]) -> ScreenRef {
    crate::screens::new_session::new(project, projects)
}

/// Open = still holding a workspace and a database, the only kind Close has anything to release.
pub(crate) fn session_open(s: &Session) -> bool {
    matches!(s.status(), "queued" | "preparing" | "running" | "idle")
}

/// A deleted conversation goes from the saved list and, when its project's list is on show, from the screen, which
/// then asks the server again (C `sessions_forget`).
pub fn forget(repo: Option<&str>, id: &str) {
    if id.is_empty() {
        return;
    }
    // The saved list, so a restart does not bring the conversation back.
    cache::forget_cached_session(repo, id);
    // The list on screen, right away rather than at its next poll.
    let Some(top) = app::sidebar_pane().and_then(|p| p.top()) else { return };
    let (repo, id) = (repo.map(str::to_string), id.to_string());
    top.call(move |s, cx| {
        if let Some(s) = s.as_any_mut().downcast_mut::<SessionsScreen>() {
            s.forget_shown(cx, repo.as_deref(), &id);
        }
    });
}

impl SessionsScreen {
    fn cache_key(&self) -> String {
        format!("sessions:{}", self.project.repo)
    }

    fn selected_id(&self, cx: &Cx) -> Option<String> {
        cx.pane().and_then(|p| p.selected_id())
    }

    fn show(&mut self, value: &Json, from_server: bool) {
        let Some(items) = sessions_parse(value) else { return };
        if from_server {
            // Transcripts of conversations that are gone go with them.
            for old in &self.sessions {
                if !items.iter().any(|s| s.id() == old.id()) {
                    cache_remove(&format!("transcript:{}", old.id()));
                }
            }
        }
        self.sessions = items;
        self.loaded = true;
    }

    fn done(&mut self, cx: &Cx, req: Request) {
        let retry_after = req.error.as_ref().map_or(-1.0, |e| e.retry_after);
        if req.ok {
            if let Some(result) = &req.result {
                self.show(result, true);
            }
            self.error = None;
            cache_store(&sessions_json(&self.sessions), &self.cache_key());
            recount_findings();
        } else {
            store::request_error_into(&mut self.error, &req);
            self.loaded = true;
            if self.feed.is_some() && !self.poller.running {
                self.start_polling(cx);
            }
        }
        self.poller.finished(!req.ok, retry_after);
        if req.ok && self.feed.is_some() {
            self.poller.stop();
        }
        cx.relayout();
    }

    fn show_saved(&mut self, cx: &Cx) {
        if !self.loaded
            && let Some(saved) = cache_value(&self.cache_key())
        {
            self.show(&saved, false);
            crate::trace!("sessions {} shown from the cache ({} rows)", self.project.repo, self.sessions.len());
            cx.relayout();
        }
    }

    pub(crate) fn load(&mut self, cx: &Cx) {
        crate::trace!("sessions {} load (loaded={}, pending={})", self.project.repo, self.loaded, store::is_pending(&self.req));
        self.show_saved(cx);
        if store::is_pending(&self.req) {
            return;
        }
        let mut args = Json::object();
        args.set_str("repo", Some(&self.project.repo));
        let done = cx.deliver(|s: &mut SessionsScreen, cx: &Cx, req: Request| s.done(cx, req));
        self.req = Some(store::call("sessions", args, 0, done));
    }

    fn start_polling(&mut self, cx: &Cx) {
        if let Some(pane) = cx.pane() {
            self.poller.start(&pane, TIMER_POLL, 7000);
        }
    }

    fn follow(&mut self, cx: &Cx) {
        self.feed = SessionFeed::start(cx, "events", Json::object());
        if self.feed.is_some() {
            self.poller.stop();
        } else {
            self.start_polling(cx);
        }
    }

    fn forget_shown(&mut self, cx: &Cx, repo: Option<&str>, id: &str) {
        if repo != Some(self.project.repo.as_str()) {
            return;
        }
        if let Some(i) = self.sessions.iter().position(|s| s.id() == id) {
            self.sessions.remove(i);
        }
        cx.relayout();
        // And the server's word on it, in case the list changed in other ways too.
        self.req = None;
        self.load(cx);
    }

    fn is_picked(&self, id: &str) -> bool {
        self.picked.iter().any(|p| p == id)
    }

    /// C `screen_projects_toggle_pick`.
    pub fn toggle_pick(&mut self, id: &str) {
        if let Some(i) = self.picked.iter().position(|p| p == id) {
            self.picked.swap_remove(i);
            return;
        }
        self.picked.push(id.to_string());
    }

    /// C `screen_projects_clear_picks`.
    pub fn clear_picks(&mut self) {
        self.picked.clear();
    }

    /// The open conversation's place in the list, which folding never hides; `None` while none of these is open.
    fn open_index(&self, selected: Option<&str>) -> Option<usize> {
        let id = selected?.strip_prefix("conversation:")?;
        self.sessions.iter().position(|s| s.id() == id)
    }

    /// The rows on show: each orchestrator's workers under it, a folded one's left out, but never the open
    /// conversation (C `screen_projects_shown_rows`).
    pub fn shown_rows_at(&self, selected: Option<&str>) -> Vec<SessionNode> {
        let mut rows = sessions_nested(&self.sessions);
        let n = sessions_folded(&mut rows, &self.sessions, &self.folds, self.open_index(selected));
        rows.truncate(n);
        rows
    }

    pub(crate) fn shown_rows(&self, cx: &Cx) -> Vec<SessionNode> {
        self.shown_rows_at(self.selected_id(cx).as_deref())
    }

    /// Picks every row on show, and only those (C `screen_projects_select_all`).
    pub fn select_all(&mut self, cx: &Cx) {
        self.clear_picks();
        let ids: Vec<String> = self.shown_rows(cx).iter().map(|r| self.sessions[r.index].id().to_string()).collect();
        for id in ids {
            self.toggle_pick(&id);
        }
    }

    /// Folding drops the picks it hides, so a bulk Close or Delete never acts on a row out of sight.
    fn toggle_fold(&mut self, cx: &Cx, id: &str) {
        self.folds.toggle(id);
        let shown: Vec<String> = self.shown_rows(cx).iter().map(|r| self.sessions[r.index].id().to_string()).collect();
        self.picked.retain(|p| shown.contains(p));
    }

}

impl Screen for SessionsScreen {
    fn flags(&self) -> ScreenFlags {
        ScreenFlags { effective_visibility: true, ..Default::default() }
    }

    fn destroy(&mut self, _cx: &Cx) {
        self.feed = None;
        self.footer.destroy();
        self.req = None;
        self.req_bulk = None;
        self.poller.stop();
    }

    fn layout(&mut self, cx: &Cx, doc: &mut Doc) {
        let t = theme();
        let w = doc.width;
        let selected = self.selected_id(cx);
        sidebar_top(doc, selected.as_deref());
        // `‹ All projects`, the current scope, then its conversations.
        let back = doc.custom(0, w, px(BACK_ROW_H), Box::new(paint_back_row), ACT_BACK, 0);
        doc.items[back].text = Some("All projects".to_string());
        doc.space(px(2));
        let board_id = format!("pulls:{}", self.project.repo);
        doc_project_row(doc, w, self.project.title(), self.sessions.len() as i32, false, selected.as_deref() == Some(board_id.as_str()), false, px(PROJECT_ROW_H), ACT_BOARD, 0);
        doc.space(px(6));
        if let Some(error) = &self.error {
            doc.notice(px(8), w - px(16), error);
            doc.space(px(8));
        }
        for row in self.shown_rows_at(selected.as_deref()) {
            let ses = &self.sessions[row.index];
            let id = format!("conversation:{}", ses.id());
            let picked = self.is_picked(ses.id());
            let lit = if self.select_mode { picked } else { selected.as_deref() == Some(id.as_str()) };
            let fold = (row.workers > 0).then(|| self.folds.contains(ses.id()));
            let action = if self.select_mode { ACT_PICK } else { ACT_OPEN_SESSION };
            doc_dashboard_session_row(doc, w, ses, lit, self.select_mode, picked, action, row.index as isize, row.depth, fold);
        }
        if self.loaded && self.sessions.is_empty() {
            doc.text(px(8), w - px(16), "No conversations here yet.", FontId::Footnote, t.muted, DT_LEFT | DT_WORDBREAK);
        }
        if !self.loaded {
            doc.loading(0, w, Some("Loading\u{2026}"));
        }
        doc.space(px(8));
    }

    fn action(&mut self, cx: &Cx, action: i32, arg: isize, _pt: POINT) {
        let pane = cx.pane();
        if sidebar_common_action(pane.as_ref(), action) {
            return;
        }
        let index = usize::try_from(arg).ok().filter(|&i| i < self.sessions.len());
        match action {
            ACT_BACK => {
                if let Some(p) = &pane {
                    p.pop();
                }
            }
            ACT_BOARD => app::show_detail(board_screen(&self.project)),
            ACT_NEW => app::show_detail(new_session_screen_new(Some(&self.project), &projects_list())),
            ACT_OPEN_SESSION => {
                let Some(i) = index else { return };
                // Ctrl-clicking a row turns ☑ Select on with that row ticked, as the dashboard does.
                // SAFETY: reads this thread's keyboard state.
                if unsafe { GetKeyState(i32::from(VK_CONTROL.0)) } < 0 {
                    self.select_mode = true;
                    let id = self.sessions[i].id().to_string();
                    self.toggle_pick(&id);
                    if let Some(p) = &pane {
                        p.footer_changed();
                    }
                    return;
                }
                app::show_detail(conversation_screen_new(&self.sessions[i]));
            }
            ACT_PICK => {
                if let Some(i) = index {
                    let id = self.sessions[i].id().to_string();
                    self.toggle_pick(&id);
                    if let Some(p) = &pane {
                        p.footer_changed();
                    }
                }
            }
            ACT_FOLD_SESSION => {
                if let Some(i) = index {
                    let id = self.sessions[i].id().to_string();
                    self.toggle_fold(cx, &id);
                    cx.relayout();
                    if let Some(p) = &pane {
                        p.footer_changed();
                    }
                }
            }
            _ => {}
        }
    }

    fn timer(&mut self, cx: &Cx, id: usize) {
        crate::trace!("sessions {} timer {id}", self.project.repo);
        if let Some(feed) = self.feed.as_ref().filter(|feed| feed.timer == id) {
            if !store::is_pending(&self.req) {
                let batch = feed.drain();
                // Keep the retry deadline if the feed ends or reports another change during backoff.
                if batch.end.is_some() {
                    self.feed = None;
                    if !self.poller.running {
                        self.start_polling(cx);
                    }
                } else if !self.poller.running && (batch.opened || batch.sessions_changed(Some(&self.project.repo))) {
                    self.load(cx);
                }
            }
            return;
        }
        if self.poller.fired(id) {
            self.load(cx);
        }
    }

    fn footer_height(&mut self, _cx: &Cx, width: i32) -> i32 {
        self.footer_height_at(width)
    }

    fn footer_paint(&mut self, cx: &Cx, cv: &mut Canvas, rc: &RECT) {
        self.paint_footer(cv, rc);
        if let Some(hwnd) = cx.hwnd() {
            self.footer.place(hwnd);
        }
    }

    fn footer_click(&mut self, cx: &Cx, pt: POINT) {
        self.click_footer(cx, pt);
    }

    fn footer_press(&mut self, cx: &Cx, pt: POINT) -> bool {
        player_press(cx.pane().as_ref(), &self.footer, pt)
    }

    fn footer_drag(&mut self, cx: &Cx, pt: POINT) {
        player_drag(cx.pane().as_ref(), &self.footer, pt);
    }

    fn footer_wheel(&mut self, cx: &Cx, pt: POINT, delta: i32) -> bool {
        player_wheel(cx.pane().as_ref(), &self.footer, pt, delta)
    }

    fn visible(&mut self, cx: &Cx, shown: bool) {
        crate::trace!("sessions {} visible={shown}", self.project.repo);
        if !shown {
            self.footer.hide();
        }
        if shown {
            self.show_saved(cx);
            self.follow(cx);
        } else {
            self.feed = None;
            self.poller.stop();
            self.req = None;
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

    fn key(&mut self, cx: &Cx, vk: u32, ctrl: bool, shift: bool) -> bool {
        if self.footer.key(vk, ctrl, shift) {
            return true;
        }
        if vk == u32::from(VK_ESCAPE.0) && self.select_mode {
            self.select_mode = false;
            self.clear_picks();
            if let Some(p) = cx.pane() {
                p.footer_changed();
            }
            return true;
        }
        false
    }

    fn refresh(&mut self, cx: &Cx) {
        self.req = None;
        self.load(cx);
    }

    fn activated(&mut self, cx: &Cx, active: bool) {
        if active && self.poller.running && self.feed.is_none() {
            self.start_polling(cx);
        }
    }

    fn connection_changed(&mut self, cx: &Cx, offline: bool) {
        self.feed = None;
        self.follow(cx);
        if !offline && self.feed.is_none() {
            self.load(cx);
        }
    }
}
