//! Port of tests/core_review_approvals_tests.c.

use briareus_core::Json;
use briareus_core::review_approvals::*;
use briareus_core::review_outcome::*;

// A high-risk requirement waiting on one more person: user 7's approval counts, user 8's approved an earlier head, user
// 7's earlier one was withdrawn, and one read from GitHub does not count.
const REQUIREMENT: &str = concat!(
    r#"{"enabled":true,"result":"pending","headSha":"abcdef1234567","baseRef":"main","tier":"high","#,
    r#""required":2,"valid":1,"missing":1,"reviewCurrent":true,"explanation":"High risk needs two people.","#,
    r#""risk":{"tier":"high","reasons":[{"code":"sensitive_path","tier":"high","message":"migrations/** matched 2 files"},{"code":"size_lines"},{"tier":"low"}]},"#,
    r#""reasons":[{"code":"github_approvals_unread","effect":"note","message":"GitHub unread"},{"code":"approvals_missing","effect":"pending","message":"One more"}],"#,
    r#""approvals":["#,
    r#"{"id":1,"source":"briareus","by":{"userId":7,"name":"Ada"},"headSha":"0000000aaaa","withdrawnAt":"2026-11-12T10:00:00Z","withdrawNote":"Too early","counted":false,"reason":"withdrawn"},"#,
    r#"{"id":2,"source":"briareus","by":{"userId":7,"name":"Ada"},"headSha":"abcdef1234567","at":"2026-11-13T09:00:00Z","note":"Looked at it","counted":true},"#,
    r#"{"id":3,"source":"briareus","by":{"userId":8,"name":"Lin"},"headSha":"1111111bbbb","counted":false,"reason":"head_moved","message":"Lin approved another head"},"#,
    r#"{"id":4,"source":"github","by":{"userId":null,"githubLogin":"octo"},"headSha":"abcdef1234567","counted":false,"reason":"github_not_accepted"},"#,
    r#"{"source":"briareus","headSha":"x"}]}"#
);

fn parse_requirement(text: &str) -> ReviewApprovals {
    review_approvals_parse(&Json::parse_str(text).unwrap())
}

