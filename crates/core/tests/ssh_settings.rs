//! Port of tests/core_ssh_settings_tests.c: per-field capabilities, keep/replace/remove, byte limits and the
//! acknowledgement of saved drafts.
#![allow(clippy::needless_range_loop)]

use briareus_core::json::Json;
use briareus_core::ssh_settings::*;

fn obj(text: &str) -> Json {
    Json::parse_str(text).unwrap()
}

#[test]
fn capability_matrix() {
    for mask in 0..4 {
        for stored in 0..2 {
            let mut row = Json::object();
            for (f, flag) in SSH_SECRET_FLAGS.iter().enumerate() {
                if mask & (1 << f) != 0 {
                    row.set_bool(flag, stored != 0);
                }
            }
            let rows = Json::Array(vec![row.clone()]);
            let s = SshSecrets::new(&row, &rows, false);
            for f in 0..2 {
                assert_eq!(s.fields[f].offered, mask & (1 << f) != 0);
                assert_eq!(s.fields[f].stored, stored != 0 && mask & (1 << f) != 0);
            }
            let s = SshSecrets::new(&Json::Null, &rows, true);
            for f in 0..2 {
                assert_eq!(s.fields[f].offered, mask & (1 << f) != 0);
                assert!(!s.fields[f].stored);
            }
        }
    }
    let s = SshSecrets::new(&Json::Null, &Json::array(), true);
    assert!(s.fields[0].offered && s.fields[1].offered);
    let s = SshSecrets::new(&Json::Null, &Json::Null, true);
    assert!(!s.fields[0].offered && !s.fields[1].offered);
    let row = obj("{\"hasPassword\":null,\"hasSudoPassword\":false}");
    let s = SshSecrets::new(&row, &Json::Null, false);
    assert!(s.fields[0].offered);
    assert!(!s.fields[0].stored);
}

#[test]
fn modes_and_clone() {
    let row = obj("{\"hasPassword\":true,\"hasSudoPassword\":false}");
    let mut s = SshSecrets::new(&row, &Json::Null, false);
    let mut body = row.clone();
    assert!(s.body(&mut body).is_ok());
    assert!(body.get("password").is_null());
    assert!(body.get("hasPassword").is_null());
    assert!(!s.changed());
    s.toggle(0);
    assert!(s.changed());
    assert!(s.body(&mut body).is_ok());
    assert_eq!(body.get("password").str(), Some(""));
    s.set(0, "fixture draft");
    assert!(!s.fields[0].remove);
    assert!(s.body(&mut body).is_ok());
    assert_eq!(body.get("password").str(), Some("fixture draft"));
    let copy = s.clone_drafts();
    assert!(copy.fields[0].offered);
    assert!(!copy.fields[0].stored);
    assert_eq!(copy.fields[0].text(), "fixture draft");
    s.toggle(0);
    let copy = s.clone_drafts();
    assert!(!copy.fields[0].remove);
    assert_eq!(copy.fields[0].bytes(), 0);
    s.toggle(0);
    assert!(!s.changed());
    s.fields[1].offered = false;
    s.set(1, "fixture draft");
    s.toggle(1);
    assert!(s.body(&mut body).is_ok());
    assert!(body.get("sudoPassword").is_null());
    assert!(s.changed());
    ssh_secrets_scrub(&mut body);
}

#[test]
fn validation() {
    let row = obj("{\"hasPassword\":false,\"hasSudoPassword\":false}");
    let mut s = SshSecrets::new(&row, &Json::Null, false);
    // 511 two-byte code points plus one ASCII byte is exactly the byte limit.
    let mut text = "\u{e9}".repeat(511);
    text.push_str("xxx");
    for f in 0..2 {
        for mode in 0..6 {
            let v: &str = match mode {
                0 => &text[..1023],
                1 => &text[..1024],
                2 => "a\rb",
                3 => "a\nb",
                4 => "a\0b",
                _ => " x ",
            };
            s.set(f, v);
            let mut body = Json::object();
            let result = s.body(&mut body);
            assert_eq!(result.is_ok(), mode == 0 || mode == 5, "field {f} mode {mode}");
            if let Err(e) = &result {
                assert!(!e.contains("fixture"));
            }
            ssh_secrets_scrub(&mut body);
            s.set(f, "");
        }
    }
}

#[test]
fn acknowledgement() {
    let mut row = obj("{\"hasPassword\":false,\"hasSudoPassword\":false}");
    let mut s = SshSecrets::new(&row, &Json::Null, false);
    s.set(0, "fixture draft");
    s.set(1, "fixture sudo");
    let mut revisions = [s.fields[0].revision, s.fields[1].revision];
    assert_eq!(revisions, s.revisions());
    let mut body = Json::object();
    assert!(s.body(&mut body).is_ok());
    assert!(!s.saved(&row, &body, revisions));
    assert!(s.fields[0].bytes() > 0 && s.fields[1].bytes() > 0);
    s.set(0, "newer draft");
    row.set_bool("hasPassword", true);
    row.set_bool("hasSudoPassword", true);
    assert!(s.saved(&row, &body, revisions));
    assert_eq!(s.fields[0].text(), "newer draft");
    assert_eq!(s.fields[1].bytes(), 0);
    assert!(s.fields[0].stored);
    row.remove("hasPassword");
    assert!(!s.saved(&row, &body, revisions));
    assert!(!s.fields[0].offered);
    assert!(!s.fields[0].stored);
    assert!(s.fields[0].bytes() > 0);
    let mut unrelated = Json::object();
    assert!(s.body(&mut unrelated).is_ok());
    assert!(unrelated.get("password").is_null());
    revisions[0] = s.fields[0].revision;
    assert!(s.saved(&row, &unrelated, revisions));
    assert!(s.fields[0].bytes() > 0);
    ssh_secrets_scrub(&mut body);
}
