//! Port of tests/app_ssh_approval_tests.c: the SSH approval views (ssh_approvals.rs) over a transport that holds each
//! request at its own gate, and the Findings screen (screens/findings.rs) that embeds one.

use crate::doc::Doc;
use crate::screens::findings::{self, FindingsScreen};
use crate::screens::{HeaderInfo, ScreenKind, ScreenRef, placeholder};
use crate::ssh_approvals::{self, SSH_APPROVE, SSH_DENY, SSH_POLL, SSH_REFRESH, SshApprovals};
use crate::store::{self, with_store};
use crate::testing::{self, Event, ScreenFixture};
use briareus_core::api::TransportResponse;
use briareus_core::json::Json;
use briareus_core::models::Route;
use briareus_core::ssh_approval::{SshApprovalQueue, ssh_approval_queue, ssh_approval_row};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

const STEPS: usize = 12;
const SSH_REQUEST: &str = r#"{"id":"fake-request","repo":"one/repo","jobId":"fake-session","sessionTitle":"Fixture session","serverId":7,"serverLabel":"Fixture server","host":"fixture.invalid","port":22,"username":"operator","command":"printf fixture","status":"pending","expiresAt":4102444800000,"timeoutSeconds":60}"#;
const LOADING: &str = "Loading SSH approvals\u{2026}";

fn ssh_requests() -> String {
    format!(r#"{{"requests":[{SSH_REQUEST}]}}"#)
}

fn route(m: &str, p: &str, a: &str) -> Route {
    Route { method: m.into(), path: p.into(), access: a.into() }
}

fn routes() -> Vec<Route> {
    vec![route("GET", "/ssh/requests", "manage"), route("POST", "/ssh/requests/{id}/decision", "manage")]
}

/// What one request answers, and what it was (C `Step`).
struct StepData {
    answer: String,
    retry: Option<String>,
    status: i32,
    fail: bool,
    method: Option<String>,
    url: Option<String>,
    body: Option<Json>,
}

struct Step {
    entered: Event,
    release: Event,
    data: Mutex<StepData>,
}

struct Steps {
    steps: Vec<Step>,
    calls: AtomicUsize,
}

/// C `Fixture`: the screen fixture, the gated steps and an owner screen without a pane.
struct Fixture {
    f: ScreenFixture,
    steps: Arc<Steps>,
    owner: ScreenRef,
}

impl Fixture {
    fn new() -> Fixture {
        let f = ScreenFixture::new(routes());
        // The theme the layouts measure with.
        testing::draw(&crate::screens::placeholder_screen_new());
        let steps = Arc::new(Steps {
            steps: (0..STEPS)
                .map(|_| Step {
                    entered: Event::new(),
                    release: Event::new(),
                    data: Mutex::new(StepData {
                        answer: ssh_requests(),
                        retry: None,
                        status: 200,
                        fail: false,
                        method: None,
                        url: None,
                        body: None,
                    }),
                })
                .collect(),
            calls: AtomicUsize::new(0),
        });
        let theirs = steps.clone();
        f.wrap_transport(move |_t, r| {
            let i = theirs.calls.fetch_add(1, Ordering::SeqCst);
            let Some(s) = theirs.steps.get(i) else { return Err(Some("Too many requests".to_string())) };
            {
                let mut d = s.data.lock().unwrap();
                d.method = Some(r.method.to_string());
                d.url = Some(r.url.to_string());
                d.body = Json::parse(r.body);
            }
            // Metadata is read only after this step's entered event. Tests release one deterministic request at a time.
            s.entered.set();
            assert!(s.release.wait(10000), "step {i} released");
            let d = s.data.lock().unwrap();
            if d.fail {
                return Err(Some("Fixture timeout".to_string()));
            }
            Ok(TransportResponse {
                status: d.status,
                content_type: Some("application/json".to_string()),
                retry_after: d.retry.clone(),
                body: d.answer.as_bytes().to_vec(),
            })
        });
        Fixture { f, steps, owner: placeholder(ScreenKind::Placeholder, None) }
    }
    fn step(&self, i: usize) -> MutexGuard<'_, StepData> {
        self.steps.steps[i].data.lock().unwrap()
    }
    fn calls(&self) -> usize {
        self.steps.calls.load(Ordering::SeqCst)
    }
    #[track_caller]
    fn entered(&self, i: usize) {
        assert!(self.steps.steps[i].entered.wait(10000), "step {i} entered");
    }
    fn release(&self, i: usize) {
        self.steps.steps[i].release.set();
    }
    #[track_caller]
    fn complete(&self, i: usize) {
        self.entered(i);
        self.release(i);
        self.f.pump(1);
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        for s in &self.steps.steps {
            s.release.set();
        }
    }
}

