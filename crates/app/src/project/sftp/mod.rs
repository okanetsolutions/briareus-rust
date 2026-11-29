//! A project's SFTP sessions tab (port of app/project_sftp.c, with project_sftp_connections.c, _files.c, _tree.c,
//! _upload.c and project_sftp_internal.h as the submodules): the project's SSH servers down the left, its open SFTP
//! sessions (sftp_session.rs) as tabs over the server's file tree on the right.
//!
//! A component, not a screen: its host screen owns a [`ProjectSftp`] and forwards `layout`, `header`, `place`,
//! `action`, `context`, `refresh` and the tab being chosen (`load`) to it, each with the host's own `Cx`. The host
//! gives [`ProjectSftp::new`] a `locate` that finds the tab again inside the host screen (the C `Screen *host`), so
//! the request's completion and dropped files come back to it while the host lives. The tab uses
//! [`PROJECT_SFTP_ACTIONS`] action numbers from `action_base` up.

mod connections;
mod files;
pub(crate) mod internal;
mod tree;
pub(crate) mod upload;

use crate::app;
use crate::screens::{Cx, HeaderButton, HeaderInfo, Screen, WeakScreen};
use crate::sftp_session::{self as sftp, ListenerId, SessionId, SftpState};
use crate::store::{self, Request, Slot};
use crate::terminal::TermTarget;
use briareus_core::json::Json;
use briareus_core::sftp::sftp_parent;
use briareus_core::ssh_servers::ssh_server_name;
use internal::*;
use std::cell::RefCell;
use std::rc::Rc;
use windows::Win32::Foundation::{HWND, RECT};

/// The tab's action numbers, from its `action_base` up (C `PROJECT_SFTP_ACTIONS`).
pub const PROJECT_SFTP_ACTIONS: i32 = 16;

/// How the tab finds itself inside its host screen.
pub type Locate = Rc<dyn Fn(&mut dyn Screen) -> Option<&mut ProjectSftp>>;

/// A project's SFTP sessions tab (C `ProjectSftp`).
pub struct ProjectSftp {
    pub(crate) repo: String,
    pub(crate) locate: Locate,
    pub(crate) base: i32,
    /// The project's SshServer rows.
    pub(crate) rows: Vec<Json>,
    pub(crate) loaded: bool,
    pub(crate) loading: bool,
    pub(crate) error: Option<String>,
    pub(crate) req: Slot,
    /// The tree's rows as last laid out, in content coordinates.
    pub(crate) laid: Vec<LaidRow>,
    /// The pane window that takes files dropped from Explorer, while it does.
    pub(crate) dropping: Option<HWND>,
    pub(crate) last_click: Option<String>,
    pub(crate) last_click_at: u32,
    /// The host, once one of its callbacks reached the tab.
    pub(crate) host: Option<WeakScreen>,
    listener: Option<ListenerId>,
    pub(crate) instance: usize,
}

/// A live tab, for `servers_sftp_changed` and dropped files (C `g_instances`).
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
pub(crate) fn call_instance(instance: usize, f: impl FnOnce(&mut ProjectSftp, &Cx) + 'static) {
    let found = INSTANCES.with(|i| i.borrow().iter().find(|x| x.id == instance).map(|x| (x.host.clone(), x.locate.clone())));
    let Some((host, locate)) = found else { return };
    let Some(screen) = host.upgrade() else { return };
    screen.call(move |s, cx| {
        if let Some(p) = locate(s) {
            f(p, cx);
        }
    });
}

/// Whether this token may use the tab (C `project_sftp_offered`).
pub fn offered() -> bool {
    store::supports("settings_ssh_servers")
}

/// The registry key of a server's SFTP sessions (C `project_sftp_server_key`).
pub fn server_key(row: &Json) -> String {
    match row.get("id").num() {
        Some(id) if id.is_finite() => format!("sftp:{id:.0}"),
        _ => format!("sftp:{}", row.get("host").str_or("")),
    }
}

/// C `project_sftp_server_name`.
pub fn server_name(row: &Json) -> String {
    ssh_server_name(row)
}

/// C `project_sftp_server_port`.
pub fn server_port(row: &Json) -> i32 {
    let port = row.get("port").int_or(22);
    if port > 0 { port } else { 22 }
}

/// The project's open sessions (C `project_sftp_session_count`).
pub fn session_count(repo: &str) -> usize {
    (0..sftp::count()).filter_map(sftp::at).filter(|&id| sftp::group(id) == repo).count()
}

