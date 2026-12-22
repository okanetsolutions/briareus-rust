//! Port of app/screen_pulls_list_header.c: the board's filters (kept on disk per repository), its header with the
//! pickers and ⟳, and a picker's menu.

use super::actions::{github_login, github_login_ask};
use super::internal::*;
use super::list_issues::listed_issues;
use super::list_view::{review_rows, reviewer};
use crate::common::{now_seconds, pulls_retry_deadline};
use crate::project::ProjectTab;
use crate::screens::{Cx, HeaderButton, HeaderInfo};
use crate::store;
use crate::theme::{format_event_time, format_relative};
use briareus_core::board::{
    BoardFilter, BoardRow, FILTER_KINDS, FilterKind, IssueSummary, PROJECT_NO_ASSIGNEE, board_filter_get, board_filter_options,
    board_filter_passes, board_filter_set, filter_kind_name, issue_board_row, pull_board_row, pull_search_matches,
    stack_position_parse,
};
use briareus_core::json::Json;
use windows::Win32::Foundation::POINT;
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, MF_CHECKED, MF_STRING, TPM_RETURNCMD, TPM_RIGHTALIGN, TPM_TOPALIGN, TrackPopupMenu,
};
use windows::core::PCWSTR;

/// The current tab's filter: the pull requests' on Pull requests, the issues' on any other (C
/// `screen_pulls_current_filter`).
pub(crate) fn current_filter(s: &mut PullsScreen) -> &mut BoardFilter {
    if s.tab == TAB_PULLS { &mut s.pull_filter } else { &mut s.issue_filter }
}

/// [`current_filter`], to read.
pub(crate) fn current_filter_ref(s: &PullsScreen) -> &BoardFilter {
    if s.tab == TAB_PULLS { &s.pull_filter } else { &s.issue_filter }
}

/// Pull request `index` passes "Hide later stacked PRs": it is not in a stack, or is its first (C
/// `screen_pulls_stack_filter_passes`).
fn stack_filter_passes(s: &PullsScreen, index: usize) -> bool {
    if !s.hide_later_stacked {
        return true;
    }
    match stack_position_parse(s.pulls[index].raw.get("stack"), &Json::Null) {
        Some(stack) => stack.position <= 1,
        None => true,
    }
}

/// Pull request `index` passes what its tab holds back besides the pickers: "Hide later stacked PRs" and the search box.
pub(crate) fn pull_row_passes(s: &PullsScreen, index: usize) -> bool {
    stack_filter_passes(s, index) && pull_search_matches(&s.pulls[index], &s.search.query)
}

/// C `screen_pulls_row_filter_passes`.
pub(crate) fn row_filter_passes(s: &PullsScreen, row: &BoardRow<'_>, index: usize) -> bool {
    board_filter_passes(current_filter_ref(s), row, None) && (s.tab != TAB_PULLS || pull_row_passes(s, index))
}

/// The current tab's rows; on any tab but Pull requests, those of `listed` (the board's issues followed by those its
/// pages read, [`listed_issues`]) (C `screen_pulls_rows_of`).
pub(crate) fn rows_of<'a>(s: &'a PullsScreen, listed: &'a [IssueSummary]) -> Vec<BoardRow<'a>> {
    if s.tab == TAB_PULLS { s.pulls.iter().map(pull_board_row).collect() } else { listed.iter().map(issue_board_row).collect() }
}

// The pickers are kept on disk per repository, so coming back to the board shows what was picked last.
fn filter_json(f: &BoardFilter) -> Json {
    let mut j = Json::object();
    for kind in FILTER_KINDS {
        let v = board_filter_get(f, kind);
        if !v.is_empty() {
            j.set_str(filter_kind_name(kind), Some(v));
        }
    }
    j.set_bool("hideFailingChecks", f.hide_failing_checks);
    j
}

fn filter_read(f: &mut BoardFilter, j: &Json) {
    f.hide_failing_checks = j.get("hideFailingChecks").bool_is(true);
    for kind in FILTER_KINDS {
        if let Some(v) = j.get(filter_kind_name(kind)).str() {
            board_filter_set(f, kind, v);
        }
    }
}

fn filters_key(repo: &str) -> String {
    format!("pulls-filters:{repo}")
}

/// C `screen_pulls_filters_save`.
pub(crate) fn filters_save(s: &PullsScreen) {
    let mut saved = Json::object();
    let mut pulls = filter_json(&s.pull_filter);
    pulls.set_bool("hideLaterStacked", s.hide_later_stacked);
    saved.set("pulls", pulls);
    saved.set("issues", filter_json(&s.issue_filter));
    if let Some(cache) = store::with_store(|st| st.cache.clone()) {
        cache.store(&saved, &filters_key(&s.project.repo));
    }
}

