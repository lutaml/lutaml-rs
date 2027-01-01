//! Card 07 conformance: portable declaration import, materialization gates,
//! re-derivation, bindings refusals, hook slots, effective namespaces, facets
//! and runtime hydration/emission over the KV plan executor.

use lutaml_rs::contracts::*;
use lutaml_rs::portable::bindings::{HookDirection, SerializationHook};
use lutaml_rs::portable::{
    DefaultBindings, MaterializeOptions, PolymorphicBindings, PortableDeclaration, PortableRuntime,
    RuntimeDocument, WhiteSpace,
};
use serde_json::{json, Value};
use std::collections::BTreeMap;

const FIXTURES: &str = "tests/fixtures/portable";

fn fixture(name: &str) -> String {
    std::fs::read_to_string(format!("{FIXTURES}/{name}"))
        .unwrap_or_else(|e| panic!("cannot read fixture {name}: {e}"))
}

fn checksums() -> Value {
    serde_json::from_str(&fixture("checksums.json")).unwrap()
}

fn binding(ids: &[&str]) -> MaterializeOptions {
    let mut type_bindings = TypeBindings::new();
    for id in ids {
        type_bindings.insert(
            (*id).to_owned(),
            TypeBinding {
                rust_type: "String".into(),
                codec: None,
            },
        );
    }
    MaterializeOptions { type_bindings }
}

fn options_for(name: &str) -> MaterializeOptions {
    match name {
        "effective_namespace_bundle.json" => binding(&[
            "Lutaml::Xml::W3c::XmlIdType@default",
            "LmlEffectiveNamespaceFixtures::OtherNsType@default",
        ]),
        "default_bindings_bundle.json" => binding(&["LmlDefaultBindingFixtures::CodeType@default"]),
        "value_types_bundle.json" => binding(&[
            "LmlValueTypeExportFixtures::SlugType@default",
            "LmlValueTypeExportFixtures::CountType@default",
        ]),
        _ => MaterializeOptions::default(),
    }
}

fn load_fixture(name: &str) -> PortableDeclaration {
    PortableDeclaration::load_json(&fixture(name))
        .unwrap_or_else(|e| panic!("cannot load {name}: {e}"))
}

#[test]
fn ruby_export_fixtures_pin_ruby_checksums_and_verify_materialization() {
    let checksums = checksums();
    for name in [
        "effective_namespace_bundle.json",
        "serialization_hooks_bundle.json",
        "polymorphic_bound_bundle.json",
        "polymorphic_static_bundle.json",
        "default_bindings_bundle.json",
        "value_types_bundle.json",
        "custom_initialize_bundle.json",
        "custom_initialize_graph_bundle.json",
        "ruby_marker_bundle.json",
        "contract_bundle.json",
    ] {
        let declaration = load_fixture(name);
        assert_eq!(
            declaration.checksum(),
            checksums[name].as_str().unwrap(),
            "checksum of {name}"
        );
        let options = options_for(name);
        let materialized = declaration.materialize_with(&options).unwrap();
        assert!(!materialized.models.is_empty(), "{name} models");
        if name == "contract_bundle.json" {
            // The hand-authored contract bundle omits exporter-form fields
            // (required/collection/default...), exactly like Ruby's sparse
            // bundle: import succeeds, re-derivation refuses.
            let error = declaration.verify_materialization(&options).unwrap_err();
            assert_eq!(error.reason, ErrorReason::RoundTripMismatch, "{name}");
            continue;
        }
        let verified = declaration
            .verify_materialization(&options)
            .unwrap_or_else(|e| panic!("verify_materialization failed for {name}: {e}"));
        assert_eq!(verified.checksum, declaration.checksum(), "{name}");
        assert_eq!(verified.bundle, *declaration.bundle(), "{name}");
    }
}

#[test]
fn serializer_hooks_are_named_slots_that_fail_until_installed() {
    let declaration = load_fixture("serialization_hooks_bundle.json");
    let materialized = declaration.materialize().unwrap();
    let measure_id = "LmlSerializationHookFixtures::Measure@default";
    let plain_id = "LmlSerializationHookFixtures::Plain@default";
    let hooks = materialized.hooks(measure_id).unwrap();
    let expected = vec![
        SerializationHook {
            name: "category_from_kv".into(),
            direction: HookDirection::Read,
        },
        SerializationHook {
            name: "category_to_kv".into(),
            direction: HookDirection::Write,
        },
        SerializationHook {
            name: "note_from_kv".into(),
            direction: HookDirection::Read,
        },
        SerializationHook {
            name: "note_to_kv".into(),
            direction: HookDirection::Write,
        },
    ];
    assert_eq!(
        materialized.model(measure_id).unwrap().hooks.clone(),
        expected
    );
    assert!(materialized.model(plain_id).unwrap().hooks.is_empty());

    let mut registry = hooks.clone();
    for hook in &expected {
        let error = registry.custom_serialization(&hook.name).unwrap_err();
        assert_eq!(error.reason, ErrorReason::CustomSerialization);
        assert!(error.detail.as_deref().unwrap().contains(&hook.name));
        assert!(error.detail.as_deref().unwrap().contains("not implemented"));
        registry.install(&hook.name).unwrap();
        registry.custom_serialization(&hook.name).unwrap();
    }
    assert_eq!(
        registry.install("ghost").unwrap_err().reason,
        ErrorReason::CustomSerialization
    );
    assert_eq!(
        registry.install("__lml_absent_to_x").unwrap_err().reason,
        ErrorReason::CustomSerialization
    );
    // The generated codec path names the same slots (existing trait emitter).
    let json_codecs = lutaml_rs::codecs::RustJsonEmitter
        .generate_json_codecs(declaration.bundle(), &TypeBindings::new())
        .unwrap();
    let source = &json_codecs["json_codecs.rs"];
    for hook in &expected {
        assert!(source.contains(&hook.name), "codec declares {}", hook.name);
    }
    assert!(source.contains("pub trait LmlSerializationHookFixtures_MeasureHooks<S>"));
}

