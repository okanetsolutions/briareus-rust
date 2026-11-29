//! Port of app/project_db_internal.h. A project's Database tab, beside its SSH and SFTP sessions, laid out as a
//! database browser: the project's SSH servers down the left as a tree (a server opens to its databases, a database to
//! its tables), and the table clicked on the right as a grid of its first rows. Nothing goes through the Briareus
//! server but the database login stored with the SSH server (GET â€¦/db-credentials): every query is the server's own
//! `mysql` client run over SSH from this PC (`ssh_query`).

use crate::ssh_query::SqlTable;
use crate::project::TabHost;
use crate::store::Slot;
use briareus_core::json::Json;
use std::rc::Rc;

// The actions, from the host's `action_base` up.
pub(crate) const A_SERVER: i32 = 0;
pub(crate) const A_DB: i32 = 1;
pub(crate) const A_TABLE: i32 = 2;
pub(crate) const A_RELOAD: i32 = 3;

pub(crate) const LIST_W: i32 = 300;
pub(crate) const ROW_LIMIT: usize = 200;
pub(crate) const CELL_MAX_W: i32 = 260;

pub(crate) const Q_DATABASES: i64 = 0;
pub(crate) const Q_TABLES: i64 = 1;
pub(crate) const Q_ROWS: i64 = 2;

/// A database under a server: its tables once read.
#[derive(Clone, Debug, Default)]
pub(crate) struct DbNode {
    pub name: String,
    pub open: bool,
    pub loading: bool,
    pub loaded: bool,
    pub error: Option<String>,
    pub tables: Vec<String>,
}

/// One of the project's SSH servers: its database login and databases once read.
#[derive(Default)]
pub(crate) struct ServerNode {
    /// The SshServer.
    pub row: Json,
    /// Its DbCredentials, once read.
    pub login: Option<Json>,
    pub req_login: Slot,
    pub open: bool,
    pub loading: bool,
    pub loaded: bool,
    pub error: Option<String>,
    pub dbs: Vec<DbNode>,
}

/// C `struct ProjectDb`.
pub struct ProjectDb {
    pub(crate) repo: String,
    pub(crate) host: TabHost<ProjectDb>,
    pub(crate) base: i32,
    /// Who this tab is to `ssh_query_cancel` (the C passes the tab's own pointer).
    pub(crate) ctx: usize,
    pub(crate) servers: Vec<ServerNode>,
    pub(crate) loaded: bool,
    pub(crate) error: Option<String>,
    pub(crate) req: Slot,
    // The table on show on the right: indices into the tree, -1 for none.
    pub(crate) sel_server: i32,
    pub(crate) sel_db: i32,
    pub(crate) sel_table: i32,
    pub(crate) grid: Rc<SqlTable>,
    pub(crate) grid_loading: bool,
    pub(crate) grid_error: Option<String>,
    /// Each column's width in pixels, measured once per answer.
    pub(crate) widths: Option<Rc<Vec<i32>>>,
}

/// C `project_db_pack`: a tree position packed into an action's argument, or a query's tag (with its kind on top).
pub(crate) fn pack(s: i32, d: i32, t: i32) -> i64 {
    ((s as i64) << 40) | (((d + 1) as i64) << 20) | ((t + 1) as i64)
}

pub(crate) fn unpack(v: i64) -> (i32, i32, i32) {
    (((v >> 40) & 0xFFFF) as i32, ((v >> 20) & 0xFFFFF) as i32 - 1, (v & 0xFFFFF) as i32 - 1)
}

pub(crate) fn query_tag(kind: i64, s: i32, d: i32, t: i32) -> i64 {
    (kind << 56) | pack(s, d, t)
}

/// C `project_db_server_name`: the server's label, else `user@host`, else its host.
pub(crate) fn server_name(row: &Json) -> String {
    if let Some(label) = row.get("label").str_nonempty() {
        return label.to_string();
    }
    let user = row.get("username").str();
    let host = row.get("host").str();
    match user {
        Some(u) if !u.is_empty() => format!("{}@{}", u, host.unwrap_or("")),
        _ => host.unwrap_or("SSH server").to_string(),
    }
}

/// Its id, which is a timestamp-sized number, past an int.
pub(crate) fn server_id(row: &Json) -> f64 {
    row.get("id").num().unwrap_or(0.0)
}

/// C `project_db_server_port`.
pub(crate) fn server_port(row: &Json) -> i32 {
    let port = row.get("port").int_or(22);
    if port > 0 { port } else { 22 }
}
