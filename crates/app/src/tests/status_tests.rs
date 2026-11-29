//! Port of tests/app_status_tests.c: Status's cards, replies, polling, uncertainty interlock, layout and native reply
//! boxes, and the pull requests waiting on a person.

use crate::detached;
use crate::doc::{Doc, Item};
use crate::pane::Pane;
use crate::screens::status::internal::*;
use crate::screens::status::{self, StatusScreen};
use crate::screens::{Cx, HeaderInfo, Screen, ScreenRef};
use crate::session_cache;
use crate::store::{self, with_store};
use crate::testing::{self, Event, FIXTURE_TOKEN, ScreenFixture};
use crate::theme::{FontId, font, px, theme_dpi, theme_set_dpi};
use briareus_core::api::{ApiClient, ServerAddress, TransportRequest, TransportResponse};
use briareus_core::json::Json;
use briareus_core::models::{Route, Transcript};
use briareus_core::pull_attention::{PullAttentionKind, pull_attention_kind_title};
use briareus_core::session_overview::transcript_pending_question;
use briareus_core::strutil::utf8_to_wide;
use std::cell::Cell;
use std::os::windows::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetFocus, SetFocus, VK_ESCAPE, VK_F5, VK_RETURN, VK_TAB};
use windows::Win32::UI::WindowsAndMessaging::{
    DestroyWindow, GA_ROOT, GW_HWNDPREV, GetAncestor, GetWindow, GetWindowRect, GetWindowTextW, SendMessageW, SetWindowTextW,
    WM_CHAR, WM_GETFONT, WM_KEYDOWN,
};
use windows::core::PCWSTR;

const LISTS: &str = r#"[{"id":"wait","repo":"one/repo","status":"idle","awaitingAnswer":true},{"id":"held","repo":"one/repo","status":"idle","reviewTriage":{"findings":[]}},{"id":"work","repo":"one/repo","status":"running"},{"id":"child","repo":"one/repo","parentId":"work","status":"idle","awaitingAnswer":true},{"id":"other","repo":"hidden/repo","status":"idle","awaitingAnswer":true}]"#;
const QUESTION: &str = r#"{"session":{"id":"wait","repo":"one/repo","status":"idle","awaitingAnswer":true},"events":[{"seq":1,"kind":"ask","question":"Which fixture?","options":[{"label":"First fixture"},{"label":"Second fixture"}]}]}"#;
const TWO_WAITING: &str = r#"[{"id":"wait","repo":"one/repo","status":"idle","awaitingAnswer":true},{"id":"later","repo":"one/repo","status":"idle","awaitingAnswer":true}]"#;

fn routes(count: usize) -> Vec<Route> {
    let r = |m: &str, p: &str, a: &str| Route { method: m.into(), path: p.into(), access: a.into() };
    let all = [
        r("GET", "/projects", "read"),
        r("GET", "/sessions", "read"),
        r("GET", "/sessions/{sessionId}", "read"),
        r("POST", "/sessions/{sessionId}/messages", "manage"),
        r("GET", "/attention", "read"),
        r("GET", "/pulls", "read"),
        r("GET", "/pulls/{number}/code-review-rounds", "read"),
    ];
    all[..count].to_vec()
}

#[derive(Default)]
struct State {
    sessions: Option<String>,
    answer: Option<String>,
    projects: Option<String>,
    attention: Option<String>,
    attention_reads: usize,
    read_status: i32,
    write_status: i32,
    blocked_read: usize,
    attention_status: i32,
    retry_after: Option<String>,
    write_retry_after: Option<String>,
    attention_retry_after: Option<String>,
    reads: usize,
    writes: usize,
    body: Option<String>,
    url: Option<String>,
    method: Option<String>,
    read_url: Option<String>,
    /// C: `entered` was created by `block`.
    blocking: bool,
    block_write: bool,
    block_sessions: bool,
    block_attention: bool,
}

#[derive(Default)]
struct Stub {
    state: Mutex<State>,
    entered: Event,
    resume: Event,
}

