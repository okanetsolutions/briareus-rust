//! Port of app/screen_settings_ssh.c: one SSH server's settings form (C `SshForm`), saved through
//! /settings/ssh/servers. Its passwords are write-only: their drafts live in [`SshSecrets`], erased when replaced or
//! dropped, and never in the form's row. Its database login is read back through …/db-credentials (username only).
//!
//! The form's other parts follow the C files: `ssh_body` (the body a save sends), `ssh_fields` (the native boxes,
//! filling and measuring them, the pickers), `ssh_secrets` (the password boxes) and `ssh_view` (layout and header).

use super::internal::*;
use super::{
    SettingsScreen, current as settings_current, is_store_client, loading, set_g_ssh_tab, settings_project_rows, settings_select_id,
    ssh_form_id, ssh_row_id, store_client, store_device,
};
use crate::app;
use crate::doc::Doc;
use crate::screens::{Cx, HeaderInfo, Screen, ScreenRef};
use crate::store::{self, Request, Slot};
use briareus_core::api::ApiClient;
use briareus_core::json::Json;
use briareus_core::ssh_settings::{SSH_SECRET_COUNT, SSH_SECRET_KEYS, SshSecrets, ssh_secrets_scrub, wipe_string};
use std::cell::Cell;
use std::collections::hash_map::RandomState;
use std::hash::BuildHasher;
use std::rc::Rc;
use std::sync::Arc;
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows::Win32::UI::WindowsAndMessaging::{DestroyWindow, SW_HIDE, ShowWindow};

pub(crate) const ES_PASSWORD: u32 = 0x0020;
pub(crate) const ES_AUTOHSCROLL: u32 = 0x0080;
pub(crate) const ES_NUMBER: u32 = 0x2000;
pub(crate) const EN_SETFOCUS: i32 = 0x0100;
pub(crate) const EN_KILLFOCUS: i32 = 0x0200;
pub(crate) const EN_CHANGE: i32 = 0x0300;
pub(crate) const EM_SETSEL: u32 = 0x00B1;
pub(crate) const EM_SETLIMITTEXT: u32 = 0x00C5;
pub(crate) const EM_SETCUEBANNER: u32 = 0x1501;

/// An SSH server's form (C `SshForm`).
pub struct SshForm {
    /// What the form was filled from: the saved row, the defaults, or a clone's values; never a password.
    pub(crate) row: Json,
    /// 0 until the server is saved.
    pub(crate) id: f64,
    pub(crate) edits: [Option<HWND>; S_COUNT],
    pub(crate) rects: [RECT; S_COUNT],
    pub(crate) laid: [bool; S_COUNT],
    pub(crate) clipped: [bool; S_COUNT],
    /// Available to sessions on this project.
    pub(crate) enabled: bool,
    pub(crate) picks: [Option<String>; SP_COUNT],
    pub(crate) req_save: Slot,
    pub(crate) req_delete: Slot,
    pub(crate) req_login: Slot,
    req_monitor: Slot,
    pub(crate) monitor_config: Option<String>,
    pub(crate) dirty: bool,
    pub(crate) filling: bool,
    pub(crate) shown: bool,
    pub(crate) tab_dot: bool,
    /// The box with the focus, -1 for none; shared with the boxes' paint, which draws its border.
    pub(crate) focused: Rc<Cell<isize>>,
    pub(crate) focus_first: Option<usize>,
    pub(crate) error: Option<String>,
    /// The tab whose field the last refused save was about.
    pub(crate) error_tab: usize,
    pub(crate) secrets: SshSecrets,
    /// The connection owning this form and its drafts.
    pub(crate) account: Option<Arc<ApiClient>>,
    pub(crate) device: Option<String>,
    pub(crate) revision: u64,
    pub(crate) sent_revision: u64,
    pub(crate) sent_secrets: [u64; SSH_SECRET_COUNT],
    pub(crate) db_revision: u64,
    pub(crate) sent_db_revision: u64,
    /// The stored database username, as read back; `None` until known.
    pub(crate) db_user: Option<String>,
    /// Why it could not be read back.
    pub(crate) login_error: Option<String>,
    /// A hash of each box's text as last filled or seen. A box's change notice arrives after the callback that filled
    /// it (the pane defers it while the form is busy, where the C ignored it synchronously under `filling`), so a
    /// notice whose text is what the box already held is no edit. Hashes, so no password is kept a second time.
    pub(crate) known: [u64; S_COUNT],
    hasher: RandomState,
}

