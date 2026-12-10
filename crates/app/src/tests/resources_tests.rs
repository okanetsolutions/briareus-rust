//! Port of tests/app_resources_tests.c: a session's Resources over a transport whose every read has its own gate
//! (`Steps`), so each completion is released, and pumped, one at a time.

use crate::detached;
use crate::doc::Doc;
use crate::screens::resources::internal::{Channel, RESOURCES_POLL, ResourcesScreen};
use crate::screens::resources::{self, current, retry_until};
use crate::screens::{HeaderInfo, ScreenRef};
use crate::store::with_store;
use crate::testing::{Event, ScreenFixture, draw, find};
use briareus_core::api::{ApiClient, ServerAddress, TransportRequest, TransportResponse};
use briareus_core::cache::DiskCache;
use briareus_core::credentials::{credentials_read, credentials_remove, credentials_save};
use briareus_core::json::Json;
use briareus_core::models::{Device, Route, Session};
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{
    DestroyWindow, GA_ROOT, GetAncestor, SW_HIDE, SW_MINIMIZE, SW_RESTORE, SW_SHOWNOACTIVATE, ShowWindow,
};

pub(super) const STEPS: usize = 12;

// Swift #133 StatsLogicTests session fixture, with the server's epoch-ms and nested-role contract.
pub(super) const SESSION_STATS_FIXTURE: &str = concat!(
    r#"{"host":{"cpus":4,"memoryBytes":8000,"freeMemoryBytes":2000,"loadAverage":[1.5,1,0.5],"intervalMs":5000},"#,
    r#""stats":{"sessionId":"s1","at":1000,"cpuPercent":200,"memoryBytes":4000,"processes":5,"#,
    r#""roles":{"browser":{"cpuPercent":null,"memoryBytes":1000,"processes":2},"agent":{"cpuPercent":150,"memoryBytes":3000,"processes":3}},"#,
    r#""disk":{"bytes":2048,"measuredAt":900}},"#,
    r#""history":[{"at":1000,"cpuPercent":null,"memoryBytes":10,"processes":1},{"at":2000,"cpuPercent":50,"memoryBytes":20,"processes":1},{"at":0}]}"#
);

const DEFAULT_URL: &str = "https://example.com/api/v1/sessions/s1/stats";

// MARK: - Gated transport

/// One read's answer (C `Step` without its events).
pub(super) struct Answer {
    pub answer: String,
    pub retry: Option<String>,
    pub url: Option<String>,
    pub status: i32,
}

/// One read's gate: the transport sets `entered` and waits for `release`.
pub(super) struct Step {
    pub entered: Event,
    pub release: Event,
    pub answer: Mutex<Answer>,
}

/// A sequence of gated reads (C `Fixture.steps` and `calls`).
pub(super) struct Steps {
    pub steps: Vec<Step>,
    pub calls: AtomicUsize,
    pub errors: Mutex<Vec<String>>,
}

impl Steps {
    pub(super) fn new(answer: &str) -> Arc<Steps> {
        let steps = (0..STEPS)
            .map(|_| Step {
                entered: Event::new(),
                release: Event::new(),
                answer: Mutex::new(Answer { answer: answer.to_string(), retry: None, url: None, status: 200 }),
            })
            .collect();
        Arc::new(Steps { steps, calls: AtomicUsize::new(0), errors: Mutex::new(Vec::new()) })
    }
    pub(super) fn set(&self, i: usize, f: impl FnOnce(&mut Answer)) {
        f(&mut self.steps[i].answer.lock().unwrap());
    }
    fn error(&self, text: String) {
        self.errors.lock().unwrap().push(text);
    }
    /// C `transport`: the next step's answer once it is released.
    pub(super) fn serve(&self, r: &TransportRequest<'_>, default_url: &str) -> Result<TransportResponse, Option<String>> {
        let index = self.calls.fetch_add(1, Ordering::SeqCst);
        if r.method != "GET" {
            self.error(format!("method {}", r.method));
        }
        let Some(step) = self.steps.get(index) else {
            self.error(format!("read {index} beyond the steps"));
            return Err(None);
        };
        let expected = step.answer.lock().unwrap().url.clone().unwrap_or_else(|| default_url.to_string());
        if r.url != expected {
            self.error(format!("read {index} went to {} instead of {expected}", r.url));
        }
        // Each read has its own completion gate: later reads never consume an old completion.
        step.entered.set();
        if !step.release.wait(10000) {
            self.error(format!("read {index} was never released"));
        }
        let a = step.answer.lock().unwrap();
        Ok(TransportResponse {
            status: a.status,
            content_type: Some("application/json".to_string()),
            retry_after: a.retry.clone(),
            body: a.answer.as_bytes().to_vec(),
        })
    }
    pub(super) fn release_all(&self) {
        for step in &self.steps {
            step.release.set();
        }
    }
    pub(super) fn check(&self) {
        let errors = self.errors.lock().unwrap();
        assert!(errors.is_empty(), "transport: {errors:?}");
    }
}

