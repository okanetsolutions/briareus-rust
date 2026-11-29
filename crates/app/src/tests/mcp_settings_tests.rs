//! Port of tests/app_mcp_settings_tests.c: the MCP server form over the fixture transport, with its native Edits.
//!
//! As in the C suite, two cases mount the real Settings sidebar and count the reads `settings_mcp_changed` makes it
//! do. The C's `screen->id` after a reconciled create is the screen's `current_id`.

use crate::screens::mcp_settings::internal::{ACT_FOCUS, McpForm};
use crate::pane::Pane;
use crate::screens::mcp_settings;
use crate::screens::{Cx, HeaderButton, HeaderInfo, ScreenRef};
use crate::testing::{self, ScreenFixture, action, draw, find, modal_answer};
use briareus_core::json::Json;
use briareus_core::models::Route;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{
    EN_CHANGE, GetDlgCtrlID, GetWindowTextLengthW, GetWindowTextW, IDCANCEL, IDOK, SetWindowTextW,
};
use windows::core::PCWSTR;

fn routes() -> Vec<Route> {
    let r = |method: &str, path: &str| Route { method: method.into(), path: path.into(), access: "admin".into() };
    vec![
        r("GET", "/settings/mcp/servers"),
        r("POST", "/settings/mcp/servers"),
        r("PUT", "/settings/mcp/servers/{id}"),
        r("DELETE", "/settings/mcp/servers/{id}"),
        r("POST", "/settings/mcp/servers/{id}/connect"),
        r("POST", "/settings/mcp/servers/{id}/finish-sign-in"),
    ]
}

struct Form {
    f: ScreenFixture,
    s: ScreenRef,
    row: Json,
}

impl Form {
    /// C `setup`.
    fn new(existing: bool) -> Form {
        let f = ScreenFixture::new(routes());
        let mut row = Json::parse_str(
            "{\"name\":\"tools\",\"label\":\"Original\",\"transport\":\"http\",\"url\":\"https://old.example\",\"command\":\"\",\"args\":[],\"repos\":[\"owner/deleted\"],\"enabled\":true,\"oauthClientId\":\"client\",\"oauthScope\":\"tools\",\"oauthClientName\":\"Briareus\",\"oauthRedirect\":\"callback\"}",
        )
        .unwrap();
        if existing {
            row.set_num("id", 123.0);
        }
        f.state().write_status = 429;
        let s = mcp_settings::new(existing.then_some(&row), Some(&row));
        let mut form = Form { f, s, row };
        form.registry(existing);
        form.f.mount(&form.s);
        form.s.with(|s, cx| s.visible(cx, true)).unwrap();
        if existing {
            form.f.pump(1);
        }
        form
    }
    /// C `settings_sidebar`: the real Settings screen on a sidebar pane of its own, never shown, which the form tells
    /// when its list changed.
    fn settings_sidebar(&self) -> (ScreenRef, Pane) {
        let sidebar = Pane::create(self.f.parent.expect("the form is mounted"), true);
        let settings = crate::screens::settings::new();
        settings.set_pane(Some(&sidebar));
        (settings, sidebar)
    }
    fn registry(&self, listed: bool) {
        let mut reply = Json::object();
        let mut rows = Json::array();
        if listed {
            rows.push(self.row.clone());
        }
        reply.set("servers", rows);
        self.f.state().read_response = Some(reply.serialize(false));
    }
    fn form<R>(&self, f: impl FnOnce(&mut McpForm, &Cx) -> R) -> R {
        self.s.with_as::<McpForm, _>(f).expect("the form is not busy")
    }
    fn click(&self, text: &str) {
        testing::click(&self.s, text);
    }
    #[track_caller]
    fn click_prefix(&self, prefix: &str) {
        let doc = draw(&self.s);
        let item = doc
            .items
            .iter()
            .find(|i| i.action != 0 && i.text.as_deref().is_some_and(|t| t.starts_with(prefix)))
            .unwrap_or_else(|| panic!("no item starting {prefix:?}"));
        action(&self.s, item.action, item.arg);
    }
    /// The Edit over the box laid out after `label` (C `field`, which focused it and asked for the focus).
    #[track_caller]
    fn field(&self, label: &str) -> HWND {
        let doc = draw(&self.s);
        let index = find(&doc, label).unwrap_or_else(|| panic!("no field {label:?}"));
        let item = doc.items[index + 1..].iter().find(|i| i.action != 0).expect("the field's box");
        assert_eq!(item.action, ACT_FOCUS);
        action(&self.s, item.action, item.arg);
        self.form(|s, _| s.edits[item.arg as usize]).expect("the field's Edit")
    }
    #[track_caller]
    fn edit(&self, label: &str, text: &str) {
        let control = self.field(label);
        let w = briareus_core::strutil::utf8_to_wide(text);
        // SAFETY: `w` is NUL-terminated and lives for the call.
        unsafe {
            let _ = SetWindowTextW(control, PCWSTR(w.as_ptr()));
        }
        // SAFETY: a plain query.
        let id = unsafe { GetDlgCtrlID(control) };
        self.s.with(|s, cx| s.command(cx, id, EN_CHANGE as i32, control)).unwrap();
    }
    #[track_caller]
    fn text(&self, label: &str) -> String {
        window_text(self.field(label))
    }
    fn header(&self) -> HeaderInfo {
        let mut info = HeaderInfo::default();
        self.s.with(|s, cx| s.header(cx, &mut info)).unwrap();
        info
    }
    #[track_caller]
    fn save_button(&self) -> HeaderButton {
        let info = self.header();
        assert!(!info.buttons.is_empty());
        info.buttons[0].clone()
    }
    fn save(&self) {
        action(&self.s, self.save_button().action, 0);
    }
    fn refresh(&self) {
        self.registry(true);
        self.s.with(|s, cx| s.refresh(cx)).unwrap();
        self.f.pump(1);
    }
    fn save_failure(&self) {
        self.save();
        self.f.pump(1);
    }
    fn body(&self) -> Json {
        self.f.state().body.clone().unwrap_or_default()
    }
    fn has_text(&self, fragment: &str) -> bool {
        draw(&self.s).items.iter().any(|i| i.text.as_deref().is_some_and(|t| t.contains(fragment)))
    }
}

