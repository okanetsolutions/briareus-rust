//! Port of the pull request screens' cases of tests/app_action_runtime_tests.c: an errand's runtime submitted from the
//! board and from one pull request, the runtime popup, the confirmed project default from both views, the buttons after
//! the popup's owner is covered or replaced, and a refused code review shown and not sent again.
//! The selection's own cases are in action_runtime_tests.rs.

use crate::action_runtime::ActionRuntime;
use crate::dialogs::ids::{IDC_EFFORT, IDC_MODEL, IDC_START, IDCANCEL};
use crate::dialogs::{item, send, win};
use crate::doc::Doc;
use crate::pane::Pane;
use crate::screens::pulls::actions::{action_prompt, row_actions};
use crate::screens::pulls::internal::{
    ACT_OPEN_FEEDBACK, ACT_PULL_ACTION, ACT_RUNS, ACT_START_ACTION, PR_TAB_BODY, PullScreen, PullsScreen,
};
use crate::screens::pulls::list_loading::board_start;
use crate::screens::pulls::list_view::pull_menu;
use crate::screens::pulls::pull_loading::pull_load;
use crate::screens::pulls::pull_writes::start_action;
use crate::screens::pulls::{new as pulls_screen_new, pull_detail_new};
use crate::screens::{Cx, Screen, ScreenRef};
use crate::store::{self, with_store};
use crate::testing::{FixtureTransport, ScreenFixture, action, draw, modal_answer};
use briareus_core::board::{BoardAction, pull_summaries_parse};
use briareus_core::cache::DiskCache;
use briareus_core::json::Json;
use briareus_core::models::{Project, Route, RuntimeChoice, sessions_parse};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use windows::Win32::Foundation::{HWND, LPARAM, POINT};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled;
use windows::Win32::UI::WindowsAndMessaging::{EnumThreadWindows, GetClassNameW, IsWindowVisible, WM_COMMAND};
use windows::core::BOOL;

const RUNTIMES: &str = concat!(
    "{\"default\":{\"providerId\":1,\"model\":\"gpt\",\"effort\":\"high\"},\"providers\":[",
    "{\"id\":1,\"label\":\"Codex label is not identity\",\"available\":true,\"models\":[{\"id\":\"gpt\"}]},",
    "{\"id\":2,\"label\":\"Custom account\",\"available\":true,\"defaultModel\":\"opus\",\"models\":[",
    "{\"id\":\"opus\",\"efforts\":[\"low\",\"high\"],\"defaultEffort\":\"high\"},",
    "{\"id\":\"sonnet\",\"efforts\":[\"medium\"],\"defaultEffort\":\"medium\"}]}]}"
);
const PROVIDERS: &str =
    "{\"providers\":[{\"id\":1,\"binary\":\"claude\"},{\"id\":2,\"binary\":\"codex\",\"available\":true,\"auth\":{\"loggedIn\":true}}]}";
const CATALOG: &str = "[{\"id\":\"review\",\"label\":\"Code review\",\"binary\":\"codex\"}]";
const CB_GETCOUNT: u32 = 0x0146;

