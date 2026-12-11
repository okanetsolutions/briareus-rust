//! Port of core/credentials.c: the device token lives in Windows Credential Manager, scoped by canonical server origin;
//! only the origin and a few preferences are saved in the registry, under `HKCU\Software\Okanet\Briareus`.

use crate::sleep::{SLEEP_CHOICES, sleep_minutes};
use crate::strutil::{utf8_to_wide, wide_to_utf8};
use windows::Win32::Foundation::{ERROR_NOT_FOUND, ERROR_SUCCESS};
use windows::Win32::Security::Credentials::{
    CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredDeleteW, CredFree, CredReadW, CredWriteW,
};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_OPTION_NON_VOLATILE, REG_SZ, REG_VALUE_TYPE, RegCloseKey, RegCreateKeyExW,
    RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
};
use windows::core::{PCWSTR, PWSTR};

/// The credential store itself could not be read; [`credentials_failure_text`] says so.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CredentialsFailed;

impl std::fmt::Display for CredentialsFailed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(credentials_failure_text())
    }
}

impl std::error::Error for CredentialsFailed {}

fn target_for(origin: &str) -> Vec<u16> {
    utf8_to_wide(&format!("Briareus device token:{origin}"))
}

/// The saved token for an origin, `None` when there is none; an error when the store itself could not be read.
pub fn credentials_read(origin: &str) -> Result<Option<String>, CredentialsFailed> {
    let target = target_for(origin);
    let mut cred: *mut CREDENTIALW = std::ptr::null_mut();
    // SAFETY: a NUL-terminated target name; on success `cred` is a CredReadW allocation freed below.
    if let Err(e) = unsafe { CredReadW(PCWSTR(target.as_ptr()), CRED_TYPE_GENERIC, None, &mut cred) } {
        return if e.code() == ERROR_NOT_FOUND.to_hresult() { Ok(None) } else { Err(CredentialsFailed) };
    }
    // SAFETY: CredReadW succeeded, so `cred` points to a credential whose blob holds `CredentialBlobSize` bytes.
    let token = unsafe {
        let c = &*cred;
        let token = if c.CredentialBlob.is_null() || c.CredentialBlobSize == 0 {
            None
        } else {
            let blob = std::slice::from_raw_parts(c.CredentialBlob, c.CredentialBlobSize as usize);
            let end = blob.iter().position(|&b| b == 0).unwrap_or(blob.len());
            Some(String::from_utf8_lossy(&blob[..end]).into_owned())
        };
        CredFree(cred as *const std::ffi::c_void);
        token
    };
    Ok(token)
}

pub fn credentials_save(token: &str, origin: &str) -> bool {
    let mut target = target_for(origin);
    let mut user = utf8_to_wide("device");
    let mut comment = utf8_to_wide("Briareus client API token");
    let cred = CREDENTIALW {
        Type: CRED_TYPE_GENERIC,
        TargetName: PWSTR(target.as_mut_ptr()),
        CredentialBlobSize: token.len() as u32,
        CredentialBlob: token.as_ptr() as *mut u8,
        // This device only: the token never roams with the account.
        Persist: CRED_PERSIST_LOCAL_MACHINE,
        UserName: PWSTR(user.as_mut_ptr()),
        Comment: PWSTR(comment.as_mut_ptr()),
        ..Default::default()
    };
    // SAFETY: every pointer in `cred` outlives the call, and CredWriteW does not write through the blob.
    unsafe { CredWriteW(&cred, 0) }.is_ok()
}

/// True when the origin has no token left, whether or not there was one.
pub fn credentials_remove(origin: &str) -> bool {
    let target = target_for(origin);
    // SAFETY: a NUL-terminated target name.
    match unsafe { CredDeleteW(PCWSTR(target.as_ptr()), CRED_TYPE_GENERIC, None) } {
        Ok(()) => true,
        Err(e) => e.code() == ERROR_NOT_FOUND.to_hresult(),
    }
}

/// What a failed store access should say.
pub fn credentials_failure_text() -> &'static str {
    "Could not access the device token in Credential Manager. Sign in to Windows again and try again."
}

// MARK: - Settings

const SETTINGS_KEY: &str = "Software\\Okanet\\Briareus";

