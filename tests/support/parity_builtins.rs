//! Supplemental Ruby↔Rust conformance cases for the builtin scalar and
//! restriction-facet issues (#122–#129).
//!
//! The corpus is produced by `tests/fixtures/builtin_parity_oracle.rb` against
//! the pinned Ruby baseline (`v0.12.73`, commit
//! `e8da9859c01dfe0634dd925493380293795aa9e3`) and replayed by
//! `tests/parity.rs` through the generated JSON codecs.
use super::*;

pub(super) fn packages(inventory: &Value) -> Vec<Package> {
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
    let cases = corpus["cases"]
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
    vec![Package {
        name: "builtin-parity".into(),
        schema,
        index: json!({
            "source_revision": corpus["source_revision"],
            "cases": cases
        }),
    }]
}
