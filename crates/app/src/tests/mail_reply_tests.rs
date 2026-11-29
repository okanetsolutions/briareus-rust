//! Port of tests/app_mail_reply_tests.c: native replies from the inbox reader.

use crate::dialogs::ids::{IDC_INPUT, IDC_NOTE, IDC_START};
use crate::screens::ScreenRef;
use crate::screens::mail_inbox::internal::*;
use crate::screens::mail_inbox::{self, tick};
use crate::store::with_store;
use crate::testing::{FIXTURE_TOKEN, ScreenFixture, action, draw, find, modal_answer, select};
use briareus_core::api::{ApiClient, ServerAddress};
use briareus_core::mail_reply::{MailReply, mail_reply_find};
use briareus_core::models::Route;
use std::sync::Arc;
use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, GetDlgItem, GetDlgItemTextW, IDCANCEL, IDOK, SetDlgItemTextW};
use windows::core::{PCWSTR, w};

fn route(method: &str, path: &str) -> Route {
    Route { method: method.into(), path: path.into(), access: "admin".into() }
}

fn routes(n: usize) -> Vec<Route> {
    let all = vec![
        route("GET", "/settings/mail/accounts"),
        route("GET", "/mail/messages"),
        route("GET", "/mail/accounts/{account}/messages/{id}"),
        route("POST", "/mail/accounts/{account}/messages/{id}/reply"),
        route("DELETE", "/mail/accounts/{account}/messages/{id}"),
    ];
    all.into_iter().take(n).collect()
}

const ACCOUNTS: &str = r#""accounts":[{"id":7,"provider":"gmail","email":"one@example.com","access":"manage","status":"connected","createdAt":100},{"id":8,"provider":"outlook","email":"two@example.com","access":"manage","status":"connected","createdAt":200}],"providers":["gmail","outlook"]"#;
const ROWS: &str = r#""messages":[{"accountId":7,"id":"same/+=","subject":"First","receivedAt":200,"isRead":true},{"accountId":8,"id":"same/+=","subject":"Second","receivedAt":100,"isRead":true}]"#;
const FIRST_MESSAGE: &str = r#""message":{"accountId":7,"id":"same/+=","threadId":"thread-one","subject":"First","from":{"address":"sender@example.com"},"replyTo":[{"address":"reply@example.com"}],"body":{"text":"First body"}}"#;
const SECOND_MESSAGE: &str = r#""message":{"accountId":8,"id":"same/+=","threadId":"thread-two","subject":"Second","body":{"text":"Second body"}}"#;
const ACCEPTED: &str = r#"{"status":"accepted","action":"reply"}"#;

fn first() -> String {
    format!("{{{ACCOUNTS},{ROWS},{FIRST_MESSAGE}}}")
}
fn second() -> String {
    format!("{{{ACCOUNTS},{ROWS},{SECOND_MESSAGE}}}")
}

fn setup() -> (ScreenFixture, ScreenRef) {
    let f = ScreenFixture::new(routes(5));
    f.state().read_response = Some(first());
    f.state().write_response = Some(ACCEPTED.into());
    let s = mail_inbox::new();
    s.with(|s, cx| s.visible(cx, true));
    f.pump(2);
    select(&s, "First");
    f.pump(1);
    (f, s)
}

fn inbox<R>(s: &ScreenRef, f: impl FnOnce(&mut Inbox) -> R) -> R {
    s.with_as(|s: &mut Inbox, _| f(s)).expect("the inbox is not busy")
}

/// Creates (or takes) the open message's draft with `text`, opened; its key (C `draft`).
fn draft(s: &ScreenRef, text: &str) -> String {
    let text = text.to_string();
    inbox(s, |s| {
        s.with_draft(true, |d| {
            d.text = text;
            d.open = true;
            d.key.clone()
        })
    })
    .expect("a draft")
}

/// The draft with this key, as the store holds it now.
fn get(key: &str) -> MailReply {
    with_store(|s| mail_reply_find(&mut s.mail_replies, Some(key), false).cloned()).expect("the draft")
}

fn change(key: &str, f: impl FnOnce(&mut MailReply)) {
    with_store(|s| mail_reply_find(&mut s.mail_replies, Some(key), false).map(f));
}

/// The open message's draft key (C `screen_mail_reply_draft(s, false)`, compared by identity).
fn current_key(s: &ScreenRef) -> Option<String> {
    inbox(s, |s| s.with_draft(false, |d| d.key.clone()))
}

fn send_reply(s: &ScreenRef) {
    action(s, ACT_REPLY_SEND, 0);
}

fn set_routes(n: usize) {
    with_store(|s| s.routes = routes(n));
}

