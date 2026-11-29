//! Port of tests/core_provider_settings_tests.c: supported binary ids from the OpenAPI enum.

use briareus_core::json::{Json, NULL};
use briareus_core::provider_settings::*;

fn catalog(ids: &str) -> Json {
    let mut doc = Json::parse_str("{\"components\":{\"schemas\":{\"Provider\":{\"properties\":{\"binary\":{}}}}}}").unwrap();
    let binary = doc
        .get_mut("components")
        .and_then(|j| j.get_mut("schemas"))
        .and_then(|j| j.get_mut("Provider"))
        .and_then(|j| j.get_mut("properties"))
        .and_then(|j| j.get_mut("binary"))
        .unwrap();
    binary.set("enum", Json::parse_str(ids).unwrap());
    doc
}

#[test]
fn binary_ids() {
    let ids = provider_settings_binary_ids(&catalog("[\"claude\",\"codex\",\"grok\",\"opencode\",\"dsh\",\"qwen\"]")).unwrap();
    assert_eq!(ids.count(), 6);
    assert_eq!(ids.at(0).str(), Some("claude"));
    assert_eq!(ids.at(4).str(), Some("dsh"));
    assert_eq!(ids.at(5).str(), Some("qwen"));
    let ids = provider_settings_binary_ids(&catalog("[\"future-cli\",\"qwen\"]")).unwrap();
    assert_eq!(ids.at(0).str(), Some("future-cli"));
    for bad in ["[]", "null", "{}", "[\"\"]", "[\"codex\",null]", "[\"codex\",4]", "[\"qwen\",\"qwen\"]"] {
        assert!(provider_settings_binary_ids(&catalog(bad)).is_none(), "{bad}");
    }
    let many: Vec<Json> = (0..129).map(Json::from).collect();
    let doc = catalog(&Json::from(many).serialize(false));
    assert!(provider_settings_binary_ids(&doc).is_none());
    assert!(provider_settings_binary_ids(&NULL).is_none());
    let doc = Json::parse_str("{\"providers\":[{\"binary\":\"claude\"}],\"defaults\":{\"binary\":\"claude\"}}").unwrap();
    assert!(provider_settings_binary_ids(&doc).is_none());
}
