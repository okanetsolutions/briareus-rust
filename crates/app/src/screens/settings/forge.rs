//! Port of app/screen_settings_forge.c: one Laravel Forge account's form, saved through /settings/forge/accounts. Its
//! token is write-only: the server never sends it back, so its box starts empty and a save with it empty keeps the
//! stored one. The layout, header and boxes are in `forge_view`.

use super::github_internal::{EN_CHANGE, EN_KILLFOCUS, EN_SETFOCUS, FieldForm, KnownText, focus, focus_scroll, hide_boxes, place_boxes};
use super::internal::*;
use super::loading::settings_forge_changed;
use super::repos::repos_same;
use super::{forge_form_id, settings_select_id, ssh_row_id};
use crate::app;
use crate::doc::Doc;
use crate::screens::{Cx, HeaderInfo, Screen, ScreenRef};
use crate::store::{self, Request, Slot};
use briareus_core::json::Json;
use std::cell::Cell;
use std::rc::Rc;
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::UI::WindowsAndMessaging::DestroyWindow;

/// A Forge account's form (C `ForgeForm`).
pub struct ForgeForm {
    /// What the form was filled from: the saved row or the defaults.
    pub(crate) row: Json,
    /// 0 until the account is saved.
    pub(crate) id: f64,
    /// What the C keeps as the screen's id (`settings-forge:new`, then `settings-forge:<id>`); the `ScreenRef`'s own id
    /// is fixed at creation.
    pub(crate) form_id: String,
    pub(crate) edits: [Option<HWND>; G_COUNT],
    pub(crate) rects: [RECT; G_COUNT],
    pub(crate) laid: [bool; G_COUNT],
    pub(crate) clipped: [bool; G_COUNT],
    /// The projects ticked, as `owner/name`.
    pub(crate) repos: Json,
    pub(crate) req_save: Slot,
    pub(crate) req_delete: Slot,
    pub(crate) dirty: bool,
    pub(crate) filling: bool,
    pub(crate) shown: bool,
    pub(crate) tab_dot: bool,
    /// The box with the focus, -1 for none; shared with the boxes' paint.
    pub(crate) focused: Rc<Cell<isize>>,
    pub(crate) focus_first: Option<usize>,
    pub(crate) error: Option<String>,
    /// What each box held when last filled or seen.
    pub(crate) known: KnownText<G_COUNT>,
}

impl ForgeForm {
    pub(crate) fn busy(&self) -> bool {
        store::is_pending(&self.req_save) || store::is_pending(&self.req_delete)
    }

    /// Whether the form holds a change not saved yet, for the dot after the tab's title.
    pub(crate) fn form_changed(&self) -> bool {
        if !repos_same(&self.repos, self.row.get("repos"), ReposMatch::Exact) {
            return true;
        }
        (0..G_COUNT).any(|f| self.edits[f].is_some_and(|e| edit_text(e) != super::forge_view::field_text(&self.row, f)))
    }

    /// Something was edited (C `screen_settings_forge_changed`).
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

    fn save_done(&mut self, cx: &Cx, req: Request) {
        let row = if req.ok { req.result.as_ref().map(|r| r.get("account").clone()) } else { None }.unwrap_or_default();
        if !row.is_object() {
            self.show_error(cx, req.error_or_unexpected());
            return;
        }
        // The server's word on what was saved: an empty label is now the organization, and a new account has an id.
        self.row = row;
        self.error = None;
        self.id = ssh_row_id(&self.row);
        self.form_id = forge_form_id(self.id);
        // TODO(settings): set_id — the C renames the screen's id here (settings-forge:new -> settings-forge:<id>).
        settings_select_id(Some(&self.form_id));
        self.fill();
        cx.relayout();
        cx.header_changed();
        settings_forge_changed();
    }

    /// Sends the form (C `screen_settings_forge_save`); Ctrl+S and the header's Save.
    pub(crate) fn save(&mut self, cx: &Cx) {
        let operation = if self.id != 0.0 { "update_forge_account" } else { "create_forge_account" };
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
        self.req_save = Some(store::call(operation, body, 0, cx.deliver(|s: &mut ForgeForm, cx, req| s.save_done(cx, req))));
        cx.header_changed();
    }

