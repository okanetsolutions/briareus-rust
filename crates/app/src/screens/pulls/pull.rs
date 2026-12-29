//! Port of app/screen_pulls_pull.c: the pull request screen: its layout (title and tabs pinned, the tab's content beside
//! GitHub's sidebar on a wide pane), the Run tab's browser placement, its timers, visibility and refresh, and its
//! constructors.

use crate::project::TabHost;
use crate::project::run::{PreviewRetry, run_address_free, run_address_place};
use crate::screens::files::PullFiles;
use crate::webview::{WebView, WebViewAccess};
use super::internal::*;
use super::pull_actions::pull_action;
use super::pull_badges::col_make;
use super::pull_conversation::{layout_conversation, layout_description};
use super::pull_details::{layout_commits, pull_details_reset};
use super::pull_header::{layout_header, layout_tabs};
use super::pull_loading::{conv_cancel, conv_load, pull_load, send};
use super::pull_preview::{kill_timer, layout_run, layout_runs, profiles_load, run_changed, run_log_tick, run_open, set_timer, web_changed, web_reload};
use super::pull_review_editor::{review_editor_command, review_editor_place};
use super::pull_review_writes::{review_approvals_init, review_approvals_layout_begin, review_approvals_place};
use super::pull_reviews::{reviews_back, reviews_clear, reviews_key, reviews_load, reviews_poll, reviews_visible};
use super::pull_reviews_layout::layout_reviews;
use super::pull_sidebar::layout_sidebar;
use crate::app;
use crate::doc::{Doc, Paint};
use crate::screens::{Cx, HeaderInfo, Screen, ScreenRef};
use crate::store::{self, Request};
use crate::theme::{DT_WORDBREAK, FontId, px, theme};
use briareus_core::board::{PullSummary, StackPosition, stack_position_parse};
use briareus_core::json::{Json, NULL};
use briareus_core::models::Project;
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::UI::WindowsAndMessaging::GetClientRect;

/// The main column: what the selected tab holds.
fn layout_main(s: &mut PullScreen, cx: &Cx, doc: &mut Doc, c: Col) {
    if s.tab == PR_TAB_CODE_REVIEWS {
        layout_reviews(s, cx, doc, c);
        return;
    }
    if s.pr.is_null() {
        if s.tab == PR_TAB_SESSIONS {
            layout_runs(s, doc, c);
        } else if s.error.is_none() {
            doc.loading(c.x, c.w, None);
        }
        return;
    }
    match s.tab {
        PR_TAB_FILES => {
            if let Some(files) = &mut s.files {
                files.layout_at(cx, doc, c.x, c.w);
            }
        }
        PR_TAB_CONVERSATION => layout_conversation(s, cx, doc, c),
        PR_TAB_SESSIONS => layout_runs(s, doc, c),
        _ => {
            layout_description(s, cx, doc, c);
            layout_commits(s, doc, c);
        }
    }
}

fn access_done(s: &mut PullScreen, cx: &Cx, req: Request) {
    s.access_read = true;
    if req.ok {
        let result = req.result.as_ref().unwrap_or(&NULL);
        s.access_id = result.get("clientId").dup_str();
        s.access_secret = result.get("clientSecret").dup_str();
        s.access_suffix = result.get("hostSuffix").dup_str();
    }
    run_changed(cx);
}

fn intersect(a: &RECT, b: &RECT) -> Option<RECT> {
    let r = RECT { left: a.left.max(b.left), top: a.top.max(b.top), right: a.right.min(b.right), bottom: a.bottom.min(b.bottom) };
    (r.left < r.right && r.top < r.bottom).then_some(r)
}

/// F5: reads everything again; on the Run tab it reloads the page, as in a browser (C `screen_pulls_pull_refresh`).
pub(crate) fn pull_refresh(s: &mut PullScreen, cx: &Cx) {
    if s.tab == PR_TAB_RUN && s.web.is_some() {
        web_reload(s, cx);
        return;
    }
    // Refreshing is how an uncertain start is checked: its conversation is listed in the Sessions tab if it began.
    s.uncertain = false;
    s.write_error = None;
    s.edit_error = None;
    s.branch_note = None;
    s.req_body = None;
    s.body_read = false;
    s.req_issue = None;
    s.issues_read = false;
    s.issue_incoming = None;
    pull_details_reset(s);
    s.reviews.req = None;
    s.reviews.req_approvals = None;
    s.reviews.approval_requirement = None;
    s.reviews.approvals_error = None;
    s.reviews.req_decisions = None;
    s.reviews.decisions = None;
    s.reviews.decisions_error = None;
    s.reviews.decision_edit = None;
    reviews_load(s, cx, true);
    s.req_pull = None;
    pull_load(s, cx);
    if let Some(files) = &mut s.files
        && files.started()
    {
        files.refresh(cx);
    }
    cx.relayout();
}

