//! Port of app/screen_dashboard_breakdown.c: the numbers as the dashboard words them, the tiles, the insights and the
//! breakdown cards.

use super::charts::{chart, ring_at, share_series};
use super::internal::{ACT_OPEN_SESSION, ACT_ROW, DashboardScreen, FilterId, ROW_STRIDE, Ring};
use super::tables::{Table, usage_cells};
use crate::doc::Doc;
use crate::theme::{
    DT_LEFT, DT_RIGHT, DT_SINGLELINE, DT_END_ELLIPSIS, DT_WORDBREAK, FontId, TextFlags, format_date_abbrev,
    format_duration_ms, px, theme,
};
use briareus_core::json::Json;
use briareus_core::strutil::wide_to_utf8;
use briareus_core::usage::{
    USAGE_CUSTOM, USAGE_METRIC_COUNT, UsageChangeKind, UsageWindow, usage_comparison, usage_pricing, usage_window_label,
};
use windows::Win32::Foundation::SYSTEMTIME;
use windows::Win32::Globalization::{ENUM_DATE_FORMATS_FLAGS, GetDateFormatEx};
use windows::core::{HSTRING, PCWSTR};

/// The dashboard's ACTIVITY_LABELS: what each kind of session is called on its row.
const ACTIVITIES: [(&str, &str); 17] = [
    ("chat", "\u{1F4AC} Chat"),
    ("preview", "\u{25B6} Run"),
    ("code-review", "\u{2315} Code review"),
    ("issue", "\u{25B6} Issue"),
    ("qa", "\u{1F50D} QA"),
    ("orchestrator", "\u{1F9ED} Orchestrator"),
    ("worker", "\u{1F477} Worker"),
    ("zeus", "\u{26A1} Zeus"),
    ("analyst", "\u{1F52C} Analyst"),
    ("pr-body-summary", "\u{270E} PR body summary"),
    ("test-sheet", "\u{1F4CB} Test sheet"),
    ("test-run", "\u{1F3AC} Test run"),
    ("solve-conflicts", "\u{1F500} Solve conflicts"),
    ("fix-checks", "\u{1F9EA} Fix failing checks"),
    ("implement-feedback", "\u{1F6E0} Implement feedback"),
    ("custom-feedback", "\u{270D} Give feedback"),
    ("delete-self-comments", "\u{1F9F9} Delete my comments"),
];

const DASH: &str = "\u{2014}";

pub(crate) fn activity_label(id: &str) -> &str {
    if id.is_empty() || id == "unknown" {
        return "Unattributed";
    }
    ACTIVITIES.iter().find(|(a, _)| *a == id).map_or(id, |(_, label)| label)
}

// MARK: - Numbers as the dashboard words them

pub(crate) fn num(u: &Json, key: &str) -> f64 {
    u.get(key).num_or(0.0)
}

pub(crate) fn count_of(u: &Json, key: &str) -> i32 {
    u.get(key).int_or(0)
}

pub(crate) fn plural(n: i32) -> &'static str {
    if n == 1 { "" } else { "s" }
}

/// fmtTokens: "21599.7M", "80.5M", "93.0k".
pub(crate) fn tokens_text(n: f64) -> String {
    if n >= 1e6 {
        format!("{:.1}M", n / 1e6)
    } else if n >= 1000.0 {
        format!("{:.1}k", n / 1000.0)
    } else {
        format!("{n:.0}")
    }
}

/// fmtCost: one price, and a `+` when some turns carry none, so the total is a floor. None when nothing was priced.
fn cost_value(u: &Json, key: &str) -> Option<String> {
    let usd = u.get(key).num()?;
    Some(format!("${usd:.2}{}", if count_of(u, "unpricedTurns") != 0 { "+" } else { "" }))
}

pub(crate) fn cost_text(u: &Json) -> Option<String> {
    cost_value(u, "costUsd")
}

pub(crate) fn cost_or_dash(u: &Json) -> String {
    cost_text(u).unwrap_or_else(|| DASH.to_string())
}

pub(crate) fn cost_note(u: &Json) -> String {
    let (unpriced, turns) = (count_of(u, "unpricedTurns"), count_of(u, "turns"));
    if unpriced != 0 {
        return format!("{unpriced} of {turns} turn{} could not be priced", plural(turns));
    }
    (if u.get("costUsd").is_null() { "no turn carries a price" } else { "every turn priced" }).to_string()
}

