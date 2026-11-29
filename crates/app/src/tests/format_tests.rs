//! Port of tests/app_format_tests.c: theme.rs's formatting, colour and scaling helpers, and attach.rs's file sizes.

use crate::canvas::font_height;
use crate::theme::*;
use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
use windows::core::{PCWSTR, w};

fn ensure_theme() {
    if theme().canvas == 0 {
        theme_init();
    }
}

fn hex(v: u32) -> Color {
    rgb_hex(v)
}

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64
}

/// The local wall clock through a second route (the active zone's own rules, not the dynamic zone the app reads), in
/// the locale's words, to compare with the app's.
fn local_systemtime(t: i64) -> SYSTEMTIME {
    use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
    let u = (t as u64) * 10_000_000 + 116_444_736_000_000_000;
    let ft = FILETIME { dwLowDateTime: u as u32, dwHighDateTime: (u >> 32) as u32 };
    let (mut utc, mut local) = (SYSTEMTIME::default(), SYSTEMTIME::default());
    // SAFETY: structs on the stack.
    unsafe {
        FileTimeToSystemTime(&ft, &mut utc).unwrap();
        SystemTimeToTzSpecificLocalTime(None, &utc, &mut local).unwrap();
    }
    local
}
fn until_nul(buf: &[u16]) -> String {
    let n = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..n])
}
fn locale_clock(t: i64) -> String {
    use windows::Win32::Globalization::{GetTimeFormatEx, TIME_NOSECONDS};
    let st = local_systemtime(t);
    let mut buf = [0u16; 64];
    // SAFETY: a buffer of 64.
    unsafe { GetTimeFormatEx(PCWSTR::null(), TIME_NOSECONDS, Some(&st), PCWSTR::null(), Some(&mut buf)) };
    until_nul(&buf)
}
fn locale_date(t: i64, picture: PCWSTR) -> String {
    use windows::Win32::Globalization::{ENUM_DATE_FORMATS_FLAGS, GetDateFormatEx};
    let st = local_systemtime(t);
    let mut buf = [0u16; 64];
    // SAFETY: a static picture and a buffer of 64.
    unsafe { GetDateFormatEx(PCWSTR::null(), ENUM_DATE_FORMATS_FLAGS(0), Some(&st), picture, Some(&mut buf), PCWSTR::null()) };
    until_nul(&buf)
}

// MARK: - Times

#[test]
fn event_time_today_is_the_clock_alone() {
    let now = now();
    assert_eq!(format_event_time(now), locale_clock(now));
}

#[test]
fn event_time_on_another_day_names_the_day() {
    let now = now();
    for when in [now - 3 * 86400, now + 3 * 86400] {
        let day = locale_date(when, w!("MMM d"));
        let got = format_event_time(when);
        assert!(got.starts_with(&format!("{day}, ")), "{got}");
        assert_eq!(got, format!("{day}, {}", locale_clock(when)));
    }
}

#[test]
fn event_times_take_the_offset_of_their_own_date() {
    // Noon UTC on 1 January and 1 July 2026: one in standard time and one in daylight time wherever the zone has both.
    for when in [1767268800, 1782907200] {
        let expected = format!("{}, {}", locale_date(when, w!("MMM d")), locale_clock(when));
        assert_eq!(format_event_time(when), expected);
        assert_eq!(format_date_abbrev(when), locale_date(when, w!("MMM d, yyyy")));
    }
}

#[test]
fn date_abbrev_is_month_day_and_year() {
    let now = now();
    let got = format_date_abbrev(now);
    assert_eq!(got, locale_date(now, w!("MMM d, yyyy")));
    let year = local_systemtime(now).wYear.to_string();
    assert!(got.contains(&year), "{got}");
}

