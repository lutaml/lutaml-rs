//! Ruby #176 serialization mapping profiles over compiled Rust plans.
#![cfg(feature = "generator")]

use lutaml_rs::contracts::{KeyMapping, KeyRule, XmlMapping, XmlRule, XmlRuleKind};
use lutaml_rs::executor::Executor;
use lutaml_rs::plan::PlanFormat;
use lutaml_rs::portable::profiles::{ProfileError, ProfileMapping, SerializationProfiles};
use lutaml_rs::portable::PortableDeclaration;
use lutaml_rs::value::Value;
use serde_json::json;

fn bundle_json() -> serde_json::Value {
    json!({
        "lml_bundle": 1,
        "roots": ["Profile::Employee@default", "Profile::Person@default", "Profile::Record@default"],
        "models": {
            "Profile::Person@default": {
                "lml": 2, "model": "Profile::Person", "register": "default",
                "attributes": [
                    {"name": "name", "type": {"kind": "builtin", "name": "string"}},
                    {"name": "email", "type": {"kind": "builtin", "name": "string"}},
                    {"name": "internal_id", "type": {"kind": "builtin", "name": "string"}}
                ],
                "mappings": {
                    "json": {"rules": [
                        {"key": ["name"], "to": "name"},
                        {"key": ["email"], "to": "email"},
                        {"key": ["internal_id"], "to": "internal_id"}
                    ]},
                    "yaml": {"rules": [
                        {"key": ["name"], "to": "name"},
                        {"key": ["email"], "to": "email"}
                    ]}
                }
            },
            "Profile::Badge@default": {
                "lml": 2, "model": "Profile::Badge", "register": "default",
                "attributes": [
                    {"name": "code", "type": {"kind": "builtin", "name": "string"}}
                ],
                "mappings": {
                    "json": {"rules": [{"key": ["code"], "to": "code"}]}
                }
            },
            "Profile::Employee@default": {
                "lml": 2, "model": "Profile::Employee", "register": "default",
                "attributes": [
                    {"name": "name", "type": {"kind": "builtin", "name": "string"}},
                    {"name": "badge", "type": {"kind": "model", "id": "Profile::Badge@default"}}
                ],
                "mappings": {
                    "json": {"rules": [
                        {"key": ["name"], "to": "name"},
                        {"key": ["badge"], "to": "badge"}
                    ]}
                }
            },
            "Profile::Record@default": {
                "lml": 2, "model": "Profile::Record", "register": "default",
                "attributes": [
                    {"name": "name", "type": {"kind": "builtin", "name": "string"}},
                    {"name": "email", "type": {"kind": "builtin", "name": "string"}}
                ],
                "mappings": {
                    "xml": {
                        "root": {"element": "record"},
                        "rules": [
                            {"kind": "element", "name": ["name"], "to": "name"},
                            {"kind": "element", "name": ["email"], "to": "email"}
                        ]
                    }
                }
            }
        },
        "value_types": {},
        "capabilities": ["json", "xml", "yaml"]
    })
}

fn key_mapping(rules: &[(&str, &str)]) -> KeyMapping {
    KeyMapping {
        rules: rules
            .iter()
            .map(|(key, to)| KeyRule {
                key: vec![(*key).to_owned()],
                to: (*to).to_owned(),
                ..Default::default()
            })
            .collect(),
        ..Default::default()
    }
}

fn declaration() -> PortableDeclaration {
    PortableDeclaration::load_json(&bundle_json().to_string()).unwrap()
}

fn emit(graph: &lutaml_rs::plan::PlanGraph, input: serde_json::Value) -> Value {
    let executor = Executor::new();
    let value = Value::parse_json(&input.to_string()).unwrap();
    let hydrated = executor
        .hydrate(graph, "Profile::Person@default", &value)
        .unwrap();
    executor
        .emit(graph, "Profile::Person@default", &hydrated)
        .unwrap()
}

