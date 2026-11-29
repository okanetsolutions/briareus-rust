//! Port of app/screen_security.c: the Security screen's reads. The projects, each project's open pull requests, then
//! each pull request's code review rounds and outcome, one request at a time while the screen shows. Its page is
//! `view.rs`; its state is `internal.rs`.

pub(crate) mod internal;
mod view;

use super::{Cx, HeaderButton, HeaderInfo, Screen, ScreenFlags, ScreenKind, ScreenRef};
use crate::doc::Doc;
use crate::store::{self, Request, with_store};
use briareus_core::board::pull_summaries_parse;
use briareus_core::json::Json;
use briareus_core::models::{Project, projects_parse};
use briareus_core::review_outcome::{ReviewOutcomeSource, review_outcome_parse, review_outcome_state};
use internal::{SECURITY_OPEN, SECURITY_PULL_LIMIT, SECURITY_REFRESH, SecurityPull, SecurityScreen};
use windows::Win32::Foundation::POINT;

pub use internal::security_supported;

pub const KIND: ScreenKind = ScreenKind::Security;

/// C `security_screen_new`: the screen keeps the connection and token it was opened on.
pub fn new() -> ScreenRef {
    let (client, device) = with_store(|s| (s.client.clone(), s.device.clone()));
    let pointer = client.as_ref().map_or(std::ptr::null(), std::sync::Arc::as_ptr);
    let id = format!("security:{pointer:p}:{}", device.to_json().serialize(true));
    let screen = SecurityScreen {
        client,
        device,
        projects: Vec::new(),
        next_project: 0,
        pulls: Vec::new(),
        next_pull: 0,
        read: None,
        error: None,
        skipped: None,
        shown: false,
        started: false,
        capped: false,
        fresh: false,
        generation: 0,
    };
    ScreenRef::new(Some(&id), screen)
}

// TODO(wave3): screens::pulls (`pull_code_reviews_screen_new`, the pull request on its Code reviews tab).
fn pull_code_reviews_screen_new(project: &Project, number: i32) -> ScreenRef {
    super::placeholder(ScreenKind::Pulls, Some(&format!("pull:{}#{number}", project.repo)))
}

impl SecurityScreen {
    /// C `clear`.
    fn clear(&mut self) {
        self.read = None;
        self.pulls.clear();
        self.next_pull = 0;
        self.projects.clear();
        self.next_project = 0;
        self.error = None;
        self.skipped = None;
        self.started = false;
        self.capped = false;
        self.generation = self.generation.wrapping_add(1);
    }

    /// C `outcome_done`.
    fn outcome_done(&mut self, cx: &Cx, req: Request) {
        if !self.current() || self.next_pull >= self.pulls.len() {
            return;
        }
        let p = &mut self.pulls[self.next_pull];
        self.next_pull += 1;
        p.read = true;
        let state = match (&req.result, req.ok) {
            (Some(result), true) => review_outcome_state(result, ReviewOutcomeSource::FromRead, None),
            _ => None,
        };
        p.outcome = state.as_ref().and_then(review_outcome_parse);
        if !req.ok {
            p.error = Some(req.error_or_unexpected());
        }
        self.step(cx);
        cx.relayout();
    }

    /// C `add_pulls`.
    fn add_pulls(&mut self, project: &Project, rows: &Json) {
        for pull in pull_summaries_parse(rows) {
            if self.pulls.len() >= SECURITY_PULL_LIMIT {
                self.capped = true;
                break;
            }
            self.pulls.push(SecurityPull {
                project: project.clone(),
                number: pull.number,
                title: pull.title,
                read: false,
                outcome: None,
                error: None,
            });
        }
    }

    /// C `pulls_done`.
    fn pulls_done(&mut self, cx: &Cx, req: Request) {
        if !self.current() || self.next_project >= self.projects.len() {
            return;
        }
        let project = self.projects[self.next_project].clone();
        self.next_project += 1;
        match req.result.as_ref().map(|r| r.get("pulls")).filter(|rows| req.ok && rows.is_array()) {
            Some(rows) => self.add_pulls(&project, rows),
            None => {
                self.skipped = Some(match self.skipped.take() {
                    Some(skipped) => format!("{skipped}, {}", project.repo),
                    None => project.repo.clone(),
                });
            }
        }
        self.step(cx);
        cx.relayout();
    }