#[test]
fn relative_time_steps_from_minutes_to_years() {
    let now = now();
    // Each case sits at a bucket's lower edge or inside it, so a second passing during the test changes nothing.
    assert_eq!(format_relative(now), "now");
    assert_eq!(format_relative(now - 30), "now");
    assert_eq!(format_relative(now - 60), "1m ago");
    assert_eq!(format_relative(now - 59 * 60 - 20), "59m ago");
    assert_eq!(format_relative(now - 3600), "1h ago");
    assert_eq!(format_relative(now - 23 * 3600 - 60), "23h ago");
    assert_eq!(format_relative(now - 86400), "1d ago");
    assert_eq!(format_relative(now - 6 * 86400 - 60), "6d ago");
    assert_eq!(format_relative(now - 7 * 86400), "1w ago");
    assert_eq!(format_relative(now - 29 * 86400), "4w ago");
    assert_eq!(format_relative(now - 30 * 86400), "1mo ago");
    assert_eq!(format_relative(now - 364 * 86400), "12mo ago");
    assert_eq!(format_relative(now - 365 * 86400), "1y ago");
    assert_eq!(format_relative(now - 3 * 365 * 86400 - 60), "3y ago");
}

#[test]
fn relative_time_in_the_future_has_no_ago() {
    let now = now();
    assert_eq!(format_relative(now + 30), "now");
    assert_eq!(format_relative(now + 150), "2m");
    assert_eq!(format_relative(now + 2 * 3600 + 30), "2h");
    assert_eq!(format_relative(now + 3 * 86400 + 30), "3d");
}

#[test]
fn duration_shows_the_two_largest_units() {
    assert_eq!(format_duration_ms(0.0), "0s");
    assert_eq!(format_duration_ms(999.0), "0s");
    assert_eq!(format_duration_ms(1000.0), "1s");
    assert_eq!(format_duration_ms(59999.0), "59s");
    assert_eq!(format_duration_ms(60000.0), "1m 0s");
    assert_eq!(format_duration_ms(3599000.0), "59m 59s");
    assert_eq!(format_duration_ms(3600000.0), "1h 0m");
    assert_eq!(format_duration_ms(3661000.0), "1h 1m");
    assert_eq!(format_duration_ms(25.0 * 3600000.0 + 61000.0), "25h 1m");
}

#[test]
fn negative_durations_and_clocks_are_zero() {
    assert_eq!(format_duration_ms(-5000.0), "0s");
    assert_eq!(format_clock(-5), "0:00");
}

#[test]
fn clock_is_minutes_and_padded_seconds() {
    assert_eq!(format_clock(0), "0:00");
    assert_eq!(format_clock(9), "0:09");
    assert_eq!(format_clock(59), "0:59");
    assert_eq!(format_clock(60), "1:00");
    assert_eq!(format_clock(605), "10:05");
    assert_eq!(format_clock(3600), "60:00");
}

// MARK: - Numbers

#[test]
fn tokens_abbreviate_as_the_dashboard_does() {
    assert_eq!(format_tokens(0.0), "0");
    assert_eq!(format_tokens(999.0), "999");
    assert_eq!(format_tokens(999.9), "999");
    assert_eq!(format_tokens(1000.0), "1.0k");
    assert_eq!(format_tokens(42900.0), "42.9k");
    assert_eq!(format_tokens(1e6), "1.0M");
    assert_eq!(format_tokens(19.1e6), "19.1M");
    assert_eq!(format_tokens(839.1e6), "839.1M");
    assert_eq!(format_tokens(1e9), "1.0B");
    assert_eq!(format_tokens(21.6e9), "21.6B");
}

#[test]
fn tokens_that_round_up_to_the_next_unit_take_it() {
    assert_eq!(format_tokens(999949.0), "999.9k");
    assert_eq!(format_tokens(999999.0), "1.0M");
    assert_eq!(format_tokens(999949999.0), "999.9M");
    assert_eq!(format_tokens(999999999.0), "1.0B");
}

#[test]
fn cost_has_a_dollar_sign_and_two_decimals() {
    assert_eq!(format_cost(33.35), "$33.35");
    assert_eq!(format_cost(0.0), "$0.00");
    assert_eq!(format_cost(0.004), "$0.00");
    assert_eq!(format_cost(2.0), "$2.00");
    assert_eq!(format_cost(1234.5), "$1234.50");
}

// MARK: - Colours

