//! Port of tests/core_mail_tests.c: accounts, settings bodies, OAuth sign-in validation and error guidance.

use briareus_core::json::Json;
use briareus_core::mail::*;

const LIST: &str = "{\"accounts\":[{\"id\":7,\"provider\":\"gmail\",\"email\":\"a@example.com\",\"label\":\"Work\",\"enabled\":true,\"syncDays\":60,\"status\":\"reauth\",\"syncing\":false,\"lastSyncAt\":1791400000000,\"lastSyncError\":\"Access revoked\",\"messages\":12,\"unread\":3,\"createdAt\":1791300000000,\"updatedAt\":1791400000001}],\"providers\":[\"gmail\"],\"callbackUrl\":\"https://core.example/oauth/mail/callback\",\"defaults\":{\"label\":\"\",\"enabled\":true,\"syncDays\":30}}";

fn accounts() -> MailAccounts {
    MailAccounts::parse(&Json::parse_str(LIST).unwrap()).unwrap()
}

fn start_json(server: bool) -> Json {
    let mut j = Json::object();
    j.set("url", "https://accounts.google.com/o/oauth2/v2/auth?state=s%2B1");
    j.set("state", "s+1");
    j.set("redirectUri", "http://127.0.0.1:8888/callback");
    j.set_bool("finishesOnServer", server);
    j.set_num("expiresAt", 1791400900000.0);
    j
}

#[test]
fn models() {
    let a = accounts();
    let m = a.find(7).unwrap();
    assert_eq!((m.sync_days, m.messages, m.unread), (60, 12, 3));
    assert_eq!(m.label.as_deref(), Some("Work"));
    assert_eq!(m.email, "a@example.com");
    assert_eq!(m.last_sync_error.as_deref(), Some("Access revoked"));
    assert!(m.enabled && !m.syncing);
    assert_eq!((m.last_sync_at, m.created_at, m.updated_at), (1791400000000.0, 1791300000000.0, 1791400000001.0));
    assert!(a.provider_available("gmail") && !a.provider_available("outlook") && !a.provider_available("future"));
    assert!(a.find(8).is_none());
    assert!(a.default_enabled);
    assert_eq!(a.default_sync_days, 30);
    let j = Json::parse_str("{\"accounts\":[{\"id\":8,\"provider\":\"future\",\"email\":\"b@example.com\",\"credentials\":\"never retain\",\"status\":\"new-status\",\"syncing\":true}],\"providers\":[\"outlook\",\"future\",null],\"defaults\":{\"syncDays\":999,\"enabled\":false}}").unwrap();
    let a = MailAccounts::parse(&j).unwrap();
    assert!(!a.gmail && a.outlook && !a.default_enabled);
    assert_eq!(a.default_sync_days, 30);
    assert_eq!(a.accounts[0].status.as_deref(), Some("new-status"));
    assert!(a.accounts[0].syncing);
    assert_eq!(a.accounts[0].last_sync_at, 0.0);
    let a = MailAccounts::parse(&Json::parse_str("{\"accounts\":[],\"providers\":[]}").unwrap()).unwrap();
    assert!(!a.gmail && !a.outlook);
    assert!(MailAccounts::parse(&Json::Null).is_none());
    let j = Json::parse_str("{\"accounts\":[{\"id\":1,\"provider\":\"gmail\",\"email\":\"x\"},{}],\"providers\":[]}").unwrap();
    assert!(MailAccounts::parse(&j).is_none());
    assert!(MailAccount::parse(&Json::parse_str("{\"id\":0}").unwrap()).is_none());
}

#[test]
fn settings() {
    for bad in ["", "0", "366", "-1", "+1", "1.5", "NaN", "1e2", "2x", "999999999999999999999999"] {
        assert!(mail_settings_body(Some("Work"), true, bad).is_none(), "{bad}");
    }
    let j = mail_settings_body(None, false, " 365 ").unwrap();
    assert_eq!(j.count(), 3);
    assert_eq!(j.get("label").str(), Some(""));
    assert!(j.get("enabled").bool_is(false));
    assert_eq!(j.get("syncDays").int_or(0), 365);
    assert!(j.get("credentials").is_null());
    assert!(j.get("accessToken").is_null());
    assert!(mail_settings_body(Some("Work"), true, "1").is_some());
}

