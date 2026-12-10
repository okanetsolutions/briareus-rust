//! Port of app/sleep_mode.c and sleep_mode.h: sleep mode. After the chosen minutes without input on this computer, a
//! dark wall covers the main window and shows what the agents are doing, from the `events` stream and /sessions,
//! until a key, click or scroll wakes it. The waking input is swallowed so it never reaches a pane.
//!
//! All lifecycle functions run on the UI thread. The overlay never changes pane visibility or activation. The C's
//! `g_sleep` is this thread's [`State`]; Win32 side effects that can send messages run after its borrow ends.

pub(crate) mod events;
pub(crate) mod internal;
mod view;

pub use view::paint;

use crate::store::{self, RequestOptions, Slot, is_pending, with_store};
use briareus_core::api::ApiClient;
use briareus_core::credentials::{settings_read_sleep, settings_write_sleep};
use briareus_core::json::Json;
use briareus_core::models::{Session, sessions_parse};
use briareus_core::sleep::*;
use briareus_core::sleep_records::{sleep_refresh_due, sleep_refresh_finished, sleep_refresh_hint, sleep_refresh_started};
use internal::Follow;
use std::cell::{Cell, RefCell};
use std::sync::Arc;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::InvalidateRect;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetFocus, SetFocus};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::w;

const SLEEP_TIMER: usize = 0x534c;
const XBUTTON1: usize = 1;

/// What the controller reads from the outside world, replaced by the lifecycle tests (C's `#define` seams).
#[derive(Clone, Copy)]
pub(crate) struct Hooks {
    /// Monotonic milliseconds (`GetTickCount64`).
    pub now: fn() -> u64,
    pub read_sleep: fn() -> i32,
    pub write_sleep: fn(i32),
    pub follow_new: fn() -> Option<Box<dyn Follow>>,
    /// The pointer's screen position (`GetCursorPos`), `None` when it cannot be read.
    pub cursor: fn() -> Option<POINT>,
}

fn real_follow_new() -> Option<Box<dyn Follow>> {
    events::follow_new().map(|f| Box::new(f) as Box<dyn Follow>)
}

fn real_now() -> u64 {
    // SAFETY: a plain query.
    unsafe { GetTickCount64() }
}

fn real_cursor() -> Option<POINT> {
    let mut pt = POINT::default();
    // SAFETY: a plain query into a local.
    unsafe { GetCursorPos(&mut pt) }.is_ok().then_some(pt)
}

const REAL_HOOKS: Hooks = Hooks {
    now: real_now,
    read_sleep: settings_read_sleep,
    write_sleep: settings_write_sleep,
    follow_new: real_follow_new,
    cursor: real_cursor,
};

/// A Win32 call deferred until the state's borrow ends.
enum Fx {
    Show(HWND),
    Hide(HWND),
    Focus(HWND),
    Place(HWND, i32, i32),
    Invalidate(HWND),
}

/// The C `g_sleep`.
#[derive(Default)]
pub(crate) struct State {
    pub main: HWND,
    pub window: HWND,
    pub focus: HWND,
    pub hook: Option<HHOOK>,
    pub idle: SleepIdle,
    pub pointer: SleepPointer,
    pub wall: SleepWall,
    /// The connection the wall was opened for: client, device id and device scope key.
    pub client: Option<Arc<ApiClient>>,
    pub device: Option<String>,
    pub scope: Option<String>,
    pub minutes: i32,
    pub modals: i32,
    pub failures: i32,
    pub stream_since: u64,
    pub follow: Option<Box<dyn Follow>>,
    pub sessions: Slot,
    pub history: Slot,
    pub files: [Slot; SLEEP_PANES],
    pub events_seen: u64,
    pub identities: [u64; SLEEP_PANES],
    pub revisions: [u64; SLEEP_PANES],
    pub retry: u64,
    pub replay_at: u64,
    pub history_at: [u64; SLEEP_PANES],
    pub replay: SleepReplay,
    pub registry: SleepRecords,
    pub refresh: SleepRefresh,
    pub unknown: [Option<Json>; SLEEP_PANES],
    pub unknown_cursor: [i32; SLEEP_PANES],
    pub unknown_next: usize,
    fx: Vec<Fx>,
}

