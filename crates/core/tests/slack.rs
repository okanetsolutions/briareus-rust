use briareus_core::json::Json;
use briareus_core::slack::{Approval, Workspace, decision_result, scrub_workspace_secrets};

fn json(value: &str) -> Json {
    Json::parse_str(value).unwrap()
}

#[test]
fn parses_public_workspace_lists_and_save_receipts() {
    let row = r#"{"id":1791403200000,"label":"","team":"Acme","user":"sam","hasToken":true,"hasSigningSecret":true,"eventsUrl":"https://example.com/events","token":"private","signingSecret":"also-private"}"#;
    let workspaces = Workspace::list(&json(&format!(r#"{{"workspaces":[null,{row}],"defaults":{{"label":""}}}}"#))).unwrap();
    assert_eq!(workspaces.len(), 1);
    let workspace = &workspaces[0];
    assert_eq!(workspace.id, 1_791_403_200_000);
    assert_eq!(workspace.name(), "Acme");
    assert_eq!(workspace.user, "sam");
    assert!(workspace.has_token && workspace.has_signing_secret);
    assert_eq!(workspace.events_url, "https://example.com/events");
    let receipt = Workspace::saved(&json(&format!(r#"{{"workspace":{row}}}"#))).unwrap();
    assert_eq!(receipt.id, workspace.id);
    assert!(!format!("{receipt:?}").contains("private"));
    assert!(Workspace::list(&json("{}")).is_none());
    assert!(Workspace::saved(&json(r#"{"workspace":{"id":2.5}}"#)).is_none());
}

#[test]
fn parses_pending_requests_and_terminal_decisions() {
    let requests = Approval::list(&json(r##"{"requests":[
        {"id":"one","status":"pending","workspaceLabel":"Acme","sendsAs":"sam","repo":"o/r","sessionTitle":"Send update",
         "to":{"kind":"channel","id":"C1","label":"#general"},"text":"Hello","threadTs":"1700000000.000001","unattended":true},
        {"id":"two","status":"sent"}, {"status":"pending"}
    ]}"##)).unwrap();
    assert_eq!(requests.len(), 1);
    let request = &requests[0];
    assert_eq!(request.id, "one");
    assert_eq!(request.workspace, "Acme");
    assert_eq!(request.sender, "sam");
    assert_eq!(request.repo, "o/r");
    assert_eq!(request.session, "Send update");
    assert_eq!(request.destination, "#general");
    assert_eq!(request.text, "Hello");
    assert_eq!(request.thread, "1700000000.000001");
    assert!(request.unattended);
    assert!(Approval::list(&json("{}")).is_none());
    assert!(decision_result(&json(r#"{"request":{"status":"sent"}}"#)).is_ok());
    assert!(decision_result(&json(r#"{"request":{"status":"denied","error":"The user denied this message"}}"#)).is_ok());
    assert_eq!(decision_result(&json(r#"{"request":{"status":"failed","error":"channel_not_found"}}"#)), Err("channel_not_found"));
    assert!(decision_result(&json("{}")).is_err());
}

#[test]
fn workspace_secret_scrub_leaves_only_public_arguments() {
    let mut body = json(r#"{"id":8,"label":"Team","token":"private","signingSecret":"secret"}"#);
    scrub_workspace_secrets(&mut body);
    assert_eq!(body, json(r#"{"id":8,"label":"Team"}"#));
}
