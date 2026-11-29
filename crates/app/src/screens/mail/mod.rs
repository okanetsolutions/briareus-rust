//! Port of app/screen_mail.c, screen_mail_view.c and screen_mail_sync.c (with screen_mail_internal.h and
//! mail_settings.h): the global mailbox settings. The read-only inbox is `screens::mail_inbox`, the session's mail wake
//! rules `screens::mail_wake`.

pub(crate) mod internal;
mod sync;
mod view;

#[cfg(test)]
pub(crate) use view::edit_text as view_edit_text;

use super::{Cx, HeaderInfo, Screen, ScreenKind, ScreenRef};
use crate::app;
use crate::common::epoch_milliseconds;
use crate::doc::Doc;
use crate::store::{self, Request, RequestHandle, RequestOptions, with_store};
use briareus_core::api::ApiClient;
use briareus_core::json::Json;
use briareus_core::mail::MailAccounts;
use briareus_core::models::permission_rank;
use internal::*;
use std::sync::Arc;
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::UI::WindowsAndMessaging::{DestroyWindow, SW_HIDE, ShowWindow};

pub const KIND: ScreenKind = ScreenKind::Mail;

/// Global mail navigation, gated by the deployed catalog and an Admin token (C `mail_settings_offered`).
pub fn mail_settings_offered() -> bool {
    with_store(|s| s.has_device && permission_rank(Some(&s.device.permission)) == 2) && store::supports("settings_mail_accounts")
}

/// Whether a result may still be consumed: the screen is shown, the request went out on the current client and mail
/// settings are still offered (C `mail_settings_result_current`). Cancelled requests are never delivered in Rust.
pub fn mail_settings_result_current(shown: bool, client: Option<&Arc<ApiClient>>) -> bool {
    let Some(client) = client else { return false };
    shown && with_store(|s| s.client.as_ref().is_some_and(|c| Arc::ptr_eq(c, client))) && mail_settings_offered()
}

/// The account status poll's delay after `failures` failed reads, honouring a longer Retry-After
/// (C `mail_settings_retry_ms`).
pub fn mail_settings_retry_ms(failures: i32, retry_after: f64) -> i32 {
    let mut delay: i32 = 10000;
    let mut i = 1;
    while i < failures && delay < 60000 {
        delay = if delay > 30000 { 60000 } else { delay * 2 };
        i += 1;
    }
    if retry_after.is_finite() && retry_after > f64::from(delay) / 1000.0 {
        delay = if retry_after >= f64::from(i32::MAX) / 1000.0 { i32::MAX } else { (retry_after * 1000.0).ceil() as i32 };
    }
    delay
}

/// `store::call_with`, whose completion also gets the client the request went out on (C `r->client`), so the mail
/// screens can tell a result of the current connection from a stale one.
pub(crate) fn call_tracked(
    operation: &str,
    args: Json,
    timeout_ms: i32,
    options: RequestOptions,
    done: impl FnOnce(Request, Option<Arc<ApiClient>>) + 'static,
) -> RequestHandle {
    let client = with_store(|s| s.client.clone());
    store::call_with(operation, args, timeout_ms, options, move |req| done(req, client))
}

/// The settings screen for every mailbox (C `mail_settings_screen_new`).
pub fn mail_settings_screen_new() -> ScreenRef {
    mail_settings_screen_open(0)
}

/// One mailbox from the Settings menu; `account_id` is the server's id (C `mail_settings_screen_open`).
pub fn mail_settings_screen_open(account_id: i32) -> ScreenRef {
    let focus = account_id.max(0);
    let id = if focus > 0 { format!("mail-settings:{focus}") } else { "mail-settings".to_string() };
    ScreenRef::new(Some(&id), MailScreen { focus, ..Default::default() })
}

/// The registry's constructor: every mailbox.
pub fn new() -> ScreenRef {
    mail_settings_screen_new()
}

const DISCONNECT_MESSAGE: &str = "Core deletes its synced copy, its messages and saved tokens. Your provider's mailbox is kept. To revoke the app's access too, remove it in Google or Microsoft account settings.";

impl MailScreen {
    /// C `screen_mail_release`, less what Rust frees itself.
    fn release(&mut self) {
        if let Some(e) = self.label_edit.take() {
            // SAFETY: our own child Edit.
            unsafe {
                let _ = DestroyWindow(e);
            }
        }
    }

    /// C `screen_mail_action`.
    fn act(&mut self, cx: &Cx, act: i32, arg: isize) {
        if !mail_settings_offered() {
            return;
        }
        if act == ACT_CANCEL || act == ACT_BROWSER_DONE {
            if store::is_pending(&self.write) {
                return;
            }
            self.stop_waiting();
            self.read = None;
            kill_timer(cx);
            self.next_read = 0;
            self.notice = Some(
                if act == ACT_CANCEL {
                    "Stopped waiting locally. You can start a new sign-in."
                } else {
                    "Check the browser's result for success or a wrong-mailbox error; refreshing account status."
                }
                .to_string(),
            );
            self.load(cx);
            repaint(cx);
            return;
        }
        match act {
            ACT_FINISH => return self.finish(cx),
            ACT_CONNECT => return self.start(cx, if arg == 0 { "gmail" } else { "outlook" }, 0, false),
            ACT_SAVE => return self.label_save(cx),
            ACT_FOCUS => return self.focus_label(),
            _ => {}
        }
        let Some(a) = self.accounts.find(arg as i32) else { return };
        let (id, provider) = (a.id, a.provider.clone());
        if act == ACT_REAUTH || act == ACT_MANAGE {
            return self.start(cx, &provider, id, act == ACT_MANAGE);
        }
        if act == ACT_DAYS || act == ACT_ENABLED {
            return self.update(cx, id, act);
        }
        let op = match act {
            ACT_DELETE => "delete_mail_account",
            ACT_SYNC => "sync_mail_account",
            _ => return,
        };
        if !self.can_write(op) {
            return;
        }
        if act == ACT_DELETE {
            self.modal_begin(cx);
            let confirmed = app::confirm("Disconnect mailbox?", DISCONNECT_MESSAGE, Some("Disconnect"), true);
            if !self.modal_end(cx) || !confirmed {
                return;
            }
        }
        if !self.can_write(op) || self.accounts.find(id).is_none() {
            return;
        }
        let mut body = Json::object();
        body.set_num("id", f64::from(id));
        self.submit_write(cx, op, body, id);
        repaint(cx);
    }

