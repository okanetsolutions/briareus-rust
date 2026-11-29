//! Port of app/screen_webhook_internal.h: the form's state, shared by the screen (`mod.rs`) and its view (`view.rs`).
//!
//! A session's ⚡ Webhook, as the dashboard's dialog: whether an outside system may post to wake the session, the caps
//! the turns it starts run under, the second webhook that takes the operator's own instructions, and the URLs and keys
//! a sender needs, with Rotate key to end the old ones. An admin token's, read and written through
//! /sessions/{id}/webhook.

use crate::store::Slot;
use briareus_core::json::Json;
use briareus_core::models::Session;
use briareus_core::webhook::{WEBHOOK_FIELD_COUNT, WebhookField};
use std::cell::Cell;
use std::rc::Rc;
use windows::Win32::Foundation::{HWND, RECT};

pub(crate) const F_PER_HOUR: usize = WebhookField::PerHour as usize;
pub(crate) const F_MAX_TURNS: usize = WebhookField::MaxTurns as usize;
pub(crate) const F_COUNT: usize = WEBHOOK_FIELD_COUNT;

pub(crate) const T_ARMED: usize = 0;
pub(crate) const T_INSTRUCTIONS: usize = 1;
pub(crate) const T_SSH: usize = 2;
pub(crate) const T_COUNT: usize = 3;

pub(crate) const TOGGLE_KEYS: [&str; T_COUNT] = ["armed", "instructions", "sshUnattended"];

pub(crate) const ACT_SAVE: i32 = 1200;
pub(crate) const ACT_ROTATE: i32 = 1201;
pub(crate) const ACT_TOGGLE: i32 = 1202;
pub(crate) const ACT_FOCUS: i32 = 1203;
pub(crate) const ACT_COPY: i32 = 1204;
pub(crate) const ACT_SHOW: i32 = 1205;
pub(crate) const ACT_RETRY: i32 = 1206;

pub(crate) const ID_FIELD: i32 = 2400;

pub(crate) const TAG_READ: i32 = 1;
pub(crate) const TAG_WRITE: i32 = 2;

// What ACT_COPY and ACT_SHOW are about.
pub(crate) const V_URL: usize = 0;
pub(crate) const V_KEY: usize = 1;
pub(crate) const V_INSTRUCTIONS_URL: usize = 2;
pub(crate) const V_INSTRUCTIONS_KEY: usize = 3;

pub(crate) const EN_SETFOCUS: i32 = 0x0100;
pub(crate) const EN_KILLFOCUS: i32 = 0x0200;
pub(crate) const EN_CHANGE: i32 = 0x0300;

/// C `WebhookForm`. The C's `modal`/`retired` pair is the screen handle's deferred destroy here: a screen is never
/// freed or re-entered while its leave confirmation runs.
#[derive(Default)]
pub(crate) struct WebhookForm {
    pub(crate) session: Session,
    /// The server's last answer, a Webhook.
    pub(crate) hook: Option<Json>,
    pub(crate) toggles: [bool; T_COUNT],
    pub(crate) shown_keys: [bool; 4],
    pub(crate) loading: bool,
    pub(crate) busy: bool,
    pub(crate) dirty: bool,
    pub(crate) filling: bool,
    pub(crate) shown: bool,
    /// The read failed.
    pub(crate) error: Option<String>,
    pub(crate) message: Option<String>,
    pub(crate) message_ok: bool,
    pub(crate) req_read: Slot,
    pub(crate) req_write: Slot,
    pub(crate) edits: [Option<HWND>; F_COUNT],
    pub(crate) rects: [RECT; F_COUNT],
    pub(crate) laid: [bool; F_COUNT],
    /// The field with the focus (-1 for none), shared with the boxes' painters.
    pub(crate) focused: Rc<Cell<i32>>,
}

impl WebhookForm {
    /// C `screen_webhook_hook_str`: a nonempty string of the last answer.
    pub(crate) fn hook_str(&self, key: &str) -> Option<&str> {
        self.hook.as_ref().and_then(|h| h.get(key).str_nonempty())
    }
    /// C `screen_webhook_hook_armed`.
    pub(crate) fn hook_armed(&self) -> bool {
        self.hook.as_ref().is_some_and(|h| h.get("armed").bool_is(true))
    }
}
