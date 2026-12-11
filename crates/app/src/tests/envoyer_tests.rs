use crate::screens::ScreenRef;
use crate::screens::pulls::{self, internal::{ACT_TAB, TAB_ENVOYER, TAB_FORGE, TAB_ISSUES}};
use crate::store::with_store;
use crate::testing::{ScreenFixture, action, click, draw, find, modal_answer};
use briareus_core::api::TransportResponse;
use briareus_core::json::Json;
use briareus_core::models::{Project, Route};
use std::sync::{Arc, Mutex};
use windows::Win32::UI::WindowsAndMessaging::{IDCANCEL, IDOK};

const ACCOUNT: &str = "1791403200000";
const PREFIX: &str = "/api/v1/envoyer/accounts/1791403200000/projects/3";
const SECRET: &str = "fixture-hidden-token";

fn routes() -> Vec<Route> {
    [
        ("GET", "/envoyer/accounts", "read"),
        ("GET", "/envoyer/accounts/{id}/projects", "manage"),
        ("GET", "/envoyer/accounts/{id}/projects/{project}", "manage"),
        ("GET", "/envoyer/accounts/{id}/projects/{project}/servers", "manage"),
        ("GET", "/envoyer/accounts/{id}/projects/{project}/deployments", "manage"),
        ("POST", "/envoyer/accounts/{id}/projects/{project}/deployments", "manage"),
        ("GET", "/envoyer/accounts/{id}/projects/{project}/deployments/{deployment}", "manage"),
    ].into_iter().map(|(method, path, access)| Route { method: method.into(), path: path.into(), access: access.into() }).collect()
}

fn board() -> ScreenRef {
    pulls::new(&Project { repo: "o/r".into(), ..Default::default() })
}

