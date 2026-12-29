//! Port of app/main.c: the main window (class, message loop, DPI awareness, startup, opening maximized), its columns
//! (sidebar, detail, pull request panel, docked browser, side-panel overlay, pairing), and the app-level navigation
//! and dialogs screens.h declares (`app_show_detail`, `app_confirm`, ...), here without the `app_` prefix.
//!
//! The main window's state is per UI thread (C's `g_*` globals) in [`MAIN`]; no borrow of it is held across a call
//! into a pane, since panes call screens, which navigate.
//
// CONTRACT (app-foundation skeleton): the public items below are fixed; the internals are the port's.

use crate::canvas::Canvas;
use crate::detached;
use crate::pane::{Pane, PaneCallback, pane_activate_all, pane_find_message, pane_window_visibility};
use crate::screens::{self, ScreenRef};
use crate::store;
use crate::theme::{DT_END_ELLIPSIS, DT_LEFT, DT_SINGLELINE, DT_VCENTER, FontId, px, theme, theme_apply_window, theme_init, theme_refresh, theme_set_dpi};
use crate::tokens;
use briareus_core::strutil::utf8_to_wide;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use windows::Win32::Foundation::{HANDLE, HMODULE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, PAINTSTRUCT, PtInRect, ScreenToClient, UpdateWindow};
use windows::Win32::System::ApplicationInstallationAndServicing::{ACTCTXW, ActivateActCtx, CreateActCtxW};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::System::LibraryLoader::{GetModuleFileNameW, GetModuleHandleW, GetProcAddress, LoadLibraryW};
use windows::Win32::System::WindowsProgramming::{ACTCTX_FLAG_HMODULE_VALID, ACTCTX_FLAG_RESOURCE_NAME_VALID, MulDiv};
use windows::Win32::UI::Controls::{
    ICC_STANDARD_CLASSES, ICC_WIN95_CLASSES, INITCOMMONCONTROLSEX, InitCommonControlsEx, TASKDIALOG_BUTTON,
    TASKDIALOGCONFIG, TDCBF_CANCEL_BUTTON, TDF_ALLOW_DIALOG_CANCELLATION, TDF_POSITION_RELATIVE_TO_WINDOW,
    TDF_SIZE_TO_CONTENT,
};
use windows::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForWindow, SetProcessDpiAwarenessContext};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    EnableWindow, GetActiveWindow, GetFocus, GetKeyState, IsWindowEnabled, ReleaseCapture, SetCapture, SetFocus,
    VK_CONTROL, VK_LEFT, VK_MENU, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, HRESULT, PCWSTR, w};

const MAIN_CLASS: PCWSTR = w!("BriareusMain");
/// res/resource.h.
const IDI_APP: u16 = 101;
const IDR_MANIFEST: u16 = 2;
// The dashboard's columns: a 268px sidebar, the main column, and a 272px pull request panel beside a conversation.
// Below its `lg` breakpoint (64rem) the dashboard turns the columns into drawers; here that is one column at a time.
// The widths are briareus-contracts' layout tokens.
const SIDEBAR_WIDTH: i32 = tokens::LAYOUT_SIDEBAR_WIDTH;
const PANEL_WIDTH: i32 = tokens::LAYOUT_PANEL_WIDTH;
const NARROW_WIDTH: i32 = tokens::LAYOUT_NARROW_WIDTH;
/// The side panel a board's card opens in covers this share of the main column, at least OVERLAY_MIN_WIDTH.
const OVERLAY_SHARE: i32 = 62;
const OVERLAY_MIN_WIDTH: i32 = 560;
// A session's browser docks as a column of its own on the right, beside the conversation, with a divider to drag.
const BROWSER_MIN_WIDTH: i32 = 360;
const DETAIL_MIN_WIDTH: i32 = 380;
const SPLITTER_WIDTH: i32 = 6;
/// The detail's ⧉ moves its page into a window of its own once the click is over.
const WM_APP_POP_OUT: u32 = WM_APP + 5;

/// The main window's state (C's `g_*`).
#[derive(Default)]
struct Main {
    main: HWND,
    pairing: Option<Pane>,
    sidebar: Option<Pane>,
    detail: Option<Pane>,
    panel: Option<Pane>,
    browser: Option<Pane>,
    overlay: Option<Pane>,
    /// The docked browser's width once the divider was dragged; 0 for the default.
    browser_width: i32,
    browser_expanded: bool,
    dragging_splitter: bool,
    connected_layout: bool,
    offline: bool,
    /// In one column, whether the detail is the visible pane.
    narrow_detail: bool,
    /// Dialogs open.
    modal: i32,
    /// Whether the first of them disabled the main window.
    modal_disabled: bool,
    /// What had the keyboard when the main window lost the foreground.
    focus: HWND,
}

thread_local! {
    static MAIN: RefCell<Main> = RefCell::new(Main::default());
}
fn m<R>(f: impl FnOnce(&mut Main) -> R) -> R {
    MAIN.with(|s| f(&mut s.borrow_mut()))
}
fn all_main_panes() -> Vec<Pane> {
    m(|s| [&s.pairing, &s.sidebar, &s.detail, &s.panel, &s.browser, &s.overlay].into_iter().flatten().cloned().collect())
}

type TaskDialogIndirectFn = unsafe extern "system" fn(*const TASKDIALOGCONFIG, *mut i32, *mut i32, *mut BOOL) -> HRESULT;
/// TaskDialogIndirect from comctl32 v6, looked up once the manifest's activation context is active; 0 without it.
static TASK_DIALOG: AtomicUsize = AtomicUsize::new(0);

fn key_down(vk: u16) -> bool {
    // SAFETY: reads this thread's keyboard state.
    unsafe { GetKeyState(vk as i32) < 0 }
}
fn invalidate(hwnd: HWND, erase: bool) {
    // SAFETY: invalidating a stale handle fails harmlessly.
    unsafe {
        let _ = InvalidateRect(Some(hwnd), None, erase);
    }
}
fn client(hwnd: HWND) -> RECT {
    let mut rc = RECT::default();
    // SAFETY: rc is a valid out pointer.
    unsafe {
        let _ = GetClientRect(hwnd, &mut rc);
    }
    rc
}
fn content_rect(hwnd: HWND) -> RECT {
    let mut rc = client(hwnd);
    if m(|s| s.offline) {
        rc.top = px(30).min(rc.bottom);
    }
    rc
}
fn is_child_or_self(parent: HWND, hwnd: HWND) -> bool {
    // SAFETY: a plain query.
    !hwnd.is_invalid() && (hwnd == parent || unsafe { IsChild(parent, hwnd) }.as_bool())
}