/// The project's session on show: the active one when it is the project's, else its first
/// (C `project_sftp_shown_session`).
pub fn shown_session(repo: &str) -> Option<SessionId> {
    if let Some(active) = sftp::active()
        && sftp::group(active) == repo
    {
        return Some(active);
    }
    (0..sftp::count()).filter_map(sftp::at).find(|&id| sftp::group(id) == repo)
}

/// C `project_sftp_relayout`: the host laid out again, its header redrawn.
pub(crate) fn relayout(cx: &Cx) {
    cx.relayout();
    cx.header_changed();
}

/// The SSH servers changed in Settings: every tab that read them reads them again (C `servers_sftp_changed`).
pub fn servers_sftp_changed() {
    let ids: Vec<usize> = INSTANCES.with(|i| i.borrow().iter().map(|x| x.id).collect());
    for id in ids {
        call_instance(id, |p, cx| {
            if p.loaded || store::is_pending(&p.req) {
                p.refresh(cx);
            }
        });
    }
}

impl ProjectSftp {
    /// C `project_sftp_new`: the tab of `repo`, found in its host by `locate`, its actions from `action_base` up.
    pub fn new(repo: &str, locate: impl Fn(&mut dyn Screen) -> Option<&mut ProjectSftp> + 'static, action_base: i32) -> ProjectSftp {
        let instance = NEXT_INSTANCE.with(|n| {
            let id = n.get();
            n.set(id + 1);
            id
        });
        ProjectSftp {
            repo: repo.to_string(),
            locate: Rc::new(locate),
            base: action_base,
            rows: Vec::new(),
            loaded: false,
            loading: false,
            error: None,
            req: None,
            laid: Vec::new(),
            dropping: None,
            last_click: None,
            last_click_at: 0,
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
        self.listener = Some(sftp::add_listener(move || {
            if let Some(pane) = weak.upgrade().and_then(|s| s.pane()) {
                pane.relayout();
                pane.header_changed();
            }
        }));
    }

    /// A completion that comes back to this tab inside its host, skipped once the host is gone.
    pub(crate) fn deliver<V: 'static>(&self, cx: &Cx, f: impl FnOnce(&mut ProjectSftp, &Cx, V) + 'static) -> impl FnOnce(V) + 'static {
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

    /// The window dialogs open over (C `project_sftp_owner`).
    pub(crate) fn owner(cx: &Cx) -> HWND {
        cx.hwnd().unwrap_or_default()
    }

    /// The project's session on show.
    pub fn shown(&self) -> Option<SessionId> {
        shown_session(&self.repo)
    }

    // MARK: - Loading

    fn rows_done(&mut self, cx: &Cx, req: Request) {
        self.loaded = true;
        self.loading = false;
        if !req.ok {
            store::request_error_into(&mut self.error, &req);
        } else {
            self.error = None;
            let repo = self.repo.clone();
            self.rows = req
                .result
                .as_ref()
                .map(|r| r.get("servers").items().iter().filter(|row| row.get("repo").str() == Some(repo.as_str())).cloned().collect())
                .unwrap_or_default();
        }
        relayout(cx);
    }

    /// Reads the project's servers unless they were read (C `project_sftp_load`); what the host calls when the tab
    /// is chosen.
    pub fn load(&mut self, cx: &Cx) {
        self.attach(cx);
        if self.loaded || store::is_pending(&self.req) {
            return;
        }
        if !offered() {
            self.loaded = true;
            return;
        }
        self.loading = true;
        let done = self.deliver(cx, |p: &mut ProjectSftp, cx: &Cx, req: Request| p.rows_done(cx, req));
        self.req = Some(store::call("settings_ssh_servers", Json::object(), 0, done));
    }

    /// F5 or ⟳: the servers again, and the folder on show (C `project_sftp_refresh`).
    pub fn refresh(&mut self, cx: &Cx) {
        self.req = None;
        self.loaded = false;
        self.load(cx);
        // ⟳ also reads the folder on show again.
        let Some(s) = self.shown() else { return };
        if sftp::state(s) != SftpState::Ready {
            return;
        }
        let sel = sftp::selected(s);
        let dir = match sftp::node(s, sel.as_deref()) {
            Some(n) if n.dir || n.link => Some(n.path),
            _ => sel.as_deref().and_then(sftp_parent),
        };
        if let Some(dir) = dir {
            sftp::list(s, &dir);
        }
    }

    // MARK: - Connecting

