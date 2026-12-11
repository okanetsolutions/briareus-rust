//! The Envoyer accounts list and its account form.

use super::github_internal::{EN_CHANGE, EN_SETFOCUS, FieldForm, KnownText, create_box, focus, focus_scroll, hide_boxes, place_boxes, set_cue};
use super::internal::{
    ACT_NEW_ENVOYER, ACT_OPEN_ENVOYER, ProjectRowData, edit_text, set_edit_text,
};
use super::rows::{project_row, section_title};
use super::{SettingsScreen, is_store_client, settings_select_id, store_client, store_device, with_settings};
use crate::app;
use crate::doc::{Doc, ItemPaint};
use crate::screens::{Cx, HeaderButton, HeaderInfo, Screen, ScreenRef};
use crate::store::{self, Request, Slot};
use crate::theme::{DT_WORDBREAK, FontId, edit_line_height, px, theme};
use briareus_core::api::ApiClient;
use briareus_core::envoyer::Account;
use briareus_core::json::Json;
use briareus_core::ssh_settings::wipe_string;
use std::sync::Arc;
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::UI::Input::KeyboardAndMouse::EnableWindow;
use windows::Win32::UI::WindowsAndMessaging::DestroyWindow;

pub(crate) const SAVE: i32 = 1800;
pub(crate) const DELETE: i32 = 1801;
const FOCUS: i32 = 1802;
pub(crate) const FIELD_ID: i32 = 2800;
const TOKEN: usize = 2;
const COUNT: usize = 3;

fn admin_route(operation: &str) -> bool {
    store::with_store(|s| s.device.permission == "admin") && store::supports(operation)
}

fn offered() -> bool {
    admin_route("settings_envoyer_accounts")
}

pub(super) fn current(s: &SettingsScreen) -> bool {
    is_store_client(&s.envoyer_client) && s.envoyer_device == store_device()
}

fn form_id(id: i64) -> String {
    if id > 0 { format!("settings-envoyer:{id}") } else { "settings-envoyer:new".into() }
}

pub(super) fn load(s: &mut SettingsScreen, cx: &Cx) {
    if !current(s) {
        s.req_envoyer = None;
        s.envoyer_client = store_client();
        s.envoyer_device = store_device();
        s.envoyer = None;
    }
    if store::is_pending(&s.req_envoyer) || !offered() {
        return;
    }
    let client = s.envoyer_client.clone();
    let device = s.envoyer_device.clone();
    let done = cx.deliver(move |s: &mut SettingsScreen, cx, req: Request| {
        if !current(s) || !is_store_client(&client) || device != store_device() || !offered() {
            return;
        }
        s.req_envoyer = None;
        s.envoyer = Some(if let Some(result) = req.result {
            Ok(Account::parse_list(&result))
        } else {
            Err(req.error_text())
        });
        cx.relayout();
    });
    s.req_envoyer = Some(store::call("settings_envoyer_accounts", Json::object(), 0, done));
}

pub(super) fn open(s: &SettingsScreen, index: Option<usize>) {
    if !offered() || !current(s) {
        return;
    }
    if let Some(i) = index {
        if let Some(row) = s.envoyer.as_ref().and_then(|r| r.as_ref().ok()).and_then(|rows| rows.get(i)) {
            app::show_detail(new(Some(row.clone())));
        }
    } else if admin_route("create_envoyer_account") {
        app::show_detail(new(None));
    }
}

pub(super) fn section(s: &SettingsScreen, doc: &mut Doc, w: i32, selected: Option<&str>) {
    if !offered() {
        return;
    }
    doc.space(px(8));
    section_title(doc, w, "Envoyer accounts", None, if admin_route("create_envoyer_account") { ACT_NEW_ENVOYER } else { 0 });
    if selected == Some("settings-envoyer:new") {
        let row = ProjectRowData { label: "New Envoyer account".into(), selected: true, ..Default::default() };
        project_row(doc, w, px(52), row, 0, 0);
    }
    match s.envoyer.as_ref().filter(|_| current(s)) {
        Some(Ok(accounts)) if accounts.is_empty() => {
            doc.text(px(8), w - px(16), "No Envoyer accounts yet.", FontId::Footnote, theme().muted, DT_WORDBREAK);
        }
        Some(Ok(accounts)) => {
            for (i, a) in accounts.iter().enumerate() {
                let row = ProjectRowData {
                    label: a.label.clone(), repo: a.repo.clone(), enabled: true,
                    selected: selected == Some(form_id(a.id).as_str()), movable: false,
                };
                project_row(doc, w, px(52), row, ACT_OPEN_ENVOYER, i as isize);
            }
        }
        Some(Err(error)) => { doc.notice(px(8), w - px(16), error); }
        None => { doc.loading(0, w, Some("Loading Envoyer accounts…")); }
    }
}

