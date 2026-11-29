//! Port of app/action_runtime.c and app/action_runtime.h: a fresh runtime (provider, model, effort) selection for a
//! CLI-restricted board action, read from the server's catalog for the action's binary.
//!
//! Shared as `Rc<RefCell<ActionRuntime>>`, since its reads complete into it; drop it (its pending read is cancelled)
//! before its UI owner dies.
//!
//! The reads: `runtimes` for the project; when a provider there lacks its CLI identity (`binary`), `providers` (admin)
//! joins it by id. A token that may not read `providers` (refused locally or with a 403) falls back to the project's
//! action default, which the server validates (`server_default`: omit provider, model and effort together).
//
// CONTRACT (app-foundation skeleton): the public items below are fixed; the internals are the port's.

use crate::store::{self, Request, Slot, request_error_into, with_store};
use briareus_core::api::{ApiClient, ApiErrorKind};
use briareus_core::json::{Json, NULL};
use briareus_core::models::{RuntimeCatalog, RuntimeChoice, permission_rank};
use std::cell::RefCell;
use std::rc::{Rc, Weak};
use std::sync::Arc;

#[derive(Default)]
pub struct ActionRuntime {
    /// The connection the selection was read on.
    pub client: Option<Arc<ApiClient>>,
    pub device: Option<String>,
    pub repo: String,
    pub binary: Option<String>,
    pub error: Option<String>,
    pub catalog: RuntimeCatalog,
    pub choice: RuntimeChoice,
    pub raw: Json,
    pub read: Slot,
    pub ready: bool,
    pub closed: bool,
    pub allow_project_default: bool,
    pub server_default: bool,
    /// Called (on the UI thread) whenever the selection's state changed.
    pub changed: Option<Rc<dyn Fn()>>,
}

const CHANGED: &str = "Connection or permission changed. Close and reopen this action.";
const INVALID: &str = "The server returned an invalid runtime catalog.";

type Shared = Rc<RefCell<ActionRuntime>>;

/// Calls `changed` with no borrow of the runtime held, since it may read it.
fn changed(this: &Shared) {
    let callback = this.borrow().changed.clone();
    if let Some(callback) = callback {
        callback();
    }
}

fn fail(this: &Shared, text: &str) {
    this.borrow_mut().error = Some(text.to_string());
    changed(this);
}

/// A completion that reaches the runtime only while it is alive.
fn deliver(this: &Shared, f: fn(&Shared, Request)) -> impl FnOnce(Request) + 'static {
    let weak: Weak<RefCell<ActionRuntime>> = Rc::downgrade(this);
    move |req| {
        if let Some(this) = weak.upgrade() {
            f(&this, req);
        }
    }
}

fn catalog_ready(this: &Shared, providers: Option<&Json>) {
    {
        let mut s = this.borrow_mut();
        let Some(catalog) = RuntimeCatalog::for_binary(&s.raw, providers.unwrap_or(&NULL), s.binary.as_deref()) else {
            drop(s);
            fail(this, INVALID);
            return;
        };
        s.choice = catalog.default.clone().or_else(|| catalog.first_available()).unwrap_or_default();
        s.catalog = catalog;
        s.ready = s.choice.provider_id != 0;
        if !s.ready {
            s.error = Some(
                "No available provider with a verified matching CLI and model. Check the server's provider configuration and login."
                    .to_string(),
            );
        }
    }
    changed(this);
}

/// /actions resolves omitted runtime fields from actionRuntime and rejects unsupported review providers before creating
/// a job.
fn project_default_ready(this: &Shared) {
    {
        let mut s = this.borrow_mut();
        if !s.allow_project_default {
            drop(s);
            fail(this, "CLI identity is unavailable for this action.");
            return;
        }
        let Some(catalog) = RuntimeCatalog::parse(&s.raw) else {
            drop(s);
            fail(this, INVALID);
            return;
        };
        let offered = catalog.default.as_ref().and_then(|d| catalog.offered(d));
        s.catalog = catalog;
        let available = offered.is_some();
        if let Some(choice) = offered {
            s.choice = choice;
        }
        s.server_default = available;
        s.ready = available;
        if !available {
            s.error = Some(
                "No available project action default. Ask a project admin to configure its action provider, model and effort."
                    .to_string(),
            );
        }
    }
    changed(this);
}

