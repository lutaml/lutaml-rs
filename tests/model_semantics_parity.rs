//! Parity classification and boundary tests for #138-#143: explicit
//! ruby-host-only boundaries, portable subsets, and declarative ordered
//! content validation (Ruby spec/lutaml/model/lml_ordered_content_spec.rb).
#![cfg(feature = "generator")]

use lutaml_rs::capability::{lookup, CapabilityStatus};
use lutaml_rs::contracts::{ContentToken, ErrorReason, NeutralValue, TextSource};
use lutaml_rs::portable::PortableDeclaration;
use serde_json::{json, Value};
use std::collections::BTreeMap;

fn inventory() -> Value {
    serde_json::to_value(
        serde_yaml::from_str::<serde_yaml::Value>(include_str!("../docs/parity/inventory.yaml"))
            .unwrap(),
    )
    .unwrap()
}

fn inventory_row(id: &str) -> Value {
    let inventory = inventory();
    inventory["features"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == id)
        .unwrap_or_else(|| panic!("missing inventory row {id}"))
        .clone()
}

fn base_bundle() -> Value {
    json!({
        "lml_bundle": 1,
        "roots": ["Example::Node@default"],
        "models": {
            "Example::Node@default": {
                "lml": 2,
                "model": "Example::Node",
                "register": "default",
                "attributes": [
                    {"name": "value", "type": {"kind": "builtin", "name": "string"}}
                ],
                "mappings": {"json": {"rules": [{"key": ["value"], "to": "value"}]}}
            }
        },
        "value_types": {},
        "capabilities": ["json"]
    })
}

fn load_error(bundle: &Value) -> Box<lutaml_rs::contracts::ContractError> {
    PortableDeclaration::load_json(&serde_json::to_string(bundle).unwrap()).unwrap_err()
}

#[test]
fn inventory_records_the_requested_ruby_host_only_and_portable_classifications() {
    // Ruby-host-only boundaries recorded for #139 and #142.
    for (id, clause, issue) in [
        ("consolidation", "model.consolidation", "139"),
        ("organization", "model.organization", "139"),
        (
            "imperative-element-order",
            "model.imperative-element-order",
            "142",
        ),
    ] {
        let row = inventory_row(id);
        assert_eq!(row["status"], "ruby-host-only", "{id}");
        assert_eq!(
            row["tracking_issue"],
            format!("https://github.com/lutaml/lutaml-rs/issues/{issue}"),
            "{id}"
        );
        assert!(!row["scope"].as_str().unwrap().is_empty(), "{id}");
        let entry = lookup(clause).unwrap_or_else(|| panic!("missing capability {clause}"));
        assert_eq!(entry.status, CapabilityStatus::Refused, "{clause}");
        assert_eq!(entry.clause.unwrap().id, clause);
        assert!(
            entry.scope.contains("host-only") || entry.scope.contains("Ruby host"),
            "{clause}: {}",
            entry.scope
        );
    }

    // Liquid: portable attribute-drop subset implemented; the Ruby host features
    // (custom drop classes, arbitrary method mappings, IndexedAccess, templates)
    // stay out of scope.
    let liquid = inventory_row("liquid");
    assert_eq!(liquid["status"], "partial");
    assert!(liquid["rust_evidence"]
        .as_array()
        .unwrap()
        .iter()
        .any(|path| path == "src/portable/liquid.rs"));
    assert_eq!(
        liquid["tracking_issue"],
        "https://github.com/lutaml/lutaml-rs/issues/138"
    );
    let entry = lookup("model.liquid").unwrap();
    assert_eq!(entry.status, CapabilityStatus::Partial);
    assert!(entry.scope.contains("Portable"));
    assert!(entry.scope.contains("Ruby host"));

    // Resolution: portable fallback chains are implemented; live Ruby registry
    // objects remain host-only.
    assert_eq!(
        lookup("model.type-context").unwrap().status,
        CapabilityStatus::Partial
    );
    assert_eq!(
        lookup("model.type-resolution").unwrap().status,
        CapabilityStatus::Supported
    );
    for (id, issue) in [
        ("collections", "98"),
        ("defaults", "143"),
        ("value-policy", "143"),
        ("render-nil", "143"),
        ("render-empty", "143"),
    ] {
        let row = inventory_row(id);
        assert_eq!(
            row["tracking_issue"],
            format!("https://github.com/lutaml/lutaml-rs/issues/{issue}"),
            "{id}"
        );
    }
    for id in ["register", "namespace", "type-substitution"] {
        let row = inventory_row(id);
        assert_eq!(row["status"], "passing", "{id}");
        assert_eq!(
            row["tracking_issue"], "https://github.com/lutaml/lutaml-rs/issues/98",
            "{id}"
        );
    }
    for (id, case) in [
        ("register", "register-resolution/register-one-json"),
        ("namespace", "register-resolution/namespace-one-xml"),
        ("type-substitution", "type-substitution/substitution-json"),
    ] {
        let evidence = &inventory_row(id)["promotion_evidence"];
        assert!(!evidence.is_null(), "{id}");
        assert!(
            evidence["corpus_cases"]
                .as_array()
                .unwrap()
                .iter()
                .any(|value| value == case),
            "{id}"
        );
    }
    assert_eq!(
        inventory_row("custom-collections")["status"],
        "ruby-host-only"
    );
    assert_eq!(
        inventory_row("register.runtime")["status"],
        "ruby-host-only"
    );
    assert_eq!(
        inventory_row("namespace.ruby-binding")["status"],
        "ruby-host-only"
    );
}

