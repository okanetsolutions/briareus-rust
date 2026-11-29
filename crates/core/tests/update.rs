//! Port of tests/core_update_tests.c: reading GitHub's latest release, comparing versions, the hosts a download may
//! use, its checks, and the executable swapped in beside a backup. The network is a stub passed to the `_with` calls;
//! installs work on files of their own under %TEMP%.

use briareus_core::update::*;
use std::cell::RefCell;
use std::fs::{self, OpenOptions};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

const BUILD: &[u8] = b"MZ the new build";
const BUILD_SHA: &str = "c80137d000014876bbcccd9e5751c407ba713995fdadc10ced290d585800ed03";
const BUILD_URL: &str = "https://github.com/okanetsolutions/briareus-windows-rs/releases/download/v1.85.0/Briareus.exe";
const ASSET_URL: &str = "https://release-assets.githubusercontent.com/github-production-release-asset/1?sig=abc";

fn release_json() -> String {
    format!(
        "{{\"tag_name\":\"v1.85.0\",\"html_url\":\"https://github.com/okanetsolutions/briareus-windows-rs/releases/tag/v1.85.0\",\
         \"assets\":[{{\"name\":\"Briareus-windows-x64.zip\",\"size\":9,\"digest\":\"sha256:{BUILD_SHA}\",\"browser_download_url\":\"https://github.com/z.zip\"}},\
         {{\"name\":\"Briareus.exe\",\"size\":16,\"digest\":\"sha256:C80137D000014876BBCCCD9E5751C407BA713995FDADC10CED290D585800ED03\",\
         \"browser_download_url\":\"{BUILD_URL}\"}}]}}"
    )
}

// MARK: - Stub

struct Answer {
    url: &'static str,
    status: i32,
    location: Option<&'static str>,
    body: Vec<u8>,
    fail: bool,
}

fn answer(url: &'static str, status: i32, location: Option<&'static str>, body: impl Into<Vec<u8>>) -> Answer {
    Answer { url, status, location, body: body.into(), fail: false }
}

#[derive(Default)]
struct Seen {
    urls: Vec<String>,
    last_accept: Option<String>,
}

struct Stub {
    answers: Vec<Answer>,
    seen: RefCell<Seen>,
}

impl Stub {
    fn new(answers: Vec<Answer>) -> Stub {
        Stub { answers, seen: RefCell::new(Seen::default()) }
    }
    fn fetch(&self, url: &str, accept: &str) -> Result<FetchReply, Option<String>> {
        let mut seen = self.seen.borrow_mut();
        seen.urls.push(url.to_string());
        seen.last_accept = Some(accept.to_string());
        let Some(a) = self.answers.iter().find(|a| a.url == url) else {
            return Ok(FetchReply { status: 404, location: None, body: Vec::new() });
        };
        if a.fail {
            return Err(Some("The request timed out.".into()));
        }
        Ok(FetchReply { status: a.status, location: a.location.map(str::to_string), body: a.body.clone() })
    }
    fn calls(&self) -> usize {
        self.seen.borrow().urls.len()
    }
}

fn check(stub: &Stub) -> Result<UpdateRelease, String> {
    update_check_with(&|url, accept| stub.fetch(url, accept))
}
fn download(stub: &Stub, r: &UpdateRelease) -> Result<Vec<u8>, String> {
    update_download_with(&|url, accept| stub.fetch(url, accept), r)
}

fn parsed_release() -> UpdateRelease {
    UpdateRelease::parse(release_json().as_bytes()).expect("release")
}

// MARK: - Releases and versions

#[test]
fn a_release_reads_its_executable_with_size_and_digest() {
    let r = parsed_release();
    assert_eq!(r.version, "1.85.0");
    assert_eq!(r.page.as_deref(), Some("https://github.com/okanetsolutions/briareus-windows-rs/releases/tag/v1.85.0"));
    assert_eq!(r.url, BUILD_URL);
    assert_eq!(r.sha256, BUILD_SHA);
    assert_eq!(r.size, 16);
    // update_release_free has no counterpart: dropping is ownership.
}

