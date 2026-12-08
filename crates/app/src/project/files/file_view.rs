//! Port of app/project_files_file_view.c: the open files as tabs, and the one shown with its numbered, coloured lines.

use super::internal::*;
use super::search::{paint_clear, paint_lit};
use crate::canvas::{Canvas, font_height, text_width};
use crate::doc::{ButtonSpec, ButtonStyle, Doc, DocSpan, Paint};
use crate::project::relayout;
use crate::screens::Cx;
use crate::store::{self, Request, request_error_into};
use crate::theme::{Color, DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_RIGHT, DT_SINGLELINE, DT_VCENTER, DT_WORDBREAK, FontId, blend, px, rgb, theme};
use briareus_core::board::safe_web_url;
use briareus_core::highlight::{CodeKind, CodeLexer, code_language_name, code_language_of};
use briareus_core::json::Json;
use briareus_core::repo::{RepoFile, repo_lines};
use briareus_core::sftp::sftp_format_size;
use windows::Win32::Foundation::RECT;

/// An editor tab: the file's name, lit when it is the one shown; its ✕ is an item of its own over it.
struct TabData {
    name: String,
    active: bool,
}

// MARK: - Open files

impl FileTab {
    fn forget_lines(&mut self) {
        self.lines.clear();
        self.tokens.clear();
        self.first.clear();
        self.widest = 0;
    }

    /// Splits the text into lines and colours them, carrying a block comment or a long string from line to line.
    pub(crate) fn prepare(&mut self) {
        self.forget_lines();
        let Some(text) = &self.file.content else { return };
        let bytes = text.as_bytes();
        self.lines = repo_lines(text);
        let mut lexer = CodeLexer::new(Some(code_language_of(&self.path)));
        let mut first = Vec::with_capacity(self.lines.len() + 1);
        let mut tokens = Vec::new();
        let mut widest = 0;
        for l in &self.lines {
            first.push(tokens.len());
            let line = &bytes[l.start..l.start + l.len];
            tokens.extend(lexer.line(line));
            // Its width in columns, tabs stopping every four as code_line lays them.
            let mut col = 0usize;
            for &c in line {
                if c == b'\t' {
                    col += 4 - col % 4;
                } else if c & 0xC0 != 0x80 {
                    col += 1;
                }
            }
            widest = widest.max(col);
        }
        first.push(tokens.len());
        self.first = first;
        self.tokens = tokens;
        self.widest = widest;
    }
}

