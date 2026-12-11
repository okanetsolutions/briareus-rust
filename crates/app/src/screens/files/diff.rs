//! Port of app/screen_files_diff.c: the chosen file's header and diff, and the component's layout.

use super::internal::*;
use crate::canvas::{Canvas, font_height, measure_text, text_width};
use crate::doc::{ButtonSpec, ButtonStyle, Doc};
use crate::screens::Cx;
use crate::theme::{
    DT_BOTTOM, DT_EDITCONTROL, DT_EXPANDTABS, DT_LEFT, DT_NOCLIP, DT_NOPREFIX, DT_PATH_ELLIPSIS, DT_RIGHT, DT_SINGLELINE, DT_TOP,
    DT_VCENTER, DT_WORDBREAK, FontId, blend, px, theme,
};
use briareus_core::board::safe_web_url;
use briareus_core::diff::{DiffKind, DiffLine, diff_parse};
use briareus_core::models::PullFile;
use windows::Win32::Foundation::RECT;
use windows::Win32::UI::WindowsAndMessaging::SetTimer;

/// `.file-header`: the path in mono type, its diffstat, and the wrap and GitHub buttons.
struct FileHeadData {
    path: String,
    from: Option<String>,
    add: String,
    del: String,
}

/// C `screen_files_file_mark`: a file's status as a glyph and colour.
pub(crate) fn file_mark(file: &PullFile) -> MarkData {
    let t = theme();
    match file.status.as_deref() {
        Some("added") => MarkData { glyph: '\u{E710}', color: t.success },
        Some("removed") => MarkData { glyph: '\u{E738}', color: t.danger },
        Some("renamed") | Some("copied") => MarkData { glyph: '\u{E72A}', color: t.accent },
        _ => MarkData { glyph: '\u{E70F}', color: t.warning },
    }
}

fn paint_diff_row(l: &DiffLine, wrap: bool, cv: &mut Canvas, rc: &RECT) {
    let t = theme();
    if l.kind == DiffKind::Hunk || l.kind == DiffKind::Note {
        if l.kind == DiffKind::Hunk {
            cv.fill_rect(rc, blend(t.accent, t.raise, 0.08));
        }
        let mut r = RECT { left: rc.left + px(12), top: rc.top, right: rc.right - px(12), bottom: rc.bottom };
        let flow = if wrap { DT_WORDBREAK | DT_EDITCONTROL } else { DT_SINGLELINE };
        cv.draw_text(&l.text, &mut r, FontId::MonoCaption2, t.secondary, DT_LEFT | DT_VCENTER | flow | DT_NOCLIP);
        return;
    }
    let tint = match l.kind {
        DiffKind::Added => t.success,
        DiffKind::Removed => t.danger,
        _ => t.raise,
    };
    if l.kind != DiffKind::Context {
        cv.fill_rect(rc, blend(tint, t.raise, 0.13));
    }
    let n = if l.new_line != 0 { l.new_line } else { l.old_line };
    let number = if n != 0 { n.to_string() } else { String::new() };
    let mut nr = RECT { left: rc.left, top: rc.top, right: rc.left + px(40), bottom: rc.bottom };
    cv.draw_text(&number, &mut nr, FontId::MonoCaption2, t.tertiary, DT_RIGHT | DT_TOP | DT_SINGLELINE);
    let sign = match l.kind {
        DiffKind::Added => "+",
        DiffKind::Removed => "\u{2212}",
        _ => " ",
    };
    let mut sr = RECT { left: rc.left + px(48), top: rc.top, right: rc.left + px(60), bottom: rc.bottom };
    cv.draw_text(sign, &mut sr, FontId::MonoSmall, if l.kind == DiffKind::Context { t.secondary } else { tint }, DT_LEFT | DT_TOP | DT_SINGLELINE);
    let mut tr = RECT { left: rc.left + px(62), top: rc.top, right: rc.right - px(12), bottom: rc.bottom };
    let flow = if wrap { DT_WORDBREAK | DT_EDITCONTROL } else { DT_SINGLELINE | DT_NOCLIP };
    let text = if l.text.is_empty() { " " } else { l.text.as_str() };
    cv.draw_text(text, &mut tr, FontId::MonoSmall, t.text, DT_LEFT | DT_TOP | DT_EXPANDTABS | flow);
}

