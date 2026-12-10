//! Port of app/screen_pulls_pull_sidebar.c: GitHub's sidebar (actions, checks, reviewers, assignees, labels, projects,
//! milestone, development) and the pieces the issue's sidebar shares. Only what the server reports; the projects are
//! those of the issues it closes, and notifications are not part of it.

use super::actions::action_icon;
use super::internal::*;
use super::pull_badges::paint_counts;
use super::pull_details::layout_check_details;
use super::pull_loading::{board_row, is_open};
use crate::common::{doc_label_chips, doc_linked_row, review_glyph};
use crate::doc::{BadgeSpec, ButtonSpec, ButtonStyle, Doc};
use crate::screens::Cx;
use crate::store::supports;
use crate::theme::{
    DT_END_ELLIPSIS, DT_LEFT, DT_RIGHT, DT_SINGLELINE, DT_VCENTER, DT_WORDBREAK, FontId, draw_badge, px, theme,
};
use briareus_core::board::{BoardLink, ReviewStatus, board_link_is_foreign, board_link_parse, review_status, review_status_text, safe_web_url};
use briareus_core::json::Json;
use briareus_core::strutil::format_g;
use windows::Win32::Foundation::RECT;

/// A sidebar section's heading, a rule above every one but the first; counts them in `count`
/// (C `screen_pulls_side_heading`): `.discussion-sidebar-item`, a small heading over its contents.
pub(crate) fn side_heading(doc: &mut Doc, c: Col, count: &mut i32, title: &str) {
    if *count > 0 {
        doc.space(px(14));
        doc.rule(c.x, c.w);
    }
    *count += 1;
    doc.space(px(14));
    doc.text(c.x, c.w, title, FontId::CaptionSemibold, theme().muted, DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS);
    doc.space(px(8));
}

/// A section's edit button, under the sidebar's assignees or labels (C `screen_pulls_side_edit_button`).
pub(crate) fn side_edit_button(doc: &mut Doc, c: Col, text: &str, action: i32, enabled: bool) {
    doc.space(px(8));
    let b = ButtonSpec { glyph: '\0', text: text.to_string(), style: ButtonStyle::Bordered, action, arg: 0, enabled };
    doc.button_row(c.x, c.w, &[b]);
}

