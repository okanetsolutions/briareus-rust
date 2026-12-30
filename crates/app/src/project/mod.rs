//! The project tab families (app/project_*.c), laid out inside a project's board screen. Each is a component with
//! its own state, not a screen: the host screen forwards layout, header, actions, timers and placement to it.
//!
//! The hook every tab (Board, Files, Run, Forge, Database, and the SSH and SFTP sessions) is hosted through:
//! - [`ProjectTab`] is the C `project_<tab>_*` function family as one trait (`open`/`load`, `refresh`, `layout`,
//!   `header`, `place`, `action`, `context`, `command`, `key`, `timer`, `drag`, `can_leave`, `destroy`). A host keeps
//!   its tabs as concrete fields or as `Box<dyn ProjectTab>` and forwards its own `Screen` callbacks to the tab shown.
//! - [`TabHost<T>`] is what a tab is given in place of the C `Screen *host`: it finds the tab again inside the host
//!   screen, so a request's completion (`host.deliver(cx, ..)`) comes back to the tab while its host is alive, and is
//!   dropped once the host is destroyed, as `cx.deliver` does for a screen.
//! - [`TabScreen<T>`] hosts a single tab as a screen of its own (the C `screen_ssh_servers.c` wrapping `project_ssh`,
//!   and the tests' hosts).
//!
//! Each tab uses `N` action numbers from the `action_base` its host gives it (C `PROJECT_<TAB>_ACTIONS`).

pub(crate) mod archive;
pub mod board;
pub mod db;
pub mod deployments;
pub mod files;
pub mod forge;
pub mod github;
pub mod memories;
pub mod run;
pub mod sftp;
pub mod ssh;

use crate::doc::Doc;
use crate::screens::{AsAny, Cx, DragPhase, HeaderInfo, Screen, ScreenFlags, ScreenRef};
use crate::store;
use briareus_core::json::Json;
use std::rc::Rc;
use windows::Win32::Foundation::{POINT, RECT};

/// A project tab: the C `project_<tab>_*` functions its host screen calls. Every callback but `layout` defaults to
/// the C's absent function. `action`, `context`, `command`, `key` and `timer` answer whether the tab took the event
/// (C `bool project_<tab>_action(..)`), so a host tries its tabs before its own handling.
#[allow(unused_variables)]
pub trait ProjectTab: AsAny {
    /// The tab was chosen: read what it shows unless it already has (C `project_<tab>_open` / `_load`).
    fn open(&mut self, cx: &Cx) {}
    /// F5 or the header's refresh: read everything again (C `project_<tab>_refresh`).
    fn refresh(&mut self, cx: &Cx) {}
    /// Lays the tab out `w` wide at the doc's cursor (C `project_<tab>_layout`).
    fn layout(&mut self, cx: &Cx, doc: &mut Doc, w: i32);
    /// The tab's header buttons and subtitle, added to the host's (C `project_<tab>_header`).
    fn header(&mut self, cx: &Cx, info: &mut HeaderInfo) {}
    /// Moves the tab's child controls; `shown` is false while another tab or screen covers it (C `_place`).
    fn place(&mut self, cx: &Cx, content: &RECT, scroll_y: i32, shown: bool) {}
    fn action(&mut self, cx: &Cx, action: i32, arg: isize, pt: POINT) -> bool {
        false
    }
    fn context(&mut self, cx: &Cx, action: i32, arg: isize, pt: POINT) -> bool {
        false
    }
    /// WM_COMMAND from one of the tab's child controls.
    fn command(&mut self, cx: &Cx, id: i32, code: i32) -> bool {
        false
    }
    fn key(&mut self, cx: &Cx, vk: u32, ctrl: bool, shift: bool) -> bool {
        false
    }
    /// A timer on the host pane's window; true when it was the tab's.
    fn timer(&mut self, cx: &Cx, id: usize) -> bool {
        false
    }
    /// A carried item of the tab's (`doc` items laid out with `drag`).
    fn drag(&mut self, cx: &Cx, action: i32, arg: isize, pt: POINT, phase: DragPhase) {}
    /// False keeps the host (unsaved changes).
    fn can_leave(&mut self, cx: &Cx) -> bool {
        true
    }
    /// The host goes: cancel requests, kill timers, destroy child controls (C `project_<tab>_free`).
    fn destroy(&mut self, cx: &Cx) {}
}

type Locate<T> = Rc<dyn Fn(&mut dyn Screen) -> Option<&mut T>>;

/// How a tab finds itself in its host screen (the C `Screen *host` a tab keeps). Cloning is cheap.
pub struct TabHost<T: 'static> {
    locate: Locate<T>,
}

