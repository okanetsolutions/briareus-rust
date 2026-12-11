//! Port of tests/core_api_tests.c, plus the networking tests of tests/core_tests.c and the catalog contract tests of
//! tests/core_contract_tests.c: addresses, tokens, errors, the route table and every call built from it, answers and
//! Retry-After.

use briareus_core::api::*;
use briareus_core::json::Json;
use briareus_core::models::{Route, permission_rank, routes_allow, routes_json, routes_parse};
use std::sync::Arc;

const TOKEN: &str = "brm_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const CATALOG: &str = include_str!("fixtures/october-2026/catalog.json");

macro_rules! base {
    () => {
        "https://example.com/api/v1/"
    };
    ($p:expr) => {
        concat!("https://example.com/api/v1/", $p)
    };
}
const BASE: &str = base!();

// MARK: - Stub transport

fn client(stub: &Arc<StubTransport>) -> ApiClient {
    let a = ServerAddress::parse("https://example.com").expect("address");
    let c = ApiClient::new(&a, TOKEN).expect("client");
    c.set_transport(stub.clone());
    c
}
fn stub_json(stub: &StubTransport, status: i32, body: &str) {
    stub.json(status, body);
}
fn set_type(stub: &StubTransport, t: Option<&str>) {
    stub.state().content_type = t.map(str::to_string);
}
fn set_retry(stub: &StubTransport, r: Option<&str>) {
    stub.state().retry_after = r.map(str::to_string);
}
fn set_body(stub: &StubTransport, b: &str) {
    stub.state().body = Some(b.into());
}
fn set_status(stub: &StubTransport, s: i32) {
    stub.state().status = s;
}
fn fail(stub: &StubTransport, message: Option<&str>) {
    let mut s = stub.state();
    s.fail = true;
    s.fail_message = message.map(str::to_string);
}
fn url(s: &StubTransport) -> String {
    s.state().last_url.clone().unwrap_or_default()
}
fn method(s: &StubTransport) -> String {
    s.state().last_method.clone().unwrap_or_default()
}
fn body(s: &StubTransport) -> Option<String> {
    s.state().last_body.as_deref().map(|b| String::from_utf8_lossy(b).into_owned())
}
fn sent(s: &StubTransport) -> Json {
    s.state().last_body_json().unwrap_or_default()
}
fn calls(s: &StubTransport) -> usize {
    s.state().calls
}
fn content_type(s: &StubTransport) -> Option<String> {
    s.state().last_content_type.clone()
}
fn parse(text: &str) -> Json {
    Json::parse_str(text).expect("test JSON")
}
fn call(c: &ApiClient, name: &str, arguments: Option<&str>) -> Result<Json, ApiError> {
    let args = arguments.and_then(Json::parse_str).unwrap_or_default();
    c.call(name, &args, 0)
}
fn check_url(c: &ApiClient, stub: &StubTransport, name: &str, arguments: Option<&str>, expected: &str) {
    let r = call(c, name, arguments);
    assert!(r.is_ok(), "{name} {arguments:?} failed: {r:?}");
    assert_eq!(url(stub), expected, "{name} {arguments:?}");
}
fn msg(e: &ApiError) -> Option<&str> {
    e.message.as_deref()
}

// MARK: - Addresses

fn check_address(input: &str, base: &str, origin: &str, host: &str, port: i32) {
    let a = ServerAddress::parse(input).unwrap_or_else(|| panic!("refused {input}"));
    assert_eq!(a.base_url, base);
    assert_eq!(a.origin, origin);
    assert_eq!(a.host, host);
    assert_eq!(a.port, port);
}

#[test]
fn server_address_accepts_https_origins_and_the_api_base() {
    check_address("https://example.com", BASE, "https://example.com", "example.com", 0);
    check_address("https://example.com/", BASE, "https://example.com", "example.com", 0);
    check_address("https://example.com/api/v1/", BASE, "https://example.com", "example.com", 0);
    check_address("HTTPS://Example.COM", BASE, "https://example.com", "example.com", 0);
    check_address(
        "HtTpS://dev.OkaNet-Solutions.com/api/v1",
        "https://dev.okanet-solutions.com/api/v1/",
        "https://dev.okanet-solutions.com",
        "dev.okanet-solutions.com",
        0,
    );
    check_address("\t https://example.com \r\n", BASE, "https://example.com", "example.com", 0);
    check_address("https://localhost:3000", "https://localhost:3000/api/v1/", "https://localhost:3000", "localhost", 3000);
    check_address("https://127.0.0.1:8443/", "https://127.0.0.1:8443/api/v1/", "https://127.0.0.1:8443", "127.0.0.1", 8443);
    check_address("https://my_host.internal", "https://my_host.internal/api/v1/", "https://my_host.internal", "my_host.internal", 0);
    check_address("https://example.com:1", "https://example.com:1/api/v1/", "https://example.com:1", "example.com", 1);
    check_address("https://example.com:65535", "https://example.com:65535/api/v1/", "https://example.com:65535", "example.com", 65535);
    check_address("https://example.com:443/", BASE, "https://example.com", "example.com", 0);
    check_address("https://example.com:80", "https://example.com:80/api/v1/", "https://example.com:80", "example.com", 80);
    check_address("https://[::1]", "https://[::1]/api/v1/", "https://[::1]", "[::1]", 0);
    check_address("https://[::1]:8443/api/v1", "https://[::1]:8443/api/v1/", "https://[::1]:8443", "[::1]", 8443);
    check_address("https://[FE80::1]:443", "https://[fe80::1]/api/v1/", "https://[fe80::1]", "[fe80::1]", 0);
}

#[test]
fn server_address_refuses_everything_else() {
    let bad = [
        "", "   ", "https:/", "https:", "https//example.com", "ftp://example.com", "wss://example.com", "http://example.com",
        "HTTP://example.com", "https://", "https:///api/v1", "https://:8443", "https://example.com:", "https://example.com:abc",
        "https://example.com:-1", "https://example.com:65536", "https://example.com:0", "https://example.com:80:90",
        "https://example.com:8443x", "https://user@example.com", "https://:secret@example.com", "https://example.com/?token=x",
        "https://example.com?x", "https://example.com#frag", "https://example.com/api/v1?x=1", "https://example.com/api/v1#x",
        "https://example.com//", "https://example.com/api", "https://example.com/api/v1/sessions", "https://example.com/api/v1//",
        "https://example.com/api/v2", "https://example.com/api/mobile/v1", "https://example.com/api/mobile/v1/",
        "https://example.com/index.html", "https://exa mple.com", "https://example.com\\api", "https://ex\u{e4}mple.com",
        "https://[::1", "https://[::1]x", "https://[::1]:", "https://[::1]:99999", "https://[::1]:0", " http://example.com ",
    ];
    for b in bad {
        assert!(ServerAddress::parse(b).is_none(), "accepted {b}");
    }
    // NULL input has no counterpart: the parameter is a &str.
}

#[test]
fn server_address_copy_is_independent() {
    let a = ServerAddress::parse("https://Example.com:8443/api/v1").unwrap();
    let b = a.clone();
    drop(a);
    assert_eq!(b.base_url, "https://example.com:8443/api/v1/");
    assert_eq!(b.origin, "https://example.com:8443");
    assert_eq!(b.host, "example.com");
    assert_eq!(b.port, 8443);
}

#[test]
fn preview_access_goes_only_to_preview_hosts() {
    let suffix = "preview.example.com";
    assert!(preview_access_applies("https://8123.preview.example.com", suffix));
    assert!(preview_access_applies("https://8123.preview.example.com/app?x=1#y", suffix));
    assert!(preview_access_applies("https://a.b.PREVIEW.example.com:8443/", suffix));
    assert!(preview_access_applies("https://8123.preview.example.com./", suffix));
    assert!(preview_access_applies("HTTPS://8123.preview.example.com", ".preview.example.com"));
    // Not over plain HTTP, not the suffix itself, not a host that merely ends in the same letters, not another site.
    assert!(!preview_access_applies("http://8123.preview.example.com", suffix));
    assert!(!preview_access_applies("https://preview.example.com", suffix));
    assert!(!preview_access_applies("https://.preview.example.com", suffix));
    assert!(!preview_access_applies("https://evilpreview.example.com", suffix));
    assert!(!preview_access_applies("https://8123.preview.example.com.evil.net", suffix));
    assert!(!preview_access_applies("https://evil.net/8123.preview.example.com", suffix));
    assert!(!preview_access_applies("https://evil.net?h=8123.preview.example.com", suffix));
    assert!(!preview_access_applies("https://8123.preview.example.com@evil.net", suffix));
    assert!(!preview_access_applies("https://8123.preview.example.com", ""));
    // The NULL url and NULL suffix cases have no counterpart: both parameters are &str.
}

// MARK: - Tokens

#[test]
fn token_shape() {
    assert!(api_token_valid(TOKEN));
    assert!(api_token_valid("brm_ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopq"));
    assert!(api_token_valid("brm_0123456789-_-_-_-_-_-_-_-_-_-_-_-_-_-_-_-_-"));
    assert!(api_token_valid(&format!("brm_{}", "-".repeat(43))));
    assert!(api_token_valid(&format!("brm_{}", "_".repeat(43))));
    let body43 = format!("brm_{}", "a1b2c3d4e5f6g7h8i9j0k1l2m3n4o5p6q7r8s9t0u1v");
    assert_eq!(body43.len(), 47);
    assert!(api_token_valid(&body43));
    for b in ["", "brm_", "brm_a", "Bearer brm_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"] {
        assert!(!api_token_valid(b));
    }
    // One character off a valid token, at the same length.
    for prefix in ["BRM_", "brn_", "brm-", "Brm_", " brm"] {
        let t = format!("{prefix}{}", &TOKEN[4..]);
        assert_eq!(t.len(), 47);
        assert!(!api_token_valid(&t));
    }
    // The lone byte 0xC3 of the C list cannot be put in a &str and is left out.
    for c in ['.', '+', '/', '=', ' ', '\t', '\n', ':', '%', '~', '\x7f'] {
        let mut t = TOKEN.to_string();
        t.replace_range(46..47, &c.to_string());
        assert!(!api_token_valid(&t), "accepted {c:?} at the end");
        let mut t = TOKEN.to_string();
        t.replace_range(20..21, &c.to_string());
        assert!(!api_token_valid(&t));
    }
    // One too few or too many.
    assert!(!api_token_valid(&TOKEN[..46]));
    assert!(!api_token_valid(&format!("{TOKEN}-")));
}

#[test]
fn client_refuses_a_bad_token_without_an_error_to_fill() {
    let a = ServerAddress::parse("https://example.com").unwrap();
    let e = ApiClient::new(&a, "brm_").unwrap_err();
    assert_eq!(e.kind, ApiErrorKind::InvalidToken);
    assert!(e.message.is_none());
    assert!(e.retry_after < 0.0);
    assert!(ApiClient::new(&a, "").is_err());
}

#[test]
fn client_keeps_its_own_copy_of_the_address_and_counts_references() {
    let a = ServerAddress::parse("https://Example.com:8443").unwrap();
    let c = Arc::new(ApiClient::new(&a, TOKEN).unwrap());
    drop(a);
    assert_eq!(c.address().base_url, "https://example.com:8443/api/v1/");
    assert_eq!(c.address().port, 8443);
    // Retain/release are Arc clones and drops: still alive after one of two releases.
    let other = Arc::clone(&c);
    assert!(Arc::ptr_eq(&other, &c));
    drop(other);
    let stub = StubTransport::new();
    stub_json(&stub, 200, "{}");
    c.set_transport(stub.clone());
    assert!(c.call("projects", &Json::Null, 0).is_ok());
    assert_eq!(url(&stub), "https://example.com:8443/api/v1/projects");
}

// MARK: - Errors

#[test]
fn error_set_clear_and_copy() {
    // `api_error_init`'s API_OK state is `Ok(..)` or `None` in Rust; there is no empty error to check.
    let e = ApiError::new(ApiErrorKind::Http, 503, Some("Down"), 12.5);
    assert!(e.kind == ApiErrorKind::Http && e.status == 503 && e.retry_after == 12.5);
    assert_eq!(msg(&e), Some("Down"));
    let copy = e.clone();
    assert_eq!(msg(&copy), Some("Down"));
    assert!(copy.kind == ApiErrorKind::Http && copy.status == 503 && copy.retry_after == 12.5);
    // Setting again replaces; a missing message stays missing (#46).
    let e = ApiError::new(ApiErrorKind::Network, 0, None, -1.0);
    assert!(e.kind == ApiErrorKind::Network && e.message.is_none() && e.status == 0);
    assert!(!e.has_server_message && e.code.is_none());
    assert_eq!(msg(&copy), Some("Down"));
}

fn describe(kind: ApiErrorKind, status: i32, message: Option<&str>) -> String {
    ApiError::new(kind, status, message, -1.0).description()
}

#[test]
fn error_descriptions_for_every_kind() {
    use ApiErrorKind::*;
    assert_eq!(api_error_description(None), "");
    assert_eq!(
        describe(InvalidAddress, 0, None),
        "Enter an HTTPS server address, optionally ending in /api/v1, without credentials or query parameters."
    );
    let invalid_token = describe(InvalidToken, 0, None);
    assert!(invalid_token.contains("Paste the complete token"));
    assert!(invalid_token.contains("issued by your server admin"));
    assert_eq!(
        describe(Redirected, 302, None),
        "The server redirected this request. Check the Cloudflare Access exception for /api/v1 and /api/v1/*."
    );
    assert_eq!(
        describe(NonJson, 200, None),
        "The server returned an unexpected response. Check that the client API is deployed and reachable through Cloudflare Access."
    );
    assert_eq!(describe(IncompatibleVersion, 0, None), "This server uses an unsupported client API version.");
    assert_eq!(
        describe(OversizedRequest, 0, None),
        "This message exceeds the server\u{2019}s 1 MiB request limit. Shorten it before sending."
    );
    assert_eq!(describe(Network, 0, Some("The request timed out.")), "The request timed out.");
    assert_eq!(describe(Network, 0, None), "The server could not be reached.");
    assert_eq!(describe(Cancelled, 0, None), "Cancelled.");
    // The server's words are not shown for an expired token, and the old mobile API wording is gone (#26).
    assert_eq!(describe(Http, 401, Some("Token revoked")), "This token has expired or was revoked. Reconnect with a new token.");
    assert_eq!(describe(Http, 403, Some("Admin only")), "Access denied: Admin only");
    assert_eq!(describe(Http, 403, None), "Access denied: ");
    assert_eq!(describe(Http, 429, Some("Slow down")), "The server is rate limiting requests. Updates will resume after a delay.");
    assert_eq!(describe(Http, 404, Some("Session not found")), "Session not found (HTTP 404)");
    assert_eq!(describe(Http, 500, None), "Request failed (HTTP 500)");
    // The out-of-range kind 99 ("Unknown error") cannot be built from a Rust enum.
    for k in [InvalidAddress, InvalidToken, Redirected, NonJson, IncompatibleVersion, OversizedRequest, Http, Network, Cancelled] {
        assert!(!describe(k, 0, None).contains("mobile"));
    }
}

#[test]
fn unauthorized_is_only_a_401_and_refusals_are_only_4xx() {
    use ApiErrorKind::*;
    // The NULL and API_OK cases have no counterpart.
    let cases = [
        (Http, 401, true, true),
        (Http, 403, false, true),
        (Http, 400, false, true),
        (Http, 404, false, true),
        (Http, 409, false, true),
        (Http, 413, false, true),
        (Http, 422, false, true),
        (Http, 429, false, true),
        (Http, 499, false, true),
        (Http, 500, false, false),
        (Http, 502, false, false),
        (Http, 503, false, false),
        (Http, 399, false, false),
        (Http, 100, false, false),
        (Network, 401, false, false),
        (Network, 0, false, false),
        (Redirected, 302, false, false),
        (Redirected, 401, false, false),
        (NonJson, 200, false, false),
        (Cancelled, 0, false, false),
        (OversizedRequest, 413, false, false),
        (InvalidToken, 401, false, false),
    ];
    for (kind, status, unauthorized, refusal) in cases {
        let e = ApiError::new(kind, status, None, -1.0);
        assert_eq!(e.unauthorized(), unauthorized, "{kind:?} {status}");
        assert_eq!(e.is_refusal(), refusal, "{kind:?} {status}");
    }
}