fn paint_file_head(d: &FileHeadData, cv: &mut Canvas, rc: &RECT) {
    let t = theme();
    let tint = blend(t.accent, t.raise, 0.06);
    cv.fill_round_rect(rc, px(7), tint, tint);
    let low = RECT { left: rc.left, top: (rc.top + rc.bottom) / 2, right: rc.right, bottom: rc.bottom };
    cv.fill_rect(&low, tint);
    cv.draw_line(rc.left, rc.bottom - 1, rc.right, rc.bottom - 1, t.line);
    let right = rc.right - px(12);
    let dw = text_width(&d.del, FontId::MonoSmall);
    let aw = text_width(&d.add, FontId::MonoSmall);
    let mut dr = RECT { left: right - dw, top: rc.top, right, bottom: rc.bottom };
    cv.draw_text(&d.del, &mut dr, FontId::MonoSmall, t.danger, DT_RIGHT | DT_VCENTER | DT_SINGLELINE);
    let dr_left = right - dw;
    let mut ar = RECT { left: dr_left - px(6) - aw, top: rc.top, right: dr_left - px(6), bottom: rc.bottom };
    let ar_left = ar.left;
    cv.draw_text(&d.add, &mut ar, FontId::MonoSmall, t.success, DT_RIGHT | DT_VCENTER | DT_SINGLELINE);
    let mut x = rc.left + px(12);
    let mid = (rc.top + rc.bottom) / 2;
    let g = RECT { left: x, top: rc.top, right: x + px(16), bottom: rc.bottom };
    cv.draw_glyph('\u{E8A5}', &g, FontId::IconSmall, t.muted);
    x += px(22);
    match &d.from {
        Some(from) => {
            let mut p = RECT { left: x, top: rc.top, right: ar_left - px(12), bottom: mid + px(1) };
            cv.draw_text(&d.path, &mut p, FontId::MonoSmall, t.ink, DT_LEFT | DT_BOTTOM | DT_SINGLELINE | DT_PATH_ELLIPSIS | DT_NOPREFIX);
            let mut q = RECT { left: x, top: mid + px(1), right: ar_left - px(12), bottom: rc.bottom };
            cv.draw_text(from, &mut q, FontId::MonoCaption2, t.muted, DT_LEFT | DT_TOP | DT_SINGLELINE | DT_PATH_ELLIPSIS | DT_NOPREFIX);
        }
        None => {
            let mut p = RECT { left: x, top: rc.top, right: ar_left - px(12), bottom: rc.bottom };
            cv.draw_text(&d.path, &mut p, FontId::MonoSmall, t.ink, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_PATH_ELLIPSIS | DT_NOPREFIX);
        }
    }
}

impl PullFiles {
    fn layout_diff(&mut self, doc: &mut Doc, x: i32, w: i32) {
        let t = theme();
        let Some(sel) = self.selected.filter(|&s| s < self.list.files.len()) else { return };
        if self.lines_for != Some(sel) {
            self.lines = self.list.files[sel].patch.as_deref().map(diff_parse).unwrap_or_default();
            self.lines_for = Some(sel);
        }
        let file = &self.list.files[sel];
        let bx = doc.box_begin(x, w, 0, t.raise, t.line, px(8));
        if let Some(it) = doc.item_mut(bx) {
            it.hover_fill = false;
        }
        let head = FileHeadData {
            path: file.filename.clone(),
            from: file.previous_filename.as_ref().map(|p| format!("renamed from {p}")),
            add: format!("+{}", file.additions.max(0)),
            del: format!("\u{2212}{}", file.deletions.max(0)),
        };
        let path = head.path.clone();
        let hi = doc.custom(x + 1, w - 2, px(40), Box::new(move |_doc, _it, cv, rc| paint_file_head(&head, cv, rc)), 0, 0);
        if let Some(it) = doc.item_mut(hi) {
            it.text = Some(path);
        }
        // The buttons under the header: wrap or scroll long lines, and the file on GitHub.
        doc.space(px(8));
        let mut buttons = Vec::new();
        if file.patch.is_some() {
            buttons.push(ButtonSpec {
                glyph: if self.wrap { '\u{E8E4}' } else { '\u{E8E3}' },
                text: if self.wrap { "Scroll long lines" } else { "Wrap long lines" }.to_string(),
                style: ButtonStyle::Plain,
                action: self.action_base + ACT_WRAP,
                arg: 0,
                enabled: true,
            });
        }
        if file.url.as_deref().is_some_and(safe_web_url) {
            buttons.push(ButtonSpec {
                glyph: '\u{E8A7}',
                text: "Open on GitHub".to_string(),
                style: ButtonStyle::Plain,
                action: self.action_base + ACT_OPEN_URL,
                arg: 0,
                enabled: true,
            });
        }
        if !buttons.is_empty() {
            doc.button_row(x + px(8), w - px(16), &buttons);
            doc.space(px(8));
        }
        if file.patch.is_none() {
            doc.label(x + px(12), w - px(24), '\u{E8A5}', "No diff available", FontId::SubheadlineSemibold, t.text);
            doc.space(px(6));
            doc.text(
                x + px(12),
                w - px(24),
                "GitHub returns no patch for binary files and very large changes.",
                FontId::Footnote,
                t.secondary,
                DT_WORDBREAK,
            );
            doc.space(px(8));
        }
        let mut widest = x + w;
        let mut rows = Vec::with_capacity(self.lines.len());
        for l in &self.lines {
            let meta = l.kind == DiffKind::Hunk || l.kind == DiffKind::Note;
            let font = if meta { FontId::MonoCaption2 } else { FontId::MonoSmall };
            let text_x = if meta { px(12) } else { px(62) };
            let mut h = if self.wrap {
                let text = if l.text.is_empty() { " " } else { l.text.as_str() };
                measure_text(text, w - 2 - text_x - px(12), font, DT_WORDBREAK | DT_EXPANDTABS)
            } else {
                let tw = x + 1 + text_x + text_width(&l.text, font) + px(24);
                widest = widest.max(tw);
                font_height(font)
            };
            h += if meta { px(if l.kind == DiffKind::Hunk { 12 } else { 4 }) } else { px(3) };
            let line = l.clone();
            let wrap = self.wrap;
            let i = doc.custom(x + 1, w - 2, h, Box::new(move |_doc, _it, cv, rc| paint_diff_row(&line, wrap, cv, rc)), 0, 0);
            if let Some(it) = doc.item_mut(i) {
                it.text = Some(l.text.clone());
            }
            rows.push(i);
        }
        if !self.lines.is_empty() {
            doc.space(px(6));
        }
        doc.box_end(bx, 0);
        if !self.wrap && widest > x + w {
            // Long lines scroll sideways: the rows and their box grow to the widest line.
            for i in rows {
                if let Some(it) = doc.item_mut(i) {
                    it.rc.right = widest - 1;
                }
            }
            if let Some(it) = doc.item_mut(bx) {
                it.rc.right = widest;
            }
            doc.content_width = doc.content_width.max(widest);
        }
    }

