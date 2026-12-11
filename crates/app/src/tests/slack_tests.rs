use crate::dialogs::ids::{IDC_INPUT, IDC_START};
use crate::doc::Doc;
use crate::screens::settings::{self, slack as settings_slack};
use crate::screens::{ScreenRef, projects, slack_inbox};
use crate::store;
use crate::testing::{self, Event, FixtureTransport, ScreenFixture};
use briareus_core::api::{ApiError, TransportRequest, TransportResponse};
use briareus_core::json::Json;
use briareus_core::models::Route;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, GWL_STYLE, GetDlgItem, GetWindowLongW, IDCANCEL, IDOK, SetDlgItemTextW};
use windows::core::{PCWSTR, w};

const WORKSPACE_PATH: &str = "/settings/slack/workspaces";
const WORKSPACE_ITEM: &str = "/settings/slack/workspaces/{id}";
const HISTORY: &str = "/slack/workspaces/{id}/conversations/{channel}/messages";
const MARK_PATH: &str = "/slack/workspaces/{id}/conversations/{channel}/read";
const DM_PATH: &str = "/slack/workspaces/{id}/direct-messages";
const SAVED: &str = r#"{"workspace":{"id":1791403200000,"label":"Team Slack","team":"Acme","user":"sam","hasToken":true,"hasSigningSecret":true,"token":"unexpected-token","signingSecret":"unexpected-secret"}}"#;
const WORKSPACES: &str = r#"{"workspaces":[{"id":1791403200000,"label":"Team Slack","user":"sam","hasToken":true,"token":"unexpected-token"}],"defaults":{"label":""}}"#;
const SENT: &str = r#"{"channel":"C101","ts":"1791403200.000003","message":{"text":"A new update"}}"#;

fn route(method: &str, path: &str) -> Route {
    // Advertise read access to every stub route so local write permission checks are exercised independently.
    Route { method: method.into(), path: path.into(), access: "read".into() }
}

fn inbox_routes() -> Vec<Route> {
    [
        ("GET", "/slack/workspaces"),
        ("GET", "/slack/workspaces/{id}/conversations"),
        ("GET", "/slack/workspaces/{id}/conversations/{channel}"),
        ("GET", HISTORY), ("POST", HISTORY),
        ("GET", "/slack/workspaces/{id}/conversations/{channel}/threads/{ts}"),
        ("GET", "/slack/workspaces/{id}/people"),
        ("GET", "/slack/workspaces/{id}/files/{file}"),
        ("POST", DM_PATH),
        ("POST", MARK_PATH),
    ].into_iter().map(|(method, path)| route(method, path)).collect()
}

fn settings_routes() -> Vec<Route> {
    [("GET", WORKSPACE_PATH), ("POST", WORKSPACE_PATH), ("PUT", WORKSPACE_ITEM), ("DELETE", WORKSPACE_ITEM)]
        .into_iter().map(|(method, path)| route(method, path)).collect()
}

fn inbox_fixture(permission: &str, routes: Vec<Route>) -> (ScreenFixture, ScreenRef) {
    let mut f = ScreenFixture::new(routes);
    f.set_permission(permission);
    f.state().write_response = Some(r#"{"ok":true}"#.into());
    f.wrap_transport(inbox_response);
    let s = slack_inbox::new();
    mount_inbox(&mut f, &s);
    (f, s)
}

fn inbox_response(t: &FixtureTransport, r: &TransportRequest<'_>) -> Result<TransportResponse, Option<String>> {
    if r.method != "GET" {
        return t.round_trip(r);
    }
    let path = r.url.strip_prefix("https://example.com/api/v1").unwrap();
    let body = match path {
        "/slack/workspaces" => r#"{"workspaces":[{"id":1791403200000,"label":"Team Slack"},{"id":22,"label":"Second team"}]}"#,
        "/slack/workspaces/1791403200000/conversations" => r#"{"conversations":[{"id":"C101","name":"general"},{"id":"D101","is_im":true,"user":"U1"}]}"#,
        "/slack/workspaces/22/conversations" => r#"{"conversations":[{"id":"C202","name":"other-team"}]}"#,
        "/slack/workspaces/1791403200000/people" => r#"{"people":[{"id":"U1","profile":{"display_name":"Sam"}},{"id":"U2","profile":{"display_name":"Alex"}}]}"#,
        "/slack/workspaces/22/people" => r#"{"people":[]}"#,
        "/slack/workspaces/1791403200000/conversations/C101" => r#"{"conversation":{"id":"C101","name":"general","topic":{"value":"Team notices"}}}"#,
        "/slack/workspaces/1791403200000/conversations/D202" => r#"{"conversation":{"id":"D202","is_im":true,"user":"U2"}}"#,
        "/slack/workspaces/1791403200000/conversations/C101/messages" => r#"{"messages":[{"ts":"1791403200.000001","user":"U1","text":"First message","reply_count":1,"files":[{"id":"F1","name":"notes.txt"}]}]}"#,
        "/slack/workspaces/1791403200000/conversations/D202/messages" => r#"{"messages":[]}"#,
        "/slack/workspaces/1791403200000/conversations/C101/threads/1791403200.000001" => r#"{"messages":[
            {"ts":"1791403200.000001","user":"U1","text":"First message"},
            {"ts":"1791403200.000002","user":"U2","text":"Thread reply"}
        ]}"#,
        _ => return Err(Some(format!("Unexpected read {path}"))),
    };
    Ok(json_response(body))
}