#[test]
fn callbacks() {
    let a = accounts();
    let mut s = MailSignIn::parse(&start_json(false), "gmail", 7, &a).unwrap();
    drop(a);
    // The snapshot owns its data even after the caller replaces the list.
    assert_eq!(s.before.accounts[0].status.as_deref(), Some("reauth"));
    assert_eq!(s.account_id, 7);
    let body = s.finish(Some("http://127.0.0.1:8888/callback?code=c%2B1&state=s%2B1&scope=mail"), 1791400000000.0).unwrap();
    assert_eq!(body.get("state").str(), Some("s+1"));
    assert_eq!(body.get("code").str(), Some("c+1"));
    let bad = [
        "https://evil.example/callback?state=s%2B1&code=c",
        "http://127.0.0.1:8889/callback?state=s%2B1&code=c",
        "http://127.0.0.1:8888/other?state=s%2B1&code=c",
        "http://127.0.0.1:8888/callback?state=wrong&code=c",
        "http://127.0.0.1:8888/callback?state=s%2B1&code=",
        "http://127.0.0.1:8888/callback?state=s%2B1&code=c&code=d",
        "http://127.0.0.1:8888/callback?state=s%2B1&state=s%2B1&code=c",
        "http://127.0.0.1:8888/callback?state=s%2B1&code=c&error=access_denied",
        "http://127.0.0.1:8888/callback?state=s%2B1&code=%00",
        "http://127.0.0.1:8888/callback?state=s%2B1&code=%0a",
        "http://127.0.0.1:8888/callback?state=s%2B1&code=%XX",
        "http://127.0.0.1:8888/callback?state=s%2B1&code=%",
        "http://127.0.0.1:8888/callback?state=s%2B1&code=c#state=wrong",
        "http://127.0.0.1:8888/callback?state=s%2B1&code=c&bare",
        "http://127.0.0.1:8888/callback",
        "http://127.0.0.1:8888/callback?code=c",
        "http://127.0.0.1:8888/callback?state=s%2B1&code=c+\x7f",
    ];
    for url in bad {
        assert!(s.finish(Some(url), 1791400000000.0).is_none(), "{url}");
    }
    assert!(s.finish(None, 1791400000000.0).is_none());
    let good = "http://127.0.0.1:8888/callback?state=s%2B1&code=c";
    assert!(s.finish(Some(good), f64::INFINITY).is_none());
    assert!(s.finish(Some(good), f64::NEG_INFINITY).is_none());
    assert!(s.finish(Some(good), s.expires_at).is_none());
    assert!(s.finish(Some(good), f64::NAN).is_none());
    s.server_finish = true;
    assert!(s.finish(Some(good), 1.0).is_none());
    // mail_sign_in_free clearing the state has no Rust counterpart.
}

#[test]
fn invalid_starts() {
    let a = accounts();
    let mut j = start_json(true);
    assert!(MailSignIn::parse(&j, "outlook", 0, &a).is_none());
    let bad = [
        "javascript:alert(1)",
        "http://remote.example/x",
        "https://u@host/x",
        "https://host/x#fragment",
        "https://host/x?query",
        "http://127.0.0.1:0/x",
        "http://localhost:65536/x",
        "http://localhost:8x",
        "http://localhost:8/a b",
        "http://localhost:8/a\\b",
        "http://localhost.evil/callback",
        "http://127.0.0.10/callback",
        "http://localhost@evil/callback",
        "http://localhost:/callback",
        "http://localhost:+80/callback",
        "http://localhost:999999999999999999999/callback",
        "http://localhost/callback?query",
        "http://localhost/callback#fragment",
        "http://localhost/a\x7f",
        "http://localhost/a@b",
        "http://localhost/a\t",
        "http://[::1].evil/callback",
        "http://[::1]:0/callback",
        "http://[::2]/callback",
        "http://::1/callback",
    ];
    for uri in bad {
        j.set("redirectUri", uri);
        assert!(MailSignIn::parse(&j, "gmail", 0, &a).is_none(), "{uri}");
    }
    j.set("redirectUri", "https://core.example/oauth/mail/callback");
    assert!(MailSignIn::parse(&j, "gmail", 0, &a).is_some());
    j.set("redirectUri", "http://localhost:8123/callback");
    assert!(MailSignIn::parse(&j, "gmail", 0, &a).is_some());
    j.remove("finishesOnServer");
    assert!(MailSignIn::parse(&j, "gmail", 0, &a).is_none());
    j.set_bool("finishesOnServer", false);
    j.set_num("expiresAt", 0.0);
    assert!(MailSignIn::parse(&j, "gmail", 0, &a).is_none());
    j.set_num("expiresAt", 1.0);
    j.set("state", "");
    assert!(MailSignIn::parse(&j, "gmail", 0, &a).is_none());
    j.set("state", "state");
    j.set("url", "http://evil.example/");
    assert!(MailSignIn::parse(&j, "gmail", 0, &a).is_none());
}

