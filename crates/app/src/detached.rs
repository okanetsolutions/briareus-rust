//! Port of app/detached.c: pages in windows of their own (screens.h "Windows of their own"). A detachable screen
//! moves out of the main window into a top-level window of its own, and back with its window button, so several can
//! sit side by side on different monitors.
//!
//! Ownership: this thread's list (C `g_windows`) holds each window's record from `open` until its WM_DESTROY. The
//! window's `GWLP_USERDATA` holds the record's address only as a key, looked up in the list before use.

use crate::app;
use crate::pane::{Pane, pane_window_visibility};
use crate::screens::ScreenRef;
use crate::theme::{px, theme_apply_window};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Once;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromRect};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, GetFocus, IsWindowEnabled, SetFocus};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

const WINDOW_CLASS: PCWSTR = w!("BriareusWindow");
const WM_DETACHED_DOCK: u32 = WM_APP + 63;
/// res/resource.h `IDI_APP`.
const IDI_APP: u16 = 101;

/// One window of its own (C `Detached`).
type Dock = fn(&Pane) -> bool;

struct Detached {
    hwnd: Cell<HWND>,
    pane: RefCell<Option<Pane>>,
    /// What had the keyboard when the window lost the foreground.
    focus: Cell<HWND>,
    sidebar: bool,
    dock: Option<Dock>,
    /// Disabled by `enable(.., false)`, so only those come back.
    modal_disabled: Cell<bool>,
}

thread_local! {
    static WINDOWS: RefCell<Vec<Rc<Detached>>> = const { RefCell::new(Vec::new()) };
}

fn windows_now() -> Vec<Rc<Detached>> {
    WINDOWS.with(|w| w.borrow().clone())
}
fn forget(w: &Rc<Detached>) {
    WINDOWS.with(|list| list.borrow_mut().retain(|x| !Rc::ptr_eq(x, w)));
}
fn find_key(key: *const Detached) -> Option<Rc<Detached>> {
    if key.is_null() {
        return None;
    }
    WINDOWS.with(|list| list.borrow().iter().find(|w| Rc::as_ptr(w) == key).cloned())
}
fn find_hwnd(hwnd: HWND) -> Option<Rc<Detached>> {
    WINDOWS.with(|list| list.borrow().iter().find(|w| w.hwnd.get() == hwnd).cloned())
}
fn held(w: &Detached) -> Option<Pane> {
    w.pane.borrow().clone()
}
fn root_of(hwnd: HWND) -> HWND {
    // SAFETY: a plain query.
    unsafe { GetAncestor(hwnd, GA_ROOT) }
}

