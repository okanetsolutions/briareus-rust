//! The server's WhatsApp accounts and their pairing QR code.

use crate::{Json, browser::base64_decode};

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

pub fn qr_png(result: &Json) -> Option<Vec<u8>> {
    if result.get("mimetype").str()? != "image/png" {
        return None;
    }
    base64_decode(result.get("data").str_nonempty()?.as_bytes())
}
