//! The project GitHub diagnostics (app/project_github.c), ported from tests/app_project_github_tests.c. The C suite
//! drives them through the project settings form; here they are hosted on their own (`TabScreen`), which is what the
//! form embeds. The suite's settings-list cases and the read-only form's save belong to the settings screens' port.

use crate::doc::Doc;
use crate::project::github::{ACT_PROJECT_GITHUB_CHECK, ACT_PROJECT_GITHUB_RELOAD, ProjectGithub, offered};
use crate::project::{ProjectTab, TabScreen};
use crate::screens::{Cx, ScreenRef};
use crate::store;
use crate::testing::{ScreenFixture, action, draw};
use briareus_core::models::Route;
use std::sync::{Arc, Mutex};

const IDENTITY: &str = r#"{"account":{"id":7,"label":"Production","login":"fixture-bot","globalFallback":false,"hasToken":true}}"#;
const FALLBACK: &str = r#"{"account":{"id":null,"label":"GITHUB_TOKEN","login":null,"globalFallback":true,"hasToken":true}}"#;
const HEALTH: &str = concat!(
    r#"{"account":{"label":"Production","login":"fixture-bot","globalFallback":false},"healthy":false,"#,
    r#""token":{"status":"valid","httpStatus":200},"scopes":{"status":"unknown","granted":null,"required":["repo"],"missing":null},"#,
    r#""repos":[{"repo":"o/r","status":"ok","accessible":true,"httpStatus":200},{"repo":"o/denied","status":"no_access","accessible":false,"httpStatus":403}],"#,
    r#""rateLimit":{"core":{"remaining":4997,"limit":5000,"resetAt":1700000000000},"graphql":{"remaining":4000,"limit":5000,"resetAt":1700000060000},"cooldownUntil":{"core":0,"graphql":0}}}"#
);

fn route(method: &str, path: &str, access: &str) -> Route {
    Route { method: method.into(), path: path.into(), access: access.into() }
}

fn routes() -> Vec<Route> {
    vec![
        route("GET", "/github/account", "read"),
        route("GET", "/settings/github/health", "admin"),
        route("GET", "/projects", "read"),
        route("GET", "/settings/projects", "admin"),
        route("POST", "/settings/projects", "admin"),
    ]
}

struct Form {
    f: ScreenFixture,
    s: ScreenRef,
    gets: Arc<Mutex<Vec<String>>>,
}

impl Form {
    fn last_get(&self) -> String {
        self.gets.lock().unwrap().last().cloned().unwrap_or_default()
    }
    fn g<R>(&self, f: impl FnOnce(&mut ProjectGithub, &Cx) -> R) -> R {
        self.s.with_as(|h: &mut TabScreen<ProjectGithub>, cx| f(&mut h.tab, cx)).expect("the host is not busy")
    }
    fn doc(&self) -> Doc {
        draw(&self.s)
    }
    fn contains(&self, text: &str) -> bool {
        self.doc().items.iter().any(|i| i.text.as_deref().is_some_and(|t| t.contains(text)))
    }
    fn has_action(&self, a: i32) -> bool {
        self.doc().items.iter().any(|i| i.action == a)
    }
    fn check_health(&self, response: &str) {
        self.f.state().read_response = Some(response.into());
        action(&self.s, ACT_PROJECT_GITHUB_CHECK, 0);
        self.f.pump(1);
        assert_eq!(self.last_get(), "https://example.com/api/v1/settings/github/health?repo=o%2Fr");
        assert_eq!(self.f.writes(), 0);
    }
}

fn setup_with(routes: Vec<Route>, permission: &str, identity: &str) -> Form {
    let mut f = ScreenFixture::new(routes);
    let gets = Arc::new(Mutex::new(Vec::new()));
    let seen = gets.clone();
    f.wrap_transport(move |inner, r| {
        if r.method == "GET" {
            seen.lock().unwrap().push(r.url.to_string());
        }
        inner.round_trip(r)
    });
    f.set_permission(permission);
    let s = TabScreen::new(Some("settings-project:o/r"), "Project", |host| ProjectGithub::new(host, Some("o/r")));
    f.mount(&s);
    f.state().read_response = Some(identity.into());
    s.with_as(|h: &mut TabScreen<ProjectGithub>, cx| h.tab.open(cx));
    if store::supports("github_account") {
        f.pump(1);
    }
    Form { f, s, gets }
}

fn setup(permission: &str, identity: &str) -> Form {
    setup_with(routes(), permission, identity)
}

