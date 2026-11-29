//! Port of app/screen_mail_reply.c: native replies to the open message. Drafts and send interlocks live in the store
//! (`Store::mail_replies`), scoped to the connection, the account identity and the original message.

use super::chrome::subject_of;
use super::internal::*;
use super::tick;
use crate::app;
use crate::dialogs::dialog_mail_reply;
use crate::doc::{ButtonStyle, Doc};
use crate::screens::Cx;
use crate::store::{self, Request, RequestOptions, with_store};
use crate::theme::{DT_WORDBREAK, FontId, px, theme};
use briareus_core::api::ApiClient;
use briareus_core::json::Json;
use briareus_core::mail_reply::{MailReply, mail_account_writable, mail_reply_body, mail_reply_find, mail_reply_key};
use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

fn store_client() -> Option<Arc<ApiClient>> {
    with_store(|s| s.client.clone())
}

fn is_current(client: Option<&Arc<ApiClient>>) -> bool {
    with_store(|s| match (s.client.as_ref(), client) {
        (Some(a), Some(b)) => Arc::ptr_eq(a, b),
        (None, None) => true,
        _ => false,
    })
}

impl Inbox {
    /// The open message's draft identity, when the loaded body is the selection on this connection (the key C
    /// `screen_mail_reply_draft` looks up).
    pub(crate) fn draft_key(&self) -> Option<String> {
        if !self.same_client(self.mail_client.as_ref()) {
            return None;
        }
        let body = self.body.as_ref()?;
        if self.selected_account != body.account_id || self.selected_id.as_deref() != Some(body.id.as_str()) {
            return None;
        }
        mail_reply_key(&self.accounts, Some(body))
    }

    /// Runs `f` on the open message's draft, created first when `create` asks (C `screen_mail_reply_draft`).
    pub(crate) fn with_draft<R>(&self, create: bool, f: impl FnOnce(&mut MailReply) -> R) -> Option<R> {
        let key = self.draft_key()?;
        with_store(|s| mail_reply_find(&mut s.mail_replies, Some(&key), create).map(f))
    }

    /// C `screen_mail_reply_allowed`.
    pub(crate) fn reply_allowed(&self) -> bool {
        self.same_client(self.mail_client.as_ref())
            && self.ready()
            && store::supports("reply_mail_message")
            && mail_account_writable(&self.accounts, self.body_account())
    }

    /// Cancellation cannot undo provider delivery. The finalizer retains the interlock until transport ends (C
    /// `screen_mail_reply_cancel`).
    pub(crate) fn reply_cancel(&mut self) {
        let Some(r) = self.reply.take() else { return };
        if r.handle.pending() {
            if is_current(r.client.as_ref()) {
                with_store(|s| {
                    if let Some(d) = mail_reply_find(&mut s.mail_replies, Some(&r.key), false) {
                        d.uncertain = true;
                    }
                });
            }
            r.cancelled.set(true);
            r.handle.cancel();
        }
    }

    fn reply_context(&self) -> String {
        let Some(body) = &self.body else { return String::new() };
        let from = self.accounts.find(body.account_id).map_or("", |a| a.email.as_str());
        let recipient = if body.reply_to.is_empty() { &body.sender } else { &body.reply_to };
        format!("From {from}\nTo {recipient}\nThread: {}", subject_of(body))
    }

    fn reply_done(&mut self, cx: &Cx, req: Request, client: Option<Arc<ApiClient>>) {
        self.reply = None;
        if !self.current(cx, &req, client.as_ref()) {
            return;
        }
        self.repaint(cx);
    }

    fn edit_reply(&mut self, cx: &Cx) {
        if !self.reply_allowed() {
            return;
        }
        let Some((key, text, pending)) = self.with_draft(true, |d| (d.key.clone(), d.text.clone(), d.pending)) else { return };
        if pending {
            return;
        }
        let context = self.reply_context();
        let client = store_client();
        let generation = self.generation;
        self.modal = true;
        self.cancel(cx);
        let saved = dialog_mail_reply(cx.hwnd().unwrap_or_default(), &context, &text);
        self.modal = false;
        if !cx.screen().is_live() {
            self.release(cx);
            return;
        }
        let current = self.shown && client.is_some() && is_current(client.as_ref()) && self.generation == generation;
        if let Some(saved) = saved
            && current
            && self.draft_key().as_deref() == Some(key.as_str())
            && self.reply_allowed()
        {
            self.with_draft(false, |d| {
                d.text = saved;
                d.open = true;
                d.sent = false;
            });
        }
        if !current {
            self.clear_private(cx);
        } else {
            self.load_accounts(cx);
            if self.selected_id.is_some() && self.body.is_none() {
                self.load_body(cx);
            }
        }
        self.arm(cx);
        self.repaint(cx);
    }