/// The main window (null before it exists).
pub fn window() -> HWND {
    m(|s| s.main)
}
/// The window a dialog opens over: the one of ours in front, else the main one.
pub fn dialog_owner() -> HWND {
    // SAFETY: a plain query.
    let active = unsafe { GetActiveWindow() };
    if active.is_invalid() { window() } else { active }
}
/// Around a dialog over `owner`: every other window of ours waits for it too, so none docks, pops out or closes the
/// screen that asked while its dialog is open. Nested dialogs count. The dialog disables its owner itself, and
/// enables it again before it hands the foreground back.
pub fn modal_begin(owner: HWND) {
    crate::sleep_mode::modal(true);
    let first = m(|s| {
        s.modal += 1;
        s.modal == 1
    });
    if !first {
        return;
    }
    // A pane passed as the owner stands for its window.
    // SAFETY: a plain query.
    let owner = if owner.is_invalid() { owner } else { unsafe { GetAncestor(owner, GA_ROOT) } };
    let main = window();
    // A window already disabled (by a file picker) is left for whoever disabled it to enable again.
    // SAFETY: a plain query.
    let disable = !main.is_invalid() && main != owner && unsafe { IsWindowEnabled(main) }.as_bool();
    m(|s| s.modal_disabled = disable);
    if disable {
        // SAFETY: disabling our own window.
        unsafe {
            let _ = EnableWindow(main, false);
        }
    }
    detached::enable(Some(owner), false);
}
pub fn modal_end() {
    crate::sleep_mode::modal(false);
    let last = m(|s| {
        s.modal -= 1;
        s.modal == 0
    });
    if !last {
        return;
    }
    let (disabled, main) = m(|s| (std::mem::take(&mut s.modal_disabled), s.main));
    if disabled && !main.is_invalid() {
        // SAFETY: enabling our own window again.
        unsafe {
            let _ = EnableWindow(main, true);
        }
    }
    detached::enable(None, true);
}
pub fn sidebar_pane() -> Option<Pane> {
    m(|s| s.sidebar.clone())
}
pub fn detail_pane() -> Option<Pane> {
    m(|s| s.detail.clone())
}
/// The column on the right of a conversation, the dashboard's pull request panel.
pub fn panel_pane() -> Option<Pane> {
    m(|s| s.panel.clone())
}
/// The column a session's browser docks in.
pub fn browser_pane() -> Option<Pane> {
    m(|s| s.browser.clone())
}
fn overlay_pane() -> Option<Pane> {
    m(|s| s.overlay.clone())
}

fn is_narrow() -> bool {
    let rc = client(window());
    rc.right - rc.left < px(NARROW_WIDTH)
}
fn browser_docked() -> bool {
    browser_pane().is_some_and(|p| p.root().is_some())
}
/// The browser column takes the pull request panel's place while it is open.
fn panel_shown() -> bool {
    panel_pane().is_some_and(|p| p.root().is_some()) && !browser_docked()
}
fn overlay_shown() -> bool {
    overlay_pane().is_some_and(|p| p.root().is_some())
}
/// Whether the main window has room for the browser column beside the detail.
pub fn browser_dockable() -> bool {
    let main = window();
    // SAFETY: a plain query.
    !main.is_invalid() && !is_narrow() && !unsafe { IsIconic(main) }.as_bool()
}
/// The docked browser fills the main column, the conversation hidden, until set back.
pub fn browser_expanded() -> bool {
    m(|s| s.browser_expanded)
}
/// The docked browser's left edge, and the divider before it; `None` when it is not beside the detail.
fn browser_split(rc: &RECT) -> Option<(i32, RECT)> {
    if !m(|s| s.connected_layout) || !browser_docked() || is_narrow() {
        return None;
    }
    let sw = px(SIDEBAR_WIDTH);
    let avail = rc.right - sw;
    let (expanded, width) = m(|s| (s.browser_expanded, s.browser_width));
    if expanded {
        return Some((sw, RECT::default()));
    }
    let gap = px(SPLITTER_WIDTH);
    let lo = px(BROWSER_MIN_WIDTH);
    let hi = avail - gap - px(DETAIL_MIN_WIDTH);
    let mut bw = if width != 0 { width } else { avail * 45 / 100 };
    bw = bw.min(hi);
    if bw < lo {
        bw = if hi < lo { avail / 2 } else { lo };
    }
    let left = rc.right - bw;
    Some((left, RECT { left: left - gap, top: rc.top, right: left, bottom: rc.bottom }))
}

fn back_to_sidebar() {
    m(|s| s.narrow_detail = false);
    // SAFETY: posting to our own window.
    unsafe {
        let _ = PostMessageW(Some(window()), WM_SIZE, WPARAM(0), LPARAM(0));
    }
}

