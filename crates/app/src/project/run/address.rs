//! Port of app/project_run_address.c: the browser's toolbar and address bar (shared with the pull request's Run tab),
//! and the Run tab's layout, header and placement.

use super::internal::*;
use crate::doc::{ButtonStyle, Doc, Paint};
use crate::project::relayout;
use crate::screens::{Cx, HEADER_BUTTONS, HeaderButton, HeaderInfo};
use crate::store::{self, Request, is_pending};
use crate::theme::{
    DT_END_ELLIPSIS, DT_NOPREFIX, DT_SINGLELINE, DT_WORDBREAK, FontId, edit_line_height, font, px, theme, theme_apply_control,
};
use crate::webview::{WeakWebView, WebView, WebViewAccess};
use briareus_core::browser::browser_address;
use briareus_core::json::Json;
use briareus_core::strutil::{utf8_to_wide, wide_to_utf8};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{CreateRectRgn, HRGN, SetWindowRgn};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetFocus, GetKeyState, SetFocus, VK_CONTROL, VK_ESCAPE, VK_MENU, VK_RETURN};
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, GetClientRect, GetParent, GetWindowTextLengthW, GetWindowTextW, MoveWindow, SW_HIDE, SW_SHOWNA,
    SendMessageW, SetWindowTextW, ShowWindow, WINDOW_EX_STYLE, WINDOW_STYLE, WM_CHAR, WM_KEYDOWN, WM_KILLFOCUS, WM_LBUTTONDOWN,
    WM_NCDESTROY, WM_SETFOCUS, WM_SETFONT, WS_CHILD, WS_TABSTOP,
};
use windows::core::{PCWSTR, w};

const EM_SETSEL: u32 = 0x00B1;
const EM_SETREADONLY: u32 = 0x00CF;
const EM_SETCUEBANNER: u32 = 0x1501;
const EM_SHOWBALLOONTIP: u32 = 0x1503;
const ES_AUTOHSCROLL: u32 = 0x0080;
const TTI_ERROR: i32 = 3;

/// C `EDITBALLOONTIP`.
#[repr(C)]
struct EditBalloonTip {
    size: u32,
    title: PCWSTR,
    text: PCWSTR,
    icon: i32,
}

// MARK: - The address bar

/// What the address bar's edit and its subclass share.
#[derive(Default)]
struct AddressShared {
    edit: Cell<Option<HWND>>,
    /// The address shown when the edit is not being typed in.
    url: RefCell<Option<String>>,
    /// The browser the bar drives, as of the last placement.
    web: RefCell<WeakWebView>,
    clipped: Cell<bool>,
    move_button: Cell<Option<HWND>>,
    move_candidate: RefCell<Option<String>>,
    moved_draft: RefCell<Option<String>>,
    displayed: RefCell<String>,
}

/// The address bar over a Run tab's browser: a native EDIT, read-only until the page is up (C `RunAddress`). `rc` is
/// where [`run_browser_bar`] laid it out, in content coordinates. Dropping it destroys the edit.
#[derive(Default)]
pub struct RunAddress {
    pub rc: RECT,
    shared: Rc<AddressShared>,
}

impl RunAddress {
    pub(crate) fn set_move_button(&self, button: Option<HWND>) {
        if self.shared.move_button.replace(button) != button {
            self.shared.move_candidate.borrow_mut().take();
        }
    }

    pub(crate) fn capture_move_draft(&self) {
        let a = &self.shared;
        let draft = a.move_candidate.borrow_mut().take().or_else(|| {
            let edit = a.edit.get().filter(|&edit| focused(edit))?;
            changed_text(a, edit)
        });
        if let Some(draft) = draft {
            *a.moved_draft.borrow_mut() = Some(draft);
        }
    }

    pub(crate) fn cancel_move_candidate(&self, button: HWND) {
        if self.shared.move_button.get() == Some(button) {
            self.shared.move_candidate.borrow_mut().take();
        }
    }

    /// The native edit, once the bar was first shown.
    pub fn edit(&self) -> Option<HWND> {
        self.shared.edit.get()
    }
}

