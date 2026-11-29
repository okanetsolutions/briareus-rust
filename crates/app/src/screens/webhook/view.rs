//! Port of app/screen_webhook_view.c: the webhook form's layout, header and its two native number fields.

use super::internal::*;
use crate::canvas::text_width;
use crate::doc::{ButtonStyle, Doc, Paint};
use crate::screens::{Cx, HeaderButton, HeaderInfo, WeakScreen};
use crate::theme::{
    DT_END_ELLIPSIS, DT_LEFT, DT_SINGLELINE, DT_VCENTER, DT_WORDBREAK, FontId, edit_line_height, font, px, theme,
    theme_apply_control,
};
use briareus_core::strutil::{utf8_to_wide, wide_to_utf8};
use briareus_core::webhook::{WEBHOOK_FIELDS, WebhookField, webhook_field_text};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, GetKeyState, SetFocus, VK_CONTROL, VK_ESCAPE, VK_RETURN, VK_TAB};
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, GetDlgItem, GetParent, GetWindowTextLengthW, GetWindowTextW, HMENU, SW_HIDE, SendMessageW, SetWindowTextW,
    ShowWindow, WINDOW_EX_STYLE, WINDOW_STYLE, WM_CHAR, WM_KEYDOWN, WM_MOUSEWHEEL, WM_NCDESTROY, WM_SETFONT, WS_CHILD,
    WS_TABSTOP,
};
use windows::core::{PCWSTR, w};

const ES_AUTOHSCROLL: u32 = 0x0080;
const ES_NUMBER: u32 = 0x2000;
const EM_SETSEL: u32 = 0x00B1;

const TOGGLES: [&str; T_COUNT] = [
    "Take deliveries",
    "Take instructions too: a second URL and key whose messages reach the agent as your word",
    "Let an SSH server in allow mode run commands unapproved in a turn a delivery started",
];

/// C `screen_webhook_edit_text`: the Edit's text ("" without one).
pub(crate) fn edit_text(edit: Option<HWND>) -> String {
    let Some(edit) = edit else { return String::new() };
    // SAFETY: the buffer is as long as the text plus its terminator.
    unsafe {
        let n = GetWindowTextLengthW(edit).max(0) as usize;
        let mut buf = vec![0u16; n + 1];
        let got = GetWindowTextW(edit, &mut buf).max(0) as usize;
        wide_to_utf8(&buf[..got.min(n)])
    }
}

fn set_edit_text(edit: HWND, text: &str) {
    let wide = utf8_to_wide(text);
    // SAFETY: `wide` is NUL-terminated and outlives the call.
    let _ = unsafe { SetWindowTextW(edit, PCWSTR(wide.as_ptr())) };
}

impl WebhookForm {
    /// C `screen_webhook_form_fill`: the form shows what the server answered, dropping anything unsaved.
    pub(crate) fn fill(&mut self) {
        let Some(hook) = &self.hook else { return };
        for (t, key) in TOGGLE_KEYS.iter().enumerate() {
            self.toggles[t] = hook.get(key).bool_is(true);
        }
        if self.edits[F_PER_HOUR].is_some() {
            self.filling = true;
            for (f, field) in WebhookField::ALL.into_iter().enumerate() {
                if let Some(e) = self.edits[f] {
                    set_edit_text(e, &webhook_field_text(hook, field));
                }
            }
            self.filling = false;
        }
        self.dirty = false;
    }

    // MARK: - Layout

