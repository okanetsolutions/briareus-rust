//! Port of app/screen_ci_internal.h: the CI/CD history screen's state and action numbers, shared by `mod.rs`
//! (app/screen_ci.c) and `view.rs` (app/screen_ci_view.c).

use crate::common::Poller;
use crate::store::{self, Slot, with_store};
use briareus_core::api::ApiClient;
use briareus_core::ci::ci_retry_offset;
use briareus_core::json::Json;
use briareus_core::models::Device;
use std::sync::Arc;

pub(crate) const CI_POLL: usize = 1;
pub(crate) const CI_REFRESH: i32 = 1800;
pub(crate) const CI_DAYS: i32 = 1801;
pub(crate) const CI_KIND: i32 = 1802;
pub(crate) const CI_REPO: i32 = 1803;
pub(crate) const CI_BRANCH: i32 = 1804;
pub(crate) const CI_MORE: i32 = 1805;
pub(crate) const CI_OPEN: i32 = 1806;
pub(crate) const CI_RETRY: i32 = 1807;
pub(crate) const CI_CLEAR: i32 = 1808;

/// C `CIScreen`. Channel 0 reads the figures (`ci_stats`), channel 1 the pages of runs (`ci_runs`).
#[derive(Default)]
pub(crate) struct CiScreen {
    /// The connection and device scope the screen was opened on.
    pub client: Option<Arc<ApiClient>>,
    pub device: Device,
    /// The pinned query both channels read; `None` until a load starts one.
    pub window: Option<Json>,
    pub stats: Option<Json>,
    pub runs: Option<Json>,
    pub reads: [Slot; 2],
    /// Counts the reads each channel started, so tests can tell a pending read from its replacement (C compares the
    /// `Request *`).
    pub serials: [u32; 2],
    pub errors: [Option<String>; 2],
    pub repo: Option<String>,
    pub branch: Option<String>,
    pub retry: [f64; 2],
    pub failures: [i32; 2],
    pub days: i32,
    pub offset: i32,
    pub requested_offset: i32,
    pub statuses: bool,
    pub shown: bool,
    pub truncated: bool,
    pub capped: bool,
    pub action_first: isize,
    pub action_next: isize,
    pub poller: Poller,
    /// `None` uses the wall clock; tests advance deadlines without sleeping.
    pub clock: Option<fn() -> i64>,
}

impl CiScreen {
    /// C `ci_now`: seconds since 1970.
    pub(crate) fn now(&self) -> f64 {
        self.clock.map_or_else(crate::common::now_seconds, |clock| clock()) as f64
    }

    /// C `ci_current`: the screen's connection and device still hold, and the connection offers CI history.
    pub(crate) fn current(&self) -> bool {
        let same = with_store(|st| {
            let client = match (&self.client, &st.client) {
                (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                (None, None) => true,
                _ => false,
            };
            client && st.device == self.device
        });
        same && store::supports("ci_stats")
    }

    /// C `ci_runs_failed`: the last read of runs failed (a new read clears it).
    pub(crate) fn runs_failed(&self) -> bool {
        self.errors[1].is_some()
    }

    /// C `ci_retry_page`: the page Retry reads again, or -1.
    pub(crate) fn retry_page(&self) -> i32 {
        ci_retry_offset(self.runs_failed(), self.runs.is_some(), self.offset)
    }
}
