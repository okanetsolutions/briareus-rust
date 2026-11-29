//! Port of core/usage.c: the usage screen's windows (presets and custom calendar ranges), its query arguments and
//! cache keys, and the comparison with the previous window and pricing coverage read from a usage ledger.

use crate::json::Json;

pub const USAGE_CUSTOM: i32 = 6;
pub const USAGE_PERIOD_COUNT: i32 = 7;
pub const USAGE_MAX_DAYS: i32 = 366;

pub const USAGE_PERIOD_IDS: [&str; 7] = ["month", "prev", "all", "today", "7d", "30d", "custom"];
pub const USAGE_PERIOD_LABELS: [&str; 7] =
    ["This month", "Last month", "All time", "Today", "Last 7 days", "Last 30 days", "Custom range\u{2026}"];

/// Two `YYYY-MM-DD` days, ordered.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UsageRange {
    pub from: String,
    pub to: String,
}

impl UsageRange {
    pub fn new(from: &str, to: &str) -> UsageRange {
        UsageRange { from: from.into(), to: to.into() }
    }
}

/// A preset period (an index into [`USAGE_PERIOD_IDS`]) or [`USAGE_CUSTOM`] with its range.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UsageWindow {
    pub period: i32,
    pub range: UsageRange,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum UsageChangeKind {
    #[default]
    Unavailable,
    Unchanged,
    New,
    Percent,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct UsageChange {
    pub kind: UsageChangeKind,
    pub percent: f64,
}

pub const USAGE_COST: usize = 0;
pub const USAGE_TOKENS: usize = 1;
pub const USAGE_SESSIONS: usize = 2;
pub const USAGE_METRIC_COUNT: usize = 3;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct UsageComparison {
    pub present: bool,
    pub partial_elapsed: bool,
    pub partial_cost: bool,
    pub from_ms: f64,
    pub to_ms: f64,
    pub changes: [UsageChange; USAGE_METRIC_COUNT],
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct UsagePricing {
    pub turns: i32,
    pub priced_turns: i32,
    pub percent: i32,
}

fn change(current: &Json, previous: &Json, key: &str) -> UsageChange {
    let (Some(old), Some(now)) = (previous.get(key).num(), current.get(key).num()) else {
        return UsageChange::default();
    };
    if old == 0.0 {
        let kind = if now != 0.0 { UsageChangeKind::New } else { UsageChangeKind::Unchanged };
        return UsageChange { kind, percent: 0.0 };
    }
    UsageChange { kind: UsageChangeKind::Percent, percent: (now - old) / old * 100.0 }
}

/// Reads the previous window and changes from a usage ledger payload.
pub fn usage_comparison(usage: &Json) -> UsageComparison {
    let previous = usage.get("comparison");
    if !previous.is_object() {
        return UsageComparison::default();
    }
    UsageComparison {
        present: true,
        from_ms: previous.get("from").num_or(0.0),
        to_ms: previous.get("to").num_or(0.0),
        partial_elapsed: previous.get("partial").bool_is(true),
        partial_cost: usage.get("unpricedTurns").int_or(0) != 0 || previous.get("unpricedTurns").int_or(0) != 0,
        changes: [
            change(usage, previous, "costUsd"),
            change(usage, previous, "totalTokens"),
            change(usage, previous, "sessions"),
        ],
    }
}

/// Missing or non-integer turn counts default to zero; coverage rounds to the nearest whole percent.
pub fn usage_pricing(usage: &Json) -> UsagePricing {
    let turns = usage.get("turns").int_or(0);
    let priced_turns = turns - usage.get("unpricedTurns").int_or(0);
    let percent = if turns != 0 { (priced_turns as f64 * 100.0 / turns as f64 + 0.5) as i32 } else { 0 };
    UsagePricing { turns, priced_turns, percent }
}

fn month_days(y: i32, m: i32) -> i32 {
    const DAYS: [i32; 12] = [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    DAYS[(m - 1) as usize] + (m == 2 && y % 4 == 0 && (y % 100 != 0 || y % 400 == 0)) as i32
}

fn parse_day(s: &str) -> Option<(i32, i32, i32)> {
    let b = s.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    if !b.iter().enumerate().all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit()) {
        return None;
    }
    let (y, m, d) = (s[0..4].parse().ok()?, s[5..7].parse().ok()?, s[8..10].parse().ok()?);
    if y < 100 || !(1..=12).contains(&m) || d < 1 || d > month_days(y, m) {
        return None;
    }
    Some((y, m, d))
}

fn ordinal(y: i32, m: i32, d: i32) -> i32 {
    let before = y - 1;
    365 * before + before / 4 - before / 100 + before / 400 + d + (1..m).map(|i| month_days(y, i)).sum::<i32>()
}

/// Strict Gregorian days (0100..9999, matching the server's four-digit Date constructor). Orders the days and accepts
/// at most 366 inclusive days.
pub fn usage_range_make(a: &str, b: &str) -> Option<UsageRange> {
    let (y, m, d) = parse_day(a)?;
    let first = ordinal(y, m, d);
    let (y, m, d) = parse_day(b)?;
    let last = ordinal(y, m, d);
    if (last - first).abs() >= USAGE_MAX_DAYS {
        return None;
    }
    Some(if first <= last { UsageRange::new(a, b) } else { UsageRange::new(b, a) })
}

/// Six calendar days before today through today; no epoch or timezone conversion.
pub fn usage_range_last_week(today: &str) -> Option<UsageRange> {
    let (mut y, mut m, mut d) = parse_day(today)?;
    for _ in 0..6 {
        d -= 1;
        if d != 0 {
            continue;
        }
        m -= 1;
        if m == 0 {
            m = 12;
            y -= 1;
        }
        d = month_days(y, m);
    }
    usage_range_make(&format!("{y:04}-{m:02}-{d:02}"), today)
}

/// Picks a preset; false for custom, one out of range, or the one already picked.
pub fn usage_window_set_period(window: &mut UsageWindow, period: i32) -> bool {
    if !(0..USAGE_CUSTOM).contains(&period) || period == window.period {
        return false;
    }
    window.period = period;
    true
}

/// `None` (picker cancellation) or invalid input leaves the window unchanged.
pub fn usage_window_set_range(window: &mut UsageWindow, range: Option<&UsageRange>) -> bool {
    let Some(normalized) = range.and_then(|r| usage_range_make(&r.from, &r.to)) else { return false };
    window.range = normalized;
    window.period = USAGE_CUSTOM;
    true
}

/// Days travel unchanged for interpretation in the server's zone.
pub fn usage_window_label(window: &UsageWindow) -> String {
    if window.period != USAGE_CUSTOM {
        return USAGE_PERIOD_LABELS[window.period as usize].to_string();
    }
    // Include years, also for cross-year ranges; no local midnight conversion is needed.
    if window.range.from == window.range.to {
        return window.range.from.clone();
    }
    format!("{} \u{2013} {}", window.range.from, window.range.to)
}

pub fn usage_window_args(window: &UsageWindow) -> Json {
    let mut args = Json::object();
    args.set("period", USAGE_PERIOD_IDS[window.period as usize]);
    if window.period == USAGE_CUSTOM {
        args.set("from", window.range.from.as_str());
        args.set("to", window.range.to.as_str());
    }
    args
}

/// The preset cache key, or `None` for custom/filtered queries; uses the answered request.
pub fn usage_query_cache_key(args: &Json) -> Option<&'static str> {
    const KEYS: [&str; 6] = ["usage:month", "usage:prev", "usage:all", "usage:today", "usage:7d", "usage:30d"];
    if args.count() != 1 {
        return None;
    }
    let period = args.get("period").str()?;
    USAGE_PERIOD_IDS[..USAGE_CUSTOM as usize].iter().position(|p| *p == period).map(|i| KEYS[i])
}
