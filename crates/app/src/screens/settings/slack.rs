//! Slack workspace settings. Credential edits are masked and only go into a save request.

use super::github_internal::{FieldForm, create_box, focus, hide_boxes, place_boxes, set_cue};
use super::internal::{edit_text, set_edit_text};
use super::{SettingsScreen, is_store_client, settings_select_id, store_client, with_settings};
use crate::app;
use crate::doc::{ButtonStyle, Doc, Paint};
use crate::screens::{Cx, HeaderInfo, Screen, ScreenRef};
use crate::store::{self, Request, Slot};
use crate::theme::{DT_WORDBREAK, FontId, edit_line_height, px, theme};
use briareus_core::api::ApiClient;
use briareus_core::models::permission_rank;
use briareus_core::json::Json;
use briareus_core::slack::{CREATE_WORKSPACE, DELETE_WORKSPACE, UPDATE_WORKSPACE, WORKSPACES, Workspace};
use briareus_core::ssh_settings::wipe_string;
use std::sync::Arc;
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::UI::Input::KeyboardAndMouse::EnableWindow;
use windows::Win32::UI::WindowsAndMessaging::{DestroyWindow, GetWindowTextLengthW};

pub(crate) const ADD: i32 = 1030;
pub(crate) const OPEN: i32 = 1031;
pub(crate) const SAVE: i32 = 1370;
pub(crate) const DELETE: i32 = 1371;
const FOCUS: i32 = 1372;

pub(crate) const FIELD_ID: i32 = 2250;
const LABEL: usize = 0;
const TOKEN: usize = 1;
const SIGNING_SECRET: usize = 2;
const COUNT: usize = 3;

fn admin() -> bool {
    store::with_store(|s| s.has_device && permission_rank(Some(&s.device.permission)) == 2)
}

pub(crate) fn offered() -> bool {
    admin() && store::supports(WORKSPACES)
}

pub(crate) fn can_create() -> bool {
    offered() && store::supports(CREATE_WORKSPACE)
}

pub(crate) fn form_id(id: i64) -> String {
    if id > 0 { format!("settings-slack:{id}") } else { "settings-slack:new".to_string() }
}

#[derive(Default)]
pub(crate) struct WorkspaceList {
    pub rows: Vec<Workspace>,
    pub loaded: bool,
    pub error: Option<String>,
    client: Option<Arc<ApiClient>>,
    read: Slot,
}

impl WorkspaceList {
    pub fn current(&self) -> bool {
        offered() && is_store_client(&self.client)
    }

    pub fn load(&mut self, cx: &Cx, refresh: bool) {
        if !self.current() {
            *self = Self::default();
            self.client = store_client();
        }
        if !offered() || store::is_pending(&self.read) || (!refresh && self.loaded) {
            return;
        }
        self.error = None;
        self.read = Some(store::call(WORKSPACES, Json::object(), 0, cx.deliver(|s: &mut SettingsScreen, cx, req: Request| {
            let list = &mut s.slack;
            list.read = None;
            if !list.current() {
                return;
            }
            list.loaded = true;
            if let Some(rows) = req.result.as_ref().and_then(Workspace::list) {
                list.rows = rows;
            } else {
                list.error = Some("Slack workspaces could not be loaded. Refresh Settings to try again.".into());
            }
            cx.relayout();
        })));
        cx.relayout();
    }
}

fn reload_list() {
    with_settings(|s, cx| s.slack.load(cx, true));
}

pub(crate) struct Form {
    row: Option<Workspace>,
    client: Option<Arc<ApiClient>>,
    edits: [Option<HWND>; COUNT],
    rects: [RECT; COUNT],
    laid: [bool; COUNT],
    clipped: [bool; COUNT],
    shown: bool,
    write: Slot,
    error: Option<String>,
}

impl Form {
    fn id(&self) -> i64 {
        self.row.as_ref().map_or(0, |row| row.id)
    }

    fn name(&self) -> &str {
        self.row.as_ref().map_or("New Slack workspace", Workspace::name)
    }

    fn current(&self) -> bool {
        offered() && is_store_client(&self.client)
    }

