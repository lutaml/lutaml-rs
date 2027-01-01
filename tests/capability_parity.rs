//! Issue #72/#73 capability matrices, named refusal clauses, supported model
//! and format parity fixtures, and explicit refusal (never silent fallback)
//! coverage for unsupported Ruby features and formats.
#![cfg(feature = "generator")]

use lutaml_rs::capability::{
    all_capabilities, clause_detail, execution_capabilities, format_capabilities,
    library_capabilities, lookup, model_capabilities, parse_refusal_clause,
    plan_format as capability_plan_format, refusal_clause, refuse, require_format,
    supported_formats, CapabilityStatus,
};
use lutaml_rs::contracts::{
    BuiltinType, Collection, ErrorReason, InputFormat, NeutralValue, TypeBinding, TypeBindings,
};
use lutaml_rs::executor::{Executor, HydratedValue, XmlDocument};
use lutaml_rs::plan::{
    Plan, PlanFormat, PlanGraph, ScalarType, XmlNamespaceForm, XmlRow, XmlRowKind,
};
use lutaml_rs::portable::{
    DefaultBindings, MaterializeOptions, PolymorphicBindings, PortableDeclaration, WhiteSpace,
};
use lutaml_rs::registry::{
    format_capability as registry_format_capability, DocumentDeclaration, DocumentQuery,
    FormatKind, RegistryBuilder, RegistryError,
};
use lutaml_rs::value::Value;
use serde_json::{json, Value as Json};
use std::collections::BTreeSet;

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

fn base_bundle() -> Json {
    json!({
        "lml_bundle": 1,
        "roots": ["Example::Node@default"],
        "models": {
            "Example::Node@default": {
                "lml": 2,
                "model": "Example::Node",
                "register": "default",
                "attributes": [
                    {
                        "name": "value",
                        "type": {"kind": "builtin", "name": "string"}
                    }
                ],
                "mappings": {
                    "json": {
                        "rules": [{"key": ["value"], "to": "value"}]
                    }
                }
            }
        },
        "value_types": {},
        "capabilities": ["json"]
    })
}

fn load_error(bundle: &Json) -> Box<lutaml_rs::contracts::ContractError> {
    PortableDeclaration::load_json(&serde_json::to_string(bundle).unwrap()).unwrap_err()
}