pub(super) fn route(path: &str) -> Route {
    Route { method: "GET".into(), path: path.into(), access: "read".into() }
}

// MARK: - Screen helpers

pub(super) fn ch(s: &ScreenRef) -> Channel {
    s.with_as::<ResourcesScreen, _>(|s, _| s.ch.clone()).expect("a Resources screen")
}
pub(super) fn visible(s: &ScreenRef, shown: bool) {
    s.with(|s, cx| s.visible(cx, shown)).expect("the screen is not busy");
}
pub(super) fn refresh(s: &ScreenRef) {
    s.with(|s, cx| s.refresh(cx)).expect("the screen is not busy");
}
pub(super) fn timer(s: &ScreenRef, id: usize) {
    s.with(|s, cx| s.timer(cx, id)).expect("the screen is not busy");
}
pub(super) fn header(s: &ScreenRef) -> HeaderInfo {
    let mut info = HeaderInfo::default();
    s.with(|s, cx| s.header(cx, &mut info)).expect("the screen is not busy");
    info
}
/// The pending read's identity, to tell one read from another.
pub(super) fn read_id(c: &Channel) -> Option<*const std::cell::Cell<bool>> {
    c.borrow().read.as_ref().map(|t| Rc::as_ptr(&t.cancelled))
}
pub(super) fn has_read(c: &Channel) -> bool {
    c.borrow().read.is_some()
}
pub(super) fn expire(c: &Channel) {
    let key = c.borrow().retry_key.clone();
    let now = resources::now();
    with_store(|s| {
        if let Some(entry) = s.resources_retries.get_mut(&key) {
            entry.set_num("until", now - 1.0);
        }
    });
}
pub(super) fn until(c: &Channel) -> f64 {
    retry_until(&c.borrow())
}
pub(super) fn is_current(c: &Channel) -> bool {
    current(&c.borrow())
}
pub(super) fn root_window(pane: &crate::pane::Pane) -> HWND {
    // SAFETY: a plain query of a pane window.
    unsafe { GetAncestor(pane.hwnd(), GA_ROOT) }
}
pub(super) fn show_window(hwnd: HWND, cmd: windows::Win32::UI::WindowsAndMessaging::SHOW_WINDOW_CMD) {
    // SAFETY: a window this test opened.
    unsafe {
        let _ = ShowWindow(hwnd, cmd);
    }
}
pub(super) fn destroy_window(hwnd: HWND) {
    // SAFETY: a window this test opened.
    unsafe {
        let _ = DestroyWindow(hwnd);
    }
}
/// A temporary response cache for the store.
pub(super) fn temp_cache(name: &str) -> Arc<DiskCache> {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("briareus-{name}-{}-{n}", std::process::id()));
    let cache = Arc::new(DiskCache::new(dir));
    with_store(|s| s.cache = Some(cache.clone()));
    cache
}
pub(super) fn swap_client(client: Option<Arc<ApiClient>>) -> Option<Arc<ApiClient>> {
    with_store(|s| std::mem::replace(&mut s.client, client))
}
pub(super) fn other_client(origin: &str, token: &str) -> Arc<ApiClient> {
    Arc::new(ApiClient::new(&ServerAddress::parse(origin).unwrap(), token).unwrap())
}

// MARK: - Fixture

/// C `Fixture`: a read device on the session stats route, with gated reads.
struct Fx {
    f: ScreenFixture,
    steps: Arc<Steps>,
}

impl Fx {
    /// C `init`.
    fn new() -> Fx {
        let f = ScreenFixture::new(vec![route("/sessions/{sessionId}/stats")]);
        f.set_permission("read");
        let steps = Steps::new(SESSION_STATS_FIXTURE);
        let served = steps.clone();
        f.wrap_transport(move |_, r| served.serve(r, DEFAULT_URL));
        Fx { f, steps }
    }
    fn set(&self, i: usize, f: impl FnOnce(&mut Answer)) {
        self.steps.set(i, f);
    }
    fn entered(&self, i: usize) {
        assert!(self.steps.steps[i].entered.wait(10000), "read {i} never entered");
    }
    #[track_caller]
    fn complete(&self, i: usize) {
        self.entered(i);
        self.steps.steps[i].release.set();
        self.f.pump(1);
    }
    fn calls(&self) -> usize {
        self.steps.calls.load(Ordering::SeqCst)
    }
    /// C `create`.
    fn create(&mut self, id: &str) -> ScreenRef {
        let mut raw = Json::object();
        raw.set_str("id", Some(id));
        raw.set_str("repo", Some("one/repo"));
        raw.set_str("status", Some("idle"));
        raw.set_str("title", Some("Named session"));
        let s = resources::new(&Session { raw });
        match &self.f.pane {
            Some(pane) => s.set_pane(Some(pane)),
            None => {
                self.f.mount(&s);
            }
        }
        s
    }
    fn pane(&self) -> crate::pane::Pane {
        self.f.pane.clone().expect("mounted")
    }
}

