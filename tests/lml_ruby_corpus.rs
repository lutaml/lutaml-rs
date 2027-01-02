//! Differential suite over the Ruby LML fixture corpus (lutaml-rs#232).
//!
//! The inputs under `tests/fixtures/lml/ruby_corpus/inputs/` are a
//! verbatim snapshot of `spec/lml/fixtures/` from `lutaml/lutaml` at
//! revision `21393488` (188 `.lml`/`.lutaml` files). The expected
//! canonical output in `expected.json` was produced with
//! `Lutaml::Lml.format(source)` on the same revision: 187 accepted
//! fixtures with their canonical bytes, and one fixture rejected by the
//! Ruby parser (`dsl/broken_diagram.lutaml`).
//!
//! Each fixture is parsed by `parse_lml` and rendered by
//! `format_canonical`; the result must equal the Ruby canonical text
//! byte for byte and format idempotently. Rejected fixtures must be
//! refused by the Rust parser.

use std::collections::BTreeMap;
use std::path::PathBuf;

use lutaml_rs::lml::{format_canonical, parse_lml};

fn corpus_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("lml")
        .join("ruby_corpus")
}

#[derive(serde::Deserialize)]
struct Expected {
    ok: bool,
    #[serde(default)]
    canonical: Option<String>,
}

#[test]
fn ruby_corpus_differential_matches_canonical_bytes_and_acceptance() {
    let root = corpus_root();
    let expected_text = std::fs::read_to_string(root.join("expected.json"))
        .expect("ruby corpus expected.json is vendored");
    let expected: BTreeMap<String, Expected> =
        serde_json::from_str(&expected_text).expect("expected.json parses");

    assert_eq!(
        expected.len(),
        188,
        "the Ruby LML fixture corpus is complete"
    );
    let mut accepted = 0usize;
    let mut rejected = Vec::new();
    let mut mismatched = Vec::new();
    for (relative, entry) in &expected {
        let path = root.join("inputs").join(relative);
        let source = std::fs::read_to_string(&path)
            .unwrap_or_else(|error| panic!("cannot read {}: {error}", path.display()));
        match (entry.ok, parse_lml(&source)) {
            (true, Ok(document)) => {
                accepted += 1;
                let canonical = format_canonical(&document);
                let expected_canonical = entry
                    .canonical
                    .as_deref()
                    .unwrap_or_else(|| panic!("fixture {relative} has no expected canonical"));
                if canonical != expected_canonical {
                    let first_diff = canonical
                        .lines()
                        .zip(expected_canonical.lines())
                        .position(|(left, right)| left != right)
                        .map(|line| format!("line {}", line + 1))
                        .unwrap_or_else(|| "trailing newline or length".to_string());
                    mismatched.push(format!(
                        "{relative} ({first_diff})\n--- rust\n{canonical}\n--- ruby\n{expected_canonical}"
                    ));
                    continue;
                }
                let reparsed = parse_lml(&canonical).unwrap_or_else(|error| {
                    panic!("canonical output for {relative} re-parses: {error}")
                });
                assert_eq!(
                    format_canonical(&reparsed),
                    canonical,
                    "canonical formatter is not idempotent for {relative}"
                );
            }
            (true, Err(error)) => {
                mismatched.push(format!("{relative}: Ruby accepts, Rust rejects: {error}"));
            }
            (false, Err(_)) => {
                rejected.push(relative.clone());
            }
            (false, Ok(_)) => {
                mismatched.push(format!("{relative}: Ruby rejects, Rust accepted"));
            }
        }
    }

    assert!(
        mismatched.is_empty(),
        "{} of {} Ruby corpus fixtures differ:\n{}",
        mismatched.len(),
        expected.len(),
        mismatched.join("\n\n")
    );
    assert_eq!(
        accepted, 187,
        "187 of 188 fixtures are accepted by both parsers"
    );
    assert_eq!(
        rejected,
        vec!["dsl/broken_diagram.lutaml".to_string()],
        "only the intentionally broken diagram is rejected by both parsers"
    );
}
