//! Port of app/screen_mail_inbox.c and app/mail_inbox.h: the global synced inbox (Admin tokens, the deployed
//! account and message-list routes). Reads accounts, pages of message summaries and, on selection, one body; every
//! completion is checked against the connection, the screen/filter generation and the deployed route before private
//! content is kept. Parts: `actions` (filters, focus, deletion), `chrome` (pinned controls and menus), `list`, `reader`,
//! `scroll` (page layout and reveal), `widgets` (painters), `reply` (native replies), `internal` (state).

mod actions;
mod chrome;
pub(crate) mod internal;
mod list;
mod reader;
mod reply;
mod scroll;
mod widgets;

use super::{Cx, Screen, ScreenKind, ScreenRef};
use crate::canvas::{Canvas, text_width};
use crate::doc::Doc;
use crate::screens::HeaderInfo;
use crate::screens::mail::{call_tracked, mail_settings_retry_ms};
use crate::store::{self, Request, RequestHandle, RequestOptions, with_store};
use crate::theme::{DT_CENTER, DT_LEFT, DT_SINGLELINE, DT_VCENTER, FontId, px, theme};
use briareus_core::api::ApiClient;
use briareus_core::json::Json;
use briareus_core::mail::{MailAccounts, MailMessage, MailMessages, mail_read_error};
use briareus_core::mail_reply::mail_reply_same_account;
use briareus_core::models::permission_rank;
use internal::*;
use std::sync::Arc;
use windows::Win32::Foundation::{POINT, RECT};
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::UI::Input::KeyboardAndMouse::{VK_DELETE, VK_DOWN, VK_ESCAPE, VK_OEM_2, VK_RETURN, VK_UP};
use windows::Win32::UI::WindowsAndMessaging::{KillTimer, SetTimer};

pub const KIND: ScreenKind = ScreenKind::MailInbox;

/// GetTickCount64: the clock of the store's mail cooldown and the reply deadlines.
pub(crate) fn tick() -> u64 {
    // SAFETY: a plain clock read.
    unsafe { GetTickCount64() }
}

/// The inbox is offered to an Admin token when the catalog has both the account list and the message list
/// (C `mail_inbox_offered`).
pub fn mail_inbox_offered() -> bool {
    with_store(|s| s.has_device && permission_rank(Some(&s.device.permission)) == 2)
        && store::supports("settings_mail_accounts")
        && store::supports("mail_messages")
}

/// Whether a private response may be consumed: the screen is shown, the request went out on the current client with
/// the current screen/filter generation, and the inbox and the call's route are still offered
/// (C `mail_inbox_result_current`). Cancelled requests are never delivered in Rust.
pub fn mail_inbox_result_current(shown: bool, generation: i32, req: &Request, client: Option<&Arc<ApiClient>>) -> bool {
    let Some(client) = client else { return false };
    shown
        && with_store(|s| s.client.as_ref().is_some_and(|c| Arc::ptr_eq(c, client)))
        && req.tag == generation
        && mail_inbox_offered()
        && store::supports(&req.operation)
}

/// Sets the exact thread id without the filter dialog (C `mail_inbox_set_thread_filter`).
pub fn mail_inbox_set_thread_filter(screen: &ScreenRef, thread: &str) {
    screen.with_as(|s: &mut Inbox, _| s.filter.thread = (!thread.is_empty()).then(|| thread.to_string()));
}

/// The inbox screen (C `mail_screen_new`, id "mail").
pub fn new() -> ScreenRef {
    ScreenRef::new(Some("mail"), Inbox::new())
}

/// Which error a failed read reports into (C passed the field's address).
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ErrorSlot {
    Account,
    List,
    Body,
}

type Done = fn(&mut Inbox, &Cx, Request, Option<Arc<ApiClient>>);

