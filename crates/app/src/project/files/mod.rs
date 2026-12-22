//! Port of app/project_files.c: a project's Files tab, a PhpStorm-like view of its repository (see `internal` for
//! what it shows). Its parts: `tree` (the tree, branches and saved state), `search` (the four finders), `index` (the
//! repository's index on this PC) and `file_view` (the open files as tabs).

mod file_view;
mod index;
pub(crate) mod internal;
mod search;
mod tree;

pub use internal::{FileTab, ProjectFiles};
pub use search::{mode_for_key, mode_for_keys};
pub(crate) use search::{paint_clear, paint_find};

use crate::doc::{ButtonStyle, Doc};
use crate::project::{ProjectTab, TabHost, cache_value, relayout};
use crate::screens::{Cx, HEADER_BUTTONS, HeaderButton, HeaderInfo};
use crate::store;
use crate::theme::{DT_END_ELLIPSIS, DT_LEFT, DT_SINGLELINE, DT_VCENTER, FontId, copy_to_clipboard, font, open_web_url, px, theme};
use briareus_core::board::safe_web_url;
use briareus_core::json::Json;
use briareus_core::repo_index::RepoIndex;
use briareus_core::strutil::wide_to_utf8;
use internal::*;
use search::EM_SETSEL;
use windows::Win32::Foundation::{LPARAM, POINT, RECT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, DestroyWindow, GetWindowTextLengthW, GetWindowTextW, KillTimer, MF_GRAYED, MF_SEPARATOR,
    MF_STRING, SW_HIDE, SendMessageW, SetTimer, ShowWindow, TPM_LEFTALIGN, TPM_RETURNCMD, TPM_TOPALIGN, TrackPopupMenu, WM_SETFONT,
};
use windows::core::{PCWSTR, w};

/// The action numbers the tab uses from its `action_base` (C `PROJECT_FILES_ACTIONS`).
pub const ACTIONS: i32 = 16;

const EN_SETFOCUS: i32 = 0x0100;
const EN_KILLFOCUS: i32 = 0x0200;
const EN_CHANGE: i32 = 0x0300;

/// Whether this token may use the tab (C `project_files_offered`).
pub fn offered() -> bool {
    store::supports("repo_tree") && store::supports("repo_file")
}

impl ProjectFiles {
    /// C `PROJECT_FILES_ACTIONS`.
    pub const ACTIONS: i32 = ACTIONS;

    /// C `project_files_new`: the tab for `repo`, its actions from `action_base` up, `timer` an id free on the host's
    /// pane window. The branch and tabs open last time come back; each file is read once the tree says at which commit.
    pub fn new(repo: &str, host: TabHost<ProjectFiles>, action_base: i32, timer: usize) -> ProjectFiles {
        let mut p = ProjectFiles {
            repo: repo.to_string(),
            host,
            base: action_base,
            git_ref: None,
            tree: None,
            loaded: false,
            error: None,
            req: None,
            archive: Default::default(),
            tree_ref: None,
            tree_seq: 0,
            branches: Vec::new(),
            default_branch: None,
            branches_read: false,
            req_branches: None,
            tabs: Vec::new(),
            active: None,
            next_tab_id: 0,
            find: None,
            find_rc: RECT::default(),
            find_laid: false,
            mode: FIND_FILES,
            query: None,
            results: Vec::new(),
            hits: Vec::new(),
            text_total: 0,
            pick: 0,
            index: RepoIndex::new(),
            index_read: false,
            index_dirty: false,
            symbols_stale: false,
            symbols_at: None,
            loading: None,
            load_seq: 0,
            target: None,
            walk_at: None,
            changed: Vec::new(),
            walk_steps: 0,
            req_walk: None,
            queue: None,
            queue_next: 0,
            fetched: 0,
            fetch: Default::default(),
            index_error: None,
            goto_path: None,
            goto_line: 0,
            goto_y: None,
            goto_scroll: false,
            timer,
        };
        let saved = cache_value(&p.state_key()).unwrap_or(Json::Null);
        p.git_ref = saved.get("ref").dup_nonempty();
        for path in saved.get("tabs").items() {
            if p.tabs.len() >= MAX_TABS {
                break;
            }
            if let Some(path) = path.str_nonempty() {
                p.tab_add(path);
            }
        }
        let active = saved.get("active").int_or(0);
        let active = if active >= 0 && (active as usize) < p.tabs.len() { active as usize } else { 0 };
        p.active = (!p.tabs.is_empty()).then_some(active);
        let mode = saved.get("mode").int_or(FIND_FILES as i32);
        if (0..FIND_MODES as i32).contains(&mode) {
            p.mode = mode as usize;
        }
        p
    }

