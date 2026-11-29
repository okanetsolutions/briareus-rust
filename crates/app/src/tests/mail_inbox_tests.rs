//! Port of tests/app_mail_inbox_tests.c: automated screen/transport regressions; no provider calls, sign-in or
//! mailbox mutations.

use crate::doc::Doc;
use crate::pane::Pane;
use crate::screens::ScreenRef;
use crate::screens::mail_inbox::internal::*;
use crate::screens::mail_inbox::{self, mail_inbox_offered, mail_inbox_result_current, mail_inbox_set_thread_filter, tick};
use crate::store::{self, Request, with_store};
use crate::testing::{Event, ScreenFixture, draw, find, select};
use crate::theme::theme;
use briareus_core::api::{TransportRequest, TransportResponse};
use briareus_core::models::Route;
use std::sync::{Arc, Mutex, MutexGuard};
use windows::Win32::Foundation::{LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{ClientToScreen, RDW_INVALIDATE, RDW_UPDATENOW, RedrawWindow};
use windows::Win32::UI::WindowsAndMessaging::{GetClientRect, MoveWindow, SW_SHOWNA, SendMessageW, ShowWindow, WM_MOUSEWHEEL};

fn route(method: &str, path: &str) -> Route {
    Route { method: method.into(), path: path.into(), access: "admin".into() }
}

fn routes(n: usize) -> Vec<Route> {
    let all = vec![
        route("GET", "/settings/mail/accounts"),
        route("GET", "/mail/messages"),
        route("GET", "/mail/accounts/{account}/messages/{id}"),
    ];
    all.into_iter().take(n).collect()
}

const ACCOUNTS: &str = r#"{"accounts":[{"id":7,"email":"one@example.com","provider":"gmail","status":"connected"},{"id":8,"email":"two@example.com","provider":"outlook","status":"connected"}],"providers":["gmail","outlook"]}"#;
const PAGE: &str = r#"{"messages":[{"accountId":8,"id":"same/+=","subject":"Second account","receivedAt":200,"isRead":false},{"accountId":7,"id":"same/+=","subject":"First account","receivedAt":100,"isRead":false}],"nextCursor":"older/+="}"#;
const OLDER: &str = r#"{"messages":[{"accountId":7,"id":"same/+=","subject":"First account","receivedAt":100},{"accountId":7,"id":"old","subject":"Older","receivedAt":50}],"nextCursor":null}"#;
const SECOND_BODY: &str = "<script>literal</script> [link](https://remote)";
const COOLDOWN: &str = "Mail cooldown is active. Retry buttons become available when it ends.";

/// What the stub transport answers and saw (C `InboxStub`).
#[derive(Default)]
struct Stub {
    accounts: String,
    page: Option<String>,
    older: Option<String>,
    message: Option<String>,
    body_status: i32,
    list_status: i32,
    account_status: i32,
    retry_after: f64,
    calls: usize,
    list_calls: usize,
    body_calls: usize,
    last_list: String,
    last_body: String,
    block_first: bool,
    block_body: bool,
}

struct Harness {
    f: ScreenFixture,
    stub: Arc<Mutex<Stub>>,
    entered: Arc<Event>,
    resume: Arc<Event>,
}

impl Harness {
    fn stub(&self) -> MutexGuard<'_, Stub> {
        self.stub.lock().unwrap_or_else(|e| e.into_inner())
    }
    fn pump(&self, n: usize) {
        self.f.pump(n);
    }
}

impl Drop for Harness {
    fn drop(&mut self) {
        self.resume.set();
    }
}

