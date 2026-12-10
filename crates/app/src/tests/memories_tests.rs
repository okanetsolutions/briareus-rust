use crate::dialogs::{control_text, ids::*, item, send, set_control_text, win};
use crate::screens::{ScreenRef, pulls};
use crate::screens::pulls::internal::{ACT_TAB, TAB_MEMORIES};
use crate::testing::{ScreenFixture, action, click, draw, find, modal_answer};
use briareus_core::json::Json;
use briareus_core::models::{Project, Route};
use std::sync::{Arc, Mutex};
use windows::Win32::UI::Input::KeyboardAndMouse::GetActiveWindow;

const REPO: &str = "org/repo";
const LIST: &str = r#"{"memories":[
    {"id":11,"repo":"org/repo","name":"ci-setup","type":"reference","description":"Windows build","body":"Use Clippy."},
    {"id":22,"repo":"org/repo","name":"test-layout","type":"project","description":"Fixtures","body":"Use the stub."},
    {"id":33,"repo":"org/repo","name":"old-hints","type":"feedback","description":"Older advice","body":"Use Make."}
]}"#;
const HEALTH: &str = r#"{"memories":[
    {"id":11,"repo":"org/repo","name":"ci-setup","type":"reference","description":"Windows build","body":"Use Clippy.",
     "archived":false,"verifiedAt":"2026-12-09T12:00:00.000Z","revision":"rev-ci","needsVerification":false},
    {"id":22,"repo":"org/repo","name":"test-layout","type":"project","description":"Fixtures","body":"Use the stub.",
     "archived":false,"verifiedAt":null,"revision":"rev-test","needsVerification":true},
    {"id":33,"repo":"org/repo","name":"old-hints","type":"feedback","description":"Older advice","body":"Use Make.",
     "archived":true,"verifiedAt":null,"revision":"rev-old","needsVerification":true}
],"duplicates":[{"ids":[11,22],"similarity":0.8}]}"#;

fn routes() -> Vec<Route> {
    [
        ("GET", "/memories", "read"),
        ("POST", "/memories", "admin"),
        ("PUT", "/memories/{id}", "admin"),
        ("DELETE", "/memories/{id}", "admin"),
        ("POST", "/memories/{id}/policy", "admin"),
        ("POST", "/memories/merge", "admin"),
        ("GET", "/memories/health", "admin"),
    ].into_iter().map(|(method, path, access)| Route { method: method.into(), path: path.into(), access: access.into() }).collect()
}

struct Fixture {
    f: ScreenFixture,
    screen: ScreenRef,
    urls: Arc<Mutex<Vec<String>>>,
    health: Arc<Mutex<(i32, String)>>,
}

impl Fixture {
    fn new(routes: Vec<Route>) -> Self {
        let mut f = ScreenFixture::new(routes);
        f.state().read_response = Some(LIST.into());
        let urls = Arc::new(Mutex::new(Vec::new()));
        let health = Arc::new(Mutex::new((200, HEALTH.to_string())));
        let (seen, report) = (urls.clone(), health.clone());
        f.wrap_transport(move |transport, r| {
            let mut response = transport.round_trip(r)?;
            seen.lock().unwrap().push(r.url.to_string());
            if r.method == "GET" && r.url.contains("/memories/health?") {
                let (status, body) = &*report.lock().unwrap();
                response.status = *status;
                response.body = body.as_bytes().to_vec();
            }
            Ok(response)
        });
        let screen = pulls::new(&Project { repo: REPO.into(), ..Default::default() });
        f.mount(&screen);
        Self { f, screen, urls, health }
    }

    fn open(&self, completions: usize) {
        click(&self.screen, "Memories");
        self.f.pump(completions);
    }

    fn has(&self, text: &str) -> bool {
        find(&draw(&self.screen), text).is_some()
    }

