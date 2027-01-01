#![cfg(all(feature = "generator", feature = "yaml"))]

#[allow(dead_code)]
#[path = "support/parity.rs"]
mod parity;

use lutaml_rs::{artifacts::Artifacts, lml::load, InputFormat};
use serde_json::json;

#[test]
fn generated_yaml_uses_its_own_mapping_and_streams_documents() {
    let schema = json!({
        "lml_bundle": 1,
        "roots": ["Book@default"],
        "models": {
            "Book@default": {
                "lml": 2, "model": "Book", "register": "default",
                "attributes": [{
                    "name": "title", "type": {"kind": "builtin", "name": "string"},
                    "required": false, "collection": false,
                    "default": {"present": false}, "initialize_empty": false
                }],
                "mappings": {
                    "json": {"rules": [{"key": ["label"], "to": "title"}]},
                    "yaml": {"rules": [{"key": ["title", "heading"], "to": "title"}]}
                }
            }
        },
        "value_types": {}, "capabilities": ["json", "yaml"]
    });
    let snapshot = load(&serde_json::to_vec(&schema).unwrap(), InputFormat::Json).unwrap();
    let artifacts = Artifacts::generate(&snapshot).unwrap();
    assert!(artifacts.manifest.capabilities.contains(&"yaml".into()));
    assert!(artifacts.manifest.capabilities.contains(&"yamls".into()));
    parity::yaml_consumer(
        "generated-yaml-test",
        &artifacts,
        &[],
        r##"
#[test]
fn round_trip() {
    use yaml_codecs::*;
    let book = read_Book_yaml("heading: Rust\n").unwrap();
    assert_eq!(write_Book_yaml(&book).unwrap(), "---\ntitle: Rust\n");
    assert_eq!(json_codecs::write_Book_json(&book).unwrap(), r#"{"label":"Rust"}"#);
    assert_eq!(read_Book_yaml(&write_Book_yaml(&book).unwrap()).unwrap(), book);
    assert!(read_Book_yaml("title: Rust\nheading: Ruby\n").is_err());
    assert!(read_Book_yaml("title: Rust\n---\ntitle: Ruby\n").is_err());

    let books = read_Book_yamls("---\nheading: Rust\n---\nnull\n---\ntitle: Ruby\n", |_| panic!("valid stream")).unwrap();
    assert_eq!(books.len(), 2);
    let bytes = write_Book_yamls(&books).unwrap();
    assert_eq!(bytes, "---\ntitle: Rust\n---\ntitle: Ruby");
    assert_eq!(read_Book_yamls(&bytes, |_| panic!("valid stream")).unwrap(), books);
}
"##,
        "\"xml\"",
    )
    .unwrap();
}

#[test]
fn generated_yaml_sorts_with_ties_and_missing_last() {
    let schema = json!({
        "lml_bundle": 1,
        "roots": ["SortedItems@default"],
        "models": {
            "SortedItems@default": {
                "lml": 2, "model": "SortedItems", "register": "default",
                "attributes": [{
                    "name": "items",
                    "type": {"kind": "model", "id": "SortItem@default"},
                    "collection": {"min": 0, "max": null,
                        "sort": {"by": "id", "direction": "desc",
                                 "ties": "input_order", "missing": "last"}}
                }],
                "mappings": {"yaml": {"rules": [{"key": ["items"], "to": "items"}]}}
            },
            "SortItem@default": {
                "lml": 2, "model": "SortItem", "register": "default",
                "attributes": [
                    {"name": "id", "type": {"kind": "builtin", "name": "string"}},
                    {"name": "name", "type": {"kind": "builtin", "name": "string"}}
                ],
                "mappings": {"yaml": {"rules": [
                    {"key": ["id"], "to": "id"},
                    {"key": ["name"], "to": "name"}
                ]}}
            }
        },
        "value_types": {},
        "capabilities": ["yaml"]
    });
    let snapshot = load(&serde_json::to_vec(&schema).unwrap(), InputFormat::Json).unwrap();
    let artifacts = Artifacts::generate(&snapshot).unwrap();
    parity::yaml_consumer(
        "yaml-sorting-test",
        &artifacts,
        &[],
        r##"
#[test]
fn sorts_ties_and_missing_last() {
    use yaml_codecs::*;
    use models::*;
    let input = "items:\n- name: absent\n- id: '1'\n  name: one\n- id: '3'\n  name: first\n- id: '3'\n  name: second\n";
    let model = read_SortedItems_yaml(input).unwrap();
    let Presence::Value(items) = &model.items else { panic!("items") };
    let names: Vec<&str> = items.iter().map(|item| match &item.name {
        Presence::Value(name) => name.as_str(),
        _ => panic!("name"),
    }).collect();
    assert_eq!(names, ["first", "second", "one", "absent"]);
    let output = write_SortedItems_yaml(&model).unwrap();
    let positions = ["first", "second", "one", "absent"].map(|name| output.find(name).unwrap());
    assert!(positions.windows(2).all(|w| w[0] < w[1]), "{output}");
    assert_eq!(read_SortedItems_yaml(&output).unwrap(), model);
}
"##,
        "\"yaml\"",
    )
    .unwrap();
}

/// Generated YAML codec replay of the Ruby render-policy corpus
/// (`tests/fixtures/render_policy_parity/cases.json`): Psych output matches
/// Ruby's bytes for the nil, empty and value policy matrix.
#[test]
fn generated_yaml_codecs_match_ruby_render_policy_cases() {
    let schema: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/render_policy_bundle.json")).unwrap();
    let snapshot = load(&serde_json::to_vec(&schema).unwrap(), InputFormat::Json).unwrap();
    let artifacts = Artifacts::generate(&snapshot).unwrap();
    let cases = include_str!("fixtures/render_policy_parity/cases.json");
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let dir = root.join("target/generated-yaml-render-policy");
    let src = dir.join("src");
    std::fs::create_dir_all(&src).unwrap();
    for name in [
        "models.rs",
        "parg_bindings.rs",
        "json_codecs.rs",
        "yaml_codecs.rs",
    ] {
        if let Some(contents) = artifacts.files.get(name) {
            std::fs::write(src.join(name), contents).unwrap();
        }
    }
    let tests = format!(
        r##"
const CASES: &str = {:?};
#[test]
fn render_policy_cases_match_ruby() {{
    use yaml_codecs::*;
    let cases: serde_json::Value = serde_json::from_str(CASES).unwrap();
    for case in cases["cases"].as_array().unwrap() {{
        let id = case["id"].as_str().unwrap();
        let input = case["yaml_input"].as_str().unwrap();
        let model = read_ParityRender_yaml(input).unwrap_or_else(|e| panic!("{{id}}: {{e}}"));
        let out = write_ParityRender_yaml(&model).unwrap();
        assert_eq!(out, input, "{{id}}: {{out:?}}");
        let json_model = json_codecs::read_ParityRender_json_ruby(case["input"].as_str().unwrap())
            .unwrap_or_else(|e| panic!("{{id}} json: {{e}}"));
        let out = write_ParityRender_yaml(&json_model).unwrap();
        assert_eq!(out, case["yaml"].as_str().unwrap(), "{{id}} json->yaml: {{out:?}}");
    }}
}}
"##,
        cases
    );
    std::fs::write(
        src.join("lib.rs"),
        format!(
            "pub use lutaml_rs::{{contracts, json_options, values}};\npub mod models;\npub mod json_codecs;\npub mod yaml_codecs;\n{tests}"
        ),
    )
    .unwrap();
    std::fs::write(
        dir.join("Cargo.toml"),
        format!(
            r#"[package]
name = "generated-yaml-render-policy"
version = "0.0.0"
edition = "2021"
[workspace]
[dependencies]
lutaml-rs = {{ path = {}, default-features = false, features = ["xml"] }}
serde = {{ version = "1.0", features = ["derive"] }}
serde_json = {{ version = "1.0", features = ["arbitrary_precision", "preserve_order"] }}
num-bigint = "=0.4.6"
num-rational = "=0.4.2"
num-traits = "=0.2.19"
moxml = "=0.1.19"
leptris = "=1.10.22"
yeptris = "=0.6.120"
teptris = "=0.4.7"
"#,
            serde_json::to_string(root.to_str().unwrap()).unwrap()
        ),
    )
    .unwrap();
    let output = std::process::Command::new(env!("CARGO"))
        .args(["test", "--offline", "--manifest-path"])
        .arg(dir.join("Cargo.toml"))
        .args(["--", "--nocapture", "--test-threads=1"])
        .env("CARGO_BUILD_JOBS", "1")
        .env("CARGO_TARGET_DIR", root.join("target/xml-consumer-build"))
        .output()
        .unwrap();
    let log = [output.stdout.as_slice(), output.stderr.as_slice()].concat();
    std::fs::write(dir.join("test-output.log"), &log).unwrap();
    assert!(
        output.status.success(),
        "yaml render-policy consumer failed:\n{}",
        String::from_utf8_lossy(&log)
    );
}
