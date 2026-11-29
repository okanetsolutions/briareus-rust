//! Port of app/screen_status_internal.h: the Status family's shared state, its action numbers, and the helpers its
//! parts share (the connection check, the clock, the saved-response cache).

use super::review_cards::ApprovalForm;
use crate::common::Poller;
use crate::screens::{ScreenKind, ScreenRef, placeholder};
use crate::store::{self, Slot, with_store};
use briareus_core::api::ApiClient;
use briareus_core::json::Json;
use briareus_core::models::{Project, Session, Transcript};
use briareus_core::pull_attention::PullAttention;
use briareus_core::review_outcome::ReviewOutcome;
use briareus_core::session_overview::SessionOverview;
use std::sync::Arc;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::System::SystemInformation::GetTickCount64;

// Timers.
pub(crate) const STATUS_POLL: usize = 1;
pub(crate) const STATUS_ATTENTION_POLL: usize = 2;
// Actions.
pub(crate) const STATUS_OPEN: i32 = 1400;
pub(crate) const STATUS_OPTION: i32 = 1401;
pub(crate) const STATUS_SEND: i32 = 1402;
pub(crate) const STATUS_RESOLVE: i32 = 1403;
pub(crate) const STATUS_SERVER: i32 = 1404;
pub(crate) const STATUS_CI: i32 = 1405;
pub(crate) const STATUS_PULL: i32 = 1406;
pub(crate) const STATUS_SECURITY: i32 = 1407;
/// Each pull request waiting on an approval takes `APPROVAL_ACTIONS` from here, in the order they are listed.
pub(crate) const STATUS_APPROVALS_BASE: i32 = 1500;

/// A session that needs its person or works (C `StatusCard`). Cards are never removed before the screen goes, so
/// their index names them.
#[derive(Default)]
pub struct StatusCard {
    pub session: Session,
    pub identity: Option<Json>,
    pub answered_question: Option<Json>,
    /// Retained until the entire append succeeds.
    pub unsaved_events: Option<Json>,
    pub transcript: Transcript,
    pub present: bool,
    pub confirmed: bool,
    pub answered: bool,
    pub laid: bool,
    pub draft: Option<String>,
    pub error: Option<String>,
    pub read_error: Option<String>,
    pub label: Option<HWND>,
    pub edit: Option<HWND>,
    /// The rendered Send action, invalidated with the document.
    pub reply_action: isize,
    pub label_rect: RECT,
    pub rect: RECT,
}

/// What a laid-out action argument names (C `StatusAction`): a card, and an option of its ask (-1 for none).
#[derive(Clone, Copy, Debug, Default)]
pub struct StatusAction {
    pub card: usize,
    pub option: i32,
}

/// A pull request waiting on a person's approval (a `review-approval` attention item), approved in place: its review
/// outcome from its own `code_reviews` read and the approvals card, whose write it owns. Kept while that write is under
/// way, even once attention no longer lists it (C `StatusApproval`). `id` names it to its completions.
pub struct StatusApproval {
    pub id: u64,
    pub repo: String,
    pub summary: Option<String>,
    pub number: i32,
    pub outcome_state: Option<Json>,
    pub outcome: Option<ReviewOutcome>,
    pub error: Option<String>,
    pub read: bool,
    pub stale: bool,
    pub listed: bool,
    pub req: Slot,
    pub form: ApprovalForm,
}

/// The Status page (C `StatusScreen`).
#[derive(Default)]
pub struct StatusScreen {
    /// The retained connection identity, never reused for another server or token.
    pub(crate) client: Option<Arc<ApiClient>>,
    pub projects: Vec<Project>,
    pub sessions: Vec<Session>,
    pub missing: usize,
    pub overview: SessionOverview,
    pub cards: Vec<StatusCard>,
    pub next_question: usize,
    pub reading_card: usize,
    pub sending_card: usize,
    pub actions: Vec<StatusAction>,
    pub action_first: isize,
    pub action_next: isize,
    pub projects_read: Slot,
    pub sessions_read: Slot,
    pub question_read: Slot,
    pub check_read: Slot,
    pub write: Slot,
    pub attention_read: Slot,
    /// Pull requests waiting on a person (`attention`); `pulls_generation` changes whenever the list is replaced, so a
    /// click laid out before names the list it was laid out for.
    pub pulls: Vec<PullAttention>,
    /// Off-list write results, retained until explicit refresh or destruction.
    pub approval_notice: Option<String>,
    pub attention_error: Option<String>,
    pub pulls_generation: u32,
    pub attention_loaded: bool,
    /// Monotonic milliseconds; cancellation clears the send time.
    pub attention_at: f64,
    pub attention_retry_until: f64,
    /// `None` uses GetTickCount64; tests advance deadlines without sleeping.
    pub clock: Option<fn() -> u64>,
    pub approvals: Vec<StatusApproval>,
    pub(crate) next_approval_id: u64,
    pub send_question: Option<Json>,
    pub send_identity: Option<Json>,
    pub send_text: Option<String>,
    pub error: Option<String>,
    /// Independent completions must not overwrite each other's Retry-After.
    pub poller: Poller,
    pub attention_poller: Poller,
    pub loaded: bool,
    pub shown: bool,
}

/// GetTickCount64, the clock the store's Status deadlines are kept in.
pub(crate) fn tick() -> f64 {
    // SAFETY: a plain system query.
    unsafe { GetTickCount64() as f64 }
}

impl StatusScreen {
    /// C `status_current`: the store still has the connection this screen was opened on.
    pub fn current(&self) -> bool {
        with_store(|st| match (&self.client, &st.client) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }) && store::connected()
    }
}

// MARK: - The saved-response cache
// TODO(wire): core::cache. These wrap `Store::cache` so the switch to `briareus_core::cache::DiskCache` (whose `store`
// and `append` take the value first) changes only this block.

pub(crate) fn cache_value(key: &str) -> Option<Json> {
    with_store(|s| s.cache.clone())?.value(key)
}
pub(crate) fn cache_store(value: &Json, key: &str) {
    if let Some(cache) = with_store(|s| s.cache.clone()) {
        cache.store(key, value);
    }
}
pub(crate) fn cache_lines(key: &str) -> Json {
    with_store(|s| s.cache.clone()).map_or_else(Json::array, |c| c.lines(key))
}
pub(crate) fn cache_append(values: &Json, key: &str) -> bool {
    with_store(|s| s.cache.clone()).is_some_and(|c| c.append(key, values))
}

// MARK: - Screens of other families

/// C `conversation_screen_new(session)`. TODO(wave3): screens::conversation (the convo agent's port takes the
/// session); until then a placeholder with the conversation's id.
pub(crate) fn conversation_screen_new(session: &Session) -> ScreenRef {
    placeholder(ScreenKind::Conversation, Some(&format!("conversation:{}", session.id())))
}

/// C `pull_code_reviews_screen_new(project, number)`: the pull request on its Code reviews tab. TODO(wave3):
/// screens::pulls (the pulls agent's port); until then a placeholder with the pull request's id.
pub(crate) fn pull_code_reviews_screen_new(project: &Project, number: i32) -> ScreenRef {
    placeholder(ScreenKind::Pulls, Some(&format!("pull:{}#{}", project.repo, number)))
}

/// C `security_supported` (screen_security.c). TODO(wave3): screens::security owns it once ported.
pub(crate) fn security_supported() -> bool {
    store::supports("projects") && store::supports("pulls") && store::supports("code_review_rounds")
}