fn settings_read(name: &str) -> Option<String> {
    let key_name = utf8_to_wide(SETTINGS_KEY);
    let value_name = utf8_to_wide(name);
    let mut key = HKEY::default();
    // SAFETY: NUL-terminated names and a key handle written by the call, closed below.
    unsafe {
        if RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(key_name.as_ptr()), None, KEY_READ, &mut key) != ERROR_SUCCESS {
            return None;
        }
        let mut size = 0;
        let mut kind = REG_VALUE_TYPE::default();
        let name = PCWSTR(value_name.as_ptr());
        if RegQueryValueExW(key, name, None, Some(&mut kind), None, Some(&mut size)) != ERROR_SUCCESS || kind != REG_SZ {
            let _ = RegCloseKey(key);
            return None;
        }
        let mut buffer = vec![0u16; (size as usize).div_ceil(2) + 1];
        let status = RegQueryValueExW(key, name, None, Some(&mut kind), Some(buffer.as_mut_ptr().cast()), Some(&mut size));
        let _ = RegCloseKey(key);
        if status != ERROR_SUCCESS || kind != REG_SZ {
            return None;
        }
        let value = wide_to_utf8(&buffer);
        (!value.is_empty()).then_some(value)
    }
}

fn settings_write(name: &str, value: &str) {
    let key_name = utf8_to_wide(SETTINGS_KEY);
    let value_name = utf8_to_wide(name);
    let wide = utf8_to_wide(value);
    let mut key = HKEY::default();
    // SAFETY: NUL-terminated names, a data buffer of the string with its NUL, and a key handle closed below.
    unsafe {
        if RegCreateKeyExW(HKEY_CURRENT_USER, PCWSTR(key_name.as_ptr()), None, PCWSTR::null(), REG_OPTION_NON_VOLATILE, KEY_WRITE, None, &mut key, None)
            != ERROR_SUCCESS
        {
            return;
        }
        let bytes = std::slice::from_raw_parts(wide.as_ptr() as *const u8, wide.len() * 2);
        let _ = RegSetValueExW(key, PCWSTR(value_name.as_ptr()), None, REG_SZ, Some(bytes));
        let _ = RegCloseKey(key);
    }
}

pub fn settings_read_origin() -> Option<String> {
    settings_read("serverOrigin")
}

pub fn settings_write_origin(origin: &str) {
    settings_write("serverOrigin", origin);
}

pub fn settings_remove_origin() {
    settings_remove("serverOrigin");
}

fn settings_remove(name: &str) {
    let key_name = utf8_to_wide(SETTINGS_KEY);
    let value_name = utf8_to_wide(name);
    let mut key = HKEY::default();
    // SAFETY: NUL-terminated names and a key handle closed below.
    unsafe {
        if RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(key_name.as_ptr()), None, KEY_WRITE, &mut key) != ERROR_SUCCESS {
            return;
        }
        let _ = RegDeleteValueW(key, PCWSTR(value_name.as_ptr()));
        let _ = RegCloseKey(key);
    }
}

/// Conversation pins belong to one server and are independent of its response cache.
pub fn settings_read_session_pins(origin: &str) -> Vec<String> {
    settings_read(&format!("sessionPins:{origin}"))
        .and_then(|value| crate::json::Json::parse_str(&value))
        .map(|pins| pins.items().iter().filter_map(crate::json::Json::dup_nonempty).collect())
        .unwrap_or_default()
}

pub fn settings_write_session_pins(origin: &str, pins: &[String]) {
    let name = format!("sessionPins:{origin}");
    if pins.is_empty() {
        settings_remove(&name);
    } else {
        let value = crate::json::Json::Array(pins.iter().cloned().map(crate::json::Json::string).collect());
        settings_write(&name, &value.serialize(false));
    }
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

/// The minutes before the sleep wall shows; five unless one of the choices was saved.
pub fn settings_read_sleep() -> i32 {
    let Some(value) = settings_read("sleepAfterMinutes") else { return 5 };
    SLEEP_CHOICES.iter().copied().find(|c| c.to_string() == value).unwrap_or(5)
}

pub fn settings_write_sleep(minutes: i32) {
    settings_write("sleepAfterMinutes", &sleep_minutes(minutes).to_string());
}
