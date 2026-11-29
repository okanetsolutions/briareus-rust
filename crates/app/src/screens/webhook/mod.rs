//! Port of app/screen_webhook.c: a session's webhook form, read and written through /sessions/{id}/webhook.
//! The layout, header and the native fields are in `view.rs` (app/screen_webhook_view.c).

pub(crate) mod internal;
mod view;

use super::{Cx, Screen, ScreenKind, ScreenRef};
use crate::app;
use crate::doc::Doc;
use crate::store::{self, Request, RequestOptions};
use crate::theme::copy_to_clipboard;
use briareus_core::json::Json;
use briareus_core::models::Session;
use briareus_core::webhook::webhook_save;
use internal::*;
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows::Win32::UI::WindowsAndMessaging::{DestroyWindow, SW_HIDE, ShowWindow};

pub(crate) use internal::WebhookForm;
pub(crate) use view::edit_text;

pub const KIND: ScreenKind = ScreenKind::Webhook;

/// C `webhook_screen_new`.
pub fn new(session: &Session) -> ScreenRef {
    let form = WebhookForm { session: session.clone(), ..Default::default() };
    form.focused.set(-1);
    ScreenRef::new(Some(&format!("webhook:{}", session.id())), form)
}

impl WebhookForm {
    fn repaint(cx: &Cx) {
        cx.relayout();
        cx.header_changed();
    }

    // MARK: - Reading and writing

    fn show_message(&mut self, cx: &Cx, text: &str, ok: bool) {
        self.message = Some(text.to_string());
        self.message_ok = ok;
        Self::repaint(cx);
    }

    fn read_done(&mut self, cx: &Cx, req: Request) {
        self.loading = false;
        if !req.ok {
            store::request_error_into(&mut self.error, &req);
        } else {
            self.error = None;
            self.hook = Some(req.result.unwrap_or_default());
            if !self.dirty {
                self.fill();
            }
        }
        Self::repaint(cx);
    }

    fn load(&mut self, cx: &Cx) {
        if self.loading {
            return;
        }
        self.loading = true;
        let mut args = Json::object();
        args.set("sessionId", self.session.id());
        let done = cx.deliver(|s: &mut WebhookForm, cx, req: Request| {
            s.req_read = None;
            s.read_done(cx, req);
        });
        self.req_read = Some(store::call_with("session_webhook", args, 0, RequestOptions { tag: TAG_READ, ..Default::default() }, done));
        cx.relayout();
    }

    fn write_done(&mut self, cx: &Cx, req: Request) {
        self.busy = false;
        if !req.ok {
            self.show_message(cx, &req.error_text(), false);
            return;
        }
        self.hook = Some(req.result.unwrap_or_default());
        self.fill();
        let rotated = req.operation == "rotate_session_webhook";
        self.shown_keys = [false; 4];
        let text = if rotated {
            "Keys rotated. A sender holding the old key is refused until it is given the new one."
        } else {
            "Saved."
        };
        self.show_message(cx, text, true);
    }

    fn submit(&mut self, cx: &Cx, operation: &str, body: Option<Json>) {
        self.busy = true;
        self.message = None;
        let mut args = body.unwrap_or_else(Json::object);
        args.set("sessionId", self.session.id());
        let done = cx.deliver(|s: &mut WebhookForm, cx, req: Request| {
            s.req_write = None;
            s.write_done(cx, req);
        });
        self.req_write = Some(store::call_with(operation, args, 0, RequestOptions { tag: TAG_WRITE, ..Default::default() }, done));
        Self::repaint(cx);
    }

    /// C `screen_webhook_form_save`.
    pub(crate) fn save(&mut self, cx: &Cx) {
        if self.busy || self.hook.is_none() || self.edits[F_PER_HOUR].is_none() {
            return;
        }
        let texts: Vec<String> = self.edits.iter().map(|e| edit_text(*e)).collect();
        let caps = [Some(texts[F_PER_HOUR].as_str()), Some(texts[F_MAX_TURNS].as_str())];
        let saved = webhook_save(self.toggles[T_ARMED], self.toggles[T_INSTRUCTIONS], self.toggles[T_SSH], caps);
        match saved {
            Ok(body) => self.submit(cx, "set_session_webhook", Some(body)),
            Err(invalid) => {
                let def = invalid.def();
                let m = format!("{} must be a whole number from {} to {}.", def.label, def.min, def.max);
                self.show_message(cx, &m, false);
                if let Some(e) = self.edits[invalid as usize] {
                    // SAFETY: focuses our own child Edit.
                    let _ = unsafe { SetFocus(Some(e)) };
                }
            }
        }
    }

    // MARK: - The screen

