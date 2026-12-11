//! Port of app/screen_conversation*.c and app/screen_conversation_internal.h: one conversation, its transcript, the
//! composer, and the actions on the session.
//!
//! - `mod.rs`: screen_conversation.c (reading, writing, lifecycle) and screen_conversation_review.c.
//! - `view.rs`: screen_conversation_view.c (the transcript's layout, the header and its menu, actions).
//! - `events.rs`: screen_conversation_events.c (one event, tool clusters, the turn footer).
//! - `footer.rs`: screen_conversation_footer.c (the chips, the composer box and its buttons).
//! - `composer.rs`: screen_conversation_composer.c (text, sending, voice, saved prompts).
//! - `pictures.rs`: screen_conversation_pictures.c (a reply's pictures).

mod composer;
mod events;
mod footer;
mod pictures;
pub(crate) mod tools;
mod view;

pub(crate) use composer::{
    ComposerHooks, EN_CHANGE, append_note, create as create_composer, focus as focus_control, is_window, line_count, set_text, set_voice_timer,
    text as control_text,
};
#[cfg(test)]
pub(crate) use composer::{select, selection};
pub use events::{column_w, column_x};

use super::{Cx, HeaderInfo, Screen, ScreenFlags, ScreenKind, ScreenRef, WeakScreen};
use crate::app;
use crate::attach_list::AttachList;
use crate::canvas::Canvas;
use crate::common::Poller;
use crate::detached;
use crate::doc::Doc;
use crate::image_cache;
use crate::saved_prompts::PromptPicker;
use crate::session_feed::SessionFeed;
use crate::store::{self, Request, RequestOptions, Slot, with_store};
use crate::voice::{VoiceNote, VoiceState};
use briareus_core::api::ApiErrorKind;
use briareus_core::json::Json;
use briareus_core::models::{Session, SessionEvent, Transcript};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::UI::WindowsAndMessaging::{DestroyWindow, GetParent, KillTimer, SW_HIDE, SW_SHOWNA, SetParent, SetTimer, ShowWindow};

pub const KIND: ScreenKind = ScreenKind::Conversation;

pub const ACT_ANSWER: i32 = 1000;
pub const ACT_TOOL_TOGGLE: i32 = 1001;
pub const ACT_DROP_QUEUED: i32 = 1002;
pub const ACT_REFRESH_OUTCOME: i32 = 1003;
pub const ACT_DISMISS_ERROR: i32 = 1004;
pub const ACT_REOPEN: i32 = 1005;
/// A picture under a reply; the arg is its index in [`ConversationScreen::picture_url`].
pub const ACT_PICTURE_OPEN: i32 = 1006;
pub const ACT_PICTURE_ALLOW: i32 = 1007;
pub const ACT_PICTURE_RETRY: i32 = 1008;
/// A video under a reply, which plays it in the app; the arg is as a picture's.
pub const ACT_VIDEO_OPEN: i32 = 1009;
pub const ACT_PREVIEW: i32 = 1050;
/// Plus a MENU_ id: the header's buttons.
pub const ACT_MENU_ITEM: i32 = 1100;

pub const TIMER_POLL: usize = 1;
pub const TIMER_WORKING: usize = 2;
pub const TIMER_VOICE: usize = 3;

pub const ID_COMPOSER: i32 = 301;

pub const TAG_REFRESH: i32 = 1;
const TAG_CHECK_OUTCOME: i32 = 3;
pub const TAG_MUTATE: i32 = 2;

pub const MENU_CHANGES: i32 = 1;
pub const MENU_PULL: i32 = 2;
pub const MENU_RENAME: i32 = 3;
pub const MENU_STOP: i32 = 4;
pub const MENU_CLOSE: i32 = 5;
pub const MENU_REOPEN: i32 = 6;
pub const MENU_DELETE: i32 = 7;
pub const MENU_COPY: i32 = 8;
pub const MENU_BROWSER: i32 = 9;
pub const MENU_WEBHOOK: i32 = 10;
pub const MENU_MAIL_WAKE: i32 = 11;
pub const MENU_RESOURCES: i32 = 12;
pub const MENU_QA_LOOP: i32 = 13;
pub const MENU_LINK_PR: i32 = 14;
pub const MENU_SESSION_TOOLS: i32 = 15;

