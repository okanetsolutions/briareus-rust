//! Port of app/screen_mcp_settings_view.c: the MCP form's fields, body, layout, header and native Edits.

use super::internal::*;
use super::{mcp_settings_supported, settings_project_rows};
use crate::doc::{ButtonStyle, Doc, Paint};
use crate::screens::{Cx, HeaderButton, HeaderInfo, WeakScreen};
use crate::common::doc_tab;
use crate::theme::{DT_LEFT, DT_WORDBREAK, FontId, font, px, theme};
use briareus_core::json::Json;
use briareus_core::mcp::{McpSecretMode, mcp_form_body};
use briareus_core::strutil::{self, utf8_to_wide, wide_to_utf8};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, GetKeyState, SetFocus, VK_CONTROL, VK_SHIFT, VK_TAB};
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, GetParent, GetWindowTextLengthW, GetWindowTextW, HMENU, SW_HIDE, SendMessageW, SetWindowTextW, ShowWindow,
    WINDOW_EX_STYLE, WINDOW_STYLE, WM_CHAR, WM_KEYDOWN, WM_MOUSEWHEEL, WM_NCDESTROY, WM_SETFONT, WS_CHILD, WS_TABSTOP, WS_VSCROLL,
};
use windows::core::{PCWSTR, w};

const ES_MULTILINE: u32 = 0x0004;
const ES_PASSWORD: u32 = 0x0020;
const ES_AUTOVSCROLL: u32 = 0x0040;
const ES_AUTOHSCROLL: u32 = 0x0080;
const ES_WANTRETURN: u32 = 0x1000;
const EM_SETSEL: u32 = 0x00B1;
const EM_SETLIMITTEXT: u32 = 0x00C5;

/// C `screen_mcp_settings_edit_text`: the Edit's text with LF line ends ("" without one).
pub(crate) fn edit_text(edit: Option<HWND>) -> String {
    let Some(edit) = edit else { return String::new() };
    // SAFETY: the buffer is as long as the text plus its terminator.
    let raw = unsafe {
        let n = GetWindowTextLengthW(edit).max(0) as usize;
        let mut buf = vec![0u16; n + 1];
        let got = GetWindowTextW(edit, &mut buf).max(0) as usize;
        wide_to_utf8(&buf[..got.min(n)])
    };
    raw.replace("\r\n", "\n")
}

/// C `screen_mcp_settings_set_text`: LF line ends become the Edit's CRLF.
pub(crate) fn set_text(edit: HWND, text: &str) {
    let wide = utf8_to_wide(&text.replace('\n', "\r\n"));
    // SAFETY: `wide` is NUL-terminated and outlives the call.
    let _ = unsafe { SetWindowTextW(edit, PCWSTR(wide.as_ptr())) };
}

/// Skip escaped backslashes so literal \\u0000 remains ordinary text.
fn nul_escape(text: &str) -> bool {
    let b = text.as_bytes();
    let mut p = 0;
    while p < b.len() {
        if b[p] == b'\\' {
            p += 1;
            if p >= b.len() {
                break;
            }
            if b[p..].starts_with(b"u0000") {
                return true;
            }
        }
        p += 1;
    }
    false
}

fn note(doc: &mut Doc, w: i32, text: &str) {
    doc.text(0, w, text, FontId::Footnote, theme().muted, DT_LEFT | DT_WORDBREAK);
    doc.space(px(12));
}

