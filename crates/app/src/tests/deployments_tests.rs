use crate::doc::Doc;
use crate::screens::ScreenRef;
use crate::screens::pulls::{self, internal::{ACT_TAB, TAB_DEPLOYMENTS, TAB_FORGE, TAB_ISSUES}};
use crate::store::with_store;
use crate::testing::{ScreenFixture, action, click, draw, find, modal_answer};
use briareus_core::json::Json;
use briareus_core::models::{Project, Route};
use windows::Win32::UI::WindowsAndMessaging::{IDCANCEL, IDOK};

const CONFIG: &str = r#"{"environment":"production","workflow":"deploy.yml","workflowRef":"refs/heads/main","sourceRef":"release","revisionInput":"commit","requireChecks":true,"healthUrl":"https://example.com/health"}"#;
const HISTORY: &str = r#"[{"environment":"staging","sha":"previous-sha","state":"success","createdAt":"2026-12-09T19:00:00Z"}]"#;
const ATTEMPT: &str = r#"{"environment":"production","sha":"deploy-sha","state":"requested","at":"2026-12-10T19:00:00Z","acknowledged":false}"#;

fn routes(access: &str) -> Vec<Route> {
    [
        ("GET", "/deployments"), ("GET", "/deployments/config"), ("POST", "/deployments/config"),
        ("POST", "/deployments/plan"), ("POST", "/deployments/dispatch"), ("POST", "/deployments/acknowledge"),
    ].into_iter().map(|(method, path)| Route { method: method.into(), path: path.into(), access: access.into() }).collect()
}

fn board() -> ScreenRef {
    pulls::new(&Project { repo: "o/r".into(), ..Default::default() })
}

