//! Port of tests/core_models_tests.c, plus the models tests of tests/core_tests.c and tests/core_contract_tests.c.
//! Assertions about NULL outputs, freeing and pointer identity have no Rust counterpart and are noted where dropped.

use briareus_core::json::Json;
use briareus_core::models::*;

fn parse(text: &str) -> Json {
    Json::parse_str(text).unwrap_or_else(|| panic!("fixture is not JSON: {text}"))
}
fn serialized(j: &Json) -> String {
    j.serialize(true)
}
fn choice(provider_id: i32, model: Option<&str>, effort: Option<&str>) -> RuntimeChoice {
    RuntimeChoice { provider_id, model: model.map(Into::into), effort: effort.map(Into::into) }
}

// MARK: - Devices and permissions

const DEVICE: &str = r#"{"id":"d1","label":"Laptop","permission":"manage","repos":["o/a","o/b"],"expiresAt":1790610949500}"#;

#[test]
fn device_reads_every_field() {
    let d = Device::parse(&parse(DEVICE)).unwrap();
    assert_eq!(d.id, "d1");
    assert_eq!(d.label, "Laptop");
    assert_eq!(d.permission, "manage");
    assert_eq!(d.repos, ["o/a", "o/b"]);
    assert_eq!(d.expires_at, 1790610949500.0);
    // Milliseconds become seconds, rounded down.
    assert_eq!(d.expiry(), 1790610949);
}

