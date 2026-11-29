//! Port of core/mcp.c: operator MCP registry forms. Secrets are write-only, and the sign-in lifetime belongs to core.

use crate::json::Json;
use crate::strutil;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum McpSecretMode {
    Keep,
    Replace,
    Clear,
}

fn ascii_word(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_'
}

fn name_ok(s: &str, env: bool) -> bool {
    let b = s.as_bytes();
    if b.is_empty() || b.len() > if env { 128 } else { 64 } {
        return false;
    }
    if env && !(b[0].is_ascii_alphabetic() || b[0] == b'_') {
        return false;
    }
    b.iter().all(|&c| ascii_word(c) || (!env && c == b'-'))
}

fn repo_ok(s: Option<&str>) -> bool {
    let Some(s) = s else { return false };
    let Some(slash) = s.find('/') else { return false };
    if slash == 0 || slash + 1 == s.len() {
        return false;
    }
    s.bytes().enumerate().all(|(i, c)| i == slash || ascii_word(c) || c == b'.' || c == b'-')
}

/// At most `limit` UTF-16 units, as core's JavaScript strings count them.
fn utf16_fits(s: Option<&str>, limit: usize) -> bool {
    s.is_some_and(|s| s.encode_utf16().nth(limit).is_none())
}

fn text_ok(s: Option<&str>, limit: usize) -> bool {
    utf16_fits(s, limit) && s.is_some_and(|s| s.bytes().all(|c| c >= 32))
}

/// An https URL, or http on core's loopback host, with a nonempty host, no userinfo, backslash, whitespace or
/// control characters, and a valid port when one is given.
pub fn mcp_secure_url(url: &str) -> bool {
    let b = url.as_bytes();
    if b.iter().any(|&c| c < 32) {
        return false;
    }
    let https = url.starts_with("https://");
    if !https && !url.starts_with("http://") {
        return false;
    }
    let host = if https { 8 } else { 7 };
    let end = b[host..].iter().position(|c| b"/?#".contains(c)).map_or(b.len(), |i| i + host);
    if end == host {
        return false;
    }
    if b[host..end].iter().any(|&c| c == b'@' || c == b'\\' || strutil::is_space(c)) {
        return false;
    }
    let mut port = host;
    if b[host] == b'[' {
        match b[host..].iter().position(|&c| c == b']') {
            Some(i) if host + i < end => port = host + i + 1,
            _ => return false,
        }
    } else {
        while port < end && b[port] != b':' {
            port += 1;
        }
    }
    if port == host {
        return false;
    }
    if port < end {
        if b[port] != b':' || port + 1 == end {
            return false;
        }
        let mut n: u32 = 0;
        for &c in &b[port + 1..end] {
            if !c.is_ascii_digit() {
                return false;
            }
            n = n * 10 + (c - b'0') as u32;
            if n > 65535 {
                return false;
            }
        }
        if n == 0 {
            return false;
        }
    }
    if https {
        return true;
    }
    matches!(&url[host..port], "localhost" | "127.0.0.1" | "[::1]")
}

/// Whether the query starting at `q` (before any fragment) has `key=` with a nonempty value.
fn query_has(b: &[u8], q: usize, key: &str) -> bool {
    let key = key.as_bytes();
    let n = key.len();
    let end = b[q..].iter().position(|&c| c == b'#').map_or(b.len(), |i| i + q);
    let mut p = Some(q);
    while let Some(at) = p.filter(|&at| at < end) {
        if end - at <= n + 1 {
            return false;
        }
        if b[at..].starts_with(key) && b[at + n] == b'=' && !matches!(b[at + n + 1], b'&' | b'#') {
            return true;
        }
        p = b[at..].iter().position(|&c| c == b'&').map(|i| at + i + 1);
    }
    false
}

/// A secure callback URL whose query (before any fragment) carries a state and a code or an error.
pub fn mcp_callback_url(url: &str) -> bool {
    if !mcp_secure_url(url) {
        return false;
    }
    let b = url.as_bytes();
    let Some(q) = url.find('?') else { return false };
    let fragment = url.find('#');
    fragment.is_none_or(|f| q < f)
        && query_has(b, q + 1, "state")
        && (query_has(b, q + 1, "code") || query_has(b, q + 1, "error"))
}

/// A row's id: millisecond ids are larger than `i32`, and malformed ones (0 here) must never select another server.
pub fn mcp_server_id(row: &Json) -> f64 {
    let id = row.get("id").num_or(0.0);
    if id.is_finite() && id > 0.0 && id <= 9007199254740991.0 && id.floor() == id { id } else { 0.0 }
}

fn secret_map_ok(map: &Json, env: bool) -> bool {
    if !map.is_object() || map.count() > 32 {
        return false;
    }
    map.entries().all(|(key, val)| {
        let key_ok = if env {
            name_ok(key, true)
        } else {
            !key.is_empty() && key.len() <= 128 && key.bytes().all(|c| ascii_word(c) || b"!#$%&'*+.^`|~-".contains(&c))
        };
        let val = val.str();
        key_ok && utf16_fits(val, 8192) && val.is_some_and(|v| !v.contains(['\r', '\n']))
    })
}

