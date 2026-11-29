//! Port of app/project_board_moves.c: dragging a card to another column, and the move the server makes on GitHub.

use super::internal::*;
use crate::common::now_seconds;
use crate::project::relayout;
use crate::screens::{Cx, DragPhase};
use crate::store::{self, Request, request_error_into};
use briareus_core::board::project_board_move;
use briareus_core::json::Json;
use windows::Win32::Foundation::POINT;

impl BoardTab {
    /// The column under a content point, or `None` above the columns or between them.
    pub(crate) fn column_at(&self, pt: POINT) -> Option<usize> {
        if pt.y < self.columns_top || pt.x < 0 || self.column_step <= 0 {
            return None;
        }
        let k = pt.x / self.column_step;
        if k as usize >= self.board.columns.len() || pt.x - k * self.column_step >= self.column_w {
            return None;
        }
        Some(k as usize)
    }

    fn move_done(&mut self, cx: &Cx, req: Request) {
        self.move_req = None;
        // Moved or not, the board is read again as GitHub has it now: the server has dropped its saved copy.
        if !req.ok {
            request_error_into(&mut self.move_error, &req);
        } else if let Some(id) = self.moved_id.take() {
            let repo = self.project.repo.clone();
            let off = self.moved_off.take();
            let to = self.moved_to.take();
            SETTLING.with(|s| {
                let mut s = s.borrow_mut();
                // A card moved again before it settled keeps the columns it came from before, so a read behind both
                // moves is still corrected.
                let mut from = Vec::new();
                if let Some(i) = s.iter().position(|m| m.repo == repo && m.id == id) {
                    from = s.swap_remove(i).from;
                }
                from.push(off);
                s.push(Settling { repo, id, from, column: to, until: now_seconds() + SETTLE_SECONDS });
            });
        }
        self.load(cx, !req.ok);
        relayout(cx);
    }

    /// The card shows in its new column at once, at its end; the board read after the server answers puts it in its
    /// place.
    pub(crate) fn move_card(&mut self, cx: &Cx, from: usize, card: usize, to: usize) {
        let columns = &self.board.columns;
        if from >= columns.len() || to >= columns.len() || card >= columns[from].cards.len() {
            return;
        }
        let item = columns[from].cards[card].id.clone();
        let column = columns[to].id.clone();
        let off = columns[from].id.clone();
        let mut args = Json::object();
        args.set("repo", self.project.repo.as_str());
        if let Some(id) = &item {
            args.set("itemId", id.as_str());
        }
        match &column {
            Some(c) => args.set("columnId", c.as_str()),
            None => args.set("columnId", Json::null()),
        }
        if !project_board_move(&mut self.board, from, card, to) {
            return;
        }
        self.moved_id = item.filter(|i| !i.is_empty());
        self.moved_off = off;
        self.moved_to = column;
        self.moved_from = from;
        self.moved_at = card;
        self.move_error = None;
        // A read on its way would show the card back where it was; the one after the move replaces it.
        self.req = None;
        let done = self.host.deliver(cx, |p: &mut BoardTab, cx, req: Request| p.move_done(cx, req));
        self.move_req = Some(store::call("project_board_move", args, 0, done));
        relayout(cx);
    }

    /// Puts the card a failed move carried back where it was, when no board read has replaced the guess
    /// (C `project_board_undo_move`).
    pub(crate) fn undo_move(&mut self) {
        let Some(id) = self.moved_id.take() else { return };
        let back_to = self.moved_from;
        if back_to >= self.board.columns.len() {
            return;
        }
        let found = self.board.columns.iter().enumerate().filter(|(k, _)| *k != back_to).find_map(|(k, c)| {
            c.cards.iter().position(|card| card.id.as_deref() == Some(id.as_str())).map(|i| (k, i))
        });
        let Some((k, i)) = found else { return };
        if !project_board_move(&mut self.board, k, i, back_to) {
            return;
        }
        let back = &mut self.board.columns[back_to].cards;
        let at = self.moved_at.min(back.len() - 1);
        if let Some(card) = back.pop() {
            back.insert(at, card);
        }
    }

    /// C `board_tab_drag`.
    pub(crate) fn drag_card(&mut self, cx: &Cx, action: i32, arg: isize, pt: POINT, phase: DragPhase) {
        if action != self.base + A_CARD {
            return;
        }
        let from = (arg as usize) >> 16;
        let mut to = if phase == DragPhase::Cancel { None } else { self.column_at(pt) };
        if to == Some(from) {
            to = None;
        }
        self.drop_column.set(if phase == DragPhase::Move { to.map_or(-1, |t| t as i32) } else { -1 });
        if phase == DragPhase::Drop
            && let Some(to) = to
        {
            self.move_card(cx, from, (arg as usize) & 0xFFFF, to);
        }
    }
}
