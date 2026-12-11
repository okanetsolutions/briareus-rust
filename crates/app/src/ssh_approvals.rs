//! Port of app/ssh_approvals.c and app/ssh_approvals.h: the SSH commands (and uploads) waiting for this device's
//! decision, as a part a screen embeds (Findings), over core's connection-owned queues (`briareus_core::ssh_approval`)
//! kept in the store.
//!
//! A view reads `ssh_requests` while shown, polling every 7 s, and binds each decision button to the exact request it
//! displayed (a token into `bindings`) and the queue generation it drew. Finalizers own their scope and input metadata
//! and never borrow the view, so a decision sent from a view that went away still lands in the queue.

use crate::common::{Poller, now_seconds};
use crate::doc::{ButtonSpec, ButtonStyle, Doc};
use crate::screens::{ScreenRef, WeakScreen};
use crate::store::{self, Request, RequestOptions, Slot, with_store};
use crate::theme::{DT_WORDBREAK, FontId, format_event_time, px, theme};
use briareus_core::api::{ApiClient, ApiError, ApiErrorKind};
use briareus_core::json::{Json, NULL};
use briareus_core::ssh_approval::{
    SshApprovalQueue, ssh_approval_action_label, ssh_approval_begin, ssh_approval_body, ssh_approval_detail,
    ssh_approval_eligible, ssh_approval_failure, ssh_approval_finish, ssh_approval_queue, ssh_approval_read,
    ssh_approval_retain, ssh_approval_waiting,
};
use std::cell::{Cell, RefCell};
use std::sync::Arc;

pub const SSH_APPROVE: i32 = 1900;
pub const SSH_DENY: i32 = 1901;
pub const SSH_REFRESH: i32 = 1902;
/// The poll's timer on the owner's pane.
pub const SSH_POLL: i32 = 1903;

const LOADING: &str = "Loading SSH approvals\u{2026}";

thread_local! {
    /// Every live view, to draw again when a queue changes (C's `views` list).
    static VIEWS: RefCell<Vec<(u64, WeakScreen)>> = const { RefCell::new(Vec::new()) };
    static NEXT_VIEW: Cell<u64> = const { Cell::new(1) };
}

fn now() -> f64 {
    now_seconds() as f64
}

fn same_client(a: &Option<Arc<ApiClient>>, b: &Option<Arc<ApiClient>>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => Arc::ptr_eq(a, b),
        (None, None) => true,
        _ => false,
    }
}

fn device_json() -> Json {
    with_store(|s| s.device.to_json())
}

/// Runs `f` on the queue of `scope`, made when there is none.
fn with_queue<R>(scope: &str, f: impl FnOnce(&mut SshApprovalQueue) -> R) -> R {
    with_store(|s| f(ssh_approval_queue(&mut s.ssh_approvals, scope)))
}

/// Carries every other queue's interlocks and cooldowns into the queue of `scope`.
fn retain_decisions(scope: &str) {
    with_store(|s| {
        ssh_approval_queue(&mut s.ssh_approvals, scope);
        let Some(at) = s.ssh_approvals.iter().position(|q| q.scope == scope) else { return };
        for i in 0..s.ssh_approvals.len() {
            if i != at {
                let old = s.ssh_approvals[i].clone();
                ssh_approval_retain(&mut s.ssh_approvals[at], &old);
            }
        }
    });
}

/// Every view is drawn again and the sidebar counts again.
fn notify() {
    let owners: Vec<WeakScreen> = VIEWS.with(|v| v.borrow().iter().map(|(_, w)| w.clone()).collect());
    for owner in owners {
        if let Some(pane) = owner.upgrade().and_then(|s| s.pane()) {
            pane.relayout();
            pane.header_changed();
        }
    }
    crate::screens::projects::recount_findings();
}

/// What a finalizer owns: the scope and input metadata of its request, never the view (C `Completion`).
struct Completion {
    client: Option<Arc<ApiClient>>,
    device: Json,
    sent: Option<Json>,
    scope: String,
    generation: u64,
}

