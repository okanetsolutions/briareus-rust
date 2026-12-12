use crate::app;
use crate::screens::projects::ACT_WHATSAPP;
use crate::testing::{ScreenFixture, action, draw};
use briareus_core::models::Route;

struct MainWindow;

impl Drop for MainWindow {
    fn drop(&mut self) {
        app::close_test_window();
    }
}

#[test]
fn sidebar_opens_whatsapp_web_even_when_the_server_links_phones() {
    let accounts = Route { method: "GET".into(), path: "/whatsapp/accounts".into(), access: "read".into() };
    for routes in [vec![accounts], vec![]] {
        let _f = ScreenFixture::new(routes);
        crate::theme::theme_init();
        app::open_test_window(1000, 800);
        let _window = MainWindow;
        let sidebar = app::sidebar_pane().unwrap().top().unwrap();
        let doc = draw(&sidebar);
        let entry = doc.items.iter().find(|item| item.action == ACT_WHATSAPP).expect("the WhatsApp sidebar entry");
        action(&sidebar, entry.action, entry.arg);
        let detail = app::detail_pane().unwrap().root().unwrap();
        assert!(detail.has_id("whatsapp"));
    }
}