impl ProjectFiles {
    /// Where a file read at a commit is kept: it never changes there. The path goes in as a hash, keeping the cache's
    /// file name short; the answer's own path is checked when it is read back.
    pub(crate) fn file_key(repo: &str, commit: &str, path: &str) -> String {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for &b in path.as_bytes() {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
        format!("repo-file:{repo}@{commit}:{h:016x}")
    }

    /// Keeps a text file read at a commit, written off the UI thread.
    fn file_cache_store(&self, commit: &str, path: &str, result: &Json) {
        // Signed out, or refused (a 401): the cache was just cleared, and the repository is not written back.
        if !store::connected() {
            return;
        }
        let Some(cache) = store::with_store(|s| s.cache.clone()) else { return };
        let key = Self::file_key(&self.repo, commit, path);
        let result = result.clone();
        store::async_run_cache(
            move || {
                if let Some(text) = result.serialize_bounded(true, FILE_CACHE_MAX_BYTES) {
                    cache.store_bytes(text.as_bytes(), &key);
                }
            },
            |_| {},
        );
    }

    fn file_cached(&mut self, cx: &Cx, id: u64, commit: String, found: Option<RepoFile>) {
        let Some(index) = self.tabs.iter().position(|t| t.id == id) else { return };
        let f = &mut self.tabs[index];
        // Let go: the tree moved to another commit since, and that read is under way.
        if f.cache_at.as_deref() != Some(commit.as_str()) {
            return;
        }
        f.cache_at = None;
        match found.filter(|file| file.path == f.path) {
            Some(file) => {
                f.file = file;
                f.loaded = true;
                f.error = None;
                f.read_at = Some(commit);
                f.prepare();
                relayout(cx);
            }
            None => self.file_fetch(cx, index),
        }
    }

    fn file_done(&mut self, cx: &Cx, id: u64, commit: Option<String>, req: Request) {
        if let (Some(commit), Some(result)) = (&commit, &req.result)
            && req.ok
            && let Some(f) = self.tabs.iter().find(|t| t.id == id)
        {
            self.file_cache_store(commit, &f.path, result);
        }
        let Some(f) = self.tabs.iter_mut().find(|t| t.id == id) else { return };
        f.req = None;
        if !req.ok {
            request_error_into(&mut f.error, &req);
            relayout(cx);
            return;
        }
        let Some(file) = req.result.as_ref().and_then(RepoFile::parse) else {
            f.error = Some("The server returned an unexpected response.".to_string());
            relayout(cx);
            return;
        };
        f.file = file;
        f.loaded = true;
        f.error = None;
        f.read_at = req.args.get("ref").dup_str();
        f.prepare();
        relayout(cx);
    }

    /// Reads the file when it has not been read at the tree's commit; a failed read waits for Try again.
    pub(crate) fn file_ensure(&mut self, cx: &Cx, index: usize, retry: bool) {
        let git_ref = self.files_ref();
        let has_tree = self.tree.is_some();
        let loaded = self.loaded;
        let commit = self.tree.as_ref().and_then(|t| t.sha.clone()).filter(|c| Some(c) == git_ref.as_ref());
        let Some(f) = self.tabs.get_mut(index) else { return };
        if f.req.is_some() || (!has_tree && !loaded) {
            return;
        }
        if f.cache_at.is_some() && f.cache_at == git_ref {
            return;
        }
        if f.error.is_some() && !retry {
            return;
        }
        if f.loaded && f.read_at == git_ref {
            return;
        }
        f.error = None;
        // At a commit the file never changes: the copy kept from an earlier read is shown without asking the server.
        if let Some(commit) = commit
            && let Some(cache) = store::with_store(|s| s.cache.clone())
        {
            let key = Self::file_key(&self.repo, &commit, &f.path);
            f.cache_at = Some(commit.clone());
            let id = f.id;
            let done = self.host.deliver(cx, move |p: &mut ProjectFiles, cx, found: Option<RepoFile>| p.file_cached(cx, id, commit, found));
            store::async_run_cache(move || RepoFile::parse(&Json::parse(&cache.bytes(&key)?)?), done);
            return;
        }
        self.file_fetch(cx, index);
    }

    /// Asks the server for the file at the tree's commit.
    fn file_fetch(&mut self, cx: &Cx, index: usize) {
        let git_ref = self.files_ref();
        let commit = self.tree.as_ref().and_then(|t| t.sha.clone()).filter(|c| Some(c) == git_ref.as_ref());
        let Some(f) = self.tabs.get_mut(index) else { return };
        f.cache_at = None;
        let mut args = Json::object();
        args.set_str("repo", Some(&self.repo));
        args.set_str("path", Some(&f.path));
        if let Some(r) = &git_ref {
            args.set_str("ref", Some(r));
        }
        let id = f.id;
        let done = self.host.deliver(cx, move |p: &mut ProjectFiles, cx, req: Request| p.file_done(cx, id, commit, req));
        f.req = Some(store::call("repo_file", args, 0, done));
    }

    /// C `project_files_activate`: shows the tab (`None` for none), its row revealed and its file read.
    pub(crate) fn activate(&mut self, cx: &Cx, index: Option<usize>) {
        let Some(index) = index.filter(|&i| i < self.tabs.len()) else {
            self.active = None;
            return;
        };
        self.active = Some(index);
        if let Some(tree) = &mut self.tree {
            tree.reveal(&self.tabs[index].path);
        }
        self.file_ensure(cx, index, false);
    }

    /// Adds a tab for `path`; its index.
    pub(crate) fn tab_add(&mut self, path: &str) -> usize {
        self.next_tab_id += 1;
        self.tabs.push(FileTab { id: self.next_tab_id, path: path.to_string(), ..Default::default() });
        self.tabs.len() - 1
    }

    pub(crate) fn tab_close(&mut self, cx: &Cx, index: usize) {
        if index >= self.tabs.len() {
            return;
        }
        // Dropping it cancels its read.
        self.tabs.remove(index);
        // The tab to the right takes its place, as an editor's do; the last one's left neighbour.
        self.active = match self.active {
            Some(a) if a > index => Some(a - 1),
            Some(a) if a == index => (!self.tabs.is_empty()).then(|| index.min(self.tabs.len() - 1)),
            other => other,
        };
        self.activate(cx, self.active);
    }

    /// Opens a file as a tab, or shows the tab it already has; past MAX_TABS the oldest other tab closes.
    pub(crate) fn open_path(&mut self, cx: &Cx, path: &str) {
        if let Some(i) = self.tabs.iter().position(|t| t.path == path) {
            self.activate(cx, Some(i));
            self.state_save();
            relayout(cx);
            return;
        }
        if self.tabs.len() >= MAX_TABS {
            self.tab_close(cx, if self.active == Some(0) { 1 } else { 0 });
        }
        let i = self.tab_add(path);
        self.activate(cx, Some(i));
        self.state_save();
        if let Some(pane) = cx.pane() {
            pane.scroll_to_top();
        }
        relayout(cx);
    }
}

fn paint_tab(d: &TabData, hovered: bool, cv: &mut Canvas, rc: &RECT) {
    let t = theme();
    let fill = if d.active {
        t.raise
    } else if hovered {
        blend(t.raise, t.canvas, 0.5)
    } else {
        t.canvas
    };
    cv.fill_round_rect(rc, px(6), fill, if d.active { t.line } else { fill });
    if d.active {
        let bar = RECT { left: rc.left + px(6), top: rc.bottom - px(2), right: rc.right - px(6), bottom: rc.bottom };
        cv.fill_rect(&bar, t.accent);
    }
    let mut r = RECT { left: rc.left + px(10), top: rc.top, right: rc.right - px(26), bottom: rc.bottom };
    let (font, color) = if d.active { (FontId::FootnoteSemibold, t.ink) } else { (FontId::Footnote, t.muted) };
    cv.draw_text(&d.name, &mut r, font, color, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX);
}

/// Line numbers for a block of lines, painted together.
fn paint_gutter(first: usize, count: usize, row_h: i32, cv: &mut Canvas, rc: &RECT) {
    let t = theme();
    for i in 0..count {
        let number = (first + i + 1).to_string();
        let mut r = RECT { left: rc.left, top: rc.top + i as i32 * row_h, right: rc.right - px(12), bottom: rc.top + (i as i32 + 1) * row_h };
        cv.draw_text(&number, &mut r, FontId::MonoSmall, t.tertiary, DT_RIGHT | DT_VCENTER | DT_SINGLELINE);
    }
}

/// The colours of a token, Darcula's in the dark and the light theme's otherwise.
pub(crate) fn code_color(kind: CodeKind) -> Color {
    let t = theme();
    let dark = t.dark;
    match kind {
        CodeKind::Keyword => if dark { rgb(0xCC, 0x78, 0x32) } else { rgb(0x00, 0x33, 0xB3) },
        CodeKind::String => if dark { rgb(0x6A, 0x87, 0x59) } else { rgb(0x06, 0x7D, 0x17) },
        CodeKind::Comment => if dark { rgb(0x80, 0x80, 0x80) } else { rgb(0x8C, 0x8C, 0x8C) },
        CodeKind::Number => if dark { rgb(0x68, 0x97, 0xBB) } else { rgb(0x17, 0x50, 0xEB) },
        CodeKind::Type => if dark { rgb(0xE8, 0xBF, 0x6A) } else { rgb(0x37, 0x1F, 0x80) },
        CodeKind::Variable => if dark { rgb(0x98, 0x76, 0xAA) } else { rgb(0x87, 0x10, 0x94) },
        CodeKind::Plain => t.text,
    }
}

impl ProjectFiles {
    /// The open files as tabs, wrapping, then the active file's Copy and Open on GitHub; each tab closes with its ✕, or
    /// from its menu (right click).
    pub(crate) fn layout_tabs(&self, doc: &mut Doc, x: i32, w: i32) {
        let h = px(32);
        let mut tx = x;
        let mut ty = doc.y;
        for (i, f) in self.tabs.iter().enumerate() {
            let name = f.path.rsplit_once('/').map_or(f.path.as_str(), |(_, n)| n).to_string();
            let tw = (text_width(&name, FontId::FootnoteSemibold) + px(40)).min(px(260));
            if tx > x && tx + tw > x + w {
                tx = x;
                ty += h + px(4);
            }
            let rc = RECT { left: tx, top: ty, right: tx + tw, bottom: ty + h };
            let d = TabData { name, active: self.active == Some(i) };
            let k = doc.add(&rc, Paint::Custom(Box::new(move |doc, it, cv, rc| paint_tab(&d, doc.item_hovered(it), cv, rc))));
            if let Some(it) = doc.item_mut(k) {
                it.action = self.base + A_TAB;
                it.arg = i as isize;
                it.hover_fill = false;
                it.tip = Some(f.path.clone());
            }
            let c = RECT { left: rc.right - px(24), top: rc.top + px(6), right: rc.right - px(6), bottom: rc.bottom - px(6) };
            let ci = doc.add(&c, paint_clear());
            if let Some(it) = doc.item_mut(ci) {
                it.action = self.base + A_TAB_CLOSE;
                it.arg = i as isize;
                it.hand = true;
                it.tip = Some("Close".to_string());
            }
            tx += tw + px(4);
        }
        // Copy and Open on GitHub follow the tabs, as an editor's tab bar actions do; they wrap below when the row is full.
        let f = self.active_file();
        let mut buttons = Vec::new();
        if let Some(f) = f {
            if f.file.content.is_some() {
                buttons.push(ButtonSpec { glyph: '\u{E8C8}', text: "Copy".into(), style: ButtonStyle::Plain, action: self.base + A_COPY, arg: 0, enabled: true });
            }
            if f.file.url.as_deref().is_some_and(safe_web_url) {
                buttons.push(ButtonSpec {
                    glyph: '\u{E8A7}',
                    text: "Open on GitHub".into(),
                    style: ButtonStyle::Plain,
                    action: self.base + A_OPEN_GITHUB,
                    arg: 0,
                    enabled: true,
                });
            }
        }
        if !buttons.is_empty() {
            // The room they need, measured as button_row lays out plain buttons: the lead-in, each width, 6px gaps.
            let mut need = px(8) + px(6) * (buttons.len() as i32 - 1);
            for b in &buttons {
                need += text_width(&b.text, FontId::Caption) + px(2);
            }
            if tx > x && x + w - tx < need {
                tx = x;
                ty += h + px(4);
            }
            doc.y = ty + (h - font_height(FontId::Footnote) - px(12)) / 2;
            doc.button_row(tx + px(8), x + w - tx - px(8), &buttons);
            if doc.y > ty + h {
                return;
            }
        }
        doc.y = ty + h;
    }

