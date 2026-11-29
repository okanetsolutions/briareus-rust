//! Port of tests/core_mcp_tests.c: registry form bodies, secret modes, limits, URLs, ids and the sign-in lifetime.

use briareus_core::json::Json;
use briareus_core::mcp::McpSecretMode::{Clear, Keep, Replace};
use briareus_core::mcp::*;

fn http_form() -> Json {
    Json::parse_str("{\"name\":\" tools_1-2 \",\"label\":\" Tools \",\"transport\":\"http\",\"url\":\"https://mcp.example/tools\",\"command\":\"ignored\",\"args\":[\"unused\"],\"repos\":[],\"enabled\":true,\"oauthRedirect\":\"callback\",\"status\":\"ready\",\"id\":1791403200000,\"signedIn\":true,\"signInUrl\":\"https://auth.example/?state=private\",\"headerNames\":[\"Authorization\"],\"envNames\":[\"TOKEN\"],\"headers\":{\"Authorization\":\"private\"},\"env\":{\"TOKEN\":\"private\"},\"oauthClientSecret\":\" private \"}").unwrap()
}

fn parse(text: &str) -> Json {
    Json::parse_str(text).unwrap_or(Json::Null)
}

#[track_caller]
fn rejects(form: &Json, h: McpSecretMode, e: McpSecretMode, c: McpSecretMode) {
    let why = mcp_form_body(form, h, e, c).unwrap_err();
    assert!(!why.contains("private"), "{why}");
}

#[track_caller]
fn accepts(form: &Json, h: McpSecretMode, e: McpSecretMode, c: McpSecretMode) -> Json {
    mcp_form_body(form, h, e, c).unwrap_or_else(|why| panic!("{why}"))
}

#[test]
fn secret_preservation_and_replacement() {
    let mut form = http_form();
    let body = accepts(&form, Keep, Keep, Keep);
    assert_eq!(body.get("name").str(), Some("tools_1-2"));
    assert_eq!(body.get("label").str(), Some("Tools"));
    assert_eq!(body.get("command").str(), Some(""));
    assert_eq!(body.get("args").count(), 0);
    for key in ["headers", "env", "oauthClientSecret", "headerNames", "envNames", "status", "id", "signedIn", "signInUrl"] {
        assert!(body.get(key).is_null(), "{key}");
    }
    assert!(!body.serialize(false).contains("private"));
    let body = accepts(&form, Replace, Replace, Replace);
    assert_eq!(body.get("headers").get("Authorization").str(), Some("private"));
    assert_eq!(body.get("env").get("TOKEN").str(), Some("private"));
    assert_eq!(body.get("oauthClientSecret").str(), Some(" private "));
    let body = accepts(&form, Clear, Clear, Clear);
    assert!(body.get("headers").is_object());
    assert_eq!(body.get("headers").count(), 0);
    assert_eq!(body.get("env").count(), 0);
    assert_eq!(body.get("oauthClientSecret").str(), Some(""));
    form.set("headers", Json::Null);
    rejects(&form, Replace, Keep, Keep);
    form.set("oauthClientSecret", "private\n");
    rejects(&form, Keep, Keep, Replace);
    // An out-of-range McpSecretMode cannot be constructed in Rust.
}

#[test]
fn stdio_and_repository_assignments() {
    let mut form = http_form();
    form.set("transport", "stdio");
    form.set("command", " /opt/mcp ");
    let args = parse("[\"--token\",\" value with spaces \",\"\",\"a\\nb\"]");
    form.set("args", args.clone());
    form.set("repos", parse("[\"owner/project\",\"other/repo\",\"owner/project\"]"));
    form.set_bool("enabled", false);
    let body = accepts(&form, Keep, Replace, Keep);
    assert_eq!(body.get("url").str(), Some(""));
    assert_eq!(body.get("command").str(), Some("/opt/mcp"));
    assert_eq!(body.get("args"), &args);
    assert_eq!(body.get("repos").count(), 2);
    assert!(body.get("enabled").bool_is(false));
    form.set("command", " ");
    rejects(&form, Keep, Keep, Keep);
    form.set("command", "mcp");
    form.set("repos", Json::array());
    assert_eq!(accepts(&form, Keep, Keep, Keep).get("repos").count(), 0);
    form.set("repos", parse("[\"owner//repo\"]"));
    rejects(&form, Keep, Keep, Keep);
    form.set("repos", Json::Null);
    rejects(&form, Keep, Keep, Keep);
}

