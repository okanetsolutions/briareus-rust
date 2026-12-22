//! Port of app/screen_resources_internal.h: the server dashboard's state.
//!
//! The C `ResourcesScreen` is both a screen and a read channel. Here the channel is a [`Reading`] behind
//! `Rc<RefCell<..>>`, so the registry of live channels (C `screens`) and request finalizers that outlive the screen can
//! reach it; the screen ([`ServerResourcesScreen`]) holds its channel.

use crate::common::Poller;
use crate::screens::WeakScreen;
use crate::store::RequestHandle;
use briareus_core::api::ApiClient;
use briareus_core::json::Json;
use briareus_core::server_stats::ServerStats;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

/// The channel's poll timer.
pub(crate) const RESOURCES_POLL: usize = 1;
pub(crate) const RESOURCES_REFRESH: i32 = 1000;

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

/// The read channel (the C `ResourcesScreen` fields other than `base`).
pub(crate) struct Reading {
    pub(crate) server: ServerStats,
    pub(crate) client: Option<Arc<ApiClient>>,
    pub(crate) device: Json,
    pub(crate) retry_key: String,
    pub(crate) error: Option<String>,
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

/// The screen (C `ResourcesScreen` as a `Screen`).
pub(crate) struct ServerResourcesScreen {
    pub(crate) ch: Channel,
}
