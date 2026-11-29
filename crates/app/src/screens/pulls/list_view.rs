//! Port of app/screen_pulls_list_view.c: the board's tabs, its pull request rows with their errands, the Review List,
//! and the board's layout.

use super::actions::{action_icon, github_login, row_actions};
use super::foreign::{
    board_tab_offered, project_db_offered, project_files_offered, project_forge_offered, project_run_offered, project_sftp_session_count,
    project_ssh_offered, project_ssh_session_count,
};
use super::internal::*;
use super::list_header::{current_filter_ref, number_key, row_filter_passes, rows_of};
use super::list_issues::{issues_layout, listed_issues};
use super::list_loading::{run_active_on, runs_on};
use crate::canvas::text_width;
use crate::common::doc_pull_row;
use crate::doc::{ButtonSpec, ButtonStyle, Doc, Paint};
use crate::screens::Cx;
use crate::store;
use crate::theme::{DT_CENTER, DT_LEFT, DT_RIGHT, DT_SINGLELINE, DT_VCENTER, DT_WORDBREAK, FontId, px, theme};
use briareus_core::board::{board_filter_is_on, board_link_is_foreign, pulls_review_list, stack_position_parse};
use windows::Win32::Foundation::RECT;

/// `#proj-tabs`: 13px, `px-2 py-2`, the open one underlined in the accent. The tabs `labels`, each opening the tab
/// named by the same entry of `ids`.
fn doc_tabs(doc: &mut Doc, w: i32, labels: &[String], ids: &[i32], active: i32) {
    let (mut x, h) = (0, px(34));
    for (label, &id) in labels.iter().zip(ids) {
        let tw = px(8) * 2 + text_width(label, FontId::Footnote) + px(2);
        let rc = RECT { left: x, top: doc.y, right: x + tw, bottom: doc.y + h };
        let (owned, on) = (label.clone(), id == active);
        let paint = move |doc: &Doc, item: &crate::doc::Item, cv: &mut crate::canvas::Canvas, rc: &RECT| {
            let t = theme();
            let hovered = doc.item_hovered(item);
            let mut tr = *rc;
            cv.draw_text(&owned, &mut tr, FontId::Footnote, if on || hovered { t.ink } else { t.muted }, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            if on {
                let u = RECT { left: rc.left, top: rc.bottom - px(2), right: rc.right, bottom: rc.bottom };
                cv.fill_rect(&u, t.accent);
            }
        };
        let it = doc.add(&rc, Paint::Custom(Box::new(paint)));
        if let Some(item) = doc.item_mut(it) {
            item.action = ACT_TAB;
            item.arg = id as isize;
            item.hand = true;
        }
        x += tw + px(4);
    }
    doc.y += h;
    doc.rule(-px(18), w + px(36));
}

/// Pull request `i`'s row: the dashboard's buttons, the errands its state offers with the suggested one filled, then
/// Merge and its runs. Clicking the row opens the PR.
fn layout_pull(s: &PullsScreen, doc: &mut Doc, w: i32, i: usize) {
    let pull = &s.pulls[i];
    let stack = stack_position_parse(pull.raw.get("stack"), s.board.get("stacks"));
    let actions = if pull.branch.is_empty() { Vec::new() } else { row_actions(&s.catalog, Some(pull), 0) };
    let mut buttons = Vec::new();
    for (k, a) in actions.iter().enumerate().take(ACTION_STRIDE as usize) {
        let starting = s.busy && s.starting_number == pull.number && s.starting_id.as_deref() == Some(a.id.as_str());
        let suggested = pull.recommended.as_deref() == Some(a.id.as_str());
        let text = if starting { "Starting\u{2026}".to_string() } else { format!("{} {}", action_icon(&a.id), a.label) };
        buttons.push(ButtonSpec {
            glyph: '\0',
            text,
            style: if suggested { ButtonStyle::Prominent } else { ButtonStyle::Bordered },
            action: ACT_PULL_ACTION,
            arg: i as isize * ACTION_STRIDE + k as isize,
            enabled: !s.busy && !s.uncertain,
        });
    }
    if !pull.draft && store::can_manage() && store::supports("pull") && store::supports("merge_pull") {
        let merging = s.merging_number == pull.number;
        buttons.push(ButtonSpec {
            glyph: '\0',
            text: if merging { "Merging\u{2026}" } else { "\u{21B3} Merge" }.to_string(),
            style: ButtonStyle::Bordered,
            action: ACT_MERGE_PULL,
            arg: i as isize,
            enabled: s.merging_number == 0 && !s.busy,
        });
    }
    let runs = runs_on(s, pull.number);
    if runs > 0 {
        buttons.push(ButtonSpec {
            glyph: '\0',
            text: format!("{runs} run{} \u{203A}", if runs == 1 { "" } else { "s" }),
            style: ButtonStyle::Plain,
            action: ACT_RUNS,
            arg: i as isize,
            enabled: true,
        });
    }
    let statuses: Vec<Option<&str>> = pull
        .issues
        .iter()
        .map(|l| if board_link_is_foreign(l, &s.project.repo) { None } else { s.issue_status.get(&number_key(l.number)).str() })
        .collect();
    let running = run_active_on(s, pull.number);
    doc_pull_row(doc, 0, w, pull, stack.as_ref(), &s.project.repo, Some(&statuses), ACT_OPEN_PULL, i as isize, &buttons, running);
    doc.space(px(8));
}

/// Whose review the Review List waits on: the saved GitHub login, else the project's author (C `screen_pulls_reviewer`).
pub(crate) fn reviewer(s: &PullsScreen) -> Option<String> {
    github_login().or_else(|| s.board.get("author").str_nonempty().map(str::to_string))
}

/// The Review List tab's rows, as indices into the pull requests (C `screen_pulls_review_rows`).
pub(crate) fn review_rows(s: &PullsScreen) -> Vec<usize> {
    pulls_review_list(&s.pulls, reviewer(s).as_deref().unwrap_or(""))
}

/// C `screen_pulls_pulls_layout`.
pub(crate) fn pulls_layout(s: &mut PullsScreen, _cx: &Cx, doc: &mut Doc) {
    let t = theme();
    let w = doc.width;
    // SSH sessions only for a token that may read the servers; its count is the sessions open on them.
    let (open, files) = (project_ssh_session_count(&s.project.repo), project_sftp_session_count(&s.project.repo));
    let ssh_label = if open > 0 { format!("\u{276F} SSH sessions {open}") } else { "\u{276F} SSH sessions".to_string() };
    let sftp_label = if files > 0 { format!("\u{21F5} SFTP sessions {files}") } else { "\u{21F5} SFTP sessions".to_string() };
    // Run, on the default branch, for a token that may serve one.
    let mut tabs: Vec<String> = vec!["\u{21C5} Pull requests".into(), "\u{2299} Issues".into()];
    let mut ids = vec![TAB_PULLS, TAB_ISSUES];
    // Board, after Issues, for a project that names a GitHub Projects board.
    if board_tab_offered(&s.project) {
        tabs.push("\u{25A6} Board".into());
        ids.push(TAB_BOARD);
    } else if s.tab == TAB_BOARD {
        s.tab = TAB_PULLS;
    }
    // Review List, the pull requests waiting on the user's review, after the board.
    let review_count = review_rows(s).len();
    tabs.push(if s.loaded { format!("\u{2713} Review List {review_count}") } else { "\u{2713} Review List".into() });
    ids.push(TAB_REVIEW);
    // Files, the repository's tree, for a server that reads it.
    if project_files_offered() {
        tabs.push("\u{1F5C2} Files".into());
        ids.push(TAB_FILES);
    } else if s.tab == TAB_FILES {
        s.tab = TAB_PULLS;
    }
    if project_run_offered() {
        tabs.push("\u{25B6} Run".into());
        ids.push(TAB_RUN);
    }
    if project_ssh_offered() {
        tabs.push(ssh_label);
        ids.push(TAB_SSH);
        tabs.push(sftp_label);
        ids.push(TAB_SFTP);
    }
    if project_db_offered() {
        tabs.push("\u{26C1} Database".into());
        ids.push(TAB_DB);
    }
    if project_forge_offered() {
        tabs.push("\u{2601} Forge".into());
        ids.push(TAB_FORGE);
    }
    doc_tabs(doc, w, &tabs, &ids, s.tab);
    doc.space(px(14));
    match s.tab {
        TAB_BOARD => {
            if let Some(b) = s.board_tab.as_mut() {
                b.layout(doc, w);
            }
            return;
        }
        TAB_FILES => {
            if let Some(f) = s.files.as_mut() {
                f.layout(doc, w);
            }
            return;
        }
        TAB_RUN => {
            if let Some(r) = s.run.as_mut() {
                r.layout(doc, w);
            }
            return;
        }
        TAB_SSH => {
            if let Some(x) = s.ssh.as_mut() {
                x.layout(doc, w);
            }
            return;
        }
        TAB_SFTP => {
            if let Some(x) = s.sftp.as_mut() {
                x.layout(doc, w);
            }
            return;
        }
        TAB_DB => {
            if let Some(x) = s.db.as_mut() {
                x.layout(doc, w);
            }
            return;
        }
        TAB_FORGE => {
            if let Some(x) = s.forge.as_mut() {
                x.layout(doc, w);
            }
            return;
        }
        _ => {}
    }
    if let Some(error) = &s.error {
        doc.notice(0, w, error);
        doc.space(px(10));
    }
    if let Some(write_error) = &s.write_error {
        doc.notice(0, w, write_error);
        if s.uncertain {
            doc.space(px(4));
            let note = "The request may have completed. Refresh (F5) and look for its conversation in the project before starting another agent.";
            doc.text(0, w, note, FontId::Caption, t.muted, DT_WORDBREAK);
        }
        doc.space(px(10));
    }
    if s.tab == TAB_REVIEW {
        let rows = review_rows(s);
        for &k in &rows {
            layout_pull(s, doc, w, k);
        }
        if s.loaded && rows.is_empty() && s.error.is_none() {
            let text = if reviewer(s).is_some() {
                "Nothing is waiting on your review."
            } else {
                "Set your GitHub login to see the pull requests waiting on your review."
            };
            doc.text(0, w, text, FontId::Footnote, t.muted, DT_LEFT);
        }
        if !s.loaded {
            doc.loading(0, w, Some("Loading pull requests\u{2026}"));
        }
        doc.space(px(16));
        return;
    }
    let listed = listed_issues(s);
    let rows = rows_of(s, &listed);
    let total = rows.len();
    let passes: Vec<bool> = rows.iter().enumerate().map(|(i, r)| row_filter_passes(s, r, i)).collect();
    let shown = passes.iter().filter(|&&p| p).count();
    if board_filter_is_on(current_filter_ref(s)) || (s.tab == TAB_PULLS && s.hide_later_stacked) {
        let text = format!("Showing {shown} of {total}");
        let y = doc.y;
        let cw = text_width("Clear filters", FontId::Caption) + px(8);
        let tr = RECT { left: 0, top: y, right: w - cw - px(8), bottom: y + px(20) };
        doc.text_at(&tr, &text, FontId::Caption, t.muted, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
        let cr = RECT { left: w - cw, top: y, right: w, bottom: tr.bottom };
        let ci = doc.text_at(&cr, "Clear filters", FontId::Caption, t.accent, DT_RIGHT | DT_VCENTER | DT_SINGLELINE);
        if let Some(item) = doc.item_mut(ci) {
            item.action = ACT_CLEAR;
            item.hand = true;
        }
        doc.y = tr.bottom + px(8);
    }
    if s.tab == TAB_PULLS {
        for (i, _) in passes.iter().enumerate().filter(|(_, p)| **p) {
            layout_pull(s, doc, w, i);
        }
        if s.loaded && shown == 0 && s.error.is_none() {
            let text = if s.pulls.is_empty() { "No open pull requests." } else { "No pull requests match the filters." };
            doc.text(0, w, text, FontId::Footnote, t.muted, DT_LEFT);
        }
    } else {
        issues_layout(s, doc, w);
    }
    if !s.loaded {
        doc.loading(0, w, Some("Loading pull requests\u{2026}"));
    }
    doc.space(px(16));
}
