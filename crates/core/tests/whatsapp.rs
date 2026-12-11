use briareus_core::Json;
use briareus_core::api::{ApiClient, ServerAddress, TransportRequest, TransportResponse};
use briareus_core::whatsapp::{Account, Accounts, Conversation, Message, next_offset, qr_png};
use std::sync::Arc;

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
fn parses_conversations_with_nullable_unread_counts() {
    let value = Json::parse_str(r#"{"conversations":[
        {"id":"15551234567@c.us","name":"Support","unreadCount":3,"lastMessage":null},
        {"id":"42@g.us","name":"","unreadCount":null},
        {"name":"Missing ID"}
    ],"nextOffset":null}"#).unwrap();
    let chats = Conversation::list(&value).unwrap();
    assert_eq!(chats, [
        Conversation { id: "15551234567@c.us".into(), name: "Support".into(), unread_count: Some(3) },
        Conversation { id: "42@g.us".into(), name: "42@g.us".into(), unread_count: None },
    ]);
    assert!(Conversation::list(&Json::object()).is_none());
}

#[test]
fn parses_messages_with_plain_text_and_media() {
    let value = Json::parse_str(r#"{"messages":[
        {"id":"true_42@g.us_a","timestamp":1710000000,"from":"42@g.us","fromMe":false,
         "participant":"15551234567@c.us","text":"Receipt attached","hasMedia":true,
         "media":{"mimetype":"application/pdf","filename":"receipt.pdf"},"ack":null,"replyTo":null},
        {"id":"true_42@g.us_b","timestamp":1709999999,"from":"42@g.us","fromMe":true,
         "participant":"","text":"Thanks","hasMedia":false,"media":null},
        {"id":"","text":"No usable ID"}
    ],"nextOffset":50}"#).unwrap();
    let messages = Message::list(&value).unwrap();
    assert_eq!(messages.len(), 2);
    let first = &messages[0];
    assert_eq!(first.id, "true_42@g.us_a");
    assert_eq!(first.timestamp, 1710000000.0);
    assert_eq!(first.sender, "15551234567@c.us");
    assert!(!first.from_me);
    assert_eq!(first.text, "Receipt attached");
    let media = first.media.as_ref().unwrap();
    assert_eq!(media.mimetype, "application/pdf");
    assert_eq!(media.filename, "receipt.pdf");
    let second = &messages[1];
    assert_eq!(second.sender, "42@g.us");
    assert!(second.from_me);
    assert_eq!(second.text, "Thanks");
    assert!(second.media.is_none());
    assert!(Message::list(&Json::object()).is_none());
}

#[test]
fn parses_the_next_supported_offset() {
    for (value, expected) in [
        (r#"{"nextOffset":50}"#, Some(50)),
        (r#"{"nextOffset":100000}"#, Some(100000)),
        (r#"{"nextOffset":100050}"#, None),
        (r#"{"nextOffset":null}"#, None),
        ("{}", None),
    ] {
        assert_eq!(next_offset(&Json::parse_str(value).unwrap()), expected);
    }
}

#[test]
fn reads_the_png_envelope() {
    let value = Json::parse_str(r#"{"mimetype":"image/png","data":"iVBORw0KGgo="}"#).unwrap();
    assert_eq!(qr_png(&value).as_deref(), Some(b"\x89PNG\r\n\x1a\n".as_slice()));
    let wrong_type = Json::parse_str(r#"{"mimetype":"text/plain","data":"iVBORw0KGgo="}"#).unwrap();
    assert!(qr_png(&wrong_type).is_none());
}

#[test]
fn downloads_media_with_the_paired_token_and_encoded_ids() {
    let address = ServerAddress::parse("https://example.com").unwrap();
    let client = ApiClient::new(&address, &format!("brm_{}", "a".repeat(43))).unwrap();
    let args = Json::parse_str(r#"{"id":"work","chat":"42@g.us","message":"true_42@g.us_a/b+="}"#).unwrap();
    client.set_transport(Arc::new(|req: &TransportRequest<'_>| {
        assert_eq!(req.method, "GET");
        assert_eq!(req.url, "https://example.com/api/v1/whatsapp/accounts/work/conversations/42%40g.us/messages/true_42%40g.us_a%2Fb%2B%3D/media");
        assert!(req.headers.iter().any(|(name, value)| *name == "Authorization" && value.starts_with("Bearer brm_")));
        assert!(req.headers.contains(&("Accept", "*/*")));
        assert!(req.body.is_empty());
        Ok(TransportResponse {
            status: 200, content_type: Some("application/pdf".into()), body: b"%PDF-\xff".to_vec(), ..Default::default()
        })
    }));
    assert_eq!(client.whatsapp_media(args.clone()).unwrap(), b"%PDF-\xff");

    client.set_transport(Arc::new(|_: &TransportRequest<'_>| Ok(TransportResponse {
        status: 404, content_type: Some("application/json".into()), body: br#"{"error":"Media unavailable"}"#.to_vec(),
        ..Default::default()
    })));
    assert_eq!(client.whatsapp_media(args).unwrap_err().status, 404);
}
