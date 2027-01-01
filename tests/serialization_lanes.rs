//! Serialization lane orchestration: XML plan execution over the neutral
//! tree, lane capability probes, lane adapters over the plan wire, and
//! refusal gates for unsupported shapes.

use lutaml_rs::contracts::BuiltinType;
use lutaml_rs::executor::{ExecutionError, Executor, HydratedValue, XmlDocument};
#[cfg(feature = "toml")]
use lutaml_rs::lanes::lane_refusals;
use lutaml_rs::lanes::{capabilities, capability, LaneFamily};
#[cfg(any(feature = "yaml", feature = "toml"))]
use lutaml_rs::plan::{AbsentAction, KvRow, RenderNil};
use lutaml_rs::plan::{
    Plan, PlanFormat, PlanGraph, ScalarType, XmlNamespaceForm, XmlRow, XmlRowKind,
};
use lutaml_rs::value::Value;

fn xml_plan_graph() -> PlanGraph {
    let uri = Some(XmlNamespaceForm::Exact {
        uri: "urn:root".into(),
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
            kind: XmlRowKind::Attribute,
            attribute: Some("code".into()),
            spelling: vec!["code".into()],
            ns: Some(XmlNamespaceForm::Exact {
                uri: "urn:x".into(),
                prefix: Some("x".into()),
            }),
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
        XmlRow {
            kind: XmlRowKind::CollectionNative,
            attribute: Some("tags".into()),
            spelling: vec!["tag".into()],
            ns: uri.clone(),
            value_type: Some(ScalarType::Builtin(BuiltinType::String)),
            ..XmlRow::default()
        },
        XmlRow {
            kind: XmlRowKind::Nested,
            attribute: Some("child".into()),
            spelling: vec!["child".into()],
            ns: uri.clone(),
            plan: Some("child@default".into()),
            ..XmlRow::default()
        },
        XmlRow {
            kind: XmlRowKind::ContentDeferred,
            attribute: Some("text".into()),
            value_type: Some(ScalarType::Builtin(BuiltinType::String)),
            ..XmlRow::default()
        },
    ];
    let child_rows = vec![XmlRow {
        kind: XmlRowKind::Scalar,
        attribute: Some("label".into()),
        spelling: vec!["label".into()],
        ns: uri,
        value_type: Some(ScalarType::Builtin(BuiltinType::String)),
        ..XmlRow::default()
    }];
    let mut graph = PlanGraph::new();
    graph.insert(
        "root@default",
        Plan::xml("Root@default", Some("default".into()), rows, None).with_root("root"),
    );
    graph.insert(
        "child@default",
        Plan::xml("Child@default", Some("default".into()), child_rows, None).with_root("child"),
    );
    graph.validate().unwrap();
    graph
}

fn xml_neutral_input() -> Value {
    Value::parse_json(
        r#"{
          "name":"root","namespace":"urn:root",
          "namespaces":{"":"urn:root","x":"urn:x"},
          "attributes":[
            {"name":"id","value":"7"},
            {"name":"code","prefix":"x","namespace":"urn:x","value":"C"}
          ],
          "content":[
            {"name":"name","namespace":"urn:root","content":["Widget"]},
            {"name":"tag","namespace":"urn:root","content":["a"]},
            {"name":"tag","namespace":"urn:root","content":["b"]},
            {"name":"child","namespace":"urn:root","content":[
              {"name":"label","namespace":"urn:root","content":["inner"]}
            ]},
            "body text"
          ]
        }"#,
    )
    .unwrap()
}

#[test]
fn lane_capability_probes_report_family_availability_and_vocabulary() {
    let caps = capabilities();
    assert_eq!(caps.len(), 7);
    assert_eq!(capability(PlanFormat::Xml).family, LaneFamily::Leptris);
    assert_eq!(capability(PlanFormat::Json).family, LaneFamily::Yeptris);
    assert_eq!(capability(PlanFormat::Yaml).family, LaneFamily::Yeptris);
    assert_eq!(capability(PlanFormat::Yamls).family, LaneFamily::Yeptris);
    assert_eq!(capability(PlanFormat::Jsonl).family, LaneFamily::Yeptris);
    assert_eq!(capability(PlanFormat::Toml).family, LaneFamily::Teptris);
    assert_eq!(capability(PlanFormat::Hash).family, LaneFamily::Host);
    assert_eq!(
        capability(PlanFormat::Xml).available,
        cfg!(feature = "leptris")
    );
    assert_eq!(
        capability(PlanFormat::Yaml).available,
        cfg!(feature = "yaml")
    );
    assert_eq!(
        capability(PlanFormat::Toml).available,
        cfg!(feature = "toml")
    );
    assert!(capability(PlanFormat::Hash).available);
    let xml = capability(PlanFormat::Xml);
    assert!(xml.supported_rows.contains(&"attribute"));
    assert!(xml.supported_rows.contains(&"nested"));
    assert!(xml.supported_rows.contains(&"spelling"));
    assert!(xml.refused_shapes.contains(&"xml.wildcard_any_row"));
    assert!(xml.refuses(lutaml_rs::plan::RefusalClause::XmlWildcardAnyRow));
}