fn json_response(body: &str) -> TransportResponse {
    TransportResponse { status: 200, content_type: Some("application/json".into()), retry_after: None, body: body.as_bytes().into() }
}

fn mount_inbox(f: &mut ScreenFixture, s: &ScreenRef) {
    f.mount(s);
    s.with(|s, cx| s.visible(cx, true));
    f.pump(3);
}

fn expect_write(f: &ScreenFixture, method: &str, path: &str, body: Option<&str>) {
    let state = f.state();
    assert_eq!(state.method.as_deref(), Some(method));
    assert_eq!(state.url.as_deref(), Some(format!("https://example.com/api/v1{path}").as_str()));
    assert_eq!(state.body, body.and_then(Json::parse_str));
}

#[test]
fn inbox_loads_workspaces_conversations_details_and_thread_and_marks_the_open_channel_read() {
    let (f, s) = inbox_fixture("manage", inbox_routes());
    let doc = testing::draw(&s);
    for text in ["Team Slack", "Second team", "#general", "Sam"] {
        assert!(testing::find(&doc, text).is_some());
    }
    testing::click(&s, "#general");
    f.pump(3);
    assert_eq!(f.writes(), 1);
    expect_write(&f, "POST", "/slack/workspaces/1791403200000/conversations/C101/read", Some(r#"{"ts":"1791403200.000001"}"#));
    let doc = testing::draw(&s);
    for text in ["Team notices", "First message", "notes.txt"] {
        assert!(testing::find(&doc, text).is_some());
    }
    assert!(doc.items.iter().any(|item| item.action == slack_inbox::FILE));
    testing::click(&s, "1 reply");
    f.pump(1);
    let doc = testing::draw(&s);
    assert!(testing::find(&doc, "Thread reply").is_some());
    assert!(testing::find(&doc, "Alex").is_some());
    assert_eq!(doc.items.iter().filter(|item| item.text.as_deref() == Some("First message")).count(), 1);
    testing::click(&s, "Second team");
    f.pump(2);
    let doc = testing::draw(&s);
    assert!(testing::find(&doc, "#other-team").is_some());
    assert!(testing::find(&doc, "First message").is_none());
    assert_eq!(f.writes(), 1);
    s.destroy();
}

fn enter_message(title: &'static str) -> Box<dyn FnOnce()> {
    Box::new(move || {
        let title: Vec<u16> = title.encode_utf16().chain(Some(0)).collect();
        // SAFETY: the helper has found the visible dialog on this test desktop.
        unsafe {
            let dialog = FindWindowW(PCWSTR::null(), PCWSTR(title.as_ptr())).expect("Slack composer");
            SetDlgItemTextW(dialog, IDC_INPUT, w!("A new update")).expect("set composer text");
        }
    })
}

#[test]
fn sending_and_replying_use_the_open_channel_and_only_replies_send_thread_ts() {
    let mut routes = inbox_routes();
    routes.retain(|r| r.path != MARK_PATH);
    let (f, s) = inbox_fixture("manage", routes);
    f.state().write_response = Some(SENT.into());
    testing::click(&s, "#general");
    f.pump(2);
    testing::modal_answer(&s, slack_inbox::SEND, 0, IDCANCEL.0, None);
    assert_eq!(f.writes(), 0);
    testing::modal_answer(&s, slack_inbox::SEND, 0, IDC_START, Some(enter_message("Send Slack message")));
    f.pump(2);
    expect_write(&f, "POST", "/slack/workspaces/1791403200000/conversations/C101/messages", Some(r#"{"text":"A new update"}"#));
    testing::click(&s, "1 reply");
    f.pump(1);
    testing::modal_answer(&s, slack_inbox::REPLY, 0, IDC_START, Some(enter_message("Reply in Slack thread")));
    f.pump(3);
    expect_write(&f, "POST", "/slack/workspaces/1791403200000/conversations/C101/messages", Some(r#"{"text":"A new update","threadTs":"1791403200.000001"}"#));
    assert_eq!(f.writes(), 2);
    s.destroy();
}

#[test]
fn inbox_opens_a_dm_with_the_selected_person() {
    let (f, s) = inbox_fixture("manage", inbox_routes());
    f.state().write_response = Some(r#"{"conversation":{"id":"D202","is_im":true,"user":"U2"}}"#.into());
    testing::click(&s, "New direct message");
    testing::click(&s, "Alex");
    f.pump(4);
    assert_eq!(f.writes(), 1);
    expect_write(&f, "POST", "/slack/workspaces/1791403200000/direct-messages", Some(r#"{"userId":"U2"}"#));
    let doc = testing::draw(&s);
    assert!(testing::find(&doc, "Alex").is_some());
    assert!(testing::find(&doc, "Send message").is_some());
    s.destroy();
}

#[test]
fn inbox_disallows_every_write_without_its_route_or_manage_permission() {
    for (permission, omit) in [("read", None), ("manage", Some(HISTORY)), ("manage", Some(DM_PATH)), ("manage", Some(MARK_PATH))] {
        let mut routes = inbox_routes();
        routes.retain(|r| r.method != "POST" || Some(r.path.as_str()) != omit);
        let (f, s) = inbox_fixture(permission, routes);
        testing::click(&s, "#general");
        let mark = permission == "manage" && omit != Some(MARK_PATH);
        f.pump(if mark { 3 } else { 2 });
        testing::click(&s, "1 reply");
        f.pump(1);
        let doc = testing::draw(&s);
        let send = permission == "manage" && omit != Some(HISTORY);
        assert_eq!(testing::find(&doc, "Send message").is_some(), send);
        assert_eq!(testing::find(&doc, "Reply in thread").is_some(), send);
        let dm = permission == "manage" && omit != Some(DM_PATH);
        assert_eq!(testing::find(&doc, "New direct message").is_some(), dm);
        if !send {
            testing::action(&s, slack_inbox::SEND, 0);
            testing::action(&s, slack_inbox::REPLY, 0);
        }
        if !dm {
            testing::action(&s, slack_inbox::DIRECTORY, 0);
            testing::action(&s, slack_inbox::OPEN_DM, 0);
        }
        assert_eq!(f.writes(), usize::from(mark));
        s.destroy();
    }
}

fn listed_workspace() -> briareus_core::slack::Workspace {
    briareus_core::slack::Workspace::saved(&Json::parse_str(SAVED).unwrap()).unwrap()
}

fn show_form(f: &mut ScreenFixture, existing: bool) -> ScreenRef {
    let s = settings_slack::new(existing.then(listed_workspace));
    f.mount(&s);
    s.with(|s, cx| s.visible(cx, true));
    s
}

fn form_field(s: &ScreenRef, index: i32) -> windows::Win32::Foundation::HWND {
    let hwnd = s.with(|_, cx| cx.hwnd().unwrap()).unwrap();
    // SAFETY: a plain query for the form's child edit.
    unsafe { GetDlgItem(Some(hwnd), settings_slack::FIELD_ID + index) }.expect("workspace field")
}

fn type_field(s: &ScreenRef, index: i32, text: &str) {
    settings::internal::set_edit_text(form_field(s, index), text);
}

fn doc_excludes_secrets(doc: &Doc) {
    assert!(doc.items.iter().flat_map(|i| [&i.text, &i.tip]).flatten().all(|s| {
        ["test-user-token", "test-signing-secret", "unexpected-token", "unexpected-secret"].iter().all(|secret| !s.contains(secret))
    }));
}

#[test]
fn settings_creates_updates_and_confirms_before_deleting_a_workspace() {
    let mut f = ScreenFixture::new(settings_routes());
    f.state().write_response = Some(SAVED.into());
    let s = show_form(&mut f, false);
    type_field(&s, 0, "Team Slack");
    type_field(&s, 1, "test-user-token");
    type_field(&s, 2, "test-signing-secret");
    for index in [1, 2] {
        // SAFETY: reads the style of the form's child edit.
        let style = unsafe { GetWindowLongW(form_field(&s, index), GWL_STYLE) };
        assert_ne!(style as u32 & settings::github_internal::ES_PASSWORD, 0);
    }
    doc_excludes_secrets(&testing::draw(&s));
    testing::click(&s, "Save workspace");
    f.pump(1);
    expect_write(&f, "POST", WORKSPACE_PATH, Some(r#"{"label":"Team Slack","token":"test-user-token","signingSecret":"test-signing-secret"}"#));
    assert!(s.has_id("settings-slack:1791403200000"));
    assert!(settings::internal::edit_text(form_field(&s, 1)).is_empty());
    assert!(settings::internal::edit_text(form_field(&s, 2)).is_empty());
    doc_excludes_secrets(&testing::draw(&s));
    type_field(&s, 0, "New label");
    testing::click(&s, "Save workspace");
    f.pump(1);
    let path = "/settings/slack/workspaces/1791403200000";
    expect_write(&f, "PUT", path, Some(r#"{"label":"New label"}"#));
    testing::modal_answer(&s, settings_slack::DELETE, 0, IDCANCEL.0, None);
    assert_eq!(f.writes(), 2);
    f.state().write_response = Some(r#"{"ok":true}"#.into());
    testing::modal_answer(&s, settings_slack::DELETE, 0, IDOK.0, None);
    f.pump(1);
    expect_write(&f, "DELETE", path, None);
    assert_eq!(f.writes(), 3);
    s.destroy();
}

#[test]
fn settings_lists_public_workspaces_for_admins_and_gates_the_add_control() {
    for (permission, read, create) in [("admin", true, true), ("admin", true, false), ("admin", false, true), ("manage", true, true)] {
        let mut routes = settings_routes();
        routes.retain(|r| match r.method.as_str() { "GET" => read, "POST" => create, _ => true });
        let f = ScreenFixture::new(routes);
        f.set_permission(permission);
        f.state().read_response = Some(WORKSPACES.into());
        let s = settings::new();
        s.with(|s, cx| s.visible(cx, true));
        let offered = permission == "admin" && read;
        if offered {
            f.pump(1);
        }
        let doc = testing::draw(&s);
        assert_eq!(testing::find(&doc, "Team Slack\nsam").is_some(), offered);
        assert_eq!(doc.items.iter().any(|i| i.action == settings_slack::ADD), offered && create);
        assert_eq!(f.reads(), usize::from(offered));
        doc_excludes_secrets(&doc);
        s.destroy();
    }
}

#[test]
fn settings_hides_and_blocks_save_and_delete_controls_independently() {
    for (permission, existing, missing) in [("manage", false, ""), ("manage", true, ""), ("admin", false, "POST"), ("admin", true, "PUT"), ("admin", true, "DELETE")] {
        let mut routes = settings_routes();
        routes.retain(|r| r.method != missing);
        let mut f = ScreenFixture::new(routes);
        f.set_permission(permission);
        let s = show_form(&mut f, existing);
        let doc = testing::draw(&s);
        let save = permission == "admin" && !matches!(missing, "POST" | "PUT");
        let delete = existing && permission == "admin" && missing != "DELETE";
        assert_eq!(testing::find(&doc, "Save workspace").is_some(), save);
        assert_eq!(testing::find(&doc, "Delete workspace").is_some(), delete);
        if !save {
            testing::action(&s, settings_slack::SAVE, 0);
        }
        if !delete {
            testing::action(&s, settings_slack::DELETE, 0);
        }
        assert_eq!(f.writes(), 0);
        s.destroy();
    }
}

#[test]
fn sidebar_offers_slack_inbox_and_findings_independently() {
    let f = ScreenFixture::new(vec![route("GET", "/slack/workspaces"), Route {
        method: "GET".into(), path: "/slack/requests".into(), access: "manage".into(),
    }]);
    let sidebar = projects::new();
    let doc = testing::draw(&sidebar);
    assert!(testing::find(&doc, "Slack").is_some());
    assert!(doc.items.iter().any(|i| i.action == projects::ACT_FINDINGS));
    f.set_permission("read");
    let doc = testing::draw(&sidebar);
    assert!(testing::find(&doc, "Slack").is_some());
    assert!(!doc.items.iter().any(|i| i.action == projects::ACT_FINDINGS));
    store::with_store(|s| s.routes.clear());
    assert!(testing::find(&testing::draw(&sidebar), "Slack").is_none());
}

#[derive(Default)]
struct StubSlackStream {
    packets: Vec<(&'static str, &'static [u8])>,
    error: Option<ApiError>,
    entered: Event,
    emit: Event,
    emitted: Event,
    end: Event,
}

impl slack_inbox::InboxStream for StubSlackStream {
    fn read(&self, emit: &mut dyn FnMut(&str, &[u8])) -> Result<(), ApiError> {
        self.entered.set();
        self.emit.wait(10_000);
        for &(name, data) in &self.packets {
            emit(name, data);
        }
        self.emitted.set();
        self.end.wait(10_000);
        self.error.clone().map_or(Ok(()), Err)
    }

    fn cancel(&self) {
        self.emit.set();
        self.end.set();
    }
}

fn stream_fixture() -> ScreenFixture {
    let mut routes = inbox_routes();
    routes.push(route("GET", "/slack/workspaces/{id}/events"));
    let f = ScreenFixture::new(routes);
    f.set_permission("read");
    f.wrap_transport(inbox_response);
    f
}

fn events_tick(s: &ScreenRef) {
    s.with(|s, cx| s.timer(cx, slack_inbox::EVENTS_TIMER));
}

fn end_stream(stub: &StubSlackStream, screen: &ScreenRef) {
    assert!(stub.entered.wait(10_000));
    stub.emit.set();
    stub.end.set();
    let until = Instant::now() + Duration::from_secs(10);
    while !slack_inbox::stream_ended(screen) {
        assert!(Instant::now() < until, "the stream worker recorded the end");
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn slack_refresh_and_the_next_poll_reopen_a_cleanly_ended_stream_for_the_same_workspace() {
    let mut f = stream_fixture();
    let streams = [Arc::new(StubSlackStream::default()), Arc::new(StubSlackStream::default()), Arc::new(StubSlackStream::default())];
    let open_stubs = streams.clone();
    let opened = Rc::new(RefCell::new(Vec::new()));
    let record = opened.clone();
    let s = slack_inbox::new_with_stream(move |op, args| {
        let mut opened = record.borrow_mut();
        let stub = open_stubs[opened.len()].clone();
        opened.push((op.to_string(), args.get("id").num()));
        stub
    });
    mount_inbox(&mut f, &s);
    end_stream(&streams[0], &s);

    testing::click(&s, "Refresh Slack");
    f.pump(3);
    assert_eq!(opened.borrow().len(), 2);
    end_stream(&streams[1], &s);

    events_tick(&s);
    assert_eq!(opened.borrow().len(), 2);
    events_tick(&s);
    assert!(streams[2].entered.wait(10_000));
    assert_eq!(*opened.borrow(), vec![("slack_events".to_string(), Some(1791403200000.0)); 3]);

    s.destroy();
    assert!(streams[2].end.is_set());
}

#[test]
fn slack_stream_conflict_shows_the_error_and_waits_for_refresh() {
    let mut f = stream_fixture();
    let reason = "Set the Slack signing secret and enable Event Subscriptions first";
    let refused = Arc::new(StubSlackStream { error: Some(ApiError::http(409, reason)), ..Default::default() });
    let reopened = Arc::new(StubSlackStream::default());
    let (first, next) = (refused.clone(), reopened.clone());
    let opens = Rc::new(Cell::new(0));
    let count = opens.clone();
    let s = slack_inbox::new_with_stream(move |_, _| {
        count.set(count.get() + 1);
        if count.get() == 1 { first.clone() } else { next.clone() }
    });
    mount_inbox(&mut f, &s);
    end_stream(&refused, &s);

    events_tick(&s);
    events_tick(&s);
    assert_eq!(opens.get(), 1);
    assert!(store::connected());
    let doc = testing::draw(&s);
    assert!(doc.items.iter().any(|item| item.text.as_deref().is_some_and(|text| text.contains(reason))));

    testing::click(&s, "Refresh Slack");
    f.pump(3);
    assert_eq!(opens.get(), 2);
    assert!(reopened.entered.wait(10_000));
    s.destroy();
}

#[test]
fn slack_stream_unauthorized_disconnects_the_revoked_device_without_reopening() {
    let mut f = stream_fixture();
    let refused = Arc::new(StubSlackStream { error: Some(ApiError::http(401, "Unauthorized")), ..Default::default() });
    let stub = refused.clone();
    let opens = Rc::new(Cell::new(0));
    let count = opens.clone();
    let s = slack_inbox::new_with_stream(move |_, _| {
        count.set(count.get() + 1);
        stub.clone()
    });
    mount_inbox(&mut f, &s);
    assert!(store::connected());
    end_stream(&refused, &s);

    events_tick(&s);
    assert!(!store::connected());
    assert!(store::with_store(|state| !state.has_device));
    events_tick(&s);
    assert_eq!(opens.get(), 1);
    s.destroy();
}

#[test]
fn slack_live_history_keeps_older_pages_and_their_next_cursor() {
    let mut f = stream_fixture();
    let live = Arc::new(AtomicBool::new(false));
    let live_response = live.clone();
    f.wrap_transport(move |t, r| {
        let body = match r.url.strip_prefix("https://example.com/api/v1/slack/workspaces/1791403200000/conversations/C101/messages") {
            Some("") if live_response.load(Ordering::Acquire) => r#"{"messages":[
                {"ts":"1791403200.000003","text":"New message"},
                {"ts":"1791403200.000002","text":"Edited newest message"}
            ],"nextCursor":"new-first-page-cursor"}"#,
            Some("") => r#"{"messages":[{"ts":"1791403200.000002","text":"Newest message"}],"nextCursor":"second-page"}"#,
            Some("?cursor=second-page") => r#"{"messages":[
                {"ts":"1791403200.000001","text":"Old message"},
                {"ts":"1791403199.000001","text":"Deleted older message"},
                {"ts":"1791403198.000001","text":"Keep this older message"}
            ],"nextCursor":"third-page"}"#,
            Some("?cursor=third-page") => r#"{"messages":[{"ts":"1791403197.000001","text":"Third page message"}]}"#,
            _ => return inbox_response(t, r),
        };
        Ok(json_response(body))
    });
    let stream = Arc::new(StubSlackStream {
        packets: vec![
            ("message", br#"{"workspaceId":1791403200000,"event":{"channel":"C101","ts":"1791403200.000003"}}"#),
            ("message.changed", br#"{"event":{"channel":"C101","message":{"ts":"1791403200.000001","text":"Edited older message"}}}"#),
            ("message.deleted", br#"{"event":{"channel":"C101","deleted_ts":"1791403199.000001"}}"#),
            ("message.deleted", br#"{"event":{"channel":"C202","deleted_ts":"1791403198.000001"}}"#),
        ],
        ..Default::default()
    });
    let stub = stream.clone();
    let s = slack_inbox::new_with_stream(move |_, _| stub.clone());
    mount_inbox(&mut f, &s);
    testing::click(&s, "#general");
    f.pump(2);
    testing::click(&s, "Older messages");
    f.pump(1);
    let doc = testing::draw(&s);
    for text in ["Newest message", "Old message", "Deleted older message", "Keep this older message"] {
        assert!(testing::find(&doc, text).is_some());
    }

    live.store(true, Ordering::Release);
    stream.emit.set();
    assert!(stream.emitted.wait(10_000));
    events_tick(&s);
    f.pump(1);
    let doc = testing::draw(&s);
    for text in ["New message", "Edited newest message", "Edited older message", "Keep this older message"] {
        assert!(testing::find(&doc, text).is_some());
    }
    for text in ["Newest message", "Old message", "Deleted older message"] {
        assert!(testing::find(&doc, text).is_none());
    }

    testing::click(&s, "Older messages");
    f.pump(1);
    assert!(testing::find(&testing::draw(&s), "Third page message").is_some());
    s.destroy();
}
