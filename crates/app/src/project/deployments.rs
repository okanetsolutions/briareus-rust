//! A project's GitHub deployment settings, plan and history.

use crate::doc::{ButtonStyle, Doc};
use crate::project::{ProjectTab, TabHost, relayout};
use crate::screens::Cx;
use crate::store::{self, Request, Slot};
use crate::theme::{DT_WORDBREAK, FontId, open_web_url, px, theme};
use crate::{app, dialogs};
use briareus_core::board::safe_web_url;
use briareus_core::deployments::{Attempt, Config, HistoryEntry, Plan, Settings};
use briareus_core::json::Json;
use windows::Win32::Foundation::POINT;

const EDIT: i32 = 0;
const FIELD: i32 = 1;
const CHECKS: i32 = 2;
const SAVE: i32 = 3;
const CANCEL: i32 = 4;
const PLAN: i32 = 5;
const DISPATCH: i32 = 6;
const ACKNOWLEDGE: i32 = 7;
const ACTIONS_LINK: i32 = 8;
const HISTORY_LINK: i32 = 9;
const FIELDS: [&str; 6] = ["Environment", "Workflow file", "Workflow ref", "Source ref", "Revision input", "Health URL"];

pub fn offered() -> bool {
    admin_route("deployments") || admin_route("deployment_config")
}

fn admin_route(operation: &str) -> bool {
    store::with_store(|s| s.device.permission == "admin") && store::supports(operation)
}

pub struct ProjectDeployments {
    repo: String,
    host: TabHost<Self>,
    base: i32,
    opened: bool,
    settings: Option<Settings>,
    history: Vec<HistoryEntry>,
    req_settings: Slot,
    req_history: Slot,
    req_write: Slot,
    settings_error: Option<String>,
    history_error: Option<String>,
    write_error: Option<String>,
    draft: Option<Config>,
    plan: Option<Plan>,
}

impl ProjectDeployments {
    pub fn new(repo: &str, host: TabHost<Self>, base: i32) -> Self {
        Self {
            repo: repo.into(), host, base, opened: false, settings: None, history: Vec::new(),
            req_settings: None, req_history: None, req_write: None, settings_error: None,
            history_error: None, write_error: None, draft: None, plan: None,
        }
    }

    fn args(&self) -> Json {
        let mut args = Json::object();
        args.set("repo", self.repo.as_str());
        args
    }

    fn load(&mut self, cx: &Cx) {
        if admin_route("deployment_config") {
            self.settings_error = None;
            self.req_settings = Some(store::call("deployment_config", self.args(), 0, self.host.deliver(cx, |tab, cx, req: Request| {
                tab.req_settings = None;
                if let Some(result) = req.result {
                    tab.settings = Some(Settings::parse(&result));
                } else {
                    store::request_error_into(&mut tab.settings_error, &req);
                }
                relayout(cx);
            })));
        }
        self.load_history(cx);
    }

    fn load_history(&mut self, cx: &Cx) {
        if !admin_route("deployments") {
            return;
        }
        let read_settings = !admin_route("deployment_config");
        self.history_error = None;
        self.req_history = Some(store::call("deployments", self.args(), 0, self.host.deliver(cx, move |tab, cx, req: Request| {
            tab.req_history = None;
            if let Some(result) = req.result {
                tab.history = HistoryEntry::parse_list(&result);
                if read_settings {
                    tab.settings = Some(Settings::parse(&result));
                }
            } else {
                store::request_error_into(&mut tab.history_error, &req);
            }
            relayout(cx);
        })));
    }

    fn needs_acknowledgment(&self) -> bool {
        self.settings.as_ref().and_then(|s| s.attempt.as_ref()).is_some_and(|a| !a.acknowledged)
    }

    fn ready(&self) -> bool {
        self.settings.is_some() && self.req_settings.is_none() && self.req_write.is_none() && self.settings_error.is_none()
            && (admin_route("deployment_config") || (self.req_history.is_none() && self.history_error.is_none()))
    }

    fn plan_allowed(&self) -> bool {
        self.ready() && self.draft.is_none() && !self.needs_acknowledgment()
            && self.settings.as_ref().is_some_and(|s| s.config.is_some())
            && admin_route("plan_deployment") && admin_route("dispatch_deployment")
    }

