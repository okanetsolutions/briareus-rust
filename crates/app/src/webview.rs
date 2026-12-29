//! Port of app/webview.c: an embedded browser, Microsoft Edge WebView2, driven through its COM interfaces without the
//! SDK or WebView2Loader.dll. The installed Evergreen runtime is found in the registry and its
//! EmbeddedBrowserWebView.dll is loaded directly.
//!
//! The few interface methods this app calls are reached by their slot in the vtable, as the C does; the slots follow
//! WebView2.h (ICoreWebView2Environment, ICoreWebView2Controller, ICoreWebView2), whose published interfaces never
//! change order. The completion and event handlers are hand-rolled COM objects (QueryInterface, AddRef, Release and
//! one Invoke), each holding the browser's state alive as the C handlers hold a reference on the `WebView`.
//!
//! All of it runs on the UI thread: WebView2 calls its handlers back from the thread's message loop.

use briareus_core::api::preview_access_applies;
use briareus_core::strutil::{utf8_to_wide, wide_to_utf8};
use std::cell::{Cell, OnceCell, RefCell};
use std::ffi::c_void;
use std::rc::{Rc, Weak};
use std::sync::OnceLock;
use windows::Win32::Foundation::{E_POINTER, HWND, RECT, S_OK};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::LibraryLoader::{GetProcAddress, LOAD_WITH_ALTERED_SEARCH_PATH, LoadLibraryExW};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RRF_SUBKEY_WOW6432KEY, RegGetValueW};
use windows::Win32::UI::Shell::{FOLDERID_LocalAppData, KNOWN_FOLDER_FLAG, SHCreateMemStream, SHGetKnownFolderPath};
use windows::core::{BOOL, GUID, HRESULT, IUnknown, Interface, PCWSTR, PWSTR, s, w};

// ICoreWebView2Environment
const ENV_CREATE_CONTROLLER: usize = 3;
const ENV_CREATE_RESOURCE_RESPONSE: usize = 4;
// ICoreWebView2Controller
const CTRL_PUT_IS_VISIBLE: usize = 4;
const CTRL_PUT_BOUNDS: usize = 6;
const CTRL_PUT_PARENT_WINDOW: usize = 22;
const CTRL_CLOSE: usize = 24;
const CTRL_GET_CORE: usize = 25;
// ICoreWebView2
const CORE_GET_SOURCE: usize = 4;
const CORE_NAVIGATE: usize = 5;
const CORE_NAVIGATE_TO_STRING: usize = 6;
const CORE_ADD_NAVIGATION_STARTING: usize = 7;
const CORE_ADD_SOURCE_CHANGED: usize = 11;
const CORE_ADD_HISTORY_CHANGED: usize = 13;
const CORE_ADD_NAVIGATION_COMPLETED: usize = 15;
const CORE_EXECUTE_SCRIPT: usize = 29;
const CORE_RELOAD: usize = 31;
const CORE_GET_CAN_GO_BACK: usize = 38;
const CORE_GET_CAN_GO_FORWARD: usize = 39;
const CORE_GO_BACK: usize = 40;
const CORE_GO_FORWARD: usize = 41;
const CORE_ADD_TITLE_CHANGED: usize = 46;
const CORE_ADD_WEB_RESOURCE_REQUESTED: usize = 55;
const CORE_ADD_WEB_RESOURCE_REQUESTED_FILTER: usize = 57;
// ICoreWebView2WebResourceRequestedEventArgs, ICoreWebView2WebResourceRequest, ICoreWebView2HttpRequestHeaders
const ARGS_GET_REQUEST: usize = 3;
const ARGS_PUT_RESPONSE: usize = 5;
const REQUEST_GET_URI: usize = 3;
const REQUEST_GET_METHOD: usize = 5;
const REQUEST_GET_HEADERS: usize = 9;
const HEADERS_SET_HEADER: usize = 6;
// ICoreWebView2NavigationStartingEventArgs
const STARTING_GET_URI: usize = 3;
const STARTING_GET_IS_REDIRECTED: usize = 5;
const STARTING_GET_NAVIGATION_ID: usize = 9;
// ICoreWebView2NavigationCompletedEventArgs, ICoreWebView2NavigationCompletedEventArgs2
const COMPLETED_GET_WEB_ERROR_STATUS: usize = 4;
const COMPLETED_GET_NAVIGATION_ID: usize = 5;
const COMPLETED2_GET_HTTP_STATUS_CODE: usize = 6;
const COMPLETED_ARGS_2: GUID = GUID::from_u128(0xfdf8b738_ee1e_4db2_a329_8d7d7b74d792);
// COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_DOCUMENT
const RESOURCE_CONTEXT_ALL: i32 = 0;
const RESOURCE_CONTEXT_DOCUMENT: i32 = 1;
// COREWEBVIEW2_WEB_ERROR_STATUS, the ones where nothing answered. A navigation that became a download ends in
// CONNECTION_ABORTED (9) and one that gave way to another in OPERATION_CANCELED (14): neither is a failure.
pub(crate) const WEB_ERROR_SERVER_UNREACHABLE: i32 = 6;
pub(crate) const WEB_ERROR_TIMEOUT: i32 = 7;
pub(crate) const WEB_ERROR_INVALID_SERVER_RESPONSE: i32 = 8;
pub(crate) const WEB_ERROR_CONNECTION_RESET: i32 = 10;
pub(crate) const WEB_ERROR_DISCONNECTED: i32 = 11;
pub(crate) const WEB_ERROR_CANNOT_CONNECT: i32 = 12;
pub(crate) const WEB_ERROR_HOST_NAME_NOT_RESOLVED: i32 = 13;

/// Whether the page is Cloudflare's own error page. A 503 may be the app's (maintenance mode) or Cloudflare's, and
/// Cloudflare documents its name in the page as what tells them apart. Only where its pages write it: an app's page may
/// mention Cloudflare too, in the address of a script.
const CLOUDFLARE_PAGE_SCRIPT: &str = "!!document.querySelector('#cf-wrapper, #cf-error-details') || \
    Array.from(document.querySelectorAll('center')).some(e => /^cloudflare(-nginx)?$/i.test(e.textContent.trim()))";

/// Intercepted only by the player that owns the downloaded recording.
pub(crate) const VIDEO_RESOURCE_URL: &str = "https://briareus-video.invalid/recording.webm";

