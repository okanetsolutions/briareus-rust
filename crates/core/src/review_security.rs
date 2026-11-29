//! Port of core/review_security.c: a security pass in full (the server's `SecurityReview`, the pull request's in
//! `reviewOutcome.security` and each stored review's own in its `security`): beyond the result and policy the outcome
//! card names, the risk tier that made the pass required, the stage and head it covered, what it examined per risk
//! category, the findings it recorded, the earlier claims it checked and how the security findings stand. No UI here.

use crate::ci::prefix_bytes;
use crate::json::Json;
use crate::review_outcome::{
    ReviewSecurity, ReviewTone, SecurityCategory, SecurityClaim, SecurityCounts, SecurityEntry, review_reasons_parse,
};

fn count(o: &Json, key: &str) -> i32 {
    o.get(key).int_or(0)
}

fn category_parse(j: &Json) -> Option<SecurityCategory> {
    Some(SecurityCategory {
        id: j.get("id").str_nonempty()?.to_string(),
        assessment: j.get("assessment").dup_nonempty(),
        applicable: j.get("applicable").bool_is(true),
        findings: count(j, "findings"),
    })
}

fn entry_parse(j: &Json) -> Option<SecurityEntry> {
    Some(SecurityEntry {
        title: j.get("title").str_nonempty()?.to_string(),
        category: j.get("category").dup_nonempty(),
        severity: j.get("severity").dup_nonempty(),
        file_path: j.get("filePath").dup_nonempty(),
        start_line: count(j, "startLine"),
        claim: j.get("claim").dup_nonempty(),
    })
}

fn claim_parse(j: &Json) -> Option<SecurityClaim> {
    Some(SecurityClaim {
        finding_ref: j.get("findingRef").str_nonempty()?.to_string(),
        status: j.get("status").dup_nonempty(),
        evidence: j.get("evidence").dup_nonempty(),
    })
}

fn list<T>(array: &Json, parse: fn(&Json) -> Option<T>) -> Vec<T> {
    array.items().iter().filter_map(parse).collect()
}

/// `widened` in words: a sentence, or a list of what it took in; `None` for neither.
fn widened_text(value: &Json) -> Option<String> {
    if let Some(s) = value.str_nonempty() {
        return Some(s.to_string());
    }
    let parts: Vec<&str> = value.items().iter().filter_map(Json::str_nonempty).collect();
    (!parts.is_empty()).then(|| parts.join(", "))
}

/// Reads `security`, which stays empty (`present` false) for anything but a result. A pass without a policy is held
/// to `off`.
pub fn review_security_parse(j: &Json) -> ReviewSecurity {
    let Some(result) = j.get("result").str_nonempty().filter(|_| j.is_object()) else {
        return ReviewSecurity::default();
    };
    let counts = j.get("counts");
    let coverage = j.get("coverage");
    ReviewSecurity {
        present: true,
        result: Some(result.to_string()),
        policy: Some(j.get("policy").str_nonempty().unwrap_or("off").to_string()),
        blocking: j.get("blocking").bool_is(true),
        stale: j.get("stale").bool_is(true),
        required_by_risk: j.get("requiredByRisk").dup_nonempty(),
        stage: j.get("stage").dup_nonempty(),
        head_sha: j.get("headSha").dup_nonempty(),
        reasons: review_reasons_parse(j.get("reasons")),
        counts: SecurityCounts {
            findings: count(counts, "findings"),
            fix: count(counts, "fix"),
            optional: count(counts, "optional"),
            dismissed: count(counts, "dismissed"),
            suppressed: count(counts, "suppressed"),
            unverified: count(counts, "unverified"),
        },
        covered: coverage.is_object(),
        categories: list(coverage.get("categories"), category_parse),
        entries: list(coverage.get("entries"), entry_parse),
        claims: list(coverage.get("claims"), claim_parse),
        recorded: count(coverage, "findings"),
        widened: widened_text(coverage.get("widened")),
    }
}

