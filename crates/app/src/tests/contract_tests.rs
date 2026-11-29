//! Port of tests/app_contract_tests.c, with the briareus-contracts token checks the app relies on.
//!
//! Final-core gates automatically exercise the remaining inbox/SSE calls when their feature PRs land. An unregistered
//! client call stays unavailable even if the server already advertises it.

use crate::theme::{Palette, rgb_hex, set_theme, theme, theme_refresh};
use crate::tokens::*;
use briareus_core::api::api_route;
use briareus_core::json::Json;
use briareus_core::models::{Route, routes_allow, routes_parse};

const OCTOBER_CATALOG: &str = include_str!("../../../core/tests/fixtures/october-2026/catalog.json");

/// The incoming mail calls, as the C suite lists them.
const CALLS: [(&str, &str, &str); 2] =
    [("mail_messages", "GET", "mail/messages"), ("mail_message", "GET", "mail/accounts/{account}/messages/{id}")];

fn october_routes() -> Vec<Route> {
    let catalog = Json::parse_str(OCTOBER_CATALOG).expect("the fixture parses");
    routes_parse(&catalog).expect("the fixture lists routes")
}

/// The routes of the catalog without the ones that serve `call`.
fn without(routes: &[Route], method: &str, path: &str) -> Vec<Route> {
    routes.iter().filter(|r| r.method != method || !routes_allow(std::slice::from_ref(*r), method, path, Some("admin"))).cloned().collect()
}

#[test]
fn incoming_calls_match_the_final_catalog_when_registered() {
    let routes = october_routes();
    for (call, method, path) in CALLS {
        if let Some(operation) = api_route(call) {
            assert_eq!(operation.method, method, "{call}");
            assert_eq!(operation.path, path, "{call}");
        }
        // These assertions apply even before Windows registers the operation.
        assert!(routes_allow(&routes, method, path, Some("admin")), "{call}");
        assert!(!routes_allow(&routes, method, path, Some("manage")), "{call}");
        let rest = without(&routes, method, path);
        assert!(rest.len() < routes.len(), "{call}");
        assert!(!routes_allow(&rest, method, path, Some("admin")), "{call}");
    }
}

/// The store half of the C case: `store::supports` follows the catalog and the token. TODO(port): app::store, whose
/// `supports` is another worker's; run once it lands.
#[test]
#[ignore = "needs store::supports from the store port"]
fn incoming_calls_are_supported_only_for_admin_tokens_on_the_final_catalog() {
    let routes = october_routes();
    for (call, method, path) in CALLS {
        let registered = api_route(call).is_some();
        let rest = without(&routes, method, path);
        for (p, permission) in ["read", "manage", "admin"].into_iter().enumerate() {
            crate::store::with_store(|s| {
                s.has_device = true;
                s.device.permission = permission.into();
                s.routes = routes.clone();
            });
            assert_eq!(crate::store::supports(call), registered && p == 2, "{call} {permission}");
            crate::store::with_store(|s| s.routes = rest.clone());
            assert!(!crate::store::supports(call), "{call} {permission}");
            crate::store::with_store(|s| s.routes.clear());
            assert!(!crate::store::supports(call), "{call} {permission}");
        }
    }
    crate::store::with_store(|s| *s = crate::store::Store::default());
}

// MARK: - Tokens

#[test]
fn the_palette_is_the_tokens_in_colorref_order() {
    theme_refresh();
    let t = theme();
    let p = if t.dark { PALETTE_DARK } else { PALETTE_LIGHT };
    for (got, token) in [
        (t.canvas, p.canvas),
        (t.sidebar, p.sidebar),
        (t.raise, p.raise),
        (t.field, p.field),
        (t.sunken, p.sunken),
        (t.line, p.line),
        (t.line_strong, p.line_strong),
        (t.ink, p.ink),
        (t.muted, p.muted),
        (t.accent, p.accent),
        (t.accent_dim, p.accent_dim),
        (t.on_accent, p.on_accent),
        (t.ok, p.ok),
        (t.warn, p.warn),
        (t.danger, p.danger),
        (t.dot, p.dot),
        (t.thumb, p.thumb),
    ] {
        assert_eq!(got, rgb_hex(token));
    }
    // 0xRRGGBB becomes 0x00BBGGRR.
    assert_eq!(rgb_hex(0x123456), 0x563412);
    set_theme(Palette::default());
}

