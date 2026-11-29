//! Port of app/screen_mail.c, screen_mail_view.c and screen_mail_sync.c (with screen_mail_internal.h and
//! mail_settings.h): the global mailbox settings. The read-only inbox is `screens::mail_inbox`, the session's mail wake
//! rules `screens::mail_wake`.

use super::{ScreenKind, ScreenRef, placeholder};
use crate::store::{self, Request, RequestHandle, RequestOptions, with_store};
use briareus_core::api::ApiClient;
use briareus_core::json::Json;
use briareus_core::models::permission_rank;
use std::sync::Arc;

pub const KIND: ScreenKind = ScreenKind::Mail;

/// Global mail navigation, gated by the deployed catalog and an Admin token (C `mail_settings_offered`).
pub fn mail_settings_offered() -> bool {
    with_store(|s| s.has_device && permission_rank(Some(&s.device.permission)) == 2) && store::supports("settings_mail_accounts")
}

/// Whether a result may still be consumed: the screen is shown, the request went out on the current client and mail
/// settings are still offered (C `mail_settings_result_current`). Cancelled requests are never delivered in Rust.
pub fn mail_settings_result_current(shown: bool, client: Option<&Arc<ApiClient>>) -> bool {
    let Some(client) = client else { return false };
    shown && with_store(|s| s.client.as_ref().is_some_and(|c| Arc::ptr_eq(c, client))) && mail_settings_offered()
}

/// The account status poll's delay after `failures` failed reads, honouring a longer Retry-After
/// (C `mail_settings_retry_ms`).
pub fn mail_settings_retry_ms(failures: i32, retry_after: f64) -> i32 {
    let mut delay: i32 = 10000;
    let mut i = 1;
    while i < failures && delay < 60000 {
        delay = if delay > 30000 { 60000 } else { delay * 2 };
        i += 1;
    }
    if retry_after.is_finite() && retry_after > f64::from(delay) / 1000.0 {
        delay = if retry_after >= f64::from(i32::MAX) / 1000.0 { i32::MAX } else { (retry_after * 1000.0).ceil() as i32 };
    }
    delay
}

/// `store::call_with`, whose completion also gets the client the request went out on (C `r->client`), so the mail
/// screens can tell a result of the current connection from a stale one.
pub(crate) fn call_tracked(
    operation: &str,
    args: Json,
    timeout_ms: i32,
    options: RequestOptions,
    done: impl FnOnce(Request, Option<Arc<ApiClient>>) + 'static,
) -> RequestHandle {
    let client = with_store(|s| s.client.clone());
    store::call_with(operation, args, timeout_ms, options, move |req| done(req, client))
}

/// The settings screen for every mailbox (C `mail_settings_screen_new`).
pub fn mail_settings_screen_new() -> ScreenRef {
    mail_settings_screen_open(0)
}

/// One mailbox from the Settings menu; `account_id` is the server's id (C `mail_settings_screen_open`).
pub fn mail_settings_screen_open(account_id: i32) -> ScreenRef {
    // TODO(mail): the port of open_mail_settings replaces this placeholder.
    let id = if account_id > 0 { format!("mail-settings:{account_id}") } else { "mail-settings".to_string() };
    placeholder(KIND, Some(&id))
}

/// The placeholder registry's constructor.
pub fn new() -> ScreenRef {
    mail_settings_screen_new()
}
