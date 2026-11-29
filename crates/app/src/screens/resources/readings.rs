//! Port of app/resources_readings.c: which call each channel reads, and how an answer replaces its figures.

use super::internal::{ResourceKind, Reading};
use crate::session_cache;
use crate::store::with_store;
use briareus_core::json::Json;
use briareus_core::models::projects_parse;
use briareus_core::server_stats::{open_stats_parse, server_stats_parse};
use briareus_core::stats::session_stats_parse;

/// C `resources_operation`.
pub(crate) fn operation(kind: ResourceKind) -> &'static str {
    match kind {
        ResourceKind::Server => "server_stats",
        ResourceKind::List => "sessions_stats",
        ResourceKind::Session => "session_stats",
    }
}

/// C `resources_adopt`: false (figures kept) for an answer that does not parse.
pub(crate) fn adopt(s: &mut Reading, answer: &Json) -> bool {
    match s.kind {
        ResourceKind::Server => {
            let Some(next) = server_stats_parse(answer) else { return false };
            s.reading.host = next.host;
            s.server = next;
            true
        }
        ResourceKind::List => {
            let cache = with_store(|st| st.cache.clone());
            let saved = cache.and_then(|c| c.value("projects"));
            let projects = saved.as_ref().and_then(projects_parse).unwrap_or_default();
            let (known, _missing) = session_cache::read(&projects);
            let Some(next) = open_stats_parse(answer, &known) else { return false };
            if let Some(count) = &s.dashboard_actions {
                count.set(0);
            }
            s.reading.host = next.host;
            s.sessions = next;
            true
        }
        ResourceKind::Session => {
            let Some(next) = session_stats_parse(answer, s.session.id()) else { return false };
            s.reading = next;
            true
        }
    }
}
