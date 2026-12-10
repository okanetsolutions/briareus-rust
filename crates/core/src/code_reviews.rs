//! Port of core/code_reviews.c: a pull request's stored code reviews (the public `codeReviews` array), their display
//! strings and totals, and the edits a person makes to them.
//!
//! A person marks a stopped review handled or reopens it (`update_code_review`), and overrules a finding's verdict with
//! its evidence and reason (`update_code_review_finding`); each answer is folded back into the list as read.

use crate::json::Json;
use crate::strutil;

/// A record's id: a whole number from 1 to 2^53 - 1, else 0.
pub fn code_review_id(record: &Json) -> i64 {
    match record.get("id").num() {
        Some(n) if (1.0..=9007199254740991.0).contains(&n) && n.floor() == n => n as i64,
        _ => 0,
    }
}

fn finding_valid(f: &Json) -> bool {
    if code_review_id(f) == 0 || f.get("title").str().is_none() {
        return false;
    }
    matches!(f.get("severity").str(), Some("critical" | "high" | "medium" | "low"))
}

fn unique_ids(list: &[Json]) -> bool {
    list.iter().enumerate().all(|(j, f)| list[..j].iter().all(|g| code_review_id(g) != code_review_id(f)))
}

fn review_valid(r: &Json) -> bool {
    let findings = r.get("findings");
    if code_review_id(r) == 0 || !findings.is_array() {
        return false;
    }
    if !matches!(r.get("status").str(), Some("running" | "completed" | "failed")) {
        return false;
    }
    findings.items().iter().all(finding_valid) && unique_ids(findings.items())
}

/// A clone of the public `codeReviews` array; malformed data returns `None`, never an empty success.
pub fn code_reviews_parse(response: &Json) -> Option<Json> {
    let reviews = response.get("codeReviews");
    if !reviews.is_array() || reviews.count() > 20 {
        return None;
    }
    (reviews.items().iter().all(review_valid) && unique_ids(reviews.items())).then(|| reviews.clone())
}

pub fn code_review_find(reviews: &Json, id: i64) -> Option<&Json> {
    reviews.items().iter().find(|r| code_review_id(r) == id)
}

pub fn code_review_finding(review: &Json, id: i64) -> Option<&Json> {
    code_review_find(review.get("findings"), id)
}

pub fn code_reviews_findings(reviews: &Json) -> usize {
    reviews.items().iter().map(|r| r.get("findings").count()).sum()
}

pub fn code_reviews_running(reviews: &Json) -> bool {
    reviews.items().iter().any(|r| r.get("status").str() == Some("running"))
}

/// "current head", "older head" or "head unknown"; never equates two unknown heads.
pub fn code_review_head(review: &Json, current_head: Option<&str>) -> &'static str {
    let head = review.get("headSha").str_nonempty();
    match (head, current_head.filter(|h| !h.is_empty())) {
        (Some(h), Some(c)) if h == c => "current head",
        (Some(_), Some(_)) => "older head",
        _ => "head unknown",
    }
}

fn running(review: &Json) -> bool {
    review.get("status").str() == Some("running")
}

/// Null verdicts await work only while their parent review is running.
pub fn code_review_verdict<'a>(review: &Json, finding: &'a Json) -> &'a str {
    match finding.get("shouldFix").str_nonempty() {
        Some(v) => v,
        None if running(review) => "pending",
        None => "no verdict",
    }
}

pub fn code_review_verification<'a>(review: &Json, finding: &'a Json) -> &'a str {
    match finding.get("verification").str_nonempty() {
        Some(v) => v,
        None if running(review) => "pending",
        None => "not verified",
    }
}

/// Whether the finding counts towards the review's security result: one of its security pass, or one the server
/// marked so.
pub fn code_review_finding_is_security(finding: &Json) -> bool {
    finding.get("security").bool_is(true)
}

pub fn code_review_location(finding: &Json) -> String {
    let Some(path) = finding.get("filePath").str_nonempty() else { return "No location".into() };
    let Some(start) = finding.get("startLine").num() else { return path.to_string() };
    match finding.get("endLine").num() {
        Some(end) if end != start => format!("{path}:{start:.0}-{end:.0}"),
        _ => format!("{path}:{start:.0}"),
    }
}

fn number(review: &Json, field: &str) -> String {
    review.get(field).num().map_or_else(|| "unknown".into(), |n| format!("{n:.0}"))
}

