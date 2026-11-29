//! Port of core/sleep.c and sleep.h: the sleep wall that replaces an idle window with what the agents are doing. Idle
//! timing and wake gestures, safe repository paths from tool events, four panes of sessions, their file and command
//! replay, and the command ticker. The event backlog is [`crate::sleep_inbox`]; the connection's session registry is
//! [`crate::sleep_records`].
//!
//! The C's fixed arrays with counts are `Vec`s here, bounded by the same constants, and its `-1` slots are `None`.

use crate::json::Json;
use crate::models::{Session, board_date_parse};
use crate::repo::RepoFile;
use std::cmp::Ordering;

pub use crate::sleep_inbox::SleepInbox;
pub use crate::sleep_records::{SleepRecord, SleepRecords, SleepRefresh, SleepWatermark};

pub const SLEEP_PANES: usize = 4;
pub const SLEEP_TICKER: usize = 30;
pub const SLEEP_STEPS: usize = 40;
pub const SLEEP_TEXT: usize = 32768;
/// Worker-side bounded backlog, with no synchronization of its own. A dropped session is repaired by /sessions.
pub const SLEEP_BACKLOG: usize = 128;
/// Connection-scoped metadata and sequence watermarks.
pub const SLEEP_RECORDS: usize = 128;

pub const SLEEP_CHOICES: [i32; 7] = [0, 1, 2, 5, 10, 15, 30];

/// Invalid persisted values use the five minute default.
pub fn sleep_minutes(value: i32) -> i32 {
    if SLEEP_CHOICES.contains(&value) { value } else { 5 }
}

// MARK: - Idle

/// Monotonic milliseconds; input is filtered before native accelerator/character dispatch.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SleepIdle {
    pub input: u64,
    pub swallow: u64,
    pub asleep: bool,
    pub held: [u32; 9],
    pub blocked: [u32; 9],
}

fn any_held(keys: &[u32; 9]) -> bool {
    keys.iter().any(|&k| k != 0)
}

pub fn sleep_due(s: &mut SleepIdle, now: u64, minutes: i32, eligible: bool) -> bool {
    if !eligible {
        s.input = now;
        return false;
    }
    if s.asleep || minutes == 0 || any_held(&s.held) {
        return false;
    }
    s.asleep = now.wrapping_sub(s.input) >= sleep_minutes(minutes) as u64 * 60000;
    s.asleep
}

/// Whether the input is consumed: while asleep, in the moment after waking, and for the release of a key pressed then.
pub fn sleep_input(s: &mut SleepIdle, now: u64, input: u32, down: bool, up: bool) -> bool {
    let mut consume = s.asleep || now < s.swallow || any_held(&s.blocked);
    if input != 0 && input < 288 {
        let (word, mask) = ((input / 32) as usize, 1u32 << (input % 32));
        if down {
            s.held[word] |= mask;
            if consume {
                s.blocked[word] |= mask;
            }
        }
        if up {
            if s.blocked[word] & mask != 0 {
                consume = true;
            }
            s.held[word] &= !mask;
            s.blocked[word] &= !mask;
        }
    }
    if s.asleep {
        s.swallow = now + 600;
    }
    s.input = now;
    s.asleep = false;
    consume
}

/// Native windows can synthesize moves when a child appears under a parked cursor.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SleepPointer {
    pub x: i32,
    pub y: i32,
    pub known: bool,
}

pub fn sleep_pointer_reset(p: &mut SleepPointer, x: i32, y: i32) {
    *p = SleepPointer { x, y, known: true };
}

pub fn sleep_pointer_moved(p: &mut SleepPointer, x: i32, y: i32) -> bool {
    let moved = p.known && (p.x != x || p.y != y);
    sleep_pointer_reset(p, x, y);
    moved
}

