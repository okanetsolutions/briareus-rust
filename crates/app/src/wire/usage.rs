//! TODO(wire): core::usage. `UsageRange` from core/usage.h, with what the usage range dialog needs to check one.

/// The custom range's index among the periods.
pub const USAGE_CUSTOM: usize = 6;
pub const USAGE_PERIOD_COUNT: usize = 7;
/// The most inclusive days a range spans.
pub const USAGE_MAX_DAYS: i32 = 366;

/// The periods' ids, as the server takes them.
pub const USAGE_PERIOD_IDS: [&str; USAGE_PERIOD_COUNT] = ["month", "prev", "all", "today", "7d", "30d", "custom"];
pub const USAGE_PERIOD_LABELS: [&str; USAGE_PERIOD_COUNT] =
    ["This month", "Last month", "All time", "Today", "Last 7 days", "Last 30 days", "Custom range\u{2026}"];

/// Two inclusive YYYY-MM-DD days, `from` first (C `UsageRange`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UsageRange {
    pub from: String,
    pub to: String,
}

fn month_days(y: i32, m: i32) -> i32 {
    const DAYS: [i32; 12] = [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    DAYS[(m - 1) as usize] + i32::from(m == 2 && y % 4 == 0 && (y % 100 != 0 || y % 400 == 0))
}

fn parse_day(s: &str) -> Option<(i32, i32, i32)> {
    let b = s.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    if !b.iter().enumerate().all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit()) {
        return None;
    }
    let (y, m, d) = (s[..4].parse().ok()?, s[5..7].parse().ok()?, s[8..].parse().ok()?);
    if y < 100 || !(1..=12).contains(&m) || d < 1 || d > month_days(y, m) {
        return None;
    }
    Some((y, m, d))
}

fn ordinal((y, m, d): (i32, i32, i32)) -> i32 {
    let before = y - 1;
    365 * before + before / 4 - before / 100 + before / 400 + d + (1..m).map(|i| month_days(y, i)).sum::<i32>()
}

impl UsageRange {
    /// Strict Gregorian days (0100..9999, matching the server's four-digit Date constructor), ordered, spanning at
    /// most 366 inclusive days; `None` otherwise (C `usage_range_make`).
    pub fn make(a: &str, b: &str) -> Option<UsageRange> {
        let first = ordinal(parse_day(a)?);
        let last = ordinal(parse_day(b)?);
        if (last - first).abs() >= USAGE_MAX_DAYS {
            return None;
        }
        let (from, to) = if first <= last { (a, b) } else { (b, a) };
        Some(UsageRange { from: from.to_string(), to: to.to_string() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges_are_ordered_strict_and_bounded() {
        let r = UsageRange::make("2026-03-01", "2026-02-01").unwrap();
        assert_eq!((r.from.as_str(), r.to.as_str()), ("2026-02-01", "2026-03-01"));
        assert!(UsageRange::make("2024-02-29", "2024-02-29").is_some());
        assert!(UsageRange::make("2023-02-29", "2023-03-01").is_none());
        assert!(UsageRange::make("2026-1-01", "2026-01-02").is_none());
        assert!(UsageRange::make("0099-01-01", "0099-01-02").is_none());
        assert!(UsageRange::make("2025-01-01", "2025-12-31").is_some());
        assert!(UsageRange::make("2024-01-01", "2024-12-31").is_some());
        assert!(UsageRange::make("2024-01-01", "2025-01-01").is_none());
    }
}