fn now() -> f64 {
    crate::common::now_seconds() as f64
}

fn queue(scope: &str) -> SshApprovalQueue {
    with_store(|s| ssh_approval_queue(&mut s.ssh_approvals, scope).clone())
}

fn queue_mut(scope: &str, f: impl FnOnce(&mut SshApprovalQueue)) {
    with_store(|s| f(ssh_approval_queue(&mut s.ssh_approvals, scope)));
}

fn pending(slot: &store::Slot) -> bool {
    store::is_pending(slot)
}

/// Lays the view out 800 wide; the first decision token it drew, 0 for none.
fn draw(s: &mut SshApprovals) -> isize {
    let mut doc = Doc::new();
    doc.begin(800);
    s.layout(&mut doc, 0, 800);
    doc.end();
    s.bindings.key(0).and_then(|k| k.parse().ok()).unwrap_or(0)
}

fn set_routes(routes: Vec<Route>) {
    with_store(|s| s.routes = routes);
}

fn set_label(label: &str) {
    with_store(|s| s.device.label = label.to_string());
}

fn set_expires(at: f64) {
    with_store(|s| s.device.expires_at = at);
}

fn decision(scope: &str, id: &str) -> Json {
    queue(scope).decisions.get(id).clone()
}

#[test]
fn ssh_metadata_rebind_retains_read_and_write_cooldowns() {
    for post in [false, true] {
        let f = Fixture::new();
        let mut s = SshApprovals::new(&f.owner);
        s.visible(true);
        f.complete(0);
        {
            let mut d = f.step(1);
            d.status = 429;
            d.retry = Some("3600".into());
        }
        if post {
            let token = draw(&mut s);
            s.action(SSH_APPROVE, token);
        } else {
            s.refresh();
        }
        f.entered(1);
        set_label("Verified device");
        assert_eq!(draw(&mut s), 0);
        f.entered(2);
        let rebound = s.scope.clone();
        f.complete(1);
        let until = queue(&rebound).retry_until;
        assert!(until >= now() + 3598.0);
        assert!(!queue(&rebound).fresh);
        f.complete(2);
        assert_eq!(queue(&rebound).retry_until, until);
        set_expires(9999999999999.0);
        s.refresh();
        assert!(!pending(&s.read));
        assert_eq!(queue(&s.scope).retry_until, until);
        assert!(!queue(&s.scope).fresh);
        assert_eq!(queue(&s.scope).rows.count(), 0);
        assert_eq!(f.calls(), 3);
        // Reopening and returning to an older scope cannot shorten the deadline.
        drop(s);
        let mut s = SshApprovals::new(&f.owner);
        s.visible(true);
        assert!(!pending(&s.read));
        assert_eq!(queue(&s.scope).retry_until, until);
        set_label("");
        set_expires(0.0);
        s.refresh();
        assert!(!pending(&s.read));
        assert_eq!(queue(&s.scope).retry_until, until);
    }
}