impl SshForm {
    pub(crate) fn text_hash(&self, text: &str) -> u64 {
        self.hasher.hash_one(text)
    }

    fn show_error(&mut self, cx: &Cx, text: String) {
        self.error = Some(text);
        set_g_ssh_tab(self.error_tab);
        cx.relayout();
        cx.header_changed();
        if let Some(pane) = cx.pane() {
            pane.scroll_to_top();
        }
    }

    // MARK: Saving, cloning, deleting

    fn save_done(&mut self, cx: &Cx, mut req: Request) {
        // C also checks `req->client != s->account`: a save is sent only while the form is current, on its account.
        if !self.current() {
            ssh_secrets_scrub(&mut req.args);
            return;
        }
        let row = if req.ok { req.result.as_ref().map(|r| r.get("server").clone()) } else { None }.unwrap_or_default();
        let saved_id = ssh_row_id(&row);
        if !row.is_object() || saved_id <= 0.0 || (self.id != 0.0 && saved_id != self.id) {
            let text = if req.outcome_unknown() || req.ok {
                "The save outcome is unknown. Your draft is retained; check the server before saving again."
            } else {
                "The server refused the save. Your draft is retained."
            };
            self.error_tab = super::g_ssh_tab();
            self.show_error(cx, text.to_string());
            ssh_secrets_scrub(&mut req.args);
            return;
        }
        // The server's word on what was saved: an empty label is now user@host:port, and a new server has an id.
        // The username just sent is now the stored one; a server without a login has none.
        let has_login = row.get("hasDbCredentials").bool_is(true);
        if !has_login {
            self.db_user = Some(String::new());
        } else if let Some(sent) = req.args.get("dbUsername").str() {
            self.db_user = Some(sent.to_string());
        } else if self.db_user.is_none() && self.id == 0.0 {
            self.db_user = Some(String::new());
        }
        let confirmed = self.secrets.saved(&row, &req.args, self.sent_secrets);
        self.row = row.clone();
        if self.row.get("monitoringEnabled").bool_is(false) || self.row.get("enabled").bool_is(false) {
            self.clear_monitor_config();
        }
        for key in SSH_SECRET_KEYS {
            self.row.remove(key);
        }
        self.error = None;
        self.id = ssh_row_id(&row);
        let id = ssh_form_id(self.id);
        cx.screen().set_id(&id);
        settings_select_id(Some(&id));
        if has_login
            && req.args.get("dbPassword").str_nonempty().is_some()
            && self.db_revision == self.sent_db_revision
            && let Some(edit) = self.edits[S_DBPASS]
        {
            self.filling = true;
            super::ssh_secrets::set_secret(edit, "");
            self.known[S_DBPASS] = self.text_hash("");
            self.filling = false;
        }
        if self.revision == self.sent_revision {
            self.fill();
        } else {
            self.secret_controls();
        }
        self.dirty = self.form_changed();
        if !confirmed {
            self.show_error(
                cx,
                "The response did not confirm the password change. Your draft is retained; check the server before saving again."
                    .to_string(),
            );
        }
        // A server that answers without the login's fields did not keep it: say so rather than show an empty form as
        // saved.
        let sent_login = req.args.get("dbUsername").str().is_some() || req.args.get("dbPassword").str().is_some();
        let has = row.get("hasDbCredentials");
        if sent_login && !has.bool_is(true) && !has.bool_is(false) {
            self.error_tab = ST_DATABASE;
            self.show_error(
                cx,
                "The server saved the SSH server but not its database login: it does not store database logins yet. Update the Briareus server."
                    .to_string(),
            );
        }
        ssh_secrets_scrub(&mut req.args);
        cx.relayout();
        cx.header_changed();
        loading::settings_ssh_changed();
    }