fn body_account(s: &ScreenRef) -> i32 {
    inbox(s, |s| s.body_account())
}

fn select_second(f: &ScreenFixture, s: &ScreenRef) {
    f.state().read_response = Some(second());
    select(s, "Second");
    f.pump(1);
    assert_eq!(body_account(s), 8);
}

fn reopen_first(f: &ScreenFixture, s: &ScreenRef) {
    f.state().read_response = Some(first());
    select(s, "First");
    f.pump(1);
    assert_eq!(body_account(s), 7);
}

fn other_client(origin: &str) -> Arc<ApiClient> {
    let address = ServerAddress::parse(origin).expect("the address parses");
    let token = FIXTURE_TOKEN.replace('a', "b");
    Arc::new(ApiClient::new(&address, &token).expect("the token is valid"))
}

#[test]
fn reply_keyboard_eligibility() {
    let (f, s) = setup();
    // The C swapped the vtable's action to record what `r` asks for; Rust asks `reply_key_action`, which `key` uses.
    // `r` on the eligible mailbox opens the draft dialog, so only the provider cases press the key itself.
    assert_eq!(inbox(&s, |s| s.reply_key_action()), ACT_REPLY);
    inbox(&s, |s| s.accounts.accounts[0].read_only = true);
    assert_eq!(inbox(&s, |s| s.reply_key_action()), ACT_PROVIDER);
    assert!(s.with(|s, cx| s.key(cx, u32::from(b'R'), false, false)).unwrap());
    inbox(&s, |s| s.accounts.accounts[0].read_only = false);
    set_routes(3);
    assert_eq!(inbox(&s, |s| s.reply_key_action()), ACT_PROVIDER);
    assert!(s.with(|s, cx| s.key(cx, u32::from(b'R'), false, false)).unwrap());
    assert_eq!(f.writes(), 0);
    assert!(current_key(&s).is_none());
    s.destroy();
}

fn dialog_text(dialog: windows::Win32::Foundation::HWND, id: i32) -> String {
    let mut buf = [0u16; 1024];
    // SAFETY: the buffer is valid for its length.
    let n = unsafe { GetDlgItemTextW(dialog, id, &mut buf) } as usize;
    String::from_utf16_lossy(&buf[..n])
}

fn type_in_draft_dialog() {
    // SAFETY: plain window queries and a text change on this thread's dialog.
    unsafe {
        let dialog = FindWindowW(PCWSTR::null(), w!("Mail reply draft")).expect("the draft dialog");
        assert!(GetDlgItem(Some(dialog), IDC_INPUT).is_ok());
        let context = dialog_text(dialog, IDC_NOTE);
        assert!(context.contains("one@example.com"));
        assert!(context.contains("reply@example.com"));
        assert!(context.contains("First"));
        SetDlgItemTextW(dialog, IDC_INPUT, w!("edited\r\nreply")).expect("the text is set");
    }
}

#[test]
fn draft_dialog_never_sends() {
    let (f, s) = setup();
    let key = draft(&s, "original draft");
    modal_answer(&s, ACT_REPLY, 0, IDC_START, Some(Box::new(type_in_draft_dialog)));
    f.pump(1);
    assert_eq!(get(&key).text, "edited\nreply");
    assert_eq!(f.writes(), 0);
    change(&key, |d| d.text = "previous saved draft".to_string());
    modal_answer(&s, ACT_REPLY, 0, IDCANCEL.0, Some(Box::new(type_in_draft_dialog)));
    f.pump(1);
    assert_eq!(get(&key).text, "previous saved draft");
    assert_eq!(f.writes(), 0);
    s.destroy();
}

#[test]
fn old_completion_cannot_touch_new_connection() {
    let (f, s) = setup();
    draft(&s, "old connection");
    f.state().block_write = true;
    send_reply(&s);
    assert!(f.entered().wait(10000));
    s.destroy();
    let replacement = other_client("https://replacement.example");
    with_store(|st| {
        st.mail_replies.clear();
        st.client = Some(replacement.clone());
        let d = mail_reply_find(&mut st.mail_replies, Some("unrelated"), true).expect("a draft");
        d.text = "new connection draft".to_string();
    });
    f.resume().set();
    f.pump(1);
    let d = get("unrelated");
    assert_eq!(d.text, "new connection draft");
    assert!(!d.sent);
    assert!(!d.uncertain);
    with_store(|st| st.client = Some(f.client.clone()));
}