/// The Cloudflare Access service token (`GET /preview/access`): sent as CF-Access-Client-Id and CF-Access-Client-Secret
/// with every request to a host ending in `.` + `host_suffix`, and to no other (C `WebViewAccess`). It is copied.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WebViewAccess {
    pub client_id: Option<String>,
    pub client_secret: Option<String>,
    pub host_suffix: Option<String>,
}

/// The token as the browser keeps it: only a complete one, with a host suffix.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct AccessToken {
    suffix: String,
    id: String,
    secret: String,
}

impl AccessToken {
    /// C `webview_new`'s check: all three given, the suffix not empty.
    pub(crate) fn from_access(access: Option<&WebViewAccess>) -> Option<AccessToken> {
        let a = access?;
        let suffix = a.host_suffix.as_deref().filter(|s| !s.is_empty())?;
        Some(AccessToken { suffix: suffix.to_string(), id: a.client_id.clone()?, secret: a.client_secret.clone()? })
    }

    /// The headers a request to `url` carries: the token's two, to a preview host only (C `resource_requested`).
    pub(crate) fn headers(&self, url: &str) -> Option<[(&'static str, &str); 2]> {
        preview_access_applies(url, &self.suffix)
            .then_some([("CF-Access-Client-Id", self.id.as_str()), ("CF-Access-Client-Secret", self.secret.as_str())])
    }
}

/// How a navigation ended.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Outcome {
    /// The HTTP status, or 0 when nothing answered.
    pub(crate) status: i32,
    /// COREWEBVIEW2_WEB_ERROR_STATUS.
    pub(crate) error: i32,
    /// A 503 whose page is Cloudflare's own, not the app's.
    pub(crate) cloudflare: bool,
}

/// The main frame's latest navigation. Frames and subresources have events of their own, which are not listened to.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Navigation {
    pub(crate) id: u64,
    /// The address it started at, and the one its redirects led to.
    pub(crate) asked: String,
    pub(crate) url: String,
    /// It sends a form, so it is not to be repeated.
    pub(crate) posted: bool,
    /// `None` while it loads.
    pub(crate) outcome: Option<Outcome>,
}

/// The addresses the page reported, newest last. Append-only, so [`WebView::url`] can lend one while later ones
/// arrive from the browser's events (C `source`, replaced in place).
#[derive(Default)]
struct Sources {
    value: OnceCell<String>,
    next: OnceCell<Box<Sources>>,
}

impl Sources {
    fn latest(&self) -> Option<&str> {
        let mut node = self;
        while let Some(next) = node.next.get() {
            node = next;
        }
        node.value.get().map(String::as_str)
    }
    fn push(&self, value: String) {
        if self.latest() == Some(value.as_str()) {
            return;
        }
        let mut node = self;
        loop {
            if node.value.get().is_none() {
                let _ = node.value.set(value);
                return;
            }
            match node.next.get() {
                Some(next) => node = next,
                None => {
                    let last = Sources::default();
                    let _ = last.value.set(value);
                    let _ = node.next.set(Box::new(last));
                    return;
                }
            }
        }
    }
}

impl Drop for Sources {
    /// Unlinks the chain one node at a time instead of recursing.
    fn drop(&mut self) {
        let mut next = self.next.take();
        while let Some(mut node) = next {
            next = node.next.take();
        }
    }
}

/// What the browser and its handlers share (C `struct WebView`, its `refs` being the `Rc`'s).
struct Inner {
    closed: Cell<bool>,
    parent: Cell<HWND>,
    /// The address or HTML opened once the browser is up, NUL-terminated.
    initial_content: Vec<u16>,
    is_html: bool,
    bounds: Cell<RECT>,
    shown: Cell<bool>,
    /// ICoreWebView2Controller, ICoreWebView2.
    controller: RefCell<Option<IUnknown>>,
    core: RefCell<Option<IUnknown>>,
    /// Set once, by the first failure.
    error: OnceCell<String>,
    source: Sources,
    can_back: Cell<bool>,
    can_forward: Cell<bool>,
    access: Option<AccessToken>,
    /// It shows a run's preview: its navigations are followed.
    preview: bool,
    navigation: RefCell<Option<Navigation>>,
    /// The end of a navigation whose page is being asked whose it is.
    unsettled: Cell<Option<(u64, Outcome)>>,
    video: Option<Rc<Vec<u8>>>,
    environment: OnceCell<IUnknown>,
    changed: RefCell<Option<Rc<dyn Fn()>>>,
}

impl Inner {
    fn notify(&self) {
        if self.closed.get() {
            return;
        }
        let changed = self.changed.borrow().clone();
        if let Some(changed) = changed {
            changed();
        }
    }
    fn fail(&self, what: &str, hr: HRESULT) {
        if self.error.get().is_some() {
            return;
        }
        let _ = self.error.set(format!("{what} (0x{:08X}).", hr.0 as u32));
        self.notify();
    }
    fn controller(&self) -> Option<IUnknown> {
        self.controller.borrow().clone()
    }
    fn core(&self) -> Option<IUnknown> {
        self.core.borrow().clone()
    }
    fn ready(&self) -> bool {
        self.core.borrow().is_some() && self.error.get().is_none()
    }
    fn navigate(&self, url: &str) -> bool {
        if !self.ready() {
            return false;
        }
        let Some(core) = self.core() else { return false };
        let address = utf8_to_wide(url);
        // SAFETY: ICoreWebView2::Navigate(LPCWSTR) on a live interface, with a NUL-terminated string.
        let started = unsafe { call_navigate(&core, address.as_ptr()) }.is_ok();
        if started {
            self.loading();
        }
        started
    }
    /// A navigation was asked for: how the last one ended no longer counts, before the browser reports the new one.
    fn loading(&self) {
        if let Some(navigation) = self.navigation.borrow_mut().as_mut() {
            navigation.outcome = None;
        }
    }
    fn settle(&self, id: u64, outcome: Outcome) {
        match self.navigation.borrow_mut().as_mut().filter(|n| n.id == id) {
            Some(navigation) => navigation.outcome = Some(outcome),
            None => return,
        }
        self.notify();
    }
    fn navigate_to_string(&self, core: &IUnknown) -> HRESULT {
        // SAFETY: NavigateToString on the live ICoreWebView2, with NUL-terminated HTML.
        unsafe { method::<PutString>(core.as_raw(), CORE_NAVIGATE_TO_STRING)(core.as_raw(), PCWSTR(self.initial_content.as_ptr())) }
    }
}

