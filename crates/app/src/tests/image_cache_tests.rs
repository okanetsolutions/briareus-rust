//! Port of tests/app_pictures_tests.c, the image cache's cases and the conversation's: pictures fetched from the paired
//! server or an allowed host, giving way when out of view, and a reply's pictures opening in the viewer.
//!
//! The pictures' network (`remote_image_set_transport`) is one for the process, so these tests take turns.

use super::attach_tests::{deliver, route};
use super::conversation_tests::{close_saved_responses, open_saved_responses, session};
use super::pictures_tests::PNG_4X2;
use crate::doc::Doc;
use crate::image_cache::{self, ImageState};
use crate::screens::conversation::{self, ACT_PICTURE_ALLOW, ACT_PICTURE_OPEN, ACT_VIDEO_OPEN, ConversationScreen};
use crate::screens::{HeaderInfo, ScreenRef};
use crate::store::with_store;
use crate::testing::{Event, ScreenFixture, draw};
use briareus_core::api::{TransportRequest, TransportResponse};
use std::sync::atomic::{AtomicI32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use windows::Win32::UI::WindowsAndMessaging::{DispatchMessageW, MSG, PM_REMOVE, PeekMessageW, WM_TIMER};

const OWN: &str = "https://example.com/files/ab/shot.png";
const OTHER: &str = "https://cdn.test/a.png";

static TURN: Mutex<()> = Mutex::new(());

/// The pictures' network: counts the downloads, and holds them on `hold` when it is set.
#[derive(Default)]
struct Net {
    calls: AtomicUsize,
    status: AtomicI32,
    hold: Mutex<Option<Arc<Event>>>,
}

struct Pictures {
    f: ScreenFixture,
    net: Arc<Net>,
    /// Last: the turn ends once the fixture is gone.
    _turn: MutexGuard<'static, ()>,
}

fn start() -> Pictures {
    let turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    let f = ScreenFixture::new(Vec::new());
    let net = Arc::new(Net::default());
    net.status.store(200, Ordering::SeqCst);
    let seen = net.clone();
    image_cache::set_transport(Some(Arc::new(move |_r: &TransportRequest<'_>| -> Result<TransportResponse, Option<String>> {
        seen.calls.fetch_add(1, Ordering::SeqCst);
        let hold = seen.hold.lock().unwrap().clone();
        if let Some(hold) = hold {
            hold.wait(10000);
        }
        Ok(TransportResponse { status: seen.status.load(Ordering::SeqCst), content_type: None, retry_after: None, body: PNG_4X2.to_vec() })
    })));
    Pictures { f, net, _turn: turn }
}

impl Pictures {
    fn calls(&self) -> usize {
        self.net.calls.load(Ordering::SeqCst)
    }
}

impl Drop for Pictures {
    fn drop(&mut self) {
        image_cache::reset();
        image_cache::set_limits(0, 0);
        image_cache::set_transport(None);
    }
}

/// Delivers completions until the picture leaves Loading; the state it then has.
fn loaded_state(url: &str) -> ImageState {
    let end = Instant::now() + Duration::from_secs(10);
    while image_cache::get(url).state == ImageState::Loading && Instant::now() < end {
        deliver(1);
    }
    image_cache::get(url).state
}

/// Delivers completions until the picture's preview is held.
fn held(url: &str) -> bool {
    let end = Instant::now() + Duration::from_secs(10);
    while image_cache::get(url).preview.is_none() && Instant::now() < end {
        deliver(1);
    }
    image_cache::get(url).preview.is_some()
}

/// Runs the cache's own timers for a while, as the app's message loop does.
fn run_timers(ms: u64) {
    let end = Instant::now() + Duration::from_millis(ms);
    loop {
        let mut msg = MSG::default();
        // SAFETY: this thread's own queue.
        while unsafe { PeekMessageW(&mut msg, None, WM_TIMER, WM_TIMER, PM_REMOVE) }.as_bool() {
            // SAFETY: a message just taken from this thread's queue.
            unsafe { DispatchMessageW(&msg) };
        }
        std::thread::sleep(Duration::from_millis(1));
        if Instant::now() >= end {
            break;
        }
    }
}