impl Drop for Form {
    fn drop(&mut self) {
        self.s.destroy();
    }
}

fn window_text(control: HWND) -> String {
    // SAFETY: the buffer is as long as the text plus its terminator.
    unsafe {
        let n = GetWindowTextLengthW(control).max(0) as usize;
        let mut buf = vec![0u16; n + 1];
        let got = GetWindowTextW(control, &mut buf).max(0) as usize;
        String::from_utf16_lossy(&buf[..got.min(n)])
    }
}

const CALLBACK: &str = "Complete callback URL from the browser";

#[test]
fn mcp_linked_form_retains_assignments_and_validates_disabled_empty_selections() {
    let f = Form::new(true);
    f.edit("Label", "Renamed");
    f.save_failure();
    assert_eq!(f.f.writes(), 1);
    assert!(f.body().get("repos").is_null());
    f.click("Repositories");
    f.click_prefix("Enabled:");
    f.save_failure();
    assert!(f.body().get("repos").is_null());
    f.click_prefix("[x] owner/deleted");
    f.click_prefix("Disabled:");
    f.save();
    assert_eq!(f.f.writes(), 2);
    f.click_prefix("Enabled:");
    f.save_failure();
    assert_eq!(f.f.writes(), 3);
    assert!(f.body().get("repos").is_array());
    assert_eq!(f.body().get("repos").count(), 0);
}

#[test]
fn mcp_refresh_preserves_drafts_until_actual_conflict_confirmation_or_reload() {
    let mut f = Form::new(true);
    f.row.set("url", "https://remote.example");
    f.refresh();
    assert_eq!(f.text("HTTP endpoint"), "https://remote.example");
    f.edit("Label", "Local label");
    f.row.set("label", "Remote label");
    f.refresh();
    assert_eq!(f.text("Label"), "Local label");
    let button = f.save_button();
    modal_answer(&f.s, button.action, 0, IDCANCEL.0, None);
    assert_eq!(f.f.writes(), 0);
    modal_answer(&f.s, button.action, 0, IDOK.0, None);
    f.f.pump(1);
    assert_eq!(f.body().get("label").str(), Some("Local label"));
    let doc = draw(&f.s);
    let i = find(&doc, "Reload current server fields").expect("the reload button");
    modal_answer(&f.s, doc.items[i].action, doc.items[i].arg, IDOK.0, None);
    assert_eq!(f.text("Label"), "Remote label");
    assert!(!f.save_button().enabled);
}