impl<T: 'static> Clone for TabHost<T> {
    fn clone(&self) -> Self {
        TabHost { locate: self.locate.clone() }
    }
}

impl<T: 'static> TabHost<T> {
    /// `locate` reaches the tab from the host screen, e.g.
    /// `TabHost::new(|s| s.as_any_mut().downcast_mut::<PullsScreen>().and_then(|p| p.files.as_mut()))`.
    pub fn new(locate: impl Fn(&mut dyn Screen) -> Option<&mut T> + 'static) -> TabHost<T> {
        TabHost { locate: Rc::new(locate) }
    }
    /// The tab inside `screen`, when it is there.
    pub fn locate<'a>(&self, screen: &'a mut dyn Screen) -> Option<&'a mut T> {
        (self.locate)(screen)
    }
    /// A completion that comes back to the tab as `f(tab, cx, value)`, with `cx` its host's: skipped once the host
    /// was destroyed (or the tab left it), queued while one of the host's callbacks runs.
    pub fn deliver<V: 'static>(&self, cx: &Cx, f: impl FnOnce(&mut T, &Cx, V) + 'static) -> impl FnOnce(V) + 'static {
        let target = cx.screen().callback_screen();
        let locate = self.locate.clone();
        move |value: V| {
            if let Some(screen) = target() {
                screen.call(move |s, cx| {
                    if (cx.screen().is_live() || !cx.screen().presentations().is_empty())
                        && let Some(tab) = locate(s)
                    {
                        f(tab, cx, value);
                    }
                });
            }
        }
    }
    /// Runs `f` on the tab in `screen` now, or once the callback running there returns.
    pub fn call(&self, screen: &ScreenRef, f: impl FnOnce(&mut T, &Cx) + 'static) {
        let locate = self.locate.clone();
        screen.call(move |s, cx| {
            if let Some(tab) = locate(s) {
                f(tab, cx);
            }
        });
    }
}

/// C `project_board_relayout` and the tabs' own: lay the host out again and redraw its header.
pub fn relayout(cx: &Cx) {
    cx.relayout();
    cx.header_changed();
}

/// A screen showing one tab (C `screen_ssh_servers.c` around `project_ssh`; the tests' host). It forwards every
/// callback to the tab, with `shown` tracking `visible`.
pub struct TabScreen<T: ProjectTab> {
    pub tab: T,
    pub title: String,
    pub shown: bool,
    pub flags: ScreenFlags,
}

impl<T: ProjectTab> TabScreen<T> {
    /// The host of the tab `make` builds from its [`TabHost`]; `id` as for [`ScreenRef::new`].
    #[allow(clippy::new_ret_no_self)]
    pub fn new(id: Option<&str>, title: &str, make: impl FnOnce(TabHost<T>) -> T) -> ScreenRef {
        let host = TabHost::new(|s: &mut dyn Screen| s.as_any_mut().downcast_mut::<TabScreen<T>>().map(|h| &mut h.tab));
        let tab = make(host);
        ScreenRef::new(id, TabScreen { tab, title: title.to_string(), shown: false, flags: ScreenFlags::default() })
    }
    /// The [`TabHost`] of a tab hosted in a `TabScreen<T>`.
    pub fn host() -> TabHost<T> {
        TabHost::new(|s: &mut dyn Screen| s.as_any_mut().downcast_mut::<TabScreen<T>>().map(|h| &mut h.tab))
    }
}

impl<T: ProjectTab> Screen for TabScreen<T> {
    fn flags(&self) -> ScreenFlags {
        self.flags
    }
    fn destroy(&mut self, cx: &Cx) {
        self.tab.destroy(cx);
    }
    fn layout(&mut self, cx: &Cx, doc: &mut Doc) {
        let w = doc.width;
        self.tab.layout(cx, doc, w);
    }
    fn header(&mut self, cx: &Cx, info: &mut HeaderInfo) {
        info.title = self.title.clone();
        self.tab.header(cx, info);
    }
    fn action(&mut self, cx: &Cx, action: i32, arg: isize, pt: POINT) {
        self.tab.action(cx, action, arg, pt);
    }
    fn context(&mut self, cx: &Cx, action: i32, arg: isize, pt: POINT) {
        self.tab.context(cx, action, arg, pt);
    }
    fn timer(&mut self, cx: &Cx, id: usize) {
        self.tab.timer(cx, id);
    }
    fn place(&mut self, cx: &Cx, content: &RECT, scroll_y: i32) {
        let shown = self.shown;
        self.tab.place(cx, content, scroll_y, shown);
    }
    fn visible(&mut self, cx: &Cx, shown: bool) {
        self.shown = shown;
        if shown {
            self.tab.open(cx);
        } else if let Some(pane) = cx.pane() {
            let content = pane.content_rect();
            self.tab.place(cx, &content, pane.scroll_y(), false);
        }
    }
    fn command(&mut self, cx: &Cx, id: i32, code: i32, _control: windows::Win32::Foundation::HWND) {
        self.tab.command(cx, id, code);
    }
    fn key(&mut self, cx: &Cx, vk: u32, ctrl: bool, shift: bool) -> bool {
        self.tab.key(cx, vk, ctrl, shift)
    }
    fn refresh(&mut self, cx: &Cx) {
        self.tab.refresh(cx);
    }
    fn can_leave(&mut self, cx: &Cx) -> bool {
        self.tab.can_leave(cx)
    }
    fn drag(&mut self, cx: &Cx, action: i32, arg: isize, pt: POINT, phase: DragPhase) {
        self.tab.drag(cx, action, arg, pt, phase);
    }
}

