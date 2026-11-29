//! Port of core/mail.c: credential-free mail settings and memory-only message models.
//!
//! Accounts and sign-ins never retain credentials; messages never retain `body.html`, and summaries keep no body at
//! all. Strings the C kept as nullable `char *` are `Option<String>` where NULL had its own meaning.

use crate::json::Json;
use crate::strutil;

/// A positive, finite epoch-millisecond timestamp, or 0.
fn timestamp(j: &Json) -> f64 {
    match j.num() {
        Some(n) if n.is_finite() && n > 0.0 => n,
        _ => 0.0,
    }
}

/// `safe_web_url`: an https URL with a nonempty authority and no userinfo.
// TODO(dedupe): board
fn safe_web_url(value: Option<&str>) -> bool {
    let Some(value) = value else { return false };
    let Some(host) = value.strip_prefix("https://") else { return false };
    let end = host.find(['/', '?', '#']).unwrap_or(host.len());
    end != 0 && !host[..end].contains('@')
}

// MARK: - Accounts

#[derive(Clone, Debug, Default, PartialEq)]
pub struct MailAccount {
    pub id: i32,
    pub sync_days: i32,
    pub messages: i32,
    pub unread: i32,
    pub provider: String,
    pub email: String,
    pub label: Option<String>,
    pub status: Option<String>,
    pub last_sync_error: Option<String>,
    /// `None` if the field was omitted, empty if it was malformed.
    pub access: Option<String>,
    pub enabled: bool,
    pub syncing: bool,
    pub read_only: bool,
    /// Epoch milliseconds; zero when absent.
    pub last_sync_at: f64,
    pub created_at: f64,
    pub updated_at: f64,
}

