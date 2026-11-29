//! Port of app/screen_provider_settings_view.c: the form's layout and header.

use super::binary::{api_key_hint, base_url_hint, binary_title, connection_note, mode_offered};
use super::fields::is_multiline;
use super::internal::*;
use super::FIELDS;
use crate::canvas::text_width;
use crate::doc::{ButtonStyle, Doc, Paint};
use crate::screens::{HeaderButton, HeaderInfo};
use crate::store;
use crate::theme::{DT_END_ELLIPSIS, DT_LEFT, DT_SINGLELINE, DT_VCENTER, DT_WORDBREAK, FontId, edit_line_height, px, theme};
use windows::Win32::Foundation::RECT;

fn hint(doc: &mut Doc, x: i32, w: i32, text: &str) {
    doc.rich(x, w, text, FontId::Caption, theme().muted);
}

/// A hint under a part of the form, then a gap.
pub(crate) fn note(doc: &mut Doc, x: i32, w: i32, text: &str) {
    hint(doc, x, w, text);
    doc.space(px(12));
}

/// A labelled select that opens a menu; advances.
fn select_box(doc: &mut Doc, x: i32, w: i32, label: &str, text: &str, action: i32) {
    doc.text(x, w, label, FontId::Footnote, theme().ink, DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS);
    doc.space(px(6));
    let bx = RECT { left: x, top: doc.y, right: x + w, bottom: doc.y + px(36) };
    let shown = text.to_string();
    let i = doc.add(
        &bx,
        Paint::Custom(Box::new(move |doc, item, cv, rc| {
            let t = theme();
            let hovered = doc.item_hovered(item);
            cv.fill_round_rect(rc, px(6), t.raise, if hovered { t.accent_dim } else { t.line });
            let mut r = RECT { left: rc.left + px(12), top: rc.top, right: rc.right - px(28), bottom: rc.bottom };
            cv.draw_text(&shown, &mut r, FontId::Footnote, t.ink, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
            let c = RECT { left: rc.right - px(26), top: rc.top, right: rc.right - px(10), bottom: rc.bottom };
            cv.draw_glyph('\u{E70D}', &c, FontId::IconSmall, t.ink);
        })),
    );
    let it = &mut doc.items[i];
    it.action = action;
    it.hand = true;
    doc.y = bx.bottom;
    doc.space(px(14));
}

impl FormScreen {
    /// A labelled box with its edit, the hint behind a help icon beside the label; advances.
    fn field(&mut self, doc: &mut Doc, x: i32, w: i32, f: usize, help: Option<&str>) {
        if !self.field_shown(f) {
            return;
        }
        let t = theme();
        let d = &FIELDS[f];
        doc.field_label(x, w, d.label, t.ink, help);
        doc.space(px(6));
        let fid = if d.mono { FontId::Mono } else { FontId::Body };
        let fh = edit_line_height(fid);
        let h = if is_multiline(f) { self.shown_rows(f) * fh + px(16) } else { px(36) };
        let bx = RECT { left: x, top: doc.y, right: x + w, bottom: doc.y + h };
        let focused = self.focused.clone();
        let i = doc.add(
            &bx,
            Paint::Custom(Box::new(move |_doc, _item, cv, rc| {
                let t = theme();
                cv.fill_round_rect(rc, px(6), t.raise, if focused.get() == Some(f) { t.accent_dim } else { t.line });
            })),
        );
        let it = &mut doc.items[i];
        it.arg = f as isize;
        it.action = ACT_FOCUS;
        self.rects[f] = if is_multiline(f) {
            RECT { left: x + px(10), top: bx.top + px(8), right: x + w - px(3), bottom: bx.bottom - px(8) }
        } else {
            RECT { left: x + px(10), top: bx.top + (h - fh) / 2, right: x + w - px(10), bottom: bx.top + (h - fh) / 2 + fh }
        };
        self.laid[f] = true;
        doc.y = bx.bottom;
        doc.space(px(14));
    }

    /// Two fields side by side, as the dashboard's `.field-row`; advances past the taller.
    fn field_pair(&mut self, doc: &mut Doc, x: i32, w: i32, a: usize, note_a: Option<&str>, b: usize, note_b: Option<&str>) {
        let gap = px(14);
        let half = (w - gap) / 2;
        let top = doc.y;
        self.field(doc, x, half, a, note_a);
        let left_bottom = doc.y;
        doc.y = top;
        self.field(doc, x + half + gap, w - half - gap, b, note_b);
        if doc.y < left_bottom {
            doc.y = left_bottom;
        }
    }

    /// Under the label and binary: the mode, then the login, or the endpoint with its token and Test.
    fn layout_connection(&mut self, doc: &mut Doc, x: i32, w: i32) {
        let t = theme();
        if mode_offered(&self.binary) {
            select_box(doc, x, (w - px(14)) / 2, "Mode", if self.token { "API token" } else { "Login" }, ACT_MODE);
        } else {
            note(doc, x, w, connection_note(&self.binary));
        }
        if !self.uses_token() {
            if self.id == 0 {
                note(doc, x, w, "Save the provider first: its login is registered against the saved entry, so there is nothing to log in until one exists.");
                return;
            }
            self.headline(doc, x, w);
            doc.space(px(12));
            let claude = self.binary == "claude";
            let supported = self.can_log_in() && store::supports(if claude { "provider_login_start" } else { "provider_login" });
            let logging_in = store::is_pending(&self.req_login);
            let status_read = self.status.as_ref().is_some_and(|s| s.is_object()) && !store::is_pending(&self.req_status);
            let label = if logging_in { "Logging in\u{2026}" } else { "Log in" };
            let enabled = supported && !logging_in && (self.binary != "codex" || status_read);
            doc.button(x, 0, label, ButtonStyle::Bordered, ACT_LOGIN, 0, enabled);
            doc.space(px(10));
            if let Some(code) = self.device_code.clone() {
                // codex's confirm page asks for the code its hidden CLI printed.
                let text = "Enter this code on the page that opened; the login is picked up automatically.";
                doc.text(x, w, text, FontId::Footnote, t.ink, DT_LEFT | DT_WORDBREAK);
                doc.space(px(6));
                let top = doc.y;
                doc.text(x, w, &code, FontId::Mono, t.ink, DT_LEFT | DT_SINGLELINE);
                let cw = text_width(&code, FontId::Mono);
                doc.y = top;
                doc.button(x + cw + px(14), 0, "Copy", ButtonStyle::Plain, ACT_COPY_CODE, 0, true);
                doc.space(px(12));
            }
            if self.field_shown(F_LOGIN_CODE) {
                note(doc, x, w, "Approve in the browser, then paste the code it shows here.");
                self.field(doc, x, w, F_LOGIN_CODE, None);
                let enabled = !logging_in && store::supports("provider_login_finish");
                doc.button(x, 0, "Finish", ButtonStyle::Prominent, ACT_FINISH, 0, enabled);
                doc.space(px(12));
                return; // the hint above the code says it already
            }
            note(
                doc,
                x,
                w,
                if claude {
                    "The login happens in the browser: approve on claude.ai, then paste the code it shows back here."
                } else {
                    "The login happens in the browser: the server runs the CLI's device login and picks it up once approved."
                },
            );
            return;
        }
        let binary = self.binary.clone();
        self.field(doc, x, w, F_BASE_URL, Some(base_url_hint(&binary)));
        self.field(doc, x, w, F_API_KEY, Some(api_key_hint(&binary)));
        let testing = store::is_pending(&self.req_test);
        let label = if testing { "Testing\u{2026}" } else { "Test" };
        doc.button(x, 0, label, ButtonStyle::Bordered, ACT_TEST, 0, !testing && store::supports("test_provider"));
        doc.space(px(8));
        if let Some(result) = self.test_result.as_deref().filter(|_| !testing) {
            let color = if self.test_failed { t.danger } else { t.ok };
            doc.text(x, w, result, FontId::Footnote, color, DT_LEFT | DT_WORDBREAK);
            doc.space(px(8));
        }
        note(doc, x, w, "Test probes the endpoint and token as the form holds them, no save needed, and puts the endpoint's models in the Models tab.");
    }

    pub(crate) fn form_layout(&mut self, doc: &mut Doc) {
        self.laid = [false; F_COUNT];
        let col = doc.width;
        let x = 0;
        doc.space(px(8));
        if !store::supports("settings_providers") {
            doc.space(px(10));
            let text = "Provider settings need an Admin token on a server that offers them (GET /settings/providers).";
            doc.text(x, col, text, FontId::Footnote, theme().muted, DT_LEFT | DT_WORDBREAK);
            return;
        }
        self.layout_tabs(doc, x, col);
        if let Some(error) = self.error.clone() {
            doc.notice_box(x, col, &error);
            doc.space(px(16));
        }
        match self.open_tab() {
            T_PROVIDER => {
                let active = self.active;
                doc.custom(
                    x,
                    col,
                    px(26),
                    Box::new(move |doc, item, cv, rc| {
                        let t = theme();
                        let hovered = doc.item_hovered(item);
                        // A pixel under the row's middle, so the box sits on the label's capitals rather than its
                        // line box.
                        let size = px(15);
                        let top = rc.top + (rc.bottom - rc.top - size) / 2 + px(1);
                        let b = RECT { left: rc.left, top, right: rc.left + size, bottom: top + size };
                        let border = if active {
                            t.accent
                        } else if hovered {
                            t.accent_dim
                        } else {
                            t.line_strong
                        };
                        cv.fill_round_rect(&b, px(3), if active { t.accent } else { t.field }, border);
                        if active {
                            cv.draw_check_mark(&b, t.on_accent);
                        }
                        let mut r = RECT { left: b.right + px(8), top: rc.top, right: rc.right, bottom: rc.bottom };
                        let text = "Active: new sessions may start on this provider";
                        cv.draw_text(text, &mut r, FontId::Footnote, t.ink, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
                    }),
                    ACT_ACTIVE,
                    0,
                );
                doc.space(px(12));
                let gap = px(14);
                let half = (col - gap) / 2;
                let top = doc.y;
                self.field(doc, x, half, F_LABEL, None);
                let left_bottom = doc.y;
                doc.y = top;
                select_box(doc, x + half + gap, col - half - gap, "Binary", &binary_title(Some(&self.binary)), ACT_BINARY);
                if doc.y < left_bottom {
                    doc.y = left_bottom;
                }
                self.layout_connection(doc, x, col);
            }
            T_MODELS => {
                self.field_pair(
                    doc,
                    x,
                    col,
                    F_MODELS,
                    Some("One model per line; empty offers the CLI's own list."),
                    F_EFFORTS,
                    Some("One effort per line; empty offers the CLI's own."),
                );
                self.field_pair(doc, x, col, F_DEFAULT_MODEL, None, F_DEFAULT_EFFORT, None);
            }
            _ => self.layout_status(doc, x, col),
        }
        doc.space(px(40));
    }

    pub(crate) fn form_header(&mut self, info: &mut HeaderInfo) {
        let label = self.row.get("label").str_nonempty();
        if self.id != 0 {
            info.title = label.unwrap_or("Provider").to_string();
            info.subtitle = format!("runs the {} CLI", super::fields::row_binary(&self.row));
        } else {
            info.title = "New provider".to_string();
            info.subtitle = "A provider is a login or endpoint sessions can be started on.".to_string();
        }
        if !store::supports("settings_providers") {
            return;
        }
        let saving = store::is_pending(&self.req_save);
        let busy = saving || store::is_pending(&self.req_delete);
        info.buttons.push(HeaderButton {
            label: if saving { "Saving\u{2026}" } else { "Save" }.to_string(),
            glyph: '\u{E74E}',
            action: ACT_SAVE,
            prominent: true,
            tip: Some("Save this provider (Ctrl+S)".to_string()),
            enabled: !busy && (self.dirty || self.id == 0) && store::supports(if self.id != 0 { "update_provider" } else { "create_provider" }),
            ..Default::default()
        });
        if self.id == 0 {
            return;
        }
        info.buttons.push(HeaderButton {
            glyph: '\u{E8C8}',
            action: ACT_CLONE,
            enabled: !busy && store::supports("create_provider"),
            tip: Some("Clone into a new provider".to_string()),
            ..Default::default()
        });
        info.buttons.push(HeaderButton {
            glyph: '\u{E74D}',
            action: ACT_DELETE,
            destructive: true,
            enabled: !busy && store::supports("delete_provider"),
            tip: Some("Delete this provider".to_string()),
            ..Default::default()
        });
    }
}
