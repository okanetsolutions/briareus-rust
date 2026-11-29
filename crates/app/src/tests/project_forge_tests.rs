//! The Forge tab (app/project_forge*.c). The C has no suite of its own for it; these cover its request sequence (the
//! accounts, each account's servers page by page, the picked server's sites), its errors, its gating and its lifetime.

use crate::doc::Doc;
use crate::project::forge::internal::*;
use crate::project::forge::{self, ProjectForge};
use crate::project::{ProjectTab, TabScreen};
use crate::screens::{Cx, HeaderInfo, ScreenRef};
use crate::store;
use crate::testing::{ScreenFixture, action, draw, find};
use briareus_core::api::TransportResponse;
use briareus_core::json::Json;
use briareus_core::models::Route;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const BASE: i32 = 1000;

fn route(method: &str, path: &str, access: &str) -> Route {
    Route { method: method.into(), path: path.into(), access: access.into() }
}

fn routes() -> Vec<Route> {
    vec![
        route("GET", "/settings/forge/accounts", "admin"),
        route("GET", "/forge/accounts/{account}/servers", "admin"),
        route("GET", "/forge/accounts/{account}/servers/{server}/sites", "admin"),
    ]
}

fn host() -> ScreenRef {
    TabScreen::new(Some("id"), "Forge", |host| ProjectForge::new("o/r", host, BASE))
}

/// Runs `f` on the hosted tab.
fn tab<R>(s: &ScreenRef, f: impl FnOnce(&mut ProjectForge, &Cx) -> R) -> R {
    s.with_as(|h: &mut TabScreen<ProjectForge>, cx| f(&mut h.tab, cx)).expect("the host is not busy")
}

fn contains(doc: &Doc, text: &str) -> bool {
    doc.items.iter().any(|i| i.text.as_deref().is_some_and(|t| t.contains(text)))
}

fn header(s: &ScreenRef) -> String {
    let mut info = HeaderInfo::default();
    s.with(|s, cx| s.header(cx, &mut info)).expect("the host is not busy");
    info.subtitle
}

/// Runs completions as they arrive until `done` holds, for sequences whose completions start more requests.
#[track_caller]
fn settle(s: &ScreenRef, done: impl Fn(&ProjectForge) -> bool) {
    let end = Instant::now() + Duration::from_secs(10);
    loop {
        store::dispatch();
        if tab(s, |p, _| done(p)) {
            return;
        }
        assert!(Instant::now() < end, "the tab did not settle");
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// Settles until nothing is being read.
#[track_caller]
fn idle(s: &ScreenRef) {
    settle(s, |p| p.loaded && p.req.is_none() && p.req_sites.is_none());
}

/// The API path of a URL (after `/api/v1`, without the query) and its cursor.
fn parse(url: &str) -> (String, Option<String>) {
    let (path, query) = url.split_once('?').unwrap_or((url, ""));
    let path = path.split_once("example.com").map_or(path, |(_, p)| p);
    let path = path.strip_prefix("/api/v1").unwrap_or(path).to_string();
    let cursor = query.split('&').find_map(|kv| kv.strip_prefix("cursor=")).map(str::to_string);
    (path, cursor)
}

type Answer = Box<dyn Fn(&str, Option<&str>) -> (i32, String) + Send + Sync>;

/// Serves every read with `answer(path, cursor)`; the paths and cursors read, in order.
fn serve(f: &ScreenFixture, answer: Answer) -> Arc<Mutex<Vec<String>>> {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    f.wrap_transport(move |t, r| {
        t.state().reads += 1;
        let (path, cursor) = parse(r.url);
        log.lock().unwrap().push(match &cursor {
            Some(c) => format!("{path}?{c}"),
            None => path.clone(),
        });
        let (status, body) = answer(&path, cursor.as_deref());
        Ok(TransportResponse { status, content_type: Some("application/json".into()), retry_after: None, body: body.into_bytes() })
    });
    seen
}

fn seen(log: &Arc<Mutex<Vec<String>>>) -> Vec<String> {
    log.lock().unwrap().clone()
}

const ACCOUNTS: &str = r#"{"accounts":[
    {"id":1,"label":"Acme","organization":"acme-org","hasToken":true},
    {"id":2,"label":"","organization":"beta-org"},
    {"id":3,"label":"No token","hasToken":false}]}"#;

