//! External `model_schema.json` lowering parity tests (issue #106): scalar,
//! nested model, collection, polymorphic and passthrough attributes,
//! discriminator-keyed wire JSON, null/default emission rules, wire renames
//! and instance-graph schema projection.

use lutaml_rs::lml::{LmlRuntime, ModelInstance, ModelSchema, ModelValue};
use lutaml_rs::value::Value;

fn schema_json() -> &'static str {
    r#"{
      "version": 1,
      "layers": [
        {
          "id": "core",
          "wire_key": "type",
          "discriminator_attr": "type",
          "prefix": "Core",
          "root": "DocumentElement",
          "classes": {
            "DocumentElement": [
              {"name": "title", "kind": "scalar", "scalar": "string", "model_wire": null, "collection": false, "render_nil": false},
              {"name": "children", "kind": "poly", "scalar": null, "model_wire": null, "collection": true, "render_nil": false}
            ],
            "Paragraph": [
              {"name": "id", "kind": "scalar", "scalar": "string", "model_wire": null, "collection": false, "render_nil": false, "wire_name": "para_id"},
              {"name": "text", "kind": "passthrough", "scalar": null, "model_wire": null, "collection": false, "render_nil": false},
              {"name": "meta", "kind": "model", "scalar": null, "model_wire": "Metadata", "collection": false, "render_nil": true}
            ],
            "Section": [
              {"name": "level", "kind": "scalar", "scalar": "integer", "model_wire": null, "collection": false, "render_nil": false},
              {"name": "blocks", "kind": "poly_scalar", "scalar": null, "model_wire": null, "collection": true, "render_nil": false},
              {"name": "paragraphs", "kind": "model", "scalar": null, "model_wire": "Paragraph", "collection": true, "render_nil": false}
            ],
            "Metadata": [
              {"name": "count", "kind": "scalar", "scalar": "integer", "model_wire": null, "collection": false, "render_nil": false},
              {"name": "flag", "kind": "scalar", "scalar": "boolean", "model_wire": null, "collection": false, "render_nil": false}
            ]
          },
          "default_wire": {
            "DocumentElement": {"type": "DocumentElement", "children": []},
            "Paragraph": {"type": "Paragraph", "meta": null},
            "Section": {"type": "Section", "blocks": [], "paragraphs": []},
            "Metadata": {"type": "Metadata"}
          }
        }
      ]
    }"#
}

fn parse_output(instance: &ModelInstance) -> Value {
    Value::parse_json(&instance.to_json().unwrap()).unwrap()
}

