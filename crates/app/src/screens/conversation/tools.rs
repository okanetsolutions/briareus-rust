//! Session tool controls at the end of the conversation and their inline results.

use super::{ConversationScreen, Cx};
use crate::doc::{ButtonSpec, ButtonStyle, Doc};
use crate::theme::{DT_WORDBREAK, FontId, format_cost, open_web_url, px, theme};
use crate::{app, attach_list, dialogs, store};
use briareus_core::json::Json;
use briareus_core::models::{Session, Transcript};
use briareus_core::session_tools::{Alarm, AlarmSchedule, PublishedFile, RecoveryReport, SideAnswer, TaskHistory, alarms_parse};

pub(crate) const ACT_BTW: i32 = 1200;
pub(crate) const ACT_ALARMS: i32 = 1201;
pub(crate) const ACT_ALARM_ONCE: i32 = 1202;
pub(crate) const ACT_ALARM_DAILY: i32 = 1203;
pub(crate) const ACT_CANCEL_ALARM: i32 = 1204;
pub(crate) const ACT_RECOVERY: i32 = 1205;
pub(crate) const ACT_RESUME: i32 = 1206;
pub(crate) const ACT_PUBLISH_FILE: i32 = 1207;
pub(crate) const ACT_TASK_HISTORY: i32 = 1208;
pub(crate) const ACT_OPEN_PUBLISHED_FILE: i32 = 1209;

const TOOLS: &[(i32, &str)] = &[
    (ACT_BTW, "Ask /btw…"),
    (ACT_ALARMS, "Alarms"),
    (ACT_RECOVERY, "Inspect recovery"),
    (ACT_PUBLISH_FILE, "Publish file…"),
    (ACT_TASK_HISTORY, "Task history"),
];

enum Details {
    Alarms(Vec<Alarm>),
    Recovery(RecoveryReport),
    Resumed,
    Published(PublishedFile),
    Task(TaskHistory),
}

#[derive(Default)]
pub(super) struct SessionTools {
    pub(super) request: store::Slot,
    pub(super) btw_answers: Vec<SideAnswer>,
    details: Option<Details>,
    error: Option<String>,
}

pub(super) fn has_side_answer(transcript: &Transcript, id: &str) -> bool {
    transcript.events.iter().any(|event| event.kind() == Some("btw_answer") && event.raw.get("id").str() == Some(id))
}

pub(super) fn side_answer_label(is_error: bool) -> &'static str {
    if is_error { "/btw failed" } else { "/btw answer" }
}

pub(super) fn layout_side_question(doc: &mut Doc, x: i32, w: i32, label: &str, text: &str) {
    let t = theme();
    doc.space(px(8));
    let block = doc.box_begin(x, w, px(10), t.raise, t.line, px(8));
    if let Some(item) = doc.item_mut(block) {
        item.hover_fill = false;
    }
    doc.text(x + px(12), w - px(24), label, FontId::Caption, t.muted, DT_WORDBREAK);
    doc.text(x + px(12), w - px(24), text, FontId::Body, t.ink, DT_WORDBREAK);
    doc.box_end(block, px(10));
}

impl ConversationScreen {
    fn tool_supported(&self, action: i32) -> bool {
        if self.removed {
            return false;
        }
        let admin = || store::with_store(|s| s.has_device && s.device.permission == "admin");
        match action {
            ACT_BTW => store::can_manage() && store::supports("sessionsBtw") && self.session().status() != "closed",
            ACT_ALARMS => store::supports("sessionsAlarms"),
            ACT_ALARM_ONCE | ACT_ALARM_DAILY => {
                store::can_manage() && store::supports("sessionsAlarms") && store::supports("sessionsCreateAlarm")
            }
            ACT_CANCEL_ALARM => store::can_manage() && store::supports("sessionsAlarms") && store::supports("sessionsDeleteAlarm"),
            ACT_RECOVERY => admin() && store::supports("sessionsRecovery"),
            ACT_RESUME => admin() && store::supports("sessionsRecovery") && store::supports("sessionsResume"),
            ACT_PUBLISH_FILE | ACT_OPEN_PUBLISHED_FILE => store::can_manage() && store::supports("session-filesPublish"),
            // The server finds the task family from the id of any of its sessions.
            ACT_TASK_HISTORY => !self.session().id().is_empty() && store::supports("tasksGet"),
            _ => false,
        }
    }

    pub(super) fn session_tools_offered(&self) -> bool {
        TOOLS.iter().any(|(action, _)| self.tool_supported(*action))
    }