// MARK: - COM by slot

type Unknown = *mut c_void;

/// Method `slot` of the COM object `obj`, as the function type `F` (C `COM(obj, slot, type)`).
///
/// # Safety
/// `obj` is a live COM interface whose vtable has a method of type `F` at `slot`.
unsafe fn method<F: Copy>(obj: Unknown, slot: usize) -> F {
    // SAFETY: as the caller promises; a vtable is an array of function pointers.
    unsafe {
        let vtbl = *(obj as *const *const usize);
        std::mem::transmute_copy::<usize, F>(&*vtbl.add(slot))
    }
}

type NoArgs = unsafe extern "system" fn(Unknown) -> HRESULT;
type PutBool = unsafe extern "system" fn(Unknown, BOOL) -> HRESULT;
type PutRect = unsafe extern "system" fn(Unknown, RECT) -> HRESULT;
type PutHwnd = unsafe extern "system" fn(Unknown, HWND) -> HRESULT;
type GetPtr = unsafe extern "system" fn(Unknown, *mut Unknown) -> HRESULT;
type GetString = unsafe extern "system" fn(Unknown, *mut PWSTR) -> HRESULT;
type GetBool = unsafe extern "system" fn(Unknown, *mut BOOL) -> HRESULT;
type GetI32 = unsafe extern "system" fn(Unknown, *mut i32) -> HRESULT;
type GetU64 = unsafe extern "system" fn(Unknown, *mut u64) -> HRESULT;
type PutString = unsafe extern "system" fn(Unknown, PCWSTR) -> HRESULT;
type ExecuteScript = unsafe extern "system" fn(Unknown, PCWSTR, Unknown) -> HRESULT;
type AddHandler = unsafe extern "system" fn(Unknown, Unknown, *mut i64) -> HRESULT;
type AddFilter = unsafe extern "system" fn(Unknown, PCWSTR, i32) -> HRESULT;
type SetHeader = unsafe extern "system" fn(Unknown, PCWSTR, PCWSTR) -> HRESULT;
type PutResponse = unsafe extern "system" fn(Unknown, Unknown) -> HRESULT;
type CreateResponse = unsafe extern "system" fn(Unknown, Unknown, i32, PCWSTR, PCWSTR, *mut Unknown) -> HRESULT;
type CreateController = unsafe extern "system" fn(Unknown, HWND, Unknown) -> HRESULT;

/// # Safety
/// `obj` is a live interface with a no-argument method at `slot`.
unsafe fn call0(obj: &IUnknown, slot: usize) -> HRESULT {
    // SAFETY: as the caller promises.
    unsafe { method::<NoArgs>(obj.as_raw(), slot)(obj.as_raw()) }
}

/// # Safety
/// `core` is a live ICoreWebView2; `url` NUL-terminated.
unsafe fn call_navigate(core: &IUnknown, url: *const u16) -> HRESULT {
    // SAFETY: as the caller promises.
    unsafe { method::<PutString>(core.as_raw(), CORE_NAVIGATE)(core.as_raw(), PCWSTR(url)) }
}

/// Takes a COM string out parameter's text and frees it.
///
/// # Safety
/// `w` is NULL or a string the callee allocated with CoTaskMemAlloc.
unsafe fn take_string(w: PWSTR) -> Option<String> {
    if w.is_null() {
        return None;
    }
    // SAFETY: as the caller promises.
    unsafe {
        let text = wide_to_utf8(w.as_wide());
        CoTaskMemFree(Some(w.0 as *const c_void));
        Some(text)
    }
}

/// Wraps an interface pointer the callee AddRef'd for us (an out parameter).
///
/// # Safety
/// `p` is NULL or an owned interface reference.
unsafe fn owned(p: Unknown) -> Option<IUnknown> {
    // SAFETY: as the caller promises.
    (!p.is_null()).then(|| unsafe { IUnknown::from_raw(p) })
}

/// Reads a string property of the ICoreWebView2.
fn read_string(core: &IUnknown, slot: usize) -> Option<String> {
    let mut w = PWSTR::null();
    // SAFETY: a getter at a known slot of a live ICoreWebView2; the string is ours to free.
    unsafe {
        if method::<GetString>(core.as_raw(), slot)(core.as_raw(), &mut w).is_ok() { take_string(w) } else { None }
    }
}

/// Reads a BOOL property of the ICoreWebView2, false when it cannot.
fn read_bool(core: &IUnknown, slot: usize) -> bool {
    let mut b = BOOL(0);
    // SAFETY: a getter at a known slot of a live ICoreWebView2.
    unsafe { method::<GetBool>(core.as_raw(), slot)(core.as_raw(), &mut b).is_ok() && b.as_bool() }
}

// MARK: - Handlers

/// A completion or event handler: every interface it answers to has QueryInterface, AddRef, Release and one Invoke.
#[repr(C)]
struct Handler {
    vtbl: *const c_void,
    refs: Cell<u32>,
    wv: Rc<Inner>,
}

#[repr(C)]
struct HandlerVtbl<F> {
    query_interface: unsafe extern "system" fn(*mut Handler, *const GUID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut Handler) -> u32,
    release: unsafe extern "system" fn(*mut Handler) -> u32,
    invoke: F,
}

type CompletedFn = unsafe extern "system" fn(*mut Handler, HRESULT, Unknown) -> HRESULT;
type ScriptCompletedFn = unsafe extern "system" fn(*mut Handler, HRESULT, PCWSTR) -> HRESULT;
type EventFn = unsafe extern "system" fn(*mut Handler, Unknown, Unknown) -> HRESULT;

/// As the C: the handler answers to whatever it is asked for, being one Invoke behind IUnknown.
unsafe extern "system" fn handler_qi(h: *mut Handler, _iid: *const GUID, out: *mut *mut c_void) -> HRESULT {
    if out.is_null() {
        return E_POINTER;
    }
    // SAFETY: `h` is a live handler; `out` a valid out pointer.
    unsafe {
        *out = h as *mut c_void;
        handler_add_ref(h);
    }
    S_OK
}

unsafe extern "system" fn handler_add_ref(h: *mut Handler) -> u32 {
    // SAFETY: `h` is a live handler.
    let h = unsafe { &*h };
    let n = h.refs.get() + 1;
    h.refs.set(n);
    n
}