const TEXTS: [(&str, usize); 9] = [
    ("name", 64),
    ("label", 200),
    ("transport", 5),
    ("url", 2048),
    ("command", 1024),
    ("oauthClientId", 256),
    ("oauthScope", 1024),
    ("oauthClientName", 100),
    ("oauthRedirect", 8),
];

const RESERVED: [&str; 5] = ["reviewer_memory", "reviewer_ssh", "reviewer_slack", "reviewer_workers", "browser"];

/// Copies only writable fields, validates them, and includes secrets only with explicit replacement or clearing.
/// `fields` holds JSON `args`/`repos` and string-to-string `headers`/`env`. The error is a value-free diagnostic. An
/// omitted (null) HTTP `url` preserves the endpoint on updates; creates and transport changes must supply it.
pub fn mcp_form_body(
    fields: &Json,
    headers: McpSecretMode,
    env: McpSecretMode,
    client_secret: McpSecretMode,
) -> Result<Json, String> {
    let fail = |message: &str| Err(message.to_string());
    let mut body = Json::object();
    let transport = strutil::trim(fields.get("transport").str_or(""));
    let (stdio, http) = (transport == "stdio", transport == "http");
    let preserve_url = http && fields.get("url").is_null();
    if !stdio && !http {
        return fail("Choose HTTP or stdio.");
    }
    for (key, max) in TEXTS {
        if preserve_url && key == "url" {
            continue;
        }
        let inactive = (stdio && key == "url") || (http && key == "command");
        let s = strutil::trim(if inactive { "" } else { fields.get(key).str_or("") });
        if !text_ok(Some(s), max) {
            return fail("A text field is too long or contains control characters.");
        }
        body.set(key, s);
    }
    let name = body.get("name").str_or("");
    if !name_ok(name, false) {
        return fail("Use 1 to 64 letters, digits, underscores or hyphens for the tool name.");
    }
    if RESERVED.contains(&name) {
        return fail("That tool name is reserved by Briareus.");
    }
    let (args, repos) = (fields.get("args"), fields.get("repos"));
    if stdio {
        if !args.is_array() || args.count() > 64 {
            return fail("Arguments must be a JSON array of up to 64 strings.");
        }
        if !args.items().iter().all(|a| utf16_fits(a.str(), 4096)) {
            return fail("Each argument must be a string of up to 4096 UTF-16 units.");
        }
    }
    if !repos.is_array() {
        return fail("Choose all repositories or selected repositories.");
    }
    let mut unique: Vec<&str> = Vec::new();
    for r in repos.items() {
        let r = r.str();
        if !repo_ok(r) {
            return fail("Repositories must be written as owner/name.");
        }
        let r = r.unwrap_or_default();
        if !unique.contains(&r) {
            unique.push(r);
        }
    }
    body.set("repos", unique.into_iter().map(Json::from).collect::<Vec<_>>());
    if fields.get("enabled").bool_tristate() < 0 {
        return fail("Enabled must be a boolean.");
    }
    body.set("enabled", fields.get("enabled").clone());
    if http {
        if !preserve_url && !mcp_secure_url(body.get("url").str_or("")) {
            return fail("Enter an HTTPS endpoint, or HTTP on core's loopback host.");
        }
        body.set("command", "");
        body.set("args", Json::array());
    } else {
        if body.get("command").str_or("").is_empty() {
            return fail("Enter a command to run on the core machine.");
        }
        body.set("url", "");
        body.set("args", args.clone());
    }
    if !matches!(body.get("oauthRedirect").str(), Some("callback" | "loopback")) {
        return fail("Choose callback or loopback OAuth.");
    }
    for (i, (mode, key)) in [(headers, "headers"), (env, "env"), (client_secret, "oauthClientSecret")].into_iter().enumerate() {
        match mode {
            McpSecretMode::Keep => {}
            McpSecretMode::Clear => body.set(key, if i == 2 { Json::from("") } else { Json::object() }),
            McpSecretMode::Replace => {
                let v = fields.get(key);
                let ok = if i == 2 { text_ok(v.str(), 1024) } else { secret_map_ok(v, i == 1) };
                if !ok {
                    return fail(
                        "Invalid secret fields: use string values and valid names; values are never shown in diagnostics.",
                    );
                }
                body.set(key, v.clone());
            }
        }
    }
    Ok(body)
}

/// A server's pending sign-in as the latest read reports it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct McpSignIn {
    pub url: Option<String>,
    pub paste: bool,
    pub blocked: bool,
}

impl McpSignIn {
    /// A fresh read is authoritative: a null URL means expired, completed or invalidated, regardless of status. A new
    /// URL starts a new lifetime; the same URL stays blocked after a failed finish.
    pub fn update(&mut self, row: &Json) {
        let url = row.get("signInUrl").str_nonempty().filter(|u| mcp_secure_url(u));
        if self.url.as_deref() != url {
            *self = McpSignIn { url: url.map(str::to_string), ..Default::default() };
        }
        self.paste = url.is_some() && row.get("signInNeedsPaste").bool_is(true);
    }
    /// After a failed finish, the same URL stays blocked until the operator starts a fresh sign-in.
    pub fn failed(&mut self) {
        self.blocked = true;
    }
    pub fn clear(&mut self) {
        *self = McpSignIn::default();
    }
    pub fn can_finish(&self) -> bool {
        self.url.is_some() && self.paste && !self.blocked
    }
}