    fn write(&mut self, cx: &Cx, operation: &str, args: Json, action: i32) {
        self.write_error = None;
        self.req_write = Some(store::call(operation, args, 0, self.host.deliver(cx, move |tab, cx, req: Request| {
            tab.req_write = None;
            if let Some(result) = req.result.as_ref() {
                match action {
                    PLAN => {
                        tab.plan = Plan::parse(result);
                        if tab.plan.is_none() {
                            tab.write_error = Some(req.error_or_unexpected());
                        }
                    }
                    SAVE => {
                        if let Some(config) = Config::parse(result) {
                            tab.settings.get_or_insert_with(Settings::default).config = Some(config);
                            tab.draft = None;
                            tab.load_history(cx);
                        } else {
                            tab.write_error = Some(req.error_or_unexpected());
                            tab.load(cx);
                        }
                    }
                    ACKNOWLEDGE => tab.settings = Some(Settings::parse(result)),
                    DISPATCH => {
                        if let Some(attempt) = Attempt::parse(result) {
                            tab.settings.get_or_insert_with(Settings::default).attempt = Some(attempt);
                            tab.load_history(cx);
                        } else {
                            tab.write_error = Some(req.error_or_unexpected());
                            tab.load(cx);
                        }
                    }
                    _ => {}
                }
            } else if action == PLAN {
                store::request_error_into(&mut tab.write_error, &req);
            } else {
                store::request_write_error_into(&mut tab.write_error, &req);
                if action == DISPATCH {
                    // Even a refusal can have recorded an attempt that needs acknowledgment.
                    tab.load(cx);
                }
            }
            relayout(cx);
        })));
        relayout(cx);
    }

    fn dispatch(&mut self, cx: &Cx) {
        if !self.plan_allowed() {
            return;
        }
        let Some(plan) = self.plan.take() else { return };
        if plan.config.require_checks && !plan.checks_passed {
            self.plan = Some(plan);
            return;
        }
        let confirm = app::confirm("Dispatch GitHub deployment?", &self.plan_summary(&plan), Some("Dispatch"), true);
        if confirm && cx.screen().is_live() && self.plan_allowed() {
            let mut args = self.args();
            args.set("planId", plan.id);
            self.write(cx, "dispatch_deployment", args, DISPATCH);
        }
        relayout(cx);
    }

    fn plan_summary(&self, plan: &Plan) -> String {
        format!(
            "{}\nEnvironment: {}\nWorkflow: {} ({})\nSource: {}\nCommit ({}): {}\nChecks: {}",
            self.repo, plan.config.environment, plan.config.workflow, plan.config.workflow_ref, plan.config.source_ref,
            plan.config.revision_input, plan.sha,
            if plan.checks_passed { "passed" } else if plan.config.require_checks { "not green (required)" } else { "not green (optional)" },
        )
    }
}

impl ProjectTab for ProjectDeployments {
    fn open(&mut self, cx: &Cx) {
        if !self.opened && offered() {
            self.opened = true;
            self.load(cx);
        }
    }

    fn refresh(&mut self, cx: &Cx) {
        if offered() && self.req_write.is_none() {
            self.plan = None;
            self.load(cx);
            relayout(cx);
        }
    }

    fn layout(&mut self, _cx: &Cx, doc: &mut Doc, w: i32) {
        if !offered() {
            return;
        }
        for error in [&self.settings_error, &self.write_error].into_iter().flatten() {
            doc.notice(0, w, error);
        }
        if self.req_write.is_some() {
            doc.loading(0, w, Some("Deployment request in progress…"));
        }
        doc.section(0, w, "Configuration");
        let config = self.settings.as_ref().and_then(|s| s.config.as_ref());
        if let Some(c) = self.draft.as_ref().or(config) {
            for (i, (label, value)) in FIELDS.iter().zip([
                &c.environment, &c.workflow, &c.workflow_ref, &c.source_ref, &c.revision_input, &c.health_url,
            ]).enumerate() {
                if self.draft.is_some() && admin_route("configure_deployments") {
                    doc.button(0, w, &format!("{label}: {value}"), ButtonStyle::Bordered, self.base + FIELD, i as isize, self.ready());
                } else {
                    doc.labeled(0, w, label, value, theme().ink);
                }
            }
            let checks = if c.require_checks { "Required" } else { "Optional" };
            if self.draft.is_some() && admin_route("configure_deployments") {
                doc.button(0, w, &format!("Passing checks: {checks}"), ButtonStyle::Bordered, self.base + CHECKS, 0, self.ready());
                doc.space(px(8));
                doc.button(0, 0, "Save configuration", ButtonStyle::Prominent, self.base + SAVE, 0, self.ready() && !self.needs_acknowledgment());
                doc.button(0, 0, "Discard changes", ButtonStyle::Plain, self.base + CANCEL, 0, self.req_write.is_none());
            } else {
                doc.labeled(0, w, "Passing checks", checks, theme().ink);
            }
        } else if self.settings.is_some() {
            doc.empty_state(0, w, '\u{E7B8}', "No deployment workflow configured.", None);
        } else if self.req_settings.is_some() || self.req_history.is_some() {
            doc.loading(0, w, None);
        }
        if self.draft.is_none() && admin_route("configure_deployments") {
            doc.button(0, 0, "Edit configuration", ButtonStyle::Bordered, self.base + EDIT, 0, self.ready() && !self.needs_acknowledgment());
        }

        doc.section(0, w, "Last attempt");
        if let Some(attempt) = self.settings.as_ref().and_then(|s| s.attempt.as_ref()) {
            let row = format!("{} · {} · {} · {}", attempt.environment, attempt.state, attempt.sha, attempt.at);
            doc.text(0, w, &row, FontId::Callout, theme().ink, DT_WORDBREAK);
            if safe_web_url(&attempt.url) {
                doc.button(0, 0, "View GitHub Actions", ButtonStyle::Plain, self.base + ACTIONS_LINK, 0, true);
            }
            if !attempt.acknowledged && admin_route("acknowledge_deployment") {
                doc.button(0, 0, "Acknowledge", ButtonStyle::Bordered, self.base + ACKNOWLEDGE, 0, self.ready() && self.draft.is_none());
            }
        } else if self.settings.is_some() {
            doc.empty_state(0, w, '\u{E7B8}', "No deployment has been requested.", None);
        }
        if admin_route("plan_deployment") && admin_route("dispatch_deployment") {
            doc.button(0, 0, "Plan deploy", ButtonStyle::Prominent, self.base + PLAN, 0, self.plan_allowed());
        }
        if let Some(plan) = self.plan.as_ref() {
            doc.section(0, w, "Deployment plan");
            doc.text(0, w, &self.plan_summary(plan), FontId::Callout, theme().ink, DT_WORDBREAK);
            if admin_route("dispatch_deployment") {
                doc.button(0, 0, "Review and dispatch", ButtonStyle::Prominent, self.base + DISPATCH, 0,
                    self.plan_allowed() && (plan.checks_passed || !plan.config.require_checks));
            }
        }

        if admin_route("deployments") {
            doc.section(0, w, "History");
            if let Some(error) = &self.history_error {
                doc.notice(0, w, error);
            } else if self.req_history.is_some() {
                doc.loading(0, w, None);
            } else if self.history.is_empty() {
                doc.empty_state(0, w, '\u{E7B8}', "No GitHub deployments found.", None);
            }
            for (index, row) in self.history.iter().enumerate() {
                let text = format!("{} · {} · {} · {}", row.environment, row.state, row.sha, row.at);
                doc.text(0, w, &text, FontId::Callout, theme().ink, DT_WORDBREAK);
                if safe_web_url(&row.log_url) {
                    doc.button(0, 0, "View log", ButtonStyle::Plain, self.base + HISTORY_LINK, index as isize, true);
                }
            }
        }
    }

