//! Port of tests/core_remote_image_tests.c.

use briareus_core::api::{Transport, TransportRequest, TransportResponse};
use briareus_core::remote_image::*;
use std::sync::{Arc, Mutex};

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR";

/// Answers every request the same way, with a binary body, and records what it was asked.
#[derive(Default)]
struct Stub {
    status: i32,
    body: Vec<u8>,
    failure: Option<String>,
    seen: Mutex<Seen>,
}

#[derive(Default)]
struct Seen {
    calls: usize,
    method: String,
    url: String,
    header_names: String,
    sent: usize,
}

impl Stub {
    fn answering(status: i32, body: &[u8]) -> Stub {
        Stub { status, body: body.to_vec(), ..Stub::default() }
    }
    fn calls(&self) -> usize {
        self.seen.lock().unwrap().calls
    }
}

impl Transport for Stub {
    fn round_trip(&self, r: &TransportRequest<'_>) -> Result<TransportResponse, Option<String>> {
        let mut seen = self.seen.lock().unwrap();
        seen.calls += 1;
        seen.sent = r.body.len();
        seen.method = r.method.into();
        seen.url = r.url.into();
        seen.header_names = r.headers.iter().map(|(n, _)| format!("{n};")).collect();
        if let Some(failure) = &self.failure {
            return Err(Some(failure.clone()));
        }
        Ok(TransportResponse {
            status: self.status,
            content_type: Some("application/octet-stream".into()),
            retry_after: None,
            body: self.body.clone(),
        })
    }
}

#[test]
fn only_https_addresses_without_credentials_are_fetched() {
    assert!(remote_image_address("https://files.example/files/abc/shot.png"));
    assert!(remote_image_address("HTTPS://Files.Example/x"));
    assert!(remote_image_address("https://files.example:8443/x"));
    assert!(!remote_image_address("http://files.example/shot.png"));
    assert!(!remote_image_address("file:///C:/shot.png"));
    assert!(!remote_image_address("https://"));
    assert!(!remote_image_address("https:///shot.png"));
    assert!(!remote_image_address("https://:443/shot.png"));
    assert!(!remote_image_address("https://user:secret@files.example/shot.png"));
    assert!(!remote_image_address("https://files.example%2Fevil/shot.png"));
    // Nothing between the host and the path that another reader of the address could take for the host.
    assert!(!remote_image_address("https://files.example?@evil.test/shot.png"));
    assert!(!remote_image_address("https://files.example#@evil.test/shot.png"));
    assert!(!remote_image_address("https://files.example?shot.png"));
    assert!(!remote_image_address("https://files.example;evil.test/shot.png"));
    assert!(!remote_image_address("https://files.example,evil.test/shot.png"));
    assert!(remote_image_address("https://[2001:db8::1]:8443/shot.png"));
    assert!(remote_image_address("https://files.example"));
    assert!(!remote_image_address("https://files.example/a b.png"));
    assert!(!remote_image_address("https://files.example\\shot.png"));
    assert!(!remote_image_address("https://files.example/shot.png\n"));
    // A NULL address has no counterpart: the check takes &str.
}

#[test]
fn a_picture_link_is_told_by_its_path() {
    assert!(remote_image_url("https://files.example/files/abc/shot.png"));
    assert!(remote_image_url("https://files.example/a/Photo.JPG"));
    assert!(remote_image_url("https://files.example/a.jpeg?size=large"));
    assert!(remote_image_url("https://files.example/a.gif#top"));
    assert!(remote_image_url("https://files.example/a.webp"));
    assert!(remote_image_url("https://files.example/a.bmp"));
    assert!(!remote_image_url("https://files.example/a.svg"));
    assert!(!remote_image_url("https://files.example/report.pdf"));
    assert!(!remote_image_url("https://files.example/a.png/download"));
    assert!(!remote_image_url("https://files.example/page?file=a.png"));
    assert!(!remote_image_url("https://files.example.png"));
    assert!(!remote_image_url("https://files.example/png"));
    assert!(!remote_image_url("http://files.example/a.png"));
}

#[test]
fn a_video_link_is_told_by_its_path() {
    assert!(remote_video_url("https://files.example/session-files/abc/verificacion.mp4"));
    assert!(remote_video_url("https://files.example/a/Clip.MOV"));
    assert!(remote_video_url("https://files.example/a.webm?dl=0"));
    assert!(remote_video_url("https://files.example/a.m4v#t=10"));
    assert!(remote_video_url("https://files.example/a.ogv"));
    assert!(!remote_video_url("https://files.example/a.png"));
    assert!(!remote_video_url("https://files.example/a.mp4/download"));
    assert!(!remote_video_url("https://files.example/page?file=a.mp4"));
    assert!(!remote_video_url("http://files.example/a.mp4"));
    assert!(!remote_video_url("https://user@files.example/a.mp4"));
    // A video is not a picture: nothing fetches it as one.
    assert!(!remote_image_url("https://files.example/a.mp4"));
}

#[test]
fn names_and_hosts_are_read_from_the_address() {
    assert_eq!(remote_image_name("https://files.example/files/abc/shot.png?x=1#f"), "shot.png");
    assert_eq!(remote_image_name("https://files.example/files/abc/before%20after.png"), "before after.png");
    assert_eq!(remote_image_name("https://files.example/a%2Fb%0A.png"), "a_b_.png");
    assert_eq!(remote_image_name("https://files.example/100%.png"), "100%.png");
    assert_eq!(remote_image_name("https://Files.Example/"), "files.example");
    assert_eq!(remote_image_name("http://files.example/a.png"), "");
    assert_eq!(remote_image_host("https://Files.Example:443/a.png").as_deref(), Some("files.example"));
    assert_eq!(remote_image_host("https://files.example:8443/a.png").as_deref(), Some("files.example:8443"));
    assert!(remote_image_host("ftp://files.example/a.png").is_none());
}