fn previews_held(urls: &[&str]) -> usize {
    urls.iter().filter(|u| image_cache::get(u).preview.is_some()).count()
}

#[test]
fn another_hosts_picture_waits_for_the_users_word() {
    let p = start();
    let changes = Arc::new(AtomicUsize::new(0));
    let counted = changes.clone();
    image_cache::watch(0xC0FFEE, move || {
        counted.fetch_add(1, Ordering::SeqCst);
    });
    let info = image_cache::get(OTHER);
    assert_eq!(info.state, ImageState::Ask);
    assert!(!info.host_allowed);
    assert!(info.preview.is_none());
    deliver(50);
    assert_eq!(p.calls(), 0);
    assert!(image_cache::shown(OTHER).is_none());
    assert!(image_cache::bytes(OTHER).is_none());
    image_cache::allow(OTHER);
    assert_eq!(loaded_state(OTHER), ImageState::Ready);
    assert_eq!(p.calls(), 1);
    assert!(changes.load(Ordering::SeqCst) >= 2);
    let info = image_cache::get(OTHER);
    let preview = info.preview.clone().expect("a preview");
    assert_eq!((info.width, info.height, info.bytes), (4, 2, PNG_4X2.len()));
    assert_eq!((info.preview_w, info.preview_h), (4, 2));
    assert_eq!((preview.width, preview.height), (4, 2));
    assert!(image_cache::shown(OTHER).is_some_and(|s| std::rc::Rc::ptr_eq(&s, &preview)));
    assert_eq!(image_cache::bytes(OTHER).as_deref(), Some(PNG_4X2));
    // The host was allowed, not the one address; any other host still waits.
    assert_eq!(image_cache::get("https://cdn.test/b.png").state, ImageState::Loading);
    assert_eq!(loaded_state("https://cdn.test/b.png"), ImageState::Ready);
    assert_eq!(p.calls(), 2);
    assert_eq!(image_cache::get("https://cdn.test.evil.test/b.png").state, ImageState::Ask);
    assert_eq!(image_cache::get("https://cdn.test:8443/b.png").state, ImageState::Ask);
    // Nothing but HTTPS is fetched, asked for or not.
    image_cache::allow("http://plain.test/a.png");
    assert_eq!(image_cache::get("http://plain.test/a.png").state, ImageState::Ask);
    deliver(50);
    assert_eq!(p.calls(), 2);
    // Without saved responses to keep it in, a changed connection forgets the host with the pictures.
    let before = changes.load(Ordering::SeqCst);
    image_cache::reset();
    assert!(changes.load(Ordering::SeqCst) > before);
    assert!(image_cache::shown(OTHER).is_none());
    let info = image_cache::get(OTHER);
    assert_eq!(info.state, ImageState::Ask);
    assert!(!info.host_allowed);
    image_cache::unwatch(0xC0FFEE);
    let before = changes.load(Ordering::SeqCst);
    image_cache::allow(OTHER);
    assert_eq!(loaded_state(OTHER), ImageState::Ready);
    assert_eq!(changes.load(Ordering::SeqCst), before);
}

#[test]
fn an_allowed_host_lasts_as_long_as_the_connections_saved_responses() {
    let p = start();
    let dir = open_saved_responses("pic-hosts");
    assert_eq!(image_cache::get(OTHER).state, ImageState::Ask);
    image_cache::allow(OTHER);
    assert_eq!(loaded_state(OTHER), ImageState::Ready);
    assert_eq!(p.calls(), 1);
    // The pictures go with the app or a reconnection; the host is read back from what the connection saved.
    image_cache::reset();
    assert!(image_cache::shown(OTHER).is_none());
    assert_eq!(image_cache::get(OTHER).state, ImageState::Loading);
    assert_eq!(loaded_state(OTHER), ImageState::Ready);
    assert_eq!(p.calls(), 2);
    assert_eq!(image_cache::get("https://elsewhere.test/a.png").state, ImageState::Ask);
    // Forgetting the connection erases what it saved, and the host with it.
    image_cache::reset();
    if let Some(c) = with_store(|s| s.cache.clone()) {
        c.remove_all();
    }
    let info = image_cache::get(OTHER);
    assert_eq!(info.state, ImageState::Ask);
    assert!(!info.host_allowed);
    deliver(50);
    assert_eq!(p.calls(), 2);
    close_saved_responses(&dir);
}