unsafe extern "system" fn handler_release(h: *mut Handler) -> u32 {
    // SAFETY: `h` is a live handler; the last release frees the box `handler_new` made.
    unsafe {
        let n = (*h).refs.get() - 1;
        (*h).refs.set(n);
        if n == 0 {
            drop(Box::from_raw(h));
        }
        n
    }
}

/// A new handler with one reference, which the caller releases once it handed it over.
fn handler_new<F: 'static>(vtbl: &'static HandlerVtbl<F>, wv: &Rc<Inner>) -> *mut Handler {
    Box::into_raw(Box::new(Handler { vtbl: vtbl as *const HandlerVtbl<F> as *const c_void, refs: Cell::new(1), wv: wv.clone() }))
}

unsafe extern "system" fn script_completed(_handler: *mut Handler, _hr: HRESULT, _result: PCWSTR) -> HRESULT {
    S_OK
}

static SCRIPT_COMPLETED: HandlerVtbl<ScriptCompletedFn> =
    HandlerVtbl { query_interface: handler_qi, add_ref: handler_add_ref, release: handler_release, invoke: script_completed };

/// The browser's state, from a handler's `this`.
///
/// # Safety
/// `h` is a live handler.
unsafe fn state<'a>(h: *mut Handler) -> &'a Rc<Inner> {
    // SAFETY: as the caller promises; the handler outlives the call it is invoked with.
    unsafe { &(*h).wv }
}

/// DocumentTitleChanged, SourceChanged and HistoryChanged: (sender, args).
unsafe extern "system" fn page_changed(h: *mut Handler, _sender: Unknown, _args: Unknown) -> HRESULT {
    // SAFETY: WebView2 invokes a live handler.
    let wv = unsafe { state(h) };
    if wv.closed.get() {
        return S_OK;
    }
    let Some(core) = wv.core() else { return S_OK };
    if let Some(source) = read_string(&core, CORE_GET_SOURCE) {
        wv.source.push(source);
    }
    wv.can_back.set(read_bool(&core, CORE_GET_CAN_GO_BACK));
    wv.can_forward.set(read_bool(&core, CORE_GET_CAN_GO_FORWARD));
    wv.notify();
    S_OK
}

static PAGE_CHANGED: HandlerVtbl<EventFn> =
    HandlerVtbl { query_interface: handler_qi, add_ref: handler_add_ref, release: handler_release, invoke: page_changed };

/// NavigationStarting: a new page, or the redirect of the one being opened.
unsafe extern "system" fn navigation_starting(h: *mut Handler, _sender: Unknown, args: Unknown) -> HRESULT {
    // SAFETY: WebView2 invokes a live handler.
    let wv = unsafe { state(h) };
    if wv.closed.get() || args.is_null() {
        return S_OK;
    }
    let (mut id, mut redirected, mut uri) = (0u64, BOOL(0), PWSTR::null());
    // SAFETY: getters of the event's ICoreWebView2NavigationStartingEventArgs, borrowed for the call; the string is
    // ours to free.
    let url = unsafe {
        if method::<GetU64>(args, STARTING_GET_NAVIGATION_ID)(args, &mut id).is_err()
            || method::<GetBool>(args, STARTING_GET_IS_REDIRECTED)(args, &mut redirected).is_err()
            || method::<GetString>(args, STARTING_GET_URI)(args, &mut uri).is_err()
        {
            return S_OK;
        }
        take_string(uri).unwrap_or_default()
    };
    {
        let mut navigation = wv.navigation.borrow_mut();
        match navigation.as_mut().filter(|n| redirected.as_bool() && n.id == id) {
            Some(navigation) => navigation.url = url,
            None => *navigation = Some(Navigation { id, asked: url.clone(), url, ..Default::default() }),
        }
    }
    wv.notify();
    S_OK
}

static NAVIGATION_STARTING: HandlerVtbl<EventFn> =
    HandlerVtbl { query_interface: handler_qi, add_ref: handler_add_ref, release: handler_release, invoke: navigation_starting };

/// NavigationCompleted: how the main frame's navigation ended.
unsafe extern "system" fn navigation_completed(h: *mut Handler, _sender: Unknown, args: Unknown) -> HRESULT {
    // SAFETY: WebView2 invokes a live handler.
    let wv = unsafe { state(h) };
    if wv.closed.get() {
        return S_OK;
    }
    let (mut id, mut outcome) = (0u64, Outcome::default());
    // SAFETY: the event's ICoreWebView2NavigationCompletedEventArgs, borrowed for the call, and its getters; the newer
    // interface, where the runtime has it, is owned and released by the wrapper.
    unsafe {
        let Some(event) = IUnknown::from_raw_borrowed(&args) else { return S_OK };
        if method::<GetU64>(args, COMPLETED_GET_NAVIGATION_ID)(args, &mut id).is_err()
            || method::<GetI32>(args, COMPLETED_GET_WEB_ERROR_STATUS)(args, &mut outcome.error).is_err()
        {
            return S_OK;
        }
        let mut newer: Unknown = std::ptr::null_mut();
        if event.query(&COMPLETED_ARGS_2, &mut newer).is_ok()
            && let Some(newer) = owned(newer)
        {
            let _ = method::<GetI32>(newer.as_raw(), COMPLETED2_GET_HTTP_STATUS_CODE)(newer.as_raw(), &mut outcome.status);
        }
    }
    // Only the page can say whose a 503 is.
    if outcome.status == 503
        && let Some(core) = wv.core()
    {
        wv.unsettled.set(Some((id, outcome)));
        if execute_script(&core, CLOUDFLARE_PAGE_SCRIPT, handler_new(&PAGE_CHECKED, wv)).is_ok() {
            return S_OK;
        }
    }
    wv.settle(id, outcome);
    S_OK
}

static NAVIGATION_COMPLETED: HandlerVtbl<EventFn> =
    HandlerVtbl { query_interface: handler_qi, add_ref: handler_add_ref, release: handler_release, invoke: navigation_completed };

