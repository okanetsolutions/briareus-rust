//! Port of app/screen_projects_rows.c: the project row with its session count and busy dot, the "All projects" back
//! row, and a conversation's row as the dashboard lists it.

use super::internal::ACT_FOLD_SESSION;
use crate::canvas::{Canvas, text_width};
use crate::doc::{Doc, Item, Paint};
use crate::theme::{DT_LEFT, DT_RIGHT, DT_SINGLELINE, DT_VCENTER, DT_END_ELLIPSIS, FontId, format_relative, px, theme};
use briareus_core::models::{Session, board_date_parse};
use windows::Win32::Foundation::RECT;

// MARK: - Projects

struct ProjectRowData {
    name: String,
    count: i32,
    busy: bool,
    selected: bool,
    chevron: bool,
}

fn paint_project_row(d: &ProjectRowData, doc: &Doc, item: &Item, cv: &mut Canvas, rc: &RECT) {
    let t = theme();
    if doc.item_hovered(item) || d.selected {
        cv.fill_round_rect(rc, px(8), t.raise, t.raise);
    }
    let mut right = rc.right - px(8);
    if d.chevron {
        let mut c = RECT { left: right - px(6), right, ..*rc };
        cv.draw_text("\u{203A}", &mut c, FontId::Caption2, t.muted, DT_RIGHT | DT_VCENTER | DT_SINGLELINE);
        right -= px(6) + px(8);
    }
    let n = d.count.to_string();
    let nw = text_width(&n, FontId::Caption);
    let mut cr = RECT { left: right - nw, right, ..*rc };
    cv.draw_text(&n, &mut cr, FontId::Caption, t.muted, DT_RIGHT | DT_VCENTER | DT_SINGLELINE);
    right -= nw + px(8);
    if d.busy {
        cv.draw_status_dot(right - px(4), (rc.top + rc.bottom) / 2, "running");
        right -= px(7) + px(8);
    }
    let mut tr = RECT { left: rc.left + px(8), right, ..*rc };
    cv.draw_text(&d.name, &mut tr, FontId::Subheadline, t.ink, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
}

/// A project in the list: its name, its conversations' count, a dot while one works, and a chevron when it opens
/// (C `screen_projects_doc_project_row`).
pub fn doc_project_row(doc: &mut Doc, w: i32, name: &str, count: i32, busy: bool, selected: bool, chevron: bool, h: i32, action: i32, arg: isize) -> usize {
    let d = ProjectRowData { name: name.to_string(), count, busy, selected, chevron };
    let i = doc.custom(0, w, h, Box::new(move |doc, item, cv, rc| paint_project_row(&d, doc, item, cv, rc)), action, arg);
    // What find, copy and tests see.
    doc.items[i].text = Some(name.to_string());
    i
}

/// `‹ All projects` (C `screen_projects_paint_back_row`).
pub fn paint_back_row(doc: &Doc, item: &Item, cv: &mut Canvas, rc: &RECT) {
    let t = theme();
    let hovered = doc.item_hovered(item);
    if hovered {
        cv.fill_round_rect(rc, px(8), t.raise, t.raise);
    }
    let c = if hovered { t.ink } else { t.muted };
    let mut a = RECT { left: rc.left + px(8), right: rc.left + px(8) + px(8), ..*rc };
    cv.draw_text("\u{2039}", &mut a, FontId::Footnote, c, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
    let mut tr = RECT { left: a.right + px(6), ..*rc };
    cv.draw_text("All projects", &mut tr, FontId::Caption, c, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
}

// MARK: - Conversations

/// A conversation as the dashboard lists it: its mark, title, and a line of provider, branch, state and age.
struct SessionRowData {
    title: String,
    provider: String,
    branch: String,
    state: String,
    ago: String,
    pr_state: Option<String>,
    lit: bool,
    select_mode: bool,
    picked: bool,
    orchestrator: bool,
    zeus: bool,
    indent: i32,
}

impl SessionRowData {
    fn branch_text(&self) -> &str {
        if self.orchestrator {
            if self.zeus { "\u{26A1} zeus" } else { "\u{1F9ED} orchestrator" }
        } else {
            &self.branch
        }
    }
}

fn chip_w(text: &str) -> i32 {
    px(5) * 2 + text_width(text, FontId::Caption2) + 2
}

/// Lays the metadata chips out at `width`, wrapping as `flex-wrap` does; returns the height and the rectangles
/// (relative to the line's origin; empty for a part left out).
fn meta_layout(d: &SessionRowData, width: i32) -> (i32, [RECT; 4]) {
    // provider chip, branch chip (at most 45% wide), state, age; `gap-2` between them, 20px lines.
    let (lh, gap) = (px(20), px(8));
    let (mut x, mut y) = (0, 0);
    let branch = d.branch_text();
    let mut widths = [
        chip_w(&d.provider),
        if branch.is_empty() { 0 } else { chip_w(branch) },
        text_width(&d.state, FontId::Caption),
        text_width(&d.ago, FontId::Caption),
    ];
    if widths[1] > width * 45 / 100 {
        widths[1] = width * 45 / 100;
    }
    let mut rects = [RECT::default(); 4];
    for i in 0..4 {
        if widths[i] == 0 {
            continue;
        }
        // The state and its age wrap as one, so "waiting" never sits a line above "11h ago".
        let need = widths[i] + if i == 2 && widths[3] != 0 { gap + widths[3] } else { 0 };
        let joined = i == 3 && rects[2].right > rects[2].left;
        if x > 0 && !joined && x + need > width {
            x = 0;
            y += lh;
        }
        rects[i] = RECT { left: x, top: y, right: x + widths[i], bottom: y + lh };
        x += widths[i] + gap;
    }
    (y + lh, rects)
}

/// GitHub's pull request mark, drawn in 13px: a branch with a commit at each end and the merge ring beside it.
fn draw_pr_mark(cv: &mut Canvas, x: i32, y: i32, color: u32) {
    let s = px(13);
    let w = px(1) + 1;
    let (lx, top, bottom, rx) = (x + s * 3 / 13, y + s * 3 / 13, y + s * 11 / 13, x + s * 10 / 13);
    cv.draw_thick_line(lx, top, lx, bottom, color, w);
    cv.draw_thick_line(rx, bottom, rx, y + s * 5 / 13, color, w);
    cv.draw_thick_line(rx, y + s * 4 / 13, x + s * 6 / 13, y + s * 4 / 13, color, w);
    let r = s * 2 / 13 + 1;
    cv.fill_circle(lx, top, r, color);
    cv.fill_circle(lx, bottom, r, color);
    cv.fill_circle(rx, bottom, r, color);
}

fn paint_session_row(d: &SessionRowData, doc: &Doc, item: &Item, cv: &mut Canvas, rc: &RECT) {
    let t = theme();
    let hovered = doc.item_hovered(item);
    if hovered || d.lit {
        cv.fill_round_rect(rc, px(8), t.raise, t.raise);
    }
    let (mut x, top) = (rc.left + px(8), rc.top + px(7));
    if d.select_mode {
        let bx = RECT { left: x, top: top + px(4), right: x + px(13), bottom: top + px(4) + px(13) };
        let (fill, border) = if d.picked { (t.accent, t.accent) } else { (t.field, t.line_strong) };
        cv.fill_round_rect(&bx, px(2), fill, border);
        if d.picked {
            cv.draw_check_mark(&bx, t.on_accent);
        }
        x += px(13) + px(8);
    }
    // A worker's indent, then the fold gutter and the gap after it.
    x += d.indent + px(8) + px(8);
    let (right, line_h) = (rc.right - px(8), px(23));
    // Line one: the mark and the title.
    let mark_w = if let Some(pr) = &d.pr_state {
        let c = match pr.as_str() {
            "open" => t.ok,
            "merged" => t.accent,
            "closed" => t.danger,
            _ => t.muted,
        };
        draw_pr_mark(cv, x, top + (line_h - px(13)) / 2, c);
        px(13)
    } else {
        cv.draw_status_dot(x + px(3), top + line_h / 2, &d.state);
        px(7)
    };
    let mut l1 = RECT { left: x + mark_w + px(7), top, right, bottom: top + line_h };
    cv.draw_text(&d.title, &mut l1, FontId::Subheadline, t.ink, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
    // Line two: the chips, wrapped as they were measured.
    let (_, rects) = meta_layout(d, right - x);
    let my = top + line_h + px(2);
    let texts = [d.provider.as_str(), d.branch_text(), d.state.as_str(), d.ago.as_str()];
    for i in 0..4 {
        let r0 = rects[i];
        if r0.right <= r0.left {
            continue;
        }
        let mut r = RECT { left: x + r0.left, top: my + r0.top, right: x + r0.right, bottom: my + r0.bottom };
        if i < 2 {
            let chip = RECT { top: r.top + px(1), bottom: r.bottom - px(1), ..r };
            cv.fill_round_rect(&chip, px(4), if hovered || d.lit { t.raise } else { t.sidebar }, t.line);
            let mut tr = RECT { left: chip.left + px(5), right: chip.right - px(5) + 2, ..chip };
            cv.draw_text(texts[i], &mut tr, FontId::Caption2, t.muted, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
        } else {
            cv.draw_text(texts[i], &mut r, FontId::Caption, t.muted, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
        }
    }
}

/// The dashboard's `sessionState`: an idle conversation with a question up is "waiting".
fn session_state(s: &Session) -> String {
    if s.status() == "idle" && s.raw.get("awaitingAnswer").bool_is(true) {
        return "waiting".to_string();
    }
    s.status().to_string()
}

fn session_age(s: &Session) -> String {
    s.raw.get("createdAt").str().and_then(board_date_parse).map(format_relative).unwrap_or_default()
}

/// A conversation's row (C `screen_projects_doc_dashboard_session_row`). `depth` indents a worker under its
/// orchestrator; `fold` is `None` for a conversation with no workers on the list, else whether they are hidden, and
/// draws the chevron that toggles them.
pub fn doc_dashboard_session_row(doc: &mut Doc, w: i32, s: &Session, lit: bool, select_mode: bool, picked: bool, action: i32, arg: isize, depth: i32, fold: Option<bool>) {
    let raw = &s.raw;
    let pr = raw.get("prStatus");
    let pr_state = pr.get("state").str().map(|st| if st == "open" && pr.get("draft").bool_is(true) { "draft".to_string() } else { st.to_string() });
    let d = SessionRowData {
        title: s.display_title().to_string(),
        provider: s.provider().unwrap_or("").to_string(),
        branch: raw.get("branch").str_nonempty().unwrap_or("").to_string(),
        state: session_state(s),
        ago: session_age(s),
        pr_state,
        lit,
        select_mode,
        picked,
        orchestrator: raw.get("orchestrator").bool_is(true) || raw.get("zeus").bool_is(true),
        zeus: raw.get("zeus").bool_is(true),
        indent: depth.min(4) * px(14),
    };
    let gutter = px(8) + if select_mode { px(13) + px(8) } else { 0 } + d.indent;
    let x = gutter + px(16);
    let (meta_h, _) = meta_layout(&d, w - x - px(8));
    let h = px(7) + px(23) + px(2) + meta_h + px(7);
    let top = doc.y;
    let title = d.title.clone();
    let i = doc.custom(0, w, h, Box::new(move |doc, item, cv, rc| paint_session_row(&d, doc, item, cv, rc)), action, arg);
    doc.items[i].text = Some(title);
    let Some(folded) = fold else { return };
    // Over the row's gutter, beside its title line, so it takes the click before the row does.
    let rc = RECT { left: gutter, top: top + px(7), right: gutter + px(16), bottom: top + px(7) + px(23) };
    let paint = move |doc: &Doc, item: &Item, cv: &mut Canvas, rc: &RECT| {
        let t = theme();
        let color = if doc.item_hovered(item) { t.ink } else { t.muted };
        cv.draw_glyph(if folded { '\u{E76C}' } else { '\u{E70D}' }, rc, FontId::IconSmall, color);
    };
    let k = doc.add(&rc, Paint::Custom(Box::new(paint)));
    let it = &mut doc.items[k];
    it.action = ACT_FOLD_SESSION;
    it.arg = arg;
    it.hand = true;
    it.tip = Some(if folded { "Show workers" } else { "Hide workers" }.to_string());
}
