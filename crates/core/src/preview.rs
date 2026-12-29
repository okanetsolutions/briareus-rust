//! Preview links and recording paths published by the core.

use crate::api::ServerAddress;
use crate::board::safe_browser_url;
use crate::json::Json;

/// The first browser-safe link in the preview record.
pub fn preview_url(record: &Json) -> Option<&str> {
    preview_links(record).next()
}

fn preview_links(record: &Json) -> impl Iterator<Item = &str> {
    record.get("links").items().iter().filter_map(|link| link.get("url").str().filter(|url| safe_browser_url(url)))
}

fn origin(url: &str) -> Option<&str> {
    let (scheme, host) = url.split_once("://")?;
    let end = host.find(['/', '?', '#']).unwrap_or(host.len());
    Some(&url[..scheme.len() + 3 + end])
}

/// Whether two web addresses share their scheme, host and port.
pub fn same_origin(a: &str, b: &str) -> bool {
    origin(a).zip(origin(b)).is_some_and(|(a, b)| a.eq_ignore_ascii_case(b))
}

/// Whether the shared browser is showing a page within this preview.
pub fn preview_page(record: &Json, url: &str) -> bool {
    safe_browser_url(url) && preview_links(record).any(|link| same_origin(link, url))
}

pub(crate) fn video_segment(segment: &str) -> bool {
    !matches!(segment, "" | "." | "..") && !segment.contains(['/', '\\', '\0'])
}

/// The wildcard path from a QA evidence link on the paired core, with its segments decoded once.
pub fn qa_video_file(url: &str, server: &ServerAddress) -> Option<String> {
    let (authority, path) = url.split_at(origin(url)?.len());
    if ServerAddress::parse(authority)?.origin != server.origin {
        return None;
    }
    let path = path.split(['?', '#']).next()?.strip_prefix("/api/v1/videos/")?;
    let mut file = Vec::new();
    for segment in path.split('/') {
        let mut bytes = segment.bytes();
        let mut decoded = Vec::new();
        while let Some(byte) = bytes.next() {
            if byte == b'%' {
                let high = (bytes.next()? as char).to_digit(16)?;
                let low = (bytes.next()? as char).to_digit(16)?;
                decoded.push((high * 16 + low) as u8);
            } else {
                decoded.push(byte);
            }
        }
        let decoded = String::from_utf8(decoded).ok().filter(|value| video_segment(value))?;
        file.push(decoded);
    }
    let extension = file.last()?.rsplit_once('.')?.1;
    extension.eq_ignore_ascii_case("webm").then(|| file.join("/"))
}
