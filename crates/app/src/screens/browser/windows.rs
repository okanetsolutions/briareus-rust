//! Port of app/screen_browser_windows.c: docked beside the conversation, or in a window of its own.

use super::chrome::conversation_shown;
use super::internal::*;
use super::{browser_new, new};
use crate::pane::Pane;
use crate::{app, detached, store};
use briareus_core::models::Session;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::UI::WindowsAndMessaging::{DestroyWindow, GA_ROOT, GetAncestor, GetWindowRect, SetForegroundWindow};

/// A move asked for by the browser screen, done once the click that asked for it is over.
struct Move {
    op: i32,
    session_id: String,
    title: String,
    on: bool,
    running: bool,
}

/// A popped-out browser's window: one of detached.rs's, its root screen the session's browser.
fn find_window(session_id: &str) -> Option<Pane> {
    detached::find(&format!("browser:{session_id}"))
}

fn window_of(p: &Pane) -> HWND {
    // SAFETY: a plain query.
    unsafe { GetAncestor(p.hwnd(), GA_ROOT) }
}

fn close_window(p: &Pane) {
    // SAFETY: our own top-level window; its WM_DESTROY takes the pane down.
    let _ = unsafe { DestroyWindow(window_of(p)) };
}

/// Whether the docked browser is this session's.
fn docked_is(session_id: &str) -> bool {
    app::browser_pane().and_then(|p| p.root()).is_some_and(|r| r.has_id(&format!("browser:{session_id}")))
}

/// Where the browser is shown changes once the click that asked for it is over: the screen that asked goes with it.
fn do_move(m: Move) {
    let w = find_window(&m.session_id);
    let is_docked = docked_is(&m.session_id);
    match m.op {
        ACT_CLOSE_PANE => {
            if let Some(w) = &w {
                close_window(w);
            } else if is_docked {
                app::set_browser(None);
            }
        }
        ACT_DETACH => {
            if !is_docked {
                return;
            }
            let mut at = RECT::default();
            if let Some(b) = app::browser_pane() {
                // SAFETY: `at` is a valid out pointer.
                let _ = unsafe { GetWindowRect(b.hwnd(), &mut at) };
            }
            app::set_browser(None);
            detached::open(browser_new(&m.session_id, &m.title, m.on, m.running, true), Some(&at), true);
        }
        ACT_DOCK => {
            let Some(w) = w else { return };
            if !app::browser_dockable() || !conversation_shown(&m.session_id) {
                return;
            }
            close_window(&w);
            app::set_browser(Some(browser_new(&m.session_id, &m.title, m.on, m.running, false)));
            // SAFETY: our own main window.
            let _ = unsafe { SetForegroundWindow(app::window()) };
        }
        _ => {}
    }
}

impl BrowserScreen {
    /// C `screen_browser_post_move`.
    pub(crate) fn post_move(&self, op: i32) {
        let m = Move {
            op,
            session_id: self.session_id.clone(),
            title: self.title.clone(),
            on: self.state.on,
            running: self.state.running,
        };
        store::defer(move || do_move(m));
    }
}

/// C `browser_open`: the conversation header's Browser. Raises the session's browser window, closes its docked column,
/// or opens it: docked beside the conversation when there is room, else in a window of its own.
pub fn open(session: &Session) {
    let id = session.id();
    if let Some(w) = find_window(id) {
        detached::raise(&w);
        return;
    }
    if docked_is(id) {
        app::set_browser(None);
        return;
    }
    if app::browser_dockable() && conversation_shown(id) {
        app::set_browser(Some(new(session)));
        return;
    }
    // Too narrow for a column beside the conversation, or the conversation is in a window of its own: a window of its
    // own.
    let (on, running) = briareus_core::browser::browser_session_on(&session.raw);
    detached::open(browser_new(id, session.display_title(), on, running, true), None, true);
}