/// [`CLOUDFLARE_PAGE_SCRIPT`]'s answer, as JSON. Without one, the page is taken for the app's and left as it is.
unsafe extern "system" fn page_checked(h: *mut Handler, hr: HRESULT, result: PCWSTR) -> HRESULT {
    // SAFETY: WebView2 invokes a live handler.
    let wv = unsafe { state(h) };
    if wv.closed.get() {
        return S_OK;
    }
    // SAFETY: a NUL-terminated string borrowed for the call, or NULL.
    let cloudflare = hr.is_ok() && !result.is_null() && unsafe { result.to_string() }.is_ok_and(|answer| answer == "true");
    if let Some((id, outcome)) = wv.unsettled.take() {
        wv.settle(id, Outcome { cloudflare, ..outcome });
    }
    S_OK
}

static PAGE_CHECKED: HandlerVtbl<ScriptCompletedFn> =
    HandlerVtbl { query_interface: handler_qi, add_ref: handler_add_ref, release: handler_release, invoke: page_checked };

/// Runs JavaScript in the current document; `handler` (released here) gets its result.
fn execute_script(core: &IUnknown, script: &str, handler: *mut Handler) -> HRESULT {
    let script = utf8_to_wide(script);
    let raw = core.as_raw();
    // SAFETY: ExecuteScript on the live ICoreWebView2, with a NUL-terminated script and a handler it AddRefs.
    unsafe {
        let hr = method::<ExecuteScript>(raw, CORE_EXECUTE_SCRIPT)(raw, PCWSTR(script.as_ptr()), handler as Unknown);
        handler_release(handler);
        hr
    }
}

/// Marks the navigation under way when `request`, for `url`, is its page's and sends a form.
///
/// # Safety
/// `request` is a live ICoreWebView2WebResourceRequest.
unsafe fn note_method(wv: &Inner, request: &IUnknown, url: &str) {
    let page = |address: &str| address.split('#').next() == url.split('#').next();
    if !wv.navigation.borrow().as_ref().is_some_and(|n| n.outcome.is_none() && page(&n.asked)) {
        return;
    }
    let mut name = PWSTR::null();
    // SAFETY: as the caller promises; the string is ours to free.
    let name = unsafe {
        if method::<GetString>(request.as_raw(), REQUEST_GET_METHOD)(request.as_raw(), &mut name).is_err() {
            return;
        }
        take_string(name)
    };
    if name.is_some_and(|name| name != "GET")
        && let Some(navigation) = wv.navigation.borrow_mut().as_mut()
    {
        navigation.posted = true;
    }
}

/// WebResourceRequested: every request the page makes, the page itself included. One to a preview host carries the
/// Cloudflare Access service token, so Access lets it through without a sign-in.
unsafe extern "system" fn resource_requested(h: *mut Handler, _sender: Unknown, args: Unknown) -> HRESULT {
    // SAFETY: WebView2 invokes a live handler.
    let wv = unsafe { state(h) };
    if wv.closed.get() || args.is_null() {
        return S_OK;
    }
    // SAFETY: `args` is the event's ICoreWebView2WebResourceRequestedEventArgs, borrowed for the call; what its getters
    // return is owned and released by the wrappers.
    unsafe {
        let mut request: Unknown = std::ptr::null_mut();
        if method::<GetPtr>(args, ARGS_GET_REQUEST)(args, &mut request).is_err() {
            return S_OK;
        }
        let Some(request) = owned(request) else { return S_OK };
        let mut uri = PWSTR::null();
        if method::<GetString>(request.as_raw(), REQUEST_GET_URI)(request.as_raw(), &mut uri).is_err() {
            return S_OK;
        }
        let Some(url) = take_string(uri) else { return S_OK };
        note_method(wv, &request, &url);
        if url == VIDEO_RESOURCE_URL
            && let (Some(video), Some(env)) = (&wv.video, wv.environment.get())
        {
            // An independent stream for every request, including an explicit player reload.
            let Some(stream) = SHCreateMemStream(Some(video)) else { return S_OK };
            let mut response = std::ptr::null_mut();
            let hr = method::<CreateResponse>(env.as_raw(), ENV_CREATE_RESOURCE_RESPONSE)(
                env.as_raw(), stream.as_raw(), 200, w!("OK"),
                w!("Content-Type: video/webm\r\nAccess-Control-Allow-Origin: *\r\nCache-Control: no-store"),
                &mut response,
            );
            if hr.is_ok() && let Some(response) = owned(response) {
                let _ = method::<PutResponse>(args, ARGS_PUT_RESPONSE)(args, response.as_raw());
            }
            return S_OK;
        }
        let Some(headers) = wv.access.as_ref().and_then(|access| access.headers(&url)) else { return S_OK };
        let mut list: Unknown = std::ptr::null_mut();
        if method::<GetPtr>(request.as_raw(), REQUEST_GET_HEADERS)(request.as_raw(), &mut list).is_err() {
            return S_OK;
        }
        let Some(list) = owned(list) else { return S_OK };
        for (name, value) in headers {
            let name = utf8_to_wide(name);
            let value = utf8_to_wide(value);
            let _ = method::<SetHeader>(list.as_raw(), HEADERS_SET_HEADER)(list.as_raw(), PCWSTR(name.as_ptr()), PCWSTR(value.as_ptr()));
        }
    }
    S_OK
}

static RESOURCE_REQUESTED: HandlerVtbl<EventFn> =
    HandlerVtbl { query_interface: handler_qi, add_ref: handler_add_ref, release: handler_release, invoke: resource_requested };

/// Adds `handler` (released here) as an event handler with the ICoreWebView2's `slot`.
///
/// # Safety
/// `core` is a live ICoreWebView2 and `slot` one of its add_* event methods.
unsafe fn add_handler(core: &IUnknown, slot: usize, handler: *mut Handler) {
    let mut token = 0i64;
    // SAFETY: as the caller promises; the browser AddRefs what it keeps.
    unsafe {
        let _ = method::<AddHandler>(core.as_raw(), slot)(core.as_raw(), handler as Unknown, &mut token);
    }
}

