//! Port of tests/core_ssh_servers_tests.c.

use briareus_core::Json;
use briareus_core::json::NULL;
use briareus_core::models::projects_parse;
use briareus_core::ssh_servers::*;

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
