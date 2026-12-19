//! JSON/YAML schema generation parity with the Ruby `LoadedModel` /
//! `Lutaml::Model::Schema::JsonSchema` / `YamlSchema` output.
//!
//! Cases mirror `spec/lml/lutaml/lml/loaded_model_schema_spec.rb`,
//! `compiled_model_spec.rb`, and `model_compiler_description_spec.rb`.

use lutaml_rs::lml::schema::{REFUSAL_DEFAULT_VALUE, REFUSAL_ENUM_FROM_TABLE};
use lutaml_rs::lml::{LmlErrorKind, LmlRuntime, SchemaOptions};
use serde_json::{json, Value};

fn runtime(source: &str) -> LmlRuntime {
    LmlRuntime::from_lml(source).unwrap_or_else(|error| panic!("cannot compile {source}: {error}"))
}

fn json_value(runtime: &LmlRuntime, root: Option<&str>) -> Value {
    serde_json::from_str(
        &runtime
            .to_json_schema_with(root, &SchemaOptions::default())
            .unwrap(),
    )
    .unwrap()
}

fn yaml_as_json(runtime: &LmlRuntime, root: Option<&str>) -> Value {
    let yaml = runtime
        .to_yaml_schema_with(root, &SchemaOptions::default())
        .unwrap();
    serde_yaml::from_str(&yaml).unwrap()
}

#[test]
fn schema_definitions_cover_referenced_classes_and_use_root_inference() {
    let loaded = runtime(
        "class Concept {\n  related: RelatedConcept [0..*]\n  name: String\n}\nclass RelatedConcept {\n  id: String\n}\n",
    );

    let schema = json_value(&loaded, None);
    assert_eq!(schema["$ref"], json!("#/$defs/Concept"));
    assert_eq!(
        schema["$schema"],
        json!("https://json-schema.org/draft/2020-12/schema")
    );
    assert_eq!(
        schema["$defs"]
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect::<Vec<_>>(),
        vec!["Concept".to_string(), "RelatedConcept".to_string()]
    );
    assert_eq!(
        schema["$defs"]["Concept"]["properties"]["related"]["items"],
        json!({"$ref": "#/$defs/RelatedConcept"})
    );

    // YAML and JSON schemas are structurally identical.
    assert_eq!(yaml_as_json(&loaded, None), schema);

    // Symbol/string root equivalence maps to the same explicit root here.
    assert_eq!(
        loaded.to_json_schema_for("Concept").unwrap(),
        loaded.to_json_schema().unwrap()
    );

    // Referenced enum definitions are included.
    let with_enum = runtime("class Concept {\n  color: Color\n}\nenum Color {\n  red\n}\n");
    let schema = json_value(&with_enum, None);
    assert_eq!(schema["$ref"], json!("#/$defs/Concept"));
    assert_eq!(
        schema["$defs"]
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect::<Vec<_>>(),
        vec!["Concept".to_string(), "Color".to_string()]
    );
}

#[test]
fn schema_root_errors_match_ruby_messages() {
    let multiple = runtime(
        "class Concept {\n  related: RelatedConcept [0..*]\n  name: String\n}\nclass RelatedConcept {\n  id: String\n}\nclass Other {\n  id: String\n}\n",
    );
    let error = multiple.to_json_schema().unwrap_err();
    assert_eq!(
        error.message,
        "Specify a schema root; candidates: Concept, Other"
    );
    let error = multiple.to_json_schema_for("Missing").unwrap_err();
    assert_eq!(
        error.message,
        "Unknown schema root \"Missing\"; candidates: Concept, RelatedConcept, Other"
    );

    let empty = runtime("lml \"1.0\"");
    let error = empty.to_json_schema().unwrap_err();
    assert_eq!(
        error.message,
        "Specify a schema root; no top-level classes (loaded classes: (none))"
    );

    let single = runtime("class Concept {\n  name: String\n}\n");
    assert_eq!(
        single.to_json_schema().unwrap(),
        single.to_json_schema_for("Concept").unwrap()
    );
}

