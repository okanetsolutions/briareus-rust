//! Port of app/screen_browser_chrome.c: the browser's own bar (tabs, pop out, ⋯, expand, close), the address bar, the
//! input queue that goes to `POST …/browser/input`, and where the view and the address field are placed.

use super::internal::*;
use crate::app;
use crate::doc::{ButtonStyle, Doc, Item, Paint};
use crate::screens::{Cx, WeakScreen};
use crate::store::{self, Request};
use crate::theme::{
    DT_LEFT, DT_SINGLELINE, DT_END_ELLIPSIS, DT_VCENTER, FontId, blend, edit_line_height, px, theme,
};
use crate::canvas::text_width;
use briareus_core::browser::{browser_address, browser_page_point};
use briareus_core::json::Json;
use briareus_core::strutil::{utf8_to_wide, wide_to_utf8};
use windows::Win32::Foundation::{HGLOBAL, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::IntersectRect;
use windows::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard};
use windows::Win32::System::Memory::{GlobalLock, GlobalUnlock};
use windows::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, GetFocus, SetFocus, VK_ESCAPE, VK_RETURN};
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    GA_ROOT, GetAncestor, GetClientRect, GetWindowTextLengthW, GetWindowTextW, MoveWindow, SW_HIDE, SW_SHOWNA,
    SWP_NOACTIVATE, SWP_NOCOPYBITS, SWP_NOZORDER, SendMessageW, SetWindowPos, SetWindowTextW, ShowWindow, WM_CHAR,
    WM_KEYDOWN, WM_KILLFOCUS, WM_LBUTTONDOWN, WM_NCDESTROY,
};
use windows::core::PCWSTR;

const EM_SETSEL: u32 = 0x00B1;
const CF_UNICODETEXT: u32 = 13;