#[test]
fn ssh_restored_metadata_rebinds_without_unlocking_decisions() {
    for timeout in [false, true] {
        let f = Fixture::new();
        let mut s = SshApprovals::new(&f.owner);
        s.visible(true);
        f.complete(0);
        let old = draw(&mut s);
        assert_ne!(old, 0);
        s.refresh();
        f.entered(1);
        set_label("Verified device");
        assert_eq!(draw(&mut s), 0);
        f.entered(2);
        assert!(!queue(&s.scope).fresh);
        s.action(SSH_APPROVE, old);
        assert!(!pending(&s.write));
        f.complete(1);
        assert!(!queue(&s.scope).fresh); // The cached-device response cannot populate the new scope.
        f.complete(2);
        let token = draw(&mut s);
        assert_ne!(token, 0);
        {
            let mut d = f.step(3);
            d.fail = timeout;
            d.answer = r#"{"request":{"id":"fake-request","status":"running"}}"#.into();
        }
        s.action(SSH_APPROVE, token);
        f.entered(3);
        let sending = decision(&s.scope, "fake-request");
        set_expires(9999999999999.0);
        assert_eq!(draw(&mut s), 0);
        f.entered(4);
        assert!(!decision(&s.scope, "fake-request").is_null());
        assert!(!sending.equal(&decision(&s.scope, "fake-request")));
        let uncertain = decision(&s.scope, "fake-request");
        f.complete(3);
        assert!(!queue(&s.scope).fresh);
        f.complete(4);
        assert!(queue(&s.scope).fresh);
        assert_eq!(draw(&mut s), 0);
        let mut b = SshApprovals::new(&f.owner);
        b.visible(true);
        f.complete(5);
        assert_eq!(draw(&mut b), 0);
        let qb = queue(&b.scope);
        assert!(uncertain.equal(ssh_approval_row(Some(&qb), "fake-request").get("result")));
        drop(b);
        // Returning to a previously cached scope still requires a new read and retains the interlock.
        set_expires(0.0);
        assert_eq!(draw(&mut s), 0);
        f.entered(6);
        assert!(!queue(&s.scope).fresh);
        f.complete(6);
        assert!(queue(&s.scope).fresh);
        assert_eq!(draw(&mut s), 0);
    }
}

/// Whether the screen's layout has an item with `action`.
fn shows(base: &ScreenRef, action: i32) -> bool {
    testing::draw(base).items.iter().any(|i| i.action == action)
}

fn header(base: &ScreenRef) -> HeaderInfo {
    base.with(|s, cx| {
        let mut info = HeaderInfo::default();
        s.header(cx, &mut info);
        info
    })
    .unwrap()
}

fn findings_ssh<R>(base: &ScreenRef, f: impl FnOnce(&mut SshApprovals) -> R) -> R {
    base.with_as(|s: &mut FindingsScreen, _| f(s.ssh.as_mut().unwrap())).unwrap()
}

#[test]
fn findings_screen_reads_only_ssh_requests_when_slack_is_unavailable() {
    let mut f = Fixture::new();
    let base = findings::new();
    // The conversations' held review rounds are retired (core #228): Findings reads no project or session list.
    let mut all = routes();
    all.push(route("GET", "/projects", "read"));
    all.push(route("GET", "/sessions", "read"));
    set_routes(all);
    // The subtitle stays blank until a read lands, and again after one fails: the count is not known then.
    // So does the ⚑ badge: it counts only a fresh read.
    assert_eq!(header(&base).subtitle, "");
    assert_eq!(ssh_approvals::badge(), 0);
    let _pane = f.f.mount(&base);
    base.with(|s, cx| s.visible(cx, true));
    f.entered(0);
    // The first read under way shows as loading, not as a queue waiting for a refresh.
    assert!(!shows(&base, SSH_REFRESH));
    f.release(0);
    f.f.pump(1);
    assert!(shows(&base, SSH_REFRESH));
    assert_eq!(f.step(0).url.as_deref(), Some("https://example.com/api/v1/ssh/requests"));
    assert!(!header(&base).subtitle.is_empty());
    assert_eq!(ssh_approvals::badge(), 1);
    base.with(|s, cx| s.timer(cx, SSH_POLL as usize));
    f.complete(1);
    assert_eq!(f.step(1).url.as_deref(), Some("https://example.com/api/v1/ssh/requests"));
    {
        let mut d = f.step(2);
        d.status = 429;
        d.retry = Some("3600".into());
    }
    base.with(|s, cx| s.refresh(cx));
    f.complete(2);
    assert_eq!(f.step(2).url.as_deref(), Some("https://example.com/api/v1/ssh/requests"));
    base.with(|s, cx| s.timer(cx, SSH_POLL as usize));
    assert!(!findings_ssh(&base, |s| pending(&s.read)));
    assert_eq!(f.calls(), 3);
    assert_eq!(header(&base).subtitle, "");
    assert_eq!(ssh_approvals::badge(), 0);
    base.with(|s, cx| s.visible(cx, false));
    assert!(!findings_ssh(&base, |s| s.poller.running));
    base.with(|s, cx| s.timer(cx, SSH_POLL as usize));
    assert_eq!(f.calls(), 3);
    base.destroy();
}

