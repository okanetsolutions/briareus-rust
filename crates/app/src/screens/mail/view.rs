//! Port of app/screen_mail_view.c: the header, the page (the Mailbox tab, sign-in, account cards, the connect
//! buttons) and the Label field, a native Edit placed over the box the layout draws.

use super::internal::*;
use super::mail_settings_offered;
use crate::common::doc_tab;
use crate::doc::{BadgeSpec, ButtonSpec, ButtonStyle, Doc};
use crate::screens::{Cx, HeaderButton, HeaderInfo, WeakScreen};
use crate::store;
use crate::theme::{
    DT_SINGLELINE, DT_WORDBREAK, FontId, blend, edit_line_height, font, format_relative, px, theme, theme_apply_control,
};
use briareus_core::mail::{MailAccount, mail_settings_body};
use briareus_core::strutil::{self, utf8_to_wide, wide_to_utf8};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{CreateRectRgn, EqualRect, HRGN, IntersectRect, SetWindowRgn};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{EM_SETCUEBANNER, EM_SETLIMITTEXT, EM_SETSEL};
use windows::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, GetKeyState, IsWindowEnabled, SetFocus, VK_CONTROL, VK_ESCAPE, VK_RETURN};
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, EN_CHANGE, EN_KILLFOCUS, EN_SETFOCUS, GetClientRect, GetParent, GetWindowTextLengthW, GetWindowTextW, HMENU,
    MoveWindow, SW_HIDE, SW_SHOWNA, SendMessageW, SetWindowTextW, ShowWindow, WINDOW_EX_STYLE, WINDOW_STYLE, WM_CHAR, WM_KEYDOWN,
    WM_MOUSEWHEEL, WM_NCDESTROY, WM_SETFONT, WS_CHILD, WS_TABSTOP,
};
use windows::core::{PCWSTR, w};

const ES_AUTOHSCROLL: u32 = 0x0080;
const SUBTITLE: &str = "Gmail and Outlook. Read-only until you enable mail actions.";

/// C `screen_mail_edit_text`.
pub fn edit_text(edit: HWND) -> String {
    // SAFETY: the buffer is as long as the text plus its terminator.
    unsafe {
        let n = GetWindowTextLengthW(edit).max(0) as usize;
        let mut buf = vec![0u16; n + 1];
        let got = GetWindowTextW(edit, &mut buf).max(0) as usize;
        wide_to_utf8(&buf[..got.min(n)])
    }
}

/// C `screen_mail_set_edit_text`.
pub fn set_edit_text(edit: HWND, text: &str) {
    let wide = utf8_to_wide(text);
    // SAFETY: `wide` is NUL-terminated and outlives the call.
    unsafe {
        let _ = SetWindowTextW(edit, PCWSTR(wide.as_ptr()));
    }
}

fn title_of(a: &MailAccount) -> &str {
    match a.label.as_deref() {
        Some(label) if !label.is_empty() => label,
        _ => &a.email,
    }
}

fn has_label(a: &MailAccount) -> bool {
    a.label.as_deref().is_some_and(|l| !l.is_empty())
}

fn button(text: &str, style: ButtonStyle, action: i32, arg: isize, enabled: bool) -> ButtonSpec {
    ButtonSpec { glyph: '\0', text: text.to_string(), style, action, arg, enabled }
}

impl MailScreen {
    /// C `screen_mail_header`.
    pub(crate) fn fill_header(&self, info: &mut HeaderInfo) {
        if self.focus > 0
            && let Some(a) = self.accounts.find(self.focus)
        {
            let title = title_of(a);
            info.title = if title.is_empty() { "Mailbox".to_string() } else { title.to_string() };
            info.subtitle = if has_label(a) && !a.email.is_empty() { a.email.clone() } else { SUBTITLE.to_string() };
            if store::supports("update_mail_account") {
                info.buttons.push(HeaderButton {
                    glyph: '\u{E74E}',
                    action: ACT_SAVE,
                    enabled: self.dirty && self.can_write("update_mail_account"),
                    tip: Some("Save this mailbox (Ctrl+S)".to_string()),
                    label: if self.label_write { "Saving\u{2026}" } else { "Save" }.to_string(),
                    destructive: false,
                    prominent: true,
                });
            }
            return;
        }
        info.title = "Mail accounts".to_string();
        info.subtitle = SUBTITLE.to_string();
    }

