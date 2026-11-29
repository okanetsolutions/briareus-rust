//! The SSH servers page (screens/ssh_servers.rs, C screen_ssh_servers.c) and its two cases of
//! tests/app_ssh_servers_tests.c: the global page without a search control, and the sidebar's admin gating of it.
//! The suite's cases on the list and its sessions run against `project::ssh` in ssh_tests.rs.

use crate::canvas::Canvas;
use crate::doc::Doc;
use crate::screens::projects::ACT_SSH;
use crate::screens::projects::{sidebar_footer_paint, sidebar_top};
use crate::screens::{self, HeaderInfo, ScreenKind};
use crate::sidebar_footer_controls::FooterRects;
use crate::store::with_store;
use crate::testing::{self, ScreenFixture};
use briareus_core::models::Route;
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Gdi::{CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC, ReleaseDC, SelectObject};
use windows::Win32::UI::WindowsAndMessaging::FindWindowExW;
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

/// C `navigation_gated`: the strip has no SSH item of its own; the foot's ⌨ sits left of ⚙ and ⎋ for an Admin token
/// and goes for a read token.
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
    assert!(footer.ssh_rc.right < footer.settings_rc.left);
    assert!(footer.settings_rc.right < footer.signout_rc.left);
    with_store(|st| st.device.permission = "read".into());
    let mut doc = Doc::new();
    doc.begin(400);
    sidebar_top(&mut doc, None);
    doc.end();
    assert!(testing::find(&doc, "\u{276F} SSH servers").is_none());
    let footer = footer_rects(&bounds);
    assert!(footer.ssh_rc.right <= footer.ssh_rc.left);
}
