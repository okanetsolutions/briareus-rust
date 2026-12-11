//! Port of tests/app_projects_tests.c: the sidebar's projects and a project's conversations, their saved lists,
//! request lifecycle, nesting, folding and picks.

use crate::pane::Pane;
use crate::screens::ScreenRef;
use crate::screens::projects::{
    self, ACT_ALL, ACT_BACK, ACT_BOARD, ACT_FOLD_SESSION, ACT_OPEN_PROJECT, ACT_OPEN_SESSION, ACT_PICK, ACT_PIN_SESSION, ACT_SIGN_OUT,
    ID_SESSION_SEARCH, SessionsScreen,
};
use crate::store::{self, with_store};
use crate::testing::{self, FIXTURE_TOKEN, ScreenFixture};
use briareus_core::api::TransportResponse;
use briareus_core::cache::DiskCache;
use briareus_core::credentials::{credentials_read, credentials_remove, credentials_save};
use briareus_core::json::Json;
use briareus_core::models::{Project, Route};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use windows::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE;
use windows::Win32::UI::WindowsAndMessaging::{IDOK, SetDlgItemTextW};
use windows::core::w;

const ROWS: &str = r#"{"sessions":[{"id":"a","repo":"o/one","status":"idle","title":"First"},{"id":"b","repo":"o/two","status":"running","title":"Second"},{"id":"c","repo":"other/repo","status":"closed"}]}"#;
const PROJECT_ROWS: &str = r#"{"projects":[{"repo":"o/one","label":"One"},{"repo":"o/two"}]}"#;
static DIRS: AtomicUsize = AtomicUsize::new(0);

fn routes(count: usize) -> Vec<Route> {
    [("GET", "/projects", "read"), ("GET", "/sessions", "read"), ("GET", "/pulls", "read")]
        .iter()
        .take(count)
        .map(|(m, p, a)| Route { method: m.to_string(), path: p.to_string(), access: a.to_string() })
        .collect()
}

/// What the stub answers to anything but /projects, and the last URL it saw.
#[derive(Default)]
struct Answer {
    body: String,
    status: i32,
    last_url: Option<String>,
}

struct Env {
    f: ScreenFixture,
    pane: Pane,
    answer: Arc<Mutex<Answer>>,
    cache: Arc<DiskCache>,
}

impl Env {
    fn answer(&self, status: i32, body: &str) {
        let mut a = self.answer.lock().unwrap();
        a.status = status;
        a.body = body.to_string();
    }
    fn save(&self, key: &str, value: &str) {
        assert!(self.cache.store(&Json::parse_str(value).unwrap(), key));
    }
    #[track_caller]
    fn check_saved(&self, key: &str, count: usize, first: Option<&str>) {
        let saved = self.cache.value(key).expect("a saved list");
        assert_eq!(saved.count(), count, "{key}");
        if let Some(first) = first {
            assert_eq!(saved.items()[0].get("id").str(), Some(first));
        }
    }
    fn open_sessions(&self, project: &Project) -> ScreenRef {
        let s = projects::sessions::new(project);
        self.pane.set_root(Some(s.clone()));
        s.with(|s, cx| s.refresh(cx));
        s
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        self.pane.set_root(None);
        self.cache.remove_all();
        let _ = std::fs::remove_dir(self.cache.directory());
    }
}

fn setup() -> Env {
    let mut f = ScreenFixture::new(routes(2));
    f.set_permission("read");
    let answer = Arc::new(Mutex::new(Answer { body: ROWS.to_string(), status: 200, last_url: None }));
    let seen = answer.clone();
    f.wrap_transport(move |t, r| {
        assert_eq!(r.method, "GET");
        assert!(r.body.is_empty());
        let projects = r.url.contains("/projects");
        let block = {
            let mut a = seen.lock().unwrap();
            a.last_url = Some(r.url.to_string());
            !projects && t.state().block_read
        };
        if block {
            t.entered.set();
            t.resume.wait(5000);
        }
        let a = seen.lock().unwrap();
        Ok(TransportResponse {
            status: if projects { 200 } else { a.status },
            content_type: Some("application/json".into()),
            retry_after: None,
            body: if projects { PROJECT_ROWS.as_bytes().to_vec() } else { a.body.clone().into_bytes() },
        })
    });
    let dir = std::env::temp_dir()
        .join(format!("briareus-projects-tests-{}-{}", std::process::id(), DIRS.fetch_add(1, Ordering::SeqCst)));
    let cache = Arc::new(DiskCache::new(&dir));
    cache.remove_all();
    with_store(|s| s.cache = Some(cache.clone()));
    let host = projects::new();
    let pane = f.mount(&host);
    let env = Env { f, pane, answer, cache };
    env.save("projects", PROJECT_ROWS);
    env
}

