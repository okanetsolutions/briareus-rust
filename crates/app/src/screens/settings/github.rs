//! Port of app/screen_settings_github.c: one GitHub account's form, saved through /settings/github/accounts. The
//! token is write-only: it lives only in its password box and the request that sends it, and the server's row only
//! says whether one is stored (`hasToken`). The form belongs to the connection and device it was opened on, and is
//! frozen (no save, no delete, no edits) once either changes.
//!
//! Its parts follow the C files: `github_internal` (the state and the shared boxes), `github_view` (fields, body,
//! layout, header) and `github_list` (the sidebar's list, and whether the form is current).

use super::github_internal::*;
use super::github_list::{github_changed_list, github_form_id};
use super::internal::*;
use super::repos::repos_same;
use super::{settings_select_id, ssh_row_id, store_client, store_device};
use crate::app;
use crate::doc::Doc;
use crate::screens::{Cx, HeaderInfo, Screen, ScreenRef};
use crate::store::{self, Request};
use briareus_core::api::ApiErrorKind;
use briareus_core::json::Json;
use std::cell::Cell;
use std::rc::Rc;
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::UI::WindowsAndMessaging::DestroyWindow;

impl GithubForm {
    pub(crate) fn busy(&self) -> bool {
        store::is_pending(&self.req_save) || store::is_pending(&self.req_delete)
    }

    /// Whether the form holds a change not saved yet, for the dot after the tab's title.
    pub(crate) fn form_changed(&self) -> bool {
        if !repos_same(&self.repos, self.row.get("repos"), ReposMatch::IgnoreCase) {
            return true;
        }
        (0..GH_COUNT).any(|f| self.edits[f].is_some_and(|e| edit_text(e) != super::github_view::field_text(&self.row, f)))
    }

    /// Something was edited (C `screen_settings_github_changed`).
    pub(crate) fn changed(&mut self, cx: &Cx) {
        if self.filling {
            return;
        }
        if !self.dirty {
            self.dirty = true;
            cx.header_changed();
        }
        let changed = self.form_changed();
        if changed != self.tab_dot {
            self.tab_dot = changed;
            cx.relayout();
        }
    }

    // MARK: Saving, deleting

    fn show_error(&mut self, cx: &Cx, text: String) {
        self.error = Some(text);
        cx.relayout();
        cx.header_changed();
        if let Some(pane) = cx.pane() {
            pane.scroll_to_top();
        }
    }

    fn write_error(&mut self, cx: &Cx, req: &Request) {
        let mut text = None;
        if req.ok {
            text = Some("The server returned an unexpected response. It may still have been saved; refresh before trying again.".to_string());
        } else if req.error.as_ref().is_some_and(|e| e.kind == ApiErrorKind::Http && (e.status == 502 || e.status == 503) && e.has_server_message)
            && req.args.get("token").str_nonempty().is_some()
        {
            // Only the server's token verification failure confirms that nothing was saved.
            store::request_error_into(&mut text, req);
        } else {
            store::request_write_error_into(&mut text, req);
        }
        self.show_error(cx, text.unwrap_or_default());
    }

    fn save_done(&mut self, cx: &Cx, req: Request) {
        self.controls(cx);
        // C also checks `req->client != s->client`: the save was sent only while the form was current, so the
        // connection check covers it.
        if !self.current() {
            return;
        }
        let row = if req.ok { req.result.as_ref().map(|r| r.get("account").clone()) } else { None }.unwrap_or_default();
        if !row.is_object() || ssh_row_id(&row) == 0.0 {
            self.write_error(cx, &req);
            return;
        }
        // Only a successful reply replaces the draft and clears the write-only token.
        self.row = row;
        self.row.remove("token");
        self.error = None;
        self.id = ssh_row_id(&self.row);
        self.form_id = github_form_id(self.id);
        // TODO(settings): set_id — the C renames the screen's id here (settings-github:new -> settings-github:<id>).
        settings_select_id(Some(&self.form_id));
        self.fill();
        cx.relayout();
        cx.header_changed();
        github_changed_list();
    }

