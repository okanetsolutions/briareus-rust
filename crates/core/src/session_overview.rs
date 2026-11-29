//! Port of core/session_overview.c: status decisions shared by the sidebar, overview and transcript readers.

use crate::json::Json;
use crate::models::{Event, Session, Transcript, board_date_parse};
use std::cmp::Ordering;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionState {
    Waiting,
    Working,
    Ready,
    Failed,
    Closed,
}

pub fn session_state(s: &Session) -> SessionState {
    if s.status() == "idle" {
        return if s.raw.get("awaitingAnswer").bool_is(true) { SessionState::Waiting } else { SessionState::Ready };
    }
    if s.is_active() {
        return SessionState::Working;
    }
    if s.status() == "failed" { SessionState::Failed } else { SessionState::Closed }
}

pub fn session_needs_you(s: &Session) -> bool {
    session_state(s) == SessionState::Waiting
}

pub fn session_state_label(state: SessionState) -> &'static str {
    match state {
        SessionState::Waiting => "Needs your answer",
        SessionState::Working => "Working",
        SessionState::Ready => "Ready",
        SessionState::Failed => "Failed",
        SessionState::Closed => "Closed",
    }
}

/// Indices into the input sessions; stable for equal wait times/titles.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SessionOverview {
    pub waiting: Vec<usize>,
    pub working: Vec<usize>,
    pub ready: usize,
}

fn waiting_since(s: &Session) -> i64 {
    let date = |key: &str| s.raw.get(key).str().and_then(board_date_parse);
    date("endedAt").or_else(|| date("createdAt")).unwrap_or(0)
}

/// `_stricmp`: bytes compared after ASCII lowercasing.
pub(crate) fn stricmp(a: &str, b: &str) -> Ordering {
    a.bytes().map(|c| c.to_ascii_lowercase()).cmp(b.bytes().map(|c| c.to_ascii_lowercase()))
}

/// Inserts `i` into `list` after every entry not greater than it, as the C insertion sort did.
fn insert_sorted(list: &mut Vec<usize>, i: usize, greater: impl Fn(usize, usize) -> bool) {
    let mut at = list.len();
    while at > 0 && greater(list[at - 1], i) {
        at -= 1;
    }
    list.insert(at, i);
}

/// Top-level sessions that wait on you (oldest first), that work (by title) and how many are ready.
pub fn session_overview(sessions: &[Session]) -> SessionOverview {
    let mut o = SessionOverview::default();
    for (i, s) in sessions.iter().enumerate() {
        if s.raw.get("parentId").str_nonempty().is_some() {
            continue;
        }
        match session_state(s) {
            SessionState::Waiting => {
                insert_sorted(&mut o.waiting, i, |a, b| waiting_since(&sessions[a]) > waiting_since(&sessions[b]))
            }
            SessionState::Working => insert_sorted(&mut o.working, i, |a, b| {
                stricmp(sessions[a].display_title(), sessions[b].display_title()) == Ordering::Greater
            }),
            SessionState::Ready => o.ready += 1,
            _ => {}
        }
    }
    o
}

/// The last unanswered ask; a later user event answers it, including an empty message.
pub fn transcript_pending_question(t: &Transcript) -> Option<&Event> {
    for e in t.events.iter().rev() {
        match e.kind() {
            Some("user") => return None,
            Some("ask") => return Some(e),
            _ => {}
        }
    }
    None
}

/// The identity of the turn that asked. Changes invalidate a question read in flight.
pub fn session_question_identity(s: &Session) -> Json {
    let mut identity = Json::object();
    for key in ["id", "repo", "status", "awaitingAnswer", "endedAt", "createdAt"] {
        identity.set(key, s.raw.get(key).clone());
    }
    identity
}