fn answer(s: &Stub, url: &str) -> (i32, String) {
    if url.contains("settings/mail/accounts") {
        if s.account_status != 0 {
            return (s.account_status, "{}".into());
        }
        return (200, s.accounts.clone());
    }
    if url.contains("/mail/messages") {
        let mut answer = if url.contains("cursor=") {
            s.older.clone().unwrap_or_else(|| OLDER.into())
        } else {
            s.page.clone().unwrap_or_else(|| PAGE.into())
        };
        if url.contains("account=7") {
            answer = r#"{"messages":[{"accountId":7,"id":"same/+=","subject":"First account","receivedAt":100}],"nextCursor":null}"#.into();
        }
        if url.contains("account=8") {
            answer = r#"{"messages":[{"accountId":8,"id":"same/+=","subject":"Second account","receivedAt":200}],"nextCursor":null}"#.into();
        }
        if s.list_status != 0 {
            return (s.list_status, r#"{"error":"private provider error"}"#.into());
        }
        return (200, answer);
    }
    let second = url.contains("/8/");
    let mut answer: String = if second {
        r#"{"message":{"accountId":8,"id":"same/+=","subject":"Second account","isRead":false,"body":{"text":"<script>literal</script> [link](https://remote)","html":"<script>active</script>","truncated":true},"attachments":[{"name":"report.pdf","size":123,"mimeType":"application/pdf"}]}}"#.into()
    } else {
        r#"{"message":{"accountId":7,"id":"same/+=","subject":"First account","isRead":false,"body":{"text":"First body"}}}"#.into()
    };
    if let Some(m) = &s.message {
        answer = m.clone();
    }
    if s.body_status != 0 {
        return (s.body_status, r#"{"error":"private provider error"}"#.into());
    }
    (200, answer)
}

fn setup(stub: Stub) -> Harness {
    setup_routes(stub, 3)
}

fn setup_routes(stub: Stub, n: usize) -> Harness {
    let f = ScreenFixture::new(routes(n));
    let stub = Arc::new(Mutex::new(stub));
    let (entered, resume) = (Arc::new(Event::new()), Arc::new(Event::new()));
    let (st, en, re) = (stub.clone(), entered.clone(), resume.clone());
    f.wrap_transport(move |_t, r: &TransportRequest<'_>| {
        // Capture on the worker; assert only after completion has been delivered on the UI thread.
        let read = r.method == "GET" && r.body.is_empty();
        let block = {
            let mut s = st.lock().unwrap_or_else(|e| e.into_inner());
            if r.url.contains("settings/mail/accounts") {
                false
            } else if r.url.contains("/mail/messages") {
                s.list_calls += 1;
                s.last_list = r.url.to_string();
                s.block_first && s.list_calls == 1
            } else {
                s.body_calls += 1;
                s.last_body = r.url.to_string();
                s.block_body && s.body_calls == 1
            }
        };
        if block {
            en.set();
            re.wait(5000);
        }
        let mut s = st.lock().unwrap_or_else(|e| e.into_inner());
        let (mut status, body) = answer(&s, r.url);
        if !read && status == 200 {
            status = 500;
        }
        let retry_after = (s.retry_after > 0.0).then(|| format!("{:.0}", s.retry_after));
        s.calls += 1;
        Ok(TransportResponse { status, content_type: Some("application/json".into()), retry_after, body: body.into_bytes() })
    });
    Harness { f, stub, entered, resume }
}

fn accounts_stub() -> Stub {
    Stub { accounts: ACCOUNTS.into(), ..Default::default() }
}

fn visible(s: &ScreenRef, shown: bool) {
    s.with(|s, cx| s.visible(cx, shown)).expect("not busy");
}
fn timer(s: &ScreenRef) {
    s.with(|s, cx| s.timer(cx, TIMER_INBOX)).expect("not busy");
}
fn refresh(s: &ScreenRef) {
    s.with(|s, cx| s.refresh(cx)).expect("not busy");
}
fn key(s: &ScreenRef, vk: u8) -> bool {
    s.with(|s, cx| s.key(cx, u32::from(vk), false, false)).expect("not busy")
}
fn click(s: &ScreenRef, text: &str) {
    crate::testing::click(s, text);
}
fn draw_width(s: &ScreenRef, width: i32) -> Doc {
    let mut doc = Doc::new();
    doc.begin(width);
    s.with(|s, cx| s.layout(cx, &mut doc)).expect("not busy");
    doc.end();
    doc
}
fn count(doc: &Doc, text: &str) -> usize {
    doc.items.iter().filter(|i| i.text.as_deref() == Some(text)).count()
}
fn expire_cooldown() {
    with_store(|s| s.mail_retry_until = tick());
}

#[test]
fn screen_reads() {
    let h = setup(accounts_stub());
    let s = mail_inbox::new();
    visible(&s, true);
    h.pump(2);
    assert_eq!(h.stub().body_calls, 0);
    let doc = draw(&s);
    assert!(find(&doc, "Second account").unwrap() < find(&doc, "First account").unwrap());
    select(&s, "Second account");
    h.pump(1);
    assert_eq!(h.stub().last_body, "https://example.com/api/v1/mail/accounts/8/messages/same%2F%2B%3D");
    let doc = draw(&s);
    let i = find(&doc, SECOND_BODY).expect("the literal body");
    assert_eq!(doc.items[i].action, 0);
    assert!(find(&doc, "<script>active</script>").is_none());
    assert!(find(&doc, "report.pdf | application/pdf | 123 bytes").is_some());
    assert!(find(&doc, "The server truncated this body. Open at the provider to read the complete message.").is_some());
    click(&s, "Close message");
    select(&s, "First account");
    h.pump(1);
    assert_eq!(h.stub().last_body, "https://example.com/api/v1/mail/accounts/7/messages/same%2F%2B%3D");
    click(&s, "Close message");
    click(&s, "Load older messages");
    h.pump(1);
    assert!(h.stub().last_list.contains("cursor=older%2F%2B%3D"));
    let doc = draw(&s);
    assert!(find(&doc, "Older").is_some());
    assert!(find(&doc, "Load older messages").is_none());
    assert_eq!(count(&doc, "First account"), 1);
    // Unread and starred are toggles. Folder false is the Outside inbox item. Each change drops the cursor.
    click(&s, "Unread only");
    h.pump(2);
    assert!(h.stub().last_list.contains("unread=1"));
    assert!(!h.stub().last_list.contains("cursor="));
    click(&s, "Unread only");
    h.pump(2);
    assert!(!h.stub().last_list.contains("unread="));
    click(&s, "Starred");
    h.pump(2);
    assert!(h.stub().last_list.contains("starred=1"));
    assert!(!h.stub().last_list.contains("cursor="));
    click(&s, "Folder");
    click(&s, "Outside inbox");
    h.pump(2);
    assert!(h.stub().last_list.contains("inbox=0"));
    assert!(!h.stub().last_list.contains("cursor="));
    click(&s, "Reset filters");
    h.pump(2);
    assert!(!h.stub().last_list.contains("unread="));
    click(&s, "Mailbox");
    click(&s, "one@example.com");
    h.pump(2);
    let doc = draw(&s);
    assert!(h.stub().last_list.contains("account=7"));
    assert!(!h.stub().last_list.contains("cursor="));
    assert!(find(&doc, "First account").is_some());
    assert!(find(&doc, "Second account").is_none());
    click(&s, "Mailbox");
    click(&s, "All mailboxes");
    h.pump(2);
    assert!(!h.stub().last_list.contains("account="));
    visible(&s, false);
    let doc = draw(&s);
    assert!(find(&doc, "First account").is_none());
    assert!(find(&doc, "Older").is_none());
    s.destroy();
}

#[test]
fn provider_actions() {
    for (u, url) in ["https://mail.google.com/mail/u/0/#inbox/abc", "javascript:alert(1)"].iter().enumerate() {
        let body = format!(r#"{{"message":{{"accountId":7,"id":"same/+=","webUrl":"{url}","body":{{"text":"Hello"}}}}}}"#);
        let h = setup(Stub { accounts: ACCOUNTS.into(), message: Some(body), ..Default::default() });
        let s = mail_inbox::new();
        visible(&s, true);
        h.pump(2);
        select(&s, "First account");
        h.pump(1);
        let doc = draw_width(&s, 384);
        let del = find(&doc, "Delete at provider");
        let reply = find(&doc, "Reply at provider").expect("Reply at provider");
        assert_eq!(doc.items[reply].action != 0, u == 0);
        assert_eq!(del.is_some(), u == 0);
        if let Some(del) = del {
            assert_ne!(doc.items[del].action, 0);
            assert!(doc.items[del].rc.left >= 0);
            assert!(doc.items[del].rc.right <= 384);
        }
        assert!(find(&doc, "Send").is_none());
        assert!(find(&doc, "Reply all").is_none());
        assert_eq!(h.stub().calls, 3);
        s.destroy();
    }
}

#[test]
fn stale_page() {
    let h = setup(Stub { accounts: ACCOUNTS.into(), block_first: true, ..Default::default() });
    let s = mail_inbox::new();
    visible(&s, true);
    h.pump(1);
    assert!(h.entered.wait(10000));
    // A new filter generation cancels the first page while it is in flight.
    click(&s, "Reset filters");
    h.pump(2);
    h.resume.set();
    h.pump(1);
    let doc = draw(&s);
    assert_eq!(count(&doc, "First account"), 1);
    assert_eq!(h.stub().list_calls, 2);
    // Account removal/revocation purges the old messages and selected body before reloading.
    select(&s, "Second account");
    h.pump(1);
    h.stub().accounts =
        r#"{"accounts":[{"id":7,"email":"one@example.com","provider":"gmail","status":"reauth"}],"providers":["gmail"]}"#.into();
    timer(&s);
    h.pump(2);
    let doc = draw(&s);
    assert!(find(&doc, "Second account").is_none());
    assert!(find(&doc, "First account").is_none());
    assert!(find(&doc, SECOND_BODY).is_none());
    s.destroy();
}

#[test]
fn failures() {
    let h = setup(accounts_stub());
    let s = mail_inbox::new();
    visible(&s, true);
    h.pump(2);
    h.stub().body_status = 404;
    select(&s, "Second account");
    h.pump(3);
    let doc = draw(&s);
    assert!(find(&doc, "Close message").is_none());
    assert!(find(&doc, "First account").is_some());
    assert!(find(&doc, "This message or account was removed from the synced copy. Refresh the list.").is_some());
    {
        let mut st = h.stub();
        st.body_status = 429;
        st.retry_after = 90.0;
    }
    select(&s, "Second account");
    h.pump(1);
    let doc = draw(&s);
    assert!(find(&doc, COOLDOWN).is_some());
    let i = find(&doc, "Retry message").expect("Retry message");
    assert_eq!(doc.items[i].action, 0);
    let calls = h.stub().calls;
    refresh(&s);
    timer(&s);
    assert_eq!(h.stub().calls, calls);
    // Screen changes cannot bypass Retry-After.
    visible(&s, false);
    visible(&s, true);
    assert_eq!(h.stub().calls, calls);
    let until = with_store(|s| s.mail_retry_until);
    s.destroy();
    let s = mail_inbox::new();
    visible(&s, true);
    refresh(&s);
    timer(&s);
    let doc = draw(&s);
    assert_eq!(h.stub().calls, calls);
    assert_eq!(with_store(|s| s.mail_retry_until), until);
    assert_eq!(with_store(|s| s.mail_failures), 1);
    assert!(find(&doc, COOLDOWN).is_some());
    // Simulate the deadline passing without waiting for the server's 90-second cooldown.
    expire_cooldown();
    timer(&s);
    h.pump(2);
    let doc = draw(&s);
    assert!(find(&doc, "First account").is_some());
    assert_eq!(with_store(|s| s.mail_failures), 0);
    s.destroy();
}

#[test]
fn readable_accounts() {
    let initial = [
        r#"{"accounts":[{"id":7,"email":"one@example.com","provider":"gmail","status":"connected"},{"id":8,"email":"two@example.com","provider":"outlook","status":"reauth"}],"providers":["gmail","outlook"]}"#,
        r#"{"accounts":[{"id":7,"email":"one@example.com","provider":"gmail","status":"connected"}],"providers":["gmail"]}"#,
    ];
    for (i, accounts) in initial.iter().enumerate() {
        let mut stub = Stub { accounts: accounts.to_string(), ..Default::default() };
        if i == 1 {
            stub.page = Some(r#"{"messages":[{"accountId":7,"id":"same/+=","subject":"First account","receivedAt":100}],"nextCursor":"older/+="}"#.into());
        }
        let h = setup(stub);
        let s = mail_inbox::new();
        visible(&s, true);
        h.pump(2);
        let doc = draw(&s);
        assert!(find(&doc, "First account").is_some());
        assert!(find(&doc, "Second account").is_none());
        click(&s, "Load older messages");
        h.pump(1);
        let doc = draw(&s);
        assert!(find(&doc, "Older").is_some());
        assert!(find(&doc, "Load older messages").is_none());
        timer(&s);
        h.pump(1);
        // Unchanged accounts keep loaded pages.
        assert_eq!(h.stub().list_calls, 2);
        {
            let mut st = h.stub();
            st.accounts = ACCOUNTS.into();
            st.page = Some(PAGE.into());
        }
        timer(&s);
        h.pump(2);
        let doc = draw(&s);
        assert_eq!(h.stub().list_calls, 3);
        assert!(!h.stub().last_list.contains("cursor="));
        assert!(find(&doc, "Second account").is_some());
        assert!(find(&doc, "First account").is_some());
        assert!(find(&doc, "Older").is_none());
        assert!(find(&doc, "Load older messages").is_some());
        s.destroy();
    }
}

#[test]
fn pruned_pages() {
    let pages = [
        r#"{"messages":[{"accountId":8,"id":"same/+=","subject":"Second account","receivedAt":200}],"nextCursor":"older/+="}"#,
        r#"{"messages":[{"accountId":8,"id":"same/+=","subject":"Second account","receivedAt":200}],"nextCursor":null}"#,
    ];
    for (i, page) in pages.iter().enumerate() {
        let h = setup(Stub {
            page: Some(page.to_string()),
            accounts: r#"{"accounts":[{"id":7,"email":"one@example.com","provider":"gmail","status":"connected"},{"id":8,"email":"two@example.com","provider":"outlook","status":"reauth"}],"providers":["gmail","outlook"]}"#.into(),
            ..Default::default()
        });
        let s = mail_inbox::new();
        visible(&s, true);
        h.pump(2);
        let doc = draw(&s);
        assert!(find(&doc, "Second account").is_none());
        assert_eq!(h.stub().list_calls, 1);
        assert_eq!(find(&doc, "No synced messages match these filters.").is_some(), i == 1);
        let more = "No readable messages on the loaded pages. Load older messages to keep looking.";
        assert_eq!(find(&doc, more).is_some(), i == 0);
        assert_eq!(find(&doc, "Load older messages").is_some(), i == 0);
        if i == 0 {
            click(&s, "Load older messages");
            h.pump(1);
            let doc = draw(&s);
            assert!(h.stub().last_list.contains("cursor=older%2F%2B%3D"));
            assert!(find(&doc, "Older").is_some());
            assert!(find(&doc, "Load older messages").is_none());
            assert!(find(&doc, more).is_none());
        }
        s.destroy();
    }
}

#[test]
fn account_backoff() {
    let h = setup(accounts_stub());
    let s = mail_inbox::new();
    visible(&s, true);
    h.pump(2);
    h.stub().account_status = 503;
    for i in 1..=2 {
        expire_cooldown();
        timer(&s);
        h.pump(1);
        assert_eq!(with_store(|s| s.mail_failures), i);
    }
    h.stub().account_status = 0;
    expire_cooldown();
    let until = with_store(|s| s.mail_retry_until);
    timer(&s);
    h.pump(1);
    assert_eq!(h.stub().list_calls, 1);
    assert_eq!(with_store(|s| s.mail_failures), 0);
    assert_eq!(with_store(|s| s.mail_retry_until), until);
    h.stub().account_status = 503;
    timer(&s);
    h.pump(1);
    assert_eq!(with_store(|s| s.mail_failures), 1);
    let until = with_store(|s| s.mail_retry_until);
    assert!(until > tick());
    assert!(until <= tick() + 10000);
    s.destroy();
}

#[test]
fn first_page_backoff() {
    let h = setup(Stub { accounts: ACCOUNTS.into(), list_status: 503, ..Default::default() });
    let s = mail_inbox::new();
    let delays = [10000u64, 20000, 40000, 60000, 60000];
    for (i, delay) in delays.iter().enumerate() {
        // Expire the cooldown without waiting; each retry first reads accounts successfully.
        expire_cooldown();
        let before = tick();
        if i == 0 {
            visible(&s, true);
        } else {
            timer(&s);
        }
        h.pump(2);
        assert_eq!(h.stub().list_calls, i + 1);
        assert_eq!(h.stub().calls, 2 * (i + 1));
        assert_eq!(with_store(|s| s.mail_failures), if i < 4 { i as i32 + 1 } else { 4 });
        let until = with_store(|s| s.mail_retry_until);
        assert!(until >= before + delay);
        assert!(until <= tick() + delay);
        timer(&s);
        assert_eq!(h.stub().calls, 2 * (i + 1));
    }
    h.stub().list_status = 0;
    expire_cooldown();
    let until = with_store(|s| s.mail_retry_until);
    timer(&s);
    h.pump(2);
    let doc = draw(&s);
    assert!(find(&doc, "First account").is_some());
    assert_eq!(h.stub().list_calls, 6);
    assert_eq!(with_store(|s| s.mail_failures), 0);
    assert_eq!(with_store(|s| s.mail_retry_until), until);
    s.destroy();
}

#[test]
fn body_backoff() {
    let h = setup(accounts_stub());
    let s = mail_inbox::new();
    visible(&s, true);
    h.pump(2);
    h.stub().body_status = 503;
    select(&s, "First account");
    h.pump(1);
    assert_eq!(with_store(|s| s.mail_failures), 1);
    expire_cooldown();
    click(&s, "Retry message");
    h.pump(1);
    assert_eq!(with_store(|s| s.mail_failures), 2);
    h.stub().body_status = 0;
    expire_cooldown();
    let until = with_store(|s| s.mail_retry_until);
    click(&s, "Retry message");
    h.pump(1);
    let doc = draw(&s);
    assert!(find(&doc, "First body").is_some());
    assert_eq!(h.stub().list_calls, 1);
    assert_eq!(h.stub().calls, 5);
    assert_eq!(with_store(|s| s.mail_failures), 0);
    assert_eq!(with_store(|s| s.mail_retry_until), until);
    h.stub().body_status = 503;
    select(&s, "Second account");
    h.pump(1);
    assert_eq!(with_store(|s| s.mail_failures), 1);
    let until = with_store(|s| s.mail_retry_until);
    assert!(until > tick());
    assert!(until <= tick() + 10000);
    s.destroy();
}

#[test]
fn stale_body() {
    let h = setup(Stub { accounts: ACCOUNTS.into(), block_body: true, ..Default::default() });
    let s = mail_inbox::new();
    visible(&s, true);
    h.pump(2);
    select(&s, "Second account");
    assert!(h.entered.wait(10000));
    select(&s, "First account");
    h.pump(1);
    h.resume.set();
    h.pump(1);
    let doc = draw(&s);
    assert!(find(&doc, "First body").is_some());
    assert!(find(&doc, SECOND_BODY).is_none());
    // A route disappearing at the account status refresh also clears private content.
    h.stub().account_status = 404;
    timer(&s);
    h.pump(1);
    let doc = draw(&s);
    assert!(find(&doc, "First body").is_none());
    assert!(find(&doc, "First account").is_none());
    h.stub().account_status = 0;
    click(&s, "Retry account status");
    h.pump(2);
    assert!(find(&draw(&s), "First account").is_some());
    h.stub().body_status = 403;
    select(&s, "First account");
    h.pump(1);
    let doc = draw(&s);
    assert!(find(&doc, "First account").is_none());
    assert!(find(&doc, "First body").is_none());
    s.destroy();
}

#[test]
fn list_failures() {
    let h = setup(Stub { accounts: ACCOUNTS.into(), list_status: 404, ..Default::default() });
    let s = mail_inbox::new();
    visible(&s, true);
    h.pump(2);
    let doc = draw(&s);
    assert!(find(&doc, "Retry account status").is_some());
    assert!(find(&doc, "First account").is_none());
    h.stub().list_status = 0;
    click(&s, "Retry account status");
    h.pump(2);
    assert!(find(&draw(&s), "First account").is_some());
    {
        let mut st = h.stub();
        st.list_status = 503;
        st.retry_after = 90.0;
    }
    refresh(&s);
    h.pump(2);
    let doc = draw(&s);
    assert!(find(&doc, "Mail is unavailable on the server. Retry after the cooldown.").is_some());
    let i = find(&doc, "Retry list").expect("Retry list");
    assert_eq!(doc.items[i].action, 0);
    assert!(find(&doc, "private provider error").is_none());
    s.destroy();
}

#[test]
fn permissions() {
    let h = setup(accounts_stub());
    for (i, permission) in ["read", "manage", "unknown", "admin"].iter().enumerate() {
        h.f.set_permission(permission);
        assert_eq!(mail_inbox_offered(), i == 3);
    }
    let r = Request { tag: 4, operation: "mail_messages".into(), ..Default::default() };
    let client = Some(&h.f.client);
    assert!(mail_inbox_result_current(true, 4, &r, client));
    assert!(!mail_inbox_result_current(true, 5, &r, client));
    assert!(!mail_inbox_result_current(false, 4, &r, client));
    // The C's `r.cancelled` case is meaningless here: cancelled requests are never delivered in Rust.
    with_store(|s| s.client = None);
    assert!(!mail_inbox_result_current(true, 4, &r, client));
    with_store(|s| s.client = Some(h.f.client.clone()));
    with_store(|s| s.routes = routes(0));
    assert!(!mail_inbox_offered());
    with_store(|s| s.routes = routes(1));
    assert!(!mail_inbox_offered());
    with_store(|s| s.routes = routes(2));
    assert!(mail_inbox_offered());
    assert!(!store::supports("mail_message"));
    with_store(|s| s.routes = routes(3));
    let s = mail_inbox::new();
    visible(&s, true);
    h.pump(2);
    h.f.set_permission("manage");
    assert!(find(&draw(&s), "First account").is_none());
    s.destroy();
}

#[test]
fn people_and_notifications() {
    let page = r#"{"messages":[{"accountId":7,"id":"p","subject":"From a person","receivedAt":300,"from":{"name":"Ada","address":"ada@example.com"}},{"accountId":7,"id":"n","subject":"From a bot","receivedAt":200,"from":{"name":"Bot","address":"noreply@example.com"}},{"accountId":7,"id":"c","subject":"From a list","receivedAt":100,"from":{"name":"News","address":"news@example.com"},"labels":["CATEGORY_PROMOTIONS"]},{"accountId":7,"id":"e","subject":"No sender","receivedAt":50}],"nextCursor":null}"#;
    let h = setup(Stub { accounts: ACCOUNTS.into(), page: Some(page.into()), ..Default::default() });
    let s = mail_inbox::new();
    visible(&s, true);
    h.pump(2);
    let doc = draw(&s);
    assert!(find(&doc, "From a person").is_some());
    assert!(find(&doc, "No sender").is_some());
    assert!(find(&doc, "From a bot").is_none());
    assert!(find(&doc, "From a list").is_none());
    click(&s, "Notifications");
    let doc = draw(&s);
    assert!(find(&doc, "From a person").is_none());
    assert!(find(&doc, "No sender").is_none());
    assert!(find(&doc, "From a bot").is_some());
    assert!(find(&doc, "From a list").is_some());
    refresh(&s);
    h.pump(2);
    let doc = draw(&s);
    assert!(find(&doc, "From a bot").is_some());
    assert!(find(&doc, "From a person").is_none());
    click(&s, "All");
    let doc = draw(&s);
    assert!(find(&doc, "From a person").is_some());
    assert!(find(&doc, "From a bot").is_some());
    assert!(find(&doc, "From a list").is_some());
    click(&s, "People");
    let doc = draw(&s);
    assert!(find(&doc, "From a bot").is_none());
    assert!(find(&doc, "From a person").is_some());
    s.destroy();
}

#[test]
fn thread_grouping() {
    let page = r#"{"messages":[{"accountId":7,"id":"a","threadId":"t1","subject":"Thread head","receivedAt":300,"sender":"Ada <ada@example.com>"},{"accountId":7,"id":"b","threadId":"t1","subject":"Thread reply","receivedAt":200,"sender":"Bea <bea@example.com>"},{"accountId":8,"id":"c","threadId":"t1","subject":"Other mailbox","receivedAt":100,"sender":"Cy <cy@example.com>"}],"nextCursor":null}"#;
    let h = setup(Stub { accounts: ACCOUNTS.into(), page: Some(page.into()), ..Default::default() });
    let s = mail_inbox::new();
    visible(&s, true);
    h.pump(2);
    let doc = draw(&s);
    assert!(find(&doc, "Thread head").is_some());
    assert!(find(&doc, "Thread reply").is_none());
    assert!(find(&doc, "Other mailbox").is_some());
    assert!(find(&doc, "2 in thread").is_some());
    refresh(&s);
    h.pump(2);
    let doc = draw(&s);
    assert!(find(&doc, "Thread reply").is_none());
    assert!(find(&doc, "2 in thread").is_some());
    click(&s, "Grouping");
    click(&s, "Separate messages");
    let doc = draw(&s);
    assert!(find(&doc, "Thread head").is_some());
    assert!(find(&doc, "Thread reply").is_some());
    assert!(find(&doc, "Other mailbox").is_some());
    assert!(find(&doc, "2 in thread").is_none());
    click(&s, "Reset filters");
    h.pump(2);
    let doc = draw(&s);
    assert!(find(&doc, "Thread reply").is_none());
    assert!(find(&doc, "2 in thread").is_some());
    s.destroy();
}

// MARK: - Attached to a pane

/// A pane in its own parent window (C `mail_parent`, `mail_pane`).
fn attach(h: &mut Harness, s: &ScreenRef, width: i32, height: i32) -> Pane {
    let pane = h.f.mount(s);
    place_pane(h, &pane, width, height);
    pane.set_root(Some(s.clone()));
    pane
}

fn place_pane(h: &Harness, pane: &Pane, width: i32, height: i32) {
    if let Some(parent) = h.f.parent {
        // SAFETY: the fixture's own window.
        unsafe {
            let _ = MoveWindow(parent, 0, 0, width + 40, height + 40, true);
        }
    }
    pane.set_bounds(&RECT { left: 0, top: 0, right: width, bottom: height });
}

fn paint_pane(h: &Harness, pane: &Pane) {
    // SAFETY: windows the fixture created.
    unsafe {
        if let Some(parent) = h.f.parent {
            let _ = ShowWindow(parent, SW_SHOWNA);
        }
        let _ = ShowWindow(pane.hwnd(), SW_SHOWNA);
        let _ = RedrawWindow(Some(pane.hwnd()), None, None, RDW_INVALIDATE | RDW_UPDATENOW);
    }
}

fn layout_attached(s: &ScreenRef, pane: &Pane) -> Doc {
    let view = pane.content_rect();
    let mut doc = draw_width(s, pane.content_width());
    doc.set_view(pane.scroll_y(), view.bottom - view.top);
    doc
}

fn fully_in_view(doc: &Doc, text: &str, scroll: i32, view_h: i32) -> bool {
    let Some(i) = find(doc, text) else {
        println!("  missing {text}");
        return false;
    };
    let (top, bottom) = (doc.items[i].rc.top, doc.items[i].rc.bottom);
    if top < scroll || bottom > scroll + view_h {
        println!("  {text} top={top} bottom={bottom} scroll={scroll} view={view_h}");
        return false;
    }
    true
}

fn in_reader_window(doc: &Doc, text: &str) -> bool {
    let Some(i) = find(doc, text) else { return false };
    let (first, last) = doc.sticky_range();
    if i < first || i >= last {
        return false;
    }
    let (rc, view) = (doc.items[i].rc, doc.sticky_view());
    rc.top >= view.top && rc.bottom <= view.bottom
}

/// A dirty pane's scroll-to-bottom stores a pending offset until the next pane layout. Menu rows have to track it.
fn check_menu_row(s: &ScreenRef, pane: &Pane, chip: &str, row: &str) {
    click(s, chip);
    let mut doc = draw(s);
    let i = find(&doc, row).expect(row);
    let (scroll, height) = (pane.scroll_y(), doc.height());
    let top = doc.items[i].rc.top;
    assert!(top >= scroll, "menu {row} top={top} scroll={scroll}");
    assert!(top < scroll + 2000);
    assert!(height < 100000);
    doc.set_view(scroll, 400);
    assert_eq!(doc.items[i].rc.top, top);
    let rc = doc.items[i].rc;
    assert_eq!(doc.hit(rc.left + 2, rc.top + 2), Some(i));
}

#[test]
fn menus_follow_scroll() {
    let mut h = setup(accounts_stub());
    let s = mail_inbox::new();
    let pane = attach(&mut h, &s, 360, 160);
    h.pump(2);
    pane.scroll_to_bottom();
    assert!(pane.scroll_y() > 100000);
    check_menu_row(&s, &pane, "Mailbox", "All mailboxes");
    check_menu_row(&s, &pane, "Folder", "Inbox");
    check_menu_row(&s, &pane, "Grouping", "Group threads and duplicates");
    pane.scroll_to(0);
    let doc = draw(&s);
    assert!(find(&doc, "All mailboxes").is_none());
    assert!(find(&doc, "Inbox").is_none());
    assert!(find(&doc, "Group threads and duplicates").is_none());
    pane.set_root(None);
}

#[test]
fn focus_reveal_skips_open_row() {
    let page = r#"{"messages":[{"accountId":7,"id":"a","subject":"Alpha","receivedAt":300,"sender":"Ada <ada@example.com>"},{"accountId":7,"id":"b","subject":"Beta","receivedAt":200,"sender":"Bea <bea@example.com>"},{"accountId":7,"id":"same/+=","subject":"Gamma","receivedAt":100,"sender":"Cy <cy@example.com>"}],"nextCursor":null}"#;
    let mut h = setup(Stub { accounts: ACCOUNTS.into(), page: Some(page.into()), ..Default::default() });
    let s = mail_inbox::new();
    let pane = attach(&mut h, &s, 360, 160);
    h.pump(2);
    select(&s, "Gamma");
    h.pump(1);
    paint_pane(&h, &pane);
    let gamma = pane.scroll_y();
    assert!(key(&s, b'K'));
    paint_pane(&h, &pane);
    let beta = pane.scroll_y();
    assert!(key(&s, b'K'));
    paint_pane(&h, &pane);
    let alpha = pane.scroll_y();
    assert!(gamma > 0 && beta < gamma && alpha <= beta && alpha < gamma, "focus reveal scroll gamma={gamma} beta={beta} alpha={alpha}");
    let doc = draw(&s);
    assert!(find(&doc, "First body").is_some());
    let ai = find(&doc, "Alpha").expect("Alpha");
    let gi = find(&doc, "Gamma").expect("Gamma");
    assert!(ai > 0 && gi > 0);
    assert_eq!(doc.items[ai - 1].border, theme().accent_dim);
    assert_eq!(doc.items[gi - 1].border, theme().line_strong);
    pane.set_root(None);
}

#[test]
fn day_header_skips_hidden() {
    // Newest first, one day, people and notifications interleaved. People must count Ada and Bea, not stop at
    // noreply.
    let page = r#"{"messages":[{"accountId":7,"id":"ada","subject":"Ada note","receivedAt":4000,"from":{"name":"Ada","address":"ada@example.com"}},{"accountId":7,"id":"bot","subject":"Bot note","receivedAt":3000,"from":{"name":"Bot","address":"noreply@example.com"}},{"accountId":7,"id":"bea","subject":"Bea note","receivedAt":2000,"from":{"name":"Bea","address":"bea@example.com"}},{"accountId":7,"id":"alert","subject":"Alert note","receivedAt":1000,"from":{"name":"Alerts","address":"notify@example.com"}}],"nextCursor":null}"#;
    let h = setup(Stub { accounts: ACCOUNTS.into(), page: Some(page.into()), ..Default::default() });
    let s = mail_inbox::new();
    visible(&s, true);
    h.pump(2);
    let doc = draw(&s);
    assert!(find(&doc, "Ada note").is_some());
    assert!(find(&doc, "Bea note").is_some());
    assert!(find(&doc, "Bot note").is_none());
    assert!(find(&doc, "Alert note").is_none());
    assert!(find(&doc, "2 conversations, 2 messages").is_some());
    assert!(find(&doc, "1 conversation, 1 message").is_none());
    click(&s, "Notifications");
    let doc = draw(&s);
    assert!(find(&doc, "Bot note").is_some());
    assert!(find(&doc, "Alert note").is_some());
    assert!(find(&doc, "Ada note").is_none());
    assert!(find(&doc, "2 conversations, 2 messages").is_some());
    assert!(find(&doc, "1 conversation, 1 message").is_none());
    click(&s, "All");
    assert!(find(&draw(&s), "4 conversations, 4 messages").is_some());
    s.destroy();
}

fn chip_inside(doc: &Doc, text: &str, width: i32) -> Option<i32> {
    let Some(i) = find(doc, text) else {
        println!("  missing chip {text}");
        return None;
    };
    let rc = doc.items[i].rc;
    if rc.left < 0 || rc.right > width || rc.right <= rc.left {
        println!("  chip {text} left={} right={} width={width}", rc.left, rc.right);
        return None;
    }
    if doc.items[i].action == 0 {
        return None;
    }
    Some(rc.top)
}

#[test]
fn filter_chips_fit_narrow_pane() {
    let h = setup(accounts_stub());
    let s = mail_inbox::new();
    visible(&s, true);
    h.pump(2);
    // 384 is the mail content width of the minimum window. The filter run is wider than that, so it has to wrap.
    let width = 384;
    let doc = draw_width(&s, width);
    let (mut top0, mut wrapped) = (0, false);
    for (i, chip) in ["Unread only", "Starred", "Folder", "Grouping", "Reset filters"].iter().enumerate() {
        let top = chip_inside(&doc, chip, width).expect(chip);
        if i == 0 {
            top0 = top;
        } else if top != top0 {
            wrapped = true;
        }
    }
    assert!(wrapped);
    let mailbox = find(&doc, "Mailbox").expect("Mailbox");
    let search = find(&doc, "Search").expect("Search");
    assert!(doc.items[mailbox].rc.right <= width);
    assert!(doc.items[search].rc.right <= width);
    assert!(doc.items[search].rc.top >= doc.items[mailbox].rc.bottom);
    s.destroy();
}

fn many_rows() -> String {
    let rows: Vec<String> = (0..24)
        .map(|i| {
            // The body stub answers with id same/+=. Row 23 is the one the wide case opens.
            let id = if i == 23 { "same/+=".to_string() } else { format!("m{i}") };
            format!(
                r#"{{"accountId":7,"id":"{id}","subject":"Row {i}","snippet":"snippet","receivedAt":{},"from":{{"name":"Ada","address":"ada@example.com"}},"isRead":true}}"#,
                24000 - i * 100
            )
        })
        .collect();
    format!(r#"{{"messages":[{}],"nextCursor":null}}"#, rows.join(","))
}

#[test]
fn reader_stays_visible() {
    let mut h = setup(Stub { accounts: ACCOUNTS.into(), page: Some(many_rows()), ..Default::default() });
    let s = mail_inbox::new();
    // Wide: the reader sits beside the list. Opening the last row used to scroll that short reader away.
    let pane = attach(&mut h, &s, 1280, 900);
    h.pump(2);
    select(&s, "Row 23");
    h.pump(1);
    paint_pane(&h, &pane);
    let scroll = pane.scroll_y();
    let view = pane.content_rect();
    let view_h = view.bottom - view.top;
    let doc = layout_attached(&s, &pane);
    assert!(scroll > 0, "wide reader scroll={scroll} view={view_h}");
    assert!(fully_in_view(&doc, "Close message", scroll, view_h));
    assert!(fully_in_view(&doc, "First body", scroll, view_h));
    assert!(fully_in_view(&doc, "Reply at provider", scroll, view_h));
    assert!(key(&s, b'K'));
    paint_pane(&h, &pane);
    let scroll = pane.scroll_y();
    let doc = layout_attached(&s, &pane);
    assert!(fully_in_view(&doc, "Close message", scroll, view_h));
    assert!(fully_in_view(&doc, "First body", scroll, view_h));
    assert!(fully_in_view(&doc, "Reply at provider", scroll, view_h));
    // Narrow: the reader follows the list. Opening the first row has to scroll to the reader, not leave it below.
    place_pane(&h, &pane, 480, 640);
    select(&s, "Row 0");
    h.pump(1);
    paint_pane(&h, &pane);
    let scroll = pane.scroll_y();
    let view = pane.content_rect();
    let view_h = view.bottom - view.top;
    let doc = layout_attached(&s, &pane);
    let row0 = find(&doc, "Row 0").expect("Row 0");
    assert!(doc.items[row0].rc.top < scroll, "stacked reader row={} scroll={scroll}", doc.items[row0].rc.top);
    assert!(fully_in_view(&doc, "Close message", scroll, view_h));
    pane.set_root(None);
}

/// The grouping menu's check flags (C `menu_on`).
fn menu_on(doc: &Doc, text: &str) -> Option<bool> {
    let i = find(doc, text)?;
    doc.items[i].data.as_ref()?.downcast_ref::<MenuRow>().map(|d| d.on)
}

#[test]
fn grouping_checks_follow_group() {
    let page = r#"{"messages":[{"accountId":7,"id":"a","threadId":"t1","subject":"Thread head","receivedAt":300,"from":{"name":"Ada","address":"ada@example.com"}},{"accountId":7,"id":"b","threadId":"t1","subject":"Thread reply","receivedAt":200,"from":{"name":"Bea","address":"bea@example.com"}}],"nextCursor":null}"#;
    let h = setup(Stub { accounts: ACCOUNTS.into(), page: Some(page.into()), ..Default::default() });
    let s = mail_inbox::new();
    visible(&s, true);
    h.pump(2);
    // The id stays set while grouping changes.
    mail_inbox_set_thread_filter(&s, "t1");
    click(&s, "Grouping");
    let doc = draw(&s);
    assert_eq!(menu_on(&doc, "Group threads and duplicates"), Some(true));
    assert_eq!(menu_on(&doc, "Separate messages"), Some(false));
    assert_eq!(menu_on(&doc, "Exact thread..."), Some(true));
    assert!(find(&doc, "2 in thread").is_some());
    click(&s, "Separate messages");
    let doc = draw(&s);
    assert!(find(&doc, "Thread head").is_some());
    assert!(find(&doc, "Thread reply").is_some());
    assert!(find(&doc, "2 in thread").is_none());
    click(&s, "Grouping");
    let doc = draw(&s);
    assert_eq!(menu_on(&doc, "Group threads and duplicates"), Some(false));
    assert_eq!(menu_on(&doc, "Separate messages"), Some(true));
    assert_eq!(menu_on(&doc, "Exact thread..."), Some(true));
    s.destroy();
}

#[test]
fn far_received_at_lays_out() {
    // 1e14 ms is past year 3000, which the C runtime's localtime rejects, and still fits the relative-age year cast.
    let page = r#"{"messages":[{"accountId":7,"id":"far","subject":"Far future","receivedAt":1e14,"isRead":true,"from":{"name":"Ada","address":"ada@example.com"}}],"nextCursor":null}"#;
    let h = setup(Stub { accounts: ACCOUNTS.into(), page: Some(page.into()), ..Default::default() });
    let s = mail_inbox::new();
    visible(&s, true);
    h.pump(2);
    let doc = draw(&s);
    assert!(find(&doc, "Far future").is_some());
    // The C compared with its own localtime(); the port's day key keeps that runtime's year-3000 limit.
    assert!(find(&doc, "UNDATED").is_some());
    s.destroy();
}

fn thread_page() -> String {
    let mut rows = vec![
        r#"{"accountId":7,"id":"same/+=","threadId":"t1","subject":"Newest note","snippet":"Newest snippet","receivedAt":20000,"isRead":true,"from":{"name":"Ada","address":"ada@example.com"}}"#.to_string(),
    ];
    for i in 1..=12 {
        let snip = if i == 12 { "Oldest preview" } else { "Older preview" };
        rows.push(format!(
            r#"{{"accountId":7,"id":"m{i}","threadId":"t1","subject":"Older {i}","snippet":"{snip}","receivedAt":{},"isRead":true,"from":{{"name":"Bea","address":"bea@example.com"}}}}"#,
            20000 - i * 100
        ));
    }
    format!(r#"{{"messages":[{}],"nextCursor":null}}"#, rows.join(","))
}

#[test]
fn opened_thread_shows_selected() {
    let mut h = setup(Stub { accounts: ACCOUNTS.into(), page: Some(thread_page()), ..Default::default() });
    let s = mail_inbox::new();
    // Wide: the reader scrolls on its own. Paint the loading card before the body, which used to consume the reveal.
    let pane = attach(&mut h, &s, 1280, 900);
    h.pump(2);
    select(&s, "Newest note");
    paint_pane(&h, &pane);
    h.pump(1);
    paint_pane(&h, &pane);
    pane.with_doc(|live| {
        let (body, oldest) = (find(live, "First body"), find(live, "Oldest preview"));
        let (body_in, oldest_in) = (in_reader_window(live, "First body"), in_reader_window(live, "Oldest preview"));
        assert!(live.sticky_scroll() > 0, "wide thread scroll={} body_in={body_in} oldest_in={oldest_in}", live.sticky_scroll());
        assert!(body.is_some() && oldest.is_some());
        assert!(body_in);
        assert!(!oldest_in);
    });
    // Narrow: the page scrolls to the selected block, not the card top.
    place_pane(&h, &pane, 480, 640);
    select(&s, "Newest note");
    paint_pane(&h, &pane);
    h.pump(1);
    paint_pane(&h, &pane);
    let scroll = pane.scroll_y();
    let view = pane.content_rect();
    let view_h = view.bottom - view.top;
    let doc = layout_attached(&s, &pane);
    let oldest = find(&doc, "Oldest preview").expect("Oldest preview");
    assert!(doc.items[oldest].rc.top < scroll, "stacked thread oldest={} scroll={scroll}", doc.items[oldest].rc.top);
    assert!(fully_in_view(&doc, "First body", scroll, view_h));
    pane.set_root(None);
}

fn open_page() -> (String, String) {
    let page = r#"{"messages":[{"accountId":7,"id":"same/+=","threadId":"t-open","subject":"Opened note","snippet":"Opened snippet","receivedAt":90000,"isRead":true,"from":{"name":"Ada","address":"ada@example.com"}}],"nextCursor":"older/page"}"#.to_string();
    let mut rows = Vec::new();
    for i in 1..=12 {
        let snip = if i == 12 { "Oldest preview" } else { "Older preview" };
        rows.push(format!(
            r#"{{"accountId":7,"id":"old{i}","threadId":"t-open","subject":"Older {i}","snippet":"{snip}","receivedAt":{},"isRead":true,"from":{{"name":"Bea","address":"bea@example.com"}}}}"#,
            90000 - i * 100
        ));
    }
    for i in 0..8 {
        rows.push(format!(
            r#"{{"accountId":7,"id":"x{i}","threadId":"tx{i}","subject":"Extra {i}","snippet":"extra","receivedAt":{},"isRead":true,"from":{{"name":"Cy","address":"cy@example.com"}}}}"#,
            1000 - i
        ));
    }
    (page, format!(r#"{{"messages":[{}],"nextCursor":null}}"#, rows.join(",")))
}

/// Wheels the pane over a content point, as the mouse would (C `doc_sticky_wheel` on the pane's doc).
fn wheel_at(pane: &Pane, content_x: i32, content_y: i32, delta: i32) {
    let view = pane.content_rect();
    let mut client = RECT::default();
    // SAFETY: plain window queries and a message to the pane's own window.
    unsafe {
        let _ = GetClientRect(pane.hwnd(), &mut client);
        let margin = (client.right - client.left - pane.content_width()) / 2;
        let mut pt = POINT { x: content_x + margin - pane.scroll_x(), y: content_y - pane.scroll_y() + view.top };
        let _ = ClientToScreen(pane.hwnd(), &mut pt);
        let lp = ((pt.y as u16 as u32) << 16) | pt.x as u16 as u32;
        let wp = (delta as u16 as usize) << 16;
        SendMessageW(pane.hwnd(), WM_MOUSEWHEEL, Some(WPARAM(wp)), Some(LPARAM(lp as isize)));
    }
}

#[test]
fn opened_message_follows_older_mail() {
    let (rows, older) = open_page();
    let mut h = setup(Stub { accounts: ACCOUNTS.into(), page: Some(rows), older: Some(older), ..Default::default() });
    let s = mail_inbox::new();
    // Wide: the only loaded block starts at the top. An older page of the same thread is drawn above it.
    let pane = attach(&mut h, &s, 1280, 900);
    h.pump(2);
    select(&s, "Opened note");
    paint_pane(&h, &pane);
    h.pump(1);
    paint_pane(&h, &pane);
    pane.with_doc(|live| {
        assert!(in_reader_window(live, "First body"));
        assert_eq!(live.sticky_scroll(), 0);
    });
    click(&s, "Load older messages");
    h.pump(1);
    paint_pane(&h, &pane);
    let (parked, view) = pane.with_doc(|live| {
        let parked = live.sticky_scroll();
        let (body_in, oldest_in) = (in_reader_window(live, "First body"), in_reader_window(live, "Oldest preview"));
        assert!(parked > 0 && body_in && !oldest_in, "older wide scroll={parked} body_in={body_in} oldest_in={oldest_in}");
        (parked, live.sticky_view())
    });
    paint_pane(&h, &pane);
    assert_eq!(pane.with_doc(|live| live.sticky_scroll()), parked);
    wheel_at(&pane, (view.left + view.right) / 2, (view.top + view.bottom) / 2, 120);
    let moved = pane.with_doc(|live| live.sticky_scroll());
    assert!(moved < parked, "wheel missed view {view:?} scroll={parked}");
    paint_pane(&h, &pane);
    assert_eq!(pane.with_doc(|live| live.sticky_scroll()), moved);
    // Crossing the stacked width drops the wide scroll. The page goes to the opened block, then wide restores it.
    place_pane(&h, &pane, 480, 640);
    paint_pane(&h, &pane);
    let scroll = pane.scroll_y();
    let view = pane.content_rect();
    let view_h = view.bottom - view.top;
    pane.with_doc(|live| {
        let oldest = find(live, "Oldest preview").expect("Oldest preview");
        assert!(live.items[oldest].rc.top < scroll, "stacked resize oldest={} scroll={scroll}", live.items[oldest].rc.top);
        assert!(fully_in_view(live, "First body", scroll, view_h));
    });
    place_pane(&h, &pane, 1280, 900);
    paint_pane(&h, &pane);
    pane.with_doc(|live| {
        let (body_in, oldest_in) = (in_reader_window(live, "First body"), in_reader_window(live, "Oldest preview"));
        assert!(live.sticky_scroll() > 0 && body_in && !oldest_in, "wide again scroll={} body_in={body_in} oldest_in={oldest_in}", live.sticky_scroll());
    });
    // Stacked from the open: other older rows sit above the reader, and the page scroll grows with the block.
    click(&s, "Reset filters");
    h.pump(2);
    place_pane(&h, &pane, 480, 640);
    select(&s, "Opened note");
    paint_pane(&h, &pane);
    h.pump(1);
    paint_pane(&h, &pane);
    let before = pane.scroll_y();
    let view = pane.content_rect();
    let view_h = view.bottom - view.top;
    pane.with_doc(|live| assert!(fully_in_view(live, "First body", before, view_h)));
    click(&s, "Load older messages");
    h.pump(1);
    paint_pane(&h, &pane);
    let after = pane.scroll_y();
    assert!(after > before, "stacked older before={before} after={after}");
    pane.with_doc(|live| {
        let oldest = find(live, "Oldest preview").expect("Oldest preview");
        assert!(live.items[oldest].rc.top < after);
        assert!(fully_in_view(live, "First body", after, view_h));
    });
    pane.set_root(None);
}
