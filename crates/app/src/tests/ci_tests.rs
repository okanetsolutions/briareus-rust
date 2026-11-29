//! Port of tests/app_ci_tests.c (fixtures from tests/fixtures/ci.h): CI/CD history reads its figures and pages of
//! runs within a pinned window, backs off per channel, retries only the failed page, and drops what a changed
//! connection or device may no longer see.

use crate::common::now_seconds;
use crate::screens::ci::internal::{CI_CLEAR, CI_DAYS, CI_KIND, CI_MORE, CI_POLL, CI_REFRESH, CI_RETRY};
use crate::screens::ci::{self, CiScreen};
use crate::screens::{Cx, Screen, ScreenRef};
use crate::store::with_store;
use crate::testing::{self, ScreenFixture};
use briareus_core::api::TransportResponse;
use briareus_core::json::Json;
use briareus_core::models::Route;
use std::cell::Cell;
use std::sync::{Arc, Mutex, MutexGuard};

const CI_STATS_FIXTURE: &str = concat!(
    "{\"totals\":{\"total\":12,\"pending\":2,\"succeeded\":8,\"failed\":2,\"successRate\":0.8,\"avgDurationMs\":12400},",
    "\"daily\":[{\"day\":\"2026-10-30\",\"total\":12,\"succeeded\":8,\"failed\":2,\"successRate\":0.8,\"avgDurationMs\":12400}],",
    "\"repositories\":[{\"repo\":\"example/synthetic\",\"total\":12,\"succeeded\":8,\"failed\":2,\"successRate\":0.8,\"avgDurationMs\":12400}],",
    "\"checks\":[{\"name\":\"Build and regression tests\",\"app\":\"GitHub Actions\",\"total\":12,\"succeeded\":8,\"failed\":2,\"successRate\":0.8,\"avgDurationMs\":12400}]}"
);
const CI_RUNS_FIXTURE: &str = "{\"runs\":[{\"id\":\"123\",\"name\":\"Build and regression tests\",\"repo\":\"example/synthetic\",\"branch\":\"feature/synthetic\",\"status\":\"completed\",\"conclusion\":\"failure\",\"durationMs\":12400,\"headSha\":\"abcdef123456\",\"runAt\":1793188800000,\"url\":\"https://github.com/example/synthetic/actions/runs/123\"}],\"nextOffset\":50,\"truncated\":false}";
const SECOND_PAGE: &str = "{\"runs\":[{\"id\":\"second\",\"name\":\"Synthetic second page\",\"repo\":\"example/synthetic\",\"status\":\"queued\"}],\"nextOffset\":100}";
const SECOND_LAST_PAGE: &str = "{\"runs\":[{\"id\":\"second\",\"name\":\"Synthetic second page\",\"repo\":\"example/synthetic\",\"status\":\"queued\"}],\"nextOffset\":null}";

/// What the C test's own transport answers and counts, per channel (0 the figures, 1 the runs).
struct Channels {
    queries: [String; 2],
    calls: [usize; 2],
    statuses: [i32; 2],
    answers: [String; 2],
    block_runs: bool,
}

struct T {
    s: ScreenRef,
    ch: Arc<Mutex<Channels>>,
    f: ScreenFixture,
}

thread_local! {
    static CLOCK_NOW: Cell<i64> = const { Cell::new(0) };
}
fn fake_clock() -> i64 {
    CLOCK_NOW.with(Cell::get)
}
fn advance(seconds: i64) {
    CLOCK_NOW.with(|c| c.set(c.get() + seconds));
}

