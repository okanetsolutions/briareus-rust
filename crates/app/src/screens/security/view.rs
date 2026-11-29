//! Port of app/screen_security_view.c: the Security screen's page. How far the scan got, the pull requests counted per
//! result, then each pull request worst first with its result, why, and how its findings stand. One whose project
//! asks for no security pass is only counted.

use super::internal::{SECURITY_OPEN, SECURITY_PULL_LIMIT, SecurityPull, SecurityScreen};
use crate::doc::Doc;
use crate::screens::Cx;
use crate::theme::{Color, DT_WORDBREAK, FontId, px, theme};
use briareus_core::review_outcome::{
    ReviewSecurity, ReviewTone, review_reason_is_note, review_reason_tone, review_security_line, review_security_tone,
};
use briareus_core::review_security::{
    SECURITY_RANKS, SecurityRank, review_security_findings_line, review_security_rank, review_security_risk_note,
    review_security_summary,
};

// TODO(wave3): review_outcome_card (`review_tone_color`).
fn review_tone_color(tone: ReviewTone) -> Color {
    let t = theme();
    match tone {
        ReviewTone::Running => t.accent,
        ReviewTone::Ok => t.ok,
        ReviewTone::Warn => t.warn,
        ReviewTone::Danger => t.danger,
        ReviewTone::Muted => t.secondary,
    }
}

fn security_of(p: &SecurityPull) -> Option<&ReviewSecurity> {
    p.outcome.as_ref().map(|o| &o.security).filter(|s| s.present)
}

fn rank(p: &SecurityPull) -> SecurityRank {
    review_security_rank(security_of(p))
}

/// C `progress`.
fn progress(s: &SecurityScreen, doc: &mut Doc, w: i32) {
    if let Some(error) = &s.error {
        doc.notice(0, w, error);
        return;
    }
    if let Some(skipped) = &s.skipped {
        doc.notice(0, w, &format!("The pull requests of {skipped} could not be read. Refresh to try again."));
    }
    if s.capped {
        let text = format!("Showing the first {SECURITY_PULL_LIMIT} open pull requests.");
        doc.text(0, w, &text, FontId::Caption, theme().muted, DT_WORDBREAK);
    }
    if s.done() {
        return;
    }
    let text = if s.next_project < s.projects.len() || s.projects.is_empty() {
        "Listing open pull requests\u{2026}".to_string()
    } else {
        format!("Reading the security review of {} of {} pull requests\u{2026}", s.read_count() + 1, s.pulls.len())
    };
    doc.loading(0, w, Some(&text));
}

/// C `row`.
fn row(s: &SecurityScreen, doc: &mut Doc, w: i32, index: usize) {
    let t = theme();
    let p = &s.pulls[index];
    let pad = px(12);
    let b = doc.box_begin(0, w, pad, t.raise, t.line, px(10));
    let title = format!("{} #{} \u{00B7} {}", p.project.repo, p.number, p.title);
    doc.text(pad, w - 2 * pad, &title, FontId::Body, t.ink, DT_WORDBREAK);
    match security_of(p) {
        _ if !p.read => {
            doc.text(pad, w - 2 * pad, "Not read yet", FontId::Caption, t.muted, DT_WORDBREAK);
        }
        None => {
            let text = p.error.as_deref().unwrap_or("No review outcome from this server.");
            doc.text(pad, w - 2 * pad, text, FontId::Caption, t.muted, DT_WORDBREAK);
        }
        Some(sec) => {
            let line = review_security_line(sec);
            let tone = review_tone_color(review_security_tone(sec));
            doc.text(pad, w - 2 * pad, &line, FontId::FootnoteSemibold, tone, DT_WORDBREAK);
            if let Some(findings) = review_security_findings_line(sec) {
                doc.text(pad, w - 2 * pad, &findings, FontId::Footnote, t.ink, DT_WORDBREAK);
            }
            if let Some(risk) = review_security_risk_note(sec) {
                doc.text(pad, w - 2 * pad, &risk, FontId::Caption, t.muted, DT_WORDBREAK);
            }
            // The first reason that holds it back, in the server's words.
            if let Some(reason) = sec.reasons.iter().find(|r| !review_reason_is_note(r)) {
                let color = review_tone_color(review_reason_tone(reason));
                doc.text(pad, w - 2 * pad, &reason.message, FontId::Caption, color, DT_WORDBREAK);
            }
        }
    }
    doc.box_end(b, pad);
    doc.box_action(b, SECURITY_OPEN, (((s.generation & 0xFFFF) << 16) as isize) | index as isize);
    doc.space(px(8));
}

/// C `security_layout`.
pub(super) fn layout(s: &mut SecurityScreen, _cx: &Cx, doc: &mut Doc) {
    let t = theme();
    let w = doc.width;
    doc.space(px(12));
    if !s.current() {
        doc.notice(0, w, "Reopen Security on a connection whose server lists pull requests and their code review rounds.");
        return;
    }
    progress(s, doc, w);
    let mut counts = [0usize; SECURITY_RANKS];
    for p in s.pulls.iter().filter(|p| p.read) {
        counts[rank(p) as usize] += 1;
    }
    // Worst first; within a rank, by repository and number.
    let mut order: Vec<usize> = (0..s.pulls.len()).collect();
    order.sort_by(|&a, &b| {
        let (x, y) = (&s.pulls[a], &s.pulls[b]);
        rank(x).cmp(&rank(y)).then_with(|| x.project.repo.cmp(&y.project.repo)).then(x.number.cmp(&y.number))
    });
    if s.read_count() > 0 {
        let summary = review_security_summary(&counts);
        doc.text(0, w, &summary, FontId::SubheadlineSemibold, t.ink, DT_WORDBREAK);
        doc.space(px(12));
    } else if s.done() && s.skipped.is_none() {
        doc.empty_state(
            0,
            w,
            '\u{E73E}',
            "No open pull requests",
            Some("Your projects have no open pull request to review."),
        );
    }
    let mut shown = 0;
    for &i in &order {
        let p = &s.pulls[i];
        if p.read && rank(p) == SecurityRank::Off && p.error.is_none() {
            continue;
        }
        row(s, doc, w, i);
        shown += 1;
    }
    if s.done() && !s.pulls.is_empty() && shown == 0 {
        doc.text(
            0,
            w,
            "None of these projects asks for a security review. Turn it on in a project's settings, Code review tab.",
            FontId::Footnote,
            t.muted,
            DT_WORDBREAK,
        );
    }
}
