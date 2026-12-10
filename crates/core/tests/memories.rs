use briareus_core::json::Json;
use briareus_core::memories::{MemoryHealth, memory_list};

fn json(text: &str) -> Json {
    Json::parse_str(text).unwrap()
}

#[test]
fn reads_project_memory_rows() {
    let result = json(r#"{"memories":[
        {"id":3000000001,"repo":"org/repo","name":"ci-setup","type":"reference","description":"CI notes",
         "body":"Run tests on Windows.\nUse Clippy.","jobId":null,"createdAt":"2026-12-09T12:00:00.000Z"},
        {"id":2,"repo":"org/repo","name":"defaults","body":"An older memory"},
        {"name":"missing-id"}
    ]}"#);
    let rows = memory_list(&result).unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].id, 3_000_000_001);
    assert_eq!(rows[0].repo, "org/repo");
    assert_eq!(rows[0].content.name, "ci-setup");
    assert_eq!(rows[0].content.kind, "reference");
    assert_eq!(rows[0].content.description, "CI notes");
    assert_eq!(rows[0].content.body, "Run tests on Windows.\nUse Clippy.");
    assert_eq!(rows[1].content.kind, "project");
    assert!(rows[1].content.description.is_empty());
    assert!(memory_list(&json(r#"{"memories":[]}"#)).unwrap().is_empty());
    assert!(memory_list(&json(r#"{"memories":{}}"#)).is_none());
}

#[test]
fn reads_health_policy_revisions_and_duplicate_pairs() {
    let result = json(r#"{"memories":[
        {"id":7,"repo":"org/repo","name":"one","type":"project","description":"","body":"Text",
         "archived":false,"verifiedAt":"2026-10-09T12:00:00.000Z","revision":"rev-one","needsVerification":false},
        {"id":8,"repo":"org/repo","name":"two","type":"feedback","description":"","body":"Other",
         "archived":false,"verifiedAt":null,"revision":"rev-two","needsVerification":true},
        {"id":9,"repo":"org/repo","name":"old","type":"project","description":"","body":"Old text",
         "archived":true,"verifiedAt":null,"revision":"rev-old","needsVerification":true}
    ],"duplicates":[{"ids":[7,8],"similarity":0.75},{"ids":[9],"similarity":1}]}"#);
    let report = MemoryHealth::parse(&result).unwrap();
    assert_eq!(report.memories.len(), 3);
    assert_eq!(report.memories[0].memory.id, 7);
    assert_eq!(report.memories[0].verified_at.as_deref(), Some("2026-10-09T12:00:00.000Z"));
    assert_eq!(report.memories[0].revision, "rev-one");
    assert!(!report.memories[0].needs_verification);
    assert!(!report.memories[1].archived);
    assert!(report.memories[1].needs_verification);
    assert_eq!(report.memories[1].verified_at, None);
    assert!(report.memories[2].archived);
    assert_eq!(report.duplicates.len(), 1);
    assert_eq!(report.duplicates[0].ids, [7, 8]);
    assert_eq!(report.duplicates[0].similarity, 0.75);
    assert!(MemoryHealth::parse(&json(r#"{"memories":[],"duplicates":[]}"#)).unwrap().duplicates.is_empty());
    assert!(MemoryHealth::parse(&json(r#"{"memories":[]}"#)).is_none());
}
