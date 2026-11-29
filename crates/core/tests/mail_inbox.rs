//! Port of tests/core_mail_inbox_tests.c: message models, pagination, privacy pruning, filters and conversations.

use briareus_core::json::Json;
use briareus_core::mail::*;
use briareus_core::mail_group::*;

fn message(account: i32, id: &str, date: f64) -> Json {
    let mut j = Json::parse_str("{\"from\":{\"name\":\"Sender\",\"address\":\"sender@example.com\"},\"to\":[{\"address\":\"recipient@example.com\"}],\"cc\":[{\"name\":\"Copy\",\"address\":\"cc@example.com\"}],\"replyTo\":[{\"address\":\"reply@example.com\"}],\"subject\":\"Subject\",\"snippet\":\"Preview\",\"threadId\":\"thread/+=\",\"labels\":[\"INBOX\",\"My folder\"],\"isRead\":false,\"inInbox\":true,\"isStarred\":true,\"attachments\":[{\"id\":\"a\",\"name\":\"report.pdf\",\"mimeType\":\"application/pdf\",\"size\":2048}],\"webUrl\":\"https://outlook.office.com/mail/id/abc\",\"body\":{\"text\":\"HTML-only mail rendered as text <script>literal</script>\\n[link](https://evil.example)\",\"html\":\"<script>alert(1)</script><img src='https://remote'>\",\"truncated\":true}}").unwrap();
    j.set_num("accountId", account as f64);
    j.set("id", id);
    j.set_num("receivedAt", date);
    j
}

fn page(account: i32, id: &str, date: f64, cursor: Option<&str>) -> Json {
    let mut j = Json::object();
    j.set("messages", vec![message(account, id, date)]);
    j.set("nextCursor", cursor);
    j
}

fn parse_page(j: &Json) -> MailMessages {
    MailMessages::parse(j).unwrap()
}

#[test]
fn bodies() {
    let mut j = message(7, "a/+=", 123456.0);
    let m = MailMessage::parse(&j, false).unwrap();
    assert!(m.text.is_none());
    assert!(!m.truncated);
    assert_eq!(m.account_id, 7);
    assert_eq!(m.id, "a/+=");
    assert_eq!(m.sender, "Sender <sender@example.com>");
    assert_eq!(m.to, "recipient@example.com");
    assert_eq!(m.cc, "Copy <cc@example.com>");
    assert_eq!(m.reply_to, "reply@example.com");
    assert_eq!(m.thread_id.as_deref(), Some("thread/+="));
    assert_eq!(m.subject.as_deref(), Some("Subject"));
    assert_eq!(m.snippet.as_deref(), Some("Preview"));
    assert!(m.in_inbox && !m.is_read && m.is_starred);
    assert_eq!(m.labels.len(), 2);
    assert_eq!(m.labels[1], "My folder");
    assert_eq!(m.received_at, 123456.0);
    assert_eq!(m.web_url.as_deref(), Some("https://outlook.office.com/mail/id/abc"));
    assert_eq!(m.attachments.len(), 1);
    assert_eq!(m.attachments[0].name.as_deref(), Some("report.pdf"));
    assert_eq!(m.attachments[0].size, 2048.0);
    assert_eq!(m.attachments[0].id.as_deref(), Some("a"));
    assert_eq!(m.attachments[0].mime_type.as_deref(), Some("application/pdf"));
    let m = MailMessage::parse(&j, true).unwrap();
    assert!(m.truncated);
    let text = m.text.unwrap();
    assert!(text.contains("<script>literal</script>"));
    assert!(!text.contains("alert(1)"));
    assert!(!m.is_read);
    let mut b = Json::object();
    b.set("html", "<img src='https://remote'>");
    j.set("body", b);
    assert!(MailMessage::parse(&j, true).unwrap().text.is_none()); // No client HTML fallback.
    j.remove("body");
    assert!(MailMessage::parse(&j, true).is_none());
    j.set("webUrl", "javascript:alert(1)");
    assert!(MailMessage::parse(&j, false).unwrap().web_url.is_none());
    j.set("id", "");
    assert!(MailMessage::parse(&j, false).is_none());
    j.set("id", "a");
    j.set_num("accountId", -1.0);
    assert!(MailMessage::parse(&j, false).is_none());
    j.set_num("accountId", 7.5);
    assert!(MailMessage::parse(&j, false).is_none());
    let bad = [
        None,
        Some(""),
        Some("https://"),
        Some("http://gmail.com"),
        Some("javascript:alert(1)"),
        Some("data:text/html,hello"),
        Some("https://user@host/"),
        Some("https://host\\evil/"),
        Some("https://host/\nfile"),
        Some("https://host/ a"),
        Some("https://evil%40host/"),
        Some("https://%65vil.example/"),
    ];
    for url in bad {
        assert!(!mail_message_web_url_safe(url), "{url:?}");
    }
    assert!(mail_message_web_url_safe(Some("https://mail.google.com/mail/u/0/#inbox/id")));
    assert!(mail_message_web_url_safe(Some("https://AZaz09-host.example:8443/message")));
    assert!(mail_message_web_url_safe(Some("https://[::1]/message")));
    assert!(!mail_message_web_url_safe(Some("https://host_name/message")));
    assert!(!mail_message_web_url_safe(Some("https://host\x7f/message")));
}

