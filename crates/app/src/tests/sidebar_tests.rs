//! Port of the parts of tests/app_sidebar_tests.c that the thin projects screen (screens/projects.rs) and its native
//! footer (sidebar_footer_controls.rs) cover: the list read with `projects`, its empty and failed states, and the
//! footer's buttons routing Settings. The strip, scrolling and session-sidebar cases wait for the rest of
//! screen_projects*.c (TODO(screen)).

use crate::screens::projects::{self, ACT_OPEN_PROJECT, ACT_SETTINGS, ACT_SIGN_OUT, ACT_SSH};
use crate::store::with_store;
use crate::testing::{self, ScreenFixture};
use briareus_core::models::Route;
use windows::Win32::Graphics::Gdi::{RDW_INVALIDATE, RDW_UPDATENOW, RedrawWindow};
use windows::Win32::UI::WindowsAndMessaging::{GetDlgItem, IsWindowVisible, SendMessageW};

fn routes() -> Vec<Route> {
    [("GET", "/projects", "read"), ("GET", "/settings/ssh/servers", "admin"), ("GET", "/ssh/requests", "manage")]
        .iter()
        .map(|(m, p, a)| Route { method: m.to_string(), path: p.to_string(), access: a.to_string() })
        .collect()
}

/// Paints the pane now, as WM_PAINT would.
fn paint(pane: &crate::pane::Pane) {
    // SAFETY: the fixture's own window.
    unsafe {
        let _ = RedrawWindow(Some(pane.hwnd()), None, None, RDW_INVALIDATE | RDW_UPDATENOW);
    }
}

fn thirty_projects() -> String {
    let rows: Vec<String> = (0..30).map(|i| format!(r#"{{"id":{},"repo":"o/r{i}","name":"Project {i}"}}"#, i + 1)).collect();
    format!("[{}]", rows.join(","))
}

#[test]
fn project_sidebar_lists_the_projects_it_reads() {
    let mut f = ScreenFixture::new(routes());
    f.state().read_response = Some(thirty_projects());
    let s = projects::new();
    let pane = f.mount(&s);
    s.with(|s, cx| s.refresh(cx));
    f.pump(1);
    let doc = testing::draw(&s);
    let rows = doc.items.iter().filter(|i| i.action == ACT_OPEN_PROJECT).count();
    assert_eq!(rows, 30);
    let row = testing::find(&doc, "o/r2").expect("a row per project");
    assert_eq!(doc.items[row].arg, 2);
    assert!(testing::find(&doc, "Loading projects\u{2026}").is_none());
    // TODO(screen): a click opens the project's sessions; until then the list stays on top.
    testing::click(&s, "o/r2");
    // The fixture mounts without pushing, as screen_fixture_pane does: the screen is still the one shown.
    assert!(s.is_live() && pane.top().is_none());
}

#[test]
fn project_sidebar_says_when_there_are_none_or_it_failed() {
    let mut f = ScreenFixture::new(routes());
    f.state().read_response = Some("[]".to_string());
    let s = projects::new();
    f.mount(&s);
    let doc = testing::draw(&s);
    assert!(testing::find(&doc, "Loading projects\u{2026}").is_some());
    s.with(|s, cx| s.refresh(cx));
    f.pump(1);
    let doc = testing::draw(&s);
    assert!(testing::find(&doc, "No projects yet. Add one in Settings \u{2192} Projects on the web dashboard.").is_some());
    f.state().read_status = 503;
    f.state().read_response = Some(r#"{"error":"Projects are unavailable"}"#.to_string());
    s.with(|s, cx| s.refresh(cx));
    f.pump(1);
    let doc = testing::draw(&s);
    assert!(doc.items.iter().any(|i| i.text.as_deref().is_some_and(|t| t.contains("Projects are unavailable"))));
    assert!(testing::find(&doc, "No projects yet. Add one in Settings \u{2192} Projects on the web dashboard.").is_none());
}

#[test]
fn project_sidebar_opens_on_the_saved_list_and_saves_what_the_server_answers() {
    use briareus_core::cache::DiskCache;
    use briareus_core::json::Json;
    use std::sync::Arc;
    let mut f = ScreenFixture::new(routes());
    let dir = std::env::temp_dir().join(format!("briareus-projects-cache-{}", std::process::id()));
    let cache = Arc::new(DiskCache::new(&dir));
    cache.store(&Json::parse_str(r#"[{"id":1,"repo":"o/saved","name":"Saved"}]"#).unwrap(), "projects");
    with_store(|s| s.cache = Some(cache.clone()));
    // The server is slow to answer: the saved list shows meanwhile.
    f.state().read_response = Some(r#"[{"id":2,"repo":"o/fresh","name":"Fresh"}]"#.to_string());
    let s = projects::new();
    f.mount(&s);
    s.with(|s, cx| s.refresh(cx));
    let doc = testing::draw(&s);
    assert!(testing::find(&doc, "o/saved").is_some());
    assert!(testing::find(&doc, "Loading projects\u{2026}").is_none());
    f.pump(1);
    let doc = testing::draw(&s);
    assert!(testing::find(&doc, "o/fresh").is_some() && testing::find(&doc, "o/saved").is_none());
    let saved = cache.value("projects").expect("the answer is saved");
    assert_eq!(saved.items().first().and_then(|p| p.get("repo").str()), Some("o/fresh"));
    cache.remove_all();
    with_store(|s| s.cache = None);
}

#[test]
fn a_read_only_token_is_told_so() {
    let mut f = ScreenFixture::new(routes());
    with_store(|s| s.device.permission = "read".to_string());
    let s = projects::new();
    f.mount(&s);
    let doc = testing::draw(&s);
    assert!(testing::find(&doc, "\u{1F512} Read-only access").is_some());
}

#[test]
fn sidebar_native_footer_buttons_route_settings() {
    let mut f = ScreenFixture::new(routes());
    f.state().read_response = Some(thirty_projects());
    let s = projects::new();
    let pane = f.mount(&s);
    // The footer's native buttons are placed by the pane's paint, so the screen goes on the pane's stack and paints.
    pane.set_root(Some(s.clone()));
    s.with(|s, cx| s.refresh(cx));
    f.pump(1);
    paint(&pane);
    let hwnd = pane.hwnd();
    // SAFETY: reads and messages to the fixture's own windows.
    unsafe {
        for action in [ACT_SSH, ACT_SETTINGS, ACT_SIGN_OUT] {
            let button = GetDlgItem(Some(hwnd), action).unwrap_or_default();
            assert!(!button.is_invalid());
            assert!(IsWindowVisible(button).as_bool());
        }
        assert!(s.with(|s, cx| s.key(cx, 0x09, false, false)).unwrap());
        let gear = GetDlgItem(Some(hwnd), ACT_SETTINGS).unwrap_or_default();
        SendMessageW(gear, 0x00F5 /* BM_CLICK */, None, None);
        // Settings is a placeholder (TODO(screen)): it reads nothing yet, so there is no completion to pump.
        assert_eq!(pane.top().and_then(|t| t.id().map(str::to_string)).as_deref(), Some("settings"));
        assert!(!IsWindowVisible(gear).as_bool());
        pane.pop();
        paint(&pane);
        assert!(IsWindowVisible(gear).as_bool());
    }
}
