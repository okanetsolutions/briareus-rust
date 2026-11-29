//! Port of app/common.c: shared screen helpers (screens.h "Shared helpers"): the backoff Poller, the shared pull-list
//! cooldowns, `session_subtitle`, and the doc rows screens share (session rows, label chips, linked/pull/issue rows,
//! epic progress, tabnav tabs) and `form_shortcut_character`.
//!
//! The doc rows are free functions over `&mut Doc`; what a custom painter draws is captured in its closure (the C kept
//! it in `item->data`). C's `set_string` is plain assignment in Rust.

use crate::canvas::{font_height, text_width};
use crate::doc::{BadgeSpec, ButtonSpec, Doc, Item, Paint};
use crate::pane::{Pane, WeakPane};
use crate::store;
use crate::theme::{
    Color, DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_RIGHT, DT_SINGLELINE, DT_VCENTER, FontId, blend, draw_chip, format_relative,
    rgb, theme,
};
use briareus_core::board::{
    BoardLink, IssueSummary, PullLabel, PullSummary, ReviewStatus, StackPosition, board_link_not_planned, board_link_reference,
    issue_is_epic, pull_has_conflicts, pull_label_rgb, review_status_of_reviewers, review_status_text, stack_position_label,
};
use briareus_core::api::{ApiError, ApiErrorKind};
use briareus_core::json::Json;
use briareus_core::models::{Session, board_date_parse};
use briareus_core::strutil;
use std::cell::RefCell;
use std::time::{SystemTime, UNIX_EPOCH};
use windows::Win32::Foundation::RECT;
use windows::Win32::UI::WindowsAndMessaging::{KillTimer, SetTimer};

/// Milliseconds since 1970, UTC (C `epoch_milliseconds`).
pub fn epoch_milliseconds() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0.0, |d| d.as_millis() as f64)
}

/// Seconds since 1970 (C `time(NULL)`).
pub fn now_seconds() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

/// The control characters a form's Edit must not insert because the form handles their keys: Tab, Ctrl+S, Ctrl+A,
/// Escape, and Enter on a single line.
pub fn form_shortcut_character(character: char, multiline: bool) -> bool {
    match character {
        '\t' | '\u{13}' | '\u{01}' | '\u{1B}' => true,
        '\r' => !multiline,
        _ => false,
    }
}

// MARK: - Polling

/// A screen's poll with exponential backoff (C `Poller`): a timer on its pane's window, re-armed by
/// [`Poller::finished`] after each read, paused while the app is in the background.
///
/// Screens on one pane share its window and most name their poll `TIMER_POLL` (1). In the C a covered screen stopped
/// its poll before the new top started its own. Here a busy screen hears it is hidden only once its callback returns:
/// the project list opens a project from its own click, so it stops its poll just after the project's conversations
/// started theirs, on the same window. With one shared id that stop ended the conversations' poll and left them
/// "Loading…" until the window was next activated. So each poller arms its window timer under an id of its own
/// ([`Poller::window_timer`]); [`Poller::fired`] answers to that id and to the screen's own constant.
#[derive(Clone, Default)]
pub struct Poller {
    pub pane: Option<WeakPane>,
    /// The screen's name for its poll timer, as it passes to `start` and `fired`.
    pub timer_id: usize,
    /// The window timer's id, unique to this poller; 0 until `start` gives it one.
    pub window_timer: usize,
    pub base_ms: i32,
    pub running: bool,
    /// Consecutive failed reads.
    pub failures: i32,
    /// The last failure's Retry-After in seconds; < 0 without one.
    pub retry_after: f64,
}

/// Window timer ids for pollers: above the screens' own timer ids and the pane's (0x7F01).
static NEXT_POLL_TIMER: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0x1_0000);