    /// C `pull_files_layout`: the component laid out `w` wide from content x `x` at the doc's cursor.
    pub fn layout_at(&mut self, cx: &Cx, doc: &mut Doc, x: i32, w: i32) {
        let t = theme();
        if self.changed {
            doc.label(x + px(4), w - px(8), '\u{E72C}', "This pull request changed while reading. Showing its latest revision.", FontId::Footnote, t.secondary);
            doc.space(px(10));
        }
        if let Some(error) = self.error.clone() {
            doc.notice(x + px(4), w - px(8), &error);
            doc.space(px(8));
            doc.button(x + px(4), 0, "Try again", ButtonStyle::Bordered, self.action_base + ACT_RETRY, 0, !self.loading);
            doc.space(px(12));
        }
        if self.list.pr.is_null() {
            if self.error.is_none() {
                doc.loading(x, w, Some("Loading changes\u{2026}"));
            }
            return;
        }
        self.archive.layout(doc, x, w, self.action_base + ACT_ARCHIVE, self.list.pr.get("headSha").str_nonempty());
        if self.list.files.is_empty() && self.list.next_page == 0 {
            doc.text(x + px(8), w - px(16), "No files changed", FontId::Callout, t.secondary, DT_WORDBREAK);
            return;
        }
        // The chosen file follows its path across revisions; the first file is chosen until then.
        if let Some(path) = &self.selected_path {
            self.selected = self.list.files.iter().position(|f| &f.filename == path);
        }
        if self.selected.is_none_or(|s| s >= self.list.files.len()) {
            self.selected = (!self.list.files.is_empty()).then_some(0);
        }
        let top = doc.y;
        if w >= px(720) {
            // Wide: the tree on the left, the diff on the right, as GitHub's `.pr-toolbar` layout.
            let tree_w = (w * 28 / 100).max(px(220)).min(px(320));
            let gap = px(16);
            let tree_first = doc.count();
            self.layout_tree(doc, x, tree_w);
            let tree_last = doc.count();
            let tree_bottom = doc.y;
            doc.y = top;
            self.layout_diff(doc, x + tree_w + gap, w - tree_w - gap);
            // The tree stays in view beside the diff and scrolls on its own, as GitHub's file tree does: the page is as
            // long as the diff, or the view's height when the tree needs that.
            let mut tree_h = tree_bottom - top;
            if let Some(pane) = cx.pane() {
                let view = pane.content_rect();
                tree_h = tree_h.min(view.bottom - view.top - px(24));
            }
            if doc.y < top + tree_h {
                doc.y = top + tree_h;
            }
            let limit = doc.y;
            doc.sticky(tree_first, tree_last, limit);
        } else {
            self.layout_tree(doc, x, w);
            doc.space(px(12));
            self.layout_diff(doc, x, w);
        }
        if self.list.next_page != 0 && self.error.is_none() {
            doc.space(px(8));
            doc.loading(x, w, Some("Loading more files\u{2026}"));
            if !self.loading
                && let Some(hwnd) = cx.hwnd()
            {
                // SAFETY: a one-shot timer on the host pane's window, killed in `timer` or `destroy`.
                unsafe { SetTimer(Some(hwnd), self.page_timer, 1, None) };
            }
        }
        if self.list.truncated {
            doc.space(px(8));
            doc.text(x + px(4), w - px(8), "GitHub lists only the first 3,000 files of this pull request.", FontId::Caption, t.secondary, DT_WORDBREAK);
        }
    }
}
