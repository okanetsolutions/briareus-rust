//! Port of app/screen_pulls.c: the board screen itself, its callbacks and constructor.

use super::actions::{action_prompt, row_actions};
use super::foreign::{
    BoardTab, ProjectDb, ProjectFiles, ProjectForge, ProjectRun, ProjectSftp, ProjectSsh, board_tab_offered, project_db_offered,
    project_files_offered, project_forge_offered, project_run_offered, project_ssh_offered,
};
use super::internal::*;
use super::issue::issue_detail_new;
use super::list_header::{current_filter, filter_pick, filters_restore, filters_save, pulls_header, review_login};
use super::list_issues::{issue_pages_load, issue_pages_reset, listed_issues};
use super::list_loading::{
    board_merge, board_pulls_read, board_start, list_retry_arm, list_retry_fired, list_retry_stop, pulls_load, pulls_refresh_list,
};
use super::list_view::pulls_layout;
use super::pull::{board_open_run, pull_detail_new};
use crate::app;
use crate::doc::Doc;
use crate::screens::{Cx, DragPhase, HeaderInfo, Screen, ScreenRef};
use briareus_core::board::{BoardFilter, FilterKind, issue_folds_toggle, stack_position_parse};
use briareus_core::json::Json;
use briareus_core::models::Project;
use windows::Win32::Foundation::{HWND, POINT, RECT};

/// Where the issue screen keeps its read of issue `number`, which the board and the pull request screen share.
pub(crate) fn saved_issue_key(repo: &str, number: i32) -> String {
    format!("issue:{repo}#{number}")
}

/// An issue's Status on the first of its project boards that gives it one; `None` on none.
pub(crate) fn issue_project_status(issue: &Json) -> Option<&str> {
    issue.get("projects").items().iter().find_map(|p| p.get("status").str_nonempty())
}

impl PullsScreen {
    /// A picker or toggle changed: the opening filter is given up, the picks saved, the page and header redrawn.
    fn filters_changed(&mut self, cx: &Cx) {
        self.has_opening = false;
        filters_save(self);
        cx.relayout();
        cx.header_changed();
    }

    fn pull_action(&mut self, cx: &Cx, arg: isize) {
        if arg < 0 {
            return;
        }
        let (index, k) = ((arg / ACTION_STRIDE) as usize, (arg % ACTION_STRIDE) as usize);
        if index >= self.pulls.len() || self.busy || self.uncertain || self.dialog_open {
            return;
        }
        // The rows may be replaced while the prompt is up, so what the start needs is copied first.
        let number = self.pulls[index].number;
        let branch = self.pulls[index].branch.clone();
        let actions = row_actions(&self.catalog, Some(&self.pulls[index]), 0);
        let Some(action) = actions.get(k) else { return };
        if action.id == "run" {
            board_open_run(self, cx, index);
            return;
        }
        let pane = cx.pane();
        self.dialog_open = true;
        let answer = action_prompt(cx, &self.project.repo, action, number);
        let live = pane.as_ref().is_some_and(|p| p.contains_screen(cx.screen()));
        let current = live && pane.as_ref().and_then(|p| p.top()).as_ref() == Some(cx.screen());
        if live {
            self.dialog_open = false;
        }
        if let (Some((input, runtime)), true) = (answer, current) {
            board_start(self, cx, number, &branch, action, input.as_deref(), runtime.as_ref());
        }
    }
}

impl Screen for PullsScreen {
    fn destroy(&mut self, _cx: &Cx) {
        self.req = None;
        self.req_actions = None;
        self.req_start = None;
        self.req_merge = None;
        self.poller.stop();
        list_retry_stop(&mut self.poller, &mut self.list_retry_armed);
        self.req_runs = None;
        self.req_status = None;
        issue_pages_reset(self);
    }

    fn layout(&mut self, cx: &Cx, doc: &mut Doc) {
        pulls_layout(self, cx, doc);
    }

    fn header(&mut self, cx: &Cx, info: &mut HeaderInfo) {
        pulls_header(self, cx, info);
    }

