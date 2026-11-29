//! Port of core/mail_wake.c: a session's mail wake rules and caps, edited as a draft against the last read.

use crate::json::Json;
use crate::mail::MailAccounts;
use crate::saved_prompt::js_space;
use crate::strutil;

pub const MAIL_WAKE_LIMIT: usize = 20;
pub const MAIL_WAKE_CAPS: usize = 2;
pub const MAIL_WAKE_FILTERS: usize = 3;
pub const MAIL_WAKE_CAP_KEYS: [&str; MAIL_WAKE_CAPS] = ["perHour", "maxTurns"];
pub const MAIL_WAKE_CAP_LABELS: [&str; MAIL_WAKE_CAPS] = ["Wakes an hour", "Turns in a row"];
pub const MAIL_WAKE_FILTER_KEYS: [&str; MAIL_WAKE_FILTERS] = ["to", "from", "subject"];
pub const MAIL_WAKE_FILTER_LABELS: [&str; MAIL_WAKE_FILTERS] = ["To or Cc", "From", "Subject contains"];

/// Editable rules (a JSON array once read; null before) and cap texts, plus their baseline from the last read.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MailWake {
    pub rules: Json,
    pub saved_rules: Json,
    pub caps: [String; MAIL_WAKE_CAPS],
    pub saved_caps: [String; MAIL_WAKE_CAPS],
}

fn rule_readable(rule: &Json) -> bool {
    if !rule.is_object() || rule.get("account").int_or(0) < 1 {
        return false;
    }
    let (id, enabled) = (rule.get("id"), rule.get("enabled"));
    if !id.is_null() && id.str_nonempty().is_none() {
        return false;
    }
    if !enabled.is_null() && enabled.bool_tristate() < 0 {
        return false;
    }
    MAIL_WAKE_FILTER_KEYS.iter().all(|k| {
        let v = rule.get(k);
        v.is_null() || v.is_string()
    })
}

/// C's `strtol` over the whole (already trimmed) text: an optional sign and decimal digits, nothing else.
pub(crate) fn whole_number(text: &str) -> Option<i64> {
    let digits = text.strip_prefix(['+', '-']).unwrap_or(text);
    if digits.is_empty() || !digits.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    text.strip_prefix('+').unwrap_or(text).parse().ok()
}

/// C's `atoi`: leading whitespace, an optional sign and as many digits as follow; 0 when there are none.
fn atoi(text: &str) -> i64 {
    let t = text.trim_start_matches(|c: char| c.is_ascii() && strutil::is_space(c as u8));
    let (negative, digits) = match t.as_bytes().first() {
        Some(b'-') => (true, &t[1..]),
        Some(b'+') => (false, &t[1..]),
        _ => (false, t),
    };
    let mut n: i64 = 0;
    for c in digits.bytes().take_while(u8::is_ascii_digit) {
        n = n.saturating_mul(10).saturating_add((c - b'0') as i64);
    }
    if negative { -n } else { n }
}

impl MailWake {
    fn baseline(&mut self) {
        self.saved_rules = self.rules.clone();
        self.saved_caps = self.caps.clone();
    }
    /// `mail_wake_read`: atomic, so a malformed record leaves the previous draft intact. Missing fields alone use
    /// defaults (enabled rules, empty filters, 30 an hour and 10 turns).
    pub fn read(&mut self, record: &Json) -> bool {
        if !record.is_object() {
            return false;
        }
        let rules = record.get("rules");
        if (!rules.is_null() && !rules.is_array()) || rules.count() > MAIL_WAKE_LIMIT {
            return false;
        }
        let mut next = MailWake { rules: Json::array(), ..Default::default() };
        for r in rules.items() {
            if !rule_readable(r) {
                return false;
            }
            let mut rule = r.clone();
            if rule.get("enabled").is_null() {
                rule.set_bool("enabled", true);
            }
            for k in MAIL_WAKE_FILTER_KEYS {
                if rule.get(k).is_null() {
                    rule.set(k, "");
                }
            }
            next.rules.push(rule);
        }
        for c in 0..MAIL_WAKE_CAPS {
            let value = record.get(MAIL_WAKE_CAP_KEYS[c]);
            let n = value.int_or(-1);
            if !value.is_null() && (!value.is_number() || n < 0) {
                return false;
            }
            next.caps[c] = if value.is_null() { if c > 0 { 10 } else { 30 } } else { n }.to_string();
        }
        next.baseline();
        *self = next;
        true
    }
    /// Whether the draft differs from the last read.
    pub fn dirty(&self) -> bool {
        self.rules != self.saved_rules || self.caps != self.saved_caps
    }
    /// Back to the last read.
    pub fn discard(&mut self) {
        self.rules = self.saved_rules.clone();
        self.caps = self.saved_caps.clone();
    }
    /// Appends an enabled rule for `account` with empty filters, unless unread or full.
    pub fn add(&mut self, account: i32) -> bool {
        if !self.rules.is_array() || self.rules.count() >= MAIL_WAKE_LIMIT {
            return false;
        }
        let mut r = Json::object();
        r.set_num("account", account as f64);
        r.set_bool("enabled", true);
        for k in MAIL_WAKE_FILTER_KEYS {
            r.set(k, "");
        }
        self.rules.push(r);
        true
    }
    /// Removes rule `row`; out of range does nothing.
    pub fn remove(&mut self, row: usize) {
        if let Some(rules) = self.rules.as_array_mut()
            && row < rules.len()
        {
            rules.remove(row);
        }
    }

