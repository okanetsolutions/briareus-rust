//! Port of core/stats_internal.h: the readers the session and server resource views share. The C defined them in
//! stats.c and server_stats.c; here they live together.

use crate::json::Json;
use crate::stats::{ProcessStats, StatNumber, StatsHost, available};

/// A finite nonnegative number, and a whole one up to 2^53 - 1 when `integer`; anything else is unavailable.
pub fn stats_number(j: &Json, integer: bool) -> StatNumber {
    let Some(n) = j.num().filter(|n| n.is_finite() && *n >= 0.0) else { return StatNumber::NONE };
    if integer && (n.floor() != n || n > 9007199254740991.0) {
        return StatNumber::NONE;
    }
    StatNumber::known(n)
}

/// Epoch milliseconds within JavaScript Date's supported range; formatting never narrows this to a time_t.
pub fn stats_timestamp(j: &Json) -> StatNumber {
    let n = stats_number(j, true);
    if n.value <= 0.0 || n.value > 8640000000000000.0 { StatNumber::NONE } else { n }
}

pub fn stats_figures(j: &Json) -> ProcessStats {
    ProcessStats {
        cpu: stats_number(j.get("cpuPercent"), false),
        memory: stats_number(j.get("memoryBytes"), true),
        processes: stats_number(j.get("processes"), true),
    }
}

pub fn stats_host(j: &Json) -> StatsHost {
    StatsHost {
        cpus: stats_number(j.get("cpus"), true),
        memory: stats_number(j.get("memoryBytes"), true),
        interval_ms: stats_number(j.get("intervalMs"), true),
    }
}

/// What is used of `total` when `free_bytes` of it are free; unavailable when either is, or free exceeds total.
pub fn stats_used(total: StatNumber, free_bytes: StatNumber) -> StatNumber {
    if !total.present || !free_bytes.present || free_bytes.value > total.value {
        return StatNumber::NONE;
    }
    StatNumber::known(total.value - free_bytes.value)
}

/// Twice the sampling interval, or 10 s without one: a longer gap between samples breaks the line.
pub fn stats_history_gap_ms(host: &StatsHost) -> f64 {
    let interval = host.interval_ms;
    if available(interval) && interval.value > 0.0 { interval.value * 2.0 } else { 10000.0 }
}
