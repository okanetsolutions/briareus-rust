//! Port of core/api.c: the client API (`/api/v1`) over HTTPS. One token, no cookies, no cache, no redirects, no
//! automatic retries (writes in particular are never sent twice; the screen owns read backoff).
//!
//! Screens name a call from the route table ([`api_route`], [`ROUTES`]); [`ApiClient::call`] validates and encodes its
//! arguments, sends it through the client's replaceable [`Transport`] and returns the JSON answer or a typed
//! [`ApiError`]. The default transport is WinHTTP ([`WinHttpTransport`]); tests swap in [`StubTransport`] or any
//! closure with [`ApiClient::set_transport`]. Event streams use the same transport.
//!
//! The C reference-counted the client (`api_client_retain`/`release`); share an `Arc<ApiClient>` instead.

use crate::browser::SseParser;
use crate::json::Json;
use crate::mail_reply::mail_reply_body;
use crate::models::{Discovery, Route, board_date_parse, routes_parse};
use crate::saved_prompt::saved_prompt_wire;
use crate::ssh_settings::{ssh_secrets_scrub, wipe_bytes, wipe_string};
use crate::strutil::{format_g, utf8_to_wide, wide_to_utf8};
use std::ffi::c_void;
use std::sync::{Arc, Mutex, MutexGuard, RwLock};

/// Every request's timeout unless the call asks for longer.
pub const REQUEST_TIMEOUT_MS: i32 = 30000;
/// The server's request size limit; a larger JSON body is refused before sending.
pub const MAX_REQUEST_BYTES: usize = 1048576;
/// Files larger than this are refused by [`ApiClient::upload`] before sending.
pub const API_UPLOAD_LIMIT: usize = 500 * 1024 * 1024;
/// The response limit for ordinary calls and images.
pub(crate) const MAX_RESPONSE_BYTES: usize = 64 * 1024 * 1024;
const MAX_ARCHIVE_BYTES: usize = 300 * 1024 * 1024;
const USER_AGENT: &str = "Briareus-Windows/1.0";

// MARK: - Errors

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ApiErrorKind {
    InvalidAddress,
    InvalidToken,
    Redirected,
    NonJson,
    IncompatibleVersion,
    OversizedRequest,
    /// `status` and `message` set.
    Http,
    /// Could not reach or finish talking to the server; `message` says why.
    Network,
    /// The screen that asked went away.
    Cancelled,
}

/// Why a call failed. A success is `Ok(..)`; there is no "no error" kind as `API_OK` was in the C.
#[derive(Clone, Debug, PartialEq)]
pub struct ApiError {
    pub kind: ApiErrorKind,
    /// The HTTP status for `Http` (and `Redirected`, `NonJson` when there was one); 0 otherwise.
    pub status: i32,
    /// The server's `error` or the transport's words.
    pub message: Option<String>,
    /// An `Http` message came from a nonempty JSON `error`, rather than the status fallback.
    pub has_server_message: bool,
    /// Seconds; < 0 without a Retry-After header.
    pub retry_after: f64,
    /// The refusal's machine-readable `code` when the server gave one (`review_round_limit`).
    pub code: Option<String>,
}

impl ApiError {
    /// `api_error_set`.
    pub fn new(kind: ApiErrorKind, status: i32, message: Option<&str>, retry_after: f64) -> ApiError {
        ApiError { kind, status, message: message.map(str::to_string), has_server_message: false, retry_after, code: None }
    }
    /// An error of `kind` with no status, message or Retry-After.
    pub fn of(kind: ApiErrorKind) -> ApiError {
        Self::new(kind, 0, None, -1.0)
    }
    /// An HTTP refusal with a message of our own, as a 400 for a call refused before the network.
    pub fn http(status: i32, message: &str) -> ApiError {
        Self::new(ApiErrorKind::Http, status, Some(message), -1.0)
    }
    pub fn network(message: &str) -> ApiError {
        Self::new(ApiErrorKind::Network, 0, Some(message), -1.0)
    }
    pub fn cancelled() -> ApiError {
        Self::of(ApiErrorKind::Cancelled)
    }

    /// What the user is told.
    pub fn description(&self) -> String {
        match self.kind {
            ApiErrorKind::InvalidAddress => {
                "Enter an HTTPS server address, optionally ending in /api/v1, without credentials or query parameters.".into()
            }
            ApiErrorKind::InvalidToken => "Paste the complete token issued by your server admin.".into(),
            ApiErrorKind::Redirected => {
                "The server redirected this request. Check the Cloudflare Access exception for /api/v1 and /api/v1/*.".into()
            }
            ApiErrorKind::NonJson => "The server returned an unexpected response. Check that the client API is deployed and reachable through Cloudflare Access.".into(),
            ApiErrorKind::IncompatibleVersion => "This server uses an unsupported client API version.".into(),
            ApiErrorKind::OversizedRequest => {
                "This message exceeds the server\u{2019}s 1 MiB request limit. Shorten it before sending.".into()
            }
            ApiErrorKind::Network => self.message.clone().unwrap_or_else(|| "The server could not be reached.".into()),
            ApiErrorKind::Cancelled => "Cancelled.".into(),
            ApiErrorKind::Http => match self.status {
                401 => "This token has expired or was revoked. Reconnect with a new token.".into(),
                403 => format!("Access denied: {}", self.message.as_deref().unwrap_or("")),
                429 => "The server is rate limiting requests. Updates will resume after a delay.".into(),
                _ => format!("{} (HTTP {})", self.message.as_deref().unwrap_or("Request failed"), self.status),
            },
        }
    }
    pub fn unauthorized(&self) -> bool {
        self.kind == ApiErrorKind::Http && self.status == 401
    }
    /// A 4xx is a definite refusal; anything else may have gone through.
    pub fn is_refusal(&self) -> bool {
        self.kind == ApiErrorKind::Http && (400..500).contains(&self.status)
    }
    /// A code review refused because the pull request has used the project's `reviewRoundLimit` rounds: nothing
    /// started, and only a person's explicit word sends it again with `continueReview`.
    pub fn is_review_round_limit(&self) -> bool {
        self.kind == ApiErrorKind::Http && self.status == 409 && self.code.as_deref() == Some("review_round_limit")
    }
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.description())
    }
}

impl std::error::Error for ApiError {}

/// `api_error_description` for an optional error: "" for none (the C's `API_OK`).
pub fn api_error_description(error: Option<&ApiError>) -> String {
    error.map_or_else(String::new, ApiError::description)
}

fn status_text(status: i32) -> &'static str {
    match status {
        400 => "bad request",
        401 => "unauthorized",
        403 => "forbidden",
        404 => "not found",
        405 => "method not allowed",
        408 => "request timeout",
        409 => "conflict",
        413 => "request too large",
        422 => "unprocessable entity",
        429 => "too many requests",
        500 => "internal server error",
        502 => "bad gateway",
        503 => "service unavailable",
        504 => "gateway timeout",
        _ => "request failed",
    }
}

fn unix_now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

/// An HTTP refusal in the server's words and `code` when its JSON `payload` gives them, else the status's own.
fn http_refusal(status: i32, payload: Option<&Json>, retry: Option<&str>) -> ApiError {
    let payload = payload.unwrap_or(&crate::json::NULL);
    let message = payload.get("error").str_nonempty();
    let mut e = ApiError::new(ApiErrorKind::Http, status, Some(message.unwrap_or(status_text(status))), api_retry_after(retry, unix_now()));
    e.code = payload.get("code").dup_nonempty();
    e.has_server_message = message.is_some();
    e
}

// MARK: - Address

/// An HTTPS origin and the client API base beneath it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct ServerAddress {
    /// `https://host[:port]/api/v1/`
    pub base_url: String,
    /// `https://host[:port]`
    pub origin: String,
    /// Lowercase; an IPv6 literal keeps its brackets.
    pub host: String,
    /// 0 for the default 443.
    pub port: i32,
}

/// C's `strtol(text, &end, 10)` that must consume everything and read at least one digit.
fn strtol_whole(text: &str) -> Option<i64> {
    let s = text.trim_start_matches(|c: char| c.is_ascii() && crate::strutil::is_space(c as u8));
    let (negative, digits) = match s.as_bytes().first() {
        Some(b'-') => (true, &s[1..]),
        Some(b'+') => (false, &s[1..]),
        _ => (false, s),
    };
    if digits.is_empty() || !digits.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let n = digits.bytes().fold(0i64, |n, c| n.saturating_mul(10).saturating_add((c - b'0') as i64));
    Some(if negative { -n } else { n })
}

fn valid_port(text: &str) -> Option<i32> {
    strtol_whole(text).filter(|n| (1..=65535).contains(n)).map(|n| n as i32)
}

impl ServerAddress {
    /// Reads what a person typed: `https://host[:port]`, optionally ending in `/` or `/api/v1[/]`, with no credentials,
    /// query or fragment. `None` for anything else.
    pub fn parse(input: &str) -> Option<ServerAddress> {
        let trimmed = crate::strutil::trim(input);
        if trimmed.len() < 8 || !trimmed.as_bytes()[..8].eq_ignore_ascii_case(b"https://") {
            return None;
        }
        let p = &trimmed[8..];
        if p.contains(['?', '#']) {
            return None;
        }
        let (authority, path) = match p.find('/') {
            Some(i) => (&p[..i], &p[i..]),
            None => (p, ""),
        };
        if authority.is_empty() || authority.contains('@') {
            return None;
        }
        let (host, port) = if authority.starts_with('[') {
            let close = authority.find(']')?;
            let rest = &authority[close + 1..];
            let port = match rest.strip_prefix(':') {
                Some(digits) => valid_port(digits)?,
                None if rest.is_empty() => 0,
                None => return None,
            };
            (&authority[..=close], port)
        } else {
            match authority.find(':') {
                Some(colon) => (&authority[..colon], valid_port(&authority[colon + 1..])?),
                None => (authority, 0),
            }
        };
        if host.is_empty() || !host.bytes().all(|c| c.is_ascii_alphanumeric() || b"-.[]:_".contains(&c)) {
            return None;
        }
        if !matches!(path, "" | "/" | "/api/v1" | "/api/v1/") {
            return None;
        }
        let host = host.to_ascii_lowercase();
        let port = if port == 443 { 0 } else { port };
        let origin = if port != 0 { format!("https://{host}:{port}") } else { format!("https://{host}") };
        Some(ServerAddress { base_url: format!("{origin}/api/v1/"), origin, host, port })
    }
}

/// Whether a ▶ Run preview's Cloudflare Access service token (`GET /preview/access`) may go with a request to `url`:
/// only over HTTPS, to a host ending in `.` + `host_suffix`, so the secret never reaches any other site.
pub fn preview_access_applies(url: &str, host_suffix: &str) -> bool {
    if host_suffix.is_empty() || url.len() < 8 || !url.as_bytes()[..8].eq_ignore_ascii_case(b"https://") {
        return false;
    }
    let p = &url.as_bytes()[8..];
    let mut len = p.iter().position(|c| b"/?#".contains(c)).unwrap_or(p.len());
    // Credentials in the address would let it name one host and reach another.
    if p[..len].contains(&b'@') {
        return false;
    }
    if let Some(colon) = p[..len].iter().position(|&c| c == b':') {
        len = colon;
    }
    while len > 0 && p[len - 1] == b'.' {
        len -= 1;
    }
    let suffix = host_suffix.strip_prefix('.').unwrap_or(host_suffix).as_bytes();
    let n = suffix.len();
    n > 0 && len > n + 1 && p[len - n - 1] == b'.' && p[len - n..len].eq_ignore_ascii_case(suffix)
}

