//! Port of app/screen_projects_rows.c: the project row with its session count and busy dot, the "All projects" back
//! row, and a conversation's row as the dashboard lists it.
//!
//! After the look-and-feel refresh: project rows carry a folder icon and a right-aligned count, the open project an
//! accent-tinted fill; a conversation is two lines (its dot and semibold title, then a muted "agent · branch · state ·
//! age"), with hairlines between rows and rounded hover and selection fills (sidebar_kit.rs).

use super::internal::{ACT_FOLD_SESSION, ACT_PIN_SESSION};
use crate::canvas::{Canvas, text_width};
use crate::doc::{Doc, Item, Paint};
use crate::sidebar_kit::{
    GLYPH_CHEVRON_LEFT, GLYPH_FOLDER, TINT_ROW, TINT_SCOPE, draw_hairline, draw_row_status_dot, paint_row_fill,
};
use crate::theme::{DT_END_ELLIPSIS, DT_LEFT, DT_RIGHT, DT_SINGLELINE, DT_VCENTER, FontId, format_relative, px, theme};
use briareus_core::models::{Session, board_date_parse};
use windows::Win32::Foundation::RECT;

// MARK: - Projects

/// A project row's height, in the list and as the open project's scope row.
pub const PROJECT_ROW_H: i32 = 44;

struct ProjectRowData {
    name: String,
    count: i32,
    busy: bool,
    selected: bool,
    chevron: bool,
}