pub(crate) fn duration_or_dash(ms: f64) -> String {
    if ms > 0.0 { format_duration_ms(ms) } else { DASH.to_string() }
}

/// `sscanf(key, "%d-%d-%d")`: the leading numbers of a key, as many as read.
fn scan_ints(key: &str) -> Vec<i32> {
    let b = key.as_bytes();
    let (mut p, mut out) = (0, Vec::new());
    loop {
        while p < b.len() && b[p].is_ascii_whitespace() {
            p += 1;
        }
        let start = p;
        if p < b.len() && (b[p] == b'+' || b[p] == b'-') {
            p += 1;
        }
        let digits = p;
        while p < b.len() && b[p].is_ascii_digit() {
            p += 1;
        }
        if p == digits {
            break;
        }
        match key[start..p].parse() {
            Ok(n) => out.push(n),
            Err(_) => break,
        }
        // The literal dash before the next number.
        if out.len() == 3 || p >= b.len() || b[p] != b'-' {
            break;
        }
        p += 1;
    }
    out
}

fn date_text(y: i32, m: i32, d: i32, picture: &str) -> Option<String> {
    let st = SYSTEMTIME { wYear: y as u16, wMonth: m as u16, wDay: d as u16, ..Default::default() };
    let picture = HSTRING::from(picture);
    let mut buf = [0u16; 64];
    // SAFETY: the user's default locale (NULL), a picture and a buffer of 64 that outlive the call.
    let n = unsafe {
        GetDateFormatEx(PCWSTR::null(), ENUM_DATE_FORMATS_FLAGS(0), Some(&st), PCWSTR(picture.as_ptr()), Some(&mut buf), PCWSTR::null())
    };
    if n <= 0 {
        return None;
    }
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Some(wide_to_utf8(&buf[..len]))
}

/// "2026-08" or "2026-08-03" as the axis names it: "Aug 2026", "Aug 3".
pub(crate) fn bucket_name(key: Option<&str>, month: bool) -> String {
    let Some(key) = key else { return String::new() };
    let v = scan_ints(key);
    if v.len() < 2 || !(1..=12).contains(&v[1]) {
        return key.to_string();
    }
    let d = v.get(2).copied().filter(|d| *d != 0).unwrap_or(1);
    date_text(v[0], v[1], d, if month { "MMM yyyy" } else { "MMM d" }).unwrap_or_else(|| key.to_string())
}

fn month_name(key: Option<&str>) -> String {
    let Some(key) = key else { return String::new() };
    let v = scan_ints(key);
    if v.len() < 2 || !(1..=12).contains(&v[1]) {
        return key.to_string();
    }
    date_text(v[0], v[1], 1, "MMMM yyyy").unwrap_or_else(|| key.to_string())
}

/// What the window is called: the server's month by its own calendar, all time, or the span of its buckets.
pub(crate) fn window_name(u: &Json, window: &UsageWindow) -> String {
    let period = u.get("period").str();
    if period == Some("all") {
        return "all time".to_string();
    }
    if period == Some("month") || period == Some("prev") {
        return month_name(u.get("month").str());
    }
    let buckets = u.get("buckets");
    let n = buckets.count();
    if n == 0 || window.period == USAGE_CUSTOM {
        return usage_window_label(window);
    }
    let a = bucket_name(buckets.at(0).get("date").str(), false);
    let b = bucket_name(buckets.at(n - 1).get("date").str(), false);
    if a == b { a } else { format!("{a} \u{2013} {b}") }
}

pub(crate) fn model_label(m: &Json) -> String {
    let model = m.get("model").str_nonempty().unwrap_or("unknown");
    match m.get("provider").str_nonempty() {
        Some(provider) => format!("{model} ({provider})"),
        None => model.to_string(),
    }
}