    /// Sends the form (C `screen_settings_ssh_save`); Ctrl+S and the header's Save.
    pub(crate) fn save(&mut self, cx: &Cx) {
        if !self.current() {
            return;
        }
        let operation = if self.id != 0.0 { "update_ssh_server" } else { "create_ssh_server" };
        if self.write_pending() || !store::supports(operation) {
            return;
        }
        let mut body = match self.body() {
            Ok(body) => body,
            Err(why) => {
                self.show_error(cx, why);
                return;
            }
        };
        if self.id != 0.0 {
            body.set_num("id", self.id);
        }
        self.sent_revision = self.revision;
        self.sent_db_revision = self.db_revision;
        self.sent_secrets = self.secrets.revisions();
        self.req_save = Some(store::call(operation, body, 0, cx.deliver(|s: &mut SshForm, cx, req| s.save_done(cx, req))));
        cx.header_changed();
    }

    fn delete_done(&mut self, cx: &Cx, req: Request) {
        if !req.ok {
            self.error_tab = super::g_ssh_tab();
            self.show_error(cx, req.error_text());
            return;
        }
        self.dirty = false;
        app::clear_detail();
        loading::settings_ssh_changed();
    }

    fn delete(&mut self, cx: &Cx) {
        if self.id == 0.0 || self.write_pending() {
            return;
        }
        let name = self.row.get("label").str_nonempty().unwrap_or("this SSH server");
        let title = format!("Delete {name}?");
        if !app::confirm(&title, "Sessions lose access through the SSH tool and pending approvals are cancelled.", Some("Delete"), true) {
            return;
        }
        let mut args = Json::object();
        args.set_num("id", self.id);
        self.req_delete = Some(store::call("delete_ssh_server", args, 0, cx.deliver(|s: &mut SshForm, cx, req| s.delete_done(cx, req))));
        cx.header_changed();
    }

    pub(crate) fn write_pending(&self) -> bool {
        store::is_pending(&self.req_save) || store::is_pending(&self.req_delete) || store::is_pending(&self.req_monitor)
    }

    pub(crate) fn monitor_offered(&self, operation: &str) -> bool {
        self.id > 0.0 && store::with_store(|s| s.device.permission == "admin") && store::supports(operation)
    }

    fn clear_monitor_config(&mut self) {
        if let Some(mut config) = self.monitor_config.take() {
            wipe_string(&mut config);
        }
    }

    fn change_monitor(&mut self, cx: &Cx, issue: bool) {
        let (operation, title, message, button) = if issue {
            ("issue_ssh_monitor_token", "Enable or rotate monitoring?",
             "This creates a monitoring credential for the saved server. The previous token stops working immediately.", "Issue token")
        } else {
            ("revoke_ssh_monitor_token", "Revoke monitoring?",
             "This invalidates the monitor token and stops accepting new resource samples from this server.", "Revoke")
        };
        if self.write_pending() || !self.monitor_offered(operation) || !app::confirm(title, message, Some(button), true) {
            return;
        }
        if !cx.screen().is_live() || !self.shown || !self.current() || !self.monitor_offered(operation) {
            return;
        }
        self.clear_monitor_config();
        self.error = None;
        let mut args = Json::object();
        args.set_num("id", self.id);
        self.req_monitor = Some(store::call(operation, args, 0, cx.deliver(move |s: &mut SshForm, cx, req: Request| {
            s.req_monitor = None;
            if !s.current() || !s.monitor_offered(operation) {
                return;
            }
            let result = req.result.as_ref().unwrap_or(&Json::Null);
            if !req.ok {
                store::request_write_error_into(&mut s.error, &req);
            } else if issue && result.get("serverId").num() == Some(s.id)
                && result.get("token").str_nonempty().is_some() && result.get("endpoint").str_nonempty().is_some()
            {
                const CONFIG_KEYS: [&str; 5] = ["serverId", "endpoint", "token", "intervalSeconds", "retentionHours"];
                let fields: Vec<_> = CONFIG_KEYS.iter().map(|key| format!("  \"{key}\": {}", result.get(key).serialize(false))).collect();
                s.monitor_config = Some(format!("{{\n{}\n}}", fields.join(",\n")));
                s.row.set_bool("monitoringEnabled", true);
            } else if !issue && result.get("ok").bool_is(true) {
                s.row.set_bool("monitoringEnabled", false);
            } else {
                s.error = Some("The server did not confirm the monitoring change.".into());
            }
            if s.error.is_none() {
                loading::settings_ssh_changed();
            }
            if s.shown && let Some(error) = s.error.take() {
                s.error_tab = ST_SERVER;
                s.show_error(cx, error);
            } else {
                cx.relayout();
                cx.header_changed();
            }
        })));
        cx.relayout();
        cx.header_changed();
    }

