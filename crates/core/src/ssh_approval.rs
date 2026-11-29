//! Port of core/ssh_approval.c: the SSH commands (and uploads) an agent asks an operator to approve.
//!
//! Memory-only, connection-owned queues partitioned by the complete device/project scope. Rows retain only public
//! review metadata. Unknown write outcomes remain interlocked until disconnect.

use crate::api::{ApiError, api_error_description};
use crate::json::{Json, NULL};
use crate::models::Device;

const SENDING: &str = "Sending decision; do not submit it again.";
const UNCERTAIN: &str = "Outcome unknown. Check this request on the server; this decision will not be resubmitted.";
const REFUSED: &str =
    "Decision refused. Refresh to check current state; review on the server before taking further action.";

#[derive(Clone, Debug, PartialEq)]
pub struct SshApprovalQueue {
    pub scope: String,
    pub error: Option<String>,
    /// `{id: {request, result?}}`.
    pub rows: Json,
    /// ID-only tombstones `{id: result}`, retained across metadata refusals.
    pub decisions: Json,
    pub fresh: bool,
    pub retry_until: f64,
    pub generation: u64,
}

impl SshApprovalQueue {
    pub fn new(scope: &str) -> SshApprovalQueue {
        SshApprovalQueue {
            scope: scope.to_string(),
            error: None,
            rows: Json::object(),
            decisions: Json::object(),
            fresh: false,
            retry_until: 0.0,
            generation: 0,
        }
    }
}

/// The queue for `scope`, made (first in the list) when there is none.
pub fn ssh_approval_queue<'a>(queues: &'a mut Vec<SshApprovalQueue>, scope: &str) -> &'a mut SshApprovalQueue {
    let at = match queues.iter().position(|q| q.scope == scope) {
        Some(at) => at,
        None => {
            queues.insert(0, SshApprovalQueue::new(scope));
            0
        }
    };
    &mut queues[at]
}

/// Retains connection interlocks and cooldowns, treating transferred in-flight decisions as uncertain.
pub fn ssh_approval_retain(q: &mut SshApprovalQueue, old: &SshApprovalQueue) {
    if std::ptr::eq(q, old) {
        return;
    }
    q.retry_until = q.retry_until.max(old.retry_until);
    for (id, result) in old.decisions.entries() {
        let result = result.str();
        let kept = if result == Some(SENDING) { Some(UNCERTAIN) } else { result };
        q.decisions.set_str(id, kept);
    }
}

/// The row of request `id` (`{request, result?}`); null without one.
pub fn ssh_approval_row<'a>(q: Option<&'a SshApprovalQueue>, id: &str) -> &'a Json {
    q.map_or(&NULL, |q| q.rows.get(id))
}

fn text<'a>(r: &'a Json, key: &str) -> &'a str {
    r.get(key).str_or("")
}

pub fn ssh_approval_elevated(request: &Json) -> bool {
    request.get("sudo").bool_is(true)
}

pub fn ssh_approval_action_label(r: &Json) -> &'static str {
    if !r.get("upload").is_null() {
        return "Approve upload";
    }
    if ssh_approval_elevated(r) { "Run as root" } else { "Run command" }
}

fn pending(r: &Json, now: f64) -> bool {
    let expires = r.get("expiresAt").num_or(0.0);
    text(r, "status") == "pending" && expires.is_finite() && expires > now * 1000.0
}

fn scoped(r: &Json, d: &Device) -> bool {
    if !d.can_manage() {
        return false;
    }
    d.repos.is_empty() || d.repos.iter().any(|repo| repo == text(r, "repo"))
}

/// Whether `r`, as displayed, may be decided now: a fresh, cooled-down queue, a device that manages its project, a
/// request still pending, unchanged since it was read, and not decided before.
pub fn ssh_approval_eligible(q: Option<&SshApprovalQueue>, r: &Json, d: &Device, now: f64) -> bool {
    let Some(q) = q else { return false };
    if !q.fresh || q.retry_until > now || !scoped(r, d) || !pending(r, now) {
        return false;
    }
    let row = ssh_approval_row(Some(q), text(r, "id"));
    row.get("request").equal(r) && q.decisions.get(text(r, "id")).is_null()
}

/// The decision body; `None` without an id or for a decision other than approve or deny.
pub fn ssh_approval_body(id: Option<&str>, decision: &str) -> Option<Json> {
    let id = id.filter(|i| !i.is_empty())?;
    if decision != "approve" && decision != "deny" {
        return None;
    }
    let mut body = Json::object();
    body.set("id", id);
    body.set("decision", decision);
    Some(body)
}

/// The public review metadata of a request; no secret or file content fields are copied.
fn public_request(r: &Json) -> Option<Json> {
    if ["id", "repo", "jobId", "command", "host", "status"].iter().any(|k| text(r, k).is_empty()) {
        return None;
    }
    let mut out = Json::object();
    const KEYS: [&str; 16] = [
        "id",
        "repo",
        "jobId",
        "sessionTitle",
        "serverId",
        "serverLabel",
        "host",
        "port",
        "username",
        "command",
        "status",
        "createdAt",
        "expiresAt",
        "timeoutSeconds",
        "sudo",
        "unattended",
    ];
    for key in KEYS {
        out.set(key, r.get(key).clone());
    }
    let upload = r.get("upload");
    if !upload.is_null() {
        let mut u = Json::object();
        for field in ["sourcePath", "destination", "size", "sha256"] {
            u.set(field, upload.get(field).clone());
        }
        out.set("upload", u);
    }
    Some(out)
}

