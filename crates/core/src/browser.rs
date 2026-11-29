//! Port of core/browser.c: a session's shared browser (`/sessions/{id}/browser`), the Chromium its agent drives and
//! the app watches and drives too. The pieces with no window in them: the server-sent event stream's parser, the
//! frame's base64, the tabs, where a frame is drawn and how a pointer maps back to the page, the keys the server takes,
//! and the queue input waits in.

use crate::json::Json;
use std::collections::VecDeque;

// MARK: - Server-sent events

/// The longest line or event kept; past it, the event is dropped (a frame is a few hundred kilobytes).
pub const SSE_MAX_EVENT: usize = 32 * 1024 * 1024;

/// Reads an event stream fed in pieces of any size, as text/event-stream lays it out: lines ending in CR, LF or CRLF,
/// `field: value`, comments starting with a colon, and a blank line ending each event.
///
/// Each completed event goes to the `emit` callback of [`SseParser::feed`] with its `event:` name ("message" when it
/// had none) and its `data:` lines joined by newlines.
#[derive(Clone, Debug)]
pub struct SseParser {
    line: Vec<u8>,
    data: Vec<u8>,
    event: Option<String>,
    after_cr: bool,
    has_data: bool,
    overflow: bool,
    /// Whether any event was dropped for its size.
    pub dropped: bool,
    /// The longest line or event kept; [`SSE_MAX_EVENT`] unless a test lowers it.
    pub limit: usize,
}

impl Default for SseParser {
    fn default() -> Self {
        SseParser {
            line: Vec::new(),
            data: Vec::new(),
            event: None,
            after_cr: false,
            has_data: false,
            overflow: false,
            dropped: false,
            limit: SSE_MAX_EVENT,
        }
    }
}

impl SseParser {
    pub fn new() -> Self {
        Self::default()
    }

    /// The bytes held of the line not yet ended; never more than `limit`.
    pub fn pending_line_len(&self) -> usize {
        self.line.len()
    }

    fn reset_event(&mut self) {
        self.data = Vec::new();
        self.event = None;
        self.has_data = false;
        self.overflow = false;
    }

    fn line_done(&mut self, emit: &mut dyn FnMut(&str, &[u8])) {
        let line = std::mem::take(&mut self.line);
        if line.is_empty() {
            if self.has_data && !self.overflow {
                emit(self.event.as_deref().unwrap_or("message"), &self.data);
            }
            self.reset_event();
            return;
        }
        if line[0] == b':' {
            return;
        }
        let colon = line.iter().position(|&c| c == b':');
        let name = &line[..colon.unwrap_or(line.len())];
        let mut value: &[u8] = colon.map_or(&[], |i| &line[i + 1..]);
        if colon.is_some() && value.first() == Some(&b' ') {
            value = &value[1..];
        }
        if name == b"data" {
            if self.has_data {
                self.data.push(b'\n');
            }
            self.data.extend_from_slice(value);
            self.has_data = true;
            if self.data.len() > self.limit {
                self.overflow = true;
                self.dropped = true;
                self.data = Vec::new();
            }
        } else if name == b"event" {
            self.event = Some(String::from_utf8_lossy(value).into_owned());
        }
        // `id:` and `retry:` are for reconnecting, which the app does on its own terms.
    }

    /// Feeds the next bytes of the stream, handing each event that completes to `emit(event, data)`.
    pub fn feed(&mut self, bytes: &[u8], emit: &mut dyn FnMut(&str, &[u8])) {
        let mut i = 0;
        while i < bytes.len() {
            let c = bytes[i];
            // A CR ends a line; an LF straight after it belongs to the same line end.
            if c == b'\n' && self.after_cr {
                self.after_cr = false;
                i += 1;
                continue;
            }
            self.after_cr = c == b'\r';
            if c == b'\r' || c == b'\n' {
                self.line_done(emit);
                i += 1;
                continue;
            }
            if self.line.len() >= self.limit {
                self.overflow = true;
                self.dropped = true;
                i += 1;
                continue;
            }
            // Runs of ordinary bytes go in at once: a frame's line is hundreds of kilobytes.
            let run = bytes[i..].iter().position(|&b| b == b'\r' || b == b'\n').unwrap_or(bytes.len() - i);
            let keep = run.min(self.limit - self.line.len());
            self.line.extend_from_slice(&bytes[i..i + keep]);
            if keep < run {
                self.overflow = true;
                self.dropped = true;
            }
            i += run;
        }
    }
}

