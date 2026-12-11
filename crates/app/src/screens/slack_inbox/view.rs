use super::*;
use crate::doc::{ButtonSpec, ButtonStyle};
use crate::theme::{DT_WORDBREAK, FontId, px, theme};

fn button(text: &str, action: i32, arg: usize, enabled: bool) -> ButtonSpec {
    ButtonSpec {
        text: text.to_string(), action, arg: arg as isize, enabled, style: ButtonStyle::Bordered,
        ..Default::default()
    }
}

impl Inbox {
    fn person_name<'a>(&'a self, user: &'a str) -> &'a str {
        self.people.iter().find(|p| p.id == user).map_or(user, |p| p.name.as_str())
    }

    fn conversation_name<'a>(&'a self, c: &'a Conversation) -> &'a str {
        if !c.user.is_empty() {
            self.person_name(&c.user)
        } else if c.name.is_empty() {
            &c.id
        } else {
            &c.name
        }
    }

    pub(super) fn channel_name(&self) -> &str {
        self.details.as_ref().filter(|row| !row.user.is_empty() || !row.name.is_empty())
            .or_else(|| self.conversations.iter().find(|c| c.id == self.channel))
            .map_or(&self.channel, |row| self.conversation_name(row))
    }

    fn layout_conversations(&self, doc: &mut Doc, w: i32, busy: bool) {
        let can_open = store::supports("slack_messages");
        let can_dm = can_open && store::supports("slack_people") && can_write("slack_open_dm");
        if self.directory && can_dm {
            doc.section(0, w, "People");
            doc.button(0, w, "Back to conversations", ButtonStyle::Plain, DIRECTORY, 0, !busy);
            for (i, person) in self.people.iter().enumerate().filter(|(_, p)| !p.deleted) {
                doc.button(0, w, &person.name, ButtonStyle::Plain, OPEN_DM, i as isize, !busy);
            }
            if !self.people_cursor.is_empty() {
                doc.button(0, w, "More people", ButtonStyle::Bordered, MORE_PEOPLE, 0, !busy && !store::is_pending(&self.people_read));
            }
            if store::is_pending(&self.people_read) {
                doc.loading(0, w, Some("Loading people…"));
            }
            return;
        }

        doc.section(0, w, "Conversations");
        if can_dm {
            doc.button(0, w, "New direct message", ButtonStyle::Bordered, DIRECTORY, 0, !busy);
        }
        if store::supports("slack_conversations") {
            for (i, row) in self.conversations.iter().enumerate() {
                let style = if row.id == self.channel { ButtonStyle::Bordered } else { ButtonStyle::Plain };
                doc.button(0, w, self.conversation_name(row), style, CONVERSATION, i as isize, can_open && !busy);
            }
            if !self.conversation_cursor.is_empty() {
                doc.button(0, w, "More conversations", ButtonStyle::Bordered, MORE_CONVERSATIONS, 0, !busy && !store::is_pending(&self.conversation_list));
            } else if self.conversations.is_empty() && !store::is_pending(&self.conversation_list) {
                doc.empty_state(0, w, '💬', "No conversations to show.", None);
            }
        }
        if store::is_pending(&self.conversation_list) {
            doc.loading(0, w, Some("Loading conversations…"));
        }
    }

    fn layout_message(&self, doc: &mut Doc, x: i32, w: i32, message: &Message, files: &mut Vec<File>) {
        let t = theme();
        let name = if !message.author.is_empty() {
            self.person_name(&message.author)
        } else if !message.bot_name.is_empty() {
            &message.bot_name
        } else {
            "Slack"
        };
        doc.text(x, w, name, FontId::BodySemibold, t.ink, DT_WORDBREAK);
        if !message.text.is_empty() {
            doc.text(x, w, &message.text, FontId::Body, t.ink, DT_WORDBREAK);
        }
        if store::supports("slack_file") {
            for file in &message.files {
                doc.button(x, w, &file.name, ButtonStyle::Plain, FILE, files.len() as isize, self.download.is_none());
                files.push(file.clone());
            }
        }
    }