pub const CHIP_WORKSPACE: usize = 0;
pub const CHIP_PROJECT: usize = 1;
pub const CHIP_BRANCH: usize = 2;
pub const CHIP_PROVIDER: usize = 3;
pub const CHIP_MODEL: usize = 4;
pub const CHIP_EFFORT: usize = 5;
pub const CHIP_COUNT: usize = 6;

thread_local! {
    static NEXT_WATCH: Cell<usize> = const { Cell::new(1) };
}

/// One conversation (C `ConversationScreen`).
pub struct ConversationScreen {
    pub initial: Session,
    pub snapshot: Option<Session>,
    pub transcript: Transcript,
    pub loaded: bool,
    pub restored: bool,
    pub unsaved: bool,
    pub retimed: bool,
    pub removed: bool,
    pub busy: bool,
    pub loading: bool,
    pub uncertain: bool,
    pub pending_full: bool,
    pub pending_refresh: bool,
    check_outcome: bool,
    pub renaming: bool,
    pub dialog_open: bool,
    pub error: Option<String>,
    pub write_error: Option<String>,
    pub req_refresh: Slot,
    pub req_mutate: Slot,
    tools: tools::SessionTools,
    preview: super::preview::Preview,
    /// The arguments of the write under way, as the C kept them on its request.
    pub mutate_args: Option<Json>,
    pub poller: Poller,
    pub(crate) feed: Option<SessionFeed>,
    reading: bool,
    window_shown: bool,
    follow_allowed: bool,
    reconnected: bool,
    pub composer: Option<HWND>,
    pub composer_lines: i32,
    pub composer_rc: RECT,
    /// Tool rows opened, by their first event's seq.
    expanded: Vec<i32>,
    pub tick: Rc<Cell<i32>>,
    pub voice: Option<VoiceNote>,
    prompts: Option<PromptPicker>,
    pub files: AttachList,
    // The footer's hit rects, from the last paint.
    pub mic_rc: RECT,
    pub send_rc: RECT,
    pub discard_rc: RECT,
    pub attach_rc: RECT,
    pub prompts_rc: RECT,
    pub at_bottom: bool,
    /// Where the view was when a picture was opened from above the end; -1 otherwise.
    pub return_scroll: i32,
    /// The pictures the last layout showed, by the index their items carry.
    pictures: Rc<RefCell<Vec<String>>>,
    /// The screen itself, for the composer's hooks and the picker.
    me: WeakScreen,
    watch_id: usize,
}

/// C `conversation_screen_new`.
pub fn new(initial: &Session) -> ScreenRef {
    let watch_id = NEXT_WATCH.with(|n| {
        let id = n.get();
        n.set(id + 1);
        id
    });
    let s = ConversationScreen {
        initial: initial.clone(),
        snapshot: None,
        transcript: Transcript::new(),
        loaded: false,
        restored: false,
        unsaved: false,
        retimed: false,
        removed: false,
        busy: false,
        loading: false,
        uncertain: false,
        pending_full: false,
        pending_refresh: false,
        check_outcome: false,
        renaming: false,
        dialog_open: false,
        error: None,
        write_error: None,
        req_refresh: None,
        req_mutate: None,
        tools: tools::SessionTools::default(),
        preview: Default::default(),
        mutate_args: None,
        poller: Poller::default(),
        feed: None,
        reading: false,
        window_shown: false,
        follow_allowed: false,
        reconnected: false,
        composer: None,
        composer_lines: 1,
        composer_rc: RECT::default(),
        expanded: Vec::new(),
        tick: Rc::new(Cell::new(0)),
        voice: None,
        prompts: None,
        files: AttachList::new(WeakScreen::default(), "message"),
        mic_rc: RECT::default(),
        send_rc: RECT::default(),
        discard_rc: RECT::default(),
        attach_rc: RECT::default(),
        prompts_rc: RECT::default(),
        at_bottom: true,
        return_scroll: -1,
        pictures: Rc::new(RefCell::new(Vec::new())),
        me: WeakScreen::default(),
        watch_id,
    };
    let screen = ScreenRef::new(Some(&format!("conversation:{}", initial.id())), s);
    screen.with_as(|s: &mut ConversationScreen, cx| s.init(cx));
    screen
}

