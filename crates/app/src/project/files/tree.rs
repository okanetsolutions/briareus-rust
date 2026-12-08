//! Port of app/project_files_tree.c: reading the tree and the branches, the saved branch and tabs, the tree's rows
//! and the branch picker.

use super::internal::*;
use super::offered;
use crate::doc::Doc;
use crate::project::{cache_store, relayout};
use crate::screens::Cx;
use crate::store::{self, Request, request_error_into};
use crate::theme::{DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, DT_WORDBREAK, FontId, blend, px, theme};
use briareus_core::json::Json;
use briareus_core::repo::RepoTree;
use briareus_core::strutil::utf8_to_wide;
use windows::Win32::Foundation::{POINT, RECT};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, MENU_ITEM_FLAGS, MF_CHECKED, MF_GRAYED, MF_STRING, TPM_RETURNCMD, TPM_RIGHTALIGN,
    TPM_TOPALIGN, TrackPopupMenu,
};
use windows::core::PCWSTR;

/// A row of the tree: a chevron and folder for a folder, a page for a file, then its name.
struct RowData {
    name: String,
    depth: i32,
    folder: bool,
    open: bool,
    selected: bool,
}

impl ProjectFiles {
    /// The ref files are read at: the commit the tree was read at, else the branch picked.
    pub(crate) fn files_ref(&self) -> Option<String> {
        match &self.tree {
            Some(tree) => Some(tree.sha.clone().unwrap_or_else(|| tree.git_ref.clone())),
            None => self.git_ref.clone(),
        }
    }

    pub(crate) fn shown_ref(&self) -> String {
        if let Some(r) = &self.git_ref {
            return r.clone();
        }
        if let Some(tree) = &self.tree
            && !tree.git_ref.is_empty()
        {
            return tree.git_ref.clone();
        }
        self.default_branch.clone().unwrap_or_else(|| "default branch".to_string())
    }

    // MARK: - Saved state

    // The branch and the open tabs are kept on disk per repository, as the other tabs' pickers are.
    pub(crate) fn state_key(&self) -> String {
        format!("repo-files:{}", self.repo)
    }

    pub(crate) fn state_save(&self) {
        let mut saved = Json::object();
        if let Some(r) = &self.git_ref {
            saved.set_str("ref", Some(r));
        }
        let mut tabs = Json::array();
        for t in &self.tabs {
            tabs.push(Json::string(t.path.clone()));
        }
        saved.set("tabs", tabs);
        saved.set_num("active", self.active.map_or(-1.0, |a| a as f64));
        saved.set_num("mode", self.mode as f64);
        cache_store(&self.state_key(), &saved);
    }

    /// Where the tree last read at a branch (`None` for the default one) is kept, to show at once next time.
    pub(crate) fn tree_key(&self, git_ref: Option<&str>) -> String {
        format!("repo-tree:{}@{}", self.repo, git_ref.unwrap_or(""))
    }

    /// Keeps the server's answer for the branch, written off the UI thread; one too large is not kept.
    fn tree_cache_store(&self, result: &Json) {
        // Signed out, or refused (a 401): the cache was just cleared, and the repository is not written back.
        if !store::connected() {
            return;
        }
        let Some(cache) = store::with_store(|s| s.cache.clone()) else { return };
        let key = self.tree_key(self.git_ref.as_deref());
        let result = result.clone();
        store::async_run_cache(
            move || {
                if let Some(text) = result.serialize_bounded(true, TREE_CACHE_MAX_BYTES) {
                    cache.store_bytes(text.as_bytes(), &key);
                }
            },
            |_| {},
        );
    }

    /// Reads the tree kept for the branch, off the UI thread; shown only while the server has not answered.
    fn tree_cache_load(&mut self, cx: &Cx) {
        let Some(cache) = store::with_store(|s| s.cache.clone()) else { return };
        let seq = self.tree_seq;
        let key = self.tree_key(self.git_ref.as_deref());
        let done = self.host.deliver(cx, move |p: &mut ProjectFiles, cx, found: Option<RepoTree>| p.tree_cached(cx, seq, found));
        store::async_run_cache(
            move || {
                RepoTree::parse(&Json::parse(&cache.bytes(&key)?)?)
            },
            done,
        );
    }

    fn tree_cached(&mut self, cx: &Cx, seq: u64, found: Option<RepoTree>) {
        // Another branch was picked since, or the server answered first.
        if seq != self.tree_seq || self.req.is_none() {
            return;
        }
        let Some(tree) = found else { return };
        self.tree_show(cx, tree, false);
    }

