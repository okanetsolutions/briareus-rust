//! The Slack approval queue in Findings.

use crate::doc::{ButtonSpec, ButtonStyle, Doc};
use crate::screens::{Cx, findings::FindingsScreen};
use crate::store::{self, Request, Slot};
use crate::theme::{DT_WORDBREAK, FontId, px, theme};
use briareus_core::api::ApiClient;
use briareus_core::json::Json;
use briareus_core::slack::{Approval, decision_result};
use std::sync::Arc;

pub const APPROVE: i32 = 1910;
pub const DENY: i32 = 1911;
pub const REFRESH: i32 = 1912;

pub fn offered() -> bool {
    store::supports("slack_requests")
}

pub fn badge() -> usize {
    if !offered() {
        return 0;
    }
    store::with_store(|s| {
        s.slack_approval_count.as_ref()
            .filter(|(id, permission, _)| *id == s.device.id && *permission == s.device.permission)
            .map_or(0, |(_, _, count)| *count)
    })
}

fn can_decide() -> bool {
    store::can_manage() && store::supports("slack_decide")
}

#[derive(Default)]
pub struct SlackApprovals {
    rows: Vec<Approval>,
    displayed: Vec<String>,
    scope: Option<(Arc<ApiClient>, String, String)>,
    read: Slot,
    write: Slot,
    loaded: bool,
    error: Option<String>,
}

impl SlackApprovals {
    fn current(&self) -> bool {
        offered() && self.scope.as_ref().is_some_and(|(client, device, permission)| {
            store::connection_matches(client, (!device.is_empty()).then_some(device), (!permission.is_empty()).then_some(permission))
        })
    }

    pub fn counted(&self) -> Option<usize> {
        (self.current() && self.loaded).then_some(self.rows.len())
    }

    pub fn refresh(&mut self, cx: &Cx) {
        if !self.current() {
            *self = Self::default();
            self.scope = store::with_store(|s| s.client.clone().map(|c| (c, s.device.id.clone(), s.device.permission.clone())));
        }
        if !offered() || store::is_pending(&self.read) || store::is_pending(&self.write) {
            return;
        }
        self.error = None;
        self.load(cx);
    }

    fn load(&mut self, cx: &Cx) {
        self.displayed.clear();
        self.read = Some(store::call("slack_requests", Json::object(), 0, cx.deliver(|s: &mut FindingsScreen, cx, req: Request| {
            let queue = &mut s.slack;
            queue.read = None;
            if !queue.current() {
                return;
            }
            let rows = req.result.as_ref().and_then(Approval::list);
            queue.loaded = req.ok && rows.is_some();
            queue.rows = rows.unwrap_or_default();
            if !queue.loaded && queue.error.is_none() {
                queue.error = Some(req.error_or_unexpected());
            }
            store::with_store(|s| {
                s.slack_approval_count = queue.loaded.then(|| (s.device.id.clone(), s.device.permission.clone(), queue.rows.len()));
            });
            crate::screens::projects::recount_findings();
            cx.header_changed();
            cx.relayout();
        })));
        cx.relayout();
    }

    pub fn action(&mut self, cx: &Cx, action: i32, arg: isize) {
        if action == REFRESH {
            self.refresh(cx);
            return;
        }
        if !self.current() || !can_decide() || !self.loaded || store::is_pending(&self.read) || store::is_pending(&self.write) {
            return;
        }
        let Some(id) = self.displayed.get(arg as usize) else { return };
        let decision = if action == APPROVE { "approve" } else { "deny" };
        let mut args = Json::object();
        args.set("id", id.as_str());
        args.set("decision", decision);
        self.error = None;
        self.write = Some(store::call("slack_decide", args, 0, cx.deliver(|s: &mut FindingsScreen, cx, req: Request| {
            let queue = &mut s.slack;
            queue.write = None;
            if !queue.current() {
                return;
            }
            if !req.ok {
                store::request_write_error_into(&mut queue.error, &req);
            } else {
                queue.error = decision_result(req.result.as_ref().unwrap_or(&Json::Null)).err().map(str::to_string);
            }
            queue.load(cx);
        })));
        cx.relayout();
    }

    pub fn layout(&mut self, doc: &mut Doc) {
        self.displayed.clear();
        if !offered() {
            return;
        }
        let w = doc.width;
        let t = theme();
        let busy = store::is_pending(&self.read) || store::is_pending(&self.write);
        doc.section(0, w, "Slack message approvals");
        doc.button(0, 0, "Refresh Slack approvals", ButtonStyle::Plain, REFRESH, 0, !busy);
        if !self.current() {
            return;
        }
        if !self.loaded && store::is_pending(&self.read) && self.error.is_none() {
            doc.loading(0, w, Some("Loading Slack approvals…"));
        }
        if let Some(error) = &self.error {
            doc.notice(0, w, error);
        }
        if self.loaded && self.rows.is_empty() {
            doc.text(0, w, "No Slack messages are waiting for approval.", FontId::Caption, t.muted, DT_WORDBREAK);
        }
        for (index, row) in self.rows.iter().enumerate() {
            let card = doc.box_begin(0, w, px(10), t.raise, t.line, px(8));
            let (x, width) = (px(12), w - px(24));
            let destination = format!("{} → {} as {}", row.workspace, row.destination, row.sender);
            doc.text(x, width, &destination, FontId::BodySemibold, t.ink, DT_WORDBREAK);
            let context = format!("{} · {}{}", row.repo, row.session, if row.unattended { " · Unattended" } else { "" });
            doc.text(x, width, &context, FontId::Caption, t.muted, DT_WORDBREAK);
            if !row.thread.is_empty() {
                doc.text(x, width, &format!("Thread {}", row.thread), FontId::Caption, t.muted, DT_WORDBREAK);
            }
            doc.text(x, width, &row.text, FontId::Body, t.ink, DT_WORDBREAK);
            if can_decide() {
                self.displayed.push(row.id.clone());
                let buttons = [
                    ButtonSpec { text: "Approve Slack send".into(), style: ButtonStyle::Bordered, action: APPROVE, arg: index as isize, enabled: !busy, ..Default::default() },
                    ButtonSpec { text: "Deny Slack send".into(), style: ButtonStyle::Destructive, action: DENY, arg: index as isize, enabled: !busy, ..Default::default() },
                ];
                doc.button_row(x, width, &buttons);
            }
            doc.box_end(card, px(10));
            doc.space(px(10));
        }
    }
}
