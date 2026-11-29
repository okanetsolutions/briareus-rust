//! Port of app/screen_settings_ssh_secrets.c: the SSH form's connection check and its password boxes, whose text is
//! read and written through buffers that are erased once used.

use super::internal::{S_PASSWORD, wide};
use super::ssh::{EM_SETCUEBANNER, SshForm};
use super::{SSH_FIELDS, is_store_client, store_device};
use crate::store;
use briareus_core::ssh_settings::SSH_SECRET_COUNT;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{GetWindowTextLengthW, GetWindowTextW, SendMessageW, SetWindowTextW};
use windows::core::PCWSTR;

/// Overwrites a UTF-16 buffer with zeros and empties it (C `ssh_secret_free` on a wide buffer).
pub(crate) fn wipe_wide(w: &mut Vec<u16>) {
    for c in w.iter_mut() {
        // SAFETY: a valid, aligned pointer to an element we own; volatile so the store is not optimised away.
        unsafe { std::ptr::write_volatile(c, 0) };
    }
    w.clear();
}

/// A password box's text; the UTF-16 copy it was read through is erased (C `screen_settings_ssh_secret_text`).
/// The caller erases the result with `wipe_string` once used.
pub(crate) fn secret_text(edit: HWND) -> String {
    // SAFETY: reads the text of a window into a buffer of the length it reports.
    let mut w = unsafe {
        let length = GetWindowTextLengthW(edit).max(0) as usize;
        let mut w = vec![0u16; length + 1];
        let got = GetWindowTextW(edit, &mut w).max(0) as usize;
        w.truncate(got.min(length));
        w
    };
    let text = String::from_utf16_lossy(&w);
    wipe_wide(&mut w);
    text
}

/// Sets a password box's text through a UTF-16 copy that is erased after (C `screen_settings_ssh_set_secret`).
pub(crate) fn set_secret(edit: HWND, text: &str) {
    let mut w = wide(text);
    // SAFETY: the buffer is NUL-terminated and outlives the call.
    unsafe {
        let _ = SetWindowTextW(edit, PCWSTR(w.as_ptr()));
    }
    wipe_wide(&mut w);
}

/// Sets an edit's cue banner.
pub(crate) fn set_cue(edit: HWND, cue: &str) {
    let w = wide(cue);
    // SAFETY: the buffer outlives the call; EM_SETCUEBANNER copies it.
    unsafe {
        SendMessageW(edit, EM_SETCUEBANNER, Some(WPARAM(1)), Some(LPARAM(w.as_ptr() as isize)));
    }
}

impl SshForm {
    /// Whether the form is on the connection it was opened on, with a token that may manage it
    /// (C `screen_settings_ssh_current`).
    pub(crate) fn current(&self) -> bool {
        if !is_store_client(&self.account) || !store::can_manage() {
            return false;
        }
        self.device == store_device()
    }

    /// The password boxes take the drafts held for them (C `screen_settings_ssh_secret_controls`).
    pub(crate) fn secret_controls(&mut self) {
        self.filling = true;
        for f in 0..SSH_SECRET_COUNT {
            let Some(edit) = self.edits[S_PASSWORD + f] else { continue };
            set_secret(edit, self.secrets.fields[f].text());
            self.known[S_PASSWORD + f] = self.text_hash(self.secrets.fields[f].text());
        }
        self.filling = false;
        self.secret_cues();
    }

    /// Each password box's cue says what leaving it empty does (C `screen_settings_ssh_secret_cues`).
    pub(crate) fn secret_cues(&self) {
        for f in 0..SSH_SECRET_COUNT {
            let Some(edit) = self.edits[S_PASSWORD + f] else { continue };
            let v = &self.secrets.fields[f];
            let cue = if v.remove {
                "Removed on save"
            } else if v.stored {
                "Stored; type a new one to replace it"
            } else {
                SSH_FIELDS[S_PASSWORD + f].cue.unwrap_or("")
            };
            set_cue(edit, cue);
        }
    }
}