#[test]
fn runtime_refuses_hooked_models_with_custom_serialization() {
    let declaration = load_fixture("serialization_hooks_bundle.json");
    let runtime = PortableRuntime::new(declaration, MaterializeOptions::default()).unwrap();
    let error = runtime
        .round_trip_json(
            "LmlSerializationHookFixtures::Measure@default",
            r#"{"amount":1}"#,
        )
        .unwrap_err();
    assert_eq!(error.reason, ErrorReason::CustomSerialization);
    let detail = error.detail.unwrap();
    assert!(detail.contains("not implemented"), "{detail}");
    // A declaration with no hooks hydrates normally.
    let out = runtime
        .round_trip_json(
            "LmlSerializationHookFixtures::Plain@default",
            r#"{"name":"x"}"#,
        )
        .unwrap();
    assert_eq!(out, r#"{"name":"x"}"#);
}

#[test]
fn effective_xml_namespaces_match_the_serialized_namespaces() {
    let declaration = load_fixture("effective_namespace_bundle.json");
    let materialized = declaration
        .materialize_with(&options_for("effective_namespace_bundle.json"))
        .unwrap();
    let host = materialized
        .model("LmlEffectiveNamespaceFixtures::Host@default")
        .unwrap();
    let rules = host.effective_xml_namespaces();
    let by_name: BTreeMap<&str, _> = rules
        .iter()
        .map(|(name, _, resolved)| (name.as_str(), resolved))
        .collect();
    let uri = |name: &str| by_name[name].uri.as_deref();
    let mode = |name: &str| by_name[name].declared.clone();
    assert_eq!(uri("plain"), None);
    assert_eq!(mode("plain"), Namespace::Unqualified);
    assert_eq!(mode("forced"), Namespace::Inherit);
    assert_eq!(uri("forced"), Some("urn:lml:host"));
    assert_eq!(mode("optedOut"), Namespace::Unqualified);
    assert_eq!(uri("optedOut"), None);
    assert_eq!(mode("flat"), Namespace::Unqualified);
    assert_eq!(
        mode("typedElement"),
        Namespace::Uri {
            uri: "urn:lml:other".into(),
            prefix: Some("o".into()),
            schema_location: None,
            element_form_default: None,
            attribute_form_default: None,
        }
    );
    assert_eq!(
        mode("typedAttribute"),
        Namespace::Uri {
            uri: "urn:lml:other".into(),
            prefix: Some("o".into()),
            schema_location: None,
            element_form_default: None,
            attribute_form_default: None,
        }
    );
    assert_eq!(
        by_name["id"],
        &lutaml_rs::portable::EffectiveXmlNamespace {
            declared: Namespace::Uri {
                uri: "http://www.w3.org/XML/1998/namespace".into(),
                prefix: Some("xml".into()),
                schema_location: None,
                element_form_default: None,
                attribute_form_default: None,
            },
            uri: Some("http://www.w3.org/XML/1998/namespace".into()),
            prefix: Some("xml".into()),
        }
    );
    assert_eq!(mode("plainAttribute"), Namespace::Inherit);
    assert_eq!(uri("plainAttribute"), None);
    assert_eq!(mode("leaf"), Namespace::Inherit);

    let qualified = materialized
        .model("LmlEffectiveNamespaceFixtures::QualifiedHost@default")
        .unwrap();
    let rules: BTreeMap<String, _> = qualified
        .effective_xml_namespaces()
        .into_iter()
        .map(|(name, _, resolved)| (name, resolved))
        .collect();
    assert_eq!(rules["plain"].uri.as_deref(), Some("urn:lml:qualified"));
    assert_eq!(rules["plain"].declared, Namespace::Inherit);
    assert_eq!(rules["flat"].declared, Namespace::Unqualified);
    assert_eq!(rules["attr"].uri, None);
    assert_eq!(rules["attr"].declared, Namespace::Inherit);

    let attr_qualified = materialized
        .model("LmlEffectiveNamespaceFixtures::AttrQualifiedHost@default")
        .unwrap();
    let rules: BTreeMap<String, _> = attr_qualified
        .effective_xml_namespaces()
        .into_iter()
        .map(|(name, _, resolved)| (name, resolved))
        .collect();
    assert_eq!(rules["attr"].uri.as_deref(), Some("urn:lml:attrq"));

    let none = materialized
        .model("LmlEffectiveNamespaceFixtures::NoNamespace@default")
        .unwrap();
    assert!(none
        .effective_xml_namespaces()
        .iter()
        .all(|(_, _, resolved)| resolved.uri.is_none()));
}

#[test]
fn value_type_facets_parse_and_integer_bounds_are_accepted_like_ruby() {
    let declaration = load_fixture("value_types_bundle.json");
    let materialized = declaration
        .materialize_with(&options_for("value_types_bundle.json"))
        .unwrap();
    let slug = &materialized.value_types["LmlValueTypeExportFixtures::SlugType@default"];
    assert_eq!(slug.base, BuiltinType::String);
    assert_eq!(slug.facets.pattern.as_deref(), Some("[a-z]+"));
    assert_eq!(slug.facets.min_length, Some(1));
    let count = &materialized.value_types["LmlValueTypeExportFixtures::CountType@default"];
    assert_eq!(count.base, BuiltinType::Integer);
    assert_eq!(count.facets.min_inclusive.as_deref(), Some("0"));

    let account = materialized
        .model("LmlValueTypeExportFixtures::Account@default")
        .unwrap();
    let limit = account.attribute("limit").unwrap();
    assert!(
        matches!(&limit.resolved_type, lutaml_rs::portable::ResolvedType::Value { id, .. } if id.ends_with("CountType@default"))
    );
    assert_eq!(
        limit.facets.as_ref().unwrap().min_inclusive.as_deref(),
        Some("0")
    );
    assert_eq!(
        limit.default_value,
        Some(lutaml_rs::value::Value::Number("7".into()))
    );

    // Facet parsing itself accepts length, white_space, digit counts and bounds.
    let raw: BTreeMap<String, NeutralValue> = serde_json::from_value(json!({
        "length": 3,
        "pattern": "[a-z]+",
        "white_space": "collapse",
        "min_inclusive": "0",
        "max_inclusive": 10,
        "total_digits": 4,
        "fraction_digits": 2
    }))
    .unwrap();
    let facets = lutaml_rs::portable::PortableFacets::parse(&raw, "/value_types/T").unwrap();
    assert_eq!(facets.length, Some(3));
    assert_eq!(facets.max_inclusive.as_deref(), Some("10"));
    assert_eq!(facets.white_space, Some(WhiteSpace::Collapse));
    assert_eq!(facets.total_digits, Some(4));
    assert_eq!(facets.fraction_digits, Some(2));

    // Missing trusted type binding refuses by name, like Ruby.
    let error = declaration
        .materialize_with(&MaterializeOptions::default())
        .unwrap_err();
    assert_eq!(error.reason, ErrorReason::MissingTypeBinding);
    assert!(error.detail.unwrap().contains("SlugType"));
}

#[test]
fn custom_initialize_markers_are_parsed_and_verified() {
    let declaration = load_fixture("custom_initialize_graph_bundle.json");
    let materialized = declaration.materialize().unwrap();
    let marked: Vec<_> = materialized
        .models
        .values()
        .filter(|m| m.custom_initialize)
        .map(|m| m.name.as_str())
        .collect();
    assert!(marked.contains(&"LmlConstructionFixtures::Money"));
    assert!(marked.contains(&"LmlConstructionFixtures::Euro"));
    assert!(marked.contains(&"LmlConstructionFixtures::Ledger"));
    assert!(!marked.contains(&"LmlConstructionFixtures::Plain"));
    // The Holder graph only reaches Money and Plain: the marker is per model.
    let holder = load_fixture("custom_initialize_bundle.json")
        .materialize()
        .unwrap();
    let marked: Vec<_> = holder
        .models
        .values()
        .filter(|m| m.custom_initialize)
        .map(|m| m.name.as_str())
        .collect();
    assert_eq!(marked, vec!["LmlConstructionFixtures::Money"]);

    // The committed Ruby fixture carries the same checksum the TS loader pinned.
    let ruby = load_fixture("ruby_marker_bundle.json");
    assert_eq!(
        ruby.checksum(),
        "sha256:20f766db12df617da2b7b5d621d771e7bb959b21052f44858591459d2195d188"
    );
    let verified = ruby
        .verify_materialization(&MaterializeOptions::default())
        .unwrap();
    assert_eq!(verified.checksum, ruby.checksum());
}

#[test]
fn sparse_declaration_imports_but_fails_the_rederivation_gate() {
    let sparse = json!({"lml_bundle":1,"roots":["Shop::Order@default"],"models":{
      "Shop::Order@default":{"lml":2,"model":"Shop::Order","register":"default","attributes":[
        {"name":"id","type":{"kind":"builtin","name":"string"},"required":true},
        {"name":"lines","type":{"kind":"model","id":"Shop::Line@default"},"collection":{"min":0,"max":null}}
      ]},
      "Shop::Line@default":{"lml":2,"model":"Shop::Line","register":"default","attributes":[
        {"name":"sku","type":{"kind":"builtin","name":"string"}}
      ]}
    },"value_types":{},"capabilities":[]});
    let text = serde_json::to_string(&sparse).unwrap();
    let declaration = PortableDeclaration::load_json(&text).unwrap();
    let materialized = declaration.materialize().unwrap();
    assert_eq!(materialized.models.len(), 2);
    let error = declaration
        .verify_materialization(&MaterializeOptions::default())
        .unwrap_err();
    assert_eq!(error.reason, ErrorReason::RoundTripMismatch);
    let detail = error.detail.unwrap();
    assert!(detail.contains("does not re-derive"), "{detail}");
    assert!(detail.contains(" vs sha256:"), "{detail}");
}

#[test]
fn single_v2_model_document_loads_as_a_one_model_bundle() {
    let declaration = load_fixture("contract_v2_node.json");
    assert_eq!(declaration.bundle().roots, vec!["Example::Node@default"]);
    assert_eq!(declaration.bundle().capabilities, vec!["xml"]);
    let materialized = declaration.materialize().unwrap();
    assert_eq!(materialized.models.len(), 1);
    assert_eq!(
        declaration.bundle().models["Example::Node@default"].model,
        "Example::Node"
    );
}

// ---------------------------------------------------------------------------
// Binding tables: Ruby-mirrored refusals and dynamic polymorphic binding
// ---------------------------------------------------------------------------

fn refusal<T>(result: Result<T, Box<ContractError>>) -> Box<ContractError> {
    match result {
        Ok(_) => panic!("expected a refusal, got success"),
        Err(error) => error,
    }
}

#[test]
fn malformed_default_binding_tables_are_refused_by_name() {
    // A non-object table.
    let error = refusal(DefaultBindings::from_json(r#"["x"]"#));
    assert_eq!(error.reason, ErrorReason::InvalidDocument);
    assert!(error
        .detail
        .unwrap()
        .contains("default bindings must be a Hash"));

    // A malformed model ID.
    let error = refusal(DefaultBindings::from_json(r#"{"not-an-id":{"lang":"en"}}"#));
    assert_eq!(error.reason, ErrorReason::InvalidDocument);
    assert!(error.detail.unwrap().contains("must be Name@register"));

    // Empty / non-object attribute tables.
    for table in [r#"{"M@default":{}}"#, r#"{"M@default":"en"}"#] {
        let error = refusal(DefaultBindings::from_json(table));
        assert_eq!(error.reason, ErrorReason::InvalidDocument);
        assert!(error
            .detail
            .unwrap()
            .contains("must be a non-empty Hash of attribute => constant"));
    }

    // Duplicate JSON keys (attribute and model) are refused by the JSON gate.
    for table in [
        r#"{"M@default":{"lang":"en","lang":"fr"}}"#,
        r#"{"M@default":{"lang":"en"},"M@default":{"lang":"fr"}}"#,
    ] {
        let error = refusal(DefaultBindings::from_json(table));
        assert_eq!(error.reason, ErrorReason::InvalidDocument);
        assert!(error.detail.unwrap().contains("duplicate object key"));
    }

    // The Ruby constant table (including a float and false/null/[]) parses.
    let table = DefaultBindings::from_json(&fixture("default_bindings_table.json")).unwrap();
    assert!(!table.is_empty());
    assert!(table.key("LmlDefaultBindingFixtures::Subject@default", "ratio"));
}

#[test]
fn default_binding_refusals_mirror_ruby_for_portable_declarations() {
    let declaration = load_fixture("default_bindings_bundle.json");
    let options = options_for("default_bindings_bundle.json");
    let defaults = DefaultBindings::from_json(&fixture("default_bindings_table.json")).unwrap();

    // Matched bindings target declared constant defaults in a portable form.
    let error = refusal(PortableDeclaration::load_with_bindings(
        fixture("default_bindings_bundle.json").as_bytes(),
        InputFormat::Json,
        &defaults,
        &PolymorphicBindings::new(),
    ));
    assert_eq!(error.reason, ErrorReason::InvalidDocument);
    let detail = error.detail.unwrap();
    assert!(detail.contains("declared constant default"), "{detail}");
    assert_eq!(
        error.model_id.as_deref(),
        Some("LmlDefaultBindingFixtures::Subject@default")
    );

    // An attribute with no default gets the other named refusal.
    let empty_default = DefaultBindings::from_json(
        r#"{"LmlDefaultBindingFixtures::Subject@default":{"bare":"x"}}"#,
    )
    .unwrap();
    let error = refusal(PortableDeclaration::load_with_bindings(
        fixture("default_bindings_bundle.json").as_bytes(),
        InputFormat::Json,
        &empty_default,
        &PolymorphicBindings::new(),
    ));
    assert_eq!(error.reason, ErrorReason::InvalidDocument);
    assert!(error
        .detail
        .unwrap()
        .contains("targets an attribute with no default"));

    // Unknown attribute and unknown model bindings are refused as unused by name.
    for table in [
        r#"{"LmlDefaultBindingFixtures::Subject@default":{"ghost":1}}"#,
        r#"{"Nope@default":{"x":1}}"#,
    ] {
        let unused = DefaultBindings::from_json(table).unwrap();
        let error = refusal(PortableDeclaration::load_with_bindings(
            fixture("default_bindings_bundle.json").as_bytes(),
            InputFormat::Json,
            &unused,
            &PolymorphicBindings::new(),
        ));
        assert_eq!(error.reason, ErrorReason::InvalidDocument);
        let detail = error.detail.unwrap();
        assert!(
            detail.contains("matched no Proc or delegated default"),
            "{detail}"
        );
        assert!(detail.contains("ghost") || detail.contains("x"), "{detail}");
    }

    // Materialization and verification still pass without bindings once the
    // trusted value-type binding is supplied.
    let verified = declaration.verify_materialization(&options).unwrap();
    assert_eq!(verified.checksum, declaration.checksum());
}

fn dynamic_binding_table() -> String {
    json!({
        "LmlSerializationHookFixtures::DynamicHolder@default": {
            "json": {"shape": {"circle": "LmlSerializationHookFixtures::Circle", "square": "LmlSerializationHookFixtures::Square"}},
            "yaml": {"shape": {"circle": "LmlSerializationHookFixtures::Circle", "square": "LmlSerializationHookFixtures::Square"}},
            "toml": {"shape": {"circle": "LmlSerializationHookFixtures::Circle", "square": "LmlSerializationHookFixtures::Square"}}
        }
    })
    .to_string()
}

#[test]
fn polymorphic_bindings_fill_dynamic_maps_and_refuse_static_maps() {
    let unbound = fixture("polymorphic_dynamic_unbound.json");
    let bindings = PolymorphicBindings::from_json(&dynamic_binding_table()).unwrap();

    // Without a binding the dynamic map is refused by name.
    let error = refusal(PortableDeclaration::load_with_bindings(
        unbound.as_bytes(),
        InputFormat::Json,
        &DefaultBindings::new(),
        &PolymorphicBindings::new(),
    ));
    assert_eq!(error.reason, ErrorReason::UnsupportedMapping);
    let detail = error.detail.unwrap();
    assert!(detail.contains("dynamic"), "{detail}");
    assert!(detail.contains("polymorphic_bindings"), "{detail}");
    assert!(detail.contains("shape"), "{detail}");

    // A finite binding fills the cases; the re-derived bundle equals the
    // Ruby-exported bound bundle canonical bytes and checksum.
    let filled = PortableDeclaration::load_with_bindings(
        unbound.as_bytes(),
        InputFormat::Json,
        &DefaultBindings::new(),
        &bindings,
    )
    .unwrap();
    let bound = load_fixture("polymorphic_bound_bundle.json");
    assert_eq!(filled.checksum(), bound.checksum());
    assert_eq!(filled.materialize().unwrap(), bound.materialize().unwrap());
    let filled_materialized = filled.materialize().unwrap();
    let holder = filled_materialized
        .model("LmlSerializationHookFixtures::DynamicHolder@default")
        .unwrap();
    assert_eq!(
        holder
            .discriminators
            .iter()
            .find(|(format, _, _)| format == "json")
            .unwrap()
            .2,
        Discriminator {
            attribute: "__kind".into(),
            cases: BTreeMap::from([
                (
                    "circle".into(),
                    "LmlSerializationHookFixtures::Circle@default".into()
                ),
                (
                    "square".into(),
                    "LmlSerializationHookFixtures::Square@default".into()
                ),
            ]),
            strict: false,
        }
    );

    // A binding for a format whose dynamic map is left unbound names that format.
    let only_json = json!({
        "LmlSerializationHookFixtures::DynamicHolder@default": {
            "json": {"shape": {"circle": "LmlSerializationHookFixtures::Circle", "square": "LmlSerializationHookFixtures::Square"}}
        }
    })
    .to_string();
    let partial = PolymorphicBindings::from_json(&only_json).unwrap();
    let error = refusal(PortableDeclaration::load_with_bindings(
        unbound.as_bytes(),
        InputFormat::Json,
        &DefaultBindings::new(),
        &partial,
    ));
    assert_eq!(error.reason, ErrorReason::UnsupportedMapping);
    assert!(error.detail.unwrap().contains("yaml"));

    // Static class maps reject any binding targeting them.
    let static_bundle = fixture("polymorphic_static_bundle.json");
    let static_table = json!({
        "LmlSerializationHookFixtures::StaticHolder@default": {
            "json": {"shape": {"circle": "LmlSerializationHookFixtures::Circle"}},
            "yaml": {"shape": {"circle": "LmlSerializationHookFixtures::Circle"}},
            "toml": {"shape": {"circle": "LmlSerializationHookFixtures::Circle"}}
        }
    })
    .to_string();
    let static_bindings = PolymorphicBindings::from_json(&static_table).unwrap();
    let error = refusal(PortableDeclaration::load_with_bindings(
        static_bundle.as_bytes(),
        InputFormat::Json,
        &DefaultBindings::new(),
        &static_bindings,
    ));
    assert_eq!(error.reason, ErrorReason::InvalidDocument);
    let detail = error.detail.unwrap();
    assert!(detail.contains("static class map"), "{detail}");

    // Unused bindings (unknown model or rule) are refused by name once every
    // dynamic map of the declaration is bound.
    let bound_bundle = fixture("polymorphic_bound_bundle.json");
    let unused = PolymorphicBindings::from_json(
        &json!({"Nope@default": {"json": {"shape": {"circle": "C"}}}}).to_string(),
    )
    .unwrap();
    let error = refusal(PortableDeclaration::load_with_bindings(
        bound_bundle.as_bytes(),
        InputFormat::Json,
        &DefaultBindings::new(),
        &unused,
    ));
    assert_eq!(error.reason, ErrorReason::InvalidDocument);
    assert!(error
        .detail
        .unwrap()
        .contains("matched no dynamic class map"));

    // A bound target that names no model in the declaration is dangling.
    let broken_table = json!({
        "LmlSerializationHookFixtures::DynamicHolder@default": {
            "json": {"shape": {"c": "Nope::Missing"}},
            "yaml": {"shape": {"circle": "LmlSerializationHookFixtures::Circle"}},
            "toml": {"shape": {"circle": "LmlSerializationHookFixtures::Circle"}}
        }
    })
    .to_string();
    let broken = PolymorphicBindings::from_json(&broken_table).unwrap();
    let error = refusal(PortableDeclaration::load_with_bindings(
        unbound.as_bytes(),
        InputFormat::Json,
        &DefaultBindings::new(),
        &broken,
    ));
    assert_eq!(error.reason, ErrorReason::DanglingReference);
    assert!(error.detail.unwrap().contains("Nope::Missing@default"));
}

#[test]
fn malformed_polymorphic_binding_tables_are_refused() {
    for table in [
        r#"{"bad":{}}"#,
        r#"{"M@default":{}}"#,
        r#"{"M@default":{"json":{}}}"#,
        r#"{"M@default":{"json":{"shape":{}}}}"#,
        r#"{"M@default":{"json":{"shape":{"":"C"}}}}"#,
        r#"{"M@default":{"json":{"shape":{"c":5}}}}"#,
    ] {
        let error = refusal(PolymorphicBindings::from_json(table));
        assert_eq!(error.reason, ErrorReason::InvalidDocument, "{table}");
    }
}

// ---------------------------------------------------------------------------
// Runtime hydration and emission over the KV plan executor
// ---------------------------------------------------------------------------

#[test]
fn ruby_portable_interop_outputs_round_trip_byte_identically() {
    let fixture: Value =
        serde_json::from_str(include_str!("fixtures/ruby_portable_interop.json")).unwrap();
    let bundle = serde_json::to_string(&fixture["bundle"]).unwrap();
    let declaration = PortableDeclaration::load_json(&bundle).unwrap();
    let runtime = PortableRuntime::new(declaration, MaterializeOptions::default()).unwrap();
    let outputs: Vec<&str> = fixture["outputs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|value| value.as_str().unwrap())
        .collect();
    assert_eq!(outputs.len(), 3);
    for output in outputs {
        let hydrated = runtime
            .hydrate_json("Interop::Rec@default", output)
            .unwrap_or_else(|e| panic!("hydrate failed: {e}"));
        assert_eq!(hydrated.root_node().model, "Interop::Rec");
        let emitted = runtime.emit_json(&hydrated).unwrap();
        assert_eq!(emitted, output);
        assert_eq!(
            runtime
                .round_trip_json("Interop::Rec@default", output)
                .unwrap(),
            output
        );
        // The hydrated document crosses a JSON boundary losslessly.
        let dto = RuntimeDocument::to_json(&hydrated).unwrap();
        let decoded = RuntimeDocument::from_json(&dto).unwrap();
        assert_eq!(decoded, hydrated);
        assert_eq!(runtime.emit_json(&decoded).unwrap(), output);
    }
}

#[test]
fn kennel_polymorphism_hydrates_bound_cases_and_emits_identically() {
    let bundle = include_str!("fixtures/ruby-polymorphic-kennel.bundle.json");
    let declaration = PortableDeclaration::load_json(bundle).unwrap();
    let runtime = PortableRuntime::new(declaration, MaterializeOptions::default()).unwrap();
    let samples: Value = serde_json::from_str(&fixture("runtime_samples.json")).unwrap();
    let input = samples["kennel"]["input"].as_str().unwrap();
    let expected = samples["kennel"]["expected"].as_str().unwrap();

    let hydrated = runtime
        .hydrate_json("LmlImportFixtures::Kennel@default", input)
        .unwrap();
    let animals = hydrated
        .root_node()
        .value("animals")
        .and_then(lutaml_rs::executor::HydratedValue::as_array)
        .unwrap();
    let animal_nodes: Vec<usize> = animals
        .iter()
        .map(|value| value.as_model().unwrap())
        .collect();
    assert_eq!(
        hydrated.node(animal_nodes[0]).model,
        "LmlImportFixtures::Dog"
    );
    assert_eq!(
        hydrated.node(animal_nodes[1]).model,
        "LmlImportFixtures::Animal"
    );
    assert_eq!(
        hydrated
            .node(animal_nodes[0])
            .value("name")
            .and_then(|v| v.as_text()),
        Some("Rex")
    );

    assert_eq!(runtime.emit_json(&hydrated).unwrap(), expected);
    assert_eq!(
        runtime
            .round_trip_json("LmlImportFixtures::Kennel@default", input)
            .unwrap(),
        expected
    );
}

#[test]
fn default_bindings_constants_hydrate_and_preserve_presence() {
    let declaration = load_fixture("default_bindings_bundle.json");
    let options = options_for("default_bindings_bundle.json");
    let runtime = PortableRuntime::new(declaration, options)
        .unwrap()
        .with_custom_cast(
            "LmlDefaultBindingFixtures::CodeType@default",
            |value| match value {
                lutaml_rs::value::Value::String(text) => {
                    Ok(lutaml_rs::executor::HydratedValue::Scalar(
                        lutaml_rs::executor::ScalarValue::Text {
                            builtin: BuiltinType::String,
                            value: text.clone(),
                        },
                    ))
                }
                _ => Err(lutaml_rs::executor::ExecutionError::CustomType {
                    type_id: "LmlDefaultBindingFixtures::CodeType@default".into(),
                    detail: "expected a string".into(),
                }),
            },
        );
    let samples: Value = serde_json::from_str(&fixture("runtime_samples.json")).unwrap();
    let input = samples["subject"]["input"].as_str().unwrap();
    let hydrated = runtime
        .hydrate_json("LmlDefaultBindingFixtures::Subject@default", input)
        .unwrap();
    let root = hydrated.root_node();
    assert_eq!(root.value("lang").and_then(|v| v.as_text()), Some("en"));
    assert_eq!(root.value("flag").and_then(|v| v.as_boolean()), Some(false));
    assert!(root.field("note").unwrap().is_null());
    assert_eq!(root.value("tags").and_then(|v| v.as_array()), Some(&[][..]));
    assert_eq!(root.value("ratio").and_then(|v| v.as_text()), Some("0.25"));
    assert_eq!(root.value("code").and_then(|v| v.as_text()), Some("abc"));
    assert!(root.field("bare").unwrap().is_absent());
    // Emit keeps the explicit values; declaration-absent members stay absent,
    // and the declared `render.empty: omit` policy omits the default empty
    // collection like Ruby's `render_empty: false`.
    let emitted = runtime.emit_json(&hydrated).unwrap();
    let emitted: Value = serde_json::from_str(&emitted).unwrap();
    assert_eq!(emitted["lang"], "en");
    assert_eq!(emitted["flag"], false);
    assert!(emitted.get("note").is_none());
    assert!(emitted.get("tags").is_none());
    assert_eq!(emitted["ratio"], "0.25");
    assert_eq!(emitted["code"], "abc");
    assert_eq!(emitted["fixed"], "kept");
    assert!(emitted.get("bare").is_none());
}

#[test]
fn canonical_json_and_sha256_match_the_parsanol_jcs_contract() {
    let value: Value = serde_json::from_str(
        r#"{"settings":[{"value":"x","key":"name"},{"key":"debug","value":"true"}],"sections":[{"name":"core"},{"name":"extra"}]}"#,
    )
    .unwrap();
    assert_eq!(
        lutaml_rs::portable::jcs_canonical_json(&value).unwrap(),
        r#"{"sections":[{"name":"core"},{"name":"extra"}],"settings":[{"key":"name","value":"x"},{"key":"debug","value":"true"}]}"#
    );
    assert_eq!(
        lutaml_rs::portable::jcs_canonical_sha256(&value).unwrap(),
        "1ae756ad64921bd8b26a7dbaa237bae4c8a6329b02bb6f86334830f90006b307"
    );
    // UTF-16 code-unit key order and ECMAScript number spelling.
    let utf16: Value = serde_json::from_str("{\"\\uE000\":2,\"\\ud800\\udc00\":1}").unwrap();
    assert_eq!(
        lutaml_rs::portable::jcs_canonical_json(&utf16).unwrap(),
        "{\"\u{10000}\":1,\"\u{E000}\":2}"
    );
    let numbers: Value = serde_json::from_str(r#"[1e20,1e21,-0.0,1e-7,100.0]"#).unwrap();
    assert_eq!(
        lutaml_rs::portable::jcs_canonical_json(&numbers).unwrap(),
        r#"[100000000000000000000,1e+21,0,1e-7,100]"#
    );
}

#[test]
fn lml_and_portable_generation_paths_produce_identical_rust_consumers() {
    // Same declaration, two entry paths: the LML loader and the portable
    // importer. The generated Rust models and JSON codecs must be identical.
    let text = fixture("value_types_bundle.json");
    let declaration = PortableDeclaration::load_json(&text).unwrap();
    let lml_bundle = lutaml_rs::lml::load_bundle(text.as_bytes(), InputFormat::Json).unwrap();
    let bindings = options_for("value_types_bundle.json").type_bindings;
    let via_portable = declaration.generate_models(&bindings).unwrap();
    let via_lml = lutaml_rs::generator::RustEmitter
        .generate_models(&lml_bundle, &bindings)
        .unwrap();
    assert_eq!(via_portable, via_lml);
    let portable_json = declaration.generate_json_codecs(&bindings).unwrap();
    let lml_json = lutaml_rs::codecs::RustJsonEmitter
        .generate_json_codecs(&lml_bundle, &bindings)
        .unwrap();
    assert_eq!(portable_json, lml_json);
    assert!(via_portable["models.rs"].contains("pub struct LmlValueTypeExportFixtures_Account"));
    assert!(
        portable_json["json_codecs.rs"].contains("fn read_LmlValueTypeExportFixtures_Account_json")
    );
}

// ---------------------------------------------------------------------------
// Issue #58 residual semantics: render_empty, keyed mappings, facets, hooks
// ---------------------------------------------------------------------------

use lutaml_rs::plan::{ChildMapPath, KvRow, PlanFormat, PlanGraph, Refusal, RenderNil};

fn render_bundle() -> String {
    json!({
        "lml_bundle": 1,
        "roots": ["Render::Doc@default"],
        "models": {
            "Render::Doc@default": {
                "lml": 2,
                "model": "Render::Doc",
                "register": "default",
                "attributes": [
                    {"name": "nil_mode", "type": {"kind": "builtin", "name": "string"}},
                    {"name": "empty_mode", "type": {"kind": "builtin", "name": "string"}},
                    {"name": "omit_mode", "type": {"kind": "builtin", "name": "string"}},
                    {"name": "true_mode", "type": {"kind": "builtin", "name": "string"}},
                    {"name": "items", "type": {"kind": "builtin", "name": "string"},
                     "collection": {"min": 0, "max": null}},
                    {"name": "dropped", "type": {"kind": "builtin", "name": "string"},
                     "collection": {"min": 0, "max": null}}
                ],
                "mappings": {"json": {"rules": [
                    {"key": ["nil_mode"], "to": "nil_mode",
                     "render": {"nil": "omit", "empty": "as_nil", "default": false}},
                    {"key": ["empty_mode"], "to": "empty_mode",
                     "render": {"nil": "omit", "empty": "as_empty", "default": false}},
                    {"key": ["omit_mode"], "to": "omit_mode",
                     "render": {"nil": "omit", "empty": "omit", "default": false}},
                    {"key": ["true_mode"], "to": "true_mode",
                     "render": {"nil": "omit", "empty": true, "default": false}},
                    {"key": ["items"], "to": "items",
                     "render": {"nil": "as_empty", "empty": "as_empty", "default": false}},
                    {"key": ["dropped"], "to": "dropped",
                     "render": {"nil": "omit", "empty": "omit", "default": false}}
                ]}}
            }
        },
        "value_types": {},
        "capabilities": ["json"]
    })
    .to_string()
}

#[test]
fn render_empty_policy_is_compiled_and_applied() {
    let declaration = PortableDeclaration::load_json(&render_bundle()).unwrap();
    let graph = declaration.plan_graph(PlanFormat::Json).unwrap();
    let plan = graph.plan("Render::Doc@default").unwrap();
    let rows = plan.kv_rows().unwrap();
    let policies: Vec<RenderNil> = rows.iter().map(KvRow::render_empty).collect();
    assert_eq!(
        policies,
        vec![
            RenderNil::AsNil,
            RenderNil::AsEmpty,
            RenderNil::Omit,
            RenderNil::AsEmpty,
            RenderNil::AsEmpty,
            RenderNil::Omit,
        ]
    );
    // The plan wire carries and round-trips the policy.
    let wire = graph.to_json().unwrap();
    assert!(wire.contains("render_empty"));
    let reloaded = PlanGraph::from_json(&wire).unwrap();
    assert_eq!(
        reloaded
            .plan("Render::Doc@default")
            .unwrap()
            .kv_rows()
            .unwrap()
            .iter()
            .map(KvRow::render_empty)
            .collect::<Vec<_>>(),
        policies
    );

    let runtime = PortableRuntime::new(declaration, MaterializeOptions::default()).unwrap();
    let output = runtime
        .round_trip_json(
            "Render::Doc@default",
            r#"{"nil_mode":"","empty_mode":"","omit_mode":"","true_mode":"","items":[],"dropped":[]}"#,
        )
        .unwrap();
    let output: Value = serde_json::from_str(&output).unwrap();
    assert_eq!(output["nil_mode"], Value::Null);
    assert_eq!(output["empty_mode"], "");
    assert!(output.get("omit_mode").is_none(), "{output}");
    assert_eq!(output["true_mode"], "");
    assert_eq!(output["items"], json!([]));
    assert!(output.get("dropped").is_none(), "{output}");

    // Non-empty values are untouched by every empty policy.
    let output = runtime
        .round_trip_json(
            "Render::Doc@default",
            r#"{"nil_mode":"n","empty_mode":"e","omit_mode":"o","true_mode":"t","items":["x"],"dropped":["y"]}"#,
        )
        .unwrap();
    let output: Value = serde_json::from_str(&output).unwrap();
    assert_eq!(output["nil_mode"], "n");
    assert_eq!(output["empty_mode"], "e");
    assert_eq!(output["omit_mode"], "o");
    assert_eq!(output["true_mode"], "t");
    assert_eq!(output["items"], json!(["x"]));
    assert_eq!(output["dropped"], json!(["y"]));
}

fn keyed_bundle() -> String {
    let render = json!({"nil": "omit", "empty": "omit", "default": false});
    json!({
        "lml_bundle": 1,
        "roots": [
            "Keyed::KeyedOnly@default",
            "Keyed::MappingChild@default",
            "Keyed::MappingRoot@default",
            "Keyed::Parent@default",
            "Keyed::Root@default"
        ],
        "models": {
            "Keyed::Child@default": {
                "lml": 2, "model": "Keyed::Child", "register": "default",
                "attributes": [
                    {"name": "id", "type": {"kind": "builtin", "name": "string"}},
                    {"name": "name", "type": {"kind": "builtin", "name": "string"}}
                ],
                "mappings": {"json": {"rules": [
                    {"key": ["id"], "to": "id", "render": render},
                    {"key": ["name"], "to": "name", "render": render}
                ]}}
            },
            "Keyed::Parent@default": {
                "lml": 2, "model": "Keyed::Parent", "register": "default",
                "attributes": [
                    {"name": "entries", "type": {"kind": "model", "id": "Keyed::Child@default"},
                     "collection": {"min": 0, "max": null}}
                ],
                "mappings": {"json": {"rules": [
                    {"key": ["entries"], "to": "entries",
                     "child_mappings": {"id": "key", "name": "name"}, "render": render}
                ]}}
            },
            "Keyed::KeyedOnly@default": {
                "lml": 2, "model": "Keyed::KeyedOnly", "register": "default",
                "attributes": [
                    {"name": "entries", "type": {"kind": "model", "id": "Keyed::Child@default"},
                     "collection": {"min": 0, "max": null}}
                ],
                "mappings": {"json": {"rules": [
                    {"key": ["entries"], "to": "entries",
                     "child_mappings": {"id": "key"}, "render": render}
                ]}}
            },
            "Keyed::MappingChild@default": {
                "lml": 2, "model": "Keyed::MappingChild", "register": "default",
                "attributes": [
                    {"name": "entries", "type": {"kind": "model", "id": "Keyed::Child@default"},
                     "collection": {"min": 0, "max": null}}
                ],
                "mappings": {"json": {
                    "rules": [{"key": ["entries"], "to": "entries", "render": render}],
                    "child_mappings": {"id": "key", "name": "name"}
                }}
            },
            "Keyed::MappingRoot@default": {
                "lml": 2, "model": "Keyed::MappingRoot", "register": "default",
                "attributes": [
                    {"name": "entries", "type": {"kind": "model", "id": "Keyed::Child@default"},
                     "collection": {"min": 0, "max": null}}
                ],
                "mappings": {"json": {
                    "rules": [{"key": ["entries"], "to": "entries", "render": render}],
                    "root_mappings": {"id": "key", "name": "name"}
                }}
            },
            "Keyed::Root@default": {
                "lml": 2, "model": "Keyed::Root", "register": "default",
                "attributes": [
                    {"name": "entries", "type": {"kind": "model", "id": "Keyed::Child@default"},
                     "collection": {"min": 0, "max": null}}
                ],
                "mappings": {"json": {"rules": [
                    {"key": ["root_mapping"], "to": "entries",
                     "root_mappings": {"id": "key", "name": "name"}, "render": render}
                ]}}
            }
        },
        "value_types": {},
        "capabilities": ["json"]
    })
    .to_string()
}

#[test]
fn keyed_child_and_root_mappings_compile_and_round_trip() {
    let declaration = PortableDeclaration::load_json(&keyed_bundle()).unwrap();
    let runtime = PortableRuntime::new(declaration, MaterializeOptions::default()).unwrap();
    let graph = runtime.graph(PlanFormat::Json).unwrap();

    match &graph
        .plan("Keyed::Parent@default")
        .unwrap()
        .kv_rows()
        .unwrap()[0]
    {
        KvRow::ChildMap {
            child_mappings,
            wire_names,
            keys_only,
            root,
            plan,
            collection,
            ..
        } => {
            assert_eq!(child_mappings["id"], ChildMapPath::Key);
            assert_eq!(child_mappings["name"], ChildMapPath::from_slice(&["name"]));
            assert_eq!(wire_names["name"], "name");
            assert!(!*keys_only);
            assert!(!*root);
            assert_eq!(plan.as_deref(), Some("Keyed::Child@default"));
            assert!(*collection);
        }
        other => panic!("expected child_map row, got {other:?}"),
    }

    let child_input = r#"{"entries":{"a":{"name":"x"},"b":{"name":"y"}}}"#;
    assert_eq!(
        runtime
            .round_trip_json("Keyed::Parent@default", child_input)
            .unwrap(),
        child_input
    );
    assert_eq!(
        runtime
            .round_trip_json("Keyed::MappingChild@default", child_input)
            .unwrap(),
        child_input
    );

    match &graph
        .plan("Keyed::KeyedOnly@default")
        .unwrap()
        .kv_rows()
        .unwrap()[0]
    {
        KvRow::ChildMap { keys_only, .. } => assert!(*keys_only),
        other => panic!("expected child_map row, got {other:?}"),
    }
    let key_only_input = r#"{"entries":{"a":{"name":"x"}}}"#;
    assert_eq!(
        runtime
            .round_trip_json("Keyed::KeyedOnly@default", key_only_input)
            .unwrap(),
        key_only_input
    );

    match &graph
        .plan("Keyed::Root@default")
        .unwrap()
        .kv_rows()
        .unwrap()[0]
    {
        KvRow::ChildMap {
            root,
            plan,
            child_mappings,
            ..
        } => {
            assert!(*root);
            assert_eq!(plan.as_deref(), Some("Keyed::Child@default"));
            assert_eq!(child_mappings["id"], ChildMapPath::Key);
        }
        other => panic!("expected root child_map row, got {other:?}"),
    }
    let root_input = r#"{"a":{"name":"x"},"b":{"name":"y"}}"#;
    for model in ["Keyed::Root@default", "Keyed::MappingRoot@default"] {
        assert!(graph.plan(model).unwrap().kv_rows().unwrap()[0].is_root_map());
        assert_eq!(
            runtime.round_trip_json(model, root_input).unwrap(),
            root_input
        );
    }

    // Hydrated children carry the map key as the key member.
    let hydrated = runtime
        .hydrate_json("Keyed::Root@default", root_input)
        .unwrap();
    let entries = hydrated
        .root_node()
        .value("entries")
        .and_then(lutaml_rs::executor::HydratedValue::as_array)
        .unwrap();
    let first = entries[0]
        .as_model()
        .map(|node| hydrated.node(node))
        .unwrap();
    assert_eq!(first.value("id").and_then(|v| v.as_text()), Some("a"));
    assert_eq!(first.value("name").and_then(|v| v.as_text()), Some("x"));
}

fn facet_bundle(pattern: &str, white_space: &str, default: &str) -> String {
    json!({
        "lml_bundle": 1,
        "roots": ["Facet::Doc@default"],
        "models": {
            "Facet::Doc@default": {
                "lml": 2, "model": "Facet::Doc", "register": "default",
                "attributes": [
                    {"name": "slug", "type": {"kind": "value", "id": "Facet::Slug@default"},
                     "default": {"present": true, "value": default}}
                ],
                "mappings": {}
            }
        },
        "value_types": {
            "Facet::Slug@default": {
                "base": "string",
                "facets": {"pattern": pattern, "white_space": white_space}
            }
        },
        "capabilities": []
    })
    .to_string()
}

#[test]
fn pattern_and_white_space_facets_are_enforced_on_defaults() {
    let bindings = binding(&["Facet::Slug@default"]);

    // A default matching the anchored pattern and normalized whitespace
    // materializes.
    let declaration =
        PortableDeclaration::load_json(&facet_bundle("[a-z ]+", "collapse", "a b")).unwrap();
    declaration.materialize_with(&bindings).unwrap();

    // A default that breaks the pattern is refused.
    let declaration =
        PortableDeclaration::load_json(&facet_bundle("[a-z]+", "preserve", "ABC")).unwrap();
    let error = declaration.materialize_with(&bindings).unwrap_err();
    assert_eq!(error.reason, ErrorReason::NonSerializableDefault);
    let detail = error.detail.unwrap();
    assert!(detail.contains("pattern"), "{detail}");

    // A default that is not normalized for its white_space mode is refused.
    let declaration =
        PortableDeclaration::load_json(&facet_bundle("[a-z ]+", "collapse", " a  b ")).unwrap();
    let error = declaration.materialize_with(&bindings).unwrap_err();
    assert_eq!(error.reason, ErrorReason::NonSerializableDefault);
    let detail = error.detail.unwrap();
    assert!(detail.contains("white_space"), "{detail}");
    assert!(detail.contains("collapse"), "{detail}");

    let declaration =
        PortableDeclaration::load_json(&facet_bundle("[a-z ]+", "replace", "a\tb")).unwrap();
    let error = declaration.materialize_with(&bindings).unwrap_err();
    assert_eq!(error.reason, ErrorReason::NonSerializableDefault);
    assert!(error.detail.unwrap().contains("white_space"));

    // An uncompilable pattern is refused when the declaration loads.
    let error = PortableDeclaration::load_json(&facet_bundle("(", "preserve", "a")).unwrap_err();
    assert_eq!(error.reason, ErrorReason::InvalidDocument);
    assert!(error.detail.unwrap().contains("does not compile"));
}

fn hooks_bundle() -> String {
    let render = json!({"nil": "omit", "empty": "omit", "default": false});
    json!({
        "lml_bundle": 1,
        "roots": ["Hook::Measure@default"],
        "models": {
            "Hook::Measure@default": {
                "lml": 2, "model": "Hook::Measure", "register": "default",
                "attributes": [
                    {"name": "amount", "type": {"kind": "builtin", "name": "integer"}},
                    {"name": "category", "type": {"kind": "builtin", "name": "string"}},
                    {"name": "note", "type": {"kind": "builtin", "name": "string"}}
                ],
                "mappings": {"json": {"rules": [
                    {"key": ["amount"], "to": "amount", "render": render},
                    {"key": ["wire_category"], "to": "category",
                     "custom": {"to": "category_to_kv", "from": "category_from_kv"},
                     "render": render},
                    {"key": ["note"], "custom": {"to": "note_to_kv"}, "render": render}
                ]}}
            }
        },
        "value_types": {},
        "capabilities": ["json"]
    })
    .to_string()
}

#[test]
fn per_key_hook_refusals_and_installed_slots_match_the_plan_gate() {
    use lutaml_rs::portable::bindings::{HookDirection, SerializationHook};

    let declaration = PortableDeclaration::load_json(&hooks_bundle()).unwrap();
    let materialized = declaration.materialize().unwrap();
    let model_id = "Hook::Measure@default";
    assert_eq!(
        materialized.model(model_id).unwrap().hooks,
        vec![
            SerializationHook {
                name: "category_from_kv".into(),
                direction: HookDirection::Read,
            },
            SerializationHook {
                name: "category_to_kv".into(),
                direction: HookDirection::Write,
            },
            SerializationHook {
                name: "note_to_kv".into(),
                direction: HookDirection::Write,
            },
        ]
    );

    // Every declared hook slot (both directions of a bidirectional rule and
    // the one-direction hook-only rule) is a per-key plan refusal.
    let graph = declaration.plan_graph(PlanFormat::Json).unwrap();
    let refusals = graph.plan(model_id).unwrap().refusals(&TypeBindings::new());
    let mut custom: Vec<(String, String)> = refusals
        .iter()
        .filter_map(|refusal| match refusal {
            Refusal::CustomMethod {
                attribute, hook, ..
            } => Some((attribute.clone(), hook.clone())),
            _ => None,
        })
        .collect();
    custom.sort();
    assert_eq!(
        custom,
        vec![
            ("category".to_string(), "category_from_kv".to_string()),
            ("category".to_string(), "category_to_kv".to_string()),
            ("note".to_string(), "note_to_kv".to_string()),
        ]
    );

    // The runtime plan gate refuses by the keyed rule and names the hook.
    let runtime = PortableRuntime::new(declaration, MaterializeOptions::default()).unwrap();
    let error = runtime
        .round_trip_json(model_id, r#"{"amount":1}"#)
        .unwrap_err();
    assert_eq!(error.reason, ErrorReason::CustomSerialization);
    assert_eq!(error.attribute.as_deref(), Some("category"));
    assert_eq!(error.rule.as_deref(), Some("category_from_kv"));
    let detail = error.detail.unwrap();
    assert!(detail.contains("category_from_kv"), "{detail}");
    assert!(detail.contains("not implemented"), "{detail}");

    // The installed-slot seam mirrors the same names and directions.
    let mut hooks = runtime.hooks(model_id).unwrap();
    assert_eq!(hooks.direction("note_to_kv"), Some(HookDirection::Write));
    let error = hooks.custom_serialization("category_from_kv").unwrap_err();
    assert_eq!(error.reason, ErrorReason::CustomSerialization);
    let detail = error.detail.unwrap();
    assert!(detail.contains("read hook"), "{detail}");
    assert!(detail.contains("category_from_kv"), "{detail}");
    let error = hooks.custom_serialization("note_to_kv").unwrap_err();
    assert_eq!(error.reason, ErrorReason::CustomSerialization);
    assert!(error.detail.unwrap().contains("write hook"));

    for name in ["category_from_kv", "category_to_kv", "note_to_kv"] {
        hooks.install(name).unwrap();
        assert!(hooks.is_installed(name));
        hooks.custom_serialization(name).unwrap();
    }
    assert_eq!(
        hooks.install("ghost").unwrap_err().reason,
        ErrorReason::CustomSerialization
    );
}

/// Class-level key-value `polymorphic_map` forms: Ruby's
/// `PolymorphicSpec::Base` model graph with the class-level rule declarations
/// the Ruby v2 exporter omits. Expected JSON comes from the Ruby baseline
/// (`tests/fixtures/polymorphic_map_cases.json`); a missing or unknown
/// discriminator is a rejection, like Ruby's `Object.const_get(nil)`.
#[test]
fn class_level_polymorphic_map_resolves_concrete_members_and_rejects_unknown() {
    let declaration =
        PortableDeclaration::load_json(include_str!("fixtures/polymorphic_map_bundle.json"))
            .unwrap();
    let runtime = PortableRuntime::new(declaration, MaterializeOptions::default()).unwrap();
    let cases: Value =
        serde_json::from_str(include_str!("fixtures/polymorphic_map_cases.json")).unwrap();
    for case in cases["cases"].as_array().unwrap() {
        let id = case["id"].as_str().unwrap();
        let input = case["input"].as_str().unwrap();
        let result = runtime.round_trip_json("ParityPoly::RefSet@default", input);
        if case["status"] == "ok" {
            let output = result.unwrap_or_else(|error| panic!("{id}: {error}"));
            let expected: Value = serde_json::from_str(case["output"].as_str().unwrap()).unwrap();
            let actual: Value = serde_json::from_str(&output).unwrap();
            assert_eq!(actual, expected, "{id}: {output}");
        } else {
            let error = result.expect_err(id);
            assert_eq!(
                error.reason,
                ErrorReason::UnknownDiscriminator,
                "{id}: {error}"
            );
        }
    }
}

/// Attribute-level polymorphic scalar members (`polymorphic: [Type::String,
/// TextElement]`, ceradoc-ruby#841): non-object items hydrate as scalars and
/// emit back unchanged while object items keep discriminator dispatch. The
/// bundle carries `scalar_members` on the model attribute and the expected
/// JSON comes from the Ruby baseline (`polymorphic_scalar_cases.json`).
#[test]
fn polymorphic_scalar_members_round_trip_ruby_cases() {
    let declaration =
        PortableDeclaration::load_json(include_str!("fixtures/polymorphic_scalar_bundle.json"))
            .unwrap();
    let materialized = declaration.materialize().unwrap();
    let paragraph = materialized
        .model("Ceradoc::AsciiDoc::Model::Paragraph@default")
        .unwrap();
    let content = paragraph.attribute("content").unwrap();
    assert_eq!(
        content.scalar_members(),
        &[TypeRef::Builtin {
            name: BuiltinType::String
        }]
    );
    let runtime = PortableRuntime::new(declaration, MaterializeOptions::default()).unwrap();
    runtime.verify_materialization().unwrap();
    let cases: Value =
        serde_json::from_str(include_str!("fixtures/polymorphic_scalar_cases.json")).unwrap();
    for case in cases["cases"].as_array().unwrap() {
        let id = case["id"].as_str().unwrap();
        let input = case["input"].as_str().unwrap();
        let result = runtime.round_trip_json("Ceradoc::AsciiDoc::Model::Paragraph@default", input);
        let output = result.unwrap_or_else(|error| panic!("{id}: {error}"));
        let expected: Value = serde_json::from_str(case["json"].as_str().unwrap()).unwrap();
        let actual: Value = serde_json::from_str(&output).unwrap();
        assert_eq!(actual, expected, "{id}: {output}");
    }
    // Without a rule-level discriminator, object members still hydrate as the
    // declared model and scalar members stay scalars.
    for case in cases["plain_cases"].as_array().unwrap() {
        let id = case["id"].as_str().unwrap();
        let input = case["input"].as_str().unwrap();
        let result =
            runtime.round_trip_json("Ceradoc::AsciiDoc::Model::PlainContent@default", input);
        let output = result.unwrap_or_else(|error| panic!("{id}: {error}"));
        let expected: Value = serde_json::from_str(case["json"].as_str().unwrap()).unwrap();
        let actual: Value = serde_json::from_str(&output).unwrap();
        assert_eq!(actual, expected, "{id}: {output}");
    }
}

/// `value_map` / `render` policy forms resolved by Ruby's v2 exporter:
/// `render_nil: true`, `render_empty: true` and `value_map: { to: { empty: :nil } }`
/// lower to KV plan render policies. Cases and expected JSON come from the
/// Ruby baseline (`tests/fixtures/render_policy_cases.json`).
#[test]
fn render_policies_and_value_map_to_render_match_ruby_cases() {
    let declaration =
        PortableDeclaration::load_json(include_str!("fixtures/render_policy_bundle.json")).unwrap();
    let runtime = PortableRuntime::new(declaration, MaterializeOptions::default()).unwrap();
    let cases: Value =
        serde_json::from_str(include_str!("fixtures/render_policy_cases.json")).unwrap();
    for case in cases["cases"].as_array().unwrap() {
        let id = case["id"].as_str().unwrap();
        assert!(
            case.get("error").is_none(),
            "{id}: ruby error {:?}",
            case["error"]
        );
        let output = runtime
            .round_trip_json("ParityRender@default", case["input"].as_str().unwrap())
            .unwrap_or_else(|error| panic!("{id}: {error}"));
        let expected: Value = serde_json::from_str(case["json"].as_str().unwrap()).unwrap();
        let actual: Value = serde_json::from_str(&output).unwrap();
        assert_eq!(actual, expected, "{id}: {output}");
    }
}

/// Declarative `evolution from:` wire steps (wire_rename, wire_move,
/// wire_merge over hash values, wire_drop) and chains, matched against the
/// Ruby baseline cases in `tests/fixtures/evolution_cases.json`. Executable
/// `wire_merge with:` blocks and `detect_version` stay Ruby host code.
#[test]
fn declarative_evolution_steps_match_ruby_cases() {
    let declaration =
        PortableDeclaration::load_json(include_str!("fixtures/evolution_bundle.json")).unwrap();
    let runtime = PortableRuntime::new(declaration, MaterializeOptions::default()).unwrap();
    let cases: Value = serde_json::from_str(include_str!("fixtures/evolution_cases.json")).unwrap();
    for case in cases["cases"].as_array().unwrap() {
        let id = case["id"].as_str().unwrap();
        let target = format!("{}@default", case["target"].as_str().unwrap());
        let from = format!("{}@default", case["from"].as_str().unwrap());
        let input = case["input"].clone();
        let result = runtime.evolve_json(&target, &from, &input.to_string());
        if let Some(json) = case.get("json") {
            let output = result.unwrap_or_else(|error| panic!("{id}: {error}"));
            let expected: Value = serde_json::from_str(json.as_str().unwrap()).unwrap();
            let actual: Value = serde_json::from_str(&output).unwrap();
            assert_eq!(actual, expected, "{id}: {output}");
        } else {
            let error = result.expect_err(id);
            let detail = error.detail.as_deref().unwrap_or("");
            assert!(
                detail.contains("no evolution path") || detail.contains("wire_merge"),
                "{id}: {error}"
            );
        }
        let before = input.clone();
        let input_value = lutaml_rs::value::Value::parse_json(&input.to_string()).unwrap();
        let _ = lutaml_rs::portable::evolution::evolve_value(
            runtime.declaration().bundle(),
            &target,
            &from,
            &input_value,
        );
        assert_eq!(input, before, "{id}: caller input changed");
    }
    // `wire_rename` keeps both keys when the target key already appears.
    let evolved = lutaml_rs::portable::evolution::evolve_value(
        runtime.declaration().bundle(),
        "Evol::V2@default",
        "Evol::V1@default",
        &lutaml_rs::value::Value::parse_json(r#"{"author":"from","creator":"kept","x":{},"y":{}}"#)
            .unwrap(),
    )
    .unwrap();
    let evolved: Value = serde_json::from_str(&evolved.to_json_string()).unwrap();
    assert_eq!(evolved["author"], "from");
    assert_eq!(evolved["creator"], "kept");
}

/// Ruby class inheritance and mapping merge resolve before export: the child
/// model declaration carries every inherited attribute and mapping rule.
#[test]
fn ruby_flattened_inheritance_bundle_materializes_and_round_trips() {
    let declaration =
        PortableDeclaration::load_json(include_str!("fixtures/inheritance_bundle.json")).unwrap();
    let materialized = declaration.materialize().unwrap();
    let child = materialized.model("Inherit::Child@default").unwrap();
    assert_eq!(
        child
            .attributes
            .iter()
            .map(|attribute| attribute.name.as_str())
            .collect::<Vec<_>>(),
        ["id", "extra"]
    );
    let runtime = PortableRuntime::new(declaration, MaterializeOptions::default()).unwrap();
    let cases: Value =
        serde_json::from_str(include_str!("fixtures/inheritance_cases.json")).unwrap();
    for case in cases["cases"].as_array().unwrap() {
        let id = case["id"].as_str().unwrap();
        let output = runtime
            .round_trip_json("Inherit::Child@default", case["input"].as_str().unwrap())
            .unwrap_or_else(|error| panic!("{id}: {error}"));
        assert_eq!(output, case["json"].as_str().unwrap(), "{id}");
    }
}

/// Executable (`proc`/`lambda`) defaults: the unbound declaration refuses with
/// `model.executable-default`, and the trusted-binding contract resolves the
/// host callback into a declarative constant before validation.
#[test]
fn executable_default_bindings_resolve_proc_defaults_or_refuse_by_name() {
    use lutaml_rs::portable::ExecutableDefaultBindings;
    let bundle = json!({
        "lml_bundle": 1,
        "roots": ["ExecDefault::Node@default"],
        "value_types": {},
        "capabilities": ["json"],
        "models": {
            "ExecDefault::Node@default": {
                "lml": 2,
                "model": "ExecDefault::Node",
                "register": "default",
                "attributes": [{
                    "name": "v",
                    "type": {"kind": "builtin", "name": "string"},
                    "required": false,
                    "collection": false,
                    "default": {"proc": "-> { \"d\" }"},
                    "initialize_empty": false
                }],
                "mappings": {"json": {"rules": [{
                    "key": ["v"], "to": "v",
                    "render": {"nil": "omit", "empty": "omit", "default": false}
                }]}}
            }
        }
    });
    let bytes = serde_json::to_vec(&bundle).unwrap();
    let error = refusal(PortableDeclaration::load(&bytes, InputFormat::Json));
    assert_eq!(error.reason, ErrorReason::LambdaDefault);
    assert_eq!(error.refusal_clause(), Some("model.executable-default"));

    let bindings =
        ExecutableDefaultBindings::new().bind("ExecDefault::Node@default", "v", || json!("d"));
    let declaration =
        PortableDeclaration::load_with_executable_defaults(&bytes, InputFormat::Json, &bindings)
            .unwrap();
    let materialized = declaration.materialize().unwrap();
    let attribute = materialized
        .model("ExecDefault::Node@default")
        .unwrap()
        .attribute("v")
        .unwrap();
    assert_eq!(
        attribute.default_value.as_ref().unwrap().to_json_string(),
        "\"d\""
    );
    let runtime = PortableRuntime::new(declaration, MaterializeOptions::default()).unwrap();
    let hydrated = runtime
        .hydrate_json("ExecDefault::Node@default", "{}")
        .unwrap();
    assert_eq!(
        hydrated.root_node().value("v"),
        Some(&lutaml_rs::executor::HydratedValue::Scalar(
            lutaml_rs::executor::ScalarValue::text(lutaml_rs::contracts::BuiltinType::String, "d")
        ))
    );

    // A binding that matches no executable default is refused as unused.
    let unused = ExecutableDefaultBindings::new().bind_constant(
        "ExecDefault::Node@default",
        "other",
        json!("x"),
    );
    let error = refusal(PortableDeclaration::load_with_executable_defaults(
        &bytes,
        InputFormat::Json,
        &unused,
    ));
    assert_eq!(error.reason, ErrorReason::InvalidDocument);
    assert!(error
        .detail
        .unwrap()
        .contains("matched no Proc or lambda default"));
}

/// Executable evolution bodies: `wire_merge with:` and `detect_version` are
/// host callbacks on `EvolutionBindings`; without a binding they refuse with
/// `model.evolution-executable`.
#[test]
fn evolution_bindings_supply_executable_wire_merge_and_detect_version() {
    use lutaml_rs::portable::EvolutionBindings;
    let bundle = json!({
        "lml_bundle": 1,
        "roots": ["EvolHost::V2@default"],
        "value_types": {},
        "capabilities": ["json"],
        "models": {
            "EvolHost::V1@default": {
                "lml": 2,
                "model": "EvolHost::V1",
                "register": "default",
                "attributes": [
                    {"name": "a", "type": {"kind": "builtin", "name": "string"}, "required": false, "collection": false, "default": {"present": false}, "initialize_empty": false},
                    {"name": "b", "type": {"kind": "builtin", "name": "string"}, "required": false, "collection": false, "default": {"present": false}, "initialize_empty": false}
                ],
                "mappings": {"json": {"rules": [
                    {"key": ["a"], "to": "a", "render": {"nil": "omit", "empty": "omit", "default": false}},
                    {"key": ["b"], "to": "b", "render": {"nil": "omit", "empty": "omit", "default": false}}
                ]}}
            },
            "EvolHost::V2@default": {
                "lml": 2,
                "model": "EvolHost::V2",
                "register": "default",
                "attributes": [
                    {"name": "merged", "type": {"kind": "builtin", "name": "string"}, "required": false, "collection": false, "default": {"present": false}, "initialize_empty": false}
                ],
                "mappings": {"json": {"rules": [
                    {"key": ["merged"], "to": "merged", "render": {"nil": "omit", "empty": "omit", "default": false}}
                ]}},
                "evolution": {
                    "from": "EvolHost::V1@default",
                    "steps": [{"kind": "wire_merge", "from": ["a", "b"], "to": "merged"}]
                }
            }
        }
    });
    let declaration = PortableDeclaration::load_json(&bundle.to_string()).unwrap();
    let runtime = PortableRuntime::new(declaration, MaterializeOptions::default()).unwrap();
    let target = "EvolHost::V2@default";
    let from = "EvolHost::V1@default";
    let input = r#"{"a":"x","b":"y","version":"EvolHost::V1"}"#;

    // No callback: wire_merge over non-hash values refuses by clause name.
    let error = runtime.evolve_json(target, from, input).unwrap_err();
    let detail = error.detail.as_deref().unwrap_or("");
    assert!(detail.contains("model.evolution-executable"), "{detail}");
    assert!(detail.contains("wire_merge"), "{detail}");

    let bindings = EvolutionBindings::new()
        .with_wire_merge(target, "merged", |values| {
            let a = values[0].as_str().unwrap_or("");
            let b = values[1].as_str().unwrap_or("");
            Ok(lutaml_rs::value::Value::string(format!("{a}-{b}")))
        })
        .with_detect_version(|value| {
            value
                .get("version")
                .and_then(|v| v.as_str())
                .map(str::to_owned)
        });
    let output = runtime
        .evolve_json_with_bindings(target, Some(from), input, &bindings)
        .unwrap();
    assert_eq!(output, r#"{"merged":"x-y"}"#);

    // `detect_version` supplies the source model when the caller omits it.
    let output = runtime
        .evolve_json_with_bindings(target, None, input, &bindings)
        .unwrap();
    assert_eq!(output, r#"{"merged":"x-y"}"#);

    // Without the detect_version callback the missing source refuses by name.
    let merge_only = EvolutionBindings::new().with_wire_merge(target, "merged", |_| {
        Ok(lutaml_rs::value::Value::string("m"))
    });
    let error = runtime
        .evolve_json_with_bindings(target, None, input, &merge_only)
        .unwrap_err();
    let detail = error.detail.as_deref().unwrap_or("");
    assert!(detail.contains("model.evolution-executable"), "{detail}");
    assert!(detail.contains("detect_version"), "{detail}");
}

/// Named hook bodies have a trusted-binding contract; an unbound slot refuses
/// with `model.custom-method` and a bound callback executes.
#[test]
fn serialization_hook_bindings_execute_or_refuse_by_name() {
    use lutaml_rs::portable::{HookInvocation, SerializationHookBindings};
    let invocation = HookInvocation {
        model_id: "HookHost::Node@default".into(),
        attribute: "v".into(),
        hook: "read_kv".into(),
        direction: HookDirection::Read,
        value: lutaml_rs::value::Value::string("raw"),
    };
    let empty = SerializationHookBindings::new();
    assert!(!empty.is_bound("HookHost::Node@default", "read_kv"));
    let error = empty.invoke(&invocation).unwrap_err();
    assert_eq!(error.reason, ErrorReason::CustomSerialization);
    assert_eq!(error.refusal_clause(), Some("model.custom-method"));
    assert!(error.detail.unwrap().contains("read_kv"));

    let bindings =
        SerializationHookBindings::new().bind("HookHost::Node@default", "read_kv", |call| {
            assert_eq!(call.direction, HookDirection::Read);
            let raw = call.value.as_str().unwrap_or("");
            Ok(lutaml_rs::value::Value::string(format!("{raw}!")))
        });
    assert!(bindings.is_bound("HookHost::Node@default", "read_kv"));
    let value = bindings.invoke(&invocation).unwrap();
    assert_eq!(value.as_str(), Some("raw!"));

    let failing =
        SerializationHookBindings::new()
            .bind("HookHost::Node@default", "read_kv", |_| Err("boom".into()));
    let error = failing.invoke(&invocation).unwrap_err();
    assert_eq!(error.reason, ErrorReason::CustomSerialization);
    assert!(error.detail.unwrap().contains("boom"));
}

/// Runtime value-map overrides: the executor refuses the override gate when
/// no trusted override table is installed; with `RuntimeValueMapOverrides`
/// installed the `omitted` state maps exactly like Ruby's
/// `from_hash({}, omitted: :empty)` corpus case.
#[test]
fn runtime_value_map_overrides_apply_the_ruby_omitted_state_action() {
    use lutaml_rs::executor::{
        ExecutionError, Executor, FieldValue, HydrateOptions, HydratedValue, ScalarValue,
    };
    use lutaml_rs::plan::{PlanFormat, RuntimeValueMapOverrides, ValueMapAction};
    let bundle = json!({
        "lml_bundle": 1,
        "roots": ["KvOverride::Absent@default"],
        "value_types": {},
        "capabilities": ["json"],
        "models": {
            "KvOverride::Absent@default": {
                "lml": 2,
                "model": "KvOverride::Absent",
                "register": "default",
                "attributes": [
                    {"name": "plain", "type": {"kind": "builtin", "name": "string"}, "required": false, "collection": false, "default": {"present": false}, "initialize_empty": false},
                    {"name": "with_default", "type": {"kind": "builtin", "name": "string"}, "required": false, "collection": false, "default": {"present": true, "value": "d"}, "initialize_empty": false}
                ],
                "mappings": {"json": {"rules": [
                    {"key": ["plain"], "to": "plain", "render": {"nil": "omit", "empty": "omit", "default": false}},
                    {"key": ["with_default"], "to": "with_default", "render": {"nil": "omit", "empty": "omit", "default": false}}
                ]}}
            }
        }
    });
    let declaration = PortableDeclaration::load_json(&bundle.to_string()).unwrap();
    let runtime = PortableRuntime::new(declaration, MaterializeOptions::default()).unwrap();
    let graph = runtime.graph(PlanFormat::Json).unwrap();
    let input = lutaml_rs::value::Value::parse_json("{}").unwrap();

    // Without the trusted override table the request refuses by clause name.
    let error = Executor::new()
        .hydrate_with_options(
            graph,
            "KvOverride::Absent@default",
            &input,
            &HydrateOptions {
                runtime_value_map_override: true,
            },
        )
        .unwrap_err();
    assert!(matches!(
        error,
        ExecutionError::Refusal(lutaml_rs::plan::Refusal::RuntimeValueMapOverride { .. })
    ));

    // The trusted override table applies `omitted: :empty` to rows without a
    // declared default; the declared default keeps its own value.
    let executor = Executor::new().with_runtime_value_map_overrides(
        RuntimeValueMapOverrides::new().with_omitted(ValueMapAction::Empty),
    );
    let document = executor
        .hydrate_with_options(
            graph,
            "KvOverride::Absent@default",
            &input,
            &HydrateOptions {
                runtime_value_map_override: true,
            },
        )
        .unwrap();
    let root = document.root_node();
    assert_eq!(
        root.value("plain"),
        Some(&HydratedValue::Scalar(ScalarValue::text(
            BuiltinType::String,
            ""
        )))
    );
    assert_eq!(
        root.value("with_default"),
        Some(&HydratedValue::Scalar(ScalarValue::text(
            BuiltinType::String,
            "d"
        )))
    );
    assert!(!matches!(
        root.field("plain"),
        Some(FieldValue::Absent) | Some(FieldValue::Null)
    ));

    // Present empty values honor the `empty` override (`empty: :nil`).
    let executor = Executor::new().with_runtime_value_map_overrides(
        RuntimeValueMapOverrides::new().with_empty(ValueMapAction::Nil),
    );
    let empty_input = lutaml_rs::value::Value::parse_json(r#"{"plain":""}"#).unwrap();
    let document = executor
        .hydrate_with_options(
            graph,
            "KvOverride::Absent@default",
            &empty_input,
            &HydrateOptions::default(),
        )
        .unwrap();
    assert!(matches!(
        document.root_node().field("plain"),
        Some(FieldValue::Null)
    ));
}
