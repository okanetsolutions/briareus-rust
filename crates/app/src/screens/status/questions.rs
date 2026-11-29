//! Port of app/screen_status_questions.c: each waiting card's ask is confirmed with its own `session` read before it
//! may be answered, and a reply is sent only after a fresh read shows the same ask. A send whose outcome is unknown
//! holds further sends for that session, in the store, until the person says they checked.

use super::internal::*;
use crate::screens::Cx;
use crate::store::{self, Request, with_store};
use briareus_core::json::Json;
use briareus_core::models::Session;
use briareus_core::session_overview::{SessionState, session_question_identity, session_state, transcript_pending_question};
use briareus_core::strutil;
use windows::Win32::UI::WindowsAndMessaging::SetWindowTextW;
use windows::core::w;

fn uncertain_key(c: &StatusCard) -> String {
    format!("{}:{}", c.session.repo().unwrap_or(""), c.session.id())
}

fn json_equal(a: Option<&Json>, b: Option<&Json>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => a.equal(b),
        (None, None) => true,
        _ => false,
    }
}

fn retry_after(req: &Request) -> f64 {
    req.error.as_ref().map_or(-1.0, |e| e.retry_after)
}

impl StatusScreen {
    /// C `status_uncertain`: a send to this card's session may have landed.
    pub fn uncertain(&self, index: usize) -> bool {
        if !self.current() {
            return false;
        }
        let key = uncertain_key(&self.cards[index]);
        with_store(|s| s.status_uncertain.get(&key).bool_is(true))
    }

    /// C `status_set_uncertain`.
    pub fn set_uncertain(&mut self, index: usize, uncertain: bool) {
        if !self.current() {
            return;
        }
        let key = uncertain_key(&self.cards[index]);
        with_store(|s| {
            if uncertain {
                if !s.status_uncertain.is_object() {
                    s.status_uncertain = Json::object();
                }
                s.status_uncertain.set_bool(&key, true);
            } else {
                s.status_uncertain.remove(&key);
                if s.status_uncertain.count() == 0 {
                    s.status_uncertain = Json::Null;
                }
            }
        });
    }

    /// C `status_can_answer`.
    pub fn can_answer(&self, index: usize) -> bool {
        let c = &self.cards[index];
        if !self.current() || !self.shown || !c.present || !c.confirmed {
            return false;
        }
        if store::is_pending(&self.write) || store::is_pending(&self.check_read) || self.uncertain(index) || c.answered {
            return false;
        }
        let (detail, message) = with_store(|s| (s.status_detail_retry_until, s.status_message_retry_until));
        let now = tick();
        if now < detail || now < message {
            return false;
        }
        session_state(&c.session) == SessionState::Waiting
            && transcript_pending_question(&c.transcript).is_some()
            && store::supports("message")
    }

    /// C `status_cancel_questions`.
    pub fn cancel_questions(&mut self) {
        self.question_read = None;
        self.check_read = None;
        self.next_question = 0;
        for c in &mut self.cards {
            c.confirmed = false;
        }
    }

    /// Takes a `session` read for card `index`: whether it confirmed the card's ask.
    fn adopt(&mut self, index: usize, req: &Request) -> bool {
        if !self.current() {
            return false;
        }
        let retry = retry_after(req);
        if !req.ok && retry > 0.0 {
            let until = tick() + retry * 1000.0;
            with_store(|s| {
                if until > s.status_detail_retry_until {
                    s.status_detail_retry_until = until;
                }
            });
        }
        self.cards[index].confirmed = false;
        // A read can change what a still-rendered button means before the deferred repaint.
        self.action_first = self.action_next;
        self.actions.clear();
        if !self.cards[index].present || !req.ok {
            return false;
        }
        let result = req.result.as_ref().unwrap_or(&briareus_core::json::NULL);
        let c = &mut self.cards[index];
        let Some(session) = Session::parse(result.get("session")) else {
            c.read_error = Some("Could not confirm the current question.".to_string());
            return false;
        };
        let identity = session_question_identity(&session);
        let same = json_equal(Some(&identity), c.identity.as_ref()) && session_state(&session) == SessionState::Waiting;
        if !same {
            c.read_error = Some("The conversation changed. Refresh to read its current question.".to_string());
            return false;
        }
        let events = result.get("events");
        if !events.is_array() {
            c.read_error = Some("Could not read the current question.".to_string());
            return false;
        }
        c.transcript.append(events);
        let pending = transcript_pending_question(&c.transcript);
        if let Some(pending) = pending
            && !json_equal(Some(&pending.raw), c.answered_question.as_ref())
        {
            c.answered = false;
        }
        let key = format!("transcript:{}", c.session.id());
        // Retry the whole unsaved batch before any later events can advance the saved log.
        let unsaved = c.unsaved_events.get_or_insert_with(Json::array);
        for e in events.items() {
            unsaved.push(e.clone());
        }
        if cache_append(unsaved, &key) {
            c.unsaved_events = None;
        }
        c.confirmed = true;
        c.read_error = None;
        true
    }

