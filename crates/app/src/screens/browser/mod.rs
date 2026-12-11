//! Port of app/screen_browser.c (and its parts screen_browser_chrome.c, _feed.c, _viewport.c, _windows.c): a
//! session's shared browser, as the dashboard's browser panel. See `internal` for what it is.

mod chrome;
mod feed;
pub(crate) mod internal;
mod viewport;
mod windows;

pub use self::windows::open;

use self::internal::*;
use super::{Cx, HeaderInfo, Screen, ScreenKind, ScreenRef};
use crate::app;
use crate::doc::Doc;
use crate::store::{self, Request};
use ::windows::Win32::Foundation::{HWND, POINT, RECT};
use ::windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, DestroyWindow, IsWindowVisible, KillTimer, MENU_ITEM_FLAGS, MF_CHECKED,
    MF_GRAYED, MF_SEPARATOR, MF_STRING, SW_HIDE, ShowWindow, TPM_RETURNCMD, TPM_RIGHTALIGN, TRACK_POPUP_MENU_FLAGS,
    TrackPopupMenu,
};
use ::windows::core::PCWSTR;
use briareus_core::browser::browser_session_on;
use briareus_core::json::Json;
use briareus_core::models::Session;
use briareus_core::strutil::utf8_to_wide;

pub const KIND: ScreenKind = ScreenKind::Browser;

/// C `browser_offered`: whether the conversation header offers the browser.
pub fn offered() -> bool {
    store::supports("browser")
}

/// C `screen_browser_browser_new`.
pub(crate) fn browser_new(session_id: &str, title: &str, on: bool, running: bool, detached: bool) -> ScreenRef {
    ScreenRef::new(Some(&format!("browser:{session_id}")), BrowserScreen::new(session_id, title, on, running, detached))
}

/// C `browser_screen_new`: the session's browser, docked. The session record says whether the browser is on before
/// the first read does.
pub fn new(session: &Session) -> ScreenRef {
    let (on, running) = browser_session_on(&session.raw);
    browser_new(session.id(), session.display_title(), on, running, false)
}

/// A popup menu of `(id, text, flags)` items (id 0 for a separator); the chosen id, or 0.
fn popup(owner: Option<HWND>, items: &[(usize, String, MENU_ITEM_FLAGS)], flags: TRACK_POPUP_MENU_FLAGS, pt: POINT) -> usize {
    // SAFETY: a menu of our own, destroyed before returning; each label outlives its AppendMenuW call.
    unsafe {
        let Ok(menu) = CreatePopupMenu() else { return 0 };
        for (id, text, f) in items {
            if *id == 0 {
                let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            } else {
                let label = utf8_to_wide(text);
                let _ = AppendMenuW(menu, *f, *id, PCWSTR(label.as_ptr()));
            }
        }
        let chosen = TrackPopupMenu(menu, flags | TPM_RETURNCMD, pt.x, pt.y, None, owner.unwrap_or_default(), None);
        let _ = DestroyMenu(menu);
        chosen.0.max(0) as usize
    }
}

fn grayed(enabled: bool) -> MENU_ITEM_FLAGS {
    if enabled { MF_STRING } else { MF_STRING | MF_GRAYED }
}

impl BrowserScreen {
    /// C `screen_browser_changed`.
    pub(crate) fn changed(&self, cx: &Cx) {
        cx.relayout();
        cx.header_changed();
    }

    /// C `screen_browser_stop_feed`.
    pub(crate) fn stop_feed(&mut self, cx: &Cx) {
        self.feed = None;
        self.picture.borrow_mut().feeding = false;
        if let Some(hwnd) = cx.hwnd() {
            // SAFETY: the reconnect timer on our own pane's window.
            let _ = unsafe { KillTimer(Some(hwnd), TIMER_RECONNECT) };
        }
    }

    fn start_feed(&mut self) {
        if self.feed.is_some() || !self.shown || !self.state.running || store::offline() || !store::supports("browser_stream") {
            return;
        }
        let Some(view) = self.view else { return };
        self.feed = feed::Feed::start(&self.session_id, view);
        self.picture.borrow_mut().feeding = self.feed.is_some();
        if self.feed.is_some() {
            self.req_screenshot = None;
        }
    }