/// The token shape: `brm_` and 43 characters of the URL-safe base64 alphabet.
pub fn api_token_valid(token: &str) -> bool {
    token.len() == 47
        && token.starts_with("brm_")
        && token.bytes().skip(4).all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
}

// MARK: - Transport

/// One round trip as the client asks for it.
pub struct TransportRequest<'a> {
    pub method: &'a str,
    pub url: &'a str,
    /// Name/value pairs: `Authorization`, `Accept`, and `Content-Type` when there is a body.
    pub headers: &'a [(&'a str, &'a str)],
    pub body: &'a [u8],
    /// Maximum number of response bytes to receive.
    pub response_limit: usize,
    /// Never 0: the client fills in [`REQUEST_TIMEOUT_MS`].
    pub timeout_ms: i32,
    /// For a transfer that may be stopped from another thread. WinHTTP honours it; a stub may ignore it, and the client
    /// checks it again once the transport returns.
    pub cancel: Option<&'a ApiStreamCancel>,
}

/// What came back. Status, headers and body are as received: the client decides what they mean.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TransportResponse {
    pub status: i32,
    pub content_type: Option<String>,
    pub retry_after: Option<String>,
    pub body: Vec<u8>,
}

/// The replaceable network. `Err` only when nothing was received, with why when known.
pub trait Transport: Send + Sync {
    fn round_trip(&self, request: &TransportRequest<'_>) -> Result<TransportResponse, Option<String>>;

    /// The stub transport can supply a finite SSE body; WinHTTP reads incrementally.
    fn stream(
        &self,
        url: &str,
        token: &str,
        cancel: &ApiStreamCancel,
        opened: &mut dyn FnMut(),
        emit: &mut dyn FnMut(&str, &[u8]),
    ) -> Result<(), ApiError> {
        let mut auth = format!("Bearer {token}");
        let response = self.round_trip(&TransportRequest {
            method: "GET", url, headers: &[("Authorization", &auth), ("Accept", "text/event-stream"), ("Cache-Control", "no-cache")],
            body: &[], response_limit: MAX_RESPONSE_BYTES, timeout_ms: 60000, cancel: Some(cancel),
        });
        wipe_string(&mut auth);
        if cancel.is_cancelled() {
            return Err(ApiError::cancelled());
        }
        let response = response.map_err(|why| ApiError::network(why.as_deref().unwrap_or("The server could not be reached.")))?;
        if !(200..300).contains(&response.status) {
            return Err(http_refusal(response.status, Json::parse(&response.body).as_ref(), response.retry_after.as_deref()));
        }
        opened();
        SseParser::new().feed(&response.body, emit);
        Ok(())
    }
}

impl<F> Transport for F
where
    F: Fn(&TransportRequest<'_>) -> Result<TransportResponse, Option<String>> + Send + Sync,
{
    fn round_trip(&self, request: &TransportRequest<'_>) -> Result<TransportResponse, Option<String>> {
        self(request)
    }
}

/// What a [`StubTransport`] answers and what it saw. Fields mirror the C test stub.
#[derive(Debug, Default)]
pub struct StubState {
    pub status: i32,
    pub content_type: Option<String>,
    pub retry_after: Option<String>,
    pub body: Option<String>,
    /// Fail without receiving anything, with `fail_message` as why.
    pub fail: bool,
    pub fail_message: Option<String>,
    /// Record the call but not its body (for huge uploads).
    pub record_only: bool,
    /// Cancelled during the round trip, as a person stopping an upload would.
    pub cancel_on_send: Option<Arc<ApiStreamCancel>>,
    pub calls: usize,
    pub last_timeout: i32,
    pub last_header_count: usize,
    pub last_method: Option<String>,
    pub last_url: Option<String>,
    /// `None` when the request had no body (or `record_only`).
    pub last_body: Option<Vec<u8>>,
    pub last_body_len: usize,
    pub last_content_type: Option<String>,
    pub last_authorization: Option<String>,
    pub last_accept: Option<String>,
}

impl StubState {
    /// The last body as text ("" without one).
    pub fn last_body_str(&self) -> String {
        self.last_body.as_deref().map(String::from_utf8_lossy).unwrap_or_default().into_owned()
    }
    /// The last body parsed as JSON.
    pub fn last_body_json(&self) -> Option<Json> {
        Json::parse(self.last_body.as_deref()?)
    }
}

/// A transport for tests: answers every request the same way and records the last one.
#[derive(Debug, Default)]
pub struct StubTransport {
    state: Mutex<StubState>,
}

impl StubTransport {
    pub fn new() -> Arc<StubTransport> {
        Arc::new(StubTransport::default())
    }
    /// The answer and what was recorded, to read or change.
    pub fn state(&self) -> MutexGuard<'_, StubState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
    /// Answers `status` with a JSON `body` from now on.
    pub fn json(&self, status: i32, body: &str) {
        let mut s = self.state();
        s.status = status;
        s.content_type = Some("application/json".into());
        s.body = Some(body.into());
        s.fail = false;
        s.retry_after = None;
    }
    /// Forgets the answer and everything recorded.
    pub fn reset(&self) {
        *self.state() = StubState::default();
    }
}

impl Transport for StubTransport {
    fn round_trip(&self, r: &TransportRequest<'_>) -> Result<TransportResponse, Option<String>> {
        let mut s = self.state();
        s.calls += 1;
        s.last_timeout = r.timeout_ms;
        s.last_method = Some(r.method.into());
        s.last_url = Some(r.url.into());
        s.last_body_len = r.body.len();
        s.last_body = (!r.body.is_empty() && !s.record_only).then(|| r.body.to_vec());
        s.last_header_count = r.headers.len();
        let header = |name: &str| r.headers.iter().find(|(n, _)| *n == name).map(|(_, v)| v.to_string());
        s.last_content_type = header("Content-Type");
        s.last_authorization = header("Authorization");
        s.last_accept = header("Accept");
        if s.fail {
            return Err(s.fail_message.clone());
        }
        if let Some(cancel) = &s.cancel_on_send {
            cancel.cancel();
        }
        Ok(TransportResponse {
            status: s.status,
            content_type: s.content_type.clone(),
            retry_after: s.retry_after.clone(),
            body: s.body.clone().unwrap_or_default().into_bytes(),
        })
    }
}

// MARK: - Client

/// A WinHTTP session handle (`HINTERNET`), closed on drop.
#[derive(Debug)]
pub struct WinHttpSession(*mut c_void);

// SAFETY: WinHTTP session handles may be used from any thread; WinHTTP serialises access internally.
unsafe impl Send for WinHttpSession {}
// SAFETY: as above.
unsafe impl Sync for WinHttpSession {}

impl WinHttpSession {
    /// A session over the system's automatic proxy (the default proxy before Windows 8.1), TLS 1.2 or later, and
    /// redirects never followed. `None` when WinHTTP cannot open one.
    pub fn open() -> Option<WinHttpSession> {
        use windows::Win32::Networking::WinHttp::*;
        let agent = utf8_to_wide(USER_AGENT);
        let agent = windows::core::PCWSTR(agent.as_ptr());
        // SAFETY: the agent string outlives the call; null proxy names are allowed.
        let mut session = unsafe {
            WinHttpOpen(agent, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, windows::core::PCWSTR::null(), windows::core::PCWSTR::null(), 0)
        };
        if session.is_null() {
            // SAFETY: as above.
            session = unsafe {
                WinHttpOpen(agent, WINHTTP_ACCESS_TYPE_DEFAULT_PROXY, windows::core::PCWSTR::null(), windows::core::PCWSTR::null(), 0)
            };
        }
        if session.is_null() {
            return None;
        }
        let both = WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2 | WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_3;
        // SAFETY: a valid session handle and a DWORD option buffer.
        unsafe {
            if set_dword_option(session, WINHTTP_OPTION_SECURE_PROTOCOLS, both).is_err() {
                let _ = set_dword_option(session, WINHTTP_OPTION_SECURE_PROTOCOLS, WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2);
            }
            let _ = set_dword_option(session, WINHTTP_OPTION_REDIRECT_POLICY, WINHTTP_OPTION_REDIRECT_POLICY_NEVER);
        }
        Some(WinHttpSession(session))
    }
    pub fn handle(&self) -> *mut c_void {
        self.0
    }
}

impl Drop for WinHttpSession {
    fn drop(&mut self) {
        // SAFETY: we own the handle and close it once.
        unsafe {
            let _ = windows::Win32::Networking::WinHttp::WinHttpCloseHandle(self.0);
        }
    }
}

/// # Safety
/// `handle` must be a live WinHTTP handle.
unsafe fn set_dword_option(handle: *mut c_void, option: u32, value: u32) -> windows::core::Result<()> {
    let bytes = value.to_ne_bytes();
    // SAFETY: the caller guarantees the handle; the buffer is a DWORD.
    unsafe { windows::Win32::Networking::WinHttp::WinHttpSetOption(Some(handle as *const c_void), option, Some(&bytes)) }
}

/// The client: one server, one token. Share it between threads as `Arc<ApiClient>`.
pub struct ApiClient {
    address: ServerAddress,
    token: String,
    transport: RwLock<Arc<dyn Transport>>,
}

impl std::fmt::Debug for ApiClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Never the token.
        f.debug_struct("ApiClient").field("address", &self.address).finish_non_exhaustive()
    }
}

impl Drop for ApiClient {
    fn drop(&mut self) {
        wipe_string(&mut self.token);
    }
}

/// Stops a stream or an upload from another thread: the read under way ends at once with `Cancelled`, and one not yet
/// started never starts. Share it as `Arc<ApiStreamCancel>` with the thread that cancels.
#[derive(Debug, Default)]
pub struct ApiStreamCancel {
    inner: Mutex<CancelState>,
}

#[derive(Debug, Default)]
struct CancelState {
    /// The WinHTTP request handle under way, as an address; 0 for none.
    request: usize,
    cancelled: bool,
}

impl ApiStreamCancel {
    pub fn new() -> Self {
        Self::default()
    }
    fn lock(&self) -> MutexGuard<'_, CancelState> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub fn cancel(&self) {
        let mut s = self.lock();
        s.cancelled = true;
        // Closing the handle is how WinHTTP ends a read blocked on another thread.
        if s.request != 0 {
            // SAFETY: the handle was registered by the request that owns it, which unregisters it under this lock
            // before closing it itself, so it is still open here.
            unsafe {
                let _ = windows::Win32::Networking::WinHttp::WinHttpCloseHandle(s.request as *mut c_void);
            }
            s.request = 0;
        }
    }
    pub fn is_cancelled(&self) -> bool {
        self.lock().cancelled
    }
    /// Registers a request so a cancel closes it; false (and nothing registered) when already cancelled.
    fn register(&self, request: *mut c_void) -> bool {
        let mut s = self.lock();
        if s.cancelled {
            return false;
        }
        s.request = request as usize;
        true
    }
    /// Closes the request unless a cancel that came first closed it already.
    fn close(&self, request: *mut c_void) {
        let mut s = self.lock();
        if s.request == request as usize {
            // SAFETY: still registered, so still open, and we own it.
            unsafe {
                let _ = windows::Win32::Networking::WinHttp::WinHttpCloseHandle(request);
            }
            s.request = 0;
        }
    }
}