fn setup(include_deploy: bool) -> (ScreenFixture, ScreenRef, Arc<Mutex<Vec<String>>>) {
    let mut catalog = routes();
    if !include_deploy {
        catalog.retain(|r| r.method == "GET");
    }
    let mut f = ScreenFixture::new(catalog);
    f.set_permission("manage");
    let reads = Arc::new(Mutex::new(Vec::new()));
    let seen = reads.clone();
    f.wrap_transport(move |transport, req| {
        if req.method != "GET" {
            return transport.round_trip(req);
        }
        let url = req.url.strip_prefix("https://example.com").unwrap();
        seen.lock().unwrap().push(url.to_string());
        let path = url.split('?').next().unwrap();
        let body = if path == "/api/v1/envoyer/accounts" {
            format!(r#"{{"accounts":[{{"id":{ACCOUNT},"label":"Acme","repo":"o/r","token":"{SECRET}"}}]}}"#)
        } else if path == format!("/api/v1/envoyer/accounts/{ACCOUNT}/projects") {
            r#"{"projects":[{"id":3,"name":"Release project","plain_repository":"o/r","branch":"develop"}]}"#.into()
        } else if path == PREFIX {
            format!(r#"{{"project":{{"id":3,"name":"Release project","plain_repository":"o/r","branch":"main","token":"{SECRET}"}}}}"#)
        } else if path == format!("{PREFIX}/servers") {
            r#"{"servers":[{"id":1,"name":"web-1","ip_address":"server.example.com","connection_status":"connected"}]}"#.into()
        } else if path == format!("{PREFIX}/deployments") {
            r#"{"deployments":[{"id":9,"status":"finished","commit_branch":"main","commit_message":"Release fixture"}]}"#.into()
        } else if path == format!("{PREFIX}/deployments/9") {
            format!(r#"{{"deployment":{{"id":9,"status":"finished","commit_branch":"main","project":{{"token":"{SECRET}"}},"processes":[{{"name":"Activate release","server_name":"web-1","status":"finished"}}]}}}}"#)
        } else {
            return transport.round_trip(req);
        };
        Ok(TransportResponse { status: 200, content_type: Some("application/json".into()), retry_after: None, body: body.into_bytes() })
    });
    let screen = board();
    f.mount(&screen);
    action(&screen, ACT_TAB, TAB_ENVOYER as isize);
    f.pump(1);
    click(&screen, "Acme");
    f.pump(1);
    click(&screen, "Release project · o/r");
    f.pump(3);
    (f, screen, reads)
}

#[test]
fn deploy_uses_the_selected_account_and_project_only_after_confirmation() {
    for answer in [IDCANCEL, IDOK] {
        let (f, screen, _) = setup(true);
        f.state().write_response = Some(r#"{"ok":true}"#.into());
        let doc = draw(&screen);
        let deploy = &doc.items[find(&doc, "Deploy").unwrap()];
        assert_ne!(deploy.action, 0);
        assert_eq!(f.writes(), 0);
        f.state().block_write = answer == IDOK;
        modal_answer(&screen, deploy.action, deploy.arg, answer.0, None);
        if answer == IDOK {
            assert!(f.entered().wait(10000));
            assert_eq!(f.writes(), 1);
            {
                let state = f.state();
                assert_eq!(state.method.as_deref(), Some("POST"));
                let url = format!("https://example.com{PREFIX}/deployments");
                assert_eq!(state.url.as_deref(), Some(url.as_str()));
                assert_eq!(state.body.as_ref(), Json::parse_str(r#"{"repo":"o/r"}"#).as_ref());
            }
            assert_eq!(screen.with(|s, cx| s.can_leave(cx)), Some(false));
            action(&screen, ACT_TAB, TAB_ISSUES as isize);
            f.resume().set();
            f.pump(2); // Deploy and its history reload.
            action(&screen, ACT_TAB, TAB_ENVOYER as isize);
            assert!(find(&draw(&screen), "Envoyer queued the deployment.").is_some());
        } else {
            assert_eq!(screen.with(|s, cx| s.can_leave(cx)), Some(true));
            assert_eq!(f.writes(), 0);
        }
        screen.destroy();
    }
}

#[test]
fn servers_history_and_details_render_without_tokens() {
    let (f, screen, reads) = setup(true);
    let doc = draw(&screen);
    assert!(doc.items.iter().filter_map(|i| i.text.as_deref()).any(|t| {
        t.contains("web-1") && t.contains("server.example.com") && t.contains("connected")
    }));
    assert!(find(&doc, "Release fixture").is_some());
    let entry = doc.items.iter().find(|i| i.action != 0 && i.text.as_deref().is_some_and(|t| t.starts_with("#9"))).unwrap();
    assert!(doc.items.iter().flat_map(|i| [&i.text, &i.tip]).flatten().all(|t| !t.contains(SECRET)));
    action(&screen, entry.action, entry.arg);
    f.pump(1);
    let doc = draw(&screen);
    assert!(doc.items.iter().filter_map(|i| i.text.as_deref()).any(|t| {
        t.contains("Activate release") && t.contains("web-1") && t.contains("finished")
    }));
    assert!(doc.items.iter().flat_map(|i| [&i.text, &i.tip]).flatten().all(|t| !t.contains(SECRET)));
    let seen = reads.lock().unwrap();
    for p in [
        "/api/v1/envoyer/accounts".to_string(),
        format!("/api/v1/envoyer/accounts/{ACCOUNT}/projects"),
        PREFIX.to_string(),
        format!("{PREFIX}/servers"),
        format!("{PREFIX}/deployments"),
        format!("{PREFIX}/deployments/9"),
    ] {
        assert!(seen.contains(&format!("{p}?repo=o%2Fr")), "{p}");
    }
    screen.destroy();
}

#[test]
fn the_envoyer_tab_uses_manage_reads_and_controls_require_their_routes() {
    let (f, screen, _) = setup(false);
    let has_tab = || draw(&screen).items.iter().any(|i| i.action == ACT_TAB && i.arg == TAB_ENVOYER as isize);
    assert!(has_tab());
    assert!(find(&draw(&screen), "Deploy").is_none());
    with_store(|s| s.routes.retain(|r| !r.path.ends_with("/{deployment}")));
    assert!(!draw(&screen).items.iter().any(|i| i.action >= 1000 && i.text.as_deref().is_some_and(|t| t.starts_with("#9"))));
    f.set_permission("read");
    assert!(!has_tab());
    with_store(|s| {
        s.routes = routes();
        for route in &mut s.routes {
            route.access = "read".into();
        }
    });
    assert!(has_tab());
    action(&screen, ACT_TAB, TAB_ENVOYER as isize);
    assert!(find(&draw(&screen), "Deploy").is_none());
    f.set_permission("admin");
    with_store(|s| s.routes.retain(|r| r.path != "/envoyer/accounts"));
    assert!(!has_tab());
    with_store(|s| {
        s.routes = routes();
        s.routes.retain(|r| r.path != "/envoyer/accounts/{id}/projects");
    });
    assert!(!has_tab());
    with_store(|s| {
        s.routes = routes();
        s.routes.extend([
            ("GET", "/settings/forge/accounts"),
            ("GET", "/forge/accounts/{account}/servers"),
            ("GET", "/forge/accounts/{account}/servers/{server}/sites"),
        ].map(|(method, path)| Route { method: method.into(), path: path.into(), access: "admin".into() }));
    });
    let tabs: Vec<_> = draw(&screen).items.iter().filter(|i| i.action == ACT_TAB).map(|i| i.arg).collect();
    assert!(tabs.windows(2).any(|pair| pair == [TAB_FORGE as isize, TAB_ENVOYER as isize]));
    screen.destroy();
}