    fn delete_done(&mut self, cx: &Cx, req: Request) {
        if !req.ok {
            self.show_error(cx, req.error_text());
            return;
        }
        self.dirty = false;
        app::clear_detail();
        settings_forge_changed();
    }

    fn delete(&mut self, cx: &Cx) {
        if self.id == 0.0 || self.busy() {
            return;
        }
        let name = self.row.get("label").str_nonempty().unwrap_or("this Forge account");
        let title = format!("Delete {name}?");
        let ok = app::confirm(
            &title,
            "Its stored token is removed and clients can no longer reach the organization's Forge servers and sites through it.",
            Some("Delete"),
            true,
        );
        if !ok || !cx.screen().is_live() {
            return;
        }
        let mut args = Json::object();
        args.set_num("id", self.id);
        self.req_delete = Some(store::call("delete_forge_account", args, 0, cx.deliver(|s: &mut ForgeForm, cx, req| s.delete_done(cx, req))));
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

impl FieldForm for ForgeForm {
    const COUNT: usize = G_COUNT;
    fn field_edit(&self, f: usize) -> Option<HWND> {
        self.edits.get(f).copied().flatten()
    }
    fn save_form(&mut self, cx: &Cx) {
        self.save(cx);
    }
}

impl Screen for ForgeForm {
    fn destroy(&mut self, _cx: &Cx) {
        self.req_save = None;
        self.req_delete = None;
        // C defers the release while a leave confirmation is up (`modal`/`retired`); a Rust screen's destroy already
        // waits for its running callback to return.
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
            ACT_FORGE_SAVE => self.save(cx),
            ACT_FORGE_DELETE => self.delete(cx),
            ACT_FORGE_REPO if arg >= 0 => self.toggle_repo(cx, arg as usize),
            ACT_FORGE_FOCUS if arg >= 0 => focus(self.field_edit(arg as usize)),
            _ => {}
        }
    }

    fn command(&mut self, cx: &Cx, id: i32, code: i32, _control: HWND) {
        let Some(f) = usize::try_from(id - ID_FORGE_FIELD).ok().filter(|&f| f < G_COUNT) else { return };
        let Some(edit) = self.edits[f] else { return };
        match code {
            EN_CHANGE => {
                if self.filling {
                    return;
                }
                let mut text = edit_text(edit);
                let news = self.known.changed(f, &text);
                briareus_core::ssh_settings::wipe_string(&mut text);
                // A notice whose text is what the form put there itself is no edit (see `KnownText`).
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
        let name = self.row.get("label").str_nonempty().unwrap_or("this Forge account");
        let message = if self.id != 0.0 {
            format!("The changes to {name} have not been saved.")
        } else {
            "The new Forge account has not been saved.".to_string()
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

/// One Forge account's settings (C `screen_settings_forge_settings_screen_new`); a `Null` argument counts as none.
pub fn forge_settings_screen_new(row: Option<&Json>, defaults: Option<&Json>) -> ScreenRef {
    let form_row = match (row, defaults) {
        (Some(r), _) if r.is_object() => r.clone(),
        (_, Some(d)) if d.is_object() => d.clone(),
        _ => Json::object(),
    };
    let id = ssh_row_id(&form_row);
    let form_id = forge_form_id(id);
    let mut form = ForgeForm {
        row: form_row,
        id,
        form_id: form_id.clone(),
        edits: [None; G_COUNT],
        rects: [RECT::default(); G_COUNT],
        laid: [false; G_COUNT],
        clipped: [false; G_COUNT],
        repos: Json::array(),
        req_save: None,
        req_delete: None,
        dirty: false,
        filling: false,
        shown: false,
        tab_dot: false,
        focused: Rc::new(Cell::new(-1)),
        // A new account starts where its organization is typed, the one box it cannot do without.
        focus_first: (id == 0.0).then_some(G_ORG),
        error: None,
        known: KnownText::default(),
    };
    form.fill();
    ScreenRef::new(Some(&form_id), form)
}