fn response_is_json(response: &TransportResponse) -> bool {
    response.content_type.as_deref().is_some_and(|t| {
        let folded = t.to_ascii_lowercase();
        crate::strutil::trim(folded.split(';').next().unwrap_or("")) == "application/json"
    })
}

impl ApiClient {
    /// Fails with `InvalidToken` unless the token has the token shape. The transport starts as WinHTTP.
    pub fn new(address: &ServerAddress, token: &str) -> Result<ApiClient, ApiError> {
        if !api_token_valid(token) {
            return Err(ApiError::of(ApiErrorKind::InvalidToken));
        }
        let session = WinHttpSession::open().map(Arc::new);
        let transport: Arc<dyn Transport> = Arc::new(WinHttpTransport { session });
        Ok(ApiClient { address: address.clone(), token: token.to_string(), transport: RwLock::new(transport) })
    }
    /// Tests swap the network for a stub.
    pub fn set_transport(&self, transport: Arc<dyn Transport>) {
        *self.transport.write().unwrap_or_else(|e| e.into_inner()) = transport;
    }
    pub fn address(&self) -> &ServerAddress {
        &self.address
    }

    fn send_request(
        &self,
        method: &str,
        url: &str,
        content_type: Option<&str>,
        body: &[u8],
        timeout_ms: i32,
        cancel: Option<&ApiStreamCancel>,
    ) -> Result<Json, ApiError> {
        let mut headers = vec![("Accept", "application/json")];
        if let Some(t) = content_type {
            headers.push(("Content-Type", t));
        }
        let response = self.send_bytes(TransportRequest {
            method, url, headers: &headers, body, response_limit: MAX_RESPONSE_BYTES, timeout_ms, cancel,
        })?;
        let invalid = || ApiError::new(ApiErrorKind::NonJson, response.status, None, -1.0);
        if !response_is_json(&response) {
            return Err(invalid());
        }
        Json::parse(&response.body).ok_or_else(invalid)
    }

    fn send_bytes(&self, request: TransportRequest<'_>) -> Result<TransportResponse, ApiError> {
        let cancel = request.cancel;
        if cancel.is_some_and(ApiStreamCancel::is_cancelled) {
            return Err(ApiError::cancelled());
        }
        let mut auth = format!("Bearer {}", self.token);
        let mut headers: Vec<(&str, &str)> = vec![("Authorization", &auth)];
        headers.extend_from_slice(request.headers);
        let transport = self.transport.read().unwrap_or_else(|e| e.into_inner()).clone();
        // No automatic application-level retries, including for POST reads: the screen owns read backoff.
        let request = TransportRequest {
            headers: &headers,
            timeout_ms: if request.timeout_ms != 0 { request.timeout_ms } else { REQUEST_TIMEOUT_MS },
            ..request
        };
        let received = transport.round_trip(&request);
        drop(headers);
        wipe_string(&mut auth);
        if cancel.is_some_and(ApiStreamCancel::is_cancelled) {
            return Err(ApiError::cancelled());
        }
        let response = match received {
            Ok(r) => r,
            Err(why) => return Err(ApiError::network(why.as_deref().unwrap_or("The server could not be reached."))),
        };
        let status = response.status;
        if (300..400).contains(&status) {
            return Err(ApiError::new(ApiErrorKind::Redirected, status, None, -1.0));
        }
        if !(200..300).contains(&status) {
            let payload = if response_is_json(&response) { Json::parse(&response.body) } else { None };
            return Err(http_refusal(status, payload.as_ref(), response.retry_after.as_deref()));
        }
        Ok(response)
    }

    /// Gets a Slack attachment from the paired core using the device token.
    pub fn slack_file(&self, mut args: Json, cancel: &ApiStreamCancel) -> Result<Vec<u8>, ApiError> {
        let route = api_route("slack_file").expect("Slack file route");
        let path = fill_path(route, &mut args)?;
        let url = format!("{}{}", self.address.base_url, path);
        self.send_bytes(TransportRequest {
            method: "GET", url: &url, headers: &[("Accept", "application/json")], body: &[], response_limit: MAX_RESPONSE_BYTES, timeout_ms: 0, cancel: Some(cancel),
        }).map(|r| r.body)
    }

    /// Downloads the repository archive at the ref used by its tree or pull request diff.
    pub fn repo_archive(&self, arguments: &Json, cancel: &ApiStreamCancel) -> Result<Vec<u8>, ApiError> {
        let route = api_route("repo_archive").expect("registered archive route");
        let mut rest = arguments.clone();
        let mut path = fill_path(route, &mut rest)?;
        append_query(&rest, &mut path);
        let url = format!("{}{}", self.address.base_url, path);
        let request = TransportRequest {
            method: route.method,
            url: &url,
            headers: &[("Accept", "application/gzip")],
            body: &[],
            response_limit: MAX_ARCHIVE_BYTES,
            timeout_ms: REQUEST_TIMEOUT_MS,
            cancel: Some(cancel),
        };
        let response = self.send_bytes(request)?;
        if response.status != 200
            || response.content_type.as_deref() != Some("application/gzip")
            || response.body.len() < 18
            || !response.body.starts_with(&[0x1f, 0x8b, 8])
        {
            return Err(ApiError::new(ApiErrorKind::Network, response.status, Some("The server did not return a repository archive."), -1.0));
        }
        Ok(response.body)
    }

    fn request(&self, path: &str, method: &str, body: Option<&Json>, timeout_ms: i32) -> Result<Json, ApiError> {
        let url = format!("{}{}", self.address.base_url, path);
        let mut data = match body {
            Some(b) => b.serialize_bounded(false, MAX_REQUEST_BYTES).ok_or_else(|| ApiError::of(ApiErrorKind::OversizedRequest))?,
            None => String::new(),
        };
        let content_type = body.map(|_| "application/json");
        let result = self.send_request(method, &url, content_type, data.as_bytes(), timeout_ms, None);
        // The body may hold a password (an SSH server's settings).
        wipe_string(&mut data);
        result
    }

    /// `GET /`: the token's own record and what the server can do. Version 1 only.
    pub fn discovery(&self) -> Result<Discovery, ApiError> {
        let j = self.request("", "GET", None, 0)?;
        let d = Discovery::parse(&j).ok_or_else(|| ApiError::of(ApiErrorKind::NonJson))?;
        if d.version != 1 {
            return Err(ApiError::of(ApiErrorKind::IncompatibleVersion));
        }
        Ok(d)
    }

    /// `GET /openapi.json`, read into the routes the server has and who may call each.
    pub fn catalog(&self) -> Result<Vec<Route>, ApiError> {
        let j = self.request("openapi.json", "GET", None, 0)?;
        routes_parse(&j).ok_or_else(|| ApiError::of(ApiErrorKind::NonJson))
    }

    /// Downloads a WhatsApp attachment as bytes with the same authorization and error handling as JSON calls.
    pub fn whatsapp_media(&self, mut args: Json) -> Result<Vec<u8>, ApiError> {
        let route = api_route("whatsapp_media").expect("the WhatsApp media route");
        let path = fill_path(route, &mut args)?;
        let url = format!("{}{}", self.address.base_url, path);
        let response = self.send_bytes(TransportRequest {
            method: route.method, url: &url, headers: &[("Accept", "*/*")], body: &[], response_limit: MAX_RESPONSE_BYTES, timeout_ms: 0, cancel: None,
        })?;
        Ok(response.body)
    }

    /// Reads a screenshot or QA recording from the paired server using the device token.
    pub fn preview_file(&self, name: &str, mut args: Json) -> Result<Vec<u8>, ApiError> {
        let route = api_route(name)
            .filter(|r| matches!(r.name, "sessionsBrowserScreenshot" | "videosGet"))
            .ok_or_else(|| ApiError::http(400, "Unknown call"))?;
        let path = fill_path(route, &mut args)?;
        let url = format!("{}{}", self.address.base_url, path);
        self.send_bytes(TransportRequest {
            method: route.method, url: &url, headers: &[("Accept", "*/*")], body: &[], response_limit: MAX_RESPONSE_BYTES, timeout_ms: 0, cancel: None,
        }).map(|r| r.body)
    }

    /// One call by name, on its route. `timeout_ms` is for a call that answers only once its work is done; 0 leaves the
    /// 30-second default. A name not in the table, or a missing path argument, is refused with a 400 before any
    /// network call. Arguments that are not an object count as none.
    pub fn call(&self, name: &str, arguments: &Json, timeout_ms: i32) -> Result<Json, ApiError> {
        let route = api_route(name).ok_or_else(|| ApiError::http(400, "Unknown call"))?;
        let mut rest = if arguments.is_object() { arguments.clone() } else { Json::object() };
        let scrub = name == "create_ssh_server" || name == "update_ssh_server";
        if name == "reply_mail_message" {
            let body = mail_reply_body(rest.get("text").str());
            let target = rest.get("account").int_or(0) > 0 && rest.get("id").str_nonempty().is_some();
            if body.is_none() || !target {
                return Err(ApiError::http(400, "Invalid reply text"));
            }
            let mut safe = Json::object();
            safe.set_num("account", rest.get("account").int_or(0) as f64);
            safe.set_str("id", rest.get("id").str());
            safe.set_str("text", rest.get("text").str());
            rest = safe;
        }
        if name == "create_prompt" || name == "update_prompt" {
            rest = saved_prompt_wire(&rest, name == "create_prompt").ok_or_else(|| {
                ApiError::http(400, "Invalid saved prompt title or body (limits: 120 and 20000 UTF-16 units).")
            })?;
        }
        let mut result = self.call_route(name, route, &mut rest, timeout_ms);
        if scrub {
            ssh_secrets_scrub(&mut rest);
        } else if matches!(name, crate::slack::CREATE_WORKSPACE | crate::slack::UPDATE_WORKSPACE) {
            crate::slack::scrub_workspace_secrets(&mut rest);
        }
        if matches!(name, "set_me_github" | "set_me_home_assistant" | "create_envoyer_account" | "update_envoyer_account")
            && let Some(Json::String(token)) = rest.get_mut("token")
        {
            // A refusal can come from an upstream service. Keep the submitted token out of its displayed diagnostics.
            if let Err(error) = &mut result && !token.is_empty() {
                for text in [&mut error.message, &mut error.code].into_iter().flatten() {
                    if text.contains(token.as_str()) {
                        let redacted = text.replace(token.as_str(), "[redacted]");
                        wipe_string(text);
                        *text = redacted;
                    }
                }
            }
            wipe_string(token);
        }
        result
    }

