//! Port of tests/core_saved_prompt_tests.c: list scope and order, draft insertion, the server's Unicode limits,
//! scope-preserving edits, and the wire whitelist through the client.

use briareus_core::api::{ApiClient, ApiErrorKind, ServerAddress, TransportRequest, TransportResponse};
use briareus_core::json::Json;
use briareus_core::models::{Route, routes_allow};
use briareus_core::saved_prompt::*;
use std::sync::{Arc, Mutex};

fn obj(text: &str) -> Json {
    Json::parse_str(text).unwrap()
}

#[test]
fn list_and_insert() {
    let answer = obj("{\"prompts\":[{\"id\":7,\"title\":\"Zulu\",\"body\":\"global\",\"repo\":null,\"sortOrder\":2},{\"id\":8,\"title\":\"Beta\",\"body\":\"project\",\"repo\":\"o/r\",\"sortOrder\":1},{\"id\":9,\"title\":\"Alpha\",\"body\":\"shared\",\"sortOrder\":1},{\"id\":10,\"title\":\"Other\",\"body\":\"private\",\"repo\":\"o/other\"},{\"title\":\"No id\",\"body\":\"usable\"},{\"title\":\"Broken\"},{\"title\":\"\",\"body\":\"bad\"}]}");
    let rows = saved_prompt_list(&answer, Some("o/r")).unwrap();
    assert_eq!(rows.count(), 4);
    assert_eq!(rows.at(0).get("title").str(), Some("Alpha"));
    assert_eq!(rows.at(1).get("title").str(), Some("Beta"));
    assert_eq!(rows.at(2).get("body").str(), Some("global"));
    assert_eq!(rows.at(3).get("body").str(), Some("usable"));
    assert!(saved_prompt_find(&rows, 8).is_some());
    assert!(saved_prompt_find(&rows, 10).is_none());
    assert!(saved_prompt_find(&rows, 0).is_none());
    assert_eq!(saved_prompt_list(&answer, None).unwrap().count(), 5);
    let rows = saved_prompt_list(&obj("{\"prompts\":[]}"), Some("o/r")).unwrap();
    assert_eq!(rows.count(), 0);
    assert!(saved_prompt_list(&obj("{}"), None).is_none());
    assert_eq!(saved_prompt_insert(Some(""), Some("line 1\nline 2")), "line 1\nline 2");
    assert_eq!(saved_prompt_insert(Some(" \t\n\u{a0}"), Some("body")), "body");
    assert_eq!(saved_prompt_insert(Some("authored\n"), Some("body")), "authored\n\n\nbody");
    assert_eq!(saved_prompt_insert(Some("left middle right"), Some("body")), "left middle right\n\nbody");
}

#[test]
fn limits_and_edit() {
    let p = saved_prompt_create(Some("\u{a0} Title \u{3000}"), Some("\n\t\n  indented\n  inner  \n\t"), Some("o/r")).unwrap();
    assert_eq!(p.get("title").str(), Some("Title"));
    assert_eq!(p.get("body").str(), Some("  indented\n  inner"));
    assert_eq!(p.get("repo").str(), Some("o/r"));
    assert!(saved_prompt_create(Some("\u{feff}"), Some("body"), None).is_none());
    assert!(saved_prompt_create(Some("Title"), Some("\u{a0}\n\t"), None).is_none());
    // The invalid UTF-8 cases ("\xC0\xAF", a lone surrogate "\xED\xA0\x80", "\xF4\x90\x80\x80", a truncated "\xE2\x82")
    // cannot be a Rust &str, so they cannot reach these functions at all.
    let title = "\u{1F4DA}".repeat(60);
    let body = "\u{1F4DA}".repeat(10000);
    let p = saved_prompt_create(Some(&title), Some(&body), None).unwrap();
    assert!(p.get("repo").is_null());
    assert!(saved_prompt_create(Some(&format!("{title}x")), Some("body"), None).is_none());
    assert!(saved_prompt_create(Some("Title"), Some(&format!("{body}x")), None).is_none());
    assert!(saved_prompt_create(Some(&"e\u{301}".repeat(60)), Some("body"), None).is_some());
    assert!(saved_prompt_create(Some("Title"), Some(&format!("  {}", "x".repeat(19999))), None).is_none());
    let original = obj("{\"id\":41,\"title\":\"Original\",\"body\":\"  kept\\nbody\",\"repo\":\"o/r\",\"sortOrder\":9}");
    let p = saved_prompt_edit(&original, Some("Renamed"), Some("  kept\nbody")).unwrap();
    assert_eq!(p.count(), 2);
    assert_eq!(p.get("id").int_or(0), 41);
    assert_eq!(p.get("title").str(), Some("Renamed"));
    assert!(p.get("body").is_null());
    assert!(p.get("repo").is_null());
    assert!(p.get("sortOrder").is_null());
    let p = saved_prompt_edit(&original, Some("Original"), Some("new\nbody")).unwrap();
    assert_eq!(p.count(), 2);
    assert!(p.get("title").is_null());
    assert_eq!(saved_prompt_edit(&original, Some(" Original "), Some("  kept\nbody")).unwrap().count(), 0);
    assert!(saved_prompt_edit(&original, Some(""), Some("body")).is_none());
}