fn setup() -> T {
    let route = |path: &str| Route { method: "GET".into(), path: path.into(), access: "read".into() };
    let mut f = ScreenFixture::new(vec![route("/stats/ci"), route("/ci/runs")]);
    f.set_permission("read");
    let ch = Arc::new(Mutex::new(Channels {
        queries: Default::default(),
        calls: [0; 2],
        statuses: [200; 2],
        answers: [CI_STATS_FIXTURE.to_string(), CI_RUNS_FIXTURE.to_string()],
        block_runs: false,
    }));
    let shared = ch.clone();
    f.wrap_transport(move |t, r| {
        assert_eq!(r.method, "GET");
        let c = usize::from(r.url.contains("/ci/runs?"));
        let block = {
            let mut state = shared.lock().unwrap();
            state.queries[c] = r.url.to_string();
            state.calls[c] += 1;
            t.state().block_read || (c == 1 && state.block_runs)
        };
        if block {
            t.entered.set();
            t.resume.wait(10000);
        }
        let state = shared.lock().unwrap();
        let status = state.statuses[c];
        Ok(TransportResponse {
            status,
            content_type: Some("application/json".to_string()),
            retry_after: (status == 429).then(|| "120".to_string()),
            body: state.answers[c].as_bytes().to_vec(),
        })
    });
    let s = ci::new();
    f.mount(&s);
    T { s, ch, f }
}

impl T {
    fn with<R>(&self, f: impl FnOnce(&mut CiScreen, &Cx) -> R) -> R {
        self.s.with_as::<CiScreen, _>(f).expect("the screen is not busy")
    }
    fn ch(&self) -> MutexGuard<'_, Channels> {
        self.ch.lock().unwrap()
    }
    fn calls(&self, c: usize) -> usize {
        self.ch().calls[c]
    }
    fn query(&self, c: usize) -> String {
        self.ch().queries[c].clone()
    }
    fn visible(&self, shown: bool) {
        self.with(|s, cx| s.visible(cx, shown));
    }
    fn timer(&self) {
        self.with(|s, cx| s.timer(cx, CI_POLL));
    }
    fn activated(&self) {
        self.with(|s, cx| s.activated(cx, true));
    }
    fn refresh(&self) {
        self.with(|s, cx| s.refresh(cx));
    }
    fn act(&self, id: i32, arg: isize) {
        testing::action(&self.s, id, arg);
    }
    #[track_caller]
    fn pump(&self, n: usize) {
        self.f.pump(n);
    }
    fn load(&self) {
        self.visible(true);
        self.pump(2);
    }
    fn use_fake_clock(&self) {
        CLOCK_NOW.with(|c| c.set(1793188800));
        self.with(|s, _| s.clock = Some(fake_clock));
    }
    fn runs_count(&self) -> Option<usize> {
        self.with(|s, _| s.runs.as_ref().map(Json::count))
    }
    fn window(&self) -> Json {
        self.with(|s, _| s.window.clone().unwrap_or_default())
    }
    fn span(&self) -> f64 {
        let w = self.window();
        w.get("until").num_or(0.0) - w.get("since").num_or(0.0)
    }
    #[track_caller]
    fn wait_entered(&self) {
        assert!(self.f.entered().wait(10000), "a blocked read entered the transport");
    }
    fn reset_events(&self) {
        self.f.entered().reset();
        self.f.resume().reset();
    }
    fn cleanup(self) {
        self.s.destroy();
    }
}

