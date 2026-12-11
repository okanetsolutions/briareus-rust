//! Port of app/screen_settings.c: Settings, as the dashboard's settings page. A sidebar of its own (Back to sessions,
//! this computer's settings, the mail accounts, the projects, the providers, the SSH servers, the Forge accounts, the
//! GitHub accounts and the MCP servers, each with ＋ New) and a form in the detail pane: a project's, its sections as
//! tabs, or an SSH server's, a Forge account's or a GitHub account's, saved through /settings/projects,
//! /settings/ssh/servers, /settings/forge/accounts and /settings/github/accounts. The provider, MCP, mail and smart home
//! forms are other screens (see `external`). Personal connections have their own page and follow the server's
//! read and manage permissions.
//!
//! The family's modules follow the C files: `internal` (screen_settings_internal.h), `loading`, `rows`, `repos`,
//! `sidebar_view`, the project form (`project*`), the SSH server form (`ssh*`), the Forge account form (`forge*`) and
//! the GitHub account form and list (`github*`).

use super::{Cx, HeaderInfo, Screen, ScreenKind, ScreenRef, WeakScreen};
use crate::app;
use crate::canvas::{Canvas, text_width};
use crate::doc::Doc;
use crate::store::{self, Slot, with_store};
use crate::theme::{DT_CENTER, DT_LEFT, DT_SINGLELINE, DT_VCENTER, FontId, px, theme};
use briareus_core::api::ApiClient;
use briareus_core::json::Json;
use std::cell::RefCell;
use std::sync::Arc;
use windows::Win32::Foundation::{POINT, RECT};
use windows::Win32::UI::Input::KeyboardAndMouse::{VK_BACK, VK_ESCAPE};
use windows::Win32::UI::WindowsAndMessaging::{
    CreatePopupMenu, DestroyMenu, TPM_LEFTALIGN, TPM_RETURNCMD, TPM_TOPALIGN, TrackPopupMenu,
};

pub(crate) mod envoyer;
pub mod external;
pub mod forge;
pub mod forge_view;
pub(crate) mod slack;
pub mod github;
pub mod github_internal;
pub mod github_list;
pub mod github_view;
pub mod internal;
pub mod loading;
pub(crate) mod personal_connections;
pub mod project;
pub mod project_controls;
pub mod project_fields;
pub(crate) mod project_ops;
pub mod project_review;
pub mod project_view;
pub mod repos;
pub mod rows;
pub(crate) mod server_admin;
pub mod sidebar_view;
pub mod ssh;
pub mod ssh_body;
pub mod ssh_fields;
pub mod ssh_secrets;
pub mod ssh_view;

use internal::*;

pub const KIND: ScreenKind = ScreenKind::Settings;

/// The settings sidebar (C `SettingsScreen`). Each list is the server's answer as `{list, defaults}` (the MCP servers
/// and mail accounts as the server sends them), with the connection it was read on.
#[derive(Default)]
pub struct SettingsScreen {
    /// The server's Project rows, in their order (`list`), and what a new one starts from (`defaults`).
    pub(crate) projects: Json,
    pub(crate) loaded: bool,
    pub(crate) error: Option<String>,
    pub(crate) req: Slot,
    pub(crate) req_order: Slot,
    pub(crate) projects_client: Option<Arc<ApiClient>>,
    pub(crate) projects_device: Option<String>,
    pub(crate) projects_permission: Option<String>,
    /// The route used for the current list, or `None` when unavailable.
    pub(crate) projects_operation: Option<&'static str>,
    pub(crate) providers: Json,
    pub(crate) providers_loaded: bool,
    /// Open the first row once the list is read (after a delete).
    pub(crate) open_first_provider: bool,
    pub(crate) providers_error: Option<String>,
    pub(crate) req_providers: Slot,
    pub(crate) ssh: Json,
    pub(crate) ssh_loaded: bool,
    pub(crate) ssh_error: Option<String>,
    pub(crate) req_ssh: Slot,
    pub(crate) ssh_account: Option<Arc<ApiClient>>,
    pub(crate) ssh_device: Option<String>,
    pub(crate) forge: Json,
    pub(crate) forge_loaded: bool,
    pub(crate) forge_error: Option<String>,
    pub(crate) req_forge: Slot,
    pub(crate) envoyer: Option<Result<Vec<briareus_core::envoyer::Account>, String>>,
    pub(crate) req_envoyer: Slot,
    pub(crate) envoyer_client: Option<Arc<ApiClient>>,
    pub(crate) envoyer_device: Option<String>,
    pub(crate) slack: slack::WorkspaceList,
    pub(crate) mcp: Json,
    pub(crate) req_mcp: Slot,
    pub(crate) mcp_account: Option<Arc<ApiClient>>,
    pub(crate) mcp_error: Option<String>,
    pub(crate) mcp_loaded: bool,
    pub(crate) mail: Json,
    pub(crate) req_mail: Slot,
    pub(crate) mail_client: Option<Arc<ApiClient>>,
    pub(crate) mail_error: Option<String>,
    pub(crate) mail_loaded: bool,
    /// The GitHub accounts as the server sends them; `Null` (C NULL) while they are to be read again.
    pub(crate) github: Json,
    pub(crate) req_github: Slot,
    pub(crate) github_client: Option<Arc<ApiClient>>,
    pub(crate) github_device: Option<String>,
    pub(crate) github_error: Option<String>,
    pub(crate) github_loaded: bool,
    pub(crate) signout_rc: RECT,
}