impl McpForm {
    /// C `screen_mcp_settings_fill`: the stored row, dropping the draft.
    pub(crate) fn fill(&mut self) {
        self.filling = true;
        self.stdio = self.row.get("transport").str() == Some("stdio");
        self.enabled = !self.row.get("enabled").bool_is(false);
        self.loopback = self.row.get("oauthRedirect").str() == Some("loopback");
        self.repos = if self.row.get("repos").is_array() { self.row.get("repos").clone() } else { Json::array() };
        self.all = self.repos.count() == 0;
        for f in 0..F_CALLBACK {
            let Some(e) = self.edits[f] else { continue };
            let text = match f {
                F_ARGS => {
                    let args = self.row.get("args");
                    if args.is_array() { args.serialize(false) } else { "[]".to_string() }
                }
                F_HEADERS | F_ENV => "{}".to_string(),
                F_CLIENT_SECRET => String::new(),
                _ => FIELDS[f].key.map_or("", |k| self.row.get(k).str_or("")).to_string(),
            };
            set_text(e, &text);
        }
        self.secrets = [McpSecretMode::Keep; 3];
        self.dirty = false;
        self.conflict = false;
        self.filling = false;
    }

    /// C `screen_mcp_settings_changed`.
    pub(crate) fn changed(&mut self, cx: &Cx) {
        if self.filling || self.dirty {
            return;
        }
        self.dirty = true;
        cx.relayout();
        cx.header_changed();
    }

    /// C `screen_mcp_settings_repaint`.
    pub(crate) fn repaint(&self, cx: &Cx) {
        cx.relayout();
        cx.header_changed();
    }

    /// C `screen_mcp_settings_error_text`.
    pub(crate) fn error_text(&mut self, cx: &Cx, error: &str) {
        self.read_error = false;
        self.error = Some(error.to_string());
        self.repaint(cx);
    }

    fn field_shown(&self, f: usize) -> bool {
        if FIELDS[f].tab != self.tab {
            return false;
        }
        match f {
            F_URL => !self.stdio,
            F_COMMAND | F_ARGS => self.stdio,
            F_HEADERS => !self.stdio && self.secrets[0] == McpSecretMode::Replace,
            F_ENV => self.stdio && self.secrets[1] == McpSecretMode::Replace,
            F_CLIENT_SECRET => self.secrets[2] == McpSecretMode::Replace,
            F_CALLBACK => self.sign_in.can_finish(),
            _ => true,
        }
    }

    fn repos_changed(&self) -> bool {
        let stored = self.row.get("repos");
        if self.all {
            return stored.count() != 0;
        }
        if stored.count() != self.repos.count() {
            return true;
        }
        stored.items().iter().any(|s| !self.repos.items().iter().any(|r| s.equal(r)))
    }

    /// C `screen_mcp_settings_body_now`: the create or update body from the fields, or why it cannot be sent.
    pub(crate) fn body_now(&self) -> Result<Json, String> {
        let mut fields = Json::object();
        for f in 0..F_CALLBACK {
            let key = FIELDS[f].key.unwrap_or_default();
            let text = edit_text(self.edits[f]);
            if f == F_URL && self.id != 0.0 && !self.stdio && self.row.get("transport").str() == Some("http") {
                let unchanged = Some(strutil::trim(&text)) == self.row.get("url").str();
                if unchanged {
                    continue;
                }
            }
            let authored_json = (f == F_ARGS && self.stdio)
                || (f == F_HEADERS && !self.stdio && self.secrets[0] == McpSecretMode::Replace)
                || (f == F_ENV && self.stdio && self.secrets[1] == McpSecretMode::Replace);
            if authored_json && nul_escape(&text) {
                return Err(format!("{} must not contain NUL escapes.", FIELDS[f].label));
            }
            if matches!(f, F_ARGS | F_HEADERS | F_ENV) {
                fields.set(key, Json::parse_str(&text).unwrap_or_default());
            } else {
                fields.set(key, text);
            }
        }
        fields.set("transport", if self.stdio { "stdio" } else { "http" });
        fields.set("oauthRedirect", if self.loopback { "loopback" } else { "callback" });
        fields.set_bool("enabled", self.enabled);
        fields.set("repos", if self.all { Json::array() } else { self.repos.clone() });
        if self.enabled && !self.all && self.repos.count() == 0 {
            return Err("Select at least one repository, or choose all; disable the server to mount it nowhere.".to_string());
        }
        let (headers, env) = if self.stdio { (McpSecretMode::Keep, self.secrets[1]) } else { (self.secrets[0], McpSecretMode::Keep) };
        let mut body = mcp_form_body(&fields, headers, env, self.secrets[2])?;
        if self.id != 0.0 && !self.repos_changed() {
            body.remove("repos");
        }
        if self.id != 0.0 && body.get("transport").equal(self.row.get("transport")) {
            // Core checks connections by key presence, so metadata edits must omit unchanged connection fields.
            const CONNECTION: [&str; 8] =
                ["transport", "url", "command", "args", "oauthClientId", "oauthScope", "oauthClientName", "oauthRedirect"];
            for k in CONNECTION {
                if body.get(k).equal(self.row.get(k)) {
                    body.remove(k);
                }
            }
        }
        Ok(body)
    }

