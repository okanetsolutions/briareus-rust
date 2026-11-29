//! Port of core/mail_reply.c: owned, connection-lifetime, memory-only reply drafts. No message bodies or credentials
//! are persisted.

use crate::api::ApiError;
use crate::json::Json;
use crate::mail::{MailAccount, MailAccounts, MailMessage};
use crate::saved_prompt::js_space;

/// Whether `after` is still the account `before` was: same id, creation time, provider and address.
pub fn mail_reply_same_account(before: Option<&MailAccount>, after: Option<&MailAccount>) -> bool {
    let (Some(before), Some(after)) = (before, after) else { return false };
    before.id == after.id && before.created_at == after.created_at && before.provider == after.provider && before.email == after.email
}

/// A connected, non-read-only account of an offered provider whose access is omitted or `manage`.
pub fn mail_account_writable(accounts: &MailAccounts, id: i32) -> bool {
    let Some(a) = accounts.find(id) else { return false };
    if a.status.as_deref() != Some("connected") || a.read_only || !accounts.provider_available(&a.provider) {
        return false;
    }
    a.access.as_deref().is_none_or(|access| access == "manage")
}

/// A stable draft identity: account, creation timestamp, provider, address and original message id, with lengths so
/// no two identities collide. `None` for an unknown account or a message without an id.
pub fn mail_reply_key(accounts: &MailAccounts, message: Option<&MailMessage>) -> Option<String> {
    let m = message?;
    let a = accounts.find(m.account_id)?;
    if m.id.is_empty() {
        return None;
    }
    Some(format!(
        "{}:{:.0}:{}:{}:{}:{}:{}",
        a.id,
        a.created_at,
        a.provider.len(),
        a.provider,
        a.email.len(),
        a.email,
        m.id
    ))
}

/// The most UTF-16 units a reply may have.
pub const REPLY_LIMIT: usize = 100000;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct MailReply {
    /// The stable identity of the message replied to (`mail_reply_key`).
    pub key: String,
    pub text: String,
    pub error: Option<&'static str>,
    pub pending: bool,
    pub uncertain: bool,
    pub sent: bool,
    pub open: bool,
    /// Milliseconds; no new attempt before then.
    pub retry_until: f64,
}

/// The draft for `key` among `drafts`, created (newest first) only when `create` asks.
pub fn mail_reply_find<'a>(drafts: &'a mut Vec<MailReply>, key: Option<&str>, create: bool) -> Option<&'a mut MailReply> {
    let key = key?;
    if let Some(i) = drafts.iter().position(|d| d.key == key) {
        return Some(&mut drafts[i]);
    }
    if !create {
        return None;
    }
    drafts.insert(0, MailReply { key: key.to_string(), ..Default::default() });
    drafts.first_mut()
}

/// The request body `{"text": ...}`, or `None` for blank text or over [`REPLY_LIMIT`] UTF-16 units. The text is kept
/// as written.
pub fn mail_reply_body(text: Option<&str>) -> Option<Json> {
    let text = text.unwrap_or("");
    let mut units = 0usize;
    let mut nonempty = false;
    for c in text.chars() {
        units += c.len_utf16();
        if units > REPLY_LIMIT {
            return None;
        }
        if !js_space(c) {
            nonempty = true;
        }
    }
    if !nonempty {
        return None;
    }
    let mut body = Json::object();
    body.set("text", text);
    Some(body)
}

fn reply_error(status: i32) -> &'static str {
    match status {
        400 => "The server refused the reply. Use nonempty text within 100000 characters.",
        401 => "This token expired or was revoked. Reconnect to the server.",
        403 => "Reconnect this mailbox in Settings > Mail with manage access; an Admin server token is also required.",
        404 => "The message or mailbox is no longer available. Refresh mail.",
        409 => "The mailbox changed or needs sign-in. Refresh its status in Settings > Mail.",
        429 => "Mail is rate limited. Wait for the cooldown before sending again.",
        0 => "The reply may have been sent. Sync the mailbox and check Sent before confirming reconciliation here.",
        _ => "The server refused the reply. Review the draft and mailbox status before trying again.",
    }
}

impl MailReply {
    /// Starts sending, unless one is under way, its outcome is uncertain, the cooldown runs or the text is invalid.
    pub fn begin(&mut self, now: f64) -> bool {
        if self.pending || self.uncertain || now < self.retry_until || mail_reply_body(Some(&self.text)).is_none() {
            return false;
        }
        self.pending = true;
        self.sent = false;
        self.error = None;
        true
    }
    /// The send's outcome. Anything but a definite refusal leaves it uncertain: it may have gone through.
    pub fn finish(&mut self, cancelled: bool, ok: bool, answer: &Json, error: Option<&ApiError>, now: f64) {
        if !self.pending {
            return;
        }
        self.pending = false;
        if let Some(e) = error
            && e.retry_after.is_finite()
            && e.retry_after > 0.0
        {
            let mut until = now + e.retry_after * 1000.0;
            if !until.is_finite() {
                until = f64::MAX;
            }
            if until > self.retry_until {
                self.retry_until = until;
            }
        }
        if error.is_some_and(|e| e.status == 429) && self.retry_until < now + 10000.0 {
            self.retry_until = now + 10000.0;
        }
        let accepted = ok && answer.get("status").str() == Some("accepted") && answer.get("action").str() == Some("reply");
        if !cancelled && accepted {
            self.text.clear();
            self.sent = true;
            self.open = false;
            self.error = None;
            return;
        }
        let refusal = error.is_some_and(ApiError::is_refusal);
        self.uncertain = cancelled || ok || !refusal || error.is_some_and(|e| e.status == 408);
        self.error = Some(reply_error(if self.uncertain { 0 } else { error.map_or(0, |e| e.status) }));
    }
    /// Explicit operator acknowledgement after a fresh sync and checking Sent, never while the transport is pending.
    pub fn reconcile(&mut self) -> bool {
        if self.pending || !self.uncertain {
            return false;
        }
        self.uncertain = false;
        self.error = None;
        true
    }
}