    fn layout_history(&self, doc: &mut Doc, x: i32, w: i32, busy: bool, files: &mut Vec<File>) {
        if self.channel.is_empty() || !store::supports("slack_messages") {
            return;
        }
        doc.section(x, w, self.channel_name());
        if let Some(row) = &self.details
            && store::supports("slack_conversation") && !row.topic.is_empty()
        {
            doc.text(x, w, &row.topic, FontId::Caption, theme().muted, DT_WORDBREAK);
        }
        let can_send = can_write("slack_send");
        if can_send {
            doc.button(x, 0, "Send message", ButtonStyle::Prominent, SEND, 0, !busy && !store::is_pending(&self.messages_read));
        }
        if store::is_pending(&self.messages_read) && self.messages.is_empty() {
            doc.loading(x, w, Some("Loading messages…"));
        } else if self.messages.is_empty() {
            doc.empty_state(x, w, '💬', "No messages to show.", None);
        }
        for (i, message) in self.messages.iter().enumerate() {
            doc.space(px(12));
            doc.rule(x, w);
            doc.space(px(10));
            self.layout_message(doc, x, w, message, files);
            if !store::supports("slack_thread") {
                continue;
            }
            if message.ts == self.thread {
                self.layout_thread(doc, x, w, busy, files);
            } else if message.replies > 0 || can_send {
                let label = match message.replies {
                    0 => "Open thread".to_string(),
                    1 => "1 reply".to_string(),
                    n => format!("{n} replies"),
                };
                doc.button_row(x, w, &[button(&label, THREAD, i, !busy)]);
            }
        }
        if !self.message_cursor.is_empty() {
            doc.button(x, 0, "Older messages", ButtonStyle::Bordered, MORE_MESSAGES, 0, !busy && !store::is_pending(&self.messages_read));
        }
    }

    fn layout_thread(&self, doc: &mut Doc, x: i32, w: i32, busy: bool, files: &mut Vec<File>) {
        let mut buttons = vec![button("Close thread", CLOSE_THREAD, 0, !busy)];
        if can_write("slack_send") {
            buttons.push(button("Reply in thread", REPLY, 0, !busy && !store::is_pending(&self.messages_read)));
        }
        doc.button_row(x, w, &buttons);
        let (x, w) = (x + px(16), w - px(16));
        for reply in &self.replies {
            doc.space(px(8));
            self.layout_message(doc, x, w, reply, files);
        }
        if !self.reply_cursor.is_empty() {
            doc.button(x, 0, "More replies", ButtonStyle::Bordered, MORE_REPLIES, 0, !busy && !store::is_pending(&self.thread_read));
        }
        if store::is_pending(&self.thread_read) {
            doc.loading(x, w, Some("Loading thread…"));
        }
    }

    pub(super) fn layout_inbox(&mut self, doc: &mut Doc) {
        self.files.clear();
        let w = doc.width;
        doc.space(px(12));
        if !self.current() {
            doc.empty_state(0, w, '💬', "Slack inbox is unavailable.", None);
            return;
        }
        let busy = store::is_pending(&self.write);
        let mut buttons = vec![button("Refresh Slack", REFRESH, 0, !busy && !store::is_pending(&self.workspace_read))];
        if self.workspaces.len() > 1 {
            for (i, workspace) in self.workspaces.iter().enumerate() {
                let mut spec = button(workspace.name(), WORKSPACE, i, !busy);
                if workspace.id == self.workspace {
                    spec.style = ButtonStyle::Prominent;
                }
                buttons.push(spec);
            }
        } else if let Some(workspace) = self.workspaces.first() {
            doc.section(0, w, workspace.name());
        }
        doc.button_row(0, w, &buttons);
        if let Some(error) = &self.error {
            doc.notice(0, w, error);
        }
        if self.workspace == 0 {
            if store::is_pending(&self.workspace_read) {
                doc.loading(0, w, Some("Loading workspaces…"));
            } else if self.error.is_none() {
                doc.empty_state(0, w, '💬', "No Slack workspaces are connected.", None);
            }
            return;
        }
        doc.space(px(12));
        let top = doc.y;
        let list_width = if w >= px(480) { px(200) } else { w };
        self.layout_conversations(doc, list_width, busy);
        let list_bottom = doc.y;
        let x = if list_width < w {
            doc.y = top;
            list_width + px(16)
        } else {
            doc.space(px(16));
            0
        };
        let mut files = Vec::new();
        self.layout_history(doc, x, w - x, busy, &mut files);
        self.files = files;
        doc.y = doc.y.max(list_bottom);
        doc.space(px(12));
    }
}
