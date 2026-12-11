//! Tests of screens::browser (app/screen_browser*.c). The C suite has no app tests of the browser screen (its parsing
//! is core_browser_tests, ported in core); these drive the screen over the fixture's transport.

use crate::screens::ScreenRef;
use crate::screens::browser::{self, internal::*};
use crate::testing::{ScreenFixture, action, click, draw, find, modal_answer};
use briareus_core::browser::BrowserTab;
use briareus_core::json::Json;
use briareus_core::models::{Route, Session};
use windows::Win32::UI::WindowsAndMessaging::{IDCANCEL, IDOK};

const OFF: &str = r#"{"browser":{"on":false,"running":false}}"#;
const ON_DOWN: &str = r#"{"browser":{"on":true,"running":false}}"#;
const RUNNING: &str =
    r#"{"browser":{"on":true,"running":true,"tabs":[{"id":"t1","url":"https://example.org/","title":"Example"}],"active":"t1"}}"#;

fn routes() -> Vec<Route> {
    let r = |m: &str, p: &str, a: &str| Route { method: m.into(), path: p.into(), access: a.into() };
    vec![
        r("GET", "/sessions/{id}/browser", "read"),
        r("POST", "/sessions/{id}/browser", "manage"),
        r("DELETE", "/sessions/{id}/browser", "manage"),
        r("POST", "/sessions/{id}/browser/input", "manage"),
    ]
}