#[test]
fn invalid_fields_and_limits() {
    let mut form = http_form();
    for name in ["", "a b", "reviewer_memory", "reviewer_ssh", "reviewer_slack", "reviewer_workers", "browser", "pri\nvate"] {
        form.set("name", name);
        rejects(&form, Keep, Keep, Keep);
    }
    form.set("name", "ok");
    let long_text = "a".repeat(8199);
    form.set("label", long_text.as_str());
    rejects(&form, Keep, Keep, Keep);
    form.set("label", "ok");
    form.set("transport", "ssh");
    rejects(&form, Keep, Keep, Keep);
    form.set("transport", "http");
    form.set("url", "http://remote.example/mcp");
    rejects(&form, Keep, Keep, Keep);
    form.set("url", "https://mcp.example");
    form.set("oauthRedirect", "bad");
    rejects(&form, Keep, Keep, Keep);
    form.set("oauthRedirect", "loopback");
    form.set("enabled", "true");
    rejects(&form, Keep, Keep, Keep);
    form.set_bool("enabled", true);
    form.set("transport", "stdio");
    form.set("command", "mcp");
    form.set("args", Json::object());
    rejects(&form, Keep, Keep, Keep);
    form.set("args", vec![Json::from(""); 65]);
    rejects(&form, Keep, Keep, Keep);
    form.set("args", parse("[1]"));
    rejects(&form, Keep, Keep, Keep);
    form.set("args", vec![Json::from(long_text.as_str())]);
    rejects(&form, Keep, Keep, Keep);
    form.set("args", Json::array());
    for map in ["[]", "{\"bad name\":\"private\"}", "{\"valid\":1}", "{\"valid\":\"private\\r\\n\"}"] {
        form.set("headers", parse(map));
        rejects(&form, Replace, Keep, Keep);
    }
    let mut map = Json::object();
    map.set("x", long_text.as_str());
    form.set("headers", map);
    rejects(&form, Replace, Keep, Keep);
    let mut map = Json::object();
    for i in 0..33 {
        map.set(&format!("K{i}"), "private");
    }
    form.set("env", map);
    rejects(&form, Keep, Replace, Keep);
    for key in ["", "1TOKEN", "a-b"] {
        let mut map = Json::object();
        map.set(key, "private");
        form.set("env", map);
        rejects(&form, Keep, Replace, Keep);
    }
    let mut map = Json::object();
    map.set("", "private");
    form.set("headers", map);
    rejects(&form, Replace, Keep, Keep);
    let mut map = Json::object();
    map.set("!#$%&'*+.^_`|~-", "private");
    form.set("headers", map);
    accepts(&form, Replace, Clear, Clear);
}

#[test]
fn utf16_limits() {
    let mut form = http_form();
    let fields = [
        ("label", 200, Keep),
        ("command", 1024, Keep),
        ("oauthClientId", 256, Keep),
        ("oauthScope", 1024, Keep),
        ("oauthClientName", 100, Keep),
        ("oauthClientSecret", 1024, Replace),
    ];
    form.set("transport", "stdio");
    form.set("command", "mcp");
    for (c, character) in ["\u{4e2d}", "\u{1F600}"].iter().enumerate() {
        let units = if c > 0 { 2 } else { 1 };
        for (key, limit, secret) in fields {
            form.set(key, character.repeat(limit / units));
            accepts(&form, Keep, Keep, secret);
            form.set(key, character.repeat(limit / units + 1));
            rejects(&form, Keep, Keep, secret);
            form.set(key, "ok");
        }
        for extra in 0..2 {
            let arg = character.repeat(4096 / units + extra);
            let secret = character.repeat(8192 / units + extra);
            form.set("args", vec![Json::from(arg)]);
            let mut map = Json::object();
            map.set("TOKEN", secret.as_str());
            form.set("env", map);
            let mut headers = Json::object();
            headers.set("Authorization", secret.as_str());
            if extra > 0 {
                rejects(&form, Keep, Keep, Keep);
                form.set("args", Json::array());
                rejects(&form, Keep, Replace, Keep);
                form.set("headers", headers);
                rejects(&form, Replace, Keep, Keep);
            } else {
                accepts(&form, Keep, Replace, Keep);
                form.set("headers", headers);
                accepts(&form, Replace, Keep, Keep);
            }
        }
    }
}

#[test]
fn inactive_transport_fields() {
    let mut form = http_form();
    for args in ["[", "[1]", "{}"] {
        form.set("args", parse(args));
        assert_eq!(accepts(&form, Keep, Keep, Keep).get("args").count(), 0);
        form.set("transport", "stdio");
        rejects(&form, Keep, Keep, Keep);
        form.set("transport", "http");
    }
    let text = "x".repeat(2049);
    form.set("command", text.as_str());
    accepts(&form, Keep, Keep, Keep);
    form.set("transport", "stdio");
    form.set("command", "mcp");
    form.set("url", text.as_str());
    form.set("args", Json::array());
    assert_eq!(accepts(&form, Keep, Keep, Keep).get("url").str(), Some(""));
    form.set("transport", "http");
    rejects(&form, Keep, Keep, Keep);
}