    fn save_operation(&self) -> &'static str {
        if self.id() == 0 { CREATE_WORKSPACE } else { UPDATE_WORKSPACE }
    }

    fn can_save(&self) -> bool {
        self.current() && store::supports(self.save_operation())
    }

    fn can_delete(&self) -> bool {
        self.id() > 0 && self.current() && store::supports(DELETE_WORKSPACE)
    }

    fn fill(&self) {
        if let Some(edit) = self.edits[LABEL] {
            set_edit_text(edit, self.row.as_ref().map_or("", |row| row.label.as_str()));
        }
        if let Some(edit) = self.edits[TOKEN] {
            set_cue(edit, if self.row.as_ref().is_some_and(|row| row.has_token) { "Stored · Enter a replacement" } else { "Paste a Slack user token" });
        }
        if let Some(edit) = self.edits[SIGNING_SECRET] {
            set_cue(edit, if self.row.as_ref().is_some_and(|row| row.has_signing_secret) { "Stored · Enter a replacement" } else { "Optional · Enables live events" });
        }
    }

    fn save(&mut self, cx: &Cx) {
        if !self.can_save() || store::is_pending(&self.write) {
            return;
        }
        let Some(label) = self.edits[LABEL] else { return };
        let mut body = Json::object();
        body.set("label", edit_text(label).trim());
        for (field, key) in [(TOKEN, "token"), (SIGNING_SECRET, "signingSecret")] {
            if let Some(edit) = self.edits[field] {
                let mut value = edit_text(edit);
                if !value.trim().is_empty() {
                    body.set(key, value.trim());
                }
                wipe_string(&mut value);
            }
        }
        if !body.get("token").is_string() && !self.row.as_ref().is_some_and(|row| row.has_token) {
            briareus_core::slack::scrub_workspace_secrets(&mut body);
            self.error = Some("Enter a Slack user token.".into());
            cx.relayout();
            return;
        }
        if self.id() > 0 {
            body.set_num("id", self.id() as f64);
        }
        self.error = None;
        for edit in self.edits[TOKEN..].iter().flatten() {
            set_edit_text(*edit, "");
        }
        self.write = Some(store::call(self.save_operation(), body, 0, cx.deliver(|s: &mut Form, cx, req: Request| {
            s.write = None;
            if !s.current() {
                return;
            }
            if let Some(row) = req.result.as_ref().and_then(Workspace::saved) {
                s.row = Some(row);
                let id = form_id(s.id());
                cx.screen().set_id(&id);
                settings_select_id(Some(&id));
                s.fill();
                reload_list();
            } else {
                // A provider or server error may include input values.
                s.error = Some("Slack workspace could not be saved. Check the credentials and refresh Settings before trying again.".into());
            }
            cx.header_changed();
            cx.relayout();
        })));
        cx.relayout();
    }

    fn delete(&mut self, cx: &Cx) {
        if !self.can_delete() || store::is_pending(&self.write) {
            return;
        }
        let confirmed = app::confirm(
            &format!("Delete {}?", self.name()),
            "This removes the stored Slack credentials and disconnects the workspace.",
            Some("Delete"),
            true,
        );
        if !confirmed || !cx.screen().is_live() || !self.can_delete() {
            return;
        }
        let mut args = Json::object();
        args.set_num("id", self.id() as f64);
        self.error = None;
        self.write = Some(store::call(DELETE_WORKSPACE, args, 0, cx.deliver(|s: &mut Form, cx, req: Request| {
            s.write = None;
            if !s.current() {
                return;
            }
            if req.ok {
                reload_list();
                app::clear_detail();
            } else {
                store::request_write_error_into(&mut s.error, &req);
                cx.relayout();
            }
        })));
        cx.relayout();
    }

    fn changed(&self) -> bool {
        let label = self.row.as_ref().map_or("", |row| row.label.as_str());
        self.edits[LABEL].is_some_and(|edit| edit_text(edit) != label)
            // SAFETY: counts the text in this form's own password edits without reading the secret.
            || self.edits[TOKEN..].iter().flatten().any(|edit| unsafe { GetWindowTextLengthW(*edit) } > 0)
    }
}

impl FieldForm for Form {
    const COUNT: usize = COUNT;
    fn field_edit(&self, index: usize) -> Option<HWND> {
        self.edits.get(index).copied().flatten()
    }
    fn save_form(&mut self, cx: &Cx) {
        self.save(cx);
    }
}

impl Screen for Form {
    fn header(&mut self, _cx: &Cx, info: &mut HeaderInfo) {
        info.title = if self.current() { self.name().into() } else { "Slack workspace".into() };
    }