// MARK: - The connection a list was read on

/// The store's client now.
pub(crate) fn store_client() -> Option<Arc<ApiClient>> {
    with_store(|s| s.client.clone())
}

/// The device's id now; `None` without one (C NULL).
pub(crate) fn store_device() -> Option<String> {
    with_store(|s| (s.has_device && !s.device.id.is_empty()).then(|| s.device.id.clone()))
}

/// The device's permission now; `None` without one.
pub(crate) fn store_permission() -> Option<String> {
    with_store(|s| (s.has_device && !s.device.permission.is_empty()).then(|| s.device.permission.clone()))
}

/// C `client == g_store.client`: the same connection (both none counts).
pub(crate) fn is_store_client(client: &Option<Arc<ApiClient>>) -> bool {
    with_store(|s| match (client, &s.client) {
        (Some(a), Some(b)) => Arc::ptr_eq(a, b),
        (None, None) => true,
        _ => false,
    })
}

// MARK: - Ids

/// A row's integer id; 0 for none (C `screen_settings_row_id`).
pub fn row_id(row: &Json) -> i32 {
    row.get("id").int_or(0)
}

/// A project form's id (C `screen_settings_form_id`).
pub fn form_id(id: i32) -> String {
    if id > 0 { format!("settings-project:{id}") } else { "settings-project:new".to_string() }
}

/// An SSH server's id is the time it was registered in milliseconds, past what an int holds.
pub fn ssh_form_id(id: f64) -> String {
    if id > 0.0 { format!("settings-ssh:{id:.0}") } else { "settings-ssh:new".to_string() }
}

/// A row's id as a number (an SSH server's, a Forge or GitHub account's); 0 for none.
pub fn ssh_row_id(row: &Json) -> f64 {
    row.get("id").num().filter(|id| id.is_finite()).unwrap_or(0.0)
}

/// A Forge account's id is, like an SSH server's, the time it was added in milliseconds.
pub fn forge_form_id(id: f64) -> String {
    if id > 0.0 { format!("settings-forge:{id:.0}") } else { "settings-forge:new".to_string() }
}

/// A settings form in the detail pane: a project's, a provider's, an SSH server's, a Forge account's, a GitHub
/// account's, an MCP server's, the smart home's or a mailbox's.
pub fn is_form_id(id: Option<&str>) -> bool {
    let Some(id) = id else { return false };
    [
        "settings-project:", "settings-provider:", "settings-ssh:", "settings-forge:", "settings-envoyer:", "settings-github:",
        "settings-mcp:", "settings-slack:", "settings-admin:", "mail-settings:",
    ]
    .iter()
    .any(|p| id.starts_with(p))
        || id == "settings-home"
        || id == personal_connections::ID
        || id == "mail-settings"
}