#[test]
fn findings_screen_without_ssh_approvals_says_why_and_reads_nothing() {
    // A token that cannot list SSH approvals, or a server without them, gets a reason, no request and no count.
    for i in 0..2 {
        let mut f = Fixture::new();
        if i == 0 {
            f.f.set_permission("read");
        } else {
            set_routes(Vec::new());
        }
        let base = findings::new();
        let _pane = f.f.mount(&base);
        base.with(|s, cx| {
            s.visible(cx, true);
            s.refresh(cx);
        });
        assert_eq!(f.calls(), 0);
        let doc = testing::draw(&base);
        assert!(!doc.items.is_empty());
        assert!(doc.items.iter().all(|i| i.action != SSH_REFRESH));
        assert_eq!(header(&base).subtitle, "");
        base.destroy();
    }
}

#[test]
fn findings_screen_shows_the_first_read_of_a_changed_device_loading() {
    let mut f = Fixture::new();
    let base = findings::new();
    let _pane = f.f.mount(&base);
    base.with(|s, cx| s.visible(cx, true));
    f.complete(0);
    assert!(shows(&base, SSH_REFRESH));
    // The device's details change while Findings is open: the next frame reads the new scope and shows it loading.
    set_label("Verified device");
    let doc = testing::draw(&base);
    assert!(testing::find(&doc, LOADING).is_some());
    assert!(doc.items.iter().all(|i| i.action != SSH_REFRESH));
    f.entered(1);
    assert_eq!(f.step(1).url.as_deref(), Some("https://example.com/api/v1/ssh/requests"));
    f.release(1);
    f.f.pump(1);
    assert!(shows(&base, SSH_REFRESH));
    base.destroy();
}

/// Lays the pane out as a paint would; whether its doc finds `LOADING`, and whether it has `SSH_REFRESH`.
fn paint(pane: &crate::pane::Pane) -> (bool, bool) {
    pane.relayout();
    pane.layout_now();
    pane.with_doc(|d| (testing::find(d, LOADING).is_some(), d.items.iter().any(|i| i.action == SSH_REFRESH)))
}

#[test]
fn findings_screen_shows_loading_while_a_changed_device_waits_for_the_app_to_return() {
    for cooldown in [false, true] {
        let mut f = Fixture::new();
        let base = findings::new();
        let pane = f.f.mount(&base);
        pane.push(base.clone());
        f.complete(0);
        if cooldown {
            let scope = findings_ssh(&base, |s| s.scope.clone());
            queue_mut(&scope, |q| q.retry_until = now() + 3600.0);
        }
        // The device changes while the app is in the background: nothing is read until it returns, and the frame says so.
        with_store(|s| s.active = false);
        set_label("Verified device");
        let (loading, refresh) = paint(&pane);
        assert!(loading);
        assert!(!refresh);
        assert_eq!(f.calls(), 1);
        // Back in front, the view catches up and is drawn again: its new read under way, or Refresh in a cooldown it kept.
        with_store(|s| s.active = true);
        base.with(|s, cx| s.activated(cx, true));
        if cooldown {
            let (loading, refresh) = paint(&pane);
            assert!(refresh);
            assert!(!loading);
            assert_eq!(f.calls(), 1);
        } else {
            f.entered(1);
            f.release(1);
            f.f.pump(1);
            assert!(paint(&pane).1);
        }
        // The pane owns the screen; the fixture destroys it.
    }
}