    /// C `screen_browser_went_down`: the browser went down; the stream stops and the picture goes; the state is polled
    /// until it comes back.
    pub(crate) fn went_down(&mut self, cx: &Cx) {
        self.state.running = false;
        self.stop_feed(cx);
        self.show_frame(None);
        self.req_screenshot = None;
        self.screenshot_error = None;
        self.inputs = Default::default();
        if self.shown
            && !self.poller.running
            && let Some(pane) = cx.pane()
        {
            self.poller.start(&pane, TIMER_POLL, 5000);
        }
    }

    fn screenshot_done(&mut self, cx: &Cx, req: Request) {
        self.req_screenshot = None;
        if !self.state.running || self.feed.is_some() {
            return;
        }
        if !req.ok {
            self.screenshot_error = Some(req.error_text());
        } else if let Some(image) = req.bytes.as_deref().and_then(|bytes| crate::picture::picture_decode(bytes, 1920, 1080)) {
            let picture = image.picture;
            self.show_frame(Some(feed::Frame { pixels: picture.pixels, pw: picture.width, ph: picture.height, fw: 0, fh: 0 }));
        } else {
            self.screenshot_error = Some("The browser screenshot could not be opened.".into());
        }
        self.changed(cx);
    }

    fn came_up(&mut self, cx: &Cx) {
        self.poller.stop();
        self.failures = 0;
        self.start_feed();
        self.set_address();
        // F5 and other state reads reach here after reading the active tab.
        if self.shown && self.feed.is_none() && store::supports("sessionsBrowserScreenshot") {
            self.screenshot_error = None;
            let args = super::preview::session_args(&self.session_id);
            self.req_screenshot = Some(store::call("sessionsBrowserScreenshot", args, 0, cx.deliver(Self::screenshot_done)));
        }
    }

    pub(crate) fn feedback_url(&self) -> Option<&str> {
        self.state.active_tab().map(|tab| tab.url.as_str()).filter(|url| {
            self.state.running && super::preview_feedback::offered() && briareus_core::board::safe_browser_url(url)
        })
    }

    // MARK: - Reading and switching

    fn state_done(&mut self, cx: &Cx, req: Request) {
        self.req_state = None;
        let failed = !req.ok;
        self.state_read = true;
        if req.ok {
            self.closed_session = false;
            self.state_error = None;
            if let Some(result) = &req.result {
                self.state.read(result.get("browser"));
            }
            if self.state.running {
                self.came_up(cx);
            } else {
                self.went_down(cx);
            }
        } else {
            // A 401 already invalidated the credentials in the store.
            store::request_error_into(&mut self.state_error, &req);
            // A read that failed is tried again, sooner or later as the server says.
            if self.shown
                && !self.poller.running
                && let Some(pane) = cx.pane()
            {
                self.poller.start(&pane, TIMER_POLL, 5000);
            }
        }
        self.poller.finished(failed, req.error.as_ref().map_or(-1.0, |e| e.retry_after));
        self.changed(cx);
    }

    /// C `screen_browser_read_state`.
    pub(crate) fn read_state(&mut self, cx: &Cx) {
        if store::is_pending(&self.req_state) || !store::supports("browser") {
            return;
        }
        let mut a = Json::object();
        a.set_str("sessionId", Some(&self.session_id));
        self.req_state = Some(store::call("browser", a, 0, cx.deliver(BrowserScreen::state_done)));
    }

    fn toggle_done(&mut self, cx: &Cx, req: Request) {
        self.req_toggle = None;
        let on = req.operation == "browser_on";
        self.starting = false;
        self.stopping = false;
        if !req.ok {
            store::request_error_into(&mut self.error, &req);
            // 409: the conversation is closed, and its browser with it until it is reopened.
            if on && req.error.as_ref().is_some_and(|e| e.status == 409) {
                self.closed_session = true;
            }
        } else if on {
            self.error = None;
            if let Some(result) = &req.result {
                self.state.read(result.get("browser"));
            }
            self.state.on = true;
            if self.state.running {
                self.came_up(cx);
            } else {
                self.went_down(cx);
            }
        } else {
            self.error = None;
            self.state.tabs.clear();
            self.state.active = None;
            self.state.on = false;
            self.went_down(cx);
        }
        self.changed(cx);
    }

