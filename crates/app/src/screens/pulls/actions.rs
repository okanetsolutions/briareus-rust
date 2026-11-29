//! Port of app/screen_pulls_actions.c: the errands' icons, prompts and buttons, the code review round question, the
//! GitHub login, and the assignee, label and details editors the board, the pull request and the issue share.

use super::internal::*;
use crate::app;
use crate::dialog_action_runtime::dialog_action_runtime;
use crate::dialogs::{dialog_action_input, dialog_edit_item, dialog_text};
use crate::screens::Cx;
use crate::store::{self, Request, RequestHandle, RequestOptions};
use briareus_core::board::{
    BoardAction, PullLabel, PullSummary, board_action_operation, board_actions_offered, board_assignees_toggle,
    board_label_names_join, board_names_join, board_names_parse, board_review_round_continued, board_review_round_question,
};
use briareus_core::credentials::{settings_read_github_login, settings_write_github_login};
use briareus_core::json::Json;
use briareus_core::models::RuntimeChoice;
use std::cell::RefCell;
use std::sync::Arc;
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, MF_SEPARATOR, MF_STRING, TPM_LEFTALIGN, TPM_RETURNCMD, TPM_TOPALIGN,
    TrackPopupMenu,
};
use windows::core::PCWSTR;

// The project board: open pull requests and issues, one pull request in full, and one issue.

// MARK: - Errands, shared by the board and one pull request

/// The glyph before an errand's label (C `screen_pulls_action_icon`).
pub(crate) fn action_icon(id: &str) -> &'static str {
    const ICONS: [(&str, &str); 10] = [
        ("run", "\u{25B6}"),
        ("review", "\u{2315}"),
        ("solve-conflicts", "\u{1F500}"),
        ("fix-checks", "\u{1F9EA}"),
        ("implement-feedback", "\u{1F4AC}"),
        ("custom-feedback", "\u{270D}"),
        ("test-sheet", "\u{1F4CB}"),
        ("test-run", "\u{1F3AC}"),
        ("pr-body-summary", "\u{270E}"),
        ("delete-self-comments", "\u{1F9F9}"),
    ];
    ICONS.iter().find(|(k, _)| *k == id).map_or("", |(_, icon)| icon)
}

/// Asks what an errand needs before it starts: its input and, where it offers one, the runtime. `None` when cancelled
/// (C `screen_pulls_action_prompt`, which returned false). The caller re-checks it is still on top afterwards.
pub(crate) fn action_prompt(cx: &Cx, repo: &str, a: &BoardAction, number: i32) -> Option<(Option<String>, Option<RuntimeChoice>)> {
    if !store::can_manage() {
        return None;
    }
    let input = if a.has_input { Some(dialog_action_input(app::dialog_owner(), cx.screen(), repo, a, number)?) } else { None };
    if a.binary.as_deref().is_some_and(|b| !b.is_empty()) {
        let runtime = dialog_action_runtime(app::dialog_owner(), cx.screen(), repo, a)?;
        return Some((input, Some(runtime)));
    }
    Some((input, None))
}

/// The errands offered under a pull request: what the server offers for it, less what the token or server lacks
/// (C `screen_pulls_row_actions`).
pub(crate) fn row_actions(catalog: &Json, pull: Option<&PullSummary>, failed_checks: i32) -> Vec<BoardAction> {
    if !store::can_manage() {
        return Vec::new();
    }
    board_actions_offered(catalog, pull, failed_checks)
        .into_iter()
        .filter(|a| !(!a.advertised && a.id != "run" && store::supports("actions")))
        .filter(|a| store::supports(board_action_operation(a)))
        .collect()
}

