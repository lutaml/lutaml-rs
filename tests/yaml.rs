#![cfg(all(feature = "generator", feature = "yaml"))]

#[allow(dead_code)]
#[path = "support/parity.rs"]
mod parity;

use lutaml_rs::{artifacts::Artifacts, lml::load, InputFormat};
use serde_json::json;

// Feature ID: defaults. Exercise the generated runtime shared by all codecs.
#[test]
fn neutral_hash_defaults_initialize_only_absent_fields_and_are_independent() {
    let value = json!({
        "nested": {"items": [null, false, "text", -12, 42]},
        "notifications": true
    });
    let attributes = [
        ("preferences", value.clone(), json!(false)),
        ("empty", json!({}), json!(false)),
        ("list", json!([value]), json!({"min": 0, "max": 2})),
    ]
    .map(|(name, value, collection)| {
        json!({
            "name": name, "type": {"kind": "builtin", "name": "hash"},
            "required": false, "collection": collection,
            "default": {"present": true, "value": value}, "initialize_empty": false
        })
    });
    let rules = ["preferences", "empty", "list"].map(|name| json!({"key": [name], "to": name}));
    let schema = json!({
        "lml_bundle": 1, "roots": ["Settings@default"],
        "models": {"Settings@default": {
            "lml": 2, "model": "Settings", "register": "default",
            "attributes": attributes,
            "mappings": {"json": {"rules": rules}, "yaml": {"rules": rules}}
        }},
        "value_types": {}, "capabilities": ["json", "yaml"]
    });
    let snapshot = load(&serde_json::to_vec(&schema).unwrap(), InputFormat::Json).unwrap();
    let artifacts = Artifacts::generate(&snapshot).unwrap();
    parity::yaml_consumer(
        "neutral-hash-defaults-test",
        &artifacts,
        &[],
        r##"
#[test]
fn defaults_and_round_trips() {
    use models::*;
    use json_codecs::*;
    use yaml_codecs::*;
    use serde_json::json;
    let original = Settings::default();
    assert_eq!(original.preferences, Presence::Absent);
    let mut settings = original.clone();
    settings.apply_defaults().unwrap();
    settings.validate().unwrap();
    let value = json!({
        "nested": {"items": [null, false, "text", -12, 42]},
        "notifications": true
    });
    assert_eq!(serde_json::to_value(&settings.preferences).unwrap(), value);
    assert_eq!(serde_json::to_value(&settings.empty).unwrap(), json!({}));
    assert_eq!(serde_json::to_value(&settings.list).unwrap(), json!([value]));
    assert!(settings.__lml_applied.contains("preferences"));
    let expected = serde_json::to_value(&settings).unwrap();
    settings.apply_defaults().unwrap();
    assert_eq!(serde_json::to_value(&settings).unwrap(), expected);

    let mut other = Settings::default();
    other.apply_defaults().unwrap();
    settings.preferences = Presence::Value(NeutralHash::default());
    if let Presence::Value(list) = &mut settings.list { list.clear(); }
    settings.apply_defaults().unwrap();
    assert_eq!(serde_json::to_value(&other).unwrap(), expected);
    assert_eq!(serde_json::to_value(&settings.preferences).unwrap(), json!({}));
    assert_eq!(serde_json::to_value(&settings.list).unwrap(), json!([]));
    assert_eq!(original.preferences, Presence::Absent);

    let mut explicit: Settings = serde_json::from_value(json!({
        "preferences": null, "empty": {}, "list": []
    })).unwrap();
    explicit.apply_defaults().unwrap();
    assert_eq!(explicit.preferences, Presence::Null);
    assert!(!explicit.__lml_applied.contains("preferences"));
    assert_eq!(serde_json::to_value(&explicit).unwrap(), json!({
        "preferences": null, "empty": {}, "list": []
    }));

    // Standard JSON still leaves defaults unapplied; Ruby-profile formats apply them.
    assert_eq!(write_Settings_json(&read_Settings_json("{}").unwrap()).unwrap(), "{}");
    for decoded in [
        read_Settings_json_ruby("{}").unwrap(),
        read_Settings_yaml("{}\n").unwrap(),
        read_Settings_yamls("---\n{}\n", |_| panic!("valid stream")).unwrap().remove(0),
    ] {
        assert_eq!(serde_json::to_value(&decoded).unwrap(), expected);
        let yaml = write_Settings_yaml(&decoded).unwrap();
        assert_eq!(serde_json::to_value(read_Settings_yaml(&yaml).unwrap()).unwrap(), expected);
        let json = write_Settings_json_ruby(&decoded).unwrap();
        assert_eq!(serde_json::to_value(read_Settings_json_ruby(&json).unwrap()).unwrap(), expected);
    }
}
"##,
    )
    .unwrap();
}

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
    )
    .unwrap();
}