fn completed(c: Completion, req: &Request) {
    req.auth_checked.set(true);
    let same = with_store(|s| same_client(&c.client, &s.client) && s.has_device && s.device.to_json().equal(&c.device));
    let accepted = same && store::can_manage() && store::supports("ssh_requests");
    let now = now();
    let answer = req.result.as_ref().unwrap_or(&NULL);
    if accepted {
        with_queue(&c.scope, |q| {
            if let Some(sent) = &c.sent {
                ssh_approval_finish(q, sent, req.ok, answer, req.error.as_ref(), now);
            } else if !req.ok {
                if let Some(error) = &req.error {
                    ssh_approval_failure(q, error, now);
                }
            } else if c.generation == q.generation && !ssh_approval_read(q, answer, c.generation) {
                let error = ApiError::new(ApiErrorKind::NonJson, 0, Some("Unexpected SSH requests response"), -1.0);
                ssh_approval_failure(q, &error, now);
            }
        });
        if !req.ok
            && let Some(error) = req.error.as_ref().filter(|e| e.unauthorized())
        {
            store::invalidate_credentials(error);
        }
        notify();
    }
    // A server cooldown belongs to the continuing connection, even after metadata changes.
    let cooldown = req.error.as_ref().filter(|e| !req.ok && e.status == 429);
    if let Some(error) = cooldown
        && with_store(|s| same_client(&c.client, &s.client))
    {
        with_store(|s| {
            let q = ssh_approval_queue(&mut s.ssh_approvals, &c.scope);
            if !accepted {
                ssh_approval_failure(q, error, now);
            }
            let until = q.retry_until;
            for other in s.ssh_approvals.iter_mut() {
                if other.retry_until < until {
                    other.retry_until = until;
                }
            }
        });
    }
}

/// Whether this device may list SSH approvals on this server: a Manage token and the `ssh_requests` route.
pub fn offered() -> bool {
    store::can_manage() && store::supports("ssh_requests")
}

/// `Some(waiting)` once this device's queue holds a successful read; `None` before that, after a failed read, or when
/// not offered (C `ssh_approvals_counted`).
pub fn counted() -> Option<usize> {
    if !offered() {
        return None;
    }
    let scope = device_json().serialize(true);
    let now = now();
    with_queue(&scope, |q| q.fresh.then(|| ssh_approval_waiting(Some(q), now)))
}

/// The ⚑ badge: how many wait, 0 until a fresh read.
pub fn badge() -> usize {
    counted().unwrap_or(0)
}

/// One view of the SSH approvals (C `SshApprovals`), owned by the screen that embeds it. Dropping it stops the poll
/// and cancels its requests (their finalizers still run).
pub struct SshApprovals {
    /// The embedding screen, to draw again.
    owner: WeakScreen,
    view: u64,
    client: Option<Arc<ApiClient>>,
    pub(crate) device: Json,
    /// Decision tokens drawn in the last layout: `{token: displayed request}`.
    pub(crate) bindings: Json,
    pub(crate) scope: String,
    pub(crate) read: Slot,
    pub(crate) write: Slot,
    pub(crate) shown: bool,
    pub(crate) poller: Poller,
    serial: isize,
    rendered_generation: u64,
}

impl SshApprovals {
    /// C `ssh_approvals_new`: a view of the current device's queue for `owner`.
    pub fn new(owner: &ScreenRef) -> SshApprovals {
        let view = NEXT_VIEW.with(|n| n.replace(n.get() + 1));
        VIEWS.with(|v| v.borrow_mut().insert(0, (view, owner.downgrade())));
        let device = device_json();
        let scope = device.serialize(true);
        retain_decisions(&scope);
        SshApprovals {
            owner: owner.downgrade(),
            view,
            client: with_store(|s| s.client.clone()),
            device,
            bindings: Json::Null,
            scope,
            read: None,
            write: None,
            shown: false,
            poller: Poller::default(),
            serial: 0,
            rendered_generation: 0,
        }
    }

    fn relayout_owner(&self) {
        if let Some(pane) = self.owner.upgrade().and_then(|s| s.pane()) {
            pane.relayout();
        }
    }

