//! The server's WhatsApp account, chat and message records.

use crate::{Json, browser::base64_decode};

pub const MAX_PAGE_OFFSET: i32 = 100_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Account {
    pub id: String,
    pub status: String,
    pub name: String,
}

impl Account {
    pub fn parse(row: &Json) -> Option<Self> {
        let id = row.get("id").str_nonempty()?.to_owned();
        let me = row.get("me");
        let name = me.get("name").str_nonempty().or_else(|| me.get("id").str_nonempty()).unwrap_or(&id).to_owned();
        Some(Self { id, status: row.get("status").str_nonempty()?.to_owned(), name })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Accounts {
    pub configured: bool,
    pub accounts: Vec<Account>,
}

impl Accounts {
    pub fn parse(result: &Json) -> Option<Self> {
        Some(Self {
            configured: result.get("configured").as_bool()?,
            accounts: result.get("accounts").as_array()?.iter().filter_map(Account::parse).collect(),
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Conversation {
    pub id: String,
    pub name: String,
    pub unread_count: Option<i32>,
}

impl Conversation {
    pub fn list(result: &Json) -> Option<Vec<Self>> {
        Some(result.get("conversations").as_array()?.iter().filter_map(|row| {
            let id = row.get("id").str_nonempty()?.to_owned();
            let name = row.get("name").str_nonempty().unwrap_or(&id).to_owned();
            let unread_count = row.get("unreadCount").int_or(-1);
            Some(Self { id, name, unread_count: (unread_count >= 0).then_some(unread_count) })
        }).collect())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Media {
    pub mimetype: String,
    pub filename: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Message {
    pub id: String,
    pub timestamp: f64,
    pub sender: String,
    pub from_me: bool,
    pub text: String,
    pub media: Option<Media>,
}

impl Message {
    pub fn parse(row: &Json) -> Option<Self> {
        let media = row.get("media");
        Some(Self {
            id: row.get("id").str_nonempty()?.to_owned(),
            timestamp: row.get("timestamp").num_or(0.0),
            sender: row.get("participant").str_nonempty().unwrap_or(row.get("from").str_or("")).to_owned(),
            from_me: row.get("fromMe").as_bool().unwrap_or(false),
            text: row.get("text").str_or("").to_owned(),
            media: row.get("hasMedia").as_bool().unwrap_or(false).then(|| Media {
                mimetype: media.get("mimetype").str_or("").to_owned(),
                filename: media.get("filename").str_or("").to_owned(),
            }),
        })
    }

    pub fn list(result: &Json) -> Option<Vec<Self>> {
        Some(result.get("messages").as_array()?.iter().filter_map(Self::parse).collect())
    }
}

pub fn next_offset(result: &Json) -> Option<i32> {
    let offset = result.get("nextOffset").int_or(0);
    (1..=MAX_PAGE_OFFSET).contains(&offset).then_some(offset)
}

pub fn qr_png(result: &Json) -> Option<Vec<u8>> {
    if result.get("mimetype").str()? != "image/png" {
        return None;
    }
    base64_decode(result.get("data").str_nonempty()?.as_bytes())
}