impl ConversationScreen {
    fn init(&mut self, cx: &Cx) {
        self.me = cx.screen().downgrade();
        self.files = AttachList::new(self.me.clone(), "message");
        let weak = self.me.clone();
        image_cache::watch(self.watch_id, move || {
            if let Some(pane) = weak.upgrade().and_then(|s| s.pane()) {
                pane.relayout();
            }
        });
        self.prompts_init(cx);
        if store::can_transcribe() {
            let weak = self.me.clone();
            self.voice = Some(VoiceNote::new(move || {
                if let Some(s) = weak.upgrade() {
                    s.call(|s, cx| {
                        if let Some(s) = s.as_any_mut().downcast_mut::<ConversationScreen>() {
                            s.voice_changed(cx);
                        }
                    });
                }
            }));
        }
    }

    /// The latest record of the session (C `screen_conversation_session`).
    pub fn session(&self) -> &Session {
        self.snapshot.as_ref().unwrap_or(&self.initial)
    }

    fn cache_key(&self) -> String {
        format!("transcript:{}", self.initial.id())
    }

    /// C `screen_conversation_can_message`.
    pub fn can_message(&self) -> bool {
        store::supports("message") && self.session().status() != "closed"
    }

    /// The picture behind a picture item's arg.
    pub fn picture_url(&self, arg: isize) -> Option<String> {
        self.pictures.borrow().get(usize::try_from(arg).ok()?).cloned()
    }

    fn base_poll_ms(&self) -> i32 {
        if self.session().is_active() { 2000 } else { 7000 }
    }

    fn set_timer(cx: &Cx, id: usize, ms: u32, on: bool) {
        let Some(hwnd) = cx.hwnd() else { return };
        // SAFETY: timers on the pane's own window.
        unsafe {
            if on {
                SetTimer(Some(hwnd), id, ms, None);
            } else {
                let _ = KillTimer(Some(hwnd), id);
            }
        }
    }

    // MARK: - Reading

    fn start_polling(&mut self, cx: &Cx) {
        if self.reading && !self.removed && let Some(pane) = cx.pane() {
            self.poller.start(&pane, TIMER_POLL, self.base_poll_ms());
        }
    }

    fn set_reading(&mut self, cx: &Cx, reading: bool) {
        if self.reading == reading {
            return;
        }
        self.reading = reading;
        if reading {
            self.follow_allowed = true;
            self.reconnected = false;
            self.restore_transcript(cx);
            self.start_polling(cx);
        } else {
            self.feed = None;
            self.poller.stop();
            self.req_refresh = None;
            self.loading = false;
        }
    }

    fn follow(&mut self, cx: &Cx) -> bool {
        if !self.reading || !self.window_shown || !self.follow_allowed || store::offline() {
            return false;
        }
        let mut args = Json::object();
        args.set_str("sessionId", Some(self.initial.id()));
        args.set_num("since", f64::from(self.transcript.cursor));
        self.feed = SessionFeed::start(cx, "session_events", args);
        self.follow_allowed = self.feed.is_some();
        if self.follow_allowed {
            self.poller.stop();
        }
        self.follow_allowed
    }

