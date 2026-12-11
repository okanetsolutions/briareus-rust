//! Port of app/store.c and app/store.h: the connection. One token, the server's route catalog, the saved-response
//! cache, and requests made on worker threads and answered on the UI thread.
//!
//! The store is per UI thread (C `g_store`; each test thread has its own): read and change it with [`with_store`].
//!
//! Request lifecycle: a screen checks [`supports`] and submits with [`call`], keeping the returned [`RequestHandle`]
//! in a slot (`Option<RequestHandle>`). The store checks the token's permission (a 403 without a network call when it
//! may not), runs `ApiClient::call` on a worker thread, and posts the result back to the UI thread, where the `done`
//! closure runs with the finished [`Request`]. Dropping the handle (or [`RequestHandle::cancel`]) cancels: `done` is
//! never called and the result is discarded, so a screen's pending requests die with it. Wrap `done` in
//! `cx.deliver(..)` so it reaches the screen only while it is alive.
//!
//! How completions come back: the `done` closures (not `Send`) stay in a table of this UI thread keyed by request id;
//! the worker sends `(id, Request)` through a channel this thread owns and wakes it with `WM_APP_REQUEST_DONE` (or
//! `WM_APP_ASYNC_DONE` for [`async_run`]) posted to `Store::hwnd` when one is set. [`dispatch`] (which the main
//! window's [`store_handle_message`] calls) drains the channel and runs the completions; tests call [`dispatch`] or
//! [`dispatch_wait`] themselves. A refusal is delivered the same way, never from inside the call that was refused.
//
// CONTRACT (app-foundation skeleton): the public items below are fixed; the internals are the port's.

use briareus_core::cache::DiskCache;
use briareus_core::credentials::{self, credentials_failure_text, credentials_read, credentials_remove, credentials_save};
use briareus_core::ssh_approval::SshApprovalQueue;
use briareus_core::api::{API_UPLOAD_LIMIT, ApiClient, ApiError, ApiErrorKind, ApiStreamCancel, ServerAddress, api_error_description, api_route};
use briareus_core::json::Json;
use briareus_core::models::{Connection, Device, Discovery, Route, discovery_voice_notes_off, routes_allow};
use briareus_core::ssh_settings::{ssh_secrets_scrub, wipe_string};
use std::any::Any;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::io::Read;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

pub const WM_APP_STORE_CHANGED: u32 = WM_APP + 1;
pub const WM_APP_REQUEST_DONE: u32 = WM_APP + 2;
pub const WM_APP_ASYNC_DONE: u32 = WM_APP + 3;

/// The connection's state (C `Store`). Domain fields that screens keep across navigation live here too, cleared with
/// the client.
#[derive(Default)]
pub struct Store {
    /// `None` until paired.
    pub client: Option<Arc<ApiClient>>,
    pub has_device: bool,
    pub device: Device,
    /// What the server lists in its OpenAPI document.
    pub routes: Vec<Route>,
    /// -1 from a server that predates voice notes, else 0 or 1.
    pub transcribes: i32,
    pub connecting: bool,
    pub connection_error: Option<String>,
    last_online: Option<i64>,
    offline_since: Option<i64>,
    /// The origin shown in the pairing field.
    pub server: Option<String>,
    /// The main window, told about changes (`WM_APP_STORE_CHANGED`) and woken for completions.
    pub hwnd: HWND,
    /// The app is in the foreground and not minimized.
    pub active: bool,
    /// The saved-response cache of this connection; shared with workers, which take a clone of the `Arc`.
    pub cache: Option<Arc<DiskCache>>,
    /// Memory-only SSH decision interlocks and shared cooldowns, one queue per device/project scope.
    pub ssh_approvals: Vec<SshApprovalQueue>,
    /// Last Slack approval count for the device id and permission that read it.
    pub slack_approval_count: Option<(String, String, usize)>,
    /// Inbox cooldown (GetTickCount64 ms) surviving navigation.
    pub mail_retry_until: u64,
    pub mail_failures: i32,
    /// Owned connection-scoped reply drafts and send interlocks.
    pub mail_replies: Vec<briareus_core::mail_reply::MailReply>,
    /// Smart home read cooldowns (epoch ms).
    pub home_retry_until: [f64; 4],
    pub status_detail_retry_until: f64,
    pub status_message_retry_until: f64,
    /// Device/route/session cooldowns and uncertain write interlocks.
    pub mail_wake_state: Json,
    /// Session/permission-scoped read deadlines.
    pub resources_retries: Json,
    /// Library cooldowns and uncertain write interlocks.
    pub prompt_state: Json,
    /// repo:session interlocks.
    pub status_uncertain: Json,
    /// An unresolved Smart home command outcome.
    pub home_uncertain: bool,
}

thread_local! {
    static STORE: RefCell<Store> = RefCell::new(Store::default());
    static RUNTIME: RefCell<Runtime> = RefCell::new(Runtime::new());
}

/// Reads or changes the store. Do not call the store's other functions from inside `f`.
pub fn with_store<R>(f: impl FnOnce(&mut Store) -> R) -> R {
    STORE.with(|s| f(&mut s.borrow_mut()))
}

/// A C string that may be NULL: the Rust store keeps "" where the C kept NULL.
fn opt(s: &str) -> Option<&str> {
    (!s.is_empty()).then_some(s)
}

fn notify() {
    let hwnd = with_store(|s| s.hwnd);
    if !hwnd.is_invalid() {
        // SAFETY: posting to a window handle is safe even if it has gone; the result is only a failure.
        unsafe {
            let _ = PostMessageW(Some(hwnd), WM_APP_STORE_CHANGED, WPARAM(0), LPARAM(0));
        }
    }
}

fn set_error(text: Option<&str>) {
    with_store(|s| s.connection_error = text.map(str::to_string));
}
fn set_error_from(e: &ApiError) {
    set_error(Some(&e.description()));
}

