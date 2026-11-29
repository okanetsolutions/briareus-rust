//! Port of app/sleep_events.c: the sleep wall's `events` stream, read on a worker into a bounded inbox that the UI
//! thread drains on each pulse.

use super::internal::{Follow, FollowInfo};
use crate::store::{self, StoreStream};
use briareus_core::api::ApiError;
use briareus_core::json::Json;
use briareus_core::sleep::SleepInbox;
use std::sync::{Arc, Mutex, MutexGuard};

/// The stream a follower reads (C `StoreStream`, faked by the stream tests). Dropping the last reference frees it.
pub(crate) trait EventStream: Send + Sync {
    /// Reads on the calling worker until the stream ends; `emit(event, data)`.
    fn read(&self, emit: &mut dyn FnMut(&str, &[u8])) -> Result<(), ApiError>;
    /// Stops a current or future read, from any thread.
    fn cancel(&self);
}

impl EventStream for StoreStream {
    fn read(&self, emit: &mut dyn FnMut(&str, &[u8])) -> Result<(), ApiError> {
        StoreStream::read(self, emit)
    }
    fn cancel(&self) {
        StoreStream::cancel(self);
    }
}

/// What the controller's follower and the worker share (the C struct behind its reference count).
struct Shared {
    stream: Arc<dyn EventStream>,
    /// The C `lock` with what it guards.
    inner: Mutex<(SleepInbox, FollowInfo)>,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, (SleepInbox, FollowInfo)> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// The controller's reference to a follower; dropping it releases it.
pub(crate) struct SleepFollow {
    shared: Arc<Shared>,
}

impl Follow for SleepFollow {
    fn cancel(&self) {
        self.shared.stream.cancel();
    }
    fn drain(&self) -> (Json, FollowInfo) {
        let mut inner = self.shared.lock();
        let mut info = inner.1;
        let (queue, reconcile) = inner.0.take();
        info.reconcile = reconcile;
        (queue, info)
    }
}

/// Worker side: one server-sent event.
fn receive(f: &Shared, event: &str, data: &[u8]) {
    if data.len() > 65536 {
        return;
    }
    if event != "session" && event != "session.deleted" && event != "transcript" {
        return;
    }
    let Some(j) = Json::parse(data) else { return };
    let queued = f.lock().0.push(event, j);
    if !queued {
        f.stream.cancel();
    }
}

/// Worker side: reads until the stream ends, then records how.
fn follow(f: &Shared) {
    let result = f.stream.read(&mut |event, data| receive(f, event, data));
    let mut inner = f.lock();
    inner.1.ended = true;
    if let Err(error) = result {
        inner.1.status = error.status;
        inner.1.retry_after = error.retry_after;
    }
}

/// Opens the `events` stream with transcripts and starts reading it; `None` when it cannot be opened or no worker
/// could start (`sleep_follow_new`).
pub(crate) fn follow_new() -> Option<SleepFollow> {
    follow_new_with(|operation, args| StoreStream::new(operation, args).map(|s| s as Arc<dyn EventStream>))
}

/// [`follow_new`] over the stream `open(operation, args)` gives.
pub(crate) fn follow_new_with(open: impl FnOnce(&str, Json) -> Result<Arc<dyn EventStream>, ApiError>) -> Option<SleepFollow> {
    let mut args = Json::object();
    args.set_num("transcripts", 1.0);
    let stream = open("events", args).ok()?;
    let shared = Arc::new(Shared { stream, inner: Mutex::new((SleepInbox::new(), FollowInfo::default())) });
    let worker = shared.clone();
    // The worker's reference is released when its read returns.
    if !store::async_try_run(move || follow(&worker), |()| {}) {
        return None;
    }
    Some(SleepFollow { shared })
}
