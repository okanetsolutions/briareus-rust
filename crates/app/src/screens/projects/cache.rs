//! Port of app/screen_projects_cache.c: taking a conversation out of the saved lists.

use super::internal::{cache_remove, cache_store, cache_value};
use briareus_core::json::Json;
use briareus_core::models::sessions_parse;

fn forget_from_list(key: &str, id: &str) {
    let Some(items) = cache_value(key).as_ref().and_then(sessions_parse) else { return };
    let list = Json::Array(items.into_iter().filter(|s| s.id() != id).map(|s| s.raw).collect());
    cache_store(&list, key);
}

/// Takes the conversation `id` out of the saved list of `repo` and drops its saved transcript
/// (C `screen_projects_forget_cached_session`).
pub fn forget_cached_session(repo: Option<&str>, id: &str) {
    if let Some(repo) = repo.filter(|r| !r.is_empty()) {
        forget_from_list(&format!("sessions:{repo}"), id);
    }
    cache_remove(&format!("transcript:{id}"));
}