#[test]
fn ci_read_only_history_and_fixed_paging() {
    let t = setup();
    t.with(|s, _| {
        s.repo = Some("acme/shop".into());
        s.branch = Some("feature/a b".into());
    });
    t.load();
    assert!(t.with(|s, _| s.stats.is_some()));
    assert_eq!(t.runs_count(), Some(1));
    assert_eq!(t.with(|s, _| s.offset), 50);
    assert!(t.query(0).contains("/stats/ci?"));
    assert!(t.query(1).contains("/ci/runs?"));
    assert!(t.query(0).contains("repo=acme%2Fshop"));
    assert!(t.query(0).contains("branch=feature%2Fa%20b"));
    assert!(t.query(1).contains("kind=check_run"));
    assert!(t.query(1).contains("limit=50"));
    let window = t.window();
    t.ch().answers[1] = "{\"runs\":[],\"nextOffset\":null,\"truncated\":true}".into();
    t.act(CI_MORE, 0);
    t.pump(1);
    assert!(window.equal(&t.window()));
    assert!(t.query(1).contains("offset=50"));
    assert_eq!(t.with(|s, _| s.offset), -1);
    assert!(t.with(|s, _| s.truncated));
    assert_eq!(t.runs_count(), Some(1));
    assert_eq!(t.calls(0), 1);
    t.timer();
    t.pump(1);
    assert!(window.equal(&t.window()));
    assert_eq!(t.runs_count(), Some(1));
    assert_eq!(t.calls(1), 2);
    t.activated();
    assert!(t.with(|s, _| s.reads[0].is_none() && s.reads[1].is_none()));
    let doc = testing::draw(&t.s);
    assert!(testing::find(&doc, "Open on GitHub").is_some());
    let old = t.with(|s, _| s.action_first);
    t.act(CI_DAYS, 7);
    t.pump(2);
    assert_eq!(t.with(|s, _| s.days), 7);
    assert!(old < t.with(|s, _| s.action_first));
    assert_eq!(t.runs_count(), Some(0));
    t.act(CI_KIND, 1);
    t.pump(2);
    assert!(t.query(0).contains("kind=status"));
    t.cleanup();
}

#[test]
fn ci_failure_backoff_and_capabilities() {
    let t = setup();
    t.ch().statuses[1] = 429;
    t.load();
    assert!(t.with(|s, _| s.stats.is_some() && s.runs.is_none()));
    assert!(t.with(|s, _| s.retry[1]) >= now_seconds() as f64 + 119.0);
    assert!(t.with(|s, _| s.errors[1].is_some()));
    t.refresh();
    assert_eq!(t.calls(0), 1);
    assert_eq!(t.calls(1), 1);
    t.act(CI_DAYS, 90);
    assert!(t.with(|s, _| s.stats.is_none() && s.reads[0].is_none() && s.window.is_none()));
    t.timer();
    assert_eq!(t.calls(0), 1);
    assert!(t.with(|s, _| s.reads[0].is_none()));
    t.with(|s, _| s.retry[1] = 0.0);
    t.ch().statuses[1] = 200;
    t.ch().answers[0] = "{}".into();
    t.refresh();
    t.pump(2);
    assert!(t.with(|s, _| s.stats.is_none() && s.errors[0].is_some() && s.runs.is_some()));
    assert_eq!(t.span(), 7776000000.0);
    t.with(|s, _| s.retry[0] = 0.0);
    t.ch().answers[0] = CI_STATS_FIXTURE.into();
    t.ch().statuses[1] = 403;
    t.refresh();
    t.pump(2);
    assert!(t.with(|s, _| s.stats.is_some() && s.runs.is_none()));
    with_store(|st| st.routes.truncate(1));
    t.with(|s, _| s.retry[1] = 0.0);
    t.refresh();
    t.pump(1);
    assert_eq!(t.calls(1), 3);
    let doc = testing::draw(&t.s);
    assert!(testing::find(&doc, "This connection does not offer run history.").is_some());
    t.f.set_permission("unknown");
    t.timer();
    assert!(t.with(|s, _| s.stats.is_none()));
    assert!(!t.with(|s, _| s.poller.running));
    t.cleanup();
}

