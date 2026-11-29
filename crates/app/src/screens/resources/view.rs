//! Port of app/screen_resources_view.c: a session's Resources page.

use super::internal::{ResourceKind, ResourcesScreen};
use super::{current, discard_revoked, now, retry_until};
use crate::doc::Doc;
use crate::screens::{Cx, server_resources};
use crate::theme::{DT_WORDBREAK, FontId, px, theme};
use briareus_core::stats::{
    STATS_ROLES, SessionStats, StatNumber, StatsUnit, stats_bytes, stats_percent, stats_processes, stats_role_label, stats_time,
};
use briareus_core::stats_view::{session_stats_series, session_stats_tiles, stats_cpu_share};

fn process_rows(reading: &SessionStats, doc: &mut Doc, w: i32) {
    let t = theme();
    let mut any = false;
    for r in 0..STATS_ROLES {
        if !reading.roles[r] {
            continue;
        }
        if !any {
            doc.section(0, w, "Processes");
        }
        any = true;
        let p = &reading.role[r];
        let line = format!(
            "{} · {} · CPU {} · {}",
            stats_role_label(r as i32),
            stats_processes(p.processes, true),
            stats_percent(p.cpu),
            stats_bytes(p.memory)
        );
        let b = doc.box_begin(0, w, px(10), t.raise, t.line, px(8));
        doc.text(px(12), w - px(24), &line, FontId::Footnote, t.ink, DT_WORDBREAK);
        doc.space(px(5));
        doc.stat_gauge(px(12), w - px(24), stats_cpu_share(p, &reading.host));
        doc.box_end(b, px(10));
        doc.space(px(6));
    }
}

/// C `resources_layout`.
pub(crate) fn layout(screen: &mut ResourcesScreen, cx: &Cx, doc: &mut Doc) {
    if screen.kind() == ResourceKind::Server {
        server_resources::layout(screen, cx, doc);
        return;
    }
    let t = theme();
    let w = doc.width;
    doc.space(px(12));
    let mut s = screen.ch.borrow_mut();
    if !current(&s) {
        doc.empty_state(
            0,
            w,
            '\u{E9D9}',
            "Resources unavailable",
            Some("This connection or token no longer supports this session's resources."),
        );
        return;
    }
    discard_revoked(&mut s);
    if let Some(error) = &s.error {
        doc.notice(0, w, error);
    }
    let until = retry_until(&s);
    let paused = until > now();
    if paused {
        let text = format!("Reads paused until {}", stats_time(StatNumber::known(until * 1000.0)));
        doc.text(0, w, &text, FontId::Caption, t.muted, DT_WORDBREAK);
    }
    if !s.loaded {
        if s.error.is_none() && !paused {
            doc.loading(0, w, Some("Loading resources…"));
        }
        return;
    }
    let freshness = format!(
        "{} · last read {} · sampled {}",
        if s.fresh { "Last successful figures" } else { "Figures may be stale" },
        stats_time(StatNumber::known(s.received_at * 1000.0)),
        stats_time(s.reading.at_ms)
    );
    doc.text(0, w, &freshness, FontId::Caption, t.muted, DT_WORDBREAK);
    let reading = &s.reading;
    if !reading.open {
        doc.empty_state(
            0,
            w,
            '\u{E9D9}',
            "The session is not open.",
            Some("Resource figures appear once the session is open and the server samples it."),
        );
        return;
    }
    doc.space(px(8));
    doc.stat_tiles(0, w, &session_stats_tiles(reading));
    if reading.disk_bytes.present {
        let text = format!("Workspace measured {}", stats_time(reading.disk_at_ms));
        doc.text(0, w, &text, FontId::Caption, t.muted, DT_WORDBREAK);
    }
    process_rows(reading, doc, w);
    doc.section(0, w, "Last hour");
    doc.stats_chart(0, w, session_stats_series(reading, StatsUnit::Percent));
    doc.stats_chart(0, w, session_stats_series(reading, StatsUnit::Bytes));
}
