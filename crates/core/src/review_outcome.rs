//! Port of core/review_outcome.c: what a pull request's code review amounts to, as the server computes it
//! (`reviewOutcome` and `reviewRounds` in the `code_reviews` answer, and `reviewOutcome` again in a verdict save's
//! answer): the outcome and why, whether it is stale or ready, the rounds used against the project's limit, the
//! security pass and the approvals the change's risk asks for. The Code reviews tab draws it above the reviews. No UI
//! here.
//!
//! The types of review_security and review_approvals live here, as they did in review_outcome.h.

use crate::json::Json;
use crate::review_approvals::review_approvals_parse;
use crate::review_security::{review_security_parse, review_security_rank, review_security_rank_title};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ReviewTone {
    #[default]
    Muted,
    Running,
    Ok,
    Warn,
    Danger,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ReviewOutcomeKind {
    #[default]
    Pending,
    Incomplete,
    ChangesRequired,
    Passed,
}

/// One reason the server gives: `effect` is the outcome it alone leads to, or "note" when it only informs (or says
/// none); `message` falls back to the code in words.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReviewReason {
    pub code: String,
    pub effect: String,
    pub message: String,
}

/// One risk category the security pass assessed (`coverage.categories`): whether the change touches it, what was
/// examined and concluded, and how many of its findings fall under it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SecurityCategory {
    pub id: String,
    pub assessment: Option<String>,
    pub applicable: bool,
    pub findings: i32,
}

/// One finding the pass recorded (`coverage.entries`); `start_line` 0 when it names none, `claim` the earlier security
/// claim it raises again, `None` for a new one.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SecurityEntry {
    pub category: Option<String>,
    pub severity: Option<String>,
    pub title: String,
    pub file_path: Option<String>,
    pub claim: Option<String>,
    pub start_line: i32,
}

/// An earlier security claim the pass checked against the current code (`coverage.claims`): `fixed` or `stands`, with
/// its evidence (`None` when it gave none).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SecurityClaim {
    pub finding_ref: String,
    pub status: Option<String>,
    pub evidence: Option<String>,
}

/// The review's findings marked security, and how they and earlier rounds' security claims stand (`counts`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SecurityCounts {
    pub findings: i32,
    pub fix: i32,
    pub optional: i32,
    pub dismissed: i32,
    pub suppressed: i32,
    pub unverified: i32,
}

/// The security pass under the project's policy (`off`, `advisory`, `required`), its result and its own reasons; the
/// rest is its overview (review_security): the tier that made it required, the stage and head it covered, and the
/// coverage record it left (`covered` false until a pass completed with one): how many findings it recorded, and what
/// an incremental pass widened to (`None` when it did not). `policy` and `result` are set whenever `present` is.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReviewSecurity {
    pub present: bool,
    pub blocking: bool,
    pub stale: bool,
    pub covered: bool,
    pub policy: Option<String>,
    pub result: Option<String>,
    pub required_by_risk: Option<String>,
    pub stage: Option<String>,
    pub head_sha: Option<String>,
    pub widened: Option<String>,
    pub reasons: Vec<ReviewReason>,
    pub counts: SecurityCounts,
    pub categories: Vec<SecurityCategory>,
    pub entries: Vec<SecurityEntry>,
    pub claims: Vec<SecurityClaim>,
    pub recorded: i32,
}

/// One approval on record (`Approval`): recorded by a person through Briareus, or read from GitHub (`from_github`,
/// with `user_id` 0). `counted` says whether it counts now; `reason` and `message` say why not.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReviewApproval {
    pub id: i64,
    pub user_id: i64,
    pub from_github: bool,
    pub withdrawn: bool,
    pub counted: bool,
    pub name: Option<String>,
    pub github_login: Option<String>,
    pub head_sha: Option<String>,
    pub at: Option<String>,
    pub note: Option<String>,
    pub withdraw_note: Option<String>,
    pub reason: Option<String>,
    pub message: Option<String>,
}