    fn call_route(&self, name: &str, route: &ApiRoute, rest: &mut Json, timeout_ms: i32) -> Result<Json, ApiError> {
        let mut path = fill_path(route, rest)?;
        let mut kept = None;
        if let Some(filter) = route.filter {
            kept = rest.get(filter).dup_str();
            rest.remove(filter);
        }
        let reads = route.method == "GET" || route.method == "DELETE";
        let mut result = if reads {
            append_query(rest, &mut path);
            self.request(&path, route.method, None, timeout_ms)?
        } else {
            if matches!(name, "configure_deployments" | "plan_deployment" | "dispatch_deployment" | "acknowledge_deployment") {
                let repo = rest.get("repo").str_nonempty().ok_or_else(|| ApiError::http(400, "Missing argument: repo"))?;
                path.push_str("?repo=");
                path.push_str(&url_encode(repo));
                rest.remove("repo");
                if matches!(name, "plan_deployment" | "acknowledge_deployment") {
                    return self.request(&path, route.method, None, timeout_ms);
                }
            }
            // Keep arbitrary Home Assistant data separate from path and query arguments.
            if name == "home_assistant_action" || name == "home_assistant_event" {
                let data = rest.get("data");
                let response = rest.get("returnResponse").int_or(-1);
                let has_response = !rest.get("returnResponse").is_null();
                if !data.is_object() || (has_response && response != 0 && response != 1) {
                    return Err(ApiError::http(400, "Home Assistant requires object data and returnResponse 0 or 1."));
                }
                if name == "home_assistant_action" && has_response {
                    path.push_str(&format!("?returnResponse={response}"));
                }
                let body = data.clone();
                // The SSH scrub only looks at the top level, which Home Assistant calls never carry.
                *rest = body;
            }
            if let Some(flag) = route.set {
                rest.set_bool(flag, true);
            }
            self.request(&path, route.method, Some(rest), timeout_ms)?
        };
        if let (Some(kept), Some(list), Some(filter)) = (kept, route.list, route.filter) {
            let mine: Vec<Json> =
                result.get(list).items().iter().filter(|row| row.get(filter).str() == Some(kept.as_str())).cloned().collect();
            result.set(list, Json::Array(mine));
        }
        Ok(result)
    }

    /// Reads a GET call's server-sent event stream on the calling thread. Calls `opened` after admission and hands
    /// each event to `emit(event, data)` until the server ends the stream, it fails, or it is cancelled.
    pub fn stream(
        &self,
        name: &str,
        arguments: &Json,
        cancel: &ApiStreamCancel,
        opened: &mut dyn FnMut(),
        emit: &mut dyn FnMut(&str, &[u8]),
    ) -> Result<(), ApiError> {
        if cancel.is_cancelled() {
            return Err(ApiError::cancelled());
        }
        let route = api_route(name).filter(|r| r.method == "GET").ok_or_else(|| ApiError::http(400, "Unknown call"))?;
        let mut rest = if arguments.is_object() { arguments.clone() } else { Json::object() };
        let mut path = fill_path(route, &mut rest)?;
        append_query(&rest, &mut path);
        let url = format!("{}{}", self.address.base_url, path);
        let transport = self.transport.read().unwrap_or_else(|e| e.into_inner()).clone();
        transport.stream(&url, &self.token, cancel, opened, emit)
    }

    /// The text of a recorded voice note, sent with the content type it was recorded in (audio/mp4 by default).
    pub fn transcribe(&self, audio: &[u8], content_type: Option<&str>) -> Result<String, ApiError> {
        let url = format!("{}transcribe", self.address.base_url);
        // The server allows the transcription two minutes.
        let j = self.send_request("POST", &url, Some(content_type.unwrap_or("audio/mp4")), audio, 150000, None)?;
        j.get("text").dup_str().ok_or_else(|| ApiError::of(ApiErrorKind::NonJson))
    }

    /// Stores a file to attach to a message, as the dashboard's composer does: the bytes are the body and the name
    /// rides in the query. The answer is the id a message takes in `attachments`. Files larger than
    /// [`API_UPLOAD_LIMIT`] are refused here.
    pub fn upload(&self, name: Option<&str>, bytes: &[u8]) -> Result<String, ApiError> {
        self.upload_cancellable(name, bytes, None)
    }

    /// [`ApiClient::upload`], which `cancel` may stop from another thread.
    pub fn upload_cancellable(&self, name: Option<&str>, bytes: &[u8], cancel: Option<&ApiStreamCancel>) -> Result<String, ApiError> {
        if bytes.len() > API_UPLOAD_LIMIT {
            return Err(ApiError::http(413, "The file exceeds the server\u{2019}s 500 MiB limit for an attachment."));
        }
        let name = name.filter(|n| !n.is_empty()).unwrap_or("file");
        let j = self.send_upload("uploads", name, bytes, cancel)?;
        j.get("file").get("id").dup_nonempty().ok_or_else(|| ApiError::of(ApiErrorKind::NonJson))
    }

    /// Publishes a session file with the same raw upload format as a composer attachment.
    pub fn publish_session_file(&self, session_id: &str, name: &str, bytes: &[u8], cancel: Option<&ApiStreamCancel>) -> Result<Json, ApiError> {
        if bytes.len() > API_UPLOAD_LIMIT {
            return Err(ApiError::http(413, "Session files are limited to 500 MiB"));
        }
        let route = api_route("session-filesPublish").expect("the session file route");
        let mut args = Json::object();
        args.set_str("id", Some(session_id));
        let path = fill_path(route, &mut args)?;
        self.send_upload(&path, name, bytes, cancel)
    }

    fn send_upload(&self, path: &str, name: &str, bytes: &[u8], cancel: Option<&ApiStreamCancel>) -> Result<Json, ApiError> {
        let url = format!("{}{path}?name={}", self.address.base_url, url_encode(name));
        self.send_request("POST", &url, Some("application/octet-stream"), bytes, 120000, cancel)
    }
}

// MARK: - Calls

/// One of the calls this app makes, and the route that answers it. A `{name}` in `path` is filled with the argument of
/// that name, URL-encoded; the other arguments go in the query of a GET or DELETE and in the JSON body otherwise.
/// `set` names a body flag the call always sends as true. `filter` names an argument the route has no parameter for:
/// it is kept back, and the answer's `list` is cut to the rows whose field of that name equals it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ApiRoute {
    pub name: &'static str,
    pub method: &'static str,
    pub path: &'static str,
    pub set: Option<&'static str>,
    pub filter: Option<&'static str>,
    pub list: Option<&'static str>,
}

const fn r(name: &'static str, method: &'static str, path: &'static str) -> ApiRoute {
    ApiRoute { name, method, path, set: None, filter: None, list: None }
}
const fn r_set(name: &'static str, method: &'static str, path: &'static str, set: &'static str) -> ApiRoute {
    ApiRoute { name, method, path, set: Some(set), filter: None, list: None }
}
const fn r_filter(name: &'static str, method: &'static str, path: &'static str, filter: &'static str, list: &'static str) -> ApiRoute {
    ApiRoute { name, method, path, set: None, filter: Some(filter), list: Some(list) }
}

