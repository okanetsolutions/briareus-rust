//! Port of tests/app_attach_tests.c, tests/app_attach_initial_tests.c, tests/app_attach_read_probe_tests.c and their
//! tests/attachment_fixture.h: real temporary files and a fake upload transport; no server, token storage or large
//! transport copies.

use crate::attach::{AttachFile, Attacher, CHUNK, attach_file_read, read_chunks};
use crate::attach_list::{self, AttachList};
use crate::screens::conversation::{self, ConversationScreen};
use crate::screens::new_session::{self, NewSessionScreen};
use crate::screens::{ScreenRef, WeakScreen};
use crate::store::{self, with_store};
use crate::testing::{FixtureTransport, ScreenFixture};
use briareus_core::api::{TransportRequest, TransportResponse};
use briareus_core::json::Json;
use briareus_core::models::{Project, Route, Session};
use std::cell::RefCell;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};

pub(crate) fn route(method: &str, path: &str, access: &str) -> Route {
    Route { method: method.into(), path: path.into(), access: access.into() }
}

fn attachment_routes() -> Vec<Route> {
    vec![route("POST", "/uploads", "manage"), route("POST", "/sessions", "manage"), route("POST", "/sessions/{id}/messages", "manage")]
}

/// What the uploads saw (C `UploadFixture`).
#[derive(Default)]
struct Uploads {
    calls: AtomicUsize,
    block_first: AtomicBool,
    sizes: Mutex<Vec<usize>>,
    first: Mutex<Vec<u8>>,
}

struct UploadFixture {
    f: ScreenFixture,
    up: Arc<Uploads>,
}

/// The fixture with an upload transport in front of the screen fixture's own (C `init`).
fn init() -> UploadFixture {
    let f = ScreenFixture::new(attachment_routes());
    let up = Arc::new(Uploads::default());
    let seen = up.clone();
    f.wrap_transport(move |t: &FixtureTransport, r: &TransportRequest<'_>| -> Result<TransportResponse, Option<String>> {
        if !r.url.contains("/uploads?name=") {
            return t.round_trip(r);
        }
        assert_eq!(r.method, "POST");
        let index = seen.calls.fetch_add(1, Ordering::SeqCst);
        seen.sizes.lock().unwrap().push(r.body.len());
        seen.first.lock().unwrap().push(r.body.first().copied().unwrap_or(0));
        if index == 0 && seen.block_first.load(Ordering::SeqCst) {
            t.entered.set();
            assert!(t.resume.wait(10000));
        }
        Ok(TransportResponse {
            status: 201,
            content_type: Some("application/json".into()),
            retry_after: None,
            body: format!("{{\"file\":{{\"id\":\"file-{}\"}}}}", index + 1).into_bytes(),
        })
    });
    UploadFixture { f, up }
}

impl UploadFixture {
    fn calls(&self) -> usize {
        self.up.calls.load(Ordering::SeqCst)
    }
}

