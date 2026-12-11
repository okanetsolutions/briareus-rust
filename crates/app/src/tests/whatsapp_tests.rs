use crate::app;
use crate::doc::Paint;
use crate::screens::{ScreenRef, projects::ACT_WHATSAPP, whatsapp};
use crate::store::{self, with_store};
use crate::testing::{ScreenFixture, action, click, draw, find, modal_answer};
use briareus_core::{Json, models::Route};
use std::sync::Mutex;
use windows::Win32::UI::WindowsAndMessaging::{IDCANCEL, IDOK};

const BASE: &str = "https://example.com/api/v1/whatsapp/accounts";
const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAQAAAACCAYAAAB/qH1jAAAAHUlEQVR42mP4z8DwHwwZ/oMBiNXAAAH/Gxoa/gMAECsO9BdRfM8AAAAASUVORK5CYII=";
const SMALL_PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAAC0lEQVR4nGP4DwQACfsD/fteaysAAAAASUVORK5CYII=";

fn routes() -> Vec<Route> {
    [
        ("GET", "", "read"),
        ("GET", "/{id}", "read"),
        ("GET", "/{id}/qr", "manage"),
        ("POST", "/{id}/start", "manage"),
        ("POST", "/{id}/logout", "manage"),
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
fn sidebar_prefers_the_phone_link_and_falls_back_to_whatsapp_web() {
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

fn shown(screen: &ScreenRef, text: &str) -> bool {
    draw(screen).items.iter().any(|item| item.text.as_deref().is_some_and(|t| t.contains(text)))
}

#[test]
fn a_linked_phone_shows_its_account_without_reading_chats() {
    let mut f = ScreenFixture::new(routes());
    stub_server(&f, "WORKING");
    let screen = open(&mut f, 1);
    assert!(shown(&screen, "Connected as Operator."));
    assert_eq!(f.reads(), 1);
    assert_eq!(store::dispatch_wait(1, 100), 0);
    click(&screen, "Second phone");
    f.pump(1);
    assert!(shown(&screen, "Connected as Second phone."));
    screen.destroy();
}

#[test]
fn logout_requires_confirmation() {
    let mut f = ScreenFixture::new(routes());
    stub_server(&f, "WORKING");
    let screen = open(&mut f, 1);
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
    assert!(!shown(&screen, "Connected as"));
    assert!(find(&draw(&screen), "No phone is connected.").is_some());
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
    f.pump(1);
    assert!(shown(&screen, "Connected as Second phone."));
    assert!(find(&draw(&screen), "Log out").is_none());
    assert_eq!(store::dispatch_wait(1, 100), 0);
    assert_eq!(f.writes(), 0);
    screen.destroy();
}

#[test]
fn a_manage_token_still_needs_the_write_routes() {
    let mut f = ScreenFixture::new(routes());
    f.set_permission("manage");
    stub_server(&f, "WORKING");
    let screen = open(&mut f, 1);
    with_store(|s| s.routes.retain(|r| r.method != "POST"));
    assert!(find(&draw(&screen), "Log out").is_none());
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
