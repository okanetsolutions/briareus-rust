//! Port of tests/core_session_overview_tests.c.

use briareus_core::Json;
use briareus_core::models::{Session, Transcript, sessions_parse};
use briareus_core::session_overview::*;

fn parse(text: &str) -> Json {
    Json::parse_str(text).expect("valid JSON")
}

#[test]
fn status_counts_and_sorts_top_level_session_states_with_question_precedence() {
    let raw = parse(concat!(
        "[",
        r#"{"id":"wait","status":"idle","awaitingAnswer":true,"endedAt":"2026-01-02T00:00:00Z","reviewTriage":{"findings":[]}},"#,
        r#"{"id":"held","status":"idle","reviewLoop":{"triage":{"findings":[]}},"createdAt":"2026-01-01T00:00:00Z"},"#,
        r#"{"id":"beta","status":"running","title":"beta","awaitingAnswer":true},"#,
        r#"{"id":"alpha","status":"preparing","title":"Alpha"},"#,
        r#"{"id":"ready","status":"idle","parentId":""},"#,
        r#"{"id":"failed","status":"failed"},{"id":"closed","status":"closed"},"#,
        r#"{"id":"child-wait","status":"idle","awaitingAnswer":true,"parentId":"wait"},"#,
        r#"{"id":"child-work","status":"running","parentId":"wait"},"#,
        r#"{"id":"child-ready","status":"idle","parentId":"wait"},"#,
        r#"{"id":"queued","status":"queued","title":"Zulu"},"#,
        r#"{"id":"starting","status":"starting","title":"Zulu"},"#,
        r#"{"id":"other","status":"interrupted"}]"#
    ));
    let items = sessions_parse(&raw).unwrap();
    assert_eq!(session_state(&items[0]), SessionState::Waiting);
    assert_eq!(session_state(&items[1]), SessionState::Ready);
    assert_eq!(session_state(&items[2]), SessionState::Working);
    assert_eq!(session_state(&items[4]), SessionState::Ready);
    assert_eq!(session_state(&items[5]), SessionState::Failed);
    assert_eq!(session_state(&items[6]), SessionState::Closed);
    assert_eq!(session_state(&items[12]), SessionState::Closed);
    let o = session_overview(&items);
    // A review round the server once held on the session (`reviewLoop`, `reviewTriage`) no longer asks for anything.
    assert_eq!(o.waiting.len(), 1);
    assert_eq!(o.working.len(), 4);
    assert_eq!(o.ready, 2);
    assert_eq!(items[o.waiting[0]].id(), "wait");
    let working: Vec<&str> = o.working.iter().map(|&i| items[i].id()).collect();
    assert_eq!(working, ["alpha", "beta", "queued", "starting"]);
    assert_eq!(session_state_label(SessionState::Waiting), "Needs your answer");
    assert_eq!(session_state_label(SessionState::Closed), "Closed");
    let o = session_overview(&[]);
    assert_eq!((o.waiting.len(), o.working.len(), o.ready), (0, 0, 0));
}

#[test]
fn status_pending_question_is_cleared_by_user_messages_and_reset_with_transcript() {
    let mut t = Transcript::new();
    assert!(transcript_pending_question(&t).is_none());
    t.append(&parse(
        r#"[{"seq":2,"kind":"ask","question":"Which?","options":[{"label":"A"},{"label":"B"},{},{}]},{"seq":3,"kind":"status","text":"idle"}]"#,
    ));
    let ask = transcript_pending_question(&t).expect("a pending question");
    assert_eq!(ask.seq, 2);
    assert_eq!(ask.question(), Some("Which?"));
    assert_eq!(ask.options().unwrap()[0]["label"].str(), Some("A"));
    let identity = ask.raw.clone();
    t.append(&parse(r#"[{"seq":4,"kind":"user","text":""}]"#));
    assert!(transcript_pending_question(&t).is_none());
    t.append(&parse(r#"[{"seq":5,"kind":"ask","text":"Which?"}]"#));
    let ask = transcript_pending_question(&t).unwrap();
    assert_eq!(ask.seq, 5);
    assert!(!identity.equal(&ask.raw));
    assert_eq!(ask.text(), Some("Which?"));
    let t = Transcript::new();
    assert!(transcript_pending_question(&t).is_none());

    let mut s = Session::parse(&parse(r#"{"id":"a","repo":"one","status":"idle","awaitingAnswer":true}"#)).unwrap();
    let identity = session_question_identity(&s);
    s.raw.set("endedAt", "2026-01-02T00:00:00Z");
    assert!(!identity.equal(&session_question_identity(&s)));
    s.raw.set("repo", "two");
    assert!(!identity.equal(&session_question_identity(&s)));
}