/// Tokens and cost; null usage remains visibly unknown.
pub fn code_review_usage(review: &Json) -> String {
    let cost = review.get("costUsd").num();
    let price = match cost {
        Some(c) => {
            format!("${c:.4}{}", if review.get("costEstimated").bool_is(true) { " estimated" } else { "" })
        }
        None => "Cost unknown".into(),
    };
    let unpriced = review.get("unpricedTurns").int_or(0);
    format!(
        "{} in / {} out; {price}; {unpriced} unpriced turns{}",
        number(review, "inputTokens"),
        number(review, "outputTokens"),
        if unpriced != 0 && cost.is_some() { " (partial cost)" } else { "" }
    )
}

#[derive(Default)]
struct Counts {
    critical: usize,
    high: usize,
    medium: usize,
    low: usize,
    pending: usize,
    no_verdict: usize,
    total: usize,
}

impl Counts {
    fn add(&mut self, review: &Json) {
        let findings = review.get("findings");
        self.total += findings.count();
        for f in findings.items() {
            match f.get("severity").str() {
                Some("critical") => self.critical += 1,
                Some("high") => self.high += 1,
                Some("medium") => self.medium += 1,
                Some("low") => self.low += 1,
                _ => {}
            }
            if strutil::empty(f.get("shouldFix").str()) {
                if running(review) {
                    self.pending += 1;
                } else {
                    self.no_verdict += 1;
                }
            }
        }
    }
    fn text(&self) -> String {
        format!(
            "{} finding{}: {} critical, {} high, {} medium, {} low; {} pending verdict{}; {} without verdict",
            self.total,
            if self.total == 1 { "" } else { "s" },
            self.critical,
            self.high,
            self.medium,
            self.low,
            self.pending,
            if self.pending == 1 { "" } else { "s" },
            self.no_verdict
        )
    }
}

pub fn code_review_counts(review: &Json) -> String {
    let mut c = Counts::default();
    c.add(review);
    c.text()
}

pub fn code_reviews_counts(reviews: &Json) -> String {
    let mut c = Counts::default();
    for r in reviews.items() {
        c.add(r);
    }
    c.text()
}

/// A sum of known nonnegative observations; missing values never become zero.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CodeReviewAmount {
    pub value: f64,
    pub known: usize,
    pub unknown: usize,
}