fn layout() {
    let main = window();
    if main.is_invalid() {
        return;
    }
    let rc = content_rect(main);
    let (pairing, sidebar, detail, panel, browser, overlay, connected, narrow_detail, expanded) = m(|s| {
        (
            s.pairing.clone(),
            s.sidebar.clone(),
            s.detail.clone(),
            s.panel.clone(),
            s.browser.clone(),
            s.overlay.clone(),
            s.connected_layout,
            s.narrow_detail,
            s.browser_expanded,
        )
    });
    if !connected {
        if let Some(p) = &pairing {
            p.set_bounds(&rc);
            p.show(true);
        }
        for p in [&sidebar, &detail, &panel, &browser, &overlay].into_iter().flatten() {
            p.show(false);
        }
        return;
    }
    if let Some(p) = &pairing {
        p.show(false);
    }
    let (Some(sidebar), Some(detail)) = (sidebar, detail) else { return };
    let narrow = is_narrow();
    let detail_has_content = detail.root().is_some_and(|r| !r.has_id("placeholder"));
    if narrow {
        let show_detail = narrow_detail && detail_has_content;
        detail.set_root_back(true, Some(Rc::new(back_to_sidebar) as PaneCallback));
        sidebar.set_edges(false, false);
        if show_detail {
            detail.set_bounds(&rc);
            detail.show(true);
            sidebar.show(false);
        } else {
            sidebar.set_bounds(&rc);
            sidebar.show(true);
            detail.show(false);
        }
        if let Some(p) = &panel {
            p.show(false);
        }
        if let Some(p) = &browser {
            p.show(false);
        }
        if let Some(o) = &overlay
            && overlay_shown()
        {
            o.set_bounds(&rc);
        }
    } else {
        detail.set_root_back(false, None);
        sidebar.set_edges(false, true);
        if let Some(p) = &panel {
            p.set_edges(true, false);
        }
        let sw = px(SIDEBAR_WIDTH);
        let pw = if panel_shown() { px(PANEL_WIDTH) } else { 0 };
        let side = RECT { left: rc.left, top: rc.top, right: rc.left + sw, bottom: rc.bottom };
        let mut main_rc = RECT { left: rc.left + sw, top: rc.top, right: rc.right - pw, bottom: rc.bottom };
        let panel_rc = RECT { left: rc.right - pw, top: rc.top, right: rc.right, bottom: rc.bottom };
        sidebar.set_bounds(&side);
        detail.set_bounds(&main_rc);
        sidebar.show(true);
        detail.show(true);
        if let Some(p) = &panel {
            p.set_bounds(&panel_rc);
            p.show(pw > 0);
        }
        if let Some((left, splitter)) = browser_split(&rc) {
            if let Some(b) = &browser {
                b.set_bounds(&RECT { left, top: rc.top, right: rc.right, bottom: rc.bottom });
                b.show(true);
            }
            if expanded {
                detail.show(false);
            } else {
                main_rc.right = splitter.left;
                detail.set_bounds(&main_rc);
            }
        } else if let Some(b) = &browser {
            b.show(false);
        }
        if let Some(o) = &overlay
            && overlay_shown()
        {
            let mw = main_rc.right - main_rc.left;
            let ow = (mw * OVERLAY_SHARE / 100).max(px(OVERLAY_MIN_WIDTH)).min(mw);
            o.set_bounds(&RECT { left: main_rc.right - ow, top: main_rc.top, right: main_rc.right, bottom: main_rc.bottom });
        }
    }
    if let Some(o) = &overlay {
        let shown = overlay_shown();
        o.show(shown);
        if shown {
            // SAFETY: restacking our own child window.
            unsafe {
                let _ = SetWindowPos(o.hwnd(), Some(HWND_TOP), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
            }
        }
    }
}

/// The only gap between panes is the browser's splitter; the sidebar's and panel's lines are their panes' edges.
fn paint_divider(cv: &mut Canvas) {
    let rc = content_rect(window());
    if let Some((_, splitter)) = browser_split(&rc)
        && splitter.right > splitter.left
    {
        let mx = (splitter.left + splitter.right) / 2;
        let t = theme();
        cv.draw_line(mx, rc.top, mx, rc.bottom, if m(|s| s.dragging_splitter) { t.accent } else { t.line });
    }
}
fn over_splitter(x: i32, y: i32) -> bool {
    let rc = content_rect(window());
    // SAFETY: a plain rectangle test.
    browser_split(&rc).is_some_and(|(_, splitter)| unsafe { PtInRect(&splitter, POINT { x, y }) }.as_bool())
}

/// `None` takes the panel away.
pub fn set_panel(screen: Option<ScreenRef>) {
    let Some(panel) = panel_pane() else {
        if let Some(s) = screen {
            s.destroy();
        }
        return;
    };
    if let (Some(root), Some(s)) = (panel.root(), &screen)
        && let Some(id) = s.id()
        && root.has_id(id)
    {
        s.destroy();
        return;
    }
    panel.set_root(screen);
    layout();
    invalidate(window(), true);
}

fn close_overlay() {
    set_overlay(None);
}
/// A side panel over the right of the main column (a board card's issue); `None` closes it. False when the current
/// overlay refuses to leave.
pub fn set_overlay(screen: Option<ScreenRef>) -> bool {
    let Some(overlay) = overlay_pane() else {
        if let Some(s) = screen {
            s.destroy();
        }
        return true;
    };
    let root = overlay.root();
    if let (Some(root), Some(s)) = (&root, &screen)
        && let Some(id) = s.id()
        && root.has_id(id)
        && overlay.depth() == 1
    {
        s.destroy();
        return true;
    }
    if screen.is_none() && root.is_none() {
        return true;
    }
    if !overlay.can_leave() {
        if let Some(s) = screen {
            s.destroy();
        }
        return false;
    }
    let screen = match screen {
        Some(screen) => match screens::pulls::pull::prepare_navigation(screen, None) {
            Some(screen) => Some(screen),
            None => return true,
        },
        None => None,
    };
    // Win32 leaves focus on a hidden window, so closing the panel hands it back to the board.
    // SAFETY: a plain query.
    let focus = unsafe { GetFocus() };
    let ohwnd = overlay.hwnd();
    let had_focus = is_child_or_self(ohwnd, focus);
    let opening = screen.is_some();
    overlay.set_root(screen);
    layout();
    // SAFETY: moving the keyboard focus between our own panes.
    unsafe {
        if opening {
            let _ = SetFocus(Some(ohwnd));
        } else if had_focus && let Some(d) = detail_pane() {
            let _ = SetFocus(Some(d.hwnd()));
        }
    }
    invalidate(window(), true);
    true
}

pub fn set_browser(screen: Option<ScreenRef>) {
    let Some(browser) = browser_pane() else {
        if let Some(s) = screen {
            s.destroy();
        }
        return;
    };
    if let (Some(root), Some(s)) = (browser.root(), &screen)
        && let Some(id) = s.id()
        && root.has_id(id)
    {
        s.destroy();
        return;
    }
    if screen.is_none() {
        m(|s| s.browser_expanded = false);
    }
    browser.set_root(screen);
    layout();
    invalidate(window(), true);
}
pub fn set_browser_expanded(expanded: bool) {
    if m(|s| std::mem::replace(&mut s.browser_expanded, expanded)) == expanded {
        return;
    }
    layout();
    if let Some(b) = browser_pane() {
        b.relayout();
    }
    invalidate(window(), true);
}
/// The docked browser belongs to the conversation beside it: another page in the detail takes it away.
fn drop_browser_unless(detail_id: Option<&str>) {
    let Some(root) = browser_pane().and_then(|b| b.root()) else { return };
    let session = root.id().and_then(|id| id.strip_prefix("browser:"));
    let shown = detail_id.and_then(|id| id.strip_prefix("conversation:"));
    if session.is_some() && session == shown {
        return;
    }
    set_browser(None);
}

fn set_root_of(pane: &Option<Pane>, screen: Option<ScreenRef>) {
    match pane {
        Some(p) => p.set_root(screen),
        None => {
            if let Some(s) = screen {
                s.destroy();
            }
        }
    }
}

fn rebuild_for_connection() {
    #[cfg(not(test))]
    crate::notifications::scope_changed(window());
    crate::sleep_mode::scope_changed();
    crate::project::ssh::servers_ssh_scope_changed();
    let connected = store::connected();
    let (layout_was, pairing, sidebar, detail, panel, browser, overlay) = m(|s| {
        (s.connected_layout, s.pairing.clone(), s.sidebar.clone(), s.detail.clone(), s.panel.clone(), s.browser.clone(), s.overlay.clone())
    });
    if connected == layout_was && (connected || pairing.is_some()) {
        if !connected && let Some(p) = &pairing {
            p.relayout();
        }
        if connected {
            for p in [&sidebar, &detail].into_iter().flatten() {
                p.relayout();
            }
        }
        return;
    }
    m(|s| s.connected_layout = connected);
    if connected {
        if let Some(p) = &pairing {
            p.set_root(None);
        }
        set_root_of(&sidebar, Some(screens::projects::new()));
        set_root_of(&detail, Some(screens::placeholder_screen_new()));
        for p in [&panel, &browser, &overlay].into_iter().flatten() {
            p.set_root(None);
        }
        if let Some(s) = &sidebar {
            s.set_selected_id(None);
        }
        m(|s| s.narrow_detail = false);
    } else {
        detached::close_all();
        for p in [&sidebar, &detail, &panel, &browser, &overlay].into_iter().flatten() {
            p.set_root(None);
        }
        set_root_of(&pairing, Some(screens::pairing::new()));
    }
    layout();
}

pub(crate) fn update_connection_notice() {
    let offline = store::offline();
    if m(|s| std::mem::replace(&mut s.offline, offline)) != offline {
        layout();
        let hwnd = window();
        if !hwnd.is_invalid() {
            invalidate(hwnd, true);
        }
        if store::connected() {
            crate::pane::pane_connection_changed(offline);
        }
    }
}

/// A page already in a window of its own is brought forward there instead of opening a second time.
fn raise_detached(screen: &ScreenRef) -> bool {
    let Some(held) = screen.id().and_then(detached::find) else { return false };
    screen.destroy();
    detached::raise(&held);
    true
}
/// False when the detail's page keeps its unsaved changes rather than make way for another.
pub fn detail_can_leave() -> bool {
    overlay_pane().is_none_or(|p| p.can_leave()) && detail_pane().is_none_or(|p| p.can_leave())
}
/// Shows a screen as the detail pane's root, unless one with the same id already is (which then `adopt`s it).
pub fn show_detail(screen: ScreenRef) {
    if let Some(screen) = screens::pulls::pull::prepare_navigation(screen, None) {
        show_detail_inner(screen);
    }
}

fn show_detail_inner(screen: ScreenRef) {
    if raise_detached(&screen) {
        return;
    }
    let Some(detail) = detail_pane() else {
        screen.destroy();
        return;
    };
    let root = detail.root();
    // A form with unsaved changes may keep its place.
    let same = match (&root, screen.id()) {
        (Some(root), Some(id)) => root.has_id(id) && detail.depth() == 1,
        _ => false,
    };
    if !same && !detail_can_leave() {
        screen.destroy();
        return;
    }
    if let (true, Some(root)) = (same, root) {
        // The fresh one is destroyed after its request is adopted, at once or once the root's callback returns.
        let fresh = screen;
        root.call(move |kept, cx| {
            fresh.with(|f, _| kept.adopt(cx, f));
            fresh.destroy();
        });
    } else {
        let panel = panel_pane();
        set_root_of(&panel, None);
        set_root_of(&overlay_pane(), None);
        drop_browser_unless(screen.id());
        detail.set_root(Some(screen));
    }
    if let Some(sb) = sidebar_pane() {
        let id = detail.root().and_then(|r| r.id().map(str::to_string));
        sb.set_selected_id(id.as_deref());
    }
    m(|s| s.narrow_detail = true);
    layout();
    // Opened from the sidebar, keys follow to what opened, so Ctrl+F reaches the detail pane.
    // SAFETY: focus queries and moves between our own panes.
    unsafe {
        let focus = GetFocus();
        let dh = detail.hwnd();
        if let Some(sb) = sidebar_pane()
            && is_child_or_self(sb.hwnd(), focus)
            && IsWindowVisible(dh).as_bool()
        {
            let _ = SetFocus(Some(dh));
        }
    }
    invalidate(window(), true);
}
/// Pushes onto the detail pane (or onto the side panel while it is open): from the side panel, what an item links to
/// opens in the panel, as GitHub's does.
pub fn push_detail(screen: ScreenRef) {
    if let Some(screen) = screens::pulls::pull::prepare_navigation(screen, None) {
        push_detail_inner(screen);
    }
}

pub(crate) fn reveal_detail() {
    m(|s| {
        s.narrow_detail = true;
        s.browser_expanded = false;
    });
    layout();
}

pub(crate) fn dock_pull_detail(screen: ScreenRef) {
    m(|s| s.browser_expanded = false);
    if detail_pane().and_then(|pane| pane.root()).is_none_or(|root| root.has_id("placeholder")) {
        show_detail_inner(screen);
    } else {
        push_detail_inner(screen);
    }
}

fn push_detail_inner(screen: ScreenRef) {
    if raise_detached(&screen) {
        return;
    }
    let target = if overlay_shown() { overlay_pane() } else { detail_pane() };
    match target {
        Some(p) => p.push(screen),
        None => screen.destroy(),
    }
    m(|s| s.narrow_detail = true);
    layout();
}
/// Opens what a screen links to over it: in its window when it is in one of its own, else as `push_detail` does.
pub fn push_from(from: &ScreenRef, screen: ScreenRef) {
    if let Some(pane) = from.pane()
        && detached::pane(&pane)
    {
        let Some(screen) = screens::pulls::pull::prepare_navigation(screen, Some(&pane)) else { return };
        // The window's own page, asked for from deeper in that window, comes back to the top there.
        let held = screen.id().and_then(detached::find);
        if held.as_ref() == Some(&pane) {
            screen.destroy();
            pane.pop_to_root();
            return;
        }
        if !raise_detached(&screen) {
            pane.push(screen);
        }
        return;
    }
    push_detail(screen);
}
/// The detail's page moves, as it is, into a window of its own over where it was, and the detail empties.
fn pop_out_detail() {
    let Some(detail) = detail_pane() else { return };
    let Some(root) = detail.root() else { return };
    if detail.depth() != 1 || !root.flags().detachable {
        return;
    }
    let mut at = RECT::default();
    // SAFETY: rc is a valid out pointer.
    unsafe {
        let _ = GetWindowRect(detail.hwnd(), &mut at);
    }
    set_root_of(&panel_pane(), None);
    set_root_of(&overlay_pane(), None);
    set_browser(None);
    let screen = detail.take_root();
    detail.set_root(Some(screens::placeholder_screen_new()));
    if let Some(sb) = sidebar_pane() {
        sb.set_selected_id(None);
    }
    m(|s| s.narrow_detail = false);
    layout();
    invalidate(window(), true);
    if let Some(screen) = screen {
        detached::open(screen, Some(&at), false);
    }
}
fn post_pop_out() {
    // SAFETY: posting to our own window.
    unsafe {
        let _ = PostMessageW(Some(window()), WM_APP_POP_OUT, WPARAM(0), LPARAM(0));
    }
}
/// Empties the detail pane, unless a form there keeps its unsaved changes.
pub fn clear_detail() {
    let Some(detail) = detail_pane() else { return };
    if !detail.can_leave() {
        return;
    }
    set_root_of(&panel_pane(), None);
    set_root_of(&overlay_pane(), None);
    set_browser(None);
    detail.set_root(Some(screens::placeholder_screen_new()));
    if let Some(sb) = sidebar_pane() {
        sb.set_selected_id(None);
    }
    m(|s| s.narrow_detail = false);
    layout();
    invalidate(window(), true);
}

// MARK: - Dialog helpers

/// A task dialog over the dialog owner with `buttons` and Cancel; the chosen button id, or `None` when Windows has no
/// task dialogs (then the caller falls back to a message box).
fn task_dialog(title: &str, message: Option<&str>, buttons: &[(i32, &str)]) -> Option<i32> {
    let f = TASK_DIALOG.load(Ordering::Relaxed);
    if f == 0 || buttons.is_empty() {
        return None;
    }
    // SAFETY: the address GetProcAddress returned for TaskDialogIndirect, which has this signature.
    let f: TaskDialogIndirectFn = unsafe { std::mem::transmute::<usize, TaskDialogIndirectFn>(f) };
    let wt = utf8_to_wide(title);
    let wm = message.map(utf8_to_wide);
    let texts: Vec<Vec<u16>> = buttons.iter().map(|(_, t)| utf8_to_wide(t)).collect();
    let specs: Vec<TASKDIALOG_BUTTON> = buttons
        .iter()
        .zip(&texts)
        .map(|((id, _), t)| TASKDIALOG_BUTTON { nButtonID: *id, pszButtonText: PCWSTR(t.as_ptr()) })
        .collect();
    let owner = dialog_owner();
    // SAFETY: an all-zero TASKDIALOGCONFIG is valid (null pointers, no callback); every pointer set below outlives
    // the call.
    let mut cfg: TASKDIALOGCONFIG = unsafe { std::mem::zeroed() };
    cfg.cbSize = size_of::<TASKDIALOGCONFIG>() as u32;
    cfg.hwndParent = owner;
    // SAFETY: the module handle of the running executable.
    cfg.hInstance = unsafe { GetModuleHandleW(None).map(Into::into).unwrap_or_default() };
    cfg.dwFlags = TDF_ALLOW_DIALOG_CANCELLATION | TDF_POSITION_RELATIVE_TO_WINDOW | TDF_SIZE_TO_CONTENT;
    cfg.pszWindowTitle = w!("Briareus");
    cfg.pszMainInstruction = PCWSTR(wt.as_ptr());
    cfg.pszContent = wm.as_ref().map_or(PCWSTR::null(), |w| PCWSTR(w.as_ptr()));
    cfg.pButtons = specs.as_ptr();
    cfg.cButtons = specs.len() as u32;
    cfg.nDefaultButton = buttons[0].0;
    cfg.dwCommonButtons = TDCBF_CANCEL_BUTTON;
    let mut button = 0i32;
    modal_begin(owner);
    // SAFETY: cfg and what it points to live for the call.
    let hr = unsafe { f(&cfg, &mut button, std::ptr::null_mut(), std::ptr::null_mut()) };
    modal_end();
    hr.is_ok().then_some(button)
}
fn message_box(text: &str, title: &str, style: MESSAGEBOX_STYLE) -> MESSAGEBOX_RESULT {
    let wt = utf8_to_wide(title);
    let wm = utf8_to_wide(text);
    let owner = dialog_owner();
    modal_begin(owner);
    // SAFETY: the strings live for the call.
    let r = unsafe { MessageBoxW(Some(owner), PCWSTR(wm.as_ptr()), PCWSTR(wt.as_ptr()), quiet_style(style)) };
    modal_end();
    r
}
/// A confirmation with one continue button; true when confirmed.
pub fn confirm(title: &str, message: &str, continue_label: Option<&str>, destructive: bool) -> bool {
    match task_dialog(title, Some(message), &[(100, continue_label.unwrap_or("Continue"))]) {
        Some(chosen) => chosen == 100,
        None => {
            let style = MB_OKCANCEL | if destructive { MB_ICONWARNING } else { MB_ICONQUESTION };
            message_box(if message.is_empty() { title } else { message }, title, style) == IDOK
        }
    }
}
/// A choice among several buttons; the chosen index.
pub fn choose(title: &str, message: &str, choices: &[&str]) -> Option<usize> {
    if choices.is_empty() {
        return None;
    }
    let buttons: Vec<(i32, &str)> = choices.iter().enumerate().map(|(i, c)| (100 + i as i32, *c)).collect();
    let chosen = task_dialog(title, Some(message), &buttons)?;
    (chosen >= 100).then(|| (chosen - 100) as usize)
}
pub fn alert(title: &str, message: &str) {
    message_box(message, title, MB_OK | MB_ICONINFORMATION);
}

/// C `SetForegroundWindow` on one of our windows. Tests never take the foreground: they run on a desktop of their own
/// (`testing::headless`), and this skips the call there too.
pub fn bring_forward(hwnd: HWND) {
    #[cfg(not(test))]
    // SAFETY: a plain call; a stale handle only fails.
    unsafe {
        let _ = SetForegroundWindow(hwnd);
    }
    #[cfg(test)]
    let _ = hwnd;
}

/// A message box's style as shown: tests drop the icon, which is what makes a message box play its sound.
pub fn quiet_style(style: MESSAGEBOX_STYLE) -> MESSAGEBOX_STYLE {
    if cfg!(test) { MESSAGEBOX_STYLE(style.0 & !0xF0) } else { style }
}

// MARK: - Window

fn set_active(active: bool) {
    if store::with_store(|s| std::mem::replace(&mut s.active, active)) == active {
        return;
    }
    crate::media::media_set_active(active);
    pane_activate_all(active);
}

fn create_panes(hwnd: HWND) {
    let pairing = Pane::create(hwnd, false);
    let sidebar = Pane::create(hwnd, true);
    let detail = Pane::create(hwnd, false);
    let panel = Pane::create(hwnd, true);
    let browser = Pane::create(hwnd, true);
    // Last, so it lies over the detail.
    let overlay = Pane::create(hwnd, false);
    overlay.set_overlay(Rc::new(close_overlay));
    detail.set_move_button('\u{E8A7}', "Open in a new window", Rc::new(post_pop_out));
    m(|s| {
        s.pairing = Some(pairing);
        s.sidebar = Some(sidebar);
        s.detail = Some(detail);
        s.panel = Some(panel);
        s.browser = Some(browser);
        s.overlay = Some(overlay);
    });
}

fn retheme_panes() {
    for p in all_main_panes() {
        // SAFETY: a message to our own pane.
        unsafe {
            SendMessageW(p.hwnd(), WM_THEMECHANGED, Some(WPARAM(0)), Some(LPARAM(0)));
        }
        p.relayout();
    }
}

fn close_requested(hwnd: HWND) {
    if !detached::can_leave_all() {
        crate::updater::restart_cancelled();
        return;
    }
    let guarded = [detail_pane(), panel_pane(), overlay_pane()];
    if guarded.iter().flatten().any(|p| !p.can_leave()) {
        crate::updater::restart_cancelled();
        return;
    }
    // Open SSH and SFTP sessions end with the app, so it asks first.
    let ssh = (0..crate::terminal::count()).filter_map(crate::terminal::at).filter(|&t| crate::terminal::running(t)).count();
    let sftp = crate::sftp_session::live_count();
    let live = ssh + sftp;
    if live > 0 {
        let kind = if sftp == 0 {
            "SSH"
        } else if ssh == 0 {
            "SFTP"
        } else {
            "SSH and SFTP"
        };
        let message = format!(
            "{live} {kind} session{} still open; closing Briareus disconnects {}.",
            if live == 1 { " is" } else { "s are" },
            if live == 1 { "it" } else { "them" }
        );
        if !confirm("Close Briareus?", &message, Some("Close"), true) {
            crate::updater::restart_cancelled();
            return;
        }
    }
    // SAFETY: our own window.
    unsafe {
        let _ = DestroyWindow(hwnd);
    }
}

fn teardown() {
    #[cfg(not(test))]
    crate::notifications::stop(window());
    crate::sleep_mode::stop();
    detached::close_all();
    crate::project::ssh::servers_ssh_sessions_reset();
    crate::terminal::shutdown();
    crate::sftp_session::shutdown();
    crate::media::media_stop();
    // The overlay goes first, and its handle with it: the board's tab, freed with the detail, closes it.
    if let Some(o) = m(|s| s.overlay.take()) {
        o.destroy();
    }
    let panes = m(|s| [s.pairing.take(), s.sidebar.take(), s.detail.take(), s.panel.take(), s.browser.take()]);
    for p in panes.into_iter().flatten() {
        p.destroy();
    }
    store::store_shutdown();
    // SAFETY: ends this thread's message loop.
    unsafe {
        PostQuitMessage(0);
    }
}

unsafe extern "system" fn main_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let zero = LRESULT(0);
    match msg {
        WM_CREATE => {
            m(|s| s.main = hwnd);
            theme_apply_window(hwnd);
            create_panes(hwnd);
            store::store_init(hwnd);
            crate::sleep_mode::start(hwnd);
            m(|s| s.connected_layout = true); // forces the first rebuild
            rebuild_for_connection();
            store::restore();
            crate::media::media_start(hwnd);
            crate::updater::start();
            return zero;
        }
        WM_SHOWWINDOW => pane_window_visibility(hwnd, wp.0 != 0),
        WM_SIZE => {
            let minimized = wp.0 == SIZE_MINIMIZED as usize;
            pane_window_visibility(hwnd, !minimized);
            // A conversation in a window of its own keeps going while the main window is minimized.
            if minimized {
                set_active(detached::any_shown());
            } else {
                // SAFETY: a plain query.
                let foreground = unsafe { GetForegroundWindow() } == hwnd;
                set_active(foreground || store::with_store(|s| s.active));
                layout();
            }
            return zero;
        }
        WM_ACTIVATE => {
            // Keys go back to where they went before the window lost the foreground, so Ctrl+F still reaches a pane.
            if (wp.0 & 0xffff) as u32 == WA_INACTIVE {
                // SAFETY: a plain query.
                let focus = unsafe { GetFocus() };
                m(|s| s.focus = focus);
                return zero;
            }
            let focus = m(|s| s.focus);
            // SAFETY: focus queries and moves within our own window.
            unsafe {
                if !focus.is_invalid() && IsChild(hwnd, focus).as_bool() && IsWindowVisible(focus).as_bool() {
                    let _ = SetFocus(Some(focus));
                    return zero;
                }
                if let Some(d) = detail_pane()
                    && IsWindowVisible(d.hwnd()).as_bool()
                {
                    let _ = SetFocus(Some(d.hwnd()));
                    return zero;
                }
            }
        }
        WM_ACTIVATEAPP => {
            crate::sleep_mode::deactivated();
            // SAFETY: a plain query.
            let iconic = unsafe { IsIconic(hwnd) }.as_bool();
            set_active(wp.0 != 0 && (!iconic || detached::any_shown()));
            return zero;
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            // SAFETY: a paint of our own window.
            let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
            let rc = client(hwnd);
            if let Some(mut cv) = Canvas::begin_dc(hdc, &rc) {
                cv.fill_rect(&ps.rcPaint, theme().canvas);
                paint_divider(&mut cv);
                if let Some(notice) = store::offline_notice() {
                    let t = theme();
                    let mut band = RECT { bottom: content_rect(hwnd).top, ..rc };
                    cv.fill_rect(&band, t.raise);
                    band.left += px(12);
                    band.right -= px(12);
                    cv.draw_text(&notice, &mut band, FontId::Footnote, t.warn, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
                }
                cv.end_dc();
            }
            // SAFETY: as above.
            unsafe {
                let _ = EndPaint(hwnd, &ps);
            }
            return zero;
        }
        WM_ERASEBKGND => return LRESULT(1),
        WM_GETMINMAXINFO => {
            // SAFETY: WM_GETMINMAXINFO's lParam is a MINMAXINFO for the message.
            let mmi = unsafe { &mut *(lp.0 as *mut MINMAXINFO) };
            mmi.ptMinTrackSize.x = px(420);
            mmi.ptMinTrackSize.y = px(360);
            return zero;
        }
        store::WM_APP_STORE_CHANGED => {
            rebuild_for_connection();
            update_connection_notice();
            return zero;
        }
        #[cfg(not(test))]
        WM_TIMER if wp.0 == crate::notifications::TIMER => {
            crate::notifications::poll(hwnd);
            return zero;
        }
        #[cfg(not(test))]
        crate::notifications::WM_OPEN => {
            crate::notifications::open(hwnd, wp.0);
            return zero;
        }
        WM_APP_POP_OUT => {
            pop_out_detail();
            return zero;
        }
        crate::media::WM_APP_MEDIA_CHANGED => {
            if let Some(sidebar) = sidebar_pane() {
                sidebar.footer_changed();
            }
            return zero;
        }
        store::WM_APP_REQUEST_DONE | store::WM_APP_ASYNC_DONE => {
            store::store_handle_message(msg, wp, lp);
            return zero;
        }
        WM_SETTINGCHANGE | WM_THEMECHANGED => {
            // Switching Windows between dark and light app mode arrives as WM_SETTINGCHANGE("ImmersiveColorSet").
            if !theme_refresh() && msg == WM_SETTINGCHANGE {
                return zero;
            }
            theme_apply_window(hwnd);
            retheme_panes();
            detached::themed();
            invalidate(hwnd, true);
            return zero;
        }
        WM_DPICHANGED => {
            theme_set_dpi(((wp.0 >> 16) & 0xffff) as i32);
            // SAFETY: WM_DPICHANGED's lParam is the suggested window rectangle.
            let rc = unsafe { *(lp.0 as *const RECT) };
            // SAFETY: moving our own window.
            unsafe {
                let _ = SetWindowPos(hwnd, None, rc.left, rc.top, rc.right - rc.left, rc.bottom - rc.top, SWP_NOZORDER | SWP_NOACTIVATE);
            }
            for p in all_main_panes() {
                p.relayout();
            }
            layout();
            return zero;
        }
        WM_SETCURSOR => {
            if HWND(wp.0 as *mut _) == hwnd && (lp.0 & 0xffff) as u32 == HTCLIENT {
                let mut pt = POINT::default();
                // SAFETY: pt is a valid in/out pointer.
                unsafe {
                    let _ = GetCursorPos(&mut pt);
                    let _ = ScreenToClient(hwnd, &mut pt);
                }
                if m(|s| s.dragging_splitter) || over_splitter(pt.x, pt.y) {
                    // SAFETY: a system cursor.
                    unsafe {
                        SetCursor(LoadCursorW(None, IDC_SIZEWE).ok());
                    }
                    return LRESULT(1);
                }
            }
        }
        WM_LBUTTONDOWN => {
            let (x, y) = (lp.0 as u16 as i16 as i32, (lp.0 >> 16) as u16 as i16 as i32);
            if over_splitter(x, y) {
                m(|s| s.dragging_splitter = true);
                // SAFETY: capturing the mouse for our own window.
                unsafe {
                    SetCapture(hwnd);
                }
                invalidate(hwnd, false);
            }
            return zero;
        }
        WM_MOUSEMOVE => {
            if m(|s| s.dragging_splitter) {
                let rc = client(hwnd);
                let x = lp.0 as u16 as i16 as i32;
                let w = (rc.right - x - px(SPLITTER_WIDTH) / 2).max(px(BROWSER_MIN_WIDTH));
                if m(|s| std::mem::replace(&mut s.browser_width, w)) != w {
                    layout();
                    invalidate(hwnd, false);
                }
            }
            return zero;
        }
        WM_LBUTTONUP => {
            if m(|s| s.dragging_splitter) {
                // SAFETY: letting go of our own capture.
                unsafe {
                    let _ = ReleaseCapture();
                }
            }
            return zero;
        }
        WM_CAPTURECHANGED => {
            if m(|s| std::mem::take(&mut s.dragging_splitter)) {
                invalidate(hwnd, false);
            }
            return zero;
        }
        WM_CLOSE => {
            close_requested(hwnd);
            return zero;
        }
        WM_ENDSESSION => {
            // Windows ends the process once this returns, without WM_DESTROY: the teardown runs here, so what it saves
            // (a repository index read halfway) is kept.
            if wp.0 != 0 {
                // SAFETY: our own window.
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
            }
            return zero;
        }
        WM_DESTROY => {
            teardown();
            return zero;
        }
        _ => {}
    }
    // SAFETY: the default procedure for our own window.
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

/// The main window without what `WM_CREATE` starts for a real run (the store's saved connection, sleep mode, media,
/// the updater), for tests that already set this thread's store up: everything else goes to `main_proc`.
#[cfg(test)]
unsafe extern "system" fn test_main_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_CREATE => {
            m(|s| s.main = hwnd);
            theme_apply_window(hwnd);
            create_panes(hwnd);
            // The store is connected already: this builds the sidebar and the detail.
            m(|s| s.connected_layout = false);
            rebuild_for_connection();
            LRESULT(0)
        }
        WM_CLOSE | WM_ENDSESSION | WM_DESTROY => LRESULT(0),
        // SAFETY: the main window's own procedure, for the main window.
        _ => unsafe { main_proc(hwnd, msg, wp, lp) },
    }
}

