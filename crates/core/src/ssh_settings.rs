//! Port of core/ssh_settings.c: the write-only passwords of an SSH server's Settings form. Drafts are erased from
//! memory when replaced or dropped.

use crate::json::Json;

pub const SSH_PASSWORD: usize = 0;
pub const SSH_SUDO_PASSWORD: usize = 1;
pub const SSH_SECRET_COUNT: usize = 2;
/// The body keys that carry each secret.
pub const SSH_SECRET_KEYS: [&str; SSH_SECRET_COUNT] = ["password", "sudoPassword"];
/// The read-only row flags that say a secret is stored.
pub const SSH_SECRET_FLAGS: [&str; SSH_SECRET_COUNT] = ["hasPassword", "hasSudoPassword"];

/// Overwrites a string's bytes with zeros (which keeps it valid UTF-8) and empties it.
pub fn wipe_string(s: &mut String) {
    // SAFETY: zero bytes are valid UTF-8, so the string stays well-formed throughout.
    for b in unsafe { s.as_bytes_mut() } {
        // SAFETY: a valid, aligned pointer to a byte we own; volatile so the store is not optimised away.
        unsafe { std::ptr::write_volatile(b, 0) };
    }
    s.clear();
}

/// Overwrites a byte buffer with zeros and empties it (`ssh_secret_free`).
pub fn wipe_bytes(v: &mut Vec<u8>) {
    for b in v.iter_mut() {
        // SAFETY: a valid, aligned pointer to a byte we own; volatile so the store is not optimised away.
        unsafe { std::ptr::write_volatile(b, 0) };
    }
    v.clear();
}

#[derive(Debug, Default)]
pub struct SshSecret {
    /// The server takes this secret (its row has the flag).
    pub offered: bool,
    /// The server says one is stored.
    pub stored: bool,
    /// The person asked for the stored one to be removed.
    pub remove: bool,
    /// The typed draft; erased when replaced or dropped.
    text: String,
    /// Counts every change of the draft, so a save clears only what it sent.
    pub revision: u64,
}

impl SshSecret {
    pub fn text(&self) -> &str {
        &self.text
    }
    pub fn bytes(&self) -> usize {
        self.text.len()
    }
}

impl Drop for SshSecret {
    fn drop(&mut self) {
        wipe_string(&mut self.text);
    }
}

#[derive(Debug, Default)]
pub struct SshSecrets {
    pub fields: [SshSecret; SSH_SECRET_COUNT],
}

impl SshSecrets {
    /// New forms infer each capability from `rows` (the other servers); only a known empty list assumes both.
    pub fn new(row: &Json, rows: &Json, fresh: bool) -> SshSecrets {
        let mut s = SshSecrets::default();
        for (f, v) in s.fields.iter_mut().enumerate() {
            let flag = SSH_SECRET_FLAGS[f];
            v.offered = row.has_key(flag);
            v.stored = !fresh && row.get(flag).bool_is(true);
            let Some(list) = rows.as_array() else { continue };
            if !fresh || v.offered {
                continue;
            }
            v.offered = list.is_empty() || list.iter().any(|r| r.has_key(flag));
        }
        s
    }
    /// Replaces a draft. A draft is kept after a response loses capability; it must never be sent to that server.
    pub fn set(&mut self, field: usize, text: &str) {
        let Some(v) = self.fields.get_mut(field) else { return };
        wipe_string(&mut v.text);
        v.text.push_str(text);
        if !v.text.is_empty() {
            v.remove = false;
        }
        v.revision += 1;
    }
    /// Asks for (or stops asking for) removal of a stored secret, clearing the draft.
    pub fn toggle(&mut self, field: usize) {
        if !self.fields.get(field).is_some_and(|v| v.offered) {
            return;
        }
        let remove = !self.fields[field].remove;
        self.set(field, "");
        self.fields[field].remove = remove;
    }
    pub fn changed(&self) -> bool {
        self.fields.iter().any(|v| !v.text.is_empty() || v.remove)
    }
    /// Strips read-only flags and includes only offered changes. The error never contains values.
    pub fn body(&self, body: &mut Json) -> Result<(), String> {
        for f in 0..SSH_SECRET_COUNT {
            body.remove(SSH_SECRET_KEYS[f]);
            body.remove(SSH_SECRET_FLAGS[f]);
        }
        for (f, v) in self.fields.iter().enumerate() {
            if !v.offered {
                continue;
            }
            if v.remove {
                body.set(SSH_SECRET_KEYS[f], "");
                continue;
            }
            if v.text.is_empty() {
                continue;
            }
            if v.text.len() > 1023 || v.text.contains(['\0', '\r', '\n']) {
                return Err("Passwords must be at most 1023 UTF-8 bytes without NUL or line breaks.".into());
            }
            body.set(SSH_SECRET_KEYS[f], v.text.as_str());
        }
        Ok(())
    }
    /// After a save: the saved flags come only from the response `row`. Only acknowledged drafts at the `revisions`
    /// they were sent at are cleared. False when the server did not confirm every secret `sent`.
    pub fn saved(&mut self, row: &Json, sent: &Json, revisions: [u64; SSH_SECRET_COUNT]) -> bool {
        let mut confirmed = true;
        for f in 0..SSH_SECRET_COUNT {
            let flag = SSH_SECRET_FLAGS[f];
            let value = sent.get(SSH_SECRET_KEYS[f]).str();
            let v = &mut self.fields[f];
            v.offered = row.has_key(flag);
            v.stored = row.get(flag).bool_is(true);
            let accepted = value.is_none_or(|s| row.get(flag).bool_is(!s.is_empty()));
            confirmed &= accepted;
            if value.is_some() && accepted && v.revision == revisions[f] {
                self.set(f, "");
                self.fields[f].remove = false;
            }
        }
        confirmed
    }
    /// The revisions of the drafts now, to pass to [`SshSecrets::saved`] after sending them.
    pub fn revisions(&self) -> [u64; SSH_SECRET_COUNT] {
        [self.fields[0].revision, self.fields[1].revision]
    }
    /// A copy for another form (`ssh_secrets_clone`): capabilities and typed drafts, never stored flags or removal
    /// requests.
    pub fn clone_drafts(&self) -> SshSecrets {
        let mut copy = SshSecrets::default();
        for f in 0..SSH_SECRET_COUNT {
            copy.fields[f].offered = self.fields[f].offered;
            if self.fields[f].offered && !self.fields[f].text.is_empty() {
                let text = self.fields[f].text.clone();
                copy.set(f, &text);
                let mut text = text;
                wipe_string(&mut text);
            }
        }
        copy
    }
}

/// Erases password values in a transient JSON object before its normal release.
pub fn ssh_secrets_scrub(body: &mut Json) {
    for key in SSH_SECRET_KEYS {
        if let Some(Json::String(s)) = body.get_mut(key) {
            // SAFETY: zero bytes are valid UTF-8.
            for b in unsafe { s.as_bytes_mut() } {
                // SAFETY: a valid pointer to a byte we own.
                unsafe { std::ptr::write_volatile(b, 0) };
            }
        }
    }
}
