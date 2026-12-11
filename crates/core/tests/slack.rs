use briareus_core::api::{ApiClient, ApiStreamCancel, ServerAddress, StubTransport};
use briareus_core::json::Json;
use briareus_core::slack::{
    Approval, Conversation, Message, MessageUpdate, Person, Workspace, decision_result, merge_history, scrub_workspace_secrets, send_changed,
};
use std::sync::Arc;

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
fn parses_channel_and_dm_rows_and_directory_names() {
    let list = Conversation::page(&json(r#"{"conversations":[{"id":"C1","name":"general"},{"id":"D2","is_im":true,"user":"U2"}],"nextCursor":"page=="}"#)).unwrap();
    assert_eq!(list.next, "page==");
    assert_eq!(list.items[0].name, "#general");
    assert_eq!(list.items[1].user, "U2");
    let details = Conversation::one(&json(r#"{"conversation":{"id":"C1","name":"general","topic":{"value":"Team notices"}}}"#)).unwrap();
    assert_eq!(details.topic, "Team notices");
    let dm = Conversation::one(&json(r#"{"conversation":{"id":"D2","user":"U2","is_im":true}}"#)).unwrap();
    assert_eq!(dm.id, "D2");
    assert_eq!(dm.user, "U2");
    let people = Person::page(&json(r#"{"people":[{"id":"U2","name":"sam","profile":{"display_name":"Sam","real_name":"Samantha"}},{"id":"U3","name":"dev","deleted":true}],"nextCursor":"people=="}"#)).unwrap();
    assert_eq!(people.next, "people==");
    assert_eq!(people.items[0].name, "Sam");
    assert_eq!(people.items[1].name, "dev");
    assert!(people.items[1].deleted);
    assert!(Conversation::page(&json("{}")).is_none());
    assert!(Person::page(&json("{}")).is_none());
}

#[test]
fn parses_history_and_thread_pages_and_the_send_receipt() {
    let page = Message::page(&json(r#"{"messages":[
        {"ts":"1700000000.000001","user":"U2","text":"Update","reply_count":2,"files":[{"id":"F1","name":"notes.txt"}]},
        {"ts":"1700000000.000002","thread_ts":"1700000000.000001","bot_profile":{"name":"Example bot"},"text":"Reply"},
        {"text":"missing timestamp"}
    ],"nextCursor":"history==","hasMore":true}"#)).unwrap();
    assert_eq!(page.next, "history==");
    assert_eq!(page.items.len(), 2);
    let parent = &page.items[0];
    assert_eq!(parent.ts, "1700000000.000001");
    assert_eq!(parent.author, "U2");
    assert_eq!(parent.text, "Update");
    assert_eq!(parent.replies, 2);
    assert_eq!(parent.files[0].id, "F1");
    assert_eq!(parent.files[0].name, "notes.txt");
    assert_eq!(page.items[1].bot_name, "Example bot");
    assert_eq!(page.items[1].text, "Reply");
    assert!(Message::page(&json("{}")).is_none());
    assert!(!send_changed(&json(r#"{"channel":"C1","ts":"1700000000.000003","message":{}}"#)));
    assert!(send_changed(&json(r#"{"channel":"C1","ts":"1700000000.000003","workspaceChanged":true}"#)));
}

#[test]
fn a_live_delete_removes_a_message_even_when_the_newest_page_still_has_it() {
    let payload = br#"{"workspaceId":22,"event":{"channel":"C1","deleted_ts":"1700000000.000001"}}"#;
    let (channel, deletion) = MessageUpdate::parse("message.deleted", payload).unwrap();
    assert_eq!(channel, "C1");
    assert!(MessageUpdate::parse("message.deleted", br#"{"event":{"channel":"C1"}}"#).is_none());

    let mut history = Message::page(&json(r#"{"messages":[
        {"ts":"1700000000.000001","text":"Deleted"},
        {"ts":"1699999999.000001","text":"Older"}
    ]}"#)).unwrap().items;
    let newest = Message::page(&json(r#"{"messages":[
        {"ts":"1700000000.000002","text":"New"},
        {"ts":"1700000000.000001","text":"Deleted"}
    ]}"#)).unwrap().items;
    merge_history(&mut history, newest, vec![deletion]);
    let text: Vec<_> = history.iter().map(|message| message.text.as_str()).collect();
    assert_eq!(text, ["New", "Older"]);
}

#[test]
fn download_returns_bytes_from_the_slack_file_route_and_preserves_refusals() {
    let stub = Arc::new(StubTransport::default());
    let address = ServerAddress::parse("https://example.com").unwrap();
    let client = ApiClient::new(&address, "brm_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa").unwrap();
    client.set_transport(stub.clone());
    {
        let mut state = stub.state();
        state.status = 200;
        state.content_type = Some("application/octet-stream".into());
        state.body = Some("\0ÿ\r\n".into());
    }
    let args = json(r#"{"id":1791403200000,"file":"F123"}"#);
    let cancel = ApiStreamCancel::new();
    assert_eq!(client.slack_file(args.clone(), &cancel).unwrap(), [0, 195, 191, 13, 10]);
    assert_eq!(stub.state().last_method.as_deref(), Some("GET"));
    assert_eq!(stub.state().last_url.as_deref(), Some("https://example.com/api/v1/slack/workspaces/1791403200000/files/F123"));
    stub.json(404, r#"{"error":"Unknown Slack file"}"#);
    assert_eq!(client.slack_file(args, &cancel).unwrap_err().status, 404);
}

#[test]
fn workspace_secret_scrub_leaves_only_public_arguments() {
    let mut body = json(r#"{"id":8,"label":"Team","token":"private","signingSecret":"secret"}"#);
    scrub_workspace_secrets(&mut body);
    assert_eq!(body, json(r#"{"id":8,"label":"Team"}"#));
}