/// Opens the main window, hidden, `width` x `height` in client pixels, over this thread's store (which the caller
/// connected, as `testing::ScreenFixture` does). Close it with [`close_test_window`].
#[cfg(test)]
pub fn open_test_window(width: i32, height: i32) -> HWND {
    const TEST_CLASS: PCWSTR = w!("BriareusMainTest");
    // SAFETY: registering (once per process; a second registration fails harmlessly) and creating our own window.
    unsafe {
        let instance = GetModuleHandleW(None).unwrap_or_default();
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(test_main_proc),
            hInstance: instance.into(),
            lpszClassName: TEST_CLASS,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            ..Default::default()
        };
        RegisterClassExW(&wc);
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            TEST_CLASS,
            w!("Briareus"),
            WS_POPUP | WS_CLIPCHILDREN,
            0,
            0,
            width,
            height,
            None,
            None,
            Some(instance.into()),
            None,
        )
        .expect("the test main window could not be created")
    }
}

/// Destroys the window [`open_test_window`] opened and its panes, leaving the store to its owner.
#[cfg(test)]
pub fn close_test_window() {
    detached::close_all();
    if let Some(o) = m(|s| s.overlay.take()) {
        o.destroy();
    }
    let panes = m(|s| [s.pairing.take(), s.sidebar.take(), s.detail.take(), s.panel.take(), s.browser.take()]);
    for p in panes.into_iter().flatten() {
        p.destroy();
    }
    let hwnd = m(std::mem::take).main;
    if !hwnd.is_invalid() {
        // SAFETY: our own window, destroyed once.
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
    }
}

