use briareus_core::Json;
use briareus_core::server_admin::{self, CiRates, Maintenance, ProjectRun, PromptTemplates, ShareKind};

fn json(text: &str) -> Json {
    Json::parse_str(text).expect("fixture JSON")
}

#[test]
fn sharing_reads_users_project_and_server_ids_and_the_selected_users() {
    let users = server_admin::users(&json(r#"{"users":[{"id":4,"name":"Lee","role":"member","disabled":true}]}"#)).unwrap();
    assert_eq!((users[0].id, users[0].name.as_str(), users[0].role.as_str(), users[0].disabled), (4, "Lee", "member", true));
    let projects = server_admin::share_resources(ShareKind::Project, &json(r#"{"projects":[{"id":8,"repo":"o/r"}],"defaults":{}}"#)).unwrap();
    let servers = server_admin::share_resources(ShareKind::SshServer, &json(r#"{"servers":[{"id":1791403200000,"host":"worker","label":"Build"}]}"#)).unwrap();
    assert_eq!((projects[0].id.as_str(), projects[0].label.as_str()), ("8", "o/r"));
    let server = &servers[0];
    assert_eq!((server.id.as_str(), server.label.as_str()), ("1791403200000", "Build"));
    let shares = json(r#"{"shares":[{"kind":"sshServer","id":"1791403200000","userId":4},{"kind":"project","id":"8","userId":7}]}"#);
    assert_eq!(server.shared_users(&shares).unwrap(), vec![4]);
    assert_eq!(projects[0].shared_users(&shares).unwrap(), vec![7]);
    assert!(server.shared_users(&json("{}")).is_none());
    assert!(server.saved_users(&json(r#"{"kind":"project","id":"8","userIds":[4]}"#)).is_none());
    assert_eq!(server.saved_users(&json(r#"{"kind":"sshServer","id":"1791403200000","userIds":[]}"#)).unwrap(), Vec::<i32>::new());
}

#[test]
fn maintenance_reads_drain_readiness_active_sessions_and_ssh_count() {
    let state = Maintenance::parse(&json(r#"{"draining":true,"ready":false,"active":[{"id":"s-1","title":"Build","status":"waiting on a question"}],"sshRunning":2}"#)).unwrap();
    assert!(state.draining && !state.ready);
    assert_eq!(state.active[0].title, "Build");
    assert_eq!(state.active[0].status, "waiting on a question");
    assert_eq!(state.ssh_running, 2);
    assert!(Maintenance::parse(&json(r#"{"draining":true}"#)).is_none());
}

#[test]
fn templates_read_a_list_then_a_single_saved_row_and_resolve_built_ins() {
    let settings = PromptTemplates::parse(&json(r#"{
        "templates":[{"id":1,"values":{"review":"Override"}}],"defaults":{"values":{}},
        "catalog":[{"id":"review","label":"Review","hint":"Review hint","vars":[],"builtIn":"Review default"},
                   {"id":"test","label":"Test","hint":"","vars":[],"builtIn":"Test default"}]
    }"#)).unwrap();
    assert_eq!(settings.catalog[0].hint.as_deref(), Some("Review hint"));
    assert_eq!(settings.text(&settings.catalog[0]), "Override");
    assert_eq!(settings.text(&settings.catalog[1]), "Test default");
    let saved = server_admin::saved_templates(&json(r#"{"templates":{"id":1,"values":{"test":"Edited"}}}"#)).unwrap();
    assert_eq!(saved.get("test").str(), Some("Edited"));
    assert!(server_admin::saved_templates(&json(r#"{"templates":{"id":1}}"#)).is_none());
}

#[test]
fn ci_rates_keep_the_currency_zero_rates_and_exact_runner_group_names() {
    let rates = CiRates::parse(&json(r#"{"currency":"EUR","groups":{"Linux – x64":0.25,"Free":0}}"#)).unwrap();
    assert_eq!(rates.currency, "EUR");
    assert_eq!(rates.groups.get("Linux – x64").num(), Some(0.25));
    assert_eq!(rates.groups.get("Free").num(), Some(0.0));
    let stats = json(r#"{"runnerGroups":[{"runnerGroup":null},{"runnerGroup":"Linux – x64"},{"runnerGroup":"Unpriced"}]}"#);
    assert_eq!(server_admin::runner_groups(&stats).unwrap(), ["Linux – x64", "Unpriced"]);
    assert!(CiRates::parse(&json(r#"{"currency":"EUR","groups":[]}"#)).is_none());
}

#[test]
fn workspaces_read_idle_claimed_and_unreadable_slots_and_action_replies() {
    let slots = server_admin::workspaces(&json(r#"{"workspaces":[
        {"slot":"o__r__1","repo":"o/r","branch":"main","dirty":true,"setup":{},"vendor":true,"nodeModules":false,"claimedBy":null},
        {"slot":"o__r__2","repo":"o/r","branch":null,"dirty":null,"setup":null,"vendor":false,"nodeModules":true,
         "claimedBy":{"id":"s-2","title":""},"error":"Git status failed"}
    ]}"#)).unwrap();
    assert_eq!(slots[0].branch.as_deref(), Some("main"));
    assert!(slots[0].dirty && slots[0].setup_recorded && slots[0].vendor && !slots[0].node_modules);
    assert!(slots[0].claimed_by.is_none());
    assert_eq!(slots[1].claimed_by.as_deref(), Some("s-2"));
    assert_eq!(slots[1].error.as_deref(), Some("Git status failed"));
    for reply in [r#"{"slot":"o__r__1"}"#, r#"{"slot":"o__r__1","removed":["vendor","node_modules"]}"#] {
        assert_eq!(server_admin::workspace_action_slot(&json(reply)), Some("o__r__1"));
    }
}

#[test]
fn project_status_distinguishes_never_run_active_and_finished_runs() {
    assert!(ProjectRun::parse(&json(r#"{"status":null}"#)).unwrap().is_none());
    assert!(ProjectRun::parse(&json("{}")).is_none());
    let waiting = ProjectRun::parse(&json(r#"{"status":{"state":"waiting","startedAt":100,"finishedAt":null}}"#)).unwrap().unwrap();
    assert!(waiting.running());
    assert_eq!(waiting.when_ms, Some(100));
    let update = ProjectRun::parse(&json(r#"{"status":{"state":"skipped","startedAt":100,"finishedAt":120,"reason":"Dirty checkout"}}"#)).unwrap().unwrap();
    assert!(!update.running());
    assert_eq!(update.when_ms, Some(120));
    assert_eq!(update.detail.as_deref(), Some("Dirty checkout"));
    let backup = ProjectRun::parse(&json(r#"{"status":{"state":"failed","finishedAt":130,"error":"R2 unavailable"}}"#)).unwrap().unwrap();
    assert_eq!(backup.detail.as_deref(), Some("R2 unavailable"));
    let running = ProjectRun::parse(&json(r#"{"status":{"state":"running","startedAt":200,"finishedAt":130,"error":"Previous error"}}"#)).unwrap().unwrap();
    assert!(running.running());
    assert_eq!(running.when_ms, Some(200));
    assert!(running.detail.is_none());
}