/// Why `what` cannot be shown here; `None` when it can. `path` is the list's route.
fn unavailable(call: &str, path: &str, what: &str, manage: &str) -> Option<String> {
    if store::supports(call) {
        return None;
    }
    let (listed, permission) = with_store(|s| {
        let listed = s.routes.iter().any(|r| r.path.ends_with(path));
        let permission = if s.has_device && !s.device.permission.is_empty() { s.device.permission.clone() } else { "unknown".to_string() };
        (listed, permission)
    });
    Some(if listed {
        format!(
            "{what} need an Admin token, and this device's token is {permission}. Ask an admin to issue one on the server with npm run create-token -- --label Desktop --permission admin, then connect with it."
        )
    } else {
        format!("This server does not offer {what} (GET /{path}) on its client API. Update the server to manage {manage} here.")
    })
}

pub fn settings_unavailable() -> Option<String> {
    unavailable("settings_projects", "settings/projects", "Project settings", "projects")
}

pub fn ssh_unavailable() -> Option<String> {
    unavailable("settings_ssh_servers", "settings/ssh/servers", "SSH servers", "them")
}

// MARK: - The sidebar on screen

thread_local! {
    /// The settings sidebar, for a form to tell when the list changed (C `screen_settings_g_settings`).
    static CURRENT: RefCell<WeakScreen> = RefCell::new(WeakScreen::default());
    /// What the sidebar last read of the projects, mirrored so a form can read it while the sidebar's own callback
    /// (the click that opened the form) is still running.
    static PROJECT_ROWS: RefCell<Option<Json>> = const { RefCell::new(None) };
    /// The open project form tab, kept from one project to the next (C `screen_settings_g_tab`).
    static TAB: std::cell::Cell<usize> = const { std::cell::Cell::new(T_PROJECT) };
    /// The open SSH form tab (C `screen_settings_g_ssh_tab`).
    static SSH_TAB: std::cell::Cell<usize> = const { std::cell::Cell::new(ST_SERVER) };
}

/// The open tab stays open from one project to the next, so comparing a setting across projects is one click each.
pub fn g_tab() -> usize {
    TAB.with(|t| t.get())
}
pub fn set_g_tab(tab: usize) {
    TAB.with(|t| t.set(tab));
}
pub fn g_ssh_tab() -> usize {
    SSH_TAB.with(|t| t.get())
}
pub fn set_g_ssh_tab(tab: usize) {
    SSH_TAB.with(|t| t.set(tab));
}

/// The settings sidebar while it exists.
pub fn current() -> Option<ScreenRef> {
    CURRENT.with(|c| c.borrow().upgrade())
}

/// Runs `f` on the sidebar, now or once its running callback returns; nothing when it is not up.
pub fn with_settings(f: impl FnOnce(&mut SettingsScreen, &Cx) + 'static) {
    if let Some(s) = current() {
        s.call(move |s, cx| {
            if let Some(s) = s.as_any_mut().downcast_mut::<SettingsScreen>() {
                f(s, cx);
            }
        });
    }
}

/// What the settings sidebar last read of the projects (its `list`), for the forms; `None` when it is not up
/// (C `settings_project_rows`).
pub fn settings_project_rows() -> Option<Json> {
    current()?;
    PROJECT_ROWS.with(|r| r.borrow().clone())
}

/// Mirrors the sidebar's project rows for [`settings_project_rows`].
pub(crate) fn publish_project_rows(s: &SettingsScreen) {
    let rows = s.projects.get("list").clone();
    PROJECT_ROWS.with(|r| *r.borrow_mut() = Some(rows));
}

/// The Settings menu's mail rows, from a list the mail screen just read; a list without `accounts` (C NULL) asks the
/// menu to read them again (C `settings_mail_changed`).
pub fn settings_mail_changed(list: &Json) {
    loading::settings_mail_changed(Some(list));
}

/// Updates the registered Settings sidebar after a form adopts its saved identity (C `settings_select_id`).
pub fn settings_select_id(id: Option<&str>) {
    if let Some(pane) = current().and_then(|s| s.pane()) {
        pane.set_selected_id(id);
    }
}

