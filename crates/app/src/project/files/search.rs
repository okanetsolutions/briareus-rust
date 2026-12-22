//! Port of app/project_files_search.c: the four finders over the tree and the index, their edit, results and picker.

use super::internal::*;
use crate::canvas::{Canvas, text_width};
use crate::doc::{Doc, Paint};
use crate::project::{TabHost, relayout};
use crate::screens::{Cx, WeakScreen};
use crate::theme::{
    Color, DT_CENTER, DT_END_ELLIPSIS, DT_EXPANDTABS, DT_LEFT, DT_NOPREFIX, DT_PATH_ELLIPSIS, DT_SINGLELINE, DT_VCENTER,
    DT_WORDBREAK, FontId, blend, edit_line_height, font, px, rgb, theme, theme_apply_control,
};
use briareus_core::repo::repo_find_files;
use briareus_core::repo_index::{RepoIndexFile, RepoTextHit, SymbolKind, repo_index_find_symbols, repo_index_find_text};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetFocus, GetKeyState, SetFocus, VK_CONTROL, VK_DOWN, VK_ESCAPE, VK_F5, VK_MENU, VK_RETURN, VK_SHIFT, VK_UP};
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, GetParent, HMENU, SendMessageW, SetWindowTextW, WINDOW_EX_STYLE, WINDOW_STYLE, WM_CHAR, WM_KEYDOWN, WM_MOUSEWHEEL,
    WM_NCDESTROY, WM_SETFONT, WS_CHILD, WS_TABSTOP,
};
use windows::core::{PCWSTR, w};

pub(crate) const EM_SETSEL: u32 = 0x00B1;
pub(crate) const EM_SETCUEBANNER: u32 = 0x1501;
const ES_AUTOHSCROLL: u32 = 0x0080;

/// A finder's result: a file's name and folder, a declaration's name and where it is (a letter in its kind's colour
/// before it, as PhpStorm's C, m and K), or a line holding the text searched for and where it is.
struct ResultData {
    name: String,
    detail: String,
    badge: Option<char>,
    badge_color: Color,
    picked: bool,
    line: bool,
}

pub(crate) const FIND_TITLES: [&str; FIND_MODES] = ["Classes", "Files", "Symbols", "Text"];

const FIND_CUES: [PCWSTR; FIND_MODES] =
    [w!("Go to class (Ctrl+N)"), w!("Go to file (Ctrl+Shift+N)"), w!("Go to symbol (Ctrl+Shift+Alt+N)"), w!("Find in files (Ctrl+Shift+F)")];

fn key_down(vk: windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY) -> bool {
    // SAFETY: a plain keyboard state query.
    unsafe { GetKeyState(vk.0 as i32) < 0 }
}

// MARK: - Finding

impl ProjectFiles {
    pub(crate) fn find_update(&mut self) {
        self.results.clear();
        self.hits.clear();
        self.text_total = 0;
        let Some(query) = self.query.clone().filter(|q| !q.is_empty()) else {
            self.pick = 0;
            return;
        };
        if self.mode == FIND_FILES {
            if let Some(tree) = &self.tree {
                self.results = repo_find_files(tree, &query, MAX_RESULTS);
            }
        } else if self.mode == FIND_TEXT {
            if query.len() >= 2 {
                let (hits, total) = repo_index_find_text(&self.index, &query, MAX_HITS);
                self.hits = hits;
                self.text_total = total;
            }
        } else {
            // While files come in, the declarations are worked out again now and then, not for each one.
            if self.symbols_stale && self.symbols_at.is_none_or(|at| at.elapsed().as_millis() >= SYMBOLS_EVERY_MS) {
                self.symbols_refresh();
            }
            self.results = repo_index_find_symbols(&self.index, &query, self.mode == FIND_CLASSES, MAX_RESULTS);
        }
        let count = self.result_count();
        if self.pick >= count {
            self.pick = count.saturating_sub(1);
        }
    }