    fn field(&mut self, doc: &mut Doc, w: i32, f: usize) {
        if !self.field_shown(f) {
            return;
        }
        doc.field_label(0, w, FIELDS[f].label, theme().ink, None);
        doc.space(px(6));
        let h = if FIELDS[f].multi { px(100) } else { px(36) };
        let r = RECT { left: 0, top: doc.y, right: w, bottom: doc.y + h };
        let i = doc.add(
            &r,
            Paint::Custom(Box::new(|_doc, _item, cv, rc| {
                let t = theme();
                cv.fill_round_rect(rc, px(6), t.raise, t.line);
            })),
        );
        if let Some(it) = doc.item_mut(i) {
            it.action = ACT_FOCUS;
            it.arg = f as isize;
        }
        self.rects[f] = RECT { left: px(8), top: r.top + px(7), right: w - px(8), bottom: r.bottom - px(7) };
        self.laid[f] = true;
        doc.y = r.bottom + px(14);
    }

    /// C `screen_mcp_settings_selected`.
    pub(crate) fn selected(&self, repo: &str) -> bool {
        self.repos.items().iter().any(|r| r.str() == Some(repo))
    }

    fn secret_mode(&self, doc: &mut Doc, w: i32, index: usize, title: &str, names: &Json) {
        const MODES: [&str; 3] = ["Keep stored", "Replace whole set", "Clear stored"];
        let stored = if index == 2 {
            (if self.row.get("hasOAuthClientSecret").bool_is(true) { "stored" } else { "none stored" }).to_string()
        } else {
            names.serialize(false)
        };
        let label = format!("{title}: {} ({stored})", MODES[mode_index(self.secrets[index])]);
        doc.button(0, w, &label, ButtonStyle::Bordered, ACT_SECRET, index as isize, !self.busy());
        doc.space(px(12));
    }