    fn append_transcript(&mut self, events: &Json, full: bool) {
        if full {
            self.transcript = Transcript::new();
        }
        self.transcript.append(events);
        self.tools.btw_answers.retain(|answer| !tools::has_side_answer(&self.transcript, &answer.id));
        if let Some(cache) = with_store(|s| s.cache.clone()) {
            let key = self.cache_key();
            if full || self.unsaved {
                self.unsaved = !cache.replace(&self.transcript.to_json(), &key);
            } else if events.count() > 0 {
                self.unsaved = !cache.append(events, &key);
            }
        }
    }

    pub(crate) fn read_preview(&mut self, cx: &Cx) {
        if !self.removed && store::supports("sessionsPreview") {
            let args = super::preview::session_args(self.initial.id());
            self.preview.request = Some(store::call("sessionsPreview", args, 0, cx.deliver(
                |s: &mut ConversationScreen, cx, req| {
                    s.preview.done(req);
                    cx.header_changed();
                },
            )));
        }
    }

    fn session_changed(&mut self, cx: &Cx) {
        self.poller.set_base(self.base_poll_ms());
        if cx.pane().and_then(|p| p.top()).as_ref() == Some(cx.screen()) {
            self.show_panel(cx);
        }
        Self::set_timer(cx, TIMER_WORKING, 120, self.session().is_active());
    }

    fn drain_feed(&mut self, cx: &Cx) {
        let Some(feed) = &self.feed else { return };
        let batch = feed.drain();
        // An open stream can stay idle and send only keep-alive comments.
        if batch.opened || !batch.events.is_empty() {
            self.reconnected = false;
        }
        let mut events = Vec::new();
        let mut cursor = self.transcript.cursor;
        let mut snapshot = None;
        for (name, value) in batch.events {
            match SessionEvent::parse(&name, &value) {
                Some(SessionEvent::Transcript(event)) if event.seq > cursor => {
                    if event.raw.get("hidden").bool_tristate() == 1 {
                        // A Clear or compaction changes which earlier lines the server shows.
                        self.refresh(cx, true);
                        return;
                    }
                    cursor = event.seq;
                    events.push(event.raw);
                }
                Some(SessionEvent::Snapshot(session)) if session.id() == self.initial.id() => snapshot = Some(session),
                _ => {}
            }
        }
        if let Some(session) = snapshot {
            if self.session().raw.get("serveLinks") != session.raw.get("serveLinks") {
                self.read_preview(cx);
            }
            self.snapshot = Some(session);
            self.session_changed(cx);
            cx.header_changed();
            cx.relayout();
        }
        if !events.is_empty() {
            self.append_transcript(&Json::Array(events), false);
            cx.relayout();
        }
        if let Some(end) = batch.end {
            self.feed = None;
            if end.is_ok() && !self.reconnected {
                self.reconnected = true;
                if self.follow(cx) {
                    return;
                }
            }
            self.follow_allowed = false;
            self.start_polling(cx);
        }
    }

    fn refresh_done(&mut self, cx: &Cx, req: Request) {
        self.loading = false;
        let full = req.arg != 0;
        if !req.ok {
            if self.review_removed(cx, &req) {
                return;
            }
            store::request_error_into(&mut self.error, &req);
            self.loaded = true;
            self.poller.finished(true, req.error.as_ref().map_or(-1.0, |e| e.retry_after));
        } else {
            let result = req.result.clone().unwrap_or(Json::Null);
            let events = result.get("events");
            if let Some(next) = Session::parse(result.get("session")) {
                if self.session().raw.get("serveLinks") != next.raw.get("serveLinks") {
                    self.read_preview(cx);
                }
                if req.tag == TAG_CHECK_OUTCOME && next.id() == self.initial.id() && events.is_array() {
                    self.uncertain = false;
                    self.write_error = None;
                    if let Some(pane) = cx.pane() {
                        pane.footer_changed();
                    }
                }
                self.snapshot = Some(next);
            }
            self.append_transcript(events, full);
            self.error = None;
            self.loaded = true;
            self.session_changed(cx);
            self.poller.finished(false, -1.0);
        }
        cx.relayout();
        cx.header_changed();
        // A read asked for while this one was out goes now; after a failed one it waits for the poller's retry and its
        // backoff.
        if req.ok && (self.pending_full || self.pending_refresh) {
            let f = self.pending_full;
            self.pending_full = false;
            self.pending_refresh = false;
            self.refresh(cx, f);
        } else if req.ok {
            self.follow(cx);
        }
    }

