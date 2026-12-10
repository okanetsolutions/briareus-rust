//! Port of tests/app_sidebar_tests.c (Swift #113 parity): the real sidebar layouts with pane input and scrollbar
//! handling, the pinned strip, the native footer buttons, Findings gating and recounting; plus the list's own read,
//! empty, failed, saved and read-only states.

use crate::screens::projects::{self, ACT_OPEN_PROJECT, ACT_SETTINGS, ACT_SIGN_OUT, ACT_SSH};
use crate::store::with_store;
use crate::testing::{self, ScreenFixture};
use briareus_core::models::Route;
use windows::Win32::Graphics::Gdi::{RDW_INVALIDATE, RDW_UPDATENOW, RedrawWindow};
use windows::Win32::UI::WindowsAndMessaging::{GetDlgItem, IsWindowVisible, SendMessageW};

fn routes() -> Vec<Route> {
    [("GET", "/projects", "read"), ("GET", "/settings/ssh/servers", "admin"), ("GET", "/ssh/requests", "manage")]
        .iter()
        .map(|(m, p, a)| Route { method: m.to_string(), path: p.to_string(), access: a.to_string() })
        .collect()
}

/// Paints the pane now, as WM_PAINT would.
fn paint(pane: &crate::pane::Pane) {
    // SAFETY: the fixture's own window.
    unsafe {
        let _ = RedrawWindow(Some(pane.hwnd()), None, None, RDW_INVALIDATE | RDW_UPDATENOW);
    }
}

