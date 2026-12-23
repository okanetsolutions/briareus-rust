//! Port of tests/app_saved_prompt_tests.c and the new-session case of
//! tests/app_attach_initial_tests.c: the saved-prompt library stays bound to its composer, project, connection and
//! permission, and never sends.
//!
//! The six "feedback ..." cases drive the errand input dialog's library and microphone (`dialogs::dialog_action_input`)
//! from inside its modal loop.

use super::attach_tests::{deliver, route};
use super::conversation_tests::{close_saved_responses, open_saved_responses};
use crate::doc::Doc;
use crate::pane::pane_window_visibility;
use crate::dialogs::ids::{IDC_INPUT, IDC_PROMPT_LIBRARY, IDC_START};
use crate::dialogs::{InputOwner, InputState};
use crate::saved_prompts::{PICK_RETRY, PICK_ROW, PICK_SAVE, PromptOwner, PromptPicker};
use crate::screens::conversation::{self, ConversationScreen, selection, select};
use crate::screens::new_session::{self, NewSessionScreen};
use crate::screens::{Cx, Screen, ScreenRef};
use crate::store::{self, with_store};
use crate::testing::{ScreenFixture, modal_answer};
use crate::voice::VoiceState;
use briareus_core::api::{TransportRequest, TransportResponse};
use briareus_core::board::{ActionInput, BoardAction};
use briareus_core::json::Json;
use briareus_core::models::{Project, Route};
use briareus_core::saved_prompt::{saved_prompt_create, saved_prompt_find};
use std::cell::RefCell;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use windows::Win32::Foundation::{HWND, LPARAM, POINT};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled;
use windows::Win32::UI::WindowsAndMessaging::{
    EN_CHANGE, EnumThreadWindows, GetDlgItem, IsWindowVisible, SW_HIDE, SW_SHOW, SetDlgItemTextW, ShowWindow, WM_COMMAND,
};
use windows::core::{BOOL, w};

const LIBRARY: &str = r#"{"prompts":[{"id":41,"title":"Scoped","body":"saved\nbody","repo":"o/r","sortOrder":1},{"id":42,"title":"Shared","body":"global","repo":null,"sortOrder":2}]}"#;
const IDOK: i32 = 1;
const IDCANCEL: i32 = 2;

fn routes() -> Vec<Route> {
    vec![
        route("GET", "/sessions/{sessionId}", "read"),
        route("GET", "/prompts", "read"),
        route("POST", "/prompts", "admin"),
        route("PUT", "/prompts/{id}", "admin"),
        route("DELETE", "/prompts/{id}", "admin"),
        route("POST", "/sessions/{sessionId}/message", "manage"),
    ]
}

fn init() -> ScreenFixture {
    let f = ScreenFixture::new(routes());
    f.state().read_response = Some(LIBRARY.into());
    f
}

/// C `visible`: navigation and the window both.
fn visible(s: &ScreenRef, shown: bool) {
    s.with(|s, cx| {
        s.visible(cx, shown);
        s.window_visible(cx, shown);
    });
}

fn open_composer(f: &mut ScreenFixture, repo: Option<&str>) -> ScreenRef {
    let mut raw = Json::object();
    raw.set_str("id", Some("s1"));
    raw.set_str("repo", repo);
    raw.set_str("status", Some("idle"));
    let screen = conversation::new(&briareus_core::models::Session::parse(&raw).unwrap());
    match &f.pane {
        None => {
            f.mount(&screen);
        }
        Some(p) => screen.set_pane(Some(p)),
    }
    visible(&screen, true);
    screen
}

fn conv<R>(screen: &ScreenRef, g: impl FnOnce(&mut ConversationScreen, &Cx, PromptPicker) -> R) -> R {
    screen.with_as(|s: &mut ConversationScreen, cx| {
        let p = s.prompts();
        g(s, cx, p)
    })
    .expect("the conversation is not busy")
}

#[track_caller]
fn load(f: &ScreenFixture, screen: &ScreenRef) {
    conv(screen, |s, _, p| p.read(s));
    f.pump(1);
    assert!(conv(screen, |_, _, p| p.loaded()));
}

fn clear(f: ScreenFixture) {
    with_store(|s| s.prompt_state = Json::Null);
    drop(f);
}

fn expire(screen: &ScreenRef) {
    conv(screen, |_, _, p| p.set_until(0.0));
}

fn text(screen: &ScreenRef) -> String {
    conv(screen, |s, _, _| s.composer_text())
}

/// A screen whose one action runs `f`, for driving a modal from (C's driver screens).
struct Driver(RefCell<Option<Box<dyn FnOnce()>>>);
impl Screen for Driver {
    fn layout(&mut self, _cx: &Cx, _doc: &mut Doc) {}
    fn action(&mut self, _cx: &Cx, _action: i32, _arg: isize, _pt: POINT) {
        if let Some(f) = self.0.borrow_mut().take() {
            f();
        }
    }
}

