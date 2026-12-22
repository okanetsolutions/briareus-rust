//! Port of tests/app_security_tests.c: the Security screen's scan of open pull requests, worst first, its pause while
//! hidden and its route gating.

use super::server_resources_tests::{destroy_window, root_window};
use crate::detached;
use crate::doc::Doc;
use crate::pane::{Pane, pane_window_visibility};
use crate::screens::security::internal::{SECURITY_OPEN, SecurityScreen};
use crate::screens::security::security_supported;
use crate::screens::{ScreenKind, ScreenRef, open};
use crate::store::with_store;
use crate::testing::{ScreenFixture, draw};
use briareus_core::api::TransportResponse;
use briareus_core::models::Route;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::{Arc, Mutex};

fn routes() -> Vec<Route> {
    ["/projects", "/pulls", "/pulls/{number}/code-review-rounds"]
        .iter()
        .map(|p| Route { method: "GET".into(), path: (*p).into(), access: "read".into() })
        .collect()
}

fn outcome(result: &str, policy: &str) -> String {
    format!(
        concat!(
            r#"{{"reviewRounds":{{"used":1}},"reviewOutcome":{{"outcome":"pending","security":{{"policy":"{}","result":"{}","#,
            r#""reasons":[{{"code":"fix_required","effect":"failed","message":"A security finding stands as a required fix."}}],"counts":{{"findings":1,"fix":1}}}}}}}}"#
        ),
        policy, result
    )
}

/// C `Stub`: what the transport saw, the status of pull request 3's outcome and a one-shot hold of the next outcome
/// read (in the fixture's `entered`/`resume`).
#[derive(Default)]
struct Stub {
    seen: Mutex<Vec<(String, String)>>,
    unread_status: AtomicI32,
    hold: AtomicBool,
}

impl Stub {
    fn reads(&self) -> usize {
        self.seen.lock().unwrap().len()
    }
    fn url(&self, i: usize) -> String {
        self.seen.lock().unwrap()[i].1.clone()
    }
}

