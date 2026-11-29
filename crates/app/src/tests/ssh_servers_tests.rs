//! The SSH servers page (screens/ssh_servers.rs, C screen_ssh_servers.c). The cases of tests/app_ssh_servers_tests.c
//! on the global list and its sessions run against `project::ssh` in ssh_tests.rs; this covers the page around it:
//! its id, title, loading subtitle and the read it makes when shown.

use crate::screens::{self, HeaderInfo, ScreenKind};
use crate::testing::{self, ScreenFixture};
use briareus_core::models::Route;

fn routes() -> Vec<Route> {
    vec![Route { method: "GET".into(), path: "/settings/ssh/servers".into(), access: "admin".into() }]
}

#[test]
fn ssh_servers_page_reads_the_servers_when_shown() {
    let mut f = ScreenFixture::new(routes());
    f.state().read_response = Some(r#"{"servers":[{"id":1,"repo":"","label":"Web","host":"fake.example"}]}"#.to_string());
    let s = screens::open(ScreenKind::SshServers);
    assert!(s.has_id("ssh-servers"));
    f.mount(&s);
    s.with(|s, cx| s.visible(cx, true));
    let mut info = HeaderInfo::default();
    s.with(|s, cx| s.header(cx, &mut info));
    assert_eq!(info.title, "SSH servers");
    assert_eq!(info.subtitle, "Loading servers\u{2026}");
    f.pump(1);
    assert_eq!(f.reads(), 1);
    let mut info = HeaderInfo::default();
    s.with(|s, cx| s.header(cx, &mut info));
    assert_eq!(info.title, "SSH servers");
    assert_ne!(info.subtitle, "Loading servers\u{2026}");
    let doc = testing::draw(&s);
    assert!(doc.items.iter().any(|i| i.text.as_deref().is_some_and(|t| t.contains("Web"))));
    s.with(|s, cx| s.visible(cx, false));
    s.destroy();
}