    pub(super) fn layout_session_tools(&self, doc: &mut Doc, x: i32, w: i32) {
        for answer in &self.tools.btw_answers {
            layout_side_question(doc, x, w, side_answer_label(answer.is_error), &answer.text);
        }
        let ready = self.tools.request.is_none();
        let button = |(action, text): (i32, &str)| ButtonSpec {
            glyph: '\0', text: text.to_string(), style: ButtonStyle::Bordered, action, arg: 0, enabled: ready,
        };
        let buttons: Vec<_> = TOOLS.iter().copied().filter(|(action, _)| self.tool_supported(*action)).map(button).collect();
        if buttons.is_empty() {
            return;
        }
        doc.space(px(12));
        doc.button_row(x, w, &buttons);
        if !ready {
            doc.loading(x, w, Some("Working…"));
        }
        if let Some(error) = &self.tools.error {
            doc.notice_box(x, w, error);
        }
        let t = theme();
        match &self.tools.details {
            Some(Details::Alarms(alarms)) if self.tool_supported(ACT_ALARMS) => {
                doc.section(x, w, "Session alarms");
                if self.tool_supported(ACT_ALARM_ONCE) {
                    doc.button_row(x, w, &[button((ACT_ALARM_ONCE, "Schedule once…")), button((ACT_ALARM_DAILY, "Schedule daily…"))]);
                }
                if alarms.is_empty() {
                    doc.empty_state(x, w, '\0', "No alarms scheduled.", None);
                }
                for (index, alarm) in alarms.iter().enumerate() {
                    doc.space(px(8));
                    let schedule = match &alarm.schedule {
                        AlarmSchedule::Once(at) => format!("Once at {at}"),
                        AlarmSchedule::Daily { time, time_zone } => format!("Daily at {time} · {time_zone}"),
                    };
                    let timing = if let Some(pending) = &alarm.pending_at {
                        format!("{schedule} · waiting since {pending}")
                    } else if !alarm.enabled {
                        format!("{schedule} · inactive")
                    } else {
                        schedule
                    };
                    doc.text(x, w, &timing, FontId::Caption, t.muted, DT_WORDBREAK);
                    doc.text(x, w, &alarm.prompt, FontId::Body, t.ink, DT_WORDBREAK);
                    if self.tool_supported(ACT_CANCEL_ALARM) {
                        doc.button(x, 0, "Cancel alarm…", ButtonStyle::Bordered, ACT_CANCEL_ALARM, index as isize, ready);
                    }
                }
            }
            Some(Details::Recovery(report)) if self.tool_supported(ACT_RECOVERY) => {
                doc.section(x, w, "Workspace recovery");
                doc.labeled(x, w, "Session state", &report.status, t.ink);
                doc.text(x, w, &report.reason, FontId::Body, t.ink, DT_WORDBREAK);
                for (label, value) in [("Expected branch", &report.expected_branch), ("Workspace branch", &report.branch), ("HEAD", &report.head)] {
                    if let Some(value) = value {
                        doc.labeled(x, w, label, value, t.ink);
                    }
                }
                if !report.changes.is_empty() {
                    doc.text(x, w, &report.changes, FontId::MonoSmall, t.ink, DT_WORDBREAK);
                }
                if report.resume_fingerprint.is_some() && self.tool_supported(ACT_RESUME) {
                    doc.button(x, 0, "Resume…", ButtonStyle::Bordered, ACT_RESUME, 0, ready);
                }
            }
            Some(Details::Resumed) if self.tool_supported(ACT_RECOVERY) => {
                doc.text(x, w, "Session resumed.", FontId::Body, t.ink, DT_WORDBREAK);
            }
            Some(Details::Published(file)) if self.tool_supported(ACT_PUBLISH_FILE) => {
                doc.section(x, w, "Published file");
                doc.text(x, w, &file.name, FontId::Body, t.ink, DT_WORDBREAK);
                doc.text(x, w, &file.url, FontId::Body, t.ink, DT_WORDBREAK);
                doc.button(x, 0, "Open download link", ButtonStyle::Bordered, ACT_OPEN_PUBLISHED_FILE, 0, ready);
            }
            Some(Details::Task(history)) if self.tool_supported(ACT_TASK_HISTORY) => {
                doc.section(x, w, "Task cost history");
                let cost = history.cost_usd.map_or_else(|| "Unavailable".to_string(), format_cost);
                doc.text(x, w, &format!("Total cost {cost}"), FontId::BodySemibold, t.ink, DT_WORDBREAK);
                for session in &history.sessions {
                    doc.labeled(x, w, &session.title, &session.status, t.ink);
                }
            }
            _ => {}
        }
    }

    fn tool_dialog<T>(&mut self, dialog: impl FnOnce() -> T) -> T {
        self.dialog_open = true;
        let result = dialog();
        self.dialog_open = false;
        result
    }

