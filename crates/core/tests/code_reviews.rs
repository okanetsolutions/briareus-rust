//! Port of tests/core_code_reviews_tests.c.

mod c_header;

use briareus_core::Json;
use briareus_core::code_reviews::*;
use briareus_core::json::NULL;

fn parse(text: &str) -> Json {
    Json::parse_str(text).expect("valid JSON")
}
fn fixture() -> Json {
    parse(&c_header::macro_text(c_header::CODE_REVIEWS_H, "CODE_REVIEWS_FIXTURE"))
}
fn final_null_fixture() -> Json {
    parse(&c_header::macro_text(c_header::CODE_REVIEWS_H, "CODE_REVIEWS_FINAL_NULL_FIXTURE"))
}

#[test]
fn review_decisions_read_a_claim_and_match_it_to_the_governing_finding() {
    let answer = parse(r#"{"decisions":[
        {"id":3,"findingRef":"claim","threadId":"thread","title":"Stale result","filePath":"src/app.rs","line":90,"verdict":"optional",
         "verification":"plausible","rationale":"Covered elsewhere","supersededBy":"new-thread"},
        {"id":4,"findingRef":"claim","threadId":"new-thread","title":null,"verdict":null}
    ]}"#);
    let rows = code_review_decisions_parse(&answer).unwrap();
    assert_eq!(rows[0], CodeReviewDecision {
        id: 3, finding_ref: "claim".into(), thread_id: Some("thread".into()), title: Some("Stale result".into()),
        file_path: Some("src/app.rs".into()), line: Some(90),
        verdict: Some("optional".into()), verification: Some("plausible".into()),
        rationale: Some("Covered elsewhere".into()), superseded_by: Some("new-thread".into()),
    });
    assert_eq!(rows[1].verdict, None);
    assert_eq!(rows[1].superseded_by, None);
    let review = parse(r#"{"findings":[
        {"id":7,"findingRef":"other","reconciliation":"new"},
        {"id":8,"findingRef":"adopted","reconciliation":"suppressed","priorThreadId":"thread"}
    ]}"#);
    assert_eq!(code_review_decision_finding(&rows, &rows[1], &review), Some(8));
    assert_eq!(code_review_decision_finding(&rows, &rows[1], &NULL), None);
    assert!(code_review_decisions_parse(&Json::object()).is_none());
}

