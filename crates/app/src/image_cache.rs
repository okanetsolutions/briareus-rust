//! Port of app/image_cache.c and app/image_cache.h: the pictures conversations link to, fetched once and kept in
//! memory while the app runs, from the paired server or a host the user allowed. UI thread only.
//!
//! One is fetched by itself only from the paired server, or from a host the user allowed (a server may publish its
//! session files on another, as on R2): an address written by an agent can carry what it read to whoever serves it.
//! The allowed hosts are saved with the connection's responses (the store's cache); no picture is written to disk.
//!
//! Remote pictures for the transcripts: a few downloads at a time on worker threads (`store::async_try_run`), their
//! results kept by address. The cache is per UI thread, as the store is.

use crate::picture::picture_decode;
use crate::store;
use crate::theme::{Picture, px};
use std::cell::RefCell;
use std::rc::Rc;
use windows::Win32::Foundation::HWND;
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::UI::WindowsAndMessaging::{KillTimer, SetTimer};

const ENTRIES: usize = 1024;
const HOSTS: usize = 32;
const DOWNLOADS: i32 = 4;
const PREVIEW_W: i32 = 720;
const PREVIEW_H: i32 = 480;
/// Room for the files and previews together. Past it, pictures not painted for a while give theirs up, and are
/// fetched again when they come back into view: a long transcript keeps what is on screen, not everything it showed.
const BUDGET: usize = 256 * 1024 * 1024;
const IN_VIEW_MS: u64 = 15000;
const IN_USE_MS: u64 = 120000;

/// Where a picture is (C `ImageState`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ImageState {
    /// Not fetched: its host is not allowed yet, or the cache is full of pictures in use.
    #[default]
    Ask,
    Loading,
    Ready,
    Failed,
}

/// What a layout knows of a picture (C `ImageInfo`). A snapshot: ask again after a change.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ImageInfo {
    pub state: ImageState,
    /// `Ask`: the host may be fetched from, and only the cache's room held it back.
    pub host_allowed: bool,
    /// `Ready`: scaled for a transcript; `None` while it gave way to others (see [`shown`]).
    pub preview: Option<Rc<Picture>>,
    /// `Ready`: the preview's size, known whether or not it is held now.
    pub preview_w: i32,
    pub preview_h: i32,
    /// `Ready`: the file's own size in pixels.
    pub width: i32,
    pub height: i32,
    /// `Ready`: the file's size, 0 while it gave way.
    pub bytes: usize,
    /// `Failed`: why.
    pub error: Option<String>,
}

#[derive(Default)]
struct Entry {
    url: String,
    state: ImageState,
    /// Wants a download; has one under way.
    queued: bool,
    fetching: bool,
    /// `Ready` whose file and preview gave way: its sizes stay for the layout.
    shed: bool,
    preview: Option<Rc<Picture>>,
    preview_w: i32,
    preview_h: i32,
    width: i32,
    height: i32,
    file: Vec<u8>,
    error: Option<String>,
    /// When a layout last asked for it; when it was last drawn, or arrived (GetTickCount64).
    used: u64,
    painted: u64,
}

impl Entry {
    fn size(&self) -> usize {
        self.file.len() + self.preview.as_ref().map_or(0, |p| p.width as usize * p.height as usize * 4)
    }
    /// Lets go of the file and the preview, which is all of an entry that weighs anything.
    fn unload(&mut self) {
        self.preview = None;
        self.file = Vec::new();
    }
    fn clear(&mut self) {
        self.unload();
        self.error = None;
        (self.width, self.height, self.preview_w, self.preview_h) = (0, 0, 0, 0);
        self.shed = false;
    }
}

/// `changed` with the `ctx` it was watched with.
type Watcher = (usize, Rc<dyn Fn()>);

struct Cache {
    entries: Vec<Entry>,
    hosts: Vec<String>,
    /// The saved list was taken from this connection's cache.
    hosts_read: bool,
    watchers: Vec<Watcher>,
    generation: usize,
    downloads: i32,
    /// Trims again once the pictures that kept the cache over its budget leave the view.
    trim_timer: usize,
    budget: usize,
    in_view_ms: u64,
}