/// Back to the main window's detail, unless the page there keeps its unsaved changes.
fn dock(w: &Rc<Detached>) {
    let Some(pane) = held(w) else { return };
    if let Some(reattach) = w.dock {
        if pane.can_leave() && reattach(&pane) {
            // SAFETY: the reattach callback has accepted the tab in the main window.
            let _ = unsafe { DestroyWindow(w.hwnd.get()) };
            let main = app::window();
            // SAFETY: restoring the main window if minimized.
            if unsafe { IsIconic(main) }.as_bool() {
                let _ = unsafe { ShowWindow(main, SW_RESTORE) };
            }
            app::bring_forward(main);
        }
        return;
    }
    if pane.root().is_none() || pane.depth() != 1 || !app::detail_can_leave() {
        return;
    }
    let Some(s) = pane.take_root() else { return };
    app::show_detail(s);
    let main = app::window();
    // SAFETY: our own window; the main window is restored and brought forward.
    unsafe {
        let _ = DestroyWindow(w.hwnd.get());
        if IsIconic(main).as_bool() {
            let _ = ShowWindow(main, SW_RESTORE);
        }
        crate::app::bring_forward(main);
    }
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_NCCREATE {
        // SAFETY: WM_NCCREATE's lParam is the CREATESTRUCTW; its create param is the key `open` passed.
        let key = unsafe { (*(lp.0 as *const CREATESTRUCTW)).lpCreateParams } as *const Detached;
        if let Some(w) = find_key(key) {
            w.hwnd.set(hwnd);
            // SAFETY: storing the key on our own window.
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, key as isize);
            }
        }
        // SAFETY: the default procedure for our own window.
        return unsafe { DefWindowProcW(hwnd, msg, wp, lp) };
    }
    // SAFETY: reading our own window's user data, used only as a key.
    let w = find_key(unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const Detached);
    match msg {
        WM_CREATE => {
            theme_apply_window(hwnd);
            if let Some(w) = &w {
                let pane = Pane::create(hwnd, w.sidebar);
                pane.set_titles_window();
                let weak = Rc::downgrade(w);
                pane.set_move_button(
                    '\u{E90D}',
                    "Back to the main window",
                    // The window's ↙ asks for the screen to go back to the main window once the click is over.
                    Rc::new(move || {
                        if let Some(w) = weak.upgrade() {
                            // SAFETY: posting to our own window.
                            unsafe {
                                let _ = PostMessageW(Some(w.hwnd.get()), WM_DETACHED_DOCK, WPARAM(0), LPARAM(0));
                            }
                        }
                    }),
                );
                *w.pane.borrow_mut() = Some(pane);
            }
            return LRESULT(0);
        }
        WM_SHOWWINDOW => pane_window_visibility(hwnd, wp.0 != 0),
        WM_SIZE => {
            let minimized = wp.0 == SIZE_MINIMIZED as usize;
            pane_window_visibility(hwnd, !minimized);
            if let Some(pane) = w.as_ref().and_then(|w| held(w))
                && !minimized
            {
                let mut rc = RECT::default();
                // SAFETY: rc is a valid out pointer.
                unsafe {
                    let _ = GetClientRect(hwnd, &mut rc);
                }
                pane.set_bounds(&rc);
            }
            return LRESULT(0);
        }
        WM_ERASEBKGND => return LRESULT(1),
        WM_ACTIVATE => {
            // Keys go back to where they went before the window lost the foreground: a composer, a page, or the pane.
            if let Some(w) = &w
                && let Some(pane) = held(w)
            {
                // SAFETY: focus queries and moves within our own window.
                unsafe {
                    if (wp.0 & 0xffff) as u32 == WA_INACTIVE {
                        w.focus.set(GetFocus());
                    } else {
                        let focus = w.focus.get();
                        let back = !focus.is_invalid() && IsChild(hwnd, focus).as_bool();
                        let _ = SetFocus(Some(if back { focus } else { pane.hwnd() }));
                    }
                }
                return LRESULT(0);
            }
        }
        WM_GETMINMAXINFO => {
            // SAFETY: WM_GETMINMAXINFO's lParam is a MINMAXINFO for the message.
            let mmi = unsafe { &mut *(lp.0 as *mut MINMAXINFO) };
            mmi.ptMinTrackSize.x = px(420);
            mmi.ptMinTrackSize.y = px(320);
            return LRESULT(0);
        }
        WM_DPICHANGED => {
            // SAFETY: WM_DPICHANGED's lParam is the suggested window rectangle.
            let rc = unsafe { *(lp.0 as *const RECT) };
            // SAFETY: moving our own window.
            unsafe {
                let _ = SetWindowPos(hwnd, None, rc.left, rc.top, rc.right - rc.left, rc.bottom - rc.top, SWP_NOZORDER | SWP_NOACTIVATE);
            }
            return LRESULT(0);
        }
        WM_DETACHED_DOCK => {
            if let Some(w) = &w {
                dock(w);
            }
            return LRESULT(0);
        }
        WM_CLOSE => {
            if let Some(w) = &w
                && w.dock.is_some()
            {
                dock(w);
                return LRESULT(0);
            }
            if let Some(pane) = w.as_ref().and_then(|w| held(w))
                && !pane.can_leave()
            {
                return LRESULT(0);
            }
        }
        WM_DESTROY => {
            let Some(w) = w else { return LRESULT(0) };
            // SAFETY: clearing our own window's user data.
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            }
            forget(&w);
            let pane = w.pane.borrow_mut().take();
            if let Some(pane) = pane {
                pane.destroy();
            }
            return LRESULT(0);
        }
        _ => {}
    }
    // SAFETY: the default procedure for our own window.
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