    /// The form as a new, unsaved server (C `ssh_clone` up to `app_show_detail`); `None` when the form cannot be
    /// sent as it is, which it says.
    pub(crate) fn clone_screen(&mut self, cx: &Cx) -> Option<ScreenRef> {
        let mut copy = match self.body() {
            Ok(copy) => copy,
            Err(why) => {
                self.show_error(cx, why);
                return None;
            }
        };
        // The copy carries what the form holds now, saved or not, without the label that named this one. The
        // database username goes with it; a stored password is never read back, so only one typed here does.
        copy.set("label", "");
        if let Some(edit) = self.edits[S_DBUSER] {
            copy.set("dbUsername", briareus_core::strutil::trim(&edit_text(edit)));
        }
        self.dirty = false;
        let clone = ssh_settings_screen_new(Some(&copy), None);
        clone.with_as(|form: &mut SshForm, _| {
            form.secrets = self.secrets.clone_drafts();
            for key in SSH_SECRET_KEYS {
                form.row.remove(key);
            }
            form.dirty = form.secrets.changed();
            form.focus_first = Some(S_LABEL);
        });
        set_g_ssh_tab(ST_SERVER);
        ssh_secrets_scrub(&mut copy);
        if let Some(Json::String(text)) = copy.get_mut("dbPassword") {
            wipe_string(text);
        }
        Some(clone)
    }

    // MARK: The screen

    fn release(&mut self) {
        self.filling = true;
        for edit in self.edits.iter_mut() {
            if let Some(e) = edit.take() {
                set_edit_text(e, "");
                // SAFETY: our own child Edit; its subclass frees its data on WM_NCDESTROY.
                unsafe {
                    let _ = DestroyWindow(e);
                }
            }
        }
        // Dropping the drafts erases them.
        self.secrets = SshSecrets::default();
    }
}

impl Screen for SshForm {
    fn destroy(&mut self, _cx: &Cx) {
        self.req_save = None;
        self.req_delete = None;
        self.req_login = None;
        self.req_monitor = None;
        self.clear_monitor_config();
        // C defers the release while a leave confirmation is up (`modal`/`retired`); a Rust screen's destroy already
        // waits for its running callback to return.
        self.release();
    }

    fn layout(&mut self, cx: &Cx, doc: &mut Doc) {
        self.layout_form(cx, doc);
    }

    fn header(&mut self, _cx: &Cx, info: &mut HeaderInfo) {
        self.header_form(info);
    }

    fn place(&mut self, cx: &Cx, content: &RECT, scroll_y: i32) {
        self.place_edits(cx, content, scroll_y);
    }

    fn action(&mut self, cx: &Cx, action: i32, arg: isize, pt: POINT) {
        if !cx.screen().is_live() || !self.current() {
            return;
        }
        match action {
            ACT_SSH_SECRET => {
                self.secrets.toggle(arg as usize);
                self.secret_controls();
                self.changed(cx);
                cx.relayout();
            }
            ACT_SSH_SAVE => self.save(cx),
            ACT_SSH_CLONE => {
                if let Some(clone) = self.clone_screen(cx) {
                    app::show_detail(clone);
                }
            }
            ACT_SSH_DELETE => self.delete(cx),
            ACT_SSH_MONITOR_ISSUE => self.change_monitor(cx, true),
            ACT_SSH_MONITOR_REVOKE => self.change_monitor(cx, false),
            ACT_SSH_TOGGLE => {
                self.enabled = !self.enabled;
                self.changed(cx);
                cx.relayout();
            }
            ACT_SSH_PICK => {
                if (0..SP_COUNT as isize).contains(&arg) {
                    self.pick(cx, arg as usize, pt);
                }
            }
            ACT_SSH_FOCUS => {
                if let Some(edit) = usize::try_from(arg).ok().filter(|&f| f < S_COUNT).and_then(|f| self.edits[f]) {
                    // SAFETY: focuses our own child Edit.
                    unsafe {
                        let _ = SetFocus(Some(edit));
                    }
                }
            }
            ACT_SSH_TAB => {
                if !(0..ST_COUNT as isize).contains(&arg) {
                    return;
                }
                if self.focused.get() >= 0
                    && let Some(hwnd) = cx.hwnd()
                {
                    // SAFETY: focus moves to our own pane.
                    unsafe {
                        let _ = SetFocus(Some(hwnd));
                    }
                }
                set_g_ssh_tab(arg as usize);
                cx.relayout();
                if let Some(pane) = cx.pane() {
                    pane.scroll_to_top();
                }
            }
            _ => {}
        }
    }