fn reload_list() {
    with_settings(|s, cx| {
        s.req_envoyer = None;
        load(s, cx);
    });
}

pub(crate) struct EnvoyerForm {
    row: Account,
    client: Option<Arc<ApiClient>>,
    device: Option<String>,
    req: Slot,
    edits: [Option<HWND>; COUNT],
    rects: [RECT; COUNT],
    clipped: [bool; COUNT],
    known: KnownText<COUNT>,
    shown: bool,
    dirty: bool,
    error: Option<String>,
}

impl EnvoyerForm {
    fn current(&self) -> bool {
        offered() && is_store_client(&self.client) && self.device == store_device()
    }

    fn fill(&mut self) {
        for (i, (edit, text)) in self.edits.iter().zip([self.row.label.as_str(), self.row.repo.as_str(), ""]).enumerate() {
            self.known.set(i, text);
            if let Some(edit) = edit {
                set_edit_text(*edit, text);
            }
        }
        if let Some(edit) = self.edits[TOKEN] {
            set_cue(edit, if self.row.id == 0 { "Paste an Envoyer API token" } else { "Stored · type a new token to replace it" });
        }
        self.dirty = false;
    }

    fn save_op(&self) -> &'static str {
        if self.row.id == 0 { "create_envoyer_account" } else { "update_envoyer_account" }
    }

    fn write(&mut self, cx: &Cx, operation: &str, args: Json, deleting: bool) {
        self.error = None;
        self.req = Some(store::call(operation, args, 0, cx.deliver(move |s: &mut EnvoyerForm, cx, req: Request| {
            s.req = None;
            if !s.current() {
                cx.header_changed();
                return;
            }
            s.enable_edits(true);
            if !req.ok {
                store::request_write_error_into(&mut s.error, &req);
            } else if deleting && req.result.as_ref().is_some_and(|r| r.get("ok").bool_is(true)) {
                s.dirty = false;
                app::clear_detail();
                reload_list();
            } else if !deleting && let Some(row) = req.result.as_ref().and_then(|r| Account::parse(r.get("account"))) {
                s.row = row;
                let id = form_id(s.row.id);
                cx.screen().set_id(&id);
                settings_select_id(Some(&id));
                s.fill();
                reload_list();
            } else {
                s.error = Some(req.error_or_unexpected());
            }
            cx.relayout();
            cx.header_changed();
        })));
        self.enable_edits(false);
        cx.relayout();
        cx.header_changed();
    }

    fn enable_edits(&self, enabled: bool) {
        for edit in self.edits.iter().flatten() {
            // SAFETY: these are the form's child edit controls.
            unsafe { let _ = EnableWindow(*edit, enabled); }
        }
    }

    fn save(&mut self, cx: &Cx) {
        let operation = self.save_op();
        if self.req.is_some() || !self.current() || !admin_route(operation) || (self.row.id != 0 && !self.dirty) {
            return;
        }
        let label = self.edits[0].map(edit_text).unwrap_or_else(|| self.row.label.clone());
        let repo = self.edits[1].map(edit_text).unwrap_or_else(|| self.row.repo.clone());
        let mut token = self.edits[TOKEN].map(edit_text).unwrap_or_default();
        self.error = if label.trim().is_empty() {
            Some("Enter an account label.".into())
        } else if repo.trim().is_empty() {
            Some("Enter the project as owner/name.".into())
        } else if self.row.id == 0 && token.trim().is_empty() {
            Some("Paste the account’s Envoyer API token.".into())
        } else {
            None
        };
        if self.error.is_some() {
            wipe_string(&mut token);
            cx.relayout();
            return;
        }
        let mut args = Json::object();
        args.set("label", label.trim());
        args.set("repo", repo.trim());
        if self.row.id != 0 {
            args.set("id", self.row.id.to_string());
        }
        if !token.trim().is_empty() {
            args.set("token", token.trim());
        }
        wipe_string(&mut token);
        self.write(cx, operation, args, false);
    }

    fn delete(&mut self, cx: &Cx) {
        let operation = "delete_envoyer_account";
        if self.req.is_some() || self.row.id == 0 || !self.current() || !admin_route(operation) {
            return;
        }
        if !app::confirm(&format!("Delete {}?", self.row.label), "This removes the stored Envoyer token for this account.", Some("Delete"), true)
            || !cx.screen().is_live() || !self.current() || !admin_route(operation)
        {
            return;
        }
        let mut args = Json::object();
        args.set("id", self.row.id.to_string());
        self.write(cx, operation, args, true);
    }
}