thread_local! {
    static SLEEP: RefCell<State> = RefCell::new(State::default());
    static HOOKS: Cell<Hooks> = const { Cell::new(REAL_HOOKS) };
}

fn hooks() -> Hooks {
    HOOKS.with(Cell::get)
}
fn now_ms() -> u64 {
    (hooks().now)()
}

/// Runs `f` on the state, then the Win32 calls it queued. `None` while the state is already borrowed (a re-entrant
/// message), which the callers treat as "nothing to do".
fn try_run<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    let (r, fx) = SLEEP.with(|c| {
        let mut s = c.try_borrow_mut().ok()?;
        let r = f(&mut s);
        Some((r, std::mem::take(&mut s.fx)))
    })?;
    for e in fx {
        apply(e);
    }
    Some(r)
}
fn run<R: Default>(f: impl FnOnce(&mut State) -> R) -> R {
    try_run(f).unwrap_or_default()
}

fn apply(e: Fx) {
    // SAFETY: plain window calls on handles the controller created or recorded; a stale handle only fails.
    unsafe {
        match e {
            Fx::Show(w) => {
                let _ = ShowWindow(w, SW_SHOWNA);
            }
            Fx::Hide(w) => {
                let _ = ShowWindow(w, SW_HIDE);
            }
            Fx::Focus(w) => {
                if IsWindow(Some(w)).as_bool() && IsWindowVisible(w).as_bool() {
                    let _ = SetFocus(Some(w));
                }
            }
            Fx::Place(w, width, height) => {
                let _ = SetWindowPos(w, Some(HWND_TOP), 0, 0, width, height, SWP_NOACTIVATE);
            }
            Fx::Invalidate(w) => {
                let _ = InvalidateRect(Some(w), None, false);
            }
        }
    }
}

/// The test seam: the controller's state.
#[cfg(test)]
pub(crate) fn with_state<R>(f: impl FnOnce(&mut State) -> R) -> R {
    SLEEP.with(|c| f(&mut c.borrow_mut()))
}

fn scope_key() -> String {
    with_store(|s| if s.has_device { s.device.to_json() } else { Json::Null }).serialize(true)
}

fn iconic(hwnd: HWND) -> bool {
    // SAFETY: a plain query; a null handle answers false.
    !hwnd.is_invalid() && unsafe { IsIconic(hwnd) }.as_bool()
}

fn pane_id(p: &SleepPane) -> Option<&str> {
    p.session.as_ref().and_then(|s| s.raw.get("id").str())
}
fn pane_repo(p: &SleepPane) -> Option<&str> {
    p.session.as_ref().and_then(Session::repo)
}

