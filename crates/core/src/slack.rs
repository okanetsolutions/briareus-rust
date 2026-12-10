//! The Slack inbox, approval queue and public workspace records served by the core.

use crate::json::Json;
use crate::ssh_settings::wipe_string;

pub const WORKSPACES: &str = "settings_slack_workspaces";
pub const CREATE_WORKSPACE: &str = "create_slack_workspace";
pub const UPDATE_WORKSPACE: &str = "update_slack_workspace";
pub const DELETE_WORKSPACE: &str = "delete_slack_workspace";

fn rows<T>(value: &Json, parse: impl Fn(&Json) -> Option<T>) -> Option<Vec<T>> {
    value.is_array().then(|| value.items().iter().filter_map(parse).collect())
}

fn text(row: &Json, key: &str) -> String {
    row.get(key).str_or("").to_string()
}

#[derive(Clone, Debug)]
pub struct Workspace {
    pub id: i64,
    pub label: String,
    pub team: String,
    pub user: String,
    pub has_token: bool,
    pub has_signing_secret: bool,
    pub events_url: String,
}

impl Workspace {
    fn parse(row: &Json) -> Option<Self> {
        let id = row.get("id").num_or(0.0);
        (id > 0.0 && id.fract() == 0.0 && id <= 9_007_199_254_740_991.0).then(|| Self {
            id: id as i64,
            label: text(row, "label"),
            team: text(row, "team"),
            user: text(row, "user"),
            has_token: row.get("hasToken").bool_is(true),
            has_signing_secret: row.get("hasSigningSecret").bool_is(true),
            events_url: text(row, "eventsUrl"),
        })
    }

    pub fn list(result: &Json) -> Option<Vec<Self>> {
        rows(result.get("workspaces"), Self::parse)
    }

    pub fn saved(result: &Json) -> Option<Self> {
        Self::parse(result.get("workspace"))
    }

    pub fn name(&self) -> &str {
        [&self.label, &self.team].into_iter().find(|s| !s.is_empty()).map_or("Slack", String::as_str)
    }
}

/// Wipes the transient request fields after serialization or transport.
pub fn scrub_workspace_secrets(body: &mut Json) {
    for key in ["token", "signingSecret"] {
        if let Some(Json::String(mut secret)) = body.remove(key) {
            wipe_string(&mut secret);
        }
    }
}

#[derive(Debug)]
pub struct Approval {
    pub id: String,
    pub workspace: String,
    pub sender: String,
    pub session: String,
    pub repo: String,
    pub destination: String,
    pub text: String,
    pub thread: String,
    pub unattended: bool,
}

impl Approval {
    pub fn list(result: &Json) -> Option<Vec<Self>> {
        rows(result.get("requests"), |row| {
            if row.get("status").str() != Some("pending") {
                return None;
            }
            let to = row.get("to");
            Some(Self {
                id: row.get("id").str_nonempty()?.to_string(),
                workspace: text(row, "workspaceLabel"),
                sender: text(row, "sendsAs"),
                session: text(row, "sessionTitle"),
                repo: text(row, "repo"),
                destination: to.get("label").str_nonempty().unwrap_or(to.get("id").str_or("")).to_string(),
                text: text(row, "text"),
                thread: text(row, "threadTs"),
                unattended: row.get("unattended").bool_is(true),
            })
        })
    }
}

pub fn decision_result(result: &Json) -> Result<(), &str> {
    let request = result.get("request");
    match request.get("status").str() {
        Some("sent" | "denied") => Ok(()),
        Some("failed") => Err(request.get("error").str_nonempty().unwrap_or("Slack could not send the message.")),
        _ => Err("Unexpected Slack decision response. Refresh the approval list."),
    }
}

#[derive(Debug)]
pub struct Page<T> {
    pub items: Vec<T>,
    pub next: String,
}

impl<T> Page<T> {
    fn parse(result: &Json, key: &str, parse: impl Fn(&Json) -> Option<T>) -> Option<Self> {
        Some(Self { items: rows(result.get(key), parse)?, next: text(result, "nextCursor") })
    }
}