/// A board never filtered opens on the project's author; one with saved picks opens on them. True when there were
/// saved picks (C `screen_pulls_filters_restore`).
pub(crate) fn filters_restore(s: &mut PullsScreen) -> bool {
    let Some(saved) = store::with_store(|st| st.cache.clone()).and_then(|c| c.value(&filters_key(&s.project.repo))) else {
        return false;
    };
    filter_read(&mut s.pull_filter, saved.get("pulls"));
    s.hide_later_stacked = saved.get("pulls").get("hideLaterStacked").bool_is(true);
    filter_read(&mut s.issue_filter, saved.get("issues"));
    true
}

/// The key `issue_status` and `status_read` keep an issue under (C `screen_pulls_number_key`).
pub(crate) fn number_key(number: i32) -> String {
    number.to_string()
}

fn button(glyph: char, action: i32, enabled: bool, tip: &str, label: String) -> HeaderButton {
    HeaderButton { glyph, action, enabled, tip: (!tip.is_empty()).then(|| tip.to_string()), label, ..Default::default() }
}

fn refresh_button(tip: &str) -> HeaderButton {
    button('\u{E72C}', ACT_REFRESH, true, tip, String::new())
}

/// The list's ⟳: off while it is read or held back by the repository's cooldown.
fn list_refresh_button(s: &PullsScreen) -> HeaderButton {
    let enabled = !store::is_pending(&s.req) && store::supports("pulls") && now_seconds() >= pulls_retry_deadline(&s.project.repo);
    button('\u{E72C}', ACT_REFRESH, enabled, "Refresh the list (the server may return cached data)", String::new())
}

/// C `screen_pulls_pulls_header`.
pub(crate) fn pulls_header(s: &mut PullsScreen, cx: &Cx, info: &mut HeaderInfo) {
    // The project's folder and its name at 20px, over the repository and what the board holds.
    info.title = s.project.title().to_string();
    info.large = true;
    info.icon = '\u{E8B7}';
    let mut sub = s.project.repo.clone();
    if s.loaded && s.tab == TAB_REVIEW {
        let n = review_rows(s).len();
        sub.push_str(&format!(" \u{B7} {n} waiting on {}", reviewer(s).as_deref().unwrap_or("you")));
    } else if s.loaded {
        let n = s.pulls.len();
        sub.push_str(&format!(" \u{B7} {n} open pull request{}", if n == 1 { "" } else { "s" }));
    }
    if !s.runs.is_empty() {
        let n = s.runs.len();
        sub.push_str(&format!(" \u{B7} {n} session{}", if n == 1 { "" } else { "s" }));
    }
    if s.synced_at != 0 {
        sub.push_str(&format!(" \u{B7} synced {}", format_relative(s.synced_at)));
    }
    let retry = pulls_retry_deadline(&s.project.repo);
    if retry > now_seconds() {
        sub.push_str(&format!(" \u{B7} retry after {}", format_event_time(retry)));
    }
    info.subtitle = sub;
    match s.tab {
        TAB_RUN => {
            if let Some(run) = s.run.as_mut() {
                ProjectTab::header(run, cx, info);
            }
            return;
        }
        TAB_BOARD => {
            if let Some(b) = s.board_tab.as_mut() {
                ProjectTab::header(b, cx, info);
            }
            info.buttons.push(refresh_button("Read the board from GitHub again"));
            return;
        }
        TAB_FILES => {
            if let Some(f) = s.files.as_mut() {
                ProjectTab::header(f, cx, info);
            }
            info.buttons.push(refresh_button("Read the tree and the open files again"));
            return;
        }
        TAB_MEMORIES => {
            info.subtitle = s.project.repo.clone();
            info.buttons.push(refresh_button("Read the project’s memories again"));
            return;
        }
        TAB_SSH => {
            if let Some(ssh) = s.ssh.as_mut() {
                ssh.header(cx, info);
            }
            info.buttons.push(refresh_button("Read the project's SSH servers again"));
            return;
        }
        TAB_DB => {
            info.buttons.push(refresh_button("Read the project's SSH servers again"));
            return;
        }
        TAB_DEPLOYMENTS | TAB_ENVOYER => {
            info.buttons.push(refresh_button("Refresh deployments"));
            return;
        }
        TAB_FORGE => {
            if let Some(forge) = s.forge.as_mut() {
                ProjectTab::header(forge, cx, info);
            }
            info.buttons.push(refresh_button("Read it from Forge again"));
            return;
        }
        TAB_REVIEW => {
            // Whose review the list waits on, set or changed here as from "Assign me".
            let label = match github_login() {
                Some(login) => format!("Reviewing as {login}"),
                None => "Set my GitHub login\u{2026}".to_string(),
            };
            info.buttons.push(button('\u{E77B}', ACT_REVIEW_LOGIN, true, "The GitHub login whose reviews the Review List shows", label));
            info.buttons.push(list_refresh_button(s));
            return;
        }
        TAB_SFTP => {
            if let Some(sftp) = s.sftp.as_mut() {
                sftp.header(cx, info);
            }
            info.buttons.push(refresh_button("Read the servers and the folder on show again"));
            return;
        }
        _ => {}
    }
    // The pickers, as the dashboard's selects, and ⟳.
    let f = current_filter_ref(s);
    let (author, picked_reviewer, assignee, label) = (
        board_filter_get(f, FilterKind::Author),
        board_filter_get(f, FilterKind::Reviewer),
        board_filter_get(f, FilterKind::Assignee),
        board_filter_get(f, FilterKind::Label),
    );
    let or = |v: &str, all: &str| format!("{} \u{25BE}", if v.is_empty() { all } else { v });
    info.buttons.push(button('\u{E77B}', ACT_FILTER_AUTHOR, s.loaded, "Filter by author", or(author, "All authors")));
    if s.tab == TAB_PULLS {
        info.buttons.push(button('\u{E73E}', ACT_FILTER_REVIEWER, s.loaded, "Filter by reviewer", or(picked_reviewer, "All reviewers")));
    }
    if s.tab == TAB_ISSUES {
        let shown = if assignee == PROJECT_NO_ASSIGNEE { "No assignee" } else { assignee };
        info.buttons.push(button('\0', ACT_FILTER_ASSIGNEE, s.loaded, "", or(shown, "All assignees")));
    }
    info.buttons.push(button('\u{E8EC}', ACT_FILTER_LABEL, s.loaded, "Filter by label", or(label, "All labels")));
    if s.tab == TAB_PULLS {
        let stack = if s.hide_later_stacked { "Show later stacked PRs" } else { "Hide later stacked PRs" };
        info.buttons.push(button(
            '\u{E71C}',
            ACT_FILTER_STACK,
            s.loaded,
            "Hide or show stacked pull requests after position 1; keep standalone pull requests visible",
            stack.to_string(),
        ));
        let (checks, tip) = if f.hide_failing_checks {
            ("Show failing checks", "Show pull requests with failing checks")
        } else {
            ("Hide failing checks", "Hide pull requests with failing checks; keep passing, pending and absent checks visible")
        };
        info.buttons.push(button('\u{EA39}', ACT_FILTER_CHECKS, s.loaded, tip, checks.to_string()));
    }
    info.buttons.push(list_refresh_button(s));
}

