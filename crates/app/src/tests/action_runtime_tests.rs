//! Port of tests/app_action_runtime_tests.c: the runtime selection of a CLI-restricted action, over the screen
//! fixture's transport.
//!
//! The C suite also drives the pull request screens and the runtime dialog with this selection (both submit paths,
//! the round-limit prompt, owner replacement, stale action completions, the popup's model list). Those cases belong to
//! the ports of screens::pulls and dialog_action_runtime and are listed there; here are the selection's own cases.

use crate::action_runtime::ActionRuntime;
use crate::store::with_store;
use crate::testing::ScreenFixture;
use briareus_core::cache::DiskCache;
use briareus_core::models::{Route, RuntimeChoice};
use std::sync::{Arc, Mutex};

const RUNTIMES: &str = concat!(
    "{\"default\":{\"providerId\":1,\"model\":\"gpt\",\"effort\":\"high\"},\"providers\":[",
    "{\"id\":1,\"label\":\"Codex label is not identity\",\"available\":true,\"models\":[{\"id\":\"gpt\"}]},",
    "{\"id\":2,\"label\":\"Custom account\",\"available\":true,\"defaultModel\":\"opus\",\"models\":[",
    "{\"id\":\"opus\",\"efforts\":[\"low\",\"high\"],\"defaultEffort\":\"high\"},",
    "{\"id\":\"sonnet\",\"efforts\":[\"medium\"],\"defaultEffort\":\"medium\"}]}]}"
);
const PROVIDERS: &str =
    "{\"providers\":[{\"id\":1,\"binary\":\"claude\"},{\"id\":2,\"binary\":\"codex\",\"available\":true,\"auth\":{\"loggedIn\":true}}]}";

fn routes() -> Vec<Route> {
    let r = |m: &str, p: &str, a: &str| Route { method: m.into(), path: p.into(), access: a.into() };
    vec![
        r("GET", "/runtimes", "read"),
        r("GET", "/providers", "admin"),
        r("POST", "/actions", "manage"),
        r("GET", "/actions", "read"),
        r("POST", "/sessions", "manage"),
    ]
}

/// What the test's transport answers per URL (the C suite's `runtime_reply`, `provider_reply`, `provider_status`).
struct Replies {
    runtime: String,
    provider: String,
    provider_status: i32,
}

struct Setup {
    f: ScreenFixture,
    replies: Arc<Mutex<Replies>>,
    cache: Arc<DiskCache>,
}

impl Setup {
    fn replies(&self) -> std::sync::MutexGuard<'_, Replies> {
        self.replies.lock().unwrap()
    }
}

impl Drop for Setup {
    fn drop(&mut self) {
        self.cache.remove_all();
        with_store(|s| s.cache = None);
    }
}

fn setup(name: &str) -> Setup {
    let f = ScreenFixture::new(routes());
    let dir = std::env::temp_dir().join(format!("acr-{name}-{}", std::process::id()));
    let cache = Arc::new(DiskCache::new(dir));
    with_store(|s| s.cache = Some(cache.clone()));
    let replies =
        Arc::new(Mutex::new(Replies { runtime: RUNTIMES.into(), provider: PROVIDERS.into(), provider_status: 200 }));
    {
        let mut s = f.state();
        s.write_status = 201;
        s.write_response = Some("{\"session\":{\"id\":\"review-fixture\",\"status\":\"preparing\",\"activity\":\"review\"}}".into());
    }
    let shared = replies.clone();
    f.wrap_transport(move |t, r| {
        let saved_status = {
            let replies = shared.lock().unwrap();
            let mut s = t.state();
            if r.url.contains("/runtimes?") {
                s.read_response = Some(replies.runtime.clone());
            } else if r.url.contains("/providers") {
                s.read_response = Some(replies.provider.clone());
            }
            let saved = s.read_status;
            if r.url.contains("/providers") {
                s.read_status = replies.provider_status;
            }
            saved
        };
        let answer = t.round_trip(r);
        t.state().read_status = saved_status;
        answer
    });
    Setup { f, replies, cache }
}

fn manage_on_project() {
    with_store(|s| {
        s.device.permission = "manage".into();
        s.device.repos = vec!["o/r".into()];
    });
}

fn load(f: &ScreenFixture) -> std::rc::Rc<std::cell::RefCell<ActionRuntime>> {
    let runtime = ActionRuntime::new("o/r", Some("codex"), true, None);
    ActionRuntime::load(&runtime);
    f.pump(2);
    runtime
}

#[test]
fn review_selects_valid_codex_runtime() {
    let s = setup("valid");
    let runtime = load(&s.f);
    let mut r = runtime.borrow_mut();
    assert!(r.ready);
    assert_eq!(r.choice.provider_id, 2);
    assert_eq!(r.choice.model.as_deref(), Some("opus"));
    assert_eq!(r.choice.effort.as_deref(), Some("high"));
    assert!(!r.select(1, Some("gpt"), None));
    assert!(!r.select(2, Some("gpt"), None));
    assert!(!r.select(2, Some("opus"), Some("max")));
    assert!(r.select(2, Some("opus"), Some("low")));
    assert_eq!(r.choice.effort.as_deref(), Some("low"));
    assert!(r.select(2, Some("sonnet"), None));
    assert_eq!(r.choice.effort.as_deref(), Some("medium"));
    let chosen = r.take().expect("a runtime is chosen");
    assert_eq!(chosen, RuntimeChoice { provider_id: 2, model: Some("sonnet".into()), effort: Some("medium".into()) });
    // The C test goes on to submit `chosen` from the board and the pull request (screens::pulls).
    assert_eq!(s.f.writes(), 0);
}

