//! TODO(wire): core::ssh_approval. The memory-only SSH approval queues the store keeps, from core/ssh_approval.h.
//!
//! Memory-only, connection-owned queues partitioned by the complete device/project scope. Rows retain only public
//! review metadata; unknown write outcomes remain interlocked until disconnect. The shim holds the state the header
//! declares and only what the store needs of it: a default (empty) set of queues and clearing them with the client.

use briareus_core::json::Json;

/// One scope's queue (C `SshApprovalQueue` node).
#[derive(Clone, Debug, Default)]
pub struct SshApprovalScope {
    pub scope: String,
    pub error: Option<String>,
    pub rows: Json,
    /// ID-only tombstones, retained across metadata refusals.
    pub decisions: Json,
    pub fresh: bool,
    pub retry_until: f64,
    pub generation: u64,
}

/// Decision interlocks and shared cooldowns of the connection (C's list of `SshApprovalQueue`s).
#[derive(Clone, Debug, Default)]
pub struct SshApprovalQueue {
    pub queues: Vec<SshApprovalScope>,
}

impl SshApprovalQueue {
    /// Forgets every queue (C `ssh_approval_free`), as dropping the client does.
    pub fn clear(&mut self) {
        self.queues.clear();
    }
}