impl Inbox {
    /// Whether `client` is the store's client now (both absent included), as the C compared the pointers.
    pub(crate) fn same_client(&self, client: Option<&Arc<ApiClient>>) -> bool {
        with_store(|s| match (s.client.as_ref(), client) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        })
    }

    /// Submits a read or write tagged with the generation; `done` comes back to the live screen with the client it
    /// went out on.
    pub(crate) fn submit(&self, cx: &Cx, operation: &str, args: Json, done: Done) -> RequestHandle {
        let deliver = cx.deliver(move |s: &mut Inbox, cx: &Cx, (req, client): (Request, Option<Arc<ApiClient>>)| done(s, cx, req, client));
        let options = RequestOptions { tag: self.generation, ..Default::default() };
        call_tracked(operation, args, 0, options, move |req, client| deliver((req, client)))
    }

    fn set_error(&mut self, slot: ErrorSlot, text: &str) {
        let text = Some(text.to_string());
        match slot {
            ErrorSlot::Account => self.account_error = text,
            ErrorSlot::List => self.list_error = text,
            ErrorSlot::Body => self.body_error = text,
        }
    }

    /// C `screen_mail_inbox_repaint`.
    pub(crate) fn repaint(&self, cx: &Cx) {
        cx.relayout();
        cx.header_changed();
    }

    /// C `screen_mail_inbox_cancel`: the reads and the poll.
    pub(crate) fn cancel(&mut self, cx: &Cx) {
        self.account_read = None;
        self.list_read = None;
        self.body_read = None;
        if let Some(hwnd) = cx.hwnd() {
            // SAFETY: killing a timer that is not set fails harmlessly.
            unsafe {
                let _ = KillTimer(Some(hwnd), TIMER_INBOX);
            }
        }
    }

    /// C `screen_mail_inbox_clear_selection`.
    pub(crate) fn clear_selection(&mut self, _cx: &Cx) {
        self.reply_cancel();
        self.body_read = None;
        self.body = None;
        self.selected_id = None;
        self.body_error = None;
        self.selected_account = 0;
        self.reveal_open = false;
        self.reveal_block = false;
        self.block_held = false;
        self.page_follow = 0;
    }

    /// C `screen_mail_inbox_reset_list`: a new filter generation from the newest page.
    pub(crate) fn reset_list(&mut self, cx: &Cx) {
        self.list_read = None;
        self.clear_selection(cx);
        self.messages = MailMessages::default();
        self.list_error = None;
        self.notice = None;
        self.limit_note = None;
        self.loaded = false;
        // Old account responses must also be discarded across a filter generation.
        self.account_read = None;
        self.focus_message = -1;
        self.menu = MENU_NONE;
        self.generation = if self.generation == i32::MAX { 1 } else { self.generation + 1 };
    }

    /// C `screen_mail_inbox_clear_private`: forgets every account, row and body.
    pub(crate) fn clear_private(&mut self, cx: &Cx) {
        self.deletion = None;
        self.cancel(cx);
        self.reset_list(cx);
        self.accounts = MailAccounts::default();
        self.accounts_loaded = false;
        self.filter.clear();
        self.account_error = None;
        self.mail_client = None;
        self.kind = KIND_PEOPLE;
        self.group = GROUP_THREADS;
    }

    /// C `screen_mail_inbox_release` (the memory itself goes with the screen).
    pub(crate) fn release(&mut self, cx: &Cx) {
        self.clear_private(cx);
        self.list_error = None;
        self.body_error = None;
    }

    /// C `screen_mail_inbox_current`: a stale connection or a withdrawn inbox clears private content.
    pub(crate) fn current(&mut self, cx: &Cx, req: &Request, client: Option<&Arc<ApiClient>>) -> bool {
        if mail_inbox_result_current(self.shown, self.generation, req, client) {
            return true;
        }
        if !mail_inbox_offered() || !self.same_client(client) {
            self.clear_private(cx);
            self.repaint(cx);
        }
        false
    }

    /// C `screen_mail_inbox_ready`: reads may go out now.
    pub(crate) fn ready(&self) -> bool {
        if self.mail_client.is_some() && !self.same_client(self.mail_client.as_ref()) {
            return false;
        }
        let (active, client, until) = with_store(|s| (s.active, s.client.is_some(), s.mail_retry_until));
        self.shown && !self.modal && !store::is_pending(&self.deletion) && active && client && mail_inbox_offered() && tick() >= until
    }

    /// C `screen_mail_inbox_arm`: the next account poll, after the cooldown or in 30 seconds.
    pub(crate) fn arm(&self, cx: &Cx) {
        let active = with_store(|s| s.active);
        if !self.shown || self.modal || !active || !mail_inbox_offered() {
            return;
        }
        let Some(hwnd) = cx.hwnd() else { return };
        let (now, until) = (tick(), with_store(|s| s.mail_retry_until));
        let delay = if now < until { until - now } else { 30000 };
        // SAFETY: a timer on the pane's own window.
        unsafe {
            SetTimer(Some(hwnd), TIMER_INBOX, delay.min(i32::MAX as u64) as u32, None);
        }
    }

    /// C `screen_mail_inbox_failure`: the safe error, private state cleared on permission or route failures, and the
    /// shared cooldown after transient ones.
    pub(crate) fn failure(&mut self, cx: &Cx, req: &Request, slot: ErrorSlot, detail: bool) {
        let status = req.error.as_ref().map_or(0, |e| e.status);
        self.set_error(slot, mail_read_error(status, detail));
        if status == 401 || status == 403 || (status == 404 && req.operation == "settings_mail_accounts") {
            self.clear_private(cx);
            self.account_error = Some(mail_read_error(status, false).to_string());
            return;
        }
        if status == 409 {
            self.reset_list(cx);
            self.accounts = MailAccounts::default();
            self.accounts_loaded = false;
            self.account_error = Some(mail_read_error(409, false).to_string());
        }
        if status == 429 || status == 503 || status == 0 || status >= 500 {
            let retry_after = req.error.as_ref().map_or(-1.0, |e| e.retry_after);
            let now = tick();
            with_store(|s| {
                if s.mail_failures < 4 {
                    s.mail_failures += 1;
                }
                let until = now + mail_settings_retry_ms(s.mail_failures, retry_after).max(0) as u64;
                if until > s.mail_retry_until {
                    s.mail_retry_until = until;
                }
            });
        }
        self.arm(cx);
    }

    fn body_done(&mut self, cx: &Cx, req: Request, client: Option<Arc<ApiClient>>) {
        self.body_read = None;
        if !self.current(cx, &req, client.as_ref())
            || !self.accounts.readable(self.selected_account)
            || req.args.get("account").int_or(0) != self.selected_account
            || req.args.get("id").str() != self.selected_id.as_deref()
        {
            return;
        }
        if !req.ok {
            if req.error.as_ref().is_some_and(|e| e.status == 404) {
                self.reset_list(cx);
                self.notice = Some(mail_read_error(404, true).to_string());
                // The next account snapshot validates removals before a fresh first page.
                self.load_accounts(cx);
            } else {
                self.failure(cx, &req, ErrorSlot::Body, true);
            }
        } else {
            let fresh = req.result.as_ref().and_then(|r| MailMessage::parse(r.get("message"), true));
            match fresh {
                None => self.body_error = Some("The server returned an unexpected message.".to_string()),
                Some(fresh) if fresh.account_id != self.selected_account || self.selected_id.as_deref() != Some(fresh.id.as_str()) => {
                    self.body_error = Some("The server returned a different message; refresh the list.".to_string());
                }
                Some(fresh) => {
                    self.body = Some(fresh);
                    self.body_error = None;
                    with_store(|s| s.mail_failures = 0);
                }
            }
        }
        self.repaint(cx);
    }

    /// C `screen_mail_inbox_load_body`: only a selection reads a body.
    pub(crate) fn load_body(&mut self, cx: &Cx) {
        if !self.ready() || store::is_pending(&self.body_read) || !store::supports("mail_message") || !self.accounts.readable(self.selected_account)
        {
            return;
        }
        let Some(id) = self.selected_id.clone() else { return };
        let mut args = Json::object();
        args.set_num("account", f64::from(self.selected_account));
        args.set("id", id.as_str());
        self.body_read = Some(self.submit(cx, "mail_message", args, Inbox::body_done));
        self.repaint(cx);
    }

    fn list_done(&mut self, cx: &Cx, req: Request, client: Option<Arc<ApiClient>>) {
        self.list_read = None;
        if !self.current(cx, &req, client.as_ref()) {
            return;
        }
        if !req.ok {
            self.failure(cx, &req, ErrorSlot::List, false);
            if req.error.as_ref().is_some_and(|e| e.status == 404) {
                self.clear_private(cx);
                self.account_error = Some(mail_read_error(404, false).to_string());
            }
        } else {
            match req.result.as_ref().and_then(MailMessages::parse) {
                None => self.list_error = Some("The server returned an unexpected message list.".to_string()),
                Some(mut page) => {
                    let mut valid = page.messages.iter().all(|m| {
                        self.accounts.find(m.account_id).is_some() && (self.filter.account == 0 || m.account_id == self.filter.account)
                    });
                    let cursor = req.args.get("cursor").str();
                    if page.next_cursor.is_some() && page.next_cursor.as_deref() == cursor {
                        valid = false;
                    }
                    if !valid {
                        self.list_error =
                            Some("The page has unexpected accounts or a repeated cursor. Refresh account status and the list.".to_string());
                    } else {
                        // Revoked accounts may still occur in the server's synced copy; skip them without losing older
                        // pages.
                        let next = page.next_cursor.take();
                        page.prune(&self.accounts);
                        page.next_cursor = next;
                        self.messages.append(page);
                        self.loaded = true;
                        with_store(|s| s.mail_failures = 0);
                        self.list_error = None;
                    }
                }
            }
        }
        self.repaint(cx);
    }

    /// C `screen_mail_inbox_load_list`: the first page, or the next with the opaque cursor.
    pub(crate) fn load_list(&mut self, cx: &Cx) {
        if !self.ready()
            || !self.accounts_loaded
            || store::is_pending(&self.list_read)
            || (self.loaded && self.messages.next_cursor.is_none())
        {
            return;
        }
        if self.filter.account != 0 && !self.accounts.readable(self.filter.account) {
            return;
        }
        let cursor = if self.loaded { self.messages.next_cursor.as_deref() } else { None };
        let args = self.filter.args(cursor);
        self.list_read = Some(self.submit(cx, "mail_messages", args, Inbox::list_done));
        self.repaint(cx);
    }

    fn accounts_done(&mut self, cx: &Cx, req: Request, client: Option<Arc<ApiClient>>) {
        self.account_read = None;
        if !self.current(cx, &req, client.as_ref()) {
            return;
        }
        if !req.ok {
            self.failure(cx, &req, ErrorSlot::Account, false);
        } else {
            match req.result.as_ref().and_then(MailAccounts::parse) {
                None => {
                    self.clear_private(cx);
                    self.account_error = Some("The server returned an unexpected account list. Retry account status.".to_string());
                }
                Some(fresh) => {
                    let mut changed = false;
                    for a in &self.accounts.accounts {
                        if self.accounts.readable(a.id) && !fresh.readable(a.id) {
                            changed = true;
                        }
                        if !mail_reply_same_account(Some(a), fresh.find(a.id)) {
                            changed = true;
                        }
                    }
                    for a in &fresh.accounts {
                        if fresh.readable(a.id) && !self.accounts.readable(a.id) {
                            changed = true;
                        }
                    }
                    if changed {
                        // Reload skipped rows as well as clearing removed/revoked accounts.
                        self.reset_list(cx);
                    }
                    let readable_filter = self.filter.account == 0 || fresh.readable(self.filter.account);
                    self.accounts = fresh;
                    self.accounts_loaded = true;
                    // Account polling must not reset backoff while the first message page is still failing.
                    if self.loaded {
                        with_store(|s| s.mail_failures = 0);
                    }
                    if !readable_filter {
                        self.filter.account = 0;
                        self.reset_list(cx);
                    }
                    self.account_error = None;
                    if !self.loaded {
                        self.load_list(cx);
                    }
                }
            }
        }
        self.arm(cx);
        self.repaint(cx);
    }

    /// C `screen_mail_inbox_load_accounts`: account status first; a changed connection starts from nothing.
    pub(crate) fn load_accounts(&mut self, cx: &Cx) {
        if !self.same_client(self.mail_client.as_ref()) {
            self.clear_private(cx);
            self.mail_client = with_store(|s| s.client.clone());
        }
        if !self.ready() || store::is_pending(&self.account_read) {
            self.arm(cx);
            return;
        }
        self.account_read = Some(self.submit(cx, "settings_mail_accounts", Json::object(), Inbox::accounts_done));
        self.repaint(cx);
    }

    /// C `screen_mail_inbox_reload`.
    pub(crate) fn reload(&mut self, cx: &Cx) {
        self.reset_list(cx);
        self.load_accounts(cx);
        self.repaint(cx);
    }

    /// The action `r` takes: the native reply where the open message's mailbox allows it, else the provider's.
    pub(crate) fn reply_key_action(&self) -> i32 {
        if self.reply_allowed() { ACT_REPLY } else { ACT_PROVIDER }
    }
}