impl Stub {
    fn st(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
    fn round_trip(&self, r: &TransportRequest<'_>) -> Result<TransportResponse, Option<String>> {
        let write = r.method == "POST";
        let (status, retry, answer, blocked) = {
            let mut s = self.st();
            let mut status = 200;
            let mut retry = None;
            let mut detail = false;
            let answer;
            if write {
                s.writes += 1;
                s.body = Some(String::from_utf8_lossy(r.body).into_owned());
                s.url = Some(r.url.to_string());
                s.method = Some(r.method.to_string());
                if s.write_status != 0 {
                    status = s.write_status;
                }
                retry = s.write_retry_after.clone();
                answer = "{}".to_string();
            } else if r.url.contains("/attention") {
                s.attention_reads += 1;
                answer = s.attention.clone().unwrap_or_else(|| r#"{"items":[]}"#.into());
                if s.attention_status != 0 {
                    status = s.attention_status;
                }
                retry = s.attention_retry_after.clone();
            } else if r.url.contains("/projects") {
                answer = s.projects.clone().unwrap_or_else(|| r#"[{"repo":"one/repo","label":"One"}]"#.into());
            } else if r.url.contains("/sessions/") {
                detail = true;
                s.reads += 1;
                s.read_url = Some(r.url.to_string());
                answer = s.answer.clone().unwrap_or_else(|| QUESTION.into());
                if s.read_status != 0 {
                    status = s.read_status;
                }
                retry = s.retry_after.clone();
            } else {
                answer = s.sessions.clone().unwrap_or_else(|| LISTS.into());
            }
            let block_detail = detail && (s.blocked_read == 0 || s.reads == s.blocked_read);
            let blocked = if s.block_attention {
                r.url.contains("/attention")
            } else if s.block_sessions {
                !write && !detail && !r.url.contains("/projects")
            } else if s.block_write {
                write
            } else {
                block_detail
            };
            (status, retry, answer, s.blocking && blocked)
        };
        if blocked {
            self.entered.set();
            self.resume.wait(10000);
        }
        Ok(TransportResponse { status, content_type: Some("application/json".into()), retry_after: retry, body: answer.into_bytes() })
    }
}

struct Env {
    f: ScreenFixture,
    pane: Pane,
    s: ScreenRef,
    stub: Arc<Stub>,
    dir: PathBuf,
}

static DIRS: AtomicUsize = AtomicUsize::new(0);

thread_local! {
    static CLOCK_NOW: Cell<u64> = const { Cell::new(0) };
}
fn fake_clock() -> u64 {
    CLOCK_NOW.with(Cell::get)
}
fn advance_clock(ms: u64) {
    CLOCK_NOW.with(|c| c.set(c.get() + ms));
}

/// TODO(wire): core::cache (`briareus_core::cache::DiskCache`, whose `append` takes the values first).
type Cache = crate::wire::cache::DiskCache;
fn cache() -> Cache {
    with_store(|s| s.cache.clone()).expect("the test cache")
}

fn setup_with(stub: Stub, permission: &str, route_count: usize, clock: Option<fn() -> u64>) -> Env {
    let mut f = ScreenFixture::new(routes(route_count));
    f.set_permission(permission);
    let dir = std::env::temp_dir()
        .join(format!("briareus-status-tests-{}-{}", std::process::id(), DIRS.fetch_add(1, Ordering::SeqCst)));
    let cache = Cache::new(&dir);
    cache.remove_all();
    with_store(|s| s.cache = Some(cache));
    let stub = Arc::new(stub);
    let transport = stub.clone();
    f.wrap_transport(move |_t, r| transport.round_trip(r));
    let s = status::new();
    s.with_as(|s: &mut StatusScreen, _| s.clock = clock);
    let pane = f.mount(&s);
    pane.set_root(Some(s.clone()));
    Env { f, pane, s, stub, dir }
}
fn setup(stub: Stub, permission: &str, route_count: usize) -> Env {
    setup_with(stub, permission, route_count, None)
}
fn stub(f: impl FnOnce(&mut State)) -> Stub {
    let stub = Stub::default();
    f(&mut stub.st());
    stub
}

impl Env {
    fn st(&self) -> MutexGuard<'_, State> {
        self.stub.st()
    }
    fn with<R>(&self, f: impl FnOnce(&mut StatusScreen, &Cx) -> R) -> R {
        self.s.with_as(f).expect("the screen is not busy")
    }
    /// C `block`: holds detail reads (or writes) from now on, with fresh events.
    fn block(&self, write: bool) {
        self.stub.entered.reset();
        self.stub.resume.reset();
        let mut st = self.st();
        st.blocking = true;
        st.block_write = write;
    }
    fn card(&self, id: &str) -> usize {
        self.with(|s, _| s.cards.iter().position(|c| c.session.id() == id)).unwrap_or_else(|| panic!("no card {id}"))
    }
    fn draw_at(&self, width: i32) -> Doc {
        let mut doc = Doc::new();
        doc.begin(width);
        self.s.with(|s, cx| s.layout(cx, &mut doc)).expect("the screen is not busy");
        doc.end();
        doc
    }
    fn draw(&self) -> Doc {
        self.draw_at(600)
    }
    fn act(&self, action: i32, arg: isize) {
        testing::action(&self.s, action, arg);
    }
    fn send(&self, index: usize, text: &str) {
        let text = text.to_string();
        self.with(|s, cx| s.send(cx, index, Some(&text)));
    }
    fn send_draft(&self, index: usize) {
        self.with(|s, cx| {
            let draft = s.cards[index].draft.clone();
            s.send(cx, index, draft.as_deref());
        });
    }
    fn check_pending(&self) -> bool {
        self.with(|s, _| store::is_pending(&s.check_read))
    }
    fn question_pending(&self) -> bool {
        self.with(|s, _| store::is_pending(&s.question_read))
    }
    fn attention_pending(&self) -> bool {
        self.with(|s, _| store::is_pending(&s.attention_read))
    }
    fn body_text(&self) -> Option<String> {
        let body = self.st().body.clone()?;
        Json::parse_str(&body)?.get("text").str().map(str::to_string)
    }
    /// Destroys the root and opens a fresh Status in its place.
    fn reopen(&mut self) {
        self.pane.set_root(None);
        self.s = status::new();
        self.pane.set_root(Some(self.s.clone()));
    }
    fn place(&self, content: &RECT, scroll_y: i32) {
        self.with(|s, cx| s.place(cx, content, scroll_y));
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        self.stub.resume.set();
        self.pane.set_root(None);
        if let Some(cache) = with_store(|s| s.cache.take()) {
            cache.remove_all();
        }
        let _ = std::fs::remove_dir(&self.dir);
    }
}

fn item_arg(doc: &Doc, action: i32, text: &str) -> isize {
    doc.items
        .iter()
        .find(|i| i.action == action && i.text.as_deref() == Some(text))
        .unwrap_or_else(|| panic!("no item {text:?}"))
        .arg
}
fn card_action_arg(e: &Env, doc: &Doc, action: i32, index: usize) -> isize {
    let (first, actions) = e.with(|s, _| (s.action_first, s.actions.clone()));
    doc.items
        .iter()
        .find(|i| {
            i.action == action
                && i.arg >= first
                && actions.get((i.arg - first) as usize).is_some_and(|a| a.card == index)
        })
        .unwrap_or_else(|| panic!("no action {action} for card {index}"))
        .arg
}
fn card_item<'d>(e: &Env, doc: &'d Doc, action: i32, index: usize) -> &'d Item {
    let arg = card_action_arg(e, doc, action, index);
    doc.items.iter().find(|i| i.arg == arg && i.action == action).expect("the item")
}
fn find_text(doc: &Doc, text: &str) -> Option<usize> {
    doc.items.iter().position(|i| i.text.as_deref().is_some_and(|t| t.contains(text)))
}
fn pull_arg(doc: &Doc, nth: usize) -> Option<isize> {
    doc.items.iter().filter(|i| i.action == STATUS_PULL).nth(nth).map(|i| i.arg)
}
fn pending_seq(e: &Env, index: usize) -> i32 {
    e.with(|s, _| transcript_pending_question(&s.cards[index].transcript).map(|q| q.seq)).expect("a pending question")
}
fn settle() {
    let until = Instant::now() + Duration::from_millis(400);
    while Instant::now() < until {
        store::dispatch();
        std::thread::sleep(Duration::from_millis(1));
    }
}
fn cache_path(key: &str) -> PathBuf {
    cache().directory().join(crate::wire::cache::cache_file_name(key))
}
/// Keeps the saved file readable while denying its replacement (C `CreateFileW(.., FILE_SHARE_READ, ..)`).
fn lock(key: &str) -> std::fs::File {
    std::fs::OpenOptions::new().read(true).share_mode(1).open(cache_path(key)).expect("the saved file is there")
}
fn reopened(key: &str) -> Transcript {
    let mut t = Transcript::new();
    t.append(&cache().lines(key));
    t
}