thread_local! {
    static CACHE: RefCell<Cache> = RefCell::new(Cache {
        entries: Vec::new(),
        hosts: Vec::new(),
        hosts_read: false,
        watchers: Vec::new(),
        generation: 0,
        downloads: 0,
        trim_timer: 0,
        budget: BUDGET,
        in_view_ms: IN_VIEW_MS,
    });
}

fn with<R>(f: impl FnOnce(&mut Cache) -> R) -> R {
    CACHE.with(|c| f(&mut c.borrow_mut()))
}
fn now() -> u64 {
    // SAFETY: no arguments.
    unsafe { GetTickCount64() }
}

impl Cache {
    fn find(&self, url: &str) -> Option<usize> {
        self.entries.iter().position(|e| e.url == url)
    }
}

fn notify() {
    // A watcher may leave while it is told: the list is walked from its end, and no borrow is held across a call.
    let mut i = with(|c| c.watchers.len());
    while i > 0 {
        i -= 1;
        if let Some(changed) = with(|c| c.watchers.get(i).map(|w| w.1.clone())) {
            changed();
        }
    }
}

// MARK: - Who may be fetched

/// The allowed hosts are saved with the connection's responses, so they last as long as it does and go when it is
/// forgotten, revoked or replaced.
const HOSTS_KEY: &str = "picture-hosts";

/// The saved host list of this connection's cache, `None` without a cache. Read is use: pruning leaves the list alone
/// while the app is opened.
fn saved_hosts() -> Option<Vec<String>> {
    if !store::with_store(|s| s.cache.is_some()) {
        return None;
    }
    // TODO(wire): core::cache. `cache_value(cache, HOSTS_KEY)` (a JSON array of strings), then
    // `cache_touch(cache, HOSTS_KEY)` when it was there.
    let _ = HOSTS_KEY;
    Some(Vec::new())
}
/// Saves the host list with this connection's responses, when it has a cache.
fn save_hosts(hosts: &[String]) {
    if !store::with_store(|s| s.cache.is_some()) {
        return;
    }
    // TODO(wire): core::cache. `cache_store(cache, json array of hosts, HOSTS_KEY)`.
    let _ = (hosts, HOSTS_KEY);
}

fn read_hosts(c: &mut Cache) {
    if c.hosts_read {
        return;
    }
    let Some(saved) = saved_hosts() else { return };
    c.hosts_read = true;
    for host in saved {
        if c.hosts.len() >= HOSTS {
            break;
        }
        if !host.is_empty() {
            c.hosts.push(host);
        }
    }
}

fn host_allowed(c: &mut Cache, url: &str) -> bool {
    let origin = store::with_store(|s| s.client.as_ref().map(|client| client.address().origin.clone()));
    if origin.is_some_and(|o| remote_image::from_origin(url, &o)) {
        return true;
    }
    read_hosts(c);
    remote_image::host(url).is_some_and(|host| c.hosts.contains(&host))
}
fn allow_host(c: &mut Cache, url: &str) {
    if host_allowed(c, url) {
        return;
    }
    let Some(host) = remote_image::host(url) else { return };
    // A full list lets its oldest host go.
    if c.hosts.len() == HOSTS {
        c.hosts.remove(0);
    }
    c.hosts.push(host);
    save_hosts(&c.hosts);
}

// MARK: - Room

/// Makes room for one more picture's entry by dropping one no layout asked for lately, oldest first; `forced` drops
/// the oldest in use as well, as a picture the user asked for needs. False when the cache stays full.
fn make_room(c: &mut Cache, forced: bool) -> bool {
    if c.entries.len() < ENTRIES {
        return true;
    }
    let oldest = c.entries.iter().enumerate().filter(|(_, e)| !e.queued && !e.fetching).min_by_key(|(_, e)| e.used).map(|(i, _)| i);
    let Some(oldest) = oldest else { return false };
    if !forced && now().wrapping_sub(c.entries[oldest].used) < IN_USE_MS {
        return false;
    }
    c.entries.swap_remove(oldest);
    true
}

unsafe extern "system" fn trim_later(_hwnd: HWND, _msg: u32, id: usize, _tick: u32) {
    // SAFETY: a thread timer this module set.
    let _ = unsafe { KillTimer(None, id) };
    with(|c| {
        if id == c.trim_timer {
            c.trim_timer = 0;
        }
        trim(c, None);
    });
}

