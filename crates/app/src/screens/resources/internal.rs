//! Port of app/screen_resources_internal.h: the Resources family's shared state.
//!
//! The C `ResourcesScreen` is both a screen and a read channel: a session's Resources has one channel, and the
//! server dashboard has its own channel plus an independent sessions-list channel (`list`). Here a channel is a
//! [`Reading`] behind `Rc<RefCell<..>>`, so the registry of live channels (C `screens`), request finalizers that
//! outlive the screen, and the dashboard can all reach it; the screen ([`ResourcesScreen`]) holds its channels.

use crate::common::Poller;
use crate::screens::WeakScreen;
use crate::store::RequestHandle;
use briareus_core::api::ApiClient;
use briareus_core::json::Json;
use briareus_core::models::Session;
use briareus_core::server_stats::{OpenStats, ServerStats};
use briareus_core::stats::SessionStats;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

/// The poll timer of a session or server channel; the sessions list uses `RESOURCES_POLL + 1`.
pub(crate) const RESOURCES_POLL: usize = 1;
pub(crate) const RESOURCES_REFRESH: i32 = 1000;
pub(crate) const RESOURCES_OPEN: i32 = 1001;

/// C `ResourceKind`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ResourceKind {
    Session,
    Server,
    List,
}

/// A pending read (C `Request *read`). Dropping it cancels the request and tells its finalizer so (C
/// `req->cancelled`).
pub(crate) struct ReadTicket {
    pub(crate) _handle: RequestHandle,
    pub(crate) cancelled: Rc<Cell<bool>>,
}

impl Drop for ReadTicket {
    fn drop(&mut self) {
        self.cancelled.set(true);
    }
}

/// One read channel (the C `ResourcesScreen` fields other than `base`, `next`, `list` and the row actions).
pub(crate) struct Reading {
    pub(crate) kind: ResourceKind,
    pub(crate) session: Session,
    pub(crate) server: ServerStats,
    pub(crate) sessions: OpenStats,
    /// The dashboard's rendered row count, which a new sessions list invalidates (C `dashboard->action_count`).
    pub(crate) dashboard_actions: Option<Rc<Cell<usize>>>,
    pub(crate) client: Option<Arc<ApiClient>>,
    pub(crate) device: Json,
    pub(crate) retry_key: String,
    pub(crate) error: Option<String>,
    pub(crate) reading: SessionStats,
    pub(crate) read: Option<ReadTicket>,
    pub(crate) poller: Poller,
    pub(crate) shown: bool,
    pub(crate) loaded: bool,
    pub(crate) fresh: bool,
    pub(crate) received_at: f64,
    pub(crate) reading_epoch: f64,
    /// The screen showing the channel, for its pane (C `base.pane`).
    pub(crate) owner: WeakScreen,
}

/// A shared channel.
pub(crate) type Channel = Rc<RefCell<Reading>>;

/// The screen (C `ResourcesScreen` as a `Screen`): its channel, the dashboard's sessions list, and the row actions.
pub(crate) struct ResourcesScreen {
    pub(crate) ch: Channel,
    /// The server dashboard's independent sessions read channel.
    pub(crate) list: Option<Channel>,
    pub(crate) action_first: isize,
    pub(crate) action_next: isize,
    pub(crate) action_count: Rc<Cell<usize>>,
}

impl ResourcesScreen {
    pub(crate) fn kind(&self) -> ResourceKind {
        self.ch.borrow().kind
    }
}