fn cache() -> Option<Arc<DiskCache>> {
    with_store(|s| s.cache.clone())
}

fn unix_now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

const OFFLINE_POLL_MS: i32 = 30000;

pub fn offline() -> bool {
    with_store(|s| s.offline_since.is_some())
}

pub fn offline_notice() -> Option<String> {
    let since = with_store(|s| s.offline_since)?;
    Some(format!("Offline: showing what was saved since {}", crate::theme::format_event_time(since)))
}

fn connection_result(client: &Arc<ApiClient>, ok: bool, error: Option<&ApiError>) {
    let changed = with_store(|s| {
        if !s.has_device || !s.client.as_ref().is_some_and(|current| Arc::ptr_eq(current, client)) {
            return false;
        }
        if ok {
            s.last_online = Some(unix_now());
            s.offline_since.take().is_some()
        } else if s.offline_since.is_none() && error.is_some_and(|e| e.kind == ApiErrorKind::Network) {
            s.offline_since = Some(s.last_online.unwrap_or_else(unix_now));
            true
        } else {
            false
        }
    });
    if changed {
        notify();
    }
}

/// Forgets the client and everything scoped to it.
fn drop_client() {
    crate::attach_list::attach_lists_disconnect();
    crate::image_cache::reset();
    let client = with_store(|s| {
        s.status_detail_retry_until = 0.0;
        s.status_message_retry_until = 0.0;
        s.mail_wake_state = Json::Null;
        s.ssh_approvals.clear();
        s.slack_approval_count = None;
        s.resources_retries = Json::Null;
        s.prompt_state = Json::Null;
        s.status_uncertain = Json::Null;
        s.home_uncertain = false;
        s.home_retry_until = [0.0; 4];
        s.mail_replies.clear();
        s.mail_retry_until = 0;
        s.mail_failures = 0;
        s.has_device = false;
        s.last_online = None;
        s.offline_since = None;
        s.device = Device::default();
        s.routes.clear();
        s.transcribes = -1;
        s.client.take()
    });
    // Released outside the borrow: the last reference closes its WinHTTP session.
    drop(client);
}

fn adopt(device: &Device, routes: &[Route], transcribe: i32) {
    with_store(|s| {
        s.device = device.clone();
        s.has_device = true;
        s.routes = routes.to_vec();
        s.transcribes = transcribe;
    });
}

fn save_connection(device: &Device, routes: &[Route], transcribe: i32) {
    let c = Connection { device: device.clone(), routes: routes.to_vec(), transcribe };
    if let Some(cache) = cache() {
        cache.store(&c.to_json(), "connection");
    }
}

fn cache_remove_all() {
    if let Some(cache) = cache() {
        cache.remove_all();
    }
}

/// `%LOCALAPPDATA%\Okanet\Briareus\Responses` (`.\...` when the folder cannot be found).
fn responses_directory() -> String {
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{FOLDERID_LocalAppData, KF_FLAG_DEFAULT, SHGetKnownFolderPath};
    // SAFETY: SHGetKnownFolderPath returns a CoTaskMem string that is read once and freed here.
    let base = unsafe {
        match SHGetKnownFolderPath(&FOLDERID_LocalAppData, KF_FLAG_DEFAULT, None) {
            Ok(p) => {
                let s = p.to_string().ok();
                CoTaskMemFree(Some(p.0 as *const _));
                s
            }
            Err(_) => None,
        }
    };
    format!("{}\\Okanet\\Briareus\\Responses", base.as_deref().unwrap_or("."))
}

/// Starts this thread's store for `main_window`: the response cache and the saved origin.
pub fn store_init(main_window: HWND) {
    let directory = responses_directory();
    let server = credentials::settings_read_origin().unwrap_or_default();
    with_store(|s| {
        *s = Store::default();
        s.hwnd = main_window;
        s.transcribes = -1;
        s.active = true;
        s.cache = Some(Arc::new(DiskCache::new(directory)));
        s.server = Some(server);
    });
}
/// Waits for cache work, drops the client and the queued completions.
pub fn store_shutdown() {
    // A repository index still being written or read finishes first: the cache goes next.
    let jobs = RUNTIME.with(|r| r.borrow().cache_jobs.clone());
    while jobs.load(Ordering::SeqCst) > 0 {
        std::thread::sleep(Duration::from_millis(10));
    }
    drop_client();
    with_store(|s| {
        s.cache = None;
        s.server = None;
        s.connection_error = None;
    });
    // Completions still queued would reach screens that are going away.
    let dropped = RUNTIME.with(|r| {
        let mut r = r.borrow_mut();
        let requests = std::mem::take(&mut r.requests);
        let asyncs = std::mem::take(&mut r.asyncs);
        let deferred = std::mem::take(&mut r.deferred);
        let arrived: Vec<Arrival> = r.rx.try_iter().collect();
        (requests, asyncs, deferred, arrived)
    });
    drop(dropped);
}
pub fn connected() -> bool {
    with_store(|s| s.client.is_some())
}
/// Whether a retained client and its device scope still describe the current connection.
pub fn connection_matches(client: &Arc<ApiClient>, device: Option<&str>, permission: Option<&str>) -> bool {
    with_store(|s| {
        s.client.as_ref().is_some_and(|c| Arc::ptr_eq(c, client))
            && device == opt(&s.device.id)
            && permission == opt(&s.device.permission)
    })
}
pub fn can_manage() -> bool {
    with_store(|s| s.has_device && s.device.can_manage())
}
/// The microphone shows for any device allowed to write the message a note becomes.
pub fn can_transcribe() -> bool {
    can_manage()
}
/// Whether the server has the route a call is made on and this token may call it.
pub fn supports(call: &str) -> bool {
    let Some(route) = api_route(call) else { return false };
    with_store(|s| s.has_device && routes_allow(&s.routes, route.method, route.path, opt(&s.device.permission)))
}
/// Whether the server's catalog has `call` at all, whatever this token may do with it.
pub fn lists(call: &str) -> bool {
    let Some(route) = api_route(call) else { return false };
    // Admin ranks highest, so this asks only whether the route is there.
    with_store(|s| s.has_device && routes_allow(&s.routes, route.method, route.path, Some("admin")))
}
/// Files can go with a message: the server takes uploads and messages, and this token may write.
pub fn supports_attachments() -> bool {
    supports_attachments_on("message")
}
/// The same for the call the files go with: `message`, or `start_session` for a session's first prompt.
pub fn supports_attachments_on(call: &str) -> bool {
    can_manage() && supports("upload") && supports(call)
}

