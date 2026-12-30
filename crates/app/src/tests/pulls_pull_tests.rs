//! Port of the pull request screen's cases of tests/app_pulls_tests.c: its share of the board's list cooldown, a
//! refresh invalidating the board rows in flight, and its tabs (destinations, lazy reads, the passive check counts).

use crate::doc::Doc;
use crate::pane::Pane;
use crate::screens::pulls::internal::*;
use crate::screens::{Cx, ScreenRef};
use crate::store::with_store;
use crate::testing::{Event, ScreenFixture};
use briareus_core::api::TransportResponse;
use briareus_core::cache::DiskCache;
use briareus_core::json::Json;
use briareus_core::models::{Project, Route, sessions_parse};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

/// What the C test's `transport` answers, and what it counted.
#[derive(Default)]
struct Wire {
    list_calls: AtomicUsize,
    session_calls: AtomicUsize,
    pull_calls: AtomicUsize,
    files_calls: AtomicUsize,
    comments_calls: AtomicUsize,
    answers: Mutex<Answers>,
    /// Set while list reads wait in the transport (C `hold`); `entered` says one did.
    holding: Mutex<bool>,
    hold: Event,
    entered: Event,
}

struct Answers {
    list_status: i32,
    list_body: String,
    retry_header: Option<String>,
}

impl Default for Answers {
    fn default() -> Answers {
        Answers {
            list_status: 200,
            list_body: r#"{"pulls":[{"number":1,"title":"Keep this row"}],"issues":[],"syncedAt":"2026-10-07T12:00:00.000Z"}"#.into(),
            retry_header: None,
        }
    }
}

fn n(counter: &AtomicUsize) -> usize {
    counter.load(Ordering::SeqCst)
}

impl Wire {
    fn set_list(&self, status: i32, body: &str, retry: Option<&str>) {
        let mut a = self.answers.lock().unwrap();
        a.list_status = status;
        a.list_body = body.to_string();
        a.retry_header = retry.map(str::to_string);
    }
    fn hold_lists(&self, on: bool) {
        *self.holding.lock().unwrap() = on;
        self.hold.reset();
        self.entered.reset();
    }
}

fn route(method: &str, path: &str, access: &str) -> Route {
    Route { method: method.into(), path: path.into(), access: access.into() }
}

/// The C test's `routes`, of which `reset` keeps the first `count`.
fn routes(count: usize) -> Vec<Route> {
    let all = [
        route("GET", "/pulls", "read"),
        route("GET", "/sessions", "read"),
        route("GET", "/issues/{number}", "read"),
        route("GET", "/pulls/{pr}", "read"),
        route("GET", "/issues", "read"),
    ];
    all[..count].to_vec()
}

struct Setup {
    f: ScreenFixture,
    pane: Pane,
    wire: Arc<Wire>,
    accounts: usize,
    _dir: std::path::PathBuf,
}

fn project() -> Project {
    Project { repo: "o/r".into(), label: Some("Test".into()), ..Default::default() }
}

/// C `next_account`: active deadlines deliberately survive response-cache deletion, so another device recovers.
fn next_account(t: &mut Setup) {
    t.accounts += 1;
    let id = format!("test-device-{}", t.accounts);
    with_store(|s| s.device.id = id);
}

