//! A project's SSH sessions tab (port of app/project_ssh.c, with project_ssh_view.c and project_ssh_internal.h, and
//! the two parts the C kept beside the SSH servers page that work on this tab's state: ssh_servers_scope.c as
//! `scope.rs` and ssh_servers_list.c as `list.rs`).
//!
//! Beside its pull requests and issues: the SSH servers registered for the project in Settings down the left, and its
//! open sessions as tabs over a terminal on the right. A click on a server opens an SSH session to it (or returns to
//! the open one). Sessions run this PC's OpenSSH client (terminal.rs) straight to the server, so its keys, agent and
//! ~/.ssh/config apply, and they stay open while other screens are shown. With no repository (`new(None, ..)`) the
//! tab is the global SSH servers page's: every server, foldered by project, and every session.
//!
//! A component, not a screen: its host screen owns a [`ProjectSsh`] and forwards `layout`, `header`, `place`,
//! `action`, `refresh` and the tab being chosen (`load`) to it, each with the host's own `Cx`. The host gives
//! [`ProjectSsh::new`] a `locate` that finds the tab again inside the host screen (the C `Screen *host`), so the
//! request's completion comes back to it while the host lives. The tab uses [`PROJECT_SSH_ACTIONS`] action numbers from
//! `action_base` up.

pub(crate) mod internal;
mod list;
mod scope;
mod view;

pub use scope::{servers_ssh_scope_changed, servers_ssh_sessions_reset};
pub(crate) use scope::project_ssh_scope;

use crate::app;
use crate::screens::{Cx, Screen, WeakScreen};
use crate::store::{self, Request, Slot};
use crate::terminal::{self as term, ListenerId, TermId, TermTarget};
use briareus_core::api::ApiClient;
use briareus_core::json::Json;
use briareus_core::ssh_servers::{ssh_server_folder_toggle, ssh_server_folders, ssh_server_key, ssh_server_name};
use briareus_core::ssh_settings::ssh_secrets_scrub;
use internal::*;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::Gdi::IntersectRect;
use windows::Win32::UI::WindowsAndMessaging::{GetClientRect, GetParent, SetParent};

/// The tab's action numbers, from its `action_base` up (C `PROJECT_SSH_ACTIONS`).
pub const PROJECT_SSH_ACTIONS: i32 = 8;

/// How the tab finds itself inside its host screen.
pub type Locate = Rc<dyn Fn(&mut dyn Screen) -> Option<&mut ProjectSsh>>;

/// A project's SSH sessions tab (C `ProjectSsh`).
pub struct ProjectSsh {
    pub(crate) repo: String,
    pub(crate) global: bool,
    /// The connection and scope the lists were read for.
    pub(crate) account: Option<Arc<ApiClient>>,
    pub(crate) scope: String,
    pub(crate) folded: Json,
    pub(crate) locate: Locate,
    pub(crate) base: i32,
    /// The project's SshServer rows.
    pub(crate) rows: Json,
    pub(crate) loaded: bool,
    pub(crate) loading: bool,
    pub(crate) error: Option<String>,
    pub(crate) req: Slot,
    pub(crate) resources: Option<Json>,
    pub(crate) resource_error: Option<String>,
    /// Server IDs behind the history buttons in the last layout, even if a poll has just replaced the rows.
    pub(crate) history_ids: Vec<f64>,
    req_resources: Slot,
    /// The terminal's area, in content coordinates.
    pub(crate) term_rc: RECT,
    /// The session last given the keyboard.
    pub(crate) focused: Option<TermId>,
    /// The host, once one of its callbacks reached the tab.
    pub(crate) host: Option<WeakScreen>,
    listener: Option<ListenerId>,
    pub(crate) instance: usize,
}

/// A live tab, for the scope and server changes (C `g_instances`).
pub(crate) struct Instance {
    pub id: usize,
    pub host: WeakScreen,
    pub locate: Locate,
}

thread_local! {
    pub(crate) static INSTANCES: RefCell<Vec<Instance>> = const { RefCell::new(Vec::new()) };
    static NEXT_INSTANCE: std::cell::Cell<usize> = const { std::cell::Cell::new(1) };
}