    fn answer(&self, text: &str, answer: i32, during: Option<Box<dyn FnOnce()>>) {
        let doc = draw(&self.screen);
        let i = find(&doc, text).unwrap_or_else(|| panic!("no control {text}"));
        let target = &doc.items[i];
        assert_ne!(target.action, 0, "{text} is disabled");
        modal_answer(&self.screen, target.action, target.arg, answer, during);
    }

    fn assert_write(&self, method: &str, path: &str, expected: Option<&str>) {
        self.f.pump(3); // The write and both reads that follow it.
        let state = self.f.state();
        assert_eq!(state.method.as_deref(), Some(method));
        assert_eq!(state.url.as_deref(), Some(format!("https://example.com/api/v1/{path}").as_str()));
        assert_eq!(state.body, expected.map(|body| Json::parse_str(body).unwrap()));
    }
}

#[test]
fn project_memories_list_opens_rows_and_filters_by_name_or_description() {
    let t = Fixture::new(routes());
    t.f.set_permission("read");
    t.open(1);
    assert_eq!(*t.urls.lock().unwrap(), ["https://example.com/api/v1/memories?repo=org%2Frepo"]);
    for text in ["ci-setup", "reference", "Windows build", "test-layout", "Fixtures"] {
        assert!(t.has(text), "{text}");
    }
    assert!(!t.has("Use Clippy."));
    click(&t.screen, "ci-setup");
    assert!(t.has("Use Clippy."));
    click(&t.screen, "ci-setup");
    assert!(!t.has("Use Clippy."));

    for (query, matched, hidden) in [("WINDOWS", "ci-setup", "test-layout"), ("LAYOUT", "test-layout", "ci-setup")] {
        t.answer("Search", IDOK, Some(Box::new(move || {
            // SAFETY: the modal test hook is running on the search dialog's thread.
            set_control_text(unsafe { GetActiveWindow() }, IDC_TITLE, query);
        })));
        assert!(t.has(matched));
        assert!(!t.has(hidden));
    }
    assert_eq!(t.f.reads(), 1);
    click(&t.screen, "Clear search");
    assert!(t.has("ci-setup") && t.has("test-layout"));
}

#[test]
fn project_memories_tab_is_absent_without_its_list_route() {
    let t = Fixture::new(routes().into_iter().skip(1).collect());
    assert!(!t.has("Memories"));
    action(&t.screen, ACT_TAB, TAB_MEMORIES as isize);
    assert!(!t.has("Search"));
    assert_eq!(t.f.reads(), 0);
}

#[test]
fn memory_writes_and_health_require_admin_even_if_the_catalog_offers_them_to_manage() {
    let mut catalog = routes();
    for route in &mut catalog[1..] {
        route.access = "manage".into();
    }
    let t = Fixture::new(catalog);
    t.f.set_permission("manage");
    t.open(1);
    click(&t.screen, "ci-setup");
    let controls = ["New memory", "Edit", "Delete", "Verify", "Archive", "Select for merge", "Merge selected", "Memory health"];
    for control in controls {
        assert!(!t.has(control), "{control}");
    }
    assert_eq!(t.f.reads(), 1);
    assert_eq!(t.f.writes(), 0);

    t.f.set_permission("admin");
    t.screen.with(|s, cx| s.refresh(cx)).unwrap();
    t.f.pump(2);
    for control in controls {
        assert!(t.has(control), "{control}");
    }
    assert!(t.urls.lock().unwrap().iter().any(|url| url == "https://example.com/api/v1/memories/health?repo=org%2Frepo"));
    assert!(t.has("Verified"));
    assert!(t.has("Needs verification"));
    assert!(t.has("Archived"));
    assert!(draw(&t.screen).items.iter().any(|item| {
        item.text.as_deref().is_some_and(|text| ["ci-setup", "test-layout", "80%"].iter().all(|part| text.contains(part)))
    }));
}

