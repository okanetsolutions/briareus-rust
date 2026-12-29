//! Port of app/pane.c and app/pane.h: a pane hosts a stack of screens in a child window: a header with back and
//! actions, a scrolling document and an optional footer, plus find-in-page, text selection, tooltips, scrollbars,
//! carried items and the side-panel/overlay chrome.
//!
//! [`Pane`] is a cheap handle (`Rc`); clones are the same pane. Methods take `&self` and never hold an internal
//! borrow across a screen callback, so a screen may call back into its pane (and navigate) from any callback.
//!
//! Ownership: every live pane is in this thread's registry (C `all_panes`) from `create` until `destroy`, which is
//! what keeps it alive for its window. The window's `GWLP_USERDATA` holds the `PaneInner` address only as a key: the
//! window procedure looks the address up in the registry and clones the handle before it dispatches, so a message
//! for a pane that was destroyed meanwhile finds nothing, and a handler that destroys its own pane (an action that
//! navigates) keeps it alive until it returns. After calling into a screen, handlers check `registered()`, as the C
//! checked `GetWindowLongPtrW(hwnd, GWLP_USERDATA) == p`.
//!
//! Calls into screens: a notification (`visible`, `action`, `timer`, ...) goes through `ScreenRef::call`, so it runs
//! once the screen's running callback returns when it is busy; a question (`header`, `layout`, `can_leave`, `key`,
//! ...) goes through `ScreenRef::with`, and a busy screen answers with the default (a header asked again at the next
//! paint, a layout kept pending).
//
// CONTRACT (app-foundation skeleton): the public items below are fixed; the internals are the port's.

use crate::canvas::{Canvas, text_width};
use crate::doc::{ACTION_COPY_CODE, ACTION_OPEN_LINK, ACTION_TIP, Doc, DocPos};
use crate::screens::{Cx, DragPhase, HEADER_BUTTONS, HeaderButton, HeaderInfo, Screen, ScreenRef, WeakScreen};
use crate::theme::{
    self, Color, DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_SINGLELINE, DT_VCENTER, FontId, blend, copy_to_clipboard,
    open_web_url, px, theme, theme_apply_control,
};
use crate::tokens;
use briareus_core::strutil::{utf8_to_wide, wide_to_utf8};
use std::cell::{Cell, RefCell, RefMut};
use std::rc::{Rc, Weak};
use std::sync::Once;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateRectRgn, CreateSolidBrush, DeleteObject, EndPaint, HBRUSH, HDC, HGDIOBJ, IntersectRect,
    InvalidateRect, MapWindowPoints, OffsetRect, PAINTSTRUCT, RDW_ERASE, RDW_FRAME, RDW_INVALIDATE, RedrawWindow,
    ScreenToClient, ClientToScreen, SetBkColor, SetTextColor, SetWindowRgn,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::SystemServices::{MK_LBUTTON, SS_CENTER, SS_CENTERIMAGE};
use windows::Win32::UI::Controls::{
    DRAWITEMSTRUCT, EM_SETCUEBANNER, EM_SETSEL, TOOLTIP_FLAGS, WM_MOUSELEAVE, TOOLTIPS_CLASSW, TTF_ABSOLUTE, TTF_TRACK, TTF_TRANSPARENT, TTM_ADDTOOLW,
    TTM_SETMAXTIPWIDTH, TTM_TRACKACTIVATE, TTM_TRACKPOSITION, TTM_UPDATETIPTEXTW, TTS_ALWAYSTIP, TTS_NOPREFIX,
    TTTOOLINFOW,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetCapture, GetFocus, GetKeyState, IsWindowEnabled, ReleaseCapture, SetCapture, SetFocus, TME_LEAVE,
    TRACKMOUSEEVENT, TrackMouseEvent, VK_BACK, VK_CONTROL, VK_DOWN, VK_END, VK_ESCAPE, VK_F3, VK_F5, VK_HOME, VK_LEFT,
    VK_MENU, VK_NEXT, VK_PRIOR, VK_RETURN, VK_SHIFT, VK_TAB, VK_UP, EnableWindow,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

const PANE_CLASS: PCWSTR = w!("BriareusPane");
/// The window button's action, below any a screen uses.
const ACTION_MOVE_WINDOW: i32 = -0x4D57;
/// `scroll_y` past any page: the next layout puts the view on the bottom of the page it lays out.
const SCROLL_BOTTOM: i32 = 0x3fffffff;

const TIMER_AUTOSCROLL: usize = 0x7F01;
const MENU_COPY: usize = 1;
const MENU_COPY_TEXT: usize = 2;
const MENU_SELECT_ALL: usize = 3;
const ID_FIND_EDIT: i32 = 0x7E01;
const ID_FIND_PREV: i32 = 0x7E02;
const ID_FIND_NEXT: i32 = 0x7E03;
const ID_FIND_CLOSE: i32 = 0x7E04;

/// What a point in the header (or the floating bottom button) is over: C's `hover_button` -1...-4 and 0...7.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Hit {
    #[default]
    None,
    Back,
    Bottom,
    TitleAction,
    Button(usize),
}

/// The hovered control a tooltip is shown for: a header button or a document item.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TipTarget {
    Header(usize),
    Item(usize),
}

#[derive(Clone, Default)]
pub(crate) struct PaneScroll {
    x: i32,
    y: i32,
    sticky: i32,
    regions: Vec<i32>,
}

#[derive(Default)]
struct State {
    hwnd: HWND,
    shown: bool,
    stack: Vec<ScreenRef>,
    dirty: bool,
    /// The top screen was busy when its header was asked for: ask again at the next paint.
    header_stale: bool,
    scroll_y: i32,
    scroll_x: i32,
    pending_scroll: Option<PaneScroll>,
    content_height: i32,
    stick_bottom: bool,
    show_bottom_button: bool,
    header_h: i32,
    footer_h: i32,
    /// The screen whose footer the window shows, and where: what a paint keeps while that screen is busy.
    footer_painted: Option<(WeakScreen, RECT)>,
    header: HeaderInfo,
    button_rects: [RECT; HEADER_BUTTONS],
    back_rect: RECT,
    bottom_button_rect: RECT,
    title_action_rect: RECT,
    hover_button: Hit,
    pressed_button: Option<Hit>,
    root_back: bool,
    root_back_cb: Option<PaneCallback>,
    /// A side panel over the main column: ✕ at its root, a line down its left edge.
    overlay: bool,
    edge_left: bool,
    edge_right: bool,
    titles_window: bool,
    /// The title last given the window the pane fills.
    window_title: Option<String>,
    move_glyph: char,
    move_tip: String,
    move_cb: Option<PaneCallback>,
    selected_id: Option<String>,
    tracking: bool,
    edit_brush: HBRUSH,
    dragging_thumb: bool,
    drag_offset: i32,
    /// The sideways bar at the bottom, while the content is wider than the pane.
    dragging_hthumb: bool,
    /// A document region's own bar (a board's column).
    dragging_region: Option<usize>,
    /// The top screen's footer_drag follows the mouse.
    dragging_footer: bool,
    /// The pressed item, laid out with `drag`, follows the mouse.
    carrying: bool,
    /// The press and the mouse now (client), and where on the item it took it.
    carry_from: POINT,
    carry_grab: POINT,
    carry_at: POINT,
    thumb_rect: RECT,
    hthumb_rect: RECT,
    finding: bool,
    find_edit: HWND,
    find_status: HWND,
    find_prev: HWND,
    find_next: HWND,
    find_close: HWND,
    find_return: HWND,
    /// The hovered control's tooltip, created on first use.
    tip: HWND,
    tip_item: Option<TipTarget>,
}

/// The pane's state; private to pane.rs.
pub struct PaneInner {
    sidebar: bool,
    st: RefCell<State>,
    /// Taken out while the top screen lays it out, so pane methods stay callable from its `layout`.
    doc: RefCell<Doc>,
    /// Direct2D, drawing to the window on the GPU; made on the first paint, taken out while a paint runs.
    canvas: RefCell<Option<Canvas>>,
    canvas_made: Cell<bool>,
    /// The top screen is laying out the pane's own document now (C `doc == pane_doc(pane)` inside `layout`).
    laying_out: Cell<bool>,
}

/// A pane (C `Pane *`).
#[derive(Clone)]
pub struct Pane(Rc<PaneInner>);

/// A pane handle that does not keep it alive.
#[derive(Clone, Default)]
pub struct WeakPane(Weak<PaneInner>);

impl PartialEq for Pane {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}
impl Eq for Pane {}
impl std::fmt::Debug for Pane {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Pane").finish_non_exhaustive()
    }
}

impl WeakPane {
    /// The pane, while a handle (or the registry) keeps it.
    pub fn upgrade(&self) -> Option<Pane> {
        self.0.upgrade().map(Pane)
    }
}

/// A callback the pane calls (root back, overlay close, the window button).
pub type PaneCallback = Rc<dyn Fn()>;

thread_local! {
    /// Every pane of this thread from `create` to `destroy` (C `all_panes`).
    static PANES: RefCell<Vec<Pane>> = const { RefCell::new(Vec::new()) };
}

/// A copy of the registry, so a loop over it may call screens that create or destroy panes.
fn all_panes() -> Vec<Pane> {
    PANES.with(|p| p.borrow().clone())
}
fn lookup(ptr: *const PaneInner) -> Option<Pane> {
    if ptr.is_null() {
        return None;
    }
    PANES.with(|p| p.borrow().iter().find(|pane| Rc::as_ptr(&pane.0) == ptr).cloned())
}

/// Asks a screen now; `default` while one of its callbacks is running.
fn ask<R>(s: &ScreenRef, default: R, f: impl FnOnce(&mut dyn Screen, &Cx) -> R) -> R {
    s.with(f).unwrap_or(default)
}
/// Tells a screen now, or once its running callback returns.
fn tell(s: &ScreenRef, f: impl FnOnce(&mut dyn Screen, &Cx) + 'static) {
    s.call(f);
}

fn in_rect(r: &RECT, x: i32, y: i32) -> bool {
    x >= r.left && x < r.right && y >= r.top && y < r.bottom
}
fn colorref(c: Color) -> COLORREF {
    COLORREF(c)
}
fn key_down(vk: u16) -> bool {
    // SAFETY: GetKeyState only reads this thread's keyboard state.
    unsafe { GetKeyState(vk as i32) as u16 & 0x8000 != 0 }
}
fn x_lparam(lp: LPARAM) -> i32 {
    lp.0 as u16 as i16 as i32
}
fn y_lparam(lp: LPARAM) -> i32 {
    (lp.0 >> 16) as u16 as i16 as i32
}
fn wheel_delta(wp: WPARAM) -> i32 {
    (wp.0 >> 16) as u16 as i16 as i32
}
fn hinstance() -> windows::Win32::Foundation::HINSTANCE {
    // SAFETY: the module handle of the running executable.
    unsafe { GetModuleHandleW(None).map(Into::into).unwrap_or_default() }
}
/// Whether a window is visible and its top-level window not minimized.
fn on_screen(hwnd: HWND) -> bool {
    // SAFETY: plain queries; a stale handle answers false.
    unsafe { IsWindowVisible(hwnd).as_bool() && !IsIconic(GetAncestor(hwnd, GA_ROOT)).as_bool() }
}
fn is_window(hwnd: HWND) -> bool {
    // SAFETY: a plain query.
    !hwnd.is_invalid() && unsafe { IsWindow(Some(hwnd)).as_bool() }
}
fn is_child(parent: HWND, hwnd: HWND) -> bool {
    // SAFETY: a plain query.
    !hwnd.is_invalid() && unsafe { IsChild(parent, hwnd).as_bool() }
}
fn invalidate(hwnd: HWND) {
    // SAFETY: invalidating a stale handle fails harmlessly.
    unsafe {
        let _ = InvalidateRect(Some(hwnd), None, false);
    }
}
fn client_rect(hwnd: HWND) -> RECT {
    let mut rc = RECT::default();
    // SAFETY: rc is a valid out pointer.
    unsafe {
        let _ = GetClientRect(hwnd, &mut rc);
    }
    rc
}
fn set_window_text(hwnd: HWND, text: &str) {
    let w = utf8_to_wide(text);
    // SAFETY: w is NUL-terminated and lives for the call.
    unsafe {
        let _ = SetWindowTextW(hwnd, PCWSTR(w.as_ptr()));
    }
}
fn kill_timer(hwnd: HWND, id: usize) {
    // SAFETY: killing a timer that is not set fails harmlessly.
    unsafe {
        let _ = KillTimer(Some(hwnd), id);
    }
}
fn set_timer(hwnd: HWND, id: usize, ms: u32) {
    // SAFETY: a window timer on our own window.
    unsafe {
        SetTimer(Some(hwnd), id, ms, None);
    }
}
fn release_capture_of(hwnd: HWND) {
    // SAFETY: plain capture calls; WM_CAPTURECHANGED arrives with no borrow held.
    unsafe {
        if GetCapture() == hwnd {
            let _ = ReleaseCapture();
        }
    }
}
fn capture(hwnd: HWND) {
    // SAFETY: as above.
    unsafe {
        SetCapture(hwnd);
    }
}
fn show_window(hwnd: HWND, cmd: SHOW_WINDOW_CMD) {
    // SAFETY: showing a stale handle fails harmlessly.
    unsafe {
        let _ = ShowWindow(hwnd, cmd);
    }
}
fn set_focus(hwnd: HWND) {
    // SAFETY: as above.
    unsafe {
        let _ = SetFocus(Some(hwnd));
    }
}
fn client_to_screen(hwnd: HWND, pt: POINT) -> POINT {
    let mut p = pt;
    // SAFETY: p is a valid in/out pointer.
    unsafe {
        let _ = ClientToScreen(hwnd, &mut p);
    }
    p
}
fn cursor_in(hwnd: HWND) -> POINT {
    let mut pt = POINT::default();
    // SAFETY: pt is a valid out pointer.
    unsafe {
        let _ = GetCursorPos(&mut pt);
        let _ = ScreenToClient(hwnd, &mut pt);
    }
    pt
}
fn set_cursor(id: PCWSTR) {
    // SAFETY: a system cursor.
    unsafe {
        SetCursor(LoadCursorW(None, id).ok());
    }
}

