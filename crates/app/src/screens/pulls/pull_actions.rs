//! Port of app/screen_pulls_pull_actions.c: what the pull request screen's items and buttons do.

use super::actions::{action_prompt, assignees_edit, details_edit, labels_edit};
use super::internal::*;
use super::issue::issue_detail_new;
use super::pull::{activate_tab, pull_detail_new, pull_refresh};
use super::pull_tabs_window as tabs;
use super::pull_header::{pull_body, run_target};
use super::pull_loading::{board_row, send};
use super::pull_preview::{delete_run_done, run_open, run_pick_profile, run_start};
use super::pull_review_writes::{
    review_approvals_action, review_edit, review_edit_cancel, review_edit_save, review_set_handled, reviews_writing,
};
use super::pull_reviews::{review_close, review_open};
use super::pull_writes::{merge, pull_edit, start_action, update_branch};
use crate::app;
use crate::screens::Cx;
use crate::store::{self, Request};
use crate::theme::open_web_url;
use briareus_core::board::{BoardLink, IssueSummary, board_link_is_foreign, board_link_parse, safe_web_url};
use briareus_core::code_reviews::{code_review_find, code_review_finding};
use briareus_core::json::Json;
use windows::Win32::Foundation::POINT;
use windows::Win32::UI::WindowsAndMessaging::IsWindow;

/// Deletes conversation `id`, the Sessions tab's or the Run tab's.
fn delete_run(s: &mut PullScreen, cx: &Cx, id: String) {
    let mut args = Json::object();
    args.set_str("sessionId", Some(&id));
    s.deleting_run = Some(id);
    s.run_error = None;
    s.req_delete_run = Some(send(
        "delete",
        args,
        0,
        TAG_DELETE_RUN,
        cx.deliver(|s: &mut PullScreen, cx, req: Request| {
            s.req_delete_run = None;
            delete_run_done(s, cx, req);
        }),
    ));
    cx.relayout();
}

/// An issue of this repository opens here, which reads the rest itself; any other on GitHub.
fn open_issue(s: &mut PullScreen, cx: &Cx, index: usize) {
    let link: Option<BoardLink> = match board_row(s) {
        Some(row) if index < row.issues.len() => Some(row.issues[index].clone()),
        _ => board_link_parse(s.pr.get("issues").at(index)),
    };
    let Some(link) = link else { return };
    if !board_link_is_foreign(&link, &s.project.repo) && store::supports("issue") {
        let bare = IssueSummary { number: link.number, title: link.title.clone(), url: link.url.clone(), ..Default::default() };
        app::push_from(cx.screen(), issue_detail_new(&s.project, &bare));
    } else if let Some(url) = link.url.as_deref().filter(|u| safe_web_url(u)) {
        open_web_url(url);
    }
}

fn start_errand(s: &mut PullScreen, cx: &Cx, index: usize) {
    if index >= s.actions.len() || s.busy || s.uncertain || s.dialog_open {
        return;
    }
    // The list may be rebuilt while the prompt is up, so the errand is copied first.
    let a = s.actions[index].clone();
    let source_pane = cx.pane();
    s.dialog_open = true;
    let answer = action_prompt(cx, &s.project.repo, &a, s.number);
    // SAFETY: IsWindow only tests the handle.
    let live = source_pane.as_ref().is_some_and(|p| unsafe { IsWindow(Some(p.hwnd())) }.as_bool() && p.contains_screen(cx.screen()));
    let current = live && source_pane.as_ref().and_then(|p| p.top()).as_ref() == Some(cx.screen());
    if live {
        s.dialog_open = false;
    }
    if let Some((input, runtime)) = answer
        && current
    {
        // The prompt answers a confirmed server default as no choice; the C passed its zeroed choice either way.
        let runtime = runtime.unwrap_or_default();
        start_action(s, cx, &a, input.as_deref(), Some(&runtime));
    }
}

fn delete_served(s: &mut PullScreen, cx: &Cx) {
    let Some(id) = run_target(s).map(str::to_string) else { return };
    if s.deleting_run.is_some() || !store::supports("delete") {
        return;
    }
    s.dialog_open = true;
    let ok = app::confirm(
        "Delete this run?",
        "Its workspace stops serving the pull request, and its conversation and transcript are deleted permanently.",
        Some("Delete"),
        true,
    );
    s.dialog_open = false;
    // The run may have changed while the dialog was open: delete the one asked about only if it is still shown.
    if ok && s.deleting_run.is_none() && run_target(s) == Some(id.as_str()) {
        delete_run(s, cx, id);
    }
}

