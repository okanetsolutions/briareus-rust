//! Port of app/screen_provider_settings.c: one provider's settings, as the dashboard's provider form laid out as the
//! project form is: tabs along the top (Provider, Models and, once saved, Status), saved through /settings/providers.
//! A provider is one login or endpoint of one CLI; its login happens in the browser and its connection and quota are
//! read from the server.
//!
//! Parts: `internal` (the C `_internal.h`), `binary` (provider_settings_binary.c), `controls`, `fields`, `status`
//! and `view` (screen_provider_settings_<part>.c).

pub(crate) mod binary;
pub(crate) mod controls;
pub(crate) mod fields;
pub(crate) mod internal;
pub(crate) mod status;
pub(crate) mod view;

use self::fields::{edit_text, is_multiline, line_count};
use self::internal::*;
use super::{Cx, HeaderInfo, Screen, ScreenKind, ScreenRef};
use crate::app;
use crate::doc::Doc;
use crate::store::{self, Request, request_error_into};
use crate::theme::{copy_to_clipboard, px};
use briareus_core::json::Json;
use std::cell::Cell;
use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows::Win32::UI::WindowsAndMessaging::{DestroyWindow, KillTimer, SW_HIDE, SendMessageW, ShowWindow};

pub(crate) use self::internal::FormScreen;

pub const KIND: ScreenKind = ScreenKind::ProviderSettings;

const EN_SETFOCUS: i32 = 0x0100;
const EN_KILLFOCUS: i32 = 0x0200;
const EN_CHANGE: i32 = 0x0300;
const EM_GETMODIFY: u32 = 0x00B8;

fn row_id(row: &Json) -> i32 {
    row.get("id").int_or(0)
}

fn form_id(id: i32) -> String {
    if id > 0 { format!("settings-provider:{id}") } else { "settings-provider:new".to_string() }
}

pub(crate) const FIELDS: [FieldDef; F_COUNT] = [
    FieldDef { key: Some("label"), kind: FieldKind::Text, label: "Label", cue: Some("shown in the provider picker"), rows: 0, mono: false, secret: false },
    FieldDef { key: Some("baseUrl"), kind: FieldKind::Text, label: "Base URL", cue: Some("empty = the binary's own service"), rows: 0, mono: true, secret: false },
    FieldDef { key: Some("apiKey"), kind: FieldKind::Text, label: "API token", cue: None, rows: 0, mono: true, secret: true },
    FieldDef { key: Some("models"), kind: FieldKind::List, label: "Models", cue: None, rows: 4, mono: true, secret: false },
    FieldDef { key: Some("efforts"), kind: FieldKind::List, label: "Efforts", cue: None, rows: 4, mono: true, secret: false },
    FieldDef { key: Some("defaultModel"), kind: FieldKind::Text, label: "Default model", cue: Some("empty = the CLI's default"), rows: 0, mono: true, secret: false },
    FieldDef { key: Some("defaultEffort"), kind: FieldKind::Text, label: "Default effort", cue: Some("empty = the CLI's default"), rows: 0, mono: true, secret: false },
    FieldDef { key: None, kind: FieldKind::Text, label: "Code from the browser", cue: Some("paste the code from the browser"), rows: 0, mono: true, secret: false },
];

thread_local! {
    /// The open tab stays open from one provider to the next.
    static G_TAB: Cell<usize> = const { Cell::new(T_PROVIDER) };
}

pub(crate) fn g_tab() -> usize {
    G_TAB.with(Cell::get)
}

pub(crate) fn set_g_tab(t: usize) {
    G_TAB.with(|g| g.set(t));
}

/// After a device login is started, the status is read again this long after it, then after each next wait.
pub(crate) const LOGIN_WAITS_MS: [i32; 4] = [10000, 30000, 60000, 120000];

// MARK: Saving, cloning, deleting

impl FormScreen {
    /// The provider was saved under `id`. The screen's own `ScreenRef` id is fixed when it is wrapped, so the new id
    /// is kept here and handed to the settings list.
    fn form_set_id(&mut self, id: i32) {
        self.id = id;
        self.screen_id = form_id(id);
        settings_select_id(&self.screen_id);
    }

    fn save_done(&mut self, cx: &Cx, req: Request) {
        let row = req.result.as_ref().filter(|_| req.ok).map(|r| r.get("provider")).filter(|r| r.is_object()).cloned();
        let Some(row) = row else {
            self.error = Some(req.error_or_unexpected());
            cx.relayout();
            cx.header_changed();
            if let Some(p) = cx.pane() {
                p.scroll_to_top();
            }
            return;
        };
        let was_new = self.id == 0;
        self.form_set_id(row_id(&row));
        self.row = row;
        self.error = None;
        self.form_fill();
        cx.relayout();
        cx.header_changed();
        settings_providers_changed(false);
        // A new provider's connection can be read now that it exists.
        if was_new || self.status.is_none() {
            self.load_status(cx, false);
        }
    }