/// Activates the manifest (common controls v6) here rather than at load, as the C does so it can live beside
/// MinGW's default one; then looks up TaskDialogIndirect, which only comctl32 v6 has.
fn activate_manifest(instance: HMODULE) {
    let mut exe = [0u16; 260];
    // SAFETY: exe is a valid buffer; the context's strings outlive CreateActCtxW, and the context stays active for
    // the process.
    unsafe {
        GetModuleFileNameW(Some(instance), &mut exe);
        let ctx = ACTCTXW {
            cbSize: size_of::<ACTCTXW>() as u32,
            dwFlags: ACTCTX_FLAG_RESOURCE_NAME_VALID | ACTCTX_FLAG_HMODULE_VALID,
            hModule: instance,
            lpSource: PCWSTR(exe.as_ptr()),
            lpResourceName: PCWSTR(IDR_MANIFEST as usize as *const u16),
            ..Default::default()
        };
        if let Ok(act) = CreateActCtxW(&ctx)
            && act != HANDLE(-1isize as *mut _)
        {
            let mut cookie = 0usize;
            let _ = ActivateActCtx(Some(act), &mut cookie);
        }
        if let Ok(comctl) = LoadLibraryW(w!("comctl32.dll"))
            && let Some(f) = GetProcAddress(comctl, windows::core::s!("TaskDialogIndirect"))
        {
            TASK_DIALOG.store(f as usize, Ordering::Relaxed);
        }
    }
}

