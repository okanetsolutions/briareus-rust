//! Port of core/provider_status.c: whether a provider login took effect.

use crate::json::Json;

/// Whether `status` identifies a new login relative to the pre-login `from_auth`. Read timestamps (`checkedAt`) alone
/// cannot confirm a login; a same-account re-login may remain undetectable.
pub fn provider_login_landed(from_auth: &Json, status: &Json) -> bool {
    let auth = status.get("auth");
    if !auth.get("loggedIn").bool_is(true) {
        return false;
    }
    if !from_auth.get("loggedIn").bool_is(true) {
        return true;
    }
    let (mut was, mut now) = (from_auth.clone(), auth.clone());
    was.remove("checkedAt");
    now.remove("checkedAt");
    was != now
}