#[test]
fn capability_matrices_are_complete_and_lookup_by_alias_and_clause() {
    let all = all_capabilities();
    let mut ids = BTreeSet::new();
    for entry in &all {
        assert!(ids.insert(entry.id), "duplicate capability id {}", entry.id);
        assert!(!entry.title.is_empty(), "{}", entry.id);
        assert!(!entry.scope.is_empty(), "{}", entry.id);
        assert!(!entry.evidence.is_empty(), "{}", entry.id);
        assert_eq!(
            matches!(
                entry.status,
                CapabilityStatus::Refused | CapabilityStatus::RubyHostOnly
            ),
            entry.clause.is_some(),
            "{} refusal clause invariant",
            entry.id
        );
        if let Some(clause) = entry.clause {
            let detail = clause_detail(clause, "probe");
            assert!(detail.starts_with("refused clause "));
            assert_eq!(parse_refusal_clause(&detail), Some(clause.id));
            assert!(lookup(clause.id).is_some(), "clause lookup {}", clause.id);
            assert_eq!(
                lutaml_rs::capability::clause_by_id(clause.id).map(|c| c.id),
                Some(clause.id)
            );
        }
    }
    assert!(model_capabilities().len() >= 25);
    assert!(format_capabilities().len() >= 15);
    assert!(execution_capabilities().len() >= 3);
    assert!(library_capabilities().len() >= 20);
    for (query, expected_status) in [
        ("when_attribute", CapabilityStatus::Supported),
        ("path.lens", CapabilityStatus::Supported),
        ("path.model-extension", CapabilityStatus::RubyHostOnly),
        ("store.protocol", CapabilityStatus::Supported),
        ("store.adapter.filesystem", CapabilityStatus::RubyHostOnly),
        ("store.database_store", CapabilityStatus::RubyHostOnly),
        ("liquid.drops", CapabilityStatus::Supported),
        ("liquid.indexed-binding", CapabilityStatus::Supported),
        ("liquid.template", CapabilityStatus::RubyHostOnly),
        ("liquid.custom-drop", CapabilityStatus::RubyHostOnly),
        ("liquid.indexed-access", CapabilityStatus::RubyHostOnly),
        ("vformat.mapping-dsl", CapabilityStatus::RubyHostOnly),
        ("vobject.mapping-dsl", CapabilityStatus::RubyHostOnly),
        ("vcard.host-classes", CapabilityStatus::RubyHostOnly),
    ] {
        let entry = lookup(query).unwrap_or_else(|| panic!("lookup failed for {query}"));
        assert_eq!(entry.status, expected_status, "{query}");
    }

    assert_eq!(
        supported_formats(),
        &["xml", "json", "yaml", "yamls", "jsonl", "toml", "hash"]
    );
    assert_eq!(capability_plan_format("jsonl").unwrap(), PlanFormat::Jsonl);
    assert_eq!(capability_plan_format("yamls").unwrap(), PlanFormat::Yamls);
    for name in [
        "xml",
        "json",
        "yaml",
        "yml",
        "toml",
        "hash",
        "key_value",
        "lml",
    ] {
        let entry = lookup(name).unwrap_or_else(|| panic!("lookup failed for {name}"));
        assert_eq!(entry.status, CapabilityStatus::Supported, "{name}");
    }
    for (query, expected) in [
        ("choice", "model.choices.v1"),
        ("restriction.pattern", "model.facets"),
        ("xml.namespaces", "model.namespace"),
        ("liquid", "model.liquid"),
        ("union", "model.union"),
        ("consolidation", "model.consolidation"),
        ("organization", "model.organization"),
        ("value_transformer", "model.value-transformer"),
        ("when_attribute", "model.when-attribute"),
        ("delegate", "model.delegate"),
        ("derived", "model.derived-attribute"),
        ("register.runtime", "model.runtime-register"),
        ("namespace.ruby-binding", "model.namespace-binding"),
        ("jsonl", "format.jsonl"),
        ("JSON Lines", "format.jsonl"),
        ("JSON-LD", "format.jsonld"),
        ("YAML-LD", "format.yamlld"),
        ("rdf", "format.rdf"),
        ("turtle", "format.turtle"),
        ("vformat", "format.vformat"),
        ("custom_adapters", "format.custom-adapter"),
        ("serialization_profiles", "format.serialization-profile"),
        ("adapters.engine-selection", "format.engine-selection"),
        ("path.lens", "path.lens"),
        ("path.model-extension", "path.model-extension"),
        ("store.protocol", "store.protocol"),
        ("store.adapter.filesystem", "store.adapter.filesystem"),
        ("store.database_store", "store.database_store"),
        ("liquid.template", "liquid.template"),
        ("liquid.custom-drop", "liquid.custom-drop"),
        ("liquid.indexed-binding", "liquid.indexed-binding"),
        ("liquid.indexed-access", "liquid.indexed-access"),
        ("vformat.mapping-dsl", "vformat.mapping-dsl"),
        ("vobject.mapping-dsl", "vobject.mapping-dsl"),
        ("vcard.host-classes", "vcard.host-classes"),
        ("boolean-host", "type.boolean.host-value"),
        ("float-non-finite", "type.float.non-finite"),
        ("object-to-s", "type.string.host-object"),
        (
            "structured-passthrough",
            "type.scalar.structured-passthrough",
        ),
        ("fpconv-digit-run", "type.float.fpconv-digit-run"),
        ("yaml-symbol", "type.symbol.yaml-native"),
        ("mapping-hash", "type.hash.xml-complex"),
        ("text-node", "type.hash.root-text"),
        ("toml-decimal", "type.decimal.toml-emit"),
        ("toml-bignum", "type.integer.toml-bignum"),
        ("custom-value-override", "type.value.ruby-override"),
    ] {
        let entry = lookup(query).unwrap_or_else(|| panic!("lookup failed for {query}"));
        assert_eq!(entry.id, expected, "{query}");
    }
    assert!(refusal_clause("union").is_none());
    assert!(refusal_clause("jsonl").is_none());
    assert!(refusal_clause("yamls").is_none());
    assert!(refusal_clause("model.enums").is_none());
    let structured = refuse("model.consolidation", "probe detail").unwrap();
    assert!(structured
        .line()
        .contains("refused clause model.consolidation:"));
    assert!(refuse("model.enums", "probe").is_none());
}

