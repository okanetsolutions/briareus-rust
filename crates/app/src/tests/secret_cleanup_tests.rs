//! Port of tests/app_secret_cleanup_tests.c: an SSH server form's clone carries its typed passwords in drafts of its
//! own, never in its row, and both forms' password drafts and boxes are gone once destroyed.

use crate::screens::settings::internal::*;
use crate::screens::settings::ssh::{EN_CHANGE, SshForm, ssh_settings_screen_new};
use crate::screens::ScreenRef;
use crate::testing::ScreenFixture;
use briareus_core::json::Json;
use briareus_core::models::Route;
use briareus_core::ssh_settings::{SSH_SECRET_COUNT, SSH_SECRET_KEYS};

/// The sentinel the C suite types into both password boxes (its `heap_marker`).
const MARKER: &str = "fixture-secret-marker-7f3a";

fn with_form<R>(form: &ScreenRef, f: impl FnOnce(&mut SshForm) -> R) -> R {
    form.with_as(|s: &mut SshForm, _| f(s)).expect("the form is idle")
}

#[test]
fn ssh_actual_clone_constructor_erases_private_json_copies_before_free() {
    let routes = [("GET", "/settings/ssh/servers"), ("POST", "/settings/ssh/servers")]
        .iter()
        .map(|(m, p)| Route { method: m.to_string(), path: p.to_string(), access: "admin".to_string() })
        .collect();
    let mut f = ScreenFixture::new(routes);
    let row = Json::parse_str(r#"{"id":7,"repo":"o/r","host":"fixture.invalid","username":"fixture","port":22,"hasPassword":true,"hasSudoPassword":true}"#).unwrap();
    let form = ssh_settings_screen_new(Some(&row), None);
    f.mount(&form);
    form.with(|s, cx| s.visible(cx, true));
    for field in S_PASSWORD..=S_SUDO_PASSWORD {
        let edit = with_form(&form, |s| s.edits[field].unwrap());
        set_edit_text(edit, MARKER);
        form.with(|s, cx| s.command(cx, ID_SSH_FIELD + field as i32, EN_CHANGE, edit));
    }
    let clone = form.with_as(|s: &mut SshForm, cx| s.clone_screen(cx)).expect("the form is idle");
    // Skipped: `heap_erased >= 2` and `heap_unwiped == 0` scan the C allocator for the sentinel in freed JSON copies;
    // Rust's allocator is not observable here. The constructor's and clone's copies go through `ssh_secrets_scrub`.
    let clone = clone.expect("the form is cloned");
    with_form(&clone, |c| {
        assert_eq!(c.id, 0.0);
        assert!(c.dirty);
        for f in 0..SSH_SECRET_COUNT {
            assert!(c.row.get(SSH_SECRET_KEYS[f]).is_null());
            assert!(!c.secrets.fields[f].stored);
            assert!(!c.secrets.fields[f].remove);
            assert_eq!(c.secrets.fields[f].text(), MARKER);
        }
    });
    clone.destroy();
    // What can be checked in Rust: the clone's drafts are erased (empty) once it is destroyed.
    with_form(&clone, |c| {
        assert!(c.secrets.fields.iter().all(|v| v.bytes() == 0));
        assert!(c.edits.iter().all(Option::is_none));
    });
    form.destroy();
    // Skipped: `heap_unwiped == 0` and `heap_live == 0` (no allocator to scan); the form's own drafts and boxes are gone.
    with_form(&form, |s| {
        assert!(s.secrets.fields.iter().all(|v| v.bytes() == 0));
        assert!(s.edits.iter().all(Option::is_none));
        for key in SSH_SECRET_KEYS {
            assert!(s.row.get(key).is_null());
        }
    });
}
