use briareus_core::Json;
use briareus_core::whatsapp::{Account, Accounts, qr_png};

#[test]
fn parses_account_list_and_status() {
    let value = Json::parse_str(r#"{
        "configured":true,
        "accounts":[
            {"id":"default","status":"WORKING","me":{"id":"15551234567@c.us","name":"Operator"}},
            {"id":"work","status":"SCAN_QR_CODE","me":null},
            {"status":"FAILED"}
        ]
    }"#).unwrap();
    let parsed = Accounts::parse(&value).unwrap();
    assert!(parsed.configured);
    assert_eq!(parsed.accounts.len(), 2);
    assert_eq!(parsed.accounts[0], Account { id: "default".into(), status: "WORKING".into(), name: "Operator".into() });
    assert_eq!(parsed.accounts[1], Account { id: "work".into(), status: "SCAN_QR_CODE".into(), name: "work".into() });
    let disabled = Json::parse_str(r#"{"configured":false,"accounts":[]}"#).unwrap();
    assert_eq!(Accounts::parse(&disabled), Some(Accounts { configured: false, accounts: vec![] }));
    assert!(Accounts::parse(&Json::object()).is_none());
}

#[test]
fn reads_the_png_envelope() {
    let value = Json::parse_str(r#"{"mimetype":"image/png","data":"iVBORw0KGgo="}"#).unwrap();
    assert_eq!(qr_png(&value).as_deref(), Some(b"\x89PNG\r\n\x1a\n".as_slice()));
    let wrong_type = Json::parse_str(r#"{"mimetype":"text/plain","data":"iVBORw0KGgo="}"#).unwrap();
    assert!(qr_png(&wrong_type).is_none());
}
