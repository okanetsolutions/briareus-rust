//! Port of core/provider_settings.c: the provider binaries the server supports.

use crate::json::Json;

/// The supported binary ids from OpenAPI's `Provider.binary` enum, or `None` when absent or malformed (empty, over
/// 128, a non-string or empty id, or a duplicate). This lists supported binaries independently of configured rows.
pub fn provider_settings_binary_ids(openapi: &Json) -> Option<Json> {
    let ids = &openapi["components"]["schemas"]["Provider"]["properties"]["binary"]["enum"];
    if !ids.is_array() || ids.count() == 0 || ids.count() > 128 {
        return None;
    }
    let items = ids.items();
    for (i, v) in items.iter().enumerate() {
        let id = v.str_nonempty()?;
        if items[..i].iter().any(|k| k.str() == Some(id)) {
            return None;
        }
    }
    Some(ids.clone())
}
