use briareus_core::deployments::{Attempt, Config, HistoryEntry, Plan, Settings};
use briareus_core::json::Json;

const CONFIG: &str = r#"{"environment":"staging","workflow":"deploy.yml","workflowRef":"main","sourceRef":"release","revisionInput":"revision","requireChecks":false,"healthUrl":"https://example.com/status"}"#;
const ATTEMPT: &str = r#"{"sha":"selected-sha","environment":"staging","at":"2026-12-10T12:00:00Z","state":"unknown","acknowledged":false,"url":"https://github.com/o/r/actions"}"#;

fn json(text: &str) -> Json {
    Json::parse_str(text).expect("valid fixture")
}

#[test]
fn deployment_config_round_trips_and_defaults_to_required_checks() {
    let raw = json(CONFIG);
    let c = Config::parse(&raw).unwrap();
    assert_eq!(c.body(), raw);
    let mut optional = raw;
    optional.remove("requireChecks");
    optional.remove("healthUrl");
    let c = Config::parse(&optional).unwrap();
    assert!(c.require_checks);
    assert!(c.health_url.is_empty());
    optional.remove("workflowRef");
    assert!(Config::parse(&optional).is_none());
}

#[test]
fn overview_settings_and_acknowledgment_share_the_attempt_shape() {
    let empty = Settings::parse(&json(r#"{"config":null,"attempt":null}"#));
    assert!(empty.config.is_none() && empty.attempt.is_none());
    let settings = Settings::parse(&json(&format!(r#"{{"config":{CONFIG},"attempt":{ATTEMPT}}}"#)));
    assert_eq!(settings.config.unwrap().body(), json(CONFIG));
    let attempt = settings.attempt.unwrap();
    assert_eq!(attempt, Attempt::parse(&json(ATTEMPT)).unwrap()); // Dispatch returns the bare attempt.
    assert_eq!(attempt.sha, "selected-sha");
    assert_eq!(attempt.environment, "staging");
    assert_eq!(attempt.at, "2026-12-10T12:00:00Z");
    assert_eq!(attempt.state, "unknown");
    assert_eq!(attempt.url, "https://github.com/o/r/actions");
    assert!(!attempt.acknowledged);
    let acknowledged = ATTEMPT.replace("false", "true");
    let settings = Settings::parse(&json(&format!(r#"{{"config":{CONFIG},"attempt":{acknowledged}}}"#)));
    assert!(settings.attempt.unwrap().acknowledged);
}

#[test]
fn deployment_history_uses_the_server_status_and_timestamp() {
    let history = HistoryEntry::parse_list(&json(r#"{"history":[null,{"id":3,"sha":"previous-sha","environment":"production","state":"failure","createdAt":"2026-12-09T12:00:00Z","logUrl":"https://github.com/o/r/actions/runs/123"}]}"#));
    let [row] = history.as_slice() else { panic!("one valid deployment") };
    assert_eq!(row.sha, "previous-sha");
    assert_eq!(row.environment, "production");
    assert_eq!(row.state, "failure");
    assert_eq!(row.at, "2026-12-09T12:00:00Z");
    assert_eq!(row.log_url, "https://github.com/o/r/actions/runs/123");
}

#[test]
fn plan_requires_the_server_id_commit_config_and_checks() {
    let mut raw = json(&format!(r#"{{"id":"server-plan","sha":"selected-sha","config":{CONFIG},"checksPassed":false,"expiresAt":1791403200000}}"#));
    let plan = Plan::parse(&raw).unwrap();
    assert_eq!(plan.id, "server-plan");
    assert_eq!(plan.sha, "selected-sha");
    assert_eq!(plan.config.body(), json(CONFIG));
    assert!(!plan.checks_passed);
    for key in ["id", "sha", "config", "checksPassed"] {
        let field = raw.remove(key).unwrap();
        assert!(Plan::parse(&raw).is_none(), "{key}");
        raw.set(key, field);
    }
}

#[test]
fn github_deployment_routes_send_repo_in_the_query() {
    use briareus_core::api::{ApiClient, ServerAddress, StubTransport};

    let stub = StubTransport::new();
    stub.json(200, "{}");
    let address = ServerAddress::parse("https://example.com").unwrap();
    let client = ApiClient::new(&address, "brm_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa").unwrap();
    client.set_transport(stub.clone());
    for (operation, method, path, expected_body) in [
        ("deployments", "GET", "deployments", None),
        ("deployment_config", "GET", "deployments/config", None),
        ("configure_deployments", "POST", "deployments/config", Some(CONFIG)),
        ("plan_deployment", "POST", "deployments/plan", None),
        ("dispatch_deployment", "POST", "deployments/dispatch", Some(r#"{"planId":"server-plan"}"#)),
        ("acknowledge_deployment", "POST", "deployments/acknowledge", None),
    ] {
        let mut args = expected_body.map(json).unwrap_or_else(Json::object);
        args.set("repo", "o/r");
        client.call(operation, &args, 0).unwrap();
        let request = stub.state();
        assert_eq!(request.last_method.as_deref(), Some(method));
        assert_eq!(request.last_url.as_deref(), Some(format!("https://example.com/api/v1/{path}?repo=o%2Fr").as_str()));
        assert_eq!(request.last_body_json(), expected_body.map(json));
    }
}