// MARK: - Pairing

/// A pairing, or the confirmation of a saved connection (C `PairJob`).
struct PairJob {
    client: Arc<ApiClient>,
    address: ServerAddress,
    token: String,
    /// A saved connection being confirmed rather than a new pairing.
    saved: Option<Connection>,
}

impl Drop for PairJob {
    fn drop(&mut self) {
        wipe_string(&mut self.token);
    }
}

fn pair_work(client: &ApiClient) -> Result<(Discovery, Vec<Route>), ApiError> {
    let discovery = client.discovery()?;
    let routes = client.catalog()?;
    Ok((discovery, routes))
}

fn same_repos(a: &Device, b: &Device) -> bool {
    a.repos.len() == b.repos.len() && a.repos.iter().all(|r| b.repos.contains(r))
}

fn pair_done(job: PairJob, result: Result<(Discovery, Vec<Route>), ApiError>) {
    if let Some(saved) = &job.saved {
        let current = with_store(|s| s.client.as_ref().is_some_and(|c| Arc::ptr_eq(c, &job.client)));
        if current {
            match result {
                Ok((discovery, routes)) => {
                    // Saved screens may hold projects this device can no longer read.
                    if discovery.device.id != saved.device.id || !same_repos(&discovery.device, &saved.device) {
                        cache_remove_all();
                    }
                    adopt(&discovery.device, &routes, discovery.transcribe);
                    save_connection(&discovery.device, &routes, discovery.transcribe);
                    connection_result(&job.client, true, None);
                    notify();
                }
                Err(e) if e.unauthorized() => invalidate_credentials(&e),
                Err(e) if e.kind == ApiErrorKind::IncompatibleVersion => {
                    drop_client();
                    set_error_from(&e);
                    notify();
                }
                // Keep the saved connection when the server is out of reach.
                Err(e) => connection_result(&job.client, false, Some(&e)),
            }
        }
        return;
    }
    with_store(|s| s.connecting = false);
    let (discovery, routes) = match result {
        Ok(found) => found,
        Err(e) => {
            set_error_from(&e);
            notify();
            return;
        }
    };
    if !credentials_save(&job.token, &job.address.origin) {
        set_error(Some(credentials_failure_text()));
        notify();
        return;
    }
    with_store(|s| s.server = Some(job.address.origin.clone()));
    credentials::settings_write_origin(&job.address.origin);
    let previous = cache().and_then(|c| c.value("connection")).and_then(|j| Connection::parse(&j));
    if previous.is_none_or(|p| p.device.id != discovery.device.id) {
        cache_remove_all();
    }
    save_connection(&discovery.device, &routes, discovery.transcribe);
    drop_client();
    adopt(&discovery.device, &routes, discovery.transcribe);
    let client = job.client.clone();
    with_store(|s| {
        s.client = Some(client);
        s.last_online = Some(unix_now());
    });
    set_error(None);
    notify();
}

fn start_pairing(job: PairJob) {
    let client = job.client.clone();
    async_run(move || pair_work(&client), move |result| pair_done(job, result));
}

/// A device that paired before opens on what it saved; the server confirms the token meanwhile.
pub fn restore() {
    let (has_client, server) = with_store(|s| (s.client.is_some(), s.server.clone().unwrap_or_default()));
    if has_client || server.is_empty() {
        return;
    }
    let Some(address) = ServerAddress::parse(&server) else { return };
    let mut token = match credentials_read(&address.origin) {
        Ok(Some(token)) => token,
        Ok(None) => return,
        Err(_) => {
            set_error(Some(credentials_failure_text()));
            notify();
            return;
        }
    };
    if let Some(cache) = cache() {
        cache.prune(30.0 * 86400.0, unix_now());
    }
    let saved = cache().and_then(|c| c.value("connection")).and_then(|j| Connection::parse(&j));
    if let Some(saved) = saved {
        let client = match ApiClient::new(&address, &token) {
            Ok(client) => Arc::new(client),
            Err(e) => {
                set_error_from(&e);
                wipe_string(&mut token);
                notify();
                return;
            }
        };
        adopt(&saved.device, &saved.routes, saved.transcribe);
        let retained = client.clone();
        with_store(|s| s.client = Some(retained));
        notify();
        start_pairing(PairJob { client, address, token: token.clone(), saved: Some(saved) });
    } else {
        connect(&server, &token);
    }
    wipe_string(&mut token);
}
/// Pairs: discovery and the catalog on a worker, then the token goes to Credential Manager and the store notifies.
pub fn connect(server: &str, token: &str) {
    if with_store(|s| s.connecting) {
        return;
    }
    with_store(|s| s.connecting = true);
    set_error(None);
    notify();
    let Some(address) = ServerAddress::parse(server) else {
        set_error_from(&ApiError::of(ApiErrorKind::InvalidAddress));
        with_store(|s| s.connecting = false);
        notify();
        return;
    };
    let token = briareus_core::strutil::trim(token).to_string();
    let client = match ApiClient::new(&address, &token) {
        Ok(client) => Arc::new(client),
        Err(e) => {
            set_error_from(&e);
            with_store(|s| s.connecting = false);
            notify();
            return;
        }
    };
    start_pairing(PairJob { client, address, token, saved: None });
}
/// Starts server-side revocation before sign-out drops the client.
pub(crate) fn revoke_token() {
    call_background("revoke_token", Json::Null, 0, |req| {
        if !req.ok
            && !req.error.as_ref().is_some_and(ApiError::unauthorized)
            && with_store(|s| s.client.is_none() && s.connection_error.is_none())
        {
            set_error(Some(
                "You signed out of this computer. The device token may still be valid on the server. Ask your server admin to revoke it.",
            ));
            notify();
        }
    }).detach();
}