    fn changed(&mut self, cx: &Cx) {
        if self.filling {
            return;
        }
        if !self.dirty {
            self.dirty = true;
            cx.header_changed();
        }
    }
}

impl Screen for WebhookForm {
    fn destroy(&mut self, _cx: &Cx) {
        self.req_read = None;
        self.req_write = None;
        for e in self.edits.iter_mut().filter_map(Option::take) {
            // SAFETY: our own child Edit.
            let _ = unsafe { DestroyWindow(e) };
        }
    }

    fn layout(&mut self, cx: &Cx, doc: &mut Doc) {
        self.form_layout(cx, doc);
    }

    fn header(&mut self, cx: &Cx, info: &mut super::HeaderInfo) {
        self.form_header(cx, info);
    }

    fn action(&mut self, cx: &Cx, action: i32, arg: isize, _pt: POINT) {
        match action {
            ACT_SAVE => self.save(cx),
            ACT_ROTATE => {
                if self.busy
                    || !app::confirm(
                        "Rotate the webhook keys?",
                        "New keys replace both of this session's webhook keys. A sender holding an old key is refused until it is given the new one.",
                        Some("Rotate"),
                        true,
                    )
                {
                    return;
                }
                self.submit(cx, "rotate_session_webhook", None);
            }
            ACT_RETRY => {
                self.error = None;
                self.load(cx);
            }
            ACT_TOGGLE => {
                if !(0..T_COUNT as isize).contains(&arg) || self.busy {
                    return;
                }
                let t = arg as usize;
                self.toggles[t] = !self.toggles[t];
                // Instructions ride on the webhook: turning it off turns them off with it.
                if t == T_ARMED && !self.toggles[T_ARMED] {
                    self.toggles[T_INSTRUCTIONS] = false;
                }
                self.changed(cx);
                cx.relayout();
            }
            ACT_FOCUS => {
                if let Some(e) = usize::try_from(arg).ok().and_then(|f| self.edits.get(f).copied().flatten()) {
                    // SAFETY: focuses our own child Edit.
                    let _ = unsafe { SetFocus(Some(e)) };
                }
            }
            ACT_SHOW => {
                if (0..4).contains(&arg) {
                    self.shown_keys[arg as usize] = !self.shown_keys[arg as usize];
                    cx.relayout();
                }
            }
            ACT_COPY => {
                const KEYS: [&str; 4] = ["url", "key", "instructionsUrl", "instructionsKey"];
                let Some(which) = usize::try_from(arg).ok().filter(|&a| a < 4) else { return };
                let Some(v) = self.hook_str(KEYS[which]).map(str::to_string) else { return };
                if let Some(hwnd) = cx.hwnd() {
                    copy_to_clipboard(hwnd, &v);
                }
                let key = which == V_KEY || which == V_INSTRUCTIONS_KEY;
                self.show_message(cx, if key { "Key copied." } else { "URL copied." }, true);
            }
            _ => {}
        }
    }

    fn command(&mut self, cx: &Cx, id: i32, code: i32, _control: HWND) {
        let f = id - ID_FIELD;
        if !(0..F_COUNT as i32).contains(&f) || self.edits[f as usize].is_none() {
            return;
        }
        match code {
            EN_CHANGE => self.changed(cx),
            EN_SETFOCUS => {
                self.focused.set(f);
                if let Some(p) = cx.pane() {
                    p.repaint();
                }
            }
            EN_KILLFOCUS => {
                if self.focused.get() == f {
                    self.focused.set(-1);
                }
                if let Some(p) = cx.pane() {
                    p.repaint();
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

    fn place(&mut self, cx: &Cx, content: &RECT, scroll_y: i32) {
        self.form_place(cx, content, scroll_y);
    }

    fn visible(&mut self, cx: &Cx, shown: bool) {
        self.shown = shown;
        if shown {
            self.ensure_controls(cx);
            // A pause or a held delivery may have come meanwhile; what is being typed is kept.
            self.load(cx);
        } else {
            for e in self.edits.iter().flatten() {
                // SAFETY: hides our own child Edit.
                let _ = unsafe { ShowWindow(*e, SW_HIDE) };
            }
        }
    }

    fn refresh(&mut self, cx: &Cx) {
        self.load(cx);
    }

    fn can_leave(&mut self, cx: &Cx) -> bool {
        if !self.dirty {
            return true;
        }
        let leave = app::confirm("Discard unsaved changes?", "The webhook's settings have not been saved.", Some("Discard"), true);
        // Torn down while the confirmation was up (C `retired`): the screen goes once this returns.
        if !cx.screen().is_live() {
            return true;
        }
        if leave {
            self.dirty = false;
        }
        leave
    }
}