impl CodeReviewAmount {
    fn add(&mut self, from: CodeReviewAmount) {
        self.value += from.value;
        self.known += from.known;
        self.unknown += from.unknown;
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CodeReviewTotals {
    pub reviews: usize,
    pub findings: usize,
    pub unpriced_turns: usize,
    pub input: CodeReviewAmount,
    pub output: CodeReviewAmount,
    pub cost: CodeReviewAmount,
    pub estimated: bool,
}

fn amount(review: &Json, name: &str) -> CodeReviewAmount {
    match review.get(name).num() {
        Some(n) if n.is_finite() && n >= 0.0 => CodeReviewAmount { value: n, known: 1, unknown: 0 },
        _ => CodeReviewAmount { value: 0.0, known: 0, unknown: 1 },
    }
}

pub fn code_review_totals(review: &Json) -> CodeReviewTotals {
    let cost = amount(review, "costUsd");
    let unpriced = review.get("unpricedTurns").int_or(0);
    CodeReviewTotals {
        reviews: 1,
        findings: review.get("findings").count(),
        unpriced_turns: unpriced.max(0) as usize,
        input: amount(review, "inputTokens"),
        output: amount(review, "outputTokens"),
        cost,
        estimated: cost.known > 0 && review.get("costEstimated").bool_is(true),
    }
}

pub fn code_reviews_totals(reviews: &Json) -> CodeReviewTotals {
    let mut t = CodeReviewTotals::default();
    for review in reviews.items() {
        let r = code_review_totals(review);
        t.reviews += 1;
        t.findings += r.findings;
        t.unpriced_turns += r.unpriced_turns;
        t.input.add(r.input);
        t.output.add(r.output);
        t.cost.add(r.cost);
        t.estimated = t.estimated || r.estimated;
    }
    t
}

/// "N findings", then the severities on one line and the verdicts still owed each on their own.
pub fn code_review_counts_compact(review: &Json) -> String {
    let mut c = Counts::default();
    c.add(review);
    let mut text = format!("{} finding{}", c.total, if c.total == 1 { "" } else { "s" });
    let severities = [(c.critical, "critical"), (c.high, "high"), (c.medium, "medium"), (c.low, "low")];
    let mut first = true;
    for (n, label) in severities {
        if n > 0 {
            text.push_str(&format!("{}{n} {label}", if first { "\n" } else { ", " }));
            first = false;
        }
    }
    for (n, label) in [(c.pending, "pending"), (c.no_verdict, "no verdict")] {
        if n > 0 {
            text.push_str(&format!("\n{n} {label}"));
        }
    }
    text
}

// MARK: - Handling and verdict edits

/// "handled" or "pending"; `None` from a server that does not track it, which cannot change it either.
pub fn code_review_handling(review: &Json) -> Option<&str> {
    review.get("handlingStatus").str().filter(|h| matches!(*h, "handled" | "pending"))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CodeReviewHandlingAction {
    None,
    MarkHandled,
    Reopen,
}

/// What can be done to a stopped review's handling; none while it runs or without `handlingStatus`.
pub fn code_review_handling_action(review: &Json) -> CodeReviewHandlingAction {
    match code_review_handling(review) {
        Some(h) if code_review_can_edit_findings(Some(review)) => {
            if h == "handled" { CodeReviewHandlingAction::Reopen } else { CodeReviewHandlingAction::MarkHandled }
        }
        _ => CodeReviewHandlingAction::None,
    }
}

pub fn code_review_handling_title(action: CodeReviewHandlingAction) -> &'static str {
    match action {
        CodeReviewHandlingAction::MarkHandled => "Mark handled",
        CodeReviewHandlingAction::Reopen => "Reopen",
        CodeReviewHandlingAction::None => "",
    }
}

/// `update_code_review` arguments setting the handling `action` leads to.
pub fn code_review_handling_args(repo: &str, number: i32, review_id: i64, action: CodeReviewHandlingAction) -> Json {
    let mut a = Json::object();
    a.set("repo", repo);
    a.set_num("pr", number as f64);
    a.set_num("reviewId", review_id as f64);
    a.set("handlingStatus", if action == CodeReviewHandlingAction::MarkHandled { "handled" } else { "pending" });
    a
}

/// A review's verdicts can be overruled once it stopped running: a rerun rewrites its findings.
pub fn code_review_can_edit_findings(review: Option<&Json>) -> bool {
    review.is_some_and(|r| !running(r))
}

fn slot_of(list: &mut Json, id: i64) -> Option<&mut Json> {
    list.as_array_mut()?.iter_mut().find(|r| code_review_id(r) == id)
}

/// Folds an answer into `reviews` in place: the review with its id. False, changing nothing, when the answer is
/// malformed or the list does not hold what it replaces.
pub fn code_reviews_replace_review(reviews: &mut Json, review: &Json) -> bool {
    if !review_valid(review) {
        return false;
    }
    match slot_of(reviews, code_review_id(review)) {
        Some(slot) => {
            *slot = review.clone();
            true
        }
        None => false,
    }
}

/// Folds a finding answer into the review `review_id` of `reviews`, replacing the finding with its id.
pub fn code_reviews_replace_finding(reviews: &mut Json, review_id: i64, finding: &Json) -> bool {
    if !finding_valid(finding) {
        return false;
    }
    let slot = slot_of(reviews, review_id)
        .and_then(|r| r.get_mut("findings"))
        .and_then(|f| slot_of(f, code_review_id(finding)));
    match slot {
        Some(slot) => {
            *slot = finding.clone();
            true
        }
        None => false,
    }
}

/// The editor's choices in order; the last, `None`, leaves the verdict or the evidence unstated.
pub const CODE_REVIEW_VERDICT_CHOICES: [Option<&str>; 4] = [Some("fix"), Some("optional"), Some("dismiss"), None];
pub const CODE_REVIEW_VERIFICATION_CHOICES: [Option<&str>; 3] = [Some("confirmed"), Some("plausible"), None];

#[derive(Debug, PartialEq, Eq)]
pub struct CodeReviewDecision {
    pub id: i64,
    pub finding_ref: String,
    pub thread_id: Option<String>,
    pub title: Option<String>,
    pub file_path: Option<String>,
    pub line: Option<i32>,
    pub verdict: Option<String>,
    pub verification: Option<String>,
    pub rationale: Option<String>,
    pub superseded_by: Option<String>,
}

pub fn code_review_decision_parse(row: &Json) -> Option<CodeReviewDecision> {
    Some(CodeReviewDecision {
        id: row.get("id").num().filter(|&id| id > 0.0)? as i64,
        finding_ref: row.get("findingRef").dup_nonempty()?,
        thread_id: row.get("threadId").dup_nonempty(),
        title: row.get("title").dup_nonempty(),
        file_path: row.get("filePath").dup_nonempty(),
        line: row.get("line").num().map(|line| line as i32),
        verdict: row.get("verdict").dup_nonempty(),
        verification: row.get("verification").dup_nonempty(),
        rationale: row.get("rationale").dup_nonempty(),
        superseded_by: row.get("supersededBy").dup_nonempty(),
    })
}

pub fn code_review_decisions_parse(answer: &Json) -> Option<Vec<CodeReviewDecision>> {
    let rows = answer.get("decisions");
    rows.is_array().then(|| rows.items().iter().filter_map(code_review_decision_parse).collect())
}

/// The current review's finding for the claim, when it has one. A suppressed finding can refer to the earlier
/// thread without having a thread of its own.
pub fn code_review_decision_finding(
    decisions: &[CodeReviewDecision], decision: &CodeReviewDecision, review: &Json,
) -> Option<i64> {
    review.get("findings").items().iter().find_map(|finding| {
        let thread = finding.get("threadId").str_nonempty().or_else(|| {
            (finding.get("reconciliation").str() == Some("suppressed"))
                .then(|| finding.get("priorThreadId").str_nonempty()).flatten()
        });
        let same_claim = finding.get("findingRef").str() == Some(&decision.finding_ref)
            || thread.is_some() && decisions.iter().any(|row| {
                row.finding_ref == decision.finding_ref && row.thread_id.as_deref() == thread
            });
        let id = code_review_id(finding);
        (same_claim && id > 0).then_some(id)
    })
}

pub fn code_review_decision_args(
    mut pull: Json, decision_id: i64, finding_id: Option<i64>, verdict: &str, verification: Option<&str>, rationale: &str,
) -> Json {
    pull.set_num("decisionId", decision_id as f64);
    if let Some(id) = finding_id {
        pull.set_num("findingId", id as f64);
    }
    pull.set_str("verdict", Some(verdict));
    pull.set("verification", verification.map_or(Json::Null, Json::from));
    let rationale = strutil::trim(rationale);
    pull.set("rationale", if rationale.is_empty() { Json::Null } else { rationale.into() });
    pull
}

/// "Fix", "Optional", "Dismissed" or "None".
pub fn code_review_verdict_title(verdict: Option<&str>) -> &'static str {
    match verdict {
        Some("fix") => "Fix",
        Some("optional") => "Optional",
        Some("dismiss") => "Dismissed",
        _ => "None",
    }
}

/// "Confirmed", "Plausible" or "None".
pub fn code_review_verification_title(verification: Option<&str>) -> &'static str {
    match verification {
        Some("confirmed") => "Confirmed",
        Some("plausible") => "Plausible",
        _ => "None",
    }
}

