//! Responses used by the server administration forms.

use crate::json::Json;

#[derive(Debug)]
pub struct User {
    pub id: i32,
    pub name: String,
    pub role: String,
    pub disabled: bool,
}

pub fn users(response: &Json) -> Option<Vec<User>> {
    response.get("users").as_array()?.iter().map(|row| {
        Some(User {
            id: positive_id(row.get("id"))?,
            name: row.get("name").dup_nonempty()?,
            role: row.get("role").dup_str()?,
            disabled: row.get("disabled").bool_is(true),
        })
    }).collect()
}

fn positive_id(value: &Json) -> Option<i32> {
    let id = value.int_or(0);
    (id > 0 && value.num() == Some(f64::from(id))).then_some(id)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ShareKind {
    Project,
    SshServer,
}

impl ShareKind {
    pub fn key(self) -> &'static str {
        match self {
            Self::Project => "project",
            Self::SshServer => "sshServer",
        }
    }

    pub fn list_call(self) -> &'static str {
        match self {
            Self::Project => "settings_projects",
            Self::SshServer => "settings_ssh_servers",
        }
    }
}

#[derive(Clone)]
pub struct ShareResource {
    pub kind: ShareKind,
    pub id: String,
    pub label: String,
}

impl ShareResource {
    pub fn args(&self) -> Json {
        let mut args = Json::object();
        args.set("kind", self.kind.key());
        args.set("id", self.id.as_str());
        args
    }

    pub fn shared_users(&self, response: &Json) -> Option<Vec<i32>> {
        response.get("shares").as_array()?.iter()
            .filter(|row| row.get("kind").str() == Some(self.kind.key()) && row.get("id").str() == Some(self.id.as_str()))
            .map(|row| positive_id(row.get("userId")))
            .collect()
    }

    pub fn saved_users(&self, response: &Json) -> Option<Vec<i32>> {
        if response.get("kind").str()? != self.kind.key() || response.get("id").str()? != self.id {
            return None;
        }
        response.get("userIds").as_array()?.iter().map(positive_id).collect()
    }
}

pub fn share_resources(kind: ShareKind, response: &Json) -> Option<Vec<ShareResource>> {
    let (key, fallback) = match kind {
        ShareKind::Project => ("projects", "repo"),
        ShareKind::SshServer => ("servers", "host"),
    };
    response.get(key).as_array()?.iter().map(|row| {
        let id = row.get("id").num().filter(|id| *id > 0.0 && id.fract() == 0.0).map(|id| format!("{id:.0}"))?;
        let label = row.get("label").str_nonempty().or_else(|| row.get(fallback).str_nonempty()).unwrap_or(&id).to_string();
        Some(ShareResource { kind, id, label })
    }).collect()
}

pub struct ActiveWork {
    pub title: String,
    pub status: String,
}

pub struct Maintenance {
    pub draining: bool,
    pub ready: bool,
    pub active: Vec<ActiveWork>,
    pub ssh_running: i32,
}

impl Maintenance {
    pub fn parse(response: &Json) -> Option<Self> {
        let active = response.get("active").as_array()?.iter().map(|row| {
            Some(ActiveWork {
                title: row.get("title").str_nonempty().or_else(|| row.get("id").str_nonempty())?.to_string(),
                status: row.get("status").dup_str()?,
            })
        }).collect::<Option<_>>()?;
        Some(Self {
            draining: response.get("draining").as_bool()?,
            ready: response.get("ready").as_bool()?,
            active,
            ssh_running: response.get("sshRunning").num().map(|n| n as i32)?,
        })
    }
}

pub struct PromptTemplate {
    pub id: String,
    pub label: String,
    pub hint: Option<String>,
    pub built_in: String,
}

pub struct PromptTemplates {
    pub catalog: Vec<PromptTemplate>,
    pub values: Json,
}

impl PromptTemplates {
    pub fn parse(response: &Json) -> Option<Self> {
        let catalog = response.get("catalog").as_array()?.iter().map(|row| {
            Some(PromptTemplate {
                id: row.get("id").dup_nonempty()?,
                label: row.get("label").dup_nonempty()?,
                hint: row.get("hint").dup_nonempty(),
                built_in: row.get("builtIn").dup_str()?,
            })
        }).collect::<Option<_>>()?;
        Some(Self { catalog, values: template_values(response.get("templates").at(0))? })
    }

    pub fn text<'a>(&'a self, template: &'a PromptTemplate) -> &'a str {
        self.values.get(&template.id).str_nonempty().unwrap_or(&template.built_in)
    }
}

fn template_values(row: &Json) -> Option<Json> {
    let values = row.get("values");
    values.is_object().then(|| values.clone())
}

pub fn saved_templates(response: &Json) -> Option<Json> {
    template_values(response.get("templates"))
}

pub struct CiRates {
    pub currency: String,
    pub groups: Json,
}

impl CiRates {
    pub fn parse(response: &Json) -> Option<Self> {
        let groups = response.get("groups");
        groups.as_object()?;
        Some(Self { currency: response.get("currency").dup_nonempty()?, groups: groups.clone() })
    }
}

pub fn runner_groups(response: &Json) -> Option<Vec<String>> {
    Some(response.get("runnerGroups").as_array()?.iter().filter_map(|row| row.get("runnerGroup").dup_nonempty()).collect())
}

pub struct Workspace {
    pub slot: String,
    pub repo: String,
    pub branch: Option<String>,
    pub dirty: bool,
    pub setup_recorded: bool,
    pub vendor: bool,
    pub node_modules: bool,
    pub claimed_by: Option<String>,
    pub error: Option<String>,
}

pub fn workspaces(response: &Json) -> Option<Vec<Workspace>> {
    response.get("workspaces").as_array()?.iter().map(|row| {
        let claimant = row.get("claimedBy");
        Some(Workspace {
            slot: row.get("slot").dup_nonempty()?,
            repo: row.get("repo").str_or("").to_string(),
            branch: row.get("branch").dup_nonempty(),
            dirty: row.get("dirty").bool_is(true),
            setup_recorded: row.get("setup").is_object(),
            vendor: row.get("vendor").bool_is(true),
            node_modules: row.get("nodeModules").bool_is(true),
            claimed_by: claimant.is_object().then(|| {
                claimant.get("title").str_nonempty().or_else(|| claimant.get("id").str_nonempty()).unwrap_or("Session").to_string()
            }),
            error: row.get("error").dup_nonempty(),
        })
    }).collect()
}

pub fn workspace_action_slot(response: &Json) -> Option<&str> {
    response.get("slot").str_nonempty()
}

pub struct ProjectRun {
    pub state: String,
    pub when_ms: Option<i64>,
    pub detail: Option<String>,
}

impl ProjectRun {
    pub fn parse(response: &Json) -> Option<Option<Self>> {
        let status = response.as_object()?.get("status")?;
        if status.is_null() {
            return Some(None);
        }
        let mut run = Self {
            state: status.get("state").dup_nonempty()?,
            when_ms: status.get("startedAt").num().map(|n| n as i64),
            detail: None,
        };
        // A running backup can inherit the previous run's finishedAt, reason and error.
        if !run.running() {
            run.when_ms = status.get("finishedAt").num().map(|n| n as i64).or(run.when_ms);
            run.detail = status.get("error").dup_nonempty().or_else(|| status.get("reason").dup_nonempty());
        }
        Some(Some(run))
    }

    pub fn running(&self) -> bool {
        matches!(self.state.as_str(), "running" | "waiting")
    }
}
