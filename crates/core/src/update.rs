//! Port of core/update.c: updates from the repository's GitHub releases. The latest one is read and compared with this
//! build, and its Briareus.exe is downloaded, matched against the size and SHA-256 GitHub records for it, and moved in
//! place of the running executable.
//!
//! The C swapped the network for tests through a global `update_set_fetch`; here the network is a parameter of
//! [`update_check_with`] and [`update_download_with`], and [`update_check`] and [`update_download`] use WinHTTP.

use crate::api::{api_winhttp_error_text, api_winhttp_header};
use crate::json::Json;
use crate::strutil::utf8_to_wide;
use std::ffi::c_void;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, GetLastError};
use windows::Win32::Storage::FileSystem::{MOVE_FILE_FLAGS, MOVEFILE_REPLACE_EXISTING, MoveFileExW};
use windows::core::PCWSTR;

pub const UPDATE_LATEST_URL: &str = "https://api.github.com/repos/okanetsolutions/briareus-windows/releases/latest";
pub const UPDATE_ASSET: &str = "Briareus.exe";

const UPDATE_TIMEOUT_MS: i32 = 120000;
const UPDATE_MAX_BYTES: usize = 64 * 1024 * 1024;
const UPDATE_MAX_REDIRECTS: usize = 5;
const USER_AGENT: &str = "Briareus-Windows/1.0";

// MARK: - Releases

/// A release: its version without the `v`, its page, and the executable's address, size and SHA-256 in lower-case hex.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UpdateRelease {
    pub version: String,
    pub page: Option<String>,
    pub url: String,
    pub sha256: String,
    pub size: usize,
}

fn sha256_hex_valid(hex: &str) -> bool {
    hex.len() == 64 && hex.bytes().all(|c| c.is_ascii_hexdigit())
}

impl UpdateRelease {
    /// Reads GitHub's release JSON. `None` without a version, or without a Briareus.exe asset that has a size and a
    /// SHA-256 (`update_release_parse`).
    pub fn parse(text: &[u8]) -> Option<UpdateRelease> {
        let json = Json::parse(text)?;
        let tag = json.get("tag_name").str_nonempty()?;
        let asset = json.get("assets").items().iter().find(|a| a.get("name").str() == Some(UPDATE_ASSET))?;
        let url = asset.get("browser_download_url").str_nonempty()?;
        let hex = asset.get("digest").str()?.strip_prefix("sha256:")?;
        let size = asset.get("size").num_or(0.0);
        if !sha256_hex_valid(hex) || size < 2.0 || size > UPDATE_MAX_BYTES as f64 {
            return None;
        }
        Some(UpdateRelease {
            version: tag.strip_prefix(['v', 'V']).unwrap_or(tag).to_string(),
            page: json.get("html_url").dup_str(),
            url: url.to_string(),
            sha256: hex.to_ascii_lowercase(),
            size: size as usize,
        })
    }
}

/// Up to four dot-separated numbers after an optional `v`; `None` for anything else, a pre-release suffix included.
fn version_parse(z: &str) -> Option<[i64; 4]> {
    let z = z.strip_prefix(['v', 'V']).unwrap_or(z).as_bytes();
    let mut parts = [0i64; 4];
    let mut at = 0;
    for part in &mut parts {
        let digits = z[at..].iter().take_while(|c| c.is_ascii_digit()).count();
        if digits == 0 {
            return None;
        }
        *part = z[at..at + digits].iter().fold(0i64, |v, c| v.saturating_mul(10).saturating_add((c - b'0') as i64));
        at += digits;
        match z.get(at) {
            None => return Some(parts),
            Some(b'.') => at += 1,
            Some(_) => return None,
        }
    }
    None
}

/// Whether `candidate` ("v1.85.0" or "1.85.0") is a later version than `current`. False when either cannot be read.
pub fn update_newer(candidate: &str, current: &str) -> bool {
    match (version_parse(candidate), version_parse(current)) {
        (Some(a), Some(b)) => a > b,
        _ => false,
    }
}

/// Whether an update request may go to `url`, or be redirected there: HTTPS to github.com, api.github.com or a host
/// under githubusercontent.com, where release downloads are served, on the default port.
pub fn update_url_allowed(url: &str) -> bool {
    let b = url.as_bytes();
    if b.len() < 8 || !b[..8].eq_ignore_ascii_case(b"https://") {
        return false;
    }
    let host = &b[8..];
    let len = host.iter().position(|c| b"/?#".contains(c)).unwrap_or(host.len());
    let host = &host[..len];
    // Credentials or a port in the address would let it name one host and reach another.
    if host.is_empty() || host.iter().any(|c| b"@:\\".contains(c)) {
        return false;
    }
    let folded = host.to_ascii_lowercase();
    const SUFFIX: &[u8] = b".githubusercontent.com";
    folded == b"github.com" || folded == b"api.github.com" || (folded.len() > SUFFIX.len() && folded.ends_with(SUFFIX))
}