#[test]
fn ci_cancellation_and_identity() {
    let t = setup();
    t.f.state().block_read = true;
    t.visible(true);
    t.wait_entered();
    let serials = t.with(|s, _| s.serials);
    t.refresh();
    assert_eq!(t.with(|s, _| s.serials), serials);
    assert!(t.with(|s, _| s.reads[0].is_some() && s.reads[1].is_some()));
    t.f.set_permission("admin");
    t.f.resume().set();
    t.pump(2);
    assert!(t.with(|s, _| s.stats.is_none() && s.runs.is_none()));
    t.f.set_permission("read");
    t.reset_events();
    t.refresh();
    t.wait_entered();
    with_store(|st| st.client = None);
    t.f.resume().set();
    t.pump(2);
    assert!(t.with(|s, _| s.stats.is_none() && s.runs.is_none()));
    let client = t.f.client.clone();
    with_store(|st| st.client = Some(client));
    t.reset_events();
    t.refresh();
    t.wait_entered();
    t.visible(false);
    t.f.resume().set();
    t.pump(2);
    assert!(t.with(|s, _| s.stats.is_none() && s.runs.is_none()));
    t.reset_events();
    t.visible(true);
    t.wait_entered();
    t.s.destroy();
    t.f.resume().set();
    t.pump(2);
}

#[test]
fn ci_summary_first_cancellation_resumes_initial_runs_on_reveal() {
    let t = setup();
    t.use_fake_clock();
    t.ch().block_runs = true;
    t.with(|s, _| {
        s.repo = Some("example/synthetic".into());
        s.branch = Some("feature/a b".into());
    });
    t.visible(true);
    t.wait_entered();
    t.pump(1);
    assert!(t.with(|s, _| s.stats.is_some() && s.runs.is_none() && s.reads[1].is_some()));
    let window = t.window();
    let query = t.query(1);
    t.visible(false);
    assert!(!t.with(|s, _| s.poller.running));
    assert!(t.with(|s, _| s.reads[1].is_none()));
    t.f.resume().set();
    t.pump(1);
    assert!(t.with(|s, _| s.runs.is_none()));
    advance(3600);
    t.timer();
    t.activated();
    assert_eq!(t.calls(1), 1);
    assert!(t.with(|s, _| s.reads[0].is_none() && s.reads[1].is_none()));
    t.reset_events();
    t.visible(true);
    t.wait_entered();
    assert!(t.with(|s, _| s.reads[1].is_some() && s.reads[0].is_none()));
    assert_eq!(t.with(|s, _| s.requested_offset), 0);
    assert_eq!(t.query(1), query);
    assert!(t.window().equal(&window));
    let pending = t.with(|s, _| s.serials[1]);
    t.activated();
    t.timer();
    t.activated();
    assert_eq!(t.with(|s, _| s.serials[1]), pending);
    assert!(t.with(|s, _| s.reads[1].is_some()));
    assert_eq!(t.calls(1), 2);
    t.pump(1); // Summary polling must not replace or duplicate the pending first page.
    t.f.resume().set();
    t.pump(1);
    assert_eq!(t.runs_count(), Some(1));
    assert!(t.window().equal(&window));
    assert!(t.with(|s, _| s.errors[1].is_none()));
    t.cleanup();
}