#[test]
fn blend_mixes_each_channel_and_clamps_alpha() {
    assert_eq!(blend(rgb(255, 0, 0), rgb(0, 0, 255), 0.5), rgb(128, 0, 128));
    assert_eq!(blend(rgb(200, 100, 50), rgb(0, 0, 0), 1.0), rgb(200, 100, 50));
    assert_eq!(blend(rgb(200, 100, 50), rgb(10, 20, 30), 0.0), rgb(10, 20, 30));
    assert_eq!(blend(rgb(200, 100, 50), rgb(10, 20, 30), -1.0), rgb(10, 20, 30));
    assert_eq!(blend(rgb(200, 100, 50), rgb(10, 20, 30), 2.0), rgb(200, 100, 50));
    assert_eq!(blend(rgb(255, 255, 255), rgb(0, 0, 0), 0.15), rgb(38, 38, 38));
}

fn channels(c: Color) -> u32 {
    (c & 0xFF) + ((c >> 8) & 0xFF) + ((c >> 16) & 0xFF)
}

#[test]
fn palette_follows_the_app_mode() {
    ensure_theme();
    let t = theme();
    if t.dark {
        assert_eq!(t.canvas, hex(0x262624));
        assert_eq!(t.sidebar, hex(0x1F1E1D));
        assert_eq!(t.raise, hex(0x30302E));
        assert_eq!(t.ink, hex(0xE8E6E1));
        assert_eq!(t.accent, hex(0xD97757));
        assert_eq!(t.on_accent, hex(0x1B1B19));
        assert_eq!(t.thumb, hex(0x3C3B38));
    } else {
        assert_eq!(t.canvas, hex(0xFAF9F5));
        assert_eq!(t.sidebar, hex(0xF0EEE6));
        assert_eq!(t.raise, hex(0xFFFFFF));
        assert_eq!(t.ink, hex(0x1F1E1D));
        assert_eq!(t.accent, hex(0xC96442));
        assert_eq!(t.on_accent, hex(0xFFFFFF));
        assert_eq!(t.thumb, hex(0xCFCBC0));
    }
    // Text reads on the canvas: light ink on a dark canvas, dark ink on a light one.
    let (ink, canvas) = (channels(t.ink), channels(t.canvas));
    assert!(if t.dark { ink > canvas } else { ink < canvas });
}

#[test]
fn palette_aliases_name_the_same_colours() {
    ensure_theme();
    let t = theme();
    assert_eq!(t.background, t.canvas);
    assert_eq!(t.surface, t.raise);
    assert_eq!(t.elevated, t.raise);
    assert_eq!(t.bubble, t.raise);
    assert_eq!(t.border, t.line);
    assert_eq!(t.code, t.sunken);
    assert_eq!(t.success, t.ok);
    assert_eq!(t.warning, t.warn);
    assert_eq!(t.text, t.ink);
    assert_eq!(t.secondary, t.muted);
    assert_eq!(t.tertiary, blend(t.muted, t.canvas, 0.7));
    assert_eq!(t.white, rgb(255, 255, 255));
}

#[test]
fn refresh_reports_a_change_only_once() {
    ensure_theme();
    let saved = theme();
    assert!(!theme_refresh());
    assert_eq!(theme(), saved);
    // A palette never filled in counts as a change.
    set_theme(Palette { canvas: 0, ..saved });
    assert!(theme_refresh());
    assert_eq!(theme().canvas, saved.canvas);
    assert!(!theme_refresh());
    set_theme(saved);
}

#[test]
fn status_colours_are_green_running_amber_waiting_grey_idle() {
    ensure_theme();
    let t = theme();
    for s in ["running", "queued", "preparing", "starting"] {
        assert_eq!(theme_status_color(s), t.ok, "{s}");
    }
    assert_eq!(theme_status_color("idle"), t.dot);
    for s in ["waiting", "interrupted", "cancelled"] {
        assert_eq!(theme_status_color(s), t.warn, "{s}");
    }
    assert_eq!(theme_status_color("failed"), t.danger);
    assert_eq!(theme_status_color("error"), t.danger);
    assert_eq!(theme_status_color("closed"), t.dot);
    assert_eq!(theme_status_color("Running"), t.dot);
    assert_eq!(theme_status_color(""), t.dot);
}