/// The choice `value` names; an unknown value counts as none.
fn choice(choices: &[Option<&'static str>], value: Option<&str>) -> Option<&'static str> {
    choices.iter().flatten().copied().find(|c| Some(*c) == value)
}

/// One finding's verdict being overruled. `verdict` and `verification` are among the choices above; `reason` is kept
/// as typed. Not fixing a finding needs a reason and the evidence the server's review outcome asks; only what changed
/// is sent.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CodeReviewFindingEdit {
    pub review_id: i64,
    pub finding_id: i64,
    pub verdict: Option<&'static str>,
    pub verification: Option<&'static str>,
    pub saved_verdict: Option<&'static str>,
    pub saved_verification: Option<&'static str>,
    pub reason: String,
    pub saved_reason: String,
}

impl CodeReviewFindingEdit {
    pub fn new(review: &Json, finding: &Json) -> Self {
        let verdict = choice(&CODE_REVIEW_VERDICT_CHOICES, finding.get("shouldFix").str());
        let verification = choice(&CODE_REVIEW_VERIFICATION_CHOICES, finding.get("verification").str());
        let reason = finding.get("comments").str_or("").to_string();
        CodeReviewFindingEdit {
            review_id: code_review_id(review),
            finding_id: code_review_id(finding),
            verdict,
            verification,
            saved_verdict: verdict,
            saved_verification: verification,
            saved_reason: strutil::trim(&reason).to_string(),
            reason,
        }
    }
    /// Picks a choice by its index; out of range changes nothing.
    pub fn choose_verdict(&mut self, index: usize) {
        if let Some(&c) = CODE_REVIEW_VERDICT_CHOICES.get(index) {
            self.verdict = c;
        }
    }
    pub fn choose_verification(&mut self, index: usize) {
        if let Some(&c) = CODE_REVIEW_VERIFICATION_CHOICES.get(index) {
            self.verification = c;
        }
    }
    pub fn set_reason(&mut self, reason: Option<&str>) {
        self.reason = reason.unwrap_or("").to_string();
    }
    /// Whether the trimmed reason equals `text`.
    fn reason_is(&self, text: &str) -> bool {
        strutil::trim(&self.reason) == text
    }
    fn ruling_unchanged(&self) -> bool {
        self.verdict == self.saved_verdict && self.verification == self.saved_verification
    }
    pub fn dirty(&self) -> bool {
        !self.ruling_unchanged() || !self.reason_is(&self.saved_reason)
    }
    pub fn needs_reason(&self) -> bool {
        matches!(self.verdict, Some("optional" | "dismiss"))
    }
    /// A reason is given, and one of its own once the verdict changed: the saved one argued for the old verdict.
    pub fn has_reason(&self) -> bool {
        if self.reason_is("") {
            return false;
        }
        self.verdict == self.saved_verdict || !self.reason_is(&self.saved_reason)
    }
    /// Any evidence for Optional, Confirmed for Dismissed, none for Fix or no verdict.
    pub fn has_verification(&self) -> bool {
        match self.verdict {
            Some("optional") => self.verification.is_some(),
            Some("dismiss") => self.verification == Some("confirmed"),
            _ => true,
        }
    }
    /// Changed, with the reason and evidence it needs. Rewording the reason of a ruling stored before evidence was
    /// asked leaves that ruling as it stands, so it is not held back.
    pub fn can_save(&self) -> bool {
        if !self.dirty() {
            return false;
        }
        if self.needs_reason() && !self.has_reason() {
            return false;
        }
        self.has_verification() || self.ruling_unchanged()
    }
    pub fn reason_prompt(&self) -> &'static str {
        if self.needs_reason() { "Why it will not be fixed" } else { "Why the verdict is what it is" }
    }
    /// The line under the reason box; `None` when nothing is missing.
    pub fn reason_hint(&self) -> Option<&'static str> {
        self.needs_reason().then_some("A finding left unfixed says why.")
    }
    /// The line under the evidence picker; `None` when nothing is missing.
    pub fn verification_hint(&self) -> Option<&'static str> {
        if self.has_verification() {
            return None;
        }
        Some(if self.verdict == Some("dismiss") {
            "A dismissed finding has to be confirmed refuted."
        } else {
            "Say how well it is established."
        })
    }
    /// `update_code_review_finding` arguments: what changed, null clearing it.
    pub fn args(&self, repo: &str, number: i32) -> Json {
        let mut a = Json::object();
        a.set("repo", repo);
        a.set_num("pr", number as f64);
        a.set_num("reviewId", self.review_id as f64);
        a.set_num("findingId", self.finding_id as f64);
        if self.verdict != self.saved_verdict {
            a.set("shouldFix", Json::string_or_null(self.verdict));
        }
        let said = strutil::trim(&self.reason);
        if said != self.saved_reason {
            a.set("comments", Json::string_or_null(Some(said).filter(|s| !s.is_empty())));
        }
        if self.verification != self.saved_verification {
            a.set("verification", Json::string_or_null(self.verification));
        }
        a
    }
}

/// The edit can be saved and its finding is still in a review of `reviews` that has stopped running.
pub fn code_reviews_allow_saving(reviews: &Json, edit: &CodeReviewFindingEdit) -> bool {
    let review = code_review_find(reviews, edit.review_id);
    if !edit.can_save() || !code_review_can_edit_findings(review) {
        return false;
    }
    review.and_then(|r| code_review_finding(r, edit.finding_id)).is_some()
}
