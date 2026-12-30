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
use super::pull_preview::{kill_timer, layout_run, layout_runs, profiles_load, relayout_run, run_changed, run_log_tick, run_open, set_timer, web_changed, web_reload};
use super::pull_review_editor::{review_editor_command, review_editor_place};
use super::pull_review_writes::{review_approvals_init, review_approvals_layout_begin, review_approvals_place};
use super::pull_reviews::{reviews_back, reviews_clear, reviews_key, reviews_load, reviews_poll, reviews_visible};
use super::pull_reviews_layout::layout_reviews;
use super::pull_sidebar::layout_sidebar;
use super::pull_tabs_window::{self as tabs, tab_name, window_for};
use windows::Win32::UI::Controls::DRAWITEMSTRUCT;
use windows::Win32::UI::Input::KeyboardAndMouse::VK_TAB;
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
    if s.tab == PR_TAB_RUN && s.owns_tab(cx) && s.web.is_some() {
        web_reload(s, cx);
        return;
    }
    refresh_data(s, cx);
}

fn refresh_data(s: &mut PullScreen, cx: &Cx) {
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
    if window_for(s, PR_TAB_CODE_REVIEWS).is_none() {
        s.reviews.decision_edit = None;
    }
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

pub(super) fn activate_tab(s: &mut PullScreen, cx: &Cx) {
    if s.tab == PR_TAB_RUN && s.owns_tab(cx) && s.run_busy {
        set_timer(cx, TIMER_RUN_LOG, 1500);
    }
    reviews_load(s, cx, false);
    reviews_poll(s, cx);
    if s.tab == PR_TAB_FILES && let Some(files) = &mut s.files {
        files.load(cx);
    }
    if s.tab == PR_TAB_CONVERSATION {
        conv_load(s, cx);
    }
    cx.relayout();
    cx.header_changed();
}

impl Screen for PullScreen {
    fn enter_view(&mut self, cx: &Cx) {
        self.view_tab = cx.screen().view();
        if let Some(tab) = self.view_tab {
            self.saved_tab = std::mem::replace(&mut self.tab, tab);
        }
    }

    fn leave_view(&mut self, cx: &Cx) {
        if cx.screen().view().is_some() {
            self.tab = self.saved_tab;
        }
        self.view_tab = None;
    }

    fn destroy_view(&mut self, cx: &Cx) {
        tabs::release_view(self, cx);
    }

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
        s.retry.stop();
        run_address_free(&mut s.address);
        s.web = None;
        s.req_access = None;
        conv_cancel(s);
    }

    fn layout(&mut self, cx: &Cx, doc: &mut Doc) {
        let s = self;
        let t = theme();
        if let Some(hwnd) = cx.hwnd() {
            s.tab_buttons.entry(hwnd.0 as usize).or_default().clear_layout();
        }
        if s.tab == PR_TAB_CODE_REVIEWS && s.owns_tab(cx) {
            s.reviews.reason_laid = false;
            review_approvals_layout_begin(s);
        }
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
        let detached = cx.screen().view().is_some();
        if detached {
            let title = s.pr.get("title").str().or_else(|| s.summary.as_ref().map(|row| row.title.as_str()));
            if let Some(title) = title {
                doc.text(head.ix, head.iw, title, FontId::Title, t.ink, DT_WORDBREAK);
            }
        } else {
            layout_header(s, cx, doc, head);
        }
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
        if !s.owns_tab(cx) {
            doc.text(head.ix, head.iw, &format!("{} is open in its own window.", tab_name(s.tab)), FontId::Callout, t.secondary, DT_WORDBREAK);
            return;
        }
        if s.tab == PR_TAB_RUN {
            layout_run(s, cx, doc, w);
            return;
        } else if detached || files || s.tab == PR_TAB_CODE_REVIEWS {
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

    fn header(&mut self, cx: &Cx, info: &mut HeaderInfo) {
        info.subtitle = format!("{} #{}", self.project.repo, self.number);
        info.title = if let Some(tab) = cx.screen().view() {
            format!("{} · {}", tab_name(tab), info.subtitle)
        } else {
            "Pull request".to_string()
        };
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
            if window_for(s, PR_TAB_RUN).is_some_and(|pane| Some(pane) != cx.pane()) {
                kill_timer(cx, TIMER_RUN_LOG);
                return;
            }
            run_log_tick(s, cx);
            return;
        }
        if id == s.retry.timer {
            if s.retry.tick(s.web.as_ref()) {
                relayout_run(s, cx);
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
        if let Some(pane) = cx.pane()
            && let Some(buttons) = s.tab_buttons.get_mut(&(pane.hwnd().0 as usize))
        {
            buttons.place(&pane, content, scroll_y);
        }
        let owns_tab = s.owns_tab(cx);
        tabs::hide_inactive_content(s, cx, owns_tab.then_some(s.tab));
        if !owns_tab {
            return;
        }
        let shown = cx.pane().filter(|pane| pane.top().is_some()).map_or(s.shown, |pane| pane.is_shown());
        if s.tab == PR_TAB_CODE_REVIEWS {
            s.shown = shown;
            review_editor_place(s, cx, content, scroll_y);
            review_approvals_place(s, cx, Some(content), scroll_y, shown && !s.reviews.open);
        }
        if s.tab != PR_TAB_RUN {
            return;
        }
        s.address.set_move_button(cx.hwnd().and_then(|hwnd| s.tab_buttons.get(&(hwnd.0 as usize)))
            .and_then(|buttons| buttons.run_move_button(cx.screen().view().is_some())));
        s.retry.show(s.web.as_ref(), cx.hwnd().filter(|_| shown));
        let mut on = shown && s.run_url.is_some() && !s.run_busy;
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
            s.web_parent = pane.hwnd();
        }
        run_address_place(&mut s.address, cx, s.web.as_ref(), s.run_url.as_deref(), Some(content), scroll_y, on);
        let Some(web) = &s.web else { return };
        if on && let Some(pane) = cx.pane() {
            web.set_parent(pane.hwnd());
            s.web_parent = pane.hwnd();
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
        if shown {
            profiles_load(self, cx);
            if self.tab == PR_TAB_RUN && self.owns_tab(cx) && std::mem::take(&mut self.open_run_on_show) {
                run_open(self, cx);
            }
            if self.run_busy && (cx.screen().view() == Some(PR_TAB_RUN) || window_for(self, PR_TAB_RUN).is_none()) {
                set_timer(cx, TIMER_RUN_LOG, 1500);
            }
            if self.owns_tab(cx) {
                activate_tab(self, cx);
                tabs::restore_scroll(self, cx);
            }
        } else {
            if cx.pane().is_some_and(|pane| pane.top().as_ref() == Some(cx.screen())) {
                tabs::save_scroll(self, cx);
            }
            tabs::hide_content(self, cx);
            if let Some(buttons) = cx.hwnd().and_then(|hwnd| self.tab_buttons.get(&(hwnd.0 as usize))) {
                buttons.hide();
            }
            kill_timer(cx, TIMER_RUN_LOG);
            kill_timer(cx, TIMER_FILES_PAGE);
        }
    }

    fn command(&mut self, cx: &Cx, id: i32, code: i32, control: HWND) {
        if !tabs::command(self, cx, id, code, control) {
            review_editor_command(self, cx, control, code);
        }
    }

    fn draw_control(&mut self, cx: &Cx, item: &DRAWITEMSTRUCT) -> bool {
        cx.hwnd().and_then(|hwnd| self.tab_buttons.get(&(hwnd.0 as usize))).is_some_and(|buttons| buttons.draw(item))
    }

    fn key(&mut self, cx: &Cx, vk: u32, ctrl: bool, shift: bool) -> bool {
        if !ctrl && vk == VK_TAB.0 as u32
            && cx.hwnd().and_then(|hwnd| self.tab_buttons.get(&(hwnd.0 as usize))).is_some_and(|buttons| buttons.focus(shift))
        {
            return true;
        }
        self.owns_tab(cx) && reviews_key(self, cx, vk, ctrl, shift)
    }

    fn back(&mut self, cx: &Cx) -> bool {
        self.owns_tab(cx) && reviews_back(self, cx)
    }

    fn refresh(&mut self, cx: &Cx) {
        pull_refresh(self, cx);
    }

    fn connection_changed(&mut self, cx: &Cx, offline: bool) {
        if !offline
            && cx.pane() == self.poller.pane.as_ref().and_then(crate::pane::WeakPane::upgrade)
        {
            if tabs::tab_visible(self, PR_TAB_RUN) {
                web_reload(self, cx);
            }
            refresh_data(self, cx);
        }
    }

    fn activated(&mut self, cx: &Cx, active: bool) {
        if active {
            self.update_polling(cx, false);
            if let Some(pane) = cx.pane()
                && self.poller.pane.as_ref().and_then(crate::pane::WeakPane::upgrade).as_ref() == Some(&pane)
            {
                self.poller.start(&pane, TIMER_POLL, 30000);
            }
        }
    }

    fn window_visible(&mut self, cx: &Cx, shown: bool) {
        if !shown {
            tabs::hide_content(self, cx);
        }
        if shown {
            cx.relayout();
        }
        let visible = self.update_polling(cx, !shown);
        reviews_visible(self, cx, shown || visible);
    }

}

impl PullScreen {
    pub(super) fn owns_tab(&self, cx: &Cx) -> bool {
        cx.screen().view().is_some() || window_for(self, self.tab).is_none()
    }

    fn update_polling(&mut self, cx: &Cx, leaving: bool) -> bool {
        let pane = cx.screen().presentations().into_iter().filter(|screen| !leaving || screen != cx.screen()).find_map(|screen| {
            screen.pane().filter(|pane| pane.is_shown() && pane.top().as_ref() == Some(&screen))
        });
        if let Some(pane) = pane {
            let current = self.poller.pane.as_ref().and_then(crate::pane::WeakPane::upgrade);
            if !self.poller.running || current.as_ref() != Some(&pane) {
                self.poller.start(&pane, TIMER_POLL, 30000);
            }
            true
        } else {
            self.poller.stop();
            false
        }
    }
}

/// C `pull_detail_screen_new`, id "pull:<repo>#<number>": a pull request, with its place in a stack and the board's row
/// when the board knows them.
pub fn pull_detail_new(project: &Project, number: i32, stack: Option<&StackPosition>, summary: Option<&PullSummary>) -> ScreenRef {
    let id = format!("pull:{}#{}", project.repo, number);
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
    let screen = ScreenRef::new(Some(&id), s);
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
    screen.with_as::<PullScreen, _>(|s, _| {
        s.tab = PR_TAB_RUN;
        s.open_run_on_show = true;
    });
    app::push_from(cx.screen(), screen);
}

/// Resolve a PR link after navigation has chosen its destination window. A full view opened in
/// another top-level window keeps its own state. Explicit links to a detached tab raise that tab.
pub(crate) fn prepare_navigation(screen: ScreenRef, source_window: Option<&crate::pane::Pane>) -> Option<ScreenRef> {
    let Some(id) = screen.id().filter(|id| id.starts_with("pull:")) else { return Some(screen) };
    let Some(tab) = screen.with_as::<PullScreen, _>(|s, _| s.tab) else { return Some(screen) };
    if matches!(tab, PR_TAB_CODE_REVIEWS | PR_TAB_RUN)
        && let Some(window) = tabs::detached_tab(id, tab)
    {
        screen.destroy();
        store::defer(move || {
            let Some(view) = window.root() else { return };
            if window.pop_to_screen(&view) {
                view.with_as::<PullScreen, _>(|s, cx| {
                    if tab == PR_TAB_CODE_REVIEWS {
                        super::pull_reviews::review_close(s, cx);
                    } else if !s.run_busy && !s.run_pending && s.run_url.is_none() {
                        run_open(s, cx);
                    }
                });
            }
            tabs::reveal(&window);
        });
        return None;
    }
    let Some(existing) = tabs::detached_pull(id, source_window) else { return Some(screen) };
    let Some(kept) = tabs::full_view(&existing) else {
        if source_window.is_some() {
            return Some(screen);
        }
        let result = existing.share(id, None);
        screen.destroy();
        result.call(move |s, cx| select_link_tab(s, cx, tab));
        return Some(result);
    };
    let Some(pane) = kept.pane().filter(|pane| pane.contains_screen(&kept)) else { return Some(screen) };
    screen.destroy();
    // Navigation can originate inside the covering page's callback. Let it finish before checking
    // its leave guard or changing the pane that supplied the link.
    store::defer(move || {
        if !pane.pop_to_screen(&kept) {
            return;
        }
        if tab != PR_TAB_BODY {
            kept.call(move |s, cx| select_link_tab(s, cx, tab));
        }
        if crate::detached::pane(&pane) {
            tabs::reveal(&pane);
        } else {
            app::reveal_detail();
        }
    });
    None
}

fn select_link_tab(screen: &mut dyn Screen, cx: &Cx, tab: i32) {
    let Some(s) = screen.as_any_mut().downcast_mut::<PullScreen>() else { return };
    tabs::save_scroll(s, cx);
    tabs::hide_content(s, cx);
    s.tab = tab;
    if tab == PR_TAB_CODE_REVIEWS {
        super::pull_reviews::review_close(s, cx);
    }
    if tab == PR_TAB_RUN {
        if cx.pane().is_some() {
            run_open(s, cx);
        } else {
            s.open_run_on_show = true;
        }
    }
    activate_tab(s, cx);
    tabs::restore_scroll(s, cx);
}