#[test]
fn each_admin_control_requires_its_route() {
    for (method, path, hidden) in [
        ("POST", "/memories", &["New memory"][..]),
        ("PUT", "/memories/{id}", &["Edit"][..]),
        ("DELETE", "/memories/{id}", &["Delete"][..]),
        ("POST", "/memories/{id}/policy", &["Verify", "Archive", "Restore"][..]),
        ("POST", "/memories/merge", &["Select for merge", "Merge selected"][..]),
        ("GET", "/memories/health", &["Memory health", "Verify", "Archive", "Restore", "Select for merge"][..]),
    ] {
        let t = Fixture::new(routes().into_iter().filter(|r| r.method != method || r.path != path).collect());
        t.open(if path == "/memories/health" { 1 } else { 2 });
        for row in ["ci-setup", "old-hints"] {
            click(&t.screen, row);
            for control in hidden {
                assert!(!t.has(control), "{control} is present without {method} {path}");
            }
        }
    }
}

#[test]
fn create_and_edit_send_the_memory_fields() {
    let t = Fixture::new(routes());
    t.open(2);
    t.answer("New memory", IDOK, Some(Box::new(|| {
        // SAFETY: this hook runs with the memory dialog active on this thread.
        let dialog = unsafe { GetActiveWindow() };
        set_control_text(dialog, IDC_MEMORY_NAME, "run-notes");
        send(item(dialog, IDC_MEMORY_TYPE), win::CB_SETCURSEL, 1, 0);
        set_control_text(dialog, IDC_MEMORY_DESCRIPTION, "Run notes");
        set_control_text(dialog, IDC_MEMORY_BODY, "First line\nSecond line");
    })));
    t.assert_write("POST", "memories", Some(
        r#"{"repo":"org/repo","name":"run-notes","type":"feedback","description":"Run notes","body":"First line\nSecond line"}"#,
    ));
    click(&t.screen, "ci-setup");
    t.answer("Edit", IDOK, Some(Box::new(|| {
        // SAFETY: this hook runs with the memory dialog active on this thread.
        let dialog = unsafe { GetActiveWindow() };
        assert_eq!(control_text(dialog, IDC_MEMORY_NAME), "ci-setup");
        assert_eq!(control_text(dialog, IDC_MEMORY_DESCRIPTION), "Windows build");
        assert_eq!(control_text(dialog, IDC_MEMORY_BODY), "Use Clippy.");
        set_control_text(dialog, IDC_MEMORY_DESCRIPTION, "Windows CI and linting");
    })));
    t.assert_write("PUT", "memories/11", Some(
        r#"{"name":"ci-setup","type":"reference","description":"Windows CI and linting","body":"Use Clippy."}"#,
    ));
    assert_eq!(t.f.writes(), 2);
}

