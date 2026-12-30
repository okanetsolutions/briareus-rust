//! Port of app/common.c: shared screen helpers (screens.h "Shared helpers"): the backoff Poller, the shared pull-list
//! cooldowns, `session_subtitle`, and the doc rows screens share (session rows, label chips, linked/pull/issue rows,
//! epic progress, tabnav tabs) and `form_shortcut_character`.
//!
//! The doc rows are free functions over `&mut Doc`; what a custom painter draws is captured in its closure (the C kept
//! it in `item->data`). C's `set_string` is plain assignment in Rust.

use crate::canvas::{font_height, text_width};
use crate::doc::{BadgeSpec, ButtonSpec, ButtonStyle, Doc, Item, Paint};
use crate::pane::{Pane, WeakPane};
use crate::store;
use crate::theme::{
    Color, DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_RIGHT, DT_SINGLELINE, DT_VCENTER, FontId, PillStyle, StatusKind, blend,
    draw_chip, format_relative, pill_button_width, rgb, row_tint, status_badge_width, theme,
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

/// Window timer ids for pollers and feeds, above the screens' own ids and the pane's (0x7F01).
static NEXT_WINDOW_TIMER: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0x1_0000);

pub(crate) fn next_timer_id() -> usize {
    NEXT_WINDOW_TIMER.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

impl Poller {
    fn hwnd(&self) -> Option<windows::Win32::Foundation::HWND> {
        self.pane.as_ref().and_then(WeakPane::upgrade).map(|p| p.hwnd())
    }
    /// Starts polling every `base_ms`; while online the first read comes at once (C `poller_start`).
    pub fn start(&mut self, pane: &Pane, timer_id: usize, base_ms: i32) {
        if self.window_timer == 0 {
            self.window_timer = next_timer_id();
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
        let delay = if store::offline() { store::poll_delay_ms(base_ms, self.failures, self.retry_after) as u32 } else { 1 };
        unsafe { SetTimer(Some(pane.hwnd()), self.window_timer, delay, None) };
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

/// How wide [`paint_meta`] draws the facts, without the right-hand one.
fn meta_width(d: &Meta) -> i32 {
    let px = crate::theme::px;
    let separator_w = text_width(d.separator.unwrap_or("\u{B7}"), FontId::Caption);
    d.parts
        .iter()
        .enumerate()
        .map(|(i, (text, _, mono))| {
            let f = if *mono { FontId::MonoCaption2 } else { FontId::Caption };
            text_width(text, f) + if i > 0 { px(6) * 2 + separator_w } else { 0 }
        })
        .sum()
}

// MARK: - Cards and rows

/// How far a card's rows sit inside its edges, so a highlighted row's 8px corners stay within the card's 10px ones.
pub const CARD_ROW_INSET: i32 = 6;

/// A list card opened at the cursor ([`Canvas::card`]: the raise colour, a hairline border, 10px corners) with a 56px
/// header: `title` in 17px semibold ("Pull requests (5)") and a hairline under it. Returns the card's index and the
/// header's free rectangle right of the title, for the caller's own controls. Lay the rows within [`card_rows`],
/// separated by [`doc_row_separator`], and close the card with [`doc_card_end`].
///
/// [`Canvas::card`]: crate::canvas::Canvas::card
pub fn doc_card_begin(doc: &mut Doc, x: i32, w: i32, title: &str) -> (usize, RECT) {
    let px = crate::theme::px;
    let top = doc.y;
    let card = doc.custom(x, w, 0, Box::new(|_doc, _item, cv, rc| cv.card(rc)), 0, 0);
    let h = px(56);
    let tr = RECT { left: x + px(20), top, right: x + w - px(20), bottom: top + h };
    doc.text_at(&tr, title, FontId::Title3, theme().ink, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
    let free = RECT { left: (tr.left + text_width(title, FontId::Title3) + px(16)).min(tr.right), ..tr };
    doc.y = top + h;
    doc.rule(x + 1, w - 2);
    doc.space(px(CARD_ROW_INSET));
    (card, free)
}

/// The left edge and width of a card's rows, given the card's.
pub fn card_rows(x: i32, w: i32) -> (i32, i32) {
    let inset = crate::theme::px(CARD_ROW_INSET);
    (x + inset, w - inset * 2)
}

/// Closes a card [`doc_card_begin`] opened, below its last row.
pub fn doc_card_end(doc: &mut Doc, card: usize) {
    doc.space(crate::theme::px(CARD_ROW_INSET));
    let bottom = doc.y;
    if let Some(it) = doc.item_mut(card) {
        it.rc.bottom = bottom;
    }
}

/// The 1px hairline between two rows of a card ([`Canvas::list_row_separator`]), 12px in from the rows' edges.
///
/// [`Canvas::list_row_separator`]: crate::canvas::Canvas::list_row_separator
pub fn doc_row_separator(doc: &mut Doc, x: i32, w: i32) {
    let px = crate::theme::px;
    doc.custom(x, w, 1, Box::new(move |_doc, _item, cv, rc| cv.list_row_separator(rc.left + px(12), rc.right - px(12), rc.top)), 0, 0);
}

/// Whether the row at `row` (content coordinates) is hot: the pointer is on it or on one of its controls.
pub fn row_hot(doc: &Doc, row: &RECT) -> bool {
    doc.hover.and_then(|h| doc.items.get(h)).is_some_and(|h| {
        h.rc.left >= row.left && h.rc.right <= row.right && h.rc.top >= row.top && h.rc.bottom <= row.bottom
    })
}

/// Opens a card row at the cursor: an item under the row's content that fills it with [`row_tint`] while it is hot
/// ([`row_hot`]), and outlines it in `border` when that is not the card's raise (a pull request being worked on).
/// Close it with [`doc_row_end`].
fn doc_row_begin(doc: &mut Doc, x: i32, w: i32, border: Color) -> usize {
    let t = theme();
    let paint = |doc: &Doc, item: &Item, cv: &mut crate::canvas::Canvas, rc: &RECT| {
        let radius = crate::theme::px(8);
        let outlined = item.border != item.fill;
        // The outline is softened toward the card so a few rows under way do not shout over the hovered one.
        let border = blend(item.border, item.fill, 0.6);
        if row_hot(doc, &item.rc) {
            let tint = row_tint();
            cv.fill_round_rect(rc, radius, tint, if outlined { border } else { tint });
        } else if outlined {
            cv.fill_round_rect(rc, radius, item.fill, border);
        }
    };
    let row = doc.custom(x, w, 0, Box::new(paint), 0, 0);
    if let Some(it) = doc.item_mut(row) {
        it.fill = t.raise;
        it.border = border;
        it.radius = crate::theme::px(8);
    }
    row
}

/// Closes a row [`doc_row_begin`] opened at the cursor and makes it open `action` with `arg` as a whole.
fn doc_row_end(doc: &mut Doc, row: usize, action: i32, arg: isize) {
    let bottom = doc.y;
    if let Some(it) = doc.item_mut(row) {
        it.rc.bottom = bottom;
        it.action = action;
        it.arg = arg;
        it.hand = action != 0;
    }
}

/// How wide [`doc_title_labels`] draws `labels`, gaps included; 0 for none.
fn labels_width(labels: &[PullLabel]) -> i32 {
    let px = crate::theme::px;
    labels.iter().map(|l| draw_chip(None, 0, 0, &l.name, 0, 0).0 + px(6)).sum::<i32>()
}

/// A row's labels as small rounded pills in their GitHub colours, left to right in `rc` and centred on its height,
/// as many as fit.
fn doc_title_labels(doc: &mut Doc, rc: &RECT, labels: &[PullLabel]) {
    if labels.is_empty() || rc.right <= rc.left {
        return;
    }
    let chips: Vec<(String, Color)> = labels.iter().map(|l| (l.name.clone(), label_color(l))).collect();
    let paint = move |_doc: &Doc, _item: &Item, cv: &mut crate::canvas::Canvas, rc: &RECT| {
        let px = crate::theme::px;
        let mut x = rc.left;
        for (name, color) in &chips {
            let (w, h) = draw_chip(None, 0, 0, name, *color, 0);
            if x + w > rc.right {
                break;
            }
            draw_chip(Some(cv), x, rc.top + (rc.bottom - rc.top - h) / 2, name, *color, blend(*color, theme().raise, 0.12));
            x += w + px(6);
        }
    };
    doc.add(rc, Paint::Custom(Box::new(paint)));
}

/// A row's first line: "#482" and the title in semibold ink (each its own text item, so the title reads alone),
/// then the labels as pills in what is left of `w`. `title` is drawn from `title_x` when the number is `None`.
fn doc_row_title(doc: &mut Doc, x: i32, w: i32, number: Option<&str>, title: &str, labels: &[PullLabel], h: i32) {
    let px = crate::theme::px;
    let t = theme();
    let flags = DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS;
    let top = doc.y;
    let mut left = x;
    if let Some(number) = number {
        let nw = text_width(number, FontId::BodySemibold) + px(6);
        doc.text_at(&RECT { left, top, right: left + nw, bottom: top + h }, number, FontId::BodySemibold, t.ink, flags);
        left += nw;
    }
    let room = x + w - left;
    let labels_w = labels_width(labels);
    let wanted = text_width(title, FontId::BodySemibold) + 2;
    let title_w = if labels_w > 0 { wanted.min((room - labels_w - px(8)).max(room / 2)) } else { wanted.min(room) }.max(0);
    doc.text_at(&RECT { left, top, right: left + title_w, bottom: top + h }, title, FontId::BodySemibold, t.ink, flags);
    let chips = RECT { left: left + title_w + px(8), top, right: x + w, bottom: top + h };
    doc_title_labels(doc, &chips, labels);
    doc.y = top + h;
}

/// The review pill's labels: to start one, while the start is sent, while one runs, while its feedback is implemented, and
/// while the run that implements it waits for its user's answer.
pub const REVIEW_PILL_LABELS: [&str; 5] =
    ["Code review", "Starting\u{2026}", "Reviewing\u{2026}", "Implementing\u{2026}", "Needs answer"];

/// What a pull request's row offers besides opening it.
#[derive(Clone, Debug, Default)]
pub struct PullRowControls {
    /// The review pill, always shown before the "…": one of [`REVIEW_PILL_LABELS`], in the accent when its style is
    /// `Prominent`, bordered otherwise or when not `enabled`.
    pub review: Option<ButtonSpec>,
    /// The "…" button's action and arg: the row's other actions, in a menu.
    pub more: Option<(i32, isize)>,
    /// "1 run ›", small, after the line of facts.
    pub runs: Option<ButtonSpec>,
    /// What the row is busy with ("Starting Code review…", "Merging…"), in the accent before the facts.
    pub note: Option<String>,
}

/// The check status a pull request's row shows on its right: Draft for a draft, else its checks; `None` for none.
pub fn pull_status(pull: &PullSummary) -> Option<StatusKind> {
    if pull.draft {
        return Some(StatusKind::Draft);
    }
    match pull.checks.as_deref() {
        Some("success") => Some(StatusKind::Passed),
        Some("failure" | "error") => Some(StatusKind::Failing),
        Some(_) => Some(StatusKind::Running),
        None => None,
    }
}

/// The widest [`status_badge_width`], so the statuses of a card's rows line up in one column.
fn status_column() -> i32 {
    [StatusKind::Passed, StatusKind::Running, StatusKind::Failing, StatusKind::Draft]
        .into_iter()
        .map(|k| status_badge_width(k, true))
        .max()
        .unwrap_or(0)
}

/// A board pull request as a card row: the PR glyph; "#482 Title" in semibold with its labels as pills; a muted line
/// of facts (busy note, branch, author, age, conflicts, the checks of a draft, review, stack, assignees, reviewers)
/// and its runs; the issues it closes (each with its project Status from `issue_status`, parallel to `pull.issues`).
/// On the right, the check status ([`pull_status`]), the review pill, and "…". `running` keeps the
/// accent outline of a pull request being worked on. Clicking the row elsewhere fires `action` with `arg`.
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
    controls: &PullRowControls,
    running: bool,
) {
    let t = theme();
    let px = crate::theme::px;
    let row = doc_row_begin(doc, x, w, if running { t.accent_dim } else { t.raise });
    let top = doc.y;
    let pad = px(10);
    // The right side, from the edge in: "…", the pill, the status column. A narrow pane keeps the status's icon.
    let compact = w < px(720);
    let more_w = if controls.more.is_some() { px(32) } else { 0 };
    // As wide as its widest label, so the pills and statuses of a card's rows line up whatever each one says.
    let review_w = if controls.review.is_some() { REVIEW_PILL_LABELS.into_iter().map(pill_button_width).max().unwrap_or(0) } else { 0 };
    let status_w = if compact { px(16) } else { status_column() };
    let gap = px(12);
    let right_w = px(10) + more_w + if review_w > 0 { review_w + gap } else { 0 } + status_w + px(24);
    let tx = x + px(48);
    let tw = (x + w - right_w - tx).max(px(80));
    doc.y = top + pad;
    let block_top = doc.y;
    doc_row_title(doc, tx, tw, Some(&format!("#{}", pull.number)), &pull.title, &pull.labels, px(24));
    doc.space(px(2));
    // The facts, after what the row is busy with.
    let mut d = Meta { separator: Some("\u{B7}"), ..Default::default() };
    if let Some(note) = &controls.note {
        d.add(note, t.accent, false);
    }
    if !pull.branch.is_empty() {
        d.add(&pull.branch, t.muted, false);
    }
    if let Some(author) = &pull.author {
        d.add(&format!("by {author}"), t.muted, false);
    }
    if let Some(at) = pull.updated_at {
        d.add(&format_relative(at), t.muted, false);
    }
    if pull_has_conflicts(pull) {
        d.add("\u{26A0} conflicts", t.danger, false);
    }
    if pull.draft {
        // The status column says Draft; the checks are still told.
        match pull.checks.as_deref() {
            Some("success") => d.add("\u{2713} checks", t.ok, false),
            Some("failure" | "error") => d.add("\u{2717} checks", t.danger, false),
            Some(_) => d.add("\u{2026} checks", t.warn, false),
            None => {}
        }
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
    let reviewers: Vec<String> = pull.reviewers.iter().filter(|r| !r.user.is_empty()).map(|r| format!("@{}", r.user)).collect();
    if !reviewers.is_empty() {
        d.add(&format!("reviewers {}", reviewers.join(", ")), t.muted, false);
    }
    let meta_top = doc.y;
    let line2 = px(20);
    let mut meta_right = tx + tw;
    if let Some(runs) = &controls.runs {
        let lw = text_width(&runs.text, FontId::Caption) + px(2);
        let lx = (tx + meta_width(&d) + px(14)).min(tx + tw - lw).max(tx);
        meta_right = lx - px(8);
        doc.y = meta_top + (line2 - (font_height(FontId::Caption) + px(6))) / 2;
        doc.button(lx, 0, &runs.text, ButtonStyle::Plain, runs.action, runs.arg, runs.enabled);
    }
    doc.y = meta_top;
    doc_meta(doc, tx, (meta_right - tx).max(0), d);
    let block_bottom = doc.y;
    for (i, issue) in pull.issues.iter().enumerate() {
        doc.space(px(2));
        let status = issue_status.and_then(|s| s.get(i).copied().flatten());
        doc_linked_row_status(doc, tx, tw, issue, repo, status, 0, 0);
    }
    doc.space(pad);
    let bottom = doc.y;
    let cy = (block_top + block_bottom) / 2;
    let glyph = RECT { left: x + px(12), top: cy - px(12), right: x + px(36), bottom: cy + px(12) };
    doc.add(&glyph, Paint::Custom(Box::new(|_doc, _item, cv, rc| cv.pull_request_glyph(rc, theme().muted))));
    let mut right = x + w - px(10);
    if let Some((more_action, more_arg)) = controls.more {
        let r = RECT { left: right - more_w, top: cy - px(16), right, bottom: cy + px(16) };
        let paint = |doc: &Doc, item: &Item, cv: &mut crate::canvas::Canvas, rc: &RECT| cv.icon_button(rc, '\u{E712}', doc.item_hovered(item));
        let i = doc.add(&r, Paint::Custom(Box::new(paint)));
        if let Some(it) = doc.item_mut(i) {
            (it.action, it.arg, it.hand) = (more_action, more_arg, true);
            it.tip = Some("More actions".to_string());
        }
        right -= more_w + gap;
    }
    if let Some(review) = &controls.review {
        let r = RECT { left: right - review_w, top: cy - px(16), right, bottom: cy + px(16) };
        let (text, enabled) = (review.text.clone(), review.enabled);
        let style = if enabled && review.style == ButtonStyle::Prominent { PillStyle::Accent } else { PillStyle::Bordered };
        let paint = move |doc: &Doc, item: &Item, cv: &mut crate::canvas::Canvas, rc: &RECT| {
            cv.pill_button(rc, &text, style, enabled && doc.item_hovered(item));
        };
        let i = doc.add(&r, Paint::Custom(Box::new(paint)));
        if let Some(it) = doc.item_mut(i)
            && review.enabled
        {
            (it.action, it.arg, it.hand) = (review.action, review.arg, true);
        }
        right -= review_w + gap;
    }
    if let Some(kind) = pull_status(pull) {
        let r = RECT { left: right - status_w - px(12), top: cy - px(12), right: right - px(12), bottom: cy + px(12) };
        let i = doc.add(&r, Paint::Custom(Box::new(move |_doc, _item, cv, rc| cv.status_badge(rc, kind, !compact))));
        if let Some(it) = doc.item_mut(i) {
            it.tip = compact.then(|| kind.text().to_string());
        }
    }
    doc.y = bottom;
    doc_row_end(doc, row, action, arg);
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

/// A board issue as a card row: the issue glyph (or, with `fold_action`, a chevron that carries `fold_action` and the
/// issue number, showing or hiding the sub-issues as `folded` says); "#12 Title" in semibold (◎ before an epic's)
/// with its labels as pills; a muted line of facts; the epic's progress; the epic it is part of unless `nested` under
/// it; and the pull requests that close it. Clicking the row elsewhere fires `action` with `arg`.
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
    let row = doc_row_begin(doc, x, w, t.raise);
    let top = doc.y;
    let pad = px(10);
    let tx = x + px(48);
    let tw = (x + w - px(16) - tx).max(px(80));
    doc.y = top + pad;
    let block_top = doc.y;
    let title = format!("{}{}", if issue_is_epic(issue) { "\u{25CE} " } else { "" }, issue.title);
    doc_row_title(doc, tx, tw, Some(&format!("#{}", issue.number)), &title, &issue.labels, px(24));
    doc.space(px(2));
    let mut d = Meta { separator: Some("\u{B7}"), ..Default::default() };
    if let Some(author) = &issue.author {
        d.add(&format!("by {author}"), t.muted, false);
    }
    if let Some(at) = issue.updated_at {
        d.add(&format_relative(at), t.muted, false);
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
    doc_meta(doc, tx, tw, d);
    let block_bottom = doc.y;
    if issue_is_epic(issue) {
        doc.space(px(4));
        doc_epic_progress(doc, tx, tw, issue);
    }
    if !nested && let Some(parent) = &issue.parent {
        let text = format!("Part of {} {}", board_link_reference(parent, repo), parent.title);
        doc.space(px(2));
        doc.text(tx, tw, &text, FontId::Caption, t.muted, DT_SINGLELINE | DT_END_ELLIPSIS);
    }
    for pull in &issue.pulls {
        doc.space(px(2));
        doc_linked_row(doc, tx, tw, pull, repo, 0, 0);
    }
    doc.space(pad);
    let bottom = doc.y;
    let cy = (block_top + block_bottom) / 2;
    let slot = RECT { left: x + px(12), top: cy - px(12), right: x + px(36), bottom: cy + px(12) };
    if fold_action != 0 {
        let paint = move |doc: &Doc, item: &Item, cv: &mut crate::canvas::Canvas, rc: &RECT| {
            cv.icon_button(rc, if folded { '\u{E76C}' } else { '\u{E70D}' }, doc.item_hovered(item));
        };
        let at = doc.add(&slot, Paint::Custom(Box::new(paint)));
        if let Some(it) = doc.item_mut(at) {
            (it.action, it.arg, it.hand) = (fold_action, issue.number as isize, true);
            it.tip = Some(if folded { "Show sub-issues" } else { "Hide sub-issues" }.to_string());
        }
    } else {
        doc.add(&slot, Paint::Custom(Box::new(|_doc, _item, cv, rc| cv.issue_glyph(rc, theme().muted))));
    }
    doc.y = bottom;
    doc_row_end(doc, row, action, arg);
}

/// [`doc_issue_row_foldable`] without the fold chevron.
pub fn doc_issue_row(doc: &mut Doc, x: i32, w: i32, issue: &IssueSummary, repo: &str, nested: bool, action: i32, arg: isize) {
    doc_issue_row_foldable(doc, x, w, issue, repo, nested, action, arg, 0, false);
}

// MARK: - Tabs

pub(crate) fn tabnav_width(title: &str, count: Option<&str>) -> i32 {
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
