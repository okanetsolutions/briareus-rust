//! Port of app/project_db.c: a project's Database tab (see `internal` for what it shows), its SSH servers read from
//! Settings and every query run over SSH (`ssh_query`). `view` lays out the tree and the grid.

pub(crate) mod internal;
pub(crate) mod ssh_query;
mod view;

pub use internal::ProjectDb;

use crate::doc::Doc;
use crate::project::{ProjectTab, TabHost, relayout};
use crate::screens::Cx;
use crate::store::{self, Request, request_error_into};
use briareus_core::json::Json;
use internal::*;
use ssh_query::{SqlLogin, SqlTable, TermTarget, sql_ident, sql_table_parse, ssh_query_cancel, ssh_query_run};
use std::cell::Cell;
use std::rc::Rc;
use windows::Win32::Foundation::POINT;

/// The action numbers the tab uses from its `action_base` (C `PROJECT_DB_ACTIONS`).
pub const ACTIONS: i32 = 4;

/// Whether this token may use the tab (C `project_db_offered`).
pub fn offered() -> bool {
    store::supports("settings_ssh_servers") && store::supports("ssh_db_credentials")
}

thread_local! {
    static NEXT_CTX: Cell<usize> = const { Cell::new(1) };
}

/// The first column of every row after the header: the names SHOW DATABASES and SHOW TABLES answer with.
fn first_column(out: &str) -> Vec<String> {
    let t = sql_table_parse(out);
    (1..t.rows).map(|r| t.cell(r, 0).to_string()).collect()
}

impl ProjectDb {
    /// C `PROJECT_DB_ACTIONS`.
    pub const ACTIONS: i32 = ACTIONS;

    /// C `project_db_new`: the tab for `repo`, its actions from `action_base` up.
    pub fn new(repo: &str, host: TabHost<ProjectDb>, action_base: i32) -> ProjectDb {
        let ctx = NEXT_CTX.with(|c| c.replace(c.get() + 1));
        ProjectDb {
            repo: repo.to_string(),
            host,
            base: action_base,
            ctx,
            servers: Vec::new(),
            loaded: false,
            error: None,
            req: None,
            sel_server: -1,
            sel_db: -1,
            sel_table: -1,
            grid: Rc::new(SqlTable::default()),
            grid_loading: false,
            grid_error: None,
            widths: None,
        }
    }

    fn server_at(&self, s: i32) -> Option<&ServerNode> {
        usize::try_from(s).ok().and_then(|s| self.servers.get(s))
    }

    fn server_at_mut(&mut self, s: i32) -> Option<&mut ServerNode> {
        usize::try_from(s).ok().and_then(|s| self.servers.get_mut(s))
    }

    /// C `project_db_db_at`.
    pub(crate) fn db_at(&self, s: i32, d: i32) -> Option<&DbNode> {
        self.server_at(s).and_then(|n| usize::try_from(d).ok().and_then(|d| n.dbs.get(d)))
    }

    fn db_at_mut(&mut self, s: i32, d: i32) -> Option<&mut DbNode> {
        self.server_at_mut(s).and_then(|n| usize::try_from(d).ok().and_then(|d| n.dbs.get_mut(d)))
    }

    fn grid_clear(&mut self) {
        self.grid = Rc::new(SqlTable::default());
        self.widths = None;
        self.grid_error = None;
        self.grid_loading = false;
    }

    fn servers_clear(&mut self) {
        ssh_query_cancel(self.ctx);
        // Dropping the nodes cancels their login reads.
        self.servers.clear();
        self.sel_server = -1;
        self.sel_db = -1;
        self.sel_table = -1;
        self.grid_clear();
    }

