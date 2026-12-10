//! Port of core/review_approvals.c: the human approvals a pull request's risk asks for, beyond the counts the review
//! outcome shows (`reviewOutcome.approvals`, the server's `ApprovalRequirement`): what set the risk tier, every approval
//! on record with whether it counts and why not, and the two writes a person makes, recording their approval of the
//! reviewed head (`approve_pull`) and withdrawing one of their own (`withdraw_pull_approval`). No UI here.

use crate::ci::prefix_bytes;
use crate::json::Json;
use crate::review_outcome::{ReviewApproval, ReviewApprovals, ReviewTone, RiskReason, review_reasons_parse};
use crate::strutil;

/// The notes kept with an approval or a withdrawal are held to the server's 2000 characters.
pub const REVIEW_APPROVAL_NOTE_LIMIT: usize = 2000;

fn whole(value: &Json) -> i64 {
    value.num_or(0.0) as i64
}

fn approval_parse(j: &Json) -> Option<ReviewApproval> {
    let id = j.get("id").num()?;
    let by = j.get("by");
    Some(ReviewApproval {
        id: id as i64,
        user_id: whole(by.get("userId")),
        from_github: j.get("source").str() == Some("github"),
        name: by.get("name").dup_nonempty(),
        github_login: by.get("githubLogin").dup_nonempty(),
        head_sha: j.get("headSha").dup_nonempty(),
        at: j.get("at").dup_nonempty(),
        note: j.get("note").dup_nonempty(),
        withdraw_note: j.get("withdrawNote").dup_nonempty(),
        withdrawn: j.get("withdrawnAt").str_nonempty().is_some(),
        counted: j.get("counted").bool_is(true),
        reason: j.get("reason").dup_nonempty(),
        message: j.get("message").dup_nonempty(),
    })
}

fn risk_parse(j: &Json) -> Option<RiskReason> {
    let code = j.get("code").str_nonempty()?;
    Some(RiskReason {
        code: code.to_string(),
        tier: j.get("tier").dup_nonempty(),
        message: j.get("message").str_nonempty().map_or_else(|| code.replace('_', " "), str::to_string),
    })
}

/// Reads `approvals`, which stays empty (`present` false) for anything but a requirement with a result.
pub fn review_approvals_parse(j: &Json) -> ReviewApprovals {
    let Some(result) = j.get("result").str_nonempty().filter(|_| j.is_object()) else {
        return ReviewApprovals::default();
    };
    ReviewApprovals {
        present: true,
        result: Some(result.to_string()),
        enabled: j.get("enabled").bool_is(true),
        review_current: j.get("reviewCurrent").bool_is(true),
        tier: j.get("tier").dup_nonempty(),
        explanation: j.get("explanation").dup_nonempty(),
        head_sha: j.get("headSha").dup_nonempty(),
        required: j.get("required").int_or(0),
        valid: j.get("valid").int_or(0),
        missing: j.get("missing").int_or(0),
        reasons: review_reasons_parse(j.get("reasons")),
        risk: j.get("risk").get("reasons").items().iter().filter_map(risk_parse).collect(),
        items: j.get("approvals").items().iter().filter_map(approval_parse).collect(),
    }
}

/// Reads the approval requirement shared by the dedicated GET and the approval writes.
pub fn pull_approvals_parse(answer: &Json) -> Option<ReviewApprovals> {
    let approvals = answer.get("approvals");
    let approvals = if approvals.is_object() { approvals } else { answer.get("reviewOutcome").get("approvals") };
    let requirement = review_approvals_parse(approvals);
    requirement.present.then_some(requirement)
}

fn not_required(a: &ReviewApprovals) -> bool {
    a.result.as_deref() == Some("not_required")
}

/// Shown while a policy is on and the change's tier asks for approvals, or approvals are on record: a push that
/// lowered the tier leaves the earlier ones listed.
pub fn review_approvals_shown(a: &ReviewApprovals) -> bool {
    a.present && a.enabled && (!not_required(a) || !a.items.is_empty())
}

/// "1 of 2 approvals · high risk", or "None needed · low risk".
pub fn review_approvals_line(a: &ReviewApprovals) -> String {
    let count = if not_required(a) {
        "None needed".to_string()
    } else {
        format!("{} of {} approval{}", a.valid, a.required, if a.required == 1 { "" } else { "s" })
    };
    match &a.tier {
        Some(tier) => format!("{count} \u{b7} {tier} risk"),
        None => count,
    }
}

pub fn review_approvals_tone(a: &ReviewApprovals) -> ReviewTone {
    if a.result.as_deref() == Some("satisfied") {
        return ReviewTone::Ok;
    }
    if not_required(a) { ReviewTone::Muted } else { ReviewTone::Warn }
}

