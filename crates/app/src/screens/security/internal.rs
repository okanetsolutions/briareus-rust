//! Port of app/screen_security_internal.h: the Security screen's state, shared by its reads (`mod.rs`) and its page
//! (`view.rs`).
//!
//! The Security screen, opened from Status: every open pull request of the token's projects with its security pass,
//! worst first. The server lists no security results across pull requests, so the screen reads the projects, each
//! project's open pull requests, then each pull request's rounds and outcome, one request at a time and at most
//! [`SECURITY_PULL_LIMIT`] pull requests. Hiding the screen pauses the reads where they stand; showing it again resumes
//! them.

use crate::store::{Slot, with_store};
use briareus_core::api::ApiClient;
use briareus_core::models::{Device, Project};
use briareus_core::review_outcome::ReviewOutcome;
use std::sync::Arc;

pub(crate) const SECURITY_REFRESH: i32 = 1900;
pub(crate) const SECURITY_OPEN: i32 = 1901;
pub(crate) const SECURITY_PULL_LIMIT: usize = 100;

/// C `SecurityPull`.
pub(crate) struct SecurityPull {
    pub(crate) project: Project,
    pub(crate) number: i32,
    pub(crate) title: String,
    /// Its outcome was asked for and answered (or refused, with `error`).
    pub(crate) read: bool,
    /// C `outcome` + `has_outcome`.
    pub(crate) outcome: Option<ReviewOutcome>,
    pub(crate) error: Option<String>,
}

/// C `SecurityScreen`.
pub(crate) struct SecurityScreen {
    /// The connection and token the reads belong to.
    pub(crate) client: Option<Arc<ApiClient>>,
    pub(crate) device: Device,
    pub(crate) projects: Vec<Project>,
    pub(crate) next_project: usize,
    pub(crate) pulls: Vec<SecurityPull>,
    pub(crate) next_pull: usize,
    pub(crate) read: Slot,
    /// `error` stops the scan (the project list could not be read); `skipped` names projects whose pull requests
    /// could not.
    pub(crate) error: Option<String>,
    pub(crate) skipped: Option<String>,
    pub(crate) shown: bool,
    pub(crate) started: bool,
    pub(crate) capped: bool,
    pub(crate) fresh: bool,
    /// Changes whenever the list is replaced, so a click laid out before names the list it saw.
    pub(crate) generation: u32,
}

/// C `security_supported`.
pub fn security_supported() -> bool {
    crate::store::supports("projects") && crate::store::supports("pulls") && crate::store::supports("code_review_rounds")
}

impl SecurityScreen {
    /// C `security_current`: the connection and token the screen was opened on, still able to read.
    pub(crate) fn current(&self) -> bool {
        let same = with_store(|s| {
            let client = match (&self.client, &s.client) {
                (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                (None, None) => true,
                _ => false,
            };
            client && s.device == self.device
        });
        same && security_supported()
    }
    /// C `security_read_count`: how many pull requests have their outcome read.
    pub(crate) fn read_count(&self) -> usize {
        self.pulls.iter().filter(|p| p.read).count()
    }
    /// C `security_done`: whether the scan has ended.
    pub(crate) fn done(&self) -> bool {
        self.started
            && self.read.is_none()
            && self.error.is_none()
            && self.next_project >= self.projects.len()
            && self.next_pull >= self.pulls.len()
    }
}