#[test]
fn the_paired_servers_pictures_load_and_a_failure_is_retried_on_request() {
    let p = start();
    p.net.status.store(503, Ordering::SeqCst);
    assert_eq!(image_cache::get(OWN).state, ImageState::Loading);
    assert_eq!(loaded_state(OWN), ImageState::Failed);
    assert_eq!(p.calls(), 1);
    let info = image_cache::get(OWN);
    assert!(info.error.as_deref().is_some_and(|e| !e.is_empty()));
    assert!(info.preview.is_none());
    // A failed picture is not fetched again by a layout asking for it.
    deliver(50);
    assert_eq!(image_cache::get(OWN).state, ImageState::Failed);
    assert_eq!(p.calls(), 1);
    p.net.status.store(200, Ordering::SeqCst);
    image_cache::retry(OWN);
    assert_eq!(loaded_state(OWN), ImageState::Ready);
    assert_eq!(p.calls(), 2);
    image_cache::retry(OWN);
    image_cache::retry_failed();
    deliver(50);
    assert_eq!(p.calls(), 2);
    // Reading a screen again retries every picture that failed, and only those.
    p.net.status.store(404, Ordering::SeqCst);
    assert_eq!(loaded_state("https://example.com/files/ab/one.png"), ImageState::Failed);
    assert_eq!(loaded_state("https://example.com/files/ab/two.png"), ImageState::Failed);
    assert_eq!(p.calls(), 4);
    p.net.status.store(200, Ordering::SeqCst);
    image_cache::retry_failed();
    assert_eq!(loaded_state("https://example.com/files/ab/one.png"), ImageState::Ready);
    assert_eq!(loaded_state("https://example.com/files/ab/two.png"), ImageState::Ready);
    assert_eq!(p.calls(), 6);
    assert_eq!(image_cache::get("https://example.com.evil.test/files/ab/shot.png").state, ImageState::Ask);
    deliver(50);
    assert_eq!(p.calls(), 6);
}

#[test]
fn pictures_out_of_view_give_way_and_come_back_when_shown() {
    const A: &str = "https://example.com/files/ab/a.png";
    const B: &str = "https://example.com/files/ab/b.png";
    const C: &str = "https://example.com/files/ab/c.png";
    let p = start();
    // Room for two of these files with their previews, and nothing counts as in view but the picture that just arrived.
    image_cache::set_limits(300, 0);
    assert_eq!(loaded_state(A), ImageState::Ready);
    assert_eq!(loaded_state(B), ImageState::Ready);
    assert!(image_cache::get(A).preview.is_some());
    assert!(image_cache::get(B).preview.is_some());
    assert_eq!(loaded_state(C), ImageState::Ready);
    assert_eq!(p.calls(), 3);
    // The first gave way: a layout still has its size, and nothing holds its pixels or its file.
    let info = image_cache::get(A);
    assert_eq!(info.state, ImageState::Ready);
    assert!(info.preview.is_none());
    assert_eq!((info.preview_w, info.preview_h, info.width, info.bytes), (4, 2, 4, 0));
    assert!(image_cache::bytes(A).is_none());
    assert!(image_cache::get(B).preview.is_some());
    assert!(image_cache::get(C).preview.is_some());
    // Asking for it in a layout fetches nothing; painting it does, once, and the one longest unseen gives way for it.
    deliver(50);
    assert_eq!(p.calls(), 3);
    assert!(image_cache::shown(A).is_none());
    assert!(image_cache::shown(A).is_none());
    assert_eq!(image_cache::get(A).state, ImageState::Ready);
    assert!(held(A));
    assert_eq!(p.calls(), 4);
    assert!(image_cache::shown(A).is_some());
    assert!(image_cache::get(B).preview.is_none());
    assert!(image_cache::get(C).preview.is_some());
}