#[test]
fn option_and_text_sends_use_the_message_contract_and_suppress_duplicates() {
    let e = setup(Stub::default(), "manage", 4);
    e.f.pump(3);
    // A session still carrying a review round the server retired (`reviewTriage`) is not waiting on anyone.
    assert_eq!(e.with(|s, _| (s.overview.waiting.len(), s.overview.working.len())), (1, 1));
    assert_eq!(e.st().reads, 1);
    assert_eq!(e.st().read_url.as_deref(), Some("https://example.com/api/v1/sessions/wait?since=0"));
    let doc = e.draw();
    let option = item_arg(&doc, STATUS_OPTION, "Second fixture");
    e.act(STATUS_OPTION, option);
    // A duplicate while the preflight is pending.
    e.act(STATUS_OPTION, option);
    e.f.pump(5);
    assert_eq!(e.st().writes, 1);
    assert_eq!(e.st().method.as_deref(), Some("POST"));
    assert_eq!(e.st().url.as_deref(), Some("https://example.com/api/v1/sessions/wait/messages"));
    let body = Json::parse_str(e.st().body.as_deref().unwrap_or("")).expect("a JSON body");
    assert_eq!(body.get("text").str(), Some("Second fixture"));
    assert_eq!(body.count(), 1);
    let wait = e.card("wait");
    assert!(e.with(|s, _| s.cards[wait].answered));
    // Optional session timestamps may be absent: a different ask still resets successful-send suppression.
    e.st().answer = Some(r#"{"session":{"id":"wait","repo":"one/repo","status":"idle","awaitingAnswer":true},"events":[{"seq":2,"kind":"user","text":"Second fixture"},{"seq":3,"kind":"ask","text":"Next fixture"}]}"#.into());
    e.with(|s, cx| {
        s.next_question = 0;
        s.questions_next(cx);
    });
    e.f.pump(1);
    assert!(!e.with(|s, _| s.cards[wait].answered));
    assert!(e.with(|s, _| s.can_answer(wait)));
    drop(e);

    let e = setup(Stub::default(), "manage", 4);
    e.f.pump(3);
    let index = e.card("wait");
    e.with(|s, _| s.cards[index].draft = Some("  Typed fixture  ".into()));
    e.send_draft(index);
    e.f.pump(5);
    assert_eq!(e.body_text().as_deref(), Some("Typed fixture"));
    assert_eq!(e.with(|s, _| s.cards[index].draft.clone()).as_deref(), Some(""));
}

#[test]
fn blank_replies_stay_disabled_and_long_option_values_survive_rendering() {
    let label = "Apply the proposed changes to the preview and export, including the extended description, then keep the remaining work in separate pull requests. Preserve punctuation: \u{2265} 70%, max. 10.";
    let mut payload = Json::parse_str(QUESTION).unwrap();
    let mut event = payload.get("events").at(0).clone();
    let mut choice = Json::object();
    choice.set("label", label);
    let mut options = Json::array();
    options.push(choice);
    event.set("options", options);
    let mut events = Json::array();
    events.push(event);
    payload.set("events", events);
    let answer = payload.serialize(false);
    let e = setup(stub(|s| s.answer = Some(answer)), "manage", 4);
    e.f.pump(3);
    let wait = e.card("wait");
    e.with(|s, _| s.cards[wait].draft = Some("  \t  ".into()));
    let doc = e.draw();
    assert!(doc.items.iter().all(|i| i.action != STATUS_SEND));
    e.send_draft(wait);
    assert!(!e.check_pending());
    assert_eq!(e.st().writes, 0);
    let doc = e.draw_at(360);
    let option = item_arg(&doc, STATUS_OPTION, label);
    e.act(STATUS_OPTION, option);
    e.f.pump(5);
    assert_eq!(e.body_text().as_deref(), Some(label));
}

#[test]
fn the_catalog_and_token_gate_replies_and_changed_questions_and_stale_actions_are_refused() {
    for i in 0..2 {
        let e = setup(Stub::default(), if i == 1 { "manage" } else { "read" }, if i == 1 { 3 } else { 4 });
        e.f.pump(3);
        let index = e.card("wait");
        assert!(!e.with(|s, _| s.can_answer(index)));
        e.send(index, "no");
        assert!(!e.check_pending());
        assert_eq!(e.st().writes, 0);
    }
    let e = setup(Stub::default(), "manage", 4);
    e.f.pump(3);
    let index = e.card("wait");
    e.with(|s, _| s.cards[index].draft = Some("keep me".into()));
    e.st().answer = Some(r#"{"session":{"id":"wait","repo":"one/repo","status":"idle","awaitingAnswer":true},"events":[{"seq":2,"kind":"user","text":"answered"},{"seq":3,"kind":"ask","text":"New fixture"}]}"#.into());
    e.send_draft(index);
    e.f.pump(1);
    assert_eq!(e.st().writes, 0);
    assert_eq!(e.with(|s, _| s.cards[index].draft.clone()).as_deref(), Some("keep me"));
    assert!(e.with(|s, _| s.cards[index].error.is_some()));
    assert_eq!(pending_seq(&e, index), 3);
    // A queued action from the previous layout cannot address the replacement ask.
    let doc = e.draw();
    let old = card_action_arg(&e, &doc, STATUS_SEND, index);
    e.draw();
    e.act(STATUS_SEND, old);
    assert!(!e.check_pending());
}

#[test]
fn refresh_updates_counts_and_badges_and_refuses_pre_paint_stale_actions() {
    let e = setup(Stub::default(), "manage", 4);
    e.f.pump(3);
    let projects = e.with(|s, _| s.projects.clone());
    assert_eq!(session_cache::status_waiting(&projects), 1);
    let index = e.card("wait");
    let doc = e.draw();
    let old_option = item_arg(&doc, STATUS_OPTION, "First fixture");
    // A changed ask arrives before a deferred repaint; the still-rendered old button must do nothing.
    e.st().answer = Some(r#"{"session":{"id":"wait","repo":"one/repo","status":"idle","awaitingAnswer":true},"events":[{"seq":2,"kind":"ask","question":"Replacement fixture","options":[{"label":"Different fixture"}]}]}"#.into());
    e.with(|s, cx| {
        s.next_question = 0;
        s.questions_next(cx);
    });
    e.f.pump(1);
    e.act(STATUS_OPTION, old_option);
    assert!(!e.check_pending());
    assert_eq!(e.st().writes, 0);
    assert_eq!(pending_seq(&e, index), 2);
    assert_eq!(e.st().read_url.as_deref(), Some("https://example.com/api/v1/sessions/wait?since=1"));
    e.st().sessions = Some(r#"[{"id":"wait","repo":"one/repo","status":"running"}]"#.into());
    e.with(|s, cx| s.refresh(cx));
    e.f.pump(2);
    assert_eq!(e.with(|s, _| (s.overview.waiting.len(), s.overview.working.len(), s.overview.ready)), (0, 1, 0));
    assert_eq!(session_cache::status_waiting(&projects), 0);
    assert!(!e.with(|s, _| s.cards[index].confirmed));
    e.st().sessions = Some(r#"[{"id":"wait","repo":"one/repo","status":"idle"}]"#.into());
    e.with(|s, cx| s.refresh(cx));
    e.f.pump(2);
    assert_eq!(e.with(|s, _| (s.overview.working.len(), s.overview.ready)), (0, 1));
    // A missing project list is partial rather than an authoritative empty list.
    cache().remove("sessions:one/repo");
    e.with(|s, cx| s.rebuild(cx));
    assert_eq!(e.with(|s, _| (s.missing, s.sessions.len())), (1, 0));
}

#[test]
fn refusals_retain_drafts_and_uncertain_sends_are_blocked() {
    for code in [403, 500] {
        let e = setup(stub(|s| s.write_status = code), "manage", 4);
        e.f.pump(3);
        let index = e.card("wait");
        e.with(|s, _| s.cards[index].draft = Some("retain draft".into()));
        e.send_draft(index);
        e.f.pump(5);
        assert_eq!(e.with(|s, _| s.cards[index].draft.clone()).as_deref(), Some("retain draft"));
        assert!(e.with(|s, _| s.cards[index].error.is_some()));
        assert_eq!(e.with(|s, _| s.uncertain(index)), code == 500);
        if code == 500 {
            e.send(index, "retry");
            assert_eq!(e.st().writes, 1);
            assert!(!e.check_pending());
        }
    }
    let e = setup(stub(|s| s.read_status = 500), "manage", 4);
    e.f.pump(3);
    let wait = e.card("wait");
    assert!(!e.with(|s, _| s.can_answer(wait)));
    assert!(e.with(|s, _| s.cards[wait].read_error.is_some()));
}

#[test]
fn obsolete_reads_are_cancelled_and_server_and_project_snapshots_isolated() {
    {
        let e = setup(stub(|s| s.blocking = true), "manage", 4);
        e.f.pump(2);
        assert!(e.stub.entered.wait(10000));
        let index = e.card("wait");
        e.with(|s, cx| s.visible(cx, false));
        e.stub.resume.set();
        e.f.pump(1);
        assert!(!e.with(|s, _| s.cards[index].confirmed));
        assert_eq!(e.with(|s, _| s.cards[index].transcript.events.len()), 0);
    }
    {
        let e = setup(Stub::default(), "manage", 4);
        e.f.pump(3);
        let index = e.card("wait");
        e.block(true);
        e.send(index, "once");
        e.f.pump(1);
        assert!(e.stub.entered.wait(10000));
        e.with(|s, cx| s.visible(cx, false));
        assert!(e.with(|s, _| s.uncertain(index)));
        e.stub.resume.set();
        e.f.pump(1);
        assert_eq!(e.st().writes, 1);
    }
    let e = setup(Stub::default(), "manage", 4);
    e.f.pump(3);
    let address = ServerAddress::parse("https://other.example.com").unwrap();
    let other = Arc::new(ApiClient::new(&address, FIXTURE_TOKEN).unwrap());
    with_store(|s| s.client = Some(other));
    assert!(!e.with(|s, _| s.current()));
    let wait = e.card("wait");
    e.with(|s, _| s.set_uncertain(wait, true));
    assert!(with_store(|s| s.status_uncertain.is_null()));
    e.send(wait, "wrong server");
    assert_eq!(e.st().writes, 0);
    e.draw();
    assert_eq!(e.with(|s, _| s.actions.len()), 0);
    let client = e.f.client.clone();
    with_store(|s| s.client = Some(client));
    e.st().projects = Some("[]".into());
    e.with(|s, cx| s.refresh(cx));
    e.f.pump(2);
    assert_eq!(e.with(|s, _| (s.overview.waiting.len(), s.overview.working.len())), (0, 0));
    assert!(!e.with(|s, _| s.cards[wait].present));
}

#[test]
fn polling_preserves_slow_reads_scan_progress_and_send_preflights() {
    {
        let e = setup(stub(|s| {
            s.blocking = true;
            s.sessions = Some(TWO_WAITING.into());
        }), "manage", 4);
        e.f.pump(2);
        assert!(e.stub.entered.wait(10000));
        // C compared the request pointer; a handle has no identity here, so the read count and scan position stand
        // for it.
        for _ in 0..2 {
            e.with(|s, cx| s.load(cx));
            e.f.pump(2);
            assert!(e.question_pending());
            assert_eq!(e.with(|s, _| s.next_question), 1);
            assert_eq!(e.st().reads, 1);
        }
        e.stub.resume.set();
        e.f.pump(2);
        let wait = e.card("wait");
        assert!(e.with(|s, _| s.cards[wait].confirmed));
        assert_eq!(e.st().reads, 2);
        assert_eq!(e.st().read_url.as_deref(), Some("https://example.com/api/v1/sessions/later?since=0"));
    }
    let e = setup(Stub::default(), "manage", 4);
    e.f.pump(3);
    e.block(false);
    e.st().blocked_read = 2;
    let wait = e.card("wait");
    e.send(wait, "across poll");
    assert!(e.stub.entered.wait(10000));
    // Let the poll's background detail finish before releasing the preflight. Otherwise its cancellation races scan
    // completion and the following poll can need one fewer read.
    e.with(|s, cx| s.load(cx));
    e.f.pump(3);
    assert!(e.check_pending());
    assert!(!e.question_pending());
    e.stub.resume.set();
    e.f.pump(5);
    assert_eq!(e.st().writes, 1);
}

#[test]
fn polling_cancels_reads_for_changed_identities() {
    for preflight in [false, true] {
        let e = if preflight {
            let e = setup(Stub::default(), "manage", 4);
            e.f.pump(3);
            e.block(false);
            let wait = e.card("wait");
            e.send(wait, "retain");
            e
        } else {
            let e = setup(stub(|s| s.blocking = true), "manage", 4);
            e.f.pump(2);
            e
        };
        assert!(e.stub.entered.wait(10000));
        e.st().sessions = Some(r#"[{"id":"wait","repo":"one/repo","status":"running"}]"#.into());
        e.with(|s, cx| s.load(cx));
        e.f.pump(2);
        assert!(!e.question_pending());
        assert!(!e.check_pending());
        let wait = e.card("wait");
        assert!(!e.with(|s, _| s.cards[wait].confirmed));
        if preflight {
            assert!(e.with(|s, _| s.cards[wait].error.is_some()));
        }
        e.stub.resume.set();
        e.f.pump(1);
        assert_eq!(e.st().writes, 0);
    }
}

#[test]
fn live_snapshots_survive_failed_cache_writes_and_remain_scoped() {
    let e = setup(Stub::default(), "manage", 4);
    e.f.pump(3);
    let held = lock("sessions:one/repo");
    e.st().sessions = Some(r#"[{"id":"wait","repo":"one/repo","status":"running"},{"id":"hidden","repo":"hidden/repo","status":"running"}]"#.into());
    e.with(|s, cx| s.load(cx));
    e.f.pump(2);
    assert_eq!(e.with(|s, _| (s.overview.waiting.len(), s.overview.working.len(), s.sessions.len())), (0, 1, 1));
    assert_eq!(cache().value("sessions:one/repo").map(|v| v.count()), Some(4));
    // The projects half of the next poll must also retain the live snapshot.
    e.block(false);
    e.st().block_sessions = true;
    e.with(|s, cx| s.load(cx));
    e.f.pump(1);
    assert!(e.stub.entered.wait(10000));
    assert_eq!(e.with(|s, _| (s.overview.waiting.len(), s.overview.working.len())), (0, 1));
    e.stub.resume.set();
    e.f.pump(1);
    drop(held);
}

fn detail_deadline() -> f64 {
    with_store(|s| s.status_detail_retry_until)
}
fn message_deadline() -> f64 {
    with_store(|s| s.status_message_retry_until)
}

#[test]
fn a_detail_retry_after_pauses_scans_and_preflights_across_polls_and_reopening() {
    let mut e = setup(stub(|s| {
        s.read_status = 429;
        s.retry_after = Some("120".into());
        s.sessions = Some(TWO_WAITING.into());
    }), "manage", 4);
    e.f.pump(3);
    assert!(detail_deadline() > tick() + 119000.0);
    assert!(!e.question_pending());
    let deadline = detail_deadline();
    e.with(|s, cx| s.load(cx));
    e.f.pump(2);
    assert!(!e.question_pending());
    assert_eq!(e.st().reads, 1);
    assert_eq!(detail_deadline(), deadline);
    e.with(|s, cx| s.refresh(cx));
    e.f.pump(2);
    assert_eq!(e.st().reads, 1);
    e.reopen();
    e.f.pump(2);
    assert_eq!(detail_deadline(), deadline);
    assert!(!e.question_pending());
    assert_eq!(e.st().reads, 1);
    let wait = e.card("wait");
    e.send(wait, "blocked after reopening");
    assert!(!e.check_pending());
    assert_eq!(e.st().writes, 0);
    {
        let mut st = e.st();
        st.read_status = 0;
        st.retry_after = None;
    }
    with_store(|s| s.status_detail_retry_until = tick());
    e.with(|s, cx| s.questions_next(cx));
    e.f.pump(2);
    assert_eq!(e.st().reads, 3);
    // A throttled send preflight also holds both manual sends and the background scan.
    {
        let mut st = e.st();
        st.read_status = 429;
        st.retry_after = Some("120".into());
    }
    e.send(wait, "retain");
    e.f.pump(1);
    assert_eq!(e.st().writes, 0);
    assert!(detail_deadline() > tick() + 119000.0);
    e.send(wait, "retain");
    assert!(!e.check_pending());
    e.with(|s, cx| s.load(cx));
    e.f.pump(2);
    assert!(!e.question_pending());
    assert_eq!(e.st().reads, 4);
    let deadline = detail_deadline();
    e.reopen();
    e.f.pump(2);
    assert_eq!(detail_deadline(), deadline);
    assert!(!e.question_pending());
    assert_eq!(e.st().reads, 4);
    let wait = e.card("wait");
    e.send(wait, "blocked after preflight refusal");
    assert!(!e.check_pending());
    assert_eq!(e.st().writes, 0);
}

#[test]
fn a_message_retry_after_blocks_replies_across_refresh_and_reopening_until_expiry() {
    let mut e = setup(stub(|s| {
        s.write_status = 429;
        s.write_retry_after = Some("120".into());
    }), "manage", 4);
    e.f.pump(3);
    let index = e.card("wait");
    e.with(|s, _| s.cards[index].draft = Some("retain reply".into()));
    e.send_draft(index);
    e.f.pump(5);
    assert_eq!(e.st().writes, 1);
    assert!(!e.with(|s, _| s.uncertain(index)));
    assert!(e.with(|s, _| s.cards[index].error.is_some()));
    assert_eq!(e.with(|s, _| s.cards[index].draft.clone()).as_deref(), Some("retain reply"));
    assert!(e.with(|s, _| s.cards[index].confirmed));
    assert!(message_deadline() > tick() + 119000.0);
    let deadline = message_deadline();
    assert!(!e.with(|s, _| s.can_answer(index)));
    e.send_draft(index);
    assert!(!e.check_pending());
    e.with(|s, cx| s.load(cx));
    e.f.pump(3);
    e.with(|s, cx| s.refresh(cx));
    e.f.pump(3);
    e.with(|s, cx| {
        s.visible(cx, false);
        s.visible(cx, true);
    });
    e.f.pump(3);
    assert_eq!(message_deadline(), deadline);
    assert!(e.with(|s, _| s.cards[index].confirmed));
    assert!(!e.with(|s, _| s.can_answer(index)));
    assert_eq!(e.with(|s, _| s.cards[index].draft.clone()).as_deref(), Some("retain reply"));
    e.send_draft(index);
    assert!(!e.check_pending());
    assert_eq!(e.st().writes, 1);
    e.reopen();
    e.f.pump(3);
    let index = e.card("wait");
    e.with(|s, _| s.cards[index].draft = Some("explicit retry".into()));
    assert_eq!(message_deadline(), deadline);
    assert!(e.with(|s, _| s.cards[index].confirmed));
    assert!(!e.with(|s, _| s.uncertain(index)));
    assert!(!e.with(|s, _| s.can_answer(index)));
    e.send_draft(index);
    assert!(!e.check_pending());
    assert_eq!(e.st().writes, 1);
    // Expiring the deadline permits an explicit retry, without automatically resending.
    {
        let mut st = e.st();
        st.write_status = 0;
        st.write_retry_after = None;
    }
    with_store(|s| s.status_message_retry_until = tick());
    assert!(e.with(|s, _| s.can_answer(index)));
    assert_eq!(e.st().writes, 1);
    e.send_draft(index);
    e.f.pump(5);
    assert_eq!(e.st().writes, 2);
    assert!(e.with(|s, _| s.cards[index].answered));
    assert_eq!(e.with(|s, _| s.cards[index].draft.clone()).as_deref(), Some(""));
}

#[test]
fn a_delayed_detail_preserves_newer_shared_cached_events() {
    let e = setup(Stub::default(), "manage", 4);
    e.f.pump(3);
    e.block(false);
    e.with(|s, cx| {
        s.next_question = 0;
        s.questions_next(cx);
    });
    assert!(e.stub.entered.wait(10000));
    let newer = Json::parse_str(r#"[{"seq":2,"kind":"user","text":"Concurrent answer"}]"#).unwrap();
    assert!(cache().append("transcript:wait", &newer));
    e.stub.resume.set();
    e.f.pump(1);
    let t = reopened("transcript:wait");
    assert_eq!((t.events.len(), t.cursor), (2, 2));
    assert_eq!(t.events[1].text(), Some("Concurrent answer"));
    assert!(transcript_pending_question(&t).is_none());
}

#[test]
fn failed_transcript_batches_are_retried_with_later_or_empty_reads() {
    for empty in [false, true] {
        let e = setup(Stub::default(), "manage", 4);
        e.f.pump(3);
        let held = lock("transcript:wait");
        e.st().answer = Some(r#"{"session":{"id":"wait","repo":"one/repo","status":"idle","awaitingAnswer":true},"events":[{"seq":2,"kind":"user","text":"First answer"},{"seq":3,"kind":"ask","text":"Next ask"}]}"#.into());
        let rescan = || {
            e.with(|s, cx| {
                s.next_question = 0;
                s.questions_next(cx);
            });
            e.f.pump(1);
        };
        rescan();
        let wait = e.card("wait");
        assert_eq!(e.with(|s, _| s.cards[wait].transcript.cursor), 3);
        assert_eq!(cache().lines("transcript:wait").count(), 1);
        e.st().answer = Some(r#"{"session":{"id":"wait","repo":"one/repo","status":"idle","awaitingAnswer":true},"events":[]}"#.into());
        rescan();
        assert_eq!(e.st().read_url.as_deref(), Some("https://example.com/api/v1/sessions/wait?since=3"));
        drop(held);
        // Recovery must retain a newer event written by another view as well as the failed batch.
        let newer = Json::parse_str(r#"[{"seq":6,"kind":"user","text":"Concurrent answer"}]"#).unwrap();
        assert!(cache().append("transcript:wait", &newer));
        if !empty {
            e.st().answer = Some(r#"{"session":{"id":"wait","repo":"one/repo","status":"idle","awaitingAnswer":true},"events":[{"seq":4,"kind":"user","text":"Later answer"},{"seq":5,"kind":"ask","text":"Later ask"}]}"#.into());
        }
        rescan();
        let t = reopened("transcript:wait");
        assert_eq!((t.events.len(), t.cursor), (if empty { 4 } else { 6 }, 6));
        assert_eq!((t.events[1].seq, t.events[1].text()), (2, Some("First answer")));
        assert_eq!((t.events[2].seq, t.events[2].text()), (3, Some("Next ask")));
        assert_eq!(t.events.last().and_then(|e| e.text()), Some("Concurrent answer"));
        if !empty {
            assert_eq!((t.events[3].seq, t.events[4].seq), (4, 5));
        }
        assert!(transcript_pending_question(&t).is_none());
    }
}

/// A child's window rectangle in its parent's client coordinates.
fn rect_in(child: HWND, parent: HWND) -> RECT {
    let mut rc = RECT::default();
    // SAFETY: valid out pointers and windows of this thread.
    unsafe {
        let _ = GetWindowRect(child, &mut rc);
        let mut a = POINT { x: rc.left, y: rc.top };
        let mut b = POINT { x: rc.right, y: rc.bottom };
        let _ = ScreenToClient(parent, &mut a);
        let _ = ScreenToClient(parent, &mut b);
        RECT { left: a.x, top: a.y, right: b.x, bottom: b.y }
    }
}
fn window_text(hwnd: HWND) -> String {
    let mut buf = [0u16; 100];
    // SAFETY: the buffer is valid for its length.
    let n = unsafe { GetWindowTextW(hwnd, &mut buf) }.max(0) as usize;
    String::from_utf16_lossy(&buf[..n])
}
fn set_text(hwnd: HWND, text: &str) {
    let wide = utf8_to_wide(text);
    // SAFETY: `wide` is NUL-terminated and outlives the call.
    let _ = unsafe { SetWindowTextW(hwnd, PCWSTR(wide.as_ptr())) };
}
fn key(hwnd: HWND, msg: u32, vk: u16) {
    // SAFETY: a message to our own control.
    unsafe {
        SendMessageW(hwnd, msg, Some(WPARAM(vk as usize)), Some(LPARAM(0)));
    }
}
fn focus() -> HWND {
    // SAFETY: a focus query.
    unsafe { GetFocus() }
}

#[test]
fn responsive_columns_preserve_wrapped_actions_and_native_edit_offsets() {
    let e = setup(Stub::default(), "manage", 4);
    e.f.pump(3);
    let wait = e.card("wait");
    let work = e.card("work");
    let long_title = "Review the complete release plan, including keyboard navigation, documentation and accessibility improvements across the desktop application";
    let long_option = "Use the complete proposed release plan, including the extended documentation and the accessibility improvements, and preserve all of this answer when the layout wraps across multiple lines in a split pane.";
    e.with(|s, _| {
        let c = &mut s.cards[wait];
        c.draft = Some("Retain this draft across reflow".into());
        c.session.raw.set("title", long_title);
        let mut event = transcript_pending_question(&c.transcript).unwrap().raw.clone();
        let mut option = Json::object();
        option.set("label", long_option);
        let mut options = Json::array();
        options.push(option);
        event.set("options", options);
        let mut events = Json::array();
        events.push(event);
        c.transcript = Transcript::new();
        c.transcript.append(&events);
    });
    let dpi = theme_dpi();
    for scale in 1..=2 {
        theme_set_dpi(dpi * scale);
        let (mut wide_option_height, mut wide_option_width, mut wide_title_height) = (0, 0, 0);
        for mode in 0..3 {
            let narrow = mode == 1;
            let width = px(if mode == 2 { 2400 } else if narrow { 390 } else { 1440 });
            let bounds = RECT { left: 0, top: 0, right: width + px(36), bottom: px(1200) };
            e.pane.set_bounds(&bounds);
            let doc = e.draw_at(width);
            let rect = e.with(|s, _| s.cards[wait].rect);
            let work_item = card_item(&e, &doc, STATUS_OPEN, work);
            let wait_item = card_item(&e, &doc, STATUS_OPEN, wait);
            assert_eq!(wait_item.text.as_deref(), Some(long_title));
            let title_height = wait_item.rc.bottom - wait_item.rc.top;
            if narrow {
                assert!(title_height > wide_title_height);
            } else if mode == 0 {
                wide_title_height = title_height;
            }
            if narrow {
                assert!(work_item.rc.top > rect.bottom);
            } else {
                assert!(work_item.rc.left > rect.right);
                assert!(work_item.rc.top < rect.top);
            }
            assert!(doc.height() >= work_item.rc.bottom);
            assert!(doc.height() >= rect.bottom);
            let option = doc.items.iter().rfind(|i| i.text.as_deref() == Some(long_option)).expect("the option");
            let option_height = option.rc.bottom - option.rc.top;
            if narrow {
                assert!(option_height > wide_option_height);
            } else if mode == 0 {
                wide_option_height = option_height;
                wide_option_width = option.rc.right - option.rc.left;
            } else {
                assert_eq!(option_height, wide_option_height);
                assert_eq!(option.rc.right - option.rc.left, wide_option_width);
                assert!(option.rc.left > px(100));
            }
            assert!(option.rc.right <= width);
            let hit = doc.hit(option.rc.left + 1, option.rc.bottom - 1).expect("the option is hit");
            assert_eq!(doc.items[hit].action, STATUS_OPTION);
            assert_eq!(doc.items[hit].text.as_deref(), Some(long_option));
            let content = e.pane.content_rect();
            e.place(&content, 0);
            let edit = e.with(|s, _| s.cards[wait].edit).expect("the reply box");
            // SAFETY: focusing our own control.
            let _ = unsafe { SetFocus(Some(edit)) };
            assert_eq!(window_text(edit), "Retain this draft across reflow");
            let before = rect_in(edit, e.pane.hwnd());
            let margin = (bounds.right - e.pane.content_width()) / 2;
            assert_eq!(before.left, rect.left + content.left + margin);
            assert_eq!(before.top, rect.top + content.top);
            assert_eq!(before.right - before.left, rect.right - rect.left);
            e.place(&content, px(12));
            let after = rect_in(edit, e.pane.hwnd());
            assert_eq!(after.top, before.top - px(12));
            assert_eq!(after.left, before.left);
            let (edit_now, label, label_rect) = e.with(|s, _| (s.cards[wait].edit, s.cards[wait].label, s.cards[wait].label_rect));
            assert_eq!(edit_now, Some(edit));
            assert_eq!(focus(), edit);
            let label = label.expect("the reply label");
            let lr = rect_in(label, e.pane.hwnd());
            assert!(lr.bottom <= after.top);
            assert_eq!(lr.left, label_rect.left + content.left + margin);
            // SAFETY: a window query.
            assert_eq!(unsafe { GetWindow(edit, GW_HWNDPREV) }.ok(), Some(label));
            assert_eq!(e.with(|s, _| s.cards[wait].draft.clone()).as_deref(), Some("Retain this draft across reflow"));
        }
    }
    theme_set_dpi(dpi);
}

fn edit_font(edit: HWND) -> isize {
    // SAFETY: a message to our own control.
    unsafe { SendMessageW(edit, WM_GETFONT, None, None).0 }
}

#[test]
fn the_reply_box_handles_dpi_changes_submit_focus_escape_tab_and_refresh() {
    let e = setup(Stub::default(), "manage", 4);
    e.f.pump(3);
    e.pane.set_bounds(&RECT { left: 0, top: 0, right: 700, bottom: 1200 });
    e.draw();
    let content = e.pane.content_rect();
    e.place(&content, 0);
    let wait = e.card("wait");
    let edit = e.with(|s, _| s.cards[wait].edit).expect("the reply box");
    let dpi = theme_dpi();
    theme_set_dpi(dpi * 2);
    e.place(&content, 0);
    assert_eq!(e.with(|s, _| s.cards[wait].edit), Some(edit));
    assert_eq!(edit_font(edit), font(FontId::Body).0 as isize);
    theme_set_dpi(dpi);
    e.place(&content, 0);
    assert_eq!(edit_font(edit), font(FontId::Body).0 as isize);
    set_text(edit, "Keyboard fixture");
    key(edit, WM_KEYDOWN, VK_TAB.0);
    assert_eq!(focus(), e.pane.hwnd());
    // SAFETY: focusing our own control.
    let _ = unsafe { SetFocus(Some(edit)) };
    key(edit, WM_KEYDOWN, VK_ESCAPE.0);
    assert_eq!(focus(), e.pane.hwnd());
    key(edit, WM_KEYDOWN, VK_RETURN.0);
    key(edit, WM_CHAR, VK_RETURN.0);
    e.f.pump(5);
    assert_eq!(e.st().writes, 1);
    assert_eq!(e.body_text().as_deref(), Some("Keyboard fixture"));
    key(edit, WM_KEYDOWN, VK_F5.0);
    assert!(e.with(|s, _| store::is_pending(&s.projects_read)));
    e.f.pump(3);
}

#[test]
fn the_keyboard_refuses_replacement_asks_until_rendered() {
    let e = setup(Stub::default(), "manage", 4);
    e.f.pump(3);
    e.pane.set_bounds(&RECT { left: 0, top: 0, right: 700, bottom: 1200 });
    e.draw();
    let content = e.pane.content_rect();
    e.place(&content, 0);
    let wait = e.card("wait");
    let edit = e.with(|s, _| s.cards[wait].edit).expect("the reply box");
    set_text(edit, "Draft for original ask");
    // SAFETY: focusing our own control.
    let _ = unsafe { SetFocus(Some(edit)) };
    e.st().answer = Some(r#"{"session":{"id":"wait","repo":"one/repo","status":"idle","awaitingAnswer":true},"events":[{"seq":2,"kind":"ask","text":"Replacement fixture"}]}"#.into());
    e.with(|s, cx| {
        s.next_question = 0;
        s.questions_next(cx);
    });
    e.f.pump(1);
    assert_eq!(pending_seq(&e, wait), 2);
    assert!(e.with(|s, _| s.can_answer(wait)));
    // Dispatch Enter before the deferred replacement layout.
    key(edit, WM_KEYDOWN, VK_RETURN.0);
    assert!(!e.check_pending());
    assert_eq!(e.st().writes, 0);
    assert_eq!(e.with(|s, _| s.cards[wait].draft.clone()).as_deref(), Some("Draft for original ask"));
    e.draw();
    e.place(&content, 0);
    key(edit, WM_KEYDOWN, VK_RETURN.0);
    e.f.pump(5);
    assert_eq!(e.st().writes, 1);
    assert_eq!(e.body_text().as_deref(), Some("Draft for original ask"));
}

#[test]
fn unknown_send_interlocks_survive_root_replacement_and_refresh() {
    for cancelled in [false, true] {
        let mut e = setup(Stub::default(), "manage", 4);
        e.f.pump(3);
        if cancelled {
            e.block(true);
        } else {
            e.st().write_status = 500;
        }
        let wait = e.card("wait");
        e.send(wait, "Original reply");
        if cancelled {
            e.f.pump(1);
            assert!(e.stub.entered.wait(10000));
        } else {
            e.f.pump(5);
        }
        // Replace the root, freeing the card and locally cancelling any outstanding POST.
        e.reopen();
        e.f.pump(3);
        let index = e.card("wait");
        let work = e.card("work");
        assert!(e.with(|s, _| s.cards[index].confirmed));
        assert!(e.with(|s, _| s.uncertain(index)));
        assert!(!e.with(|s, _| s.can_answer(index)));
        assert!(!e.with(|s, _| s.uncertain(work)));
        e.send(index, "Duplicate");
        assert!(!e.check_pending());
        assert_eq!(e.st().writes, 1);
        if cancelled {
            e.stub.resume.set();
            // The discarded completion must not silently clear the interlock.
            e.f.pump(1);
            assert!(e.with(|s, _| s.uncertain(index)));
        }
        e.with(|s, cx| s.refresh(cx));
        e.f.pump(3);
        assert!(!e.with(|s, _| s.can_answer(index)));
        let doc = e.draw();
        let resolve = card_action_arg(&e, &doc, STATUS_RESOLVE, index);
        e.act(STATUS_RESOLVE, resolve);
        e.f.pump(3);
        assert!(!e.with(|s, _| s.uncertain(index)));
        assert!(e.with(|s, _| s.can_answer(index)));
        assert_eq!(e.st().writes, 1);
        e.st().write_status = 0;
        e.send(index, "Explicit retry");
        e.f.pump(5);
        assert_eq!(e.st().writes, 2);
    }
}

fn close_window(pane: &Pane) {
    // SAFETY: destroys the detached test window this test opened.
    unsafe {
        let _ = DestroyWindow(GetAncestor(pane.hwnd(), GA_ROOT));
    }
}

#[test]
fn cards_open_their_conversation_and_teardown_cancels_reads() {
    {
        let e = setup(Stub::default(), "manage", 4);
        e.f.pump(3);
        let moved = e.pane.take_root().expect("the root");
        let window = detached::open(moved, None, false).expect("a window");
        e.f.pump(3);
        let doc = e.draw();
        let wait = e.card("wait");
        let open = card_action_arg(&e, &doc, STATUS_OPEN, wait);
        e.act(STATUS_OPEN, open);
        let top = window.top().expect("a top screen");
        assert_ne!(top, e.s);
        assert_eq!(top.id(), Some("conversation:wait"));
        // The conversation's normal read is cancelled when its owning pane is destroyed.
        close_window(&window);
    }
    let e = setup(stub(|s| s.blocking = true), "manage", 4);
    e.f.pump(2);
    assert!(e.stub.entered.wait(10000));
    e.pane.set_root(None);
    e.stub.resume.set();
    e.f.pump(1);
}

#[test]
fn pull_requests_waiting_on_a_person_are_listed_and_open_on_code_reviews() {
    {
        let e = setup(stub(|s| {
            s.attention = Some(r#"{"items":[{"id":"q","kind":"question","repo":"one/repo","sessionId":"wait","title":"Asked"},{"id":"a","kind":"review-approval","repo":"one/repo","prNumber":12,"title":"Fix the guard","summary":"High risk: 1 of 2 approvals"},{"id":"l","kind":"review-limit","repo":"gone/repo","prNumber":4,"title":"Old"}]}"#.into());
            s.sessions = Some(r#"[{"id":"work","repo":"one/repo","status":"running"}]"#.into());
        }), "manage", 5);
        e.f.pump(3);
        assert_eq!(e.st().attention_reads, 1);
        // Opened pages stack in Status's own window, as from a detached Status.
        let window = detached::open(e.pane.take_root().expect("the root"), None, false).expect("a window");
        e.f.pump(2);
        assert_eq!(e.st().attention_reads, 1);
        let doc = e.draw();
        // Only the pull request items show, with what each waits on.
        assert!(e.with(|s, _| s.attention_loaded));
        assert_eq!(e.with(|s, _| s.pulls.len()), 2);
        assert!(find_text(&doc, "one/repo #12 \u{b7} Fix the guard").is_some());
        assert!(find_text(&doc, pull_attention_kind_title(PullAttentionKind::Approval)).is_some());
        assert!(find_text(&doc, "High risk: 1 of 2 approvals").is_some());
        assert!(find_text(&doc, pull_attention_kind_title(PullAttentionKind::Limit)).is_some());
        assert_eq!(find_text(&doc, "Asked"), None);
        // A pull request of a listed project opens on its Code reviews tab; one of a project no longer listed, without
        // a link, opens nothing.
        let first = pull_arg(&doc, 0).expect("the first pull request");
        let second = pull_arg(&doc, 1).expect("the second pull request");
        e.act(STATUS_PULL, second);
        assert_eq!(window.top().as_ref(), Some(&e.s));
        e.act(STATUS_PULL, first);
        let top = window.top().expect("a top screen");
        assert_ne!(top, e.s);
        assert_eq!(top.id(), Some("pull:one/repo#12"));
        // Skipped: C checked `((PullScreen *)top)->tab == PR_TAB_CODE_REVIEWS`; the pull screen is a placeholder
        // until the pulls port (TODO(wave3)).
        window.pop();
        assert_eq!(window.top().as_ref(), Some(&e.s));
        // A poll inside 30 seconds does not read again; a refresh does, and a click laid out for the old list does
        // nothing.
        e.with(|s, cx| s.load(cx));
        assert!(!e.attention_pending());
        e.f.pump(2);
        e.st().attention = Some(r#"{"items":[{"id":"s","kind":"review-status","repo":"one/repo","prNumber":7,"title":"Docs"}]}"#.into());
        e.with(|s, cx| s.refresh(cx));
        e.f.pump(3);
        assert_eq!(e.st().attention_reads, 2);
        assert_eq!(e.with(|s, _| s.pulls.len()), 1);
        e.act(STATUS_PULL, first);
        assert_eq!(window.top().as_ref(), Some(&e.s));
        let doc = e.draw();
        assert!(find_text(&doc, pull_attention_kind_title(PullAttentionKind::Status)).is_some());
        assert_eq!(find_text(&doc, "Fix the guard"), None);
        // A failed read says so and keeps the list.
        e.st().attention = Some("not json".into());
        e.with(|s, cx| s.refresh(cx));
        e.f.pump(3);
        assert!(e.with(|s, _| s.attention_error.is_some()));
        assert_eq!(e.with(|s, _| s.pulls.len()), 1);
        close_window(&window);
    }
    {
        // A server without the route reads nothing and counts nothing, and offers no Security screen.
        let e = setup(Stub::default(), "manage", 4);
        e.f.pump(3);
        assert_eq!(e.st().attention_reads, 0);
        assert!(!e.with(|s, _| s.attention_loaded || s.attention_poller.running));
        assert_eq!(pull_arg(&e.draw(), 0), None);
        let mut info = HeaderInfo::default();
        e.with(|s, cx| s.header(cx, &mut info));
        assert!(info.buttons.iter().all(|b| b.action != STATUS_SECURITY));
    }
    // One that lists pull requests and their rounds offers it in the header.
    let e = setup(stub(|s| s.sessions = Some("[]".into())), "manage", 7);
    e.f.pump(3);
    let mut info = HeaderInfo::default();
    e.with(|s, cx| s.header(cx, &mut info));
    assert!(info.buttons.iter().any(|b| b.action == STATUS_SECURITY));
}

#[test]
fn an_attention_read_cancelled_by_navigation_resumes() {
    CLOCK_NOW.with(|c| c.set(100000));
    let e = setup_with(stub(|s| {
        s.sessions = Some("[]".into());
        s.block_attention = true;
        s.blocking = true;
    }), "manage", 5, Some(fake_clock));
    e.f.pump(2);
    assert!(e.stub.entered.wait(10000));
    assert!(e.attention_pending());
    assert!(!e.with(|s, _| s.attention_loaded));
    e.with(|s, cx| s.visible(cx, false));
    assert!(!e.attention_pending());
    assert!(!e.with(|s, _| s.attention_poller.running));
    e.stub.resume.set();
    settle();
    assert!(!e.with(|s, _| s.attention_loaded));
    // Return at the same instant: cancellation must not throttle the replacement read.
    e.with(|s, cx| s.visible(cx, true));
    e.f.pump(3);
    assert_eq!(e.st().attention_reads, 2);
    assert!(e.with(|s, _| s.attention_loaded));
    assert!(!e.attention_pending());
}

#[test]
fn attention_respects_retry_after_across_refresh_and_navigation_and_polls_at_expiry() {
    CLOCK_NOW.with(|c| c.set(100000));
    let e = setup_with(stub(|s| {
        s.sessions = Some("[]".into());
        s.attention_status = 429;
        s.attention_retry_after = Some("120".into());
    }), "manage", 5, Some(fake_clock));
    e.f.pump(3);
    assert!(e.with(|s, _| s.attention_error.is_some()));
    assert!(!e.with(|s, _| s.attention_loaded));
    assert_eq!(e.with(|s, _| (s.attention_poller.retry_after, s.poller.retry_after)), (120.0, -1.0));
    advance_clock(119000);
    e.with(|s, cx| s.timer(cx, STATUS_ATTENTION_POLL));
    assert!(!e.attention_pending());
    e.with(|s, cx| s.load(cx));
    e.f.pump(2);
    assert!(!e.attention_pending());
    e.with(|s, cx| s.refresh(cx));
    e.f.pump(2);
    assert!(!e.attention_pending());
    e.with(|s, cx| {
        s.visible(cx, false);
        s.visible(cx, true);
    });
    e.f.pump(2);
    assert!(!e.attention_pending());
    assert_eq!(e.st().attention_reads, 1);
    {
        let mut st = e.st();
        st.attention_status = 0;
        st.attention_retry_after = None;
    }
    advance_clock(1000);
    e.with(|s, cx| s.timer(cx, STATUS_ATTENTION_POLL));
    e.f.pump(1);
    assert_eq!(e.st().attention_reads, 2);
    assert!(e.with(|s, _| s.attention_loaded && s.attention_error.is_none()));
    advance_clock(29999);
    e.with(|s, cx| s.timer(cx, STATUS_ATTENTION_POLL));
    assert!(!e.attention_pending());
    advance_clock(1);
    e.with(|s, cx| s.timer(cx, STATUS_ATTENTION_POLL));
    e.f.pump(1);
    assert_eq!(e.st().attention_reads, 3);
}