    /// Runs `sql` on server `s` with its database login, the answer coming back to `query_done` under `tag`.
    fn run(&self, cx: &Cx, s: i32, sql: &str, tag: i64) -> Result<(), String> {
        let Some(n) = self.server_at(s) else { return Err("The server is gone.".to_string()) };
        let row = &n.row;
        let login = n.login.clone().unwrap_or_default();
        let target = TermTarget {
            key: format!("db:{:.0}", server_id(row)),
            group: self.repo.clone(),
            label: server_name(row),
            user: row.get("username").dup_str(),
            host: row.get("host").dup_str(),
            port: server_port(row),
        };
        let sl = SqlLogin {
            host: login.get("host").dup_str(),
            port: login.get("port").int_or(3306),
            user: login.get("username").dup_str(),
            password: login.get("password").dup_str(),
        };
        let done = self.host.deliver(cx, |p: &mut ProjectDb, cx, (tag, ok, out): (i64, bool, String)| p.query_done(cx, tag, ok, &out));
        ssh_query_run(&target, &sl, sql, Box::new(move |tag, ok, out| done((tag, ok, out))), self.ctx, tag)
    }

    /// The server's databases, once its login is known.
    fn load_databases(&mut self, cx: &Cx, s: i32) {
        if let Some(n) = self.server_at_mut(s) {
            n.loading = true;
        }
        if let Err(error) = self.run(cx, s, "SHOW DATABASES;", query_tag(Q_DATABASES, s, -1, -1))
            && let Some(n) = self.server_at_mut(s)
        {
            n.loading = false;
            n.error = Some(error);
        }
    }

    fn load_tables(&mut self, cx: &Cx, s: i32, d: i32) {
        let Some(db) = self.db_at_mut(s, d) else { return };
        db.loading = true;
        let sql = format!("SHOW TABLES FROM {};", sql_ident(&db.name));
        if let Err(error) = self.run(cx, s, &sql, query_tag(Q_TABLES, s, d, -1))
            && let Some(db) = self.db_at_mut(s, d)
        {
            db.loading = false;
            db.error = Some(error);
        }
    }

    fn load_rows(&mut self, cx: &Cx) {
        let (s, d, t) = (self.sel_server, self.sel_db, self.sel_table);
        let Some(db) = self.db_at(s, d) else { return };
        let Some(table) = usize::try_from(t).ok().and_then(|t| db.tables.get(t)) else { return };
        let sql = format!("SELECT * FROM {}.{} LIMIT {};", sql_ident(&db.name), sql_ident(table), ROW_LIMIT);
        self.grid_clear();
        self.grid_loading = true;
        if let Err(error) = self.run(cx, s, &sql, query_tag(Q_ROWS, s, d, t)) {
            self.grid_loading = false;
            self.grid_error = Some(error);
        }
    }

    fn query_done(&mut self, cx: &Cx, tag: i64, ok: bool, out: &str) {
        let kind = tag >> 56;
        let (s, d, t) = unpack(tag & ((1i64 << 56) - 1));
        if self.server_at(s).is_none() {
            return;
        }
        if kind == Q_DATABASES {
            let Some(n) = self.server_at_mut(s) else { return };
            n.loading = false;
            n.loaded = ok;
            n.error = (!ok).then(|| out.to_string());
            if ok {
                n.dbs = first_column(out).into_iter().map(|name| DbNode { name, ..Default::default() }).collect();
            }
        } else if kind == Q_TABLES {
            let Some(db) = self.db_at_mut(s, d) else { return };
            db.loading = false;
            db.loaded = ok;
            db.error = (!ok).then(|| out.to_string());
            if ok {
                db.tables = first_column(out);
            }
        } else {
            // Only the table still selected takes the answer.
            if s != self.sel_server || d != self.sel_db || t != self.sel_table {
                return;
            }
            self.grid_clear();
            if ok {
                self.grid = Rc::new(sql_table_parse(out));
            } else {
                self.grid_error = Some(out.to_string());
            }
        }
        relayout(cx);
    }

    // MARK: - Loading