#[test]
fn a_burst_of_arrivals_gives_way_once_it_leaves_the_view() {
    const URLS: [&str; 3] = ["https://example.com/files/ab/a.png", "https://example.com/files/ab/b.png", "https://example.com/files/ab/c.png"];
    let p = start();
    // Room for two, and a picture counts as in view for a moment after it arrives: a layout asks for all three at once.
    image_cache::set_limits(300, 200);
    let hold = Arc::new(Event::new());
    *p.net.hold.lock().unwrap() = Some(hold.clone());
    for u in URLS {
        assert_eq!(image_cache::get(u).state, ImageState::Loading);
    }
    let end = Instant::now() + Duration::from_secs(10);
    while p.calls() < 3 && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(1));
    }
    hold.set();
    for u in URLS {
        assert_eq!(loaded_state(u), ImageState::Ready);
    }
    // Nothing paints or arrives after the burst; the cache still comes back within its budget once the moment passes.
    let end = Instant::now() + Duration::from_secs(10);
    while previews_held(&URLS) > 2 && Instant::now() < end {
        run_timers(1);
    }
    assert_eq!(previews_held(&URLS), 2);
    run_timers(300);
    assert_eq!(previews_held(&URLS), 2);
    assert_eq!(p.calls(), 3);
}

#[test]
fn a_download_under_way_is_dropped_when_the_connection_goes() {
    let p = start();
    let hold = Arc::new(Event::new());
    *p.net.hold.lock().unwrap() = Some(hold.clone());
    assert_eq!(image_cache::get(OWN).state, ImageState::Loading);
    let end = Instant::now() + Duration::from_secs(10);
    while p.calls() == 0 && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(1));
    }
    image_cache::reset();
    hold.set();
    deliver(300);
    assert_eq!(p.calls(), 1);
    assert!(image_cache::shown(OWN).is_none());
    assert_eq!(loaded_state(OWN), ImageState::Ready);
    assert_eq!(p.calls(), 2);
}

fn item_with_action(doc: &Doc, action: i32) -> Option<usize> {
    doc.items.iter().position(|i| i.action == action)
}

/// The viewer's page has one thing to click: the picture.
fn clickable_item(doc: &Doc) -> Option<usize> {
    doc.items.iter().position(|i| i.action != 0)
}

fn url_of(screen: &ScreenRef, arg: isize) -> Option<String> {
    screen.with_as(|s: &mut ConversationScreen, _| s.picture_url(arg)).flatten()
}

