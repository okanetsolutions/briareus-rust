use briareus_core::json::Json;
use briareus_core::personal_connections::PersonalConnection::{self, Connected, Disconnected};

fn json(text: &str) -> Json {
    Json::parse_str(text).expect("valid fixture JSON")
}

#[test]
fn personal_github_state_uses_the_connected_flag_and_login() {
    assert_eq!(
        PersonalConnection::github(&json(r#"{"connected":true,"login":"octocat"}"#)),
        Some(Connected { detail: Some("octocat".into()) }),
    );
    assert_eq!(PersonalConnection::github(&json(r#"{"connected":false,"login":null}"#)), Some(Disconnected));
    assert_eq!(PersonalConnection::github(&json(r#"{"connected":true,"login":null}"#)), Some(Connected { detail: None }));
    assert_eq!(PersonalConnection::github(&json(r#"{"login":"octocat"}"#)), None);
}

#[test]
fn personal_home_assistant_state_uses_the_connected_flag_and_url() {
    assert_eq!(
        PersonalConnection::home_assistant(&json(r#"{"connected":true,"url":"http://homeassistant.local:8123"}"#)),
        Some(Connected { detail: Some("http://homeassistant.local:8123".into()) }),
    );
    assert_eq!(PersonalConnection::home_assistant(&json(r#"{"connected":false,"url":null}"#)), Some(Disconnected));
    assert_eq!(PersonalConnection::home_assistant(&json(r#"{"connected":true,"url":null}"#)), Some(Connected { detail: None }));
    assert_eq!(PersonalConnection::home_assistant(&json(r#"{"url":"http://homeassistant.local:8123"}"#)), None);
}
