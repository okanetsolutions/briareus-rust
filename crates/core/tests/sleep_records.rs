//! Port of tests/core_sleep_records_tests.c: the sleep wall's session registry keeps active, recent and displayed
//! records, chooses fair victims, restores bounded sequence watermarks, and paces refreshes.

use briareus_core::json::Json;
use briareus_core::models::Session;
use briareus_core::sleep::*;
use briareus_core::sleep_records::*;

fn row(n: i32, status: &str) -> Session {
    let mut raw = Json::object();
    raw.set_str("id", Some(&format!("s{n}")));
    raw.set_str("repo", Some("o/r"));
    raw.set_str("status", Some(status));
    Session { raw }
}

#[test]
fn full_watermark_cache_restores_an_evicted_identity_before_saving_the_next_victim() {
    let mut r = SleepRecords::default();
    let mut wall = SleepWall::default();
    for k in 0..128 {
        let s = row(k, "running");
        if let Some(at) = r.put(&s, &wall, false) {
            r.items[at].cursor = 20 + k;
        }
        if k < 4 {
            sleep_assign(&mut wall, &s, k as u64, false);
        }
    }
    for k in 0..128 {
        let s = row(1000 + k, "running");
        if let Some(at) = r.put(&s, &wall, true) {
            r.items[at].cursor = 1000 + k;
        }
    }
    assert_eq!(r.marks.len(), 128);
    let at = r.put(&row(4, "running"), &wall, true).unwrap();
    assert_eq!(r.items[at].cursor, 24);
}

#[test]
fn registry_retains_active_recent_and_displayed_records_from_newest_first_archive() {
    let mut r = SleepRecords::default();
    let mut wall = SleepWall::default();
    for k in 0..220 {
        let mut s = row(k, if k < 5 { "running" } else { "closed" });
        s.raw.set_str("createdAt", Some(&format!("2026-10-29T10:{:02}:{:02}Z", (219 - k) / 60, (219 - k) % 60)));
        let at = r.put(&s, &wall, false);
        if k < 4 {
            sleep_assign(&mut wall, &s, 1000 + k as u64, false);
        }
        if k == 4
            && let Some(at) = at
        {
            r.items[at].cursor = 42;
            r.touch(at);
        }
    }
    assert_eq!(r.items.len(), 128);
    for k in 0..5 {
        assert!(r.find(&format!("s{k}")).is_some());
    }
    assert!(r.find("s127").is_some());
    assert_eq!(r.find("s219"), None);
    let fifth = r.find("s4").unwrap();
    assert_eq!(r.items[fifth].cursor, 42);
    let mut old = row(4, "running");
    old.raw.set_str("updatedAt", Some("2026-10-29T11:00:00Z"));
    assert!(r.put(&old, &wall, false).is_some());
    old.raw.set_str("updatedAt", Some("2026-10-29T09:00:00Z"));
    assert_eq!(r.put(&old, &wall, false), None);
}

#[test]
fn registry_chooses_fair_victims_and_restores_bounded_sequence_watermarks() {
    let mut r = SleepRecords::default();
    let mut wall = SleepWall::default();
    for k in 0..128 {
        let s = row(k, "running");
        if let Some(at) = r.put(&s, &wall, false) {
            r.items[at].cursor = 20 + k;
        }
        if k < 4 {
            sleep_assign(&mut wall, &s, k as u64, false);
        }
    }
    let first = r.put(&row(1000, "running"), &wall, true);
    assert_eq!(r.find("s4"), None);
    let second = r.put(&row(4, "running"), &wall, true);
    assert_ne!(first, second);
    let second = second.unwrap();
    assert_eq!(r.items[second].cursor, 24);
    let id = r.items[second].session.id().to_string();
    r.delete(&id);
    if let Some(second) = r.put(&row(4, "running"), &wall, true) {
        assert_eq!(r.items[second].cursor, 0);
    }
    for k in 0..300 {
        if let Some(at) = r.put(&row(2000 + k, "running"), &wall, true) {
            r.items[at].cursor = 1000 + k;
        }
        assert!(r.items.len() <= 128);
        assert!(r.marks.len() <= 128);
    }
    for k in 0..4 {
        assert!(r.find(&format!("s{k}")).is_some());
    }
    r.clear();
    assert_eq!(r.items.len(), 0);
    assert_eq!(r.marks.len(), 0);
}

#[test]
fn unknown_hints_and_stale_snapshot_retries_share_bounded_pacing() {
    let mut r = SleepRefresh::default();
    assert!(sleep_refresh_due(&r, 100));
    sleep_refresh_started(&mut r, 100);
    for t in (101..30100).step_by(100) {
        sleep_refresh_hint(&mut r, t);
        assert!(!sleep_refresh_due(&r, t));
    }
    assert!(sleep_refresh_due(&r, 30100));
    sleep_refresh_started(&mut r, 30100);
    sleep_refresh_finished(&mut r, 30200, false);
    assert_eq!(r.not_before, 60200);
    sleep_refresh_hint(&mut r, 31000);
    assert!(!sleep_refresh_due(&r, 60199));
    assert!(sleep_refresh_due(&r, 60200));
    sleep_refresh_started(&mut r, 60200);
    sleep_refresh_finished(&mut r, 60300, false);
    assert_eq!(r.not_before, 120300);
    sleep_refresh_hint(&mut r, 90000);
    assert!(!sleep_refresh_due(&r, 120299));
    assert!(sleep_refresh_due(&r, 120300));
    sleep_refresh_started(&mut r, 120300);
    sleep_refresh_finished(&mut r, 120400, true);
    assert_eq!(r.failures, 0);
    sleep_refresh_finished(&mut r, 120500, false);
    assert_eq!(r.not_before, 150500);
}
