//! Supplemental replay cases from the checked-in Ruby fixtures.
use super::*;

pub(super) fn packages(inventory: &Value) -> Vec<Package> {
    let choices: Value =
        serde_json::from_str(include_str!("../fixtures/model_choices.json")).unwrap();
    let kennel: Value = serde_json::from_str(include_str!(
        "../fixtures/ruby-polymorphic-kennel.bundle.json"
    ))
    .unwrap();
    let choice_cases = choices["cases"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| {
            json!({
                "id": row["id"], "model_id": row["model_id"], "feature_ids": ["choice"],
                "format": "json", "comparison": "data", "wire_profile": "ruby-native-v1",
                "input": row["input"].to_string(), "choice_validation": true,
                "expected_data": [row["expected"]["json_input"], row["expected"]["json_roundtrip"]],
                "expected_output": row["expected"]["json_wire"].to_string()
            })
        })
        .collect::<Vec<_>>();
    let model = "LmlImportFixtures::Kennel@default";
    let animals = json!([{"kind":"dog","name":"rex"},{"kind":"animal","name":"x"}]);
    let wire = json!({"animals":animals,"owner":"o"});
    let base = json!({"animals":[{"name":"n"}]});
    let kennel_cases = [
        ("tagged", wire.clone(), wire),
        (
            "base",
            base.clone(),
            json!({"animals":base["animals"],"owner":null}),
        ),
    ]
    .into_iter()
    .map(|(id, input, expected_data)| {
        json!({
            "id": id, "model_id": model, "feature_ids": ["polymorphism", "collections"],
            "format": "json", "comparison": "data", "wire_profile": "portable-exact-v1",
            "input": input.to_string(), "expected_data": expected_data,
            "expected_output": input.to_string(), "reread": true
        })
    })
    .collect::<Vec<_>>();
    let packages = vec![
        Package {
            name: "model-choices".into(),
            schema: choices["bundle"].clone(),
            index: json!({"cases":choice_cases}),
        },
        Package {
            name: "polymorphic-kennel".into(),
            schema: kennel,
            index: json!({"cases":kennel_cases}),
        },
        sorting_package(),
        register_package(),
        substitution_package(),
    ];
    for package in &packages {
        for case in package.index["cases"].as_array().unwrap() {
            for id in case["feature_ids"].as_array().unwrap() {
                assert!(
                    inventory["features"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|row| row["id"] == *id),
                    "unknown supplemental feature ID {id}"
                );
            }
        }
    }
    packages
}

fn sorting_package() -> Package {
    // Ruby custom_collection_spec.rb supplies the input and descending order
    // for a collection declared with ordered by: :id, order: :desc.
    let input = json!([
        {"id":"3", "name":"Item 3", "description":"Description 3"},
        {"id":"1", "name":"Item 1", "description":"Description 1"},
        {"id":"2", "name":"Item 2", "description":"Description 2"}
    ]);
    let sorted = json!([input[0], input[2], input[1]]);
    let expected = json!({"items":sorted, "plain":input});
    Package {
        name: "collection-sorting".into(),
        schema: serde_json::from_str(include_str!("../fixtures/collection_sorting.json")).unwrap(),
        index: json!({
            "source_revision": "93248625632808726fa4a55e2c6bf051cb467faa",
            "cases": [{
                "id": "descending-id",
                "model_id": "SortedItems@default",
                "feature_ids": ["collections.sorting"],
                "format": "json",
                "comparison": "data",
                "wire_profile": "ruby-native-v1",
                "input": json!({"items":input, "plain":input}).to_string(),
                "expected_data": expected,
                "expected_output": expected.to_string()
            }]
        }),
    }
}

pub(super) fn choice_arm(name: &str) -> String {
    format!(
        r#""json" => {{
        let codes = |wire: &str| match json_codecs::read_{name}_json_ruby(wire) {{
            Ok(value) => match value.validate() {{
                Ok(()) => json!([]),
                Err(error) => json!([error.reason]),
            }},
            Err(error) => {{
                assert_eq!(error.reason, lutaml_rs::contracts::ErrorReason::InvalidDocument);
                assert_eq!(error.detail.as_deref(), Some("required choice collection is empty"));
                json!(["eager_collection_count_out_of_range"])
            }}
        }};
        let mut model: models::{name} = serde_json::from_str(input).unwrap();
        model.apply_defaults().unwrap();
        let output = json_codecs::write_{name}_json_ruby(&model).unwrap();
        json!({{"data":[codes(input),codes(&output)],"output":output}})
    }},"#
    )
}