/// Reads a `requests` answer for the read started at `generation`; false, changing nothing, for a stale or malformed
/// one.
pub fn ssh_approval_read(q: &mut SshApprovalQueue, answer: &Json, generation: u64) -> bool {
    if generation != q.generation {
        return false;
    }
    let requests = answer.get("requests");
    if !requests.is_array() {
        return false;
    }
    let mut rows = Json::object();
    for r in requests.items().iter().filter_map(public_request) {
        let id = text(&r, "id").to_string();
        let result = q.decisions.get(&id).clone();
        let mut row = Json::object();
        row.set("request", r);
        if !result.is_null() {
            row.set("result", result);
        }
        rows.set(&id, row);
    }
    // Keep submitted/uncertain actions reviewable even when they leave the pending list.
    for (id, old) in q.rows.entries() {
        if old.get("result").is_null() || !rows.get(id).is_null() {
            continue;
        }
        let mut retained = old.clone();
        if let Some(r) = retained.get_mut("request") {
            r.set("status", "not in pending list");
        }
        rows.set(id, retained);
    }
    q.rows = rows;
    q.fresh = true;
    q.generation += 1;
    q.error = None;
    true
}

fn fail(q: &mut SshApprovalQueue, status: i32, retry_after: f64, description: String, now: f64) {
    q.fresh = false;
    q.generation += 1;
    let mut retry = retry_after;
    if !retry.is_finite() || retry < 0.0 {
        retry = if status == 429 { 60.0 } else { 7.0 };
    }
    q.retry_until = q.retry_until.max(now + retry);
    q.error = Some(description);
    if matches!(status, 401 | 403 | 404) {
        q.rows = Json::object();
    }
}

/// A failed read: the queue is stale and cools down; access refusals redact its metadata.
pub fn ssh_approval_failure(q: &mut SshApprovalQueue, error: &ApiError, now: f64) {
    fail(q, error.status, error.retry_after, error.description(), now);
}

fn set_result(q: &mut SshApprovalQueue, id: &str, message: &str) {
    q.decisions.set(id, message);
    if let Some(row) = q.rows.get_mut(id).filter(|r| r.is_object()) {
        row.set("result", message);
    }
}

/// Starts sending a decision on `displayed`; false when it may not be decided.
pub fn ssh_approval_begin(q: &mut SshApprovalQueue, displayed: &Json, device: &Device, now: f64) -> bool {
    if !ssh_approval_eligible(Some(q), displayed, device, now) {
        return false;
    }
    set_result(q, text(displayed, "id"), SENDING);
    q.generation += 1;
    true
}

/// The outcome of sending a decision on `sent`: `ok` with the server's `answer`, or the `error` it failed with.
pub fn ssh_approval_finish(
    q: &mut SshApprovalQueue,
    sent: &Json,
    ok: bool,
    answer: &Json,
    error: Option<&ApiError>,
    now: f64,
) {
    let id = text(sent, "id");
    let r = answer.get("request");
    let status = text(r, "status");
    let matched = text(r, "id") == id;
    let completed = matches!(status, "running" | "denied" | "completed" | "failed");
    q.generation += 1;
    if ok && matched && completed {
        let mut updated = sent.clone();
        updated.set("status", status);
        if let Some(row) = q.rows.get_mut(id).filter(|r| r.is_object()) {
            row.set("request", updated);
        }
        set_result(q, id, status);
        return;
    }
    // Even definite refusals require a fresh review; uncertain results are never retried.
    let refused = !ok && error.is_some_and(ApiError::is_refusal);
    set_result(q, id, if refused { REFUSED } else { UNCERTAIN });
    // A decision's 404 means this item vanished, rather than loss of the entire list.
    let (status, retry_after) = error.map_or((0, -1.0), |e| (if e.status == 404 { 400 } else { e.status }, e.retry_after));
    fail(q, status, retry_after, api_error_description(error), now);
}

/// How many requests wait on a decision.
pub fn ssh_approval_waiting(q: Option<&SshApprovalQueue>, now: f64) -> usize {
    let Some(q) = q.filter(|q| q.fresh) else { return 0 };
    q.rows.entries().filter(|(_, row)| pending(row.get("request"), now)).count()
}

/// The request in full, as the operator reviews it.
pub fn ssh_approval_detail(r: &Json, now: f64) -> String {
    let status = if pending(r, now) {
        "pending"
    } else if text(r, "status") == "pending" {
        "expired"
    } else {
        text(r, "status")
    };
    let mut s = format!(
        "SSH approval{}\nServer: {} (ID {:.0})\n{}@{}:{}\nProject: {}\nSession: {} ({})\nRequest: {}\nStatus: {}\nExpires: {:.0} (Unix milliseconds)\nTimeout: {} seconds\n",
        if ssh_approval_elevated(r) { " as root" } else { "" },
        text(r, "serverLabel"),
        r.get("serverId").num_or(0.0),
        text(r, "username"),
        text(r, "host"),
        r.get("port").int_or(22),
        text(r, "repo"),
        text(r, "sessionTitle"),
        text(r, "jobId"),
        text(r, "id"),
        status,
        r.get("expiresAt").num_or(0.0),
        r.get("timeoutSeconds").int_or(0),
    );
    // The contract does not report permissionMode on a pending request; do not infer ask/allow.
    s.push_str(if r.get("unattended").bool_is(true) {
        "Asked in an unattended turn; operator approval required.\n"
    } else {
        "Operator approval required.\n"
    });
    s.push_str("Server permission mode is not reported by the approval API.\n");
    let u = r.get("upload");
    if !u.is_null() {
        s.push_str(&format!(
            "Upload: {}\nDestination: {}\nSize: {:.0} bytes\nSHA256: {}\nAtomic replacement, mode 0600\n",
            text(u, "sourcePath"),
            text(u, "destination"),
            u.get("size").num_or(0.0),
            text(u, "sha256")
        ));
    }
    s.push('\n');
    s.push_str(text(r, "command"));
    s
}