/// One picker's menu: `All <kind>s`, then each option with how many rows it would show (C `screen_pulls_filter_pick`).
pub(crate) fn filter_pick(s: &mut PullsScreen, cx: &Cx, kind: FilterKind, pt: POINT) {
    let listed = listed_issues(s);
    let mut rows = rows_of(s, &listed);
    if s.tab == TAB_PULLS {
        let mut i = 0;
        rows.retain(|_| {
            let keep = pull_row_passes(s, i);
            i += 1;
            keep
        });
    }
    let filter = current_filter_ref(s);
    let options = board_filter_options(filter, kind, &rows);
    let pick = board_filter_get(filter, kind).to_string();
    drop(rows);
    let all = wide(&format!("All {}s", filter_kind_name(kind)));
    let labels: Vec<Vec<u16>> = options.iter().map(|o| wide(&format!("{} ({})", o.text, o.count))).collect();
    let hwnd = cx.hwnd().unwrap_or_default();
    // SAFETY: a popup menu made, tracked and destroyed here; the strings outlive the calls that read them.
    let chosen = unsafe {
        match CreatePopupMenu() {
            Ok(menu) => {
                let _ = AppendMenuW(menu, MF_STRING | if pick.is_empty() { MF_CHECKED } else { MF_STRING }, 1, PCWSTR(all.as_ptr()));
                for (i, (o, label)) in options.iter().zip(&labels).enumerate() {
                    let checked = if pick == o.value { MF_CHECKED } else { MF_STRING };
                    let _ = AppendMenuW(menu, MF_STRING | checked, 2 + i, PCWSTR(label.as_ptr()));
                }
                let chosen = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTALIGN | TPM_TOPALIGN, pt.x, pt.y, None, hwnd, None);
                let _ = DestroyMenu(menu);
                chosen.0
            }
            Err(_) => 0,
        }
    };
    if chosen == 1 {
        board_filter_set(current_filter(s), kind, "");
    } else if chosen >= 2 && ((chosen - 2) as usize) < options.len() {
        board_filter_set(current_filter(s), kind, &options[(chosen - 2) as usize].value);
    }
    if chosen > 0 {
        s.has_opening = false;
        filters_save(s);
    }
    cx.relayout();
    cx.header_changed();
}

/// Asks for the login the Review List waits on (ACT_REVIEW_LOGIN).
pub(crate) fn review_login(cx: &Cx) {
    if github_login_ask() {
        cx.relayout();
        cx.header_changed();
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}
