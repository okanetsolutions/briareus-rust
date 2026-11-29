//! Port of core/webhook.c: a session webhook's switches and delivery caps.

use crate::json::Json;
use crate::strutil;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WebhookField {
    PerHour = 0,
    MaxTurns = 1,
}

pub const WEBHOOK_FIELD_COUNT: usize = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WebhookFieldDef {
    pub key: &'static str,
    pub label: &'static str,
    pub hint: &'static str,
    pub min: i64,
    pub max: i64,
    pub fallback: i32,
}

pub const WEBHOOK_FIELDS: [WebhookFieldDef; WEBHOOK_FIELD_COUNT] = [
    WebhookFieldDef {
        key: "perHour",
        label: "Deliveries an hour",
        hint: "Past it a sender is answered 429 with Retry-After. From 1 to 600.",
        min: 1,
        max: 600,
        fallback: 30,
    },
    WebhookFieldDef {
        key: "maxTurns",
        label: "Turns in a row",
        hint: "Turns deliveries may start with no word from you; past it the webhook pauses until you say anything here (or save this form). From 0 to 1000; 0 means no limit.",
        min: 0,
        max: 1000,
        fallback: 10,
    },
];

impl WebhookField {
    pub const ALL: [WebhookField; WEBHOOK_FIELD_COUNT] = [WebhookField::PerHour, WebhookField::MaxTurns];
    pub fn def(self) -> &'static WebhookFieldDef {
        &WEBHOOK_FIELDS[self as usize]
    }
}

/// Text for a record's cap, using the server default only when it lacks an integer.
pub fn webhook_field_text(hook: &Json, field: WebhookField) -> String {
    let def = field.def();
    hook.get(def.key).int_or(def.fallback).to_string()
}

/// C's `strtol` over the whole (already trimmed) text: an optional sign and decimal digits, nothing else.
// TODO(dedupe): mail_wake
fn whole_number(text: &str) -> Option<i64> {
    let digits = text.strip_prefix(['+', '-']).unwrap_or(text);
    if digits.is_empty() || !digits.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    text.strip_prefix('+').unwrap_or(text).parse().ok()
}

/// The PUT body, or the first invalid field. An explicit zero is unlimited turns. `None` caps read as empty.
pub fn webhook_save(
    armed: bool,
    instructions: bool,
    ssh_unattended: bool,
    caps: [Option<&str>; WEBHOOK_FIELD_COUNT],
) -> Result<Json, WebhookField> {
    let mut body = Json::object();
    body.set_bool("armed", armed);
    body.set_bool("instructions", instructions);
    body.set_bool("sshUnattended", ssh_unattended);
    for field in WebhookField::ALL {
        let def = field.def();
        let text = strutil::trim(caps[field as usize].unwrap_or(""));
        let n = whole_number(text).filter(|n| (def.min..=def.max).contains(n)).ok_or(field)?;
        body.set_num(def.key, n as f64);
    }
    Ok(body)
}