/// Runs `f` on the tab `instance` inside its host, now or once the host's running callback returns.
pub(crate) fn call_instance(instance: usize, f: impl FnOnce(&mut ProjectSsh, &Cx) + 'static) {
    let found = INSTANCES.with(|i| i.borrow().iter().find(|x| x.id == instance).map(|x| (x.host.clone(), x.locate.clone())));
    let Some((host, locate)) = found else { return };
    let Some(screen) = host.upgrade() else { return };
    screen.call(move |s, cx| {
        if let Some(p) = locate(s) {
            f(p, cx);
        }
    });
}

pub(crate) fn instance_ids() -> Vec<usize> {
    INSTANCES.with(|i| i.borrow().iter().map(|x| x.id).collect())
}

/// Whether this token may use the tab (C `project_ssh_offered`).
pub fn offered() -> bool {
    store::supports("settings_ssh_servers")
}

/// C `project_ssh_server_port`.
pub fn server_port(row: &Json) -> i32 {
    let port = row.get("port").int_or(22);
    if port > 0 { port } else { 22 }
}

/// The project's open sessions (C `project_ssh_session_count`).
pub fn session_count(repo: &str) -> usize {
    (0..term::count()).filter_map(term::at).filter(|&t| term::group(t) == repo).count()
}

/// The SSH servers changed in Settings: every tab that read them reads them again, and the SFTP tabs too
/// (C `servers_ssh_changed`).
pub fn servers_ssh_changed() {
    for id in instance_ids() {
        call_instance(id, |p, cx| {
            if p.loaded || store::is_pending(&p.req) {
                p.refresh(cx);
            }
        });
    }
    crate::project::sftp::servers_sftp_changed();
}

/// C `project_ssh_relayout`: the host laid out again, its header redrawn.
pub(crate) fn relayout(cx: &Cx) {
    cx.relayout();
    cx.header_changed();
}

fn current_client() -> Option<Arc<ApiClient>> {
    store::with_store(|s| s.client.clone())
}

fn same_client(a: &Option<Arc<ApiClient>>, b: &Option<Arc<ApiClient>>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => Arc::ptr_eq(a, b),
        (None, None) => true,
        _ => false,
    }
}

impl ProjectSsh {
    /// C `project_ssh_new`: the tab of `repo` (the global page's for `None`), found in its host by `locate`, its
    /// actions from `action_base` up.
    pub fn new(repo: Option<&str>, locate: impl Fn(&mut dyn Screen) -> Option<&mut ProjectSsh> + 'static, action_base: i32) -> ProjectSsh {
        servers_ssh_scope_changed();
        let instance = NEXT_INSTANCE.with(|n| {
            let id = n.get();
            n.set(id + 1);
            id
        });
        ProjectSsh {
            repo: repo.unwrap_or("").to_string(),
            global: repo.is_none(),
            account: current_client(),
            scope: scope::project_ssh_scope(),
            folded: Json::object(),
            locate: Rc::new(locate),
            base: action_base,
            rows: Json::array(),
            loaded: false,
            loading: false,
            error: None,
            req: None,
            resources: None,
            resource_error: None,
            history_ids: Vec::new(),
            req_resources: None,
            term_rc: RECT::default(),
            focused: None,
            host: None,
            listener: None,
            instance,
        }
    }

    /// The first callback from the host: the tab joins the registry and hears of the sessions changing.
    pub(crate) fn attach(&mut self, cx: &Cx) {
        if self.host.is_some() {
            return;
        }
        let weak = cx.screen().downgrade();
        self.host = Some(weak.clone());
        INSTANCES.with(|i| i.borrow_mut().push(Instance { id: self.instance, host: weak.clone(), locate: self.locate.clone() }));
        self.listener = Some(term::add_listener(move || {
            if let Some(pane) = weak.upgrade().and_then(|s| s.pane()) {
                pane.relayout();
                pane.header_changed();
            }
        }));
    }