/// From a start's failed completion: a code review refused at the project's round limit asks whether to run one more
/// round and, on a yes while the screen is still on top of its pane on the same connection, sends `req` once more with
/// `continueReview`, completing through `done` (with `tag`). The handle, for the caller's slot, when sent
/// (C `screen_pulls_another_round`).
pub(crate) fn another_round(cx: &Cx, dialog_open: &mut bool, req: &Request, tag: i32, done: impl FnOnce(Request) + 'static) -> Option<RequestHandle> {
    if req.ok || !req.error.as_ref().is_some_and(|e| e.is_review_round_limit()) {
        return None;
    }
    let again = board_review_round_continued(&req.operation, &req.args)?;
    let said = req.error.as_ref().and_then(|e| e.message.clone()).unwrap_or_default();
    let question = board_review_round_question(&said);
    let (device, client) = store::with_store(|s| (s.device.id.clone(), s.client.clone()));
    let pane = cx.pane();
    *dialog_open = true;
    let yes = app::confirm("Review round limit reached", &question, Some("Run one more round"), false);
    let live = pane.as_ref().is_some_and(|p| p.contains_screen(cx.screen()));
    if live {
        *dialog_open = false;
    }
    // The answer is about this pull request on the connection that refused it; never sent on anything else.
    let current = live
        && pane.as_ref().and_then(|p| p.top()).as_ref() == Some(cx.screen())
        && store::with_store(|s| {
            let same = match (&client, &s.client) {
                (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                (None, None) => true,
                _ => false,
            };
            same && s.device.id == device
        });
    if !yes || !current || !store::can_manage() {
        return None;
    }
    Some(store::call_with(&req.operation, again, req.timeout_ms, RequestOptions { tag, ..Default::default() }, done))
}

// MARK: - Edits, shared by one pull request and one issue

thread_local! {
    // The user's own GitHub login, which "Assign me" adds: asked the first time and kept in the registry, since the
    // API does not say whose the token is. `None` until read.
    static MY_LOGIN: RefCell<Option<Option<String>>> = const { RefCell::new(None) };
}

/// The GitHub login the review list is for (C `screen_pulls_github_login`).
pub(crate) fn github_login() -> Option<String> {
    MY_LOGIN.with(|m| m.borrow_mut().get_or_insert_with(settings_read_github_login).clone())
}

/// Asks for the login, the saved one filled in; true when it changed, false when cancelled or left blank
/// (C `screen_pulls_github_login_ask`).
pub(crate) fn github_login_ask() -> bool {
    let current = github_login().unwrap_or_default();
    let Some(typed) =
        dialog_text(app::dialog_owner(), "Your GitHub login", "The GitHub user \u{201C}Assign me\u{201D} adds", "Save", Some(&current))
    else {
        return false;
    };
    let names = board_names_parse(&typed, true);
    let Some(login) = names.at(0).str() else { return false };
    MY_LOGIN.with(|m| *m.borrow_mut() = Some(Some(login.to_string())));
    settings_write_github_login(login);
    true
}

/// "Assign me" or "Unassign me" as the item's assignees stand.
fn assign_me_label(assignees: &[String]) -> &'static str {
    match github_login() {
        Some(me) if assignees.iter().any(|a| a.eq_ignore_ascii_case(&me)) => "Unassign me",
        _ => "Assign me",
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// The ▾ beside the assignees: assign or unassign the user, edit the list, or change which login "me" is.
fn assignees_menu(hwnd: HWND, pt: POINT, assignees: &[String]) -> i32 {
    let me = wide(assign_me_label(assignees));
    let edit = wide("Edit assignees\u{2026}");
    let change = wide(&match github_login() {
        Some(login) => format!("Change my GitHub login ({login})\u{2026}"),
        None => "Set my GitHub login\u{2026}".to_string(),
    });
    // SAFETY: a popup menu made, tracked and destroyed here; the strings outlive the calls that read them.
    unsafe {
        let Ok(menu) = CreatePopupMenu() else { return 0 };
        let _ = AppendMenuW(menu, MF_STRING, EDIT_ASSIGN_ME as usize, PCWSTR(me.as_ptr()));
        let _ = AppendMenuW(menu, MF_STRING, EDIT_ASSIGNEES as usize, PCWSTR(edit.as_ptr()));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(menu, MF_STRING, EDIT_LOGIN as usize, PCWSTR(change.as_ptr()));
        let chosen = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_LEFTALIGN | TPM_TOPALIGN, pt.x, pt.y, None, hwnd, None);
        let _ = DestroyMenu(menu);
        chosen.0
    }
}

/// What a pick from that menu sends as `assignees`, or `None` for nothing to send. The list replaces GitHub's whole.
fn assignees_chosen(chosen: i32, assignees: &[String], number: i32) -> Option<Json> {
    if chosen == EDIT_LOGIN {
        github_login_ask();
        return None;
    }
    if chosen == EDIT_ASSIGN_ME {
        if github_login().is_none() && !github_login_ask() {
            return None;
        }
        return Some(board_assignees_toggle(assignees, &github_login().unwrap_or_default()).0);
    }
    if chosen != EDIT_ASSIGNEES {
        return None;
    }
    let current = board_names_join(assignees);
    let caption = format!("Assignees of #{number}");
    let typed = dialog_text(app::dialog_owner(), &caption, "GitHub logins, comma separated (ten at most)", "Save", Some(&current))?;
    Some(board_names_parse(&typed, true))
}

/// The assignees menu at `pt`, then what its pick sends: the fields to save, or `None`. The assignees are copied
/// first: the screen may read them again while it is up (C `screen_pulls_assignees_edit`).
pub(crate) fn assignees_edit(hwnd: HWND, pt: POINT, assignees: &[String], number: i32) -> Option<Json> {
    let mine = assignees.to_vec();
    assignees_chosen(assignees_menu(hwnd, pt, &mine), &mine, number)
}

/// The labels typed over the current ones (read before the dialog opens), or `None` when cancelled
/// (C `screen_pulls_labels_edit`).
pub(crate) fn labels_edit(labels: &[PullLabel], number: i32) -> Option<Json> {
    let current = board_label_names_join(labels);
    let caption = format!("Labels of #{number}");
    let typed = dialog_text(app::dialog_owner(), &caption, "Label names, comma separated", "Save", Some(&current))?;
    Some(board_names_parse(&typed, false))
}

/// The title and description editor for `what` ("issue", "pull request"): only the fields that changed, or `None`
/// when cancelled or unchanged (C `screen_pulls_details_edit`).
pub(crate) fn details_edit(what: &str, number: i32, title: &str, body: &str) -> Option<Json> {
    let caption = format!("Edit {what} #{number}");
    let (t, b) = dialog_edit_item(app::dialog_owner(), &caption, title, body)?;
    let was = body.replace("\r\n", "\n");
    let mut fields = Json::object();
    if t != title {
        fields.set_str("title", Some(&t));
    }
    if b != was {
        fields.set_str("body", Some(&b));
    }
    (fields.count() > 0).then_some(fields)
}