#[test]
fn mcp_clean_saves_and_status_polls_preserve_pending_oauth_callbacks() {
    {
        let mut f = Form::new(true);
        f.row.set("signInUrl", "https://auth.example/?state=pending");
        f.row.set_bool("signInNeedsPaste", true);
        f.refresh();
        f.edit(CALLBACK, "http://localhost/?state=pending&code=approved");
        assert!(!f.save_button().enabled);
        f.save();
        assert_eq!(f.f.writes(), 0);
        assert_eq!(f.text(CALLBACK), "http://localhost/?state=pending&code=approved");
        f.row.set("status", "needs-sign-in");
        f.refresh();
        assert_eq!(f.text(CALLBACK), "http://localhost/?state=pending&code=approved");
        f.edit("Label", "Renamed");
        f.save_failure();
        assert_eq!(f.f.writes(), 1);
        assert_eq!(f.text(CALLBACK), "http://localhost/?state=pending&code=approved");
    }
    let f = Form::new(false);
    assert!(f.save_button().enabled);
    f.save_failure();
    assert_eq!(f.f.writes(), 1);
}

#[test]
fn mcp_sign_in_callbacks_send_the_deployed_contract_once_and_erase_private_input_on_failure() {
    let mut f = Form::new(true);
    f.row.set("signInUrl", "https://auth.example/?state=pending");
    f.row.set_bool("signInNeedsPaste", true);
    f.refresh();
    let callback = "http://localhost/?state=pending&code=private-code";
    f.edit(CALLBACK, callback);
    let control = f.field(CALLBACK);
    let doc = draw(&f.s);
    let i = find(&doc, "Finish sign-in").expect("the finish button");
    let (act, arg) = (doc.items[i].action, doc.items[i].arg);
    assert_ne!(act, 0);
    action(&f.s, act, arg);
    f.f.pump(1);
    assert_eq!(f.f.writes(), 1);
    assert_eq!(f.f.state().method.as_deref(), Some("POST"));
    assert_eq!(f.f.state().url.as_deref(), Some("https://example.com/api/v1/settings/mcp/servers/123/finish-sign-in"));
    assert_eq!(f.body().get("url").str(), Some(callback));
    assert_eq!(window_text(control), "");
    action(&f.s, act, arg);
    assert_eq!(f.f.writes(), 1);
    assert!(!f.has_text("private-code"));
}

#[test]
fn mcp_partial_updates_omit_stored_normalized_endpoints_and_validate_replacements() {
    let endpoint = format!("https://mcp.example/{}", "%E4%B8%AD".repeat(300));
    {
        let mut f = Form::new(true);
        f.row.set("url", endpoint.as_str());
        f.refresh();
        f.edit("Label", "Renamed");
        f.save_failure();
        assert!(f.body().get("url").is_null());
        assert_eq!(f.body().get("label").str(), Some("Renamed"));
        f.edit("HTTP endpoint", &format!("{endpoint}/changed"));
        f.save();
        assert_eq!(f.f.writes(), 1);
        f.edit("HTTP endpoint", "https://new.example/mcp");
        f.save_failure();
        assert_eq!(f.body().get("url").str(), Some("https://new.example/mcp"));
    }
    let f = Form::new(false);
    f.edit("HTTP endpoint", &endpoint);
    f.save();
    assert_eq!(f.f.writes(), 0);
}

#[test]
fn mcp_metadata_updates_preserve_connections_and_send_explicit_secret_changes() {
    let f = Form::new(true);
    f.edit("Label", "Renamed");
    f.save_failure();
    for key in
        ["transport", "url", "command", "args", "headers", "env", "oauthClientId", "oauthClientSecret", "oauthScope", "oauthClientName", "oauthRedirect"]
    {
        assert!(f.body().get(key).is_null(), "{key}");
    }
    f.edit("HTTP endpoint", "https://new.example");
    f.click_prefix("Headers:");
    f.edit("Replacement headers (JSON object)", "{\"Authorization\":\"private replacement\"}");
    f.click("Advanced OAuth");
    f.click_prefix("Client secret:");
    f.click_prefix("Client secret:");
    f.edit("OAuth client ID (empty = register automatically)", "new-client");
    f.save_failure();
    let body = f.body();
    assert_eq!(body.get("url").str(), Some("https://new.example"));
    assert_eq!(body.get("headers").get("Authorization").str(), Some("private replacement"));
    assert_eq!(body.get("oauthClientSecret").str(), Some(""));
    assert_eq!(body.get("oauthClientId").str(), Some("new-client"));
    assert!(!f.has_text("private replacement"));
}

