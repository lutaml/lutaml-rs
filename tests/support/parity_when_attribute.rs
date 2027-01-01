//! Supplemental replay of the Ruby `when_attribute` differential fixture
//! (`tests/fixtures/when_attribute_parity/cases.json`) through the generated
//! codecs in `tests/parity.rs` `replay_corpus`.
use super::*;

pub(super) fn package(inventory: &Value) -> Package {
    let fixture: Value =
        serde_json::from_str(include_str!("../fixtures/when_attribute_parity/cases.json")).unwrap();
    assert!(
        inventory["features"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["id"] == "when-attribute"),
        "inventory lacks when-attribute"
    );
    let cases = fixture["cases"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|case| {
            !((case["format"] == "yaml" && !cfg!(feature = "yaml"))
                || (case["format"] == "toml" && !cfg!(feature = "toml")))
        })
        .map(|case| {
            let format = case["format"].as_str().unwrap();
            let input = if format == "hash" {
                serde_json::from_str::<Value>(case["input"].as_str().unwrap()).unwrap()
            } else {
                case["input"].clone()
            };
            let mut expected_error = case["expected_error"].clone();
            if format == "hash" {
                if let Some(error) = expected_error.as_object_mut() {
                    error.remove("format");
                }
            }
            json!({
                "id": case["id"],
                "model_id": case["model_id"],
                "feature_ids": ["when-attribute"],
                "format": case["format"],
                "comparison": case["comparison"],
                "wire_profile": "ruby-native-v1",
                "input": input,
                "expected_data": case["expected_data"],
                "expected_output": case["expected_output"],
                "expected_error": expected_error,
            })
        })
        .collect::<Vec<_>>();
    Package {
        name: "when-attribute".into(),
        schema: fixture["bundle"].clone(),
        index: json!({
            "source_revision": fixture["ruby_commit"],
            "cases": cases,
        }),
    }
}