#[test]
fn profiles_select_per_call_and_isolate_the_base_mapping() {
    let declaration = declaration();
    let bundle = declaration.bundle();
    let mut profiles = SerializationProfiles::new();
    profiles
        .declare(
            "Profile::Person@default",
            "compact",
            PlanFormat::Json,
            ProfileMapping::Key(key_mapping(&[("name", "name")])),
        )
        .unwrap();
    profiles
        .declare(
            "Profile::Person@default",
            "public",
            PlanFormat::Yaml,
            ProfileMapping::Key(key_mapping(&[("full_name", "name")])),
        )
        .unwrap();
    assert_eq!(
        profiles.names("Profile::Person@default", PlanFormat::Json),
        vec!["compact"]
    );
    assert_eq!(
        profiles.names("Profile::Person@default", PlanFormat::Yaml),
        vec!["public"]
    );
    assert!(profiles
        .names("Profile::Person@default", PlanFormat::Toml)
        .is_empty());

    let base = profiles
        .plan_graph_for(bundle, PlanFormat::Json, "Profile::Person@default", None)
        .unwrap();
    assert_eq!(
        emit(
            &base,
            json!({"name": "Ed", "email": "ed@example.com", "internal_id": "42"})
        )
        .to_json(),
        r#"{"name":"Ed","email":"ed@example.com","internal_id":"42"}"#
    );

    let compact = profiles
        .plan_graph_for(
            bundle,
            PlanFormat::Json,
            "Profile::Person@default",
            Some("compact"),
        )
        .unwrap();
    assert_eq!(
        emit(&compact, json!({"name": "Ed"})).to_json(),
        r#"{"name":"Ed"}"#
    );

    // The base plan and declaration stay untouched after profile calls.
    let base = profiles
        .plan_graph_for(bundle, PlanFormat::Json, "Profile::Person@default", None)
        .unwrap();
    assert_eq!(
        emit(
            &base,
            json!({"name": "Ed", "email": "ed@example.com", "internal_id": "42"})
        )
        .to_json(),
        r#"{"name":"Ed","email":"ed@example.com","internal_id":"42"}"#
    );

    // YAML profile selection is independent per format.
    let public = profiles
        .plan_graph_for(
            bundle,
            PlanFormat::Yaml,
            "Profile::Person@default",
            Some("public"),
        )
        .unwrap();
    let executor = Executor::new();
    let input = Value::parse_json(r#"{"full_name":"Ed"}"#).unwrap();
    let hydrated = executor
        .hydrate(&public, "Profile::Person@default", &input)
        .unwrap();
    let emitted = executor
        .emit(&public, "Profile::Person@default", &hydrated)
        .unwrap();
    assert_eq!(emitted.to_json(), r#"{"full_name":"Ed"}"#);

    // Re-declaring replaces the profile.
    profiles
        .declare(
            "Profile::Person@default",
            "compact",
            PlanFormat::Json,
            ProfileMapping::Key(key_mapping(&[("codename", "name")])),
        )
        .unwrap();
    let compact = profiles
        .plan_graph_for(
            bundle,
            PlanFormat::Json,
            "Profile::Person@default",
            Some("compact"),
        )
        .unwrap();
    assert_eq!(
        emit(&compact, json!({"codename": "Ed"})).to_json(),
        r#"{"codename":"Ed"}"#
    );

    // Removing a profile requires the matching format.
    assert!(!profiles.remove("Profile::Person@default", "compact", PlanFormat::Yaml));
    assert!(profiles.remove("Profile::Person@default", "compact", PlanFormat::Json));
    assert!(profiles
        .resolve("Profile::Person@default", PlanFormat::Json, "compact")
        .is_err());
}

#[test]
fn unknown_profiles_and_wrong_mapping_classes_match_ruby_errors() {
    let declaration = declaration();
    let bundle = declaration.bundle();
    let profiles = SerializationProfiles::new();
    let error = profiles
        .plan_graph_for(
            bundle,
            PlanFormat::Json,
            "Profile::Person@default",
            Some("nope"),
        )
        .unwrap_err();
    assert_eq!(
        error.detail.as_deref(),
        Some(
            "unknown json mapping profile :nope — declare it with `json :nope do ... end` or wire it with `mapping :nope, mapping`"
        )
    );
    assert_eq!(error.model_id.as_deref(), Some("Profile::Person@default"));
    assert_eq!(error.format.as_deref(), Some("json"));

    let mut profiles = SerializationProfiles::new();
    let error = profiles
        .declare(
            "Profile::Person@default",
            "bad",
            PlanFormat::Json,
            ProfileMapping::Xml(XmlMapping::default()),
        )
        .unwrap_err();
    assert!(matches!(error, ProfileError::InvalidMapping { .. }));
    assert!(error
        .to_string()
        .contains("mapping must be a Json::Mapping mapping, got XmlMapping"));

    // A profile declared for YAML is unknown when selected for JSON.
    profiles
        .declare(
            "Profile::Person@default",
            "public",
            PlanFormat::Yaml,
            ProfileMapping::Key(key_mapping(&[("full_name", "name")])),
        )
        .unwrap();
    let error = profiles
        .resolve("Profile::Person@default", PlanFormat::Json, "public")
        .unwrap_err();
    assert!(matches!(error, ProfileError::UnknownMapping { .. }));

    // The base mapping is returned when no profile is selected.
    let base = key_mapping(&[("name", "name")]);
    assert_eq!(
        profiles
            .mapping_for(
                "Profile::Person@default",
                PlanFormat::Json,
                None,
                ProfileMapping::Key(base.clone())
            )
            .unwrap(),
        ProfileMapping::Key(base)
    );
}

#[test]
fn child_models_keep_their_base_mapping_and_xml_profiles_compile() {
    let declaration = declaration();
    let bundle = declaration.bundle();
    let mut profiles = SerializationProfiles::new();
    profiles
        .declare(
            "Profile::Employee@default",
            "slim",
            PlanFormat::Json,
            ProfileMapping::Key(key_mapping(&[("name", "name")])),
        )
        .unwrap();
    profiles
        .declare(
            "Profile::Employee@default",
            "with_badge",
            PlanFormat::Json,
            ProfileMapping::Key(key_mapping(&[("name", "name"), ("badge", "badge")])),
        )
        .unwrap();
    let executor = Executor::new();
    let slim = profiles
        .plan_graph_for(
            bundle,
            PlanFormat::Json,
            "Profile::Employee@default",
            Some("slim"),
        )
        .unwrap();
    let input = Value::parse_json(r#"{"name":"Ed"}"#).unwrap();
    let hydrated = executor
        .hydrate(&slim, "Profile::Employee@default", &input)
        .unwrap();
    let emitted = executor
        .emit(&slim, "Profile::Employee@default", &hydrated)
        .unwrap();
    assert_eq!(emitted.to_json(), r#"{"name":"Ed"}"#);

    let with_badge = profiles
        .plan_graph_for(
            bundle,
            PlanFormat::Json,
            "Profile::Employee@default",
            Some("with_badge"),
        )
        .unwrap();
    let input = Value::parse_json(r#"{"name":"Ed","badge":{"code":"B1"}}"#).unwrap();
    let hydrated = executor
        .hydrate(&with_badge, "Profile::Employee@default", &input)
        .unwrap();
    let emitted = executor
        .emit(&with_badge, "Profile::Employee@default", &hydrated)
        .unwrap();
    assert_eq!(emitted.to_json(), r#"{"name":"Ed","badge":{"code":"B1"}}"#);

    // XML profile with its own root element and attribute rule.
    let xml = XmlMapping {
        root: Some(lutaml_rs::contracts::XmlRoot {
            element: "registry-entry".into(),
            mixed: None,
            metadata: Default::default(),
        }),
        rules: vec![XmlRule {
            kind: XmlRuleKind::Attribute,
            name: Some(vec!["name".into()]),
            to: "name".into(),
            ..Default::default()
        }],
        ..Default::default()
    };
    profiles
        .declare(
            "Profile::Record@default",
            "registry",
            PlanFormat::Xml,
            ProfileMapping::Xml(xml),
        )
        .unwrap();
    let graph = profiles
        .plan_graph_for(
            bundle,
            PlanFormat::Xml,
            "Profile::Record@default",
            Some("registry"),
        )
        .unwrap();
    let plan = graph.plan("Profile::Record@default").unwrap();
    assert_eq!(plan.root.as_deref(), Some("registry-entry"));
    assert_eq!(plan.xml_rows().unwrap().len(), 1);
    assert_eq!(
        plan.xml_rows().unwrap()[0].kind,
        lutaml_rs::plan::XmlRowKind::Attribute
    );

    let base = profiles
        .plan_graph_for(bundle, PlanFormat::Xml, "Profile::Record@default", None)
        .unwrap();
    let base_plan = base.plan("Profile::Record@default").unwrap();
    assert_eq!(base_plan.root.as_deref(), Some("record"));
    assert_eq!(base_plan.xml_rows().unwrap().len(), 2);
}

#[test]
fn hash_jsonl_and_yamls_profiles_compile_their_own_mappings() {
    let declaration = declaration();
    let bundle = declaration.bundle();
    let mut profiles = SerializationProfiles::new();
    profiles
        .declare(
            "Profile::Person@default",
            "only_name",
            PlanFormat::Hash,
            ProfileMapping::Key(key_mapping(&[("name", "name")])),
        )
        .unwrap();
    profiles
        .declare(
            "Profile::Person@default",
            "line_name",
            PlanFormat::Jsonl,
            ProfileMapping::Key(key_mapping(&[("line_name", "name")])),
        )
        .unwrap();
    profiles
        .declare(
            "Profile::Person@default",
            "doc_name",
            PlanFormat::Yamls,
            ProfileMapping::Key(key_mapping(&[("doc_name", "name")])),
        )
        .unwrap();
    assert_eq!(
        profiles.names("Profile::Person@default", PlanFormat::Hash),
        vec!["only_name"]
    );
    assert_eq!(
        profiles.names("Profile::Person@default", PlanFormat::Jsonl),
        vec!["line_name"]
    );
    assert_eq!(
        profiles.names("Profile::Person@default", PlanFormat::Yamls),
        vec!["doc_name"]
    );

    // A Hash profile compiles a real plan over the hash mapping slot and
    // executes through the host plan lane.
    let hash = profiles
        .plan_graph_for(
            bundle,
            PlanFormat::Hash,
            "Profile::Person@default",
            Some("only_name"),
        )
        .unwrap();
    let executor = Executor::new();
    let input = Value::parse_json(r#"{"name":"Ed"}"#).unwrap();
    let hydrated = executor
        .hydrate(&hash, "Profile::Person@default", &input)
        .unwrap();
    let emitted = executor
        .emit(&hash, "Profile::Person@default", &hydrated)
        .unwrap();
    assert_eq!(emitted.to_json(), r#"{"name":"Ed"}"#);

    // The base Hash plan still carries the full JSON mapping.
    let base = profiles
        .plan_graph_for(bundle, PlanFormat::Hash, "Profile::Person@default", None)
        .unwrap();
    let input =
        Value::parse_json(r#"{"name":"Ed","email":"ed@example.com","internal_id":"42"}"#).unwrap();
    let hydrated = executor
        .hydrate(&base, "Profile::Person@default", &input)
        .unwrap();
    let emitted = executor
        .emit(&base, "Profile::Person@default", &hydrated)
        .unwrap();
    assert_eq!(
        emitted.to_json(),
        r#"{"name":"Ed","email":"ed@example.com","internal_id":"42"}"#
    );

    // JSONL and YAMLS profiles compile their separate mapping slots.
    let wires = |graph: &lutaml_rs::plan::PlanGraph| -> Vec<String> {
        let rows = serde_json::to_value(
            graph
                .plan("Profile::Person@default")
                .unwrap()
                .kv_rows()
                .unwrap(),
        )
        .unwrap();
        rows.as_array()
            .unwrap()
            .iter()
            .map(|row| row["wire"].as_str().unwrap().to_owned())
            .collect()
    };
    let jsonl = profiles
        .plan_graph_for(
            bundle,
            PlanFormat::Jsonl,
            "Profile::Person@default",
            Some("line_name"),
        )
        .unwrap();
    assert_eq!(wires(&jsonl), vec!["line_name"]);
    let yamls = profiles
        .plan_graph_for(
            bundle,
            PlanFormat::Yamls,
            "Profile::Person@default",
            Some("doc_name"),
        )
        .unwrap();
    assert_eq!(wires(&yamls), vec!["doc_name"]);
    // Their base plans keep the json/yaml twin mappings.
    let base_jsonl = profiles
        .plan_graph_for(bundle, PlanFormat::Jsonl, "Profile::Person@default", None)
        .unwrap();
    assert_eq!(wires(&base_jsonl), vec!["name", "email", "internal_id"]);

    // Unknown Hash profiles name the Ruby `hsh` DSL.
    let error = profiles
        .plan_graph_for(
            bundle,
            PlanFormat::Hash,
            "Profile::Person@default",
            Some("nope"),
        )
        .unwrap_err();
    assert!(error.detail.as_deref().unwrap().contains("hsh :nope"));
}
