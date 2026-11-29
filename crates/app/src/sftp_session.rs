//! Placeholder for app/sftp_session.c (being ported by helper remote-2).

/// Sessions connecting or connected, which closing the app ends (C `sftp_live_count`).
pub fn live_count() -> usize {
    0
}

/// This process's environment with ssh pointed at Briareus.exe for its prompts, as a CreateProcessW environment block
/// (UTF-16, double-NUL-terminated) (C `sftp_child_environment`); `None` to inherit the parent's.
pub fn child_environment() -> Option<Vec<u16>> {
    None
}