fn setup(attempt: &str) -> (ScreenFixture, ScreenRef) {
    let mut f = ScreenFixture::new(routes("admin"));
    f.state().read_response = Some(format!(r#"{{"config":{CONFIG},"attempt":{attempt},"history":{HISTORY}}}"#));
    let screen = board();
    f.mount(&screen);
    action(&screen, ACT_TAB, TAB_DEPLOYMENTS as isize);
    f.pump(2);
    (f, screen)
}

fn plan(f: &ScreenFixture, screen: &ScreenRef, checks: bool) {
    f.state().write_response = Some(format!(r#"{{"id":"server-plan","sha":"deploy-sha","config":{CONFIG},"checksPassed":{checks},"expiresAt":9999999999999}}"#));
    click(screen, "Plan deploy");
    f.pump(1);
    let state = f.state();
    assert_eq!(state.writes, 1);
    assert_eq!(state.method.as_deref(), Some("POST"));
    assert_eq!(state.url.as_deref(), Some("https://example.com/api/v1/deployments/plan?repo=o%2Fr"));
    assert!(state.body.is_none());
}

fn contains(doc: &Doc, needle: &str) -> bool {
    doc.items.iter().any(|i| i.text.as_deref().is_some_and(|t| t.contains(needle)))
}

#[test]
fn github_dispatch_requires_confirmation_and_uses_the_plan_id() {
    for answer in [IDCANCEL, IDOK] {
        let (f, screen) = setup("null");
        plan(&f, &screen, true);
        let doc = draw(&screen);
        assert!(contains(&doc, "deploy-sha"));
        assert!(contains(&doc, "deploy.yml"));
        assert!(contains(&doc, "production"));
        let dispatch = &doc.items[find(&doc, "Review and dispatch").unwrap()];
        assert_ne!(dispatch.action, 0);
        {
            let mut state = f.state();
            state.write_response = Some(ATTEMPT.into());
            state.block_write = answer == IDOK;
        }
        modal_answer(&screen, dispatch.action, dispatch.arg, answer.0, None);
        if answer == IDCANCEL {
            assert_eq!(screen.with(|s, cx| s.can_leave(cx)), Some(true));
            assert_eq!(f.writes(), 1);
            assert!(find(&draw(&screen), "Review and dispatch").is_none());
        } else {
            assert!(f.entered().wait(10000));
            assert_eq!(f.writes(), 2);
            {
                let state = f.state();
                assert_eq!(state.method.as_deref(), Some("POST"));
                assert_eq!(state.url.as_deref(), Some("https://example.com/api/v1/deployments/dispatch?repo=o%2Fr"));
                assert_eq!(state.body.as_ref(), Json::parse_str(r#"{"planId":"server-plan"}"#).as_ref());
            }
            assert_eq!(screen.with(|s, cx| s.can_leave(cx)), Some(false));
            action(&screen, ACT_TAB, TAB_ISSUES as isize);
            f.resume().set();
            f.pump(2); // Dispatch and its history reload.
            action(&screen, ACT_TAB, TAB_DEPLOYMENTS as isize);
            let doc = draw(&screen);
            assert!(contains(&doc, "requested") && contains(&doc, "deploy-sha"));
            assert!(find(&doc, "Acknowledge").is_some());
        }
        screen.destroy();
    }
}

#[test]
fn a_plan_with_failed_required_checks_cannot_be_dispatched() {
    let (f, screen) = setup("null");
    plan(&f, &screen, false);
    let doc = draw(&screen);
    assert!(contains(&doc, "not green"));
    assert_eq!(doc.items[find(&doc, "Review and dispatch").unwrap()].action, 0);
    assert_eq!(f.writes(), 1);
    screen.destroy();
}

#[test]
fn github_history_and_last_attempt_render_and_acknowledge_unblocks_planning() {
    let (f, screen) = setup(ATTEMPT);
    let doc = draw(&screen);
    assert!(contains(&doc, "previous-sha") && contains(&doc, "success"));
    assert!(contains(&doc, "deploy-sha") && contains(&doc, "requested"));
    assert_eq!(doc.items[find(&doc, "Plan deploy").unwrap()].action, 0);
    let acknowledged = ATTEMPT.replace("false", "true");
    f.state().write_response = Some(format!(r#"{{"config":{CONFIG},"attempt":{acknowledged}}}"#));
    click(&screen, "Acknowledge");
    f.pump(1);
    {
        let state = f.state();
        assert_eq!(state.method.as_deref(), Some("POST"));
        assert_eq!(state.url.as_deref(), Some("https://example.com/api/v1/deployments/acknowledge?repo=o%2Fr"));
        assert!(state.body.is_none());
    }
    let doc = draw(&screen);
    assert!(find(&doc, "Acknowledge").is_none());
    assert_ne!(doc.items[find(&doc, "Plan deploy").unwrap()].action, 0);
    screen.destroy();
}

#[test]
fn saving_configuration_posts_the_edited_fields() {
    let (f, screen) = setup("null");
    click(&screen, "Edit configuration");
    click(&screen, "Passing checks: Required");
    let expected = CONFIG.replace("true", "false");
    f.state().write_response = Some(expected.clone());
    click(&screen, "Save configuration");
    f.pump(2); // Configure and its history reload.
    {
        let state = f.state();
        assert_eq!(state.method.as_deref(), Some("POST"));
        assert_eq!(state.url.as_deref(), Some("https://example.com/api/v1/deployments/config?repo=o%2Fr"));
        assert_eq!(state.body.as_ref(), Json::parse_str(&expected).as_ref());
    }
    let doc = draw(&screen);
    assert!(find(&doc, "Edit configuration").is_some());
    assert!(find(&doc, "Save configuration").is_none());
    screen.destroy();
}

#[test]
fn deployment_tab_requires_admin_and_reads_and_controls_require_their_routes() {
    let (f, screen) = setup(ATTEMPT);
    let has_tab = || draw(&screen).items.iter().any(|i| i.action == ACT_TAB && i.arg == TAB_DEPLOYMENTS as isize);
    assert!(has_tab());
    with_store(|s| s.routes.retain(|r| r.method == "GET"));
    let doc = draw(&screen);
    for hidden in ["Acknowledge", "Plan deploy", "Edit configuration"] {
        assert!(find(&doc, hidden).is_none(), "{hidden}");
    }
    with_store(|s| s.routes = routes("manage"));
    f.set_permission("manage");
    assert!(!has_tab());
    f.set_permission("admin");
    with_store(|s| s.routes.retain(|r| r.method == "POST"));
    assert!(!has_tab());
    assert_eq!(f.reads(), 2);
    screen.destroy();
}

#[test]
fn the_deployments_tab_follows_forge() {
    let (_f, screen) = setup("null");
    with_store(|s| s.routes.extend([
        "/settings/forge/accounts", "/forge/accounts/{account}/servers", "/forge/accounts/{account}/servers/{server}/sites",
    ].map(|path| Route { method: "GET".into(), path: path.into(), access: "admin".into() })));
    let tabs: Vec<_> = draw(&screen).items.iter().filter(|i| i.action == ACT_TAB).map(|i| i.arg).collect();
    assert!(tabs.windows(2).any(|pair| pair == [TAB_FORGE as isize, TAB_DEPLOYMENTS as isize]));
    screen.destroy();
}

#[test]
fn a_dispatch_refusal_refreshes_the_recorded_attempt() {
    let (f, screen) = setup("null");
    plan(&f, &screen, true);
    let doc = draw(&screen);
    let dispatch = &doc.items[find(&doc, "Review and dispatch").unwrap()];
    let unknown = ATTEMPT.replace("requested", "unknown");
    {
        let mut state = f.state();
        state.read_response = Some(format!(r#"{{"config":{CONFIG},"attempt":{unknown},"history":{HISTORY}}}"#));
        state.write_status = 400;
        state.write_response = Some(r#"{"error":"Check GitHub Actions before requesting another deployment"}"#.into());
    }
    modal_answer(&screen, dispatch.action, dispatch.arg, IDOK.0, None);
    f.pump(3); // Dispatch refusal, configuration/attempt reload and history reload.
    let doc = draw(&screen);
    assert!(contains(&doc, "Check GitHub Actions"));
    assert!(contains(&doc, "unknown") && contains(&doc, "deploy-sha"));
    assert!(find(&doc, "Acknowledge").is_some());
    assert_eq!(doc.items[find(&doc, "Plan deploy").unwrap()].action, 0);
    assert_eq!(f.writes(), 2);
    screen.destroy();
}