    fn account_card(&self, doc: &mut Doc, x: i32, w: i32, a: &MailAccount) {
        let t = theme();
        let pad = px(14);
        let bx = doc.box_begin(x, w, pad, t.raise, t.line, px(8));
        let (ix, iw) = (x + pad, w - pad * 2);
        let title = title_of(a);
        doc.text(ix, iw, if title.is_empty() { "Mailbox" } else { title }, FontId::SubheadlineSemibold, t.ink, DT_WORDBREAK);
        if has_label(a) && !a.email.is_empty() {
            doc.space(px(2));
            doc.text(ix, iw, &a.email, FontId::Caption, t.muted, DT_WORDBREAK);
        }
        doc.space(px(8));
        let status = a.status.as_deref();
        let status_color = match status {
            Some("connected") => t.ok,
            Some("reauth") => t.warn,
            _ => t.muted,
        };
        let days = format!("{} day{}", a.sync_days, if a.sync_days == 1 { "" } else { "s" });
        let counts = format!("{} messages, {} unread", a.messages, a.unread);
        let badge = |text: &str, color| BadgeSpec { glyph: '\0', text: text.to_string(), color, chip: true };
        let badges = [
            badge(if a.provider.is_empty() { "mail" } else { &a.provider }, t.accent),
            badge(status.unwrap_or("unknown"), status_color),
            badge(if a.enabled { "Enabled" } else { "Disabled" }, if a.enabled { t.ok } else { t.muted }),
            badge(&days, t.muted),
            badge(&counts, t.muted),
        ];
        doc.badges(ix, iw, &badges, t.raise);
        let last = if a.last_sync_at != 0.0 { format_relative((a.last_sync_at / 1000.0) as i64) } else { "never".to_string() };
        let sync = format!("Last sync {last}{}", if a.syncing { "  \u{00B7}  Syncing" } else { "" });
        doc.space(px(8));
        doc.text(ix, iw, &sync, FontId::Caption, t.muted, DT_WORDBREAK);
        if let Some(error) = a.last_sync_error.as_deref().filter(|e| !e.is_empty()) {
            doc.space(px(8));
            doc.notice(ix, iw, error);
        }
        if status == Some("reauth") {
            doc.space(px(8));
            doc.notice(ix, iw, "Provider access expired or was revoked. Sign in again with this mailbox.");
        }
        let edit = self.can_write("update_mail_account");
        let connect = self.can_write("connect_mail_account") && self.accounts.provider_available(&a.provider);
        let id = a.id as isize;
        let buttons = [
            (button(if a.enabled { "Disable" } else { "Enable" }, ButtonStyle::Bordered, ACT_ENABLED, id, edit), "update_mail_account"),
            (button("Sync days", ButtonStyle::Bordered, ACT_DAYS, id, edit), "update_mail_account"),
            (button("Sign in again", ButtonStyle::Bordered, ACT_REAUTH, id, connect), "connect_mail_account"),
            (button("Enable mail actions", ButtonStyle::Bordered, ACT_MANAGE, id, connect), "connect_mail_account"),
            (
                button(
                    "Sync now",
                    ButtonStyle::Bordered,
                    ACT_SYNC,
                    id,
                    self.can_write("sync_mail_account") && !a.syncing && status == Some("connected"),
                ),
                "sync_mail_account",
            ),
            (button("Disconnect", ButtonStyle::Destructive, ACT_DELETE, id, self.can_write("delete_mail_account")), "delete_mail_account"),
        ];
        let offered: Vec<ButtonSpec> = buttons.into_iter().filter(|(_, op)| store::supports(op)).map(|(b, _)| b).collect();
        if !offered.is_empty() {
            doc.space(px(12));
            doc.button_row(ix, iw, &offered);
        }
        if store::supports("connect_mail_account") {
            doc.space(px(8));
            doc.text(
                ix,
                iw,
                "Enable mail actions requests permission to send and move mail, including moving messages to trash. Approve access in your provider's sign-in window.",
                FontId::Caption,
                t.muted,
                DT_WORDBREAK,
            );
        }
        doc.box_end(bx, pad);
        doc.space(px(12));
    }

