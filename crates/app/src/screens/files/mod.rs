//! Port of app/screen_files.c: a pull request's changed files as GitHub's Files changed tab (see `internal`). The
//! component [`PullFiles`] is laid out inside the pull request screen; [`new`] is the standalone screen around it.
//! Its parts: `tree` (the tree of paths) and `diff` (the chosen file's diff and the layout).

mod diff;
pub(crate) mod internal;
mod tree;

pub use internal::{ACTIONS, PullFiles};

use super::{Cx, HeaderInfo, Screen, ScreenKind, ScreenRef};
use crate::doc::Doc;
use crate::project::{ProjectTab, TabHost, cache_store, cache_value};
use crate::store::{self, Request, request_error_into};
use crate::theme::{open_web_url, px};
use briareus_core::api::ApiErrorKind;
use briareus_core::models::{Project, PullFileList, PullFilesPage};
use internal::*;
use windows::Win32::Foundation::POINT;
use windows::Win32::UI::WindowsAndMessaging::KillTimer;

pub const KIND: ScreenKind = ScreenKind::Files;

impl PullFiles {
    /// C `PULL_FILES_ACTIONS`.
    pub const ACTIONS: i32 = ACTIONS;

    /// C `pull_files_new`: the changed files of `number` in `project`, laid out inside the screen `host` reaches, its
    /// items using [`ACTIONS`] actions from `action_base` up and `page_timer` (an id free on the host pane's window)
    /// for the next page.
    pub fn new(project: &Project, number: i32, host: TabHost<PullFiles>, action_base: i32, page_timer: usize) -> PullFiles {
        PullFiles {
            host,
            action_base,
            page_timer,
            project: project.clone(),
            number,
            list: PullFileList::new(),
            loading: false,
            changed: false,
            confirmed: false,
            retried: false,
            error: None,
            req: None,
            archive: Default::default(),
            nodes: Vec::new(),
            tree_files: 0,
            tree_valid: false,
            collapsed: Vec::new(),
            selected: None,
            selected_path: None,
            lines: Vec::new(),
            lines_for: None,
            wrap: true,
        }
    }

    // MARK: - Reading

    fn files_key(&self) -> String {
        format!("files:{}#{}", self.project.repo, self.number)
    }

    fn list_changed(&mut self) {
        self.tree_valid = false;
        self.lines_for = None;
    }

    fn files_done(&mut self, cx: &Cx, req: Request) {
        self.req = None;
        self.loading = false;
        if !req.ok {
            // A push or rebase invalidates the pages already read; never mix two revisions.
            let conflict = req.error.as_ref().is_some_and(|e| e.kind == ApiErrorKind::Http && e.status == 409);
            if conflict && !self.retried {
                self.list = PullFileList::new();
                self.list_changed();
                self.changed = true;
                self.confirmed = true;
                self.retried = true;
                self.load(cx);
                return;
            }
            request_error_into(&mut self.error, &req);
            cx.relayout();
            return;
        }
        let Some(page) = req.result.as_ref().and_then(PullFilesPage::parse) else {
            self.error = Some("The server returned an unexpected response.".to_string());
            cx.relayout();
            return;
        };
        self.error = None;
        self.retried = false;
        if !self.confirmed {
            self.confirmed = true;
            // The same revision has the same files; only a push or rebase makes them worth reading again.
            if self.list.confirm(&page) {
                cx.relayout();
                return;
            }
            self.list = PullFileList::new();
            self.list_changed();
        }
        self.list.append(&page);
        self.list_changed();
        // Only whole lists are saved, so a saved one never waits on a page.
        if self.list.next_page == 0 {
            cache_store(&self.files_key(), &self.list.to_json());
        }
        cx.relayout();
    }

    /// C `pull_files_load`: the next page, the saved list shown meanwhile on the first read.
    pub fn load(&mut self, cx: &Cx) {
        if self.loading || !store::supports("pull_files") {
            return;
        }
        if !self.confirmed
            && self.list.pr.is_null()
            && let Some(list) = cache_value(&self.files_key()).as_ref().and_then(PullFileList::parse)
        {
            self.list = list;
            self.list_changed();
        }
        let fresh = PullFileList::new();
        let from = if self.confirmed { &self.list } else { &fresh };
        let Some(args) = from.arguments(Some(&self.project.repo), self.number) else { return };
        self.loading = true;
        let done = self.host.deliver(cx, |f: &mut PullFiles, cx, req: Request| f.files_done(cx, req));
        self.req = Some(store::call("pull_files", args, 0, done));
    }

    /// C `pull_files_cancel`.
    pub fn cancel(&mut self) {
        self.req = None;
        self.loading = false;
    }

    /// C `pull_files_refresh`: every page read again.
    pub fn refresh(&mut self, cx: &Cx) {
        self.cancel();
        self.list = PullFileList::new();
        self.list_changed();
        self.changed = false;
        self.confirmed = true;
        self.load(cx);
    }

    /// C `pull_files_started`: a page was read, or a saved list is shown.
    pub fn started(&self) -> bool {
        self.confirmed || !self.list.pr.is_null()
    }