    /// The view still describes the connection and device of the store.
    fn current(&self) -> bool {
        if !with_store(|s| same_client(&self.client, &s.client)) || !offered() {
            return false;
        }
        device_json().equal(&self.device)
    }

    /// Rebinding discards displayed metadata, but submitted decisions survive until disconnect.
    fn rebind(&mut self) {
        self.read = None;
        self.write = None;
        self.bindings = Json::Null;
        self.device = device_json();
        self.scope = self.device.serialize(true);
        with_queue(&self.scope, |q| {
            q.rows = Json::object();
            q.fresh = false;
            q.generation += 1;
        });
        retain_decisions(&self.scope);
    }

    fn call(&self, operation: &str, args: Json, sent: Option<Json>) -> store::RequestHandle {
        let c = Completion {
            client: with_store(|s| s.client.clone()),
            device: self.device.clone(),
            sent,
            scope: self.scope.clone(),
            generation: with_queue(&self.scope, |q| q.generation),
        };
        let options = RequestOptions { completed: Some(Box::new(move |req: &Request| completed(c, req))), ..Default::default() };
        // The finalizer does the work; the handle only marks the request pending.
        store::call_with(operation, args, 0, options, |_| {})
    }

    /// Reads the queue again, unless one is under way or the server's cooldown holds.
    pub fn refresh(&mut self) {
        let active = with_store(|s| s.active && same_client(&self.client, &s.client));
        if !self.shown || !active {
            return;
        }
        if !store::can_manage() || !store::supports("ssh_requests") {
            return;
        }
        // A rebind changes what the view shows even when no read can go yet (a cooldown carried over): draw it again.
        if !self.current() {
            self.rebind();
            self.relayout_owner();
        }
        if store::is_pending(&self.read) {
            return;
        }
        if with_queue(&self.scope, |q| q.retry_until) > now() {
            return;
        }
        self.read = Some(self.call("ssh_requests", Json::object(), None));
    }

    /// The owner's timer `id`: whether the approval poll ran.
    pub fn timer(&mut self, id: usize) -> bool {
        if !self.poller.fired(id) {
            return false;
        }
        self.refresh();
        self.poller.finished(false, -1.0);
        true
    }

    /// The owner is (or stops being) shown: poll, or stop and forget what was drawn.
    pub fn visible(&mut self, shown: bool) {
        self.shown = shown;
        if shown {
            if let Some(pane) = self.owner.upgrade().and_then(|s| s.pane()) {
                self.poller.start(&pane, SSH_POLL as usize, 7000);
            }
            self.refresh();
        } else {
            self.poller.stop();
            self.read = None;
            self.bindings = Json::Null;
        }
    }

    /// A click: Refresh, or a decision on the request drawn with `token`.
    pub fn action(&mut self, action: i32, token: isize) {
        if action == SSH_REFRESH {
            self.refresh();
            notify();
            return;
        }
        if !self.shown || !self.current() {
            return;
        }
        if store::is_pending(&self.read) || store::is_pending(&self.write) || !store::supports("ssh_decision") {
            return;
        }
        if with_queue(&self.scope, |q| q.generation) != self.rendered_generation {
            return;
        }
        let displayed = self.bindings.get(&token.to_string()).clone();
        let decision = match action {
            SSH_APPROVE => "approve",
            SSH_DENY => "deny",
            _ => "",
        };
        let Some(body) = ssh_approval_body(displayed.get("id").str(), decision) else { return };
        let device = with_store(|s| s.device.clone());
        if !with_queue(&self.scope, |q| ssh_approval_begin(q, &displayed, &device, now())) {
            return;
        }
        self.write = Some(self.call("ssh_decision", body, Some(displayed)));
        notify();
    }

    /// The first read of this scope is under way: nothing read yet, and no failure to show.
    fn loading(&self, q: &SshApprovalQueue) -> bool {
        store::is_pending(&self.read) && !q.fresh && q.error.is_none() && q.rows.count() == 0
    }

