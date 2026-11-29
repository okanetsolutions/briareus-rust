//! Port of app/screen_mcp_settings.c: one MCP server of the operator's registry, its connection, assignments and
//! OAuth sign-in. MCP registry only; core mounts the tools and runs commands on its own machine. The layout, header,
//! body building and the native fields are in `view.rs` (app/screen_mcp_settings_view.c).

pub(crate) mod internal;
mod view;

use super::{Cx, HeaderInfo, Screen, ScreenKind, ScreenRef};
use crate::app;
use crate::common::Poller;
use crate::doc::Doc;
use crate::store::{self, Request, RequestOptions, with_store};
use briareus_core::api::ApiClient;
use briareus_core::json::Json;
use briareus_core::mcp::{McpSecretMode, McpSignIn, mcp_callback_url, mcp_secure_url, mcp_server_id};
use briareus_core::strutil;
use internal::*;
use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows::Win32::UI::WindowsAndMessaging::{DestroyWindow, SW_HIDE, ShowWindow};

pub(crate) use internal::McpForm;
pub(crate) use view::{edit_text, set_text};

pub const KIND: ScreenKind = ScreenKind::McpSettings;

// TODO(wave3): screens::settings — `settings_mcp_changed`, `settings_select_id` and `settings_project_rows` belong to
// the Settings sidebar (app/screen_settings*.c), which is not ported yet. Until it is, these stand in for them.
pub(crate) mod settings_stub {
    use briareus_core::json::Json;

    #[cfg(test)]
    thread_local! {
        /// How often the form told Settings its MCP list changed (where the C suite counts the sidebar's reads).
        pub(crate) static CHANGED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    /// C `settings_mcp_changed`: the sidebar reads its MCP list again.
    pub(crate) fn settings_mcp_changed() {
        #[cfg(test)]
        CHANGED.with(|c| c.set(c.get() + 1));
    }
    /// C `settings_select_id`: the sidebar marks the row with this id.
    pub(crate) fn settings_select_id(_id: &str) {}
    /// C `settings_project_rows`: the projects the sidebar loaded, for the repository picker.
    pub(crate) fn settings_project_rows() -> Json {
        Json::array()
    }
}
use settings_stub::{settings_mcp_changed, settings_project_rows, settings_select_id};

/// Whether this connection may make an MCP registry call: an Admin token on a server offering it.
pub fn mcp_settings_supported(operation: &str) -> bool {
    with_store(|s| s.has_device && s.device.permission == "admin") && store::supports(operation)
}

fn form_id(id: f64) -> String {
    if id != 0.0 { format!("settings-mcp:{id:.0}") } else { "settings-mcp:new".to_string() }
}

fn open_sign_in(url: &str) {
    if !mcp_secure_url(url) {
        return;
    }
    crate::theme::open_web_url(url);
}

fn status_of(req: &Request) -> i32 {
    req.error.as_ref().map_or(0, |e| e.status)
}
fn retry_after_of(req: &Request) -> f64 {
    req.error.as_ref().map_or(-1.0, |e| e.retry_after)
}
fn same_client(a: Option<&Arc<ApiClient>>, b: Option<&Arc<ApiClient>>) -> bool {
    matches!((a, b), (Some(a), Some(b)) if Arc::ptr_eq(a, b))
}

/// A write's answer after its form let go of it: only Settings hears of it.
fn departed_write_done(client: Option<&Arc<ApiClient>>) {
    let current = with_store(|s| s.client.clone());
    if same_client(client, current.as_ref()) && mcp_settings_supported("settings_mcp_servers") {
        settings_mcp_changed();
    }
}

/// C `mcp_settings_screen_new`: the form for `row`, or a new server prefilled from `defaults`.
pub fn new(row: Option<&Json>, defaults: Option<&Json>) -> ScreenRef {
    let form = McpForm::new(row, defaults);
    let id = form.form_id.clone();
    ScreenRef::new(Some(&id), form)
}

impl McpForm {
    pub(crate) fn new(row: Option<&Json>, defaults: Option<&Json>) -> McpForm {
        let row = row.filter(|r| r.is_object()).or(defaults.filter(|d| d.is_object())).cloned().unwrap_or_else(Json::object);
        let id = mcp_server_id(&row);
        let mut form = McpForm {
            account: with_store(|s| s.client.clone()),
            row,
            repos: Json::array(),
            id,
            form_id: form_id(id),
            edits: [None; F_COUNT],
            rects: [RECT::default(); F_COUNT],
            laid: [false; F_COUNT],
            shown: false,
            filling: false,
            dirty: false,
            stdio: false,
            enabled: false,
            all: false,
            loopback: false,
            uncertain: false,
            conflict: false,
            create_retry: false,
            read_error: false,
            tab: 0,
            secrets: [McpSecretMode::Keep; 3],
            sign_in: McpSignIn::default(),
            read: None,
            write: None,
            write_departed: Rc::new(Cell::new(false)),
            poll: Poller::default(),
            error: None,
            create_name: None,
        };
        form.fill();
        form
    }