fn setup(name: &str) -> Setup {
    let mut f = ScreenFixture::new(routes(2));
    let wire = Arc::new(Wire::default());
    let w = wire.clone();
    f.wrap_transport(move |_t, r| {
        let url = r.url;
        let (status, body, retry) = if url.contains("/pulls?") {
            w.list_calls.fetch_add(1, Ordering::SeqCst);
            let (status, body, retry) = {
                let a = w.answers.lock().unwrap();
                (a.list_status, a.list_body.clone(), a.retry_header.clone())
            };
            if *w.holding.lock().unwrap() {
                w.entered.set();
                w.hold.wait(5000);
            }
            (status, body, retry)
        } else if url.contains("/files?") {
            w.files_calls.fetch_add(1, Ordering::SeqCst);
            (200, r#"{"pr":{"headSha":"abc"},"files":[]}"#.to_string(), None)
        } else if url.contains("/comments?") {
            w.comments_calls.fetch_add(1, Ordering::SeqCst);
            (200, r#"{"comments":[{"body":"Timeline marker","author":"reviewer"}]}"#.to_string(), None)
        } else if url.contains("/pulls/") {
            w.pull_calls.fetch_add(1, Ordering::SeqCst);
            (200, r#"{"pr":{"number":1,"title":"Pull detail","state":"open","body":"Description"}}"#.to_string(), None)
        } else if url.contains("/issues/") {
            (200, r#"{"issue":{"number":101,"title":"Outside page","state":"open","body":"Still accessible"}}"#.to_string(), None)
        } else {
            w.session_calls.fetch_add(1, Ordering::SeqCst);
            (200, r#"{"sessions":[]}"#.to_string(), None)
        };
        Ok(TransportResponse { status, content_type: Some("application/json".into()), retry_after: retry, body: body.into_bytes() })
    });
    let dir = std::env::temp_dir().join(format!("briareus-pulls-pull-tests-{name}"));
    let cache = Arc::new(DiskCache::new(dir.clone()));
    cache.remove_all();
    with_store(|s| {
        s.device.permission = "read".into();
        s.server = Some("https://test.example".into());
        s.cache = Some(cache);
    });
    let first = crate::screens::pulls::pull_detail_new(&project(), 1, None, None);
    let pane = f.mount(&first);
    let mut t = Setup { f, pane, wire, accounts: 0, _dir: dir };
    next_account(&mut t);
    t
}

fn set_routes(count: usize) {
    with_store(|s| s.routes = routes(count));
}

fn cleanup(t: Setup) {
    t.wire.hold.set();
    t.pane.set_root(None);
    if let Some(cache) = with_store(|s| s.cache.clone()) {
        cache.remove_all();
    }
    drop(t.f);
}

fn board(t: &Setup) -> ScreenRef {
    let s = crate::screens::pulls::new(&project());
    t.pane.set_root(Some(s.clone()));
    s
}

fn pull(t: &Setup) -> ScreenRef {
    let s = crate::screens::pulls::pull_detail_new(&project(), 1, None, None);
    t.pane.set_root(Some(s.clone()));
    s
}

fn refresh(s: &ScreenRef) {
    s.with(|s, cx| s.refresh(cx)).expect("the screen is not busy");
}

fn timer(s: &ScreenRef, id: usize) {
    s.with(|s, cx| s.timer(cx, id)).expect("the screen is not busy");
}

fn with<R>(s: &ScreenRef, f: impl FnOnce(&mut PullScreen, &Cx) -> R) -> R {
    s.with_as::<PullScreen, R>(f).expect("the pull request screen is not busy")
}

fn now() -> i64 {
    crate::common::now_seconds()
}

fn draw_at(s: &ScreenRef, width: i32) -> Doc {
    let mut doc = Doc::new();
    doc.begin(width);
    s.with(|s, cx| s.layout(cx, &mut doc)).expect("the screen is not busy");
    doc.end();
    doc
}

/// C `layout_contains`: an item's text holds `text`, laid out 800 wide.
fn layout_contains(s: &ScreenRef, text: &str) -> bool {
    draw_at(s, 800).items.iter().any(|i| i.text.as_deref().is_some_and(|t| t.contains(text)))
}

/// C `layout_has_action`, laid out 1000 wide.
fn layout_has_action(s: &ScreenRef, action: i32) -> bool {
    draw_at(s, 1000).items.iter().any(|i| i.action == action)
}

fn select_pull_tab(s: &ScreenRef, title: &str) {
    let doc = draw_at(s, 1000);
    let found = doc.items.iter().find(|i| i.tip.as_deref() == Some(title)).map(|i| (i.action, i.arg));
    let (action, arg) = found.unwrap_or((0, 0));
    assert_eq!(action, ACT_PR_TAB, "the {title} tab");
    crate::testing::action(s, action, arg);
}

#[test]
fn pull_detail_shares_list_cooldown() {
    let mut t = setup("cooldown");
    let s = board(&t);
    refresh(&s);
    t.f.pump(2);
    t.wire.set_list(429, r#"{"error":"Allowance spent"}"#, Some("3600"));
    refresh(&s);
    t.f.pump(2);
    let sent = n(&t.wire.list_calls);
    set_routes(4);
    let s = pull(&t);
    refresh(&s);
    t.f.pump(2);
    timer(&s, TIMER_POLL);
    t.f.pump(2);
    refresh(&s);
    t.f.pump(2);
    assert_eq!(n(&t.wire.list_calls), sent);
    assert_eq!(n(&t.wire.pull_calls), 3);
    // A detail-list failure records the same deadline for subsequent board visits.
    next_account(&mut t);
    refresh(&s);
    t.f.pump(3);
    assert_eq!(n(&t.wire.list_calls), sent + 1);
    assert!(crate::common::pulls_retry_deadline("o/r") > now());
    let s = board(&t);
    refresh(&s);
    t.f.pump(1);
    assert_eq!(n(&t.wire.list_calls), sent + 1);
    cleanup(t);
}

#[test]
fn pull_refresh_invalidates_inflight_rows() {
    let t = setup("inflight");
    set_routes(4);
    let s = pull(&t);
    refresh(&s);
    t.f.pump(3);
    t.wire.hold_lists(true);
    t.wire.set_list(200, r#"{"pulls":[{"number":1,"title":"Before edit"}]}"#, None);
    timer(&s, TIMER_POLL);
    assert!(t.wire.entered.wait(5000));
    t.f.pump(2);
    // Refresh and write completion both cancel req_pull and call pull_load.
    t.wire.set_list(200, r#"{"pulls":[{"number":1,"title":"After edit"}]}"#, None);
    refresh(&s);
    t.f.pump(2);
    t.wire.hold.set();
    t.f.pump(2);
    assert_eq!(n(&t.wire.list_calls), 3);
    // A subsequent refresh saves the reconciled row, never the cancelled old snapshot.
    t.wire.hold_lists(false);
    refresh(&s);
    t.f.pump(3);
    let saved = with_store(|st| st.cache.clone()).and_then(|c| c.value("pull:o/r#1")).expect("the pull request is saved");
    assert_eq!(saved.get("row").get("title").str(), Some("After edit"));
    cleanup(t);
}

#[test]
fn pull_tabs_keep_destinations_and_summary() {
    let t = setup("tabs");
    with_store(|s| {
        s.routes = vec![
            route("GET", "/pulls/{pr}/files", "read"),
            route("GET", "/pulls/{pr}/comments", "read"),
            route("GET", "/pulls/{pr}/findings", "read"),
            route("POST", "/pulls/{pr}/merge", "write"),
        ]
    });
    let base = pull(&t);
    with(&base, |s, _| {
        s.pr = Json::parse_str(
            r#"{"number":1,"state":"open","body":"Body marker","commits":9,"commitList":[{"sha":"abc"}],"headRef":"feature","baseRef":"main","headSha":"abc","checks":{"passed":3,"pending":2,"failed":1,"runs":[{"name":"CI"}]}}"#,
        )
        .unwrap();
        let sessions = Json::parse_str(r#"{"sessions":[{"id":"run1","status":"completed","title":"Session marker"}]}"#).unwrap();
        s.runs = sessions_parse(&sessions).expect("the sessions parse");
        assert_eq!(s.runs.len(), 1);
        s.runs_read = true;
        s.run_url = Some("https://preview.example".into());
    });
    let doc = draw_at(&base, 1000);
    let (mut tabs, mut counts, mut commits) = (0, 0, false);
    for it in &doc.items {
        if it.action == ACT_PR_TAB {
            assert!(it.arg != 4 && it.arg != 5 && it.arg != 6);
            tabs += 1;
        }
        // C compares the item's painter with screen_pulls_paint_counts; here the counts travel in the item's data.
        if let Some(cd) = it.data.as_ref().and_then(|d| d.downcast_ref::<CountsData>()) {
            assert_eq!((cd.passed, cd.pending, cd.failed), (3, 2, 1));
            assert_eq!(it.action, 0);
            assert!(!it.hand);
            counts += 1;
        }
        if let Some(f) = it.data.as_ref().and_then(|d| d.downcast_ref::<FlowData>()) {
            commits |= f.runs.windows(2).any(|w| w[0].text == "9 " && w[1].text == "commits ");
        }
    }
    assert_eq!(tabs, 5);
    assert_eq!(counts, 1);
    assert!(commits);
    assert!(layout_contains(&base, "Body marker"));
    assert_eq!(n(&t.wire.files_calls), 0);
    assert_eq!(n(&t.wire.comments_calls), 0);
    select_pull_tab(&base, "Conversation");
    t.f.pump(1);
    assert_eq!(n(&t.wire.comments_calls), 1);
    assert!(layout_contains(&base, "Timeline marker"));
    assert!(!layout_contains(&base, "Body marker"));
    select_pull_tab(&base, "Files changed");
    t.f.pump(1);
    assert_eq!(n(&t.wire.files_calls), 1);
    assert!(layout_contains(&base, "No files changed"));
    assert!(!layout_contains(&base, "Timeline marker"));
    select_pull_tab(&base, "Code reviews");
    assert!(layout_contains(&base, "not supported"));
    select_pull_tab(&base, "Sessions");
    assert!(layout_has_action(&base, ACT_OPEN_RUN));
    select_pull_tab(&base, "Run");
    assert!(layout_has_action(&base, ACT_WEB_BROWSER));
    assert!(!layout_has_action(&base, ACT_OPEN_RUN));
    for retired in [4, 5, 6, -1, 9, isize::MAX] {
        crate::testing::action(&base, ACT_PR_TAB, retired);
        assert_eq!(with(&base, |s, _| s.tab), PR_TAB_BODY);
        assert!(layout_contains(&base, "Body marker"));
        assert!(!layout_has_action(&base, ACT_WEB_BROWSER));
    }
    select_pull_tab(&base, "Code reviews");
    select_pull_tab(&base, "PR Body");
    assert!(layout_contains(&base, "Body marker"));
    cleanup(t);
}

#[test]
fn pull_check_details_and_commit_pages_follow_their_routes() {
    let base_routes = [
        route("GET", "/pulls/{number}", "read"),
        route("GET", "/pulls/{number}/checks", "read"),
        route("GET", "/pulls/{number}/commits", "read"),
    ];
    let mut f = ScreenFixture::new(base_routes.to_vec());
    let requests = Arc::new(Mutex::new(Vec::new()));
    let seen = requests.clone();
    f.wrap_transport(move |_, request| {
        assert_eq!(request.method, "GET");
        let (path, query) = request.url.split_once('?').unwrap();
        seen.lock().unwrap().push((path.to_string(), query.to_string()));
        let body = match path {
            "https://example.com/api/v1/pulls/12" => r#"{"pr":{
                "title":"Fixture PR","body":"Body stays available","state":"open","headSha":"first-head"
            }}"#,
            "https://example.com/api/v1/pulls/12/checks" => r#"{"checks":[
                {"name":"Windows CI","status":"completed","conclusion":"failure","failed":true,"url":"https://example.com/ci",
                 "startedAt":"2026-12-10T10:00:00Z","completedAt":"2026-12-10T10:01:30Z"},
                {"name":"Lint","status":"in_progress","failed":false}
            ]}"#,
            "https://example.com/api/v1/pulls/12/commits" if query.split('&').any(|p| p == "page=1") => r#"{
                "pr":{"headSha":"first-head","baseSha":"first-base"},"nextPage":2,
                "commits":[{"sha":"abcdef123","message":"First commit","author":"ada"}]
            }"#,
            "https://example.com/api/v1/pulls/12/commits" => r#"{"commits":[{"sha":"def012345","message":"Later commit","author":"lin"}],"nextPage":null}"#,
            _ => panic!("unexpected request {}", request.url),
        };
        Ok(TransportResponse { status: 200, content_type: Some("application/json".into()), body: body.as_bytes().to_vec(), ..Default::default() })
    });
    let s = crate::screens::pulls::pull_detail_new(&project(), 12, None, None);
    f.mount(&s);
    refresh(&s);
    f.pump(3);
    for value in ["Windows CI", "failure · 1m 30s", "Lint", "in progress", "First commit", "ada"] {
        assert!(layout_contains(&s, value), "{value}");
    }
    let doc = draw_at(&s, 800);
    assert!(doc.items.iter().enumerate().any(|(i, item)| {
        item.action == crate::doc::ACTION_OPEN_LINK
            && doc.link_at(i, item.rc.left + 1, item.rc.top + 1).as_deref() == Some("https://example.com/ci")
    }));
    crate::testing::click(&s, "More commits");
    f.pump(1);
    assert!(layout_contains(&s, "First commit") && layout_contains(&s, "Later commit"));
    assert!(!layout_has_action(&s, ACT_MORE_COMMITS));
    {
        let requests = requests.lock().unwrap();
        for (path, query) in requests.iter().filter(|(path, _)| path.ends_with("/checks") || path.ends_with("/commits")) {
            assert!(query.split('&').any(|p| p == "headSha=first-head"), "{path}");
        }
        let (path, query) = requests.last().unwrap();
        assert_eq!(path, "https://example.com/api/v1/pulls/12/commits");
        let mut args: Vec<_> = query.split('&').collect();
        args.sort_unstable();
        assert_eq!(args, ["baseSha=first-base", "headSha=first-head", "page=2", "repo=o%2Fr"]);
    }
    with_store(|st| st.routes = base_routes[..1].to_vec());
    assert!(!layout_contains(&s, "Windows CI"));
    assert!(crate::testing::find(&draw_at(&s, 800), "Commits").is_none());
    assert!(layout_contains(&s, "Body stays available"));
    refresh(&s);
    f.pump(1);
    assert_eq!(requests.lock().unwrap().len(), 5);
    s.destroy();
}

#[test]
fn failed_check_details_leave_the_body_and_commits_available() {
    let mut f = ScreenFixture::new(vec![
        route("GET", "/pulls/{number}", "read"),
        route("GET", "/pulls/{number}/checks", "read"),
        route("GET", "/pulls/{number}/commits", "read"),
    ]);
    f.wrap_transport(|_, request| {
        let (status, body) = if request.url.contains("/checks?") {
            (502, r#"{"error":"GitHub checks unavailable"}"#)
        } else if request.url.contains("/commits?") && request.url.contains("page=2") {
            (409, r#"{"error":"Pull request changed"}"#)
        } else if request.url.contains("/commits?") {
            (200, r#"{"commits":[{"sha":"abc","message":"Commit is available"}],"nextPage":2}"#)
        } else {
            (200, r#"{"pr":{"body":"Description is available"}}"#)
        };
        Ok(TransportResponse { status, content_type: Some("application/json".into()), body: body.as_bytes().to_vec(), ..Default::default() })
    });
    let s = crate::screens::pulls::pull_detail_new(&project(), 12, None, None);
    f.mount(&s);
    refresh(&s);
    f.pump(3);
    for value in ["GitHub checks unavailable", "Commit is available", "Description is available"] {
        assert!(layout_contains(&s, value));
    }
    crate::testing::click(&s, "More commits");
    f.pump(1);
    assert!(layout_contains(&s, "Pull request changed"));
    assert!(layout_contains(&s, "Commit is available"));
    s.destroy();
}

#[test]
fn pull_poll_refreshes_check_rows_on_the_same_head() {
    let mut f = ScreenFixture::new(vec![
        route("GET", "/pulls/{number}", "read"),
        route("GET", "/pulls/{number}/checks", "read"),
    ]);
    let checks = Arc::new(AtomicUsize::new(0));
    let calls = checks.clone();
    f.wrap_transport(move |transport, req| {
        assert_eq!(req.method, "GET");
        let body = if req.url.contains("/pulls/12/checks?") {
            assert!(req.url.contains("headSha=same-head"));
            if calls.fetch_add(1, Ordering::SeqCst) == 0 {
                r#"{"checks":[{"name":"Lint","status":"in_progress"}]}"#
            } else {
                transport.entered.set();
                assert!(transport.resume.wait(5000));
                r#"{"checks":[{"name":"Lint","status":"completed","conclusion":"failure","failed":true}]}"#
            }
        } else {
            assert!(req.url.contains("/pulls/12?"));
            r#"{"pr":{"title":"Fixture PR","headSha":"same-head","baseRef":"main"}}"#
        };
        Ok(TransportResponse { status: 200, content_type: Some("application/json".into()), body: body.as_bytes().to_vec(), ..Default::default() })
    });
    let s = crate::screens::pulls::pull_detail_new(&project(), 12, None, None);
    let pane = f.mount(&s);
    pane.set_root(Some(s.clone()));
    timer(&s, TIMER_POLL);
    f.pump(2);
    assert!(layout_contains(&s, "Lint") && layout_contains(&s, "in progress"));

    timer(&s, TIMER_POLL);
    f.pump(1);
    assert!(f.entered().wait(5000));
    assert!(layout_contains(&s, "Lint") && layout_contains(&s, "in progress"));
    f.resume().set();
    f.pump(1);
    assert!(layout_contains(&s, "Lint") && layout_contains(&s, "failure"));
    assert!(!layout_contains(&s, "in progress"));
    assert_eq!(n(&checks), 2);
    pane.set_root(None);
}

/// The parts of the screen this module owns, without the header, sidebar and tab layouts of the other modules: the
/// Sessions and Run tabs and the retired tab ids, driven by action rather than by the tab row.
#[test]
fn pull_sessions_and_run_tabs_lay_out_their_destinations() {
    let t = setup("own-tabs");
    with_store(|s| s.routes = vec![route("GET", "/pulls/{pr}/comments", "read")]);
    let base = pull(&t);
    with(&base, |s, _| {
        s.pr = Json::parse_str(r#"{"number":1,"state":"open","headRef":"feature"}"#).unwrap();
        let sessions = Json::parse_str(r#"{"sessions":[{"id":"run1","status":"completed","title":"Session marker"}]}"#).unwrap();
        s.runs = sessions_parse(&sessions).unwrap();
        s.runs_read = true;
        s.run_url = Some("https://preview.example".into());
    });
    crate::testing::action(&base, ACT_PR_TAB, PR_TAB_SESSIONS as isize);
    assert!(layout_has_action(&base, ACT_OPEN_RUN));
    assert!(layout_contains(&base, "Session marker"));
    crate::testing::action(&base, ACT_PR_TAB, PR_TAB_RUN as isize);
    assert_eq!(with(&base, |s, _| s.tab), PR_TAB_RUN);
    assert!(layout_has_action(&base, ACT_WEB_BROWSER));
    assert!(!layout_has_action(&base, ACT_OPEN_RUN));
    assert!(layout_contains(&base, "Starting the browser"));
    // The Conversation tab reads its comments once chosen.
    crate::testing::action(&base, ACT_PR_TAB, PR_TAB_CONVERSATION as isize);
    t.f.pump(1);
    assert_eq!(n(&t.wire.comments_calls), 1);
    assert!(with(&base, |s, _| s.conv[CONV_COMMENTS].read));
    for retired in [4, 5, 6, -1, 9, isize::MAX] {
        crate::testing::action(&base, ACT_PR_TAB, retired);
        assert_eq!(with(&base, |s, _| s.tab), PR_TAB_BODY);
        assert!(!layout_has_action(&base, ACT_WEB_BROWSER));
    }
    cleanup(t);
}


/// The header, sidebar and conversation layouts on their own (pull_header.rs, pull_sidebar.rs, pull_conversation.rs):
/// what test_pull_tabs_keep_destinations_and_summary asserts of the sidebar's checks, and the Conversation tab's own
/// states, laid out without the rest of the screen.
mod pullview {
    use crate::doc::Doc;
    use crate::screens::pulls::internal::{CONV_FEEDS, Col, CountsData, PullScreen};
    use crate::screens::pulls::pull_badges::col_make;
    use crate::screens::pulls::{pull_conversation, pull_detail_new, pull_sidebar};
    use crate::testing::{ScreenFixture, find};
    use briareus_core::json::Json;
    use briareus_core::models::{Project, Route};

    fn routes(list: &[(&str, &str)]) -> Vec<Route> {
        list.iter().map(|(m, p)| Route { method: m.to_string(), path: p.to_string(), access: "read".to_string() }).collect()
    }

    fn project() -> Project {
        Project { repo: "o/r".to_string(), ..Default::default() }
    }

    /// Lays one part of a pull request screen out into a fresh 1000-wide document, after `setup`.
    fn lay(setup: impl FnOnce(&mut PullScreen), part: fn(&mut PullScreen, &crate::screens::Cx, &mut Doc, Col)) -> Doc {
        crate::theme::theme_init();
        let screen = pull_detail_new(&project(), 1, None, None);
        let mut doc = Doc::new();
        doc.begin(1000);
        screen
            .with_as::<PullScreen, _>(|s, cx| {
                setup(s);
                part(s, cx, &mut doc, col_make(0, 1000));
            })
            .expect("the screen is not busy");
        doc.end();
        doc
    }

    #[test]
    fn sidebar_checks_keep_counts_without_the_details_route() {
        let _f = ScreenFixture::new(routes(&[("GET", "/pulls/{pr}")]));
        let doc = lay(
            |s| {
                s.pr = Json::parse_str(
                    "{\"number\":1,\"state\":\"open\",\"checks\":{\"passed\":3,\"pending\":2,\"failed\":1,\"runs\":[{\"name\":\"CI\"}]}}",
                )
                .unwrap();
            },
            pull_sidebar::layout_sidebar,
        );
        let counts: Vec<_> = doc.items.iter().filter(|i| i.data.as_ref().is_some_and(|d| d.is::<CountsData>())).collect();
        assert_eq!(counts.len(), 1);
        let cd = counts[0].data.as_ref().unwrap().downcast_ref::<CountsData>().unwrap();
        assert_eq!((cd.passed, cd.pending, cd.failed), (3, 2, 1));
        assert_eq!(counts[0].action, 0);
        assert!(!counts[0].hand);
        assert!(find(&doc, "Checks").is_some());
        assert!(find(&doc, "Reviewers").is_some() && find(&doc, "No reviews").is_some());
        // Without the board's row there are no assignees or labels to show.
        assert!(find(&doc, "Assignees").is_none() && find(&doc, "Labels").is_none());
    }

    #[test]
    fn sidebar_without_checks_says_so() {
        let _f = ScreenFixture::new(routes(&[("GET", "/pulls/{pr}")]));
        let doc = lay(|s| s.pr = Json::parse_str("{\"number\":1,\"checks\":{\"runs\":[]}}").unwrap(), pull_sidebar::layout_sidebar);
        assert!(find(&doc, "No checks reported").is_some());
        assert!(!doc.items.iter().any(|i| i.data.as_ref().is_some_and(|d| d.is::<CountsData>())));
        // Unread, the pull request has no checks or reviewers section at all.
        let doc = lay(|_| {}, pull_sidebar::layout_sidebar);
        assert!(find(&doc, "Checks").is_none() && find(&doc, "Reviewers").is_none());
    }

    #[test]
    fn conversation_waits_for_every_list_then_says_when_empty() {
        let _f = ScreenFixture::new(routes(&[("GET", "/pulls/{pr}/comments"), ("GET", "/pulls/{pr}/reviews")]));
        let doc = lay(|_| {}, pull_conversation::layout_conversation);
        assert!(find(&doc, "Loading the conversation\u{2026}").is_some());
        let doc = lay(
            |s| {
                for feed in s.conv.iter_mut() {
                    feed.read = true;
                    feed.items = Some(Json::array());
                }
                assert_eq!(s.conv.len(), CONV_FEEDS);
                s.conv[0].error = Some("Comments refused".to_string());
            },
            pull_conversation::layout_conversation,
        );
        assert!(find(&doc, "Loading the conversation\u{2026}").is_none());
        assert!(find(&doc, "Comments refused").is_some());
        assert!(find(&doc, "No comments yet").is_some());
    }

    #[test]
    fn description_loads_then_falls_back_to_no_description() {
        let _f = ScreenFixture::new(routes(&[("GET", "/pulls/{pr}/description")]));
        let doc = lay(|_| {}, pull_conversation::layout_description);
        assert!(find(&doc, "Loading the description\u{2026}").is_some());
        let doc = lay(|s| s.pr = Json::parse_str("{\"number\":1,\"body\":\"  \"}").unwrap(), pull_conversation::layout_description);
        assert!(find(&doc, "No description provided.").is_some());
    }
}

#[test]
fn qa_evidence_offers_play_only_for_admin_and_downloads_on_click() {
    use crate::testing::{action, draw};

    for (permission, route_access, status) in [
        ("admin", Some("admin"), 200),
        ("admin", Some("admin"), 404),
        ("admin", None, 200),
        ("manage", Some("read"), 200),
        ("read", Some("admin"), 200),
    ] {
        let routes = route_access.into_iter().map(|access| route("GET", "/videos/{file}", access)).collect();
        let mut f = ScreenFixture::new(routes);
        f.set_permission(permission);
        let downloads = Arc::new(AtomicUsize::new(0));
        let wire = downloads.clone();
        f.wrap_transport(move |_, request| {
            assert_eq!(request.method, "GET");
            assert_eq!(request.url, "https://example.com/api/v1/videos/o__r/pr-1/01%20login.webm");
            assert!(request.body.is_empty());
            assert!(request.headers.iter().any(|(name, value)| *name == "Authorization" && value.starts_with("Bearer ")));
            wire.fetch_add(1, Ordering::Relaxed);
            let (media, body) = if status == 200 {
                ("video/webm", b"recording".as_slice())
            } else {
                ("application/json", br#"{"error":"Recording vanished"}"#.as_slice())
            };
            Ok(TransportResponse { status, content_type: Some(media.into()), retry_after: None, body: body.to_vec() })
        });
        let screen = crate::screens::pulls::pull_detail_new(&project(), 1, None, None);
        let pane = f.mount(&screen);
        with(&screen, |s, _| {
            s.pr = Json::parse_str(r#"{"number":1,"state":"open"}"#).unwrap();
            s.tab = PR_TAB_CONVERSATION;
            s.conv[CONV_COMMENTS].items = Some(Json::parse_str(r#"[
                {"author":"tester","body":"| Scenario | Evidence |\n| --- | --- |\n| Login | [▶ video](<https://example.com/api/v1/videos/o__r/pr-1/01%20login.webm>) |\n\n[another host](https://other.test/api/v1/videos/o__r/pr-1/other.webm)"}
            ]"#).unwrap());
        });
        let doc = draw(&screen);
        let plays: Vec<_> = doc.items.iter().filter(|it| it.action == ACT_CONV_VIDEO).collect();
        assert_eq!(downloads.load(Ordering::Relaxed), 0);
        if permission == "admin" && route_access.is_some() {
            assert_eq!(plays.len(), 1);
            assert!(plays[0].text.as_deref().is_some_and(|text| text.contains("01 login.webm")));
            action(&screen, ACT_CONV_VIDEO, plays[0].arg);
            f.pump(1);
            assert_eq!(downloads.load(Ordering::Relaxed), 1);
            let player = pane.top().expect("the player is on top");
            assert_eq!(player.id(), Some("recording:o__r/pr-1/01 login.webm"));
            assert!(player.flags().effective_visibility);
            let doc = draw(&player);
            if status == 404 {
                assert!(doc.items.iter().any(|item| item.text.as_deref().is_some_and(|text| text.contains("Recording vanished"))));
            }
        } else {
            assert!(plays.is_empty());
            action(&screen, ACT_CONV_VIDEO, 0);
            assert!(pane.top().is_none());
        }
        pane.set_root(None);
        screen.destroy();
    }
}

#[test]
fn the_pull_run_tab_waits_for_a_page_that_does_not_answer_yet() {
    use crate::project::run::retry::{Due, RETRY_FOR};
    use crate::testing::{action, click, draw, find};
    use crate::webview::{Navigation, Outcome, WebView, WebViewAccess};

    const SERVED: &str = "https://8080.preview.example/";
    const NOT_YET: &str = "The preview is not answering yet (530). Trying again\u{2026}";
    let mut f = ScreenFixture::new(vec![route("GET", "/sessions/{id}/preview", "read")]);
    f.set_permission("manage");
    // Neither the preview record nor the run itself is asked for.
    f.wrap_transport(|_, request| panic!("{} {}", request.method, request.url));
    let screen = crate::screens::pulls::pull_detail_new(&project(), 1, None, None);
    let pane = f.mount(&screen);
    with(&screen, |s, cx| {
        s.pr = Json::parse_str(r#"{"number":1,"state":"open"}"#).unwrap();
        s.run_session = Some("pull-run".into());
        s.run_url = Some(SERVED.into());
        let changed = crate::screens::pulls::pull_preview::web_changed(cx);
        s.web = Some(WebView::new(pane.hwnd(), SERVED, Some(&WebViewAccess::default()), changed));
        s.shown = true;
    });
    action(&screen, ACT_PR_TAB, PR_TAB_RUN as isize);
    let content = pane.content_rect();
    let place = || screen.with(|s, cx| s.place(cx, &content, 0)).unwrap();
    let ended = |status| {
        with(&screen, |s, _| {
            let outcome = Some(Outcome { status, ..Default::default() });
            s.web.as_ref().unwrap().set_navigation(Navigation {
                id: 1, asked: SERVED.into(), url: SERVED.into(), arrived: true, outcome, ..Default::default()
            });
        });
        let changed = with(&screen, |_, cx| crate::screens::pulls::pull_preview::web_changed(cx));
        changed();
    };
    place();
    ended(530);
    let doc = draw(&screen);
    assert!(find(&doc, NOT_YET).is_some());
    let open = find(&doc, "Open in your browser").unwrap();
    assert_eq!(doc.items[open].action, ACT_WEB_BROWSER);

    let tries = || with(&screen, |s, _| s.web.as_ref().unwrap().reopened());
    screen.with(|s, cx| s.timer(cx, TIMER_RUN_RETRY)).unwrap();
    assert_eq!(tries(), 1);

    // That try is loading when the time runs out: asking again replaces it.
    let end = std::time::Instant::now() + RETRY_FOR;
    assert_eq!(with(&screen, |s, _| s.retry.due(Some(std::time::Duration::from_secs(5)), end)), Due::GaveUp);
    assert!(find(&draw(&screen), "The preview did not answer in 2 minutes (530).").is_some());
    click(&screen, "\u{25B6} Try again");
    assert_eq!(tries(), 2);
    assert!(with(&screen, |s, _| !s.run_busy));
    assert!(find(&draw(&screen), NOT_YET).is_some());
    action(&screen, ACT_WEB_RELOAD, 0);
    screen.with(|s, cx| s.refresh(cx)).unwrap();
    assert_eq!(tries(), 4);

    // On another tab nothing is tried, nor given up; back on this one, it is tried at once.
    let now = std::time::Instant::now();
    with(&screen, |s, _| s.tab = PR_TAB_BODY);
    place();
    assert_eq!(with(&screen, |s, _| s.retry.due(None, now)), Due::Stop);
    with(&screen, |s, _| {
        let navigation = s.web.as_ref().unwrap().navigation();
        s.retry.note(Some(SERVED), navigation.as_ref(), now + RETRY_FOR * 2);
    });
    assert_eq!(tries(), 4);
    with(&screen, |s, _| s.tab = PR_TAB_RUN);
    place();
    assert_eq!(tries(), 5);
    assert!(find(&draw(&screen), NOT_YET).is_some());

    ended(200);
    assert!(find(&draw(&screen), NOT_YET).is_none());
    screen.destroy();
}