#[test]
fn ssh_refusal_redacts_metadata_but_retains_decision_interlocks() {
    for inflight in [false, true] {
        let f = Fixture::new();
        let mut a = SshApprovals::new(&f.owner);
        let mut b = SshApprovals::new(&f.owner);
        a.visible(true);
        f.complete(0);
        b.visible(true);
        f.complete(1);
        let token = draw(&mut a);
        f.step(2).fail = true;
        a.action(SSH_APPROVE, token);
        f.entered(2);
        f.step(3).status = 403;
        b.refresh();
        f.entered(3);
        if inflight {
            f.complete(3);
            f.complete(2);
        } else {
            f.complete(2);
            f.complete(3);
        }
        assert_eq!(queue(&b.scope).rows.count(), 0);
        assert!(!decision(&b.scope, "fake-request").is_null());
        queue_mut(&b.scope, |q| q.retry_until = 0.0);
        b.refresh();
        f.complete(4);
        assert!(queue(&b.scope).fresh);
        assert_eq!(draw(&mut b), 0);
        b.action(SSH_DENY, token);
        assert!(!pending(&b.write));
    }
}

#[test]
fn ssh_approval_catalog_token_gating_and_exact_wire() {
    let f = Fixture::new();
    f.f.set_permission("read");
    let mut s = SshApprovals::new(&f.owner);
    s.visible(true);
    assert!(!pending(&s.read));
    assert_eq!(draw(&mut s), 0);
    s.action(SSH_APPROVE, 1);
    assert_eq!(f.calls(), 0);
    drop(s);
    f.f.set_permission("manage");
    let mut s = SshApprovals::new(&f.owner);
    set_routes(Vec::new());
    s.visible(true);
    assert!(!pending(&s.read));
    set_routes(routes());
    s.refresh();
    f.entered(0);
    {
        let d = f.step(0);
        assert_eq!(d.method.as_deref(), Some("GET"));
        assert_eq!(d.url.as_deref(), Some("https://example.com/api/v1/ssh/requests"));
        assert!(d.body.is_none());
    }
    f.complete(0);
    assert_eq!(ssh_approvals::badge(), 1);
    let token = draw(&mut s);
    assert_ne!(token, 0);
    set_routes(routes()[..1].to_vec());
    s.action(SSH_APPROVE, token);
    assert!(!pending(&s.write));
    set_routes(routes());
    f.f.set_permission("read");
    s.action(SSH_APPROVE, token);
    assert!(!pending(&s.write));
    f.f.set_permission("manage");
    // A subsequent read invalidates the exact prior drawing, even when the payload is identical.
    s.refresh();
    f.complete(1);
    s.action(SSH_APPROVE, token);
    assert!(!pending(&s.write));
    let token = draw(&mut s);
    f.step(2).answer = r#"{"request":{"id":"fake-request","status":"running"}}"#.into();
    s.action(SSH_APPROVE, token);
    f.entered(2);
    {
        let d = f.step(2);
        assert_eq!(d.method.as_deref(), Some("POST"));
        assert_eq!(d.url.as_deref(), Some("https://example.com/api/v1/ssh/requests/fake-request/decision"));
        let body = d.body.as_ref().unwrap();
        assert_eq!(body.count(), 1);
        assert_eq!(body.get("decision").str(), Some("approve"));
    }
    s.action(SSH_APPROVE, token);
    assert_eq!(f.calls(), 3);
    f.complete(2);
    assert_eq!(ssh_approvals::badge(), 0);
    assert_eq!(draw(&mut s), 0);
}

