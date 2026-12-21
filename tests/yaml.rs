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
