//! Port of app/screen_resources.c and app/screen_server_resources.c: Server, the dashboard of the server's host,
//! process, disks and history.
//!
//! Its channel polls `server_stats` on the pane's timer at the server's sampling interval. Failures back off through a
//! deadline in `Store::resources_retries`, keyed by device scope, so it survives refreshes, hiding and reopening. A
//! 403/404 is a refusal: it bumps the key's epoch, which clears every live channel's figures for that key and makes
//! successes that started before it obsolete. A 401 on the current connection clears every channel of that connection
//! and invalidates the credentials. A request's finalizer applies these even after its screen was destroyed.

pub(crate) mod internal;
mod view;

use super::{Cx, HeaderButton, HeaderInfo, Screen, ScreenFlags, ScreenKind, ScreenRef};
use crate::common::{Poller, now_seconds};
use crate::doc::Doc;
use crate::store::{self, Request, RequestOptions, with_store};
use briareus_core::api::ApiClient;
use briareus_core::json::Json;
use briareus_core::server_stats::server_stats_parse;
use briareus_core::stats::{stats_poll_ms, stats_retry_deadline};
use internal::{Channel, RESOURCES_POLL, RESOURCES_REFRESH, ReadTicket, Reading, ServerResourcesScreen};
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::sync::Arc;
use windows::Win32::Foundation::POINT;

pub const KIND: ScreenKind = ScreenKind::ServerResources;

/// The call the channel reads.
const OPERATION: &str = "server_stats";

thread_local! {
    /// Every live channel (C `screens`), hidden and detached ones included.
    static READINGS: RefCell<Vec<Weak<RefCell<Reading>>>> = const { RefCell::new(Vec::new()) };
}

fn registered() -> Vec<Channel> {
    READINGS.with(|r| r.borrow().iter().filter_map(Weak::upgrade).collect())
}
fn register(ch: &Channel) {
    READINGS.with(|r| {
        let mut r = r.borrow_mut();
        r.retain(|w| w.strong_count() > 0);
        r.push(Rc::downgrade(ch));
    });
}
fn unregister(ch: &Channel) {
    READINGS.with(|r| r.borrow_mut().retain(|w| w.upgrade().is_some_and(|c| !Rc::ptr_eq(&c, ch))));
}

/// C `time(NULL)`.
pub(crate) fn now() -> f64 {
    now_seconds() as f64
}

fn same_client(a: &Option<Arc<ApiClient>>, b: &Option<Arc<ApiClient>>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => Arc::ptr_eq(a, b),
        (None, None) => true,
        _ => false,
    }
}

/// C `resources_current`: the channel's connection, device scope and capability still hold.
pub(crate) fn current(s: &Reading) -> bool {
    let (client, device) = with_store(|st| (st.client.clone(), st.device.to_json()));
    same_client(&s.client, &client) && store::supports(OPERATION) && device.equal(&s.device)
}

fn retry_until_of(key: &str) -> f64 {
    with_store(|st| st.resources_retries.get(key).get("until").num_or(0.0))
}
/// C `resources_retry_until`.
pub(crate) fn retry_until(s: &Reading) -> f64 {
    retry_until_of(&s.retry_key)
}
fn refusal_epoch(key: &str) -> f64 {
    with_store(|st| st.resources_retries.get(key).get("epoch").num_or(0.0))
}

fn relayout(s: &Reading) {
    if let Some(pane) = s.owner.upgrade().and_then(|o| o.pane()) {
        pane.relayout();
    }
}

fn schedule(s: &mut Reading) {
    let remaining = retry_until(s) - now();
    // Keep Poller's backoff arithmetic away from a very large Retry-After value.
    let delay = if remaining > 0.0 {
        2147483000.0f64.min((remaining * 1000.0).ceil()) as i32
    } else {
        stats_poll_ms(s.loaded.then_some(&s.server.host))
    };
    s.poller.set_base(delay);
    s.poller.finished(false, -1.0);
}

/// C `resources_clear_figures`.
pub(crate) fn clear_figures(s: &mut Reading) {
    s.server = Default::default();
    s.loaded = false;
    s.fresh = false;
    relayout(s);
}

/// C `resources_discard_revoked`: a refusal since the figures were read clears them.
pub(crate) fn discard_revoked(s: &mut Reading) {
    let epoch = refusal_epoch(&s.retry_key);
    if s.reading_epoch == epoch {
        return;
    }
    clear_figures(s);
    s.reading_epoch = epoch;
}

