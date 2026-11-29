//! Port of app/screen_files_tree.c: the tree of changed paths, directories first, single-child directories joined.

use super::diff::file_mark;
use super::internal::*;
use crate::canvas::Canvas;
use crate::doc::Doc;
use crate::theme::{DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_PATH_ELLIPSIS, DT_SINGLELINE, DT_VCENTER, FontId, blend, px, theme};
use std::cmp::Ordering;
use windows::Win32::Foundation::RECT;

/// A row of the tree: a chevron and folder for a directory, the status mark for a file, then the name.
struct RowData {
    name: String,
    depth: i32,
    dir: bool,
    open: bool,
    selected: bool,
    mark: MarkData,
}

/// C `_stricmp`: bytes compared with ASCII letters folded to lower case.
fn stricmp(a: &str, b: &str) -> Ordering {
    a.bytes().map(|c| c.to_ascii_lowercase()).cmp(b.bytes().map(|c| c.to_ascii_lowercase()))
}

impl PullFiles {
    fn node_add(&mut self, name: &str, path: &str, file: Option<usize>, depth: i32) -> usize {
        self.nodes.push(TreeNode { name: name.to_string(), path: path.to_string(), file, dropped: false, kids: Vec::new(), depth });
        self.nodes.len() - 1
    }

    /// C `screen_files_tree_free`.
    pub(crate) fn tree_free(&mut self) {
        self.nodes.clear();
        self.tree_valid = false;
    }

    fn tree_sort(&mut self, index: usize) {
        let mut kids = std::mem::take(&mut self.nodes[index].kids);
        if kids.len() > 1 {
            let nodes = &self.nodes;
            kids.sort_by(|&a, &b| {
                let (x, y) = (&nodes[a], &nodes[b]);
                // Directories first.
                match (x.file.is_none(), y.file.is_none()) {
                    (true, false) => Ordering::Less,
                    (false, true) => Ordering::Greater,
                    _ => stricmp(&x.name, &y.name),
                }
            });
        }
        for &k in &kids {
            self.tree_sort(k);
        }
        self.nodes[index].kids = kids;
    }

    /// A directory whose only child is a directory takes it in: `src/Services/Export`.
    fn tree_compact(&mut self, index: usize) {
        loop {
            let n = &self.nodes[index];
            if !(n.file.is_none() && n.kids.len() == 1 && n.depth > 0) {
                break;
            }
            let only = n.kids[0];
            if self.nodes[only].file.is_some() {
                break;
            }
            let kids = std::mem::take(&mut self.nodes[only].kids);
            self.nodes[only].dropped = true;
            let (only_name, only_path) = (self.nodes[only].name.clone(), self.nodes[only].path.clone());
            let n = &mut self.nodes[index];
            n.name = format!("{}/{}", n.name, only_name);
            n.path = only_path;
            n.kids = kids;
        }
        let kids = self.nodes[index].kids.clone();
        for k in kids {
            self.tree_compact(k);
        }
    }

    fn tree_depths(&mut self, index: usize, depth: i32) {
        self.nodes[index].depth = depth;
        let kids = self.nodes[index].kids.clone();
        for k in kids {
            self.tree_depths(k, depth + 1);
        }
    }

    pub(crate) fn tree_build(&mut self) {
        self.tree_free();
        let root = self.node_add("", "", None, 0);
        for i in 0..self.list.files.len() {
            let path = self.list.files[i].filename.clone();
            let mut parent = root;
            let mut start = 0;
            while start < path.len() {
                let rest = &path[start..];
                let slash = rest.find('/');
                let n = slash.unwrap_or(rest.len());
                let part = &rest[..n];
                let full = &path[..start + n];
                let mut found = None;
                if slash.is_some() {
                    found = self.nodes[parent].kids.iter().copied().find(|&k| self.nodes[k].file.is_none() && self.nodes[k].name == part);
                }
                let found = match found {
                    Some(k) => k,
                    None => {
                        let depth = self.nodes[parent].depth + 1;
                        let k = self.node_add(part, full, if slash.is_some() { None } else { Some(i) }, depth);
                        self.nodes[parent].kids.push(k);
                        k
                    }
                };
                parent = found;
                start += n + usize::from(slash.is_some());
            }
        }
        self.tree_compact(root);
        self.tree_depths(root, 0);
        self.tree_sort(root);
        self.tree_files = self.list.files.len();
        self.tree_valid = true;
    }