    /// The file shown: its path and size, then its numbered lines, or why it has none.
    pub(crate) fn layout_file(&mut self, cx: &Cx, doc: &mut Doc, x: i32, w: i32) {
        let t = theme();
        let Some(i) = self.active_index() else {
            doc.empty_state(x, w, '\u{E8A5}', "No file open", Some("Pick a file in the tree, or press Ctrl+P and type a few letters of its name."));
            return;
        };
        self.file_ensure(cx, i, false);
        let f = &self.tabs[i];
        // The path, and what is known of the file.
        let mut meta = String::new();
        if f.loaded {
            meta.push_str(&sftp_format_size(f.file.size));
            if f.file.content.is_some() {
                let n = f.lines.len();
                meta.push_str(&format!(
                    " \u{B7} {n} line{} \u{B7} {}",
                    if n == 1 { "" } else { "s" },
                    code_language_name(code_language_of(&f.path))
                ));
            }
        }
        doc.text(x, w, &f.path, FontId::MonoSmall, t.ink, DT_LEFT | DT_WORDBREAK);
        if !meta.is_empty() {
            doc.space(px(2));
            doc.text(x, w, &meta, FontId::Caption2, t.secondary, DT_LEFT | DT_SINGLELINE);
        }
        doc.space(px(8));
        if let Some(error) = &f.error {
            doc.notice(x, w, error);
            doc.space(px(8));
            doc.button(x, 0, "Try again", ButtonStyle::Bordered, self.base + A_RETRY_FILE, 0, f.req.is_none());
            return;
        }
        if !f.loaded || (f.req.is_some() && f.file.content.is_none()) {
            doc.loading(x, w, Some("Loading the file\u{2026}"));
            return;
        }
        let Some(text) = &f.file.content else {
            let size = sftp_format_size(f.file.size);
            let (glyph, title, detail) = if f.file.too_large {
                ('\u{E7BA}', "This file is too large to show", format!("At {size} it is over the 1 MB the server sends. Open it on GitHub to read it."))
            } else {
                ('\u{E8A5}', "This file is binary", format!("It does not read as text ({size}). Open it on GitHub to see it."))
            };
            doc.empty_state(x, w, glyph, title, Some(&detail));
            return;
        };
        let line_count = f.lines.len();
        if line_count == 0 {
            doc.text(x, w, "This file is empty.", FontId::Footnote, t.muted, DT_LEFT | DT_SINGLELINE);
            return;
        }
        // The lines on a monospaced grid: one character's advance, in hundredths of a pixel, from a hundred of them.
        let mut advance = text_width(&"0".repeat(100), FontId::MonoSmall);
        if advance <= 0 {
            advance = px(7) * 100;
        }
        let row_h = font_height(FontId::MonoSmall) + px(3);
        let digits = line_count.to_string().len() as i32;
        let gutter = digits * advance / 100 + px(24);
        let code_x = x + 1 + gutter;
        let text_w = (f.widest as i64 * advance as i64 / 100) as i32 + px(24);
        let right = (code_x + text_w).max(x + w);
        let bx = doc.box_begin(x, w, 0, t.raise, t.line, px(8));
        if let Some(it) = doc.item_mut(bx) {
            it.hover_fill = false;
        }
        doc.space(px(6));
        let lit = if self.goto_path.as_deref() == Some(f.path.as_str()) { self.goto_line.clamp(1, line_count as i32) } else { 0 };
        let mut spans: Vec<DocSpan> = Vec::new();
        for (li, line) in f.lines.iter().enumerate() {
            if li % GUTTER_BLOCK == 0 {
                let count = (line_count - li).min(GUTTER_BLOCK);
                let gr = RECT { left: x + 1, top: doc.y, right: x + 1 + gutter, bottom: doc.y + count as i32 * row_h };
                doc.add(&gr, Paint::Custom(Box::new(move |_doc, _it, cv, rc| paint_gutter(li, count, row_h, cv, rc))));
            }
            spans.clear();
            spans.extend(f.tokens[f.first[li]..f.first[li + 1]].iter().map(|tk| DocSpan { start: tk.start, len: tk.len, color: code_color(tk.kind) }));
            let rc = RECT { left: code_x, top: doc.y, right: right - px(12), bottom: doc.y + row_h };
            if lit == li as i32 + 1 {
                let lr = RECT { left: x + 1, top: doc.y, right: right - 1, bottom: doc.y + row_h };
                doc.add(&lr, paint_lit());
                // A few lines above it stay in view.
                self.goto_y = Some((doc.y - row_h * 4).max(0));
            }
            let s = text.get(line.start..line.start + line.len).unwrap_or("");
            doc.code_line(&rc, s, &spans, FontId::MonoSmall, advance);
            doc.y += row_h;
        }
        doc.space(px(6));
        doc.box_end(bx, 0);
        // Long lines scroll sideways: the box grows to the widest one.
        if right > x + w {
            if let Some(it) = doc.item_mut(bx) {
                it.rc.right = right;
            }
            if right > doc.content_width {
                doc.content_width = right;
            }
        }
    }
}