/// A row of stat tiles: the label, the figure, and the line under it, four across (two on a narrow pane).
pub(crate) fn tiles(doc: &mut Doc, x: i32, w: i32, labels: &[&str], values: &[String], subs: &[String]) {
    let t = theme();
    let cols = if w >= px(640) { 4 } else { 2 };
    let (gap, pad) = (px(8), px(12));
    let tw = (w - gap * (cols as i32 - 1)) / cols as i32;
    let n = labels.len();
    let mut start = 0;
    while start < n {
        let top = doc.y;
        let mut bottom = top;
        let mut boxes = Vec::with_capacity(cols);
        for k in 0..cols.min(n - start) {
            let i = start + k;
            let tx = x + k as i32 * (tw + gap);
            doc.y = top;
            let bx = doc.box_begin(tx, tw, pad, t.raise, t.line, px(12));
            doc.text(tx + px(14), tw - px(28), labels[i], FontId::Caption, t.muted, DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS);
            doc.space(px(4));
            doc.text(tx + px(14), tw - px(28), &values[i], FontId::Stat, t.ink, DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS);
            doc.space(px(2));
            doc.text(tx + px(14), tw - px(28), &subs[i], FontId::Caption, t.muted, DT_LEFT | DT_WORDBREAK);
            doc.box_end(bx, pad);
            bottom = bottom.max(doc.y);
            boxes.push(bx);
        }
        for bx in boxes {
            if let Some(item) = doc.item_mut(bx) {
                item.rc.bottom = bottom;
            }
        }
        doc.y = bottom + if start + cols < n { gap } else { 0 };
        start += cols;
    }
}

/// breakdownCard: the heading, then the ring beside the table on a wide pane and above it on a narrow one.
fn breakdown(doc: &mut Doc, x: i32, w: i32, heading: &str, ring: Option<&Ring>, table: Table, actions: &[i32], args: &[isize]) {
    let t = theme();
    doc.space(px(12));
    let pad = px(12);
    let (ix, iw) = (x + px(14), w - px(28));
    let bx = doc.box_begin(x, w, pad, t.raise, t.line, px(12));
    doc.text(ix, iw, heading, FontId::Caption, t.muted, DT_LEFT | DT_SINGLELINE);
    doc.space(px(6));
    let top = doc.y;
    match ring {
        Some(ring) if iw >= px(720) => {
            ring_at(doc, ix, ring);
            let ring_bottom = doc.y;
            let tx = ix + px(132) + px(20);
            doc.y = top;
            table.emit(doc, tx, ix + iw - tx, actions, args);
            doc.y = doc.y.max(ring_bottom);
        }
        _ => {
            if let Some(ring) = ring {
                ring_at(doc, ix + (iw - px(132)) / 2, ring);
                doc.space(px(16));
            }
            table.emit(doc, ix, iw, actions, args);
        }
    }
    doc.box_end(bx, pad);
}

fn row_arg(f: FilterId, i: usize) -> isize {
    f.index() as isize * ROW_STRIDE + i as isize
}

impl DashboardScreen {
    pub(crate) fn project_card(&self, doc: &mut Doc, x: i32, w: i32, u: &Json) {
        let rows = u.get("projects");
        let n = rows.count();
        if n == 0 {
            return;
        }
        let t = theme();
        const HEADS: [&str; 7] = ["Project", "Sessions", "Turns", "Tokens in / out", "Total tokens", "Time", "Cost"];
        const ALIGNS: [TextFlags; 7] = [DT_LEFT, DT_RIGHT, DT_RIGHT, DT_RIGHT, DT_LEFT, DT_RIGHT, DT_RIGHT];
        let mut table = Table::new(&HEADS, &ALIGNS);
        table.fixed[4] = 26;
        let (has_ring, ring, colors) = share_series(rows);
        let max = (0..n).map(|i| num(rows.at(i), "totalTokens")).fold(1.0, f64::max);
        let (mut actions, mut args) = (Vec::with_capacity(n), Vec::with_capacity(n));
        for (i, color) in colors.iter().enumerate() {
            let p = rows.at(i);
            let d = table.row();
            let label = p.get("label").str_nonempty().unwrap_or("unknown");
            let gone = p.get("gone").bool_is(true);
            d.cell[0] = if gone { format!("{label} (removed)") } else { label.to_string() };
            usage_cells(d, 1, p, true);
            // A project that ran nothing, or one no longer in Settings, is greyed out; it still adds up into the totals.
            if gone || count_of(p, "turns") == 0 {
                d.color.iter_mut().for_each(|c| *c = t.muted);
            }
            // The bar wears its slice's colour, which ties it to the ring; with no ring it is the accent, magnitude
            // alone.
            d.bar_col = Some(4);
            d.bar = num(p, "totalTokens") / max;
            d.bar_color = color.unwrap_or(t.accent);
            d.on = self.is_picked(FilterId::Project, option_key(p));
            actions.push(ACT_ROW);
            args.push(row_arg(FilterId::Project, i));
        }
        breakdown(doc, x, w, "By project", has_ring.then_some(&ring), table, &actions, &args);
    }