/// The SHA-256 of `data` as 64 lower-case hex digits, through CryptoAPI.
pub fn update_sha256(data: &[u8]) -> Option<String> {
    use windows::Win32::Security::Cryptography::*;
    let mut provider = 0usize;
    // SAFETY: a verify-only context with no container; released below.
    unsafe { CryptAcquireContextW(&mut provider, PCWSTR::null(), PCWSTR::null(), PROV_RSA_AES, CRYPT_VERIFYCONTEXT) }.ok()?;
    let mut hash = 0usize;
    let mut result = None;
    // SAFETY: a live provider; the hash handle is destroyed below, and the digest buffer holds 32 bytes.
    unsafe {
        if CryptCreateHash(provider, CALG_SHA_256, 0, 0, &mut hash).is_ok() {
            let ok = data.chunks(0x1000_0000).all(|chunk| CryptHashData(hash, chunk, 0).is_ok());
            let mut digest = [0u8; 32];
            let mut size = digest.len() as u32;
            if ok && CryptGetHashParam(hash, HP_HASHVAL.0, Some(digest.as_mut_ptr()), &mut size, 0).is_ok() && size == 32 {
                result = Some(digest.iter().map(|b| format!("{b:02x}")).collect());
            }
            let _ = CryptDestroyHash(hash);
        }
        let _ = CryptReleaseContext(provider, 0);
    }
    result
}

// MARK: - Network

/// What one GET received.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FetchReply {
    pub status: i32,
    /// The Location header of a redirect.
    pub location: Option<String>,
    pub body: Vec<u8>,
}

/// One GET of `url` with an `Accept` header, without following redirects. `Err` only when nothing was received, with
/// why when it is known.
pub type UpdateFetch<'a> = &'a dyn Fn(&str, &str) -> Result<FetchReply, Option<String>>;

/// A WinHTTP handle, closed on drop.
struct Handle(*mut c_void);

impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: a handle opened here, closed once.
            unsafe {
                let _ = windows::Win32::Networking::WinHttp::WinHttpCloseHandle(self.0);
            }
        }
    }
}

fn win32_code(e: &windows::core::Error) -> u32 {
    // TODO(dedupe): api (its win32_code is private)
    let hr = e.code().0 as u32;
    if hr & 0xFFFF_0000 == 0x8007_0000 { hr & 0xFFFF } else { hr }
}

fn last_error_text() -> String {
    // SAFETY: reads the calling thread's last error.
    api_winhttp_error_text(unsafe { GetLastError() }.0)
}

/// The host, port and path with query of an HTTPS URL.
fn crack_https(url: &str) -> Option<(Vec<u16>, u16, Vec<u16>)> {
    // TODO(dedupe): api (its crack_https is private)
    use windows::Win32::Networking::WinHttp::*;
    let wurl = utf8_to_wide(url);
    let cap = wurl.len();
    let (mut host, mut path) = (vec![0u16; cap], vec![0u16; cap]);
    let mut parts = URL_COMPONENTS {
        dwStructSize: std::mem::size_of::<URL_COMPONENTS>() as u32,
        lpszHostName: windows::core::PWSTR(host.as_mut_ptr()),
        dwHostNameLength: cap as u32,
        lpszUrlPath: windows::core::PWSTR(path.as_mut_ptr()),
        dwUrlPathLength: cap as u32,
        ..Default::default()
    };
    // SAFETY: the buffers outlive the call and hold the whole URL with its NUL.
    unsafe { WinHttpCrackUrl(&wurl[..wurl.len() - 1], 0, &mut parts) }.ok()?;
    if parts.nScheme != WINHTTP_INTERNET_SCHEME_HTTPS {
        return None;
    }
    host.truncate(parts.dwHostNameLength as usize);
    host.push(0);
    path.truncate(parts.dwUrlPathLength as usize);
    path.push(0);
    Some((host, parts.nPort, path))
}

/// # Safety
/// `handle` must be a live WinHTTP handle.
unsafe fn set_option(handle: *mut c_void, option: u32, value: u32) -> bool {
    let bytes = value.to_ne_bytes();
    // SAFETY: the caller guarantees the handle; the buffer is a DWORD.
    unsafe { windows::Win32::Networking::WinHttp::WinHttpSetOption(Some(handle as *const c_void), option, Some(&bytes)) }.is_ok()
}

