//! The deployment service's configuration, attempts, history and plans.

use crate::json::Json;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    pub environment: String,
    pub workflow: String,
    pub workflow_ref: String,
    pub source_ref: String,
    pub revision_input: String,
    pub health_url: String,
    pub require_checks: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            environment: String::new(),
            workflow: String::new(),
            workflow_ref: String::new(),
            source_ref: String::new(),
            revision_input: String::new(),
            health_url: String::new(),
            require_checks: true,
        }
    }
}

impl Config {
    pub fn parse(row: &Json) -> Option<Self> {
        Some(Self {
            environment: row.get("environment").str_nonempty()?.to_string(),
            workflow: row.get("workflow").str_nonempty()?.to_string(),
            workflow_ref: row.get("workflowRef").str_nonempty()?.to_string(),
            source_ref: row.get("sourceRef").str_nonempty()?.to_string(),
            revision_input: row.get("revisionInput").str_nonempty()?.to_string(),
            health_url: row.get("healthUrl").str_or("").to_string(),
            require_checks: !row.get("requireChecks").bool_is(false),
        })
    }

    pub fn body(&self) -> Json {
        let mut body = Json::object();
        body.set("environment", self.environment.as_str());
        body.set("workflow", self.workflow.as_str());
        body.set("workflowRef", self.workflow_ref.as_str());
        body.set("sourceRef", self.source_ref.as_str());
        body.set("revisionInput", self.revision_input.as_str());
        body.set("healthUrl", self.health_url.as_str());
        body.set_bool("requireChecks", self.require_checks);
        body
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Attempt {
    pub sha: String,
    pub environment: String,
    pub at: String,
    pub state: String,
    pub acknowledged: bool,
    pub url: String,
}

impl Attempt {
    pub fn parse(row: &Json) -> Option<Self> {
        Some(Self {
            sha: row.get("sha").str_nonempty()?.to_string(),
            environment: row.get("environment").str_or("").to_string(),
            at: row.get("at").str_or("").to_string(),
            state: row.get("state").str_or("").to_string(),
            acknowledged: row.get("acknowledged").bool_is(true),
            url: row.get("url").str_or("").to_string(),
        })
    }
}

#[derive(Debug, Default)]
pub struct Settings {
    pub config: Option<Config>,
    pub attempt: Option<Attempt>,
}

impl Settings {
    pub fn parse(result: &Json) -> Self {
        Self { config: Config::parse(result.get("config")), attempt: Attempt::parse(result.get("attempt")) }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct HistoryEntry {
    pub environment: String,
    pub sha: String,
    pub state: String,
    pub at: String,
    pub log_url: String,
}

impl HistoryEntry {
    pub fn parse_list(result: &Json) -> Vec<Self> {
        result.get("history").items().iter().filter_map(|row| {
            Some(Self {
                environment: row.get("environment").str_or("").to_string(),
                sha: row.get("sha").str_nonempty()?.to_string(),
                state: row.get("state").str_or("").to_string(),
                at: row.get("createdAt").str_or("").to_string(),
                log_url: row.get("logUrl").str_or("").to_string(),
            })
        }).collect()
    }
}

#[derive(Debug)]
pub struct Plan {
    pub id: String,
    pub sha: String,
    pub config: Config,
    pub checks_passed: bool,
}

impl Plan {
    pub fn parse(result: &Json) -> Option<Self> {
        Some(Self {
            id: result.get("id").str_nonempty()?.to_string(),
            sha: result.get("sha").str_nonempty()?.to_string(),
            config: Config::parse(result.get("config"))?,
            checks_passed: result.get("checksPassed").as_bool()?,
        })
    }
}
