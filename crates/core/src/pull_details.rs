//! Individual checks and a page of commits from a pull request.

use crate::board::safe_browser_url;
use crate::json::Json;
use crate::models::board_date_parse;

#[derive(Debug, PartialEq, Eq)]
pub struct PullCheck {
    pub name: String,
    pub status: String,
    pub conclusion: Option<String>,
    pub failed: bool,
    pub url: Option<String>,
    pub duration_seconds: Option<i64>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct PullChecks {
    pub checks: Vec<PullCheck>,
    pub warnings: Vec<String>,
}

pub fn pull_checks_parse(answer: &Json) -> Option<PullChecks> {
    let rows = answer.get("checks");
    if !rows.is_array() {
        return None;
    }
    let checks = rows.items().iter().filter_map(|row| {
        let started = row.get("startedAt").str().and_then(board_date_parse);
        let completed = row.get("completedAt").str().and_then(board_date_parse);
        Some(PullCheck {
            name: row.get("name").dup_nonempty()?,
            status: row.get("status").str_or("").to_string(),
            conclusion: row.get("conclusion").dup_nonempty(),
            failed: row.get("failed").bool_is(true),
            url: row.get("url").str().filter(|url| safe_browser_url(url)).map(str::to_string),
            duration_seconds: started.zip(completed).map(|(start, end)| end - start).filter(|&seconds| seconds >= 0),
        })
    }).collect();
    let warnings = answer.get("warnings").items().iter().filter_map(Json::dup_nonempty).collect();
    Some(PullChecks { checks, warnings })
}

#[derive(Debug, PartialEq, Eq)]
pub struct PullCommit {
    pub sha: String,
    pub message: String,
    pub author: String,
    pub date: Option<i64>,
    pub url: Option<String>,
}

#[derive(Default, Debug, PartialEq, Eq)]
pub struct PullCommitsPage {
    pub commits: Vec<PullCommit>,
    pub next_page: Option<i32>,
    pub head_sha: Option<String>,
    pub base_sha: Option<String>,
}

pub fn pull_commits_parse(answer: &Json) -> Option<PullCommitsPage> {
    let rows = answer.get("commits");
    if !rows.is_array() {
        return None;
    }
    let commits = rows.items().iter().filter_map(|row| {
        Some(PullCommit {
            sha: row.get("sha").dup_nonempty()?,
            message: row.get("message").str_or("").to_string(),
            author: row.get("author").str_or("").to_string(),
            date: row.get("date").str().and_then(board_date_parse),
            url: row.get("url").str().filter(|url| safe_browser_url(url)).map(str::to_string),
        })
    }).collect();
    Some(PullCommitsPage {
        commits,
        next_page: answer.get("nextPage").num().map(|page| page as i32),
        head_sha: answer.get("pr").get("headSha").dup_nonempty(),
        base_sha: answer.get("pr").get("baseSha").dup_nonempty(),
    })
}
