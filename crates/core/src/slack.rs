//! The Slack approval queue and public workspace records served by the core.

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