#[test]
fn ci_initial_run_retry_after_recovers_on_reveal_activation_and_poll() {
    // Each supported lifecycle entry must recover independently after the exact Retry-After deadline.
    for entry in 0..3 {
        let t = setup();
        t.use_fake_clock();
        t.ch().statuses[1] = 429;
        t.load();
        assert!(t.with(|s, _| s.stats.is_some() && s.runs.is_none() && s.errors[1].is_some()));
        assert_eq!(t.with(|s, _| s.retry[1]), 1793188920.0);
        let window = t.window();
        let query = t.query(1);
        advance(119);
        t.visible(false);
        t.visible(true);
        t.activated();
        assert!(t.with(|s, _| s.reads[1].is_none()));
        t.timer();
        t.pump(1);
        assert_eq!(t.calls(1), 1);
        assert!(t.with(|s, _| s.reads[1].is_none()));
        assert!(t.window().equal(&window));
        {
            let mut c = t.ch();
            c.statuses[1] = 200;
            c.block_runs = true;
            if entry == 2 {
                c.answers[1] = "{\"runs\":[],\"nextOffset\":null}".into();
            }
        }
        advance(1);
        match entry {
            0 => {
                t.visible(false);
                t.visible(true);
            }
            1 => t.activated(),
            _ => t.timer(),
        }
        t.wait_entered();
        assert!(t.with(|s, _| s.reads[1].is_some()));
        assert_eq!(t.with(|s, _| s.requested_offset), 0);
        assert_eq!(t.query(1), query);
        let pending = t.with(|s, _| s.serials[1]);
        t.activated();
        t.timer();
        assert_eq!(t.with(|s, _| s.serials[1]), pending);
        assert!(t.with(|s, _| s.reads[1].is_some()));
        assert_eq!(t.calls(1), 2);
        t.pump(1);
        t.f.resume().set();
        t.pump(1);
        assert!(t.with(|s, _| s.errors[1].is_none()));
        assert_eq!(t.runs_count(), Some(if entry == 2 { 0 } else { 1 }));
        assert!(t.window().equal(&window));
        t.timer();
        t.pump(1);
        assert_eq!(t.calls(1), 2);
        t.cleanup();
    }
}

#[test]
fn ci_summary_polling_and_resume_retain_multiple_pages() {
    let t = setup();
    t.use_fake_clock();
    t.load();
    t.ch().answers[1] = SECOND_PAGE.into();
    t.act(CI_MORE, 0);
    t.pump(1);
    assert_eq!(t.runs_count(), Some(2));
    assert_eq!(t.with(|s, _| s.offset), 100);
    let window = t.window();
    let snapshot = t.with(|s, _| s.runs.clone().unwrap());
    for _ in 0..3 {
        advance(60);
        t.timer();
        t.pump(1);
        assert!(t.window().equal(&window));
        assert!(t.with(|s, _| s.runs.as_ref().unwrap().equal(&snapshot)));
        assert_eq!(t.with(|s, _| s.offset), 100);
    }
    assert_eq!(t.calls(1), 2);
    t.ch().block_runs = true;
    t.act(CI_MORE, 0);
    t.wait_entered();
    assert_eq!(t.with(|s, _| s.requested_offset), 100);
    t.visible(false);
    t.f.resume().set();
    t.pump(1);
    advance(60);
    t.visible(true);
    t.activated();
    assert!(t.with(|s, _| s.reads[1].is_none()));
    assert_eq!(t.calls(1), 3);
    assert_eq!(t.with(|s, _| s.offset), 100);
    t.timer();
    t.pump(1);
    assert!(t.with(|s, _| s.runs.as_ref().unwrap().equal(&snapshot)));
    assert!(t.window().equal(&window));
    assert_eq!(t.calls(1), 3);
    // Only the explicit control starts a new window and replaces loaded pages.
    {
        let mut c = t.ch();
        c.block_runs = false;
        c.answers[1] = CI_RUNS_FIXTURE.into();
    }
    t.act(CI_REFRESH, 0);
    t.pump(2);
    assert!(!t.window().equal(&window));
    assert_eq!(t.runs_count(), Some(1));
    assert_eq!(t.with(|s, _| s.offset), 50);
    t.cleanup();
}

