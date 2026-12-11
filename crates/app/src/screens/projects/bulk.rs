//! Port of app/screen_projects_bulk.c and the bulk queue of screen_projects_sessions.c: the bar above the foot while
//! ☑ Select is on (the count, Select all, ⏻ Close and 🗑 Delete, 🗑 Delete all), and working through the picked
//! conversations one at a time.

use super::sessions::{SessionsScreen, forget, session_open};
use super::toolbar::{footer_click_common, player_click, rect_contains, sidebar_footer_height, sidebar_footer_paint};
use crate::app;
use crate::canvas::{Canvas, text_width};
use crate::screens::Cx;
use crate::store::{self, Request};
use crate::theme::{DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_RIGHT, DT_SINGLELINE, DT_VCENTER, FontId, blend, px, theme};
use briareus_core::json::Json;
use windows::Win32::Foundation::{POINT, RECT};

/// Where the bulk bar's parts were painted (C `BulkRects`).
#[derive(Clone, Copy, Debug, Default)]
pub struct BulkRects {
    pub all: RECT,
    pub close: RECT,
    pub delete: RECT,
    pub delete_all: RECT,
}

impl SessionsScreen {
    /// The bulk bar's height: nothing unless ☑ Select is on.
    fn bulk_bar_height(&self) -> i32 {
        if self.select_mode { px(6) + 1 + px(10) + px(18) + px(6) + px(30) + px(6) + px(18) + px(10) } else { 0 }
    }

    /// C `screen_projects_sessions_footer_height`.
    pub(crate) fn footer_height_at(&self, width: i32) -> i32 {
        sidebar_footer_height(width) + self.bulk_bar_height()
    }

