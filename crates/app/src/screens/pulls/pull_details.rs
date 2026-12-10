//! Checks in the pull request sidebar and paged commits under its description.

use super::internal::{ACT_MORE_COMMITS, Col, PullScreen};
use super::pull_loading::{current_client, pull_args, same_client};
use crate::doc::{ButtonStyle, Doc};
use crate::screens::Cx;
use crate::store::{self, Request};
use crate::theme::{DT_WORDBREAK, FontId, format_duration_ms, format_event_time, px, theme};
use briareus_core::pull_details::{pull_checks_parse, pull_commits_parse};

pub(super) fn pull_details_load(s: &mut PullScreen, cx: &Cx) {
    if store::supports("pull_checks") && s.req_checks.is_none() && s.checks.is_none() && s.checks_error.is_none() {
        let client = current_client();
        let mut args = pull_args(s);
        args.set_str("headSha", s.pr.get("headSha").str());
        s.req_checks = Some(store::call("pull_checks", args, 0, cx.deliver(move |s: &mut PullScreen, cx, req: Request| {
            s.req_checks = None;
            if same_client(&client) {
                s.checks = req.result.as_ref().filter(|_| req.ok).and_then(pull_checks_parse);
                s.checks_error = s.checks.is_none().then(|| req.error_or_unexpected());
                cx.relayout();
            }
        })));
    }
    if s.commits.is_none() && s.commits_error.is_none() {
        commits_load(s, cx, 1);
    }
}

pub(super) fn pull_details_reset(s: &mut PullScreen) {
    s.req_checks = None;
    s.checks = None;
    s.checks_error = None;
    s.req_commits = None;
    s.commits = None;
    s.commits_error = None;
}

pub(super) fn commits_more(s: &mut PullScreen, cx: &Cx) {
    if let Some(page) = s.commits.as_ref().and_then(|c| c.next_page) {
        commits_load(s, cx, page);
    }
}

fn commits_load(s: &mut PullScreen, cx: &Cx, page: i32) {
    if !store::supports("pull_commits") || s.req_commits.is_some() {
        return;
    }
    let mut args = pull_args(s);
    args.set_num("page", f64::from(page));
    if let Some(commits) = &s.commits {
        args.set_str("headSha", commits.head_sha.as_deref());
        args.set_str("baseSha", commits.base_sha.as_deref());
    } else {
        args.set_str("headSha", s.pr.get("headSha").str());
    }
    let client = current_client();
    s.commits_error = None;
    s.req_commits = Some(store::call("pull_commits", args, 0, cx.deliver(move |s: &mut PullScreen, cx, req: Request| {
        s.req_commits = None;
        if !same_client(&client) {
            return;
        }
        match req.result.as_ref().filter(|_| req.ok).and_then(pull_commits_parse) {
            Some(mut next) => {
                next.next_page = next.next_page.filter(|&n| n > page);
                if let Some(commits) = &mut s.commits {
                    commits.commits.append(&mut next.commits);
                    commits.next_page = next.next_page;
                } else {
                    s.commits = Some(next);
                }
            }
            None => s.commits_error = Some(req.error_or_unexpected()),
        }
        cx.relayout();
    })));
    cx.relayout();
}

pub(super) fn layout_check_details(s: &PullScreen, doc: &mut Doc, c: Col) {
    if !store::supports("pull_checks") {
        return;
    }
    if let Some(error) = &s.checks_error {
        doc.notice(c.x, c.w, error);
    }
    if s.req_checks.is_some() {
        doc.loading(c.x, c.w, Some("Loading checks…"));
    }
    let Some(checks) = &s.checks else { return };
    let t = theme();
    for warning in &checks.warnings {
        doc.notice(c.x, c.w, warning);
    }
    for check in &checks.checks {
        doc.space(px(6));
        doc.text(c.x, c.w, &check.name, FontId::FootnoteSemibold, t.ink, DT_WORDBREAK);
        let state = check.conclusion.as_deref().unwrap_or(&check.status).replace('_', " ");
        let details = match check.duration_seconds {
            Some(seconds) => format!("{state} · {}", format_duration_ms(seconds as f64 * 1000.0)),
            None => state,
        };
        doc.text(c.x, c.w, &details, FontId::Caption, if check.failed { t.danger } else { t.secondary }, DT_WORDBREAK);
        if let Some(url) = &check.url {
            doc.rich(c.x, c.w, &format!("[Details](<{url}>)"), FontId::Caption, t.accent);
        }
    }
}

pub(super) fn layout_commits(s: &PullScreen, doc: &mut Doc, c: Col) {
    if !store::supports("pull_commits") {
        return;
    }
    let t = theme();
    doc.space(px(16));
    doc.section(c.ix, c.iw, "Commits");
    if let Some(error) = &s.commits_error {
        doc.notice(c.ix, c.iw, error);
    }
    if let Some(page) = &s.commits {
        if page.commits.is_empty() {
            doc.text(c.ix, c.iw, "No commits reported", FontId::Footnote, t.secondary, DT_WORDBREAK);
        }
        for commit in &page.commits {
            doc.space(px(8));
            let subject = commit.message.lines().next().filter(|s| !s.is_empty()).unwrap_or("Commit");
            doc.text(c.ix, c.iw, subject, FontId::FootnoteSemibold, t.ink, DT_WORDBREAK);
            let author = match commit.date {
                Some(date) => format!("{} · {}", commit.author, format_event_time(date)),
                None => commit.author.clone(),
            };
            doc.text(c.ix, c.iw, &author, FontId::Caption, t.secondary, DT_WORDBREAK);
            let sha = commit.sha.get(..7).unwrap_or(&commit.sha);
            if let Some(url) = &commit.url {
                doc.rich(c.ix, c.iw, &format!("[`{sha}`](<{url}>)"), FontId::Caption, t.accent);
            } else {
                doc.text(c.ix, c.iw, sha, FontId::Caption, t.secondary, DT_WORDBREAK);
            }
        }
        if page.next_page.is_some() && s.req_commits.is_none() {
            doc.space(px(8));
            doc.button(c.ix, c.iw, "More commits", ButtonStyle::Bordered, ACT_MORE_COMMITS, 0, true);
        }
    }
    if s.req_commits.is_some() {
        doc.loading(c.ix, c.iw, Some("Loading commits…"));
    }
}
