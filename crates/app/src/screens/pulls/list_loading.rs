//! Port of app/screen_pulls_list_loading.c: reading the board (`pulls`), its shared cooldown and retry, the runs, the
//! issue statuses, and the board's starts and merges. TODO(pulls): port. The signatures below are the family's
//! contract; the bodies are stand-ins.

#[allow(unused_imports)]
use super::internal::*;
use crate::common::Poller;
use crate::store::{Request, Slot};

/// Disarms the list's retry timer (C `screen_pulls_list_retry_stop`).
pub(crate) fn list_retry_stop(_poller: &mut Poller, _armed: &mut bool) {}

/// Arms a one-shot TIMER_LIST_RETRY for the repository's shared cooldown deadline, on the poller's pane
/// (C `screen_pulls_list_retry_arm`).
pub(crate) fn list_retry_arm(_poller: &mut Poller, _armed: &mut bool, _repo: &str) {}

/// True when `id` is the retry timer and the list should be read now (C `screen_pulls_list_retry_fired`).
pub(crate) fn list_retry_fired(_poller: &mut Poller, _armed: &mut bool, _repo: &str, _id: usize, _paused: bool) -> bool {
    false
}

/// Reads `pulls` for `repo` (past the server's cache when `fresh`) into `slot`, unless the shared cooldown holds it
/// back; true when sent (C `screen_pulls_pulls_read`).
pub(crate) fn pulls_read(_repo: &str, _fresh: bool, _done: impl FnOnce(Request) + 'static, _slot: &mut Slot) -> bool {
    false
}
