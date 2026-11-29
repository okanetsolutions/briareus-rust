//! Port of core/server_stats.c: the server's own resource figures (`stats/server`) and every open session's
//! (`stats/sessions`). Strict endpoint envelopes; partial numeric metrics remain unavailable. The tiles are in
//! [`crate::server_stats_view`], re-exported here as server_stats.h declared them.

use crate::json::Json;
use crate::models::Session;
use crate::stats::{ProcessStats, StatNumber, StatsHost, StatsPoint, StatsSeries, StatsUnit};
use crate::stats_internal::{stats_figures, stats_history_gap_ms, stats_host, stats_number, stats_timestamp, stats_used};
use std::cmp::Ordering;

pub use crate::server_stats_view::{server_stats_disk_tile, server_stats_tiles, stats_age, stats_uptime};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct StatsDisk {
    pub label: String,
    pub total: StatNumber,
    pub free_bytes: StatNumber,
    pub used: StatNumber,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ServerStats {
    pub host: StatsHost,
    pub cpu: StatNumber,
    pub free_memory: StatNumber,
    pub uptime: StatNumber,
    pub load: [StatNumber; 3],
    pub process: ProcessStats,
    pub sessions: ProcessStats,
    pub heap_used: StatNumber,
    pub heap_total: StatNumber,
    pub process_uptime: StatNumber,
    pub open_sessions: StatNumber,
    pub disk_bytes: StatNumber,
    pub node: Option<String>,
    pub disks: Vec<StatsDisk>,
    /// Four lines: machine CPU, process CPU scaled to machine, used memory, process memory.
    pub lines: [StatsSeries; 4],
    pub at_ms: StatNumber,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct StatsSession {
    pub id: String,
    /// The conversation as the list knows it, or one named by its id alone.
    pub record: Session,
    pub figures: ProcessStats,
    pub at_ms: StatNumber,
    pub disk_bytes: StatNumber,
    pub disk_at_ms: StatNumber,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct OpenStats {
    pub host: StatsHost,
    /// Busiest first.
    pub items: Vec<StatsSession>,
    pub at_ms: StatNumber,
}

fn metric(j: &Json, key: &str) -> StatNumber {
    stats_number(j.get(key), true)
}

fn history(s: &mut ServerStats, samples: &Json) {
    const LABELS: [&str; 4] = ["Machine \u{b7} all cores", "Briareus \u{b7} all cores", "Machine in use", "Briareus"];
    const TITLES: [&str; 4] = ["CPU (% of machine)", "CPU (% of machine)", "Memory (binary bytes)", "Memory (binary bytes)"];
    for sample in samples.items() {
        let at = stats_timestamp(sample.get("at"));
        if at.value > s.at_ms.value {
            s.at_ms = at;
        }
    }
    for k in 0..4 {
        let mut line = StatsSeries {
            title: TITLES[k],
            label: LABELS[k],
            unit: if k < 2 { StatsUnit::Percent } else { StatsUnit::Bytes },
            slot: (k % 2) as i32,
            gap_ms: stats_history_gap_ms(&s.host),
            ..Default::default()
        };
        for j in samples.items() {
            let at = stats_timestamp(j.get("at"));
            if !at.present || at.value < s.at_ms.value - 3600000.0 {
                continue;
            }
            let n = match k {
                0 => stats_number(j.get("hostCpuPercent"), false),
                1 => {
                    let mut n = stats_number(j.get("cpuPercent"), false);
                    if !s.host.cpus.present || s.host.cpus.value <= 0.0 {
                        n.present = false;
                    } else {
                        n.value /= s.host.cpus.value;
                    }
                    n
                }
                2 => stats_used(s.host.memory, metric(j, "freeMemoryBytes")),
                _ => metric(j, "memoryBytes"),
            };
            line.points.push(StatsPoint { at_ms: at.value, number: n });
        }
        line.points.sort_by(|a, b| a.at_ms.total_cmp(&b.at_ms));
        line.points.dedup_by(|b, a| a.at_ms == b.at_ms);
        for p in &line.points {
            if !p.number.present {
                continue;
            }
            line.valid_count += 1;
            line.latest = p.number;
            if p.number.value > line.maximum {
                line.maximum = p.number.value;
            }
        }
        if let (Some(first), Some(last)) = (line.points.first(), line.points.last()) {
            line.first_ms = first.at_ms;
            line.last_ms = last.at_ms;
        }
        s.lines[k] = line;
    }
}

pub fn server_stats_parse(j: &Json) -> Option<ServerStats> {
    let host = j.get("host");
    let p = j.get("process");
    let sessions = j.get("sessions");
    if !host.is_object() || !p.is_object() || !sessions.is_object() {
        return None;
    }
    if !j.get("disks").is_array() || !j.get("history").is_array() {
        return None;
    }
    let mut s = ServerStats {
        host: stats_host(host),
        cpu: stats_number(host.get("cpuPercent"), false),
        free_memory: metric(host, "freeMemoryBytes"),
        uptime: stats_number(host.get("uptimeSeconds"), false),
        load: std::array::from_fn(|i| stats_number(host.get("loadAverage").at(i), false)),
        process: stats_figures(p),
        heap_used: metric(p, "heapUsedBytes"),
        heap_total: metric(p, "heapTotalBytes"),
        process_uptime: stats_number(p.get("uptimeSeconds"), false),
        node: p.get("nodeVersion").dup_nonempty(),
        sessions: stats_figures(sessions),
        open_sessions: metric(sessions, "open"),
        disk_bytes: metric(sessions, "diskBytes"),
        ..Default::default()
    };
    for d in j.get("disks").items() {
        let Some(label) = d.get("label").str_nonempty().filter(|_| d.is_object()) else { continue };
        let mut disk = StatsDisk {
            label: label.to_string(),
            total: metric(d, "totalBytes"),
            free_bytes: metric(d, "freeBytes"),
            used: metric(d, "usedBytes"),
        };
        // Explicit invalid usedBytes is unavailable, never replaced with a plausible number.
        if !d.has_key("usedBytes") {
            disk.used = stats_used(disk.total, disk.free_bytes);
        }
        s.disks.push(disk);
    }
    history(&mut s, j.get("history"));
    Some(s)
}

fn busiest(x: &StatsSession, y: &StatsSession) -> Ordering {
    let key = |n: StatNumber| if n.present { n.value } else { -1.0 };
    let (xc, yc) = (key(x.figures.cpu), key(y.figures.cpu));
    if xc != yc {
        return if xc > yc { Ordering::Less } else { Ordering::Greater };
    }
    let (xm, ym) = (key(x.figures.memory), key(y.figures.memory));
    if xm != ym {
        return if xm > ym { Ordering::Less } else { Ordering::Greater };
    }
    x.id.as_bytes().cmp(y.id.as_bytes())
}

/// Every open session's figures, busiest first, each with its conversation from `known` (or one named by its id).
pub fn open_stats_parse(j: &Json, known: &[Session]) -> Option<OpenStats> {
    let host = j.get("host");
    let items = j.get("sessions");
    if !host.is_object() || !items.is_array() {
        return None;
    }
    let mut s = OpenStats { host: stats_host(host), ..Default::default() };
    for raw in items.items() {
        let Some(id) = raw.get("sessionId").str_nonempty() else { continue };
        if s.items.iter().any(|r| r.id == id) {
            continue;
        }
        let record = known.iter().find(|k| k.id() == id).cloned().unwrap_or_else(|| {
            let mut raw = Json::object();
            raw.set("id", id);
            raw.set("title", id);
            Session { raw }
        });
        let row = StatsSession {
            id: id.to_string(),
            record,
            figures: stats_figures(raw),
            at_ms: stats_timestamp(raw.get("at")),
            disk_bytes: metric(raw.get("disk"), "bytes"),
            disk_at_ms: stats_timestamp(raw.get("disk").get("measuredAt")),
        };
        if row.at_ms.value > s.at_ms.value {
            s.at_ms = row.at_ms;
        }
        s.items.push(row);
    }
    s.items.sort_by(busiest);
    Some(s)
}

/// A copy for the shared chart renderer.
pub fn stats_series_copy(s: &StatsSeries) -> StatsSeries {
    s.clone()
}