#[test]
fn review_honors_compatible_project_default_and_manage_runtime_metadata() {
    let s = setup("compatible");
    s.replies().runtime = "{\"default\":{\"providerId\":2,\"model\":\"opus\",\"effort\":\"low\"},\"providers\":[{\"id\":2,\"label\":\"Account\",\"models\":[{\"id\":\"opus\",\"efforts\":[\"low\",\"high\"],\"defaultEffort\":\"high\"}]}]}".into();
    manage_on_project();
    let runtime = ActionRuntime::new("o/r", Some("codex"), true, None);
    ActionRuntime::load(&runtime);
    s.f.pump(1);
    let mut r = runtime.borrow_mut();
    assert!(r.ready && r.server_default);
    assert_eq!(r.choice.effort.as_deref(), Some("low"));
    assert_eq!(s.f.reads(), 1);
    let chosen = r.take().expect("the server default is taken");
    assert_eq!(chosen.provider_id, 0);
    assert!(chosen.model.is_none() && chosen.effort.is_none());
    assert!(!r.select(2, Some("opus"), Some("high")));
    with_store(|s| s.device.repos.clear());
    assert!(r.take().is_none());
}

#[test]
fn review_rejects_unavailable_runtime_and_denied_identity_access_without_writes() {
    let s = setup("unavailable");
    s.replies().provider =
        "{\"providers\":[{\"id\":1,\"binary\":\"claude\"},{\"id\":2,\"binary\":\"codex\",\"auth\":{\"loggedIn\":false}}]}".into();
    let runtime = load(&s.f);
    assert!(!runtime.borrow().ready);
    assert!(runtime.borrow().error.is_some());
    drop(runtime);
    manage_on_project();
    let runtime = ActionRuntime::new("o/r", Some("codex"), true, None);
    ActionRuntime::load(&runtime);
    s.f.pump(1);
    assert!(runtime.borrow().ready && runtime.borrow().server_default);
    assert!(runtime.borrow().error.is_none());
    assert_eq!(s.f.reads(), 3);
    drop(runtime);
    s.f.set_permission("read");
    let runtime = ActionRuntime::new("o/r", Some("codex"), true, None);
    ActionRuntime::load(&runtime);
    assert!(runtime.borrow().read.is_none());
    assert!(runtime.borrow().error.is_some());
    drop(runtime);
    assert_eq!(s.f.writes(), 0);
}

#[test]
fn review_runtime_cancellation_and_stale_connection_token_permission_cannot_submit() {
    for change in 0..4 {
        let s = setup(&format!("cancel{change}"));
        s.f.state().block_read = true;
        let changes = std::rc::Rc::new(std::cell::Cell::new(0));
        let count = changes.clone();
        let runtime = ActionRuntime::new("o/r", Some("codex"), true, Some(std::rc::Rc::new(move || count.set(count.get() + 1))));
        ActionRuntime::load(&runtime);
        assert!(s.f.entered().wait(5000));
        let original = with_store(|s| s.client.clone());
        let mut runtime = Some(runtime);
        match change {
            0 => runtime = None,
            1 => with_store(|s| s.client = None),
            2 => with_store(|s| s.device.id = "another-token".into()),
            _ => s.f.set_permission("read"),
        }
        s.f.resume().set();
        s.f.pump(1);
        if let Some(runtime) = runtime {
            let mut r = runtime.borrow_mut();
            assert!(!r.ready);
            assert!(r.take().is_none());
            assert_eq!(r.error.as_deref(), Some("Connection or permission changed. Close and reopen this action."));
            assert_eq!(changes.get(), 1);
        } else {
            assert_eq!(changes.get(), 0);
        }
        assert_eq!(s.f.writes(), 0);
        assert_eq!(s.f.reads(), 1);
        with_store(|s| s.client = original);
    }
}

#[test]
fn review_default_fallback_requires_an_available_default_and_the_supported_review_contract() {
    let s = setup("fallback");
    manage_on_project();
    for scenario in 0..3 {
        s.replies().runtime = if scenario == 0 { "{\"default\":null,\"providers\":[]}".into() } else { RUNTIMES.into() };
        let runtime = ActionRuntime::new("o/r", Some("codex"), scenario != 1, None);
        ActionRuntime::load(&runtime);
        s.f.pump(1);
        let mut r = runtime.borrow_mut();
        if scenario < 2 {
            assert!(!r.ready);
            assert!(r.error.is_some());
        } else {
            assert!(r.ready && r.server_default);
            with_store(|s| s.device.id = "replacement-token".into());
            assert!(r.take().is_none());
        }
    }
    assert_eq!(s.f.writes(), 0);
}

#[test]
fn a_closed_selection_is_never_current_and_its_read_is_cancelled() {
    let s = setup("closed");
    s.f.state().block_read = true;
    let runtime = ActionRuntime::new("o/r", Some("codex"), true, None);
    ActionRuntime::load(&runtime);
    assert!(s.f.entered().wait(5000));
    runtime.borrow_mut().close();
    assert!(!runtime.borrow().current());
    s.f.resume().set();
    s.f.pump(1);
    assert!(runtime.borrow().error.is_none());
    assert!(runtime.borrow().raw.is_null());
}
