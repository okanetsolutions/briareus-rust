//! Project memory rows and the admin health report.

use crate::json::Json;

pub const MEMORY_TYPES: [&str; 4] = ["user", "feedback", "project", "reference"];
pub const NAME_LIMIT: usize = 120;
pub const DESCRIPTION_LIMIT: usize = 255;
pub const BODY_LIMIT: usize = 8000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemoryContent {
    pub name: String,
    pub kind: String,
    pub description: String,
    pub body: String,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Memory {
    pub id: i64,
    pub repo: String,
    pub content: MemoryContent,
}

fn memory_id(value: &Json) -> Option<i64> {
    let id = value.num()?;
    (id > 0.0 && id <= 9_007_199_254_740_991.0 && id.fract() == 0.0).then_some(id as i64)
}

impl Memory {
    fn parse(row: &Json) -> Option<Self> {
        Some(Self {
            id: memory_id(row.get("id"))?,
            repo: row.get("repo").dup_nonempty()?,
            content: MemoryContent {
                name: row.get("name").dup_nonempty()?,
                kind: row.get("type").dup_nonempty().unwrap_or_else(|| "project".into()),
                description: row.get("description").str_or("").to_string(),
                body: row.get("body").dup_str()?,
            },
        })
    }
}

pub fn memory_list(answer: &Json) -> Option<Vec<Memory>> {
    Some(answer.get("memories").as_array()?.iter().filter_map(Memory::parse).collect())
}

#[derive(Debug)]
pub struct MemoryHealthRow {
    pub memory: Memory,
    pub archived: bool,
    pub verified_at: Option<String>,
    pub revision: String,
    pub needs_verification: bool,
}

impl MemoryHealthRow {
    fn parse(row: &Json) -> Option<Self> {
        Some(Self {
            memory: Memory::parse(row)?,
            archived: row.get("archived").bool_is(true),
            verified_at: row.get("verifiedAt").dup_nonempty(),
            revision: row.get("revision").dup_nonempty()?,
            needs_verification: row.get("needsVerification").bool_is(true),
        })
    }
}

#[derive(Debug)]
pub struct MemoryDuplicate {
    pub ids: [i64; 2],
    pub similarity: f64,
}

impl MemoryDuplicate {
    fn parse(row: &Json) -> Option<Self> {
        let [first, second] = row.get("ids").as_array()?.as_slice() else { return None };
        Some(Self {
            ids: [memory_id(first)?, memory_id(second)?],
            similarity: row.get("similarity").num()?,
        })
    }
}

#[derive(Debug)]
pub struct MemoryHealth {
    pub memories: Vec<MemoryHealthRow>,
    pub duplicates: Vec<MemoryDuplicate>,
}

impl MemoryHealth {
    pub fn parse(answer: &Json) -> Option<Self> {
        Some(Self {
            memories: answer.get("memories").as_array()?.iter().filter_map(MemoryHealthRow::parse).collect(),
            duplicates: answer.get("duplicates").as_array()?.iter().filter_map(MemoryDuplicate::parse).collect(),
        })
    }
}