    /// `mail_wake_body`: the PUT body, or an explanation. Never copies server bookkeeping (`since`, ...) into it.
    /// `tools` is [`mail_wake_tools`]; enabled rules need it on and a usable mailbox in `accounts`.
    pub fn body(&self, accounts: Option<&MailAccounts>, tools: i32) -> Result<Json, String> {
        if !self.rules.is_array() || self.rules.count() > MAIL_WAKE_LIMIT {
            return Err("A session keeps at most 20 rules.".into());
        }
        let mut out = Json::object();
        let mut rules = Json::array();
        let items = self.rules.items();
        for (i, r) in items.iter().enumerate() {
            let n = i + 1;
            let account = r.get("account").int_or(0);
            if !rule_readable(r) {
                return Err(format!("Rule {n} needs a mailbox and valid fields."));
            }
            let enabled = !r.get("enabled").bool_is(false);
            if enabled && tools != 1 {
                return Err("Mail tools must be enabled in this project's settings before enabling rules.".into());
            }
            if enabled && !accounts.is_some_and(|a| mail_wake_mailbox_usable(a, account)) {
                return Err(format!(
                    "Rule {n} needs a connected, enabled mailbox with an available provider; choose another or turn the rule off."
                ));
            }
            let mut rule = Json::object();
            let id = r.get("id").str_nonempty();
            rule.set_str("id", id);
            if let Some(id) = id
                && items[..i].iter().any(|e| e.get("id").str() == Some(id))
            {
                return Err("Duplicate rule id; refresh before saving.".into());
            }
            rule.set_num("account", account as f64);
            rule.set_bool("enabled", enabled);
            for (f, key) in MAIL_WAKE_FILTER_KEYS.iter().enumerate() {
                let Some(text) = filter_text(r.get(key).str_or(""), f != 2) else {
                    let kind = if f == 2 { "valid text" } else { "one email address or empty" };
                    return Err(format!(
                        "Rule {n}: {} must be {kind}, at most 320 UTF-16 characters.",
                        MAIL_WAKE_FILTER_LABELS[f]
                    ));
                };
                rule.set(key, text);
            }
            rules.push(rule);
        }
        out.set("rules", rules);
        for c in 0..MAIL_WAKE_CAPS {
            let max = if c > 0 { 1000 } else { 600 };
            match whole_number(strutil::trim(&self.caps[c])).filter(|n| (1..=max).contains(n)) {
                Some(n) => out.set_num(MAIL_WAKE_CAP_KEYS[c], n as f64),
                None => return Err(format!("{} must be a whole number from 1 to {max}.", MAIL_WAKE_CAP_LABELS[c])),
            }
        }
        Ok(out)
    }

    /// Whether `sent` (a body this draft produced) is what this read holds: the same caps and, for every key sent,
    /// the same rule values.
    pub fn saved_matches(&self, sent: &Json) -> bool {
        let sent_rules = sent.get("rules");
        if self.rules.count() != sent_rules.count() {
            return false;
        }
        for c in 0..MAIL_WAKE_CAPS {
            if atoi(&self.caps[c]) != sent.get(MAIL_WAKE_CAP_KEYS[c]).int_or(-1) as i64 {
                return false;
            }
        }
        (0..self.rules.count()).all(|i| {
            let (a, b) = (self.rules.at(i), sent_rules.at(i));
            b.entries().all(|(key, value)| a.get(key) == value)
        })
    }
}

/// Whether a record has any enabled rule.
pub fn mail_wake_active(record: &Json) -> bool {
    record.get("rules").is_array() && record.get("rules").items().iter().any(|r| r.is_object() && !r.get("enabled").bool_is(false))
}

/// An enabled, connected mailbox whose provider the server offers.
pub fn mail_wake_mailbox_usable(accounts: &MailAccounts, id: i32) -> bool {
    accounts
        .find(id)
        .is_some_and(|a| a.enabled && a.status.as_deref() == Some("connected") && accounts.provider_available(&a.provider))
}

/// The project's `mailToolsEnabled`: -1 unknown, malformed or missing project; 0 off; 1 on. Only pass the answer of
/// GET /settings/projects (an array or `{"projects": [...]}`).
pub fn mail_wake_tools(projects: &Json, repo: Option<&str>) -> i32 {
    let rows = if projects.is_array() { projects } else { projects.get("projects") };
    let Some(repo) = repo else { return -1 };
    if !rows.is_array() {
        return -1;
    }
    rows.items()
        .iter()
        .find(|row| row.get("repo").str() == Some(repo))
        .map_or(-1, |row| row.get("mailToolsEnabled").bool_tristate())
}

/// ECMAScript trim and UTF-16 length, matching the server including supplementary characters. An address must be a
/// single `local@domain.tld` with no inner whitespace. `None` when invalid.
fn filter_text(text: &str, address: bool) -> Option<String> {
    let (mut start, mut end) = (None, 0usize);
    let (mut units, mut end_units) = (0usize, 0usize);
    let (mut whitespace, mut internal_space) = (false, false);
    for (offset, c) in text.char_indices() {
        let space = js_space(c);
        if start.is_none() && !space {
            start = Some(offset);
        }
        if start.is_none() {
            continue;
        }
        units += c.len_utf16();
        if !space {
            end = offset + c.len_utf8();
            end_units = units;
            if whitespace {
                internal_space = true;
            }
        } else {
            whitespace = true;
        }
    }
    if end_units > 320 || (address && internal_space) {
        return None;
    }
    let out = start.map_or("", |s| &text[s..end]);
    if !address || out.is_empty() {
        return Some(out.to_string());
    }
    let b = out.as_bytes();
    let at = b.iter().position(|&c| c == b'@')?;
    // A dot at least two bytes after the '@' that is not the last byte.
    let dot = b.iter().enumerate().skip(at + 2).any(|(i, &c)| c == b'.' && i + 1 < b.len());
    (at > 0 && !b[at + 1..].contains(&b'@') && dot).then(|| out.to_string())
}