impl MailAccount {
    /// `mail_account_parse`: needs an object with a positive id, a provider and an email.
    pub fn parse(j: &Json) -> Option<MailAccount> {
        let id = j.get("id").int_or(0);
        let provider = j.get("provider").str_nonempty();
        let email = j.get("email").str_nonempty();
        let (true, true, Some(provider), Some(email)) = (j.is_object(), id > 0, provider, email) else { return None };
        let access = j.has_key("access").then(|| j.get("access").str_or("").to_string());
        Some(MailAccount {
            id,
            provider: provider.to_string(),
            email: email.to_string(),
            label: j.get("label").dup_str(),
            read_only: access.as_deref() == Some("read"),
            access,
            status: j.get("status").dup_str(),
            last_sync_error: j.get("lastSyncError").dup_str(),
            enabled: j.get("enabled").bool_is(true),
            syncing: j.get("syncing").bool_is(true),
            sync_days: j.get("syncDays").int_or(30),
            messages: j.get("messages").int_or(0),
            unread: j.get("unread").int_or(0),
            last_sync_at: timestamp(j.get("lastSyncAt")),
            created_at: timestamp(j.get("createdAt")),
            updated_at: timestamp(j.get("updatedAt")),
        })
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct MailAccounts {
    pub accounts: Vec<MailAccount>,
    pub gmail: bool,
    pub outlook: bool,
    pub default_label: Option<String>,
    pub default_enabled: bool,
    pub default_sync_days: i32,
}

impl MailAccounts {
    /// `mail_accounts_parse`: `accounts` and `providers` must be arrays and every account valid.
    pub fn parse(j: &Json) -> Option<MailAccounts> {
        let (rows, providers, defaults) = (j.get("accounts"), j.get("providers"), j.get("defaults"));
        if !rows.is_array() || !providers.is_array() {
            return None;
        }
        let accounts = rows.items().iter().map(MailAccount::parse).collect::<Option<Vec<_>>>()?;
        let mut a = MailAccounts { accounts, ..Default::default() };
        for p in providers.items() {
            match p.str() {
                Some("gmail") => a.gmail = true,
                Some("outlook") => a.outlook = true,
                _ => {}
            }
        }
        a.default_label = defaults.get("label").dup_str();
        a.default_enabled = !defaults.get("enabled").bool_is(false);
        a.default_sync_days = defaults.get("syncDays").int_or(30);
        if !(1..=365).contains(&a.default_sync_days) {
            a.default_sync_days = 30;
        }
        Some(a)
    }
    /// `mail_account_find`.
    pub fn find(&self, id: i32) -> Option<&MailAccount> {
        self.accounts.iter().find(|a| a.id == id)
    }
    pub fn find_mut(&mut self, id: i32) -> Option<&mut MailAccount> {
        self.accounts.iter_mut().find(|a| a.id == id)
    }
    /// `mail_provider_available`: whether the server offers this provider.
    pub fn provider_available(&self, provider: &str) -> bool {
        (provider == "gmail" && self.gmail) || (provider == "outlook" && self.outlook)
    }
    /// `mail_account_readable`: a known, connected account.
    pub fn readable(&self, id: i32) -> bool {
        self.find(id).is_some_and(|a| a.status.as_deref() == Some("connected"))
    }
}

/// Validates a settings-only body; never copies credentials or other response fields. `days` must be 1 to 365 in
/// plain digits (surrounding whitespace allowed).
pub fn mail_settings_body(label: Option<&str>, enabled: bool, days: &str) -> Option<Json> {
    let trim = strutil::trim(days);
    if trim.is_empty() || !trim.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let n: u32 = trim.parse().ok().filter(|n| (1..=365).contains(n))?;
    let mut j = Json::object();
    j.set("label", label.unwrap_or(""));
    j.set_bool("enabled", enabled);
    j.set_num("syncDays", n as f64);
    Some(j)
}

// MARK: - Sign-in

#[derive(Clone, Debug, Default, PartialEq)]
pub struct MailSignIn {
    pub state: String,
    pub redirect_uri: String,
    pub provider: String,
    pub expires_at: f64,
    pub account_id: i32,
    pub server_finish: bool,
    /// A snapshot of the accounts before sign-in: only their ids, providers and statuses.
    pub before: MailAccounts,
}

fn oauth_web_url(uri: Option<&str>) -> bool {
    safe_web_url(uri) && uri.is_some_and(|u| u.bytes().all(|c| c > 32 && c != b'\\' && c != 127))
}

fn redirect_safe(uri: &str) -> bool {
    if oauth_web_url(Some(uri)) {
        return !uri.contains('#') && !uri.contains('?');
    }
    let Some(host) = uri.strip_prefix("http://") else { return false };
    let hb = host.as_bytes();
    let mut end = if host.starts_with("127.0.0.1") || host.starts_with("localhost") {
        9
    } else if host.starts_with("[::1]") {
        5
    } else {
        return false;
    };
    if hb.get(end) == Some(&b':') {
        end += 1;
        let port = end;
        let mut n: u32 = 0;
        while let Some(c) = hb.get(end).filter(|c| c.is_ascii_digit()) {
            n = n * 10 + (c - b'0') as u32;
            end += 1;
            if n > 65535 {
                return false;
            }
        }
        if end == port || n == 0 {
            return false;
        }
    }
    if hb.get(end).is_some_and(|&c| c != b'/') {
        return false;
    }
    uri.bytes().all(|c| c > 32 && c != 127 && !b"@?#\\".contains(&c))
}

impl MailSignIn {
    /// `mail_sign_in_parse`: a start answer with a safe provider URL, state, a safe redirect, an expiry and a boolean
    /// `finishesOnServer`, for a provider the server offers.
    pub fn parse(j: &Json, provider: &str, account_id: i32, before: &MailAccounts) -> Option<MailSignIn> {
        let state = j.get("state").str_nonempty()?;
        let redirect = j.get("redirectUri").str_nonempty()?;
        let expiry = timestamp(j.get("expiresAt"));
        if !oauth_web_url(j.get("url").str()) || !redirect_safe(redirect) {
            return None;
        }
        if expiry == 0.0 || j.get("finishesOnServer").bool_tristate() < 0 || !before.provider_available(provider) {
            return None;
        }
        let accounts = before
            .accounts
            .iter()
            .map(|a| MailAccount { id: a.id, provider: a.provider.clone(), status: a.status.clone(), ..Default::default() })
            .collect();
        Some(MailSignIn {
            state: state.to_string(),
            redirect_uri: redirect.to_string(),
            provider: provider.to_string(),
            expires_at: expiry,
            account_id,
            server_finish: j.get("finishesOnServer").bool_is(true),
            before: MailAccounts { accounts, ..Default::default() },
        })
    }

    /// `mail_sign_in_finish`: validates the redirect destination, a single state and code, the matching state and the
    /// expiry before building the exchange body `{"state","code"}`.
    pub fn finish(&self, url: Option<&str>, now_ms: f64) -> Option<Json> {
        if self.server_finish || !now_ms.is_finite() || now_ms >= self.expires_at {
            return None;
        }
        let url = url?;
        if url.contains('#') {
            return None;
        }
        let q = url.find('?')?;
        let redirect = self.redirect_uri.as_bytes();
        let ub = url.as_bytes();
        let (mut destination, mut expected) = (q, redirect.len());
        let skip = if self.redirect_uri.starts_with("https://") { 8 } else { 7 };
        let path = redirect.get(skip..).and_then(|r| r.iter().position(|&c| c == b'/')).map(|i| i + skip);
        // Browsers serialize an empty HTTP(S) path as /; nonempty paths still match exactly.
        if path.is_none_or(|p| p + 1 == redirect.len()) {
            if path.is_some() {
                expected -= 1;
            }
            if destination > 0 && ub[destination - 1] == b'/' {
                destination -= 1;
            }
        }
        if destination != expected || ub[..expected] != redirect[..expected] {
            return None;
        }
        let (mut state, mut code): (Option<Vec<u8>>, Option<Vec<u8>>) = (None, None);
        // One trailing '&' ends the query; any other empty pair is malformed.
        let query = &url[q + 1..];
        for pair in query.strip_suffix('&').unwrap_or(query).split('&') {
            let (key, value) = pair.split_once('=')?;
            let (key, value) = (decode(key.as_bytes())?, decode(value.as_bytes())?);
            match key.as_slice() {
                b"state" if state.is_none() => state = Some(value),
                b"code" if code.is_none() => code = Some(value),
                b"state" | b"code" | b"error" => return None,
                _ => {}
            }
        }
        let state = String::from_utf8(state?).ok()?;
        let code = String::from_utf8(code?).ok()?;
        if state != self.state || code.is_empty() {
            return None;
        }
        let mut body = Json::object();
        body.set("state", state);
        body.set("code", code);
        Some(body)
    }

    /// `mail_sign_in_completed`: a server-finished sign-in is done when the requested (or a new) account of the
    /// provider is connected and was absent or needed sign-in before. No updatedAt heuristic: normal syncs update that
    /// timestamp too.
    pub fn completed(&self, current: &MailAccounts) -> bool {
        if !self.server_finish {
            return false;
        }
        current.accounts.iter().any(|a| {
            if (self.account_id != 0 && a.id != self.account_id)
                || a.provider != self.provider
                || a.status.as_deref() != Some("connected")
            {
                return false;
            }
            self.before.find(a.id).is_none_or(|old| old.status.as_deref() == Some("reauth"))
        })
    }
}

fn hex(c: u8) -> Option<u8> {
    (c as char).to_digit(16).map(|d| d as u8)
}

/// Form decoding of one query component; `None` for a malformed escape or a control character.
fn decode(p: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(p.len());
    let mut i = 0;
    while i < p.len() {
        let mut c = p[i];
        if c == b'%' {
            if i + 2 >= p.len() {
                return None;
            }
            c = hex(p[i + 1])? * 16 + hex(p[i + 2])?;
            i += 2;
        } else if c == b'+' {
            c = b' ';
        }
        if c < 32 || c == 127 {
            return None;
        }
        out.push(c);
        i += 1;
    }
    Some(out)
}

/// Safe user-facing errors; only recognized validation details affect the message.
pub fn mail_error_message(status: i32, finishing: bool, detail: Option<&str>) -> &'static str {
    if status == 400 && !finishing && detail == Some("Label too long") {
        return "Mailbox labels must be at most 200 characters after trimming whitespace.";
    }
    match status {
        400 if finishing => "Sign-in expired, was already used, or was refused. Start sign-in again.",
        400 => "The server refused these settings; check its OAuth and encryption configuration.",
        401 => "This token expired or was revoked. Reconnect to the server.",
        403 => "Mail account settings require an Admin token.",
        404 => "This mail route or account is no longer available. Refresh or reconnect to the server.",
        409 if finishing => {
            "A different mailbox was selected (HTTP 409). The original account is unchanged; start again with its mailbox, or connect the other mailbox separately."
        }
        409 => "This account needs sign-in again (HTTP 409).",
        429 => "The server is rate limiting mail requests. Wait before trying again.",
        503 => "This mail provider is unavailable on the server (HTTP 503). Check the server configuration.",
        _ => "The request did not complete. Refresh account status before trying a write again.",
    }
}

// MARK: - Messages

#[derive(Clone, Debug, Default, PartialEq)]
pub struct MailAttachment {
    pub id: Option<String>,
    pub name: Option<String>,
    pub mime_type: Option<String>,
    pub size: f64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct MailMessage {
    pub account_id: i32,
    pub id: String,
    pub thread_id: Option<String>,
    /// `Name <address>` or the address.
    pub sender: String,
    pub to: String,
    pub cc: String,
    pub reply_to: String,
    pub subject: Option<String>,
    pub snippet: Option<String>,
    /// Only a [`mail_message_web_url_safe`] URL.
    pub web_url: Option<String>,
    /// The plain-text body, only when parsed with `body`.
    pub text: Option<String>,
    pub labels: Vec<String>,
    pub attachments: Vec<MailAttachment>,
    pub received_at: f64,
    pub is_read: bool,
    pub in_inbox: bool,
    pub is_starred: bool,
    pub truncated: bool,
}

/// An https URL whose host is plain letters, digits and `.-:[]`, with no whitespace, controls or backslashes.
pub fn mail_message_web_url_safe(url: Option<&str>) -> bool {
    if !safe_web_url(url) {
        return false;
    }
    let url = url.unwrap_or_default();
    let host = &url.as_bytes()[8..];
    let authority = host.iter().position(|c| b"/?#".contains(c)).unwrap_or(host.len());
    if !host[..authority].iter().all(|&c| c.is_ascii_alphanumeric() || b".-:[]".contains(&c)) {
        return false;
    }
    url.bytes().all(|c| c > 32 && c != 127 && c != b'\\')
}

fn address_text(j: &Json) -> String {
    let email = j.get("address").str_or("");
    match j.get("name").str_nonempty() {
        Some(name) => format!("{name} <{email}>"),
        None => email.to_string(),
    }
}

fn addresses_text(rows: &Json) -> String {
    let mut text = String::new();
    for i in 0..rows.count() {
        if i > 0 {
            text.push_str(", ");
        }
        text.push_str(&address_text(rows.at(i)));
    }
    text
}

impl MailMessage {
    /// `mail_message_parse`. Never retains body.html; summaries (`body` false) never retain any body, and a body
    /// read requires a `body` object.
    pub fn parse(j: &Json, body: bool) -> Option<MailMessage> {
        let account = j.get("accountId").int_or(0);
        let id = j.get("id").str_nonempty()?;
        if !j.is_object() || account <= 0 || (body && !j.get("body").is_object()) {
            return None;
        }
        let url = j.get("webUrl").str();
        let attachments = j.get("attachments");
        let mut m = MailMessage {
            account_id: account,
            id: id.to_string(),
            thread_id: j.get("threadId").dup_str(),
            sender: address_text(j.get("from")),
            to: addresses_text(j.get("to")),
            cc: addresses_text(j.get("cc")),
            reply_to: addresses_text(j.get("replyTo")),
            subject: j.get("subject").dup_str(),
            snippet: j.get("snippet").dup_str(),
            received_at: timestamp(j.get("receivedAt")),
            is_read: j.get("isRead").bool_is(true),
            in_inbox: j.get("inInbox").bool_is(true),
            is_starred: j.get("isStarred").bool_is(true),
            labels: j.get("labels").dup_strings(),
            web_url: mail_message_web_url_safe(url).then(|| url.unwrap_or_default().to_string()),
            attachments: attachments
                .items()
                .iter()
                .map(|a| MailAttachment {
                    id: a.get("id").dup_str(),
                    name: a.get("name").dup_str(),
                    mime_type: a.get("mimeType").dup_str(),
                    size: timestamp(a.get("size")),
                })
                .collect(),
            ..Default::default()
        };
        if body {
            let b = j.get("body");
            m.text = b.get("text").dup_str();
            m.truncated = b.get("truncated").bool_is(true);
        }
        Some(m)
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct MailMessages {
    pub messages: Vec<MailMessage>,
    pub next_cursor: Option<String>,
}

/// Newest first, then by account and id descending.
fn message_order(a: &MailMessage, b: &MailMessage) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    if a.received_at != b.received_at {
        return if a.received_at > b.received_at { Ordering::Less } else { Ordering::Greater };
    }
    if a.account_id != b.account_id {
        return b.account_id.cmp(&a.account_id);
    }
    b.id.as_bytes().cmp(a.id.as_bytes())
}

impl MailMessages {
    /// `mail_messages_parse`: a page of summaries with a nonempty string or null `nextCursor`.
    pub fn parse(j: &Json) -> Option<MailMessages> {
        let (rows, cursor) = (j.get("messages"), j.get("nextCursor"));
        if !rows.is_array() || (!cursor.is_null() && cursor.str_nonempty().is_none()) {
            return None;
        }
        let messages = rows.items().iter().map(|r| MailMessage::parse(r, false)).collect::<Option<Vec<_>>>()?;
        Some(MailMessages { messages, next_cursor: cursor.dup_str() })
    }
    /// `mail_message_find`.
    pub fn find(&self, account: i32, id: &str) -> Option<&MailMessage> {
        self.messages.iter().find(|m| m.account_id == account && m.id == id)
    }
    /// `mail_messages_append`: takes a page, deduplicating by account+id and sorting newest first. The page's cursor
    /// replaces this one.
    pub fn append(&mut self, page: MailMessages) {
        for row in page.messages {
            if self.find(row.account_id, &row.id).is_none() {
                self.messages.push(row);
            }
        }
        self.messages.sort_by(message_order);
        self.next_cursor = page.next_cursor;
    }
    /// `mail_messages_prune`: purges messages of removed or revoked accounts (and then the cursor); true if private
    /// state changed.
    pub fn prune(&mut self, accounts: &MailAccounts) -> bool {
        let before = self.messages.len();
        self.messages.retain(|m| accounts.readable(m.account_id));
        let changed = self.messages.len() != before;
        if changed {
            self.next_cursor = None;
        }
        changed
    }
}

// MARK: - Filters

/// List filters. Flags: -1 any, 0 false, 1 true.
#[derive(Clone, Debug, PartialEq)]
pub struct MailFilter {
    pub account: i32,
    pub unread: i32,
    pub inbox: i32,
    pub starred: i32,
    pub q: Option<String>,
    pub label: Option<String>,
    pub thread: Option<String>,
}

impl Default for MailFilter {
    /// `mail_filter_init`: every account and every flag.
    fn default() -> Self {
        MailFilter { account: 0, unread: -1, inbox: -1, starred: -1, q: None, label: None, thread: None }
    }
}

impl MailFilter {
    pub fn new() -> Self {
        Self::default()
    }
    /// `mail_filter_free`: back to [`MailFilter::default`].
    pub fn clear(&mut self) {
        *self = Self::default();
    }
    /// `mail_filter_args`: omits empty filters and the first page's cursor; always a limit of 50.
    pub fn args(&self, cursor: Option<&str>) -> Json {
        let mut args = Json::object();
        if self.account > 0 {
            args.set_num("account", self.account as f64);
        }
        for (key, value) in [("q", &self.q), ("label", &self.label), ("thread", &self.thread)] {
            if let Some(v) = value.as_deref().filter(|v| !v.is_empty()) {
                args.set(key, v);
            }
        }
        for (key, flag) in [("unread", self.unread), ("inbox", self.inbox), ("starred", self.starred)] {
            if flag >= 0 {
                args.set_num(key, flag as f64);
            }
        }
        if let Some(c) = cursor.filter(|c| !c.is_empty()) {
            args.set("cursor", c);
        }
        args.set_num("limit", 50.0);
        args
    }
}

/// Safe user-facing errors for reads; `detail` is a message or account read rather than the list.
pub fn mail_read_error(status: i32, detail: bool) -> &'static str {
    match status {
        400 => "The server refused these filters or cursor. Reset filters or refresh the list (search is limited to 200 characters).",
        401 => "This token expired or was revoked. Reconnect to the server.",
        403 => "Mail requires an Admin token. Reconnect with an authorized token.",
        404 if detail => "This message or account was removed from the synced copy. Refresh the list.",
        404 => "Mail is no longer available. Refresh account status or reconnect to the server.",
        409 => "This mailbox needs sign-in again. Check Mail account settings.",
        429 => "The server is rate limiting mail requests. Retry after the cooldown.",
        503 => "Mail is unavailable on the server. Retry after the cooldown.",
        _ => "Mail could not be loaded. Retry after the cooldown.",
    }
}
