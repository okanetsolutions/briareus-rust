//! The project's checkout update and main database backup.

use super::internal::note;
use super::project::FormScreen;
use super::server_admin::admin_supports;
use crate::app;
use crate::doc::{ButtonStyle, Doc};
use crate::screens::Cx;
use crate::store::{self, Request, Slot};
use crate::theme::{format_event_time, px};
use briareus_core::json::Json;
use briareus_core::server_admin::ProjectRun;

pub(crate) const ACT_UPDATE_CHECKOUT: i32 = 1108;
pub(crate) const ACT_BACK_UP_DATABASE: i32 = 1109;

pub(super) const UPDATE: usize = 0;
pub(super) const BACKUP: usize = 1;

struct Operation {
    read: &'static str,
    write: &'static str,
    label: &'static str,
    question: &'static str,
    message: &'static str,
    action: i32,
}

const OPS: [Operation; 2] = [
    Operation {
        read: "project_update_status",
        write: "run_project_update",
        label: "Update checkout now",
        question: "Update the local checkout?",
        message: "The server will pull the configured branch into this project's local checkout.",
        action: ACT_UPDATE_CHECKOUT,
    },
    Operation {
        read: "project_backup_status",
        write: "run_project_backup",
        label: "Back up database",
        question: "Back up the main database?",
        message: "The server will create a backup of this project's main database and upload it to R2.",
        action: ACT_BACK_UP_DATABASE,
    },
];

#[derive(Default)]
pub(super) struct ProjectOperation {
    request: Slot,
    read: bool,
    status: Option<ProjectRun>,
    error: Option<String>,
}

impl FormScreen {
    fn operation_offered(&self, index: usize) -> bool {
        self.id > 0 && !self.read_only && admin_supports("settings_projects") && admin_supports(OPS[index].read)
    }

    pub(super) fn load_project_operations(&mut self, cx: &Cx) {
        for (index, op) in OPS.iter().enumerate() {
            if self.operation_offered(index) && !store::is_pending(&self.operations[index].request) {
                self.call_project_operation(cx, index, op.read, false);
            }
        }
    }

    pub(super) fn run_project_operation(&mut self, cx: &Cx, index: usize) {
        let op = &OPS[index];
        if self.operation_offered(index) && admin_supports(op.write) && self.operation_enabled(index)
            && app::confirm(op.question, op.message, Some(op.label), true)
        {
            self.call_project_operation(cx, index, op.write, true);
        }
    }

    fn operation_enabled(&self, index: usize) -> bool {
        let operation = &self.operations[index];
        !store::is_pending(&operation.request)
            && !store::is_pending(&self.req_save)
            && !store::is_pending(&self.req_delete)
            && operation.status.as_ref().is_none_or(|status| !status.running())
    }

    fn call_project_operation(&mut self, cx: &Cx, index: usize, operation: &str, write: bool) {
        let mut args = Json::object();
        args.set_num("id", f64::from(self.id));
        self.operations[index].error = None;
        self.operations[index].request = Some(store::call(operation, args, 0, cx.deliver(move |s: &mut Self, cx, req: Request| {
            let run = &mut s.operations[index];
            run.request = None;
            if !req.ok && write {
                store::request_write_error_into(&mut run.error, &req);
            } else if !req.ok {
                store::request_error_into(&mut run.error, &req);
            } else if let Some(status) = req.result.as_ref().and_then(ProjectRun::parse) {
                run.read = true;
                run.status = status;
            } else {
                run.error = Some(req.error_or_unexpected());
            }
            cx.relayout();
        })));
        cx.relayout();
    }

    pub(super) fn project_operation_layout(&self, doc: &mut Doc, index: usize) {
        if !self.operation_offered(index) {
            return;
        }
        let op = &OPS[index];
        let run = &self.operations[index];
        if admin_supports(op.write) {
            doc.button(0, 0, op.label, ButtonStyle::Bordered, op.action, 0, self.operation_enabled(index));
            doc.space(px(6));
        }
        if let Some(error) = &run.error {
            doc.notice(0, doc.width, error);
        }
        if store::is_pending(&run.request) {
            note(doc, 0, doc.width, "Loading status…");
        } else if let Some(status) = &run.status {
            let time = status.when_ms.map(|ms| format!(" · {}", format_event_time(ms / 1000))).unwrap_or_default();
            note(doc, 0, doc.width, &format!("Last run · {}{time}", status.state));
            if status.running() {
                note(doc, 0, doc.width, "Press F5 to refresh the status.");
            }
            if let Some(detail) = &status.detail {
                note(doc, 0, doc.width, detail);
            }
        } else if run.read {
            note(doc, 0, doc.width, "No previous run.");
        }
        doc.space(px(14));
    }
}
