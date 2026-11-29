//! credentials.rs, which the C suites did not cover directly. The token round trip uses an origin of its own (a `.invalid`
//! host named for this process), so the user's saved tokens are never read or changed. The registry settings are only
//! read: writing them would change the user's own HKCU\Software\Okanet\Briareus.

use briareus_core::credentials::*;
use briareus_core::sleep::SLEEP_CHOICES;

#[test]
fn a_token_round_trips_through_credential_manager_under_its_origin() {
    let origin = format!("https://briareus-rust-tests-{}.invalid", std::process::id());
    let other = format!("{origin}:8443");
    assert!(credentials_remove(&origin));
    assert_eq!(credentials_read(&origin), Ok(None));
    assert!(credentials_save("brm_test_token", &origin));
    assert_eq!(credentials_read(&origin), Ok(Some("brm_test_token".to_string())));
    // Another origin has a token of its own.
    assert_eq!(credentials_read(&other), Ok(None));
    assert!(credentials_save("brm_replaced", &origin));
    assert_eq!(credentials_read(&origin), Ok(Some("brm_replaced".to_string())));
    assert!(credentials_remove(&origin));
    assert_eq!(credentials_read(&origin), Ok(None));
    // Removing what is not there is not a failure.
    assert!(credentials_remove(&origin));
}

#[test]
fn a_failed_store_says_what_to_do() {
    assert_eq!(
        credentials_failure_text(),
        "Could not access the device token in Credential Manager. Sign in to Windows again and try again."
    );
    assert_eq!(CredentialsFailed.to_string(), credentials_failure_text());
}

#[test]
fn saved_sleep_minutes_read_as_one_of_the_choices() {
    assert!(SLEEP_CHOICES.contains(&settings_read_sleep()));
}