// MARK: - Steps

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SleepKind {
    #[default]
    None,
    File,
    Command,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SleepStep {
    pub kind: SleepKind,
    pub writes: bool,
    pub text: Option<String>,
}

/// The first line of `text`, trimmed and at most `max` bytes (cut back to a character's start).
fn first(text: Option<&str>, max: usize) -> Option<String> {
    let text = text?.trim_start_matches(|c: char| c.is_ascii() && crate::strutil::is_space(c as u8));
    let mut n = text.find(['\r', '\n']).unwrap_or(text.len()).min(max);
    while !text.is_char_boundary(n) {
        n -= 1;
    }
    let line = text[..n].trim_end_matches(|c: char| c.is_ascii() && crate::strutil::is_space(c as u8));
    (!line.is_empty()).then(|| line.to_string())
}

/// An owned normalized repository-relative path, or `None` for unsafe or outside paths.
pub fn sleep_path(path: Option<&str>, repo: Option<&str>) -> Option<String> {
    let raw = path?;
    let p = first(Some(raw), 2048)?;
    // Reject truncation, Windows/URL paths, controls and traversal before any request.
    if raw.len() > 2048 || p.contains(['\\', ':', '"', '<', '>', '|', '?', '*']) || p.bytes().any(|c| c < 32) {
        return None;
    }
    let absolute = p.starts_with('/');
    let base = if absolute {
        let (owner, name) = repo?.split_once('/')?;
        Some(format!("{owner}__{name}"))
    } else {
        None
    };
    let mut out = String::new();
    let mut found = !absolute;
    for part in p.split('/') {
        if part == ".." {
            return None;
        }
        if let Some(base) = &base
            && let Some(suffix) = part.strip_prefix(base.as_str())
        {
            let slot = suffix.is_empty()
                || (suffix.len() > 2 && suffix.starts_with("__") && suffix[2..].bytes().all(|c| c.is_ascii_digit()));
            if slot {
                found = true;
                out.clear();
                continue;
            }
        }
        if found && !part.is_empty() && part != "." {
            if !out.is_empty() {
                out.push('/');
            }
            out.push_str(part);
        }
    }
    (found && !out.is_empty()).then_some(out)
}

fn write_tool(name: Option<&str>) -> bool {
    matches!(name, Some("Edit" | "Write" | "MultiEdit" | "NotebookEdit" | "edit" | "write" | "patch"))
}

/// Classifies supported tools before repository metadata/path normalization is available.
pub fn sleep_event_kind(event: &Json) -> SleepKind {
    match event.get("kind").str() {
        Some("cmd" | "git") => return SleepKind::Command,
        Some("tool") => {}
        _ => return SleepKind::None,
    }
    let name = event.get("name").str();
    if matches!(name, Some("Bash" | "Shell" | "bash" | "shell")) {
        return SleepKind::Command;
    }
    if write_tool(name) || matches!(name, Some("Read" | "read" | "view")) {
        return SleepKind::File;
    }
    SleepKind::None
}

pub fn sleep_step(event: &Json, repo: Option<&str>) -> SleepStep {
    let mut out = SleepStep::default();
    let summary = event.get("summary").str();
    let kind = sleep_event_kind(event);
    match kind {
        SleepKind::Command => {
            let text = if event.get("kind").str() == Some("tool") { summary } else { event.get("text").str() };
            out.text = first(text, 512);
        }
        SleepKind::File => {
            out.writes = write_tool(event.get("name").str());
            let path = summary.map(|s| s.split(',').next().unwrap_or(""));
            out.text = sleep_path(path, repo);
        }
        SleepKind::None => {}
    }
    if out.text.is_some() {
        out.kind = kind;
    }
    out
}

// MARK: - The wall

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SleepPane {
    /// The session shown; `None` for an empty pane.
    pub session: Option<Session>,
    pub path: Option<String>,
    pub pending: Option<String>,
    pub command: Option<String>,
    pub content: Option<String>,
    pub writes: bool,
    pub pending_writes: bool,
    pub replay: bool,
    pub loaded: bool,
    pub touched: u64,
    pub since: u64,
    pub revision: u64,
    pub identity: u64,
    pub typed: usize,
    pub cursor: i32,
    pub file_cursor: i32,
    pub command_cursor: i32,
    pub seeded: bool,
}

impl SleepPane {
    fn id(&self) -> Option<&str> {
        self.session.as_ref().and_then(|s| s.raw.get("id").str())
    }
    fn repo(&self) -> Option<&str> {
        self.session.as_ref().and_then(Session::repo)
    }
    fn branch(&self) -> Option<&str> {
        self.session.as_ref().and_then(|s| s.raw.get("branch").str())
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SleepCommand {
    pub project: String,
    pub text: String,
    pub replay: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SleepWall {
    pub panes: [SleepPane; SLEEP_PANES],
    /// At most SLEEP_TICKER, oldest first.
    pub ticker: Vec<SleepCommand>,
    pub serial: u64,
    pub last_live: u64,
}

/// Empties the wall, keeping its serial so revisions never repeat (`sleep_wall_free`).
pub fn sleep_wall_clear(w: &mut SleepWall) {
    let serial = w.serial;
    *w = SleepWall { serial, ..SleepWall::default() };
}

pub fn sleep_remove(w: &mut SleepWall, id: &str) {
    if let Some(p) = w.panes.iter_mut().find(|p| p.id() == Some(id)) {
        *p = SleepPane::default();
    }
}

fn drop_replay(w: &mut SleepWall) {
    for p in w.panes.iter_mut().filter(|p| p.replay) {
        *p = SleepPane::default();
    }
}

fn nonempty(z: Option<&str>) -> bool {
    z.is_some_and(|z| !z.is_empty())
}

/// Keeps existing assignments; a fifth session replaces the least recently touched pane.
pub fn sleep_assign(w: &mut SleepWall, s: &Session, now: u64, replay: bool) -> Option<usize> {
    let id = s.raw.get("id").str();
    if !nonempty(id) || !nonempty(s.repo()) {
        return None;
    }
    if !replay {
        drop_replay(w);
    }
    let mut slot = 0;
    for i in 0..SLEEP_PANES {
        if w.panes[i].id() == id {
            let p = &w.panes[i];
            let changed = s.repo() != p.repo() || s.raw.get("branch").str() != p.branch();
            if changed || p.replay != replay {
                w.serial += 1;
                w.panes[i] = SleepPane { revision: w.serial, identity: w.serial, touched: now, replay, ..SleepPane::default() };
            }
            w.panes[i].session = Some(s.clone());
            return Some(i);
        }
        // An empty pane, or one touched before the occupied pane chosen so far.
        let older = w.panes[slot].session.is_some() && w.panes[i].touched < w.panes[slot].touched;
        if w.panes[i].session.is_none() || older {
            slot = i;
        }
    }
    w.serial += 1;
    w.panes[slot] =
        SleepPane { session: Some(s.clone()), revision: w.serial, identity: w.serial, touched: now, replay, ..SleepPane::default() };
    Some(slot)
}

pub fn sleep_replay_due(w: &SleepWall, now: u64) -> bool {
    w.last_live == 0 || now.wrapping_sub(w.last_live) >= 60000
}

fn take_file(w: &mut SleepWall, index: usize, path: String, writes: bool, now: u64) {
    w.serial += 1;
    let p = &mut w.panes[index];
    p.path = Some(path);
    p.pending = None;
    p.content = None;
    p.loaded = false;
    p.typed = 0;
    p.writes = writes;
    p.since = now;
    p.revision = w.serial;
}

fn can_switch(p: &SleepPane, writes: bool, now: u64) -> bool {
    p.path.is_none()
        || (p.loaded && p.typed >= p.content.as_ref().map_or(0, String::len))
        || now.wrapping_sub(p.since) >= 6000
        || (writes && !p.writes)
}

pub fn sleep_apply(w: &mut SleepWall, index: usize, step: &SleepStep, now: u64, replay: bool) {
    if index >= SLEEP_PANES || step.kind == SleepKind::None {
        return;
    }
    let p = &w.panes[index];
    if p.session.is_none() || p.replay != replay {
        return;
    }
    if !replay {
        w.last_live = now;
    }
    w.panes[index].touched = now;
    let text = step.text.clone().unwrap_or_default();
    if step.kind == SleepKind::File {
        let p = &mut w.panes[index];
        if p.path.as_deref() == Some(text.as_str()) {
            p.writes |= step.writes;
            return;
        }
        if can_switch(p, step.writes, now) {
            take_file(w, index, text, step.writes, now);
        } else if !p.pending_writes || step.writes || p.pending.is_none() {
            p.pending = Some(text);
            p.pending_writes = step.writes;
        }
    } else {
        let p = &mut w.panes[index];
        p.command = Some(text.clone());
        let repo = p.repo().unwrap_or("");
        let project = repo.rsplit_once('/').map_or(repo, |(_, name)| name).to_string();
        if w.ticker.len() == SLEEP_TICKER {
            w.ticker.remove(0);
        }
        w.ticker.push(SleepCommand { project, text, replay });
    }
}

pub fn sleep_tick(w: &mut SleepWall, now: u64) {
    for i in 0..SLEEP_PANES {
        let p = &mut w.panes[i];
        if let Some(content) = &p.content {
            let bytes = content.as_bytes();
            let n = bytes.len();
            p.typed = (p.typed + 7).min(n);
            while p.typed < n && bytes[p.typed] & 0xc0 == 0x80 {
                p.typed += 1;
            }
        }
        if let Some(pending) = p.pending.clone()
            && can_switch(p, p.pending_writes, now)
        {
            let writes = p.pending_writes;
            take_file(w, i, pending, writes, now);
        }
    }
}

/// The `repo_file` arguments; the branch is omitted on fallback.
pub fn sleep_file_args(p: &SleepPane, fallback: bool) -> Json {
    let mut args = Json::object();
    args.set_str("repo", p.repo());
    args.set_str("path", p.path.as_deref());
    if let Some(branch) = p.session.as_ref().and_then(|s| s.raw.get("branch").str_nonempty())
        && !fallback
    {
        args.set_str("ref", Some(branch));
    }
    args
}

/// Takes a `repo_file` answer for the pane's current file. The revision guards file, branch and assignment changes:
/// false when the answer is for something the pane no longer shows.
pub fn sleep_loaded(p: &mut SleepPane, revision: u64, answer: &Json) -> bool {
    if p.revision != revision || p.path.is_none() {
        return false;
    }
    p.loaded = true;
    let Some(file) = RepoFile::parse(answer) else { return true };
    if let Some(content) = file.content
        && !file.binary
        && !file.too_large
        && content.len() <= SLEEP_TEXT
    {
        let bytes = content.as_bytes();
        let mut n = 0;
        let mut lines = 0;
        while n < bytes.len() {
            let c = bytes[n];
            n += 1;
            if c == b'\n' {
                lines += 1;
                if lines == 160 {
                    break;
                }
            }
        }
        p.content = Some(content[..n].to_string());
        p.typed = 0;
    }
    true
}

// MARK: - Choosing sessions

/// As `Session::is_active`, on a session object that is not wrapped in one.
pub(crate) fn raw_is_active(raw: &Json) -> bool {
    matches!(raw.get("status").str(), Some("queued" | "preparing" | "running" | "starting"))
}

fn recency(raw: &Json) -> i64 {
    ["updatedAt", "endedAt", "createdAt"].iter().find_map(|k| raw.get(k).str().and_then(board_date_parse)).unwrap_or(0)
}

fn session_rank(raw: &Json) -> i32 {
    if !nonempty(raw.get("id").str()) || !nonempty(raw.get("repo").str()) {
        return -1;
    }
    if raw_is_active(raw) {
        return 2;
    }
    if raw.get("status").str() == Some("closed") { 0 } else { 1 }
}

/// [`sleep_session_priority`] on session objects.
pub(crate) fn raw_session_priority(a: &Json, b: &Json) -> Ordering {
    session_rank(a).cmp(&session_rank(b)).then_with(|| recency(a).cmp(&recency(b)))
}

/// Active, open, closed, then recency; `Greater` when `a` matters more.
pub fn sleep_session_priority(a: &Session, b: &Session) -> Ordering {
    raw_session_priority(&a.raw, &b.raw)
}

/// Newest recent sessions first, stable for ties, at most SLEEP_PANES of them as indices into `items`; includes closed
/// sessions when replaying and excludes sessions without repositories.
pub fn sleep_select(items: &[Session], working: bool) -> Vec<usize> {
    let mut out: Vec<usize> = Vec::with_capacity(SLEEP_PANES + 1);
    for (i, s) in items.iter().enumerate() {
        if !nonempty(s.repo()) || (working && !s.is_active()) {
            continue;
        }
        let time = recency(&s.raw);
        let mut pos = out.len();
        while pos > 0 && recency(&items[out[pos - 1]].raw) < time {
            pos -= 1;
        }
        if pos >= SLEEP_PANES {
            continue;
        }
        out.insert(pos, i);
        out.truncate(SLEEP_PANES);
    }
    out
}

// MARK: - Replay

/// Bounded normalized history. One step per beat, round robin across nonempty session queues.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SleepReplay {
    /// At most SLEEP_STEPS per pane, oldest first.
    pub steps: [Vec<SleepStep>; SLEEP_PANES],
    pub position: [usize; SLEEP_PANES],
    pub turn: usize,
}

pub fn sleep_replay_clear(r: &mut SleepReplay, pane: usize) {
    r.steps[pane].clear();
    r.position[pane] = 0;
}

pub fn sleep_replay_load(r: &mut SleepReplay, pane: usize, events: &Json, repo: Option<&str>) {
    sleep_replay_clear(r, pane);
    // Walk backwards so even a long transcript retains only the latest useful steps.
    let steps = &mut r.steps[pane];
    for e in events.items().iter().rev() {
        if steps.len() >= SLEEP_STEPS {
            break;
        }
        let step = sleep_step(e, repo);
        if step.kind != SleepKind::None {
            steps.push(step);
        }
    }
    steps.reverse();
}

/// The next step and the pane it is for, borrowed until the replay is cleared.
pub fn sleep_replay_next(r: &mut SleepReplay) -> Option<(usize, &SleepStep)> {
    for _ in 0..SLEEP_PANES {
        let i = r.turn % SLEEP_PANES;
        r.turn = r.turn.wrapping_add(1);
        let count = r.steps[i].len();
        if count == 0 {
            continue;
        }
        let at = r.position[i];
        r.position[i] = (at + 1) % count;
        return Some((i, &r.steps[i][at]));
    }
    None
}

/// Seeds the latest file and command independently of newer non-display live events; never rewinds displayed steps.
pub fn sleep_seed(w: &mut SleepWall, pane: usize, events: &Json, now: u64) {
    let repo = w.panes[pane].repo().map(str::to_string);
    let mut latest: Vec<&Json> = Vec::with_capacity(8);
    for e in events.items().iter().rev() {
        if latest.len() >= 8 {
            break;
        }
        if sleep_step(e, repo.as_deref()).kind != SleepKind::None {
            latest.push(e);
        }
    }
    let live = w.last_live;
    for e in latest.into_iter().rev() {
        let seq = e.get("seq").int_or(0);
        let step = sleep_step(e, repo.as_deref());
        let p = &mut w.panes[pane];
        let cursor = if step.kind == SleepKind::File { &mut p.file_cursor } else { &mut p.command_cursor };
        if seq > *cursor {
            *cursor = seq;
            let replay = p.replay;
            sleep_apply(w, pane, &step, now, replay);
        }
    }
    w.last_live = live;
    w.panes[pane].seeded = true;
}