#[test]
fn supported_model_and_validation_fixtures_materialize_with_parity_evidence() {
    // Explicit model choices v1 (Ruby source-produced fixture).
    let choices_fixture: Json =
        serde_json::from_str(include_str!("fixtures/model_choices.json")).unwrap();
    let declaration =
        PortableDeclaration::load_json(&choices_fixture["bundle"].to_string()).unwrap();
    let materialized = declaration.materialize().unwrap();
    let plain = materialized
        .model("LmlModelChoicesFixtures::Plain@default")
        .unwrap();
    let choices = plain.choices.as_ref().unwrap();
    assert_eq!(choices.version, 1);
    assert_eq!(choices.validation, "explicit");
    assert_eq!(choices.groups[0].min, 1);
    assert_eq!(choices.groups[0].max, Some(1));
    assert_eq!(choices.groups[0].format.as_deref(), Some("xml"));
    assert_eq!(choices.groups[0].members.len(), 2);
    assert_eq!(
        lookup("model.choices.v1").unwrap().status,
        CapabilityStatus::Supported
    );

    // Enums, facets/pattern/white_space, constraints/cardinality and defaults.
    let bundle = json!({
        "lml_bundle": 1,
        "roots": ["Parity::Doc@default"],
        "models": {
            "Parity::Doc@default": {
                "lml": 2,
                "model": "Parity::Doc",
                "register": "default",
                "attributes": [
                    {
                        "name": "kind",
                        "type": {"kind": "builtin", "name": "string"},
                        "values": ["a", "b"],
                        "default": {"present": true, "value": "a"}
                    },
                    {
                        "name": "slug",
                        "type": {"kind": "value", "id": "Parity::Slug@default"},
                        "default": {"present": true, "value": "abc"}
                    },
                    {
                        "name": "tags",
                        "type": {"kind": "builtin", "name": "string"},
                        "collection": {"min": 1, "max": 2},
                        "default": {"present": true, "value": ["x"]}
                    }
                ],
                "mappings": {}
            }
        },
        "value_types": {
            "Parity::Slug@default": {
                "base": "string",
                "facets": {
                    "pattern": "[a-z]+",
                    "white_space": "preserve",
                    "min_length": 1,
                    "max_length": 3
                }
            }
        },
        "capabilities": []
    });
    let options = binding(&["Parity::Slug@default"]);
    let declaration = PortableDeclaration::load_json(&bundle.to_string()).unwrap();
    let materialized = declaration.materialize_with(&options).unwrap();
    let doc = materialized.model("Parity::Doc@default").unwrap();
    let kind = doc.attribute("kind").unwrap();
    assert_eq!(
        kind.enumeration,
        Some(vec![
            NeutralValue::String("a".into()),
            NeutralValue::String("b".into())
        ])
    );
    assert_eq!(kind.default_value, Some(Value::String("a".into())));
    let slug = doc.attribute("slug").unwrap();
    let facets = slug.facets.as_ref().unwrap();
    assert_eq!(facets.pattern.as_deref(), Some("[a-z]+"));
    assert_eq!(facets.white_space, Some(WhiteSpace::Preserve));
    assert_eq!(facets.min_length, Some(1));
    assert_eq!(facets.max_length, Some(3));
    assert!(matches!(
        &doc.attribute("tags").unwrap().collection,
        Collection::Bounded {
            min: 1,
            max: Some(2),
            ..
        }
    ));
    assert_eq!(
        doc.attribute("tags").unwrap().default_value,
        Some(Value::array([Value::String("x".into())]))
    );
    assert_eq!(
        lookup("model.enums").unwrap().status,
        CapabilityStatus::Supported
    );
    assert_eq!(
        lookup("model.facets").unwrap().status,
        CapabilityStatus::Supported
    );
    assert_eq!(
        lookup("model.constraints").unwrap().status,
        CapabilityStatus::Supported
    );
    assert_eq!(
        lookup("model.defaults").unwrap().status,
        CapabilityStatus::Supported
    );
    assert_eq!(
        lookup("model.collections").unwrap().status,
        CapabilityStatus::Supported
    );

    // Facet violation on a declared default refuses at materialization.
    let mut bad_slug = bundle.clone();
    bad_slug["models"]["Parity::Doc@default"]["attributes"][1]["default"]["value"] = json!("ABC");
    let error = PortableDeclaration::load_json(&bad_slug.to_string())
        .unwrap()
        .materialize_with(&options)
        .unwrap_err();
    assert_eq!(error.reason, ErrorReason::NonSerializableDefault);
    assert!(error.detail.unwrap().contains("pattern"));

    // Collection cardinality violation on a default refuses at load time.
    let mut bad_cardinality = bundle.clone();
    bad_cardinality["models"]["Parity::Doc@default"]["attributes"][2]["default"]["value"] =
        json!(["x", "y", "z"]);
    let error = load_error(&bad_cardinality);
    assert_eq!(error.reason, ErrorReason::NonSerializableDefault);

    // custom_initialize marker.
    let declaration = PortableDeclaration::load_json(include_str!(
        "fixtures/portable/custom_initialize_bundle.json"
    ))
    .unwrap();
    let materialized = declaration.materialize().unwrap();
    assert!(
        materialized
            .model("LmlConstructionFixtures::Money@default")
            .unwrap()
            .custom_initialize
    );
    assert!(
        !materialized
            .model("LmlConstructionFixtures::Plain@default")
            .unwrap()
            .custom_initialize
    );
    assert_eq!(
        lookup("model.custom-initialize").unwrap().status,
        CapabilityStatus::Supported
    );

    // Effective XML namespaces.
    let options = binding(&[
        "Lutaml::Xml::W3c::XmlIdType@default",
        "LmlEffectiveNamespaceFixtures::OtherNsType@default",
    ]);
    let declaration = PortableDeclaration::load_json(include_str!(
        "fixtures/portable/effective_namespace_bundle.json"
    ))
    .unwrap();
    let materialized = declaration.materialize_with(&options).unwrap();
    let host = materialized
        .model("LmlEffectiveNamespaceFixtures::Host@default")
        .unwrap();
    let forced = host
        .effective_xml_namespaces()
        .into_iter()
        .find(|(name, _, _)| name == "forced")
        .unwrap();
    assert_eq!(forced.2.uri.as_deref(), Some("urn:lml:host"));
    assert_eq!(
        lookup("model.namespace").unwrap().status,
        CapabilityStatus::Supported
    );

    // Polymorphism with a static discriminator case table.
    let declaration = PortableDeclaration::load_json(include_str!(
        "fixtures/portable/polymorphic_static_bundle.json"
    ))
    .unwrap();
    let materialized = declaration.materialize().unwrap();
    let holder = materialized
        .model("LmlSerializationHookFixtures::StaticHolder@default")
        .unwrap();
    assert!(holder.discriminators.iter().any(|(format, key, disc)| {
        format == "json"
            && key == "shape"
            && disc.attribute == "__kind"
            && disc.cases.contains_key("circle")
    }));
    assert_eq!(
        lookup("model.polymorphism").unwrap().status,
        CapabilityStatus::Supported
    );

    // Trusted binding tables: default constants parse; dynamic polymorphic
    // bindings fill the finite case table.
    let defaults = DefaultBindings::from_json(include_str!(
        "fixtures/portable/default_bindings_table.json"
    ))
    .unwrap();
    assert!(defaults.key("LmlDefaultBindingFixtures::Subject@default", "lang"));
    let dynamic_table = json!({
        "LmlSerializationHookFixtures::DynamicHolder@default": {
            "json": {"shape": {
                "circle": "LmlSerializationHookFixtures::Circle",
                "square": "LmlSerializationHookFixtures::Square"
            }},
            "yaml": {"shape": {
                "circle": "LmlSerializationHookFixtures::Circle",
                "square": "LmlSerializationHookFixtures::Square"
            }},
            "toml": {"shape": {
                "circle": "LmlSerializationHookFixtures::Circle",
                "square": "LmlSerializationHookFixtures::Square"
            }}
        }
    });
    let bindings = PolymorphicBindings::from_json(&dynamic_table.to_string()).unwrap();
    let bound = PortableDeclaration::load_with_bindings(
        include_str!("fixtures/portable/polymorphic_dynamic_unbound.json").as_bytes(),
        InputFormat::Json,
        &DefaultBindings::new(),
        &bindings,
    )
    .unwrap();
    let rule = &bound.bundle().models["LmlSerializationHookFixtures::DynamicHolder@default"]
        .mappings
        .json
        .as_ref()
        .unwrap()
        .rules[0];
    let discriminator = rule.discriminator.as_ref().unwrap();
    assert!(discriminator.cases.contains_key("circle"));
    assert!(discriminator.cases.contains_key("square"));
    assert_eq!(
        lookup("model.bindings").unwrap().status,
        CapabilityStatus::Supported
    );
}

