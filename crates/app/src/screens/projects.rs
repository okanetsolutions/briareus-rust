//! Port of app/screen_projects*.c, as far as the app shell needs it (TODO(screen): the rest): the sidebar's project
//! list, read with `projects`, and its footer.
//
// CONTRACT (app-foundation skeleton): `new` is fixed; the rest is the port's.
//
// TODO(screen): port the rest of screen_projects*.c:
// - screen_projects_toolbar.c: the strip above the list (＋ New session, WhatsApp, Mail, ◉ Status, 📊 Dashboard and
//   ⚑ Findings with their badges, pinned with `doc.pin`), the media player and volume slider in the foot
//   (TODO(port): app::media), the version's updates menu (TODO(port): app::updater), ☑ Select.
// - screen_projects_rows.c: the project row's session count and busy dot, the "All projects" back row, the
//   dashboard's session rows.
// - screen_projects.c: the `sessions` read behind the counts (session_cache), `screen_projects_recount`,
//   `projects_recount_findings`, ACT_NEW (the new session screen) and ACT_OPEN_PROJECT (the sessions screen).
// - screen_projects_sessions.c, screen_projects_bulk.c, screen_projects_cache.c: a project's conversations, select
//   mode and bulk close/delete, and the cache of each project's rows.

use super::{Cx, Screen, ScreenKind, ScreenRef};
use crate::app;
use crate::canvas::{Canvas, text_width};
use crate::common::Poller;
use crate::doc::Doc;
use crate::screens;
use crate::sidebar_footer_controls::{FOOT_SIGN_OUT_GLYPH, FooterRects};
use crate::store::{self, Request, Slot};
use crate::theme::{
    DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_RIGHT, DT_SINGLELINE, DT_VCENTER, DT_WORDBREAK, FontId, px, theme,
};
use briareus_core::json::Json;
use briareus_core::models::{Project, projects_json, projects_parse};
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::UI::Controls::DRAWITEMSTRUCT;

pub const KIND: ScreenKind = ScreenKind::Projects;

// The sidebar's own actions, the same on both sidebar screens (C screen_projects_internal.h).
pub const ACT_NEW: i32 = 900;
pub const ACT_FINDINGS: i32 = 901;
pub const ACT_SELECT: i32 = 902;
pub const ACT_SIGN_OUT: i32 = 903;
pub const ACT_DASHBOARD: i32 = 904;
pub const ACT_SETTINGS: i32 = 905;
pub const ACT_WHATSAPP: i32 = 906;
pub const ACT_MAIL: i32 = 907;
pub const ACT_STATUS: i32 = 908;
pub const ACT_SSH: i32 = 909;
/// A project row; the arg is its index.
pub const ACT_OPEN_PROJECT: i32 = 1000;

/// The list's poll.
pub const TIMER_POLL: usize = 1;
/// The foot's buttons, square.
const FOOT_BUTTON: i32 = 32;

