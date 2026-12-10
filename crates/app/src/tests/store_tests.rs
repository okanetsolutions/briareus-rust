//! Port of tests/app_store_tests.c: store.rs without the registry, Credential Manager or network: the poll backoff,
//! what a token may do as the store holds it, and the requests refused before they leave, answered through this
//! thread's own completion queue.

use crate::store::{self, Request, Slot, Store, StoreStream, poll_delay_ms, request_error_into, request_write_error_into, with_store};
use briareus_core::api::{ApiClient, ApiError, ApiErrorKind, ServerAddress, StubTransport, api_route};
use briareus_core::json::Json;
use briareus_core::models::{Route, routes_allow, routes_parse};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

const TOKEN: &str = "brm_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

fn route(method: &str, path: &str, access: &str) -> Route {
    Route { method: method.into(), path: path.into(), access: access.into() }
}

fn routes() -> Vec<Route> {
    vec![
        route("GET", "/sessions", "read"),
        route("POST", "/sessions/{id}/messages", "manage"),
        route("POST", "/uploads", "manage"),
        route("POST", "/transcribe", "manage"),
        route("GET", "/usage/all", "admin"),
    ]
}

/// The store as a paired device with this permission and these routes would have it.
fn store_fake(permission: Option<&str>, routes: &[Route]) {
    with_store(|s| {
        *s = Store::default();
        s.has_device = true;
        s.device.id = "d1".into();
        s.device.label = "Test".into();
        s.device.permission = permission.unwrap_or("").into();
        s.routes = routes.to_vec();
        s.transcribes = -1;
    });
}
fn store_reset() {
    with_store(|s| *s = Store::default());
}

fn client() -> Arc<ApiClient> {
    let address = ServerAddress::parse("https://briareus.example.test").unwrap();
    Arc::new(ApiClient::new(&address, TOKEN).unwrap())
}

// Whether the server has a route is a separate question from whether this token may call it.
#[test]
fn listed_routes_ignore_the_tokens_permission() {
    store_fake(Some("read"), &routes());
    assert!(!store::supports("usage_all"));
    assert!(store::lists("usage_all"));
    assert!(store::supports("sessions"));
    assert!(store::lists("sessions"));
    assert!(!store::lists("ssh_requests"));
    assert!(!store::lists("no_such_call"));
    with_store(|s| s.has_device = false);
    assert!(!store::lists("sessions"));
    store_reset();
}

// Catalog permissions must gate the actual store calls, including older deployments.
#[test]
fn pinned_catalog_gates_actual_calls_and_absent_routes() {
    let fixture = include_str!("../../../core/tests/fixtures/october-2026/catalog.json");
    let routes = routes_parse(&Json::parse_str(fixture).unwrap()).unwrap();
    let calls: [(&str, i32); 25] = [
        ("pulls", 0),
        ("sessions", 0),
        ("session", 0),
        ("runtimes", 0),
        ("repo_tree", 0),
        ("repo_file", 0),
        ("repo_archive", 0),
        ("pull_description", 0),
        ("settings_mcp_servers", 2),
        ("create_mcp_server", 2),
        ("update_mcp_server", 2),
        ("delete_mcp_server", 2),
        ("connect_mcp_server", 2),
        ("finish_mcp_sign_in", 2),
        ("settings_mail_accounts", 2),
        ("connect_mail_account", 2),
        ("finish_mail_account", 2),
        ("update_mail_account", 2),
        ("delete_mail_account", 2),
        ("sync_mail_account", 2),
        ("start_session", 1),
        ("message", 1),
        ("cancel", 1),
        ("compact", 1),
        ("usage_all", 2),
    ];
    let permissions = ["read", "manage", "admin"];
    for (call, least) in calls {
        let operation = api_route(call);
        assert!(operation.is_some(), "{call}");
        for (p, permission) in permissions.iter().enumerate() {
            store_fake(Some(permission), &routes);
            assert_eq!(store::supports(call), p as i32 >= least, "{call} as {permission}");
            store_fake(Some(permission), &[]);
            assert!(!store::supports(call));
            let Some(operation) = operation else { continue };
            // Match a concrete call through the same route matcher, independent of placeholder names.
            let without: Vec<Route> = routes
                .iter()
                .filter(|r| {
                    r.method != operation.method
                        || !routes_allow(std::slice::from_ref(r), operation.method, operation.path, Some("admin"))
                })
                .cloned()
                .collect();
            store_fake(Some(permission), &without);
            assert!(!store::supports(call), "{call} without its route");
        }
    }
    store_reset();
}

