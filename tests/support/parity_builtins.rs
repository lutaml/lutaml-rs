//! Supplemental Ruby ↔ Rust cases for the builtin scalar codecs.
//!
//! The fixture is generated from the pinned Ruby baseline (`source_revision`
//! in the fixture) by declaring one LML model with every scalar builtin and
//! recording the Ruby model's JSON and XML round trips for each vector.
use super::*;

pub(super) fn packages(inventory: &Value) -> Vec<Package> {
    let fixture: Value =
        serde_json::from_str(include_str!("../fixtures/builtin_scalars_corpus.json")).unwrap();
    let cases = fixture["cases"].as_array().unwrap().clone();
    for case in &cases {
        for id in case["feature_ids"].as_array().unwrap() {
            assert!(
                inventory["features"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|row| row["id"] == *id),
                "unknown supplemental feature ID {id}"
            );
        }
    }
    vec![Package {
        name: "builtin-scalars".into(),
        schema: fixture["bundle"].clone(),
        index: json!({
            "source_revision": fixture["source_revision"],
            "cases": cases,
        }),
    }]
}