    fn rows_done(&mut self, cx: &Cx, req: Request) {
        self.req = None;
        self.loaded = true;
        if !req.ok {
            request_error_into(&mut self.error, &req);
        } else {
            self.error = None;
            self.servers_clear();
            let result = req.result.unwrap_or_default();
            for row in result.get("servers").items() {
                if row.get("repo").str() != Some(self.repo.as_str()) {
                    continue;
                }
                self.servers.push(ServerNode { row: row.clone(), ..Default::default() });
            }
        }
        relayout(cx);
    }

    /// C `project_db_load`: the project's SSH servers, unless read already.
    pub(crate) fn load(&mut self, cx: &Cx) {
        if self.loaded || self.req.is_some() {
            return;
        }
        if !offered() {
            self.loaded = true;
            return;
        }
        let done = self.host.deliver(cx, |p: &mut ProjectDb, cx, req: Request| p.rows_done(cx, req));
        self.req = Some(store::call("settings_ssh_servers", Json::object(), 0, done));
    }

    /// C `project_db_refresh`.
    pub(crate) fn refresh_tab(&mut self, cx: &Cx) {
        self.req = None;
        self.loaded = false;
        self.load(cx);
    }

    fn login_done(&mut self, cx: &Cx, s: i32, req: Request) {
        let Some(n) = self.server_at_mut(s) else { return };
        n.req_login = None;
        if !req.ok {
            n.loading = false;
            request_error_into(&mut n.error, &req);
            relayout(cx);
            return;
        }
        let result = req.result.unwrap_or_default();
        let login = if result.get("credentials").is_object() { result.get("credentials").clone() } else { result };
        n.login = Some(login);
        self.load_databases(cx, s);
        relayout(cx);
    }

    /// Opens a server: its login read once, then its databases listed.
    fn open_server(&mut self, cx: &Cx, s: i32) {
        let Some(n) = self.server_at_mut(s) else { return };
        n.open = !n.open;
        if !n.open || n.loaded || n.loading {
            return;
        }
        n.error = None;
        if !n.row.get("hasDbCredentials").bool_is(true) {
            n.error = Some("No database login is stored for this server. Add one to it under \u{2699} Settings \u{2192} SSH servers.".to_string());
            return;
        }
        n.loading = true;
        if n.login.is_some() {
            self.load_databases(cx, s);
            return;
        }
        let mut args = Json::object();
        args.set_num("id", server_id(&n.row));
        let done = self.host.deliver(cx, move |p: &mut ProjectDb, cx, req: Request| p.login_done(cx, s, req));
        let handle = store::call("ssh_db_credentials", args, 0, done);
        if let Some(n) = self.server_at_mut(s) {
            n.req_login = Some(handle);
        }
    }

    fn open_db(&mut self, cx: &Cx, s: i32, d: i32) {
        let Some(db) = self.db_at_mut(s, d) else { return };
        db.open = !db.open;
        if !db.open || db.loaded || db.loading {
            return;
        }
        db.error = None;
        self.load_tables(cx, s, d);
    }
}

impl ProjectTab for ProjectDb {
    fn open(&mut self, cx: &Cx) {
        self.load(cx);
    }

    fn refresh(&mut self, cx: &Cx) {
        self.refresh_tab(cx);
    }

    fn layout(&mut self, cx: &Cx, doc: &mut Doc, w: i32) {
        self.layout_tab(cx, doc, w);
    }

    fn action(&mut self, cx: &Cx, action: i32, arg: isize, _pt: POINT) -> bool {
        if action < self.base || action >= self.base + ACTIONS {
            return false;
        }
        let (s, d, t) = unpack(arg as i64);
        match action - self.base {
            A_SERVER => self.open_server(cx, s),
            A_DB => self.open_db(cx, s, d),
            A_TABLE => {
                if self.db_at(s, d).is_some() {
                    self.sel_server = s;
                    self.sel_db = d;
                    self.sel_table = t;
                    self.load_rows(cx);
                }
            }
            A_RELOAD => self.load_rows(cx),
            _ => {}
        }
        relayout(cx);
        true
    }

    fn destroy(&mut self, _cx: &Cx) {
        self.req = None;
        self.servers_clear();
    }
}
