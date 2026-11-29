//! TODO(wire): core::stats. StatTile, StatNumber and StatsSeries from core/stats.h (and core/stats_view.c's
//! `stats_axis`), for stat_components.rs. Only what the drawing needs; the parsing stays with the core port.

/// An optional numeric metric: a measured zero is kept apart from unavailable data.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct StatNumber {
    pub value: f64,
    pub present: bool,
}

impl StatNumber {
    /// A measured value.
    pub const fn some(value: f64) -> StatNumber {
        StatNumber { value, present: true }
    }
}

/// How a fraction reads: muted when unknown, then ok, warn (from 75%) and danger (from 90%).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatTone {
    Muted,
    Ok,
    Warn,
    Danger,
}

/// The tone of a fraction (0...1).
pub fn stats_tone(fraction: StatNumber) -> StatTone {
    if !fraction.present || !fraction.value.is_finite() || fraction.value < 0.0 {
        StatTone::Muted
    } else if fraction.value >= 0.9 {
        StatTone::Danger
    } else if fraction.value >= 0.75 {
        StatTone::Warn
    } else {
        StatTone::Ok
    }
}

fn available(n: StatNumber) -> bool {
    n.present && n.value.is_finite() && n.value >= 0.0
}

/// "1.5 GB", "512 MB", "—": binary byte units, as Swift's Resources prints them.
pub fn stats_bytes(n: StatNumber) -> String {
    if !available(n) {
        return "\u{2014}".into();
    }
    const UNITS: [&str; 6] = ["B", "KB", "MB", "GB", "TB", "PB"];
    let (mut value, mut unit) = (n.value, 0);
    while value >= 1024.0 && unit < 5 {
        value /= 1024.0;
        unit += 1;
    }
    if unit != 0 && value < 9.95 { format!("{value:.1} {}", UNITS[unit]) } else { format!("{value:.0} {}", UNITS[unit]) }
}

/// "0.5%", "42%", "—".
pub fn stats_percent(n: StatNumber) -> String {
    if !available(n) {
        return "\u{2014}".into();
    }
    if n.value > 0.0 && n.value < 0.95 { format!("{:.1}%", n.value) } else { format!("{:.0}%", n.value) }
}

/// "14:05 UTC" for epoch milliseconds, or "unavailable".
pub fn stats_time(epoch_ms: StatNumber) -> String {
    if !available(epoch_ms) || epoch_ms.value <= 0.0 {
        return "unavailable".into();
    }
    let minutes = (epoch_ms.value / 60000.0).floor();
    format!("{:02}:{:02} UTC", ((minutes / 60.0).floor() % 24.0) as i32, (minutes % 60.0) as i32)
}

/// A stat tile: a label, its value, a detail line and an optional gauge.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StatTile {
    pub label: String,
    pub value: String,
    pub detail: String,
    pub fraction: StatNumber,
}

/// What a chart's values are.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StatsUnit {
    #[default]
    Percent,
    Bytes,
}

/// A chart point; a missing metric is a gap.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct StatsPoint {
    pub at_ms: f64,
    pub number: StatNumber,
}

/// A chart's line over time. CPU is in one-core percent, not machine percent.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StatsSeries {
    pub title: String,
    pub label: String,
    pub unit: StatsUnit,
    /// The chart colour's slot (`tokens::chart_series_color`).
    pub slot: i32,
    pub points: Vec<StatsPoint>,
    pub valid_count: usize,
    pub first_ms: f64,
    pub last_ms: f64,
    pub maximum: f64,
    /// Points further apart than this are not joined; 0 joins them all.
    pub gap_ms: f64,
    pub latest: StatNumber,
}

/// An axis or headline figure in the chart's unit.
pub fn stats_axis(unit: StatsUnit, value: StatNumber) -> String {
    match unit {
        StatsUnit::Percent => stats_percent(value),
        StatsUnit::Bytes => stats_bytes(value),
    }
}
