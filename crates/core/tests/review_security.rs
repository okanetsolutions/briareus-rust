//! Port of tests/core_review_security_tests.c.

use briareus_core::Json;
use briareus_core::review_outcome::*;
use briareus_core::review_security::*;

// An advisory project whose high-risk change made the pass required: it completed on the head with one finding to fix,
// a dismissed one, two categories examined and earlier claims checked.
const FAILED: &str = concat!(
    r#"{"policy":"required","result":"failed","blocking":true,"requiredByRisk":"high","stale":false,"#,
    r#""reviewId":20,"headSha":"abcdef1234567","stage":"completed","#,
    r#""reasons":[{"code":"fix_required","effect":"failed","message":"A security finding stands as a required fix."}],"#,
    r#""coverage":{"findings":2,"categories":["#,
    r#"{"id":"secrets","applicable":true,"assessment":"A token is logged.","findings":1},"#,
    r#"{"id":"untrusted_input","applicable":false,"assessment":"No input is read.","findings":0},"#,
    r#"{"id":"supply_chain","applicable":true,"findings":0},{"applicable":true}],"#,
    r#""entries":[{"id":"s1","category":"secrets","severity":"high","title":"Token in the log","filePath":"core/api.c","startLine":42,"claim":"f-7"},"#,
    r#"{"id":"s2","title":"Whole file","filePath":"core/x.c"},{"id":"s3"}],"#,
    r#""claims":[{"findingRef":"a","status":"fixed","evidence":"Guard added"},{"findingRef":"b","status":"fixed"},{"findingRef":"c","status":"stands"},{"status":"other"}],"#,
    r#""widened":["core/api.c","","core/x.c"]},"#,
    r#""counts":{"findings":2,"fix":1,"optional":0,"dismissed":1,"suppressed":0,"unverified":0}}"#
);

fn parse_security(text: &str) -> ReviewSecurity {
    review_security_parse(&Json::parse_str(text).unwrap())
}

#[test]
fn a_security_pass_reads_its_coverage_counts_claims_and_the_head_it_covered() {
    let s = parse_security(FAILED);
    assert!(s.present && s.blocking && !s.stale && s.covered);
    assert_eq!(s.policy.as_deref(), Some("required"));
    assert_eq!(s.result.as_deref(), Some("failed"));
    assert_eq!(s.required_by_risk.as_deref(), Some("high"));
    assert_eq!(s.stage.as_deref(), Some("completed"));
    assert_eq!(s.reasons.len(), 1);
    assert_eq!(review_reason_tone(&s.reasons[0]), ReviewTone::Danger);
    assert_eq!((s.counts.findings, s.counts.fix, s.counts.dismissed), (2, 1, 1));
    // Categories and entries without an id or a title are skipped.
    assert_eq!((s.categories.len(), s.entries.len(), s.claims.len(), s.recorded), (3, 2, 3, 2));
    // Each claim checked with its evidence, a standing one as a warning; an entry names the claim it raises again; what
    // an incremental pass widened to reads as a list.
    assert_eq!(review_security_claim_line(&s.claims[0]), "a: fixed \u{b7} Guard added");
    assert_eq!(review_security_claim_line(&s.claims[2]), "c: stands");
    assert_eq!(review_security_claim_tone(&s.claims[0]), ReviewTone::Ok);
    assert_eq!(review_security_claim_tone(&s.claims[2]), ReviewTone::Warn);
    assert_eq!(s.entries[0].claim.as_deref(), Some("f-7"));
    assert_eq!(s.entries[1].claim, None);
    assert_eq!(s.widened.as_deref(), Some("core/api.c, core/x.c"));
    assert_eq!(review_security_risk_note(&s).as_deref(), Some("Required by this change's high risk tier."));
    assert_eq!(review_security_scope_line(&s).as_deref(), Some("Pass completed on abcdef1"));
    assert_eq!(review_security_findings_line(&s).as_deref(), Some("2 findings \u{b7} 1 to fix \u{b7} 1 dismissed"));
    assert_eq!(review_security_claims_line(&s).as_deref(), Some("Earlier claims: 2 fixed \u{b7} 1 still stands"));
    assert_eq!(review_security_category_title(&s.categories[0]), "Secrets");
    assert_eq!(review_security_category_title(&s.categories[1]), "Untrusted input");
    assert_eq!(review_security_category_title(&s.categories[2]), "supply chain");
    assert_eq!(review_security_category_line(&s.categories[0]), "Applies \u{b7} 1 finding");
    assert_eq!(review_security_category_line(&s.categories[1]), "Does not apply");
    assert_eq!(review_security_category_line(&s.categories[2]), "Applies");
    assert_eq!(review_security_category_tone(&s.categories[0]), ReviewTone::Warn);
    assert_eq!(review_security_category_tone(&s.categories[1]), ReviewTone::Muted);
    assert_eq!(review_security_category_tone(&s.categories[2]), ReviewTone::Ok);
    assert_eq!(s.categories[0].assessment.as_deref(), Some("A token is logged."));
    assert_eq!(review_security_entry_location(&s.entries[0]).as_deref(), Some("core/api.c:42"));
    assert_eq!(review_security_entry_location(&s.entries[1]).as_deref(), Some("core/x.c"));
    assert_eq!(s.entries[0].severity.as_deref(), Some("high"));
    assert_eq!(s.entries[1].severity, None);
    // review_security_free has no counterpart: dropping releases the lists.
}

