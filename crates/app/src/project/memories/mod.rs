//! The project board's Memories tab.

mod internal;
mod view;

use crate::project::{ProjectTab, TabHost};
use crate::screens::Cx;
use crate::{app, dialogs, doc::Doc, store};
use briareus_core::json::Json;
use briareus_core::memories::{Memory, MemoryHealth};
use internal::*;
use windows::Win32::Foundation::POINT;

pub fn offered() -> bool {
    store::supports("memories")
}

pub struct ProjectMemories {
    repo: String,
    host: TabHost<Self>,
    base: i32,
    rows: Option<Vec<Memory>>,
    health: Option<MemoryHealth>,
    query: String,
    opened: Option<i64>,
    selected: Vec<i64>,
    list_req: store::Slot,
    health_req: store::Slot,
    write_req: store::Slot,
    list_error: Option<String>,
    health_error: Option<String>,
    write_error: Option<String>,
}

impl ProjectMemories {
    pub fn new(repo: &str, host: TabHost<Self>, base: i32) -> Self {
        Self {
            repo: repo.into(), host, base, rows: None, health: None, query: String::new(),
            opened: None, selected: Vec::new(), list_req: None, health_req: None, write_req: None,
            list_error: None, health_error: None, write_error: None,
        }
    }

    fn edit(&mut self, cx: &Cx, index: Option<usize>) {
        let row = index.and_then(|i| self.rows.as_ref()?.get(i));
        let operation = if row.is_some() { "update_memory" } else { "create_memory" };
        if !admin_route(operation) {
            return;
        }
        let id = row.map(|row| row.id);
        let Some(content) = dialogs::dialog_edit_memory(app::dialog_owner(), row.map(|row| &row.content)) else { return };
        let mut args = Json::object();
        if let Some(id) = id {
            args.set("id", id.to_string());
        } else {
            args.set("repo", &self.repo);
        }
        args.set("name", content.name);
        args.set("type", content.kind);
        args.set("description", content.description);
        args.set("body", content.body);
        self.write(cx, operation, args);
    }

    fn merge(&mut self, cx: &Cx) {
        if !admin_route("merge_memories") {
            return;
        }
        let [target_id, source_id] = self.selected.as_slice() else { return };
        let Some(rows) = &self.rows else { return };
        let Some(target) = rows.iter().find(|row| row.id == *target_id) else { return };
        let Some(source) = rows.iter().find(|row| row.id == *source_id) else { return };
        let Some(target_health) = self.health_row(target).filter(|health| !health.archived) else { return };
        let Some(source_health) = self.health_row(source).filter(|health| !health.archived) else { return };
        let Some(body) = dialogs::dialog_merge_memories(app::dialog_owner(), &target.content, &source.content) else { return };
        let mut args = Json::object();
        args.set_num("targetId", target.id as f64);
        args.set_num("sourceId", source.id as f64);
        args.set("body", body);
        args.set("revisions", Json::Array(vec![(&target_health.revision).into(), (&source_health.revision).into()]));
        self.write(cx, "merge_memories", args);
    }
}

impl ProjectTab for ProjectMemories {
    fn open(&mut self, cx: &Cx) {
        if self.rows.is_none() && self.list_error.is_none() {
            self.load(cx);
        }
    }

    fn refresh(&mut self, cx: &Cx) {
        if self.write_req.is_none() {
            self.write_error = None;
            self.load(cx);
        }
    }

    fn destroy(&mut self, _cx: &Cx) {
        self.list_req = None;
        self.health_req = None;
        self.write_req = None;
    }

    fn layout(&mut self, _cx: &Cx, doc: &mut Doc, w: i32) {
        self.layout_tab(doc, w);
    }

    fn action(&mut self, cx: &Cx, action: i32, arg: isize, _pt: POINT) -> bool {
        let action = action - self.base;
        if !(0..ACTIONS).contains(&action) {
            return false;
        }
        if !offered() {
            return true;
        }
        match action {
            SEARCH => {
                if let Some(query) = dialogs::dialog_text(app::dialog_owner(), "Search memories", "Name or description", "Search", Some(&self.query)) {
                    self.query = query.trim().to_string();
                    cx.relayout();
                }
                return true;
            }
            CLEAR_SEARCH => {
                self.query.clear();
                cx.relayout();
                return true;
            }
            _ => {}
        }
        if self.list_req.is_some() || self.write_req.is_some() {
            return true;
        }
        if action == NEW {
            self.edit(cx, None);
            return true;
        }
        if action == MERGE {
            self.merge(cx);
            return true;
        }
        let Some(row) = self.rows.as_ref().and_then(|rows| usize::try_from(arg).ok().and_then(|i| rows.get(i))) else {
            return true;
        };
        let id = row.id;
        match action {
            OPEN => {
                self.opened = (self.opened != Some(id)).then_some(id);
                cx.relayout();
            }
            EDIT => {
                self.edit(cx, Some(arg as usize));
            }
            DELETE if admin_route("delete_memory") => {
                if app::confirm("Delete memory?", &format!("Permanently delete {}?", row.content.name), Some("Delete"), true) {
                    let mut args = Json::object();
                    args.set("id", id.to_string());
                    self.write(cx, "delete_memory", args);
                }
            }
            VERIFY | ARCHIVE | RESTORE if admin_route("memory_policy") => {
                if let Some(health) = self.health_row(row).filter(|health| health.archived == (action == RESTORE)) {
                    let policy = match action {
                        VERIFY => "verify",
                        ARCHIVE => "archive",
                        _ => "restore",
                    };
                    if action != ARCHIVE || app::confirm(
                        "Archive memory?", &format!("Archive {}?", row.content.name), Some("Archive"), true,
                    ) {
                        let mut args = Json::object();
                        args.set("id", id.to_string());
                        args.set("action", policy);
                        args.set("revision", &health.revision);
                        self.write(cx, "memory_policy", args);
                    }
                }
            }
            SELECT if admin_route("merge_memories") && self.health_row(row).is_some_and(|health| !health.archived) => {
                if let Some(i) = self.selected.iter().position(|&selected| selected == id) {
                    self.selected.remove(i);
                } else if self.selected.len() < 2 {
                    self.selected.push(id);
                }
                cx.relayout();
            }
            _ => {}
        }
        true
    }
}