#[test]
fn unsupported_model_features_refuse_with_stable_named_clauses() {
    // Model-level members.
    let model_cases = [
        (
            "liquid",
            json!({"liquid": {"class": "Drop"}}),
            ErrorReason::UnsupportedMapping,
            "model.liquid",
        ),
        (
            "consolidation_map",
            json!({}),
            ErrorReason::UnsupportedMapping,
            "model.consolidation",
        ),
        (
            "organization",
            json!({"name": "groups"}),
            ErrorReason::UnsupportedMapping,
            "model.organization",
        ),
        (
            "value_transformer",
            json!("Upcase"),
            ErrorReason::UnsupportedMapping,
            "model.value-transformer",
        ),
        (
            "delegate",
            json!("nested"),
            ErrorReason::UnsupportedMapping,
            "model.delegate",
        ),
        (
            "derived_attributes",
            json!(["full_name"]),
            ErrorReason::UnsupportedMapping,
            "model.derived-attribute",
        ),
        (
            "when_attribute",
            json!({"type": "guidance"}),
            ErrorReason::UnsupportedMapping,
            "model.when-attribute",
        ),
        (
            "value_map",
            json!({}),
            ErrorReason::UnsupportedMapping,
            "model.value-map",
        ),
        (
            "validation_framework",
            json!({"profiles": []}),
            ErrorReason::UnsupportedMapping,
            "model.validation-framework",
        ),
        (
            "contexts",
            json!(["custom"]),
            ErrorReason::UnsupportedMapping,
            "model.type-context",
        ),
    ];
    for (key, value, reason, clause) in model_cases {
        let mut bundle = base_bundle();
        bundle["models"]["Example::Node@default"][key] = value;
        let error = load_error(&bundle);
        assert_eq!(error.reason, reason, "{key}: {error:?}");
        assert_eq!(
            error.location,
            format!("/models/Example::Node@default/{key}"),
            "{key}"
        );
        assert_eq!(error.refusal_clause(), Some(clause), "{key}: {error:?}");
        assert_eq!(
            error.refusal_clause_entry().map(|entry| entry.id),
            Some(clause),
            "{key}"
        );
        assert!(error
            .detail
            .as_deref()
            .unwrap()
            .contains(&format!("refused clause {clause}:")));
    }

    // Attribute-level members.
    let attribute_cases = [
        (
            "transform",
            json!({"export": "x"}),
            ErrorReason::UnsupportedMapping,
            "model.value-transformer",
        ),
        (
            "delegate",
            json!("nested"),
            ErrorReason::UnsupportedMapping,
            "model.delegate",
        ),
        (
            "derived",
            json!(true),
            ErrorReason::UnsupportedMapping,
            "model.derived-attribute",
        ),
        (
            "value_map",
            json!({"nil": "omit"}),
            ErrorReason::UnsupportedMapping,
            "model.value-map",
        ),
        (
            "liquid",
            json!({"class": "Drop"}),
            ErrorReason::UnsupportedMapping,
            "model.liquid",
        ),
        (
            "evolution",
            json!(["v2"]),
            ErrorReason::UnsupportedMapping,
            "model.evolution",
        ),
    ];
    for (key, value, reason, clause) in attribute_cases {
        let mut bundle = base_bundle();
        bundle["models"]["Example::Node@default"]["attributes"][0][key] = value;
        let error = load_error(&bundle);
        assert_eq!(error.reason, reason, "{key}: {error:?}");
        assert_eq!(
            error.location,
            format!("/models/Example::Node@default/attributes/0/{key}"),
            "{key}"
        );
        assert_eq!(error.refusal_clause(), Some(clause), "{key}: {error:?}");
    }

    // A union type declaration is accepted and rejects an empty member list or
    // a catch-all that is not last.
    let mut bundle = base_bundle();
    bundle["models"]["Example::Node@default"]["attributes"][0]["type"] = json!({
        "kind": "union",
        "members": [
            {"kind": "builtin", "name": "integer"},
            {"kind": "builtin", "name": "string"}
        ]
    });
    assert!(PortableDeclaration::load_json(&bundle.to_string()).is_ok());
    let mut empty = bundle.clone();
    empty["models"]["Example::Node@default"]["attributes"][0]["type"]["members"] = json!([]);
    assert_eq!(load_error(&empty).reason, ErrorReason::InvalidDocument);
    let mut misplaced = bundle.clone();
    misplaced["models"]["Example::Node@default"]["attributes"][0]["type"]["members"] = json!([
        {"kind": "builtin", "name": "string"},
        {"kind": "builtin", "name": "integer"}
    ]);
    assert_eq!(load_error(&misplaced).reason, ErrorReason::InvalidDocument);

    // Executable default (Proc/lambda) clause.
    let mut bundle = base_bundle();
    bundle["models"]["Example::Node@default"]["attributes"][0]["default"] =
        json!({"proc": "->(v) { v }"});
    let error = load_error(&bundle);
    assert_eq!(error.reason, ErrorReason::LambdaDefault);
    assert_eq!(
        error.location,
        "/models/Example::Node@default/attributes/0/default"
    );
    assert_eq!(error.refusal_clause(), Some("model.executable-default"));

    // Mapping rule members.
    let rule_cases = [
        (
            "transform",
            json!({"import": "strip"}),
            "model.value-transformer",
        ),
        ("with", json!({"from": "x"}), "model.custom-method"),
        ("custom_methods", json!({"to": "x"}), "model.custom-method"),
        ("delegate", json!("nested"), "model.delegate"),
        ("callback", json!("cb"), "model.custom-method"),
    ];
    for (key, value, clause) in rule_cases {
        let mut bundle = base_bundle();
        bundle["models"]["Example::Node@default"]["mappings"]["json"]["rules"][0][key] = value;
        let error = load_error(&bundle);
        assert_eq!(error.reason, ErrorReason::UnsupportedMapping, "{key}");
        assert_eq!(
            error.location,
            format!("/models/Example::Node@default/mappings/json/rules/0/{key}"),
            "{key}"
        );
        assert_eq!(error.refusal_clause(), Some(clause), "{key}: {error:?}");
    }

    // `when_attribute` accepts the expanded per-rule object form and refuses
    // malformed shapes and non-portable placements by name.
    let mut bundle = base_bundle();
    bundle["models"]["Example::Node@default"]["mappings"]["json"]["rules"][0]["when_attribute"] =
        json!({"type": "guidance"});
    assert!(PortableDeclaration::load_json(&bundle.to_string()).is_ok());
    bundle["models"]["Example::Node@default"]["mappings"]["json"]["rules"][0]["when_attribute"] =
        json!("type");
    let error = load_error(&bundle);
    assert_eq!(error.reason, ErrorReason::InvalidDocument);
    assert_eq!(
        error.location,
        "/models/Example::Node@default/mappings/json/rules/0/when_attribute"
    );
    bundle["models"]["Example::Node@default"]["mappings"]["json"]["rules"][0]["when_attribute"] =
        json!({});
    let error = load_error(&bundle);
    assert_eq!(error.reason, ErrorReason::UnsupportedMapping);
    bundle["models"]["Example::Node@default"]["mappings"]["json"]["rules"][0]["when_attribute"] =
        json!({"type": "guidance"});
    bundle["models"]["Example::Node@default"]["mappings"]["json"]["rules"][0]["unmatched"] =
        json!("explode");
    let error = load_error(&bundle);
    assert_eq!(error.reason, ErrorReason::UnsupportedMapping);
    assert_eq!(
        error.location,
        "/models/Example::Node@default/mappings/json/rules/0/unmatched"
    );
    bundle["models"]["Example::Node@default"]["mappings"]["json"]["rules"][0]
        .as_object_mut()
        .unwrap()
        .remove("when_attribute");
    bundle["models"]["Example::Node@default"]["mappings"]["json"]["rules"][0]["unmatched"] =
        json!("raise");
    let error = load_error(&bundle);
    assert_eq!(error.reason, ErrorReason::UnsupportedMapping);
    // The non-portable combinations carry the detached named clause.
    let mut bundle = base_bundle();
    bundle["models"]["Example::Node@default"]["mappings"]["json"]["rules"][0]["when_attribute"] =
        json!({"type": "guidance"});
    bundle["models"]["Example::Node@default"]["mappings"]["json"]["rules"][0]["custom"] =
        json!({"to": "write_value"});
    let error = load_error(&bundle);
    assert_eq!(error.reason, ErrorReason::UnsupportedMapping);
    assert_eq!(error.refusal_clause(), Some("model.when-attribute"));

    // Bundle-level Ruby runtime declarations.
    for (key, clause) in [
        ("runtime_register", "model.runtime-register"),
        ("namespace_binding", "model.namespace-binding"),
    ] {
        let mut bundle = base_bundle();
        bundle[key] = json!({});
        let error = load_error(&bundle);
        assert_eq!(error.reason, ErrorReason::UnsupportedMapping, "{key}");
        assert_eq!(error.location, format!("/{key}"));
        assert_eq!(error.refusal_clause(), Some(clause));
    }
}