impl State {
    /// The connection the wall was opened for is still the store's.
    fn current(&self) -> bool {
        let Some(scope) = &self.scope else { return false };
        let same = with_store(|st| {
            let client = match (&self.client, &st.client) {
                (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                (None, None) => true,
                _ => false,
            };
            client && self.device.as_deref() == Some(st.device.id.as_str())
        });
        same && scope_key() == *scope
    }

    fn pointer_reset(&mut self) {
        if let Some(pt) = (hooks().cursor)() {
            sleep_pointer_reset(&mut self.pointer, pt.x, pt.y);
        } else {
            self.pointer.known = false;
        }
    }

    fn wake(&mut self) {
        self.pointer_reset();
        self.idle.asleep = false;
        self.idle.input = now_ms();
        if let Some(f) = self.follow.take() {
            f.cancel();
        }
        self.sessions = None;
        self.history = None;
        for i in 0..SLEEP_PANES {
            self.files[i] = None;
            sleep_replay_clear(&mut self.replay, i);
            self.history_at[i] = 0;
            self.revisions[i] = 0;
            self.identities[i] = 0;
        }
        sleep_wall_clear(&mut self.wall);
        self.registry.clear();
        self.refresh = SleepRefresh::default();
        self.unknown = Default::default();
        self.unknown_cursor = [0; SLEEP_PANES];
        self.unknown_next = 0;
        self.failures = 0;
        if !self.window.is_invalid() {
            self.fx.push(Fx::Hide(self.window));
        }
        if !self.focus.is_invalid() {
            self.fx.push(Fx::Focus(self.focus));
        }
        self.focus = HWND::default();
        self.client = None;
        self.device = None;
        self.scope = None;
    }

    fn find_pane(&self, id: Option<&str>) -> Option<usize> {
        let id = id.filter(|id| !id.is_empty())?;
        self.wall.panes.iter().position(|p| pane_id(p) == Some(id))
    }

    fn record_index(&self, id: Option<&str>) -> Option<usize> {
        self.registry.find(id.unwrap_or(""))
    }

    fn apply_line(&mut self, mut i: usize, line: &Json, replay: bool) {
        let now = now_ms();
        let seq = line.get("seq").int_or(0);
        let record_slot = self.record_index(pane_id(&self.wall.panes[i]));
        if !replay && let Some(r) = record_slot {
            if seq <= self.registry.items[r].cursor {
                return;
            }
            self.registry.items[r].cursor = seq;
            self.registry.touch(r);
        }
        let step = sleep_step(line, pane_repo(&self.wall.panes[i]));
        if !replay
            && step.kind != SleepKind::None
            && self.wall.panes[i].replay
            && let Some(copy) = self.wall.panes[i].session.clone()
        {
            let Some(at) = sleep_assign(&mut self.wall, &copy, now, false) else { return };
            i = at;
        }
        if !replay {
            let p = &mut self.wall.panes[i];
            p.cursor = seq;
            if step.kind == SleepKind::File {
                p.file_cursor = seq;
            }
            if step.kind == SleepKind::Command {
                p.command_cursor = seq;
            }
        }
        sleep_apply(&mut self.wall, i, &step, now, replay);
    }

    fn record(&mut self, s: &Session) -> Option<usize> {
        self.registry.put(s, &self.wall, false)
    }

    fn remember_unknown(&mut self, packet: &Json) {
        let Some(id) = packet.get("sessionId").str_nonempty() else { return };
        let unknown_id = |u: &Option<Json>| u.as_ref().and_then(|j| j.get("sessionId").str().map(str::to_string));
        let (mut at, mut empty) = (SLEEP_PANES, SLEEP_PANES);
        for (i, u) in self.unknown.iter().enumerate() {
            if u.is_none() && empty == SLEEP_PANES {
                empty = i;
            }
            if unknown_id(u).as_deref() == Some(id) {
                at = i;
                break;
            }
        }
        if at == SLEEP_PANES {
            at = if empty < SLEEP_PANES {
                empty
            } else {
                let next = self.unknown_next;
                self.unknown_next += 1;
                next % SLEEP_PANES
            };
        }
        let null = Json::Null;
        let old_event = self.unknown[at].as_ref().map_or(&null, |j| j.get("event"));
        let next_event = packet.get("event");
        let same = unknown_id(&self.unknown[at]).as_deref() == Some(id);
        let old = old_event.get("seq").int_or(0);
        let next = next_event.get("seq").int_or(0);
        let useful = sleep_event_kind(next_event) != SleepKind::None;
        let old_useful = sleep_event_kind(old_event) != SleepKind::None;
        if !same {
            self.unknown_cursor[at] = 0;
        }
        if next > self.unknown_cursor[at] {
            self.unknown_cursor[at] = next;
        }
        let mut replace = !same;
        if useful {
            replace |= !old_useful || next > old;
        } else if !old_useful {
            replace |= next > old;
        }
        if replace {
            self.unknown[at] = Some(packet.clone());
        }
        sleep_refresh_hint(&mut self.refresh, now_ms());
    }

    fn receive(&mut self, kind: Option<&str>, j: &Json) {
        let now = now_ms();
        match kind {
            Some("session") => {
                let Some(s) = Session::parse(j) else { return };
                if self.record(&s).is_none() {
                    return;
                }
                let i = self.find_pane(Some(s.id()));
                if s.is_active() || i.is_some() {
                    let replay = i.is_some_and(|i| self.wall.panes[i].replay) && !s.is_active();
                    sleep_assign(&mut self.wall, &s, now, replay);
                }
            }
            Some("session.deleted") => {
                let id = j.get("id").str();
                sleep_remove(&mut self.wall, id.unwrap_or(""));
                self.registry.delete(id.unwrap_or(""));
                for i in 0..SLEEP_PANES {
                    let matches = self.unknown[i].as_ref().is_some_and(|u| u.get("sessionId").str() == id);
                    if matches {
                        self.unknown[i] = None;
                        self.unknown_cursor[i] = 0;
                    }
                }
            }
            Some("transcript") => {
                let id = j.get("sessionId").str();
                let mut i = self.find_pane(id);
                let Some(r) = self.record_index(id) else {
                    self.remember_unknown(j);
                    return;
                };
                let event = j.get("event");
                if event.get("seq").int_or(0) <= self.registry.items[r].cursor {
                    return;
                }
                if i.is_none() {
                    let session = self.registry.items[r].session.clone();
                    let step = sleep_step(event, session.repo());
                    if step.kind != SleepKind::None {
                        i = sleep_assign(&mut self.wall, &session, now, false);
                    }
                }
                if let Some(i) = i {
                    self.apply_line(i, event, false);
                }
            }
            _ => {}
        }
    }

    fn resolve_unknown(&mut self, items: &[Session]) {
        for i in 0..SLEEP_PANES {
            let Some(packet) = self.unknown[i].take() else { continue };
            let id = packet.get("sessionId").str();
            if let Some(k) = items.iter().position(|s| Some(s.id()) == id)
                && let Some(at) = self.registry.put(&items[k], &self.wall, true)
            {
                self.receive(Some("transcript"), &packet);
                let cursor = self.unknown_cursor[i];
                if cursor > self.registry.items[at].cursor {
                    self.registry.items[at].cursor = cursor;
                }
                if let Some(pane) = self.find_pane(id)
                    && self.wall.panes[pane].cursor < cursor
                {
                    self.wall.panes[pane].cursor = cursor;
                }
            }
            self.unknown_cursor[i] = 0;
        }
    }

    fn sessions_done(&mut self, r: &store::Request) {
        if !self.current() {
            return;
        }
        let now = now_ms();
        let mut accepted = r.ok && r.arg as u64 == self.events_seen;
        let mut items = Vec::new();
        if accepted {
            match r.result.as_ref().and_then(sessions_parse) {
                Some(list) => items = list,
                None => accepted = false,
            }
        }
        sleep_refresh_finished(&mut self.refresh, now, accepted);
        if !accepted {
            return;
        }
        for item in &mut items {
            if self.record(item).is_none()
                && let Some(at) = self.record_index(Some(item.id()))
            {
                *item = self.registry.items[at].session.clone();
            }
        }
        let mut selected = sleep_select(&items, true);
        let replay = selected.is_empty() || sleep_replay_due(&self.wall, now);
        // Reconcile deletions without trusting a reconnect to replay deletion events.
        for i in 0..SLEEP_PANES {
            let Some(id) = pane_id(&self.wall.panes[i]).map(str::to_string) else { continue };
            if !items.iter().any(|s| s.id() == id) {
                sleep_remove(&mut self.wall, &id);
            }
        }
        if replay {
            if self.wall.panes.iter().any(|p| p.replay) {
                self.resolve_unknown(&items);
                return;
            }
            selected = sleep_select(&items, false);
        }
        let cursors: Vec<i32> = selected
            .iter()
            .map(|&k| self.record_index(Some(items[k].id())).map_or(0, |at| self.registry.items[at].cursor))
            .collect();
        if replay {
            sleep_wall_clear(&mut self.wall);
        }
        for (n, &k) in selected.iter().enumerate() {
            if let Some(at) = self.registry.put(&items[k], &self.wall, true)
                && cursors[n] > self.registry.items[at].cursor
            {
                self.registry.items[at].cursor = cursors[n];
            }
            sleep_assign(&mut self.wall, &items[k], now_ms(), replay);
        }
        self.resolve_unknown(&items);
    }

    fn history_done(&mut self, r: &store::Request) {
        let i = r.tag as usize;
        if i >= SLEEP_PANES || !self.current() || !r.ok || r.arg as u64 != self.wall.panes[i].identity {
            return;
        }
        let id = pane_id(&self.wall.panes[i]).map(str::to_string);
        if r.args.get("sessionId").str() != id.as_deref() {
            return;
        }
        let null = Json::Null;
        let events = r.result.as_ref().map_or(&null, |j| j.get("events"));
        let at = self.record_index(id.as_deref());
        if self.wall.panes[i].replay {
            let repo = pane_repo(&self.wall.panes[i]).map(str::to_string);
            sleep_replay_load(&mut self.replay, i, events, repo.as_deref());
            if let Some(at) = at {
                for e in events.items() {
                    let seq = e.get("seq").int_or(0);
                    if seq > self.registry.items[at].cursor {
                        self.registry.items[at].cursor = seq;
                    }
                }
            }
        } else {
            if !self.wall.panes[i].seeded {
                sleep_seed(&mut self.wall, i, events, now_ms());
            } else {
                for e in events.items() {
                    self.apply_line(i, e, false);
                }
            }
            let at = self.record_index(id.as_deref());
            for e in events.items() {
                let seq = e.get("seq").int_or(0);
                if seq > self.wall.panes[i].cursor {
                    self.wall.panes[i].cursor = seq;
                }
                if let Some(at) = at
                    && seq > self.registry.items[at].cursor
                {
                    self.registry.items[at].cursor = seq;
                }
            }
        }
    }

    fn file_done(&mut self, r: &store::Request) {
        let i = r.tag as usize;
        if i >= SLEEP_PANES || !self.current() || r.arg as u64 != self.wall.panes[i].revision {
            return;
        }
        let missing = r.error.as_ref().is_some_and(|e| e.status == 404);
        if !r.ok && missing && r.args.get("ref").str_nonempty().is_some() {
            let args = sleep_file_args(&self.wall.panes[i], true);
            self.files[i] = Some(file_call(args, i, r.arg));
            return;
        }
        let null = Json::Null;
        let answer = if r.ok { r.result.as_ref().unwrap_or(&null) } else { &null };
        sleep_loaded(&mut self.wall.panes[i], r.arg as u64, answer);
    }

    fn reads(&mut self, now: u64) {
        for i in 0..SLEEP_PANES {
            if self.wall.panes[i].session.is_none() {
                continue;
            }
            let (identity, revision) = (self.wall.panes[i].identity, self.wall.panes[i].revision);
            if identity != self.identities[i] {
                self.identities[i] = identity;
                sleep_replay_clear(&mut self.replay, i);
                self.history_at[i] = 0;
            }
            if revision != self.revisions[i] {
                self.files[i] = None;
                self.revisions[i] = revision;
            }
            let p = &self.wall.panes[i];
            if p.path.is_some() && !p.loaded && !is_pending(&self.files[i]) {
                if store::supports("repo_file") {
                    self.files[i] = Some(file_call(sleep_file_args(p, false), i, p.revision as isize));
                } else {
                    sleep_loaded(&mut self.wall.panes[i], revision, &Json::Null);
                }
            }
            let p = &self.wall.panes[i];
            if !is_pending(&self.history) && store::supports("session") && now >= self.history_at[i] {
                let mut args = Json::object();
                args.set_str("sessionId", pane_id(p));
                args.set_num("since", if p.replay || !p.seeded { 0.0 } else { f64::from(p.cursor) });
                let options = RequestOptions { tag: i as i32, arg: p.identity as isize, background: true, ..Default::default() };
                self.history = Some(store::call_with("session", args, 15000, options, |r| run(|s| s.history_done(&r))));
                self.history_at[i] = now + 30000;
            }
        }
    }

    fn pulse(&mut self, now: u64) {
        if self.idle.asleep && (!self.current() || iconic(self.main)) {
            self.wake();
        }
        if !self.idle.asleep {
            let eligible = store::connected() && store::supports("events") && self.modals == 0 && !iconic(self.main);
            if !sleep_due(&mut self.idle, now, self.minutes, eligible) {
                return;
            }
            let (client, device) = with_store(|s| (s.client.clone(), s.device.id.clone()));
            self.client = client;
            self.device = Some(device);
            self.scope = Some(scope_key());
            self.wall.last_live = now;
            // SAFETY: a plain query.
            self.focus = unsafe { GetFocus() };
            self.retry = 0;
            self.replay_at = 0;
            self.refresh = SleepRefresh::default();
            self.pointer_reset();
            self.fx.push(Fx::Show(self.window));
        }
        let mut rc = RECT::default();
        // SAFETY: a plain query into a local.
        unsafe {
            let _ = GetClientRect(self.main, &mut rc);
        }
        self.fx.push(Fx::Place(self.window, rc.right, rc.bottom));
        let offline = store::offline();
        if offline && let Some(follow) = self.follow.take() {
            follow.cancel();
        }
        if !offline && self.follow.is_none() && now >= self.retry {
            self.follow = (hooks().follow_new)();
            self.stream_since = now;
            if self.follow.is_none() {
                if self.failures < 6 {
                    self.failures += 1;
                }
                self.retry = now + store::poll_delay_ms(3000, self.failures, 0.0) as u64;
            }
        }
        if let Some(follow) = &self.follow {
            let (queue, info) = follow.drain();
            if info.reconcile {
                self.events_seen += 1;
                sleep_refresh_hint(&mut self.refresh, now);
            }
            for item in queue.items() {
                let kind = item.get("type").str();
                if kind != Some("transcript") {
                    self.events_seen += 1;
                }
                self.receive(kind, item.get("data"));
            }
            if now.wrapping_sub(self.stream_since) >= 60000 {
                self.failures = 0;
            }
            if info.ended {
                self.follow = None;
                if self.failures < 6 {
                    self.failures += 1;
                }
                let mut delay = store::poll_delay_ms(3000, self.failures, info.retry_after);
                if (400..500).contains(&info.status) && delay < 60000 {
                    delay = 60000;
                }
                self.retry = now + delay as u64;
                sleep_refresh_hint(&mut self.refresh, now);
                // Catch up displayed transcripts from their last accepted seq after a real disconnect.
                self.history_at = [0; SLEEP_PANES];
            }
        }
        if !is_pending(&self.sessions) && sleep_refresh_due(&self.refresh, now) && store::supports("sessions") {
            sleep_refresh_started(&mut self.refresh, now);
            let options = RequestOptions { arg: self.events_seen as isize, background: true, ..Default::default() };
            self.sessions = Some(store::call_with("sessions", Json::object(), 15000, options, |r| run(|s| s.sessions_done(&r))));
        }
        sleep_tick(&mut self.wall, now);
        if !offline {
            self.reads(now);
        }
        if now >= self.replay_at {
            self.replay_at = now + 2400;
            if let Some((i, step)) = sleep_replay_next(&mut self.replay) {
                let step = step.clone();
                if self.wall.panes[i].replay {
                    sleep_apply(&mut self.wall, i, &step, now, true);
                }
            }
        }
        self.fx.push(Fx::Invalidate(self.window));
    }
}

fn file_call(args: Json, pane: usize, revision: isize) -> store::RequestHandle {
    let options = RequestOptions { tag: pane as i32, arg: revision, background: true, ..Default::default() };
    store::call_with("repo_file", args, 15000, options, |r| run(|s| s.file_done(&r)))
}

// MARK: - The header's API

/// Wakes the wall when the connection it shows is no longer the store's, or the main window was minimized.
pub fn scope_changed() {
    run(|s| {
        if s.idle.asleep && (!s.current() || iconic(s.main)) {
            s.wake();
        }
    })
}

/// The app lost the foreground: keys held then will not be released here.
pub fn deactivated() {
    run(|s| {
        s.pointer_reset();
        s.idle.held = [0; 9];
        s.idle.blocked = [0; 9];
    })
}

/// A dialog opens (`begin`) or closes: none sleeps while one is open.
pub fn modal(begin: bool) {
    run(|s| {
        s.pointer_reset();
        if begin {
            if s.idle.asleep {
                s.wake();
            }
            s.modals += 1;
        } else if s.modals > 0 {
            s.modals -= 1;
        }
        s.idle.input = now_ms();
    })
}

/// The minutes without input before the wall shows; 0 for never.
pub fn after() -> i32 {
    run(|s| s.minutes)
}

pub fn set_after(minutes: i32) {
    let minutes = sleep_minutes(minutes);
    run(|s| s.minutes = minutes);
    (hooks().write_sleep)(minutes);
    run(|s| s.wake());
}

/// The Settings screen's "Sleep after" button.
pub fn settings_action() {
    let choices = ["Never", "1 min", "2 min", "5 min", "10 min", "15 min", "30 min"];
    if let Some(chosen) = crate::app::choose("Sleep after", "Minutes without input on this computer.", &choices) {
        set_after(SLEEP_CHOICES[chosen]);
    }
}

/// The timer's entry point with monotonic milliseconds, also used by deterministic lifecycle tests.
pub fn pulse(now: u64) {
    run(|s| s.pulse(now))
}

/// WH_GETMESSAGE: any key, click or real pointer move counts as input; while asleep (and just after waking) it is
/// swallowed before the window it was for sees it.
unsafe extern "system" fn input_hook(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code >= 0 && wp.0 == PM_REMOVE.0 as usize {
        // SAFETY: for WH_GETMESSAGE, lp points at the MSG being retrieved, which the hook may change.
        let m = unsafe { &mut *(lp.0 as *mut MSG) };
        let consume = try_run(|s| input(s, m)).unwrap_or(false);
        if consume {
            m.message = WM_NULL;
            m.wParam = WPARAM(0);
            m.lParam = LPARAM(0);
        }
    }
    // SAFETY: passing the hook chain on, as every hook must.
    unsafe { CallNextHookEx(None, code, wp, lp) }
}

/// The hook's decision for one message: whether it is consumed.
fn input(s: &mut State, m: &MSG) -> bool {
    let msg = m.message;
    let key = (WM_KEYFIRST..=WM_KEYLAST).contains(&msg);
    let mv = msg == WM_MOUSEMOVE || msg == WM_NCMOUSEMOVE;
    if mv && !sleep_pointer_moved(&mut s.pointer, m.pt.x, m.pt.y) {
        return false;
    }
    let mouse = (WM_MOUSEFIRST..=WM_MOUSELAST).contains(&msg) || mv;
    let nc = (WM_NCLBUTTONDOWN..=WM_NCXBUTTONDBLCLK).contains(&msg);
    if !key && !mouse && !nc {
        return false;
    }
    let xbutton = if (m.wParam.0 >> 16) & 0xFFFF == XBUTTON1 { 260 } else { 261 };
    let mut button = 0u32;
    if matches!(msg, WM_KEYDOWN | WM_KEYUP | WM_SYSKEYDOWN | WM_SYSKEYUP) {
        button = m.wParam.0 as u32 + 1;
    }
    if (WM_LBUTTONDOWN..=WM_LBUTTONDBLCLK).contains(&msg) || (WM_NCLBUTTONDOWN..=WM_NCLBUTTONDBLCLK).contains(&msg) {
        button = 257;
    }
    if (WM_RBUTTONDOWN..=WM_RBUTTONDBLCLK).contains(&msg) || (WM_NCRBUTTONDOWN..=WM_NCRBUTTONDBLCLK).contains(&msg) {
        button = 258;
    }
    if (WM_MBUTTONDOWN..=WM_MBUTTONDBLCLK).contains(&msg) || (WM_NCMBUTTONDOWN..=WM_NCMBUTTONDBLCLK).contains(&msg) {
        button = 259;
    }
    if (WM_XBUTTONDOWN..=WM_XBUTTONDBLCLK).contains(&msg) || (WM_NCXBUTTONDOWN..=WM_NCXBUTTONDBLCLK).contains(&msg) {
        button = xbutton;
    }
    let up = matches!(
        msg,
        WM_KEYUP
            | WM_SYSKEYUP
            | WM_LBUTTONUP
            | WM_RBUTTONUP
            | WM_MBUTTONUP
            | WM_XBUTTONUP
            | WM_NCLBUTTONUP
            | WM_NCRBUTTONUP
            | WM_NCMBUTTONUP
            | WM_NCXBUTTONUP
    );
    let down = matches!(
        msg,
        WM_KEYDOWN
            | WM_SYSKEYDOWN
            | WM_LBUTTONDOWN
            | WM_RBUTTONDOWN
            | WM_MBUTTONDOWN
            | WM_XBUTTONDOWN
            | WM_NCLBUTTONDOWN
            | WM_NCRBUTTONDOWN
            | WM_NCMBUTTONDOWN
            | WM_NCXBUTTONDOWN
            | WM_LBUTTONDBLCLK
            | WM_RBUTTONDBLCLK
            | WM_MBUTTONDBLCLK
            | WM_XBUTTONDBLCLK
    );
    let asleep = s.idle.asleep;
    let consume = sleep_input(&mut s.idle, now_ms(), button, down, up);
    if asleep {
        s.wake();
    }
    consume
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            // A paint that arrives while the state is busy waits for the next pulse's invalidation.
            if try_run(|s| paint(hwnd, &s.wall)).is_some() {
                return LRESULT(0);
            }
        }
        WM_ERASEBKGND => return LRESULT(1),
        WM_TIMER if wp.0 == SLEEP_TIMER => {
            pulse(now_ms());
            return LRESULT(0);
        }
        _ => {}
    }
    // SAFETY: the default handling of the window's own message.
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

