#![cfg(feature = "generator")]

#[allow(dead_code)]
mod support;

use lutaml_rs::{lml, ErrorReason, InputFormat, TypeBindings};
use serde_json::{json, Value};

fn bundle() -> Value {
    let leaf = |name, register, key, uri| {
        json!({
            "lml": 2, "model": name, "register": register,
            "attributes": [{"name": "value", "type": {"kind": "builtin", "name": "string"}}],
            "mappings": {
                "json": {"rules": [{"key": [key], "to": "value"}]},
                "xml": {"root": {"element": "item"},
                        "namespace": {"mode": "uri", "uri": uri, "prefix": "v"},
                        "rules": [{"kind": "element", "name": ["value"], "to": "value",
                                   "namespace": {"mode": "inherit"}}]}
            }
        })
    };
    let root = |register, id| {
        json!({
            "lml": 2, "model": "Envelope", "register": register,
            "attributes": [{"name": "item", "type": {"kind": "model", "id": id}}],
            "mappings": {"json": {"rules": [{"key": ["item"], "to": "item"}]}}
        })
    };
    json!({
        "lml_bundle": 1, "roots": ["Envelope@one", "Envelope@two"],
        "capabilities": ["json", "xml"], "value_types": {},
        "models": {
            "Envelope@one": root("one", "Catalog::Item@one"),
            "Envelope@two": root("two", "Catalog::Item@two"),
            "Catalog::Item@one": leaf("Catalog::Item", "one", "original", "urn:original"),
            "Catalog::Item@two": leaf("Catalog::Item", "two", "second", "urn:second"),
            "Catalog::Replacement@one": leaf("Catalog::Replacement", "one", "replacement", "urn:replacement")
        },
        "type_substitutions": {"Catalog::Item@one": "Catalog::Replacement@one"}
    })
}

#[test]
fn generated_round_trips_use_the_selected_register_and_replacement_mapping() {
    let source = bundle();
    let bytes = serde_json::to_vec(&source).unwrap();
    let snapshot = lml::load(&bytes, InputFormat::Json).unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(snapshot.canonical_json()).unwrap(),
        source
    );
    assert_eq!(
        snapshot.verify_checksum(&lml::checksum(snapshot.tree()).unwrap()),
        Ok(())
    );

    let mut tail = String::from(
        r##"
#[test]
fn register_round_trips() {
    use json_codecs::*;
    let one = r#"{"item":{"replacement":"first"}}"#;
    let two = r#"{"item":{"second":"second"}}"#;
    let first = read_Envelope_one_json(one).unwrap();
    let second = read_Envelope_two_json(two).unwrap();
    assert_eq!(write_Envelope_one_json(&first).unwrap(), one);
    assert_eq!(write_Envelope_two_json(&second).unwrap(), two);
}
"##,
    );
    if cfg!(feature = "xml") {
        tail.push_str(
            r##"
#[test]
fn namespace_round_trip() {
    use xml_codecs::*;
    let xml = br#"<a:item xmlns:a="urn:second"><a:value>second</a:value></a:item>"#;
    let model = read_Catalog_Item_two_xml(xml).unwrap();
    assert_eq!(model.value, models::Presence::Value("second".into()));
    let output = write_Catalog_Item_two_xml(&model).unwrap();
    assert!(output.contains("urn:second"));
    assert_eq!(read_Catalog_Item_two_xml(output.as_bytes()).unwrap(), model);
    assert!(read_Catalog_Item_one_xml(xml).is_err());
}
"##,
        );
    }
    let features = if cfg!(feature = "xml") { "\"xml\"" } else { "" };
    support::run_consumer(
        "register-resolution-consumer",
        &bytes,
        &[],
        &tail,
        features,
        &TypeBindings::new(),
    );
}

#[test]
fn attribute_and_mapping_discriminators_resolve_the_same_case() {
    let mut source = bundle();
    let document = &mut source["models"]["Envelope@one"];
    let discriminator = json!({"attribute": "value", "cases": {"leaf": "Catalog::Item@one"}});
    document["attributes"][0]["discriminator"] = discriminator.clone();
    document["mappings"]["json"]["rules"][0]["discriminator"] = discriminator;
    let graph = lml::load_bundle(&serde_json::to_vec(&source).unwrap(), InputFormat::Json).unwrap();
    let document = &graph.models["Envelope@one"];
    let attribute = document.attributes[0].discriminator.as_ref().unwrap();
    let mapping = document.mappings.json.as_ref().unwrap().rules[0]
        .discriminator
        .as_ref()
        .unwrap();
    assert_eq!(attribute.cases["leaf"], "Catalog::Replacement@one");
    assert_eq!(mapping, attribute);
}

#[test]
fn rejects_invalid_substitutions_and_ruby_runtime_declarations() {
    for (key, value, reason, location) in [
        (
            "type_substitutions",
            json!({"Catalog::Item@one": "Missing@one"}),
            ErrorReason::DanglingReference,
            "/type_substitutions/Catalog::Item@one",
        ),
        (
            "type_substitutions",
            json!({"Catalog::Item@one": "Catalog::Item@two"}),
            ErrorReason::InvalidDocument,
            "/type_substitutions/Catalog::Item@one",
        ),
        (
            "type_substitutions",
            json!({"Catalog::Item@one": {"proc": "ruby"}}),
            ErrorReason::UnsupportedType,
            "/type_substitutions/Catalog::Item@one",
        ),
        (
            "runtime_register",
            json!({}),
            ErrorReason::UnsupportedMapping,
            "/runtime_register",
        ),
        (
            "namespace_binding",
            json!({}),
            ErrorReason::UnsupportedMapping,
            "/namespace_binding",
        ),
    ] {
        let mut source = bundle();
        source[key] = value;
        let error =
            lml::load(&serde_json::to_vec(&source).unwrap(), InputFormat::Json).unwrap_err();
        assert_eq!(error.reason, reason);
        assert_eq!(error.location, location);
    }
}

#[test]
fn ruby_substitution_fixture_selects_the_enhanced_contact_mapping() {
    // Expected output produced by Ruby lutaml v0.12.73
    // (spec/lutaml/model/register_key_value_spec.rb enhanced-contact case).
    let bundle = include_bytes!("fixtures/type_substitution.json");
    support::run_consumer(
        "type-substitution-consumer",
        bundle,
        &[],
        r##"
#[test]
fn ruby_oracle_substitution() {
    use json_codecs::*;
    let input = r#"{"contactInfo":{"phoneNumber":"555-5678","email":"jane@example.com","isPrimary":true}}"#;
    let model = read_Person_json_ruby(input).unwrap();
    let output = write_Person_json_ruby(&model).unwrap();
    assert_eq!(output, input);
    let model = read_Person_json(input).unwrap();
    assert_eq!(write_Person_json(&model).unwrap(), input);
}
"##,
        "",
        &TypeBindings::new(),
    );
}
