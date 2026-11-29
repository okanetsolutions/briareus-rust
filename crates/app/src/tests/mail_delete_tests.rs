//! Port of tests/app_mail_delete_tests.c: native deletion of the selected inbox message.

use crate::screens::ScreenRef;
use crate::screens::mail_inbox;
use crate::store::with_store;
use crate::testing::{ScreenFixture, action, draw, find, modal_answer, select};
use briareus_core::models::Route;
use windows::Win32::UI::WindowsAndMessaging::{IDCANCEL, IDOK};

fn route(method: &str, path: &str) -> Route {
    Route { method: method.into(), path: path.into(), access: "admin".into() }
}

fn routes(n: usize) -> Vec<Route> {
    let all = vec![
        route("GET", "/settings/mail/accounts"),
        route("GET", "/mail/messages"),
        route("GET", "/mail/accounts/{account}/messages/{id}"),
        route("DELETE", "/mail/accounts/{account}/messages/{id}"),
    ];
    all.into_iter().take(n).collect()
}

const MAIL: &str = r#"{"accounts":[{"id":7,"provider":"gmail","email":"one@example.com","status":"connected"},{"id":8,"provider":"outlook","email":"two@example.com","status":"connected"}],"providers":["gmail","outlook"],"messages":[{"accountId":7,"id":"same/+=","subject":"Selected","receivedAt":200,"isRead":true},{"accountId":8,"id":"same/+=","subject":"Other mailbox","receivedAt":100,"isRead":true}],"nextCursor":"older","message":{"accountId":7,"id":"same/+=","subject":"Selected","body":{"text":"private selected body"}}}"#;

/// The button's action and arg.
fn setup() -> (ScreenFixture, ScreenRef, i32, isize) {
    let f = ScreenFixture::new(routes(4));
    f.state().read_response = Some(MAIL.into());
    f.state().write_response = Some(r#"{"ok":true}"#.into());
    let s = mail_inbox::new();
    s.with(|s, cx| s.visible(cx, true));
    f.pump(2);
    select(&s, "Selected");
    f.pump(1);
    let doc = draw(&s);
    let i = find(&doc, "Delete message").expect("Delete message");
    let (act, arg) = (doc.items[i].action, doc.items[i].arg);
    assert_ne!(act, 0);
    (f, s, act, arg)
}

fn set_routes(n: usize) {
    with_store(|s| s.routes = routes(n));
}

#[test]
fn delete_requires_confirmation() {
    let (f, s, act, arg) = setup();
    modal_answer(&s, act, arg, IDCANCEL.0, None);
    f.pump(1);
    assert_eq!(f.writes(), 0);
    assert!(find(&draw(&s), "private selected body").is_some());
    f.set_permission("read");
    action(&s, act, arg);
    assert_eq!(f.writes(), 0);
    f.set_permission("admin");
    set_routes(3);
    action(&s, act, arg);
    assert_eq!(f.writes(), 0);
    set_routes(4);
    let revoked = std::rc::Rc::new(std::cell::Cell::new(false));
    let flag = revoked.clone();
    modal_answer(
        &s,
        act,
        arg,
        IDOK.0,
        Some(Box::new(move || {
            with_store(|s| s.device.permission = "read".to_string());
            flag.set(true);
        })),
    );
    assert!(revoked.get());
    assert_eq!(f.writes(), 0);
    s.destroy();
}

#[test]
fn delete_selected_only() {
    let (f, s, act, arg) = setup();
    f.state().block_write = true;
    modal_answer(&s, act, arg, IDOK.0, None);
    assert!(f.entered().wait(10000));
    assert_eq!(f.writes(), 1);
    assert_eq!(f.state().method.as_deref(), Some("DELETE"));
    assert_eq!(f.state().url.as_deref(), Some("https://example.com/api/v1/mail/accounts/7/messages/same%2F%2B%3D"));
    action(&s, act, arg);
    assert_eq!(f.writes(), 1);
    f.resume().set();
    f.pump(2);
    let doc = draw(&s);
    assert!(find(&doc, "Selected").is_none());
    assert!(find(&doc, "Other mailbox").is_some());
    assert!(find(&doc, "private selected body").is_none());
    let more = find(&doc, "Load older messages").expect("Load older messages");
    assert_ne!(doc.items[more].action, 0);
    s.destroy();
}

#[test]
fn delete_failure_preserves_message() {
    for status in [409, 429, 502] {
        let (f, s, act, arg) = setup();
        f.state().write_status = status;
        f.state().write_response = Some(r#"{"error":"private provider secret"}"#.into());
        modal_answer(&s, act, arg, IDOK.0, None);
        f.pump(1);
        assert_eq!(f.writes(), 1);
        let doc = draw(&s);
        assert!(find(&doc, "Selected").is_some());
        assert!(find(&doc, "Other mailbox").is_some());
        assert!(find(&doc, "private selected body").is_some());
        for it in &doc.items {
            assert!(!it.text.as_deref().unwrap_or("").contains("private provider secret"));
        }
        s.destroy();
    }
}

#[test]
fn deletion_respects_lifecycle() {
    let (f, s, act, arg) = setup();
    f.state().block_write = true;
    modal_answer(&s, act, arg, IDOK.0, None);
    assert!(f.entered().wait(10000));
    s.with(|s, cx| s.visible(cx, false));
    f.resume().set();
    f.pump(1);
    let doc = draw(&s);
    assert!(find(&doc, "Selected").is_none());
    assert!(find(&doc, "private selected body").is_none());
    s.destroy();
}