    /// C `screen_mcp_settings_account_current`.
    pub(crate) fn account_current(&self) -> bool {
        let current = with_store(|s| s.client.clone());
        same_client(self.account.as_ref(), current.as_ref()) && mcp_settings_supported("settings_mcp_servers")
    }

    pub(crate) fn busy(&self) -> bool {
        self.write.is_some()
    }

    pub(crate) fn can_save(&self) -> bool {
        !self.busy() && (self.dirty || self.id == 0.0) && (!self.uncertain || (self.id == 0.0 && self.create_retry))
    }

    fn status_update(&mut self, row: &Json) {
        let previous = self.sign_in.url.clone();
        self.sign_in.update(row);
        if previous != self.sign_in.url
            && let Some(e) = self.edits[F_CALLBACK]
        {
            set_text(e, "");
        }
        const CONFIG: [&str; 15] = [
            "name",
            "label",
            "transport",
            "url",
            "command",
            "args",
            "repos",
            "enabled",
            "oauthClientId",
            "oauthScope",
            "oauthClientName",
            "oauthRedirect",
            "headerNames",
            "envNames",
            "hasOAuthClientSecret",
        ];
        let different = CONFIG.iter().any(|k| !self.row.get(k).equal(row.get(k)));
        self.row = row.clone();
        if different {
            if self.dirty {
                self.conflict = true;
            } else {
                self.fill();
            }
        }
    }

    fn adopt_id(&mut self, id: f64) {
        self.id = id;
        self.form_id = form_id(id);
        settings_select_id(&self.form_id);
    }

    fn read_done(&mut self, cx: &Cx, req: Request, client: Option<&Arc<ApiClient>>) {
        if !self.shown || !self.account_current() || !same_client(client, self.account.as_ref()) {
            return;
        }
        let rows = req.result.as_ref().map(|r| r.get("servers"));
        let creating = self.id == 0.0 && self.uncertain && self.create_name.is_some();
        let listed = req.ok && rows.is_some_and(Json::is_array);
        let mut row: Option<Json> = None;
        if listed {
            for candidate in rows.map(Json::items).unwrap_or_default() {
                let cid = mcp_server_id(candidate);
                let matches = if creating {
                    candidate.get("name").str() == self.create_name.as_deref()
                } else {
                    cid == self.id
                };
                if cid != 0.0 && matches {
                    row = Some(candidate.clone());
                }
            }
        }
        if let Some(row) = row {
            let mut visible_changed = creating;
            for k in ["label", "transport", "status", "enabled"] {
                if !self.row.get(k).equal(row.get(k)) {
                    visible_changed = true;
                }
            }
            if creating {
                self.adopt_id(mcp_server_id(&row));
            }
            self.status_update(&row);
            if visible_changed {
                settings_mcp_changed();
            }
            if self.uncertain || self.read_error {
                self.error = creating.then(|| {
                    "The created server was found. Your draft is preserved; review it before saving any further changes.".to_string()
                });
            }
            self.read_error = false;
            self.uncertain = false;
            self.create_retry = false;
        } else if creating && listed {
            self.read_error = false;
            self.create_retry = true;
            self.error = Some(
                "The submitted name is not listed yet; the create may still complete. Save retries with the original name. Your draft name is preserved for an update after the server is found."
                    .to_string(),
            );
        } else {
            self.sign_in.failed();
            if let Some(e) = self.edits[F_CALLBACK] {
                set_text(e, "");
            }
            self.read_error = !listed;
            if listed {
                self.uncertain = true;
                settings_mcp_changed();
                self.error = Some("This MCP server is no longer listed. Reopen it from Settings.".to_string());
            } else {
                self.error = Some(format!(
                    "MCP status could not be refreshed (HTTP {}). Refresh or reconnect before finishing sign-in.",
                    status_of(&req)
                ));
            }
        }
        self.poll.finished(!listed, retry_after_of(&req));
        self.repaint(cx);
    }