#[test]
fn schema_options_and_shapes_match_compiled_model_spec() {
    let model = runtime(
        "class Concept {\n  name: String\n  status: Status\n  tags: String [0..*]\n}\nenum Status {\n  draft\n  final\n}\n",
    );
    let options = SchemaOptions {
        id: Some("urn:concept".into()),
        description: Some("Concept schema".into()),
        title: Some("Ignored title".into()),
        pretty: false,
    };
    let yaml = model
        .to_yaml_schema_with(Some("Concept"), &options)
        .unwrap();
    assert!(yaml.starts_with("%YAML 1.1"), "{yaml}");
    let schema: Value = serde_yaml::from_str(&yaml).unwrap();
    assert_eq!(schema["$ref"], json!("#/$defs/Concept"));
    assert_eq!(schema["$id"], json!("urn:concept"));
    assert_eq!(schema["description"], json!("Concept schema"));
    assert!(
        schema.get("title").is_none(),
        "title is accepted but not emitted"
    );

    let concept = &schema["$defs"]["Concept"];
    assert_eq!(
        concept["properties"],
        json!({
            "name": {"type": ["string", "null"], "default": null},
            "status": {"$ref": "#/$defs/Status"},
            "tags": {"type": "array", "items": {"type": "string"}}
        })
    );
    assert!(
        concept.get("required").is_none(),
        "Ruby emits no required list"
    );
    let status = &schema["$defs"]["Status"];
    assert_eq!(
        status["properties"]["value"],
        json!({"type": ["string", "null"], "default": "draft", "enum": ["draft", "final"]})
    );
    assert_eq!(
        status["properties"]["description"],
        json!({"type": ["string", "null"]})
    );

    let pretty = model
        .to_json_schema_with(
            Some("Concept"),
            &SchemaOptions {
                pretty: true,
                ..SchemaOptions::default()
            },
        )
        .unwrap();
    assert!(pretty.starts_with("{\n  \"$schema\""), "{pretty}");
    assert_eq!(
        serde_json::from_str::<Value>(&pretty).unwrap(),
        json_value(&model, Some("Concept"))
    );
}

#[test]
fn schema_carries_class_and_attribute_descriptions() {
    let loaded = runtime(
        "class Concept {\n  definition { A unit of knowledge. }\n  name: String {\n    definition {\n      The preferred name.\n      Used as the public label.\n    }\n  }\n  tags: String [0..*] {\n    definition { Labels for discovery. }\n  }\n  status: Status {\n    definition { The publication status. }\n  }\n}\nenum Status {\n  draft\n  final\n}\n",
    );
    let schema = json_value(&loaded, Some("Concept"));
    let concept = &schema["$defs"]["Concept"];
    let properties = &concept["properties"];
    assert_eq!(concept["description"], json!("A unit of knowledge."));
    assert_eq!(
        properties["name"]["description"],
        json!("The preferred name.\nUsed as the public label.")
    );
    assert_eq!(
        properties["tags"]["description"],
        json!("Labels for discovery.")
    );
    assert_eq!(properties["tags"]["type"], json!("array"));
    assert_eq!(properties["tags"]["items"], json!({"type": "string"}));
    assert_eq!(
        properties["status"]["description"],
        json!("The publication status.")
    );
    assert_eq!(properties["status"]["$ref"], json!("#/$defs/Status"));

    let plain = runtime("class Plain {\n  attribute name { type String }\n}\n");
    let schema = json_value(&plain, None);
    assert!(schema.get("description").is_none());
    let definition = &schema["$defs"]["Plain"];
    assert!(definition.get("description").is_none());
    assert!(definition["properties"]["name"]
        .get("description")
        .is_none());
}

#[test]
fn schema_expands_values_set_into_anonymous_enum_definitions() {
    let studio = runtime(
        "lml \"1.0\"\nmodels M {\n  class Studio {\n    attribute firing_profile {\n      type FiringProfile\n      values { low, medium, high }\n    }\n  }\n}\n",
    );
    let schema = json_value(&studio, None);
    assert_eq!(schema["$ref"], json!("#/$defs/Studio"));
    assert_eq!(
        schema["$defs"]
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect::<Vec<_>>(),
        vec![
            "Studio".to_string(),
            "StudioFiringProfileValues".to_string()
        ]
    );
    assert_eq!(
        schema["$defs"]["Studio"]["properties"]["firing_profile"],
        json!({"$ref": "#/$defs/StudioFiringProfileValues"})
    );
    let anonymous = &schema["$defs"]["StudioFiringProfileValues"];
    assert_eq!(
        anonymous["properties"]["value"],
        json!({"type": ["string", "null"], "default": "low", "enum": ["low", "medium", "high"]})
    );
    assert_eq!(
        anonymous["properties"]["description"],
        json!({"type": ["string", "null"]})
    );
}

