//! Terminal sessions (port of app/terminal.c): ssh.exe in a pseudoconsole (ConPTY), a reader thread per session that
//! hands what it prints to the UI thread through a message-only window, and a child window per session that paints the
//! emulator's grid (`briareus_core::vt`) in a monospace font and turns keys, the mouse and the clipboard into what the
//! program reads. Sessions outlive the screens that show them, until they are closed or the app quits.

use briareus_core::sftp::openssh_terminal_args;
use windows::Win32::System::Registry::{HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
use windows::core::{HSTRING, PCWSTR};

/// What a session connects to (C `TermTarget`). `key` names the registered server, so a second click finds its open
/// session; `group` is the project it belongs to, whose tab lists it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TermTarget {
    pub key: String,
    pub group: String,
    pub label: String,
    pub user: String,
    pub host: String,
    pub port: i32,
}

// MARK: - Targets and the client

fn safe_word(z: &str, extra: &str) -> bool {
    if z.is_empty() || z.starts_with('-') {
        return false;
    }
    z.bytes().all(|c| c.is_ascii_alphanumeric() || c >= 0x80 || extra.as_bytes().contains(&c))
}

/// Why a target cannot be handed to ssh as it is (an empty or option-like host or user, a port out of range); `None`
/// when it can (C `term_target_problem`).
pub fn target_problem(target: &TermTarget) -> Option<String> {
    if target.host.is_empty() {
        return Some("This server has no host.".into());
    }
    // The host and user go to ssh as its arguments: nothing that reads as an option or splits into more than one.
    if !safe_word(&target.host, ".-_:[]%") {
        return Some(format!("The host \u{201C}{}\u{201D} is not a hostname or an IP address ssh can be given.", target.host));
    }
    if target.user.is_empty() {
        return Some("This server has no username.".into());
    }
    if !safe_word(&target.user, ".-_$\\") {
        return Some(format!("The username \u{201C}{}\u{201D} cannot be given to ssh.", target.user));
    }
    if target.port < 1 || target.port > 65535 {
        return Some(format!("The port {} is not from 1 to 65535.", target.port));
    }
    None
}

/// The command line a session runs, for `client` (the full path of ssh.exe) (C `term_command_line`).
pub fn command_line(client: &str, target: &TermTarget) -> String {
    format!("\"{client}\" {}", openssh_terminal_args(&target.user, &target.host, target.port))
}

fn file_exists(path: &str) -> bool {
    let p = std::path::Path::new(path);
    p.exists() && !p.is_dir()
}

fn reg_string(root: HKEY, key: &str, value: &str) -> Option<String> {
    let mut buf = [0u16; 260];
    let mut size = (buf.len() * 2) as u32;
    let key = HSTRING::from(key);
    let value = HSTRING::from(value);
    // SAFETY: the buffer and its size in bytes are passed together.
    let status = unsafe {
        RegGetValueW(root, PCWSTR(key.as_ptr()), PCWSTR(value.as_ptr()), RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr().cast()), Some(&mut size))
    };
    if status.is_err() {
        return None;
    }
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Some(String::from_utf16_lossy(&buf[..len]))
}

/// Git for Windows' own OpenSSH, under its install folder as the registry (or the default path) has it.
fn find_git_client(name: &str) -> Option<String> {
    for root in [HKEY_LOCAL_MACHINE, HKEY_CURRENT_USER] {
        if let Some(dir) = reg_string(root, "SOFTWARE\\GitForWindows", "InstallPath") {
            let path = format!("{dir}\\usr\\bin\\{name}");
            if file_exists(&path) {
                return Some(path);
            }
        }
    }
    let program_files = std::env::var("ProgramFiles").ok().filter(|p| !p.is_empty())?;
    let path = format!("{program_files}\\Git\\usr\\bin\\{name}");
    file_exists(&path).then_some(path)
}

/// The full path of one of OpenSSH's programs (ssh.exe, sftp.exe) (C `term_find_program`). Git for Windows' OpenSSH
/// comes first: Windows' own (9.5) stalls in a pseudoconsole on recent Windows builds, its output and its exit waiting
/// for a key, while Git's streams. Both read ~/.ssh. Then Windows' OpenSSH Client, then whatever PATH finds; `None` when
/// none is installed.
pub fn find_program(name: &str) -> Option<String> {
    if let Some(path) = find_git_client(name) {
        return Some(path);
    }
    if let Ok(root) = std::env::var("SystemRoot") {
        let path = format!("{root}\\System32\\OpenSSH\\{name}");
        if file_exists(&path) {
            return Some(path);
        }
    }
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path).map(|dir| dir.join(name)).find(|p| p.is_file()).map(|p| p.to_string_lossy().into_owned())
}