#[test]
fn ssh_approval_multiple_views_and_uncertain_teardown() {
    let f = Fixture::new();
    let mut a = SshApprovals::new(&f.owner);
    let mut b = SshApprovals::new(&f.owner);
    a.visible(true);
    f.complete(0);
    b.visible(true);
    f.complete(1);
    let ta = draw(&mut a);
    let tb = draw(&mut b);
    assert!(ta != 0 && tb != 0);
    f.step(2).fail = true;
    a.action(SSH_DENY, ta);
    f.entered(2);
    {
        let d = f.step(2);
        let body = d.body.as_ref().unwrap();
        assert_eq!(body.get("decision").str(), Some("deny"));
        assert_eq!(body.count(), 1);
    }
    b.action(SSH_APPROVE, tb);
    assert!(!pending(&b.write));
    drop(a);
    f.complete(2); // No UI owner remains for the write finalizer.
    assert!(!queue(&b.scope).fresh);
    assert!(queue(&b.scope).error.is_some());
    assert_eq!(draw(&mut b), 0);
    queue_mut(&b.scope, |q| q.retry_until = 0.0);
    b.refresh();
    f.complete(3);
    assert!(queue(&b.scope).fresh);
    assert_eq!(draw(&mut b), 0); // Pending on the server never silently unlocks an uncertain decision.
    drop(b);
    let mut b = SshApprovals::new(&f.owner);
    b.visible(true);
    f.complete(4);
    assert_eq!(draw(&mut b), 0);
    // Another request is independent of that interlock.
    let mut answer = Json::parse_str(&ssh_requests()).unwrap();
    answer.get_mut("requests").and_then(|r| r.at_mut(0)).unwrap().set("id", "another-request");
    f.step(5).answer = answer.serialize(false);
    b.refresh();
    f.complete(5);
    let tb = draw(&mut b);
    assert_ne!(tb, 0);
    f.step(6).answer = r#"{"request":{"id":"another-request","status":"denied"}}"#.into();
    b.action(SSH_DENY, tb);
    f.entered(6);
    assert_eq!(f.step(6).url.as_deref(), Some("https://example.com/api/v1/ssh/requests/another-request/decision"));
    f.complete(6);
    assert_eq!(draw(&mut b), 0);
}

#[test]
fn ssh_approval_cooldown_and_stale_scope_completions() {
    let f = Fixture::new();
    let mut a = SshApprovals::new(&f.owner);
    let mut b = SshApprovals::new(&f.owner);
    {
        let mut d = f.step(0);
        d.status = 429;
        d.retry = Some("3600".into());
    }
    a.visible(true);
    f.entered(0);
    // C: the same request stays in the slot.
    a.refresh();
    assert!(pending(&a.read));
    assert_eq!(f.calls(), 1);
    b.visible(true);
    f.entered(1);
    f.complete(0);
    let until = queue(&a.scope).retry_until;
    assert!(until >= now() + 3598.0);
    f.complete(1);
    assert!(!queue(&b.scope).fresh);
    assert_eq!(queue(&b.scope).retry_until, until);
    a.visible(false);
    a.visible(true);
    b.refresh();
    assert!(!pending(&a.read));
    assert!(!pending(&b.read));
    drop(a);
    let mut a = SshApprovals::new(&f.owner);
    a.visible(true);
    assert!(!pending(&a.read));
    queue_mut(&a.scope, |q| q.retry_until = 0.0);
    a.refresh();
    f.complete(2);
    assert!(queue(&a.scope).fresh);
    assert_ne!(draw(&mut a), 0);
    // Access revocation invalidates both views and suppresses an older successful read.
    a.refresh();
    f.entered(3);
    b.refresh();
    f.entered(4);
    f.step(3).status = 403;
    f.complete(3);
    f.complete(4);
    assert_eq!(queue(&b.scope).rows.count(), 0);
    assert_eq!(draw(&mut b), 0);
    queue_mut(&a.scope, |q| q.retry_until = 0.0);
    a.refresh();
    f.entered(5);
    f.f.set_permission("read");
    f.complete(5);
    assert_eq!(draw(&mut a), 0);
    f.f.set_permission("admin");
    queue_mut(&a.scope, |q| q.retry_until = 0.0);
    a.refresh();
    f.entered(6);
    let original = with_store(|s| s.client.take());
    f.complete(6);
    assert_eq!(draw(&mut a), 0);
    with_store(|s| s.client = original);
    a.refresh();
    f.entered(7);
    drop(a);
    {
        let mut d = f.step(7);
        d.status = 429;
        d.retry = Some("7200".into());
    }
    f.complete(7);
    assert!(queue(&b.scope).retry_until >= now() + 7198.0);
}