/// C `record_failure`. No channel may be borrowed by the caller.
fn record_failure(key: &str, req: &Request, client: &Option<Arc<ApiClient>>) {
    let status = req.error.as_ref().map_or(0, |e| e.status);
    let refused = status == 403 || status == 404;
    let (mut failures, previous) = with_store(|st| {
        let entry = st.resources_retries.get(key);
        (entry.get("failures").int_or(0), entry.get("until").num_or(0.0))
    });
    if failures < 6 {
        failures += 1;
    }
    let epoch = refusal_epoch(key) + if refused { 1.0 } else { 0.0 };
    let mut retry = req.error.as_ref().map_or(-1.0, |e| e.retry_after);
    if status == 429 && retry < 0.0 {
        retry = 60.0;
    }
    let until = stats_retry_deadline(now(), previous, failures, retry);
    let mut cooldown = Json::object();
    cooldown.set_num("until", until);
    cooldown.set_num("failures", failures as f64);
    cooldown.set_num("epoch", epoch);
    with_store(|st| {
        if !st.resources_retries.is_object() {
            st.resources_retries = Json::object();
        }
        st.resources_retries.set(key, cooldown);
    });
    if !refused {
        return;
    }
    // Registered live views share the refusal, including hidden and detached views.
    for ch in registered() {
        let mut s = ch.borrow_mut();
        if !same_client(&s.client, client) || s.retry_key != key {
            continue;
        }
        discard_revoked(&mut s);
        store::request_error_into(&mut s.error, req);
    }
}

/// What a read's finalizer keeps (C `ReadCompletion`): it belongs to the request, never to its UI owner.
struct ReadCompletion {
    device: Json,
    key: String,
    epoch: f64,
    client: Option<Arc<ApiClient>>,
    cancelled: Rc<Cell<bool>>,
    /// The success started before a refusal (C `req->arg`), for the owner's completion.
    stale: Rc<Cell<bool>>,
}

/// C `read_completed`.
fn read_completed(c: ReadCompletion, req: &Request) {
    req.auth_checked.set(true);
    let current = with_store(|st| same_client(&c.client, &st.client) && st.has_device && st.device.to_json().equal(&c.device));
    if !current {
        return;
    }
    let unauthorized = req.error.as_ref().filter(|e| !req.ok && e.unauthorized());
    if let Some(error) = unauthorized {
        // A token refusal applies to every channel of this connection.
        for ch in registered() {
            let mut s = ch.borrow_mut();
            if !same_client(&s.client, &c.client) {
                continue;
            }
            clear_figures(&mut s);
            s.poller.stop();
            s.read = None;
        }
        store::invalidate_credentials(&error.clone());
    } else if c.cancelled.get() && !req.ok {
        record_failure(&c.key, req, &c.client);
    } else if req.ok {
        c.stale.set(c.epoch != refusal_epoch(&c.key));
    }
}

/// C `read_done`.
fn read_done(ch: &Channel, req: Request, stale: bool) {
    let (key, client) = {
        let mut s = ch.borrow_mut();
        s.read = None;
        if !s.shown || !current(&s) {
            return;
        }
        discard_revoked(&mut s);
        // The finalizer compares the request's start epoch before releasing its metadata.
        if stale {
            schedule(&mut s);
            relayout(&s);
            return;
        }
        // An answer that does not parse keeps the figures.
        if let Some(next) = req.result.as_ref().filter(|_| req.ok).and_then(server_stats_parse) {
            s.server = next;
            s.loaded = true;
            s.fresh = true;
            s.reading_epoch = refusal_epoch(&s.retry_key);
            s.received_at = now();
            s.error = None;
            // A success already in flight cannot erase another screen's newer Retry-After.
            let paused = retry_until(&s) > now();
            let key = s.retry_key.clone();
            with_store(|st| {
                if let Some(cooldown) = st.resources_retries.get_mut(&key) {
                    if paused {
                        cooldown.set_num("failures", 0.0);
                    } else {
                        // Keep the epoch after recovery so older in-flight successes remain obsolete.
                        cooldown.remove("until");
                        cooldown.remove("failures");
                    }
                }
            });
            schedule(&mut s);
            relayout(&s);
            return;
        }
        s.fresh = false;
        s.error = Some(req.error_or_unexpected());
        (s.retry_key.clone(), s.client.clone())
    };
    record_failure(&key, &req, &client);
    let mut s = ch.borrow_mut();
    schedule(&mut s);
    relayout(&s);
}