/// Every call the app makes, on the /api/v1 route that answers it. The names are the app's own; the paths are the
/// server's, with each parameter named after the argument that fills it. A route without a `{}` sends every argument
/// in the query (GET, DELETE) or the body (the rest).
pub static ROUTES: &[ApiRoute] = &[
    r("revoke_token", "DELETE", "token"),
    r("ci_stats", "GET", "stats/ci"),
    r("ci_runs", "GET", "ci/runs"),
    r("attention", "GET", "attention"), // what waits on this token's person; Status keeps the pull request items (pull_attention)
    r("server_stats", "GET", "stats/server"),
    r("sessions_stats", "GET", "stats/sessions"),
    r("session_stats", "GET", "sessions/{sessionId}/stats"),
    r("prompts", "GET", "prompts"),
    r("create_prompt", "POST", "prompts"),
    r("update_prompt", "PUT", "prompts/{id}"),
    r("delete_prompt", "DELETE", "prompts/{id}"),
    // Projects
    r("projects", "GET", "projects"),
    r("github_account", "GET", "github/account"),
    r("github_account_health", "GET", "settings/github/health"),
    r("events", "GET", "events"),
    r("branches", "GET", "branches"),
    r("runtimes", "GET", "runtimes"),
    r("providers", "GET", "providers"),
    r("usage", "GET", "usage"),
    r("usage_all", "GET", "usage/all"), // every project's spend; a filter given as an array repeats
    r("actions", "GET", "actions"),
    r("action", "POST", "actions"), // an errand on a pull request, named in `action`
    // Pull requests
    r("pulls", "GET", "pulls"),
    r("pull", "GET", "pulls/{pr}"),
    r("pull_description", "GET", "pulls/{pr}/description"),
    r("pull_files", "GET", "pulls/{pr}/files"),
    r("pull_checks", "GET", "pulls/{pr}/checks"),
    r("pull_commits", "GET", "pulls/{pr}/commits"),
    r("pull_comments", "GET", "pulls/{pr}/comments"),
    r("pull_reviews", "GET", "pulls/{pr}/reviews"),
    r("pull_review_comments", "GET", "pulls/{pr}/review-comments"),
    r("code_reviews", "GET", "pulls/{pr}/code-reviews"),
    r("code_review_rounds", "GET", "pulls/{pr}/code-review-rounds"), // the rounds and the outcome alone; the Security screen reads it per pull request
    // A person marks a stored review handled or reopens it (`handlingStatus`), or overrules a finding's `shouldFix`
    // with its `verification` and `comments` (code_reviews).
    r("update_code_review", "PATCH", "pulls/{pr}/code-reviews/{reviewId}"),
    r("update_code_review_finding", "PATCH", "pulls/{pr}/code-reviews/{reviewId}/findings/{findingId}"),
    r("code_review_decisions", "GET", "pulls/{pr}/code-review-decisions"),
    r("update_code_review_decision", "PATCH", "pulls/{pr}/code-review-decisions/{decisionId}"),
    r("review_quality", "GET", "review-quality"),
    // A person records their approval of the reviewed head (`headSha`, an optional `note`) or withdraws one of theirs;
    // each answers the requirement and the outcome computed after it (review_approvals).
    r("approve_pull", "POST", "pulls/{pr}/approvals"),
    r("pull_approvals", "GET", "pulls/{pr}/approvals"),
    r("withdraw_pull_approval", "POST", "pulls/{pr}/approvals/{approvalId}/withdraw"),
    r("merge_pull", "POST", "pulls/{pr}/merge"),
    r("update_pull", "PATCH", "pulls/{pr}"), // its `title`, `body`, `labels` and `assignees`; a list replaces the old one
    r("update_pull_branch", "POST", "pulls/{pr}/update-branch"), // merges its base into it on GitHub, at the `headSha` and `baseRef` read
    r("serve_pull", "POST", "pulls/{prNumber}/serve"),
    r("serve_branch", "POST", "branches/serve"), // ▶ Run on a branch, the default one when `branch` is absent
    // Issues
    r("issues", "GET", "issues"), // the board's open issues a page at a time past the 100 it lists: `offset`, `limit` (issue_pages)
    r("issue", "GET", "issues/{issue}"), // one issue in full: body, type, projects, sub-issues, linked pulls
    r("issue_timeline", "GET", "issues/{issue}/timeline"), // its comments and events, a `page` of 100 at a time
    r("close_issue", "POST", "issues/{issue}/close"), // `reason` completed or not_planned, and an optional `comment` posted first
    r("update_issue", "PATCH", "issues/{issue}"), // its `title`, `body`, `labels` and `assignees`, as update_pull
    r("project_board", "GET", "project-board"), // the project's GitHub Projects board as its view groups it; `fresh` skips the cache
    r("project_board_move", "POST", "project-board/move"), // a card to another column: `itemId`, and `columnId` (null for "No <field>")
    // Repository files use the project's GitHub account, with GITHUB_TOKEN fallback: every path at a `ref`
    // (the default branch when absent) with its commit, and one file's text at a `ref`, best the tree's `sha`.
    r("repo_tree", "GET", "repo/tree"),
    r("repo_file", "GET", "repo/file"),
    r("repo_archive", "GET", "repo/archive"),
    r("commit", "GET", "commits/{sha}"), // one commit and the files it changed, for walking an index back
    // Sessions. The list has no project parameter: a `repo` argument cuts the answer down here instead.
    r_filter("sessions", "GET", "sessions", "repo", "sessions"),
    r("start_session", "POST", "sessions"),
    r_set("review", "POST", "sessions", "review"),
    r_set("qa", "POST", "sessions", "qa"),
    r("session", "GET", "sessions/{sessionId}"),
    r("session_events", "GET", "sessions/{sessionId}/events"),
    r("rename", "PATCH", "sessions/{sessionId}"),
    r("delete", "DELETE", "sessions/{sessionId}"),
    r("message", "POST", "sessions/{sessionId}/messages"),
    r("drop_message", "DELETE", "sessions/{sessionId}/queue/{index}"),
    r("cancel", "POST", "sessions/{sessionId}/cancel"),
    r("close", "POST", "sessions/{sessionId}/close"),
    r("reopen", "POST", "sessions/{sessionId}/reopen"),
    r("serve", "POST", "sessions/{sessionId}/serve"),
    r("compact", "POST", "sessions/{sessionId}/compact"),
    r("clear", "POST", "sessions/{sessionId}/clear"),
    r("qa_loop", "POST", "sessions/{sessionId}/qa-loop"),
    r("link_pr", "POST", "sessions/{sessionId}/link-pr"),
    // The session's shared browser: its state, switched on and off, acted in, and watched (ApiClient::stream).
    r("browser", "GET", "sessions/{sessionId}/browser"),
    r("browser_on", "POST", "sessions/{sessionId}/browser"),
    r("browser_off", "DELETE", "sessions/{sessionId}/browser"),
    r("browser_input", "POST", "sessions/{sessionId}/browser/input"),
    r("browser_stream", "GET", "sessions/{sessionId}/browser/stream"),
    // The session's ⚡ Webhook, for an admin token: its settings, URLs and keys, changed, and its keys replaced.
    r("session_mail_wake", "GET", "sessions/{sessionId}/mail-wake"),
    r("set_session_mail_wake", "PUT", "sessions/{sessionId}/mail-wake"),
    r("session_webhook", "GET", "sessions/{sessionId}/webhook"),
    r("set_session_webhook", "PUT", "sessions/{sessionId}/webhook"),
    r("rotate_session_webhook", "POST", "sessions/{sessionId}/webhook/rotate"),
    // The Cloudflare Access service token the Run tab's browser sends to ▶ Run preview hosts; a manage token.
    r("preview_access", "GET", "preview/access"),
    // Composer. These two send raw bytes (ApiClient::upload, ApiClient::transcribe); the entries say whether the
    // server has them.
    r("upload", "POST", "uploads"),
    r("transcribe", "POST", "transcribe"),
    // Settings, for an admin token: every project with all its settings, and the values a new one starts from.
    r("settings_projects", "GET", "settings/projects"),
    r("create_project", "POST", "settings/projects"),
    r("update_project", "PUT", "settings/projects/{id}"),
    r("delete_project", "DELETE", "settings/projects/{id}"),
    r("order_projects", "PUT", "settings/projects/order"),
    // The providers sessions start on: every row, its connection and quota, its login, and a probe of an endpoint.
    r("settings_providers", "GET", "settings/providers"),
    r("create_provider", "POST", "settings/providers"),
    r("update_provider", "PUT", "settings/providers/{id}"),
    r("delete_provider", "DELETE", "settings/providers/{id}"),
    r("provider_binary_catalog", "GET", "openapi.json"),
    r("test_provider", "POST", "settings/providers/test"),
    r("provider_status", "GET", "settings/providers/{id}/status"),
    r("provider_login", "POST", "settings/providers/{id}/login"),
    r("provider_login_start", "POST", "settings/providers/{id}/login/start"),
    r("provider_login_finish", "POST", "settings/providers/{id}/login/finish"),
    // The SSH servers agents may run commands on, each held to one project; also for an admin token.
    r("ssh_requests", "GET", "ssh/requests"),
    r("ssh_decision", "POST", "ssh/requests/{id}/decision"),
    r("ssh_servers", "GET", "ssh/servers"),
    r("ssh_resources", "GET", "ssh/servers/{id}/resources"),
    r("settings_ssh_servers", "GET", "settings/ssh/servers"),
    r("create_ssh_server", "POST", "settings/ssh/servers"),
    r("update_ssh_server", "PUT", "settings/ssh/servers/{id}"),
    r("delete_ssh_server", "DELETE", "settings/ssh/servers/{id}"),
    r("issue_ssh_monitor_token", "POST", "settings/ssh/servers/{id}/monitor-token"),
    r("revoke_ssh_monitor_token", "DELETE", "settings/ssh/servers/{id}/monitor-token"),
    // A server's database login, opened: the Settings form reads the username back from it.
    r("ssh_db_credentials", "GET", "settings/ssh/servers/{id}/db-credentials"),
    // Admin registry for project GitHub identities; tokens are write-only.
    r("settings_github_accounts", "GET", "settings/github/accounts"),
    r("create_github_account", "POST", "settings/github/accounts"),
    r("update_github_account", "PUT", "settings/github/accounts/{id}"),
    r("delete_github_account", "DELETE", "settings/github/accounts/{id}"),
    // The Laravel Forge accounts: an organization, its token (write-only) and the projects it serves; admin as well.
    r("settings_forge_accounts", "GET", "settings/forge/accounts"),
    r("create_forge_account", "POST", "settings/forge/accounts"),
    r("update_forge_account", "PUT", "settings/forge/accounts/{id}"),
    r("delete_forge_account", "DELETE", "settings/forge/accounts/{id}"),
    r("home_assistant", "GET", "home-assistant"),
    r("home_assistant_entities", "GET", "home-assistant/entities"),
    r("home_assistant_entity", "GET", "home-assistant/entities/{id}"),
    r("home_assistant_services", "GET", "home-assistant/services"),
    r("home_assistant_action", "POST", "home-assistant/services/{domain}/{service}"),
    r("home_assistant_event", "POST", "home-assistant/events/{type}"),
    // Operator MCP registry; availability and admin access come from the deployed catalog.
    r("settings_mcp_servers", "GET", "settings/mcp/servers"),
    r("create_mcp_server", "POST", "settings/mcp/servers"),
    r("update_mcp_server", "PUT", "settings/mcp/servers/{id}"),
    r("delete_mcp_server", "DELETE", "settings/mcp/servers/{id}"),
    r("connect_mcp_server", "POST", "settings/mcp/servers/{id}/connect"),
    r("finish_mcp_sign_in", "POST", "settings/mcp/servers/{id}/finish-sign-in"),
    // Slack
    r("slack_requests", "GET", "slack/requests"),
    r("slack_decide", "POST", "slack/requests/{id}/decision"),
    r("slack_workspaces", "GET", "slack/workspaces"),
    r("slack_conversations", "GET", "slack/workspaces/{id}/conversations"),
    r("slack_conversation", "GET", "slack/workspaces/{id}/conversations/{channel}"),
    r("slack_messages", "GET", "slack/workspaces/{id}/conversations/{channel}/messages"),
    r("slack_send", "POST", "slack/workspaces/{id}/conversations/{channel}/messages"),
    r("slack_thread", "GET", "slack/workspaces/{id}/conversations/{channel}/threads/{ts}"),
    r("slack_people", "GET", "slack/workspaces/{id}/people"),
    r("slack_open_dm", "POST", "slack/workspaces/{id}/direct-messages"),
    r("slack_file", "GET", "slack/workspaces/{id}/files/{file}"),
    r("slack_read", "POST", "slack/workspaces/{id}/conversations/{channel}/read"),
    r("slack_events", "GET", "slack/workspaces/{id}/events"),
    r(crate::slack::WORKSPACES, "GET", "settings/slack/workspaces"),
    r(crate::slack::CREATE_WORKSPACE, "POST", "settings/slack/workspaces"),
    r(crate::slack::UPDATE_WORKSPACE, "PUT", "settings/slack/workspaces/{id}"),
    r(crate::slack::DELETE_WORKSPACE, "DELETE", "settings/slack/workspaces/{id}"),
    r("mail_messages", "GET", "mail/messages"),
    r("mail_message", "GET", "mail/accounts/{account}/messages/{id}"),
    r("reply_mail_message", "POST", "mail/accounts/{account}/messages/{id}/reply"),
    r("delete_mail_message", "DELETE", "mail/accounts/{account}/messages/{id}"),
    // Global mailbox settings; all six routes require an Admin token in the deployed catalog.
    r("settings_mail_accounts", "GET", "settings/mail/accounts"),
    r("connect_mail_account", "POST", "settings/mail/accounts/connect"),
    r("finish_mail_account", "POST", "settings/mail/accounts/connect/finish"),
    r("update_mail_account", "PUT", "settings/mail/accounts/{id}"),
    r("delete_mail_account", "DELETE", "settings/mail/accounts/{id}"),
    r("sync_mail_account", "POST", "settings/mail/accounts/{id}/sync"),
    // Laravel Forge itself, read by the server with an account's token: its servers and their sites, 100 to a page.
    r("forge_servers", "GET", "forge/accounts/{account}/servers"),
    r("forge_sites", "GET", "forge/accounts/{account}/servers/{server}/sites"),
    r("forge_site", "GET", "forge/accounts/{account}/servers/{server}/sites/{site}"),
    // A site's deploy script (`content`, `autoSource`: run with its .env loaded) and its .env, read and replaced whole.
    r("forge_deploy_script", "GET", "forge/accounts/{account}/servers/{server}/sites/{site}/deployment-script"),
    r("set_forge_deploy_script", "PUT", "forge/accounts/{account}/servers/{server}/sites/{site}/deployment-script"),
    r("forge_env", "GET", "forge/accounts/{account}/servers/{server}/sites/{site}/env"),
    r("set_forge_env", "PUT", "forge/accounts/{account}/servers/{server}/sites/{site}/env"),
    r("me_github", "GET", "me/github"),
    r("set_me_github", "PUT", "me/github"),
    r("delete_me_github", "DELETE", "me/github"),
    r("me_home_assistant", "GET", "me/home-assistant"),
    r("set_me_home_assistant", "PUT", "me/home-assistant"),
    r("delete_me_home_assistant", "DELETE", "me/home-assistant"),
    // Memories
    r("memories", "GET", "memories"),
    r("create_memory", "POST", "memories"),
    r("update_memory", "PUT", "memories/{id}"),
    r("delete_memory", "DELETE", "memories/{id}"),
    r("memory_policy", "POST", "memories/{id}/policy"),
    r("merge_memories", "POST", "memories/merge"),
    r("memories_health", "GET", "memories/health"),
    // Deployments
    r("deployments", "GET", "deployments"),
    r("deployment_config", "GET", "deployments/config"),
    r("configure_deployments", "POST", "deployments/config"),
    r("plan_deployment", "POST", "deployments/plan"),
    r("dispatch_deployment", "POST", "deployments/dispatch"),
    r("acknowledge_deployment", "POST", "deployments/acknowledge"),
    // Envoyer
    r("envoyer_accounts", "GET", "envoyer/accounts"),
    r("envoyer_projects", "GET", "envoyer/accounts/{id}/projects"),
    r("envoyer_project", "GET", "envoyer/accounts/{id}/projects/{project}"),
    r("envoyer_servers", "GET", "envoyer/accounts/{id}/projects/{project}/servers"),
    r("envoyer_deployments", "GET", "envoyer/accounts/{id}/projects/{project}/deployments"),
    r("deploy_envoyer_project", "POST", "envoyer/accounts/{id}/projects/{project}/deployments"),
    r("envoyer_deployment", "GET", "envoyer/accounts/{id}/projects/{project}/deployments/{deployment}"),
    r("settings_envoyer_accounts", "GET", "settings/envoyer/accounts"),
    r("create_envoyer_account", "POST", "settings/envoyer/accounts"),
    r("update_envoyer_account", "PUT", "settings/envoyer/accounts/{id}"),
    r("delete_envoyer_account", "DELETE", "settings/envoyer/accounts/{id}"),
    // WhatsApp
    r("whatsapp_accounts", "GET", "whatsapp/accounts"),
    r("whatsapp_account", "GET", "whatsapp/accounts/{id}"),
    r("whatsapp_start", "POST", "whatsapp/accounts/{id}/start"),
    r("whatsapp_qr", "GET", "whatsapp/accounts/{id}/qr"),
    r("whatsapp_logout", "POST", "whatsapp/accounts/{id}/logout"),
    r("whatsapp_conversations", "GET", "whatsapp/accounts/{id}/conversations"),
    r("whatsapp_messages", "GET", "whatsapp/accounts/{id}/conversations/{chat}/messages"),
    r("whatsapp_send", "POST", "whatsapp/accounts/{id}/conversations/{chat}/messages"),
    r("whatsapp_read", "POST", "whatsapp/accounts/{id}/conversations/{chat}/read"),
    r("whatsapp_media", "GET", "whatsapp/accounts/{id}/conversations/{chat}/messages/{message}/media"),
    // Server administration.
    r("settings_users", "GET", "users"),
    r("settings_shares", "GET", "settings/shares"),
    r("set_settings_shares", "PUT", "settings/shares"),
    r("maintenance", "GET", "maintenance"),
    r("set_maintenance", "POST", "maintenance"),
    r("settings_templates", "GET", "settings/templates"),
    r("set_settings_templates", "PUT", "settings/templates"),
    r("settings_ci_rates", "GET", "settings/ci-rates"),
    r("set_settings_ci_rates", "PUT", "settings/ci-rates"),
    r("settings_workspaces", "GET", "settings/workspaces"),
    r("clean_settings_workspace", "POST", "settings/workspaces/{slot}/clean"),
    r("reset_settings_workspace_setup", "POST", "settings/workspaces/{slot}/reset-setup"),
    r("project_update_status", "GET", "settings/projects/{id}/update"),
    r("run_project_update", "POST", "settings/projects/{id}/update"),
    r("project_backup_status", "GET", "settings/projects/{id}/backup"),
    r("run_project_backup", "POST", "settings/projects/{id}/backup"),
    // Session tools.
    r("sessionsBtw", "POST", "sessions/{id}/btw"),
    r("sessionsAlarms", "GET", "sessions/{id}/alarms"),
    r("sessionsCreateAlarm", "POST", "sessions/{id}/alarms"),
    r("sessionsDeleteAlarm", "DELETE", "sessions/{id}/alarms/{alarmId}"),
    r("sessionsRecovery", "GET", "sessions/{id}/recovery"),
    r("sessionsResume", "POST", "sessions/{id}/recovery"),
    r("session-filesPublish", "POST", "sessions/{id}/files"), // Raw bytes, name in the query.
    r("tasksGet", "GET", "tasks/{id}"),
    // Preview and QA recordings.
    r("sessionsPreview", "GET", "sessions/{id}/preview"),
    r("sessionsPreviewFeedback", "POST", "sessions/{id}/preview/feedback"),
    r("sessionsBrowserScreenshot", "GET", "sessions/{id}/browser/screenshot"),
    r("videosGet", "GET", "videos/{file}"),
];