#[test]
fn model_schema_parses_layers_and_lowers_to_lml_codecs() {
    let schema = ModelSchema::parse_json(schema_json()).unwrap();
    assert_eq!(schema.version, 1);
    assert_eq!(schema.layer_ids(), vec!["core"]);
    let raw = schema.layer("core").unwrap();
    assert_eq!(raw.wire_key.as_deref(), Some("type"));
    assert_eq!(raw.discriminator_attr.as_deref(), Some("type"));
    assert_eq!(raw.root.as_deref(), Some("DocumentElement"));
    let layer = schema.lower_layer("core").unwrap();
    assert_eq!(layer.wire_key(), Some("type"));
    assert_eq!(layer.discriminator_attr(), Some("type"));
    assert_eq!(layer.root(), Some("DocumentElement"));
    assert_eq!(
        layer.class_names(),
        &[
            "DocumentElement".to_string(),
            "Paragraph".to_string(),
            "Section".to_string(),
            "Metadata".to_string()
        ]
    );
    let runtime = layer.runtime();
    assert!(runtime.class("DocumentElement").is_some());
    assert!(layer.codec("Paragraph").is_ok());

    // Invalid documents refuse deterministically.
    assert!(ModelSchema::parse_json("[]").is_err());
    assert!(ModelSchema::parse_json(r#"{"version": 2, "layers": []}"#).is_err());
    assert!(ModelSchema::parse_json(r#"{"version": 1}"#).is_err());
    assert!(ModelSchema::parse_json(
        r#"{"version":1,"layers":[{"id":"a","classes":{},"default_wire":{}},{"id":"a","classes":{},"default_wire":{}}]}"#
    )
    .is_err());
    // Unknown model_wire refuses.
    assert!(ModelSchema::parse_json(
        r#"{"version":1,"layers":[{"id":"a","wire_key":"type","classes":{"A":[{"name":"x","kind":"model","model_wire":"Missing","collection":false,"render_nil":false}]},"default_wire":{}}]}"#
    )
    .unwrap()
    .lower_layer("a")
    .is_err());
    // Poly attributes need a wire key.
    assert!(ModelSchema::parse_json(
        r#"{"version":1,"layers":[{"id":"a","classes":{"A":[{"name":"x","kind":"poly","collection":true,"render_nil":false}],"B":[]},"default_wire":{}}]}"#
    )
    .unwrap()
    .lower_layer("a")
    .is_err());
    assert!(schema.lower_layer("missing").is_err());
}

#[test]
fn lowered_codecs_emit_discriminators_defaults_and_nil_rules() {
    let schema = ModelSchema::parse_json(schema_json()).unwrap();
    let layer = schema.lower_layer("core").unwrap();

    // Root document without explicit discriminator/children defaults.
    let document = layer
        .validate_json("DocumentElement", r#"{"title":"Doc"}"#)
        .unwrap();
    let wire = parse_output(&document);
    assert_eq!(wire.get("type"), Some(&Value::string("DocumentElement")));
    assert_eq!(wire.get("title"), Some(&Value::string("Doc")));
    assert_eq!(
        wire.get("children"),
        Some(&Value::Array(Vec::new())),
        "{wire:?}"
    );

    // Paragraph: wire rename, render_nil null default, passthrough raw value.
    let paragraph = layer
        .validate_json(
            "Paragraph",
            r#"{"para_id":"p1","text":{"spans":["a","b"],"n":1}}"#,
        )
        .unwrap();
    let wire = parse_output(&paragraph);
    assert_eq!(wire.get("type"), Some(&Value::string("Paragraph")));
    assert_eq!(wire.get("para_id"), Some(&Value::string("p1")));
    assert_eq!(wire.get("id"), None);
    // Passthrough objects preserve their data; JSON object key order is
    // normalized by the dynamic value map.
    let text_wire: serde_json::Value = wire.get("text").unwrap().to_serde_json();
    let text_expected: serde_json::Value =
        serde_json::from_str(r#"{"spans":["a","b"],"n":1}"#).unwrap();
    assert_eq!(text_wire, text_expected);
    assert_eq!(wire.get("meta"), Some(&Value::Null), "{wire:?}");

    // An explicit null on an attribute without a default and without
    // render_nil is omitted from the wire (render_nil is false).
    let paragraph = layer
        .validate_json("Paragraph", r#"{"text":null}"#)
        .unwrap();
    let wire = parse_output(&paragraph);
    assert_eq!(wire.get("text"), None);

    // Metadata nested model: integer and boolean wire values.
    let metadata = layer
        .validate_json("Metadata", r#"{"count":5,"flag":true}"#)
        .unwrap();
    let wire = parse_output(&metadata);
    assert_eq!(wire.get("type"), Some(&Value::string("Metadata")));
    assert_eq!(wire.get("count"), Some(&Value::number("5")));
    assert_eq!(wire.get("flag"), Some(&Value::Bool(true)));

    // Section: poly_scalar array preserved as raw JSON and typed paragraph
    // collection round trips.
    let section = layer
        .validate_json(
            "Section",
            r#"{
              "level": 2,
              "blocks": ["plain", {"type": "Inline", "value": "x"}],
              "paragraphs": [{"para_id": "p2", "text": "hello"}]
            }"#,
        )
        .unwrap();
    let wire = parse_output(&section);
    assert_eq!(wire.get("type"), Some(&Value::string("Section")));
    assert_eq!(wire.get("level"), Some(&Value::number("2")));
    assert_eq!(
        wire.get("blocks"),
        Some(&Value::parse_json(r#"["plain", {"type":"Inline","value":"x"}]"#).unwrap())
    );
    let paragraphs = wire.get("paragraphs").unwrap().as_array().unwrap();
    assert_eq!(paragraphs.len(), 1);
    assert_eq!(paragraphs[0].get("type"), Some(&Value::string("Paragraph")));
    assert_eq!(paragraphs[0].get("para_id"), Some(&Value::string("p2")));
    assert_eq!(paragraphs[0].get("meta"), Some(&Value::Null));

    // Invalid scalar values are refused by validation.
    assert!(layer
        .validate_json("Metadata", r#"{"count":"not-an-int"}"#)
        .is_err());
    assert!(layer.validate_json("Missing", "{}").is_err());
}

#[test]
fn polymorphic_attributes_dispatch_by_discriminator() {
    let schema = ModelSchema::parse_json(schema_json()).unwrap();
    let layer = schema.lower_layer("core").unwrap();
    let document = layer
        .validate_json(
            "DocumentElement",
            r#"{
              "title": "Doc",
              "children": [
                {"type": "Paragraph", "para_id": "p1", "text": "hello"},
                {"type": "Section", "level": 1, "blocks": ["x"], "paragraphs": []}
              ]
            }"#,
        )
        .unwrap();
    let children = document.get("children").unwrap().as_list().unwrap();
    assert_eq!(children.len(), 2);
    let first = children[0].as_instance().unwrap();
    let second = children[1].as_instance().unwrap();
    assert_eq!(first.class_name(), "Paragraph");
    assert_eq!(second.class_name(), "Section");
    assert_eq!(first.get("id").and_then(ModelValue::as_str), Some("p1"));
    assert_eq!(second.get("level").and_then(ModelValue::as_str), Some("1"));

    let wire = parse_output(&document);
    let children = wire.get("children").unwrap().as_array().unwrap();
    assert_eq!(children[0].get("type"), Some(&Value::string("Paragraph")));
    assert_eq!(children[1].get("type"), Some(&Value::string("Section")));
    assert_eq!(
        children[1].get("blocks"),
        Some(&Value::parse_json(r#"["x"]"#).unwrap())
    );

    // An unknown discriminator refuses hydration.
    let error = layer
        .validate_json(
            "DocumentElement",
            r#"{"children":[{"type":"NoSuchClass"}]}"#,
        )
        .unwrap_err();
    assert!(error.to_string().contains("polymorphic"), "{error}");
}

#[test]
fn prefixed_lowering_and_graph_schema_projection() {
    let schema = ModelSchema::parse_json(schema_json()).unwrap();
    let layer = schema.lower_layer_prefixed("core").unwrap();
    assert_eq!(
        layer.class_names(),
        &[
            "CoreDocumentElement".to_string(),
            "CoreParagraph".to_string(),
            "CoreSection".to_string(),
            "CoreMetadata".to_string()
        ]
    );
    assert_eq!(layer.root(), Some("CoreDocumentElement"));
    // Discriminator values stay the schema's wire values.
    let document = layer
        .validate_json(
            "CoreDocumentElement",
            r#"{"children":[{"type":"Paragraph","para_id":"p1"}]}"#,
        )
        .unwrap();
    let wire = parse_output(&document);
    // Wire discriminator values stay the schema's unprefixed class names.
    assert_eq!(wire.get("type"), Some(&Value::string("DocumentElement")));
    let child = wire.get("children").unwrap().as_array().unwrap()[0].clone();
    assert_eq!(child.get("type"), Some(&Value::string("Paragraph")));
    assert_eq!(child.get("para_id"), Some(&Value::string("p1")));

    let graph = layer.to_graph_schema();
    let model = graph.model("CoreDocumentElement").unwrap();
    assert_eq!(model.class_name.as_deref(), Some("CoreDocumentElement"));
    let attribute = |name: &str| {
        model
            .attributes
            .iter()
            .find(|attribute| attribute.attribute_id == name)
            .unwrap_or_else(|| panic!("missing graph attribute {name}"))
    };
    // `children` is polymorphic and projects as `any`.
    assert!(matches!(
        &attribute("children").value_type,
        lutaml_rs::graph::AttributeType::Any
    ));
    let paragraph = graph.model("CoreParagraph").unwrap();
    let text = paragraph
        .attributes
        .iter()
        .find(|attribute| attribute.attribute_id == "text")
        .unwrap();
    assert!(matches!(
        &text.value_type,
        lutaml_rs::graph::AttributeType::Any
    ));
}

#[test]
fn lowered_document_transfers_through_json_with_polymorphic_metadata() {
    let schema = ModelSchema::parse_json(schema_json()).unwrap();
    let layer = schema.lower_layer("core").unwrap();
    let json = layer.runtime().to_json().unwrap();
    assert!(json.contains("polymorphic_map"), "{json}");
    let reimported = LmlRuntime::from_json(&json).unwrap();
    let codec = reimported.codec("DocumentElement").unwrap();
    let document = codec
        .from_json(
            r#"{"title":"Doc","children":[{"type":"Paragraph","para_id":"p1","text":"hi"}]}"#,
        )
        .unwrap();
    let wire = Value::parse_json(&codec.to_json(&document).unwrap()).unwrap();
    assert_eq!(wire.get("type"), Some(&Value::string("DocumentElement")));
    let child = wire.get("children").unwrap().as_array().unwrap()[0].clone();
    assert_eq!(child.get("type"), Some(&Value::string("Paragraph")));
    assert_eq!(child.get("para_id"), Some(&Value::string("p1")));
    assert_eq!(child.get("meta"), Some(&Value::Null));
}