    /// A completion that comes back to this tab inside its host, skipped once the host is gone.
    fn deliver<V: 'static>(&self, cx: &Cx, f: impl FnOnce(&mut ProjectSsh, &Cx, V) + 'static) -> impl FnOnce(V) + 'static {
        let weak = cx.screen().downgrade();
        let locate = self.locate.clone();
        move |value: V| {
            if let Some(screen) = weak.upgrade() {
                screen.call(move |s, cx| {
                    if cx.screen().is_live()
                        && let Some(p) = locate(s)
                    {
                        f(p, cx, value);
                    }
                });
            }
        }
    }

    /// Whether the lists are the current connection's and scope's (C `project_ssh_current`).
    pub fn current(&self) -> bool {
        store::connected() && same_client(&self.account, &current_client()) && self.scope == scope::project_ssh_scope()
    }

    /// The scope changed under this tab: everything it read goes (part of C `servers_ssh_scope_changed`).
    pub(crate) fn reset_if_stale(&mut self, cx: Option<&Cx>) {
        if self.current() {
            return;
        }
        self.req = None;
        self.req_resources = None;
        self.resources = None;
        self.resource_error = None;
        self.history_ids.clear();
        self.rows = Json::array();
        self.folded = Json::object();
        self.error = None;
        self.loaded = false;
        self.loading = false;
        self.focused = None;
        self.account = current_client();
        self.scope = scope::project_ssh_scope();
        if let Some(cx) = cx {
            relayout(cx);
        }
    }

    /// The scope check every entry point starts with: this tab at once, the others as their hosts allow.
    fn check_scope(&mut self, cx: &Cx) {
        scope::servers_ssh_sessions_check();
        self.reset_if_stale(Some(cx));
        servers_ssh_scope_changed();
    }

    /// The project's session on show: the active one when it is the project's, else its first
    /// (C `project_ssh_shown_term`).
    pub fn shown_term(&self) -> Option<TermId> {
        if let Some(active) = term::active()
            && (self.global || term::group(active) == self.repo)
        {
            return Some(active);
        }
        (0..term::count()).filter_map(term::at).find(|&t| self.global || term::group(t) == self.repo)
    }

    /// The SshServer rows on show.
    pub fn rows(&self) -> &Json {
        &self.rows
    }
    /// Why the servers could not be read.
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }
    /// The terminal's area as last laid out, in content coordinates.
    pub fn term_rect(&self) -> RECT {
        self.term_rc
    }

    // MARK: - Loading

    fn rows_done(&mut self, cx: &Cx, req: Request) {
        if !self.current() {
            return;
        }
        self.loaded = true;
        self.loading = false;
        let servers = req.result.as_ref().map(|r| r.get("servers")).filter(|s| s.is_array());
        if !req.ok {
            store::request_error_into(&mut self.error, &req);
        } else if let Some(all) = servers {
            self.error = None;
            let mut rows = Json::array();
            for row in all.items() {
                if self.global || row.get("repo").str() == Some(self.repo.as_str()) {
                    let mut row = row.clone();
                    ssh_secrets_scrub(&mut row);
                    rows.push(row);
                }
            }
            self.rows = rows;
        } else {
            self.error = Some(req.error_or_unexpected());
        }
        relayout(cx);
    }

    /// Reads the servers unless they were read (C `project_ssh_load`); what the host calls when the tab is chosen.
    pub fn load(&mut self, cx: &Cx) {
        self.attach(cx);
        self.check_scope(cx);
        if self.resources.is_none() && self.resource_error.is_none() {
            self.load_resources(cx);
        }
        if !self.current() || self.loaded || store::is_pending(&self.req) {
            return;
        }
        if !offered() {
            self.loaded = true;
            return;
        }
        self.loading = true;
        let done = self.deliver(cx, |p: &mut ProjectSsh, cx: &Cx, req: Request| p.rows_done(cx, req));
        self.req = Some(store::call("settings_ssh_servers", Json::object(), 0, done));
    }

    /// F5 or the refresh button: the servers again (C `project_ssh_refresh`).
    pub fn refresh(&mut self, cx: &Cx) {
        self.req = None;
        self.loaded = false;
        self.load(cx);
        self.load_resources(cx);
    }

    pub(crate) fn load_resources(&mut self, cx: &Cx) {
        if !self.global || !self.current() || !store::supports("ssh_servers") || store::is_pending(&self.req_resources) {
            return;
        }
        let done = self.deliver(cx, |p, cx, req: Request| {
            p.req_resources = None;
            if !p.current() || !store::supports("ssh_servers") {
                return;
            }
            let servers = req.result.as_ref().map(|r| r.get("servers")).filter(|s| s.is_array());
            if let Some(servers) = servers.filter(|_| req.ok) {
                p.resources = Some(servers.clone());
                p.resource_error = None;
            } else {
                p.resource_error = Some(req.error_or_unexpected());
            }
            relayout(cx);
        });
        self.req_resources = Some(store::call("ssh_servers", Json::object(), 0, done));
    }

    // MARK: - Connecting

    /// Opens a session to the server in `row`, or returns to its open one (C `project_ssh_connect_row`).
    pub fn connect_row(&mut self, cx: &Cx, row: &Json) {
        if !self.current() || !offered() || !row.is_object() {
            return;
        }
        let Some(pane) = cx.pane() else { return };
        let (key, name) = (ssh_server_key(row), ssh_server_name(row));
        if let Some(open) = term::find(&key) {
            term::set_active(Some(open));
        } else {
            scope::servers_ssh_sessions_bind();
            let target = TermTarget {
                key,
                group: if self.global { row.get("repo").str_or("").to_string() } else { self.repo.clone() },
                label: name.clone(),
                user: row.get("username").str_or("").to_string(),
                host: row.get("host").str_or("").to_string(),
                port: server_port(row),
            };
            if let Err(error) = term::open(pane.hwnd(), &target) {
                let error = if error.is_empty() { "The session could not start.".to_string() } else { error };
                app::alert(&format!("Could not connect to {name}"), &error);
            }
        }
        relayout(cx);
    }

    fn close_term(t: Option<TermId>) {
        let Some(t) = t else { return };
        if term::running(t) {
            let title = format!("Disconnect from {}?", term::label(t));
            if !app::confirm(&title, "The session ends and anything running in it on the server is stopped with it.", Some("Disconnect"), true) {
                return;
            }
        }
        term::close(t);
    }

    /// Shows the session on show over the terminal's area and hides this pane's others (C `project_ssh_place`).
    /// `shown` is false while another tab or screen covers the tab.
    pub fn place(&mut self, cx: &Cx, content: Option<&RECT>, scroll_y: i32, shown: bool) {
        self.attach(cx);
        let active = if shown { self.shown_term() } else { None };
        let pane = cx.pane();
        let mine = pane.as_ref().map(|p| p.hwnd());
        let mut r = RECT::default();
        let mut on = active.is_some() && content.is_some() && pane.is_some() && !rect_empty(&self.term_rc);
        if on && let (Some(content), Some(pane)) = (content, &pane) {
            let mut rc = RECT::default();
            // SAFETY: a plain query of the host's pane window.
            unsafe {
                let _ = GetClientRect(pane.hwnd(), &mut rc);
            }
            let m = (rc.right - rc.left - pane.content_width()) / 2;
            r = RECT {
                left: content.left + m + self.term_rc.left,
                top: content.top + self.term_rc.top - scroll_y,
                right: content.left + m + self.term_rc.right,
                bottom: content.top + self.term_rc.bottom - scroll_y,
            };
            let mut visible = RECT::default();
            // SAFETY: plain rectangle arithmetic.
            if unsafe { IntersectRect(&mut visible, &r, content) }.as_bool() {
                r = visible;
            } else {
                on = false;
            }
        }
        // Only the session on show is up; the others in this pane wait, hidden. A session in another view's pane is that
        // view's to place: hiding it would take its keyboard too.
        for t in (0..term::count()).filter_map(term::at) {
            let hwnd = term::hwnd(t);
            if Some(t) == active && on {
                // SAFETY: reparenting the session's window under this pane's.
                unsafe {
                    let _ = SetParent(hwnd, mine);
                }
                term::cycle_all(t, self.global);
                term::place(t, Some(&r), true);
            } else if mine.is_some() && parent_of(hwnd) == mine {
                term::place(t, None, false);
            }
        }
        if !on {
            self.focused = None;
            return;
        }
        // A session just opened or switched to takes the keyboard.
        if self.focused != active {
            self.focused = active;
            if let Some(t) = active {
                term::focus(t);
            }
        }
    }

    // MARK: - Actions

    /// One of the tab's actions; false when it is not the tab's (C `project_ssh_action`).
    pub fn action(&mut self, cx: &Cx, action: i32, arg: isize, _pt: POINT) -> bool {
        self.attach(cx);
        self.check_scope(cx);
        if !self.current() || !(offered() || (self.global && store::supports("ssh_servers"))) {
            return false;
        }
        if action < self.base || action >= self.base + PROJECT_SSH_ACTIONS {
            return false;
        }
        let by_index = |arg: isize| if arg >= 0 { term::at(arg as usize) } else { None };
        match action - self.base {
            A_FOLDER => {
                let projects = crate::screens::projects::projects_list();
                let folders = ssh_server_folders(self.global_rows(), &projects, Some(""));
                if arg >= 0
                    && let Some(repo) = folders.at(arg as usize).get("repo").str()
                {
                    ssh_server_folder_toggle(&mut self.folded, repo, Some(""));
                }
                relayout(cx);
                return true;
            }
            A_SERVER => {
                let row = if arg >= 0 { self.rows.at(arg as usize).clone() } else { Json::Null };
                self.connect_row(cx, &row);
            }
            A_HISTORY if self.global && store::supports("ssh_resources") => {
                if let Ok(i) = usize::try_from(arg)
                    && let Some(&id) = self.history_ids.get(i)
                    && let Some(row) = self.resource_row(id)
                {
                    app::push_from(cx.screen(), crate::screens::ssh_servers::history(row));
                }
                return true;
            }
            A_TAB => term::set_active(by_index(arg)),
            A_TAB_CLOSE => Self::close_term(by_index(arg)),
            A_CLOSE => Self::close_term(self.shown_term()),
            A_RECONNECT => {
                if let Some(t) = self.shown_term()
                    && let Err(error) = term::reconnect(t)
                {
                    let error = if error.is_empty() { "The session could not start.".to_string() } else { error };
                    app::alert("Could not reconnect", &error);
                }
            }
            _ => {}
        }
        // A dialog runs the message loop, where a sign-out can free the page.
        if !cx.screen().is_live() {
            return true;
        }
        // The click gave the pane the keyboard; the session on show takes it back even when nothing changed, as on its
        // own tab or server or a cancelled Close.
        self.focused = None;
        relayout(cx);
        true
    }

    /// The host goes (C `project_ssh_free`): the sessions go on; their windows wait, hidden, for the tab to come back.
    pub fn destroy(&mut self, cx: &Cx) {
        if let Some(mine) = cx.pane().map(|p| p.hwnd()) {
            for t in (0..term::count()).filter_map(term::at) {
                if parent_of(term::hwnd(t)) == Some(mine) {
                    term::place(t, None, false);
                }
            }
        }
        self.release();
    }

    fn release(&mut self) {
        let instance = self.instance;
        let _ = INSTANCES.try_with(|i| i.borrow_mut().retain(|x| x.id != instance));
        if let Some(l) = self.listener.take() {
            term::remove_listener(l);
        }
        self.req = None;
        self.req_resources = None;
    }
}

impl Drop for ProjectSsh {
    fn drop(&mut self) {
        self.release();
    }
}

fn rect_empty(rc: &RECT) -> bool {
    rc.right <= rc.left || rc.bottom <= rc.top
}

fn parent_of(hwnd: HWND) -> Option<HWND> {
    // SAFETY: a plain query; a stale handle has no parent.
    unsafe { GetParent(hwnd) }.ok()
}
