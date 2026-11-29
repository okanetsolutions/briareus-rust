//! Port of app/screen_mail_wake_requests.c: the three reads, the save, and the shared per-route state (epochs,
//! Retry-After deadlines, the pending/uncertain write interlock) that survives the screen in `Store::mail_wake_state`.

use super::internal::*;
use crate::screens::Cx;
use crate::store::{self, Request, RequestHandle, RequestOptions, is_pending, with_store};
use briareus_core::api::ApiClient;
use briareus_core::json::Json;
use briareus_core::mail::MailAccounts;
use briareus_core::mail_wake::{MailWake, mail_wake_tools};
use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

impl MailWakeScreen {
    /// C `mail_wake_current`: the connection, device and catalog the screen opened on still hold.
    pub(crate) fn current(&self) -> bool {
        let same = with_store(|s| same_client(&self.client, &s.client) && s.has_device);
        if !same || !store::supports("session_mail_wake") {
            return false;
        }
        with_store(|s| s.device.to_json().equal(&self.device))
    }
    /// C `mail_wake_entry`: a copy of the route's shared entry.
    pub(crate) fn entry(&self, route: usize) -> Json {
        state_entry(&self.keys[route])
    }
    /// C `mail_wake_deadline`: the route's Retry-After deadline (epoch seconds), 0 for none.
    pub(crate) fn deadline(&self, route: usize) -> f64 {
        self.entry(route).get("until").num_or(0.0)
    }
    fn write_epoch(&self) -> f64 {
        self.entry(MW_WRITE).get("epoch").num_or(0.0)
    }
    /// C `mail_wake_read_current`: the last read is fresh and no save happened (or is happening) since.
    pub(crate) fn read_current(&self) -> bool {
        let write = self.entry(MW_WRITE);
        self.fresh[MW_READ]
            && self.record.is_some()
            && self.read_epoch == write.get("epoch").num_or(0.0)
            && !write.get("pending").bool_is(true)
    }
    fn locked(&self) -> bool {
        let e = self.entry(MW_WRITE);
        e.get("pending").bool_is(true) || e.get("uncertain").bool_is(true)
    }
    /// C `mail_wake_editable`.
    pub(crate) fn editable(&self) -> bool {
        self.shown
            && !self.modal
            && self.current()
            && !self.draft.rules.is_null()
            && !is_pending(&self.requests[MW_WRITE])
            && store::supports("set_session_mail_wake")
    }
    /// C `mail_wake_savable`.
    pub(crate) fn savable(&self) -> bool {
        if !self.editable() || self.locked() || !self.draft.dirty() {
            return false;
        }
        if !self.read_current() || self.draft_epoch != self.read_epoch {
            return false;
        }
        let now = now();
        for i in 0..MW_ROUTES {
            if is_pending(&self.requests[i]) || self.deadline(i) > now {
                return false;
            }
            if i != MW_WRITE && (!self.fresh[i] || !store::supports(MAIL_WAKE_OPERATIONS[i])) {
                return false;
            }
        }
        true
    }
    /// C `mail_wake_repaint`.
    pub(crate) fn repaint(&self, cx: &Cx) {
        if let Some(pane) = cx.pane() {
            pane.relayout();
            pane.header_changed();
        }
    }
    /// C `mail_wake_cancel`: dropping the handles cancels them; their finalizers still run.
    pub(crate) fn cancel(&mut self) {
        self.generation += 1;
        for r in &mut self.requests {
            *r = None;
        }
    }

