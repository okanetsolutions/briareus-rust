//! Port of tests/core_stats_tests.c.

mod c_header;

use briareus_core::Json;
use briareus_core::api::{ApiClient, ServerAddress, StubTransport};
use briareus_core::stats::*;

fn known(n: f64) -> StatNumber {
    StatNumber::known(n)
}
fn parse(text: &str) -> Json {
    Json::parse_str(text).expect("valid JSON")
}
fn fixture() -> String {
    c_header::macro_text(c_header::STATS_SESSION_H, "SESSION_STATS_FIXTURE")
}

#[test]
fn session_resource_fixture_derives_swift_tiles_roles_and_history() {
    let s = session_stats_parse(&parse(&fixture()), "s1").unwrap();
    assert!(s.open);
    assert!(s.at_ms.present);
    assert_eq!(s.at_ms.value, 1000.0);
    assert!(s.roles[STATS_AGENT] && !s.roles[STATS_SERVE] && s.roles[STATS_BROWSER]);
    assert!(!s.role[STATS_BROWSER].cpu.present);
    assert_eq!(s.history.len(), 2);
    assert_eq!(s.disk_at_ms.value, 900.0);
    assert_eq!(stats_poll_ms(Some(&s.host)), 5000);
    assert_eq!(stats_role_label(STATS_AGENT as i32), "Agent");
    assert_eq!(stats_role_label(-1), "");
    let tiles = session_stats_tiles(&s);
    assert_eq!(tiles[0].value, "200%");
    assert_eq!(tiles[0].fraction.value, 0.5);
    assert_eq!(tiles[1].fraction.value, 0.5);
    assert_eq!(tiles[2].value, "5");
    assert_eq!(tiles[3].value, "2.0 KB");
    assert!(tiles[2].detail.find("Agent").unwrap() < tiles[2].detail.find("Shared browser").unwrap());
    assert_eq!(stats_cpu_share(&s.role[STATS_AGENT], &s.host).value, 0.375);
    let cpu = session_stats_series(&s, StatsUnit::Percent);
    let memory = session_stats_series(&s, StatsUnit::Bytes);
    assert_eq!(cpu.count(), 2);
    assert_eq!(cpu.valid_count, 1);
    assert!(!cpu.points[0].number.present);
    assert_eq!(cpu.points[1].at_ms, 2000.0);
    assert_eq!(cpu.points[1].number.value, 50.0);
    assert_eq!(memory.valid_count, 2);
    assert_eq!(memory.latest.value, 20.0);
    assert_eq!(memory.maximum, 20.0);
    assert_eq!((cpu.first_ms, cpu.last_ms), (1000.0, 2000.0));
    assert_eq!(stats_axis(StatsUnit::Percent, cpu.latest), "50%");
    assert_eq!(stats_axis(StatsUnit::Bytes, memory.latest), "20 B");
}

#[test]
fn session_resources_distinguish_closed_malformed_unavailable_and_measured_zero() {
    let invalid = [
        "null",
        "{}",
        r#"{"host":{},"history":[]}"#,
        r#"{"host":{},"stats":false,"history":[]}"#,
        r#"{"host":{},"stats":{},"history":[]}"#,
        r#"{"host":{},"stats":{"sessionId":"other"},"history":[]}"#,
        r#"{"host":{},"stats":null,"history":{}}"#,
    ];
    for i in invalid {
        assert!(session_stats_parse(&parse(i), "s1").is_none(), "{i}");
    }
    let s = session_stats_parse(&parse(r#"{"host":{},"stats":null,"history":[{"at":1000,"cpuPercent":900}]}"#), "s1").unwrap();
    assert!(!s.open);
    assert!(s.history.is_empty());
    assert_eq!(session_stats_series(&s, StatsUnit::Percent).count(), 0);
    let mut j = parse(
        r#"{"host":{"cpus":0,"memoryBytes":0},"stats":{"sessionId":"s1","cpuPercent":0,"memoryBytes":0,"processes":0},"history":[]}"#,
    );
    let s = session_stats_parse(&j, "s1").unwrap();
    assert!(s.open);
    assert!(s.total.cpu.present && s.total.memory.present && s.total.processes.present);
    assert!(!stats_cpu_share(&s.total, &s.host).present);
    assert!(!stats_share(s.total.memory, s.host.memory).present);
    let tiles = session_stats_tiles(&s);
    assert_eq!(tiles[0].value, "0%");
    assert_eq!(tiles[1].value, "0 B");
    assert_eq!(tiles[2].value, "0");
    assert!(!tiles[3].fraction.present);
    assert!(!s.disk_bytes.present);
    {
        let raw = j.get_mut("stats").unwrap();
        raw.set_num("cpuPercent", f64::INFINITY);
        raw.set_num("memoryBytes", -1.0);
        raw.set_num("processes", 1.5);
        raw.set_num("at", 1e20);
        let mut disk = Json::object();
        disk.set_num("bytes", f64::NAN);
        disk.set_num("measuredAt", -2.0);
        raw.set("disk", disk);
    }
    {
        let host = j.get_mut("host").unwrap();
        host.set_num("cpus", f64::NAN);
        host.set_num("memoryBytes", 1e20);
    }
    let s = session_stats_parse(&j, "s1").unwrap();
    assert!(!s.total.cpu.present && !s.total.memory.present && !s.total.processes.present);
    assert!(!s.at_ms.present && !s.disk_bytes.present && !s.disk_at_ms.present);
    assert!(!s.host.cpus.present && !s.host.memory.present);
}

#[test]
fn resource_history_units_tones_and_polling_reject_unsafe_values() {
    let s = session_stats_parse(
        &parse(concat!(
            r#"{"host":{},"stats":{"sessionId":"s1","at":4000001},"history":["#,
            r#"{"at":4000000,"cpuPercent":-1,"memoryBytes":-1},{"at":4000000,"cpuPercent":30},"#,
            r#"{"at":3999000,"cpuPercent":0,"memoryBytes":0},{"at":1000,"cpuPercent":10},{"at":-10},{"at":null},{"at":1.5}]}"#
        )),
        "s1",
    )
    .unwrap();
    assert_eq!(s.history.len(), 2);
    assert_eq!(s.history[0].at_ms, 3999000.0);
    assert!(s.history[0].figures.cpu.present);
    assert_eq!(s.history[0].figures.cpu.value, 0.0);
    assert!(!s.history[1].figures.memory.present);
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
    assert_eq!(stats_processes(known(1.0), true), "1 process");
    assert_eq!(stats_processes(known(2.0), true), "2 processes");
    assert_eq!(stats_processes(StatNumber::NONE, false), "\u{2014}");
    assert_eq!(stats_processes(StatNumber::NONE, true), "Processes unavailable");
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

#[test]
fn session_resources_get_encodes_identity_and_rejects_missing_arguments() {
    let address = ServerAddress::parse("https://example.com").unwrap();
    let client = ApiClient::new(&address, "brm_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa").unwrap();
    let stub = StubTransport::new();
    client.set_transport(stub.clone());
    stub.json(200, &fixture());
    let mut args = Json::object();
    let error = client.call("session_stats", &args, 0).unwrap_err();
    assert_eq!(error.status, 400);
    assert_eq!(stub.state().calls, 0);
    args.set("sessionId", "a b/?");
    assert!(client.call("session_stats", &args, 0).is_ok());
    let state = stub.state();
    assert_eq!(state.calls, 1);
    assert_eq!(state.last_method.as_deref(), Some("GET"));
    assert_eq!(state.last_url.as_deref(), Some("https://example.com/api/v1/sessions/a%20b%2F%3F/stats"));
}