fn register_class() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        // SAFETY: the module handle of the running executable, its icon and a system cursor.
        unsafe {
            let instance = GetModuleHandleW(None).unwrap_or_default();
            let icon = LoadIconW(Some(instance.into()), PCWSTR(IDI_APP as usize as *const u16)).unwrap_or_default();
            let wc = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(window_proc),
                hInstance: instance.into(),
                lpszClassName: WINDOW_CLASS,
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                hIcon: icon,
                hIconSm: icon,
                ..Default::default()
            };
            RegisterClassExW(&wc);
        }
    });
}

/// Opens `screen` as the root of a new top-level window, over `at` (screen coordinates) when given, kept on that
/// monitor; `sidebar` gives its pane the sidebar's colour and padding. Its pane, or `None` (the screen destroyed)
/// when it could not. A detachable screen gets a button there that moves it back into the main window's detail.
pub fn open(screen: ScreenRef, at: Option<&RECT>, sidebar: bool) -> Option<Pane> {
    open_window(screen, at, sidebar, None)
}

pub(crate) fn open_tab(screen: ScreenRef, at: &RECT, dock: Dock) -> Option<Pane> {
    open_window(screen, Some(at), false, Some(dock))
}

fn open_window(screen: ScreenRef, at: Option<&RECT>, sidebar: bool, dock: Option<Dock>) -> Option<Pane> {
    register_class();
    let (mut x, mut y, mut cx, mut cy) = (CW_USEDEFAULT, CW_USEDEFAULT, px(1100), px(800));
    if let Some(at) = at.filter(|r| r.right > r.left && r.bottom > r.top) {
        x = at.left + px(24);
        y = at.top + px(24);
        cx = at.right - at.left;
        cy = at.bottom - at.top;
        // Kept on the monitor it popped out on.
        let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        // SAFETY: mi is a valid out pointer.
        if unsafe { GetMonitorInfoW(MonitorFromRect(at, MONITOR_DEFAULTTONEAREST), &mut mi) }.as_bool() {
            let wa = mi.rcWork;
            cx = cx.min(wa.right - wa.left);
            cy = cy.min(wa.bottom - wa.top);
            if x + cx > wa.right {
                x = wa.right - cx;
            }
            if y + cy > wa.bottom {
                y = wa.bottom - cy;
            }
            x = x.max(wa.left);
            y = y.max(wa.top);
        }
    }
    let w = Rc::new(Detached {
        hwnd: Cell::new(HWND::default()),
        pane: RefCell::new(None),
        focus: Cell::new(HWND::default()),
        sidebar,
        dock,
        modal_disabled: Cell::new(false),
    });
    WINDOWS.with(|list| list.borrow_mut().push(w.clone()));
    let key = Rc::as_ptr(&w) as *const std::ffi::c_void;
    // Not owned by the main window: it stays put when that one is minimized, and has its own taskbar button.
    // SAFETY: the class is registered; `key` is only compared against the list, never dereferenced.
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_APPWINDOW,
            WINDOW_CLASS,
            w!("Briareus"),
            WS_OVERLAPPEDWINDOW,
            x,
            y,
            cx,
            cy,
            None,
            None,
            GetModuleHandleW(None).ok().map(Into::into),
            Some(key),
        )
    };
    let (Ok(hwnd), Some(pane)) = (hwnd, held(&w)) else {
        forget(&w);
        screen.destroy();
        return None;
    };
    let mut rc = RECT::default();
    // SAFETY: rc is a valid out pointer; then showing our own window.
    unsafe {
        let _ = GetClientRect(hwnd, &mut rc);
    }
    pane.set_bounds(&rc);
    pane.set_root(Some(screen));
    // SAFETY: showing our own window.
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
        crate::app::bring_forward(hwnd);
    }
    Some(pane)
}

