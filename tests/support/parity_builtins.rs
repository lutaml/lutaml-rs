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
    let temporal: Value =
        serde_json::from_str(include_str!("../fixtures/temporal_scalars_corpus.json")).unwrap();
    let temporal_cases = temporal["cases"].as_array().unwrap().clone();
    for case in &temporal_cases {
        for id in case["feature_ids"].as_array().unwrap() {
            assert!(
                known.contains(id.as_str().unwrap()),
                "unknown temporal parity feature ID {id}"
            );
        }
    }
    let temporal_package = Package {
        name: "temporal-scalars".into(),
        schema: temporal["bundle"].clone(),
        index: json!({
            "source_revision": temporal["source_revision"],
            "cases": temporal_cases
        }),
    };
    let scalar_fixture: Value =
        serde_json::from_str(include_str!("../fixtures/scalar_parity_corpus.json")).unwrap();
    let scalar_cases = scalar_fixture["cases"].as_array().unwrap().clone();
    for case in &scalar_cases {
        for id in case["feature_ids"].as_array().unwrap() {
            assert!(
                known.contains(id.as_str().unwrap()),
                "unknown scalar parity feature ID {id}"
            );
        }
    }
    let scalar_parity_package = Package {
        name: "scalar-parity".into(),
        schema: scalar_fixture["bundle"].clone(),
        index: json!({
            "source_revision": scalar_fixture["source_revision"],
            "cases": scalar_cases
        }),
    };
    vec![
        scalar_package,
        parity_package,
        temporal_package,
        scalar_parity_package,
    ]
}