    fn label_differs(&self) -> bool {
        let Some(edit) = self.label_edit.filter(|_| self.focus > 0) else { return false };
        edit_text(edit) != self.saved_label()
    }

    fn label_changed(&mut self, cx: &Cx) {
        if self.filling {
            return;
        }
        let dirty = self.label_differs();
        if dirty == self.dirty {
            return;
        }
        self.dirty = dirty;
        cx.header_changed();
        cx.relayout();
    }

    /// C `screen_mail_label_fill`.
    pub(crate) fn label_fill(&mut self) {
        let Some(edit) = self.label_edit else { return };
        if self.dirty || self.focus <= 0 || self.accounts.find(self.focus).is_none() {
            return;
        }
        self.filling = true;
        set_edit_text(edit, &self.saved_label().to_string());
        self.filling = false;
        self.dirty = false;
    }

    /// C `screen_mail_label_ensure`: the Label edit is made once the screen has a pane.
    pub(crate) fn label_ensure(&mut self, cx: &Cx) {
        if self.label_edit.is_some() {
            return;
        }
        let Some(owner) = cx.hwnd() else { return };
        // SAFETY: a child Edit of the pane, destroyed in `release`; its subclass frees its data on WM_NCDESTROY.
        let edit = unsafe {
            let module = GetModuleHandleW(None).ok().map(Into::into);
            let style = WS_CHILD | WS_TABSTOP | WINDOW_STYLE(ES_AUTOHSCROLL);
            let id = HMENU(ID_MAIL_LABEL as isize as _);
            let Ok(edit) = CreateWindowExW(WINDOW_EX_STYLE(0), w!("EDIT"), w!(""), style, 0, 0, 10, 10, Some(owner), Some(id), module, None)
            else {
                return;
            };
            SendMessageW(edit, WM_SETFONT, Some(WPARAM(font(FontId::Body).0 as usize)), Some(LPARAM(1)));
            // The server refuses a label longer than 200 characters.
            SendMessageW(edit, EM_SETLIMITTEXT, Some(WPARAM(200)), Some(LPARAM(0)));
            let cue = utf8_to_wide("shown in the mail menu");
            SendMessageW(edit, EM_SETCUEBANNER, Some(WPARAM(1)), Some(LPARAM(cue.as_ptr() as isize)));
            let data = Box::into_raw(Box::new(cx.screen().downgrade())) as usize;
            if !SetWindowSubclass(edit, Some(label_proc), ID_MAIL_LABEL as usize, data).as_bool() {
                drop(Box::from_raw(data as *mut WeakScreen));
            }
            theme_apply_control(edit);
            edit
        };
        self.label_edit = Some(edit);
        self.label_fill();
    }