    fn switch_browser(&mut self, cx: &Cx, on: bool) {
        if store::is_pending(&self.req_toggle) || !store::supports(if on { "browser_on" } else { "browser_off" }) {
            return;
        }
        if !on
            && !app::confirm(
                "Switch the browser off?",
                "The agent loses its browser tools until it is switched on again. Its tabs close; cookies and logins are kept until the conversation is deleted.",
                Some("Switch off"),
                false,
            )
        {
            return;
        }
        if on {
            self.starting = true;
        } else {
            self.stopping = true;
        }
        self.error = None;
        let mut a = Json::object();
        a.set_str("sessionId", Some(&self.session_id));
        let op = if on { "browser_on" } else { "browser_off" };
        self.req_toggle = Some(store::call(op, a, 0, cx.deliver(BrowserScreen::toggle_done)));
        self.changed(cx);
    }

    fn send_tab(&mut self, cx: &Cx, kind: &str, index: usize) {
        let input = self.tab_input(kind, index);
        self.send_input(cx, input);
    }

    fn close_active_tab(&mut self, cx: &Cx) {
        let Some(tab) = self.state.active_tab() else { return };
        let mut j = simple_input("closeTab");
        j.set_str("tab", Some(&tab.id));
        self.send_input(cx, Some(j));
    }

    /// ⋯: the tabs the strip has no room for, the tab in view's reload and close, switching the browser on or off, and
    /// where it is shown.
    fn more_menu(&mut self, cx: &Cx, pt: POINT) {
        let drive = can_drive() && self.state.running;
        let has_tab = self.state.active_tab().is_some();
        let mut items: Vec<(usize, String, MENU_ITEM_FLAGS)> = Vec::new();
        if self.state.running && self.state.tabs.len() > 1 {
            for (i, tab) in self.state.tabs.iter().enumerate().take(50) {
                let checked = if self.state.active.as_deref() == Some(tab.id.as_str()) { MF_CHECKED } else { MENU_ITEM_FLAGS(0) };
                items.push((MORE_TAB + i, tab_label(tab).to_string(), grayed(drive) | checked));
            }
            items.push((0, String::new(), MF_SEPARATOR));
        }
        items.push((MORE_RELOAD, "Reload\tF5".into(), grayed(drive)));
        items.push((MORE_CLOSE_TAB, "Close this tab".into(), grayed(drive && has_tab)));
        let busy = self.stopping || self.starting;
        if store::can_manage() && self.state.on && store::supports("browser_off") {
            items.push((0, String::new(), MF_SEPARATOR));
            items.push((MORE_STOP, "Switch the browser off\u{2026}".into(), grayed(!busy)));
        } else if store::can_manage() && store::supports("browser_on") {
            items.push((0, String::new(), MF_SEPARATOR));
            items.push((MORE_START, "Start the browser".into(), grayed(!busy)));
        }
        items.push((0, String::new(), MF_SEPARATOR));
        if self.detached {
            items.push((MORE_DOCK, "Dock beside the conversation".into(), grayed(self.can_dock())));
        } else {
            items.push((MORE_DETACH, "Open in a separate window".into(), MF_STRING));
        }
        let chosen = popup(cx.hwnd(), &items, TPM_RIGHTALIGN, pt);
        if chosen >= MORE_TAB && chosen - MORE_TAB < self.state.tabs.len() {
            self.send_tab(cx, "tab", chosen - MORE_TAB);
            return;
        }
        match chosen {
            MORE_RELOAD => self.send_input(cx, Some(simple_input("reload"))),
            MORE_CLOSE_TAB => self.close_active_tab(cx),
            MORE_START => self.switch_browser(cx, true),
            MORE_STOP => self.switch_browser(cx, false),
            MORE_DETACH => self.post_move(ACT_DETACH),
            MORE_DOCK => self.post_move(ACT_DOCK),
            _ => {}
        }
    }

    fn hide_controls(&self) {
        if let (Some(view), Some(address)) = (self.view, self.address) {
            // SAFETY: hides our own child windows.
            unsafe {
                let _ = ShowWindow(view, SW_HIDE);
                let _ = ShowWindow(address, SW_HIDE);
            }
        }
    }
}

impl Screen for BrowserScreen {
    fn destroy(&mut self, cx: &Cx) {
        self.stop_feed(cx);
        self.poller.stop();
        self.req_state = None;
        self.req_toggle = None;
        self.req_input = None;
        self.req_screenshot = None;
        for hwnd in [self.view.take(), self.address.take()].into_iter().flatten() {
            // SAFETY: our own child windows; each frees its own data on WM_NCDESTROY.
            let _ = unsafe { DestroyWindow(hwnd) };
        }
    }

    fn layout(&mut self, cx: &Cx, doc: &mut Doc) {
        self.layout_chrome(cx, doc);
    }

