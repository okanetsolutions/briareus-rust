//! Port of app/screen_resources.c: Resources, a session's live CPU, memory, process and disk figures, and the
//! read machinery the server dashboard (`screens::server_resources`) shares.
//!
//! Each channel polls its call on the pane's timer at the server's sampling interval. Failures back off through a
//! deadline in `Store::resources_retries`, keyed by device scope and call (and session), so it survives refreshes,
//! hiding and reopening. A 403/404 is a refusal: it bumps the key's epoch, which clears every live channel's figures
//! for that key and makes successes that started before it obsolete. A 401 on the current connection clears every
//! channel of that connection and invalidates the credentials. A request's finalizer applies these even after its
//! screen was destroyed.

pub(crate) mod internal;
pub(crate) mod readings;
pub(crate) mod view;

use super::{Cx, HeaderButton, HeaderInfo, Screen, ScreenFlags, ScreenKind, ScreenRef};
use crate::app;
use crate::common::{Poller, now_seconds};
use crate::doc::Doc;
use crate::store::{self, Request, RequestOptions, with_store};
use briareus_core::api::ApiClient;
use briareus_core::json::Json;
use briareus_core::models::Session;
use briareus_core::stats::{SessionStats, stats_poll_ms, stats_retry_deadline};
use internal::{Channel, RESOURCES_OPEN, RESOURCES_POLL, RESOURCES_REFRESH, ReadTicket, Reading, ResourceKind, ResourcesScreen};
use readings::{adopt, operation};
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::sync::Arc;
use windows::Win32::Foundation::POINT;

pub const KIND: ScreenKind = ScreenKind::Resources;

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
    same_client(&s.client, &client) && store::supports(operation(s.kind)) && device.equal(&s.device)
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
        stats_poll_ms(s.loaded.then_some(&s.reading.host))
    };
    s.poller.set_base(delay);
    s.poller.finished(false, -1.0);
}

/// C `resources_clear_figures`.
pub(crate) fn clear_figures(s: &mut Reading) {
    if let Some(count) = &s.dashboard_actions {
        count.set(0);
    }
    s.reading = SessionStats::default();
    s.server = Default::default();
    s.sessions = Default::default();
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
        // A token refusal applies to this connection; project refusals stay session-scoped.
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
        let ok = req.ok && adopt(&mut s, req.result.as_ref().unwrap_or(&Json::Null));
        if ok {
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
    let mut args = Json::object();
    if s.kind == ResourceKind::Session {
        args.set_str("sessionId", Some(s.session.id()));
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
    let handle = store::call_with(operation(s.kind), args, 0, options, move |req| {
        if let Some(ch) = weak.upgrade() {
            read_done(&ch, req, stale.get());
        }
    });
    s.read = Some(ReadTicket { _handle: handle, cancelled });
}

/// C `visible` for one channel.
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
            let timer = if s.kind == ResourceKind::List { RESOURCES_POLL + 1 } else { RESOURCES_POLL };
            let base = stats_poll_ms(s.loaded.then_some(&s.reading.host));
            match s.owner.upgrade().and_then(|o| o.pane()) {
                Some(pane) => s.poller.start(&pane, timer, base),
                None => {
                    s.poller = Poller { timer_id: timer, base_ms: base, running: true, ..Poller::default() };
                }
            }
        }
    }
    load(ch);
}

/// C `timer` for one channel.
fn channel_timer(ch: &Channel, id: usize) {
    if !current(&ch.borrow()) {
        channel_visible(ch, false);
        relayout(&ch.borrow());
        return;
    }
    let fired = ch.borrow_mut().poller.fired(id);
    if fired {
        load(ch);
    }
}

/// C `refresh` for one channel.
fn channel_refresh(ch: &Channel) {
    if !ch.borrow().shown {
        return;
    }
    // A refresh coalesces with an outstanding read, and cannot bypass the shared deadline.
    if !current(&ch.borrow()) {
        channel_visible(ch, false);
        return;
    }
    load(ch);
    relayout(&ch.borrow());
}

