//! Port of tests/app_conversation_tests.c: the working line follows the polled session, and a removed review stops
//! polling while keeping its pull request.

use super::attach_tests::route;
use crate::doc::{ACTION_TIP, Doc};
use crate::screens::conversation::tools::{
    ACT_ALARM_DAILY, ACT_ALARM_ONCE, ACT_ALARMS, ACT_BTW, ACT_CANCEL_ALARM, ACT_OPEN_PUBLISHED_FILE, ACT_PUBLISH_FILE,
    ACT_RECOVERY, ACT_RESUME, ACT_TASK_HISTORY,
};
use crate::screens::conversation::{
    self, ACT_MENU_ITEM, ACT_PREVIEW, ACT_REFRESH_OUTCOME, ConversationScreen, MENU_LINK_PR, MENU_PULL, MENU_QA_LOOP, MENU_SESSION_TOOLS,
};
use crate::screens::{HEADER_BUTTONS, HeaderInfo, ScreenRef};
use crate::store::{self, with_store};
use crate::testing::{ScreenFixture, action, draw, modal_answer};
use briareus_core::cache::DiskCache;
use briareus_core::json::Json;
use briareus_core::models::Session;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use windows::Win32::UI::Input::KeyboardAndMouse::GetActiveWindow;
use windows::Win32::UI::WindowsAndMessaging::{IDCANCEL, IDOK, SetDlgItemTextW};
use windows::core::{PCWSTR, w};

fn routes() -> Vec<briareus_core::models::Route> {
    vec![route("GET", "/sessions/{sessionId}", "read")]
}