    /// The tab shown, when there is one (C `project_files_active_file`).
    pub(crate) fn active_index(&self) -> Option<usize> {
        self.active.filter(|&a| a < self.tabs.len())
    }

    pub(crate) fn active_file(&self) -> Option<&FileTab> {
        self.active_index().map(|a| &self.tabs[a])
    }

    fn archive_ref(&self) -> Option<&str> {
        let tree = self.tree.as_ref().filter(|_| self.tree_ref == self.git_ref)?;
        tree.sha.as_deref().filter(|sha| !sha.is_empty()).or_else(|| (!tree.git_ref.is_empty()).then_some(tree.git_ref.as_str()))
    }

    /// A tab's menu: close it, the others, or all of them.
    fn tab_menu(&mut self, cx: &Cx, index: usize, pt: POINT) {
        let Some(hwnd) = cx.hwnd() else { return };
        let others = if self.tabs.len() > 1 { MF_STRING } else { MF_STRING | MF_GRAYED };
        // SAFETY: a popup menu made, tracked and destroyed here, with static strings.
        let chosen = unsafe {
            let Ok(menu) = CreatePopupMenu() else { return };
            let _ = AppendMenuW(menu, MF_STRING, 1, w!("Close"));
            let _ = AppendMenuW(menu, others, 2, w!("Close others"));
            let _ = AppendMenuW(menu, MF_STRING, 3, w!("Close all"));
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            let _ = AppendMenuW(menu, MF_STRING, 4, w!("Copy path"));
            let chosen = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_LEFTALIGN | TPM_TOPALIGN, pt.x, pt.y, None, hwnd, None);
            let _ = DestroyMenu(menu);
            chosen.0
        };
        match chosen {
            1 => self.tab_close(cx, index),
            2 => self.close_others(cx, index),
            3 => {
                self.tabs.clear();
                self.active = None;
            }
            4 => copy_to_clipboard(hwnd, &self.tabs[index].path),
            _ => {}
        }
        if (1..=3).contains(&chosen) {
            self.state_save();
            relayout(cx);
        }
    }

    /// Keeps the tab at `index` alone.
    pub(crate) fn close_others(&mut self, cx: &Cx, index: usize) {
        if index >= self.tabs.len() {
            return;
        }
        let keep = self.tabs.swap_remove(index);
        self.tabs = vec![keep];
        self.activate(cx, Some(0));
    }
}

impl ProjectTab for ProjectFiles {
    fn open(&mut self, cx: &Cx) {
        self.open_tab(cx);
    }

    fn refresh(&mut self, cx: &Cx) {
        self.refresh_tab(cx);
    }

