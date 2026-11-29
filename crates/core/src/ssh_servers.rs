//! Port of core/ssh_servers.c: the global SSH server list, foldered by project.

use crate::json::Json;
use crate::models::Project;
use crate::session_overview::stricmp;
use crate::strutil;

/// The stable registry identity, shared by project and global session views.
pub fn ssh_server_key(row: &Json) -> String {
    match row.get("id").num() {
        Some(id) if id.is_finite() => format!("ssh:{id:.0}"),
        _ => format!("ssh:{}", row.get("host").str_or("")),
    }
}

/// The display name, falling back to user@host.
pub fn ssh_server_name(row: &Json) -> String {
    if let Some(label) = row.get("label").str_nonempty() {
        return label.to_string();
    }
    let host = row.get("host").str();
    match row.get("username").str_nonempty() {
        Some(user) => format!("{user}@{}", host.unwrap_or("")),
        None => host.unwrap_or("SSH server").to_string(),
    }
}

fn repo_of(row: &Json) -> &str {
    row.get("repo").str_or("")
}

/// `str_icontains`, where a missing haystack contains nothing.
fn icontains(haystack: Option<&str>, needle: &str) -> bool {
    haystack.is_some_and(|h| strutil::icontains(h, needle))
}

fn folder(out: &mut Json, rows: &Json, repo: &str, title: &str, q: &str) {
    let mut indices = Json::array();
    let project_match = !repo.is_empty() && (strutil::icontains(repo, q) || strutil::icontains(title, q));
    for (i, r) in rows.items().iter().enumerate() {
        if repo_of(r) != repo {
            continue;
        }
        let matched = q.is_empty()
            || project_match
            || icontains(r.get("label").str(), q)
            || icontains(r.get("host").str(), q)
            || icontains(r.get("username").str(), q);
        if matched {
            indices.push(i as f64);
        }
    }
    if indices.count() == 0 {
        return;
    }
    let mut f = Json::object();
    f.set("repo", repo);
    f.set("title", title);
    f.set("indices", indices);
    out.push(f);
}

/// Folders `{repo,title,indices}`, with indices into `rows`: sidebar order, unlisted repos sorted, unassigned last.
pub fn ssh_server_folders(rows: &Json, projects: &[Project], query: Option<&str>) -> Json {
    let mut out = Json::array();
    let q = strutil::trim(query.unwrap_or(""));
    for (i, p) in projects.iter().enumerate() {
        if p.repo.is_empty() || projects[..i].iter().any(|o| o.repo == p.repo) {
            continue;
        }
        folder(&mut out, rows, &p.repo, p.title(), q);
    }
    let mut extra: Vec<&str> = Vec::new();
    for r in rows.items() {
        let repo = repo_of(r);
        if repo.is_empty() || projects.iter().any(|p| p.repo == repo) || extra.contains(&repo) {
            continue;
        }
        extra.push(repo);
    }
    extra.sort_by(|a, b| stricmp(a, b));
    for repo in extra {
        folder(&mut out, rows, repo, repo, q);
    }
    folder(&mut out, rows, "", "No project", q);
    out
}

/// Search overrides folding.
pub fn ssh_server_folder_open(folded: &Json, repo: &str, query: Option<&str>) -> bool {
    let searching = !strutil::trim(query.unwrap_or("")).is_empty();
    searching || !folded.get(repo).bool_is(true)
}

/// Toggles during a search leave the saved folds untouched.
pub fn ssh_server_folder_toggle(folded: &mut Json, repo: &str, query: Option<&str>) {
    let searching = !strutil::trim(query.unwrap_or("")).is_empty();
    if !searching {
        let now = folded.get(repo).bool_is(true);
        folded.set_bool(repo, !now);
    }
}
