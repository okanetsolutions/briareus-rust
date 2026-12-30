//! The Run tab (app/project_run*.c) and the browser's access-token rule (app/webview.c). The C suites have no Run tab
//! cases (its parts are covered in core's board and api tests), so these are the port's own: opening reads the
//! profiles and sessions and serves the branch once, profile switching, deleting the run, the log, the toolbar, and
//! the decisions that keep tests from starting a real browser.

use crate::doc::Doc;
use crate::project::run::internal::*;
use crate::project::run::retry::{Due, RETRY_FOR};
use crate::project::run::{ProjectRun, RunAddress, run_browser_bar};
use crate::project::{ProjectTab, TabScreen};
use crate::screens::{Cx, HeaderInfo, ScreenRef};
use crate::store;
use crate::testing::{ScreenFixture, action, draw, find, modal_answer};
use crate::webview::{AccessToken, Navigation, Outcome, WebViewAccess};
use briareus_core::api::TransportResponse;
use briareus_core::json::Json;
use briareus_core::models::Route;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::Win32::UI::WindowsAndMessaging::{IDCANCEL, IDOK};

const BASE: i32 = 1000;

fn route(method: &str, path: &str, access: &str) -> Route {
    Route { method: method.into(), path: path.into(), access: access.into() }
}

fn routes() -> Vec<Route> {
    vec![
        route("GET", "/projects", "read"),
        route("GET", "/sessions", "read"),
        route("GET", "/sessions/{sessionId}", "read"),
        route("POST", "/branches/serve", "manage"),
        route("POST", "/sessions/{sessionId}/serve", "manage"),
        route("DELETE", "/sessions/{sessionId}", "manage"),
    ]
}

fn host() -> ScreenRef {
    TabScreen::new(Some("id"), "Run", |host| ProjectRun::new("o/r", host, BASE, 9, 10))
}

/// Runs `f` on the hosted tab.
fn tab<R>(s: &ScreenRef, f: impl FnOnce(&mut ProjectRun, &Cx) -> R) -> R {
    s.with_as(|h: &mut TabScreen<ProjectRun>, cx| f(&mut h.tab, cx)).expect("the host is not busy")
}

fn contains(doc: &Doc, text: &str) -> bool {
    doc.items.iter().any(|i| i.text.as_deref().is_some_and(|t| t.contains(text)))
}

fn header(s: &ScreenRef) -> HeaderInfo {
    let mut info = HeaderInfo::default();
    s.with(|s, cx| s.header(cx, &mut info)).unwrap();
    info
}

fn json(status: i32, body: &str) -> Result<TransportResponse, Option<String>> {
    Ok(TransportResponse { status, content_type: Some("application/json".into()), retry_after: None, body: body.as_bytes().to_vec() })
}

const PROFILES: &str = r#"{"projects":[{"repo":"o/r","runProfiles":["web","api"]},{"repo":"x/y","runProfiles":["other"]}]}"#;
const URL: &str = "https://8080.preview.example.com/";

/// What the server answers, and the requests it saw as (method, url, body).
struct Server {
    sessions: String,
    serve_status: i32,
    serve: String,
    switch_status: i32,
    switch: String,
    events: String,
    seen: Vec<(String, String, Option<Json>)>,
}

