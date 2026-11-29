//! Port of app/project_board.c: a project's Board tab (see `internal` for what it shows), its read, the saved board
//! and assignee pick, the settling of cards moved lately, and its actions. `cards` lays it out, `moves` drags cards.

mod cards;
pub(crate) mod internal;
mod moves;

pub use internal::BoardTab;

use crate::app;
use crate::doc::Doc;
use crate::project::{ProjectTab, TabHost, cache_store, cache_value, relayout};
use crate::screens::{self, Cx, DragPhase, HeaderInfo, ScreenKind, ScreenRef};
use crate::store::{self, Request, request_error_into};
use crate::common::now_seconds;
use crate::theme::open_web_url;
use briareus_core::board::{
    IssueSummary, ProjectBoard, ProjectCard, PullSummary, board_link_is_foreign, project_board_assignees, project_board_column,
    project_board_find, project_board_keep_repo, project_board_move, project_board_parse, pulls_find, safe_web_url,
};
use briareus_core::json::Json;
use briareus_core::models::Project;
use briareus_core::strutil::utf8_to_wide;
use internal::*;
use std::cell::Cell;
use std::rc::Rc;
use windows::Win32::Foundation::POINT;
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, MENU_ITEM_FLAGS, MF_CHECKED, MF_STRING, TPM_RETURNCMD, TPM_RIGHTALIGN, TPM_TOPALIGN,
    TrackPopupMenu,
};
use windows::core::PCWSTR;

/// The action numbers the tab uses from its `action_base` (C `BOARD_TAB_ACTIONS`).
pub const ACTIONS: i32 = 8;

/// Whether the project's board is offered (C `board_tab_offered`): one is named in its settings and the server reads it.
pub fn offered(project: &Project) -> bool {
    project.has_board && store::supports("project_board")
}

// TODO(wave3): screens::pulls (`issue_detail_screen_new`, `pull_detail_screen_new`, the `pulls` agent's); a
// placeholder with the detail's id stands in until then.
fn issue_detail_screen_new(project: &Project, issue: &IssueSummary) -> ScreenRef {
    screens::placeholder(ScreenKind::Pulls, Some(&format!("issue:{}#{}", project.repo, issue.number)))
}
fn pull_detail_screen_new(project: &Project, number: i32, _pull: Option<&PullSummary>) -> ScreenRef {
    screens::placeholder(ScreenKind::Pulls, Some(&format!("pull:{}#{}", project.repo, number)))
}

fn cache_key(repo: &str) -> String {
    format!("project-board:{repo}")
}

// The pick is kept on disk per repository, as the other tabs' pickers are.
fn filter_key(repo: &str) -> String {
    format!("project-board-filter:{repo}")
}

/// Puts the cards GitHub moved lately in their new columns, on a read that has them in their old ones.
fn settle(repo: &str, board: &mut ProjectBoard) {
    let now = now_seconds();
    SETTLING.with(|s| {
        let mut s = s.borrow_mut();
        let mut i = 0;
        while i < s.len() {
            let m = &s[i];
            if now > m.until {
                s.swap_remove(i);
                continue;
            }
            if m.repo != repo {
                i += 1;
                continue;
            }
            let found = project_board_find(board, &m.id);
            let to = project_board_column(board, m.column.as_deref());
            let stale = found.is_some_and(|(column, _)| m.from.iter().any(|f| board.columns[column].id == *f));
            // Once a read shows it there or anywhere but where it came from (moved again since), the read is GitHub's own.
            if let Some((column, card)) = found {
                if Some(column) == to || !stale {
                    s.swap_remove(i);
                    continue;
                }
                if let Some(to) = to {
                    project_board_move(board, column, card, to);
                }
            }
            i += 1;
        }
    });
}

impl BoardTab {
    /// C `BOARD_TAB_ACTIONS`.
    pub const ACTIONS: i32 = ACTIONS;

    /// C `board_tab_new`: the tab of `project`, its actions from `action_base` up, with the saved assignee pick.
    pub fn new(project: &Project, host: TabHost<BoardTab>, action_base: i32) -> BoardTab {
        let mut p = BoardTab {
            project: project.clone(),
            host,
            base: action_base,
            board: ProjectBoard::default(),
            has_board: false,
            loaded: false,
            error: None,
            assignee: None,
            issues: Vec::new(),
            pulls: Vec::new(),
            req: None,
            columns_top: 0,
            column_w: 0,
            column_step: 0,
            drop_column: Rc::new(Cell::new(-1)),
            move_error: None,
            move_req: None,
            moved_id: None,
            moved_from: 0,
            moved_at: 0,
            moved_off: None,
            moved_to: None,
        };
        p.filter_restore();
        p
    }

