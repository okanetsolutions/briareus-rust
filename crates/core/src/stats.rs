//! Port of core/stats.c: resource figures, their units and tones, and the polling cadence. The CPU share and axis labels
//! are in [`crate::stats_view`], re-exported here as stats.h declared them.

pub use crate::stats_view::{stats_axis, stats_cpu_share};

/// An optional numeric metric: a measured zero is kept apart from unavailable data.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct StatNumber {
    pub value: f64,
    pub present: bool,
}

impl StatNumber {
    pub const NONE: StatNumber = StatNumber { value: 0.0, present: false };
    pub const fn known(value: f64) -> StatNumber {
        StatNumber { value, present: true }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ProcessStats {
    pub cpu: StatNumber,
    pub memory: StatNumber,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct StatsHost {
    pub cpus: StatNumber,
    pub memory: StatNumber,
    pub interval_ms: StatNumber,
}

/// `part` as a fraction of `whole`, at most 1.
pub fn stats_share(part: StatNumber, whole: StatNumber) -> StatNumber {
    if !part.present || !whole.present || whole.value <= 0.0 {
        return StatNumber::NONE;
    }
    if !part.value.is_finite() || !whole.value.is_finite() || part.value < 0.0 {
        return StatNumber::NONE;
    }
    StatNumber::known((part.value / whole.value).min(1.0))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatTone {
    Muted,
    Ok,
    Warn,
    Danger,
}

pub fn stats_tone(fraction: StatNumber) -> StatTone {
    if !fraction.present || !fraction.value.is_finite() || fraction.value < 0.0 {
        return StatTone::Muted;
    }
    if fraction.value >= 0.9 {
        StatTone::Danger
    } else if fraction.value >= 0.75 {
        StatTone::Warn
    } else {
        StatTone::Ok
    }
}

pub(crate) fn available(n: StatNumber) -> bool {
    n.present && n.value.is_finite() && n.value >= 0.0
}

/// Binary byte units, matching Swift Resources.
pub fn stats_bytes(n: StatNumber) -> String {
    if !available(n) {
        return "\u{2014}".into();
    }
    const UNITS: [&str; 6] = ["B", "KB", "MB", "GB", "TB", "PB"];
    let mut value = n.value;
    let mut unit = 0;
    while value >= 1024.0 && unit < 5 {
        value /= 1024.0;
        unit += 1;
    }
    if unit > 0 && value < 9.95 { format!("{value:.1} {}", UNITS[unit]) } else { format!("{value:.0} {}", UNITS[unit]) }
}

pub fn stats_percent(n: StatNumber) -> String {
    if !available(n) {
        return "\u{2014}".into();
    }
    if n.value > 0.0 && n.value < 0.95 { format!("{:.1}%", n.value) } else { format!("{:.0}%", n.value) }
}

pub fn stats_count(n: StatNumber) -> String {
    if available(n) { format!("{:.0}", n.value) } else { "\u{2014}".into() }
}

/// "HH:MM UTC" of epoch milliseconds.
pub fn stats_time(ms: StatNumber) -> String {
    if !available(ms) || ms.value <= 0.0 {
        return "unavailable".into();
    }
    let minutes = (ms.value / 60000.0).floor();
    format!("{:02}:{:02} UTC", ((minutes / 60.0).floor() % 24.0) as i32, (minutes % 60.0) as i32)
}

/// Server cadence, default 5s, minimum 2s; capped at the timer's signed-int limit.
pub fn stats_poll_ms(host: Option<&StatsHost>) -> i32 {
    let Some(host) = host.filter(|h| available(h.interval_ms) && h.interval_ms.value > 0.0) else { return 5000 };
    let ms = host.interval_ms.value;
    if ms < 2000.0 {
        return 2000;
    }
    if ms > i32::MAX as f64 { i32::MAX } else { ms as i32 }
}

/// An absolute deadline in epoch seconds, never shortened, with bounded retry/backoff arithmetic.
pub fn stats_retry_deadline(now: f64, previous: f64, failures: i32, retry_after: f64) -> f64 {
    let capped = failures.clamp(1, 6);
    let mut delay = 2f64.powi(capped).min(60.0);
    if retry_after.is_finite() && retry_after > delay {
        delay = retry_after;
    }
    let until = now + delay.ceil();
    if previous > until { previous } else { until }
}

/// One figure on a resources screen: what it is, its value, a line under it, and how full it is.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StatTile {
    pub label: String,
    pub value: String,
    pub detail: String,
    pub fraction: StatNumber,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StatsUnit {
    #[default]
    Percent,
    Bytes,
    Number,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct StatsPoint {
    pub at_ms: f64,
    pub number: StatNumber,
}

/// A chart line. Points keep missing metrics as gaps; `points.len()` is the C `count`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StatsSeries {
    pub title: &'static str,
    pub label: &'static str,
    pub unit: StatsUnit,
    pub slot: i32,
    pub points: Vec<StatsPoint>,
    pub valid_count: usize,
    pub first_ms: f64,
    pub last_ms: f64,
    pub maximum: f64,
    pub gap_ms: f64,
    pub latest: StatNumber,
}

impl StatsSeries {
    pub fn count(&self) -> usize {
        self.points.len()
    }
}