#[test]
fn identity_read_permissions_and_fallback() {
    let form = setup("read", FALLBACK);
    assert_eq!(form.last_get(), "https://example.com/api/v1/github/account?repo=o%2Fr");
    assert!(form.g(|g, _| g.account.as_ref().is_some_and(|a| a.get("globalFallback").bool_is(true))));
    assert!(form.contains("GITHUB_TOKEN"));
    assert!(!form.has_action(ACT_PROJECT_GITHUB_CHECK));
    action(&form.s, ACT_PROJECT_GITHUB_CHECK, 0);
    assert_eq!(form.f.reads(), 1);
    assert_eq!(form.f.writes(), 0);
    form.s.destroy();

    let form = setup("admin", IDENTITY);
    assert!(form.contains("fixture-bot"));
    assert!(form.contains("Production"));
    assert!(form.has_action(ACT_PROJECT_GITHUB_CHECK));
    form.s.destroy();

    // An older server hides account identity and diagnostics, and issues neither read.
    let form = setup_with(vec![route("GET", "/settings/projects", "admin")], "admin", IDENTITY);
    assert!(!form.has_action(ACT_PROJECT_GITHUB_CHECK));
    assert!(!offered());
    assert_eq!(form.f.reads(), 0);
    form.s.destroy();
}

#[test]
fn health_unknown_scopes_denied_repo_and_rates() {
    let form = setup("admin", IDENTITY);
    form.check_health(HEALTH);
    assert!(form.g(|g, _| g.health.as_ref().is_some_and(|h| h.get("healthy").bool_is(false))));
    assert_eq!(form.g(|g, _| g.health.as_ref().and_then(|h| h.get("scopes").get("status").dup_str())).as_deref(), Some("unknown"));
    for text in ["Scopes: unknown", "o/denied: no_access", "4997 / 5000", "4000 / 5000", "2023-11-14 22:13:20 UTC", "2023-11-14 22:14:20 UTC"] {
        assert!(form.contains(text), "{text}");
    }
    assert_eq!(form.f.reads(), 2);
    assert!(form.g(|g, _| g.health_error.is_none()));
    // Rechecking replaces the old report, including known missing scopes.
    form.check_health(r#"{"healthy":false,"token":{"status":"valid"},"scopes":{"status":"missing","missing":["repo","admin:repo_hook"]},"repos":[],"rateLimit":null}"#);
    assert!(form.contains("repo, admin:repo_hook"));
    assert!(!form.contains("o/denied"));
    form.s.destroy();
}

#[test]
fn rate_limited_and_registry_error_stay_until_manual_retry() {
    let form = setup("admin", IDENTITY);
    form.check_health(concat!(
        r#"{"account":{"globalFallback":true},"healthy":false,"token":{"status":"rate_limited","httpStatus":null},"#,
        r#""scopes":{"status":"unknown","missing":null},"repos":[{"repo":"o/r","status":"not_checked","accessible":null,"httpStatus":null}],"#,
        r#""rateLimit":{"core":{"remaining":0,"limit":5000,"resetAt":1700000000000},"cooldownUntil":{"core":1700000060000}}}"#
    ));
    assert!(form.contains("rate_limited"));
    assert!(form.contains("not_checked"));
    assert!(!form.contains("HTTP 0"));
    assert_eq!(form.f.reads(), 2);
    form.f.state().read_status = 503;
    form.check_health(r#"{"error":"GitHub account registry is unavailable"}"#);
    assert!(form.g(|g, _| g.health.is_none() && g.health_error.is_some()));
    assert!(form.contains("GitHub account registry is unavailable"));
    for _ in 0..3 {
        form.doc();
        form.g(|g, cx| g.open(cx));
    }
    assert_eq!(form.f.reads(), 3);
    assert!(form.g(|g, _| g.health_request.is_none()));
    // The identity endpoint also keeps a 503 visible without repeated reads from layout.
    action(&form.s, ACT_PROJECT_GITHUB_RELOAD, 0);
    form.f.pump(1);
    assert!(form.g(|g, _| g.identity_error.is_some()));
    form.doc();
    assert_eq!(form.f.reads(), 4);
    assert!(form.has_action(ACT_PROJECT_GITHUB_RELOAD));
    form.f.state().read_status = 200;
    form.check_health(HEALTH);
    assert!(form.g(|g, _| g.health_error.is_none()));
    form.s.destroy();
}

#[test]
fn health_scope_change_and_cancel() {
    let form = setup("admin", IDENTITY);
    form.check_health(HEALTH);
    form.f.set_permission("read");
    form.f.state().read_response = Some(FALLBACK.into());
    form.doc();
    form.f.pump(1);
    assert!(form.g(|g, _| g.health.is_none() && g.health_error.is_none()));
    assert!(!form.has_action(ACT_PROJECT_GITHUB_CHECK));
    form.s.destroy();

    let form = setup("admin", IDENTITY);
    {
        let mut st = form.f.state();
        st.block_read = true;
        st.read_response = Some(HEALTH.into());
    }
    action(&form.s, ACT_PROJECT_GITHUB_CHECK, 0);
    assert!(form.f.entered().wait(10000));
    form.s.destroy();
    form.f.resume().set();
    // The cancelled check's answer is dropped: nothing reaches the destroyed host.
    let end = std::time::Instant::now() + std::time::Duration::from_millis(300);
    while std::time::Instant::now() < end {
        store::dispatch();
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
}