impl Screen for PullScreen {
    fn destroy(&mut self, cx: &Cx) {
        let s = self;
        s.req_pull = None;
        s.req_rows = None;
        s.req_actions = None;
        s.req_sessions = None;
        s.req_start = None;
        s.req_merge = None;
        s.req_body = None;
        s.req_delete_run = None;
        s.req_issue = None;
        s.req_edit = None;
        s.req_update_branch = None;
        pull_details_reset(s);
        reviews_clear(s);
        s.poller.stop();
        if let Some(files) = &mut s.files {
            files.destroy(cx);
        }
        s.files = None;
        s.req_run = None;
        s.req_profiles = None;
        s.req_log = None;
        kill_timer(cx, TIMER_RUN_LOG);
        s.retry.stop(cx);
        run_address_free(&mut s.address);
        s.web = None;
        s.req_access = None;
        conv_cancel(s);
    }

    fn layout(&mut self, cx: &Cx, doc: &mut Doc) {
        let s = self;
        let t = theme();
        // Until the editor lays its reason box out again, and the approvals card its note box.
        s.reviews.reason_laid = false;
        review_approvals_layout_begin(s);
        let w = doc.width;
        doc.space(px(14));
        if let Some(error) = &s.error {
            doc.notice(px(4), w - px(8), error);
            doc.space(px(10));
        }
        if let Some(error) = &s.write_error {
            doc.notice(px(4), w - px(8), error);
            if s.uncertain {
                doc.space(px(4));
                doc.text(
                    px(4),
                    w - px(8),
                    "The request may have completed. Refresh (F5) and look for its conversation in the Sessions tab before starting another agent.",
                    FontId::Caption,
                    t.secondary,
                    DT_WORDBREAK,
                );
            }
            doc.space(px(10));
        }
        let head = Col { x: 0, w, ix: px(4), iw: w - px(8) };
        layout_header(s, cx, doc, head);
        doc.space(px(12));
        layout_tabs(s, cx, doc, head);
        // With the sidebar, the title and the tabs stay at the top while the tab's content scrolls beneath them, unless
        // they would take most of the view (a long stack overview).
        let view = cx.pane().map(|p| p.content_rect()).unwrap_or_default();
        let view_h = view.bottom - view.top;
        let files = s.tab == PR_TAB_FILES && !s.pr.is_null();
        if s.tab != PR_TAB_RUN && !files && doc.y < view_h / 2 {
            doc.pin(doc.count(), doc.y);
        }
        doc.space(px(18));
        if s.tab == PR_TAB_RUN {
            layout_run(s, cx, doc, w);
            return;
        } else if files || s.tab == PR_TAB_CODE_REVIEWS {
            // Tables and file diffs use the whole pane so their columns remain readable.
            layout_main(s, cx, doc, col_make(0, w));
        } else if w >= px(880) {
            // Wide: the conversation on the left, GitHub's sidebar on the right. The sidebar stays in view beside the
            // conversation, and scrolls on its own when it is taller than the view.
            let side_w = (w * 26 / 100).clamp(px(240), px(320));
            let gap = px(28);
            let main = col_make(0, w - side_w - gap);
            let side = Col { x: w - side_w, w: side_w, ix: w - side_w, iw: side_w };
            doc.scroll_width = main.w;
            let top = doc.y;
            layout_main(s, cx, doc, main);
            let main_bottom = doc.y;
            let side_top = top - px(14);
            doc.y = side_top;
            let side_first = doc.count();
            layout_sidebar(s, cx, doc, side);
            if doc.pin_last != 0 {
                // The page is as long as the conversation, or as the sidebar's window when that is longer.
                let mut side_h = doc.y - side_top;
                let room = view_h - side_top - px(12);
                if side_h > room {
                    // It scrolls on its own, so its bar takes the last 10px instead of covering the buttons' and badges'
                    // edges: laid out again that much narrower, with an unpainted spacer keeping its window to the edge.
                    // The spacer sits level with the first item, so the window's top stays where that item starts.
                    doc.truncate(side_first);
                    doc.y = side_top;
                    let narrow = Col { x: side.x, w: side.w - px(10), ix: side.ix, iw: side.iw - px(10) };
                    layout_sidebar(s, cx, doc, narrow);
                    let first_top = if doc.count() > side_first { doc.items[side_first].rc.top } else { side_top };
                    let spacer = RECT { left: w - 1, top: first_top, right: w, bottom: first_top + 1 };
                    doc.add(&spacer, Paint::None);
                    side_h = room;
                }
                doc.y = (side_top + side_h).max(main_bottom);
                doc.sticky(side_first, doc.count(), doc.y);
            } else if doc.y < main_bottom {
                doc.y = main_bottom;
            }
        } else {
            layout_main(s, cx, doc, col_make(0, w));
            doc.space(px(6));
            let side = Col { x: px(4), w: w - px(8), ix: px(4), iw: w - px(8) };
            layout_sidebar(s, cx, doc, side);
        }
        doc.space(px(16));
    }