impl Drop for RunAddress {
    fn drop(&mut self) {
        run_address_free(self);
    }
}

fn focused(hwnd: HWND) -> bool {
    // SAFETY: a plain focus query.
    unsafe { GetFocus() == hwnd }
}

fn key_down(vk: i32) -> bool {
    // SAFETY: a plain keyboard state query.
    unsafe { GetKeyState(vk) < 0 }
}

/// Puts the address in the edit, unless it is being typed in.
fn address_sync(a: &AddressShared) {
    let Some(edit) = a.edit.get() else { return };
    let address = a.url.borrow().clone().unwrap_or_default();
    let text = utf8_to_wide(&address);
    *a.displayed.borrow_mut() = address;
    // SAFETY: our own child edit, with a NUL-terminated string.
    let _ = unsafe { SetWindowTextW(edit, PCWSTR(text.as_ptr())) };
}

fn edit_text(hwnd: HWND) -> String {
    // SAFETY: the buffer is as long as the text plus its terminator.
    unsafe {
        let n = GetWindowTextLengthW(hwnd).max(0) as usize;
        let mut buf = vec![0u16; n + 1];
        let got = GetWindowTextW(hwnd, &mut buf).max(0) as usize;
        wide_to_utf8(&buf[..got.min(n)])
    }
}

fn changed_text(a: &AddressShared, edit: HWND) -> Option<String> {
    let text = edit_text(edit);
    (text != *a.displayed.borrow()).then_some(text)
}

