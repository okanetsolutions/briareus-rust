//! Port of tests/app_conversation_tests.c: the working line follows the polled session, and a removed review stops
//! polling while keeping its pull request.

use super::attach_tests::route;
use crate::doc::{ACTION_TIP, Doc};
use crate::screens::conversation::{self, ACT_MENU_ITEM, ACT_PREVIEW, ACT_REFRESH_OUTCOME, ConversationScreen, MENU_LINK_PR, MENU_PULL, MENU_QA_LOOP};
use crate::screens::{HEADER_BUTTONS, HeaderInfo, ScreenRef};
use crate::store::{self, with_store};
use crate::testing::{ScreenFixture, action, draw, modal_answer};
use briareus_core::cache::DiskCache;
use briareus_core::json::Json;
use briareus_core::models::Session;
use std::path::PathBuf;
use std::sync::Arc;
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

    with_store(|s| s.routes.retain(|r| r.path != qa_path));
    assert!(!shown(MENU_QA_LOOP));
    assert!(shown(MENU_LINK_PR));
    let info = header(&screen);
    let preview = info.buttons.last().expect("Preview follows the other controls");
    assert_eq!(preview.action, ACT_PREVIEW);
    assert_eq!(preview.tip.as_deref(), Some("https://preview.example/page"));
    assert!(info.buttons.len() < HEADER_BUTTONS);
    with_store(|s| {
        s.routes.retain(|r| r.path != link_path);
        s.routes.push(route("POST", qa_path, "manage"));
    });
    assert!(shown(MENU_QA_LOOP));
    assert!(!shown(MENU_LINK_PR));

    // Check the permission gate independently of the catalog's access labels.
    with_store(|s| s.routes = vec![route("POST", qa_path, "read"), route("POST", link_path, "read")]);
    f.set_permission("read");
    assert!(!shown(MENU_QA_LOOP));
    assert!(!shown(MENU_LINK_PR));
    screen.destroy();
}

#[test]
fn the_preview_header_uses_the_record_for_a_read_token() {
    use std::sync::Mutex;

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
