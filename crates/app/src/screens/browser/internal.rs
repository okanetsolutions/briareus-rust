//! Port of app/screen_browser_internal.h: the browser family's shared screen state, constants and small helpers.
//!
//! A session's shared browser, as the dashboard's browser panel: the headless Chromium on the server that the
//! session's agent drives through Playwright, shown here as the frames its event stream sends and driven with this
//! window's mouse and keyboard (`POST …/browser/input`), on the same tabs at the same time. As Claude's browser pane, it
//! docks as a column beside the conversation under a compact bar of its own (the tabs and ＋, pop out, ⋯, expand and
//! close, then back, forward, reload and the address), and pops out into a window of its own that can dock again.

use super::feed::Feed;
use crate::common::Poller;
use crate::store::{self, Slot};
use briareus_core::browser::{BrowserInputs, BrowserRect, BrowserState, BrowserTab};
use briareus_core::json::Json;
use std::cell::RefCell;
use std::rc::Rc;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT};
use windows::Win32::UI::WindowsAndMessaging::WM_APP;

pub(crate) const WM_BROWSER_FEED: u32 = WM_APP + 61;
/// A decoded frame's longest side.
pub(crate) const MAX_SIDE: u32 = 8192;

pub(crate) const ACT_START: i32 = 1000;
pub(crate) const ACT_STOP: i32 = 1001;
pub(crate) const ACT_BACK: i32 = 1002;
pub(crate) const ACT_FORWARD: i32 = 1003;
pub(crate) const ACT_RELOAD: i32 = 1004;
pub(crate) const ACT_NEW_TAB: i32 = 1005;
pub(crate) const ACT_CLOSE_TAB: i32 = 1006;
pub(crate) const ACT_TAB: i32 = 1007;
pub(crate) const ACT_MORE: i32 = 1008;
pub(crate) const ACT_EXPAND: i32 = 1009;
pub(crate) const ACT_DETACH: i32 = 1010;
pub(crate) const ACT_DOCK: i32 = 1011;
pub(crate) const ACT_CLOSE_PANE: i32 = 1012;
pub(crate) const ACT_PREVIEW_FEEDBACK: i32 = 1013;

pub(crate) const TIMER_POLL: usize = 1;
pub(crate) const TIMER_RECONNECT: usize = 2;

pub(crate) const ID_ADDRESS: i32 = 401;

pub(crate) const MORE_RELOAD: usize = 1;
pub(crate) const MORE_CLOSE_TAB: usize = 2;
pub(crate) const MORE_START: usize = 3;
pub(crate) const MORE_STOP: usize = 4;
pub(crate) const MORE_DETACH: usize = 5;
pub(crate) const MORE_DOCK: usize = 6;
pub(crate) const MORE_TAB: usize = 100;

/// What the view window paints, shared between the screen and the view's window procedure so that the view can paint
/// even while one of the screen's callbacks runs (a modal confirmation).
#[derive(Default)]
pub(crate) struct ViewState {
    /// The picture on show: BGRA rows, its pixel size and the page's CSS size.
    pub pixels: Option<Vec<u8>>,
    pub pw: i32,
    pub ph: i32,
    pub fw: i32,
    pub fh: i32,
    /// Where it was last drawn in the view.
    pub drawn: BrowserRect,
    /// A feed is open (the note says it waits for the first picture rather than connecting).
    pub feeding: bool,
}

/// C `BrowserScreen`.
pub(crate) struct BrowserScreen {
    pub session_id: String,
    pub title: String,
    pub state: BrowserState,
    pub state_read: bool,
    pub starting: bool,
    pub stopping: bool,
    pub closed_session: bool,
    /// The last failure of an action, shown over the picture.
    pub error: Option<String>,
    /// Why the state could not be read; gone once it or the stream comes through.
    pub state_error: Option<String>,
    pub req_state: Slot,
    pub req_toggle: Slot,
    pub req_input: Slot,
    pub req_screenshot: Slot,
    pub screenshot_error: Option<String>,
    /// Reads the state while the browser is down: the agent's next turn starts it.
    pub poller: Poller,
    pub feed: Option<Feed>,
    pub failures: i32,
    pub shown: bool,
    pub view: Option<HWND>,
    pub address: Option<HWND>,
    /// Content coordinates from the last layout.
    pub view_rc: RECT,
    pub address_rc: RECT,
    pub picture: Rc<RefCell<ViewState>>,
    pub inputs: BrowserInputs,
    /// The pointer: a press becomes a click when it is let go where it started, else a drag of down, moves and up.
    pub pressing: bool,
    pub dragging: bool,
    pub press_x: i32,
    pub press_y: i32,
    pub clicks: i32,
    pub button: &'static str,
    pub high_surrogate: u16,
    /// In a window of its own rather than docked beside the conversation.
    pub detached: bool,
    /// That window's title as last set.
    pub window_title: Option<String>,
}

impl BrowserScreen {
    pub fn new(session_id: &str, title: &str, on: bool, running: bool, detached: bool) -> BrowserScreen {
        BrowserScreen {
            session_id: session_id.to_string(),
            title: title.to_string(),
            state: BrowserState { on, running, ..Default::default() },
            state_read: false,
            starting: false,
            stopping: false,
            closed_session: false,
            error: None,
            state_error: None,
            req_state: None,
            req_toggle: None,
            req_input: None,
            req_screenshot: None,
            screenshot_error: None,
            poller: Poller::default(),
            feed: None,
            failures: 0,
            shown: false,
            view: None,
            address: None,
            view_rc: RECT::default(),
            address_rc: RECT::default(),
            picture: Rc::new(RefCell::new(ViewState::default())),
            inputs: BrowserInputs::new(),
            pressing: false,
            dragging: false,
            press_x: 0,
            press_y: 0,
            clicks: 0,
            button: "left",
            high_surrogate: 0,
            detached,
            window_title: None,
        }
    }
}

/// C `screen_browser_can_drive`: this token may act in the browser.
pub(crate) fn can_drive() -> bool {
    store::can_manage() && store::supports("browser_input")
}

/// C `screen_browser_simple_input`: `{"type": type}`.
pub(crate) fn simple_input(kind: &str) -> Json {
    let mut j = Json::object();
    j.set_str("type", Some(kind));
    j
}

fn key_down(vk: u16) -> bool {
    // SAFETY: a plain query of this thread's keyboard state.
    unsafe { GetKeyState(i32::from(vk)) < 0 }
}

/// C `screen_browser_add_modifiers`: the modifier keys held now.
pub(crate) fn add_modifiers(input: &mut Json, with_shift: bool) {
    let mut mods = Json::array();
    if key_down(VK_MENU.0) {
        mods.push(Json::string("alt"));
    }
    if key_down(VK_CONTROL.0) {
        mods.push(Json::string("ctrl"));
    }
    if key_down(VK_LWIN.0) || key_down(VK_RWIN.0) {
        mods.push(Json::string("meta"));
    }
    if with_shift && key_down(VK_SHIFT.0) {
        mods.push(Json::string("shift"));
    }
    if mods.count() > 0 {
        input.set("modifiers", mods);
    }
}

/// C `screen_browser_tab_label`: a tab's title for its strip, the page title, else its address.
pub(crate) fn tab_label(tab: &BrowserTab) -> &str {
    if !tab.title.is_empty() {
        &tab.title
    } else if !tab.url.is_empty() && tab.url != "about:blank" {
        &tab.url
    } else {
        "New tab"
    }
}
