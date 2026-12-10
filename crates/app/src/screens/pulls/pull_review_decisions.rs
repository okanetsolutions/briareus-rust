//! The stored verdicts on the pull request's claims.

use super::internal::*;
use super::pull_loading::pull_args;
use super::pull_review_writes::{review_decision_save, reviews_writing};
use super::pull_reviews::reviews_current;
use crate::doc::{ButtonSpec, ButtonStyle, Doc};
use crate::screens::Cx;
use crate::store::{self, Request};
use crate::theme::{DT_WORDBREAK, FontId, px, theme};
use briareus_core::code_reviews::{
    CODE_REVIEW_VERDICT_CHOICES, CODE_REVIEW_VERIFICATION_CHOICES, CodeReviewDecision,
    code_review_decisions_parse, code_review_verdict_title, code_review_verification_title,
};

pub(super) fn review_decisions_load(s: &mut PullScreen, cx: &Cx, refresh: bool) {
    let r = &s.reviews;
    if !store::supports("code_review_decisions") || r.req_decisions.is_some()
        || (!refresh && (r.decisions.is_some() || r.decisions_error.is_some()))
    {
        return;
    }
    let args = pull_args(s);
    s.reviews.req_decisions = Some(store::call("code_review_decisions", args, 0, cx.deliver(|s: &mut PullScreen, cx, req: Request| {
        s.reviews.req_decisions = None;
        if !reviews_current(s, &req) || !store::supports("code_review_decisions") {
            return;
        }
        if let Some(rows) = req.result.as_ref().filter(|_| req.ok).and_then(code_review_decisions_parse) {
            s.reviews.decisions = Some(rows);
            if s.reviews.decision_edit.is_none() {
                s.reviews.decisions_error = None;
            }
        } else {
            s.reviews.decisions_error = Some(req.error_or_unexpected());
        }
        cx.relayout();
    })));
}

pub(super) fn review_decision_can_edit(row: &CodeReviewDecision) -> bool {
    row.superseded_by.is_none() && store::supports("code_review_decisions")
        && store::supports("update_code_review_decision") && store::can_manage()
}

pub(super) fn review_decisions_layout(r: &PullReviews, doc: &mut Doc, c: Col) {
    if !store::supports("code_review_decisions") {
        return;
    }
    let t = theme();
    doc.space(px(12));
    doc.section(c.ix, c.iw, "Review decisions");
    if let Some(error) = &r.decisions_error {
        doc.notice(c.ix, c.iw, error);
    }
    let Some(rows) = &r.decisions else {
        if r.req_decisions.is_some() {
            doc.loading(c.ix, c.iw, Some("Loading review decisions…"));
        }
        return;
    };
    if rows.is_empty() {
        doc.text(c.ix, c.iw, "No review decisions recorded", FontId::Footnote, t.secondary, DT_WORDBREAK);
    }
    let enabled = !reviews_writing(r);
    for row in rows {
        doc.space(px(8));
        let title = row.title.as_deref().unwrap_or(&row.finding_ref);
        doc.text(c.ix, c.iw, title, FontId::FootnoteSemibold, t.ink, DT_WORDBREAK);
        if let Some(path) = &row.file_path {
            let location = row.line.map_or_else(|| path.clone(), |line| format!("{path}:{line}"));
            doc.text(c.ix, c.iw, &location, FontId::Caption, t.secondary, DT_WORDBREAK);
        }
        let verdict = code_review_verdict_title(row.verdict.as_deref());
        let status = row.verification.as_deref().map_or(verdict.to_string(), |verification| {
            format!("{verdict} · {}", code_review_verification_title(Some(verification)))
        });
        doc.text(c.ix, c.iw, &status, FontId::Caption, t.secondary, DT_WORDBREAK);
        if let Some(rationale) = &row.rationale {
            doc.text(c.ix, c.iw, rationale, FontId::Footnote, t.secondary, DT_WORDBREAK);
        }
        if !review_decision_can_edit(row) {
            continue;
        }
        if let Some((id, verdict, verification)) = r.decision_edit.filter(|edit| edit.0 == row.id) {
            let verdicts = CODE_REVIEW_VERDICT_CHOICES[..3].iter().map(|&v| code_review_verdict_title(v)).collect::<Vec<_>>();
            let evidence = CODE_REVIEW_VERIFICATION_CHOICES.map(code_review_verification_title);
            let verdict_value = verdict.and_then(|i| CODE_REVIEW_VERDICT_CHOICES[i]);
            let verification_value = CODE_REVIEW_VERIFICATION_CHOICES[verification];
            doc.space(px(4));
            doc.segments(c.ix, c.iw, &verdicts, verdict, ACT_REVIEW_DECISION_VERDICT, 0, enabled);
            doc.space(px(4));
            doc.text(c.ix, c.iw, "Verification", FontId::Caption, t.secondary, DT_WORDBREAK);
            doc.segments(c.ix, c.iw, &evidence, Some(verification), ACT_REVIEW_DECISION_VERIFICATION, 0, enabled);
            let can_save = enabled && match verdict_value {
                Some("dismiss") => verification_value == Some("confirmed"),
                Some("optional") => verification_value.is_some(),
                Some("fix") => true,
                _ => false,
            };
            doc.space(px(6));
            doc.button_row(c.ix, c.iw, &[
                ButtonSpec { glyph: '\0', text: "Continue".into(), style: ButtonStyle::Prominent, action: ACT_REVIEW_DECISION_SAVE, arg: id as isize, enabled: can_save },
                ButtonSpec { glyph: '\0', text: "Cancel".into(), style: ButtonStyle::Plain, action: ACT_REVIEW_DECISION_CANCEL, arg: 0, enabled },
            ]);
        } else {
            doc.space(px(4));
            doc.button(c.ix, c.iw, "Change verdict", ButtonStyle::Bordered, ACT_REVIEW_DECISION_EDIT, row.id as isize, enabled);
        }
    }
}

pub(super) fn review_decision_action(s: &mut PullScreen, cx: &Cx, action: i32, arg: isize) {
    if s.tab != PR_TAB_CODE_REVIEWS || s.reviews.open || reviews_writing(&s.reviews)
        || !store::supports("code_review_decisions") || !store::supports("update_code_review_decision") || !store::can_manage()
    {
        return;
    }
    let r = &mut s.reviews;
    match action {
        ACT_REVIEW_DECISION_EDIT => {
            let Some(row) = r.decisions.as_ref().and_then(|rows| rows.iter().find(|row| row.id == arg as i64)) else { return };
            if !review_decision_can_edit(row) {
                return;
            }
            let verdict = CODE_REVIEW_VERDICT_CHOICES[..3].iter().position(|&v| v == row.verdict.as_deref());
            let verification = CODE_REVIEW_VERIFICATION_CHOICES.iter().position(|&v| v == row.verification.as_deref()).unwrap_or(2);
            r.decision_edit = Some((row.id, verdict, verification));
            r.decisions_error = None;
        }
        ACT_REVIEW_DECISION_CANCEL => r.decision_edit = None,
        ACT_REVIEW_DECISION_VERDICT if (0..3).contains(&arg) => {
            if let Some((_, verdict, _)) = &mut r.decision_edit {
                *verdict = Some(arg as usize);
            }
        }
        ACT_REVIEW_DECISION_VERIFICATION if (0..3).contains(&arg) => {
            if let Some((_, _, verification)) = &mut r.decision_edit {
                *verification = arg as usize;
            }
        }
        ACT_REVIEW_DECISION_SAVE => review_decision_save(s, cx, arg as i64),
        _ => {}
    }
    cx.relayout();
}