/// Removes local credentials and saved conversations only.
pub fn forget(notice: Option<&str>) {
    let server = with_store(|s| s.server.clone().unwrap_or_default());
    if let Some(address) = ServerAddress::parse(&server) {
        credentials_remove(&address.origin);
    }
    drop_client();
    set_error(notice);
    cache_remove_all();
    // Tests clear their own credentials without changing the Windows user's saved server.
    #[cfg(not(test))]
    credentials::settings_remove_origin();
    with_store(|s| s.server = Some(String::new()));
    notify();
}
/// Asks the server again before refusing voice notes; `done` gets `None` when they work, else what is missing.
pub fn voice_notes_off(done: impl FnOnce(Option<String>) + 'static) {
    let (transcribes, client) = with_store(|s| (s.transcribes, s.client.clone()));
    let Some(client) = client.filter(|_| transcribes != 1) else {
        done(discovery_voice_notes_off(transcribes).map(str::to_string));
        return;
    };
    let worker = client.clone();
    async_run(
        move || worker.discovery(),
        move |result: Result<Discovery, ApiError>| {
            let current = with_store(|s| s.client.as_ref().is_some_and(|c| Arc::ptr_eq(c, &client)));
            if !current {
                done(None);
                return;
            }
            match result {
                Ok(discovery) => {
                    let routes = with_store(|s| {
                        s.transcribes = discovery.transcribe;
                        s.routes.clone()
                    });
                    save_connection(&discovery.device, &routes, discovery.transcribe);
                    done(discovery_voice_notes_off(discovery.transcribe).map(str::to_string));
                }
                Err(e) if e.unauthorized() => {
                    invalidate_credentials(&e);
                    done(None);
                }
                Err(e) => done(Some(format!("The server could not be asked about voice notes: {}", e.description()))),
            }
        },
    );
}
/// Handles a 401 from any request: the token was revoked or expired.
pub fn invalidate_credentials(error: &ApiError) {
    drop_client();
    cache_remove_all();
    // Keep the origin so a replacement token is easy to enter. A failed deletion is reported.
    let server = with_store(|s| s.server.clone().unwrap_or_default());
    let removed = ServerAddress::parse(&server).is_none_or(|a| credentials_remove(&a.origin));
    if removed {
        set_error_from(error);
    } else {
        set_error(Some(credentials_failure_text()));
    }
    notify();
}

// MARK: - Requests

/// A finished request, handed to its `done` closure (C `Request`).
#[derive(Debug, Default)]
pub struct Request {
    /// The call's name, as `api_route` knows it ("transcribe" and "upload" for those).
    pub operation: String,
    pub args: Json,
    pub timeout_ms: i32,
    /// The answer of a call.
    pub result: Option<Json>,
    /// A transcription's text, or an upload's id.
    pub text: Option<String>,
    /// The body of a binary download.
    pub bytes: Option<Vec<u8>>,
    /// Why it failed; `None` on success.
    pub error: Option<ApiError>,
    pub ok: bool,
    /// The caller's own tag and argument, carried through.
    pub tag: i32,
    pub arg: isize,
    /// Set by a completion finalizer ([`RequestOptions::completed`]) that applied its own connection/device auth
    /// scope to a 401, so the store does not invalidate the credentials again.
    pub auth_checked: Cell<bool>,
}

impl Request {
    /// The user-facing text of a failed request ("" when it succeeded).
    pub fn error_text(&self) -> String {
        api_error_description(self.error.as_ref())
    }
    /// Whether a failed request may still have done its work: anything but a refusal (a 4xx), which changed nothing.
    pub fn outcome_unknown(&self) -> bool {
        !self.ok && !self.error.as_ref().is_some_and(ApiError::is_refusal)
    }
    /// The error text, or "unexpected response" for a request that succeeded with an answer the caller could not read.
    pub fn error_or_unexpected(&self) -> String {
        if self.ok { "The server returned an unexpected response.".to_string() } else { self.error_text() }
    }
}

/// Replaces the string in `slot` with the request's error text.
pub fn request_error_into(slot: &mut Option<String>, req: &Request) {
    *slot = Some(req.error_text());
}
/// Replaces the string with a failed write's error, including advice for an uncertain outcome.
pub fn request_write_error_into(slot: &mut Option<String>, req: &Request) {
    let mut text = req.error_text();
    if req.outcome_unknown() {
        text.push_str(" It may still have been saved; refresh before trying again.");
    }
    *slot = Some(text);
}

/// What a handle and its pending entry share (UI thread only).
#[derive(Default)]
struct HandleState {
    cancelled: Cell<bool>,
    finished: Cell<bool>,
    /// An upload's worker stops when the request is cancelled.
    transfer_cancel: Option<Arc<ApiStreamCancel>>,
}

/// A pending request. Dropping it cancels the request (C `request_cancel(&slot)`): keep it in the owner's slot.
#[must_use = "dropping a RequestHandle cancels the request; keep it in a slot or call detach()"]
pub struct RequestHandle {
    state: Rc<HandleState>,
    detached: bool,
}