fn delete_listed_run(s: &mut PullScreen, cx: &Cx, index: usize) {
    if index >= s.runs.len() || s.deleting_run.is_some() || !store::supports("delete") {
        return;
    }
    let id = s.runs[index].id().to_string();
    let message = format!("\u{201C}{}\u{201D}", s.runs[index].display_title());
    s.dialog_open = true;
    let ok = app::confirm("Permanently delete this conversation and its transcript?", &message, Some("Delete"), true);
    s.dialog_open = false;
    // The list may have been read again while the dialog was open: delete by id, not by row.
    if ok && s.deleting_run.is_none() {
        delete_run(s, cx, id);
    }
}

fn edit_details(s: &mut PullScreen, cx: &Cx) {
    let mut title = s.pr.get("title").dup_str();
    if title.is_none() {
        title = board_row(s).map(|r| r.title.clone());
    }
    if s.editing {
        return;
    }
    let Some(body) = pull_body(s).map(str::to_string) else { return };
    s.dialog_open = true;
    let fields = details_edit("pull request", s.number, title.as_deref().unwrap_or(""), &body);
    s.dialog_open = false;
    pull_edit(s, cx, fields);
}

fn edit_list(s: &mut PullScreen, cx: &Cx, action: i32, pt: POINT) {
    let Some(row) = board_row(s).cloned() else { return };
    if s.editing {
        return;
    }
    s.dialog_open = true;
    let list = if action == ACT_EDIT_LABELS {
        labels_edit(&row.labels, s.number)
    } else {
        assignees_edit(cx.hwnd().unwrap_or_default(), pt, &row.assignees, s.number)
    };
    s.dialog_open = false;
    if let Some(list) = list {
        let mut fields = Json::object();
        fields.set(if action == ACT_EDIT_LABELS { "labels" } else { "assignees" }, list);
        pull_edit(s, cx, Some(fields));
    }
    cx.relayout();
}

fn select_tab(s: &mut PullScreen, cx: &Cx, arg: isize) {
    if cx.screen().view().is_some() {
        return;
    }
    const TABS: [i32; 6] = [PR_TAB_BODY, PR_TAB_CONVERSATION, PR_TAB_SESSIONS, PR_TAB_FILES, PR_TAB_RUN, PR_TAB_CODE_REVIEWS];
    let tab = TABS.into_iter().find(|&tab| tab as isize == arg).unwrap_or(PR_TAB_BODY);
    if let Some(window) = tabs::window_for(s, tab) {
        store::defer(move || tabs::reveal(&window));
        return;
    }
    // A review's findings keep their place across tabs; its selected tab leads back to the table.
    if tab == PR_TAB_CODE_REVIEWS && s.tab == tab {
        review_close(s, cx);
        return;
    }
    tabs::save_scroll(s, cx);
    tabs::hide_content(s, cx);
    if tab == PR_TAB_RUN {
        run_open(s, cx);
    } else {
        s.tab = tab;
        if tab == PR_TAB_CODE_REVIEWS {
            s.reviews.reset_inspector = true;
            s.reviews.reveal_row = true;
        }
        activate_tab(s, cx);
    }
    tabs::restore_scroll(s, cx);
}

