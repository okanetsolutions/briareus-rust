//! Port of tests/core_server_stats_tests.c.

mod c_header;

use briareus_core::Json;
use briareus_core::api::{ApiClient, ServerAddress, StubTransport};
use briareus_core::models::Session;
use briareus_core::server_stats::*;
use briareus_core::stats::*;

fn parse(text: &str) -> Json {
    Json::parse_str(text).expect("valid JSON")
}
fn fixture(name: &str) -> Json {
    parse(&c_header::macro_text(c_header::STATS_SERVER_H, name))
}

#[test]
fn server_endpoint_fixture_derives_machine_process_disk_and_history_views() {
    let s = server_stats_parse(&fixture("SERVER_STATS_FIXTURE")).unwrap();
    assert_eq!(s.host.cpus.value, 4.0);
    assert_eq!(s.heap_used.value, 10.0);
    assert_eq!(s.heap_total.value, 20.0);
    assert_eq!(s.node.as_deref(), Some("22.1.0"));
    assert_eq!(s.sessions.processes.value, 7.0);
    assert_eq!(s.at_ms.value, 2000.0);
    assert_eq!(s.disks.len(), 2);
    let tiles = server_stats_tiles(&s);
    assert_eq!(tiles[0].value, "80%");
    assert_eq!(tiles[0].fraction.value, 0.8);
    assert_eq!(tiles[1].value, "950 B");
    assert_eq!(tiles[1].fraction.value, 0.95);
    assert_eq!(tiles[2].value, "3.80");
    assert_eq!(tiles[2].fraction.value, 0.95);
    assert_eq!(tiles[3].value, "1d 1h");
    assert_eq!(tiles[4].value, "40%");
    assert_eq!(tiles[4].fraction.value, 0.1);
    assert_eq!(tiles[5].value, "2");
    assert_eq!(tiles[5].fraction.value, 0.3);
    let tile = server_stats_disk_tile(&s.disks[1]);
    assert_eq!(tile.label, "Files and recordings");
    assert_eq!(tile.value, "10 B");
    assert_eq!(tile.fraction.value, 0.1);
    assert_eq!(s.lines[0].valid_count, 1);
    assert!(!s.lines[0].points[0].number.present);
    assert_eq!(s.lines[1].points[0].number.value, 10.0);
    assert_eq!(s.lines[1].points[1].number.value, 20.0);
    assert_eq!(s.lines[2].latest.value, 950.0);
    assert_eq!(s.lines[3].latest.value, 310.0);
    assert_eq!(s.lines[1].gap_ms, 20000.0);
    let copy = stats_series_copy(&s.lines[1]);
    assert!(!std::ptr::eq(copy.points.as_ptr(), s.lines[1].points.as_ptr()));
    assert_eq!(copy.count(), 2);
    assert_eq!(copy.latest.value, 20.0);
    assert_eq!(stats_uptime(StatNumber::known(3720.0)), "1h 2m");
    assert_eq!(stats_uptime(StatNumber::known(40.0)), "40s");
    assert_eq!(stats_uptime(StatNumber::known(60.0)), "1m");
    assert_eq!(stats_uptime(StatNumber::known(f64::NAN)), "\u{2014}");
    assert_eq!(stats_uptime(StatNumber::NONE), "\u{2014}");
    assert_eq!(stats_age(StatNumber::known(1000.0), 41.0), "sample age 40s");
    assert_eq!(stats_age(StatNumber::known(1000.0), 0.0), "sample age unavailable");
}

#[test]
fn server_partial_and_malformed_metrics_preserve_gaps_zeros_raw_values_and_gauges() {
    for i in ["null", "{}", r#"{"host":{},"process":{},"sessions":{},"disks":[],"history":null}"#] {
        assert!(server_stats_parse(&parse(i)).is_none(), "{i}");
    }
    let mut j = parse(concat!(
        r#"{"host":{"memoryBytes":10,"freeMemoryBytes":20},"process":{},"sessions":{},"#,
        r#""disks":[{},false,{"label":"custom","totalBytes":10,"freeBytes":1,"usedBytes":-1}],"history":[]}"#
    ));
    let s = server_stats_parse(&j).unwrap();
    assert_eq!(s.disks.len(), 1);
    assert!(!s.disks[0].used.present);
    let tiles = server_stats_tiles(&s);
    assert_eq!(tiles[1].value, "\u{2014}");
    assert_eq!(tiles[5].value, "\u{2014}");
    assert_eq!(s.lines[0].count(), 0);
    {
        let host = j.get_mut("host").unwrap();
        host.set_num("cpuPercent", f64::INFINITY);
        host.set_num("uptimeSeconds", -1.0);
        host.set_num("memoryBytes", f64::NAN);
        host.set_num("cpus", 0.0);
    }
    let s = server_stats_parse(&j).unwrap();
    assert!(!s.cpu.present && !s.uptime.present && !s.host.memory.present);
    let s = server_stats_parse(&parse(concat!(
        r#"{"host":{"cpus":4,"memoryBytes":1000},"process":{"cpuPercent":800},"sessions":{"open":0},"disks":[],"history":["#,
        r#"{"at":4000000,"cpuPercent":800,"memoryBytes":0},{"at":4000000,"cpuPercent":800},{"at":3900000,"cpuPercent":-1,"freeMemoryBytes":2000},"#,
        r#"{"at":1000},{"at":0},{"at":1.5},{"at":null}]}"#
    )))
    .unwrap();
    assert_eq!(s.lines[0].count(), 2);
    assert_eq!(s.lines[0].first_ms, 3900000.0);
    assert!(!s.lines[1].points[0].number.present);
    assert_eq!(s.lines[1].latest.value, 200.0);
    assert!(!s.lines[2].latest.present);
    assert!(s.open_sessions.present);
    assert_eq!(s.open_sessions.value, 0.0);
    let tiles = server_stats_tiles(&s);
    assert_eq!(tiles[4].value, "800%");
    assert_eq!(tiles[4].fraction.value, 1.0);
    assert_eq!(tiles[5].value, "0");
}