unsafe extern "system" fn controller_created(h: *mut Handler, hr: HRESULT, controller: Unknown) -> HRESULT {
    // SAFETY: WebView2 invokes a live handler.
    let wv = unsafe { state(h) };
    // SAFETY: `controller` is the new ICoreWebView2Controller, borrowed for the call: `cloned` AddRefs it.
    let controller = unsafe { IUnknown::from_raw_borrowed(&controller) }.cloned();
    let Some(controller) = controller.filter(|_| hr.is_ok()) else {
        wv.fail("The browser could not open its window", hr);
        return S_OK;
    };
    if wv.closed.get() {
        // SAFETY: Close on the live controller.
        let _ = unsafe { call0(&controller, CTRL_CLOSE) };
        return S_OK;
    }
    *wv.controller.borrow_mut() = Some(controller.clone());
    let mut core: Unknown = std::ptr::null_mut();
    // SAFETY: get_CoreWebView2 on the live controller; the out reference is ours.
    let hr = unsafe { method::<GetPtr>(controller.as_raw(), CTRL_GET_CORE)(controller.as_raw(), &mut core) };
    // SAFETY: an owned reference, or NULL.
    let core = if hr.is_ok() { unsafe { owned(core) } } else { None };
    let Some(core) = core else {
        wv.fail("The browser did not start", hr);
        return S_OK;
    };
    *wv.core.borrow_mut() = Some(core.clone());
    // SAFETY: the event methods of the live ICoreWebView2 and the controller's setters, at their WebView2.h slots.
    unsafe {
        let ev = handler_new(&PAGE_CHANGED, wv);
        add_handler(&core, CORE_ADD_TITLE_CHANGED, ev);
        add_handler(&core, CORE_ADD_SOURCE_CHANGED, ev);
        add_handler(&core, CORE_ADD_HISTORY_CHANGED, ev);
        handler_release(ev);
        if wv.preview {
            let starting = handler_new(&NAVIGATION_STARTING, wv);
            add_handler(&core, CORE_ADD_NAVIGATION_STARTING, starting);
            handler_release(starting);
            let completed = handler_new(&NAVIGATION_COMPLETED, wv);
            add_handler(&core, CORE_ADD_NAVIGATION_COMPLETED, completed);
            handler_release(completed);
        }
        if wv.preview || wv.video.is_some() {
            let rr = handler_new(&RESOURCE_REQUESTED, wv);
            add_handler(&core, CORE_ADD_WEB_RESOURCE_REQUESTED, rr);
            handler_release(rr);
            let resource = if wv.video.is_some() { utf8_to_wide(VIDEO_RESOURCE_URL) } else { utf8_to_wide("*") };
            // Without a token to send, only the page's own request matters: whether it sends a form.
            let context = if wv.access.is_some() || wv.video.is_some() { RESOURCE_CONTEXT_ALL } else { RESOURCE_CONTEXT_DOCUMENT };
            let hr = method::<AddFilter>(core.as_raw(), CORE_ADD_WEB_RESOURCE_REQUESTED_FILTER)(
                core.as_raw(), PCWSTR(resource.as_ptr()), context,
            );
            if hr.is_err() && wv.video.is_some() {
                wv.fail("The browser would not load the recording", hr);
                return S_OK;
            }
        }
        // The page may have moved to another window while the browser started.
        let c = controller.as_raw();
        let _ = method::<PutHwnd>(c, CTRL_PUT_PARENT_WINDOW)(c, wv.parent.get());
        let _ = method::<PutRect>(c, CTRL_PUT_BOUNDS)(c, wv.bounds.get());
        let _ = method::<PutBool>(c, CTRL_PUT_IS_VISIBLE)(c, wv.shown.get().into());
        let (hr, what) = if wv.is_html {
            (wv.navigate_to_string(&core), "The browser would not open the page")
        } else {
            (call_navigate(&core, wv.initial_content.as_ptr()), "The browser would not open the address")
        };
        if hr.is_err() {
            wv.fail(what, hr);
        }
    }
    wv.notify();
    S_OK
}

static CONTROLLER_CREATED: HandlerVtbl<CompletedFn> =
    HandlerVtbl { query_interface: handler_qi, add_ref: handler_add_ref, release: handler_release, invoke: controller_created };

unsafe extern "system" fn environment_created(h: *mut Handler, hr: HRESULT, env: Unknown) -> HRESULT {
    // SAFETY: WebView2 invokes a live handler.
    let wv = unsafe { state(h) };
    if wv.closed.get() {
        return S_OK;
    }
    if hr.is_err() || env.is_null() {
        wv.fail("The browser runtime did not start", hr);
        return S_OK;
    }
    if wv.video.is_some() {
        // SAFETY: the callback borrows the new environment; cloning takes our own reference.
        if let Some(env) = unsafe { IUnknown::from_raw_borrowed(&env) }.cloned() {
            let _ = wv.environment.set(env);
        }
    }
    let next = handler_new(&CONTROLLER_CREATED, wv);
    // SAFETY: CreateCoreWebView2Controller on the borrowed environment; it AddRefs the handler it keeps.
    let hr = unsafe {
        let hr = method::<CreateController>(env, ENV_CREATE_CONTROLLER)(env, wv.parent.get(), next as Unknown);
        handler_release(next);
        hr
    };
    if hr.is_err() {
        wv.fail("The browser could not open its window", hr);
    }
    S_OK
}

static ENVIRONMENT_CREATED: HandlerVtbl<CompletedFn> =
    HandlerVtbl { query_interface: handler_qi, add_ref: handler_add_ref, release: handler_release, invoke: environment_created };

// MARK: - Runtime

/// EmbeddedBrowserWebView.dll's entry point, which WebView2Loader.dll's CreateCoreWebView2EnvironmentWithOptions calls:
/// (check for a running browser, runtime kind 0 = installed, user data folder, options, completion handler).
type CreateEnvironmentFn = unsafe extern "system" fn(BOOL, i32, PCWSTR, Unknown, Unknown) -> HRESULT;

/// The client DLL's path in the runtime's folder `dir`, for this build's architecture.
pub(crate) fn runtime_dll_path(dir: &str) -> String {
    let arch = if cfg!(target_arch = "aarch64") {
        "arm64"
    } else if cfg!(target_arch = "x86_64") {
        "x64"
    } else {
        "x86"
    };
    let sep = if dir.ends_with('\\') { "" } else { "\\" };
    format!("{dir}{sep}EBWebView\\{arch}\\EmbeddedBrowserWebView.dll")
}