    fn action(&mut self, cx: &Cx, action: i32, arg: isize, _pt: POINT) -> bool {
        match action - self.base {
            EDIT if self.ready() && !self.needs_acknowledgment() && admin_route("configure_deployments") => {
                self.plan = None;
                self.draft = Some(self.settings.as_ref().and_then(|s| s.config.clone()).unwrap_or_default());
            }
            FIELD if self.ready() && admin_route("configure_deployments") => {
                let Some(draft) = self.draft.as_mut() else { return true };
                let fields = [
                    &mut draft.environment, &mut draft.workflow, &mut draft.workflow_ref,
                    &mut draft.source_ref, &mut draft.revision_input, &mut draft.health_url,
                ];
                if let (Some(field), Some(label)) = (fields.into_iter().nth(arg as usize), FIELDS.get(arg as usize))
                    && let Some(value) = dialogs::dialog_text(cx.hwnd().unwrap_or_default(), "Deployment configuration", label, "Set", Some(field))
                {
                    *field = value.trim().to_string();
                }
            }
            CHECKS if self.ready() && admin_route("configure_deployments") => {
                if let Some(draft) = self.draft.as_mut() {
                    draft.require_checks = !draft.require_checks;
                }
            }
            CANCEL if self.req_write.is_none() => {
                self.draft = None;
                self.write_error = None;
            }
            SAVE if self.ready() && !self.needs_acknowledgment() && admin_route("configure_deployments") => {
                if let Some(draft) = self.draft.as_ref() {
                    let mut args = draft.body();
                    if Config::parse(&args).is_none() {
                        self.write_error = Some("Fill in each configuration field except the optional health URL.".into());
                    } else {
                        args.set("repo", self.repo.as_str());
                        self.write(cx, "configure_deployments", args, SAVE);
                    }
                }
            }
            PLAN if self.plan_allowed() => {
                self.plan = None;
                self.write(cx, "plan_deployment", self.args(), PLAN);
            }
            DISPATCH => self.dispatch(cx),
            ACKNOWLEDGE if self.ready() && self.draft.is_none() && self.needs_acknowledgment() && admin_route("acknowledge_deployment") => {
                self.write(cx, "acknowledge_deployment", self.args(), ACKNOWLEDGE);
            }
            ACTIONS_LINK if offered() => {
                if let Some(a) = self.settings.as_ref().and_then(|s| s.attempt.as_ref()).filter(|a| safe_web_url(&a.url)) {
                    open_web_url(&a.url);
                }
            }
            HISTORY_LINK if admin_route("deployments") => {
                if let Some(row) = self.history.get(arg as usize).filter(|r| safe_web_url(&r.log_url)) {
                    open_web_url(&row.log_url);
                }
            }
            EDIT | FIELD | CHECKS | SAVE | CANCEL | PLAN | ACKNOWLEDGE | ACTIONS_LINK | HISTORY_LINK => {}
            _ => return false,
        }
        relayout(cx);
        true
    }

    fn can_leave(&mut self, _cx: &Cx) -> bool {
        self.req_write.is_none()
    }
}
