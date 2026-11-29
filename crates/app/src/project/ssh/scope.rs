//! Which connection and token scope the SSH lists and sessions belong to (port of app/ssh_servers_scope.c, with
//! `servers_ssh_scope_changed` from project_ssh.c). The sessions are bound to the connection that opened the first of
//! them; another connection, device, permission or project list ends them all.

use super::{call_instance, instance_ids, offered};
use crate::store;
use crate::terminal as term;
use briareus_core::api::ApiClient;
use std::cell::RefCell;
use std::sync::Arc;

thread_local! {
    /// The connection and scope the open sessions belong to, once one was opened.
    static SESSIONS: RefCell<Option<(Option<Arc<ApiClient>>, String)>> = const { RefCell::new(None) };
}

/// The device, permission, offer and project list a list was read for (C `project_ssh_scope`).
pub(crate) fn project_ssh_scope() -> String {
    let offered = offered();
    store::with_store(|s| {
        let mut out = format!("{}\n{}\n{}", s.device.id, s.device.permission, i32::from(offered));
        for repo in &s.device.repos {
            out.push('\n');
            out.push_str(repo);
        }
        out
    })
}

fn same(a: &Option<Arc<ApiClient>>, b: &Option<Arc<ApiClient>>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => Arc::ptr_eq(a, b),
        (None, None) => true,
        _ => false,
    }
}

/// The first session opened binds them all to this connection and scope (C `servers_ssh_sessions_bind`).
pub(crate) fn servers_ssh_sessions_bind() {
    if SESSIONS.with(|s| s.borrow().is_some()) {
        return;
    }
    let bound = (store::with_store(|s| s.client.clone()), project_ssh_scope());
    SESSIONS.with(|s| *s.borrow_mut() = Some(bound));
}

/// Ends every SSH session and forgets their binding, as a sign-out or the app quitting does
/// (C `servers_ssh_sessions_reset`).
pub fn servers_ssh_sessions_reset() {
    while let Some(t) = term::at(0) {
        term::close(t);
    }
    let _ = SESSIONS.try_with(|s| s.borrow_mut().take());
}

/// The sessions end when the connection or scope they were opened in is gone (C `servers_ssh_sessions_check`).
pub(crate) fn servers_ssh_sessions_check() {
    let Some((account, scope)) = SESSIONS.with(|s| s.borrow().clone()) else { return };
    let same_scope = same(&account, &store::with_store(|s| s.client.clone())) && scope == project_ssh_scope() && offered();
    if !same_scope {
        servers_ssh_sessions_reset();
    }
}

/// The connection or token scope may have changed: stale sessions end, and every tab whose lists belong to another
/// scope forgets them (C `servers_ssh_scope_changed`). The app calls it whenever the connection changes.
pub fn servers_ssh_scope_changed() {
    servers_ssh_sessions_check();
    for id in instance_ids() {
        call_instance(id, |p, cx| p.reset_if_stale(Some(cx)));
    }
}