// MARK: - Poll backoff

#[test]
fn poll_delay_is_the_base_without_failures() {
    assert_eq!(poll_delay_ms(5000, 0, -1.0), 5000);
    assert_eq!(poll_delay_ms(45000, 0, -1.0), 45000);
    assert_eq!(poll_delay_ms(5000, -2, -1.0), 5000);
    // Retry-After only counts after a failure.
    assert_eq!(poll_delay_ms(5000, 0, 90.0), 5000);
}

#[test]
fn poll_delay_doubles_per_failure() {
    assert_eq!(poll_delay_ms(5000, 1, -1.0), 2000);
    assert_eq!(poll_delay_ms(5000, 2, -1.0), 4000);
    assert_eq!(poll_delay_ms(5000, 3, -1.0), 8000);
    assert_eq!(poll_delay_ms(5000, 5, -1.0), 32000);
    // Independent of the base: a slow poll retries a failure sooner than its own period.
    assert_eq!(poll_delay_ms(45000, 1, -1.0), 2000);
}

#[test]
fn poll_delay_is_capped_at_a_minute() {
    assert_eq!(poll_delay_ms(5000, 6, -1.0), 60000);
    assert_eq!(poll_delay_ms(5000, 7, -1.0), 60000);
    assert_eq!(poll_delay_ms(5000, 1000, -1.0), 60000);
}

#[test]
fn a_longer_retry_after_wins() {
    assert_eq!(poll_delay_ms(5000, 1, 90.0), 90000);
    assert_eq!(poll_delay_ms(5000, 1, 2.5), 2500);
    assert_eq!(poll_delay_ms(5000, 10, 120.0), 120000);
    // A shorter one leaves the backoff alone.
    assert_eq!(poll_delay_ms(5000, 3, 1.0), 8000);
    assert_eq!(poll_delay_ms(5000, 10, 30.0), 60000);
    assert_eq!(poll_delay_ms(5000, 2, 0.0), 4000);
}

// MARK: - What the token may do

#[test]
fn nothing_is_allowed_before_pairing() {
    store_reset();
    assert!(!store::connected());
    assert!(!store::can_manage());
    assert!(!store::can_transcribe());
    assert!(!store::supports("sessions"));
    assert!(!store::supports("message"));
    assert!(!store::supports_attachments());
}

#[test]
fn a_client_means_connected() {
    store_reset();
    with_store(|s| s.client = Some(client()));
    assert!(store::connected());
    // A connection without a device record allows nothing yet.
    assert!(!store::supports("sessions"));
    with_store(|s| {
        s.status_detail_retry_until = 120000.0;
        s.status_message_retry_until = 120000.0;
    });
    store::store_shutdown();
    assert!(!store::connected());
    assert_eq!(with_store(|s| s.status_detail_retry_until), 0.0);
    assert_eq!(with_store(|s| s.status_message_retry_until), 0.0);
    store_reset();
}

#[test]
fn permission_ranks_decide_writing() {
    let routes = routes();
    store_fake(Some("read"), &routes);
    assert!(!store::can_manage());
    assert!(!store::can_transcribe());
    store_fake(Some("manage"), &routes);
    assert!(store::can_manage());
    assert!(store::can_transcribe());
    store_fake(Some("admin"), &routes);
    assert!(store::can_manage());
    store_fake(Some("owner"), &routes);
    assert!(!store::can_manage());
    store_fake(None, &routes);
    assert!(!store::can_manage());
    with_store(|s| {
        s.has_device = false;
        s.device.permission = "admin".into();
    });
    assert!(!store::can_manage());
    store_reset();
}

