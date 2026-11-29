//! Port of tests/core_github_account_tests.c: account, identity and health summaries.

use briareus_core::github_account::*;
use briareus_core::json::{Json, NULL};

fn parse(t: &str) -> Json {
    Json::parse_str(t).unwrap()
}

#[test]
fn github_account_metadata() {
    let mut account = parse("{\"scopes\":null,\"repos\":[\"o/r\",\"o/second\"]}");
    assert_eq!(github_account_scopes(&account), "scopes unknown (fine-grained token)");
    assert_eq!(github_account_projects(&account), "o/r, o/second");
    account.set("scopes", parse("[\"repo\",null,\"\",\"read:org\"]"));
    assert_eq!(github_account_scopes(&account), "repo, read:org");
    account.set("scopes", Json::array());
    account.set("repos", Json::array());
    assert_eq!(github_account_scopes(&account), "no classic scopes reported");
    assert_eq!(github_account_projects(&account), "No assigned projects");
}

#[test]
fn project_github_summaries() {
    let mut account = parse("{\"globalFallback\":true,\"hasToken\":true,\"label\":\"Production\",\"login\":\"bot\"}");
    let identity = github_account_identity(&account);
    assert!(identity.contains("GITHUB_TOKEN") && !identity.contains("@bot") && !identity.contains("not configured"));
    account.set_bool("hasToken", false);
    let identity = github_account_identity(&account);
    assert!(identity.contains("GITHUB_TOKEN") && identity.contains("not configured"));
    account.set_bool("globalFallback", false);
    let identity = github_account_identity(&account);
    assert!(identity.contains("Production") && identity.contains("@bot"));
    account.set("label", "");
    assert_eq!(github_account_identity(&account), "@bot");
    let h = parse("{\"healthy\":true,\"token\":{\"status\":\"valid\",\"httpStatus\":200},\"scopes\":{\"status\":\"unknown\",\"granted\":null,\"missing\":null}}");
    assert!(github_account_health_overall(&h).contains("yes"));
    let token = github_account_health_token(&h);
    assert!(token.contains(" valid") && token.contains("HTTP 200"));
    assert_eq!(github_account_health_scopes(&h), "unknown");
    let h = parse("{\"healthy\":false,\"token\":{\"status\":\"rate_limited\",\"httpStatus\":null},\"scopes\":{\"status\":\"missing\",\"missing\":[\"repo\",\"admin:repo_hook\"]}}");
    assert!(github_account_health_overall(&h).contains("no"));
    let token = github_account_health_token(&h);
    assert!(token.contains("rate_limited") && !token.contains("HTTP"));
    let scopes = github_account_health_scopes(&h);
    assert!(scopes.contains("missing") && scopes.contains("repo,") && scopes.contains("admin:repo_hook"));
    assert_eq!(github_account_health_scopes(&parse("{\"scopes\":{\"status\":\"ok\"}}")), "ok");
    let mut repo = parse("{\"repo\":\"o/denied\",\"status\":\"no_access\",\"accessible\":false,\"httpStatus\":403}");
    let access = github_account_health_repo(&repo);
    assert!(access.contains("o/denied") && access.contains("no_access"));
    assert!(access.contains("access denied") && access.contains("HTTP 403"));
    repo.set("status", "rate_limited");
    repo.set("accessible", Json::Null);
    repo.set("httpStatus", Json::Null);
    let access = github_account_health_repo(&repo);
    assert!(access.contains("rate_limited") && access.contains("access unknown") && !access.contains("HTTP"));
}

#[test]
fn project_github_rate_windows() {
    let h = parse("{\"rateLimit\":{\"core\":{\"remaining\":4999,\"limit\":5000,\"resetAt\":1700000000000},\"graphql\":{\"remaining\":null,\"limit\":null,\"resetAt\":null},\"cooldownUntil\":{\"core\":1700000060250}}}");
    let rate = github_account_health_rate(&h, "core", 1700000060100.0);
    assert!(rate.contains("REST") && rate.contains("4999 / 5000"), "{rate}");
    assert!(rate.contains("2023-11-14 22:13:20 UTC") && rate.contains("2023-11-14 22:14:20 UTC"), "{rate}");
    let rate = github_account_health_rate(&h, "core", 1700000060750.0);
    assert!(rate.contains("2023-11-14 22:13:20 UTC") && !rate.contains("2023-11-14 22:14:20 UTC"));
    assert!(!rate.contains("retry after"));
    let rate = github_account_health_rate(&h, "graphql", 1700000060750.0);
    assert!(rate.contains("GraphQL") && rate.contains("unknown / unknown") && !rate.contains("retry after"));
    let rate = github_account_health_rate(&NULL, "core", 1700000060750.0);
    assert!(rate.contains("REST") && rate.contains("unknown / unknown") && !rate.contains("retry after"));
}
