//! Port of tests/core_session_working_tests.c.

use briareus_core::Json;
use briareus_core::models::{Session, Transcript, sessions_json, sessions_parse};
use briareus_core::session_working::*;

fn append(t: &mut Transcript, text: &str) {
    t.append(&Json::parse_str(text).expect("valid JSON"));
}

fn running(tasks: Option<&str>) -> Session {
    let mut raw = Json::object();
    raw.set("id", "s1");
    raw.set("status", "running");
    if let Some(tasks) = tasks {
        raw.set("backgroundTasks", Json::parse_str(tasks).unwrap());
    }
    Session { raw }
}

#[test]
fn background_tasks_parse_tolerate_old_servers_and_survive_model_ownership() {
    let mut t = Transcript::new();
    append(&mut t, r#"[{"seq":1,"kind":"result"}]"#);
    let empty = [
        None,
        Some("null"),
        Some("{}"),
        Some("false"),
        Some("42"),
        Some("[]"),
        Some(r#"[null,3,{}, {"name":false}, {"name":""}, {"summary":"missing name"}]"#),
    ];
    for e in empty {
        assert_eq!(session_working_text(&running(e), &t, "Thinking").as_deref(), Some("Thinking\u{2026}"), "{e:?}");
    }
    let s = running(Some(r#"[{}, {"name":"Bash","summary":"sleep 120"}]"#));
    let task = background_task_parse(&s.raw["backgroundTasks"][1]).unwrap();
    assert_eq!(task.name, "Bash");
    assert_eq!(task.summary, Some("sleep 120"));
    assert_eq!(session_working_text(&s, &t, "Thinking").as_deref(), Some("Waiting on Bash: sleep 120\u{2026}"));
    let copy = s.clone();
    drop(s);
    assert_eq!(session_working_text(&copy, &t, "Working").as_deref(), Some("Waiting on Bash: sleep 120\u{2026}"));
    let saved = sessions_json(std::slice::from_ref(&copy));
    let restored = sessions_parse(&saved).unwrap();
    assert_eq!(restored.len(), 1);
    assert_eq!(session_working_text(&restored[0], &t, "Working").as_deref(), Some("Waiting on Bash: sleep 120\u{2026}"));
    for summary in ["null", "5", "\"\""] {
        let s = running(Some(&format!(r#"[{{"name":"Monitor","summary":{summary}}}]"#)));
        assert_eq!(session_working_text(&s, &t, "Working").as_deref(), Some("Waiting on Monitor\u{2026}"));
    }
    let s = running(Some(r#"[{"name":"Explore"}, {}, {"name":"general-purpose"}]"#));
    assert_eq!(session_working_text(&s, &t, "Working").as_deref(), Some("Waiting on 2 background tasks\u{2026}"));
}

#[test]
fn latest_result_ignores_housekeeping_but_resets_on_turn_activity() {
    let s = running(Some(r#"[{"name":"Bash"}]"#));
    let mut t = Transcript::new();
    assert!(!transcript_answered(&t));
    assert_eq!(session_working_text(&s, &t, "Working").as_deref(), Some("Working\u{2026}"));
    append(&mut t, r#"[{"seq":1,"kind":"text","text":"Launching"},{"seq":2,"kind":"tool"}]"#);
    assert!(!transcript_answered(&t));
    assert_eq!(session_working_text(&s, &t, "Thinking").as_deref(), Some("Thinking\u{2026}"));
    for reset in ["user", "text", "ask", "tool", "tool_error", "status"] {
        let mut t = Transcript::new();
        append(
            &mut t,
            r#"[{"seq":1,"kind":"result"},{"seq":2,"kind":"info","text":"PR #7 is open"},{"seq":3,"kind":"stderr"},{"seq":4,"kind":"info","text":"No word for 30 min"}]"#,
        );
        assert!(transcript_answered(&t));
        assert_eq!(session_working_text(&s, &t, "Working").as_deref(), Some("Waiting on Bash\u{2026}"));
        append(&mut t, &format!(r#"[{{"seq":5,"kind":"{reset}","status":"running"}},{{"seq":6,"kind":"stderr"}}]"#));
        assert!(!transcript_answered(&t), "{reset}");
        assert_eq!(session_working_text(&s, &t, "Working").as_deref(), Some("Working\u{2026}"));
        append(&mut t, r#"[{"seq":7,"kind":"result"}]"#);
        assert!(transcript_answered(&t));
        assert!(!transcript_answered(&Transcript::new()));
    }
}

#[test]
fn working_line_respects_question_startup_and_terminal_states() {
    let mut s = running(Some(r#"[{"name":"Bash"}]"#));
    let mut t = Transcript::new();
    append(&mut t, r#"[{"seq":1,"kind":"result"}]"#);
    for status in ["idle", "closed", "interrupted", "failed", "waiting", "unknown"] {
        s.raw.set("status", status);
        assert!(session_working_text(&s, &t, "Working").is_none(), "{status}");
    }
    s.raw.set("status", "queued");
    assert_eq!(session_working_text(&s, &t, "Working").as_deref(), Some("Queued\u{2026}"));
    for status in ["starting", "preparing"] {
        s.raw.set("status", status);
        assert_eq!(session_working_text(&s, &t, "Working").as_deref(), Some("Starting up\u{2026}"));
    }
    s.raw.set("status", "running");
    s.raw.set_bool("awaitingAnswer", true);
    assert!(session_working_text(&s, &t, "Working").is_none());
    s.raw.set_bool("awaitingAnswer", false);
    s.raw.remove("backgroundTasks");
    assert_eq!(session_working_text(&s, &t, "Thinking").as_deref(), Some("Thinking\u{2026}"));
}