impl Default for Server {
    fn default() -> Self {
        Server {
            sessions: r#"{"sessions":[]}"#.into(),
            serve_status: 200,
            serve: format!(r#"{{"session":{{"id":"s1","startBranch":"main"}},"profile":"web","url":"{URL}"}}"#),
            switch_status: 200,
            switch: format!(r#"{{"session":{{"id":"s1"}},"profile":"api","url":"{URL}"}}"#),
            events: r#"{"events":[]}"#.into(),
            seen: Vec::new(),
        }
    }
}

impl Server {
    fn calls(&self, method: &str, part: &str) -> Vec<&(String, String, Option<Json>)> {
        self.seen.iter().filter(|(m, u, _)| m == method && u.contains(part)).collect()
    }
}

fn serve(f: &ScreenFixture, server: Arc<Mutex<Server>>) {
    f.wrap_transport(move |_, r| {
        let mut s = server.lock().unwrap();
        s.seen.push((r.method.to_string(), r.url.to_string(), Json::parse(r.body)));
        let path = r.url.split('?').next().unwrap_or("");
        match (r.method, path) {
            ("GET", p) if p.ends_with("/projects") => json(200, PROFILES),
            ("GET", p) if p.ends_with("/sessions") => json(200, &s.sessions.clone()),
            ("GET", p) if p.contains("/sessions/") => json(200, &s.events.clone()),
            ("POST", p) if p.ends_with("/branches/serve") => json(s.serve_status, &s.serve.clone()),
            ("POST", p) if p.ends_with("/serve") => json(s.switch_status, &s.switch.clone()),
            ("DELETE", _) => json(200, "{}"),
            _ => json(404, r#"{"error":"Not Found"}"#),
        }
    });
}

/// A tab opened and served: s1 at URL with profile "web".
fn served(f: &ScreenFixture, server: &Arc<Mutex<Server>>) -> ScreenRef {
    serve(f, server.clone());
    let s = host();
    tab(&s, |p, cx| p.open(cx));
    f.pump(2);
    f.pump(1);
    s
}

// MARK: - Opening

#[test]
fn opening_reads_profiles_and_sessions_then_serves_the_branch_once() {
    let f = ScreenFixture::new(routes());
    let server = Arc::new(Mutex::new(Server::default()));
    serve(&f, server.clone());
    let s = host();
    tab(&s, |p, cx| p.open(cx));
    // Until the sessions are read, nothing is served: a Run may already serve the branch.
    assert!(tab(&s, |p, _| p.pending && !p.busy));
    assert!(contains(&draw(&s), "Preparing a workspace on the default branch"));
    f.pump(2);
    assert!(tab(&s, |p, _| p.busy && p.profiles == ["web", "api"]));
    f.pump(1);
    {
        let server = server.lock().unwrap();
        assert_eq!(server.calls("GET", "/projects").len(), 1);
        assert_eq!(server.calls("GET", "/sessions").len(), 1);
        let served = server.calls("POST", "/branches/serve");
        assert_eq!(served.len(), 1);
        assert_eq!(served[0].2.as_ref().unwrap().get("repo").str(), Some("o/r"));
        assert_eq!(server.seen.len(), 3);
    }
    tab(&s, |p, _| {
        assert!(!p.busy);
        assert_eq!(p.url.as_deref(), Some(URL));
        assert_eq!(p.session.as_deref(), Some("s1"));
        assert_eq!(p.profile.as_deref(), Some("web"));
        assert_eq!(p.branch.as_deref(), Some("main"));
    });
    let info = header(&s);
    assert_eq!(info.subtitle, "o/r \u{B7} main");
    assert_eq!(info.buttons[0].label, "web \u{25BE}");
    assert!(info.buttons[1].enabled && info.buttons[1].destructive);
    // The page is up behind the toolbar; with no browser in tests, it says it is starting.
    let doc = draw(&s);
    assert!(find(&doc, "Open in your browser").is_some());
    assert!(contains(&doc, "Starting the browser"));
    // Opening again reads and serves nothing more.
    tab(&s, |p, cx| p.open(cx));
    assert!(tab(&s, |p, _| !store::is_pending(&p.req_run) && !store::is_pending(&p.req_sessions) && !store::is_pending(&p.req_profiles)));
    s.destroy();
}

#[test]
fn a_run_already_serving_the_branch_is_shown_as_it_is() {
    let f = ScreenFixture::new(routes());
    let server = Arc::new(Mutex::new(Server {
        sessions: format!(
            r#"{{"sessions":[{{"id":"pr","repo":"o/r","startedOnPr":4,"serveLinks":[{{"url":"https://pr.example.com/"}}]}},{{"id":"s9","repo":"o/r","preview":true,"branch":"dev","serveLinks":[{{"url":"{URL}"}}]}}]}}"#
        ),
        ..Default::default()
    }));
    serve(&f, server.clone());
    let s = host();
    tab(&s, |p, cx| p.open(cx));
    f.pump(2);
    assert!(server.lock().unwrap().calls("POST", "/serve").is_empty());
    tab(&s, |p, _| {
        assert_eq!(p.session.as_deref(), Some("s9"));
        assert_eq!(p.url.as_deref(), Some(URL));
        assert_eq!(p.branch.as_deref(), Some("dev"));
        assert!(!p.busy && !p.pending);
    });
    s.destroy();
}

#[test]
fn a_failed_serve_says_why_and_tries_again() {
    let f = ScreenFixture::new(routes());
    let server = Arc::new(Mutex::new(Server { serve_status: 500, serve: r#"{"error":"setup failed"}"#.into(), ..Default::default() }));
    let s = served(&f, &server);
    let doc = draw(&s);
    assert!(contains(&doc, "setup failed"));
    assert!(find(&doc, "\u{25B6} Try again").is_some());
    // Opening again does not retry on its own.
    tab(&s, |p, cx| p.open(cx));
    assert_eq!(server.lock().unwrap().calls("POST", "/branches/serve").len(), 1);
    server.lock().unwrap().serve_status = 200;
    server.lock().unwrap().serve = format!(r#"{{"session":{{"id":"s1"}},"url":"{URL}"}}"#);
    crate::testing::click(&s, "\u{25B6} Try again");
    f.pump(1);
    assert_eq!(server.lock().unwrap().calls("POST", "/branches/serve").len(), 2);
    assert!(tab(&s, |p, _| p.url.as_deref() == Some(URL) && p.serve_error.is_none()));
    s.destroy();
}

#[test]
fn an_answer_without_a_safe_address_is_an_error() {
    let f = ScreenFixture::new(routes());
    let server = Arc::new(Mutex::new(Server { serve: r#"{"session":{"id":"s1"},"url":"http://plain.example.com/"}"#.into(), ..Default::default() }));
    let s = served(&f, &server);
    tab(&s, |p, _| {
        assert_eq!(p.url, None);
        assert_eq!(p.session.as_deref(), Some("s1"));
        assert_eq!(p.serve_error.as_deref(), Some("The server did not say where it serves the branch."));
    });
    s.destroy();
}

#[test]
fn the_tab_is_offered_to_managing_tokens_with_serve_branch() {
    let f = ScreenFixture::new(routes());
    assert!(crate::project::run::offered());
    f.set_permission("read");
    assert!(!crate::project::run::offered());
    drop(f);
    let _f = ScreenFixture::new(vec![route("GET", "/projects", "read")]);
    assert!(!crate::project::run::offered());
}

// MARK: - Profiles

#[test]
fn picking_a_profile_serves_the_session_with_it() {
    let f = ScreenFixture::new(routes());
    let server = Arc::new(Mutex::new(Server::default()));
    let s = served(&f, &server);
    // The one shown is no change.
    tab(&s, |p, cx| p.choose_profile(cx, 0));
    assert!(tab(&s, |p, _| !p.busy));
    tab(&s, |p, cx| p.choose_profile(cx, 1));
    tab(&s, |p, _| {
        assert!(p.busy);
        assert_eq!(p.asked.as_deref(), Some("api"));
        assert_eq!(p.log.lines.last().map(String::as_str), Some("\u{25B6} Switching to profile api"));
    });
    assert!(contains(&draw(&s), "Restarting with profile api\u{2026}"));
    assert_eq!(header(&s).buttons[0].label, "api \u{25BE}");
    f.pump(1);
    {
        let server = server.lock().unwrap();
        let switched = server.calls("POST", "/sessions/s1/serve");
        assert_eq!(switched.len(), 1);
        let body = switched[0].2.as_ref().unwrap();
        assert_eq!(body.get("profile").str(), Some("api"));
        assert_eq!(server.calls("POST", "/branches/serve").len(), 1);
    }
    tab(&s, |p, _| {
        assert!(!p.busy);
        assert_eq!(p.profile.as_deref(), Some("api"));
        assert_eq!(p.asked, None);
    });
    s.destroy();
}

#[test]
fn a_profile_picked_while_serving_switches_once_the_session_is_up() {
    let f = ScreenFixture::new(routes());
    let server = Arc::new(Mutex::new(Server::default()));
    serve(&f, server.clone());
    let s = host();
    tab(&s, |p, cx| p.open(cx));
    f.pump(2);
    // serve_branch is out: the pick waits for it.
    tab(&s, |p, cx| p.choose_profile(cx, 1));
    assert!(tab(&s, |p, _| p.busy && p.want.as_deref() == Some("api") && p.asked.is_none()));
    f.pump(1);
    // Served with the default, so it switches to the pick.
    assert!(tab(&s, |p, _| p.busy && p.asked.as_deref() == Some("api")));
    f.pump(1);
    assert_eq!(server.lock().unwrap().calls("POST", "/branches/serve").len(), 1);
    assert_eq!(server.lock().unwrap().calls("POST", "/sessions/s1/serve").len(), 1);
    assert!(tab(&s, |p, _| !p.busy && p.profile.as_deref() == Some("api")));
    s.destroy();
}

#[test]
fn a_refused_switch_keeps_what_was_served_and_a_gone_session_is_forgotten() {
    let f = ScreenFixture::new(routes());
    let server = Arc::new(Mutex::new(Server { switch_status: 409, switch: r#"{"error":"busy"}"#.into(), ..Default::default() }));
    let s = served(&f, &server);
    tab(&s, |p, cx| p.choose_profile(cx, 1));
    f.pump(1);
    tab(&s, |p, _| {
        assert_eq!(p.want.as_deref(), Some("web"));
        assert_eq!(p.url.as_deref(), Some(URL));
        assert!(p.serve_error.as_deref().is_some_and(|e| e.contains("busy")));
    });
    server.lock().unwrap().switch_status = 404;
    server.lock().unwrap().switch = r#"{"error":"Not Found"}"#.into();
    tab(&s, |p, cx| p.choose_profile(cx, 1));
    f.pump(1);
    tab(&s, |p, _| {
        assert_eq!(p.session, None);
        assert_eq!(p.url, None);
        assert!(p.serve_error.is_some());
    });
    assert!(find(&draw(&s), "\u{25B6} Try again").is_some());
    s.destroy();
}

// MARK: - Deleting

#[test]
fn deleting_the_run_forgets_it_after_confirming() {
    let f = ScreenFixture::new(routes());
    let server = Arc::new(Mutex::new(Server::default()));
    let s = served(&f, &server);
    // Cancelled: nothing is deleted.
    modal_answer(&s, BASE + A_DELETE, 0, IDCANCEL.0, None);
    assert!(server.lock().unwrap().calls("DELETE", "").is_empty());
    modal_answer(&s, BASE + A_DELETE, 0, IDOK.0, None);
    assert!(tab(&s, |p, _| p.deleting));
    assert!(!header(&s).buttons[1].enabled);
    f.pump(1);
    let deleted = server.lock().unwrap().calls("DELETE", "/sessions/s1").len();
    assert_eq!(deleted, 1);
    tab(&s, |p, _| {
        assert!(!p.deleting);
        assert_eq!(p.session, None);
        assert_eq!(p.url, None);
        assert_eq!(p.profile, None);
        assert_eq!(p.target(), None);
        assert_eq!(p.delete_error, None);
    });
    // With nothing to delete, the header's button is off and the action does nothing.
    assert!(!header(&s).buttons[1].enabled);
    action(&s, BASE + A_DELETE, 0);
    assert_eq!(server.lock().unwrap().calls("DELETE", "").len(), 1);
    s.destroy();
}

#[test]
fn a_failed_delete_shows_its_error_and_keeps_the_run() {
    let f = ScreenFixture::new(routes());
    let server = Arc::new(Mutex::new(Server::default()));
    let s = served(&f, &server);
    {
        let srv = server.clone();
        f.wrap_transport(move |_, r| {
            srv.lock().unwrap().seen.push((r.method.to_string(), r.url.to_string(), None));
            json(403, r#"{"error":"not yours"}"#)
        });
    }
    modal_answer(&s, BASE + A_DELETE, 0, IDOK.0, None);
    f.pump(1);
    tab(&s, |p, _| {
        assert_eq!(p.session.as_deref(), Some("s1"));
        assert!(p.delete_error.as_deref().is_some_and(|e| e.contains("not yours")));
    });
    assert!(contains(&draw(&s), "not yours"));
    s.destroy();
}

// MARK: - The log

#[test]
fn the_setup_console_follows_the_session_being_prepared() {
    let f = ScreenFixture::new(routes());
    let server = Arc::new(Mutex::new(Server {
        sessions: r#"{"sessions":[{"id":"old","repo":"o/r","preview":true,"createdAt":"2026-01-01"},{"id":"new","repo":"o/r","preview":true,"createdAt":"2026-02-01"},{"id":"pr","repo":"o/r","startedOnPr":3,"preview":true,"createdAt":"2026-03-01"}]}"#.into(),
        events: r#"{"events":[{"seq":1,"kind":"cmd","text":"npm ci"},{"seq":2,"kind":"stderr","text":"warn: x"},{"seq":3,"kind":"user","text":"hidden"}]}"#.into(),
        ..Default::default()
    }));
    serve(&f, server.clone());
    let s = host();
    // The tab is serving (as if serve_branch were out) with no session known yet.
    tab(&s, |p, _| {
        p.busy = true;
        p.sessions_read = true;
        p.profiles_read = true;
    });
    // Another timer is not the tab's.
    assert!(!tab(&s, |p, cx| p.timer(cx, 8)));
    assert!(tab(&s, |p, cx| p.timer(cx, 9)));
    f.pump(1);
    assert_eq!(tab(&s, |p, _| p.log_session.clone()).as_deref(), Some("new"));
    tab(&s, |p, cx| p.timer(cx, 9));
    f.pump(1);
    {
        let server = server.lock().unwrap();
        let read = server.calls("GET", "/sessions/new");
        assert_eq!(read.len(), 1);
        assert!(read[0].1.contains("since=0"), "{}", read[0].1);
    }
    tab(&s, |p, _| {
        assert_eq!(p.log.lines, ["$ npm ci", "warn: x"]);
        assert_eq!(p.log.errors, [false, true]);
        assert_eq!(p.log.cursor, 3.0);
    });
    let doc = draw(&s);
    assert!(find(&doc, "$ npm ci").is_some());
    // The console replaces the line saying what is coming.
    assert!(!contains(&doc, "Preparing a workspace"));
    // Once nothing is being served, the timer stops reading.
    tab(&s, |p, _| p.busy = false);
    let before = server.lock().unwrap().seen.len();
    tab(&s, |p, cx| p.timer(cx, 9));
    assert_eq!(server.lock().unwrap().seen.len(), before);
    s.destroy();
}

// MARK: - The toolbar and the browser

#[test]
fn the_browser_bar_greys_what_cannot_act_without_a_page() {
    crate::theme::theme_init();
    let mut doc = Doc::new();
    doc.begin(800);
    let mut address = RunAddress::default();
    run_browser_bar(&mut doc, 800, None, Some(URL), [1, 2, 3, 4], &mut address);
    doc.end();
    for tip in ["Back", "Forward", "Reload the page"] {
        let i = find(&doc, tip).unwrap();
        assert_eq!(doc.items[i].action, 0, "{tip}");
    }
    let open = find(&doc, "Open in your browser").unwrap();
    assert_eq!(doc.items[open].action, 4);
    // The https lock, and the edit's place inside the field.
    assert!(doc.items.iter().any(|i| i.arg == 0xE72E));
    assert!(address.rc.left > 0 && address.rc.right < 800 && address.rc.bottom > address.rc.top);
    assert_eq!(doc.y, crate::theme::px(40));
    assert!(address.edit().is_none());
}

#[test]
fn the_browser_starts_only_when_shown_served_and_its_token_was_read() {
    use BrowserStep::*;
    // (on, has_web, access_read, access_offered, in_pane)
    assert_eq!(browser_step(false, false, true, false, true), Keep);
    assert_eq!(browser_step(true, true, true, true, true), Keep);
    assert_eq!(browser_step(true, false, false, true, true), ReadAccess);
    assert_eq!(browser_step(true, false, false, true, false), ReadAccess);
    assert_eq!(browser_step(true, false, true, true, true), Start);
    assert_eq!(browser_step(true, false, false, false, true), Start);
    assert_eq!(browser_step(true, false, true, false, false), Keep);
}

#[test]
fn placing_a_hidden_or_unserved_tab_starts_no_browser() {
    let mut f = ScreenFixture::new(routes());
    let server = Arc::new(Mutex::new(Server::default()));
    let s = served(&f, &server);
    let pane = f.mount(&s);
    let content = pane.content_rect();
    tab(&s, |p, cx| p.place(cx, &content, 0, false));
    assert!(tab(&s, |p, _| p.web.is_none() && p.address.edit().is_none()));
    // Busy again: nothing is placed either.
    tab(&s, |p, _| p.busy = true);
    tab(&s, |p, cx| p.place(cx, &content, 0, true));
    assert!(tab(&s, |p, _| p.web.is_none() && !store::is_pending(&p.req_access)));
    s.destroy();
}

// MARK: - The access token

#[test]
fn the_access_token_goes_only_to_hosts_under_its_suffix() {
    let access = WebViewAccess {
        client_id: Some("id-1".into()),
        client_secret: Some("secret-1".into()),
        host_suffix: Some("preview.example.com".into()),
    };
    let token = AccessToken::from_access(Some(&access)).unwrap();
    assert_eq!(
        token.headers("https://8080.preview.example.com/app"),
        Some([("CF-Access-Client-Id", "id-1"), ("CF-Access-Client-Secret", "secret-1")])
    );
    assert!(token.headers("https://a.b.PREVIEW.example.com:8443/").is_some());
    for url in [
        "http://8080.preview.example.com/",
        "https://preview.example.com/",
        "https://evilpreview.example.com/",
        "https://8080.preview.example.com.evil.net/",
        "https://evil.net/8080.preview.example.com",
        "https://8080.preview.example.com@evil.net/",
    ] {
        assert_eq!(token.headers(url), None, "{url}");
    }
    // An incomplete token is not kept at all.
    assert_eq!(AccessToken::from_access(None), None);
    for incomplete in [
        WebViewAccess { host_suffix: Some(String::new()), ..access.clone() },
        WebViewAccess { host_suffix: None, ..access.clone() },
        WebViewAccess { client_id: None, ..access.clone() },
        WebViewAccess { client_secret: None, ..access.clone() },
    ] {
        assert_eq!(AccessToken::from_access(Some(&incomplete)), None);
    }
}

#[test]
fn the_tab_reads_the_token_before_its_browser_starts() {
    let mut routes = routes();
    routes.push(route("GET", "/preview/access", "read"));
    let mut f = ScreenFixture::new(routes);
    let server = Arc::new(Mutex::new(Server::default()));
    let s = served(&f, &server);
    f.wrap_transport(|_, r| {
        assert!(r.url.contains("/preview/access"), "{}", r.url);
        json(200, r#"{"clientId":"cid","clientSecret":"cs","hostSuffix":"p.example.com"}"#)
    });
    let pane = f.mount(&s);
    let content = pane.content_rect();
    draw(&s);
    // Shown and served: the token is read first, the address bar showing meanwhile.
    tab(&s, |p, cx| p.place(cx, &content, 0, true));
    assert!(tab(&s, |p, _| p.web.is_none() && store::is_pending(&p.req_access) && p.address.edit().is_some()));
    f.pump(1);
    let access = tab(&s, |p, _| p.access());
    assert_eq!(access.client_id.as_deref(), Some("cid"));
    assert!(AccessToken::from_access(Some(&access)).unwrap().headers("https://1.p.example.com/").is_some());
    // Then the browser starts with it; in tests it never reaches the runtime and says so.
    tab(&s, |p, cx| p.place(cx, &content, 0, true));
    assert!(tab(&s, |p, _| p.web.as_ref().is_some_and(|w| !w.ready() && w.error().is_some())));
    let doc = draw(&s);
    assert!(contains(&doc, "WebView2 Runtime is not installed"));
    assert!(find(&doc, "Open in your browser instead \u{2197}").is_some());
    s.destroy();
}

// MARK: - A page that does not answer

/// The tab served, shown, and with its browser: the page ended with `status`.
fn unanswered(f: &mut ScreenFixture, server: &Arc<Mutex<Server>>, status: i32) -> ScreenRef {
    let s = served(f, server);
    let pane = f.mount(&s);
    let content = pane.content_rect();
    tab(&s, |p, cx| p.place(cx, &content, 0, true));
    ended(&s, status);
    s
}

/// The browser reports that the page ended with `status`.
fn ended(s: &ScreenRef, status: i32) {
    reported(s, true, Some(Outcome { status, ..Default::default() }));
}

fn reported(s: &ScreenRef, arrived: bool, outcome: Option<Outcome>) {
    tab(s, |p, cx| {
        p.web.as_ref().unwrap().set_navigation(Navigation {
            id: 1, since: Some(Instant::now()), asked: URL.into(), url: URL.into(), arrived, outcome, ..Default::default()
        });
        p.web_changed(cx);
    });
}

/// How many times the page was asked for again.
fn tries(s: &ScreenRef) -> usize {
    tab(s, |p, _| p.web.as_ref().unwrap().reopened())
}

const NOT_YET: &str = "The preview is not answering yet (502). Trying again\u{2026}";

#[test]
fn a_page_that_does_not_answer_yet_shows_the_tabs_status_until_it_does() {
    let mut f = ScreenFixture::new(routes());
    let server = Arc::new(Mutex::new(Server::default()));
    let s = unanswered(&mut f, &server, 502);
    let doc = draw(&s);
    assert!(find(&doc, NOT_YET).is_some());
    assert!(find(&doc, "\u{25B6} Try again").is_none());
    let open = find(&doc, "Open in your browser").unwrap();
    assert_eq!(doc.items[open].action, BASE + A_BROWSER);
    // Its timer is not the log's. A try is given time to answer before the next.
    assert!(tab(&s, |p, cx| p.timer(cx, 9)));
    assert_eq!(tries(&s), 0);
    for _ in 0..2 {
        assert!(tab(&s, |p, cx| p.timer(cx, 10)));
        assert_eq!(tries(&s), 1);
        reported(&s, false, None);
    }
    assert!(find(&draw(&s), NOT_YET).is_some());
    // The page arrived, but nothing says yet that it is the app's.
    reported(&s, true, None);
    assert!(find(&draw(&s), NOT_YET).is_some());
    // The app's own error is its answer.
    ended(&s, 500);
    assert!(!contains(&draw(&s), "not answering"));
    s.destroy();
}

#[test]
fn asking_again_replaces_a_try_that_hangs() {
    let mut f = ScreenFixture::new(routes());
    let server = Arc::new(Mutex::new(Server::default()));
    let s = unanswered(&mut f, &server, 502);
    // A try is loading when the time runs out.
    reported(&s, false, None);
    let end = Instant::now() + RETRY_FOR;
    assert_eq!(tab(&s, |p, _| p.retry.due(Some(Duration::from_secs(5)), end)), Due::GaveUp);
    assert!(find(&draw(&s), "The preview did not answer in 2 minutes (502).").is_some());
    crate::testing::click(&s, "\u{25B6} Try again");
    assert_eq!(tries(&s), 1);
    assert!(find(&draw(&s), NOT_YET).is_some());
    // And that one too, by every other way to ask.
    action(&s, BASE + A_RELOAD, 0);
    assert_eq!(tries(&s), 2);
    tab(&s, |p, cx| p.refresh(cx));
    assert_eq!(tries(&s), 3);
    let content = f.pane.as_ref().unwrap().content_rect();
    for shown in [false, true] {
        tab(&s, |p, cx| p.place(cx, &content, 0, shown));
    }
    assert_eq!(tries(&s), 4);
    // The run itself was served once.
    assert!(tab(&s, |p, _| !p.busy));
    assert_eq!(server.lock().unwrap().calls("POST", "/serve").len(), 1);
    s.destroy();
}

#[test]
fn serving_again_or_deleting_the_run_ends_the_wait() {
    let mut f = ScreenFixture::new(routes());
    let server = Arc::new(Mutex::new(Server::default()));
    let s = unanswered(&mut f, &server, 502);
    tab(&s, |p, cx| p.choose_profile(cx, 1));
    assert!(tab(&s, |p, _| p.busy && !p.retry.covers()));
    // What the browser still reports about the old app does not count.
    ended(&s, 502);
    assert!(contains(&draw(&s), "Restarting with profile api"));
    f.pump(1);
    ended(&s, 502);
    assert!(find(&draw(&s), NOT_YET).is_some());
    modal_answer(&s, BASE + A_DELETE, 0, IDOK.0, None);
    f.pump(1);
    assert!(tab(&s, |p, _| p.web.is_none() && !p.retry.covers()));
    s.destroy();
}

#[test]
fn the_tab_reads_no_preview_record() {
    let mut routes = routes();
    routes.push(route("GET", "/sessions/{id}/preview", "read"));
    let f = ScreenFixture::new(routes);
    let server = Arc::new(Mutex::new(Server::default()));
    let s = served(&f, &server);
    assert!(server.lock().unwrap().calls("GET", "/preview").is_empty());
    assert!(!contains(&draw(&s), "Preview \u{B7}"));
    s.destroy();
}