impl Drop for Fx {
    /// C `clear`.
    fn drop(&mut self) {
        self.steps.release_all();
        with_store(|s| s.resources_retries = Json::Null);
        if !std::thread::panicking() {
            self.steps.check();
        }
    }
}

// MARK: - Tests

#[test]
fn header_action_honors_capability_and_read_token() {
    // The gating Resources applies itself, and that it opens and reads in a detached window; the conversation's
    // header item is `conversation_resources_item_is_gated_and_opens_resources`.
    let mut f = Fx::new();
    let s = f.create("s1");
    let routes = with_store(|st| std::mem::take(&mut st.routes));
    assert!(header(&s).buttons.is_empty());
    assert!(find(&draw(&s), "Resources unavailable").is_some());
    with_store(|st| st.routes = routes);
    f.f.set_permission("unknown");
    assert!(header(&s).buttons.is_empty());
    f.f.set_permission("read");
    let info = header(&s);
    assert_eq!(info.title, "Resources");
    assert_eq!(info.subtitle, "Named session · s1");
    assert_eq!(info.buttons.len(), 1);
    let window = detached::open(s.clone(), None, false).expect("a detached window");
    f.complete(0);
    let c = ch(&s);
    assert_eq!(c.borrow().session.id(), "s1");
    assert!(c.borrow().loaded);
    assert_eq!(f.calls(), 1);
    destroy_window(root_window(&window));
}

/// C `gating_and_navigation`: the conversation's Resources item, gated again when the catalog or token changes, opens
/// the session's Resources over it, which reads while the conversation's own poll rests.
#[test]
fn conversation_resources_item_is_gated_and_opens_resources() {
    use crate::screens::conversation::{self, ACT_MENU_ITEM, ConversationScreen, MENU_RESOURCES};
    let f = Fx::new();
    let mut raw = Json::object();
    raw.set_str("id", Some("s1"));
    raw.set_str("repo", Some("one/repo"));
    raw.set_str("status", Some("idle"));
    let conversation = conversation::new(&Session { raw });
    let window = detached::open(conversation.clone(), None, false).expect("a detached window");
    let resource = ACT_MENU_ITEM + MENU_RESOURCES;
    assert!(header(&conversation).buttons.iter().any(|b| b.action == resource));
    let act = |s: &ScreenRef| s.with(|s, cx| s.action(cx, resource, 0, windows::Win32::Foundation::POINT::default())).expect("not busy");
    // A stale action is gated again after the catalog or token changes.
    let routes = with_store(|st| std::mem::take(&mut st.routes));
    act(&conversation);
    assert_eq!(window.top().as_ref(), Some(&conversation));
    assert!(header(&conversation).buttons.iter().all(|b| b.action != resource));
    with_store(|st| st.routes = routes);
    f.f.set_permission("unknown");
    act(&conversation);
    assert_eq!(window.top().as_ref(), Some(&conversation));
    f.f.set_permission("read");
    act(&conversation);
    let s = window.top().expect("a top screen");
    assert_ne!(s, conversation);
    f.complete(0);
    assert_eq!(ch(&s).borrow().session.id(), "s1");
    assert!(ch(&s).borrow().loaded);
    assert!(!conversation.with_as::<ConversationScreen, _>(|c, _| c.poller.running).expect("the conversation"));
    window.pop();
    assert_eq!(window.top().as_ref(), Some(&conversation));
    assert_eq!(f.calls(), 1);
    destroy_window(root_window(&window));
}