    /// C `store_call` + `track`: the request carries the route's finalizer (C `completed`), which runs even once the
    /// request is cancelled. `done` gets the request and whether the finalizer found it stale (C `r->arg`).
    fn start(
        &self,
        cx: &Cx,
        operation: &str,
        args: Json,
        route: usize,
        done: impl FnOnce(&mut MailWakeScreen, &Cx, Request, bool) + 'static,
    ) -> RequestHandle {
        let c = Rc::new(Completion {
            device: self.device.clone(),
            client: with_store(|s| s.client.clone()),
            key: self.keys[route].clone(),
            write_key: self.keys[MW_WRITE].clone(),
            epoch: state_entry(&self.keys[route]).get("epoch").num_or(0.0),
            write_epoch: self.write_epoch(),
            write: route == MW_WRITE,
            wake_read: route == MW_READ,
            stale: Cell::new(false),
            touched: Cell::new(false),
        });
        let finalizer = c.clone();
        let options = RequestOptions {
            tag: self.generation,
            completed: Some(Box::new(move |r: &Request| finalizer.completed(r))),
            ..Default::default()
        };
        let deliver = cx.deliver(move |s: &mut MailWakeScreen, cx, (r, stale): (Request, bool)| done(s, cx, r, stale));
        store::call_with(operation, args, 0, options, move |r| {
            // Only a request that was not cancelled gets here: C's `r->cancelled` alone made the write uncertain.
            if c.write && c.touched.get() && c.current() {
                let uncertain = r.ok || r.outcome_unknown();
                with_entry(&c.write_key, |e| e.set_bool("uncertain", uncertain));
            }
            let stale = c.stale.get();
            deliver((r, stale));
        })
    }

    fn response_identity(&self, r: &Request) -> bool {
        let result = r.result.as_ref().unwrap_or(&Json::Null);
        let (id, repo) = (result.get("sessionId").str(), result.get("repo").str());
        id.is_none_or(|id| id == self.session.id()) && (repo.is_none() || repo == self.session.repo())
    }

    fn adopt(&mut self, r: &Request, route: usize) -> bool {
        let result = r.result.as_ref().unwrap_or(&Json::Null);
        if route == MW_ACCOUNTS {
            let Some(next) = MailAccounts::parse(result) else { return false };
            self.accounts = next;
            return true;
        }
        if route == MW_PROJECTS {
            self.tools = mail_wake_tools(result, self.session.repo());
            return self.tools >= 0;
        }
        let mut next = MailWake::default();
        if !self.response_identity(r) || !next.read(result) {
            return false;
        }
        self.record = Some(result.clone());
        let preserve = !self.draft.rules.is_null() && (self.draft.dirty() || self.locked());
        if !preserve {
            self.draft = next;
            self.draft_epoch = self.write_epoch();
            self.fill_controls();
        }
        true
    }

    fn read_done(&mut self, cx: &Cx, r: Request, route: usize, stale: bool) {
        self.requests[route] = None;
        if !self.shown || self.modal || !self.current() || r.tag != self.generation {
            return;
        }
        let ok = !stale && r.ok && self.adopt(&r, route);
        self.fresh[route] = ok;
        if ok && route == MW_READ {
            self.read_epoch = self.write_epoch();
        }
        self.errors[route] = if ok { None } else { Some(r.error_or_unexpected()) };
        self.repaint(cx);
    }

    /// C `mail_wake_load`: starts the reads that are allowed, not running and not cooling down.
    pub(crate) fn load(&mut self, cx: &Cx) {
        if !self.shown || self.modal || !with_store(|s| s.active) || !self.current() || is_pending(&self.requests[MW_WRITE]) {
            return;
        }
        for i in 0..MW_WRITE {
            if !store::supports(MAIL_WAKE_OPERATIONS[i]) {
                self.fresh[i] = false;
                self.errors[i] = Some("This token or server catalog does not allow this read.".to_string());
                continue;
            }
            if is_pending(&self.requests[i]) {
                continue;
            }
            if i == MW_READ && self.entry(MW_WRITE).get("pending").bool_is(true) {
                self.fresh[i] = false;
                continue;
            }
            if self.deadline(i) > now() {
                self.fresh[i] = false;
                self.errors[i] = Some("Read is cooling down after Retry-After; try again later.".to_string());
                continue;
            }
            let mut args = Json::object();
            if i == MW_READ {
                args.set("sessionId", self.session.id());
            }
            let handle = self.start(cx, MAIL_WAKE_OPERATIONS[i], args, i, move |s, cx, r, stale| s.read_done(cx, r, i, stale));
            self.requests[i] = Some(handle);
        }
        self.repaint(cx);
    }