fn one() -> Project {
    Project { repo: "o/one".into(), label: Some("One".into()), ..Default::default() }
}

fn sessions_of<R>(s: &ScreenRef, f: impl FnOnce(&mut SessionsScreen) -> R) -> R {
    s.with_as(|s: &mut SessionsScreen, _| f(s)).expect("a sessions screen")
}

struct SignOutCredential(String);

impl SignOutCredential {
    fn save() -> Self {
        let origin = testing::unique_origin("projects-sign-out");
        assert!(credentials_save(FIXTURE_TOKEN, &origin));
        with_store(|s| s.server = Some(origin.clone()));
        Self(origin)
    }

    fn saved(&self) -> bool {
        credentials_read(&self.0).expect("read the test credential").is_some()
    }
}

impl Drop for SignOutCredential {
    fn drop(&mut self) {
        credentials_remove(&self.0);
    }
}

fn sign_out_fixture() -> ScreenFixture {
    ScreenFixture::new(vec![Route { method: "DELETE".into(), path: "/token".into(), access: "read".into() }])
}

#[test]
fn sign_out_removes_the_credential_while_revocation_is_pending() {
    let f = sign_out_fixture();
    f.set_permission("read");
    f.state().block_write = true;
    f.state().write_response = Some(r#"{"ok":true}"#.into());
    let credential = SignOutCredential::save();
    let s = projects::sessions::new(&one());

    testing::modal_answer(&s, ACT_SIGN_OUT, 0, IDOK.0, None);
    assert!(!store::connected());
    assert!(!credential.saved());
    assert!(f.entered().wait(5000));
    {
        let state = f.state();
        assert_eq!(state.writes, 1);
        assert_eq!(state.method.as_deref(), Some("DELETE"));
        assert_eq!(state.url.as_deref(), Some("https://example.com/api/v1/token"));
    }
    f.resume().set();
    f.pump(1);

    assert!(with_store(|s| s.connection_error.is_none()));
}

#[test]
fn sign_out_removes_the_credential_and_warns_when_the_request_fails() {
    let f = sign_out_fixture();
    f.state().fail_write = true;
    let credential = SignOutCredential::save();
    let s = projects::new();

    testing::modal_answer(&s, ACT_SIGN_OUT, 0, IDOK.0, None);
    assert!(!store::connected());
    assert!(!credential.saved());
    f.pump(1);

    assert_eq!(f.writes(), 1);
    let doc = testing::draw(&crate::screens::pairing::new());
    assert!(doc.items.iter().any(|item| item.text.as_deref().is_some_and(|text| text.contains("may still be valid"))));
}

#[test]
fn sign_out_removes_the_credential_without_warning_when_the_token_is_unauthorized() {
    let f = sign_out_fixture();
    f.state().write_status = 401;
    let credential = SignOutCredential::save();
    let s = projects::new();

    testing::modal_answer(&s, ACT_SIGN_OUT, 0, IDOK.0, None);
    f.pump(1);

    assert_eq!(f.writes(), 1);
    assert!(!store::connected());
    assert!(!credential.saved());
    assert!(with_store(|s| s.connection_error.is_none()));
}

#[test]
fn sign_out_keeps_the_credential_removed_if_the_app_shuts_down_while_revocation_is_pending() {
    let f = sign_out_fixture();
    f.state().block_write = true;
    let credential = SignOutCredential::save();
    let s = projects::new();

    testing::modal_answer(&s, ACT_SIGN_OUT, 0, IDOK.0, None);
    assert!(f.entered().wait(5000));
    store::store_shutdown();
    assert!(!credential.saved());

    f.resume().set();
    f.pump(1);
}

#[test]
fn sign_out_removes_the_credential_locally_if_the_route_is_missing() {
    let f = ScreenFixture::new(Vec::new());
    let credential = SignOutCredential::save();
    let s = projects::new();

    testing::modal_answer(&s, ACT_SIGN_OUT, 0, IDOK.0, None);
    f.pump(0);

    assert_eq!(f.reads() + f.writes(), 0);
    assert!(!store::connected());
    assert!(!credential.saved());
    assert!(with_store(|s| s.connection_error.is_none()));
}

#[test]
fn project_sessions_request_their_scope_and_open_the_project_board() {
    let e = setup();
    let s = e.open_sessions(&one());
    e.f.pump(1);
    // The sessions route filters its aggregate response in core/api.rs.
    assert_eq!(e.answer.lock().unwrap().last_url.as_deref(), Some("https://example.com/api/v1/sessions"));
    sessions_of(&s, |s| {
        assert_eq!(s.sessions.len(), 1);
        assert_eq!(s.sessions[0].id(), "a");
    });
    assert_eq!(s.id(), Some("sessions:o/one"));
    let doc = testing::draw(&s);
    assert_eq!(doc.items.iter().filter(|i| i.action == ACT_BOARD).count(), 1);
    assert_eq!(doc.items.iter().filter(|i| i.action == ACT_OPEN_SESSION).count(), 1);
    let board = projects::sessions::board_screen(&one());
    assert_eq!(board.id(), Some("pulls:o/one"));
    sessions_of(&s, |s| s.select_mode = true);
    testing::action(&s, ACT_PICK, 0);
    sessions_of(&s, |s| assert_eq!(s.picked, ["a"]));
    assert!(s.with(|s, cx| s.key(cx, u32::from(VK_ESCAPE.0), false, false)).unwrap());
    sessions_of(&s, |s| assert!(s.picked.is_empty()));
    e.check_saved("sessions:o/one", 1, Some("a"));
}

#[test]
fn projects_list_opens_a_projects_sessions() {
    let e = setup();
    let root = projects::new();
    e.pane.set_root(Some(root.clone()));
    root.with(|s, cx| s.refresh(cx));
    e.f.pump(2);
    e.check_saved("sessions:o/one", 1, Some("a"));
    e.check_saved("sessions:o/two", 1, Some("b"));
    assert!(e.cache.value("sessions").is_none());
    with_store(|s| s.routes = routes(3));
    let doc = testing::draw(&root);
    // The All shortcut has its own action, and project rows keep their indices.
    assert!(doc.items.iter().any(|i| i.action == ACT_ALL));
    assert_eq!(doc.items.iter().filter(|i| i.action == ACT_OPEN_PROJECT).count(), 2);
    testing::action(&root, ACT_OPEN_PROJECT, 1);
    assert_eq!(e.pane.depth(), 2);
    let project = e.pane.top().unwrap();
    assert_eq!(project.id(), Some("sessions:o/two"));
    testing::action(&project, ACT_BACK, 0);
    assert_eq!(e.pane.top(), Some(root));
}

#[test]
fn all_sessions_labels_each_project_and_searches_titles_and_branches() {
    let e = setup();
    let root = projects::new();
    e.pane.set_root(Some(root.clone()));
    e.answer(200, r#"{"sessions":[
        {"id":"a","repo":"o/one","status":"idle","title":"First"},
        {"id":"b","repo":"o/two","status":"running","title":"Second","branch":"release/Two"}
    ]}"#);
    root.with(|s, cx| s.refresh(cx));
    e.f.pump(2);
    testing::click(&root, "All");
    let all = e.pane.top().unwrap();
    assert_eq!(all.id(), Some("sessions-all"));
    all.with(|s, cx| s.refresh(cx));
    e.f.pump(1);

    let rows = || {
        let doc = testing::draw(&all);
        doc.items.into_iter().filter(|i| i.action == ACT_OPEN_SESSION).map(|i| i.text.unwrap()).collect::<Vec<_>>()
    };
    assert_eq!(rows(), ["First · One", "Second · o/two"]);
    for (query, expected) in [(w!("fIrSt"), "First · One"), (w!("RELEASE/"), "Second · o/two")] {
        // SAFETY: writes to the child edit created by visible(true), which notifies the active pane.
        unsafe { SetDlgItemTextW(e.pane.hwnd(), ID_SESSION_SEARCH, query) }.expect("the search edit exists");
        assert_eq!(rows(), [expected]);
    }
    // SAFETY: clears the same child edit.
    unsafe { SetDlgItemTextW(e.pane.hwnd(), ID_SESSION_SEARCH, w!("")) }.unwrap();
    assert_eq!(rows(), ["First · One", "Second · o/two"]);
}