/// The pane of the window whose root screen has this id, or `None`.
pub fn find(id: &str) -> Option<Pane> {
    windows_now().iter().filter_map(|w| held(w)).find(|p| p.root().is_some_and(|r| r.has_id(id)))
}
/// Whether the pane fills a window of its own.
pub fn pane(pane: &Pane) -> bool {
    windows_now().iter().any(|w| held(w).as_ref() == Some(pane))
}
/// The pane of the window holding `hwnd`.
pub fn pane_of(hwnd: HWND) -> Option<Pane> {
    if hwnd.is_invalid() {
        return None;
    }
    find_hwnd(root_of(hwnd)).and_then(|w| held(&w))
}
/// Brings the pane's window to the front, restored.
pub fn raise(pane: &Pane) {
    let hwnd = root_of(pane.hwnd());
    // SAFETY: our own window.
    unsafe {
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        }
        crate::app::bring_forward(hwnd);
    }
}
/// Closes the pane's window once the message in hand is done, so a screen may close its own.
pub fn close(pane: &Pane) {
    // SAFETY: posting to our own window.
    unsafe {
        let _ = PostMessageW(Some(root_of(pane.hwnd())), WM_CLOSE, WPARAM(0), LPARAM(0));
    }
}
/// Whether any of them is on screen, not minimized.
pub fn any_shown() -> bool {
    // SAFETY: plain queries.
    windows_now()
        .iter()
        .any(|w| unsafe { IsWindowVisible(w.hwnd.get()).as_bool() && !IsIconic(w.hwnd.get()).as_bool() })
}
/// They all may close (signing out, quitting): false when one keeps its unsaved changes, or the windows changed
/// inside a leave guard.
pub fn can_leave_all() -> bool {
    let list = windows_now();
    for (i, w) in list.iter().enumerate() {
        if held(w).is_some_and(|p| !p.can_leave()) {
            return false;
        }
        let same = WINDOWS.with(|now| {
            let now = now.borrow();
            now.len() == list.len() && now.get(i).is_some_and(|x| Rc::ptr_eq(x, w))
        });
        if !same {
            return false;
        }
    }
    true
}
/// Closes them all, without asking.
pub fn close_all() {
    loop {
        let (count, last) = WINDOWS.with(|list| {
            let list = list.borrow();
            (list.len(), list.last().cloned())
        });
        let Some(last) = last else { return };
        // SAFETY: our own window; its WM_DESTROY forgets it.
        unsafe {
            let _ = DestroyWindow(last.hwnd.get());
        }
        if WINDOWS.with(|list| list.borrow().len()) == count {
            break;
        }
    }
}
/// They take a new theme.
pub fn themed() {
    for w in windows_now() {
        theme_apply_window(w.hwnd.get());
        let Some(pane) = held(&w) else { continue };
        // SAFETY: a message to our own pane.
        unsafe {
            SendMessageW(pane.hwnd(), WM_THEMECHANGED, Some(WPARAM(0)), Some(LPARAM(0)));
        }
        pane.relayout();
    }
}
/// Disables every one of them but `except`, or enables again the ones it disabled. Only the windows this disabled
/// come back, so one a file picker disabled stays disabled under it.
pub fn enable(except: Option<HWND>, enabled: bool) {
    for w in windows_now() {
        let hwnd = w.hwnd.get();
        // SAFETY: enabling our own windows.
        unsafe {
            if enabled {
                if w.modal_disabled.get() {
                    let _ = EnableWindow(hwnd, true);
                }
                w.modal_disabled.set(false);
            } else if Some(hwnd) != except && IsWindowEnabled(hwnd).as_bool() {
                let _ = EnableWindow(hwnd, false);
                w.modal_disabled.set(true);
            }
        }
    }
}