#[test]
fn polling_coalesces_retains_stale_data_and_recovers_partial_and_closed_sessions() {
    let mut f = Fx::new();
    let s = f.create("s1");
    let r = ch(&s);
    assert_eq!(f.calls(), 0);
    refresh(&s);
    assert!(!has_read(&r));
    visible(&s, true);
    f.entered(0);
    let first = read_id(&r);
    refresh(&s);
    timer(&s, RESOURCES_POLL);
    assert_eq!(read_id(&r), first);
    assert_eq!(f.calls(), 1);
    f.complete(0);
    assert!(r.borrow().loaded && r.borrow().fresh);
    assert_eq!(r.borrow().poller.base_ms, 5000);
    draw(&s);
    f.set(1, |a| {
        a.status = 503;
        a.answer = r#"{"error":"sample temporarily unavailable"}"#.into();
    });
    timer(&s, RESOURCES_POLL);
    f.complete(1);
    assert!(r.borrow().loaded && !r.borrow().fresh);
    assert!(r.borrow().error.is_some());
    assert_eq!(r.borrow().reading.total.processes.value, 5.0);
    refresh(&s);
    assert!(!has_read(&r));
    expire(&r);
    f.set(2, |a| a.answer = r#"{"host":{"intervalMs":1000},"stats":{"sessionId":"s1","cpuPercent":0},"history":[]}"#.into());
    refresh(&s);
    f.complete(2);
    assert!(r.borrow().fresh);
    assert!(r.borrow().error.is_none());
    assert!(r.borrow().reading.total.cpu.present);
    assert!(!r.borrow().reading.total.memory.present);
    assert_eq!(r.borrow().poller.base_ms, 2000);
    draw(&s);
    f.set(3, |a| a.answer = r#"{"host":{},"stats":{"sessionId":"wrong"},"history":[]}"#.into());
    refresh(&s);
    f.complete(3);
    assert!(!r.borrow().fresh);
    assert!(r.borrow().reading.total.cpu.present);
    expire(&r);
    f.set(4, |a| a.answer = r#"{"host":{},"stats":null,"history":[]}"#.into());
    refresh(&s);
    f.complete(4);
    assert!(r.borrow().fresh);
    assert!(!r.borrow().reading.open);
    assert_eq!(r.borrow().reading.history.len(), 0);
    assert!(find(&draw(&s), "The session is not open.").is_some());
    // A not-open response keeps following: an idle/stopped session can later sample or reopen.
    timer(&s, RESOURCES_POLL);
    f.complete(5);
    assert!(r.borrow().reading.open);
    f.set(6, |a| a.status = 403);
    refresh(&s);
    f.complete(6);
    assert!(!r.borrow().loaded);
    assert!(r.borrow().reading.history.is_empty());
    assert!(!r.borrow().reading.open);
    expire(&r);
    refresh(&s);
    f.complete(7);
    assert!(r.borrow().loaded);
    // Session visibility refusals use 404, including access revoked on the same token.
    f.set(8, |a| a.status = 404);
    refresh(&s);
    f.complete(8);
    assert!(!r.borrow().loaded);
    assert!(!r.borrow().reading.total.memory.present);
    assert!(r.borrow().reading.history.is_empty());
    visible(&s, false);
    assert!(!r.borrow().poller.running);
    refresh(&s);
    assert!(!has_read(&r));
    s.destroy();
}

#[test]
fn retry_after_survives_refresh_hide_and_recreation() {
    let mut f = Fx::new();
    f.set(0, |a| {
        a.status = 429;
        a.retry = Some("3600".into());
        a.answer = r#"{"error":"slow down"}"#.into();
    });
    let s = f.create("s1");
    visible(&s, true);
    f.complete(0);
    let r = ch(&s);
    assert!(!r.borrow().loaded);
    assert!(r.borrow().error.is_some());
    assert!(until(&r) >= resources::now() + 3598.0);
    refresh(&s);
    timer(&s, RESOURCES_POLL);
    assert!(!has_read(&r));
    visible(&s, false);
    visible(&s, true);
    assert!(!has_read(&r));
    s.destroy();
    let s = f.create("s1");
    let r = ch(&s);
    visible(&s, true);
    refresh(&s);
    assert!(!has_read(&r));
    assert_eq!(f.calls(), 1);
    expire(&r);
    timer(&s, RESOURCES_POLL);
    f.complete(1);
    assert!(r.borrow().loaded && r.borrow().fresh);
    // A huge deadline stays intact while each timer wait remains representable.
    f.set(2, |a| {
        a.status = 503;
        a.retry = Some("3000000".into());
    });
    refresh(&s);
    f.complete(2);
    assert!(r.borrow().poller.base_ms > 2000000000);
    refresh(&s);
    assert!(!has_read(&r));
    s.destroy();
}

#[test]
fn cancelled_429_survives_navigation_with_client_and_permission_isolation() {
    let mut f = Fx::new();
    f.set(0, |a| {
        a.status = 429;
        a.retry = Some("3600".into());
    });
    let s = f.create("s1");
    visible(&s, true);
    f.entered(0);
    s.destroy(); // HTTP finishes after navigation has freed the UI owner.
    f.complete(0);
    let s = f.create("s1");
    let r = ch(&s);
    visible(&s, true);
    refresh(&s);
    timer(&s, RESOURCES_POLL);
    assert!(until(&r) >= resources::now() + 3598.0);
    assert!(!has_read(&r));
    assert!(!r.borrow().loaded);
    assert_eq!(f.calls(), 1);
    expire(&r);
    refresh(&s);
    f.entered(1);
    f.set(1, |a| {
        a.status = 429;
        a.retry = Some("3600".into());
    });
    s.destroy();
    f.f.set_permission("manage");
    f.complete(1);
    f.f.set_permission("read");
    let s = f.create("s1");
    let r = ch(&s);
    assert!(until(&r) < resources::now());
    visible(&s, true);
    f.entered(2);
    f.set(2, |a| {
        a.status = 429;
        a.retry = Some("3600".into());
    });
    s.destroy();
    let original = swap_client(None);
    f.complete(2);
    swap_client(original);
    let s = f.create("s1");
    let r = ch(&s);
    assert!(until(&r) < resources::now());
    visible(&s, true);
    f.complete(3);
    assert!(r.borrow().fresh);
    s.destroy();
}

#[test]
fn pane_hide_and_detached_minimize_stop_polling_and_resume_on_reveal() {
    let mut f = Fx::new();
    let s = f.create("s1");
    let r = ch(&s);
    let pane = f.pane();
    pane.show(false);
    pane.set_root(Some(s.clone()));
    assert!(!r.borrow().shown);
    assert!(!r.borrow().poller.running);
    assert!(!has_read(&r));
    pane.show(true);
    f.entered(0);
    pane.show(false);
    assert!(!r.borrow().shown);
    assert!(!r.borrow().poller.running);
    assert!(!has_read(&r));
    f.complete(0);
    assert!(!r.borrow().loaded);
    refresh(&s);
    timer(&s, RESOURCES_POLL);
    assert_eq!(f.calls(), 1);
    pane.show(true);
    f.complete(1);
    assert!(r.borrow().fresh);
    let window = detached::open(pane.take_root().expect("the root"), None, false).expect("a detached window");
    f.complete(2);
    let hwnd = root_window(&window);
    show_window(hwnd, SW_MINIMIZE);
    assert!(!r.borrow().shown);
    assert!(!r.borrow().poller.running);
    assert!(!r.borrow().fresh);
    refresh(&s);
    timer(&s, RESOURCES_POLL);
    assert!(!has_read(&r));
    assert_eq!(f.calls(), 3);
    show_window(hwnd, SW_RESTORE);
    f.complete(3);
    assert!(r.borrow().fresh);
    assert!(r.borrow().poller.running);
    show_window(hwnd, SW_HIDE);
    assert!(!r.borrow().shown);
    assert!(!r.borrow().poller.running);
    refresh(&s);
    assert!(!has_read(&r));
    assert_eq!(f.calls(), 4);
    show_window(hwnd, SW_SHOWNOACTIVATE);
    f.complete(4);
    assert!(r.borrow().fresh);
    destroy_window(hwnd);
}

#[test]
fn cancelled_403_and_404_clear_metrics_and_history_before_reveal_or_layout() {
    for status in [403, 404] {
        let mut f = Fx::new();
        let s = f.create("s1");
        let r = ch(&s);
        let pane = f.pane();
        pane.set_root(Some(s.clone()));
        f.complete(0);
        assert!(r.borrow().loaded);
        assert!(r.borrow().reading.total.memory.present);
        assert!(!r.borrow().reading.history.is_empty());
        f.set(1, |a| a.status = status);
        refresh(&s);
        f.entered(1);
        pane.show(false);
        assert!(!has_read(&r));
        f.complete(1);
        assert!(until(&r) > resources::now());
        pane.show(true);
        assert!(!r.borrow().loaded && !r.borrow().fresh);
        assert!(!r.borrow().reading.total.memory.present);
        assert!(r.borrow().reading.history.is_empty());
        assert!(!has_read(&r));
        assert_eq!(f.calls(), 2);
        draw(&s);
        assert!(!r.borrow().reading.open);
        expire(&r);
        refresh(&s);
        f.complete(2);
        assert!(r.borrow().loaded && r.borrow().fresh);
        assert!(!r.borrow().reading.history.is_empty());
        // A refusal arriving after reveal must also clear retained data.
        f.set(3, |a| a.status = status);
        refresh(&s);
        f.entered(3);
        pane.show(false);
        pane.show(true);
        f.entered(4);
        f.complete(3);
        draw(&s);
        assert!(!r.borrow().loaded);
        assert!(r.borrow().reading.history.is_empty());
        assert!(!r.borrow().reading.total.memory.present);
        f.complete(4);
        assert!(!r.borrow().loaded && !r.borrow().fresh);
        draw(&s);
        assert!(r.borrow().reading.history.is_empty());
        assert!(!r.borrow().reading.total.memory.present);
        assert!(until(&r) > resources::now());
        // Subsequent successful reads recover fresh data after the refusal.
        expire(&r);
        refresh(&s);
        f.complete(5);
        draw(&s);
        assert!(r.borrow().loaded && r.borrow().fresh);
        assert!(!r.borrow().reading.history.is_empty());
        let s = pane.take_root().expect("the root");
        s.destroy();
    }
}

#[test]
fn cancelled_refusals_preserve_scope_and_survive_owner_destruction() {
    let mut f = Fx::new();
    let s = f.create("s1");
    let r = ch(&s);
    visible(&s, true);
    f.complete(0);
    f.set(1, |a| a.status = 403);
    refresh(&s);
    f.entered(1);
    visible(&s, false);
    f.f.set_permission("manage");
    f.complete(1);
    f.f.set_permission("read");
    draw(&s);
    assert!(r.borrow().loaded);
    assert!(!r.borrow().reading.history.is_empty());
    visible(&s, true);
    f.entered(2);
    f.set(2, |a| a.status = 404);
    visible(&s, false);
    let original = swap_client(None);
    f.complete(2);
    swap_client(original);
    draw(&s);
    assert!(r.borrow().loaded);
    assert!(r.borrow().reading.total.memory.present);
    let sibling = f.create("s1");
    let retained = ch(&sibling);
    visible(&sibling, true);
    f.complete(3);
    assert!(retained.borrow().loaded);
    visible(&s, true);
    f.entered(4);
    f.set(4, |a| a.status = 404);
    s.destroy();
    f.complete(4); // Refusal metadata outlives the freed screen.
    assert!(!retained.borrow().loaded);
    assert!(retained.borrow().reading.history.is_empty());
    let s = f.create("s1");
    let r = ch(&s);
    visible(&s, true);
    draw(&s);
    assert!(!r.borrow().loaded);
    assert!(!has_read(&r));
    assert!(until(&r) > resources::now());
    let other = f.create("other/session");
    let o = ch(&other);
    f.set(5, |a| {
        a.url = Some("https://example.com/api/v1/sessions/other%2Fsession/stats".into());
        a.answer = r#"{"host":{},"stats":{"sessionId":"other/session","memoryBytes":77},"history":[]}"#.into();
    });
    visible(&other, true);
    f.complete(5);
    draw(&other);
    assert!(o.borrow().loaded && o.borrow().fresh);
    assert_eq!(o.borrow().reading.total.memory.value, 77.0);
    s.destroy();
    sibling.destroy();
    other.destroy();
}

#[test]
fn refusal_epochs_reject_overlapping_successes_in_live_detached_and_hidden_views() {
    for status in [403, 404] {
        let mut f = Fx::new();
        let a = f.create("s1");
        let b = f.create("s1");
        let hidden = f.create("s1");
        let (first, second, retained) = (ch(&a), ch(&b), ch(&hidden));
        visible(&a, true);
        f.complete(0);
        visible(&b, true);
        f.complete(1);
        visible(&hidden, true);
        f.complete(2);
        visible(&hidden, false);
        // Keep a real detached sibling alive with a success waiting behind the refusal.
        visible(&b, false);
        let window = detached::open(b.clone(), None, false).expect("a detached window");
        f.entered(3);
        f.set(4, |x| {
            x.status = status;
            x.retry = Some("3600".into());
        });
        refresh(&a);
        f.entered(4);
        visible(&a, false);
        visible(&a, true);
        f.entered(5);
        f.complete(4);
        assert!(!first.borrow().loaded);
        assert!(!second.borrow().loaded);
        assert!(!retained.borrow().loaded);
        assert!(retained.borrow().reading.history.is_empty());
        assert!(!retained.borrow().reading.total.memory.present);
        f.complete(5);
        f.complete(3);
        assert!(!first.borrow().loaded && !first.borrow().fresh);
        assert!(!second.borrow().loaded && !second.borrow().fresh);
        assert!(first.borrow().reading.history.is_empty());
        assert!(second.borrow().reading.history.is_empty());
        visible(&hidden, true);
        assert!(!has_read(&retained));
        draw(&a);
        draw(&b);
        draw(&hidden);
        assert!(!retained.borrow().loaded);
        assert_eq!(f.calls(), 6);
        assert!(until(&first) >= resources::now() + 3598.0);
        expire(&first);
        // A later authorized response may recover; its epoch must survive that success.
        refresh(&a);
        f.entered(6);
        refresh(&b);
        f.entered(7);
        f.set(8, |x| {
            x.status = status;
            x.retry = Some("3600".into());
        });
        refresh(&hidden);
        f.entered(8);
        hidden.destroy();
        f.complete(8);
        f.complete(6);
        assert!(!first.borrow().loaded);
        expire(&first);
        refresh(&a);
        f.complete(9);
        assert!(first.borrow().loaded && first.borrow().fresh);
        f.complete(7);
        assert!(!second.borrow().loaded && !second.borrow().fresh);
        assert!(first.borrow().loaded && first.borrow().fresh); // A stale sibling cannot erase legitimate recovery.
        a.destroy();
        destroy_window(root_window(&window));
    }
}

const AUTH_TOKEN: &str = "brm_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

/// Credential Manager can lose a delete when writes overlap, even for distinct targets.
/// Hold this guard through each auth fixture's cleanup in both Resources suites.
pub(super) fn lock_credentials() -> MutexGuard<'static, ()> {
    static CREDENTIALS: Mutex<()> = Mutex::new(());
    CREDENTIALS.lock().unwrap_or_else(|e| e.into_inner())
}

/// C `auth_init`: real auth invalidation drops the store's device, routes and client and removes its scoped
/// credential and cache.
struct Auth {
    fx: Fx,
    cache: Arc<DiskCache>,
    /// Per test and per process (`testing::unique_origin`): Credential Manager is shared by every test thread and
    /// every test process of this user, which the C suite ran one at a time.
    origin: String,
    other: String,
    _credentials: MutexGuard<'static, ()>,
}

impl Auth {
    fn new(tag: &str) -> Auth {
        let credentials = lock_credentials();
        let fx = Fx::new();
        let origin = crate::testing::unique_origin(&format!("resources-auth-tests-{tag}"));
        let other = crate::testing::unique_origin(&format!("resources-other-auth-tests-{tag}"));
        with_store(|s| {
            s.device = Device { id: "device-one".into(), label: "Resources auth test".into(), permission: "read".into(), ..Default::default() };
            s.server = Some(origin.clone());
        });
        let cache = temp_cache("resources-auth");
        let mut private = Json::object();
        private.set_num("memoryBytes", 4000.0);
        assert!(cache.store(&private, "resource-auth-private"));
        assert!(credentials_save(AUTH_TOKEN, &origin));
        assert!(credentials_save(AUTH_TOKEN, &other));
        Auth { fx, cache, origin, other, _credentials: credentials }
    }
}

impl Drop for Auth {
    /// C `auth_clear`.
    fn drop(&mut self) {
        self.cache.remove_all();
        let removed = credentials_remove(&self.origin) & credentials_remove(&self.other);
        if !std::thread::panicking() {
            assert!(removed);
        }
    }
}

#[test]
fn cancelled_401_clears_credentials_cache_and_surviving_figures_after_navigation() {
    for destroyed in [false, true] {
        let mut auth = Auth::new("cancelled");
        let f = &mut auth.fx;
        let a = f.create("s1");
        let b = f.create("s1");
        let (first, second) = (ch(&a), ch(&b));
        visible(&a, true);
        f.complete(0);
        visible(&b, true);
        f.complete(1);
        f.set(2, |x| {
            x.status = 401;
            x.retry = Some("3600".into());
        });
        refresh(&a);
        f.entered(2);
        visible(&a, false);
        if destroyed {
            a.destroy();
        }
        // Another already-pending success cannot bring figures back after credential invalidation.
        refresh(&b);
        f.entered(3);
        f.complete(2);
        assert!(with_store(|s| s.client.is_none() && !s.has_device && s.routes.is_empty()));
        assert!(!second.borrow().loaded && !second.borrow().fresh);
        assert!(second.borrow().reading.history.is_empty());
        assert!(!second.borrow().poller.running);
        f.complete(3);
        assert!(!second.borrow().loaded);
        assert_eq!(credentials_read(&auth.origin).ok(), Some(None));
        assert_eq!(credentials_read(&auth.other).ok(), Some(Some(AUTH_TOKEN.to_string())));
        assert!(auth.cache.value("resource-auth-private").is_none());
        draw(&b);
        if !destroyed {
            visible(&a, true);
            draw(&a);
            assert!(!first.borrow().loaded);
            assert!(first.borrow().reading.history.is_empty());
            assert!(!has_read(&first));
            a.destroy();
        }
        b.destroy();
    }
}

#[test]
fn old_client_and_changed_device_401_cannot_invalidate_replacement_credentials() {
    // A changed device must be protected even for an uncancelled read (Store's ordinary auth fallback).
    for changed_device in [false, true] {
        let mut auth = Auth::new("scope");
        let f = &mut auth.fx;
        let mut a = Some(f.create("s1"));
        visible(a.as_ref().unwrap(), true);
        f.complete(0);
        f.set(1, |x| {
            x.status = 401;
            x.retry = Some("3600".into());
        });
        refresh(a.as_ref().unwrap());
        f.entered(1);
        let mut old_store_client = None;
        if changed_device {
            with_store(|s| s.device.id = "device-two".into());
        } else {
            let s = a.take().unwrap();
            visible(&s, false);
            s.destroy();
            old_store_client = swap_client(Some(other_client(&auth.other, AUTH_TOKEN)));
            with_store(|s| s.server = Some(auth.other.clone()));
        }
        let replacement = with_store(|s| s.client.clone()).unwrap();
        f.complete(1);
        assert!(with_store(|s| s.client.as_ref().is_some_and(|c| Arc::ptr_eq(c, &replacement)) && s.has_device));
        assert_eq!(with_store(|s| s.device.id.clone()), if changed_device { "device-two" } else { "device-one" });
        assert_eq!(credentials_read(&auth.origin).ok(), Some(Some(AUTH_TOKEN.to_string())));
        assert_eq!(credentials_read(&auth.other).ok(), Some(Some(AUTH_TOKEN.to_string())));
        assert!(auth.cache.value("resource-auth-private").is_some());
        if let Some(a) = a {
            a.destroy();
        }
        drop(old_store_client);
    }
}

#[test]
fn preexisting_success_preserves_a_concurrent_retry_after() {
    let mut f = Fx::new();
    let a = f.create("s1");
    let b = f.create("s1");
    f.set(0, |x| {
        x.status = 429;
        x.retry = Some("120".into());
    });
    visible(&a, true);
    f.entered(0);
    visible(&b, true);
    f.entered(1);
    f.complete(0);
    let (first, second) = (ch(&a), ch(&b));
    let deadline = until(&first);
    assert!(deadline > resources::now());
    f.complete(1);
    assert!(second.borrow().loaded);
    assert_eq!(until(&second), deadline);
    refresh(&a);
    refresh(&b);
    assert!(!has_read(&first));
    assert!(!has_read(&second));
    visible(&a, false);
    visible(&a, true);
    assert!(!has_read(&first));
    expire(&first);
    timer(&b, RESOURCES_POLL);
    f.complete(2);
    assert!(second.borrow().fresh);
    assert_eq!(until(&second), 0.0);
    a.destroy();
    b.destroy();
}

#[test]
fn cancel_stale_owners_and_isolate_server_permission_and_session_snapshots() {
    let mut f = Fx::new();
    let a = f.create("s1");
    let r = ch(&a);
    visible(&a, true);
    f.entered(0);
    visible(&a, false);
    assert!(!has_read(&r));
    // Cancelled read is delivered before reopening starts its separately gated replacement.
    f.complete(0);
    assert!(!r.borrow().loaded);
    visible(&a, true);
    f.complete(1);
    assert!(r.borrow().loaded);
    with_store(|s| s.active = false);
    refresh(&a);
    timer(&a, RESOURCES_POLL);
    assert!(!has_read(&r));
    with_store(|s| s.active = true);
    a.with(|s, cx| s.activated(cx, true)).unwrap();
    f.entered(2);
    let original = swap_client(Some(other_client("https://another.example", "brm_bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb")));
    f.complete(2);
    assert!(!is_current(&r));
    draw(&a);
    timer(&a, RESOURCES_POLL);
    assert!(!r.borrow().poller.running);
    a.destroy();
    swap_client(original);
    let a = f.create("s1");
    let r = ch(&a);
    visible(&a, true);
    f.entered(3);
    f.f.set_permission("manage");
    f.complete(3);
    assert!(!r.borrow().loaded);
    assert!(!is_current(&r));
    a.destroy();
    f.f.set_permission("read");
    let a = f.create("s1");
    visible(&a, true);
    f.entered(4);
    a.destroy();
    f.complete(4); // teardown drops completion without touching the freed owner
    let a = f.create("s1");
    let r = ch(&a);
    let b = f.create("other/session");
    let other = ch(&b);
    assert_ne!(a.id(), b.id());
    assert_ne!(r.borrow().retry_key, other.borrow().retry_key);
    f.set(5, |x| {
        x.status = 429;
        x.retry = Some("120".into());
    });
    visible(&a, true);
    f.complete(5);
    f.set(6, |x| {
        x.url = Some("https://example.com/api/v1/sessions/other%2Fsession/stats".into());
        x.answer = r#"{"host":{},"stats":{"sessionId":"other/session","memoryBytes":77},"history":[]}"#.into();
    });
    visible(&b, true);
    f.complete(6);
    assert!(other.borrow().fresh);
    assert_eq!(other.borrow().reading.total.memory.value, 77.0);
    refresh(&a);
    assert!(!has_read(&r));
    assert!(!r.borrow().loaded);
    a.destroy();
    b.destroy();
}

#[test]
fn layout_states() {
    // Not in the C suite: the strings of each state, as the C draws them.
    let mut f = Fx::new();
    let s = f.create("s1");
    visible(&s, true);
    assert!(find(&draw(&s), "Loading resources…").is_some());
    f.complete(0);
    let doc: Doc = draw(&s);
    assert!(find(&doc, "Processes").is_some());
    assert!(find(&doc, "Last hour").is_some());
    s.destroy();
}
