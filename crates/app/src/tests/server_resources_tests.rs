//! Port of tests/app_server_resources_tests.c: the server dashboard's two independently gated channels
//! (`/stats/server` and `/stats/sessions`), and the sessions' own Resources answered at once.

use super::resources_tests::{
    Answer, Steps, ch, destroy_window, expire, has_read, header, is_current, lock_credentials, other_client, read_id,
    refresh, root_window, route, show_window, swap_client, temp_cache, timer, until, visible,
};
use crate::detached;
use crate::screens::resources::internal::{RESOURCES_OPEN, RESOURCES_POLL, ResourceKind, ResourcesScreen};
use crate::screens::resources::{self, internal::Channel};
use crate::screens::{ScreenKind, ScreenRef, open, server_resources};
use crate::store::with_store;
use crate::testing::{ScreenFixture, action, draw, find};
use briareus_core::api::TransportResponse;
use briareus_core::cache::DiskCache;
use briareus_core::credentials::{credentials_read, credentials_remove, credentials_save};
use briareus_core::json::Json;
use briareus_core::models::{Device, Session};
use std::sync::{Arc, MutexGuard};
use std::sync::atomic::{AtomicUsize, Ordering};
use windows::Win32::UI::WindowsAndMessaging::{SW_MINIMIZE, SW_RESTORE};

// Swift d86db7d StatsLogicTests.testServerStatsTilesDisksAndCharts; endpoint shape checked against
// nadinyamaui/briareus #160 and current sampler.
const SERVER_STATS_FIXTURE: &str = concat!(
    r#"{"host":{"cpus":4,"loadAverage":[3.8,2,1],"memoryBytes":1000,"freeMemoryBytes":50,"intervalMs":10000,"cpuPercent":80,"uptimeSeconds":90000},"#,
    r#""process":{"cpuPercent":40,"memoryBytes":300,"heapUsedBytes":10,"heapTotalBytes":20,"uptimeSeconds":3700,"nodeVersion":"22.1.0"},"#,
    r#""disks":[{"label":"workspaces","totalBytes":100,"freeBytes":20,"usedBytes":80},{"label":"files","totalBytes":100,"freeBytes":90}],"#,
    r#""sessions":{"open":2,"cpuPercent":120,"memoryBytes":500,"processes":7,"diskBytes":4096},"#,
    r#""history":[{"at":1000,"cpuPercent":40,"memoryBytes":300,"hostCpuPercent":null,"freeMemoryBytes":100,"loadAverage":1},"#,
    r#"{"at":2000,"cpuPercent":80,"memoryBytes":310,"hostCpuPercent":60,"freeMemoryBytes":50,"loadAverage":2}]}"#
);
const OPEN_STATS_FIXTURE: &str = concat!(
    r#"{"host":{"cpus":4,"memoryBytes":1000,"intervalMs":10000},"sessions":["#,
    r#"{"sessionId":"a","at":1000,"cpuPercent":10,"memoryBytes":100,"processes":1},"#,
    r#"{"sessionId":"b","at":2000,"cpuPercent":null,"memoryBytes":900,"processes":1},"#,
    r#"{"sessionId":"c","cpuPercent":10,"memoryBytes":300,"processes":2,"disk":{"bytes":1,"measuredAt":1}},{"cpuPercent":99}]}"#
);
const SERVER_URL: &str = "https://example.com/api/v1/stats/server";
const SESSIONS_URL: &str = "https://example.com/api/v1/stats/sessions";

/// C `Fixture`: two gated routes and a counter of the sessions' own reads.
struct Fx {
    f: ScreenFixture,
    steps: [Arc<Steps>; 2],
    session_calls: Arc<AtomicUsize>,
    _cache: Arc<DiskCache>,
}