/// The screen's action (C `screen_pulls_pull_action`).
pub(crate) fn pull_action(s: &mut PullScreen, cx: &Cx, action: i32, arg: isize, pt: POINT) {
    if review_approvals_action(s, cx, action, arg) {
        return;
    }
    match action {
        ACT_MORE_COMMITS => super::pull_details::commits_more(s, cx),
        ACT_REVIEW_DECISION_EDIT..=ACT_REVIEW_DECISION_CANCEL => {
            super::pull_review_decisions::review_decision_action(s, cx, action, arg);
        }
        ACT_OPEN_URL => {
            if let Some(url) = s.pr.get("url").str() {
                if arg == 1 { open_web_url(&format!("{url}/files")) } else { open_web_url(url) }
            }
        }
        ACT_STACK_ITEM => app::push_from(cx.screen(), pull_detail_new(&s.project, arg as i32, s.stack.as_ref(), None)),
        ACT_STACK_TOGGLE => {
            s.stack_open = !s.stack_open;
            cx.relayout();
        }
        ACT_PR_TAB => select_tab(s, cx, arg),
        ACT_REVIEW_SUMMARY => {
            let r = &mut s.reviews;
            r.summary_id = if r.summary_id == r.review_id { 0 } else { r.review_id };
            cx.relayout();
        }
        ACT_REVIEW_ROW => review_open(s, cx, arg as i64),
        ACT_REVIEW_BACK => review_close(s, cx),
        ACT_REVIEW_HANDLING => review_set_handled(s, cx, arg as i64),
        ACT_REVIEW_EDIT => review_edit(s, cx, arg as i64),
        ACT_REVIEW_SAVE => review_edit_save(s, cx),
        ACT_REVIEW_CANCEL => review_edit_cancel(s, cx),
        ACT_REVIEW_SECURITY => {
            // 0: the pull request's block; a review's id: that review's own pass.
            let r = &mut s.reviews;
            if arg == 0 {
                r.security_open = !r.security_open;
            } else {
                r.security_id = if r.security_id == arg as i64 { 0 } else { arg as i64 };
            }
            cx.relayout();
        }
        ACT_REVIEW_VERDICT | ACT_REVIEW_EVIDENCE => {
            let writing = reviews_writing(&s.reviews);
            let Some(edit) = s.reviews.editing.as_mut() else { return };
            if writing {
                return;
            }
            if action == ACT_REVIEW_VERDICT {
                edit.choose_verdict(arg as usize);
            } else {
                edit.choose_verification(arg as usize);
            }
            cx.relayout();
        }
        ACT_REVIEW_FINDING => {
            let r = &mut s.reviews;
            let found = r
                .items
                .as_ref()
                .and_then(|items| code_review_find(items, r.review_id))
                .and_then(|review| code_review_finding(review, arg as i64))
                .is_some();
            if found {
                r.finding_id = arg as i64;
                r.reset_inspector = true;
            }
            cx.relayout();
        }
        ACT_WEB_RELOAD => {
            if let Some(web) = &mut s.web {
                web.reload();
            }
        }
        ACT_WEB_BACK => {
            if let Some(web) = &mut s.web {
                web.back();
            }
        }
        ACT_WEB_FORWARD => {
            if let Some(web) = &mut s.web {
                web.forward();
            }
        }
        ACT_RUN_PROFILE => run_pick_profile(s, cx, pt),
        ACT_RUN_RETRY => run_start(s, cx),
        ACT_RUN_PREVIEW => s.preview_record.open(),
        ACT_WEB_BROWSER => {
            let url = s.web.as_ref().and_then(|w| w.url()).or(s.run_url.as_deref());
            if let Some(url) = url {
                open_web_url(url);
            }
        }
        ACT_CONV_VIDEO if s.tab == PR_TAB_CONVERSATION && crate::screens::video::qa_offered() => {
            if let (Some(file), Some(pane)) = (s.qa_videos.get(arg as usize), cx.pane()) {
                pane.push(crate::screens::video::new_recording(file));
            }
        }
        ACT_CONV_URL => {
            let feed = (arg >> 24) as usize;
            if feed < CONV_FEEDS
                && let Some(items) = &s.conv[feed].items
                && let Some(url) = items.at((arg & 0xFF_FFFF) as usize).get("url").str()
            {
                open_web_url(url);
            }
        }
        ACT_ISSUE_URL => open_issue(s, cx, arg as usize),
        ACT_PR_PROJECT => {
            let entry = s.issue_projects.as_ref().map(|p| p.at((arg >> 16) as usize));
            if let Some(url) = entry.and_then(|e| e.get("projects").at((arg & 0xFFFF) as usize).get("url").str()) {
                open_web_url(url);
            }
        }
        ACT_MERGE => merge(s, cx, "squash"),
        ACT_UPDATE_BRANCH => update_branch(s, cx),
        ACT_EDIT => edit_details(s, cx),
        ACT_EDIT_ASSIGNEES | ACT_EDIT_LABELS => edit_list(s, cx, action, pt),
        ACT_RELOAD => pull_refresh(s, cx),
        ACT_START_ACTION => start_errand(s, cx, arg as usize),
        ACT_DELETE_SERVED => delete_served(s, cx),
        ACT_OPEN_RUN => {
            if let Some(run) = s.runs.get(arg as usize) {
                app::push_from(cx.screen(), crate::screens::conversation::new(run));
            }
        }
        ACT_DELETE_RUN => delete_listed_run(s, cx, arg as usize),
        _ => {
            if let Some(files) = &mut s.files {
                files.action(cx, action, arg);
            }
        }
    }
}