#[test]
fn loopback_redirects() {
    let mut a = accounts();
    a.outlook = true;
    let mut j = start_json(false);
    let valid = [
        "http://localhost/callback",
        "http://127.0.0.1/callback",
        "http://localhost",
        "http://127.0.0.1",
        "http://localhost:80/callback",
        "http://127.0.0.1:65535/callback",
        "http://[::1]/callback",
        "http://[::1]:8888/callback",
    ];
    for uri in valid {
        j.set("redirectUri", uri);
        let s = MailSignIn::parse(&j, "outlook", 0, &a).unwrap_or_else(|| panic!("{uri}"));
        assert_eq!(s.redirect_uri, uri);
        assert!(s.finish(Some(&format!("{uri}?state=s%2B1&code=c")), 1.0).is_some(), "{uri}");
    }
}

#[test]
fn empty_paths() {
    let a = accounts();
    let mut j = start_json(false);
    for redirect in ["http://localhost:8888", "http://localhost:8888/", "https://core.example", "https://core.example/"] {
        j.set("redirectUri", redirect);
        let s = MailSignIn::parse(&j, "gmail", 0, &a).unwrap();
        let origin = redirect.strip_suffix('/').unwrap_or(redirect);
        for (k, path) in ["", "/", "//", "/callback"].iter().enumerate() {
            let callback = format!("{origin}{path}?state=s%2B1&code=c");
            assert_eq!(s.finish(Some(&callback), 1.0).is_some(), k < 2, "{redirect} {callback}");
        }
        assert!(s.finish(Some("http://localhost:8889/?state=s%2B1&code=c"), 1.0).is_none());
        assert!(s.finish(Some("http://localhost:8888.evil/?state=s%2B1&code=c"), 1.0).is_none());
        assert_eq!(s.redirect_uri, redirect);
    }
    j.set("redirectUri", "http://localhost:8888/callback");
    let s = MailSignIn::parse(&j, "gmail", 0, &a).unwrap();
    assert!(s.finish(Some("http://localhost:8888/callback/?state=s%2B1&code=c"), 1.0).is_none());
}

#[test]
fn completion() {
    let mut a = accounts();
    let j = start_json(true);
    let mut s = MailSignIn::parse(&j, "gmail", 7, &a).unwrap();
    assert!(!s.completed(&a));
    a.accounts[0].status = Some("connected".into());
    assert!(s.completed(&a));
    s.server_finish = false;
    assert!(!s.completed(&a));
    let s = MailSignIn::parse(&j, "gmail", 7, &a).unwrap();
    a.accounts[0].updated_at += 600000.0;
    a.accounts[0].syncing = true;
    assert!(!s.completed(&a)); // A sync timestamp is not an OAuth completion.
    a.accounts[0].id = 8;
    assert!(!s.completed(&a)); // Wrong account cannot satisfy reauth.
    let mut s = MailSignIn::parse(&j, "gmail", 0, &a).unwrap();
    a.accounts[0].id = 9;
    a.accounts[0].provider = "outlook".into();
    assert!(!s.completed(&a));
    a.accounts[0].provider = "gmail".into();
    assert!(s.completed(&a));
    s.server_finish = false;
    assert!(!s.completed(&a));
}

#[test]
fn errors() {
    assert!(mail_error_message(409, true, None).contains("different mailbox"));
    assert!(mail_error_message(409, false, None).contains("sign-in again"));
    assert!(mail_error_message(400, true, None).contains("expired"));
    assert!(mail_error_message(400, false, Some("Label too long")).contains("200 characters"));
    assert_eq!(mail_error_message(400, false, Some("Label too long: secret")), mail_error_message(400, false, None));
    assert_eq!(mail_error_message(400, true, Some("Label too long")), mail_error_message(400, true, None));
    assert_eq!(mail_error_message(500, false, Some("Label too long")), mail_error_message(500, false, None));
    for code in [0, 400, 401, 403, 404, 429, 503, 500] {
        assert!(!mail_error_message(code, false, None).is_empty());
    }
}
