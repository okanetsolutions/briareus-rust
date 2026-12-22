//! Port of app/screen_pulls.c: the board screen itself, its callbacks and constructor.

use super::actions::{action_prompt, row_actions};
use super::internal::*;
use super::issue::issue_detail_new;
use super::list_header::{current_filter, filter_pick, filters_restore, filters_save, pulls_header, review_login};
use super::list_issues::{issue_pages_load, issue_pages_reset, listed_issues};
use super::list_loading::{
    board_merge, board_pulls_read, board_start, list_retry_arm, list_retry_fired, list_retry_stop, pulls_load, pulls_refresh_list,
};
use super::list_review_quality::review_quality_load;
use super::list_view::{pull_menu, pulls_layout};
use super::pull::{board_open_run, pull_detail_new};
use crate::app;
use crate::doc::Doc;
use crate::project::{ProjectTab, TabHost, board, db, deployments, envoyer, files, forge, locate_in, memories, run, sftp, ssh};
use crate::screens::{Cx, DragPhase, HeaderInfo, Screen, ScreenRef};
use briareus_core::board::{BoardFilter, FilterKind, issue_folds_toggle, stack_position_parse};
use briareus_core::json::Json;
use briareus_core::models::Project;
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, MF_GRAYED, MF_SEPARATOR, MF_STRING, TPM_RETURNCMD, TPM_RIGHTALIGN, TPM_TOPALIGN, TrackPopupMenu,
};
use windows::core::PCWSTR;

/// Where the issue screen keeps its read of issue `number`, which the board and the pull request screen share.
pub(crate) fn saved_issue_key(repo: &str, number: i32) -> String {
    format!("issue:{repo}#{number}")
}

/// An issue's Status on the first of its project boards that gives it one; `None` on none.
pub(crate) fn issue_project_status(issue: &Json) -> Option<&str> {
    issue.get("projects").items().iter().find_map(|p| p.get("status").str_nonempty())
}