#[test]
fn gating_and_success() {
    let (f, s) = setup();
    let key = draft(&s, " Thanks\n");
    set_routes(3);
    send_reply(&s);
    assert_eq!(f.writes(), 0);
    set_routes(5);
    f.set_permission("manage");
    send_reply(&s);
    assert_eq!(f.writes(), 0);
    f.set_permission("admin");
    inbox(&s, |s| s.accounts.accounts[0].read_only = true);
    send_reply(&s);
    assert_eq!(f.writes(), 0);
    inbox(&s, |s| {
        s.accounts.accounts[0].read_only = false;
        s.accounts.accounts[0].status = Some("reauth".to_string());
    });
    send_reply(&s);
    assert_eq!(f.writes(), 0);
    inbox(&s, |s| {
        s.accounts.accounts[0].status = Some("connected".to_string());
        s.accounts.gmail = false;
    });
    send_reply(&s);
    assert_eq!(f.writes(), 0);
    inbox(&s, |s| s.accounts.gmail = true);
    f.state().block_write = true;
    send_reply(&s);
    assert!(f.entered().wait(10000));
    assert!(get(&key).pending);
    send_reply(&s);
    assert_eq!(f.writes(), 1);
    assert_eq!(f.state().method.as_deref(), Some("POST"));
    assert_eq!(f.state().url.as_deref(), Some("https://example.com/api/v1/mail/accounts/7/messages/same%2F%2B%3D/reply"));
    let body = f.state().body.clone().expect("a JSON body");
    assert_eq!(body.count(), 1);
    assert_eq!(body.get("text").str(), Some(" Thanks\n"));
    let doc = draw(&s);
    let cancel = find(&doc, "Cancel reply").expect("Cancel reply");
    assert_eq!(doc.items[cancel].action, 0);
    f.resume().set();
    f.pump(1);
    let d = get(&key);
    assert!(!d.pending);
    assert!(d.sent);
    assert_eq!(d.text, "");
    send_reply(&s);
    assert_eq!(f.writes(), 1);
    s.destroy();
}

