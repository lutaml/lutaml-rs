//! Ruby ValuePolicy matrix (#143): a singular attribute of a custom `Type::Value`
//! subclass receives arrays and hashes whole (spec/lutaml/model/
//! value_policy_spec.rb), builtin scalars reject a collection without
//! `collection: true`, and collection attributes cast element-wise. The plan
//! executor passes the whole raw value to a bound custom caster.
#![cfg(feature = "generator")]

#[allow(dead_code)]
mod support;

use lutaml_rs::contracts::{BuiltinType, ErrorReason, TypeBinding, TypeBindings};
use lutaml_rs::executor::{ExecutionError, Executor, HydratedValue, ScalarValue};
use lutaml_rs::plan::{AbsentAction, KvRow, Plan, PlanFormat, PlanGraph, RenderNil, ScalarType};
use lutaml_rs::value::Value;
use serde_json::{json, Value as Json};

fn bundle() -> Json {
    let string = json!({"kind": "builtin", "name": "string"});
    json!({
        "lml_bundle": 1,
        "roots": [
            "CollectionDoc@default",
            "LiteralDoc@default",
            "StringsDoc@default"
        ],
        "capabilities": ["json"],
        "value_types": {
            "LiteralValue@default": {"base": "string", "facets": {}}
        },
        "models": {
            "LiteralDoc@default": {
                "lml": 2, "model": "LiteralDoc", "register": "default",
                "attributes": [
                    {"name": "v", "type": {"kind": "value", "id": "LiteralValue@default"}}
                ],
                "mappings": {"json": {"rules": [{"key": ["v"], "to": "v"}]}}
            },
            "StringsDoc@default": {
                "lml": 2, "model": "StringsDoc", "register": "default",
                "attributes": [{"name": "v", "type": string}],
                "mappings": {"json": {"rules": [{"key": ["v"], "to": "v"}]}}
            },
            "CollectionDoc@default": {
                "lml": 2, "model": "CollectionDoc", "register": "default",
                "attributes": [
                    {"name": "v", "type": string, "collection": {"min": 0, "max": null}}
                ],
                "mappings": {"json": {"rules": [{"key": ["v"], "to": "v"}]}}
            }
        }
    })
}

fn consumer_bindings() -> TypeBindings {
    TypeBindings::from([(
        "LiteralValue@default".to_string(),
        TypeBinding {
            rust_type: "serde_json::Value".into(),
            codec: None,
        },
    )])
}

#[test]
fn custom_value_types_receive_whole_arrays_hashes_and_scalars() {
    support::run_consumer(
        "value-policy-consumer",
        &serde_json::to_vec(&bundle()).unwrap(),
        &[],
        r##"
#[test]
fn literal_value_receives_whole_values() {
    use json_codecs::*;
    use models::*;
    // Ruby value_policy_spec LiteralDoc: arrays, empty arrays, hashes and
    // scalars all reach the custom Type::Value subclass whole.
    for input in [
        r#"{"v":["a","b"]}"#,
        r#"{"v":{"a":1}}"#,
        r#"{"v":"hello"}"#,
    ] {
        let model = read_LiteralDoc_json(input).unwrap();
        assert!(matches!(&model.v, Presence::Value(_)));
        assert_eq!(write_LiteralDoc_json(&model).unwrap(), input);
        assert_eq!(read_LiteralDoc_json(input).unwrap(), model);
    }
    // An empty array reaches the custom value type whole; the default
    // render_empty policy still omits it on write, like any empty value.
    let model = read_LiteralDoc_json(r#"{"v":[]}"#).unwrap();
    assert_eq!(model.v, Presence::Value(serde_json::json!([])));
    // A builtin singular scalar given an array is not split into a collection.
    let error = read_StringsDoc_json(r#"{"v":["a"]}"#).unwrap_err();
    assert_eq!(error.reason, contracts::ErrorReason::InvalidDocument);
    // A declared collection casts element-wise.
    let model = read_CollectionDoc_json(r#"{"v":["a","b"]}"#).unwrap();
    assert_eq!(
        model.v,
        Presence::Value(vec!["a".to_string(), "b".to_string()])
    );
    assert_eq!(
        write_CollectionDoc_json(&model).unwrap(),
        r#"{"v":["a","b"]}"#
    );
}
"##,
        "",
        &consumer_bindings(),
    );
}

fn custom_row() -> KvRow {
    KvRow::Scalar {
        wire: "v".into(),
        attribute: "v".into(),
        scalar_type: ScalarType::Custom("LiteralValue@default".into()),
        collection: false,
        absent_action: AbsentAction::Set,
        default: None,
        empty_collection_default: false,
        render_nil: RenderNil::Omit,
        render_empty: RenderNil::Omit,
        render_default: false,
        custom: None,
        value_map: None,

        when_attribute: Default::default(),
        unmatched: Default::default(),
    }
}

fn whole_array_caster(value: &Value) -> Result<HydratedValue, ExecutionError> {
    let shape = match value {
        Value::Array(items) => format!("array:{}", items.len()),
        Value::Object(_) => "object".into(),
        Value::String(text) => format!("string:{text}"),
        _ => "other".into(),
    };
    Ok(HydratedValue::Scalar(ScalarValue::text(
        BuiltinType::String,
        shape,
    )))
}

#[test]
fn plan_executor_passes_the_whole_value_to_the_custom_caster() {
    let rows = vec![custom_row()];
    let mut graph = PlanGraph::new();
    graph.insert("v", Plan::kv(PlanFormat::Json, "V", None, rows, None));
    let bindings = consumer_bindings();
    graph.gate(&bindings).unwrap();
    let executor = Executor::new()
        .with_type_bindings(bindings)
        .with_custom_cast("LiteralValue@default", whole_array_caster);
    for (input, expected) in [
        (r#"{"v":["a","b"]}"#, "array:2"),
        (r#"{"v":{"a":1}}"#, "object"),
        (r#"{"v":"hello"}"#, "string:hello"),
    ] {
        let hydrated = executor
            .hydrate(&graph, "v", &Value::parse_json(input).unwrap())
            .unwrap();
        assert_eq!(
            hydrated
                .root_node()
                .value("v")
                .and_then(HydratedValue::as_text),
            Some(expected),
            "{input}"
        );
    }
    // Without a bound caster the executor refuses instead of guessing.
    let uncast = Executor::new().with_type_bindings(consumer_bindings());
    let error = uncast
        .hydrate(&graph, "v", &Value::parse_json(r#"{"v":[]}"#).unwrap())
        .unwrap_err();
    assert!(matches!(error, ExecutionError::CustomType { .. }));
}

#[test]
fn value_policy_reference_attributes_remain_outside_the_portable_bundle() {
    // Ruby's ValuePolicy also tracks reference attributes (`ref:`); the
    // portable declaration refuses them explicitly rather than mis-casting.
    let mut doc = bundle();
    doc["models"]["StringsDoc@default"]["attributes"][0]["reference"] = json!("Item@default");
    let error = lutaml_rs::lml::load(
        &serde_json::to_vec(&doc).unwrap(),
        lutaml_rs::InputFormat::Json,
    )
    .unwrap_err();
    assert_eq!(error.reason, ErrorReason::InvalidDocument);
}
