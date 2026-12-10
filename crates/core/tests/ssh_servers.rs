//! Port of tests/core_ssh_servers_tests.c.

use briareus_core::Json;
use briareus_core::json::NULL;
use briareus_core::models::projects_parse;
use briareus_core::ssh_servers::*;
use briareus_core::stats::{StatNumber, StatsUnit};

#[test]
fn ssh_global_folders_preserve_registry_and_sidebar_order_and_filter_all_search_fields() {
    let projects =
        projects_parse(&Json::parse_str(r#"[{"repo":"z/repo","label":"First project"},{"repo":"a/repo","label":"Second"}]"#).unwrap())
            .unwrap();
    let rows = Json::parse_str(concat!(
        r#"[{"repo":"a/repo","host":"prod.example"},{"label":"Unassigned"},{"repo":"z/repo","username":"DEPLOY"},"#,
        r#"{"repo":"other/z"},{"repo":"other/a"},{"repo":"z/repo","label":"Staging"}]"#
    ))
    .unwrap();
    let f = ssh_server_folders(&rows, &projects, Some("  "));
    assert_eq!(f.count(), 5);
    let repos: Vec<&str> = f.items().iter().map(|x| x["repo"].str().unwrap()).collect();
    assert_eq!(repos, ["z/repo", "a/repo", "other/a", "other/z", ""]);
    let indices = &f[0]["indices"];
    assert_eq!(indices.count(), 2);
    assert_eq!(indices[0].int_or(-1), 2);
    assert_eq!(indices[1].int_or(-1), 5);
    let queries = [" FIRST ", "Z/REPO", "deploy", "STAGING", "prod.EXAMPLE", "unassigned", "missing"];
    let counts = [2, 2, 1, 1, 1, 1, 0];
    for (q, n) in queries.iter().zip(counts) {
        let f = ssh_server_folders(&rows, &projects, Some(q));
        assert_eq!(f.count(), if n > 0 { 1 } else { 0 }, "{q}");
        if n > 0 {
            assert_eq!(f[0]["indices"].count(), n, "{q}");
        }
    }
    assert_eq!(ssh_server_folders(&NULL, &[], None).count(), 0);
}

#[test]
fn ssh_search_overrides_folds_without_mutating_them_and_identity_follows_registry_id() {
    let mut folds = Json::object();
    assert!(ssh_server_folder_open(&folds, "o/r", Some("")));
    ssh_server_folder_toggle(&mut folds, "o/r", Some(""));
    assert!(!ssh_server_folder_open(&folds, "o/r", Some("  ")));
    assert!(ssh_server_folder_open(&folds, "o/r", Some("match")));
    ssh_server_folder_toggle(&mut folds, "o/r", Some("match"));
    assert!(!ssh_server_folder_open(&folds, "o/r", Some("")));
    ssh_server_folder_toggle(&mut folds, "o/r", Some(""));
    assert!(ssh_server_folder_open(&folds, "o/r", Some("")));
    let mut row = Json::parse_str(r#"{"id":1729000000001,"repo":"one","host":"example","username":"deploy"}"#).unwrap();
    assert_eq!(ssh_server_key(&row), "ssh:1729000000001");
    row.set("repo", "two");
    assert_eq!(ssh_server_key(&row), "ssh:1729000000001");
    assert_eq!(ssh_server_name(&row), "deploy@example");
    row.set("label", "Production");
    assert_eq!(ssh_server_name(&row), "Production");
}

#[test]
fn ssh_resource_summary_parses_latest_metrics_and_freshness() {
    let answer = Json::parse_str(r#"{
        "intervalSeconds":60,"retentionHours":24,"servers":[
            {"id":1729000000001,"monitoringEnabled":true,"stale":false,"latest":{
                "at":1729000020000,"metrics":{
                    "cpu":{"usagePercent":0,"loadAverage":[1.25,0.8,0.5]},
                    "memory":{"usedPercent":64},"disks":[{"mount":"/data","usedPercent":81}]
                },"error":null
            }},
            {"id":2,"monitoringEnabled":false,"stale":true,"latest":null}
        ]
    }"#).unwrap();
    let reading = ssh_resource_reading(&answer["servers"][0]);
    assert!(reading.enabled);
    assert!(!reading.stale);
    let sample = reading.latest.unwrap();
    assert_eq!(sample.at_ms, StatNumber::known(1729000020000.0));
    assert_eq!(sample.error, None);
    assert_eq!(sample.cpu, StatNumber::known(0.0));
    assert_eq!(sample.memory, StatNumber::known(64.0));
    assert_eq!(sample.load, [1.25, 0.8, 0.5].map(StatNumber::known));
    assert_eq!(sample.disks, [("/data".into(), StatNumber::known(81.0))]);
    let reading = ssh_resource_reading(&answer["servers"][1]);
    assert!(!reading.enabled);
    assert!(reading.stale);
    assert!(reading.latest.is_none());
}

#[test]
fn ssh_resource_summary_keeps_the_error_from_a_failed_sample() {
    let row = Json::parse_str(r#"{"latest":{"at":1729000020000,"metrics":null,"error":"Sampling failed"}}"#).unwrap();
    let sample = ssh_resource_reading(&row).latest.unwrap();
    assert_eq!(sample.error.as_deref(), Some("Sampling failed"));
    assert_eq!(sample.cpu, StatNumber::NONE);
    assert_eq!(sample.memory, StatNumber::NONE);
}

#[test]
fn ssh_resource_history_uses_the_retained_window_and_leaves_missing_metrics_as_gaps() {
    let answer = Json::parse_str(r#"{
        "serverId":1729000000001,"intervalSeconds":60,"retentionHours":24,"from":1728913920000,"to":1729000320000,
        "samples":[
            {"at":1729000020000,"metrics":{"cpu":{"usagePercent":null,"loadAverage":[1.1]},"memory":{"usedPercent":60},"disks":[{"mount":"/","usedPercent":76}]},"error":null},
            {"at":1729000080000,"metrics":null,"error":"Sampling failed"},
            {"at":1729000260000,"metrics":{"cpu":{"usagePercent":32,"loadAverage":[1.3]},"memory":{"usedPercent":65},"disks":[{"mount":"/","usedPercent":82},{"mount":"/data","usedPercent":20}]},"error":null}
        ]
    }"#).unwrap();
    assert!(ssh_resource_history(&answer, 7.0).is_none());
    let lines = ssh_resource_history(&answer, 1729000000001.0).unwrap();
    assert_eq!(lines.len(), 5);
    let cpu = &lines[0].1;
    assert_eq!((cpu.first_ms, cpu.last_ms), (1728913920000.0, 1729000320000.0));
    assert!(cpu.gap_ms >= 60_000.0 && cpu.gap_ms < 120_000.0);
    assert_eq!(cpu.points[0].number, StatNumber::NONE);
    assert_eq!(cpu.points[1].number, StatNumber::NONE);
    assert_eq!(cpu.latest, StatNumber::known(32.0));
    assert_eq!(cpu.valid_count, 1);
    assert_eq!(lines[1].1.latest, StatNumber::known(65.0));
    assert_eq!(lines[2].1.unit, StatsUnit::Number);
    assert_eq!(lines[2].1.latest, StatNumber::known(1.3));
    assert_eq!(lines[3].0.as_deref(), Some("/"));
    assert_eq!(lines[3].1.latest, StatNumber::known(82.0));
    assert_eq!(lines[4].0.as_deref(), Some("/data"));
    assert_eq!(lines[4].1.points[0].number, StatNumber::NONE);
    assert_eq!(lines[4].1.latest, StatNumber::known(20.0));
}