fn base64_value(c: u8) -> Option<u32> {
    Some(match c {
        b'A'..=b'Z' => c - b'A',
        b'a'..=b'z' => c - b'a' + 26,
        b'0'..=b'9' => c - b'0' + 52,
        b'+' => 62,
        b'/' => 63,
        _ => return None,
    } as u32)
}

/// Standard base64, padding optional; `None` for anything else.
pub fn base64_decode(text: &[u8]) -> Option<Vec<u8>> {
    let mut n = text.len();
    while n > 0 && text[n - 1] == b'=' {
        n -= 1;
    }
    if n % 4 == 1 {
        return None;
    }
    let mut out = Vec::with_capacity(n / 4 * 3 + 3);
    let (mut buffer, mut bits) = (0u32, 0u32);
    for &c in &text[..n] {
        buffer = (buffer << 6) | base64_value(c)?;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buffer >> bits) as u8);
            buffer &= (1u32 << bits) - 1;
        }
    }
    Some(out)
}

// MARK: - State

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BrowserTab {
    pub id: String,
    pub url: String,
    pub title: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BrowserState {
    pub on: bool,
    pub running: bool,
    pub tabs: Vec<BrowserTab>,
    /// The tab in view, or `None`.
    pub active: Option<String>,
}

impl BrowserState {
    /// Takes `tabs` and `active` from a `tabs` event or a Browser record, and `on` and `running` when the record has
    /// them. `active` is always replaced, by `None` when the record has no string there.
    pub fn read(&mut self, record: &Json) {
        if !record.is_object() {
            return;
        }
        if let Some(on) = record.get("on").as_bool() {
            self.on = on;
        }
        if let Some(running) = record.get("running").as_bool() {
            self.running = running;
        }
        if let Some(tabs) = record.get("tabs").as_array() {
            self.tabs = tabs
                .iter()
                .filter_map(|t| {
                    Some(BrowserTab {
                        id: t.get("id").str_nonempty()?.to_string(),
                        url: t.get("url").str_or("").to_string(),
                        title: t.get("title").str_or("").to_string(),
                    })
                })
                .collect();
        }
        self.active = record.get("active").dup_str();
    }
    /// The tab in view, or `None`.
    pub fn active_tab(&self) -> Option<&BrowserTab> {
        let active = self.active.as_deref()?;
        self.tabs.iter().find(|t| t.id == active)
    }
}

/// A session record's `browser`: `(on, running)`; off while it is null or absent.
pub fn browser_session_on(session: &Json) -> (bool, bool) {
    let b = session.get("browser");
    (b.is_object(), b.is_object() && b.get("running").bool_is(true))
}

// MARK: - Drawing and pointing

/// Where a frame is drawn inside the view.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BrowserRect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

/// Where a `frame_w` × `frame_h` picture goes inside a `view_w` × `view_h` area: as large as fits without stretching,
/// never larger than the area, centred. An empty rectangle when either has no size.
pub fn browser_fit(view_w: i32, view_h: i32, frame_w: i32, frame_h: i32) -> BrowserRect {
    if view_w <= 0 || view_h <= 0 || frame_w <= 0 || frame_h <= 0 {
        return BrowserRect::default();
    }
    let mut w = view_w;
    let mut h = (frame_h as i64 * view_w as i64 / frame_w as i64) as i32;
    if h > view_h {
        h = view_h;
        w = (frame_w as i64 * view_h as i64 / frame_h as i64) as i32;
    }
    if w > frame_w && h > frame_h {
        w = frame_w;
        h = frame_h;
    }
    let (w, h) = (w.max(1), h.max(1));
    let (left, top) = ((view_w - w) / 2, (view_h - h) / 2);
    BrowserRect { left, top, right: left + w, bottom: top + h }
}

/// The page point under a view point, in the frame's CSS pixels: `None` when the point is outside the drawn picture.
pub fn browser_page_point(drawn: &BrowserRect, frame_w: i32, frame_h: i32, x: i32, y: i32) -> Option<(f64, f64)> {
    let (w, h) = (drawn.right - drawn.left, drawn.bottom - drawn.top);
    if w <= 0 || h <= 0 || frame_w <= 0 || frame_h <= 0 {
        return None;
    }
    if x < drawn.left || x >= drawn.right || y < drawn.top || y >= drawn.bottom {
        return None;
    }
    Some((
        ((x - drawn.left) as f64 + 0.5) * frame_w as f64 / w as f64,
        ((y - drawn.top) as f64 + 0.5) * frame_h as f64 / h as f64,
    ))
}

const LETTERS: [&str; 26] = [
    "a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "l", "m", "n", "o", "p", "q", "r", "s", "t", "u", "v", "w",
    "x", "y", "z",
];
const DIGITS: [&str; 10] = ["0", "1", "2", "3", "4", "5", "6", "7", "8", "9"];

/// The name the server takes in a `key` input for a virtual key, or `None` for a key it has none for. Letters and
/// digits come back as one lowercase or digit character, for shortcuts with ctrl or alt.
pub fn browser_key_name(vk: u32) -> Option<&'static str> {
    Some(match vk {
        0x0D => "Enter",      // VK_RETURN
        0x09 => "Tab",        // VK_TAB
        0x08 => "Backspace",  // VK_BACK
        0x2E => "Delete",     // VK_DELETE
        0x1B => "Escape",     // VK_ESCAPE
        0x25 => "ArrowLeft",  // VK_LEFT
        0x26 => "ArrowUp",    // VK_UP
        0x27 => "ArrowRight", // VK_RIGHT
        0x28 => "ArrowDown",  // VK_DOWN
        0x24 => "Home",       // VK_HOME
        0x23 => "End",        // VK_END
        0x21 => "PageUp",     // VK_PRIOR
        0x22 => "PageDown",   // VK_NEXT
        0x41..=0x5A => LETTERS[(vk - 0x41) as usize],
        0x30..=0x39 => DIGITS[(vk - 0x30) as usize],
        _ => return None,
    })
}