    /// How many results the finder lists.
    pub(crate) fn result_count(&self) -> usize {
        if self.mode == FIND_TEXT { self.hits.len() } else { self.results.len() }
    }

    pub(crate) fn find_clear(&mut self) {
        if let Some(find) = self.find {
            // SAFETY: our own child edit; its EN_CHANGE clears the query.
            let _ = unsafe { SetWindowTextW(find, w!("")) };
        }
        self.query = None;
        self.find_update();
    }

    /// Opens a file at a line, which shows lit once the file is laid out; 0 for its top.
    pub(crate) fn open_at(&mut self, cx: &Cx, path: &str, line: i32) {
        self.goto_path = (line > 0).then(|| path.to_string());
        self.goto_line = line;
        self.goto_scroll = line > 0;
        self.goto_y = None;
        self.open_path(cx, path);
    }

    pub(crate) fn open_result(&mut self, cx: &Cx, k: usize) {
        if k >= self.result_count() {
            return;
        }
        let (path, line) = if self.mode == FIND_FILES {
            let Some(tree) = &self.tree else { return };
            (tree.entries[self.results[k]].path.clone(), 0)
        } else if self.mode == FIND_TEXT {
            let hit = self.hits[k];
            (self.index.files[hit.file].path.clone(), hit.line)
        } else {
            let sym = &self.index.symbols[self.results[k]];
            (self.index.files[sym.file].path.clone(), sym.line)
        };
        // The query stays for Find in Files, so the next hit is a click away; the Go to finders close as PhpStorm's do.
        if self.mode != FIND_TEXT {
            self.find_clear();
        }
        if let Some(hwnd) = cx.hwnd() {
            // SAFETY: focuses the pane's own window.
            let _ = unsafe { SetFocus(Some(hwnd)) };
        }
        self.open_at(cx, &path, line);
    }

    pub(crate) fn set_mode(&mut self, cx: &Cx, mode: usize) {
        if mode >= FIND_MODES {
            return;
        }
        self.mode = mode;
        self.pick = 0;
        if let Some(find) = self.find {
            // SAFETY: our own child edit; the cue is a static string the edit copies.
            unsafe {
                SendMessageW(find, EM_SETCUEBANNER, Some(WPARAM(1)), Some(LPARAM(FIND_CUES[mode].as_ptr() as isize)));
            }
        }
        self.find_update();
        self.state_save();
        relayout(cx);
    }

    /// Moves the picked result down or up, wrapping.
    fn pick_step(&mut self, cx: &Cx, down: bool) {
        let n = self.result_count();
        if n > 0 {
            self.pick = (self.pick + if down { 1 } else { n - 1 }) % n;
            relayout(cx);
        }
    }
}

/// PhpStorm's keys: Ctrl+N a class, Ctrl+Shift+N a file (Ctrl+P too), Ctrl+Shift+Alt+N a symbol, Ctrl+Shift+F text
/// (C `project_files_mode_for_key`, which reads Alt from the keyboard).
pub fn mode_for_key(vk: u32, ctrl: bool, shift: bool) -> Option<usize> {
    mode_for_keys(vk, ctrl, shift, key_down(VK_MENU))
}

/// [`mode_for_key`] with Alt given.
pub fn mode_for_keys(vk: u32, ctrl: bool, shift: bool, alt: bool) -> Option<usize> {
    if !ctrl {
        return None;
    }
    let vk = char::from_u32(vk)?;
    if vk == 'N' {
        return if alt {
            shift.then_some(FIND_SYMBOLS)
        } else if shift {
            Some(FIND_FILES)
        } else {
            Some(FIND_CLASSES)
        };
    }
    if alt {
        return None;
    }
    match vk {
        'P' if !shift => Some(FIND_FILES),
        'O' if shift => Some(FIND_FILES),
        'F' if shift => Some(FIND_TEXT),
        _ => None,
    }
}

/// What the finder's subclass reaches the tab through: its host screen, and the tab in it.
struct FindHook {
    screen: WeakScreen,
    host: TabHost<ProjectFiles>,
}

