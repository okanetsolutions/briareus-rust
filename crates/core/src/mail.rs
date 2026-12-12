//! Port of core/mail.c: credential-free mail settings.
//!
//! Accounts and sign-ins never retain credentials. Strings the C kept as nullable `char *` are `Option<String>`
//! where NULL had its own meaning.

use crate::board;
use crate::json::Json;
use crate::strutil;

/// A positive, finite epoch-millisecond timestamp, or 0.
fn timestamp(j: &Json) -> f64 {
    match j.num() {
        Some(n) if n.is_finite() && n > 0.0 => n,
        _ => 0.0,
    }
}

/// `safe_web_url` of a value that may be missing.
fn safe_web_url(value: Option<&str>) -> bool {
    value.is_some_and(board::safe_web_url)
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
