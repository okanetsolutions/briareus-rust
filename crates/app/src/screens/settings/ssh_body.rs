//! Port of app/screen_settings_ssh_body.c: the body an SSH server's save sends, or why it cannot be sent.

use super::SSH_FIELDS;
use super::internal::*;
use super::ssh::SshForm;
use super::ssh_fields::{SSH_PICK_KEYS, field_tab};
use super::ssh_secrets::secret_text;
use briareus_core::json::Json;
use briareus_core::ssh_settings::{ssh_secrets_scrub, wipe_string};
use briareus_core::strutil::trim;

impl SshForm {
    /// The body a save sends; `Err` with why when a field cannot be sent as it is (C `screen_settings_ssh_body`).
    pub(crate) fn body(&mut self) -> Result<Json, String> {
        self.error_tab = ST_SERVER;
        let mut body = if self.row.is_object() { self.row.clone() } else { Json::object() };
        body.remove("id");
        body.remove("monitoringEnabled");
        body.remove("hasDbCredentials");
        body.remove("dbUsername");
        body.remove("dbPassword");
        let db_offered = Self::db_offered();
        if !db_offered {
            body.remove("dbHost");
            body.remove("dbPort");
        }
        for f in 0..S_COUNT {
            if f == S_PASSWORD || f == S_SUDO_PASSWORD {
                continue;
            }
            let Some(edit) = self.edits[f] else { continue };
            if field_tab(f) == ST_DATABASE && !db_offered {
                continue;
            }
            if f == S_DBPASS {
                // Left empty, the stored password stays.
                let mut t = secret_text(edit);
                if !t.is_empty() {
                    body.set("dbPassword", t.as_str());
                }
                wipe_string(&mut t);
                continue;
            }
            let text = edit_text(edit);
            let t = trim(&text);
            if f == S_DBUSER {
                // Sent only when it changed: the server keeps the password with a new username, and empty clears the
                // login.
                let saved = self.ssh_text(f);
                if t != saved && (!t.is_empty() || self.db_user.is_some() || self.row.get("dbUsername").str().is_some()) {
                    body.set("dbUsername", t);
                }
            } else if f == S_DBPORT && t.is_empty() {
                body.remove("dbPort"); // the server's own default, 3306
            } else if SSH_FIELDS[f].kind == FieldKind::Number {
                let port = t.parse::<i64>().ok().filter(|p| (1..=65535).contains(p));
                let Some(port) = port else {
                    self.error_tab = field_tab(f);
                    return Err(if f == S_DBPORT { "Enter a database port from 1 to 65535." } else { "Enter a port from 1 to 65535." }.to_string());
                };
                body.set_num(SSH_FIELDS[f].key, port as f64);
            } else {
                body.set(SSH_FIELDS[f].key, t);
            }
        }
        for (p, key) in SSH_PICK_KEYS.iter().enumerate() {
            body.set(key, self.picks[p].as_deref().unwrap_or(""));
        }
        body.set_bool("enabled", self.enabled);
        let empty = |body: &Json, key: &str| body.get(key).str().is_none_or(str::is_empty);
        let mut missing = None;
        if empty(&body, "repo") {
            missing = Some("Choose the project whose sessions may use this server.");
        } else if empty(&body, "host") {
            missing = Some("Enter the host: a hostname or an IP address.");
        } else if empty(&body, "username") {
            missing = Some("Enter the username to connect as.");
        } else if body.get("dbPassword").str_nonempty().is_some() {
            // A password goes with a username: the one typed, else the one stored.
            let no_user = match (body.get("dbUsername").str(), &self.db_user) {
                (Some(user), _) => user.is_empty(),
                (None, None) => !self.has_login(),
                (None, Some(stored)) => stored.is_empty(),
            };
            if no_user {
                missing = Some("A database password needs a database username.");
                self.error_tab = ST_DATABASE;
            }
        }
        if let Some(missing) = missing {
            return Err(missing.to_string());
        }
        if let Err(why) = self.secrets.body(&mut body) {
            ssh_secrets_scrub(&mut body);
            return Err(why);
        }
        Ok(body)
    }
}
