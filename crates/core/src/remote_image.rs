//! Port of core/remote_image.c. Pictures an agent's reply links to, fetched for the conversation: one GET over HTTPS
//! with no token, no cookies and no redirects, checked to be a picture before anything decodes it.

use crate::api::{Transport, TransportRequest, WinHttpTransport};
use std::sync::{Arc, RwLock};

/// The largest file taken as a picture.
pub const REMOTE_IMAGE_MAX: usize = 32 * 1024 * 1024;
const REMOTE_IMAGE_TIMEOUT_MS: i32 = 30000;

fn has_prefix_ci(s: &str, prefix: &str) -> bool {
    s.len() >= prefix.len() && s.as_bytes()[..prefix.len()].eq_ignore_ascii_case(prefix.as_bytes())
}

/// Where the authority starting at `from` ends: at a path, query, fragment or the end.
fn authority_end(b: &[u8], from: usize) -> usize {
    b[from..].iter().position(|&c| matches!(c, b'/' | b'?' | b'#')).map_or(b.len(), |p| from + p)
}

fn path_end(b: &[u8], from: usize) -> usize {
    b[from..].iter().position(|&c| matches!(c, b'?' | b'#')).map_or(b.len(), |p| from + p)
}

/// Whether a picture may be fetched from `url`: HTTPS, with a host and no credentials in it.
pub fn remote_image_address(url: &str) -> bool {
    if !has_prefix_ci(url, "https://") {
        return false;
    }
    let b = url.as_bytes();
    let authority = 8;
    let end = authority_end(b, authority);
    // The host ends at a path or at the end, so nothing after it can be taken for the host by another reader of the
    // address ("https://a?@b/"), and it is spelled with nothing but what a host name, a port or an IPv6 literal has.
    if end == authority || b[authority] == b':' || (end < b.len() && b[end] != b'/') {
        return false;
    }
    if !b[authority..end].iter().all(|&c| c.is_ascii_alphanumeric() || b"-._:[]".contains(&c)) {
        return false;
    }
    b[end..].iter().all(|&c| c > 32 && c != 127 && c != b'\\')
}

/// Whether the address's path ends in one of `extensions` (with their dot, any case), whatever its query.
fn path_ends_in(url: &str, extensions: &[&str]) -> bool {
    if !remote_image_address(url) {
        return false;
    }
    let b = url.as_bytes();
    let path = authority_end(b, 8);
    let end = path_end(b, path);
    let mut dot = None;
    for (p, &c) in b.iter().enumerate().take(end).skip(path) {
        match c {
            b'/' => dot = None,
            b'.' => dot = Some(p),
            _ => {}
        }
    }
    let Some(dot) = dot else { return false };
    let ext = &b[dot..end];
    extensions.iter().any(|e| ext.eq_ignore_ascii_case(e.as_bytes()))
}

/// The same, for a link whose path ends in a picture file's extension (.png, .jpg, .jpeg, .gif, .bmp, .webp),
/// whatever its query: what tells a link to a picture from any other link.
pub fn remote_image_url(url: &str) -> bool {
    path_ends_in(url, &[".png", ".jpg", ".jpeg", ".gif", ".bmp", ".webp"])
}

/// The same for a video file (.mp4, .m4v, .webm, .mov, .ogv): a link the conversation offers to play. Nothing is
/// fetched for it until it is played.
pub fn remote_video_url(url: &str) -> bool {
    path_ends_in(url, &[".mp4", ".m4v", ".webm", ".mov", ".ogv"])
}

/// The address's host, lower-cased, with its port when that is not 443; `None` for an address not fetched.
pub fn remote_image_host(url: &str) -> Option<String> {
    if !remote_image_address(url) {
        return None;
    }
    let end = authority_end(url.as_bytes(), 8);
    let mut host = url[8..end].to_ascii_lowercase();
    if host.len() > 4 && host.ends_with(":443") {
        host.truncate(host.len() - 4);
    }
    Some(host)
}

fn hex_digit(c: u8) -> Option<u32> {
    (c as char).to_digit(16)
}