/// A name on the left and its value on the right, as a project's fields are listed.
fn side_field(doc: &mut Doc, c: Col, name: &str, value: &str) {
    let t = theme();
    let y = doc.y;
    let half = c.w * 2 / 5;
    let nr = RECT { left: c.x, top: y, right: c.x + half - px(6), bottom: y + px(20) };
    doc.text_at(&nr, name, FontId::Caption, t.secondary, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
    doc.y = y;
    doc.text(c.x + half, c.w - half, value, FontId::Footnote, t.ink, DT_WORDBREAK);
    if doc.y < y + px(20) {
        doc.y = y + px(20);
    }
    doc.space(px(2));
}

/// One project the item is on, with its Status and fields; `from` names the issue it comes through
/// (C `screen_pulls_side_project`). Its title opens it on GitHub through `action`.
pub(crate) fn side_project(doc: &mut Doc, c: Col, p: &Json, from: Option<&str>, action: i32, arg: isize) {
    let title = p.get("title").str();
    let status = p.get("status").str();
    let label = match from {
        Some(from) => format!("{} \u{00B7} {from}", title.unwrap_or("Project")),
        None => title.unwrap_or("Project").to_string(),
    };
    let li = doc.label(c.x, c.w, '\u{E8FD}', &label, FontId::FootnoteSemibold, theme().ink);
    if p.get("url").str().is_some_and(safe_web_url) {
        let it = &mut doc.items[li];
        it.action = action;
        it.arg = arg;
        it.hand = true;
    }
    doc.space(px(4));
    side_field(doc, c, "Status", status.unwrap_or("No status"));
    let fields = p.get("fields");
    for k in 0..fields.count() {
        let field = fields.at(k);
        let v = field.get("value");
        let value = v.str().map(str::to_string).or_else(|| v.num().map(|n| format_g(n, 6)));
        if let (Some(name), Some(value)) = (field.get("name").str(), value) {
            side_field(doc, c, name, &value);
        }
    }
}

/// "None yet", or why GitHub would not say (C `screen_pulls_side_projects_none`).
pub(crate) fn side_projects_none(doc: &mut Doc, c: Col, refused: Option<&str>) {
    let t = theme();
    match refused {
        Some(refused) => {
            let text = format!(
                "GitHub would not read its projects with the project\u{2019}s GitHub account (or GITHUB_TOKEN fallback), which needs Projects: read. {refused}"
            );
            doc.text(c.x, c.w, &text, FontId::Caption, t.secondary, DT_WORDBREAK);
        }
        None => {
            doc.text(c.x, c.w, "None yet", FontId::Caption, t.secondary, DT_SINGLELINE);
        }
    }
}

/// The errands as the sidebar's first item: one full-width button per action, the one the pull request's state asks
/// for filled.
fn side_actions(s: &PullScreen, doc: &mut Doc, c: Col, count: &mut i32) {
    if s.actions.is_empty() {
        return;
    }
    let row = board_row(s);
    side_heading(doc, c, count, if s.busy { "Actions \u{00B7} starting\u{2026}" } else { "Actions" });
    let enabled = !s.busy && !s.uncertain;
    for (i, a) in s.actions.iter().enumerate() {
        let suggested = row.is_some_and(|r| r.recommended.as_deref() == Some(a.id.as_str()));
        let label = format!("{} {}", action_icon(&a.id), a.label);
        if i > 0 {
            doc.space(px(6));
        }
        let style = if suggested {
            ButtonStyle::Prominent
        } else if a.id == "delete-self-comments" {
            ButtonStyle::Destructive
        } else {
            ButtonStyle::Bordered
        };
        doc.button(c.x, c.w, &label, style, ACT_START_ACTION, i as isize, enabled);
    }
    doc.space(px(8));
    doc.text(
        c.x,
        c.w,
        "Actions run paid agents and may write to GitHub. CLI-restricted actions ask for a compatible provider, model and effort.",
        FontId::Caption,
        theme().secondary,
        DT_WORDBREAK,
    );
}

/// The checks summary above individual checks, where supported.
fn side_checks(s: &PullScreen, doc: &mut Doc, c: Col, count: &mut i32) {
    if s.pr.is_null() {
        return;
    }
    let checks = s.pr.get("checks");
    side_heading(doc, c, count, "Checks");
    let cd = CountsData {
        passed: checks.get("passed").int_or(0),
        pending: checks.get("pending").int_or(0),
        failed: checks.get("failed").int_or(0),
    };
    if checks.get("runs").count() > 0 || cd.passed + cd.pending + cd.failed > 0 {
        let i = doc.custom(c.x, c.w, px(22), paint_counts(cd), 0, 0);
        let it = &mut doc.items[i];
        it.hover_fill = false;
        it.data = Some(Box::new(cd));
    } else if !supports("pull_checks") || s.checks.as_ref().is_some_and(|result| result.checks.is_empty()) {
        doc.text(c.x, c.w, "No checks reported", FontId::Caption, theme().secondary, DT_SINGLELINE);
    }
    layout_check_details(s, doc, c);
}

fn side_reviewer(doc: &mut Doc, c: Col, user: &str, badge: Option<&BadgeSpec>, state: Option<&str>) {
    let t = theme();
    let y = doc.y;
    let ur = RECT { left: c.x, top: y, right: c.x + c.w / 2, bottom: y + px(22) };
    doc.text_at(&ur, user, FontId::FootnoteSemibold, t.ink, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
    if let Some(badge) = badge {
        let (bw, _) = draw_badge(None, 0, 0, badge.glyph, &badge.text, badge.color, t.canvas);
        doc.y = y;
        doc.badges(c.x + c.w - bw, bw, std::slice::from_ref(badge), t.canvas);
    } else if let Some(state) = state {
        let sr = RECT { left: c.x + c.w / 2, top: y, right: c.x + c.w, bottom: y + px(22) };
        doc.text_at(&sr, state, FontId::Caption, t.secondary, DT_RIGHT | DT_VCENTER | DT_SINGLELINE);
    }
    if doc.y < y + px(22) {
        doc.y = y + px(22);
    }
    doc.space(px(4));
}

fn side_reviewers(s: &PullScreen, doc: &mut Doc, c: Col, count: &mut i32) {
    if s.pr.is_null() {
        return;
    }
    let row = board_row(s);
    side_heading(doc, c, count, "Reviewers");
    let reviews = s.pr.get("reviews");
    let mut listed = 0;
    for i in 0..reviews.count() {
        let review = reviews.at(i);
        let user = review.get("user").str().unwrap_or("Reviewer");
        let mut one = Json::array();
        one.push(review.clone());
        let st = review_status(None, &one);
        if st != ReviewStatus::None {
            let (glyph, color) = review_glyph(st);
            let b = BadgeSpec { glyph, text: review_status_text(st).to_string(), color, chip: false };
            side_reviewer(doc, c, user, Some(&b), None);
        } else {
            side_reviewer(doc, c, user, None, review.get("state").str());
        }
        listed += 1;
    }
    for r in row.map_or(&[][..], |r| &r.reviewers[..]) {
        if r.state != "requested" {
            continue;
        }
        let reviewed = reviews.items().iter().any(|v| v.get("user").str().is_some_and(|u| u.eq_ignore_ascii_case(&r.user)));
        if reviewed {
            continue;
        }
        let b = BadgeSpec { glyph: '\u{E823}', text: "Review requested".to_string(), color: theme().secondary, chip: false };
        side_reviewer(doc, c, &r.user, Some(&b), None);
        listed += 1;
    }
    if listed == 0 {
        doc.text(c.x, c.w, "No reviews", FontId::Caption, theme().secondary, DT_SINGLELINE);
    }
}

fn side_assignees(s: &PullScreen, doc: &mut Doc, c: Col, count: &mut i32) {
    let Some(row) = board_row(s) else { return };
    let t = theme();
    side_heading(doc, c, count, "Assignees");
    for (i, a) in row.assignees.iter().enumerate() {
        if i > 0 {
            doc.space(px(4));
        }
        doc.text(c.x, c.w, a, FontId::FootnoteSemibold, t.ink, DT_SINGLELINE | DT_END_ELLIPSIS);
    }
    if row.assignees.is_empty() {
        doc.text(c.x, c.w, "No one", FontId::Caption, t.secondary, DT_SINGLELINE);
    }
    if supports("update_pull") && is_open(s) {
        side_edit_button(doc, c, "Edit assignees \u{25BE}", ACT_EDIT_ASSIGNEES, !s.editing);
    }
}

fn side_milestone(s: &PullScreen, doc: &mut Doc, c: Col, count: &mut i32) {
    let Some(milestone) = board_row(s).and_then(|r| r.raw.get("milestone").str()) else { return };
    side_heading(doc, c, count, "Milestone");
    doc.text(c.x, c.w, milestone, FontId::Footnote, theme().ink, DT_WORDBREAK);
}

fn side_labels(s: &PullScreen, doc: &mut Doc, c: Col, count: &mut i32) {
    let Some(row) = board_row(s) else { return };
    let t = theme();
    side_heading(doc, c, count, "Labels");
    if !row.labels.is_empty() {
        doc_label_chips(doc, c.x, c.w, &row.labels, t.canvas);
    } else {
        doc.text(c.x, c.w, "None yet", FontId::Caption, t.secondary, DT_SINGLELINE);
    }
    if supports("update_pull") && is_open(s) {
        side_edit_button(doc, c, "Edit labels\u{2026}", ACT_EDIT_LABELS, !s.editing);
    }
}

fn side_development(s: &PullScreen, doc: &mut Doc, c: Col, count: &mut i32) {
    let parsed: Vec<BoardLink>;
    let issues: &[BoardLink] = match board_row(s).filter(|r| !r.issues.is_empty()) {
        Some(row) => &row.issues,
        None => {
            parsed = s.pr.get("issues").items().iter().filter_map(board_link_parse).collect();
            &parsed
        }
    };
    if issues.is_empty() {
        return;
    }
    side_heading(doc, c, count, "Development");
    doc.text(c.x, c.w, "Successfully merging this pull request may close these issues.", FontId::Caption, theme().secondary, DT_WORDBREAK);
    doc.space(px(6));
    let repo = s.project.repo.as_str();
    for (i, link) in issues.iter().enumerate() {
        if i > 0 {
            doc.space(px(2));
        }
        let opens = link.url.as_deref().is_some_and(safe_web_url) || (!board_link_is_foreign(link, repo) && supports("issue"));
        doc_linked_row(doc, c.x, c.w, link, repo, if opens { ACT_ISSUE_URL } else { 0 }, i as isize);
    }
}

/// The projects of the issues it closes, which is where a team keeps its board fields; named after their issue when it
/// closes more than one.
fn side_projects(s: &PullScreen, doc: &mut Doc, c: Col, count: &mut i32) {
    let Some(list) = s.issue_projects.as_ref().filter(|l| l.count() > 0) else { return };
    let issues = list.count();
    side_heading(doc, c, count, "Projects");
    let mut refused: Option<&str> = None;
    let mut shown = 0;
    for i in 0..issues {
        let e = list.at(i);
        let projects = e.get("projects");
        if refused.is_none() {
            refused = e.get("projectsError").str();
        }
        let from = (issues > 1).then(|| format!("#{}", e.get("number").int_or(0)));
        for k in 0..projects.count() {
            if shown > 0 {
                doc.space(px(10));
            }
            shown += 1;
            side_project(doc, c, projects.at(k), from.as_deref(), ACT_PR_PROJECT, ((i << 16) | k) as isize);
        }
    }
    if shown == 0 {
        side_projects_none(doc, c, refused);
    }
}

/// The pull request's sidebar (C `screen_pulls_layout_sidebar`).
pub(crate) fn layout_sidebar(s: &mut PullScreen, _cx: &Cx, doc: &mut Doc, c: Col) {
    let s: &PullScreen = s;
    let mut count = 0;
    side_actions(s, doc, c, &mut count);
    side_checks(s, doc, c, &mut count);
    side_reviewers(s, doc, c, &mut count);
    side_assignees(s, doc, c, &mut count);
    side_labels(s, doc, c, &mut count);
    side_projects(s, doc, c, &mut count);
    side_milestone(s, doc, c, &mut count);
    side_development(s, doc, c, &mut count);
}
