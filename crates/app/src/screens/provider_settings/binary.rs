//! Port of app/provider_settings_binary.c: the binaries the form knows, how each authenticates, and the server's
//! catalog of supported ids.

use super::internal::*;
use crate::screens::Cx;
use crate::store::{self, Request};
use briareus_core::json::Json;
use briareus_core::provider_settings::provider_settings_binary_ids;

// Fallback IDs and known auth behavior, verified against nadinyamaui/briareus main:
// https://github.com/nadinyamaui/briareus/blob/70e3d0c0793fa0f7eec21c8cc194ace0d3150920/lib/providers.js
// BINARIES, probeProviderAuth, testProviderEndpoint; providerstore.js PROVIDER_DEFAULTS.
// Prefer OpenAPI components.schemas.Provider.properties.binary.enum for supported IDs.
// Empty model/effort fields defer to the backend's current defaults.
pub(crate) const BINARIES: [BinaryInfo; BINARY_COUNT] = [
    BinaryInfo { id: "claude", title: "claude (Claude Code)", auth: BinaryAuth::Choice, note: None },
    BinaryInfo { id: "codex", title: "codex (Codex)", auth: BinaryAuth::Choice, note: None },
    BinaryInfo {
        id: "grok",
        title: "grok (Grok)",
        auth: BinaryAuth::Login,
        note: Some("grok signs in with its own login; it takes no API token."),
    },
    BinaryInfo {
        id: "opencode",
        title: "opencode",
        auth: BinaryAuth::Key,
        note: Some("opencode authenticates with an API key per service and has no login of its own."),
    },
    BinaryInfo {
        id: "dsh",
        title: "dsh (DeepSeek Harness)",
        auth: BinaryAuth::Key,
        note: Some("DeepSeek Harness uses an API key and has no provider login."),
    },
    BinaryInfo {
        id: "qwen",
        title: "qwen (Qwen Code)",
        auth: BinaryAuth::Key,
        note: Some("Qwen Code uses an OpenAI-compatible endpoint: Model Studio needs a key; a custom endpoint may need none."),
    },
];

fn binary_info(binary: &str) -> Option<&'static BinaryInfo> {
    BINARIES.iter().find(|b| b.id == binary)
}

/// Whether the binary offers a choice between its login and an API token.
pub(crate) fn mode_offered(binary: &str) -> bool {
    binary_info(binary).is_some_and(|i| i.auth == BinaryAuth::Choice)
}

/// The note shown where a binary offers no Mode.
pub(crate) fn connection_note(binary: &str) -> &'static str {
    match binary_info(binary) {
        Some(info) => info.note.unwrap_or(""),
        None => "Unrecognized binary: existing settings are preserved. This client has no login contract for it.",
    }
}

pub(crate) fn binary_title(binary: Option<&str>) -> String {
    match binary {
        Some(b) => match binary_info(b) {
            Some(info) => info.title.to_string(),
            None if !b.is_empty() => b.to_string(),
            None => "Pick a binary".to_string(),
        },
        None => "Pick a binary".to_string(),
    }
}

pub(crate) fn base_url_hint(binary: &str) -> &'static str {
    match binary {
        "claude" => "Passed to the claude CLI as `ANTHROPIC_BASE_URL`, for a proxy or an Anthropic-compatible endpoint. Leave empty for the Anthropic API.",
        "opencode" => "The base URL of the service this entry's models name (`anthropic` for `anthropic/claude-sonnet-4-5`), for a proxy or a compatible gateway; include the `/v1` when the service's own URL carries one. Handed to the CLI as an inline config (`OPENCODE_CONFIG_CONTENT`) alongside the key, so the machine's own opencode config is never touched. Leave empty for the service's own endpoint.",
        "dsh" => "Anthropic-compatible Messages root, normally `https://api.deepseek.com/anthropic`. Leave empty for DeepSeek. Custom endpoints are probed with the same x-api-key authentication as the harness.",
        "qwen" => "OpenAI-compatible endpoint including its version path. Leave empty for Model Studio (`https://dashscope-intl.aliyuncs.com/compatible-mode/v1`).",
        "codex" => "A custom API endpoint driven through the codex CLI (Responses wire format). Sessions run with a server-written `CODEX_HOME` pointing codex at it, so the machine's own `~/.codex` login is never touched. Leave empty for the binary's own service.",
        _ => "The endpoint stored for this binary; consult its server configuration for the expected protocol.",
    }
}

pub(crate) fn api_key_hint(binary: &str) -> &'static str {
    match binary {
        "claude" => "Passed as `ANTHROPIC_API_KEY`, used instead of a login. With a base URL it also goes out as `ANTHROPIC_AUTH_TOKEN`, so gateways that read `Authorization` instead of `x-api-key` see it too.",
        "opencode" => "The key for the service this entry's models name: `anthropic` for `anthropic/claude-sonnet-4-5`. It is handed to the CLI as its whole credential store, so the machine's own opencode credentials stay untouched.",
        "dsh" => "DeepSeek API key, sent by the harness as x-api-key; the harness does not use an interactive login.",
        "qwen" => "Model Studio API key, or the custom endpoint's key. May be empty for a keyless custom endpoint; the server supplies the CLI's required placeholder.",
        _ => "Authenticates the base URL above.",
    }
}

impl FormScreen {
    /// Whether the form sends an endpoint and token rather than logging in.
    pub(crate) fn uses_token(&self) -> bool {
        // Unknown saved IDs retain their endpoint/key, without assuming a login protocol.
        match binary_info(&self.binary) {
            None => true,
            Some(info) => info.auth == BinaryAuth::Key || (info.auth == BinaryAuth::Choice && self.token),
        }
    }

    /// Whether Log in is offered: a saved provider whose binary logs in, unchanged since the save.
    pub(crate) fn can_log_in(&self) -> bool {
        match binary_info(&self.binary) {
            None => false,
            Some(info) if info.auth == BinaryAuth::Key => false,
            Some(_) if self.uses_token() => false,
            Some(_) => self.id != 0 && self.binary == super::fields::row_binary(&self.row),
        }
    }

    pub(crate) fn binary_count(&self) -> usize {
        match &self.binary_ids {
            Some(ids) => ids.count(),
            None => BINARY_COUNT,
        }
    }

    pub(crate) fn binary_id(&self, index: usize) -> Option<&str> {
        match &self.binary_ids {
            Some(ids) => ids.at(index).str(),
            None => BINARIES.get(index).map(|b| b.id),
        }
    }

    pub(crate) fn load_binaries(&mut self, cx: &Cx) {
        if self.binaries_loaded || !store::supports("provider_binary_catalog") {
            return;
        }
        self.binaries_loaded = true;
        self.req_binaries = Some(store::call(
            "provider_binary_catalog",
            Json::object(),
            0,
            cx.deliver(|s: &mut FormScreen, cx, req: Request| {
                s.req_binaries = None;
                s.binary_ids = if req.ok { req.result.as_ref().and_then(provider_settings_binary_ids) } else { None };
                // Catalog arrival never fills the form or replaces its current binary.
                cx.relayout();
            }),
        ));
    }
}
