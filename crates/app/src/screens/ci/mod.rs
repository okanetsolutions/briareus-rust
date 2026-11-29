//! Port of app/screen_ci.c: CI/CD history, the observed GitHub checks (or legacy statuses) of a window of days, as
//! figures (`ci_stats`) and pages of runs (`ci_runs`). The layout is in `view.rs` (app/screen_ci_view.c).
//!
//! The screen keeps the connection and device it was opened on; anywhere else it shows a notice and reads nothing. A
//! load pins a window that background polls and resumed reads keep, so browsed run pages stay put until an explicit
//! refresh or filter change starts a new one. Each channel backs off on failure through its own deadline.

pub(crate) mod internal;
mod view;

use super::{Cx, HeaderButton, HeaderInfo, Screen, ScreenFlags, ScreenKind, ScreenRef};
use crate::app;
use crate::dialogs::dialog_text;
use crate::doc::Doc;
use crate::store::{self, Request, RequestOptions, with_store};
use crate::theme::open_web_url;
use briareus_core::ci::{CI_DEFAULT_DAYS, ci_can_load_more, ci_cleared_days, ci_filtered, ci_page_parse, ci_query, ci_runs_query, ci_stats_parse};
use briareus_core::json::Json;
use briareus_core::stats::stats_retry_deadline;
use internal::*;
use std::sync::Arc;
use windows::Win32::Foundation::POINT;

pub(crate) use internal::CiScreen;

pub const KIND: ScreenKind = ScreenKind::Ci;

impl CiScreen {
    /// C `clear`.
    fn clear(&mut self) {
        self.reads = [None, None];
        self.stats = None;
        self.runs = None;
        self.offset = -1;
        self.truncated = false;
        self.capped = false;
        self.action_first = self.action_next;
    }

    /// C `done`.
    fn done(&mut self, cx: &Cx, req: Request) {
        let channel = usize::from(req.tag != 0);
        self.reads[channel] = None;
        if !self.shown || !self.current() {
            return;
        }
        if channel == 1 && !store::supports("ci_runs") {
            return;
        }
        let parsed = match (&req.result, req.ok) {
            (Some(result), true) if channel == 1 => ci_page_parse(result, self.requested_offset),
            (Some(result), true) => ci_stats_parse(result),
            _ => None,
        };
        match parsed {
            None => {
                self.errors[channel] = Some(req.error_or_unexpected());
                if self.failures[channel] < 6 {
                    self.failures[channel] += 1;
                }
                let retry_after = req.error.as_ref().map_or(-1.0, |e| e.retry_after);
                self.retry[channel] = stats_retry_deadline(self.now(), self.retry[channel], self.failures[channel], retry_after);
                // Never leave accessible figures behind a permission refusal.
                let status = req.error.as_ref().map_or(0, |e| e.status);
                if status == 401 || status == 403 || status == 404 {
                    if channel == 1 {
                        self.runs = None;
                        self.offset = -1;
                    } else {
                        self.stats = None;
                    }
                }
            }
            Some(parsed) => {
                self.errors[channel] = None;
                self.failures[channel] = 0;
                if channel == 0 {
                    self.stats = Some(parsed);
                } else {
                    if self.requested_offset == 0 {
                        self.runs = Some(Json::array());
                    }
                    let runs = self.runs.get_or_insert_with(Json::array);
                    for row in parsed.get("runs").items() {
                        runs.push(row.clone());
                    }
                    let count = runs.count();
                    self.offset = parsed.get("nextOffset").int_or(-1);
                    self.truncated = parsed.get("truncated").bool_is(true);
                    self.capped = count >= 1000 && self.offset >= 0;
                    if self.capped {
                        self.offset = -1;
                    }
                }
            }
        }
        self.action_first = self.action_next;
        cx.relayout();
    }

    /// C `read_channel`.
    fn read_channel(&mut self, cx: &Cx, channel: usize, offset: i32) {
        if self.reads[channel].is_some() || self.retry[channel] > self.now() {
            return;
        }
        if channel == 1 && !store::supports("ci_runs") {
            return;
        }
        let window = self.window.clone().unwrap_or_default();
        let args = if channel == 1 { ci_runs_query(&window, offset) } else { window };
        // A read of runs under way shows progress rather than the failure it retries.
        if channel == 1 {
            self.requested_offset = offset;
            self.errors[1] = None;
        }
        let done = cx.deliver(|s: &mut CiScreen, cx, req: Request| s.done(cx, req));
        let operation = if channel == 1 { "ci_runs" } else { "ci_stats" };
        let options = RequestOptions { tag: channel as i32, ..Default::default() };
        self.serials[channel] += 1;
        self.reads[channel] = Some(store::call_with(operation, args, 0, options, done));
    }

    /// C `ci_load`.
    pub(crate) fn load(&mut self, cx: &Cx, reset: bool) {
        if !self.shown || !with_store(|st| st.active) || !self.current() {
            return;
        }
        if !reset && (self.reads[0].is_some() || self.reads[1].is_some()) {
            return;
        }
        if reset {
            self.clear();
            self.window = None;
            self.errors = [None, None];
        }
        // A refresh starts a new window only when both channels can read it.
        let now = self.now();
        if self.retry[0] > now || self.retry[1] > now {
            return;
        }
        self.window = Some(ci_query(self.days, now * 1000.0, self.statuses, self.repo.as_deref(), self.branch.as_deref()));
        self.clear();
        self.read_channel(cx, 0, 0);
        self.read_channel(cx, 1, 0);
    }