/// Runs completions until `done` holds (the C pumped one message of a kind); fails after 10 s.
#[track_caller]
pub(crate) fn pump_until(mut done: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(10);
    loop {
        store::dispatch();
        if done() {
            return;
        }
        assert!(Instant::now() < end, "timed out waiting");
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// Runs completions for a while.
pub(crate) fn deliver(ms: u64) {
    let end = Instant::now() + Duration::from_millis(ms);
    while Instant::now() < end {
        store::dispatch();
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// A fresh temporary file (C `temp`).
pub(crate) fn temp() -> PathBuf {
    static N: AtomicUsize = AtomicUsize::new(0);
    let n = N.fetch_add(1, Ordering::SeqCst);
    let path = std::env::temp_dir().join(format!("att-{}-{n}-{}.tmp", std::process::id(), Instant::now().elapsed().as_nanos()));
    std::fs::write(&path, b"").unwrap();
    path
}
fn write_file(path: &Path, bytes: &str) {
    std::fs::write(path, bytes).unwrap();
}
fn resize_file(path: &Path, len: u64) {
    std::fs::OpenOptions::new().write(true).open(path).unwrap().set_len(len).unwrap();
}

type Selection = Rc<RefCell<Option<(Vec<AttachFile>, Option<String>)>>>;
fn selector() -> (Selection, Attacher) {
    let got: Selection = Rc::new(RefCell::new(None));
    let keep = got.clone();
    let a = Attacher::new(move |files, error| *keep.borrow_mut() = Some((files, error)));
    (got, a)
}

fn check_selection_and_read_with_writer(delete_access: bool) {
    let _f = init();
    let path = temp();
    // A writer keeps the file open while it is attached.
    let mut open = std::fs::OpenOptions::new();
    open.write(true);
    if delete_access {
        use std::os::windows::fs::OpenOptionsExt;
        open.access_mode(0x4000_0000 | 0x0001_0000).share_mode(7);
    }
    let mut writer = open.open(&path).unwrap();
    std::io::Write::write_all(&mut writer, b"saved").unwrap();
    writer.sync_all().unwrap();
    let (got, a) = selector();
    a.from_paths(std::slice::from_ref(&path));
    pump_until(|| got.borrow().is_some());
    assert!(!a.pending());
    let (mut files, error) = got.borrow_mut().take().unwrap();
    assert!(error.is_none());
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].len, 5);
    assert!(files[0].bytes.is_none());
    let stop = AtomicBool::new(false);
    assert!(attach_file_read(&mut files[0], &stop).is_none());
    assert_eq!(files[0].len, 5);
    assert_eq!(files[0].bytes.as_deref(), Some(&b"saved"[..]));
    drop(writer);
    let _ = std::fs::remove_file(&path);
}

#[test]
fn attachment_selection_and_read_allow_an_open_writer() {
    check_selection_and_read_with_writer(false);
    check_selection_and_read_with_writer(true);
}

#[test]
fn attachment_metadata_boundary_and_grouped_refusals() {
    let f = init();
    let paths: Vec<PathBuf> = (0..4).map(|_| temp()).collect();
    resize_file(&paths[0], 524_288_000);
    resize_file(&paths[1], 524_288_001);
    std::fs::remove_file(&paths[3]).unwrap();
    std::fs::create_dir(&paths[3]).unwrap();
    let (got, a) = selector();
    a.from_paths(&paths);
    assert!(a.pending());
    pump_until(|| got.borrow().is_some());
    assert!(!a.pending());
    let (files, error) = got.borrow_mut().take().unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].len, 524_288_000);
    assert!(files[0].bytes.is_none());
    let error = error.expect("refusals");
    assert_eq!(error.lines().count(), 3);
    assert_eq!(f.calls(), 0);
    for p in &paths[..3] {
        let _ = std::fs::remove_file(p);
    }
    let _ = std::fs::remove_dir(&paths[3]);
}

#[test]
fn attachment_selections_serialize_and_read_current_bytes() {
    let f = init();
    f.up.block_first.store(true, Ordering::SeqCst);
    let l = AttachList::new(WeakScreen::default(), "message");
    let paths: Vec<PathBuf> = (0..3).map(|_| temp()).collect();
    for p in &paths {
        write_file(p, "a");
    }
    l.paths(&paths[..2]);
    assert!(l.uploading());
    assert!(l.ids().is_none());
    pump_until(|| l.count() == 2);
    pump_until(|| f.f.entered().is_set());
    // A second selection joins the same queue. The second file must still be unread.
    l.paths(&paths[2..]);
    pump_until(|| l.count() == 3);
    assert_eq!(f.calls(), 1);
    write_file(&paths[1], "changed");
    l.remove(2);
    f.f.resume().set();
    pump_until(|| !l.uploading());
    assert_eq!(f.calls(), 2);
    assert_eq!(*f.up.sizes.lock().unwrap(), vec![1, 7]);
    assert_eq!(f.up.first.lock().unwrap()[1], b'c');
    assert_eq!(l.item_size(1), 7);
    let ids = l.ids().expect("ids");
    assert_eq!(ids.count(), 2);
    assert_eq!(ids.at(1).str(), Some("file-2"));
    l.sent(&ids);
    assert_eq!(l.count(), 0);
    l.free();
    for p in &paths {
        let _ = std::fs::remove_file(p);
    }
}

