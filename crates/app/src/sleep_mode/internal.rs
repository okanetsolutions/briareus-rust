//! Port of app/sleep_internal.h: what the sleep controller (`mod.rs`) and its event follower (`events.rs`) share.

use briareus_core::json::Json;

/// What a follower's stream did since the last drain (C `SleepFollowInfo`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct FollowInfo {
    /// The stream ended (failed, closed or was cancelled); the follower is spent.
    pub ended: bool,
    /// The backlog dropped something: /sessions must be read again.
    pub reconcile: bool,
    /// The ending error's HTTP status, 0 without one.
    pub status: i32,
    /// The ending error's Retry-After seconds.
    pub retry_after: f64,
}

/// A live `events` stream read on a worker (C `SleepFollow`). Dropping it is the controller's release
/// (`sleep_follow_release`); the worker keeps its own reference until the read returns.
pub(crate) trait Follow {
    /// Stops the read (`sleep_follow_cancel`).
    fn cancel(&self);
    /// The owned FIFO batch, at most SLEEP_BACKLOG `{"type", "data"}` packets, and the stream's state; excess session
    /// records request /sessions reconciliation without disconnecting (`sleep_follow_drain`).
    fn drain(&self) -> (Json, FollowInfo);
}
