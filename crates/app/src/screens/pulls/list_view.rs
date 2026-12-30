//! Port of app/screen_pulls_list_view.c: the board's tabs, its pull request rows with their errands, the Review List,
//! and the board's layout.

use super::actions::{action_icon, github_login, row_actions};
use super::internal::*;
use super::list_header::{current_filter_ref, number_key, row_filter_passes, rows_of};
use super::list_issues::{issues_layout, listed_issues};
use super::list_loading::{errand_run_on, run_active_on, runs_on};
use super::list_review_quality::review_quality_layout;
use crate::canvas::text_width;
use crate::common::{PullRowControls, REVIEW_PILL_LABELS, card_rows, doc_card_begin, doc_card_end, doc_pull_row, doc_row_separator};
use crate::doc::{ButtonSpec, ButtonStyle, Doc, Paint};
use crate::project::{ProjectTab, board, db, deployments, files, forge, memories, run, sftp, ssh};
use crate::screens::Cx;
use crate::store;
use crate::theme::{DT_END_ELLIPSIS, DT_LEFT, DT_RIGHT, DT_SINGLELINE, DT_VCENTER, DT_WORDBREAK, FontId, Icon, px, tab_width, theme};
use briareus_core::board::{board_filter_is_on, board_link_is_foreign, pulls_review_list, stack_position_parse};
use briareus_core::session_overview::session_needs_you;
use windows::Win32::Foundation::RECT;

/// One tab of the project's bar: its outline icon, its label and, where it has one, its count.
struct TabSpec {
    id: i32,
    icon: Icon,
    label: &'static str,
    count: Option<String>,
    tip: &'static str,
}

/// `#proj-tabs`: each tab an outline icon and a 14px label ([`Canvas::tab`]), the open one ink and semibold over the
/// accent underline, a hairline under the whole bar. Each opens the tab its `id` names.
///
/// [`Canvas::tab`]: crate::canvas::Canvas::tab
fn doc_tabs(doc: &mut Doc, w: i32, tabs: Vec<TabSpec>, active: i32) {
    let (mut x, h) = (0, px(44));
    for tab in tabs {
        let tw = tab_width(Some(tab.icon), tab.label, tab.count.as_deref());
        if x > 0 && x + tw > w {
            x = 0;
            doc.y += h;
        }
        let rc = RECT { left: x, top: doc.y, right: x + tw, bottom: doc.y + h };
        let on = tab.id == active;
        let (icon, label, count) = (tab.icon, tab.label, tab.count);
        let paint = move |doc: &Doc, item: &crate::doc::Item, cv: &mut crate::canvas::Canvas, rc: &RECT| {
            cv.tab(rc, Some(icon), label, count.as_deref(), on, doc.item_hovered(item));
        };
        let it = doc.add(&rc, Paint::Custom(Box::new(paint)));
        if let Some(item) = doc.item_mut(it) {
            item.action = ACT_TAB;
            item.arg = tab.id as isize;
            item.hand = true;
            item.tip = (!tab.tip.is_empty()).then(|| tab.tip.to_string());
        }
        x += tw + px(4);
    }
    doc.y += h;
    // The rule runs into the pane's margins; that bleed is not content, so it must not make the board scroll sideways.
    let content_width = doc.content_width;
    doc.rule(-px(18), w + px(36));
    doc.content_width = content_width;
}

/// The errand the row's accent pill starts: the code review, when the pull request is offered one.
const PILL_ACTION: &str = "review";

/// What the row says while errand `id` is under way on pull request `number`, and the action that opens it: the pull
/// request, or the conversation that waits for its user's answer. `None` otherwise, and for the errands that may run
/// more than once at a time.
fn under_way(s: &PullsScreen, number: i32, id: &str) -> Option<(&'static str, i32)> {
    let [_, _, reviewing, implementing, asking] = REVIEW_PILL_LABELS;
    let text = match id {
        "review" => reviewing,
        "implement-feedback" => implementing,
        _ => return None,
    };
    let run = errand_run_on(s, number, id)?;
    Some(if session_needs_you(run) { (asking, ACT_OPEN_FEEDBACK) } else { (text, ACT_RUNS) })
}

