//! Port of app/screen_mail_wake_internal.h: the mail wake editor's state, shared by its parts.

use crate::store::{Slot, with_store};
use briareus_core::api::ApiClient;
use briareus_core::json::Json;
use briareus_core::mail::MailAccounts;
use briareus_core::mail_wake::{MAIL_WAKE_CAPS, MAIL_WAKE_FILTERS, MAIL_WAKE_LIMIT, MailWake};
use briareus_core::models::Session;
use std::sync::Arc;
use windows::Win32::Foundation::{HWND, RECT};

// The routes, each with its own request, error, freshness and shared cooldown entry.
pub(crate) const MW_READ: usize = 0;
pub(crate) const MW_ACCOUNTS: usize = 1;
pub(crate) const MW_PROJECTS: usize = 2;
pub(crate) const MW_WRITE: usize = 3;
pub(crate) const MW_ROUTES: usize = 4;

// Actions.
pub(crate) const MW_SAVE: i32 = 2700;
pub(crate) const MW_RETRY: i32 = 2701;
pub(crate) const MW_ADD: i32 = 2702;
pub(crate) const MW_REMOVE: i32 = 2703;
pub(crate) const MW_TOGGLE: i32 = 2704;
pub(crate) const MW_PICK: i32 = 2705;
pub(crate) const MW_SELECT: i32 = 2706;
pub(crate) const MW_FOCUS: i32 = 2707;
pub(crate) const MW_DISCARD: i32 = 2708;
pub(crate) const MW_RECONCILE: i32 = 2709;

/// The Edit fields: the caps, then each rule's filters.
pub(crate) const MW_FIELDS: usize = MAIL_WAKE_CAPS + MAIL_WAKE_LIMIT * MAIL_WAKE_FILTERS;
/// The first field's control id.
pub(crate) const MW_FIELD_ID: i32 = 2800;

/// The calls of the routes (C `mail_wake_operations`).
pub(crate) const MAIL_WAKE_OPERATIONS: [&str; MW_ROUTES] =
    ["session_mail_wake", "settings_mail_accounts", "settings_projects", "set_session_mail_wake"];

/// C `MailWakeScreen`. The C's `retired` is the screen's `ScreenRef::is_live()`: a destroy asked for inside the
/// confirmation is deferred until the callback that opened it returns.
pub(crate) struct MailWakeScreen {
    pub(crate) session: Session,
    /// The client the screen opened on; `None` matches only a store without one.
    pub(crate) client: Option<Arc<ApiClient>>,
    pub(crate) device: Json,
    /// The last record read or saved (C `record`, NULL before).
    pub(crate) record: Option<Json>,
    pub(crate) draft: MailWake,
    pub(crate) accounts: MailAccounts,
    pub(crate) requests: [Slot; MW_ROUTES],
    /// Each route's key in `Store::mail_wake_state`.
    pub(crate) keys: [String; MW_ROUTES],
    pub(crate) errors: [Option<String>; MW_ROUTES],
    pub(crate) notice: Option<String>,
    pub(crate) fresh: [bool; MW_ROUTES],
    pub(crate) shown: bool,
    pub(crate) modal: bool,
    pub(crate) filling: bool,
    pub(crate) generation: i32,
    /// `mail_wake_tools`: -1 unknown, 0 off, 1 on.
    pub(crate) tools: i32,
    /// The rule whose mailbox list is open, or -1.
    pub(crate) picker: i32,
    pub(crate) read_epoch: f64,
    pub(crate) draft_epoch: f64,
    pub(crate) edits: [Option<HWND>; MW_FIELDS],
    /// Content coordinates from the last layout.
    pub(crate) rects: [RECT; MW_FIELDS],
    pub(crate) laid: [bool; MW_FIELDS],
    pub(crate) clipped: [bool; MW_FIELDS],
}

/// Whether two client slots are the same client (C pointer equality, NULL included).
pub(crate) fn same_client(a: &Option<Arc<ApiClient>>, b: &Option<Arc<ApiClient>>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => Arc::ptr_eq(a, b),
        (None, None) => true,
        _ => false,
    }
}

/// C `time(NULL)`.
pub(crate) fn now() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs()) as f64
}

/// A copy of a route's shared entry (null when there is none).
pub(crate) fn state_entry(key: &str) -> Json {
    with_store(|s| s.mail_wake_state.get(key).clone())
}

/// Changes a route's shared entry, creating it (C `entry`).
pub(crate) fn with_entry(key: &str, f: impl FnOnce(&mut Json)) {
    with_store(|s| {
        if !s.mail_wake_state.is_object() {
            s.mail_wake_state = Json::object();
        }
        if !s.mail_wake_state.get(key).is_object() {
            s.mail_wake_state.set(key, Json::object());
        }
        if let Some(e) = s.mail_wake_state.get_mut(key) {
            f(e);
        }
    });
}

/// Changes a route's shared entry only when it exists (C `json_set_*` on `mail_wake_entry`, a no-op on NULL).
pub(crate) fn with_existing_entry(key: &str, f: impl FnOnce(&mut Json)) {
    with_store(|s| {
        if let Some(e) = s.mail_wake_state.get_mut(key).filter(|e| e.is_object()) {
            f(e);
        }
    });
}