#[test]
fn conversation_pins_reorder_rows_and_persist_per_server() {
    let e = setup();
    let origin = testing::unique_origin("session-pins");
    with_store(|s| s.server = Some(origin.clone()));
    e.answer(200, r#"{"sessions":[
        {"id":"a","repo":"o/one","status":"idle"},
        {"id":"b","repo":"o/one","status":"running","parentId":"a"}
    ]}"#);
    let open = || {
        let s = e.open_sessions(&one());
        e.f.pump(1);
        s
    };
    let toggle_pin = |s: &ScreenRef| {
        let doc = testing::draw(s);
        let pin = doc.items.iter().find(|i| i.action == ACT_PIN_SESSION && i.arg == 1).expect("the worker has a pin control");
        testing::action(s, pin.action, pin.arg);
    };
    let s = open();
    assert_eq!(laid_out(&s).0, "a ^a b");
    toggle_pin(&s);
    assert_eq!(laid_out(&s).0, "b a");

    let s = open();
    assert_eq!(laid_out(&s).0, "b a");
    with_store(|s| s.server = Some(testing::unique_origin("other-pins")));
    assert_eq!(laid_out(&open()).0, "a ^a b");
    with_store(|s| s.server = Some(origin));
    let s = open();
    toggle_pin(&s);
    assert_eq!(laid_out(&s).0, "a ^a b");
    assert_eq!(laid_out(&open()).0, "a ^a b");
}