pub(super) fn ruby_method_collection(package: &Package, inventory: &Value) -> Value {
    use lutaml_rs::{
        contracts::ModelEmitter, generator::RustEmitter, lml, InputFormat, TypeBindings,
    };

    let model = "LmlPreservation::Bounded@default";
    let mut schema = model_schema(&package.schema, model);
    // The Ruby spec's collection defines must_have_author as executable validation.
    // Portable exporters refuse that class before a replay input can be produced.
    schema["models"][model]["attributes"][0]["collection"]["class"] =
        json!("PublicationCollection");
    let case = json!({
        "id": "ruby-method-class-binding",
        "model_id": model,
        "feature_ids": ["custom-collections"],
        "format": "json",
        "comparison": "data",
        "wire_profile": "portable-exact-v1",
        "expected_error": {"reason":"missing_type_binding","model_id":model,"attribute":"items"}
    });
    assert!(inventory["features"]
        .as_array()
        .unwrap()
        .iter()
        .any(|row| row["id"] == "custom-collections" && row["status"] == "ruby-host-only"));
    let bytes = serde_json::to_vec(&schema).unwrap();
    let snapshot = lml::load(&bytes, InputFormat::Json).unwrap();
    let actual =
        match RustEmitter.generate_models(&snapshot.bundle().unwrap(), &TypeBindings::new()) {
            Ok(_) => json!({}),
            Err(error) => {
                assert_eq!(error.attribute.as_deref(), Some("items"));
                json!({"error": error})
            }
        };
    case_result(package, &case, Some(&actual), None)
}

pub(super) fn supported_union(package: &Package, inventory: &Value) -> Value {
    use lutaml_rs::{
        contracts::ModelEmitter, generator::RustEmitter, lml, InputFormat, TypeBindings,
    };

    let id = "union";
    assert!(inventory["features"]
        .as_array()
        .unwrap()
        .iter()
        .any(|row| row["id"] == id));
    let model = "LmlPreservation::Bounded@default";
    let mut schema = model_schema(&package.schema, model);
    schema["models"][model]["attributes"][0]["type"] = json!({
        "kind": "union",
        "members": [
            {"kind": "builtin", "name": "integer"},
            {"kind": "builtin", "name": "string"}
        ]
    });
    let snapshot = lml::load(&serde_json::to_vec(&schema).unwrap(), InputFormat::Json).unwrap();
    let bundle = snapshot.bundle().unwrap();
    let generated = RustEmitter
        .generate_models(&bundle, &TypeBindings::new())
        .expect("union declaration generates static models");
    let models = &generated["models.rs"];
    assert!(models.contains("pub enum LmlPreservation_Bounded_items_Union"));
    assert!(models.contains("Case0(ExactInteger)"));
    assert!(models.contains("Case1(String)"));
    let data = json!({"generated": true, "union": "LmlPreservation_Bounded_items_Union"});
    let output = serde_json::to_string(&data).unwrap();
    let case = json!({
        "id": "general-union-declaration",
        "model_id": model,
        "feature_ids": [id],
        "format": "json",
        "comparison": "data",
        "wire_profile": "portable-exact-v1",
        "expected_data": data,
        "expected_output": output,
    });
    case_result(
        package,
        &case,
        Some(&json!({"data": data, "output": output})),
        None,
    )
}

pub(super) fn unsupported_sorting(package: &Package) -> Value {
    use lutaml_rs::{
        contracts::{ErrorReason, ModelEmitter},
        generator::RustEmitter,
        lml, InputFormat, TypeBindings,
    };

    let model = "LmlPreservation::Bounded@default";
    let mut schema = model_schema(&package.schema, model);
    // A Ruby class name alone carries no portable sort declaration.
    schema["models"][model]["attributes"][0]["collection"]["class"] =
        json!("CustomCollection::OrderedItemCollection");
    let bytes = serde_json::to_vec(&schema).unwrap();
    let snapshot = lml::load(&bytes, InputFormat::Json).unwrap();
    let error = RustEmitter
        .generate_models(&snapshot.bundle().unwrap(), &TypeBindings::new())
        .expect_err("a class name alone does not supply sort metadata");
    assert_eq!(error.reason, ErrorReason::MissingTypeBinding);
    let case = json!({
        "id": "declarative-collection-sorting", "model_id": model,
        "feature_ids": ["collections.sorting"], "format": "json",
        "comparison": "data", "wire_profile": "portable-exact-v1"
    });
    let mut result = case_result(package, &case, Some(&json!({"error":error})), None);
    result["detail"] = json!("missing_type_binding; class name has no portable sort declaration");
    result
}

