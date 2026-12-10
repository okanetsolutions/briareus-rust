//! The SSH servers page: the global list, sidebar access, and resource monitoring.
//! The suite's cases on the list and its sessions run against `project::ssh` in ssh_tests.rs.

use crate::app;
use crate::canvas::Canvas;
use crate::doc::{Doc, Paint};
use crate::screens::projects::ACT_SSH;
use crate::screens::projects::{sidebar_footer_paint, sidebar_top};
use crate::screens::ssh_servers::{SSH_ACTION, TIMER_RESOURCES};
use crate::screens::{self, HeaderInfo, ScreenKind};
use crate::sidebar_footer_controls::FooterRects;
use crate::store::with_store;
use crate::testing::{self, ScreenFixture};
use briareus_core::api::TransportResponse;
use briareus_core::models::Route;
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Gdi::{CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC, ReleaseDC, SelectObject};
use windows::Win32::UI::WindowsAndMessaging::{FindWindowExW, SW_SHOWNA, ShowWindow};
use windows::core::w;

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

const NEW_ROWS: &str = r#"{"servers":[{"id":2,"repo":"o/two","label":"New"}]}"#;

/// C `global_list_without_search`.
#[test]
fn ssh_global_page_refreshes_and_resets_without_a_search_control() {
    let mut f = ScreenFixture::new(routes());
    f.state().read_response = Some(NEW_ROWS.to_string());
    let s = crate::screens::ssh_servers::new();
    let pane = f.mount(&s);
    pane.set_root(Some(s.clone()));
    f.pump(1);
    testing::draw(&s);
    let content = pane.content_rect();
    s.with(|s, cx| s.place(cx, &content, 0));
    // SAFETY: a plain query of the pane's children.
    let edit = unsafe { FindWindowExW(Some(pane.hwnd()), None, w!("EDIT"), None) }.unwrap_or_default();
    assert!(edit.is_invalid());
    s.with(|s, cx| s.refresh(cx));
    f.pump(1);
    assert_eq!(f.reads(), 2);
    with_store(|st| st.device.id = "replacement".into());
    testing::draw(&s);
    f.pump(1);
    pane.set_root(None);
}

/// Paints the sidebar's foot into a memory bitmap and says where its parts went.
fn footer_rects(bounds: &RECT) -> FooterRects {
    let mut out = FooterRects::default();
    // SAFETY: a memory DC and bitmap made, used and released here.
    unsafe {
        let screen = GetDC(None);
        let dc = CreateCompatibleDC(Some(screen));
        let bitmap = CreateCompatibleBitmap(screen, bounds.right, bounds.bottom);
        let old = SelectObject(dc, bitmap.into());
        if let Some(mut cv) = Canvas::begin_dc(dc, bounds) {
            sidebar_footer_paint(&mut cv, bounds, &mut out, false);
            cv.end_dc();
        }
        SelectObject(dc, old);
        let _ = DeleteObject(bitmap.into());
        let _ = DeleteDC(dc);
        ReleaseDC(None, screen);
    }
    out
}

/// C `navigation_gated`: the strip has no SSH item of its own; the foot's ⌨ sits left of ⎋ and ⚙ for an Admin token
/// and goes for a read token unless it can list the monitoring summaries.
#[test]
fn ssh_global_navigation_uses_admin_capability_gating() {
    let mut f = ScreenFixture::new(routes());
    // Mounting readies the theme the strip and the foot measure with.
    f.mount(&crate::screens::placeholder_screen_new());
    let mut doc = Doc::new();
    doc.begin(400);
    sidebar_top(&mut doc, Some("ssh-servers"));
    doc.end();
    assert!(doc.items.iter().all(|i| i.action != ACT_SSH));
    let bounds = RECT { left: 0, top: 0, right: 268, bottom: 80 };
    let footer = footer_rects(&bounds);
    assert!(footer.ssh_rc.right > footer.ssh_rc.left);
    assert!(footer.ssh_rc.right < footer.signout_rc.left);
    assert!(footer.signout_rc.right < footer.settings_rc.left);
    with_store(|st| st.device.permission = "read".into());
    let mut doc = Doc::new();
    doc.begin(400);
    sidebar_top(&mut doc, None);
    doc.end();
    assert!(testing::find(&doc, "\u{276F} SSH servers").is_none());
    let footer = footer_rects(&bounds);
    assert!(footer.ssh_rc.right <= footer.ssh_rc.left);
    with_store(|st| st.routes.push(monitoring_route("/ssh/servers")));
    let footer = footer_rects(&bounds);
    assert!(footer.ssh_rc.right > footer.ssh_rc.left);
}

fn monitoring_route(path: &str) -> Route {
    Route { method: "GET".into(), path: path.into(), access: "read".into() }
}

const SUMMARY: &str = r#"{"servers":[{"id":1729000000001,"repo":"o/r","label":"Monitored host",
    "enabled":true,"monitoringEnabled":true,"stale":false,"latest":{"at":1729000020000,"error":null,
    "metrics":{"cpu":{"usagePercent":27,"loadAverage":[1.25,0.8,0.5]},"memory":{"usedPercent":63},
    "disks":[{"mount":"/data","usedPercent":82}]}}}],"intervalSeconds":60,"retentionHours":24}"#;

