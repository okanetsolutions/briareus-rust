//! Port of core/sleep_inbox.c: the sleep wall's worker-side bounded backlog of stream events, with no synchronization
//! of its own. A dropped session is repaired by /sessions.

use crate::json::Json;
use crate::sleep::{SLEEP_BACKLOG, raw_session_priority};
use std::cmp::Ordering;

/// Events kept as `{"type": ..., "data": ...}` packets, oldest first.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SleepInbox {
    pub events: Vec<Json>,
    /// Something was dropped: the wall must read /sessions again.
    pub reconcile: bool,
}

impl SleepInbox {
    pub fn new() -> SleepInbox {
        SleepInbox::default()
    }

    /// How many events it holds.
    pub fn count(&self) -> usize {
        self.events.len()
    }

    /// Takes `data`. False means the ordered live/deletion backlog overflowed; session overflow never closes a stream
    /// (`sleep_inbox_push`).
    pub fn push(&mut self, kind: &str, data: Json) -> bool {
        let session = kind == "session";
        if !session && kind != "transcript" && kind != "session.deleted" {
            return true;
        }
        if self.events.len() == SLEEP_BACKLOG {
            let mut at: Option<usize> = None;
            let mut same = false;
            for (i, e) in self.events.iter().enumerate() {
                if e.get("type").str() != Some("session") {
                    continue;
                }
                let candidate = e.get("data");
                if session && candidate.get("id").str() == data.get("id").str() {
                    same = true;
                }
                match at {
                    None => at = Some(i),
                    Some(worst) => {
                        if raw_session_priority(candidate, self.events[worst].get("data")) == Ordering::Less {
                            at = Some(i);
                        }
                    }
                }
            }
            self.reconcile = true;
            let Some(at) = at else { return session };
            if session && !same && raw_session_priority(&data, self.events[at].get("data")) == Ordering::Less {
                return true;
            }
            // Preserve active/recent metadata even when the server sends its newest sessions first.
            self.events.remove(at);
        }
        let mut packet = Json::object();
        packet.set_str("type", Some(kind));
        packet.set("data", data);
        self.events.push(packet);
        true
    }

    /// The owned FIFO batch as an array, and whether a reconcile is due; resets the backlog (`sleep_inbox_take`).
    pub fn take(&mut self) -> (Json, bool) {
        let taken = std::mem::take(self);
        (Json::Array(taken.events), taken.reconcile)
    }

    /// Drops everything (`sleep_inbox_free`).
    pub fn clear(&mut self) {
        *self = SleepInbox::default();
    }
}