impl Fx {
    /// C `init`.
    fn new() -> Fx {
        let f = ScreenFixture::new(vec![route("/stats/server"), route("/stats/sessions"), route("/sessions/{sessionId}/stats")]);
        f.set_permission("read");
        let steps = [Steps::new(SERVER_STATS_FIXTURE), Steps::new(OPEN_STATS_FIXTURE)];
        let session_calls = Arc::new(AtomicUsize::new(0));
        let (served, counted) = (steps.clone(), session_calls.clone());
        f.wrap_transport(move |_, r| {
            if r.url.contains("/sessions/c/stats") {
                counted.fetch_add(1, Ordering::SeqCst);
                let url_ok = r.url == "https://example.com/api/v1/sessions/c/stats";
                return Ok(TransportResponse {
                    status: if url_ok { 200 } else { 500 },
                    content_type: Some("application/json".into()),
                    retry_after: None,
                    body: br#"{"host":{},"stats":null,"history":[]}"#.to_vec(),
                });
            }
            if r.url == SERVER_URL { served[0].serve(r, SERVER_URL) } else { served[1].serve(r, SESSIONS_URL) }
        });
        let cache = temp_cache("server-resources");
        Fx { f, steps, session_calls, _cache: cache }
    }
    fn set(&self, route: usize, i: usize, f: impl FnOnce(&mut Answer)) {
        self.steps[route].set(i, f);
    }
    fn entered(&self, route: usize, i: usize) {
        assert!(self.steps[route].steps[i].entered.wait(10000), "read {route}/{i} never entered");
    }
    #[track_caller]
    fn complete(&self, route: usize, i: usize) {
        self.entered(route, i);
        self.steps[route].steps[i].release.set();
        self.f.pump(1);
    }
    fn calls(&self, route: usize) -> usize {
        self.steps[route].calls.load(Ordering::SeqCst)
    }
    /// C `create`.
    fn create(&mut self) -> ScreenRef {
        let s = server_resources::new();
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
        for steps in &self.steps {
            steps.release_all();
        }
        with_store(|s| s.resources_retries = Json::Null);
        self._cache.remove_all();
        if !std::thread::panicking() {
            self.steps[0].check();
            self.steps[1].check();
        }
    }
}

fn list(s: &ScreenRef) -> Channel {
    s.with_as::<ResourcesScreen, _>(|s, _| s.list.clone()).flatten().expect("the dashboard's sessions list")
}
fn actions(s: &ScreenRef) -> (isize, usize) {
    s.with_as::<ResourcesScreen, _>(|s, _| (s.action_first, s.action_count.get())).unwrap()
}

#[test]
fn entry_and_routes_honor_read_token_and_catalog_gating() {
    // The Status header's Server entry, gated again when the catalog or token changes, opens the dashboard.
    let f = Fx::new();
    let status = crate::screens::status::new();
    let window = detached::open(status.clone(), None, false).expect("a detached window");
    // Status's projects route is not in this catalog: that read is refused without a network call.
    f.f.pump(1);
    let server = crate::screens::status::internal::STATUS_SERVER;
    let entry = header(&status);
    assert_eq!(entry.buttons.len(), 1);
    assert_eq!(entry.buttons[0].action, server);
    let act = |s: &ScreenRef| s.with(|s, cx| s.action(cx, server, 0, windows::Win32::Foundation::POINT::default())).expect("not busy");
    let routes = with_store(|st| std::mem::take(&mut st.routes));
    act(&status);
    assert_eq!(window.top().as_ref(), Some(&status));
    assert!(header(&status).buttons.is_empty());
    with_store(|st| st.routes = routes);
    f.f.set_permission("unknown");
    act(&status);
    assert_eq!(window.top().as_ref(), Some(&status));
    f.f.set_permission("read");
    act(&status);
    let s = window.top().expect("a top screen");
    assert_ne!(s, status);
    f.complete(0, 0);
    f.complete(1, 0);
    assert!(ch(&s).borrow().loaded);
    assert!(list(&s).borrow().loaded);
    destroy_window(root_window(&window));
    drop(f);
    // And on its own: its gating, that `screens::open` opens it, and that it reads both routes in a detached window.
    let f = Fx::new();
    let s = open(ScreenKind::ServerResources);
    let routes = with_store(|st| std::mem::take(&mut st.routes));
    assert_eq!(header(&s).title, "Server");
    assert!(header(&s).buttons.is_empty());
    with_store(|st| st.routes = routes);
    f.f.set_permission("unknown");
    assert!(header(&s).buttons.is_empty());
    f.f.set_permission("read");
    assert_eq!(header(&s).buttons.len(), 1);
    let window = detached::open(s.clone(), None, false).expect("a detached window");
    f.complete(0, 0);
    f.complete(1, 0);
    assert!(ch(&s).borrow().loaded);
    assert!(list(&s).borrow().loaded);
    destroy_window(root_window(&window));
    drop(f);
    let mut f = Fx::new();
    with_store(|st| st.routes.truncate(1));
    let s = f.create();
    visible(&s, true);
    f.complete(0, 0);
    assert_eq!(f.calls(1), 0);
    assert!(!list(&s).borrow().loaded);
    assert!(find(&draw(&s), "This connection or token does not support these figures.").is_some());
    s.destroy();
}