#[test]
fn refused_and_cooldown() {
    let (f, s) = setup();
    let key = draft(&s, "keep this");
    f.state().write_status = 403;
    f.state().write_response = Some(r#"{"error":"private-secret"}"#.into());
    send_reply(&s);
    f.pump(1);
    let d = get(&key);
    assert!(!d.pending);
    assert!(!d.uncertain);
    assert_eq!(d.text, "keep this");
    let error = d.error.expect("an error");
    assert!(!error.contains("private-secret"));
    assert!(inbox(&s, |s| s.body.is_some() && s.accounts_loaded));
    f.state().write_status = 429;
    f.state().write_retry = Some("120".into());
    send_reply(&s);
    f.pump(1);
    assert_eq!(f.writes(), 2);
    assert!(get(&key).retry_until >= tick() as f64 + 110000.0);
    send_reply(&s);
    assert_eq!(f.writes(), 2);
    s.with(|s, cx| s.refresh(cx));
    f.pump(2);
    reopen_first(&f, &s);
    assert_eq!(current_key(&s).as_deref(), Some(key.as_str()));
    send_reply(&s);
    assert_eq!(f.writes(), 2);
    s.with(|s, cx| s.visible(cx, false));
    s.with(|s, cx| s.visible(cx, true));
    f.pump(2);
    reopen_first(&f, &s);
    send_reply(&s);
    assert_eq!(f.writes(), 2);
    assert_eq!(get(&key).text, "keep this");
    // Advancing the injected deadline proves the interlock, without sleeping for Retry-After.
    change(&key, |d| d.retry_until = tick() as f64 - 1.0);
    {
        let mut st = f.state();
        st.write_status = 200;
        st.write_retry = None;
        st.write_response = Some(ACCEPTED.into());
    }
    send_reply(&s);
    f.pump(1);
    assert!(get(&key).sent);
    s.destroy();
}

#[test]
fn independent_drafts_and_cancel() {
    let (f, s) = setup();
    let first_key = draft(&s, "first draft");
    action(&s, ACT_REPLY_CANCEL, 0);
    let d = get(&first_key);
    assert!(!d.open);
    assert_eq!(d.text, "first draft");
    send_reply(&s);
    assert_eq!(f.writes(), 0);
    change(&first_key, |d| d.open = true);
    select_second(&f, &s);
    let second_key = draft(&s, "second draft");
    assert_ne!(first_key, second_key);
    send_reply(&s);
    f.pump(1);
    assert!(get(&second_key).sent);
    assert_eq!(get(&first_key).text, "first draft");
    reopen_first(&f, &s);
    assert_eq!(current_key(&s).as_deref(), Some(first_key.as_str()));
    f.state().block_write = true;
    send_reply(&s);
    assert!(f.entered().wait(10000));
    select_second(&f, &s);
    let d = get(&first_key);
    assert!(d.uncertain);
    assert!(d.pending);
    assert_eq!(d.text, "first draft");
    draft(&s, "new second draft");
    f.resume().set();
    f.pump(1);
    let d = get(&first_key);
    assert!(d.uncertain);
    assert!(!d.pending);
    assert_eq!(d.text, "first draft");
    assert_eq!(get(&second_key).text, "new second draft");
    reopen_first(&f, &s);
    send_reply(&s);
    assert_eq!(f.writes(), 2);
    s.destroy();
}

#[test]
fn uncertain_reopen_reconcile() {
    for status in [502, 408, 0, 200] {
        let (f, s) = setup();
        let key = draft(&s, "uncertain draft");
        {
            let mut st = f.state();
            st.write_status = status;
            st.fail_write = status == 0;
            st.write_response = Some(r#"{"status":"queued"}"#.into());
        }
        send_reply(&s);
        f.pump(1);
        let d = get(&key);
        assert!(d.uncertain, "status {status}");
        assert_eq!(d.text, "uncertain draft");
        send_reply(&s);
        assert_eq!(f.writes(), 1);
        s.destroy();
        let s = mail_inbox::new();
        s.with(|s, cx| s.visible(cx, true));
        f.pump(2);
        reopen_first(&f, &s);
        assert_eq!(current_key(&s).as_deref(), Some(key.as_str()));
        send_reply(&s);
        assert_eq!(f.writes(), 1);
        modal_answer(&s, ACT_REPLY_RECONCILE, 0, IDCANCEL.0, None);
        f.pump(1);
        assert!(get(&key).uncertain);
        modal_answer(&s, ACT_REPLY_RECONCILE, 0, IDOK.0, None);
        f.pump(1);
        assert!(!get(&key).uncertain);
        assert_eq!(f.writes(), 1);
        {
            let mut st = f.state();
            st.fail_write = false;
            st.write_status = 200;
            st.write_response = Some(ACCEPTED.into());
        }
        send_reply(&s);
        f.pump(1);
        assert_eq!(f.writes(), 2);
        assert!(get(&key).sent);
        s.destroy();
    }
}

#[test]
fn stale_read_and_replacement() {
    let (f, s) = setup();
    let key = draft(&s, "original draft");
    f.state().block_read = true;
    s.with_as(|s: &mut Inbox, cx| {
        s.clear_selection(cx);
        s.selected_id = Some("same/+=".to_string());
        s.selected_account = 7;
        s.load_body(cx);
    });
    assert!(f.entered().wait(10000));
    s.with_as(|s: &mut Inbox, cx| {
        s.clear_selection(cx);
        s.selected_id = Some("same/+=".to_string());
        s.selected_account = 8;
    });
    f.resume().set();
    f.pump(1);
    assert!(inbox(&s, |s| s.body.is_none()));
    assert_eq!(get(&key).text, "original draft");
    {
        let mut st = f.state();
        st.block_read = false;
        st.read_response = Some(second());
    }
    s.with_as(|s: &mut Inbox, cx| s.load_body(cx));
    f.pump(1);
    assert_eq!(body_account(&s), 8);
    draft(&s, "second");
    f.state().read_response = Some(second().replace("two@example.com", "replacement@example.com"));
    s.with_as(|s: &mut Inbox, cx| s.load_accounts(cx));
    f.pump(2);
    assert!(inbox(&s, |s| s.selected_id.is_none() && s.body.is_none()));
    send_reply(&s);
    assert_eq!(f.writes(), 0);
    f.state().read_response = Some(first());
    s.destroy();
}

#[test]
fn teardown_and_connection() {
    let (f, s) = setup();
    let key = draft(&s, "cancelled draft");
    f.state().block_write = true;
    send_reply(&s);
    assert!(f.entered().wait(10000));
    s.destroy();
    let d = get(&key);
    assert!(d.uncertain);
    assert!(d.pending);
    let mut copy = d.clone();
    assert!(!copy.reconcile());
    f.resume().set();
    f.pump(1);
    let d = get(&key);
    assert!(!d.pending);
    assert!(d.uncertain);
    assert_eq!(d.text, "cancelled draft");
    let s = mail_inbox::new();
    s.with(|s, cx| s.visible(cx, true));
    f.pump(2);
    reopen_first(&f, &s);
    let other = other_client("https://another.example");
    with_store(|st| st.client = Some(other.clone()));
    send_reply(&s);
    assert_eq!(f.writes(), 1);
    assert!(current_key(&s).is_none());
    with_store(|st| st.client = Some(f.client.clone()));
    s.destroy();
}