#[test]
fn supports_needs_the_route_and_its_access() {
    let routes = routes();
    store_fake(Some("read"), &routes);
    assert!(store::supports("sessions"));
    assert!(!store::supports("message"));
    assert!(!store::supports("usage_all"));
    store_fake(Some("manage"), &routes);
    assert!(store::supports("sessions"));
    assert!(store::supports("message"));
    assert!(!store::supports("usage_all"));
    store_fake(Some("admin"), &routes);
    assert!(store::supports("usage_all"));
    assert!(!store::supports("no_such_call"));
    assert!(!store::supports(""));
    store_reset();
}

#[test]
fn the_preview_token_needs_a_manage_token_on_a_server_that_has_it() {
    let preview = [route("GET", "/preview/access", "manage")];
    store_fake(Some("read"), &preview);
    assert!(!store::supports("preview_access"));
    store_fake(Some("manage"), &preview);
    assert!(store::supports("preview_access"));
    store_fake(Some("admin"), &preview);
    assert!(store::supports("preview_access"));
    // An older server without the route: the Run tab opens the browser without a token.
    store_fake(Some("admin"), &routes());
    assert!(!store::supports("preview_access"));
    store_reset();
}

#[test]
fn a_route_the_server_lacks_is_not_supported() {
    store_fake(Some("admin"), &routes()[..1]);
    assert!(store::supports("sessions"));
    assert!(!store::supports("message"));
    store_fake(Some("admin"), &[]);
    assert!(!store::supports("sessions"));
    store_reset();
}

#[test]
fn attachments_need_uploads_messages_and_writing() {
    let r = routes();
    store_fake(Some("manage"), &r);
    assert!(store::supports_attachments());
    store_fake(Some("read"), &r);
    assert!(!store::supports_attachments());
    // Without the uploads route (the third), or without messages.
    store_fake(Some("admin"), &[r[0].clone(), r[1].clone(), r[3].clone()]);
    assert!(!store::supports_attachments());
    store_fake(Some("admin"), &[r[0].clone(), r[2].clone()]);
    assert!(!store::supports_attachments());
    store_reset();
}

#[test]
fn a_first_prompt_takes_files_where_sessions_start() {
    let r = routes();
    // Starting a session is POST /sessions, which the routes lack.
    store_fake(Some("manage"), &r);
    assert!(!store::supports_attachments_on("start_session"));
    let starts = [r[0].clone(), route("POST", "/sessions", "manage"), r[2].clone()];
    store_fake(Some("manage"), &starts);
    assert!(store::supports_attachments_on("start_session"));
    assert!(!store::supports_attachments());
    store_fake(Some("read"), &starts);
    assert!(!store::supports_attachments_on("start_session"));
    store_reset();
}

// MARK: - Requests refused before they leave

#[derive(Default)]
struct Answer {
    calls: i32,
    tag: i32,
    arg: isize,
    ok: bool,
    status: i32,
    text: String,
    unexpected: String,
}

type Answers = Rc<RefCell<Answer>>;

fn answer_done(a: &Answers) -> impl FnOnce(Request) + 'static {
    let a = a.clone();
    move |req: Request| {
        let mut a = a.borrow_mut();
        a.calls += 1;
        a.tag = req.tag;
        a.arg = req.arg;
        a.ok = req.ok;
        a.status = req.error.as_ref().map_or(0, |e| e.status);
        a.text = req.error_text();
        a.unexpected = req.error_or_unexpected();
    }
}

fn tagged(tag: i32) -> store::RequestOptions {
    store::RequestOptions { tag, ..Default::default() }
}