fn thirty_projects() -> String {
    let rows: Vec<String> = (0..30).map(|i| format!(r#"{{"id":{},"repo":"o/r{i}","name":"Project {i}"}}"#, i + 1)).collect();
    format!("[{}]", rows.join(","))
}

#[test]
fn project_sidebar_lists_the_projects_it_reads() {
    let mut f = ScreenFixture::new(routes());
    f.state().read_response = Some(thirty_projects());
    let s = projects::new();
    let pane = f.mount(&s);
    s.with(|s, cx| s.refresh(cx));
    f.pump(1);
    let doc = testing::draw(&s);
    let rows = doc.items.iter().filter(|i| i.action == ACT_OPEN_PROJECT).count();
    assert_eq!(rows, 30);
    let row = testing::find(&doc, "o/r2").expect("a row per project");
    assert_eq!(doc.items[row].arg, 2);
    assert!(testing::find(&doc, "Loading projects\u{2026}").is_none());
    // A click opens the project's conversations over the list.
    testing::click(&s, "o/r2");
    assert_eq!(pane.top().and_then(|t| t.id().map(str::to_string)).as_deref(), Some("sessions:o/r2"));
    assert!(s.is_live());
}

/// Runs this thread's window messages (timers included) until `done` holds or `ms` pass; whether it held.
fn run_messages_until(ms: u64, mut done: impl FnMut() -> bool) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{DispatchMessageW, MSG, PM_REMOVE, PeekMessageW, TranslateMessage};
    let end = std::time::Instant::now() + std::time::Duration::from_millis(ms);
    while std::time::Instant::now() < end {
        let mut msg = MSG::default();
        // SAFETY: an ordinary message loop on this thread's own windows.
        unsafe {
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        crate::store::dispatch();
        if done() {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    done()
}

/// A project opened from the list with the mouse reads its conversations at once. The list hears it is hidden only once
/// its click returns, just after the conversations started their poll on the same window; its stop must not end that
/// poll, which left them "Loading…" until the window was next activated.
#[test]
fn a_project_opened_from_the_list_reads_its_conversations_at_once() {
    use crate::theme::px;
    use windows::Win32::UI::WindowsAndMessaging::{WM_LBUTTONDOWN, WM_LBUTTONUP};
    let mut routes = routes();
    routes.push(Route { method: "GET".into(), path: "/sessions".into(), access: "read".into() });
    let mut f = ScreenFixture::new(routes);
    f.state().read_response = Some(thirty_projects());
    let s = projects::new();
    let pane = f.mount(&s);
    // The list is the pane's root and polls as it does in the app: its first read comes from its own poll timer.
    pane.set_root(Some(s.clone()));
    let listed = run_messages_until(2000, || testing::find(&testing::draw(&s), "o/r2").is_some());
    assert!(listed, "the list's poll read the projects (reads: {})", f.reads());
    paint(&pane);
    let before = f.reads();
    f.state().read_response = Some("[]".to_string());
    // A real click on the row, through the pane's window as the mouse sends it.
    let row = pane
        .with_doc(|d| d.items.iter().position(|i| i.action == ACT_OPEN_PROJECT && i.arg == 2))
        .expect("the row of o/r2");
    let rc = pane.with_doc(|d| d.items[row].rc);
    let content = pane.content_rect();
    let (x, y) = (px(10) + (rc.left + rc.right) / 2, content.top + (rc.top + rc.bottom) / 2 - pane.scroll_y());
    let lparam = windows::Win32::Foundation::LPARAM(((y as u32 as usize & 0xffff) << 16 | (x as u32 as usize & 0xffff)) as isize);
    // SAFETY: mouse messages to the fixture's own window.
    unsafe {
        SendMessageW(pane.hwnd(), WM_LBUTTONDOWN, Some(windows::Win32::Foundation::WPARAM(0)), Some(lparam));
        SendMessageW(pane.hwnd(), WM_LBUTTONUP, Some(windows::Win32::Foundation::WPARAM(0)), Some(lparam));
    }
    assert_eq!(pane.top().and_then(|t| t.id().map(str::to_string)).as_deref(), Some("sessions:o/r2"));
    let read = run_messages_until(2000, || f.reads() > before);
    assert!(read, "the conversations were read without the window being activated again");
}

#[test]
fn project_sidebar_says_when_there_are_none_or_it_failed() {
    let mut f = ScreenFixture::new(routes());
    f.state().read_response = Some("[]".to_string());
    let s = projects::new();
    f.mount(&s);
    let doc = testing::draw(&s);
    assert!(testing::find(&doc, "Loading projects\u{2026}").is_some());
    s.with(|s, cx| s.refresh(cx));
    f.pump(1);
    let doc = testing::draw(&s);
    assert!(doc.items.iter().any(|i| i.text.as_deref().is_some_and(|t| {
        t.starts_with("No projects yet.") && t.contains("Settings \u{2192} Projects")
    })));
    f.state().read_status = 503;
    f.state().read_response = Some(r#"{"error":"Projects are unavailable"}"#.to_string());
    s.with(|s, cx| s.refresh(cx));
    f.pump(1);
    let doc = testing::draw(&s);
    assert!(doc.items.iter().any(|i| i.text.as_deref().is_some_and(|t| t.contains("Projects are unavailable"))));
    assert!(!doc.items.iter().any(|i| i.text.as_deref().is_some_and(|t| t.starts_with("No projects yet."))));
}

#[test]
fn project_sidebar_opens_on_the_saved_list_and_saves_what_the_server_answers() {
    use briareus_core::cache::DiskCache;
    use briareus_core::json::Json;
    use std::sync::Arc;
    let mut f = ScreenFixture::new(routes());
    let dir = std::env::temp_dir().join(format!("briareus-projects-cache-{}", std::process::id()));
    let cache = Arc::new(DiskCache::new(&dir));
    cache.store(&Json::parse_str(r#"[{"id":1,"repo":"o/saved","name":"Saved"}]"#).unwrap(), "projects");
    with_store(|s| s.cache = Some(cache.clone()));
    // The server is slow to answer: the saved list shows meanwhile.
    f.state().read_response = Some(r#"[{"id":2,"repo":"o/fresh","name":"Fresh"}]"#.to_string());
    let s = projects::new();
    f.mount(&s);
    s.with(|s, cx| s.refresh(cx));
    let doc = testing::draw(&s);
    assert!(testing::find(&doc, "o/saved").is_some());
    assert!(testing::find(&doc, "Loading projects\u{2026}").is_none());
    f.pump(1);
    let doc = testing::draw(&s);
    assert!(testing::find(&doc, "o/fresh").is_some() && testing::find(&doc, "o/saved").is_none());
    let saved = cache.value("projects").expect("the answer is saved");
    assert_eq!(saved.items().first().and_then(|p| p.get("repo").str()), Some("o/fresh"));
    cache.remove_all();
    with_store(|s| s.cache = None);
}

#[test]
fn a_read_only_token_is_told_so() {
    let mut f = ScreenFixture::new(routes());
    with_store(|s| s.device.permission = "read".to_string());
    let s = projects::new();
    f.mount(&s);
    let doc = testing::draw(&s);
    assert!(testing::find(&doc, "\u{1F512} Read-only access").is_some());
}

#[test]
fn sidebar_native_footer_buttons_route_settings() {
    let mut f = ScreenFixture::new(routes());
    f.state().read_response = Some(thirty_projects());
    let s = projects::new();
    let pane = f.mount(&s);
    // The footer's native buttons are placed by the pane's paint, so the screen goes on the pane's stack and paints.
    pane.set_root(Some(s.clone()));
    s.with(|s, cx| s.refresh(cx));
    f.pump(1);
    paint(&pane);
    let hwnd = pane.hwnd();
    // SAFETY: reads and messages to the fixture's own windows.
    unsafe {
        for action in [ACT_SSH, ACT_SETTINGS, ACT_SIGN_OUT] {
            let button = GetDlgItem(Some(hwnd), action).unwrap_or_default();
            assert!(!button.is_invalid());
            assert!(IsWindowVisible(button).as_bool());
        }
        assert!(s.with(|s, cx| s.key(cx, 0x09, false, false)).unwrap());
        let gear = GetDlgItem(Some(hwnd), ACT_SETTINGS).unwrap_or_default();
        SendMessageW(gear, 0x00F5 /* BM_CLICK */, None, None);
        // Settings reads the offered SSH catalog; consume it before destroying the fixture dispatcher.
        f.pump(1);
        assert_eq!(pane.top().and_then(|t| t.id().map(str::to_string)).as_deref(), Some("settings"));
        assert!(!IsWindowVisible(gear).as_bool());
        pane.pop();
        paint(&pane);
        assert!(IsWindowVisible(gear).as_bool());
    }
}

// MARK: - The C suite's sidebar fixture: a visible 1000x2400 popup holding a sidebar pane, and a saved-response cache

mod scroll {
    use super::{paint, routes};
    use crate::doc::Doc;
    use crate::pane::Pane;
    use crate::screens::ScreenRef;
    use crate::screens::projects::{
        self, ACT_BACK, ACT_DASHBOARD, ACT_FINDINGS, ACT_NEW, ACT_OPEN_PROJECT, ACT_PICK, ACT_SETTINGS, ACT_SIGN_OUT,
        ACT_SSH, ACT_STATUS, ACT_WHATSAPP, SessionsScreen,
    };
    use crate::store::with_store;
    use crate::testing::{self, ScreenFixture};
    use crate::theme::{px, theme_dpi, theme_set_dpi};
    use briareus_core::cache::DiskCache;
    use briareus_core::json::Json;
    use briareus_core::models::{Project, Session};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT, WPARAM};
    use windows::Win32::Graphics::Gdi::{ClientToScreen, GetDC, MapWindowPoints, ReleaseDC};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::Controls::{DRAWITEMSTRUCT, ODS_FLAGS, ODS_FOCUS, ODS_SELECTED, ODT_BUTTON, ODT_LISTBOX};
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetFocus, VK_ESCAPE, VK_NEXT, VK_PRIOR, VK_TAB};
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, GetClientRect, GetDlgItem, GetWindowRect, GetWindowTextW, IsWindowVisible,
        SW_SHOWNA, SendMessageW, ShowWindow, WHEEL_DELTA, WINDOW_EX_STYLE, WM_DRAWITEM, WM_KEYDOWN,
        WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WS_POPUP,
    };
    use windows::core::w;

    static DIRS: AtomicUsize = AtomicUsize::new(0);

    struct Sidebar {
        f: ScreenFixture,
        pane: Pane,
        parent: HWND,
        cache: Arc<DiskCache>,
    }

    impl Drop for Sidebar {
        fn drop(&mut self) {
            self.pane.set_root(None);
            self.pane.destroy();
            // SAFETY: the window this fixture created.
            unsafe {
                let _ = DestroyWindow(self.parent);
            }
            self.cache.remove_all();
            let _ = std::fs::remove_dir(self.cache.directory());
        }
    }

    fn lparam(x: i32, y: i32) -> LPARAM {
        LPARAM(((y as u16 as isize) << 16) | (x as u16 as isize))
    }
    fn send(hwnd: HWND, msg: u32, wp: usize, lp: LPARAM) -> isize {
        // SAFETY: a message to one of the fixture's windows.
        unsafe { SendMessageW(hwnd, msg, Some(WPARAM(wp)), Some(lp)).0 }
    }

    fn start() -> Sidebar {
        let mut f = ScreenFixture::new(routes());
        let dir = std::env::temp_dir()
            .join(format!("briareus-sidebar-tests-{}-{}", std::process::id(), DIRS.fetch_add(1, Ordering::SeqCst)));
        let cache = Arc::new(DiskCache::new(&dir));
        cache.remove_all();
        with_store(|s| s.cache = Some(cache.clone()));
        // The fixture's own pane makes the theme; this suite draws into a sidebar pane of its own.
        let host = projects::new();
        f.mount(&host);
        // SAFETY: plain window creation; destroyed by Drop.
        let parent = unsafe {
            let instance = GetModuleHandleW(None).ok().map(|m| m.into());
            CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), w!("Sidebar scroll fixture"), WS_POPUP, 0, 0, 1000, 2400, None, None, instance, None)
                .expect("the fixture window")
        };
        let pane = Pane::create(parent, true);
        // SAFETY: the window just created.
        unsafe {
            let _ = ShowWindow(parent, SW_SHOWNA);
        }
        pane.show(true);
        Sidebar { f, pane, parent, cache }
    }

    fn resize(pane: &Pane, width: i32, height: i32) {
        pane.set_bounds(&RECT { left: 0, top: 0, right: px(width), bottom: px(height) });
        paint(pane);
    }

    fn action_item(doc: &Doc, action: i32, arg: isize) -> usize {
        doc.items.iter().position(|i| i.action == action && i.arg == arg).unwrap_or_else(|| panic!("no item {action}/{arg}"))
    }

    fn item_center(pane: &Pane, index: usize) -> POINT {
        let rc = pane.with_doc(|d| d.items[index].rc);
        let content = pane.content_rect();
        POINT { x: px(10) + (rc.left + rc.right) / 2, y: content.top + (rc.top + rc.bottom) / 2 - pane.scroll_y() }
    }

    fn click(pane: &Pane, pt: POINT) {
        send(pane.hwnd(), WM_LBUTTONDOWN, 0, lparam(pt.x, pt.y));
        send(pane.hwnd(), WM_LBUTTONUP, 0, lparam(pt.x, pt.y));
        paint(pane);
    }

    fn wheel(pane: &Pane, delta: i32) {
        let mut pt = POINT { x: px(40), y: px(100) };
        // SAFETY: maps a point of the fixture's own window.
        unsafe {
            let _ = ClientToScreen(pane.hwnd(), &mut pt);
        }
        send(pane.hwnd(), WM_MOUSEWHEEL, ((delta as i16 as u16) as usize) << 16, lparam(pt.x, pt.y));
        paint(pane);
    }

    fn key(pane: &Pane, vk: u16) {
        send(pane.hwnd(), WM_KEYDOWN, vk as usize, LPARAM(0));
        paint(pane);
    }

    fn load_projects(s: &Sidebar) -> ScreenRef {
        let rows: Vec<String> = (0..30).map(|i| format!(r#"{{"id":{},"repo":"o/r{i}","name":"Project {i}"}}"#, i + 1)).collect();
        s.f.state().read_response = Some(format!("[{}]", rows.join(",")));
        let root = projects::new();
        s.pane.set_root(Some(root.clone()));
        root.with(|r, cx| r.refresh(cx));
        s.f.pump(1);
        s.f.state().read_response = None;
        root
    }

    fn new_sessions() -> ScreenRef {
        let project = Project { repo: "o/r".into(), ..Default::default() };
        let s = projects::sessions::new(&project);
        s.with_as(|s: &mut SessionsScreen, _| {
            s.sessions = (0..30)
                .map(|i| {
                    let row = format!(r#"{{"id":"s{i}","repo":"o/r","title":"Conversation","status":"idle"}}"#);
                    Session::parse(&Json::parse_str(&row).unwrap()).unwrap()
                })
                .collect();
            s.loaded = true;
            s.select_mode = true;
        });
        s
    }

    #[track_caller]
    fn check_strip(pane: &Pane) {
        let (scroll, width) = (pane.scroll_y(), pane.content_width());
        pane.with_doc(|doc| {
            assert!(doc.pin_last > 0);
            assert_eq!(doc.pin_bottom, px(58));
            assert_eq!(doc.full_width, width);
            for action in [ACT_NEW, ACT_WHATSAPP, ACT_STATUS, ACT_DASHBOARD, ACT_FINDINGS] {
                let index = action_item(doc, action, 0);
                let it = &doc.items[index];
                assert!(index < doc.pin_last);
                assert_eq!(it.rc.top - scroll, px(10));
                assert_eq!(it.rc.bottom - scroll, px(46));
                assert_eq!(doc.hit((it.rc.left + it.rc.right) / 2, scroll + px(20)), Some(index));
            }
            assert_eq!(doc.items[action_item(doc, ACT_FINDINGS, 0)].rc.right, width);
        });
        assert_eq!(pane.scroll_x(), 0);
    }

    fn check_scroll_inputs(pane: &Pane, row_action: i32) {
        resize(pane, 320, 300);
        check_strip(pane);
        let (row, row_y) = pane.with_doc(|doc| {
            assert_eq!(doc.width, doc.full_width - px(10));
            let row = action_item(doc, row_action, 0);
            assert_eq!(doc.items[row].rc.right, doc.width);
            (row, doc.items[row].rc.top)
        });
        let page_view = pane.content_rect();
        let previous_bottom = page_view.bottom - page_view.top;
        key(pane, VK_NEXT.0);
        assert!(pane.scroll_y() > 0);
        check_strip(pane);
        let pin_bottom = pane.with_doc(|d| d.pin_bottom);
        assert_eq!(previous_bottom - (pane.scroll_y() + pin_bottom), px(40));
        let first_page = pane.scroll_y();
        key(pane, VK_NEXT.0);
        assert_eq!(pane.scroll_y(), first_page * 2);
        key(pane, VK_PRIOR.0);
        assert_eq!(pane.scroll_y(), first_page);
        assert_eq!(pane.with_doc(|d| d.items[row].rc.top), row_y);
        // Scrolled rows under the fixed band must not intercept its controls or its padding.
        let scroll = pane.scroll_y();
        assert_eq!(pane.with_doc(|d| d.hit(px(1), scroll + px(50))), None);
        let before = pane.scroll_y();
        wheel(pane, -(WHEEL_DELTA as i32));
        assert!(pane.scroll_y() > before);
        check_strip(pane);
        // A scrollbar drag starts below the strip, reaches the end, and never crosses the footer.
        pane.scroll_to_top();
        paint(pane);
        let view = pane.content_rect();
        let (x, y) = (view.right - px(5), view.top + pin_bottom + 1);
        send(pane.hwnd(), WM_LBUTTONDOWN, 0, lparam(x, y));
        send(pane.hwnd(), WM_MOUSEMOVE, 0x0001 /* MK_LBUTTON */, lparam(x, view.bottom - 1));
        send(pane.hwnd(), WM_LBUTTONUP, 0, lparam(x, view.bottom - 1));
        paint(pane);
        assert!(pane.at_bottom());
        check_strip(pane);
        let height = pane.with_doc(Doc::height);
        assert_eq!(pane.scroll_y(), height + px(12) - (view.bottom - view.top));
        pane.scroll_to_top();
        paint(pane);
        assert_eq!(pane.with_doc(|d| d.hit(px(20), d.items[row].rc.top + 1)), Some(row));
    }

    fn check_short_paging(pane: &Pane) {
        pane.scroll_to_top();
        resize(pane, 320, 300);
        let view = pane.content_rect();
        let chrome = px(300) - (view.bottom - view.top);
        let pin_bottom = pane.with_doc(|d| d.pin_bottom);
        pane.set_bounds(&RECT { left: 0, top: 0, right: px(320), bottom: chrome + pin_bottom + px(20) });
        paint(pane);
        let view = pane.content_rect();
        let visible = view.bottom - view.top - pin_bottom;
        assert!(visible > 0 && visible < px(40));
        key(pane, VK_NEXT.0);
        assert_eq!(pane.scroll_y(), 1);
        key(pane, VK_PRIOR.0);
        assert_eq!(pane.scroll_y(), 0);
    }

    fn check_resizes(pane: &Pane) {
        for width in [240, 480] {
            resize(pane, width, 240);
            wheel(pane, -(WHEEL_DELTA as i32));
            check_strip(pane);
            assert!(pane.scroll_y() > 0);
            resize(pane, width, 2200);
            check_strip(pane);
            assert_eq!(pane.scroll_y(), 0);
            assert_eq!(pane.with_doc(|d| d.width), pane.content_width());
            wheel(pane, -(WHEEL_DELTA as i32));
            assert_eq!(pane.scroll_y(), 0);
        }
    }

    #[test]
    fn project_sidebar_pins_actions_above_scrolling_rows_and_survives_navigation_and_resize() {
        let s = start();
        let root = load_projects(&s);
        check_scroll_inputs(&s.pane, ACT_OPEN_PROJECT);
        check_short_paging(&s.pane);
        check_resizes(&s.pane);
        resize(&s.pane, 320, 300);
        wheel(&s.pane, -(WHEEL_DELTA as i32));
        let row = s.pane.with_doc(|d| action_item(d, ACT_OPEN_PROJECT, 2));
        click(&s.pane, item_center(&s.pane, row));
        assert_ne!(s.pane.top(), Some(root.clone()));
        assert_eq!(s.pane.scroll_y(), 0);
        check_strip(&s.pane);
        let back = s.pane.with_doc(|d| action_item(d, ACT_BACK, 0));
        click(&s.pane, item_center(&s.pane, back));
        assert_eq!(s.pane.top(), Some(root));
        assert_eq!(s.pane.scroll_y(), 0);
        check_strip(&s.pane);
    }

    #[test]
    fn sidebar_native_footer_buttons_fit_at_narrow_dpi_traverse_focus_and_route_settings() {
        let s = start();
        let root = load_projects(&s);
        let dpi = theme_dpi();
        let hwnd = s.pane.hwnd();
        for scale in 1..=2 {
            theme_set_dpi(dpi * scale);
            for width in [268, 220] {
                resize(&s.pane, width, 400);
                // SAFETY: reads and messages to the fixture's own windows.
                unsafe {
                    // Left to right, as they Tab: SSH servers, Sign out, then Settings in the corner.
                    let buttons = [ACT_SSH, ACT_SIGN_OUT, ACT_SETTINGS].map(|id| GetDlgItem(Some(hwnd), id).unwrap_or_default());
                    let mut previous = RECT::default();
                    for b in buttons {
                        assert!(!b.is_invalid());
                        assert!(IsWindowVisible(b).as_bool());
                        let mut r = RECT::default();
                        let _ = GetWindowRect(b, &mut r);
                        let mut pts = [POINT { x: r.left, y: r.top }, POINT { x: r.right, y: r.bottom }];
                        MapWindowPoints(None, Some(hwnd), &mut pts);
                        let r = RECT { left: pts[0].x, top: pts[0].y, right: pts[1].x, bottom: pts[1].y };
                        assert!(r.left >= previous.right);
                        assert!(r.right <= px(width));
                        assert!(r.bottom <= px(400));
                        assert!(r.right - r.left >= px(26));
                        let mut name = [0u16; 40];
                        assert!(GetWindowTextW(b, &mut name) > 0);
                        previous = r;
                    }
                    let dc = GetDC(Some(buttons[0]));
                    let mut bounds = RECT::default();
                    let _ = GetClientRect(buttons[0], &mut bounds);
                    let mut item = DRAWITEMSTRUCT {
                        CtlType: ODT_BUTTON,
                        CtlID: ACT_SSH as u32,
                        hwndItem: buttons[0],
                        hDC: dc,
                        rcItem: bounds,
                        itemState: ODS_FLAGS(ODS_SELECTED.0 | ODS_FOCUS.0),
                        ..Default::default()
                    };
                    assert_eq!(send(hwnd, WM_DRAWITEM, ACT_SSH as usize, LPARAM(&item as *const _ as isize)), 1);
                    item.CtlType = ODT_LISTBOX;
                    assert!(!root.with(|r, cx| r.draw_control(cx, &item)).unwrap());
                    ReleaseDC(Some(buttons[0]), dc);
                    assert!(root.with(|r, cx| r.key(cx, u32::from(VK_TAB.0), false, false)).unwrap());
                    assert_eq!(GetFocus(), buttons[0]);
                    send(buttons[0], WM_KEYDOWN, VK_TAB.0 as usize, LPARAM(0));
                    assert_eq!(GetFocus(), buttons[1]);
                    send(buttons[1], WM_KEYDOWN, VK_ESCAPE.0 as usize, LPARAM(0));
                    assert_eq!(GetFocus(), hwnd);
                }
            }
        }
        theme_set_dpi(dpi);
        // SAFETY: messages to the fixture's own windows.
        unsafe {
            let gear = GetDlgItem(Some(hwnd), ACT_SETTINGS).unwrap_or_default();
            SendMessageW(gear, 0x00F5 /* BM_CLICK */, None, None);
            // Settings is the settings agent's placeholder: it reads nothing yet, so there is no completion to pump.
            assert_ne!(s.pane.top(), Some(root));
            assert_eq!(s.pane.top().and_then(|t| t.id().map(str::to_string)).as_deref(), Some("settings"));
            assert!(!IsWindowVisible(gear).as_bool());
            s.pane.pop();
            paint(&s.pane);
            assert!(IsWindowVisible(gear).as_bool());
        }
    }

    #[test]
    fn sidebar_shows_findings_only_where_ssh_approvals_are_offered() {
        let s = start();
        load_projects(&s);
        resize(&s.pane, 320, 300);
        check_strip(&s.pane);
        // ⚑ Findings holds only SSH approvals: a server without them, or a token that cannot list them, has no button.
        for i in 0..2 {
            if i == 0 {
                with_store(|st| st.routes.truncate(2));
            } else {
                with_store(|st| {
                    st.routes = routes();
                    st.device.permission = "read".to_string();
                });
            }
            s.pane.relayout();
            paint(&s.pane);
            let width = s.pane.content_width();
            s.pane.with_doc(|doc| {
                assert!(doc.items.iter().all(|it| it.action != ACT_FINDINGS));
                assert_eq!(doc.items[action_item(doc, ACT_DASHBOARD, 0)].rc.right, width);
            });
            // A stale click is taken and does nothing: opening Findings would need the detail pane this fixture lacks.
            assert!(projects::sidebar_common_action(Some(&s.pane), ACT_FINDINGS));
            assert_eq!(projects::waiting(), 0);
        }
    }

    #[test]
    fn sidebar_recount_preserves_live_projects_when_cache_writes_fail() {
        use std::os::windows::fs::OpenOptionsExt;
        let s = start();
        assert!(s.cache.store(&Json::parse_str(r#"[{"repo":"old/repo","name":"Old"}]"#).unwrap(), "projects"));
        let path = s.cache.directory().join(briareus_core::cache::cache_file_name("projects"));
        let lock = std::fs::OpenOptions::new().read(true).share_mode(1 /* FILE_SHARE_READ */).open(path).expect("the saved list");
        s.f.state().read_response = Some(r#"[{"repo":"old/repo","name":"Old"},{"repo":"new/repo","name":"New"}]"#.to_string());
        let root = projects::new();
        s.pane.set_root(Some(root.clone()));
        root.with(|r, cx| r.refresh(cx));
        s.f.pump(1);
        assert_eq!(s.cache.value("projects").unwrap().count(), 1);
        projects::recount(Some(&s.pane));
        let doc = testing::draw(&root);
        assert_eq!(doc.items.iter().filter(|i| i.action == ACT_OPEN_PROJECT).count(), 2);
        drop(lock);
    }

    #[test]
    fn session_sidebar_pins_actions_through_wheel_keyboard_drag_dpi_and_selection_changes() {
        let s = start();
        let screen = new_sessions();
        s.pane.set_root(Some(screen.clone()));
        check_scroll_inputs(&s.pane, ACT_PICK);
        check_short_paging(&s.pane);
        check_resizes(&s.pane);
        let dpi = theme_dpi();
        theme_set_dpi(144);
        s.pane.relayout();
        resize(&s.pane, 320, 300);
        wheel(&s.pane, -(WHEEL_DELTA as i32));
        check_strip(&s.pane);
        let row = s.pane.with_doc(|d| action_item(d, ACT_PICK, 0));
        let row_top = s.pane.with_doc(|d| d.items[row].rc.top - d.pin_bottom);
        s.pane.scroll_to(row_top);
        paint(&s.pane);
        click(&s.pane, item_center(&s.pane, row));
        screen.with_as(|s: &mut SessionsScreen, _| assert_eq!(s.picked, ["s0"])).unwrap();
        key(&s.pane, VK_ESCAPE.0);
        screen.with_as(|s: &mut SessionsScreen, _| assert!(!s.select_mode)).unwrap();
        check_strip(&s.pane);
        // Refreshing selected detail/filter state preserves the pin and clamps a now-empty list.
        s.pane.set_selected_id(Some("findings"));
        paint(&s.pane);
        check_strip(&s.pane);
        screen.with_as(|s: &mut SessionsScreen, _| s.sessions.clear()).unwrap();
        s.pane.relayout();
        paint(&s.pane);
        check_strip(&s.pane);
        assert_eq!(s.pane.scroll_y(), 0);
        theme_set_dpi(dpi);
    }
}