fn in_rect(r: &RECT, pt: POINT) -> bool {
    pt.x >= r.left && pt.x < r.right && pt.y >= r.top && pt.y < r.bottom
}

impl SettingsScreen {
    fn back(&mut self, cx: &Cx) {
        // The settings forms go with the sidebar that opened them, unless one keeps its unsaved changes.
        let root = app::detail_pane().and_then(|p| p.root());
        if let Some(root) = root
            && is_form_id(root.id())
        {
            app::clear_detail();
            if app::detail_pane().and_then(|p| p.root()).as_ref() == Some(&root) {
                return;
            }
        }
        if let Some(pane) = cx.pane() {
            pane.pop();
        }
    }

    fn ssh_current(&self) -> bool {
        is_store_client(&self.ssh_account) && self.ssh_device == store_device()
    }
}

impl Screen for SettingsScreen {
    fn destroy(&mut self, cx: &Cx) {
        CURRENT.with(|c| {
            let mut c = c.borrow_mut();
            if c.upgrade().is_none_or(|s| &s == cx.screen()) {
                *c = WeakScreen::default();
            }
        });
        PROJECT_ROWS.with(|r| *r.borrow_mut() = None);
        self.req = None;
        self.req_order = None;
        self.req_providers = None;
        self.req_ssh = None;
        self.req_forge = None;
        self.req_envoyer = None;
        self.req_github = None;
        self.req_mcp = None;
        self.req_mail = None;
        self.slack = slack::WorkspaceList::default();
    }

    fn layout(&mut self, cx: &Cx, doc: &mut Doc) {
        sidebar_view::settings_layout(self, cx, doc);
    }

    fn header(&mut self, _cx: &Cx, _info: &mut HeaderInfo) {}

    fn action(&mut self, cx: &Cx, action: i32, arg: isize, _pt: POINT) {
        match action {
            ACT_BACK => self.back(cx),
            ACT_NEW_PROJECT => {
                if !store::supports("settings_projects") || !store::supports("create_project") {
                    return;
                }
                let defaults = loading::projects_current(self).then(|| self.projects.get("defaults").clone());
                app::show_detail(project::project_settings_screen_new(None, defaults.as_ref()));
            }
            ACT_OPEN_PROJECT => rows::open_row(self, arg as usize),
            ACT_NEW_PROVIDER => {
                let defaults = self.providers.get("defaults").clone();
                app::show_detail(external::provider_settings_screen_new(None, Some(&defaults)));
            }
            ACT_OPEN_PROVIDER => rows::open_provider(self, arg as usize),
            ACT_NEW_SSH => {
                if !self.ssh_loaded || !self.ssh_current() {
                    return;
                }
                let defaults = self.ssh.get("defaults").clone();
                app::show_detail(ssh::ssh_settings_screen_new(None, Some(&defaults)));
            }
            ACT_OPEN_SSH => loading::ssh_open_row(self, arg as usize),
            ACT_NEW_GITHUB => github_list::github_open(self, cx, -1),
            ACT_OPEN_GITHUB => github_list::github_open(self, cx, arg),
            ACT_NEW_FORGE => {
                let defaults = self.forge.get("defaults").clone();
                app::show_detail(forge::forge_settings_screen_new(None, Some(&defaults)));
            }
            ACT_OPEN_FORGE => loading::forge_open_row(self, arg as usize),
            ACT_NEW_ENVOYER => envoyer::open(self, None),
            ACT_OPEN_ENVOYER => envoyer::open(self, Some(arg as usize)),
            ACT_NEW_MCP => {
                if external::mcp_settings_supported("create_mcp_server") && is_store_client(&self.mcp_account) && self.mcp_loaded && self.mcp_error.is_none() {
                    let defaults = self.mcp.get("defaults").clone();
                    app::show_detail(external::mcp_settings_screen_new(None, Some(&defaults)));
                }
            }
            ACT_OPEN_MCP => {
                if external::mcp_settings_supported("settings_mcp_servers") && is_store_client(&self.mcp_account) {
                    let row = self.mcp.get("servers").at(arg as usize).clone();
                    if briareus_core::mcp::mcp_server_id(&row) != 0.0 {
                        app::show_detail(external::mcp_settings_screen_new(Some(&row), None));
                    }
                }
            }
            slack::ADD if slack::can_create() => app::show_detail(slack::new(None)),
            slack::OPEN if self.slack.current() => {
                if let Some(row) = self.slack.rows.get(arg as usize) {
                    app::show_detail(slack::new(Some(row.clone())));
                }
            }
            ACT_NEW_MAIL => {
                if external::mail_settings_offered() && store::supports("connect_mail_account") {
                    app::show_detail(external::mail_settings_screen_new());
                }
            }
            ACT_OPEN_MAIL => {
                if !external::mail_settings_offered() {
                    return;
                }
                let id = self.mail.get("accounts").at(arg as usize).get("id").int_or(0);
                if id > 0 {
                    app::show_detail(external::mail_settings_screen_open(id));
                }
            }
            ACT_OPEN_HOME => {
                if external::home_assistant_offered() {
                    app::show_detail(external::home_assistant_screen_new());
                }
            }
            server_admin::ACT_OPEN_ADMIN => {
                if let Some(&section) = server_admin::Section::ALL.get(arg as usize).filter(|section| section.offered()) {
                    app::show_detail(server_admin::new(section));
                }
            }
            ACT_PERSONAL_CONNECTIONS => {
                if personal_connections::offered() {
                    app::show_detail(personal_connections::new());
                }
            }
            ACT_SLEEP => {
                external::sleep_settings_action();
                cx.relayout();
            }
            ACT_MOVE_UP => loading::settings_move(self, cx, arg as usize, -1),
            ACT_MOVE_DOWN => loading::settings_move(self, cx, arg as usize, 1),
            _ => {}
        }
    }