/// Hands the refusals queued on this thread to the store, as the main window would. Returns how many.
fn deliver() -> usize {
    store::dispatch()
}

#[test]
fn a_call_without_a_connection_is_refused() {
    store_reset();
    let a = Answers::default();
    let slot: Slot = Some(store::call_with("sessions", Json::object(), 1000, tagged(3), answer_done(&a)));
    assert!(store::is_pending(&slot));
    assert_eq!(deliver(), 1);
    let a = a.borrow();
    assert_eq!(a.calls, 1);
    assert_eq!(a.tag, 3);
    assert!(!a.ok);
    assert_eq!(a.status, 403);
    assert_eq!(a.text, "Access denied: This token cannot perform that action.");
    assert_eq!(a.unexpected, a.text);
    assert!(!store::is_pending(&slot));
}

#[test]
fn a_call_the_token_cannot_make_never_reaches_the_network() {
    store_fake(Some("read"), &routes());
    let client = client();
    let stub = StubTransport::new();
    stub.state().fail = true;
    stub.state().fail_message = Some("the test has no network".into());
    client.set_transport(stub.clone());
    with_store(|s| s.client = Some(client.clone()));
    let a = Answers::default();
    let mut args = Json::object();
    args.set_str("sessionId", Some("s1"));
    args.set_str("text", Some("hi"));
    store::call_with("message", args, 1000, tagged(1), answer_done(&a)).detach();
    store::call_with("no_such_call", Json::Null, 1000, tagged(2), answer_done(&a)).detach();
    assert_eq!(deliver(), 2);
    assert_eq!(a.borrow().calls, 2);
    assert_eq!(a.borrow().status, 403);
    assert_eq!(stub.state().calls, 0);
    store_reset();
}

#[test]
fn transcription_and_uploads_are_refused_with_their_own_words() {
    store_fake(Some("read"), &routes());
    let a = Answers::default();
    store::transcribe(vec![1, 2, 3, 4], None, answer_done(&a)).detach();
    assert_eq!(deliver(), 1);
    assert_eq!(a.borrow().text, "Access denied: This token cannot transcribe voice notes.");
    store::upload("notes.txt", b"hello".to_vec(), answer_done(&a)).detach();
    assert_eq!(deliver(), 1);
    assert_eq!(a.borrow().text, "Access denied: This server does not take files with a message.");
    store::upload("", Vec::new(), answer_done(&a)).detach();
    assert_eq!(deliver(), 1);
    assert_eq!(a.borrow().calls, 3);
    store_reset();
}

#[test]
fn a_cancelled_request_is_never_answered() {
    store_reset();
    let a = Answers::default();
    let mut slot: Slot = Some(store::call_with("sessions", Json::Null, 1000, tagged(1), answer_done(&a)));
    slot.take();
    assert!(!store::is_pending(&slot));
    slot.take();
    assert_eq!(deliver(), 1);
    assert_eq!(a.borrow().calls, 0);
}

#[test]
fn a_new_request_in_the_slot_replaces_the_old_one() {
    store_reset();
    let a = Answers::default();
    let mut slot: Slot = Some(store::call_with("sessions", Json::Null, 1000, tagged(1), answer_done(&a)));
    let first = slot.replace(store::call_with("sessions", Json::Null, 1000, tagged(2), answer_done(&a)));
    // The slot's old request is cancelled as the new one takes its place (C request_new cancelled the slot).
    drop(first);
    assert!(store::is_pending(&slot));
    assert_eq!(deliver(), 2);
    assert_eq!(a.borrow().calls, 1);
    assert_eq!(a.borrow().tag, 2);
    assert!(!store::is_pending(&slot));
}

