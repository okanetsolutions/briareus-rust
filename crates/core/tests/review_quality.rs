use briareus_core::Json;
use briareus_core::review_quality::{ReviewQuality, review_quality_parse};

#[test]
fn quality_reads_the_window_and_review_metrics() {
    let answer = Json::parse_str(r#"{
        "quality":{
            "since":"2026-11-10T12:00:00Z","until":"2026-12-10T12:00:00Z",
            "reviews":{"total":20},"rounds":{"perPull":{"1":5,"2":3,"3":2,"4+":1}},
            "dispositions":{"claims":14,"unruled":2,"byVerdict":{"fix":7,"optional":4,"dismiss":1}},
            "repeats":{"findings":15,"byReconciliation":{"adopted":2,"suppressed":3,"revisit":4}},
            "cost":{"usd":12.34,"estimated":true},
            "waiting":{"verdicts":{"medianMs":120000},"approvals":{"medianMs":null},"now":{"forApproval":{"count":8}}},
            "caveats":["Two reviews without a price"]
        }
    }"#).unwrap();
    assert_eq!(review_quality_parse(&answer), Some(ReviewQuality {
        since: "2026-11-10T12:00:00Z".into(), until: "2026-12-10T12:00:00Z".into(),
        reviews: 20, claims: 14, unruled: 2, verdicts: [7, 4, 1], rounds: [5, 3, 2, 1],
        findings: 15, repeats: [2, 3, 4], cost_usd: 12.34, cost_estimated: true,
        verdict_wait_ms: Some(120000.0), approval_wait_ms: None, waiting_for_approval: 8,
        caveats: vec!["Two reviews without a price".into()],
    }));
    assert!(review_quality_parse(&Json::object()).is_none());
}