#[test]
fn status_roles_and_their_colours() {
    for s in ["running", "queued", "preparing", "starting"] {
        assert_eq!(status_role(Some(s)), StatusRole::Active);
    }
    assert_eq!(status_role(Some("idle")), StatusRole::Idle);
    for s in ["waiting", "interrupted", "cancelled"] {
        assert_eq!(status_role(Some(s)), StatusRole::Attention);
    }
    assert_eq!(status_role(Some("failed")), StatusRole::Failed);
    assert_eq!(status_role(Some("error")), StatusRole::Failed);
    assert_eq!(status_role(Some("Running")), StatusRole::Inactive);
    assert_eq!(status_role(Some("")), StatusRole::Inactive);
    assert_eq!(status_role(None), StatusRole::Inactive);
    for p in [PALETTE_DARK, PALETTE_LIGHT] {
        assert_eq!(status_color(&p, StatusRole::Active), p.accent);
        assert_eq!(status_color(&p, StatusRole::Idle), p.ok);
        assert_eq!(status_color(&p, StatusRole::Attention), p.warn);
        assert_eq!(status_color(&p, StatusRole::Failed), p.danger);
        assert_eq!(status_color(&p, StatusRole::Inactive), p.dot);
    }
}

#[test]
fn chart_series_take_their_slot_then_the_tail_grey() {
    for (slot, color) in CHART_SERIES.iter().enumerate() {
        assert_eq!(chart_series_color(slot as i32), *color);
    }
    assert_eq!(chart_series_color(CHART_SLOTS), CHART_OTHER);
    assert_eq!(chart_series_color(-1), CHART_OTHER);
}

#[test]
fn context_categories_match_without_regard_to_case() {
    let p = &CONTEXT_DARK;
    assert_eq!(context_color(p, Some("Messages")), p.messages);
    assert_eq!(context_color(p, Some("context")), p.messages);
    assert_eq!(context_color(p, Some("System prompt")), p.system_prompt);
    assert_eq!(context_color(p, Some("SYSTEM TOOLS")), p.system_tools);
    assert_eq!(context_color(p, Some("MCP tools")), p.mcp_tools);
    assert_eq!(context_color(p, Some("Skills")), p.skills);
    assert_eq!(context_color(p, Some("Memory files")), p.memory_files);
    assert_eq!(context_color(p, Some("Custom agents")), p.custom_agents);
    assert_eq!(context_color(p, Some("Free space")), p.free);
    assert_eq!(context_color(p, Some("Autocompact buffer")), p.deferred);
    assert_eq!(context_color(p, Some("MCP tools (deferred)")), p.deferred);
    assert_eq!(context_color(p, Some("something else")), p.unknown);
    assert_eq!(context_color(p, None), p.unknown);
    assert_eq!(context_color(&CONTEXT_LIGHT, Some("messages")), CONTEXT_LIGHT.messages);
    assert!(icontains("abc", ""));
    assert!(!icontains("", "a"));
}

#[test]
fn type_and_layout_tokens_are_the_contracts() {
    assert_eq!(TYPE_BODY, TextStyle { size: 15, weight: 400, italic: false, mono: false });
    assert_eq!(TYPE_MONO, TextStyle { size: 13, weight: 400, italic: false, mono: true });
    assert_eq!(TYPE_STAT.size, 22);
    assert_eq!(TYPE_TITLE.size, 23);
    assert_eq!(TYPE_BODY_ITALIC, TextStyle { size: 15, weight: 400, italic: true, mono: false });
    assert_eq!(FONT_SANS, ["Segoe UI"]);
    assert_eq!(FONT_MONO[0], "Cascadia Code");
    assert_eq!(RADIUS_BADGE, 5);
    assert_eq!(LAYOUT_SIDEBAR_WIDTH, 268);
    assert_eq!(LAYOUT_STATUS_DOT, 7);
    assert_eq!(WORKING_GLYPHS.len(), 10);
    assert_eq!(WORKING_VERBS.len(), 6);
    assert_eq!(WORKING_VERB_TICKS, 25);
}