fn providers_done(this: &Shared, req: Request) {
    if !this.borrow().current() {
        fail(this, CHANGED);
        return;
    }
    if !req.ok {
        if req.error.as_ref().is_some_and(|e| e.kind == ApiErrorKind::Http && e.status == 403) {
            project_default_ready(this);
            return;
        }
        request_error_into(&mut this.borrow_mut().error, &req);
        changed(this);
        return;
    }
    catalog_ready(this, req.result.as_ref());
}

fn runtimes_done(this: &Shared, req: Request) {
    if !this.borrow().current() {
        fail(this, CHANGED);
        return;
    }
    if !req.ok {
        request_error_into(&mut this.borrow_mut().error, &req);
        changed(this);
        return;
    }
    let raw = req.result.unwrap_or_default();
    let missing = raw.get("providers").items().iter().any(|p| p.get("binary").str_nonempty().is_none());
    this.borrow_mut().raw = raw;
    if !missing {
        catalog_ready(this, None);
        return;
    }
    if !store::supports("providers") {
        project_default_ready(this);
        return;
    }
    let handle = store::call("providers", Json::object(), 0, deliver(this, providers_done));
    this.borrow_mut().read = Some(handle);
}

impl ActionRuntime {
    /// C `action_runtime_init`.
    pub fn new(repo: &str, binary: Option<&str>, allow_project_default: bool, changed: Option<Rc<dyn Fn()>>) -> Rc<RefCell<ActionRuntime>> {
        let (client, device) = with_store(|s| (s.client.clone(), (!s.device.id.is_empty()).then(|| s.device.id.clone())));
        Rc::new(RefCell::new(ActionRuntime {
            client,
            device,
            repo: repo.to_string(),
            binary: binary.map(str::to_string),
            changed,
            allow_project_default,
            ..Default::default()
        }))
    }
    /// Reads the providers and runtimes (C `action_runtime_load`).
    pub fn load(this: &Rc<RefCell<ActionRuntime>>) {
        let (busy, current, repo) = {
            let s = this.borrow();
            (store::is_pending(&s.read) || !s.raw.is_null() || s.closed, s.current(), s.repo.clone())
        };
        if busy {
            return;
        }
        if !current || !store::supports("runtimes") {
            fail(this, "This action requires manage access to this project and a supported runtime catalog.");
            return;
        }
        let mut args = Json::object();
        args.set_str("repo", Some(&repo));
        let handle = store::call("runtimes", args, 0, deliver(this, runtimes_done));
        this.borrow_mut().read = Some(handle);
    }
    /// Whether the selection still belongs to the current connection and device.
    pub fn current(&self) -> bool {
        let Some(client) = &self.client else { return false };
        let same = with_store(|s| {
            s.client.as_ref().is_some_and(|c| Arc::ptr_eq(c, client))
                && self.device.as_deref() == (!s.device.id.is_empty()).then_some(s.device.id.as_str())
        });
        if self.closed || !same {
            return false;
        }
        if !store::can_manage() || !store::supports("action") {
            return false;
        }
        with_store(|s| permission_rank(Some(&s.device.permission)) == 2 || s.device.repos.contains(&self.repo))
    }
    pub fn select(&mut self, provider: i32, model: Option<&str>, effort: Option<&str>) -> bool {
        if !self.ready || self.server_default || !self.current() {
            return false;
        }
        let proposed = RuntimeChoice { provider_id: provider, model: model.map(str::to_string), effort: effort.map(str::to_string) };
        let Some(valid) = self.catalog.offered(&proposed) else { return false };
        if effort.is_some() && effort != valid.effort.as_deref() {
            return false;
        }
        self.choice = valid;
        true
    }
    /// The chosen runtime; a confirmed server default is `RuntimeChoice::default()` (omit provider, model and effort
    /// together). `None` when nothing may be taken.
    pub fn take(&mut self) -> Option<RuntimeChoice> {
        if !self.ready || !self.current() {
            return None;
        }
        if self.server_default {
            return Some(RuntimeChoice::default());
        }
        self.catalog.offered(&self.choice)
    }
    /// Closes the selection now (C `action_runtime_free` before the memory goes): its read is cancelled and it is
    /// never current again. Dropping the last `Rc` does the same.
    pub fn close(&mut self) {
        self.closed = true;
        if let Some(read) = self.read.take() {
            read.cancel();
        }
    }
}