    fn load(&mut self, cx: &Cx) {
        if !self.shown || !self.account_current() || self.read.is_some() || self.busy() {
            return;
        }
        if self.id == 0.0 && !(self.uncertain && self.create_name.is_some()) {
            return;
        }
        let client = with_store(|s| s.client.clone());
        let done = cx.deliver(move |s: &mut McpForm, cx, req: Request| {
            s.read = None;
            s.read_done(cx, req, client.as_ref());
        });
        self.read = Some(store::call("settings_mcp_servers", Json::object(), 0, done));
    }

    fn write_done(&mut self, cx: &Cx, req: Request, client: Option<&Arc<ApiClient>>) {
        if !self.shown || !self.account_current() || !same_client(client, self.account.as_ref()) {
            return;
        }
        if req.tag == ACT_FINISH {
            if let Some(e) = self.edits[F_CALLBACK] {
                set_text(e, "");
            }
            if !req.ok {
                self.sign_in.failed();
            }
        }
        let row = req.result.as_ref().map_or(Json::Null, |r| r.get("server").clone());
        let rid = mcp_server_id(&row);
        if !req.ok || (req.tag != ACT_DELETE && (rid == 0.0 || (self.id != 0.0 && rid != self.id))) {
            let e = if req.ok {
                "Unexpected MCP response; refresh before trying again.".to_string()
            } else {
                format!(
                    "MCP action failed (HTTP {}). Refresh status; sign-in callbacks are single-use and must not be resubmitted automatically.",
                    status_of(&req)
                )
            };
            self.error_text(cx, &e);
            // Create may commit before a follow-up connection/status save returns an HTTP error.
            self.uncertain = self.uncertain || req.ok || req.outcome_unknown() || (req.tag == ACT_SAVE && self.id == 0.0);
            // Reads recover an unknown outcome; honor rate limits/unavailability before that read.
            let status = status_of(&req);
            if status != 429 && status != 503 {
                self.load(cx);
            }
            self.poll.finished(true, retry_after_of(&req));
            return;
        }
        if req.tag == ACT_DELETE {
            self.dirty = false;
            settings_mcp_changed();
            app::clear_detail();
            return;
        }
        let draft_name = (req.tag == ACT_SAVE && self.id == 0.0).then(|| edit_text(self.edits[F_NAME]));
        self.adopt_id(rid);
        self.status_update(&row);
        self.uncertain = false;
        self.create_retry = false;
        self.read_error = false;
        self.error = None;
        if req.tag == ACT_SAVE {
            self.fill();
            if let Some(draft) = &draft_name
                && Some(draft.as_str()) != row.get("name").str()
            {
                if let Some(e) = self.edits[F_NAME] {
                    set_text(e, draft);
                }
                self.changed(cx);
            }
        }
        settings_mcp_changed();
        self.repaint(cx);
        self.poll.finished(false, -1.0);
        if matches!(req.tag, ACT_SAVE | ACT_CONNECT | ACT_SIGN_IN)
            && let Some(url) = self.sign_in.url.clone().filter(|_| !self.sign_in.blocked)
        {
            open_sign_in(&url);
        }
    }

    fn write_call(&mut self, cx: &Cx, operation: &str, mut args: Json, tag: i32) {
        if !self.shown || !self.account_current() || !mcp_settings_supported(operation) {
            return;
        }
        if tag == ACT_SAVE && self.id == 0.0 {
            if self.uncertain && self.create_name.is_some() {
                args.set_str("name", self.create_name.as_deref());
            } else {
                self.create_name = args.get("name").dup_str();
            }
            self.create_retry = false;
        }
        self.read = None;
        if self.id != 0.0 {
            args.set_num("id", self.id);
        }
        let client = with_store(|s| s.client.clone());
        let departed = Rc::new(Cell::new(false));
        self.write_departed = departed.clone();
        let theirs = client.clone();
        let deliver = cx.deliver(move |s: &mut McpForm, cx, req: Request| {
            s.write = None;
            s.write_done(cx, req, theirs.as_ref());
        });
        let done = move |req: Request| {
            if departed.get() {
                departed_write_done(client.as_ref());
            } else {
                deliver(req);
            }
        };
        self.write = Some(store::call_with(operation, args, 60000, RequestOptions { tag, ..Default::default() }, done));
        self.repaint(cx);
    }