impl RequestHandle {
    /// True until `done` ran or the request was cancelled.
    pub fn pending(&self) -> bool {
        !self.state.cancelled.get() && !self.state.finished.get()
    }
    /// Cancels now: `done` will not run (an independent finalizer still does).
    pub fn cancel(&self) {
        if self.state.finished.get() || self.state.cancelled.replace(true) {
            return;
        }
        if let Some(cancel) = &self.state.transfer_cancel {
            cancel.cancel();
        }
    }
    /// Lets the request finish without an owner slot (C passed a NULL slot).
    pub fn detach(self) {
        let mut this = self;
        this.detached = true;
    }
}

impl Drop for RequestHandle {
    fn drop(&mut self) {
        if !self.detached {
            self.cancel();
        }
    }
}

impl std::fmt::Debug for RequestHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RequestHandle").field("pending", &self.pending()).finish_non_exhaustive()
    }
}

/// A request slot (C `Request *`), as screens keep them.
pub type Slot = Option<RequestHandle>;
/// Whether the slot holds a pending request.
pub fn is_pending(slot: &Slot) -> bool {
    slot.as_ref().is_some_and(RequestHandle::pending)
}

/// A UI-thread finalizer that sees every finished or cancelled request.
pub type Finalizer = Box<dyn FnOnce(&Request)>;

/// What a request carries besides its call, all optional (C's `tag`, the completion finalizer).
#[derive(Default)]
pub struct RequestOptions {
    pub tag: i32,
    pub arg: isize,
    /// A failed worker start completes quietly as an error instead of calling the transport on the UI thread.
    pub background: bool,
    /// A UI-thread finalizer that runs even after cancellation (C `completed`).
    pub completed: Option<Finalizer>,
}

type Done = Box<dyn FnOnce(Request)>;
type AsyncDone = Box<dyn FnOnce(Box<dyn Any + Send>)>;

/// A submitted request's UI-thread half: what runs when its answer arrives.
struct Pending {
    done: Option<Done>,
    completed: Option<Finalizer>,
    state: Rc<HandleState>,
    /// The client the request went out on, to tell a 401 of the current connection from a stale one.
    client: Option<Arc<ApiClient>>,
}

/// What a worker hands back to the UI thread.
enum Arrival {
    Request(u64, Box<Request>),
    Async(u64, Box<dyn Any + Send>),
}

/// The completion machinery of one UI thread.
struct Runtime {
    tx: Sender<Arrival>,
    rx: Receiver<Arrival>,
    requests: HashMap<u64, Pending>,
    asyncs: HashMap<u64, AsyncDone>,
    deferred: VecDeque<Box<dyn FnOnce()>>,
    next_id: u64,
    /// `async_run_cache` work queued or running (C `cache_jobs`).
    cache_jobs: Arc<AtomicUsize>,
}

impl Runtime {
    fn new() -> Runtime {
        let (tx, rx) = channel();
        Runtime {
            tx,
            rx,
            requests: HashMap::new(),
            asyncs: HashMap::new(),
            deferred: VecDeque::new(),
            next_id: 1,
            cache_jobs: Arc::new(AtomicUsize::new(0)),
        }
    }
    fn id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }
}

/// Sends a completion to the UI thread that owns the channel and wakes it. `Send`, for workers.
struct Waker {
    tx: Sender<Arrival>,
    /// `Store::hwnd` as an address (0 for none), since a window handle is not `Send`.
    hwnd: usize,
}

impl Waker {
    fn current() -> Waker {
        let tx = RUNTIME.with(|r| r.borrow().tx.clone());
        let hwnd = with_store(|s| s.hwnd.0 as usize);
        Waker { tx, hwnd }
    }
    fn send(&self, arrival: Arrival, message: u32) {
        // A UI thread that has gone has no one to tell.
        let _ = self.tx.send(arrival);
        if self.hwnd != 0 {
            // SAFETY: posting to a window handle is safe even if it has gone; the result is only a failure.
            unsafe {
                let _ = PostMessageW(Some(HWND(self.hwnd as *mut _)), message, WPARAM(0), LPARAM(0));
            }
        }
    }
}

/// Runs `run(payload)` on a new worker thread, or hands `payload` back when no thread could start.
fn spawn_with<P: Send + 'static>(payload: P, run: impl FnOnce(P) + Send + 'static) -> Result<(), P> {
    let slot = Arc::new(Mutex::new(Some(payload)));
    let theirs = slot.clone();
    let started = std::thread::Builder::new().spawn(move || {
        let payload = theirs.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(payload) = payload {
            run(payload);
        }
    });
    match started {
        Ok(_) => Ok(()),
        // The thread never ran, so the payload is still in the slot.
        Err(_) => slot.lock().unwrap_or_else(|e| e.into_inner()).take().map_or(Ok(()), Err),
    }
}

/// The network part of a request, kept apart from `Request` (C's audio/file fields).
enum Work {
    Call,
    Archive(Arc<ApiStreamCancel>),
    Transcribe { audio: Vec<u8>, content_type: String },
    Upload { name: String, bytes: Vec<u8>, cancel: Arc<ApiStreamCancel> },
    PublishFile { path: PathBuf, cancel: Arc<ApiStreamCancel> },
}

fn scrub_secrets(req: &mut Request) {
    match req.operation.as_str() {
        "create_ssh_server" | "update_ssh_server" => ssh_secrets_scrub(&mut req.args),
        briareus_core::slack::CREATE_WORKSPACE | briareus_core::slack::UPDATE_WORKSPACE => {
            briareus_core::slack::scrub_workspace_secrets(&mut req.args);
        }
        _ => {}
    }
}