    /// C `screen_projects_sessions_footer_paint`.
    pub(crate) fn paint_footer(&mut self, cv: &mut Canvas, rc: &RECT) {
        let t = theme();
        cv.fill_rect(rc, t.sidebar);
        let mut y = rc.top;
        self.bulk = BulkRects::default();
        let pending = store::is_pending(&self.req_bulk);
        if self.select_mode {
            let (left, right) = (rc.left + px(16), rc.right - px(16));
            y += px(6);
            cv.draw_line(rc.left + px(10), y, rc.right - px(10), y, t.line);
            y += 1 + px(10);
            let count = format!("{} selected", self.picked.len());
            let mut cr = RECT { left, top: y, right: right - px(70), bottom: y + px(18) };
            cv.draw_text(&count, &mut cr, FontId::Footnote, t.muted, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
            let aw = text_width("Select all", FontId::Footnote);
            let ar = RECT { left: right - aw, top: y, right, bottom: y + px(18) };
            let dim = blend(t.muted, t.sidebar, 0.5);
            let all_color = if self.sessions.is_empty() { dim } else { t.muted };
            cv.draw_text("Select all", &mut ar.clone(), FontId::Footnote, all_color, DT_RIGHT | DT_VCENTER | DT_SINGLELINE);
            self.bulk.all = ar;
            y += px(18) + px(6);
            let (bw, bh) = ((right - left - px(6)) / 2, px(30));
            let can = !self.picked.is_empty() && !pending;
            let c1 = RECT { left, top: y, right: left + bw, bottom: y + bh };
            let c2 = RECT { left: left + bw + px(6), top: y, right, bottom: y + bh };
            let ink = if can { t.ink } else { t.muted };
            cv.fill_round_rect(&c1, px(7), t.raise, t.line);
            let close = if pending && !self.queue_delete { "Closing\u{2026}" } else { "\u{23FB} Close" };
            cv.draw_text(close, &mut c1.clone(), FontId::Caption, ink, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            cv.fill_round_rect(&c2, px(7), t.raise, t.line);
            let delete = if pending && self.queue_delete { "Deleting\u{2026}" } else { "\u{1F5D1} Delete" };
            cv.draw_text(delete, &mut c2.clone(), FontId::Caption, ink, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            self.bulk.close = c1;
            self.bulk.delete = c2;
            y += bh + px(6);
            let dr = RECT { left, top: y, right, bottom: y + px(18) };
            let all_ok = !self.sessions.is_empty() && !pending;
            cv.draw_text("\u{1F5D1} Delete all", &mut dr.clone(), FontId::Caption, if all_ok { t.muted } else { dim }, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
            self.bulk.delete_all = dr;
            y += px(18) + px(10);
            if let Some(error) = &self.bulk_error {
                let mut er = RECT { left, top: y - px(8), right, bottom: y + px(6) };
                cv.draw_text(error, &mut er, FontId::Caption2, t.danger, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
            }
        }
        let foot = RECT { top: y, ..*rc };
        sidebar_footer_paint(cv, &foot, &mut self.footer, self.select_mode, self.all_projects.is_none());
    }

    /// C `screen_projects_sessions_footer_click`.
    pub(crate) fn click_footer(&mut self, cx: &Cx, pt: POINT) {
        let pane = cx.pane();
        if player_click(pane.as_ref(), &self.footer, pt) {
            return;
        }
        if rect_contains(&self.footer.select_rc, pt) {
            self.select_mode = !self.select_mode;
            if !self.select_mode {
                self.clear_picks();
            }
            if let Some(p) = &pane {
                p.footer_changed();
            }
            return;
        }
        if footer_click_common(pane.as_ref(), &self.footer, pt) || !self.select_mode {
            return;
        }
        if rect_contains(&self.bulk.all, pt) {
            self.select_all(cx);
            if let Some(p) = &pane {
                p.footer_changed();
            }
        } else if rect_contains(&self.bulk.close, pt) {
            self.bulk_start(cx, false, false);
        } else if rect_contains(&self.bulk.delete, pt) {
            self.bulk_start(cx, true, false);
        } else if rect_contains(&self.bulk.delete_all, pt) {
            self.bulk_start(cx, true, true);
        }
    }

    /// What a bulk Close (the open ones) or Delete acts on: with `all` every conversation, else the picked rows on
    /// show (C `screen_projects_bulk_ids`).
    pub fn bulk_ids(&self, cx: &Cx, del: bool, all: bool) -> Vec<String> {
        // Delete all takes every conversation; the picked ones come from the rows on show.
        let indices: Vec<usize> = if all { (0..self.sessions.len()).collect() } else { self.shown_rows(cx).iter().map(|r| r.index).collect() };
        indices
            .into_iter()
            .map(|i| &self.sessions[i])
            .filter(|s| all || self.picked.iter().any(|p| p == s.id()))
            .filter(|s| del || session_open(s))
            .map(|s| s.id().to_string())
            .collect()
    }

    /// Asks, then works through the conversations a bulk action takes (C `screen_projects_bulk_start`).
    pub fn bulk_start(&mut self, cx: &Cx, del: bool, all: bool) {
        if store::is_pending(&self.req_bulk) {
            return;
        }
        let ids = self.bulk_ids(cx, del, all);
        let n = ids.len();
        if n == 0 {
            return;
        }
        let s = if n == 1 { "" } else { "s" };
        let title = if del { format!("Delete {n} conversation{s} and their logs?") } else { format!("Close {n} session{s}?") };
        let message = if del { "This cannot be undone." } else { "Each one releases its workspace and database; the conversation stays readable." };
        if !app::confirm(&title, message, Some(if del { "Delete" } else { "Close" }), del) {
            return;
        }
        self.bulk_error = None;
        self.queue = ids;
        self.queue_done = 0;
        self.queue_delete = del;
        self.bulk_next(cx);
    }

    fn bulk_done(&mut self, cx: &Cx, req: Request) {
        self.req_bulk = None;
        if !req.ok {
            store::request_error_into(&mut self.bulk_error, &req);
        } else if self.queue_delete {
            let id = req.args.get("sessionId").str_or("").to_string();
            let repo = self.sessions.iter().find(|s| s.id() == id).map_or_else(|| Some(self.project.repo.clone()), |s| s.repo().map(str::to_string));
            forget(repo.as_deref(), &id);
        }
        self.queue_done += 1;
        self.bulk_next(cx);
    }

    fn bulk_next(&mut self, cx: &Cx) {
        if self.queue_done >= self.queue.len() {
            self.queue.clear();
            self.queue_done = 0;
            self.clear_picks();
            self.req = None;
            self.load(cx);
            cx.relayout();
            if let Some(p) = cx.pane() {
                p.footer_changed();
            }
            return;
        }
        let mut args = Json::object();
        args.set_str("sessionId", Some(&self.queue[self.queue_done]));
        let done = cx.deliver(|s: &mut SessionsScreen, cx: &Cx, req: Request| s.bulk_done(cx, req));
        self.req_bulk = Some(store::call(if self.queue_delete { "delete" } else { "close" }, args, 0, done));
    }
}