    fn filter_save(&self) {
        let mut saved = Json::object();
        if let Some(a) = self.assignee.as_deref().filter(|a| !a.is_empty()) {
            saved.set("assignee", a);
        }
        cache_store(&filter_key(&self.project.repo), &saved);
    }

    fn filter_restore(&mut self) {
        let saved = cache_value(&filter_key(&self.project.repo));
        self.assignee = saved.and_then(|s| s.get("assignee").str_nonempty().map(str::to_string));
    }

    fn show(&mut self, answer: &Json) {
        let Some(mut board) = project_board_parse(answer) else { return };
        project_board_keep_repo(&mut board, &self.project.repo);
        settle(&self.project.repo, &mut board);
        self.board = board;
        self.has_board = true;
    }

    fn board_done(&mut self, cx: &Cx, req: Request) {
        self.req = None;
        self.loaded = true;
        if !req.ok {
            // A move GitHub refused and no board to show instead: the card goes back by hand.
            if !store::is_pending(&self.move_req) {
                self.undo_move();
            }
            request_error_into(&mut self.error, &req);
            relayout(cx);
            return;
        }
        if !store::is_pending(&self.move_req) {
            self.moved_id = None;
        }
        self.error = None;
        // A carried card's arg is its place on the board shown: dropped after the new one replaces it, it would name
        // another card.
        if let Some(pane) = cx.pane()
            && pane.top().as_ref() == Some(cx.screen())
        {
            pane.cancel_carry(self.base + A_CARD);
        }
        let result = req.result.unwrap_or_default();
        self.show(&result);
        // A refusal is not saved: the board last read stays the one shown the next time.
        if self.has_board && self.board.error.is_none() {
            cache_store(&cache_key(&self.project.repo), &result);
        }
        relayout(cx);
    }

    /// C `project_board_load`: the saved board until the server answers, then the server's (`fresh` past its cache).
    pub fn load(&mut self, cx: &Cx, fresh: bool) {
        if !offered(&self.project) {
            return;
        }
        if !self.has_board
            && let Some(saved) = cache_value(&cache_key(&self.project.repo))
        {
            self.show(&saved);
        }
        self.req = None;
        let mut args = Json::object();
        args.set("repo", self.project.repo.as_str());
        if fresh {
            args.set("fresh", "1");
        }
        let done = self.host.deliver(cx, |p: &mut BoardTab, cx, req: Request| p.board_done(cx, req));
        self.req = Some(store::call("project_board", args, 0, done));
    }

    /// C `board_tab_set_pulls`: the host's `pulls` read, for the pull requests that close each issue card.
    pub fn set_pulls(&mut self, issues: Vec<IssueSummary>, pulls: Vec<PullSummary>) {
        self.issues = issues;
        self.pulls = pulls;
    }

    /// C `board_tab_open`. While a card is moving, the read after the move is the first.
    pub fn open_tab(&mut self, cx: &Cx) {
        if !self.loaded && !store::is_pending(&self.req) && !store::is_pending(&self.move_req) {
            self.load(cx, false);
        }
    }

    /// C `board_tab_refresh`.
    pub fn refresh_tab(&mut self, cx: &Cx) {
        self.move_error = None;
        self.load(cx, true);
        relayout(cx);
    }

    // MARK: - Actions

    fn open_card(&self, card: &ProjectCard) {
        let here = card.repo.as_deref().is_some_and(|r| r.eq_ignore_ascii_case(&self.project.repo));
        if here && card.kind == "issue" && store::supports("issue") {
            // The issue screen reads the rest itself; the card gives it what to show until it has.
            let issue = IssueSummary {
                number: card.number,
                title: card.title.clone().unwrap_or_default(),
                url: card.url.clone(),
                author: card.author.clone(),
                assignees: card.assignees.clone(),
                labels: card.labels.clone(),
                created_at: card.created_at,
                parent: card.parent.clone(),
                ..IssueSummary::default()
            };
            app::set_overlay(Some(issue_detail_screen_new(&self.project, &issue)));
            return;
        }
        if here && card.kind == "pull" && store::supports("pull") {
            app::set_overlay(Some(pull_detail_screen_new(&self.project, card.number, None)));
            return;
        }
        if let Some(url) = card.url.as_deref().filter(|u| safe_web_url(u)) {
            open_web_url(url);
        }
    }