    /// C `resume_missing`.
    fn resume_missing(&mut self, cx: &Cx) {
        if !self.shown || !with_store(|st| st.active) || !self.current() {
            return;
        }
        if self.window.is_none() {
            self.load(cx, false);
            return;
        }
        // A cancelled or failed first page stays missing; an empty successful page does not.
        // Resume within the pinned window, never restart or advance a loaded run snapshot.
        if self.stats.is_none() {
            self.read_channel(cx, 0, 0);
        }
        if self.runs.is_none() {
            self.read_channel(cx, 1, 0);
        }
    }
}

impl Screen for CiScreen {
    fn flags(&self) -> ScreenFlags {
        ScreenFlags { detachable: true, searchable: false, effective_visibility: true }
    }

    fn destroy(&mut self, cx: &Cx) {
        self.visible(cx, false);
        self.clear();
    }

    fn layout(&mut self, cx: &Cx, doc: &mut Doc) {
        view::layout(self, cx, doc);
    }

    fn header(&mut self, _cx: &Cx, info: &mut HeaderInfo) {
        info.title = "CI/CD".to_string();
        let repo = self.repo.as_deref().filter(|r| !r.is_empty()).unwrap_or("All accessible projects");
        info.subtitle = format!("{repo} \u{b7} last {} days", self.days);
        if self.current() {
            info.buttons.push(HeaderButton {
                glyph: '\u{E72C}',
                action: CI_REFRESH,
                enabled: true,
                tip: Some("Refresh CI history".to_string()),
                ..Default::default()
            });
        }
    }

    fn action(&mut self, cx: &Cx, action: i32, arg: isize, _pt: POINT) {
        if !self.current() {
            return;
        }
        match action {
            CI_REFRESH => {
                self.refresh(cx);
                return;
            }
            CI_MORE | CI_RETRY => {
                // Retry reads only the failed page of runs, never the figures, and within the existing deadline.
                let mut offset = self.retry_page();
                if action == CI_MORE {
                    offset = if ci_can_load_more(self.runs_failed(), self.offset) { self.offset } else { -1 };
                }
                if offset >= 0 && self.shown && with_store(|st| st.active) && self.window.is_some() && self.reads[0].is_none() {
                    self.read_channel(cx, 1, offset);
                }
                return;
            }
            CI_OPEN => {
                if !store::supports("ci_runs") || arg < self.action_first || arg >= self.action_next {
                    return;
                }
                let index = (arg - self.action_first) as usize;
                let url = self.runs.as_ref().and_then(|r| r.items().get(index)).and_then(|r| r.get("url").str().map(str::to_string));
                if let Some(url) = url {
                    open_web_url(&url);
                }
                return;
            }
            CI_DAYS => {
                if arg != 7 && arg != 30 && arg != 90 {
                    return;
                }
                self.days = arg as i32;
            }
            CI_KIND => self.statuses = arg != 0,
            CI_CLEAR => {
                if !ci_filtered(self.days, self.statuses, self.repo.as_deref(), self.branch.as_deref()) {
                    return;
                }
                self.days = ci_cleared_days(self.days);
                self.statuses = false;
                self.repo = None;
                self.branch = None;
            }
            CI_REPO | CI_BRANCH => {
                let label = if action == CI_REPO {
                    "Repository owner/name (empty for all accessible projects)"
                } else {
                    "Exact branch (empty for all)"
                };
                let current = if action == CI_REPO { self.repo.clone() } else { self.branch.clone() };
                let Some(text) = dialog_text(app::dialog_owner(), "CI/CD filter", label, "Apply", Some(current.as_deref().unwrap_or("")))
                else {
                    return;
                };
                let trimmed = Some(text.trim().to_string());
                if action == CI_REPO {
                    self.repo = trimmed;
                } else {
                    self.branch = trimmed;
                }
                if !self.current() {
                    return;
                }
            }
            _ => return,
        }
        self.load(cx, true);
        cx.relayout();
        cx.header_changed();
    }

    fn visible(&mut self, cx: &Cx, shown: bool) {
        self.shown = shown;
        if shown && self.current() {
            match cx.pane() {
                Some(pane) => self.poller.start(&pane, CI_POLL, 60000),
                None => self.poller.running = true,
            }
            self.resume_missing(cx);
        } else {
            self.poller.stop();
            self.reads = [None, None];
            if !self.current() {
                self.clear();
            }
        }
    }

    fn timer(&mut self, cx: &Cx, id: usize) {
        if !self.current() {
            self.visible(cx, false);
            cx.relayout();
            return;
        }
        if !store::supports("ci_runs") {
            self.reads[1] = None;
            self.runs = None;
            self.offset = -1;
        }
        if self.poller.fired(id) {
            // Keep the browsed run snapshot and its pinned window until an explicit refresh.
            if self.window.is_some() {
                self.read_channel(cx, 0, 0);
            }
            self.resume_missing(cx);
            self.poller.finished(false, -1.0);
        }
    }

    fn refresh(&mut self, cx: &Cx) {
        self.load(cx, false);
        cx.relayout();
    }

    fn activated(&mut self, cx: &Cx, active: bool) {
        if active {
            self.resume_missing(cx);
        }
    }
}

/// C `ci_screen_new`: CI/CD history on the current connection and device.
pub fn new() -> ScreenRef {
    let (client, device) = with_store(|st| (st.client.clone(), st.device.clone()));
    let pointer = client.as_ref().map_or(std::ptr::null(), Arc::as_ptr);
    let id = format!("ci-history:{pointer:p}:{}", device.to_json().serialize(true));
    let screen = CiScreen { client, device, days: CI_DEFAULT_DAYS, offset: -1, ..Default::default() };
    ScreenRef::new(Some(&id), screen)
}
