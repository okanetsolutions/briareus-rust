//! Port of tests/core_secret_cleanup_tests.c. The C suite watched a counting heap to prove that every allocation holding
//! an SSH password was erased before release; that instrumentation has no counterpart in Rust (no heap hooks, and
//! `ssh_settings` erases its own drafts on drop), so those observer checks are skipped. What remains is the behaviour
//! around them: the secret-bearing call goes out once as written, a rejected path is refused before any transport with
//! the arguments left alone, and bounded JSON output matches the unbounded writer at its exact limits.

use briareus_core::api::{ApiClient, ApiErrorKind, ServerAddress, StubTransport};
use briareus_core::json::Json;
use briareus_core::ssh_settings::ssh_secrets_scrub;

const MARKER: &str = "BRIAREUS-SECRET-MARKER";
const TOKEN: &str = "brm_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

fn client() -> (ApiClient, std::sync::Arc<StubTransport>) {
    let address = ServerAddress::parse("https://fixture.invalid").expect("address");
    let client = ApiClient::new(&address, TOKEN).expect("client");
    let stub = StubTransport::new();
    client.set_transport(stub.clone());
    (client, stub)
}

#[test]
fn ssh_api_serialization_sends_the_secrets_once() {
    // Controls, quotes, backslashes and multibyte bytes exercise different JSON expansion lengths.
    let mut second = String::from(MARKER);
    while second.len() + 6 <= 1023 {
        second.push_str("\t\u{1}\"\\\u{e9}");
    }
    for order in 0..2 {
        let mut args = Json::object();
        args.set_num("id", 7.0);
        if order == 1 {
            args.set_str("sudoPassword", Some(&second));
        }
        args.set_str("password", Some(MARKER));
        if order == 0 {
            args.set_str("sudoPassword", Some(&second));
        }
        let mut extra = Json::array();
        extra.push(false);
        extra.push(1.25);
        args.set("escaped\"key\\", extra);
        let (client, stub) = client();
        stub.json(200, "{\"server\":{\"id\":7,\"hasPassword\":true,\"hasSudoPassword\":true}}");
        let reply = client.call("update_ssh_server", &args, 0);
        assert!(reply.is_ok(), "{:?}", reply.err());
        let s = stub.state();
        assert_eq!(s.calls, 1);
        assert_eq!(s.last_method.as_deref(), Some("PUT"));
        assert!(s.last_url.as_deref().is_some_and(|u| u.ends_with("/settings/ssh/servers/7")));
        let body = s.last_body_json().expect("body");
        assert_eq!(body.get("password").str(), Some(MARKER));
        assert_eq!(body.get("sudoPassword").str(), Some(second.as_str()));
        drop(s);
        ssh_secrets_scrub(&mut args);
        assert!(args.get("password").str().is_some_and(|p| p.bytes().all(|b| b == 0)));
    }
}

#[test]
fn ssh_invalid_update_path_is_refused_before_the_transport() {
    for id in [None, Some("null"), Some("{}"), Some("[]")] {
        let mut args = Json::object();
        if let Some(id) = id {
            args.set("id", Json::parse_str(id).unwrap());
        }
        args.set_str("password", Some(MARKER));
        args.set_str("sudoPassword", Some(MARKER));
        let (client, stub) = client();
        let error = client.call("update_ssh_server", &args, 0).unwrap_err();
        assert_eq!(error.kind, ApiErrorKind::Http);
        assert_eq!(error.status, 400);
        assert_eq!(stub.state().calls, 0);
        assert_eq!(args.get("password").str(), Some(MARKER));
        assert_eq!(args.get("sudoPassword").str(), Some(MARKER));
    }
}

#[test]
fn bounded_json_output_handles_exact_limits_escaping_types_and_order() {
    let cases = [
        "null", "true", "false", "22", "-1.25", "1e20", "[]", "{}",
        "{\"z\":[null,true,false,0,-10,1.25,1e20],\"q\\\"\\\\\\u0001\":\"\\b\\f\\n\\r\\t\\u0002\\\"\\\\\u{e9}\"}",
    ];
    for case in cases {
        for sorted in [false, true] {
            let v = Json::parse_str(case).unwrap();
            let expected = v.serialize(sorted);
            assert_eq!(v.serialize_bounded(sorted, expected.len()).as_deref(), Some(expected.as_str()));
            assert_eq!(v.serialize_bounded(sorted, expected.len() - 1), None);
            assert_eq!(v.serialize_bounded(sorted, usize::MAX).as_deref(), Some(expected.as_str()));
        }
    }
    // The C's NULL value writes as JSON null.
    assert_eq!(Json::Null.serialize_bounded(false, 0), None);
    assert_eq!(Json::Null.serialize_bounded(false, 4).as_deref(), Some("null"));
    assert_eq!(Json::from(f64::INFINITY).serialize_bounded(false, 4).as_deref(), Some("null"));
}
