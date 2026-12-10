use super::ProjectMemories;
use super::internal::*;
use crate::doc::{ButtonSpec, ButtonStyle, Doc};
use crate::theme::{DT_WORDBREAK, FontId, px, theme};

impl ProjectMemories {
    fn button(&self, text: &str, action: i32, arg: isize, enabled: bool) -> ButtonSpec {
        ButtonSpec { text: text.into(), style: ButtonStyle::Bordered, action: self.base + action, arg, enabled, ..Default::default() }
    }

    pub(super) fn layout_tab(&self, doc: &mut Doc, w: i32) {
        let t = theme();
        let idle = self.list_req.is_none() && self.write_req.is_none();
        let merge = admin_route("merge_memories") && self.health.is_some() && admin_route("memories_health");
        let mut buttons = vec![self.button("Search", SEARCH, 0, true)];
        if !self.query.is_empty() {
            buttons.push(self.button("Clear search", CLEAR_SEARCH, 0, true));
        }
        if admin_route("create_memory") {
            buttons.push(self.button("New memory", NEW, 0, idle));
        }
        if merge {
            buttons.push(self.button("Merge selected", MERGE, 0, idle && self.selected.len() == 2));
        }
        doc.button_row(0, w, &buttons);
        doc.space(px(8));
        if !self.query.is_empty() {
            doc.labeled(0, w, "Search", &self.query, t.text);
        }
        if merge && !self.selected.is_empty() {
            doc.text(0, w, "The first selected memory keeps the merged text.", FontId::Caption, t.muted, DT_WORDBREAK);
        }
        if let Some(error) = &self.write_error {
            doc.notice(0, w, error);
        }
        if self.write_req.is_some() {
            doc.loading(0, w, Some("Saving memory changes…"));
        }
        if let Some(error) = &self.list_error {
            doc.notice(0, w, error);
        } else if let Some(rows) = &self.rows {
            let query = self.query.to_lowercase();
            let mut found = false;
            for (i, row) in rows.iter().enumerate() {
                let memory = &row.content;
                if !memory.name.to_lowercase().contains(&query) && !memory.description.to_lowercase().contains(&query) {
                    continue;
                }
                found = true;
                doc.rule(0, w);
                doc.space(px(6));
                let health = self.health_row(row);
                let open = self.opened == Some(row.id);
                let arg = i as isize;
                let mut row_buttons = vec![ButtonSpec { style: ButtonStyle::Plain, ..self.button(&memory.name, OPEN, arg, idle) }];
                if merge && health.is_some_and(|health| !health.archived) {
                    let selected = self.selected.contains(&row.id);
                    let label = if selected { "Deselect" } else { "Select for merge" };
                    row_buttons.push(self.button(label, SELECT, arg, idle && (selected || self.selected.len() < 2)));
                }
                doc.button_row(0, w, &row_buttons);
                doc.text(0, w, &memory.kind, FontId::Caption, t.muted, DT_WORDBREAK);
                if let Some(health) = health {
                    let status = if health.archived { "Archived" } else if health.needs_verification { "Needs verification" } else { "Verified" };
                    doc.text(0, w, status, FontId::Caption, t.muted, DT_WORDBREAK);
                }
                if !memory.description.is_empty() {
                    doc.text(0, w, &memory.description, FontId::Subheadline, t.text, DT_WORDBREAK);
                }
                if open {
                    if let Some(verified) = health.and_then(|health| health.verified_at.as_deref()) {
                        doc.labeled(0, w, "Last verified", verified, t.muted);
                    }
                    doc.space(px(6));
                    doc.text(0, w, &memory.body, FontId::Body, t.text, DT_WORDBREAK);
                    let mut actions = Vec::new();
                    if admin_route("update_memory") {
                        actions.push(self.button("Edit", EDIT, arg, idle));
                    }
                    if let Some(health) = health.filter(|_| admin_route("memory_policy")) {
                        if health.archived {
                            actions.push(self.button("Restore", RESTORE, arg, idle));
                        } else {
                            actions.push(self.button("Verify", VERIFY, arg, idle));
                            actions.push(self.button("Archive", ARCHIVE, arg, idle));
                        }
                    }
                    if admin_route("delete_memory") {
                        actions.push(ButtonSpec { style: ButtonStyle::Destructive, ..self.button("Delete", DELETE, arg, idle) });
                    }
                    doc.space(px(6));
                    doc.button_row(0, w, &actions);
                }
                doc.space(px(8));
            }
            if !found {
                let text = if query.is_empty() { "No memories for this project." } else { "No memories match this search." };
                doc.text(0, w, text, FontId::Body, t.muted, DT_WORDBREAK);
            }
        } else if self.list_req.is_some() {
            doc.loading(0, w, Some("Loading memories…"));
        }
        if admin_route("memories_health") {
            self.layout_health(doc, w);
        }
    }

    fn layout_health(&self, doc: &mut Doc, w: i32) {
        let t = theme();
        doc.space(px(12));
        doc.section(0, w, "Memory health");
        if let Some(error) = &self.health_error {
            doc.notice(0, w, error);
        } else if let Some(health) = &self.health {
            let rows = || health.memories.iter().filter(|row| row.memory.repo == self.repo);
            let archived = rows().filter(|row| row.archived).count();
            let needs_verification: Vec<&str> = rows()
                .filter(|row| !row.archived && row.needs_verification)
                .map(|row| row.memory.content.name.as_str())
                .collect();
            doc.text(0, w, &format!("{} need verification · {archived} archived", needs_verification.len()), FontId::Caption, t.muted, DT_WORDBREAK);
            if !needs_verification.is_empty() {
                doc.text(0, w, &needs_verification.join(", "), FontId::Subheadline, t.text, DT_WORDBREAK);
            }
            doc.space(px(6));
            let name = |id| rows().find(|row| row.memory.id == id).map(|row| row.memory.content.name.as_str());
            let mut has_duplicates = false;
            for pair in &health.duplicates {
                if let (Some(first), Some(second)) = (name(pair.ids[0]), name(pair.ids[1])) {
                    if !has_duplicates {
                        doc.section(0, w, "Possible duplicates");
                        has_duplicates = true;
                    }
                    let text = format!("{first} and {second} ({:.0}% similar)", pair.similarity * 100.0);
                    doc.text(0, w, &text, FontId::Subheadline, t.text, DT_WORDBREAK);
                }
            }
            if !has_duplicates {
                doc.text(0, w, "No possible duplicates.", FontId::Caption, t.muted, DT_WORDBREAK);
            }
        } else if self.health_req.is_some() {
            doc.loading(0, w, Some("Loading memory health…"));
        }
    }
}
