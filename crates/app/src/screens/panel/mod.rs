//! Port of app/screen_panel.c: the 272px column on the right of a conversation (the dashboard's `#pr-panel`), with the
//! session's pull request, its commits and reviews (pull.rs), and the session's context usage (usage.rs).

mod internal;
mod pull;
mod usage;

pub use internal::PanelScreen;
pub use usage::wanted;

use super::{Cx, HeaderInfo, Screen, ScreenKind, ScreenRef};
use crate::app;
use crate::dialogs;
use crate::doc::Doc;
use crate::store::{self, Request, RequestOptions};
use crate::theme::{open_web_url, px};
use briareus_core::json::Json;
use briareus_core::models::{Project, Session};
use briareus_core::strutil;
use internal::*;
use windows::Win32::Foundation::POINT;

pub const KIND: ScreenKind = ScreenKind::Panel;

impl PanelScreen {
    fn save(&self) {
        if self.pr.is_null() {
            return;
        }
        let key = format!("pull:{}#{}", self.project.repo, self.number);
        let mut saved = Json::object();
        saved.set("pr", self.pr.clone());
        saved.set("row", Json::Null);
        if let Some(old) = cache_value(&key)
            && !old.get("row").is_null()
        {
            saved.set("row", old.get("row").clone());
        }
        cache_store(&key, &saved);
    }

    fn finish(&mut self, cx: &Cx) {
        if store::is_pending(&self.req_pull) {
            return;
        }
        self.save();
        self.poller.finished(self.error.is_some(), -1.0);
        cx.relayout();
    }

    fn pull_done(&mut self, cx: &Cx, req: Request) {
        if !req.ok {
            store::request_error_into(&mut self.error, &req);
            self.finish(cx);
            return;
        }
        self.pr = req.result.as_ref().map_or(Json::Null, |r| r.get("pr").clone());
        self.error = None;
        self.finish(cx);
    }

    fn load(&mut self, cx: &Cx) {
        if self.number == 0 {
            self.poller.finished(false, -1.0);
            return;
        }
        if self.pr.is_null() {
            let key = format!("pull:{}#{}", self.project.repo, self.number);
            if let Some(saved) = cache_value(&key) {
                self.pr = saved.get("pr").clone();
                cx.relayout();
            }
        }
        if store::is_pending(&self.req_pull) {
            return;
        }
        let mut args = Json::object();
        args.set("repo", self.project.repo.as_str());
        args.set_num("pr", self.number as f64);
        let options = RequestOptions { tag: TAG_PULL, ..Default::default() };
        let done = cx.deliver(|s: &mut PanelScreen, cx, req: Request| s.pull_done(cx, req));
        self.req_pull = Some(store::call_with("pull", args, 0, options, done));
    }

    /// The pull request the panel shows, or none; a session that links one later gets its sections then.
    fn set_pull(&mut self, repo: Option<&str>, number: i32) {
        let number = if repo.is_none() || !store::supports("pull") { 0 } else { number };
        if number == self.number {
            return;
        }
        self.req_pull = None;
        self.project = Project { repo: repo.unwrap_or("").to_string(), ..Default::default() };
        self.number = number;
        self.pr = Json::Null;
        self.error = None;
    }

    fn session_op(&self, operation: &str, extra: Option<Json>) {
        crate::screens::conversation::conversation_session_op(self.session.id(), operation, extra);
    }
}

impl Screen for PanelScreen {
    fn destroy(&mut self, _cx: &Cx) {
        self.req_pull = None;
        self.poller.stop();
    }
    fn layout(&mut self, _cx: &Cx, doc: &mut Doc) {
        let w = doc.width;
        doc.space(px(14));
        let pr = self.number != 0 && store::supports("pull");
        if pr {
            pull::pr_layout(self, doc, w);
        }
        usage::usage_layout(self, doc, w, pr);
        doc.space(px(14));
    }
    fn header(&mut self, _cx: &Cx, _info: &mut HeaderInfo) {}
    fn action(&mut self, cx: &Cx, action: i32, arg: isize, _pt: POINT) {
        match action {
            ACT_OPEN_PR => open_web_url(self.pr.get("url").str_or("")),
            ACT_VIEW_PR => app::push_detail(crate::screens::pulls::pull_detail_new(&self.project, self.number, None, None)),
            ACT_COMMITS => {
                self.commits_open = !self.commits_open;
                cx.relayout();
            }
            ACT_COMMIT_URL => {
                let commit = self.pr.get("commitList").at(arg.max(0) as usize);
                open_web_url(commit.get("url").str_or(""));
            }
            ACT_AUTO_COMPACT => {
                let mut extra = Json::object();
                extra.set_bool("autoCompact", !self.session.raw.get("autoCompact").bool_is(true));
                self.session_op("rename", Some(extra));
            }
            ACT_INSTRUCTIONS => {
                let current = self.session.raw.get("compactInstructions").str_or("").to_string();
                let label = "What every compaction of this session must keep (empty clears them):";
                let Some(text) = dialogs::dialog_text(app::dialog_owner(), "Compaction instructions", label, "Save", Some(&current))
                else {
                    return;
                };
                let trimmed = strutil::trim(&text);
                if trimmed != current {
                    let mut extra = Json::object();
                    extra.set("compactInstructions", trimmed);
                    self.session_op("rename", Some(extra));
                }
            }
            ACT_COMPACT => {
                let message = "Summarizes the conversation to free context. This uses the provider and may incur usage.";
                if app::confirm("Compact this conversation?", message, Some("Compact"), false) {
                    self.session_op("compact", None);
                }
            }
            ACT_CLEAR => {
                let message = "Hides the transcript so far from this chat. Nothing is deleted and the agent's context is unchanged.";
                if app::confirm("Clear the transcript?", message, Some("Clear"), false) {
                    self.session_op("clear", None);
                }
            }
            _ => {}
        }
    }
    fn timer(&mut self, cx: &Cx, id: usize) {
        if self.poller.fired(id) {
            self.load(cx);
        }
    }
    fn visible(&mut self, cx: &Cx, shown: bool) {
        if shown {
            if let Some(pane) = cx.pane() {
                self.poller.start(&pane, TIMER_POLL, 30000);
            }
        } else {
            self.poller.stop();
            self.req_pull = None;
        }
    }
    fn refresh(&mut self, cx: &Cx) {
        self.req_pull = None;
        self.load(cx);
    }
}

fn panel_id(session: &Session) -> String {
    format!("panel:{}", session.id())
}

/// The panel of `session` (C `session_panel_screen_new`).
pub fn new(session: &Session) -> ScreenRef {
    let mut s = PanelScreen {
        session: session.clone(),
        project: Project { repo: session.repo().unwrap_or("").to_string(), ..Default::default() },
        number: 0,
        pr: Json::Null,
        error: None,
        req_pull: None,
        poller: Default::default(),
        commits_open: false,
    };
    s.set_pull(session.repo(), session.pull_number());
    ScreenRef::new(Some(&panel_id(session)), s)
}

/// The open panel takes the latest record of its session (C `session_panel_update`): a pull request linked since is
/// read at once.
pub fn update(session: &Session) {
    let Some(root) = app::panel_pane().and_then(|p| p.root()) else { return };
    if !root.has_id(&panel_id(session)) {
        return;
    }
    root.with_as(|s: &mut PanelScreen, cx| {
        s.session = session.clone();
        let before = s.number;
        s.set_pull(session.repo(), session.pull_number());
        if s.number != 0 && s.number != before {
            s.load(cx);
        }
        cx.relayout();
    });
}