/// The Evergreen runtime's client DLL, from the stable channel's EdgeUpdate key, machine-wide first. Looked up once.
fn runtime_entry() -> Option<CreateEnvironmentFn> {
    static ENTRY: OnceLock<Option<usize>> = OnceLock::new();
    let entry = *ENTRY.get_or_init(|| {
        let key = w!("SOFTWARE\\Microsoft\\EdgeUpdate\\ClientState\\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}");
        for root in [HKEY_LOCAL_MACHINE, HKEY_CURRENT_USER] {
            let mut dir = [0u16; 260];
            let mut size = std::mem::size_of_val(&dir) as u32;
            // SAFETY: the buffer and its size in bytes.
            let found = unsafe {
                RegGetValueW(
                    root,
                    key,
                    w!("EBWebView"),
                    RRF_RT_REG_SZ | RRF_SUBKEY_WOW6432KEY,
                    None,
                    Some(dir.as_mut_ptr() as *mut c_void),
                    Some(&mut size),
                )
            };
            if found.is_err() {
                continue;
            }
            let n = dir.iter().position(|&c| c == 0).unwrap_or(dir.len());
            let dll = utf8_to_wide(&runtime_dll_path(&wide_to_utf8(&dir[..n])));
            // SAFETY: loads the installed runtime's own DLL by its full path; it stays loaded for the process.
            unsafe {
                let Ok(module) = LoadLibraryExW(PCWSTR(dll.as_ptr()), None, LOAD_WITH_ALTERED_SEARCH_PATH) else { continue };
                if let Some(f) = GetProcAddress(module, s!("CreateWebViewEnvironmentWithOptionsInternal")) {
                    return Some(f as usize);
                }
            }
        }
        None
    });
    // SAFETY: the address GetProcAddress gave for the entry point, whose signature is `CreateEnvironmentFn`.
    entry.map(|f| unsafe { std::mem::transmute::<usize, CreateEnvironmentFn>(f) })
}

/// The browser's own profile, so a Cloudflare Access sign-in, where there is no service token, lasts between runs.
fn user_data_folder() -> Vec<u16> {
    // SAFETY: the shell allocates the path, freed here.
    let base = unsafe {
        match SHGetKnownFolderPath(&FOLDERID_LocalAppData, KNOWN_FOLDER_FLAG(0), None) {
            Ok(p) => take_string(p),
            Err(_) => None,
        }
    };
    utf8_to_wide(&format!("{}\\Okanet\\Briareus\\WebView2", base.as_deref().unwrap_or(".")))
}

// MARK: - API

/// An embedded browser (C `WebView *`). Dropping it closes the browser; callbacks still in flight are dropped.
pub struct WebView {
    inner: Rc<Inner>,
}

/// A handle that does not keep the browser open, for a control that drives it (the Run tab's address bar).
#[derive(Clone, Default)]
pub(crate) struct WeakWebView(Weak<Inner>);

impl WeakWebView {
    /// The browser is up (false once it closed).
    pub(crate) fn ready(&self) -> bool {
        self.0.upgrade().is_some_and(|i| !i.closed.get() && i.ready())
    }
    /// Opens an address; false when it cannot.
    pub(crate) fn navigate(&self, url: &str) -> bool {
        self.0.upgrade().is_some_and(|i| !i.closed.get() && i.navigate(url))
    }
}

impl WebView {
    /// Starts a browser as a child of `parent` that opens `url` once it is ready. `changed` is called on the UI thread
    /// whenever the page's title, address or the browser's state changes. `access` is given for a run's preview, even
    /// with no token in it; it is copied, and the page's navigations show in [`WebView::navigation`]. A failure shows in
    /// [`WebView::error`] (C `webview_new`). Tests never start the runtime.
    pub fn new(parent: HWND, url: &str, access: Option<&WebViewAccess>, changed: Box<dyn Fn()>) -> WebView {
        Self::start(parent, url, false, access, None, changed)
    }

    /// Starts a browser that opens the given HTML as its top-level page.
    pub fn new_html(parent: HWND, html: &str, changed: Box<dyn Fn()>) -> WebView {
        Self::start(parent, html, true, None, None, changed)
    }

    /// Starts a local HTML player with one in-memory WebM resource.
    pub(crate) fn new_html_with_video(parent: HWND, html: &str, video: Rc<Vec<u8>>, changed: Box<dyn Fn()>) -> WebView {
        Self::start(parent, html, true, None, Some(video), changed)
    }

    fn start(
        parent: HWND, content: &str, is_html: bool, access: Option<&WebViewAccess>, video: Option<Rc<Vec<u8>>>,
        changed: Box<dyn Fn()>,
    ) -> WebView {
        let changed: Rc<dyn Fn()> = Rc::from(changed);
        let inner = Rc::new(Inner {
            closed: Cell::new(false),
            parent: Cell::new(parent),
            initial_content: utf8_to_wide(content),
            is_html,
            bounds: Cell::new(RECT::default()),
            shown: Cell::new(false),
            controller: RefCell::new(None),
            core: RefCell::new(None),
            error: OnceCell::new(),
            source: Sources::default(),
            can_back: Cell::new(false),
            can_forward: Cell::new(false),
            access: AccessToken::from_access(access),
            preview: access.is_some(),
            navigation: RefCell::new(None),
            unsettled: Cell::new(None),
            video,
            environment: OnceCell::new(),
            changed: RefCell::new(Some(changed)),
        });
        let create = if cfg!(test) { None } else { runtime_entry() };
        let Some(create) = create else {
            let _ = inner.error.set("The Microsoft Edge WebView2 Runtime is not installed.".to_string());
            return WebView { inner };
        };
        let folder = user_data_folder();
        let h = handler_new(&ENVIRONMENT_CREATED, &inner);
        // SAFETY: the runtime's entry point, with a NUL-terminated folder and a handler it AddRefs while it keeps it.
        let hr = unsafe {
            let hr = create(BOOL(1), 0, PCWSTR(folder.as_ptr()), std::ptr::null_mut(), h as Unknown);
            handler_release(h);
            hr
        };
        if hr.is_err() {
            inner.fail("The browser runtime did not start", hr);
        }
        WebView { inner }
    }

    pub(crate) fn downgrade(&self) -> WeakWebView {
        WeakWebView(Rc::downgrade(&self.inner))
    }

    /// Where the browser sits, in the parent's client coordinates.
    pub fn set_bounds(&self, rc: &RECT) {
        if self.inner.bounds.get() == *rc {
            return;
        }
        self.inner.bounds.set(*rc);
        if let Some(c) = self.inner.controller() {
            // SAFETY: put_Bounds on the live controller.
            let _ = unsafe { method::<PutRect>(c.as_raw(), CTRL_PUT_BOUNDS)(c.as_raw(), *rc) };
        }
    }