    /// C `screen_mcp_settings_form_layout`.
    pub(crate) fn form_layout(&mut self, _cx: &Cx, doc: &mut Doc) {
        let w = doc.width;
        self.laid = [false; F_COUNT];
        if !self.account_current() {
            note(
                doc,
                w,
                "MCP settings require the same connected account, an Admin token and a server offering the MCP API. Reopen Settings after reconnecting.",
            );
            return;
        }
        let busy = self.busy();
        let (mut tx, mut ty) = (0, doc.y);
        for (t, tab) in ["Connection", "Repositories", "Advanced OAuth"].into_iter().enumerate() {
            doc_tab(doc, &mut tx, &mut ty, 0, w, px(42), '\u{E713}', tab, None, self.tab == t, ACT_TAB, t as isize);
        }
        doc.y = ty + px(50);
        if let Some(e) = &self.error {
            doc.notice_box(0, w, e);
            doc.space(px(14));
        }
        if self.conflict {
            note(
                doc,
                w,
                "This server's configuration changed on core. Your draft is preserved; reload the current fields or confirm replacing them when saving.",
            );
            doc.button(0, w, "Reload current server fields", ButtonStyle::Bordered, ACT_RELOAD, 0, !busy);
            doc.space(px(12));
        }
        if self.tab == 0 {
            let status = self.row.get("status").str_or("unchecked").to_string();
            let signed = if self.row.get("signedIn").bool_is(true) { " \u{00B7} OAuth sign-in stored" } else { "" };
            note(doc, w, &format!("Status: {status}{signed}"));
            if let Some(diagnostic) = self.row.get("error").str_nonempty() {
                note(doc, w, diagnostic);
            }
            if self.id != 0.0 {
                let can = !busy && !self.dirty && !self.uncertain && mcp_settings_supported("connect_mcp_server");
                doc.button(0, w, "Check connection", ButtonStyle::Bordered, ACT_CONNECT, 0, can);
                doc.space(px(8));
                if !self.stdio {
                    doc.button(0, w, "Sign in again", ButtonStyle::Bordered, ACT_SIGN_IN, 0, can);
                    doc.space(px(8));
                }
            }
            if self.sign_in.url.is_some() && !self.sign_in.blocked {
                note(
                    doc,
                    w,
                    if self.sign_in.paste {
                        "Approve in the browser, then paste the complete callback address, even if that page cannot load."
                    } else {
                        "Approve in the browser; core finishes the callback. Status refreshes while this screen is active."
                    },
                );
                doc.button(0, w, "Open sign-in in browser", ButtonStyle::Bordered, ACT_BROWSER, 0, !busy && !self.dirty);
                doc.space(px(8));
                self.field(doc, w, F_CALLBACK);
                if self.sign_in.paste {
                    let can = !busy && !self.dirty && mcp_settings_supported("finish_mcp_sign_in");
                    doc.button(0, w, "Finish sign-in", ButtonStyle::Prominent, ACT_FINISH, 0, can);
                    doc.space(px(12));
                }
            } else if status == "needs-sign-in" {
                note(
                    doc,
                    w,
                    "There is no usable sign-in link. It may have expired, been used, or been invalidated. Choose Sign in again to start a fresh attempt.",
                );
            }
            let transport = if self.stdio { "Transport: stdio" } else { "Transport: HTTP" };
            doc.button(0, w, transport, ButtonStyle::Bordered, ACT_TRANSPORT, 0, !busy);
            doc.space(px(12));
            note(
                doc,
                w,
                "Commands, environment and loopback endpoints run on the core machine. Core mounts tools into Claude/Codex turns; changes apply on their next turn.",
            );
            for f in F_NAME..=F_ARGS {
                self.field(doc, w, f);
            }
            let (index, title, names) = if self.stdio { (1, "Environment", "envNames") } else { (0, "Headers", "headerNames") };
            let names = self.row.get(names).clone();
            self.secret_mode(doc, w, index, title, &names);
            note(
                doc,
                w,
                "Keep omits secrets from the save. Replace sends the whole set as a JSON object, including unchanged entries. Clear sends an empty object. An Authorization header bypasses OAuth. Switching transport removes the other transport's secrets on core.",
            );
            self.field(doc, w, F_HEADERS);
            self.field(doc, w, F_ENV);
        } else if self.tab == 1 {
            let enabled = if self.enabled { "Enabled: sessions get this server" } else { "Disabled: no sessions get this server" };
            doc.button(0, w, enabled, ButtonStyle::Bordered, ACT_ENABLED, 0, !busy);
            doc.space(px(12));
            let all = if self.all { "All repositories (including future ones)" } else { "Selected repositories" };
            doc.button(0, w, all, ButtonStyle::Bordered, ACT_ALL, 0, !busy);
            doc.space(px(12));
            if !self.all {
                let projects = settings_project_rows();
                for (i, p) in projects.items().iter().enumerate() {
                    let Some(repo) = p.get("repo").str_nonempty() else { continue };
                    let inactive = if p.get("enabled").bool_is(false) { " (inactive project)" } else { "" };
                    let label = format!("{} {repo}{inactive}", if self.selected(repo) { "[x]" } else { "[ ]" });
                    doc.button(0, w, &label, ButtonStyle::Bordered, ACT_REPO, i as isize, !busy);
                    doc.space(px(6));
                }
                // Keep assignments that disappeared from the project picker visible and removable.
                for (i, r) in self.repos.items().iter().enumerate() {
                    let repo = r.str();
                    let known = projects.items().iter().any(|p| p.get("repo").str() == repo);
                    if !known {
                        let label = format!("[x] {} (unavailable; click to remove)", repo.unwrap_or("(null)"));
                        doc.button(0, w, &label, ButtonStyle::Bordered, ACT_REPO, -(i as isize) - 1, !busy);
                        doc.space(px(6));
                    }
                }
            }
        } else {
            for f in F_CLIENT_ID..=F_CLIENT_NAME {
                self.field(doc, w, f);
            }
            self.secret_mode(doc, w, 2, "Client secret", &Json::Null);
            note(doc, w, "Keep omits the client secret. Replace sends the new value as typed. Clear sends an empty string.");
            let redirect = if self.loopback { "Redirect: loopback (paste back)" } else { "Redirect: core callback" };
            doc.button(0, w, redirect, ButtonStyle::Bordered, ACT_REDIRECT, 0, !busy);
        }
        doc.space(px(30));
    }