/// C `request_thread`: performs the request on `client`.
fn perform(mut req: Request, work: Work, client: &ApiClient) -> Request {
    let outcome = match work {
        Work::Call if matches!(req.operation.as_str(), "sessionsBrowserScreenshot" | "videosGet") => {
            client.preview_file(&req.operation, std::mem::take(&mut req.args)).map(|bytes| req.bytes = Some(bytes))
        }
        Work::Archive(cancel) => client.repo_archive(&req.args, &cancel).map(|bytes| req.bytes = Some(bytes)),
        Work::Call if req.operation == "whatsapp_media" => {
            client.whatsapp_media(std::mem::take(&mut req.args)).map(|bytes| req.bytes = Some(bytes))
        }
        Work::Call => {
            let result = client.call(&req.operation, &req.args, req.timeout_ms);
            // The body may hold a password, which no completion reads back.
            scrub_secrets(&mut req);
            scrub_request_token(&mut req);
            result.map(|j| req.result = Some(j))
        }
        Work::Transcribe { audio, content_type } => client.transcribe(&audio, Some(&content_type)).map(|t| req.text = Some(t)),
        Work::Upload { name, bytes, cancel } => {
            client.upload_cancellable(Some(&name), &bytes, Some(&cancel)).map(|t| req.text = Some(t))
        }
        Work::PublishFile { path, cancel } => {
            let mut bytes = Vec::new();
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            std::fs::File::open(&path)
                .and_then(|file| file.take(API_UPLOAD_LIMIT as u64 + 1).read_to_end(&mut bytes))
                .map_err(|error| ApiError::new(ApiErrorKind::Http, 400, Some(&format!("Could not read {name}: {error}")), -1.0))
                .and_then(|_| client.publish_session_file(req.args.get("id").str_or(""), &name, &bytes, Some(&cancel)))
                .map(|result| req.result = Some(result))
        }
    };
    match outcome {
        Ok(()) => req.ok = true,
        Err(e) => req.error = Some(e),
    }
    req
}

fn register(pending: Pending) -> u64 {
    RUNTIME.with(|r| {
        let mut r = r.borrow_mut();
        let id = r.id();
        r.requests.insert(id, pending);
        id
    })
}

/// Creates the request's two halves: the pending entry and the caller's handle.
fn request_new(done: Done, options: RequestOptions, transfer_cancel: Option<Arc<ApiStreamCancel>>) -> (Pending, RequestHandle) {
    let state = Rc::new(HandleState { transfer_cancel, ..Default::default() });
    let pending = Pending { done: Some(done), completed: options.completed, state: state.clone(), client: None };
    (pending, RequestHandle { state, detached: false })
}

/// C `request_refuse`: a 403 delivered through the queue, as an answer would be.
fn request_refuse(id: u64, mut req: Request, message: &str) {
    scrub_secrets(&mut req);
    scrub_request_token(&mut req);
    req.ok = false;
    req.error = Some(ApiError::new(ApiErrorKind::Http, 403, Some(message), -1.0));
    Waker::current().send(Arrival::Request(id, Box::new(req)), WM_APP_REQUEST_DONE);
}

fn scrub_request_token(req: &mut Request) {
    if matches!(req.operation.as_str(), "set_me_github" | "set_me_home_assistant" | "create_envoyer_account" | "update_envoyer_account")
        && let Some(Json::String(mut token)) = req.args.remove("token")
    {
        wipe_string(&mut token);
    }
}

/// C `request_start`: the request goes to a worker on the current client.
fn request_start(mut pending: Pending, req: Request, work: Work, worker_required: bool) {
    let Some(client) = with_store(|s| s.client.clone()) else { return };
    pending.client = Some(client.clone());
    let id = register(pending);
    let waker = Waker::current();
    let upload = matches!(work, Work::Upload { .. } | Work::PublishFile { .. });
    let payload = (req, work, client, waker);
    crate::trace!("request {id} {} start", payload.0.operation);
    let refused = spawn_with(payload, move |(req, work, client, waker)| {
        let net = std::time::Instant::now();
        let req = perform(req, work, &client);
        crate::trace!("request {id} {} network {:.1} ms ok={}", req.operation, net.elapsed().as_secs_f64() * 1000.0, req.ok);
        waker.send(Arrival::Request(id, Box::new(req)), WM_APP_REQUEST_DONE);
    });
    if let Err((req, work, client, waker)) = refused {
        if worker_required {
            request_refuse(id, req, "The read worker could not be started.");
        } else if upload {
            request_refuse(id, req, "The upload worker could not be started.");
        } else {
            let req = perform(req, work, &client);
            waker.send(Arrival::Request(id, Box::new(req)), WM_APP_REQUEST_DONE);
        }
    }
}

/// Makes a call (`ApiClient::call`) on a worker thread; `done` runs on the UI thread unless the request is cancelled
/// first. A token that cannot make the call gets a 403 without a network call. 0 `timeout_ms` keeps the default.
pub fn call(operation: &str, args: Json, timeout_ms: i32, done: impl FnOnce(Request) + 'static) -> RequestHandle {
    call_with(operation, args, timeout_ms, RequestOptions::default(), done)
}
/// [`call`] with a tag, a finalizer or background scheduling.
pub fn call_with(operation: &str, args: Json, timeout_ms: i32, options: RequestOptions, done: impl FnOnce(Request) + 'static) -> RequestHandle {
    let background = options.background;
    let req = Request { operation: operation.to_string(), args, timeout_ms, tag: options.tag, arg: options.arg, ..Default::default() };
    let (pending, handle) = request_new(Box::new(done), options, None);
    if !connected() || !supports(operation) {
        let id = register(pending);
        request_refuse(id, req, "This token cannot perform that action.");
        return handle;
    }
    request_start(pending, req, Work::Call, background);
    handle
}
/// [`call`] where a failed worker start completes quietly as an error without calling the transport.
pub fn call_background(operation: &str, args: Json, timeout_ms: i32, done: impl FnOnce(Request) + 'static) -> RequestHandle {
    call_with(operation, args, timeout_ms, RequestOptions { background: true, ..Default::default() }, done)
}
/// Downloads the archive on a worker and cancels the transfer when its owner goes away.
pub fn repo_archive(repo: &str, git_ref: &str, done: impl FnOnce(Request) + 'static) -> RequestHandle {
    let mut args = Json::object();
    args.set_str("repo", Some(repo));
    args.set_str("ref", Some(git_ref));
    let req = Request { operation: "repo_archive".to_string(), args, ..Default::default() };
    let cancel = Arc::new(ApiStreamCancel::new());
    let (pending, handle) = request_new(Box::new(done), RequestOptions::default(), Some(cancel.clone()));
    if !connected() || !supports("repo_archive") {
        let id = register(pending);
        request_refuse(id, req, "This token cannot download repository archives.");
    } else {
        request_start(pending, req, Work::Archive(cancel), true);
    }
    handle
}