/// Enter opens the typed address in the browser, Escape puts the page's back, Ctrl+A and Ctrl+L select it all, and a
/// click into the bar selects it all as a browser's does.
unsafe extern "system" fn run_address_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM, id: usize, data: usize) -> LRESULT {
    // SAFETY: `data` is the `Box<Rc<AddressShared>>` `run_address_place` gave this subclass; it lives until WM_NCDESTROY.
    unsafe {
        let a: &AddressShared = &*(data as *const Rc<AddressShared>);
        if msg == WM_KEYDOWN && wp.0 == VK_RETURN.0 as usize {
            // Read-only until the browser is up: the address can be copied, not opened.
            let web = a.web.borrow().clone();
            if !web.ready() {
                return LRESULT(0);
            }
            let url = browser_address(&edit_text(hwnd));
            if let Some(url) = url.filter(|u| web.navigate(u)) {
                *a.url.borrow_mut() = Some(url);
                let _ = SetFocus(GetParent(hwnd).ok());
                address_sync(a);
            } else {
                let tip = EditBalloonTip {
                    size: std::mem::size_of::<EditBalloonTip>() as u32,
                    title: w!("Cannot open this address"),
                    text: w!("Enter a web address: http, https or about:blank."),
                    icon: TTI_ERROR,
                };
                SendMessageW(hwnd, EM_SHOWBALLOONTIP, Some(WPARAM(0)), Some(LPARAM(&tip as *const EditBalloonTip as isize)));
            }
            return LRESULT(0);
        }
        if msg == WM_KEYDOWN && wp.0 == VK_ESCAPE.0 as usize {
            let _ = SetFocus(GetParent(hwnd).ok());
            address_sync(a);
            return LRESULT(0);
        }
        if msg == WM_KEYDOWN && key_down(VK_CONTROL.0 as i32) && !key_down(VK_MENU.0 as i32) && (wp.0 == 'A' as usize || wp.0 == 'L' as usize) {
            SendMessageW(hwnd, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
            return LRESULT(0);
        }
        if msg == WM_CHAR && matches!(wp.0, 0x0D | 0x1B | 1 | 12) {
            return LRESULT(0);
        }
        if msg == WM_LBUTTONDOWN && !focused(hwnd) {
            let _ = SetFocus(Some(hwnd));
            SendMessageW(hwnd, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
            return LRESULT(0);
        }
        if msg == WM_KILLFOCUS {
            let next = HWND(wp.0 as *mut _);
            let draft = if a.move_button.get() == Some(next) { changed_text(a, hwnd) } else { None };
            *a.move_candidate.borrow_mut() = draft;
            let result = DefSubclassProc(hwnd, msg, wp, lp);
            address_sync(a);
            return result;
        }
        if msg == WM_SETFOCUS {
            a.move_candidate.borrow_mut().take();
            let draft = a.moved_draft.borrow_mut().take();
            let result = DefSubclassProc(hwnd, msg, wp, lp);
            if let Some(draft) = draft {
                let wide = utf8_to_wide(&draft);
                let _ = SetWindowTextW(hwnd, PCWSTR(wide.as_ptr()));
            }
            return result;
        }
        if msg == WM_NCDESTROY {
            let _ = RemoveWindowSubclass(hwnd, Some(run_address_proc), id);
            a.edit.set(None);
            let r = DefSubclassProc(hwnd, msg, wp, lp);
            drop(Box::from_raw(data as *mut Rc<AddressShared>));
            return r;
        }
        DefSubclassProc(hwnd, msg, wp, lp)
    }
}

/// C `IntersectRect`: the overlap, `None` when empty.
fn intersect(a: &RECT, b: &RECT) -> Option<RECT> {
    let r = RECT { left: a.left.max(b.left), top: a.top.max(b.top), right: a.right.min(b.right), bottom: a.bottom.min(b.bottom) };
    (r.left < r.right && r.top < r.bottom).then_some(r)
}

fn is_empty(r: &RECT) -> bool {
    r.left >= r.right || r.top >= r.bottom
}

/// The horizontal margin the pane centres its content in.
fn content_margin(cx: &Cx) -> i32 {
    let Some(pane) = cx.pane() else { return 0 };
    let mut rc = RECT::default();
    // SAFETY: the pane's own window.
    let _ = unsafe { GetClientRect(pane.hwnd(), &mut rc) };
    (rc.right - rc.left - pane.content_width()) / 2
}

/// Moves the address bar's edit over where [`run_browser_bar`] laid it out, made the first time it shows, with the
/// page's address unless it is being typed in (C `run_address_place`). `web` is the browser it drives.
pub fn run_address_place(a: &mut RunAddress, cx: &Cx, web: Option<&WebView>, url: Option<&str>, content: Option<&RECT>, scroll_y: i32, shown: bool) {
    *a.shared.web.borrow_mut() = web.map(WebView::downgrade).unwrap_or_default();
    let pane = cx.pane();
    let mut on = shown && content.is_some() && !is_empty(&a.rc);
    if on
        && a.shared.edit.get().is_none()
        && let Some(pane) = &pane
    {
        // SAFETY: a child edit of the pane, destroyed by `run_address_free`; its subclass frees its data on WM_NCDESTROY.
        unsafe {
            let module = GetModuleHandleW(None).ok().map(Into::into);
            let style = WS_CHILD | WS_TABSTOP | WINDOW_STYLE(ES_AUTOHSCROLL);
            if let Ok(edit) = CreateWindowExW(WINDOW_EX_STYLE(0), w!("EDIT"), w!(""), style, 0, 0, 10, 10, Some(pane.hwnd()), None, module, None) {
                let data = Box::into_raw(Box::new(a.shared.clone())) as usize;
                if !SetWindowSubclass(edit, Some(run_address_proc), 1, data).as_bool() {
                    drop(Box::from_raw(data as *mut Rc<AddressShared>));
                }
                SendMessageW(edit, EM_SETCUEBANNER, Some(WPARAM(1)), Some(LPARAM(w!("Enter a web address").as_ptr() as isize)));
                theme_apply_control(edit);
                a.shared.edit.set(Some(edit));
            }
        }
    }
    let Some(edit) = a.shared.edit.get() else { return };
    let url = web.and_then(WebView::url).or(url);
    *a.shared.url.borrow_mut() = url.map(str::to_string);
    if !focused(edit) {
        address_sync(&a.shared);
    }
    if on && let Some(pane) = &pane {
        // SAFETY: the address edit is owned by this Run view.
        unsafe {
            if GetParent(edit).ok() != Some(pane.hwnd()) {
                let _ = windows::Win32::UI::WindowsAndMessaging::SetParent(edit, Some(pane.hwnd()));
            }
        }
    }
    match (on, content, &pane) {
        (true, Some(content), Some(_)) => {
            let m = content_margin(cx);
            let r = RECT {
                left: a.rc.left + content.left + m,
                top: a.rc.top + content.top - scroll_y,
                right: a.rc.right + content.left + m,
                bottom: a.rc.bottom + content.top - scroll_y,
            };
            // Keep the native edit out of the header when the bar scrolls above the content: clipped, not hidden, so a
            // partly scrolled bar keeps the address being typed.
            let visible = intersect(&r, content).filter(|_| r.right > r.left);
            on = visible.is_some();
            if let Some(visible) = visible {
                let clipped = visible != r;
                // SAFETY: our own child edit; the region, once set, belongs to the window.
                unsafe {
                    SendMessageW(edit, WM_SETFONT, Some(WPARAM(font(FontId::Body).0 as usize)), Some(LPARAM(0)));
                    let _ = MoveWindow(edit, r.left, r.top, r.right - r.left, r.bottom - r.top, true);
                    if clipped {
                        let rgn = CreateRectRgn(visible.left - r.left, visible.top - r.top, visible.right - r.left, visible.bottom - r.top);
                        SetWindowRgn(edit, Some(rgn), true);
                    } else if a.shared.clipped.get() {
                        SetWindowRgn(edit, None::<HRGN>, true);
                    }
                }
                a.shared.clipped.set(clipped);
            }
        }
        _ => on = false,
    }
    // SAFETY: our own child edit.
    unsafe {
        if !on && focused(edit) {
            let _ = SetFocus(GetParent(edit).ok());
        }
        // Read-only rather than disabled while the browser starts or has failed, so the address can still be copied.
        let read_only = !web.is_some_and(WebView::ready);
        SendMessageW(edit, EM_SETREADONLY, Some(WPARAM(read_only as usize)), Some(LPARAM(0)));
        let _ = ShowWindow(edit, if on { SW_SHOWNA } else { SW_HIDE });
    }
}

/// Destroys the bar's edit and forgets the address (C `run_address_free`).
pub fn run_address_free(a: &mut RunAddress) {
    if let Some(edit) = a.shared.edit.take() {
        // SAFETY: our own child edit; its subclass frees its data on WM_NCDESTROY.
        let _ = unsafe { DestroyWindow(edit) };
    }
    a.shared.url.borrow_mut().take();
    a.shared.displayed.borrow_mut().clear();
    a.shared.move_button.set(None);
    a.shared.move_candidate.borrow_mut().take();
    a.shared.moved_draft.borrow_mut().take();
    *a.shared.web.borrow_mut() = WeakWebView::default();
    a.shared.clipped.set(false);
    a.rc = RECT::default();
}

// MARK: - The toolbar

/// A toolbar glyph, as the shared browser's: no frame, tinted under the mouse, greyed while it cannot act.
fn icon(doc: &mut Doc, x: i32, y: i32, size: i32, glyph: char, tip: &str, action: i32, enabled: bool) {
    let keep = doc.y;
    doc.y = y;
    let paint = Box::new(move |doc: &Doc, it: &crate::doc::Item, cv: &mut crate::canvas::Canvas, rc: &RECT| {
        let t = theme();
        let hovered = enabled && doc.item_hovered(it);
        if hovered {
            cv.fill_round_rect(rc, px(6), t.raise, t.raise);
        }
        cv.draw_glyph(glyph, rc, FontId::IconSmall, if !enabled { t.line_strong } else if hovered { t.ink } else { t.muted });
    });
    let i = doc.custom(x, size, size, paint, if enabled { action } else { 0 }, 0);
    let it = &mut doc.items[i];
    it.hover_fill = false;
    it.tip = Some(tip.to_string());
    doc.y = keep;
}

/// The browser's toolbar: back, forward, reload, the address field (its edit placed by [`run_address_place`]) and
/// "Open in your browser". `actions` are those four buttons' (C `run_browser_bar`).
pub fn run_browser_bar(doc: &mut Doc, w: i32, web: Option<&WebView>, url: Option<&str>, actions: [i32; 4], address: &mut RunAddress) {
    let ready = web.is_some_and(WebView::ready);
    let url = web.and_then(WebView::url).or(url);
    let (nh, ib, gap) = (px(32), px(28), px(2));
    let ny = doc.y;
    let by = ny + (nh - ib) / 2;
    icon(doc, 0, by, ib, '\u{E72B}', "Back", actions[0], ready && web.is_some_and(WebView::can_back));
    icon(doc, ib + gap, by, ib, '\u{E72A}', "Forward", actions[1], ready && web.is_some_and(WebView::can_forward));
    icon(doc, 2 * (ib + gap), by, ib, '\u{E72C}', "Reload the page", actions[2], ready);
    let fx = 3 * (ib + gap) + px(6);
    let fr = w - ib - px(6);
    let field = RECT { left: fx, top: ny, right: fr, bottom: ny + nh };
    doc.add(
        &field,
        Paint::Custom(Box::new(|_, _, cv, rc| {
            let t = theme();
            cv.fill_round_rect(rc, px(8), t.field, t.line);
        })),
    );
    let lock = RECT { left: fx + px(10), top: ny, right: fx + px(26), bottom: ny + nh };
    let glyph = if url.is_some_and(|u| u.starts_with("https://")) { '\u{E72E}' } else { '\u{E774}' };
    let li = doc.add(&lock, Paint::Custom(Box::new(move |_, _, cv, rc| cv.draw_glyph(glyph, rc, FontId::IconSmall, theme().muted))));
    doc.items[li].arg = glyph as isize;
    let eh = edit_line_height(FontId::Body);
    address.rc = RECT { left: fx + px(34), top: ny + (nh - eh) / 2, right: fr - px(10), bottom: ny + (nh - eh) / 2 + eh };
    icon(doc, w - ib, by, ib, '\u{E8A7}', "Open in your browser", actions[3], url.is_some());
    doc.y = ny + nh + px(8);
}

// MARK: - The tab

impl ProjectRun {
    /// C `project_run_layout`.
    pub(crate) fn layout_tab(&mut self, cx: &Cx, doc: &mut Doc, w: i32) {
        let t = theme();
        let view = cx.pane().map(|p| p.content_rect()).unwrap_or_default();
        if let Some(error) = &self.delete_error {
            doc.notice(0, w, error);
            doc.space(px(10));
        }
        let unanswered = self.retry.covers();
        let page = self.url.is_some() && !self.busy && self.web.as_ref().is_some_and(WebView::ready);
        if (page || unanswered) && let Some(error) = &self.serve_error {
            doc.text(0, w, error, FontId::Footnote, t.danger, DT_SINGLELINE | DT_END_ELLIPSIS);
            doc.space(px(10));
        }
        if self.url.is_some() && !self.busy {
            let actions = [self.base + A_BACK, self.base + A_FORWARD, self.base + A_RELOAD, self.base + A_BROWSER];
            run_browser_bar(doc, w, self.web.as_ref(), self.url.as_deref(), actions, &mut self.address);
        }
        let area = doc.y;
        let h = ((view.bottom - view.top) - area - px(12)).max(px(320));
        self.web_rc = RECT { left: 0, top: area, right: w, bottom: area + h };
        if page || unanswered {
            self.retry.layout(doc, 0, w, self.base + A_RETRY);
            doc.y = area + h;
            return;
        }
        let error: Option<String> = if self.busy {
            None
        } else if self.url.is_none() {
            self.serve_error.clone()
        } else {
            self.web.as_ref().and_then(WebView::error).map(str::to_string)
        };
        let text: Option<String> = if let Some(error) = &error {
            Some(error.clone())
        } else if self.busy && self.url.is_some() {
            Some(match &self.asked {
                Some(asked) => format!("Restarting with profile {asked}\u{2026}"),
                None => "Serving it again\u{2026}".to_string(),
            })
        } else if self.url.is_some() {
            Some("Starting the browser\u{2026}".to_string())
        } else if self.busy && self.session.is_some() {
            Some("Serving it\u{2026}".to_string())
        } else if self.log.count() > 0 {
            // Once the setup's console has lines it says what is happening; until then, a line saying what is coming.
            None
        } else if self.busy || self.pending {
            Some(
                "Preparing a workspace on the default branch and serving it with the project\u{2019}s run commands. This can take a few minutes\u{2026}"
                    .to_string(),
            )
        } else {
            None
        };
        if let Some(text) = &text {
            doc.text(0, w, text, FontId::Body, if error.is_some() { t.danger } else { t.muted }, DT_WORDBREAK);
        }
        if self.url.is_none() && self.serve_error.is_some() && !self.busy {
            doc.space(px(10));
            doc.button(0, 0, "\u{25B6} Try again", ButtonStyle::Bordered, self.base + A_RETRY, 0, true);
        } else if error.is_some() && self.url.is_some() {
            doc.space(px(8));
            let i = doc.text(0, w, "Open in your browser instead \u{2197}", FontId::Body, t.accent, DT_SINGLELINE);
            doc.items[i].action = self.base + A_BROWSER;
            doc.items[i].hand = true;
        }
        // The setup as it happens, its latest lines filling what is left of the area, as a terminal does.
        if self.log.count() > 0 && (self.busy || self.url.is_none()) {
            doc.space(px(12));
            let line = px(17);
            let room = area + h - doc.y - px(24);
            let fit = if room > line { (room / line) as usize } else { 1 };
            let first = self.log.count().saturating_sub(fit);
            let bx = doc.box_begin(0, w, px(10), t.sunken, t.line, px(6));
            doc.items[bx].hover_fill = false;
            for i in first..self.log.count() {
                let color = if self.log.errors[i] { t.danger } else { t.secondary };
                doc.text(px(12), w - px(24), &self.log.lines[i], FontId::MonoSmall, color, DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX);
            }
            doc.box_end(bx, px(10));
        }
        if doc.y < area + h {
            doc.y = area + h;
        }
    }

    /// C `project_run_header`.
    pub(crate) fn header_tab(&mut self, info: &mut HeaderInfo) {
        info.subtitle = format!("{} \u{B7} {}", self.repo, self.branch.as_deref().unwrap_or("default branch"));
        if !self.profiles.is_empty() && info.buttons.len() < HEADER_BUTTONS {
            info.buttons.push(HeaderButton {
                label: format!("{} \u{25BE}", self.shown_profile().unwrap_or("")),
                action: self.base + A_PROFILE,
                enabled: true,
                tip: Some("The run profile it is served with".to_string()),
                ..Default::default()
            });
        }
        if store::supports("delete") && info.buttons.len() < HEADER_BUTTONS {
            info.buttons.push(HeaderButton {
                glyph: '\u{E74D}',
                action: self.base + A_DELETE,
                enabled: self.target().is_some() && !self.deleting,
                destructive: true,
                tip: Some("Delete this run and its workspace".to_string()),
                ..Default::default()
            });
        }
    }

    fn access_done(&mut self, cx: &Cx, req: Request) {
        self.req_access = None;
        self.access_read = true;
        if req.ok {
            let result = req.result.unwrap_or(Json::Null);
            self.access_id = result.get("clientId").str().map(str::to_string);
            self.access_secret = result.get("clientSecret").str().map(str::to_string);
            self.access_suffix = result.get("hostSuffix").str().map(str::to_string);
        }
        relayout(cx);
    }

    /// The service token as the browser takes it.
    pub(crate) fn access(&self) -> WebViewAccess {
        WebViewAccess { client_id: self.access_id.clone(), client_secret: self.access_secret.clone(), host_suffix: self.access_suffix.clone() }
    }

    /// C `project_run_place`.
    pub(crate) fn place_tab(&mut self, cx: &Cx, content: &RECT, scroll_y: i32, shown: bool) {
        if self.shown != shown {
            self.shown = shown;
            self.timer_on(cx, shown && self.busy);
        }
        self.retry.show(self.web.as_ref(), cx.hwnd().filter(|_| shown));
        let mut on = shown && self.url.is_some() && !self.busy;
        // The browser is a child of the pane, so it starts once the tab is first shown in one, and once the service
        // token that lets it past Cloudflare Access has been read.
        match browser_step(on, self.web.is_some(), self.access_read, store::supports("preview_access"), cx.pane().is_some()) {
            BrowserStep::ReadAccess => {
                if !is_pending(&self.req_access) {
                    let done = self.host.deliver(cx, |p: &mut ProjectRun, cx, req: Request| p.access_done(cx, req));
                    self.req_access = Some(store::call("preview_access", Json::object(), 0, done));
                }
                // The address shows meanwhile.
                run_address_place(&mut self.address, cx, self.web.as_ref(), self.url.as_deref(), Some(content), scroll_y, on);
                return;
            }
            BrowserStep::Start => {
                if let (Some(pane), Some(url)) = (cx.pane(), self.url.clone()) {
                    let weak = cx.screen().downgrade();
                    let host = self.host.clone();
                    let changed = Box::new(move || {
                        if let Some(screen) = weak.upgrade() {
                            host.call(&screen, |p: &mut ProjectRun, cx| p.web_changed(cx));
                        }
                    });
                    self.web = Some(WebView::new(pane.hwnd(), &url, Some(&self.access()), changed));
                }
            }
            BrowserStep::Keep => {}
        }
        run_address_place(&mut self.address, cx, self.web.as_ref(), self.url.as_deref(), Some(content), scroll_y, on);
        let Some(web) = &self.web else { return };
        if on {
            let m = content_margin(cx);
            let r = RECT {
                left: content.left + m + self.web_rc.left,
                top: content.top + self.web_rc.top - scroll_y,
                right: content.left + m + self.web_rc.right,
                bottom: content.top + self.web_rc.bottom - scroll_y,
            };
            match intersect(&r, content) {
                Some(visible) => web.set_bounds(&visible),
                None => on = false,
            }
        }
        web.show(on && !self.retry.covers());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::ScreenFixture;

    #[test]
    fn address_blur_restores_the_page_and_only_a_move_keeps_the_draft() {
        let mut fixture = ScreenFixture::new(vec![]);
        let screen = crate::screens::placeholder_screen_new();
        let pane = fixture.mount(&screen);
        let mut address = RunAddress::default();
        address.rc = RECT { left: 10, top: 10, right: 250, bottom: 40 };
        let page = "https://example.com/page";
        screen.with(|_, cx| run_address_place(&mut address, cx, None, Some(page), Some(&pane.content_rect()), 0, true)).unwrap();
        let edit = address.edit().unwrap();
        // The fixture uses the owning pane as the focus target for the move-button path.
        address.set_move_button(Some(pane.hwnd()));
        let typed = utf8_to_wide("https://example.com/draft");
        // SAFETY: the messages and text are addressed to the fixture's own edit.
        unsafe {
            SetWindowTextW(edit, PCWSTR(typed.as_ptr())).unwrap();
            SendMessageW(edit, WM_KILLFOCUS, None, None);
        }
        assert_eq!(edit_text(edit), page);
        assert!(address.shared.move_candidate.borrow().is_none());
        // SAFETY: focus goes from the edit to the designated move control.
        unsafe {
            SetWindowTextW(edit, PCWSTR(typed.as_ptr())).unwrap();
            SendMessageW(edit, WM_KILLFOCUS, Some(WPARAM(pane.hwnd().0 as usize)), None);
        }
        assert_eq!(edit_text(edit), page);
        address.capture_move_draft();
        // SAFETY: entering the moved edit restores the captured draft for editing.
        unsafe { SendMessageW(edit, WM_SETFOCUS, None, None); }
        assert_eq!(edit_text(edit), "https://example.com/draft");
        // SAFETY: ordinary blur in the destination restores the browser URL again.
        unsafe { SendMessageW(edit, WM_KILLFOCUS, None, None); }
        assert_eq!(edit_text(edit), page);
    }
}