    /// C `screen_mcp_settings_form_header`.
    pub(crate) fn form_header(&mut self, _cx: &Cx, info: &mut HeaderInfo) {
        info.title = if self.id != 0.0 { self.row.get("label").str_or("MCP server").to_string() } else { "New MCP server".to_string() };
        info.subtitle = format!("MCP settings{}", if self.dirty { " \u{00B7} unsaved changes" } else { "" });
        if !self.account_current() {
            return;
        }
        let save_op = if self.id != 0.0 { "update_mcp_server" } else { "create_mcp_server" };
        info.buttons.push(HeaderButton {
            glyph: '\u{E74E}',
            action: ACT_SAVE,
            prominent: true,
            label: "Save".to_string(),
            enabled: self.can_save() && mcp_settings_supported(save_op),
            ..Default::default()
        });
        if self.id != 0.0 {
            info.buttons.push(HeaderButton {
                glyph: '\u{E74D}',
                action: ACT_DELETE,
                destructive: true,
                tip: Some("Delete MCP server".to_string()),
                enabled: !self.busy() && mcp_settings_supported("delete_mcp_server"),
                ..Default::default()
            });
        }
    }

    /// C `screen_mcp_settings_form_place`.
    pub(crate) fn form_place(&mut self, cx: &Cx, content: &RECT, scroll_y: i32) {
        let Some(pane) = cx.pane() else { return };
        let enable = self.account_current() && !self.busy();
        for f in 0..F_COUNT {
            let Some(e) = self.edits[f] else { continue };
            // SAFETY: our own child Edit.
            let _ = unsafe { EnableWindow(e, enable) };
            if !self.shown || !self.laid[f] {
                // SAFETY: hides our own child Edit.
                let _ = unsafe { ShowWindow(e, SW_HIDE) };
                continue;
            }
            pane.place_clipped(e, &self.rects[f], content, scroll_y);
        }
    }

    /// Tab from field `from`: the next (or previous) laid field, scrolled into view.
    fn tab_from(&self, cx: &Cx, from: usize, step: isize) {
        let n = F_COUNT as isize;
        for k in 1..=n {
            let f = ((from as isize + step * k + n) % n) as usize;
            if !self.laid[f] {
                continue;
            }
            if let Some(pane) = cx.pane() {
                let content = pane.content_rect();
                let top = pane.scroll_y();
                if self.rects[f].top < top || self.rects[f].bottom > top + content.bottom - content.top {
                    pane.scroll_to(self.rects[f].top);
                }
            }
            if let Some(e) = self.edits[f] {
                // SAFETY: focuses our own child Edit.
                let _ = unsafe { SetFocus(Some(e)) };
            }
            break;
        }
    }