#[test]
fn mcp_uncertain_and_postcommit_failed_creates_reconcile_names_without_automatic_retries() {
    for status in [400, 502] {
        for committed in [false, true] {
            let mut f = Form::new(false);
            f.click("Advanced OAuth");
            f.click_prefix("Client secret:");
            f.edit("Replacement OAuth client secret", "private draft");
            f.click("Connection");
            f.f.state().write_status = status;
            f.f.state().block_write = true;
            f.save();
            assert!(f.f.entered().wait(10000));
            assert_eq!(f.f.writes(), 1);
            assert_eq!(f.body().get("name").str(), Some("tools"));
            if committed {
                f.row.set_num("id", 456.0);
                f.row.set("url", "https://created.example");
            }
            f.registry(committed);
            f.f.resume().set();
            f.f.pump(2);
            let id = f.s.current_id().unwrap_or_default();
            assert_eq!(id, if committed { "settings-mcp:456" } else { "settings-mcp:new" });
            assert_eq!(f.f.writes(), 1);
            f.click("Advanced OAuth");
            assert_eq!(f.text("Replacement OAuth client secret"), "private draft");
            f.click("Connection");
            f.edit("Tool name", "edited-name");
            f.f.state().write_status = 429;
            f.f.state().block_write = false;
            if committed {
                let button = f.save_button();
                modal_answer(&f.s, button.action, 0, IDOK.0, None);
                f.f.pump(1);
                assert_eq!(f.f.state().method.as_deref(), Some("PUT"));
                assert_eq!(f.f.state().url.as_deref(), Some("https://example.com/api/v1/settings/mcp/servers/456"));
                assert_eq!(f.body().get("name").str(), Some("edited-name"));
            } else {
                f.save_failure();
                assert_eq!(f.f.state().method.as_deref(), Some("POST"));
                assert_eq!(f.body().get("name").str(), Some("tools"));
                assert_eq!(f.text("Tool name"), "edited-name");
            }
            assert_eq!(f.f.writes(), 2);
        }
    }
}

#[test]
fn mcp_authored_json_rejects_nul_and_preserves_literal_escapes_and_empty_arguments() {
    let f = Form::new(true);
    f.click_prefix("Transport:");
    f.edit("Command on the core machine", "mcp");
    let args = "Arguments (JSON array; spaces and empty strings are preserved)";
    f.edit(args, "[\"a\\u0000b\"]");
    f.save();
    assert_eq!(f.f.writes(), 0);
    f.edit(args, "[\"a\\\\u0000b\",\"\"]");
    f.save_failure();
    assert_eq!(f.body().get("args").at(0).str(), Some("a\\u0000b"));
    assert_eq!(f.body().get("args").at(1).str(), Some(""));
    f.click_prefix("Environment:");
    f.edit("Replacement environment (JSON object)", "{\"TO\\u0000KEN\":\"value\"}");
    f.save();
    assert_eq!(f.f.writes(), 1);
    f.edit("Replacement environment (JSON object)", "{\"TOKEN\":\"replacement\"}");
    f.save_failure();
    assert_eq!(f.body().get("env").get("TOKEN").str(), Some("replacement"));
}

