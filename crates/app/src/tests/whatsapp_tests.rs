use crate::app;
use crate::dialogs::ids::IDC_TITLE;
use crate::doc::Paint;
use crate::screens::{ScreenRef, projects::ACT_WHATSAPP, whatsapp};
use crate::store::{self, with_store};
use crate::testing::{ScreenFixture, action, click, draw, find, modal_answer};
use briareus_core::{Json, models::Route};
use std::sync::Mutex;
use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, IDCANCEL, IDOK, SetDlgItemTextW};
use windows::core::{PCWSTR, w};

const BASE: &str = "https://example.com/api/v1/whatsapp/accounts";
const CHAT: &str = "15551234567%40c.us";
const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAQAAAACCAYAAAB/qH1jAAAAHUlEQVR42mP4z8DwHwwZ/oMBiNXAAAH/Gxoa/gMAECsO9BdRfM8AAAAASUVORK5CYII=";
const SMALL_PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAAC0lEQVR4nGP4DwQACfsD/fteaysAAAAASUVORK5CYII=";

fn routes() -> Vec<Route> {
    [
        ("GET", "", "read"),
        ("GET", "/{id}", "read"),
        ("GET", "/{id}/conversations", "read"),
        ("GET", "/{id}/conversations/{chat}/messages", "read"),
        ("GET", "/{id}/conversations/{chat}/messages/{message}/media", "read"),
        ("GET", "/{id}/qr", "manage"),
        ("POST", "/{id}/start", "manage"),
        ("POST", "/{id}/logout", "manage"),
        ("POST", "/{id}/conversations/{chat}/messages", "manage"),
        ("POST", "/{id}/conversations/{chat}/read", "manage"),
    ].into_iter().map(|(method, path, access)| Route {
        method: method.into(), path: format!("/whatsapp/accounts{path}"), access: access.into(),
    }).collect()
}