#[test]
fn xml_plan_hydrates_attributes_namespaces_nesting_and_content() {
    let graph = xml_plan_graph();
    let input = xml_neutral_input();
    let hydrated = Executor::new()
        .hydrate(&graph, "root@default", &input)
        .unwrap();
    let root = hydrated.root_node();
    assert_eq!(root.value("id").and_then(HydratedValue::as_text), Some("7"));
    assert_eq!(
        root.value("code").and_then(HydratedValue::as_text),
        Some("C")
    );
    assert_eq!(
        root.value("name").and_then(HydratedValue::as_text),
        Some("Widget")
    );
    let tags = root
        .value("tags")
        .and_then(HydratedValue::as_array)
        .unwrap();
    let tags: Vec<_> = tags.iter().map(HydratedValue::as_text).collect();
    assert_eq!(tags, vec![Some("a"), Some("b")]);
    let child_id = root
        .value("child")
        .and_then(HydratedValue::as_model)
        .unwrap();
    assert_eq!(
        hydrated
            .node(child_id)
            .value("label")
            .and_then(HydratedValue::as_text),
        Some("inner")
    );
    assert_eq!(
        root.value("text").and_then(HydratedValue::as_text),
        Some("body text")
    );

    let emitted = Executor::new()
        .emit(&graph, "root@default", &hydrated)
        .unwrap();
    let document = XmlDocument::from_value(&emitted).unwrap();
    assert_eq!(document.root.name.local, "root");
    let id = document
        .root
        .attributes
        .iter()
        .find(|attribute| attribute.name.local == "id")
        .map(|attribute| attribute.value.as_str());
    assert_eq!(id, Some("7"));
    let child = document
        .root
        .child_elements()
        .find(|element| element.name.local == "child")
        .unwrap();
    assert!(child.text_content().is_empty());
    assert_eq!(child.child_elements().count(), 1);

    // Emitting and re-hydrating preserves the hydrated field values.
    let reparsed = Executor::new()
        .hydrate(&graph, "root@default", &emitted)
        .unwrap();
    assert_eq!(
        reparsed
            .root_node()
            .value("name")
            .and_then(HydratedValue::as_text),
        Some("Widget")
    );
    assert_eq!(
        reparsed
            .root_node()
            .value("tags")
            .and_then(HydratedValue::as_array)
            .map(|items| items.len()),
        Some(2)
    );
}

#[test]
fn xml_namespace_rows_bind_by_uri_and_refuse_mismatched_namespaces() {
    let rows = vec![XmlRow {
        kind: XmlRowKind::Scalar,
        attribute: Some("name".into()),
        spelling: vec!["name".into()],
        ns: Some(XmlNamespaceForm::Exact {
            uri: "urn:other".into(),
            prefix: None,
        }),
        value_type: Some(ScalarType::Builtin(BuiltinType::String)),
        ..XmlRow::default()
    }];
    let mut graph = PlanGraph::new();
    graph.insert("p", Plan::xml("P", None, rows, None));
    graph.validate().unwrap();
    let input = Value::parse_json(
        r#"{"name":"root","namespace":"urn:root","content":[
             {"name":"name","namespace":"urn:other","content":["matched"]}
           ]}"#,
    )
    .unwrap();
    let hydrated = Executor::new().hydrate(&graph, "p", &input).unwrap();
    assert_eq!(
        hydrated
            .root_node()
            .value("name")
            .and_then(HydratedValue::as_text),
        Some("matched")
    );
    let mismatch = Value::parse_json(
        r#"{"name":"root","namespace":"urn:root","content":[
             {"name":"name","namespace":"urn:root","content":["nope"]}
           ]}"#,
    )
    .unwrap();
    let hydrated = Executor::new().hydrate(&graph, "p", &mismatch).unwrap();
    assert!(hydrated.root_node().value("name").is_none());
}

