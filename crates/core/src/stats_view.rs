//! Port of core/stats_view.c: a session's resource tiles and chart series.

use crate::stats::{
    ProcessStats, STATS_ROLES, SessionStats, StatNumber, StatTile, StatsHost, StatsPoint, StatsSeries, StatsUnit,
    available, stats_bytes, stats_percent, stats_processes, stats_role_label, stats_share,
};
use crate::stats_internal::stats_history_gap_ms;

/// CPU in one-core percent as a share of the whole machine.
pub fn stats_cpu_share(figures: &ProcessStats, host: &StatsHost) -> StatNumber {
    let mut whole = host.cpus;
    whole.value *= 100.0;
    stats_share(figures.cpu, whole)
}

/// CPU, Memory, Processes and Workspace.
pub fn session_stats_tiles(s: &SessionStats) -> [StatTile; 4] {
    let cores = stats_processes(s.host.cpus, false);
    let memory = stats_bytes(s.host.memory);
    let roles: Vec<&str> = (0..STATS_ROLES).filter(|&r| s.roles[r]).map(|r| stats_role_label(r as i32)).collect();
    [
        StatTile {
            label: "CPU".into(),
            value: stats_percent(s.total.cpu),
            detail: format!("of one core \u{b7} {cores} on the machine"),
            fraction: stats_cpu_share(&s.total, &s.host),
        },
        StatTile {
            label: "Memory".into(),
            value: stats_bytes(s.total.memory),
            detail: format!("of {memory}"),
            fraction: stats_share(s.total.memory, s.host.memory),
        },
        StatTile {
            label: "Processes".into(),
            value: stats_processes(s.total.processes, false),
            detail: roles.join(", "),
            fraction: StatNumber::NONE,
        },
        StatTile {
            label: "Workspace".into(),
            value: stats_bytes(s.disk_bytes),
            detail: if s.disk_bytes.present { "on disk" } else { "not measured yet" }.into(),
            fraction: StatNumber::NONE,
        },
    ]
}

/// Points keep missing metrics as gaps. CPU is in one-core percent, not machine percent.
pub fn session_stats_series(s: &SessionStats, unit: StatsUnit) -> StatsSeries {
    let percent = unit == StatsUnit::Percent;
    let mut line = StatsSeries {
        title: if percent { "CPU" } else { "Memory" },
        label: "Session",
        unit,
        slot: if percent { 0 } else { 1 },
        gap_ms: stats_history_gap_ms(&s.host),
        ..Default::default()
    };
    let (Some(first), Some(last)) = (s.history.first(), s.history.last()) else { return line };
    line.first_ms = first.at_ms;
    line.last_ms = last.at_ms;
    for sample in &s.history {
        let n = if percent { sample.figures.cpu } else { sample.figures.memory };
        line.points.push(StatsPoint { at_ms: sample.at_ms, number: n });
        if !n.present {
            continue;
        }
        line.valid_count += 1;
        line.latest = n;
        if n.value > line.maximum {
            line.maximum = n.value;
        }
    }
    line
}

/// An axis label in the series' unit.
pub fn stats_axis(unit: StatsUnit, value: StatNumber) -> String {
    match unit {
        StatsUnit::Percent => stats_percent(value),
        StatsUnit::Bytes => stats_bytes(value),
        StatsUnit::Number if available(value) => format!("{:.2}", value.value),
        StatsUnit::Number => "\u{2014}".into(),
    }
}