    pub(super) fn session_tool_action(&mut self, cx: &Cx, action: i32, arg: isize) {
        if self.tools.request.is_some() || !self.tool_supported(action) {
            return;
        }
        let owner = app::dialog_owner();
        let mut args = Json::object();
        args.set_str("id", Some(self.session().id()));
        let (operation, timeout) = match action {
            ACT_BTW => {
                let input = self.tool_dialog(|| dialogs::dialog_text(owner, "Ask a side question (/btw)", "Question", "Ask", None));
                let Some(text) = input.as_deref().map(str::trim).filter(|text| !text.is_empty()) else { return };
                args.set_str("text", Some(text));
                ("sessionsBtw", 330000)
            }
            ACT_ALARMS => ("sessionsAlarms", 0),
            ACT_ALARM_ONCE | ACT_ALARM_DAILY => {
                let daily = action == ACT_ALARM_DAILY;
                let Some((time, prompt)) = self.tool_dialog(|| dialogs::dialog_alarm(owner, daily)) else { return };
                let prompt = prompt.trim();
                if prompt.is_empty() {
                    self.tools.error = Some("Enter an instruction for the alarm.".to_string());
                    cx.relayout();
                    return;
                }
                let Some(schedule) = AlarmSchedule::from_input(&time, daily) else {
                    self.tools.error = Some("Enter the time and IANA timezone, for example 09:30 America/Caracas.".to_string());
                    cx.relayout();
                    return;
                };
                args.set_str("prompt", Some(prompt));
                args.set("schedule", schedule.json());
                ("sessionsCreateAlarm", 0)
            }
            ACT_CANCEL_ALARM => {
                let Some(Details::Alarms(alarms)) = &self.tools.details else { return };
                let Some(alarm) = alarms.get(arg as usize) else { return };
                args.set_str("alarmId", Some(&alarm.id));
                if !self.tool_dialog(|| app::confirm("Cancel this alarm?", "", Some("Cancel alarm"), true)) {
                    return;
                }
                ("sessionsDeleteAlarm", 0)
            }
            ACT_RECOVERY => ("sessionsRecovery", 0),
            ACT_RESUME => {
                let Some(Details::Recovery(report)) = &self.tools.details else { return };
                let Some(fingerprint) = &report.resume_fingerprint else { return };
                args.set_str("fingerprint", Some(fingerprint));
                if !self.tool_dialog(|| app::confirm("Resume this session?", "This starts an agent turn in the inspected workspace.", Some("Resume"), false)) {
                    return;
                }
                ("sessionsResume", 0)
            }
            ACT_PUBLISH_FILE => {
                let Some(path) = self.tool_dialog(|| attach_list::pick_session_file(owner)) else { return };
                let done = cx.deliver(Self::tool_done);
                self.tools.error = None;
                self.tools.request = Some(store::publish_session_file(self.initial.id(), path, done));
                cx.relayout();
                return;
            }
            ACT_OPEN_PUBLISHED_FILE => {
                if let Some(Details::Published(file)) = &self.tools.details {
                    open_web_url(&file.url);
                }
                return;
            }
            ACT_TASK_HISTORY => ("tasksGet", 0),
            _ => return,
        };
        self.tools.error = None;
        self.tools.request = Some(store::call(operation, args, timeout, cx.deliver(Self::tool_done)));
        cx.relayout();
    }

    fn tool_done(&mut self, cx: &Cx, req: store::Request) {
        self.tools.request = None;
        let result = req.result.as_ref().unwrap_or(&Json::Null);
        let parsed = req.ok && match req.operation.as_str() {
            "sessionsBtw" => SideAnswer::parse(result).map(|answer| {
                if !has_side_answer(&self.transcript, &answer.id) {
                    self.tools.btw_answers.push(answer);
                }
            }),
            "sessionsAlarms" => alarms_parse(result).map(|alarms| self.tools.details = Some(Details::Alarms(alarms))),
            "sessionsCreateAlarm" => Alarm::parse(result.get("alarm")).map(|alarm| {
                if let Some(Details::Alarms(alarms)) = &mut self.tools.details {
                    alarms.push(alarm);
                } else {
                    self.tools.details = Some(Details::Alarms(vec![alarm]));
                }
            }),
            "sessionsDeleteAlarm" => result.get("ok").bool_is(true).then(|| {
                if let Some(Details::Alarms(alarms)) = &mut self.tools.details {
                    alarms.retain(|alarm| Some(alarm.id.as_str()) != req.args.get("alarmId").str());
                }
            }),
            "sessionsRecovery" => RecoveryReport::parse(result).map(|report| self.tools.details = Some(Details::Recovery(report))),
            "sessionsResume" => Session::parse(result.get("session")).map(|session| {
                self.tools.details = Some(Details::Resumed);
                self.snapshot = Some(session);
                self.session_changed(cx);
                cx.header_changed();
            }),
            "session-filesPublish" => PublishedFile::parse(result).map(|file| self.tools.details = Some(Details::Published(file))),
            "tasksGet" => TaskHistory::parse(result).map(|history| self.tools.details = Some(Details::Task(history))),
            _ => None,
        }.is_some();
        if !parsed {
            self.tools.error = Some(req.error_or_unexpected());
        }
        cx.relayout();
    }
}