    fn dir_collapsed(&self, path: &str) -> bool {
        self.collapsed.iter().any(|c| c == path)
    }

    /// C `screen_files_dir_toggle`: folds or unfolds the directory at `path`.
    pub(crate) fn dir_toggle(&mut self, path: &str) {
        if let Some(i) = self.collapsed.iter().position(|c| c == path) {
            self.collapsed.swap_remove(i);
            return;
        }
        self.collapsed.push(path.to_string());
    }

    fn layout_tree_node(&self, doc: &mut Doc, index: usize, x: i32, w: i32) {
        let n = &self.nodes[index];
        if n.dropped {
            return;
        }
        if n.depth > 0 {
            let dir = n.file.is_none();
            let open = dir && !self.dir_collapsed(&n.path);
            let mark = n.file.map(|f| file_mark(&self.list.files[f])).unwrap_or_default();
            let d = RowData { name: n.name.clone(), depth: n.depth - 1, dir, open, selected: !dir && n.file == self.selected, mark };
            let (action, arg) = match n.file {
                None => (self.action_base + ACT_TOGGLE, index as isize),
                Some(f) => (self.action_base + ACT_SELECT, f as isize),
            };
            let name = n.name.clone();
            let i = doc.custom(x, w, px(26), Box::new(move |doc, it, cv, rc| paint_tree_row(&d, doc.item_hovered(it), cv, rc)), action, arg);
            if let Some(it) = doc.item_mut(i) {
                it.hover_fill = false;
                it.text = Some(name);
            }
            doc.space(px(1));
            if dir && !open {
                return;
            }
        }
        for &k in &n.kids {
            self.layout_tree_node(doc, k, x, w);
        }
    }

    /// C `screen_files_layout_tree`.
    pub(crate) fn layout_tree(&mut self, doc: &mut Doc, x: i32, w: i32) {
        if !self.tree_valid || self.tree_files != self.list.files.len() {
            self.tree_build();
        }
        let count = self.list.files.len();
        let title = format!("{} file{}", count, if count == 1 { "" } else { "s" });
        doc.text(x + px(6), w - px(12), &title, FontId::CaptionSemibold, theme().muted, DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS);
        doc.space(px(6));
        if !self.nodes.is_empty() {
            self.layout_tree_node(doc, 0, x, w);
        }
    }
}

fn paint_tree_row(d: &RowData, hovered: bool, cv: &mut Canvas, rc: &RECT) {
    let t = theme();
    if d.selected || hovered {
        let fill = if d.selected { blend(t.accent, t.canvas, 0.16) } else { t.raise };
        cv.fill_round_rect(rc, px(6), fill, fill);
    }
    let mut x = rc.left + px(6) + d.depth * px(16);
    if d.dir {
        let c = RECT { left: x, top: rc.top, right: x + px(14), bottom: rc.bottom };
        cv.draw_glyph(if d.open { '\u{E70D}' } else { '\u{E76C}' }, &c, FontId::IconSmall, t.muted);
        x += px(16);
        let g = RECT { left: x, top: rc.top, right: x + px(16), bottom: rc.bottom };
        cv.draw_glyph('\u{E8B7}', &g, FontId::IconSmall, t.accent);
        x += px(20);
    } else {
        x += px(16);
        let g = RECT { left: x, top: rc.top, right: x + px(16), bottom: rc.bottom };
        cv.draw_glyph(d.mark.glyph, &g, FontId::IconSmall, d.mark.color);
        x += px(20);
    }
    let mut r = RECT { left: x, top: rc.top, right: rc.right - px(6), bottom: rc.bottom };
    let font = if d.selected { FontId::FootnoteSemibold } else { FontId::Footnote };
    cv.draw_text(&d.name, &mut r, font, t.ink, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_PATH_ELLIPSIS | DT_NOPREFIX);
}
