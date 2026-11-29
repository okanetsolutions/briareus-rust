//! Port of app/screen_settings_rows.c: the sidebar's rows (Back, a project's, a provider's), the section titles and
//! a project row's ↑ and ↓.

use super::internal::{ACT_MOVE_DOWN, ACT_MOVE_UP, ProjectRowData, ProviderRowData};
use super::{SettingsScreen, external, form_id, loading, project, row_id};
use crate::app;
use crate::canvas::{Canvas, text_width};
use crate::doc::{ACTION_TIP, Doc, Item, ItemPaint, Paint};
use crate::store;
use crate::theme::{
    DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_SINGLELINE, DT_VCENTER, FontId, blend, draw_chip, px, theme,
};
use briareus_core::json::Json;
use windows::Win32::Foundation::RECT;

/// A project row's ↑ or ↓, laid over the right end of its first line; `row` is the row's item.
#[derive(Clone, Copy, Debug)]
pub struct MoveData {
    pub row: usize,
    pub up: bool,
    pub enabled: bool,
    pub selected: bool,
}

/// ← Back to sessions.
pub fn paint_back(doc: &Doc, it: &Item, cv: &mut Canvas, rc: &RECT) {
    let t = theme();
    let hovered = doc.item_hovered(it);
    let mut r = RECT { left: rc.left + px(6), ..*rc };
    cv.draw_text("\u{2190} Back to sessions", &mut r, FontId::Caption, if hovered { t.ink } else { t.muted }, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
}

/// Whether the mouse is on the row or on one of its arrows.
fn row_hovered(doc: &Doc, index: usize) -> bool {
    let Some(it) = doc.item(index) else { return false };
    if doc.item_hovered(it) {
        return true;
    }
    (0..doc.count()).any(|h| {
        doc.item(h).is_some_and(|hi| {
            doc.item_hovered(hi) && hi.data.as_ref().and_then(|d| d.downcast_ref::<MoveData>()).is_some_and(|m| m.row == index)
        })
    })
}

/// The index of `it` among the doc's items.
fn index_of(doc: &Doc, it: &Item) -> Option<usize> {
    (0..doc.count()).find(|&i| doc.item(i).is_some_and(|x| std::ptr::eq(x, it)))
}

fn paint_move(d: MoveData, doc: &Doc, it: &Item, cv: &mut Canvas, rc: &RECT) {
    // Shown on the row under the mouse and on the open one, as the dashboard's row actions are.
    if !d.selected && !row_hovered(doc, d.row) {
        return;
    }
    let t = theme();
    let hovered = d.enabled && doc.item_hovered(it);
    cv.fill_round_rect(rc, px(4), if hovered { t.sidebar } else { t.raise }, if hovered { t.accent_dim } else { t.raise });
    let color = if !d.enabled { blend(t.muted, t.raise, 0.5) } else if hovered { t.ink } else { t.muted };
    cv.draw_glyph(if d.up { '\u{E70E}' } else { '\u{E70D}' }, rc, FontId::IconSmall, color);
}

/// A project's (or SSH server's, Forge account's, MCP server's, mailbox's) row: its dot, label and second line.
pub fn paint_project_row(d: &ProjectRowData, doc: &Doc, it: &Item, cv: &mut Canvas, rc: &RECT) {
    let t = theme();
    let hovered = index_of(doc, it).is_some_and(|i| row_hovered(doc, i));
    if hovered || d.selected {
        cv.fill_round_rect(rc, px(6), t.raise, t.raise);
    }
    let (x, top, lh) = (rc.left + px(8), rc.top + px(6), px(22));
    // `.dot.idle` for a project sessions can start on, the plain grey dot for one switched off.
    cv.draw_status_dot(x + px(3), top + lh / 2, if d.enabled { "idle" } else { "" });
    // The label stops short of the arrows while they show.
    let label_right = if d.movable && (hovered || d.selected) { rc.right - px(6) - px(22) * 2 - px(2) - px(6) } else { rc.right - px(8) };
    let mut tr = RECT { left: x + px(7) + px(7), top, right: label_right, bottom: top + lh };
    cv.draw_text(&d.label, &mut tr, FontId::Subheadline, t.ink, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
    let y2 = top + lh;
    let mut r = RECT { left: x, top: y2, right: rc.right - px(8), bottom: y2 + px(18) };
    cv.draw_text(&d.repo, &mut r, FontId::Caption, t.muted, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
}

/// Lays a row painted by [`paint_project_row`]; returns its item. Its text is the label and second line.
pub fn project_row(doc: &mut Doc, w: i32, h: i32, d: ProjectRowData, action: i32, arg: isize) -> usize {
    let text = format!("{}\n{}", d.label, d.repo);
    let painted = d.clone();
    let paint: ItemPaint = Box::new(move |doc, it, cv, rc| paint_project_row(&painted, doc, it, cv, rc));
    let i = doc.custom(0, w, h, paint, action, arg);
    if let Some(it) = doc.item_mut(i) {
        it.text = Some(text);
        it.data = Some(Box::new(d));
        it.hand = action != 0;
    }
    i
}

pub fn paint_provider_row(d: &ProviderRowData, doc: &Doc, it: &Item, cv: &mut Canvas, rc: &RECT) {
    let t = theme();
    let hovered = doc.item_hovered(it);
    let background = if hovered || d.selected { t.raise } else { t.sidebar };
    if hovered || d.selected {
        cv.fill_round_rect(rc, px(6), t.raise, t.raise);
    }
    let (x, top, lh) = (rc.left + px(8), rc.top + px(6), px(22));
    cv.draw_status_dot(x + px(3), top + lh / 2, if d.active { "idle" } else { "" });
    let mut tr = RECT { left: x + px(7) + px(7), top, right: rc.right - px(8), bottom: top + lh };
    cv.draw_text(&d.label, &mut tr, FontId::Subheadline, t.ink, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
    // The dashboard's badges: the CLI it runs, and what sets it apart.
    let (mut bx, y2, right) = (x, top + lh, rc.right - px(8));
    for tag in provider_tags(d) {
        let bw = text_width(tag, FontId::Caption2) + px(12) + 2;
        if bx + bw > right {
            break;
        }
        draw_chip(Some(cv), bx, y2 + px(1), tag, t.muted, background);
        bx += bw + px(6);
    }
}

fn provider_tags(d: &ProviderRowData) -> Vec<&str> {
    let tags = [
        Some(d.binary.as_str()),
        (!(d.active || d.unsaved)).then_some("inactive"),
        d.login.then_some("own login"),
        d.endpoint.then_some("custom endpoint"),
    ];
    tags.into_iter().flatten().filter(|t| !t.is_empty()).collect()
}

/// Lays a provider row; its text is the label and its badges.
pub fn provider_row(doc: &mut Doc, w: i32, h: i32, d: ProviderRowData, action: i32, arg: isize) -> usize {
    let text = std::iter::once(d.label.as_str()).chain(provider_tags(&d)).collect::<Vec<_>>().join("\n");
    let painted = d.clone();
    let paint: ItemPaint = Box::new(move |doc, it, cv, rc| paint_provider_row(&painted, doc, it, cv, rc));
    let i = doc.custom(0, w, h, paint, action, arg);
    if let Some(it) = doc.item_mut(i) {
        it.text = Some(text);
        it.data = Some(Box::new(d));
        it.hand = action != 0;
    }
    i
}

pub fn open_row(s: &mut SettingsScreen, index: usize) {
    if !loading::projects_current(s) {
        return;
    }
    let row = s.projects.get("list").at(index).clone();
    if row.is_object() {
        let defaults = s.projects.get("defaults").clone();
        app::show_detail(project::project_settings_screen_new(Some(&row), Some(&defaults)));
    }
}

pub fn settings_rows(s: &SettingsScreen) -> &Json {
    s.projects.get("list")
}

pub fn provider_rows(s: &SettingsScreen) -> &Json {
    s.providers.get("list")
}

pub fn open_provider(s: &mut SettingsScreen, index: usize) {
    let row = provider_rows(s).at(index).clone();
    if row.is_object() {
        let defaults = s.providers.get("defaults").clone();
        app::show_detail(external::provider_settings_screen_new(Some(&row), Some(&defaults)));
    }
}

/// A section's summary: its title, a muted note after it when `note` is set, and its ＋ New when `new_action` is set.
pub fn section_title(doc: &mut Doc, w: i32, title: &str, note: Option<&str>, new_action: i32) {
    let t = theme();
    let (y, h) = (doc.y, px(20));
    let tr = RECT { left: px(8), top: y, right: w - px(60), bottom: y + h };
    doc.text_at(&tr, title, FontId::CaptionSemibold, t.muted, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
    let nx = px(8) + text_width(title, FontId::CaptionSemibold) + px(6);
    if let Some(note) = note
        && nx < tr.right
    {
        let nr = RECT { left: nx, top: y, right: tr.right, bottom: y + h };
        doc.text_at(&nr, note, FontId::Caption2, t.muted, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
    }
    if new_action != 0 {
        let label = "\u{FF0B} New";
        let nw = text_width(label, FontId::Caption) + px(8);
        let nr = RECT { left: w - px(4) - nw, top: y, right: w - px(4), bottom: y + h };
        let i = doc.text_at(&nr, label, FontId::Caption, t.muted, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        if let Some(it) = doc.item_mut(i) {
            it.action = new_action;
            it.hand = true;
        }
    }
    doc.y = y + h;
    doc.space(px(4));
}

/// The ↑ and ↓ that move project `i` of `n` up and down the list, at the right end of its row's first line.
pub fn layout_move_arrows(s: &SettingsScreen, doc: &mut Doc, row: usize, i: usize, n: usize, selected: bool) {
    let Some(rc) = doc.item(row).map(|it| it.rc) else { return };
    let (size, right, top) = (px(22), rc.right - px(6), rc.top + px(6));
    let busy = store::is_pending(&s.req_order);
    for k in 0..2 {
        let up = k == 0;
        let enabled = !busy && if up { i > 0 } else { i + 1 < n };
        let b = RECT {
            left: right - (2 - k) * size - (1 - k) * px(2),
            top,
            right: right - (1 - k) * (size + px(2)),
            bottom: top + size,
        };
        let d = MoveData { row, up, enabled, selected };
        let paint: ItemPaint = Box::new(move |doc, it, cv, rc| paint_move(d, doc, it, cv, rc));
        let index = doc.add(&b, Paint::Custom(paint));
        if let Some(it) = doc.item_mut(index) {
            it.data = Some(Box::new(d));
            // A disabled arrow still takes the click, so the end of the list does not open the project under it.
            it.action = if enabled { if up { ACT_MOVE_UP } else { ACT_MOVE_DOWN } } else { ACTION_TIP };
            it.arg = i as isize;
            it.hand = enabled;
            it.tip = Some(if up { "Move up" } else { "Move down" }.to_string());
        }
    }
}

/// Read tokens use the project summaries they are allowed to read, without requesting admin settings.
pub fn project_accounts_offered() -> bool {
    external::project_github_offered() && store::supports("projects")
}

/// The form id a project row opens: by its id, or by its repository for a summary without one.
pub fn project_row_form_id(row: &Json) -> String {
    let id = row_id(row);
    if id != 0 { form_id(id) } else { format!("settings-project:{}", row.get("repo").str_or("new")) }
}