#[test]
fn supported_formats_round_trip_through_the_plan_executor() {
    for (name, format) in [
        ("xml", PlanFormat::Xml),
        ("json", PlanFormat::Json),
        ("yaml", PlanFormat::Yaml),
        ("yml", PlanFormat::Yaml),
        ("yamls", PlanFormat::Yamls),
        ("jsonl", PlanFormat::Jsonl),
        ("toml", PlanFormat::Toml),
        ("hash", PlanFormat::Hash),
    ] {
        let entry = require_format(name).unwrap();
        assert_eq!(entry.status, CapabilityStatus::Supported, "{name}");
        assert_eq!(capability_plan_format(name).unwrap(), format, "{name}");
        assert!(refusal_clause(name).is_none(), "{name}");
        assert!(
            lutaml_rs::capability::format_refusal(name).is_none(),
            "{name}"
        );
    }

    let bundle = json!({
        "lml_bundle": 1,
        "roots": ["Demo::Item@default"],
        "models": {
            "Demo::Item@default": {
                "lml": 2,
                "model": "Demo::Item",
                "register": "default",
                "attributes": [
                    {"name": "name", "type": {"kind": "builtin", "name": "string"}},
                    {"name": "count", "type": {"kind": "builtin", "name": "integer"}}
                ],
                "mappings": {
                    "json": {"rules": [
                        {"key": ["name"], "to": "name"},
                        {"key": ["count"], "to": "count"}
                    ]},
                    "yaml": {"rules": [
                        {"key": ["name"], "to": "name"},
                        {"key": ["count"], "to": "count"}
                    ]},
                    "toml": {"rules": [
                        {"key": ["name"], "to": "name"},
                        {"key": ["count"], "to": "count"}
                    ]}
                }
            }
        },
        "value_types": {},
        "capabilities": ["json", "toml", "yaml"]
    });
    let declaration = PortableDeclaration::load_json(&bundle.to_string()).unwrap();
    let input = Value::parse_json(r#"{"name":"widget","count":3}"#).unwrap();
    for format in [
        PlanFormat::Json,
        PlanFormat::Yaml,
        PlanFormat::Yamls,
        PlanFormat::Jsonl,
        PlanFormat::Toml,
        PlanFormat::Hash,
    ] {
        let entry = lookup(format.as_str()).unwrap();
        assert_eq!(entry.status, CapabilityStatus::Supported, "{format}");
        let graph = declaration.plan_graph(format).unwrap();
        let executor = Executor::new();
        let hydrated = executor
            .hydrate(&graph, "Demo::Item@default", &input)
            .unwrap();
        assert_eq!(
            hydrated
                .root_node()
                .value("name")
                .and_then(HydratedValue::as_text),
            Some("widget"),
            "{format}"
        );
        assert_eq!(
            hydrated
                .root_node()
                .value("count")
                .and_then(HydratedValue::as_text),
            Some("3"),
            "{format}"
        );
        let emitted = executor
            .emit(&graph, "Demo::Item@default", &hydrated)
            .unwrap();
        assert_eq!(
            emitted.get("name").and_then(Value::as_str),
            Some("widget"),
            "{format}"
        );
        assert_eq!(
            emitted.get("count").and_then(Value::as_str),
            Some("3"),
            "{format}"
        );
    }

    // The portable runtime exposes Hash alongside JSON/YAML/TOML/XML.
    let runtime =
        lutaml_rs::portable::PortableRuntime::new(declaration, MaterializeOptions::default())
            .unwrap();
    let hydrated = runtime
        .hydrate(PlanFormat::Hash, "Demo::Item@default", &input)
        .unwrap();
    let emitted = runtime
        .emit(PlanFormat::Hash, "Demo::Item@default", &hydrated)
        .unwrap();
    assert_eq!(emitted.get("name").and_then(Value::as_str), Some("widget"));
    assert_eq!(emitted.get("count").and_then(Value::as_str), Some("3"));

    // XML plan rows hydrate and emit over the host tree executor.
    let uri = Some(XmlNamespaceForm::Exact {
        uri: "urn:parity".into(),
        prefix: None,
    });
    let rows = vec![
        XmlRow {
            kind: XmlRowKind::Attribute,
            attribute: Some("id".into()),
            spelling: vec!["id".into()],
            value_type: Some(ScalarType::Builtin(BuiltinType::String)),
            ..XmlRow::default()
        },
        XmlRow {
            kind: XmlRowKind::Scalar,
            attribute: Some("name".into()),
            spelling: vec!["name".into()],
            ns: uri.clone(),
            value_type: Some(ScalarType::Builtin(BuiltinType::String)),
            ..XmlRow::default()
        },
    ];
    let mut graph = PlanGraph::new();
    graph.insert(
        "root@default",
        Plan::xml("Root@default", Some("default".into()), rows, None).with_root("root"),
    );
    graph.validate().unwrap();
    let xml_input = Value::parse_json(
        r#"{"name":"root","namespace":"urn:parity","namespaces":{"":"urn:parity"},
            "attributes":[{"name":"id","value":"7"}],
            "content":[{"name":"name","namespace":"urn:parity","content":["widget"]}]}"#,
    )
    .unwrap();
    let executor = Executor::new();
    let hydrated = executor
        .hydrate(&graph, "root@default", &xml_input)
        .unwrap();
    assert_eq!(
        hydrated
            .root_node()
            .value("id")
            .and_then(HydratedValue::as_text),
        Some("7")
    );
    assert_eq!(
        hydrated
            .root_node()
            .value("name")
            .and_then(HydratedValue::as_text),
        Some("widget")
    );
    let emitted = executor.emit(&graph, "root@default", &hydrated).unwrap();
    let document = XmlDocument::from_value(&emitted).unwrap();
    assert_eq!(document.root.name.local, "root");
    let reparsed = executor.hydrate(&graph, "root@default", &emitted).unwrap();
    assert_eq!(
        reparsed
            .root_node()
            .value("name")
            .and_then(HydratedValue::as_text),
        Some("widget")
    );
}