/// Pull request `i`'s row in the card: the "Code review" pill starts the review errand where one is offered, and says
/// "Starting…" while that is sent. Until the review of it or the run that implements its feedback ends, whatever its
/// labels say by then, it says "Reviewing…" or "Implementing…" (opening the pull request), or "Needs answer" (opening
/// that run) while it waits for one. "…" opens the rest (the errands, Merge, the runs; [`ACT_PULL_MORE`]), "N runs ›"
/// opens the pull request on its runs, and a start or merge under way is told before the facts. Clicking the row opens
/// the PR.
fn layout_pull(s: &PullsScreen, doc: &mut Doc, x: i32, w: i32, i: usize) {
    let pull = &s.pulls[i];
    let stack = stack_position_parse(pull.raw.get("stack"), s.board.get("stacks"));
    let actions = if pull.branch.is_empty() { Vec::new() } else { row_actions(&s.catalog, Some(pull), 0) };
    let mut controls = PullRowControls { more: Some((ACT_PULL_MORE, i as isize)), ..Default::default() };
    for (k, a) in actions.iter().enumerate().take(ACTION_STRIDE as usize) {
        let starting = s.busy && s.starting_number == pull.number && s.starting_id.as_deref() == Some(a.id.as_str());
        if starting {
            controls.note = Some(format!("Starting {}\u{2026}", a.label));
        }
        if a.id == PILL_ACTION {
            let [offer, sending, ..] = REVIEW_PILL_LABELS;
            let start = (ButtonStyle::Prominent, ACT_PULL_ACTION, i as isize * ACTION_STRIDE + k as isize, !s.busy && !s.uncertain);
            let (text, (style, action, arg, enabled)) = if starting {
                (sending, start)
            } else if let Some((text, open)) =
                under_way(s, pull.number, "review").or_else(|| under_way(s, pull.number, "implement-feedback"))
            {
                (text, (ButtonStyle::Plain, open, i as isize, true))
            } else {
                (offer, start)
            };
            controls.review = Some(ButtonSpec { glyph: '\0', text: text.to_string(), style, action, arg, enabled });
        }
    }
    if s.merging_number == pull.number {
        controls.note = Some("Merging\u{2026}".to_string());
    }
    let runs = runs_on(s, pull.number);
    if runs > 0 {
        controls.runs = Some(ButtonSpec {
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
    doc_pull_row(doc, x, w, pull, stack.as_ref(), &s.project.repo, Some(&statuses), ACT_OPEN_PULL, i as isize, &controls, running);
}

/// What "…" on pull request `i`'s row offers, in order: (label, action, arg, enabled). Opening it, the errands with
/// the suggested one marked, Merge, and its runs: what the row's buttons offered before they moved into the menu. A
/// review or its feedback under way is opened, not started again.
pub(crate) fn pull_menu(s: &PullsScreen, i: usize) -> Vec<(String, i32, isize, bool)> {
    let pull = &s.pulls[i];
    let mut items = vec![("Open pull request".to_string(), ACT_OPEN_PULL, i as isize, true)];
    let actions = if pull.branch.is_empty() { Vec::new() } else { row_actions(&s.catalog, Some(pull), 0) };
    for (k, a) in actions.iter().enumerate().take(ACTION_STRIDE as usize) {
        if let Some((text, open)) = under_way(s, pull.number, &a.id) {
            items.push((format!("{} {text}", action_icon(&a.id)), open, i as isize, true));
            continue;
        }
        let suggested = pull.recommended.as_deref() == Some(a.id.as_str());
        let label = format!("{} {}{}", action_icon(&a.id), a.label, if suggested { " (suggested)" } else { "" });
        items.push((label.trim_start().to_string(), ACT_PULL_ACTION, i as isize * ACTION_STRIDE + k as isize, !s.busy && !s.uncertain));
    }
    if !pull.draft && store::can_manage() && store::supports("pull") && store::supports("merge_pull") {
        let merging = s.merging_number == pull.number;
        let label = if merging { "Merging\u{2026}" } else { "Merge" };
        items.push((label.to_string(), ACT_MERGE_PULL, i as isize, s.merging_number == 0 && !s.busy));
    }
    let runs = runs_on(s, pull.number);
    if runs > 0 {
        items.push((format!("{runs} run{}", if runs == 1 { "" } else { "s" }), ACT_RUNS, i as isize, true));
    }
    items
}

/// A card's empty or loading line, 20px in from its edges.
fn card_note(doc: &mut Doc, x: i32, w: i32, text: &str) {
    doc.space(px(10));
    doc.text(x + px(14), w - px(28), text, FontId::Footnote, theme().muted, DT_LEFT);
    doc.space(px(10));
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
pub(crate) fn pulls_layout(s: &mut PullsScreen, cx: &Cx, doc: &mut Doc) {
    let t = theme();
    let w = doc.width;
    // SSH sessions only for a token that may read the servers; its count is the sessions open on them.
    let (open, files) = (ssh::session_count(&s.project.repo), sftp::session_count(&s.project.repo));
    let count = |n: usize| (n > 0).then(|| n.to_string());
    let tab = |id: i32, icon: Icon, label: &'static str, count: Option<String>, tip: &'static str| TabSpec { id, icon, label, count, tip };
    let mut tabs = vec![tab(TAB_PULLS, Icon::PullRequest, "Pull requests", None, ""), tab(TAB_ISSUES, Icon::Issue, "Issues", None, "")];
    // Board, after Issues, for a project that names a GitHub Projects board.
    if board::offered(&s.project) {
        tabs.push(tab(TAB_BOARD, Icon::Glyph('\u{E8A9}'), "Board", None, ""));
    } else if s.tab == TAB_BOARD {
        s.tab = TAB_PULLS;
    }
    // Review List, the pull requests waiting on the user's review, after the board.
    let review_count = review_rows(s).len();
    let review = s.loaded.then(|| review_count.to_string());
    tabs.push(tab(TAB_REVIEW, Icon::Glyph('\u{E9D5}'), "Review List", review, "The pull requests waiting on your review"));
    // Files, the repository's tree, for a server that reads it.
    if files::offered() {
        tabs.push(tab(TAB_FILES, Icon::Glyph('\u{E8B7}'), "Files", None, ""));
    } else if s.tab == TAB_FILES {
        s.tab = TAB_PULLS;
    }
    // Run, on the default branch, for a token that may serve one.
    if run::offered() {
        tabs.push(tab(TAB_RUN, Icon::Glyph('\u{E768}'), "Run", None, ""));
    }
    if ssh::offered() {
        tabs.push(tab(TAB_SSH, Icon::Glyph('\u{E756}'), "SSH", count(open), "SSH sessions"));
        tabs.push(tab(TAB_SFTP, Icon::Glyph('\u{E8CB}'), "SFTP", count(files), "SFTP sessions"));
    }
    if db::offered() {
        tabs.push(tab(TAB_DB, Icon::Glyph('\u{EE94}'), "Database", None, ""));
    }
    if forge::offered() {
        tabs.push(tab(TAB_FORGE, Icon::Glyph('\u{E7B8}'), "Forge", None, ""));
    }
    if deployments::offered() {
        tabs.push(tab(TAB_DEPLOYMENTS, Icon::Glyph('\u{E777}'), "Deployments", None, ""));
    } else if s.tab == TAB_DEPLOYMENTS {
        s.tab = TAB_PULLS;
    }
    if memories::offered() {
        tabs.push(tab(TAB_MEMORIES, Icon::Glyph('\u{E70B}'), "Memories", None, "Memories"));
    } else if s.tab == TAB_MEMORIES {
        s.tab = TAB_PULLS;
    }
    doc_tabs(doc, w, tabs, s.tab);
    doc.space(px(16));
    match s.tab {
        TAB_BOARD => {
            if let Some(b) = s.board_tab.as_mut() {
                ProjectTab::layout(b, cx, doc, w);
            }
            return;
        }
        TAB_FILES => {
            if let Some(f) = s.files.as_mut() {
                ProjectTab::layout(f, cx, doc, w);
            }
            return;
        }
        TAB_MEMORIES => {
            if let Some(m) = s.memories.as_mut() {
                ProjectTab::layout(m, cx, doc, w);
            }
            return;
        }
        TAB_RUN => {
            if let Some(r) = s.run.as_mut() {
                ProjectTab::layout(r, cx, doc, w);
            }
            return;
        }
        TAB_SSH => {
            if let Some(x) = s.ssh.as_mut() {
                ProjectTab::layout(x, cx, doc, w);
            }
            return;
        }
        TAB_SFTP => {
            if let Some(x) = s.sftp.as_mut() {
                ProjectTab::layout(x, cx, doc, w);
            }
            return;
        }
        TAB_DB => {
            if let Some(x) = s.db.as_mut() {
                ProjectTab::layout(x, cx, doc, w);
            }
            return;
        }
        TAB_DEPLOYMENTS => {
            if let Some(tab) = s.deployments.as_mut() {
                tab.layout(cx, doc, w);
            }
            return;
        }
        TAB_FORGE => {
            if let Some(x) = s.forge.as_mut() {
                ProjectTab::layout(x, cx, doc, w);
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
        // One card: "Review List (n)" over the pull requests waiting on the review.
        let rows = review_rows(s);
        let (card, _) = doc_card_begin(doc, 0, w, &format!("Review List ({})", rows.len()));
        let (rx, rw) = card_rows(0, w);
        for (n, &k) in rows.iter().enumerate() {
            if n > 0 {
                doc_row_separator(doc, rx, rw);
            }
            layout_pull(s, doc, rx, rw, k);
        }
        if s.loaded && rows.is_empty() && s.error.is_none() {
            let text = if reviewer(s).is_some() {
                "Nothing is waiting on your review."
            } else {
                "Set your GitHub login to see the pull requests waiting on your review."
            };
            card_note(doc, rx, rw, text);
        }
        if !s.loaded {
            doc.loading(rx, rw, Some("Loading pull requests\u{2026}"));
        }
        doc_card_end(doc, card);
        doc.space(px(16));
        review_quality_layout(s, doc, w);
        return;
    }
    let listed = listed_issues(s);
    let rows = rows_of(s, &listed);
    let total = rows.len();
    let passes: Vec<bool> = rows.iter().enumerate().map(|(i, r)| row_filter_passes(s, r, i)).collect();
    let shown = passes.iter().filter(|&&p| p).count();
    drop(rows);
    if s.tab != TAB_PULLS {
        issues_layout(s, doc, w, filter_note(s, shown, total));
        doc.space(px(16));
        return;
    }
    s.search.layout(cx, doc, w);
    doc.space(px(12));
    // One card: "Pull requests (n)", with the filters' "Showing n of m · Clear filters" in its header.
    let (card, header) = doc_card_begin(doc, 0, w, &format!("Pull requests ({shown})"));
    let filtered = filters_on(s);
    doc_filter_note(doc, &header, filter_note(s, shown, total), filtered);
    let (rx, rw) = card_rows(0, w);
    for (n, (i, _)) in passes.iter().enumerate().filter(|(_, p)| **p).enumerate() {
        if n > 0 {
            doc_row_separator(doc, rx, rw);
        }
        layout_pull(s, doc, rx, rw, i);
    }
    if s.loaded && shown == 0 && s.error.is_none() {
        let text = match (s.pulls.is_empty(), s.search.query.is_empty(), filtered) {
            (true, ..) => "No open pull requests.",
            (_, true, _) => "No pull requests match the filters.",
            (_, false, true) => "No pull requests match your search and the filters.",
            (_, false, false) => "No pull requests match your search.",
        };
        card_note(doc, rx, rw, text);
    }
    if !s.loaded {
        doc.loading(rx, rw, Some("Loading pull requests\u{2026}"));
    }
    doc_card_end(doc, card);
    doc.space(px(16));
}

/// Whether the tab's filters hold rows back: a picker's or, on Pull requests, "Hide later stacked PRs".
fn filters_on(s: &PullsScreen) -> bool {
    board_filter_is_on(current_filter_ref(s)) || (s.tab == TAB_PULLS && s.hide_later_stacked)
}

/// "Showing n of m" while a filter or, on Pull requests, the search box hides rows; `None` otherwise.
fn filter_note(s: &PullsScreen, shown: usize, total: usize) -> Option<String> {
    (filters_on(s) || (s.tab == TAB_PULLS && !s.search.query.is_empty())).then(|| format!("Showing {shown} of {total}"))
}

/// A card header's right side while rows are held back: "Showing n of m" and, while `filtered`, the accent "Clear
/// filters" link, which leaves the search box as it is (its own ✕ clears it).
pub(crate) fn doc_filter_note(doc: &mut Doc, header: &RECT, note: Option<String>, filtered: bool) {
    let Some(text) = note else { return };
    let t = theme();
    let y = doc.y;
    let flags = DT_RIGHT | DT_VCENTER | DT_SINGLELINE;
    let mut right = header.right;
    if filtered {
        let cw = text_width("Clear filters", FontId::Footnote) + px(4);
        let cr = RECT { left: header.right - cw, ..*header };
        let ci = doc.text_at(&cr, "Clear filters", FontId::Footnote, t.accent, flags);
        if let Some(item) = doc.item_mut(ci) {
            item.action = ACT_CLEAR;
            item.hand = true;
        }
        right = cr.left - px(12);
    }
    let tr = RECT { right, ..*header };
    doc.text_at(&tr, &text, FontId::Footnote, t.muted, flags | DT_END_ELLIPSIS);
    doc.y = y;
}