// MARK: - Route table

struct Expected {
    name: &'static str,
    method: &'static str,
    path: &'static str,
    set: Option<&'static str>,
    filter: Option<&'static str>,
    list: Option<&'static str>,
}
const fn x(name: &'static str, method: &'static str, path: &'static str) -> Expected {
    Expected { name, method, path, set: None, filter: None, list: None }
}

const ROUTE_TABLE: &[Expected] = &[
    x("revoke_token", "DELETE", "token"),
    x("ci_stats", "GET", "stats/ci"),
    x("ci_runs", "GET", "ci/runs"),
    x("attention", "GET", "attention"),
    x("projects", "GET", "projects"),
    x("branches", "GET", "branches"),
    x("runtimes", "GET", "runtimes"),
    x("providers", "GET", "providers"),
    x("usage", "GET", "usage"),
    x("usage_all", "GET", "usage/all"),
    x("actions", "GET", "actions"),
    x("action", "POST", "actions"),
    x("pulls", "GET", "pulls"),
    x("pull", "GET", "pulls/{pr}"),
    x("pull_description", "GET", "pulls/{pr}/description"),
    x("pull_files", "GET", "pulls/{pr}/files"),
    x("pull_checks", "GET", "pulls/{pr}/checks"),
    x("pull_commits", "GET", "pulls/{pr}/commits"),
    x("pull_comments", "GET", "pulls/{pr}/comments"),
    x("pull_reviews", "GET", "pulls/{pr}/reviews"),
    x("pull_review_comments", "GET", "pulls/{pr}/review-comments"),
    x("code_reviews", "GET", "pulls/{pr}/code-reviews"),
    x("code_review_rounds", "GET", "pulls/{pr}/code-review-rounds"),
    x("update_code_review", "PATCH", "pulls/{pr}/code-reviews/{reviewId}"),
    x("update_code_review_finding", "PATCH", "pulls/{pr}/code-reviews/{reviewId}/findings/{findingId}"),
    x("code_review_decisions", "GET", "pulls/{pr}/code-review-decisions"),
    x("update_code_review_decision", "PATCH", "pulls/{pr}/code-review-decisions/{decisionId}"),
    x("review_quality", "GET", "review-quality"),
    x("approve_pull", "POST", "pulls/{pr}/approvals"),
    x("pull_approvals", "GET", "pulls/{pr}/approvals"),
    x("withdraw_pull_approval", "POST", "pulls/{pr}/approvals/{approvalId}/withdraw"),
    x("merge_pull", "POST", "pulls/{pr}/merge"),
    x("update_pull", "PATCH", "pulls/{pr}"),
    x("update_pull_branch", "POST", "pulls/{pr}/update-branch"),
    x("serve_pull", "POST", "pulls/{prNumber}/serve"),
    x("serve_branch", "POST", "branches/serve"),
    x("issue", "GET", "issues/{issue}"),
    x("issue_timeline", "GET", "issues/{issue}/timeline"),
    x("close_issue", "POST", "issues/{issue}/close"),
    x("update_issue", "PATCH", "issues/{issue}"),
    x("issues", "GET", "issues"),
    x("project_board", "GET", "project-board"),
    x("project_board_move", "POST", "project-board/move"),
    x("repo_tree", "GET", "repo/tree"),
    x("repo_file", "GET", "repo/file"),
    x("repo_archive", "GET", "repo/archive"),
    x("commit", "GET", "commits/{sha}"),
    x("events", "GET", "events"),
    Expected { name: "sessions", method: "GET", path: "sessions", set: None, filter: Some("repo"), list: Some("sessions") },
    x("start_session", "POST", "sessions"),
    Expected { name: "review", method: "POST", path: "sessions", set: Some("review"), filter: None, list: None },
    Expected { name: "qa", method: "POST", path: "sessions", set: Some("qa"), filter: None, list: None },
    x("session", "GET", "sessions/{sessionId}"),
    x("session_events", "GET", "sessions/{sessionId}/events"),
    x("rename", "PATCH", "sessions/{sessionId}"),
    x("delete", "DELETE", "sessions/{sessionId}"),
    x("message", "POST", "sessions/{sessionId}/messages"),
    x("drop_message", "DELETE", "sessions/{sessionId}/queue/{index}"),
    x("cancel", "POST", "sessions/{sessionId}/cancel"),
    x("close", "POST", "sessions/{sessionId}/close"),
    x("reopen", "POST", "sessions/{sessionId}/reopen"),
    x("serve", "POST", "sessions/{sessionId}/serve"),
    x("compact", "POST", "sessions/{sessionId}/compact"),
    x("clear", "POST", "sessions/{sessionId}/clear"),
    x("qa_loop", "POST", "sessions/{sessionId}/qa-loop"),
    x("link_pr", "POST", "sessions/{sessionId}/link-pr"),
    x("browser", "GET", "sessions/{sessionId}/browser"),
    x("browser_on", "POST", "sessions/{sessionId}/browser"),
    x("browser_off", "DELETE", "sessions/{sessionId}/browser"),
    x("browser_input", "POST", "sessions/{sessionId}/browser/input"),
    x("browser_stream", "GET", "sessions/{sessionId}/browser/stream"),
    x("preview_access", "GET", "preview/access"),
    x("upload", "POST", "uploads"),
    x("transcribe", "POST", "transcribe"),
    x("settings_projects", "GET", "settings/projects"),
    x("create_project", "POST", "settings/projects"),
    x("update_project", "PUT", "settings/projects/{id}"),
    x("delete_project", "DELETE", "settings/projects/{id}"),
    x("order_projects", "PUT", "settings/projects/order"),
    x("settings_providers", "GET", "settings/providers"),
    x("create_provider", "POST", "settings/providers"),
    x("update_provider", "PUT", "settings/providers/{id}"),
    x("delete_provider", "DELETE", "settings/providers/{id}"),
    x("test_provider", "POST", "settings/providers/test"),
    x("provider_status", "GET", "settings/providers/{id}/status"),
    x("provider_login", "POST", "settings/providers/{id}/login"),
    x("provider_login_start", "POST", "settings/providers/{id}/login/start"),
    x("provider_login_finish", "POST", "settings/providers/{id}/login/finish"),
    x("settings_ssh_servers", "GET", "settings/ssh/servers"),
    x("create_ssh_server", "POST", "settings/ssh/servers"),
    x("update_ssh_server", "PUT", "settings/ssh/servers/{id}"),
    x("delete_ssh_server", "DELETE", "settings/ssh/servers/{id}"),
    x("ssh_db_credentials", "GET", "settings/ssh/servers/{id}/db-credentials"),
    x("github_account", "GET", "github/account"),
    x("github_account_health", "GET", "settings/github/health"),
    x("settings_github_accounts", "GET", "settings/github/accounts"),
    x("create_github_account", "POST", "settings/github/accounts"),
    x("update_github_account", "PUT", "settings/github/accounts/{id}"),
    x("delete_github_account", "DELETE", "settings/github/accounts/{id}"),
    x("settings_forge_accounts", "GET", "settings/forge/accounts"),
    x("create_forge_account", "POST", "settings/forge/accounts"),
    x("update_forge_account", "PUT", "settings/forge/accounts/{id}"),
    x("delete_forge_account", "DELETE", "settings/forge/accounts/{id}"),
    x("mail_messages", "GET", "mail/messages"),
    x("mail_message", "GET", "mail/accounts/{account}/messages/{id}"),
    x("delete_mail_message", "DELETE", "mail/accounts/{account}/messages/{id}"),
    x("settings_mail_accounts", "GET", "settings/mail/accounts"),
    x("connect_mail_account", "POST", "settings/mail/accounts/connect"),
    x("finish_mail_account", "POST", "settings/mail/accounts/connect/finish"),
    x("update_mail_account", "PUT", "settings/mail/accounts/{id}"),
    x("delete_mail_account", "DELETE", "settings/mail/accounts/{id}"),
    x("sync_mail_account", "POST", "settings/mail/accounts/{id}/sync"),
    x("home_assistant", "GET", "home-assistant"),
    x("home_assistant_entities", "GET", "home-assistant/entities"),
    x("home_assistant_entity", "GET", "home-assistant/entities/{id}"),
    x("home_assistant_services", "GET", "home-assistant/services"),
    x("home_assistant_action", "POST", "home-assistant/services/{domain}/{service}"),
    x("home_assistant_event", "POST", "home-assistant/events/{type}"),
    x("settings_mcp_servers", "GET", "settings/mcp/servers"),
    x("create_mcp_server", "POST", "settings/mcp/servers"),
    x("update_mcp_server", "PUT", "settings/mcp/servers/{id}"),
    x("delete_mcp_server", "DELETE", "settings/mcp/servers/{id}"),
    x("connect_mcp_server", "POST", "settings/mcp/servers/{id}/connect"),
    x("finish_mcp_sign_in", "POST", "settings/mcp/servers/{id}/finish-sign-in"),
    x("memories", "GET", "memories"),
    x("create_memory", "POST", "memories"),
    x("update_memory", "PUT", "memories/{id}"),
    x("delete_memory", "DELETE", "memories/{id}"),
    x("memory_policy", "POST", "memories/{id}/policy"),
    x("merge_memories", "POST", "memories/merge"),
    x("memories_health", "GET", "memories/health"),
    x("settings_users", "GET", "users"),
    x("settings_shares", "GET", "settings/shares"),
    x("set_settings_shares", "PUT", "settings/shares"),
    x("maintenance", "GET", "maintenance"),
    x("set_maintenance", "POST", "maintenance"),
    x("settings_templates", "GET", "settings/templates"),
    x("set_settings_templates", "PUT", "settings/templates"),
    x("settings_ci_rates", "GET", "settings/ci-rates"),
    x("set_settings_ci_rates", "PUT", "settings/ci-rates"),
    x("settings_workspaces", "GET", "settings/workspaces"),
    x("clean_settings_workspace", "POST", "settings/workspaces/{slot}/clean"),
    x("reset_settings_workspace_setup", "POST", "settings/workspaces/{slot}/reset-setup"),
    x("project_update_status", "GET", "settings/projects/{id}/update"),
    x("run_project_update", "POST", "settings/projects/{id}/update"),
    x("project_backup_status", "GET", "settings/projects/{id}/backup"),
    x("run_project_backup", "POST", "settings/projects/{id}/backup"),
];

#[test]
fn every_route_has_its_method_path_and_flags() {
    for (i, x) in ROUTE_TABLE.iter().enumerate() {
        let r = api_route(x.name).unwrap_or_else(|| panic!("no route for {}", x.name));
        assert_eq!(r.name, x.name);
        assert_eq!(r.method, x.method, "{}", x.name);
        assert_eq!(r.path, x.path, "{}", x.name);
        assert_eq!(r.set, x.set, "{}", x.name);
        assert_eq!(r.filter, x.filter, "{}", x.name);
        assert_eq!(r.list, x.list, "{}", x.name);
        // Paths are relative to the base, and only the five verbs the server routes are used.
        assert!(!r.path.starts_with('/') && !r.path.contains('?'));
        assert!(matches!(r.method, "GET" | "POST" | "PUT" | "PATCH" | "DELETE"));
        for y in &ROUTE_TABLE[..i] {
            assert_ne!(y.name, x.name);
        }
    }
}