    /// Shows a tree read for the branch picked, keeping the folders unfolded, and reads the open file at its commit.
    /// The index is brought only to a `fresh` tree's commit: a cached one may be behind the branch.
    fn tree_show(&mut self, cx: &Cx, mut tree: RepoTree, fresh: bool) {
        // The folders unfolded stay so in the tree read again, or at another branch where it has them.
        if let Some(old) = &self.tree {
            for e in old.entries.iter().filter(|e| e.open) {
                if let Some(k) = tree.find(&e.path) {
                    tree.entries[k].open = true;
                }
            }
        }
        if let Some(i) = self.active.filter(|&i| i < self.tabs.len()) {
            tree.reveal(&self.tabs[i].path);
        }
        self.tree = Some(tree);
        self.tree_ref = self.git_ref.clone();
        self.find_update();
        // The open file is read again when the tree is at another commit; the other tabs when they are shown.
        if let Some(i) = self.active_index() {
            self.file_ensure(cx, i, true);
        }
        if fresh {
            self.index_sync(cx);
        }
        relayout(cx);
    }

    fn tree_done(&mut self, cx: &Cx, req: Request) {
        self.req = None;
        self.loaded = true;
        if !req.ok {
            request_error_into(&mut self.error, &req);
            relayout(cx);
            return;
        }
        let Some(tree) = req.result.as_ref().and_then(RepoTree::parse) else {
            self.error = Some("The server returned an unexpected response.".to_string());
            relayout(cx);
            return;
        };
        self.error = None;
        if let Some(result) = &req.result {
            self.tree_cache_store(result);
        }
        self.tree_show(cx, tree, true);
    }

    pub(crate) fn load(&mut self, cx: &Cx) {
        if !offered() {
            return;
        }
        self.req = None;
        let mut args = Json::object();
        args.set_str("repo", Some(&self.repo));
        if let Some(r) = &self.git_ref {
            args.set_str("ref", Some(r));
        }
        let done = self.host.deliver(cx, |p: &mut ProjectFiles, cx, req: Request| p.tree_done(cx, req));
        self.req = Some(store::call("repo_tree", args, 0, done));
        self.tree_seq += 1;
        // With no tree yet for this branch, the one kept last time is shown until the server answers.
        if self.tree.is_none() || self.tree_ref != self.git_ref {
            self.tree_cache_load(cx);
        }
    }

    fn branches_done(&mut self, cx: &Cx, req: Request) {
        self.req_branches = None;
        // Read or refused, it is not asked again until the refresh: the picker then offers the default branch alone.
        self.branches_read = true;
        if !req.ok {
            return;
        }
        let result = req.result.unwrap_or_default();
        self.branches = result.get("branches").dup_strings();
        self.default_branch = result.get("defaultBranch").dup_str();
        relayout(cx);
    }

    /// C `project_files_open`: the tree and the branches, unless read already.
    pub(crate) fn open_tab(&mut self, cx: &Cx) {
        if !self.loaded && self.req.is_none() {
            self.load(cx);
        }
        if !self.branches_read && self.req_branches.is_none() && store::supports("branches") {
            let mut args = Json::object();
            args.set_str("repo", Some(&self.repo));
            let done = self.host.deliver(cx, |p: &mut ProjectFiles, cx, req: Request| p.branches_done(cx, req));
            self.req_branches = Some(store::call("branches", args, 0, done));
        }
    }

    /// C `project_files_refresh`.
    pub(crate) fn refresh_tab(&mut self, cx: &Cx) {
        // Every tab is read again once the tree says at which commit, failed ones included.
        for t in &mut self.tabs {
            t.error = None;
            t.read_at = None;
        }
        self.branches_read = false;
        self.load(cx);
        self.open_tab(cx);
        relayout(cx);
    }