/// "Required by this change's high risk tier." when the project's own policy would not require it.
pub fn review_security_risk_note(s: &ReviewSecurity) -> Option<String> {
    s.required_by_risk.as_ref().map(|t| format!("Required by this change's {t} risk tier."))
}

fn stage_words(stage: Option<&str>) -> Option<&'static str> {
    match stage? {
        "completed" => Some("Pass completed"),
        "running" => Some("Pass running"),
        "failed" => Some("Pass failed"),
        "pending" => Some("Pass waiting to run"),
        _ => None,
    }
}

/// The pass's stage and the head it covered: "Pass completed on 1a2b3c4", "No security pass ran"; with "· out of date"
/// once the pull request moved on. `None` when the server says nothing of either.
pub fn review_security_scope_line(s: &ReviewSecurity) -> Option<String> {
    let stage = stage_words(s.stage.as_deref());
    if stage.is_none() && s.head_sha.is_none() {
        return None;
    }
    let mut text = stage.unwrap_or("No security pass ran").to_string();
    if let Some(head) = &s.head_sha {
        text.push_str(&format!(" on {}", prefix_bytes(head, 7)));
    }
    if s.stale {
        text.push_str(" \u{b7} out of date");
    }
    Some(text)
}

fn part(text: &mut String, n: i32, words: &str) {
    if n > 0 {
        text.push_str(&format!(" \u{b7} {n} {words}"));
    }
}

/// The security findings and how they stand, "3 findings · 1 to fix · 1 optional · 1 dismissed", or "No security
/// findings" once a pass completed with none; `None` before a pass completed and with nothing counted.
pub fn review_security_findings_line(s: &ReviewSecurity) -> Option<String> {
    let c = &s.counts;
    if c.findings == 0 {
        return s.covered.then(|| "No security findings".into());
    }
    let mut text = format!("{} finding{}", c.findings, if c.findings == 1 { "" } else { "s" });
    part(&mut text, c.fix, "to fix");
    part(&mut text, c.optional, "optional");
    part(&mut text, c.dismissed, "dismissed");
    part(&mut text, c.suppressed, "suppressed");
    part(&mut text, c.unverified, "unverified");
    Some(text)
}

/// "Earlier claims: 2 fixed · 1 still stands"; `None` when the pass checked none.
pub fn review_security_claims_line(s: &ReviewSecurity) -> Option<String> {
    let status = |w: &str| s.claims.iter().filter(|c| c.status.as_deref() == Some(w)).count();
    let (fixed, standing) = (status("fixed"), status("stands"));
    if fixed == 0 && standing == 0 {
        return None;
    }
    let mut text = "Earlier claims:".to_string();
    if fixed > 0 {
        text.push_str(&format!(" {fixed} fixed"));
    }
    if standing > 0 {
        let sep = if fixed > 0 { " \u{b7}" } else { "" };
        text.push_str(&format!("{sep} {standing} still stand{}", if standing == 1 { "s" } else { "" }));
    }
    Some(text)
}

/// One claim checked, "f-12: fixed · Guard added".
pub fn review_security_claim_line(c: &SecurityClaim) -> String {
    let mut text = format!("{}: {}", c.finding_ref, c.status.as_deref().unwrap_or("unchecked"));
    if let Some(e) = &c.evidence {
        text.push_str(&format!(" \u{b7} {e}"));
    }
    text
}

/// A claim that still stands reads as a warning.
pub fn review_security_claim_tone(c: &SecurityClaim) -> ReviewTone {
    match c.status.as_deref() {
        Some("stands") => ReviewTone::Warn,
        Some("fixed") => ReviewTone::Ok,
        _ => ReviewTone::Muted,
    }
}