    /// C `projects_done`.
    fn projects_done(&mut self, cx: &Cx, req: Request) {
        if !self.current() {
            return;
        }
        match req.result.as_ref().filter(|_| req.ok).and_then(projects_parse) {
            Some(projects) => self.projects = projects,
            None => self.error = Some(req.error_or_unexpected()),
        }
        self.step(cx);
        cx.relayout();
    }

    /// C `step`: the next read the scan owes, while the screen shows: a project's pull requests first, then each one's
    /// outcome.
    fn step(&mut self, cx: &Cx) {
        if !self.shown || self.read.is_some() || self.error.is_some() || !with_store(|s| s.active) || !self.current() {
            return;
        }
        if !self.started {
            self.started = true;
            self.read = Some(store::call(
                "projects",
                Json::object(),
                0,
                cx.deliver(|s: &mut SecurityScreen, cx, req: Request| {
                    s.read = None;
                    s.projects_done(cx, req);
                }),
            ));
            return;
        }
        let mut args = Json::object();
        if self.next_project < self.projects.len() && !self.capped {
            args.set_str("repo", Some(&self.projects[self.next_project].repo));
            if self.fresh {
                args.set_str("fresh", Some("1"));
            }
            self.read = Some(store::call(
                "pulls",
                args,
                0,
                cx.deliver(|s: &mut SecurityScreen, cx, req: Request| {
                    s.read = None;
                    s.pulls_done(cx, req);
                }),
            ));
            return;
        }
        self.next_project = self.projects.len();
        if let Some(p) = self.pulls.get(self.next_pull) {
            args.set_str("repo", Some(&p.project.repo));
            args.set_num("pr", f64::from(p.number));
            self.read = Some(store::call(
                "code_review_rounds",
                args,
                0,
                cx.deliver(|s: &mut SecurityScreen, cx, req: Request| {
                    s.read = None;
                    s.outcome_done(cx, req);
                }),
            ));
        }
    }
}

impl Screen for SecurityScreen {
    fn flags(&self) -> ScreenFlags {
        ScreenFlags { detachable: true, effective_visibility: true, ..Default::default() }
    }
    fn destroy(&mut self, _cx: &Cx) {
        self.clear();
    }
    fn layout(&mut self, cx: &Cx, doc: &mut Doc) {
        view::layout(self, cx, doc);
    }
    fn header(&mut self, _cx: &Cx, info: &mut HeaderInfo) {
        info.title = "Security".to_string();
        info.subtitle = "Security review of open pull requests across your projects".to_string();
        if self.current() {
            info.buttons.push(HeaderButton {
                glyph: '\u{E72C}',
                action: SECURITY_REFRESH,
                enabled: true,
                tip: Some("Read every pull request again".to_string()),
                ..Default::default()
            });
        }
    }
    fn action(&mut self, cx: &Cx, action: i32, arg: isize, _pt: POINT) {
        if !self.current() {
            return;
        }
        if action == SECURITY_REFRESH {
            self.refresh(cx);
            return;
        }
        let index = (arg & 0xFFFF) as usize;
        if action != SECURITY_OPEN || (arg >> 16) as u32 != (self.generation & 0xFFFF) || index >= self.pulls.len() {
            return;
        }
        let p = &self.pulls[index];
        crate::app::push_from(cx.screen(), pull_code_reviews_screen_new(&p.project, p.number));
    }
    fn visible(&mut self, cx: &Cx, shown: bool) {
        self.shown = shown;
        if !self.current() {
            self.read = None;
            return;
        }
        if shown {
            self.step(cx);
        } else {
            // The request's index is not advanced, so showing again reads it again.
            self.read = None;
        }
    }
    fn refresh(&mut self, cx: &Cx) {
        self.clear();
        self.fresh = true;
        self.step(cx);
        cx.relayout();
    }
    fn activated(&mut self, cx: &Cx, active: bool) {
        if active {
            self.visible(cx, true);
        }
    }
}