#[test]
fn xml_refusal_gates_reject_unsupported_rows_cleanly() {
    let wildcard = XmlRow {
        kind: XmlRowKind::WildcardAny,
        attribute: Some("any".into()),
        ..XmlRow::default()
    };
    let spelling = XmlRow {
        kind: XmlRowKind::Spelling,
        attribute: Some("a".into()),
        spelling: vec!["a".into(), "alias".into()],
        ..XmlRow::default()
    };
    let mut graph = PlanGraph::new();
    graph.insert(
        "bad",
        Plan::xml("Bad", None, vec![wildcard, spelling], None),
    );
    graph.validate().unwrap();
    let error = Executor::new()
        .hydrate(
            &graph,
            "bad",
            &Value::object([("name", Value::string("Bad"))]),
        )
        .unwrap_err();
    assert!(error.is_refusal(), "{error}");
    assert!(matches!(error, ExecutionError::Refusal(_)));
    let serialization = graph.xml_serialization_refusals();
    assert!(serialization.iter().any(|refusal| matches!(
        refusal,
        lutaml_rs::plan::Refusal::XmlRowNotSerializable { .. }
    )));
}

#[cfg(any(feature = "yaml", feature = "toml"))]
fn kv_rows() -> Vec<KvRow> {
    vec![
        KvRow::Scalar {
            wire: "name".into(),
            attribute: "name".into(),
            scalar_type: ScalarType::Builtin(BuiltinType::String),
            collection: false,
            absent_action: AbsentAction::Set,
            default: None,
            empty_collection_default: false,
            render_nil: RenderNil::Omit,
            render_empty: RenderNil::Omit,
            custom: None,
            render_default: false,
            value_map: None,

            when_attribute: Default::default(),
            unmatched: Default::default(),
        },
        KvRow::Scalar {
            wire: "count".into(),
            attribute: "count".into(),
            scalar_type: ScalarType::Builtin(BuiltinType::Integer),
            collection: false,
            absent_action: AbsentAction::Set,
            default: None,
            empty_collection_default: false,
            render_nil: RenderNil::Omit,
            render_empty: RenderNil::Omit,
            custom: None,
            render_default: false,
            value_map: None,

            when_attribute: Default::default(),
            unmatched: Default::default(),
        },
        KvRow::Scalar {
            wire: "tags".into(),
            attribute: "tags".into(),
            scalar_type: ScalarType::Builtin(BuiltinType::String),
            collection: true,
            absent_action: AbsentAction::Set,
            default: None,
            empty_collection_default: false,
            render_nil: RenderNil::Omit,
            render_empty: RenderNil::Omit,
            custom: None,
            render_default: false,
            value_map: None,

            when_attribute: Default::default(),
            unmatched: Default::default(),
        },
    ]
}

#[cfg(any(feature = "yaml", feature = "toml"))]
fn kv_graph(format: PlanFormat) -> PlanGraph {
    let mut graph = PlanGraph::new();
    graph.insert("record", Plan::kv(format, "Record", None, kv_rows(), None));
    graph.validate().unwrap();
    graph
}

