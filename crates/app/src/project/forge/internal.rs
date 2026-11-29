//! Port of app/project_forge_internal.h: the Forge tab's state, shared by its parts.
//!
//! A project's Forge tab, beside its pull requests and issues: the servers of the Laravel Forge accounts the project may
//! use (Settings → Forge accounts) down the left, and the server picked there on the right with its Forge sites, each with
//! its domain, state, repository and branch, deployment and PHP. The server reads Forge with the account's token
//! (/forge/accounts/{account}/servers and …/sites), so the token never reaches this PC; both need an Admin token.

use super::site_stub::ForgeSite;
use crate::project::TabHost;
use crate::store::Slot;
use briareus_core::json::Json;
use std::collections::HashMap;

// The actions, from the host's `action_base` up.
// The site open in the tab takes the next `site_stub::ACTIONS` (C `FORGE_SITE_ACTIONS`), from A_SITE_VIEW up.
pub(crate) const A_SERVER: i32 = 0;
pub(crate) const A_OPEN_SITE: i32 = 1;
pub(crate) const A_SITE_PAGE: i32 = 2;
pub(crate) const A_BACK: i32 = 3;
pub(crate) const A_SITE_VIEW: i32 = 8;

pub(crate) const LIST_W: i32 = 280;
pub(crate) const MAX_PAGES: i32 = 20;

/// C `struct ProjectForge`.
pub struct ProjectForge {
    pub(crate) repo: String,
    pub(crate) host: TabHost<ProjectForge>,
    pub(crate) base: i32,
    /// The ForgeAccount rows available to the project.
    pub(crate) accounts: Vec<Json>,
    /// Every account's ForgeServer rows, each with `_account` and `_accountLabel` added.
    pub(crate) servers: Vec<Json>,
    /// The account whose servers are being read.
    pub(crate) walking: usize,
    /// Pages of it read so far.
    pub(crate) pages: i32,
    pub(crate) loaded: bool,
    /// The accounts' or a server list's.
    pub(crate) error: Option<String>,
    pub(crate) req: Slot,
    /// The server on show, as "account:server".
    pub(crate) selected: Option<String>,
    /// "account:server" → its ForgeSite rows, once read in full.
    pub(crate) sites: HashMap<String, Vec<Json>>,
    /// The pages of the server being read.
    pub(crate) incoming: Option<Vec<Json>>,
    pub(crate) site_pages: i32,
    pub(crate) sites_error: Option<String>,
    pub(crate) req_sites: Slot,
    /// The site open in place of the server's list, if any.
    pub(crate) site: Option<ForgeSite>,
}

/// A row's `id`, 0 when it has none (C `row_id`).
pub(crate) fn row_id(row: &Json) -> f64 {
    row.get("id").num().filter(|n| n.is_finite()).unwrap_or(0.0)
}

/// "account:server" (C `project_forge_server_key`).
pub(crate) fn server_key(server: &Json) -> String {
    format!("{:.0}:{:.0}", server.get("_account").num_or(0.0), row_id(server))
}
