//! The conversation and sidebar feeds, drained on the pane's UI thread like the sleep wall's inbox.

use crate::common::next_timer_id;
use crate::screens::Cx;
use crate::store::{self, StoreStream};
use briareus_core::api::ApiError;
use briareus_core::json::Json;
use std::sync::{Arc, Mutex};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{KillTimer, SetTimer};

#[derive(Default)]
pub(crate) struct Batch {
    pub opened: bool,
    pub events: Vec<(String, Json)>,
    pub end: Option<Result<(), ApiError>>,
}

impl Batch {
    pub fn sessions_changed(&self, repo: Option<&str>) -> bool {
        self.events.iter().any(|(name, value)| match name.as_str() {
            "session" => repo.is_none_or(|repo| value.get("repo").str() == Some(repo)),
            "session.deleted" => value.get("id").str().is_some(),
            _ => false,
        })
    }
}

pub(crate) struct SessionFeed {
    stream: Arc<StoreStream>,
    inbox: Arc<Mutex<Batch>>,
    hwnd: HWND,
    pub timer: usize,
}

impl SessionFeed {
    pub fn start(cx: &Cx, operation: &str, args: Json) -> Option<Self> {
        if store::offline() {
            return None;
        }
        let hwnd = cx.hwnd()?;
        let timer = next_timer_id();
        let stream = StoreStream::new(operation, args).ok()?;
        // SAFETY: this feed owns its timer on the pane's window.
        if unsafe { SetTimer(Some(hwnd), timer, 200, None) } == 0 {
            return None;
        }
        let inbox = Arc::new(Mutex::new(Batch::default()));
        let feed = Self { stream: stream.clone(), inbox: inbox.clone(), hwnd, timer };
        let started = store::async_try_run(move || {
            let result = stream.read_with_open(
                &mut || inbox.lock().unwrap_or_else(|e| e.into_inner()).opened = true,
                &mut |name, data| {
                    if let Some(value) = Json::parse(data) {
                        inbox.lock().unwrap_or_else(|e| e.into_inner()).events.push((name.to_string(), value));
                    }
                },
            );
            inbox.lock().unwrap_or_else(|e| e.into_inner()).end = Some(result);
        }, |()| {});
        started.then_some(feed)
    }

    pub fn drain(&self) -> Batch {
        let batch = std::mem::take(&mut *self.inbox.lock().unwrap_or_else(|e| e.into_inner()));
        if let Some(Err(error)) = &batch.end {
            self.stream.report_failure(error);
        }
        batch
    }
}

impl Drop for SessionFeed {
    fn drop(&mut self) {
        self.stream.cancel();
        // SAFETY: the timer this feed set on the pane.
        let _ = unsafe { KillTimer(Some(self.hwnd), self.timer) };
    }
}