/// The C suite's `ROUTES`, with the access of `/providers` (which one case changes).
fn routes(providers: &str) -> Vec<Route> {
    let r = |m: &str, p: &str, a: &str| Route { method: m.into(), path: p.into(), access: a.into() };
    vec![
        r("GET", "/runtimes", "read"),
        r("GET", "/providers", providers),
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
    fn transport(&self) -> Arc<FixtureTransport> {
        self.f.transport.clone()
    }
}

impl Drop for Setup {
    fn drop(&mut self) {
        self.cache.remove_all();
        with_store(|s| s.cache = None);
    }
}

fn setup_with(name: &str, providers: &str) -> Setup {
    let f = ScreenFixture::new(routes(providers));
    let dir = std::env::temp_dir().join(format!("acr-pulls-{name}-{}", std::process::id()));
    let cache = Arc::new(DiskCache::new(dir));
    cache.remove_all();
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

fn setup(name: &str) -> Setup {
    setup_with(name, "admin")
}

fn project() -> Project {
    Project { repo: "o/r".into(), ..Default::default() }
}

fn review() -> BoardAction {
    BoardAction {
        id: "review".into(),
        label: "Code review".into(),
        binary: Some("codex".into()),
        advertised: true,
        ..Default::default()
    }
}

fn sonnet() -> RuntimeChoice {
    RuntimeChoice { provider_id: 2, model: Some("sonnet".into()), effort: Some("medium".into()) }
}

fn board<R>(s: &ScreenRef, f: impl FnOnce(&mut PullsScreen, &Cx) -> R) -> R {
    s.with_as::<PullsScreen, R>(f).expect("the board is not busy")
}

fn pull<R>(s: &ScreenRef, f: impl FnOnce(&mut PullScreen, &Cx) -> R) -> R {
    s.with_as::<PullScreen, R>(f).expect("the pull request screen is not busy")
}

/// The view's (busy, uncertain, write_error, dialog_open).
fn view_state(s: &ScreenRef, detail: bool) -> (bool, bool, Option<String>, bool) {
    if detail {
        pull(s, |p, _| (p.busy, p.uncertain, p.write_error.clone(), p.dialog_open))
    } else {
        board(s, |b, _| (b.busy, b.uncertain, b.write_error.clone(), b.dialog_open))
    }
}

/// Starts the errand from the view, as the C called `screen_pulls_start_action` or `screen_pulls_board_start`.
fn start(s: &ScreenRef, detail: bool, a: &BoardAction, runtime: Option<&RuntimeChoice>) {
    if detail {
        pull(s, |p, cx| start_action(p, cx, a, None, runtime));
    } else {
        board(s, |b, cx| board_start(b, cx, 12, "topic", a, None, runtime));
    }
}

fn body(t: &Setup) -> Json {
    t.f.state().body.clone().expect("the write had a JSON body")
}

fn exact_payload(t: &Setup) {
    let (method, url) = {
        let s = t.f.state();
        (s.method.clone(), s.url.clone())
    };
    assert_eq!(method.as_deref(), Some("POST"));
    assert_eq!(url.as_deref(), Some("https://example.com/api/v1/actions"));
    let b = body(t);
    assert_eq!(b.count(), 6);
    assert_eq!(b.get("repo").str(), Some("o/r"));
    assert_eq!(b.get("action").str(), Some("review"));
    assert_eq!(b.get("prNumber").int_or(0), 12);
    assert_eq!(b.get("provider").int_or(0), 2);
    assert_eq!(b.get("model").str(), Some("sonnet"));
    assert_eq!(b.get("effort").str(), Some("medium"));
    assert!(b.get("providerId").is_null());
}

/// The dialog shown on this thread (C `find_modal`).
fn modal_window() -> Option<HWND> {
    unsafe extern "system" fn found(window: HWND, lp: LPARAM) -> BOOL {
        let mut name = [0u16; 32];
        // SAFETY: the buffer is valid for its length; lp is the `HWND` slot the caller keeps alive.
        unsafe {
            let n = GetClassNameW(window, &mut name).max(0) as usize;
            if String::from_utf16_lossy(&name[..n]) == "#32770" && IsWindowVisible(window).as_bool() {
                *(lp.0 as *mut HWND) = window;
                return BOOL(0);
            }
        }
        BOOL(1)
    }
    let mut window = HWND::default();
    // SAFETY: the callback writes only `window`, which outlives the enumeration.
    unsafe {
        let _ = EnumThreadWindows(GetCurrentThreadId(), Some(found), LPARAM(&mut window as *mut HWND as isize));
    }
    (!window.is_invalid()).then_some(window)
}

fn enabled(dialog: HWND, id: i32) -> bool {
    // SAFETY: a plain query of a control of a dialog of this thread.
    unsafe { IsWindowEnabled(item(dialog, id)) }.as_bool()
}

#[track_caller]
fn pump_now(expected: usize) {
    assert_eq!(store::dispatch_wait(expected, 10000), expected, "request completions delivered");
}

/// A screen that does nothing (C `{.destroy = screen_release}`).
struct Plain;
impl Screen for Plain {
    fn layout(&mut self, _cx: &Cx, _doc: &mut Doc) {}
}

#[test]
fn review_selects_valid_codex_runtime_and_submits_exact_action_once_from_both_views() {
    let mut t = setup("valid");
    let runtime = ActionRuntime::new("o/r", Some("codex"), true, None);
    ActionRuntime::load(&runtime);
    t.f.pump(2);
    let chosen = {
        let mut r = runtime.borrow_mut();
        assert!(r.ready);
        assert!(r.select(2, Some("sonnet"), None));
        r.take().expect("a runtime is chosen")
    };
    let catalog = Json::parse_str(CATALOG).unwrap();
    let actions = row_actions(&catalog, None, 0);
    let review = actions.iter().find(|a| a.id == "review").expect("review is offered").clone();
    let screen = pulls_screen_new(&project());
    let _pane = t.f.mount(&screen);
    start(&screen, false, &review, Some(&chosen));
    start(&screen, false, &review, Some(&chosen)); // duplicate submit
    t.f.pump(1);
    assert_eq!(t.f.writes(), 1);
    assert!(!view_state(&screen, false).0);
    exact_payload(&t);
    screen.destroy();
    let screen = pull_detail_new(&project(), 12, None, None);
    screen.set_pane(t.f.pane.as_ref());
    pull(&screen, |p, _| p.pr = Json::parse_str("{\"headRef\":\"topic\"}").unwrap());
    start(&screen, true, &review, Some(&chosen));
    start(&screen, true, &review, Some(&chosen));
    t.f.pump(1);
    assert_eq!(t.f.writes(), 2);
    assert!(!view_state(&screen, true).0);
    exact_payload(&t);
    start(&screen, true, &review, None);
    assert!(!view_state(&screen, true).0);
    assert_eq!(t.f.writes(), 2);
    t.f.set_permission("read");
    start(&screen, true, &review, Some(&chosen));
    assert_eq!(t.f.writes(), 2);
    screen.destroy();
}

#[test]
fn sessions_capability_cannot_resurrect_retired_review_trigger() {
    let _t = setup("retired");
    // /sessions must not imply support for review.
    assert_eq!(row_actions(&Json::Null, None, 0).len(), 0);
    assert_eq!(row_actions(&Json::array(), None, 0).len(), 0);
}

#[test]
fn old_endpoint_action_catalog_cannot_overwrite_current_metadata_or_cache() {
    let mut t = setup("obsolete");
    {
        let mut s = t.f.state();
        s.block_read = true;
        s.read_response = Some("{\"actions\":[{\"id\":\"review\",\"label\":\"Old catalog\",\"binary\":\"other-cli\"}]}".into());
    }
    let screen = pull_detail_new(&project(), 12, None, None);
    let _pane = t.f.mount(&screen);
    pull(&screen, pull_load);
    assert!(t.f.entered().wait(5000));
    pull(&screen, |p, _| p.catalog = Json::parse_str(CATALOG).unwrap());
    // Complete the unsupported pull read first, then replace the connection before the held action catalog returns.
    t.f.pump(1);
    let original = with_store(|s| s.client.take());
    t.f.resume().set();
    t.f.pump(1);
    assert_eq!(pull(&screen, |p, _| p.catalog.at(0).get("binary").str().map(str::to_string)).as_deref(), Some("codex"));
    assert!(t.cache.value("actions").is_none());
    assert_eq!(t.f.writes(), 0);
    with_store(|s| s.client = original);
    screen.destroy();
}

#[test]
fn action_post_completions_ignore_replaced_endpoint_account_and_project() {
    for view in 0..2 {
        for change in 0..3 {
            for fail in 0..2 {
                let detail = view != 0;
                let mut t = setup(&format!("stale{view}{change}{fail}"));
                {
                    let mut s = t.f.state();
                    s.block_write = true;
                    s.fail_write = fail != 0;
                }
                let screen = if detail { pull_detail_new(&project(), 12, None, None) } else { pulls_screen_new(&project()) };
                let _pane = t.f.mount(&screen);
                let mut review = review();
                review.label = String::new();
                if detail {
                    pull(&screen, |p, _| {
                        p.write_error = Some("current-context-error".into());
                        p.pr = Json::parse_str("{\"headRef\":\"topic\"}").unwrap();
                    });
                } else {
                    board(&screen, |b, _| b.write_error = Some("current-context-error".into()));
                }
                start(&screen, detail, &review, Some(&sonnet()));
                assert!(t.f.entered().wait(5000));
                let original = with_store(|s| s.client.clone());
                match change {
                    0 => with_store(|s| s.client = None),
                    1 => with_store(|s| s.device.id = "different-account".into()),
                    _ => {
                        if detail {
                            pull(&screen, |p, _| p.project.repo = "another/project".into());
                        } else {
                            board(&screen, |b, _| b.project.repo = "another/project".into());
                        }
                    }
                }
                t.f.resume().set();
                t.f.pump(1);
                let (busy, uncertain, error, _) = view_state(&screen, detail);
                assert_eq!(error.as_deref(), Some("current-context-error"));
                assert!(!uncertain);
                assert!(!busy);
                assert_eq!(t.f.reads(), 0);
                assert_eq!(t.f.writes(), 1);
                with_store(|s| s.client = original);
                screen.destroy();
            }
        }
    }
}

/// What the prompt answered: the input and the runtime, None when cancelled.
type Prompted = Option<(Option<String>, Option<RuntimeChoice>)>;

/// The popup's owner (C `modal_source` with `prompt_driver`): its action asks for the review's runtime.
struct Owner {
    answer: Rc<RefCell<Prompted>>,
}

impl Screen for Owner {
    fn layout(&mut self, _cx: &Cx, _doc: &mut Doc) {}
    fn action(&mut self, cx: &Cx, _action: i32, _arg: isize, _pt: POINT) {
        *self.answer.borrow_mut() = action_prompt(cx, "o/r", &review(), 12);
    }
}

#[test]
fn runtime_popup_selects_model_cancels_and_rejects_changed_owners_or_tokens() {
    for scenario in 0..5 {
        let mut t = setup(&format!("popup{scenario}"));
        t.f.state().block_read = true;
        let answer = Rc::new(RefCell::new(None));
        let source = ScreenRef::new(None, Owner { answer: answer.clone() });
        let pane = t.f.mount(&source);
        pane.set_root(Some(source.clone()));
        let transport = t.transport();
        let during_pane = pane.clone();
        let during: Box<dyn FnOnce()> = Box::new(move || {
            assert!(transport.entered.wait(5000));
            if scenario == 4 {
                return; // Close while the catalog worker is held.
            }
            transport.resume.set();
            pump_now(2);
            let dialog = modal_window().expect("the runtime popup is shown");
            assert_eq!(send(item(dialog, IDC_MODEL), CB_GETCOUNT, 0, 0), 2);
            assert!(enabled(dialog, IDC_START));
            send(item(dialog, IDC_MODEL), win::CB_SETCURSEL, 1, 0);
            send(dialog, WM_COMMAND, (IDC_MODEL as usize) | ((win::CBN_SELCHANGE as usize) << 16), 0);
            assert_eq!(send(item(dialog, IDC_EFFORT), CB_GETCOUNT, 0, 0), 1);
            if scenario == 2 {
                during_pane.set_root(None);
            }
            if scenario == 3 {
                with_store(|s| s.device.id = "changed-during-popup".into());
            }
        });
        let id = if scenario == 1 || scenario == 4 { IDCANCEL } else { IDC_START };
        modal_answer(&source, 0, 0, id, Some(during));
        let got = answer.borrow_mut().take();
        assert_eq!(got.is_some(), scenario == 0, "scenario {scenario}");
        if let Some((_, choice)) = got {
            assert_eq!(choice, Some(sonnet()));
        }
        if scenario == 4 {
            t.f.resume().set();
            t.f.pump(1);
            assert_eq!(t.f.reads(), 1);
        }
        assert_eq!(t.f.writes(), 0);
        pane.set_root(None);
    }
}

/// C `entry_screen`: the board with one row or the pull request with its errand, the catalog offering a review, as the
/// pane's root.
fn entry_screen(t: &mut Setup, detail: bool) -> (ScreenRef, Pane) {
    let catalog = Json::parse_str(CATALOG).unwrap();
    // The C cleared the screen's visible handlers to keep unrelated navigation reads out; here the poll they start
    // (a timer due at once, which a dialog's loop would run) is stopped once the screen is shown.
    let screen = if detail {
        let s = pull_detail_new(&project(), 12, None, None);
        pull(&s, |p, _| {
            p.pr = Json::parse_str("{\"headRef\":\"topic\"}").unwrap();
            p.actions = row_actions(&catalog, None, 0);
            assert_eq!(p.actions.len(), 1);
        });
        s
    } else {
        let s = pulls_screen_new(&project());
        board(&s, |b, _| {
            b.catalog = catalog.clone();
            let rows = Json::parse_str("[{\"number\":12,\"title\":\"Review fixture\",\"branch\":\"topic\"}]").unwrap();
            b.pulls = pull_summaries_parse(&rows);
            assert_eq!(b.pulls.len(), 1);
        });
        s
    };
    let pane = t.f.mount(&screen);
    pane.set_root(Some(screen.clone()));
    stop_poll(&screen, detail);
    (screen, pane)
}

fn stop_poll(screen: &ScreenRef, detail: bool) {
    if detail {
        pull(screen, |p, _| p.poller.stop());
    } else {
        board(screen, |b, _| b.poller.stop());
    }
}

/// C `during_entry_popup`: the runtime read answers, the popup is checked, and its owner is covered (1) or replaced (2).
fn during_entry_popup(t: &Setup, pane: &Pane, reads: usize, owner_change: i32) -> Box<dyn FnOnce()> {
    let transport = t.transport();
    let pane = pane.clone();
    Box::new(move || {
        assert!(transport.entered.wait(5000));
        assert_eq!(transport.state().writes, 0);
        transport.resume.set();
        pump_now(reads);
        let dialog = modal_window().expect("the runtime popup is shown");
        assert!(enabled(dialog, IDC_START));
        if with_store(|s| s.device.permission == "manage") {
            assert_eq!(send(item(dialog, IDC_MODEL), CB_GETCOUNT, 0, 0), 1);
            assert!(!enabled(dialog, IDC_MODEL));
            assert!(!enabled(dialog, IDC_EFFORT));
        }
        if owner_change != 0 {
            let child = ScreenRef::new(None, Plain);
            if owner_change == 1 {
                pane.push(child);
            } else {
                pane.set_root(Some(child));
            }
        }
    })
}

fn manage_on_project() {
    with_store(|s| {
        s.device.permission = "manage".into();
        s.device.repos = vec!["o/r".into()];
    });
}

#[test]
fn manage_review_confirms_server_default_and_handles_success_refusal_uncertainty_in_both_entry_points() {
    let refusal = "Code review requires a Claude Code provider; select one in Settings or for this action";
    for detail in [false, true] {
        for denied in [false, true] {
            for outcome in 0..3 {
                // Normal discovery denies /providers locally; also cover an actual 403 after a stale discovery grant.
                let mut t = setup_with(&format!("manage{}{}{outcome}", detail as i32, denied as i32), if denied { "read" } else { "admin" });
                t.f.state().block_read = true;
                manage_on_project();
                {
                    let mut r = t.replies();
                    r.provider_status = 403;
                    r.provider = "{\"error\":\"Admin permission required\"}".into();
                    // The real catalog has no binary; even a provider labelled Claude is left for server validation.
                    r.runtime = if outcome != 0 {
                        RUNTIMES.into()
                    } else {
                        "{\"default\":{\"providerId\":2,\"model\":\"opus\",\"effort\":\"low\"},\"providers\":[{\"id\":2,\"label\":\"Custom account\",\"available\":true,\"defaultModel\":\"opus\",\"models\":[{\"id\":\"opus\",\"efforts\":[\"low\",\"high\"],\"defaultEffort\":\"high\"}]}]}".into()
                    };
                }
                let reads = if denied { 2 } else { 1 };
                {
                    let mut s = t.f.state();
                    if outcome == 1 {
                        s.write_status = 400;
                        s.write_response = Some(format!("{{\"error\":\"{refusal}\"}}"));
                    }
                    if outcome == 2 {
                        s.fail_write = true;
                    }
                }
                let (screen, pane) = entry_screen(&mut t, detail);
                let act = if detail { ACT_START_ACTION } else { ACT_PULL_ACTION };
                // Cancel is never permission to submit, even when a compatible project default is available.
                modal_answer(&screen, act, 0, IDCANCEL, Some(during_entry_popup(&t, &pane, reads, 0)));
                assert_eq!(t.f.writes(), 0);
                assert!(!view_state(&screen, detail).3);
                t.f.entered().reset();
                t.f.resume().reset();
                modal_answer(&screen, act, 0, IDC_START, Some(during_entry_popup(&t, &pane, reads, 0)));
                action(&screen, act, 0); // busy prevents a duplicate popup or submit
                t.f.pump(1);
                assert_eq!(t.f.writes(), 1);
                assert!(!view_state(&screen, detail).3);
                {
                    let s = t.f.state();
                    assert_eq!(s.method.as_deref(), Some("POST"));
                    assert_eq!(s.url.as_deref(), Some("https://example.com/api/v1/actions"));
                }
                let b = body(&t);
                assert_eq!(b.count(), 3);
                assert_eq!(b.get("action").str(), Some("review"));
                assert_eq!(b.get("repo").str(), Some("o/r"));
                assert_eq!(b.get("prNumber").int_or(0), 12);
                assert!(b.get("provider").is_null() && b.get("model").is_null() && b.get("effort").is_null());
                let (busy, uncertain, error, _) = view_state(&screen, detail);
                assert_eq!(uncertain, outcome == 2);
                assert!(!busy);
                match outcome {
                    0 => assert!(error.is_none()),
                    1 => assert!(error.as_deref().is_some_and(|e| e.contains(refusal)), "{error:?}"),
                    _ => {
                        assert!(error.is_some());
                        action(&screen, act, 0);
                    }
                }
                assert_eq!(t.f.writes(), 1);
                assert_eq!(t.f.reads(), 2 * reads);
                pane.set_root(None);
            }
        }
    }
}

#[test]
fn review_buttons_recover_after_popup_owner_is_covered_and_survive_owner_replacement() {
    for detail in [false, true] {
        for replace in [false, true] {
            let mut t = setup(&format!("covered{}{}", detail as i32, replace as i32));
            t.f.state().block_read = true;
            let (source, pane) = entry_screen(&mut t, detail);
            let retained = (detail && replace).then(|| source.share("pull:o/r#12:tab:0", Some(PR_TAB_BODY)));
            let act = if detail { ACT_START_ACTION } else { ACT_PULL_ACTION };
            modal_answer(&source, act, 0, IDC_START, Some(during_entry_popup(&t, &pane, 2, if replace { 2 } else { 1 })));
            assert_eq!(t.f.writes(), 0);
            if !replace {
                assert!(pane.contains_screen(&source));
                assert!(pane.top().as_ref() != Some(&source));
                assert!(!view_state(&source, detail).3);
                pane.pop();
                // Shown again, the screen starts its poll, which the C's cleared visible handler never did.
                stop_poll(&source, detail);
                assert!(pane.top().as_ref() == Some(&source));
                t.f.entered().reset();
                t.f.resume().reset();
                modal_answer(&source, act, 0, IDCANCEL, Some(during_entry_popup(&t, &pane, 2, 0)));
                assert!(!view_state(&source, detail).3);
                assert_eq!(t.f.reads(), 4);
            } else {
                assert!(!pane.contains_screen(&source));
                if let Some(view) = retained {
                    assert!(!pull(&view, |s, _| s.dialog_open));
                    view.destroy();
                }
            }
            assert_eq!(t.f.writes(), 0);
            pane.set_root(None);
        }
    }
}

#[test]
fn the_review_pill_follows_its_review_from_the_click_to_the_end() {
    let mut t = setup("pill");
    let (screen, pane) = entry_screen(&mut t, false);
    with_store(|s| s.routes.push(Route { method: "GET".into(), path: "/sessions".into(), access: "read".into() }));
    // The real catalog names no binary for a review, so the click starts it without asking for a runtime.
    board(&screen, |b, _| b.catalog = Json::parse_str("[{\"id\":\"review\",\"label\":\"Code review\"}]").unwrap());
    {
        let mut s = t.f.state();
        s.block_write = true;
        s.write_response = Some(
            "{\"session\":{\"id\":\"review-12\",\"status\":\"preparing\",\"activity\":\"review\",\"startedOnPr\":12}}".into(),
        );
        // By the time the sessions are read again the review is over and its session gone.
        s.read_response = Some("{\"sessions\":[]}".into());
    }
    // How many controls start an errand, and how many open the pull request on its runs.
    let controls = |screen: &ScreenRef| {
        let doc = draw(screen);
        let fires = |action: i32| doc.items.iter().filter(|i| i.action == action).count();
        (fires(ACT_PULL_ACTION), fires(ACT_RUNS))
    };
    assert_eq!(controls(&screen), (1, 0));
    action(&screen, ACT_PULL_ACTION, 0);
    assert!(t.f.entered().wait(5000));
    assert_eq!(controls(&screen), (0, 0), "nothing to click while the start is sent");
    t.f.resume().set();
    t.f.pump(1);
    assert_eq!(t.f.writes(), 1);
    assert_eq!(controls(&screen), (0, 2), "the pill and the runs link both open the review under way");
    t.f.pump(1);
    assert_eq!(controls(&screen), (1, 0), "offered again once the review is over");
    pane.set_root(None);
}

#[test]
fn feedback_being_implemented_is_opened_not_started_again() {
    let mut t = setup("implementing");
    let (screen, pane) = entry_screen(&mut t, false);
    let run = |activity: &str, status: &str, asking: bool| {
        let session = format!(
            "{{\"id\":\"a\",\"status\":\"{status}\",\"awaitingAnswer\":{asking},\"activity\":\"{activity}\",\"startedOnPr\":12}}"
        );
        sessions_parse(&Json::parse_str(&format!("[{session}]")).unwrap()).unwrap()
    };
    board(&screen, |b, _| {
        let catalog = "[{\"id\":\"review\",\"label\":\"Code review\"},{\"id\":\"implement-feedback\",\"label\":\"Implement feedback\"}]";
        b.catalog = Json::parse_str(catalog).unwrap();
        let rows = "[{\"number\":12,\"title\":\"Fixture\",\"branch\":\"topic\",\"labels\":[\"feedback-given\"]}]";
        b.pulls = pull_summaries_parse(&Json::parse_str(rows).unwrap());
        b.runs = run("implement-feedback", "running", false);
    });
    // How many of the row's controls, and of its menu's items, start an errand, and how many open it on its runs.
    let controls = |screen: &ScreenRef| {
        let doc = draw(screen);
        let fires = |action: i32| doc.items.iter().filter(|i| i.action == action).count();
        (fires(ACT_PULL_ACTION), fires(ACT_RUNS))
    };
    let menu = |screen: &ScreenRef| {
        let items = board(screen, |b, _| pull_menu(b, 0));
        let fires = |action: i32| items.iter().filter(|i| i.1 == action).count();
        (fires(ACT_PULL_ACTION), fires(ACT_RUNS))
    };
    assert_eq!(controls(&screen), (0, 2), "the pill and the runs link both open it");
    // Code review is still started from the menu; the fixture's server has no route for Run.
    assert_eq!(menu(&screen), (1, 2));

    // It has not ended while it waits for an answer: the pill and the menu lead to its question.
    board(&screen, |b, _| b.runs = run("implement-feedback", "idle", true));
    assert_eq!((controls(&screen), menu(&screen)), ((0, 1), (1, 1)));
    assert_eq!(draw(&screen).items.iter().filter(|i| i.action == ACT_OPEN_FEEDBACK).count(), 1);
    assert_eq!(board(&screen, |b, _| pull_menu(b, 0)).iter().filter(|i| i.1 == ACT_OPEN_FEEDBACK).count(), 1);

    // Its push takes the label that asked for it, and it still runs.
    board(&screen, |b, _| b.runs = run("implement-feedback", "running", false));
    board(&screen, |b, _| b.pulls[0].labels.clear());
    assert_eq!(controls(&screen), (0, 2));

    board(&screen, |b, _| b.runs = run("implement-feedback", "idle", false));
    assert_eq!(controls(&screen), (1, 1), "a review is offered again once it is over");

    board(&screen, |b, _| b.runs = run("review", "idle", true));
    assert_eq!(controls(&screen), (1, 1), "a review that left a question is over");
    pane.set_root(None);
}

#[test]
fn a_refused_review_says_why_and_is_not_sent_again_from_both_views() {
    for detail in [false, true] {
        let mut t = setup(&format!("refused{}", detail as i32));
        {
            let mut s = t.f.state();
            s.write_status = 409;
            s.write_response =
                Some("{\"error\":\"Another session is reviewing this revision.\",\"code\":\"review_round_in_progress\",\"reviewRounds\":{\"used\":3}}".into());
        }
        let (screen, pane) = entry_screen(&mut t, detail);
        start(&screen, detail, &review(), Some(&sonnet()));
        t.f.pump(1);
        let (busy, uncertain, error, dialog_open) = view_state(&screen, detail);
        assert!(!busy && !uncertain && !dialog_open);
        assert!(error.as_deref().is_some_and(|e| e.contains("Another session is reviewing this revision.")), "{error:?}");
        assert_eq!(t.f.writes(), 1);
        pane.set_root(None);
    }
}