fn paint_project_row(d: &ProjectRowData, doc: &Doc, item: &Item, cv: &mut Canvas, rc: &RECT) {
    let t = theme();
    paint_row_fill(cv, rc, doc.item_hovered(item), d.selected, TINT_SCOPE);
    let mut right = rc.right - px(12);
    if d.chevron {
        let mut c = RECT { left: right - px(6), right, ..*rc };
        cv.draw_text("\u{203A}", &mut c, FontId::Footnote, t.muted, DT_RIGHT | DT_VCENTER | DT_SINGLELINE);
        right -= px(6) + px(10);
    }
    let n = d.count.to_string();
    let nw = text_width(&n, FontId::Subheadline);
    let mut cr = RECT { left: right - nw, right, ..*rc };
    cv.draw_text(&n, &mut cr, FontId::Subheadline, if d.selected { t.ink } else { t.muted }, DT_RIGHT | DT_VCENTER | DT_SINGLELINE);
    right -= nw + px(10);
    if d.busy {
        draw_row_status_dot(cv, right - px(4), (rc.top + rc.bottom) / 2, "running");
        right -= px(8) + px(10);
    }
    let icon = RECT { left: rc.left + px(10), right: rc.left + px(10) + px(22), ..*rc };
    cv.draw_glyph(GLYPH_FOLDER, &icon, FontId::IconLarge, if d.selected { t.ink } else { t.muted });
    let mut tr = RECT { left: icon.right + px(10), right, ..*rc };
    cv.draw_text(&d.name, &mut tr, FontId::Body, t.ink, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
}

/// A project in the list: its folder icon and name, its conversations' count at the right, a dot while one works,
/// and a chevron when it opens (C `screen_projects_doc_project_row`).
pub fn doc_project_row(doc: &mut Doc, w: i32, name: &str, count: i32, busy: bool, selected: bool, chevron: bool, h: i32, action: i32, arg: isize) -> usize {
    let d = ProjectRowData { name: name.to_string(), count, busy, selected, chevron };
    let i = doc.custom(0, w, h, Box::new(move |doc, item, cv, rc| paint_project_row(&d, doc, item, cv, rc)), action, arg);
    // What find, copy and tests see.
    doc.items[i].text = Some(name.to_string());
    i
}

/// The back row's height.
pub const BACK_ROW_H: i32 = 40;

/// `‹ All projects`: a muted chevron and the label in ink (C `screen_projects_paint_back_row`).
pub fn paint_back_row(doc: &Doc, item: &Item, cv: &mut Canvas, rc: &RECT) {
    let t = theme();
    let hovered = doc.item_hovered(item);
    paint_row_fill(cv, rc, hovered, false, 0.0);
    let a = RECT { left: rc.left + px(10), right: rc.left + px(10) + px(22), ..*rc };
    cv.draw_glyph(GLYPH_CHEVRON_LEFT, &a, FontId::Icon, if hovered { t.ink } else { t.muted });
    let mut tr = RECT { left: a.right + px(10), ..*rc };
    cv.draw_text("All projects", &mut tr, FontId::Body, t.ink, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
}

// MARK: - Conversations

/// A conversation row's metrics: the padding above and below, and its two lines.
const SESSION_PAD: i32 = 9;
const SESSION_LINE1: i32 = 22;
const SESSION_LINE2: i32 = 19;

/// A conversation as the dashboard lists it: its mark, title, and a line of provider, branch, state and age.
struct SessionRowData {
    title: String,
    provider: String,
    project: String,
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

    /// The second line: "agent · branch · State · age", leaving out what is unknown. The age drops its " ago", as
    /// the mockup's "2m" does, so it survives the narrow sidebar's ellipsis more often.
    fn subtitle(&self) -> String {
        let mut chars = self.state.chars();
        let state = chars.next().map(|c| c.to_uppercase().chain(chars).collect::<String>()).unwrap_or_default();
        let age = self.ago.strip_suffix(" ago").unwrap_or(&self.ago);
        [self.project.as_str(), self.provider.as_str(), self.branch_text(), state.as_str(), age]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" \u{00B7} ")
    }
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
    let filled = paint_row_fill(cv, rc, doc.item_hovered(item), d.lit, TINT_ROW);
    let (mut x, top) = (rc.left + px(8), rc.top + px(SESSION_PAD));
    let line_h = px(SESSION_LINE1);
    if d.select_mode {
        let by = top + (line_h - px(13)) / 2;
        let bx = RECT { left: x, top: by, right: x + px(13), bottom: by + px(13) };
        let (fill, border) = if d.picked { (t.accent, t.accent) } else { (t.field, t.line_strong) };
        cv.fill_round_rect(&bx, px(2), fill, border);
        if d.picked {
            cv.draw_check_mark(&bx, t.on_accent);
        }
        x += px(13) + px(8);
    }
    // A worker's indent, then the fold gutter and the gap after it.
    x += d.indent + px(8) + px(8);
    let right = rc.right - px(10);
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
        draw_row_status_dot(cv, x + px(4), top + line_h / 2, &d.state);
        px(8)
    };
    let text_left = x + mark_w + px(9);
    let title_right = if d.select_mode { right } else { right - px(23) };
    let mut l1 = RECT { left: text_left, top, right: title_right, bottom: top + line_h };
    cv.draw_text(&d.title, &mut l1, FontId::BodySemibold, t.ink, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
    // Line two: the muted metadata, on one line.
    let mut l2 = RECT { left: text_left, top: top + line_h, right, bottom: top + line_h + px(SESSION_LINE2) };
    cv.draw_text(&d.subtitle(), &mut l2, FontId::Footnote, t.muted, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
    if !filled {
        draw_hairline(cv, text_left, right, rc.bottom - 1);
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
pub fn doc_dashboard_session_row(doc: &mut Doc, w: i32, s: &Session, lit: bool, select_mode: bool, picked: bool, action: i32, arg: isize, depth: i32, fold: Option<bool>, project: Option<&str>, pinned: bool) {
    let raw = &s.raw;
    let pr = raw.get("prStatus");
    let pr_state = pr.get("state").str().map(|st| if st == "open" && pr.get("draft").bool_is(true) { "draft".to_string() } else { st.to_string() });
    let d = SessionRowData {
        title: s.display_title().to_string(),
        provider: s.provider().unwrap_or("").to_string(),
        project: project.unwrap_or("").to_string(),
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
    let h = px(SESSION_PAD) * 2 + px(SESSION_LINE1) + px(SESSION_LINE2);
    let top = doc.y;
    let title = project.map_or_else(|| d.title.clone(), |project| format!("{} · {project}", d.title));
    let i = doc.custom(0, w, h, Box::new(move |doc, item, cv, rc| paint_session_row(&d, doc, item, cv, rc)), action, arg);
    doc.items[i].text = Some(title);
    if !select_mode {
        let rc = RECT { left: w - px(33), top: top + px(SESSION_PAD), right: w - px(9), bottom: top + px(SESSION_PAD + SESSION_LINE1) };
        let paint = move |doc: &Doc, item: &Item, cv: &mut Canvas, rc: &RECT| {
            let t = theme();
            let color = if pinned { t.accent } else if doc.item_hovered(item) { t.ink } else { t.muted };
            cv.draw_glyph(if pinned { '\u{E77A}' } else { '\u{E718}' }, rc, FontId::IconSmall, color);
        };
        let k = doc.add(&rc, Paint::Custom(Box::new(paint)));
        let item = &mut doc.items[k];
        let label = if pinned { "Unpin conversation" } else { "Pin conversation" };
        item.action = ACT_PIN_SESSION;
        item.arg = arg;
        item.hand = true;
        item.tip = Some(label.to_string());
        item.text = Some(label.to_string());
    }
    let Some(folded) = fold else { return };
    // Over the row's gutter, beside its title line, so it takes the click before the row does.
    let line1 = top + px(SESSION_PAD);
    let rc = RECT { left: gutter, top: line1, right: gutter + px(16), bottom: line1 + px(SESSION_LINE1) };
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
