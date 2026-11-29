//! Port of tests/core_usage_tests.c.

use briareus_core::Json;
use briareus_core::json::NULL;
use briareus_core::usage::*;

fn parse(text: &str) -> Json {
    Json::parse_str(text).expect("valid JSON")
}

#[test]
fn usage_comparison_preserves_its_window_and_elapsed_time_marker() {
    assert!(!usage_comparison(&NULL).present);
    assert!(!usage_comparison(&parse(r#"{"comparison":[]}"#)).present);
    let c = usage_comparison(&parse(r#"{"comparison":{"from":123000,"to":456000,"partial":true}}"#));
    assert!(c.present && c.partial_elapsed && !c.partial_cost);
    assert_eq!((c.from_ms, c.to_ms), (123000.0, 456000.0));
    let c = usage_comparison(&parse(r#"{"comparison":{"from":"bad","partial":"true"}}"#));
    assert!(c.present && !c.partial_elapsed);
    assert_eq!((c.from_ms, c.to_ms), (0.0, 0.0));
}

#[test]
fn usage_comparison_needs_numeric_values_in_both_windows() {
    let payloads = [
        r#"{"comparison":{}}"#,
        r#"{"costUsd":null,"totalTokens":"4","sessions":true,"comparison":{"costUsd":1,"totalTokens":2,"sessions":3}}"#,
        r#"{"costUsd":1,"totalTokens":2,"sessions":3,"comparison":{"costUsd":false,"totalTokens":null,"sessions":"3"}}"#,
    ];
    for p in payloads {
        let c = usage_comparison(&parse(p));
        for change in c.changes {
            assert_eq!(change.kind, UsageChangeKind::Unavailable, "{p}");
        }
    }
}

#[test]
fn usage_comparison_distinguishes_unchanged_zero_from_new_usage() {
    let c = usage_comparison(&parse(
        r#"{"costUsd":0,"totalTokens":120,"sessions":1,"comparison":{"costUsd":0,"totalTokens":0,"sessions":0}}"#,
    ));
    assert_eq!(c.changes[USAGE_COST].kind, UsageChangeKind::Unchanged);
    assert_eq!(c.changes[USAGE_TOKENS].kind, UsageChangeKind::New);
    assert_eq!(c.changes[USAGE_SESSIONS].kind, UsageChangeKind::New);
    assert_eq!(c.changes[USAGE_TOKENS].percent, 0.0);
}

#[test]
fn usage_comparison_computes_increases_decreases_and_unchanged_totals() {
    let mut usage = parse(
        r#"{"costUsd":15,"totalTokens":60,"sessions":3,"comparison":{"costUsd":10,"totalTokens":80,"sessions":3}}"#,
    );
    let c = usage_comparison(&usage);
    for change in c.changes {
        assert_eq!(change.kind, UsageChangeKind::Percent);
    }
    assert_eq!(c.changes[USAGE_COST].percent, 50.0);
    assert_eq!(c.changes[USAGE_TOKENS].percent, -25.0);
    assert_eq!(c.changes[USAGE_SESSIONS].percent, 0.0);
    usage.set_num("sessions", 0.0);
    assert_eq!(usage_comparison(&usage).changes[USAGE_SESSIONS].percent, -100.0);
}

#[test]
fn usage_comparison_marks_partial_pricing_in_either_window() {
    let mut usage = parse(r#"{"comparison":{}}"#);
    assert!(!usage_comparison(&usage).partial_cost);
    usage.set_num("unpricedTurns", 1.0);
    assert!(usage_comparison(&usage).partial_cost);
    usage.set_num("unpricedTurns", 0.0);
    let mut previous = Json::object();
    previous.set_num("unpricedTurns", 2.0);
    usage.set("comparison", previous);
    assert!(usage_comparison(&usage).partial_cost);
    usage.get_mut("comparison").unwrap().set_num("unpricedTurns", 0.0);
    assert!(!usage_comparison(&usage).partial_cost);
    usage.set("unpricedTurns", "1");
    assert!(!usage_comparison(&usage).partial_cost);
}

#[test]
fn usage_pricing_coverage_rounds_and_handles_empty_or_missing_counts() {
    let cases = [
        ("{}", 0, 0, 0),
        (r#"{"turns":0}"#, 0, 0, 0),
        (r#"{"turns":3,"unpricedTurns":1}"#, 3, 2, 67),
        (r#"{"turns":3,"unpricedTurns":2}"#, 3, 1, 33),
        (r#"{"turns":8,"unpricedTurns":7}"#, 8, 1, 13),
        (r#"{"turns":4,"unpricedTurns":4}"#, 4, 0, 0),
        (r#"{"turns":4}"#, 4, 4, 100),
        (r#"{"turns":"4","unpricedTurns":null}"#, 0, 0, 0),
        (r#"{"turns":4.5,"unpricedTurns":1.5}"#, 0, 0, 0),
    ];
    let missing = usage_pricing(&NULL);
    assert_eq!((missing.turns, missing.percent), (0, 0));
    for (payload, turns, priced, percent) in cases {
        let p = usage_pricing(&parse(payload));
        assert_eq!((p.turns, p.priced_turns, p.percent), (turns, priced, percent), "{payload}");
    }
}

#[test]
fn usage_custom_ranges_count_strict_gregorian_calendar_days_including_dst_and_leap_boundaries() {
    let cases = [
        ("2026-08-03", "2026-08-09", "2026-08-03", "2026-08-09"),
        ("2026-08-09", "2026-08-03", "2026-08-03", "2026-08-09"),
        ("2024-02-29", "2024-02-29", "2024-02-29", "2024-02-29"),
        ("2024-01-01", "2024-12-31", "2024-01-01", "2024-12-31"),
        ("2026-01-01", "2027-01-01", "2026-01-01", "2027-01-01"),
        ("2026-12-31", "2027-01-02", "2026-12-31", "2027-01-02"),
        ("2026-03-07", "2026-03-09", "2026-03-07", "2026-03-09"),
        ("2026-10-31", "2026-11-02", "2026-10-31", "2026-11-02"),
        ("2000-02-29", "2000-03-01", "2000-02-29", "2000-03-01"),
        ("0100-01-01", "0100-01-01", "0100-01-01", "0100-01-01"),
        ("9999-12-31", "9999-12-31", "9999-12-31", "9999-12-31"),
    ];
    for (a, b, from, to) in cases {
        assert_eq!(usage_range_make(a, b), Some(UsageRange::new(from, to)), "{a} {b}");
    }
    // NULL days have no counterpart: the arguments are `&str`.
    let invalid = [
        "2023-02-29",
        "1900-02-29",
        "2026-04-31",
        "2026-00-01",
        "2026-13-01",
        "2026-01-00",
        "2026-01-32",
        "2026-1-01",
        "2026-01-1",
        "2026-01-01x",
        "2026-01-01T00:00:00Z",
        "0000-01-01",
        "0099-12-31",
        "10000-01-01",
        "-001-01-01",
        "202a-01-01",
        "",
    ];
    for i in invalid {
        assert!(usage_range_make(i, "2026-01-01").is_none(), "{i}");
        assert!(usage_range_make("2026-01-01", i).is_none(), "{i}");
    }
    assert!(usage_range_make("2024-01-01", "2025-01-01").is_none());
    assert!(usage_range_make("2027-01-02", "2026-01-01").is_none());
    assert_eq!(usage_range_last_week("2024-03-02"), Some(UsageRange::new("2024-02-25", "2024-03-02")));
    assert_eq!(usage_range_last_week("2026-01-02").unwrap().from, "2025-12-27");
    assert_eq!(usage_range_last_week("2026-03-10").unwrap().from, "2026-03-04");
    assert!(usage_range_last_week("bad").is_none());
    assert!(usage_range_last_week("0100-01-01").is_none());
}

#[test]
fn usage_custom_queries_retain_dates_while_isolating_preset_caches_and_cancellation() {
    let mut w = UsageWindow::default();
    assert_eq!(usage_query_cache_key(&usage_window_args(&w)), Some("usage:month"));
    let r = UsageRange::new("2026-08-09", "2026-08-03");
    assert!(usage_window_set_range(&mut w, Some(&r)));
    assert_eq!(w.period, USAGE_CUSTOM);
    assert_eq!(w.range, UsageRange::new("2026-08-03", "2026-08-09"));
    let args = usage_window_args(&w);
    assert_eq!(args["period"].str(), Some("custom"));
    assert_eq!(args["from"].str(), Some("2026-08-03"));
    assert_eq!(args["to"].str(), Some("2026-08-09"));
    assert!(usage_query_cache_key(&args).is_none());
    let label = usage_window_label(&w);
    assert!(label.contains("2026-08-03") && label.contains("2026-08-09"));
    assert!(!usage_window_set_range(&mut w, None));
    assert!(!usage_window_set_period(&mut w, -1));
    assert!(!usage_window_set_period(&mut w, USAGE_CUSTOM));
    assert!(!usage_window_set_period(&mut w, USAGE_PERIOD_COUNT));
    assert!(!usage_window_set_range(&mut w, Some(&UsageRange::new("bad", "2026-08-03"))));
    assert_eq!(w.period, USAGE_CUSTOM);
    for i in 0..USAGE_CUSTOM {
        assert!(usage_window_set_period(&mut w, i));
        assert!(!usage_window_set_period(&mut w, i));
        let mut args = usage_window_args(&w);
        assert_eq!(args.count(), 1);
        assert!(usage_query_cache_key(&args).is_some());
        assert_eq!(args["period"].str(), Some(USAGE_PERIOD_IDS[i as usize]));
        assert_eq!(w.range.from, "2026-08-03");
        assert_eq!(usage_window_label(&w), USAGE_PERIOD_LABELS[i as usize]);
        args.set("account", "7");
        assert!(usage_query_cache_key(&args).is_none());
    }
    let r = w.range.clone();
    assert!(usage_window_set_range(&mut w, Some(&r)));
    assert_eq!(w.range.to, "2026-08-09");
    assert!(usage_window_set_range(&mut w, Some(&UsageRange::new("2024-02-29", "2024-02-29"))));
    assert_eq!(usage_window_label(&w), "2024-02-29");
    assert!(usage_query_cache_key(&NULL).is_none());
    assert!(usage_query_cache_key(&parse(r#"{"period":"invalid"}"#)).is_none());
}
