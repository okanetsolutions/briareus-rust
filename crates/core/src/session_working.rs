//! Port of core/session_working.c: the working line under an active conversation.

use crate::json::Json;
use crate::models::{Session, Transcript};

/// Strings borrowed from a `backgroundTasks` entry; a nonempty name is required.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BackgroundTask<'a> {
    pub name: &'a str,
    pub summary: Option<&'a str>,
}

pub fn background_task_parse(value: &Json) -> Option<BackgroundTask<'_>> {
    Some(BackgroundTask { name: value.get("name").str_nonempty()?, summary: value.get("summary").str_nonempty() })
}

/// True after the latest turn's result, past server logs, until user/agent activity or a status boundary.
pub fn transcript_answered(transcript: &Transcript) -> bool {
    for e in transcript.events.iter().rev() {
        match e.kind() {
            Some("result") => return true,
            Some("user" | "text" | "ask" | "tool" | "tool_error" | "status") => return false,
            _ => {}
        }
    }
    false
}

/// The working-line text, or `None` for inactive sessions or a question awaiting an answer. `verb` is the
/// presentation's current animated verb; background tasks remain in `Session::raw`.
pub fn session_working_text(session: &Session, transcript: &Transcript, verb: &str) -> Option<String> {
    if !session.is_active() || session.raw.get("awaitingAnswer").bool_is(true) {
        return None;
    }
    match session.status() {
        "queued" => return Some("Queued\u{2026}".into()),
        "preparing" | "starting" => return Some("Starting up\u{2026}".into()),
        _ => {}
    }
    let tasks = session.raw.get("backgroundTasks");
    if tasks.is_array() && transcript_answered(transcript) {
        let parsed: Vec<BackgroundTask> = tasks.items().iter().filter_map(background_task_parse).collect();
        if parsed.len() > 1 {
            return Some(format!("Waiting on {} background tasks\u{2026}", parsed.len()));
        }
        if let Some(first) = parsed.first() {
            return Some(match first.summary {
                Some(summary) => format!("Waiting on {}: {summary}\u{2026}", first.name),
                None => format!("Waiting on {}\u{2026}", first.name),
            });
        }
    }
    Some(format!("{verb}\u{2026}"))
}