/// Selects the whole text of an Edit (C `SendMessageW(edit, EM_SETSEL, 0, -1)`).
pub(crate) fn select_all(edit: HWND) {
    // SAFETY: a message to our own Edit.
    unsafe {
        SendMessageW(edit, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
    }
}

pub(crate) fn focus(hwnd: Option<HWND>) {
    if let Some(hwnd) = hwnd {
        // SAFETY: focuses our own child window.
        let _ = unsafe { SetFocus(Some(hwnd)) };
    }
}

fn window_text(hwnd: HWND) -> String {
    // SAFETY: the buffer is as long as the text plus its terminator.
    unsafe {
        let n = GetWindowTextLengthW(hwnd).max(0) as usize;
        let mut buf = vec![0u16; n + 1];
        let got = GetWindowTextW(hwnd, &mut buf).max(0) as usize;
        wide_to_utf8(&buf[..got.min(n)])
    }
}

/// Whether the session's conversation is the page in the detail, which the browser can dock beside.
pub(crate) fn conversation_shown(session_id: &str) -> bool {
    app::detail_pane()
        .and_then(|p| p.root())
        .is_some_and(|root| root.id().and_then(|id| id.strip_prefix("conversation:")) == Some(session_id))
}

impl BrowserScreen {
    pub(crate) fn can_dock(&self) -> bool {
        app::browser_dockable() && conversation_shown(&self.session_id)
    }

    fn input_done(&mut self, cx: &Cx, req: Request) {
        self.req_input = None;
        if !req.ok {
            // A 401 already invalidated the credentials in the store.
            // 409: it stopped under us; what was waiting is for a page that is gone.
            if req.error.as_ref().is_some_and(|e| e.status == 409) {
                self.inputs = Default::default();
                self.went_down(cx);
                self.read_state(cx);
            }
            store::request_error_into(&mut self.error, &req);
            self.changed(cx);
        } else if self.error.is_some() {
            self.error = None;
            self.changed(cx);
        }
        self.pump(cx);
    }

    fn pump(&mut self, cx: &Cx) {
        if store::is_pending(&self.req_input) || !self.state.running {
            return;
        }
        let Some(mut input) = self.inputs.pop() else { return };
        input.set_str("sessionId", Some(&self.session_id));
        self.req_input = Some(store::call("browser_input", input, 0, cx.deliver(BrowserScreen::input_done)));
    }

    /// C `screen_browser_send_input`: queues an input (none when `None`) and sends the next one when none is on its way.
    pub(crate) fn send_input(&mut self, cx: &Cx, input: Option<Json>) {
        let Some(input) = input else { return };
        if !can_drive() || !self.state.running {
            return;
        }
        self.inputs.push(input);
        self.pump(cx);
    }

    /// A pointer input at a view point, or `None` off the picture.
    pub(crate) fn pointer_input(&self, kind: &str, x: i32, y: i32) -> Option<Json> {
        let (page_x, page_y) = {
            let p = self.picture.borrow();
            browser_page_point(&p.drawn, p.fw, p.fh, x, y)?
        };
        let mut j = simple_input(kind);
        j.set_num("x", page_x.floor());
        j.set_num("y", page_y.floor());
        add_modifiers(&mut j, true);
        Some(j)
    }

    /// A tab input (`tab`, `closeTab`) for the tab at `index`.
    pub(crate) fn tab_input(&self, kind: &str, index: usize) -> Option<Json> {
        let tab = self.state.tabs.get(index)?;
        let mut j = simple_input(kind);
        j.set_str("tab", Some(&tab.id));
        Some(j)
    }

    fn navigate(&mut self, cx: &Cx) {
        let Some(address) = self.address else { return };
        let typed = window_text(address);
        let Some(url) = browser_address(&typed) else {
            self.error = Some("Enter a web address: http, https or about:blank.".to_string());
            self.changed(cx);
            return;
        };
        let mut j = simple_input("navigate");
        j.set_str("url", Some(&url));
        self.send_input(cx, Some(j));
        focus(self.view);
    }

    pub(crate) fn paste(&mut self, cx: &Cx) {
        let Some(view) = self.view else { return };
        // SAFETY: the clipboard is opened for our own window and closed before returning; the locked memory is read as
        // a NUL-terminated UTF-16 string, as CF_UNICODETEXT holds, and unlocked before the clipboard closes.
        let text = unsafe {
            if OpenClipboard(Some(view)).is_err() {
                return;
            }
            let mut text = None;
            if let Ok(h) = GetClipboardData(CF_UNICODETEXT)
                && !h.is_invalid()
            {
                let global = HGLOBAL(h.0);
                let p = GlobalLock(global) as *const u16;
                if !p.is_null() {
                    let mut n = 0;
                    while *p.add(n) != 0 {
                        n += 1;
                    }
                    text = Some(wide_to_utf8(std::slice::from_raw_parts(p, n)));
                    let _ = GlobalUnlock(global);
                }
            }
            let _ = CloseClipboard();
            text
        };
        if let Some(text) = text.filter(|t| !t.is_empty()) {
            let mut j = simple_input("type");
            j.set_str("text", Some(&text.replace("\r\n", "\n")));
            self.send_input(cx, Some(j));
        }
    }

    /// A window of its own is titled after the page in view, as a browser's is.
    fn title_window(&mut self, cx: &Cx) {
        if !self.detached {
            return;
        }
        let Some(pane) = cx.pane() else { return };
        let tab = if self.state.running { self.state.active_tab() } else { None };
        let title = format!(
            "{} \u{b7} {}",
            tab.map_or("Browser", tab_label),
            if self.title.is_empty() { "Conversation" } else { &self.title }
        );
        if self.window_title.as_deref() != Some(&title) {
            let w = utf8_to_wide(&title);
            // SAFETY: `w` is NUL-terminated and outlives the call; the root of our own pane's window.
            unsafe {
                let _ = SetWindowTextW(GetAncestor(pane.hwnd(), GA_ROOT), PCWSTR(w.as_ptr()));
            }
            self.window_title = Some(title);
        }
    }

    /// C `screen_browser_browser_layout`.
    pub(crate) fn layout_chrome(&mut self, cx: &Cx, doc: &mut Doc) {
        let t = theme();
        let w = doc.width;
        self.view_rc = RECT::default();
        self.address_rc = RECT::default();
        self.title_window(cx);
        // The top bar: the tabs and ＋ on the left; pop out (or dock), ⋯, expand and close on the right.
        let (bar, ib, top) = (px(36), px(28), doc.y + px(4));
        let (iy, gap) = (top + (bar - ib) / 2, px(2));
        let mut x = w - ib;
        icon(doc, x, iy, ib, '\u{E711}', if self.detached { "Close the window" } else { "Close the browser" }, ACT_CLOSE_PANE, true);
        if !self.detached {
            let expanded = app::browser_expanded();
            x -= ib + gap;
            let (glyph, tip) =
                if expanded { ('\u{E73F}', "Show the conversation again") } else { ('\u{E740}', "Expand over the conversation") };
            icon(doc, x, iy, ib, glyph, tip, ACT_EXPAND, true);
        }
        x -= ib + gap;
        icon(doc, x, iy, ib, '\u{E712}', "More", ACT_MORE, true);
        x -= ib + gap;
        if self.detached {
            let dock = self.can_dock();
            let tip = if dock { "Dock beside the conversation" } else { "Dock beside the conversation (open the conversation first)" };
            icon(doc, x, iy, ib, '\u{E90D}', tip, ACT_DOCK, dock);
        } else {
            icon(doc, x, iy, ib, '\u{E8A7}', "Open in a separate window", ACT_DETACH, true);
        }
        let right = x - px(8);
        if self.state.running && !self.state.tabs.is_empty() {
            let drive = can_drive();
            let count = self.state.tabs.len() as i32;
            let plus = if drive { ib + px(4) } else { 0 };
            let avail = right - plus;
            let share = ((avail - count * gap) / count).min(px(200)).max(px(72));
            let mut tx = 0;
            for (i, tab) in self.state.tabs.iter().enumerate() {
                let label = tab_label(tab);
                let active = self.state.active.as_deref() == Some(tab.id.as_str());
                let font = if active { FontId::FootnoteSemibold } else { FontId::Footnote };
                let tw = (text_width(label, font) + px(22)).min(share);
                // Tabs past the room left stay reachable from ⋯.
                if tx + tw > avail {
                    break;
                }
                doc.y = top + px(4);
                let owned = label.to_string();
                let it = doc.custom(tx, tw, bar - px(8), paint_tab(owned, active), ACT_TAB, i as isize);
                if let Some(it) = doc.item_mut(it) {
                    it.hover_fill = false;
                    if label.len() > 24 {
                        it.tip = Some(label.to_string());
                    }
                }
                tx += tw + gap;
            }
            if drive {
                icon(doc, tx + px(2), iy, ib, '\u{E710}', "New tab", ACT_NEW_TAB, true);
            }
        } else {
            let rc = RECT { left: 0, top, right, bottom: top + bar };
            doc.text_at(&rc, "Browser", FontId::FootnoteSemibold, t.ink, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
        }
        doc.y = top + bar + px(4);
        let notice = self.error.clone().or_else(|| self.state_error.clone()).or_else(|| self.screenshot_error.clone());
        if !self.state_read || !self.state.running {
            doc.space(px(8));
            if let Some(notice) = &notice {
                doc.notice(0, w, notice);
                doc.space(px(10));
            }
            if !self.state_read {
                doc.loading(0, w, Some("Reading the browser\u{2026}"));
                return;
            }
            let title = if self.starting {
                "Starting the browser\u{2026}"
            } else if self.state.on {
                "The browser is switched on but not running"
            } else {
                "The shared browser is off"
            };
            let detail = if self.closed_session {
                "This conversation is closed. Reopen it, then start the browser."
            } else if self.state.on {
                "It starts with the agent\u{2019}s next turn, or start it now. Its cookies and logins are still there."
            } else {
                "Switch on a Chromium of this session\u{2019}s own: the agent drives it with its browser tools, and you watch and use it here at the same time, on the same tabs. You can log in for the agent or take over a step and hand back with a message."
            };
            doc.empty_state(0, w, '\u{E774}', title, Some(detail));
            if store::can_manage() && store::supports("browser_on") {
                doc.space(px(8));
                let label = if self.starting { "Starting\u{2026}" } else { "\u{25B6} Start the browser" };
                doc.button(0, 0, label, ButtonStyle::Prominent, ACT_START, 0, !self.starting && !self.stopping);
            }
            return;
        }
        // The address bar: back, forward and reload, then the tab in view's address, and where to go on Enter.
        let drive = can_drive();
        let (nh, ny) = (px(32), doc.y);
        let by = ny + (nh - ib) / 2;
        icon(doc, 0, by, ib, '\u{E72B}', "Back", ACT_BACK, drive);
        icon(doc, ib + gap, by, ib, '\u{E72A}', "Forward", ACT_FORWARD, drive);
        icon(doc, 2 * (ib + gap), by, ib, '\u{E72C}', "Reload", ACT_RELOAD, drive);
        let fx = 3 * (ib + gap) + px(6);
        let field = RECT { left: fx, top: ny, right: w, bottom: ny + nh };
        doc.add(
            &field,
            Paint::Custom(Box::new(|_doc, _item, cv, rc| {
                let t = theme();
                cv.fill_round_rect(rc, px(8), t.field, t.line);
            })),
        );
        let lock = RECT { left: fx + px(10), top: ny, right: fx + px(26), bottom: ny + nh };
        let secure = self.state.active_tab().is_some_and(|tab| tab.url.starts_with("https://"));
        let glyph = if secure { '\u{E72E}' } else { '\u{E774}' };
        let li = doc.add(&lock, Paint::Custom(Box::new(move |_doc, _item, cv, rc| cv.draw_glyph(glyph, rc, FontId::IconSmall, theme().muted))));
        if let Some(it) = doc.item_mut(li) {
            it.arg = glyph as isize;
        }
        let eh = edit_line_height(FontId::Body);
        self.address_rc =
            RECT { left: fx + px(34), top: ny + (nh - eh) / 2, right: w - px(10), bottom: ny + (nh - eh) / 2 + eh };
        doc.y = ny + nh + px(8);
        if let Some(notice) = &notice {
            doc.notice(0, w, notice);
            doc.space(px(6));
        }
        if !drive {
            doc.text(
                0,
                w,
                "Watching only: this token cannot act in the browser.",
                FontId::Caption,
                t.muted,
                DT_SINGLELINE | DT_END_ELLIPSIS,
            );
            doc.space(px(6));
        }
        if self.feedback_url().is_some() {
            doc.button(0, 0, "Preview feedback", ButtonStyle::Bordered, ACT_PREVIEW_FEEDBACK, 0, true);
            doc.space(px(6));
        }
        {
            let picture = self.picture.borrow();
            if picture.pixels.is_some() && picture.fw == 0 {
                doc.text(0, w, "Browser screenshot", FontId::Caption, t.muted, DT_SINGLELINE);
                doc.space(px(6));
            }
        }
        // The picture fills what is left of the pane.
        let view = cx.pane().map(|p| p.content_rect()).unwrap_or_default();
        let area = doc.y;
        let vh = ((view.bottom - view.top) - area - px(10)).max(px(200));
        self.view_rc = RECT { left: 0, top: area, right: w, bottom: area + vh };
        doc.y = area + vh;
    }

    /// C `screen_browser_browser_place`.
    pub(crate) fn place_controls(&mut self, cx: &Cx, content: &RECT, scroll_y: i32) {
        let (Some(view), Some(address)) = (self.view, self.address) else { return };
        let Some(pane) = cx.pane() else { return };
        let empty = self.view_rc.right <= self.view_rc.left || self.view_rc.bottom <= self.view_rc.top;
        let on = self.shown && self.state.running && !empty;
        // SAFETY: queries and moves of our own child windows.
        unsafe {
            if on {
                let mut rc = RECT::default();
                let _ = GetClientRect(pane.hwnd(), &mut rc);
                let m = (rc.right - rc.left - pane.content_width()) / 2;
                let shift = |r: &RECT| RECT {
                    left: content.left + m + r.left,
                    top: content.top + r.top - scroll_y,
                    right: content.left + m + r.right,
                    bottom: content.top + r.bottom - scroll_y,
                };
                let (v, a) = (shift(&self.view_rc), shift(&self.address_rc));
                let mut visible = RECT::default();
                if IntersectRect(&mut visible, &v, content).as_bool() {
                    let _ = SetWindowPos(
                        view,
                        None,
                        visible.left,
                        visible.top,
                        visible.right - visible.left,
                        visible.bottom - visible.top,
                        SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOCOPYBITS,
                    );
                }
                let _ = MoveWindow(address, a.left, a.top, a.right - a.left, a.bottom - a.top, true);
            }
            let _ = ShowWindow(view, if on { SW_SHOWNA } else { SW_HIDE });
            let _ = ShowWindow(address, if on { SW_SHOWNA } else { SW_HIDE });
            let _ = EnableWindow(address, can_drive());
        }
    }

    /// C `screen_browser_set_address`: the field shows the tab in view's address, unless it is being typed into.
    pub(crate) fn set_address(&self) {
        let Some(address) = self.address else { return };
        // SAFETY: a plain query.
        if unsafe { GetFocus() } == address {
            return;
        }
        let url = self.state.active_tab().map(|t| t.url.as_str()).filter(|u| *u != "about:blank").unwrap_or("");
        let w = utf8_to_wide(url);
        // SAFETY: `w` is NUL-terminated and outlives the call.
        unsafe {
            let _ = SetWindowTextW(address, PCWSTR(w.as_ptr()));
        }
    }
}

/// The address field's subclass: Enter goes there, Escape gives the page the keys back, a click takes the whole
/// address. Its reference data is a leaked `Box<WeakScreen>`, taken back when the field is destroyed.
pub(crate) unsafe extern "system" fn address_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM, id: usize, data: usize) -> LRESULT {
    // SAFETY: `data` is the `Box<WeakScreen>` `ensure_controls` gave this subclass; it lives until WM_NCDESTROY.
    unsafe {
        let screen = || (*(data as *const WeakScreen)).upgrade();
        let with = |f: fn(&mut BrowserScreen, &Cx)| {
            if let Some(s) = screen() {
                s.call(move |s, cx| {
                    if let Some(b) = s.as_any_mut().downcast_mut::<BrowserScreen>() {
                        f(b, cx);
                    }
                });
            }
        };
        if msg == WM_KEYDOWN && wp.0 == VK_RETURN.0 as usize {
            with(|s, cx| s.navigate(cx));
            return LRESULT(0);
        }
        if msg == WM_KEYDOWN && wp.0 == VK_ESCAPE.0 as usize {
            with(|s, _| {
                focus(s.view);
                s.set_address();
            });
            return LRESULT(0);
        }
        if msg == WM_CHAR && (wp.0 == VK_RETURN.0 as usize || wp.0 == VK_ESCAPE.0 as usize) {
            return LRESULT(0);
        }
        // A click into the field takes the whole address, as a browser's does, so typing replaces it.
        if msg == WM_LBUTTONDOWN && GetFocus() != hwnd {
            let _ = SetFocus(Some(hwnd));
            select_all(hwnd);
            return LRESULT(0);
        }
        if msg == WM_KILLFOCUS {
            let r = DefSubclassProc(hwnd, msg, wp, lp);
            with(|s, _| s.set_address());
            return r;
        }
        if msg == WM_NCDESTROY {
            let _ = RemoveWindowSubclass(hwnd, Some(address_proc), id);
            drop(Box::from_raw(data as *mut WeakScreen));
        }
        DefSubclassProc(hwnd, msg, wp, lp)
    }
}

// MARK: - The chrome

/// A toolbar glyph, as Claude's browser pane has them: no frame, tinted under the mouse, greyed while it cannot act.
#[allow(clippy::too_many_arguments)]
fn icon(doc: &mut Doc, x: i32, y: i32, size: i32, glyph: char, tip: &str, action: i32, enabled: bool) {
    let keep = doc.y;
    doc.y = y;
    let paint = Box::new(move |doc: &Doc, it: &Item, cv: &mut crate::canvas::Canvas, rc: &RECT| {
        let t = theme();
        let hovered = enabled && doc.item_hovered(it);
        if hovered {
            cv.fill_round_rect(rc, px(6), t.raise, t.raise);
        }
        let color = if !enabled {
            t.line_strong
        } else if hovered {
            t.ink
        } else {
            t.muted
        };
        cv.draw_glyph(glyph, rc, FontId::IconSmall, color);
    });
    let i = doc.custom(x, size, size, paint, if enabled { action } else { 0 }, 0);
    if let Some(it) = doc.item_mut(i) {
        it.hover_fill = false;
        it.tip = Some(tip.to_string());
    }
    doc.y = keep;
}

/// A tab in the strip: its title alone, the one in view in the ink and the others muted until hovered.
fn paint_tab(label: String, active: bool) -> crate::doc::ItemPaint {
    Box::new(move |doc, it, cv, rc| {
        let t = theme();
        let hovered = doc.item_hovered(it);
        if active || hovered {
            cv.fill_round_rect(rc, px(6), if active { t.raise } else { blend(t.raise, t.sidebar, 0.6) }, t.raise);
        }
        let mut r = RECT { left: rc.left + px(10), top: rc.top, right: rc.right - px(10), bottom: rc.bottom };
        cv.draw_text(
            &label,
            &mut r,
            if active { FontId::FootnoteSemibold } else { FontId::Footnote },
            if active || hovered { t.ink } else { t.muted },
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
        );
    })
}
