//! Port of app/screen_mail_sync.c: the account status poll, sign-in, and the account writes.

use super::internal::*;
use super::{call_tracked, mail_settings_offered, mail_settings_result_current, mail_settings_retry_ms};
use crate::common::epoch_milliseconds;
use crate::dialogs::dialog_text;
use crate::screens::Cx;
use crate::store::{self, Request, RequestOptions, with_store};
use crate::theme::open_web_url;
use briareus_core::api::ApiClient;
use briareus_core::json::{Json, NULL};
use briareus_core::mail::{MailAccount, MailAccounts, MailSignIn, mail_error_message, mail_settings_body};
use briareus_core::strutil;
use std::sync::Arc;

type Answer = (Request, Option<Arc<ApiClient>>);

/// The Settings menu's mail rows, from a list this screen just read (C `settings_mail_changed`).
// TODO(wave3): screen_settings: call `screens::settings::settings_mail_changed(list)` once the settings port has it.
fn settings_mail_changed(_list: &Json) {}

fn status_of(req: &Request) -> i32 {
    req.error.as_ref().map_or(0, |e| e.status)
}

fn retry_after_of(req: &Request) -> f64 {
    req.error.as_ref().map_or(-1.0, |e| e.retry_after)
}

impl MailScreen {
    /// C `screen_mail_current`.
    pub(crate) fn current(&self, client: Option<&Arc<ApiClient>>) -> bool {
        mail_settings_result_current(self.shown, client)
    }

    /// C `screen_mail_arm`.
    pub(crate) fn arm(&mut self, cx: &Cx, delay: i32) {
        if !self.shown || self.blocked || self.modal || !with_store(|s| s.active) || !mail_settings_offered() {
            return;
        }
        self.next_read = tick() + delay.max(0) as u64;
        set_timer(cx, delay);
    }

    fn failed(&mut self, cx: &Cx, req: &Request, finish: bool) {
        let status = status_of(req);
        let detail = req.error.as_ref().and_then(|e| e.message.as_deref());
        self.set_error(Some(mail_error_message(status, finish, detail)), req.operation == "settings_mail_accounts");
        if status == 401 || status == 403 || (status == 404 && self.read_error) {
            self.blocked = true;
        }
        if status == 429 {
            self.failures += 1;
            let delay = mail_settings_retry_ms(self.failures, retry_after_of(req));
            self.retry_until = tick() + delay as u64;
            self.arm(cx, delay);
        }
    }

    fn read_done(&mut self, cx: &Cx, (req, client): Answer) {
        self.read = None;
        if !self.current(client.as_ref()) {
            return;
        }
        if !req.ok {
            self.failed(cx, &req, false);
            if !self.blocked && status_of(&req) != 429 {
                self.failures += 1;
                let delay = mail_settings_retry_ms(self.failures, retry_after_of(&req));
                self.arm(cx, delay);
            }
        } else {
            let result = req.result.as_ref().unwrap_or(&NULL);
            match MailAccounts::parse(result) {
                None => {
                    self.set_error(Some("The server returned an unexpected mail account list."), true);
                    self.blocked = true;
                }
                Some(fresh) => {
                    if self.read_error {
                        self.set_error(None, false);
                    }
                    self.loaded = true;
                    self.failures = 0;
                    self.next_read = 0;
                    self.retry_until = 0;
                    if self.sign_in.as_ref().is_some_and(|s| s.completed(&fresh)) {
                        self.stop_waiting();
                        self.notice = Some("The account list now reflects a connected mailbox.".to_string());
                    }
                    self.accounts = fresh;
                    settings_mail_changed(result);
                    self.label_fill();
                    if self.sign_in.is_some() || self.syncing() {
                        self.arm(cx, 10000);
                    }
                }
            }
        }
        repaint(cx);
    }

    /// C `screen_mail_load`.
    pub(crate) fn load(&mut self, cx: &Cx) {
        if !self.shown || self.blocked || self.modal {
            return;
        }
        if store::is_pending(&self.read) || store::is_pending(&self.write) || !with_store(|s| s.active) || !mail_settings_offered() {
            return;
        }
        let now = tick();
        if now < self.retry_until {
            self.arm(cx, (self.retry_until - now) as i32);
            return;
        }
        if now < self.next_read {
            self.arm(cx, (self.next_read - now) as i32);
            return;
        }
        let done = cx.deliver(|s: &mut MailScreen, cx: &Cx, answer: Answer| s.read_done(cx, answer));
        self.read = Some(call_tracked("settings_mail_accounts", Json::object(), 0, RequestOptions::default(), move |r, c| done((r, c))));
        repaint(cx);
    }

