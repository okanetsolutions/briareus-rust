//! Port of tests/core_review_outcome_tests.c.

use briareus_core::Json;
use briareus_core::json::NULL;
use briareus_core::review_approvals::*;
use briareus_core::review_outcome::*;

// An answer with every part: an enforced outcome GitHub does not carry yet, a required security pass that did not run,
// pending approvals and rounds used to their limit.
const FULL: &str = concat!(
    r#"{"codeReviews":[],"reviewOutcome":{"outcome":"changes_required","stale":false,"ready":false,"enforced":true,"#,
    r#""reasons":[{"code":"approved_label_ignored","effect":"note","message":"Label ignored"},"#,
    r#"{"code":"fix_required","effect":"changes_required","message":"Fix the guard","findingId":4},"#,
    r#"{"code":"requirement_unmet","effect":"incomplete","message":"Security pass missing"}],"#,
    r#""status":{"published":false,"state":"failure"},"#,
    r#""security":{"policy":"required","result":"not_run","blocking":true,"reasons":[{"code":"security_not_run","effect":"incomplete","message":"Not run"}]},"#,
    r#""approvals":{"enabled":true,"result":"pending","tier":"high","required":2,"valid":1,"missing":1,"explanation":"Needs two people."}},"#,
    r#""reviewRounds":{"limit":3,"used":3,"remaining":0,"limitReached":true,"continuations":1}}"#
);

fn parse(text: &str) -> Json {
    Json::parse_str(text).expect("valid JSON")
}
fn state_of(answer: &str, source: ReviewOutcomeSource, previous: Option<&Json>) -> Option<Json> {
    review_outcome_state(&parse(answer), source, previous)
}
fn parse_text(state: &str) -> Option<ReviewOutcome> {
    review_outcome_parse(&parse(state))
}