    fn action(&mut self, cx: &Cx, action: i32, arg: isize, pt: POINT) {
        let handled = self.ssh.as_mut().is_some_and(|x| x.action(action, arg, pt))
            || self.sftp.as_mut().is_some_and(|x| x.action(action, arg, pt))
            || self.run.as_mut().is_some_and(|x| x.action(action, arg, pt))
            || self.db.as_mut().is_some_and(|x| x.action(action, arg, pt))
            || self.forge.as_mut().is_some_and(|x| x.action(action, arg, pt))
            || self.board_tab.as_mut().is_some_and(|x| x.action(action, arg, pt))
            || self.files.as_mut().is_some_and(|x| x.action(action, arg, pt));
        if handled {
            return;
        }
        match action {
            ACT_FILTER_CHECKS => {
                self.pull_filter.hide_failing_checks = !self.pull_filter.hide_failing_checks;
                self.filters_changed(cx);
            }
            ACT_FILTER_STACK => {
                self.hide_later_stacked = !self.hide_later_stacked;
                self.filters_changed(cx);
            }
            ACT_FILTER_AUTHOR => filter_pick(self, cx, FilterKind::Author, pt),
            ACT_FILTER_REVIEWER => filter_pick(self, cx, FilterKind::Reviewer, pt),
            ACT_FILTER_ASSIGNEE => filter_pick(self, cx, FilterKind::Assignee, pt),
            ACT_FILTER_LABEL => filter_pick(self, cx, FilterKind::Label, pt),
            ACT_REFRESH => self.refresh(cx),
            ACT_REVIEW_LOGIN => review_login(cx),
            ACT_MERGE_PULL => {
                if arg >= 0 {
                    board_merge(self, cx, arg as usize);
                }
            }
            ACT_RUNS => {
                if let Some(pull) = usize::try_from(arg).ok().and_then(|i| self.pulls.get(i)) {
                    app::push_from(cx.screen(), pull_detail_new(&self.project, pull.number, None, Some(pull)));
                }
            }
            ACT_TAB => {
                // The side panel belongs to the Board tab's cards.
                if self.tab == TAB_BOARD && arg != TAB_BOARD as isize && !app::set_overlay(None) {
                    return;
                }
                let arg = i32::try_from(arg).unwrap_or(-1);
                let offered = arg == TAB_ISSUES
                    || ((arg == TAB_SSH || arg == TAB_SFTP) && project_ssh_offered())
                    || (arg == TAB_RUN && project_run_offered())
                    || (arg == TAB_DB && project_db_offered())
                    || (arg == TAB_FORGE && project_forge_offered())
                    || (arg == TAB_BOARD && board_tab_offered(&self.project))
                    || (arg == TAB_FILES && project_files_offered())
                    || arg == TAB_REVIEW;
                self.tab = if offered { arg } else { TAB_PULLS };
                if self.tab == TAB_RUN
                    && let Some(run) = self.run.as_mut()
                {
                    run.open();
                }
                if self.tab == TAB_BOARD
                    && let Some(b) = self.board_tab.as_mut()
                {
                    b.open();
                }
                if self.tab == TAB_FILES
                    && let Some(f) = self.files.as_mut()
                {
                    f.open();
                }
                cx.relayout();
                cx.header_changed();
            }
            ACT_CLEAR => {
                if self.tab == TAB_PULLS {
                    self.hide_later_stacked = false;
                }
                *current_filter(self) = BoardFilter::default();
                self.filters_changed(cx);
            }
            ACT_OPEN_PULL => {
                let Some(pull) = usize::try_from(arg).ok().and_then(|i| self.pulls.get(i)) else { return };
                let stack = stack_position_parse(pull.raw.get("stack"), self.board.get("stacks"));
                app::push_from(cx.screen(), pull_detail_new(&self.project, pull.number, stack.as_ref(), Some(pull)));
            }
            ACT_FOLD_ISSUE => {
                issue_folds_toggle(&mut self.issue_folds, arg as i32);
                cx.relayout();
            }
            ACT_OPEN_ISSUE => {
                let listed = listed_issues(self);
                if let Some(issue) = usize::try_from(arg).ok().and_then(|i| listed.get(i)) {
                    app::push_from(cx.screen(), issue_detail_new(&self.project, issue));
                }
            }
            ACT_MORE_ISSUES => issue_pages_load(self, cx),
            ACT_PULL_ACTION => self.pull_action(cx, arg),
            _ => {}
        }
    }

    fn timer(&mut self, cx: &Cx, id: usize) {
        if list_retry_fired(&mut self.poller, &mut self.list_retry_armed, &self.project.repo, id, self.dialog_open) {
            let fresh = self.fresh_pending;
            if board_pulls_read(self, cx, fresh) {
                self.fresh_pending = false;
                self.list_retry_read = true;
            }
            cx.header_changed();
            return;
        }
        if self.run.as_mut().is_some_and(|r| r.timer(id)) {
            return;
        }
        if self.files.as_mut().is_some_and(|f| f.timer(id)) {
            return;
        }
        if self.poller.fired(id) {
            if self.dialog_open {
                self.poller.finished(false, -1.0);
            } else {
                pulls_load(self, cx, false);
            }
        }
    }

    fn place(&mut self, _cx: &Cx, content: &RECT, scroll_y: i32) {
        let (shown, tab) = (self.shown, self.tab);
        if let Some(x) = self.ssh.as_mut() {
            x.place(Some(content), scroll_y, shown && tab == TAB_SSH);
        }
        if let Some(x) = self.sftp.as_mut() {
            x.place(Some(content), scroll_y, shown && tab == TAB_SFTP);
        }
        if let Some(x) = self.run.as_mut() {
            x.place(Some(content), scroll_y, shown && tab == TAB_RUN);
        }
        if let Some(x) = self.forge.as_mut() {
            x.place(Some(content), scroll_y, shown && tab == TAB_FORGE);
        }
        if let Some(x) = self.files.as_mut() {
            x.place(Some(content), scroll_y, shown && tab == TAB_FILES);
        }
    }