    /// C `screen_mail_visible`.
    fn set_shown(&mut self, cx: &Cx, shown: bool) {
        self.shown = shown;
        if shown {
            self.blocked = false;
            self.next_read = 0;
            self.label_ensure(cx);
            let now = tick();
            if now < self.retry_until {
                self.arm(cx, (self.retry_until - now) as i32);
            } else {
                self.load(cx);
            }
        } else {
            kill_timer(cx);
            self.read = None;
            self.write = None;
            self.stop_waiting();
            self.notice = None;
            self.dirty = false;
            self.label_write = false;
            if let Some(e) = self.label_edit {
                self.filling = true;
                view::set_edit_text(e, "");
                self.filling = false;
                // SAFETY: our own child Edit.
                unsafe {
                    let _ = ShowWindow(e, SW_HIDE);
                }
            }
            // No retained account data crosses a hidden screen or account/server change.
            self.accounts = MailAccounts::default();
            self.loaded = false;
        }
    }

    fn fire(&mut self, cx: &Cx) {
        kill_timer(cx);
        let expired = self.sign_in.as_ref().is_some_and(|s| epoch_milliseconds() >= s.expires_at);
        if expired {
            self.stop_waiting();
            self.notice = None;
            self.set_error(Some("Sign-in waiting expired. Check the browser result and refresh before starting again."), false);
        }
        // Paste-back sign-ins need expiry checks, not account reads that can impose a callback-blocking backoff.
        let paste_back = self.sign_in.as_ref().is_some_and(|s| !s.server_finish);
        if paste_back && !self.syncing() && self.retry_until == 0 {
            self.arm(cx, 10000);
        } else {
            self.load(cx);
        }
        repaint(cx);
    }
}

impl Screen for MailScreen {
    fn destroy(&mut self, cx: &Cx) {
        kill_timer(cx);
        self.read = None;
        self.write = None;
        // Rust defers a destroy asked for inside a modal dialog until the callback that opened it returns.
        self.release();
    }

    fn layout(&mut self, cx: &Cx, doc: &mut Doc) {
        self.lay_out(cx, doc);
    }

    fn header(&mut self, _cx: &Cx, info: &mut HeaderInfo) {
        self.fill_header(info);
    }

    fn action(&mut self, cx: &Cx, action: i32, arg: isize, _pt: POINT) {
        self.act(cx, action, arg);
    }

    fn timer(&mut self, cx: &Cx, id: usize) {
        if id == TIMER_MAIL {
            self.fire(cx);
        }
    }

    fn refresh(&mut self, cx: &Cx) {
        if store::is_pending(&self.write) || tick() < self.retry_until {
            return;
        }
        self.next_read = 0;
        self.blocked = false;
        self.read = None;
        self.set_error(None, false);
        self.load(cx);
    }

    fn place(&mut self, cx: &Cx, content: &RECT, scroll_y: i32) {
        self.place_label(cx, content, scroll_y);
    }

    fn visible(&mut self, cx: &Cx, shown: bool) {
        self.set_shown(cx, shown);
    }

    fn command(&mut self, cx: &Cx, id: i32, code: i32, _control: HWND) {
        self.label_command(cx, id, code);
    }

    fn key(&mut self, cx: &Cx, vk: u32, ctrl: bool, _shift: bool) -> bool {
        if ctrl && vk == 'S' as u32 {
            self.label_save(cx);
            return true;
        }
        false
    }

    fn can_leave(&mut self, cx: &Cx) -> bool {
        if self.modal {
            return false;
        }
        if !self.dirty {
            return true;
        }
        let a = self.accounts.find(self.focus);
        let name = match a {
            Some(a) if a.label.as_deref().is_some_and(|l| !l.is_empty()) => a.label.clone().unwrap_or_default(),
            Some(a) if !a.email.is_empty() => a.email.clone(),
            _ => "this mailbox".to_string(),
        };
        let message = format!("The changes to {name} have not been saved.");
        // Pause reads for the dialog. A screen retired inside it is left for the caller to destroy.
        self.modal = true;
        kill_timer(cx);
        self.read = None;
        self.next_read = 0;
        let leave = app::confirm("Discard unsaved changes?", &message, Some("Discard"), true);
        self.modal = false;
        if !cx.screen().is_live() {
            return true;
        }
        if leave {
            self.dirty = false;
        } else if self.sign_in.is_some() || self.syncing() {
            self.arm(cx, 10000);
        }
        leave
    }

    fn activated(&mut self, cx: &Cx, active: bool) {
        if !active {
            kill_timer(cx);
            self.read = None;
        } else if self.shown && !self.modal {
            self.next_read = 0;
            self.fire(cx);
        }
    }
}