#[test]
fn ssh_approval_expiry_refused_and_stale_clicks() {
    let f = Fixture::new();
    let mut s = SshApprovals::new(&f.owner);
    s.visible(true);
    f.complete(0);
    let old = draw(&mut s);
    let token = draw(&mut s);
    s.action(SSH_APPROVE, old);
    assert!(!pending(&s.write));
    queue_mut(&s.scope, |q| {
        let r = q.rows.get_mut("fake-request").and_then(|row| row.get_mut("request")).unwrap();
        r.set_num("expiresAt", 1.0);
    });
    s.action(SSH_APPROVE, token);
    assert!(!pending(&s.write));
    assert_eq!(draw(&mut s), 0);
    s.refresh();
    f.complete(1);
    let token = draw(&mut s);
    {
        let mut d = f.step(2);
        d.status = 400;
        d.answer = r#"{"error":"SSH request is no longer awaiting approval"}"#.into();
    }
    s.action(SSH_DENY, token);
    f.complete(2);
    assert!(!queue(&s.scope).fresh);
    assert!(queue(&s.scope).error.is_some());
    assert_eq!(draw(&mut s), 0);
    queue_mut(&s.scope, |q| q.retry_until = 0.0);
    f.step(3).answer = r#"{"requests":[]}"#.into();
    s.refresh();
    f.complete(3);
    assert_eq!(ssh_approvals::badge(), 0);
    assert_eq!(draw(&mut s), 0);
    s.visible(false);
    s.action(SSH_APPROVE, token);
    assert!(!pending(&s.write));
}