#[test]
fn pagination() {
    let mut all = MailMessages::default();
    all.append(parse_page(&page(7, "same", 200.0, Some("opaque/+="))));
    assert_eq!(all.messages.len(), 1);
    assert_eq!(all.next_cursor.as_deref(), Some("opaque/+="));
    all.append(parse_page(&page(8, "same", 300.0, Some("second"))));
    assert_eq!(all.messages.len(), 2);
    assert_eq!(all.messages[0].account_id, 8);
    all.append(parse_page(&page(7, "same", 200.0, Some("third"))));
    assert_eq!(all.messages.len(), 2);
    all.append(parse_page(&page(7, "older", 100.0, None)));
    assert_eq!(all.messages.len(), 3);
    assert!(all.next_cursor.is_none());
    assert_eq!(all.messages[2].id, "older");
    assert!(all.find(8, "same").is_some());
    assert!(all.find(7, "same").is_some());
    assert!(all.find(9, "same").is_none());
    assert!(all.find(7, "absent").is_none());
    assert!(MailMessages::parse(&page(7, "same", 200.0, Some(""))).is_none());
    assert!(MailMessages::parse(&Json::parse_str("{\"messages\":[{\"id\":\"bad\"}],\"nextCursor\":null}").unwrap()).is_none());
    assert!(MailMessages::parse(&Json::parse_str("{\"messages\":[],\"nextCursor\":4}").unwrap()).is_none());
    assert!(MailMessages::parse(&Json::object()).is_none());
    assert!(MailMessages::parse(&Json::parse_str("{\"messages\":[],\"nextCursor\":null}").unwrap()).is_some());
}

#[test]
fn privacy() {
    let mut all = MailMessages::default();
    all.append(parse_page(&page(7, "one", 100.0, Some("next"))));
    all.append(parse_page(&page(8, "two", 200.0, Some("next"))));
    let j = Json::parse_str("{\"accounts\":[{\"id\":7,\"provider\":\"gmail\",\"email\":\"one@example.com\",\"status\":\"connected\"}],\"providers\":[\"gmail\"]}").unwrap();
    let mut a = MailAccounts::parse(&j).unwrap();
    assert!(a.readable(7));
    assert!(!a.readable(8));
    assert!(all.prune(&a));
    assert_eq!(all.messages.len(), 1);
    assert_eq!(all.messages[0].account_id, 7);
    assert!(all.next_cursor.is_none());
    assert!(!all.prune(&a));
    a.accounts[0].status = Some("reauth".into());
    assert!(!a.readable(7));
    assert!(all.prune(&a));
    assert!(all.messages.is_empty());
}

#[test]
fn filters() {
    let mut f = MailFilter::new();
    let j = f.args(None);
    assert_eq!(j.count(), 1);
    assert_eq!(j.get("limit").int_or(0), 50);
    f.account = 8;
    f.q = Some("query &=".into());
    f.label = Some("My /folder".into());
    f.thread = Some("thread/+=".into());
    for flag in 0..=1 {
        (f.unread, f.inbox, f.starred) = (flag, flag, flag);
        let j = f.args(Some("cursor/+="));
        assert_eq!(j.get("account").int_or(0), 8);
        assert_eq!(j.get("q").str(), Some("query &="));
        assert_eq!(j.get("label").str(), Some("My /folder"));
        assert_eq!(j.get("thread").str(), Some("thread/+="));
        assert_eq!(j.get("cursor").str(), Some("cursor/+="));
        assert_eq!(j.get("unread").int_or(-1), flag);
        assert_eq!(j.get("inbox").int_or(-1), flag);
        assert_eq!(j.get("starred").int_or(-1), flag);
    }
    f.clear();
    assert!(f.q.is_none() && f.account == 0 && f.unread == -1);
    assert_eq!(f.args(Some("")).count(), 1);
    for status in [0, 400, 401, 403, 404, 409, 429, 500, 503] {
        assert!(!mail_read_error(status, false).is_empty());
    }
    assert!(mail_read_error(404, true).contains("removed"));
}