#[test]
fn ssh_monitoring_read_token_sees_values_and_the_reported_sample_freshness() {
    let mut f = ScreenFixture::new(vec![monitoring_route("/ssh/servers")]);
    f.set_permission("read");
    let s = screens::ssh_servers::new();
    f.mount(&s);
    for stale in [false, true] {
        f.state().read_response = Some(if stale { SUMMARY.replace("\"stale\":false", "\"stale\":true") } else { SUMMARY.into() });
        if stale {
            s.with(|s, cx| s.timer(cx, TIMER_RESOURCES));
        } else {
            s.with(|s, cx| s.visible(cx, true));
        }
        f.pump(1);
        let doc = testing::draw(&s);
        assert_eq!(doc.items[testing::find(&doc, "Monitored host").unwrap()].action, 0);
        for value in ["27%", "63%", "1.25", "82%", "/data"] {
            assert!(doc.items.iter().any(|i| i.text.as_deref().is_some_and(|text| text.contains(value))), "{value}");
        }
        for (prefix, expected) in [("Stale", stale), ("Fresh", !stale)] {
            assert_eq!(doc.items.iter().any(|i| i.text.as_deref().is_some_and(|text| text.starts_with(prefix))), expected);
        }
        assert!(testing::find(&doc, "24-hour history").is_none());
    }
    assert_eq!(f.reads(), 2);
    s.destroy();
}

#[test]
fn ssh_monitor_readings_join_the_terminal_rows_by_server_id() {
    let mut catalog = routes();
    catalog.push(monitoring_route("/ssh/servers"));
    let mut f = ScreenFixture::new(catalog);
    f.wrap_transport(|_, req| {
        let answer = if req.url.ends_with("/settings/ssh/servers") {
            r#"{"servers":[{"id":1,"label":"Other host"},{"id":1729000000001,"label":"Terminal host","host":"ssh.example"}]}"#
        } else {
            SUMMARY
        };
        Ok(TransportResponse { status: 200, content_type: Some("application/json".into()), retry_after: None, body: answer.as_bytes().to_vec() })
    });
    let s = screens::ssh_servers::new();
    f.mount(&s);
    s.with(|s, cx| s.visible(cx, true));
    f.pump(2);
    let doc = testing::draw(&s);
    let host = testing::find(&doc, "Terminal host").unwrap();
    assert_eq!(doc.items[host].action, SSH_ACTION);
    let sample = doc.items.iter().position(|i| i.text.as_deref().is_some_and(|t| t.contains("27%"))).unwrap();
    assert!(sample > host);
    assert!(testing::find(&doc, "Monitored host").is_none());
    s.destroy();
}

#[test]
fn ssh_monitoring_history_opens_the_selected_host_and_draws_its_resource_charts() {
    let f = ScreenFixture::new(vec![monitoring_route("/ssh/servers"), monitoring_route("/ssh/servers/{id}/resources")]);
    f.set_permission("read");
    let requests = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let captured = requests.clone();
    f.wrap_transport(move |_, req| {
        let mut requests = captured.lock().unwrap();
        let first = requests.is_empty();
        requests.push((req.method.to_string(), req.url.to_string(), req.body.is_empty()));
        let answer = if req.url.ends_with("/ssh/servers") {
            if first {
                SUMMARY.to_string()
            } else {
                SUMMARY.replacen(r#""servers":["#, r#""servers":[{"id":7,"repo":"o/r","label":"New host","latest":null,"stale":true},"#, 1)
            }
        } else {
            r#"{"serverId":1729000000001,"from":1728913920000,"to":1729000320000,"intervalSeconds":60,"retentionHours":24,
                "samples":[
                    {"at":1729000020000,"metrics":{"cpu":{"usagePercent":11,"loadAverage":[0.5]},"memory":{"usedPercent":47},"disks":[{"mount":"/data","usedPercent":72}]},"error":null},
                    {"at":1729000080000,"metrics":{"cpu":{"usagePercent":27,"loadAverage":[1.25]},"memory":{"usedPercent":63},"disks":[{"mount":"/data","usedPercent":82}]},"error":null}
                ]}"#.to_string()
        };
        Ok(TransportResponse { status: 200, content_type: Some("application/json".into()), retry_after: None, body: answer.into_bytes() })
    });
    crate::theme::theme_init();
    let hwnd = app::open_test_window(1200, 900);
    // SAFETY: our test window, on the test desktop.
    unsafe { let _ = ShowWindow(hwnd, SW_SHOWNA); }
    let s = screens::ssh_servers::new();
    app::show_detail(s.clone());
    f.pump(1);
    let doc = testing::draw(&s);
    let history_button = &doc.items[testing::find(&doc, "24-hour history").unwrap()];
    // A new server arrived after layout, before the click reached the screen.
    s.with(|s, cx| s.refresh(cx));
    f.pump(1);
    testing::action(&s, history_button.action, history_button.arg);
    f.pump(1);
    let history = app::detail_pane().unwrap().top().unwrap();
    let doc = testing::draw(&history);
    app::close_test_window();
    assert_eq!(*requests.lock().unwrap(), [
        ("GET".into(), "https://example.com/api/v1/ssh/servers".into(), true),
        ("GET".into(), "https://example.com/api/v1/ssh/servers".into(), true),
        ("GET".into(), "https://example.com/api/v1/ssh/servers/1729000000001/resources".into(), true),
    ]);
    for (label, last) in [("CPU", "27%"), ("Memory", "63%"), ("Load", "1.25"), ("Disk", "82%")] {
        assert!(doc.items.iter().any(|i| i.text.as_deref().is_some_and(|text| text.starts_with(label) && text.contains(last))));
    }
    assert_eq!(doc.items.iter().filter(|i| matches!(i.paint, Paint::Custom(_))).count(), 4);
}