fn session(browser: &str) -> Session {
    let raw = format!(r#"{{"id":"s1","status":"running","title":"Fix the login","browser":{browser}}}"#);
    Session::parse(&Json::parse_str(&raw).expect("the session parses")).expect("a session")
}

/// Mounts the browser of session s1 and shows it, which reads its state.
fn shown(f: &mut ScreenFixture, state: &str, browser: &str) -> ScreenRef {
    f.state().read_response = Some(state.into());
    let s = browser::new(&session(browser));
    f.mount(&s);
    s.with(|s, cx| s.visible(cx, true));
    f.pump(1);
    s
}

#[test]
fn offered_follows_the_browser_route() {
    let f = ScreenFixture::new(Vec::new());
    assert!(!browser::offered());
    drop(f);
    let _f = ScreenFixture::new(routes());
    assert!(browser::offered());
}

#[test]
fn the_screen_is_the_sessions_browser() {
    let _f = ScreenFixture::new(routes());
    let s = browser::new(&session("null"));
    assert_eq!(s.id(), Some("browser:s1"));
    // The session record says whether it is on before the first read does.
    let doc = draw(&s);
    assert!(find(&doc, "Reading the browser\u{2026}").is_some());
    assert!(find(&doc, "Browser").is_some());
    assert!(find(&doc, "Close the browser").is_some());
    assert!(find(&doc, "Open in a separate window").is_some());
}

#[test]
fn an_off_browser_offers_to_start_it() {
    let mut f = ScreenFixture::new(routes());
    let s = shown(&mut f, OFF, "null");
    assert_eq!(f.reads(), 1);
    let doc = draw(&s);
    assert!(find(&doc, "The shared browser is off").is_some());
    assert!(find(&doc, "\u{25B6} Start the browser").is_some());

    f.state().write_response = Some(RUNNING.into());
    click(&s, "\u{25B6} Start the browser");
    assert!(find(&draw(&s), "Starting\u{2026}").is_some());
    f.pump(1);
    assert_eq!(f.writes(), 1);
    assert_eq!(f.state().method.as_deref(), Some("POST"));
    assert!(f.state().url.as_deref().is_some_and(|u| u.ends_with("/sessions/s1/browser")));
    let doc = draw(&s);
    assert!(find(&doc, "The shared browser is off").is_none());
    for tip in ["Back", "Forward", "Reload", "New tab", "More"] {
        assert!(find(&doc, tip).is_some(), "{tip}");
    }
    assert!(find(&doc, "Watching only: this token cannot act in the browser.").is_none());
}

#[test]
fn a_read_only_token_watches_only() {
    let mut f = ScreenFixture::new(routes());
    f.set_permission("read");
    let s = shown(&mut f, RUNNING, r#"{"running":true}"#);
    let doc = draw(&s);
    assert!(find(&doc, "Watching only: this token cannot act in the browser.").is_some());
    assert!(find(&doc, "New tab").is_none());
    // Back is shown greyed out: it has no action.
    let back = find(&doc, "Back").expect("Back");
    assert_eq!(doc.items[back].action, 0);
    action(&s, ACT_RELOAD, 0);
    assert_eq!(f.writes(), 0);
}

#[test]
fn a_read_only_token_cannot_start_it() {
    let mut f = ScreenFixture::new(routes());
    f.set_permission("read");
    let s = shown(&mut f, OFF, "null");
    let doc = draw(&s);
    assert!(find(&doc, "The shared browser is off").is_some());
    assert!(find(&doc, "\u{25B6} Start the browser").is_none());
}

#[test]
fn inputs_go_to_the_session_one_at_a_time() {
    let mut f = ScreenFixture::new(routes());
    let s = shown(&mut f, RUNNING, r#"{"running":true}"#);
    action(&s, ACT_RELOAD, 0);
    action(&s, ACT_BACK, 0);
    f.pump(1);
    assert_eq!(f.state().method.as_deref(), Some("POST"));
    assert!(f.state().url.as_deref().is_some_and(|u| u.ends_with("/sessions/s1/browser/input")));
    assert_eq!(f.state().body.as_ref().and_then(|b| b.get("type").str().map(str::to_string)).as_deref(), Some("reload"));
    // The next one went once the first was answered.
    f.pump(1);
    assert_eq!(f.writes(), 2);
    let body = f.state().body.clone().expect("a body");
    assert_eq!(body.get("type").str(), Some("back"));
    // The session id goes in the path.
    assert!(f.state().url.as_deref().is_some_and(|u| u.contains("/sessions/s1/")));
}

#[test]
fn the_tab_in_view_is_not_asked_for_again() {
    let mut f = ScreenFixture::new(routes());
    let s = shown(&mut f, RUNNING, r#"{"running":true}"#);
    action(&s, ACT_TAB, 0);
    action(&s, ACT_TAB, 5);
    assert_eq!(f.writes(), 0);
    action(&s, ACT_CLOSE_TAB, 0);
    f.pump(1);
    let body = f.state().body.clone().expect("a body");
    assert_eq!(body.get("type").str(), Some("closeTab"));
    assert_eq!(body.get("tab").str(), Some("t1"));
}

#[test]
fn a_browser_that_stopped_under_an_input_is_read_again() {
    let mut f = ScreenFixture::new(routes());
    let s = shown(&mut f, RUNNING, r#"{"running":true}"#);
    f.state().write_status = 409;
    f.state().write_response = Some(r#"{"error":"The browser is not running."}"#.into());
    f.state().read_response = Some(ON_DOWN.into());
    action(&s, ACT_RELOAD, 0);
    // The input's answer, then the state read it asked for.
    f.pump(2);
    assert_eq!(f.reads(), 2);
    let doc = draw(&s);
    assert!(find(&doc, "The browser is switched on but not running").is_some());
    assert!(find(&doc, "Back").is_none());
}

#[test]
fn switching_off_asks_first() {
    let mut f = ScreenFixture::new(routes());
    let s = shown(&mut f, RUNNING, r#"{"running":true}"#);
    modal_answer(&s, ACT_STOP, 0, IDCANCEL.0, None);
    assert_eq!(f.writes(), 0);
    modal_answer(&s, ACT_STOP, 0, IDOK.0, None);
    f.pump(1);
    assert_eq!(f.writes(), 1);
    assert_eq!(f.state().method.as_deref(), Some("DELETE"));
    let doc = draw(&s);
    assert!(find(&doc, "The shared browser is off").is_some());
}

#[test]
fn a_closed_conversation_says_so() {
    let mut f = ScreenFixture::new(routes());
    let s = shown(&mut f, OFF, "null");
    f.state().write_status = 409;
    action(&s, ACT_START, 0);
    f.pump(1);
    let doc = draw(&s);
    assert!(find(&doc, "This conversation is closed. Reopen it, then start the browser.").is_some());
}

#[test]
fn tab_labels() {
    let tab = |url: &str, title: &str| BrowserTab { id: "t".into(), url: url.into(), title: title.into() };
    assert_eq!(tab_label(&tab("https://a.example/", "A page")), "A page");
    assert_eq!(tab_label(&tab("https://a.example/", "")), "https://a.example/");
    assert_eq!(tab_label(&tab("about:blank", "")), "New tab");
    assert_eq!(tab_label(&tab("", "")), "New tab");
}

pub(crate) const SCREENSHOT_PNG: &str =
    "iVBORw0KGgoAAAANSUhEUgAAAAQAAAACCAYAAAB/qH1jAAAAHUlEQVR42mP4z8DwHwwZ/oMBiNXAAAH/Gxoa/gMAECsO9BdRfM8AAAAASUVORK5CYII=";

#[test]
fn a_read_token_can_see_a_screenshot_when_no_stream_is_offered() {
    use briareus_core::api::TransportResponse;
    use briareus_core::browser::base64_decode;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    for (offered, status) in [(false, 200), (true, 200), (true, 409), (true, 201)] {
        let mut routes = routes();
        if offered {
            routes.push(super::attach_tests::route("GET", "/sessions/{id}/browser/screenshot", "read"));
        }
        let mut f = ScreenFixture::new(routes);
        f.set_permission("read");
        let requests = Arc::new(AtomicUsize::new(0));
        let wire = requests.clone();
        f.wrap_transport(move |fixture, req| {
            if req.url.ends_with("/sessions/s1/browser/screenshot") {
                assert_eq!(req.method, "GET");
                assert!(req.body.is_empty());
                let capture = wire.fetch_add(1, Ordering::Relaxed);
                let (content_type, body) = match status {
                    200 => {
                        let png = if capture == 1 {
                            "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAAC0lEQVR4nGP4DwQACfsD/fteaysAAAAASUVORK5CYII="
                        } else {
                            SCREENSHOT_PNG
                        };
                        ("image/png", base64_decode(png.as_bytes()).unwrap())
                    }
                    409 => ("application/json", br#"{"error":"Browser stopped"}"#.to_vec()),
                    _ => ("image/png", b"bad image".to_vec()),
                };
                Ok(TransportResponse { status, content_type: Some(content_type.into()), retry_after: None, body })
            } else {
                fixture.round_trip(req)
            }
        });
        f.state().read_response = Some(RUNNING.into());
        let s = browser::new(&session(r#"{"running":true}"#));
        f.mount(&s);
        s.with(|s, cx| s.visible(cx, true));
        f.pump(1 + usize::from(offered));
        let doc = draw(&s);
        assert_eq!(requests.load(Ordering::Relaxed), usize::from(offered));
        assert_eq!(find(&doc, "Browser screenshot").is_some(), offered && status == 200);
        if offered && status == 200 {
            s.with_as(|browser: &mut BrowserScreen, _| {
                let picture = browser.picture.borrow();
                assert_eq!((picture.pw, picture.ph), (4, 2));
                assert!(picture.pixels.is_some());
                assert_eq!(picture.fw, 0);
            });
        }
        assert_eq!(doc.items.iter().any(|item| item.text.as_deref().is_some_and(|text| text.contains("Browser stopped"))),
            offered && status == 409);
        assert_eq!(find(&doc, "The browser screenshot could not be opened.").is_some(), offered && status == 201);
        if offered && status == 200 {
            s.with(|s, cx| s.refresh(cx));
            f.pump(2);
            assert_eq!(requests.load(Ordering::Relaxed), 2);
            assert_eq!(f.writes(), 0);
            s.with_as(|browser: &mut BrowserScreen, _| {
                let picture = browser.picture.borrow();
                assert_eq!((picture.pw, picture.ph, picture.fw), (1, 1, 0));
            });

            f.state().read_response = Some(RUNNING.replace("t1", "t2"));
            s.with_as(|browser: &mut BrowserScreen, cx| browser.read_state(cx));
            f.pump(2);
            assert_eq!(requests.load(Ordering::Relaxed), 3);
            s.with_as(|browser: &mut BrowserScreen, _| {
                assert_eq!(browser.state.active_tab().unwrap().id, "t2");
                let picture = browser.picture.borrow();
                assert_eq!((picture.pw, picture.ph, picture.fw), (4, 2, 0));
            });
        }
        s.destroy();
    }
}

#[test]
fn starting_a_live_browser_feed_skips_the_screenshot_request() {
    use super::attach_tests::route;
    use crate::testing::Event;
    use briareus_core::api::TransportResponse;
    use std::sync::Arc;

    let mut routes = routes();
    routes.push(route("GET", "/sessions/{id}/browser/stream", "read"));
    routes.push(route("GET", "/sessions/{id}/browser/screenshot", "read"));
    let mut f = ScreenFixture::new(routes);
    f.set_permission("read");
    let opened = Arc::new(Event::default());
    let release = Arc::new(Event::default());
    let entered = opened.clone();
    let finish = release.clone();
    f.wrap_transport(move |fixture, req| {
        if req.url.ends_with("/sessions/s1/browser/stream") {
            entered.set();
            finish.wait(10000);
            Ok(TransportResponse { status: 200, content_type: Some("text/event-stream".into()), ..Default::default() })
        } else {
            fixture.round_trip(req)
        }
    });
    let s = shown(&mut f, RUNNING, "null");
    assert!(opened.wait(5000));
    s.with_as(|browser: &mut BrowserScreen, _| {
        assert!(browser.feed.is_some());
        assert!(browser.req_screenshot.is_none());
    });
    assert_eq!(f.reads(), 1);
    s.destroy();
    release.set();
}

#[test]
fn preview_feedback_requires_each_route_and_manage_permission() {
    use super::attach_tests::route;
    let required = [
        route("GET", "/sessions/{id}/preview", "read"),
        route("GET", "/sessions/{id}/browser/screenshot", "read"),
        route("POST", "/sessions/{id}/preview/feedback", "manage"),
        route("POST", "/uploads", "manage"),
    ];
    for (missing, permission, expected) in [
        (None, "manage", true), (None, "read", false),
        (Some(0), "admin", false), (Some(1), "admin", false), (Some(2), "admin", false), (Some(3), "admin", false),
    ] {
        let mut routes = routes();
        routes.extend(required.iter().enumerate().filter(|(i, _)| Some(*i) != missing).map(|(_, route)| route.clone()));
        let f = ScreenFixture::new(routes);
        f.set_permission(permission);
        let s = browser::new(&session(r#"{"running":true}"#));
        s.with_as(|browser: &mut BrowserScreen, _| {
            browser.state_read = true;
            browser.state.read(Json::parse_str(RUNNING).unwrap().get("browser"));
        });
        assert_eq!(find(&draw(&s), "Preview feedback").is_some(), expected);
        s.destroy();
    }
}