#[test]
fn only_the_paired_origin_is_its_own() {
    assert!(remote_image_from_origin("https://briareus.example/files/abc/shot.png", "https://briareus.example"));
    assert!(remote_image_from_origin("https://BRIAREUS.example:443/files/abc/shot.png", "https://briareus.example"));
    assert!(remote_image_from_origin("https://briareus.example:8443/shot.png", "https://briareus.example:8443"));
    assert!(!remote_image_from_origin("https://briareus.example:8443/shot.png", "https://briareus.example"));
    assert!(!remote_image_from_origin("https://briareus.example.evil.test/shot.png", "https://briareus.example"));
    assert!(!remote_image_from_origin("https://evil.test/briareus.example/shot.png", "https://briareus.example"));
    assert!(!remote_image_from_origin("https://briareus.example?@evil.test/shot.png", "https://briareus.example"));
    assert!(!remote_image_from_origin("https://briareus.example#@evil.test/shot.png", "https://briareus.example"));
    assert!(!remote_image_from_origin("https://briareus.example@evil.test/shot.png", "https://briareus.example"));
    // The C's NULL origin reads as an empty one.
    assert!(!remote_image_from_origin("https://briareus.example/shot.png", ""));
    assert!(!remote_image_from_origin("http://briareus.example/shot.png", "https://briareus.example"));
}

#[test]
fn picture_files_are_told_by_their_first_bytes() {
    assert!(remote_image_recognized(PNG));
    assert!(remote_image_recognized(b"\xff\xd8\xff\xe0\x00\x10JFIF\x00\x01"));
    assert!(remote_image_recognized(b"GIF89a\x01\0\x01\0\0\0"));
    assert!(remote_image_recognized(b"RIFF$\0\0\0WEBPVP8 "));
    assert!(remote_image_recognized(b"BMF\0\0\0\0\0\0\x006\0"));
    assert!(!remote_image_recognized(b"<!doctype html><html>"));
    assert!(!remote_image_recognized(b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>"));
    assert!(!remote_image_recognized(b"RIFF$\0\0\0WAVEfmt "));
    assert!(!remote_image_recognized(b"\x89PNG"));
    assert!(!remote_image_recognized(&[]));
}

#[test]
fn a_download_is_one_get_without_the_token() {
    let s = Stub::answering(200, PNG);
    let bytes = remote_image_download_with(&s, "https://briareus.example/files/abc/shot.png?v=2#frag").unwrap();
    let seen = s.seen.lock().unwrap();
    assert_eq!(seen.calls, 1);
    assert_eq!(seen.method, "GET");
    assert_eq!(seen.sent, 0);
    assert_eq!(seen.url, "https://briareus.example/files/abc/shot.png?v=2");
    assert_eq!(seen.header_names, "Accept;");
    assert_eq!(bytes, PNG);
}

#[test]
fn the_set_transport_carries_downloads_until_put_back() {
    // The only test that touches the process-wide transport, so parallel tests cannot race on it.
    let s = Arc::new(Stub::answering(200, PNG));
    remote_image_set_transport(Some(s.clone()));
    assert_eq!(remote_image_download("https://briareus.example/shot.png").unwrap(), PNG);
    assert_eq!(s.calls(), 1);
    remote_image_set_transport(None);
    // An address not fetched is refused before any transport, WinHTTP included.
    assert!(remote_image_download("http://briareus.example/shot.png").is_err());
    assert_eq!(s.calls(), 1);
}

#[test]
fn addresses_that_are_not_fetched_never_reach_the_network() {
    let s = Stub::answering(200, PNG);
    assert!(!remote_image_download_with(&s, "http://briareus.example/shot.png").unwrap_err().is_empty());
    assert!(!remote_image_download_with(&s, "https://token@briareus.example/shot.png").unwrap_err().is_empty());
    assert_eq!(s.calls(), 0);
}

fn check_refused(s: Stub) {
    let error = remote_image_download_with(&s, "https://briareus.example/shot.png").unwrap_err();
    assert_eq!(s.calls(), 1);
    assert!(!error.is_empty());
}

#[test]
fn redirects_errors_and_other_files_are_refused() {
    check_refused(Stub::answering(302, PNG));
    check_refused(Stub::answering(404, PNG));
    check_refused(Stub::answering(206, PNG));
    check_refused(Stub::answering(200, b"<!doctype html><html>"));
    check_refused(Stub::answering(200, b""));
    check_refused(Stub { failure: Some("The server name could not be resolved.".into()), ..Stub::default() });
}

#[test]
fn a_file_over_the_limit_is_refused() {
    let mut body = vec![0u8; REMOTE_IMAGE_MAX + 1];
    body[..PNG.len()].copy_from_slice(PNG);
    check_refused(Stub::answering(200, &body));
    let s = Stub::answering(200, &body[..REMOTE_IMAGE_MAX]);
    let bytes = remote_image_download_with(&s, "https://briareus.example/shot.png").unwrap();
    assert_eq!(bytes.len(), REMOTE_IMAGE_MAX);
}
