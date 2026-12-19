//! Cross-runtime wire-protocol replay for the document registry.
//!
//! The same `tests/fixtures/registry/decisions.json` fixture is replayed by
//! the Rust, Python, Ruby, and WASM bindings.

use lutaml_rs::registry::wire::{detect_json, detect_request, WireQuery, WireRequest};
use lutaml_rs::registry::RegistryError;
use serde_json::Value;

const DECISIONS: &str = include_str!("fixtures/registry/decisions.json");

fn decisions() -> Value {
    serde_json::from_str(DECISIONS).expect("decisions fixture is valid JSON")
}

#[test]
fn decisions_fixture_replays_identically_through_detect_json() {
    let fixture = decisions();
    let cases = fixture["cases"].as_array().expect("cases array");
    assert!(!cases.is_empty());
    for case in cases {
        let name = case["name"].as_str().expect("case name");
        let request = serde_json::to_string(&case["request"]).expect("request serializes");
        let response = detect_json(&request);
        let actual: Value = serde_json::from_str(&response).expect("response is JSON");
        assert_eq!(actual, case["response"], "case {name}: {response}");
    }
}

#[test]
fn malformed_wire_requests_return_structured_errors() {
    let actual: Value = serde_json::from_str(&detect_json("{not json")).unwrap();
    assert_eq!(actual["ok"], Value::Bool(false));
    assert_eq!(
        actual["error"]["kind"],
        Value::String("invalid_request".into())
    );

    let request: WireRequest = serde_json::from_value(serde_json::json!({
        "base": "mystery",
        "query": {}
    }))
    .unwrap();
    assert!(matches!(
        detect_request(&request),
        Err(RegistryError::InvalidRequest { ref detail }) if detail.contains("base must be")
    ));

    let request: WireRequest = serde_json::from_value(serde_json::json!({
        "query": {"content": "abc", "content_bytes": [97, 98, 99]}
    }))
    .unwrap();
    assert!(matches!(
        detect_request(&request),
        Err(RegistryError::InvalidRequest { ref detail }) if detail.contains("either content")
    ));

    let request = WireRequest {
        base: None,
        declarations: Vec::new(),
        query: WireQuery {
            content_bytes: Some(b"{\"a\":1}".to_vec()),
            ..WireQuery::default()
        },
    };
    let detection = detect_request(&request).unwrap();
    assert_eq!(detection.declaration, "json");
    assert_eq!(detection.matched_by.as_str(), "content");
}

#[test]
fn custom_declaration_wire_replay_matches_expected_errors() {
    let fixture = decisions();
    let cases = fixture["cases"].as_array().unwrap();
    let ambiguous = cases
        .iter()
        .find(|case| case["name"] == "ambiguous_extension")
        .unwrap();
    let response: Value = serde_json::from_str(&detect_json(&cases_json(ambiguous))).unwrap();
    assert_eq!(response, ambiguous["response"]);
}

fn cases_json(case: &Value) -> String {
    serde_json::to_string(&case["request"]).unwrap()
}
