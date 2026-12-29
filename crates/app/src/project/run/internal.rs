//! Port of app/project_run_internal.h: the Run tab's state, shared by its parts.
//!
//! A project's Run tab on its board, after Issues: the pull request's Run tab, on the project's default branch. Opening
//! it serves the branch in a clean workspace with the project's run commands (`serve_branch`, no agent turn) and shows
//! it in an embedded browser under an address bar, with the setup's console until the page is up. The header picks the
//! run profile and deletes the run with its workspace.

use super::address::RunAddress;
use super::retry::PreviewRetry;
use crate::project::TabHost;
use crate::store::Slot;
use crate::webview::WebView;
use briareus_core::board::RunLog;
use windows::Win32::Foundation::RECT;

// The actions, from the host's `action_base` up.
pub(crate) const A_PROFILE: i32 = 0;
pub(crate) const A_RELOAD: i32 = 1;
pub(crate) const A_BROWSER: i32 = 2;
pub(crate) const A_RETRY: i32 = 3;
pub(crate) const A_DELETE: i32 = 4;
pub(crate) const A_BACK: i32 = 5;
pub(crate) const A_FORWARD: i32 = 6;

/// How often the setup's console is read while the branch is being served (ms).
pub(crate) const LOG_EVERY_MS: u32 = 1500;
/// `serve_branch` and `serve` prepare a workspace: they may take minutes.
pub(crate) const SERVE_TIMEOUT_MS: i32 = 170000;

/// The Run tab (C `ProjectRun`).
pub struct ProjectRun {
    pub(crate) repo: String,
    pub(crate) host: TabHost<ProjectRun>,
    pub(crate) base: i32,
    pub(crate) timer: usize,
    // `session` serves the branch at `url` with `profile`; `want` is the profile picked in the header, `asked` the one
    // the request in flight asked for. `branch` is what the server served, once it said.
    pub(crate) url: Option<String>,
    pub(crate) session: Option<String>,
    pub(crate) profile: Option<String>,
    pub(crate) want: Option<String>,
    pub(crate) asked: Option<String>,
    pub(crate) branch: Option<String>,
    pub(crate) serve_error: Option<String>,
    pub(crate) delete_error: Option<String>,
    pub(crate) busy: bool,
    /// Waits for the sessions, in case a Run already serves the branch.
    pub(crate) pending: bool,
    pub(crate) sessions_read: bool,
    pub(crate) deleting: bool,
    /// The project's run profiles, the default first.
    pub(crate) profiles: Vec<String>,
    pub(crate) profiles_read: bool,
    // The log of the Run under way, from its session's transcript: `log_session` is the session followed (found among
    // the project's sessions while `serve_branch` prepares it).
    pub(crate) log_session: Option<String>,
    pub(crate) log: RunLog,
    pub(crate) web: Option<WebView>,
    pub(crate) web_rc: RECT,
    /// The served page while it does not answer.
    pub(crate) retry: PreviewRetry,
    pub(crate) shown: bool,
    pub(crate) address: RunAddress,
    // The Cloudflare Access service token the browser sends to preview hosts, read once before it first opens.
    pub(crate) access_id: Option<String>,
    pub(crate) access_secret: Option<String>,
    pub(crate) access_suffix: Option<String>,
    pub(crate) access_read: bool,
    pub(crate) req_run: Slot,
    pub(crate) req_profiles: Slot,
    pub(crate) req_log: Slot,
    pub(crate) req_sessions: Slot,
    pub(crate) req_delete: Slot,
    pub(crate) req_access: Slot,
}

/// What `place` does about the browser (C `project_run_place`'s two branches).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BrowserStep {
    /// Nothing to start: no page to show, or a browser is already there.
    Keep,
    /// Read the Cloudflare Access service token first; the address shows meanwhile.
    ReadAccess,
    /// Start the browser in the pane.
    Start,
}

/// The browser starts once the tab is first shown in a pane (`on`: shown, served and not busy), and once the service
/// token that lets it past Cloudflare Access has been read, when the server offers one.
pub(crate) fn browser_step(on: bool, has_web: bool, access_read: bool, access_offered: bool, in_pane: bool) -> BrowserStep {
    if !on || has_web {
        BrowserStep::Keep
    } else if !access_read && access_offered {
        BrowserStep::ReadAccess
    } else if in_pane {
        BrowserStep::Start
    } else {
        BrowserStep::Keep
    }
}
