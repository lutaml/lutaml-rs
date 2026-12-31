//! Collection semantics audit (#141): lazy absent collections, initialize_empty,
//! per-instance isolation and the trusted-binding boundary for custom
//! collection classes (Ruby spec/lutaml/model/lazy_collection_spec.rb and
//! custom_collection_spec.rb).
#![cfg(feature = "generator")]

#[allow(dead_code)]
mod support;

use lutaml_rs::contracts::{ErrorReason, TypeBinding, TypeBindings};
use lutaml_rs::portable::{MaterializeOptions, PortableDeclaration};
use serde_json::json;

fn lazy_bundle(class: Option<&str>) -> String {
    let collection = || json!({"min": 0, "max": null});
    let mut items_a = json!({
        "name": "items_a",
        "type": {"kind": "builtin", "name": "string"},
        "collection": collection()
    });
    if let Some(name) = class {
        items_a["collection"]["class"] = json!(name);
    }
    json!({
        "lml_bundle": 1,
        "roots": ["LazyModel@default"],
        "capabilities": ["json"],
        "value_types": {},
        "models": {
            "LazyModel@default": {
                "lml": 2,
                "model": "LazyModel",
                "register": "default",
                "attributes": [
                    items_a,
                    {"name": "items_b", "type": {"kind": "builtin", "name": "string"},
                     "collection": collection()},
                    {"name": "tags", "type": {"kind": "builtin", "name": "string"},
                     "collection": collection(), "initialize_empty": true},
                    {"name": "name", "type": {"kind": "builtin", "name": "string"}}
                ],
                "mappings": {"json": {"rules": [
                    {"key": ["items_a"], "to": "items_a"},
                    {"key": ["items_b"], "to": "items_b"},
                    {"key": ["tags"], "to": "tags"},
                    {"key": ["name"], "to": "name"}
                ]}}
            }
        }
    })
    .to_string()
}

#[test]
fn unread_collections_stay_absent_and_initialize_empty_is_isolated_per_instance() {
    let bundle = lazy_bundle(None);
    support::run_consumer(
        "collections-lazy-consumer",
        bundle.as_bytes(),
        &[],
        r##"
#[test]
fn lazy_collections_match_ruby_semantics() {
    use json_codecs::*;
    use models::*;
    // Unused collections keep no per-instance array (the portable Presence::Absent
    // analogue of Ruby's shared lazy sentinel).
    let mut model = read_LazyModel_json_ruby(r#"{"name":"test"}"#).unwrap();
    assert!(matches!(model.items_a, Presence::Absent));
    assert!(matches!(model.items_b, Presence::Absent));
    assert_eq!(model.name, Presence::Value("test".into()));
    // initialize_empty hands out a real empty collection independent per instance.
    assert!(matches!(&model.tags, Presence::Value(v) if v.is_empty()));
    if let Presence::Value(tags) = &mut model.tags {
        tags.push("ruby".into());
    }
    let other = read_LazyModel_json_ruby(r#"{"name":"test"}"#).unwrap();
    assert!(matches!(&other.tags, Presence::Value(v) if v.is_empty()));
    assert_eq!(
        write_LazyModel_json_ruby(&model).unwrap(),
        r#"{"tags":["ruby"],"name":"test"}"#
    );
    assert_eq!(
        write_LazyModel_json(&other).unwrap(),
        r#"{"name":"test"}"#
    );
    // Builder-style append owns a real array on this instance only.
    model.items_a = Presence::Value(vec!["hello".into()]);
    assert!(matches!(model.items_b, Presence::Absent));
    assert_eq!(
        write_LazyModel_json_ruby(&model).unwrap(),
        r#"{"items_a":["hello"],"tags":["ruby"],"name":"test"}"#
    );
    // Populated collections decode without touching the unused ones.
    let populated = read_LazyModel_json_ruby(r#"{"name":"test","items_a":["one","two"]}"#).unwrap();
    assert!(matches!(&populated.items_a, Presence::Value(v) if v.len() == 2));
    assert!(matches!(populated.items_b, Presence::Absent));
    let round_trip = write_LazyModel_json_ruby(&populated).unwrap();
    assert_eq!(
        round_trip,
        r#"{"items_a":["one","two"],"name":"test"}"#
    );
    assert_eq!(read_LazyModel_json_ruby(&round_trip).unwrap(), populated);
}
"##,
        "",
        &TypeBindings::new(),
    );
}

#[test]
fn custom_collection_classes_require_a_trusted_binding_and_stay_host_bound() {
    let declaration =
        PortableDeclaration::load_json(&lazy_bundle(Some("OrderedItemCollection"))).unwrap();
    // Materialization requires the class name in the trusted binding table.
    let error = declaration.materialize().unwrap_err();
    assert_eq!(error.reason, ErrorReason::MissingTypeBinding);
    assert!(error
        .detail
        .as_deref()
        .unwrap()
        .contains("OrderedItemCollection"));

    let mut bindings = TypeBindings::new();
    bindings.insert(
        "OrderedItemCollection".into(),
        TypeBinding {
            rust_type: "Vec<String>".into(),
            codec: None,
        },
    );
    let materialized = declaration
        .materialize_with(&MaterializeOptions {
            type_bindings: bindings.clone(),
        })
        .unwrap();
    let attribute = materialized
        .model("LazyModel@default")
        .unwrap()
        .attribute("items_a")
        .unwrap();
    assert!(matches!(
        &attribute.collection,
        lutaml_rs::contracts::Collection::Bounded {
            class_binding: Some(name),
            ..
        } if name == "OrderedItemCollection"
    ));
    // The bound class name is metadata only: Ruby collection methods have no
    // portable executable representation, so generation still refuses.
    let error = declaration.generate_models(&bindings).unwrap_err();
    assert_eq!(error.reason, ErrorReason::MissingTypeBinding);
    assert!(error
        .detail
        .as_deref()
        .unwrap()
        .contains("custom collection binding unsupported"));
}