impl FieldForm for EnvoyerForm {
    const COUNT: usize = COUNT;
    fn field_edit(&self, field: usize) -> Option<HWND> {
        self.edits.get(field).copied().flatten()
    }
    fn save_form(&mut self, cx: &Cx) {
        self.save(cx);
    }
}

impl Screen for EnvoyerForm {
    fn layout(&mut self, _cx: &Cx, doc: &mut Doc) {
        if !self.current() {
            return;
        }
        let w = doc.width;
        // A gap under the header, as the other settings forms have under their tabs.
        doc.space(px(16));
        if let Some(error) = &self.error {
            doc.notice_box(0, w, error);
        }
        for (i, label) in ["Label", "Project repository", "API token"].into_iter().enumerate() {
            doc.field_label(0, w, label, theme().ink, None);
            doc.space(px(6));
            let y = doc.y;
            let h = px(36);
            let fh = edit_line_height(FontId::Body);
            let paint: ItemPaint = Box::new(|_, _, canvas, rect| {
                let t = theme();
                canvas.fill_round_rect(rect, px(6), t.raise, t.line);
            });
            doc.custom(0, w, h, paint, FOCUS, i as isize);
            let top = y + (h - fh) / 2;
            self.rects[i] = RECT { left: px(10), top, right: w - px(10), bottom: top + fh };
            doc.space(px(14));
        }
    }

    fn header(&mut self, _cx: &Cx, info: &mut HeaderInfo) {
        if !self.current() {
            return;
        }
        info.title = if self.row.id == 0 { "New Envoyer account".into() } else { self.row.label.clone() };
        info.subtitle = self.row.repo.clone();
        if admin_route(self.save_op()) {
            info.buttons.push(HeaderButton {
                label: "Save".into(), glyph: '\u{E74E}', action: SAVE, prominent: true,
                enabled: self.req.is_none() && (self.dirty || self.row.id == 0), ..Default::default()
            });
        }
        if self.row.id != 0 && admin_route("delete_envoyer_account") {
            info.buttons.push(HeaderButton {
                label: "Delete".into(), glyph: '\u{E74D}', action: DELETE, destructive: true, enabled: self.req.is_none(),
                ..Default::default()
            });
        }
    }

    fn visible(&mut self, cx: &Cx, shown: bool) {
        self.shown = shown;
        if !shown {
            hide_boxes(&self.edits);
        } else if self.current() && self.edits[0].is_none() {
            for (i, cue) in ["Account label", "owner/name", ""].into_iter().enumerate() {
                self.edits[i] = create_box::<Self>(cx, i, FIELD_ID + i as i32, i == TOKEN, false, if i == TOKEN { 4096 } else { 200 }, cue);
            }
            self.fill();
        }
    }

    fn place(&mut self, cx: &Cx, content: &RECT, scroll_y: i32) {
        let shown = self.shown && self.current();
        place_boxes(cx, &self.edits, &self.rects, &[true; COUNT], &mut self.clipped, shown, content, scroll_y);
    }

    fn destroy(&mut self, _cx: &Cx) {
        self.req = None;
        for (i, edit) in self.edits.iter_mut().enumerate() {
            if let Some(edit) = edit.take() {
                if i == TOKEN {
                    set_edit_text(edit, "");
                }
                // SAFETY: this is the form's own child edit control.
                unsafe { let _ = DestroyWindow(edit); }
            }
        }
    }

    fn command(&mut self, cx: &Cx, id: i32, code: i32, _control: HWND) {
        let f = (id - FIELD_ID) as usize;
        let Some(edit) = self.field_edit(f) else { return };
        if code == EN_CHANGE {
            let mut text = edit_text(edit);
            if self.known.changed(f, &text) {
                self.dirty = true;
                cx.header_changed();
            }
            wipe_string(&mut text);
        } else if code == EN_SETFOCUS {
            focus_scroll(cx, &self.rects[f]);
        }
    }

    fn action(&mut self, cx: &Cx, action: i32, arg: isize, _pt: POINT) {
        match action {
            SAVE => self.save(cx),
            DELETE => self.delete(cx),
            FOCUS => focus(self.field_edit(arg as usize)),
            _ => {}
        }
    }

    fn can_leave(&mut self, _cx: &Cx) -> bool {
        self.req.is_none() && (!self.dirty || app::confirm(
            "Discard unsaved changes?", "The Envoyer account has unsaved changes.", Some("Discard"), true,
        ))
    }
}

pub(crate) fn new(row: Option<Account>) -> ScreenRef {
    let row = row.unwrap_or_default();
    ScreenRef::new(Some(&form_id(row.id)), EnvoyerForm {
        row, client: store_client(), device: store_device(), req: None, edits: [None; COUNT], rects: [RECT::default(); COUNT],
        clipped: [false; COUNT], known: KnownText::default(), shown: false, dirty: false, error: None,
    })
}