fn keycap(cv: &mut Canvas, x: &mut i32, y: i32, h: i32, key: &str) {
    let t = theme();
    let kw = (text_width(key, FontId::Caption2) + px(10)).max(px(18));
    let k = RECT { left: *x, top: y, right: *x + kw, bottom: y + h };
    cv.fill_round_rect(&k, px(4), t.field, t.line);
    let mut kr = k;
    cv.draw_text(key, &mut kr, FontId::Caption2, t.ink, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
    *x += kw + px(4);
}

fn keylabel(cv: &mut Canvas, x: &mut i32, y: i32, h: i32, right: i32, label: &str) {
    let lw = text_width(label, FontId::Caption2);
    if *x + lw > right {
        return;
    }
    let mut l = RECT { left: *x, top: y, right: *x + lw, bottom: y + h };
    cv.draw_text(label, &mut l, FontId::Caption2, theme().muted, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
    *x += lw + px(12);
}

impl Screen for Inbox {
    fn destroy(&mut self, cx: &Cx) {
        // A modal dialog of this screen has returned by now: Rust defers destroy until its callback ends.
        self.clear_private(cx);
        self.shown = false;
        self.release(cx);
    }

    fn layout(&mut self, cx: &Cx, doc: &mut Doc) {
        self.layout_page(cx, doc);
    }

    fn header(&mut self, _cx: &Cx, info: &mut HeaderInfo) {
        info.title = "Mail".to_string();
        info.subtitle.clear();
    }

    fn action(&mut self, cx: &Cx, action: i32, arg: isize, _pt: POINT) {
        self.act(cx, action, arg);
    }

    fn timer(&mut self, cx: &Cx, id: usize) {
        if id != TIMER_INBOX {
            return;
        }
        if let Some(hwnd) = cx.hwnd() {
            // SAFETY: killing the pane window's own timer.
            unsafe {
                let _ = KillTimer(Some(hwnd), id);
            }
        }
        self.load_accounts(cx);
        self.repaint(cx);
    }

    fn footer_height(&mut self, _cx: &Cx, _width: i32) -> i32 {
        if self.shown && mail_inbox_offered() { px(36) } else { 0 }
    }

    fn footer_paint(&mut self, _cx: &Cx, cv: &mut Canvas, rc: &RECT) {
        let t = theme();
        cv.fill_rect(rc, t.canvas);
        cv.draw_line(rc.left, rc.top, rc.right, rc.top, t.line);
        let h = px(18);
        let y = rc.top + (rc.bottom - rc.top - h) / 2;
        let mut x = rc.left + px(14);
        let right = rc.right;
        keycap(cv, &mut x, y, h, "j");
        keycap(cv, &mut x, y, h, "k");
        keylabel(cv, &mut x, y, h, right, "move");
        keycap(cv, &mut x, y, h, "Enter");
        keylabel(cv, &mut x, y, h, right, "open");
        keycap(cv, &mut x, y, h, "Esc");
        keylabel(cv, &mut x, y, h, right, "close");
        keycap(cv, &mut x, y, h, "r");
        keylabel(cv, &mut x, y, h, right, "reply");
        keycap(cv, &mut x, y, h, "Del");
        let del = if store::supports("delete_mail_message") { "delete message" } else { "delete at provider" };
        keylabel(cv, &mut x, y, h, right, del);
        keycap(cv, &mut x, y, h, "m");
        keylabel(cv, &mut x, y, h, right, "open at provider");
        keycap(cv, &mut x, y, h, "a");
        keylabel(cv, &mut x, y, h, right, "switch mailbox");
    }

    fn visible(&mut self, cx: &Cx, shown: bool) {
        self.shown = shown;
        if shown {
            self.load_accounts(cx);
        } else {
            self.clear_private(cx);
        }
    }

    fn key(&mut self, cx: &Cx, vk: u32, ctrl: bool, shift: bool) -> bool {
        if ctrl || shift {
            return false;
        }
        if !self.shown || self.modal || store::is_pending(&self.deletion) || !mail_inbox_offered() {
            return false;
        }
        let key = |k: windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY| u32::from(k.0);
        if vk == key(VK_ESCAPE) {
            if self.menu != MENU_NONE {
                self.menu = MENU_NONE;
                self.repaint(cx);
                return true;
            }
            if self.selected_id.is_some() {
                self.clear_selection(cx);
                self.repaint(cx);
                return true;
            }
            return false;
        }
        if vk == u32::from(b'J') || vk == key(VK_DOWN) {
            self.move_focus(cx, 1);
            return true;
        }
        if vk == u32::from(b'K') || vk == key(VK_UP) {
            self.move_focus(cx, -1);
            return true;
        }
        if vk == key(VK_RETURN) {
            if self.focus_message >= 0 {
                self.act(cx, ACT_SELECT, self.focus_message as isize);
            }
            return true;
        }
        if vk == u32::from(b'M') {
            self.open_provider();
            return true;
        }
        if vk == u32::from(b'A') {
            self.cycle_account(cx);
            return true;
        }
        if vk == u32::from(b'R') {
            let act = self.reply_key_action();
            self.act(cx, act, 0);
            return true;
        }
        if vk == key(VK_DELETE) {
            let act = if store::supports("delete_mail_message") { ACT_DELETE } else { ACT_DELETE_PROVIDER };
            self.act(cx, act, 0);
            return true;
        }
        if vk == key(VK_OEM_2) {
            self.edit_filter(cx, ACT_Q);
            return true;
        }
        false
    }

    fn refresh(&mut self, cx: &Cx) {
        if self.ready() {
            self.reload(cx);
        }
    }

    fn scrolled(&mut self, cx: &Cx, _at_bottom: bool) {
        self.scrolled_now(cx);
    }

    fn activated(&mut self, cx: &Cx, active: bool) {
        if !active {
            self.cancel(cx);
        } else if self.shown && !self.modal {
            self.load_accounts(cx);
            if self.selected_id.is_some() && self.body.is_none() {
                self.load_body(cx);
            }
        }
    }
}
