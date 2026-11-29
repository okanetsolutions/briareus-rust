//! Port of app/screen_ci_view.c: the CI/CD screen's filters, figures and runs.

use super::internal::*;
use crate::doc::{ButtonSpec, ButtonStyle, Doc};
use crate::screens::Cx;
use crate::store;
use crate::theme::{DT_LEFT, DT_WORDBREAK, FontId, px, theme};
use briareus_core::ci::{ci_can_load_more, ci_filtered, ci_metric_text, ci_run_meta, ci_run_state, ci_stats_empty};
use briareus_core::json::Json;
use briareus_core::stats::{StatNumber, StatTile, stats_time};

fn nonempty(s: &Option<String>) -> Option<&str> {
    s.as_deref().filter(|s| !s.is_empty())
}

fn style(on: bool) -> ButtonStyle {
    if on { ButtonStyle::Prominent } else { ButtonStyle::Bordered }
}

fn filters(s: &CiScreen, doc: &mut Doc, w: i32) {
    let repo = format!("Project: {}", nonempty(&s.repo).unwrap_or("All"));
    let branch = format!("Branch: {}", nonempty(&s.branch).unwrap_or("All"));
    let spec = |text: &str, style: ButtonStyle, action: i32, arg: isize| ButtonSpec {
        glyph: '\0',
        text: text.to_string(),
        style,
        action,
        arg,
        enabled: true,
    };
    let buttons = [
        spec("7 days", style(s.days == 7), CI_DAYS, 7),
        spec("30 days", style(s.days == 30), CI_DAYS, 30),
        spec("90 days", style(s.days == 90), CI_DAYS, 90),
        spec("Checks", style(!s.statuses), CI_KIND, 0),
        spec("Legacy statuses", style(s.statuses), CI_KIND, 1),
        spec(&repo, ButtonStyle::Bordered, CI_REPO, 0),
        spec(&branch, ButtonStyle::Bordered, CI_BRANCH, 0),
    ];
    doc.button_row(0, w, &buttons);
}

fn metrics(doc: &mut Doc, m: &Json, x: i32, w: i32) {
    let text = format!(
        "{} total \u{b7} {} passed \u{b7} {} failed \u{b7} {} success \u{b7} {} avg",
        ci_metric_text(m, "total"),
        ci_metric_text(m, "succeeded"),
        ci_metric_text(m, "failed"),
        ci_metric_text(m, "successRate"),
        ci_metric_text(m, "avgDurationMs")
    );
    doc.text(x, w, &text, FontId::Footnote, theme().secondary, DT_LEFT | DT_WORDBREAK);
}

fn groups(doc: &mut Doc, rows: &Json, key: &str, title: &str, w: i32) {
    let t = theme();
    doc.section(0, w, title);
    if rows.count() == 0 {
        doc.text(0, w, "No observations in this window.", FontId::Footnote, t.muted, DT_LEFT | DT_WORDBREAK);
    }
    for row in rows.items() {
        let bx = doc.box_begin(0, w, px(10), t.raise, t.line, px(10));
        doc.text(px(10), w - px(20), row.get(key).str_or(""), FontId::Body, t.ink, DT_LEFT | DT_WORDBREAK);
        if let Some(app) = row.get("app").str_nonempty() {
            doc.text(px(10), w - px(20), app, FontId::Caption, t.muted, DT_LEFT | DT_WORDBREAK);
        }
        metrics(doc, row, px(10), w - px(20));
        doc.box_end(bx, px(10));
        doc.space(px(4));
    }
}

fn figures(s: &CiScreen, stats: &Json, doc: &mut Doc, w: i32) {
    if ci_stats_empty(stats) {
        let detail = if nonempty(&s.repo).is_some() { "Try a longer window or All projects." } else { "Try a longer window." };
        doc.empty_state(0, w, '\u{E9D9}', "No checks observed in this window.", Some(detail));
        if ci_filtered(s.days, s.statuses, s.repo.as_deref(), s.branch.as_deref()) {
            doc.button(0, 0, "Clear filters", ButtonStyle::Bordered, CI_CLEAR, 0, true);
        }
        return;
    }
    let totals = stats.get("totals");
    const KEYS: [&str; 5] = ["total", "successRate", "failed", "avgDurationMs", "pending"];
    const LABELS: [&str; 5] = ["Total", "Success rate", "Failed", "Average duration", "Pending"];
    let tiles: Vec<StatTile> = KEYS
        .iter()
        .zip(LABELS)
        .map(|(key, label)| StatTile { label: label.to_string(), value: ci_metric_text(totals, key), ..Default::default() })
        .collect();
    doc.stat_tiles(0, w, &tiles);
    groups(doc, stats.get("daily"), "day", "Daily observations \u{b7} UTC", w);
    groups(doc, stats.get("repositories"), "repo", "Repositories", w);
    groups(doc, stats.get("checks"), "name", "Checks", w);
}

