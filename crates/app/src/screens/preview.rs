//! The preview record shown by the Run tabs and the conversation.

use crate::doc::Doc;
use crate::store::{Request, Slot};
use crate::theme::{DT_END_ELLIPSIS, DT_SINGLELINE, FontId, px, theme};
use briareus_core::json::Json;
use briareus_core::preview::preview_url;

#[derive(Default)]
pub(crate) struct Preview {
    pub(crate) request: Slot,
    pub(crate) url: Option<String>,
    pub(crate) status: Option<String>,
}

impl Preview {
    pub(crate) fn done(&mut self, req: Request) {
        self.request = None;
        self.url = req.result.as_ref().and_then(preview_url).map(str::to_string);
        self.status = if req.ok {
            self.url.is_none().then(|| "Preview unavailable".to_string())
        } else {
            Some(req.error_text())
        };
    }

    pub(crate) fn open(&self) {
        if crate::store::supports("sessionsPreview") && let Some(url) = &self.url {
            crate::theme::open_web_url(url);
        }
    }

    pub(crate) fn layout(&self, doc: &mut Doc, x: i32, w: i32, action: i32) {
        if let Some(url) = &self.url {
            let i = doc.text(x, w, &format!("Preview · {url}"), FontId::Footnote, theme().accent, DT_SINGLELINE | DT_END_ELLIPSIS);
            doc.items[i].action = action;
            doc.items[i].tip = Some(url.clone());
            doc.items[i].hand = true;
        } else if let Some(status) = &self.status {
            doc.text(x, w, status, FontId::Footnote, theme().muted, DT_SINGLELINE | DT_END_ELLIPSIS);
        } else {
            return;
        }
        doc.space(px(6));
    }
}

pub(crate) fn session_args(id: &str) -> Json {
    let mut args = Json::object();
    args.set_str("id", Some(id));
    args
}