/// One thing that set the change's risk tier (`risk.reasons`): a sensitive path rule, a size threshold, an unreadable
/// list.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RiskReason {
    pub code: String,
    pub tier: Option<String>,
    pub message: String,
}

/// Whether the people the change's risk calls for approved the reviewed revision; a result apart from the outcome.
/// `head_sha` is the head an approval names, and `review_current` whether a review that has ended covers it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReviewApprovals {
    pub present: bool,
    pub enabled: bool,
    pub review_current: bool,
    pub result: Option<String>,
    pub tier: Option<String>,
    pub explanation: Option<String>,
    pub head_sha: Option<String>,
    pub required: i32,
    pub valid: i32,
    pub missing: i32,
    pub reasons: Vec<ReviewReason>,
    pub risk: Vec<RiskReason>,
    /// Oldest first.
    pub items: Vec<ReviewApproval>,
}

/// The rounds used against the project's `reviewRoundLimit` (0: none), and how many a person granted past it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ReviewRounds {
    pub present: bool,
    pub limit_reached: bool,
    pub limit: i32,
    pub used: i32,
    pub continuations: i32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReviewOutcome {
    pub outcome: ReviewOutcomeKind,
    pub reasons: Vec<ReviewReason>,
    pub stale: bool,
    pub ready: bool,
    pub enforced: bool,
    pub published: bool,
    pub status_retried: bool,
    /// Why GitHub refused the commit status the last time; `None` when it did not.
    pub status_error: Option<String>,
    pub security: ReviewSecurity,
    pub approvals: ReviewApprovals,
    pub rounds: ReviewRounds,
}

/// Which answer the outcome comes from, and so what it replaces: a read replaces both the outcome and the rounds; a
/// verdict save replaces the outcome (and leaves none when it carries none) and keeps the rounds; an approval recorded
/// or withdrawn replaces the outcome, or without one only its approvals, and keeps the rounds; any other save keeps
/// both.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReviewOutcomeSource {
    FromRead,
    FromVerdict,
    FromApproval,
    FromOther,
}

fn object_or_none(value: &Json) -> Option<&Json> {
    value.is_object().then_some(value)
}

fn kept_state(outcome: Option<Json>, rounds: Option<&Json>) -> Json {
    let mut kept = Json::object();
    kept.set("reviewOutcome", outcome.unwrap_or(Json::Null));
    kept.set("reviewRounds", rounds.cloned().unwrap_or(Json::Null));
    kept
}

/// An approval's answer: its outcome replaces the kept one; without one, its requirement replaces the kept outcome's.
fn after_approval(answer: &Json, previous: Option<&Json>) -> Option<Json> {
    let previous = previous.unwrap_or(&crate::json::NULL);
    let outcome = object_or_none(answer.get("reviewOutcome"));
    let approvals = object_or_none(answer.get("approvals"));
    let kept_outcome = object_or_none(previous.get("reviewOutcome"));
    let rounds = object_or_none(previous.get("reviewRounds"));
    let mut next = outcome.or(kept_outcome).cloned();
    if outcome.is_none() {
        if let (Some(next), Some(approvals)) = (next.as_mut(), approvals) {
            next.set("approvals", approvals.clone());
        }
    }
    if next.is_none() && rounds.is_none() {
        return None;
    }
    Some(kept_state(next, rounds))
}

/// The `{ reviewOutcome, reviewRounds }` to keep after `answer`, over `previous`; `None` for none.
pub fn review_outcome_state(answer: &Json, source: ReviewOutcomeSource, previous: Option<&Json>) -> Option<Json> {
    match source {
        ReviewOutcomeSource::FromOther => return previous.cloned(),
        ReviewOutcomeSource::FromApproval => return after_approval(answer, previous),
        _ => {}
    }
    let outcome = object_or_none(answer.get("reviewOutcome"));
    let from = if source == ReviewOutcomeSource::FromRead { answer } else { previous.unwrap_or(&crate::json::NULL) };
    let rounds = object_or_none(from.get("reviewRounds"));
    if outcome.is_none() && rounds.is_none() {
        return None;
    }
    Some(kept_state(outcome.cloned(), rounds))
}