/// C `setup`: a Read token named "device" on the first `route_count` routes, answered by the stub.
fn setup(route_count: usize, unread_status: i32) -> (ScreenFixture, Arc<Stub>) {
    let mut routes = routes();
    routes.truncate(route_count);
    let f = ScreenFixture::new(routes);
    f.set_permission("read");
    with_store(|s| s.device.id = "device".to_string());
    let stub = Arc::new(Stub { unread_status: AtomicI32::new(unread_status), ..Default::default() });
    let seen = stub.clone();
    f.wrap_transport(move |t, r| {
        let url = r.url.to_string();
        seen.seen.lock().unwrap().push((r.method.to_string(), url.clone()));
        let mut status = 200;
        let unread = seen.unread_status.load(Ordering::SeqCst);
        let answer = if url.contains("/projects") {
            r#"[{"repo":"o/a","label":"A"},{"repo":"o/b","label":"B"}]"#.to_string()
        } else if url.contains("/pulls/1/") {
            outcome("failed", "required")
        } else if url.contains("/pulls/2/") {
            outcome("passed", "advisory")
        } else if url.contains("/pulls/3/") && unread != 0 {
            status = unread;
            if unread == 503 { r#"{"error":"Database unavailable"}"# } else { "{}" }.to_string()
        } else if url.contains("/pulls/3/") {
            r#"{"reviewOutcome":{"outcome":"passed","security":{"policy":"off","result":"not_required"}}}"#.to_string()
        } else if url.contains("o%2Fb") || url.contains("o/b") {
            status = 500;
            r#"{"error":"Board unavailable"}"#.to_string()
        } else {
            r#"{"repo":"o/a","pulls":[{"number":2,"title":"Docs"},{"number":1,"title":"Token in the log"},{"number":3,"title":"Tidy"}],"issues":[]}"#
                .to_string()
        };
        if url.contains("code-review-rounds") && seen.hold.swap(false, Ordering::SeqCst) {
            t.entered.set();
            t.resume.wait(10000);
        }
        Ok(TransportResponse {
            status,
            content_type: Some("application/json".into()),
            retry_after: None,
            body: answer.into_bytes(),
        })
    });
    (f, stub)
}

/// The first item whose text contains `text` (the C test's `strstr` find).
fn find(doc: &Doc, text: &str) -> Option<usize> {
    doc.items.iter().position(|i| i.text.as_deref().is_some_and(|t| t.contains(text)))
}
/// C `open_arg`: the arg of the `nth` row.
fn open_arg(doc: &Doc, nth: usize) -> Option<isize> {
    doc.items.iter().filter(|i| i.action == SECURITY_OPEN).nth(nth).map(|i| i.arg)
}
fn with<R>(s: &ScreenRef, f: impl FnOnce(&mut SecurityScreen) -> R) -> R {
    s.with_as::<SecurityScreen, _>(|s, _| f(s)).expect("a Security screen")
}
fn detach(s: &ScreenRef) -> Pane {
    detached::open(s.clone(), None, false).expect("a detached window")
}

#[test]
fn open_pull_requests_show_worst_first() {
    let (f, stub) = setup(3, 0);
    let screen = open(ScreenKind::Security);
    let window = detach(&screen);
    // The projects, each project's pull requests, then each pull request's outcome, one at a time.
    f.pump(1 + 2 + 3);
    assert_eq!(stub.reads(), 6);
    assert!(with(&screen, |s| s.done()));
    assert_eq!(with(&screen, |s| s.read_count()), 3);
    let urls = [
        "projects",
        "pulls?repo=o%2Fa",
        "pulls?repo=o%2Fb",
        "pulls/2/code-review-rounds?repo=o%2Fa",
        "pulls/1/code-review-rounds?repo=o%2Fa",
        "pulls/3/code-review-rounds?repo=o%2Fa",
    ];
    for (i, url) in urls.iter().enumerate() {
        let (method, seen) = stub.seen.lock().unwrap()[i].clone();
        assert_eq!(seen, format!("https://example.com/api/v1/{url}"));
        assert_eq!(method, "GET");
    }
    let d = draw(&screen);
    assert!(find(&d, "1 failed \u{00B7} 1 passed \u{00B7} 1 not asked").is_some());
    assert_eq!(with(&screen, |s| s.skipped.clone()).as_deref(), Some("o/b"));
    // The failed one heads the list with why; the one whose project asks for no pass is only counted.
    assert!(find(&d, "Failed \u{00B7} required").is_some());
    assert!(find(&d, "1 finding \u{00B7} 1 to fix").is_some());
    assert!(find(&d, "A security finding stands as a required fix.").is_some());
    assert_eq!(find(&d, "Tidy"), None);
    assert!(find(&d, "o/a #1 \u{00B7} Token in the log").unwrap() < find(&d, "o/a #2 \u{00B7} Docs").unwrap());
    // A row opens its pull request on the Code reviews tab.
    let first = open_arg(&d, 0).expect("a row");
    crate::testing::action(&screen, SECURITY_OPEN, first);
    assert!(window.top().expect("the top").has_id("pull:o/a#1"));
    window.pop();
    assert_eq!(window.top().as_ref(), Some(&screen));
    // A refresh reads everything again, and a click laid out for the old list does nothing.
    screen.with(|s, cx| s.refresh(cx)).unwrap();
    f.pump(6);
    assert_eq!(stub.reads(), 12);
    assert_eq!(stub.url(7), "https://example.com/api/v1/pulls?repo=o%2Fa&fresh=1");
    assert_eq!(stub.url(8), "https://example.com/api/v1/pulls?repo=o%2Fb&fresh=1");
    crate::testing::action(&screen, SECURITY_OPEN, first);
    assert_eq!(window.top().as_ref(), Some(&screen));
    destroy_window(root_window(&window));
}

#[test]
fn unread_results_stay_visible_ahead_of_passed_pulls() {
    // A 503 and an older server's successful response without an outcome are both unknown, never "not asked".
    for status in [503, 200] {
        let (f, _stub) = setup(3, status);
        let screen = crate::screens::security::new();
        let window = detach(&screen);
        f.pump(6);
        assert!(with(&screen, |s| s.done()));
        assert_eq!(with(&screen, |s| s.read_count()), 3);
        with(&screen, |s| {
            assert!(s.pulls[2].read);
            assert!(s.pulls[2].outcome.is_none());
            assert_eq!(s.pulls[2].error.is_some(), status == 503);
        });
        let d = draw(&screen);
        assert!(find(&d, "1 failed \u{00B7} 1 could not be read \u{00B7} 1 passed").is_some());
        assert_eq!(open_arg(&d, 0).unwrap() & 0xFFFF, 1);
        assert_eq!(open_arg(&d, 1).unwrap() & 0xFFFF, 2);
        assert_eq!(open_arg(&d, 2).unwrap() & 0xFFFF, 0);
        destroy_window(root_window(&window));
        drop(f);
    }
}

#[test]
fn hiding_pauses_the_scan_and_routes_gate_it() {
    let (f, stub) = setup(3, 0);
    stub.hold.store(true, Ordering::SeqCst);
    let screen = crate::screens::security::new();
    let window = detach(&screen);
    let root = root_window(&window);
    // The projects and both lists of pull requests, then the first outcome read waits in the transport.
    f.pump(3);
    assert!(f.entered().wait(10000));
    with(&screen, |s| {
        assert_eq!(s.pulls.len(), 3);
        assert_eq!(s.next_pull, 0);
        assert!(s.read.is_some());
    });
    // Hidden, the outcome read under way is dropped and its pull request stays owed; shown again, the scan resumes there.
    pane_window_visibility(root, false);
    with(&screen, |s| {
        assert!(!s.shown);
        assert!(s.read.is_none());
        assert_eq!(s.next_pull, 0);
    });
    f.resume().set();
    // The dropped read still completes, discarded; then the three outcomes, one after another.
    pane_window_visibility(root, true);
    assert!(with(&screen, |s| s.shown));
    f.pump(4);
    assert!(with(&screen, |s| s.done()));
    assert_eq!(with(&screen, |s| s.read_count()), 3);
    destroy_window(root);
    drop(f);
    // A server without the rounds route offers nothing and reads nothing.
    let (f, stub) = setup(2, 0);
    let screen = crate::screens::security::new();
    let window = detach(&screen);
    assert!(!with(&screen, |s| s.current()));
    assert_eq!(stub.reads(), 0);
    with_store(|s| {
        s.routes = routes();
        s.routes.remove(0);
    });
    assert!(!security_supported());
    screen.with(|s, cx| s.visible(cx, true)).unwrap();
    assert_eq!(stub.reads(), 0);
    destroy_window(root_window(&window));
    drop(f);
}
