//! Port of app/project_board_cards.c: the board's columns and cards, and the tab's header.

use super::internal::*;
use crate::canvas::{font_height, text_width};
use crate::common::{doc_label_chips, doc_linked_row, people};
use crate::doc::{BadgeSpec, Doc, Paint};
use crate::screens::{Cx, HEADER_BUTTONS, HeaderButton, HeaderInfo};
use crate::store;
use crate::theme::{
    Color, DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_RIGHT, DT_SINGLELINE, DT_VCENTER, DT_WORDBREAK, FontId, blend,
    format_date_abbrev, px, rgb, theme,
};
use briareus_core::board::{
    BoardLink, PROJECT_NO_ASSIGNEE, ProjectCard, board_link_is_foreign, project_card_assigned, project_card_pulls,
    project_color_rgb, project_column_matching, project_sum_text, safe_web_url,
};
use windows::Win32::Foundation::RECT;

fn option_color(name: Option<&str>, fallback: Color) -> Color {
    name.and_then(project_color_rgb).map_or(fallback, |c| rgb(c[0] as u8, c[1] as u8, c[2] as u8))
}

/// GitHub's own colours for an issue's or pull request's state: green open, purple done, grey not planned or a draft.
fn state_color(card: &ProjectCard) -> Color {
    let t = theme();
    let state = card.state.as_deref();
    if card.kind == "draft" || card.kind == "redacted" {
        return t.secondary;
    }
    if state == Some("merged") || (state == Some("closed") && card.kind == "issue") {
        return rgb(0x89, 0x57, 0xE5);
    }
    if state == Some("closed") {
        return t.danger;
    }
    rgb(0x1A, 0x7F, 0x37)
}

/// Where a card lives, "hq-core #123".
pub(crate) fn card_reference(card: &ProjectCard) -> String {
    if card.kind == "draft" {
        return "Draft".into();
    }
    if card.kind == "redacted" {
        return "Private item".into();
    }
    let name = card.repo.as_deref().map(|r| r.rsplit('/').next().unwrap_or(r));
    match name {
        Some(name) if card.number != 0 => format!("{name} #{}", card.number),
        _ if card.number != 0 => format!("#{}", card.number),
        _ => String::new(),
    }
}

/// A card's argument: its column, then its place in it.
pub(crate) fn card_arg(column: usize, card: usize) -> isize {
    ((column << 16) | card) as isize
}

/// A card's pull request link: the card's argument, then which of its pull requests.
fn card_pull_arg(card: isize, pull: usize) -> isize {
    (card << 8) | (pull & 0xFF) as isize
}

/// Whether a click on the card leads anywhere: to the app's own screen or to GitHub.
fn card_opens(card: &ProjectCard) -> bool {
    card.number > 0 && (card.repo.is_some() || card.url.as_deref().is_some_and(safe_web_url))
}

impl BoardTab {
    /// C `project_board_card_at`.
    pub fn card_at(&self, arg: isize) -> Option<&ProjectCard> {
        let (column, card) = ((arg as usize) >> 16, (arg as usize) & 0xFFFF);
        self.board.columns.get(column).and_then(|c| c.cards.get(card))
    }

    /// C `project_board_card_pulls`: the pull requests that close the card's issue.
    pub fn card_pulls(&self, card: &ProjectCard) -> Vec<BoardLink> {
        project_card_pulls(card, &self.project.repo, &self.issues, &self.pulls)
    }

    /// Whether the card can be dragged to another column: the server moves cards, none is on its way already, and no
    /// failed move waits for the read that puts its card back (a second move would cancel that read).
    fn card_moves(&self, card: &ProjectCard) -> bool {
        !store::is_pending(&self.move_req)
            && self.moved_id.is_none()
            && card.id.as_deref().is_some_and(|i| !i.is_empty())
            && card.kind != "redacted"
            && store::supports("project_board_move")
    }