#[test]
fn mcp_detached_writes_complete_safely_after_controls_and_their_form_are_destroyed() {
    for deleting in [false, true] {
        for allowed in [false, true] {
            let f = Form::new(true);
            let (settings, sidebar) = f.settings_sidebar();
            f.f.state().block_write = true;
            if deleting {
                let info = f.header();
                assert_eq!(info.buttons.len(), 2);
                modal_answer(&f.s, info.buttons[1].action, 0, IDOK.0, None);
            } else {
                f.edit("Label", "Departed draft");
                f.save();
            }
            assert!(f.f.entered().wait(10000));
            let edit = f.form(|s, _| s.edits[0]).unwrap();
            f.s.with(|s, cx| s.visible(cx, false)).unwrap();
            f.s.destroy();
            // SAFETY: a plain query.
            assert!(!unsafe { windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(edit)) }.as_bool());
            if !allowed {
                f.f.set_permission("read");
            }
            let reads = f.f.reads();
            f.f.resume().set();
            // The write, and Settings reading its MCP list again when the write may still be made.
            f.f.pump(if allowed { 2 } else { 1 });
            assert_eq!(f.f.writes(), 1);
            assert_eq!(f.f.reads(), reads + usize::from(allowed));
            settings.destroy();
            sidebar.destroy();
        }
    }
}

#[test]
fn mcp_polled_status_changes_and_authoritative_deletion_refresh_the_linked_settings_screen() {
    let mut f = Form::new(true);
    let (settings, sidebar) = f.settings_sidebar();
    f.row.set("status", "ready");
    f.row.set_bool("signedIn", true);
    f.registry(true);
    let reads = f.f.reads();
    // A changed status reads the form's server and makes Settings read its list again.
    f.s.with(|s, cx| s.refresh(cx)).unwrap();
    f.f.pump(2);
    assert_eq!(f.f.reads(), reads + 2);
    f.s.with(|s, cx| s.refresh(cx)).unwrap();
    f.f.pump(1);
    assert_eq!(f.f.reads(), reads + 3);
    f.edit("Label", "Unsaved draft");
    f.registry(false);
    f.s.with(|s, cx| s.refresh(cx)).unwrap();
    f.f.pump(2);
    assert_eq!(f.f.reads(), reads + 5);
    assert!(!f.save_button().enabled);
    f.save();
    assert_eq!(f.f.writes(), 0);
    settings.destroy();
    sidebar.destroy();
}

#[test]
fn mcp_healthy_reads_clear_read_notices_preserve_mutation_notices_and_reject_malformed_create_reconciliation() {
    {
        let f = Form::new(true);
        f.f.state().read_status = 502;
        f.s.with(|s, cx| s.refresh(cx)).unwrap();
        f.f.pump(1);
        assert!(f.has_text("HTTP 502"));
        f.f.state().read_status = 200;
        f.refresh();
        assert!(!f.has_text("HTTP 502"));
        f.edit("Label", "Renamed");
        f.f.state().write_status = 400;
        f.save();
        f.f.pump(2);
        assert!(f.has_text("HTTP 400"));
        f.refresh();
        assert!(f.has_text("HTTP 400"));
    }
    let f = Form::new(false);
    f.f.state().write_status = 502;
    f.f.state().read_response = Some("{}".into());
    f.save();
    f.f.pump(2);
    assert_eq!(f.f.writes(), 1);
    assert!(!f.save_button().enabled);
    f.save();
    assert_eq!(f.f.writes(), 1);
    f.registry(false);
    f.s.with(|s, cx| s.refresh(cx)).unwrap();
    f.f.pump(1);
    assert!(f.save_button().enabled);
    assert_eq!(f.f.writes(), 1);
}

#[test]
fn mcp_forms_enforce_live_capabilities_and_ignore_hidden_reads() {
    let mut f = Form::new(true);
    f.edit("Label", "Draft");
    let button = f.save_button();
    f.f.set_permission("read");
    action(&f.s, button.action, 0);
    assert_eq!(f.f.writes(), 0);
    f.f.set_permission("admin");
    crate::store::with_store(|s| s.routes.truncate(1));
    f.save();
    assert_eq!(f.f.writes(), 0);
    crate::store::with_store(|s| s.routes = routes());
    f.f.state().block_read = true;
    f.row.set("label", "Stale remote");
    f.registry(true);
    f.s.with(|s, cx| s.refresh(cx)).unwrap();
    assert!(f.f.entered().wait(10000));
    f.s.with(|s, cx| s.visible(cx, false)).unwrap();
    f.f.resume().set();
    f.f.pump(1);
    f.f.state().block_read = false;
    f.row.set("label", "Original");
    f.registry(true);
    f.s.with(|s, cx| s.visible(cx, true)).unwrap();
    f.f.pump(1);
    assert_eq!(f.text("Label"), "Draft");
}