    fn restore_transcript(&mut self, cx: &Cx) {
        if !self.restored {
            // Saved events show at once and move the cursor, so only what happened since is downloaded.
            self.restored = true;
            if let Some(cache) = with_store(|s| s.cache.clone()) {
                let saved = cache.lines(&self.cache_key());
                self.transcript.append(&saved);
            }
            if !self.transcript.events.is_empty() {
                cx.relayout();
            }
        }
    }

    /// C `screen_conversation_refresh`.
    pub fn refresh(&mut self, cx: &Cx, full: bool) {
        if self.removed {
            return;
        }
        // A poll already reading must not swallow a refresh, which waits its turn.
        if self.loading {
            if full {
                self.pending_full = true;
            } else {
                self.pending_refresh = true;
            }
            return;
        }
        // A read still queued (after a failed one, or one the hidden screen cancelled) is this one, not a second after it.
        let mut full = full || self.pending_full;
        self.pending_full = false;
        self.pending_refresh = false;
        self.loading = true;
        if self.feed.take().is_some() {
            self.start_polling(cx);
        }
        self.restore_transcript(cx);
        // A transcript saved before messages showed their time has none; it is read again once to get them.
        if !self.retimed && !self.transcript.events.is_empty() && self.transcript.events.iter().all(|e| e.t().is_none()) {
            full = true;
        }
        self.retimed = true;
        let mut args = Json::object();
        args.set_str("sessionId", Some(self.initial.id()));
        args.set_num("since", if full { 0.0 } else { self.transcript.cursor as f64 });
        let done = cx.deliver(|s: &mut ConversationScreen, cx: &Cx, req: Request| s.refresh_done(cx, req));
        let check_outcome = full && std::mem::take(&mut self.check_outcome);
        let tag = if check_outcome { TAG_CHECK_OUTCOME } else { TAG_REFRESH };
        let options = RequestOptions { tag, arg: isize::from(full), ..Default::default() };
        self.req_refresh = Some(store::call_with("session", args, 0, options, done));
    }

    // MARK: - Writing

    fn mutate_done(&mut self, cx: &Cx, req: Request) {
        self.busy = false;
        self.req_mutate = None;
        let name = req.operation.clone();
        let confirmed = name != "message" || req.result.as_ref().is_some_and(|result| {
            let session = result.get("session");
            session.get("id").str() == Some(self.initial.id()) && session.get("status").str().is_some()
        });
        if !req.ok || !confirmed {
            self.write_error = Some(req.error_or_unexpected());
            // A refusal (draining, closed elsewhere) changed nothing, so the screen stays usable; it is read again,
            // since a refusal often means what it shows is out of date.
            if req.ok || req.outcome_unknown() {
                self.uncertain = true;
            } else {
                self.refresh(cx, false);
            }
            cx.relayout();
            cx.header_changed();
            return;
        }
        if name == "message" {
            if Some(self.composer_text().as_str()) == req.args.get("text").str() {
                self.set_composer_text(cx, "");
                if let Some(p) = cx.pane() {
                    p.stick_to_bottom(true);
                    p.scroll_to_bottom();
                }
            }
            // The files that went with it; one attached since stays for the next message.
            self.files.sent(req.args.get("attachments"));
        }
        if name == "delete" {
            // The sidebar drops the row now instead of at its next poll; the transcript goes with it.
            crate::screens::projects::sessions_forget(self.initial.repo(), self.initial.id());
            // Beside the list there is nothing to go back to: the right-hand side empties instead.
            if let Some(pane) = cx.pane() {
                if pane.depth() > 1 {
                    pane.pop();
                } else if detached::pane(&pane) {
                    detached::close(&pane);
                } else {
                    app::clear_detail();
                }
            }
            return;
        }
        cx.header_changed();
        // A Clear or a compaction hides lines already on screen, so the transcript is read again whole.
        self.refresh(cx, name == "clear" || name == "compact");
    }

