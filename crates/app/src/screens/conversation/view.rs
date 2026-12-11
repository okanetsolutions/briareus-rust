//! Port of app/screen_conversation_view.c: the transcript's layout, the header with its buttons, and the actions.

use super::events::{doc_summary, ev_log, is_prep_line, is_tool, layout_step, paint_left_border, prep_closed, tool_title};
use super::*;
use crate::canvas::measure_text;
use crate::doc::{ACTION_TIP, ButtonStyle, Item};
use crate::screens::{HEADER_BUTTONS, HeaderButton};
use crate::theme::{
    DT_EDITCONTROL, DT_LEFT, DT_RIGHT, DT_SINGLELINE, DT_VCENTER, DT_WORDBREAK, FontId, blend, format_cost, format_tokens, px, theme,
    working_glyph, working_verb,
};
use briareus_core::browser::browser_session_on;
use briareus_core::mail_wake::mail_wake_active;
use briareus_core::models::Project;
use briareus_core::session_working::session_working_text;

fn header_button(info: &mut HeaderInfo, glyph: u32, label: &str, action: i32, enabled: bool, destructive: bool) {
    if info.buttons.len() >= HEADER_BUTTONS {
        return;
    }
    info.buttons.push(HeaderButton {
        glyph: char::from_u32(glyph).unwrap_or(' '),
        action,
        enabled,
        destructive,
        label: label.to_string(),
        ..Default::default()
    });
}

/// `#chat-sub`: provider · model · effort · state · branch · tokens · cost · session id · the pull request.
fn status_line(ss: &Session) -> String {
    let mut parts: Vec<String> = [ss.provider(), ss.model(), ss.raw.get("effort").str_nonempty()].into_iter().flatten().map(str::to_string).collect();
    let state = if ss.status() == "idle" && ss.raw.get("awaitingAnswer").bool_is(true) { "waiting" } else { ss.status() };
    parts.push(state.to_string());
    let mut sub = parts.join(" \u{B7} ");
    if let Some(branch) = ss.raw.get("branch").str_nonempty() {
        sub.push_str(&format!(" \u{B7} {branch}"));
    }
    let (on, up) = browser_session_on(&ss.raw);
    if on {
        sub.push_str(if up { " \u{B7} \u{1F310} browser" } else { " \u{B7} \u{1F310} browser starts next turn" });
    }
    let (input, output) = (ss.raw.get("inputTokens").num(), ss.raw.get("outputTokens").num());
    if input.is_some() || output.is_some() {
        sub.push_str(&format!(" \u{B7} {} tok", format_tokens(input.unwrap_or(0.0) + output.unwrap_or(0.0))));
    }
    if let Some(cost) = ss.raw.get("costUsd").num() {
        sub.push_str(&format!(" \u{B7} {}", format_cost(cost)));
    }
    sub.push_str(&format!(" \u{B7} session {}", ss.id()));
    let pr = ss.raw.get("prStatus");
    if pr.is_object()
        && let Some(number) = pr.get("number").num()
    {
        let pstate = pr.get("state").str();
        let draft = pr.get("draft").bool_is(true);
        let light = match pstate {
            Some("merged") => "\u{1F7E3}",
            Some("closed") => "\u{1F534}",
            _ if draft => "\u{26AA}",
            _ => "\u{1F7E2}",
        };
        let label = if draft && pstate == Some("open") { "draft" } else { pstate.unwrap_or("") };
        sub.push_str(&format!(" \u{B7} {light} PR #{} {label}", number as i32));
        let checks = pr.get("checks");
        let (failed, pending, passed) = (checks.get("failed").int_or(0), checks.get("pending").int_or(0), checks.get("passed").int_or(0));
        if failed != 0 {
            sub.push_str(&format!(" \u{B7} \u{2717}{failed}"));
        } else if pending != 0 {
            sub.push_str(&format!(" \u{B7} \u{2026}{pending}"));
        } else if passed != 0 {
            sub.push_str(&format!(" \u{B7} \u{2713}{passed}"));
        }
    }
    sub
}

