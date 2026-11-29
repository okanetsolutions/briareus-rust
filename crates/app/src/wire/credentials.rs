//! TODO(wire): core::credentials. From core/credentials.h: the device token lives in Windows Credential Manager, scoped
//! by canonical server origin; only the origin is saved in the registry (HKCU\Software\Okanet\Briareus), with the
//! app's other small settings.

use briareus_core::strutil::{utf8_to_wide, wide_to_utf8};
use windows::Win32::Foundation::{ERROR_NOT_FOUND, ERROR_SUCCESS};
use windows::Win32::Security::Credentials::{
    CRED_FLAGS, CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredDeleteW, CredFree, CredReadW, CredWriteW,
};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_OPTION_NON_VOLATILE, REG_SZ, REG_VALUE_TYPE, RegCloseKey,
    RegCreateKeyExW, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
};
use windows::core::{PCWSTR, PWSTR};

/// The Credential Manager target of an origin's token.
fn target_for(origin: &str) -> Vec<u16> {
    utf8_to_wide(&format!("Briareus device token:{origin}"))
}

/// The saved token for an origin: `Ok(None)` when there is none, `Err(code)` when the store itself could not be read.
pub fn read(origin: &str) -> Result<Option<String>, u32> {
    let target = target_for(origin);
    let mut cred: *mut CREDENTIALW = std::ptr::null_mut();
    // SAFETY: `target` is NUL-terminated and outlives the call; `cred` receives a buffer freed with CredFree below.
    let read = unsafe { CredReadW(PCWSTR(target.as_ptr()), CRED_TYPE_GENERIC, None, &mut cred) };
    if let Err(e) = read {
        let code = (e.code().0 as u32) & 0xFFFF;
        return if code == ERROR_NOT_FOUND.0 { Ok(None) } else { Err(code) };
    }
    // SAFETY: CredReadW succeeded, so `cred` points at a valid credential whose blob has CredentialBlobSize bytes.
    let token = unsafe {
        let c = &*cred;
        let token = (!c.CredentialBlob.is_null() && c.CredentialBlobSize != 0).then(|| {
            let blob = std::slice::from_raw_parts(c.CredentialBlob, c.CredentialBlobSize as usize);
            String::from_utf8_lossy(blob).into_owned()
        });
        CredFree(cred as *const _);
        token
    };
    Ok(token)
}

/// Saves the token for this device only: it never roams with the account.
pub fn save(token: &str, origin: &str) -> bool {
    let mut target = target_for(origin);
    let mut user = utf8_to_wide("device");
    let mut comment = utf8_to_wide("Briareus client API token");
    let cred = CREDENTIALW {
        Flags: CRED_FLAGS(0),
        Type: CRED_TYPE_GENERIC,
        TargetName: PWSTR(target.as_mut_ptr()),
        Comment: PWSTR(comment.as_mut_ptr()),
        CredentialBlobSize: token.len() as u32,
        CredentialBlob: token.as_ptr() as *mut u8,
        Persist: CRED_PERSIST_LOCAL_MACHINE,
        UserName: PWSTR(user.as_mut_ptr()),
        ..Default::default()
    };
    // SAFETY: every pointer in `cred` refers to a buffer that outlives the call; CredWriteW only reads them.
    unsafe { CredWriteW(&cred, 0).is_ok() }
}

/// Removes the origin's token; true when it is gone (or was never there).
pub fn remove(origin: &str) -> bool {
    let target = target_for(origin);
    // SAFETY: `target` is NUL-terminated and outlives the call.
    match unsafe { CredDeleteW(PCWSTR(target.as_ptr()), CRED_TYPE_GENERIC, None) } {
        Ok(()) => true,
        Err(e) => ((e.code().0 as u32) & 0xFFFF) == ERROR_NOT_FOUND.0,
    }
}

/// What a failed store access should say.
pub fn failure_text() -> &'static str {
    "Could not access the device token in Credential Manager. Sign in to Windows again and try again."
}

// MARK: - Settings

const SETTINGS_KEY: &str = "Software\\Okanet\\Briareus";