/// Over the budget, the pictures longest out of view give up their file and preview; `keep` just arrived. Pictures
/// still counted as in view are trimmed again once they no longer are: a burst of arrivals is otherwise held for good.
fn trim(c: &mut Cache, keep: Option<usize>) {
    let t = now();
    loop {
        let (mut held, mut oldest, mut wait) = (0usize, None::<usize>, 0u64);
        for (i, e) in c.entries.iter().enumerate() {
            held += e.size();
            if e.state != ImageState::Ready || e.shed {
                continue;
            }
            let since = t.saturating_sub(e.painted);
            if keep == Some(i) || since < c.in_view_ms {
                let left = c.in_view_ms.saturating_sub(since);
                if left > 0 && (wait == 0 || left < wait) {
                    wait = left;
                }
                continue;
            }
            if oldest.is_none_or(|o| e.painted < c.entries[o].painted) {
                oldest = Some(i);
            }
        }
        if held <= c.budget {
            return;
        }
        let Some(oldest) = oldest else {
            if wait == 0 {
                return;
            }
            // SAFETY: thread timers with this module's callback; the message loop runs it on this thread.
            unsafe {
                if c.trim_timer != 0 {
                    let _ = KillTimer(None, c.trim_timer);
                }
                c.trim_timer = SetTimer(None, 0, wait.min(u32::MAX as u64) as u32, Some(trim_later));
            }
            return;
        };
        let e = &mut c.entries[oldest];
        e.unload();
        e.shed = true;
    }
}

// MARK: - Downloads

/// What a download brought back, on its way to the UI thread.
struct JobResult {
    file: Vec<u8>,
    preview: Picture,
    width: i32,
    height: i32,
    error: Option<String>,
}

/// On a worker: the file, then its preview.
fn job_work(url: &str, max_w: i32, max_h: i32) -> JobResult {
    let mut r = JobResult { file: Vec::new(), preview: Picture::default(), width: 0, height: 0, error: None };
    match remote_image::download(url) {
        Err(e) => r.error = Some(e),
        Ok(bytes) => match picture_decode(&bytes, max_w, max_h) {
            None => r.error = Some("Windows could not read the picture.".into()),
            Some(d) => {
                (r.preview, r.width, r.height) = (d.picture, d.full_w, d.full_h);
                r.file = bytes;
            }
        },
    }
    r
}

fn job_done(url: &str, generation: usize, r: JobResult) {
    with(|c| {
        if generation != c.generation {
            return;
        }
        c.downloads -= 1;
        let Some(i) = c.find(url).filter(|&i| c.entries[i].fetching) else { return };
        let e = &mut c.entries[i];
        e.clear();
        e.fetching = false;
        if let Some(error) = r.error {
            e.state = ImageState::Failed;
            e.error = Some(error);
        } else {
            e.state = ImageState::Ready;
            (e.preview_w, e.preview_h) = (r.preview.width, r.preview.height);
            (e.width, e.height) = (r.width, r.height);
            e.preview = Some(Rc::new(r.preview));
            e.file = r.file;
            e.painted = now();
            trim(c, Some(i));
        }
    });
    start_queued();
    notify();
}

/// Starts downloads while there is room for them, the pictures asked for last first: in a transcript those are the
/// ones nearest its end, where the view is.
fn start_queued() {
    loop {
        let next = with(|c| {
            if c.downloads >= DOWNLOADS {
                return None;
            }
            let i = c.entries.iter().rposition(|e| e.queued)?;
            c.entries[i].queued = false;
            Some((c.entries[i].url.clone(), c.generation))
        });
        let Some((url, generation)) = next else { return };
        let (max_w, max_h) = (px(PREVIEW_W), px(PREVIEW_H));
        let (work_url, done_url) = (url.clone(), url.clone());
        let started = store::async_try_run(move || job_work(&work_url, max_w, max_h), move |r| job_done(&done_url, generation, r));
        with(|c| {
            if started {
                c.downloads += 1;
            }
            let Some(i) = c.find(&url) else { return };
            let e = &mut c.entries[i];
            if started {
                e.fetching = true;
            } else {
                e.clear();
                e.state = ImageState::Failed;
                e.error = Some("The picture could not be fetched: Windows started no worker.".into());
            }
        });
    }
}