#[test]
fn urls_and_large_ids() {
    for url in ["https://mcp.example/tools", "https://mcp.example:443/a", "http://localhost/a", "http://127.0.0.1:3000/mcp", "http://[::1]:3000/a"] {
        assert!(mcp_secure_url(url), "{url}");
    }
    // The C's NULL URL has no &str counterpart.
    let bad = [
        "",
        "file:///a",
        "http://remote.example",
        "https://",
        "https:///a",
        "https://:443",
        "https://user:pw@host",
        "https://host\\evil/a",
        "https://host name/a",
        "http://localhost.evil",
        "https://[::1",
        "https://[::1]x/a",
        "https://host:",
        "https://host:abc",
        "https://host:0",
        "https://host:65536",
        "https://host\n",
    ];
    for url in bad {
        assert!(!mcp_secure_url(url), "{url}");
    }
    // Core percent-encodes an accepted 1024-unit scope without capping the full authorization URL.
    let scope = "%E4%B8%AD".repeat(1024);
    let url = format!("https://auth.example/authorize?state=s&scope={scope}");
    assert!(url.len() > 8192);
    assert!(mcp_secure_url(&url));
    let mut sign_in = Json::object();
    sign_in.set("signInUrl", url.as_str());
    sign_in.set_bool("signInNeedsPaste", true);
    let mut state = McpSignIn::default();
    state.update(&sign_in);
    assert_eq!(state.url.as_deref(), Some(url.as_str()));
    assert!(state.can_finish());
    assert!(!mcp_secure_url(&format!("{url}\n")));
    assert!(!mcp_secure_url(&format!("http://remote.example/authorize?scope={scope}")));
    let mut form = http_form();
    form.set("url", url.as_str());
    rejects(&form, Keep, Keep, Keep);
    // Partial updates can preserve normalized endpoints; supplied endpoints retain input validation.
    form.remove("url");
    assert!(accepts(&form, Keep, Keep, Keep).get("url").is_null());
    form.set("url", "");
    rejects(&form, Keep, Keep, Keep);
    assert!(mcp_callback_url("http://127.0.0.1:3000/callback?code=a%20b&state=s"));
    assert!(mcp_callback_url("http://localhost/callback?error=access_denied&state=s"));
    assert!(!mcp_callback_url("http://localhost/?state=s"));
    assert!(!mcp_callback_url("http://localhost/?state=&code=c"));
    assert!(mcp_callback_url("https://provider.example/callback?code=c&state=s"));
    assert!(mcp_callback_url("http://localhost/?code=c&state=s#_=_"));
    assert!(!mcp_callback_url("http://localhost/?state=s#x&code=c"));
    assert!(!mcp_callback_url("https://provider.example/#?state=s&code=c"));
    assert!(!mcp_callback_url("http://localhost/?code=&state=s"));
    assert!(!mcp_callback_url("http://localhost/?state=#x&code=c"));
    let mut row = Json::object();
    assert_eq!(mcp_server_id(&row), 0.0);
    row.set_num("id", 1791403200000.0);
    assert_eq!(mcp_server_id(&row), 1791403200000.0);
    for id in [-1.0, 0.0, 1.5, f64::INFINITY, f64::NAN, 9007199254740992.0] {
        row.set_num("id", id);
        assert_eq!(mcp_server_id(&row), 0.0, "{id}");
    }
}

#[test]
fn oauth_expiry_failure_and_invalidation() {
    let mut state = McpSignIn::default();
    let mut row = parse("{\"status\":\"needs-sign-in\",\"signInUrl\":\"https://auth.example/?state=one\",\"signInNeedsPaste\":false}");
    state.update(&row);
    assert!(state.url.is_some());
    assert!(!state.can_finish());
    row.set_bool("signInNeedsPaste", true);
    state.update(&row);
    assert!(state.can_finish());
    state.failed();
    state.update(&row);
    assert!(!state.can_finish());
    // A repeated read does not start a new lifetime or unblock a consumed callback.
    state.update(&row);
    assert!(state.blocked);
    row.set("signInUrl", "https://auth.example/?state=two");
    state.update(&row);
    assert!(state.can_finish());
    // Core expires pending URLs at 15 minutes; needs-sign-in can persist afterwards.
    row.set("signInUrl", Json::Null);
    state.update(&row);
    assert!(state.url.is_none());
    assert!(!state.can_finish());
    row.set("status", "ready");
    state.update(&row);
    assert!(state.url.is_none());
    row.set("signInUrl", "javascript:private");
    state.update(&row);
    assert!(state.url.is_none());
    row.set("signInUrl", "https://auth.example/?state=three");
    state.update(&row);
    state.clear();
    assert!(state.url.is_none() && !state.paste && !state.blocked);
}
