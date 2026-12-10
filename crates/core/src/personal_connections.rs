//! The public state returned by the personal connection routes.

use crate::json::Json;

#[derive(Debug, PartialEq, Eq)]
pub enum PersonalConnection {
    Disconnected,
    Connected { detail: Option<String> },
}

impl PersonalConnection {
    pub fn github(value: &Json) -> Option<Self> {
        Self::parse(value, "login")
    }

    pub fn home_assistant(value: &Json) -> Option<Self> {
        Self::parse(value, "url")
    }

    fn parse(value: &Json, field: &str) -> Option<Self> {
        Some(if value.get("connected").as_bool()? {
            Self::Connected { detail: value.get(field).dup_nonempty() }
        } else {
            Self::Disconnected
        })
    }
}