#[derive(Default)]
struct PromptWire {
    calls: usize,
    method: String,
    url: String,
    body: Option<Json>,
    fail: bool,
    status: i32,
}

#[test]
fn wire_and_permissions() {
    let wire = Arc::new(Mutex::new(PromptWire { status: 200, ..Default::default() }));
    let address = ServerAddress::parse("https://example.com").unwrap();
    let client = ApiClient::new(&address, "brm_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa").unwrap();
    let w = wire.clone();
    let transport = move |r: &TransportRequest<'_>| -> Result<TransportResponse, Option<String>> {
        let mut w = w.lock().unwrap();
        w.calls += 1;
        w.method = r.method.to_string();
        w.url = r.url.to_string();
        w.body = Json::parse(r.body);
        if w.fail {
            return Err(Some("Fixture timeout".into()));
        }
        Ok(TransportResponse {
            status: w.status,
            content_type: Some("application/json".into()),
            retry_after: Some("11".into()),
            body: b"{\"ok\":true}".to_vec(),
        })
    };
    client.set_transport(Arc::new(transport));
    let _ = client.call("prompts", &obj("{\"repo\":\"o/r\"}"), 0);
    {
        let w = wire.lock().unwrap();
        assert_eq!(w.method, "GET");
        assert_eq!(w.url, "https://example.com/api/v1/prompts?repo=o%2Fr");
        assert!(w.body.is_none());
    }
    let mut args = saved_prompt_create(Some("One"), Some("two\nlines"), Some("o/r")).unwrap();
    args.set("secret", "never forward");
    let _ = client.call("create_prompt", &args, 0);
    {
        let w = wire.lock().unwrap();
        assert_eq!(w.method, "POST");
        assert_eq!(w.url, "https://example.com/api/v1/prompts");
        let body = w.body.as_ref().unwrap();
        assert_eq!(body.count(), 3);
        assert_eq!(body.get("body").str(), Some("two\nlines"));
        assert_eq!(body.get("repo").str(), Some("o/r"));
    }
    let _ = client.call("update_prompt", &obj("{\"id\":41,\"body\":\"updated\",\"repo\":null,\"sortOrder\":0}"), 0);
    {
        let w = wire.lock().unwrap();
        assert_eq!(w.method, "PUT");
        assert_eq!(w.url, "https://example.com/api/v1/prompts/41");
        let body = w.body.as_ref().unwrap();
        assert_eq!(body.count(), 1);
        assert_eq!(body.get("body").str(), Some("updated"));
        assert!(body.get("repo").is_null());
    }
    let args = obj("{\"id\":41}");
    wire.lock().unwrap().fail = true;
    let e = client.call("delete_prompt", &args, 0).unwrap_err();
    assert_eq!(e.kind, ApiErrorKind::Network);
    {
        let w = wire.lock().unwrap();
        assert_eq!(w.calls, 4);
        assert_eq!(w.method, "DELETE");
        assert_eq!(w.url, "https://example.com/api/v1/prompts/41");
        assert!(w.body.is_none());
    }
    {
        let mut w = wire.lock().unwrap();
        w.fail = false;
        w.status = 429;
    }
    let e = client.call("delete_prompt", &args, 0).unwrap_err();
    assert_eq!(wire.lock().unwrap().calls, 5);
    assert_eq!(e.retry_after as i64, 11);
    assert!(client.call("create_prompt", &obj("{\"title\":\"\",\"body\":\"bad\"}"), 0).is_err());
    assert_eq!(wire.lock().unwrap().calls, 5);
    assert!(client.call("update_prompt", &obj("{\"id\":41,\"repo\":\"other\"}"), 0).is_err());
    assert_eq!(wire.lock().unwrap().calls, 5);

    let route = |m: &str, p: &str, a: &str| Route { method: m.into(), path: p.into(), access: a.into() };
    let routes = [
        route("GET", "/prompts", "read"),
        route("POST", "/prompts", "admin"),
        route("PUT", "/prompts/{id}", "admin"),
        route("DELETE", "/prompts/{id}", "admin"),
    ];
    assert!(routes_allow(&routes, "GET", "/prompts", Some("read")));
    assert!(!routes_allow(&routes, "POST", "/prompts", Some("manage")));
    assert!(!routes_allow(&routes, "PUT", "/prompts/{id}", Some("read")));
    assert!(routes_allow(&routes, "DELETE", "/prompts/{id}", Some("admin")));
    assert!(!routes_allow(&routes[..1], "PUT", "/prompts/{id}", Some("admin")));
    let repos = vec!["o/r".to_string()];
    assert!(saved_prompt_scope_allowed(Some("read"), &repos, Some("o/r")));
    assert!(!saved_prompt_scope_allowed(Some("read"), &repos, Some("o/other")));
    assert!(!saved_prompt_scope_allowed(Some("manage"), &repos, None));
    assert!(saved_prompt_scope_allowed(Some("admin"), &[], None));
    assert!(!saved_prompt_scope_allowed(Some("unknown"), &repos, Some("o/r")));
}