    /// C `screen_conversation_mutate`.
    pub fn mutate(&mut self, cx: &Cx, name: &str, extra: Option<Json>) {
        if self.busy || self.uncertain || self.removed {
            return;
        }
        self.busy = true;
        self.write_error = None;
        let mut args = Json::object();
        args.set_str("sessionId", Some(self.initial.id()));
        if let Some(extra) = &extra {
            args.merge(extra);
        }
        self.mutate_args = Some(args.clone());
        let done = cx.deliver(|s: &mut ConversationScreen, cx: &Cx, req: Request| s.mutate_done(cx, req));
        let options = RequestOptions { tag: TAG_MUTATE, ..Default::default() };
        self.req_mutate = Some(store::call_with(name, args, 0, options, done));
        cx.relayout();
        cx.header_changed();
    }

    /// C `screen_conversation_confirm_and_mutate`.
    pub fn confirm_and_mutate(&mut self, cx: &Cx, action: &str) {
        let title = match action {
            "delete" => "Permanently delete this conversation and its transcript?",
            "cancel" => "Stop the running agent?",
            "close" => "Close this conversation?",
            _ => "Reopen this conversation?",
        };
        self.dialog_open = true;
        let ok = app::confirm(title, "", Some("Confirm"), action == "delete" || action == "cancel");
        self.dialog_open = false;
        if ok {
            self.mutate(cx, action, None);
        }
    }

    // MARK: - Review

    /// A missing one-shot review is terminal, but does not establish a successful verdict
    /// (C `screen_conversation_review_removed`).
    fn review_removed(&mut self, cx: &Cx, req: &Request) -> bool {
        let Some(e) = &req.error else { return false };
        if e.kind != ApiErrorKind::Http || e.status != 404 {
            return false;
        }
        let last = self.session().clone();
        if last.raw.get("activity").str() != Some("review") {
            return false;
        }
        if last.pull_number() == 0 || last.repo().is_none_or(str::is_empty) {
            return false;
        }
        let mut ended = last;
        ended.raw.set_str("status", Some("closed"));
        self.snapshot = Some(ended);
        self.removed = true;
        self.loaded = true;
        self.pending_full = false;
        self.pending_refresh = false;
        self.error = None;
        self.poller.stop();
        Self::set_timer(cx, TIMER_WORKING, 0, false);
        cx.relayout();
        cx.header_changed();
        true
    }

    // MARK: - Lifecycle

    /// The column at the right: the session's pull request and context usage, while this conversation is the main
    /// window's page itself and the session has any of them.
    fn show_panel(&self, cx: &Cx) {
        let Some(pane) = cx.pane() else { return };
        if app::detail_pane().as_ref() != Some(&pane) {
            return;
        }
        if pane.root().as_ref() == Some(cx.screen()) && crate::screens::panel::wanted(self.session()) {
            app::set_panel(Some(crate::screens::panel::new(self.session())));
            crate::screens::panel::update(self.session());
        } else {
            app::set_panel(None);
        }
    }

    fn create_composer(&mut self, parent: HWND) {
        let hooks = ComposerHooks {
            screen: self.me.clone(),
            files: self.files.clone(),
            enter: |s, cx| {
                if let Some(s) = s.as_any_mut().downcast_mut::<ConversationScreen>() {
                    s.send_message(cx);
                }
            },
            focus: |_, cx, _| {
                if let Some(p) = cx.pane() {
                    p.footer_changed();
                }
            },
        };
        self.composer = create_composer(parent, ID_COMPOSER, "Reply\u{2026}", hooks);
    }

