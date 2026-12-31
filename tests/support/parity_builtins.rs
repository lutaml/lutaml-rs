//! Supplemental Ruby ↔ Rust conformance cases for the builtin scalar codecs
//! and restriction-facet issues (#113–#129).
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
    let scalar_package = Package {
        name: "builtin-scalars".into(),
        schema: fixture["bundle"].clone(),
        index: json!({
            "source_revision": fixture["source_revision"],
            "cases": cases,
        }),
    };
    let schema: Value =
        serde_json::from_str(include_str!("../fixtures/builtin_parity_bundle.json")).unwrap();
    let corpus: Value =
        serde_json::from_str(include_str!("../fixtures/builtin_parity_corpus.json")).unwrap();
    let known: std::collections::BTreeSet<&str> = inventory["features"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|row| row["id"].as_str())
        .collect();
    let parity_cases = corpus["cases"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| {
            for id in row["feature_ids"].as_array().unwrap() {
                assert!(
                    known.contains(id.as_str().unwrap()),
                    "unknown builtin parity feature ID {id}"
                );
            }
            row.clone()
        })
        .collect::<Vec<_>>();
    let parity_package = Package {
        name: "builtin-parity".into(),
        schema,
        index: json!({
            "source_revision": corpus["source_revision"],
            "cases": parity_cases
        }),
    };
    vec![scalar_package, parity_package]
}