fn servers(ids: &[(i32, &str)], next: Option<&str>) -> String {
    let rows: Vec<String> = ids
        .iter()
        .map(|(id, name)| format!(r#"{{"id":{id},"name":"{name}","ip_address":"10.0.0.{id}","provider":"ocean2","region":"ams3","php_version":"php83"}}"#))
        .collect();
    let next = next.map(|n| format!(r#","nextCursor":"{n}""#)).unwrap_or_default();
    format!(r#"{{"servers":[{}]{next}}}"#, rows.join(","))
}

fn sites(names: &[(i32, &str, &str)], next: Option<&str>) -> String {
    let rows: Vec<String> = names
        .iter()
        .map(|(id, name, repo)| format!(r#"{{"id":{id},"name":"{name}","url":"{name}","status":"installed","repository":{{"name":"{repo}","branch":"main"}}}}"#))
        .collect();
    let next = next.map(|n| format!(r#","nextCursor":"{n}""#)).unwrap_or_default();
    format!(r#"{{"sites":[{}]{next}}}"#, rows.join(","))
}

/// Two readable accounts: Acme with two pages of servers, beta-org with one; each server with one site.
fn standard(path: &str, cursor: Option<&str>) -> (i32, String) {
    match (path, cursor) {
        ("/settings/forge/accounts", _) => (200, ACCOUNTS.to_string()),
        ("/forge/accounts/1/servers", None) => (200, servers(&[(11, "web-1")], Some("p2"))),
        ("/forge/accounts/1/servers", Some("p2")) => (200, servers(&[(12, "web-2")], None)),
        ("/forge/accounts/2/servers", None) => (200, servers(&[(21, "beta-1")], None)),
        (p, _) if p.ends_with("/sites") => {
            let server = p.split('/').nth(5).unwrap_or("0");
            (200, sites(&[(1, &format!("site-{server}.test"), "other/thing"), (2, "mine.test", "git@github.com:O/R.git")], None))
        }
        _ => (404, r#"{"error":"Not Found"}"#.to_string()),
    }
}

// MARK: - Reading

#[test]
fn accounts_then_each_accounts_servers_page_by_page() {
    let f = ScreenFixture::new(routes());
    let log = serve(&f, Box::new(standard));
    let s = host();
    tab(&s, |p, cx| p.open(cx));
    idle(&s);
    // The accounts, then Acme's two pages, then beta-org's, then the first server's sites.
    assert_eq!(
        seen(&log),
        [
            "/settings/forge/accounts",
            "/forge/accounts/1/servers",
            "/forge/accounts/1/servers?p2",
            "/forge/accounts/2/servers",
            "/forge/accounts/1/servers/11/sites",
        ]
    );
    tab(&s, |p, _| {
        // The account without a token is not read.
        assert_eq!(p.accounts.len(), 2);
        assert_eq!(p.servers.len(), 3);
        assert_eq!(p.servers[1].get("_account").num(), Some(1.0));
        assert_eq!(p.servers[1].get("_accountLabel").str(), Some("Acme"));
        // An account without a label goes by its organization.
        assert_eq!(p.servers[2].get("_accountLabel").str(), Some("beta-org"));
        assert_eq!(p.selected.as_deref(), Some("1:11"));
        assert_eq!(p.selected_sites().map(Vec::len), Some(2));
        assert!(p.error.is_none());
    });
    let doc = draw(&s);
    // More than one account: the servers are grouped under each account's name.
    assert!(find(&doc, "Acme").is_some());
    assert!(find(&doc, "beta-org").is_some());
    assert_eq!(doc.items.iter().filter(|i| i.action == BASE + A_SERVER).count(), 3);
    assert!(contains(&doc, "web-1"));
    assert!(contains(&doc, "2 sites"));
    // The project's own site first.
    let first = doc.items.iter().position(|i| i.text.as_deref() == Some("mine.test")).unwrap();
    let other = doc.items.iter().position(|i| i.text.as_deref() == Some("site-11.test")).unwrap();
    assert!(first < other);
    // It is the box drawn in the accent.
    assert!(doc.items[first - 1].border == crate::theme::theme().accent);
    assert_eq!(header(&s), "Forge web-1 \u{B7} 10.0.0.11 \u{B7} ocean2 \u{B7} ams3 \u{B7} 2 sites");
    s.destroy();
}

#[test]
fn a_servers_list_stops_after_max_pages() {
    let f = ScreenFixture::new(routes());
    let log = serve(
        &f,
        Box::new(|path, cursor| match path {
            "/settings/forge/accounts" => (200, r#"{"accounts":[{"id":1,"label":"Acme"}]}"#.to_string()),
            p if p.ends_with("/servers") => {
                let page: i32 = cursor.and_then(|c| c.strip_prefix('p')).and_then(|n| n.parse().ok()).unwrap_or(1);
                (200, servers(&[(page, &format!("s{page}"))], Some(&format!("p{}", page + 1))))
            }
            _ => (200, sites(&[], None)),
        }),
    );
    let s = host();
    tab(&s, |p, cx| p.open(cx));
    idle(&s);
    let pages = seen(&log).iter().filter(|u| u.contains("/servers") && !u.ends_with("/sites")).count();
    assert_eq!(pages, MAX_PAGES as usize);
    assert_eq!(tab(&s, |p, _| p.servers.len()), MAX_PAGES as usize);
    s.destroy();
}

#[test]
fn a_servers_sites_are_read_page_by_page() {
    let f = ScreenFixture::new(routes());
    let log = serve(
        &f,
        Box::new(|path, cursor| match (path, cursor) {
            ("/settings/forge/accounts", _) => (200, r#"{"accounts":[{"id":1,"label":"Acme"}]}"#.to_string()),
            ("/forge/accounts/1/servers", _) => (200, servers(&[(11, "web-1")], None)),
            (_, None) => (200, sites(&[(1, "a.test", "x/y")], Some("c2"))),
            (_, Some(_)) => (200, sites(&[(2, "b.test", "x/y")], None)),
        }),
    );
    let s = host();
    tab(&s, |p, cx| p.open(cx));
    idle(&s);
    assert_eq!(seen(&log)[2..], ["/forge/accounts/1/servers/11/sites", "/forge/accounts/1/servers/11/sites?c2"]);
    assert_eq!(tab(&s, |p, _| p.selected_sites().map(Vec::len)), Some(2));
    // One account: no grouping.
    assert!(find(&draw(&s), "Acme").is_none());
    s.destroy();
}

#[test]
fn picking_a_server_reads_its_sites_once() {
    let f = ScreenFixture::new(routes());
    let log = serve(&f, Box::new(standard));
    let s = host();
    tab(&s, |p, cx| p.open(cx));
    idle(&s);
    let before = seen(&log).len();
    action(&s, BASE + A_SERVER, 2);
    // The sites are on their way.
    assert_eq!(tab(&s, |p, _| p.selected.clone()).as_deref(), Some("2:21"));
    assert!(contains(&draw(&s), "Loading sites\u{2026}"));
    idle(&s);
    assert_eq!(seen(&log)[before..], ["/forge/accounts/2/servers/21/sites"]);
    assert!(contains(&draw(&s), "site-21.test"));
    // Back to the first server: its sites are read already.
    action(&s, BASE + A_SERVER, 0);
    idle(&s);
    assert_eq!(seen(&log).len(), before + 1);
    assert!(contains(&draw(&s), "site-11.test"));
    // Picking the server on show again reads nothing.
    action(&s, BASE + A_SERVER, 0);
    assert!(tab(&s, |p, _| p.req_sites.is_none()));
    s.destroy();
}

#[test]
fn picking_another_server_drops_the_sites_being_read() {
    let f = ScreenFixture::new(routes());
    let log = serve(&f, Box::new(standard));
    let s = host();
    tab(&s, |p, cx| p.open(cx));
    // Up to the first server's sites, on their way.
    settle(&s, |p| p.req_sites.is_some());
    action(&s, BASE + A_SERVER, 1);
    idle(&s);
    tab(&s, |p, _| {
        assert_eq!(p.selected.as_deref(), Some("1:12"));
        assert!(!p.sites.contains_key("1:11"));
        assert!(p.sites.contains_key("1:12"));
    });
    assert!(seen(&log).contains(&"/forge/accounts/1/servers/12/sites".to_string()));
    s.destroy();
}

// MARK: - Errors

#[test]
fn one_accounts_refusal_leaves_the_others_listed() {
    let f = ScreenFixture::new(routes());
    serve(
        &f,
        Box::new(|path, cursor| match path {
            "/forge/accounts/1/servers" => (503, r#"{"error":"Forge rate limited"}"#.to_string()),
            _ => standard(path, cursor),
        }),
    );
    let s = host();
    tab(&s, |p, cx| p.open(cx));
    idle(&s);
    let error = tab(&s, |p, _| p.error.clone()).expect("the refusal is shown");
    assert!(error.starts_with("Acme: "), "{error}");
    assert!(error.contains("Forge rate limited"), "{error}");
    let doc = draw(&s);
    assert!(contains(&doc, "Forge rate limited"));
    assert!(contains(&doc, "beta-1"));
    assert_eq!(tab(&s, |p, _| p.selected.clone()).as_deref(), Some("2:21"));
    s.destroy();
}

#[test]
fn the_accounts_error_is_shown_and_refresh_reads_again() {
    let f = ScreenFixture::new(routes());
    let fail = Arc::new(Mutex::new(true));
    let failing = fail.clone();
    let log = serve(
        &f,
        Box::new(move |path, cursor| {
            if path == "/settings/forge/accounts" && *failing.lock().unwrap() {
                return (503, r#"{"error":"no Forge account registry"}"#.to_string());
            }
            standard(path, cursor)
        }),
    );
    let s = host();
    tab(&s, |p, cx| p.open(cx));
    idle(&s);
    let doc = draw(&s);
    assert!(contains(&doc, "no Forge account registry"));
    assert!(!contains(&doc, "Loading Forge servers"));
    // The error is not the empty state's.
    assert!(!contains(&doc, "No Forge account is available"));
    assert_eq!(seen(&log).len(), 1);
    *fail.lock().unwrap() = false;
    tab(&s, |p, cx| p.refresh(cx));
    idle(&s);
    let doc = draw(&s);
    assert!(!contains(&doc, "no Forge account registry"));
    assert!(contains(&doc, "web-1"));
    s.destroy();
}

#[test]
fn a_sites_error_is_shown_and_refresh_reads_again() {
    let f = ScreenFixture::new(routes());
    let fail = Arc::new(Mutex::new(true));
    let failing = fail.clone();
    serve(
        &f,
        Box::new(move |path, cursor| {
            if path.ends_with("/sites") && *failing.lock().unwrap() {
                return (502, r#"{"error":"Forge answered 500"}"#.to_string());
            }
            standard(path, cursor)
        }),
    );
    let s = host();
    tab(&s, |p, cx| p.open(cx));
    idle(&s);
    let doc = draw(&s);
    assert!(contains(&doc, "Forge answered 500"));
    assert!(!contains(&doc, "Loading sites"));
    assert!(tab(&s, |p, _| p.incoming.is_none() && p.selected_sites().is_none()));
    *fail.lock().unwrap() = false;
    tab(&s, |p, cx| p.refresh(cx));
    idle(&s);
    let doc = draw(&s);
    assert!(!contains(&doc, "Forge answered 500"));
    assert!(contains(&doc, "site-11.test"));
    s.destroy();
}

#[test]
fn no_accounts_and_no_servers_say_so() {
    let f = ScreenFixture::new(routes());
    serve(&f, Box::new(|_, _| (200, r#"{"accounts":[]}"#.to_string())));
    let s = host();
    tab(&s, |p, cx| p.open(cx));
    idle(&s);
    assert!(contains(&draw(&s), "No Forge account is available to this project."));
    s.destroy();
    let f2 = ScreenFixture::new(routes());
    serve(
        &f2,
        Box::new(|path, _| match path {
            "/settings/forge/accounts" => (200, r#"{"accounts":[{"id":1,"label":"Acme"}]}"#.to_string()),
            _ => (200, r#"{"servers":[]}"#.to_string()),
        }),
    );
    let s = host();
    tab(&s, |p, cx| p.open(cx));
    idle(&s);
    let doc = draw(&s);
    assert!(contains(&doc, "This project's Forge accounts have no servers."));
    assert!(tab(&s, |p, _| p.selected.is_none()));
    s.destroy();
}

// MARK: - Gating

#[test]
fn offered_needs_the_routes_and_an_admin_token() {
    let f = ScreenFixture::new(routes());
    assert!(forge::offered());
    f.set_permission("manage");
    assert!(!forge::offered());
    // Without the gate nothing is read, and the tab says why.
    let s = host();
    tab(&s, |p, cx| p.open(cx));
    assert!(tab(&s, |p, _| p.loaded && p.req.is_none()));
    assert!(contains(&draw(&s), "which needs an Admin token"));
    assert_eq!(f.reads(), 0);
    s.destroy();
    f.set_permission("admin");
    assert!(forge::offered());
    // Each of the three routes is needed.
    for missing in 0..3 {
        let mut r = routes();
        r.remove(missing);
        let _f = ScreenFixture::new(r);
        assert!(!forge::offered(), "offered without route {missing}");
    }
}

// MARK: - A site in place

#[test]
fn a_site_opens_in_place_and_back_returns_to_the_list() {
    let f = ScreenFixture::new(routes());
    serve(&f, Box::new(standard));
    let s = host();
    tab(&s, |p, cx| p.open(cx));
    idle(&s);
    // The first card is the project's own site, index 1 in Forge's order.
    action(&s, BASE + A_SITE_PAGE, 1);
    tab(&s, |p, _| {
        let site = p.site.as_ref().expect("the site is open").0.state();
        assert_eq!(site.base, BASE + A_SITE_VIEW);
        assert_eq!(site.account, 1.0);
        assert_eq!(site.server.get("name").str(), Some("web-1"));
        assert_eq!(site.site.get("name").str(), Some("mine.test"));
    });
    let doc = draw(&s);
    assert!(contains(&doc, "\u{2039} All sites on web-1"));
    assert!(!contains(&doc, "2 sites"));
    assert_eq!(header(&s), "Forge web-1 \u{B7} 10.0.0.11 \u{B7} ocean2 \u{B7} ams3");
    // Refresh with a site open is the site's (it reads the site again): nothing of the list is read again.
    tab(&s, |p, cx| p.refresh(cx));
    assert!(tab(&s, |p, _| p.req.is_none() && p.req_sites.is_none() && p.selected_sites().is_some()));
    action(&s, BASE + A_BACK, 0);
    assert!(tab(&s, |p, _| p.site.is_none()));
    assert!(contains(&draw(&s), "2 sites"));
    // Picking a server closes an open site.
    action(&s, BASE + A_SITE_PAGE, 0);
    assert!(tab(&s, |p, _| p.site.is_some()));
    action(&s, BASE + A_SERVER, 1);
    assert!(tab(&s, |p, _| p.site.is_none()));
    // Actions outside the tab's range are not its.
    assert!(!tab(&s, |p, cx| p.action(cx, BASE + forge::ACTIONS, 0, Default::default())));
    s.destroy();
}

#[test]
fn site_helpers_match_forge_fields() {
    use briareus_core::json::Json as J;
    let site = |repo: &str| J::parse_str(&format!(r#"{{"repository":{repo}}}"#)).unwrap();
    let mine = |repo: &str| crate::project::forge::view::site_is_project(&site(repo), "o/r");
    assert!(mine(r#""git@github.com:o/r.git""#));
    assert!(mine(r#"{"url":"https://github.com/O/R"}"#));
    assert!(mine(r#"{"name":"o/r"}"#));
    assert!(!mine(r#"{"name":"xo/r"}"#));
    assert!(!mine(r#"{"name":"o/r2"}"#));
    assert!(!mine("null"));
    let field = crate::project::forge::view::field_text;
    assert_eq!(field(&J::parse_str("8.2").unwrap()).as_deref(), Some("8.2"));
    assert_eq!(field(&J::parse_str("22").unwrap()).as_deref(), Some("22"));
    assert_eq!(field(&J::parse_str("true").unwrap()).as_deref(), Some("Yes"));
    assert_eq!(field(&J::parse_str(r#""""#).unwrap()), None);
    assert_eq!(field(&Json::Null), None);
    assert_eq!(forge::site_address("example.org"), "https://example.org");
    assert_eq!(forge::site_address("https://example.org"), "https://example.org");
}

// MARK: - Lifetime

#[test]
fn destroy_cancels_the_pending_reads() {
    let f = ScreenFixture::new(routes());
    f.state().block_read = true;
    let s = host();
    tab(&s, |p, cx| p.open(cx));
    assert!(f.entered().wait(10000));
    s.destroy();
    assert!(tab(&s, |p, _| p.req.is_none() && p.req_sites.is_none()));
    f.state().block_read = false;
    f.resume().set();
    // The cancelled accounts read arrives and is dropped: nothing more is read.
    f.pump(1);
    store::dispatch();
    assert_eq!(f.reads(), 1);
    assert!(tab(&s, |p, _| !p.loaded && p.accounts.is_empty()));
}

#[test]
fn destroy_cancels_a_sites_read() {
    let f = ScreenFixture::new(routes());
    let log = serve(&f, Box::new(standard));
    let s = host();
    tab(&s, |p, cx| p.open(cx));
    settle(&s, |p| p.req_sites.is_some());
    s.destroy();
    assert!(tab(&s, |p, _| p.req_sites.is_none()));
    // Whatever was on its way is dropped.
    std::thread::sleep(Duration::from_millis(50));
    store::dispatch();
    assert!(tab(&s, |p, _| p.sites.is_empty()));
    assert_eq!(seen(&log).len(), 5);
}

#[test]
fn json_rows_without_an_id_key_as_zero() {
    let row = Json::parse_str(r#"{"_account":3}"#).unwrap();
    assert_eq!(server_key(&row), "3:0");
    assert_eq!(row_id(&Json::parse_str(r#"{"id":"7"}"#).unwrap()), 0.0);
}
