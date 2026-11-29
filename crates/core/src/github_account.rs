//! Port of core/github_account.c: display summaries of a GitHub account and the health endpoint's diagnostics.

use crate::json::Json;

fn account_list(values: &Json, empty: &str) -> String {
    let parts: Vec<&str> = values.items().iter().filter_map(Json::str_nonempty).collect();
    if parts.is_empty() { empty.to_string() } else { parts.join(", ") }
}

/// The account's reported classic scopes; null scopes mean a fine-grained token.
pub fn github_account_scopes(account: &Json) -> String {
    let scopes = account.get("scopes");
    if scopes.is_null() {
        return "scopes unknown (fine-grained token)".into();
    }
    account_list(scopes, "no classic scopes reported")
}

/// The account's assigned projects.
pub fn github_account_projects(account: &Json) -> String {
    account_list(account.get("repos"), "No assigned projects")
}

/// The project identity: the server default token, or `Label (@login)` / `@login`.
pub fn github_account_identity(account: &Json) -> String {
    if account.get("globalFallback").bool_is(true) {
        return if account.get("hasToken").bool_is(false) {
            "Server default (GITHUB_TOKEN not configured)".into()
        } else {
            "Server default (GITHUB_TOKEN)".into()
        };
    }
    let login = account.get("login").str_or("unknown");
    match account.get("label").str_nonempty() {
        Some(label) => format!("{label} (@{login})"),
        None => format!("@{login}"),
    }
}

fn http_suffix(check: &Json) -> String {
    match check.get("httpStatus").int_or(0) {
        0 => String::new(),
        status => format!("; HTTP {status}"),
    }
}

pub fn github_account_health_overall(health: &Json) -> String {
    format!("Healthy: {}", if health.get("healthy").bool_is(true) { "yes" } else { "no" })
}

pub fn github_account_health_token(health: &Json) -> String {
    let token = health.get("token");
    format!("Token: {}{}", token.get("status").str_or("unavailable"), http_suffix(token))
}

pub fn github_account_health_scopes(health: &Json) -> String {
    let scopes = health.get("scopes");
    match scopes.get("status").str_or("unknown") {
        "unknown" => "unknown".into(),
        "missing" => format!("missing: {}", account_list(scopes.get("missing"), "unknown")),
        status => status.to_string(),
    }
}

pub fn github_account_health_repo(repo: &Json) -> String {
    let accessible = repo.get("accessible");
    let access = if accessible.is_null() {
        "access unknown"
    } else if accessible.bool_is(true) {
        "accessible"
    } else {
        "access denied"
    };
    format!(
        "{}: {} ({access}{})",
        repo.get("repo").str_or("unknown"),
        repo.get("status").str_or("not_checked"),
        http_suffix(repo)
    )
}

/// `gmtime` + `strftime("%Y-%m-%d %H:%M:%S UTC")` for epoch milliseconds through the year 9999.
fn reset_time(ms: f64) -> Option<String> {
    if !ms.is_finite() || ms <= 0.0 || ms > 253402300799000.0 {
        return None;
    }
    let seconds = (ms / 1000.0) as i64;
    let (days, rem) = (seconds.div_euclid(86400), seconds.rem_euclid(86400));
    // Howard Hinnant's civil_from_days.
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    Some(format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02} UTC",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    ))
}

fn allowance(value: &Json) -> String {
    match value.num() {
        Some(n) if n.is_finite() && n >= 0.0 => format!("{n:.0}"),
        _ => "unknown".into(),
    }
}

/// One rate bucket (`core` is REST, anything else GraphQL). `now_ms` is epoch milliseconds, used to omit elapsed
/// cooldowns.
pub fn github_account_health_rate(health: &Json, bucket: &str, now_ms: f64) -> String {
    let limits = health.get("rateLimit");
    let rate = limits.get(bucket);
    let reset = reset_time(rate.get("resetAt").num_or(0.0));
    let until = limits.get("cooldownUntil").get(bucket).num_or(0.0);
    let cooldown = if until > now_ms { reset_time(until) } else { None };
    format!(
        "{}: {} / {} remaining; resets {}{}",
        if bucket == "core" { "REST" } else { "GraphQL" },
        allowance(rate.get("remaining")),
        allowance(rate.get("limit")),
        reset.as_deref().unwrap_or("unknown"),
        cooldown.map_or(String::new(), |c| format!("; retry after {c}"))
    )
}