#[cfg(feature = "yaml")]
#[test]
fn yeptris_json_and_yaml_lanes_match_the_reference_executor() {
    let executor = Executor::new();
    let json_graph = kv_graph(PlanFormat::Json);
    let reference = Value::parse_json(r#"{"name":"Ada","count":"36","tags":["x","y"]}"#).unwrap();
    let expected = executor.hydrate(&json_graph, "record", &reference).unwrap();
    let hydrated = executor
        .hydrate_lane(
            &json_graph,
            "record",
            br#"{"name":"Ada","count":36,"tags":["x","y"]}"#,
        )
        .unwrap();
    assert_eq!(hydrated, expected);
    let bytes = executor
        .emit_lane(&json_graph, "record", &hydrated)
        .unwrap();
    let emitted = Value::parse_json(std::str::from_utf8(&bytes).unwrap()).unwrap();
    assert_eq!(
        emitted,
        executor.emit(&json_graph, "record", &hydrated).unwrap()
    );

    let yaml_graph = kv_graph(PlanFormat::Yaml);
    let yaml_hydrated = executor
        .hydrate_lane(
            &yaml_graph,
            "record",
            b"name: Ada\ncount: 36\ntags:\n  - x\n  - y\n",
        )
        .unwrap();
    assert_eq!(
        yaml_hydrated
            .root_node()
            .value("name")
            .and_then(HydratedValue::as_text),
        Some("Ada")
    );
    assert_eq!(
        yaml_hydrated
            .root_node()
            .value("count")
            .and_then(HydratedValue::as_text),
        Some("36")
    );
    let yaml_bytes = executor
        .emit_lane(&yaml_graph, "record", &yaml_hydrated)
        .unwrap();
    let yaml_text = std::str::from_utf8(&yaml_bytes).unwrap();
    assert!(yaml_text.contains("name: Ada"), "{yaml_text}");
    let round_trip = executor
        .hydrate_lane(&yaml_graph, "record", &yaml_bytes)
        .unwrap();
    assert_eq!(round_trip, yaml_hydrated);
}

#[cfg(feature = "toml")]
#[test]
fn teptris_toml_lane_hydrates_emits_and_refuses_null_shapes() {
    use lutaml_rs::contracts::TypeBindings;

    let executor = Executor::new();
    let graph = kv_graph(PlanFormat::Toml);
    let hydrated = executor
        .hydrate_lane(
            &graph,
            "record",
            b"name = \"Ada\"\ncount = 36\ntags = [\"x\", \"y\"]\n",
        )
        .unwrap();
    assert_eq!(
        hydrated
            .root_node()
            .value("count")
            .and_then(HydratedValue::as_text),
        Some("36")
    );
    let bytes = executor.emit_lane(&graph, "record", &hydrated).unwrap();
    let text = std::str::from_utf8(&bytes).unwrap();
    assert!(
        text.contains("name = 'Ada'") || text.contains("name = \"Ada\""),
        "{text}"
    );
    let round_trip = executor.hydrate_lane(&graph, "record", &bytes).unwrap();
    assert_eq!(round_trip, hydrated);

    let mut rows = kv_rows();
    if let KvRow::Scalar { render_nil, .. } = &mut rows[0] {
        *render_nil = RenderNil::AsNil;
    }
    let mut bad = PlanGraph::new();
    bad.insert(
        "record",
        Plan::kv(PlanFormat::Toml, "Record", None, rows, None),
    );
    bad.validate().unwrap();
    let refusals = lane_refusals(bad.plan("record").unwrap(), &TypeBindings::new());
    assert!(refusals
        .iter()
        .any(|refusal| matches!(refusal, lutaml_rs::plan::Refusal::UnsupportedShape { .. })));
    let error = executor
        .hydrate_lane(&bad, "record", b"name = \"Ada\"\ncount = 1\ntags = []\n")
        .unwrap_err();
    assert!(error.is_refusal(), "{error}");
}

#[cfg(feature = "leptris")]
#[test]
fn leptris_xml_lane_hydrates_and_emits_xml_bytes() {
    let executor = Executor::new();
    let graph = xml_plan_graph();
    let xml = br#"<root xmlns="urn:root" id="7" xmlns:x="urn:x" x:code="C"><name>Widget</name><tag>a</tag><tag>b</tag><child><label>inner</label></child>body text</root>"#;
    let hydrated = executor.hydrate_lane(&graph, "root@default", xml).unwrap();
    let root = hydrated.root_node();
    assert_eq!(
        root.value("name").and_then(HydratedValue::as_text),
        Some("Widget")
    );
    assert_eq!(
        root.value("code").and_then(HydratedValue::as_text),
        Some("C")
    );
    let bytes = executor
        .emit_lane(&graph, "root@default", &hydrated)
        .unwrap();
    let text = std::str::from_utf8(&bytes).unwrap();
    assert!(text.contains("<root"), "{text}");
    assert!(text.contains("Widget"), "{text}");
    let round_trip = executor
        .hydrate_lane(&graph, "root@default", &bytes)
        .unwrap();
    assert_eq!(
        round_trip
            .root_node()
            .value("name")
            .and_then(HydratedValue::as_text),
        Some("Widget")
    );
    assert_eq!(
        round_trip
            .root_node()
            .value("tags")
            .and_then(HydratedValue::as_array)
            .map(|items| items.len()),
        Some(2)
    );
}

#[cfg(feature = "generator")]
#[test]
fn portable_xml_plan_synthesis_compiles_mappings_and_namespaces() {
    use lutaml_rs::portable::PortableDeclaration;

    let contract = std::fs::read_to_string("tests/fixtures/portable/contract_bundle.json")
        .expect("contract fixture");
    let declaration = PortableDeclaration::load_json(&contract).unwrap();
    let graph = declaration.plan_graph(PlanFormat::Xml).unwrap();
    let plan = graph.plan("Example::Node@default").unwrap();
    assert_eq!(plan.format, PlanFormat::Xml);
    assert_eq!(plan.root_element_name(), "node");
    assert!(plan
        .xml_rows()
        .unwrap()
        .iter()
        .any(|row| row.kind == XmlRowKind::Nested
            && row.plan.as_deref() == Some("Example::Node@default")));

    let namespaces =
        std::fs::read_to_string("tests/fixtures/portable/effective_namespace_bundle.json")
            .expect("namespace fixture");
    let declaration = PortableDeclaration::load_json(&namespaces).unwrap();
    let graph = declaration.plan_graph(PlanFormat::Xml).unwrap();
    let host = graph
        .plan("LmlEffectiveNamespaceFixtures::Host@default")
        .unwrap();
    assert!(host.xml_rows().unwrap().iter().any(|row| {
        row.attribute.as_deref() == Some("typed_element")
            && matches!(
                &row.ns,
                Some(XmlNamespaceForm::Exact { uri, prefix })
                    if uri == "urn:lml:other" && prefix.as_deref() == Some("o")
            )
    }));
    let attr_host = graph
        .plan("LmlEffectiveNamespaceFixtures::AttrQualifiedHost@default")
        .unwrap();
    assert!(attr_host.xml_rows().unwrap().iter().any(|row| {
        row.kind == XmlRowKind::Attribute
            && row.attribute.as_deref() == Some("attr")
            && matches!(
                &row.ns,
                Some(XmlNamespaceForm::Exact { uri, prefix })
                    if uri == "urn:lml:attrq" && prefix.as_deref() == Some("a")
            )
    }));
}

#[cfg(feature = "generator")]
#[test]
fn portable_materialization_refuses_a_default_violating_value_type_facets() {
    use lutaml_rs::contracts::{ErrorReason, TypeBinding, TypeBindings};
    use lutaml_rs::portable::{MaterializeOptions, PortableDeclaration};

    let mut raw: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string("tests/fixtures/portable/value_types_bundle.json")
            .expect("value types fixture"),
    )
    .unwrap();
    let account = raw["models"]
        .as_object_mut()
        .unwrap()
        .values_mut()
        .find(|model| model["model"] == "LmlValueTypeExportFixtures::Account")
        .unwrap();
    for attribute in account["attributes"].as_array_mut().unwrap() {
        if attribute["name"] == "limit" {
            attribute["default"]["value"] = serde_json::json!(-1);
        }
    }
    let declaration = PortableDeclaration::load_json(&raw.to_string()).unwrap();
    let mut type_bindings = TypeBindings::new();
    for id in [
        "LmlValueTypeExportFixtures::SlugType@default",
        "LmlValueTypeExportFixtures::CountType@default",
    ] {
        type_bindings.insert(
            id.to_owned(),
            TypeBinding {
                rust_type: "String".into(),
                codec: None,
            },
        );
    }
    let error = declaration
        .materialize_with(&MaterializeOptions { type_bindings })
        .unwrap_err();
    assert_eq!(error.reason, ErrorReason::NonSerializableDefault);
    assert!(error.detail.as_deref().unwrap().contains("limit"));
}