/// Transcribes a voice note; the answer's `text` is what was said.
pub fn transcribe(audio: Vec<u8>, content_type: Option<&str>, done: impl FnOnce(Request) + 'static) -> RequestHandle {
    let req = Request { operation: "transcribe".to_string(), ..Default::default() };
    let (pending, handle) = request_new(Box::new(done), RequestOptions::default(), None);
    if !connected() || !can_transcribe() {
        let id = register(pending);
        request_refuse(id, req, "This token cannot transcribe voice notes.");
        return handle;
    }
    let content_type = content_type.unwrap_or("audio/mp4").to_string();
    request_start(pending, req, Work::Transcribe { audio, content_type }, false);
    handle
}
/// Stores a file on the server for the next message; the answer's `text` is the id to send.
pub fn upload(name: &str, bytes: Vec<u8>, done: impl FnOnce(Request) + 'static) -> RequestHandle {
    upload_with(name, bytes, RequestOptions::default(), done)
}
/// [`upload`] with a tag or a finalizer that runs even after cancellation (C `r->completed`).
pub fn upload_with(name: &str, bytes: Vec<u8>, options: RequestOptions, done: impl FnOnce(Request) + 'static) -> RequestHandle {
    let req = Request { operation: "upload".to_string(), tag: options.tag, arg: options.arg, ..Default::default() };
    let cancel = Arc::new(ApiStreamCancel::new());
    let (pending, handle) = request_new(Box::new(done), options, Some(cancel.clone()));
    if !connected() || !can_manage() || !supports("upload") {
        let id = register(pending);
        request_refuse(id, req, "This server does not take files with a message.");
        return handle;
    }
    let name = if name.is_empty() { "file" } else { name }.to_string();
    request_start(pending, req, Work::Upload { name, bytes, cancel }, false);
    handle
}

/// Reads a file on the upload worker and publishes it as a session download.
pub fn publish_session_file(session_id: &str, path: PathBuf, done: impl FnOnce(Request) + 'static) -> RequestHandle {
    let operation = "session-filesPublish";
    let mut args = Json::object();
    args.set_str("id", Some(session_id));
    let req = Request { operation: operation.to_string(), args, ..Default::default() };
    let cancel = Arc::new(ApiStreamCancel::new());
    let (pending, handle) = request_new(Box::new(done), RequestOptions::default(), Some(cancel.clone()));
    if !connected() || !can_manage() || !supports(operation) {
        let id = register(pending);
        request_refuse(id, req, "This token cannot publish session files.");
        return handle;
    }
    request_start(pending, req, Work::PublishFile { path, cancel }, false);
    handle
}

/// A server-sent event stream (C `StoreStream`). Create on the UI thread; read on a worker; cancel from anywhere.
pub struct StoreStream {
    client: Arc<ApiClient>,
    operation: String,
    args: Json,
    cancel: ApiStreamCancel,
}

impl StoreStream {
    /// Checks capability on the UI thread and retains the current client.
    pub fn new(operation: &str, args: Json) -> Result<Arc<StoreStream>, ApiError> {
        let client = with_store(|s| s.client.clone()).filter(|_| supports(operation));
        let Some(client) = client else {
            return Err(ApiError::new(ApiErrorKind::Http, 403, Some("This token cannot perform that action."), -1.0));
        };
        Ok(Arc::new(StoreStream { client, operation: operation.to_string(), args, cancel: ApiStreamCancel::new() }))
    }
    /// Reads on the calling worker thread until the server ends it, it fails, or it is cancelled; `emit(event, data)`
    /// must not touch controls.
    pub fn read(&self, emit: &mut dyn FnMut(&str, &[u8])) -> Result<(), ApiError> {
        self.read_with_open(&mut || {}, emit)
    }
    pub fn read_with_open(&self, opened: &mut dyn FnMut(), emit: &mut dyn FnMut(&str, &[u8])) -> Result<(), ApiError> {
        self.client.stream(&self.operation, &self.args, &self.cancel, opened, emit)
    }
    /// Reports a failed stream to the connection's UI thread.
    pub fn report_failure(&self, error: &ApiError) {
        connection_result(&self.client, false, Some(error));
    }
    /// Stops a current or future read; may be called from another thread.
    pub fn cancel(&self) {
        self.cancel.cancel();
    }
}

// MARK: - Background work

/// The work and completion of a job no worker could start, handed back.
type Unstarted<W, T> = (W, Box<dyn FnOnce(T)>);

