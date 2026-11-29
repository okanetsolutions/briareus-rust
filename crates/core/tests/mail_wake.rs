//! Port of tests/core_mail_wake_tests.c: reads, bodies and gates, rule limits, filter validation and the wire route.

use briareus_core::api::{ApiClient, ServerAddress, TransportRequest, TransportResponse};
use briareus_core::json::{Json, NULL};
use briareus_core::mail::MailAccounts;
use briareus_core::mail_wake::*;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

const RECORD: &str = "{\"rules\":[{\"id\":\"abc123\",\"account\":7,\"enabled\":true,\"to\":\"ops@example.com\",\"from\":\"\",\"subject\":\"Alert\",\"since\":1720000000000}],\"perHour\":30,\"maxTurns\":10}";

fn wake(text: &str) -> MailWake {
    let mut w = MailWake::default();
    assert!(w.read(&Json::parse_str(text).unwrap()));
    w
}

fn accounts() -> MailAccounts {
    MailAccounts::parse(&Json::parse_str("{\"providers\":[\"gmail\"],\"accounts\":[{\"id\":7,\"provider\":\"gmail\",\"email\":\"me@example.com\",\"enabled\":true,\"status\":\"connected\",\"access\":\"read\"},{\"id\":8,\"provider\":\"outlook\",\"email\":\"other@example.com\",\"enabled\":true,\"status\":\"connected\"}]}").unwrap()).unwrap()
}

fn rule(w: &mut MailWake) -> &mut Json {
    w.rules.at_mut(0).unwrap()
}

#[test]
fn read_defaults() {
    let mut w = wake("{}");
    assert_eq!(w.rules.count(), 0);
    assert_eq!(w.caps, ["30", "10"]);
    assert!(!w.dirty());
    let j = Json::parse_str("{\"rules\":[{\"account\":7}],\"perHour\":1,\"maxTurns\":0}").unwrap();
    assert!(w.read(&j));
    assert_eq!(w.caps, ["1", "0"]);
    assert!(w.rules.at(0).get("enabled").bool_is(true));
    assert_eq!(w.rules.at(0).get("to").str(), Some(""));
    assert!(mail_wake_active(&j));
    assert!(!mail_wake_active(&Json::parse_str("{\"rules\":[{\"account\":7,\"enabled\":false}]}").unwrap()));
    assert!(!mail_wake_active(&NULL));
    let bad = [
        "[]",
        "{\"rules\":false}",
        "{\"rules\":[false]}",
        "{\"rules\":[{\"account\":\"7\"}]}",
        "{\"rules\":[{\"account\":1.5}]}",
        "{\"rules\":[{\"account\":7,\"enabled\":\"false\"}]}",
        "{\"rules\":[{\"account\":7,\"to\":3}]}",
        "{\"rules\":[{\"account\":7,\"id\":5}]}",
        "{\"perHour\":\"30\"}",
        "{\"maxTurns\":false}",
        "{\"maxTurns\":1.5}",
    ];
    for text in bad {
        assert!(!w.read(&Json::parse_str(text).unwrap()), "{text}");
        assert_eq!(w.caps[1], "0");
        assert_eq!(w.rules.count(), 1);
    }
}

#[test]
fn bodies_and_gates() {
    let mut w = wake(RECORD);
    let mut a = accounts();
    assert!(mail_wake_mailbox_usable(&a, 7));
    assert!(!mail_wake_mailbox_usable(&a, 8));
    let body = w.body(Some(&a), 1).unwrap();
    let mut expected = Json::parse_str("{\"rules\":[{\"id\":\"abc123\",\"account\":7,\"enabled\":true,\"to\":\"ops@example.com\",\"from\":\"\",\"subject\":\"Alert\"}],\"perHour\":30,\"maxTurns\":10}").unwrap();
    assert_eq!(body, expected);
    assert!(w.saved_matches(&expected));
    expected.set_num("maxTurns", 11.0);
    assert!(!w.saved_matches(&expected));
    assert!(w.body(Some(&a), 0).is_err());
    assert!(w.body(Some(&a), -1).is_err());
    rule(&mut w).set_num("account", 8.0);
    assert!(w.body(Some(&a), 1).is_err());
    rule(&mut w).set_num("account", 999.0);
    rule(&mut w).set_bool("enabled", false);
    let body = w.body(None, 0).unwrap();
    assert_eq!(body.get("rules").at(0).get("account").int_or(0), 999);
    rule(&mut w).set_num("account", 7.0);
    rule(&mut w).set_bool("enabled", true);
    a.accounts[0].enabled = false;
    assert!(w.body(Some(&a), 1).is_err());
    a.accounts[0].enabled = true;
    a.accounts[0].status = Some("disconnected".into());
    assert!(!mail_wake_mailbox_usable(&a, 7));
    rule(&mut w).set_num("account", 0.0);
    assert!(w.body(Some(&a), 1).is_err());
    let settings = Json::parse_str("{\"projects\":[{\"repo\":\"o/r\",\"mailToolsEnabled\":false},{\"repo\":\"o/s\",\"mailToolsEnabled\":true}]}").unwrap();
    assert_eq!(mail_wake_tools(&settings, Some("o/r")), 0);
    assert_eq!(mail_wake_tools(&settings, Some("o/s")), 1);
    assert_eq!(mail_wake_tools(&settings, Some("missing")), -1);
    let settings = Json::parse_str("[{\"repo\":\"o/r\"}]").unwrap();
    assert_eq!(mail_wake_tools(&settings, Some("o/r")), -1);
    assert_eq!(mail_wake_tools(&settings, None), -1);
}