/// The real network for [`UpdateFetch`]: one HTTPS GET over WinHTTP, nothing followed, cached or remembered.
pub fn update_winhttp_fetch(url: &str, accept: &str) -> Result<FetchReply, Option<String>> {
    use windows::Win32::Networking::WinHttp::*;
    let Some((host, port, path)) = crack_https(url) else {
        return Err(Some("The update address is not an HTTPS URL.".into()));
    };
    let agent = utf8_to_wide(USER_AGENT);
    // SAFETY: NUL-terminated strings that outlive each call; every handle is closed by its guard.
    unsafe {
        let session = Handle(WinHttpOpen(PCWSTR(agent.as_ptr()), WINHTTP_ACCESS_TYPE_DEFAULT_PROXY, PCWSTR::null(), PCWSTR::null(), 0));
        if session.0.is_null() {
            return Err(Some(last_error_text()));
        }
        if !set_option(session.0, WINHTTP_OPTION_SECURE_PROTOCOLS, WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2 | WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_3) {
            set_option(session.0, WINHTTP_OPTION_SECURE_PROTOCOLS, WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2);
        }
        let connection = Handle(WinHttpConnect(session.0, PCWSTR(host.as_ptr()), port, 0));
        if connection.0.is_null() {
            return Err(Some(last_error_text()));
        }
        let verb = utf8_to_wide("GET");
        let request = Handle(WinHttpOpenRequest(
            connection.0,
            PCWSTR(verb.as_ptr()),
            PCWSTR(path.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            WINHTTP_FLAG_SECURE | WINHTTP_FLAG_REFRESH,
        ));
        if request.0.is_null() {
            return Err(Some(last_error_text()));
        }
        // Each redirect is followed by the caller, once its host is checked.
        set_option(request.0, WINHTTP_OPTION_DISABLE_FEATURE, WINHTTP_DISABLE_COOKIES | WINHTTP_DISABLE_REDIRECTS | WINHTTP_DISABLE_AUTHENTICATION);
        set_option(request.0, WINHTTP_OPTION_REDIRECT_POLICY, WINHTTP_OPTION_REDIRECT_POLICY_NEVER);
        let _ = WinHttpSetTimeouts(request.0, UPDATE_TIMEOUT_MS, UPDATE_TIMEOUT_MS, UPDATE_TIMEOUT_MS, UPDATE_TIMEOUT_MS);
        let header = utf8_to_wide(&format!("Accept: {accept}\r\n"));
        let error = |e: windows::core::Error| Some(api_winhttp_error_text(win32_code(&e)));
        WinHttpSendRequest(request.0, Some(&header[..header.len() - 1]), None, 0, 0, 0).map_err(error)?;
        WinHttpReceiveResponse(request.0, std::ptr::null_mut()).map_err(error)?;
        let mut code = 0u32;
        let mut size = 4u32;
        WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some(&mut code as *mut u32 as *mut c_void),
            &mut size,
            std::ptr::null_mut(),
        )
        .map_err(error)?;
        let location = api_winhttp_header(request.0, WINHTTP_QUERY_LOCATION);
        let mut body = Vec::new();
        loop {
            let mut available = 0u32;
            WinHttpQueryDataAvailable(request.0, &mut available).map_err(error)?;
            if available == 0 {
                break;
            }
            let start = body.len();
            body.resize(start + available as usize, 0);
            let mut read = 0u32;
            WinHttpReadData(request.0, body[start..].as_mut_ptr() as *mut c_void, available, &mut read).map_err(error)?;
            body.truncate(start + read as usize);
            if read == 0 {
                break;
            }
            if body.len() > UPDATE_MAX_BYTES {
                return Err(Some("The download is too large.".into()));
            }
        }
        Ok(FetchReply { status: code as i32, location, body })
    }
}

/// A GET that follows redirects on the allowed hosts only and succeeds on a 2xx.
fn fetch(get: UpdateFetch<'_>, url: &str, accept: &str) -> Result<Vec<u8>, String> {
    let mut current = url.to_string();
    for _ in 0..=UPDATE_MAX_REDIRECTS {
        if !update_url_allowed(&current) {
            return Err(format!("The update was redirected to an address it may not use: {current}"));
        }
        let reply = get(&current, accept).map_err(|why| why.unwrap_or_else(|| "GitHub could not be reached.".into()))?;
        let status = reply.status;
        if (300..400).contains(&status)
            && status != 304
            && let Some(location) = reply.location.filter(|l| !l.is_empty())
        {
            current = location;
            continue;
        }
        if (200..300).contains(&status) {
            return Ok(reply.body);
        }
        return Err(match status {
            403 | 429 => "GitHub is limiting update checks from this network. Try again later.".into(),
            404 => "No release was found on GitHub.".into(),
            _ => format!("GitHub answered the update request with HTTP {status}."),
        });
    }
    Err("The update was redirected too many times.".into())
}

