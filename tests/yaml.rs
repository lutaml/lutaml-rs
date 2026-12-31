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