    /// C `screen_mail_label_save`.
    pub(crate) fn label_save(&mut self, cx: &Cx) {
        let Some(edit) = self.label_edit else { return };
        if !self.dirty || !self.can_write("update_mail_account") {
            return;
        }
        let Some(a) = self.accounts.find(self.focus) else { return };
        let label = strutil::trim(&edit_text(edit)).to_string();
        if label == a.label.as_deref().unwrap_or("") {
            self.filling = true;
            set_edit_text(edit, &label);
            self.filling = false;
            self.dirty = false;
            cx.header_changed();
            cx.relayout();
            return;
        }
        let (id, enabled, days) = (a.id, a.enabled, a.sync_days.to_string());
        let Some(mut body) = mail_settings_body(Some(&label), enabled, &days) else { return };
        body.remove("enabled");
        body.remove("syncDays");
        body.set_num("id", f64::from(id));
        self.label_write = true;
        self.submit_write(cx, "update_mail_account", body, id);
        repaint(cx);
    }

    /// The Label box, as a project form lays its fields out. The edit itself is placed over it.
    fn label_field(&mut self, cx: &Cx, doc: &mut Doc, x: i32, w: i32) {
        let t = theme();
        self.label_ensure(cx);
        let on = store::supports("update_mail_account") && !self.blocked;
        doc.field_label(x, w, "Label", if on { t.ink } else { t.muted }, None);
        doc.space(px(6));
        let (fh, h) = (edit_line_height(FontId::Body), px(36));
        let (edit, focused) = (self.label_edit, self.label_focused.clone());
        let paint = Box::new(move |_: &Doc, _: &crate::doc::Item, cv: &mut crate::canvas::Canvas, rc: &RECT| {
            let t = theme();
            // SAFETY: a plain query of the screen's own Edit; a destroyed handle just reads as disabled.
            let on = edit.is_some_and(|e| unsafe { IsWindowEnabled(e) }.as_bool());
            let border = if focused.get() { t.accent_dim } else { t.line };
            cv.fill_round_rect(rc, px(6), t.raise, if on { border } else { blend(border, t.canvas, 0.5) });
        });
        let top = doc.y;
        doc.custom(x, w, h, paint, ACT_FOCUS, 0);
        let inner = top + (h - fh) / 2;
        self.label_rect = RECT { left: x + px(10), top: inner, right: x + w - px(10), bottom: inner + fh };
        self.label_laid = true;
        if let Some(e) = self.label_edit {
            // SAFETY: our own child Edit.
            unsafe {
                let _ = EnableWindow(e, on);
            }
        }
        doc.space(px(14));
    }

    /// The project settings tab bar, with the one Mailbox tab. A dot follows the title while the label is unsaved.
    fn layout_tab(&self, doc: &mut Doc, w: i32) {
        let h = px(42);
        let (mut tx, mut ty) = (0, doc.y);
        doc_tab(doc, &mut tx, &mut ty, 0, w, h, '\u{E715}', if self.dirty { "Mailbox \u{2022}" } else { "Mailbox" }, None, true, 0, 0);
        doc.y = ty + h;
        doc.rule(0, w);
        doc.space(px(18));
    }

