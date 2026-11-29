//! Port of app/screen_mail_inbox_actions.c: filters, focus, provider links, deletion and the action dispatch.

use super::chrome::subject_of;
use super::internal::*;
use super::{ErrorSlot, mail_inbox_offered};
use crate::app;
use crate::dialogs::dialog_text;
use crate::screens::Cx;
use crate::store::{self, Request, with_store};
use crate::theme::open_web_url;
use briareus_core::api::ApiClient;
use briareus_core::json::Json;
use briareus_core::mail::mail_message_web_url_safe;
use std::sync::Arc;

impl Inbox {
    /// Asks for a search, label or thread filter (C `screen_mail_inbox_edit_filter`).
    pub(crate) fn edit_filter(&mut self, cx: &Cx, act: i32) {
        let Some(hwnd) = cx.hwnd() else { return };
        let current = match act {
            ACT_Q => self.filter.q.clone(),
            ACT_LABEL => self.filter.label.clone(),
            _ => self.filter.thread.clone(),
        };
        let label = match act {
            ACT_Q => "Search sender, subject or snippet (200 characters maximum)",
            ACT_LABEL => "Exact label or folder name",
            _ => "Exact thread/conversation ID",
        };
        self.modal = true;
        self.cancel(cx);
        let value = dialog_text(hwnd, "Mail filter", label, "Apply", Some(current.as_deref().unwrap_or("")));
        self.modal = false;
        // Destroyed while the dialog was up: destroy runs once this callback returns (C `retired`).
        if !cx.screen().is_live() {
            self.release(cx);
            return;
        }
        if !self.shown || !mail_inbox_offered() {
            self.clear_private(cx);
            self.repaint(cx);
            return;
        }
        if let Some(value) = value {
            match act {
                ACT_Q => self.filter.q = Some(value),
                ACT_LABEL => self.filter.label = Some(value),
                _ => self.filter.thread = Some(value),
            }
            // Any, Inbox, and Outside already drop the label. Applying a label is the other alternative.
            if act == ACT_LABEL {
                self.filter.inbox = -1;
            }
            self.reload(cx);
        } else {
            if !self.accounts_loaded || !self.loaded {
                self.load_accounts(cx);
            }
            if self.selected_id.is_some() && self.body.is_none() {
                self.load_body(cx);
            }
            self.arm(cx);
        }
    }

    /// C `screen_mail_inbox_open_provider`: only a validated https link of a readable account.
    pub(crate) fn open_provider(&self) {
        if let Some(b) = &self.body
            && self.accounts.readable(b.account_id)
            && mail_message_web_url_safe(b.web_url.as_deref())
            && let Some(url) = &b.web_url
        {
            open_web_url(url);
        }
    }

    /// The next readable mailbox after the filtered one, All first (C `screen_mail_inbox_cycle_account`).
    pub(crate) fn cycle_account(&mut self, cx: &Cx) {
        let mut ids = vec![0];
        ids.extend(self.accounts.accounts.iter().map(|a| a.id).filter(|&id| self.accounts.readable(id)));
        let cur = ids.iter().rposition(|&id| id == self.filter.account).unwrap_or(0);
        self.filter.account = ids[(cur + 1) % ids.len()];
        self.reload(cx);
    }

    /// j/k: moves the focus among the shown conversations (C `screen_mail_inbox_move_focus`).
    pub(crate) fn move_focus(&mut self, cx: &Cx, delta: i32) {
        let shown: Vec<i32> = self.groups().iter().filter(|g| self.convo_shown(g)).map(|g| g.primary as i32).collect();
        if shown.is_empty() {
            return;
        }
        let n = shown.len() as i32;
        let at = match shown.iter().rposition(|&p| p == self.focus_message) {
            None => {
                if delta > 0 {
                    0
                } else {
                    n - 1
                }
            }
            Some(at) => (at as i32 + delta).clamp(0, n - 1),
        };
        self.focus_message = shown[at as usize];
        self.reveal_focus = true;
        self.reveal_open = false;
        self.repaint(cx);
    }

    fn delete_done(&mut self, cx: &Cx, req: Request, client: Option<Arc<ApiClient>>) {
        self.deletion = None;
        if !self.current(cx, &req, client.as_ref()) {
            return;
        }
        let account = req.args.get("account").int_or(0);
        let id = req.args.get("id").str().map(str::to_string);
        let status = req.error.as_ref().map_or(0, |e| e.status);
        let confirmed = req.ok && req.result.as_ref().is_some_and(|r| r.get("ok").bool_is(true));
        if confirmed {
            with_store(|s| s.mail_failures = 0);
            if let Some(i) = self.messages.messages.iter().position(|m| m.account_id == account && Some(m.id.as_str()) == id.as_deref()) {
                self.messages.messages.remove(i);
            }
            self.clear_selection(cx);
            self.focus_message = -1;
            self.notice = Some("Message moved to trash.".to_string());
            self.load_accounts(cx);
        } else if !req.ok && (status == 401 || status == 403) {
            self.failure(cx, &req, ErrorSlot::Body, true);
        } else if !req.ok && status == 404 {
            self.reset_list(cx);
            self.notice = Some("This message or mailbox is no longer available.".to_string());
            self.load_accounts(cx);
        } else {
            if !req.ok && (status == 429 || status == 0 || status >= 500) {
                self.failure(cx, &req, ErrorSlot::Body, true);
            }
            let message = if !req.ok && status == 409 {
                "Choose Enable mail actions for this mailbox in Settings > Mail, approve access, then try again."
            } else if !req.ok && status == 429 {
                "The mail provider is busy. Wait before trying deletion again."
            } else {
                "Deletion could not be confirmed. Refresh mail to check whether the message moved to trash before trying again."
            };
            self.body_error = Some(message.to_string());
        }
        self.arm(cx);
        self.repaint(cx);
    }