#[test]
fn request_error_helpers() {
    let mut req = Request { ok: true, ..Default::default() };
    assert_eq!(req.error_or_unexpected(), "The server returned an unexpected response.");
    assert_eq!(req.error_text(), "");
    req.ok = false;
    req.error = Some(ApiError::new(ApiErrorKind::Http, 429, None, 30.0));
    assert_eq!(req.error_or_unexpected(), "The server is rate limiting requests. Updates will resume after a delay.");
    let mut slot = Some("old".to_string());
    request_error_into(&mut slot, &req);
    assert_eq!(slot.as_deref(), Some("The server is rate limiting requests. Updates will resume after a delay."));
    request_write_error_into(&mut slot, &req);
    assert_eq!(slot.as_deref(), Some("The server is rate limiting requests. Updates will resume after a delay."));
    req.error = Some(ApiError::new(ApiErrorKind::Network, 0, Some("Connection reset"), -1.0));
    request_error_into(&mut slot, &req);
    assert_eq!(slot.as_deref(), Some("Connection reset"));
    request_write_error_into(&mut slot, &req);
    assert_eq!(slot.as_deref(), Some("Connection reset It may still have been saved; refresh before trying again."));
}

#[test]
fn only_a_refusal_leaves_the_outcome_known() {
    let mut req = Request { ok: true, ..Default::default() };
    assert!(!req.outcome_unknown());
    req.ok = false;
    req.error = Some(ApiError::new(ApiErrorKind::Http, 409, Some("Draining"), -1.0));
    assert!(!req.outcome_unknown());
    req.error = Some(ApiError::new(ApiErrorKind::Http, 503, None, -1.0));
    assert!(req.outcome_unknown());
    req.error = Some(ApiError::new(ApiErrorKind::Network, 0, Some("Connection reset"), -1.0));
    assert!(req.outcome_unknown());
}

#[test]
fn mcp_settings_require_admin_catalog_routes_and_the_same_account() {
    use crate::screens::HeaderInfo;
    use crate::screens::mcp_settings::{self, mcp_settings_supported};
    let mut routes = vec![
        route("GET", "/settings/mcp/servers", "admin"),
        route("POST", "/settings/mcp/servers", "admin"),
        route("PUT", "/settings/mcp/servers/{id}", "admin"),
        route("DELETE", "/settings/mcp/servers/{id}", "admin"),
        route("POST", "/settings/mcp/servers/{id}/connect", "admin"),
        route("POST", "/settings/mcp/servers/{id}/finish-sign-in", "admin"),
    ];
    let calls =
        ["settings_mcp_servers", "create_mcp_server", "update_mcp_server", "delete_mcp_server", "connect_mcp_server", "finish_mcp_sign_in"];
    for (p, permission) in ["read", "manage", "admin"].into_iter().enumerate() {
        store_fake(Some(permission), &routes);
        for call in calls {
            assert_eq!(mcp_settings_supported(call), p == 2, "{permission} {call}");
        }
    }
    // A mistakenly weakened catalog still cannot expose admin controls.
    routes[0].access = "read".into();
    store_fake(Some("manage"), &routes);
    assert!(!mcp_settings_supported(calls[0]));
    routes[0].access = "admin".into();
    store_fake(Some("admin"), &[]);
    for call in calls {
        assert!(!mcp_settings_supported(call));
    }
    store_fake(Some("admin"), &routes[..1]);
    assert!(mcp_settings_supported(calls[0]));
    assert!(!mcp_settings_supported(calls[4]));

    let (first, second) = (client(), client());
    store_fake(Some("admin"), &routes);
    with_store(|s| s.client = Some(first.clone()));
    let mut defaults = Json::parse_str(
        "{\"name\":\"test\",\"transport\":\"http\",\"url\":\"https://mcp.example\",\"args\":[],\"repos\":[],\"enabled\":true,\"oauthRedirect\":\"callback\"}",
    )
    .unwrap();
    let header = |screen: &crate::screens::ScreenRef| {
        let mut h = HeaderInfo::default();
        screen.with(|s, cx| s.header(cx, &mut h)).unwrap();
        h
    };
    let screen = mcp_settings::new(None, Some(&defaults));
    let h = header(&screen);
    assert_eq!(screen.id(), Some("settings-mcp:new"));
    assert_eq!(h.buttons.len(), 1);
    assert!(h.buttons[0].enabled);
    // Replaced connection invalidates the open form even with the same server and permission.
    with_store(|s| s.client = Some(second.clone()));
    assert_eq!(header(&screen).buttons.len(), 0);
    screen.with(|s, cx| s.visible(cx, false)).unwrap();
    screen.destroy();

    with_store(|s| s.client = Some(first.clone()));
    defaults.set_num("id", 1791403200000.0);
    let screen = mcp_settings::new(Some(&defaults), None);
    assert_eq!(screen.id(), Some("settings-mcp:1791403200000"));
    let h = header(&screen);
    assert_eq!(h.buttons.len(), 2);
    assert!(h.buttons[1].enabled);
    with_store(|s| s.device.permission = "manage".into());
    assert_eq!(header(&screen).buttons.len(), 0);
    screen.destroy();
    store_reset();
}

