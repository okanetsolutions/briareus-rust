//! Port of app/session_cache.c and app/session_cache.h: the saved session lists of the accessible projects, in the
//! connection's response cache, and the waiting count Status shows.
//!
//! Each project's sessions are kept under `sessions:<repo>`. A snapshot contains only sessions belonging to the
//! supplied accessible projects; missing project lists are counted so partial snapshots stay explicit.

use crate::store::with_store;
use briareus_core::json::Json;
use briareus_core::models::{Project, Session, sessions_parse};

fn key(project: &Project) -> String {
    format!("sessions:{}", project.repo)
}

/// The saved sessions of `projects`, and how many of the projects have no readable saved list.
pub fn read(projects: &[Project]) -> (Vec<Session>, usize) {
    let cache = with_store(|s| s.cache.clone());
    let mut all = Vec::new();
    let mut missing = 0;
    for project in projects {
        let items = cache.as_ref().and_then(|c| c.value(&key(project))).and_then(|saved| sessions_parse(&saved));
        let Some(items) = items else {
            missing += 1;
            continue;
        };
        all.extend(items.into_iter().filter(|s| s.repo() == Some(project.repo.as_str())));
    }
    (all, missing)
}

/// Saves each project's share of `sessions` (an empty list for a project without any).
pub fn save(projects: &[Project], sessions: &[Session]) {
    let Some(cache) = with_store(|s| s.cache.clone()) else { return };
    for project in projects {
        let list: Vec<Json> =
            sessions.iter().filter(|s| s.repo() == Some(project.repo.as_str())).map(|s| s.raw.clone()).collect();
        cache.store(&key(project), &Json::Array(list));
    }
}

/// How many saved sessions of `projects` wait on their person, as Status counts them.
pub fn status_waiting(projects: &[Project]) -> usize {
    let (items, _) = read(projects);
    items.iter().filter(|s| needs_you(s)).count()
}

/// `session_overview(..).waiting_count`'s test for one session: a top-level session idle on a question.
/// TODO(wire): core::session_overview (`session_overview`, `session_needs_you`).
fn needs_you(session: &Session) -> bool {
    session.raw.get("parentId").str_nonempty().is_none()
        && session.status() == "idle"
        && session.raw.get("awaitingAnswer").bool_is(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wire::cache::DiskCache;

    fn project(repo: &str) -> Project {
        Project { repo: repo.into(), ..Default::default() }
    }
    fn session(json: &str) -> Session {
        Session::parse(&Json::parse_str(json).unwrap()).unwrap()
    }

    #[test]
    fn snapshots_keep_only_accessible_projects_and_count_missing_lists() {
        let dir = std::env::temp_dir().join(format!("briareus-session-cache-{}", std::process::id()));
        let cache = DiskCache::new(&dir);
        with_store(|s| s.cache = Some(cache.clone()));
        let projects = [project("o/a"), project("o/b")];
        let sessions = [
            session(r#"{"id":"1","repo":"o/a","status":"idle","awaitingAnswer":true}"#),
            session(r#"{"id":"2","repo":"o/a","status":"running"}"#),
            session(r#"{"id":"3","repo":"o/c","status":"idle","awaitingAnswer":true}"#),
            session(r#"{"id":"4","repo":"o/a","status":"idle","awaitingAnswer":true,"parentId":"1"}"#),
        ];
        save(&projects[..1], &sessions);
        let (read_back, missing) = read(&projects);
        assert_eq!(missing, 1);
        assert_eq!(read_back.iter().map(|s| s.id().to_string()).collect::<Vec<_>>(), ["1", "2", "4"]);
        assert_eq!(status_waiting(&projects), 1);
        // A list saved under a project that holds another project's session is filtered on read.
        cache.store("sessions:o/b", &Json::parse_str(r#"[{"id":"5","repo":"o/c"}]"#).unwrap());
        let (read_back, missing) = read(&projects);
        assert_eq!((read_back.len(), missing), (3, 0));
        cache.remove_all();
        with_store(|s| s.cache = None);
    }
}