#[test]
fn a_release_without_a_checked_executable_is_refused() {
    let cases = [
        "{\"tag_name\":\"v1.85.0\",\"assets\":[]}".to_string(),
        format!("{{\"tag_name\":\"v1.85.0\",\"assets\":[{{\"name\":\"Briareus.exe\",\"size\":16,\"browser_download_url\":\"{BUILD_URL}\"}}]}}"),
        format!("{{\"tag_name\":\"v1.85.0\",\"assets\":[{{\"name\":\"Briareus.exe\",\"size\":16,\"digest\":\"sha1:abc\",\"browser_download_url\":\"{BUILD_URL}\"}}]}}"),
        format!("{{\"tag_name\":\"v1.85.0\",\"assets\":[{{\"name\":\"Briareus.exe\",\"size\":16,\"digest\":\"sha256:xyz\",\"browser_download_url\":\"{BUILD_URL}\"}}]}}"),
        format!("{{\"tag_name\":\"v1.85.0\",\"assets\":[{{\"name\":\"Briareus.exe\",\"size\":0,\"digest\":\"sha256:{BUILD_SHA}\",\"browser_download_url\":\"{BUILD_URL}\"}}]}}"),
        format!("{{\"tag_name\":\"v1.85.0\",\"assets\":[{{\"name\":\"Briareus.exe\",\"size\":16,\"digest\":\"sha256:{BUILD_SHA}\"}}]}}"),
        format!("{{\"assets\":[{{\"name\":\"Briareus.exe\",\"size\":16,\"digest\":\"sha256:{BUILD_SHA}\",\"browser_download_url\":\"{BUILD_URL}\"}}]}}"),
        "not json".to_string(),
    ];
    for c in &cases {
        assert!(UpdateRelease::parse(c.as_bytes()).is_none(), "{c}");
    }
}

#[test]
fn versions_compare_by_number_not_by_text() {
    assert!(update_newer("v1.85.0", "1.84.0"));
    assert!(update_newer("1.100.0", "1.99.0"));
    assert!(update_newer("2.0.0", "1.99.9"));
    assert!(update_newer("v1.84.1", "1.84.0"));
    assert!(update_newer("1.84.0.1", "1.84.0"));
    assert!(!update_newer("v1.84.0", "1.84.0"));
    assert!(!update_newer("1.83.0", "1.84.0"));
    assert!(!update_newer("1.85.0-beta", "1.84.0"));
    assert!(!update_newer("", "1.84.0"));
    // A NULL candidate has no counterpart: the parameter is a &str.
    assert!(!update_newer("1.85.0", "nightly"));
    assert!(!update_newer("1..2", "1.0"));
    assert!(!update_newer("1.2.3.4.5", "1.0"));
}

#[test]
fn downloads_stay_on_githubs_own_hosts() {
    assert!(update_url_allowed(UPDATE_LATEST_URL));
    assert!(update_url_allowed(BUILD_URL));
    assert!(update_url_allowed(ASSET_URL));
    assert!(update_url_allowed("https://objects.githubusercontent.com/x"));
    assert!(update_url_allowed("HTTPS://GitHub.com/x"));
    assert!(!update_url_allowed("http://github.com/x"));
    assert!(!update_url_allowed("https://github.com.evil.example/x"));
    assert!(!update_url_allowed("https://evilgithubusercontent.com/x"));
    assert!(!update_url_allowed("https://githubusercontent.com/x"));
    assert!(!update_url_allowed("https://github.com@evil.example/x"));
    assert!(!update_url_allowed("https://github.com:8443/x"));
    assert!(!update_url_allowed("https:///x"));
    assert!(!update_url_allowed("/relative"));
    assert!(!update_url_allowed(""));
}

#[test]
fn sha256_matches_the_standard_vectors() {
    assert_eq!(update_sha256(b"abc").as_deref(), Some("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"));
    assert_eq!(update_sha256(b"").as_deref(), Some("e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"));
}

// MARK: - Checking and downloading

#[test]
fn the_check_reads_the_latest_release_from_the_api() {
    let s = Stub::new(vec![answer(UPDATE_LATEST_URL, 200, None, release_json())]);
    let r = check(&s).unwrap();
    assert_eq!(r.version, "1.85.0");
    assert_eq!(s.seen.borrow().last_accept.as_deref(), Some("application/vnd.github+json"));
}

#[test]
fn a_failed_check_says_why() {
    let s = Stub::new(vec![answer(UPDATE_LATEST_URL, 403, None, b"{}")]);
    assert!(check(&s).unwrap_err().contains("limiting"));

    let s = Stub::new(vec![Answer { url: UPDATE_LATEST_URL, status: 0, location: None, body: Vec::new(), fail: true }]);
    assert_eq!(check(&s).unwrap_err(), "The request timed out.");

    let s = Stub::new(vec![answer("https://elsewhere", 200, None, b"")]);
    assert_eq!(check(&s).unwrap_err(), "No release was found on GitHub.");

    let s = Stub::new(vec![answer(UPDATE_LATEST_URL, 500, None, b"")]);
    assert_eq!(check(&s).unwrap_err(), "GitHub answered the update request with HTTP 500.");

    let s = Stub::new(vec![answer(UPDATE_LATEST_URL, 200, None, b"{\"tag_name\":\"v2.0.0\",\"assets\":[]}")]);
    assert!(check(&s).unwrap_err().contains("no Briareus.exe"));

    // Nothing received and no reason given.
    let silent = |_: &str, _: &str| Err(None);
    assert_eq!(update_check_with(&silent).unwrap_err(), "GitHub could not be reached.");
}

