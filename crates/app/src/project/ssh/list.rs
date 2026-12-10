//! The global SSH servers page's list and tab labels (port of app/ssh_servers_list.c): every server foldered by
//! project, and session tabs that name their project when two share a server name.

use super::{ProjectSsh, offered};
use super::internal::*;
use crate::doc::{ButtonStyle, Doc};
use crate::store;
use crate::terminal::{self as term, TermId};
use crate::theme::{DT_WORDBREAK, FontId, px, theme};
use briareus_core::json::Json;
use briareus_core::server_stats_view::stats_age;
use briareus_core::ssh_servers::{ssh_resource_reading, ssh_server_folder_open, ssh_server_folders, ssh_server_name};
use briareus_core::stats::{StatsUnit, stats_axis, stats_percent};

impl ProjectSsh {
    pub(crate) fn show_registry_rows(&self) -> bool {
        offered() && (self.rows.count() > 0 || self.resources.is_none() || !store::supports("ssh_servers"))
    }

    pub(crate) fn global_rows(&self) -> &Json {
        if self.show_registry_rows() {
            &self.rows
        } else if store::supports("ssh_servers") {
            self.resources.as_ref().unwrap_or(&Json::Null)
        } else {
            &Json::Null
        }
    }

    pub(crate) fn resource_row(&self, id: f64) -> Option<&Json> {
        if !store::supports("ssh_servers") || id <= 0.0 {
            return None;
        }
        self.resources.as_ref()?.items().iter().find(|r| r.get("id").num() == Some(id))
    }

    fn layout_resources(&self, doc: &mut Doc, x: i32, w: i32, row: &Json) {
        let t = theme();
        let reading = ssh_resource_reading(row);
        if !reading.enabled {
            doc.text(x, w, "Monitoring off", FontId::Caption, t.muted, DT_WORDBREAK);
        }
        if let Some(sample) = reading.latest {
            let stale = reading.stale || self.resource_error.is_some();
            let age = stats_age(sample.at_ms, crate::common::now_seconds() as f64);
            let freshness = if stale { format!("Stale · {age}") } else { format!("Fresh · {age}") };
            doc.text(x, w, &freshness, FontId::Caption, if stale { t.warning } else { t.muted }, DT_WORDBREAK);
            let load = sample.load.map(|n| stats_axis(StatsUnit::Number, n));
            let text = format!("CPU {} · Memory {}", stats_percent(sample.cpu), stats_percent(sample.memory));
            doc.text(x, w, &text, FontId::Footnote, t.secondary, DT_WORDBREAK);
            let text = format!("Load {} / {} / {} (1 / 5 / 15 min)", load[0], load[1], load[2]);
            doc.text(x, w, &text, FontId::Footnote, t.secondary, DT_WORDBREAK);
            for (mount, value) in sample.disks {
                let text = format!("Disk {mount} · {} used", stats_percent(value));
                doc.text(x, w, &text, FontId::Footnote, t.secondary, DT_WORDBREAK);
            }
        } else if reading.enabled {
            doc.text(x, w, "Waiting for a resource sample", FontId::Caption, t.muted, DT_WORDBREAK);
        }
    }

    /// A session's tab label: its server's name, and on the global page its project too when another project's
    /// session has the same name (C `project_ssh_tab_label`).
    pub fn tab_label(&self, t: TermId) -> String {
        let label = term::label(t);
        if !self.global {
            return label;
        }
        let group = term::group(t);
        let clash = (0..term::count()).filter_map(term::at).any(|other| term::label(other) == label && term::group(other) != group);
        if !clash {
            return label;
        }
        // Include the repository too: two projects may also share a display name.
        let projects = crate::screens::projects::projects_list();
        if let Some(p) = projects.iter().find(|p| p.repo == group) {
            return format!("{label} \u{00B7} {} ({group})", p.title());
        }
        format!("{label} \u{00B7} {}", if group.is_empty() { "No project" } else { &group })
    }

    /// Every server, in a fold per project (C `project_ssh_global_list`).
    pub(crate) fn global_list(&mut self, doc: &mut Doc, w: i32) {
        let t = theme();
        let projects = crate::screens::projects::projects_list();
        let rows = self.global_rows();
        let mut history_ids = Vec::new();
        let history_supported = store::supports("ssh_resources");
        let registry = self.show_registry_rows();
        let folders = ssh_server_folders(rows, &projects, Some(""));
        for (f, folder) in folders.items().iter().enumerate() {
            let indices = folder.get("indices");
            let repo = folder.get("repo").str_or("");
            let title = folder.get("title").str_or("");
            let open = ssh_server_folder_open(&self.folded, repo, Some(""));
            let label = format!("{} {title} ({})", if open { "\u{25BE}" } else { "\u{25B8}" }, indices.count());
            if f > 0 {
                doc.space(px(10));
            }
            let item = doc.box_begin(0, w, px(8), t.raise, t.line, px(7));
            doc.text(px(8), w - px(16), &label, FontId::SubheadlineSemibold, t.secondary, DT_WORDBREAK);
            doc.box_end(item, px(8));
            doc.box_action(item, self.base + A_FOLDER, f as isize);
            if let Some(it) = doc.item_mut(item) {
                it.tip = Some(format!("{title}, {}", if open { "Expanded" } else { "Collapsed" }));
            }
            doc.space(px(4));
            if open {
                for i in indices.items() {
                    let i = i.int_or(0).max(0) as usize;
                    let row = rows.at(i);
                    if registry {
                        self.layout_server(doc, px(10), w - px(10), i);
                    } else {
                        doc.text(px(10), w - px(10), &ssh_server_name(row), FontId::Subheadline, t.ink, DT_WORDBREAK);
                    }
                    if let Some(id) = row.get("id").num()
                        && let Some(reading) = self.resource_row(id)
                    {
                        self.layout_resources(doc, px(16), w - px(16), reading);
                        if history_supported {
                            doc.button(px(16), 0, "24-hour history", ButtonStyle::Plain, self.base + A_HISTORY, history_ids.len() as isize, true);
                            history_ids.push(id);
                        }
                        doc.space(px(8));
                    }
                }
            }
        }
        if folders.count() == 0 && self.error.is_none() && self.resource_error.is_none() {
            let text = if offered() { "No SSH servers yet. Register one in Settings." } else { "No SSH servers are shared with this connection." };
            doc.text(0, w, text, FontId::Footnote, t.muted, DT_WORDBREAK);
        }
        self.history_ids = history_ids;
    }
}