impl Screen for ResourcesScreen {
    fn flags(&self) -> ScreenFlags {
        ScreenFlags { detachable: true, searchable: false, effective_visibility: true }
    }
    fn destroy(&mut self, cx: &Cx) {
        self.visible(cx, false);
        unregister(&self.ch);
        if let Some(list) = &self.list {
            channel_visible(list, false);
            unregister(list);
            clear_figures(&mut list.borrow_mut());
        }
        clear_figures(&mut self.ch.borrow_mut());
    }
    fn layout(&mut self, cx: &Cx, doc: &mut Doc) {
        view::layout(self, cx, doc);
    }
    fn header(&mut self, _cx: &Cx, info: &mut HeaderInfo) {
        let s = self.ch.borrow();
        info.title = if s.kind == ResourceKind::Server { "Server" } else { "Resources" }.to_string();
        if !current(&s) {
            return;
        }
        if s.kind == ResourceKind::Session {
            info.subtitle = format!("{} · {}", s.session.display_title(), s.session.id());
        }
        info.buttons.push(HeaderButton {
            glyph: '\u{E72C}',
            action: RESOURCES_REFRESH,
            enabled: true,
            tip: Some("Read the figures again".to_string()),
            ..Default::default()
        });
    }
    fn action(&mut self, cx: &Cx, action: i32, arg: isize, _pt: POINT) {
        if action == RESOURCES_OPEN
            && current(&self.ch.borrow())
            && let Some(list) = &self.list
            && store::supports("session_stats")
        {
            let record = {
                let mut l = list.borrow_mut();
                discard_revoked(&mut l);
                if !current(&l) || !l.loaded || arg < self.action_first {
                    return;
                }
                let index = (arg - self.action_first) as usize;
                if index >= self.action_count.get() || index >= l.sessions.items.len() {
                    return;
                }
                l.sessions.items[index].record.clone()
            };
            app::push_from(cx.screen(), new(&record));
            return;
        }
        if action == RESOURCES_REFRESH {
            self.refresh(cx);
        }
    }
    fn visible(&mut self, _cx: &Cx, shown: bool) {
        self.ch.borrow_mut().shown = shown;
        if let Some(list) = &self.list {
            let cur = current(&self.ch.borrow());
            channel_visible(list, shown && cur);
        }
        channel_visible(&self.ch, shown);
    }
    fn timer(&mut self, cx: &Cx, id: usize) {
        if !current(&self.ch.borrow()) {
            self.visible(cx, false);
            cx.relayout();
            return;
        }
        if let Some(list) = &self.list {
            channel_timer(list, id);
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
        if !current(&self.ch.borrow()) {
            self.visible(cx, false);
            return;
        }
        if let Some(list) = &self.list {
            channel_refresh(list);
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
fn new_reading(kind: ResourceKind, session: Option<&Session>) -> Channel {
    let (client, device) = with_store(|st| (st.client.clone(), st.device.to_json()));
    let scope = device.serialize(true);
    let retry_key = match session {
        Some(session) => format!("{scope}:session_stats:{}", session.id()),
        None => format!("{scope}:{}", operation(kind)),
    };
    let ch = Rc::new(RefCell::new(Reading {
        kind,
        session: session.cloned().unwrap_or_default(),
        server: Default::default(),
        sessions: Default::default(),
        dashboard_actions: None,
        client,
        device,
        retry_key,
        error: None,
        reading: SessionStats::default(),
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

/// Wraps a channel (and the dashboard's sessions list) as a screen.
fn wrap(ch: Channel, list: Option<Channel>) -> ScreenRef {
    let id = {
        let s = ch.borrow();
        let pointer = s.client.as_ref().map_or(std::ptr::null(), Arc::as_ptr);
        let server = with_store(|st| st.server.clone().unwrap_or_default());
        format!("resources:{pointer:p}:{server}:{}", s.retry_key)
    };
    let action_count = Rc::new(Cell::new(0));
    if let Some(list) = &list {
        list.borrow_mut().dashboard_actions = Some(action_count.clone());
    }
    let screen = ResourcesScreen { ch: ch.clone(), list: list.clone(), action_first: 0, action_next: 0, action_count };
    let screen = ScreenRef::new(Some(&id), screen);
    ch.borrow_mut().owner = screen.downgrade();
    if let Some(list) = &list {
        list.borrow_mut().owner = screen.downgrade();
    }
    screen
}

/// C `resources_screen_new`: a session's Resources.
pub fn new(session: &Session) -> ScreenRef {
    wrap(new_reading(ResourceKind::Session, Some(session)), None)
}

/// C `server_resources_screen_new`: the server dashboard, with its independent sessions list.
pub(crate) fn server_new() -> ScreenRef {
    wrap(new_reading(ResourceKind::Server, None), Some(new_reading(ResourceKind::List, None)))
}