    /// C `screen_mcp_settings_ensure_controls`.
    pub(crate) fn ensure_controls(&mut self, cx: &Cx) {
        if self.edits[0].is_some() {
            return;
        }
        let Some(owner) = cx.hwnd() else { return };
        for (f, def) in FIELDS.iter().enumerate() {
            let kind = if def.multi { ES_MULTILINE | ES_AUTOVSCROLL | ES_WANTRETURN | WS_VSCROLL.0 } else { ES_AUTOHSCROLL };
            let style = WS_CHILD | WS_TABSTOP | WINDOW_STYLE(kind | if def.secret { ES_PASSWORD } else { 0 });
            // SAFETY: a child Edit of the pane, destroyed in `destroy`; its subclass frees its data on WM_NCDESTROY.
            let edit = unsafe {
                let module = GetModuleHandleW(None).ok().map(Into::into);
                let id = ID_FIELD + f as i32;
                let Ok(e) = CreateWindowExW(WINDOW_EX_STYLE(0), w!("EDIT"), w!(""), style, 0, 0, 10, 10, Some(owner), Some(HMENU(id as isize as _)), module, None)
                else {
                    continue;
                };
                SendMessageW(e, WM_SETFONT, Some(WPARAM(font(FontId::Mono).0 as usize)), Some(LPARAM(1)));
                SendMessageW(e, EM_SETLIMITTEXT, Some(WPARAM(300000)), Some(LPARAM(0)));
                let data = Box::into_raw(Box::new(cx.screen().downgrade())) as usize;
                if !SetWindowSubclass(e, Some(edit_proc), f, data).as_bool() {
                    drop(Box::from_raw(data as *mut WeakScreen));
                }
                e
            };
            self.edits[f] = Some(edit);
        }
        self.fill();
    }
}

fn with_form(data: usize, f: impl FnOnce(&mut McpForm, &Cx) + 'static) {
    // SAFETY: `data` is the `Box<WeakScreen>` the subclass holds until WM_NCDESTROY.
    let weak = unsafe { &*(data as *const WeakScreen) };
    if let Some(screen) = weak.upgrade() {
        screen.call(move |s, cx| {
            if let Some(form) = s.as_any_mut().downcast_mut::<McpForm>() {
                f(form, cx);
            }
        });
    }
}

/// Tab and Shift+Tab move between the laid fields, Ctrl+S saves, Ctrl+A selects all; the wheel scrolls the pane.
unsafe extern "system" fn edit_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM, id: usize, data: usize) -> LRESULT {
    // SAFETY: Win32 calls on this subclassed Edit and its parent; `data` is freed once, on WM_NCDESTROY.
    unsafe {
        let down = |vk: u16| GetKeyState(vk as i32) as u16 & 0x8000 != 0;
        if msg == WM_KEYDOWN {
            let vk = wp.0 as u16;
            if vk == VK_TAB.0 {
                let step = if down(VK_SHIFT.0) { -1 } else { 1 };
                with_form(data, move |s, cx| s.tab_from(cx, id, step));
                return LRESULT(0);
            }
            if down(VK_CONTROL.0) && vk == u16::from(b'S') {
                with_form(data, |s, cx| s.form_save(cx));
                return LRESULT(0);
            }
            if down(VK_CONTROL.0) && vk == u16::from(b'A') {
                SendMessageW(hwnd, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
                return LRESULT(0);
            }
        }
        if msg == WM_CHAR && matches!(wp.0, 0x09 | 0x13 | 0x01) {
            return LRESULT(0);
        }
        if msg == WM_MOUSEWHEEL {
            if let Ok(parent) = GetParent(hwnd) {
                SendMessageW(parent, msg, Some(wp), Some(lp));
            }
            return LRESULT(0);
        }
        if msg == WM_NCDESTROY {
            let _ = RemoveWindowSubclass(hwnd, Some(edit_proc), id);
            drop(Box::from_raw(data as *mut WeakScreen));
        }
        DefSubclassProc(hwnd, msg, wp, lp)
    }
}