// MARK: - The SSH and SFTP session tabs (the `remote` family), as project tabs

/// The SSH sessions tab hosted like the others: `ssh::ProjectSsh::new(Some(repo), locate, base)` with
/// `ssh::PROJECT_SSH_ACTIONS` actions; its tab label counts `ssh::session_count(repo)`.
impl ProjectTab for ssh::ProjectSsh {
    fn open(&mut self, cx: &Cx) {
        self.load(cx);
    }
    fn refresh(&mut self, cx: &Cx) {
        ssh::ProjectSsh::refresh(self, cx);
    }
    fn layout(&mut self, cx: &Cx, doc: &mut Doc, w: i32) {
        ssh::ProjectSsh::layout(self, cx, doc, w);
    }
    fn header(&mut self, cx: &Cx, info: &mut HeaderInfo) {
        ssh::ProjectSsh::header(self, cx, info);
    }
    fn place(&mut self, cx: &Cx, content: &RECT, scroll_y: i32, shown: bool) {
        ssh::ProjectSsh::place(self, cx, Some(content), scroll_y, shown);
    }
    fn action(&mut self, cx: &Cx, action: i32, arg: isize, pt: POINT) -> bool {
        ssh::ProjectSsh::action(self, cx, action, arg, pt)
    }
    fn destroy(&mut self, cx: &Cx) {
        ssh::ProjectSsh::destroy(self, cx);
    }
}

/// The SFTP sessions tab hosted like the others: `sftp::ProjectSftp::new(repo, locate, base)` with
/// `sftp::PROJECT_SFTP_ACTIONS` actions; its tab label counts `sftp::session_count(repo)`.
impl ProjectTab for sftp::ProjectSftp {
    fn open(&mut self, cx: &Cx) {
        self.load(cx);
    }
    fn refresh(&mut self, cx: &Cx) {
        sftp::ProjectSftp::refresh(self, cx);
    }
    fn layout(&mut self, cx: &Cx, doc: &mut Doc, w: i32) {
        sftp::ProjectSftp::layout(self, cx, doc, w);
    }
    fn header(&mut self, cx: &Cx, info: &mut HeaderInfo) {
        sftp::ProjectSftp::header(self, cx, info);
    }
    fn place(&mut self, cx: &Cx, content: &RECT, scroll_y: i32, shown: bool) {
        sftp::ProjectSftp::place(self, cx, content, scroll_y, shown);
    }
    fn action(&mut self, cx: &Cx, action: i32, arg: isize, pt: POINT) -> bool {
        sftp::ProjectSftp::action(self, cx, action, arg, pt)
    }
    fn context(&mut self, cx: &Cx, action: i32, arg: isize, pt: POINT) -> bool {
        sftp::ProjectSftp::context(self, cx, action, arg, pt)
    }
    fn destroy(&mut self, cx: &Cx) {
        sftp::ProjectSftp::destroy(self, cx);
    }
}

/// A `locate` for the remote tabs' constructors from a [`TabHost`]-style closure (they take the closure itself).
pub fn locate_in<S: Screen, T: 'static>(field: fn(&mut S) -> Option<&mut T>) -> impl Fn(&mut dyn Screen) -> Option<&mut T> + 'static {
    move |s: &mut dyn Screen| s.as_any_mut().downcast_mut::<S>().and_then(field)
}

// MARK: - The saved-response cache, as the tabs use it

/// C `cache_value(g_store.cache, key)`.
pub(crate) fn cache_value(key: &str) -> Option<Json> {
    store::with_store(|s| s.cache.clone()).and_then(|c| c.value(key))
}

/// C `cache_store(g_store.cache, value, key)`.
pub(crate) fn cache_store(key: &str, value: &Json) {
    if let Some(cache) = store::with_store(|s| s.cache.clone()) {
        cache.store(value, key);
    }
}
