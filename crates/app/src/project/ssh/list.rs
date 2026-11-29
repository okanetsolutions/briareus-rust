//! The global SSH servers page's list and tab labels (port of app/ssh_servers_list.c): every server foldered by
//! project, and session tabs that name their project when two share a server name.

use super::ProjectSsh;
use super::internal::*;
use crate::doc::Doc;
use crate::terminal::{self as term, TermId};
use crate::theme::{DT_WORDBREAK, FontId, px, theme};
use briareus_core::ssh_servers::{ssh_server_folder_open, ssh_server_folders};

impl ProjectSsh {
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
        let folders = ssh_server_folders(&self.rows, &projects, Some(""));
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
                    self.layout_server(doc, px(10), w - px(10), i.int_or(0).max(0) as usize);
                }
            }
        }
        if folders.count() == 0 && self.error.is_none() {
            doc.text(0, w, "No SSH servers yet. Register one in Settings.", FontId::Footnote, t.muted, DT_WORDBREAK);
        }
    }
}