/// C `load`.
fn load(ch: &Channel) {
    let active = with_store(|st| st.active);
    let mut s = ch.borrow_mut();
    if !s.shown || !active || !current(&s) || s.read.is_some() {
        return;
    }
    discard_revoked(&mut s);
    if retry_until(&s) > now() {
        schedule(&mut s);
        return;
    }
    let cancelled = Rc::new(Cell::new(false));
    let stale = Rc::new(Cell::new(false));
    let completion = ReadCompletion {
        device: s.device.clone(),
        key: s.retry_key.clone(),
        epoch: refusal_epoch(&s.retry_key),
        client: with_store(|st| st.client.clone()),
        cancelled: cancelled.clone(),
        stale: stale.clone(),
    };
    let options = RequestOptions { completed: Some(Box::new(move |req| read_completed(completion, req))), ..Default::default() };
    let weak = Rc::downgrade(ch);
    let handle = store::call_with(OPERATION, Json::object(), 0, options, move |req| {
        if let Some(ch) = weak.upgrade() {
            read_done(&ch, req, stale.get());
        }
    });
    s.read = Some(ReadTicket { _handle: handle, cancelled });
}

/// C `visible`.
fn channel_visible(ch: &Channel, shown: bool) {
    {
        let mut s = ch.borrow_mut();
        s.shown = shown;
        if !shown || !current(&s) {
            s.poller.stop();
            s.read = None;
            s.fresh = false;
            return;
        }
        if !s.poller.running {
            let base = stats_poll_ms(s.loaded.then_some(&s.server.host));
            match s.owner.upgrade().and_then(|o| o.pane()) {
                Some(pane) => s.poller.start(&pane, RESOURCES_POLL, base),
                None => {
                    s.poller = Poller { timer_id: RESOURCES_POLL, base_ms: base, running: true, ..Poller::default() };
                }
            }
        }
    }
    load(ch);
}

impl Screen for ServerResourcesScreen {
    fn flags(&self) -> ScreenFlags {
        ScreenFlags { detachable: true, searchable: false, effective_visibility: true }
    }
    fn destroy(&mut self, _cx: &Cx) {
        channel_visible(&self.ch, false);
        unregister(&self.ch);
        clear_figures(&mut self.ch.borrow_mut());
    }
    fn layout(&mut self, _cx: &Cx, doc: &mut Doc) {
        view::layout(self, doc);
    }
    fn header(&mut self, _cx: &Cx, info: &mut HeaderInfo) {
        info.title = "Server".to_string();
        if !current(&self.ch.borrow()) {
            return;
        }
        info.buttons.push(HeaderButton {
            glyph: '\u{E72C}',
            action: RESOURCES_REFRESH,
            enabled: true,
            tip: Some("Read the figures again".to_string()),
            ..Default::default()
        });
    }
    fn action(&mut self, cx: &Cx, action: i32, _arg: isize, _pt: POINT) {
        if action == RESOURCES_REFRESH {
            self.refresh(cx);
        }
    }
    fn visible(&mut self, _cx: &Cx, shown: bool) {
        channel_visible(&self.ch, shown);
    }
    fn timer(&mut self, cx: &Cx, id: usize) {
        if !current(&self.ch.borrow()) {
            channel_visible(&self.ch, false);
            cx.relayout();
            return;
        }
        let fired = self.ch.borrow_mut().poller.fired(id);
        if fired {
            load(&self.ch);
        }
    }
    fn refresh(&mut self, cx: &Cx) {
        if !self.ch.borrow().shown {
            return;
        }
        // A refresh coalesces with an outstanding read, and cannot bypass the shared deadline.
        if !current(&self.ch.borrow()) {
            channel_visible(&self.ch, false);
            return;
        }
        load(&self.ch);
        cx.relayout();
    }
    fn activated(&mut self, cx: &Cx, active: bool) {
        if active {
            self.refresh(cx);
        }
    }
}

/// C `new_reading`.
fn new_reading() -> Channel {
    let (client, device) = with_store(|st| (st.client.clone(), st.device.to_json()));
    let retry_key = format!("{}:{OPERATION}", device.serialize(true));
    let ch = Rc::new(RefCell::new(Reading {
        server: Default::default(),
        client,
        device,
        retry_key,
        error: None,
        read: None,
        poller: Poller::default(),
        shown: false,
        loaded: false,
        fresh: false,
        received_at: 0.0,
        reading_epoch: 0.0,
        owner: Default::default(),
    }));
    register(&ch);
    ch
}

/// C `server_resources_screen_new`.
pub fn new() -> ScreenRef {
    let ch = new_reading();
    let id = {
        let s = ch.borrow();
        let pointer = s.client.as_ref().map_or(std::ptr::null(), Arc::as_ptr);
        let server = with_store(|st| st.server.clone().unwrap_or_default());
        format!("resources:{pointer:p}:{server}:{}", s.retry_key)
    };
    let screen = ScreenRef::new(Some(&id), ServerResourcesScreen { ch: ch.clone() });
    ch.borrow_mut().owner = screen.downgrade();
    screen
}