#[test]
fn the_download_follows_redirects_and_checks_the_bytes() {
    let s = Stub::new(vec![answer(BUILD_URL, 302, Some(ASSET_URL), b""), answer(ASSET_URL, 200, None, BUILD)]);
    let r = parsed_release();
    let bytes = download(&s, &r).unwrap();
    assert_eq!(bytes, BUILD);
    assert_eq!(s.calls(), 2);
    assert_eq!(s.seen.borrow().urls[1], ASSET_URL);
    assert_eq!(s.seen.borrow().last_accept.as_deref(), Some("application/octet-stream"));
}

#[test]
fn a_download_that_does_not_match_is_refused() {
    let r = parsed_release();
    let bodies: [&'static [u8]; 7] =
        [b"MZ the old build", b"MZ short", b"PE the new build", b"M", b"", b"MP the new build", b"PZ the new build"];
    for body in bodies {
        let s = Stub::new(vec![answer(BUILD_URL, 200, None, body)]);
        let error = download(&s, &r).unwrap_err();
        assert!(error.contains("does not match"), "{error}");
    }
}

#[test]
fn a_redirect_off_github_or_in_a_loop_is_not_followed() {
    let r = parsed_release();
    let s = Stub::new(vec![answer(BUILD_URL, 302, Some("https://evil.example/Briareus.exe"), b"")]);
    let error = download(&s, &r).unwrap_err();
    assert_eq!(s.calls(), 1);
    assert!(error.contains("evil.example"));

    let l = Stub::new(vec![answer(BUILD_URL, 302, Some(BUILD_URL), b"")]);
    let error = download(&l, &r).unwrap_err();
    assert_eq!(l.calls(), 6);
    assert_eq!(error, "The update was redirected too many times.");
}

// MARK: - Installing

fn temp_exe() -> PathBuf {
    static COUNTER: AtomicU32 = AtomicU32::new(0);
    std::env::temp_dir().join(format!("briareus-update-tests-{}-{}.exe", std::process::id(), COUNTER.fetch_add(1, Ordering::Relaxed) + 1))
}
fn with(path: &Path, suffix: &str) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(suffix);
    PathBuf::from(s)
}
fn read_file(path: &Path) -> Option<String> {
    fs::read(path).ok().map(|b| String::from_utf8_lossy(&b).into_owned())
}
fn exists(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

#[test]
fn the_new_build_replaces_the_old_which_is_kept_until_cleanup() {
    let exe = temp_exe();
    let (old, fresh) = (with(&exe, ".old"), with(&exe, ".new"));
    fs::write(&exe, "MZ the old build").unwrap();
    fs::write(&old, "MZ an older backup").unwrap();
    update_install(&exe, BUILD).unwrap();
    assert_eq!(read_file(&exe).as_deref(), Some("MZ the new build"));
    assert_eq!(read_file(&old).as_deref(), Some("MZ the old build"));
    assert!(!exists(&fresh));
    assert!(update_cleanup(&exe));
    assert!(!exists(&old));
    assert!(update_cleanup(&exe));
    let _ = fs::remove_file(&exe);
}

#[test]
fn an_install_that_cannot_move_the_executable_leaves_it_alone() {
    let exe = temp_exe();
    let (fresh, old) = (with(&exe, ".new"), with(&exe, ".old"));
    // Nothing to move aside: the new file must not stay behind.
    let error = update_install(&exe, BUILD).unwrap_err();
    assert!(error.contains("release page"), "{error}");
    assert!(!exists(&fresh) && !exists(&exe));
    // An executable held open without sharing delete cannot be renamed, so it stays where it was.
    fs::write(&exe, "MZ the old build").unwrap();
    // FILE_SHARE_READ alone.
    let held = OpenOptions::new().read(true).share_mode(1).open(&exe).unwrap();
    assert!(update_install(&exe, BUILD).is_err());
    drop(held);
    assert_eq!(read_file(&exe).as_deref(), Some("MZ the old build"));
    assert!(!exists(&fresh) && !exists(&old));
    // A folder it cannot write in.
    let nowhere = with(&exe, ".missing\\Briareus.exe");
    let error = update_install(&nowhere, BUILD).unwrap_err();
    assert!(error.contains("could not be saved"), "{error}");
    let _ = fs::remove_file(&exe);
}