// MARK: - Input

/// Input waiting to go to `POST …/browser/input`, oldest first, sent one at a time so it arrives in order. Typing is
/// merged into one `type`, a pointer move replaces the move before it and scrolls add up, so a slow connection catches
/// up.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BrowserInputs {
    pub items: VecDeque<Json>,
}

impl BrowserInputs {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn len(&self) -> usize {
        self.items.len()
    }
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
    pub fn push(&mut self, mut input: Json) {
        let kind = input.get("type").str().map(str::to_string);
        if let Some(last) = self.items.back_mut() {
            let last_kind = last.get("type").str();
            match (kind.as_deref(), last_kind) {
                (Some("type"), Some("type")) => {
                    let joined = format!("{}{}", last.get("text").str_or(""), input.get("text").str_or(""));
                    last.set("text", joined);
                    return;
                }
                (Some("move"), Some("move")) => {
                    *last = input;
                    return;
                }
                (Some("wheel"), Some("wheel")) => {
                    let dx = last.get("deltaX").num_or(0.0) + input.get("deltaX").num_or(0.0);
                    let dy = last.get("deltaY").num_or(0.0) + input.get("deltaY").num_or(0.0);
                    input.set_num("deltaX", dx);
                    input.set_num("deltaY", dy);
                    *last = input;
                    return;
                }
                _ => {}
            }
        }
        self.items.push_back(input);
    }
    /// The oldest input, now the caller's.
    pub fn pop(&mut self) -> Option<Json> {
        self.items.pop_front()
    }
}

/// A URL as typed into the address field: https:// added when it has no scheme (http:// for a local address); `None`
/// when it is empty or not http(s).
pub fn browser_address(typed: &str) -> Option<String> {
    let t = crate::strutil::trim(typed);
    if t.is_empty() || t.contains([' ', '\t', '\r', '\n']) {
        return None;
    }
    if t.eq_ignore_ascii_case("about:blank") {
        return Some("about:blank".into());
    }
    let folded = t.to_ascii_lowercase();
    let web = folded.starts_with("http://") || folded.starts_with("https://");
    // Another scheme ("file://", "chrome://") is one before the path; "://" further on is part of the page's address.
    let host_end = |s: &str| s.find(['/', '?', '#']).unwrap_or(s.len());
    let other = !web && folded.find("://").is_some_and(|i| i < host_end(&folded));
    // A local address has no certificate to show for itself: it is asked for over plain HTTP.
    let local = folded.starts_with("localhost") || folded.starts_with("127.0.0.1") || folded.starts_with("[::1]");
    if other {
        return None;
    }
    if web {
        let host = &t[t.find("://").map_or(0, |i| i + 3)..];
        return (!host.is_empty() && !host.starts_with('/')).then(|| t.to_string());
    }
    // "mailto:", "javascript:" and the like: a scheme without slashes is not an address. Only a colon before the path
    // counts: one after it ("/wiki/Special:Search") is part of the page.
    if let Some(colon) = t[..host_end(t)].find(':')
        && !local
    {
        let rest = &t.as_bytes()[colon + 1..];
        let digits = rest.iter().take_while(|c| c.is_ascii_digit()).count();
        if digits == 0 || rest.get(digits).is_some_and(|c| !matches!(c, b'/' | b'?' | b'#')) {
            return None;
        }
    }
    Some(format!("{}://{}", if local { "http" } else { "https" }, t))
}
