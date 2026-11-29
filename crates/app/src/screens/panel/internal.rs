//! Port of app/screen_panel_internal.h: the dashboard's `#pr-panel`, the column on the right of a conversation with
//! its pull request, commits and reviews, and under them the session's context usage.

use crate::common::Poller;
use crate::screens::{ScreenKind, ScreenRef, placeholder};
use crate::store::{Slot, with_store};
use briareus_core::json::Json;
use briareus_core::models::{Project, Session};

pub(crate) const ACT_OPEN_PR: i32 = 1000;
pub(crate) const ACT_VIEW_PR: i32 = 1001;
pub(crate) const ACT_COMMITS: i32 = 1002;
pub(crate) const ACT_COMMIT_URL: i32 = 1003;
pub(crate) const ACT_AUTO_COMPACT: i32 = 1004;
pub(crate) const ACT_INSTRUCTIONS: i32 = 1005;
pub(crate) const ACT_COMPACT: i32 = 1006;
pub(crate) const ACT_CLEAR: i32 = 1007;

pub(crate) const TIMER_POLL: usize = 1;

pub(crate) const TAG_PULL: i32 = 1;

/// C `PanelScreen`.
pub struct PanelScreen {
    pub(crate) session: Session,
    pub(crate) project: Project,
    /// 0 until the session has a pull request.
    pub(crate) number: i32,
    pub(crate) pr: Json,
    pub(crate) error: Option<String>,
    pub(crate) req_pull: Slot,
    pub(crate) poller: Poller,
    pub(crate) commits_open: bool,
}

/// The saved response under `key` (C `cache_value(g_store.cache, key)`).
pub(crate) fn cache_value(key: &str) -> Option<Json> {
    with_store(|s| s.cache.clone())?.value(key)
}

/// Saves `value` under `key` (C `cache_store(g_store.cache, value, key)`).
pub(crate) fn cache_store(key: &str, value: &Json) {
    if let Some(cache) = with_store(|s| s.cache.clone()) {
        cache.store(value, key);
    }
}

/// A pull request's detail page (C `pull_detail_screen_new(project, number, NULL, NULL)`).
/// TODO(wave3): screens::pulls (pull_detail_screen_new); a placeholder with the detail's id until then.
pub(crate) fn pull_detail_screen_new(project: &Project, number: i32) -> ScreenRef {
    placeholder(ScreenKind::Pulls, Some(&format!("pull:{}#{number}", project.repo)))
}

/// Runs a session operation through the conversation on screen (C `conversation_session_op`).
/// TODO(wave3): screens::conversation (conversation_session_op); nothing happens until then.
pub(crate) fn conversation_session_op(session_id: &str, operation: &str, extra: Option<Json>) {
    let _ = (session_id, operation, extra);
}