#[test]
fn removed_active_and_queued_attachment_chips_never_return() {
    let f = init();
    f.up.block_first.store(true, Ordering::SeqCst);
    let l = AttachList::new(WeakScreen::default(), "start_session");
    let paths: Vec<PathBuf> = (0..3).map(|_| temp()).collect();
    for p in &paths {
        write_file(p, "x");
    }
    l.paths(&paths[..2]);
    pump_until(|| f.f.entered().is_set());
    l.remove(0);
    l.remove(0);
    l.paths(&paths[2..]);
    pump_until(|| l.count() == 1);
    assert_eq!(f.calls(), 1);
    assert!(l.uploading());
    f.f.resume().set();
    pump_until(|| !l.uploading());
    let ids = l.ids().expect("ids");
    assert_eq!(ids.count(), 1);
    assert_eq!(ids.at(0).str(), Some("file-2"));
    assert_eq!(f.calls(), 2);
    l.free();
    for p in &paths {
        let _ = std::fs::remove_file(p);
    }
}

#[test]
fn attachment_cancellation_at_each_worker_boundary() {
    for stage in 0..3 {
        let f = init();
        f.up.block_first.store(true, Ordering::SeqCst);
        let l = AttachList::new(WeakScreen::default(), "message");
        let path = temp();
        write_file(&path, "x");
        l.paths(std::slice::from_ref(&path));
        if stage > 0 {
            pump_until(|| l.count() == 1);
        }
        if stage > 1 {
            pump_until(|| f.f.entered().is_set());
        }
        l.free();
        if stage < 2 {
            deliver(100);
        } else {
            f.f.resume().set();
            f.f.pump(1);
        }
        assert_eq!(f.calls(), if stage == 2 { 1 } else { 0 });
        let _ = std::fs::remove_file(&path);
    }
}

#[test]
fn attachments_clear_on_scope_account_and_endpoint_changes() {
    for reason in 0..4 {
        let f = init();
        f.up.block_first.store(true, Ordering::SeqCst);
        let l = AttachList::new(WeakScreen::default(), "start_session");
        l.scope(Some("o/old"));
        let paths: Vec<PathBuf> = (0..2).map(|_| temp()).collect();
        for p in &paths {
            write_file(p, "x");
        }
        l.paths(&paths);
        pump_until(|| f.f.entered().is_set());
        let client = with_store(|s| s.client.clone());
        match reason {
            0 => l.scope(Some("o/new")),
            1 => {
                attach_list::attach_lists_disconnect();
                with_store(|s| s.client = None);
            }
            2 => with_store(|s| s.client = None),
            _ => with_store(|s| s.device.id = "replaced-device".into()),
        }
        assert_eq!(l.count(), 0);
        assert!(l.ids().is_none());
        f.f.resume().set();
        f.f.pump(1);
        assert_eq!(l.count(), 0);
        assert_eq!(f.calls(), 1);
        with_store(|s| s.client = client);
        l.free();
        for p in &paths {
            let _ = std::fs::remove_file(p);
        }
    }
}

#[test]
fn queued_reads_revalidate_file_kind_and_size() {
    let path = temp();
    write_file(&path, "old");
    let mut file = AttachFile { name: "file".into(), path: Some(path.clone()), len: 3, ..Default::default() };
    let stop = AtomicBool::new(false);
    write_file(&path, "current");
    assert!(attach_file_read(&mut file, &stop).is_none());
    assert_eq!(file.len, 7);
    assert_eq!(file.bytes.take().as_deref(), Some(&b"current"[..]));
    write_file(&path, "s");
    assert!(attach_file_read(&mut file, &stop).is_none());
    assert_eq!(file.len, 1);
    file.bytes = None;
    resize_file(&path, 524_288_001);
    assert!(attach_file_read(&mut file, &stop).is_some());
    assert!(file.bytes.is_none());
    resize_file(&path, 0);
    assert!(attach_file_read(&mut file, &stop).is_some());
    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(&path).unwrap();
    assert!(attach_file_read(&mut file, &stop).is_some());
    std::fs::remove_dir(&path).unwrap();
    assert!(attach_file_read(&mut file, &stop).is_some());
    stop.store(true, Ordering::SeqCst);
    assert!(attach_file_read(&mut file, &stop).is_none());
    assert!(file.bytes.is_none());
}