    /// The activity, provider and model cards: a swatch on each row for its slice, and the row as a filter.
    pub(crate) fn simple_card(&self, doc: &mut Doc, x: i32, w: i32, u: &Json, f: FilterId) {
        let list = match f {
            FilterId::Activity => "activities",
            FilterId::Provider => "providers",
            _ => "models",
        };
        let rows = u.get(list);
        let n = rows.count();
        if n == 0 {
            return;
        }
        let t = theme();
        let model = f == FilterId::Model;
        let mut heads: Vec<&'static str> = vec![match f {
            FilterId::Activity => "Activity",
            FilterId::Provider => "Provider",
            _ => "Model",
        }];
        let mut aligns = vec![DT_LEFT];
        if model {
            heads.push("Provider");
            aligns.push(DT_LEFT);
        }
        for rest in ["Sessions", "Turns", "Tokens in / out", "Time", "Cost"] {
            heads.push(rest);
            aligns.push(DT_RIGHT);
        }
        let mut table = Table::new(&heads, &aligns);
        let (has_ring, ring, colors) = share_series(rows);
        let (mut actions, mut args) = (Vec::with_capacity(n), Vec::with_capacity(n));
        for (i, color) in colors.iter().enumerate() {
            let r = rows.at(i);
            let d = table.row();
            let key = match f {
                FilterId::Activity => {
                    let a = r.get("activity").str_nonempty();
                    let key = a.unwrap_or("unknown");
                    d.cell[0] = activity_label(key).to_string();
                    if a.is_none() {
                        d.color[0] = t.muted;
                    }
                    key
                }
                FilterId::Provider => {
                    let p = r.get("provider").str_nonempty();
                    let key = p.unwrap_or("unknown");
                    d.cell[0] = key.to_string();
                    d.font[0] = FontId::MonoSmall;
                    if p.is_none() {
                        d.color[0] = t.muted;
                    }
                    key
                }
                _ => {
                    d.cell[0] = r.get("model").str_nonempty().unwrap_or("unknown").to_string();
                    d.font[0] = FontId::MonoSmall;
                    d.cell[1] = r.get("provider").str_nonempty().unwrap_or(DASH).to_string();
                    d.color[1] = t.muted;
                    option_key(r)
                }
            };
            usage_cells(d, if model { 2 } else { 1 }, r, false);
            d.swatch = *color;
            d.on = self.is_picked(f, key);
            actions.push(ACT_ROW);
            args.push(row_arg(f, i));
        }
        let heading = match f {
            FilterId::Activity => "By activity",
            FilterId::Provider => "By provider",
            _ => "By model",
        };
        breakdown(doc, x, w, heading, has_ring.then_some(&ring), table, &actions, &args);
    }
}

/// An option's key (C `screen_dashboard_option_key`).
pub(crate) fn option_key(o: &Json) -> &str {
    o.get("key").str().unwrap_or("")
}