    /// Opens a session to the server in row `index`, or returns to its open one (C `project_sftp_connect_row`).
    pub(crate) fn connect_row(&mut self, cx: &Cx, index: usize) {
        let Some(row) = self.rows.get(index).filter(|r| r.is_object()).cloned() else { return };
        let (key, name) = (server_key(&row), server_name(&row));
        if let Some(open) = sftp::find(&key) {
            sftp::set_active(Some(open));
        } else {
            let target = TermTarget {
                key,
                group: self.repo.clone(),
                label: name.clone(),
                user: row.get("username").str_or("").to_string(),
                host: row.get("host").str_or("").to_string(),
                port: server_port(&row),
            };
            if let Err(error) = sftp::open(&target) {
                let error = if error.is_empty() { "The session could not start.".to_string() } else { error };
                app::alert(&format!("Could not connect to {name}"), &error);
            }
        }
        relayout(cx);
    }

    /// Closes a session, asking first while a transfer runs (C `project_sftp_close_session`).
    pub(crate) fn close_session(s: Option<SessionId>) {
        let Some(s) = s else { return };
        if sftp::state(s) != SftpState::Closed && sftp::busy(s).is_some() {
            let title = format!("Disconnect from {}?", sftp::label(s));
            let message = "A transfer is still running; disconnecting stops it, and the transfers waiting behind it are dropped.";
            if !app::confirm(&title, message, Some("Disconnect"), true) {
                return;
            }
        }
        sftp::close(s);
    }

    /// The shown session's subtitle and buttons, added to the host's (C `project_sftp_header`).
    pub fn header(&mut self, cx: &Cx, info: &mut HeaderInfo) {
        self.attach(cx);
        let Some(s) = self.shown() else { return };
        let state = sftp::state(s);
        let where_ = sftp::selected(s);
        let word = match state {
            SftpState::Ready => "connected",
            SftpState::Connecting => "connecting",
            SftpState::Closed => "closed",
        };
        info.subtitle = format!("SFTP {} \u{00B7} {word}{}", sftp::target(s), where_.as_deref().map(|w| format!(" \u{00B7} {w}")).unwrap_or_default());
        info.status = if state == SftpState::Closed { "closed" } else { "idle" }.to_string();
        let ready = state == SftpState::Ready;
        let sel = sftp::node(s, where_.as_deref());
        let button = |glyph: char, action: i32, enabled: bool, tip: &str, label: &str| HeaderButton {
            glyph,
            action,
            enabled,
            tip: Some(tip.to_string()),
            label: label.to_string(),
            ..Default::default()
        };
        info.buttons.push(HeaderButton { prominent: true, ..button('\u{E898}', self.base + A_UPLOAD, ready, "Upload files into the selected folder", "Upload") });
        let can_download = ready && sel.as_ref().is_some_and(|n| n.path != "/");
        info.buttons.push(button('\u{E896}', self.base + A_DOWNLOAD, can_download, "Download the selected file or folder", "Download"));
        info.buttons.push(button('\u{E8F4}', self.base + A_MKDIR, ready, "New folder in the selected folder", ""));
        info.buttons.push(button('\u{E80F}', self.base + A_HOME, ready && sftp::home(s).is_some(), "Go to the folder the server starts in", ""));
        if state == SftpState::Closed {
            info.buttons.push(button('\u{E72C}', self.base + A_RECONNECT, true, "Connect this session again", "Reconnect"));
        }
        info.buttons.push(button('\u{E711}', self.base + A_CLOSE, true, "Close this session", ""));
    }

    /// `shown` is false while another tab or screen covers the tab: only a shown tab takes dropped files
    /// (C `project_sftp_place`).
    pub fn place(&mut self, cx: &Cx, content: &RECT, scroll_y: i32, shown: bool) {
        let _ = (content, scroll_y);
        self.attach(cx);
        self.set_dropping(cx.hwnd(), shown && offered());
    }

    /// The host goes (C `project_sftp_free`): the sessions go on, for the tab to come back to.
    pub fn destroy(&mut self, _cx: &Cx) {
        self.release();
    }

    fn release(&mut self) {
        let instance = self.instance;
        let _ = INSTANCES.try_with(|i| i.borrow_mut().retain(|x| x.id != instance));
        if let Some(l) = self.listener.take() {
            sftp::remove_listener(l);
        }
        self.set_dropping(None, false);
        self.req = None;
        self.laid.clear();
    }
}

impl Drop for ProjectSftp {
    fn drop(&mut self) {
        self.release();
    }
}