#[test]
fn findings_shows_slack_requests_and_sends_both_decisions() {
    use crate::slack_approvals;
    for (action, decision, status) in [(slack_approvals::APPROVE, "approve", "sent"), (slack_approvals::DENY, "deny", "denied")] {
        let mut all = routes();
        all.push(route("GET", "/slack/requests", "manage"));
        all.push(route("POST", "/slack/requests/{id}/decision", "manage"));
        let f = ScreenFixture::new(all);
        f.state().read_response = Some(r#"{"requests":[]}"#.into());
        f.state().write_response = Some(format!(r#"{{"request":{{"status":"{status}"}}}}"#));
        f.wrap_transport(|t, r| {
            if r.url.ends_with("/slack/requests") && t.state().writes == 0 {
                return Ok(TransportResponse {
                    status: 200, content_type: Some("application/json".into()), retry_after: None,
                    body: br#"{"requests":[{"id":"slack-1","status":"pending","workspaceLabel":"Acme","sendsAs":"sam","to":{"id":"U1","label":"Alex"},"text":"Please check the build"}]}"#.to_vec(),
                });
            }
            t.round_trip(r)
        });
        let screen = findings::new();
        screen.with(|s, cx| s.visible(cx, true));
        f.pump(2);
        let doc = testing::draw(&screen);
        assert!(testing::find(&doc, "Please check the build").is_some());
        assert!(doc.items.iter().any(|item| item.action == SSH_REFRESH));
        let item = doc.items.iter().find(|item| item.action == action).expect("Slack decision control");
        testing::action(&screen, item.action, item.arg);
        f.pump(2);
        assert_eq!(f.writes(), 1);
        {
            let sent = f.state();
            assert_eq!(sent.method.as_deref(), Some("POST"));
            assert_eq!(sent.url.as_deref(), Some("https://example.com/api/v1/slack/requests/slack-1/decision"));
            assert_eq!(sent.body, Json::parse_str(&format!(r#"{{"decision":"{decision}"}}"#)));
        }
        assert!(testing::find(&testing::draw(&screen), "Please check the build").is_none());
        screen.destroy();
    }
}

#[test]
fn findings_hides_slack_decisions_without_route_or_manage_permission() {
    use crate::slack_approvals;
    for (permission, decision_route) in [("manage", false), ("read", true)] {
        let mut routes = vec![route("GET", "/slack/requests", "read")];
        if decision_route {
            // Advertise the decision to read tokens so this also exercises the local manage gate.
            routes.push(route("POST", "/slack/requests/{id}/decision", "read"));
        }
        let f = ScreenFixture::new(routes);
        f.set_permission(permission);
        f.state().read_response = Some(r#"{"requests":[{"id":"slack-1","status":"pending","text":"A queued send"}]}"#.into());
        let screen = findings::new();
        screen.with(|s, cx| s.refresh(cx));
        f.pump(1);
        let doc = testing::draw(&screen);
        assert!(testing::find(&doc, "A queued send").is_some());
        for (action, text) in [(slack_approvals::APPROVE, "Approve Slack send"), (slack_approvals::DENY, "Deny Slack send")] {
            assert!(testing::find(&doc, text).is_none());
            testing::action(&screen, action, 0);
        }
        assert_eq!(f.writes(), 0);
        screen.destroy();
    }
}

#[test]
fn shared_findings_poll_picks_up_slack_requests_and_counts_both_queues() {
    use crate::pane::Pane;
    use crate::screens::projects;
    use std::sync::atomic::AtomicBool;

    let mut all = routes();
    all.push(route("GET", "/slack/requests", "manage"));
    let mut f = ScreenFixture::new(all);
    f.state().read_response = Some(ssh_requests());
    let queued = Arc::new(AtomicBool::new(false));
    let server_queue = queued.clone();
    f.wrap_transport(move |t, r| {
        if !r.url.ends_with("/slack/requests") {
            return t.round_trip(r);
        }
        let body: &[u8] = if server_queue.load(Ordering::Acquire) {
            br#"{"requests":[{"id":"slack-2","status":"pending","text":"Queued since the first poll"}]}"#
        } else {
            br#"{"requests":[]}"#
        };
        Ok(TransportResponse {
            status: 200, content_type: Some("application/json".into()), retry_after: None, body: body.to_vec(),
        })
    });

    let screen = findings::new();
    f.mount(&screen);
    let sidebar = Pane::create(f.dispatcher, true);
    sidebar.set_root(Some(projects::new()));
    screen.with(|s, cx| s.visible(cx, true));
    f.pump(2);
    assert!(testing::find(&testing::draw(&screen), "Queued since the first poll").is_none());
    projects::recount(Some(&sidebar));
    assert_eq!(projects::waiting(), 1);

    queued.store(true, Ordering::Release);
    screen.with(|s, cx| s.timer(cx, SSH_POLL as usize));
    f.pump(2);
    assert!(testing::find(&testing::draw(&screen), "Queued since the first poll").is_some());
    projects::recount(Some(&sidebar));
    assert_eq!(projects::waiting(), 2);

    screen.with(|s, cx| {
        s.visible(cx, false);
        s.timer(cx, SSH_POLL as usize);
    });
    projects::recount(Some(&sidebar));
    assert_eq!(projects::waiting(), 2);
    screen.destroy();
    sidebar.destroy();
}
