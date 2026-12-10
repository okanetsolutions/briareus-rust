//! The project-level review quality summary.

use crate::json::Json;

#[derive(Debug, PartialEq)]
pub struct ReviewQuality {
    pub since: String,
    pub until: String,
    pub reviews: i32,
    pub claims: i32,
    pub unruled: i32,
    /// Fix, optional and dismissed.
    pub verdicts: [i32; 3],
    /// One, two, three, and four or more rounds.
    pub rounds: [i32; 4],
    pub findings: i32,
    /// Adopted, suppressed and revisited.
    pub repeats: [i32; 3],
    pub cost_usd: f64,
    pub cost_estimated: bool,
    pub verdict_wait_ms: Option<f64>,
    pub approval_wait_ms: Option<f64>,
    pub waiting_for_approval: i32,
    pub caveats: Vec<String>,
}

pub fn review_quality_parse(answer: &Json) -> Option<ReviewQuality> {
    let q = answer.get("quality");
    let d = q.get("dispositions");
    let verdicts = d.get("byVerdict");
    let rounds = q.get("rounds").get("perPull");
    let repeats = q.get("repeats");
    let reconciliation = repeats.get("byReconciliation");
    let cost = q.get("cost");
    let waiting = q.get("waiting");
    Some(ReviewQuality {
        since: q.get("since").dup_nonempty()?,
        until: q.get("until").dup_nonempty()?,
        reviews: q.get("reviews").get("total").int_or(0),
        claims: d.get("claims").int_or(0),
        unruled: d.get("unruled").int_or(0),
        verdicts: ["fix", "optional", "dismiss"].map(|key| verdicts.get(key).int_or(0)),
        rounds: ["1", "2", "3", "4+"].map(|key| rounds.get(key).int_or(0)),
        findings: repeats.get("findings").int_or(0),
        repeats: ["adopted", "suppressed", "revisit"].map(|key| reconciliation.get(key).int_or(0)),
        cost_usd: cost.get("usd").num_or(0.0),
        cost_estimated: cost.get("estimated").bool_is(true),
        verdict_wait_ms: waiting.get("verdicts").get("medianMs").num(),
        approval_wait_ms: waiting.get("approvals").get("medianMs").num(),
        waiting_for_approval: waiting.get("now").get("forApproval").get("count").int_or(0),
        caveats: q.get("caveats").items().iter().filter_map(Json::dup_nonempty).collect(),
    })
}
