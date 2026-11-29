//! Port of tests/core_pull_attention_tests.c.

use briareus_core::Json;
use briareus_core::pull_attention::{PullAttentionKind, pull_attention_kind_title, pull_attention_parse};

#[test]
fn the_pull_request_items_are_kept_in_order() {
    let j = Json::parse_str(concat!(
        "{\"items\":[",
        "{\"id\":\"q1\",\"kind\":\"question\",\"repo\":\"o/r\",\"sessionId\":\"s\",\"title\":\"A question\"},",
        "{\"id\":\"a1\",\"kind\":\"review-approval\",\"repo\":\"o/r\",\"prNumber\":12,\"title\":\"Fix the guard\",\"summary\":\"High risk: 1 of 2 approvals\",\"href\":\"https://github.com/o/r/pull/12\",\"at\":\"2026-11-13T09:00:00Z\"},",
        "{\"id\":\"l1\",\"kind\":\"review-limit\",\"repo\":\"o/s\",\"prNumber\":4},",
        "{\"id\":\"s1\",\"kind\":\"review-status\",\"repo\":\"o/r\",\"prNumber\":7,\"title\":\"Docs\"},",
        "{\"id\":\"x1\",\"kind\":\"review-approval\",\"prNumber\":3},{\"id\":\"x2\",\"kind\":\"review-limit\",\"repo\":\"o/r\"},",
        "{\"id\":\"x3\",\"kind\":\"review-status\",\"repo\":\"o/r\",\"prNumber\":0}]}"
    ))
    .unwrap();
    let items = pull_attention_parse(&j).unwrap();
    assert_eq!(items.len(), 3);
    assert_eq!(items[0].kind, PullAttentionKind::Approval);
    assert_eq!(items[0].repo, "o/r");
    assert_eq!(items[0].number, 12);
    assert_eq!(items[0].title, "Fix the guard");
    assert_eq!(items[0].summary.as_deref(), Some("High risk: 1 of 2 approvals"));
    assert_eq!(items[0].href.as_deref(), Some("https://github.com/o/r/pull/12"));
    assert_eq!(items[0].at.as_deref(), Some("2026-11-13T09:00:00Z"));
    // A missing title names the pull request; a missing summary stays absent.
    assert_eq!(items[1].kind, PullAttentionKind::Limit);
    assert!(!items[1].title.is_empty());
    assert!(items[1].summary.is_none());
    assert_eq!(items[2].kind, PullAttentionKind::Status);
    assert_eq!(items[2].id, "s1");
    assert!(!pull_attention_kind_title(PullAttentionKind::Approval).is_empty());
    assert!(!pull_attention_kind_title(PullAttentionKind::Limit).is_empty());
    assert!(!pull_attention_kind_title(PullAttentionKind::Status).is_empty());
}

#[test]
fn an_answer_without_items_is_not_read() {
    assert!(pull_attention_parse(&Json::parse_str("{\"items\":null}").unwrap()).is_none());
    assert_eq!(pull_attention_parse(&Json::parse_str("{\"items\":[]}").unwrap()).unwrap().len(), 0);
    // The C's NULL answer is the shared null here.
    assert!(pull_attention_parse(&briareus_core::json::NULL).is_none());
}