#[test]
fn pull_approvals_reads_the_requirement_from_the_get_envelope() {
    let answer = Json::parse_str(&format!(r#"{{"approvals":{REQUIREMENT},"reviewOutcome":{{"outcome":"passed"}}}}"#)).unwrap();
    assert_eq!(pull_approvals_parse(&answer), Some(parse_requirement(REQUIREMENT)));
    let disabled = Json::parse_str(r#"{"approvals":{"result":"not_required","enabled":false}}"#).unwrap();
    let requirement = pull_approvals_parse(&disabled).unwrap();
    assert!(!requirement.enabled);
    assert_eq!(requirement.result.as_deref(), Some("not_required"));
    assert!(pull_approvals_parse(&Json::object()).is_none());
}

#[test]
fn an_approval_requirement_reads_its_risk_reasons_and_every_approval_on_record() {
    let a = parse_requirement(REQUIREMENT);
    assert!(a.present && a.enabled && a.review_current);
    assert_eq!(a.head_sha.as_deref(), Some("abcdef1234567"));
    assert_eq!(a.tier.as_deref(), Some("high"));
    assert_eq!((a.required, a.valid, a.missing), (2, 1, 1));
    // What set the tier, each with a message; an entry without a code is skipped.
    assert_eq!(a.risk.len(), 2);
    assert_eq!(a.risk[0].tier.as_deref(), Some("high"));
    assert_eq!(a.risk[0].message, "migrations/** matched 2 files");
    assert_eq!(a.risk[1].tier, None);
    assert_eq!(a.risk[1].message, "size lines");
    // Why it stands as it does: what it waits on first, the notes after.
    assert_eq!(a.reasons.len(), 2);
    let listed = review_reasons_listed(&a.reasons);
    assert_eq!(listed[0].code, "approvals_missing");
    assert_eq!(listed[1].code, "github_approvals_unread");
    // Every approval with an id, oldest first.
    assert_eq!(a.items.len(), 4);
    let (withdrawn, counts, moved, github) = (&a.items[0], &a.items[1], &a.items[2], &a.items[3]);
    assert!(withdrawn.withdrawn);
    assert_eq!(withdrawn.withdraw_note.as_deref(), Some("Too early"));
    assert!(!withdrawn.counted);
    assert!(counts.counted);
    assert_eq!(counts.user_id, 7);
    assert_eq!(counts.note.as_deref(), Some("Looked at it"));
    assert_eq!(counts.at.as_deref(), Some("2026-11-13T09:00:00Z"));
    assert!(github.from_github);
    assert_eq!(github.user_id, 0);
    assert_eq!(github.github_login.as_deref(), Some("octo"));
    assert_eq!(review_approval_who(counts), "Ada");
    assert_eq!(review_approval_who(github), "@octo");
    assert_eq!(review_approval_state(counts), "Counts");
    assert_eq!(review_approval_state(withdrawn), "Withdrawn");
    assert_eq!(review_approval_state(moved), "Lin approved another head");
    assert_eq!(review_approval_state(github), "github not accepted");
    assert_eq!(review_approval_tone(counts), ReviewTone::Ok);
    assert_eq!(review_approval_tone(moved), ReviewTone::Muted);
    assert_eq!(review_approval_detail(counts), "abcdef1");
    assert_eq!(review_approval_detail(github), "on GitHub \u{b7} abcdef1");
    assert!(std::ptr::eq(review_approvals_find(&a, 3).unwrap(), moved));
    assert!(review_approvals_find(&a, 99).is_none());
    // review_approvals_find(NULL) and review_approvals_free have no counterpart.
    assert!(review_approvals_shown(&a));
    assert_eq!(review_approvals_line(&a), "1 of 2 approvals \u{b7} high risk");
}

#[test]
fn approve_waits_for_a_reviewed_head_and_is_offered_until_the_persons_approval_counts() {
    let mut a = parse_requirement(REQUIREMENT);
    // User 7's approval already counts for the head; user 8's and an unknown user's would not.
    assert!(!review_approvals_can_approve(&a, 7));
    assert!(review_approvals_can_approve(&a, 8));
    assert!(review_approvals_can_approve(&a, 0));
    assert_eq!(
        review_approvals_approve_consequence(&a),
        "Your approval counts for abcdef1 only, and stops counting once the pull request moves on."
    );
    // Nothing is offered while no ended review covers the head, without a head, or when nothing is asked.
    a.review_current = false;
    assert!(!review_approvals_can_approve(&a, 8));
    a.review_current = true;
    let head = a.head_sha.take();
    assert!(!review_approvals_can_approve(&a, 8));
    a.head_sha = head;
    let result = a.result.replace("not_required".into());
    assert!(!review_approvals_can_approve(&a, 8));
    a.result = result;
    a.enabled = false;
    assert!(!review_approvals_can_approve(&a, 8));
}

#[test]
fn only_an_approver_withdraws_their_own_approval_recorded_in_briareus() {
    let a = parse_requirement(REQUIREMENT);
    let (withdrawn, counts, moved, github) = (&a.items[0], &a.items[1], &a.items[2], &a.items[3]);
    assert!(review_approval_can_withdraw(counts, 7));
    assert!(!review_approval_can_withdraw(counts, 8));
    // Without the token's user every approval recorded here is offered; the server refuses another person's.
    assert!(review_approval_can_withdraw(moved, 0));
    assert!(!review_approval_can_withdraw(withdrawn, 7));
    assert!(!review_approval_can_withdraw(github, 0));
    assert!(!review_approval_withdraw_consequence().is_empty());
}

#[test]
fn the_approvals_line_and_tone_say_when_a_lower_tier_needs_none() {
    // A push lowered the tier: nothing is asked, but the approvals on record keep the block shown.
    let a = parse_requirement(concat!(
        r#"{"enabled":true,"result":"not_required","tier":"low","required":0,"reviewCurrent":true,"headSha":"abc","#,
        r#""approvals":[{"id":2,"source":"briareus","by":{"userId":7},"headSha":"old","counted":false,"reason":"head_moved"}]}"#
    ));
    assert!(review_approvals_shown(&a));
    assert_eq!(review_approvals_line(&a), "None needed \u{b7} low risk");
    assert_eq!(review_approvals_tone(&a), ReviewTone::Muted);
    assert!(!review_approvals_can_approve(&a, 7));
    let a = parse_requirement(r#"{"enabled":true,"result":"not_required","approvals":[]}"#);
    assert!(!review_approvals_shown(&a));
    assert_eq!(review_approvals_line(&a), "None needed");
    let a = parse_requirement(r#"{"enabled":true}"#);
    assert!(!a.present);
    assert!(!review_approvals_shown(&a));
    assert!(!parse_requirement("[]").present);
}

#[test]
fn approval_write_bodies_trim_the_note_and_name_the_reviewed_head() {
    let body = review_approval_approve_args("o/r", 12, "abcdef1234567", Some("  Looked at it \n"));
    assert_eq!(body.serialize(false), r#"{"repo":"o/r","pr":12,"note":"Looked at it","headSha":"abcdef1234567"}"#);
    let body = review_approval_withdraw_args("o/r", 12, 5, Some(" \t"));
    assert_eq!(body.serialize(false), r#"{"repo":"o/r","pr":12,"approvalId":5}"#);
    assert_eq!(review_approval_withdraw_args("o/r", 12, 5, None).count(), 3);
    assert!(review_approval_rereads(Some("head_moved")));
    assert!(review_approval_rereads(Some("review_not_current")));
    assert!(review_approval_rereads(Some("review_running")));
    assert!(!review_approval_rereads(Some("own_change")));
    assert!(!review_approval_rereads(None));
    assert_eq!(REVIEW_APPROVAL_NOTE_LIMIT, 2000);
}

fn state_of(answer: &str, source: ReviewOutcomeSource, previous: Option<&Json>) -> Option<Json> {
    review_outcome_state(&Json::parse_str(answer).unwrap(), source, previous)
}

#[test]
fn an_approval_answer_replaces_the_outcome_or_only_its_approvals_and_keeps_the_rounds() {
    let before = state_of(
        concat!(
            r#"{"reviewOutcome":{"outcome":"passed","approvals":{"enabled":true,"result":"pending","required":1}},"#,
            r#""reviewRounds":{"used":2,"limit":3}}"#
        ),
        ReviewOutcomeSource::FromRead,
        None,
    )
    .unwrap();
    // With an outcome, it replaces the kept one; the rounds stay.
    let after = state_of(
        r#"{"approval":{"id":9},"reviewOutcome":{"outcome":"passed","ready":true,"approvals":{"enabled":true,"result":"satisfied","required":1,"valid":1}}}"#,
        ReviewOutcomeSource::FromApproval,
        Some(&before),
    )
    .unwrap();
    let o = review_outcome_parse(&after).unwrap();
    assert!(o.ready);
    assert_eq!(o.approvals.result.as_deref(), Some("satisfied"));
    assert_eq!(o.rounds.used, 2);
    // Without one, only its requirement replaces the kept outcome's approvals.
    let after = state_of(
        r#"{"approval":{"id":9},"approvals":{"enabled":true,"result":"satisfied","required":1,"valid":1}}"#,
        ReviewOutcomeSource::FromApproval,
        Some(&before),
    )
    .unwrap();
    let o = review_outcome_parse(&after).unwrap();
    assert!(!o.ready);
    assert_eq!(o.outcome, ReviewOutcomeKind::Passed);
    assert_eq!(o.approvals.result.as_deref(), Some("satisfied"));
    assert_eq!(o.approvals.valid, 1);
    assert_eq!(o.rounds.limit, 3);
    // With neither, everything is kept; nothing kept and nothing answered leaves nothing.
    let after = state_of(r#"{"approval":{"id":9}}"#, ReviewOutcomeSource::FromApproval, Some(&before)).unwrap();
    assert!(after.equal(&before));
    assert!(state_of(r#"{"approvals":{"result":"satisfied"}}"#, ReviewOutcomeSource::FromApproval, None).is_none());
}