/// Reads the latest release, whether or not it is newer than this build, through `get`.
pub fn update_check_with(get: UpdateFetch<'_>) -> Result<UpdateRelease, String> {
    let body = fetch(get, UPDATE_LATEST_URL, "application/vnd.github+json")?;
    UpdateRelease::parse(&body).ok_or_else(|| "The latest release on GitHub has no Briareus.exe to update to.".into())
}

/// Reads the latest release over WinHTTP (`update_check`).
pub fn update_check() -> Result<UpdateRelease, String> {
    update_check_with(&update_winhttp_fetch)
}

fn release_bytes_match(r: &UpdateRelease, body: &[u8]) -> bool {
    if body.len() != r.size || body.len() < 2 || &body[..2] != b"MZ" {
        return false;
    }
    update_sha256(body).is_some_and(|hex| hex == r.sha256)
}

/// The release's executable through `get`: at most five redirects that all stay on the allowed hosts, checked against
/// its size and SHA-256 and for an executable's `MZ` start.
pub fn update_download_with(get: UpdateFetch<'_>, release: &UpdateRelease) -> Result<Vec<u8>, String> {
    let body = fetch(get, &release.url, "application/octet-stream")?;
    if !release_bytes_match(release, &body) {
        return Err("The downloaded update does not match the release on GitHub, so it was not installed.".into());
    }
    Ok(body)
}

/// The release's executable over WinHTTP (`update_download`).
pub fn update_download(release: &UpdateRelease) -> Result<Vec<u8>, String> {
    update_download_with(&update_winhttp_fetch, release)
}

// MARK: - Installing

fn suffixed(path: &Path, suffix: &str) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(suffix);
    PathBuf::from(s)
}

fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain(std::iter::once(0)).collect()
}

fn install_error(what: &str, code: u32) -> String {
    format!("{what} ({}) Download it from the release page instead.", api_winhttp_error_text(code))
}

fn io_code(e: &std::io::Error) -> u32 {
    e.raw_os_error().map_or(0, |c| c as u32)
}

fn move_file(from: &Path, to: &Path, flags: MOVE_FILE_FLAGS) -> Result<(), u32> {
    let (from, to) = (wide(from), wide(to));
    // SAFETY: NUL-terminated paths.
    unsafe { MoveFileExW(PCWSTR(from.as_ptr()), PCWSTR(to.as_ptr()), flags) }.map_err(|e| win32_code(&e))
}

/// Puts `bytes` in place of `exe`: written beside it as `.new`, the current file moved aside to `.old` (a running
/// executable may be renamed, not overwritten), then the new one moved in. Puts the old one back when that last step
/// fails (`update_install`).
pub fn update_install(exe: &Path, bytes: &[u8]) -> Result<(), String> {
    let fresh = suffixed(exe, ".new");
    let old = suffixed(exe, ".old");
    const SAVE: &str = "The update could not be saved beside Briareus.exe.";
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .share_mode(0)
        .open(&fresh)
        .map_err(|e| install_error(SAVE, io_code(&e)))?;
    let written = bytes.chunks(0x100000).try_for_each(|chunk| file.write_all(chunk)).and_then(|()| file.sync_all());
    drop(file);
    if let Err(e) = written {
        let _ = fs::remove_file(&fresh);
        return Err(install_error(SAVE, io_code(&e)));
    }
    let _ = fs::remove_file(&old);
    if let Err(code) = move_file(exe, &old, MOVEFILE_REPLACE_EXISTING) {
        let _ = fs::remove_file(&fresh);
        return Err(install_error("Briareus.exe could not be moved aside.", code));
    }
    if let Err(code) = move_file(&fresh, exe, MOVE_FILE_FLAGS(0)) {
        let _ = move_file(&old, exe, MOVE_FILE_FLAGS(0));
        let _ = fs::remove_file(&fresh);
        return Err(install_error("The update could not be moved in.", code));
    }
    Ok(())
}

/// Deletes the `.old` a previous update left beside `exe`. True when none is left (`update_cleanup`).
pub fn update_cleanup(exe: &Path) -> bool {
    match fs::remove_file(suffixed(exe, ".old")) {
        Ok(()) => true,
        Err(e) => e.raw_os_error() == Some(ERROR_FILE_NOT_FOUND.0 as i32),
    }
}