    fn question_done(&mut self, cx: &Cx, req: Request) {
        self.question_read = None;
        let index = self.reading_card;
        if !self.adopt(index, &req) && !req.ok {
            store::request_error_into(&mut self.cards[index].read_error, &req);
        }
        if !req.ok && retry_after(&req) > 0.0 {
            self.next_question = index;
        }
        cx.relayout();
        self.questions_next(cx);
    }

    /// C `status_questions_next`: confirms the next waiting card's ask, one read at a time.
    pub fn questions_next(&mut self, cx: &Cx) {
        if !self.shown || !self.current() || store::is_pending(&self.question_read) || !store::supports("session") {
            return;
        }
        if tick() < with_store(|s| s.status_detail_retry_until) {
            return;
        }
        while self.next_question < self.cards.len() {
            let index = self.next_question;
            self.next_question += 1;
            let c = &self.cards[index];
            if !c.present || session_state(&c.session) != SessionState::Waiting {
                continue;
            }
            let mut args = Json::object();
            args.set("sessionId", c.session.id());
            args.set_num("since", c.transcript.cursor as f64);
            self.reading_card = index;
            let done = cx.deliver(|s: &mut StatusScreen, cx: &Cx, req: Request| s.question_done(cx, req));
            self.question_read = Some(store::call("session", args, 0, done));
            return;
        }
    }

    fn write_done(&mut self, cx: &Cx, req: Request) {
        self.write = None;
        if !self.current() {
            return;
        }
        let index = self.sending_card;
        self.cards[index].confirmed = false;
        if req.ok {
            self.set_uncertain(index, false);
            let send_question = self.send_question.clone();
            let send_text = self.send_text.clone();
            let c = &mut self.cards[index];
            c.answered = true;
            c.answered_question = send_question;
            let trim = strutil::trim(c.draft.as_deref().unwrap_or("")).to_string();
            if Some(trim.as_str()) == send_text.as_deref() {
                c.draft = Some(String::new());
                if let Some(edit) = c.edit {
                    // SAFETY: our own child Edit.
                    let _ = unsafe { SetWindowTextW(edit, w!("")) };
                }
            }
            c.error = None;
        } else {
            store::request_error_into(&mut self.cards[index].error, &req);
            self.set_uncertain(index, req.outcome_unknown());
            let retry = retry_after(&req);
            if retry > 0.0 {
                let until = tick() + retry * 1000.0;
                with_store(|s| {
                    if until > s.status_message_retry_until {
                        s.status_message_retry_until = until;
                    }
                });
            }
        }
        self.load(cx);
        cx.relayout();
    }

    fn check_done(&mut self, cx: &Cx, req: Request) {
        self.check_read = None;
        let index = self.sending_card;
        let current = self.adopt(index, &req);
        let c = &self.cards[index];
        let question = transcript_pending_question(&c.transcript);
        let same = question.is_some_and(|q| json_equal(Some(&q.raw), self.send_question.as_ref()))
            && json_equal(c.identity.as_ref(), self.send_identity.as_ref());
        if !current || !same {
            if !req.ok {
                store::request_error_into(&mut self.cards[index].error, &req);
            } else {
                self.cards[index].error = Some("The question changed or was answered. Your reply was not sent.".to_string());
            }
            cx.relayout();
            return;
        }
        if !self.can_answer(index) {
            cx.relayout();
            return;
        }
        // Cancel the background question read before writing, so it cannot reconfirm a pre-send transcript.
        self.question_read = None;
        let mut args = Json::object();
        args.set("sessionId", self.cards[index].session.id());
        args.set("text", self.send_text.clone().unwrap_or_default());
        self.cards[index].confirmed = false;
        self.set_uncertain(index, true);
        let done = cx.deliver(|s: &mut StatusScreen, cx: &Cx, req: Request| s.write_done(cx, req));
        self.write = Some(store::call("message", args, 0, done));
        cx.relayout();
    }

    /// C `status_send`: confirms the ask is still the one shown, then sends `text` as the reply.
    pub fn send(&mut self, cx: &Cx, index: usize, text: Option<&str>) {
        if !self.can_answer(index) {
            return;
        }
        let Some(text) = text else { return };
        let trim = strutil::trim(text);
        if trim.is_empty() {
            return;
        }
        let c = &self.cards[index];
        let Some(question) = transcript_pending_question(&c.transcript) else { return };
        let question = question.raw.clone();
        let identity = c.identity.clone();
        let mut args = Json::object();
        args.set("sessionId", c.session.id());
        args.set_num("since", c.transcript.cursor as f64);
        self.sending_card = index;
        self.send_text = Some(trim.to_string());
        self.send_question = Some(question);
        self.send_identity = identity;
        self.cards[index].error = None;
        let done = cx.deliver(|s: &mut StatusScreen, cx: &Cx, req: Request| s.check_done(cx, req));
        self.check_read = Some(store::call("session", args, 0, done));
        cx.relayout();
    }
}