    /// C `pull_files_timer`: true when `id` was the next page's timer.
    pub fn timer(&mut self, cx: &Cx, id: usize) -> bool {
        if id != self.page_timer {
            return false;
        }
        if let Some(hwnd) = cx.hwnd() {
            // SAFETY: the one-shot timer the layout set on the pane's window.
            let _ = unsafe { KillTimer(Some(hwnd), id) };
        }
        self.load(cx);
        true
    }

    /// C `pull_files_action`: true when the action was one of the component's.
    pub fn action(&mut self, cx: &Cx, action: i32, arg: isize) -> bool {
        let a = action - self.action_base;
        if !(0..ACTIONS).contains(&a) {
            return false;
        }
        match a {
            ACT_SELECT => {
                if let Some(file) = usize::try_from(arg).ok().filter(|&i| i < self.list.files.len()) {
                    self.selected = Some(file);
                    self.selected_path = Some(self.list.files[file].filename.clone());
                    cx.relayout();
                }
            }
            ACT_TOGGLE => {
                if let Some(path) = usize::try_from(arg).ok().and_then(|i| self.nodes.get(i)).map(|n| n.path.clone()) {
                    self.dir_toggle(&path);
                    cx.relayout();
                }
            }
            ACT_RETRY => {
                self.load(cx);
                cx.relayout();
            }
            ACT_WRAP => {
                self.wrap = !self.wrap;
                cx.relayout();
            }
            ACT_ARCHIVE => {
                let done = self.host.deliver(cx, |f, cx, req| f.archive.done(cx, req));
                let git_ref = self.list.pr.get("headSha").str_nonempty();
                self.archive.start(&self.project.repo, git_ref, done);
                cx.relayout();
            }
            ACT_OPEN_URL => {
                if let Some(url) = self.selected.and_then(|s| self.list.files.get(s)).and_then(|f| f.url.as_deref()) {
                    open_web_url(url);
                }
            }
            _ => {}
        }
        true
    }

    /// The host goes (C `pull_files_free`): the request is cancelled and the page timer killed.
    pub fn destroy(&mut self, cx: &Cx) {
        self.cancel();
        self.archive.request = None;
        if let Some(hwnd) = cx.hwnd() {
            // SAFETY: the component's own timer on the pane's window.
            let _ = unsafe { KillTimer(Some(hwnd), self.page_timer) };
        }
    }
}

/// The component as a tab: laid out from x 0, read when chosen.
impl ProjectTab for PullFiles {
    fn open(&mut self, cx: &Cx) {
        self.load(cx);
    }
    fn refresh(&mut self, cx: &Cx) {
        PullFiles::refresh(self, cx);
    }
    fn layout(&mut self, cx: &Cx, doc: &mut Doc, w: i32) {
        self.layout_at(cx, doc, 0, w);
    }
    fn action(&mut self, cx: &Cx, action: i32, arg: isize, _pt: POINT) -> bool {
        PullFiles::action(self, cx, action, arg)
    }
    fn timer(&mut self, cx: &Cx, id: usize) -> bool {
        PullFiles::timer(self, cx, id)
    }
    fn destroy(&mut self, cx: &Cx) {
        PullFiles::destroy(self, cx);
    }
}

// MARK: - Standalone screen

/// C `FilesScreen`: the component as a page of its own.
pub struct FilesScreen {
    pub number: i32,
    pub files: PullFiles,
}

impl Screen for FilesScreen {
    fn destroy(&mut self, cx: &Cx) {
        self.files.destroy(cx);
    }
    fn layout(&mut self, cx: &Cx, doc: &mut Doc) {
        doc.space(px(10));
        let w = doc.width;
        self.files.layout_at(cx, doc, 0, w);
        doc.space(px(16));
    }
    fn header(&mut self, _cx: &Cx, info: &mut HeaderInfo) {
        info.title = format!("#{}", self.number);
        info.subtitle = "Files changed".to_string();
    }
    fn action(&mut self, cx: &Cx, action: i32, arg: isize, _pt: POINT) {
        self.files.action(cx, action, arg);
    }
    fn timer(&mut self, cx: &Cx, id: usize) {
        self.files.timer(cx, id);
    }
    fn visible(&mut self, cx: &Cx, shown: bool) {
        if shown {
            self.files.load(cx);
        } else {
            self.files.cancel();
        }
    }
    fn refresh(&mut self, cx: &Cx) {
        self.files.refresh(cx);
        cx.relayout();
    }
}

/// C `pull_files_screen_new`: the changed files of pull request `number` in `project`, as a page.
pub fn new(project: &Project, number: i32) -> ScreenRef {
    let host = TabHost::new(|s| s.as_any_mut().downcast_mut::<FilesScreen>().map(|f| &mut f.files));
    let files = PullFiles::new(project, number, host, ACT_FILES_BASE, TIMER_NEXT_PAGE);
    ScreenRef::new(Some(&format!("files:{}#{}", project.repo, number)), FilesScreen { number, files })
}