impl FindHook {
    fn with(&self, f: impl FnOnce(&mut ProjectFiles, &Cx) + 'static) {
        if let Some(screen) = self.screen.upgrade() {
            self.host.call(&screen, f);
        }
    }
}

/// The finder's keys: the modes', Up and Down through the results, Enter opens one, Escape clears.
unsafe extern "system" fn find_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM, id: usize, data: usize) -> LRESULT {
    // SAFETY: `data` is the `Box<FindHook>` `find_ensure` gave this subclass; it lives until WM_NCDESTROY.
    unsafe {
        let hook = &*(data as *const FindHook);
        let ctrl = key_down(VK_CONTROL);
        let shift = key_down(VK_SHIFT);
        match msg {
            WM_KEYDOWN if wp.0 == VK_F5.0 as usize => {
                if let Ok(parent) = GetParent(hwnd) {
                    SendMessageW(parent, msg, Some(wp), Some(lp));
                }
                return LRESULT(0);
            }
            WM_KEYDOWN => {
                let vk = wp.0 as u32;
                if let Some(mode) = mode_for_key(vk, ctrl, shift) {
                    hook.with(move |p, cx| p.set_mode(cx, mode));
                    SendMessageW(hwnd, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
                    return LRESULT(0);
                }
                if vk == VK_DOWN.0 as u32 || vk == VK_UP.0 as u32 {
                    let down = vk == VK_DOWN.0 as u32;
                    hook.with(move |p, cx| p.pick_step(cx, down));
                    return LRESULT(0);
                }
                if vk == VK_RETURN.0 as u32 {
                    hook.with(|p, cx| {
                        let k = p.pick;
                        p.open_result(cx, k);
                    });
                    return LRESULT(0);
                }
                if vk == VK_ESCAPE.0 as u32 {
                    hook.with(|p, _| p.find_clear());
                    let _ = SetFocus(GetParent(hwnd).ok());
                    hook.with(|_, cx| relayout(cx));
                    return LRESULT(0);
                }
                if vk == 'A' as u32 && ctrl && !key_down(VK_MENU) {
                    SendMessageW(hwnd, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
                    return LRESULT(0);
                }
            }
            WM_CHAR => {
                // Enter, Escape and the control characters the shortcuts above leave behind (^N, ^P, ^O, ^F, ^A);
                // the rest reach the edit, so Ctrl+V, Ctrl+C, Ctrl+X and Ctrl+Z still paste, copy, cut and undo.
                if wp.0 == 0x0D || wp.0 == 0x1B {
                    return LRESULT(0);
                }
                if ctrl && matches!(wp.0, 0x0E | 0x10 | 0x0F | 0x06 | 0x01) {
                    return LRESULT(0);
                }
            }
            WM_MOUSEWHEEL => {
                if let Ok(parent) = GetParent(hwnd) {
                    SendMessageW(parent, msg, Some(wp), Some(lp));
                }
                return LRESULT(0);
            }
            WM_NCDESTROY => {
                let _ = RemoveWindowSubclass(hwnd, Some(find_proc), id);
                drop(Box::from_raw(data as *mut FindHook));
            }
            _ => {}
        }
        DefSubclassProc(hwnd, msg, wp, lp)
    }
}

impl ProjectFiles {
    fn find_ensure(&mut self, cx: &Cx) {
        if self.find.is_some() {
            return;
        }
        let Some(owner) = cx.hwnd() else { return };
        // SAFETY: a child edit of the pane, destroyed in `destroy`; its subclass frees its data on WM_NCDESTROY.
        unsafe {
            let module = GetModuleHandleW(None).ok().map(Into::into);
            let style = WS_CHILD | WS_TABSTOP | WINDOW_STYLE(ES_AUTOHSCROLL);
            let Ok(edit) = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("EDIT"),
                w!(""),
                style,
                0,
                0,
                10,
                10,
                Some(owner),
                Some(HMENU(ID_FIND as isize as _)),
                module,
                None,
            ) else {
                return;
            };
            SendMessageW(edit, WM_SETFONT, Some(WPARAM(font(FontId::Body).0 as usize)), Some(LPARAM(1)));
            SendMessageW(edit, EM_SETCUEBANNER, Some(WPARAM(1)), Some(LPARAM(FIND_CUES[self.mode.min(FIND_MODES - 1)].as_ptr() as isize)));
            let hook = Box::into_raw(Box::new(FindHook { screen: cx.screen().downgrade(), host: self.host.clone() })) as usize;
            if !SetWindowSubclass(edit, Some(find_proc), 0, hook).as_bool() {
                drop(Box::from_raw(hook as *mut FindHook));
            }
            theme_apply_control(edit);
            self.find = Some(edit);
        }
    }
}

// MARK: - Painting

/// The Go to File box, and the pull requests' search box; the edit sits over it.
pub(crate) fn paint_find(find: Option<HWND>, cv: &mut Canvas, rc: &RECT) {
    let t = theme();
    // SAFETY: a plain focus query.
    let focused = find.is_some_and(|f| unsafe { GetFocus() } == f);
    cv.fill_round_rect(rc, px(6), t.raise, if focused { t.accent_dim } else { t.line });
    let g = RECT { left: rc.left + px(10), top: rc.top, right: rc.left + px(26), bottom: rc.bottom };
    cv.draw_glyph('\u{E721}', &g, FontId::IconSmall, t.muted);
}

/// An ✕: clears the finder, or closes a tab.
pub(crate) fn paint_clear() -> Paint {
    Paint::Custom(Box::new(|doc, it, cv, rc| {
        let t = theme();
        cv.draw_glyph('\u{E711}', rc, FontId::IconSmall, if doc.item_hovered(it) { t.ink } else { t.muted });
    }))
}

fn paint_result(d: &ResultData, hovered: bool, cv: &mut Canvas, rc: &RECT) {
    let t = theme();
    if d.picked || hovered {
        let fill = if d.picked { blend(t.accent, t.canvas, 0.16) } else { t.raise };
        cv.fill_round_rect(rc, px(6), fill, fill);
    }
    let mut x = rc.left + px(8);
    let right = rc.right - px(6);
    if d.line {
        // The line, then its file and number under it.
        let mid = (rc.top + rc.bottom) / 2;
        let mut r = RECT { left: x, top: rc.top + px(2), right, bottom: mid + px(1) };
        cv.draw_text(&d.name, &mut r, FontId::MonoCaption2, t.ink, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX | DT_EXPANDTABS);
        let mut f = RECT { left: x, top: mid + px(1), right, bottom: rc.bottom - px(2) };
        cv.draw_text(&d.detail, &mut f, FontId::Caption2, t.muted, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_PATH_ELLIPSIS | DT_NOPREFIX);
        return;
    }
    let cy = (rc.top + rc.bottom) / 2;
    if let Some(badge) = d.badge {
        cv.fill_circle(x + px(7), cy, px(7), d.badge_color);
        let mut b = RECT { left: x, top: cy - px(7), right: x + px(14), bottom: cy + px(7) };
        cv.draw_text(&badge.to_string(), &mut b, FontId::TinySemibold, rgb(0xFF, 0xFF, 0xFF), DT_CENTER | DT_VCENTER | DT_SINGLELINE);
    } else {
        let g = RECT { left: x, top: rc.top, right: x + px(16), bottom: rc.bottom };
        cv.draw_glyph('\u{E8A5}', &g, FontId::IconSmall, t.muted);
    }
    x += px(22);
    let nw = text_width(&d.name, FontId::FootnoteSemibold);
    let mut n = RECT { left: x, top: rc.top, right, bottom: rc.bottom };
    cv.draw_text(&d.name, &mut n, FontId::FootnoteSemibold, t.ink, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX);
    if !d.detail.is_empty() && x + nw + px(8) < right {
        let mut f = RECT { left: x + nw + px(8), top: rc.top, right, bottom: rc.bottom };
        cv.draw_text(&d.detail, &mut f, FontId::Caption2, t.muted, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_PATH_ELLIPSIS | DT_NOPREFIX);
    }
}

/// A lit line: the one a finder opened.
pub(crate) fn paint_lit() -> Paint {
    Paint::Custom(Box::new(|_doc, _it, cv, rc| {
        let t = theme();
        cv.fill_rect(rc, blend(t.accent, t.raise, 0.18));
    }))
}

// MARK: - Layout

/// The text of a hit's line, its leading spaces dropped and cut at 200 bytes.
fn hit_line(f: &RepoIndexFile, h: &RepoTextHit) -> String {
    let s = f.content.as_bytes();
    let n = s.len();
    let mut start = h.start.min(n);
    while start < n && (s[start] == b' ' || s[start] == b'\t') {
        start += 1;
    }
    let mut end = start;
    while end < n && s[end] != b'\n' && s[end] != b'\r' && end - start < 200 {
        end += 1;
    }
    String::from_utf8_lossy(&s[start..end]).into_owned()
}

impl ProjectFiles {
    /// The Go to File box at (x, cursor), the edit over it; advances.
    pub(crate) fn layout_find(&mut self, cx: &Cx, doc: &mut Doc, x: i32, w: i32) {
        self.find_ensure(cx);
        let h = px(34);
        let fh = edit_line_height(FontId::Body);
        let bx = RECT { left: x, top: doc.y, right: x + w, bottom: doc.y + h };
        let find = self.find;
        let i = doc.add(&bx, Paint::Custom(Box::new(move |_doc, _it, cv, rc| paint_find(find, cv, rc))));
        if let Some(it) = doc.item_mut(i) {
            it.action = self.base + A_FOCUS_FIND;
            it.hover_fill = false;
        }
        let has_query = self.query.as_deref().is_some_and(|q| !q.is_empty());
        let clear_w = if has_query { px(28) } else { 0 };
        self.find_rc = RECT { left: x + px(32), top: bx.top + (h - fh) / 2, right: x + w - px(10) - clear_w, bottom: bx.top + (h - fh) / 2 + fh };
        self.find_laid = true;
        if clear_w > 0 {
            let c = RECT { left: x + w - px(8) - clear_w, top: bx.top, right: x + w - px(8), bottom: bx.bottom };
            let ci = doc.add(&c, paint_clear());
            if let Some(it) = doc.item_mut(ci) {
                it.action = self.base + A_CLEAR_FIND;
                it.hand = true;
                it.tip = Some("Clear".to_string());
            }
        }
        doc.y = bx.bottom;
    }

    pub(crate) fn layout_results(&self, doc: &mut Doc, x: i32, w: i32) {
        let t = theme();
        let query = self.query.as_deref().unwrap_or("");
        if self.mode == FIND_TEXT && query.len() < 2 {
            doc.text(x + px(8), w - px(16), "Type at least two characters.", FontId::Footnote, t.muted, DT_LEFT | DT_WORDBREAK);
            return;
        }
        let count = self.result_count();
        if count == 0 {
            const NONE: [&str; FIND_MODES] = ["No class matches.", "No file matches.", "No symbol matches.", "No line holds this text."];
            doc.text(x + px(8), w - px(16), NONE[self.mode], FontId::Footnote, t.muted, DT_LEFT | DT_WORDBREAK);
            return;
        }
        if self.mode == FIND_TEXT {
            let total = self.text_total;
            let line = if total > count {
                format!("{total} lines; the first {count} are listed")
            } else {
                format!("{total} line{}", if total == 1 { "" } else { "s" })
            };
            doc.text(x + px(8), w - px(16), &line, FontId::Caption2, t.secondary, DT_LEFT | DT_SINGLELINE);
            doc.space(px(4));
        }
        for k in 0..count {
            let mut h = px(26);
            let d = if self.mode == FIND_FILES {
                let Some(tree) = &self.tree else { return };
                let e = &tree.entries[self.results[k]];
                let name = e.name();
                let folder = e.path.len() - name.len();
                ResultData {
                    name: name.to_string(),
                    detail: e.path[..folder.saturating_sub(1)].to_string(),
                    badge: None,
                    badge_color: 0,
                    picked: false,
                    line: false,
                }
            } else if self.mode == FIND_TEXT {
                let hit = &self.hits[k];
                let f = &self.index.files[hit.file];
                h = px(38);
                ResultData {
                    name: hit_line(f, hit),
                    detail: format!("{}:{}", f.path, hit.line),
                    badge: None,
                    badge_color: 0,
                    picked: false,
                    line: true,
                }
            } else {
                let sym = &self.index.symbols[self.results[k]];
                let path = &self.index.files[sym.file].path;
                let detail = match &sym.container {
                    Some(c) => format!("{c} \u{B7} {path}:{}", sym.line),
                    None => format!("{path}:{}", sym.line),
                };
                let (badge, badge_color) = match sym.kind {
                    SymbolKind::Class => ('C', rgb(0x3B, 0x7C, 0xD6)),
                    SymbolKind::Function => (if sym.container.is_some() { 'm' } else { 'f' }, rgb(0xD0, 0x6F, 0x2A)),
                    SymbolKind::Constant => ('K', rgb(0x8E, 0x5C, 0xC4)),
                };
                ResultData { name: sym.name.clone(), detail, badge: Some(badge), badge_color, picked: false, line: false }
            };
            let tip = if self.mode == FIND_FILES {
                self.tree.as_ref().map(|tree| tree.entries[self.results[k]].path.clone())
            } else {
                Some(d.detail.clone())
            };
            let d = ResultData { picked: k == self.pick, ..d };
            let i = doc.custom(x, w, h, Box::new(move |doc, it, cv, rc| paint_result(&d, doc.item_hovered(it), cv, rc)), self.base + A_RESULT, k as isize);
            if let Some(it) = doc.item_mut(i) {
                it.hover_fill = false;
                it.tip = tip;
            }
        }
        if self.mode != FIND_TEXT && count == MAX_RESULTS {
            doc.space(px(4));
            doc.text(x + px(8), w - px(16), "Only the 50 best matches are listed.", FontId::Caption2, t.tertiary, DT_LEFT | DT_WORDBREAK);
        }
    }

    /// The finders' picker, and what the index is doing: read from disk, catching up, filling, or how much it holds.
    pub(crate) fn layout_modes(&self, doc: &mut Doc, x: i32, w: i32) {
        let t = theme();
        doc.segments(x, w, &FIND_TITLES, Some(self.mode), self.base + A_MODE, 0, true);
        if let Some(error) = &self.index_error {
            doc.space(px(6));
            doc.notice(x, w, &format!("Indexing stopped: {error}"));
            doc.space(px(4));
            doc.button(x, 0, "Index again", crate::doc::ButtonStyle::Bordered, self.base + A_INDEX_RETRY, 0, self.target.is_none());
            return;
        }
        let status = if !self.index_read && self.loading.is_some() {
            Some("Reading the index\u{2026}".to_string())
        } else if self.target.is_some() && self.req_walk.is_some() {
            Some(format!("Looking for what changed since {}\u{2026}", short_sha(self.index_base().unwrap_or(""))))
        } else if self.target.is_some() {
            Some(format!("Indexing {} of {} files\u{2026}", self.fetched, self.queue.as_ref().map_or(0, Vec::len)))
        } else if self.mode != FIND_FILES && self.index_read && self.index.sha.is_some() {
            Some(format!(
                "{} files and {} declarations indexed at {}",
                self.index.count(),
                self.index.symbols.len(),
                short_sha(self.index.sha.as_deref().unwrap_or(""))
            ))
        } else {
            None
        };
        if let Some(status) = status {
            doc.space(px(6));
            let color = if self.target.is_some() { t.secondary } else { t.tertiary };
            doc.text(x + px(4), w - px(8), &status, FontId::Caption2, color, DT_LEFT | DT_WORDBREAK);
        }
    }
}