#[test]
fn a_security_pass_not_run_still_running_or_out_of_date_says_so() {
    // Before any pass completed: nothing counted, no coverage, no findings line.
    let s = parse_security(r#"{"policy":"advisory","result":"not_run","stage":null,"headSha":"abc1234999","counts":{"findings":0}}"#);
    assert!(!s.covered);
    assert!(review_security_findings_line(&s).is_none());
    assert!(review_security_claims_line(&s).is_none());
    assert!(review_security_risk_note(&s).is_none());
    assert_eq!(review_security_scope_line(&s).as_deref(), Some("No security pass ran on abc1234"));
    // A clean completed pass on a head the pull request moved on from.
    let s = parse_security(concat!(
        r#"{"policy":"required","result":"pending","stale":true,"stage":"completed","headSha":"abcdef1234567","#,
        r#""coverage":{"findings":0,"categories":[]},"counts":{"findings":0}}"#
    ));
    assert_eq!(review_security_scope_line(&s).as_deref(), Some("Pass completed on abcdef1 \u{b7} out of date"));
    assert_eq!(review_security_findings_line(&s).as_deref(), Some("No security findings"));
    // A running pass without a head, a stage this client does not know, and a pass with neither.
    let s = parse_security(r#"{"result":"pending","stage":"running"}"#);
    assert_eq!(s.policy.as_deref(), Some("off"));
    assert_eq!(review_security_scope_line(&s).as_deref(), Some("Pass running"));
    assert!(review_security_scope_line(&parse_security(r#"{"result":"pending","stage":"bogus"}"#)).is_none());
    assert!(!parse_security(r#"{"policy":"required"}"#).present);
}

fn security(result: Option<&str>) -> ReviewSecurity {
    ReviewSecurity { present: true, policy: Some("advisory".into()), result: result.map(Into::into), ..Default::default() }
}

#[test]
fn pull_requests_rank_by_security_result_worst_first_and_sum_up() {
    let results = ["failed", "incomplete", "not_run", "pending", "passed", "not_required"];
    let ranks = [
        SecurityRank::Failed,
        SecurityRank::Incomplete,
        SecurityRank::NotRun,
        SecurityRank::Pending,
        SecurityRank::Passed,
        SecurityRank::Off,
    ];
    for (r, k) in results.iter().zip(ranks) {
        assert_eq!(review_security_rank(Some(&security(Some(r)))), k, "{r}");
    }
    assert_eq!(review_security_rank(Some(&ReviewSecurity::default())), SecurityRank::Unread);
    assert_eq!(review_security_rank(None), SecurityRank::Unread);
    let mut odd = security(Some("bogus"));
    odd.policy = None;
    assert_eq!(review_security_rank(Some(&odd)), SecurityRank::Pending);
    assert_eq!(review_security_rank_title(SecurityRank::NotRun), "Not run");
    assert_eq!(review_security_rank_title(SecurityRank::Off), "Not asked");
    assert_eq!(review_security_rank_title(SecurityRank::Unread), "Could not be read");
    assert!(SecurityRank::Unread < SecurityRank::Passed);
    let counts: [usize; SECURITY_RANKS] = [2, 1, 0, 1, 0, 10, 3];
    assert_eq!(
        review_security_summary(&counts),
        "2 failed \u{b7} 1 could not be read \u{b7} 1 not run \u{b7} 10 passed \u{b7} 3 not asked"
    );
    assert_eq!(review_security_summary(&[0; SECURITY_RANKS]), "No open pull requests");
}

fn of_review(text: &str) -> Option<ReviewSecurity> {
    review_security_of_review(&Json::parse_str(text).unwrap())
}

#[test]
fn a_stored_review_shows_its_own_security_pass_only_when_it_ran_one() {
    let s = of_review(concat!(
        r#"{"id":21,"security":{"policy":"advisory","result":"passed","stage":"completed","widened":"x","#,
        r#""coverage":{"findings":0,"widened":"The whole package","claims":[{"findingRef":"f-1"}]}}}"#
    ))
    .unwrap();
    assert_eq!(s.result.as_deref(), Some("passed"));
    assert_eq!(s.widened.as_deref(), Some("The whole package"));
    assert_eq!(review_security_claim_line(&s.claims[0]), "f-1: unchecked");
    assert_eq!(review_security_claim_tone(&s.claims[0]), ReviewTone::Muted);
    // A policy that ran no pass in it, or an older server without a result, shows nothing; a stage alone still shows.
    assert!(of_review(r#"{"id":20,"security":{"policy":"off","result":"not_required","stage":null}}"#).is_none());
    assert!(of_review(r#"{"id":19}"#).is_none());
    assert!(of_review(r#"{"id":18,"security":{"policy":"off","result":"not_required","stage":"failed"}}"#).is_some());
}