fn sessions_card(doc: &mut Doc, x: i32, w: i32, u: &Json) {
    let rows = u.get("topSessions");
    let n = rows.count();
    if n == 0 {
        return;
    }
    let t = theme();
    doc.space(px(12));
    let pad = px(12);
    let (ix, iw) = (x + px(12), w - px(24));
    let bx = doc.box_begin(x, w, pad, t.raise, t.line, px(12));
    doc.text(ix, iw, "Most expensive sessions in this selection", FontId::Footnote, t.ink, DT_LEFT | DT_SINGLELINE);
    let note = "Top 10 by known cost. Deleted sessions retain their usage but cannot be reopened.";
    doc.text(ix, iw, note, FontId::Caption, t.muted, DT_LEFT | DT_WORDBREAK);
    let mut table = Table::new(&["Session", "Turns", "Tokens", "Cost"], &[DT_LEFT, DT_RIGHT, DT_RIGHT, DT_RIGHT]);
    table.head_font = FontId::FootnoteSemibold;
    table.head_color = t.ink;
    table.row_h = px(52);
    table.fixed[1..4].fill(15);
    let (mut actions, mut args) = (Vec::with_capacity(n), Vec::with_capacity(n));
    for i in 0..n {
        let r = rows.at(i);
        let d = table.row();
        d.cell[0] = r.get("label").str_nonempty().unwrap_or_else(|| option_key(r)).to_string();
        d.color[0] = t.accent;
        d.sub = Some(r.get("repo").str().unwrap_or("").to_string());
        d.cell[1] = count_of(r, "turns").to_string();
        d.cell[2] = tokens_text(num(r, "totalTokens"));
        d.cell[3] = cost_or_dash(r);
        d.font.iter_mut().for_each(|f| *f = FontId::Subheadline);
        actions.push(ACT_OPEN_SESSION);
        args.push(i as isize);
    }
    table.emit(doc, ix, iw, &actions, &args);
    doc.box_end(bx, pad);
}

/// homeInsights: the averages, how the window compares with the one before, cost per bucket and the costliest
/// sessions.
pub(crate) fn insights(doc: &mut Doc, x: i32, w: i32, u: &Json) {
    let t = theme();
    let i = u.get("insights");
    let floor = if count_of(u, "unpricedTurns") != 0 { "+" } else { "" };
    let price = |key: &str| i.get(key).num().map_or_else(|| DASH.to_string(), |v| format!("${v:.2}{floor}"));
    let pricing = usage_pricing(u);
    let values = [
        price("costPerSession"),
        price("costPerTurn"),
        i.get("averageDurationMs").num().map_or_else(|| DASH.to_string(), format_duration_ms),
        format!("{}%", pricing.percent),
    ];
    let subs = [
        "within this selection".to_string(),
        "within this selection".to_string(),
        format!("{} turns with timing", count_of(i, "timedTurns")),
        format!("{} of {} turns priced", pricing.priced_turns, pricing.turns),
    ];
    const LABELS: [&str; 4] = ["Cost / session", "Cost / turn", "Average turn duration", "Pricing coverage"];
    doc.space(px(12));
    tiles(doc, x, w, &LABELS, &values, &subs);

    let comparison = usage_comparison(u);
    if comparison.present {
        let a = format_date_abbrev((comparison.from_ms / 1000.0) as i64);
        let b = format_date_abbrev(((comparison.to_ms - 1.0) / 1000.0) as i64);
        let elapsed = if comparison.partial_elapsed { " (matching elapsed time)" } else { "" };
        let mut line = format!("Compared with {a} \u{2013} {b}{elapsed}: ");
        const NAMES: [&str; USAGE_METRIC_COUNT] = ["Cost", "Tokens", "Sessions"];
        for (k, delta) in comparison.changes.iter().enumerate() {
            if k > 0 {
                line.push_str(" \u{B7} ");
            }
            let name = NAMES[k];
            line.push_str(&match delta.kind {
                UsageChangeKind::Unavailable => format!("{name}: unavailable"),
                UsageChangeKind::New => format!("{name}: new usage (previously zero)"),
                UsageChangeKind::Unchanged => format!("{name}: unchanged"),
                UsageChangeKind::Percent => {
                    format!("{name}: {}{:.1}%", if delta.percent > 0.0 { "+" } else { "" }, delta.percent)
                }
            });
        }
        if comparison.partial_cost {
            line.push_str(" \u{B7} cost comparison is partial");
        }
        doc.space(px(12));
        doc.text(x, w, &line, FontId::Caption, t.muted, DT_LEFT | DT_WORDBREAK);
    }
    let month = u.get("unit").str() == Some("month");
    if !chart(doc, x, w, u, 1, "costUsd", if month { "Cost per month" } else { "Cost per day" }) {
        doc.space(px(12));
        doc.text(x, w, "No priced spend to plot in this selection.", FontId::Caption, t.muted, DT_LEFT);
    }
    sessions_card(doc, x, w, u);
}