#[test]
fn review_decision_write_uses_the_patch_envelope_without_a_historical_finding_id() {
    let pull = parse(r#"{"repo":"o/r","pr":12}"#);
    let args = code_review_decision_args(pull.clone(), 3, Some(8), "dismiss", Some("confirmed"), " reason ");
    assert_eq!(args, parse(r#"{"repo":"o/r","pr":12,"decisionId":3,"findingId":8,"verdict":"dismiss","verification":"confirmed","rationale":"reason"}"#));
    let args = code_review_decision_args(pull, 3, None, "fix", None, "");
    assert_eq!(args, parse(r#"{"repo":"o/r","pr":12,"decisionId":3,"verdict":"fix","verification":null,"rationale":null}"#));
}

#[test]
fn a_finding_counts_as_a_security_one_only_when_the_server_marked_it() {
    let j = parse(r#"[{"id":1,"security":true,"type":"correctness"},{"id":2,"security":false,"type":"security"},{"id":3}]"#);
    // The server's mark decides, not the free-text type.
    assert!(code_review_finding_is_security(&j[0]));
    assert!(!code_review_finding_is_security(&j[1]));
    assert!(!code_review_finding_is_security(&j[2]));
    assert!(!code_review_finding_is_security(&NULL));
}

#[test]
fn stored_code_review_nested_public_contract_and_null_semantics() {
    let reviews = code_reviews_parse(&fixture()).unwrap();
    assert_eq!(reviews.count(), 2);
    assert_eq!(
        code_reviews_counts(&reviews),
        "3 findings: 0 critical, 1 high, 1 medium, 1 low; 1 pending verdict; 0 without verdict"
    );
    assert_eq!(code_reviews_findings(&reviews), 3);
    assert!(code_reviews_running(&reviews));
    let r = code_review_find(&reviews, 21).unwrap();
    let f = code_review_finding(r, 101).unwrap();
    assert!(code_review_finding(r, 99).is_none());
    assert!(code_review_find(&reviews, 0).is_none());
    assert_eq!(r["sessionId"].str(), Some("deleted-session"));
    assert_eq!(
        f["body"].str(),
        Some("### Impact\nA long explanation wraps across the available width, with **evidence** and `source code`.\n\n- Keep stable IDs\n- Reject obsolete responses")
    );
    assert_eq!(code_review_head(r, Some("aaaaaaaaaa1111")), "current head");
    assert_eq!(code_review_head(r, Some("new")), "older head");
    assert_eq!(code_review_head(r, None), "head unknown");
    assert_eq!(code_review_head(&NULL, Some("new")), "head unknown");
    assert_eq!(code_review_verdict(r, f), "pending");
    assert_eq!(code_review_verification(r, f), "pending");
    assert_eq!(code_review_location(f), "app/screens/a/long/location/selected_record.c:120-128");
    let f = code_review_finding(r, 102).unwrap();
    assert_eq!(code_review_verdict(r, f), "fix");
    assert_eq!(code_review_verification(r, f), "confirmed");
    assert_eq!(code_review_location(f), "core/connection.c:8");
    assert_eq!(code_review_usage(r), "unknown in / 0 out; Cost unknown; 2 unpriced turns");
    assert_eq!(
        code_review_counts(r),
        "2 findings: 0 critical, 1 high, 1 medium, 0 low; 1 pending verdict; 0 without verdict"
    );
    let r = code_review_find(&reviews, 20).unwrap();
    let f = code_review_finding(r, 99).unwrap();
    assert_eq!(code_review_verdict(r, f), "dismiss");
    assert_eq!(code_review_verification(r, f), "plausible");
    assert_eq!(code_review_location(f), "No location");
    assert_eq!(code_review_usage(r), "1240 in / 180 out; $0.0123 estimated; 1 unpriced turns (partial cost)");
    let mut changed = code_review_find(&reviews, 21).unwrap().clone();
    changed.get_mut("findings").unwrap().at_mut(0).unwrap().set("severity", "critical");
    assert_eq!(
        code_review_counts(&changed),
        "2 findings: 1 critical, 0 high, 1 medium, 0 low; 1 pending verdict; 0 without verdict"
    );
}

#[test]
fn code_reviews_malformed_is_distinct_from_empty() {
    let bad = [
        "{}",
        r#"{"codeReviews":null}"#,
        r#"{"codeReviews":{}}"#,
        r#"{"codeReviews":[{}]}"#,
        r#"{"codeReviews":[{"id":1,"status":"unknown","findings":[]}]}"#,
        r#"{"codeReviews":[{"id":1,"status":"failed","findings":null}]}"#,
    ];
    for b in bad {
        assert!(code_reviews_parse(&parse(b)).is_none(), "{b}");
    }
    let r = code_reviews_parse(&parse(r#"{"codeReviews":[]}"#)).unwrap();
    assert_eq!(r.count(), 0);
    assert!(!code_reviews_running(&r));
    assert_eq!(code_review_id(&parse(r#"{"id":1.5}"#)), 0);
    assert_eq!(code_review_id(&parse(r#"{"id":9007199254740992}"#)), 0);
    assert_eq!(code_review_location(&parse(r#"{"filePath":"file.c"}"#)), "file.c");
    assert_eq!(
        code_review_usage(&parse(r#"{"costUsd":0,"inputTokens":0,"outputTokens":0}"#)),
        "0 in / 0 out; $0.0000; 0 unpriced turns"
    );
}

#[test]
fn code_reviews_latest_twenty_unique_stable_ids_and_required_fields() {
    let mut payload = fixture();
    {
        let findings = payload.get_mut("codeReviews").unwrap().at_mut(0).unwrap().get_mut("findings").unwrap();
        let first = findings[0].clone();
        findings.push(first);
    }
    assert!(code_reviews_parse(&payload).is_none());
    let mut payload = fixture();
    {
        let rows = payload.get_mut("codeReviews").unwrap();
        let first = rows[0].clone();
        rows.push(first);
    }
    assert!(code_reviews_parse(&payload).is_none());
    let mut payload = Json::object();
    payload.set("codeReviews", Json::array());
    for i in 1..=21 {
        let mut r = Json::object();
        r.set_num("id", i as f64);
        r.set("status", "failed");
        r.set("findings", Json::array());
        payload.get_mut("codeReviews").unwrap().push(r);
        assert_eq!(code_reviews_parse(&payload).is_some(), i <= 20, "{i}");
    }
    for field in ["id", "title", "severity"] {
        let mut payload = fixture();
        let f = payload.get_mut("codeReviews").unwrap().at_mut(0).unwrap().get_mut("findings").unwrap().at_mut(0).unwrap();
        f.remove(field);
        assert!(code_reviews_parse(&payload).is_none(), "{field}");
    }
}

#[test]
fn terminal_null_review_verdicts_remain_inconclusive_and_only_running_nulls_are_pending() {
    let mut reviews = code_reviews_parse(&final_null_fixture()).unwrap();
    assert!(!code_reviews_running(&reviews));
    for i in 0..2 {
        let r = &reviews[i];
        let f = &r["findings"][0];
        assert_eq!(code_review_verdict(r, f), "no verdict");
        assert_eq!(code_review_verification(r, f), "not verified");
        assert!(f["comments"].str().is_some());
        assert_eq!(
            code_review_counts(r),
            "1 finding: 0 critical, 0 high, 1 medium, 0 low; 0 pending verdicts; 1 without verdict"
        );
    }
    assert_eq!(
        code_reviews_counts(&reviews),
        "2 findings: 0 critical, 0 high, 2 medium, 0 low; 0 pending verdicts; 2 without verdict"
    );
    let running = code_reviews_parse(&fixture()).unwrap();
    reviews.push(running[0].clone());
    assert_eq!(
        code_reviews_counts(&reviews),
        "4 findings: 0 critical, 1 high, 3 medium, 0 low; 1 pending verdict; 2 without verdict"
    );
    let mut mixed = reviews[0].clone();
    mixed.get_mut("findings").unwrap().at_mut(0).unwrap().set("shouldFix", "optional");
    let f = mixed["findings"][0].clone();
    assert_eq!(code_review_verdict(&mixed, &f), "optional");
    assert_eq!(code_review_verification(&mixed, &f), "not verified");
    {
        let f = mixed.get_mut("findings").unwrap().at_mut(0).unwrap();
        f.set("verification", "plausible");
        f.set("shouldFix", Json::Null);
    }
    let f = mixed["findings"][0].clone();
    assert_eq!(code_review_verdict(&mixed, &f), "no verdict");
    assert_eq!(code_review_verification(&mixed, &f), "plausible");
}

#[test]
fn review_totals_sum_each_review_once_and_preserve_zero_unknown_estimated_and_unpriced_values() {
    let mut rows = code_reviews_parse(&fixture()).unwrap();
    let t = code_reviews_totals(&rows);
    assert_eq!((t.reviews, t.findings), (2, 3));
    assert_eq!((t.input.known, t.input.unknown, t.input.value), (1, 1, 1240.0));
    assert_eq!((t.output.known, t.output.unknown, t.output.value), (2, 0, 180.0));
    assert_eq!((t.cost.known, t.cost.unknown, t.cost.value), (1, 1, 0.0123));
    assert!(t.estimated);
    assert_eq!(t.unpriced_turns, 3);
    // Adding findings to one review never multiplies its usage or cost.
    {
        let findings = rows.at_mut(1).unwrap().get_mut("findings").unwrap();
        let first = findings[0].clone();
        findings.push(first);
    }
    let t = code_reviews_totals(&rows);
    assert_eq!(t.findings, 4);
    assert_eq!(t.cost.value, 0.0123);
    assert_eq!(t.input.value, 1240.0);
    let zero = parse(r#"{"inputTokens":0,"outputTokens":0,"costUsd":0,"costEstimated":false,"unpricedTurns":0}"#);
    let z = code_review_totals(&zero);
    assert_eq!((z.input.known, z.output.known, z.cost.known), (1, 1, 1));
    assert_eq!((z.input.value, z.output.value, z.cost.value), (0.0, 0.0, 0.0));
    assert!(!z.estimated);
    rows.push(zero);
    let t = code_reviews_totals(&rows);
    assert_eq!((t.reviews, t.cost.known, t.cost.unknown, t.cost.value), (3, 2, 1, 0.0123));
    let rows = parse(r#"[{"costUsd":null,"inputTokens":null,"outputTokens":null,"costEstimated":true,"unpricedTurns":2},{}]"#);
    let t = code_reviews_totals(&rows);
    assert_eq!((t.input.known, t.input.unknown), (0, 2));
    assert_eq!((t.output.known, t.output.unknown), (0, 2));
    assert_eq!((t.cost.known, t.cost.unknown), (0, 2));
    assert!(!t.estimated);
    assert_eq!(t.unpriced_turns, 2);
    let t = code_reviews_totals(&Json::array());
    assert_eq!((t.reviews, t.cost.known), (0, 0));
    let mut r1 = parse(r#"{"status":"failed","findings":[{"severity":"high"}]}"#);
    assert_eq!(code_review_counts_compact(&r1), "1 finding\n1 high\n1 no verdict");
    r1.set("status", "running");
    assert_eq!(code_review_counts_compact(&r1), "1 finding\n1 high\n1 pending");
}

#[test]
fn a_stopped_review_is_marked_handled_or_reopened_only_where_the_server_tracks_handling() {
    let mut r = parse(r#"{"id":5,"status":"completed","handlingStatus":"pending","findings":[]}"#);
    assert_eq!(code_review_handling(&r), Some("pending"));
    assert_eq!(code_review_handling_action(&r), CodeReviewHandlingAction::MarkHandled);
    assert_eq!(code_review_handling_title(CodeReviewHandlingAction::MarkHandled), "Mark handled");
    let a = code_review_handling_args("o/r", 12, 5, CodeReviewHandlingAction::MarkHandled);
    assert_eq!(a.count(), 4);
    assert_eq!(a["repo"].str(), Some("o/r"));
    assert_eq!(a["pr"].num_or(0.0), 12.0);
    assert_eq!(a["reviewId"].num_or(0.0), 5.0);
    assert_eq!(a["handlingStatus"].str(), Some("handled"));
    r.set("handlingStatus", "handled");
    assert_eq!(code_review_handling_action(&r), CodeReviewHandlingAction::Reopen);
    assert_eq!(code_review_handling_title(CodeReviewHandlingAction::Reopen), "Reopen");
    let a = code_review_handling_args("o/r", 12, 5, CodeReviewHandlingAction::Reopen);
    assert_eq!(a["handlingStatus"].str(), Some("pending"));
    // A failed review can be handled too; a running one is still writing its findings.
    r.set("status", "failed");
    assert_eq!(code_review_handling_action(&r), CodeReviewHandlingAction::Reopen);
    assert!(code_review_can_edit_findings(Some(&r)));
    r.set("status", "running");
    assert_eq!(code_review_handling_action(&r), CodeReviewHandlingAction::None);
    assert!(!code_review_can_edit_findings(Some(&r)));
    // A server that does not track handling, or an unknown value, offers nothing.
    r.set("status", "completed");
    r.remove("handlingStatus");
    assert_eq!(code_review_handling(&r), None);
    assert_eq!(code_review_handling_action(&r), CodeReviewHandlingAction::None);
    r.set("handlingStatus", "done");
    assert_eq!(code_review_handling(&r), None);
    assert_eq!(code_review_handling_action(&r), CodeReviewHandlingAction::None);
    assert!(!code_review_can_edit_findings(None));
}

#[test]
fn handling_and_verdict_answers_fold_into_the_list_only_where_they_belong() {
    let mut reviews = code_reviews_parse(&fixture()).unwrap();
    let review = parse(
        r#"{"id":20,"status":"completed","handlingStatus":"handled","findings":[{"id":99,"severity":"low","title":"T"}]}"#,
    );
    assert!(code_reviews_replace_review(&mut reviews, &review));
    assert_eq!(reviews.count(), 2);
    assert_eq!(code_review_handling(code_review_find(&reviews, 20).unwrap()), Some("handled"));
    assert_eq!(code_review_id(&reviews[1]), 20);
    // A review not in the list, or a malformed answer, changes nothing.
    let bad = [
        r#"{"id":77,"status":"completed","findings":[]}"#,
        r#"{"id":20,"status":"bogus","findings":[]}"#,
        r#"{"id":20,"status":"completed"}"#,
        "null",
    ];
    for b in bad {
        assert!(!code_reviews_replace_review(&mut reviews, &parse(b)), "{b}");
    }
    assert_eq!(code_review_handling(code_review_find(&reviews, 20).unwrap()), Some("handled"));
    let finding = parse(
        r#"{"id":102,"severity":"medium","title":"Obsolete","shouldFix":"optional","verification":"plausible","comments":"Later."}"#,
    );
    assert!(code_reviews_replace_finding(&mut reviews, 21, &finding));
    let f = code_review_finding(code_review_find(&reviews, 21).unwrap(), 102).unwrap();
    assert_eq!(f["shouldFix"].str(), Some("optional"));
    assert_eq!(f["comments"].str(), Some("Later."));
    assert_eq!(code_review_find(&reviews, 21).unwrap()["findings"].count(), 2);
    // The finding has to be in that review, and the answer readable.
    assert!(!code_reviews_replace_finding(&mut reviews, 20, &finding));
    assert!(!code_reviews_replace_finding(&mut reviews, 5, &finding));
    let finding = parse(r#"{"id":102,"severity":"severe","title":"Obsolete"}"#);
    assert!(!code_reviews_replace_finding(&mut reviews, 21, &finding));
    let mut null = Json::Null;
    assert!(!code_reviews_replace_finding(&mut null, 21, &NULL));
}

fn edit_of(finding: &str) -> CodeReviewFindingEdit {
    CodeReviewFindingEdit::new(&parse(r#"{"id":2,"status":"completed"}"#), &parse(finding))
}
fn verdict_index(v: Option<&str>) -> usize {
    CODE_REVIEW_VERDICT_CHOICES.iter().position(|c| *c == v).unwrap_or(CODE_REVIEW_VERDICT_CHOICES.len() - 1)
}
fn evidence_index(v: Option<&str>) -> usize {
    CODE_REVIEW_VERIFICATION_CHOICES.iter().position(|c| *c == v).unwrap_or(CODE_REVIEW_VERIFICATION_CHOICES.len() - 1)
}

#[test]
fn a_verdict_edit_needs_a_reason_of_its_own_and_sends_only_what_changed() {
    let mut e = edit_of(r#"{"id":21,"shouldFix":"fix","verification":"confirmed","comments":"Reproduced."}"#);
    assert!(!e.dirty());
    assert!(!e.can_save());
    assert!(e.reason_hint().is_none());
    e.choose_verdict(verdict_index(Some("optional")));
    // The verify step's reason for fixing it cannot stand for not fixing it.
    assert!(e.needs_reason());
    assert!(!e.has_reason());
    assert!(!e.can_save());
    assert!(e.reason_hint().is_some());
    e.set_reason(Some(" Not worth it here. \n"));
    assert!(e.can_save());
    let a = e.args("o/r", 9);
    // repo, pr, reviewId, findingId, shouldFix and comments: the evidence it kept is not sent.
    assert_eq!(a.count(), 6);
    assert_eq!(a["shouldFix"].str(), Some("optional"));
    assert_eq!(a["comments"].str(), Some("Not worth it here."));
    assert_eq!(a["reviewId"].num_or(0.0), 2.0);
    assert_eq!(a["findingId"].num_or(0.0), 21.0);
    // Clearing the verdict and the reason sends nulls.
    e.choose_verdict(verdict_index(None));
    e.set_reason(Some(""));
    assert!(e.can_save());
    let a = e.args("o/r", 9);
    assert_eq!(a.count(), 6);
    assert!(a["shouldFix"].is_null() && a.has_key("shouldFix"));
    assert!(a["comments"].is_null() && a.has_key("comments"));
    assert_eq!(a.serialize(true), r#"{"comments":null,"findingId":21,"pr":9,"repo":"o/r","reviewId":2,"shouldFix":null}"#);
    // An index out of range changes nothing.
    e.choose_verdict(CODE_REVIEW_VERDICT_CHOICES.len());
    assert_eq!(e.verdict, None);
    e.choose_verification(CODE_REVIEW_VERIFICATION_CHOICES.len());
    assert_eq!(e.verification, Some("confirmed"));
}

#[test]
fn not_fixing_a_finding_needs_the_evidence_the_review_outcome_asks() {
    let mut e = edit_of(r#"{"id":1,"shouldFix":"fix"}"#);
    e.set_reason(Some("Refuted by the guard on line 4."));
    // Optional takes either level of evidence.
    e.choose_verdict(verdict_index(Some("optional")));
    assert!(!e.has_verification());
    assert!(!e.can_save());
    assert!(e.verification_hint().is_some());
    e.choose_verification(evidence_index(Some("plausible")));
    assert!(e.can_save());
    assert!(e.verification_hint().is_none());
    // Dismissed takes only Confirmed.
    e.choose_verdict(verdict_index(Some("dismiss")));
    assert!(!e.can_save());
    assert!(e.verification_hint().is_some());
    e.choose_verification(evidence_index(Some("confirmed")));
    assert!(e.can_save());
    // Fix and no verdict need none.
    e.choose_verification(evidence_index(None));
    e.choose_verdict(verdict_index(Some("fix")));
    assert!(e.has_verification());
    e.choose_verdict(verdict_index(None));
    assert!(e.has_verification());
    // The choices come in one order, None last.
    assert_eq!(CODE_REVIEW_VERDICT_CHOICES[0], Some("fix"));
    assert_eq!(CODE_REVIEW_VERDICT_CHOICES[2], Some("dismiss"));
    assert_eq!(CODE_REVIEW_VERDICT_CHOICES[CODE_REVIEW_VERDICT_CHOICES.len() - 1], None);
    assert_eq!(CODE_REVIEW_VERIFICATION_CHOICES[CODE_REVIEW_VERIFICATION_CHOICES.len() - 1], None);
    assert_eq!(CODE_REVIEW_VERIFICATION_CHOICES[0], Some("confirmed"));
    assert_eq!(code_review_verdict_title(Some("dismiss")), "Dismissed");
    assert_eq!(code_review_verification_title(None), "None");
}

#[test]
fn a_ruling_stored_before_evidence_was_asked_may_be_reworded_as_it_stands() {
    let mut e = edit_of(r#"{"id":5,"shouldFix":"dismiss","verification":"plausible","comments":"Refuted."}"#);
    // A dismissal stored as only plausible lacks the evidence, but its reason may still be reworded.
    assert!(!e.dirty());
    assert!(!e.has_verification());
    assert!(e.verification_hint().is_some());
    e.set_reason(Some("Refuted by the guard on line 4."));
    assert!(e.can_save());
    let a = e.args("o/r", 9);
    assert_eq!(a.count(), 5);
    assert!(a["comments"].str().is_some());
    // Changing the ruling to something still short of the evidence is held back.
    e.choose_verdict(verdict_index(Some("optional")));
    e.choose_verification(evidence_index(None));
    assert!(!e.can_save());
    e.choose_verdict(verdict_index(Some("dismiss")));
    e.set_reason(Some("Refuted."));
    e.choose_verification(evidence_index(Some("confirmed")));
    assert!(e.dirty());
    assert!(e.can_save());
    let a = e.args("o/r", 9);
    assert_eq!(a.count(), 5);
    assert_eq!(a["verification"].str(), Some("confirmed"));
}

#[test]
fn a_verdict_save_waits_for_its_review_to_stop_and_its_finding_to_be_there() {
    let mut reviews = code_reviews_parse(&fixture()).unwrap();
    let older = code_review_find(&reviews, 20).unwrap();
    let mut e = CodeReviewFindingEdit::new(older, code_review_finding(older, 99).unwrap());
    assert_eq!(e.verdict, Some("dismiss"));
    assert_eq!(e.verification, Some("plausible"));
    assert_eq!(e.saved_reason, "Dismissed by verification, not marked fixed.");
    e.choose_verification(evidence_index(Some("confirmed")));
    assert!(code_reviews_allow_saving(&reviews, &e));
    // A rerun rewrites the findings, so a review running again refuses the save; so does a list without the finding.
    reviews.at_mut(1).unwrap().set("status", "running");
    assert!(e.can_save());
    assert!(!code_reviews_allow_saving(&reviews, &e));
    reviews.at_mut(1).unwrap().set("status", "completed");
    e.finding_id = 98;
    assert!(!code_reviews_allow_saving(&reviews, &e));
    e.finding_id = 99;
    e.review_id = 1;
    assert!(!code_reviews_allow_saving(&reviews, &e));
}