#[test]
fn a_replys_pictures_follow_it_and_open_in_the_viewer() {
    let mut p = start();
    with_store(|s| s.routes = vec![route("GET", "/sessions/{sessionId}", "read")]);
    let dir = open_saved_responses("pic-reply");
    let screen = conversation::new(&session(r#"{"id":"pictures","status":"idle"}"#));
    let pane = p.f.mount(&screen);
    screen.with(|s, cx| s.visible(cx, true));
    p.f.state().read_response = Some(
        r#"{"session":{"id":"pictures","status":"idle"},"events":[{"seq":1,"kind":"text","text":"Done: [shot.png](<https://example.com/files/ab/shot.png>) beside ![theirs](https://cdn.test/a.png) and `![code](https://example.com/files/ab/code.png)`"}]}"#.into(),
    );
    screen.with_as(|s: &mut ConversationScreen, cx| s.refresh(cx, false));
    p.f.pump(1);
    let doc = draw(&screen);
    // The paired server's picture is on its way; the other host's waits to be asked for, and code is no picture.
    assert!(item_with_action(&doc, ACT_PICTURE_OPEN).is_none());
    let ask = item_with_action(&doc, ACT_PICTURE_ALLOW).expect("the other host asks");
    assert_eq!(url_of(&screen, doc.items[ask].arg).as_deref(), Some(OTHER));
    assert_eq!(loaded_state(OWN), ImageState::Ready);
    assert_eq!(p.calls(), 1);
    let doc = draw(&screen);
    let open = item_with_action(&doc, ACT_PICTURE_OPEN).expect("the picture opens");
    assert!(item_with_action(&doc, ACT_PICTURE_ALLOW).expect("still asks") > open);
    assert_eq!(url_of(&screen, doc.items[open].arg).as_deref(), Some(OWN));
    crate::testing::action(&screen, ACT_PICTURE_OPEN, doc.items[open].arg);
    let viewer = pane.top().expect("a viewer");
    assert_ne!(viewer, screen);
    assert_eq!(viewer.id(), Some("image:https://example.com/files/ab/shot.png"));
    let end = Instant::now() + Duration::from_secs(10);
    let mut shown = None;
    while shown.is_none() && Instant::now() < end {
        deliver(1);
        shown = clickable_item(&draw(&viewer));
    }
    // The whole picture at its own size, which the pane has room for; a zoom step is a quarter more.
    let page = draw(&viewer);
    let i = shown.expect("the picture shows");
    assert_eq!((page.items[i].rc.right - page.items[i].rc.left, page.items[i].rc.bottom - page.items[i].rc.top), (4, 2));
    assert!(viewer.with(|s, cx| s.key(cx, 0x6B, false, false)).unwrap());
    let page = draw(&viewer);
    let i = clickable_item(&page).unwrap();
    assert_eq!(page.items[i].rc.right - page.items[i].rc.left, 5);
    assert!(viewer.with(|s, cx| s.key(cx, u32::from(b'0'), false, false)).unwrap());
    let page = draw(&viewer);
    let i = clickable_item(&page).unwrap();
    assert_eq!(page.items[i].rc.right - page.items[i].rc.left, 4);
    let mut header = HeaderInfo::default();
    viewer.with(|s, cx| s.header(cx, &mut header));
    assert_eq!(header.title, "shot.png");
    pane.set_root(None);
    // Asking for the other host's picture fetches it, and the conversation shows it at its next layout.
    screen.set_pane(Some(&pane));
    let doc = draw(&screen);
    let ask = item_with_action(&doc, ACT_PICTURE_ALLOW).expect("the other host asks");
    crate::testing::action(&screen, ACT_PICTURE_ALLOW, doc.items[ask].arg);
    assert_eq!(loaded_state(OTHER), ImageState::Ready);
    assert_eq!(p.calls(), 2);
    assert!(item_with_action(&draw(&screen), ACT_PICTURE_ALLOW).is_none());
    screen.destroy();
    close_saved_responses(&dir);
    drop(p);
}

#[test]
fn a_replys_video_shows_a_tile_that_plays_it_in_the_app() {
    let mut p = start();
    with_store(|s| s.routes = vec![route("GET", "/sessions/{sessionId}", "read")]);
    let dir = open_saved_responses("video-reply");
    let screen = conversation::new(&session(r#"{"id":"videos","status":"idle"}"#));
    let pane = p.f.mount(&screen);
    screen.with(|s, cx| s.visible(cx, true));
    p.f.state().read_response = Some(
        r#"{"session":{"id":"videos","status":"idle"},"events":[{"seq":1,"kind":"text","text":"Here is the video (3 min 11 s):\nhttps://cdn.test/session-files/ab/run.mp4"}]}"#.into(),
    );
    screen.with_as(|s: &mut ConversationScreen, cx| s.refresh(cx, false));
    p.f.pump(1);
    let doc = draw(&screen);
    // A video is offered to play, never fetched as a picture nor asked for.
    let play = item_with_action(&doc, ACT_VIDEO_OPEN).expect("the video tile");
    assert!(item_with_action(&doc, ACT_PICTURE_ALLOW).is_none());
    assert_eq!(p.calls(), 0);
    assert_eq!(url_of(&screen, doc.items[play].arg).as_deref(), Some("https://cdn.test/session-files/ab/run.mp4"));
    assert!(doc.items[play].text.as_deref().is_some_and(|t| t.contains("Click to play")));
    crate::testing::action(&screen, ACT_VIDEO_OPEN, doc.items[play].arg);
    let player = pane.top().expect("a player");
    assert_ne!(player, screen);
    assert_eq!(player.id(), Some("video:https://cdn.test/session-files/ab/run.mp4"));
    let mut header = HeaderInfo::default();
    player.with(|s, cx| s.header(cx, &mut header));
    assert_eq!(header.title, "run.mp4");
    pane.set_root(None);
    screen.destroy();
    close_saved_responses(&dir);
    drop(p);
}