#[test]
fn server_and_session_history_gaps_follow_sampling_cadence_independently_of_polling_limits() {
    let hosts = [
        r#"{"intervalMs":500}"#,
        r#"{"intervalMs":10000}"#,
        r#"{"intervalMs":3000000000}"#,
        "{}",
        r#"{"intervalMs":null}"#,
        r#"{"intervalMs":0}"#,
        r#"{"intervalMs":-1}"#,
        r#"{"intervalMs":1.5}"#,
        r#"{"intervalMs":"500"}"#,
    ];
    let gaps = [1000.0, 20000.0, 6000000000.0, 10000.0, 10000.0, 10000.0, 10000.0, 10000.0, 10000.0];
    for (i, (h, gap)) in hosts.iter().zip(gaps).enumerate() {
        let mut j = parse(concat!(
            r#"{"process":{},"sessions":{},"disks":[],"stats":{"sessionId":"s1"},"history":["#,
            r#"{"at":1000,"hostCpuPercent":20,"cpuPercent":10,"memoryBytes":10},"#,
            r#"{"at":4000,"hostCpuPercent":30,"cpuPercent":20,"memoryBytes":20}]}"#
        ));
        j.set("host", parse(h));
        let server = server_stats_parse(&j).unwrap();
        let session = session_stats_parse(&j, "s1").unwrap();
        for line in &server.lines {
            assert_eq!(line.gap_ms, gap, "{h}");
        }
        for unit in [StatsUnit::Percent, StatsUnit::Bytes] {
            let line = session_stats_series(&session, unit);
            assert_eq!(line.gap_ms, gap, "{h}");
            assert_eq!(line.valid_count, 2);
            if i == 0 {
                assert!(line.points[1].at_ms - line.points[0].at_ms > line.gap_ms);
            }
        }
        if i == 0 {
            assert_eq!(stats_poll_ms(Some(&server.host)), 2000);
            assert_eq!(stats_poll_ms(Some(&session.host)), 2000);
            let line = &server.lines[0];
            assert!(line.points[1].at_ms - line.points[0].at_ms > line.gap_ms);
        }
    }
}

#[test]
fn open_resources_sort_busiest_with_stable_ties_and_retain_saved_navigation_identity() {
    let known = [
        Session { raw: parse(r#"{"id":"c","title":"Fix build","repo":"one/repo","status":"idle"}"#) },
        Session { raw: parse(r#"{"id":"c","title":"Duplicate","repo":"wrong/repo"}"#) },
    ];
    let s = open_stats_parse(&fixture("OPEN_STATS_FIXTURE"), &known).unwrap();
    let ids: Vec<&str> = s.items.iter().map(|r| r.id.as_str()).collect();
    assert_eq!(ids, ["c", "a", "b"]);
    assert_eq!(s.items[0].record.display_title(), "Fix build");
    assert_eq!(s.items[0].record.repo(), Some("one/repo"));
    assert_eq!(s.items[1].record.id(), "a");
    assert_eq!(s.items[1].record.display_title(), "a");
    assert!(s.items[1].record.raw["repo"].is_null());
    assert!(!s.items[2].figures.cpu.present);
    assert_eq!(s.at_ms.value, 2000.0);
    let s = open_stats_parse(
        &parse(concat!(
            r#"{"host":{},"sessions":[{"sessionId":"z","cpuPercent":0},{"sessionId":"d","cpuPercent":0},"#,
            r#"{"sessionId":"z","cpuPercent":9},{"sessionId":"n","cpuPercent":-1}]}"#
        )),
        &[],
    )
    .unwrap();
    assert_eq!(s.items.len(), 3);
    assert_eq!(s.items[0].id, "d");
    assert_eq!(s.items[1].id, "z");
    assert!(s.items[0].figures.cpu.present);
    assert!(!s.items[2].figures.cpu.present);
    assert_eq!(open_stats_parse(&parse(r#"{"host":{},"sessions":[]}"#), &[]).unwrap().items.len(), 0);
    assert!(open_stats_parse(&parse(r#"{"host":{}}"#), &[]).is_none());
}

#[test]
fn server_resources_named_reads_use_exact_api_wire_routes() {
    let address = ServerAddress::parse("https://example.com").unwrap();
    let client = ApiClient::new(&address, "brm_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa").unwrap();
    let stub = StubTransport::new();
    client.set_transport(stub.clone());
    stub.json(200, "{}");
    let routes = [
        ("server_stats", "https://example.com/api/v1/stats/server"),
        ("sessions_stats", "https://example.com/api/v1/stats/sessions"),
    ];
    for (op, url) in routes {
        assert!(client.call(op, &Json::object(), 0).is_ok(), "{op}");
        let state = stub.state();
        assert_eq!(state.last_method.as_deref(), Some("GET"));
        assert_eq!(state.last_url.as_deref(), Some(url));
    }
}