    fn command(&mut self, cx: &Cx, id: i32, code: i32, _control: HWND) {
        let Some(f) = usize::try_from(id - ID_SSH_FIELD).ok().filter(|&f| f < S_COUNT) else { return };
        let Some(edit) = self.edits[f] else { return };
        match code {
            EN_CHANGE => {
                if self.filling {
                    return;
                }
                let secret = f == S_PASSWORD || f == S_SUDO_PASSWORD || f == S_DBPASS;
                let mut text = if secret { super::ssh_secrets::secret_text(edit) } else { edit_text(edit) };
                let hash = self.text_hash(&text);
                if hash == self.known[f] {
                    // What the form put there itself (see `known`).
                    wipe_string(&mut text);
                    return;
                }
                self.known[f] = hash;
                if f == S_DBPASS {
                    self.db_revision += 1;
                }
                if f == S_PASSWORD || f == S_SUDO_PASSWORD {
                    self.secrets.set(f - S_PASSWORD, &text);
                    self.secret_cues();
                }
                wipe_string(&mut text);
                self.changed(cx);
            }
            EN_SETFOCUS => {
                self.focused.set(f as isize);
                if let Some(pane) = cx.pane() {
                    let content = pane.content_rect();
                    let (top, bottom, y) = (self.rects[f].top - crate::theme::px(40), self.rects[f].bottom + crate::theme::px(16), pane.scroll_y());
                    if top < y || bottom > y + (content.bottom - content.top) {
                        pane.scroll_to(top);
                    }
                    pane.repaint();
                }
            }
            EN_KILLFOCUS => {
                if self.focused.get() == f as isize {
                    self.focused.set(-1);
                }
                if let Some(pane) = cx.pane() {
                    pane.repaint();
                }
            }
            _ => {}
        }
    }

    fn key(&mut self, cx: &Cx, vk: u32, ctrl: bool, _shift: bool) -> bool {
        if ctrl && vk == u32::from(b'S') {
            self.save(cx);
            return true;
        }
        false
    }

    fn visible(&mut self, cx: &Cx, shown: bool) {
        self.shown = shown;
        if shown {
            self.ensure_controls(cx);
            self.load_login(cx);
            if let Some(f) = self.focus_first.take()
                && let Some(edit) = self.edits[f]
            {
                // SAFETY: focuses our own child Edit.
                unsafe {
                    let _ = SetFocus(Some(edit));
                }
            }
        } else {
            self.clear_monitor_config();
            for edit in self.edits.iter().flatten() {
                // SAFETY: hides our own child Edit.
                unsafe {
                    let _ = ShowWindow(*edit, SW_HIDE);
                }
            }
        }
    }

    fn can_leave(&mut self, cx: &Cx) -> bool {
        if store::is_pending(&self.req_monitor) {
            return false;
        }
        // C refuses while its own confirmation is up (`modal`); a Rust screen asked from inside its running callback is
        // never asked again (the pane treats it as the one navigating).
        if !self.dirty {
            return true;
        }
        let name = self.row.get("label").str_nonempty().unwrap_or("this SSH server");
        let message = if self.id != 0.0 {
            format!("The changes to {name} have not been saved.")
        } else {
            "The new SSH server has not been saved.".to_string()
        };
        let leave = app::confirm("Discard unsaved changes?", &message, Some("Discard"), true);
        // Destroyed while the confirmation was up: its destroy runs once this returns (C `retired`).
        if !cx.screen().is_live() {
            return true;
        }
        if leave {
            self.secrets = SshSecrets::new(&self.row, &Json::Null, false);
            self.secret_controls();
            self.dirty = false;
        }
        leave
    }
}