    fn start_done(&mut self, cx: &Cx, (req, client): Answer) {
        self.write = None;
        if !self.current(client.as_ref()) {
            return;
        }
        if !req.ok {
            self.failed(cx, &req, false);
        } else {
            let result = req.result.as_ref().unwrap_or(&NULL);
            let provider = self.starting_provider.clone().unwrap_or_default();
            self.sign_in = MailSignIn::parse(result, &provider, self.starting_id, &self.accounts);
            let valid = self.sign_in.as_ref().is_some_and(|s| {
                epoch_milliseconds() < s.expires_at && (s.server_finish || store::supports("finish_mail_account"))
            });
            if !valid {
                self.stop_waiting();
                self.set_error(Some("The server returned an invalid or expired sign-in. Start again."), false);
            } else {
                self.set_error(None, false);
                let server_finish = self.sign_in.as_ref().is_some_and(|s| s.server_finish);
                self.notice = Some(if server_finish {
                    "Finish sign-in in the browser. This page checks every 10 seconds. The browser reports errors, including a different mailbox (409). For an already connected mailbox, confirm the browser result then refresh here."
                } else {
                    "Finish sign-in in the browser, then immediately paste the complete final callback address here; Microsoft codes may expire within a minute."
                }
                .to_string());
                if let Some(url) = result.get("url").str() {
                    open_web_url(url);
                }
                self.arm(cx, 10000);
            }
        }
        let missing = !req.ok && status_of(&req) == 404;
        if self.sign_in.is_none() && (self.syncing() || missing) {
            if missing {
                self.next_read = 0;
            }
            self.load(cx);
        }
        repaint(cx);
    }

    /// C `screen_mail_start`.
    pub(crate) fn start(&mut self, cx: &Cx, provider: &str, id: i32, manage: bool) {
        if !self.can_write("connect_mail_account") || !self.loaded || !self.accounts.provider_available(provider) {
            return;
        }
        let mut body = Json::object();
        body.set("provider", provider);
        if id != 0 {
            body.set_num("accountId", f64::from(id));
        }
        if manage {
            body.set("access", "manage");
        }
        // Let the server apply defaults only to new mailboxes and preserve settings on reconnect.
        self.starting_provider = Some(provider.to_string());
        self.starting_id = id;
        self.set_error(None, false);
        self.notice = None;
        let done = cx.deliver(|s: &mut MailScreen, cx: &Cx, answer: Answer| s.start_done(cx, answer));
        self.write = Some(call_tracked("connect_mail_account", body, 0, RequestOptions::default(), move |r, c| done((r, c))));
        repaint(cx);
    }

    /// Submits an account write whose answer goes to `write_done`; `tag` is the account id.
    pub(crate) fn submit_write(&mut self, cx: &Cx, op: &str, body: Json, tag: i32) {
        let done = cx.deliver(|s: &mut MailScreen, cx: &Cx, answer: Answer| s.write_done(cx, answer));
        self.write = Some(call_tracked(op, body, 0, RequestOptions { tag, ..Default::default() }, move |r, c| done((r, c))));
    }

    /// C `screen_mail_write_done`.
    fn write_done(&mut self, cx: &Cx, (req, client): Answer) {
        self.write = None;
        if !self.current(client.as_ref()) {
            return;
        }
        let finish = req.operation == "finish_mail_account";
        let label_write = self.label_write;
        if finish {
            // Exchanges are single-use, including a refusal or ambiguous network failure.
            self.stop_waiting();
            self.notice = None;
        }
        let mut saved_label: Option<String> = None;
        if !req.ok {
            self.failed(cx, &req, finish);
        } else {
            let result = req.result.as_ref().unwrap_or(&NULL);
            let deletion = req.operation == "delete_mail_account";
            let valid = if deletion {
                result.get("ok").bool_is(true)
            } else {
                match MailAccount::parse(result.get("account")) {
                    None => false,
                    Some(a) => {
                        let mut valid = true;
                        if !finish && a.id != req.tag {
                            valid = false;
                        }
                        if finish && self.starting_id != 0 && a.id != self.starting_id {
                            valid = false;
                        }
                        if valid && label_write {
                            saved_label = Some(a.label.unwrap_or_default());
                        }
                        valid
                    }
                }
            };
            if !valid {
                self.set_error(Some("The server returned an unexpected mail response. Refresh before trying again."), false);
            } else {
                self.set_error(None, false);
                self.notice = Some(
                    if req.operation == "sync_mail_account" {
                        "Sync started (202); polling account status until it finishes."
                    } else if deletion {
                        "Disconnected. The provider may still list this app as having access; remove it there to revoke access."
                    } else if finish {
                        "Mailbox connected; refreshing status."
                    } else {
                        "Account settings saved; refreshing status."
                    }
                    .to_string(),
                );
            }
        }
        if label_write {
            self.label_write = false;
            // A keystroke after Save started is kept. The box is saved only when it still matches the answer.
            if let (Some(saved), Some(edit)) = (&saved_label, self.label_edit) {
                let now = super::view::edit_text(edit);
                if strutil::trim(&now) == saved {
                    self.filling = true;
                    super::view::set_edit_text(edit, saved);
                    self.filling = false;
                    self.dirty = false;
                }
            }
            cx.header_changed();
        }
        if !self.blocked && tick() >= self.retry_until {
            self.next_read = 0;
            self.load(cx);
        }
        repaint(cx);
    }