#[test]
fn refused_ruby_host_declarations_never_fall_back_silently() {
    for (key, value, clause) in [
        ("consolidation_map", json!({}), "model.consolidation"),
        (
            "organization",
            json!({"name": "groups"}),
            "model.organization",
        ),
        ("liquid", json!({"class": "Drop"}), "model.liquid"),
        ("contexts", json!(["custom"]), "model.type-context"),
    ] {
        let mut bundle = base_bundle();
        bundle["models"]["Example::Node@default"][key] = value;
        let error = load_error(&bundle);
        assert_eq!(error.reason, ErrorReason::UnsupportedMapping, "{key}");
        assert_eq!(error.refusal_clause(), Some(clause), "{key}");
    }
    // Imperative element order has a dedicated reason and clause.
    let mut bundle = base_bundle();
    bundle["models"]["Example::Node@default"]["attributes"][0]["element_order"] = json!(["value"]);
    let error = load_error(&bundle);
    assert_eq!(error.reason, ErrorReason::ImperativeElementOrder);
    assert_eq!(
        error.refusal_clause(),
        Some("model.imperative-element-order")
    );
    // Ordered XML mappings refuse executable callbacks: declarative
    // ordered_content is the supported route.
    let mut bundle = base_bundle();
    bundle["capabilities"] = json!(["json", "xml"]);
    bundle["models"]["Example::Node@default"]["mappings"]["xml"] = json!({
        "root": {"element": "node"},
        "ordered": true,
        "rules": [
            {"kind": "element", "name": ["value"], "to": "value",
             "namespace": {"mode": "inherit"}, "custom": {"to": "write_value"}}
        ]
    });
    let error = load_error(&bundle);
    assert_eq!(error.reason, ErrorReason::ImperativeElementOrder);
    assert_eq!(
        error.refusal_clause(),
        Some("model.imperative-element-order")
    );
    // Bundle-level runtime register and namespace binding objects refuse.
    for (key, clause) in [
        ("runtime_register", "model.runtime-register"),
        ("namespace_binding", "model.namespace-binding"),
    ] {
        let mut bundle = base_bundle();
        bundle[key] = json!({});
        let error = load_error(&bundle);
        assert_eq!(error.refusal_clause(), Some(clause), "{key}");
    }
}

#[test]
fn ruby_resolution_fixtures_resolve_as_ruby_does() {
    use lutaml_rs::contracts::TypeRef;
    let substitution = lutaml_rs::lml::load_bundle(
        include_bytes!("fixtures/type_substitution.json"),
        lutaml_rs::InputFormat::Json,
    )
    .unwrap();
    let person = &substitution.models["Person@default"];
    assert_eq!(
        person.attributes[0].value_type,
        TypeRef::Model {
            id: "EnhancedContactInfo@default".into()
        },
        "the bundle substitution rewrites the Person contact target"
    );
    assert!(substitution
        .models
        .contains_key("EnhancedContactInfo@default"));

    let register = lutaml_rs::lml::load_bundle(
        include_bytes!("fixtures/register_resolution.json"),
        lutaml_rs::InputFormat::Json,
    )
    .unwrap();
    let one = &register.models["Catalog::Item@one"];
    let two = &register.models["Catalog::Item@two"];
    assert_eq!(one.register, "one");
    assert_eq!(two.register, "two");
    assert_eq!(
        one.mappings.json.as_ref().unwrap().rules[0].key,
        vec!["original".to_string()]
    );
    assert_eq!(
        two.mappings.json.as_ref().unwrap().rules[0].key,
        vec!["second".to_string()]
    );
    let one_xml = one.mappings.xml.as_ref().unwrap();
    let two_xml = two.mappings.xml.as_ref().unwrap();
    assert_eq!(
        one_xml.namespace,
        lutaml_rs::contracts::Namespace::Uri {
            uri: "urn:one".into(),
            prefix: Some("a".into()),
            schema_location: None,
            element_form_default: None,
            attribute_form_default: None,
        }
    );
    assert_eq!(
        two_xml.namespace,
        lutaml_rs::contracts::Namespace::Uri {
            uri: "urn:two".into(),
            prefix: Some("b".into()),
            schema_location: None,
            element_form_default: None,
            attribute_form_default: None,
        }
    );
}