#[test]
fn a_kept_review_outcome_follows_each_answer_and_drops() {
    let mut state = None;
    let mut o = None;
    review_outcome_keep(&mut state, &mut o, &parse(FULL), ReviewOutcomeSource::FromRead);
    let kept = o.as_ref().unwrap();
    assert_eq!(kept.outcome, ReviewOutcomeKind::ChangesRequired);
    assert_eq!(kept.rounds.used, 3);
    // An approval's answer without an outcome replaces only the approvals and keeps the rounds.
    let approved = parse(r#"{"approvals":{"enabled":true,"result":"satisfied","required":2,"valid":2}}"#);
    review_outcome_keep(&mut state, &mut o, &approved, ReviewOutcomeSource::FromApproval);
    let kept = o.as_ref().unwrap();
    assert_eq!(kept.approvals.result.as_deref(), Some("satisfied"));
    assert_eq!(kept.rounds.used, 3);
    assert_eq!(kept.outcome, ReviewOutcomeKind::ChangesRequired);
    // An answer without anything this client knows leaves no outcome.
    review_outcome_keep(&mut state, &mut o, &parse(r#"{"codeReviews":[]}"#), ReviewOutcomeSource::FromRead);
    assert!(o.is_none());
    assert!(state.is_none());
    review_outcome_keep(&mut state, &mut o, &parse(FULL), ReviewOutcomeSource::FromRead);
    review_outcome_drop(&mut state, &mut o);
    assert!(state.is_none() && o.is_none());
    review_outcome_drop(&mut state, &mut o);
}

#[test]
fn a_review_outcome_answer_reads_its_outcome_reasons_security_pass_approvals_and_rounds() {
    let state = state_of(FULL, ReviewOutcomeSource::FromRead, None).unwrap();
    let o = review_outcome_parse(&state).unwrap();
    assert_eq!(o.outcome, ReviewOutcomeKind::ChangesRequired);
    assert!(!o.stale && !o.ready && o.enforced && !o.published);
    assert_eq!(o.reasons.len(), 3);
    assert_eq!(o.reasons[0].code, "approved_label_ignored");
    assert_eq!(o.reasons[2].code, "requirement_unmet");
    assert!(o.security.present);
    assert_eq!(o.security.policy.as_deref(), Some("required"));
    assert_eq!(o.security.result.as_deref(), Some("not_run"));
    assert!(o.security.blocking);
    assert!(review_security_shown(&o.security));
    assert_eq!(o.security.reasons.len(), 1);
    assert!(review_approvals_shown(&o.approvals));
    assert_eq!((o.approvals.required, o.approvals.valid, o.approvals.missing), (2, 1, 1));
    assert_eq!(o.approvals.tier.as_deref(), Some("high"));
    assert_eq!(o.approvals.explanation.as_deref(), Some("Needs two people."));
    assert!(o.rounds.present);
    assert_eq!((o.rounds.limit, o.rounds.used), (3, 3));
    assert!(o.rounds.limit_reached);
    assert_eq!(o.rounds.continuations, 1);
    // The reasons that block come before the notes, each tone after its effect.
    let listed = review_reasons_listed(&o.reasons);
    assert_eq!(listed[0].code, "fix_required");
    assert_eq!(listed[1].code, "requirement_unmet");
    assert_eq!(listed[2].code, "approved_label_ignored");
    assert_eq!(review_reason_tone(listed[0]), ReviewTone::Danger);
    assert_eq!(review_reason_tone(listed[1]), ReviewTone::Warn);
    assert_eq!(review_reason_tone(listed[2]), ReviewTone::Muted);
    assert!(review_reason_is_note(listed[2]));
    assert_eq!(review_rounds_line(&o.rounds), "3 of 3 rounds \u{b7} 1 granted past the limit");
    assert_eq!(review_rounds_tone(&o.rounds), ReviewTone::Warn);
}

#[test]
fn every_review_outcome_has_its_own_tone_and_title() {
    assert_eq!(review_outcome_tone(ReviewOutcomeKind::Pending), ReviewTone::Running);
    assert_eq!(review_outcome_tone(ReviewOutcomeKind::Incomplete), ReviewTone::Warn);
    assert_eq!(review_outcome_tone(ReviewOutcomeKind::ChangesRequired), ReviewTone::Danger);
    assert_eq!(review_outcome_tone(ReviewOutcomeKind::Passed), ReviewTone::Ok);
    let o = parse_text(r#"{"reviewOutcome":{"outcome":"passed"}}"#).unwrap();
    assert_eq!(o.outcome, ReviewOutcomeKind::Passed);
    assert_eq!(review_outcome_title(o.outcome), "Passed");
}

#[test]
fn an_older_server_or_an_unknown_outcome_leaves_none() {
    assert!(state_of(r#"{"codeReviews":[]}"#, ReviewOutcomeSource::FromRead, None).is_none());
    assert!(review_outcome_parse(&NULL).is_none());
    assert!(parse_text(r#"{"reviewOutcome":{"outcome":"bogus"}}"#).is_none());
    assert!(parse_text(r#"{"reviewOutcome":[],"reviewRounds":{"used":1}}"#).is_none());
}

#[test]
fn a_verdict_save_replaces_the_outcome_and_keeps_the_rounds_a_read_replaces_both_other_saves_keep_both() {
    let before = state_of(FULL, ReviewOutcomeSource::FromRead, None).unwrap();
    let saved = state_of(
        r#"{"finding":{"id":4},"reviewOutcome":{"outcome":"passed","ready":true}}"#,
        ReviewOutcomeSource::FromVerdict,
        Some(&before),
    )
    .unwrap();
    let o = review_outcome_parse(&saved).unwrap();
    assert_eq!(o.outcome, ReviewOutcomeKind::Passed);
    assert!(o.ready);
    assert!(review_outcome_ready_note(&o).is_some());
    assert_eq!(o.rounds.used, 3);
    // A handling save answers neither: everything is kept.
    let kept = state_of(r#"{"review":{"id":1}}"#, ReviewOutcomeSource::FromOther, Some(&before)).unwrap();
    assert!(kept.equal(&before));
    assert!(review_outcome_state(&NULL, ReviewOutcomeSource::FromOther, None).is_none());
    // A verdict save the server could not compute an outcome for leaves none standing, and keeps the rounds.
    let uncomputed = state_of(r#"{"finding":{"id":4}}"#, ReviewOutcomeSource::FromVerdict, Some(&before)).unwrap();
    assert!(review_outcome_parse(&uncomputed).is_none());
    assert!(uncomputed["reviewRounds"].equal(&before["reviewRounds"]));
    // A read replaces both: what it lacks is gone.
    let reread = state_of(r#"{"reviewOutcome":{"outcome":"pending"}}"#, ReviewOutcomeSource::FromRead, Some(&before)).unwrap();
    assert!(!review_outcome_parse(&reread).unwrap().rounds.present);
}

#[test]
fn the_security_pass_approvals_rounds_and_notes_stay_hidden_when_nothing_is_asked() {
    let o = parse_text(concat!(
        r#"{"reviewOutcome":{"outcome":"passed","enforced":false,"stale":false,"security":{"policy":"off","result":"not_required"},"#,
        r#""approvals":{"enabled":false,"result":"not_required"}}}"#
    ))
    .unwrap();
    assert!(o.security.present);
    assert!(!review_security_shown(&o.security));
    assert!(!review_approvals_shown(&o.approvals));
    assert!(!o.rounds.present);
    assert!(review_outcome_status_note(&o).is_none());
    assert!(review_outcome_stale_note(&o).is_none());
    assert!(review_outcome_ready_note(&o).is_none());
    let o = parse_text(r#"{"reviewOutcome":{"outcome":"pending","stale":true,"enforced":true,"status":{"published":true}}}"#).unwrap();
    assert!(review_outcome_stale_note(&o).is_some());
    assert!(review_outcome_status_note(&o).is_none());
}

fn security(policy: &str, result: &str, blocking: bool) -> ReviewSecurity {
    ReviewSecurity {
        present: true,
        blocking,
        policy: Some(policy.into()),
        result: Some(result.into()),
        ..Default::default()
    }
}

#[test]
fn security_approval_and_round_tones_and_lines_tell_apart_what_they_read() {
    let results = ["passed", "failed", "incomplete", "not_run", "pending"];
    let tones = [ReviewTone::Ok, ReviewTone::Danger, ReviewTone::Warn, ReviewTone::Warn, ReviewTone::Running];
    for (r, t) in results.iter().zip(tones) {
        assert_eq!(review_security_tone(&security("advisory", r, false)), t, "{r}");
    }
    // A required pass reads apart from an advisory one with the same result, and a blocking one counts as required.
    assert_eq!(review_security_line(&security("required", "failed", false)), "Failed \u{b7} required");
    assert_eq!(review_security_line(&security("advisory", "failed", false)), "Failed \u{b7} advisory");
    assert_eq!(review_security_line(&security("advisory", "failed", true)), "Failed \u{b7} required");
    assert_eq!(review_security_line(&security("off", "failed", false)), "Failed \u{b7} off");
    let mut a = ReviewApprovals {
        present: true,
        enabled: true,
        result: Some("satisfied".into()),
        required: 2,
        valid: 1,
        ..Default::default()
    };
    assert_eq!(review_approvals_tone(&a), ReviewTone::Ok);
    assert_eq!(review_approvals_line(&a), "1 of 2 approvals");
    a.result = Some("pending".into());
    a.tier = Some("high".into());
    a.required = 1;
    assert_eq!(review_approvals_tone(&a), ReviewTone::Warn);
    assert_eq!(review_approvals_line(&a), "1 of 1 approval \u{b7} high risk");
    let mut r = ReviewRounds { present: true, used: 2, limit: 3, ..Default::default() };
    assert_eq!(review_rounds_tone(&r), ReviewTone::Muted);
    assert_eq!(review_rounds_line(&r), "2 of 3 rounds");
    r.limit = 0;
    assert_eq!(review_rounds_line(&r), "2 rounds");
    r.used = 1;
    assert_eq!(review_rounds_line(&r), "1 round");
    assert!(parse_text(r#"{"reviewOutcome":null,"reviewRounds":{"limit":3}}"#).is_none());
    let o = parse_text(r#"{"reviewOutcome":{"outcome":"pending"},"reviewRounds":{"limit":3}}"#).unwrap();
    assert!(!o.rounds.present);
}

#[test]
fn a_reason_without_effect_or_message_is_a_note_that_still_says_something() {
    let o = parse_text(concat!(
        r#"{"reviewOutcome":{"outcome":"incomplete","reasons":[{"code":"label_check_failed"},{"effect":"pending"},"#,
        r#"{"code":"head_moved","effect":"pending","message":"Moved"}]}}"#
    ))
    .unwrap();
    assert_eq!(o.reasons.len(), 2);
    assert_eq!(o.reasons[0].code, "label_check_failed");
    assert!(review_reason_is_note(&o.reasons[0]));
    assert_eq!(o.reasons[0].message, "label check failed");
    assert_eq!(o.reasons[1].message, "Moved");
    assert_eq!(review_reason_tone(&o.reasons[1]), ReviewTone::Running);
}

#[test]
fn the_stale_and_status_notes_follow_the_rounds_and_the_status_write() {
    let open = parse_text(r#"{"reviewOutcome":{"outcome":"pending","stale":true},"reviewRounds":{"used":1,"limit":3}}"#).unwrap();
    let spent = parse_text(
        r#"{"reviewOutcome":{"outcome":"incomplete","stale":true},"reviewRounds":{"used":3,"limit":3,"limitReached":true}}"#,
    )
    .unwrap();
    assert!(review_outcome_stale_note(&open).is_some() && review_outcome_stale_note(&spent).is_some());
    assert_ne!(review_outcome_stale_note(&open), review_outcome_stale_note(&spent));
    // An unpublished status: not yet, retried after a refusal, or refused for good, each with GitHub's reason.
    let states = [
        r#"{"reviewOutcome":{"outcome":"passed","enforced":true,"status":{"published":false}}}"#,
        r#"{"reviewOutcome":{"outcome":"passed","enforced":true,"status":{"published":false,"error":"Resource not accessible","retryAt":"2026-11-12T15:00:00Z"}}}"#,
        r#"{"reviewOutcome":{"outcome":"passed","enforced":true,"status":{"published":false,"error":"Resource not accessible","retryAt":null}}}"#,
    ];
    let mut notes = Vec::new();
    for (i, s) in states.iter().enumerate() {
        let o = parse_text(s).unwrap();
        assert_eq!(o.status_error.is_some(), i > 0);
        assert_eq!(o.status_retried, i == 1);
        let note = review_outcome_status_note(&o).unwrap();
        if i > 0 {
            assert!(note.contains("Resource not accessible"));
        }
        notes.push(note);
    }
    assert!(notes[0] != notes[1] && notes[1] != notes[2] && notes[0] != notes[2]);
}

#[test]
fn a_security_pass_reads_its_policy_as_sent_or_off_and_its_own_reasons() {
    let o = parse_text(concat!(
        r#"{"reviewOutcome":{"outcome":"passed","security":{"result":"failed","reasons":[{"code":"n","effect":"note","message":"N"},"#,
        r#"{"code":"f","effect":"failed","message":"F"}]}}}"#
    ))
    .unwrap();
    // A policy left out reads as off.
    assert_eq!(o.security.policy.as_deref(), Some("off"));
    let listed = review_reasons_listed(&o.security.reasons);
    assert_eq!(listed[0].code, "f");
    assert_eq!(listed[1].code, "n");
    assert_eq!(review_reason_tone(listed[0]), ReviewTone::Danger);
    // A security pass or approvals without a result are not read.
    let o = parse_text(r#"{"reviewOutcome":{"outcome":"passed","security":{"policy":"required"},"approvals":{"enabled":true}}}"#)
        .unwrap();
    assert!(!o.security.present && !o.approvals.present);
    assert!(!review_security_shown(&o.security));
    assert!(!review_approvals_shown(&o.approvals));
}