/// The file name at the end of the address's path, percent-decoded, or its host without one; "" for an address not
/// fetched.
pub fn remote_image_name(url: &str) -> String {
    let Some(host) = remote_image_host(url) else { return String::new() };
    let b = url.as_bytes();
    let path = authority_end(b, 8);
    let end = path_end(b, path);
    let start = (path..end).rev().find(|&p| b[p] == b'/').map_or(path, |p| p + 1);
    let mut name: Vec<u8> = Vec::new();
    let mut p = start;
    while p < end {
        let decoded = if b[p] == b'%' && end - p > 2 {
            hex_digit(b[p + 1]).and_then(|h| hex_digit(b[p + 2]).map(|l| h * 16 + l))
        } else {
            None
        };
        let code = decoded.unwrap_or(b[p] as u32);
        if decoded.is_some() {
            p += 2;
        }
        // A decoded control character or separator stays out of what is shown and offered as a file name.
        name.push(if code < 32 || code == 127 || code == b'/' as u32 || code == b'\\' as u32 { b'_' } else { code as u8 });
        p += 1;
    }
    if name.is_empty() {
        return host;
    }
    String::from_utf8_lossy(&name).into_owned()
}

/// Whether the picture is served by `origin` itself ("https://host" or "https://host:port", as a ServerAddress has
/// it): the paired server, where published session files are.
pub fn remote_image_from_origin(url: &str, origin: &str) -> bool {
    let Some(origin_host) = origin.strip_prefix("https://") else { return false };
    remote_image_host(url).is_some_and(|h| h == origin_host)
}

/// Whether the bytes start as a PNG, JPEG, GIF, BMP or WebP file does.
pub fn remote_image_recognized(b: &[u8]) -> bool {
    if b.len() < 12 {
        return false;
    }
    b.starts_with(b"\x89PNG\r\n\x1A\n")
        || (b[0] == 0xFF && b[1] == 0xD8 && b[2] == 0xFF)
        || b.starts_with(b"GIF87a")
        || b.starts_with(b"GIF89a")
        || (b.starts_with(b"RIFF") && &b[8..12] == b"WEBP")
        || (b[0] == b'B' && b[1] == b'M')
}

static TRANSPORT: RwLock<Option<Arc<dyn Transport>>> = RwLock::new(None);

/// Tests swap the network for a stub; `None` puts WinHTTP back.
pub fn remote_image_set_transport(transport: Option<Arc<dyn Transport>>) {
    *TRANSPORT.write().unwrap_or_else(|e| e.into_inner()) = transport;
}

/// Why a picture that was answered is not taken, or `None` when it is.
fn refusal(status: i32, body: &[u8]) -> Option<String> {
    if (300..400).contains(&status) {
        return Some("The picture's address redirects elsewhere, which is not followed.".into());
    }
    if status != 200 {
        return Some(format!("The server answered {status} for the picture."));
    }
    if body.len() > REMOTE_IMAGE_MAX {
        return Some("The picture is larger than 32 MB.".into());
    }
    if !remote_image_recognized(body) {
        return Some("The link does not hold a PNG, JPEG, GIF, BMP or WebP picture.".into());
    }
    None
}

/// Fetches the picture, without its fragment, over the transport [`remote_image_set_transport`] set (WinHTTP by
/// default). `Err` with why when the address is not one to fetch, the server answers anything but 200 (a redirect is
/// not followed), or the body is empty, larger than [`REMOTE_IMAGE_MAX`] or not a picture.
pub fn remote_image_download(url: &str) -> Result<Vec<u8>, String> {
    let set = TRANSPORT.read().unwrap_or_else(|e| e.into_inner()).clone();
    match set {
        Some(transport) => remote_image_download_with(transport.as_ref(), url),
        None => remote_image_download_with(&WinHttpTransport { session: None }, url),
    }
}

/// [`remote_image_download`] over the given transport.
pub fn remote_image_download_with(transport: &dyn Transport, url: &str) -> Result<Vec<u8>, String> {
    if !remote_image_address(url) {
        return Err("The picture's address is not an HTTPS link.".into());
    }
    // The token never goes with it: the address is whatever the reply named.
    let headers = [("Accept", "image/png, image/jpeg, image/gif, image/bmp, image/webp, */*;q=0.5")];
    let address = url.split('#').next().unwrap_or(url);
    let request = TransportRequest {
        method: "GET",
        url: address,
        headers: &headers,
        body: &[],
        response_limit: crate::api::MAX_RESPONSE_BYTES,
        timeout_ms: REMOTE_IMAGE_TIMEOUT_MS,
        cancel: None,
    };
    let response = transport
        .round_trip(&request)
        .map_err(|why| why.unwrap_or_else(|| "The picture's server could not be reached.".into()))?;
    match refusal(response.status, &response.body) {
        Some(why) => Err(why),
        None => Ok(response.body),
    }
}