fn ordered_model() -> lutaml_rs::contracts::ModelDocument {
    serde_json::from_value(json!({
        "lml": 2,
        "model": "Ordered",
        "register": "default",
        "attributes": [
            {"name": "id", "type": {"kind": "builtin", "name": "string"}},
            {"name": "car", "type": {"kind": "builtin", "name": "string"},
             "collection": {"min": 0, "max": null}},
            {"name": "boat", "type": {"kind": "builtin", "name": "string"},
             "collection": {"min": 0, "max": null}},
            {"name": "note", "type": {"kind": "builtin", "name": "string"}}
        ],
        "ordered_content": {"member": "__lml_content", "version": 1},
        "mappings": {"xml": {
            "namespace": {"mode": "inherit"},
            "root": {"element": "ordered"},
            "rules": [
                {"kind": "attribute", "name": ["id"], "to": "id",
                 "namespace": {"mode": "inherit"}},
                {"kind": "element", "name": ["car"], "to": "car",
                 "namespace": {"mode": "inherit"}},
                {"kind": "element", "name": ["boat"], "to": "boat",
                 "namespace": {"mode": "inherit"}},
                {"kind": "element", "name": ["note"], "to": "note",
                 "namespace": {"mode": "inherit"}}
            ]
        }}
    }))
    .unwrap()
}

fn ordered_data() -> BTreeMap<String, NeutralValue> {
    BTreeMap::from([
        ("id".to_string(), NeutralValue::String("x".into())),
        (
            "car".to_string(),
            NeutralValue::Array(vec![
                NeutralValue::String("1".into()),
                NeutralValue::String("2".into()),
            ]),
        ),
        (
            "boat".to_string(),
            NeutralValue::Array(vec![NeutralValue::String("3".into())]),
        ),
        ("note".to_string(), NeutralValue::String("n".into())),
    ])
}

fn element(attribute: &str, index: u64) -> ContentToken {
    ContentToken::Element {
        attribute: attribute.into(),
        index,
    }
}

#[test]
fn ordered_content_validates_existing_indices_interleaving_and_literals() {
    use lutaml_rs::lml::validate_ordered_content;
    let model = ordered_model();
    let data = ordered_data();
    // Ruby lml_ordered_content_spec: existing indices may be referenced in any
    // order, with literal text/CDATA interleaved and attribute tokens leading.
    let tokens = vec![
        ContentToken::Attribute {
            attribute: "id".into(),
            index: 0,
        },
        element("car", 1),
        ContentToken::Text {
            source: TextSource::Literal {
                literal: "-".into(),
            },
        },
        ContentToken::Cdata {
            source: TextSource::Literal {
                literal: "raw".into(),
            },
        },
        element("boat", 0),
        element("car", 0),
        element("note", 0),
    ];
    validate_ordered_content(&model, &data, &tokens).unwrap();
}

#[test]
fn ordered_content_rejects_invalid_tokens_like_ruby() {
    use lutaml_rs::lml::validate_ordered_content;
    let model = ordered_model();
    let data = ordered_data();
    let complete = vec![
        element("car", 1),
        element("car", 0),
        element("boat", 0),
        element("note", 0),
    ];
    validate_ordered_content(&model, &data, &complete).unwrap();
    let rejected = |tokens: Vec<ContentToken>| {
        let error = validate_ordered_content(&model, &data, &tokens).unwrap_err();
        assert_eq!(
            error.reason,
            ErrorReason::InvalidOrderedContent,
            "{tokens:?}"
        );
        error
    };
    // Index past the member's values.
    rejected(vec![
        element("car", 2),
        element("car", 0),
        element("boat", 0),
        element("note", 0),
    ]);
    // Duplicate reference.
    rejected(vec![
        element("car", 1),
        element("car", 0),
        element("boat", 0),
        element("note", 0),
        element("car", 0),
    ]);
    // Unknown member.
    rejected(vec![
        element("nope", 0),
        element("car", 0),
        element("car", 1),
        element("boat", 0),
        element("note", 0),
    ]);
    // A scalar member only has index 0.
    rejected(vec![
        element("car", 0),
        element("car", 1),
        element("boat", 0),
        element("note", 1),
    ]);
    // Member text tokens do not match element rules (and vice versa).
    rejected(vec![
        ContentToken::Text {
            source: TextSource::Member {
                attribute: "car".into(),
                index: 0,
            },
        },
        element("car", 1),
        element("boat", 0),
        element("note", 0),
    ]);
    // Omitting a mapped member occurrence is refused, never dropped.
    rejected(vec![
        element("car", 0),
        element("car", 1),
        element("boat", 0),
    ]);
    // An attribute token naming an absent attribute is refused.
    let mut without_id = data.clone();
    without_id.remove("id");
    let error = validate_ordered_content(
        &model,
        &without_id,
        &[
            ContentToken::Attribute {
                attribute: "id".into(),
                index: 0,
            },
            element("car", 0),
            element("car", 1),
            element("boat", 0),
            element("note", 0),
        ],
    )
    .unwrap_err();
    assert_eq!(error.reason, ErrorReason::InvalidOrderedContent);
    // A model that does not declare ordered_content refuses token validation.
    let mut plain = ordered_model();
    plain.ordered_content = None;
    let error = validate_ordered_content(&plain, &data, &complete).unwrap_err();
    assert_eq!(error.reason, ErrorReason::InvalidOrderedContent);
}