/// Saved responses in a directory of their own, as a connection has.
pub(crate) fn open_saved_responses(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("{tag}-{}-{:?}", std::process::id(), std::thread::current().id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    with_store(|s| s.cache = Some(Arc::new(DiskCache::new(dir.clone()))));
    dir
}
pub(crate) fn close_saved_responses(dir: &PathBuf) {
    if let Some(c) = with_store(|s| s.cache.take()) {
        c.remove_all();
    }
    let _ = std::fs::remove_dir_all(dir);
}

pub(crate) fn session(json: &str) -> Session {
    Session::parse(&Json::parse_str(json).unwrap()).unwrap()
}

fn open_conversation(f: &mut ScreenFixture) -> ScreenRef {
    let screen = conversation::new(&session(r#"{"id":"background-test","status":"running"}"#));
    match &f.pane {
        None => {
            f.mount(&screen);
        }
        Some(p) => screen.set_pane(Some(p)),
    }
    screen.with(|s, cx| s.visible(cx, true));
    assert!(with(&screen, |s| s.composer.is_some()));
    screen
}

pub(crate) fn with<R>(screen: &ScreenRef, g: impl FnOnce(&mut ConversationScreen) -> R) -> R {
    screen.with_as(|s: &mut ConversationScreen, _| g(s)).unwrap()
}

fn refresh(f: &ScreenFixture, screen: &ScreenRef, tasks: &str, status: &str, events: &str, question: bool) {
    f.state().read_response = Some(format!(
        r#"{{"session":{{"id":"background-test","status":"{status}","awaitingAnswer":{question},"backgroundTasks":{tasks}}},"events":{events}}}"#
    ));
    screen.with_as(|s: &mut ConversationScreen, cx| s.refresh(cx, false));
    f.pump(1);
    f.state().read_response = None;
}

fn working_item(doc: &Doc) -> Option<usize> {
    doc.items.iter().position(|i| i.id == 2)
}

fn check_working_tooltip(doc: &Doc, i: usize) {
    let tip = doc.items[i].tip.as_deref().unwrap_or("");
    assert!(!tip.is_empty());
    assert!(!tip.contains("Bash"));
    assert!(!tip.contains("watch CI"));
    assert!(!tip.contains('2'));
}

#[test]
fn conversation_polls_replace_background_work_with_unchanged_transcript_and_teardown() {
    let mut f = ScreenFixture::new(routes());
    let dir = open_saved_responses("bgw");
    let screen = open_conversation(&mut f);
    let bash = r#"[{"name":"Bash","summary":"watch CI"}]"#;
    refresh(&f, &screen, bash, "running", r#"[{"seq":1,"kind":"text","t":"2026-10-27T10:00:00Z","text":"Launching"}]"#, false);
    let doc = draw(&screen);
    check_working_tooltip(&doc, working_item(&doc).expect("working line"));
    refresh(&f, &screen, bash, "running", r#"[{"seq":2,"kind":"result"},{"seq":3,"kind":"info","text":"PR open"},{"seq":4,"kind":"stderr","text":"warning"}]"#, false);
    let doc = draw(&screen);
    let i = working_item(&doc).expect("working line");
    let tip = doc.items[i].tip.clone().unwrap_or_default();
    assert!(tip.contains("Bash") && tip.contains("watch CI"));
    let rc = doc.items[i].rc;
    let hit = doc.hit(rc.left + 1, rc.top + 1).expect("a hit");
    assert_eq!(hit, i);
    assert_eq!(doc.items[hit].action, ACTION_TIP);
    assert_eq!(with(&screen, |s| s.transcript.cursor), 4);
    // A session-only poll must update the displayed work without adding any transcript lines.
    refresh(&f, &screen, r#"[{"name":"Monitor"},{"name":"Explore"}]"#, "running", "[]", false);
    let doc = draw(&screen);
    let i = working_item(&doc).expect("working line");
    assert!(doc.items[i].tip.as_deref().unwrap_or("").contains('2'));
    assert_eq!(with(&screen, |s| (s.transcript.events.len(), s.transcript.cursor)), (4, 4));
    refresh(&f, &screen, "[]", "running", "[]", false);
    let doc = draw(&screen);
    check_working_tooltip(&doc, working_item(&doc).expect("working line"));
    refresh(&f, &screen, bash, "running", r#"[{"seq":5,"kind":"user","text":"Next"}]"#, false);
    let doc = draw(&screen);
    check_working_tooltip(&doc, working_item(&doc).expect("working line"));
    refresh(&f, &screen, bash, "running", r#"[{"seq":6,"kind":"ask","question":"Proceed?"}]"#, true);
    assert!(working_item(&draw(&screen)).is_none());
    refresh(&f, &screen, bash, "closed", "[]", false);
    assert!(working_item(&draw(&screen)).is_none());
    // Destruction and a different screen cannot retain the old snapshot or indicator.
    screen.destroy();
    let screen = open_conversation(&mut f);
    let doc = draw(&screen);
    check_working_tooltip(&doc, working_item(&doc).expect("working line"));
    // Restoring the saved transcript still uses the newly read session's task list.
    refresh(&f, &screen, "null", "idle", "[]", false);
    assert!(working_item(&draw(&screen)).is_none());
    assert_eq!(with(&screen, |s| s.transcript.cursor), 6);
    screen.destroy();
    close_saved_responses(&dir);
}

#[test]
fn deleted_review_stops_polling_without_claiming_verdict_and_keeps_pr_navigation() {
    for review in [false, true] {
        let mut f = ScreenFixture::new(routes());
        let dir = open_saved_responses("rmd");
        let activity = if review { "review" } else { "chat" };
        let screen = conversation::new(&session(&format!(r#"{{"id":"ephemeral","status":"running","activity":"{activity}","repo":"o/r","startedOnPr":12}}"#)));
        f.mount(&screen);
        {
            let mut st = f.state();
            st.read_status = 404;
            st.read_response = Some(r#"{"error":"Session not found"}"#.into());
        }
        screen.with_as(|s: &mut ConversationScreen, cx| s.refresh(cx, false));
        f.pump(1);
        let (loaded, loading, removed) = with(&screen, |s| (s.loaded, s.loading, s.removed));
        assert!(loaded);
        assert!(!loading);
        assert_eq!(removed, review);
        if review {
            with(&screen, |s| {
                assert!(s.error.is_none());
                assert!(!s.session().is_active());
                assert!(!s.poller.running);
                assert!(!s.can_message());
            });
            assert!(working_item(&draw(&screen)).is_none());
            screen.with_as(|s: &mut ConversationScreen, cx| {
                s.refresh(cx, true);
                assert!(!store::is_pending(&s.req_refresh));
                s.mutate(cx, "reopen", None);
                assert!(!store::is_pending(&s.req_mutate));
            });
            assert_eq!(f.reads(), 1);
            assert_eq!(f.writes(), 0);
            let info = header(&screen);
            assert_eq!(info.buttons.len(), 1);
            assert_eq!(info.buttons[0].action, ACT_MENU_ITEM + MENU_PULL);
            assert!(info.buttons[0].enabled);
        } else {
            with(&screen, |s| {
                assert!(s.error.is_some());
                assert!(s.session().is_active());
            });
        }
        screen.destroy();
        close_saved_responses(&dir);
    }
}

fn header(screen: &ScreenRef) -> HeaderInfo {
    let mut info = HeaderInfo::default();
    screen.with(|s, cx| s.header(cx, &mut info)).expect("the screen is not busy");
    info
}

#[test]
fn qa_loop_posts_the_opposite_state_and_refreshes_the_header() {
    let mut f = ScreenFixture::new(vec![
        route("GET", "/sessions/{sessionId}", "read"),
        route("POST", "/sessions/{sessionId}/qa-loop", "manage"),
    ]);
    f.set_permission("manage");
    let screen = conversation::new(&session(r#"{"id":"s1","status":"idle","qaLoop":null}"#));
    f.mount(&screen);
    let toggle = ACT_MENU_ITEM + MENU_QA_LOOP;
    let button = || header(&screen).buttons.into_iter().find(|b| b.action == toggle).expect("a QA loop control");
    assert!(button().label.ends_with("Off"));
    for (writes, on) in [(1, true), (2, false)] {
        assert!(button().enabled);
        let old_glyph = button().glyph;
        let qa_loop = if on { r#"{"running":false}"# } else { "null" };
        f.state().read_response = Some(format!(r#"{{"session":{{"id":"s1","status":"idle","qaLoop":{qa_loop}}}}}"#));
        action(&screen, toggle, 0);
        assert!(!button().enabled);
        f.pump(2);
        {
            let st = f.state();
            assert_eq!(st.writes, writes);
            assert_eq!(st.reads, writes);
            assert_eq!(st.method.as_deref(), Some("POST"));
            assert_eq!(st.url.as_deref(), Some("https://example.com/api/v1/sessions/s1/qa-loop"));
            assert_eq!(st.body, Json::parse_str(&format!(r#"{{"on":{on}}}"#)));
        }
        assert!(button().label.ends_with(if on { "On" } else { "Off" }));
        assert_ne!(button().glyph, old_glyph);
    }
    screen.destroy();
}

#[test]
fn link_pr_posts_references_and_shows_server_validation_errors() {
    let mut f = ScreenFixture::new(vec![
        route("GET", "/sessions/{sessionId}", "read"),
        route("POST", "/sessions/{sessionId}/link-pr", "manage"),
    ]);
    f.set_permission("manage");
    let screen = conversation::new(&session(r#"{"id":"s1","status":"idle","repo":"o/r"}"#));
    f.mount(&screen);
    let link = ACT_MENU_ITEM + MENU_LINK_PR;
    let offered = || header(&screen).buttons.iter().any(|b| b.action == link && b.enabled);
    assert!(offered());
    let answer = |button, input: PCWSTR| {
        modal_answer(&screen, link, 0, button, Some(Box::new(move || {
            // SAFETY: the hook runs on the text dialog's thread before the answer is handled.
            unsafe { SetDlgItemTextW(GetActiveWindow(), crate::dialogs::ids::IDC_TITLE, input) }.expect("the PR reference is entered");
        })));
    };
    for (button, input) in [(IDCANCEL.0, w!("#42")), (IDOK.0, w!("")), (IDOK.0, w!("   "))] {
        answer(button, input);
        assert!(offered());
        assert_eq!(f.writes(), 0);
    }
    f.state().read_response = Some(r#"{"session":{"id":"s1","status":"idle","repo":"o/r","prStatus":{"number":42}}}"#.into());
    let cases = [
        (w!(" 42 "), "42"),
        (w!("#42"), "#42"),
        (w!("https://github.com/o/r/pull/42"), "https://github.com/o/r/pull/42"),
    ];
    for (i, (input, pr)) in cases.into_iter().enumerate() {
        answer(IDOK.0, input);
        assert!(!offered());
        f.pump(2);
        assert_eq!(with(&screen, |s| s.session().pull_number()), 42);
        let st = f.state();
        assert_eq!(st.writes, i + 1);
        assert_eq!(st.reads, i + 1);
        assert_eq!(st.method.as_deref(), Some("POST"));
        assert_eq!(st.url.as_deref(), Some("https://example.com/api/v1/sessions/s1/link-pr"));
        assert_eq!(st.body, Json::parse_str(&format!(r#"{{"pr":"{pr}"}}"#)));
    }

    let error = "Enter a pull request number, #number, or GitHub pull request URL";
    {
        let mut st = f.state();
        st.write_status = 400;
        st.write_response = Some(format!(r#"{{"error":"{error}"}}"#));
    }
    answer(IDOK.0, w!("not a number"));
    f.pump(2);
    {
        let st = f.state();
        assert_eq!(st.writes, cases.len() + 1);
        assert_eq!(st.body, Json::parse_str(r#"{"pr":"not a number"}"#));
    }
    assert!(draw(&screen).items.iter().any(|i| i.text.as_deref().is_some_and(|text| text.contains(error))));
    screen.destroy();
}

#[test]
fn conversation_qa_and_link_pr_controls_require_their_route_and_manage_permission() {
    let qa_path = "/sessions/{sessionId}/qa-loop";
    let link_path = "/sessions/{sessionId}/link-pr";
    let mut f = ScreenFixture::new(vec![
        route("GET", "/sessions/{sessionId}/stats", "read"),
        route("GET", "/sessions/{sessionId}/browser", "read"),
        route("GET", "/sessions/{sessionId}/webhook", "admin"),
        route("GET", "/sessions/{sessionId}/mail-wake", "manage"),
        route("POST", "/sessions/{sessionId}/cancel", "manage"),
        route("POST", "/sessions/{sessionId}/close", "manage"),
        route("DELETE", "/sessions/{sessionId}", "manage"),
        route("POST", qa_path, "manage"),
        route("POST", link_path, "manage"),
        route("GET", TASK, "read"),
        route("GET", "/sessions/{id}/preview", "read"),
    ]);
    let screen = conversation::new(&session(r#"{"id":"s1","status":"running"}"#));
    f.mount(&screen);
    f.state().read_response = Some(r#"{"links":[{"url":"https://preview.example/page"}]}"#.into());
    screen.with_as(|s: &mut ConversationScreen, cx| s.read_preview(cx));
    f.pump(1);
    let shown = |menu| header(&screen).buttons.iter().any(|b| b.action == ACT_MENU_ITEM + menu);
    assert!(shown(MENU_QA_LOOP));
    assert!(shown(MENU_LINK_PR));
    assert_eq!(header(&screen).buttons.len(), HEADER_BUTTONS - 1, "there is still room to detach");
    assert!(!header(&screen).buttons.iter().any(|b| b.action == ACT_PREVIEW));
    assert!(!shown(MENU_SESSION_TOOLS));
    assert!(offered(&screen, ACT_TASK_HISTORY));

    with_store(|s| s.routes.retain(|r| r.path != qa_path));
    assert!(!shown(MENU_QA_LOOP));
    assert!(shown(MENU_LINK_PR));
    assert!(shown(MENU_SESSION_TOOLS));
    assert_eq!(header(&screen).buttons.len(), HEADER_BUTTONS - 1);
    assert!(!header(&screen).buttons.iter().any(|b| b.action == ACT_PREVIEW));

    with_store(|s| s.routes.retain(|r| r.path != link_path));
    assert!(shown(MENU_SESSION_TOOLS));
    let info = header(&screen);
    let preview = info.buttons.last().expect("Preview follows the other controls");
    assert_eq!(preview.action, ACT_PREVIEW);
    assert_eq!(preview.tip.as_deref(), Some("https://preview.example/page"));
    assert!(info.buttons.len() < HEADER_BUTTONS);
    with_store(|s| s.routes.push(route("POST", qa_path, "manage")));
    assert!(shown(MENU_QA_LOOP));
    assert!(!shown(MENU_LINK_PR));

    // Check the permission gate independently of the catalog's access labels.
    with_store(|s| s.routes = vec![route("POST", qa_path, "read"), route("POST", link_path, "read")]);
    f.set_permission("read");
    assert!(!shown(MENU_QA_LOOP));
    assert!(!shown(MENU_LINK_PR));
    screen.destroy();
}

const ALARMS: &str = "/sessions/{id}/alarms";
const ALARM: &str = "/sessions/{id}/alarms/{alarmId}";
const RECOVERY: &str = "/sessions/{id}/recovery";
const BTW: &str = "/sessions/{id}/btw";
const FILES: &str = "/sessions/{id}/files";
const TASK: &str = "/tasks/{id}";
const ALARM_LIST: &str = r#"{"alarms":[{"id":"a/1","prompt":"Check the build","enabled":true,
    "schedule":{"type":"daily","time":"09:30","timeZone":"America/Caracas"}}]}"#;
const RECOVERY_REPORT: &str = r#"{"status":"interrupted","expectedBranch":"work","branch":"work","head":"abc",
    "changes":" M source.rs","reason":"Workspace is available","canResume":true,"fingerprint":"f1"}"#;

fn tool_screen(f: &mut ScreenFixture) -> ScreenRef {
    let screen = conversation::new(&session(r#"{"id":"s/1","status":"interrupted","provider":"Claude"}"#));
    f.mount(&screen);
    screen
}

fn offered(screen: &ScreenRef, act: i32) -> bool {
    draw(screen).items.iter().any(|item| item.action == act)
}

fn text_count(screen: &ScreenRef, query: &str) -> usize {
    draw(screen).items.iter().filter(|item| item.text.as_deref().is_some_and(|text| text.contains(query))).count()
}

fn enter_tool_text(screen: &ScreenRef, act: i32, text: PCWSTR) {
    modal_answer(screen, act, 0, IDOK.0, Some(Box::new(move || {
        // SAFETY: the hook runs on the native dialog's thread.
        unsafe { SetDlgItemTextW(GetActiveWindow(), crate::dialogs::ids::IDC_TITLE, text) }.unwrap();
    })));
}

fn enter_alarm(screen: &ScreenRef, act: i32, time: PCWSTR, prompt: PCWSTR) {
    modal_answer(screen, act, 0, IDOK.0, Some(Box::new(move || {
        // SAFETY: the hook runs on the alarm dialog's thread.
        unsafe {
            let dialog = GetActiveWindow();
            SetDlgItemTextW(dialog, crate::dialogs::ids::IDC_EDIT_TITLE, time).unwrap();
            SetDlgItemTextW(dialog, crate::dialogs::ids::IDC_EDIT_BODY, prompt).unwrap();
        }
    })));
}

#[test]
fn session_tools_controls_require_the_catalog_and_their_own_permissions() {
    let controls = [
        (ACT_BTW, "POST", BTW, "manage"),
        (ACT_ALARMS, "GET", ALARMS, "read"),
        (ACT_RECOVERY, "GET", RECOVERY, "admin"),
        (ACT_PUBLISH_FILE, "POST", FILES, "manage"),
        (ACT_TASK_HISTORY, "GET", TASK, "read"),
    ];
    let mut f = ScreenFixture::new(Vec::new());
    let screen = tool_screen(&mut f);
    assert!(!header(&screen).buttons.iter().any(|button| button.action == ACT_MENU_ITEM + MENU_SESSION_TOOLS));
    for (act, method, path, permission) in controls {
        assert!(!offered(&screen, act));
        with_store(|s| s.routes = vec![route(method, path, "read")]);
        for token in ["read", "manage", "admin"] {
            f.set_permission(token);
            let allowed = permission == "read" || token == "admin" || (permission == "manage" && token == "manage");
            assert_eq!(offered(&screen, act), allowed, "{method} {path} with {token}");
        }
        with_store(|s| s.routes.clear());
    }

    with_store(|s| s.routes = vec![route("POST", BTW, "manage"), route("GET", TASK, "read")]);
    let closed = conversation::new(&session(r#"{"id":"s2","status":"closed"}"#));
    assert!(!offered(&closed, ACT_BTW));
    assert!(offered(&closed, ACT_TASK_HISTORY));
    let without_id = conversation::new(&session(r#"{"id":"","status":"idle"}"#));
    assert!(!offered(&without_id, ACT_TASK_HISTORY));
    without_id.destroy();
    closed.destroy();

    with_store(|s| s.routes = vec![route("GET", ALARMS, "read")]);
    f.state().read_response = Some(ALARM_LIST.into());
    action(&screen, ACT_ALARMS, 0);
    f.pump(1);
    for (method, path, acts) in [
        ("POST", ALARMS, &[ACT_ALARM_ONCE, ACT_ALARM_DAILY][..]),
        ("DELETE", ALARM, &[ACT_CANCEL_ALARM][..]),
    ] {
        assert!(acts.iter().all(|act| !offered(&screen, *act)));
        with_store(|s| s.routes.push(route(method, path, "read")));
        f.set_permission("read");
        assert!(acts.iter().all(|act| !offered(&screen, *act)));
        f.set_permission("manage");
        assert!(acts.iter().all(|act| offered(&screen, *act)));
        with_store(|s| { s.routes.pop(); });
    }
    f.set_permission("admin");
    with_store(|s| s.routes = vec![route("GET", RECOVERY, "read")]);
    f.state().read_response = Some(RECOVERY_REPORT.into());
    action(&screen, ACT_RECOVERY, 0);
    f.pump(1);
    assert!(!offered(&screen, ACT_RESUME));
    with_store(|s| s.routes.push(route("POST", RECOVERY, "read")));
    assert!(offered(&screen, ACT_RESUME));
    f.set_permission("manage");
    assert!(!offered(&screen, ACT_RESUME));
    assert_eq!(text_count(&screen, "Workspace is available"), 0);
    assert_eq!(f.writes(), 0);
    screen.destroy();
}

#[test]
fn session_tools_btw_posts_a_side_question_and_reconciles_the_inline_answer() {
    let mut f = ScreenFixture::new(vec![route("POST", BTW, "manage"), route("GET", "/sessions/{id}", "read")]);
    f.set_permission("manage");
    let screen = tool_screen(&mut f);
    modal_answer(&screen, ACT_BTW, 0, IDCANCEL.0, None);
    enter_tool_text(&screen, ACT_BTW, w!("   "));
    assert_eq!(f.writes(), 0);

    f.state().write_response = Some(r#"{"id":"q1","text":"The build passed","isError":false}"#.into());
    enter_tool_text(&screen, ACT_BTW, w!("  Did the build pass?  "));
    f.pump(1);
    assert_eq!(f.state().url.as_deref(), Some("https://example.com/api/v1/sessions/s%2F1/btw"));
    assert_eq!(f.state().body, Json::parse_str(r#"{"text":"Did the build pass?"}"#));
    assert_eq!(text_count(&screen, "The build passed"), 1);
    f.state().read_response = Some(r#"{"events":[{"seq":1,"kind":"btw_answer","id":"q1","text":"The build passed"}]}"#.into());
    screen.with_as(|s: &mut ConversationScreen, cx| s.refresh(cx, false));
    f.pump(1);
    assert_eq!(text_count(&screen, "The build passed"), 1);

    f.state().write_response = Some(r#"{"id":"q2","text":"Side question timed out","isError":true}"#.into());
    enter_tool_text(&screen, ACT_BTW, w!("One more question"));
    f.pump(1);
    assert_eq!(text_count(&screen, "Side question timed out"), 1);
    assert_eq!(text_count(&screen, "/btw failed"), 1);
    {
        let mut st = f.state();
        st.write_status = 400;
        st.write_response = Some(r#"{"error":"Side questions need a Claude session"}"#.into());
    }
    enter_tool_text(&screen, ACT_BTW, w!("Try again"));
    f.pump(1);
    assert_eq!(text_count(&screen, "Side questions need a Claude session"), 1);
    screen.destroy();
}

#[test]
fn session_tools_schedule_and_cancel_alarms_after_confirmation() {
    let mut f = ScreenFixture::new(vec![route("GET", ALARMS, "read"), route("POST", ALARMS, "manage"), route("DELETE", ALARM, "manage")]);
    f.set_permission("manage");
    let screen = tool_screen(&mut f);
    f.state().read_response = Some(ALARM_LIST.into());
    action(&screen, ACT_ALARMS, 0);
    f.pump(1);
    assert_eq!(text_count(&screen, "America/Caracas"), 1);
    modal_answer(&screen, ACT_ALARM_ONCE, 0, IDCANCEL.0, None);
    enter_alarm(&screen, ACT_ALARM_DAILY, w!("09:30"), w!("Check the build"));
    assert_eq!(text_count(&screen, "IANA timezone"), 1);
    assert_eq!(f.writes(), 0);

    for prompt in [w!(""), w!("   ")] {
        enter_alarm(&screen, ACT_ALARM_DAILY, w!("09:30 America/Caracas"), prompt);
        assert_eq!(text_count(&screen, "Enter an instruction for the alarm"), 1);
        assert_eq!(f.writes(), 0);
    }

    for (act, input, schedule) in [
        (ACT_ALARM_ONCE, w!("2027-03-15T09:30:00-04:00"), r#"{"type":"once","at":"2027-03-15T09:30:00-04:00"}"#),
        (ACT_ALARM_DAILY, w!("14:20 America/Los_Angeles"), r#"{"type":"daily","time":"14:20","timeZone":"America/Los_Angeles"}"#),
    ] {
        f.state().write_response = Some(format!(r#"{{"alarm":{{"id":"{act}","prompt":"New alarm","enabled":true,"schedule":{schedule}}}}}"#));
        enter_alarm(&screen, act, input, w!("  Check the build  "));
        f.pump(1);
        assert_eq!(text_count(&screen, "Enter an instruction for the alarm"), 0);
        let st = f.state();
        assert_eq!(st.method.as_deref(), Some("POST"));
        assert_eq!(st.url.as_deref(), Some("https://example.com/api/v1/sessions/s%2F1/alarms"));
        assert_eq!(st.body, Json::parse_str(&format!(r#"{{"prompt":"Check the build","schedule":{schedule}}}"#)));
    }
    assert_eq!(text_count(&screen, "New alarm"), 2);
    modal_answer(&screen, ACT_CANCEL_ALARM, 0, IDCANCEL.0, None);
    assert_eq!(f.writes(), 2);
    assert_eq!(text_count(&screen, "America/Caracas"), 1);
    {
        let mut st = f.state();
        st.write_status = 404;
        st.write_response = Some(r#"{"error":"Alarm not found"}"#.into());
    }
    modal_answer(&screen, ACT_CANCEL_ALARM, 0, IDOK.0, None);
    f.pump(1);
    assert_eq!(text_count(&screen, "Alarm not found"), 1);
    assert_eq!(text_count(&screen, "America/Caracas"), 1);
    {
        let mut st = f.state();
        st.write_status = 200;
        st.write_response = Some(r#"{"ok":true}"#.into());
    }
    modal_answer(&screen, ACT_CANCEL_ALARM, 0, IDOK.0, None);
    f.pump(1);
    assert_eq!(f.state().method.as_deref(), Some("DELETE"));
    assert_eq!(f.state().url.as_deref(), Some("https://example.com/api/v1/sessions/s%2F1/alarms/a%2F1"));
    assert_eq!(text_count(&screen, "America/Caracas"), 0);
    assert_eq!(text_count(&screen, "New alarm"), 2);
    screen.destroy();
}

#[test]
fn session_tools_resume_the_inspected_workspace_after_confirmation() {
    let mut f = ScreenFixture::new(vec![route("GET", RECOVERY, "admin"), route("POST", RECOVERY, "admin")]);
    let screen = tool_screen(&mut f);
    f.state().read_response = Some(r#"{"status":"interrupted","reason":"Workspace missing","canResume":false,"fingerprint":"old"}"#.into());
    action(&screen, ACT_RECOVERY, 0);
    f.pump(1);
    assert_eq!(text_count(&screen, "Workspace missing"), 1);
    assert!(!offered(&screen, ACT_RESUME));
    action(&screen, ACT_RESUME, 0);
    assert_eq!(f.writes(), 0);

    f.state().read_response = Some(RECOVERY_REPORT.into());
    action(&screen, ACT_RECOVERY, 0);
    f.pump(1);
    assert_eq!(text_count(&screen, "M source.rs"), 1);
    modal_answer(&screen, ACT_RESUME, 0, IDCANCEL.0, None);
    assert_eq!(f.writes(), 0);
    {
        let mut st = f.state();
        st.write_status = 409;
        st.write_response = Some(r#"{"error":"Workspace changed"}"#.into());
    }
    modal_answer(&screen, ACT_RESUME, 0, IDOK.0, None);
    f.pump(1);
    assert_eq!(text_count(&screen, "Workspace changed"), 1);
    assert_eq!(with(&screen, |s| s.session().status().to_string()), "interrupted");
    {
        let mut st = f.state();
        st.write_status = 200;
        st.write_response = Some(r#"{"session":{"id":"s/1","status":"running"}}"#.into());
    }
    modal_answer(&screen, ACT_RESUME, 0, IDOK.0, None);
    f.pump(1);
    assert_eq!(f.state().url.as_deref(), Some("https://example.com/api/v1/sessions/s%2F1/recovery"));
    assert_eq!(f.state().body, Json::parse_str(r#"{"fingerprint":"f1"}"#));
    assert_eq!(with(&screen, |s| s.session().status().to_string()), "running");
    assert!(!offered(&screen, ACT_RESUME));
    screen.destroy();
}

#[test]
fn session_tools_publish_the_picked_file_and_show_its_download_link() {
    use crate::attach_list::set_picker_hook;
    use std::os::windows::ffi::OsStrExt;
    use std::rc::Rc;

    let mut f = ScreenFixture::new(vec![route("POST", FILES, "manage")]);
    f.set_permission("manage");
    let screen = tool_screen(&mut f);
    set_picker_hook(Some(Rc::new(|| None)));
    action(&screen, ACT_PUBLISH_FILE, 0);
    assert_eq!(f.writes(), 0);

    let dir = std::env::temp_dir().join(format!("publish-{}-{:?}", std::process::id(), std::thread::current().id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("report #1.bin");
    std::fs::write(&path, b"\x00\xff\n").unwrap();
    let buffer: Vec<u16> = path.as_os_str().encode_wide().chain([0, 0]).collect();
    set_picker_hook(Some(Rc::new(move || Some(buffer.clone()))));
    let raw = Arc::new(Mutex::new(Vec::new()));
    let sent = raw.clone();
    f.wrap_transport(move |transport, request| {
        *sent.lock().unwrap() = request.body.to_vec();
        transport.round_trip(request)
    });
    f.state().write_response = Some(r#"{"name":"report #1.bin","size":3,"url":"https://files.example/report"}"#.into());
    action(&screen, ACT_PUBLISH_FILE, 0);
    f.pump(1);
    assert_eq!(*raw.lock().unwrap(), b"\x00\xff\n");
    assert_eq!(f.state().url.as_deref(), Some("https://example.com/api/v1/sessions/s%2F1/files?name=report%20%231.bin"));
    assert_eq!(text_count(&screen, "https://files.example/report"), 1);
    assert!(offered(&screen, ACT_OPEN_PUBLISHED_FILE));

    {
        let mut st = f.state();
        st.write_status = 503;
        st.write_response = Some(r#"{"error":"Upload capacity is busy"}"#.into());
    }
    action(&screen, ACT_PUBLISH_FILE, 0);
    f.pump(1);
    assert_eq!(text_count(&screen, "Upload capacity is busy"), 1);
    std::fs::remove_dir_all(&dir).unwrap();
    action(&screen, ACT_PUBLISH_FILE, 0);
    set_picker_hook(None);
    f.pump(1);
    assert_eq!(f.writes(), 2);
    assert_eq!(text_count(&screen, "Could not read report #1.bin"), 1);
    assert!(!store::offline());
    screen.destroy();
}

#[test]
fn session_tools_show_task_cost_history_to_read_only_tokens() {
    let mut f = ScreenFixture::new(vec![route("GET", TASK, "read")]);
    f.set_permission("read");
    let target = Arc::new(Mutex::new(String::new()));
    let seen = target.clone();
    f.wrap_transport(move |transport, request| {
        *seen.lock().unwrap() = request.url.to_string();
        transport.round_trip(request)
    });
    let screen = tool_screen(&mut f);
    f.state().read_response = Some(r#"{"sessions":[{"id":"s/1","title":"Original work","status":"closed"},
        {"id":"s2","title":"Verification","status":"idle"}],"usage":{"costUsd":2.25}}"#.into());
    action(&screen, ACT_TASK_HISTORY, 0);
    f.pump(1);
    assert_eq!(*target.lock().unwrap(), "https://example.com/api/v1/tasks/s%2F1");
    for content in ["Original work", "Verification", "$2.25"] {
        assert_eq!(text_count(&screen, content), 1);
    }
    {
        let mut st = f.state();
        st.read_status = 404;
        st.read_response = Some(r#"{"error":"Task not found"}"#.into());
    }
    action(&screen, ACT_TASK_HISTORY, 0);
    f.pump(1);
    assert_eq!(text_count(&screen, "Task not found"), 1);
    assert_eq!(f.writes(), 0);
    screen.destroy();
}

#[test]
fn the_preview_header_uses_the_record_for_a_read_token() {
    for offered in [false, true] {
        let mut routes = routes();
        if offered {
            routes.push(route("GET", "/sessions/{id}/preview", "read"));
        }
        let mut f = ScreenFixture::new(routes);
        f.set_permission("read");
        let seen = Arc::new(Mutex::new(Vec::new()));
        let calls = seen.clone();
        f.wrap_transport(move |fixture, req| {
            calls.lock().unwrap().push((req.method.to_string(), req.url.to_string()));
            fixture.round_trip(req)
        });
        f.state().read_response = Some(r#"{"links":[{"url":"https://preview.example/page"}]}"#.into());
        let s = conversation::new(&session(r#"{"id":"s1","status":"idle"}"#));
        f.mount(&s);
        let subtitle = header(&s).subtitle;
        s.with(|s, cx| s.visible(cx, true));
        if offered {
            f.pump(1);
            assert_eq!(*seen.lock().unwrap(), [("GET".into(), "https://example.com/api/v1/sessions/s1/preview".into())]);
            let button = header(&s).buttons.into_iter().find(|it| it.action == ACT_PREVIEW).unwrap();
            assert!(button.enabled);
            assert_eq!(button.tip.as_deref(), Some("https://preview.example/page"));

            f.state().read_response = Some(r#"{"links":[]}"#.into());
            s.with_as(|s: &mut ConversationScreen, cx| s.read_preview(cx));
            f.pump(1);
            assert_eq!(header(&s).subtitle, subtitle);
            assert!(!header(&s).buttons.iter().any(|it| it.action == ACT_PREVIEW));

            for status in [404, 500] {
                {
                    let mut state = f.state();
                    state.read_status = status;
                    state.read_response = Some(r#"{"error":"Preview session missing"}"#.into());
                }
                s.with_as(|s: &mut ConversationScreen, cx| s.read_preview(cx));
                f.pump(1);
                assert_eq!(header(&s).subtitle, subtitle);
                assert!(!header(&s).buttons.iter().any(|it| it.action == ACT_PREVIEW));
            }
        } else {
            assert!(!header(&s).buttons.iter().any(|it| it.action == ACT_PREVIEW));
            assert!(seen.lock().unwrap().is_empty());
        }
        s.destroy();
    }
}

#[test]
fn uncertain_message_keeps_the_draft_until_an_explicit_refresh_succeeds() {
    let mut available = routes();
    available.push(route("POST", "/sessions/{sessionId}/messages", "manage"));
    let mut f = ScreenFixture::new(available);
    let screen = open_conversation(&mut f);
    let send = || screen.with_as(|s: &mut ConversationScreen, cx| s.send_message(cx)).unwrap();
    let draft = || with(&screen, |s| s.composer_text());
    let response = r#"{"session":{"id":"background-test","status":"idle"},"events":[]}"#;
    screen.with_as(|s: &mut ConversationScreen, cx| s.set_composer_text(cx, "Keep this reply"));
    f.state().fail_write = true;
    send();
    f.pump(1);
    assert_eq!(draft(), "Keep this reply");

    f.state().read_response = Some(response.into());
    screen.with_as(|s: &mut ConversationScreen, cx| s.refresh(cx, false));
    f.pump(1);
    send();
    assert!(!with(&screen, |s| s.busy));

    f.state().read_status = 503;
    action(&screen, ACT_REFRESH_OUTCOME, 0);
    send();
    assert!(!with(&screen, |s| s.busy));
    f.pump(1);
    send();
    assert!(!with(&screen, |s| s.busy));

    f.state().read_status = 200;
    f.state().read_response = Some(r#"{"session":{"id":"background-test","status":"idle"}}"#.into());
    action(&screen, ACT_REFRESH_OUTCOME, 0);
    f.pump(1);
    send();
    assert!(!with(&screen, |s| s.busy));

    f.state().read_response = Some(response.into());
    action(&screen, ACT_REFRESH_OUTCOME, 0);
    f.pump(1);
    assert_eq!(draft(), "Keep this reply");
    assert_eq!(f.writes(), 1);
    {
        let mut state = f.state();
        state.fail_write = false;
        state.write_response = Some(r#"{"session":{"id":"background-test","status":"idle"}}"#.into());
    }
    send();
    f.pump(2);
    assert_eq!(f.writes(), 2);
    assert!(draft().is_empty());
    screen.destroy();
}