    pub(crate) fn form_save(&mut self, cx: &Cx) {
        let op = if self.id != 0 { "update_provider" } else { "create_provider" };
        if store::is_pending(&self.req_save) || store::is_pending(&self.req_delete) || !store::supports(op) {
            return;
        }
        let mut body = match self.form_body(true) {
            Ok(body) => body,
            Err((why, tab)) => {
                self.error = Some(why);
                set_g_tab(tab);
                cx.relayout();
                if let Some(p) = cx.pane() {
                    p.scroll_to_top();
                }
                return;
            }
        };
        if self.id != 0 {
            body.set_num("id", self.id as f64);
        }
        self.req_save = Some(store::call(
            op,
            body,
            0,
            cx.deliver(|s: &mut FormScreen, cx, req: Request| {
                s.req_save = None;
                s.save_done(cx, req);
            }),
        ));
        cx.header_changed();
    }

    fn delete_done(&mut self, cx: &Cx, req: Request) {
        if !req.ok {
            request_error_into(&mut self.error, &req);
            cx.relayout();
            cx.header_changed();
            if let Some(p) = cx.pane() {
                p.scroll_to_top();
            }
            return;
        }
        self.dirty = false;
        app::clear_detail();
        settings_providers_changed(true);
    }

    fn form_delete(&mut self, cx: &Cx) {
        if self.id == 0 || store::is_pending(&self.req_save) || store::is_pending(&self.req_delete) {
            return;
        }
        let name = self.row.get("label").str_nonempty().unwrap_or("this provider");
        let title = format!("Delete {name}?");
        let message = "Sessions already run on it keep their history, but no new one can be started on it.";
        if !app::confirm(&title, message, Some("Delete"), true) {
            return;
        }
        let mut args = Json::object();
        args.set_num("id", self.id as f64);
        self.req_delete = Some(store::call(
            "delete_provider",
            args,
            0,
            cx.deliver(|s: &mut FormScreen, cx, req: Request| {
                s.req_delete = None;
                s.delete_done(cx, req);
            }),
        ));
        cx.header_changed();
    }

    fn form_clone(&mut self) {
        // The copy carries what the form holds now, saved or not, without its label, which is typed first.
        let Ok(mut copy) = self.form_body(false) else { return };
        copy.set_str("label", Some(""));
        self.dirty = false;
        let clone = new(Some(&copy), None);
        clone.with_as::<FormScreen, _>(|c, _| c.focus_first = Some(F_LABEL));
        set_g_tab(T_PROVIDER);
        app::show_detail(clone);
    }
}

// MARK: The screen

impl Screen for FormScreen {
    fn destroy(&mut self, cx: &Cx) {
        if let Some(hwnd) = cx.hwnd() {
            // SAFETY: a timer of our own on the pane's window.
            unsafe {
                let _ = KillTimer(Some(hwnd), TIMER_LOGIN);
            }
        }
        self.req_binaries = None;
        self.req_save = None;
        self.req_delete = None;
        self.req_status = None;
        self.req_login = None;
        self.req_test = None;
        // Destruction during a leave confirmation waits for it: `destroy` is deferred while a callback runs.
        for edit in self.edits.iter_mut().filter_map(Option::take) {
            // SAFETY: our own child Edit; its subclass frees its data on WM_NCDESTROY.
            unsafe {
                let _ = DestroyWindow(edit);
            }
        }
    }

    fn layout(&mut self, _cx: &Cx, doc: &mut Doc) {
        self.form_layout(doc);
    }

    fn header(&mut self, _cx: &Cx, info: &mut HeaderInfo) {
        self.form_header(info);
    }

    fn action(&mut self, cx: &Cx, action: i32, arg: isize, pt: POINT) {
        match action {
            ACT_SAVE => self.form_save(cx),
            ACT_CLONE => self.form_clone(),
            ACT_DELETE => self.form_delete(cx),
            ACT_TAB => {
                if !(0..T_COUNT as isize).contains(&arg) {
                    return;
                }
                if self.focused.get().is_some()
                    && let Some(hwnd) = cx.hwnd()
                {
                    // SAFETY: focuses the pane itself.
                    unsafe {
                        let _ = SetFocus(Some(hwnd));
                    }
                }
                set_g_tab(arg as usize);
                cx.relayout();
                if let Some(p) = cx.pane() {
                    p.scroll_to_top();
                }
            }
            ACT_ACTIVE => {
                self.active = !self.active;
                self.form_changed(cx);
                cx.relayout();
            }
            ACT_BINARY => self.pick_binary(cx, pt),
            ACT_MODE => self.pick_mode(cx, pt),
            ACT_FOCUS => {
                if (0..F_COUNT as isize).contains(&arg)
                    && let Some(edit) = self.edits[arg as usize]
                {
                    // SAFETY: focuses our own child Edit.
                    unsafe {
                        let _ = SetFocus(Some(edit));
                    }
                }
            }
            ACT_LOGIN => self.login_start(cx),
            ACT_FINISH => self.login_finish(cx),
            ACT_TEST => self.test_endpoint(cx),
            ACT_CHECK => self.load_status(cx, true),
            ACT_COPY_CODE => {
                if let (Some(code), Some(hwnd)) = (&self.device_code, cx.hwnd()) {
                    copy_to_clipboard(hwnd, code);
                }
            }
            _ => {}
        }
    }