/// A picture not fetched yet, or one that failed, starts over; one that gave way keeps its place while it comes back.
/// The caller runs `start_queued` once it lets go of the cache.
fn fetch(e: &mut Entry) {
    if e.queued || e.fetching {
        return;
    }
    if !e.shed {
        e.clear();
        e.state = ImageState::Loading;
    }
    e.queued = true;
}

// MARK: - The cache

fn info_of(c: &mut Cache, i: Option<usize>, url: &str) -> ImageInfo {
    let Some(i) = i else {
        return ImageInfo { state: ImageState::Ask, host_allowed: host_allowed(c, url), ..Default::default() };
    };
    let e = &c.entries[i];
    let mut info = ImageInfo { state: e.state, host_allowed: true, ..Default::default() };
    if e.state == ImageState::Failed {
        info.error = e.error.clone();
    }
    if e.state != ImageState::Ready {
        return info;
    }
    info.preview = if e.shed { None } else { e.preview.clone() };
    (info.preview_w, info.preview_h, info.width, info.height, info.bytes) = (e.preview_w, e.preview_h, e.width, e.height, e.file.len());
    info
}

fn add(c: &mut Cache, url: &str) -> usize {
    c.entries.push(Entry { url: url.to_string(), used: now(), ..Default::default() });
    c.entries.len() - 1
}

/// The picture at `url`, starting its download when it comes from the paired server or an allowed host.
pub fn get(url: &str) -> ImageInfo {
    let (info, started) = with(|c| {
        if let Some(i) = c.find(url) {
            c.entries[i].used = now();
            return (info_of(c, Some(i), url), false);
        }
        if !remote_image::address(url) || !host_allowed(c, url) || !make_room(c, false) {
            return (info_of(c, None, url), false);
        }
        let i = add(c, url);
        fetch(&mut c.entries[i]);
        (info_of(c, Some(i), url), true)
    });
    if started {
        start_queued();
    }
    info
}

/// What a paint draws: the preview of a ready picture, or `None`. The picture counts as in view, which keeps it when
/// the cache is over its budget; one that gave way is fetched again.
pub fn shown(url: &str) -> Option<Rc<Picture>> {
    let (picture, refetch) = with(|c| {
        let i = c.find(url).filter(|&i| c.entries[i].state == ImageState::Ready)?;
        let e = &mut c.entries[i];
        e.painted = now();
        if !e.shed {
            return Some((e.preview.clone(), false));
        }
        fetch(e);
        Some((None, true))
    })?;
    if refetch {
        start_queued();
    }
    picture
}

/// The user asked for this picture: its host is fetched from, from now on, for as long as this connection is kept.
pub fn allow(url: &str) {
    if !remote_image::address(url) {
        return;
    }
    with(|c| {
        allow_host(c, url);
        let i = match c.find(url) {
            Some(i) => Some(i),
            None if make_room(c, true) => Some(add(c, url)),
            None => None,
        };
        if let Some(i) = i
            && !matches!(c.entries[i].state, ImageState::Loading | ImageState::Ready)
        {
            fetch(&mut c.entries[i]);
        }
    });
    start_queued();
    notify();
}

/// Fetches a picture that failed again.
pub fn retry(url: &str) {
    let failed = with(|c| {
        let i = c.find(url).filter(|&i| c.entries[i].state == ImageState::Failed)?;
        fetch(&mut c.entries[i]);
        Some(())
    });
    if failed.is_some() {
        start_queued();
        notify();
    }
}

/// The same for every picture that failed, as a screen read again asks.
pub fn retry_failed() {
    let any = with(|c| {
        let mut any = false;
        for e in c.entries.iter_mut().filter(|e| e.state == ImageState::Failed) {
            fetch(e);
            any = true;
        }
        any
    });
    if any {
        start_queued();
        notify();
    }
}

/// A copy of a ready picture's file, for a viewer or to save; `None` when it is not held.
pub fn bytes(url: &str) -> Option<Vec<u8>> {
    with(|c| {
        let e = &c.entries[c.find(url)?];
        (e.state == ImageState::Ready && !e.shed).then(|| e.file.clone())
    })
}

