//! Port of core/ssh_servers.c: the global SSH server list, foldered by project.

use crate::json::Json;
use crate::models::Project;
use crate::session_overview::stricmp;
use crate::stats::{StatNumber, StatsPoint, StatsSeries, StatsUnit};
use crate::stats_internal::{stats_number, stats_timestamp};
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

#[derive(Debug, PartialEq)]
pub struct SshResourceSample {
    pub at_ms: StatNumber,
    pub error: Option<String>,
    pub cpu: StatNumber,
    pub memory: StatNumber,
    pub load: [StatNumber; 3],
    pub disks: Vec<(String, StatNumber)>,
}

fn resource_sample(sample: &Json) -> Option<SshResourceSample> {
    let at_ms = stats_timestamp(sample.get("at"));
    if !at_ms.present {
        return None;
    }
    let metrics = sample.get("metrics");
    let cpu = metrics.get("cpu");
    Some(SshResourceSample {
        at_ms,
        error: sample.get("error").dup_nonempty(),
        cpu: stats_number(cpu.get("usagePercent"), false),
        memory: stats_number(metrics.get("memory").get("usedPercent"), false),
        load: std::array::from_fn(|i| stats_number(cpu.get("loadAverage").at(i), false)),
        disks: metrics.get("disks").items().iter().filter_map(|d| {
            Some((d.get("mount").str_nonempty()?.to_string(), stats_number(d.get("usedPercent"), false)))
        }).collect(),
    })
}

/// The monitoring summary for a single row of GET /ssh/servers.
#[derive(Debug, PartialEq)]
pub struct SshResourceReading {
    pub enabled: bool,
    pub stale: bool,
    pub latest: Option<SshResourceSample>,
}

pub fn ssh_resource_reading(row: &Json) -> SshResourceReading {
    SshResourceReading {
        enabled: row.get("monitoringEnabled").bool_is(true),
        stale: !row.get("stale").bool_is(false),
        latest: resource_sample(row.get("latest")),
    }
}

fn resource_series(
    title: &'static str, label: &'static str, unit: StatsUnit, window: (f64, f64, f64),
    samples: &[SshResourceSample], number: impl Fn(&SshResourceSample) -> StatNumber,
) -> StatsSeries {
    let (first_ms, last_ms, gap_ms) = window;
    let mut line = StatsSeries { title, label, unit, first_ms, last_ms, gap_ms, ..Default::default() };
    for sample in samples {
        let value = number(sample);
        line.points.push(StatsPoint { at_ms: sample.at_ms.value, number: value });
        if value.present {
            line.valid_count += 1;
            line.latest = value;
            line.maximum = line.maximum.max(value.value);
        }
    }
    line
}

/// The charts for the requested server, with an optional mount heading for each disk series.
pub fn ssh_resource_history(answer: &Json, id: f64) -> Option<Vec<(Option<String>, StatsSeries)>> {
    let from = stats_timestamp(answer.get("from"));
    let to = stats_timestamp(answer.get("to"));
    let interval = stats_number(answer.get("intervalSeconds"), true);
    let samples = answer.get("samples");
    if answer.get("serverId").num() != Some(id) || !from.present || to.value <= from.value || !samples.is_array() {
        return None;
    }
    let samples: Vec<_> = samples.items().iter().filter_map(resource_sample)
        .filter(|s| (from.value..=to.value).contains(&s.at_ms.value)).collect();
    if samples.is_empty() {
        return Some(Vec::new());
    }
    // A missed minute leaves a gap between the surrounding readings.
    let window = (from.value, to.value, interval.value * 1500.0);
    let mut lines = vec![
        (None, resource_series("CPU", "across all cores", StatsUnit::Percent, window, &samples, |s| s.cpu)),
        (None, resource_series("Memory", "used", StatsUnit::Percent, window, &samples, |s| s.memory)),
        (None, resource_series("Load", "1 minute", StatsUnit::Number, window, &samples, |s| s.load[0])),
    ];
    let mounts: std::collections::BTreeSet<_> = samples.iter().flat_map(|s| s.disks.iter().map(|(mount, _)| mount)).collect();
    for mount in mounts {
        let line = resource_series("Disk", "used", StatsUnit::Percent, window, &samples, |s| {
            s.disks.iter().find(|(m, _)| m == mount).map_or(StatNumber::NONE, |(_, value)| *value)
        });
        lines.push((Some(mount.clone()), line));
    }
    Some(lines)
}