#[test]
fn unsupported_formats_refuse_and_implemented_boundaries_are_recorded() {
    // Stream formats are compiled plan formats now: supported, with no refusal clause.
    for (name, plan_format) in [
        ("jsonl", PlanFormat::Jsonl),
        ("JSON Lines", PlanFormat::Jsonl),
        ("yamls", PlanFormat::Yamls),
        ("yaml_streams", PlanFormat::Yamls),
    ] {
        let entry = lookup(name).unwrap_or_else(|| panic!("missing entry for {name}"));
        assert_eq!(entry.status, CapabilityStatus::Supported, "{name}");
        assert!(entry.clause.is_none(), "{name}");
        assert!(
            lutaml_rs::capability::format_refusal(name).is_none(),
            "{name}"
        );
        assert_eq!(capability_plan_format(name).unwrap(), plan_format, "{name}");
    }

    // Implemented boundaries carry a truthful status without a refusal clause.
    // None is a compiled plan format: their codec/adapter APIs are Rust modules,
    // so plan-format selection still refuses with the unsupported-format clause.
    let implemented = [
        ("jsonld", CapabilityStatus::Supported),
        ("JSON-LD", CapabilityStatus::Supported),
        ("yamlld", CapabilityStatus::Supported),
        ("YAML-LD", CapabilityStatus::Supported),
        ("rdf", CapabilityStatus::Supported),
        ("turtle", CapabilityStatus::Supported),
        ("vformat", CapabilityStatus::Partial),
        ("vcard", CapabilityStatus::Partial),
        ("vobject", CapabilityStatus::Partial),
        ("custom-adapter", CapabilityStatus::Partial),
        ("serialization-profile", CapabilityStatus::Partial),
        ("json.generator-options", CapabilityStatus::Supported),
        ("xml.document-options", CapabilityStatus::Partial),
        ("adapters.engine-selection", CapabilityStatus::Supported),
    ];
    for (name, status) in implemented {
        let entry = lookup(name).unwrap_or_else(|| panic!("missing entry for {name}"));
        assert_eq!(entry.status, status, "{name}");
        assert!(entry.clause.is_none(), "{name} keeps a refusal clause");
        assert!(require_format(name).is_ok(), "{name}");
        assert!(registry_format_capability(name).is_ok(), "{name}");
        assert!(
            lutaml_rs::capability::format_refusal(name).is_none(),
            "{name}"
        );
        assert_eq!(
            capability_plan_format(name).unwrap_err().clause_id(),
            "format.unsupported",
            "{name} has no compiled plan format"
        );
    }

    // Unknown format names also refuse with a stable named clause.
    let unknown = require_format("parquet").unwrap_err();
    assert_eq!(unknown.clause_id(), "format.unsupported");
    assert_eq!(
        capability_plan_format("parquet").unwrap_err().clause_id(),
        "format.unsupported"
    );
    assert_eq!(
        lutaml_rs::capability::format_refusal("parquet").unwrap().id,
        "format.unsupported"
    );

    // A registry custom declaration without a bound adapter refuses with the
    // narrowed custom-adapter clause marker.
    let custom = RegistryBuilder::new()
        .register(DocumentDeclaration::new("custom", FormatKind::Custom).with_extensions(["cst"]))
        .unwrap()
        .build();
    let error = custom
        .parse(&DocumentQuery::from_path("x.cst").with_content(b"data".as_slice()))
        .unwrap_err();
    match error {
        RegistryError::Parse { detail, .. } => {
            assert_eq!(parse_refusal_clause(&detail), Some("format.custom-adapter"));
        }
        other => panic!("unexpected custom parse error: {other:?}"),
    }
}