#[test]
fn rule_limits_and_dirty() {
    let mut w = wake("{}");
    let a = accounts();
    assert_eq!(w.body(Some(&a), 1).unwrap().get("rules").count(), 0);
    for _ in 0..20 {
        assert!(w.add(7));
    }
    assert!(w.dirty());
    assert!(!w.add(7));
    assert_eq!(w.body(Some(&a), 1).unwrap().get("rules").count(), 20);
    let first = w.rules.at(0).clone();
    w.rules.push(first);
    assert!(w.body(Some(&a), 1).is_err());
    let mut record = Json::object();
    record.set("rules", w.rules.clone());
    assert!(!w.read(&record));
    w.remove(20);
    w.remove(999);
    assert_eq!(w.rules.count(), 20);
    w.discard();
    assert!(!w.dirty());
    assert_eq!(w.rules.count(), 0);
    w.caps[0] = "600".into();
    assert!(w.dirty());
    w.discard();
    assert_eq!(w.caps[0], "30");
    let mut w = wake(RECORD);
    let first = w.rules.at(0).clone();
    w.rules.push(first);
    assert!(w.body(Some(&a), 1).is_err());
}

#[test]
fn filters_and_caps() {
    let mut w = wake(RECORD);
    let a = accounts();
    // The invalid UTF-8 cases ("a\xED\xA0\x80@b.com", "\xF0\x80\x80\x80") cannot be a Rust &str.
    let bad = ["two@example.com,other@example.com", "Name <a@b.com>", "a@b", "@b.com", "a@.com", "a@b.", "a@b\u{a0}.com"];
    for key in &MAIL_WAKE_FILTER_KEYS[..2] {
        for text in bad {
            rule(&mut w).set(key, text);
            assert!(w.body(Some(&a), 1).is_err(), "{key} {text}");
        }
        rule(&mut w).set(key, "");
    }
    rule(&mut w).set("to", "\u{feff} ops@example.com\u{a0}");
    let body = w.body(Some(&a), 1).unwrap();
    assert_eq!(body.get("rules").at(0).get("to").str(), Some("ops@example.com"));
    let address = format!("{}@b.com", "a".repeat(314));
    rule(&mut w).set("from", address.as_str());
    assert!(w.body(Some(&a), 1).is_ok());
    rule(&mut w).set("from", format!("a{address}"));
    assert!(w.body(Some(&a), 1).is_err());
    rule(&mut w).set("from", "");
    let mut text = "\u{1F600}".repeat(160);
    rule(&mut w).set("subject", text.as_str());
    assert!(w.body(Some(&a), 1).is_ok());
    text.push('x');
    rule(&mut w).set("subject", text);
    assert!(w.body(Some(&a), 1).is_err());
    rule(&mut w).set("subject", "");
    for c in 0..2 {
        for invalid in ["0", "-1", "1.5", "1e2", "", "NaN", "1001", "99999999999999999999"] {
            w.caps[c] = invalid.into();
            assert!(w.body(Some(&a), 1).is_err(), "{c} {invalid}");
        }
        w.caps[c] = if c > 0 { "1000" } else { "600" }.into();
    }
    assert!(w.body(Some(&a), 1).is_ok());
    w.caps[0] = "601".into();
    assert!(w.body(Some(&a), 1).is_err());
    w.caps = ["1".into(), "1".into()];
    assert_eq!(w.body(Some(&a), 1).unwrap().get("maxTurns").int_or(0), 1);
}

#[test]
fn wire() {
    let address = ServerAddress::parse("https://example.com").unwrap();
    let client = ApiClient::new(&address, "brm_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa").unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let seen = calls.clone();
    let transport = move |r: &TransportRequest<'_>| -> Result<TransportResponse, Option<String>> {
        let n = seen.fetch_add(1, Ordering::SeqCst) + 1;
        assert_eq!(r.url, "https://example.com/api/v1/sessions/s%2F%2B/mail-wake");
        assert_eq!(r.method, if n == 1 { "GET" } else { "PUT" });
        if n > 1 {
            let j = Json::parse(r.body).unwrap();
            assert_eq!(j.count(), 3);
            assert_eq!(j.get("rules").count(), 0);
            assert_eq!(j.get("maxTurns").int_or(0), 10);
        }
        let body: &[u8] = if n == 3 { b"{\"error\":\"slow down\"}" } else { b"{\"rules\":[],\"perHour\":30,\"maxTurns\":10}" };
        Ok(TransportResponse {
            status: if n == 3 { 429 } else { 200 },
            content_type: Some("application/json".into()),
            retry_after: Some("120".into()),
            body: body.to_vec(),
        })
    };
    client.set_transport(Arc::new(transport));
    let mut args = Json::object();
    args.set("sessionId", "s/+");
    assert!(client.call("session_mail_wake", &args, 0).is_ok());
    args.set("rules", Json::array());
    args.set_num("perHour", 30.0);
    args.set_num("maxTurns", 10.0);
    assert!(client.call("set_session_mail_wake", &args, 0).is_ok());
    let e = client.call("set_session_mail_wake", &args, 0).unwrap_err();
    assert_eq!(e.status, 429);
    assert_eq!(e.retry_after as i64, 120);
    assert_eq!(calls.load(Ordering::SeqCst), 3);
}