    fn place(&mut self, cx: &Cx, content: &RECT, scroll_y: i32) {
        self.form_place(cx, content, scroll_y);
    }

    fn command(&mut self, cx: &Cx, id: i32, code: i32, _control: HWND) {
        let f = id - ID_FIELD;
        if !(0..F_COUNT as i32).contains(&f) {
            return;
        }
        let f = f as usize;
        let Some(edit) = self.edits[f] else { return };
        match code {
            EN_CHANGE => {
                if f == F_LOGIN_CODE {
                    return;
                }
                // The pane hands notifications on after the callback that caused them, so the form's own fills
                // arrive here once `filling` is over: they are told apart by the control's modification flag,
                // which setting the text clears and typing sets.
                // SAFETY: asks our own child Edit.
                let typed = unsafe { SendMessageW(edit, EM_GETMODIFY, Some(WPARAM(0)), Some(LPARAM(0))) }.0 != 0;
                if typed {
                    self.form_changed(cx);
                }
                if is_multiline(f) {
                    let n = line_count(&edit_text(edit));
                    if n != self.lines[f] {
                        self.lines[f] = n;
                        cx.relayout();
                    }
                }
            }
            EN_SETFOCUS => {
                self.focused.set(Some(f));
                if let Some(p) = cx.pane() {
                    let content = p.content_rect();
                    let top = self.rects[f].top - px(40);
                    let bottom = self.rects[f].bottom + px(16);
                    let y = p.scroll_y();
                    if top < y || bottom > y + (content.bottom - content.top) {
                        p.scroll_to(top);
                    }
                    p.repaint();
                }
            }
            EN_KILLFOCUS => {
                if self.focused.get() == Some(f) {
                    self.focused.set(None);
                }
                if let Some(p) = cx.pane() {
                    p.repaint();
                }
            }
            _ => {}
        }
    }

    fn timer(&mut self, cx: &Cx, id: usize) {
        if id != TIMER_LOGIN {
            return;
        }
        if let Some(hwnd) = cx.hwnd() {
            // SAFETY: a timer of our own on the pane's window.
            unsafe {
                let _ = KillTimer(Some(hwnd), TIMER_LOGIN);
            }
        }
        self.load_status(cx, false);
        self.login_wait += 1;
        if self.login_wait < LOGIN_WAITS_MS.len() && self.device_code.is_some() {
            self.set_login_timer(cx, LOGIN_WAITS_MS[self.login_wait] - LOGIN_WAITS_MS[self.login_wait - 1]);
        }
    }

    fn key(&mut self, cx: &Cx, vk: u32, ctrl: bool, _shift: bool) -> bool {
        if ctrl && vk == u32::from(b'S') {
            self.form_save(cx);
            return true;
        }
        false
    }

    fn refresh(&mut self, cx: &Cx) {
        self.load_status(cx, false);
    }

    fn visible(&mut self, cx: &Cx, shown: bool) {
        self.shown = shown;
        if shown {
            self.load_binaries(cx);
            self.form_ensure_controls(cx);
            if self.id != 0 && self.status.is_none() && !store::is_pending(&self.req_status) {
                self.load_status(cx, false);
            }
            if let Some(f) = self.focus_first.take()
                && let Some(edit) = self.edits[f]
            {
                // SAFETY: focuses our own child Edit.
                unsafe {
                    let _ = SetFocus(Some(edit));
                }
            }
        } else {
            for edit in self.edits.iter().flatten() {
                // SAFETY: hides our own child Edit.
                unsafe {
                    let _ = ShowWindow(*edit, SW_HIDE);
                }
            }
        }
    }

    fn can_leave(&mut self, _cx: &Cx) -> bool {
        if self.modal {
            return false;
        }
        if !self.dirty {
            return true;
        }
        let name = self.row.get("label").str_nonempty().unwrap_or("this provider");
        let message = if self.id != 0 {
            format!("The changes to {name} have not been saved.")
        } else {
            "The new provider has not been saved.".to_string()
        };
        self.modal = true;
        let leave = app::confirm("Discard unsaved changes?", &message, Some("Discard"), true);
        self.modal = false;
        if leave {
            self.dirty = false;
        }
        leave
    }
}

/// The provider form (C `provider_settings_screen_new`): a saved row, a clone's values without an id, or a new
/// provider from the server's defaults.
pub fn new(row: Option<&Json>, defaults: Option<&Json>) -> ScreenRef {
    let row = match (row, defaults) {
        (Some(r), _) if r.is_object() => r.clone(),
        (_, Some(d)) if d.is_object() => d.clone(),
        _ => Json::object(),
    };
    let id = row_id(&row);
    let mut s = FormScreen { row, id, screen_id: form_id(id), ..Default::default() };
    if id == 0 {
        s.focus_first = Some(F_LABEL);
        set_g_tab(T_PROVIDER);
    }
    s.form_fill();
    let screen_id = s.screen_id.clone();
    ScreenRef::new(Some(&screen_id), s)
}