fn row(account_id: i32, id: &str, thread_id: Option<&str>, sender: &str, received_at: f64, is_read: bool, is_starred: bool) -> MailMessage {
    MailMessage {
        account_id,
        id: id.into(),
        thread_id: thread_id.map(str::to_string),
        sender: sender.into(),
        received_at,
        is_read,
        is_starred,
        ..Default::default()
    }
}

#[test]
fn conversations() {
    let rows = [
        row(7, "latest", Some("shared"), "Person <person@example.com>", 400.0, true, false),
        row(8, "other-account", Some("shared"), "notify@example.com", 300.0, true, false),
        row(7, "middle", Some("shared"), "no-reply@example.com", 200.0, false, true),
        row(7, "oldest", Some("shared"), "", 100.0, true, false),
    ];
    let groups = mail_groups_build(&rows, true);
    assert_eq!(groups.len(), 2);
    assert_eq!(groups[0].primary, 0);
    assert_eq!(groups[0].members, [3, 2, 0]);
    assert!(groups[0].unread && groups[0].starred);
    assert!(!groups[0].notification); // The primary controls classification, even when an older member is automated.
    assert_eq!(groups[1].primary, 1);
    assert_eq!(groups[1].members, [1]);
    assert!(!groups[1].unread && !groups[1].starred && groups[1].notification);
    assert_eq!(rows[0].id, "latest");
    assert!(rows[0].is_read);
    assert!(!rows[2].is_read);
    // mail_groups_free's double-free safety has no Rust counterpart.
}

#[test]
fn separate_messages() {
    let rows = [
        row(7, "", None, "", 0.0, true, false),
        row(7, "", Some(""), "", 0.0, true, false),
        row(7, "", None, "", 0.0, false, true),
        row(7, "", Some("thread"), "", 0.0, true, false),
        row(7, "", Some("thread"), "", 0.0, true, false),
    ];
    let groups = mail_groups_build(&rows, true);
    assert_eq!(groups.len(), 4);
    for (i, g) in groups.iter().take(3).enumerate() {
        assert_eq!(g.primary, i);
        assert_eq!(g.members, [i]);
    }
    assert_eq!(groups[3].members, [4, 3]);
    let groups = mail_groups_build(&rows, false);
    assert_eq!(groups.len(), 5);
    for (i, g) in groups.iter().enumerate() {
        assert_eq!(g.primary, i);
        assert_eq!(g.members, [i]);
    }
    assert!(!groups[1].unread && !groups[1].starred);
    assert!(groups[2].unread && groups[2].starred);
    assert!(mail_groups_build(&[], true).is_empty());
}

#[test]
fn large_conversations() {
    let rows: Vec<MailMessage> = (0..16)
        .map(|i| {
            let thread = format!("thread-{}", if i < 6 { 0 } else { i });
            row(7, "", Some(&thread), "", 0.0, true, false)
        })
        .collect();
    let groups = mail_groups_build(&rows, true);
    assert_eq!(groups.len(), 11);
    assert_eq!(groups[0].members.len(), 6);
    assert_eq!(groups[0].primary, 0);
    assert_eq!(groups[0].members[0], 5);
    assert_eq!(groups[0].members[5], 0);
    assert_eq!(groups[10].primary, 15);
    assert_eq!(groups[10].members[0], 15);
}

#[test]
fn notification_classification() {
    let mut m = MailMessage::default();
    assert!(!mail_message_is_notification(&m));
    // The C's NULL label entry cannot exist in a Vec<String>.
    for category in ["CATEGORY_PROMOTIONS", "CATEGORY_UPDATES", "CATEGORY_SOCIAL", "CATEGORY_FORUMS"] {
        m.labels = vec!["INBOX".into(), category.into()];
        assert!(mail_message_is_notification(&m), "{category}");
    }
    m.labels = vec!["INBOX".into(), "category_updates".into()];
    assert!(!mail_message_is_notification(&m));
    let senders = [
        "NoReply@example.com",
        "Sender <NO-REPLY@example.com>",
        "DONOTREPLY@example.com",
        "NOTIFICATIONS@example.com",
        "NOTIFY@example.com",
        "MAILER-DAEMON@example.com",
    ];
    for sender in senders {
        m.sender = sender.into();
        assert!(mail_message_is_notification(&m), "{sender}");
    }
    m.sender = "Person <person@example.com>".into();
    assert!(!mail_message_is_notification(&m));
    m.sender = String::new();
    assert!(!mail_message_is_notification(&m));
}
