//! Port of tests/core_ci_tests.c.

mod c_header;

use briareus_core::Json;
use briareus_core::ci::*;
use briareus_core::json::NULL;

fn parse(text: &str) -> Json {
    Json::parse_str(text).expect("valid JSON")
}

#[test]
fn ci_query_window() {
    let q = ci_query(7, 1793188800000.0, true, Some("acme/shop"), Some("feature/a b"));
    assert_eq!(q["kind"].str(), Some("status"));
    assert_eq!(q["repo"].str(), Some("acme/shop"));
    assert_eq!(q["branch"].str(), Some("feature/a b"));
    assert_eq!(q["since"].num_or(0.0), 1792584000000.0);
    let page = ci_runs_query(&q, 50);
    assert_eq!(page["offset"].int_or(0), 50);
    assert_eq!(page["limit"].int_or(0), 50);
    assert!(q["until"].equal(&page["until"]));
    assert!(q["offset"].is_null());
    let q = ci_query(30, 1793188800000.0, false, Some(""), None);
    assert!(q["repo"].is_null());
    assert!(q["branch"].is_null());
    assert_eq!(q["kind"].str(), Some("check_run"));
}

#[test]
fn ci_response_validation() {
    let bad = [
        "{}",
        r#"{"totals":{},"daily":[],"repositories":[]}"#,
        r#"{"totals":{},"daily":[{}],"repositories":[],"checks":[]}"#,
        r#"{"totals":{},"daily":[],"repositories":{},"checks":[]}"#,
    ];
    for b in bad {
        assert!(ci_stats_parse(&parse(b)).is_none(), "{b}");
    }
    let copy = ci_stats_parse(&parse(
        r#"{"totals":{"total":0,"successRate":null},"daily":[],"repositories":[],"checks":[]}"#,
    ))
    .unwrap();
    assert_eq!(ci_metric_text(&copy["totals"], "total"), "0");
    assert_eq!(ci_metric_text(&copy["totals"], "successRate"), "Unknown");
    let pages = [
        "{}",
        r#"{"runs":[],"nextOffset":50}"#,
        r#"{"runs":[{}]}"#,
        r#"{"runs":[{"id":1,"name":"Build","repo":"a/b","status":"completed"}],"nextOffset":50}"#,
        r#"{"runs":[{"id":null,"name":"Build"}]}"#,
        r#"{"runs":[{"id":"2","name":"Build"}]}"#,
    ];
    for p in pages {
        assert!(ci_page_parse(&parse(p), 50).is_none(), "{p}");
    }
    assert!(ci_page_parse(&parse(pages[3]), 0).is_some());
    assert!(ci_page_parse(&parse(r#"{"runs":[],"nextOffset":null,"truncated":true}"#), 0).is_some());
    let mut j = parse(r#"{"runs":[{"id":"a","name":"Build","repo":"a/b","status":"queued"}],"nextOffset":100001}"#);
    assert!(ci_page_parse(&j, 0).is_none());
    j.set_num("nextOffset", 1.5);
    assert!(ci_page_parse(&j, 0).is_none());
    j.remove("nextOffset");
    assert!(ci_page_parse(&j, 0).is_some());
}

#[test]
fn ci_states_and_unknown_metrics() {
    let mut j = Json::object();
    assert_eq!(ci_run_state(&j), "Running");
    j.set("status", "completed");
    let values = [
        "success",
        "failure",
        "error",
        "timed_out",
        "startup_failure",
        "action_required",
        "cancelled",
        "skipped",
        "neutral",
        "new",
    ];
    let expected = ["Passed", "Failed", "Failed", "Failed", "Failed", "Failed", "Cancelled", "Skipped", "Skipped", "Other"];
    for (v, e) in values.iter().zip(expected) {
        j.set("conclusion", *v);
        assert_eq!(ci_run_state(&j), e);
    }
    j.set_num("successRate", 0.92);
    assert_eq!(ci_metric_text(&j, "successRate"), "92%");
    j.set_num("successRate", 2.0);
    assert_eq!(ci_metric_text(&j, "successRate"), "Unknown");
    j.set_num("avgDurationMs", 1234.0);
    assert_eq!(ci_metric_text(&j, "avgDurationMs"), "1.2 s");
    j.set_num("total", -1.0);
    assert_eq!(ci_metric_text(&j, "total"), "Unknown");
    assert!(ci_run_meta(&j).contains("branch unknown"));
    j.set("repo", "acme/shop");
    j.set("branch", "main");
    j.set("headSha", "abcdef12345");
    j.set_num("durationMs", 0.0);
    j.set_num("runAt", 1793188800000.0);
    let meta = ci_run_meta(&j);
    assert!(meta.contains("acme/shop \u{b7} main \u{b7} abcdef1 \u{b7} 0.0 s"), "{meta}");
    assert!(meta.contains("2026-10-28 12:00 UTC"), "{meta}");
}

#[test]
fn ci_clear_filters_never_narrows_the_window() {
    assert!(!ci_filtered(30, false, None, None));
    assert!(!ci_filtered(30, false, Some(""), Some("")));
    assert!(ci_filtered(30, false, Some("acme/shop"), None));
    assert!(ci_filtered(30, false, None, Some("main")));
    assert!(ci_filtered(30, true, None, None));
    assert!(ci_filtered(7, false, None, None));
    // A longer window is kept, so it alone is not a filter to clear.
    assert!(!ci_filtered(90, false, None, None));
    assert!(ci_filtered(90, true, Some("acme/shop"), Some("main")));
    assert_eq!(ci_cleared_days(7), 30);
    assert_eq!(ci_cleared_days(30), 30);
    assert_eq!(ci_cleared_days(90), 90);
    let answers = [r#"{"totals":{"total":0}}"#, r#"{"totals":{"total":3}}"#, r#"{"totals":{"total":null}}"#, r#"{"totals":{}}"#];
    let empty = [true, false, false, false];
    for (a, e) in answers.iter().zip(empty) {
        assert_eq!(ci_stats_empty(&parse(a)), e, "{a}");
    }
    assert!(!ci_stats_empty(&NULL));
}

#[test]
fn ci_retry_reads_only_the_failed_page() {
    // Nothing failed: Load more follows the next page and there is nothing to retry.
    assert_eq!(ci_retry_offset(false, true, 50), -1);
    assert!(ci_can_load_more(false, 50));
    assert!(!ci_can_load_more(false, -1));
    // A failed first page lists nothing, so Retry reads it again.
    assert_eq!(ci_retry_offset(true, false, -1), 0);
    assert!(!ci_can_load_more(true, -1));
    // A failed later page keeps the runs and its offset; Retry replaces Load more.
    assert_eq!(ci_retry_offset(true, true, 50), 50);
    assert!(!ci_can_load_more(true, 50));
    assert_eq!(ci_retry_offset(true, true, -1), -1);
}

#[test]
fn ci_fixtures_validate() {
    // The shared fixtures (used by the C app previews) are valid answers.
    let stats = parse(&c_header::macro_text(c_header::CI_H, "CI_STATS_FIXTURE"));
    let stats = ci_stats_parse(&stats).unwrap();
    assert_eq!(ci_metric_text(&stats["totals"], "successRate"), "80%");
    assert_eq!(ci_metric_text(&stats["totals"], "avgDurationMs"), "12.4 s");
    assert!(!ci_stats_empty(&stats));
    let runs = parse(&c_header::macro_text(c_header::CI_H, "CI_RUNS_FIXTURE"));
    let runs = ci_page_parse(&runs, 0).unwrap();
    assert_eq!(ci_run_state(&runs["runs"][0]), "Failed");
}