/// With tracing on, how many messages of each kind the loop handled, written every 2 s: a queue that never empties
/// starves WM_TIMER, which Windows only makes when nothing else is waiting.
#[derive(Default)]
struct MessageCensus {
    since: Option<std::time::Instant>,
    counts: std::collections::BTreeMap<(u32, usize), u32>,
}

impl MessageCensus {
    fn count(&mut self, msg: &MSG) {
        if !crate::trace::enabled() {
            return;
        }
        let since = *self.since.get_or_insert_with(std::time::Instant::now);
        // Timers by id, everything else by message alone.
        let wparam = if msg.message == WM_TIMER { msg.wParam.0 } else { 0 };
        *self.counts.entry((msg.message, wparam)).or_default() += 1;
        if since.elapsed() >= std::time::Duration::from_secs(2) {
            let mut busiest: Vec<_> = std::mem::take(&mut self.counts).into_iter().collect();
            busiest.sort_by_key(|entry| std::cmp::Reverse(entry.1));
            let line: Vec<String> = busiest
                .iter()
                .take(8)
                .map(|((m, w), n)| if *m == WM_TIMER { format!("WM_TIMER({w:#x})x{n}") } else { format!("{m:#06x}x{n}") })
                .collect();
            crate::trace!("messages in 2 s: {}", line.join(" "));
            self.since = Some(std::time::Instant::now());
        }
    }
}