    fn context(&mut self, cx: &Cx, action: i32, arg: isize, pt: POINT) {
        if action != ACT_OPEN_PROJECT || !store::supports("order_projects") {
            return;
        }
        let n = rows::settings_rows(self).count();
        let i = arg as usize;
        let Some(hwnd) = cx.hwnd() else { return };
        let busy = store::is_pending(&self.req_order);
        // SAFETY: a popup menu made, tracked and destroyed here, owned by the pane's window.
        let chosen = unsafe {
            let Ok(menu) = CreatePopupMenu() else { return };
            append_item(menu, MENU_UP, "Move up", false, i > 0 && !busy);
            append_item(menu, MENU_DOWN, "Move down", false, i + 1 < n && !busy);
            let chosen = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_LEFTALIGN | TPM_TOPALIGN, pt.x, pt.y, None, hwnd, None);
            let _ = DestroyMenu(menu);
            chosen.0 as u32
        };
        if chosen == MENU_UP {
            loading::settings_move(self, cx, i, -1);
        } else if chosen == MENU_DOWN {
            loading::settings_move(self, cx, i, 1);
        }
    }

    fn visible(&mut self, cx: &Cx, shown: bool) {
        if !shown {
            return;
        }
        if !self.loaded || !loading::projects_current(self) {
            loading::projects_load(self, cx);
        }
        if !self.providers_loaded && !store::is_pending(&self.req_providers) {
            loading::providers_load(self, cx);
        }
        if !self.ssh_loaded || !self.ssh_current() {
            loading::ssh_load(self, cx);
        }
        if !self.forge_loaded && !store::is_pending(&self.req_forge) {
            loading::forge_load(self, cx);
        }
        if self.envoyer.is_none() || !envoyer::current(self) {
            envoyer::load(self, cx);
        }
        if !self.github_loaded || !is_store_client(&self.github_client) || self.github_device != store_device() {
            github_list::github_load(self, cx);
        }
        if !self.mcp_loaded || !is_store_client(&self.mcp_account) {
            loading::mcp_load(self, cx);
        }
        self.slack.load(cx, false);
        if external::mail_settings_offered() && (!self.mail_loaded || !is_store_client(&self.mail_client)) {
            loading::mail_load(self, cx);
        }
    }

    fn refresh(&mut self, cx: &Cx) {
        self.req = None;
        self.req_ssh = None;
        self.req_forge = None;
        self.req_envoyer = None;
        self.req_mcp = None;
        self.req_github = None;
        self.req_mail = None;
        self.mail_loaded = false;
        self.slack.load(cx, true);
        loading::settings_load(self, cx);
        self.req_providers = None;
        loading::providers_load(self, cx);
    }

    fn key(&mut self, cx: &Cx, vk: u32, _ctrl: bool, _shift: bool) -> bool {
        // Backspace and Escape leave Settings as ← Back to sessions does, so a form with changes is asked first.
        if vk == u32::from(VK_BACK.0) || vk == u32::from(VK_ESCAPE.0) {
            self.back(cx);
            return true;
        }
        false
    }

    /// The foot, as the dashboard's settings page has it: `Settings` 12px muted and the `⎋ Sign out` button, above a
    /// border.
    fn footer_height(&mut self, _cx: &Cx, _width: i32) -> i32 {
        px(6) + 1 + px(8) + px(26) + px(8)
    }

    fn footer_paint(&mut self, _cx: &Cx, cv: &mut Canvas, rc: &RECT) {
        let t = theme();
        cv.fill_rect(rc, t.sidebar);
        let top = rc.top + px(6);
        cv.draw_line(rc.left + px(10), top, rc.right - px(10), top, t.line);
        let (y, h, left, right) = (top + 1 + px(8), px(26), rc.left + px(16), rc.right - px(10));
        let out = "\u{238B} Sign out";
        let ow = text_width(out, FontId::Caption) + px(20);
        let mut a = RECT { left, top: y, right: right - ow - px(8), bottom: y + h };
        let c = RECT { left: right - ow, top: y, right, bottom: y + h };
        cv.draw_text("Settings", &mut a, FontId::Caption, t.muted, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
        cv.fill_round_rect(&c, px(7), t.raise, t.line);
        let mut cr = c;
        cv.draw_text(out, &mut cr, FontId::Caption, t.ink, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        self.signout_rc = c;
    }

    fn footer_click(&mut self, _cx: &Cx, pt: POINT) {
        if in_rect(&self.signout_rc, pt) {
            super::projects::sign_out();
        }
    }
}

/// The sidebar's ⚙ Settings (C `settings_screen_new`).
pub fn new() -> ScreenRef {
    let s = SettingsScreen {
        projects: Json::object(),
        ssh: Json::object(),
        forge: Json::object(),
        providers: Json::object(),
        mcp: Json::object(),
        mail: Json::object(),
        ..Default::default()
    };
    let screen = ScreenRef::new(Some("settings"), s);
    CURRENT.with(|c| *c.borrow_mut() = screen.downgrade());
    screen
}

// MARK: - The field tables

const SECURITY_REVIEW_CHOICES: [FieldChoice; 3] = [
    FieldChoice { value: "off", title: "Off" },
    FieldChoice { value: "advisory", title: "Advisory" },
    FieldChoice { value: "required", title: "Required" },
];

const fn field(key: &'static str, kind: FieldKind, label: &'static str, cue: Option<&'static str>, hint: Option<&'static str>, rows: i32, mono: bool) -> FieldDef {
    FieldDef { key, kind, label, cue, hint, rows, mono, choices: &[] }
}

/// The project form's fields (C `screen_settings_FIELDS`).
pub const FIELDS: [FieldDef; F_COUNT] = [
    field("repo", FieldKind::Text, "Repository", Some("owner/name"), Some("Cloned over HTTPS with the machine's own git credentials."), 0, false),
    field("label", FieldKind::Text, "Label", Some("shown in the project dropdown"), None, 0, false),
    FieldDef::new("enabled", FieldKind::Bool, "Active: sessions can be started on this project"),
    FieldDef::new("mailToolsEnabled", FieldKind::Bool, "Allow sessions to access connected email accounts"),
    field(
        "localDir",
        FieldKind::Text,
        "Local checkout",
        Some("/home/you/www/your-checkout"),
        Some("This machine's own checkout of the repo. A session started in Local mode works directly in it: no clone, no setup steps, no database of its own, and the tree is used exactly as it stands. Leave empty to keep Local mode off for this project."),
        0,
        true,
    ),
    field(
        "projectBoard",
        FieldKind::Board,
        "GitHub Projects board",
        Some("https://github.com/orgs/acme/projects/1/views/2"),
        Some("The board the project's \u{25A6} Board tab shows: its address on GitHub, with the view whose filter and columns it follows. Reading it requires Projects: read on the project's GitHub account or GITHUB_TOKEN fallback. Leave empty for no Board tab."),
        0,
        true,
    ),
    field(
        "setupCommands",
        FieldKind::List,
        "Setup commands",
        None,
        Some("One shell command per line, run in the checkout in order before the session starts. The first failure aborts the session."),
        6,
        true,
    ),
    field(
        "phpBinDir",
        FieldKind::Text,
        "PHP bin directory",
        Some("/usr/bin (or ~/.phpenv/versions/8.4/bin)"),
        Some("Prepended to PATH for everything this project runs. Leave empty for the machine's PHP."),
        0,
        true,
    ),
    field(
        "dbPoolDatabase",
        FieldKind::Text,
        "Database",
        Some("my_app"),
        Some("What DB_DATABASE is set to in the session's environment. Every session gets a database of its own, this name plus the session id, created on the server the .env template points at, and written into the checkout's .env. Leave empty to use the .env template as-is. Migrations and seeding belong in the setup commands."),
        0,
        true,
    ),
    field(
        "dbExtensions",
        FieldKind::List,
        "Postgres extensions",
        None,
        Some("One extension name per line, created in the session's database right after it is created. A fresh Postgres database carries only what template1 does, so migrations that declare a vector column fail without this. The extension itself must already be installed on the server. Ignored on MySQL."),
        2,
        true,
    ),
    field("prAuthor", FieldKind::Text, "PR author", Some("github-username"), None, 0, true),
    field(
        "reviewRoundLimit",
        FieldKind::Number,
        "Review rounds per pull request",
        Some("3"),
        Some("How many code review rounds a pull request gets across all its commits before a person has to grant one more, 1 to 20, or 0 for no limit. Leave empty for the server's default."),
        0,
        false,
    ),
    field(
        "reviewPublishInstructions",
        FieldKind::Area,
        "Publish steps",
        None,
        Some("Sent to the agent as its own turn after a \u{2315} Code review: this text and nothing else. Leave empty to run no turn after the review."),
        4,
        false,
    ),
    FieldDef::new("autonomousReviewLoop", FieldKind::Bool, "Autonomous review loop: fix every finding and review again"),
    FieldDef::new("reviewTestSheet", FieldKind::Bool, "Write a test sheet when the \u{1F3AC} QA errand is started"),
    FieldDef::new("reviewTestRun", FieldKind::Bool, "Execute the test sheet and record a video of each scenario"),
    field(
        "qaNotes",
        FieldKind::Area,
        "QA notes",
        None,
        Some("Appended to the test sheet and test run prompts: logins, tenants, URLs, whatever a tester needs that the repository does not say."),
        4,
        false,
    ),
    field(
        "testSheetInstructions",
        FieldKind::Area,
        "Test sheet closing steps",
        None,
        Some("Appended to the end of the \u{1F4CB} Test sheet prompt: what this project wants done once the sheet is on the pull request. Leave empty to add nothing."),
        4,
        false,
    ),
    field(
        "feedbackInstructions",
        FieldKind::Area,
        "Feedback closing steps",
        None,
        Some("Appended to the end of the \u{2699} Implement feedback prompt: what this project wants done once the review comments are implemented. Leave empty to add nothing."),
        4,
        false,
    ),
    FieldDef {
        key: "securityReview",
        kind: FieldKind::Choice,
        label: "Security review",
        cue: None,
        hint: Some("Whether every code review runs a security pass after discovery, one more turn on the review's runtime. Advisory shows its result; Required keeps the review outcome from passing until the pass has passed."),
        rows: 0,
        mono: false,
        choices: &SECURITY_REVIEW_CHOICES,
    },
    FieldDef::new("enforceReviewOutcome", FieldKind::Bool, "Publish the review outcome to GitHub as commit statuses"),
    FieldDef::new("reviewBenchmark", FieldKind::Bool, "Use this repository for the review benchmark"),
    field(
        "workerBudgetUsd",
        FieldKind::Number,
        "Budget (USD)",
        Some("no cap"),
        Some("What one orchestration may spend \u{2014} the supervisor's turns plus every worker's \u{2014} before it pauses and waits for you. Only turns whose provider reports a cost count. Leave empty for no cap."),
        0,
        false,
    ),
    FieldDef::new("isSelf", FieldKind::Bool, "This project is the dashboard itself"),
    field(
        "envTemplate",
        FieldKind::Area,
        ".env template",
        None,
        Some("Written into the checkout as .env before the setup steps run, on every session. Leave empty to use whatever the repository ships."),
        10,
        true,
    ),
    field(
        "runCommands",
        FieldKind::List,
        "Run commands",
        None,
        Some("What \u{25B6} Run executes, in the checkout, one shell command per line, chained, so the last one is the server that keeps running. {port} is the session's app port, {dir} the checkout."),
        4,
        true,
    ),
    field(
        "runProfiles",
        FieldKind::Area,
        "Run profiles",
        None,
        Some("Optional named configurations \u{25B6} Run can serve instead, the first being the default. env: is set over the session's environment (a DB_DATABASE of its own is created on the session's server), before: runs ahead of the run commands, and each of the tenants: gets a hostname of its own on the session's port. Extra placeholders: {profile}, {database}, {host} and {host:<tenant>}."),
        8,
        true,
    ),
];

/// The runtime rows (C `screen_settings_RUNTIMES`).
pub const RUNTIMES: [RuntimeDef; R_COUNT] = [
    RuntimeDef { provider_key: Some("actionProviderId"), model_key: Some("actionModel"), effort_key: Some("actionEffort"), step: None, none: "Pick a provider", provider_label: "Provider" },
    RuntimeDef { provider_key: None, model_key: None, effort_key: None, step: Some("testSheet"), none: "Same as the code review", provider_label: "Provider" },
    RuntimeDef { provider_key: None, model_key: None, effort_key: None, step: Some("testRun"), none: "Same as the code review", provider_label: "Provider" },
    RuntimeDef { provider_key: Some("workerProviderId"), model_key: Some("workerModel"), effort_key: Some("workerEffort"), step: None, none: "Same as the orchestrator", provider_label: "Worker provider" },
];

/// The SSH server form's fields (C `screen_settings_SSH_FIELDS`).
pub const SSH_FIELDS: [FieldDef; S_COUNT] = [
    field("label", FieldKind::Text, "Label", Some("Production web server"), Some("Leave empty to name it user@host:port."), 0, false),
    field("host", FieldKind::Text, "Host", Some("server.example.com"), None, 0, true),
    field("port", FieldKind::Number, "Port", Some("22"), None, 0, true),
    field("username", FieldKind::Text, "Username", Some("deploy"), None, 0, true),
    field(
        "identityFile",
        FieldKind::Text,
        "Private key path",
        Some("/home/you/.ssh/id_ed25519"),
        Some("Absolute path on the machine running Briareus; leave empty for its default SSH keys or agent. Not used while an SSH password is stored."),
        0,
        true,
    ),
    field("password", FieldKind::Text, "Password", Some("empty = key authentication"), Some("Stored encrypted and never shown again. Leave empty to keep the stored password."), 0, true),
    field(
        "sudoPassword",
        FieldKind::Text,
        "Sudo password",
        Some("empty = no sudo"),
        Some("Separate from SSH login. Root commands follow the permission mode, including running without approval in Don't ask anything mode."),
        0,
        true,
    ),
    field("dbHost", FieldKind::Text, "Database host", Some("127.0.0.1"), Some("Where the database listens, as seen from this server itself."), 0, true),
    field("dbPort", FieldKind::Number, "Database port", Some("3306"), None, 0, true),
    field("dbUsername", FieldKind::Text, "Database username", Some("app"), Some("Empty removes the stored login."), 0, true),
    field("dbPassword", FieldKind::Text, "Database password", Some(""), None, 0, true),
];