fn outcome_kind(text: Option<&str>) -> Option<ReviewOutcomeKind> {
    Some(match text? {
        "pending" => ReviewOutcomeKind::Pending,
        "incomplete" => ReviewOutcomeKind::Incomplete,
        "changes_required" => ReviewOutcomeKind::ChangesRequired,
        "passed" => ReviewOutcomeKind::Passed,
        _ => return None,
    })
}

/// The server's `reasons` list, every entry with a code.
pub fn review_reasons_parse(list: &Json) -> Vec<ReviewReason> {
    list.items()
        .iter()
        .filter_map(|r| {
            let code = r.get("code").str_nonempty()?;
            let effect = r.get("effect").str_nonempty().unwrap_or("note");
            let message = r.get("message").str_nonempty().map_or_else(|| code.replace('_', " "), str::to_string);
            Some(ReviewReason { code: code.to_string(), effect: effect.to_string(), message })
        })
        .collect()
}

fn rounds_parse(j: &Json) -> ReviewRounds {
    if !j.is_object() || j.get("used").num().is_none() {
        return ReviewRounds::default();
    }
    ReviewRounds {
        present: true,
        used: j.get("used").int_or(0),
        limit: j.get("limit").int_or(0),
        limit_reached: j.get("limitReached").bool_is(true),
        continuations: j.get("continuations").int_or(0),
    }
}

/// Reads what [`review_outcome_state`] kept; `None` while it holds no outcome this client knows (an older server, or
/// nothing read yet).
pub fn review_outcome_parse(state: &Json) -> Option<ReviewOutcome> {
    let o = state.get("reviewOutcome");
    let status = o.get("status");
    if !o.is_object() {
        return None;
    }
    Some(ReviewOutcome {
        outcome: outcome_kind(o.get("outcome").str())?,
        reasons: review_reasons_parse(o.get("reasons")),
        stale: o.get("stale").bool_is(true),
        ready: o.get("ready").bool_is(true),
        enforced: o.get("enforced").bool_is(true),
        published: status.get("published").bool_is(true),
        status_error: status.get("error").dup_nonempty(),
        status_retried: !status.get("retryAt").is_null(),
        security: review_security_parse(o.get("security")),
        approvals: review_approvals_parse(o.get("approvals")),
        rounds: rounds_parse(state.get("reviewRounds")),
    })
}

/// What a screen keeps of a pull request's review: `state` as [`review_outcome_state`] leaves it after `answer`, and
/// `outcome` read from it (`None` while it holds none this client knows).
pub fn review_outcome_keep(
    state: &mut Option<Json>,
    outcome: &mut Option<ReviewOutcome>,
    answer: &Json,
    source: ReviewOutcomeSource,
) {
    let next = review_outcome_state(answer, source, state.as_ref());
    *outcome = next.as_ref().and_then(review_outcome_parse);
    *state = next;
}

/// Drops both, leaving them `None`.
pub fn review_outcome_drop(state: &mut Option<Json>, outcome: &mut Option<ReviewOutcome>) {
    *state = None;
    *outcome = None;
}

pub fn review_outcome_title(kind: ReviewOutcomeKind) -> &'static str {
    match kind {
        ReviewOutcomeKind::Pending => "Pending",
        ReviewOutcomeKind::Incomplete => "Incomplete",
        ReviewOutcomeKind::ChangesRequired => "Changes required",
        ReviewOutcomeKind::Passed => "Passed",
    }
}

pub fn review_outcome_tone(kind: ReviewOutcomeKind) -> ReviewTone {
    match kind {
        ReviewOutcomeKind::Pending => ReviewTone::Running,
        ReviewOutcomeKind::Incomplete => ReviewTone::Warn,
        ReviewOutcomeKind::ChangesRequired => ReviewTone::Danger,
        ReviewOutcomeKind::Passed => ReviewTone::Ok,
    }
}