#[test]
fn status_colours_follow_a_swapped_palette() {
    ensure_theme();
    let saved = theme();
    set_theme(Palette { accent: rgb(1, 0, 0), ok: rgb(2, 0, 0), warn: rgb(3, 0, 0), danger: rgb(4, 0, 0), dot: rgb(5, 0, 0), ..saved });
    assert_eq!(theme_status_color("running"), rgb(2, 0, 0));
    assert_eq!(theme_status_color("idle"), rgb(5, 0, 0));
    assert_eq!(theme_status_color("cancelled"), rgb(3, 0, 0));
    assert_eq!(theme_status_color("error"), rgb(4, 0, 0));
    assert_eq!(theme_status_color("archived"), rgb(5, 0, 0));
    set_theme(saved);
}

// MARK: - Scaling

#[test]
fn px_scales_with_the_dpi() {
    ensure_theme();
    assert_eq!(theme_dpi(), 96);
    assert_eq!(px(10), 10);
    let body = font_height(FontId::Body);
    theme_set_dpi(144);
    assert_eq!(theme_dpi(), 144);
    assert_eq!(px(10), 15);
    assert_eq!(px(7), 11);
    assert_eq!(px(-4), -6);
    assert_eq!(px(0), 0);
    theme_set_dpi(192);
    assert_eq!(px(13), 26);
    assert!(font_height(FontId::Body) > body);
    theme_set_dpi(96);
    assert_eq!(font_height(FontId::Body), body);
}

#[test]
fn an_unusable_dpi_falls_back_to_96() {
    ensure_theme();
    theme_set_dpi(0);
    assert_eq!(theme_dpi(), 96);
    assert_eq!(px(12), 12);
    theme_set_dpi(-120);
    assert_eq!(theme_dpi(), 96);
    theme_set_dpi(96);
}

// MARK: - Working indicator

#[test]
fn working_glyph_cycles_every_ten_ticks() {
    assert_eq!(working_glyph(0), "\u{00B7}");
    assert_eq!(working_glyph(1), "\u{2722}");
    assert_eq!(working_glyph(4), "\u{273B}");
    assert_eq!(working_glyph(5), "\u{273D}");
    assert_eq!(working_glyph(9), "\u{2722}");
    assert_eq!(working_glyph(10), working_glyph(0));
    assert_eq!(working_glyph(1234567), working_glyph(7));
}

#[test]
fn working_glyph_wraps_negative_ticks() {
    assert_eq!(working_glyph(-1), working_glyph(9));
    assert_eq!(working_glyph(-10), working_glyph(0));
    assert_eq!(working_glyph(-13), working_glyph(7));
    assert!(!working_glyph(i32::MIN).is_empty());
}

#[test]
fn working_verb_changes_every_25_ticks() {
    assert_eq!(working_verb(0), "Working");
    assert_eq!(working_verb(24), "Working");
    assert_eq!(working_verb(25), "Thinking");
    assert_eq!(working_verb(50), "Reasoning");
    assert_eq!(working_verb(75), "Tinkering");
    assert_eq!(working_verb(100), "Crafting");
    assert_eq!(working_verb(125), "Pondering");
    assert_eq!(working_verb(150), "Working");
}

#[test]
fn working_verb_wraps_negative_ticks() {
    // Division truncates toward zero, so -24...24 all read "Working".
    assert_eq!(working_verb(-24), "Working");
    assert_eq!(working_verb(-25), "Pondering");
    assert_eq!(working_verb(-150), "Working");
    assert!(!working_verb(i32::MIN).is_empty());
}

#[test]
fn format_file_size_rounds_up_to_kilobytes_and_tenths_of_megabytes() {
    use crate::attach::format_file_size;
    assert_eq!(format_file_size(0), "1 KB");
    assert_eq!(format_file_size(1), "1 KB");
    assert_eq!(format_file_size(1023), "1 KB");
    assert_eq!(format_file_size(1024), "1 KB");
    assert_eq!(format_file_size(1025), "2 KB");
    assert_eq!(format_file_size(500 * 1024), "500 KB");
    assert_eq!(format_file_size(1024 * 1024 - 1), "1024 KB");
    assert_eq!(format_file_size(1024 * 1024), "1.0 MB");
    assert_eq!(format_file_size(1024 * 1024 + 1024 * 1024 / 2), "1.5 MB");
    assert_eq!(format_file_size(1024 * 1024 + 1024 * 1024 / 20 - 1), "1.0 MB");
    assert_eq!(format_file_size(25 * 1024 * 1024), "25.0 MB");
}
