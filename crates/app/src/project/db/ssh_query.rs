//! TODO(wave3): ssh_query — a stand-in for app/ssh_query.c (and the `TermTarget` of app/terminal.h), which the
//! `remote` agent ports. SQL runs on a server's MySQL over SSH: this PC's OpenSSH client starts the server's own
//! `mysql` client, which reads the password and then the statements from its standard input. The pure parts (parsing
//! `mysql --batch` output, quoting) are ported here faithfully; running a query is not, and reports that it could not
//! start. Replace this module with `crate::ssh_query` and `crate::terminal` once they exist.
#![allow(dead_code)]

/// Where a session or query connects (C `TermTarget` from terminal.h).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct TermTarget {
    pub key: String,
    pub group: String,
    pub label: String,
    pub user: Option<String>,
    pub host: Option<String>,
    pub port: i32,
}

/// Where the database listens as seen from the SSH server, and the login it takes (C `SqlLogin`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct SqlLogin {
    pub host: Option<String>,
    pub port: i32,
    pub user: Option<String>,
    pub password: Option<String>,
}

/// A query's answer, `(tag, ok, out)`: `mysql --batch` output when `ok`, else what ssh or mysql said went wrong
/// (C `SshQueryDone`).
pub(crate) type SshQueryDone = Box<dyn FnOnce(i64, bool, String)>;

/// C `ssh_query_run`: starts `sql` on the server; `done(tag, ..)` follows unless the query is cancelled first. `Err`
/// with the reason when ssh could not start. `ctx` names the asker for [`ssh_query_cancel`].
// TODO(wave3): ssh_query — the stand-in starts nothing.
pub(crate) fn ssh_query_run(target: &TermTarget, login: &SqlLogin, sql: &str, done: SshQueryDone, ctx: usize, tag: i64) -> Result<(), String> {
    let _ = (target, login, sql, done, ctx, tag);
    Err("Could not start the query: SQL over SSH is not available in this build yet.".to_string())
}

/// C `ssh_query_cancel`: stops every query `ctx` started; their answers are dropped.
// TODO(wave3): ssh_query — nothing runs, so nothing is stopped.
pub(crate) fn ssh_query_cancel(ctx: usize) {
    let _ = ctx;
}

// MARK: - Parsing

/// `mysql --batch` output split into rows of fields, the first row the column names (C `SqlTable`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct SqlTable {
    pub cells: Vec<String>,
    pub cols: usize,
    pub rows: usize,
}

impl SqlTable {
    /// C `sql_cell`.
    pub fn cell(&self, row: usize, col: usize) -> &str {
        &self.cells[row * self.cols + col]
    }
}

/// A field with \t \n \\ \0 unescaped (\0 as a space, as the C does).
fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            None => out.push(c),
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('0') => out.push(' '),
            Some(other) => out.push(other),
        }
    }
    out
}

/// C `sql_table_parse`.
pub(crate) fn sql_table_parse(out: &str) -> SqlTable {
    let mut t = SqlTable::default();
    let mut rest = out;
    while !rest.is_empty() {
        let (line, next) = match rest.find('\n') {
            Some(end) => (&rest[..end], Some(&rest[end + 1..])),
            None => (rest, None),
        };
        let line = line.strip_suffix('\r').unwrap_or(line);
        let fields = line.matches('\t').count() + 1;
        if t.rows == 0 {
            t.cols = fields;
        }
        if !line.is_empty() || t.cols == 1 {
            // A row shorter than the header has its missing fields empty; the last field takes any extra tabs.
            let mut f = Some(line);
            for c in 0..t.cols {
                let Some(field) = f else {
                    t.cells.push(String::new());
                    continue;
                };
                let tab = if c + 1 < t.cols { field.find('\t') } else { None };
                match tab {
                    Some(k) => {
                        t.cells.push(unescape(&field[..k]));
                        f = Some(&field[k + 1..]);
                    }
                    None => {
                        t.cells.push(unescape(field));
                        f = None;
                    }
                }
            }
            t.rows += 1;
        }
        match next {
            Some(n) => rest = n,
            None => break,
        }
    }
    t
}

// MARK: - Quoting

/// C `sql_ident`: a name as a MySQL identifier, in backticks, any backtick doubled.
pub(crate) fn sql_ident(name: &str) -> String {
    format!("`{}`", name.replace('`', "``"))
}

/// C `sh_quote`: a string quoted for a POSIX shell, in single quotes, any single quote closed, quoted and reopened.
pub(crate) fn sh_quote(s: &str) -> String {
    // '"'"' rather than '\'': Git's ssh.exe (msys) reads backslashes on its command line its own way.
    format!("'{}'", s.replace('\'', "'\"'\"'"))
}

/// C `ssh_query_remote_command`: the remote command ssh is given for `login`.
pub(crate) fn ssh_query_remote_command(login: &SqlLogin) -> String {
    // The first line in is the password; mysql reads it from MYSQL_PWD and the statements from the rest.
    let host = sh_quote(login.host.as_deref().filter(|h| !h.is_empty()).unwrap_or("127.0.0.1"));
    let user = sh_quote(login.user.as_deref().unwrap_or(""));
    format!(
        "IFS= read -r MYSQL_PWD; export MYSQL_PWD; exec mysql --batch --default-character-set=utf8mb4 -h {} -P {} -u {}",
        host,
        if login.port > 0 { login.port } else { 3306 },
        user
    )
}