    fn send_reply(&mut self, cx: &Cx) {
        if !self.reply_allowed() || self.reply.as_ref().is_some_and(|r| r.handle.pending()) {
            return;
        }
        let now = tick() as f64;
        let Some(Some((key, text))) =
            self.with_draft(false, |d| (d.open && d.begin(now)).then(|| (d.key.clone(), d.text.clone())))
        else {
            return;
        };
        let Some(body) = &self.body else { return };
        let Some(mut args) = mail_reply_body(Some(&text)) else { return };
        args.set_num("account", f64::from(body.account_id));
        args.set("id", body.id.as_str());
        let client = store_client();
        let cancelled = Rc::new(Cell::new(false));
        let (finalizer_key, finalizer_client, finalizer_cancelled) = (key.clone(), client.clone(), cancelled.clone());
        // Runs even after navigation/destruction; never touches the retired screen.
        let completed = move |r: &Request| {
            if !is_current(finalizer_client.as_ref()) {
                return;
            }
            let now = tick() as f64;
            with_store(|s| {
                if let Some(d) = mail_reply_find(&mut s.mail_replies, Some(&finalizer_key), false) {
                    let answer = r.result.clone().unwrap_or(Json::Null);
                    d.finish(finalizer_cancelled.get(), r.ok, &answer, r.error.as_ref(), now);
                }
            });
            if !r.ok
                && let Some(e) = r.error.as_ref().filter(|e| e.unauthorized())
            {
                r.auth_checked.set(true);
                store::invalidate_credentials(e);
            }
        };
        let done = cx.deliver(|s: &mut Inbox, cx: &Cx, (req, client): (Request, Option<Arc<ApiClient>>)| s.reply_done(cx, req, client));
        let request_client = client.clone();
        let options = RequestOptions { tag: self.generation, completed: Some(Box::new(completed)), ..Default::default() };
        let handle = store::call_with("reply_mail_message", args, 0, options, move |req| done((req, request_client)));
        self.reply = Some(ReplyRequest { handle, key, client, cancelled });
        self.repaint(cx);
    }

    fn reconcile_reply(&mut self, cx: &Cx) {
        if !self.reply_allowed() {
            return;
        }
        let Some((key, pending, uncertain)) = self.with_draft(false, |d| (d.key.clone(), d.pending, d.uncertain)) else { return };
        if pending || !uncertain {
            return;
        }
        let client = store_client();
        self.modal = true;
        self.cancel(cx);
        let confirmed = app::confirm(
            "Reconcile reply?",
            "Complete a fresh mailbox sync and check Sent at the provider first.\n\nOnly continue if you checked delivery and decided another send is appropriate. This does not resend mail.",
            Some("I synced and checked Sent"),
            false,
        );
        self.modal = false;
        if !cx.screen().is_live() {
            self.release(cx);
            return;
        }
        let same = client.is_some() && is_current(client.as_ref());
        if confirmed && same && self.draft_key().as_deref() == Some(key.as_str()) && self.reply_allowed() {
            self.with_draft(false, |d| d.reconcile());
        }
        self.load_accounts(cx);
        self.arm(cx);
        self.repaint(cx);
    }

    /// C `screen_mail_reply_action`.
    pub(crate) fn reply_action(&mut self, cx: &Cx, act: i32) {
        match act {
            ACT_REPLY => self.edit_reply(cx),
            ACT_REPLY_SEND => self.send_reply(cx),
            ACT_REPLY_RECONCILE => self.reconcile_reply(cx),
            ACT_REPLY_CANCEL => {
                self.with_draft(false, |d| {
                    if !d.pending {
                        d.open = false;
                    }
                });
                self.repaint(cx);
            }
            _ => {}
        }
    }

    /// The reply part of the reader (C `screen_mail_reply_layout`).
    pub(crate) fn reply_layout(&self, _cx: &Cx, doc: &mut Doc, x: i32, w: i32) {
        if !store::supports("reply_mail_message") || !mail_account_writable(&self.accounts, self.body_account()) {
            return;
        }
        let t = theme();
        let d = self.with_draft(false, |d| d.clone());
        doc.text(x, w, &self.reply_context(), FontId::Caption, t.muted, DT_WORDBREAK);
        doc.space(px(8));
        let ready = self.reply_allowed();
        let pending = d.as_ref().is_some_and(|d| d.pending);
        if d.as_ref().is_some_and(|d| d.sent) {
            doc.notice(x, w, "Reply accepted by the provider.");
        }
        if let Some(e) = d.as_ref().and_then(|d| d.error) {
            doc.notice(x, w, e);
        }
        if pending {
            doc.loading(x, w, Some("Sending reply..."));
        }
        if d.as_ref().is_some_and(|d| d.uncertain) {
            doc.notice(x, w, "Delivery is uncertain. Sync and check Sent before another send.");
            doc.button(x, 0, "Reconcile after checking Sent", ButtonStyle::Bordered, ACT_REPLY_RECONCILE, 0, ready && !pending);
        }
        let label = if d.as_ref().is_some_and(|d| !d.text.is_empty()) { "Edit reply" } else { "Reply" };
        doc.button(x, 0, label, ButtonStyle::Bordered, ACT_REPLY, 0, ready && !pending);
        let Some(d) = d.filter(|d| d.open) else { return };
        doc.space(px(8));
        doc.text(x, w, if d.text.is_empty() { "Empty reply draft" } else { &d.text }, FontId::Body, t.ink, DT_WORDBREAK);
        let valid = mail_reply_body(Some(&d.text)).is_some();
        if !valid {
            doc.notice(x, w, "Use nonempty text, at most 100000 UTF-16 characters.");
        }
        let now = tick() as f64;
        if now < d.retry_until {
            doc.notice(x, w, "Wait for the mail reply cooldown before sending again.");
        }
        let can_send = ready && !pending && !d.uncertain && valid && now >= d.retry_until;
        doc.button(x, 0, "Send reply", ButtonStyle::Prominent, ACT_REPLY_SEND, 0, can_send);
        doc.button(x, 0, "Cancel reply", ButtonStyle::Bordered, ACT_REPLY_CANCEL, 0, !pending);
    }
}