/// Whether user `me` already has an approval that counts for `head`.
fn approved_by(a: &ReviewApprovals, me: i64, head: &str) -> bool {
    a.items.iter().any(|x| x.counted && x.user_id == me && x.head_sha.as_deref() == Some(head))
}

/// Approve is offered while the requirement asks for people, a review that has ended covers the head it names, and no
/// approval of user `me` already counts for that head. `me` 0 (a server that does not say who the token is) offers it.
pub fn review_approvals_can_approve(a: &ReviewApprovals, me: i64) -> bool {
    if !a.present || !a.enabled || not_required(a) || !a.review_current {
        return false;
    }
    let Some(head) = &a.head_sha else { return false };
    me == 0 || !approved_by(a, me, head)
}

/// What approving means, said before it is sent: it counts for the reviewed head alone.
pub fn review_approvals_approve_consequence(a: &ReviewApprovals) -> String {
    let head = a.head_sha.as_deref().map_or("this head", |h| prefix_bytes(h, 7));
    format!("Your approval counts for {head} only, and stops counting once the pull request moves on.")
}

/// The approval with `id`; `None` when none is on record.
pub fn review_approvals_find(a: &ReviewApprovals, id: i64) -> Option<&ReviewApproval> {
    a.items.iter().find(|x| x.id == id)
}

/// Who gave it: the person's name, else the GitHub account as `@login`.
pub fn review_approval_who(a: &ReviewApproval) -> String {
    if let Some(name) = &a.name {
        return name.clone();
    }
    a.github_login.as_ref().map_or_else(|| "Someone".into(), |l| format!("@{l}"))
}

/// "Counts", "Withdrawn", or why it does not count in the server's words.
pub fn review_approval_state(a: &ReviewApproval) -> String {
    if a.counted {
        return "Counts".into();
    }
    if a.withdrawn {
        return "Withdrawn".into();
    }
    if let Some(m) = &a.message {
        return m.clone();
    }
    a.reason.as_ref().map_or_else(|| "Does not count".into(), |r| r.replace('_', " "))
}

pub fn review_approval_tone(a: &ReviewApproval) -> ReviewTone {
    if a.counted { ReviewTone::Ok } else { ReviewTone::Muted }
}

/// "on GitHub · 1a2b3c4" for one read from GitHub, the head it approves in short; empty when there is neither.
pub fn review_approval_detail(a: &ReviewApproval) -> String {
    let mut text = String::new();
    if a.from_github {
        text.push_str("on GitHub");
    }
    if let Some(head) = &a.head_sha {
        if !text.is_empty() {
            text.push_str(" \u{b7} ");
        }
        text.push_str(prefix_bytes(head, 7));
    }
    text
}

/// Only its approver withdraws one recorded in Briareus; one read from GitHub is dismissed there. With `me` 0 every
/// approval recorded here is offered, and the server refuses another person's.
pub fn review_approval_can_withdraw(a: &ReviewApproval, me: i64) -> bool {
    if a.from_github || a.withdrawn {
        return false;
    }
    me == 0 || a.user_id == 0 || a.user_id == me
}

/// What withdrawing means, said before it is sent.
pub fn review_approval_withdraw_consequence() -> &'static str {
    "It stays on record and no longer counts."
}

fn args(repo: &str, number: i32, note: Option<&str>) -> Json {
    let mut o = Json::object();
    o.set("repo", repo);
    o.set_num("pr", number as f64);
    let trimmed = strutil::trim(note.unwrap_or(""));
    if !trimmed.is_empty() {
        o.set("note", trimmed);
    }
    o
}

/// The approve body, with the note trimmed and left out when empty. It names exactly `head_sha`, the head the
/// requirement was computed for, which the server refuses once the pull request has moved on.
pub fn review_approval_approve_args(repo: &str, number: i32, head_sha: &str, note: Option<&str>) -> Json {
    let mut o = args(repo, number, note);
    o.set("headSha", head_sha);
    o
}

/// The withdraw body, with the note trimmed and left out when empty.
pub fn review_approval_withdraw_args(repo: &str, number: i32, approval_id: i64, note: Option<&str>) -> Json {
    let mut o = args(repo, number, note);
    o.set_num("approvalId", approval_id as f64);
    o
}

/// A refusal saying the kept requirement is out of date (`head_moved`, `review_not_current`, `review_running`): the
/// reviews are read again so Approve follows the head the server has.
pub fn review_approval_rereads(code: Option<&str>) -> bool {
    matches!(code, Some("head_moved" | "review_not_current" | "review_running"))
}
