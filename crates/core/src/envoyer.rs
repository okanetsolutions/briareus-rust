//! Fields used from Envoyer's proxied responses and the public account records.

use crate::json::Json;

fn id(row: &Json) -> Option<i64> {
    let n = row.get("id").num()?;
    ((1.0..=9_007_199_254_740_991.0).contains(&n) && n.fract() == 0.0).then_some(n as i64)
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Account {
    pub id: i64,
    pub label: String,
    pub repo: String,
}

impl Account {
    pub fn parse(row: &Json) -> Option<Self> {
        let id = id(row)?;
        Some(Self {
            id,
            label: row.get("label").str_or("").to_string(),
            repo: row.get("repo").str_or("").to_string(),
        })
    }

    pub fn parse_list(result: &Json) -> Vec<Self> {
        result.get("accounts").items().iter().filter_map(Self::parse).collect()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Project {
    pub id: i64,
    pub name: String,
    pub repository: String,
    pub branch: String,
}

impl Project {
    pub fn parse(row: &Json) -> Option<Self> {
        let id = id(row)?;
        Some(Self {
            id,
            name: row.get("name").str_nonempty().map_or_else(|| format!("Project #{id}"), str::to_string),
            repository: row.get("plain_repository").str_or("").to_string(),
            branch: row.get("branch").str_or("").to_string(),
        })
    }

    pub fn parse_list(result: &Json) -> Vec<Self> {
        result.get("projects").items().iter().filter_map(Self::parse).collect()
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Server {
    pub name: String,
    pub host: String,
    pub status: String,
}

impl Server {
    pub fn parse_list(result: &Json) -> Vec<Self> {
        result.get("servers").items().iter().filter_map(|row| {
            Some(Self {
                name: row.get("name").str_nonempty()?.to_string(),
                host: row.get("ip_address").str_or("").to_string(),
                status: row.get("connection_status").str_or("").to_string(),
            })
        }).collect()
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Deployment {
    pub id: i64,
    pub status: String,
    pub branch: String,
    pub hash: String,
    pub author: String,
    pub message: String,
    pub created_at: String,
    pub updated_at: String,
    pub processes: Vec<Process>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Process {
    pub name: String,
    pub server: String,
    pub status: String,
}

impl Deployment {
    pub fn parse(row: &Json) -> Option<Self> {
        let id = id(row)?;
        Some(Self {
            id,
            status: row.get("status").str_or("").to_string(),
            branch: row.get("commit_branch").str_or("").to_string(),
            hash: row.get("commit_hash").str_or("").to_string(),
            author: row.get("commit_author").str_or("").to_string(),
            message: row.get("commit_message").str_or("").to_string(),
            created_at: row.get("created_at").str_or("").to_string(),
            updated_at: row.get("updated_at").str_or("").to_string(),
            processes: row.get("processes").items().iter().filter_map(|p| {
                Some(Process {
                    name: p.get("name").str_nonempty()?.to_string(),
                    server: p.get("server_name").str_or("").to_string(),
                    status: p.get("status").str_or("").to_string(),
                })
            }).collect(),
        })
    }

    pub fn parse_list(result: &Json) -> Vec<Self> {
        result.get("deployments").items().iter().filter_map(Self::parse).collect()
    }
}