fn run_modal(f: impl FnOnce() + 'static, answer: i32, during: Option<Box<dyn FnOnce()>>) {
    let driver = ScreenRef::new(None, Driver(RefCell::new(Some(Box::new(f)))));
    modal_answer(&driver, 1, 0, answer, during);
}

unsafe extern "system" fn fill_dialog(hwnd: HWND, _: LPARAM) -> BOOL {
    // SAFETY: a window of this thread; the strings are static.
    unsafe {
        if GetDlgItem(Some(hwnd), crate::dialogs::ids::IDC_EDIT_TITLE).is_err() {
            return BOOL(1);
        }
        let _ = SetDlgItemTextW(hwnd, crate::dialogs::ids::IDC_EDIT_TITLE, w!("Changed"));
        let _ = SetDlgItemTextW(hwnd, crate::dialogs::ids::IDC_EDIT_BODY, w!("edited\r\nbody"));
    }
    BOOL(0)
}
fn fill() -> Option<Box<dyn FnOnce()>> {
    Some(Box::new(|| {
        // SAFETY: enumerates this thread's windows with a callback that touches only them.
        unsafe {
            let _ = EnumThreadWindows(GetCurrentThreadId(), Some(fill_dialog), LPARAM(0));
        }
    }))
}

#[test]
fn composer_saved_prompt_insertion_stays_local_and_bound_to_current_owner_and_permission() {
    let mut f = init();
    with_store(|s| {
        s.device.permission = "read".into();
        s.device.repos = vec!["o/r".into()];
    });
    let s = open_composer(&mut f, Some("o/r"));
    conv(&s, |s, _, p| {
        assert!(p.offered(s));
        assert!(s.can_compose());
        assert!(!s.can_message());
    });
    load(&f, &s);
    assert_eq!(conv(&s, |_, _, p| p.rows().unwrap().count()), 2);
    conv(&s, |s, cx, p| {
        s.set_composer_text(cx, "left middle right");
        select(s.composer, 5, 11);
        assert_eq!(selection(s.composer), (5, 11));
        p.insert_row(s, p.rows().unwrap().at(0));
        assert_eq!(s.composer_text(), "left middle right\n\nsaved\nbody");
        let (first, last) = selection(s.composer);
        assert_eq!((first, last), (32, 32));
        assert_eq!(s.files.count(), 0);
        s.send_message(cx);
        s.set_composer_text(cx, " \t\n");
        p.insert_row(s, p.rows().unwrap().at(1));
        assert_eq!(s.composer_text(), "global");
    });
    assert_eq!(f.writes(), 0);
    f.state().read_response = Some(r#"{"prompts":[{"id":43,"title":"CRLF","body":"saved\r\nbody","repo":null}]}"#.into());
    load(&f, &s);
    conv(&s, |s, _, p| {
        p.insert_row(s, p.rows().unwrap().at(0));
        assert_eq!(s.composer_text(), "global\n\nsaved\nbody");
        assert_eq!(selection(s.composer), (21, 21));
    });
    assert_eq!(f.writes(), 0);
    f.state().read_response = Some(LIBRARY.into());
    load(&f, &s);
    let old = conv(&s, |s, cx, p| {
        s.set_composer_text(cx, "global");
        p.rows().unwrap().at(0).clone()
    });
    conv(&s, |s, _, p| {
        p.visible(false);
        p.insert_row(s, &old);
        assert_eq!(s.composer_text(), "global");
        p.visible(true);
    });
    load(&f, &s);
    conv(&s, |s, _, p| {
        s.initial.raw.set_str("repo", Some("o/other"));
        assert!(!p.offered(s));
        p.insert_row(s, &old);
        assert_eq!(s.composer_text(), "global");
        s.initial.raw.set_str("repo", Some("o/r"));
        s.initial.raw.set_str("id", Some("s2"));
        p.insert_row(s, &old);
        assert_eq!(s.composer_text(), "global");
        s.initial.raw.set_str("id", Some("s1"));
        with_store(|st| st.device.permission = "manage".into());
        assert!(!p.offered(s));
        with_store(|st| st.device.permission = "read".into());
        assert!(!p.writable(s, "create_prompt"));
        assert!(!p.writable(s, "update_prompt"));
        assert!(!p.writable(s, "delete_prompt"));
        let saved = with_store(|st| std::mem::take(&mut st.routes));
        assert!(!p.offered(s));
        with_store(|st| st.routes = saved);
        let client = with_store(|st| st.client.take());
        assert!(!p.offered(s));
        with_store(|st| st.client = client);
    });
    s.destroy();
    clear(f);
}

#[test]
fn saved_prompt_dialogs_cancel_preserve_scope_retain_failed_edits_and_survive_reentrant_retirement() {
    let mut f = init();
    let s = open_composer(&mut f, Some("o/r"));
    load(&f, &s);
    let row = conv(&s, |s, cx, p| {
        s.set_composer_text(cx, "authored");
        p.rows().unwrap().at(0).clone()
    });
    let edit = |s: &ScreenRef, row: &Json| {
        let (s, row) = (s.clone(), row.clone());
        move || conv(&s, |s, _, p| p.edit(s, &row))
    };
    let delete = |s: &ScreenRef, row: &Json| {
        let (s, row) = (s.clone(), row.clone());
        move || conv(&s, |s, _, p| p.delete(s, &row))
    };
    run_modal(edit(&s, &row), IDCANCEL, fill());
    assert_eq!(f.writes(), 0);
    assert_eq!(conv(&s, |_, _, p| saved_prompt_find(&p.rows().unwrap(), 41).unwrap().get("title").str().map(str::to_string)).as_deref(), Some("Scoped"));
    run_modal(delete(&s, &row), IDCANCEL, None);
    assert_eq!(f.writes(), 0);
    assert_eq!(conv(&s, |_, _, p| p.rows().unwrap().count()), 2);
    f.state().write_response = Some(r#"{"prompt":{"id":41,"title":"Changed","body":"edited\nbody","repo":"o/r"}}"#.into());
    run_modal(edit(&s, &row), IDOK, fill());
    f.pump(2);
    assert_eq!(f.writes(), 1);
    {
        let st = f.state();
        assert_eq!(st.method.as_deref(), Some("PUT"));
        assert_eq!(st.url.as_deref(), Some("https://example.com/api/v1/prompts/41"));
        let body = st.body.clone().unwrap();
        assert_eq!(body.count(), 2);
        assert_eq!(body.get("title").str(), Some("Changed"));
        assert_eq!(body.get("body").str(), Some("edited\nbody"));
        assert!(body.get("repo").is_null());
    }
    assert_eq!(text(&s), "authored");
    // A failed edit keeps both dialog values for explicit Resume, without touching the composer.
    {
        let mut st = f.state();
        st.write_status = 400;
        st.write_response = Some(r#"{"error":"fixture rejection"}"#.into());
    }
    run_modal(edit(&s, &row), IDOK, fill());
    f.pump(1);
    assert_eq!(f.writes(), 2);
    conv(&s, |s, _, p| {
        assert_eq!(p.edit_values(), (Some("Changed".into()), Some("edited\nbody".into())));
        assert!(p.notice().is_some());
        assert!(!p.writable(s, "update_prompt"));
    });
    expire(&s);
    load(&f, &s);
    // Auth changes inside a live dialog cannot apply its accepted values or send.
    run_modal(edit(&s, &row), IDOK, Some(Box::new(|| with_store(|st| st.device.permission = "manage".into()))));
    assert_eq!(f.writes(), 2);
    with_store(|st| st.device.permission = "admin".into());
    // The owner hidden inside the dialog (its picker hears of it) cannot send either.
    let p = conv(&s, |_, _, p| p);
    let hidden = p.clone();
    run_modal(edit(&s, &row), IDOK, Some(Box::new(move || hidden.visible(false))));
    assert_eq!(f.writes(), 2);
    p.visible(true);
    load(&f, &s);
    // Retiring the screen from the nested modal loop is safe; no write uses the retired owner.
    let gone = s.clone();
    run_modal(edit(&s, &row), IDOK, Some(Box::new(move || gone.destroy())));
    assert_eq!(f.writes(), 2);
    clear(f);
}

#[test]
fn saved_prompt_read_failures_cooldowns_and_uncertain_creation_survive_navigation() {
    let mut f = init();
    let s = open_composer(&mut f, Some("o/r"));
    f.state().read_status = 404;
    load(&f, &s);
    conv(&s, |s, _, p| {
        assert!(p.error().is_some());
        assert!(p.rows().is_none());
        p.read(s);
        assert!(!p.reading());
    });
    assert_eq!(f.reads(), 1);
    expire(&s);
    {
        let mut st = f.state();
        st.read_status = 200;
        st.read_response = Some("{}".into());
    }
    load(&f, &s);
    assert!(conv(&s, |_, _, p| p.error().is_some()));
    f.state().read_response = Some(r#"{"prompts":[]}"#.into());
    load(&f, &s);
    assert!(conv(&s, |_, _, p| p.error().is_none() && p.rows().unwrap().count() == 0));
    f.state().read_response = Some(LIBRARY.into());
    load(&f, &s);
    {
        let mut st = f.state();
        st.write_status = 429;
        st.write_retry = Some("120".into());
        st.write_response = Some(r#"{"error":"limited"}"#.into());
    }
    conv(&s, |s, _, p| p.write(s, "create_prompt", saved_prompt_create(Some("New"), Some("body"), Some("o/r"))));
    f.pump(1);
    // SAFETY: plain query.
    let now = unsafe { windows::Win32::System::SystemInformation::GetTickCount64() } as f64 / 1000.0;
    conv(&s, |s, _, p| {
        assert!(p.state().get("until").num_or(0.0) >= now + 119.0);
        assert!(!p.writable(s, "create_prompt"));
    });
    expire(&s);
    f.state().fail_write = true;
    conv(&s, |s, _, p| p.write(s, "create_prompt", saved_prompt_create(Some("New"), Some("body"), None)));
    f.pump(1);
    assert!(conv(&s, |_, _, p| p.state().get("uncertain").bool_is(true)));
    assert_eq!(f.writes(), 2);
    expire(&s);
    load(&f, &s);
    conv(&s, |s, _, p| {
        assert!(!p.writable(s, "create_prompt"));
        p.write(s, "create_prompt", saved_prompt_create(Some("New"), Some("body"), None));
    });
    assert_eq!(f.writes(), 2);
    s.destroy();
    let s = open_composer(&mut f, Some("o/r"));
    assert!(conv(&s, |s, _, p| !p.writable(s, "delete_prompt")));
    s.destroy();
    clear(f);
}

#[test]
fn saved_prompt_cancelled_old_read_cannot_resurrect_deletion_and_pending_writes_survive_teardown() {
    let mut f = init();
    let gets = Arc::new(AtomicUsize::new(0));
    let started = Arc::new(crate::testing::Event::new());
    let release = Arc::new(crate::testing::Event::new());
    {
        let (gets, started, release) = (gets.clone(), started.clone(), release.clone());
        f.wrap_transport(move |t, r: &TransportRequest<'_>| -> Result<TransportResponse, Option<String>> {
            if r.method == "GET" && gets.fetch_add(1, Ordering::SeqCst) == 0 {
                started.set();
                release.wait(10000);
                return Ok(TransportResponse { status: 200, content_type: Some("application/json".into()), retry_after: None, body: LIBRARY.as_bytes().to_vec() });
            }
            t.round_trip(r)
        });
    }
    let s = open_composer(&mut f, Some("o/r"));
    conv(&s, |s, _, p| p.read(s));
    assert!(started.wait(10000));
    {
        let mut st = f.state();
        st.write_response = Some(r#"{"ok":true}"#.into());
        st.read_response = Some(r#"{"prompts":[]}"#.into());
    }
    let mut args = Json::object();
    args.set_num("id", 41.0);
    conv(&s, |s, _, p| p.write(s, "delete_prompt", Some(args)));
    f.pump(2);
    assert_eq!(conv(&s, |_, _, p| p.rows().unwrap().count()), 0);
    assert_eq!(f.state().method.as_deref(), Some("DELETE"));
    release.set();
    f.pump(1);
    assert!(conv(&s, |_, _, p| p.rows().unwrap().count() == 0 && p.loaded()));
    // Successful creation emits chosen project/global scopes; success invalidates and refreshes exactly once.
    f.state().write_response = Some(r#"{"prompt":{"id":43,"title":"New","body":"body","repo":null}}"#.into());
    conv(&s, |s, _, p| p.write(s, "create_prompt", saved_prompt_create(Some("New"), Some("body"), None)));
    f.pump(2);
    {
        let st = f.state();
        assert_eq!(st.method.as_deref(), Some("POST"));
        assert!(st.body.as_ref().unwrap().get("repo").is_null());
    }
    conv(&s, |s, _, p| p.write(s, "create_prompt", saved_prompt_create(Some("New"), Some("body"), Some("o/r"))));
    f.pump(2);
    assert_eq!(f.state().body.as_ref().unwrap().get("repo").str(), Some("o/r"));
    f.state().block_write = true;
    f.entered().reset();
    f.resume().reset();
    conv(&s, |s, _, p| p.write(s, "create_prompt", saved_prompt_create(Some("Pending"), Some("body"), None)));
    assert!(f.entered().wait(10000));
    s.destroy();
    let s = open_composer(&mut f, Some("o/r"));
    assert!(conv(&s, |s, _, p| !p.writable(s, "create_prompt")));
    f.resume().set();
    f.pump(1);
    assert!(conv(&s, |s, _, p| p.writable(s, "create_prompt")));
    s.destroy();
    clear(f);
}

#[test]
fn hidden_successful_prompt_creation_cannot_reappear_as_resume_and_stale_auth_reads_are_ignored() {
    let mut f = init();
    let s = open_composer(&mut f, None);
    conv(&s, |s, cx, _| s.set_composer_text(cx, "authored"));
    // The initial read is in flight when Save opens; it is not the owner of this form.
    f.state().block_read = true;
    conv(&s, |s, _, p| p.read(s));
    assert!(f.entered().wait(10000));
    {
        let mut st = f.state();
        st.block_write = true;
        st.write_response = Some(r#"{"prompt":{"id":51,"title":"Changed","body":"edited\nbody","repo":null}}"#.into());
    }
    f.entered().reset();
    let owner = s.clone();
    run_modal(move || conv(&owner, |s, _, p| p.save(s)), IDOK, fill());
    assert!(f.entered().wait(10000));
    conv(&s, |_, _, p| {
        assert!(!p.reading());
        assert_eq!(p.editing(), 0);
    });
    visible(&s, false);
    f.resume().set();
    f.pump(2);
    conv(&s, |_, _, p| {
        assert_eq!(p.editing(), -1);
        assert!(p.edit_values().0.is_none());
    });
    assert_eq!(f.writes(), 1);
    assert_eq!(text(&s), "authored");
    visible(&s, true);
    f.state().block_read = false;
    load(&f, &s);
    assert_eq!(f.writes(), 1);
    // A new read's delayed completion cannot land on a changed auth snapshot.
    f.entered().reset();
    f.resume().reset();
    f.state().block_read = true;
    conv(&s, |s, _, p| p.read(s));
    assert!(f.entered().wait(10000));
    with_store(|st| st.device.permission = "manage".into());
    f.resume().set();
    f.pump(1);
    assert!(conv(&s, |_, _, p| !p.loaded() && p.rows().is_none()));
    with_store(|st| st.device.permission = "admin".into());
    s.destroy();
    clear(f);
}

#[test]
fn saved_prompt_save_survives_initial_read_completion_in_popup() {
    let mut f = Box::new(init());
    let s = open_composer(&mut f, None);
    f.state().write_response = Some(r#"{"prompt":{"id":51,"title":"Changed","body":"edited\nbody","repo":null}}"#.into());
    conv(&s, |s, cx, _| s.set_composer_text(cx, "authored"));
    let fixture: *const ScreenFixture = &*f;
    let owner = s.clone();
    run_modal(
        move || {
            let p = conv(&owner, |s, _, p| {
                p.read(s);
                p
            });
            p.set_modal(true);
            let (generation, visibility) = p.generations();
            // Model the read completion dispatched by the popup's nested message loop.
            // SAFETY: the fixture outlives the modal run, which ends before this test goes on.
            unsafe { &*fixture }.pump(1);
            assert!(p.loaded());
            conv(&owner, |s, _, p| p.choose(s, PICK_SAVE, None, generation, visibility, POINT::default()));
            p.set_modal(false);
        },
        IDOK,
        fill(),
    );
    f.pump(2);
    assert_eq!(f.writes(), 1);
    {
        let st = f.state();
        assert_eq!(st.method.as_deref(), Some("POST"));
        assert_eq!(st.body.as_ref().unwrap().get("title").str(), Some("Changed"));
        assert_eq!(st.body.as_ref().unwrap().get("body").str(), Some("edited\nbody"));
    }
    assert_eq!(text(&s), "authored");
    // A stale row selection and a hidden/revealed owner still invalidate menu actions.
    expire(&s);
    load(&f, &s);
    let (rows, (generation, visibility)) = conv(&s, |_, _, p| (p.rows().unwrap(), p.generations()));
    load(&f, &s);
    conv(&s, |s, _, p| {
        p.choose(s, PICK_ROW, Some(&rows), generation, visibility, POINT::default());
        assert_eq!(s.composer_text(), "authored");
        p.clear_edit();
        p.visible(false);
        p.visible(true);
        p.choose(s, PICK_SAVE, Some(&rows), generation, visibility, POINT::default());
        assert_eq!(p.editing(), -1);
    });
    s.destroy();
    clear(*f);
}

#[test]
fn temporary_conversation_visibility_preserves_reading_and_pending_work() {
    let mut f = init();
    let s = open_composer(&mut f, Some("o/r"));
    let dir = open_saved_responses("spv");
    let pane = f.pane.clone().unwrap();
    pane.set_root(Some(s.clone()));
    conv(&s, |s, cx, _| s.set_composer_text(cx, "unfinished draft"));
    pane.scroll_to_top();
    let reading_y = pane.scroll_y();
    conv(&s, |s, _, _| s.at_bottom = false);
    pane.stick_to_bottom(false);
    f.state().block_read = true;
    conv(&s, |s, cx, _| s.refresh(cx, false));
    assert!(f.entered().wait(10000));
    conv(&s, |s, _, _| {
        assert!(store::is_pending(&s.req_refresh));
        let v = s.voice.as_ref().expect("a voice note");
        v.record();
        assert_eq!(v.state(), VoiceState::Starting);
    });
    let parent = f.parent.unwrap();
    let check = |offered: bool| {
        conv(&s, |s, _, p| {
            assert_eq!(p.offered(s), offered);
            assert!(store::is_pending(&s.req_refresh));
            assert!(!s.at_bottom);
            assert!(s.poller.running);
            assert_eq!(s.voice.as_ref().unwrap().state(), VoiceState::Starting);
        });
        assert_eq!(pane.scroll_y(), reading_y);
    };
    for i in 0..2 {
        // Window transitions and hiding the pane must leave navigation state alone.
        if i == 0 { pane_window_visibility(parent, false) } else { pane.show(false) }
        check(false);
        if i == 0 { pane_window_visibility(parent, true) } else { pane.show(true) }
        check(true);
    }
    assert_eq!(text(&s), "unfinished draft");
    // Navigation still performs the original cleanup.
    visible(&s, false);
    conv(&s, |s, _, _| {
        assert!(!store::is_pending(&s.req_refresh));
        assert!(!s.poller.running);
        assert_eq!(s.voice.as_ref().unwrap().state(), VoiceState::Idle);
    });
    f.resume().set();
    f.pump(1);
    deliver(200);
    pane.set_root(None);
    close_saved_responses(&dir);
    clear(f);
}

// MARK: - app_attach_initial_tests.c

#[test]
fn new_session_inserts_saved_prompts_from_the_selected_project_without_sending() {
    let mut f = ScreenFixture::new(vec![route("GET", "/prompts", "read"), route("POST", "/prompts", "admin"), route("POST", "/sessions", "manage")]);
    with_store(|s| {
        s.device.permission = "manage".into();
        s.device.repos = vec!["o/first".into(), "o/next".into()];
    });
    f.state().read_response = Some(
        r#"{"prompts":[{"id":1,"title":"First","body":"saved\r\nbody","repo":"o/first","sortOrder":1},{"id":2,"title":"Shared","body":"shared","sortOrder":2}]}"#.into(),
    );
    let projects = [Project { repo: "o/first".into(), ..Default::default() }, Project { repo: "o/next".into(), ..Default::default() }];
    let screen = new_session::new(Some(&projects[0]), &projects);
    let pane = f.mount(&screen);
    pane.set_root(Some(screen.clone()));
    let footer = windows::Win32::Foundation::RECT { left: 0, top: 400, right: 900, bottom: 600 };
    let ns = |g: &mut dyn FnMut(&mut NewSessionScreen, &Cx)| screen.with_as(|s: &mut NewSessionScreen, cx| g(s, cx)).unwrap();
    ns(&mut |s, _| {
        s.footer_paint_at(None, &footer);
        assert!(s.prompts_rc.right > s.prompts_rc.left);
        let p = s.prompts.clone().unwrap();
        assert!(!p.writable(s, "create_prompt"));
        p.read(s);
    });
    f.pump(1);
    ns(&mut |s, cx| {
        let p = s.prompts.clone().unwrap();
        assert_eq!(p.rows().unwrap().count(), 2);
        s.set_composer_text(cx, "written text");
        select(s.composer, 0, -1);
        let row = saved_prompt_find(&p.rows().unwrap(), 1).unwrap().clone();
        p.insert_row(s, &row);
        assert_eq!(s.composer_text(), "written text\n\nsaved\nbody");
        assert!(!store::is_pending(&s.req_start));
    });
    // An in-flight read of the first project must not populate the next project's menu.
    f.state().block_read = true;
    ns(&mut |s, _| {
        let p = s.prompts.clone().unwrap();
        p.read(s);
    });
    assert!(f.entered().wait(10000));
    let fresh = new_session::new(Some(&projects[1]), &projects);
    fresh.with(|fresh, _| {
        screen.with(|s, cx| s.adopt(cx, fresh));
    });
    fresh.destroy();
    f.resume().set();
    f.pump(1);
    ns(&mut |s, _| {
        let p = s.prompts.clone().unwrap();
        assert!(!p.loaded());
        assert!(p.rows().is_none());
        assert_eq!(s.composer_text(), "written text\n\nsaved\nbody");
    });
    f.state().block_read = false;
    ns(&mut |s, _| {
        let p = s.prompts.clone().unwrap();
        p.read(s);
        assert_eq!(p.repo().as_deref(), Some("o/next"));
    });
    f.pump(1);
    ns(&mut |s, _| {
        let p = s.prompts.clone().unwrap();
        assert_eq!(p.rows().unwrap().count(), 1);
        let row = saved_prompt_find(&p.rows().unwrap(), 2).unwrap().clone();
        p.insert_row(s, &row);
        assert_eq!(s.composer_text(), "written text\n\nsaved\nbody\n\nshared");
    });
    with_store(|s| s.routes.clear());
    ns(&mut |s, _| {
        s.footer_paint_at(None, &footer);
        assert!(s.prompts_rc.right <= s.prompts_rc.left);
    });
    assert_eq!(f.writes(), 0);
    pane.set_root(None);
    with_store(|s| s.prompt_state = Json::Null);
}

// MARK: - The errand input dialog's library ("feedback")

/// C `feedback_source_vt`: the screen that asks, empty.
struct Source;
impl Screen for Source {
    fn layout(&mut self, _cx: &Cx, _doc: &mut Doc) {}
}

/// What `dialog_action_input` answered (C `feedback_ok`, `feedback_result`): `None` until it returned.
type Answered = std::rc::Rc<RefCell<Option<Option<String>>>>;

/// C `feedback_run`: the input dialog of an errand that asks a question, for o/r#9, asked by a source screen at the
/// root of the fixture's pane, answered with `answer` once `during` ran inside its modal loop.
fn feedback_run(f: &mut ScreenFixture, answer: i32, during: impl FnOnce(&ScreenFixture) + 'static) -> Answered {
    let source = ScreenRef::new(Some("feedback-source"), Source);
    let pane = f.mount(&source);
    pane.set_root(Some(source.clone()));
    let parent = f.parent.expect("the fixture is mounted");
    let feedback = BoardAction {
        id: "label-pull".into(),
        label: "Label it".into(),
        hint: "Tag it".into(),
        has_input: true,
        input: ActionInput { label: Some("Which label?".into()), placeholder: None, required: true },
        ..BoardAction::default()
    };
    let answered: Answered = Default::default();
    let result = answered.clone();
    let fixture: *const ScreenFixture = f;
    let during: Box<dyn FnOnce()> = Box::new(move || {
        // SAFETY: `f` stays borrowed for this whole call, and the dialog's modal loop runs `during` within it.
        during(unsafe { &*fixture });
    });
    run_modal(
        move || *result.borrow_mut() = Some(crate::dialogs::dialog_action_input(parent, &source, "o/r", &feedback, 9)),
        answer,
        Some(during),
    );
    answered
}

/// C `feedback_dialog`: the input dialog on screen.
fn feedback_dialog() -> std::rc::Rc<InputState> {
    crate::dialogs::input_state().expect("the input dialog is open")
}

fn picker_of(s: &InputState) -> PromptPicker {
    s.picker().expect("the dialog has its library")
}

fn dialog_item(s: &InputState, id: i32) -> HWND {
    // SAFETY: reads the dialog's window tree.
    unsafe { GetDlgItem(Some(s.dialog.get()), id) }.unwrap_or_default()
}

/// C `feedback_type`: text typed into the input, which tells the dialog it changed.
fn feedback_type(s: &InputState, text: &str) {
    crate::dialogs::set_control_text(s.dialog.get(), IDC_INPUT, text);
    let edit = dialog_item(s, IDC_INPUT);
    crate::dialogs::send(s.dialog.get(), WM_COMMAND, ((EN_CHANGE as usize) << 16) | IDC_INPUT as usize, edit.0 as isize);
}

fn draft(s: &InputState) -> String {
    InputOwner(s).prompt_draft()
}

fn start_enabled(s: &InputState) -> bool {
    // SAFETY: a plain query of the dialog's own button.
    unsafe { IsWindowEnabled(dialog_item(s, IDC_START)) }.as_bool()
}

fn library_shown(s: &InputState) -> bool {
    // SAFETY: a plain query of the dialog's own button.
    unsafe { IsWindowVisible(dialog_item(s, IDC_PROMPT_LIBRARY)) }.as_bool()
}

/// C `load` for the dialog's library.
#[track_caller]
fn feedback_load(f: &ScreenFixture, s: &InputState) {
    let p = picker_of(s);
    p.read(&InputOwner(s));
    f.pump(1);
    assert!(p.loaded());
}

#[test]
fn feedback_manual_start_works_without_prompt_capability() {
    let mut f = init();
    with_store(|s| s.routes.truncate(1));
    let answered = feedback_run(&mut f, IDC_START, |_| {
        let s = feedback_dialog();
        assert!(!library_shown(&s));
        feedback_type(&s, "manual only");
    });
    assert_eq!(answered.borrow().clone(), Some(Some("manual only".to_string())));
    assert_eq!(f.reads(), 0);
    assert_eq!(f.writes(), 0);
    clear(f);
}

#[test]
fn feedback_replaced_source_rejects_delayed_prompt_response_and_start() {
    let mut f = init();
    let answered = feedback_run(&mut f, IDC_START, |f| {
        let s = feedback_dialog();
        feedback_type(&s, "old draft");
        let p = picker_of(&s);
        f.state().block_read = true;
        p.read(&InputOwner(&s));
        assert!(f.entered().wait(10000));
        let replacement = ScreenRef::new(Some("feedback-replacement"), Source);
        f.pane.as_ref().expect("the fixture's pane").set_root(Some(replacement));
        f.resume().set();
        f.pump(1);
        assert!(!p.loaded());
        assert!(p.rows().is_none());
        assert!(!p.offered(&InputOwner(&s)));
        assert_eq!(draft(&s), "old draft");
    });
    assert_eq!(answered.borrow().clone(), Some(None));
    assert_eq!(f.writes(), 0);
    clear(f);
}

#[test]
fn feedback_saved_prompt_insert_append_and_transcript_preserve_authored_text() {
    let mut f = init();
    let answered = feedback_run(&mut f, IDC_START, |f| {
        let s = feedback_dialog();
        assert!(library_shown(&s));
        feedback_load(f, &s);
        let p = picker_of(&s);
        s.voice_append("dictated first");
        assert!(start_enabled(&s));
        assert_eq!(draft(&s), "dictated first");
        feedback_type(&s, " \t\r\n");
        assert!(!start_enabled(&s));
        let row = p.rows().expect("the library's rows").at(0).clone();
        p.insert_row(&mut InputOwner(&s), &row);
        assert_eq!(draft(&s), "saved\nbody");
        assert!(start_enabled(&s));
        // Selection must not replace manually authored text; a pending transcript joins the latest draft.
        feedback_type(&s, "manual  ");
        crate::dialogs::send(dialog_item(&s, IDC_INPUT), crate::dialogs::win::EM_SETSEL, 0, -1);
        p.insert_row(&mut InputOwner(&s), &row);
        s.voice_append("dictated");
        assert_eq!(draft(&s), "manual  \n\nsaved\nbody dictated");
        assert!(start_enabled(&s));
        assert_eq!(f.writes(), 0);
    });
    assert_eq!(answered.borrow().clone(), Some(Some("manual  \n\nsaved\nbody dictated".to_string())));
    assert_eq!(f.writes(), 0);
    clear(f);
}

#[test]
fn feedback_prompt_load_failure_preserves_manual_start_and_supports_retry() {
    let mut f = init();
    let answered = feedback_run(&mut f, IDC_START, |f| {
        let s = feedback_dialog();
        feedback_type(&s, "keep manual text");
        f.state().read_status = 503;
        feedback_load(f, &s);
        let p = picker_of(&s);
        assert!(p.error().is_some());
        assert!(p.rows().is_none());
        assert!(start_enabled(&s));
        assert_eq!(draft(&s), "keep manual text");
        p.set_until(0.0);
        f.state().read_status = 200;
        let (generation, visibility) = p.generations();
        p.choose(&mut InputOwner(&s), PICK_RETRY, None, generation, visibility, POINT::default());
        f.pump(1);
        assert!(p.error().is_none());
        assert_eq!(p.rows().map(|r| r.count()), Some(2));
        assert_eq!(draft(&s), "keep manual text");
    });
    assert_eq!(answered.borrow().clone(), Some(Some("keep manual text".to_string())));
    clear(f);
}

#[test]
fn feedback_hidden_popup_and_stale_project_response_are_ignored() {
    let mut f = init();
    let answered = feedback_run(&mut f, IDC_START, |f| {
        let s = feedback_dialog();
        feedback_type(&s, "keep");
        feedback_load(f, &s);
        let p = picker_of(&s);
        let rows = p.rows();
        let (generation, visibility) = p.generations();
        // SAFETY: hides and shows the dialog (on the tests' own desktop), which tells the library.
        unsafe {
            let _ = ShowWindow(s.dialog.get(), SW_HIDE);
            let _ = ShowWindow(s.dialog.get(), SW_SHOW);
        }
        p.choose(&mut InputOwner(&s), PICK_ROW, rows.as_ref(), generation, visibility, POINT::default());
        assert_eq!(draft(&s), "keep");
        // A response for the old project must not become selectable in a changed context.
        f.state().block_read = true;
        p.read(&InputOwner(&s));
        assert!(f.entered().wait(10000));
        *s.repo.borrow_mut() = "o/other".to_string();
        f.resume().set();
        f.pump(1);
        assert!(!p.loaded());
        assert!(p.rows().is_none());
        p.choose(&mut InputOwner(&s), PICK_SAVE, rows.as_ref(), generation, visibility, POINT::default());
        assert_eq!(p.editing(), -1);
        assert_eq!(draft(&s), "keep");
    });
    assert_eq!(answered.borrow().clone(), Some(None));
    assert_eq!(f.writes(), 0);
    clear(f);
}

#[test]
fn feedback_cancellation_retires_pending_prompt_read() {
    let mut f = init();
    let answered = feedback_run(&mut f, IDCANCEL, |f| {
        let s = feedback_dialog();
        feedback_type(&s, "cancel me");
        f.state().block_read = true;
        picker_of(&s).read(&InputOwner(&s));
        assert!(f.entered().wait(10000));
    });
    assert_eq!(answered.borrow().clone(), Some(None));
    f.resume().set();
    f.pump(1);
    assert_eq!(f.writes(), 0);
    clear(f);
}