    fn header(&mut self, _cx: &Cx, info: &mut HeaderInfo) {
        info.title = "Pull request".to_string();
        info.subtitle = format!("{} #{}", self.project.repo, self.number);
    }

    fn action(&mut self, cx: &Cx, action: i32, arg: isize, pt: POINT) {
        pull_action(self, cx, action, arg, pt);
    }

    fn timer(&mut self, cx: &Cx, id: usize) {
        let s = self;
        if let Some(files) = &mut s.files
            && files.timer(cx, id)
        {
            return;
        }
        if id == TIMER_RUN_LOG {
            run_log_tick(s, cx);
            return;
        }
        if id == s.retry.timer {
            if s.retry.tick(cx, s.web.as_ref()) {
                run_changed(cx);
            }
            return;
        }
        if s.poller.fired(id) {
            let enabled = !s.busy && !s.merging && !s.editing && !s.updating_branch && !s.dialog_open;
            if enabled {
                pull_load(s, cx);
                reviews_poll(s, cx);
            } else {
                s.poller.finished(false, -1.0);
            }
        }
    }

    fn place(&mut self, cx: &Cx, content: &RECT, scroll_y: i32) {
        let s = self;
        review_editor_place(s, cx, content, scroll_y);
        let approvals = s.shown && s.tab == PR_TAB_CODE_REVIEWS && !s.reviews.open;
        review_approvals_place(s, cx, Some(content), scroll_y, approvals);
        s.retry.visible(cx, s.web.as_ref(), s.shown && s.tab == PR_TAB_RUN);
        let mut on = s.shown && s.tab == PR_TAB_RUN && s.run_url.is_some() && !s.run_busy;
        // The browser is a child of the pane, so it starts once the tab is first shown in one, and once the service
        // token that lets it past Cloudflare Access has been read.
        if on && s.web.is_none() && !s.access_read && store::supports("preview_access") {
            if s.req_access.is_none() {
                s.req_access = Some(send(
                    "preview_access",
                    Json::object(),
                    0,
                    TAG_ACCESS,
                    cx.deliver(|s: &mut PullScreen, cx, req: Request| {
                        s.req_access = None;
                        access_done(s, cx, req);
                    }),
                ));
            }
            // The address shows meanwhile.
            run_address_place(&mut s.address, cx, s.web.as_ref(), s.run_url.as_deref(), Some(content), scroll_y, on);
            return;
        }
        if on
            && s.web.is_none()
            && let (Some(pane), Some(url)) = (cx.pane(), s.run_url.as_deref())
        {
            let access = WebViewAccess {
                client_id: s.access_id.clone(),
                client_secret: s.access_secret.clone(),
                host_suffix: s.access_suffix.clone(),
            };
            s.web = Some(WebView::new(pane.hwnd(), url, Some(&access), web_changed(cx)));
        }
        run_address_place(&mut s.address, cx, s.web.as_ref(), s.run_url.as_deref(), Some(content), scroll_y, on);
        let Some(web) = &s.web else { return };
        if on && let Some(pane) = cx.pane() {
            let mut rc = RECT::default();
            // SAFETY: the pane's own window.
            let _ = unsafe { GetClientRect(pane.hwnd(), &mut rc) };
            let m = (rc.right - rc.left - pane.content_width()) / 2;
            let r = RECT {
                left: content.left + m + s.web_rc.left,
                top: content.top + s.web_rc.top - scroll_y,
                right: content.left + m + s.web_rc.right,
                bottom: content.top + s.web_rc.bottom - scroll_y,
            };
            match intersect(&r, content) {
                Some(visible) => web.set_bounds(&visible),
                None => on = false,
            }
        }
        web.show(on && !s.retry.covers());
    }

