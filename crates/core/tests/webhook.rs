//! Port of tests/core_webhook_tests.c: cap texts and the PUT body.

use briareus_core::json::Json;
use briareus_core::webhook::*;

#[test]
fn caps_load() {
    let hook = Json::parse_str("{\"perHour\":120,\"maxTurns\":0}").unwrap();
    assert_eq!(webhook_field_text(&hook, WebhookField::PerHour), "120");
    assert_eq!(webhook_field_text(&hook, WebhookField::MaxTurns), "0");
    let hook = Json::object();
    assert_eq!(webhook_field_text(&hook, WebhookField::PerHour), "30");
    assert_eq!(webhook_field_text(&hook, WebhookField::MaxTurns), "10");
}

#[test]
fn save_caps() {
    let body = webhook_save(true, false, true, [Some(" 30 "), Some("0")]).unwrap();
    let expected =
        Json::parse_str("{\"armed\":true,\"instructions\":false,\"sshUnattended\":true,\"perHour\":30,\"maxTurns\":0}").unwrap();
    assert_eq!(body, expected);
    let again = Json::parse_str(&body.serialize(false)).unwrap();
    assert_eq!(again.get("maxTurns").int_or(-1), 0);
    for (i, (hours, turns)) in [("1", "1"), ("600", "1000")].into_iter().enumerate() {
        let body = webhook_save(false, true, false, [Some(hours), Some(turns)]).unwrap();
        assert_eq!(body.get("perHour").int_or(-1), if i > 0 { 600 } else { 1 });
        assert_eq!(body.get("maxTurns").int_or(-1), if i > 0 { 1000 } else { 1 });
    }
}

#[test]
fn invalid_caps() {
    let bad = [None, Some(""), Some(" "), Some("-1"), Some("1.5"), Some("1e2"), Some("NaN"), Some("2x"), Some("999999999999999999999999")];
    for field in WebhookField::ALL {
        for text in bad {
            let mut caps = [Some("30"), Some("10")];
            caps[field as usize] = text;
            assert_eq!(webhook_save(false, false, false, caps), Err(field), "{field:?} {text:?}");
        }
    }
    assert_eq!(webhook_save(false, false, false, [Some("0"), Some("10")]), Err(WebhookField::PerHour));
    assert_eq!(webhook_save(false, false, false, [Some("601"), Some("10")]), Err(WebhookField::PerHour));
    assert_eq!(webhook_save(false, false, false, [Some("30"), Some("1001")]), Err(WebhookField::MaxTurns));
}
