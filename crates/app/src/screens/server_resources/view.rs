//! Port of app/screen_server_resources.c: the server dashboard's page, the figures of its host, process, disks and
//! last hour.

use super::internal::ServerResourcesScreen;
use super::{current, discard_revoked, now, retry_until};
use crate::doc::Doc;
use crate::theme::{DT_WORDBREAK, FontId, px, theme};
use briareus_core::server_stats::stats_series_copy;
use briareus_core::server_stats_view::{server_stats_disk_tile, server_stats_tiles, stats_age};
use briareus_core::stats::{StatNumber, stats_time};

/// C `server_resources_layout`.
pub(crate) fn layout(screen: &mut ServerResourcesScreen, doc: &mut Doc) {
    let t = theme();
    let w = doc.width;
    doc.space(px(12));
    let mut s = screen.ch.borrow_mut();
    if !current(&s) {
        doc.notice(0, w, "Reopen Server on a connection with resource access.");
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
        "{} · last read {} · {}",
        if s.fresh { "Last successful figures" } else { "Figures may be stale" },
        stats_time(StatNumber::known(s.received_at * 1000.0)),
        stats_age(s.server.at_ms, now())
    );
    doc.text(0, w, &freshness, FontId::Caption, t.muted, DT_WORDBREAK);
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