/// `changed` is called whenever a picture's state changes, until [`unwatch`] with the same `ctx` (any number that
/// names the watcher, such as a screen's address).
pub fn watch(ctx: usize, changed: impl Fn() + 'static) {
    with(|c| c.watchers.push((ctx, Rc::new(changed))));
}
/// Stops telling the first watcher of `ctx`.
pub fn unwatch(ctx: usize) {
    with(|c| {
        if let Some(i) = c.watchers.iter().position(|w| w.0 == ctx) {
            c.watchers.remove(i);
        }
    });
}

/// The room the files and previews may take before pictures out of view give theirs up, and how long after it was
/// painted a picture counts as in view. Tests make both small; 0 bytes puts back 256 MB and 15 seconds.
pub fn set_limits(bytes: usize, view_ms: u64) {
    with(|c| {
        c.budget = if bytes != 0 { bytes } else { BUDGET };
        c.in_view_ms = if bytes != 0 { view_ms } else { IN_VIEW_MS };
    });
}

/// Forgets every picture, and the allowed hosts until they are read from the next connection's saved responses, as
/// the store does when the connection goes; downloads under way end in nothing.
pub fn reset() {
    let had = with(|c| {
        let had = !c.entries.is_empty() || !c.hosts.is_empty();
        c.entries.clear();
        c.hosts.clear();
        c.hosts_read = false;
        if c.trim_timer != 0 {
            // SAFETY: the thread timer this module set.
            let _ = unsafe { KillTimer(None, c.trim_timer) };
            c.trim_timer = 0;
        }
        c.downloads = 0;
        c.generation += 1;
        had
    });
    if had {
        notify();
    }
}

/// Tests swap the pictures' network for a stub; `None` puts WinHTTP back. TODO(wire): core::remote_image
/// (`remote_image_set_transport`).
pub fn set_transport(transport: Option<std::sync::Arc<dyn briareus_core::api::Transport>>) {
    remote_image::set_transport(transport);
}

/// TODO(wire): core::remote_image. The address checks and the download from core/remote_image.h, with the least the
/// cache needs: one GET over HTTPS with no token, no cookies and no redirects, checked to be a picture.
mod remote_image {
    use briareus_core::api::{Transport, TransportRequest, WinHttpTransport};
    use std::sync::{Arc, Mutex};

    /// The largest file taken as a picture.
    const MAX: usize = 32 * 1024 * 1024;
    const TIMEOUT_MS: i32 = 30000;

    fn authority_end(s: &str) -> usize {
        s.find(['/', '?', '#']).unwrap_or(s.len())
    }

    /// Whether a picture may be fetched from `url`: HTTPS, with a host and no credentials in it.
    pub(super) fn address(url: &str) -> bool {
        let b = url.as_bytes();
        if b.len() < 8 || !b[..8].eq_ignore_ascii_case(b"https://") {
            return false;
        }
        let authority = &url[8..];
        let end = authority_end(authority);
        // The host ends at a path or at the end, so nothing after it can be taken for the host by another reader of
        // the address ("https://a?@b/"), and it is spelled with nothing but what a host name, a port or an IPv6
        // literal has.
        let rest = &authority.as_bytes()[end..];
        if end == 0 || authority.starts_with(':') || (!rest.is_empty() && rest[0] != b'/') {
            return false;
        }
        if !authority.as_bytes()[..end].iter().all(|c| c.is_ascii_alphanumeric() || b"-._:[]".contains(c)) {
            return false;
        }
        !rest.iter().any(|&c| c <= 32 || c == 127 || c == b'\\')
    }

    /// The address's host, lower-cased, with its port when that is not 443; `None` for an address not fetched.
    pub(super) fn host(url: &str) -> Option<String> {
        if !address(url) {
            return None;
        }
        let authority = &url[8..];
        let mut host = authority[..authority_end(authority)].to_ascii_lowercase();
        if host.len() > 4 && host.ends_with(":443") {
            host.truncate(host.len() - 4);
        }
        Some(host)
    }

    /// Whether the picture is served by `origin` itself ("https://host[:port]", as a ServerAddress has it).
    pub(super) fn from_origin(url: &str, origin: &str) -> bool {
        origin.strip_prefix("https://").is_some_and(|o| host(url).is_some_and(|h| h == o))
    }

