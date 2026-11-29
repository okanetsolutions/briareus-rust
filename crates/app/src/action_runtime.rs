//! Port of app/action_runtime.c and app/action_runtime.h: a fresh runtime (provider, model, effort) selection for a
//! CLI-restricted board action, read from the server's catalog for the action's binary.
//!
//! Shared as `Rc<RefCell<ActionRuntime>>`, since its reads complete into it; drop it (its pending read is cancelled)
//! before its UI owner dies.
//
// CONTRACT (app-foundation skeleton): the public items below are fixed; the internals are the port's.

use crate::store::Slot;
use briareus_core::api::ApiClient;
use briareus_core::json::Json;
use briareus_core::models::{RuntimeCatalog, RuntimeChoice};
use std::cell::RefCell;
use std::rc::Rc;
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

impl ActionRuntime {
    /// C `action_runtime_init`.
    pub fn new(repo: &str, binary: Option<&str>, allow_project_default: bool, changed: Option<Rc<dyn Fn()>>) -> Rc<RefCell<ActionRuntime>> {
        let _ = (repo, binary, allow_project_default, changed);
        todo!("ActionRuntime::new")
    }
    /// Reads the providers and runtimes (C `action_runtime_load`).
    pub fn load(this: &Rc<RefCell<ActionRuntime>>) {
        let _ = this;
        todo!("ActionRuntime::load")
    }
    /// Whether the selection still belongs to the current connection and device.
    pub fn current(&self) -> bool {
        todo!("ActionRuntime::current")
    }
    pub fn select(&mut self, provider: i32, model: Option<&str>, effort: Option<&str>) -> bool {
        let _ = (provider, model, effort);
        todo!("ActionRuntime::select")
    }
    /// The chosen runtime; a confirmed server default is `RuntimeChoice::default()` (omit provider, model and effort
    /// together). `None` when nothing may be taken.
    pub fn take(&mut self) -> Option<RuntimeChoice> {
        todo!("ActionRuntime::take")
    }
}