fn stub_server(f: &ScreenFixture, status: &'static str) {
    let status = Mutex::new(status);
    f.wrap_transport(move |stub, r| {
        let mut response = stub.round_trip(r)?;
        let path = r.url.strip_prefix(BASE).expect("a WhatsApp API call");
        let mut status = status.lock().unwrap();
        let account = format!(r#"{{"id":"default","status":"{status}","me":{{"id":"me@c.us","name":"Operator"}}}}"#,
            status = *status);
        let body = match (r.method, path) {
            ("GET", "") => format!(r#"{{"configured":true,"accounts":[{account},{{"id":"second","status":"WORKING","me":{{"name":"Second phone"}}}}]}}"#),
            ("GET", "/default") => format!(r#"{{"account":{account}}}"#),
            ("GET", "/second") => r#"{"account":{"id":"second","status":"WORKING","me":{"name":"Second phone"}}}"#.to_owned(),
            ("GET", "/default/qr") if response.body != b"{}" => return Ok(response),
            ("GET", "/default/qr") => format!(r#"{{"mimetype":"image/png","data":"{PNG}"}}"#),
            ("GET", "/default/conversations") if response.body != b"{}" => return Ok(response),
            ("GET", "/default/conversations") => r#"{"conversations":[{"id":"15551234567@c.us","name":"Support","unreadCount":null}],"nextOffset":null}"#.to_owned(),
            ("GET", "/default/conversations?offset=50") => r#"{"conversations":[{"id":"15551234567@c.us","name":"Support"},{"id":"42@g.us","name":"Archived chat"}],"nextOffset":100}"#.to_owned(),
            ("GET", "/default/conversations?offset=103") => r#"{"conversations":[{"id":"43@g.us","name":"Oldest chat"}],"nextOffset":null}"#.to_owned(),
            ("GET", "/second/conversations") => r#"{"conversations":[{"id":"42@g.us","name":"Work group","unreadCount":null}],"nextOffset":null}"#.to_owned(),
            ("GET", "/default/conversations/15551234567%40c.us/messages") if response.body != b"{}" => return Ok(response),
            ("GET", "/default/conversations/15551234567%40c.us/messages") => r#"{"messages":[{"id":"m1","timestamp":100,"text":"Hello from Support","from":"15551234567@c.us","fromMe":false,"hasMedia":true,"media":{"filename":"receipt.pdf","mimetype":"application/pdf"}}],"nextOffset":50}"#.to_owned(),
            ("GET", "/default/conversations/15551234567%40c.us/messages?offset=50") => r#"{"messages":[{"id":"m1","timestamp":100,"text":"Hello from Support"},{"id":"m0","timestamp":50,"text":"Older reply"}],"nextOffset":100}"#.to_owned(),
            ("GET", "/default/conversations/15551234567%40c.us/messages?offset=103") => r#"{"messages":[{"id":"m-1","timestamp":25,"text":"Oldest reply"}]}"#.to_owned(),
            ("GET", "/default/conversations/15551234567%40c.us/messages/m1/media") => {
                response.status = 404;
                r#"{"error":"The attachment expired"}"#.to_owned()
            }
            ("POST", "/default/conversations/15551234567%40c.us/read") => r#"{"ok":true}"#.to_owned(),
            ("POST", "/default/conversations/15551234567%40c.us/messages") => {
                response.status = 201;
                r#"{"message":{"id":"m2","timestamp":200,"text":"Message from the operator","fromMe":true,"hasMedia":false}}"#.to_owned()
            }
            ("POST", "/default/logout") => {
                *status = "STOPPED";
                r#"{"ok":true}"#.to_owned()
            }
            ("POST", "/default/start") => {
                *status = "SCAN_QR_CODE";
                r#"{"account":{"id":"default","status":"SCAN_QR_CODE","me":null}}"#.to_owned()
            }
            _ => panic!("unexpected WhatsApp request: {} {path}", r.method),
        };
        response.body = body.into_bytes();
        Ok(response)
    });
}

fn open(f: &mut ScreenFixture, completions: usize) -> ScreenRef {
    let screen = whatsapp::new();
    f.mount(&screen);
    screen.with(|s, cx| s.visible(cx, true)).unwrap();
    f.pump(completions);
    screen
}

fn button(screen: &ScreenRef, name: &str) -> (i32, isize) {
    let doc = draw(screen);
    let item = &doc.items[find(&doc, name).unwrap_or_else(|| panic!("missing {name}"))];
    assert_ne!(item.action, 0);
    (item.action, item.arg)
}

struct MainWindow;

impl Drop for MainWindow {
    fn drop(&mut self) {
        app::close_test_window();
    }
}

#[test]
fn sidebar_prefers_the_inbox_and_falls_back_to_whatsapp_web() {
    for native in [true, false] {
        let f = ScreenFixture::new(if native { routes() } else { vec![] });
        stub_server(&f, "WORKING");
        crate::theme::theme_init();
        app::open_test_window(1000, 800);
        let _window = MainWindow;
        let sidebar = app::sidebar_pane().unwrap().top().unwrap();
        let doc = draw(&sidebar);
        let entry = doc.items.iter().find(|item| item.action == ACT_WHATSAPP).expect("the WhatsApp sidebar entry");
        action(&sidebar, entry.action, entry.arg);
        let detail = app::detail_pane().unwrap().root().unwrap();
        assert!(detail.has_id(if native { "whatsapp-inbox" } else { "whatsapp" }));
    }
}

#[test]
fn an_unconfigured_server_offers_whatsapp_web() {
    let f = ScreenFixture::new(routes());
    f.state().read_response = Some(r#"{"configured":false,"accounts":[]}"#.into());
    crate::theme::theme_init();
    app::open_test_window(1000, 800);
    let _window = MainWindow;
    let sidebar = app::sidebar_pane().unwrap().top().unwrap();
    action(&sidebar, ACT_WHATSAPP, 0);
    let detail = app::detail_pane().unwrap();
    let inbox = detail.root().unwrap();
    assert!(inbox.has_id("whatsapp-inbox"));
    inbox.with(|s, cx| s.visible(cx, true)).unwrap();
    f.pump(1);
    click(&inbox, "Open WhatsApp Web");
    assert!(detail.root().unwrap().has_id("whatsapp"));
}

#[test]
fn opens_a_chat_renders_its_messages_and_marks_it_read() {
    let mut f = ScreenFixture::new(routes());
    f.set_permission("manage");
    stub_server(&f, "WORKING");
    let screen = open(&mut f, 2);
    assert!(find(&draw(&screen), "Support").is_some());
    click(&screen, "Support");
    f.pump(2);
    let doc = draw(&screen);
    assert!(find(&doc, "Hello from Support").is_some());
    assert!(find(&doc, "Open media").is_some());
    let state = f.state();
    assert_eq!(state.writes, 1);
    assert_eq!(state.method.as_deref(), Some("POST"));
    assert_eq!(state.url.as_deref(), Some(format!("{BASE}/default/conversations/{CHAT}/read").as_str()));
    assert_eq!(state.body, Some(Json::object()));
    drop(state);
    click(&screen, "Open media");
    f.pump(1);
    assert!(draw(&screen).items.iter().any(|item| item.text.as_deref().is_some_and(|text| text.contains("attachment expired"))));
    screen.destroy();
}

#[test]
fn sends_the_composed_text_and_keeps_the_chat_open_if_back_is_pressed() {
    let mut f = ScreenFixture::new(routes());
    f.set_permission("manage");
    stub_server(&f, "WORKING");
    let screen = open(&mut f, 2);
    click(&screen, "Support");
    f.pump(2);
    let (send, arg) = button(&screen, "Write message");
    f.state().block_write = true;
    modal_answer(&screen, send, arg, IDOK.0, Some(Box::new(|| {
        // SAFETY: find the composer on the test's desktop and type in its edit.
        unsafe {
            let dialog = FindWindowW(PCWSTR::null(), w!("WhatsApp message")).expect("the composer");
            SetDlgItemTextW(dialog, IDC_TITLE, w!("Message from the operator")).expect("the message was entered");
        }
    })));
    assert!(f.entered().wait(10000));
    assert!(screen.with(|s, cx| s.back(cx)).unwrap());
    assert!(find(&draw(&screen), "Hello from Support").is_some());
    f.resume().set();
    f.pump(1);
    let state = f.state();
    assert_eq!(state.writes, 2);
    assert_eq!(state.method.as_deref(), Some("POST"));
    assert_eq!(state.url.as_deref(), Some(format!("{BASE}/default/conversations/{CHAT}/messages").as_str()));
    assert_eq!(state.body, Json::parse_str(r#"{"text":"Message from the operator"}"#));
    drop(state);
    assert!(find(&draw(&screen), "Message from the operator").is_some());
    screen.destroy();
}

#[test]
fn logout_requires_confirmation() {
    let mut f = ScreenFixture::new(routes());
    stub_server(&f, "WORKING");
    let screen = open(&mut f, 2);
    let (logout, arg) = button(&screen, "Log out");
    modal_answer(&screen, logout, arg, IDCANCEL.0, None);
    assert_eq!(store::dispatch_wait(1, 100), 0);
    assert_eq!(f.writes(), 0);
    modal_answer(&screen, logout, arg, IDOK.0, Some(Box::new(|| {
        with_store(|s| s.device.permission = "read".into());
    })));
    assert_eq!(store::dispatch_wait(1, 100), 0);
    assert_eq!(f.writes(), 0);
    f.set_permission("manage");
    modal_answer(&screen, logout, arg, IDOK.0, None);
    f.pump(2);
    let state = f.state();
    assert_eq!(state.writes, 1);
    assert_eq!(state.method.as_deref(), Some("POST"));
    assert_eq!(state.url.as_deref(), Some(format!("{BASE}/default/logout").as_str()));
    assert_eq!(state.body, Some(Json::object()));
    drop(state);
    assert!(find(&draw(&screen), "Support").is_none());
    screen.destroy();
}

#[test]
fn read_only_can_read_but_cannot_write_or_pair() {
    // A route's presence cannot confer write access, even if advertised as readable.
    let mut offered = routes();
    for route in offered.iter_mut().filter(|r| r.method == "POST") {
        route.access = "read".into();
    }
    let mut f = ScreenFixture::new(offered.clone());
    f.set_permission("read");
    stub_server(&f, "STOPPED");
    let screen = open(&mut f, 1);
    assert!(find(&draw(&screen), "Start").is_none());
    click(&screen, "Second phone");
    f.pump(2);
    assert!(find(&draw(&screen), "Work group").is_some());
    assert!(find(&draw(&screen), "Log out").is_none());
    screen.destroy();
    drop(f);

    let mut f = ScreenFixture::new(offered);
    f.set_permission("read");
    stub_server(&f, "WORKING");
    let screen = open(&mut f, 2);
    click(&screen, "Support");
    f.pump(1);
    let doc = draw(&screen);
    assert!(find(&doc, "Hello from Support").is_some());
    assert!(find(&doc, "Write message").is_none());
    assert!(find(&doc, "Log out").is_none());
    assert_eq!(store::dispatch_wait(1, 100), 0);
    assert_eq!(f.writes(), 0);
    screen.destroy();
}

#[test]
fn a_manage_token_still_needs_the_write_routes() {
    let mut f = ScreenFixture::new(routes());
    f.set_permission("manage");
    stub_server(&f, "WORKING");
    let screen = open(&mut f, 2);
    with_store(|s| s.routes.retain(|r| r.method != "POST"));
    assert!(find(&draw(&screen), "Log out").is_none());
    click(&screen, "Support");
    f.pump(1);
    assert!(find(&draw(&screen), "Write message").is_none());
    assert_eq!(store::dispatch_wait(1, 100), 0);
    assert_eq!(f.writes(), 0);
    screen.destroy();
}

#[test]
fn starts_an_account_and_loads_and_refreshes_the_pairing_png() {
    let mut f = ScreenFixture::new(routes());
    f.set_permission("manage");
    stub_server(&f, "STOPPED");
    let screen = open(&mut f, 1);
    click(&screen, "Start");
    f.pump(3);
    {
        let state = f.state();
        assert_eq!(state.writes, 1);
        assert_eq!(state.method.as_deref(), Some("POST"));
        assert_eq!(state.url.as_deref(), Some(format!("{BASE}/default/start").as_str()));
        assert_eq!(state.body, Some(Json::object()));
    }
    assert!(draw(&screen).items.iter().any(|item| matches!(item.paint, Paint::Custom(_))));
    let reads = f.reads();
    click(&screen, "Refresh QR code");
    f.pump(1);
    assert_eq!(f.reads(), reads + 1);
    assert!(draw(&screen).items.iter().any(|item| matches!(item.paint, Paint::Custom(_))));
    f.set_permission("read");
    assert!(find(&draw(&screen), "Refresh QR code").is_none());
    assert!(!draw(&screen).items.iter().any(|item| matches!(item.paint, Paint::Custom(_))));
    screen.destroy();
}

#[test]
fn each_pairing_poll_fetches_and_replaces_the_qr_image() {
    let mut f = ScreenFixture::new(routes());
    stub_server(&f, "SCAN_QR_CODE");
    let screen = open(&mut f, 2);
    let qr_width = || {
        let doc = draw(&screen);
        let image = doc.items.iter().find(|item| matches!(item.paint, Paint::Custom(_))).expect("the pairing image");
        image.rc.right - image.rc.left
    };
    let initial = qr_width();
    let reads = f.reads();

    f.state().read_response = Some(format!(r#"{{"mimetype":"image/png","data":"{SMALL_PNG}"}}"#));
    screen.with(|s, cx| s.timer(cx, whatsapp::TIMER_POLL)).unwrap();
    f.pump(2);
    assert_eq!(f.reads(), reads + 2); // Account status and the QR code.
    assert!(qr_width() < initial);

    f.state().read_response = None;
    screen.with(|s, cx| s.timer(cx, whatsapp::TIMER_POLL)).unwrap();
    f.pump(2);
    assert_eq!(f.reads(), reads + 4);
    assert_eq!(qr_width(), initial);
    screen.destroy();
}

#[test]
fn poll_refreshes_the_open_history_by_message_id() {
    let mut f = ScreenFixture::new(routes());
    stub_server(&f, "WORKING");
    let screen = open(&mut f, 2);
    click(&screen, "Support");
    f.pump(2);
    f.state().read_response = Some(r#"{"messages":[
        {"id":"m3","timestamp":200,"text":"New reply"},
        {"id":"m1","timestamp":100,"text":"Edited message"}
    ]}"#.into());
    screen.with(|s, cx| s.timer(cx, whatsapp::TIMER_POLL)).unwrap();
    f.pump(2);
    let doc = draw(&screen);
    assert!(find(&doc, "New reply").is_some());
    assert!(find(&doc, "Edited message").is_some());
    assert!(find(&doc, "Hello from Support").is_none());
    assert!(find(&doc, "Load older messages").is_none());
    assert_eq!(f.writes(), 1);
    screen.destroy();
}

#[test]
fn more_chats_keeps_loaded_pages_and_advances_past_new_ids() {
    let mut f = ScreenFixture::new(routes());
    stub_server(&f, "WORKING");
    f.state().read_response = Some(r#"{"conversations":[{"id":"15551234567@c.us","name":"Support"}],"nextOffset":50}"#.into());
    let screen = open(&mut f, 2);

    click(&screen, "More chats");
    f.pump(1);
    let doc = draw(&screen);
    assert!(find(&doc, "Archived chat").is_some());
    assert_eq!(doc.items.iter().filter(|item| item.text.as_deref() == Some("Support")).count(), 1);

    f.state().read_response = Some(r#"{"conversations":[
        {"id":"101@g.us","name":"New chat"},
        {"id":"102@g.us","name":"New group"},
        {"id":"103@g.us","name":"New thread"},
        {"id":"15551234567@c.us","name":"Updated support"}
    ],"nextOffset":50}"#.into());
    screen.with(|s, cx| s.timer(cx, whatsapp::TIMER_POLL)).unwrap();
    f.pump(2);
    let doc = draw(&screen);
    assert!(find(&doc, "New chat").is_some());
    assert!(find(&doc, "Updated support").is_some());
    assert!(find(&doc, "Support").is_none());
    assert!(find(&doc, "Archived chat").is_some());

    // The same IDs on the next poll leave the offset at 103.
    screen.with(|s, cx| s.timer(cx, whatsapp::TIMER_POLL)).unwrap();
    f.pump(2);
    click(&screen, "More chats");
    f.pump(1);
    let doc = draw(&screen);
    assert!(find(&doc, "Oldest chat").is_some());
    assert!(find(&doc, "More chats").is_none());
    screen.destroy();
}

#[test]
fn older_messages_keep_loaded_history_and_advance_past_new_ids() {
    let mut f = ScreenFixture::new(routes());
    stub_server(&f, "WORKING");
    let screen = open(&mut f, 2);
    click(&screen, "Support");
    f.pump(2);

    click(&screen, "Load older messages");
    f.pump(1);
    let doc = draw(&screen);
    assert!(find(&doc, "Older reply").is_some());
    assert_eq!(doc.items.iter().filter(|item| item.text.as_deref() == Some("Hello from Support")).count(), 1);

    f.state().read_response = Some(r#"{"messages":[
        {"id":"m5","timestamp":202,"text":"New reply"},
        {"id":"m4","timestamp":201,"text":"Another reply"},
        {"id":"m3","timestamp":200,"text":"First new reply"},
        {"id":"m1","timestamp":100,"text":"Hello from Support"}
    ],"nextOffset":50}"#.into());
    screen.with(|s, cx| s.timer(cx, whatsapp::TIMER_POLL)).unwrap();
    f.pump(2);
    let doc = draw(&screen);
    assert!(find(&doc, "New reply").is_some());
    assert!(find(&doc, "Older reply").is_some());

    // The same IDs on the next poll leave the offset at 103.
    screen.with(|s, cx| s.timer(cx, whatsapp::TIMER_POLL)).unwrap();
    f.pump(2);
    click(&screen, "Load older messages");
    f.pump(1);
    let doc = draw(&screen);
    assert!(find(&doc, "Oldest reply").is_some());
    assert!(find(&doc, "Load older messages").is_none());

    screen.with(|s, cx| s.timer(cx, whatsapp::TIMER_POLL)).unwrap();
    f.pump(2);
    let doc = draw(&screen);
    assert!(find(&doc, "Oldest reply").is_some());
    assert!(find(&doc, "Load older messages").is_none());
    screen.destroy();
}