    fn layout(&mut self, _cx: &Cx, doc: &mut Doc) {
        self.laid = [false; COUNT];
        if !self.current() {
            return;
        }
        let (w, t) = (doc.width, theme());
        doc.space(px(14));
        if let Some(error) = &self.error {
            doc.notice(0, w, error);
        }
        if let Some(row) = &self.row {
            if !row.user.is_empty() {
                doc.labeled(0, w, "Sends as", &row.user, t.ink);
            }
            if !row.events_url.is_empty() {
                doc.label(0, w, '\0', "Slack Event Subscriptions URL", FontId::BodySemibold, t.ink);
                doc.text(0, w, &row.events_url, FontId::Body, t.ink, DT_WORDBREAK);
            }
            if !self.can_save() {
                doc.labeled(0, w, "Label", row.name(), t.ink);
            }
        }
        let busy = store::is_pending(&self.write);
        if self.can_save() {
            let labels = ["Label", "Slack user token", "Slack signing secret"];
            for (index, label) in labels.into_iter().enumerate() {
                doc.space(px(10));
                doc.label(0, w, '\0', label, FontId::BodySemibold, t.ink);
                let h = px(36);
                let border = RECT { left: 0, top: doc.y, right: w, bottom: doc.y + h };
                let item = doc.add(&border, Paint::Custom(Box::new(|_, _, cv, rc| {
                    let t = theme();
                    cv.fill_round_rect(rc, px(6), t.raise, t.line);
                })));
                doc.items[item].action = FOCUS;
                doc.items[item].arg = index as isize;
                let fh = edit_line_height(FontId::Body);
                let y = doc.y + (h - fh) / 2;
                self.rects[index] = RECT { left: px(10), top: y, right: w - px(10), bottom: y + fh };
                self.laid[index] = true;
                doc.y = border.bottom;
            }
            doc.space(px(12));
            doc.button(0, 0, "Save workspace", ButtonStyle::Prominent, SAVE, 0, !busy);
        }
        if self.can_delete() {
            doc.button(0, 0, "Delete workspace", ButtonStyle::Destructive, DELETE, 0, !busy);
        }
    }

    fn place(&mut self, cx: &Cx, content: &RECT, scroll_y: i32) {
        let enabled = self.can_save() && !store::is_pending(&self.write);
        for edit in self.edits.iter().flatten() {
            // SAFETY: these are the form's own child windows.
            unsafe { let _ = EnableWindow(*edit, enabled); }
        }
        place_boxes(cx, &self.edits, &self.rects, &self.laid, &mut self.clipped, self.shown, content, scroll_y);
    }

    fn visible(&mut self, cx: &Cx, shown: bool) {
        self.shown = shown;
        if shown && self.can_save() && self.edits[LABEL].is_none() {
            for (index, edit) in self.edits.iter_mut().enumerate() {
                let limit = if index == TOKEN { 600 } else { 200 };
                *edit = create_box::<Self>(cx, index, FIELD_ID + index as i32, index != LABEL, false, limit, "");
            }
            self.fill();
        } else if !shown {
            hide_boxes(&self.edits);
        }
    }

    fn action(&mut self, cx: &Cx, action: i32, arg: isize, _pt: POINT) {
        match action {
            SAVE => self.save(cx),
            DELETE => self.delete(cx),
            FOCUS if self.can_save() => focus(self.field_edit(arg as usize)),
            _ => {}
        }
    }

    fn can_leave(&mut self, _cx: &Cx) -> bool {
        !self.changed() || app::confirm("Discard unsaved changes?", "The Slack workspace has unsaved changes.", Some("Discard"), true)
    }

    fn destroy(&mut self, _cx: &Cx) {
        self.write = None;
        for edit in self.edits.iter_mut().filter_map(Option::take) {
            set_edit_text(edit, "");
            // SAFETY: this form owns the Edit and its subclass.
            unsafe { let _ = DestroyWindow(edit); }
        }
    }
}

pub(crate) fn new(row: Option<Workspace>) -> ScreenRef {
    let id = form_id(row.as_ref().map_or(0, |w| w.id));
    let form = Form {
        row, client: store_client(), edits: [None; COUNT], rects: [RECT::default(); COUNT],
        laid: [false; COUNT], clipped: [false; COUNT], shown: false, write: None, error: None,
    };
    ScreenRef::new(Some(&id), form)
}
