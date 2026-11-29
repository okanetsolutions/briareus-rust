//! Port of tests/core_mail_reply_tests.c: reply validation, writable accounts and identities, draft outcomes and the
//! wire route.

use briareus_core::api::{ApiClient, ApiError, ApiErrorKind, ServerAddress, TransportRequest, TransportResponse};
use briareus_core::json::{Json, NULL};
use briareus_core::mail::{MailAccount, MailAccounts, MailMessage};
use briareus_core::mail_reply::*;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

#[test]
fn validation() {
    // The invalid UTF-8 cases ("\xc0\x80", "\xf0\x9f", "\xed\xa0\x80", "\xf4\x90\x80\x80", "\xe0\x80\x80", "\x80")
    // cannot be a Rust &str.
    for bad in [None, Some(""), Some(" \t\r\n"), Some("\u{a0}\u{3000}\u{feff}")] {
        assert!(mail_reply_body(bad).is_none(), "{bad:?}");
    }
    let body = mail_reply_body(Some("  Thanks,\nAna \u{1F600}\n")).unwrap();
    assert_eq!(body.get("text").str(), Some("  Thanks,\nAna \u{1F600}\n"));
    assert_eq!(body.count(), 1);
    let mut text = "\u{1F600}".repeat(50000);
    assert!(mail_reply_body(Some(&text)).is_some());
    text.push('a');
    assert!(mail_reply_body(Some(&text)).is_none());
    let mut text = "a".repeat(100000);
    assert!(mail_reply_body(Some(&text)).is_some());
    text.push('a');
    assert!(mail_reply_body(Some(&text)).is_none());
    assert!(mail_reply_body(Some("e\u{301}")).is_some());
}

#[test]
fn writable_identity() {
    let j = Json::parse_str("{\"accounts\":[{\"id\":7,\"provider\":\"gmail\",\"email\":\"a@example.com\",\"access\":\"read\",\"status\":\"connected\",\"createdAt\":123}],\"providers\":[\"gmail\"]}").unwrap();
    let mut a = MailAccounts::parse(&j).unwrap();
    assert!(!mail_account_writable(&a, 7));
    assert!(!mail_account_writable(&a, 8));
    assert!(a.accounts[0].read_only);
    assert_eq!(a.accounts[0].access.as_deref(), Some("read"));
    a.accounts[0].access = Some("manage".into());
    a.accounts[0].read_only = false;
    assert!(mail_account_writable(&a, 7));
    a.accounts[0].access = None;
    assert!(mail_account_writable(&a, 7));
    a.accounts[0].status = Some("reauth".into());
    assert!(!mail_account_writable(&a, 7));
    a.accounts[0].status = Some("connected".into());
    a.gmail = false;
    assert!(!mail_account_writable(&a, 7));
    a.gmail = true;
    a.accounts[0].access = Some("future".into());
    assert!(!mail_account_writable(&a, 7));
    let mut m = MailMessage { account_id: 7, id: "same/+=".into(), thread_id: Some("thread".into()), ..Default::default() };
    let key = mail_reply_key(&a, Some(&m)).unwrap();
    m.id = "other".into();
    assert_ne!(Some(&key), mail_reply_key(&a, Some(&m)).as_ref());
    m.id = "same/+=".into();
    a.accounts[0].created_at += 1.0;
    assert_ne!(Some(&key), mail_reply_key(&a, Some(&m)).as_ref());
    assert!(mail_reply_key(&a, None).is_none());
    let account = &a.accounts[0];
    assert!(mail_reply_same_account(Some(account), Some(account)));
    assert!(!mail_reply_same_account(Some(account), None));
    let replacement = MailAccount { email: "replacement@example.com".into(), ..account.clone() };
    assert!(!mail_reply_same_account(Some(account), Some(&replacement)));
}

#[test]
fn parsed_access() {
    let cases: [(&str, Option<&str>, bool); 11] = [
        ("", None, true),
        (",\"access\":\"manage\"", Some("manage"), true),
        (",\"access\":\"read\"", Some("read"), false),
        (",\"access\":\"future\"", Some("future"), false),
        (",\"access\":\"\"", Some(""), false),
        (",\"access\":false", Some(""), false),
        (",\"access\":true", Some(""), false),
        (",\"access\":123", Some(""), false),
        (",\"access\":{}", Some(""), false),
        (",\"access\":[]", Some(""), false),
        (",\"access\":null", Some(""), false),
    ];
    for (field, access, writable) in cases {
        let text = format!("{{\"accounts\":[{{\"id\":7,\"provider\":\"gmail\",\"email\":\"a@example.com\",\"status\":\"connected\"{field}}}],\"providers\":[\"gmail\"]}}");
        let a = MailAccounts::parse(&Json::parse_str(&text).unwrap()).unwrap();
        assert_eq!(a.accounts.len(), 1);
        assert_eq!(a.accounts[0].access.as_deref(), access, "{field}");
        assert_eq!(mail_account_writable(&a, 7), writable, "{field}");
    }
}

fn draft<'a>(drafts: &'a mut Vec<MailReply>, key: &str) -> &'a mut MailReply {
    mail_reply_find(drafts, Some(key), false).unwrap()
}