#[test]
fn device_rejects_missing_or_mistyped_fields() {
    let bad = [
        r#"{"label":"L","permission":"read","repos":[],"expiresAt":0}"#,
        r#"{"id":"d","permission":"read","repos":[],"expiresAt":0}"#,
        r#"{"id":"d","label":"L","repos":[],"expiresAt":0}"#,
        r#"{"id":"d","label":"L","permission":"read","expiresAt":0}"#,
        r#"{"id":"d","label":"L","permission":"read","repos":[]}"#,
        r#"{"id":7,"label":"L","permission":"read","repos":[],"expiresAt":0}"#,
        r#"{"id":"d","label":"L","permission":2,"repos":[],"expiresAt":0}"#,
        r#"{"id":"d","label":"L","permission":"read","repos":"o/a","expiresAt":0}"#,
        r#"{"id":"d","label":"L","permission":"read","repos":[],"expiresAt":"0"}"#,
        r#"{"id":"d","label":"L","permission":"read","repos":null,"expiresAt":0}"#,
        "[]",
        "null",
        "\"d\"",
    ];
    for b in bad {
        assert!(Device::parse(&parse(b)).is_none(), "accepted {b}");
    }
    // Non-string repositories are skipped rather than failing the device.
    let d = Device::parse(&parse(r#"{"id":"d","label":"L","permission":"admin","repos":["o/a",3,null,"o/b"],"expiresAt":0}"#)).unwrap();
    assert_eq!(d.repos.len(), 2);
    assert_eq!(d.repos[1], "o/b");
}

#[test]
fn device_round_trips_and_copies_deeply() {
    let j = parse(DEVICE);
    let d = Device::parse(&j).unwrap();
    let saved = d.to_json();
    assert!(saved.equal(&j));
    let again = Device::parse(&saved).unwrap();
    assert_eq!(again.id, "d1");
    assert_eq!(again.repos.len(), 2);
    assert_eq!(again.expires_at, d.expires_at);
    // device_copy: a Clone is deep by construction; pointer inequality has no counterpart.
    let copy = d.clone();
    drop(d);
    assert_eq!(copy.id, "d1");
    assert_eq!(copy.label, "Laptop");
    assert_eq!(copy.repos[1], "o/b");
    assert_eq!(copy.permission, "manage");
    // An admin token's empty project list survives.
    let d = Device::parse(&parse(r#"{"id":"w","label":"Web","permission":"admin","repos":[],"expiresAt":0}"#)).unwrap();
    let copy = d.clone();
    assert!(copy.repos.is_empty());
    assert_eq!(copy.expiry(), 0);
    // The user the token acts as survives a save; a record from before it was sent reads as 0 and saves without it.
    assert_eq!(again.user_id, 0);
    let j = parse(r#"{"id":"w","label":"Web","permission":"manage","repos":[],"expiresAt":0,"userId":42}"#);
    let d = Device::parse(&j).unwrap();
    assert_eq!(d.user_id, 42);
    assert_eq!(d.clone().user_id, 42);
    assert!(d.to_json().equal(&j));
}

#[test]
fn permission_ranks_and_who_may_manage() {
    assert_eq!(permission_rank(Some("read")), 0);
    assert_eq!(permission_rank(Some("manage")), 1);
    assert_eq!(permission_rank(Some("admin")), 2);
    assert_eq!(permission_rank(Some("owner")), -1);
    assert_eq!(permission_rank(Some("")), -1);
    assert_eq!(permission_rank(None), -1);
    assert_eq!(permission_rank(Some("Admin")), -1);
    assert_eq!(permission_rank(Some("READ")), -1);
    let perms = ["read", "manage", "admin", "owner", ""];
    let expected = [false, true, true, false, false];
    for (p, e) in perms.iter().zip(expected) {
        let d = Device { permission: p.to_string(), ..Default::default() };
        assert_eq!(d.can_manage(), e, "{p}");
    }
    // device_can_manage(NULL) has no counterpart; a default device has no permission.
    assert!(!Device::default().can_manage());
}

#[test]
fn admin_tokens_manage_since_the_client_api() {
    // Before /api/v1 only "manage" could write; an admin token is held to nothing less.
    let d = Device::parse(&parse(r#"{"id":"w","label":"Web","permission":"admin","repos":[],"expiresAt":0}"#)).unwrap();
    assert!(d.can_manage());
}

// MARK: - Discovery

#[test]
fn discovery_reads_the_client_record_and_transcription() {
    let d = Discovery::parse(&parse(&format!(r#"{{"version":1,"client":{DEVICE},"transcribe":false,"future":{{}}}}"#))).unwrap();
    assert_eq!(d.version, 1);
    assert_eq!(d.device.id, "d1");
    assert_eq!(d.transcribe, 0);
    // Transcription that is not a boolean reads as unknown.
    let d = Discovery::parse(&parse(&format!(r#"{{"version":3,"client":{DEVICE},"transcribe":"yes"}}"#))).unwrap();
    assert_eq!(d.version, 3);
    assert_eq!(d.transcribe, -1);
}

#[test]
fn discovery_rejects_a_missing_version_or_client() {
    let shapes = [
        format!(r#"{{"client":{DEVICE}}}"#),
        format!(r#"{{"version":"1","client":{DEVICE}}}"#),
        format!(r#"{{"version":-1,"client":{DEVICE}}}"#),
        format!(r#"{{"version":1.5,"client":{DEVICE}}}"#),
        format!(r#"{{"version":1,"device":{DEVICE}}}"#),
        format!(r#"{{"version":1,"client":null,"x":{DEVICE}}}"#),
    ];
    for s in &shapes {
        assert!(Discovery::parse(&parse(s)).is_none(), "accepted {s}");
    }
    // Version 0 is still a version.
    let d = Discovery::parse(&parse(&format!(r#"{{"version":0,"client":{DEVICE}}}"#))).unwrap();
    assert_eq!(d.version, 0);
}

#[test]
fn voice_notes_off_says_what_to_do() {
    assert_eq!(discovery_voice_notes_off(1), None);
    assert_eq!(
        discovery_voice_notes_off(0),
        Some("Voice notes are off: the server needs OPENAI_TRANSCRIBE_API_KEY and OPENAI_TRANSCRIBE_MODEL, and a restart once they are set.")
    );
    assert_eq!(
        discovery_voice_notes_off(-1),
        Some("This server cannot transcribe voice notes yet. Update Briareus on the server to a version whose client API transcribes.")
    );
    // The old wording named the mobile endpoint.
    assert!(!discovery_voice_notes_off(-1).unwrap().contains("mobile"));
    assert_eq!(discovery_voice_notes_off(7), discovery_voice_notes_off(-1));
}

// MARK: - Routes

const OPENAPI: &str = concat!(
    r#"{"openapi":"3.1.0","paths":{"#,
    r#""/sessions":{"parameters":[],"get":{"x-briareus-access":"read"},"post":{"x-briareus-access":"manage"},"head":{},"options":{}},"#,
    r#""/sessions/{id}":{"delete":{"x-briareus-access":"manage"},"put":{"x-briareus-access":"admin"},"patch":{"x-briareus-access":"manage"},"get":{"x-briareus-access":"read"}},"#,
    r#""/pulls/{number}/files":{"get":{"x-briareus-access":"read"},"post":true},"#,
    r#""/settings":{"get":{}},"#,
    r#""/odd":{"get":{"x-briareus-access":"owner"}},"#,
    r#""/empty":{},"#,
    r#""/":{"get":{"x-briareus-access":"read"}}}}"#
);

fn openapi_routes() -> Vec<Route> {
    routes_parse(&parse(OPENAPI)).unwrap()
}
fn route(method: &str, path: &str, access: &str) -> Route {
    Route { method: method.into(), path: path.into(), access: access.into() }
}

#[test]
fn routes_read_each_operation_of_an_openapi_document() {
    let r = openapi_routes();
    // Methods come out in a fixed order; head, options, parameters and non-object operations are not routes.
    assert_eq!(r.len(), 10);
    assert_eq!((r[0].method.as_str(), r[0].path.as_str(), r[0].access.as_str()), ("GET", "/sessions", "read"));
    assert_eq!((r[1].method.as_str(), r[1].access.as_str()), ("POST", "manage"));
    assert_eq!((r[2].method.as_str(), r[2].path.as_str()), ("GET", "/sessions/{id}"));
    assert_eq!(r[3].method, "PUT");
    assert_eq!(r[4].method, "PATCH");
    assert_eq!(r[5].method, "DELETE");
    assert_eq!((r[6].path.as_str(), r[6].method.as_str()), ("/pulls/{number}/files", "GET"));
    // An operation that says nothing about access is the operator's.
    assert_eq!((r[7].path.as_str(), r[7].access.as_str()), ("/settings", "admin"));
    assert_eq!((r[8].path.as_str(), r[8].access.as_str()), ("/odd", "owner"));
    assert_eq!(r[9].path, "/");
}

#[test]
fn routes_reject_what_is_neither_openapi_nor_a_saved_list() {
    let bad = [
        r#"{"operations":[]}"#,
        r#"{"paths":[]}"#,
        r#"{"paths":null}"#,
        "null",
        "\"paths\"",
        r#"[{"method":"GET","path":"/"}]"#,
        r#"[{"method":"GET","access":"read"}]"#,
        r#"[{"path":"/","access":"read"}]"#,
        r#"[{"method":"GET","path":"/","access":"read"},{"method":1,"path":"/","access":"read"}]"#,
        "[1]",
    ];
    for b in bad {
        assert!(routes_parse(&parse(b)).is_none(), "accepted {b}");
    }
    // Empty documents and lists are fine: a server with nothing to offer.
    assert_eq!(routes_parse(&parse(r#"{"paths":{}}"#)).unwrap().len(), 0);
    assert_eq!(routes_parse(&parse("[]")).unwrap().len(), 0);
}

#[test]
fn routes_round_trip_and_copy_deeply() {
    let r = openapi_routes();
    let saved = routes_json(&r);
    assert_eq!(saved.count(), r.len());
    assert_eq!(saved.at(7).get("access").str(), Some("admin"));
    let again = routes_parse(&saved).unwrap();
    assert_eq!(again, r);
    assert!(saved.equal(&routes_json(&again)));
    // routes_copy is Clone; pointer inequality has no counterpart.
    let copy = r.clone();
    drop(r);
    assert_eq!(copy[2].path, "/sessions/{id}");
    assert!(routes_allow(&copy, "GET", "sessions/x", Some("read")));
    let none: Vec<Route> = Vec::new();
    assert!(none.clone().is_empty());
}

#[test]
fn routes_allow_prefers_a_literal_segment_over_a_parameter() {
    let r = [route("GET", "/sessions/{id}", "admin"), route("GET", "/sessions/archived", "read")];
    assert!(routes_allow(&r, "GET", "sessions/archived", Some("read")));
    assert!(!routes_allow(&r, "GET", "sessions/abc", Some("read")));
    // The app's own parameter is closest to the server's.
    assert!(!routes_allow(&r, "GET", "sessions/{sessionId}", Some("read")));
    let swapped = [r[1].clone(), r[0].clone()];
    assert!(routes_allow(&swapped, "GET", "sessions/archived", Some("read")));
    assert!(!routes_allow(&swapped, "GET", "sessions/{sessionId}", Some("read")));
}

#[test]
fn routes_allow_matches_parameters_on_either_side() {
    let r = openapi_routes();
    let read = Some("read");
    let admin = Some("admin");
    // A parameter in the server's path, the app's, or both.
    assert!(routes_allow(&r, "GET", "sessions/abc", read));
    assert!(routes_allow(&r, "GET", "sessions/{sessionId}", read));
    assert!(routes_allow(&r, "GET", "pulls/12/files", read));
    assert!(routes_allow(&r, "GET", "pulls/{pr}/files", read));
    let literal = [route("GET", "/sessions/archived", "read")];
    assert!(routes_allow(&literal, "GET", "sessions/{sessionId}", read));
    assert!(!routes_allow(&literal, "GET", "sessions/live", read));
    // A parameter stands for exactly one segment.
    assert!(!routes_allow(&r, "GET", "sessions/a/b", admin));
    assert!(!routes_allow(&r, "GET", "pulls/12", admin));
    assert!(!routes_allow(&r, "GET", "pulls//files", admin));
    assert!(!routes_allow(&r, "GET", "pulls/12/files/more", admin));
    assert!(!routes_allow(&r, "GET", "session", admin));
    assert!(!routes_allow(&r, "GET", "sessionsx", admin));
    // Leading and trailing slashes do not count.
    assert!(routes_allow(&r, "GET", "/sessions", read));
    assert!(routes_allow(&r, "GET", "sessions/", read));
    assert!(routes_allow(&r, "GET", "//sessions//", read));
    assert!(routes_allow(&r, "GET", "/sessions/abc/", read));
    assert!(routes_allow(&r, "GET", "", read));
    assert!(routes_allow(&r, "GET", "/", read));
    // Paths compare case-sensitively; methods do not.
    assert!(!routes_allow(&r, "GET", "Sessions", admin));
    assert!(routes_allow(&r, "get", "sessions", read));
    assert!(routes_allow(&r, "Delete", "sessions/x", Some("manage")));
}

#[test]
fn routes_allow_needs_the_method_and_enough_permission() {
    let r = openapi_routes();
    let admin = Some("admin");
    assert!(!routes_allow(&r, "PUT", "sessions", admin));
    assert!(!routes_allow(&r, "DELETE", "sessions", admin));
    assert!(!routes_allow(&r, "POST", "pulls/1/files", admin));
    assert!(!routes_allow(&r, "HEAD", "sessions", admin));
    assert!(!routes_allow(&r, "GET", "empty", admin));
    // read < manage < admin
    assert!(!routes_allow(&r, "POST", "sessions", Some("read")));
    assert!(routes_allow(&r, "POST", "sessions", Some("manage")));
    assert!(routes_allow(&r, "POST", "sessions", admin));
    assert!(!routes_allow(&r, "PUT", "sessions/x", Some("manage")));
    assert!(routes_allow(&r, "PUT", "sessions/x", admin));
    assert!(!routes_allow(&r, "GET", "settings", Some("manage")));
    assert!(routes_allow(&r, "GET", "settings", admin));
    // An access level or permission this app does not know allows nothing.
    assert!(!routes_allow(&r, "GET", "odd", admin));
    assert!(!routes_allow(&r, "GET", "sessions", Some("owner")));
    assert!(!routes_allow(&r, "GET", "sessions", None));
    assert!(!routes_allow(&[], "GET", "sessions", admin));
}

// MARK: - Connection

#[test]
fn connection_round_trips_with_its_transcription() {
    for state in [-1, 0, 1] {
        let extra = match state {
            -1 => "",
            1 => r#","transcribe":true"#,
            _ => r#","transcribe":false"#,
        };
        let j = parse(&format!(r#"{{"device":{DEVICE},"routes":[{{"method":"GET","path":"/sessions/{{id}}","access":"read"}}]{extra}}}"#));
        let c = Connection::parse(&j).unwrap();
        assert_eq!(c.transcribe, state);
        assert_eq!(c.device.id, "d1");
        assert_eq!(c.routes.len(), 1);
        let saved = c.to_json();
        assert!(saved.equal(&j));
        assert_eq!(saved.count(), if state < 0 { 2 } else { 3 });
        let again = Connection::parse(&saved).unwrap();
        assert_eq!(again.transcribe, state);
        assert!(routes_allow(&again.routes, "GET", "sessions/7", Some(&again.device.permission)));
    }
}

#[test]
fn connection_rejects_a_bad_device_or_routes() {
    let shapes = [
        format!(r#"{{"routes":[],"x":{DEVICE}}}"#),
        format!(r#"{{"device":{DEVICE}}}"#),
        format!(r#"{{"device":{DEVICE},"operations":[]}}"#),
        format!(r#"{{"device":{DEVICE},"routes":{{"paths":{{}}}}}}"#),
        format!(r#"{{"device":{DEVICE},"routes":[{{"method":"GET"}}]}}"#),
        format!(r#"{{"device":{DEVICE},"routes":null}}"#),
    ];
    for s in &shapes {
        assert!(Connection::parse(&parse(s)).is_none(), "accepted {s}");
    }
    assert!(Connection::parse(&parse(r#"{"device":{"id":"d"},"routes":[]}"#)).is_none());
}

// MARK: - Projects

#[test]
fn projects_read_label_and_title() {
    let j = parse(
        r#"{"projects":[{"repo":"o/a","label":"Alpha"},{"repo":"o/b","label":""},{"repo":"o/c","label":null},{"label":"No repo"},{"repo":5},{"repo":"o/d","label":3}]}"#,
    );
    let p = projects_parse(&j).unwrap();
    assert_eq!(p.len(), 4);
    assert_eq!(p[0].title(), "Alpha");
    assert_eq!(p[1].title(), "o/b");
    assert_eq!(p[2].title(), "o/c");
    assert_eq!(p[3].title(), "o/d");
    assert!(p[2].label.is_none() && p[3].label.is_none());
    assert_eq!(p[1].label.as_deref(), Some(""));
    // A bare array reads the same; neither an object without the list nor a scalar does.
    let saved = projects_json(&p);
    let again = projects_parse(&saved).unwrap();
    assert_eq!(again.len(), 4);
    assert_eq!(again[0].label.as_deref(), Some("Alpha"));
    assert!(again[2].label.is_none());
    assert_eq!(again[3].repo, "o/d");
    assert!(saved.equal(&projects_json(&again)));
    assert!(saved.at(2).get("label").is_null() && saved.at(2).count() == 2);
    for b in ["{}", r#"{"projects":null}"#, r#"{"projects":{}}"#, "null", "3"] {
        assert!(projects_parse(&parse(b)).is_none(), "accepted {b}");
    }
    assert_eq!(projects_parse(&parse("[]")).unwrap().len(), 0);
}

#[test]
fn project_copy_is_independent() {
    let p = Project::parse(&parse(r#"{"repo":"o/a","label":"Alpha"}"#)).unwrap();
    let c = p.clone();
    drop(p);
    assert_eq!(c.repo, "o/a");
    assert_eq!(c.label.as_deref(), Some("Alpha"));
    let p = Project::parse(&parse(r#"{"repo":"o/b"}"#)).unwrap();
    let c = p.clone();
    assert!(c.label.is_none());
    assert_eq!(c.title(), "o/b");
    assert_eq!(c.to_json().get("repo").str(), Some("o/b"));
    assert!(Project::parse(&parse(r#"{"label":"x"}"#)).is_none());
    // A local checkout survives the copy and the saved list; anything but true is none.
    let p = Project::parse(&parse(r#"{"repo":"o/l","hasLocal":true}"#)).unwrap();
    assert!(p.has_local);
    let c = p.clone();
    assert!(c.has_local);
    assert!(Project::parse(&c.to_json()).unwrap().has_local);
    let p = Project::parse(&parse(r#"{"repo":"o/b","hasBoard":true}"#)).unwrap();
    assert!(p.has_board && !p.has_local);
    let c = p.clone();
    assert!(c.has_board);
    assert!(Project::parse(&c.to_json()).unwrap().has_board);
    assert!(!Project::parse(&parse(r#"{"repo":"o/n","hasLocal":"yes"}"#)).unwrap().has_local);
}

// MARK: - Sessions

fn session_of(text: &str) -> Session {
    Session::parse(&parse(text)).unwrap_or_else(|| panic!("not a session: {text}"))
}

#[test]
fn session_needs_an_id_and_a_status() {
    let bad = [r#"{"status":"idle"}"#, r#"{"id":"s"}"#, r#"{"id":1,"status":"idle"}"#, r#"{"id":"s","status":null}"#, "[]", "null"];
    for b in bad {
        assert!(Session::parse(&parse(b)).is_none(), "accepted {b}");
    }
    let j = parse(r#"{"sessions":[{"id":"a","status":"idle"},{"id":"b"},{"id":"c","status":"running","future":[1]}]}"#);
    let s = sessions_parse(&j).unwrap();
    assert_eq!(s.len(), 2);
    assert_eq!(s[0].id(), "a");
    assert_eq!(s[1].id(), "c");
    // Unknown fields ride along, so a saved list round-trips.
    let saved = sessions_json(&s);
    assert!(saved.at(1).equal(j.get("sessions").at(2)));
    let again = sessions_parse(&saved).unwrap();
    assert_eq!(again.len(), 2);
    assert_eq!(again[1].status(), "running");
    for b in ["{}", r#"{"sessions":null}"#, "\"x\""] {
        assert!(sessions_parse(&parse(b)).is_none(), "accepted {b}");
    }
}

#[test]
fn session_copy_is_independent() {
    let s = session_of(r#"{"id":"a","status":"idle","title":"Fix it"}"#);
    let c = s.clone();
    drop(s);
    assert_eq!(c.display_title(), "Fix it");
    assert_eq!(c.id(), "a");
}

#[test]
fn session_accessors_fall_back_when_fields_are_missing() {
    let s = session_of(r#"{"id":"a","status":"idle","repo":"o/r","model":"opus","provider":"claude","title":"Fix login"}"#);
    assert_eq!(s.repo(), Some("o/r"));
    assert_eq!(s.model(), Some("opus"));
    assert_eq!(s.provider(), Some("claude"));
    assert_eq!(s.display_title(), "Fix login");
    let s = session_of(r#"{"id":"a","status":"idle","repo":null,"model":"","provider":2,"title":""}"#);
    assert_eq!(s.repo(), None);
    assert_eq!(s.model(), None);
    assert_eq!(s.provider(), None);
    assert_eq!(s.display_title(), "New conversation");
    let s = session_of(r#"{"id":"a","status":"idle","title":7}"#);
    assert_eq!(s.display_title(), "New conversation");
    // A session never parsed reads as empty rather than crashing.
    let empty = Session::default();
    assert_eq!(empty.id(), "");
    assert_eq!(empty.status(), "");
    assert_eq!(empty.repo(), None);
    assert_eq!(empty.display_title(), "New conversation");
    assert!(!empty.is_active());
}

#[test]
fn session_is_active_by_status() {
    for st in ["queued", "preparing", "running", "starting"] {
        assert!(session_of(&format!(r#"{{"id":"a","status":"{st}"}}"#)).is_active(), "{st}");
    }
    for st in ["idle", "closed", "failed", "done", "Running", "", "future"] {
        assert!(!session_of(&format!(r#"{{"id":"a","status":"{st}"}}"#)).is_active(), "{st}");
    }
}

#[test]
fn session_live_input_and_queue() {
    let s = session_of(r#"{"id":"a","status":"running","liveInput":true,"queued":[{"text":"next"}]}"#);
    assert!(s.live_input());
    assert_eq!(s.queued().count(), 1);
    let off = [
        r#"{"id":"a","status":"running"}"#,
        r#"{"id":"a","status":"running","liveInput":false}"#,
        r#"{"id":"a","status":"running","liveInput":1}"#,
        r#"{"id":"a","status":"running","liveInput":"true"}"#,
    ];
    for o in off {
        let s = session_of(o);
        assert!(!s.live_input(), "{o}");
        assert!(s.queued().is_null());
    }
}

#[test]
fn session_qa_loop_is_on_for_an_armed_loop() {
    let cases = [
        (r#"{"id":"s","status":"idle","qaLoop":{"running":false}}"#, true),
        (r#"{"id":"s","status":"idle","qaLoop":{"running":true}}"#, true),
        (r#"{"id":"s","status":"idle","qaLoop":null}"#, false),
        (r#"{"id":"s","status":"idle"}"#, false),
    ];
    for (text, expected) in cases {
        assert_eq!(session_of(text).qa_loop_on(), expected, "{text}");
    }
}

#[test]
fn session_pull_number_ignores_what_is_not_a_pull_request() {
    let cases = [
        (r#"{"id":"s","status":"idle","prStatus":{"number":-3}}"#, 0),
        (r#"{"id":"s","status":"idle","startedOnPr":"4"}"#, 0),
        (r#"{"id":"s","status":"idle","prStatus":{"number":"9"},"startedOnPr":4}"#, 4),
        (r#"{"id":"s","status":"idle","prStatus":{},"startedOnPr":11}"#, 11),
    ];
    for (text, expected) in cases {
        assert_eq!(session_of(text).pull_number(), expected, "{text}");
    }
}

#[test]
fn session_on_issue_reads_the_title_an_issue_start_gives() {
    let cases = [
        (r#"{"id":"s","status":"idle","title":"Issue #12: Fix login"}"#, true),
        (r#"{"id":"s","status":"idle","title":"Issue #123: Other"}"#, false),
        (r#"{"id":"s","status":"idle","title":"Look at Issue #12: later"}"#, false),
        (r#"{"id":"s","status":"idle"}"#, false),
        (r#"{"id":"s","status":"idle","title":"Issue #12"}"#, false),
    ];
    for (text, expected) in cases {
        assert_eq!(session_of(text).on_issue(12), expected, "{text}");
    }
    assert!(!session_of(cases[0].0).on_issue(0));
}

// MARK: - Events and transcript

fn event_of(text: &str) -> Event {
    Event::parse(&parse(text)).unwrap_or_else(|| panic!("not an event: {text}"))
}

#[test]
fn event_reads_every_field() {
    let e = event_of(concat!(
        r#"{"seq":4,"kind":"result","t":"2026-09-28T15:55:49.120Z","text":"Done","name":"Bash","summary":"ls","question":"Go?","#,
        r#""options":["Yes","No"],"attachments":[{"id":"u1"}],"costUsd":0.25,"durationMs":1200,"isError":false}"#
    ));
    assert_eq!(e.seq, 4);
    assert_eq!(e.kind(), Some("result"));
    assert_eq!(e.text(), Some("Done"));
    assert_eq!(e.name(), Some("Bash"));
    assert_eq!(e.summary(), Some("ls"));
    assert_eq!(e.question(), Some("Go?"));
    assert_eq!(e.options().unwrap().count(), 2);
    assert_eq!(e.attachments().unwrap().count(), 1);
    assert!(e.has_cost && e.cost_usd == 0.25);
    assert!(e.has_duration && e.duration_ms == 1200.0);
    assert_eq!(e.is_error, 0);
    assert_eq!(e.time(), Some(1790610949));
    let e = event_of(r#"{"seq":5,"kind":"tool_error","options":{},"attachments":"x","costUsd":null,"isError":true,"t":"yesterday"}"#);
    assert!(e.options().is_none() && e.attachments().is_none());
    assert!(!e.has_cost && !e.has_duration);
    assert_eq!(e.is_error, 1);
    assert!(e.text().is_none() && e.name().is_none());
    assert_eq!(e.time(), None);
    let e = event_of(r#"{"seq":6,"kind":"text"}"#);
    assert_eq!(e.is_error, -1);
    assert_eq!(e.time(), None);
}

#[test]
fn event_needs_a_kind_and_a_sequence() {
    let bad = [r#"{"kind":"text"}"#, r#"{"seq":1}"#, r#"{"seq":"1","kind":"text"}"#, r#"{"seq":1,"kind":3}"#, "[]", "null"];
    for b in bad {
        assert!(Event::parse(&parse(b)).is_none(), "accepted {b}");
    }
}

#[test]
fn event_detail_prefers_text_over_summary() {
    assert_eq!(event_of(r#"{"seq":1,"kind":"tool","summary":"git status"}"#).detail(), Some("git status"));
    assert_eq!(event_of(r#"{"seq":1,"kind":"text","text":"Hi","summary":"ignored"}"#).detail(), Some("Hi"));
    assert_eq!(event_of(r#"{"seq":1,"kind":"text","text":"","summary":"s"}"#).detail(), Some(""));
    assert_eq!(event_of(r#"{"seq":1,"kind":"cmd"}"#).detail(), None);
}

#[test]
fn event_visible_by_kind_and_content() {
    let cases = [
        (r#"{"seq":1,"kind":"status","text":"running"}"#, false),
        (r#"{"seq":1,"kind":"status"}"#, false),
        (r#"{"seq":1,"kind":"tool"}"#, true),
        (r#"{"seq":1,"kind":"tool_error"}"#, true),
        (r#"{"seq":1,"kind":"result"}"#, true),
        (r#"{"seq":1,"kind":"ask","question":"Which?"}"#, true),
        (r#"{"seq":1,"kind":"future","text":"shown"}"#, true),
        (r#"{"seq":1,"kind":"future"}"#, false),
        (r#"{"seq":1,"kind":"git","summary":"only a summary"}"#, false),
        (r#"{"seq":1,"kind":"setup","text":"npm ERR!"}"#, true),
        (r#"{"seq":1,"kind":"cmd","text":"$ php artisan migrate:fresh --seed"}"#, true),
    ];
    for (text, visible) in cases {
        assert_eq!(event_of(text).visible(), visible, "{text}");
    }
}

#[test]
fn setup_output_stays_in_the_transcript() {
    // Hiding setup lines hid why a session failed during workspace setup.
    let events = parse(
        r#"[{"seq":1,"kind":"cmd","text":"$ php artisan migrate:fresh --seed"},{"seq":2,"kind":"setup","text":"SQLSTATE[HY000] [2002] Connection refused"},{"seq":3,"kind":"status","status":"failed"}]"#,
    );
    let mut t = Transcript::new();
    t.append(&events);
    assert_eq!(t.events.len(), 3);
    assert!(t.events[1].visible());
    assert_eq!(t.events[1].detail(), Some("SQLSTATE[HY000] [2002] Connection refused"));
    assert!(!t.events[2].visible());
}

#[test]
fn transcript_cursor_only_moves_forward() {
    let mut t = Transcript::new();
    assert!(t.events.is_empty() && t.cursor == 0);
    let later = parse(r#"[{"seq":10,"kind":"text","text":"b"},{"seq":12,"kind":"text","text":"c"}]"#);
    let earlier = parse(r#"[{"seq":4,"kind":"text","text":"a"},{"seq":10,"kind":"text","text":"dup"}]"#);
    t.append(&later);
    assert_eq!(t.cursor, 12);
    t.append(&earlier);
    assert_eq!(t.cursor, 12);
    assert_eq!(t.events.len(), 3);
    assert_eq!([t.events[0].seq, t.events[1].seq, t.events[2].seq], [4, 10, 12]);
    // The first copy of a sequence wins.
    assert_eq!(t.events[1].text(), Some("b"));
    // Unreadable entries and non-arrays are skipped.
    t.append(&parse(r#"[{"kind":"text"},{"seq":"13","kind":"text"},7,null]"#));
    assert_eq!(t.events.len(), 3);
    assert_eq!(t.cursor, 12);
    t.append(&Json::Null);
    assert_eq!(t.events.len(), 3);
    t.append(&parse(r#"{"seq":20,"kind":"text"}"#));
    assert_eq!(t.events.len(), 3);
    assert_eq!(t.events[0].text(), Some("a"));
    // transcript_free resets: a fresh transcript is the Rust counterpart.
    let t = Transcript::default();
    assert!(t.events.is_empty() && t.cursor == 0);
}

#[test]
fn transcript_grows_past_its_first_allocation() {
    let mut t = Transcript::new();
    let mut events = Json::array();
    for i in (1..=200).rev() {
        let mut e = Json::object();
        e.set_num("seq", i as f64);
        e.set("kind", "text");
        e.set("text", "x");
        events.push(e);
    }
    t.append(&events);
    assert_eq!(t.events.len(), 200);
    assert_eq!(t.cursor, 200);
    assert!(t.events.iter().enumerate().all(|(i, e)| e.seq == i as i32 + 1));
    t.append(&events);
    assert_eq!(t.events.len(), 200);
}

#[test]
fn saved_transcript_restores_events_and_cursor() {
    let events = parse(r#"[{"seq":2,"kind":"text","text":"b","extra":{"k":1}},{"seq":1,"kind":"user","text":"a"}]"#);
    let mut t = Transcript::new();
    t.append(&events);
    let saved = t.to_json();
    assert_eq!(saved.count(), 2);
    assert_eq!(saved.at(0).get("seq").num_or(0.0), 1.0);
    assert!(saved.at(1).equal(events.at(0)));
    let mut again = Transcript::new();
    again.append(&saved);
    assert_eq!(again.events.len(), 2);
    assert_eq!(again.cursor, 2);
    assert!(saved.equal(&again.to_json()));
    let saved = Transcript::new().to_json();
    assert_eq!(saved.count(), 0);
    assert!(saved.is_array());
}

// MARK: - Runtimes

const CATALOG: &str = concat!(
    r#"{"default":{"providerId":2,"model":"opus","effort":"high"},"providers":["#,
    r#"{"id":1,"label":"Codex","available":false,"defaultModel":"gpt","models":[{"id":"gpt","label":"GPT","efforts":["low"],"defaultEffort":"low"}]},"#,
    r#"{"id":2,"label":"Claude","available":true,"defaultModel":"opus","models":["#,
    r#"{"id":"sonnet","label":"","efforts":["low","medium"]},"#,
    r#"{"id":"opus","label":"Opus","efforts":["low","high"],"defaultEffort":"high"},"#,
    r#"{"id":"haiku"}]},"#,
    r#"{"id":3,"label":"Old","models":[]},"#,
    r#"{"id":4,"label":"","defaultModel":"missing","models":[{"id":"m","efforts":[]}]}]}"#
);

fn catalog() -> RuntimeCatalog {
    RuntimeCatalog::parse(&parse(CATALOG)).unwrap()
}

#[test]
fn runtime_catalog_reads_providers_and_models() {
    let c = catalog();
    assert_eq!(c.providers.len(), 4);
    assert_eq!(c.providers[0].available, 0);
    assert_eq!(c.providers[1].available, 1);
    assert_eq!(c.providers[2].available, -1);
    assert!(!c.providers[0].is_available());
    assert!(c.providers[1].is_available());
    assert!(c.providers[2].is_available());
    let claude = c.provider(2).unwrap();
    assert!(std::ptr::eq(claude, &c.providers[1]));
    assert!(c.provider(9).is_none());
    assert_eq!(claude.models.len(), 3);
    assert_eq!(claude.default_model.as_deref(), Some("opus"));
    // A model without a label goes by its id.
    assert_eq!(claude.models[0].title(), "sonnet");
    assert_eq!(claude.models[1].title(), "Opus");
    assert_eq!(claude.models[2].title(), "haiku");
    assert!(claude.models[2].efforts.is_none());
    assert_eq!(c.providers[3].models[0].efforts.as_deref(), Some(&[][..]));
}

#[test]
fn runtime_catalog_rejects_malformed_providers() {
    let bad = [
        "{}",
        r#"{"providers":{}}"#,
        "[]",
        r#"{"providers":[{"label":"X","models":[]}]}"#,
        r#"{"providers":[{"id":"1","label":"X","models":[]}]}"#,
        r#"{"providers":[{"id":1,"models":[]}]}"#,
        r#"{"providers":[{"id":1,"label":"X"}]}"#,
        r#"{"providers":[{"id":1,"label":"X","models":[{"label":"no id"}]}]}"#,
        r#"{"providers":[{"id":1,"label":"X","models":[{"id":"ok"}]},{"id":2,"label":"Y","models":[{"id":"ok"},{"id":5}]}]}"#,
    ];
    for b in bad {
        assert!(RuntimeCatalog::parse(&parse(b)).is_none(), "accepted {b}");
    }
    // A default without a provider is no default.
    let c = RuntimeCatalog::parse(&parse(r#"{"default":{"model":"opus"},"providers":[]}"#)).unwrap();
    assert!(c.default.is_none());
}

#[test]
fn runtime_catalog_round_trips() {
    let c = catalog();
    let saved = c.to_json();
    assert!(saved.get("providers").at(2).get("available").is_null());
    assert_eq!(saved.get("providers").at(2).count(), 4);
    let again = RuntimeCatalog::parse(&saved).unwrap();
    assert_eq!(serialized(&c.to_json()), serialized(&again.to_json()));
    assert!(again.default.is_some() && again.default == c.default);
    assert_eq!(again.providers[2].available, -1);
    assert_eq!(again.providers[0].available, 0);
    assert!(again.providers[1].models[2].efforts.is_none());
    let c = RuntimeCatalog::parse(&parse(r#"{"providers":[]}"#)).unwrap();
    let saved = c.to_json();
    assert!(saved.get("default").is_null());
    assert_eq!(saved.count(), 2);
}

#[test]
fn runtime_choice_falls_back_from_model_to_default_to_first() {
    let c = catalog();
    // A model without its own default effort takes its first.
    let ch = c.choice(2, Some("sonnet")).unwrap();
    assert_eq!(ch, choice(2, Some("sonnet"), Some("low")));
    let ch = c.choice(2, Some("haiku")).unwrap();
    assert_eq!(ch.model.as_deref(), Some("haiku"));
    assert!(ch.effort.is_none());
    // A provider without models is still a choice, with nothing more to say.
    assert_eq!(c.choice(3, Some("x")).unwrap(), choice(3, None, None));
    // A default model the provider does not list falls to its first; empty efforts give no effort.
    assert_eq!(c.choice(4, None).unwrap(), choice(4, Some("m"), None));
    // An unavailable provider can still be chosen by hand.
    assert_eq!(c.choice(1, None).unwrap(), choice(1, Some("gpt"), Some("low")));
    // The C left its output untouched on failure; here there is simply no choice.
    assert!(c.choice(99, Some("opus")).is_none());
}

#[test]
fn runtime_first_available_skips_only_providers_turned_off() {
    let c = catalog();
    assert_eq!(c.first_available().unwrap(), choice(2, Some("opus"), Some("high")));
    // A provider that does not say is available, as older servers omit the field.
    let c = RuntimeCatalog::parse(&parse(
        r#"{"providers":[{"id":1,"label":"A","available":false,"models":[]},{"id":5,"label":"B","models":[{"id":"b"}]}]}"#,
    ))
    .unwrap();
    let ch = c.first_available().unwrap();
    assert_eq!(ch.provider_id, 5);
    assert_eq!(ch.model.as_deref(), Some("b"));
    let c = RuntimeCatalog::parse(&parse(r#"{"providers":[{"id":1,"label":"A","available":false,"models":[]}]}"#)).unwrap();
    assert!(c.first_available().is_none());
}

#[test]
fn runtime_efforts_and_labels_for_known_and_unknown_choices() {
    let c = catalog();
    let opus = choice(2, Some("opus"), Some("high"));
    let haiku = choice(2, Some("haiku"), None);
    let gone = choice(2, Some("gone"), None);
    let nomodel = choice(2, None, None);
    let stranger = choice(9, Some("x"), None);
    let bare = choice(9, None, None);
    let unnamed = choice(4, Some("m"), None);
    let sonnet = choice(2, Some("sonnet"), None);
    let e = c.efforts(&opus);
    assert_eq!(e.len(), 2);
    assert_eq!(e[1], "high");
    assert!(c.efforts(&haiku).is_empty());
    assert!(c.efforts(&gone).is_empty());
    assert!(c.efforts(&stranger).is_empty());
    assert!(c.model(&nomodel).is_none());
    assert!(std::ptr::eq(c.model(&opus).unwrap(), &c.providers[1].models[1]));
    assert_eq!(c.label(&opus), "Claude \u{B7} Opus");
    assert_eq!(c.label(&sonnet), "Claude \u{B7} sonnet");
    assert_eq!(c.label(&gone), "Claude \u{B7} gone");
    assert_eq!(c.label(&nomodel), "Claude");
    assert_eq!(c.label(&stranger), "x");
    assert_eq!(c.label(&bare), "");
    assert_eq!(c.label(&unnamed), "m");
}

#[test]
fn runtime_offered_keeps_only_what_the_catalog_still_has() {
    let c = catalog();
    let sonnet_medium = choice(2, Some("sonnet"), Some("medium"));
    assert_eq!(c.offered(&sonnet_medium).unwrap(), sonnet_medium);
    // An effort the model no longer offers falls to its default, else its first, else none.
    assert_eq!(c.offered(&choice(2, Some("opus"), Some("max"))).unwrap(), choice(2, Some("opus"), Some("high")));
    assert_eq!(c.offered(&choice(2, Some("sonnet"), None)).unwrap().effort.as_deref(), Some("low"));
    assert_eq!(c.offered(&choice(2, Some("haiku"), Some("high"))).unwrap(), choice(2, Some("haiku"), None));
    // A provider without models keeps the pick as it was.
    assert_eq!(c.offered(&choice(3, None, Some("x"))).unwrap(), choice(3, None, Some("x")));
    // A gone model or provider, an unavailable provider, or no model where the provider lists some, offers nothing.
    assert!(c.offered(&choice(2, Some("gone"), None)).is_none());
    assert!(c.offered(&choice(9, Some("opus"), None)).is_none());
    assert!(c.offered(&choice(1, Some("gpt"), None)).is_none());
    assert!(c.offered(&choice(2, None, None)).is_none());
}

#[test]
fn runtime_choice_saves_and_reads_back() {
    let a = choice(2, Some("sonnet"), Some("medium"));
    assert_eq!(RuntimeChoice::from_saved(&a.saved()).unwrap(), a);
    let bare = choice(3, None, None);
    assert_eq!(RuntimeChoice::from_saved(&bare.saved()).unwrap(), bare);
    // runtime_choice_from_saved(NULL) has no counterpart beyond the empty string.
    assert!(RuntimeChoice::from_saved("").is_none());
    assert!(RuntimeChoice::from_saved("not json").is_none());
    assert!(RuntimeChoice::from_saved(r#"{"model":"opus"}"#).is_none());
}

#[test]
fn runtime_choice_copy_equality_and_arguments() {
    let a = choice(2, Some("opus"), Some("high"));
    let c = a.clone();
    assert_eq!(a, c);
    assert_ne!(a, choice(2, Some("opus"), None));
    assert_ne!(a, choice(3, Some("opus"), Some("high")));
    assert_ne!(a, choice(2, Some("sonnet"), Some("high")));
    assert_eq!(choice(1, None, None), choice(1, None, None));
    let c = choice(1, None, None).clone();
    assert!(c.model.is_none() && c.effort.is_none() && c.provider_id == 1);
    // Starts send "provider", as the client API names it; empty strings are left out.
    assert_eq!(serialized(&a.arguments()), r#"{"effort":"high","model":"opus","provider":2}"#);
    assert_eq!(serialized(&choice(4, Some(""), Some("")).arguments()), r#"{"provider":4}"#);
}

#[test]
fn runtime_binary_uses_identity_and_valid_defaults() {
    let mut raw = parse(concat!(
        r#"{"default":{"providerId":1,"model":"gpt","effort":"high"},"providers":["#,
        r#"{"id":1,"label":"Claude","models":[{"id":"gpt"}]},"#,
        r#"{"id":2,"label":"Custom login","defaultModel":"opus","models":[{"id":"opus","efforts":["low","high"],"defaultEffort":"high"}]},"#,
        r#"{"id":3,"label":"Claude unavailable","binary":"claude","available":false,"models":[{"id":"opus"}]},"#,
        r#"{"id":4,"label":"Empty","binary":"claude","models":[]}]}"#
    ));
    let providers = parse(r#"{"providers":[{"id":1,"binary":"codex"},{"id":2,"binary":"claude","available":true}]}"#);
    let c = RuntimeCatalog::for_binary(&raw, &providers, Some("claude")).unwrap();
    assert_eq!(c.providers.len(), 1);
    assert!(c.default.is_none());
    assert_eq!(c.providers[0].id, 2);
    let ch = c.first_available().unwrap();
    assert_eq!(ch.model.as_deref(), Some("opus"));
    assert_eq!(ch.effort.as_deref(), Some("high"));
    let def = raw.get_mut("default").unwrap();
    def.set_num("providerId", 2.0);
    def.set("model", "opus");
    let c = RuntimeCatalog::for_binary(&raw, &providers, Some("claude")).unwrap();
    assert_eq!(c.default.as_ref().unwrap().effort.as_deref(), Some("high"));
    let saved = c.to_json();
    assert_eq!(saved.get("providers").at(0).get("binary").str(), Some("claude"));
    let c = RuntimeCatalog::for_binary(&raw, &Json::Null, Some("claude")).unwrap();
    assert!(c.providers.is_empty());
    assert!(c.default.is_none());
}

// MARK: - Pull request files

#[test]
fn pull_file_reads_and_round_trips() {
    let j = parse(
        r#"{"filename":"src/new.c","previousFilename":"src/old.c","status":"renamed","additions":0,"deletions":4,"patch":"@@ -1 +1 @@","url":"https://x/y","sha":"abc"}"#,
    );
    let f = PullFile::parse(&j).unwrap();
    assert_eq!(f.filename, "src/new.c");
    assert_eq!(f.previous_filename.as_deref(), Some("src/old.c"));
    assert_eq!(f.status.as_deref(), Some("renamed"));
    assert_eq!(f.additions, 0);
    assert_eq!(f.deletions, 4);
    assert_eq!(f.patch.as_deref(), Some("@@ -1 +1 @@"));
    assert_eq!(f.url.as_deref(), Some("https://x/y"));
    let saved = f.to_json();
    assert!(saved.get("sha").is_null());
    let again = PullFile::parse(&saved).unwrap();
    assert_eq!(again.previous_filename.as_deref(), Some("src/old.c"));
    assert_eq!(again.additions, 0);
    assert_eq!(again.deletions, 4);
    assert!(saved.equal(&again.to_json()));
    let copy = f.clone();
    drop(f);
    assert_eq!(copy.filename, "src/new.c");
    assert_eq!(copy.patch.as_deref(), Some("@@ -1 +1 @@"));
    assert_eq!(copy.deletions, 4);
    // Counts the server left out stay unknown through a save.
    let f = PullFile::parse(&parse(r#"{"filename":"a","additions":"3","deletions":null}"#)).unwrap();
    assert_eq!(f.additions, -1);
    assert_eq!(f.deletions, -1);
    assert!(f.status.is_none() && f.patch.is_none());
    assert!(f.to_json().get("additions").is_null());
    // pull_file_copy goes through JSON in the C; a round trip keeps the unknown count.
    assert_eq!(PullFile::parse(&f.to_json()).unwrap().additions, -1);
    for b in ["{}", r#"{"filename":3}"#, r#"{"filename":null}"#, "\"a\""] {
        assert!(PullFile::parse(&parse(b)).is_none(), "accepted {b}");
    }
}

#[test]
fn pull_files_page_reads_paging_and_rejects_without_files() {
    let p = PullFilesPage::parse(&parse(
        r#"{"pr":{"headSha":"h"},"files":[{"filename":"a"},{"nope":1},{"filename":"b"}],"nextPage":3,"truncated":true}"#,
    ))
    .unwrap();
    assert_eq!(p.files.len(), 2);
    assert_eq!(p.files[1].filename, "b");
    assert_eq!(p.next_page, 3);
    assert!(p.truncated);
    assert_eq!(p.pr.get("headSha").str(), Some("h"));
    let p = PullFilesPage::parse(&parse(r#"{"files":[],"truncated":"yes"}"#)).unwrap();
    assert_eq!(p.next_page, 0);
    assert!(!p.truncated);
    assert!(p.pr.is_null());
    for b in ["{}", r#"{"files":null}"#, r#"{"files":{}}"#, "[]", "null"] {
        assert!(PullFilesPage::parse(&parse(b)).is_none(), "accepted {b}");
    }
}

#[test]
fn pull_file_list_starts_on_page_one_and_round_trips() {
    let l = PullFileList::new();
    assert_eq!(l.next_page, 1);
    assert!(l.pr.is_null());
    assert!(l.files.is_empty());
    assert!(!l.truncated);
    assert_eq!(serialized(&l.arguments(Some("o/r"), 7).unwrap()), r#"{"pr":7,"repo":"o/r"}"#);
    let saved = l.to_json();
    assert_eq!(saved.get("nextPage").num_or(0.0), 1.0);
    assert_eq!(PullFileList::parse(&saved).unwrap().next_page, 1);
    let l = PullFileList::parse(&parse(
        r#"{"pr":{"headSha":"h","baseSha":"b"},"files":[{"filename":"a","additions":2}],"nextPage":4,"truncated":true}"#,
    ))
    .unwrap();
    let saved = l.to_json();
    let again = PullFileList::parse(&saved).unwrap();
    assert_eq!(again.next_page, 4);
    assert!(again.truncated);
    assert_eq!(again.files.len(), 1);
    assert_eq!(again.files[0].additions, 2);
    assert!(saved.equal(&again.to_json()));
    for b in ["{}", r#"{"files":{}}"#, "null"] {
        assert!(PullFileList::parse(&parse(b)).is_none(), "accepted {b}");
    }
}

#[test]
fn pull_file_list_arguments_pin_later_pages() {
    let l = PullFileList::parse(&parse(r#"{"pr":{"headSha":"h1","baseSha":"b1"},"files":[],"nextPage":3}"#)).unwrap();
    assert_eq!(
        serialized(&l.arguments(Some("o/r"), 7).unwrap()),
        r#"{"baseSha":"b1","headSha":"h1","page":3,"pr":7,"repo":"o/r"}"#
    );
    // Without the revision to pin to, the shas are left out rather than sent empty.
    let mut l = PullFileList::parse(&parse(r#"{"pr":null,"files":[],"nextPage":2}"#)).unwrap();
    assert_eq!(serialized(&l.arguments(Some("o/r"), 7).unwrap()), r#"{"page":2,"pr":7,"repo":"o/r"}"#);
    l.next_page = 0;
    assert!(l.arguments(Some("o/r"), 7).is_none());
}

#[test]
fn pull_file_list_append_keeps_the_first_revision_and_skips_repeats() {
    let mut l = PullFileList::new();
    let p1 = PullFilesPage::parse(&parse(
        r#"{"pr":{"headSha":"h1","body":"first"},"files":[{"filename":"a"},{"filename":"a","status":"dup"},{"filename":"b"}],"nextPage":2,"truncated":true}"#,
    ))
    .unwrap();
    let p2 = PullFilesPage::parse(&parse(
        r#"{"pr":{"headSha":"h2","body":"second"},"files":[{"filename":"b"},{"filename":"c"}],"nextPage":null,"truncated":false}"#,
    ))
    .unwrap();
    l.append(&p1);
    assert_eq!(l.files.len(), 2);
    assert!(l.files[0].status.is_none());
    assert_eq!(l.next_page, 2);
    assert!(l.truncated);
    // The list owns copies, not the page's strings.
    drop(p1);
    assert_eq!(l.files[1].filename, "b");
    l.append(&p2);
    assert_eq!(l.files.len(), 3);
    assert_eq!(l.files[2].filename, "c");
    assert_eq!(l.next_page, 0);
    assert!(!l.truncated);
    assert_eq!(l.pr.get("body").str(), Some("first"));
}

#[test]
fn pull_file_list_confirm_needs_the_same_revision() {
    let mut l = PullFileList::parse(&parse(
        r#"{"pr":{"headSha":"h1","body":"old"},"files":[{"filename":"a"}],"nextPage":null,"truncated":true}"#,
    ))
    .unwrap();
    // Neither side has a base: still the same revision.
    let p = PullFilesPage::parse(&parse(
        r#"{"pr":{"headSha":"h1","body":"new"},"files":[{"filename":"z"}],"nextPage":2,"truncated":false}"#,
    ))
    .unwrap();
    assert!(l.confirm(&p));
    assert_eq!(l.pr.get("body").str(), Some("new"));
    assert_eq!(l.files.len(), 1);
    assert_eq!(l.files[0].filename, "a");
    assert_eq!(l.next_page, 0);
    assert!(l.truncated);
    let other = [
        r#"{"pr":{"headSha":"h1","baseSha":"b"},"files":[]}"#,
        r#"{"pr":{},"files":[]}"#,
        r#"{"files":[]}"#,
        r#"{"pr":{"headSha":"H1"},"files":[]}"#,
    ];
    for o in other {
        let p = PullFilesPage::parse(&parse(o)).unwrap();
        assert!(!l.confirm(&p), "{o}");
        assert_eq!(l.pr.get("body").str(), Some("new"));
    }
}

// MARK: - Dates

#[test]
fn board_date_parse_reads_utc_and_offsets() {
    let cases: [(&str, i64); 18] = [
        ("1970-01-01T00:00:00Z", 0),
        ("2026-09-28T15:55:49Z", 1790610949),
        ("2026-09-28T15:55:49.120Z", 1790610949),
        ("2026-09-28T15:55:49,5Z", 1790610949),
        ("2026-09-28T15:55:49.123456789Z", 1790610949),
        ("2026-09-28t15:55:49z", 1790610949),
        ("2026-09-28 15:55:49Z", 1790610949),
        ("2026-09-28T15:55Z", 1790610900),
        ("2026-09-28T17:55:49+02:00", 1790610949),
        ("2026-09-28T17:55:49+0200", 1790610949),
        ("2026-09-28T17:55:49+02", 1790610949),
        ("2026-09-28T14:25:49-01:30", 1790610949),
        ("2026-09-28T15:55:49.5-00:00", 1790610949),
        ("2000-02-29T12:00:00Z", 951825600),
        ("2000-03-01T00:00:00Z", 951868800),
        ("2100-03-01T00:00:00Z", 4107542400),
        ("1969-12-31T23:59:59Z", -1),
        ("1900-01-01T00:00:00Z", -2208988800),
    ];
    for (text, epoch) in cases {
        assert_eq!(board_date_parse(text), Some(epoch), "{text}");
    }
}

#[test]
fn board_date_parse_rejects_what_is_not_a_timestamp() {
    // The C's NULL input has no counterpart.
    let bad = [
        "",
        "2026-09-28",
        "2026-09-28T",
        "2026-09-28T15:55:49",
        "2026-09-28T15:55:49 Z",
        "2026-09-28T15:55:49Zx",
        "2026-9-28T15:55:49Z",
        "26-09-28T15:55:49Z",
        "2026/09/28T15:55:49Z",
        "2026-09-28X15:55:49Z",
        "2026-09-28T15-55-49Z",
        "2026-09-28T15:55:4Z",
        "2026-09-28T15:55:49.Z",
        "2026-09-28T15:55:49+2",
        "2026-09-28T15:55:49+02:0",
        "2026-00-28T15:55:49Z",
        "2026-13-28T15:55:49Z",
        "2026-09-00T15:55:49Z",
        "2026-09-32T15:55:49Z",
        "2026-09-28T24:00:00Z",
        "2026-09-28T15:60:00Z",
        "2026-09-28T15:55:61Z",
        "Mon, 28 Sep 2026 15:55:49 GMT",
    ];
    for b in bad {
        assert_eq!(board_date_parse(b), None, "read {b}");
    }
    assert_eq!(board_date_parse("2026-12-31T23:59:60Z"), Some(1798761600));
    // A leap second is read, landing on the next minute.
    assert_eq!(board_date_parse("2016-12-31T23:59:60Z"), Some(1483228800));
}

// MARK: - From tests/core_tests.c

#[test]
fn transcript_deduplicates_sorts_and_advances_unknown_events() {
    let events = parse(
        r#"[{"seq":3,"kind":"future_event"},{"seq":1,"kind":"user","text":"Hi"},{"seq":2,"kind":"text","text":"Hello"},{"seq":2,"kind":"text","text":"Hello"}]"#,
    );
    let mut t = Transcript::new();
    t.append(&events);
    t.append(&events);
    assert_eq!(t.events.iter().map(|e| e.seq).collect::<Vec<_>>(), [1, 2, 3]);
    assert_eq!(t.cursor, 3);
    assert_eq!(t.events.iter().filter(|e| e.visible()).count(), 2);
    t.append(&Json::array());
    assert_eq!(t.cursor, 3);
    assert_eq!(Transcript::new().cursor, 0);
}

#[test]
fn setup_events_are_shown_and_status_hidden() {
    let events = parse(
        r#"[{"seq":1,"kind":"setup","text":"SQLSTATE[HY000] Connection refused"},{"seq":2,"kind":"status","status":"failed"},{"seq":3,"kind":"text","text":"Done"}]"#,
    );
    let mut t = Transcript::new();
    t.append(&events);
    assert!(t.events[0].visible() && !t.events[1].visible() && t.events[2].visible());
}

#[test]
fn optional_fields_and_unknown_statuses_do_not_break_decoding() {
    let j = parse(r#"{"session":{"id":"x","status":"future","title":null,"model":null,"unknown":true},"events":null}"#);
    let s = Session::parse(j.get("session")).unwrap();
    assert_eq!(s.display_title(), "New conversation");
    assert!(!s.is_active());
    assert!(j.get("events").is_null());
}

#[test]
fn session_finds_its_pull_request() {
    let cases = [
        (r#"{"id":"s","status":"idle"}"#, 0),
        (r#"{"id":"s","status":"idle","prStatus":null,"startedOnPr":null}"#, 0),
        (r#"{"id":"s","status":"idle","startedOnPr":4}"#, 4),
        (r#"{"id":"s","status":"idle","prStatus":{"number":9,"state":"open"},"startedOnPr":4}"#, 9),
    ];
    for (text, expected) in cases {
        assert_eq!(session_of(text).pull_number(), expected, "{text}");
    }
}

#[test]
fn runtime_catalog_resolves_choices_per_model() {
    let c = RuntimeCatalog::parse(&parse(concat!(
        r#"{"default":{"providerId":2,"model":"opus","effort":"high"},"providers":[{"id":1,"label":"Codex","available":false,"models":[{"id":"gpt","label":"gpt","efforts":["low"],"defaultEffort":"low"}],"defaultModel":"gpt"},"#,
        r#"{"id":2,"label":"Claude","available":true,"models":[{"id":"sonnet","label":"Sonnet","efforts":["low","medium"],"defaultEffort":"medium"},{"id":"opus","label":"opus","efforts":["low","high"],"defaultEffort":"high"}],"defaultModel":"opus","future":1}]}"#
    )))
    .unwrap();
    let def = c.default.clone().unwrap();
    assert_eq!(def, choice(2, Some("opus"), Some("high")));
    assert_eq!(c.choice(2, None).unwrap(), choice(2, Some("opus"), Some("high")));
    let ch = c.choice(2, Some("sonnet")).unwrap();
    assert_eq!(ch, choice(2, Some("sonnet"), Some("medium")));
    assert_eq!(c.efforts(&ch), ["low", "medium"]);
    assert_eq!(c.choice(2, Some("gone")).unwrap().model.as_deref(), Some("opus"));
    assert!(c.choice(9, None).is_none());
    assert_eq!(c.first_available().unwrap().provider_id, 2);
    assert_eq!(c.label(&def), "Claude \u{B7} opus");
    let args = def.arguments();
    assert_eq!(args.get("provider").num_or(0.0), 2.0);
    assert!(args.get("providerId").is_null());
    assert_eq!(args.get("model").str(), Some("opus"));
    assert_eq!(args.get("effort").str(), Some("high"));
    assert_eq!(choice(3, None, None).arguments().count(), 1);
    assert_eq!(RuntimeCatalog::parse(&c.to_json()).unwrap().providers.len(), 2);
    let c = RuntimeCatalog::parse(&parse(r#"{"default":null,"providers":[]}"#)).unwrap();
    assert!(c.default.is_none());
    assert!(c.first_available().is_none());
}

#[test]
fn pull_file_pages_pin_later_pages_to_the_first_revision() {
    let first = parse(
        r#"{"pr":{"number":7,"headSha":"h1","baseSha":"b1","body":"Why"},"files":[{"filename":"src/a.js","previousFilename":null,"status":"modified","additions":3,"deletions":1,"patch":"@@ -1 +1 @@","url":"https://github.com/o/r/blob/x/src/a.js"}],"nextPage":2,"truncated":false}"#,
    );
    let second = parse(
        r#"{"pr":{"number":7,"headSha":"h1","baseSha":"b1"},"files":[{"filename":"src/a.js"},{"filename":"logo.png","status":"added","patch":null}],"nextPage":null}"#,
    );
    let mut list = PullFileList::new();
    let args = list.arguments(Some("o/r"), 7).unwrap();
    assert!(args.count() == 2 && args.get("pr").num_or(0.0) == 7.0);
    list.append(&PullFilesPage::parse(&first).unwrap());
    let args = list.arguments(Some("o/r"), 7).unwrap();
    assert_eq!(args.get("page").num_or(0.0), 2.0);
    assert_eq!(args.get("headSha").str(), Some("h1"));
    assert_eq!(args.get("baseSha").str(), Some("b1"));
    list.append(&PullFilesPage::parse(&second).unwrap());
    assert_eq!(list.files.len(), 2);
    assert_eq!(list.files[0].filename, "src/a.js");
    assert_eq!(list.files[1].filename, "logo.png");
    assert_eq!(list.pr.get("body").str(), Some("Why"));
    assert!(list.arguments(Some("o/r"), 7).is_none());
    assert!(!list.truncated);
}

#[test]
fn saved_pull_files_are_kept_only_for_the_same_revision() {
    let mut list = PullFileList::new();
    let p = PullFilesPage::parse(&parse(
        r#"{"pr":{"headSha":"h1","baseSha":"b1","body":"Old"},"files":[{"filename":"a"},{"filename":"b"}],"nextPage":null}"#,
    ))
    .unwrap();
    list.append(&p);
    let mut saved = PullFileList::parse(&list.to_json()).unwrap();
    assert!(saved.files.len() == 2 && saved.next_page == 0);
    let p = PullFilesPage::parse(&parse(r#"{"pr":{"headSha":"h1","baseSha":"b1","body":"New"},"files":[{"filename":"a"}],"nextPage":2}"#)).unwrap();
    assert!(saved.confirm(&p));
    assert_eq!(saved.pr.get("body").str(), Some("New"));
    assert!(saved.files.len() == 2 && saved.next_page == 0);
    let p = PullFilesPage::parse(&parse(r#"{"pr":{"headSha":"h2","baseSha":"b1"},"files":[],"nextPage":null}"#)).unwrap();
    assert!(!saved.confirm(&p));
    let p = PullFilesPage::parse(&parse(r#"{"pr":{"headSha":"h1","baseSha":"b2"},"files":[],"nextPage":null}"#)).unwrap();
    assert!(!saved.confirm(&p));
    let mut empty = PullFileList::new();
    let p = PullFilesPage::parse(&parse(r#"{"pr":{},"files":[],"nextPage":null}"#)).unwrap();
    assert!(!empty.confirm(&p));
}

// MARK: - From tests/core_contract_tests.c

const OCTOBER_CATALOG: &str = include_str!("fixtures/october-2026/catalog.json");

#[test]
fn final_catalog_permissions_and_absent_routes() {
    let j = parse(OCTOBER_CATALOG.trim());
    let routes = routes_parse(&j).unwrap();
    assert_eq!(j.get("x-core-commit").str(), Some("8079fcd341e87dba7ede9b8a9a6a534c5f8338cb"));
    let permissions = ["read", "manage", "admin"];
    for (i, r) in routes.iter().enumerate() {
        let admin = r.path.starts_with("/settings/") || r.path.starts_with("/mail/") || r.path.starts_with("/slack/") || r.path == "/usage/all";
        let expected = if admin { "admin" } else if r.method == "GET" { "read" } else { "manage" };
        assert_eq!(r.access, expected, "{} {}", r.method, r.path);
        for (p, perm) in permissions.iter().enumerate() {
            let allowed = if admin { p == 2 } else { r.method == "GET" || p >= 1 };
            assert_eq!(routes_allow(&routes, &r.method, &r.path, Some(perm)), allowed, "{} {} {perm}", r.method, r.path);
            assert!(!routes_allow(&[], &r.method, &r.path, Some(perm)));
        }
        assert!(!routes_allow(&routes, &r.method, &r.path, Some("owner")));
        // Removing just this operation must gate it even when adjacent operations remain.
        let without: Vec<Route> = routes.iter().enumerate().filter(|(k, _)| *k != i).map(|(_, r)| r.clone()).collect();
        assert!(!routes_allow(&without, &r.method, &r.path, Some("admin")), "{} {}", r.method, r.path);
    }
    assert!(routes_allow(&routes, "GET", "mail/accounts/4/messages/msg%2F1", Some("admin")));
    assert!(!routes_allow(&routes, "POST", "mail/messages", Some("admin")));
    assert!(!routes_allow(&routes, "POST", "mail/accounts/4/messages/msg/read", Some("admin")));
    assert!(routes_allow(&routes, "GET", "slack/workspaces/1/conversations/C1/threads/123.456", Some("admin")));
    assert!(!routes_allow(&routes, "GET", "slack/workspaces/1/events", Some("manage")));
    assert!(routes_allow(&routes, "GET", "repo/archive", Some("read")));
    // Archive transport remains deliberately disabled.
    assert!(briareus_core::api::api_route("repo_archive").is_none());
    let back = routes_parse(&routes_json(&routes)).unwrap();
    assert_eq!(back, routes);
}

const CLAUDE_EVENTS: &str = concat!(
    r#"[{"seq":1,"kind":"result","costUsd":0.04,"durationMs":9000,"isError":false},"#,
    r#"{"seq":2,"kind":"result","costUsd":0.25,"isError":false},"#,
    r#"{"seq":3,"kind":"result","costUsd":0.25,"isError":false},"#,
    r#"{"seq":4,"kind":"btw_answer","id":"fork","text":"ok","costUsd":0.02},"#,
    r#"{"seq":5,"kind":"result","costUsd":0,"isError":true},"#,
    r#"{"seq":6,"kind":"result","costUsd":null,"isError":true},"#,
    r#"{"seq":7,"kind":"future_event","text":"CLI extension","future":{"kept":true}}]"#
);

const CODEX_SESSIONS: &str = concat!(
    r#"[{"id":"parent","status":"idle","provider":"codex","costUsd":null,"#,
    r#""usage":{"sessions":1,"costUsd":1.25,"estimatedCostUsd":0.25,"estimatedTurns":1,"unpricedTurns":2},"#,
    r#""absorbedCostUsd":1,"absorbedSessions":1,"absorbedEstimatedCostUsd":0.25,"absorbedEstimatedTurns":1,"absorbedUnpricedTurns":2},"#,
    r#"{"id":"unpriced","status":"idle","provider":"codex","costUsd":null,"#,
    r#""usage":{"sessions":0,"costUsd":null,"estimatedCostUsd":null,"unpricedTurns":1}},"#,
    r#"{"id":"old-server","status":"idle","provider":"claude","costUsd":0.04}]"#
);

const CODEX_EVENT: &str = r#"{"seq":8,"kind":"result","costUsd":1.25,"costEstimated":true,"isError":false}"#;

const RUNTIMES: &str = concat!(
    r#"{"default":{"providerId":2,"model":"gpt-5.6-sol","effort":"high"},"providers":["#,
    r#"{"id":1,"label":"Claude","available":true,"defaultModel":"claude-opus-5","models":["#,
    r#"{"id":"claude-opus-5","label":"Opus","efforts":["high"],"defaultEffort":"high"}]},"#,
    r#"{"id":2,"label":"Codex","available":true,"defaultModel":"gpt-5.6-sol","models":["#,
    r#"{"id":"gpt-5.6-sol","label":"Codex","efforts":["low","high"],"defaultEffort":"high"}]}]}"#
);

#[test]
fn claude_turn_costs_and_future_events_round_trip() {
    let costs = [0.04, 0.25, 0.25, 0.02, 0.0];
    let j = parse(CLAUDE_EVENTS);
    let mut t = Transcript::new();
    t.append(&j);
    t.append(&j);
    assert_eq!(t.events.len(), 7);
    assert_eq!(t.cursor, 7);
    for (e, cost) in t.events.iter().zip(costs) {
        assert!(e.has_cost);
        assert!((e.cost_usd - cost).abs() < 1e-12);
        assert!(e.visible());
    }
    assert_eq!(t.events[3].kind(), Some("btw_answer"));
    assert_eq!(t.events[3].detail(), Some("ok"));
    assert!(!t.events[5].has_cost);
    assert_eq!(t.events[5].is_error, 1);
    assert!(t.events[6].visible());
    let saved = t.to_json();
    assert!(saved.equal(&j));
    let mut back = Transcript::new();
    back.append(&saved);
    assert_eq!(back.events.len(), 7);
    assert_eq!(back.cursor, 7);
    assert!(!back.events[5].has_cost);
}

#[test]
fn codex_server_rollup_preserves_absorbed_estimates_and_refresh() {
    let j = parse(CODEX_SESSIONS);
    let mut sessions = sessions_parse(&j).unwrap();
    assert_eq!(sessions.len(), 3);
    let u = sessions[0].raw.get("usage");
    assert!(sessions[0].raw.get("costUsd").is_null());
    assert!((u.get("costUsd").num_or(0.0) - 1.25).abs() < 1e-12);
    assert!((u.get("estimatedCostUsd").num_or(0.0) - 0.25).abs() < 1e-12);
    assert_eq!(u.get("sessions").int_or(0), 1);
    assert_eq!(u.get("unpricedTurns").int_or(0), 2);
    assert!(sessions[1].raw.get("usage").get("costUsd").is_null());
    assert!(sessions[2].raw.get("usage").is_null());
    assert!(sessions_json(&sessions).equal(&j));
    // A refreshed total replaces the cached server answer, without adding its estimate again.
    let mut next = j.at(0).clone();
    let mut next_usage = next.get("usage").clone();
    next_usage.set_num("costUsd", 1.5);
    next.set("usage", next_usage);
    let refreshed = Session::parse(&next).unwrap();
    sessions[0] = refreshed.clone();
    assert_eq!(sessions[0].raw.get("usage").get("costUsd").num_or(0.0), 1.5);
    let j = parse(CODEX_EVENT);
    let e = Event::parse(&j).unwrap();
    assert!(e.has_cost);
    assert_eq!(e.cost_usd, 1.25);
    assert!(e.visible());
    assert!(e.raw.get("costEstimated").bool_is(true));
    assert!(e.raw.equal(&j));
}

#[test]
fn session_stream_distinguishes_numbered_transcript_lines_from_snapshots() {
    let line = parse(r#"{"seq":42,"kind":"text","text":"Incremental reply"}"#);
    let Some(SessionEvent::Transcript(event)) = SessionEvent::parse("message", &line) else {
        panic!("a numbered transcript line");
    };
    assert_eq!(event.seq, 42);
    assert_eq!(event.text(), Some("Incremental reply"));
    let snapshot = parse(r#"{"id":"s1","status":"idle"}"#);
    let Some(SessionEvent::Snapshot(session)) = SessionEvent::parse("session", &snapshot) else {
        panic!("an unnumbered session snapshot");
    };
    assert_eq!((session.id(), session.status()), ("s1", "idle"));
    assert!(SessionEvent::parse("message", &parse(r#"{"kind":"text"}"#)).is_none());
    assert!(SessionEvent::parse("message", &parse(r#"{"kind":"text","seq":0}"#)).is_none());
    assert!(SessionEvent::parse("session", &line).is_none());
    assert!(SessionEvent::parse("session.deleted", &snapshot).is_none());
}

#[test]
fn provider_choices_survive_catalog_round_trip() {
    let c = RuntimeCatalog::parse(&parse(RUNTIMES)).unwrap();
    assert_eq!(c.providers.len(), 2);
    let mut ch = c.choice(2, Some("gpt-5.6-sol")).unwrap();
    assert_eq!(ch, choice(2, Some("gpt-5.6-sol"), Some("high")));
    // Preserve an offered effort that differs from the model's default.
    ch.effort = Some("low".into());
    let mut back = RuntimeCatalog::parse(&c.to_json()).unwrap();
    assert_eq!(back.offered(&ch).unwrap(), choice(2, Some("gpt-5.6-sol"), Some("low")));
    // A provider removed/disabled by a refreshed server is no longer startable.
    back.providers[1].available = 0;
    assert!(back.offered(&ch).is_none());
}