/// The table entry for a call name, or `None` for a name this app does not make.
pub fn api_route(name: &str) -> Option<&'static ApiRoute> {
    ROUTES.iter().find(|r| r.name == name)
}

/// Percent-encodes everything but ASCII letters, digits and `-_.~`.
pub fn url_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for &c in s.as_bytes() {
        if c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.' | b'~') {
            out.push(c as char);
        } else {
            out.push_str(&format!("%{c:02X}"));
        }
    }
    out
}

/// A string or number as it goes in a URL, or `None` for anything else (and for an empty string or a fraction in a
/// path). Booleans go in a query as 1 or 0.
fn url_value(v: &Json, in_path: bool) -> Option<String> {
    if let Some(s) = v.str() {
        return (!(in_path && s.is_empty())).then(|| url_encode(s));
    }
    if let Some(n) = v.num().filter(|n| n.is_finite()) {
        if n == n.floor() && n.abs() < 1e15 {
            return Some(format!("{n:.0}"));
        }
        return (!in_path).then(|| format_g(n, 17));
    }
    if !in_path && let Some(b) = v.as_bool() {
        return Some(if b { "1" } else { "0" }.into());
    }
    None
}

/// The route's path with its `{}` filled from `rest`, which loses those arguments; a 400 when one is missing.
fn fill_path(route: &ApiRoute, rest: &mut Json) -> Result<String, ApiError> {
    let mut path = String::new();
    let mut p = route.path;
    while let Some(open) = p.find('{') {
        path.push_str(&p[..open]);
        let close = open + p[open..].find('}').expect("route parameters are closed");
        let arg = &p[open + 1..close];
        let value = if route.name == "videosGet" {
            // The server's wildcard takes path segments, and OpenAPI renders it as {file}.
            rest.get(arg).str_nonempty().filter(|file| file.split('/').all(crate::preview::video_segment))
                .map(|file| file.split('/').map(url_encode).collect::<Vec<_>>().join("/"))
        } else {
            url_value(rest.get(arg), true)
        }.ok_or_else(|| ApiError::http(400, &format!("Missing argument: {arg}")))?;
        path.push_str(&value);
        rest.remove(arg);
        p = &p[close + 1..];
    }
    path.push_str(p);
    Ok(path)
}

/// The rest of the arguments as a query string after the path. An array is a repeatable parameter: `project=a&project=b`.
fn append_query(rest: &Json, path: &mut String) {
    let mut sep = '?';
    for (key, arg) in rest.entries() {
        let key = url_encode(key);
        let values: &[Json] = if arg.is_array() { arg.items() } else { std::slice::from_ref(arg) };
        for v in values {
            let Some(value) = url_value(v, false) else { continue };
            path.push(sep);
            path.push_str(&key);
            path.push('=');
            path.push_str(&value);
            sep = '&';
        }
    }
}

// MARK: - Retry-After

fn month_index(m: &str) -> i32 {
    const NAMES: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    NAMES.iter().position(|n| n.eq_ignore_ascii_case(m)).map_or(0, |i| i as i32 + 1)
}

/// A little of `sscanf`, enough for `"%3s, %d %3s %d %d:%d:%d %7s"`.
struct Scan<'a> {
    s: &'a [u8],
    p: usize,
}

impl Scan<'_> {
    fn skip_ws(&mut self) {
        while self.p < self.s.len() && crate::strutil::is_space(self.s[self.p]) {
            self.p += 1;
        }
    }
    /// `%Ns`: skips whitespace, then reads 1..=max non-whitespace bytes.
    fn word(&mut self, max: usize) -> Option<String> {
        self.skip_ws();
        let start = self.p;
        while self.p < self.s.len() && self.p - start < max && !crate::strutil::is_space(self.s[self.p]) {
            self.p += 1;
        }
        (self.p > start).then(|| String::from_utf8_lossy(&self.s[start..self.p]).into_owned())
    }
    /// `%d`: skips whitespace, an optional sign, then at least one digit.
    fn int(&mut self) -> Option<i64> {
        self.skip_ws();
        let start = self.p;
        if matches!(self.s.get(self.p), Some(b'+' | b'-')) {
            self.p += 1;
        }
        let digits = self.p;
        while self.p < self.s.len() && self.s[self.p].is_ascii_digit() {
            self.p += 1;
        }
        if self.p == digits {
            return None;
        }
        std::str::from_utf8(&self.s[start..self.p]).ok()?.parse::<i64>().ok().map(|n| n.clamp(i32::MIN as i64, i32::MAX as i64))
    }
    fn literal(&mut self, c: u8) -> Option<()> {
        (self.s.get(self.p) == Some(&c)).then(|| self.p += 1)
    }
}

fn http_date(text: &str) -> Option<i64> {
    let mut sc = Scan { s: text.as_bytes(), p: 0 };
    sc.word(3)?;
    sc.literal(b',')?;
    let day = sc.int()?;
    let month = sc.word(3)?;
    let year = sc.int()?;
    let h = sc.int()?;
    sc.literal(b':')?;
    let mi = sc.int()?;
    sc.literal(b':')?;
    let s = sc.int()?;
    sc.word(7)?;
    let m = month_index(&month);
    if m == 0 {
        return None;
    }
    board_date_parse(&format!("{year:04}-{m:02}-{day:02}T{h:02}:{mi:02}:{s:02}Z"))
}

/// C's `strtod` over the whole text: decimal forms Rust reads, plus the hexadecimal ones C also takes.
fn strtod_whole(text: &str) -> Option<f64> {
    let (sign, body) = match text.as_bytes().first() {
        Some(b'-') => (-1.0, &text[1..]),
        Some(b'+') => (1.0, &text[1..]),
        _ => (1.0, text),
    };
    if let Some(hex) = body.strip_prefix("0x").or_else(|| body.strip_prefix("0X")) {
        let (int, frac) = hex.split_once('.').unwrap_or((hex, ""));
        if (int.is_empty() && frac.is_empty()) || !int.chars().chain(frac.chars()).all(|c| c.is_ascii_hexdigit()) {
            return None;
        }
        let mut v = 0f64;
        for c in int.chars() {
            v = v * 16.0 + c.to_digit(16)? as f64;
        }
        let mut scale = 1.0 / 16.0;
        for c in frac.chars() {
            v += c.to_digit(16)? as f64 * scale;
            scale /= 16.0;
        }
        return Some(sign * v);
    }
    if body.starts_with(['+', '-']) {
        return None;
    }
    body.parse::<f64>().ok().map(|v| sign * v)
}