#[test]
fn outcomes() {
    let mut drafts = Vec::new();
    assert!(mail_reply_find(&mut drafts, Some("7:first"), true).is_some());
    assert!(mail_reply_find(&mut drafts, None, true).is_none());
    assert!(mail_reply_find(&mut drafts, Some("absent"), false).is_none());
    assert_eq!(drafts.len(), 1);
    let d = draft(&mut drafts, "7:first");
    assert!(!d.begin(100.0));
    d.text = "answer".into();
    d.open = true;
    assert!(d.begin(100.0));
    assert!(!d.begin(100.0));
    assert!(!d.reconcile());
    let accepted = Json::parse_str("{\"status\":\"accepted\",\"action\":\"reply\"}").unwrap();
    let e = ApiError::new(ApiErrorKind::Http, 403, Some("private provider details"), -1.0);
    d.finish(false, false, &NULL, Some(&e), 100.0);
    assert!(!d.uncertain);
    assert_eq!(d.text, "answer");
    assert!(d.error.is_some());
    assert!(d.begin(100.0));
    let e = ApiError::new(ApiErrorKind::Http, 429, None, 90.0);
    d.finish(false, false, &NULL, Some(&e), 100.0);
    assert_eq!(d.retry_until as i64, 90100);
    assert!(!d.begin(90099.0));
    assert!(d.begin(90100.0));
    let e = ApiError::new(ApiErrorKind::Http, 502, None, -1.0);
    d.finish(false, false, &NULL, Some(&e), 90100.0);
    assert!(d.uncertain);
    assert!(!d.begin(1000000.0));
    assert_eq!(d.text, "answer");
    assert!(d.reconcile());
    assert!(d.begin(90100.0));
    d.finish(true, true, &accepted, Some(&e), 90100.0);
    assert!(d.uncertain);
    assert_eq!(d.text, "answer");
    assert!(d.reconcile());
    assert!(d.begin(90100.0));
    let e = ApiError::new(ApiErrorKind::Network, 0, None, -1.0);
    d.finish(false, false, &NULL, Some(&e), 90100.0);
    assert!(d.uncertain);
    assert!(d.reconcile());
    assert!(d.begin(90100.0));
    let e = ApiError::new(ApiErrorKind::Http, 408, None, -1.0);
    d.finish(false, false, &NULL, Some(&e), 90100.0);
    assert!(d.uncertain);
    assert_eq!(d.text, "answer");
    assert!(d.reconcile());
    assert!(d.begin(90100.0));
    let wrong = Json::parse_str("{\"status\":\"accepted\",\"action\":\"send\"}").unwrap();
    d.finish(false, true, &wrong, Some(&e), 90100.0);
    assert!(d.uncertain);
    assert!(d.reconcile());
    assert!(d.begin(90100.0));
    mail_reply_find(&mut drafts, Some("8:first"), true).unwrap().text = "other draft".into();
    let d = draft(&mut drafts, "7:first");
    d.finish(false, true, &accepted, None, 90100.0);
    assert!(d.sent);
    assert!(!d.open);
    assert_eq!(d.text, "");
    d.finish(false, false, &NULL, Some(&e), 90100.0);
    assert!(d.sent);
    assert_eq!(draft(&mut drafts, "8:first").text, "other draft");
    drafts.clear();
    assert!(drafts.is_empty());
}

#[test]
fn refusal_guidance() {
    let mut drafts = Vec::new();
    let d = mail_reply_find(&mut drafts, Some("7:first"), true).unwrap();
    d.text = "answer".into();
    assert!(d.begin(100.0));
    d.finish(false, false, &NULL, Some(&ApiError::new(ApiErrorKind::Http, 502, None, -1.0)), 100.0);
    assert!(d.uncertain);
    let uncertain_error = d.error.unwrap();
    assert!(d.reconcile());
    for status in [422, 451] {
        assert!(d.begin(100.0));
        d.finish(false, false, &NULL, Some(&ApiError::new(ApiErrorKind::Http, status, None, -1.0)), 100.0);
        assert!(!d.uncertain);
        assert!(!d.sent);
        assert_eq!(d.text, "answer");
        assert!(d.error.is_some_and(|e| e != uncertain_error));
        assert!(!d.reconcile());
    }
    assert!(d.begin(100.0));
}

#[test]
fn wire() {
    let address = ServerAddress::parse("https://example.com").unwrap();
    let client = ApiClient::new(&address, "brm_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa").unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let seen = calls.clone();
    let transport = move |r: &TransportRequest<'_>| -> Result<TransportResponse, Option<String>> {
        seen.fetch_add(1, Ordering::SeqCst);
        assert_eq!(r.method, "POST");
        assert_eq!(r.url, "https://example.com/api/v1/mail/accounts/7/messages/same%2F%2B%3D/reply");
        let body = Json::parse(r.body).unwrap();
        assert_eq!(body.count(), 1);
        assert_eq!(body.get("text").str(), Some(" Thanks\n"));
        Ok(TransportResponse {
            status: 200,
            content_type: Some("application/json".into()),
            retry_after: None,
            body: b"{\"status\":\"accepted\",\"action\":\"reply\"}".to_vec(),
        })
    };
    client.set_transport(Arc::new(transport));
    let mut args = Json::object();
    args.set_num("account", 7.0);
    args.set("id", "same/+=");
    args.set("text", " Thanks\n");
    args.set("to", "must-not-forward@example.com");
    args.set_bool("replyAll", true);
    assert!(client.call("reply_mail_message", &args, 0).is_ok());
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    args.set("text", " \n");
    let e = client.call("reply_mail_message", &args, 0).unwrap_err();
    assert_eq!(e.status, 400);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    args.set("text", "valid");
    args.set_num("account", 0.0);
    assert!(client.call("reply_mail_message", &args, 0).is_err());
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}
