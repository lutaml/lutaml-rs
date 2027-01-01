//! Supplemental Ruby ↔ Rust conformance cases for validation and
//! restriction facets (#221).
use super::*;

pub(super) fn packages(inventory: &Value) -> Vec<Package> {
    let fixture: Value =
        serde_json::from_str(include_str!("../fixtures/validation_parity/cases.json")).unwrap();
    let known: std::collections::BTreeSet<&str> = inventory["features"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|row| row["id"].as_str())
        .collect();
    let cases = fixture["cases"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| {
            for id in row["feature_ids"].as_array().unwrap() {
                assert!(
                    known.contains(id.as_str().unwrap()),
                    "unknown validation parity feature ID {id}"
                );
            }
            row.clone()
        })
        .collect::<Vec<_>>();
    vec![Package {
        name: "validation-parity".into(),
        schema: fixture["bundle"].clone(),
        index: json!({
            "source_revision": fixture["source_revision"],
            "cases": cases,
        }),
    }]
}