    pub fn show(&self, shown: bool) {
        self.inner.shown.set(shown);
        if let Some(c) = self.inner.controller() {
            // SAFETY: put_IsVisible on the live controller.
            let _ = unsafe { method::<PutBool>(c.as_raw(), CTRL_PUT_IS_VISIBLE)(c.as_raw(), shown.into()) };
        }
    }

    /// Runs JavaScript asynchronously in the current document and discards the result.
    pub fn execute_script(&self, script: &str) {
        let Some(core) = self.inner.core() else { return };
        let _ = execute_script(&core, script, handler_new(&SCRIPT_COMPLETED, &self.inner));
    }

    /// Moves the browser into another window, as a page moves into a window of its own; its bounds are set again after.
    pub fn set_parent(&self, parent: HWND) {
        if self.inner.parent.get() == parent {
            return;
        }
        self.inner.parent.set(parent);
        self.inner.bounds.set(RECT::default());
        if let Some(c) = self.inner.controller() {
            // SAFETY: put_ParentWindow on the live controller.
            let _ = unsafe { method::<PutHwnd>(c.as_raw(), CTRL_PUT_PARENT_WINDOW)(c.as_raw(), parent) };
        }
    }

    /// Opens an address in the existing browser; false when it cannot navigate.
    pub fn navigate(&self, url: &str) -> bool {
        self.inner.navigate(url)
    }

    pub fn reload(&self) {
        if let Some(core) = self.inner.core() {
            if self.inner.is_html {
                let _ = self.inner.navigate_to_string(&core);
            } else {
                // SAFETY: Reload on the live ICoreWebView2.
                if unsafe { call0(&core, CORE_RELOAD) }.is_ok() {
                    self.inner.loading();
                }
            }
        }
    }

    /// Goes back in the browser's history, as its button does; nothing when there is nowhere to go.
    pub fn back(&self) {
        if let Some(core) = self.inner.core().filter(|_| self.inner.can_back.get()) {
            // SAFETY: GoBack on the live ICoreWebView2.
            let _ = unsafe { call0(&core, CORE_GO_BACK) };
        }
    }

    pub fn forward(&self) {
        if let Some(core) = self.inner.core().filter(|_| self.inner.can_forward.get()) {
            // SAFETY: GoForward on the live ICoreWebView2.
            let _ = unsafe { call0(&core, CORE_GO_FORWARD) };
        }
    }

    pub fn can_back(&self) -> bool {
        self.inner.core.borrow().is_some() && self.inner.can_back.get()
    }

    pub fn can_forward(&self) -> bool {
        self.inner.core.borrow().is_some() && self.inner.can_forward.get()
    }

    /// True once the page is up; false while the browser starts or after it failed.
    pub fn ready(&self) -> bool {
        self.inner.ready()
    }

    /// Why the browser could not start, or `None`.
    pub fn error(&self) -> Option<&str> {
        self.inner.error.get().map(String::as_str)
    }

    /// A run preview's latest navigation; `None` until the first starts, and in any other browser.
    pub(crate) fn navigation(&self) -> Option<Navigation> {
        self.inner.navigation.borrow().clone()
    }

    /// The browser of a test never navigates: the test says what it did.
    #[cfg(test)]
    pub(crate) fn set_navigation(&self, navigation: Navigation) {
        *self.inner.navigation.borrow_mut() = Some(navigation);
    }

    /// The page's address as the browser reports it; `None` until it has.
    pub fn url(&self) -> Option<&str> {
        self.inner.source.latest()
    }
}

impl Drop for WebView {
    /// C `webview_free`: closes the browser; callbacks still in flight are dropped.
    fn drop(&mut self) {
        self.inner.closed.set(true);
        self.inner.changed.borrow_mut().take();
        let controller = self.inner.controller.borrow_mut().take();
        if let Some(c) = &controller {
            // SAFETY: Close on the live controller.
            let _ = unsafe { call0(c, CTRL_CLOSE) };
        }
        self.inner.core.borrow_mut().take();
        drop(controller);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sources_lend_the_latest_and_skip_repeats() {
        let s = Sources::default();
        assert_eq!(s.latest(), None);
        s.push("https://a.example/".into());
        let first = s.latest().unwrap();
        s.push("https://a.example/".into());
        s.push("https://b.example/".into());
        assert_eq!(first, "https://a.example/");
        assert_eq!(s.latest(), Some("https://b.example/"));
    }

    #[test]
    fn the_runtime_dll_is_under_the_folder_for_this_architecture() {
        let p = runtime_dll_path("C:\\Edge\\120.0");
        assert!(p.starts_with("C:\\Edge\\120.0\\EBWebView\\"));
        assert!(p.ends_with("\\EmbeddedBrowserWebView.dll"));
        assert_eq!(runtime_dll_path("C:\\Edge\\"), runtime_dll_path("C:\\Edge"));
    }

    #[test]
    fn a_test_browser_never_starts() {
        let changed = Rc::new(Cell::new(0));
        let c = changed.clone();
        let web = WebView::new(HWND::default(), "https://x.example", None, Box::new(move || c.set(c.get() + 1)));
        assert!(!web.ready());
        assert!(web.error().is_some());
        assert!(!web.navigate("https://y.example"));
        assert_eq!(web.url(), None);
        let weak = web.downgrade();
        drop(web);
        assert!(!weak.navigate("https://y.example"));
        assert_eq!(changed.get(), 0);
    }

    #[test]
    fn only_the_latest_navigation_is_settled() {
        let changed = Rc::new(Cell::new(0));
        let c = changed.clone();
        let web = WebView::new(HWND::default(), "https://x.example", None, Box::new(move || c.set(c.get() + 1)));
        assert_eq!(web.navigation(), None);
        web.set_navigation(Navigation { id: 2, ..Default::default() });
        let bad = Outcome { status: 502, ..Default::default() };
        // The end of the one it took over from.
        web.inner.settle(1, bad);
        assert_eq!(web.navigation().unwrap().outcome, None);
        assert_eq!(changed.get(), 0);
        web.inner.settle(2, bad);
        assert_eq!(web.navigation().unwrap().outcome, Some(bad));
        assert_eq!(changed.get(), 1);
        // Asked again: how it ended no longer counts.
        web.inner.loading();
        assert_eq!(web.navigation().unwrap().outcome, None);
    }
}
