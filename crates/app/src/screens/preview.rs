//! The preview record behind the conversation's Preview button.

use crate::store::{Request, Slot};
use briareus_core::json::Json;
use briareus_core::preview::preview_url;

#[derive(Default)]
pub(crate) struct Preview {
    pub(crate) request: Slot,
    pub(crate) url: Option<String>,
}

impl Preview {
    pub(crate) fn done(&mut self, req: Request) {
        self.request = None;
        self.url = req.result.as_ref().and_then(preview_url).map(str::to_string);
    }

    pub(crate) fn open(&self) {
        if crate::store::supports("sessionsPreview") && let Some(url) = &self.url {
            crate::theme::open_web_url(url);
        }
    }
}

pub(crate) fn session_args(id: &str) -> Json {
    let mut args = Json::object();
    args.set_str("id", Some(id));
    args
}