    pub(crate) fn layout_tree(&self, doc: &mut Doc, x: i32, w: i32) {
        let t = theme();
        let Some(tree) = &self.tree else { return };
        let selected = self.active_index().map(|i| self.tabs[i].path.as_str());
        if tree.entries.is_empty() {
            doc.text(x + px(8), w - px(16), "This branch has no files.", FontId::Footnote, t.muted, DT_LEFT | DT_SINGLELINE);
            return;
        }
        let mut i = 0;
        while i < tree.entries.len() {
            let e = &tree.entries[i];
            let d = RowData {
                name: e.name().to_string(),
                depth: e.depth,
                folder: e.folder,
                open: e.open,
                selected: !e.folder && selected == Some(e.path.as_str()),
            };
            let k = doc.custom(x, w, px(24), Box::new(move |doc, it, cv, rc| paint_row(&d, doc.item_hovered(it), cv, rc)), self.base + A_ROW, i as isize);
            if let Some(it) = doc.item_mut(k) {
                it.hover_fill = false;
            }
            i = if e.folder && !e.open { tree.skip(i) } else { i + 1 };
        }
        if tree.truncated {
            doc.space(px(8));
            doc.text(
                x + px(8),
                w - px(16),
                "GitHub lists only the first 100,000 entries of this repository; the rest are left out.",
                FontId::Caption2,
                t.warn,
                DT_LEFT | DT_WORDBREAK,
            );
        }
    }

    // MARK: - Actions

    fn set_ref(&mut self, cx: &Cx, git_ref: Option<String>) {
        if git_ref == self.git_ref {
            return;
        }
        self.index_drop();
        self.git_ref = git_ref;
        self.state_save();
        self.find_clear();
        self.load(cx);
        relayout(cx);
    }

    pub(crate) fn pick_branch(&mut self, cx: &Cx, pt: POINT) {
        let Some(hwnd) = cx.hwnd() else { return };
        let first = match &self.default_branch {
            Some(d) => format!("Default branch ({d})"),
            None => "Default branch".to_string(),
        };
        let checked = |on: bool| if on { MF_CHECKED } else { MENU_ITEM_FLAGS(0) };
        // SAFETY: a popup menu made, tracked and destroyed here; every string outlives the AppendMenuW that copies it.
        let chosen = unsafe {
            let Ok(menu) = CreatePopupMenu() else { return };
            let wf = utf8_to_wide(&first);
            let _ = AppendMenuW(menu, MF_STRING | checked(self.git_ref.is_none()), 1, PCWSTR(wf.as_ptr()));
            if !self.branches_read {
                let note = if store::supports("branches") { "Loading branches\u{2026}" } else { "No other branches to pick" };
                let wn = utf8_to_wide(note);
                let _ = AppendMenuW(menu, MF_STRING | MF_GRAYED, 0, PCWSTR(wn.as_ptr()));
            }
            for (i, b) in self.branches.iter().enumerate() {
                if Some(b) == self.default_branch.as_ref() {
                    continue;
                }
                let wb = utf8_to_wide(b);
                let _ = AppendMenuW(menu, MF_STRING | checked(self.git_ref.as_ref() == Some(b)), 2 + i, PCWSTR(wb.as_ptr()));
            }
            let chosen = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTALIGN | TPM_TOPALIGN, pt.x, pt.y, None, hwnd, None);
            let _ = DestroyMenu(menu);
            chosen.0 as usize
        };
        if chosen == 1 {
            self.set_ref(cx, None);
        } else if chosen >= 2 && chosen - 2 < self.branches.len() {
            let b = self.branches[chosen - 2].clone();
            self.set_ref(cx, Some(b));
        }
    }
}

fn paint_row(d: &RowData, hovered: bool, cv: &mut crate::canvas::Canvas, rc: &RECT) {
    let t = theme();
    if d.selected || hovered {
        let fill = if d.selected { blend(t.accent, t.canvas, 0.16) } else { t.raise };
        cv.fill_round_rect(rc, px(6), fill, fill);
    }
    let mut x = rc.left + px(6) + d.depth * px(16);
    if d.folder {
        let c = RECT { left: x, top: rc.top, right: x + px(14), bottom: rc.bottom };
        cv.draw_glyph(if d.open { '\u{E70D}' } else { '\u{E76C}' }, &c, FontId::IconSmall, t.muted);
        x += px(16);
        let g = RECT { left: x, top: rc.top, right: x + px(16), bottom: rc.bottom };
        cv.draw_glyph('\u{E8B7}', &g, FontId::IconSmall, t.accent);
    } else {
        x += px(16);
        let g = RECT { left: x, top: rc.top, right: x + px(16), bottom: rc.bottom };
        cv.draw_glyph('\u{E8A5}', &g, FontId::IconSmall, t.muted);
    }
    x += px(20);
    let mut r = RECT { left: x, top: rc.top, right: rc.right - px(6), bottom: rc.bottom };
    let font = if d.selected { FontId::FootnoteSemibold } else { FontId::Footnote };
    cv.draw_text(&d.name, &mut r, font, t.ink, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX);
}