    /// Ctrl+R and F5: everything again, the pictures that failed with it.
    fn refresh_all(&mut self, cx: &Cx) {
        image_cache::retry_failed();
        self.read_preview(cx);
        // A refresh requested by the person can reconcile a write. Feed and reconnect refreshes only update the view.
        self.check_outcome = self.uncertain;
        self.refresh(cx, true);
    }

    pub(crate) fn is_expanded(&self, seq: i32) -> bool {
        self.expanded.contains(&seq)
    }
    pub(crate) fn toggle_expanded(&mut self, seq: i32) {
        if let Some(i) = self.expanded.iter().position(|s| *s == seq) {
            self.expanded.swap_remove(i);
        } else {
            self.expanded.push(seq);
        }
    }
}

/// Runs a session operation through its open conversation, which shows its progress and errors and reads the session
/// again afterwards (C `conversation_session_op`).
pub fn conversation_session_op(session_id: &str, operation: &str, extra: Option<Json>) {
    let Some(top) = app::detail_pane().and_then(|p| p.top()) else { return };
    if !top.has_id(&format!("conversation:{session_id}")) {
        return;
    }
    let operation = operation.to_string();
    top.call(move |s, cx| {
        if let Some(s) = s.as_any_mut().downcast_mut::<ConversationScreen>() {
            s.mutate(cx, &operation, extra);
        }
    });
}

impl Screen for ConversationScreen {
    fn flags(&self) -> ScreenFlags {
        ScreenFlags { detachable: true, searchable: true, effective_visibility: false }
    }

    fn destroy(&mut self, cx: &Cx) {
        self.feed = None;
        self.req_refresh = None;
        self.req_mutate = None;
        self.tools.request = None;
        self.preview.request = None;
        image_cache::unwatch(self.watch_id);
        self.poller.stop();
        Self::set_timer(cx, TIMER_WORKING, 0, false);
        Self::set_timer(cx, TIMER_VOICE, 0, false);
        self.voice = None;
        if let Some(p) = &self.prompts {
            p.free();
        }
        self.files.free();
        if let Some(c) = self.composer.take() {
            // SAFETY: the control this screen made.
            unsafe {
                let _ = DestroyWindow(c);
            }
        }
    }

    fn layout(&mut self, cx: &Cx, doc: &mut Doc) {
        self.layout_view(cx, doc);
    }

    fn header(&mut self, _cx: &Cx, info: &mut HeaderInfo) {
        self.header_view(info);
    }

    fn action(&mut self, cx: &Cx, action: i32, arg: isize, _pt: POINT) {
        self.action_view(cx, action, arg);
    }

    fn timer(&mut self, cx: &Cx, id: usize) {
        if self.feed.as_ref().is_some_and(|feed| feed.timer == id) {
            self.drain_feed(cx);
            return;
        }
        if id == TIMER_WORKING {
            self.tick.set(self.tick.get() + 1);
            if let Some(p) = cx.pane() {
                p.repaint();
            }
            return;
        }
        if id == TIMER_VOICE {
            if let Some(v) = &self.voice {
                v.tick();
            }
            if let Some(p) = cx.pane() {
                p.footer_changed();
            }
            return;
        }
        if self.poller.fired(id) {
            let enabled = !self.busy && !self.renaming && !self.dialog_open;
            if enabled && !self.loading {
                self.refresh(cx, false);
            } else {
                self.poller.finished(false, -1.0);
            }
        }
    }

    fn footer_height(&mut self, _cx: &Cx, width: i32) -> i32 {
        self.footer_height_for(width)
    }
    fn footer_layout(&mut self, cx: &Cx, rc: &RECT) {
        self.footer_layout_at(cx, rc);
    }
    fn footer_paint(&mut self, _cx: &Cx, cv: &mut Canvas, rc: &RECT) {
        self.footer_paint_at(Some(cv), rc);
    }
    fn footer_click(&mut self, cx: &Cx, pt: POINT) {
        self.footer_click_at(cx, pt);
    }