    /// C `screen_mail_layout`.
    pub(crate) fn lay_out(&mut self, cx: &Cx, doc: &mut Doc) {
        let t = theme();
        let col = doc.width;
        let x = px(20);
        let w = col - 2 * x;
        self.label_laid = false;
        doc.space(px(8));
        if !mail_settings_offered() {
            doc.notice(x, w, "Mail settings are unavailable: this server must advertise the mail account route and this device needs an Admin token.");
            return;
        }
        self.layout_tab(doc, col);
        if let Some(error) = &self.error {
            doc.notice_box(x, w, error);
            doc.space(px(12));
        }
        if let Some(notice) = &self.notice {
            doc.text(x, w, notice, FontId::Footnote, t.muted, DT_WORDBREAK);
            doc.space(px(12));
        }
        if !self.loaded {
            if !self.blocked {
                doc.loading(x, w, Some("Loading mail accounts..."));
            }
            return;
        }
        if let Some(sign_in) = &self.sign_in {
            let pad = px(14);
            let bx = doc.box_begin(x, w, pad, t.raise, t.accent_dim, px(8));
            let (ix, iw) = (x + pad, w - pad * 2);
            doc.text(ix, iw, "Finish signing in", FontId::SubheadlineSemibold, t.ink, DT_SINGLELINE);
            doc.space(px(10));
            let writing = store::is_pending(&self.write);
            let paste = !writing && !sign_in.server_finish && tick() >= self.retry_until && store::supports("finish_mail_account");
            let pending = [
                button("Paste callback address", ButtonStyle::Prominent, ACT_FINISH, 0, paste),
                button("Browser finished: refresh", ButtonStyle::Bordered, ACT_BROWSER_DONE, 0, !writing && sign_in.server_finish),
                button("Cancel waiting", ButtonStyle::Bordered, ACT_CANCEL, 0, !writing),
            ];
            doc.button_row(ix, iw, &pending);
            doc.box_end(bx, pad);
            doc.space(px(16));
        }
        if self.focus > 0 {
            let Some(a) = self.accounts.find(self.focus).cloned() else {
                self.label_laid = false;
                doc.text(x, w, "This mailbox is no longer connected.", FontId::Footnote, t.muted, DT_WORDBREAK);
                return;
            };
            self.label_field(cx, doc, x, w);
            self.account_card(doc, x, w, &a);
            return;
        }
        doc.text(x, w, "Add a mailbox", FontId::FootnoteSemibold, t.ink, DT_SINGLELINE);
        doc.space(px(4));
        doc.text(x, w, "Sign-in opens in the browser. Tokens stay on the server.", FontId::Caption, t.muted, DT_WORDBREAK);
        doc.space(px(10));
        let enabled = self.can_write("connect_mail_account");
        let mut connect = Vec::new();
        // Only configured providers appear; each operation also requires its deployed route.
        if self.accounts.gmail && store::supports("connect_mail_account") {
            connect.push(button("Connect Gmail", ButtonStyle::Prominent, ACT_CONNECT, 0, enabled));
        }
        if self.accounts.outlook && store::supports("connect_mail_account") {
            connect.push(button("Connect Outlook", ButtonStyle::Prominent, ACT_CONNECT, 1, enabled));
        }
        if !connect.is_empty() {
            doc.button_row(x, w, &connect);
        }
        if !self.accounts.gmail && !self.accounts.outlook {
            doc.text(x, w, "No mail providers are configured on this server.", FontId::Footnote, t.muted, DT_WORDBREAK);
        }
        if self.accounts.accounts.is_empty() {
            doc.space(px(16));
            doc.text(x, w, "No connected mailboxes yet.", FontId::Footnote, t.muted, DT_WORDBREAK);
        }
    }

    /// C `screen_mail_place`.
    pub(crate) fn place_label(&mut self, cx: &Cx, content: &RECT, scroll_y: i32) {
        let Some(e) = self.label_edit else { return };
        let Some(pane) = cx.pane() else { return };
        // SAFETY: our own child Edit and the pane's window throughout.
        unsafe {
            if !self.shown || !self.label_laid {
                let _ = ShowWindow(e, SW_HIDE);
                return;
            }
            let mut client = RECT::default();
            let _ = GetClientRect(pane.hwnd(), &mut client);
            let m = (client.right - client.left - pane.content_width()) / 2;
            let rc = self.label_rect;
            let r = RECT {
                left: content.left + m + rc.left,
                top: content.top + rc.top - scroll_y,
                right: content.left + m + rc.right,
                bottom: content.top + rc.bottom - scroll_y,
            };
            let mut visible = RECT::default();
            if !IntersectRect(&mut visible, &r, content).as_bool() {
                let _ = ShowWindow(e, SW_HIDE);
                return;
            }
            let _ = MoveWindow(e, r.left, r.top, r.right - r.left, r.bottom - r.top, true);
            let clipped = !EqualRect(&visible, &r).as_bool();
            if clipped {
                let rgn = CreateRectRgn(visible.left - r.left, visible.top - r.top, visible.right - r.left, visible.bottom - r.top);
                SetWindowRgn(e, Some(rgn), true);
            } else if self.label_clipped {
                SetWindowRgn(e, None::<HRGN>, true);
            }
            self.label_clipped = clipped;
            let _ = ShowWindow(e, SW_SHOWNA);
        }
    }