#[test]
fn delete_requires_confirmation_and_refreshes_the_list() {
    let t = Fixture::new(routes());
    t.open(2);
    click(&t.screen, "ci-setup");
    t.answer("Delete", IDCANCEL, None);
    assert_eq!(t.f.writes(), 0);
    assert!(t.has("ci-setup"));

    t.f.state().read_response = Some(r#"{"memories":[]}"#.into());
    *t.health.lock().unwrap() = (200, r#"{"memories":[],"duplicates":[]}"#.into());
    t.answer("Delete", IDOK, None);
    t.assert_write("DELETE", "memories/11", None);
    assert_eq!(t.f.writes(), 1);
    assert!(!t.has("ci-setup"));
}

#[test]
fn verify_archive_and_restore_use_the_health_revision() {
    let t = Fixture::new(routes());
    t.open(2);
    click(&t.screen, "test-layout");
    click(&t.screen, "Verify");
    t.assert_write("POST", "memories/22/policy", Some(r#"{"action":"verify","revision":"rev-test"}"#));

    t.answer("Archive", IDCANCEL, None);
    assert_eq!(t.f.writes(), 1);
    t.health.lock().unwrap().1 = HEALTH.replace(
        r#""archived":false,"verifiedAt":null,"revision":"rev-test""#,
        r#""archived":true,"verifiedAt":null,"revision":"rev-test""#,
    );
    t.answer("Archive", IDOK, None);
    t.assert_write("POST", "memories/22/policy", Some(r#"{"action":"archive","revision":"rev-test"}"#));
    assert!(!t.has("Archive"));

    click(&t.screen, "Restore");
    t.assert_write("POST", "memories/22/policy", Some(r#"{"action":"restore","revision":"rev-test"}"#));
    assert_eq!(t.f.writes(), 3);
}

#[test]
fn merge_confirms_the_selected_target_and_source_and_sends_the_reviewed_body() {
    let t = Fixture::new(routes());
    t.health.lock().unwrap().1 = HEALTH.replace(r#""archived":true"#, r#""archived":false"#);
    t.open(2);
    let doc = draw(&t.screen);
    let merge = find(&doc, "Merge selected").unwrap();
    assert_eq!(doc.items[merge].action, 0);

    let target = find(&doc, "test-layout").unwrap();
    let select = find(&doc, "Select for merge").unwrap();
    let select_action = doc.items[select].action;
    action(&t.screen, select_action, doc.items[target].arg); // test-layout keeps the merged text.
    let doc = draw(&t.screen);
    assert_eq!(doc.items[find(&doc, "Merge selected").unwrap()].action, 0);
    click(&t.screen, "Select for merge");
    let doc = draw(&t.screen);
    assert_eq!(doc.items[find(&doc, "Select for merge").unwrap()].action, 0); // The third row stays out.
    t.answer("Merge selected", IDCANCEL, None);
    assert_eq!(t.f.writes(), 0);
    t.answer("Merge selected", IDOK, Some(Box::new(|| {
        // SAFETY: this hook runs with the merge dialog active on this thread.
        let dialog = unsafe { GetActiveWindow() };
        assert_eq!(control_text(dialog, IDC_MEMORY_BODY), "Use the stub.\n\nUse Clippy.");
        set_control_text(dialog, IDC_MEMORY_BODY, "Use the stub and Clippy.");
    })));
    t.assert_write("POST", "memories/merge", Some(
        r#"{"targetId":22,"sourceId":11,"body":"Use the stub and Clippy.","revisions":["rev-test","rev-ci"]}"#,
    ));
    assert_eq!(t.f.writes(), 1);
    assert!(!t.has("Deselect"));
}

#[test]
fn health_errors_and_mismatched_revisions_keep_the_list_readable() {
    let t = Fixture::new(routes());
    *t.health.lock().unwrap() = (503, r#"{"error":"Health unavailable"}"#.into());
    t.open(2);
    click(&t.screen, "ci-setup");
    let doc = draw(&t.screen);
    assert!(doc.items.iter().any(|i| i.text.as_deref().is_some_and(|s| s.contains("Health unavailable"))));
    assert!(t.has("Use Clippy.") && t.has("Edit"));
    assert!(!t.has("Verify") && !t.has("Select for merge"));

    *t.health.lock().unwrap() = (200, HEALTH.replace("Use Clippy.", "Changed elsewhere."));
    t.screen.with(|s, cx| s.refresh(cx)).unwrap();
    t.f.pump(2);
    assert!(t.has("Use Clippy."));
    assert!(!t.has("Verify") && !t.has("Archive"));
    assert!(t.has("Select for merge")); // The other unchanged row can still be selected.
}

#[test]
fn a_refused_write_shows_the_error_and_reads_the_current_rows() {
    let t = Fixture::new(routes());
    t.open(2);
    click(&t.screen, "ci-setup");
    t.f.state().write_status = 409;
    t.f.state().write_response = Some(r#"{"error":"Memory changed; reload before deciding"}"#.into());
    click(&t.screen, "Verify");
    t.assert_write("POST", "memories/11/policy", Some(r#"{"action":"verify","revision":"rev-ci"}"#));
    let doc = draw(&t.screen);
    assert!(doc.items.iter().any(|i| i.text.as_deref().is_some_and(|s| s.contains("Memory changed"))));
    assert!(t.has("ci-setup"));
}
