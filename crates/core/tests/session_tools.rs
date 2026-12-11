use briareus_core::json::Json;
use briareus_core::session_tools::{AlarmSchedule, PublishedFile, RecoveryReport, SideAnswer, TaskHistory, alarms_parse};

fn json(value: &str) -> Json {
    Json::parse_str(value).unwrap()
}

#[test]
fn session_tools_parse_side_answers_and_published_files() {
    let answer = SideAnswer::parse(&json(r#"{"id":"q1","text":"Model unavailable","isError":true,"costUsd":0.12}"#)).unwrap();
    assert_eq!(answer.id, "q1");
    assert_eq!(answer.text, "Model unavailable");
    assert!(answer.is_error);
    assert!(!SideAnswer::parse(&json(r#"{"id":"q2","text":"An answer","isError":false}"#)).unwrap().is_error);
    assert!(SideAnswer::parse(&json(r#"{"text":"Missing ID"}"#)).is_none());

    let file = PublishedFile::parse(&json(r#"{"name":"report.txt","size":7,"url":"https://example.net/download"}"#)).unwrap();
    assert_eq!(file.name, "report.txt");
    assert_eq!(file.url, "https://example.net/download");
    assert!(PublishedFile::parse(&json(r#"{"name":"report.txt","url":""}"#)).is_none());
}

#[test]
fn session_tools_parse_alarms_and_encode_both_schedule_types() {
    let once = json(r#"{"type":"once","at":"2027-03-15T09:30:00-04:00"}"#);
    let daily = json(r#"{"type":"daily","time":"09:30","timeZone":"America/Caracas"}"#);
    assert_eq!(AlarmSchedule::from_input("2027-03-15T09:30:00-04:00", false).unwrap().json(), once);
    assert_eq!(AlarmSchedule::from_input(" 09:30  America/Caracas ", true).unwrap().json(), daily);
    assert!(AlarmSchedule::from_input("09:30", true).is_none());
    assert!(AlarmSchedule::from_input("09:30 America/Caracas extra", true).is_none());
    let list = alarms_parse(&json(r#"{"alarms":[
        {"id":"a1","prompt":"Check CI","schedule":{"type":"once","at":"2027-03-15T09:30:00-04:00"},"enabled":false},
        {"id":"a2","prompt":"Send report","schedule":{"type":"daily","time":"09:30","timeZone":"America/Caracas"},"enabled":true,"pendingAt":"2027-03-15T13:30:00Z"}
    ]}"#)).unwrap();
    assert_eq!(list.len(), 2);
    assert_eq!(list[0].id, "a1");
    assert_eq!(list[0].prompt, "Check CI");
    assert!(!list[0].enabled);
    assert_eq!(list[0].schedule.json(), once);
    assert_eq!(list[1].schedule.json(), daily);
    assert!(list[1].enabled);
    assert_eq!(list[1].pending_at.as_deref(), Some("2027-03-15T13:30:00Z"));
    assert!(alarms_parse(&json(r#"{"alarms":[]}"#)).unwrap().is_empty());
    assert!(alarms_parse(&Json::Null).is_none());
}

#[test]
fn session_tools_parse_recovery_and_task_history() {
    let mut value = json(r#"{"id":"s1","status":"interrupted","expectedBranch":"work","branch":"work","head":"abc",
        "changes":" M src/main.rs","reason":"Workspace is prepared","canResume":true,"fingerprint":"report-1"}"#);
    let report = RecoveryReport::parse(&value).unwrap();
    assert_eq!(report.expected_branch.as_deref(), Some("work"));
    assert_eq!(report.branch.as_deref(), Some("work"));
    assert_eq!(report.head.as_deref(), Some("abc"));
    assert_eq!(report.changes, " M src/main.rs");
    assert_eq!(report.reason, "Workspace is prepared");
    assert_eq!(report.resume_fingerprint.as_deref(), Some("report-1"));
    value.set_bool("canResume", false);
    assert!(RecoveryReport::parse(&value).unwrap().resume_fingerprint.is_none());
    value.set_bool("canResume", true);
    value.remove("fingerprint");
    assert!(RecoveryReport::parse(&value).unwrap().resume_fingerprint.is_none());

    let history = TaskHistory::parse(&json(r#"{"root":{"id":"s1"},"sessions":[
        {"id":"s1","title":"Initial conversation","status":"closed","conversationAvailable":false},
        {"id":"s2","title":"","status":"running","conversationAvailable":true}
    ],"usage":{"costUsd":2.25}}"#)).unwrap();
    assert_eq!(history.sessions.len(), 2);
    assert_eq!(history.sessions[0].title, "Initial conversation");
    assert_eq!(history.sessions[0].status, "closed");
    assert_eq!(history.sessions[1].title, "s2");
    assert_eq!(history.cost_usd, Some(2.25));
    assert_eq!(TaskHistory::parse(&json(r#"{"sessions":[],"usage":{"costUsd":null}}"#)).unwrap().cost_usd, None);
    assert!(TaskHistory::parse(&Json::Null).is_none());
}
