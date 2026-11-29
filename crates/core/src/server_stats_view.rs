//! Port of core/server_stats_view.c: the server resources tiles and the uptime and sample-age words.

use crate::server_stats::{ServerStats, StatsDisk};
use crate::stats::{StatNumber, StatTile, stats_bytes, stats_cpu_share, stats_percent, stats_processes, stats_share};
use crate::stats_internal::stats_used;

/// "1d 1h", "1h 2m", "1m" or "40s".
pub fn stats_uptime(n: StatNumber) -> String {
    if !n.present || !n.value.is_finite() || n.value < 0.0 {
        return "\u{2014}".into();
    }
    let seconds = n.value.floor();
    let days = (seconds / 86400.0).floor();
    let hours = ((seconds / 3600.0).floor() % 24.0) as i32;
    let minutes = ((seconds / 60.0).floor() % 60.0) as i32;
    if days > 0.0 {
        format!("{days:.0}d {hours}h")
    } else if hours > 0 {
        format!("{hours}h {minutes}m")
    } else if minutes > 0 {
        format!("{minutes}m")
    } else {
        format!("{seconds:.0}s")
    }
}

/// How old a sample taken at `at_ms` is at `now_seconds`.
pub fn stats_age(at_ms: StatNumber, now_seconds: f64) -> String {
    if !at_ms.present || !now_seconds.is_finite() || at_ms.value > now_seconds * 1000.0 {
        return "sample age unavailable".into();
    }
    format!("sample age {}", stats_uptime(StatNumber::known(now_seconds - at_ms.value / 1000.0)))
}

fn decimal(n: StatNumber) -> String {
    if n.present { format!("{:.2}", n.value) } else { "\u{2014}".into() }
}

fn tile(label: &str, value: String, detail: String, fraction: StatNumber) -> StatTile {
    StatTile { label: label.into(), value, detail, fraction }
}

/// Machine CPU, memory, load and uptime, the Briareus server, and the open sessions.
pub fn server_stats_tiles(s: &ServerStats) -> [StatTile; 6] {
    let used = stats_used(s.host.memory, s.free_memory);
    let cores = stats_processes(s.host.cpus, false);
    let load = s.load.map(decimal);
    let node = s.node.as_deref().map_or_else(String::new, |n| format!(" \u{b7} Node {n}"));
    [
        tile(
            "Machine CPU",
            stats_percent(s.cpu),
            format!("of all {cores} cores"),
            stats_share(s.cpu, StatNumber::known(100.0)),
        ),
        tile(
            "Machine memory",
            stats_bytes(used),
            format!("of {} \u{b7} {} free", stats_bytes(s.host.memory), stats_bytes(s.free_memory)),
            stats_share(used, s.host.memory),
        ),
        tile(
            "Load",
            decimal(s.load[0]),
            format!("{} \u{b7} {} \u{b7} {} (1 / 5 / 15 min)", load[0], load[1], load[2]),
            stats_share(s.load[0], s.host.cpus),
        ),
        tile("Machine up", stats_uptime(s.uptime), "since its last start".into(), StatNumber::NONE),
        tile(
            "Briareus server",
            stats_percent(s.process.cpu),
            format!(
                "of one core \u{b7} {} \u{b7} up {}{node}",
                stats_bytes(s.process.memory),
                stats_uptime(s.process_uptime)
            ),
            stats_cpu_share(&s.process, &s.host),
        ),
        tile(
            "Open sessions",
            stats_processes(s.open_sessions, false),
            format!(
                "{} of one core \u{b7} {} \u{b7} {} on disk",
                stats_percent(s.sessions.cpu),
                stats_bytes(s.sessions.memory),
                stats_bytes(s.disk_bytes)
            ),
            stats_cpu_share(&s.sessions, &s.host),
        ),
    ]
}

/// One disk's tile; the server's own volumes get names.
pub fn server_stats_disk_tile(d: &StatsDisk) -> StatTile {
    let label = match d.label.as_str() {
        "workspaces" => "Workspaces",
        "files" => "Files and recordings",
        other => other,
    };
    tile(
        label,
        stats_bytes(d.used),
        format!("of {} \u{b7} {} free", stats_bytes(d.total), stats_bytes(d.free_bytes)),
        stats_share(d.used, d.total),
    )
}