    /// C `screen_mail_modal_begin`: a token revocation can replace the screen inside a modal dialog's nested message
    /// loop. Reads pause for the dialog.
    pub(crate) fn modal_begin(&mut self, cx: &Cx) {
        self.modal = true;
        kill_timer(cx);
        self.read = None;
        self.next_read = 0;
    }

    /// C `screen_mail_modal_end`: false when the screen was retired inside the dialog (its destroy runs once the
    /// callback returns), and its input is discarded.
    pub(crate) fn modal_end(&mut self, cx: &Cx) -> bool {
        self.modal = false;
        if !cx.screen().is_live() {
            return false;
        }
        if self.sign_in.is_some() || self.syncing() {
            self.arm(cx, 10000);
        }
        true
    }

    /// C `screen_mail_finish`: the pasted callback address of a sign-in this app finishes.
    pub(crate) fn finish(&mut self, cx: &Cx) {
        let waiting = self.sign_in.as_ref().is_some_and(|s| !s.server_finish);
        if !waiting || store::is_pending(&self.write) || tick() < self.retry_until || !store::supports("finish_mail_account") {
            return;
        }
        let Some(owner) = cx.hwnd() else { return };
        self.modal_begin(cx);
        let url = dialog_text(owner, "Finish mail sign-in", "Paste the complete callback address immediately after sign-in", "Finish", Some(""));
        if !self.modal_end(cx) {
            return;
        }
        let Some(url) = url else { return };
        if !self.shown || self.blocked || tick() < self.retry_until || !store::supports("finish_mail_account") {
            return;
        }
        let body = self.sign_in.as_ref().and_then(|s| s.finish(Some(&url), epoch_milliseconds()));
        let Some(body) = body else {
            self.set_error(
                Some("Callback does not match this sign-in, contains an error, or has expired. Check the final address or start again."),
                false,
            );
            repaint(cx);
            return;
        };
        self.read = None;
        kill_timer(cx);
        self.next_read = 0;
        let id = self.starting_id;
        self.submit_write(cx, "finish_mail_account", body, id);
        repaint(cx);
    }

    /// C `screen_mail_update`: Enable/Disable or Sync days of the account `id`.
    pub(crate) fn update(&mut self, cx: &Cx, id: i32, action: i32) {
        if !self.can_write("update_mail_account") {
            return;
        }
        let Some(a) = self.accounts.find(id) else { return };
        // Dialogs run a nested message loop: copy the id and values before status polling can replace the list.
        let enabled = a.enabled;
        let label = a.label.clone().unwrap_or_default();
        let days = a.sync_days.to_string();
        let mut body = None;
        if action == ACT_DAYS {
            let Some(owner) = cx.hwnd() else { return };
            self.modal_begin(cx);
            let value = dialog_text(owner, "Mail sync window", "Days to keep (1-365); changing this restarts the first sync", "Save", Some(&days));
            if !self.modal_end(cx) {
                return;
            }
            if let Some(v) = value {
                body = mail_settings_body(Some(&label), enabled, &v);
                if body.is_none() {
                    self.set_error(Some("Enter a whole number of days from 1 to 365."), false);
                }
            }
        } else {
            body = mail_settings_body(Some(&label), !enabled, &days);
        }
        if let Some(mut body) = body
            && self.can_write("update_mail_account")
            && self.accounts.find(id).is_some()
        {
            // Send only the field edited. The label is the page's own field, saved with Save.
            body.remove("label");
            if action != ACT_ENABLED {
                body.remove("enabled");
            }
            if action != ACT_DAYS {
                body.remove("syncDays");
            }
            body.set_num("id", f64::from(id));
            self.submit_write(cx, "update_mail_account", body, id);
        }
        repaint(cx);
    }
}