    /// C `screen_mcp_settings_form_save`.
    pub(crate) fn form_save(&mut self, cx: &Cx) {
        let operation = if self.id != 0.0 { "update_mcp_server" } else { "create_mcp_server" };
        if !self.account_current() || !self.shown || !self.can_save() || !mcp_settings_supported(operation) {
            return;
        }
        let body = match self.body_now() {
            Ok(body) => body,
            Err(why) => {
                self.error_text(cx, &why);
                return;
            }
        };
        if self.conflict
            && !app::confirm(
                "Replace newer MCP configuration?",
                "This server changed on core while you were editing. Saving replaces its current configuration with your draft. Cancel to keep editing or reload the current fields.",
                Some("Replace"),
                true,
            )
        {
            return;
        }
        self.write_call(cx, operation, body, ACT_SAVE);
    }

    fn toggle_repo(&mut self, cx: &Cx, repo: &str) {
        let had = self.selected(repo);
        let mut next = Json::array();
        for r in self.repos.items() {
            if r.str() != Some(repo) {
                next.push(r.clone());
            }
        }
        if !had {
            next.push(repo);
        }
        self.repos = next;
        self.changed(cx);
        self.repaint(cx);
    }

    fn toggled(&mut self, cx: &Cx) {
        self.changed(cx);
        self.repaint(cx);
    }

    /// C `detach_write`: the worker continues on core. Observe completion without retaining the form or its controls.
    fn detach_write(&mut self) {
        let Some(write) = self.write.take() else { return };
        self.write_departed.set(true);
        write.detach();
        self.uncertain = true;
        self.create_retry = false;
        self.read_error = false;
        self.error = Some("An action is still completing on core. Refresh status before repeating it.".to_string());
    }

    fn hide(&mut self) {
        self.poll.stop();
        self.read = None;
        self.detach_write();
        self.sign_in.clear();
        for (f, e) in self.edits.iter().enumerate() {
            let Some(e) = *e else { continue };
            if f == F_CALLBACK {
                set_text(e, "");
            }
            // SAFETY: hides our own child Edit.
            let _ = unsafe { ShowWindow(e, SW_HIDE) };
        }
    }
}

impl Screen for McpForm {
    fn destroy(&mut self, _cx: &Cx) {
        self.poll.stop();
        self.read = None;
        self.detach_write();
        for e in self.edits.iter_mut().filter_map(Option::take) {
            // SAFETY: our own child Edit.
            let _ = unsafe { DestroyWindow(e) };
        }
        self.sign_in.clear();
    }

    fn layout(&mut self, cx: &Cx, doc: &mut Doc) {
        self.form_layout(cx, doc);
    }

    fn header(&mut self, cx: &Cx, info: &mut HeaderInfo) {
        self.form_header(cx, info);
    }

