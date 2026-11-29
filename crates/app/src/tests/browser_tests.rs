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