impl ConversationScreen {
    /// C `screen_conversation_conversation_layout`.
    pub(crate) fn layout_view(&mut self, _cx: &Cx, doc: &mut Doc) {
        let t = theme();
        let (x, w) = (column_x(doc.width), column_w(doc.width));
        self.pictures.borrow_mut().clear();
        let pictures = self.pictures.clone();
        doc.picture = Some(Box::new(move |doc, x, w, image| pictures::layout_picture(doc, x, w, image, &pictures)));
        doc.space(px(18));
        if self.removed {
            doc.notice_box(x, w, "This review session is no longer available. Published output remains in the pull request comments.");
        }
        if let Some(error) = &self.error {
            doc.notice_box(x, w, error);
            doc.space(px(12));
        }
        if let Some(write_error) = &self.write_error {
            let b = doc.box_begin(x, w, px(10), blend(t.danger, t.canvas, 0.15), t.danger, px(8));
            if let Some(item) = doc.item_mut(b) {
                item.hover_fill = false;
            }
            doc.notice(x + px(12), w - px(24), write_error);
            // Only a failure that is not a refusal leaves the outcome unknown; a refusal changed nothing.
            if self.uncertain {
                doc.space(px(4));
                doc.text(x + px(12), w - px(24), "The action may have completed. Check the latest conversation before trying again.", FontId::Caption, t.muted, DT_WORDBREAK);
                doc.space(px(8));
                doc.button(x + px(12), 0, "Refresh and check outcome", ButtonStyle::Bordered, ACT_REFRESH_OUTCOME, 0, !self.loading && !self.busy);
            } else {
                doc.space(px(8));
                doc.button(x + px(12), 0, "Dismiss", ButtonStyle::Bordered, ACT_DISMISS_ERROR, 0, true);
            }
            doc.box_end(b, px(10));
            doc.space(px(12));
        }
        let events = &self.transcript.events;
        let visible = events.iter().filter(|e| e.visible()).count();
        if visible == 0 && self.error.is_none() {
            doc.text(x, w, if self.loaded { "No messages yet." } else { "Waiting for the conversation\u{2026}" }, FontId::Footnote, t.muted, DT_LEFT);
        }
        // The dashboard folds workspace preparation into one block per turn and each run of tool calls into another.
        let mut prep_done = false;
        let mut i = 0;
        while i < events.len() {
            let e = &events[i];
            if matches!(e.kind(), Some("user") | Some("result")) {
                prep_done = false;
            }
            if !prep_done && is_prep_line(e) && !prep_closed(e) {
                let mut j = i;
                while j < events.len() && is_prep_line(&events[j]) && !prep_closed(&events[j]) {
                    j += 1;
                }
                let n = j - i;
                let open = self.is_expanded(e.seq);
                let summary = format!("Preparing workspace\u{2026} ({n} step{})", if n == 1 { "" } else { "s" });
                doc.space(px(8));
                let top = doc.y;
                let (ix, iw) = if open { (x + px(12), w - px(12)) } else { (x, w) };
                doc_summary(doc, ix, iw, &summary, open, ACT_TOOL_TOGGLE, e.seq as isize);
                if open {
                    for line in &events[i..j] {
                        let text = line.text().unwrap_or("");
                        let text = if line.kind() == Some("cmd") { format!("$ {text}") } else { text.to_string() };
                        ev_log(doc, ix, iw, &text, t.muted);
                    }
                    paint_left_border(doc, &RECT { left: x, top, right: x + px(2), bottom: doc.y });
                }
                doc.space(px(8));
                i = j;
                continue;
            }
            if is_prep_line(e) && prep_closed(e) {
                prep_done = true;
            }
            if is_tool(e) {
                let mut j = i;
                while j < events.len() && is_tool(&events[j]) {
                    j += 1;
                }
                let n = j - i;
                let open = self.is_expanded(e.seq);
                let summary = format!("{n} step{} \u{B7} {}", if n == 1 { "" } else { "s" }, tool_title(&events[j - 1]));
                doc.space(px(8));
                let top = doc.y;
                let (ix, iw) = if open { (x + px(12), w - px(12)) } else { (x, w) };
                doc_summary(doc, ix, iw, &summary, open, ACT_TOOL_TOGGLE, e.seq as isize);
                if open {
                    for step in &events[i..j] {
                        layout_step(doc, ix, iw, step);
                    }
                    paint_left_border(doc, &RECT { left: x, top, right: x + px(2), bottom: doc.y });
                }
                doc.space(px(8));
                i = j;
                continue;
            }
            if e.visible() {
                self.layout_event(doc, x, w, e);
            }
            i += 1;
        }
        // Why the session failed: the dashboard's `⚠ error` in the head, said where the transcript stops.
        if let Some(failure) = self.session().raw.get("error").str_nonempty() {
            doc.space(px(10));
            doc.notice_box(x, w, &format!("\u{26A0} {failure}"));
        }
        let queued = self.session().queued().items().to_vec();
        for (q, item) in queued.iter().enumerate() {
            let text = item.get("text").str().unwrap_or("Message");
            doc.space(px(10));
            let th = measure_text(text, w - px(28), FontId::Body, DT_WORDBREAK);
            let br = RECT { left: x, top: doc.y, right: x + w, bottom: doc.y + th + px(20) };
            let paint = |_: &Doc, _: &Item, cv: &mut crate::canvas::Canvas, rc: &RECT| cv.stroke_dotted_round_rect(rc, px(12), theme().line);
            doc.add(&br, crate::doc::Paint::Custom(Box::new(paint)));
            let tr = RECT { left: br.left + px(14), top: br.top + px(10), right: br.right - px(14), bottom: br.bottom - px(10) };
            doc.text_at(&tr, text, FontId::Body, t.muted, DT_WORDBREAK | DT_EDITCONTROL);
            doc.y = br.bottom + px(4);
            let removable = store::supports("drop_message") && !self.busy && !self.uncertain;
            let lh = px(18);
            let qr = RECT { left: x, top: doc.y, right: x + w - px(60), bottom: doc.y + lh };
            doc.text_at(&qr, "Queued for the next turn", FontId::Caption2, t.muted, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
            if removable {
                let rr = RECT { left: x + w - px(60), top: doc.y, right: x + w, bottom: doc.y + lh };
                let ri = doc.text_at(&rr, "Remove", FontId::Caption2, t.danger, DT_RIGHT | DT_VCENTER | DT_SINGLELINE);
                if let Some(it) = doc.item_mut(ri) {
                    it.action = ACT_DROP_QUEUED;
                    it.arg = q as isize;
                    it.hand = true;
                }
            }
            doc.y += lh;
        }
        let tick = self.tick.get();
        if let Some(working) = session_working_text(self.session(), &self.transcript, working_verb(tick)) {
            doc.space(px(12));
            // The verb changes with the tick between layouts: each verb's line is ready for the painter.
            let lines: Vec<String> = (0..tokens_verbs())
                .map(|k| session_working_text(self.session(), &self.transcript, working_verb(k * crate::tokens::WORKING_VERB_TICKS)).unwrap_or_default())
                .collect();
            let ticks = self.tick.clone();
            let paint = move |_: &Doc, _: &Item, cv: &mut crate::canvas::Canvas, rc: &RECT| {
                let t = theme();
                let tick = ticks.get();
                let n = lines.len().max(1) as i32;
                let text = &lines[(tick / crate::tokens::WORKING_VERB_TICKS).rem_euclid(n) as usize];
                let glyph: Vec<u16> = working_glyph(tick).encode_utf16().collect();
                let mut g = RECT { right: rc.left + px(16), ..*rc };
                cv.draw_textw(&glyph, &mut g, FontId::BodySemibold, t.accent, crate::theme::DT_CENTER | DT_VCENTER | DT_SINGLELINE);
                let mut r = RECT { left: rc.left + px(24), ..*rc };
                cv.draw_text(text, &mut r, FontId::Footnote, t.muted, DT_LEFT | DT_VCENTER | DT_SINGLELINE | crate::theme::DT_END_ELLIPSIS);
            };
            let wi = doc.custom(x, w, px(24), Box::new(paint), ACTION_TIP, 0);
            if let Some(it) = doc.item_mut(wi) {
                it.id = 2;
                it.tip = Some(working);
            }
        }
        self.layout_session_tools(doc, x, w);
        doc.space(px(30));
        let anchor = RECT { left: x, top: doc.y, right: x + w, bottom: doc.y + 1 };
        let ai = doc.add(&anchor, crate::doc::Paint::None);
        if let Some(it) = doc.item_mut(ai) {
            it.id = 1;
        }
        doc.y += 1;
    }

    /// C `screen_conversation_conversation_header`.
    pub(crate) fn header_view(&self, info: &mut HeaderInfo) {
        let ss = self.session();
        info.title = ss.display_title().to_string();
        info.subtitle = status_line(ss);
        if !self.removed && store::supports("rename") {
            info.title_action = ACT_MENU_ITEM + MENU_RENAME;
        }
        let can = !self.busy && !self.uncertain && !self.removed;
        let closed = ss.status() == "closed";
        if self.removed {
            header_button(info, 0xE8A7, "Pull request", ACT_MENU_ITEM + MENU_PULL, true, false);
            return;
        }
        if store::supports("session_stats") {
            header_button(info, 0xE9D9, "Resources", ACT_MENU_ITEM + MENU_RESOURCES, true, false);
        }
        if crate::screens::browser::offered() {
            let (on, running) = browser_session_on(&ss.raw);
            header_button(info, 0xE774, if on && running { "\u{1F310} Browser \u{25CF}" } else { "\u{1F310} Browser" }, ACT_MENU_ITEM + MENU_BROWSER, true, false);
        }
        // An admin token's; the session record carries the settings, so the button says when deliveries are on.
        if store::supports("session_webhook") {
            let armed = ss.raw.get("webhook").get("armed").bool_is(true);
            header_button(info, 0xE945, if armed { "\u{26A1} Webhook \u{25CF}" } else { "\u{26A1} Webhook" }, ACT_MENU_ITEM + MENU_WEBHOOK, true, false);
        }
        if store::supports("session_mail_wake") {
            let on = mail_wake_active(ss.raw.get("mailWake"));
            header_button(info, 0xE715, if on { "\u{2709} Mail wake \u{25CF}" } else { "\u{2709} Mail wake" }, ACT_MENU_ITEM + MENU_MAIL_WAKE, true, false);
        }
        if store::supports("cancel") && ss.is_active() {
            header_button(info, 0xE71A, "\u{23F9} Stop", ACT_MENU_ITEM + MENU_STOP, can, false);
        }
        if store::supports("reopen") && closed {
            header_button(info, 0xE7A7, "\u{27F3} Reopen", ACT_MENU_ITEM + MENU_REOPEN, can, false);
        }
        if store::supports("close") && !closed {
            header_button(info, 0xE8BB, "Close", ACT_MENU_ITEM + MENU_CLOSE, can, false);
        }
        if store::supports("delete") {
            header_button(info, 0xE74D, "\u{1F5D1} Delete", ACT_MENU_ITEM + MENU_DELETE, can, true);
        }
        if store::can_manage() {
            if store::supports("qa_loop") {
                let on = ss.qa_loop_on();
                let label = if on { "QA loop: On" } else { "QA loop: Off" };
                info.buttons.push(HeaderButton {
                    glyph: if on { '\u{E73A}' } else { '\u{E739}' },
                    action: ACT_MENU_ITEM + MENU_QA_LOOP,
                    enabled: can,
                    label: label.into(),
                    tip: Some(label.into()),
                    ..Default::default()
                });
            }
            if store::supports("link_pr") {
                let label = "Link a pull request\u{2026}";
                info.buttons.push(HeaderButton {
                    glyph: '\u{E71B}',
                    action: ACT_MENU_ITEM + MENU_LINK_PR,
                    enabled: can,
                    label: label.into(),
                    tip: Some(label.into()),
                    ..Default::default()
                });
            }
        }
        if info.buttons.len() < HEADER_BUTTONS - 1 && self.session_tools_offered() {
            header_button(info, 0xE713, "Session tools", ACT_MENU_ITEM + MENU_SESSION_TOOLS, true, false);
        }
        // Leave a slot for the pane's Detach button.
        if info.buttons.len() < HEADER_BUTTONS - 1
            && store::supports("sessionsPreview")
            && let Some(url) = &self.preview.url
        {
            info.buttons.push(HeaderButton {
                glyph: '\u{E8A7}', action: ACT_PREVIEW, enabled: true,
                label: "Preview".into(), tip: Some(url.clone()), ..Default::default()
            });
        }
    }

    /// C `screen_conversation_menu_choice`.
    fn menu_choice(&mut self, cx: &Cx, chosen: i32) {
        let ss = self.session().clone();
        let number = ss.pull_number();
        let repo = ss.repo().map(str::to_string);
        if (chosen == MENU_CHANGES || chosen == MENU_PULL) && (number == 0 || repo.is_none()) {
            return;
        }
        let project = || Project { repo: repo.clone().unwrap_or_default(), ..Default::default() };
        match chosen {
            MENU_CHANGES => app::push_from(cx.screen(), crate::screens::files::new(&project(), number)),
            MENU_PULL => app::push_from(cx.screen(), crate::screens::pulls::pull_detail_new(&project(), number, None, None)),
            MENU_BROWSER => crate::screens::browser::open(&ss),
            MENU_RESOURCES => {
                if store::supports("session_stats") {
                    app::push_from(cx.screen(), crate::screens::resources::new(&ss));
                }
            }
            MENU_MAIL_WAKE => {
                if store::supports("session_mail_wake") {
                    app::push_from(cx.screen(), crate::screens::mail_wake::new(&ss));
                }
            }
            MENU_WEBHOOK => app::push_from(cx.screen(), crate::screens::webhook::new(&ss)),
            MENU_RENAME => {
                self.renaming = true;
                self.dialog_open = true;
                let title = crate::dialogs::dialog_rename(app::dialog_owner(), Some(ss.display_title()));
                self.renaming = false;
                self.dialog_open = false;
                if let Some(title) = title
                    && !title.trim().is_empty()
                {
                    let mut extra = Json::object();
                    extra.set_str("title", Some(&title));
                    self.mutate(cx, "rename", Some(extra));
                }
            }
            MENU_STOP => self.confirm_and_mutate(cx, "cancel"),
            MENU_CLOSE => self.confirm_and_mutate(cx, "close"),
            MENU_REOPEN => self.confirm_and_mutate(cx, "reopen"),
            MENU_DELETE => self.confirm_and_mutate(cx, "delete"),
            MENU_QA_LOOP => {
                let mut extra = Json::object();
                extra.set_bool("on", !ss.qa_loop_on());
                self.mutate(cx, "qa_loop", Some(extra));
            }
            MENU_LINK_PR => {
                self.dialog_open = true;
                let input = crate::dialogs::dialog_text(app::dialog_owner(), "Link a pull request", "Pull request number or URL", "Link", None);
                self.dialog_open = false;
                if let Some(pr) = input.as_deref().map(str::trim).filter(|pr| !pr.is_empty()) {
                    let mut extra = Json::object();
                    extra.set_str("pr", Some(pr));
                    self.mutate(cx, "link_pr", Some(extra));
                }
            }
            MENU_SESSION_TOOLS if self.session_tools_offered() => {
                if let Some(pane) = cx.pane() {
                    pane.scroll_to_bottom();
                }
            }
            _ => {}
        }
    }

    /// C `screen_conversation_conversation_action`.
    pub(crate) fn action_view(&mut self, cx: &Cx, action: i32, arg: isize) {
        if action > ACT_MENU_ITEM && action <= ACT_MENU_ITEM + MENU_SESSION_TOOLS {
            self.menu_choice(cx, action - ACT_MENU_ITEM);
            return;
        }
        match action {
            ACT_PREVIEW if !self.removed => self.preview.open(),
            ACT_ANSWER => {
                let (seq, index) = ((arg >> 8) as i32, (arg & 0xFF) as usize);
                let label = self
                    .transcript
                    .events
                    .iter()
                    .find(|e| e.seq == seq)
                    .and_then(|e| e.options().and_then(|o| o.at(index).get("label").str()).map(str::to_string));
                if let Some(label) = label {
                    self.set_composer_text(cx, &label);
                    composer::focus(self.composer);
                }
            }
            ACT_TOOL_TOGGLE => {
                self.toggle_expanded(arg as i32);
                cx.relayout();
            }
            ACT_DROP_QUEUED => {
                let mut extra = Json::object();
                extra.set_num("index", arg as f64);
                self.mutate(cx, "drop_message", Some(extra));
            }
            ACT_REFRESH_OUTCOME => self.refresh_all(cx),
            ACT_DISMISS_ERROR => {
                self.write_error = None;
                cx.relayout();
            }
            ACT_REOPEN => self.confirm_and_mutate(cx, "reopen"),
            tools::ACT_BTW..=tools::ACT_OPEN_PUBLISHED_FILE => self.session_tool_action(cx, action, arg),
            _ => {
                self.picture_action(cx, action, arg);
            }
        }
    }
}

fn tokens_verbs() -> i32 {
    crate::tokens::WORKING_VERBS.len() as i32
}