fn channel_state(s: &CiScreen, doc: &mut Doc, w: i32, channel: usize) {
    if let Some(error) = &s.errors[channel] {
        doc.notice(0, w, error);
    }
    if s.retry[channel] > s.now() {
        let at = stats_time(StatNumber { value: s.retry[channel] * 1000.0, present: true });
        let text = format!("{} reads paused until {at}", if channel == 1 { "Run" } else { "Summary" });
        doc.text(0, w, &text, FontId::Caption, theme().muted, DT_LEFT | DT_WORDBREAK);
    }
}

/// C `ci_layout`.
pub(crate) fn layout(s: &mut CiScreen, _cx: &Cx, doc: &mut Doc) {
    let w = doc.width;
    let t = theme();
    s.action_first = s.action_next;
    doc.space(px(12));
    if !s.current() {
        doc.notice(0, w, "Reopen CI/CD on a connection with CI history access.");
        return;
    }
    filters(s, doc, w);
    doc.text(
        0,
        w,
        "Observed GitHub checks only, not a full backfill. Refresh starts a new window; background reads retain this window and its run pages. Durations are execution time, not billed minutes.",
        FontId::Caption,
        t.muted,
        DT_LEFT | DT_WORDBREAK,
    );
    channel_state(s, doc, w, 0);
    if s.reads[0].is_some() {
        doc.loading(0, w, Some("Loading CI figures\u{2026}"));
    }
    if let Some(stats) = &s.stats {
        figures(s, stats, doc, w);
    }
    doc.section(0, w, "Recent runs");
    if !store::supports("ci_runs") {
        doc.notice(0, w, "This connection does not offer run history.");
        return;
    }
    channel_state(s, doc, w, 1);
    let idle = s.reads[0].is_none() && s.reads[1].is_none() && s.retry[1] <= s.now();
    if s.retry_page() >= 0 {
        doc.button(0, 0, "Retry", ButtonStyle::Bordered, CI_RETRY, 0, idle);
    }
    if s.reads[1].is_some() {
        doc.loading(0, w, Some("Loading runs\u{2026}"));
    }
    let empty = Json::array();
    let runs = s.runs.as_ref().unwrap_or(&empty);
    if s.runs.is_some() && runs.count() == 0 {
        doc.text(0, w, "No runs observed in this window.", FontId::Body, t.muted, DT_LEFT | DT_WORDBREAK);
    }
    s.action_next += runs.count() as isize;
    for (i, r) in runs.items().iter().enumerate() {
        let title = format!("{} \u{b7} {}", ci_run_state(r), r.get("name").str_or(""));
        let meta = ci_run_meta(r);
        let bx = doc.box_begin(0, w, px(10), t.raise, t.line, px(10));
        doc.text(px(10), w - px(20), &title, FontId::Body, t.ink, DT_LEFT | DT_WORDBREAK);
        doc.text(px(10), w - px(20), &meta, FontId::Caption, t.secondary, DT_LEFT | DT_WORDBREAK);
        if r.get("url").str_nonempty().is_some() {
            doc.button(px(10), 0, "Open on GitHub", ButtonStyle::Bordered, CI_OPEN, s.action_first + i as isize, true);
        }
        doc.box_end(bx, px(10));
        doc.space(px(6));
    }
    if s.truncated || s.capped {
        doc.notice(0, w, "More observations exist. Narrow the window, project or branch to see them.");
    }
    if ci_can_load_more(s.runs_failed(), s.offset) {
        doc.button(0, 0, "Load more", ButtonStyle::Bordered, CI_MORE, 0, idle);
    }
}