#[derive(Debug)]
pub struct Conversation {
    pub id: String,
    pub name: String,
    pub user: String,
    pub topic: String,
}

impl Conversation {
    fn parse(row: &Json) -> Option<Self> {
        let name = row.get("name").str_or("");
        Some(Self {
            id: row.get("id").str_nonempty()?.to_string(),
            name: if name.is_empty() || row.get("is_mpim").bool_is(true) { name.to_string() } else { format!("#{name}") },
            user: text(row, "user"),
            topic: text(row.get("topic"), "value"),
        })
    }

    pub fn page(result: &Json) -> Option<Page<Self>> {
        Page::parse(result, "conversations", Self::parse)
    }

    pub fn one(result: &Json) -> Option<Self> {
        Self::parse(result.get("conversation"))
    }
}

#[derive(Debug)]
pub struct Person {
    pub id: String,
    pub name: String,
    pub deleted: bool,
}

impl Person {
    pub fn page(result: &Json) -> Option<Page<Self>> {
        Page::parse(result, "people", |row| {
            let id = row.get("id").str_nonempty()?;
            let profile = row.get("profile");
            let name = [profile.get("display_name"), profile.get("real_name"), row.get("real_name"), row.get("name")]
                .into_iter().find_map(Json::str_nonempty).unwrap_or(id);
            Some(Self { id: id.to_string(), name: name.to_string(), deleted: row.get("deleted").bool_is(true) })
        })
    }
}

#[derive(Clone, Debug)]
pub struct File {
    pub id: String,
    pub name: String,
}

#[derive(Debug)]
pub struct Message {
    pub ts: String,
    pub author: String,
    pub bot_name: String,
    pub text: String,
    pub replies: i32,
    pub files: Vec<File>,
}

impl Message {
    fn parse(row: &Json) -> Option<Self> {
        Some(Self {
            ts: row.get("ts").str_nonempty()?.to_string(),
            author: text(row, "user"),
            bot_name: row.get("username").str_nonempty().or_else(|| row.get("bot_profile").get("name").str_nonempty()).unwrap_or("").to_string(),
            text: text(row, "text"),
            replies: row.get("reply_count").int_or(0),
            files: row.get("files").items().iter().filter_map(|file| {
                let id = file.get("id").str_nonempty()?;
                Some(File {
                    id: id.to_string(),
                    name: file.get("name").str_nonempty().or_else(|| file.get("title").str_nonempty()).unwrap_or(id).to_string(),
                })
            }).collect(),
        })
    }

    pub fn page(result: &Json) -> Option<Page<Self>> {
        Page::parse(result, "messages", Self::parse)
    }
}

pub enum MessageUpdate {
    Edited(Message),
    Deleted(String),
}

impl MessageUpdate {
    /// The core wraps Slack's original event with its workspace and event ids.
    pub fn parse(name: &str, data: &[u8]) -> Option<(String, Self)> {
        let payload = Json::parse(data)?;
        let event = payload.get("event");
        let channel = event.get("channel").str_nonempty()?.to_string();
        let update = match name {
            "message.changed" => Self::Edited(Message::parse(event.get("message"))?),
            "message.deleted" => Self::Deleted(event.get("deleted_ts").str_nonempty()?.to_string()),
            _ => return None,
        };
        Some((channel, update))
    }
}

/// Replaces the messages in the newest page and preserves previously loaded history.
/// Edits and deletes can also reach rows outside that page.
pub fn merge_history(history: &mut Vec<Message>, mut newest: Vec<Message>, updates: Vec<MessageUpdate>) {
    for update in updates {
        match update {
            MessageUpdate::Edited(message) => {
                if let Some(row) = history.iter_mut().find(|row| row.ts == message.ts) {
                    *row = message;
                }
            }
            MessageUpdate::Deleted(ts) => {
                history.retain(|row| row.ts != ts);
                newest.retain(|row| row.ts != ts);
            }
        }
    }
    history.retain(|row| newest.iter().all(|new| new.ts != row.ts));
    history.append(&mut newest);
    history.sort_by(|a, b| b.ts.cmp(&a.ts));
}

pub fn send_changed(result: &Json) -> bool {
    result.get("workspaceChanged").bool_is(true)
}