impl PullsScreen {
    /// Row `i`'s "…" menu at `pt` (screen coordinates), as [`pull_menu`] lists it; the chosen item's action and arg.
    fn pull_more(&self, cx: &Cx, i: usize, pt: POINT) -> Option<(i32, isize)> {
        let items = pull_menu(self, i);
        let labels: Vec<Vec<u16>> = items.iter().map(|(l, ..)| l.encode_utf16().chain(std::iter::once(0)).collect()).collect();
        let hwnd = cx.hwnd().unwrap_or_default();
        // SAFETY: a popup menu made, tracked and destroyed here; the strings outlive the calls that read them.
        let chosen = unsafe {
            let Ok(menu) = CreatePopupMenu() else { return None };
            for (k, ((_, _, _, enabled), label)) in items.iter().zip(&labels).enumerate() {
                if k == 1 {
                    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
                }
                let flags = if *enabled { MF_STRING } else { MF_STRING | MF_GRAYED };
                let _ = AppendMenuW(menu, flags, k + 1, PCWSTR(label.as_ptr()));
            }
            let chosen = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTALIGN | TPM_TOPALIGN, pt.x, pt.y, None, hwnd, None);
            let _ = DestroyMenu(menu);
            chosen.0
        };
        let (_, action, arg, enabled) = items.get(usize::try_from(chosen).ok()?.checked_sub(1)?)?;
        enabled.then_some((*action, *arg))
    }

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
    fn destroy(&mut self, cx: &Cx) {
        if let Some(x) = self.ssh.as_mut() {
            x.destroy(cx);
        }
        if let Some(x) = self.sftp.as_mut() {
            x.destroy(cx);
        }
        if let Some(x) = self.run.as_mut() {
            ProjectTab::destroy(x, cx);
        }
        if let Some(x) = self.db.as_mut() {
            ProjectTab::destroy(x, cx);
        }
        if let Some(x) = self.forge.as_mut() {
            ProjectTab::destroy(x, cx);
        }
        self.deployments = None;
        self.envoyer = None;
        if let Some(x) = self.board_tab.as_mut() {
            ProjectTab::destroy(x, cx);
        }
        if let Some(x) = self.files.as_mut() {
            ProjectTab::destroy(x, cx);
        }
        if let Some(x) = self.memories.as_mut() {
            ProjectTab::destroy(x, cx);
        }
        self.search.destroy();
        self.req = None;
        self.req_actions = None;
        self.req_start = None;
        self.req_merge = None;
        self.poller.stop();
        list_retry_stop(&mut self.poller, &mut self.list_retry_armed);
        self.req_runs = None;
        self.req_status = None;
        self.req_review_quality = None;
        issue_pages_reset(self);
    }

    fn layout(&mut self, cx: &Cx, doc: &mut Doc) {
        pulls_layout(self, cx, doc);
    }

    fn header(&mut self, cx: &Cx, info: &mut HeaderInfo) {
        pulls_header(self, cx, info);
    }

    fn action(&mut self, cx: &Cx, action: i32, arg: isize, pt: POINT) {
        let handled = self.ssh.as_mut().is_some_and(|x| x.action(cx, action, arg, pt))
            || self.sftp.as_mut().is_some_and(|x| x.action(cx, action, arg, pt))
            || self.run.as_mut().is_some_and(|x| x.action(cx, action, arg, pt))
            || self.db.as_mut().is_some_and(|x| x.action(cx, action, arg, pt))
            || self.forge.as_mut().is_some_and(|x| x.action(cx, action, arg, pt))
            || (self.tab == TAB_DEPLOYMENTS && self.deployments.as_mut().is_some_and(|x| x.action(cx, action, arg, pt)))
            || (self.tab == TAB_ENVOYER && self.envoyer.as_mut().is_some_and(|x| x.action(cx, action, arg, pt)))
            || self.board_tab.as_mut().is_some_and(|x| x.action(cx, action, arg, pt))
            || self.files.as_mut().is_some_and(|x| x.action(cx, action, arg, pt))
            || (self.tab == TAB_MEMORIES && self.memories.as_mut().is_some_and(|x| x.action(cx, action, arg, pt)));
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
            ACT_FOCUS_SEARCH => self.search.focus(),
            ACT_CLEAR_SEARCH => self.search.clear(cx),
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
                    || ((arg == TAB_SSH || arg == TAB_SFTP) && ssh::offered())
                    || (arg == TAB_RUN && run::offered())
                    || (arg == TAB_DB && db::offered())
                    || (arg == TAB_FORGE && forge::offered())
                    || (arg == TAB_DEPLOYMENTS && deployments::offered())
                    || (arg == TAB_ENVOYER && envoyer::offered())
                    || (arg == TAB_BOARD && board::offered(&self.project))
                    || (arg == TAB_FILES && files::offered())
                    || (arg == TAB_MEMORIES && memories::offered())
                    || arg == TAB_REVIEW;
                self.tab = if offered { arg } else { TAB_PULLS };
                if self.tab == TAB_DEPLOYMENTS
                    && let Some(tab) = self.deployments.as_mut()
                {
                    tab.open(cx);
                }
                if self.tab == TAB_ENVOYER
                    && let Some(tab) = self.envoyer.as_mut()
                {
                    tab.open(cx);
                }
                review_quality_load(self, cx);
                if self.tab == TAB_RUN
                    && let Some(run) = self.run.as_mut()
                {
                    ProjectTab::open(run, cx);
                }
                if self.tab == TAB_BOARD
                    && let Some(b) = self.board_tab.as_mut()
                {
                    ProjectTab::open(b, cx);
                }
                if self.tab == TAB_FILES
                    && let Some(f) = self.files.as_mut()
                {
                    ProjectTab::open(f, cx);
                }
                if self.tab == TAB_MEMORIES
                    && let Some(m) = self.memories.as_mut()
                {
                    ProjectTab::open(m, cx);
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
            ACT_PULL_MORE => {
                if let Some((action, arg)) = usize::try_from(arg).ok().filter(|&i| i < self.pulls.len()).and_then(|i| self.pull_more(cx, i, pt)) {
                    self.action(cx, action, arg, pt);
                }
            }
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
        if self.run.as_mut().is_some_and(|r| ProjectTab::timer(r, cx, id)) {
            return;
        }
        if self.files.as_mut().is_some_and(|f| ProjectTab::timer(f, cx, id)) {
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

    fn place(&mut self, cx: &Cx, content: &RECT, scroll_y: i32) {
        let (shown, tab) = (self.shown, self.tab);
        if let Some(x) = self.ssh.as_mut() {
            x.place(cx, Some(content), scroll_y, shown && tab == TAB_SSH);
        }
        if let Some(x) = self.sftp.as_mut() {
            x.place(cx, content, scroll_y, shown && tab == TAB_SFTP);
        }
        if let Some(x) = self.run.as_mut() {
            ProjectTab::place(x, cx, content, scroll_y, shown && tab == TAB_RUN);
        }
        if let Some(x) = self.forge.as_mut() {
            ProjectTab::place(x, cx, content, scroll_y, shown && tab == TAB_FORGE);
        }
        if let Some(x) = self.files.as_mut() {
            ProjectTab::place(x, cx, content, scroll_y, shown && tab == TAB_FILES);
        }
        self.search.place(cx, content, scroll_y, shown && tab == TAB_PULLS);
    }

    fn command(&mut self, cx: &Cx, id: i32, code: i32, _control: HWND) {
        if !self.search.command(cx, id, code)
            && !self.files.as_mut().is_some_and(|f| ProjectTab::command(f, cx, id, code))
            && let Some(forge) = self.forge.as_mut()
        {
            ProjectTab::command(forge, cx, id, code);
        }
    }

    fn key(&mut self, cx: &Cx, vk: u32, ctrl: bool, shift: bool) -> bool {
        if self.tab == TAB_FILES {
            return self.files.as_mut().is_some_and(|f| ProjectTab::key(f, cx, vk, ctrl, shift));
        }
        self.tab == TAB_FORGE && self.forge.as_mut().is_some_and(|f| ProjectTab::key(f, cx, vk, ctrl, shift))
    }

    fn can_leave(&mut self, cx: &Cx) -> bool {
        self.deployments.as_mut().is_none_or(|tab| tab.can_leave(cx))
            && self.envoyer.as_mut().is_none_or(|tab| tab.can_leave(cx))
            && self.forge.as_mut().is_none_or(|f| ProjectTab::can_leave(f, cx))
    }

    fn context(&mut self, cx: &Cx, action: i32, arg: isize, pt: POINT) {
        if !self.files.as_mut().is_some_and(|f| ProjectTab::context(f, cx, action, arg, pt))
            && let Some(sftp) = self.sftp.as_mut()
        {
            sftp.context(cx, action, arg, pt);
        }
    }

    fn visible(&mut self, cx: &Cx, shown: bool) {
        self.shown = shown;
        if !shown {
            // C passes no content: the tabs only hide their child controls. The SFTP tab and the trait take a rect, so
            // they get the pane's (or an empty one).
            let content = cx.pane().map(|p| p.content_rect()).unwrap_or_default();
            if let Some(x) = self.ssh.as_mut() {
                x.place(cx, None, 0, false);
            }
            if let Some(x) = self.sftp.as_mut() {
                x.place(cx, &content, 0, false);
            }
            if let Some(x) = self.run.as_mut() {
                ProjectTab::place(x, cx, &content, 0, false);
            }
            if let Some(x) = self.forge.as_mut() {
                ProjectTab::place(x, cx, &content, 0, false);
            }
            if let Some(x) = self.files.as_mut() {
                ProjectTab::place(x, cx, &content, 0, false);
            }
            self.search.place(cx, &content, 0, false);
        }
        if shown {
            review_quality_load(self, cx);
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
            self.req_review_quality = None;
        }
    }

    fn refresh(&mut self, cx: &Cx) {
        match self.tab {
            TAB_SSH => {
                if let Some(x) = self.ssh.as_mut() {
                    x.refresh(cx);
                }
                cx.relayout();
            }
            TAB_SFTP => {
                if let Some(x) = self.sftp.as_mut() {
                    x.refresh(cx);
                }
                cx.relayout();
            }
            TAB_DB => {
                if let Some(x) = self.db.as_mut() {
                    ProjectTab::refresh(x, cx);
                }
                cx.relayout();
            }
            TAB_FORGE => {
                if let Some(x) = self.forge.as_mut() {
                    ProjectTab::refresh(x, cx);
                }
                cx.relayout();
            }
            TAB_DEPLOYMENTS => {
                if let Some(tab) = self.deployments.as_mut() {
                    tab.refresh(cx);
                }
            }
            TAB_ENVOYER => {
                if let Some(tab) = self.envoyer.as_mut() {
                    tab.refresh(cx);
                }
            }
            TAB_RUN => {
                if let Some(x) = self.run.as_mut() {
                    ProjectTab::refresh(x, cx);
                }
            }
            TAB_BOARD => {
                if let Some(x) = self.board_tab.as_mut() {
                    ProjectTab::refresh(x, cx);
                }
            }
            TAB_FILES => {
                if let Some(x) = self.files.as_mut() {
                    ProjectTab::refresh(x, cx);
                }
            }
            TAB_REVIEW => {
                self.req_review_quality = None;
                self.review_quality = None;
                self.review_quality_error = None;
                review_quality_load(self, cx);
                pulls_refresh_list(self, cx);
            }
            TAB_MEMORIES => {
                if let Some(x) = self.memories.as_mut() {
                    ProjectTab::refresh(x, cx);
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
    fn drag(&mut self, cx: &Cx, action: i32, arg: isize, pt: POINT, phase: DragPhase) {
        if self.tab == TAB_BOARD
            && let Some(b) = self.board_tab.as_mut()
        {
            ProjectTab::drag(b, cx, action, arg, pt, phase);
        }
    }
}

/// A tab's [`TabHost`]: where it is inside the board screen.
fn host<T: 'static>(field: fn(&mut PullsScreen) -> Option<&mut T>) -> TabHost<T> {
    TabHost::new(locate_in(field))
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
    let repo = project.repo.as_str();
    s.ssh = Some(ssh::ProjectSsh::new(Some(repo), locate_in(|s: &mut PullsScreen| s.ssh.as_mut()), ACT_SSH_BASE));
    s.sftp = Some(sftp::ProjectSftp::new(repo, locate_in(|s: &mut PullsScreen| s.sftp.as_mut()), ACT_SFTP_BASE));
    s.run = Some(run::ProjectRun::new(repo, host(|s| s.run.as_mut()), ACT_RUN_BASE, TIMER_BOARD_RUN_LOG));
    s.db = Some(db::ProjectDb::new(repo, host(|s| s.db.as_mut()), ACT_DB_BASE));
    s.forge = Some(forge::ProjectForge::new(repo, host(|s| s.forge.as_mut()), ACT_FORGE_BASE));
    s.deployments = Some(deployments::ProjectDeployments::new(repo, host(|s| s.deployments.as_mut()), ACT_DEPLOYMENTS_BASE));
    s.envoyer = Some(envoyer::ProjectEnvoyer::new(repo, host(|s| s.envoyer.as_mut()), ACT_ENVOYER_BASE));
    s.board_tab = Some(board::BoardTab::new(project, host(|s| s.board_tab.as_mut()), ACT_BOARD_BASE));
    s.files = Some(files::ProjectFiles::new(repo, host(|s| s.files.as_mut()), ACT_REPO_FILES_BASE, TIMER_FILES_GOTO));
    s.memories = Some(memories::ProjectMemories::new(repo, host(|s| s.memories.as_mut()), ACT_MEMORIES_BASE));
    ScreenRef::new(Some(&format!("pulls:{}", project.repo)), s)
}