impl Poller {
    fn hwnd(&self) -> Option<windows::Win32::Foundation::HWND> {
        self.pane.as_ref().and_then(WeakPane::upgrade).map(|p| p.hwnd())
    }
    /// Starts polling every `base_ms`: the first read comes at once (C `poller_start`).
    pub fn start(&mut self, pane: &Pane, timer_id: usize, base_ms: i32) {
        if self.window_timer == 0 {
            self.window_timer = NEXT_POLL_TIMER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        crate::trace!(
            "poll start timer {timer_id} ({:#x}) on {:?} every {base_ms} ms (top {:?})",
            self.window_timer,
            pane.hwnd().0,
            pane.top().and_then(|t| t.id().map(str::to_string))
        );
        // A poll moving to another pane leaves no timer behind on the old one.
        if self.running
            && let Some(old) = self.hwnd()
            && old != pane.hwnd()
        {
            // SAFETY: the timer this poller set on its previous pane's window.
            let _ = unsafe { KillTimer(Some(old), self.window_timer) };
        }
        self.pane = Some(pane.downgrade());
        self.timer_id = timer_id;
        self.base_ms = base_ms;
        self.running = true;
        // SAFETY: a timer on the pane's own window; it is killed in `stop`, and the window ignores it once destroyed.
        unsafe { SetTimer(Some(pane.hwnd()), self.window_timer, 1, None) };
    }
    pub fn stop(&mut self) {
        crate::trace!("poll stop timer {} ({:#x}, running={})", self.timer_id, self.window_timer, self.running);
        if self.running
            && let Some(hwnd) = self.hwnd()
        {
            // SAFETY: the timer `start` set on the pane's window.
            let _ = unsafe { KillTimer(Some(hwnd), self.window_timer) };
        }
        self.running = false;
    }
    /// A read finished: count the failure (with its Retry-After) or reset, and arm the next poll while running.
    pub fn finished(&mut self, failed: bool, retry_after: f64) {
        if failed {
            self.failures += 1;
        } else {
            self.failures = 0;
        }
        self.retry_after = if failed { retry_after } else { -1.0 };
        if !self.running {
            return;
        }
        if let Some(hwnd) = self.hwnd() {
            let delay = store::poll_delay_ms(self.base_ms, self.failures, self.retry_after);
            // SAFETY: re-arms the timer on the pane's own window.
            unsafe { SetTimer(Some(hwnd), self.window_timer, delay.max(1) as u32, None) };
        }
    }
    /// Whether timer `id` is this poll's and it should read now. The timer is one-shot: `finished` re-arms it.
    /// `id` is the window timer's, or the screen's own constant when a test fires it by name.
    pub fn fired(&mut self, id: usize) -> bool {
        if !self.running || (id != self.window_timer && id != self.timer_id) {
            return false;
        }
        let Some(hwnd) = self.hwnd() else { return false };
        // SAFETY: the timer `start` set on the pane's window.
        let _ = unsafe { KillTimer(Some(hwnd), self.window_timer) };
        // Polling pauses while the app is in the background and resumes with it.
        if !store::with_store(|s| s.active) {
            // SAFETY: as above.
            unsafe { SetTimer(Some(hwnd), self.window_timer, 2000, None) };
            return false;
        }
        true
    }
    pub fn set_base(&mut self, base_ms: i32) {
        self.base_ms = base_ms;
    }
}

// MARK: - Pull list cooldowns

// Keep this separate from the screen poller: sessions/actions still poll during a list cooldown.
fn pulls_retry_key(repo: &str) -> String {
    store::with_store(|s| format!("pulls-retry:{}:{}:{}", s.server.as_deref().unwrap_or(""), s.device.id, repo))
}

/// A live deadline, kept even when successful cache writes are later invalidated.
struct PullsRetry {
    until: i64,
    failures: i32,
    key: String,
}

thread_local! {
    // C's process-lifetime list; per UI thread here, as the store is.
    static PULLS_RETRIES: RefCell<Vec<PullsRetry>> = const { RefCell::new(Vec::new()) };
}

/// Drops the expired deadlines that carry no failure streak; the index of `key`'s entry, if any.
fn pulls_retry_live(list: &mut Vec<PullsRetry>, key: &str) -> Option<usize> {
    let now = now_seconds();
    list.retain(|e| e.until > now || e.failures != 0);
    list.iter().position(|e| e.key == key)
}

/// The deadline saved in the response cache, so it outlives the app; 0 for none.
fn saved_until(key: &str) -> i64 {
    let saved = store::with_store(|s| s.cache.clone()).and_then(|c| c.value(key));
    saved.and_then(|v| v.get("until").num()).map_or(0, |until| until as i64)
}

fn save_until(key: &str, until: i64) {
    let mut saved = Json::object();
    saved.set_num("until", until as f64);
    if let Some(cache) = store::with_store(|s| s.cache.clone()) {
        cache.store(&saved, key);
    }
}

/// Until when (Unix seconds) the pull list of `repo` must not be read again on this server and device; 0 for none.
pub fn pulls_retry_deadline(repo: &str) -> i64 {
    let key = pulls_retry_key(repo);
    let until = saved_until(&key);
    let live = PULLS_RETRIES.with(|r| {
        let mut list = r.borrow_mut();
        pulls_retry_live(&mut list, &key).map(|i| list[i].until)
    });
    match live {
        Some(live) if live > now_seconds() && live > until => live,
        _ => until,
    }
}

/// A failed pull list read: the next one waits for Retry-After, a minute after a 429, else the backoff of the streak.
pub fn pulls_note_failure(repo: &str, error: &ApiError, now: i64) {
    if error.kind == ApiErrorKind::Cancelled {
        return;
    }
    let previous = pulls_retry_deadline(repo);
    let key = pulls_retry_key(repo);
    let failures = PULLS_RETRIES.with(|r| {
        let mut list = r.borrow_mut();
        let i = match pulls_retry_live(&mut list, &key) {
            Some(i) => i,
            None => {
                list.insert(0, PullsRetry { until: previous, failures: 0, key: key.clone() });
                0
            }
        };
        // The failure streak must survive deadline expiry, navigation and cache invalidation.
        if list[i].failures < 6 {
            list[i].failures += 1;
        }
        list[i].failures
    });
    let mut seconds = error.retry_after;
    if seconds < 0.0 {
        seconds = if error.kind == ApiErrorKind::Http && error.status == 429 {
            60.0
        } else {
            store::poll_delay_ms(0, failures, -1.0) as f64 / 1000.0
        };
    }
    // Round upwards so fractional Retry-After values cannot allow an early read.
    let seconds = seconds.min(2147483647.0);
    let mut duration = seconds as i64;
    if (duration as f64) < seconds {
        duration += 1;
    }
    let until = (now + duration).max(previous);
    save_until(&key, until);
    PULLS_RETRIES.with(|r| {
        let mut list = r.borrow_mut();
        if let Some(e) = list.iter_mut().find(|e| e.key == key) {
            e.until = until;
        }
    });
}

/// A successful pull list read resets the backoff without shortening another read's cooldown.
pub fn pulls_note_success(repo: &str) {
    let key = pulls_retry_key(repo);
    PULLS_RETRIES.with(|r| {
        let mut list = r.borrow_mut();
        if let Some(i) = pulls_retry_live(&mut list, &key) {
            list[i].failures = 0;
        }
    });
}

/// When a pull list was synced: the server's `syncedAt`, else for a saved answer when it was received, else `now`.
pub fn pulls_sync_time(result: &Json, saved: bool, now: i64) -> i64 {
    if let Some(synced) = result.get("syncedAt").str().and_then(board_date_parse) {
        return synced;
    }
    if saved {
        return result.get("_receivedAt").num().map_or(0, |r| r as i64);
    }
    now
}

// MARK: - Rows

/// "Waiting · opus": a session's status, capitalized, and its model when it has one.
pub fn session_subtitle(session: &Session) -> String {
    let status = strutil::capitalized(session.status());
    match session.model() {
        Some(model) => format!("{status} \u{B7} {model}"),
        None => status,
    }
}

/// A sidebar conversation row: its status dot, title and subtitle, in a box that is clickable as a whole. `trailing`
/// keeps room at the right for the caller's own controls. Returns the box.
pub fn doc_session_row(
    doc: &mut Doc,
    x: i32,
    w: i32,
    session: &Session,
    action: i32,
    arg: isize,
    selected: bool,
    background: Color,
    trailing: i32,
) -> usize {
    let t = theme();
    let fill = if selected { t.raise } else { background };
    let px = crate::theme::px;
    let bx = doc.box_begin(x, w, px(7), fill, fill, px(8));
    let left = x + px(8);
    let inner = w - px(16) - trailing;
    let top = doc.y;
    let lh = px(23);
    let dot = RECT { left, top, right: left + px(8), bottom: top + lh };
    let status = session.status().to_string();
    doc.add(
        &dot,
        Paint::Custom(Box::new(move |_doc, _item, cv, rc| {
            cv.draw_status_dot(rc.left + px(4), (rc.top + rc.bottom) / 2, &status);
        })),
    );
    let title = RECT { left: left + px(7) + px(7), top, right: left + inner, bottom: top + lh };
    doc.text_at(
        &title,
        session.display_title(),
        FontId::Subheadline,
        t.ink,
        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
    );
    doc.y = top + lh + px(2);
    doc.text(left, inner, &session_subtitle(session), FontId::Caption, t.muted, DT_SINGLELINE | DT_END_ELLIPSIS);
    doc.box_end(bx, px(7));
    doc.box_action(bx, action, arg);
    bx
}

/// A label's GitHub colour, else the secondary text colour.
pub fn label_color(label: &PullLabel) -> Color {
    pull_label_rgb(label).map_or(theme().secondary, |[r, g, b]| rgb(r as u8, g as u8, b as u8))
}

/// The Segoe Fluent Icons glyph and colour of a review verdict; `'\0'` (in the secondary colour) for none.
pub fn review_glyph(status: ReviewStatus) -> (char, Color) {
    let t = theme();
    match status {
        ReviewStatus::Approved => ('\u{E73E}', t.success),
        ReviewStatus::ChangesRequested => ('\u{E711}', t.danger),
        ReviewStatus::Feedback => ('\u{E8BD}', t.warning),
        ReviewStatus::Requested => ('\u{E823}', t.secondary),
        ReviewStatus::None => ('\0', t.secondary),
    }
}

/// The labels as GitHub's chips, wrapping within `w`; nothing for none.
pub fn doc_label_chips(doc: &mut Doc, x: i32, w: i32, labels: &[PullLabel], background: Color) {
    if labels.is_empty() {
        return;
    }
    let specs: Vec<BadgeSpec> = labels
        .iter()
        .map(|l| BadgeSpec { glyph: '\0', text: l.name.clone(), color: label_color(l), chip: true })
        .collect();
    doc.badges(x, w, &specs, background);
}

/// "@ana, @bo +2": at most `limit` logins, then how many more.
pub fn people(logins: &[String], limit: usize) -> String {
    let mut s = String::new();
    for (i, login) in logins.iter().take(limit).enumerate() {
        if i > 0 {
            s.push_str(", ");
        }
        s.push('@');
        s.push_str(login);
    }
    if logins.len() > limit {
        s.push_str(&format!(" +{}", logins.len() - limit));
    }
    s
}

struct Linked {
    reference: String,
    title: String,
    state: Option<(&'static str, Color)>,
    status: Option<String>,
}

fn paint_linked(d: &Linked, item: &Item, cv: &mut crate::canvas::Canvas, rc: &RECT) {
    let t = theme();
    let px = crate::theme::px;
    let mut x = rc.left;
    let mut g = RECT { left: x, top: rc.top, right: x + px(12), bottom: rc.bottom };
    cv.draw_text("\u{21B3}", &mut g, FontId::Caption, t.tertiary, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
    x += px(16);
    let rw = text_width(&d.reference, FontId::MonoCaption2);
    let mut r = RECT { left: x, top: rc.top, right: x + rw, bottom: rc.bottom };
    cv.draw_text(&d.reference, &mut r, FontId::MonoCaption2, t.muted, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
    x += rw + px(5);
    let sw = d.state.map_or(0, |(s, _)| text_width(s, FontId::Caption2) + px(6));
    let (cw, ch) = match &d.status {
        Some(status) => {
            let (w, h) = draw_chip(None, 0, 0, status, t.secondary, t.raise);
            (w + px(6), h)
        }
        None => (0, 0),
    };
    let mut tr = RECT { left: x, top: rc.top, right: rc.right - sw - cw, bottom: rc.bottom };
    let ink = if item.action != 0 { t.ink } else { t.muted };
    cv.draw_text(&d.title, &mut tr, FontId::Caption, ink, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
    let tw = text_width(&d.title, FontId::Caption);
    let room = rc.right - sw - cw - x;
    let mut sx = x + tw.min(room) + px(6);
    if let Some((state, color)) = d.state {
        let mut s = RECT { left: sx, top: rc.top, right: sx + sw, bottom: rc.bottom };
        cv.draw_text(state, &mut s, FontId::Caption2, color, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
        sx += sw;
    }
    if let Some(status) = &d.status {
        draw_chip(Some(cv), sx, rc.top + (rc.bottom - rc.top - ch) / 2, status, t.secondary, t.raise);
    }
}

fn linked_row(doc: &mut Doc, x: i32, w: i32, link: &BoardLink, repo: &str, show_state: bool, status: Option<&str>, action: i32, arg: isize) {
    let t = theme();
    let state = if !show_state {
        None
    } else if link.draft {
        Some(("draft", t.warning))
    } else if board_link_not_planned(link) {
        Some(("not planned", t.warning))
    } else {
        match link.state.as_deref() {
            Some("open") => Some(("open", t.success)),
            Some("merged") => Some(("merged", t.accent)),
            Some("closed") => Some(("closed", t.secondary)),
            _ => None,
        }
    };
    let d = Linked {
        reference: board_link_reference(link, repo),
        title: link.title.clone(),
        state,
        status: status.filter(|s| !s.is_empty()).map(str::to_string),
    };
    let i = doc.custom(x, w, crate::theme::px(20), Box::new(move |_doc, item, cv, rc| paint_linked(&d, item, cv, rc)), action, arg);
    if let Some(item) = doc.item_mut(i) {
        item.color = t.ink;
    }
}

/// "↳ #12 Title open": a linked issue or pull request, with its state.
pub fn doc_linked_row(doc: &mut Doc, x: i32, w: i32, link: &BoardLink, repo: &str, action: i32, arg: isize) {
    linked_row(doc, x, w, link, repo, true, None, action, arg);
}

/// The same row with a project Status chip in place of its state.
pub fn doc_linked_row_status(doc: &mut Doc, x: i32, w: i32, link: &BoardLink, repo: &str, status: Option<&str>, action: i32, arg: isize) {
    linked_row(doc, x, w, link, repo, false, status, action, arg);
}

/// One 12px muted line of facts, the last one pushed to the right edge.
#[derive(Default)]
struct Meta {
    parts: Vec<(String, Color, bool)>,
    right: Option<String>,
    separator: Option<&'static str>,
}

impl Meta {
    fn add(&mut self, text: &str, color: Color, mono: bool) {
        self.parts.push((text.to_string(), color, mono));
    }
}

fn paint_meta(d: &Meta, cv: &mut crate::canvas::Canvas, rc: &RECT) {
    let t = theme();
    let px = crate::theme::px;
    let mut x = rc.left;
    let mut right = rc.right;
    if let Some(r) = &d.right {
        let rw = text_width(r, FontId::Caption);
        let mut rr = RECT { left: right - rw, top: rc.top, right, bottom: rc.bottom };
        cv.draw_text(r, &mut rr, FontId::Caption, t.muted, DT_RIGHT | DT_VCENTER | DT_SINGLELINE);
        right -= rw + px(8);
    }
    let separator = d.separator.unwrap_or("\u{B7}");
    let separator_w = text_width(separator, FontId::Caption);
    for (i, (text, color, mono)) in d.parts.iter().enumerate() {
        if x >= right {
            break;
        }
        if i > 0 {
            if x + px(6) * 2 + separator_w >= right {
                break;
            }
            let mut dr = RECT { left: x + px(6), top: rc.top, right: x + px(6) + separator_w, bottom: rc.bottom };
            let sc = if d.separator.is_some() { t.muted } else { t.line };
            cv.draw_text(separator, &mut dr, FontId::Caption, sc, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
            x += px(6) * 2 + separator_w;
        }
        let f = if *mono { FontId::MonoCaption2 } else { FontId::Caption };
        let w = text_width(text, f).min(right - x);
        let mut pr = RECT { left: x, top: rc.top, right: x + w, bottom: rc.bottom };
        cv.draw_text(text, &mut pr, f, *color, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
        x += w;
    }
}

fn doc_meta(doc: &mut Doc, x: i32, w: i32, d: Meta) {
    doc.custom(x, w, crate::theme::px(20), Box::new(move |_doc, _item, cv, rc| paint_meta(&d, cv, rc)), 0, 0);
}

/// A board pull request: its title, a line of facts (number, draft, conflicts, checks, review, stack, people, age),
/// its labels, the issues it closes (each with its project Status from `issue_status`, parallel to `pull.issues`),
/// and its errand buttons. `running` keeps the accent border of a pull request being worked on.
pub fn doc_pull_row(
    doc: &mut Doc,
    x: i32,
    w: i32,
    pull: &PullSummary,
    stack: Option<&StackPosition>,
    repo: &str,
    issue_status: Option<&[Option<&str>]>,
    action: i32,
    arg: isize,
    buttons: &[ButtonSpec],
    running: bool,
) {
    let t = theme();
    let px = crate::theme::px;
    let bx = doc.box_begin(x, w, px(10), t.raise, if running { t.accent_dim } else { t.line }, px(12));
    let ix = x + px(12);
    let iw = w - px(24);
    doc.text(ix, iw, &pull.title, FontId::BodySemibold, t.ink, DT_SINGLELINE | DT_END_ELLIPSIS);
    doc.space(px(4));
    let mut d = Meta { separator: Some("|"), ..Default::default() };
    d.add(&format!("#{}", pull.number), t.muted, false);
    if pull.draft {
        d.add("draft", t.muted, false);
    }
    if pull_has_conflicts(pull) {
        d.add("\u{26A0} conflicts", t.danger, false);
    }
    match pull.checks.as_deref() {
        Some("success") => d.add("\u{2713} checks", t.ok, false),
        Some("failure" | "error") => d.add("\u{2717} checks", t.danger, false),
        Some(_) => d.add("\u{2026} checks", t.warn, false),
        None => {}
    }
    let review = review_status_of_reviewers(pull.review_decision.as_deref(), &pull.reviewers);
    if review != ReviewStatus::None {
        d.add(review_status_text(review), review_glyph(review).1, false);
    }
    if let Some(stack) = stack {
        d.add(&format!("stack {}", stack_position_label(stack, 0)), t.accent, false);
    }
    if pull.assignees.is_empty() {
        d.add("unassigned", t.tertiary, false);
    } else {
        d.add(&format!("assignee {}", people(&pull.assignees, 2)), t.muted, false);
    }
    if let Some(author) = &pull.author {
        d.add(&format!("author @{author}"), t.muted, false);
    }
    let reviewers: Vec<String> = pull.reviewers.iter().filter(|r| !r.user.is_empty()).map(|r| format!("@{}", r.user)).collect();
    if !reviewers.is_empty() {
        d.add(&format!("reviewers {}", reviewers.join(", ")), t.muted, false);
    }
    d.right = pull.updated_at.map(format_relative);
    doc_meta(doc, ix, iw, d);
    if !pull.labels.is_empty() {
        doc.space(px(6));
        doc_label_chips(doc, ix, iw, &pull.labels, t.raise);
    }
    for (i, issue) in pull.issues.iter().enumerate() {
        doc.space(px(4));
        let status = issue_status.and_then(|s| s.get(i).copied().flatten());
        doc_linked_row_status(doc, ix, iw, issue, repo, status, 0, 0);
    }
    if !buttons.is_empty() {
        doc.space(px(8));
        doc.button_row(ix, iw, buttons);
    }
    doc.box_end(bx, px(10));
    doc.box_action(bx, action, arg);
}

/// An epic's sub-issues done, as a bar and "1/4 done".
pub fn doc_epic_progress(doc: &mut Doc, x: i32, w: i32, issue: &IssueSummary) {
    let (done, total) = (issue.sub_issues_done, issue.sub_issues);
    let px = crate::theme::px;
    let paint = move |_doc: &Doc, _item: &Item, cv: &mut crate::canvas::Canvas, rc: &RECT| {
        let t = theme();
        let bar_w = px(70);
        let h = px(6);
        let mid = rc.top + (rc.bottom - rc.top) / 2;
        let track = RECT { left: rc.left, top: mid - h / 2, right: rc.left + bar_w, bottom: mid + h / 2 };
        let dim = blend(t.accent, t.elevated, 0.15);
        cv.fill_round_rect(&track, h / 2, dim, dim);
        let whole = if total > 0 { total } else { 1 };
        let fill = RECT { right: track.left + bar_w * done.min(whole) / whole, ..track };
        if fill.right > fill.left {
            cv.fill_round_rect(&fill, h / 2, t.accent, t.accent);
        }
        let mut tr = RECT { left: rc.left + bar_w + px(8), ..*rc };
        cv.draw_text(&format!("{done}/{total} done"), &mut tr, FontId::Caption2, t.secondary, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
    };
    doc.custom(x, w, font_height(FontId::Caption2) + px(4), Box::new(paint), 0, 0);
}

/// A board issue: its title (◎ for an epic), a line of facts, the epic's progress, its labels, the epic it is part of
/// unless `nested` under it, and the pull requests that close it. With `fold_action`, a chevron before the title
/// carries `fold_action` and the issue number, showing or hiding the sub-issues (`folded`).
pub fn doc_issue_row_foldable(
    doc: &mut Doc,
    x: i32,
    w: i32,
    issue: &IssueSummary,
    repo: &str,
    nested: bool,
    action: i32,
    arg: isize,
    fold_action: i32,
    folded: bool,
) {
    let t = theme();
    let px = crate::theme::px;
    let bx = doc.box_begin(x, w, px(10), t.raise, t.line, px(12));
    let ix = x + px(12);
    let iw = w - px(24);
    let (mut title_x, mut title_w, mut title_bottom) = (ix, iw, doc.y);
    if fold_action != 0 {
        let top = doc.y;
        let paint = move |doc: &Doc, item: &Item, cv: &mut crate::canvas::Canvas, rc: &RECT| {
            let t = theme();
            let ink = if doc.item_hovered(item) { t.ink } else { t.muted };
            cv.draw_glyph(if folded { '\u{E76C}' } else { '\u{E70D}' }, rc, FontId::IconSmall, ink);
        };
        let at = doc.custom(ix, px(24), px(24), Box::new(paint), fold_action, issue.number as isize);
        if let Some(it) = doc.item_mut(at) {
            it.tip = Some(if folded { "Show sub-issues" } else { "Hide sub-issues" }.to_string());
            title_x = it.rc.right + px(6);
            title_w = ix + iw - title_x;
            title_bottom = it.rc.bottom;
        }
        doc.y = top;
    }
    let title = format!("{}{}", if issue_is_epic(issue) { "\u{25CE} " } else { "" }, issue.title);
    doc.text(title_x, title_w, &title, FontId::BodySemibold, t.ink, DT_SINGLELINE | DT_END_ELLIPSIS);
    doc.y = doc.y.max(title_bottom);
    doc.space(px(4));
    let mut d = Meta::default();
    d.add(&format!("#{}", issue.number), t.muted, false);
    if let Some(author) = &issue.author {
        d.add(&format!("@{author}"), t.muted, false);
    }
    if issue.assignees.is_empty() {
        d.add("unassigned", t.tertiary, false);
    } else {
        d.add(&people(&issue.assignees, 2), t.muted, false);
    }
    if issue.comments > 0 {
        d.add(&format!("{} comment{}", issue.comments, if issue.comments == 1 { "" } else { "s" }), t.muted, false);
    }
    if let Some(milestone) = &issue.milestone {
        d.add(milestone, t.muted, false);
    }
    if !issue.pulls.is_empty() {
        d.add(if issue.pulls.len() == 1 { "1 pull request" } else { "pull requests" }, t.ok, false);
    }
    d.right = issue.updated_at.map(format_relative);
    doc_meta(doc, ix, iw, d);
    if issue_is_epic(issue) {
        doc.space(px(4));
        doc_epic_progress(doc, ix, iw, issue);
    }
    if !issue.labels.is_empty() {
        doc.space(px(6));
        doc_label_chips(doc, ix, iw, &issue.labels, t.raise);
    }
    if !nested && let Some(parent) = &issue.parent {
        let text = format!("Part of {} {}", board_link_reference(parent, repo), parent.title);
        doc.space(px(4));
        doc.text(ix, iw, &text, FontId::Caption, t.muted, DT_SINGLELINE | DT_END_ELLIPSIS);
    }
    for pull in &issue.pulls {
        doc.space(px(4));
        doc_linked_row(doc, ix, iw, pull, repo, 0, 0);
    }
    doc.box_end(bx, px(10));
    doc.box_action(bx, action, arg);
}

/// [`doc_issue_row_foldable`] without the fold chevron.
pub fn doc_issue_row(doc: &mut Doc, x: i32, w: i32, issue: &IssueSummary, repo: &str, nested: bool, action: i32, arg: isize) {
    doc_issue_row_foldable(doc, x, w, issue, repo, nested, action, arg, 0, false);
}

// MARK: - Tabs

fn tabnav_width(title: &str, count: Option<&str>) -> i32 {
    let px = crate::theme::px;
    let mut w = px(12) + px(16) + px(8) + text_width(title, FontId::FootnoteSemibold) + px(12);
    if let Some(count) = count {
        w += px(6) + text_width(count, FontId::Caption) + px(12);
    }
    w
}

/// GitHub's `tabnav` tab, as the pull request page and the project settings lay their tabs out: laid at (`*x`, `*y`)
/// and `h` tall, wrapping to `left` on a new line when it would pass `right` (the first on a line never wraps);
/// advances `*x`. The active tab is underlined in the accent and is not clickable.
pub fn doc_tab(
    doc: &mut Doc,
    x: &mut i32,
    y: &mut i32,
    left: i32,
    right: i32,
    h: i32,
    glyph: char,
    title: &str,
    count: Option<&str>,
    active: bool,
    action: i32,
    arg: isize,
) {
    let w = tabnav_width(title, count);
    if *x > left && *x + w > right {
        *x = left;
        *y += h;
    }
    doc.y = *y;
    let (owned_title, owned_count) = (title.to_string(), count.map(str::to_string));
    let paint = move |doc: &Doc, item: &Item, cv: &mut crate::canvas::Canvas, rc: &RECT| {
        let t = theme();
        let px = crate::theme::px;
        let hovered = doc.item_hovered(item);
        let ink = if active || hovered { t.ink } else { t.muted };
        if hovered && !active {
            let hr = RECT { left: rc.left + px(2), top: rc.top + px(5), right: rc.right - px(2), bottom: rc.bottom - px(7) };
            cv.fill_round_rect(&hr, px(6), t.raise, t.raise);
        }
        let mut x = rc.left + px(12);
        let g = RECT { left: x, top: rc.top, right: x + px(16), bottom: rc.bottom - px(2) };
        cv.draw_glyph(glyph, &g, FontId::IconSmall, if active { t.ink } else { t.muted });
        x += px(16) + px(8);
        let f = if active { FontId::FootnoteSemibold } else { FontId::Footnote };
        let lw = text_width(&owned_title, f);
        let mut tr = RECT { left: x, top: rc.top, right: x + lw + px(2), bottom: rc.bottom - px(2) };
        cv.draw_text(&owned_title, &mut tr, f, ink, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
        x += lw + px(6);
        if let Some(count) = &owned_count {
            // `.Counter`: the number in a small rounded bubble.
            let cw = text_width(count, FontId::Caption) + px(12);
            let ch = font_height(FontId::Caption) + px(4);
            let cy = rc.top + (rc.bottom - px(2) - rc.top - ch) / 2;
            let mut b = RECT { left: x, top: cy, right: x + cw, bottom: cy + ch };
            cv.fill_round_rect(&b, ch / 2, t.line, t.line);
            cv.draw_text(count, &mut b, FontId::Caption, t.ink, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        }
        if active {
            let u = RECT { left: rc.left + px(4), top: rc.bottom - px(2), right: rc.right - px(4), bottom: rc.bottom };
            cv.fill_round_rect(&u, px(1), t.accent, t.accent);
        }
    };
    let i = doc.custom(*x, w, h, Box::new(paint), if active { 0 } else { action }, arg);
    if let Some(item) = doc.item_mut(i) {
        item.hover_fill = false;
        item.tip = Some(title.to_string());
    }
    *x += w;
}