#[test]
fn schema_types_defaults_and_cardinality_follow_the_ruby_compiler() {
    let config = runtime(
        "class Config {\n  attribute plain, String\n  attribute count, Integer\n  attribute ratio, Float\n  attribute flag, Boolean\n  attribute required_one, String { cardinality 1 }\n  attribute optional_one, String { cardinality 0..1 }\n  attribute tags, String { cardinality 0..* }\n  attribute numbers, Integer { cardinality 0..n }\n  attribute note, String { default = \"none\" }\n  attribute level { type Integer default = 1050 }\n  attribute enabled { type Boolean default = true }\n  attribute ratio_default { type Float default = 2.5 }\n}\n",
    );
    let schema = json_value(&config, None);
    let properties = &schema["$defs"]["Config"]["properties"];
    assert_eq!(
        properties,
        &json!({
            "plain": {"type": ["string", "null"], "default": null},
            "count": {"type": ["integer", "null"], "default": null},
            "ratio": {"type": ["number", "null"], "default": null},
            "flag": {"type": ["boolean", "null"], "default": null},
            "required_one": {"type": ["string", "null"]},
            "optional_one": {"type": ["string", "null"], "default": null},
            "tags": {"type": "array", "items": {"type": "string"}},
            "numbers": {"type": "array", "items": {"type": "integer"}},
            "note": {"type": ["string", "null"], "default": "none"},
            "level": {"type": ["integer", "null"], "default": 1050},
            "enabled": {"type": ["boolean", "null"], "default": true},
            "ratio_default": {"type": ["number", "null"], "default": 2.5}
        })
    );
}

#[test]
fn schema_enums_carry_definitions_member_fields_and_values() {
    let piece = runtime(
        "enum GlazeTechnique {\n  definition \"Techniques for glazing ceramics\"\n  value Celadon {\n    definition \"Technique that creates glaze in a pale green color\"\n  }\n  value Raku {\n    definition \"Technique that creates a crackled glaze\"\n  }\n}\nclass Piece {\n  attribute technique, GlazeTechnique {\n    definition { The glaze technique. }\n  }\n}\n",
    );
    let schema = json_value(&piece, Some("Piece"));
    assert_eq!(
        schema["$defs"]["Piece"]["properties"]["technique"],
        json!({"$ref": "#/$defs/GlazeTechnique", "description": "The glaze technique."})
    );
    let technique = &schema["$defs"]["GlazeTechnique"];
    assert_eq!(
        technique["description"],
        json!("Techniques for glazing ceramics")
    );
    assert_eq!(
        technique["properties"]["value"],
        json!({"type": ["string", "null"], "default": "Celadon", "enum": ["Celadon", "Raku"]})
    );
    assert_eq!(
        technique["properties"]["description"],
        json!({"type": ["string", "null"]})
    );

    let language = runtime(
        "enum Language {\n  member_fields {\n    abbreviation String\n  }\n  value English {\n    abbreviation = \"EN\"\n  }\n}\n",
    );
    let schema = json_value(&language, Some("Language"));
    let properties = &schema["$defs"]["Language"]["properties"];
    assert_eq!(properties["value"]["enum"], json!(["English"]));
    assert_eq!(
        properties["abbreviation"],
        json!({"type": ["string", "null"]})
    );
}

#[test]
fn unsupported_schema_constructs_refuse_by_name() {
    let table_enum = runtime(
        "enum TableEnum {\n  from_table \"Glaze\"\n  value A\n}\nclass Holder {\n  attribute value, TableEnum\n}\n",
    );
    let error = table_enum.to_json_schema().unwrap_err();
    assert_eq!(error.kind, LmlErrorKind::Validation);
    assert_eq!(error.code.as_deref(), Some(REFUSAL_ENUM_FROM_TABLE));

    let bad_default = runtime("class Bad {\n  attribute labels, String { default = [1, 2] }\n}\n");
    let error = bad_default.to_json_schema().unwrap_err();
    assert_eq!(error.kind, LmlErrorKind::Validation);
    assert_eq!(error.code.as_deref(), Some(REFUSAL_DEFAULT_VALUE));

    let bad_cardinality =
        runtime("class Bad {\n  attribute x { type String cardinality 1..two }\n}\n");
    let error = bad_cardinality.to_json_schema().unwrap_err();
    assert_eq!(error.kind, LmlErrorKind::Validation);
    assert_eq!(error.code.as_deref(), Some("contract/LML-C04"));
}
