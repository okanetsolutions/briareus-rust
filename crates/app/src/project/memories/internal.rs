use super::ProjectMemories;
use crate::screens::Cx;
use crate::store::{self, Request};
use briareus_core::json::Json;
use briareus_core::memories::{Memory, MemoryHealth, MemoryHealthRow, memory_list};

pub(super) const SEARCH: i32 = 0;
pub(super) const CLEAR_SEARCH: i32 = 1;
pub(super) const OPEN: i32 = 2;
pub(super) const NEW: i32 = 3;
pub(super) const EDIT: i32 = 4;
pub(super) const DELETE: i32 = 5;
pub(super) const VERIFY: i32 = 6;
pub(super) const ARCHIVE: i32 = 7;
pub(super) const RESTORE: i32 = 8;
pub(super) const SELECT: i32 = 9;
pub(super) const MERGE: i32 = 10;
pub(super) const ACTIONS: i32 = 11;

pub(super) fn admin_route(operation: &str) -> bool {
    store::with_store(|s| s.device.permission == "admin") && store::supports(operation)
}

impl ProjectMemories {
    pub(super) fn load(&mut self, cx: &Cx) {
        if !super::offered() || self.list_req.is_some() || self.write_req.is_some() {
            return;
        }
        self.rows = None;
        self.list_error = None;
        self.health = None;
        self.health_error = None;
        self.health_req = None;
        self.selected.clear();

        let mut args = Json::object();
        args.set("repo", &self.repo);
        let done = self.host.deliver(cx, |tab, cx, req: Request| {
            tab.list_req = None;
            tab.rows = req.result.as_ref().and_then(memory_list);
            if let Some(rows) = &mut tab.rows {
                rows.retain(|row| row.repo == tab.repo);
            } else {
                tab.list_error = Some(req.error_or_unexpected());
            }
            cx.relayout();
        });
        self.list_req = Some(store::call("memories", args.clone(), 0, done));

        if admin_route("memories_health") {
            let done = self.host.deliver(cx, |tab, cx, req: Request| {
                tab.health_req = None;
                tab.health = req.result.as_ref().and_then(MemoryHealth::parse);
                if tab.health.is_none() {
                    tab.health_error = Some(req.error_or_unexpected());
                }
                cx.relayout();
            });
            self.health_req = Some(store::call("memories_health", args, 0, done));
        }
        cx.relayout();
    }

    pub(super) fn health_row(&self, row: &Memory) -> Option<&MemoryHealthRow> {
        if !admin_route("memories_health") {
            return None;
        }
        // The list and health reads can straddle an edit. Only use revisions from the same version of a row.
        self.health.as_ref()?.memories.iter().find(|health| health.memory == *row)
    }

    pub(super) fn write(&mut self, cx: &Cx, operation: &str, args: Json) {
        if !cx.screen().is_live() || !super::offered() || !admin_route(operation) {
            return;
        }
        self.write_error = None;
        let done = self.host.deliver(cx, |tab, cx, req: Request| {
            tab.write_req = None;
            if !req.ok {
                store::request_write_error_into(&mut tab.write_error, &req);
            }
            // Read back both the content and its policy, including when a merge only partly completed.
            tab.load(cx);
        });
        self.write_req = Some(store::call(operation, args, 0, done));
        cx.relayout();
    }
}