#[test]
fn cancelled_mcp_callbacks_are_discarded() {
    store_reset();
    let a = Answers::default();
    let args = Json::parse_str("{\"id\":1791403200000,\"url\":\"http://127.0.0.1/callback?code=private&state=private\"}").unwrap();
    let mut slot: Slot = Some(store::call("finish_mcp_sign_in", args, 60000, answer_done(&a)));
    slot.take();
    assert!(!store::is_pending(&slot));
    assert_eq!(deliver(), 1);
    assert_eq!(a.borrow().calls, 0);
}

#[test]
fn streams_check_capability_and_retain_their_client_through_cancellation() {
    store_reset();
    let refused = StoreStream::new("browser_stream", Json::object());
    assert_eq!(refused.err().map(|e| e.status), Some(403));
    let client = client();
    store_fake(Some("read"), &[route("GET", "/sessions/{id}/browser/stream", "read")]);
    with_store(|s| s.client = Some(client.clone()));
    assert_eq!(StoreStream::new("message", Json::object()).err().map(|e| e.status), Some(403));
    let mut args = Json::object();
    args.set_str("sessionId", Some("s1"));
    let stream = StoreStream::new("browser_stream", args).expect("the stream is allowed");
    // Navigation can release the store's client before the worker finishes.
    store_reset();
    drop(client);
    stream.cancel();
    let read = stream.read(&mut |_, _| {});
    assert_eq!(read.err().map(|e| e.kind), Some(ApiErrorKind::Cancelled));
}

// MARK: - Beyond the C suite: the completion machinery

#[test]
fn a_finalizer_sees_cancelled_requests_and_async_work_comes_back() {
    store_reset();
    let seen = Rc::new(RefCell::new(Vec::new()));
    let log = seen.clone();
    let options = store::RequestOptions {
        tag: 7,
        completed: Some(Box::new(move |req: &Request| log.borrow_mut().push(req.tag))),
        ..Default::default()
    };
    let handle = store::call_with("sessions", Json::Null, 0, options, |_| panic!("cancelled"));
    handle.cancel();
    assert!(!handle.pending());
    let came = Rc::new(RefCell::new(None));
    let into = came.clone();
    store::async_run(|| 6 * 7, move |v: i32| *into.borrow_mut() = Some(v));
    let deferred = Rc::new(RefCell::new(false));
    let flag = deferred.clone();
    store::defer(move || *flag.borrow_mut() = true);
    assert_eq!(store::dispatch_wait(1, 5000), 1);
    let end = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while came.borrow().is_none() && std::time::Instant::now() < end {
        store::dispatch();
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert_eq!(*seen.borrow(), [7]);
    assert_eq!(*came.borrow(), Some(42));
    assert!(*deferred.borrow());
    assert!(store::async_try_run(|| (), |()| {}));
    store::store_shutdown();
}