/// Holds the saved file of `key` open without write sharing, so the cache cannot replace it.
fn lock_saved(cache: &DiskCache, key: &str) -> std::fs::File {
    use std::os::windows::fs::OpenOptionsExt;
    let path = cache.directory().join(briareus_core::cache::cache_file_name(key));
    std::fs::OpenOptions::new().read(true).share_mode(1 /* FILE_SHARE_READ */).open(path).expect("the saved file")
}

#[test]
fn project_counts_save_live_scope_when_project_cache_is_stale() {
    let e = setup();
    e.save("projects", "[]");
    let lock = lock_saved(&e.cache, "projects");
    let root = projects::new();
    e.pane.set_root(Some(root.clone()));
    root.with(|s, cx| s.refresh(cx));
    e.f.pump(2);
    assert_eq!(e.cache.value("projects").unwrap().count(), 0);
    e.check_saved("sessions:o/one", 1, Some("a"));
    e.check_saved("sessions:o/two", 1, Some("b"));
    projects::recount(Some(&e.pane));
    drop(lock);
}

#[test]
fn project_sessions_restore_cached_rows_and_handle_errors_and_empty_results() {
    let e = setup();
    e.open_sessions(&one());
    e.f.pump(1);
    e.answer(503, r#"{"error":"Unavailable"}"#);
    let s = e.open_sessions(&one());
    sessions_of(&s, |s| {
        assert_eq!(s.sessions.len(), 1);
        assert!(s.loaded);
    });
    e.f.pump(1);
    sessions_of(&s, |s| {
        assert_eq!(s.sessions.len(), 1);
        assert!(s.error.is_some());
    });
    e.check_saved("sessions:o/one", 1, Some("a"));
    e.answer(200, r#"{"sessions":[]}"#);
    s.with(|s, cx| s.refresh(cx));
    e.f.pump(1);
    sessions_of(&s, |s| {
        assert!(s.sessions.is_empty());
        assert!(s.error.is_none());
    });
    e.check_saved("sessions:o/one", 0, None);
}

#[test]
fn deleting_a_session_clears_its_project_cache() {
    let e = setup();
    e.save("sessions:o/two", r#"[{"id":"b","repo":"o/two","status":"idle"}]"#);
    e.open_sessions(&one());
    e.f.pump(1);
    e.save("transcript:a", r#"{"messages":[]}"#);
    projects::sessions_forget(Some("o/one"), "a");
    e.check_saved("sessions:o/one", 0, None);
    e.check_saved("sessions:o/two", 1, Some("b"));
    assert!(e.cache.value("transcript:a").is_none());
    e.answer(503, r#"{"error":"Unavailable"}"#);
    let s = e.open_sessions(&one());
    sessions_of(&s, |s| assert!(s.sessions.is_empty()));
    e.f.pump(1);
}

#[test]
fn project_sessions_discard_hidden_and_destroyed_request_completions() {
    let e = setup();
    let s = e.open_sessions(&one());
    e.f.pump(1);
    e.f.state().block_read = true;
    e.answer(200, r#"{"sessions":[]}"#);
    s.with(|s, cx| s.refresh(cx));
    assert!(e.f.entered().wait(5000));
    s.with(|s, cx| s.visible(cx, false));
    e.f.resume().set();
    // The cancelled read arrives, as the C drain counts it, and never reaches the screen.
    e.f.pump(1);
    sessions_of(&s, |s| assert_eq!(s.sessions.len(), 1));
    e.check_saved("sessions:o/one", 1, Some("a"));
    e.f.entered().reset();
    e.f.resume().reset();
    s.with(|s, cx| s.refresh(cx));
    assert!(e.f.entered().wait(5000));
    e.pane.set_root(None);
    e.f.resume().set();
    e.f.pump(1);
    e.check_saved("sessions:o/one", 1, Some("a"));
}

/// The conversation rows as laid out, each orchestrator's chevron after its row as "^id", and its tip.
fn laid_out(s: &ScreenRef) -> (String, Option<String>) {
    let doc = testing::draw(s);
    let ids: Vec<String> = sessions_of(s, |s| s.sessions.iter().map(|x| x.id().to_string()).collect());
    let mut out = Vec::new();
    let mut tip = None;
    for it in &doc.items {
        let row = it.action == ACT_OPEN_SESSION || it.action == ACT_PICK;
        if row || it.action == ACT_FOLD_SESSION {
            out.push(format!("{}{}", if row { "" } else { "^" }, ids[it.arg as usize]));
        }
        if it.action == ACT_FOLD_SESSION {
            tip = it.tip.clone();
        }
    }
    (out.join(" "), tip)
}

fn bulk_ids(s: &ScreenRef, del: bool) -> String {
    s.with_as(|s: &mut SessionsScreen, cx| s.bulk_ids(cx, del, false).join(" ")).unwrap()
}

fn select_all(s: &ScreenRef) -> usize {
    s.with_as(|s: &mut SessionsScreen, cx| {
        s.select_all(cx);
        s.picked.len()
    })
    .unwrap()
}

#[test]
fn project_sessions_nest_workers_under_their_orchestrator_and_fold_them_with_their_picks() {
    let e = setup();
    e.answer(
        200,
        r#"{"sessions":[{"id":"w2","repo":"o/one","status":"running","parentId":"o1"},{"id":"a","repo":"o/one","status":"idle"},{"id":"o1","repo":"o/one","status":"running","orchestrator":true},{"id":"w1","repo":"o/one","status":"closed","parentId":"o1"}]}"#,
    );
    let s = e.open_sessions(&one());
    e.f.pump(1);
    sessions_of(&s, |s| assert_eq!(s.sessions.len(), 4));
    let (rows, shown_tip) = laid_out(&s);
    assert_eq!(rows, "a o1 ^o1 w2 w1");
    // Select all picks the rows on show; folding drops the picks of the workers it hides.
    sessions_of(&s, |s| s.select_mode = true);
    assert_eq!(select_all(&s), 4);
    testing::action(&s, ACT_FOLD_SESSION, 2);
    let (rows, folded_tip) = laid_out(&s);
    assert_eq!(rows, "a o1 ^o1");
    assert!(shown_tip.is_some() && folded_tip.is_some() && shown_tip != folded_tip);
    sessions_of(&s, |s| assert_eq!(s.picked.len(), 2));
    assert_eq!(bulk_ids(&s, true), "a o1");
    assert_eq!(select_all(&s), 2);
    // The open conversation stays on show under its folded orchestrator, and only then may be picked.
    e.pane.set_selected_id(Some("conversation:w2"));
    assert_eq!(laid_out(&s).0, "a o1 ^o1 w2");
    assert_eq!(select_all(&s), 3);
    assert_eq!(bulk_ids(&s, false), "a o1 w2");
    assert_eq!(bulk_ids(&s, true), "a o1 w2");
    e.pane.set_selected_id(None);
    // A pick a fold hides afterwards is still left out of the bulk action.
    assert_eq!(bulk_ids(&s, true), "a o1");
    testing::action(&s, ACT_FOLD_SESSION, 2);
    assert_eq!(laid_out(&s).0, "a o1 ^o1 w2 w1");
    assert_eq!(bulk_ids(&s, true), "a o1 w2");
}