    /// No pane header: the top bar is the screen's own, as compact as a browser's.
    fn header(&mut self, _cx: &Cx, _info: &mut HeaderInfo) {}

    fn action(&mut self, cx: &Cx, action: i32, arg: isize, pt: POINT) {
        match action {
            ACT_START => self.switch_browser(cx, true),
            ACT_STOP => self.switch_browser(cx, false),
            ACT_BACK => self.send_input(cx, Some(simple_input("back"))),
            ACT_FORWARD => self.send_input(cx, Some(simple_input("forward"))),
            ACT_RELOAD => self.send_input(cx, Some(simple_input("reload"))),
            ACT_NEW_TAB => {
                self.send_input(cx, Some(simple_input("newTab")));
                chrome::focus(self.address);
            }
            ACT_CLOSE_TAB => self.close_active_tab(cx),
            ACT_TAB => {
                if let Ok(i) = usize::try_from(arg)
                    && let Some(tab) = self.state.tabs.get(i)
                    && self.state.active.as_deref() != Some(tab.id.as_str())
                {
                    self.send_tab(cx, "tab", i);
                }
            }
            ACT_MORE => self.more_menu(cx, pt),
            ACT_PREVIEW_FEEDBACK => {
                if let (Some(url), Some(pane)) = (self.feedback_url(), cx.pane()) {
                    pane.push(super::preview_feedback::new(&self.session_id, url));
                }
            }
            ACT_EXPAND => app::set_browser_expanded(!app::browser_expanded()),
            ACT_DETACH | ACT_DOCK | ACT_CLOSE_PANE => self.post_move(action),
            _ => {}
        }
    }

    /// A right click on a tab shows or closes it, as a browser's tab menu would.
    fn context(&mut self, cx: &Cx, action: i32, arg: isize, pt: POINT) {
        let Ok(i) = usize::try_from(arg) else { return };
        if action != ACT_TAB || i >= self.state.tabs.len() || !can_drive() {
            return;
        }
        let items = [(1, "Show this tab".to_string(), MF_STRING), (2, "Close this tab".to_string(), MF_STRING)];
        let chosen = popup(cx.hwnd(), &items, TRACK_POPUP_MENU_FLAGS(0), pt);
        if i >= self.state.tabs.len() || chosen < 1 {
            return;
        }
        self.send_tab(cx, if chosen == 1 { "tab" } else { "closeTab" }, i);
    }

    fn timer(&mut self, cx: &Cx, id: usize) {
        if id == TIMER_RECONNECT {
            if let Some(hwnd) = cx.hwnd() {
                // SAFETY: the reconnect timer on our own pane's window.
                let _ = unsafe { KillTimer(Some(hwnd), TIMER_RECONNECT) };
            }
            self.start_feed();
            return;
        }
        if self.poller.fired(id) {
            if !store::is_pending(&self.req_state) {
                self.read_state(cx);
            } else {
                self.poller.finished(false, -1.0);
            }
        }
    }

    fn place(&mut self, cx: &Cx, content: &RECT, scroll_y: i32) {
        self.place_controls(cx, content, scroll_y);
    }

    fn visible(&mut self, cx: &Cx, shown: bool) {
        self.shown = shown;
        if shown {
            self.ensure_controls(cx);
            self.read_state(cx);
            self.start_feed();
        } else {
            // Frames are only sent while somebody watches: hidden, the stream stops.
            self.stop_feed(cx);
            self.poller.stop();
            self.req_state = None;
            self.req_screenshot = None;
            self.hide_controls();
        }
    }

    fn refresh(&mut self, cx: &Cx) {
        if self.state.running {
            self.send_input(cx, Some(simple_input("reload")));
        }
        self.read_state(cx);
    }

    fn connection_changed(&mut self, cx: &Cx, offline: bool) {
        if offline {
            self.stop_feed(cx);
            if let Some(pane) = cx.pane() {
                self.poller.start(&pane, TIMER_POLL, 5000);
            }
        } else {
            self.read_state(cx);
        }
    }

    fn key(&mut self, _cx: &Cx, vk: u32, ctrl: bool, _shift: bool) -> bool {
        if ctrl
            && vk == u32::from(b'L')
            && let Some(address) = self.address
            // SAFETY: a plain query of our own child window.
            && unsafe { IsWindowVisible(address) }.as_bool()
        {
            chrome::focus(Some(address));
            chrome::select_all(address);
            return true;
        }
        false
    }
}