#[test]
fn repository_archive_downloads_binary_bytes_at_the_encoded_ref() {
    let stub = StubTransport::new();
    let c = client(&stub);
    let args = Json::parse_str(r#"{"repo":"owner/repo","ref":"feature/a+b"}"#).unwrap();
    let gzip = [31, 139, 8, 0, 0, 0, 0, 0, 2, 3, 3, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    c.set_transport(Arc::new(move |req: &TransportRequest<'_>| {
        assert_eq!(req.method, "GET");
        assert_eq!(req.url, base!("repo/archive?repo=owner%2Frepo&ref=feature%2Fa%2Bb"));
        assert!(req.body.is_empty());
        assert!(req.headers.contains(&("Accept", "application/gzip")));
        Ok(TransportResponse {
            status: 200,
            content_type: Some("application/gzip".into()),
            body: gzip.to_vec(),
            ..Default::default()
        })
    }));
    assert_eq!(c.repo_archive(&args, &ApiStreamCancel::new()).unwrap(), gzip);

    c.set_transport(stub.clone());
    stub.json(413, r#"{"error":"Archive too large"}"#);
    assert_eq!(c.repo_archive(&args, &ApiStreamCancel::new()).unwrap_err().status, 413);
    stub.json(200, r#"{"unexpected":"response"}"#);
    assert!(c.repo_archive(&args, &ApiStreamCancel::new()).is_err());
}

#[test]
fn revoke_token_sends_delete_to_the_token_endpoint() {
    let stub = StubTransport::new();
    stub_json(&stub, 200, r#"{"ok":true}"#);
    let c = client(&stub);
    check_url(&c, &stub, "revoke_token", None, base!("token"));
    assert_eq!(method(&stub), "DELETE");
    assert!(body(&stub).is_none());
}

#[test]
fn route_lookup_is_exact() {
    // The NULL name has no counterpart.
    let missing = [
        "", "Projects", "projects ", " projects", "project", "operations", "operations/projects", "revoke", "token",
        "api_revoke", "devices", "settings_devices", "../projects", "sessions/abc", "SESSION",
    ];
    for m in missing {
        assert!(api_route(m).is_none(), "{m}");
    }
    // The server retired its review loop and held findings (core #228); the stored code reviews replace them.
    for r in ["findings", "finding_decision", "review_loop", "complete_findings", "save_findings", "reply_finding", "delete_finding"] {
        assert!(api_route(r).is_none(), "{r}");
    }
}

fn fill_path(path: &str, encoded: &str) -> String {
    let mut out = String::new();
    let mut p = path;
    while let Some(open) = p.find('{') {
        out.push_str(&p[..open]);
        out.push_str(encoded);
        p = &p[open + p[open..].find('}').unwrap() + 1..];
    }
    out.push_str(p);
    out
}

fn path_params(path: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut p = path;
    while let Some(open) = p.find('{') {
        let close = open + p[open..].find('}').unwrap();
        out.push(&p[open + 1..close]);
        p = &p[close + 1..];
    }
    out
}

#[test]
fn every_route_builds_its_request() {
    let stub = StubTransport::new();
    stub_json(&stub, 200, "{\"ok\":true}");
    let c = client(&stub);
    let bearer = format!("Bearer {TOKEN}");
    for x in ROUTE_TABLE {
        let mut args = Json::object();
        for name in path_params(x.path) {
            args.set(name, "a b/\u{e9}?#");
        }
        args.set("extra", "v&1");
        if x.name == "home_assistant_action" || x.name == "home_assistant_event" {
            let mut data = Json::object();
            data.set("extra", "v&1");
            args.set("data", data);
        }
        let before = calls(&stub);
        let result = c.call(x.name, &args, 0);
        assert!(result.is_ok(), "{} failed: {result:?}", x.name);
        assert_eq!(calls(&stub), before + 1);
        let mut expected = format!("{BASE}{}", fill_path(x.path, "a%20b%2F%C3%A9%3F%23"));
        let reads = x.method == "GET" || x.method == "DELETE";
        if reads {
            expected.push_str("?extra=v%261");
        }
        let s = stub.state();
        assert_eq!(s.last_method.as_deref(), Some(x.method));
        assert_eq!(s.last_url.as_deref(), Some(expected.as_str()), "{}", x.name);
        assert_eq!(s.last_authorization.as_deref(), Some(bearer.as_str()));
        assert_eq!(s.last_accept.as_deref(), Some("application/json"));
        assert_eq!(s.last_timeout, 30000);
        if reads {
            assert!(s.last_body.is_none() && s.last_body_len == 0);
            assert!(s.last_content_type.is_none());
            assert_eq!(s.last_header_count, 2);
        } else {
            assert_eq!(s.last_content_type.as_deref(), Some("application/json"));
            assert_eq!(s.last_header_count, 3);
            let sent = s.last_body_json().unwrap();
            assert!(sent.is_object());
            assert_eq!(sent.get("extra").str(), Some("v&1"));
            // Path arguments are not repeated in the body.
            assert_eq!(sent.count(), 1 + usize::from(x.set.is_some()), "{}", x.name);
            if let Some(set) = x.set {
                assert!(sent.get(set).bool_is(true));
            }
        }
    }
}

// MARK: - Arguments

#[test]
fn path_arguments_are_encoded_and_numbers_written_whole() {
    let stub = StubTransport::new();
    stub_json(&stub, 200, "{}");
    let c = client(&stub);
    check_url(&c, &stub, "session", Some("{\"sessionId\":\"a b\"}"), base!("sessions/a%20b"));
    check_url(&c, &stub, "session", Some("{\"sessionId\":\"../../settings\"}"), base!("sessions/..%2F..%2Fsettings"));
    check_url(&c, &stub, "session", Some("{\"sessionId\":\"a\\\\b\"}"), base!("sessions/a%5Cb"));
    check_url(&c, &stub, "session", Some("{\"sessionId\":\"\u{65e5}\u{672c}\"}"), base!("sessions/%E6%97%A5%E6%9C%AC"));
    check_url(&c, &stub, "session", Some("{\"sessionId\":\"%2F\"}"), base!("sessions/%252F"));
    check_url(&c, &stub, "session", Some("{\"sessionId\":\"a+b&c=d;e\"}"), base!("sessions/a%2Bb%26c%3Dd%3Be"));
    check_url(&c, &stub, "session", Some("{\"sessionId\":\"Az09-_.~\"}"), base!("sessions/Az09-_.~"));
    check_url(&c, &stub, "session", Some("{\"sessionId\":\".\"}"), base!("sessions/."));
    check_url(&c, &stub, "pull", Some("{\"pr\":12}"), base!("pulls/12"));
    check_url(&c, &stub, "pull", Some("{\"pr\":12.0}"), base!("pulls/12"));
    check_url(&c, &stub, "pull", Some("{\"pr\":-3}"), base!("pulls/-3"));
    check_url(&c, &stub, "pull", Some("{\"pr\":0}"), base!("pulls/0"));
    check_url(&c, &stub, "pull", Some("{\"pr\":\"12\"}"), base!("pulls/12"));
    check_url(&c, &stub, "drop_message", Some("{\"sessionId\":\"s\",\"index\":0}"), base!("sessions/s/queue/0"));
    // A millisecond id is a double; it must not turn into an exponent (#39).
    check_url(&c, &stub, "delete_ssh_server", Some("{\"id\":1727000000000}"), base!("settings/ssh/servers/1727000000000"));
    check_url(&c, &stub, "ssh_db_credentials", Some("{\"id\":1727000000000}"), base!("settings/ssh/servers/1727000000000/db-credentials"));
    check_url(&c, &stub, "update_forge_account", Some("{\"id\":1727000000001}"), base!("settings/forge/accounts/1727000000001"));
    check_url(&c, &stub, "update_provider", Some("{\"id\":999999999999999}"), base!("settings/providers/999999999999999"));
}

#[test]
fn a_missing_or_unusable_path_argument_is_refused_before_the_network() {
    let stub = StubTransport::new();
    stub_json(&stub, 200, "{}");
    let c = client(&stub);
    let bad = [
        None,
        Some("{}"),
        Some("[]"),
        Some("\"abc\""),
        Some("{\"sessionId\":\"\"}"),
        Some("{\"sessionId\":null}"),
        Some("{\"sessionId\":true}"),
        Some("{\"sessionId\":1.5}"),
        Some("{\"sessionId\":[\"a\"]}"),
        Some("{\"sessionId\":{\"id\":\"a\"}}"),
        Some("{\"sessionId\":1e15}"),
        Some("{\"SessionId\":\"a\"}"),
        Some("{\"session_id\":\"a\"}"),
    ];
    for b in bad {
        let e = call(&c, "message", b).unwrap_err();
        assert!(e.kind == ApiErrorKind::Http && e.status == 400, "{b:?}");
        assert_eq!(msg(&e), Some("Missing argument: sessionId"));
        assert!(e.is_refusal());
    }
    // The first missing one is named, even when another is present.
    assert_eq!(msg(&call(&c, "drop_message", Some("{\"index\":1}")).unwrap_err()), Some("Missing argument: sessionId"));
    assert_eq!(msg(&call(&c, "drop_message", Some("{\"sessionId\":\"s\"}")).unwrap_err()), Some("Missing argument: index"));
    assert_eq!(msg(&call(&c, "serve_pull", Some("{\"pr\":12}")).unwrap_err()), Some("Missing argument: prNumber"));
    assert_eq!(msg(&call(&c, "update_project", Some("{\"projectId\":7}")).unwrap_err()), Some("Missing argument: id"));
    // The NULL name has no counterpart.
    for u in ["", "operations", "revoke", "Projects", "sessions/abc", "../projects"] {
        let e = call(&c, u, Some("{}")).unwrap_err();
        assert!(e.kind == ApiErrorKind::Http && e.status == 400);
        assert_eq!(msg(&e), Some("Unknown call"));
    }
    assert_eq!(calls(&stub), 0);
}

#[test]
fn query_arguments_of_reads() {
    let stub = StubTransport::new();
    stub_json(&stub, 200, "{}");
    let c = client(&stub);
    check_url(&c, &stub, "code_reviews", Some("{\"pr\":12,\"repo\":\"owner/name\"}"), base!("pulls/12/code-reviews?repo=owner%2Fname"));
    assert_eq!(method(&stub), "GET");
    check_url(&c, &stub, "projects", None, base!("projects"));
    check_url(&c, &stub, "projects", Some("{}"), base!("projects"));
    check_url(&c, &stub, "projects", Some("[1,2]"), base!("projects"));
    check_url(&c, &stub, "pulls", Some("{\"repo\":\"o/r\",\"state\":\"open\"}"), base!("pulls?repo=o%2Fr&state=open"));
    check_url(&c, &stub, "pulls", Some("{\"q\":\"a b&c=d?e#f%\"}"), base!("pulls?q=a%20b%26c%3Dd%3Fe%23f%25"));
    check_url(&c, &stub, "pulls", Some("{\"q\":\"\u{f1}\"}"), base!("pulls?q=%C3%B1"));
    check_url(&c, &stub, "pulls", Some("{\"a key\":\"v\"}"), base!("pulls?a%20key=v"));
    check_url(&c, &stub, "pulls", Some("{\"empty\":\"\"}"), base!("pulls?empty="));
    check_url(&c, &stub, "pulls", Some("{\"on\":true,\"off\":false}"), base!("pulls?on=1&off=0"));
    check_url(
        &c,
        &stub,
        "pulls",
        Some("{\"page\":2,\"neg\":-1,\"half\":0.5,\"big\":1e15}"),
        base!("pulls?page=2&neg=-1&half=0.5&big=1000000000000000"),
    );
    // What has no place in a query is left out.
    check_url(&c, &stub, "pulls", Some("{\"gone\":null,\"obj\":{\"a\":1},\"page\":3}"), base!("pulls?page=3"));
    check_url(&c, &stub, "pulls", Some("{\"gone\":null}"), base!("pulls"));
    // An array repeats its parameter, skipping what has no place (#35).
    check_url(&c, &stub, "usage_all", Some("{\"project\":[\"a\",\"b\"]}"), base!("usage/all?project=a&project=b"));
    check_url(&c, &stub, "usage_all", Some("{\"project\":[\"a\",null,{},7,true]}"), base!("usage/all?project=a&project=7&project=1"));
    check_url(&c, &stub, "usage_all", Some("{\"project\":[],\"period\":\"7d\"}"), base!("usage/all?period=7d"));
    check_url(
        &c,
        &stub,
        "usage_all",
        Some("{\"period\":\"30d\",\"project\":[\"p:1\"],\"model\":[\"m/1\",\"m 2\"]}"),
        base!("usage/all?period=30d&project=p%3A1&model=m%2F1&model=m%202"),
    );
    // A DELETE carries its extra arguments in the query too, and never a body (#30).
    check_url(&c, &stub, "delete", Some("{\"sessionId\":\"s-70b\"}"), base!("sessions/s-70b"));
    assert_eq!(method(&stub), "DELETE");
    assert!(body(&stub).is_none());
    assert!(content_type(&stub).is_none());
    check_url(&c, &stub, "delete", Some("{\"sessionId\":\"s-70b\",\"force\":true}"), base!("sessions/s-70b?force=1"));
    check_url(&c, &stub, "drop_message", Some("{\"sessionId\":\"s\",\"index\":2,\"id\":\"q\"}"), base!("sessions/s/queue/2?id=q"));
}

#[test]
fn json_bodies_of_writes() {
    let stub = StubTransport::new();
    stub_json(&stub, 200, "{}");
    let c = client(&stub);
    let b = |stub: &StubTransport| body(stub).unwrap_or_default();
    // No arguments, or arguments that are not an object, send an empty object.
    let _ = call(&c, "start_session", None);
    assert_eq!(b(&stub), "{}");
    let _ = call(&c, "start_session", Some("[1,2]"));
    assert_eq!(b(&stub), "{}");
    let _ = call(&c, "start_session", Some("\"x\""));
    assert_eq!(b(&stub), "{}");
    // Values keep their JSON types in a body, nulls and nested values included.
    let _ = call(&c, "create_project", Some("{\"repo\":\"o/r\",\"n\":1.5,\"on\":false,\"none\":null,\"list\":[1,\"a\"],\"obj\":{\"k\":\"v\"}}"));
    assert_eq!(url(&stub), base!("settings/projects"));
    assert_eq!(method(&stub), "POST");
    assert_eq!(b(&stub), "{\"repo\":\"o/r\",\"n\":1.5,\"on\":false,\"none\":null,\"list\":[1,\"a\"],\"obj\":{\"k\":\"v\"}}");
    // The path argument is taken out; everything else stays.
    let _ = call(&c, "rename", Some("{\"sessionId\":\"abc\",\"autoCompact\":true}"));
    assert_eq!(url(&stub), base!("sessions/abc"));
    assert_eq!(method(&stub), "PATCH");
    assert_eq!(b(&stub), "{\"autoCompact\":true}");
    // An edit sends its lists whole, an empty one included, since each replaces what GitHub has.
    let _ = call(&c, "update_pull", Some("{\"pr\":7,\"repo\":\"o/r\",\"labels\":[\"bug\",\"good first issue\"],\"assignees\":[]}"));
    assert_eq!(url(&stub), base!("pulls/7"));
    assert_eq!(method(&stub), "PATCH");
    assert_eq!(b(&stub), "{\"repo\":\"o/r\",\"labels\":[\"bug\",\"good first issue\"],\"assignees\":[]}");
    let _ = call(&c, "update_issue", Some("{\"issue\":9,\"repo\":\"o/r\",\"title\":\"T\",\"body\":\"\"}"));
    assert_eq!(url(&stub), base!("issues/9"));
    assert_eq!(method(&stub), "PATCH");
    assert_eq!(b(&stub), "{\"repo\":\"o/r\",\"title\":\"T\",\"body\":\"\"}");
    // A code review's handling and a finding's verdict name the review and finding in the path; a null clears a field.
    let _ = call(&c, "update_code_review", Some("{\"pr\":7,\"reviewId\":21,\"repo\":\"o/r\",\"handlingStatus\":\"handled\"}"));
    assert_eq!(url(&stub), base!("pulls/7/code-reviews/21"));
    assert_eq!(method(&stub), "PATCH");
    assert_eq!(b(&stub), "{\"repo\":\"o/r\",\"handlingStatus\":\"handled\"}");
    let _ = call(
        &c,
        "update_code_review_finding",
        Some("{\"pr\":7,\"reviewId\":21,\"findingId\":102,\"repo\":\"o/r\",\"shouldFix\":null,\"verification\":\"plausible\"}"),
    );
    assert_eq!(url(&stub), base!("pulls/7/code-reviews/21/findings/102"));
    assert_eq!(method(&stub), "PATCH");
    assert_eq!(b(&stub), "{\"repo\":\"o/r\",\"shouldFix\":null,\"verification\":\"plausible\"}");
    // An approval names the head it approves; a withdrawal names the approval in the path.
    let _ = call(&c, "approve_pull", Some("{\"pr\":7,\"repo\":\"o/r\",\"headSha\":\"abc\",\"note\":\"Looked\"}"));
    assert_eq!(url(&stub), base!("pulls/7/approvals"));
    assert_eq!(method(&stub), "POST");
    assert_eq!(b(&stub), "{\"repo\":\"o/r\",\"headSha\":\"abc\",\"note\":\"Looked\"}");
    let _ = call(&c, "withdraw_pull_approval", Some("{\"pr\":7,\"approvalId\":5,\"repo\":\"o/r\"}"));
    assert_eq!(url(&stub), base!("pulls/7/approvals/5/withdraw"));
    assert_eq!(method(&stub), "POST");
    assert_eq!(b(&stub), "{\"repo\":\"o/r\"}");
    let _ = call(&c, "update_pull_branch", Some("{\"pr\":7,\"repo\":\"o/r\",\"headSha\":\"abc\",\"baseRef\":\"main\"}"));
    assert_eq!(url(&stub), base!("pulls/7/update-branch"));
    assert_eq!(method(&stub), "POST");
    assert_eq!(b(&stub), "{\"repo\":\"o/r\",\"headSha\":\"abc\",\"baseRef\":\"main\"}");
    let _ = call(&c, "compact", Some("{\"sessionId\":\"abc\"}"));
    assert_eq!(url(&stub), base!("sessions/abc/compact"));
    assert_eq!(b(&stub), "{}");
    let _ = call(&c, "clear", Some("{\"sessionId\":\"abc\"}"));
    assert_eq!(url(&stub), base!("sessions/abc/clear"));
    assert_eq!(method(&stub), "POST");
    // A start names its provider as `provider` and goes in the body; nothing goes in the query of a POST (#26).
    let _ = call(&c, "start_session", Some("{\"repo\":\"o/r\",\"provider\":2,\"prompt\":\"a&b\"}"));
    assert_eq!(url(&stub), base!("sessions"));
    assert_eq!(b(&stub), "{\"repo\":\"o/r\",\"provider\":2,\"prompt\":\"a&b\"}");
    // A path argument in the body of a write with the same name is taken once only.
    let _ = call(&c, "serve_pull", Some("{\"prNumber\":12,\"repo\":\"o/r\"}"));
    assert_eq!(url(&stub), base!("pulls/12/serve"));
    assert_eq!(b(&stub), "{\"repo\":\"o/r\"}");
    let _ = call(&c, "message", Some("{\"sessionId\":\"abc\",\"text\":\"Hi\",\"attachments\":[\"1a2b\"]}"));
    assert_eq!(b(&stub), "{\"text\":\"Hi\",\"attachments\":[\"1a2b\"]}");
    // Unicode text goes through as it is.
    let _ = call(&c, "message", Some("{\"sessionId\":\"abc\",\"text\":\"\u{a1}Hola \u{1f44b}\"}"));
    assert_eq!(sent(&stub).get("text").str(), Some("\u{a1}Hola \u{1f44b}"));
}

#[test]
fn a_run_profile_switch_names_the_session_in_the_path() {
    let stub = StubTransport::new();
    stub_json(&stub, 200, "{\"url\":\"https://8123.preview.example.com\",\"profile\":\"tenant-a\"}");
    let c = client(&stub);
    // The Run tab's profile dropdown: the session goes in the path, the profile in the body.
    let r = call(&c, "serve", Some("{\"sessionId\":\"run-1\",\"profile\":\"tenant-a\"}")).unwrap();
    assert_eq!(url(&stub), base!("sessions/run-1/serve"));
    assert_eq!(method(&stub), "POST");
    assert_eq!(body(&stub).as_deref(), Some("{\"profile\":\"tenant-a\"}"));
    assert_eq!(r.get("profile").str(), Some("tenant-a"));
    // Without a profile the server serves the one it served last.
    let _ = call(&c, "serve", Some("{\"sessionId\":\"run-1\"}"));
    assert_eq!(url(&stub), base!("sessions/run-1/serve"));
    assert_eq!(body(&stub).as_deref(), Some("{}"));
}

#[test]
fn the_preview_access_token_is_a_plain_read() {
    let stub = StubTransport::new();
    stub_json(&stub, 200, "{\"clientId\":\"id.access\",\"clientSecret\":\"s3cret\",\"hostSuffix\":\"preview.example.com\"}");
    let c = client(&stub);
    // The Run tab reads it with no arguments: nothing in the path or the query.
    let r = call(&c, "preview_access", Some("{}")).unwrap();
    assert_eq!(url(&stub), base!("preview/access"));
    assert_eq!(method(&stub), "GET");
    assert_eq!(r.get("clientId").str(), Some("id.access"));
    assert_eq!(r.get("clientSecret").str(), Some("s3cret"));
    assert_eq!(r.get("hostSuffix").str(), Some("preview.example.com"));
    // No tunnel or no service token on the server: a 404, after which the browser opens without one.
    stub.reset();
    stub_json(&stub, 404, "{\"error\":\"No preview service token is configured.\"}");
    let e = call(&c, "preview_access", Some("{}")).unwrap_err();
    assert_eq!(e.status, 404);
    assert!(e.is_refusal());
}

#[test]
fn the_set_flag_is_always_sent_true() {
    let stub = StubTransport::new();
    stub_json(&stub, 200, "{}");
    let c = client(&stub);
    let _ = call(&c, "review", Some("{\"repo\":\"o/r\",\"pr\":4}"));
    assert_eq!(url(&stub), base!("sessions"));
    assert_eq!(body(&stub).as_deref(), Some("{\"repo\":\"o/r\",\"pr\":4,\"review\":true}"));
    let _ = call(&c, "review", Some("{\"review\":false,\"repo\":\"o/r\"}"));
    assert_eq!(body(&stub).as_deref(), Some("{\"review\":true,\"repo\":\"o/r\"}"));
    let _ = call(&c, "review", None);
    assert_eq!(body(&stub).as_deref(), Some("{\"review\":true}"));
    let _ = call(&c, "qa", Some("{\"repo\":\"o/r\"}"));
    assert_eq!(body(&stub).as_deref(), Some("{\"repo\":\"o/r\",\"qa\":true}"));
    // A plain start does not carry either flag.
    let _ = call(&c, "start_session", Some("{\"repo\":\"o/r\"}"));
    assert_eq!(body(&stub).as_deref(), Some("{\"repo\":\"o/r\"}"));
}

#[test]
fn the_session_list_is_cut_to_the_requested_repo_here() {
    let stub = StubTransport::new();
    stub_json(
        &stub,
        200,
        "{\"sessions\":[{\"id\":\"a\",\"repo\":\"o/r\"},{\"id\":\"b\",\"repo\":\"o/other\"},{\"id\":\"c\"},{\"id\":\"d\",\"repo\":\"O/R\"},\
         {\"id\":\"e\",\"repo\":\"o/r\"},{\"id\":\"f\",\"repo\":7}],\"total\":6}",
    );
    let c = client(&stub);
    let r = call(&c, "sessions", Some("{\"repo\":\"o/r\",\"status\":\"idle\"}")).unwrap();
    assert_eq!(url(&stub), base!("sessions?status=idle"));
    let rows = r.get("sessions");
    assert_eq!(rows.count(), 2);
    assert_eq!(rows.at(0).get("id").str(), Some("a"));
    assert_eq!(rows.at(1).get("id").str(), Some("e"));
    assert_eq!(r.get("total").int_or(0), 6);
    // Without a repo nothing is cut.
    let r = call(&c, "sessions", Some("{}")).unwrap();
    assert_eq!(r.get("sessions").count(), 6);
    assert_eq!(url(&stub), base!("sessions"));
    // A repo nothing matches leaves an empty list, and an answer without a list gains an empty one.
    let r = call(&c, "sessions", Some("{\"repo\":\"x/y\"}")).unwrap();
    assert!(r.get("sessions").is_array());
    assert_eq!(r.get("sessions").count(), 0);
    set_body(&stub, "{\"total\":0}");
    let r = call(&c, "sessions", Some("{\"repo\":\"o/r\"}")).unwrap();
    assert!(r.get("sessions").is_array());
    assert_eq!(r.get("sessions").count(), 0);
    // A failed read is not cut and stays an error.
    stub_json(&stub, 500, "{\"error\":\"Boom\"}");
    let e = call(&c, "sessions", Some("{\"repo\":\"o/r\"}")).unwrap_err();
    assert!(e.kind == ApiErrorKind::Http && e.status == 500);
    assert_eq!(msg(&e), Some("Boom"));
    // The filter is only for the list route: elsewhere `repo` is an ordinary argument.
    stub_json(&stub, 200, "{\"sessions\":[{\"repo\":\"x\"}]}");
    let r = call(&c, "pulls", Some("{\"repo\":\"o/r\"}")).unwrap();
    assert_eq!(url(&stub), base!("pulls?repo=o%2Fr"));
    assert_eq!(r.get("sessions").count(), 1);
}

#[test]
fn the_callers_arguments_are_left_as_they_were() {
    let stub = StubTransport::new();
    stub_json(&stub, 200, "{\"sessions\":[]}");
    let c = client(&stub);
    let args = parse("{\"sessionId\":\"abc\",\"text\":\"Hi\"}");
    let before = args.serialize(false);
    let _ = c.call("message", &args, 0);
    let _ = c.call("review", &args, 0);
    let _ = c.call("sessions", &args, 0);
    assert_eq!(args.serialize(false), before);
}

#[test]
fn timeouts_reach_the_transport() {
    let stub = StubTransport::new();
    stub_json(&stub, 200, "{\"text\":\"t\",\"file\":{\"id\":\"f\"}}");
    let c = client(&stub);
    let timeout = |s: &StubTransport| s.state().last_timeout;
    let _ = c.call("projects", &Json::Null, 0);
    assert_eq!(timeout(&stub), 30000);
    let _ = c.call("projects", &Json::Null, 600000);
    assert_eq!(timeout(&stub), 600000);
    let _ = c.transcribe(b"a", None);
    assert_eq!(timeout(&stub), 150000);
    let _ = c.upload(Some("f"), b"a");
    assert_eq!(timeout(&stub), 120000);
    let _ = c.discovery();
    assert_eq!(timeout(&stub), 30000);
}

#[test]
fn request_size_limit_boundary() {
    let stub = StubTransport::new();
    stub_json(&stub, 200, "{}");
    let c = client(&stub);
    // {"t":"..."} is the text plus eight bytes.
    let limit = 1048576usize;
    let n = limit - 8;
    let mut args = Json::object();
    args.set("t", "x".repeat(n));
    assert!(c.call("start_session", &args, 0).is_ok());
    assert_eq!(calls(&stub), 1);
    assert_eq!(stub.state().last_body_len, limit);
    let mut args = Json::object();
    args.set("t", "x".repeat(n + 1));
    let e = c.call("start_session", &args, 0).unwrap_err();
    assert_eq!(e.kind, ApiErrorKind::OversizedRequest);
    assert_eq!(calls(&stub), 1);
    assert!(!e.is_refusal());
    // Reads have no body to limit.
    let mut args = Json::object();
    args.set("q", "q".repeat(limit));
    assert!(c.call("pulls", &args, 0).is_ok());
    assert_eq!(calls(&stub), 2);
}

// MARK: - Answers

#[test]
fn successful_answers_need_json() {
    let stub = StubTransport::new();
    let c = client(&stub);
    let json_types =
        ["application/json", "application/json; charset=utf-8", "Application/JSON", " application/json ; charset=UTF-8", "APPLICATION/JSON;"];
    for t in json_types {
        stub_json(&stub, 200, "{\"a\":1}");
        set_type(&stub, Some(t));
        let r = c.call("projects", &Json::Null, 0).unwrap_or_else(|_| panic!("refused {t}"));
        assert_eq!(r.get("a").int_or(0), 1);
    }
    let other_types = [
        None,
        Some(""),
        Some("text/html"),
        Some("text/plain"),
        Some("application/problem+json"),
        Some("application/jsonp"),
        Some("application/json-seq"),
        Some("text/json"),
        Some("application"),
    ];
    for t in other_types {
        stub_json(&stub, 200, "{\"a\":1}");
        set_type(&stub, t);
        let e = c.call("projects", &Json::Null, 0).unwrap_err();
        assert_eq!(e.kind, ApiErrorKind::NonJson, "{t:?}");
        assert_eq!(e.status, 200);
    }
    // Every 2xx is a success when its body is JSON.
    stub_json(&stub, 201, "{\"id\":\"x\"}");
    assert!(c.call("start_session", &Json::Null, 0).is_ok());
    stub_json(&stub, 299, "[]");
    assert!(c.call("projects", &Json::Null, 0).unwrap().is_array());
    // JSON that is not an object still comes back.
    stub_json(&stub, 200, "null");
    assert!(c.call("projects", &Json::Null, 0).unwrap().is_null());
    // An empty or broken body is not an answer, 204 included.
    for b in ["", "{", "{\"a\":}", "<html></html>", "{} trailing"] {
        stub_json(&stub, 200, b);
        assert_eq!(c.call("projects", &Json::Null, 0).unwrap_err().kind, ApiErrorKind::NonJson, "{b}");
    }
    // A JSON error body on a success is still the success.
    stub_json(&stub, 200, "{\"error\":\"ignored\"}");
    assert_eq!(c.call("projects", &Json::Null, 0).unwrap().get("error").str(), Some("ignored"));
}

#[test]
fn redirects_of_any_kind_are_refused() {
    let stub = StubTransport::new();
    let c = client(&stub);
    for code in [300, 301, 302, 303, 304, 307, 308, 399] {
        stub_json(&stub, code, "{\"ok\":true}");
        let e = c.call("projects", &Json::Null, 0).unwrap_err();
        assert_eq!(e.kind, ApiErrorKind::Redirected);
        assert_eq!(e.status, code);
        assert!(e.message.is_none());
        assert!(!e.unauthorized());
        assert!(!e.is_refusal());
    }
}

#[test]
fn error_answers_keep_the_servers_words_or_the_status() {
    let stub = StubTransport::new();
    let c = client(&stub);
    stub_json(&stub, 422, "{\"error\":\"Repository is required\",\"field\":\"repo\"}");
    let e = c.call("create_project", &Json::Null, 0).unwrap_err();
    assert!(e.kind == ApiErrorKind::Http && e.status == 422);
    assert_eq!(msg(&e), Some("Repository is required"));
    assert!(e.retry_after < 0.0);
    assert_eq!(e.description(), "Repository is required (HTTP 422)");
    assert!(e.has_server_message);
    let copy = e.clone();
    assert!(copy.has_server_message);
    assert_eq!(msg(&copy), Some("Repository is required"));
    assert!(!ApiError::new(ApiErrorKind::Network, 0, Some("Timeout"), -1.0).has_server_message);
    let fallback = [
        (400, "bad request"),
        (401, "unauthorized"),
        (403, "forbidden"),
        (404, "not found"),
        (405, "method not allowed"),
        (408, "request timeout"),
        (409, "conflict"),
        (413, "request too large"),
        (422, "unprocessable entity"),
        (429, "too many requests"),
        (500, "internal server error"),
        (502, "bad gateway"),
        (503, "service unavailable"),
        (504, "gateway timeout"),
        (418, "request failed"),
        (501, "request failed"),
        (100, "request failed"),
        (600, "request failed"),
    ];
    for (status, text) in fallback {
        // An HTML error page, a JSON body without a string `error`, and a JSON body that does not parse all fall back
        // to the status.
        stub_json(&stub, status, "<html>Bad gateway</html>");
        set_type(&stub, Some("text/html"));
        let e = c.call("projects", &Json::Null, 0).unwrap_err();
        assert_eq!(e.kind, ApiErrorKind::Http);
        assert_eq!(e.status, status);
        assert_eq!(msg(&e), Some(text));
        assert!(!e.has_server_message);
        for b in ["{\"error\":{\"code\":7},\"message\":\"nope\"}", "{\"error\":", "{\"error\":\"\"}"] {
            stub_json(&stub, status, b);
            let e = c.call("projects", &Json::Null, 0).unwrap_err();
            assert_eq!(msg(&e), Some(text), "{status} {b}");
            assert!(!e.has_server_message);
        }
    }
    // The server's `error` is read only from a JSON answer.
    stub_json(&stub, 400, "{\"error\":\"Hidden\"}");
    set_type(&stub, Some("text/plain"));
    assert_eq!(msg(&c.call("projects", &Json::Null, 0).unwrap_err()), Some("bad request"));
    stub_json(&stub, 403, "{\"error\":\"Admin token required\"}");
    let e = c.call("settings_projects", &Json::Null, 0).unwrap_err();
    assert!(!e.unauthorized());
    assert!(e.is_refusal());
    assert_eq!(e.description(), "Access denied: Admin token required");
    stub_json(&stub, 401, "{\"error\":\"Token expired\"}");
    let e = c.call("projects", &Json::Null, 0).unwrap_err();
    assert!(e.unauthorized());
    assert_eq!(msg(&e), Some("Token expired"));
    assert_eq!(e.description(), "This token has expired or was revoked. Reconnect with a new token.");
    assert!(e.has_server_message);
}

#[test]
fn error_answers_keep_the_servers_code() {
    let stub = StubTransport::new();
    let c = client(&stub);
    stub_json(
        &stub,
        409,
        "{\"error\":\"o/r PR #7 has used 3 of its 3 code review rounds.\",\"code\":\"review_round_limit\",\"reviewRounds\":{\"used\":3}}",
    );
    let e = call(&c, "action", Some("{\"repo\":\"o/r\",\"action\":\"review\",\"prNumber\":7}")).unwrap_err();
    assert_eq!(e.status, 409);
    assert_eq!(e.code.as_deref(), Some("review_round_limit"));
    assert_eq!(msg(&e), Some("o/r PR #7 has used 3 of its 3 code review rounds."));
    assert!(e.is_review_round_limit());
    assert!(e.is_refusal());
    // A copy keeps the code; a fresh error has none.
    let copy = e.clone();
    assert_eq!(copy.code.as_deref(), Some("review_round_limit"));
    assert!(copy.is_review_round_limit());
    assert!(ApiError::new(ApiErrorKind::Http, 409, Some("again"), -1.0).code.is_none());
    // Another refusal of a review, an empty or non-string code, and a code outside JSON are not the round limit.
    stub_json(&stub, 409, "{\"error\":\"Round 2 is already being reviewed\",\"code\":\"review_round_in_progress\"}");
    let e = c.call("projects", &Json::Null, 0).unwrap_err();
    assert_eq!(e.code.as_deref(), Some("review_round_in_progress"));
    assert!(!e.is_review_round_limit());
    stub_json(&stub, 409, "{\"error\":\"Conflict\",\"code\":\"\"}");
    assert!(c.call("projects", &Json::Null, 0).unwrap_err().code.is_none());
    stub_json(&stub, 409, "{\"error\":\"Conflict\",\"code\":7}");
    assert!(c.call("projects", &Json::Null, 0).unwrap_err().code.is_none());
    stub_json(&stub, 409, "{\"code\":\"review_round_limit\"}");
    set_type(&stub, Some("text/plain"));
    let e = c.call("projects", &Json::Null, 0).unwrap_err();
    assert!(e.code.is_none());
    assert!(!e.is_review_round_limit());
    // The code alone is not enough: only a 409 is the limit.
    stub_json(&stub, 400, "{\"error\":\"Bad\",\"code\":\"review_round_limit\"}");
    let e = c.call("projects", &Json::Null, 0).unwrap_err();
    assert_eq!(e.code.as_deref(), Some("review_round_limit"));
    assert!(!e.is_review_round_limit());
}

#[test]
fn retry_after_is_read_from_any_error_answer() {
    let stub = StubTransport::new();
    let c = client(&stub);
    let projects = || c.call("projects", &Json::Null, 0).unwrap_err();
    stub_json(&stub, 429, "{\"error\":\"Too many\"}");
    set_retry(&stub, Some("30"));
    let e = projects();
    assert!(e.status == 429 && e.retry_after == 30.0);
    assert_eq!(e.description(), "The server is rate limiting requests. Updates will resume after a delay.");
    stub_json(&stub, 429, "{}");
    set_retry(&stub, Some("Fri, 01 Jan 2100 00:00:00 GMT"));
    let e = projects();
    assert!(e.retry_after > 2000000000.0);
    assert_eq!(msg(&e), Some("too many requests"));
    stub_json(&stub, 429, "{}");
    set_retry(&stub, Some("Thu, 01 Jan 1970 00:00:00 GMT"));
    assert_eq!(projects().retry_after, 0.0);
    stub_json(&stub, 429, "{}");
    set_retry(&stub, Some("soon"));
    assert!(projects().retry_after < 0.0);
    stub_json(&stub, 503, "{}");
    set_retry(&stub, Some(" 120 "));
    let e = projects();
    assert!(e.status == 503 && e.retry_after == 120.0);
    assert!(!e.is_refusal());
    stub_json(&stub, 503, "{}");
    assert!(projects().retry_after < 0.0);
    // A write that was rate limited is reported once, not retried.
    stub_json(&stub, 429, "{}");
    set_retry(&stub, Some("1"));
    let before = calls(&stub);
    assert!(call(&c, "message", Some("{\"sessionId\":\"s\",\"text\":\"x\"}")).is_err());
    assert_eq!(calls(&stub), before + 1);
}

#[test]
fn network_failures_say_why() {
    let stub = StubTransport::new();
    fail(&stub, Some("Could not connect to the server."));
    let c = client(&stub);
    let e = c.call("projects", &Json::Null, 0).unwrap_err();
    assert_eq!(e.kind, ApiErrorKind::Network);
    assert_eq!(msg(&e), Some("Could not connect to the server."));
    assert!(e.status == 0 && e.retry_after < 0.0);
    assert!(!e.is_refusal());
    assert!(!e.unauthorized());
    assert_eq!(e.description(), "Could not connect to the server.");
    stub.state().fail_message = None;
    let e = c.call("projects", &Json::Null, 0).unwrap_err();
    assert_eq!(e.kind, ApiErrorKind::Network);
    assert_eq!(msg(&e), Some("The server could not be reached."));
    let before = calls(&stub);
    assert!(call(&c, "merge_pull", Some("{\"pr\":3}")).is_err());
    assert_eq!(calls(&stub), before + 1);
    assert_eq!(c.transcribe(b"a", None).unwrap_err().kind, ApiErrorKind::Network);
    assert_eq!(c.upload(Some("a"), b"a").unwrap_err().kind, ApiErrorKind::Network);
    assert_eq!(c.discovery().unwrap_err().kind, ApiErrorKind::Network);
    assert_eq!(c.catalog().unwrap_err().kind, ApiErrorKind::Network);
}

#[test]
fn a_success_needs_no_error_to_fill() {
    // There is no error out-parameter in Rust; the Result carries it. The calls still behave.
    let stub = StubTransport::new();
    stub_json(&stub, 200, "{}");
    let c = client(&stub);
    assert!(c.call("projects", &Json::Null, 0).is_ok());
    stub_json(&stub, 500, "{}");
    assert!(c.call("projects", &Json::Null, 0).is_err());
    assert!(c.call("nope", &Json::Null, 0).is_err());
}

// MARK: - Discovery and catalog

#[test]
fn discovery_reads_the_client_record_and_refuses_other_versions() {
    let stub = StubTransport::new();
    let c = client(&stub);
    stub_json(
        &stub,
        200,
        "{\"version\":1,\"client\":{\"id\":\"d1\",\"label\":\"Laptop\",\"repos\":[\"a/b\",\"c/d\"],\"permission\":\"manage\",\"expiresAt\":5},\"transcribe\":false}",
    );
    let d = c.discovery().unwrap();
    assert_eq!(url(&stub), BASE);
    assert_eq!(method(&stub), "GET");
    assert!(body(&stub).is_none());
    assert_eq!(d.version, 1);
    assert_eq!(d.device.id, "d1");
    assert_eq!(d.device.label, "Laptop");
    assert_eq!(d.device.repos.len(), 2);
    assert_eq!(d.transcribe, 0);
    for v in ["0", "2", "-1", "100"] {
        stub_json(
            &stub,
            200,
            &format!("{{\"version\":{v},\"client\":{{\"id\":\"d\",\"label\":\"L\",\"repos\":[],\"permission\":\"read\",\"expiresAt\":0}}}}"),
        );
        let e = c.discovery().unwrap_err();
        let expected = if v == "-1" { ApiErrorKind::NonJson } else { ApiErrorKind::IncompatibleVersion };
        assert_eq!(e.kind, expected, "version {v}");
    }
    // No version, a string version or a fraction is not this API's answer.
    let bodies = [
        "{\"client\":{\"id\":\"d\",\"label\":\"L\",\"repos\":[],\"permission\":\"read\",\"expiresAt\":0}}",
        "{\"version\":\"1\",\"client\":{\"id\":\"d\",\"label\":\"L\",\"repos\":[],\"permission\":\"read\",\"expiresAt\":0}}",
        "{\"version\":1.5,\"client\":{\"id\":\"d\",\"label\":\"L\",\"repos\":[],\"permission\":\"read\",\"expiresAt\":0}}",
        "{\"version\":1}",
        "{\"version\":1,\"client\":{}}",
        "[]",
        "null",
        // The mobile API's `device` record is not read (#26).
        "{\"version\":1,\"device\":{\"id\":\"d\",\"label\":\"L\",\"repos\":[],\"permission\":\"read\",\"expiresAt\":0}}",
    ];
    for b in bodies {
        stub_json(&stub, 200, b);
        assert_eq!(c.discovery().unwrap_err().kind, ApiErrorKind::NonJson, "{b}");
    }
    stub_json(&stub, 401, "{\"error\":\"Unknown token\"}");
    let e = c.discovery().unwrap_err();
    assert!(e.unauthorized());
    assert_eq!(msg(&e), Some("Unknown token"));
    stub_json(&stub, 302, "");
    set_type(&stub, Some("text/html"));
    assert_eq!(c.discovery().unwrap_err().kind, ApiErrorKind::Redirected);
}

#[test]
fn catalog_errors() {
    let stub = StubTransport::new();
    let c = client(&stub);
    stub_json(&stub, 404, "{\"error\":\"Not found\"}");
    let e = c.catalog().unwrap_err();
    assert!(e.kind == ApiErrorKind::Http && e.status == 404);
    assert_eq!(url(&stub), base!("openapi.json"));
    stub_json(&stub, 200, "<html>");
    set_type(&stub, Some("text/html"));
    assert_eq!(c.catalog().unwrap_err().kind, ApiErrorKind::NonJson);
}

// MARK: - Raw bodies

#[test]
fn transcribe_sends_the_recorded_type_and_reads_text() {
    let stub = StubTransport::new();
    stub_json(&stub, 200, "{\"text\":\"\"}");
    let c = client(&stub);
    let audio = [0x1Au8, 0x45, 0x00, 0xDF, 0xA3];
    assert_eq!(c.transcribe(&audio, Some("audio/webm;codecs=opus")).unwrap(), "");
    // No language query any more (#26).
    assert_eq!(url(&stub), base!("transcribe"));
    assert_eq!(method(&stub), "POST");
    {
        let s = stub.state();
        assert_eq!(s.last_content_type.as_deref(), Some("audio/webm;codecs=opus"));
        assert_eq!(s.last_body_len, audio.len());
        assert_eq!(s.last_body.as_deref(), Some(&audio[..]));
        assert_eq!(s.last_accept.as_deref(), Some("application/json"));
    }
    set_body(&stub, "{\"text\":\"\u{bf}Qu\u{e9} tal?\"}");
    assert_eq!(c.transcribe(&audio, Some("audio/wav")).unwrap(), "\u{bf}Qu\u{e9} tal?");
    set_body(&stub, "{\"text\":42}");
    assert_eq!(c.transcribe(&audio[..1], None).unwrap_err().kind, ApiErrorKind::NonJson);
    set_status(&stub, 413);
    set_body(&stub, "{\"error\":\"Audio too long\"}");
    let e = c.transcribe(&audio[..1], None).unwrap_err();
    assert!(e.kind == ApiErrorKind::Http && e.status == 413);
    assert_eq!(msg(&e), Some("Audio too long"));
    stub_json(&stub, 200, "{\"text\":\"x\"}");
    set_type(&stub, Some("text/plain"));
    assert_eq!(c.transcribe(&audio[..1], None).unwrap_err().kind, ApiErrorKind::NonJson);
}

#[test]
fn upload_names_ride_encoded_in_the_query() {
    let stub = StubTransport::new();
    stub_json(&stub, 201, "{\"file\":{\"id\":\"f1\"}}");
    let c = client(&stub);
    let names = [
        (Some("report.pdf"), "report.pdf"),
        (None, "file"),
        (Some(""), "file"),
        (Some("a/b\\c.txt"), "a%2Fb%5Cc.txt"),
        (Some("q?x=1&y=2#z.txt"), "q%3Fx%3D1%26y%3D2%23z.txt"),
        (Some("caf\u{e9} \u{2615}.png"), "caf%C3%A9%20%E2%98%95.png"),
        (Some("100%.txt"), "100%25.txt"),
        (Some("+plus.txt"), "%2Bplus.txt"),
        (Some("~_-."), "~_-."),
    ];
    for (name, query) in names {
        assert_eq!(c.upload(name, b"x").unwrap(), "f1");
        assert_eq!(url(&stub), format!("{BASE}uploads?name={query}"));
        assert_eq!(content_type(&stub).as_deref(), Some("application/octet-stream"));
        assert_eq!(method(&stub), "POST");
    }
    // An empty file is still sent.
    assert_eq!(c.upload(Some("empty.txt"), b"").unwrap(), "f1");
    assert_eq!(stub.state().last_body_len, 0);
    // An empty id, a missing file record or a non-string id is not an answer.
    for b in ["{\"file\":{\"id\":\"\"}}", "{\"file\":{}}", "{\"id\":\"f1\"}", "{\"file\":{\"id\":7}}", "{\"file\":\"f1\"}"] {
        stub_json(&stub, 201, b);
        assert_eq!(c.upload(Some("a"), b"x").unwrap_err().kind, ApiErrorKind::NonJson, "{b}");
    }
    stub_json(&stub, 413, "{\"error\":\"Too large\"}");
    let e = c.upload(Some("a"), b"x").unwrap_err();
    assert!(e.kind == ApiErrorKind::Http && e.status == 413);
    assert_eq!(msg(&e), Some("Too large"));
}

#[test]
fn session_tools_build_requests_from_the_published_operations() {
    let stub = StubTransport::new();
    stub_json(&stub, 200, r#"{"ok":true}"#);
    let c = client(&stub);
    let cases = [
        ("sessionsBtw", "POST", "sessions/s%2F%201/btw", r#"{"id":"s/ 1","text":"What happened?"}"#, Some(r#"{"text":"What happened?"}"#)),
        ("sessionsAlarms", "GET", "sessions/s%2F%201/alarms", r#"{"id":"s/ 1"}"#, None),
        (
            "sessionsCreateAlarm", "POST", "sessions/s%2F%201/alarms",
            r#"{"id":"s/ 1","prompt":"Continue","schedule":{"type":"daily","time":"09:30","timeZone":"America/Caracas"}}"#,
            Some(r#"{"prompt":"Continue","schedule":{"type":"daily","time":"09:30","timeZone":"America/Caracas"}}"#),
        ),
        ("sessionsDeleteAlarm", "DELETE", "sessions/s%2F%201/alarms/a%2B%3F", r#"{"id":"s/ 1","alarmId":"a+?"}"#, None),
        ("sessionsRecovery", "GET", "sessions/s%2F%201/recovery", r#"{"id":"s/ 1"}"#, None),
        ("sessionsResume", "POST", "sessions/s%2F%201/recovery", r#"{"id":"s/ 1","fingerprint":"f1"}"#, Some(r#"{"fingerprint":"f1"}"#)),
        ("tasksGet", "GET", "tasks/s%2F%201", r#"{"id":"s/ 1"}"#, None),
    ];
    for (op, verb, path, args, payload) in cases {
        check_url(&c, &stub, op, Some(args), &format!("{BASE}{path}"));
        assert_eq!(method(&stub), verb, "{op}");
        assert_eq!(stub.state().last_body_json(), payload.map(parse), "{op}");
    }
    stub_json(&stub, 409, r#"{"error":"Reload the recovery report"}"#);
    let error = call(&c, "sessionsResume", Some(r#"{"id":"s/ 1","fingerprint":"f1"}"#)).unwrap_err();
    assert_eq!(error.status, 409);
    assert_eq!(msg(&error), Some("Reload the recovery report"));
}

#[test]
fn session_tools_publish_raw_bytes_with_the_file_name_in_the_query() {
    let route = api_route("session-filesPublish").unwrap();
    assert_eq!((route.method, route.path), ("POST", "sessions/{id}/files"));
    let stub = StubTransport::new();
    let answer = r#"{"name":"report #1.bin","size":3,"url":"https://download.example/report"}"#;
    stub_json(&stub, 200, answer);
    let c = client(&stub);
    let bytes = b"\x00\xff\n";
    assert_eq!(c.publish_session_file("s/ 1", "report #1.bin", bytes, None).unwrap(), parse(answer));
    assert_eq!(method(&stub), "POST");
    assert_eq!(url(&stub), base!("sessions/s%2F%201/files?name=report%20%231.bin"));
    assert_eq!(content_type(&stub).as_deref(), Some("application/octet-stream"));
    assert_eq!(stub.state().last_body.as_deref(), Some(bytes.as_slice()));
    c.publish_session_file("s/ 1", "empty.txt", b"", None).unwrap();
    assert_eq!(stub.state().last_body_len, 0);
    assert!(c.publish_session_file("", "report.bin", bytes, None).is_err());
    assert_eq!(calls(&stub), 2);

    stub_json(&stub, 503, r#"{"error":"Upload capacity is busy"}"#);
    let error = c.publish_session_file("s", "report.bin", bytes, None).unwrap_err();
    assert_eq!(msg(&error), Some("Upload capacity is busy"));
}

#[test]
fn upload_limit_boundary() {
    let stub = StubTransport::new();
    stub_json(&stub, 201, "{\"file\":{\"id\":\"big\"}}");
    let c = client(&stub);
    assert_eq!(API_UPLOAD_LIMIT, 524288000);
    // The fake records only the length: boundary checks must not copy the 500 MiB buffer. A zeroed allocation is
    // committed lazily, so the buffer itself costs little.
    stub.state().record_only = true;
    let bytes = vec![0u8; API_UPLOAD_LIMIT + 1];
    assert_eq!(c.upload(Some("max.bin"), &bytes[..API_UPLOAD_LIMIT]).unwrap(), "big");
    {
        let s = stub.state();
        assert_eq!(s.calls, 1);
        assert_eq!(s.last_body_len, API_UPLOAD_LIMIT);
        assert!(s.last_body.is_none());
    }
    let e = c.upload(Some("over.bin"), &bytes).unwrap_err();
    assert!(e.kind == ApiErrorKind::Http && e.status == 413);
    assert!(e.is_refusal());
    assert_eq!(msg(&e), Some("The file exceeds the server\u{2019}s 500 MiB limit for an attachment."));
    assert_eq!(calls(&stub), 1);
    let cancel = Arc::new(ApiStreamCancel::new());
    cancel.cancel();
    let e = c.upload_cancellable(Some("cancelled"), &bytes[..1], Some(&cancel)).unwrap_err();
    assert_eq!(e.kind, ApiErrorKind::Cancelled);
    assert_eq!(calls(&stub), 1);
    let cancel = Arc::new(ApiStreamCancel::new());
    stub.state().cancel_on_send = Some(cancel.clone());
    let e = c.upload_cancellable(Some("late"), &bytes[..1], Some(&cancel)).unwrap_err();
    assert_eq!(e.kind, ApiErrorKind::Cancelled);
    assert_eq!(calls(&stub), 2);
}

// MARK: - Retry-After

#[test]
fn retry_after_seconds() {
    let r = |v: &str, now: i64| api_retry_after(Some(v), now);
    assert_eq!(r("0", 0), 0.0);
    assert_eq!(r("120", 1000), 120.0);
    assert_eq!(r(" 7 ", 0), 7.0);
    assert_eq!(r("\t7\r\n", 0), 7.0);
    assert_eq!(r("1.5", 0), 1.5);
    assert_eq!(r("-0.5", 0), 0.0);
    assert_eq!(r("86400", 0), 86400.0);
    for bad in ["", "   ", "12abc", "12 34", "inf", "nan", "1e999"] {
        assert!(r(bad, 0) < 0.0, "{bad}");
    }
}

#[test]
fn retry_after_http_dates() {
    let r = |v: &str, now: i64| api_retry_after(Some(v), now);
    // 2015-10-21T07:28:00Z
    let when = 1445412480i64;
    assert_eq!(r("Wed, 21 Oct 2015 07:28:00 GMT", when - 30), 30.0);
    assert_eq!(r("Wed, 21 Oct 2015 07:28:00 GMT", when), 0.0);
    assert_eq!(r("Wed, 21 Oct 2015 07:28:00 GMT", when + 3600), 0.0);
    assert_eq!(r("  Wed, 21 Oct 2015 07:28:00 GMT  ", when - 1), 1.0);
    assert_eq!(r("wed, 21 oct 2015 07:28:00 gmt", when - 5), 5.0);
    assert_eq!(r("Thu, 31 Dec 2099 23:59:59 GMT", 4102444799 - 60), 60.0);
    assert_eq!(r("Sat, 29 Feb 2020 12:00:00 GMT", 1582977600 - 10), 10.0);
    let months = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let firsts = [
        1704067200i64, 1706745600, 1709251200, 1711929600, 1714521600, 1717200000, 1719792000, 1722470400, 1725148800,
        1727740800, 1730419200, 1733011200,
    ];
    for (m, first) in months.iter().zip(firsts) {
        assert_eq!(r(&format!("Mon, 01 {m} 2024 00:00:00 GMT"), first - 100), 100.0, "{m}");
    }
    let bad = [
        "Wed, 21 Foo 2015 07:28:00 GMT",
        "Wed, 32 Oct 2015 07:28:00 GMT",
        "Wed, 21 Oct 2015 24:00:00 GMT",
        "Wed, 21 Oct 2015 07:60:00 GMT",
        "Wed, 21 Oct 2015 07:28:00",
        "Wednesday, 21-Oct-15 07:28:00 GMT",
        "Wed Oct 21 07:28:00 2015",
        "2015-10-21T07:28:00Z",
        "Wed, 21 Oct",
    ];
    for b in bad {
        assert!(r(b, 0) < 0.0, "read {b}");
    }
}

#[test]
fn browser_stream_route_and_cancellation() {
    let stub = StubTransport::new();
    let c = client(&stub);
    let route = api_route("browser_stream").unwrap();
    assert_eq!(route.method, "GET");
    assert_eq!(route.path, "sessions/{sessionId}/browser/stream");
    let mut emit = |_: &str, _: &[u8]| {};
    let cancel = ApiStreamCancel::new();
    cancel.cancel();
    let args = parse("{\"sessionId\":\"s1\"}");
    assert_eq!(c.stream("browser_stream", &args, &cancel, &mut || {}, &mut emit).unwrap_err().kind, ApiErrorKind::Cancelled);
    assert_eq!(calls(&stub), 0);
    let cancel = ApiStreamCancel::new();
    assert_eq!(c.stream("browser_stream", &Json::Null, &cancel, &mut || {}, &mut emit).unwrap_err().status, 400);
    assert_eq!(c.stream("browser_on", &args, &cancel, &mut || {}, &mut emit).unwrap_err().status, 400);
    assert_eq!(c.stream("unknown_stream", &args, &cancel, &mut || {}, &mut emit).unwrap_err().status, 400);
    assert_eq!(calls(&stub), 0);
}


#[test]
fn final_catalog_transport_and_session_requests() {
    let stub = StubTransport::new();
    let c = client(&stub);
    stub_json(&stub, 200, CATALOG);
    let routes = c.catalog().unwrap();
    assert!(routes_allow(&routes, "POST", "sessions/7/messages", Some("manage")));
    assert!(!routes_allow(&routes, "POST", "sessions/7/messages", Some("read")));
    let operations = ["start_session", "message", "cancel", "compact"];
    for (i, op) in operations.iter().enumerate() {
        let mut args = Json::object();
        if i == 0 {
            args.set("repo", "o/r");
            args.set("prompt", "continue");
            args.set_num("provider", 2.0);
            args.set("model", "gpt-5.6-sol");
            args.set("effort", "high");
        } else {
            args.set("sessionId", "s/7");
            if i == 1 {
                args.set("text", "continue");
            }
        }
        stub_json(&stub, if i == 0 { 201 } else { 200 }, "{\"session\":{\"id\":\"s/7\",\"status\":\"running\"}}");
        assert!(c.call(op, &args, 0).is_ok());
        assert_eq!(method(&stub), "POST");
        let expected = [base!("sessions"), base!("sessions/s%2F7/messages"), base!("sessions/s%2F7/cancel"), base!("sessions/s%2F7/compact")];
        assert_eq!(url(&stub), expected[i]);
        let b = sent(&stub);
        match i {
            0 => {
                assert_eq!(b.get("provider").int_or(0), 2);
                assert_eq!(b.get("model").str(), Some("gpt-5.6-sol"));
                assert_eq!(b.get("effort").str(), Some("high"));
                assert_eq!(b.get("repo").str(), Some("o/r"));
                assert_eq!(b.get("prompt").str(), Some("continue"));
                assert_eq!(b.count(), 5);
            }
            1 => {
                assert_eq!(b.get("text").str(), Some("continue"));
                assert_eq!(b.count(), 1);
            }
            _ => assert_eq!(b.count(), 0),
        }
        assert!(b.get("sessionId").is_null());
        for status in [401, 403, 404, 409, 429, 503] {
            stub_json(&stub, status, "{\"error\":\"Final contract refusal\"}");
            set_retry(&stub, (status == 429).then_some("120"));
            let before = calls(&stub);
            let e = c.call(op, &args, 0).unwrap_err();
            assert_eq!(calls(&stub), before + 1);
            assert_eq!(e.status, status);
            assert_eq!(e.kind, ApiErrorKind::Http);
            assert_eq!(msg(&e), Some("Final contract refusal"));
            assert_eq!(e.unauthorized(), status == 401);
            assert_eq!(e.is_refusal(), status < 500);
            assert_eq!(e.retry_after, if status == 429 { 120.0 } else { -1.0 });
        }
        fail(&stub, Some("connection lost after write"));
        let before = calls(&stub);
        assert_eq!(c.call(op, &args, 0).unwrap_err().kind, ApiErrorKind::Network);
        assert_eq!(calls(&stub), before + 1);
    }
}

#[test]
fn home_assistant_transport() {
    let stub = StubTransport::new();
    stub_json(&stub, 200, "{\"entities\":[],\"response\":{\"forecast\":[]}}");
    let c = client(&stub);
    check_url(&c, &stub, "home_assistant_entities", Some("{\"domain\":\"light & switch\"}"), base!("home-assistant/entities?domain=light%20%26%20switch"));
    check_url(&c, &stub, "home_assistant_entity", Some("{\"id\":\"light.a/b?#\"}"), base!("home-assistant/entities/light.a%2Fb%3F%23"));
    let mut args = parse(
        "{\"domain\":\"weather\",\"service\":\"get_forecasts\",\"returnResponse\":1,\"data\":{\"entity_id\":[\"weather.home\"],\"domain\":\"preserved\",\"service\":\"custom\",\"returnResponse\":false}}",
    );
    let result = c.call("home_assistant_action", &args, 60000).unwrap();
    assert_eq!(method(&stub), "POST");
    assert_eq!(url(&stub), base!("home-assistant/services/weather/get_forecasts?returnResponse=1"));
    assert!(sent(&stub).equal(args.get("data")));
    assert!(result.get("response").is_object());
    args.set_num("returnResponse", 0.0);
    let _ = c.call("home_assistant_action", &args, 0);
    assert_eq!(url(&stub), base!("home-assistant/services/weather/get_forecasts?returnResponse=0"));
    args.remove("returnResponse");
    let _ = c.call("home_assistant_action", &args, 0);
    assert_eq!(url(&stub), base!("home-assistant/services/weather/get_forecasts"));
    args.set_num("returnResponse", 2.0);
    let before = calls(&stub);
    assert!(c.call("home_assistant_action", &args, 0).is_err());
    assert_eq!(calls(&stub), before);
    args.remove("returnResponse");
    args.set("data", Json::array());
    assert!(c.call("home_assistant_action", &args, 0).is_err());
    assert_eq!(calls(&stub), before);
    let args = parse("{\"type\":\"custom/event?#\",\"data\":{\"type\":\"preserved\",\"nested\":{\"a\":[1,true,null]}}}");
    let _ = c.call("home_assistant_event", &args, 0);
    assert_eq!(url(&stub), base!("home-assistant/events/custom%2Fevent%3F%23"));
    assert!(sent(&stub).equal(args.get("data")));
    for status in [401, 403, 404, 429, 502, 503] {
        stub_json(&stub, status, "{\"error\":\"Home Assistant unavailable\"}");
        let before = calls(&stub);
        let e = c.call("home_assistant_event", &args, 0).unwrap_err();
        assert_eq!(calls(&stub), before + 1);
        assert_eq!(e.status, status);
    }
    stub_json(&stub, 200, "invalid receipt");
    let before = calls(&stub);
    assert!(c.call("home_assistant_event", &args, 0).is_err());
    assert_eq!(calls(&stub), before + 1);
    fail(&stub, Some("timeout"));
    let before = calls(&stub);
    assert!(c.call("home_assistant_event", &args, 0).is_err());
    assert_eq!(calls(&stub), before + 1);
}

#[test]
fn mcp_contract_and_errors() {
    let stub = StubTransport::new();
    stub_json(
        &stub,
        201,
        "{\"server\":{\"id\":1791403200000,\"status\":\"needs-sign-in\",\"signInUrl\":\"https://auth.example/?state=s\",\"signInNeedsPaste\":true,\"headerNames\":[\"Authorization\"],\"envNames\":[],\"hasOAuthClientSecret\":true}}",
    );
    let c = client(&stub);
    let mut args = parse("{\"id\":1791403200000,\"signIn\":true}");
    let result = c.call("connect_mcp_server", &args, 60000).unwrap();
    assert_eq!(method(&stub), "POST");
    assert_eq!(url(&stub), base!("settings/mcp/servers/1791403200000/connect"));
    assert_eq!(body(&stub).as_deref(), Some("{\"signIn\":true}"));
    assert_eq!(stub.state().last_timeout, 60000);
    assert!(result.get("server").get("signInNeedsPaste").bool_is(true));
    args.remove("signIn");
    args.set("url", "http://127.0.0.1:4000/callback?code=one&state=s");
    assert!(c.call("finish_mcp_sign_in", &args, 60000).is_ok());
    assert_eq!(url(&stub), base!("settings/mcp/servers/1791403200000/finish-sign-in"));
    assert_eq!(body(&stub).as_deref(), Some("{\"url\":\"http://127.0.0.1:4000/callback?code=one&state=s\"}"));
    for status in [400, 401, 403, 404, 409, 429, 503] {
        set_status(&stub, status);
        set_body(&stub, "{\"error\":\"sign-in unavailable\"}");
        set_retry(&stub, Some("45"));
        let before = calls(&stub);
        let e = c.call("finish_mcp_sign_in", &args, 60000).unwrap_err();
        assert_eq!(e.status, status);
        assert_eq!(e.retry_after, 45.0);
        assert_eq!(calls(&stub), before + 1);
        assert_eq!(e.is_refusal(), status < 500);
    }
    fail(&stub, Some("timeout"));
    let before = calls(&stub);
    assert_eq!(c.call("create_mcp_server", &args, 60000).unwrap_err().kind, ApiErrorKind::Network);
    assert_eq!(calls(&stub), before + 1);
}

#[test]
fn mail_read_transport() {
    let stub = StubTransport::new();
    let c = client(&stub);
    let mut args = Json::object();
    args.set_num("account", 8.0);
    args.set("id", "A/+=%?");
    stub_json(&stub, 200, "{\"message\":{}}");
    assert!(c.call("mail_message", &args, 1000).is_ok());
    assert_eq!(url(&stub), base!("mail/accounts/8/messages/A%2F%2B%3D%25%3F"));
    assert_eq!(method(&stub), "GET");
    assert!(body(&stub).is_none());
    args.remove("id");
    args.set("q", "sender & subject");
    args.set_num("unread", 0.0);
    args.set_num("inbox", 1.0);
    args.set_num("starred", 0.0);
    args.set("label", "My /folder");
    args.set("thread", "thread/+=");
    args.set("cursor", "cursor/+=");
    args.set_num("limit", 50.0);
    stub_json(&stub, 200, "{\"messages\":[],\"nextCursor\":null}");
    assert!(c.call("mail_messages", &args, 1000).is_ok());
    assert_eq!(
        url(&stub),
        base!("mail/messages?account=8&q=sender%20%26%20subject&unread=0&inbox=1&starred=0&label=My%20%2Ffolder&thread=thread%2F%2B%3D&cursor=cursor%2F%2B%3D&limit=50")
    );
    assert_eq!(method(&stub), "GET");
    assert!(body(&stub).is_none());
    for status in [400, 401, 403, 404, 409, 429, 503] {
        stub_json(&stub, status, "{\"error\":\"refused\"}");
        set_retry(&stub, Some("91"));
        let before = calls(&stub);
        let e = c.call("mail_messages", &args, 1000).unwrap_err();
        assert_eq!(calls(&stub), before + 1);
        assert_eq!(e.status, status);
        assert_eq!(e.retry_after, 91.0);
    }
    fail(&stub, Some("offline"));
    assert_eq!(c.call("mail_messages", &args, 1000).unwrap_err().kind, ApiErrorKind::Network);
}

#[test]
fn mail_transport_contract() {
    let stub = StubTransport::new();
    let c = client(&stub);
    let ops = ["settings_mail_accounts", "connect_mail_account", "finish_mail_account", "update_mail_account", "delete_mail_account", "sync_mail_account"];
    let mut args = Json::object();
    args.set_num("id", 7.0);
    args.set_num("accountId", 7.0);
    args.set("provider", "gmail");
    args.set("state", "pending");
    args.set("code", "single-use");
    for (i, op) in ops.iter().enumerate() {
        stub_json(&stub, if i == 5 { 202 } else if i == 2 { 201 } else { 200 }, "{}");
        assert!(c.call(op, &args, 1000).is_ok(), "{op}");
        if i == 1 {
            assert_eq!(sent(&stub).get("accountId").int_or(0), 7);
        }
        if i == 3 {
            assert_eq!(url(&stub), base!("settings/mail/accounts/7"));
            assert!(sent(&stub).get("id").is_null());
        }
        if i == 5 {
            assert!(url(&stub).starts_with(base!("settings/mail/accounts/7/sync")));
        }
    }
    for status in [400, 401, 403, 404, 409, 429, 503] {
        stub_json(&stub, status, "{\"error\":\"refused\"}");
        set_retry(&stub, Some("30"));
        let before = calls(&stub);
        let e = c.call("finish_mail_account", &args, 1000).unwrap_err();
        assert_eq!(calls(&stub), before + 1);
        assert_eq!(e.status, status);
        assert_eq!(e.retry_after, 30.0);
    }
}

#[test]
fn removed_integrations_are_unregistered() {
    // The server dropped its per-session database server pool; SSH servers keep their database login.
    for name in ["settings_db_servers", "create_db_server", "update_db_server", "delete_db_server", "test_db_server"] {
        assert!(api_route(name).is_none(), "{name}");
    }
    assert!(api_route("ssh_db_credentials").is_some());
    assert!(api_route("serve").is_some());
    assert!(api_route("serve_branch").is_some());
    assert!(api_route("browser_stream").is_some());
}

#[test]
fn ssh_approval_routes() {
    let stub = StubTransport::new();
    stub_json(&stub, 200, "{\"requests\":[]}");
    let c = client(&stub);
    let mut args = Json::object();
    assert!(c.call("ssh_requests", &args, 0).is_ok());
    assert_eq!(method(&stub), "GET");
    assert_eq!(url(&stub), base!("ssh/requests"));
    assert!(body(&stub).is_none());
    args.set("id", "fixture/id ?");
    for decision in ["approve", "deny"] {
        args.set("decision", decision);
        stub_json(&stub, 200, "{\"request\":{\"id\":\"fixture/id ?\",\"status\":\"denied\"}}");
        assert!(c.call("ssh_decision", &args, 0).is_ok());
        assert_eq!(method(&stub), "POST");
        assert_eq!(url(&stub), base!("ssh/requests/fixture%2Fid%20%3F/decision"));
        let b = sent(&stub);
        assert_eq!(b.count(), 1);
        assert_eq!(b.get("decision").str(), Some(decision));
    }
    stub_json(&stub, 400, "{\"error\":\"SSH request is no longer awaiting approval\"}");
    let before = calls(&stub);
    assert_eq!(c.call("ssh_decision", &args, 0).unwrap_err().status, 400);
    assert_eq!(calls(&stub), before + 1);
    stub_json(&stub, 429, "{\"error\":\"cooldown\"}");
    set_retry(&stub, Some("120"));
    assert_eq!(c.call("ssh_decision", &args, 0).unwrap_err().retry_after, 120.0);
    fail(&stub, Some("fixture timeout"));
    let before = calls(&stub);
    assert_eq!(c.call("ssh_decision", &args, 0).unwrap_err().kind, ApiErrorKind::Network);
    assert_eq!(calls(&stub), before + 1);
}

#[test]
fn project_github_reads() {
    let stub = StubTransport::new();
    let c = client(&stub);
    let operations = ["github_account", "github_account_health"];
    let paths =
        [base!("github/account?repo=Owner%2Frepo%20%26%3F%23%25"), base!("settings/github/health?repo=Owner%2Frepo%20%26%3F%23%25")];
    for (op, path) in operations.iter().zip(paths) {
        stub_json(&stub, 200, "{}");
        check_url(&c, &stub, op, Some("{\"repo\":\"Owner/repo &?#%\"}"), path);
        assert_eq!(method(&stub), "GET");
        assert!(body(&stub).is_none());
        for status in [400, 401, 403, 404, 503] {
            stub_json(&stub, status, "{\"error\":\"Registry unavailable\"}");
            let before = calls(&stub);
            let e = call(&c, op, Some("{\"repo\":\"o/r\"}")).unwrap_err();
            assert_eq!(e.status, status);
            assert_eq!(msg(&e), Some("Registry unavailable"));
            assert_eq!(calls(&stub), before + 1);
        }
    }
}

#[test]
fn github_accounts_contract() {
    let stub = StubTransport::new();
    stub_json(&stub, 200, "{\"accounts\":[]}");
    let c = client(&stub);
    let answer = call(&c, "settings_github_accounts", Some("{}")).unwrap();
    assert!(answer.get("accounts").is_array());
    assert_eq!(method(&stub), "GET");
    assert_eq!(url(&stub), base!("settings/github/accounts"));
    assert!(body(&stub).is_none());
    stub_json(&stub, 201, "{\"account\":{\"id\":7,\"login\":\"bot\",\"githubId\":42,\"scopes\":null,\"hasToken\":true,\"repos\":[\"o/r\"]}}");
    let answer = call(&c, "create_github_account", Some("{\"label\":\"Production\",\"token\":\"fixture-secret\",\"repos\":[\"o/r\"]}")).unwrap();
    assert_eq!(method(&stub), "POST");
    assert_eq!(url(&stub), base!("settings/github/accounts"));
    assert_eq!(body(&stub).as_deref(), Some("{\"label\":\"Production\",\"token\":\"fixture-secret\",\"repos\":[\"o/r\"]}"));
    assert_eq!(answer.get("account").get("githubId").int_or(0), 42);
    let _ = call(&c, "update_github_account", Some("{\"id\":7,\"label\":\"Renamed\",\"repos\":[]}"));
    assert_eq!(method(&stub), "PUT");
    assert_eq!(url(&stub), base!("settings/github/accounts/7"));
    assert_eq!(body(&stub).as_deref(), Some("{\"label\":\"Renamed\",\"repos\":[]}"));
    let _ = call(&c, "update_github_account", Some("{\"id\":7,\"token\":\"rotated-fixture\"}"));
    assert_eq!(body(&stub).as_deref(), Some("{\"token\":\"rotated-fixture\"}"));
    stub_json(&stub, 200, "{\"ok\":true}");
    let answer = call(&c, "delete_github_account", Some("{\"id\":7}")).unwrap();
    assert!(answer.get("ok").bool_is(true));
    assert_eq!(method(&stub), "DELETE");
    assert_eq!(url(&stub), base!("settings/github/accounts/7"));
    assert!(body(&stub).is_none());
    let writes = ["create_github_account", "update_github_account", "delete_github_account"];
    for status in [400, 404, 409, 502, 503] {
        stub_json(&stub, status, "{\"error\":\"GitHub registry message\"}");
        set_retry(&stub, Some("30"));
        for w in writes {
            let before = calls(&stub);
            let e = call(&c, w, Some("{\"id\":7}")).unwrap_err();
            assert_eq!(calls(&stub), before + 1);
            assert_eq!(e.status, status);
            assert_eq!(msg(&e), Some("GitHub registry message"));
        }
    }
    fail(&stub, Some("fixture timeout"));
    let before = calls(&stub);
    assert_eq!(call(&c, "update_github_account", Some("{\"id\":7}")).unwrap_err().kind, ApiErrorKind::Network);
    assert_eq!(calls(&stub), before + 1);
}

// MARK: - core_tests.c: networking

#[test]
fn normalizes_origin_and_api_path() {
    let a = ServerAddress::parse(" https://EXAMPLE.com:443/api/v1/ ").unwrap();
    assert_eq!(a.origin, "https://example.com");
    assert_eq!(a.base_url, "https://example.com/api/v1/");
    assert_eq!(ServerAddress::parse("https://example.com/api/v1").unwrap().base_url, "https://example.com/api/v1/");
    assert_eq!(ServerAddress::parse("https://example.com:8443").unwrap().origin, "https://example.com:8443");
}

#[test]
fn https_scheme_and_host_characters() {
    assert_eq!(ServerAddress::parse("hTtPs://API_HOST-1.Example:443/").unwrap().origin, "https://api_host-1.example");
    assert_eq!(ServerAddress::parse("HTTPS://[::1]:8443").unwrap().origin, "https://[::1]:8443");
    for b in ["h", "https:", "https:/", "httpsx//host", "https://ho!st", "https://ho%20st", "https://ho\\st"] {
        assert!(ServerAddress::parse(b).is_none(), "{b}");
    }
}

#[test]
fn rejects_unsafe_or_ambiguous_addresses() {
    let bad = [
        "http://example.com",
        "https://user:pass@example.com",
        "https://example.com?token=x",
        "https://example.com/#x",
        "https://example.com/api/dev",
        "https://example.com/api/mobile/v1",
        "file:///secret",
        "example.com",
        "https://",
        "https://example.com:0",
        "https://example.com:99999",
    ];
    for b in bad {
        assert!(ServerAddress::parse(b).is_none(), "accepted {b}");
    }
}

#[test]
fn rejects_invalid_tokens() {
    let long_token = format!("{TOKEN}a");
    let newline = format!("{TOKEN}\n");
    for b in ["", "Bearer brm_bad", "brm_short", &long_token, &newline] {
        assert!(!api_token_valid(b));
    }
    assert!(api_token_valid(TOKEN));
    let a = ServerAddress::parse("https://example.com").unwrap();
    assert_eq!(ApiClient::new(&a, "brm_short").unwrap_err().kind, ApiErrorKind::InvalidToken);
}

#[test]
fn calls_take_their_route_and_arguments_from_the_table() {
    let stub = StubTransport::new();
    stub_json(&stub, 200, "{\"session\":{\"id\":\"abc\",\"status\":\"running\",\"extra\":42},\"events\":[]}");
    // The C stub also checked that no Cookie or Origin header is ever sent; the header counts below pin the header
    // set to Authorization, Accept and (with a body) Content-Type.
    let c = client(&stub);
    let bearer = format!("Bearer {TOKEN}");
    // A read: the path parameter comes out of the arguments and the rest go in the query, with no body.
    let mut args = Json::object();
    args.set("sessionId", "abc");
    args.set_num("since", 7.0);
    let result = c.call("session", &args, 0).unwrap();
    {
        let s = stub.state();
        assert_eq!(s.last_url.as_deref(), Some("https://example.com/api/v1/sessions/abc?since=7"));
        assert_eq!(s.last_method.as_deref(), Some("GET"));
        assert!(s.last_body.is_none() && s.last_content_type.is_none());
        assert_eq!(s.last_authorization.as_deref(), Some(bearer.as_str()));
        assert_eq!(s.last_accept.as_deref(), Some("application/json"));
        assert_eq!(s.last_header_count, 2);
    }
    assert_eq!(result.get("session").get("status").str(), Some("running"));
    assert_eq!(result.get("events").count(), 0);
    // A write: the path parameter is taken out of the JSON body, which carries the rest.
    let args = parse("{\"sessionId\":\"abc\",\"text\":\"hi\",\"attachments\":[\"f1\"]}");
    assert!(c.call("message", &args, 0).is_ok());
    assert_eq!(url(&stub), "https://example.com/api/v1/sessions/abc/messages");
    assert_eq!(method(&stub), "POST");
    assert_eq!(content_type(&stub).as_deref(), Some("application/json"));
    assert_eq!(stub.state().last_header_count, 3);
    let s = sent(&stub);
    assert_eq!(s.get("text").str(), Some("hi"));
    assert!(s.get("sessionId").is_null());
    assert_eq!(s.get("attachments").count(), 1);
    // Two path parameters, and a DELETE.
    assert!(c.call("drop_message", &parse("{\"sessionId\":\"abc\",\"index\":2}"), 0).is_ok());
    assert_eq!(url(&stub), "https://example.com/api/v1/sessions/abc/queue/2");
    assert_eq!(method(&stub), "DELETE");
    assert!(body(&stub).is_none());
    // A pull request read pins its revision in the query; the project goes there too, encoded.
    assert!(c.call("pull_files", &parse("{\"repo\":\"o/r\",\"pr\":12,\"page\":2,\"headSha\":\"h1\",\"baseSha\":\"b1\"}"), 0).is_ok());
    assert_eq!(url(&stub), "https://example.com/api/v1/pulls/12/files?repo=o%2Fr&page=2&headSha=h1&baseSha=b1");
    assert!(c.call("pull_review_comments", &parse("{\"repo\":\"o/r\",\"pr\":12,\"page\":2}"), 0).is_ok());
    assert_eq!(url(&stub), "https://example.com/api/v1/pulls/12/review-comments?repo=o%2Fr&page=2");
    assert_eq!(method(&stub), "GET");
    // Run takes its number from the errand's `prNumber`; the project stays in the body.
    assert!(c.call("serve_pull", &parse("{\"repo\":\"o/r\",\"prNumber\":12}"), 0).is_ok());
    assert_eq!(url(&stub), "https://example.com/api/v1/pulls/12/serve");
    let s = sent(&stub);
    assert_eq!(s.get("repo").str(), Some("o/r"));
    assert!(s.get("prNumber").is_null());
    // Code review is a session start with the `review` flag set here.
    assert!(c.call("review", &parse("{\"repo\":\"o/r\",\"prNumber\":12,\"branch\":\"docs\"}"), 0).is_ok());
    assert_eq!(url(&stub), "https://example.com/api/v1/sessions");
    let s = sent(&stub);
    assert!(s.get("review").bool_is(true));
    assert_eq!(s.get("branch").str(), Some("docs"));
    assert_eq!(s.get("prNumber").num_or(0.0), 12.0);
    // An errand names itself; a call without arguments still sends a JSON object.
    assert!(c.call("action", &parse("{\"repo\":\"o/r\",\"action\":\"solve-conflicts\",\"prNumber\":12}"), 0).is_ok());
    assert_eq!(url(&stub), "https://example.com/api/v1/actions");
    assert_eq!(sent(&stub).get("action").str(), Some("solve-conflicts"));
    assert!(c.call("projects", &Json::Null, 0).is_ok());
    assert_eq!(url(&stub), "https://example.com/api/v1/projects");
    assert!(body(&stub).is_none());
    assert!(c.call("cancel", &parse("{\"sessionId\":\"abc\"}"), 0).is_ok());
    assert_eq!(url(&stub), "https://example.com/api/v1/sessions/abc/cancel");
    assert_eq!(body(&stub).as_deref(), Some("{}"));
    // A path argument is encoded, so it cannot reach another route.
    assert!(c.call("session", &parse("{\"sessionId\":\"../token\"}"), 0).is_ok());
    assert_eq!(url(&stub), "https://example.com/api/v1/sessions/..%2Ftoken");
    // A project's settings: its id goes in the path, the rest of the row in the body; a new one has no id.
    assert!(c.call("update_project", &parse("{\"id\":7,\"label\":\"Heedly\",\"workerBudgetUsd\":null}"), 0).is_ok());
    assert_eq!(url(&stub), "https://example.com/api/v1/settings/projects/7");
    assert_eq!(method(&stub), "PUT");
    let s = sent(&stub);
    assert!(s.get("id").is_null());
    assert_eq!(s.get("label").str(), Some("Heedly"));
    assert_eq!(s.count(), 2);
    assert!(c.call("create_project", &parse("{\"repo\":\"o/new\"}"), 0).is_ok());
    assert_eq!(url(&stub), "https://example.com/api/v1/settings/projects");
    assert_eq!(method(&stub), "POST");
    assert!(c.call("delete_project", &parse("{\"id\":7}"), 0).is_ok());
    assert_eq!(url(&stub), "https://example.com/api/v1/settings/projects/7");
    assert_eq!(method(&stub), "DELETE");
    assert!(body(&stub).is_none());
    assert!(c.call("order_projects", &parse("{\"ids\":[2,1]}"), 0).is_ok());
    assert_eq!(url(&stub), "https://example.com/api/v1/settings/projects/order");
    assert_eq!(method(&stub), "PUT");
    assert_eq!(body(&stub).as_deref(), Some("{\"ids\":[2,1]}"));
    // A provider's status reads fresh through the query; finishing a login sends the code in the body, the id in the path.
    assert!(c.call("provider_status", &parse("{\"id\":3,\"fresh\":1}"), 0).is_ok());
    assert_eq!(url(&stub), "https://example.com/api/v1/settings/providers/3/status?fresh=1");
    assert_eq!(method(&stub), "GET");
    assert!(c.call("provider_login_finish", &parse("{\"id\":3,\"code\":\"abc#def\"}"), 0).is_ok());
    assert_eq!(url(&stub), "https://example.com/api/v1/settings/providers/3/login/finish");
    assert_eq!(method(&stub), "POST");
    assert_eq!(body(&stub).as_deref(), Some("{\"code\":\"abc#def\"}"));
    // An SSH server, the same way.
    assert!(c.call("update_ssh_server", &parse("{\"id\":1727000000000,\"host\":\"web.example.com\",\"port\":2222}"), 0).is_ok());
    assert_eq!(url(&stub), "https://example.com/api/v1/settings/ssh/servers/1727000000000");
    assert_eq!(method(&stub), "PUT");
    let s = sent(&stub);
    assert!(s.get("id").is_null());
    assert_eq!(s.get("port").int_or(0), 2222);
    assert!(c.call("create_ssh_server", &parse("{\"host\":\"db.example.com\"}"), 0).is_ok());
    assert_eq!(url(&stub), "https://example.com/api/v1/settings/ssh/servers");
    assert_eq!(method(&stub), "POST");
    assert!(c.call("delete_ssh_server", &parse("{\"id\":3}"), 0).is_ok());
    assert_eq!(url(&stub), "https://example.com/api/v1/settings/ssh/servers/3");
    assert_eq!(method(&stub), "DELETE");
    // A filter picked more than once repeats its parameter.
    assert!(c.call("usage_all", &parse("{\"period\":\"all\",\"project\":[\"p:1\",\"r:o/r\"]}"), 0).is_ok());
    assert_eq!(url(&stub), "https://example.com/api/v1/usage/all?period=all&project=p%3A1&project=r%3Ao%2Fr");
    // The session list has no project parameter: the project is kept back and the answer cut down to it.
    set_body(
        &stub,
        "{\"sessions\":[{\"id\":\"a\",\"status\":\"idle\",\"repo\":\"o/r\"},{\"id\":\"b\",\"status\":\"idle\",\"repo\":\"o/other\"}]}",
    );
    let result = c.call("sessions", &parse("{\"repo\":\"o/r\"}"), 0).unwrap();
    assert_eq!(url(&stub), "https://example.com/api/v1/sessions");
    assert_eq!(result.get("sessions").count(), 1);
    assert_eq!(result.get("sessions").at(0).get("id").str(), Some("a"));
    assert_eq!(c.call("sessions", &Json::Null, 0).unwrap().get("sessions").count(), 2);
    // What the table does not know, or a path argument that is missing, never leaves the client.
    let before = calls(&stub);
    let e = c.call("../projects", &Json::Null, 0).unwrap_err();
    assert!(e.kind == ApiErrorKind::Http && e.status == 400);
    let e = c.call("message", &parse("{\"text\":\"hi\"}"), 0).unwrap_err();
    assert!(e.kind == ApiErrorKind::Http && e.status == 400);
    assert_eq!(msg(&e), Some("Missing argument: sessionId"));
    let e = c.call("session", &parse("{\"sessionId\":\"\"}"), 0).unwrap_err();
    assert!(e.kind == ApiErrorKind::Http && e.status == 400);
    assert_eq!(calls(&stub), before);
    // Every call the board and the screens make is in the table.
    let names = [
        "projects", "sessions", "session", "runtimes", "branches", "actions", "action", "pulls", "pull", "pull_description",
        "pull_files", "pull_comments", "pull_reviews", "pull_review_comments", "merge_pull", "serve_pull", "start_session",
        "review", "message", "rename", "delete", "drop_message", "cancel", "close", "reopen", "upload", "transcribe",
        "settings_projects", "create_project", "update_project", "delete_project", "order_projects", "settings_providers",
        "create_provider", "update_provider", "delete_provider", "test_provider", "provider_status", "provider_login",
        "provider_login_start", "provider_login_finish", "settings_ssh_servers", "create_ssh_server", "update_ssh_server",
        "delete_ssh_server", "ssh_db_credentials",
    ];
    for n in names {
        assert!(api_route(n).is_some(), "no route for {n}");
    }
    assert!(api_route("operations").is_none());
}

#[test]
fn discovery_validates_version_and_milliseconds() {
    let stub = StubTransport::new();
    stub_json(
        &stub,
        200,
        "{\"version\":1,\"client\":{\"id\":\"d\",\"label\":\"Laptop\",\"repos\":[\"a/b\"],\"permission\":\"read\",\"expiresAt\":1000000}}",
    );
    set_type(&stub, Some("application/json; charset=utf-8"));
    let c = client(&stub);
    let d = c.discovery().unwrap();
    assert!(!d.device.can_manage());
    assert_eq!(d.device.expiry(), 1000);
    assert_eq!(d.transcribe, -1);
    assert_eq!(url(&stub), "https://example.com/api/v1/");
    assert_eq!(method(&stub), "GET");
    // An admin token writes too; one with a permission this app does not know does nothing.
    set_body(&stub, "{\"version\":1,\"client\":{\"id\":\"d\",\"label\":\"Web\",\"repos\":[],\"permission\":\"admin\",\"expiresAt\":0}}");
    assert!(c.discovery().unwrap().device.can_manage());
    assert!(
        permission_rank(Some("read")) == 0
            && permission_rank(Some("manage")) == 1
            && permission_rank(Some("admin")) == 2
            && permission_rank(Some("owner")) < 0
    );
    // The mobile API's shape is not this API's.
    set_body(&stub, "{\"version\":1,\"device\":{\"id\":\"d\",\"label\":\"Phone\",\"repos\":[],\"permission\":\"manage\",\"expiresAt\":0}}");
    assert_eq!(c.discovery().unwrap_err().kind, ApiErrorKind::NonJson);
    set_body(&stub, "{\"version\":2,\"client\":{\"id\":\"d\",\"label\":\"Phone\",\"repos\":[],\"permission\":\"manage\",\"expiresAt\":0}}");
    assert_eq!(c.discovery().unwrap_err().kind, ApiErrorKind::IncompatibleVersion);
}

#[test]
fn redirect_and_html_are_not_accepted() {
    let stub = StubTransport::new();
    let c = client(&stub);
    set_type(&stub, Some("text/html"));
    set_body(&stub, "<html>Login</html>");
    set_status(&stub, 302);
    assert_eq!(c.call("projects", &Json::Null, 0).unwrap_err().kind, ApiErrorKind::Redirected);
    set_status(&stub, 200);
    assert_eq!(c.call("projects", &Json::Null, 0).unwrap_err().kind, ApiErrorKind::NonJson);
}

#[test]
fn errors_keep_status_and_retry_after_without_retrying_write() {
    let stub = StubTransport::new();
    stub_json(&stub, 429, "{\"error\":\"Wait\"}");
    set_retry(&stub, Some("90"));
    let c = client(&stub);
    let e = c.call("message", &parse("{\"sessionId\":\"abc\",\"text\":\"hi\"}"), 0).unwrap_err();
    assert!(e.kind == ApiErrorKind::Http && e.status == 429);
    assert_eq!(msg(&e), Some("Wait"));
    assert_eq!(e.retry_after, 90.0);
    assert_eq!(calls(&stub), 1);
    set_status(&stub, 401);
    set_retry(&stub, None);
    set_body(&stub, "{\"error\":\"Expired\"}");
    let e = c.call("projects", &Json::Null, 0).unwrap_err();
    assert!(e.unauthorized());
    assert!(e.description().contains("expired or was revoked"));
}

#[test]
fn timeout_does_not_retry_write() {
    let stub = StubTransport::new();
    fail(&stub, Some("The request timed out."));
    let c = client(&stub);
    let e = c.call("start_session", &Json::Null, 0).unwrap_err();
    assert_eq!(e.kind, ApiErrorKind::Network);
    assert_eq!(msg(&e), Some("The request timed out."));
    assert_eq!(calls(&stub), 1);
}

#[test]
fn voice_note_is_posted_as_recorded_and_answered_with_its_text() {
    let stub = StubTransport::new();
    stub_json(&stub, 200, "{\"text\":\"hola mundo\"}");
    let c = client(&stub);
    let audio = [0u8, 1, 2, 255];
    assert_eq!(c.transcribe(&audio, Some("audio/mp4")).unwrap(), "hola mundo");
    assert_eq!(url(&stub), "https://example.com/api/v1/transcribe");
    assert_eq!(method(&stub), "POST");
    assert_eq!(content_type(&stub).as_deref(), Some("audio/mp4"));
    assert_eq!(stub.state().last_body.as_deref(), Some(&audio[..]));
    set_status(&stub, 502);
    set_body(&stub, "{\"error\":\"OpenAI answered 400\"}");
    let e = c.transcribe(&audio[..1], None).unwrap_err();
    assert_eq!(content_type(&stub).as_deref(), Some("audio/mp4"));
    assert!(e.kind == ApiErrorKind::Http && e.status == 502);
    assert_eq!(msg(&e), Some("OpenAI answered 400"));
    set_status(&stub, 200);
    set_body(&stub, "{\"ok\":true}");
    assert_eq!(c.transcribe(&audio[..1], None).unwrap_err().kind, ApiErrorKind::NonJson);
}

#[test]
fn attachment_is_posted_raw_and_answered_with_its_id() {
    let stub = StubTransport::new();
    stub_json(&stub, 201, "{\"file\":{\"id\":\"1a2b3c4d\",\"name\":\"pasted.png\",\"size\":4}}");
    let c = client(&stub);
    let png = [0x89u8, b'P', b'N', b'G'];
    assert_eq!(c.upload(Some("pasted image #1.png"), &png).unwrap(), "1a2b3c4d");
    assert_eq!(url(&stub), "https://example.com/api/v1/uploads?name=pasted%20image%20%231.png");
    assert_eq!(method(&stub), "POST");
    assert_eq!(content_type(&stub).as_deref(), Some("application/octet-stream"));
    assert_eq!(stub.state().last_body.as_deref(), Some(&png[..]));
    // A file whose own type is JSON must not reach the server's JSON parser either.
    assert_eq!(c.upload(Some(""), b"{}").unwrap(), "1a2b3c4d");
    assert_eq!(content_type(&stub).as_deref(), Some("application/octet-stream"));
    assert!(url(&stub).contains("?name=file"));
    // Refusals keep the server's words; an answer without an id is not one.
    set_status(&stub, 404);
    set_body(&stub, "{\"error\":\"Not found\"}");
    let e = c.upload(Some("a.txt"), b"x").unwrap_err();
    assert!(e.kind == ApiErrorKind::Http && e.status == 404);
    assert_eq!(msg(&e), Some("Not found"));
    set_status(&stub, 201);
    set_body(&stub, "{\"ok\":true}");
    assert_eq!(c.upload(Some("a.txt"), b"x").unwrap_err().kind, ApiErrorKind::NonJson);
    // Oversized files never leave the client.
    let before = calls(&stub);
    let big = vec![0u8; API_UPLOAD_LIMIT + 1];
    let e = c.upload(Some("big.bin"), &big).unwrap_err();
    assert!(e.kind == ApiErrorKind::Http && e.status == 413);
    assert_eq!(calls(&stub), before);
}

#[test]
fn catalog_reads_routes_and_who_may_call_them_from_openapi() {
    let stub = StubTransport::new();
    stub_json(
        &stub,
        200,
        "{\"openapi\":\"3.1.0\",\"paths\":{\
         \"/\":{\"get\":{\"operationId\":\"clientGet\",\"x-briareus-access\":\"read\"}},\
         \"/projects\":{\"get\":{\"x-briareus-access\":\"read\",\"x-briareus-scope\":\"any\"}},\
         \"/sessions\":{\"get\":{\"x-briareus-access\":\"read\"},\"post\":{\"x-briareus-access\":\"manage\"}},\
         \"/sessions/{id}\":{\"get\":{\"x-briareus-access\":\"read\"},\"patch\":{\"x-briareus-access\":\"manage\"},\"delete\":{\"x-briareus-access\":\"manage\"}},\
         \"/sessions/{id}/messages\":{\"post\":{\"x-briareus-access\":\"manage\"}},\
         \"/pulls/{number}/files\":{\"get\":{\"x-briareus-access\":\"read\"}},\
         \"/uploads\":{\"post\":{\"x-briareus-access\":\"manage\"}},\
         \"/settings/devices\":{\"get\":{\"x-briareus-access\":\"admin\"},\"post\":{}}\
         },\"components\":{}}",
    );
    let c = client(&stub);
    let routes = c.catalog().unwrap();
    assert_eq!(routes.len(), 12);
    assert_eq!(url(&stub), "https://example.com/api/v1/openapi.json");
    assert_eq!(method(&stub), "GET");
    let allow = |routes: &[Route], m: &str, p: &str, perm: &str| routes_allow(routes, m, p, Some(perm));
    // The app's own paths name their parameters after its arguments; the server's are matched segment by segment.
    assert!(allow(&routes, "GET", "sessions/{sessionId}", "read"));
    assert!(allow(&routes, "GET", "pulls/{pr}/files", "read"));
    assert!(!allow(&routes, "GET", "pulls/{pr}", "read"));
    assert!(!allow(&routes, "POST", "sessions/{sessionId}/messages", "read"));
    assert!(allow(&routes, "POST", "sessions/{sessionId}/messages", "manage"));
    assert!(allow(&routes, "DELETE", "sessions/{sessionId}", "admin"));
    assert!(!allow(&routes, "GET", "settings/devices", "manage"));
    assert!(allow(&routes, "GET", "settings/devices", "admin"));
    // An operation that says nothing about access is the operator's; a permission this app does not know may do nothing.
    assert!(!allow(&routes, "POST", "settings/devices", "manage"));
    assert!(allow(&routes, "POST", "settings/devices", "admin"));
    assert!(!allow(&routes, "GET", "projects", "owner"));
    assert!(!allow(&routes, "POST", "sessions/{sessionId}/cancel", "admin"));
    assert!(!allow(&routes, "GET", "sessions/{sessionId}/messages", "admin"));
    // The table's routes are checked against the catalog by method and path.
    let (message, upload, cancel) = (api_route("message").unwrap(), api_route("upload").unwrap(), api_route("cancel").unwrap());
    assert!(allow(&routes, message.method, message.path, "manage") && allow(&routes, upload.method, upload.path, "manage"));
    assert!(!allow(&routes, cancel.method, cancel.path, "manage"));
    // A saved copy reads back the same.
    let saved = routes_json(&routes);
    let again = routes_parse(&saved).unwrap();
    assert_eq!(again.len(), routes.len());
    assert!(allow(&again, "POST", "sessions/{sessionId}/messages", "manage"));
    assert!(!allow(&again, "POST", "sessions/{sessionId}/messages", "read"));
    let copy = again.clone();
    assert!(allow(&copy, "GET", "/", "read"));
    // Not an OpenAPI document.
    set_body(&stub, "{\"operations\":[{\"name\":\"projects\",\"readOnly\":true}]}");
    assert_eq!(c.catalog().unwrap_err().kind, ApiErrorKind::NonJson);
}

#[test]
fn oversized_write_never_leaves_client() {
    let stub = StubTransport::new();
    stub_json(&stub, 200, "{}");
    let c = client(&stub);
    let mut args = Json::object();
    args.set("sessionId", "abc");
    args.set("text", "x".repeat(1048576));
    assert_eq!(c.call("message", &args, 0).unwrap_err().kind, ApiErrorKind::OversizedRequest);
    assert_eq!(calls(&stub), 0);
}

#[test]
fn retry_after_http_date() {
    assert_eq!(api_retry_after(Some("Thu, 01 Jan 1970 00:02:00 GMT"), 0), 120.0);
    assert!(api_retry_after(Some("nonsense"), 0) < 0.0);
    assert_eq!(api_retry_after(Some("-10"), 0), 0.0);
    assert!(api_retry_after(None, 0) < 0.0);
}

// MARK: - core_contract_tests.c: the final October catalog

// final_catalog_permissions_and_absent_routes lives in tests/models.rs: it tests routes_allow.

fn response_schema<'a>(j: &'a Json, path: &str, method: &str, status: &str) -> &'a Json {
    j.get("paths").get(path).get(method).get("responses").get(status).get("content").get("application/json").get("schema")
}

fn check_schema_references(value: &Json, schemas: &Json) -> usize {
    let mut refs = 0;
    if let Some(r) = value.get("$ref").str() {
        let prefix = "#/components/schemas/";
        assert!(r.starts_with(prefix), "{r}");
        if let Some(name) = r.strip_prefix(prefix) {
            assert!(!schemas.get(name).is_null(), "{r}");
        }
        refs += 1;
    }
    for child in value.items() {
        refs += check_schema_references(child, schemas);
    }
    for (_, child) in value.entries() {
        refs += check_schema_references(child, schemas);
    }
    refs
}

#[test]
fn final_catalog_shapes() {
    let j = parse(CATALOG);
    let schemas = j.get("components").get("schemas");
    assert!(check_schema_references(&j, schemas) > 0);
    assert!(!schemas.get("TranscriptEvent").is_null());
    assert!(!schemas.get("MailMessage").is_null());
    let p = response_schema(&j, "/settings/mail/accounts", "get", "200").get("properties");
    for k in ["accounts", "providers", "callbackUrl", "defaults"] {
        assert!(!p.get(k).is_null(), "{k}");
    }
    let p = response_schema(&j, "/settings/mail/accounts/connect", "post", "200").get("properties");
    for k in ["finishesOnServer", "expiresAt", "redirectUri", "state"] {
        assert!(!p.get(k).is_null(), "{k}");
    }
    let p = response_schema(&j, "/settings/mail/accounts/connect/finish", "post", "201").get("properties");
    assert_eq!(p.get("account").get("$ref").str(), Some("#/components/schemas/MailAccount"));
    let p = response_schema(&j, "/settings/mail/accounts/{id}/sync", "post", "202").get("properties");
    assert!(!p.get("account").is_null());
    let p = response_schema(&j, "/settings/mcp/servers/{id}/connect", "post", "200").get("properties");
    assert_eq!(p.get("server").get("$ref").str(), Some("#/components/schemas/McpServer"));
    let p = j.get("components").get("schemas").get("McpServer").get("properties");
    assert!(!p.get("signInNeedsPaste").is_null());
    assert!(!p.get("headerNames").is_null());
    let p = response_schema(&j, "/slack/workspaces/{id}/conversations/{channel}/messages", "get", "200").get("properties");
    for k in ["messages", "nextCursor", "hasMore"] {
        assert!(!p.get(k).is_null(), "{k}");
    }
    let events = j.get("paths").get("/slack/workspaces/{id}/events").get("get").get("responses").get("200").get("content");
    assert!(!events.get("text/event-stream").is_null());
}