/// Queues `work` on a worker with `done` waiting on this thread; the work comes back when no worker could start.
fn async_try_queue<T: Send + 'static, W: FnOnce() -> T + Send + 'static>(
    work: W,
    done: impl FnOnce(T) + 'static,
    cache: bool,
) -> Result<(), Unstarted<W, T>> {
    let (id, jobs) = RUNTIME.with(|r| {
        let mut r = r.borrow_mut();
        let id = r.id();
        (id, r.cache_jobs.clone())
    });
    let waker = Waker::current();
    if cache {
        jobs.fetch_add(1, Ordering::SeqCst);
    }
    let worker_jobs = jobs.clone();
    match spawn_with(work, move |work| {
        let value = work();
        waker.send(Arrival::Async(id, Box::new(value)), WM_APP_ASYNC_DONE);
        if cache {
            worker_jobs.fetch_sub(1, Ordering::SeqCst);
        }
    }) {
        Ok(()) => {
            let done: AsyncDone = Box::new(move |value: Box<dyn Any + Send>| {
                if let Ok(value) = value.downcast::<T>() {
                    done(*value);
                }
            });
            RUNTIME.with(|r| r.borrow_mut().asyncs.insert(id, done));
            Ok(())
        }
        Err(work) => {
            if cache {
                jobs.fetch_sub(1, Ordering::SeqCst);
            }
            Err((work, Box::new(done)))
        }
    }
}

/// Runs `work` on a worker thread and `done(result)` on the UI thread.
pub fn async_run<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static, done: impl FnOnce(T) + 'static) {
    if let Err((work, done)) = async_try_queue(work, done, false) {
        done(work());
    }
}
/// Never executes `work` on the UI thread; false (nothing run) when no worker could start.
pub fn async_try_run<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static, done: impl FnOnce(T) + 'static) -> bool {
    async_try_queue(work, done, false).is_ok()
}
/// The same for work on the store's cache: `store_shutdown` waits for it.
pub fn async_run_cache<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static, done: impl FnOnce(T) + 'static) {
    if let Err((work, done)) = async_try_queue(work, done, true) {
        done(work());
    }
}
/// Runs `f` on the UI thread later, from the message loop (or the next [`dispatch`]).
pub fn defer(f: impl FnOnce() + 'static) {
    RUNTIME.with(|r| r.borrow_mut().deferred.push_back(Box::new(f)));
    let hwnd = with_store(|s| s.hwnd);
    if !hwnd.is_invalid() {
        // SAFETY: posting to a window handle is safe even if it has gone; the result is only a failure.
        unsafe {
            let _ = PostMessageW(Some(hwnd), WM_APP_ASYNC_DONE, WPARAM(0), LPARAM(0));
        }
    }
}

/// Called by the main window for WM_APP_REQUEST_DONE and WM_APP_ASYNC_DONE: runs the completions that arrived.
pub fn store_handle_message(msg: u32, wp: WPARAM, lp: LPARAM) {
    let _ = (msg, wp, lp);
    dispatch();
}

/// C `store_handle_message` for one arrival; whether it was a request's.
fn run_arrival(arrival: Arrival) -> bool {
    match arrival {
        Arrival::Request(id, req) => {
            crate::trace!("request {id} {} delivered", req.operation);
            let Some(mut pending) = RUNTIME.with(|r| r.borrow_mut().requests.remove(&id)) else { return true };
            if let Some(completed) = pending.completed.take() {
                completed(&req);
            }
            if pending.state.cancelled.get() {
                return true;
            }
            pending.state.finished.set(true);
            if let Some(client) = &pending.client {
                connection_result(client, req.ok, req.error.as_ref());
            }
            let stale_401 = !req.auth_checked.get()
                && !req.ok
                && req.error.as_ref().is_some_and(ApiError::unauthorized)
                && with_store(|s| match (&s.client, &pending.client) {
                    (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                    _ => false,
                });
            if stale_401 && let Some(error) = req.error.clone() {
                invalidate_credentials(&error);
            }
            if let Some(done) = pending.done.take() {
                done(*req);
            }
            true
        }
        Arrival::Async(id, value) => {
            if let Some(done) = RUNTIME.with(|r| r.borrow_mut().asyncs.remove(&id)) {
                done(value);
            }
            false
        }
    }
}

fn next_arrival() -> Option<Arrival> {
    RUNTIME.with(|r| r.borrow().rx.try_recv().ok())
}
fn next_deferred() -> Option<Box<dyn FnOnce()>> {
    RUNTIME.with(|r| r.borrow_mut().deferred.pop_front())
}

/// Runs every completion that has arrived on this thread, async completions and [`defer`]red closures included;
/// returns how many request completions ran (cancelled ones included), as the C counted WM_APP_REQUEST_DONE.
pub fn dispatch() -> usize {
    let mut requests = 0;
    loop {
        if let Some(arrival) = next_arrival() {
            requests += usize::from(run_arrival(arrival));
        } else if let Some(f) = next_deferred() {
            f();
        } else {
            return requests;
        }
    }
}
/// Waits up to `timeout_ms` for `expected` completions, running them as they arrive; how many ran. For tests.
pub fn dispatch_wait(expected: usize, timeout_ms: u64) -> usize {
    let end = Instant::now() + Duration::from_millis(timeout_ms);
    let mut delivered = dispatch();
    while delivered < expected {
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        match RUNTIME.with(|r| r.borrow().rx.recv_timeout(left)) {
            Ok(arrival) => delivered += usize::from(run_arrival(arrival)),
            Err(RecvTimeoutError::Timeout) | Err(RecvTimeoutError::Disconnected) => break,
        }
        delivered += dispatch();
    }
    delivered
}

/// The delay before the next poll after `failures` consecutive failures: exponential up to a minute, or the server's
/// Retry-After.
pub fn poll_delay_ms(base_ms: i32, failures: i32, retry_after_seconds: f64) -> i32 {
    if offline() {
        return OFFLINE_POLL_MS.max(base_ms).max((retry_after_seconds * 1000.0) as i32);
    }
    if failures <= 0 {
        return base_ms;
    }
    let capped = failures.min(6);
    let mut seconds = 2f64.powi(capped).min(60.0);
    if retry_after_seconds > seconds {
        seconds = retry_after_seconds;
    }
    (seconds * 1000.0) as i32
}
