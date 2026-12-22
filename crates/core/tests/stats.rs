//! Port of tests/core_stats_tests.c.

use briareus_core::stats::*;

fn known(n: f64) -> StatNumber {
    StatNumber::known(n)
}

#[test]
fn cpu_share_scales_one_core_percent_to_the_whole_machine() {
    let figures = ProcessStats { cpu: known(150.0), ..Default::default() };
    let host = |cpus| StatsHost { cpus, ..Default::default() };
    assert_eq!(stats_cpu_share(&figures, &host(known(4.0))).value, 0.375);
    assert!(!stats_cpu_share(&figures, &host(known(0.0))).present);
    assert!(!stats_cpu_share(&figures, &host(StatNumber::NONE)).present);
    assert!(!stats_cpu_share(&ProcessStats::default(), &host(known(4.0))).present);
}

#[test]
fn resource_units_tones_and_polling_reject_unsafe_values() {
    assert_eq!(stats_bytes(known(0.0)), "0 B");
    assert_eq!(stats_bytes(known(512.0)), "512 B");
    assert_eq!(stats_bytes(known(1536.0)), "1.5 KB");
    assert_eq!(stats_bytes(known(24.0 * 1024.0 * 1024.0 * 1024.0)), "24 GB");
    assert_eq!(stats_bytes(StatNumber::NONE), "\u{2014}");
    assert_eq!(stats_bytes(known(f64::INFINITY)), "\u{2014}");
    assert_eq!(stats_percent(known(0.4)), "0.4%");
    assert_eq!(stats_percent(known(0.96)), "1%");
    assert_eq!(stats_percent(known(f64::NAN)), "\u{2014}");
    assert_eq!(stats_percent(known(-1.0)), "\u{2014}");
    assert_eq!(stats_count(known(4.0)), "4");
    assert_eq!(stats_count(StatNumber::NONE), "\u{2014}");
    assert_eq!(stats_time(known(3600000.0)), "01:00 UTC");
    assert_eq!(stats_time(StatNumber::NONE), "unavailable");
    assert_eq!(stats_tone(StatNumber::NONE), StatTone::Muted);
    assert_eq!(stats_tone(known(0.0)), StatTone::Ok);
    assert_eq!(stats_tone(known(0.749)), StatTone::Ok);
    assert_eq!(stats_tone(known(0.75)), StatTone::Warn);
    assert_eq!(stats_tone(known(0.9)), StatTone::Danger);
    assert!(!stats_share(known(f64::NAN), known(10.0)).present);
    assert!(!stats_share(known(1.0), known(f64::INFINITY)).present);
    assert!(!stats_share(StatNumber::NONE, known(10.0)).present);
    assert_eq!(stats_share(known(100.0), known(10.0)).value, 1.0);
    let mut host = StatsHost::default();
    assert_eq!(stats_poll_ms(None), 5000);
    assert_eq!(stats_poll_ms(Some(&host)), 5000);
    host.interval_ms = known(100.0);
    assert_eq!(stats_poll_ms(Some(&host)), 2000);
    host.interval_ms = known(10000.0);
    assert_eq!(stats_poll_ms(Some(&host)), 10000);
    host.interval_ms = known(1e20);
    assert_eq!(stats_poll_ms(Some(&host)), i32::MAX);
    assert_eq!(stats_retry_deadline(100.0, 0.0, 1, -1.0), 102.0);
    assert_eq!(stats_retry_deadline(100.0, 0.0, 9, -1.0), 160.0);
    assert_eq!(stats_retry_deadline(100.0, 300.0, 2, 0.0), 300.0);
    assert_eq!(stats_retry_deadline(100.0, 0.0, 1, 5.5), 106.0);
    assert_eq!(stats_retry_deadline(100.0, 0.0, 1, 3000000.0), 3000100.0);
}