/// Seconds to wait from a Retry-After header (delta-seconds or an HTTP date, against `now` in seconds since 1970), or
/// -1 when it cannot be read. Never negative otherwise.
pub fn api_retry_after(value: Option<&str>, now: i64) -> f64 {
    let Some(value) = value else { return -1.0 };
    let trimmed = crate::strutil::trim(value);
    if trimmed.is_empty() {
        return -1.0;
    }
    if let Some(seconds) = strtod_whole(trimmed).filter(|s| s.is_finite()) {
        return seconds.max(0.0);
    }
    // "Thu, 01 Jan 1970 00:02:00 GMT"
    match http_date(trimmed) {
        Some(when) => ((when - now) as f64).max(0.0),
        None => -1.0,
    }
}

// MARK: - WinHTTP transport

/// The Win32 code an error carries (`HRESULT_FROM_WIN32` undone), or the HRESULT itself.
pub(crate) fn win32_code(e: &windows::core::Error) -> u32 {
    let hr = e.code().0 as u32;
    if hr & 0xFFFF_0000 == 0x8007_0000 { hr & 0xFFFF } else { hr }
}

/// What a WinHTTP or system error code should say.
pub fn api_winhttp_error_text(code: u32) -> String {
    use windows::Win32::Networking::WinHttp::*;
    match code {
        ERROR_WINHTTP_TIMEOUT => return "The request timed out.".into(),
        ERROR_WINHTTP_CANNOT_CONNECT => return "Could not connect to the server.".into(),
        ERROR_WINHTTP_NAME_NOT_RESOLVED => return "The server address could not be found.".into(),
        ERROR_WINHTTP_CONNECTION_ERROR => return "The connection with the server was interrupted.".into(),
        ERROR_WINHTTP_SECURE_FAILURE => return "The server\u{2019}s certificate could not be verified.".into(),
        ERROR_WINHTTP_OPERATION_CANCELLED => return "The request was cancelled.".into(),
        _ => {}
    }
    use windows::Win32::Foundation::{HLOCAL, LocalFree};
    use windows::Win32::System::Diagnostics::Debug::*;
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    let module_name = utf8_to_wide("winhttp.dll");
    // SAFETY: a NUL-terminated module name; the handle is not freed (GetModuleHandle takes no reference).
    let module = unsafe { GetModuleHandleW(windows::core::PCWSTR(module_name.as_ptr())) }.ok();
    let mut flags = FORMAT_MESSAGE_ALLOCATE_BUFFER | FORMAT_MESSAGE_IGNORE_INSERTS | FORMAT_MESSAGE_FROM_SYSTEM;
    if module.is_some() {
        flags |= FORMAT_MESSAGE_FROM_HMODULE;
    }
    let mut buffer: *mut u16 = std::ptr::null_mut();
    // SAFETY: with ALLOCATE_BUFFER the system writes a LocalAlloc'd pointer into `buffer`, freed below.
    let n = unsafe {
        FormatMessageW(
            flags,
            module.map(|m| m.0 as *const c_void),
            code,
            0,
            windows::core::PWSTR(&mut buffer as *mut *mut u16 as *mut u16),
            0,
            None,
        )
    };
    if n != 0 && !buffer.is_null() {
        // SAFETY: FormatMessageW wrote n characters there.
        let text = wide_to_utf8(unsafe { std::slice::from_raw_parts(buffer, n as usize) });
        // SAFETY: the buffer FormatMessageW allocated.
        unsafe {
            let _ = LocalFree(Some(HLOCAL(buffer as *mut c_void)));
        }
        return crate::strutil::trim(&text).to_string();
    }
    format!("The network request failed (error {code}).")
}

/// A response header of a WinHTTP request (a `WINHTTP_QUERY_*`), or `None` without one.
///
/// # Safety
/// `request` must be a live WinHTTP request handle with a response received.
pub unsafe fn api_winhttp_header(request: *mut c_void, info: u32) -> Option<String> {
    use windows::Win32::Networking::WinHttp::WinHttpQueryHeaders;
    let mut size = 0u32;
    // SAFETY: a size query with no buffer; the caller guarantees the handle.
    let probe = unsafe { WinHttpQueryHeaders(request, info, windows::core::PCWSTR::null(), None, &mut size, std::ptr::null_mut()) };
    let insufficient = matches!(&probe, Err(e) if win32_code(e) == windows::Win32::Foundation::ERROR_INSUFFICIENT_BUFFER.0);
    if !insufficient || size == 0 {
        return None;
    }
    let mut buffer = vec![0u16; size as usize / 2 + 1];
    // SAFETY: the buffer holds `size` bytes.
    unsafe {
        WinHttpQueryHeaders(request, info, windows::core::PCWSTR::null(), Some(buffer.as_mut_ptr() as *mut c_void), &mut size, std::ptr::null_mut())
            .ok()?;
    }
    buffer.truncate(size as usize / 2);
    Some(wide_to_utf8(&buffer))
}

/// The parts of an HTTPS URL WinHTTP needs: host, port and path with query.
fn crack_https(url: &str) -> Option<(Vec<u16>, u16, Vec<u16>)> {
    crack_https_within(url, 255, 4095)
}

/// [`crack_https`] with room for a host of `host_max` and a path of `path_max` UTF-16 units; `None` for a longer one.
pub(crate) fn crack_https_within(url: &str, host_max: usize, path_max: usize) -> Option<(Vec<u16>, u16, Vec<u16>)> {
    use windows::Win32::Networking::WinHttp::*;
    let wurl = utf8_to_wide(url);
    let mut host = vec![0u16; host_max + 1];
    let mut path = vec![0u16; path_max + 1];
    let mut parts = URL_COMPONENTS {
        dwStructSize: std::mem::size_of::<URL_COMPONENTS>() as u32,
        lpszHostName: windows::core::PWSTR(host.as_mut_ptr()),
        dwHostNameLength: host_max as u32,
        lpszUrlPath: windows::core::PWSTR(path.as_mut_ptr()),
        dwUrlPathLength: path_max as u32,
        ..Default::default()
    };
    // SAFETY: the buffers outlive the call and their lengths leave room for the NUL.
    unsafe { WinHttpCrackUrl(&wurl[..wurl.len() - 1], 0, &mut parts) }.ok()?;
    if parts.nScheme != WINHTTP_INTERNET_SCHEME_HTTPS {
        return None;
    }
    host.truncate(parts.dwHostNameLength as usize);
    host.push(0);
    path.truncate(parts.dwUrlPathLength as usize);
    path.push(0);
    Some((host, parts.nPort, path))
}

/// Closes WinHTTP handles on every path out.
struct Handles {
    own_session: *mut c_void,
    connection: *mut c_void,
    request: *mut c_void,
    cancel_owned: Option<*const ApiStreamCancel>,
}

impl Drop for Handles {
    fn drop(&mut self) {
        use windows::Win32::Networking::WinHttp::WinHttpCloseHandle;
        // SAFETY: each handle was opened here and is closed once; a registered request is closed through its cancel,
        // which knows whether a cancel closed it first. The cancel outlives the request (the caller's borrow).
        unsafe {
            if !self.request.is_null() {
                match self.cancel_owned {
                    Some(c) => (*c).close(self.request),
                    None => {
                        let _ = WinHttpCloseHandle(self.request);
                    }
                }
            }
            if !self.connection.is_null() {
                let _ = WinHttpCloseHandle(self.connection);
            }
            if !self.own_session.is_null() {
                let _ = WinHttpCloseHandle(self.own_session);
            }
        }
    }
}

/// Opens a secure request with cookies, redirects, authentication prompts and keep-alive off.
///
/// # Safety
/// `connection` must be a live WinHTTP connection handle.
unsafe fn open_request(connection: *mut c_void, method: &str, path: &[u16]) -> windows::core::Result<*mut c_void> {
    use windows::Win32::Networking::WinHttp::*;
    let wmethod = utf8_to_wide(method);
    // SAFETY: NUL-terminated strings that outlive the call.
    let request = unsafe {
        WinHttpOpenRequest(
            connection,
            windows::core::PCWSTR(wmethod.as_ptr()),
            windows::core::PCWSTR(path.as_ptr()),
            windows::core::PCWSTR::null(),
            windows::core::PCWSTR::null(),
            std::ptr::null(),
            WINHTTP_FLAG_SECURE | WINHTTP_FLAG_REFRESH,
        )
    };
    if request.is_null() {
        return Err(windows::core::Error::from_thread());
    }
    let disabled = WINHTTP_DISABLE_COOKIES | WINHTTP_DISABLE_REDIRECTS | WINHTTP_DISABLE_AUTHENTICATION | WINHTTP_DISABLE_KEEP_ALIVE;
    // SAFETY: a live request handle and DWORD options.
    unsafe {
        let _ = set_dword_option(request, WINHTTP_OPTION_DISABLE_FEATURE, disabled);
        let _ = set_dword_option(request, WINHTTP_OPTION_REDIRECT_POLICY, WINHTTP_OPTION_REDIRECT_POLICY_NEVER);
    }
    Ok(request)
}

/// The real network: WinHTTP over the client's session, HTTPS only, nothing followed, cached or remembered.
pub struct WinHttpTransport {
    pub session: Option<Arc<WinHttpSession>>,
}

impl Transport for WinHttpTransport {
    fn round_trip(&self, r: &TransportRequest<'_>) -> Result<TransportResponse, Option<String>> {
        let session = self.session.as_ref().map_or(std::ptr::null_mut(), |s| s.handle());
        // SAFETY: the session (when any) is kept alive by self for the call.
        unsafe { winhttp_round_trip(session, r) }
    }

    fn stream(
        &self,
        url: &str,
        token: &str,
        cancel: &ApiStreamCancel,
        opened: &mut dyn FnMut(),
        emit: &mut dyn FnMut(&str, &[u8]),
    ) -> Result<(), ApiError> {
        let session = self.session.as_ref().map_or(std::ptr::null_mut(), |s| s.handle());
        // SAFETY: the session outlives the call; winhttp_stream closes every handle it opens.
        unsafe { winhttp_stream(session, url, token, cancel, opened, emit) }
    }
}