/// A REG_SZ setting; `None` when missing, not a string, or empty.
fn settings_read(name: &str) -> Option<String> {
    let key_name = utf8_to_wide(SETTINGS_KEY);
    let name = utf8_to_wide(name);
    let mut key = HKEY::default();
    // SAFETY: NUL-terminated names that outlive the calls; the key is closed below.
    unsafe {
        if RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(key_name.as_ptr()), None, KEY_READ, &mut key) != ERROR_SUCCESS {
            return None;
        }
        let mut buffer = [0u16; 1024];
        let mut size = std::mem::size_of_val(&buffer) as u32;
        let mut kind = REG_VALUE_TYPE::default();
        let status = RegQueryValueExW(
            key,
            PCWSTR(name.as_ptr()),
            None,
            Some(&mut kind),
            Some(buffer.as_mut_ptr() as *mut u8),
            Some(&mut size),
        );
        let _ = RegCloseKey(key);
        if status != ERROR_SUCCESS || kind != REG_SZ {
            return None;
        }
        let len = ((size as usize) / 2).min(1023);
        let text = &buffer[..len];
        let end = text.iter().position(|&c| c == 0).unwrap_or(text.len());
        let value = wide_to_utf8(&text[..end]);
        (!value.is_empty()).then_some(value)
    }
}

fn settings_write(name: &str, value: &str) {
    let key_name = utf8_to_wide(SETTINGS_KEY);
    let name = utf8_to_wide(name);
    let value = utf8_to_wide(value);
    let mut key = HKEY::default();
    // SAFETY: NUL-terminated buffers that outlive the calls; the key is closed below.
    unsafe {
        if RegCreateKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(key_name.as_ptr()),
            None,
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_WRITE,
            None,
            &mut key,
            None,
        ) != ERROR_SUCCESS
        {
            return;
        }
        let bytes = std::slice::from_raw_parts(value.as_ptr() as *const u8, value.len() * 2);
        let _ = RegSetValueExW(key, PCWSTR(name.as_ptr()), None, REG_SZ, Some(bytes));
        let _ = RegCloseKey(key);
    }
}

fn settings_remove(name: &str) {
    let key_name = utf8_to_wide(SETTINGS_KEY);
    let name = utf8_to_wide(name);
    let mut key = HKEY::default();
    // SAFETY: NUL-terminated names that outlive the calls; the key is closed below.
    unsafe {
        if RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(key_name.as_ptr()), None, KEY_WRITE, &mut key) != ERROR_SUCCESS {
            return;
        }
        let _ = RegDeleteValueW(key, PCWSTR(name.as_ptr()));
        let _ = RegCloseKey(key);
    }
}

/// The sleep timer choices (core/sleep.h `sleep_choices`). TODO(wire): core::sleep.
const SLEEP_CHOICES: [i32; 7] = [0, 1, 2, 5, 10, 15, 30];

/// Minutes before the app sleeps; an invalid saved value is the five-minute default.
pub fn settings_read_sleep() -> i32 {
    let value = settings_read("sleepAfterMinutes");
    SLEEP_CHOICES.into_iter().find(|c| value.as_deref() == Some(c.to_string().as_str())).unwrap_or(5)
}
pub fn settings_write_sleep(minutes: i32) {
    let minutes = if SLEEP_CHOICES.contains(&minutes) { minutes } else { 5 };
    settings_write("sleepAfterMinutes", &minutes.to_string());
}
/// The paired server's origin, `None` until one paired.
pub fn settings_read_origin() -> Option<String> {
    settings_read("serverOrigin")
}
pub fn settings_write_origin(origin: &str) {
    settings_write("serverOrigin", origin);
}
pub fn settings_remove_origin() {
    settings_remove("serverOrigin");
}
/// The user's own GitHub login, which "Assign me" adds; the API does not say whose the token is. `None` until saved.
pub fn settings_read_github_login() -> Option<String> {
    settings_read("githubLogin")
}
pub fn settings_write_github_login(login: &str) {
    settings_write("githubLogin", login);
}
/// The runtime last picked for a new session (`RuntimeChoice::saved`), so the next one starts on it. `None` until picked.
pub fn settings_read_last_runtime() -> Option<String> {
    settings_read("lastRuntime")
}
pub fn settings_write_last_runtime(saved: &str) {
    settings_write("lastRuntime", saved);
}
/// Whether new releases are downloaded and installed on their own; on until turned off.
pub fn settings_read_auto_update() -> bool {
    settings_read("autoUpdate").as_deref() != Some("off")
}
pub fn settings_write_auto_update(on: bool) {
    settings_write("autoUpdate", if on { "on" } else { "off" });
}