#[cfg(feature = "generator")]
#[test]
fn portable_hook_refusal_names_the_keyed_rule() {
    use lutaml_rs::contracts::ErrorReason;
    use lutaml_rs::portable::{MaterializeOptions, PortableRuntime};

    let text = std::fs::read_to_string("tests/fixtures/portable/serialization_hooks_bundle.json")
        .expect("hook fixture");
    let declaration = lutaml_rs::portable::PortableDeclaration::load_json(&text).unwrap();
    let runtime = PortableRuntime::new(declaration, MaterializeOptions::default()).unwrap();
    let error = runtime
        .round_trip_json(
            "LmlSerializationHookFixtures::Measure@default",
            r#"{"amount":1}"#,
        )
        .unwrap_err();
    assert_eq!(error.reason, ErrorReason::CustomSerialization);
    assert_eq!(error.attribute.as_deref(), Some("category"));
}

#[test]
fn lane_unavailable_refuses_without_env_switching() {
    if cfg!(feature = "leptris") {
        return;
    }
    let executor = Executor::new();
    let graph = xml_plan_graph();
    let error = executor
        .hydrate_lane(&graph, "root@default", b"<root/>")
        .unwrap_err();
    assert!(matches!(
        error,
        ExecutionError::LaneUnavailable {
            format: PlanFormat::Xml,
            lane: "leptris"
        }
    ));
}