/// # Safety
/// `session` must be null or a live WinHTTP session handle.
unsafe fn winhttp_round_trip(session: *mut c_void, r: &TransportRequest<'_>) -> Result<TransportResponse, Option<String>> {
    use windows::Win32::Networking::WinHttp::*;
    let mut h = Handles { own_session: std::ptr::null_mut(), connection: std::ptr::null_mut(), request: std::ptr::null_mut(), cancel_owned: None };
    let error_text = |e: &windows::core::Error| Some(api_winhttp_error_text(win32_code(e)));
    let mut session = session;
    if session.is_null() {
        let agent = utf8_to_wide(USER_AGENT);
        // SAFETY: a NUL-terminated agent string.
        h.own_session = unsafe {
            WinHttpOpen(windows::core::PCWSTR(agent.as_ptr()), WINHTTP_ACCESS_TYPE_DEFAULT_PROXY, windows::core::PCWSTR::null(), windows::core::PCWSTR::null(), 0)
        };
        if h.own_session.is_null() {
            return Err(error_text(&windows::core::Error::from_thread()));
        }
        session = h.own_session;
    }
    let Some((host, port, path)) = crack_https(r.url) else {
        return Err(Some("The server address is not an HTTPS URL.".into()));
    };
    // SAFETY: a live session and a NUL-terminated host name.
    h.connection = unsafe { WinHttpConnect(session, windows::core::PCWSTR(host.as_ptr()), port, 0) };
    if h.connection.is_null() {
        return Err(error_text(&windows::core::Error::from_thread()));
    }
    // SAFETY: a live connection.
    h.request = unsafe { open_request(h.connection, r.method, &path) }.map_err(|e| error_text(&e))?;
    let timeout = if r.timeout_ms > 0 { r.timeout_ms } else { REQUEST_TIMEOUT_MS };
    // SAFETY: a live request handle.
    unsafe {
        let _ = WinHttpSetTimeouts(h.request, REQUEST_TIMEOUT_MS, REQUEST_TIMEOUT_MS, REQUEST_TIMEOUT_MS, timeout);
    }
    let block: String = r.headers.iter().map(|(n, v)| format!("{n}: {v}\r\n")).collect();
    let mut wheaders = utf8_to_wide(&block);
    if let Some(cancel) = r.cancel {
        if !cancel.register(h.request) {
            wipe_wide(&mut wheaders);
            return Err(None);
        }
        h.cancel_owned = Some(cancel as *const ApiStreamCancel);
    }
    let body_len = r.body.len() as u32;
    // A cancellable upload goes in bounded chunks so a cancel stops it between them, without another whole-file buffer.
    let inline = r.cancel.is_none() && !r.body.is_empty();
    // SAFETY: the header block and body outlive the call; lengths match the buffers.
    let sent = unsafe {
        WinHttpSendRequest(
            h.request,
            (wheaders.len() > 1).then(|| &wheaders[..wheaders.len() - 1]),
            inline.then_some(r.body.as_ptr() as *const c_void),
            if r.cancel.is_some() { 0 } else { body_len },
            body_len,
            0,
        )
    };
    wipe_wide(&mut wheaders);
    sent.map_err(|e| error_text(&e))?;
    let mut offset = if r.cancel.is_some() { 0 } else { r.body.len() };
    while offset < r.body.len() {
        if r.cancel.is_some_and(ApiStreamCancel::is_cancelled) {
            return Err(None);
        }
        let chunk = (r.body.len() - offset).min(1 << 20) as u32;
        let mut written = 0u32;
        // SAFETY: the chunk lies inside the body.
        let ok = unsafe { WinHttpWriteData(h.request, Some(r.body[offset..].as_ptr() as *const c_void), chunk, &mut written) };
        match ok {
            Ok(()) if written > 0 => offset += written as usize,
            Ok(()) => return Err(Some(api_winhttp_error_text(0))),
            Err(e) => return Err(error_text(&e)),
        }
    }
    // SAFETY: a live request handle.
    unsafe { WinHttpReceiveResponse(h.request, std::ptr::null_mut()) }.map_err(|e| error_text(&e))?;
    let mut code = 0u32;
    let mut size = 4u32;
    // SAFETY: a DWORD buffer for a numeric query.
    unsafe {
        WinHttpQueryHeaders(
            h.request,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            windows::core::PCWSTR::null(),
            Some(&mut code as *mut u32 as *mut c_void),
            &mut size,
            std::ptr::null_mut(),
        )
    }
    .map_err(|e| error_text(&e))?;
    // SAFETY: a live request with its response received.
    let (content_type, retry_after) =
        unsafe { (api_winhttp_header(h.request, WINHTTP_QUERY_CONTENT_TYPE), api_winhttp_header(h.request, WINHTTP_QUERY_RETRY_AFTER)) };
    // The server may cut an archive transfer short after sending its headers.
    let length = if code == 200 && content_type.as_deref() == Some("application/gzip") {
        // SAFETY: a live request with its response received.
        unsafe { api_winhttp_header(h.request, WINHTTP_QUERY_CONTENT_LENGTH) }.and_then(|length| length.parse::<usize>().ok())
    } else {
        None
    };
    let mut data: Vec<u8> = Vec::new();
    loop {
        let mut available = 0u32;
        // SAFETY: a live request handle.
        unsafe { WinHttpQueryDataAvailable(h.request, &mut available) }.map_err(|e| error_text(&e))?;
        if available == 0 {
            break;
        }
        let start = data.len();
        if available as usize > r.response_limit - start {
            wipe_bytes(&mut data);
            return Err(Some("The response is too large.".into()));
        }
        data.resize(start + available as usize, 0);
        let mut read = 0u32;
        // SAFETY: room for `available` bytes at `start`.
        unsafe { WinHttpReadData(h.request, data[start..].as_mut_ptr() as *mut c_void, available, &mut read) }
            .map_err(|e| error_text(&e))?;
        data.truncate(start + read as usize);
        if read == 0 {
            break;
        }
    }
    if length.is_some_and(|length| length != data.len()) {
        return Err(Some("The archive download ended before the file was complete.".to_string()));
    }
    Ok(TransportResponse { status: code as i32, content_type, retry_after, body: data })
}

fn wipe_wide(w: &mut Vec<u16>) {
    for c in w.iter_mut() {
        // SAFETY: a valid pointer to an element we own.
        unsafe { std::ptr::write_volatile(c, 0) };
    }
    w.clear();
}

/// # Safety
/// `session` must be null or a live WinHTTP session handle.
unsafe fn winhttp_stream(
    session: *mut c_void,
    url: &str,
    token: &str,
    cancel: &ApiStreamCancel,
    opened: &mut dyn FnMut(),
    emit: &mut dyn FnMut(&str, &[u8]),
) -> Result<(), ApiError> {
    use windows::Win32::Networking::WinHttp::*;
    let network = |e: &windows::core::Error| ApiError::network(&api_winhttp_error_text(win32_code(e)));
    let Some((host, port, path)) = (!session.is_null()).then(|| crack_https(url)).flatten() else {
        return Err(ApiError::network("The server address is not an HTTPS URL."));
    };
    let mut h = Handles { own_session: std::ptr::null_mut(), connection: std::ptr::null_mut(), request: std::ptr::null_mut(), cancel_owned: None };
    // SAFETY: a live session and a NUL-terminated host name.
    h.connection = unsafe { WinHttpConnect(session, windows::core::PCWSTR(host.as_ptr()), port, 0) };
    if h.connection.is_null() {
        return Err(network(&windows::core::Error::from_thread()));
    }
    // SAFETY: a live connection.
    h.request = unsafe { open_request(h.connection, "GET", &path) }.map_err(|e| network(&e))?;
    if !cancel.register(h.request) {
        // SAFETY: never registered, so ours to close.
        unsafe {
            let _ = WinHttpCloseHandle(h.request);
        }
        h.request = std::ptr::null_mut();
        return Err(ApiError::cancelled());
    }
    h.cancel_owned = Some(cancel as *const ApiStreamCancel);
    let failed = |e: &windows::core::Error| if cancel.is_cancelled() { ApiError::cancelled() } else { network(e) };
    // The server pings every 25 seconds: a minute of silence is a connection that went away.
    // SAFETY: a live request handle.
    unsafe {
        let _ = WinHttpSetTimeouts(h.request, REQUEST_TIMEOUT_MS, REQUEST_TIMEOUT_MS, REQUEST_TIMEOUT_MS, 60000);
    }
    let mut headers = format!("Authorization: Bearer {token}\r\nAccept: text/event-stream\r\nCache-Control: no-cache\r\n");
    let mut wheaders = utf8_to_wide(&headers);
    wipe_string(&mut headers);
    // SAFETY: the header block outlives the call.
    let sent = unsafe { WinHttpSendRequest(h.request, Some(&wheaders[..wheaders.len() - 1]), None, 0, 0, 0) };
    wipe_wide(&mut wheaders);
    sent.map_err(|e| failed(&e))?;
    // SAFETY: a live request handle.
    unsafe { WinHttpReceiveResponse(h.request, std::ptr::null_mut()) }.map_err(|e| failed(&e))?;
    let mut code = 0u32;
    let mut size = 4u32;
    // SAFETY: a DWORD buffer for a numeric query.
    unsafe {
        WinHttpQueryHeaders(
            h.request,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            windows::core::PCWSTR::null(),
            Some(&mut code as *mut u32 as *mut c_void),
            &mut size,
            std::ptr::null_mut(),
        )
    }
    .map_err(|e| failed(&e))?;
    if !(200..300).contains(&code) {
        // The refusal's own words, as a JSON body says them.
        // SAFETY: a live request with its response received.
        let (kind, retry) =
            unsafe { (api_winhttp_header(h.request, WINHTTP_QUERY_CONTENT_TYPE), api_winhttp_header(h.request, WINHTTP_QUERY_RETRY_AFTER)) };
        let mut body = vec![0u8; 4095];
        let mut total = 0usize;
        while total < body.len() {
            let mut got = 0u32;
            // SAFETY: room for the rest of the buffer.
            let ok = unsafe { WinHttpReadData(h.request, body[total..].as_mut_ptr() as *mut c_void, (body.len() - total) as u32, &mut got) };
            if ok.is_err() || got == 0 {
                break;
            }
            total += got as usize;
        }
        body.truncate(total);
        if (300..400).contains(&code) {
            return Err(ApiError::new(ApiErrorKind::Redirected, code as i32, None, -1.0));
        }
        let payload = if kind.as_deref().is_some_and(|t| crate::strutil::icontains(t, "json")) { Json::parse(&body) } else { None };
        return Err(http_refusal(code as i32, payload.as_ref(), retry.as_deref()));
    }
    // SAFETY: a live request with its response received.
    let content_type = unsafe { api_winhttp_header(h.request, WINHTTP_QUERY_CONTENT_TYPE) };
    if !content_type.as_deref().is_some_and(|t| crate::strutil::icontains(t, "text/event-stream")) {
        return Err(ApiError::new(ApiErrorKind::NonJson, code as i32, None, -1.0));
    }
    opened();
    let mut parser = SseParser::new();
    let mut buffer = vec![0u8; 16384];
    loop {
        // Asked for more than has arrived, a read waits to fill the buffer: a small event (tabs, closed) would sit in
        // it until the next frame. So it asks what is there first, which returns as soon as anything is.
        let mut available = 0u32;
        // SAFETY: a live request handle (a cancel closing it makes this fail, which is reported as cancelled).
        unsafe { WinHttpQueryDataAvailable(h.request, &mut available) }.map_err(|e| failed(&e))?;
        if available == 0 {
            return Ok(());
        }
        let mut got = 0u32;
        let want = available.min(buffer.len() as u32);
        // SAFETY: room for `want` bytes.
        unsafe { WinHttpReadData(h.request, buffer.as_mut_ptr() as *mut c_void, want, &mut got) }.map_err(|e| failed(&e))?;
        if got == 0 {
            return Ok(());
        }
        parser.feed(&buffer[..got as usize], emit);
    }
}
