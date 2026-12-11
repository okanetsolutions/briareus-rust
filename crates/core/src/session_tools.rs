//! Wire data used by the conversation's session tools.

use crate::json::Json;

pub struct SideAnswer {
    pub id: String,
    pub text: String,
    pub is_error: bool,
}

impl SideAnswer {
    pub fn parse(value: &Json) -> Option<Self> {
        Some(Self {
            id: value.get("id").dup_nonempty()?,
            text: value.get("text").dup_str()?,
            is_error: value.get("isError").bool_is(true),
        })
    }
}

pub enum AlarmSchedule {
    Once(String),
    Daily { time: String, time_zone: String },
}

impl AlarmSchedule {
    pub fn from_input(value: &str, daily: bool) -> Option<Self> {
        if daily {
            let mut fields = value.split_whitespace();
            let (time, time_zone) = (fields.next()?, fields.next()?);
            fields.next().is_none().then(|| Self::Daily { time: time.into(), time_zone: time_zone.into() })
        } else {
            Some(Self::Once(value.trim().to_string()))
        }
    }

    fn parse(value: &Json) -> Option<Self> {
        match value.get("type").str()? {
            "once" => Some(Self::Once(value.get("at").dup_nonempty()?)),
            "daily" => Some(Self::Daily { time: value.get("time").dup_nonempty()?, time_zone: value.get("timeZone").dup_nonempty()? }),
            _ => None,
        }
    }

    pub fn json(&self) -> Json {
        let mut value = Json::object();
        match self {
            Self::Once(at) => {
                value.set_str("type", Some("once"));
                value.set_str("at", Some(at));
            }
            Self::Daily { time, time_zone } => {
                value.set_str("type", Some("daily"));
                value.set_str("time", Some(time));
                value.set_str("timeZone", Some(time_zone));
            }
        }
        value
    }
}

pub struct Alarm {
    pub id: String,
    pub prompt: String,
    pub schedule: AlarmSchedule,
    pub enabled: bool,
    pub pending_at: Option<String>,
}

impl Alarm {
    pub fn parse(value: &Json) -> Option<Self> {
        Some(Self {
            id: value.get("id").dup_nonempty()?,
            prompt: value.get("prompt").dup_str()?,
            schedule: AlarmSchedule::parse(value.get("schedule"))?,
            enabled: value.get("enabled").bool_is(true),
            pending_at: value.get("pendingAt").dup_nonempty(),
        })
    }
}

pub fn alarms_parse(value: &Json) -> Option<Vec<Alarm>> {
    value.get("alarms").as_array().map(|alarms| alarms.iter().filter_map(Alarm::parse).collect())
}

pub struct RecoveryReport {
    pub status: String,
    pub expected_branch: Option<String>,
    pub branch: Option<String>,
    pub head: Option<String>,
    pub changes: String,
    pub reason: String,
    pub resume_fingerprint: Option<String>,
}

impl RecoveryReport {
    pub fn parse(value: &Json) -> Option<Self> {
        Some(Self {
            status: value.get("status").dup_nonempty()?,
            expected_branch: value.get("expectedBranch").dup_nonempty(),
            branch: value.get("branch").dup_nonempty(),
            head: value.get("head").dup_nonempty(),
            changes: value.get("changes").str_or("").to_string(),
            reason: value.get("reason").str_or("").to_string(),
            resume_fingerprint: value.get("fingerprint").dup_nonempty().filter(|_| value.get("canResume").bool_is(true)),
        })
    }
}

pub struct PublishedFile {
    pub name: String,
    pub url: String,
}

impl PublishedFile {
    pub fn parse(value: &Json) -> Option<Self> {
        Some(Self { name: value.get("name").dup_nonempty()?, url: value.get("url").dup_nonempty()? })
    }
}

pub struct TaskSession {
    pub title: String,
    pub status: String,
}

pub struct TaskHistory {
    pub sessions: Vec<TaskSession>,
    pub cost_usd: Option<f64>,
}

impl TaskHistory {
    pub fn parse(value: &Json) -> Option<Self> {
        let sessions = value.get("sessions").as_array()?.iter().filter_map(|row| Some(TaskSession {
            title: row.get("title").str_nonempty().or_else(|| row.get("id").str_nonempty())?.to_string(),
            status: row.get("status").dup_nonempty()?,
        })).collect();
        Some(Self { sessions, cost_usd: value.get("usage").get("costUsd").num() })
    }
}
