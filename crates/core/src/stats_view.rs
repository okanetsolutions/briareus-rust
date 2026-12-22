//! Port of core/stats_view.c: the CPU share and the chart axis labels.

use crate::stats::{ProcessStats, StatNumber, StatsHost, StatsUnit, available, stats_bytes, stats_percent, stats_share};

/// CPU in one-core percent as a share of the whole machine.
pub fn stats_cpu_share(figures: &ProcessStats, host: &StatsHost) -> StatNumber {
    let mut whole = host.cpus;
    whole.value *= 100.0;
    stats_share(figures.cpu, whole)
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
