//! Port of tests/core_provider_status_tests.c: a login lands only with a new auth state.

use briareus_core::json::{Json, NULL};
use briareus_core::provider_status::*;

#[test]
fn login_landed() {
    let parse = |t: &str| Json::parse_str(t).unwrap();
    let status = parse("{\"auth\":{\"loggedIn\":true,\"email\":\"one@example.com\",\"checkedAt\":\"later\"}}");
    let from = parse("{\"loggedIn\":true,\"email\":\"one@example.com\",\"checkedAt\":\"earlier\"}");
    assert!(!provider_login_landed(&from, &status));
    let status = parse("{\"auth\":{\"loggedIn\":true,\"email\":\"two@example.com\"}}");
    assert!(provider_login_landed(&from, &status));
    let from = parse("{\"loggedIn\":false}");
    assert!(provider_login_landed(&from, &status));
    assert!(provider_login_landed(&NULL, &status));
    let status = parse("{\"auth\":{\"loggedIn\":false}}");
    assert!(!provider_login_landed(&from, &status));
    assert!(!provider_login_landed(&from, &NULL));
    let status = parse("{\"auth\":{\"loggedIn\":\"true\"}}");
    assert!(!provider_login_landed(&from, &status));
}