/// Ruby-oracle fixtures for register selection and namespace resolution (#140),
/// produced from the pinned Ruby baseline's register_spec.rb /
/// namespace_versioning_spec.rb behavior.
fn register_package() -> Package {
    let schema =
        serde_json::from_str(include_str!("../fixtures/register_resolution.json")).unwrap();
    let ruby_commit = "e8da9859c01dfe0634dd925493380293795aa9e3";
    let xml_one = "<a:item xmlns:a=\"urn:one\">\n  <a:value>first</a:value>\n</a:item>";
    let xml_two = "<b:item xmlns:b=\"urn:two\">\n  <b:value>second</b:value>\n</b:item>";
    Package {
        name: "register-resolution".into(),
        schema,
        index: json!({
            "source_revision": ruby_commit,
            "cases": [
                {
                    "id": "register-one-json",
                    "model_id": "Envelope@one",
                    "feature_ids": ["register"],
                    "format": "json",
                    "comparison": "data",
                    "wire_profile": "ruby-native-v1",
                    "input": "{\"item\":{\"original\":\"first\"}}",
                    "expected_data": {"item": {"value": "first"}},
                    "expected_output": "{\"item\":{\"original\":\"first\"}}"
                },
                {
                    "id": "register-two-json",
                    "model_id": "Envelope@two",
                    "feature_ids": ["register"],
                    "format": "json",
                    "comparison": "data",
                    "wire_profile": "ruby-native-v1",
                    "input": "{\"item\":{\"second\":\"second\"}}",
                    "expected_data": {"item": {"value": "second"}},
                    "expected_output": "{\"item\":{\"second\":\"second\"}}"
                },
                {
                    "id": "namespace-one-xml",
                    "model_id": "Catalog::Item@one",
                    "feature_ids": ["namespace"],
                    "format": "xml",
                    "comparison": "xml_tree",
                    "wire_profile": "ruby-native-v1",
                    "input": xml_one,
                    "expected_data": {"value": "first"},
                    "expected_output": xml_one
                },
                {
                    "id": "namespace-two-xml",
                    "model_id": "Catalog::Item@two",
                    "feature_ids": ["namespace"],
                    "format": "xml",
                    "comparison": "xml_tree",
                    "wire_profile": "ruby-native-v1",
                    "input": xml_two,
                    "expected_data": {"value": "second"},
                    "expected_output": xml_two
                }
            ]
        }),
    }
}

/// Ruby-oracle fixture for register type substitution (#140): the Ruby
/// baseline resolves ContactInfo to EnhancedContactInfo and serializes the
/// substitute's isPrimary member.
fn substitution_package() -> Package {
    let schema = serde_json::from_str(include_str!("../fixtures/type_substitution.json")).unwrap();
    Package {
        name: "type-substitution".into(),
        schema,
        index: json!({
            "source_revision": "e8da9859c01dfe0634dd925493380293795aa9e3",
            "cases": [{
                "id": "substitution-json",
                "model_id": "Person@default",
                "feature_ids": ["type-substitution"],
                "format": "json",
                "comparison": "data",
                "wire_profile": "ruby-native-v1",
                "input": "{\"contactInfo\":{\"phoneNumber\":\"555-5678\",\"email\":\"jane@example.com\",\"isPrimary\":true}}",
                "expected_data": {"contact": {
                    "phone": "555-5678",
                    "email": "jane@example.com",
                    "preferred": true
                }},
                "expected_output": "{\"contactInfo\":{\"phoneNumber\":\"555-5678\",\"email\":\"jane@example.com\",\"isPrimary\":true}}"
            }]
        }),
    }
}
