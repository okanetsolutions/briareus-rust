//! Port of core/ci.c: the CI screen's queries, response validation and display strings.
//!
//! Clear filters means every project, Checks and every branch, keeping a window longer than the default: a shorter one
//! holds no run the longer one did not, so clearing never narrows it. Empty or `None` repo/branch mean all.

use crate::json::Json;

pub const CI_DEFAULT_DAYS: i32 = 30;

fn nonempty(z: Option<&str>) -> Option<&str> {
    z.filter(|s| !s.is_empty())
}

/// The window Clear filters leaves: the default, or a longer one kept.
pub fn ci_cleared_days(days: i32) -> i32 {
    days.max(CI_DEFAULT_DAYS)
}

/// Whether clearing would change anything, so an empty answer offers Clear filters.
pub fn ci_filtered(days: i32, statuses: bool, repo: Option<&str>, branch: Option<&str>) -> bool {
    if statuses || nonempty(repo).is_some() || nonempty(branch).is_some() {
        return true;
    }
    days != ci_cleared_days(days)
}

/// Whether validated figures observed no checks at all; an unknown total is not empty.
pub fn ci_stats_empty(stats: &Json) -> bool {
    stats.get("totals").get("total").num() == Some(0.0)
}

/// After a failed read of runs (`failed`): the page Retry reads again, the first while none are listed, else the next
/// page, which a failed Load more leaves in place. -1 when the last read did not fail or no page is left.
pub fn ci_retry_offset(failed: bool, listed: bool, next_offset: i32) -> i32 {
    if !failed {
        return -1;
    }
    if listed { next_offset } else { 0 }
}

/// Load more is offered while there is a next page and no failed read, which Retry reads instead.
pub fn ci_can_load_more(failed: bool, next_offset: i32) -> bool {
    !failed && next_offset >= 0
}

/// The aggregate query. Pin `until_ms` for both aggregates and every page; repo/branch are optional.
pub fn ci_query(days: i32, until_ms: f64, statuses: bool, repo: Option<&str>, branch: Option<&str>) -> Json {
    let mut q = Json::object();
    q.set_num("since", until_ms - days as f64 * 86400000.0);
    q.set_num("until", until_ms);
    q.set("kind", if statuses { "status" } else { "check_run" });
    if let Some(repo) = nonempty(repo) {
        q.set("repo", repo);
    }
    if let Some(branch) = nonempty(branch) {
        q.set("branch", branch);
    }
    q
}

/// One page of runs within `window`.
pub fn ci_runs_query(window: &Json, offset: i32) -> Json {
    let mut q = window.clone();
    q.set_num("limit", 50.0);
    q.set_num("offset", offset as f64);
    q
}

fn groups(rows: &Json, key: &str) -> bool {
    rows.is_array() && rows.items().iter().all(|r| r.get(key).str_nonempty().is_some())
}

/// A validated copy of the figures; `None` means malformed, not an empty success.
pub fn ci_stats_parse(answer: &Json) -> Option<Json> {
    if !answer.get("totals").is_object() {
        return None;
    }
    if !groups(answer.get("daily"), "day") || !groups(answer.get("repositories"), "repo") {
        return None;
    }
    if !groups(answer.get("checks"), "name") {
        return None;
    }
    Some(answer.clone())
}

/// A validated copy of a page of runs read at `offset`; `None` means malformed.
pub fn ci_page_parse(answer: &Json, offset: i32) -> Option<Json> {
    let rows = answer.get("runs");
    let next = answer.get("nextOffset");
    if !rows.is_array() || rows.count() > 100 {
        return None;
    }
    if !next.is_null() {
        let n = next.int_or(-1);
        if n <= offset || n > 100000 || rows.count() == 0 {
            return None;
        }
    }
    for r in rows.items() {
        let id = r.get("id");
        let mut valid_id = id.str_nonempty().is_some();
        if let Some(number) = id.num() {
            valid_id = number.is_finite() && number >= 0.0 && number.floor() == number;
        }
        if !valid_id || r.get("name").str_nonempty().is_none() {
            return None;
        }
        if r.get("repo").str_nonempty().is_none() || r.get("status").str_nonempty().is_none() {
            return None;
        }
    }
    Some(answer.clone())
}

/// The state a run is listed under.
pub fn ci_run_state(run: &Json) -> &'static str {
    if run.get("status").str() != Some("completed") {
        return "Running";
    }
    match run.get("conclusion").str() {
        Some("success") => "Passed",
        Some("failure" | "error" | "timed_out" | "startup_failure" | "action_required") => "Failed",
        Some("cancelled") => "Cancelled",
        Some("skipped" | "neutral") => "Skipped",
        _ => "Other",
    }
}

/// A metric in words; missing or invalid numbers stay "Unknown".
pub fn ci_metric_text(metrics: &Json, key: &str) -> String {
    let n = match metrics.get(key).num() {
        Some(n) if n.is_finite() && n >= 0.0 => n,
        _ => return "Unknown".into(),
    };
    if key == "successRate" {
        return if n <= 1.0 { format!("{:.0}%", n * 100.0) } else { "Unknown".into() };
    }
    if key.contains("DurationMs") || key == "durationMs" {
        return format!("{:.1} s", n / 1000.0);
    }
    format!("{n:.0}")
}

/// At most `max` bytes of `s`, cut back to a character boundary (`%.Ns`).
pub(crate) fn prefix_bytes(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

/// Year, month and day of a count of days since 1970-01-01.
pub(crate) fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// "repo · branch · sha · duration · date" under a run's name.
pub fn ci_run_meta(run: &Json) -> String {
    let duration = ci_metric_text(run, "durationMs");
    let ms = run.get("runAt").num_or(0.0);
    let mut date = "date unknown".to_string();
    if ms.is_finite() && ms > 0.0 && ms <= 253402300799000.0 {
        let seconds = (ms / 1000.0) as i64;
        let (y, mo, d) = civil_from_days(seconds.div_euclid(86400));
        let rest = seconds.rem_euclid(86400);
        date = format!("{y:04}-{mo:02}-{d:02} {:02}:{:02} UTC", rest / 3600, rest % 3600 / 60);
    }
    format!(
        "{} \u{b7} {} \u{b7} {} \u{b7} {} \u{b7} {}",
        run.get("repo").str_or(""),
        run.get("branch").str_or("branch unknown"),
        prefix_bytes(run.get("headSha").str_or(""), 7),
        duration,
        date
    )
}