    /// C `screen_mail_command`.
    pub(crate) fn label_command(&mut self, cx: &Cx, id: i32, code: i32) {
        if id != ID_MAIL_LABEL || self.label_edit.is_none() {
            return;
        }
        let code = code as u32;
        if code == EN_CHANGE {
            self.label_changed(cx);
        } else if code == EN_SETFOCUS {
            self.label_focused.set(true);
            if let Some(pane) = cx.pane() {
                let content = pane.content_rect();
                let (top, bottom, y) = (self.label_rect.top - px(40), self.label_rect.bottom + px(16), pane.scroll_y());
                if top < y || bottom > y + (content.bottom - content.top) {
                    pane.scroll_to(top);
                }
                pane.repaint();
            }
        } else if code == EN_KILLFOCUS {
            self.label_focused.set(false);
            if let Some(pane) = cx.pane() {
                pane.repaint();
            }
        }
    }

    /// ACT_FOCUS: the box's click focuses its edit.
    pub(crate) fn focus_label(&self) {
        if let Some(e) = self.label_edit {
            // SAFETY: our own child Edit.
            unsafe {
                if IsWindowEnabled(e).as_bool() {
                    let _ = SetFocus(Some(e));
                }
            }
        }
    }
}

fn key_down(vk: u16) -> bool {
    // SAFETY: reads this thread's keyboard state.
    unsafe { GetKeyState(vk as i32) as u16 & 0x8000 != 0 }
}

/// C `label_proc`. The subclass's reference data is a leaked `Box<WeakScreen>`, taken back on WM_NCDESTROY.
unsafe extern "system" fn label_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM, id: usize, data: usize) -> LRESULT {
    let save = || {
        // SAFETY: `data` is the `Box<WeakScreen>` `label_ensure` gave this subclass; it lives until WM_NCDESTROY.
        if let Some(s) = unsafe { (*(data as *const WeakScreen)).upgrade() } {
            s.with_as(|s: &mut MailScreen, cx| s.label_save(cx));
        }
    };
    let ctrl = key_down(VK_CONTROL.0);
    if msg == WM_KEYDOWN {
        if ctrl && wp.0 == 'S' as usize {
            save();
            return LRESULT(0);
        }
        if ctrl && wp.0 == 'A' as usize {
            // SAFETY: a message to our own Edit.
            unsafe {
                SendMessageW(hwnd, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
            }
            return LRESULT(0);
        }
        if wp.0 == VK_ESCAPE.0 as usize {
            // SAFETY: focusing the pane, the field's parent.
            unsafe {
                let _ = SetFocus(GetParent(hwnd).ok());
            }
            return LRESULT(0);
        }
        if wp.0 == VK_RETURN.0 as usize {
            save();
            return LRESULT(0);
        }
    }
    if msg == WM_CHAR && matches!(wp.0, 0x13 | 0x01 | 0x1b | 0x0d) {
        return LRESULT(0);
    }
    // SAFETY: forwarding to the parent and the subclass chain, as every subclass must.
    unsafe {
        if msg == WM_MOUSEWHEEL {
            if let Ok(parent) = GetParent(hwnd) {
                SendMessageW(parent, msg, Some(wp), Some(lp));
            }
            return LRESULT(0);
        }
        if msg == WM_NCDESTROY {
            let _ = RemoveWindowSubclass(hwnd, Some(label_proc), id);
            drop(Box::from_raw(data as *mut WeakScreen));
        }
        DefSubclassProc(hwnd, msg, wp, lp)
    }
}