#[test]
fn pasted_image_encoding_keeps_png_support() {
    let mut image = AttachFile { name: "pasted.png".into(), width: 1, height: 1, pixels: Some(vec![0, 0, 0, 255]), ..Default::default() };
    let stop = AtomicBool::new(false);
    // SAFETY: balanced below.
    let co = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    assert!(attach_file_read(&mut image, &stop).is_none());
    assert!(image.len > 8);
    assert!(image.pixels.is_none());
    assert_eq!(&image.bytes.as_deref().unwrap()[..8], &[137, 80, 78, 71, 13, 10, 26, 10]);
    if co.is_ok() {
        // SAFETY: undoes the CoInitializeEx above.
        unsafe { CoUninitialize() };
    }
}

fn session(json: &str) -> Session {
    Session::parse(&Json::parse_str(json).unwrap()).unwrap()
}

#[test]
fn conversation_gates_pending_attachment_selection() {
    let mut f = init();
    let path = temp();
    write_file(&path, "file");
    let screen = conversation::new(&session(r#"{"id":"s1","repo":"o/r","status":"idle"}"#));
    f.f.mount(&screen);
    screen.with(|s, cx| s.visible(cx, true));
    let with = |g: &mut dyn FnMut(&mut ConversationScreen, &crate::screens::Cx)| screen.with_as(|s: &mut ConversationScreen, cx| g(s, cx)).unwrap();
    with(&mut |s, cx| {
        s.set_composer_text(cx, "hello");
        assert!(s.can_message());
        s.files.paths(std::slice::from_ref(&path));
        s.send_message(cx);
        assert!(!s.busy);
    });
    let files = with_conv(&screen, |s| s.files.clone());
    pump_until(|| files.count() == 1);
    with(&mut |s, cx| {
        s.send_message(cx);
        assert!(!s.busy);
    });
    pump_until(|| !files.uploading());
    assert_eq!(f.calls(), 1);
    with(&mut |s, cx| {
        s.send_message(cx);
        assert!(s.busy);
        assert!(store::is_pending(&s.req_mutate));
        let args = s.mutate_args.clone().unwrap();
        assert_eq!(args.get("attachments").at(0).str(), Some("file-1"));
        assert_eq!(args.get("sessionId").str(), Some("s1"));
    });
    screen.destroy();
    f.f.pump(1);
    assert_eq!(f.f.writes(), 1);
    let _ = std::fs::remove_file(&path);
}

fn with_conv<R>(screen: &ScreenRef, g: impl FnOnce(&mut ConversationScreen) -> R) -> R {
    screen.with_as(|s: &mut ConversationScreen, _| g(s)).unwrap()
}

// MARK: - app_attach_initial_tests.c

fn project(repo: &str) -> Project {
    Project { repo: repo.into(), ..Default::default() }
}

#[test]
fn initial_prompt_gates_selection_and_clears_changed_projects() {
    let mut f = init();
    let path = temp();
    write_file(&path, "file");
    let projects = [project("o/first"), project("o/next")];
    let screen = new_session::new(None, &projects);
    f.f.mount(&screen);
    screen.with(|s, cx| s.visible(cx, true));
    let ns = |g: &mut dyn FnMut(&mut NewSessionScreen, &crate::screens::Cx)| screen.with_as(|s: &mut NewSessionScreen, cx| g(s, cx)).unwrap();
    let files = screen.with_as(|s: &mut NewSessionScreen, _| s.files.clone()).unwrap();
    ns(&mut |s, cx| {
        s.load_choices(cx);
        s.files.paths(std::slice::from_ref(&path));
        assert!(!s.can_start());
        s.start(cx);
        assert!(!s.busy);
    });
    pump_until(|| files.count() == 1);
    ns(&mut |s, _| assert!(!s.can_start()));
    pump_until(|| !files.uploading());
    ns(&mut |s, cx| {
        assert!(s.can_start());
        s.start(cx);
        assert!(s.busy);
        assert!(store::is_pending(&s.req_start));
        let args = s.start_args.clone().unwrap();
        assert_eq!(args.get("attachments").at(0).str(), Some("file-1"));
        assert_eq!(args.get("repo").str(), Some("o/first"));
        s.req_start = None;
    });
    assert_eq!(f.calls(), 1);
    f.f.pump(1);
    assert_eq!(f.f.writes(), 1);
    ns(&mut |s, cx| {
        s.busy = false;
        s.chosen = 1;
        s.load_choices(cx);
        assert_eq!(s.files.count(), 0);
        assert!(!s.can_start());
        s.files.paths(std::slice::from_ref(&path));
        s.chosen = 0;
        s.load_choices(cx);
    });
    deliver(100);
    assert_eq!(files.count(), 0);
    assert_eq!(f.calls(), 1);
    screen.destroy();
    let _ = std::fs::remove_file(&path);
}

#[test]
fn uncertain_session_start_keeps_the_draft_until_the_project_conversations_are_read() {
    let mut f = ScreenFixture::new(vec![route("POST", "/sessions", "manage"), route("GET", "/sessions", "read")]);
    let screen = new_session::new(None, &[project("o/first"), project("o/next")]);
    f.mount(&screen);
    screen.with(|s, cx| s.visible(cx, true));
    let start = || screen.with_as(|s: &mut NewSessionScreen, cx| s.start(cx)).unwrap();
    let draft = || screen.with_as(|s: &mut NewSessionScreen, _| s.composer_text()).unwrap();
    let can_start = || screen.with_as(|s: &mut NewSessionScreen, _| s.can_start()).unwrap();

    // A successful HTTP status without a session is also an uncertain start.
    f.state().write_response = Some("{}".into());
    screen.with_as(|s: &mut NewSessionScreen, cx| s.set_composer_text(cx, "Keep this prompt"));
    start();
    f.pump(1);
    assert_eq!(draft(), "Keep this prompt");
    assert!(!can_start());
    start();

    f.state().read_response = Some("{}".into());
    crate::testing::click(&screen, "Refresh and check outcome");
    assert!(!can_start());
    f.pump(1);
    assert!(!can_start());
    assert_eq!(f.writes(), 1);

    f.state().read_response = Some(r#"{"sessions":[
        {"id":"s1","repo":"o/first","status":"idle","title":"An existing conversation"},
        {"id":"s2","repo":"o/next","status":"idle","title":"Other project"}
    ]}"#.into());
    crate::testing::click(&screen, "Refresh and check outcome");
    f.pump(1);
    let doc = crate::testing::draw(&screen);
    assert!(crate::testing::find(&doc, "An existing conversation").is_some());
    assert!(crate::testing::find(&doc, "Other project").is_none());
    assert_eq!(draft(), "Keep this prompt");
    assert!(can_start());
    start();
    f.pump(1);
    assert_eq!(f.writes(), 2);
    screen.destroy();
}

#[test]
fn uncertain_start_allows_a_different_project_when_sessions_cannot_be_read() {
    for can_check in [false, true] {
        let mut routes = vec![route("POST", "/sessions", "manage")];
        if can_check {
            routes.push(route("GET", "/sessions", "read"));
        }
        let mut f = ScreenFixture::new(routes);
        f.set_permission("manage");
        let projects = [project("o/first"), project("o/next")];
        let screen = new_session::new(Some(&projects[0]), &projects);
        f.mount(&screen);
        screen.with(|s, cx| s.visible(cx, true));
        f.state().write_status = 503;
        screen.with_as(|s: &mut NewSessionScreen, cx| {
            s.set_composer_text(cx, "Keep this prompt");
            s.start(cx);
        }).unwrap();
        f.pump(1);
        screen.with_as(|s: &mut NewSessionScreen, _| {
            assert!(s.uncertain);
            assert!(!s.can_start());
        }).unwrap();

        let fresh = new_session::new(Some(&projects[1]), &projects);
        fresh.with(|fresh, _| screen.with(|s, cx| s.adopt(cx, fresh)).unwrap()).unwrap();
        fresh.destroy();
        screen.with_as(|s: &mut NewSessionScreen, _| {
            let expected = if can_check { "o/first" } else { "o/next" };
            assert_eq!(s.project().unwrap().repo, expected);
            assert_eq!(s.composer_text(), "Keep this prompt");
            assert_eq!(s.can_start(), !can_check);
        }).unwrap();
        assert_eq!(f.reads(), 0);
        assert_eq!(f.writes(), 1);
        screen.destroy();
    }
}

// MARK: - app_attach_read_probe_tests.c

#[test]
fn attachment_count_limit_counts_reserved_chips_with_grouped_feedback() {
    let f = init();
    f.up.block_first.store(true, Ordering::SeqCst);
    let notices: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
    let seen = notices.clone();
    attach_list::set_alert_hook(Some(Rc::new(move |_t: &str, m: &str| seen.borrow_mut().push(m.to_string()))));
    let l = AttachList::new(WeakScreen::default(), "message");
    let (path, empty) = (temp(), temp());
    write_file(&path, "x");
    let mut paths = vec![path.clone(); 11];
    paths.push(empty.clone());
    l.paths(&paths);
    pump_until(|| !notices.borrow().is_empty());
    assert_eq!(l.count(), 10);
    assert!(l.uploading());
    assert_eq!(notices.borrow().len(), 1);
    assert_eq!(notices.borrow()[0].lines().count(), 2);
    pump_until(|| f.f.entered().is_set());
    l.paths(&paths[..1]);
    pump_until(|| notices.borrow().len() == 2);
    assert_eq!(l.count(), 10);
    assert_eq!(f.calls(), 1);
    assert_eq!(notices.borrow()[1].lines().count(), 1);
    l.free();
    f.f.resume().set();
    f.f.pump(1);
    attach_list::set_alert_hook(None);
    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_file(&empty);
}

/// A reader that counts its reads and sets `stop` after the first, as the C's observed ReadFile.
struct Observed<'a> {
    inner: std::fs::File,
    reads: usize,
    largest: usize,
    stop_after: Option<&'a AtomicBool>,
}
impl Read for Observed<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.reads += 1;
        self.largest = self.largest.max(buf.len());
        let n = self.inner.read(buf);
        if let Some(stop) = self.stop_after {
            stop.store(true, Ordering::SeqCst);
        }
        n
    }
}