    fn command(&mut self, _cx: &Cx, id: i32, code: i32, _control: HWND) {
        if !self.files.as_mut().is_some_and(|f| f.command(id, code))
            && let Some(forge) = self.forge.as_mut()
        {
            forge.command(id, code);
        }
    }

    fn key(&mut self, _cx: &Cx, vk: u32, ctrl: bool, shift: bool) -> bool {
        if self.tab == TAB_FILES {
            return self.files.as_mut().is_some_and(|f| f.key(vk, ctrl, shift));
        }
        self.tab == TAB_FORGE && self.forge.as_mut().is_some_and(|f| f.key(vk, ctrl))
    }

    /// The board gives way to another screen unless a Forge site's unsaved changes are kept.
    fn can_leave(&mut self, _cx: &Cx) -> bool {
        self.forge.as_mut().is_none_or(|f| f.can_leave())
    }

    fn context(&mut self, _cx: &Cx, action: i32, arg: isize, pt: POINT) {
        if !self.files.as_mut().is_some_and(|f| f.context(action, arg, pt))
            && let Some(sftp) = self.sftp.as_mut()
        {
            sftp.context(action, arg, pt);
        }
    }

    fn visible(&mut self, cx: &Cx, shown: bool) {
        self.shown = shown;
        if !shown {
            if let Some(x) = self.ssh.as_mut() {
                x.place(None, 0, false);
            }
            if let Some(x) = self.sftp.as_mut() {
                x.place(None, 0, false);
            }
            if let Some(x) = self.run.as_mut() {
                x.place(None, 0, false);
            }
            if let Some(x) = self.forge.as_mut() {
                x.place(None, 0, false);
            }
            if let Some(x) = self.files.as_mut() {
                x.place(None, 0, false);
            }
        }
        if shown {
            if let Some(pane) = cx.pane() {
                self.poller.start(&pane, TIMER_POLL, 45000);
            }
            list_retry_arm(&mut self.poller, &mut self.list_retry_armed, &self.project.repo);
        } else {
            self.poller.stop();
            list_retry_stop(&mut self.poller, &mut self.list_retry_armed);
            self.list_retry_read = false;
            self.req = None;
            self.req_actions = None;
            self.req_runs = None;
            self.req_status = None;
        }
    }

    fn refresh(&mut self, cx: &Cx) {
        match self.tab {
            TAB_SSH => {
                if let Some(x) = self.ssh.as_mut() {
                    x.refresh();
                }
                cx.relayout();
            }
            TAB_SFTP => {
                if let Some(x) = self.sftp.as_mut() {
                    x.refresh();
                }
                cx.relayout();
            }
            TAB_DB => {
                if let Some(x) = self.db.as_mut() {
                    x.refresh();
                }
                cx.relayout();
            }
            TAB_FORGE => {
                if let Some(x) = self.forge.as_mut() {
                    x.refresh();
                }
                cx.relayout();
            }
            TAB_RUN => {
                if let Some(x) = self.run.as_mut() {
                    x.refresh();
                }
            }
            TAB_BOARD => {
                if let Some(x) = self.board_tab.as_mut() {
                    x.refresh();
                }
            }
            TAB_FILES => {
                if let Some(x) = self.files.as_mut() {
                    x.refresh();
                }
            }
            _ => pulls_refresh_list(self, cx),
        }
    }

    fn activated(&mut self, cx: &Cx, active: bool) {
        if active {
            self.visible(cx, true);
        }
    }

    /// The Board tab's cards are carried between its columns.
    fn drag(&mut self, _cx: &Cx, action: i32, arg: isize, pt: POINT, phase: DragPhase) {
        if self.tab == TAB_BOARD
            && let Some(b) = self.board_tab.as_mut()
        {
            b.drag(action, arg, pt, phase);
        }
    }
}

/// C `pulls_screen_new`: a project's board, id "pulls:<repo>".
pub fn new(project: &Project) -> ScreenRef {
    let mut s = PullsScreen {
        project: project.clone(),
        board: Json::null(),
        catalog: Json::array(),
        issue_status: Json::object(),
        status_read: Json::object(),
        ..Default::default()
    };
    s.has_opening = !filters_restore(&mut s);
    let screen = ScreenRef::new(Some(&format!("pulls:{}", project.repo)), s);
    let host = screen.downgrade();
    let repo = project.repo.as_str();
    screen.with_as(|s: &mut PullsScreen, _| {
        s.ssh = Some(ProjectSsh::new(repo, host.clone(), ACT_SSH_BASE));
        s.sftp = Some(ProjectSftp::new(repo, host.clone(), ACT_SFTP_BASE));
        s.run = Some(ProjectRun::new(repo, host.clone(), ACT_RUN_BASE, TIMER_BOARD_RUN_LOG));
        s.db = Some(ProjectDb::new(repo, host.clone(), ACT_DB_BASE));
        s.forge = Some(ProjectForge::new(repo, host.clone(), ACT_FORGE_BASE));
        s.board_tab = Some(BoardTab::new(project, host.clone(), ACT_BOARD_BASE));
        s.files = Some(ProjectFiles::new(repo, host.clone(), ACT_REPO_FILES_BASE, TIMER_FILES_GOTO));
    });
    screen
}