    fn layout(&mut self, cx: &Cx, doc: &mut Doc, w: i32) {
        let t = theme();
        self.open_tab(cx);
        self.find_laid = false;
        if let Some(error) = self.error.clone() {
            doc.notice(0, w, &error);
            doc.space(px(8));
            doc.button(0, 0, "Try again", ButtonStyle::Bordered, self.base + A_RETRY, 0, self.req.is_none());
            doc.space(px(12));
        }
        if self.tree.is_none() {
            if self.error.is_none() {
                doc.loading(0, w, Some("Loading the files\u{2026}"));
            }
            return;
        }
        let wide = w >= px(720);
        let tree_w = if wide { (w * 28 / 100).clamp(px(240), px(340)) } else { w };
        let gap = px(16);
        let file_top = doc.y;
        self.archive.layout(doc, 0, tree_w, self.base + A_ARCHIVE, self.archive_ref());
        // The finder, and the branch being read when it changes.
        self.layout_find(cx, doc, 0, tree_w);
        // A tree shown while the branch is read: the one before, or the one kept from last time.
        if self.req.is_some() {
            let line = format!("Reading {}\u{2026}", self.shown_ref());
            doc.space(px(4));
            let r = RECT { left: 0, top: doc.y, right: tree_w, bottom: doc.y + px(18) };
            doc.y = r.bottom;
            doc.text_at(&r, &line, FontId::Caption, t.muted, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
        }
        doc.space(px(8));
        self.layout_modes(doc, 0, tree_w);
        doc.space(px(10));
        let top = doc.y;
        let first = doc.count();
        if self.query.as_deref().is_some_and(|q| !q.is_empty()) {
            self.layout_results(doc, 0, tree_w);
        } else {
            self.layout_tree(doc, 0, tree_w);
        }
        let last = doc.count();
        let bottom = doc.y;
        if !wide {
            doc.space(px(14));
            if !self.tabs.is_empty() {
                self.layout_tabs(doc, 0, w);
                doc.space(px(10));
            }
            self.layout_file(cx, doc, 0, w);
            doc.space(px(16));
            return;
        }
        doc.y = file_top;
        let fx = tree_w + gap;
        let fw = w - fx;
        if !self.tabs.is_empty() {
            self.layout_tabs(doc, fx, fw);
            doc.space(px(10));
        }
        self.layout_file(cx, doc, fx, fw);
        doc.space(px(16));
        // The tree stays in view beside the file and scrolls on its own, as the changed files' tree does: the page is as
        // long as the file, or the view's height when the tree needs that.
        if let Some(pane) = cx.pane() {
            let view = pane.content_rect();
            let tree_h = (bottom - top).min(view.bottom - view.top - px(24));
            if doc.y < top + tree_h {
                doc.y = top + tree_h;
            }
        }
        doc.sticky(first, last, doc.y);
    }

    fn header(&mut self, _cx: &Cx, info: &mut HeaderInfo) {
        if let Some(tree) = &self.tree {
            let files = tree.file_count();
            let sha = tree.sha.as_deref().map(short_sha).unwrap_or("");
            info.subtitle = format!(
                "{} \u{B7} {}{}{} file{}",
                self.repo,
                sha,
                if sha.is_empty() { "" } else { " \u{B7} " },
                files,
                if files == 1 { "" } else { "s" }
            );
        }
        // The branch picker, as the other tabs' pickers are.
        if info.buttons.len() < HEADER_BUTTONS {
            info.buttons.push(HeaderButton {
                label: format!("\u{2387} {} \u{25BE}", self.shown_ref()),
                action: self.base + A_BRANCH,
                enabled: true,
                tip: Some("Browse another branch".to_string()),
                ..Default::default()
            });
        }
    }

    fn place(&mut self, cx: &Cx, content: &RECT, scroll_y: i32, shown: bool) {
        // The line a finder opened, once its file is laid out: scrolled to after this layout, not inside it.
        if shown
            && self.goto_scroll
            && self.goto_y.is_some()
            && let Some(hwnd) = cx.hwnd()
        {
            self.goto_scroll = false;
            // SAFETY: a timer on the host pane's window, killed in `timer` or `destroy`.
            unsafe { SetTimer(Some(hwnd), self.timer, 1, None) };
        }
        let Some(find) = self.find else { return };
        let pane = cx.pane();
        match pane {
            Some(pane) if shown && self.find_laid => {
                // SAFETY: sets the current theme font on our own child edit.
                unsafe {
                    SendMessageW(find, WM_SETFONT, Some(WPARAM(font(FontId::Body).0 as usize)), Some(LPARAM(0)));
                }
                pane.place_clipped(find, &self.find_rc, content, scroll_y);
            }
            _ => {
                // SAFETY: hides our own child edit.
                let _ = unsafe { ShowWindow(find, SW_HIDE) };
            }
        }
    }

    fn action(&mut self, cx: &Cx, action: i32, arg: isize, pt: POINT) -> bool {
        if action < self.base || action >= self.base + ACTIONS {
            return false;
        }
        match action - self.base {
            A_ROW => {
                let Some(tree) = &mut self.tree else { return true };
                let Some(e) = usize::try_from(arg).ok().and_then(|i| tree.entries.get_mut(i)) else { return true };
                if e.folder {
                    e.open = !e.open;
                    relayout(cx);
                } else {
                    let path = e.path.clone();
                    self.open_at(cx, &path, 0);
                }
            }
            A_RESULT => self.open_result(cx, arg.max(0) as usize),
            A_TAB => {
                if (arg as usize) < self.tabs.len() && arg >= 0 {
                    self.goto_path = None;
                    self.activate(cx, Some(arg as usize));
                    self.state_save();
                    relayout(cx);
                }
            }
            A_MODE => {
                self.set_mode(cx, arg.max(0) as usize);
                if let Some(find) = self.find {
                    // SAFETY: focuses our own child edit.
                    let _ = unsafe { SetFocus(Some(find)) };
                }
            }
            A_INDEX_RETRY => {
                self.index_error = None;
                self.index_sync(cx);
                relayout(cx);
            }
            A_TAB_CLOSE => {
                if arg >= 0 {
                    self.tab_close(cx, arg as usize);
                }
                self.state_save();
                relayout(cx);
            }
            A_BRANCH => {
                if cx.pane().is_some() {
                    self.pick_branch(cx, pt);
                }
            }
            A_OPEN_GITHUB => {
                if let Some(url) = self.active_file().and_then(|f| f.file.url.clone()).filter(|u| safe_web_url(u)) {
                    open_web_url(&url);
                }
            }
            A_COPY => {
                if let (Some(content), Some(hwnd)) = (self.active_file().and_then(|f| f.file.content.clone()), cx.hwnd()) {
                    copy_to_clipboard(hwnd, &content);
                }
            }
            A_RETRY => {
                self.error = None;
                self.load(cx);
                relayout(cx);
            }
            A_RETRY_FILE => {
                if let Some(i) = self.active_index() {
                    self.file_ensure(cx, i, true);
                    relayout(cx);
                }
            }
            A_FOCUS_FIND => {
                if let Some(find) = self.find {
                    // SAFETY: focuses our own child edit.
                    let _ = unsafe { SetFocus(Some(find)) };
                }
            }
            A_ARCHIVE => {
                let git_ref = self.archive_ref().map(str::to_owned);
                let done = self.host.deliver(cx, |p, cx, req| p.archive.done(cx, req));
                self.archive.start(&self.repo, git_ref.as_deref(), done);
                cx.relayout();
            }
            A_CLEAR_FIND => {
                self.find_clear();
                relayout(cx);
            }
            _ => {}
        }
        true
    }

    fn context(&mut self, cx: &Cx, action: i32, arg: isize, pt: POINT) -> bool {
        if (action != self.base + A_TAB && action != self.base + A_TAB_CLOSE) || arg < 0 || arg as usize >= self.tabs.len() || cx.pane().is_none() {
            return false;
        }
        self.tab_menu(cx, arg as usize, pt);
        true
    }

    fn command(&mut self, cx: &Cx, id: i32, code: i32) -> bool {
        let Some(find) = self.find.filter(|_| id == ID_FIND) else { return false };
        if code == EN_CHANGE {
            // SAFETY: the buffer is as long as the text plus its terminator.
            let text = unsafe {
                let n = GetWindowTextLengthW(find).max(0) as usize;
                let mut buf = vec![0u16; n + 1];
                let got = GetWindowTextW(find, &mut buf).max(0) as usize;
                wide_to_utf8(&buf[..got.min(n)])
            };
            self.query = (!text.is_empty()).then_some(text);
            self.pick = 0;
            self.find_update();
            relayout(cx);
        } else if (code == EN_SETFOCUS || code == EN_KILLFOCUS)
            && let Some(pane) = cx.pane()
        {
            pane.repaint();
        }
        true
    }

    fn key(&mut self, cx: &Cx, vk: u32, ctrl: bool, shift: bool) -> bool {
        let Some(mode) = mode_for_key(vk, ctrl, shift) else { return false };
        let Some(find) = self.find else { return false };
        self.set_mode(cx, mode);
        if let Some(pane) = cx.pane() {
            pane.scroll_to_top();
        }
        // SAFETY: focuses and selects in our own child edit.
        unsafe {
            let _ = SetFocus(Some(find));
            SendMessageW(find, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
        }
        true
    }

    fn timer(&mut self, cx: &Cx, id: usize) -> bool {
        if id != self.timer {
            return false;
        }
        let Some(pane) = cx.pane() else { return false };
        // SAFETY: the one-shot timer `place` set on the pane's window.
        let _ = unsafe { KillTimer(Some(pane.hwnd()), id) };
        if let Some(y) = self.goto_y {
            pane.scroll_to(y);
        }
        true
    }

    fn destroy(&mut self, cx: &Cx) {
        self.req = None;
        self.req_branches = None;
        self.archive.request = None;
        // What was read so far is kept for next time.
        self.index_drop();
        if let Some(hwnd) = cx.hwnd() {
            // SAFETY: the tab's own timer on the pane's window.
            let _ = unsafe { KillTimer(Some(hwnd), self.timer) };
        }
        self.tabs.clear();
        if let Some(find) = self.find.take() {
            // SAFETY: our own child edit; its subclass frees its data on WM_NCDESTROY.
            let _ = unsafe { DestroyWindow(find) };
        }
    }
}