/// The sidebar's root (C `ProjectsScreen`).
#[derive(Default)]
pub struct ProjectsScreen {
    pub projects: Vec<Project>,
    pub loaded: bool,
    pub error: Option<String>,
    req: Slot,
    poller: Poller,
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

/// The SSH approvals or the saved conversations changed: the sidebar's Findings and Status counts are taken again
/// (C `projects_recount_findings`). Scaffold for the home port; the projects port fills it in.
pub fn recount_findings() {}

/// SSH servers are offered where the token may list them (C `project_ssh_offered`).
fn ssh_offered() -> bool {
    store::supports("settings_ssh_servers")
}

fn sign_out() {
    let message = "The device token and the saved conversations are removed from this computer. Revoke the token itself in web Settings.";
    if !app::confirm("Sign out of this dashboard?", message, Some("Sign out"), true) {
        return;
    }
    store::forget();
}

/// The sidebar's own actions, the same on both sidebar screens; true when handled
/// (C `screen_projects_sidebar_common_action`). TODO(screen): ACT_MAIL, ACT_STATUS, ACT_DASHBOARD, ACT_WHATSAPP and
/// ACT_FINDINGS, with the strip that offers them.
pub fn sidebar_common_action(cx: &Cx, action: i32) -> bool {
    match action {
        ACT_SSH => {
            if ssh_offered() {
                app::show_detail(screens::open(ScreenKind::SshServers));
            }
            true
        }
        // Settings take the sidebar's place, as the dashboard's settings page has a sidebar of its own.
        ACT_SETTINGS => {
            if let Some(pane) = cx.pane() {
                pane.push(screens::open(ScreenKind::Settings));
            }
            true
        }
        ACT_SIGN_OUT => {
            sign_out();
            true
        }
        _ => false,
    }
}

/// The foot's height at a width: the buttons' row under a rule, with the version on a line of its own when narrow
/// (C `screen_projects_sidebar_footer_height`, without the player: TODO(port): app::media).
pub fn sidebar_footer_height(width: i32) -> i32 {
    (if width < px(250) { px(22) } else { 0 }) + px(6) + 1 + px(8) + px(FOOT_BUTTON) + px(8)
}

/// Paints the foot and records where its parts are (C `screen_projects_sidebar_footer_paint`, without the player).
pub fn sidebar_footer_paint(cv: &mut Canvas, rc: &RECT, out: &mut FooterRects, select_on: bool) {
    let t = theme();
    cv.fill_rect(rc, t.sidebar);
    let top = rc.top + px(6);
    cv.draw_line(rc.left + px(10), top, rc.right - px(10), top, t.line);
    let mut y = top + 1 + px(8);
    let h = px(FOOT_BUTTON);
    let stacked = rc.right - rc.left < px(250);
    if stacked {
        y += px(22);
    }
    let (left, right) = (rc.left + px(16), rc.right - px(10));
    // TODO(port): app::updater (`updater_label`: the waiting release's version in the accent).
    let (version, update) = (concat!("v", env!("CARGO_PKG_VERSION")), false);
    let sel = "\u{2611} Select";
    let sw = text_width(sel, FontId::Footnote);
    let vw = text_width(version, FontId::Caption2);
    let c = RECT { left: right - h, top: y, right, bottom: y + h };
    let g = RECT { left: c.left - px(6) - h, top: y, right: c.left - px(6), bottom: y + h };
    let ssh = if ssh_offered() { RECT { left: g.left - px(6) - h, top: y, right: g.left - px(6), bottom: y + h } } else { RECT::default() };
    let buttons_left = if ssh.right > ssh.left { ssh.left } else { g.left };
    let mut a = RECT { left, top: y, right: left + sw, bottom: y + h };
    // The version sits between ☑ Select and the buttons, and gives way when the sidebar is too narrow for it.
    let mid = (a.right + buttons_left) / 2;
    let mut v = RECT { left: mid - vw / 2, top: y, right: mid + vw / 2 + 1, bottom: y + h };
    cv.draw_text(sel, &mut a, FontId::Footnote, if select_on { t.ink } else { t.muted }, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
    out.version_rc = RECT::default();
    if stacked {
        v = RECT { left, top: y - px(22), right, bottom: y - px(2) };
    }
    if stacked || v.left > a.right + px(6) {
        cv.draw_text(version, &mut v, FontId::Caption2, if update { t.accent } else { t.tertiary }, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        out.version_rc = RECT { left: v.left - px(4), right: v.right + px(4), ..v };
    }
    let mut gear = g;
    cv.fill_round_rect(&g, px(7), t.raise, t.line);
    cv.draw_text("\u{2699}", &mut gear, FontId::Emoji, t.ink, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
    cv.fill_round_rect(&c, px(7), t.raise, t.line);
    cv.draw_glyph(FOOT_SIGN_OUT_GLYPH, &c, FontId::IconSmall, t.ink);
    out.select_rc = RECT { left: a.left - px(4), right: a.right + px(4), ..a };
    out.ssh_rc = ssh;
    out.settings_rc = g;
    out.signout_rc = c;
}

/// A project in the list: its name, and a chevron (C `screen_projects_doc_project_row`, without the session count and
/// busy dot: TODO(screen)).
fn doc_project_row(doc: &mut Doc, w: i32, title: &str, selected: bool, h: i32, action: i32, arg: isize) {
    let name = title.to_string();
    let paint = move |doc: &Doc, item: &crate::doc::Item, cv: &mut Canvas, rc: &RECT| {
        let t = theme();
        if doc.item_hovered(item) || selected {
            cv.fill_round_rect(rc, px(8), t.raise, t.raise);
        }
        let mut right = rc.right - px(8);
        let mut chevron = RECT { left: right - px(6), right, ..*rc };
        cv.draw_text("\u{203A}", &mut chevron, FontId::Caption2, t.muted, DT_RIGHT | DT_VCENTER | DT_SINGLELINE);
        right -= px(6) + px(8);
        let mut tr = RECT { left: rc.left + px(10), right, ..*rc };
        cv.draw_text(&name, &mut tr, FontId::Subheadline, t.ink, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
    };
    let i = doc.custom(0, w, h, Box::new(paint), action, arg);
    if let Some(item) = doc.item_mut(i) {
        // What find, copy and tests see.
        item.text = Some(title.to_string());
        item.hand = true;
    }
}

impl ProjectsScreen {
    fn show(&mut self, value: &Json) {
        let Some(items) = projects_parse(value) else { return };
        self.projects = items;
        self.loaded = true;
    }

    fn done(&mut self, cx: &Cx, req: Request) {
        let retry_after = req.error.as_ref().map_or(-1.0, |e| e.retry_after);
        if req.ok {
            if let Some(result) = &req.result {
                self.show(result);
            }
            self.error = None;
            if let Some(cache) = store::with_store(|s| s.cache.clone()) {
                cache.store(&projects_json(&self.projects), "projects");
            }
            // TODO(screen): every project's conversations (`sessions`), for the counts and the dots.
        } else {
            store::request_error_into(&mut self.error, &req);
            self.loaded = true;
        }
        self.poller.finished(!req.ok, retry_after);
        cx.relayout();
    }

    fn load(&mut self, cx: &Cx) {
        // Until the server answers, the list saved last time.
        if !self.loaded
            && let Some(saved) = store::with_store(|s| s.cache.clone()).and_then(|c| c.value("projects"))
        {
            self.show(&saved);
            cx.relayout();
        }
        if store::is_pending(&self.req) {
            return;
        }
        let done = cx.deliver(|s: &mut ProjectsScreen, cx: &Cx, req: Request| s.done(cx, req));
        self.req = Some(store::call("projects", Json::object(), 0, done));
    }
}

impl Screen for ProjectsScreen {
    fn destroy(&mut self, _cx: &Cx) {
        self.req = None;
        self.poller.stop();
        self.footer.destroy();
    }

    fn layout(&mut self, cx: &Cx, doc: &mut Doc) {
        let _ = cx;
        let t = theme();
        let w = doc.width;
        // TODO(screen): the strip (`screen_projects_sidebar_top`) goes first, pinned.
        doc.space(px(10));
        if !store::can_manage() {
            doc.text(px(8), w - px(16), "\u{1F512} Read-only access", FontId::Caption, t.muted, DT_SINGLELINE | DT_END_ELLIPSIS);
            doc.space(px(8));
        }
        if let Some(error) = &self.error {
            doc.notice(px(8), w - px(16), error);
            doc.space(px(8));
        }
        for (i, p) in self.projects.iter().enumerate() {
            doc_project_row(doc, w, p.title(), false, px(39), ACT_OPEN_PROJECT, i as isize);
        }
        if self.loaded && self.projects.is_empty() && self.error.is_none() {
            let empty = "No projects yet. Add one in Settings \u{2192} Projects on the web dashboard.";
            doc.text(px(8), w - px(16), empty, FontId::Footnote, t.muted, DT_WORDBREAK);
        }
        if !self.loaded {
            doc.loading(0, w, Some("Loading projects\u{2026}"));
        }
        doc.space(px(8));
    }

    fn action(&mut self, cx: &Cx, action: i32, arg: isize, _pt: POINT) {
        if sidebar_common_action(cx, action) {
            return;
        }
        // TODO(screen): ACT_OPEN_PROJECT pushes the project's sessions screen (`sessions_screen_new`).
        let _ = (action == ACT_OPEN_PROJECT, arg);
    }

    fn timer(&mut self, cx: &Cx, id: usize) {
        if self.poller.fired(id) {
            self.load(cx);
        }
    }

    fn footer_height(&mut self, _cx: &Cx, width: i32) -> i32 {
        sidebar_footer_height(width)
    }

    fn footer_paint(&mut self, cx: &Cx, cv: &mut Canvas, rc: &RECT) {
        sidebar_footer_paint(cv, rc, &mut self.footer, false);
        if let Some(hwnd) = cx.hwnd() {
            self.footer.place(hwnd);
        }
    }

    fn footer_click(&mut self, cx: &Cx, pt: POINT) {
        let inside = |r: &RECT| pt.x >= r.left && pt.x < r.right && pt.y >= r.top && pt.y < r.bottom;
        // TODO(port): app::updater (`updater_menu` on the version) and app::media (the player's buttons).
        for (rc, action) in [(self.footer.ssh_rc, ACT_SSH), (self.footer.settings_rc, ACT_SETTINGS), (self.footer.signout_rc, ACT_SIGN_OUT)] {
            if inside(&rc) {
                sidebar_common_action(cx, action);
            }
        }
    }

    fn visible(&mut self, cx: &Cx, shown: bool) {
        if !shown {
            self.footer.hide();
        }
        if shown {
            if let Some(pane) = cx.pane() {
                self.poller.start(&pane, TIMER_POLL, 30000);
            }
        } else {
            self.poller.stop();
            self.req = None;
        }
    }

    fn command(&mut self, cx: &Cx, id: i32, code: i32, control: HWND) {
        if let Some(action) = FooterRects::command(id, code, control) {
            sidebar_common_action(cx, action);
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
        self.load(cx);
    }

    fn activated(&mut self, cx: &Cx, active: bool) {
        if active {
            self.visible(cx, true);
        }
    }
}