    /// Lays the queue out at `x`, `w` wide.
    pub fn layout(&mut self, doc: &mut Doc, x: i32, w: i32) {
        // A view whose device changed catches up first, so the frame shows the new scope's read under way.
        if !self.current() {
            self.refresh();
        }
        self.bindings = Json::object();
        // Still behind (the app is in the background, say): the read waits, and the frame says so rather than going blank.
        if !self.current() {
            if offered() {
                doc.loading(x, w, Some(LOADING));
            }
            return;
        }
        let q = with_queue(&self.scope, |q| q.clone());
        self.rendered_generation = q.generation;
        if self.loading(&q) {
            doc.loading(x, w, Some(LOADING));
            return;
        }
        let t = theme();
        let now = now();
        let reading = store::is_pending(&self.read);
        let writing = store::is_pending(&self.write);
        doc.text(x, w, "Waiting on you: SSH approvals", FontId::BodySemibold, t.ink, DT_WORDBREAK);
        let refresh = ButtonSpec {
            text: "Refresh SSH approvals".to_string(),
            style: ButtonStyle::Plain,
            action: SSH_REFRESH,
            enabled: !reading,
            ..Default::default()
        };
        doc.button_row(x, w, &[refresh]);
        if let Some(error) = &q.error {
            doc.notice(x, w, error);
        }
        if q.retry_until > now {
            let text = "Server cooldown active. Refresh will resume after it expires.";
            doc.text(x, w, text, FontId::Caption, t.muted, DT_WORDBREAK);
        }
        if !q.fresh {
            doc.text(x, w, "Refresh SSH approvals before deciding.", FontId::Caption, t.muted, DT_WORDBREAK);
        }
        let device = with_store(|s| s.device.clone());
        let decide = store::supports("ssh_decision");
        let (ix, iw) = (x + px(12), w - px(24));
        for (_, row) in q.rows.entries() {
            let r = row.get("request");
            let bx = doc.box_begin(x, w, px(10), t.raise, t.line, px(8));
            doc.items[bx].hover_fill = false;
            let expires = r.get("expiresAt").num_or(0.0);
            if expires > 0.0 && expires < 4102444800001.0 {
                let line = format!("Expires {}", format_event_time((expires / 1000.0) as i64));
                doc.text(ix, iw, &line, FontId::Caption, t.muted, DT_WORDBREAK);
            }
            doc.text(ix, iw, &ssh_approval_detail(r, now), FontId::MonoCaption2, t.ink, DT_WORDBREAK);
            if let Some(result) = row.get("result").str() {
                doc.text(ix, iw, result, FontId::Caption, t.secondary, DT_WORDBREAK);
            }
            let eligible = ssh_approval_eligible(Some(&q), r, &device, now);
            if eligible && decide && self.serial < isize::MAX {
                self.serial += 1;
                let token = self.serial;
                self.bindings.set(&token.to_string(), r.clone());
                let enabled = !reading && !writing;
                let buttons = [
                    ButtonSpec {
                        text: ssh_approval_action_label(r).to_string(),
                        style: ButtonStyle::Bordered,
                        action: SSH_APPROVE,
                        arg: token,
                        enabled,
                        ..Default::default()
                    },
                    ButtonSpec {
                        text: "Deny".to_string(),
                        style: ButtonStyle::Destructive,
                        action: SSH_DENY,
                        arg: token,
                        enabled,
                        ..Default::default()
                    },
                ];
                doc.button_row(ix, iw, &buttons);
            }
            doc.box_end(bx, px(10));
            doc.space(px(10));
        }
        if q.fresh && q.rows.count() == 0 {
            doc.text(x, w, "No SSH approval is waiting.", FontId::Caption, t.muted, DT_WORDBREAK);
        }
        doc.space(px(12));
    }
}

impl Drop for SshApprovals {
    /// C `ssh_approvals_free`: the poll stops and the view leaves the list; dropping the slots cancels the requests.
    fn drop(&mut self) {
        self.poller.stop();
        let view = self.view;
        VIEWS.with(|v| v.borrow_mut().retain(|(id, _)| *id != view));
    }
}