    /// A pull request of this project opens in the side panel, as its card would; any other on GitHub.
    fn open_card_pull(&self, card: &ProjectCard, index: usize) {
        let pulls = self.card_pulls(card);
        let Some(l) = pulls.get(index) else { return };
        if !board_link_is_foreign(l, &self.project.repo) && store::supports("pull") {
            app::set_overlay(Some(pull_detail_screen_new(&self.project, l.number, pulls_find(&self.pulls, l.number))));
        } else if let Some(url) = l.url.as_deref().filter(|u| safe_web_url(u)) {
            open_web_url(url);
        }
    }

    fn set_assignee(&mut self, cx: &Cx, assignee: Option<&str>) {
        self.assignee = assignee.filter(|a| !a.is_empty()).map(str::to_string);
        self.filter_save();
        relayout(cx);
    }

    /// The picker's menu: everyone, then each assignee with how many cards they have.
    fn pick_assignee(&mut self, cx: &Cx, pt: POINT) {
        let Some(hwnd) = cx.hwnd() else { return };
        let options = project_board_assignees(&self.board, self.pick());
        let checked = |on: bool| if on { MF_CHECKED } else { MENU_ITEM_FLAGS(0) };
        // SAFETY: a popup menu made, tracked and destroyed here; every string outlives the AppendMenuW that copies it.
        let chosen = unsafe {
            let Ok(menu) = CreatePopupMenu() else { return };
            let all = utf8_to_wide("All assignees");
            let _ = AppendMenuW(menu, MF_STRING | checked(self.pick().is_empty()), 1, PCWSTR(all.as_ptr()));
            for (i, o) in options.iter().enumerate() {
                let label = utf8_to_wide(&format!("{} ({})", o.text, o.count));
                let picked = !self.pick().is_empty() && self.pick().eq_ignore_ascii_case(&o.value);
                let _ = AppendMenuW(menu, MF_STRING | checked(picked), 2 + i, PCWSTR(label.as_ptr()));
            }
            let chosen = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTALIGN | TPM_TOPALIGN, pt.x, pt.y, None, hwnd, None);
            let _ = DestroyMenu(menu);
            chosen.0 as usize
        };
        if chosen == 1 {
            self.set_assignee(cx, None);
        } else if chosen >= 2 && chosen - 2 < options.len() {
            let value = options[chosen - 2].value.clone();
            self.set_assignee(cx, Some(&value));
        }
    }

    /// C `board_tab_action`: true when the action is the tab's.
    pub fn handle(&mut self, cx: &Cx, action: i32, arg: isize, pt: POINT) -> bool {
        if action < self.base || action >= self.base + ACTIONS {
            return false;
        }
        match action - self.base {
            A_CARD => {
                if let Some(card) = self.card_at(arg).cloned() {
                    self.open_card(&card);
                }
            }
            A_CARD_PULL => {
                if let Some(card) = self.card_at(arg >> 8).cloned() {
                    self.open_card_pull(&card, (arg & 0xFF) as usize);
                }
            }
            A_FILTER_ASSIGNEE => {
                if cx.pane().is_some() {
                    self.pick_assignee(cx, pt);
                }
            }
            A_CLEAR_FILTER => self.set_assignee(cx, None),
            A_OPEN_GITHUB => {
                let view = self.board.view_url.as_deref().filter(|u| safe_web_url(u));
                if let Some(url) = view.or(self.board.url.as_deref()).filter(|u| safe_web_url(u)) {
                    open_web_url(url);
                }
            }
            _ => {}
        }
        true
    }
}

impl ProjectTab for BoardTab {
    fn open(&mut self, cx: &Cx) {
        self.open_tab(cx);
    }
    fn refresh(&mut self, cx: &Cx) {
        self.refresh_tab(cx);
    }
    fn layout(&mut self, cx: &Cx, doc: &mut Doc, w: i32) {
        self.layout_tab(cx, doc, w);
    }
    fn header(&mut self, _cx: &Cx, info: &mut HeaderInfo) {
        self.header_tab(info);
    }
    fn action(&mut self, cx: &Cx, action: i32, arg: isize, pt: POINT) -> bool {
        self.handle(cx, action, arg, pt)
    }
    fn drag(&mut self, cx: &Cx, action: i32, arg: isize, pt: POINT, phase: DragPhase) {
        self.drag_card(cx, action, arg, pt, phase);
    }
    /// C `board_tab_free`.
    fn destroy(&mut self, cx: &Cx) {
        self.req = None;
        self.move_req = None;
        // The side panel showed one of this board's cards. A board that was never shown (a duplicate
        // `app_show_detail` throws away) owns no panel.
        if cx.pane().is_some() {
            app::set_overlay(None);
        }
    }
}