#[test]
fn model_semantics_host_only_and_partial_classifications_are_explicit() {
    use lutaml_rs::capability::{check_feature, clause_by_id, refusal_for};

    // Implemented declarative subsets: partial without a refusal clause.
    for (query, id) in [
        ("value-map", "model.value-map"),
        ("validation-framework", "model.validation-framework"),
        ("inheritance", "model.inheritance-merge"),
        ("evolution", "model.evolution"),
    ] {
        let entry = lookup(query).unwrap_or_else(|| panic!("missing {query}"));
        assert_eq!(entry.id, id, "{query}");
        assert_eq!(entry.status, CapabilityStatus::Partial, "{id}");
        assert!(entry.clause.is_none(), "{id}");
        assert!(refusal_for(query).is_none(), "{id}");
    }
    // Executable Ruby constructs: ruby-host-only with their stable clauses.
    for (query, id, clause) in [
        (
            "lambda_default",
            "model.executable-default",
            "model.executable-default",
        ),
        ("with", "model.custom-method", "model.custom-method"),
        (
            "value_transformer",
            "model.value-transformer",
            "model.value-transformer",
        ),
        ("delegate", "model.delegate", "model.delegate"),
        (
            "derived",
            "model.derived-attribute",
            "model.derived-attribute",
        ),
        (
            "evolution-executable",
            "model.evolution-executable",
            "model.evolution-executable",
        ),
    ] {
        let entry = lookup(query).unwrap_or_else(|| panic!("missing {query}"));
        assert_eq!(entry.id, id, "{query}");
        assert_eq!(entry.status, CapabilityStatus::RubyHostOnly, "{id}");
        assert_eq!(entry.clause.unwrap().id, clause, "{id}");
        assert!(refusal_for(query).is_some(), "{id}");
        assert!(check_feature(query).is_err(), "{id}");
        assert!(clause_by_id(clause).is_some(), "{id}");
        assert!(refuse(query, "probe")
            .unwrap()
            .line()
            .contains(&format!("refused clause {clause}:")));
    }
    // Detached stable clauses still parse and resolve for LML member refusals.
    for clause in [
        "model.when-attribute",
        "model.value-map",
        "model.inheritance-merge",
        "model.evolution",
        "model.validation-framework",
    ] {
        assert!(clause_by_id(clause).is_some(), "{clause}");
    }
    let mut when_bundle = base_bundle();
    when_bundle["models"]["Example::Node@default"]["attributes"][0]["when_attribute"] =
        json!({"type": "x"});
    assert_eq!(
        load_error(&when_bundle).refusal_clause(),
        Some("model.when-attribute")
    );

    // Declarative evolution is accepted; malformed descriptors and executable
    // `wire_merge with:` blocks are rejected by name.
    let mut bundle = base_bundle();
    bundle["models"]["Example::Node@default"]["evolution"] = json!({
        "from": "Example::Node@default",
        "steps": [
            {"kind": "wire_rename", "from": "old", "to": "value"},
            {"kind": "wire_move", "from": "value", "to": "nested.value"},
            {"kind": "wire_merge", "from": ["a", "b"], "to": "merged"},
            {"kind": "wire_drop", "keys": ["old"]}
        ]
    });
    assert!(PortableDeclaration::load_json(&bundle.to_string()).is_ok());
    let mut malformed = bundle.clone();
    malformed["models"]["Example::Node@default"]["evolution"]["steps"][2]["with"] = json!("proc");
    let error = load_error(&malformed);
    assert_eq!(error.reason, ErrorReason::UnsupportedMapping);
    assert_eq!(error.refusal_clause(), Some("model.evolution-executable"));
    let mut bad_shape = base_bundle();
    bad_shape["models"]["Example::Node@default"]["evolution"] = json!(["v2"]);
    assert_eq!(load_error(&bad_shape).reason, ErrorReason::InvalidDocument);
    let mut dangling = bundle.clone();
    dangling["models"]["Example::Node@default"]["evolution"]["from"] = json!("Missing@default");
    let error = load_error(&dangling);
    assert_eq!(error.reason, ErrorReason::DanglingReference);
}