    fn write_done(&mut self, cx: &Cx, r: Request, stale: bool) {
        self.requests[MW_WRITE] = None;
        if !self.shown || !self.current() || self.generation != r.tag {
            return;
        }
        let mut saved = MailWake::default();
        let result = r.result.as_ref().unwrap_or(&Json::Null);
        let valid = r.ok && !stale && self.response_identity(&r) && saved.read(result) && saved.saved_matches(&r.args);
        if valid {
            with_entry(&self.keys[MW_WRITE], |e| e.set_bool("uncertain", false));
            self.draft = saved;
            self.record = Some(result.clone());
            self.fill_controls();
            self.notice = Some("Saved.".to_string());
            self.errors[MW_WRITE] = None;
            self.fresh[MW_READ] = true;
            self.read_epoch = self.write_epoch();
            self.draft_epoch = self.read_epoch;
        } else {
            // A definite refusal leaves this editor's baseline intact; a refresh is still required.
            if !r.ok && !stale && !r.outcome_unknown() {
                self.draft_epoch = self.write_epoch();
            }
            self.errors[MW_WRITE] = Some(r.error_or_unexpected());
        }
        self.repaint(cx);
    }

    /// C `mail_wake_save`.
    pub(crate) fn save(&mut self, cx: &Cx) {
        if !self.savable() {
            return;
        }
        let body = self.draft.body(Some(&self.accounts), self.tools);
        self.errors[MW_WRITE] = body.as_ref().err().cloned();
        let Ok(mut body) = body else {
            self.repaint(cx);
            return;
        };
        body.set("sessionId", self.session.id());
        self.cancel();
        self.notice = None;
        with_entry(&self.keys[MW_WRITE], |e| {
            let epoch = e.get("epoch").num_or(0.0);
            e.set_num("epoch", epoch + 1.0);
            e.set_bool("pending", true);
        });
        self.fresh[MW_READ] = false;
        let handle = self.start(cx, "set_session_mail_wake", body, MW_WRITE, |s, cx, r, stale| s.write_done(cx, r, stale));
        self.requests[MW_WRITE] = Some(handle);
        self.repaint(cx);
    }
}

/// C `Completion`: what a request's finalizer needs once the screen may be gone.
struct Completion {
    device: Json,
    /// The client the request went out on (C `r->client`).
    client: Option<Arc<ApiClient>>,
    key: String,
    write_key: String,
    epoch: f64,
    write_epoch: f64,
    write: bool,
    wake_read: bool,
    /// The route (or, for the read, the write) changed while it ran: its answer is not used (C `r->arg`).
    stale: Cell<bool>,
    /// The finalizer updated the shared state.
    touched: Cell<bool>,
}

impl Completion {
    fn current(&self) -> bool {
        with_store(|s| s.has_device && same_client(&self.client, &s.client) && s.device.to_json().equal(&self.device))
    }

    /// C `completed`: runs for every finished request, cancelled ones included.
    fn completed(&self, r: &Request) {
        r.auth_checked.set(true);
        if !self.current() {
            return;
        }
        self.touched.set(true);
        let epoch = state_entry(&self.key).get("epoch").num_or(0.0);
        let mut stale = self.epoch != epoch;
        if self.wake_read {
            let w = state_entry(&self.write_key);
            if self.write_epoch != w.get("epoch").num_or(0.0) || w.get("pending").bool_is(true) {
                stale = true;
            }
        }
        self.stale.set(stale);
        if !r.ok {
            let mut retry = r.error.as_ref().map_or(-1.0, |e| e.retry_after);
            if r.error.as_ref().is_some_and(|e| e.status == 429) && retry < 0.0 {
                retry = 60.0;
            }
            let now = now();
            with_entry(&self.key, |e| {
                e.set_num("epoch", epoch + 1.0);
                if retry.is_finite() && retry > 0.0 {
                    let until = now + retry;
                    if until > e.get("until").num_or(0.0) {
                        e.set_num("until", until);
                    }
                }
            });
        }
        if self.write {
            // C: uncertain when cancelled or the outcome is unknown, and always after a success until the owner
            // validates the record. A cancelled request never reaches its `done`, so this assumes cancellation;
            // `done` settles it for a delivered one.
            with_entry(&self.key, |e| {
                e.set_bool("pending", false);
                e.set_bool("uncertain", true);
            });
        }
        if !r.ok
            && let Some(error) = r.error.as_ref().filter(|e| e.unauthorized())
        {
            store::invalidate_credentials(error);
        }
    }
}
