use briareus_core::Json;
use briareus_core::pull_details::{PullCheck, PullCommit, pull_checks_parse, pull_commits_parse};

#[test]
fn checks_read_conclusions_durations_and_partial_warnings() {
    let answer = Json::parse_str(r#"{
        "checks":[
            {"name":"Windows","status":"completed","conclusion":"failure","failed":true,"url":"https://example.com/check",
             "startedAt":"2026-12-10T10:00:30Z","completedAt":"2026-12-10T10:02:00Z"},
            {"name":"Build","status":"in_progress","conclusion":null,"failed":false,"url":null,
             "startedAt":"2026-12-10T10:00:30Z","completedAt":null}
        ],
        "warnings":["Statuses unavailable"]
    }"#).unwrap();
    let checks = pull_checks_parse(&answer).unwrap();
    assert_eq!(checks.checks, [
        PullCheck {
            name: "Windows".into(), status: "completed".into(), conclusion: Some("failure".into()),
            failed: true, url: Some("https://example.com/check".into()), duration_seconds: Some(90),
        },
        PullCheck {
            name: "Build".into(), status: "in_progress".into(), conclusion: None, failed: false,
            url: None, duration_seconds: None,
        },
    ]);
    assert_eq!(checks.warnings, ["Statuses unavailable"]);
    assert!(pull_checks_parse(&Json::object()).is_none());
}

#[test]
fn commits_read_the_revision_and_the_next_page() {
    let answer = Json::parse_str(r#"{
        "pr":{"headSha":"abc","baseSha":"def"},"nextPage":2,
        "commits":[{"sha":"abcdef123","message":"Subject\n\nDetails","author":"ada",
                    "date":"1970-01-01T00:01:30Z","url":"https://example.com/commit"}]
    }"#).unwrap();
    let page = pull_commits_parse(&answer).unwrap();
    assert_eq!(page.commits, [PullCommit {
        sha: "abcdef123".into(), message: "Subject\n\nDetails".into(), author: "ada".into(),
        date: Some(90), url: Some("https://example.com/commit".into()),
    }]);
    assert_eq!(page.next_page, Some(2));
    assert_eq!(page.head_sha.as_deref(), Some("abc"));
    assert_eq!(page.base_sha.as_deref(), Some("def"));
    let last = Json::parse_str(r#"{"commits":[],"nextPage":null}"#).unwrap();
    assert_eq!(pull_commits_parse(&last).unwrap().next_page, None);
    assert!(pull_commits_parse(&Json::object()).is_none());
}
