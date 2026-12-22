//! Screenshots of the real main window, for comparing the look before and after a visual change. Ignored by a normal
//! `cargo test`; run them with
//!
//! ```text
//! cargo test -p briareus screenshot -- --ignored --nocapture
//! ```
//!
//! Each shot opens the main window (sidebar and content pane, 1400x800 at 96 DPI) hidden on the tests' own desktop
//! (see `testing::headless`), over a fake server that answers with the mockup's data ([`FakeServer`]), forces the dark
//! or light palette, runs `setup` to navigate, lets the window settle and writes `<name>.png` into the directory
//! named by `BRIAREUS_SHOTS_DIR` (default `%TEMP%\briareus-shots`). Nothing reaches a real server.
//!
//! # Adding a shot
//!
//! ```ignore
//! #[test]
//! #[ignore = "screenshot: run with --ignored"]
//! fn screenshot_my_screen() {
//!     shoot("my-screen-dark", Mode::Dark, |shot| {
//!         shot.open_project("okanet/okacore"); // sidebar navigation, see `Shot`
//!         shot.detail(crate::screens::status::new());
//!     });
//! }
//! ```
//!
//! The fake server's answers are in [`FakeServer::answer`]: add a URL there (and its route to [`routes`]) for a screen
//! that reads something new.

use crate::app;
use crate::screens::ScreenRef;
use crate::screens::projects::{ACT_BACK, ACT_BOARD, ACT_OPEN_PROJECT, ACT_OPEN_SESSION};
use crate::screens::pulls::list_search::ID_PULL_SEARCH;
use crate::store::{self, with_store};
use crate::testing::{self, ScreenFixture};
use briareus_core::api::{TransportRequest, TransportResponse};
use briareus_core::cache::DiskCache;
use briareus_core::models::Route;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC,
    DeleteObject, GetDC, HDC, HGDIOBJ, RDW_ALLCHILDREN, RDW_ERASE, RDW_FRAME, RDW_INVALIDATE, RDW_UPDATENOW, RedrawWindow,
    ReleaseDC, SRCCOPY, SelectObject,
};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_ContainerFormatPng, GUID_WICPixelFormat32bppBGRA, IWICBitmapFrameEncode,
    IWICImagingFactory, WICBitmapEncoderNoCache,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetClientRect, MSG, PM_REMOVE, PeekMessageW, SW_SHOWNA, SetDlgItemTextW, ShowWindow, TranslateMessage,
};
use windows::core::{HSTRING, w};

// MARK: - The harness

/// The window's client size, in pixels at 96 DPI.
const WIDTH: i32 = 1400;
const HEIGHT: i32 = 800;

/// The palette a shot is taken in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Dark,
    Light,
}

/// Opens the main window over the fake server in `mode`, runs `setup`, settles, and writes `<name>.png` into
/// [`shots_dir`]; asserts the picture is not blank. Returns its path.
pub fn shoot(name: &str, mode: Mode, setup: impl FnOnce(&Shot)) -> PathBuf {
    shoot_with(name, mode, setup, |_| {})
}

/// [`shoot`], running `last` after the window settles and right before the capture, with no messages pumped in
/// between: for a pointer hover, which the hidden desktop's next WM_MOUSELEAVE would clear.
pub fn shoot_with(name: &str, mode: Mode, setup: impl FnOnce(&Shot), last: impl FnOnce(&Shot)) -> PathBuf {
    shoot_over(name, mode, routes(), setup, last)
}

fn shoot_over(name: &str, mode: Mode, routes: Vec<Route>, setup: impl FnOnce(&Shot), last: impl FnOnce(&Shot)) -> PathBuf {
    let shot = Shot::open(mode, routes);
    shot.settle();
    setup(&shot);
    shot.settle();
    last(&shot);
    let path = shots_dir().join(format!("{name}.png"));
    let (pixels, w, h) = capture(shot.hwnd);
    let colours = distinct_colours(&pixels);
    write_png(&path, &pixels, w, h);
    println!("screenshot {} ({w}x{h}, {colours}+ colours)", path.display());
    assert!(colours > 16, "{name}: the picture is blank ({colours} colours)");
    drop(shot);
    path
}