/// WinMain: crash handler, DPI awareness, the manifest's activation context, COM, common controls, the theme, the
/// main window opened maximized, and the message loop. Returns the process exit code.
pub fn run() -> i32 {
    crate::crash::crash_init();
    // SAFETY: process-wide setup on the UI thread before any window exists.
    let instance = unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        GetModuleHandleW(None).unwrap_or_default()
    };
    activate_manifest(instance);
    // SAFETY: COM and the common controls for this thread.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let icc = INITCOMMONCONTROLSEX {
            dwSize: size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_STANDARD_CLASSES | ICC_WIN95_CLASSES,
        };
        let _ = InitCommonControlsEx(&icc);
    }
    theme_init();
    // Started by ssh as its SSH_ASKPASS, for an SFTP session's password or host key: the prompt alone, no window.
    if let Some(code) = crate::sftp_session::askpass_main() {
        // SAFETY: balances the CoInitializeEx above.
        unsafe { CoUninitialize() };
        return code;
    }
    #[cfg(not(test))]
    crate::notifications::identify();
    // SAFETY: registering and creating the main window; its procedure is main_proc.
    let hwnd = unsafe {
        let icon = LoadIconW(Some(instance.into()), PCWSTR(IDI_APP as usize as *const u16)).unwrap_or_default();
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(main_proc),
            hInstance: instance.into(),
            lpszClassName: MAIN_CLASS,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hIcon: icon,
            hIconSm: icon,
            ..Default::default()
        };
        RegisterClassExW(&wc);
        // Sized for the dashboard's three columns at the monitor's DPI.
        // WS_CLIPCHILDREN: the background paints only between panes, never over a pane before it draws its own frame.
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            MAIN_CLASS,
            w!("Briareus"),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            1400,
            900,
            None,
            None,
            Some(instance.into()),
            None,
        )
    };
    let Ok(hwnd) = hwnd else { return 1 };
    // SAFETY: a plain query.
    let dpi = unsafe { GetDpiForWindow(hwnd) } as i32;
    if dpi != 96 && dpi != 0 {
        theme_set_dpi(dpi);
        // SAFETY: resizing our own window.
        unsafe {
            let _ = SetWindowPos(hwnd, None, 0, 0, MulDiv(1400, dpi, 96), MulDiv(900, dpi, 96), SWP_NOMOVE | SWP_NOZORDER);
        }
        for p in [sidebar_pane(), detail_pane(), m(|s| s.pairing.clone())].into_iter().flatten() {
            p.relayout();
        }
    }
    // The app always opens filling the screen, whatever the shortcut asks.
    // SAFETY: showing our own window.
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOWMAXIMIZED);
        let _ = UpdateWindow(hwnd);
    }
    let mut msg = MSG::default();
    // SAFETY: the thread's message loop.
    let mut census = MessageCensus::default();
    while unsafe { GetMessageW(&mut msg, None, 0, 0) }.0 > 0 {
        census.count(&msg);
        if msg.message == WM_KEYDOWN && msg.wParam.0 == 'H' as usize && key_down(VK_CONTROL.0) && key_down(VK_SHIFT.0) {
            // The SSH servers page (screens::ssh_servers), C `app_show_detail(ssh_servers_screen_new())`.
            if screens::ssh_servers::offered() {
                show_detail(screens::open(screens::ScreenKind::SshServers));
                continue;
            }
        }
        if pane_find_message(&msg) {
            continue;
        }
        if msg.message == WM_KEYDOWN && key_down(VK_MENU.0) && msg.wParam.0 == VK_LEFT.0 as usize {
            // Alt+Left goes back in whichever pane has the focus: the detail's, or a window of its own's.
            // SAFETY: a plain query.
            let focus = unsafe { GetFocus() };
            let mut pane = if focus.is_invalid() { None } else { detached::pane_of(focus) };
            if pane.is_none()
                && let Some(d) = detail_pane()
                && is_child_or_self(d.hwnd(), focus)
            {
                pane = Some(d);
            }
            // A terminal keeps Alt+Left.
            if let Some(pane) = pane
                && !crate::terminal::is_window(focus)
            {
                // SAFETY: a message to our own pane.
                unsafe {
                    SendMessageW(pane.hwnd(), WM_KEYDOWN, Some(WPARAM(VK_LEFT.0 as usize)), Some(LPARAM(0)));
                }
                continue;
            }
        }
        // SAFETY: standard message dispatch.
        unsafe {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    crate::updater::relaunch_if_asked();
    // SAFETY: balances CoInitializeEx.
    unsafe {
        CoUninitialize();
    }
    0
}