    fn visible(&mut self, cx: &Cx, shown: bool) {
        let Some(pane) = cx.pane() else { return };
        let hwnd = pane.hwnd();
        if shown {
            if self.composer.is_none() {
                self.create_composer(hwnd);
            }
            // The composer goes with the conversation into a window of its own, and back.
            if let Some(c) = self.composer
                // SAFETY: plain queries and reparenting of this screen's control.
                && unsafe { GetParent(c) }.ok() != Some(hwnd)
            {
                // SAFETY: as above.
                unsafe {
                    let _ = SetParent(c, Some(hwnd));
                }
            }
            // Back from a page pushed over the conversation (a picture, Changes, the pull request), the composer hidden
            // on the way out comes back now rather than waiting on a footer layout that may already have run.
            if let Some(c) = self.composer
                && self.can_compose()
            {
                // SAFETY: this screen's control.
                unsafe {
                    let _ = ShowWindow(c, SW_SHOWNA);
                }
            }
            crate::trace!("conversation {} visible(true): composer {:?}, can_compose={}", self.initial.id(), self.composer.map(|c| c.0), self.can_compose());
            pane.relayout();
            self.show_panel(cx);
            pane.stick_to_bottom(true);
            pane.show_bottom_button(true);
            self.read_preview(cx);
            self.set_reading(cx, true);
            if self.session().is_active() {
                Self::set_timer(cx, TIMER_WORKING, 120, true);
            }
            if self.return_scroll < 0 {
                pane.scroll_to_bottom();
            } else {
                pane.stick_to_bottom(false);
                pane.relayout();
                pane.scroll_after_layout(self.return_scroll);
            }
            self.return_scroll = -1;
        } else {
            self.set_reading(cx, false);
            Self::set_timer(cx, TIMER_WORKING, 0, false);
            Self::set_timer(cx, TIMER_VOICE, 0, false);
            if let Some(v) = &self.voice {
                v.drop_note();
            }
            crate::trace!("conversation {} visible(false): composer hidden", self.initial.id());
            if let Some(c) = self.composer {
                // SAFETY: this screen's control.
                unsafe {
                    let _ = ShowWindow(c, SW_HIDE);
                }
            }
            // A pull request pushed over the conversation fills the window; the column returns with the conversation.
            if app::detail_pane().as_ref() == Some(&pane) {
                app::set_panel(None);
            }
        }
    }

    fn window_visible(&mut self, cx: &Cx, shown: bool) {
        self.window_shown = shown;
        // A temporary hide stops streaming. Navigation owns the pending read and poller cleanup.
        if !shown {
            self.feed = None;
        } else if self.feed.is_none() && !self.poller.running {
            self.start_polling(cx);
        }
        self.prompts().visible(shown);
    }

    fn command(&mut self, cx: &Cx, id: i32, code: i32, control: HWND) {
        self.command_at(cx, id, code, control);
    }

    fn key(&mut self, cx: &Cx, vk: u32, ctrl: bool, _shift: bool) -> bool {
        if vk == 0x74 || (ctrl && vk == u32::from(b'R')) {
            self.refresh_all(cx);
            return true;
        }
        false
    }

    fn refresh(&mut self, cx: &Cx) {
        self.refresh_all(cx);
    }

    fn connection_changed(&mut self, cx: &Cx, offline: bool) {
        if offline {
            self.feed = None;
            self.start_polling(cx);
        } else {
            self.follow_allowed = true;
            self.reconnected = false;
            self.refresh(cx, true);
        }
    }

    fn scrolled(&mut self, cx: &Cx, at_bottom: bool) {
        self.at_bottom = at_bottom;
        if let Some(p) = cx.pane() {
            p.stick_to_bottom(at_bottom);
        }
    }

    fn activated(&mut self, cx: &Cx, active: bool) {
        // Recording cannot go on in the background: what was said until then is transcribed, as if stopped.
        if !active
            && let Some(v) = &self.voice
            && v.state() == VoiceState::Recording
        {
            v.stop();
        }
        if active && self.feed.is_none() {
            self.start_polling(cx);
        }
    }
}
