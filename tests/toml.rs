#![cfg(all(feature = "generator", feature = "toml"))]

#[allow(dead_code)]
mod support;

use lutaml_rs::TypeBindings;

#[test]
fn generated_toml_round_trips_mapped_arrays_and_tables() {
    let bundle = serde_json::json!({
        "lml_bundle": 1, "roots": ["Book@default"], "value_types": {}, "capabilities": ["toml"],
        "models": {"Book@default": {
            "lml": 2, "model": "Book", "register": "default",
            "attributes": [
                {"name":"title","type":{"kind":"builtin","name":"string"},"required":false,"collection":false,"default":{"present":false},"initialize_empty":false},
                {"name":"tags","type":{"kind":"builtin","name":"string"},"required":false,"collection":{"min":0,"max":null},"default":{"present":false},"initialize_empty":false},
                {"name":"details","type":{"kind":"builtin","name":"hash"},"required":false,"collection":false,"default":{"present":false},"initialize_empty":false}
            ],
            "mappings": {"toml":{"rules":[
                {"key":["book-title","old-title"],"to":"title"},
                {"key":["tags"],"to":"tags"},
                {"key":["details"],"to":"details"}
            ]}}
        }}
    });
    support::run_consumer(
        "toml-mapped-consumer",
        &serde_json::to_vec(&bundle).unwrap(),
        &[],
        r##"
#[test]
fn round_trip() {
    use toml_codecs::*;
    let model = read_Book_toml("old-title = \"Rust\"\ntags = [\"a\", \"b\"]\n[details]\nprinted = true\n").unwrap();
    let output = write_Book_toml(&model).unwrap();
    assert!(output.contains("book-title = "), "{output:?}");
    assert!(!output.contains("old-title"));
    assert_eq!(read_Book_toml(&output).unwrap(), model);
    assert_eq!(json_codecs::write_Book_json(&model).unwrap(),
        r#"{"title":"Rust","tags":["a","b"],"details":{"printed":true}}"#);
    let error = read_Book_toml("book-title = 2026-12-14\n").unwrap_err();
    assert_eq!(error.format.as_deref(), Some("toml"));
    assert_eq!(error.reason, contracts::ErrorReason::InvalidDocument);
    let error = read_Book_toml("book-title = [").unwrap_err();
    assert_eq!(error.format.as_deref(), Some("toml"));
}
"##,
        "\"toml\"",
        &TypeBindings::new(),
    );
}