pub fn review_reason_is_note(reason: &ReviewReason) -> bool {
    reason.effect == "note"
}

pub fn review_reason_tone(reason: &ReviewReason) -> ReviewTone {
    match reason.effect.as_str() {
        "changes_required" | "failed" => ReviewTone::Danger,
        "incomplete" => ReviewTone::Warn,
        "pending" => ReviewTone::Running,
        _ => ReviewTone::Muted,
    }
}

/// The reasons, those that block or explain first and the notes after, each in the server's order.
pub fn review_reasons_listed(reasons: &[ReviewReason]) -> Vec<&ReviewReason> {
    let (notes, others): (Vec<&ReviewReason>, Vec<&ReviewReason>) = reasons.iter().partition(|r| review_reason_is_note(r));
    others.into_iter().chain(notes).collect()
}

/// Why the outcome is out of date, when it is; `None` when it is not stale.
pub fn review_outcome_stale_note(o: &ReviewOutcome) -> Option<&'static str> {
    if !o.stale {
        return None;
    }
    // Past the round limit no review of the new revision runs until a person grants one more round.
    if o.rounds.present && o.rounds.limit_reached {
        return Some(
            "The pull request moved on from the reviewed revision, and its review rounds are used: no review runs until one more round is granted.",
        );
    }
    Some("The pull request moved on from the reviewed revision.")
}

/// An enforced outcome whose commit status GitHub does not carry yet; `None` when there is nothing to say.
pub fn review_outcome_status_note(o: &ReviewOutcome) -> Option<String> {
    if !o.enforced || o.published {
        return None;
    }
    Some(match &o.status_error {
        None => "Not yet published to GitHub as the briareus/code-review status.".into(),
        Some(e) if o.status_retried => {
            format!("Publishing the briareus/code-review status failed and is being retried: {e}")
        }
        Some(e) => format!("GitHub refused the briareus/code-review status, and it is not retried: {e}"),
    })
}

/// Said once the review passed and the approvals it needs are in; `None` otherwise.
pub fn review_outcome_ready_note(o: &ReviewOutcome) -> Option<&'static str> {
    o.ready.then_some("Review passed and the approvals it needs are in.")
}

/// Shown only when the project asks for a pass at all.
pub fn review_security_shown(s: &ReviewSecurity) -> bool {
    s.present && s.result.as_deref() != Some("not_required")
}

/// "Passed · required" and the like.
pub fn review_security_line(s: &ReviewSecurity) -> String {
    let said = review_security_rank_title(review_security_rank(Some(s)));
    let held = if s.policy.as_deref() == Some("required") || s.blocking {
        "required"
    } else if s.policy.as_deref() == Some("off") {
        "off"
    } else {
        "advisory"
    };
    format!("{said} \u{b7} {held}")
}

pub fn review_security_tone(s: &ReviewSecurity) -> ReviewTone {
    match s.result.as_deref() {
        Some("passed") => ReviewTone::Ok,
        Some("failed") => ReviewTone::Danger,
        Some("incomplete" | "not_run") => ReviewTone::Warn,
        _ => ReviewTone::Running,
    }
}

/// "2 of 3 rounds", "4 rounds" without a limit, with any rounds granted past it.
pub fn review_rounds_line(r: &ReviewRounds) -> String {
    let mut text = if r.limit > 0 {
        format!("{} of {} round{}", r.used, r.limit, if r.limit == 1 { "" } else { "s" })
    } else {
        format!("{} round{}", r.used, if r.used == 1 { "" } else { "s" })
    };
    if r.continuations > 0 {
        text.push_str(&format!(" \u{b7} {} granted past the limit", r.continuations));
    }
    text
}

pub fn review_rounds_tone(r: &ReviewRounds) -> ReviewTone {
    if r.limit_reached { ReviewTone::Warn } else { ReviewTone::Muted }
}
