//! Port of tests/core_ssh_approval_tests.c.

mod c_header;

use briareus_core::Json;
use briareus_core::api::{ApiError, ApiErrorKind};
use briareus_core::json::NULL;
use briareus_core::models::Device;
use briareus_core::ssh_approval::*;

fn device() -> Device {
    Device { permission: "manage".into(), ..Default::default() }
}
fn requests() -> Json {
    Json::parse_str(&c_header::macro_text(c_header::SSH_APPROVAL_H, "SSH_REQUESTS")).unwrap()
}
fn request(q: &SshApprovalQueue) -> Json {
    ssh_approval_row(Some(q), "fake-request").get("request").clone()
}
fn load(q: &mut SshApprovalQueue) {
    let generation = q.generation;
    assert!(ssh_approval_read(q, &requests(), generation));
}
fn http(status: i32, message: &str, retry_after: f64) -> ApiError {
    ApiError::new(ApiErrorKind::Http, status, Some(message), retry_after)
}

#[test]
fn ssh_approval_public_metadata_and_elevation() {
    let mut queues = Vec::new();
    let q: *const SshApprovalQueue = ssh_approval_queue(&mut queues, "device/project");
    assert!(std::ptr::eq(ssh_approval_queue(&mut queues, "device/project"), q));
    assert_eq!(queues.len(), 1);
    assert_eq!(ssh_approval_queue(&mut queues, "other").scope, "other");
    assert_eq!(queues.len(), 2);
    let q = ssh_approval_queue(&mut queues, "device/project");
    load(q);
    assert!(!ssh_approval_elevated(&request(q)));
    assert_eq!(ssh_approval_waiting(Some(q), 1000.0), 1);
    assert!(ssh_approval_detail(&request(q), 1000.0).contains("(ID 7)"));
    let mut answer = requests();
    {
        let r = answer.get_mut("requests").unwrap().at_mut(0).unwrap();
        r.set_num("serverId", 1793198400000.0);
        r.set_bool("sudo", true);
        r.set_bool("unattended", true);
        r.set("password", "never-render-this");
        r.set("privateKey", "never-render-this");
        r.set(
            "upload",
            Json::parse_str(r#"{"sourcePath":"/fixture/report","destination":"/tmp/report","size":123,"sha256":"fixture-hash","contents":"never-render-this"}"#)
                .unwrap(),
        );
    }
    let generation = q.generation;
    assert!(ssh_approval_read(q, &answer, generation));
    assert!(ssh_approval_elevated(&request(q)));
    assert_eq!(ssh_approval_action_label(&request(q)), "Approve upload");
    let detail = ssh_approval_detail(&request(q), 1000.0);
    for part in [
        "(ID 1793198400000)",
        "as root",
        "printf fixture",
        "/fixture/report",
        "/tmp/report",
        "123 bytes",
        "fixture-hash",
        "operator@fixture.invalid:22",
        "fake-session",
        "fake-request",
    ] {
        assert!(detail.contains(part), "{part}");
    }
    assert!(!detail.contains("never-render-this"));
    assert!(!q.rows.serialize(true).contains("never-render-this"));
    answer.get_mut("requests").unwrap().at_mut(0).unwrap().set_bool("sudo", false);
    let generation = q.generation;
    assert!(ssh_approval_read(q, &answer, generation));
    assert!(!ssh_approval_elevated(&request(q)));
    assert!(ssh_approval_detail(&request(q), 4102444801.0).contains("expired"));
    answer.get_mut("requests").unwrap().push(Json::object());
    let generation = q.generation;
    assert!(ssh_approval_read(q, &answer, generation));
    assert_eq!(q.rows.count(), 1);
    let generation = q.generation;
    assert!(!ssh_approval_read(q, &Json::object(), generation));
    // ssh_approval_free has no counterpart: dropping the list releases every queue.
}

#[test]
fn ssh_approval_eligibility_and_outcome_interlocks() {
    let device = device();
    let mut q = SshApprovalQueue::new("scope");
    load(&mut q);
    let r = request(&q);
    assert!(ssh_approval_eligible(Some(&q), &r, &device, 1000.0));
    let read = Device { permission: "read".into(), ..Default::default() };
    assert!(!ssh_approval_eligible(Some(&q), &r, &read, 1000.0));
    let mut limited = Device { permission: "manage".into(), repos: vec!["other/repo".into()], ..Default::default() };
    assert!(!ssh_approval_eligible(Some(&q), &r, &limited, 1000.0));
    limited.repos[0] = "one/repo".into();
    assert!(ssh_approval_eligible(Some(&q), &r, &limited, 1000.0));
    assert!(!ssh_approval_eligible(Some(&q), &r, &device, 4102444800.0));
    assert!(!ssh_approval_eligible(None, &r, &device, 1000.0));
    let mut stale = r.clone();
    stale.set("command", "changed");
    assert!(!ssh_approval_begin(&mut q, &stale, &device, 1000.0));
    let sent = r.clone();
    let old = q.generation;
    assert!(ssh_approval_begin(&mut q, &r, &device, 1000.0));
    assert!(!ssh_approval_begin(&mut q, &r, &device, 1000.0));
    assert!(!ssh_approval_read(&mut q, &requests(), old));
    let answer = Json::parse_str(r#"{"request":{"id":"fake-request","status":"running"}}"#).unwrap();
    ssh_approval_finish(&mut q, &sent, true, &answer, None, 1000.0);
    assert_eq!(ssh_approval_waiting(Some(&q), 1000.0), 0);
    let generation = q.generation;
    assert!(ssh_approval_read(&mut q, &Json::parse_str(r#"{"requests":[]}"#).unwrap(), generation));
    assert_eq!(q.rows.count(), 1);
    // Every consequential result remains interlocked after a fresh read and independent scope changes.
    for status in ["denied", "completed", "failed", "pending"] {
        q.rows = Json::object();
        q.decisions = Json::object();
        load(&mut q);
        let shown = request(&q);
        assert!(ssh_approval_begin(&mut q, &shown, &device, 1000.0));
        let mut answer = Json::object();
        let mut reply = Json::object();
        reply.set("id", "fake-request");
        reply.set("status", status);
        answer.set("request", reply);
        ssh_approval_finish(&mut q, &sent, true, &answer, None, 1000.0);
        assert!(!ssh_approval_eligible(Some(&q), &request(&q), &device, 1000.0), "{status}");
        load(&mut q);
        assert!(!ssh_approval_eligible(Some(&q), &request(&q), &device, 1000.0), "{status}");
    }
    let generation = q.generation;
    assert!(ssh_approval_read(&mut q, &Json::parse_str(r#"{"requests":[]}"#).unwrap(), generation));
    assert_eq!(ssh_approval_waiting(Some(&q), 1000.0), 0);
    assert_eq!(q.rows.count(), 1);
    // A read refusal redacts metadata while preserving the ID-only decision interlock.
    ssh_approval_failure(&mut q, &http(403, "fixture access revoked", 0.0), 1000.0);
    assert_eq!(q.rows.count(), 0);
    load(&mut q);
    assert!(!ssh_approval_eligible(Some(&q), &request(&q), &device, 1000.0));
}

#[test]
fn ssh_approval_refusals_and_monotonic_cooldowns() {
    let device = device();
    for code in [400, 401, 403, 404, 429, 503] {
        let mut q = SshApprovalQueue::new("scope");
        load(&mut q);
        let generation = q.generation;
        let answer = requests();
        ssh_approval_failure(&mut q, &http(code, "fixture refusal", 3600.0), 1000.0);
        assert!(!q.fresh);
        assert_eq!(q.retry_until, 4600.0);
        assert!(!ssh_approval_read(&mut q, &answer, generation));
        ssh_approval_failure(&mut q, &http(503, "older shorter deadline", 7.0), 1001.0);
        assert_eq!(q.retry_until, 4600.0);
        let generation = q.generation;
        assert!(ssh_approval_read(&mut q, &answer, generation));
        assert_eq!(q.retry_until, 4600.0);
        let shown = request(&q);
        assert!(!ssh_approval_begin(&mut q, &shown, &device, 1002.0));
        q.retry_until = 0.0;
        let sent = request(&q);
        assert!(ssh_approval_begin(&mut q, &sent, &device, 5000.0));
        ssh_approval_finish(&mut q, &sent, false, &NULL, Some(&http(code, "fixture refusal", -1.0)), 5000.0);
        assert!(!q.fresh);
        if code == 401 || code == 403 {
            assert_eq!(q.rows.count(), 0, "{code}");
        } else {
            assert!(!ssh_approval_row(Some(&q), "fake-request").get("result").is_null(), "{code}");
        }
    }
    assert!(ssh_approval_body(None, "approve").is_none());
    assert!(ssh_approval_body(Some(""), "deny").is_none());
    assert!(ssh_approval_body(Some("r"), "other").is_none());
    let body = ssh_approval_body(Some("r"), "deny").unwrap();
    assert_eq!(body["decision"].str(), Some("deny"));
    assert_eq!(body.count(), 2);
}

#[test]
fn ssh_approval_retained_connection_state() {
    let device = device();
    let mut old = SshApprovalQueue::new("cached");
    let mut q = SshApprovalQueue::new("verified");
    load(&mut old);
    let shown = request(&old);
    assert!(ssh_approval_begin(&mut old, &shown, &device, 1000.0));
    old.retry_until = 4600.0;
    ssh_approval_retain(&mut q, &old);
    assert_eq!(q.retry_until, 4600.0);
    assert!(!q.fresh);
    assert_eq!(q.rows.count(), 0);
    assert!(!q.decisions["fake-request"].equal(&old.decisions["fake-request"]));
    // Transferred writes have the same recovery outcome as a transport timeout.
    let e = ApiError::new(ApiErrorKind::Network, 0, Some("fixture timeout"), -1.0);
    let sent = request(&old);
    ssh_approval_finish(&mut old, &sent, false, &NULL, Some(&e), 1000.0);
    assert!(q.decisions["fake-request"].equal(&old.decisions["fake-request"]));
    load(&mut q);
    assert!(!ssh_approval_eligible(Some(&q), &request(&q), &device, 5000.0));
    assert!(ssh_approval_row(Some(&q), "fake-request")["result"].equal(&old.decisions["fake-request"]));
    q.retry_until = 8200.0;
    ssh_approval_retain(&mut q, &old);
    assert_eq!(q.retry_until, 8200.0);
}