#[test]
fn routes_load_fail_recover_and_poll_independently_with_partial_empty_figures() {
    let mut f = Fx::new();
    let s = f.create();
    let (r, l) = (ch(&s), list(&s));
    refresh(&s);
    assert_eq!((f.calls(0), f.calls(1)), (0, 0));
    visible(&s, true);
    f.entered(0, 0);
    f.entered(1, 0);
    let (one, two) = (read_id(&r), read_id(&l));
    refresh(&s);
    timer(&s, RESOURCES_POLL);
    timer(&s, RESOURCES_POLL + 1);
    assert_eq!(read_id(&r), one);
    assert_eq!(read_id(&l), two);
    f.complete(0, 0);
    assert!(r.borrow().loaded && r.borrow().fresh);
    assert!(!l.borrow().loaded);
    f.complete(1, 0);
    assert!(l.borrow().fresh);
    assert_eq!(r.borrow().poller.base_ms, 10000);
    assert_eq!(l.borrow().poller.base_ms, 10000);
    f.set(1, 1, |a| a.status = 503);
    refresh(&s);
    f.complete(1, 1);
    f.complete(0, 1);
    assert!(r.borrow().fresh);
    assert!(l.borrow().loaded && !l.borrow().fresh);
    assert!(l.borrow().error.is_some());
    assert_eq!(l.borrow().sessions.items.len(), 3);
    let retry = until(&l);
    assert!(retry > resources::now());
    refresh(&s);
    assert!(!has_read(&l));
    f.complete(0, 2);
    assert_eq!(until(&l), retry);
    expire(&l);
    f.set(0, 3, |a| a.status = 503);
    refresh(&s);
    f.complete(0, 3);
    f.complete(1, 2);
    assert!(!r.borrow().fresh && r.borrow().loaded);
    assert!(l.borrow().fresh && l.borrow().error.is_none());
    expire(&r);
    f.set(0, 4, |a| a.answer = r#"{"host":{"intervalMs":1000},"process":{},"sessions":{},"disks":[],"history":[]}"#.into());
    f.set(1, 3, |a| a.answer = r#"{"host":{"intervalMs":500},"sessions":[]}"#.into());
    refresh(&s);
    f.complete(0, 4);
    f.complete(1, 3);
    assert!(r.borrow().fresh && l.borrow().fresh);
    assert_eq!(r.borrow().poller.base_ms, 2000);
    assert_eq!(l.borrow().poller.base_ms, 2000);
    assert_eq!(r.borrow().server.lines[0].count(), 0);
    assert_eq!(l.borrow().sessions.items.len(), 0);
    assert!(find(&draw(&s), "No session is open.").is_some());
    with_store(|st| st.active = false);
    refresh(&s);
    timer(&s, RESOURCES_POLL);
    assert!(!has_read(&r) && !has_read(&l));
    with_store(|st| st.active = true);
    s.with(|s, cx| s.activated(cx, true)).unwrap();
    f.complete(0, 5);
    f.complete(1, 4);
    visible(&s, false);
    assert!(!r.borrow().poller.running && !l.borrow().poller.running);
    refresh(&s);
    assert!(!has_read(&r) && !has_read(&l));
    s.destroy();
}

#[test]
fn rows_use_saved_names_repo_identity_and_invalidate_stale_actions() {
    let mut f = Fx::new();
    let cache = with_store(|st| st.cache.clone()).unwrap();
    assert!(cache.store(&Json::parse_str(r#"[{"repo":"one/repo","name":"One"}]"#).unwrap(), "projects"));
    let sessions = Json::parse_str(r#"[{"id":"c","repo":"one/repo","title":"Saved name","status":"idle"}]"#).unwrap();
    assert!(cache.store(&sessions, "sessions:one/repo"));
    let s = f.create();
    let r = ch(&s);
    visible(&s, true);
    f.complete(0, 0);
    f.complete(1, 0);
    assert_eq!(list(&s).borrow().sessions.items[0].record.display_title(), "Saved name");
    assert!(find(&draw(&s), "Saved name").is_some());
    let old = actions(&s).0;
    refresh(&s);
    f.complete(0, 1);
    f.complete(1, 1);
    assert_eq!(actions(&s).1, 0);
    action(&s, RESOURCES_OPEN, old);
    assert_eq!(f.session_calls.load(Ordering::SeqCst), 0);
    // Transfer to a real detached pane: rows navigate through the production stack.
    let window = detached::open(s.clone(), None, false).expect("a detached window");
    f.complete(0, 2);
    f.complete(1, 2);
    draw(&s);
    let routes = with_store(|st| st.routes.clone());
    with_store(|st| st.routes.truncate(2));
    action(&s, RESOURCES_OPEN, actions(&s).0);
    assert_eq!(window.top().as_ref(), Some(&s));
    with_store(|st| st.routes = routes);
    draw(&s);
    action(&s, RESOURCES_OPEN, actions(&s).0);
    let child = window.top().expect("the top");
    assert_ne!(child, s);
    f.f.pump(1);
    let c = ch(&child);
    assert_eq!(c.borrow().kind, ResourceKind::Session);
    assert_eq!(c.borrow().session.id(), "c");
    assert_eq!(c.borrow().session.repo(), Some("one/repo"));
    assert_eq!(f.session_calls.load(Ordering::SeqCst), 1);
    assert!(!r.borrow().poller.running && !list(&s).borrow().poller.running);
    destroy_window(root_window(&window));
}

#[test]
fn route_retry_after_survives_destroyed_cancelled_owner_and_reopening() {
    let mut f = Fx::new();
    let s = f.create();
    visible(&s, true);
    f.entered(0, 0);
    f.entered(1, 0);
    f.set(0, 0, |a| {
        a.status = 429;
        a.retry = Some("3600".into());
    });
    s.destroy();
    f.complete(0, 0);
    f.complete(1, 0);
    let s = f.create();
    let r = ch(&s);
    visible(&s, true);
    assert!(!has_read(&r));
    f.complete(1, 1);
    assert!(list(&s).borrow().loaded);
    assert!(!r.borrow().loaded);
    assert!(until(&r) >= resources::now() + 3598.0);
    refresh(&s);
    assert!(!has_read(&r));
    f.complete(1, 2);
    visible(&s, false);
    visible(&s, true);
    assert!(!has_read(&r));
    f.complete(1, 3);
    expire(&r);
    refresh(&s);
    f.complete(0, 1);
    f.complete(1, 4);
    assert!(r.borrow().fresh);
    s.destroy();
}

#[test]
fn refusal_generations_survive_recovery_and_reject_older_pending_successes() {
    for route in 0..2 {
        let mut f = Fx::new();
        let a = f.create();
        let b = f.create();
        visible(&a, true);
        f.complete(0, 0);
        f.complete(1, 0);
        visible(&b, true);
        f.complete(0, 1);
        f.complete(1, 1);
        f.set(route, 2, |x| {
            x.answer = if route == 1 {
                r#"{"host":{},"sessions":[]}"#.into()
            } else {
                r#"{"host":{},"process":{},"sessions":{},"disks":[],"history":[]}"#.into()
            }
        });
        refresh(&b);
        f.entered(0, 2);
        f.entered(1, 2); // older successful response stays pending
        f.set(route, 3, |x| {
            x.status = if route == 1 { 404 } else { 403 };
            x.retry = Some("3600".into());
        });
        refresh(&a);
        f.entered(0, 3);
        f.entered(1, 3);
        a.destroy();
        f.complete(route, 3);
        f.complete(1 - route, 3);
        let (rb, lb) = (ch(&b), list(&b));
        let (target, other) = if route == 1 { (lb.clone(), rb.clone()) } else { (rb.clone(), lb.clone()) };
        assert!(!target.borrow().loaded);
        assert!(until(&target) >= resources::now() + 3598.0);
        f.complete(1 - route, 2);
        assert!(other.borrow().fresh);
        expire(&target);
        let recovered = f.create();
        visible(&recovered, true);
        f.entered(0, 4);
        f.entered(1, 4);
        let fresh = if route == 1 { list(&recovered) } else { ch(&recovered) };
        f.complete(route, 4);
        assert!(fresh.borrow().loaded && fresh.borrow().fresh);
        f.complete(route, 2);
        assert!(!target.borrow().loaded);
        assert!(fresh.borrow().loaded && fresh.borrow().fresh);
        let count = if fresh.borrow().kind == ResourceKind::List {
            fresh.borrow().sessions.items.len()
        } else {
            fresh.borrow().server.disks.len()
        };
        assert_eq!(count, if route == 1 { 3 } else { 2 });
        f.complete(1 - route, 4);
        recovered.destroy();
        // A success begun before a refusal is rejected while figures remain cleared.
        refresh(&b);
        f.entered(0, 5);
        f.entered(1, 5);
        let a = f.create();
        visible(&a, true);
        f.entered(0, 6);
        f.entered(1, 6);
        f.set(route, 6, |x| x.status = 403);
        a.destroy();
        f.complete(route, 6);
        f.complete(1 - route, 6);
        assert!(!target.borrow().loaded);
        f.complete(route, 5);
        assert!(!target.borrow().loaded);
        f.complete(1 - route, 5);
        assert!(other.borrow().fresh);
        b.destroy();
    }
}

#[test]
fn polling_stops_on_pane_hide_detach_minimize_and_scope_replacement() {
    let mut f = Fx::new();
    let s = f.create();
    let (r, l) = (ch(&s), list(&s));
    let pane = f.pane();
    pane.set_root(Some(s.clone()));
    f.entered(0, 0);
    f.entered(1, 0);
    pane.show(false);
    assert!(!r.borrow().shown && !l.borrow().shown);
    f.complete(0, 0);
    f.complete(1, 0);
    assert!(!r.borrow().loaded && !l.borrow().loaded);
    pane.show(true);
    f.complete(0, 1);
    f.complete(1, 1);
    let window = detached::open(pane.take_root().expect("the root"), None, false).expect("a detached window");
    f.complete(0, 2);
    f.complete(1, 2);
    let hwnd = root_window(&window);
    show_window(hwnd, SW_MINIMIZE);
    assert!(!r.borrow().shown && !l.borrow().shown);
    assert!(!r.borrow().poller.running && !l.borrow().poller.running);
    refresh(&s);
    assert!(!has_read(&r) && !has_read(&l));
    show_window(hwnd, SW_RESTORE);
    f.entered(0, 3);
    f.entered(1, 3);
    f.f.set_permission("manage");
    f.complete(0, 3);
    f.complete(1, 3);
    assert!(!r.borrow().fresh && !l.borrow().fresh);
    assert!(!is_current(&r));
    f.f.set_permission("read");
    destroy_window(hwnd);
}

const AUTH_TOKEN: &str = "brm_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

/// C `auth_init`.
struct Auth {
    fx: Fx,
    /// Per test and per process (`testing::unique_origin`): Credential Manager is shared by every test thread and
    /// every test process of this user, which the C suite ran one at a time.
    origin: String,
    _credentials: MutexGuard<'static, ()>,
}

impl Auth {
    fn new(tag: &str) -> Auth {
        let credentials = lock_credentials();
        let fx = Fx::new();
        let origin = crate::testing::unique_origin(&format!("server-resources-auth-tests-{tag}"));
        with_store(|s| {
            s.device = Device { id: "server-device".into(), label: "Server tests".into(), permission: "read".into(), ..Default::default() };
            s.server = Some(origin.clone());
        });
        let mut private = Json::object();
        private.set_num("memoryBytes", 99.0);
        assert!(fx._cache.store(&private, "server-private"));
        assert!(credentials_save(AUTH_TOKEN, &origin));
        Auth { fx, origin, _credentials: credentials }
    }
}

impl Drop for Auth {
    /// C `auth_clear`.
    fn drop(&mut self) {
        let removed = credentials_remove(&self.origin);
        if !std::thread::panicking() {
            assert!(removed);
        }
    }
}

#[test]
fn cancelled_401_invalidates_credentials_cache_and_every_surviving_resources_channel() {
    for route in 0..2 {
        let mut auth = Auth::new("cancelled");
        let f = &mut auth.fx;
        let a = f.create();
        let b = f.create();
        let (rb, lb) = (ch(&b), list(&b));
        visible(&a, true);
        f.complete(0, 0);
        f.complete(1, 0);
        visible(&b, true);
        f.complete(0, 1);
        f.complete(1, 1);
        // Session-specific Resources shares the same finalizer registry.
        let session = Session { raw: Json::parse_str(r#"{"id":"c","repo":"one/repo"}"#).unwrap() };
        let child = resources::new(&session);
        child.set_pane(f.f.pane.as_ref());
        visible(&child, true);
        f.f.pump(1);
        let c = ch(&child);
        assert!(c.borrow().loaded);
        f.set(route, 2, |x| x.status = 401);
        refresh(&a);
        f.entered(0, 2);
        f.entered(1, 2);
        a.destroy();
        refresh(&b);
        f.entered(0, 3);
        f.entered(1, 3);
        f.complete(route, 2);
        f.complete(1 - route, 2);
        assert!(with_store(|s| s.client.is_none() && !s.has_device && s.routes.is_empty()));
        assert!(!rb.borrow().loaded && !lb.borrow().loaded);
        assert!(!rb.borrow().poller.running && !lb.borrow().poller.running);
        assert!(rb.borrow().server.lines[0].points.is_empty());
        assert!(lb.borrow().sessions.items.is_empty());
        assert!(!c.borrow().loaded);
        f.complete(0, 3);
        f.complete(1, 3);
        assert!(!rb.borrow().loaded && !lb.borrow().loaded);
        assert_eq!(credentials_read(&auth.origin).ok(), Some(None));
        assert!(f._cache.value("server-private").is_none());
        child.destroy();
        b.destroy();
    }
}

#[test]
fn cancelled_old_client_and_live_changed_device_401_protect_replacement_credentials() {
    for device in [false, true] {
        let mut auth = Auth::new("replaced");
        let f = &mut auth.fx;
        let mut s = Some(f.create());
        let (r, l) = (ch(s.as_ref().unwrap()), list(s.as_ref().unwrap()));
        visible(s.as_ref().unwrap(), true);
        f.entered(0, 0);
        f.entered(1, 0);
        f.set(0, 0, |x| x.status = 401);
        f.set(1, 0, |x| x.status = 401);
        let mut old = None;
        if device {
            with_store(|st| st.device.id = "replacement".into());
        } else {
            s.take().unwrap().destroy();
            old = swap_client(Some(other_client("https://replacement.invalid", AUTH_TOKEN)));
        }
        let replacement = with_store(|st| st.client.clone()).unwrap();
        f.complete(0, 0);
        f.complete(1, 0);
        assert!(with_store(|st| st.client.as_ref().is_some_and(|c| Arc::ptr_eq(c, &replacement)) && st.has_device));
        assert_eq!(credentials_read(&auth.origin).ok(), Some(Some(AUTH_TOKEN.to_string())));
        assert!(f._cache.value("server-private").is_some());
        if let Some(s) = s {
            assert!(!r.borrow().loaded && !l.borrow().loaded);
            s.destroy();
        }
        drop(old);
    }
}
