//! Port of app/screen_status_approvals.c: Status's pull requests waiting on a person's approval, approved in place
//! (the Mac's StatusReviewApproval). Each reads its own review outcome, drawn with its security pass, and the approvals
//! card under it approves or withdraws with what set the risk shown. Once a write lands attention is read again, so a
//! pull request with all its approvals leaves.

use super::internal::*;
use super::review_cards::{APPROVAL_ACTIONS, ApprovalForm, ApprovalSent, FormAction, review_outcome_card};
use crate::doc::Doc;
use crate::screens::{Cx, Screen};
use crate::store::{self, Request};
use crate::theme::px;
use briareus_core::json::Json;
use briareus_core::pull_attention::{PullAttention, PullAttentionKind};
use briareus_core::review_outcome::{ReviewApprovals, ReviewOutcomeSource, review_outcome_keep};
use windows::Win32::Foundation::{HWND, RECT};

fn same_pull(a: &StatusApproval, pull: &PullAttention) -> bool {
    a.number == pull.number && a.repo == pull.repo
}

/// The note box's keys, routed to the approval whose box it is.
fn box_keys(screen: &mut dyn Screen, cx: &Cx, hwnd: HWND, which: i32) {
    let Some(s) = screen.as_any_mut().downcast_mut::<StatusScreen>() else { return };
    let Some(index) = s.approvals.iter().position(|a| a.form.note_box == Some(hwnd)) else { return };
    let action = s.approvals[index].form.action_base + which;
    s.approval_form_action(cx, index, action, 0);
}

impl StatusApproval {
    /// The approvals the card shows now (the C host's `approvals`): none once attention no longer lists it.
    fn shown(&self) -> Option<&ReviewApprovals> {
        if self.listed { self.outcome.as_ref().map(|o| &o.approvals) } else { None }
    }
}

impl StatusScreen {
    fn approval_index(&self, id: u64) -> Option<usize> {
        self.approvals.iter().position(|a| a.id == id)
    }

    fn approval_read_done(&mut self, cx: &Cx, id: u64, req: Request) {
        let Some(i) = self.approval_index(id) else { return };
        self.approvals[i].req = None;
        if !self.current() {
            return;
        }
        let a = &mut self.approvals[i];
        a.read = true;
        // A failed read stays owed and is tried again with the next attention read.
        if req.ok {
            let result = req.result.clone().unwrap_or_default();
            review_outcome_keep(&mut a.outcome_state, &mut a.outcome, &result, ReviewOutcomeSource::FromRead);
            a.error = None;
            a.stale = false;
        } else {
            store::request_error_into(&mut a.error, &req);
        }
        cx.relayout();
    }

    /// Its review outcome, unless a read or its write is under way, so a write's answer is not overwritten by an older
    /// read (C `read_review`).
    fn read_review(&mut self, cx: &Cx, index: usize) {
        let shown = self.shown;
        let a = &mut self.approvals[index];
        if store::is_pending(&a.req) || a.form.writing() || !shown {
            return;
        }
        if !store::supports("code_reviews") {
            a.read = true;
            a.error = Some("This server or token cannot read the pull request's code review.".to_string());
            return;
        }
        let mut args = Json::object();
        args.set("repo", a.repo.as_str());
        args.set_num("pr", a.number as f64);
        let id = a.id;
        let done = cx.deliver(move |s: &mut StatusScreen, cx: &Cx, req: Request| s.approval_read_done(cx, id, req));
        a.req = Some(store::call("code_reviews", args, 0, done));
    }

    fn approval_done(&mut self, cx: &Cx, id: u64, req: Request) {
        let Some(i) = self.approval_index(id) else { return };
        self.approvals[i].form.req = None;
        if !self.current() {
            return;
        }
        let sent = self.approvals[i].form.finish(cx, &req);
        let a = &self.approvals[i];
        if !a.listed {
            // The item has left attention: report its result without reopening an off-list form, even after another
            // poll.
            let result = if req.ok { "Approval change saved.".to_string() } else { a.form.error.clone().unwrap_or_default() };
            let line = format!("{} #{}: {}", a.repo, a.number, result);
            self.approval_notice = Some(match self.approval_notice.take() {
                Some(notice) => format!("{notice}\n{line}"),
                None => line,
            });
        }
        match sent {
            ApprovalSent::Landed => {
                let a = &mut self.approvals[i];
                let result = req.result.clone().unwrap_or_default();
                review_outcome_keep(&mut a.outcome_state, &mut a.outcome, &result, ReviewOutcomeSource::FromApproval);
                // An attention read under way may predate the write: attention is read again after it.
                self.attention_read = None;
                if self.shown {
                    self.attention_load(cx, true);
                } else {
                    // Owed on show, even inside the normal polling interval.
                    self.attention_at = 0.0;
                }
            }
            ApprovalSent::Stale => {
                self.approvals[i].stale = true;
                if self.approvals[i].listed {
                    self.read_review(cx, i);
                }
            }
            ApprovalSent::Failed => {}
        }
        cx.relayout();
    }