/// Creates the overlay over `main` and starts watching input.
pub fn start(main: HWND) {
    start_with(main, REAL_HOOKS);
}

/// [`start`] with the outside world replaced (the lifecycle tests' seams).
pub(crate) fn start_with(main: HWND, with: Hooks) {
    HOOKS.with(|h| h.set(with));
    let now = now_ms();
    let minutes = (with.read_sleep)();
    // SAFETY: registering the overlay's class (a repeat registration just fails) and creating it as a child of `main`,
    // then a thread-local message hook and the overlay's timer, all undone in `stop`.
    let (window, hook) = unsafe {
        let instance = GetModuleHandleW(None).ok().map(|m| m.into());
        let wc = WNDCLASSW {
            hInstance: instance.unwrap_or_default(),
            lpfnWndProc: Some(window_proc),
            lpszClassName: w!("BriareusSleep"),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            ..Default::default()
        };
        RegisterClassW(&wc);
        let window = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("BriareusSleep"),
            w!("Session activity"),
            WS_CHILD | WS_CLIPSIBLINGS,
            0,
            0,
            0,
            0,
            Some(main),
            None,
            instance,
            None,
        )
        .unwrap_or_default();
        let hook = SetWindowsHookExW(WH_GETMESSAGE, Some(input_hook), None, GetCurrentThreadId()).ok();
        if hook.is_some() && !window.is_invalid() {
            SetTimer(Some(window), SLEEP_TIMER, 80, None);
        }
        (window, hook)
    };
    run(|s| {
        s.main = main;
        s.minutes = minutes;
        s.idle.input = now;
        s.window = window;
        s.hook = hook;
        s.pointer_reset();
    });
}

/// Wakes, removes the hook and destroys the overlay.
pub fn stop() {
    let (hook, window) = run(|s| (s.hook.take(), s.window));
    if let Some(hook) = hook {
        // SAFETY: the hook `start` installed.
        unsafe {
            let _ = UnhookWindowsHookEx(hook);
        }
    }
    run(|s| s.wake());
    if !window.is_invalid() {
        // SAFETY: the overlay `start` created, destroyed once.
        unsafe {
            let _ = KillTimer(Some(window), SLEEP_TIMER);
            let _ = DestroyWindow(window);
        }
    }
    let old = SLEEP.with(|c| std::mem::take(&mut *c.borrow_mut()));
    drop(old);
    HOOKS.with(|h| h.set(REAL_HOOKS));
}
