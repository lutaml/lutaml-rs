//! Portable Liquid drop projection (#138): the Ruby-matched subset of
//! `Lutaml::Model::Liquefiable` drops (spec/lutaml/model/
//! liquid_compatibility_spec.rb and liquid/indexed_access_spec.rb at the
//! pinned Ruby baseline).
#![cfg(feature = "generator")]

use lutaml_rs::contracts::ErrorReason;
use lutaml_rs::portable::{
    liquid_drop, liquid_fetch, DropMappings, LiquidBindings, PortableDeclaration,
};
use lutaml_rs::value::Value;
use serde_json::json;

fn bundle() -> String {
    let string = json!({"kind": "builtin", "name": "string"});
    let model = |name: &str, attributes: serde_json::Value| {
        json!({
            "lml": 2,
            "model": name,
            "register": "default",
            "attributes": attributes,
            "mappings": {"json": {"rules": []}}
        })
    };
    json!({
        "lml_bundle": 1,
        "roots": [
            "Container@default",
            "Detail@default",
            "Item@default",
            "ItemContainer@default",
            "MappedWidget@default",
            "Widget@default"
        ],
        "capabilities": ["json"],
        "value_types": {},
        "models": {
            "Widget@default": model("Widget", json!([
                {"name": "label", "type": string},
                {"name": "count", "type": {"kind": "builtin", "name": "integer"}}
            ])),
            "Detail@default": model("Detail", json!([
                {"name": "color", "type": string}
            ])),
            "Container@default": model("Container", json!([
                {"name": "title", "type": string},
                {"name": "detail", "type": {"kind": "model", "id": "Detail@default"}}
            ])),
            "Item@default": model("Item", json!([
                {"name": "name", "type": string}
            ])),
            "ItemContainer@default": model("ItemContainer", json!([
                {"name": "items", "type": {"kind": "model", "id": "Item@default"},
                 "collection": {"min": 0, "max": null}}
            ])),
            "MappedWidget@default": model("MappedWidget", json!([
                {"name": "path", "type": string},
                {"name": "source", "type": string}
            ]))
        }
    })
    .to_string()
}

fn declaration() -> lutaml_rs::portable::MaterializedDeclaration {
    PortableDeclaration::load_json(&bundle())
        .unwrap()
        .materialize()
        .unwrap()
}

#[test]
fn drop_exposes_declared_attributes_and_matches_liquid_method_access() {
    let declaration = declaration();
    let bindings = LiquidBindings::new();
    let data = Value::parse_json(r#"{"label":"Sprocket","count":3}"#).unwrap();
    let drop = liquid_drop(&declaration, &bindings, "Widget@default", &data).unwrap();
    assert_eq!(
        drop,
        Value::parse_json(r#"{"label":"Sprocket","count":3}"#).unwrap()
    );
    assert_eq!(liquid_fetch(&drop, "label"), Value::string("Sprocket"));
    assert_eq!(liquid_fetch(&drop, "count"), Value::number("3"));
    // Liquid drop lookup of an unknown method/key yields nil.
    assert_eq!(liquid_fetch(&drop, "missing"), Value::null());
    // Absent attributes are exposed as nil, matching Ruby's nil attributes.
    let drop = liquid_drop(
        &declaration,
        &bindings,
        "Widget@default",
        &Value::object([] as [(&str, Value); 0]),
    )
    .unwrap();
    assert_eq!(
        drop,
        Value::parse_json(r#"{"label":null,"count":null}"#).unwrap()
    );
}

#[test]
fn nested_models_and_collections_liquefy_recursively() {
    let declaration = declaration();
    let bindings = LiquidBindings::new();
    let container = Value::parse_json(r#"{"title":"Box","detail":{"color":"blue"}}"#).unwrap();
    let drop = liquid_drop(&declaration, &bindings, "Container@default", &container).unwrap();
    assert_eq!(
        liquid_fetch(&liquid_fetch(&drop, "detail"), "color"),
        Value::string("blue")
    );
    let items = Value::parse_json(r#"{"items":[{"name":"Alpha"},{"name":"Beta"}]}"#).unwrap();
    let drop = liquid_drop(&declaration, &bindings, "ItemContainer@default", &items).unwrap();
    let list = drop.get("items").and_then(Value::as_array).unwrap();
    assert_eq!(list.len(), 2);
    assert_eq!(liquid_fetch(&list[0], "name"), Value::string("Alpha"));
    assert_eq!(liquid_fetch(&list[1], "name"), Value::string("Beta"));
}

#[test]
fn declarative_alias_mappings_expose_declared_attributes_only() {
    let declaration = declaration();
    let bindings = LiquidBindings::from_json(
        r#"{"MappedWidget@default":{"full_path":"path","source_copy":"source"}}"#,
    )
    .unwrap();
    let data = Value::parse_json(r#"{"path":"index.xml","source":"Hello"}"#).unwrap();
    let drop = liquid_drop(&declaration, &bindings, "MappedWidget@default", &data).unwrap();
    assert_eq!(liquid_fetch(&drop, "full_path"), Value::string("index.xml"));
    assert_eq!(liquid_fetch(&drop, "source_copy"), Value::string("Hello"));
    assert_eq!(liquid_fetch(&drop, "path"), Value::string("index.xml"));
    assert_eq!(
        bindings.mappings("MappedWidget@default"),
        Some(&DropMappings::new([
            ("full_path", "path"),
            ("source_copy", "source")
        ]))
    );

    // Ruby's `liquid { map "key", to: :computed_path }` targets an arbitrary
    // Ruby method; that is outside the portable attribute-only subset.
    let mut host = LiquidBindings::new();
    host.insert(
        "MappedWidget@default",
        DropMappings::new([("full_path", "computed_path")]),
    );
    let error = liquid_drop(&declaration, &host, "MappedWidget@default", &data).unwrap_err();
    assert_eq!(error.reason, ErrorReason::UnsupportedMapping);
    let detail = error.detail.as_deref().unwrap();
    assert!(detail.contains("refused clause model.liquid:"), "{detail}");
    assert!(detail.contains("computed_path"), "{detail}");
}

#[test]
fn drop_mappings_reject_empty_keys_and_unknown_models() {
    let declaration = declaration();
    let mut bindings = LiquidBindings::new();
    bindings.insert("Widget@default", DropMappings::new([("", "label")]));
    let data = Value::parse_json(r#"{"label":"x","count":1}"#).unwrap();
    let error = liquid_drop(&declaration, &bindings, "Widget@default", &data).unwrap_err();
    assert_eq!(error.reason, ErrorReason::UnsupportedMapping);
    assert!(error
        .detail
        .as_deref()
        .unwrap()
        .contains("refused clause model.liquid:"));

    let error = liquid_drop(
        &declaration,
        &LiquidBindings::new(),
        "Missing@default",
        &data,
    )
    .unwrap_err();
    assert_eq!(error.reason, ErrorReason::DanglingReference);
    // Non-object drop data is refused rather than guessed.
    let error = liquid_drop(
        &declaration,
        &LiquidBindings::new(),
        "Widget@default",
        &Value::array([]),
    )
    .unwrap_err();
    assert_eq!(error.reason, ErrorReason::InvalidDocument);
    assert!(LiquidBindings::from_json("[]").is_err());
}