/// Where the pictures go: `BRIAREUS_SHOTS_DIR`, else `%TEMP%\briareus-shots`.
pub fn shots_dir() -> PathBuf {
    let dir = std::env::var_os("BRIAREUS_SHOTS_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("briareus-shots"));
    std::fs::create_dir_all(&dir).expect("the screenshot directory can be made");
    dir
}

/// The open window and its fake server, for a shot's `setup` to navigate.
pub struct Shot {
    pub fixture: ScreenFixture,
    pub hwnd: HWND,
    cache_dir: PathBuf,
}

impl Shot {
    fn open(mode: Mode, routes: Vec<Route>) -> Shot {
        // SAFETY: COM for WIC on this test thread; a second call on the thread is harmless.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
        let fixture = ScreenFixture::new(routes);
        let server = Arc::new(FakeServer::new());
        fixture.wrap_transport(move |_, r| server.answer(r));
        let cache_dir = std::env::temp_dir().join(format!("briareus-shots-cache-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&cache_dir);
        let cache = Arc::new(DiskCache::new(cache_dir.clone()));
        with_store(|s| {
            s.cache = Some(cache);
            s.server = Some("https://example.com".to_string());
            s.device.id = "screenshot-device".to_string();
        });
        crate::theme::theme_init();
        crate::theme::theme_force_dark(Some(mode == Mode::Dark));
        let hwnd = app::open_test_window(WIDTH, HEIGHT);
        // SAFETY: our own window, shown without activation on the tests' desktop.
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOWNA);
        }
        Shot { fixture, hwnd, cache_dir }
    }

    /// Runs the window's messages and the store's completions until no request has come back for a while (at most
    /// a few seconds), so every pane shows what it read.
    pub fn settle(&self) {
        let end = Instant::now() + Duration::from_millis(4000);
        let mut quiet_since = Instant::now();
        while Instant::now() < end {
            let mut msg = MSG::default();
            // SAFETY: an ordinary message loop over this thread's windows.
            unsafe {
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
            if store::dispatch() > 0 {
                quiet_since = Instant::now();
            }
            if quiet_since.elapsed() > Duration::from_millis(400) {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// The screen on top of the sidebar.
    pub fn sidebar(&self) -> ScreenRef {
        app::sidebar_pane().and_then(|p| p.top()).expect("the sidebar shows a screen")
    }

    /// Fires `action` on the sidebar's top screen.
    pub fn sidebar_action(&self, action: i32, arg: isize) {
        testing::action(&self.sidebar(), action, arg);
        self.settle();
    }

    /// From "All projects", opens the project with this repository (its conversations in the sidebar).
    pub fn open_project(&self, repo: &str) {
        let i = FakeServer::projects().iter().position(|p| p.0 == repo).expect("a project of the fake server");
        self.sidebar_action(ACT_OPEN_PROJECT, i as isize);
    }

    /// Inside a project, opens its board (the Pull requests tab) in the content pane.
    pub fn open_board(&self) {
        self.sidebar_action(ACT_BOARD, 0);
    }

    /// Inside a project, opens its `index`th conversation in the content pane.
    pub fn open_session(&self, index: usize) {
        self.sidebar_action(ACT_OPEN_SESSION, index as isize);
    }

    /// Moves the pointer over the content pane's first item that fires `action`, so it paints hovered; call it from
    /// [`shoot_with`]'s `last`, since pumping messages afterwards lets the pane's WM_MOUSELEAVE clear the hover.
    pub fn hover_detail(&self, action: i32) {
        use windows::Win32::Foundation::{LPARAM, WPARAM};
        use windows::Win32::UI::WindowsAndMessaging::{SendMessageW, WM_MOUSEMOVE};
        let pane = app::detail_pane().expect("the content pane");
        let item = pane.with_doc(|d| d.items.iter().find(|i| i.action == action).map(|i| i.rc)).expect("an item with the action");
        let content = pane.content_rect();
        let padding = (content.right - content.left - pane.content_width()) / 2;
        let (x, y) = (padding + item.left + crate::theme::px(200), content.top + (item.top + item.bottom) / 2 - pane.scroll_y());
        let lp = ((y as u32 & 0xFFFF) << 16) | (x as u32 & 0xFFFF);
        // SAFETY: a mouse message to our own pane window.
        unsafe {
            SendMessageW(pane.hwnd(), WM_MOUSEMOVE, Some(WPARAM(0)), Some(LPARAM(lp as isize)));
        }
    }

    /// Inside a project, goes back to "All projects".
    pub fn back_to_projects(&self) {
        self.sidebar_action(ACT_BACK, 0);
    }

    /// Shows any screen in the content pane.
    pub fn detail(&self, screen: ScreenRef) {
        app::show_detail(screen);
        self.settle();
    }
}

impl Drop for Shot {
    fn drop(&mut self) {
        app::close_test_window();
        if let Some(c) = with_store(|s| s.cache.take()) {
            c.remove_all();
        }
        let _ = std::fs::remove_dir_all(&self.cache_dir);
        crate::theme::theme_force_dark(None);
    }
}

// MARK: - Capture

#[link(name = "user32")]
unsafe extern "system" {
    fn PrintWindow(hwnd: HWND, hdc: HDC, flags: u32) -> i32;
}
const PW_CLIENTONLY: u32 = 1;
const PW_RENDERFULLCONTENT: u32 = 2;

/// The window's client area, panes and controls included, as top-down BGRA rows.
fn capture(hwnd: HWND) -> (Vec<u8>, i32, i32) {
    let mut rc = RECT::default();
    // SAFETY: GDI on our own window; every object made here is freed before returning.
    unsafe {
        let _ = RedrawWindow(Some(hwnd), None, None, RDW_INVALIDATE | RDW_ERASE | RDW_FRAME | RDW_ALLCHILDREN | RDW_UPDATENOW);
        let _ = GetClientRect(hwnd, &mut rc);
        let (w, h) = (rc.right - rc.left, rc.bottom - rc.top);
        let window_dc = GetDC(Some(hwnd));
        let mem = CreateCompatibleDC(Some(window_dc));
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let dib = CreateDIBSection(Some(mem), &info, DIB_RGB_COLORS, &mut bits, None, 0).expect("a DIB section");
        let old = SelectObject(mem, HGDIOBJ(dib.0));
        let len = (w * h * 4) as usize;
        let read = |bits: *mut core::ffi::c_void| std::slice::from_raw_parts(bits as *const u8, len).to_vec();
        // DWM's copy of the window first; then what the window DC holds.
        let mut pixels = Vec::new();
        if PrintWindow(hwnd, mem, PW_CLIENTONLY | PW_RENDERFULLCONTENT) != 0 {
            pixels = read(bits);
        }
        if distinct_colours(&pixels) <= 16 {
            let _ = BitBlt(mem, 0, 0, w, h, Some(window_dc), 0, 0, SRCCOPY);
            pixels = read(bits);
        }
        SelectObject(mem, old);
        let _ = DeleteObject(HGDIOBJ(dib.0));
        let _ = DeleteDC(mem);
        ReleaseDC(Some(hwnd), window_dc);
        for px in pixels.chunks_exact_mut(4) {
            px[3] = 255;
        }
        (pixels, w, h)
    }
}

/// How many different colours a BGRA picture has, counted up to 1000.
fn distinct_colours(pixels: &[u8]) -> usize {
    let mut seen = std::collections::HashSet::new();
    for px in pixels.chunks_exact(4) {
        seen.insert((px[0], px[1], px[2]));
        if seen.len() >= 1000 {
            break;
        }
    }
    seen.len()
}

/// Encodes top-down BGRA rows as a PNG with WIC.
fn write_png(path: &std::path::Path, pixels: &[u8], w: i32, h: i32) {
    let _ = std::fs::remove_file(path);
    // SAFETY: WIC calls with buffers that outlive them; COM is initialized on this thread.
    unsafe {
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).expect("the WIC factory");
        let stream = factory.CreateStream().expect("a WIC stream");
        stream.InitializeFromFilename(&HSTRING::from(path.as_os_str()), 0x4000_0000 /* GENERIC_WRITE */).expect("the PNG file opens");
        let encoder = factory.CreateEncoder(&GUID_ContainerFormatPng, std::ptr::null()).expect("a PNG encoder");
        encoder.Initialize(&stream, WICBitmapEncoderNoCache).expect("the encoder starts");
        let mut frame: Option<IWICBitmapFrameEncode> = None;
        encoder.CreateNewFrame(&mut frame, std::ptr::null_mut()).expect("a frame");
        let frame = frame.expect("a frame");
        frame.Initialize(None).expect("the frame starts");
        frame.SetSize(w as u32, h as u32).expect("the frame's size");
        let mut format = GUID_WICPixelFormat32bppBGRA;
        frame.SetPixelFormat(&mut format).expect("the pixel format");
        frame.WritePixels(h as u32, (w * 4) as u32, pixels).expect("the pixels");
        frame.Commit().expect("the frame is written");
        encoder.Commit().expect("the PNG is written");
    }
}

// MARK: - The fake server

fn route(method: &str, path: &str) -> Route {
    Route { method: method.into(), path: path.into(), access: "read".into() }
}

/// What the fake server serves: what the sidebar, the board and a conversation read, and the message route that
/// gives a conversation its composer (never called by a shot).
fn routes() -> Vec<Route> {
    let mut routes: Vec<Route> =
        ["/projects", "/sessions", "/sessions/{sessionId}", "/pulls", "/pulls/{pr}", "/issues", "/issues/{issue}", "/actions"]
            .iter()
            .map(|p| route("GET", p))
            .collect();
    routes.push(route("POST", "/sessions/{sessionId}/messages"));
    // The errand a pull request's "Code review" pill starts (never called by a shot).
    routes.push(route("POST", "/actions"));
    routes
}

/// An ISO 8601 time `secs` ago, as the server writes them.
fn iso_ago(secs: i64) -> String {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    let t = now - secs;
    let (days, rem) = (t.div_euclid(86400), t.rem_euclid(86400));
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.000Z", rem / 3600, rem % 3600 / 60, rem % 60)
}

const MIN: i64 = 60;
const HOUR: i64 = 3600;
const DAY: i64 = 86400;

/// The mockup's data, answered by URL.
pub struct FakeServer;

impl FakeServer {
    fn new() -> FakeServer {
        FakeServer
    }

    /// (repo, label) of each project.
    fn projects() -> Vec<(&'static str, &'static str)> {
        vec![
            ("okanet/okacore", "OkaCore"),
            ("okanet/okastore", "OkaStore"),
            ("okanet/okaprojects", "OkaProjects"),
            ("okanet/bella-storefront", "Bella storefront"),
        ]
    }

    fn projects_json() -> String {
        let rows: Vec<String> = Self::projects()
            .iter()
            .map(|(repo, label)| format!(r#"{{"repo":"{repo}","label":"{label}","hasBoard":true}}"#))
            .collect();
        format!("[{}]", rows.join(","))
    }

    /// OkaCore's nine conversations: (id, title, provider, branch, status, waiting, age, parent, pull request).
    fn sessions_json() -> String {
        let rows = [
            ("s-run-main", "Run: main", "claude", "main", "running", false, 2 * MIN, "", 0),
            ("s-bella", "Bella Li storefront", "claude", "feat/storefront", "running", false, 14 * MIN, "s-run-main", 481),
            ("s-guest", "Guest checkout", "codex", "feat/guest-checkout", "running", false, 22 * MIN, "s-run-main", 479),
            ("s-epic", "Epic 5087", "claude", "epic/5087", "idle", true, HOUR, "", 0),
            ("s-checkout", "OkaStore checkout", "claude", "feat/checkout", "running", false, 3 * HOUR, "", 482),
            ("s-review", "OkaProjects review", "codex", "review/okaprojects", "idle", true, 5 * HOUR, "", 0),
            ("s-cart", "Cart performance", "claude", "perf/cart", "idle", false, DAY, "", 478),
            ("s-pricing", "Pricing rules refactor", "codex", "refactor/pricing", "idle", false, 2 * DAY, "", 477),
            ("s-docs", "Release notes", "claude", "docs/release-notes", "closed", false, 4 * DAY, "", 0),
        ];
        let rows: Vec<String> = rows
            .iter()
            .map(|(id, title, provider, branch, status, waiting, age, parent, pr)| {
                let mut o = format!(
                    r#"{{"id":"{id}","repo":"okanet/okacore","title":"{title}","provider":"{provider}","model":"opus","branch":"{branch}","status":"{status}","awaitingAnswer":{waiting},"createdAt":"{}""#,
                    iso_ago(*age)
                );
                if !parent.is_empty() {
                    o += &format!(r#","parentId":"{parent}""#);
                }
                if *id == "s-run-main" {
                    o += r#","orchestrator":true"#;
                }
                if *pr > 0 {
                    o += &format!(r#","prStatus":{{"number":{pr},"state":"open"}}"#);
                }
                o + "}"
            })
            .collect();
        format!(r#"{{"sessions":[{}]}}"#, rows.join(","))
    }

    /// OkaCore's five open pull requests.
    fn pulls_json() -> String {
        let rows = [
            (482, "Fix checkout total rounding", "feat/checkout", "bella", Some("success"), Some("APPROVED"), 35 * MIN, r#"[{"name":"bug","color":"d73a4a"}]"#),
            (481, "Update storefront copy", "content/storefront-copy", "nadia", Some("success"), None, 2 * HOUR, r#"[{"name":"content","color":"0e8a16"}]"#),
            (479, "Add guest checkout", "feat/guest-checkout", "bella", Some("pending"), None, 4 * HOUR, r#"[{"name":"feature","color":"a2eeef"}]"#),
            (478, "Improve cart performance", "perf/cart", "marco", Some("failure"), Some("CHANGES_REQUESTED"), DAY, r#"[{"name":"performance","color":"fbca04"}]"#),
            (477, "Refactor pricing rules", "refactor/pricing", "nadia", None, None, 3 * DAY, "[]"),
        ];
        let rows: Vec<String> = rows
            .iter()
            .map(|(n, title, branch, author, checks, decision, age, labels)| {
                let checks = checks.map_or("null".to_string(), |c| format!(r#""{c}""#));
                let decision = decision.map_or("null".to_string(), |c| format!(r#""{c}""#));
                format!(
                    r#"{{"number":{n},"title":"{title}","url":"https://github.com/okanet/okacore/pull/{n}","branch":"{branch}","baseBranch":"main","author":"{author}","draft":{},"assignees":[],"reviewers":[{{"user":"bella","state":"APPROVED"}}],"labels":{labels},"mergeable":"mergeable","checks":{checks},"reviewDecision":{decision},"updatedAt":"{}"}}"#,
                    *n == 477,
                    iso_ago(*age)
                )
            })
            .collect();
        let issues = [
            format!(r#"{{"number":5087,"title":"Checkout epic","author":"bella","assignees":["bella"],"labels":[{{"name":"epic","color":"5319e7"}}],"comments":4,"subIssues":{{"total":4,"completed":1}},"updatedAt":"{}"}}"#, iso_ago(HOUR)),
            format!(r#"{{"number":5090,"title":"Rounding drifts on discounted orders","author":"nadia","assignees":[],"labels":[{{"name":"bug","color":"d73a4a"}}],"comments":2,"updatedAt":"{}"}}"#, iso_ago(5 * HOUR)),
            format!(r#"{{"number":5094,"title":"Document the pricing rules","author":"marco","assignees":["marco"],"labels":[],"comments":0,"updatedAt":"{}"}}"#, iso_ago(2 * DAY)),
        ];
        format!(r#"{{"pulls":[{}],"issues":[{}],"syncedAt":"{}"}}"#, rows.join(","), issues.join(","), iso_ago(MIN))
    }

    /// A conversation with a couple of messages.
    fn session_json(id: &str) -> String {
        let events = [
            r#"{"seq":1,"kind":"user","t":"T1","text":"The checkout total is off by a cent when a discount applies. Can you find out why and fix it?"}"#,
            r#"{"seq":2,"kind":"text","t":"T2","text":"The total is rounded per line and then summed, so discounts lose the remainder. I'll round once, on the order total, and add a test for a 3-for-2 discount."}"#,
            r#"{"seq":3,"kind":"user","t":"T3","text":"Sounds good. Open a pull request when the tests pass."}"#,
            r#"{"seq":4,"kind":"text","t":"T4","text":"Done: **#482 Fix checkout total rounding** is open on `feat/checkout`, and its checks passed."}"#,
        ]
        .iter()
        .enumerate()
        .map(|(i, e)| e.replace(&format!("T{}", i + 1), &iso_ago(HOUR - (i as i64) * 5 * MIN)))
        .collect::<Vec<_>>()
        .join(",");
        format!(
            r#"{{"session":{{"id":"{id}","repo":"okanet/okacore","title":"OkaStore checkout","provider":"claude","model":"opus","branch":"feat/checkout","status":"idle","createdAt":"{}","prStatus":{{"number":482,"state":"open"}}}},"events":[{events}]}}"#,
            iso_ago(3 * HOUR)
        )
    }

    fn answer(&self, r: &TransportRequest<'_>) -> Result<TransportResponse, Option<String>> {
        let path = r.url.split("/api/v1/").nth(1).unwrap_or(r.url);
        let (path, _query) = path.split_once('?').unwrap_or((path, ""));
        let body = match path {
            "projects" => Self::projects_json(),
            "sessions" => Self::sessions_json(),
            "pulls" => Self::pulls_json(),
            "actions" => r#"{"actions":[{"id":"review","label":"Code review"}]}"#.to_string(),
            "pulls/482" => format!(
                r#"{{"pr":{{"number":482,"title":"Fix checkout total rounding","state":"open","url":"https://github.com/okanet/okacore/pull/482","branch":"feat/checkout","baseBranch":"main","author":"bella","checks":"success","reviewDecision":"APPROVED","mergeable":"mergeable","additions":48,"deletions":12,"changedFiles":3,"body":"Rounds once, on the order total.","updatedAt":"{}"}}}}"#,
                iso_ago(35 * MIN)
            ),
            p if p.starts_with("sessions/") => Self::session_json(p.trim_start_matches("sessions/").split('/').next().unwrap_or("")),
            _ => "{}".to_string(),
        };
        Ok(TransportResponse { status: 200, content_type: Some("application/json".to_string()), retry_after: None, body: body.into_bytes() })
    }
}

// MARK: - The shots

#[test]
#[ignore = "screenshot: run with --ignored"]
fn screenshot_project_pulls() {
    for (name, mode) in [("project-pulls-dark", Mode::Dark), ("project-pulls-light", Mode::Light)] {
        shoot(name, mode, |shot| {
            shot.open_project("okanet/okacore");
            shot.open_board();
        });
    }
}

#[test]
#[ignore = "screenshot: run with --ignored"]
fn screenshot_project_pulls_hover() {
    // The first pull request hovered: its accent fill and the "Code review" pill.
    for (name, mode) in [("project-pulls-hover-dark", Mode::Dark), ("project-pulls-hover-light", Mode::Light)] {
        shoot_with(
            name,
            mode,
            |shot| {
                shot.open_project("okanet/okacore");
                shot.open_board();
            },
            |shot| shot.hover_detail(crate::screens::pulls::internal::ACT_OPEN_PULL),
        );
    }
}

#[test]
#[ignore = "screenshot: run with --ignored"]
fn screenshot_project_pulls_search() {
    // The search box holding a word, over the rows it keeps.
    for (name, mode) in [("project-pulls-search-dark", Mode::Dark), ("project-pulls-search-light", Mode::Light)] {
        shoot(name, mode, |shot| {
            shot.open_project("okanet/okacore");
            shot.open_board();
            let pane = app::detail_pane().expect("the content pane");
            // SAFETY: the pane's own child edit; the text is static.
            unsafe { SetDlgItemTextW(pane.hwnd(), ID_PULL_SEARCH, w!("checkout")) }.expect("the search edit exists");
            shot.settle();
        });
    }
}

#[test]
#[ignore = "screenshot: run with --ignored"]
fn screenshot_project_issues_and_review() {
    for (name, tab) in [("project-issues-dark", crate::screens::pulls::internal::TAB_ISSUES), ("project-review-dark", crate::screens::pulls::internal::TAB_REVIEW)] {
        shoot(name, Mode::Dark, |shot| {
            shot.open_project("okanet/okacore");
            shot.open_board();
            let pane = app::detail_pane().expect("the content pane");
            testing::action(&pane.top().expect("the board"), crate::screens::pulls::internal::ACT_TAB, tab as isize);
            shot.settle();
        });
    }
}

#[test]
#[ignore = "screenshot: run with --ignored"]
fn screenshot_projects_list() {
    shoot("projects-list-dark", Mode::Dark, |shot| {
        shot.open_project("okanet/okacore");
        shot.open_board();
        shot.back_to_projects();
    });
}

#[test]
#[ignore = "screenshot: run with --ignored"]
fn screenshot_home() {
    shoot("home-dark", Mode::Dark, |_| {});
}

#[test]
#[ignore = "screenshot: run with --ignored"]
fn screenshot_conversation() {
    shoot("conversation-dark", Mode::Dark, |shot| {
        shot.open_project("okanet/okacore");
        // "OkaStore checkout", fifth on the server's list.
        shot.open_session(4);
    });
}

#[test]
#[ignore = "screenshot: run with --ignored"]
fn screenshot_sidebar_media() {
    use crate::media::MediaState;
    use crate::screens::projects::internal::set_test_media_state;
    // The harness starts no media watcher: the player shows a made-up track at 35%.
    set_test_media_state(Some(MediaState {
        available: true,
        playing: true,
        can_previous: true,
        can_toggle: true,
        can_next: true,
        has_volume: true,
        volume: 0.35,
        title: "Golden Hour".to_string(),
        artist: "Kyo Matsuo".to_string(),
        ..Default::default()
    }));
    for (name, mode) in [("sidebar-media-dark", Mode::Dark), ("sidebar-media-light", Mode::Light)] {
        shoot(name, mode, |shot| {
            shot.open_project("okanet/okacore");
            shot.open_board();
        });
    }
    set_test_media_state(None);
}

// MARK: - Every screen

/// Every route the app knows, so each screen is offered; the fake server answers what it has no data for with `{}`,
/// which shows a screen's empty state.
fn all_routes() -> Vec<Route> {
    briareus_core::api::ROUTES.iter().map(|r| route(r.method, &format!("/{}", r.path))).collect()
}

/// One shot of the screen `setup` opens with every route offered; a screen that fails is reported, not fatal, so the
/// rest still get their picture.
fn shoot_screen(name: &str, mode: Mode, setup: impl FnOnce(&Shot)) -> bool {
    let run = std::panic::AssertUnwindSafe(|| shoot_over(name, mode, all_routes(), setup, |_| {}));
    match std::panic::catch_unwind(run) {
        Ok(_) => true,
        Err(e) => {
            let why = e.downcast_ref::<String>().cloned().or_else(|| e.downcast_ref::<&str>().map(|s| s.to_string())).unwrap_or_default();
            println!("screenshot {name} FAILED: {why}");
            false
        }
    }
}

#[test]
#[ignore = "screenshot: run with --ignored"]
fn screenshot_every_screen() {
    use crate::screens;
    use crate::screens::projects::{ACT_NEW, ACT_SETTINGS};
    use crate::screens::settings::internal as settings;
    let settings_form = |action: i32| {
        move |shot: &Shot| {
            shot.sidebar_action(ACT_SETTINGS, 0);
            shot.sidebar_action(action, 0);
        }
    };
    let mut failed = Vec::new();
    let mut take = |name: &str, mode: Mode, setup: &dyn Fn(&Shot)| {
        if !shoot_screen(name, mode, setup) {
            failed.push(name.to_string());
        }
    };
    take("settings-dark", Mode::Dark, &|shot| shot.sidebar_action(ACT_SETTINGS, 0));
    take("settings-light", Mode::Light, &|shot| shot.sidebar_action(ACT_SETTINGS, 0));
    take("settings-new-project-dark", Mode::Dark, &settings_form(settings::ACT_NEW_PROJECT));
    take("settings-new-project-light", Mode::Light, &settings_form(settings::ACT_NEW_PROJECT));
    take("settings-new-provider-dark", Mode::Dark, &settings_form(settings::ACT_NEW_PROVIDER));
    take("settings-new-ssh-dark", Mode::Dark, &settings_form(settings::ACT_NEW_SSH));
    take("settings-new-forge-dark", Mode::Dark, &settings_form(settings::ACT_NEW_FORGE));
    take("settings-new-github-dark", Mode::Dark, &settings_form(settings::ACT_NEW_GITHUB));
    take("settings-new-envoyer-dark", Mode::Dark, &settings_form(settings::ACT_NEW_ENVOYER));
    take("settings-new-mail-dark", Mode::Dark, &settings_form(settings::ACT_NEW_MAIL));
    take("settings-home-assistant-dark", Mode::Dark, &settings_form(settings::ACT_OPEN_HOME));
    take("settings-personal-connections-dark", Mode::Dark, &settings_form(settings::ACT_PERSONAL_CONNECTIONS));
    take("new-session-dark", Mode::Dark, &|shot| {
        shot.open_project("okanet/okacore");
        shot.sidebar_action(ACT_NEW, 0);
    });
    take("pull-detail-dark", Mode::Dark, &|shot| {
        shot.open_project("okanet/okacore");
        shot.open_board();
        let pane = app::detail_pane().expect("the content pane");
        testing::action(&pane.top().expect("the board"), crate::screens::pulls::internal::ACT_OPEN_PULL, 0);
        shot.settle();
    });
    take("issue-detail-dark", Mode::Dark, &|shot| {
        shot.open_project("okanet/okacore");
        shot.open_board();
        let pane = app::detail_pane().expect("the content pane");
        let board = pane.top().expect("the board");
        testing::action(&board, crate::screens::pulls::internal::ACT_TAB, crate::screens::pulls::internal::TAB_ISSUES as isize);
        shot.settle();
        testing::action(&pane.top().expect("the board"), crate::screens::pulls::internal::ACT_OPEN_ISSUE, 0);
        shot.settle();
    });
    type Make = fn() -> ScreenRef;
    let screens: [(&str, Make); 10] = [
        ("status", screens::status::new),
        ("dashboard", screens::dashboard::new),
        ("findings", screens::findings::new),
        ("ssh-servers", screens::ssh_servers::new),
        ("server-resources", screens::server_resources::new),
        ("security", screens::security::new),
        ("ci", screens::ci::new),
        ("home-assistant", screens::home_assistant::new),
        ("pairing", screens::pairing::new),
        ("mail-settings", screens::mail::mail_settings_screen_new),
    ];
    for (name, make) in screens {
        take(&format!("{name}-dark"), Mode::Dark, &|shot| {
            shot.open_project("okanet/okacore");
            shot.detail(make());
        });
    }
    take("status-light", Mode::Light, &|shot| {
        shot.open_project("okanet/okacore");
        shot.detail(screens::status::new());
    });
    take("dashboard-light", Mode::Light, &|shot| {
        shot.open_project("okanet/okacore");
        shot.detail(screens::dashboard::new());
    });
    assert!(failed.is_empty(), "screens that failed: {failed:?}");
}