/// A stored code review's own security pass (its `security`, the same shape as the pull request's). `None` when there
/// is nothing of its own to show: no result (an older server), or a policy that ran no pass in it.
pub fn review_security_of_review(review: &Json) -> Option<ReviewSecurity> {
    let s = review_security_parse(review.get("security"));
    // A policy that ran no pass in this review has nothing of its own to show.
    (s.present && !(s.result.as_deref() == Some("not_required") && s.stage.is_none())).then_some(s)
}

/// A category's name in words ("Untrusted input"), its id with spaces for one this client does not know.
pub fn review_security_category_title(c: &SecurityCategory) -> String {
    match c.id.as_str() {
        "permissions" => "Permissions".into(),
        "secrets" => "Secrets".into(),
        "isolation" => "Isolation".into(),
        "execution" => "Execution".into(),
        "untrusted_input" => "Untrusted input".into(),
        "dependencies" => "Dependencies".into(),
        id => id.replace('_', " "),
    }
}

/// "Applies · 1 finding", "Applies", "Does not apply".
pub fn review_security_category_line(c: &SecurityCategory) -> String {
    if !c.applicable {
        return "Does not apply".into();
    }
    if c.findings == 0 {
        return "Applies".into();
    }
    format!("Applies \u{b7} {} finding{}", c.findings, if c.findings == 1 { "" } else { "s" })
}

pub fn review_security_category_tone(c: &SecurityCategory) -> ReviewTone {
    if !c.applicable {
        return ReviewTone::Muted;
    }
    if c.findings != 0 { ReviewTone::Warn } else { ReviewTone::Ok }
}

/// Where a recorded finding is, "app/x.c:12", or the file alone; `None` without a file.
pub fn review_security_entry_location(e: &SecurityEntry) -> Option<String> {
    let path = e.file_path.as_ref()?;
    Some(if e.start_line > 0 { format!("{path}:{}", e.start_line) } else { path.clone() })
}

/// Where a pull request's security result stands across pull requests, worst first: what blocks, what could not be
/// read, what is owed, what is under way, what passed, and a pass the project does not ask for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SecurityRank {
    Failed,
    Unread,
    Incomplete,
    NotRun,
    Pending,
    Passed,
    Off,
}

pub const SECURITY_RANKS: usize = 7;

/// `None` or an absent security result ranks as unread, distinct from an explicit not_required result.
pub fn review_security_rank(s: Option<&ReviewSecurity>) -> SecurityRank {
    let Some(s) = s.filter(|s| s.present) else { return SecurityRank::Unread };
    match s.result.as_deref() {
        Some("not_required") => SecurityRank::Off,
        Some("failed") => SecurityRank::Failed,
        Some("incomplete") => SecurityRank::Incomplete,
        Some("not_run") => SecurityRank::NotRun,
        Some("passed") => SecurityRank::Passed,
        _ => SecurityRank::Pending,
    }
}

/// "Failed", "Could not be read", "Incomplete", "Not run", "Pending", "Passed", "Not asked".
pub fn review_security_rank_title(rank: SecurityRank) -> &'static str {
    match rank {
        SecurityRank::Failed => "Failed",
        SecurityRank::Unread => "Could not be read",
        SecurityRank::Incomplete => "Incomplete",
        SecurityRank::NotRun => "Not run",
        SecurityRank::Pending => "Pending",
        SecurityRank::Passed => "Passed",
        SecurityRank::Off => "Not asked",
    }
}

/// The pull requests counted per rank (indexed by `SecurityRank as usize`), "2 failed · 1 not run · 10 passed", the
/// ones not asked for last; "No open pull requests" when every count is 0.
pub fn review_security_summary(counts: &[usize; SECURITY_RANKS]) -> String {
    const WORDS: [&str; SECURITY_RANKS] =
        ["failed", "could not be read", "incomplete", "not run", "pending", "passed", "not asked"];
    let parts: Vec<String> =
        counts.iter().zip(WORDS).filter(|(n, _)| **n > 0).map(|(n, w)| format!("{n} {w}")).collect();
    if parts.is_empty() { "No open pull requests".into() } else { parts.join(" \u{b7} ") }
}