    fn delete_message(&mut self, cx: &Cx) {
        if !self.ready() || !store::supports("delete_mail_message") {
            return;
        }
        let Some(body) = &self.body else { return };
        if !self.accounts.readable(body.account_id) {
            return;
        }
        let (account, generation, id) = (body.account_id, self.generation, body.id.clone());
        let client = with_store(|s| s.client.clone());
        let question = format!(
            "Move this message to trash?\n\n{}\n\nOnly this message will be moved, not the whole conversation. You can restore it in your mailbox.",
            subject_of(body)
        );
        self.modal = true;
        self.cancel(cx);
        let confirmed = app::confirm("Delete message?", &question, Some("Move to trash"), true);
        self.modal = false;
        if !cx.screen().is_live() {
            self.release(cx);
            return;
        }
        let valid = confirmed
            && self.ready()
            && client.is_some()
            && self.same_client(client.as_ref())
            && self.generation == generation
            && self.selected_account == account
            && self.selected_id.as_deref() == Some(id.as_str())
            && self.accounts.readable(account)
            && store::supports("delete_mail_message");
        if valid {
            let mut args = Json::object();
            args.set_num("account", f64::from(account));
            args.set("id", id.as_str());
            self.body_error = None;
            self.notice = None;
            self.deletion = Some(self.submit(cx, "delete_mail_message", args, Inbox::delete_done));
        } else {
            self.load_accounts(cx);
            if self.selected_id.is_some() && self.body.is_none() {
                self.load_body(cx);
            }
        }
        self.arm(cx);
        self.repaint(cx);
    }

    /// C `screen_mail_inbox_action`.
    pub(crate) fn act(&mut self, cx: &Cx, act: i32, arg: isize) {
        if !self.shown || self.modal || store::is_pending(&self.deletion) || !mail_inbox_offered() {
            return;
        }
        if (ACT_REPLY..=ACT_REPLY_RECONCILE).contains(&act) {
            self.reply_action(cx, act);
            return;
        }
        if act == ACT_DELETE {
            self.delete_message(cx);
            return;
        }
        if act == ACT_MENU {
            self.menu = if self.menu == arg as i32 { MENU_NONE } else { arg as i32 };
            if let Some(pane) = cx.pane() {
                self.scroll_seen = pane.scroll_y();
            }
            self.repaint(cx);
            return;
        }
        self.menu = MENU_NONE;
        match act {
            ACT_Q | ACT_LABEL | ACT_THREAD => self.edit_filter(cx, act),
            ACT_RESET => {
                self.filter.clear();
                self.group = GROUP_THREADS;
                self.reload(cx);
            }
            ACT_ACCOUNT => {
                if arg != 0 && !self.accounts.readable(arg as i32) {
                    return;
                }
                self.filter.account = arg as i32;
                self.reload(cx);
            }
            ACT_KIND => {
                if !(KIND_PEOPLE as isize..=KIND_ALL as isize).contains(&arg) {
                    return;
                }
                self.kind = arg as i32;
                self.repaint(cx);
            }
            ACT_GROUP => {
                if arg != GROUP_THREADS as isize && arg != GROUP_EACH as isize {
                    return;
                }
                self.group = arg as i32;
                self.repaint(cx);
            }
            ACT_UNREAD => {
                self.filter.unread = if self.filter.unread == 1 { -1 } else { 1 };
                self.reload(cx);
            }
            ACT_STARRED => {
                self.filter.starred = if self.filter.starred == 1 { -1 } else { 1 };
                self.reload(cx);
            }
            ACT_INBOX => {
                if !(-1..=1).contains(&arg) {
                    return;
                }
                self.filter.inbox = arg as i32;
                self.filter.label = None;
                self.reload(cx);
            }
            ACT_SYNC => {
                if self.ready() {
                    self.reload(cx);
                }
            }
            ACT_CLOSE => {
                self.clear_selection(cx);
                self.repaint(cx);
            }
            ACT_PROVIDER => self.open_provider(),
            ACT_DELETE_PROVIDER => {
                let Some(b) = &self.body else { return };
                if !self.accounts.readable(b.account_id) || !mail_message_web_url_safe(b.web_url.as_deref()) {
                    return;
                }
                self.limit_note = Some(
                    "Delete this message in the mailbox that opens. After the next mail sync, click Refresh to update this list."
                        .to_string(),
                );
                self.open_provider();
                self.repaint(cx);
            }
            ACT_MORE | ACT_RETRY_LIST => {
                if !self.accounts_loaded {
                    self.load_accounts(cx);
                } else {
                    self.load_list(cx);
                }
            }
            ACT_RETRY_ACCOUNTS => self.load_accounts(cx),
            ACT_RETRY_BODY => self.load_body(cx),
            ACT_SELECT if arg >= 0 && (arg as usize) < self.messages.messages.len() && store::supports("mail_message") => {
                let index = arg as usize;
                let (account, id) = {
                    let m = &self.messages.messages[index];
                    (m.account_id, m.id.clone())
                };
                if !self.accounts.readable(account) {
                    return;
                }
                let primary = self.convo_primary_for(index);
                self.clear_selection(cx);
                self.selected_id = Some(id);
                self.selected_account = account;
                self.focus_message = primary as i32;
                self.reveal_open = true;
                self.reveal_focus = false;
                self.reveal_block = true;
                self.limit_note = None;
                self.load_body(cx);
                self.repaint(cx);
            }
            _ => {}
        }
    }
}