    fn action(&mut self, cx: &Cx, action: i32, arg: isize, _pt: POINT) {
        if !self.shown || !self.account_current() {
            return;
        }
        if action == ACT_TAB && (0..3).contains(&arg) {
            self.tab = arg as usize;
            self.repaint(cx);
            if let Some(p) = cx.pane() {
                p.scroll_to_top();
            }
            return;
        }
        if action == ACT_FOCUS && (0..F_COUNT as isize).contains(&arg) {
            if let Some(e) = self.edits[arg as usize] {
                // SAFETY: focuses our own child Edit.
                let _ = unsafe { SetFocus(Some(e)) };
            }
            return;
        }
        if self.busy() {
            return;
        }
        match action {
            ACT_SAVE => self.form_save(cx),
            ACT_RELOAD => {
                if self.conflict
                    && app::confirm(
                        "Discard unsaved MCP changes?",
                        "Reload the latest server fields and discard this draft, including replacement secrets.",
                        Some("Reload"),
                        true,
                    )
                {
                    self.fill();
                    self.repaint(cx);
                }
            }
            ACT_DELETE => {
                if self.id != 0.0
                    && mcp_settings_supported("delete_mcp_server")
                    && app::confirm("Delete MCP server?", "Assigned sessions will lose these tools on their next turn.", Some("Delete"), true)
                {
                    self.write_call(cx, "delete_mcp_server", Json::object(), ACT_DELETE);
                }
            }
            ACT_TRANSPORT => {
                self.stdio = !self.stdio;
                self.toggled(cx);
            }
            ACT_ENABLED => {
                self.enabled = !self.enabled;
                self.toggled(cx);
            }
            ACT_ALL => {
                self.all = !self.all;
                self.toggled(cx);
            }
            ACT_REDIRECT => {
                self.loopback = !self.loopback;
                self.toggled(cx);
            }
            ACT_REPO => {
                let repo = if arg < 0 {
                    self.repos.at((-arg - 1) as usize).dup_str()
                } else {
                    settings_project_rows().at(arg as usize).get("repo").dup_str()
                };
                if let Some(repo) = repo {
                    self.toggle_repo(cx, &repo);
                }
            }
            ACT_SECRET => {
                if (0..3).contains(&arg) {
                    let i = arg as usize;
                    self.secrets[i] = next_mode(self.secrets[i]);
                    self.toggled(cx);
                }
            }
            ACT_CONNECT | ACT_SIGN_IN => {
                if self.id != 0.0 && !self.dirty && !self.uncertain && mcp_settings_supported("connect_mcp_server") {
                    let mut body = Json::object();
                    body.set_bool("signIn", action == ACT_SIGN_IN);
                    self.write_call(cx, "connect_mcp_server", body, action);
                }
            }
            ACT_BROWSER => {
                if !self.dirty
                    && let Some(url) = self.sign_in.url.clone().filter(|_| !self.sign_in.blocked)
                {
                    open_sign_in(&url);
                }
            }
            ACT_FINISH
                if self.id != 0.0
                    && !self.dirty
                    && !self.uncertain
                    && self.sign_in.can_finish()
                    && mcp_settings_supported("finish_mcp_sign_in") =>
            {
                let url = edit_text(self.edits[F_CALLBACK]);
                let trim = strutil::trim(&url).to_string();
                if !mcp_callback_url(&trim) {
                    self.error_text(cx, "Paste the complete callback URL with state and code (or provider error).");
                    return;
                }
                let mut body = Json::object();
                body.set("url", trim);
                self.write_call(cx, "finish_mcp_sign_in", body, ACT_FINISH);
            }
            _ => {}
        }
    }

    fn command(&mut self, cx: &Cx, id: i32, code: i32, _control: HWND) {
        let f = id - ID_FIELD;
        if (0..F_CALLBACK as i32).contains(&f) && code == EN_CHANGE && !self.busy() {
            self.changed(cx);
        }
    }

    fn place(&mut self, cx: &Cx, content: &RECT, scroll_y: i32) {
        self.form_place(cx, content, scroll_y);
    }

    fn visible(&mut self, cx: &Cx, shown: bool) {
        self.shown = shown;
        if shown && self.account_current() {
            self.ensure_controls(cx);
            if let Some(pane) = cx.pane() {
                self.poll.start(&pane, TIMER_STATUS, 5000);
            }
            self.load(cx);
        } else {
            self.hide();
        }
    }

    fn timer(&mut self, cx: &Cx, id: usize) {
        if !self.account_current() {
            self.shown = false;
            self.hide();
            self.repaint(cx);
            return;
        }
        if self.poll.fired(id) {
            if self.busy() || (self.id == 0.0 && !self.uncertain) {
                self.poll.finished(false, -1.0);
            } else {
                self.load(cx);
            }
        }
    }

    fn refresh(&mut self, cx: &Cx) {
        self.read = None;
        self.load(cx);
    }

    fn can_leave(&mut self, _cx: &Cx) -> bool {
        !self.dirty || app::confirm("Discard unsaved MCP changes?", "The edited server fields have not been saved.", Some("Discard"), true)
    }
}
