//! Port of app/screen_server_resources.c: Server, the dashboard of the server's host, process, disks and history,
//! with its open sessions (busiest first) read on an independent channel. Each row opens that session's Resources.
//! The read machinery is the Resources family's (`screens::resources`).

use super::resources::internal::{RESOURCES_OPEN, Reading, ResourcesScreen};
use super::resources::{current, discard_revoked, now, retry_until};
use super::{Cx, ScreenKind, ScreenRef};
use crate::doc::{ButtonStyle, Doc};
use crate::store;
use crate::theme::{DT_WORDBREAK, FontId, px, theme};
use briareus_core::server_stats::stats_series_copy;
use briareus_core::server_stats_view::{server_stats_disk_tile, server_stats_tiles, stats_age};
use briareus_core::stats::{StatNumber, stats_bytes, stats_percent, stats_processes, stats_time};
use briareus_core::stats_view::stats_cpu_share;

pub const KIND: ScreenKind = ScreenKind::ServerResources;

/// C `server_resources_screen_new`.
pub fn new() -> ScreenRef {
    super::resources::server_new()
}

/// C `channel`: a channel's state lines; true when its figures follow.
fn channel(s: &mut Reading, doc: &mut Doc, w: i32, at: impl Fn(&Reading) -> StatNumber) -> bool {
    let t = theme();
    if !current(s) {
        doc.notice(0, w, "This connection or token does not support these figures.");
        return false;
    }
    discard_revoked(s);
    if let Some(error) = &s.error {
        doc.notice(0, w, error);
    }
    let until = retry_until(s);
    if until > now() {
        let text = format!("Reads paused until {}", stats_time(StatNumber::known(until * 1000.0)));
        doc.text(0, w, &text, FontId::Caption, t.muted, DT_WORDBREAK);
    }
    if !s.loaded {
        if s.error.is_none() && until <= now() {
            doc.loading(0, w, Some("Loading resources…"));
        }
        return false;
    }
    let text = format!(
        "{} · last read {} · {}",
        if s.fresh { "Last successful figures" } else { "Figures may be stale" },
        stats_time(StatNumber::known(s.received_at * 1000.0)),
        stats_age(at(s), now())
    );
    doc.text(0, w, &text, FontId::Caption, t.muted, DT_WORDBREAK);
    true
}

fn session_rows(screen: &mut ResourcesScreen, doc: &mut Doc, w: i32) {
    let t = theme();
    let Some(list) = screen.list.clone() else { return };
    doc.section(0, w, "Open sessions · busiest first");
    let mut list = list.borrow_mut();
    if !channel(&mut list, doc, w, |l| l.sessions.at_ms) {
        return;
    }
    if list.sessions.items.is_empty() {
        doc.text(0, w, "No session is open.", FontId::Footnote, t.muted, DT_WORDBREAK);
    }
    screen.action_first = screen.action_next;
    screen.action_count.set(list.sessions.items.len());
    screen.action_next += list.sessions.items.len() as isize;
    let enabled = store::supports("session_stats");
    for (i, row) in list.sessions.items.iter().enumerate() {
        let line = format!(
            "{} of one core · {} · {} · {} on disk (measured {}) · {}",
            stats_percent(row.figures.cpu),
            stats_bytes(row.figures.memory),
            stats_processes(row.figures.processes, true),
            stats_bytes(row.disk_bytes),
            stats_time(row.disk_at_ms),
            stats_age(row.at_ms, now())
        );
        let b = doc.box_begin(0, w, px(12), t.raise, t.line, px(12));
        doc.button(
            px(12),
            w - px(24),
            row.record.display_title(),
            ButtonStyle::Bordered,
            RESOURCES_OPEN,
            screen.action_first + i as isize,
            enabled,
        );
        doc.text(px(12), w - px(24), &line, FontId::Footnote, t.muted, DT_WORDBREAK);
        doc.stat_gauge(px(12), w - px(24), stats_cpu_share(&row.figures, &list.sessions.host));
        doc.box_end(b, px(12));
        doc.space(px(8));
    }
}

/// C `server_resources_layout`.
pub(crate) fn layout(screen: &mut ResourcesScreen, _cx: &Cx, doc: &mut Doc) {
    let t = theme();
    let w = doc.width;
    screen.action_count.set(0);
    doc.space(px(12));
    let ch = screen.ch.clone();
    {
        let mut s = ch.borrow_mut();
        if !current(&s) {
            doc.notice(0, w, "Reopen Server on a connection with resource access.");
            return;
        }
        discard_revoked(&mut s);
        if channel(&mut s, doc, w, |s| s.server.at_ms) {
            doc.stat_tiles(0, w, &server_stats_tiles(&s.server));
            doc.text(
                0,
                w,
                "Byte labels use powers of 1024. Process CPU is relative to one core; CPU gauges and chart lines use the whole machine.",
                FontId::Caption,
                t.muted,
                DT_WORDBREAK,
            );
            if !s.server.disks.is_empty() {
                doc.section(0, w, "Disks");
            }
            for disk in &s.server.disks {
                doc.stat_tiles(0, w, &[server_stats_disk_tile(disk)]);
            }
            doc.section(0, w, "Last hour");
            for line in &s.server.lines {
                doc.stats_chart(0, w, stats_series_copy(line));
            }
        }
    }
    session_rows(screen, doc, w);
}