fn register_class() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let wc = WNDCLASSW {
            lpfnWndProc: Some(pane_proc),
            hInstance: hinstance(),
            lpszClassName: PANE_CLASS,
            // SAFETY: a system cursor.
            hCursor: unsafe { LoadCursorW(None, IDC_ARROW).unwrap_or_default() },
            style: CS_DBLCLKS,
            ..Default::default()
        };
        // SAFETY: wc and its class name outlive the call.
        unsafe {
            RegisterClassW(&wc);
        }
    });
}

impl Pane {
    /// A handle that does not keep the pane alive.
    pub fn downgrade(&self) -> WeakPane {
        WeakPane(Rc::downgrade(&self.0))
    }
    /// A child window of `parent`; `sidebar` gives it the sidebar's colour and padding.
    pub fn create(parent: HWND, sidebar: bool) -> Pane {
        register_class();
        let pane = Pane(Rc::new(PaneInner {
            sidebar,
            st: RefCell::new(State::default()),
            doc: RefCell::new(Doc::new()),
            canvas: RefCell::new(None),
            canvas_made: Cell::new(false),
            laying_out: Cell::new(false),
        }));
        // Registered first: WM_CREATE finds it, and the registry keeps it alive for its window.
        PANES.with(|p| p.borrow_mut().push(pane.clone()));
        let key = Rc::as_ptr(&pane.0) as *const std::ffi::c_void;
        // WS_CLIPSIBLINGS: a side panel's pane lies over the detail's, which must not paint through it.
        // SAFETY: the class is registered; `key` is only compared against the registry, never dereferenced.
        let hwnd = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                PANE_CLASS,
                w!(""),
                WS_CHILD | WS_VISIBLE | WS_CLIPCHILDREN | WS_CLIPSIBLINGS,
                0,
                0,
                10,
                10,
                Some(parent),
                None,
                Some(hinstance()),
                Some(key),
            )
            .unwrap_or_default()
        };
        {
            let mut st = pane.st();
            st.hwnd = hwnd;
            st.hover_button = Hit::None;
        }
        let shown = on_screen(hwnd);
        pane.st().shown = shown;
        pane
    }
    fn st(&self) -> RefMut<'_, State> {
        self.0.st.borrow_mut()
    }
    fn registered(&self) -> bool {
        PANES.with(|p| p.borrow().iter().any(|q| q == self))
    }
    /// Empties the stack (destroying its screens) and destroys the window.
    pub fn destroy(&self) {
        if !self.registered() {
            return;
        }
        self.set_root(None);
        PANES.with(|p| p.borrow_mut().retain(|q| q != self));
        let (hwnd, brush) = {
            let mut st = self.st();
            let hwnd = std::mem::take(&mut st.hwnd);
            st.root_back_cb = None;
            st.move_cb = None;
            st.selected_id = None;
            st.window_title = None;
            (hwnd, std::mem::take(&mut st.edit_brush))
        };
        if !hwnd.is_invalid() {
            // SAFETY: our own window; its procedure no longer finds the pane in the registry.
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                let _ = DestroyWindow(hwnd);
            }
        }
        if !brush.is_invalid() {
            // SAFETY: the brush was created by this pane.
            unsafe {
                let _ = DeleteObject(HGDIOBJ(brush.0));
            }
        }
        if let Ok(mut doc) = self.0.doc.try_borrow_mut() {
            *doc = Doc::new();
        }
        if let Ok(mut cv) = self.0.canvas.try_borrow_mut() {
            *cv = None;
        }
    }
    pub(crate) fn from_hwnd(hwnd: HWND) -> Option<Self> {
        PANES.with(|panes| panes.borrow().iter().find(|pane| pane.hwnd() == hwnd).cloned())
    }
    pub(crate) fn is_shown(&self) -> bool {
        self.0.st.borrow().shown
    }
    /// The pane's window (null once destroyed).
    pub fn hwnd(&self) -> HWND {
        self.0.st.borrow().hwnd
    }
    /// Moves the pane's window, in its parent's client coordinates; it lays out again.
    pub fn set_bounds(&self, rc: &RECT) {
        let hwnd = self.hwnd();
        // SAFETY: moving our own window.
        unsafe {
            let _ = MoveWindow(hwnd, rc.left, rc.top, rc.right - rc.left, rc.bottom - rc.top, true);
        }
        self.st().dirty = true;
    }
    pub fn show(&self, shown: bool) {
        show_window(self.hwnd(), if shown { SW_SHOW } else { SW_HIDE });
    }

    // MARK: - Visibility

    fn set_visible(&self, s: &ScreenRef, shown: bool) {
        let window = shown && self.0.st.borrow().shown;
        tell(s, move |s, cx| {
            s.visible(cx, shown);
            s.window_visible(cx, window);
        });
    }
    fn visibility_changed(&self, shown: bool) {
        {
            let mut st = self.st();
            if st.shown == shown {
                return;
            }
            st.shown = shown;
        }
        if let Some(s) = self.top() {
            let effective = s.flags().effective_visibility;
            tell(&s, move |s, cx| {
                if effective {
                    s.visible(cx, shown);
                }
                s.window_visible(cx, shown);
            });
        }
    }
    fn show_top(&self) {
        let s = self.top();
        let shown = on_screen(self.hwnd());
        self.st().shown = shown;
        if let Some(s) = s {
            let visible = if s.flags().effective_visibility { shown } else { true };
            self.set_visible(&s, visible);
        }
    }

    // MARK: - The stack

    /// Puts a screen on top; the one below it is told it is no longer visible.
    pub fn push(&self, screen: ScreenRef) {
        self.find_hide(false);
        if let Some(top) = self.top() {
            self.set_visible(&top, false);
        }
        screen.set_pane(Some(self));
        {
            let mut st = self.st();
            st.stack.push(screen);
            st.scroll_y = 0;
            st.scroll_x = 0;
            st.pending_scroll = None;
            st.stick_bottom = false;
            st.show_bottom_button = false;
        }
        self.reset_doc();
        self.show_top();
        self.relayout();
    }
    fn reset_doc(&self) {
        if let Ok(mut doc) = self.0.doc.try_borrow_mut() {
            *doc = Doc::new();
        }
    }
    /// Takes the top screen off and destroys it: at once, or once its running callback returns.
    fn destroy_top(&self) {
        self.find_hide(false);
        let Some(s) = self.st().stack.pop() else { return };
        self.set_visible(&s, false);
        // Timers a screen forgot die with it.
        s.destroy();
    }
    /// True only while this registered pane still owns the screen, including below its top.
    pub fn contains_screen(&self, screen: &ScreenRef) -> bool {
        self.registered() && self.0.st.borrow().stack.iter().any(|s| s == screen)
    }
    /// Checks leave guards from the top down; false also means navigation changed inside a modal.
    pub fn can_leave(&self) -> bool {
        let depth = self.depth();
        for i in (0..depth).rev() {
            let Some(s) = self.0.st.borrow().stack.get(i).cloned() else { return false };
            // A screen asking from inside its own callback is the one navigating away.
            if !ask(&s, true, |s, cx| s.can_leave(cx)) {
                return false;
            }
            if !self.registered() {
                return false;
            }
            let st = self.0.st.borrow();
            if st.stack.len() != depth || st.stack.get(i) != Some(&s) {
                return false;
            }
        }
        true
    }
    /// Back one screen, unless the top keeps its unsaved changes.
    pub fn pop(&self) {
        if self.depth() <= 1 {
            return;
        }
        let Some(top) = self.top() else { return };
        let depth = self.depth();
        if !ask(&top, true, |s, cx| s.can_leave(cx)) {
            return;
        }
        if !self.registered() || self.depth() != depth || self.top().as_ref() != Some(&top) {
            return;
        }
        self.destroy_top();
        {
            let mut st = self.st();
            st.scroll_y = 0;
            st.pending_scroll = None;
            st.stick_bottom = false;
            st.show_bottom_button = false;
        }
        self.reset_doc();
        self.show_top();
        self.relayout();
    }
    /// Follow a link back to a screen already in this pane, honoring each page's leave guard.
    pub(crate) fn pop_to_screen(&self, screen: &ScreenRef) -> bool {
        while self.contains_screen(screen) {
            let top = self.top();
            if top.as_ref() == Some(screen) {
                return true;
            }
            self.pop();
            if self.top() == top {
                return false;
            }
        }
        false
    }

    /// Back to the root screen, unless a screen on the way keeps its unsaved changes.
    pub fn pop_to_root(&self) {
        if !self.can_leave() {
            return;
        }
        while self.depth() > 1 {
            self.destroy_top();
        }
        if self.depth() > 0 {
            self.show_top();
            self.relayout();
        }
    }
    /// Replaces the whole stack with one screen (`None` empties the pane).
    pub fn set_root(&self, screen: Option<ScreenRef>) {
        while self.depth() > 0 {
            self.destroy_top();
        }
        {
            let mut st = self.st();
            st.scroll_y = 0;
            st.scroll_x = 0;
            st.pending_scroll = None;
            st.stick_bottom = false;
            st.show_bottom_button = false;
        }
        self.reset_doc();
        match screen {
            Some(s) => self.push(s),
            None => self.relayout(),
        }
    }
    pub fn top(&self) -> Option<ScreenRef> {
        self.0.st.borrow().stack.last().cloned()
    }
    pub fn root(&self) -> Option<ScreenRef> {
        self.0.st.borrow().stack.first().cloned()
    }
    pub fn depth(&self) -> usize {
        self.0.st.borrow().stack.len()
    }
    /// Takes the root screen out of a pane holding only it, without destroying it: it is hidden, and its pane is
    /// `None` until another pane shows it. `None` when the pane holds more than one screen, or none.
    pub fn take_root(&self) -> Option<ScreenRef> {
        if self.depth() != 1 {
            return None;
        }
        self.find_hide(false);
        let s = self.root()?;
        self.set_visible(&s, false);
        {
            let mut st = self.st();
            st.stack.clear();
            st.scroll_y = 0;
            st.scroll_x = 0;
            st.pending_scroll = None;
            st.stick_bottom = false;
            st.show_bottom_button = false;
        }
        // After the queued visible(false), which still reaches its pane, when the screen is busy.
        let taken = s.clone();
        tell(&s, move |_, _| {
            // Shown elsewhere meanwhile (a pane that pushed it set its own).
            if taken.pane().is_none_or(|p| !p.contains_screen(&taken)) {
                taken.set_pane(None);
            }
        });
        self.reset_doc();
        self.relayout();
        Some(s)
    }

    // MARK: - Invalidation

    /// The document is stale: lay out and paint again (on the next paint).
    pub fn relayout(&self) {
        self.st().dirty = true;
        invalidate(self.hwnd());
    }
    pub fn repaint(&self) {
        invalidate(self.hwnd());
    }
    /// Lays out now if a layout is pending, without painting (what a paint does first); for tests and find.
    pub fn layout_now(&self) {
        self.layout_if_needed();
    }
    /// The screen's header is asked again; a new height lays the pane out again. Safe from the screen's callbacks.
    pub fn header_changed(&self) {
        let height = self.0.st.borrow().header_h;
        self.refresh_header();
        let (now, hwnd) = {
            let st = self.0.st.borrow();
            (st.header_h, st.hwnd)
        };
        if now != height {
            self.relayout();
            return;
        }
        let rc = RECT { left: 0, top: 0, right: 10000, bottom: now };
        // SAFETY: invalidating our own window.
        unsafe {
            let _ = InvalidateRect(Some(hwnd), Some(&rc), false);
        }
    }
    pub fn footer_changed(&self) {
        self.relayout();
    }
    /// Shows a child box laid out over `laid` (content coordinates) in the scrolled page, clipped to the view below a
    /// pinned header; hides it when none of it is in view. False when hidden.
    pub fn place_clipped(&self, child: HWND, laid: &RECT, content: &RECT, scroll_y: i32) -> bool {
        self.place_child(child, laid, content, scroll_y, false)
    }

    /// Places a native control alongside a document item, including items in the pinned header.
    pub(crate) fn place_doc_control(&self, child: HWND, laid: &RECT, content: &RECT, scroll_y: i32) -> bool {
        self.place_child(child, laid, content, scroll_y, true)
    }

    fn place_child(&self, child: HWND, laid: &RECT, content: &RECT, scroll_y: i32, doc_control: bool) -> bool {
        let parent = self.hwnd();
        // SAFETY: re-parenting and moving a child control of the pane's screen.
        unsafe {
            if GetParent(child).unwrap_or_default() != parent {
                let _ = SetParent(child, Some(parent));
            }
        }
        let area = client_rect(parent);
        let left = (area.right - self.content_width()) / 2;
        let mut rc = *laid;
        let mut view = *content;
        let mut visible = RECT::default();
        let (pin_last, pin_bottom) = self.with_doc(|d| (d.pin_last, d.pin_bottom));
        let pinned = doc_control && pin_last > 0 && laid.bottom <= pin_bottom;
        let sx = if doc_control { self.scroll_x() } else { 0 };
        let sy = if pinned { 0 } else { scroll_y };
        // SAFETY: rectangles on the stack.
        unsafe {
            let _ = OffsetRect(&mut rc, content.left + left - sx, content.top - sy);
        }
        if pin_last > 0 && !pinned {
            view.top += pin_bottom;
        }
        // SAFETY: as above.
        if !unsafe { IntersectRect(&mut visible, &rc, &view) }.as_bool() {
            show_window(child, SW_HIDE);
            return false;
        }
        // SAFETY: the region is handed to the window, which owns it from then on.
        unsafe {
            let _ = MoveWindow(child, rc.left, rc.top, rc.right - rc.left, rc.bottom - rc.top, true);
            let rgn = CreateRectRgn(visible.left - rc.left, visible.top - rc.top, visible.right - rc.left, visible.bottom - rc.top);
            SetWindowRgn(child, Some(rgn), true);
        }
        show_window(child, SW_SHOWNA);
        true
    }

    // MARK: - Geometry and scrolling

    fn margin(&self) -> i32 {
        // The dashboard's own padding: the sidebar is `p-2.5` (10px), the main column's lists are `px-[18px]`.
        px(if self.0.sidebar { tokens::LAYOUT_SIDEBAR_MARGIN } else { tokens::LAYOUT_PANE_MARGIN })
    }
    fn bg(&self) -> Color {
        if self.0.sidebar { theme().sidebar } else { theme().canvas }
    }
    fn client(&self) -> RECT {
        client_rect(self.hwnd())
    }
    pub fn content_width(&self) -> i32 {
        let rc = self.client();
        rc.right - rc.left - 2 * self.margin()
    }
    /// The client area below the header (and find bar) and above the footer.
    pub fn content_rect(&self) -> RECT {
        let mut rc = self.client();
        let st = self.0.st.borrow();
        rc.top += st.header_h + if st.finding { px(40) } else { 0 };
        rc.bottom -= st.footer_h;
        if rc.bottom < rc.top {
            rc.bottom = rc.top;
        }
        rc
    }
    /// Content y of the top of the visible area.
    pub fn scroll_y(&self) -> i32 {
        self.0.st.borrow().scroll_y
    }
    /// Content x of the left of the visible area.
    pub fn scroll_x(&self) -> i32 {
        self.0.st.borrow().scroll_x
    }
    /// Reads the document laid out in the pane (item positions after a layout). Do not call from the pane's own
    /// screen's `layout` (it is the doc being written).
    pub fn with_doc<R>(&self, f: impl FnOnce(&Doc) -> R) -> R {
        f(&self.0.doc.borrow())
    }
    /// Scrolls the region of the laid-out document under content point (x, y) by `dy` and repaints (C
    /// `doc_region_wheel(pane_doc(pane), ..)` then `InvalidateRect`); false when nothing there moved.
    pub fn region_wheel(&self, x: i32, y: i32, dy: i32) -> bool {
        let moved = self.0.doc.try_borrow_mut().is_ok_and(|mut doc| doc.region_wheel(x, y, dy));
        if moved {
            invalidate(self.hwnd());
        }
        moved
    }
    /// Whether the doc a screen's `layout` writes now is this pane's own, not a throwaway (C `doc == pane_doc(pane)`).
    pub fn laying_out(&self) -> bool {
        self.0.laying_out.get()
    }
    fn max_scroll(&self) -> i32 {
        let rc = self.content_rect();
        let visible = rc.bottom - rc.top;
        let m = self.0.st.borrow().content_height + px(12) - visible;
        m.max(0)
    }
    pub fn at_bottom(&self) -> bool {
        self.scroll_y() >= self.max_scroll() - px(24)
    }
    fn max_scroll_x(&self) -> i32 {
        let w = self.with_doc(|d| d.content_width);
        (w - self.content_width()).max(0)
    }
    fn set_scroll_x(&self, x: i32) {
        let x = x.min(self.max_scroll_x()).max(0);
        {
            let mut st = self.st();
            if x == st.scroll_x {
                return;
            }
            st.scroll_x = x;
        }
        // A screen's controls sit over the content, so they move with it.
        if let Some(s) = self.top() {
            let rc = self.content_rect();
            let sy = self.scroll_y();
            tell(&s, move |s, cx| s.place(cx, &rc, sy));
        }
        invalidate(self.hwnd());
    }
    fn after_scroll(&self) {
        self.hide_tip();
        let rc = self.content_rect();
        let sy = self.scroll_y();
        if let Ok(mut doc) = self.0.doc.try_borrow_mut() {
            doc.set_view(sy, rc.bottom - rc.top);
        }
        if let Some(s) = self.top() {
            let bottom = self.at_bottom();
            tell(&s, move |s, cx| {
                s.place(cx, &rc, sy);
                s.scrolled(cx, bottom);
            });
        }
        invalidate(self.hwnd());
    }
    fn set_scroll(&self, y: i32) {
        let y = y.min(self.max_scroll()).max(0);
        {
            let mut st = self.st();
            if y == st.scroll_y {
                return;
            }
            st.scroll_y = y;
        }
        self.after_scroll();
    }
    pub fn scroll_to_bottom(&self) {
        self.set_scroll(self.max_scroll());
        let mut st = self.st();
        if st.dirty {
            st.scroll_y = SCROLL_BOTTOM;
        }
    }
    pub fn scroll_to_top(&self) {
        self.set_scroll(0);
    }
    /// Scrolls so a content y is visible near the top.
    pub fn scroll_to(&self, content_y: i32) {
        self.set_scroll(content_y - px(8));
    }
    /// Scrolls to an offset once a pending layout has run, clamped to the page it lays out.
    pub fn scroll_after_layout(&self, scroll_y: i32) {
        // Until the pending layout, the old page would clamp the offset; the layout clamps it to the new one.
        let dirty = self.0.st.borrow().dirty;
        if dirty {
            self.st().scroll_y = scroll_y.max(0);
        } else {
            self.set_scroll(scroll_y);
        }
    }
    pub(crate) fn scroll_state(&self) -> PaneScroll {
        self.with_doc(|doc| PaneScroll {
            x: self.scroll_x(),
            y: self.scroll_y(),
            sticky: doc.sticky_scroll(),
            regions: doc.regions.iter().map(|region| region.scroll).collect(),
        })
    }

    pub(crate) fn restore_scroll(&self, scroll: PaneScroll) {
        self.st().pending_scroll = Some(scroll);
        self.relayout();
    }
    /// Keeps the view on the bottom while the content grows, as a transcript does.
    pub fn stick_to_bottom(&self, stick: bool) {
        self.st().stick_bottom = stick;
    }
    /// Shows a floating "latest" button when the view is not at the bottom.
    pub fn show_bottom_button(&self, show: bool) {
        let changed = {
            let mut st = self.st();
            let changed = st.show_bottom_button != show;
            st.show_bottom_button = show;
            changed
        };
        if changed {
            invalidate(self.hwnd());
        }
    }

    // MARK: - Chrome

    /// In one column the root screen shows a back button that calls `callback`.
    pub fn set_root_back(&self, show: bool, callback: Option<PaneCallback>) {
        {
            let mut st = self.st();
            st.root_back = show;
            st.root_back_cb = callback;
        }
        self.relayout();
    }
    /// The pane floats over the main column as a side panel: a line down its left edge, and at its root a ✕ (or
    /// Escape) that calls `close`.
    pub fn set_overlay(&self, close: PaneCallback) {
        self.st().overlay = true;
        self.set_root_back(true, Some(close));
    }
    /// Lines down the pane's left and right edges, where it meets the next column.
    pub fn set_edges(&self, left: bool, right: bool) {
        {
            let mut st = self.st();
            if st.edge_left == left && st.edge_right == right {
                return;
            }
            st.edge_left = left;
            st.edge_right = right;
        }
        self.repaint();
    }
    /// A detachable root screen gets a header button, rightmost, that calls `on_move` (which must post, not move the
    /// screen inside the click).
    pub fn set_move_button(&self, glyph: char, tip: &str, on_move: PaneCallback) {
        {
            let mut st = self.st();
            st.move_glyph = glyph;
            st.move_tip = tip.to_string();
            st.move_cb = Some(on_move);
        }
        self.header_changed();
    }
    /// The pane fills a window of its own, which it titles after its screen's header title.
    pub fn set_titles_window(&self) {
        self.st().titles_window = true;
        self.header_changed();
    }
    /// The row the sidebar highlights: the detail pane's root screen id.
    pub fn set_selected_id(&self, id: Option<&str>) {
        {
            let mut st = self.st();
            if st.selected_id.as_deref() == id {
                return;
            }
            st.selected_id = id.map(str::to_string);
        }
        self.relayout();
    }
    pub fn selected_id(&self) -> Option<String> {
        self.0.st.borrow().selected_id.clone()
    }

    // MARK: - Tooltip

    fn tool_info(&self, flags: TOOLTIP_FLAGS) -> TTTOOLINFOW {
        TTTOOLINFOW {
            // TTTOOLINFOW_V2_SIZE: without lpReserved, as the C passes it.
            cbSize: std::mem::offset_of!(TTTOOLINFOW, lpReserved) as u32,
            uFlags: flags,
            hwnd: self.hwnd(),
            uId: 1,
            ..Default::default()
        }
    }
    fn hide_tip(&self) {
        let tip = {
            let mut st = self.st();
            if st.tip_item.take().is_none() {
                return;
            }
            st.tip
        };
        let ti = self.tool_info(Default::default());
        // SAFETY: ti lives for the call.
        unsafe {
            SendMessageW(tip, TTM_TRACKACTIVATE, Some(WPARAM(0)), Some(LPARAM(&ti as *const _ as isize)));
        }
    }
    /// Shows the hovered control's tip under it, or hides the tooltip when it has none.
    fn update_tip(&self) {
        let margin = self.margin();
        let content = self.content_rect();
        let (target, tip, at) = {
            let st = self.0.st.borrow();
            let doc = self.0.doc.borrow();
            match st.hover_button {
                Hit::Button(i) if i < st.header.buttons.len() => {
                    let r = st.button_rects[i];
                    (Some(TipTarget::Header(i)), st.header.buttons[i].tip.clone(), POINT { x: r.left, y: r.bottom + px(4) })
                }
                _ => match doc.hover.and_then(|h| doc.item(h).map(|it| (h, it))) {
                    Some((h, it)) => (
                        Some(TipTarget::Item(h)),
                        it.tip.clone(),
                        POINT { x: it.rc.left + margin - st.scroll_x, y: it.rc.bottom + content.top - st.scroll_y + px(4) },
                    ),
                    None => (None, None, POINT::default()),
                },
            }
        };
        let Some(tip) = tip else {
            self.hide_tip();
            return;
        };
        if self.0.st.borrow().tip_item == target {
            return;
        }
        let hwnd = self.hwnd();
        let mut ti = self.tool_info(TTF_TRACK | TTF_ABSOLUTE | TTF_TRANSPARENT);
        let mut tip_hwnd = self.0.st.borrow().tip;
        if tip_hwnd.is_invalid() {
            // SAFETY: a tooltip owned by the pane, destroyed with it.
            tip_hwnd = unsafe {
                CreateWindowExW(
                    WS_EX_TOPMOST,
                    TOOLTIPS_CLASSW,
                    None,
                    WS_POPUP | WINDOW_STYLE(TTS_NOPREFIX | TTS_ALWAYSTIP),
                    0,
                    0,
                    0,
                    0,
                    Some(hwnd),
                    None,
                    Some(hinstance()),
                    None,
                )
                .unwrap_or_default()
            };
            theme_apply_control(tip_hwnd);
            let mut empty = [0u16; 1];
            ti.lpszText = windows::core::PWSTR(empty.as_mut_ptr());
            // SAFETY: ti and its text live for the calls.
            unsafe {
                SendMessageW(tip_hwnd, TTM_ADDTOOLW, Some(WPARAM(0)), Some(LPARAM(&ti as *const _ as isize)));
                SendMessageW(tip_hwnd, TTM_SETMAXTIPWIDTH, Some(WPARAM(0)), Some(LPARAM(px(360) as isize)));
            }
            self.st().tip = tip_hwnd;
        }
        self.st().tip_item = target;
        let mut text = utf8_to_wide(&tip);
        ti.lpszText = windows::core::PWSTR(text.as_mut_ptr());
        let at = client_to_screen(hwnd, at);
        let pos = (at.x as u16 as u32 | ((at.y as u16 as u32) << 16)) as isize;
        // SAFETY: ti and its text live for the calls.
        unsafe {
            SendMessageW(tip_hwnd, TTM_UPDATETIPTEXTW, Some(WPARAM(0)), Some(LPARAM(&ti as *const _ as isize)));
            SendMessageW(tip_hwnd, TTM_TRACKPOSITION, Some(WPARAM(0)), Some(LPARAM(pos)));
            SendMessageW(tip_hwnd, TTM_TRACKACTIVATE, Some(WPARAM(1)), Some(LPARAM(&ti as *const _ as isize)));
        }
    }

    // MARK: - Layout and paint

    fn shows_back(st: &State) -> bool {
        st.stack.len() > 1 || st.root_back
    }
    /// Asks the top screen for its header again (and titles the window it fills); a busy screen is asked at the next
    /// paint.
    fn refresh_header(&self) {
        let s = self.top();
        let mut info = HeaderInfo::default();
        if let Some(s) = &s
            && s.with(|s, cx| s.header(cx, &mut info)).is_none()
        {
            self.st().header_stale = true;
            return;
        }
        info.buttons.truncate(HEADER_BUTTONS);
        let retitle = {
            let mut st = self.st();
            st.header_stale = false;
            let detachable = s.as_ref().is_some_and(|s| s.flags().detachable);
            if st.move_cb.is_some() && st.stack.len() == 1 && detachable && info.buttons.len() < HEADER_BUTTONS {
                info.buttons.push(HeaderButton {
                    glyph: st.move_glyph,
                    action: ACTION_MOVE_WINDOW,
                    enabled: true,
                    tip: Some(st.move_tip.clone()),
                    ..Default::default()
                });
            }
            let retitle = st.titles_window && !info.title.is_empty() && st.window_title.as_deref() != Some(&info.title);
            if retitle {
                st.window_title = Some(info.title.clone());
            }
            let back = Self::shows_back(&st);
            let has_header = s.is_some() && (!info.title.is_empty() || !info.buttons.is_empty() || (back && !self.0.sidebar));
            // `px-[18px] py-2.5` around a 15px title (22px line) and a 13px subtitle (18px line), or 30px buttons,
            // plus the border.
            // A large title is 20px (28px line) over the subtitle.
            let content = if info.large && !info.subtitle.is_empty() {
                px(46)
            } else if !info.subtitle.is_empty() {
                px(40)
            } else if !info.buttons.is_empty() || back {
                px(32)
            } else {
                px(22)
            };
            st.header_h = if has_header { content + px(20) + 1 } else { 0 };
            let title = retitle.then(|| info.title.clone());
            st.header = info;
            title.map(|t| (t, st.hwnd))
        };
        if let Some((title, hwnd)) = retitle {
            // SAFETY: a plain query.
            set_window_text(unsafe { GetAncestor(hwnd, GA_ROOT) }, &format!("{title} \u{b7} Briareus"));
        }
    }

    fn layout_if_needed(&self) {
        if !self.0.st.borrow().dirty {
            return;
        }
        let s = self.top();
        // Its callback is running (a modal dialog it opened paints the pane): the layout waits for it.
        if s.as_ref().is_some_and(ScreenRef::is_busy) {
            return;
        }
        self.st().dirty = false;
        // The carried item is laid out again, perhaps elsewhere: it goes back.
        if self.0.st.borrow().carrying {
            let at = self.0.st.borrow().carry_at;
            self.end_carry(at, DragPhase::Cancel);
        }
        self.refresh_header();
        let rc = self.client();
        let width = rc.right - rc.left;
        let footer_h = s.as_ref().map_or(0, |s| ask(s, 0, |s, cx| s.footer_height(cx, width)));
        self.st().footer_h = footer_h;
        let was_bottom = self.scroll_y() >= SCROLL_BOTTOM || self.at_bottom();
        let mut content_width = (width - 2 * self.margin()).max(px(120));
        self.hide_tip(); // the items move; the next mouse move shows it again
        self.lay_out_doc(s.as_ref(), content_width, None);
        // Overflowing sidebar rows reserve 10px for the scrollbar; a fixed band keeps the full width.
        if self.0.sidebar && self.max_scroll() > 0 {
            content_width -= px(10);
            self.lay_out_doc(s.as_ref(), content_width, Some(content_width + px(10)));
        }
        let pending = self.st().pending_scroll.take();
        if let Some(scroll) = pending {
            if let Ok(mut doc) = self.0.doc.try_borrow_mut() {
                doc.set_sticky_scroll(scroll.sticky);
                doc.restore_region_scrolls(&scroll.regions);
            }
            let mut st = self.st();
            st.scroll_x = scroll.x.max(0);
            st.scroll_y = scroll.y.max(0);
        }
        let m = self.max_scroll();
        let doc_width = self.with_doc(|d| d.content_width);
        {
            let mut st = self.st();
            if (!st.finding && st.stick_bottom && was_bottom) || st.scroll_y >= SCROLL_BOTTOM {
                st.scroll_y = m;
            }
            st.scroll_y = st.scroll_y.min(m).max(0);
            let max_x = (doc_width - content_width).max(0);
            st.scroll_x = st.scroll_x.min(max_x);
        }
        let content = self.content_rect();
        let sy = self.scroll_y();
        if let Ok(mut doc) = self.0.doc.try_borrow_mut() {
            doc.set_view(sy, content.bottom - content.top);
        }
        if let Some(s) = &s {
            let fr = RECT { left: rc.left, top: content.bottom, right: rc.right, bottom: rc.bottom };
            let bottom = self.at_bottom();
            tell(s, move |s, cx| {
                s.footer_layout(cx, &fr);
                s.place(cx, &content, sy);
                s.scrolled(cx, bottom);
            });
        }
        self.find_layout();
        self.find_status();
    }
    /// One layout pass: the doc is taken out of the pane while the screen writes it, so the screen may call the pane.
    fn lay_out_doc(&self, s: Option<&ScreenRef>, width: i32, full_width: Option<i32>) {
        let Ok(mut slot) = self.0.doc.try_borrow_mut() else { return };
        let mut doc = std::mem::take(&mut *slot);
        drop(slot);
        doc.begin(width);
        if let Some(full) = full_width {
            doc.full_width = full;
        }
        if let Some(s) = s {
            self.0.laying_out.set(true);
            s.with(|s, cx| s.layout(cx, &mut doc));
            self.0.laying_out.set(false);
        }
        doc.end();
        let height = doc.height();
        if let Ok(mut slot) = self.0.doc.try_borrow_mut() {
            *slot = doc;
        }
        self.st().content_height = height;
    }

    fn header_button_width(b: &HeaderButton, labels: bool) -> i32 {
        if b.label.is_empty() || !labels {
            return px(32);
        }
        px(10) * 2 + text_width(&b.label, FontId::Footnote) + 2
    }
    /// A `.btn-icon`: a 32px square with a border, as the dashboard's ☰ ＋ ⓘ and ⟳.
    fn paint_icon_button(cv: &mut Canvas, rc: &RECT, hovered: bool) {
        let t = theme();
        cv.fill_round_rect(rc, px(8), t.raise, if hovered { t.accent_dim } else { t.line });
    }
    fn paint_header(&self, cv: &mut Canvas, rc: &RECT) {
        let t = theme();
        let bg = self.bg();
        let mut st = self.st();
        if st.header_h == 0 {
            return;
        }
        let hr = RECT { left: rc.left, top: rc.top, right: rc.right, bottom: rc.top + st.header_h };
        cv.fill_rect(&hr, bg);
        cv.draw_line(hr.left, hr.bottom - 1, hr.right, hr.bottom - 1, t.line);
        let mut x = px(18);
        let size = px(32);
        let cy = hr.top + (st.header_h - 1) / 2;
        st.back_rect = RECT::default();
        if Self::shows_back(&st) {
            let br = RECT { left: x, top: cy - size / 2, right: x + size, bottom: cy + size / 2 };
            st.back_rect = br;
            Self::paint_icon_button(cv, &br, st.hover_button == Hit::Back);
            if st.overlay && st.stack.len() <= 1 {
                cv.draw_glyph('\u{E711}', &br, FontId::IconSmall, t.ink); // ✕ closes the side panel
            } else {
                let mut b = br;
                cv.draw_text("\u{2039}", &mut b, FontId::Body, t.ink, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            }
            x += size + px(8);
        }
        let mut right = hr.right - px(18);
        // The dashboard's `.btn` pills, 8px apart; when they would leave the title no room at all, they fall back to
        // icons.
        let labelled_w: i32 = st.header.buttons.iter().map(|b| Self::header_button_width(b, true) + px(8)).sum();
        let labels = labelled_w <= right - x - px(120);
        for i in (0..st.header.buttons.len()).rev() {
            let b = st.header.buttons[i].clone();
            let pill = !b.label.is_empty() && labels;
            let bw = Self::header_button_width(&b, labels);
            // Labelled and icon buttons share one height and the 8px radius.
            let bh = size;
            let br = RECT { left: right - bw, top: cy - bh / 2, right, bottom: cy + bh / 2 };
            st.button_rects[i] = br;
            let hovered = st.hover_button == Hit::Button(i) && b.enabled;
            let mut border = if hovered { if b.destructive { t.danger } else { t.accent_dim } } else { t.line };
            let mut text = if !b.enabled {
                t.muted
            } else if hovered && b.destructive {
                t.danger
            } else {
                t.ink
            };
            let mut fill = t.raise;
            if b.prominent && b.enabled {
                fill = if hovered { blend(t.accent, t.white, 0.9) } else { t.accent };
                border = fill;
                text = t.on_accent;
            }
            if pill {
                cv.fill_round_rect(&br, px(8), fill, border);
                let mut tr = RECT { left: br.left + px(10), top: br.top, right: br.right - px(10) + 2, bottom: br.bottom };
                cv.draw_text(&b.label, &mut tr, FontId::Footnote, text, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
            } else {
                cv.fill_round_rect(&br, px(8), fill, border);
                cv.draw_glyph(b.glyph, &br, FontId::IconSmall, text);
            }
            right -= bw + px(8);
        }
        // A project's header: its folder icon, then the name at 20px.
        let (title_font, th) = if st.header.large { (FontId::Title2, px(28)) } else { (FontId::Headline, px(22)) };
        if st.header.icon != '\0' {
            let g = RECT { left: x, top: hr.top, right: x + px(22), bottom: hr.bottom - 1 };
            cv.draw_glyph(st.header.icon, &g, FontId::IconLarge, t.muted);
            x += px(22) + px(12);
        }
        let tr = RECT { left: x, top: hr.top, right: right - px(8), bottom: hr.bottom - 1 };
        st.title_action_rect = RECT::default();
        // `#btn-edit-title`: a ✎ right after the title, 13px muted, ink on hover.
        let pencil_w = if st.header.title_action != 0 { px(8) + text_width("\u{270E}", FontId::Footnote) + px(8) } else { 0 };
        let title = st.header.title.clone();
        if !st.header.subtitle.is_empty() {
            let sh = px(18);
            let top = cy - (th + sh) / 2;
            let mut t1 = RECT { left: tr.left, top, right: tr.right - pencil_w, bottom: top + th };
            let t1_full = t1;
            cv.draw_text(&title, &mut t1, title_font, t.ink, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
            if pencil_w != 0 {
                let tw = text_width(&title, title_font);
                let px_ = t1_full.left + tw.min(t1_full.right - t1_full.left);
                let mut pr = RECT { left: px_ + px(2), top, right: px_ + pencil_w, bottom: top + th };
                st.title_action_rect = pr;
                let color = if st.hover_button == Hit::TitleAction { t.ink } else { t.muted };
                cv.draw_text("\u{270E}", &mut pr, FontId::Footnote, color, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            }
            let mut t2 = RECT { left: tr.left, top: top + th, right: tr.right, bottom: top + th + sh };
            if !st.header.status.is_empty() {
                cv.draw_status_dot(t2.left + px(4), (t2.top + t2.bottom) / 2, &st.header.status);
                t2.left += px(13);
            }
            let subtitle = st.header.subtitle.clone();
            cv.draw_text(&subtitle, &mut t2, FontId::Footnote, t.muted, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
        } else {
            let mut tr = tr;
            cv.draw_text(&title, &mut tr, title_font, t.ink, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
        }
    }

    fn scrollbar_rect(&self) -> RECT {
        let mut rc = self.content_rect();
        let margin = self.margin();
        let doc = self.0.doc.borrow();
        rc.top += doc.pin_bottom;
        if rc.top > rc.bottom {
            rc.top = rc.bottom;
        }
        if !self.0.sidebar && doc.scroll_width < doc.width {
            rc.right = margin + doc.scroll_width;
        }
        rc
    }
    fn paint_scrollbar(&self, cv: &mut Canvas) {
        // `::-webkit-scrollbar { width: 10px }` with the palette's thumb and no track.
        let m = self.max_scroll();
        self.st().thumb_rect = RECT::default();
        if m <= 0 {
            return;
        }
        let content = self.scrollbar_rect();
        let track = content.bottom - content.top;
        if track <= 0 {
            return;
        }
        let visible = track;
        let total = visible + m;
        let mut thumb = if total > 0 { track * visible / total } else { track };
        let min_thumb = if track < px(56) { (track + 1) / 2 } else { px(28) };
        thumb = thumb.max(min_thumb);
        let mut st = self.st();
        let y = content.top + (track - thumb) * st.scroll_y / m;
        let r = RECT { left: content.right - px(10), top: y, right: content.right, bottom: y + thumb };
        st.thumb_rect = r;
        let t = theme();
        let c = if st.dragging_thumb { blend(t.ink, t.thumb, 0.15) } else { t.thumb };
        cv.fill_round_rect(&r, px(6), c, c);
    }
    /// The sideways bar along the content's bottom while it is wider than the pane, as the dashboard's board has.
    fn paint_hscrollbar(&self, cv: &mut Canvas, content: &RECT) {
        let m = self.max_scroll_x();
        self.st().hthumb_rect = RECT::default();
        if m <= 0 {
            return;
        }
        let margin = self.margin();
        let left = content.left + margin;
        let track = content.right - margin - left;
        let total = self.with_doc(|d| d.content_width);
        let thumb = (if total > 0 { track * (total - m) / total } else { track }).max(px(28));
        let mut st = self.st();
        let x = left + (track - thumb) * st.scroll_x / m;
        let r = RECT { left: x, top: content.bottom - px(10), right: x + thumb, bottom: content.bottom - px(2) };
        st.hthumb_rect = r;
        let t = theme();
        let c = if st.dragging_hthumb { blend(t.ink, t.thumb, 0.15) } else { t.thumb };
        cv.fill_round_rect(&r, px(4), c, c);
    }

    fn paint(&self) {
        let rc = self.client();
        if rc.right - rc.left <= 0 || rc.bottom - rc.top <= 0 {
            return;
        }
        // Taken out for the frame, as a footer's painter is a screen callback.
        let cv = self.0.canvas.borrow_mut().take();
        let mut cv = match cv {
            Some(cv) => cv,
            None if !self.0.canvas_made.get() => {
                self.0.canvas_made.set(true);
                let mut cv = Canvas::for_window(self.hwnd());
                cv.resize(rc.right - rc.left, rc.bottom - rc.top);
                cv
            }
            // A paint inside this paint (a footer's modal): the frame in progress covers it.
            None => return,
        };
        if cv.begin() {
            self.paint_frame(&mut cv, &rc);
            cv.end();
        }
        if self.registered() {
            *self.0.canvas.borrow_mut() = Some(cv);
        }
    }
    fn paint_frame(&self, cv: &mut Canvas, rc: &RECT) {
        let (stale, dirty) = {
            let st = self.0.st.borrow();
            (st.header_stale, st.dirty)
        };
        if stale && !dirty {
            // Changed from inside the screen's own callback: asked now.
            let height = self.0.st.borrow().header_h;
            self.refresh_header();
            if self.0.st.borrow().header_h != height {
                self.st().dirty = true;
            }
        }
        self.layout_if_needed();
        let t = theme();
        let s = self.top();
        let content = self.content_rect();
        let footer_h = self.0.st.borrow().footer_h;
        let fr = RECT { left: rc.left, top: content.bottom, right: rc.right, bottom: rc.bottom };
        // A busy screen cannot paint its footer: its callback is still running (a menu or dialog it opened, whose
        // loop paints the pane). The window keeps the footer that screen last painted there rather than losing it to
        // the background until the callback returns.
        let keep_footer = footer_h > 0
            && s.as_ref().is_some_and(|s| {
                let st = self.0.st.borrow();
                s.is_busy() && st.footer_painted.as_ref().is_some_and(|(w, r)| *r == fr && w.upgrade().as_ref() == Some(s))
            });
        if keep_footer {
            cv.keep(&fr);
        }
        cv.fill_rect(rc, self.bg());
        let margin = self.margin();
        let (sx, sy, carrying, carry_at, carry_grab) = {
            let st = self.0.st.borrow();
            (st.scroll_x, st.scroll_y, st.carrying, st.carry_at, st.carry_grab)
        };
        // Content, clipped.
        cv.clip(&content);
        cv.offset(margin, content.top);
        let local_clip =
            RECT { left: content.left - margin, top: 0, right: content.right - margin, bottom: content.bottom - content.top };
        if let Ok(doc) = self.0.doc.try_borrow() {
            doc.paint(cv, sx, sy, &local_clip);
            if carrying {
                doc.paint_dragged(cv, carry_at.x - carry_grab.x - margin, carry_at.y - carry_grab.y - content.top);
            }
        }
        cv.offset(0, 0);
        cv.unclip();
        self.paint_scrollbar(cv);
        self.paint_hscrollbar(cv, &content);
        let has_items = self.with_doc(|d| d.count() > 0);
        let bottom_button = self.0.st.borrow().show_bottom_button && !self.at_bottom() && has_items;
        if bottom_button {
            let size = px(32);
            let mid = (content.left + content.right) / 2;
            let b = RECT { left: mid - size / 2, top: content.bottom - size - px(10), right: mid + size / 2, bottom: content.bottom - px(10) };
            let hovered = {
                let mut st = self.st();
                st.bottom_button_rect = b;
                st.hover_button == Hit::Bottom
            };
            cv.fill_round_rect(&b, px(8), t.raise, if hovered { t.accent_dim } else { t.line });
            cv.draw_glyph('\u{E74B}', &b, FontId::IconSmall, t.ink);
        } else {
            self.st().bottom_button_rect = RECT::default();
        }
        if !keep_footer {
            let painted = s
                .as_ref()
                .filter(|_| footer_h > 0)
                .and_then(|s| s.with(|s, cx| s.footer_paint(cx, cv, &fr)).map(|()| (s.downgrade(), fr)));
            self.st().footer_painted = painted;
        }
        self.paint_header(cv, rc);
        let (overlay, edge_left, edge_right) = {
            let st = self.0.st.borrow();
            (st.overlay, st.edge_left, st.edge_right)
        };
        if overlay || edge_left {
            cv.draw_line(rc.left, rc.top, rc.left, rc.bottom, t.line);
        }
        if edge_right {
            cv.draw_line(rc.right - 1, rc.top, rc.right - 1, rc.bottom, t.line);
        }
    }

    // MARK: - Find in the page

    fn find_controls(&self) -> [HWND; 5] {
        let st = self.0.st.borrow();
        [st.find_edit, st.find_status, st.find_prev, st.find_next, st.find_close]
    }
    fn find_status(&self) {
        let (finding, status_hwnd, prev, next, edit) = {
            let st = self.0.st.borrow();
            (st.finding, st.find_status, st.find_prev, st.find_next, st.find_edit)
        };
        if !finding {
            return;
        }
        let (status, matches) = self.with_doc(|d| {
            let status = if d.query.is_empty() {
                "Find".to_string()
            } else if d.matches.is_empty() {
                "No matches".to_string()
            } else {
                format!("{} / {}", d.match_current + 1, d.matches.len())
            };
            (status, d.matches.len())
        });
        set_window_text(status_hwnd, &status);
        if matches == 0 {
            // A disabled focused button would leave nothing focused and the find keys dead.
            // SAFETY: a plain query.
            let f = unsafe { GetFocus() };
            if f == prev || f == next {
                set_focus(edit);
            }
        }
        // SAFETY: enabling our own controls.
        unsafe {
            let _ = EnableWindow(prev, matches != 0);
            let _ = EnableWindow(next, matches != 0);
        }
    }
    fn find_layout(&self) {
        if !self.0.st.borrow().finding {
            return;
        }
        let rc = self.client();
        let mut x = px(10);
        let y = self.0.st.borrow().header_h + px(6);
        let h = px(28);
        let edit_w = (rc.right - px(270)).max(px(40));
        let widths = [edit_w, px(82), px(64), px(46), px(46)];
        let font = theme::font(FontId::Footnote);
        for (control, width) in self.find_controls().into_iter().zip(widths) {
            let r = RECT { left: x, top: y, right: x + width, bottom: y + h };
            // SAFETY: a font the theme keeps for the controls' lifetime.
            unsafe {
                SendMessageW(control, WM_SETFONT, Some(WPARAM(font.0 as usize)), Some(LPARAM(0)));
            }
            pane_place_control(control, &r);
            x += width + px(4);
        }
    }
    fn find_reveal(&self) {
        let hit = self.with_doc(Doc::search_rect);
        if let Some(hit) = hit {
            let view = self.content_rect();
            self.set_scroll(hit.top - (view.bottom - view.top) / 3);
            let sx = self.scroll_x();
            if hit.left < sx || hit.right > sx + self.content_width() {
                self.set_scroll_x(hit.left - px(16));
            }
        }
        self.find_status();
        self.repaint();
    }
    fn find_hide(&self, restore_focus: bool) {
        if !self.0.st.borrow().finding {
            return;
        }
        let bottom = self.at_bottom();
        let (edit, ret, hwnd) = {
            let mut st = self.st();
            if bottom {
                st.scroll_y -= px(40);
            }
            st.finding = false;
            (st.find_edit, std::mem::take(&mut st.find_return), st.hwnd)
        };
        for control in self.find_controls() {
            show_window(control, SW_HIDE);
        }
        if let Ok(mut doc) = self.0.doc.try_borrow_mut() {
            doc.search(None);
        }
        set_window_text(edit, "");
        if restore_focus {
            set_focus(if is_window(ret) && is_child(hwnd, ret) { ret } else { hwnd });
        }
        self.relayout();
    }
    fn find_control(&self, kind: PCWSTR, text: PCWSTR, style: WINDOW_STYLE, id: i32) -> HWND {
        // SAFETY: a child control of the pane, destroyed with its window.
        let h = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                kind,
                text,
                WS_CHILD | style,
                0,
                0,
                10,
                10,
                Some(self.hwnd()),
                Some(HMENU(id as isize as *mut _)),
                Some(hinstance()),
                None,
            )
            .unwrap_or_default()
        };
        theme_apply_control(h);
        h
    }
    fn find_open(&self) {
        if self.0.st.borrow().find_edit.is_invalid() {
            let edit = self.find_control(w!("EDIT"), w!(""), WS_TABSTOP | WINDOW_STYLE(ES_AUTOHSCROLL as u32), ID_FIND_EDIT);
            let cue = w!("Find in conversation");
            // SAFETY: the cue text is static.
            unsafe {
                SendMessageW(edit, EM_SETCUEBANNER, Some(WPARAM(1)), Some(LPARAM(cue.as_ptr() as isize)));
            }
            let status = self.find_control(w!("STATIC"), w!(""), WINDOW_STYLE(SS_CENTER.0 | SS_CENTERIMAGE.0), 0);
            let prev = self.find_control(w!("BUTTON"), w!("Previous"), WS_TABSTOP, ID_FIND_PREV);
            let next = self.find_control(w!("BUTTON"), w!("Next"), WS_TABSTOP, ID_FIND_NEXT);
            let close = self.find_control(w!("BUTTON"), w!("Close"), WS_TABSTOP, ID_FIND_CLOSE);
            let mut st = self.st();
            st.find_edit = edit;
            st.find_status = status;
            st.find_prev = prev;
            st.find_next = next;
            st.find_close = close;
        }
        if !self.0.st.borrow().finding {
            // Keep the bottom in view as the find bar reduces the viewport height.
            let bottom = self.at_bottom();
            // SAFETY: a plain query.
            let focus = unsafe { GetFocus() };
            {
                let mut st = self.st();
                if bottom {
                    st.scroll_y += px(40);
                }
                st.find_return = focus;
                st.finding = true;
            }
            self.relayout();
            self.layout_if_needed();
        }
        let edit = self.0.st.borrow().find_edit;
        set_focus(edit);
        // SAFETY: selecting the edit's text.
        unsafe {
            SendMessageW(edit, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
        }
    }
    fn find_step(&self, backward: bool) {
        self.layout_if_needed();
        if let Ok(mut doc) = self.0.doc.try_borrow_mut() {
            doc.search_step(backward);
        }
        self.find_reveal();
    }
    fn find_command(&self, control: HWND, code: u32) -> bool {
        let (finding, edit, prev, next, close) = {
            let st = self.0.st.borrow();
            (st.finding, st.find_edit, st.find_prev, st.find_next, st.find_close)
        };
        if !finding || control.is_invalid() {
            return false;
        }
        if control == edit {
            if code == EN_CHANGE {
                self.layout_if_needed();
                // SAFETY: reading our own edit's text into a buffer of its length.
                let text = unsafe {
                    let n = GetWindowTextLengthW(control).max(0) as usize;
                    let mut w = vec![0u16; n + 1];
                    GetWindowTextW(control, &mut w);
                    wide_to_utf8(&w)
                };
                if let Ok(mut doc) = self.0.doc.try_borrow_mut() {
                    doc.search(Some(&text));
                }
                self.find_reveal();
            }
            return true;
        }
        if code != BN_CLICKED {
            return false;
        }
        if control == close {
            self.find_hide(true);
            return true;
        }
        if control == prev || control == next {
            self.find_step(control == prev);
            return true;
        }
        false
    }
    /// Find's keys for this pane; `None` when the pane does not take them, so the next pane is asked.
    fn find_key(&self, vk: usize, focus: HWND, ctrl: bool, shift: bool) -> Option<bool> {
        let searchable = self.top().is_some_and(|s| s.flags().searchable);
        let hwnd = self.hwnd();
        if !searchable || (focus != hwnd && !is_child(hwnd, focus)) {
            return None;
        }
        if ctrl && !shift && vk == 'F' as usize {
            self.find_open();
            return Some(true);
        }
        let (finding, edit, prev, next, close) = {
            let st = self.0.st.borrow();
            (st.finding, st.find_edit, st.find_prev, st.find_next, st.find_close)
        };
        if !finding {
            return Some(false);
        }
        let is = |k: windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY| vk == k.0 as usize;
        if !ctrl && (is(VK_ESCAPE) || (is(VK_RETURN) && focus == close)) {
            self.find_hide(true);
            return Some(true);
        }
        let find_enter = is(VK_RETURN) && (focus == edit || focus == prev || focus == next);
        if !ctrl && (is(VK_F3) || find_enter) {
            self.find_step(shift || (find_enter && focus == prev));
            return Some(true);
        }
        if ctrl && vk == 'A' as usize && focus == edit {
            // SAFETY: selecting the edit's text.
            unsafe {
                SendMessageW(focus, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
            }
            return Some(true);
        }
        let controls = [edit, prev, next, close];
        if !ctrl
            && is(VK_TAB)
            && let Some(mut j) = controls.iter().position(|&c| c == focus)
        {
            loop {
                j = (j + if shift { 3 } else { 1 }) % 4;
                // SAFETY: a plain query.
                if unsafe { IsWindowEnabled(controls[j]) }.as_bool() {
                    break;
                }
            }
            set_focus(controls[j]);
            return Some(true);
        }
        None
    }

    // MARK: - Mouse

    pub(crate) fn to_content(&self, x: i32, y: i32) -> POINT {
        let content = self.content_rect();
        let st = self.0.st.borrow();
        POINT { x: x - self.margin() + st.scroll_x, y: y - content.top + st.scroll_y }
    }
    fn header_hit(&self, x: i32, y: i32) -> Hit {
        let st = self.0.st.borrow();
        if Self::shows_back(&st) && in_rect(&st.back_rect, x, y) {
            return Hit::Back;
        }
        if st.header.title_action != 0 && in_rect(&st.title_action_rect, x, y) {
            return Hit::TitleAction;
        }
        if let Some(i) = (0..st.header.buttons.len()).find(|&i| in_rect(&st.button_rects[i], x, y)) {
            return Hit::Button(i);
        }
        if st.show_bottom_button && in_rect(&st.bottom_button_rect, x, y) {
            return Hit::Bottom;
        }
        Hit::None
    }
    fn doc_hit(&self, c: POINT) -> Option<usize> {
        self.with_doc(|d| d.hit(c.x, c.y))
    }

    // MARK: - Text selection

    /// The text position under a client point.
    fn position_at(&self, x: i32, y: i32) -> Option<DocPos> {
        let c = self.to_content(x, y);
        self.with_doc(|d| d.position_at(c.x, c.y))
    }
    fn copy_selection(&self) {
        if let Some(text) = self.with_doc(Doc::selection_text) {
            copy_to_clipboard(self.hwnd(), &text);
        }
    }
    fn select_all(&self) {
        if let Ok(mut doc) = self.0.doc.try_borrow_mut() {
            doc.select_all();
        }
        invalidate(self.hwnd());
    }
    fn clear_selection(&self) {
        let Ok(mut doc) = self.0.doc.try_borrow_mut() else { return };
        if !doc.has_selection() && !doc.selecting {
            return;
        }
        doc.clear_selection();
        drop(doc);
        invalidate(self.hwnd());
    }
    /// Moves the selection's end to the mouse; past the content's edges the view scrolls, on a timer while the mouse
    /// stays there.
    fn drag_selection(&self, x: i32, mut y: i32) {
        let content = self.content_rect();
        let outside = y < content.top || y >= content.bottom;
        if y < content.top {
            self.set_scroll(self.scroll_y() - px(24));
            y = content.top;
        } else if y >= content.bottom {
            self.set_scroll(self.scroll_y() + px(24));
            y = content.bottom - 1;
        }
        let hwnd = self.hwnd();
        if outside {
            set_timer(hwnd, TIMER_AUTOSCROLL, 60);
        } else {
            kill_timer(hwnd, TIMER_AUTOSCROLL);
        }
        if let Some(pos) = self.position_at(x, y)
            && let Ok(mut doc) = self.0.doc.try_borrow_mut()
            && doc.sel_focus != Some(pos)
        {
            doc.sel_focus = Some(pos);
            drop(doc);
            invalidate(hwnd);
        }
    }
    fn end_selection(&self) {
        let hwnd = self.hwnd();
        if let Ok(mut doc) = self.0.doc.try_borrow_mut() {
            doc.selecting = false;
        }
        kill_timer(hwnd, TIMER_AUTOSCROLL);
        release_capture_of(hwnd);
        if let Ok(mut doc) = self.0.doc.try_borrow_mut()
            && !doc.has_selection()
        {
            doc.clear_selection();
        }
        invalidate(hwnd);
    }
    /// The copy menu on a right click over text or a selection; false when there is neither.
    fn context_menu(&self, x: i32, y: i32) -> bool {
        let c = self.to_content(x, y);
        let (text_item, has_sel) = self.with_doc(|d| (d.text_item_at(c.x, c.y), d.has_selection()));
        if !has_sel && text_item.is_none() {
            return false;
        }
        let hwnd = self.hwnd();
        let sp = client_to_screen(hwnd, POINT { x, y });
        // SAFETY: a popup menu made, tracked and destroyed here; TrackPopupMenu's modal loop runs with no borrow held.
        let chosen = unsafe {
            let Ok(menu) = CreatePopupMenu() else { return true };
            let copy_flags = if has_sel { MF_STRING } else { MF_STRING | MF_GRAYED };
            let _ = AppendMenuW(menu, copy_flags, MENU_COPY, w!("Copy\tCtrl+C"));
            if text_item.is_some() {
                let _ = AppendMenuW(menu, MF_STRING, MENU_COPY_TEXT, w!("Copy text"));
            }
            let _ = AppendMenuW(menu, MF_STRING, MENU_SELECT_ALL, w!("Select all\tCtrl+A"));
            let chosen = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_LEFTALIGN | TPM_TOPALIGN, sp.x, sp.y, None, hwnd, None);
            let _ = DestroyMenu(menu);
            chosen.0 as usize
        };
        match chosen {
            MENU_COPY => self.copy_selection(),
            MENU_COPY_TEXT => {
                if let Some(t) = text_item.and_then(|i| self.with_doc(|d| d.item_plain_text(i))) {
                    copy_to_clipboard(hwnd, &t);
                }
            }
            MENU_SELECT_ALL => self.select_all(),
            _ => {}
        }
        true
    }

    // MARK: - Carrying an item

    fn pressed_item(&self) -> Option<(i32, isize, bool, RECT)> {
        self.with_doc(|d| d.pressed.and_then(|i| d.item(i)).map(|it| (it.action, it.arg, it.drag, it.rc)))
    }
    /// The carried item follows the mouse; near the content's sides the view scrolls sideways, on a timer while it
    /// stays.
    fn carry_to(&self, x: i32, y: i32) {
        self.st().carry_at = POINT { x, y };
        let content = self.content_rect();
        let edge = px(48);
        let left = x < content.left + edge;
        let right = x >= content.right - edge;
        if left {
            self.set_scroll_x(self.scroll_x() - px(24));
        } else if right {
            self.set_scroll_x(self.scroll_x() + px(24));
        }
        let hwnd = self.hwnd();
        if left || right {
            set_timer(hwnd, TIMER_AUTOSCROLL, 60);
        } else {
            kill_timer(hwnd, TIMER_AUTOSCROLL);
        }
        if let (Some(s), Some((action, arg, _, _))) = (self.top(), self.pressed_item()) {
            let c = self.to_content(x, y);
            tell(&s, move |s, cx| s.drag(cx, action, arg, c, DragPhase::Move));
        }
        invalidate(hwnd);
    }
    /// Starts carrying the pressed item once the mouse has moved past the system's drag distance.
    fn carry_begins(&self, x: i32, y: i32) -> bool {
        let Some((_, _, drag, rc)) = self.pressed_item() else { return false };
        if !drag {
            return false;
        }
        let from = self.0.st.borrow().carry_from;
        // SAFETY: plain queries.
        let (dx, dy) = unsafe { (GetSystemMetrics(SM_CXDRAG), GetSystemMetrics(SM_CYDRAG)) };
        if (x - from.x).abs() <= dx && (y - from.y).abs() <= dy {
            return false;
        }
        let c = self.to_content(from.x, from.y);
        {
            let mut st = self.st();
            st.carry_grab = POINT { x: c.x - rc.left, y: c.y - rc.top };
            st.carrying = true;
        }
        self.hide_tip();
        if let Ok(mut doc) = self.0.doc.try_borrow_mut() {
            let pressed = doc.pressed;
            doc.drag(pressed);
        }
        true
    }
    /// Lets the carried item go: dropped where the mouse is, or put back.
    fn end_carry(&self, at: POINT, phase: DragPhase) {
        let (action, arg) = self.pressed_item().map_or((0, 0), |(a, g, _, _)| (a, g));
        let c = self.to_content(at.x, at.y);
        // Cleared before the capture is let go: its WM_CAPTURECHANGED must find nothing left to cancel.
        self.st().carrying = false;
        if let Ok(mut doc) = self.0.doc.try_borrow_mut() {
            doc.pressed = None;
            doc.drag(None);
        }
        let hwnd = self.hwnd();
        kill_timer(hwnd, TIMER_AUTOSCROLL);
        release_capture_of(hwnd);
        if let Some(s) = self.top()
            && action != 0
        {
            tell(&s, move |s, cx| s.drag(cx, action, arg, c, phase));
        }
        invalidate(hwnd);
    }
    /// Puts back an item with this action the mouse is carrying, at once.
    pub fn cancel_carry(&self, action: i32) {
        let carrying = self.0.st.borrow().carrying;
        if carrying && self.pressed_item().is_some_and(|it| it.0 == action) {
            let at = self.0.st.borrow().carry_at;
            self.end_carry(at, DragPhase::Cancel);
        }
    }

    fn mouse_move(&self, x: i32, y: i32, left_down: bool) {
        let hwnd = self.hwnd();
        if !self.0.st.borrow().tracking {
            let mut tme = TRACKMOUSEEVENT {
                cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: hwnd,
                dwHoverTime: 0,
            };
            // SAFETY: tme is valid for the call.
            unsafe {
                let _ = TrackMouseEvent(&mut tme);
            }
            self.st().tracking = true;
        }
        if self.with_doc(|d| d.selecting) {
            self.drag_selection(x, y);
            return;
        }
        // A press whose capture was lost (Alt+Tab, another window) never sees its button up: with the button no
        // longer held, it must not start a carry.
        let carrying = self.0.st.borrow().carrying;
        let pressed = self.with_doc(|d| d.pressed.is_some());
        if carrying || (pressed && left_down && self.carry_begins(x, y)) {
            self.carry_to(x, y);
            return;
        }
        let (footer, hthumb, region, thumb, drag_offset) = {
            let st = self.0.st.borrow();
            (st.dragging_footer, st.dragging_hthumb, st.dragging_region, st.dragging_thumb, st.drag_offset)
        };
        if footer {
            if let Some(s) = self.top() {
                tell(&s, move |s, cx| s.footer_drag(cx, POINT { x, y }));
            }
            return;
        }
        if hthumb {
            let content = self.content_rect();
            let margin = self.margin();
            let r = self.0.st.borrow().hthumb_rect;
            let track = content.right - content.left - 2 * margin;
            let thumb = r.right - r.left;
            if track - thumb > 0 {
                self.set_scroll_x((x - drag_offset - content.left - margin) * self.max_scroll_x() / (track - thumb));
            }
            return;
        }
        if let Some(r) = region {
            let c = self.to_content(x, y);
            if let Ok(mut doc) = self.0.doc.try_borrow_mut() {
                doc.region_drag(r, c.y - drag_offset);
            }
            invalidate(hwnd);
            return;
        }
        if thumb {
            let content = self.scrollbar_rect();
            let track = content.bottom - content.top;
            let r = self.0.st.borrow().thumb_rect;
            let thumb = r.bottom - r.top;
            let m = self.max_scroll();
            if track - thumb > 0 {
                self.set_scroll((y - drag_offset - content.top) * m / (track - thumb));
            }
            return;
        }
        let button = self.header_hit(x, y);
        let content = self.content_rect();
        let item = if button == Hit::None && in_rect(&content, x, y) { self.doc_hit(self.to_content(x, y)) } else { None };
        let hover_doc = self.with_doc(|d| d.hover);
        if button != self.0.st.borrow().hover_button || item != hover_doc {
            self.st().hover_button = button;
            if let Ok(mut doc) = self.0.doc.try_borrow_mut() {
                doc.hover = item;
            }
            invalidate(hwnd);
        }
        self.update_tip();
    }
    fn mouse_down(&self, x: i32, y: i32, right: bool) {
        let hwnd = self.hwnd();
        set_focus(hwnd);
        let (thumb_rect, hthumb_rect) = {
            let st = self.0.st.borrow();
            (st.thumb_rect, st.hthumb_rect)
        };
        if !right && in_rect(&thumb_rect, x, y) {
            {
                let mut st = self.st();
                st.dragging_thumb = true;
                st.drag_offset = y - thumb_rect.top;
            }
            capture(hwnd);
            invalidate(hwnd);
            return;
        }
        if !right && in_rect(&hthumb_rect, x, y) {
            {
                let mut st = self.st();
                st.dragging_hthumb = true;
                st.drag_offset = x - hthumb_rect.left;
            }
            capture(hwnd);
            invalidate(hwnd);
            return;
        }
        let button = self.header_hit(x, y);
        let content = self.content_rect();
        if !right && button == Hit::None && in_rect(&content, x, y) {
            let c = self.to_content(x, y);
            if let Some((region, thumb_top)) = self.with_doc(|d| d.region_thumb_at(c.x, c.y)) {
                self.hide_tip();
                {
                    let mut st = self.st();
                    st.dragging_region = Some(region);
                    st.drag_offset = c.y - thumb_top;
                }
                capture(hwnd);
                return;
            }
        }
        if button != Hit::None {
            self.st().pressed_button = Some(button);
            capture(hwnd);
            return;
        }
        if in_rect(&content, x, y) {
            let c = self.to_content(x, y);
            let item = self.doc_hit(c);
            if right {
                if self.context_menu(x, y) {
                    return;
                }
                if let Some(s) = self.top() {
                    let sp = client_to_screen(hwnd, POINT { x, y });
                    let (action, arg) = match item.and_then(|i| self.with_doc(|d| d.item(i).map(|it| (it.action, it.arg)))) {
                        Some(found) => found,
                        None => (0, item.map_or(-1, |i| i as isize)),
                    };
                    tell(&s, move |s, cx| s.context(cx, action, arg, sp));
                }
                return;
            }
            self.clear_selection();
            let Some(item) = item else {
                // Off any control, the press anchors a text selection that a drag extends.
                if let Some(pos) = self.position_at(x, y) {
                    if let Ok(mut doc) = self.0.doc.try_borrow_mut() {
                        doc.sel_anchor = Some(pos);
                        doc.sel_focus = Some(pos);
                        doc.selecting = true;
                    }
                    capture(hwnd);
                }
                return;
            };
            if let Ok(mut doc) = self.0.doc.try_borrow_mut() {
                doc.pressed = Some(item);
            }
            self.st().carry_from = POINT { x, y };
            capture(hwnd);
            invalidate(hwnd);
            return;
        }
        let footer_h = self.0.st.borrow().footer_h;
        if !right
            && footer_h > 0
            && y >= content.bottom
            && let Some(s) = self.top()
        {
            let pt = POINT { x, y };
            if ask(&s, false, |s, cx| s.footer_press(cx, pt)) {
                self.st().dragging_footer = true;
                capture(hwnd);
                return;
            }
            tell(&s, move |s, cx| s.footer_click(cx, pt));
        }
    }
    /// The top screen leaves a view of its own, when it has one open, before the pane goes back.
    fn screen_went_back(&self) -> bool {
        self.top().is_some_and(|s| ask(&s, false, |s, cx| s.back(cx)))
    }
    /// The header's back button; at the side panel's root it is a close button, which closes whatever the screen
    /// shows.
    fn header_back(&self) {
        let closes = {
            let st = self.0.st.borrow();
            st.overlay && st.stack.len() <= 1
        };
        if !closes && self.screen_went_back() {
            return;
        }
        if self.depth() > 1 {
            self.pop();
        } else {
            let cb = self.0.st.borrow().root_back_cb.clone();
            if let Some(cb) = cb {
                cb();
            }
        }
    }
    fn mouse_up(&self, x: i32, y: i32) {
        let hwnd = self.hwnd();
        if self.with_doc(|d| d.selecting) {
            self.end_selection();
            return;
        }
        if self.0.st.borrow().carrying {
            self.end_carry(POINT { x, y }, DragPhase::Drop);
            return;
        }
        let (thumb, hthumb, region, footer) = {
            let mut st = self.st();
            let flags = (st.dragging_thumb, st.dragging_hthumb, st.dragging_region.is_some(), st.dragging_footer);
            if flags.0 {
                st.dragging_thumb = false;
            } else if flags.1 {
                st.dragging_hthumb = false;
            } else if flags.2 {
                st.dragging_region = None;
            } else if flags.3 {
                st.dragging_footer = false;
            }
            flags
        };
        if thumb || hthumb || region || footer {
            // SAFETY: letting go of our own capture.
            unsafe {
                let _ = ReleaseCapture();
            }
            if thumb || hthumb {
                invalidate(hwnd);
            }
            return;
        }
        release_capture_of(hwnd);
        let s = self.top();
        let sp = client_to_screen(hwnd, POINT { x, y });
        let pressed_button = self.st().pressed_button.take();
        if let Some(b) = pressed_button {
            if self.header_hit(x, y) == b {
                match b {
                    Hit::Back => self.header_back(),
                    Hit::Bottom => self.set_scroll(self.max_scroll()),
                    Hit::TitleAction => {
                        let action = self.0.st.borrow().header.title_action;
                        if let Some(s) = &s {
                            tell(s, move |s, cx| s.action(cx, action, 0, sp));
                        }
                    }
                    Hit::Button(i) => {
                        let (button, move_cb) = {
                            let st = self.0.st.borrow();
                            (st.header.buttons.get(i).cloned(), st.move_cb.clone())
                        };
                        if let Some(button) = button {
                            if button.action == ACTION_MOVE_WINDOW {
                                if let Some(cb) = move_cb {
                                    cb();
                                }
                            } else if let Some(s) = &s
                                && button.enabled
                            {
                                let action = button.action;
                                tell(s, move |s, cx| s.action(cx, action, 0, sp));
                            }
                        }
                    }
                    Hit::None => {}
                }
            }
            // Actions can pump a modal loop that destroys this pane.
            if self.registered() {
                invalidate(hwnd);
            }
            return;
        }
        let pressed = match self.0.doc.try_borrow_mut() {
            Ok(mut doc) => doc.pressed.take(),
            Err(_) => None,
        };
        if let Some(pressed) = pressed {
            let c = self.to_content(x, y);
            let item = self.doc_hit(c);
            let found = self.with_doc(|d| d.item(pressed).map(|it| (it.action, it.copy.clone(), d.segment_arg(pressed, c.x))));
            if item == Some(pressed)
                && let (Some((action, copy, arg)), Some(s)) = (found, &s)
            {
                if action == ACTION_OPEN_LINK {
                    if let Some(url) = self.with_doc(|d| d.link_at(pressed, c.x, c.y)) {
                        open_web_url(&url);
                    }
                } else if action == ACTION_COPY_CODE {
                    if let Some(copy) = copy {
                        copy_to_clipboard(hwnd, &copy);
                    }
                } else if action == ACTION_TIP {
                } else {
                    tell(s, move |s, cx| s.action(cx, action, arg, sp));
                }
            }
            // Actions can pump a modal loop that destroys this pane.
            if self.registered() {
                invalidate(hwnd);
            }
        }
    }

    fn key_down(&self, wp: usize) {
        let ctrl = key_down(VK_CONTROL.0);
        let shift = key_down(VK_SHIFT.0);
        let is = |k: windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY| wp == k.0 as usize;
        if self.0.st.borrow().carrying && is(VK_ESCAPE) {
            let at = self.0.st.borrow().carry_at;
            self.end_carry(at, DragPhase::Cancel);
            return;
        }
        let s = self.top();
        if let Some(s) = &s
            && ask(s, false, |s, cx| s.key(cx, wp as u32, ctrl, shift))
        {
            return;
        }
        if !self.registered() {
            return;
        }
        let has_sel = self.with_doc(Doc::has_selection);
        if ctrl && wp == 'C' as usize && has_sel {
            self.copy_selection();
            return;
        }
        if ctrl && wp == 'A' as usize {
            self.select_all();
            return;
        }
        if is(VK_ESCAPE) && has_sel {
            self.clear_selection();
            return;
        }
        let content = self.content_rect();
        let pin_bottom = self.with_doc(|d| d.pin_bottom);
        let page = (content.bottom - content.top - pin_bottom - px(40)).max(1);
        let sy = self.scroll_y();
        if is(VK_PRIOR) {
            self.set_scroll(sy - page);
        } else if is(VK_NEXT) {
            self.set_scroll(sy + page);
        } else if is(VK_HOME) {
            if ctrl {
                self.set_scroll(0);
            }
        } else if is(VK_END) {
            if ctrl {
                self.set_scroll(self.max_scroll());
            }
        } else if is(VK_UP) {
            self.set_scroll(sy - px(40));
        } else if is(VK_DOWN) {
            self.set_scroll(sy + px(40));
        } else if is(VK_F5) {
            if let Some(s) = &s {
                tell(s, |s, cx| s.refresh(cx));
            }
        } else if is(VK_BACK) || is(VK_ESCAPE) || is(VK_LEFT) {
            if is(VK_LEFT) && !key_down(VK_MENU.0) {
                return;
            }
            if self.screen_went_back() {
                return;
            }
            if self.depth() > 1 {
                self.pop();
            } else {
                let (root_back, cb) = {
                    let st = self.0.st.borrow();
                    (st.root_back, st.root_back_cb.clone())
                };
                if root_back && let Some(cb) = cb {
                    cb();
                }
            }
        }
    }

    fn wheel(&self, wp: WPARAM, lp: LPARAM) {
        let hwnd = self.hwnd();
        let delta = wheel_delta(wp);
        if key_down(VK_SHIFT.0) {
            self.set_scroll_x(self.scroll_x() - delta / 2);
            return;
        }
        // Over a sticky sidebar that overflows, such as the file tree, the wheel scrolls it and not the page.
        let mut pt = POINT { x: x_lparam(lp), y: y_lparam(lp) };
        // SAFETY: pt is a valid in/out pointer.
        unsafe {
            let _ = ScreenToClient(hwnd, &mut pt);
        }
        let content = self.content_rect();
        let footer_h = self.0.st.borrow().footer_h;
        if footer_h > 0
            && pt.y >= content.bottom
            && let Some(s) = self.top()
            && ask(&s, false, |s, cx| s.footer_wheel(cx, pt, delta))
        {
            return;
        }
        let dy = -delta * px(40) / WHEEL_DELTA as i32;
        if in_rect(&content, pt.x, pt.y) {
            let c = self.to_content(pt.x, pt.y);
            let Ok(mut doc) = self.0.doc.try_borrow_mut() else { return };
            if doc.sticky_wheel(c.x, c.y, dy) {
                drop(doc);
                invalidate(hwnd);
                return;
            }
            // Over a region that overflows, such as a board's column, the wheel scrolls it; the hover follows the
            // cards.
            if doc.region_wheel(c.x, c.y, dy) {
                drop(doc);
                self.hide_tip();
                if let Ok(mut doc) = self.0.doc.try_borrow_mut() {
                    doc.hover = doc.hit(c.x, c.y);
                }
                invalidate(hwnd);
                return;
            }
        }
        self.set_scroll(self.scroll_y() + dy);
    }

    fn set_cursor_for(&self) {
        let pt = cursor_in(self.hwnd());
        let (carrying, hover_button) = {
            let st = self.0.st.borrow();
            (st.carrying, st.hover_button)
        };
        if carrying {
            set_cursor(IDC_SIZEALL);
            return;
        }
        let hand = hover_button != Hit::None || self.with_doc(|d| d.hover.and_then(|h| d.item(h)).is_some_and(|it| it.hand));
        if hand {
            set_cursor(IDC_HAND);
            return;
        }
        let content = self.content_rect();
        let selecting = self.with_doc(|d| d.selecting);
        if selecting || in_rect(&content, pt.x, pt.y) {
            // Plain text takes the text cursor; text that acts as a button keeps the arrow.
            let c = self.to_content(pt.x, pt.y);
            let plain = self.with_doc(|d| d.text_item_at(c.x, c.y).and_then(|i| d.item(i)).is_some_and(|t| t.action == 0));
            if selecting || plain {
                set_cursor(IDC_IBEAM);
                return;
            }
        }
        set_cursor(IDC_ARROW);
    }

    fn ctl_color(&self, hdc: HDC) -> LRESULT {
        let t = theme();
        // SAFETY: the control's DC for this paint; the brush is the pane's, deleted with it.
        unsafe {
            SetTextColor(hdc, colorref(t.ink));
            SetBkColor(hdc, colorref(t.raise));
        }
        let mut st = self.st();
        if st.edit_brush.is_invalid() {
            // SAFETY: as above.
            st.edit_brush = unsafe { CreateSolidBrush(colorref(t.raise)) };
        }
        LRESULT(st.edit_brush.0 as isize)
    }

    /// The window procedure's body; `None` sends the message on to DefWindowProc.
    fn handle(&self, hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
        let zero = Some(LRESULT(0));
        match msg {
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                // SAFETY: a paint of our own window.
                unsafe {
                    BeginPaint(hwnd, &mut ps);
                }
                self.paint();
                // SAFETY: as above.
                unsafe {
                    let _ = EndPaint(hwnd, &ps);
                }
                zero
            }
            WM_SHOWWINDOW => {
                // SAFETY: plain queries.
                let parent_shown = unsafe { GetParent(hwnd).map(|p| IsWindowVisible(p).as_bool()).unwrap_or(false) };
                // SAFETY: as above.
                let iconic = unsafe { IsIconic(GetAncestor(hwnd, GA_ROOT)).as_bool() };
                self.visibility_changed(wp.0 != 0 && parent_shown && !iconic);
                zero
            }
            WM_ERASEBKGND => Some(LRESULT(1)),
            WM_SIZE => {
                let (w, h) = ((lp.0 & 0xffff) as i32, ((lp.0 >> 16) & 0xffff) as i32);
                if let Ok(mut cv) = self.0.canvas.try_borrow_mut()
                    && let Some(cv) = cv.as_mut()
                {
                    cv.resize(w, h);
                }
                self.st().dirty = true;
                invalidate(hwnd);
                zero
            }
            WM_MOUSEMOVE => {
                self.mouse_move(x_lparam(lp), y_lparam(lp), wp.0 & MK_LBUTTON.0 as usize != 0);
                zero
            }
            WM_MOUSELEAVE => {
                self.st().tracking = false;
                self.hide_tip();
                let hovering = self.0.st.borrow().hover_button != Hit::None || self.with_doc(|d| d.hover.is_some());
                if hovering {
                    self.st().hover_button = Hit::None;
                    if let Ok(mut doc) = self.0.doc.try_borrow_mut() {
                        doc.hover = None;
                    }
                    invalidate(hwnd);
                }
                zero
            }
            WM_LBUTTONDOWN => {
                self.mouse_down(x_lparam(lp), y_lparam(lp), false);
                zero
            }
            WM_RBUTTONDOWN => {
                self.mouse_down(x_lparam(lp), y_lparam(lp), true);
                zero
            }
            WM_LBUTTONUP => {
                self.mouse_up(x_lparam(lp), y_lparam(lp));
                zero
            }
            // A footer drag the mouse was taken from (another window, Alt+Tab) ends where it was.
            WM_CAPTURECHANGED => {
                let carrying = {
                    let mut st = self.st();
                    st.dragging_footer = false;
                    st.dragging_hthumb = false;
                    st.dragging_region = None;
                    st.carrying
                };
                if carrying {
                    let at = self.0.st.borrow().carry_at;
                    self.end_carry(at, DragPhase::Cancel);
                }
                zero
            }
            WM_LBUTTONDBLCLK => {
                let (x, y) = (x_lparam(lp), y_lparam(lp));
                let content = self.content_rect();
                let c = self.to_content(x, y);
                if in_rect(&content, x, y)
                    && self.header_hit(x, y) == Hit::None
                    && self.doc_hit(c).is_none()
                    && let Some(pos) = self.position_at(x, y)
                {
                    // A double click takes the word.
                    set_focus(hwnd);
                    if let Ok(mut doc) = self.0.doc.try_borrow_mut() {
                        doc.select_word(pos);
                    }
                    invalidate(hwnd);
                    return zero;
                }
                self.mouse_down(x, y, false);
                zero
            }
            WM_MOUSEWHEEL => {
                self.wheel(wp, lp);
                zero
            }
            WM_MOUSEHWHEEL => {
                self.set_scroll_x(self.scroll_x() + wheel_delta(wp) / 2);
                zero
            }
            WM_SETCURSOR => {
                self.set_cursor_for();
                Some(LRESULT(1))
            }
            WM_TIMER => {
                if wp.0 == TIMER_AUTOSCROLL {
                    let pt = cursor_in(hwnd);
                    if self.0.st.borrow().carrying {
                        self.carry_to(pt.x, pt.y);
                    } else if !self.with_doc(|d| d.selecting) {
                        kill_timer(hwnd, TIMER_AUTOSCROLL);
                    } else {
                        self.drag_selection(pt.x, pt.y);
                    }
                    return zero;
                }
                let top = self.top();
                crate::trace!(
                    "pane {:?} WM_TIMER {} to {:?} (busy={})",
                    hwnd.0,
                    wp.0,
                    top.as_ref().and_then(|t| t.id().map(str::to_string)),
                    top.as_ref().is_some_and(|t| t.is_busy())
                );
                if let Some(s) = top {
                    let id = wp.0;
                    tell(&s, move |s, cx| s.timer(cx, id));
                }
                zero
            }
            WM_DRAWITEM => {
                let s = self.top()?;
                // SAFETY: WM_DRAWITEM's lParam is a DRAWITEMSTRUCT valid for the message.
                let item = unsafe { &*(lp.0 as *const DRAWITEMSTRUCT) };
                ask(&s, false, |s, cx| s.draw_control(cx, item)).then_some(LRESULT(1))
            }
            WM_COMMAND => {
                let control = HWND(lp.0 as *mut _);
                let (id, code) = ((wp.0 & 0xffff) as i32, ((wp.0 >> 16) & 0xffff) as u32);
                if self.find_command(control, code) {
                    return zero;
                }
                if let Some(s) = self.top() {
                    tell(&s, move |s, cx| s.command(cx, id, code as i32, control));
                }
                zero
            }
            WM_KEYDOWN => {
                self.key_down(wp.0);
                zero
            }
            WM_CTLCOLOREDIT | WM_CTLCOLORSTATIC | WM_CTLCOLORLISTBOX => Some(self.ctl_color(HDC(wp.0 as *mut _))),
            WM_THEMECHANGED => {
                let brush = std::mem::take(&mut self.st().edit_brush);
                if !brush.is_invalid() {
                    // SAFETY: the pane's own brush.
                    unsafe {
                        let _ = DeleteObject(HGDIOBJ(brush.0));
                    }
                }
                // SAFETY: the callback only rethemes our own children.
                unsafe {
                    let _ = EnumChildWindows(Some(hwnd), Some(retheme_child), LPARAM(0));
                }
                self.st().dirty = true;
                // SAFETY: invalidating our own window.
                unsafe {
                    let _ = InvalidateRect(Some(hwnd), None, true);
                }
                zero
            }
            WM_GETDLGCODE => Some(LRESULT(DLGC_WANTALLKEYS as isize)),
            WM_DESTROY => zero,
            _ => None,
        }
    }
}

/// The screens' Edit controls and the find bar's controls follow the palette's mode.
unsafe extern "system" fn retheme_child(child: HWND, _lp: LPARAM) -> windows::core::BOOL {
    let mut cls = [0u16; 16];
    // SAFETY: cls is a valid buffer.
    let n = unsafe { GetClassNameW(child, &mut cls) }.max(0) as usize;
    let name = String::from_utf16_lossy(&cls[..n]).to_ascii_lowercase();
    if name == "edit" || name == "button" || name == "static" {
        theme_apply_control(child);
        // SAFETY: invalidating a child window.
        unsafe {
            let _ = InvalidateRect(Some(child), None, true);
        }
    }
    true.into()
}

unsafe extern "system" fn pane_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_CREATE {
        // SAFETY: WM_CREATE's lParam is the CREATESTRUCTW; its create param is the registry key Pane::create passed.
        let key = unsafe { (*(lp.0 as *const CREATESTRUCTW)).lpCreateParams };
        // SAFETY: storing the key on our own window.
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, key as isize);
        }
        if let Some(pane) = lookup(key as *const PaneInner) {
            pane.st().hwnd = hwnd;
        }
        return LRESULT(0);
    }
    // SAFETY: reading our own window's user data; it is only used as a key into the registry.
    let key = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const PaneInner;
    match lookup(key) {
        Some(pane) => match pane.handle(hwnd, msg, wp, lp) {
            Some(result) => result,
            // SAFETY: the default procedure for our own window.
            None => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
        },
        // SAFETY: as above.
        None => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

/// Forwards top-level show/hide and minimize/restore transitions to the visible screens of `window`'s panes.
pub fn pane_window_visibility(window: HWND, shown: bool) {
    for p in all_panes() {
        let hwnd = p.hwnd();
        // SAFETY: plain queries.
        let (root, child_shown, iconic) = unsafe {
            (
                GetAncestor(hwnd, GA_ROOT),
                GetWindowLongPtrW(hwnd, GWL_STYLE) as u32 & WS_VISIBLE.0 != 0,
                IsIconic(window).as_bool(),
            )
        };
        if root != window {
            continue;
        }
        p.visibility_changed(shown && child_shown && !iconic);
    }
}
/// Shows a child control (a footer's composer) at `rc`, redrawing it when it moves. A move redraws the control
/// instead of keeping the pixels it had: the pane paints with Direct2D, so the bits Windows would carry along are
/// stale background, not the control.
pub fn pane_place_control(control: HWND, rc: &RECT) {
    let mut now = RECT::default();
    // SAFETY: plain window calls on a child control.
    unsafe {
        let _ = GetWindowRect(control, &mut now);
        let mut pts = [POINT { x: now.left, y: now.top }, POINT { x: now.right, y: now.bottom }];
        MapWindowPoints(None, GetParent(control).ok(), &mut pts);
        now = RECT { left: pts[0].x, top: pts[0].y, right: pts[1].x, bottom: pts[1].y };
        let moved = now != *rc;
        let shown = IsWindowVisible(control).as_bool();
        if moved {
            let _ = SetWindowPos(
                control,
                None,
                rc.left,
                rc.top,
                rc.right - rc.left,
                rc.bottom - rc.top,
                SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOCOPYBITS,
            );
        }
        if !shown {
            let _ = ShowWindow(control, SW_SHOW);
        }
        if moved || !shown {
            let _ = RedrawWindow(Some(control), None, None, RDW_INVALIDATE | RDW_ERASE | RDW_FRAME);
        }
    }
}
/// Every pane's top screen gets `activated(active)`.
pub fn pane_activate_all(active: bool) {
    for p in all_panes() {
        if let Some(s) = p.top() {
            tell(&s, move |s, cx| s.activated(cx, active));
        }
    }
}

pub fn pane_connection_changed(offline: bool) {
    for pane in all_panes() {
        if on_screen(pane.hwnd()) && let Some(screen) = pane.top() {
            tell(&screen, move |s, cx| s.connection_changed(cx, offline));
        }
    }
}
/// Handles find shortcuts before TranslateMessage, including in detached windows and composers; true when handled.
pub fn pane_find_message(message: &MSG) -> bool {
    if message.message != WM_KEYDOWN || key_down(VK_MENU.0) {
        return false;
    }
    // SAFETY: a plain query.
    let focus = unsafe { GetFocus() };
    let ctrl = key_down(VK_CONTROL.0);
    let shift = key_down(VK_SHIFT.0);
    for p in all_panes() {
        if let Some(handled) = p.find_key(message.wParam.0, focus, ctrl, shift) {
            return handled;
        }
    }
    false
}