    fn field(&mut self, doc: &mut Doc, x: i32, w: i32, f: usize) {
        let t = theme();
        doc.field_label(x, w, WEBHOOK_FIELDS[f].label, t.ink, Some(WEBHOOK_FIELDS[f].hint));
        doc.space(px(6));
        let fh = edit_line_height(FontId::Body);
        let h = px(36);
        let bx = RECT { left: x, top: doc.y, right: x + w, bottom: doc.y + h };
        let focused = self.focused.clone();
        let i = doc.add(
            &bx,
            Paint::Custom(Box::new(move |_doc, item, cv, rc| {
                let t = theme();
                let border = if focused.get() as isize == item.arg { t.accent_dim } else { t.line };
                cv.fill_round_rect(rc, px(6), t.raise, border);
            })),
        );
        if let Some(it) = doc.item_mut(i) {
            it.arg = f as isize;
            it.action = ACT_FOCUS;
        }
        let top = bx.top + (h - fh) / 2;
        self.rects[f] = RECT { left: x + px(10), top, right: x + w - px(10), bottom: top + fh };
        self.laid[f] = true;
        doc.y = bx.bottom;
        doc.space(px(14));
    }

    fn check(&self, doc: &mut Doc, x: i32, w: i32, t: usize, enabled: bool) {
        let on = self.toggles[t];
        let paint = move |doc: &Doc, item: &crate::doc::Item, cv: &mut crate::canvas::Canvas, rc: &RECT| {
            let th = theme();
            let hovered = enabled && doc.item_hovered(item);
            let size = px(15);
            let top = rc.top + (rc.bottom - rc.top - size) / 2;
            let b = RECT { left: rc.left, top, right: rc.left + size, bottom: top + size };
            let border = if on {
                th.accent
            } else if hovered {
                th.accent_dim
            } else {
                th.line_strong
            };
            cv.fill_round_rect(&b, px(3), if on { th.accent } else { th.field }, border);
            if on {
                cv.draw_glyph('\u{E73E}', &b, FontId::IconSmall, th.on_accent);
            }
            let mut tr = RECT { left: b.right + px(8), top: rc.top, right: rc.right, bottom: rc.bottom };
            let ink = if enabled { th.ink } else { th.muted };
            cv.draw_text(TOGGLES[t], &mut tr, FontId::Footnote, ink, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
        };
        let i = doc.custom(x, w, px(26), Box::new(paint), if enabled { ACT_TOGGLE } else { 0 }, t as isize);
        if let Some(it) = doc.item_mut(i) {
            it.hand = enabled;
        }
        doc.space(px(6));
    }

    /// A URL or key on one line with Copy after it, and Show for a key, which is dotted until then.
    #[allow(clippy::too_many_arguments)]
    fn value_row(&self, doc: &mut Doc, x: i32, w: i32, label: &str, help: &str, value: &str, which: usize, secret: bool) {
        let t = theme();
        doc.field_label(x, w, label, t.ink, Some(help));
        doc.space(px(6));
        let hidden = secret && !self.shown_keys[which];
        let shown = if hidden { "\u{2022}".repeat(12) } else { value.to_string() };
        let buttons = text_width("Copy", FontId::Caption)
            + px(28)
            + if secret { text_width("Hide", FontId::Caption) + px(34) } else { 0 };
        let top = doc.y;
        let cw = text_width(&shown, FontId::Mono).min(w - buttons - px(14)).max(px(40));
        doc.text(x, cw, &shown, FontId::Mono, t.ink, DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS);
        let mut bottom = doc.y;
        let mut bx = x + cw + px(14);
        if secret {
            doc.y = top;
            let bi = doc.button(bx, 0, if hidden { "Show" } else { "Hide" }, ButtonStyle::Plain, ACT_SHOW, which as isize, true);
            bx = doc.item(bi).map_or(bx, |it| it.rc.right) + px(6);
            bottom = bottom.max(doc.y);
        }
        doc.y = top;
        doc.button(bx, 0, "Copy", ButtonStyle::Plain, ACT_COPY, which as isize, true);
        doc.y = doc.y.max(bottom);
        doc.space(px(14));
    }

    /// C `screen_webhook_form_layout`.
    pub(crate) fn form_layout(&mut self, _cx: &Cx, doc: &mut Doc) {
        let t = theme();
        self.laid = [false; F_COUNT];
        let (w, x) = (doc.width, 0);
        let note = |doc: &mut Doc, text: &str| {
            doc.text(x, w, text, FontId::Footnote, theme().muted, DT_LEFT | DT_WORDBREAK);
            doc.space(px(10));
        };
        let heading = |doc: &mut Doc, text: &str| {
            doc.space(px(12));
            doc.text(x, w, text, FontId::FootnoteSemibold, theme().ink, DT_LEFT | DT_SINGLELINE);
            doc.space(px(8));
        };
        doc.space(px(16));
        if let Some(message) = &self.message {
            if self.message_ok {
                doc.label(x, w, '\u{E73E}', message, FontId::Footnote, t.ok);
            } else {
                doc.notice_box(x, w, message);
            }
            doc.space(px(14));
        }
        let Some(hook) = self.hook.clone() else {
            if let Some(error) = &self.error {
                doc.notice_box(x, w, error);
                doc.space(px(10));
                doc.button(x, 0, "Try again", ButtonStyle::Bordered, ACT_RETRY, 0, !self.loading);
            } else {
                doc.loading(x, w, Some("Reading the webhook\u{2026}"));
            }
            return;
        };
        note(
            doc,
            "An outside system (a support platform relaying what a customer wrote, an alert, a CI) posts to this URL to wake \
             the session with a message. What arrives is information, never your word: it answers no question, waits for the \
             turn under way to end, and everything held goes to the agent as one turn of its own. A closed session is woken for it.",
        );
        let unfit = self.hook_str("unfit").map(str::to_string);
        let paused = self.hook_str("paused").map(str::to_string);
        if let Some(unfit) = unfit.as_deref().filter(|_| !self.hook_armed()) {
            doc.notice_box(x, w, unfit);
            doc.space(px(14));
        }
        if let Some(paused) = &paused {
            doc.notice_box(x, w, &format!("Paused. {paused} Saving this form lifts the pause."));
            doc.space(px(14));
        }
        let held = hook.get("held").int_or(0);
        if held != 0 {
            let m = if held == 1 {
                "1 delivery is waiting for the turn under way, or for your answer.".to_string()
            } else {
                format!("{held} deliveries are waiting for the turn under way, or for your answer.")
            };
            doc.label(x, w, '\u{E823}', &m, FontId::Footnote, t.warn);
            doc.space(px(12));
        }
        let editable = !self.busy;
        self.check(doc, x, w, T_ARMED, editable && (unfit.is_none() || self.toggles[T_ARMED]));
        doc.space(px(8));
        let gap = px(14);
        let half = (w - gap) / 2;
        let top = doc.y;
        self.field(doc, x, half, F_PER_HOUR);
        let bottom = doc.y;
        doc.y = top;
        self.field(doc, x + w - half, half, F_MAX_TURNS);
        doc.y = doc.y.max(bottom);
        self.check(doc, x, w, T_SSH, editable);
        self.check(doc, x, w, T_INSTRUCTIONS, editable && self.toggles[T_ARMED]);
        note(
            doc,
            "Instructions are for a bridge that sorts messages by who wrote them (a WhatsApp relay sending your own number's \
             messages there and everybody else's to the first URL): they answer the question the agent stands on and queue \
             behind a turn like a message typed here. Each URL has a key of its own; neither opens the other.",
        );

        heading(doc, "Deliveries");
        let url = self.hook_str("url").map(str::to_string);
        let key = self.hook_str("key").map(str::to_string);
        if let Some(url) = &url {
            self.value_row(doc, x, w, "URL", "Where a sender posts. The /webhooks/ paths must bypass Cloudflare Access.", url, V_URL, false);
        }
        if let Some(key) = &key {
            self.value_row(
                doc,
                x,
                w,
                "Key",
                "Send it as Authorization: Bearer, or sign with it (X-Briareus-Signature-256 over the time sent and the body) so it never travels. Rotate key ends it.",
                key,
                V_KEY,
                true,
            );
        } else {
            note(
                doc,
                if self.toggles[T_ARMED] {
                    "Save to get the key a sender signs with."
                } else {
                    "The key is handed out once the webhook is on."
                },
            );
        }
        if self.hook_armed() && hook.get("instructions").bool_is(true) {
            heading(doc, "Instructions");
            if let Some(iurl) = self.hook_str("instructionsUrl") {
                self.value_row(doc, x, w, "URL", "Where your own instructions are posted.", iurl, V_INSTRUCTIONS_URL, false);
            }
            if let Some(ikey) = self.hook_str("instructionsKey") {
                self.value_row(
                    doc,
                    x,
                    w,
                    "Key",
                    "The instructions webhook's own key; the deliveries key does not open it.",
                    ikey,
                    V_INSTRUCTIONS_KEY,
                    true,
                );
            }
        } else if self.toggles[T_INSTRUCTIONS] {
            note(doc, "Save to get the instructions URL and key.");
        }

        if let (Some(_), Some(url)) = (&key, &url) {
            heading(doc, "Sending");
            note(
                doc,
                "JSON {\"text\", \"source\", \"id\"}, plain text, or any other JSON, up to 20,000 characters. source is a label the \
                 transcript shows; id names the delivery, so a retry is answered as a duplicate instead of running the agent twice.",
            );
            let md = format!(
                "```sh\ncurl -X POST \"{url}\" -H \"Authorization: Bearer $KEY\" -H 'Content-Type: application/json' \\\n  -d '{{\"text\":\"The nightly build failed\",\"source\":\"ci\",\"id\":\"run-4711\"}}'\n```"
            );
            doc.markdown(x, w, &md, FontId::Footnote);
        }
        doc.space(px(40));
    }

    /// C `screen_webhook_form_header`.
    pub(crate) fn form_header(&mut self, _cx: &Cx, info: &mut HeaderInfo) {
        info.title = "\u{26A1} Webhook".to_string();
        let state = if self.hook.is_none() {
            if self.error.is_some() { "could not be read" } else { "reading\u{2026}" }
        } else if self.hook_str("paused").is_some() {
            "paused"
        } else if self.hook_armed() {
            "on"
        } else {
            "off"
        };
        info.subtitle = format!("{} \u{00B7} {state}", self.session.display_title());
        info.buttons.push(HeaderButton {
            glyph: '\u{E74E}',
            action: ACT_SAVE,
            prominent: true,
            label: "Save".to_string(),
            tip: Some("Save (Ctrl+S)".to_string()),
            enabled: self.hook.is_some() && !self.busy && (self.dirty || self.hook_str("paused").is_some()),
            ..Default::default()
        });
        if !self.hook_armed() {
            return;
        }
        info.buttons.push(HeaderButton {
            glyph: '\u{E72C}',
            action: ACT_ROTATE,
            label: "Rotate key".to_string(),
            enabled: !self.busy,
            tip: Some("Replace the keys; the old ones stop working".to_string()),
            ..Default::default()
        });
    }

    // MARK: - The edits

    /// C `screen_webhook_form_place`.
    pub(crate) fn form_place(&mut self, cx: &Cx, content: &RECT, scroll_y: i32) {
        let Some(pane) = cx.pane() else { return };
        for f in 0..F_COUNT {
            let Some(e) = self.edits[f] else { continue };
            if !self.shown || !self.laid[f] {
                // SAFETY: hides our own child Edit.
                let _ = unsafe { ShowWindow(e, SW_HIDE) };
                continue;
            }
            if pane.place_clipped(e, &self.rects[f], content, scroll_y) {
                // SAFETY: our own child Edit.
                let _ = unsafe { EnableWindow(e, !self.busy) };
            }
        }
    }

    /// C `screen_webhook_form_ensure_controls`. The fields are made once the pane is known: a classic Edit control
    /// notifies the parent it was created with.
    pub(crate) fn ensure_controls(&mut self, cx: &Cx) {
        if self.edits[0].is_some() {
            return;
        }
        let Some(owner) = cx.hwnd() else { return };
        for (f, slot) in self.edits.iter_mut().enumerate() {
            // SAFETY: a child Edit of the pane, destroyed in `destroy`; its subclass frees its data on WM_NCDESTROY.
            let edit = unsafe {
                let module = GetModuleHandleW(None).ok().map(Into::into);
                let style = WS_CHILD | WS_TABSTOP | WINDOW_STYLE(ES_AUTOHSCROLL | ES_NUMBER);
                let id = ID_FIELD + f as i32;
                let Ok(e) = CreateWindowExW(WINDOW_EX_STYLE(0), w!("EDIT"), w!(""), style, 0, 0, 10, 10, Some(owner), Some(HMENU(id as isize as _)), module, None)
                else {
                    continue;
                };
                SendMessageW(e, WM_SETFONT, Some(WPARAM(font(FontId::Body).0 as usize)), Some(LPARAM(1)));
                let data = Box::into_raw(Box::new(cx.screen().downgrade())) as usize;
                if !SetWindowSubclass(e, Some(field_proc), f, data).as_bool() {
                    drop(Box::from_raw(data as *mut WeakScreen));
                }
                theme_apply_control(e);
                e
            };
            *slot = Some(edit);
        }
        if !self.dirty {
            self.fill();
        }
    }
}

fn save_from(data: usize) {
    // SAFETY: `data` is the `Box<WeakScreen>` the subclass holds until WM_NCDESTROY.
    let weak = unsafe { &*(data as *const WeakScreen) };
    if let Some(screen) = weak.upgrade() {
        screen.call(|s, cx| {
            if let Some(form) = s.as_any_mut().downcast_mut::<WebhookForm>() {
                form.save(cx);
            }
        });
    }
}

/// Tab moves to the other field, Ctrl+S and Enter save, Ctrl+A selects all, Escape gives the focus back to the pane.
unsafe extern "system" fn field_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM, id: usize, data: usize) -> LRESULT {
    // SAFETY: Win32 calls on this subclassed Edit and its parent; `data` is freed once, on WM_NCDESTROY.
    unsafe {
        let ctrl = GetKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000 != 0;
        match msg {
            WM_KEYDOWN => {
                let vk = wp.0 as u16;
                if vk == VK_TAB.0 {
                    let next = ID_FIELD + ((id + 1) % F_COUNT) as i32;
                    if let Ok(other) = GetDlgItem(GetParent(hwnd).ok(), next) {
                        let _ = SetFocus(Some(other));
                    }
                    return LRESULT(0);
                }
                if ctrl && vk == u16::from(b'S') {
                    save_from(data);
                    return LRESULT(0);
                }
                if ctrl && vk == u16::from(b'A') {
                    SendMessageW(hwnd, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
                    return LRESULT(0);
                }
                if vk == VK_ESCAPE.0 {
                    let _ = SetFocus(GetParent(hwnd).ok());
                    return LRESULT(0);
                }
                if vk == VK_RETURN.0 {
                    save_from(data);
                    return LRESULT(0);
                }
            }
            WM_CHAR => {
                if matches!(wp.0, 0x09 | 0x13 | 0x01 | 0x1B | 0x0D) {
                    return LRESULT(0);
                }
            }
            WM_MOUSEWHEEL => {
                if let Ok(parent) = GetParent(hwnd) {
                    SendMessageW(parent, msg, Some(wp), Some(lp));
                }
                return LRESULT(0);
            }
            WM_NCDESTROY => {
                let _ = RemoveWindowSubclass(hwnd, Some(field_proc), id);
                drop(Box::from_raw(data as *mut WeakScreen));
            }
            _ => {}
        }
        DefSubclassProc(hwnd, msg, wp, lp)
    }
}