    /// Runs one of approval `index`'s card actions against what it shows now; false for any other action.
    pub fn approval_form_action(&mut self, cx: &Cx, index: usize, action: i32, arg: isize) -> bool {
        let a = &mut self.approvals[index];
        let shown = if a.listed { a.outcome.as_ref().map(|o| o.approvals.clone()) } else { None };
        match a.form.action(cx, action, arg, shown.as_ref()) {
            FormAction::NotMine => false,
            FormAction::Handled => true,
            FormAction::Send { operation, args } => {
                // A read under way may predate the write and gives way (the host's `sending`).
                a.req = None;
                let id = a.id;
                let done = cx.deliver(move |s: &mut StatusScreen, cx: &Cx, req: Request| s.approval_done(cx, id, req));
                a.form.req = Some(store::call(operation, args, 0, done));
                cx.relayout();
                true
            }
        }
    }

    /// One kept for `pull`, moved out of the old list, or a new one (C `take`).
    fn take_approval(&mut self, old: &mut [Option<StatusApproval>], pull: &PullAttention) -> StatusApproval {
        for slot in old.iter_mut() {
            if !slot.as_ref().is_some_and(|a| same_pull(a, pull)) {
                continue;
            }
            let Some(mut a) = slot.take() else { continue };
            // A changed summary says the requirement moved: its review is read again.
            if a.summary != pull.summary {
                a.stale = true;
                a.summary = pull.summary.clone();
            }
            return a;
        }
        self.next_approval_id += 1;
        StatusApproval {
            id: self.next_approval_id,
            repo: pull.repo.clone(),
            summary: pull.summary.clone(),
            number: pull.number,
            outcome_state: None,
            outcome: None,
            error: None,
            read: false,
            stale: true,
            listed: false,
            req: None,
            form: ApprovalForm::new(&pull.repo, pull.number, STATUS_APPROVALS_BASE, true, box_keys),
        }
    }

    /// C `status_approvals_merge`: the approvals kept in step with the attention list.
    pub fn approvals_merge(&mut self, cx: &Cx) {
        let mut old: Vec<Option<StatusApproval>> = std::mem::take(&mut self.approvals).into_iter().map(Some).collect();
        let pulls: Vec<PullAttention> =
            self.pulls.iter().filter(|p| p.kind == PullAttentionKind::Approval).cloned().collect();
        let mut next: Vec<StatusApproval> = pulls.iter().map(|p| self.take_approval(&mut old, p)).collect();
        for a in &mut next {
            a.listed = true;
        }
        // Keep the write's owner until completion, hide its controls immediately, and report its result in
        // approval_notice.
        for mut a in old.into_iter().flatten() {
            if a.form.writing() {
                a.listed = false;
                a.form.layout_begin();
                a.form.place(cx, None, 0, false);
                next.push(a);
            }
            // Any other is dropped, cancelling its read and destroying its note box.
        }
        self.approvals = next;
        for i in 0..self.approvals.len() {
            self.approvals[i].form.action_base = STATUS_APPROVALS_BASE + i as i32 * APPROVAL_ACTIONS;
            if self.approvals[i].listed && self.approvals[i].stale {
                self.read_review(cx, i);
            }
        }
    }

    /// C `status_approval_for`.
    pub(crate) fn approval_for(&self, pull: &PullAttention) -> Option<usize> {
        self.approvals.iter().position(|a| same_pull(a, pull))
    }

    /// C `status_approval_layout`: the review outcome and the approvals card, under the item.
    pub(crate) fn approval_layout(&mut self, doc: &mut Doc, x: i32, w: i32, index: usize) {
        let a = &mut self.approvals[index];
        a.form.layout_begin();
        doc.space(px(8));
        if let Some(error) = &a.error {
            doc.notice(x, w, error);
        }
        if !a.read && a.error.is_none() {
            doc.loading(x, w, Some("Loading the review\u{2026}"));
        }
        let Some(outcome) = &a.outcome else { return };
        review_outcome_card(doc, x, w, outcome, true);
        let shown = a.shown().cloned();
        a.form.layout(doc, x, w, shown.as_ref());
    }

    /// C `status_approvals_place`.
    pub fn approvals_place(&mut self, cx: &Cx, content: Option<&RECT>, scroll_y: i32) {
        let shown = content.is_some() && self.shown && self.current();
        for a in &mut self.approvals {
            let listed = a.listed;
            a.form.place(cx, content, scroll_y, shown && listed);
        }
    }

    /// C `status_approvals_action`.
    pub(crate) fn approvals_action(&mut self, cx: &Cx, action: i32, arg: isize) -> bool {
        for i in 0..self.approvals.len() {
            if self.approvals[i].listed && self.approval_form_action(cx, i, action, arg) {
                return true;
            }
        }
        false
    }

    /// Reads stop with the screen and are owed again when it shows; a write under way finishes, since its outcome is
    /// the person's to know (C `status_approvals_cancel`).
    pub(crate) fn approvals_cancel(&mut self, cx: &Cx) {
        for a in &mut self.approvals {
            if store::is_pending(&a.req) {
                a.req = None;
                a.stale = true;
            }
        }
        self.approvals_place(cx, None, 0);
    }
}