/// One SSH server's settings (C `screen_settings_ssh_settings_screen_new`); a `Null` argument counts as none.
pub fn ssh_settings_screen_new(row: Option<&Json>, defaults: Option<&Json>) -> ScreenRef {
    let row = row.filter(|r| !r.is_null());
    let mut form_row = match (row, defaults) {
        (Some(r), _) if r.is_object() => r.clone(),
        (_, Some(d)) if d.is_object() => d.clone(),
        _ => Json::object(),
    };
    let id = ssh_row_id(&form_row);
    // The rows the sidebar read are asked for below, once the form exists: the sidebar may be the one opening it.
    let secrets = SshSecrets::new(&form_row, &Json::Null, id == 0.0);
    ssh_secrets_scrub(&mut form_row);
    for key in SSH_SECRET_KEYS {
        form_row.remove(key);
    }
    let mut focus_first = None;
    if id == 0.0 {
        // A new server starts on the first project, as the web's form does, and where its label is typed.
        if form_row.get("repo").str_nonempty().is_none()
            && let Some(rows) = settings_project_rows()
            && let Some(first) = rows.at(0).get("repo").str_nonempty()
        {
            form_row.set("repo", first);
        }
        if !form_row.has_key("port") {
            form_row.set_num("port", 22.0);
        }
        if row.is_none() {
            focus_first = Some(S_LABEL);
            set_g_ssh_tab(ST_SERVER);
        }
    }
    let hasher = RandomState::new();
    let empty = hasher.hash_one("");
    let mut form = SshForm {
        row: form_row,
        id,
        edits: [None; S_COUNT],
        rects: [RECT::default(); S_COUNT],
        laid: [false; S_COUNT],
        clipped: [false; S_COUNT],
        enabled: true,
        picks: Default::default(),
        req_save: None,
        req_delete: None,
        req_login: None,
        req_monitor: None,
        monitor_config: None,
        dirty: false,
        filling: false,
        shown: false,
        tab_dot: false,
        focused: Rc::new(Cell::new(-1)),
        focus_first,
        error: None,
        error_tab: ST_SERVER,
        secrets,
        account: store_client(),
        device: store_device(),
        revision: 0,
        sent_revision: 0,
        sent_secrets: [0; SSH_SECRET_COUNT],
        db_revision: 0,
        sent_db_revision: 0,
        db_user: None,
        login_error: None,
        known: [empty; S_COUNT],
        hasher,
    };
    form.fill();
    let screen = ScreenRef::new(Some(&ssh_form_id(id)), form);
    if id == 0.0
        && let Some(settings) = settings_current()
    {
        // At once when the sidebar is idle, else as soon as its running callback (the ＋ New that opened this) returns.
        let weak = screen.downgrade();
        settings.call(move |s, _| {
            let Some(s) = s.as_any_mut().downcast_mut::<SettingsScreen>() else { return };
            let Some(form) = weak.upgrade() else { return };
            // The sidebar's state is read now; the form takes it as soon as it is free. New forms infer each password
            // from the other servers' rows read on this connection (`Null` when not read here).
            let current = s.ssh_loaded && is_store_client(&s.ssh_account) && s.ssh_device == store_device();
            let rows = if current { loading::ssh_rows(s).clone() } else { Json::Null };
            form.call(move |f, cx| {
                if let Some(f) = f.as_any_mut().downcast_mut::<SshForm>() {
                    let offered = SshSecrets::new(&f.row, &rows, f.id == 0.0);
                    for i in 0..SSH_SECRET_COUNT {
                        f.secrets.fields[i].offered = offered.fields[i].offered;
                    }
                    cx.relayout();
                }
            });
        });
    }
    screen
}