    fn layout_card(&self, doc: &mut Doc, x: i32, w: i32, card: &ProjectCard, arg: isize) {
        let t = theme();
        let opens = card_opens(card);
        let bx = doc.box_begin(x, w, px(10), t.elevated, t.line, px(8));
        let (ix, iw) = (x + px(12), w - px(24));
        // Its first line: its state as a coloured dot, then where it lives.
        let reference = card_reference(card);
        let (color, hollow) = (state_color(card), card.kind == "draft");
        let text = reference.clone();
        let paint = move |_: &Doc, _: &crate::doc::Item, cv: &mut crate::canvas::Canvas, rc: &RECT| {
            let cy = (rc.top + rc.bottom) / 2;
            if hollow {
                cv.stroke_circle(rc.left + px(5), cy, px(4), color, px(1));
            } else {
                cv.fill_circle(rc.left + px(5), cy, px(4), color);
            }
            let mut tr = RECT { left: rc.left + px(15), ..*rc };
            cv.draw_text(&text, &mut tr, FontId::MonoCaption2, theme().muted, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
        };
        let ri = doc.custom(ix, iw, font_height(FontId::MonoCaption2) + px(2), Box::new(paint), 0, 0);
        if let Some(item) = doc.item_mut(ri) {
            item.text = Some(reference);
        }
        doc.space(px(4));
        doc.text(ix, iw, card.title.as_deref().unwrap_or("Untitled"), FontId::FootnoteSemibold, t.ink, DT_LEFT | DT_WORDBREAK);
        // The fields as GitHub's cards show them: single-selects as chips in their option's colour, the rest named.
        if !card.fields.is_empty() {
            let specs: Vec<BadgeSpec> = card
                .fields
                .iter()
                .map(|f| BadgeSpec {
                    glyph: '\0',
                    text: if f.color.is_some() { f.value.clone() } else { format!("{}: {}", f.name, f.value) },
                    color: option_color(f.color.as_deref(), t.secondary),
                    chip: f.color.is_some(),
                })
                .collect();
            doc.space(px(6));
            doc.badges(ix, iw, &specs, t.elevated);
        }
        if !card.labels.is_empty() {
            doc.space(px(6));
            doc_label_chips(doc, ix, iw, &card.labels, t.elevated);
        }
        if let Some(parent) = &card.parent {
            doc.space(px(4));
            doc_linked_row(doc, ix, iw, parent, &self.project.repo, 0, 0);
        }
        // The pull requests that close it, each opening on its own.
        for (i, l) in self.card_pulls(card).iter().enumerate().take(0x100) {
            let here = !board_link_is_foreign(l, &self.project.repo) && store::supports("pull");
            let action = if here || l.url.as_deref().is_some_and(safe_web_url) { self.base + A_CARD_PULL } else { 0 };
            doc.space(px(4));
            doc_linked_row(doc, ix, iw, l, &self.project.repo, action, card_pull_arg(arg, i));
        }
        // Who has it and when it was opened.
        let mut meta = String::new();
        if !card.assignees.is_empty() {
            meta.push_str(&people(&card.assignees, 3));
        }
        if let Some(created) = card.created_at {
            let sep = if meta.is_empty() { "" } else { " \u{00B7} " };
            meta.push_str(&format!("{sep}opened {}", format_date_abbrev(created)));
        }
        if !meta.is_empty() {
            doc.space(px(6));
            doc.text(ix, iw, &meta, FontId::Caption2, t.secondary, DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS);
        }
        doc.box_end(bx, px(10));
        if opens {
            doc.box_action(bx, self.base + A_CARD, arg);
        }
        if self.card_moves(card)
            && let Some(item) = doc.item_mut(bx)
        {
            item.drag = true;
            // A card that opens nothing still needs an action to be pressed, and so carried.
            if !opens {
                item.action = self.base + A_CARD;
                item.arg = arg;
            }
        }
    }

    /// A column down to `bottom`: its heading stays put and its cards scroll beneath it on their own.
    fn layout_column(&self, doc: &mut Doc, x: i32, w: i32, index: usize, bottom: i32) {
        let t = theme();
        let c = &self.board.columns[index];
        let (ix, iw) = (x + px(10), w - px(20));
        // Filtered, the count and the totals are the shown cards', as GitHub's are.
        let mut totals = vec![0.0; c.sums.len() + 1];
        let count = if self.pick().is_empty() {
            for (i, s) in c.sums.iter().enumerate() {
                totals[i] = s.value;
            }
            c.count
        } else {
            project_column_matching(c, self.pick(), Some(&mut totals))
        };
        doc.space(px(10));
        // Its heading: its option's colour as a ring, its name and how many cards it holds.
        let (name, number, color) = (c.name.clone(), count.to_string(), option_color(c.color.as_deref(), t.secondary));
        let (hname, hnumber) = (name.clone(), number.clone());
        let paint = move |_: &Doc, _: &crate::doc::Item, cv: &mut crate::canvas::Canvas, rc: &RECT| {
            let t = theme();
            let cy = (rc.top + rc.bottom) / 2;
            let mut x = rc.left;
            cv.stroke_circle(x + px(6), cy, px(5), color, px(2));
            x += px(18);
            let cw = text_width(&hnumber, FontId::CaptionSemibold) + px(12);
            let mut nr = RECT { left: x, top: rc.top, right: rc.right - cw - px(6), bottom: rc.bottom };
            let room = nr.right - nr.left;
            cv.draw_text(&hname, &mut nr, FontId::SubheadlineSemibold, t.ink, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
            let nw = text_width(&hname, FontId::SubheadlineSemibold);
            let bx = x + nw.min(room) + px(8);
            let mut bubble = RECT { left: bx, top: cy - px(9), right: bx + cw, bottom: cy + px(9) };
            cv.fill_round_rect(&bubble, px(9), t.raise, t.raise);
            cv.draw_text(&hnumber, &mut bubble, FontId::CaptionSemibold, t.muted, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        };
        let hi = doc.custom(ix, iw, px(24), Box::new(paint), 0, 0);
        if let Some(item) = doc.item_mut(hi) {
            item.text = Some(format!("{name} {number}"));
        }
        // Each number field totalled, "Story Points: 21", as GitHub's column footer words it.
        if !c.sums.is_empty() {
            let sums: Vec<String> =
                c.sums.iter().enumerate().map(|(i, s)| format!("{}: {}", s.name, project_sum_text(totals[i]))).collect();
            doc.space(px(2));
            doc.text(ix, iw, &sums.join(" \u{00B7} "), FontId::Caption2, t.secondary, DT_LEFT | DT_WORDBREAK);
        }
        doc.space(px(10));
        let (first, cards_top) = (doc.count(), doc.y);
        let mut any = false;
        for (i, card) in c.cards.iter().enumerate() {
            if !project_card_assigned(card, self.pick()) {
                continue;
            }
            if any {
                doc.space(px(8));
            }
            self.layout_card(doc, ix, iw, card, card_arg(index, i));
            any = true;
        }
        if !any {
            doc.text(ix, iw, "No items", FontId::Caption, t.tertiary, DT_LEFT | DT_SINGLELINE);
        }
        doc.space(px(10));
        // Inside the column's border, clear of its rounded bottom corners.
        let mut view = RECT { left: x + 1, top: cards_top, right: x + w - 1, bottom: bottom - px(8) };
        if view.bottom < view.top {
            view.bottom = view.top;
        }
        let (last, end) = (doc.count(), doc.y);
        doc.region(first, last, &view, end);
    }

    /// How many cards the board shows: every item on it, or those the picked assignee has.
    pub(crate) fn shown_items(&self) -> i32 {
        let pick = self.pick();
        self.board.columns.iter().map(|c| if pick.is_empty() { c.count } else { project_column_matching(c, pick, None) }).sum()
    }

    /// C `board_tab_layout`.
    pub fn layout_tab(&mut self, cx: &Cx, doc: &mut Doc, w: i32) {
        self.open_tab(cx);
        let t = theme();
        if let Some(e) = &self.error {
            doc.notice(0, w, e);
            doc.space(px(10));
        }
        if let Some(e) = &self.move_error {
            doc.notice(0, w, e);
            doc.space(px(10));
        }
        if !self.has_board {
            if self.error.is_none() {
                doc.loading(0, w, Some("Loading the board\u{2026}"));
            }
            return;
        }
        let b = &self.board;
        if let Some(e) = &b.error {
            doc.notice_box(0, w, e);
            doc.space(px(6));
            doc.text(
                0,
                w,
                "Reading a board needs Projects: read (read:project on a classic token) on the project's GitHub account or GITHUB_TOKEN fallback, and a project and view GitHub can find. The board is named in Settings \u{2192} Projects.",
                FontId::Footnote,
                t.muted,
                DT_WORDBREAK,
            );
            doc.space(px(10));
        }
        if let Some(filter) = b.filter.as_deref().filter(|f| !f.is_empty()) {
            doc.text(0, w, &format!("Filtered by {filter}"), FontId::MonoCaption2, t.secondary, DT_LEFT | DT_WORDBREAK);
            doc.space(px(8));
        }
        if b.truncated {
            doc.text(0, w, "Only the board's first 2,000 items are shown.", FontId::Caption, t.warn, DT_LEFT | DT_WORDBREAK);
            doc.space(px(8));
        }
        if !self.pick().is_empty() && !b.columns.is_empty() {
            let total: i32 = b.columns.iter().map(|c| c.count).sum();
            let text = format!("Showing {} of {}", self.shown_items(), total);
            let y = doc.y;
            let cw = text_width("Clear filter", FontId::Caption) + px(8);
            let tr = RECT { left: 0, top: y, right: w - cw - px(8), bottom: y + px(20) };
            doc.text_at(&tr, &text, FontId::Caption, t.muted, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
            let cr = RECT { left: w - cw, top: y, right: w, bottom: tr.bottom };
            let ci = doc.text_at(&cr, "Clear filter", FontId::Caption, t.accent, DT_RIGHT | DT_VCENTER | DT_SINGLELINE);
            if let Some(item) = doc.item_mut(ci) {
                item.action = self.base + A_CLEAR_FILTER;
                item.hand = true;
            }
            doc.y = tr.bottom + px(8);
        }
        let n = self.board.columns.len() as i32;
        if n == 0 {
            if self.board.error.is_none() {
                doc.empty_state(0, w, '\u{E8FD}', "Nothing on the board", Some("No item on this board matches its view's filter."));
            }
            return;
        }
        // The columns share the width when they fit, and keep a readable width and scroll sideways when they do not.
        let gap = px(COL_GAP);
        let mut cw = px(COL_W);
        let fit = (w - gap * (n - 1)) / n;
        if fit > cw {
            cw = fit.min(px(COL_MAX_W));
        }
        // The columns reach down to the view's bottom, above the sideways bar, so the page itself stays put; in a
        // window too short for that they keep a readable height and the page scrolls instead.
        let top = doc.y;
        let view_h = cx.pane().map_or(0, |p| {
            let v = p.content_rect();
            v.bottom - v.top
        });
        let bottom = (view_h - px(26)).max(top + px(COL_MIN_H));
        self.columns_top = top;
        self.column_w = cw;
        self.column_step = cw + gap;
        for i in 0..n as usize {
            let x = i as i32 * (cw + gap);
            let rc = RECT { left: x, top, right: x + cw, bottom };
            // A column's frame, lit while a card carried over it would land there.
            let drop = self.drop_column.clone();
            let index = i as i32;
            let paint = move |_: &Doc, _: &crate::doc::Item, cv: &mut crate::canvas::Canvas, rc: &RECT| {
                let t = theme();
                if drop.get() == index {
                    cv.fill_round_rect(rc, px(10), blend(t.accent, t.sidebar, 0.08), t.accent);
                } else {
                    cv.fill_round_rect(rc, px(10), t.sidebar, t.line);
                }
            };
            doc.add(&rc, Paint::Custom(Box::new(paint)));
            doc.y = top;
            self.layout_column(doc, x, cw, i, bottom);
        }
        doc.y = bottom;
    }

    /// C `board_tab_header`.
    pub fn header_tab(&self, info: &mut HeaderInfo) {
        let b = &self.board;
        if self.has_board && (b.title.is_some() || b.view_name.is_some()) {
            let items = self.shown_items();
            let title = b.title.as_deref().unwrap_or("Project");
            let s = if items == 1 { "" } else { "s" };
            info.subtitle = match &b.view_name {
                Some(view) => format!("{title} \u{00B7} {view} \u{00B7} {items} item{s}"),
                None => format!("{title} \u{00B7} {items} item{s}"),
            };
        }
        // The assignee picker, as the other tabs' pickers are.
        if self.has_board && !b.columns.is_empty() && info.buttons.len() < HEADER_BUTTONS {
            let pick = match self.pick() {
                "" => "All assignees",
                PROJECT_NO_ASSIGNEE => "No assignee",
                other => other,
            };
            info.buttons.push(HeaderButton {
                glyph: '\u{E716}',
                action: self.base + A_FILTER_ASSIGNEE,
                enabled: true,
                tip: Some("Show the cards of one assignee".into()),
                label: format!("{pick} \u{25BE}"),
                ..HeaderButton::default()
            });
        }
        let view = b.view_url.as_deref().filter(|u| safe_web_url(u));
        if view.or(b.url.as_deref()).is_some_and(safe_web_url) && info.buttons.len() < HEADER_BUTTONS {
            info.buttons.push(HeaderButton {
                glyph: '\u{E8A7}',
                action: self.base + A_OPEN_GITHUB,
                enabled: true,
                tip: Some("Open the board on GitHub".into()),
                ..HeaderButton::default()
            });
        }
    }
}