#[test]
fn ci_retry_reads_only_the_failed_page_of_runs() {
    let t = setup();
    t.use_fake_clock();
    t.load();
    let window = t.window();
    t.ch().statuses[1] = 429;
    t.act(CI_MORE, 0);
    t.pump(1);
    assert!(t.with(|s, _| s.errors[1].is_some()));
    assert_eq!(t.runs_count(), Some(1));
    assert_eq!(t.with(|s, _| s.offset), 50);
    assert_eq!(t.with(|s, _| s.retry_page()), 50);
    // Load more gives way to Retry, which waits for the Retry-After deadline.
    advance(120);
    t.act(CI_MORE, 0);
    assert!(t.with(|s, _| s.reads[1].is_none()));
    assert_eq!(t.calls(1), 2);
    advance(-1);
    t.act(CI_RETRY, 0);
    assert!(t.with(|s, _| s.reads[1].is_none()));
    assert_eq!(t.calls(1), 2);
    {
        let mut c = t.ch();
        c.statuses[1] = 200;
        c.block_runs = true;
        c.answers[1] = SECOND_LAST_PAGE.into();
    }
    advance(1);
    t.act(CI_RETRY, 0);
    t.wait_entered();
    assert!(t.with(|s, _| s.reads[1].is_some() && s.errors[1].is_none()));
    assert_eq!(t.with(|s, _| s.retry_page()), -1);
    assert!(t.query(1).contains("offset=50"));
    t.f.resume().set();
    t.pump(1);
    t.ch().block_runs = false;
    assert_eq!(t.runs_count(), Some(2));
    assert_eq!(t.with(|s, _| s.offset), -1);
    assert!(t.with(|s, _| s.errors[1].is_none()));
    assert!(t.window().equal(&window));
    assert_eq!(t.calls(0), 1);
    assert_eq!(t.calls(1), 3);
    // A failed first page for a new filter lists none of the previous window's runs, and Retry reads that page alone.
    t.ch().statuses[1] = 500;
    t.act(CI_KIND, 1);
    t.pump(2);
    assert!(t.with(|s, _| s.stats.is_some() && s.runs.is_none() && s.errors[1].is_some()));
    assert_eq!(t.with(|s, _| s.retry_page()), 0);
    {
        let mut c = t.ch();
        c.statuses[1] = 200;
        c.answers[1] = CI_RUNS_FIXTURE.into();
    }
    advance(60);
    t.act(CI_RETRY, 0);
    t.pump(1);
    assert_eq!(t.calls(0), 2);
    assert_eq!(t.calls(1), 5);
    assert!(t.query(1).contains("offset=0"));
    assert_eq!(t.runs_count(), Some(1));
    assert_eq!(t.with(|s, _| s.offset), 50);
    assert!(t.with(|s, _| s.errors[1].is_none()));
    let doc = testing::draw(&t.s);
    assert!(testing::find(&doc, "Load more").is_some());
    t.cleanup();
}

#[test]
fn ci_clear_filters_keeps_a_longer_window() {
    let t = setup();
    t.ch().answers[0] = "{\"totals\":{\"total\":0},\"daily\":[],\"repositories\":[],\"checks\":[]}".into();
    t.with(|s, _| {
        s.repo = Some("acme/shop".into());
        s.branch = Some("main".into());
        s.days = 7;
        s.statuses = true;
    });
    t.load();
    let doc = testing::draw(&t.s);
    assert!(testing::find(&doc, "Clear filters").is_some());
    t.act(CI_CLEAR, 0);
    t.pump(2);
    assert_eq!(t.with(|s, _| s.days), 30);
    assert!(t.with(|s, _| !s.statuses && s.repo.is_none() && s.branch.is_none()));
    assert!(!t.query(0).contains("repo="));
    assert!(!t.query(0).contains("branch="));
    assert!(t.query(0).contains("kind=check_run"));
    assert_eq!(t.span(), 2592000000.0);
    // The default filter has nothing to clear.
    t.act(CI_CLEAR, 0);
    assert_eq!(t.calls(0), 2);
    assert!(t.with(|s, _| s.reads[0].is_none()));
    t.act(CI_DAYS, 90);
    t.pump(2);
    t.with(|s, _| s.repo = Some("acme/shop".into()));
    t.act(CI_CLEAR, 0);
    t.pump(2);
    assert_eq!(t.with(|s, _| s.days), 90);
    assert!(t.with(|s, _| s.repo.is_none()));
    assert_eq!(t.calls(0), 4);
    assert_eq!(t.span(), 7776000000.0);
    t.cleanup();
}