    /// Whether the bytes start as a PNG, JPEG, GIF, BMP or WebP file does.
    pub(super) fn recognized(b: &[u8]) -> bool {
        if b.len() < 12 {
            return false;
        }
        b.starts_with(b"\x89PNG\r\n\x1A\n")
            || b.starts_with(&[0xFF, 0xD8, 0xFF])
            || b.starts_with(b"GIF87a")
            || b.starts_with(b"GIF89a")
            || (b.starts_with(b"RIFF") && &b[8..12] == b"WEBP")
            || b.starts_with(b"BM")
    }

    static TRANSPORT: Mutex<Option<Arc<dyn Transport>>> = Mutex::new(None);

    pub(super) fn set_transport(transport: Option<Arc<dyn Transport>>) {
        *TRANSPORT.lock().unwrap_or_else(|e| e.into_inner()) = transport;
    }

    /// Why a picture that was answered is not taken, or `None` when it is.
    fn refusal(status: i32, body: &[u8]) -> Option<String> {
        if (300..400).contains(&status) {
            return Some("The picture's address redirects elsewhere, which is not followed.".into());
        }
        if status != 200 {
            return Some(format!("The server answered {status} for the picture."));
        }
        if body.len() > MAX {
            return Some("The picture is larger than 32 MB.".into());
        }
        if !recognized(body) {
            return Some("The link does not hold a PNG, JPEG, GIF, BMP or WebP picture.".into());
        }
        None
    }

    /// Fetches the picture, without its fragment.
    pub(super) fn download(url: &str) -> Result<Vec<u8>, String> {
        if !address(url) {
            return Err("The picture's address is not an HTTPS link.".into());
        }
        // The token never goes with it: the address is whatever the reply named.
        let headers = [("Accept", "image/png, image/jpeg, image/gif, image/bmp, image/webp, */*;q=0.5")];
        let address = url.split('#').next().unwrap_or(url);
        let request = TransportRequest { method: "GET", url: address, headers: &headers, body: &[], timeout_ms: TIMEOUT_MS, cancel: None };
        let transport = TRANSPORT.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let answer = match transport {
            Some(t) => t.round_trip(&request),
            None => WinHttpTransport { session: None }.round_trip(&request),
        };
        let response = answer.map_err(|why| why.unwrap_or_else(|| "The picture's server could not be reached.".into()))?;
        match refusal(response.status, &response.body) {
            Some(why) => Err(why),
            None => Ok(response.body),
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn addresses_are_https_with_a_plain_host() {
            assert!(address("https://example.com/files/ab/shot.png"));
            assert!(address("https://cdn.test:8443/a.png?x=1#y"));
            assert!(address("https://[::1]/a.png"));
            assert!(!address("http://plain.test/a.png"));
            assert!(!address("https://"));
            assert!(!address("https://:443/a.png"));
            assert!(!address("https://a?@b/"));
            assert!(!address("https://user@host/a.png"));
            assert!(!address("https://host/a b.png"));
            assert!(!address("https://host/a\\b.png"));
        }

        #[test]
        fn hosts_are_lower_case_without_the_default_port() {
            assert_eq!(host("https://CDN.Test/a.png").as_deref(), Some("cdn.test"));
            assert_eq!(host("https://cdn.test:443/a.png").as_deref(), Some("cdn.test"));
            assert_eq!(host("https://cdn.test:8443/a.png").as_deref(), Some("cdn.test:8443"));
            assert_eq!(host("http://cdn.test/a.png"), None);
            assert!(from_origin("https://example.com/files/ab/shot.png", "https://example.com"));
            assert!(!from_origin("https://example.com.evil.test/files/ab/shot.png", "https://example.com"));
            assert!(!from_origin("https://example.com/a.png", "http://example.com"));
        }

        #[test]
        fn downloads_take_only_pictures_answered_with_200() {
            let png: Vec<u8> = b"\x89PNG\r\n\x1A\n\0\0\0\0".to_vec();
            assert!(recognized(&png));
            assert!(!recognized(b"<!doctype html><html></html>"));
            assert!(refusal(200, &png).is_none());
            assert!(refusal(302, &png).is_some());
            assert!(refusal(503, &png).is_some());
            assert!(refusal(200, b"<!doctype html><html></html>").is_some());
            assert!(download("http://plain.test/a.png").is_err());
        }
    }
}