    fn visible(&mut self, cx: &Cx, shown: bool) {
        let s = self;
        s.shown = shown;
        if !shown {
            run_address_place(&mut s.address, cx, s.web.as_ref(), s.run_url.as_deref(), None, 0, false);
            if let Some(web) = &s.web {
                web.show(false);
            }
            s.retry.visible(cx, s.web.as_ref(), false);
        }
        if shown {
            profiles_load(s, cx);
            if s.run_busy {
                set_timer(cx, TIMER_RUN_LOG, 1500);
            }
        } else {
            s.reviews.req = None;
            s.reviews.req_approvals = None;
            s.reviews.req_decisions = None;
            // C passes no content; with the screen hidden, the editor's place hides the reason box whatever the rect.
            review_editor_place(s, cx, &RECT::default(), 0);
            review_approvals_place(s, cx, None, 0, false);
            kill_timer(cx, TIMER_RUN_LOG);
        }
        if shown {
            if let Some(pane) = cx.pane() {
                s.poller.start(&pane, TIMER_POLL, 30000);
            }
            if s.tab == PR_TAB_FILES
                && let Some(files) = &mut s.files
            {
                files.load(cx);
            }
            if s.tab == PR_TAB_CONVERSATION {
                conv_load(s, cx);
            }
        } else {
            s.poller.stop();
            if let Some(files) = &mut s.files {
                files.cancel();
            }
            conv_cancel(s);
            s.req_pull = None;
            s.req_rows = None;
            s.req_actions = None;
            s.req_sessions = None;
            s.req_body = None;
            s.req_issue = None;
        }
    }

    fn command(&mut self, cx: &Cx, _id: i32, code: i32, control: HWND) {
        review_editor_command(self, cx, control, code);
    }

    fn key(&mut self, cx: &Cx, vk: u32, ctrl: bool, shift: bool) -> bool {
        reviews_key(self, cx, vk, ctrl, shift)
    }

    fn back(&mut self, cx: &Cx) -> bool {
        reviews_back(self, cx)
    }

    fn refresh(&mut self, cx: &Cx) {
        pull_refresh(self, cx);
    }

    fn activated(&mut self, cx: &Cx, active: bool) {
        if active && let Some(pane) = cx.pane() {
            self.poller.start(&pane, TIMER_POLL, 30000);
        }
    }

    fn window_visible(&mut self, cx: &Cx, shown: bool) {
        reviews_visible(self, cx, shown);
    }
}

/// C `pull_detail_screen_new`, id "pull:<repo>#<number>": a pull request, with its place in a stack and the board's row
/// when the board knows them.
pub fn pull_detail_new(project: &Project, number: i32, stack: Option<&StackPosition>, summary: Option<&PullSummary>) -> ScreenRef {
    let s = PullScreen {
        project: project.clone(),
        number,
        stack: stack.cloned(),
        summary: summary.cloned(),
        pr: Json::Null,
        catalog: Json::array(),
        retry: PreviewRetry::new(TIMER_RUN_RETRY),
        ..Default::default()
    };
    let mut s = s;
    // The Files changed tab finds itself again inside the screen.
    let host = TabHost::new(|s| s.as_any_mut().downcast_mut::<PullScreen>().and_then(|p| p.files.as_mut()));
    s.files = Some(PullFiles::new(project, number, host, ACT_FILES_BASE, TIMER_FILES_PAGE));
    let screen = ScreenRef::new(Some(&format!("pull:{}#{}", project.repo, number)), s);
    screen.with_as::<PullScreen, _>(review_approvals_init);
    screen
}

/// C `pull_code_reviews_screen_new`: the pull request opened on its Code reviews tab, where its review outcome,
/// security pass and approvals are.
pub fn pull_code_reviews_new(project: &Project, number: i32) -> ScreenRef {
    let screen = pull_detail_new(project, number, None, None);
    screen.with_as::<PullScreen, _>(|s, _| s.tab = PR_TAB_CODE_REVIEWS);
    screen
}

/// The board's ▶ Run on a row: opens the pull request on its Run tab (C `screen_pulls_board_open_run`).
pub(crate) fn board_open_run(s: &mut PullsScreen, cx: &Cx, index: usize) {
    let Some(pull) = s.pulls.get(index) else { return };
    let stack = stack_position_parse(pull.raw.get("stack"), s.board.get("stacks"));
    let screen = pull_detail_new(&s.project, pull.number, stack.as_ref(), Some(pull));
    screen.with_as::<PullScreen, _>(run_open);
    app::push_from(cx.screen(), screen);
}