    /// Sends the form (C `screen_settings_github_save`); Ctrl+S and the header's Save.
    pub(crate) fn save(&mut self, cx: &Cx) {
        // C returns while its own confirmation is up (`modal`); a busy Rust screen is never re-entered.
        if !self.current() {
            return;
        }
        let operation = if self.id != 0.0 { "update_github_account" } else { "create_github_account" };
        if self.busy() || !store::supports(operation) {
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
        self.req_save = Some(store::call(operation, body, 0, cx.deliver(|s: &mut GithubForm, cx, req| s.save_done(cx, req))));
        self.controls(cx);
        cx.header_changed();
    }

    fn delete_done(&mut self, cx: &Cx, req: Request) {
        self.controls(cx);
        if !self.current() {
            return;
        }
        if !req.ok || !req.result.as_ref().is_some_and(|r| r.get("ok").bool_is(true)) {
            self.write_error(cx, &req);
            return;
        }
        self.dirty = false;
        github_changed_list();
        let Some(pane) = cx.pane() else { return };
        if pane.top().as_ref() != Some(cx.screen()) {
            return;
        }
        if pane.root().as_ref() != Some(cx.screen()) {
            pane.pop();
        } else if app::detail_pane().as_ref() == Some(&pane) {
            app::clear_detail();
        } else {
            pane.set_root(None);
        }
    }

    fn delete(&mut self, cx: &Cx) {
        if !self.current() || !store::supports("delete_github_account") {
            return;
        }
        if self.id == 0.0 || self.busy() {
            return;
        }
        let name = self.row.get("label").str_nonempty().unwrap_or("this GitHub account");
        let title = format!("Delete {name}?");
        let ok = app::confirm(
            &title,
            "Assigned projects fall back to GITHUB_TOKEN, or fail until reassigned if no server default token is available.",
            Some("Delete"),
            true,
        );
        // Destroyed while the confirmation was up (C `retired`): its destroy runs once this returns.
        if !cx.screen().is_live() || !ok || !self.current() {
            return;
        }
        let mut args = Json::object();
        args.set_num("id", self.id);
        self.req_delete = Some(store::call("delete_github_account", args, 0, cx.deliver(|s: &mut GithubForm, cx, req| s.delete_done(cx, req))));
        self.controls(cx);
        cx.header_changed();
    }

    // MARK: The screen

    fn release(&mut self) {
        self.filling = true;
        for edit in self.edits.iter_mut() {
            if let Some(e) = edit.take() {
                // The token leaves the edit control's memory with the form.
                set_edit_text(e, "");
                // SAFETY: our own child Edit; its subclass frees its data on WM_NCDESTROY.
                unsafe {
                    let _ = DestroyWindow(e);
                }
            }
        }
    }
}

impl FieldForm for GithubForm {
    const COUNT: usize = GH_COUNT;
    fn field_edit(&self, f: usize) -> Option<HWND> {
        self.edits.get(f).copied().flatten()
    }
    fn save_form(&mut self, cx: &Cx) {
        self.save(cx);
    }
}

impl Screen for GithubForm {
    fn destroy(&mut self, _cx: &Cx) {
        self.req_save = None;
        self.req_delete = None;
        // C defers the release while a confirmation is up (`modal`/`retired`); a Rust screen's destroy already waits
        // for its running callback to return.
        self.release();
    }

    fn layout(&mut self, _cx: &Cx, doc: &mut Doc) {
        self.layout_form(doc);
    }

    fn header(&mut self, _cx: &Cx, info: &mut HeaderInfo) {
        self.header_form(info);
    }

    fn place(&mut self, cx: &Cx, content: &RECT, scroll_y: i32) {
        place_boxes(cx, &self.edits, &self.rects, &self.laid, &mut self.clipped, self.shown, content, scroll_y);
    }

    fn action(&mut self, cx: &Cx, action: i32, arg: isize, _pt: POINT) {
        match action {
            ACT_GITHUB_SAVE => self.save(cx),
            ACT_GITHUB_DELETE => self.delete(cx),
            ACT_GITHUB_REPO if arg >= 0 => self.toggle_repo(cx, arg as usize),
            ACT_GITHUB_FOCUS if arg >= 0 => focus(self.field_edit(arg as usize)),
            _ => {}
        }
    }

    fn command(&mut self, cx: &Cx, id: i32, code: i32, _control: HWND) {
        let Some(f) = usize::try_from(id - ID_GITHUB_FIELD).ok().filter(|&f| f < GH_COUNT) else { return };
        let Some(edit) = self.edits[f] else { return };
        match code {
            EN_CHANGE => {
                if self.filling {
                    return;
                }
                let mut text = edit_text(edit);
                let news = self.known.changed(f, &text);
                briareus_core::ssh_settings::wipe_string(&mut text);
                // What the form put there itself (see `KnownText`).
                if news {
                    self.changed(cx);
                }
            }
            EN_SETFOCUS => {
                self.focused.set(f as isize);
                focus_scroll(cx, &self.rects[f]);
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
            if let Some(f) = self.focus_first.take() {
                focus(self.edits[f]);
            }
        } else {
            hide_boxes(&self.edits);
        }
    }

    fn can_leave(&mut self, cx: &Cx) -> bool {
        // C refuses while its own confirmation is up (`modal`); a Rust screen asked from inside its running callback
        // is never asked again (the pane treats it as the one navigating).
        if !self.dirty {
            return true;
        }
        let name = self.row.get("label").str_nonempty().unwrap_or("this GitHub account");
        let message = if self.id != 0.0 {
            format!("The changes to {name} have not been saved.")
        } else {
            "The new GitHub account has not been saved.".to_string()
        };
        let leave = app::confirm("Discard unsaved changes?", &message, Some("Discard"), true);
        // Destroyed while the confirmation was up (C `retired`): its destroy runs once this returns.
        if !cx.screen().is_live() {
            return true;
        }
        if leave {
            self.dirty = false;
        }
        leave
    }
}

/// One GitHub account's settings (C `screen_settings_github_settings_screen_new`); a `Null` argument counts as none.
pub fn github_settings_screen_new(row: Option<&Json>, defaults: Option<&Json>) -> ScreenRef {
    let mut form_row = match (row, defaults) {
        (Some(r), _) if r.is_object() => r.clone(),
        (_, Some(d)) if d.is_object() => d.clone(),
        _ => Json::object(),
    };
    form_row.remove("token");
    let id = ssh_row_id(&form_row);
    let form_id = github_form_id(id);
    let mut form = GithubForm {
        row: form_row,
        repos: Json::array(),
        id,
        form_id: form_id.clone(),
        edits: [None; GH_COUNT],
        rects: [RECT::default(); GH_COUNT],
        laid: [false; GH_COUNT],
        clipped: [false; GH_COUNT],
        req_save: None,
        req_delete: None,
        client: store_client(),
        device: store_device(),
        dirty: false,
        filling: false,
        shown: false,
        tab_dot: false,
        focused: Rc::new(Cell::new(-1)),
        // The token is required only for a new account.
        focus_first: (id == 0.0).then_some(GH_TOKEN),
        error: None,
        known: KnownText::default(),
    };
    form.fill();
    ScreenRef::new(Some(&form_id), form)
}