#[test]
fn attachment_reads_bounded_chunks_and_stop_during_read() {
    let path = temp();
    resize_file(&path, 1024 * 1024 + 7);
    let len = 1024 * 1024 + 7;
    let stop = AtomicBool::new(false);
    let mut r = Observed { inner: std::fs::File::open(&path).unwrap(), reads: 0, largest: 0, stop_after: Some(&stop) };
    assert!(read_chunks(&mut r, len, &stop).is_none());
    assert_eq!((r.reads, r.largest), (1, CHUNK));
    stop.store(false, Ordering::SeqCst);
    let mut r = Observed { inner: std::fs::File::open(&path).unwrap(), reads: 0, largest: 0, stop_after: None };
    let bytes = read_chunks(&mut r, len, &stop).expect("the whole file");
    assert_eq!(bytes.len(), 1_048_583);
    assert_eq!((r.reads, r.largest), (2, CHUNK));
    let mut file = AttachFile { name: "chunks".into(), path: Some(path.clone()), ..Default::default() };
    assert!(attach_file_read(&mut file, &stop).is_none());
    assert_eq!(file.len, 1_048_583);
    let _ = std::fs::remove_file(&path);
}

// Skipped: "failed attachment worker survives modal owner retirement" makes `async_try_run` fail to start a worker,
// which the Rust store cannot be made to do.

#[test]
fn attachment_picker_discards_results_after_context_replacement() {
    for change in 0..4 {
        let f = ScreenFixture::new(vec![route("POST", "/uploads", "manage"), route("POST", "/sessions", "manage")]);
        let alerts = Rc::new(RefCell::new(0));
        let seen = alerts.clone();
        attach_list::set_alert_hook(Some(Rc::new(move |_: &str, _: &str| *seen.borrow_mut() += 1)));
        let owner = AttachList::new(WeakScreen::default(), "start_session");
        let target = owner.clone();
        let client = f.client.clone();
        attach_list::set_picker_hook(Some(Rc::new(move || {
            match change {
                3 => return None,
                0 => target.free(),
                1 => target.scope(Some("o/replacement")),
                _ => with_store(|s| s.client = None),
            }
            Some("must-not-be-selected\0\0".encode_utf16().collect())
        })));
        owner.pick();
        deliver(50);
        assert_eq!(*alerts.borrow(), 0);
        assert_eq!(f.writes(), 0);
        with_store(|s| s.client = Some(client.clone()));
        assert_eq!(owner.count(), 0);
        owner.free();
        attach_list::set_picker_hook(None);
        attach_list::set_alert_hook(None);
    }
}
