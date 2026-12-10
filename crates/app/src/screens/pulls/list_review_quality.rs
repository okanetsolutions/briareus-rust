//! The project's review quality summary in its Review List tab.

use super::internal::{PullsScreen, TAB_REVIEW};
use super::pull_loading::{current_client, same_client};
use crate::doc::Doc;
use crate::screens::Cx;
use crate::store::{self, Request};
use crate::theme::{DT_WORDBREAK, FontId, format_cost, format_duration_ms, px, theme};
use briareus_core::json::Json;
use briareus_core::review_quality::review_quality_parse;

pub(super) fn review_quality_load(s: &mut PullsScreen, cx: &Cx) {
    if s.tab != TAB_REVIEW || !store::supports("review_quality") || s.req_review_quality.is_some()
        || s.review_quality.is_some() || s.review_quality_error.is_some()
    {
        return;
    }
    let client = current_client();
    let mut args = Json::object();
    args.set_str("repo", Some(&s.project.repo));
    s.req_review_quality = Some(store::call("review_quality", args, 0, cx.deliver(move |s: &mut PullsScreen, cx, req: Request| {
        s.req_review_quality = None;
        if same_client(&client) {
            s.review_quality = req.result.as_ref().filter(|_| req.ok).and_then(review_quality_parse);
            s.review_quality_error = s.review_quality.is_none().then(|| req.error_or_unexpected());
            cx.relayout();
        }
    })));
}

pub(super) fn review_quality_layout(s: &PullsScreen, doc: &mut Doc, w: i32) {
    if !store::supports("review_quality") {
        return;
    }
    doc.section(0, w, "Review quality");
    if let Some(error) = &s.review_quality_error {
        doc.notice(0, w, error);
    } else if let Some(q) = &s.review_quality {
        let t = theme();
        let since = q.since.split('T').next().unwrap_or(&q.since);
        let until = q.until.split('T').next().unwrap_or(&q.until);
        let [fix, optional, dismiss] = q.verdicts;
        let [one, two, three, four] = q.rounds;
        let [adopted, suppressed, revisit] = q.repeats;
        let estimated = if q.cost_estimated { " (partly estimated)" } else { "" };
        let verdict_wait = q.verdict_wait_ms.map_or_else(|| "—".into(), format_duration_ms);
        let approval_wait = q.approval_wait_ms.map_or_else(|| "—".into(), format_duration_ms);
        for line in [
            format!("{since} to {until} · {} reviews", q.reviews),
            format!("{} claims · {fix} fix · {optional} optional · {dismiss} dismissed · {} unruled", q.claims, q.unruled),
            format!("Pull requests by round count · 1 round: {one} · 2: {two} · 3: {three} · 4+: {four}"),
            format!("{} findings · {adopted} adopted · {suppressed} suppressed · {revisit} revisited", q.findings),
            format!("Review cost {}{estimated}", format_cost(q.cost_usd)),
            format!("Median wait · Verdict {verdict_wait} · Approval {approval_wait} · {} awaiting approval", q.waiting_for_approval),
        ] {
            doc.text(0, w, &line, FontId::Footnote, t.ink, DT_WORDBREAK);
        }
        for caveat in &q.caveats {
            doc.text(0, w, caveat, FontId::Caption, t.secondary, DT_WORDBREAK);
        }
    } else if s.req_review_quality.is_some() {
        doc.loading(0, w, Some("Loading review quality…"));
    }
    doc.space(px(16));
}
