use lutaml_rs::contracts::{BuiltinType, CustomSerialization, UnmatchedPolicy};
use lutaml_rs::plan::{
    inspect_wire, ChildMapPath, KvRow, Plan, PlanBlob, PlanBuilder, PlanCache, PlanError,
    PlanFormat, PlanGraph, PlanGraphBuilder, PlanWireFormat, PolymorphicMap, RenderNil, ScalarType,
    UnmappedRow, XmlNamespaceForm, XmlRow, XmlRowKind, PLAN_BINARY_MAGIC, PLAN_GRAPH_WIRE_SCHEMA,
    PLAN_VERSION, PLAN_WIRE_SCHEMA, PLAN_WIRE_VERSION,
};
use lutaml_rs::value::Value as DocValue;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

fn fixture(relative: &str) -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(relative);
    std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("cannot read fixture {}: {error}", path.display()))
}

fn expressir_graph() -> PlanGraph {
    PlanGraph::from_json(&fixture("bench/fixtures/expressir_plan.json")).unwrap()
}

fn rich_graph() -> PlanGraph {
    let mut scalar = KvRow::scalar("name", "name", BuiltinType::String)
        .with_collection(true)
        .with_default(DocValue::object([
            (
                "b",
                DocValue::number("123456789012345678901234567890.000100"),
            ),
            (
                "a",
                DocValue::array([
                    DocValue::null(),
                    DocValue::boolean(true),
                    DocValue::string("exact \"quoted\"\nvalue"),
                ]),
            ),
        ]))
        .with_render_nil(RenderNil::AsEmpty)
        .with_render_empty(RenderNil::AsNil)
        .with_render_default(true)
        .with_custom(CustomSerialization {
            from: Some("read_name".into()),
            to: Some("write_name".into()),
        })
        .with_value_map(BTreeMap::from([
            ("nil".to_owned(), DocValue::string("empty")),
            ("omitted".to_owned(), DocValue::boolean(false)),
        ]))
        .with_when_attribute(BTreeMap::from([("kind".to_owned(), "named".to_owned())]))
        .with_unmatched_policy(UnmatchedPolicy::Raise);
    // Exercise every optional scalar field once more through builder helpers.
    scalar = scalar.with_absent_action(lutaml_rs::plan::AbsentAction::Walk);
    let long_scalar = KvRow::scalar("count", "count", ScalarType::Custom("Type::Count".into()))
        .with_default(DocValue::number("-9007199254740993.5e+10"))
        .with_absent_action(lutaml_rs::plan::AbsentAction::Skip);
    let poly = PolymorphicMap {
        discriminator: "type".into(),
        cases: BTreeMap::from([
            ("alpha".to_owned(), "Rich::Alpha@default".to_owned()),
            ("beta".to_owned(), "Rich::Beta@default".to_owned()),
        ]),
        fallthrough: Some("Rich::Alpha@default".into()),
    };
    let model = KvRow::model("children", "children", "Rich::Alpha@default")
        .with_collection(true)
        .with_polymorphic_map(poly)
        .with_scalar_members([BuiltinType::String])
        .with_default(DocValue::string("fallback"));
    let child_map = KvRow::child_map("entries", "entries")
        .with_child_plan("Rich::Alpha@default", "Rich::Alpha")
        .with_child_mappings(BTreeMap::from([
            ("id".to_owned(), ChildMapPath::Key),
            ("meta".to_owned(), ChildMapPath::Value),
            ("deep".to_owned(), ChildMapPath::from_slice(&["a", "b"])),
        ]))
        .with_render_nil(RenderNil::AsNil);
    let unmapped = UnmappedRow {
        target: "rest".into(),
        claimed: BTreeSet::from(["name".into(), "children".into()]),
    };

    let mut graph = PlanGraphBuilder::new();
    graph
        .add(
            PlanBuilder::new(
                "Rich::Doc@default",
                PlanFormat::Json,
                "Rich::Doc",
                Some("default".into()),
            )
            .row(scalar)
            .row(long_scalar)
            .row(model)
            .row(child_map)
            .row(KvRow::unmapped("rest", ["name", "children"]))
            .hook_only_rows([3]),
        )
        .unwrap();
    graph.insert(
        "Rich::Alpha@default",
        Plan::kv(
            PlanFormat::Hash,
            "Rich::Alpha",
            Some("default".into()),
            vec![KvRow::scalar("name", "name", BuiltinType::String)],
            Some(unmapped),
        )
        .with_hook_only_rows(vec![0]),
    );
    graph.insert(
        "Rich::Beta@default",
        Plan::kv(
            PlanFormat::Hash,
            "Rich::Beta",
            Some("default".into()),
            vec![KvRow::scalar("name", "name", BuiltinType::String)],
            None,
        ),
    );

    let xml_rows = [
        XmlRow {
            kind: XmlRowKind::Scalar,
            attribute: Some("name".into()),
            spelling: vec!["name".into(), "title".into()],
            delegate: Some("delegate_name".into()),
            value_type: Some(ScalarType::Builtin(BuiltinType::String)),
            plan: Some("Rich::Alpha@default".into()),
            instance_dependent: true,
            custom: Some(CustomSerialization {
                from: Some("xml_read".into()),
                to: Some("xml_write".into()),
            }),
            cdata: Some(true),
            ns: Some(XmlNamespaceForm::Exact {
                uri: "urn:example:rich".into(),
                prefix: Some("r".into()),
            }),
            collection: true,
            attribute_row: true,
            when_attribute: Some(Box::new(BTreeMap::from([(
                "mode".to_owned(),
                "verbose".to_owned(),
            )]))),
            unmatched: UnmatchedPolicy::Raise,
            discriminator: None,
        },
        XmlRow {
            kind: XmlRowKind::Attribute,
            ns: Some(XmlNamespaceForm::Any),
            ..XmlRow::default()
        },
        XmlRow {
            kind: XmlRowKind::Nested,
            plan: Some("Rich::Alpha@default".into()),
            ns: Some(XmlNamespaceForm::Unqualified),
            ..XmlRow::default()
        },
        XmlRow {
            kind: XmlRowKind::WildcardAny,
            ns: Some(XmlNamespaceForm::Blank),
            ..XmlRow::default()
        },
        XmlRow {
            kind: XmlRowKind::Content,
            ns: Some(XmlNamespaceForm::Inherit),
            ..XmlRow::default()
        },
        XmlRow {
            kind: XmlRowKind::ContentDeferred,
            ns: Some(XmlNamespaceForm::None),
            ..XmlRow::default()
        },
    ];
    graph
        .add(
            PlanBuilder::new(
                "Rich::Xml@default",
                PlanFormat::Xml,
                "Rich::Xml",
                Some("default".into()),
            )
            .xml_row(xml_rows[0].clone())
            .xml_row(xml_rows[1].clone())
            .xml_row(xml_rows[2].clone())
            .xml_row(xml_rows[3].clone())
            .xml_row(xml_rows[4].clone())
            .xml_row(xml_rows[5].clone())
            .with_root("doc")
            .with_namespace("urn:example:rich", Some("r".into()))
            .with_mixed_content(true)
            .ordered(true)
            .element_order(["name", "body"]),
        )
        .unwrap();
    graph.build().unwrap()
}

#[test]
fn expressir_fixture_round_trips_through_all_wires() {
    let graph = expressir_graph();
    assert_eq!(graph.plans.len(), 11);
    let json = graph.to_json().unwrap();
    let compact = graph.to_compact_json().unwrap();
    let compact_bytes = graph.to_compact_json_bytes().unwrap();
    assert_eq!(compact.as_bytes(), compact_bytes.as_slice());

    assert_eq!(graph, PlanGraph::from_compact_json(&compact).unwrap());
    assert_eq!(graph, PlanGraph::from_wire(json.as_bytes()).unwrap());
    assert_eq!(graph, PlanGraph::from_wire(compact.as_bytes()).unwrap());
    assert_eq!(graph, PlanGraph::from_wire(&compact_bytes).unwrap());

    // Deterministic encodings.
    assert_eq!(json, graph.to_json().unwrap());
    assert_eq!(compact, graph.to_compact_json().unwrap());

    let json_value: serde_json::Value = serde_json::from_str(&json).unwrap();
    let fixture_json: serde_json::Value =
        serde_json::from_str(&fixture("bench/fixtures/expressir_plan.json")).unwrap();
    let fixture_graph = PlanGraph::from_value(fixture_json).unwrap();
    assert_eq!(fixture_graph, graph);
    assert_eq!(fixture_graph.to_json().unwrap(), json);
    assert_eq!(
        json_value,
        serde_json::from_str::<serde_json::Value>(&fixture_graph.to_json().unwrap()).unwrap()
    );

    let compact_info = inspect_wire(compact.as_bytes()).unwrap();
    assert_eq!(compact_info.format, PlanWireFormat::CompactJson);
    assert_eq!(compact_info.schema, PLAN_WIRE_SCHEMA);
    assert_eq!(compact_info.wire_version, PLAN_WIRE_VERSION);
    assert_eq!(compact_info.plan_version, PLAN_VERSION);
    assert_eq!(compact_info.wire_bytes, compact.len());
    assert_eq!(
        compact_info.plan_ids,
        graph.plans.keys().cloned().collect::<Vec<_>>()
    );

    let json_info = inspect_wire(json.as_bytes()).unwrap();
    assert_eq!(json_info.format, PlanWireFormat::Json);
    assert_eq!(json_info.schema, PLAN_GRAPH_WIRE_SCHEMA);
    assert_eq!(json_info.plan_ids, compact_info.plan_ids);

    assert!(
        compact.len() < json.len(),
        "compact JSON wire {} bytes must be smaller than JSON wire {} bytes",
        compact.len(),
        json.len()
    );

    #[cfg(all(
        any(feature = "generator", feature = "runtime"),
        not(target_arch = "wasm32")
    ))]
    {
        let binary = graph.to_binary().unwrap();
        assert!(binary.starts_with(&PLAN_BINARY_MAGIC));
        assert_eq!(graph, PlanGraph::from_binary(&binary).unwrap());
        assert_eq!(binary, graph.to_binary().unwrap());
        assert_eq!(graph, PlanGraph::from_wire(&binary).unwrap());
        let binary_info = inspect_wire(&binary).unwrap();
        assert_eq!(binary_info.format, PlanWireFormat::Binary);
        assert_eq!(binary_info.schema, PLAN_WIRE_SCHEMA);
        assert_eq!(binary_info.wire_version, PLAN_WIRE_VERSION);
        assert_eq!(binary_info.plan_version, PLAN_VERSION);
        assert_eq!(binary_info.plan_ids, compact_info.plan_ids);
        assert!(
            binary.len() < compact.len(),
            "binary wire {} bytes must be smaller than compact JSON wire {} bytes",
            binary.len(),
            compact.len()
        );
    }
}

#[test]
fn rich_graph_round_trips_exact_values_and_all_row_shapes() {
    let graph = rich_graph();
    graph.validate().unwrap();
    assert!(graph.diagnose().is_empty());

    let json = graph.to_json().unwrap();
    let compact = graph.to_compact_json().unwrap();
    for (name, decoded) in [
        ("json", PlanGraph::from_json(&json).unwrap()),
        ("compact", PlanGraph::from_compact_json(&compact).unwrap()),
        ("wire", PlanGraph::from_wire(compact.as_bytes()).unwrap()),
    ] {
        assert_eq!(graph, decoded, "{name} wire round-trip differs");
    }

    // Exact lexical numbers and ordered object members survive the compact
    // wire.
    let decoded = PlanGraph::from_compact_json(&compact).unwrap();
    let plan = decoded.plan("Rich::Doc@default").unwrap();
    let rows = plan.kv_rows().unwrap();
    let default = rows[0].default_value().unwrap();
    let object = default.as_object().unwrap();
    assert_eq!(object.keys().collect::<Vec<_>>(), vec!["b", "a"]);
    assert_eq!(
        object.get("b").unwrap().as_number(),
        Some("123456789012345678901234567890.000100")
    );
    assert_eq!(
        rows[1].default_value().unwrap().as_number(),
        Some("-9007199254740993.5e+10")
    );
    assert!(decoded.plan("Rich::Xml@default").unwrap().mixed_content == Some(true));

    #[cfg(all(
        any(feature = "generator", feature = "runtime"),
        not(target_arch = "wasm32")
    ))]
    {
        let binary = graph.to_binary().unwrap();
        let decoded = PlanGraph::from_binary(&binary).unwrap();
        assert_eq!(graph, decoded, "binary wire round-trip differs");
        let object = decoded
            .plan("Rich::Doc@default")
            .unwrap()
            .kv_rows()
            .unwrap()[0]
            .default_value()
            .unwrap()
            .as_object()
            .unwrap();
        assert_eq!(object.keys().collect::<Vec<_>>(), vec!["b", "a"]);
    }
}

#[cfg(feature = "generator")]
#[test]
fn compiled_portable_declaration_graph_round_trips_all_wires() {
    use lutaml_rs::portable::PortableDeclaration;
    let declaration =
        PortableDeclaration::load_json(&fixture("bench/fixtures/portable_expressir_bundle.json"))
            .unwrap();
    let graph = declaration.plan_graph(PlanFormat::Json).unwrap();
    assert_eq!(graph.plans.len(), 11);
    let json = graph.to_json().unwrap();
    let compact = graph.to_compact_json().unwrap();
    assert_eq!(graph, PlanGraph::from_json(&json).unwrap());
    assert_eq!(graph, PlanGraph::from_compact_json(&compact).unwrap());
    #[cfg(all(
        any(feature = "generator", feature = "runtime"),
        not(target_arch = "wasm32")
    ))]
    {
        let binary = graph.to_binary().unwrap();
        assert_eq!(graph, PlanGraph::from_binary(&binary).unwrap());
        assert!(binary.len() < compact.len());
    }
}

#[test]
fn builder_produces_the_same_graph_as_the_direct_constructors() {
    let mut graph = PlanGraphBuilder::new();
    graph
        .add(
            PlanBuilder::new(
                "node@default",
                PlanFormat::Json,
                "Node",
                Some("default".into()),
            )
            .scalar("name", "name", BuiltinType::String)
            .model("child", "child", "node@default")
            .row(KvRow::model("children", "children", "node@default").with_collection(true))
            .unmapped("rest", ["name", "child", "children"]),
        )
        .unwrap();
    let built = graph.build().unwrap();
    let wire = r#"{"plan_version":1,"plans":{"node@default":{"plan_version":1,"format":"json","model":"Node","register":"default","rows":[{"kind":"scalar","wire":"name","attribute":"name","type":"string","absent_action":"set"},{"kind":"model","wire":"child","attribute":"child","plan":"node@default","absent_action":"set"},{"kind":"model","wire":"children","attribute":"children","plan":"node@default","collection":true,"absent_action":"set"}],"unmapped":{"target":"rest","claimed":["name","child","children"]}}}}"#;
    assert_eq!(built, PlanGraph::from_json(wire).unwrap());

    // A builder graph with a dangling reference is refused at build time.
    let mut broken = PlanGraphBuilder::new();
    broken
        .add(
            PlanBuilder::new("root", PlanFormat::Json, "Root", None)
                .model("missing", "missing", "nowhere"),
        )
        .unwrap();
    assert!(matches!(
        broken.build(),
        Err(PlanError::MissingPlan { referenced, .. }) if referenced == "nowhere"
    ));
}

#[test]
fn plan_cache_blobs_and_cross_process_files_round_trip() {
    let graph = expressir_graph();
    let blob = PlanBlob::compile(&graph).unwrap();
    assert_eq!(
        blob.format(),
        if lutaml_rs::plan::binary_available() {
            PlanWireFormat::Binary
        } else {
            PlanWireFormat::CompactJson
        }
    );
    assert_eq!(blob.decode().unwrap(), graph);
    assert_eq!(
        PlanBlob::from_bytes(blob.as_bytes().to_vec()).unwrap(),
        blob
    );
    assert_eq!(blob.info().unwrap().plan_ids.len(), 11);

    let compact_blob = PlanBlob::with_format(&graph, PlanWireFormat::CompactJson).unwrap();
    assert_eq!(compact_blob.format(), PlanWireFormat::CompactJson);
    assert_eq!(compact_blob.decode().unwrap(), graph);
    let json_blob = PlanBlob::with_format(&graph, PlanWireFormat::Json).unwrap();
    assert_eq!(json_blob.format(), PlanWireFormat::Json);
    assert_eq!(json_blob.decode().unwrap(), graph);
    assert_eq!(
        PlanBlob::from_bytes(json_blob.into_bytes())
            .unwrap()
            .format(),
        PlanWireFormat::Json
    );
    assert!(matches!(
        PlanBlob::from_bytes(b"not a plan wire".to_vec()),
        Err(PlanError::InvalidWire { detail, .. })
            if detail.contains("unrecognized plan wire")
    ));

    let cache = PlanCache::new();
    assert!(cache.is_empty());
    let registered = cache
        .register_blob("Expressir::Repository@default", &blob)
        .unwrap();
    assert_eq!(*registered, graph);
    assert_eq!(cache.len(), 1);
    assert_eq!(
        cache.get("Expressir::Repository@default").unwrap(),
        registered
    );
    assert_eq!(
        cache.keys(),
        vec!["Expressir::Repository@default".to_owned()]
    );
    let from_wire = cache
        .register_wire("from-json", graph.to_json().unwrap().as_bytes())
        .unwrap();
    assert_eq!(*from_wire, graph);

    let before = cache.len();
    let error = cache.register_wire("bad", b"not a plan wire").unwrap_err();
    assert!(matches!(
        error,
        PlanError::InvalidWire { detail, .. } if detail.contains("unrecognized plan wire")
    ));
    assert_eq!(cache.len(), before);
    assert!(cache.get("bad").is_none());
    assert!(cache.remove("from-json").is_some());
    cache.clear();
    assert!(cache.is_empty());

    // Cross-process blob file: written bytes decode in a fresh reader.
    let dir = std::env::temp_dir().join(format!(
        "lutaml-plan-wire-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("expressir.plan.blob");
    blob.write_to(&path).unwrap();
    let read = PlanBlob::read_from(&path).unwrap();
    assert_eq!(read, blob);
    let cached = cache.load_file("file", &path).unwrap();
    assert_eq!(*cached, graph);
    std::fs::remove_file(&path).unwrap();
    std::fs::remove_dir(&dir).unwrap();
}

fn large_graph(classes: usize) -> PlanGraph {
    let mut builder = PlanGraphBuilder::new();
    for index in 0..classes {
        let id = format!("Core::Model{index}@default");
        let next = format!("Core::Model{}@default", (index + 1) % classes);
        let children = format!("Core::Model{}@default", (index + 2) % classes);
        let labels = format!("Core::Model{}@default", (index + 9) % classes);
        let cases = BTreeMap::from([
            (
                "case0".to_owned(),
                format!("Core::Model{}@default", (index + 1) % classes),
            ),
            (
                "case1".to_owned(),
                format!("Core::Model{}@default", (index + 3) % classes),
            ),
            (
                "case2".to_owned(),
                format!("Core::Model{}@default", (index + 5) % classes),
            ),
            (
                "case3".to_owned(),
                format!("Core::Model{}@default", (index + 11) % classes),
            ),
        ]);
        let polymorphic = PolymorphicMap {
            discriminator: "kind".into(),
            cases,
            fallthrough: Some("Core::Model0@default".into()),
        };
        let mut plan = PlanBuilder::new(
            id.clone(),
            PlanFormat::Json,
            format!("Core::Model{index}"),
            Some("default".into()),
        );
        for attribute in 0..8 {
            let mut row = KvRow::scalar(
                format!("field_{attribute}"),
                format!("field{attribute}"),
                BuiltinType::String,
            )
            .with_collection(attribute % 4 == 3)
            .with_absent_action(if attribute % 3 == 0 {
                lutaml_rs::plan::AbsentAction::Skip
            } else {
                lutaml_rs::plan::AbsentAction::Set
            });
            if attribute == 0 {
                row = row.with_default(DocValue::number("9007199254740993"));
            }
            if attribute == 1 {
                row = row
                    .with_render_nil(RenderNil::AsNil)
                    .with_render_default(true);
            }
            plan = plan.row(row);
        }
        for attribute in 2..6 {
            let mut row = KvRow::scalar(
                format!("num_{attribute}"),
                format!("num{attribute}"),
                BuiltinType::Integer,
            );
            if attribute == 3 {
                row = row.with_when_attribute(BTreeMap::from([(
                    "mode".to_owned(),
                    format!("m{attribute}"),
                )]));
            }
            plan = plan.row(row);
        }
        plan = plan
            .row(KvRow::model("next", "next", next))
            .row(
                KvRow::model("children", "children", children)
                    .with_collection(true)
                    .with_polymorphic_map(polymorphic),
            )
            .row(KvRow::child_map("labels", "labels").with_child_plan(labels, "String"));
        builder.add(plan).unwrap();
    }
    builder.build().unwrap()
}

#[test]
fn large_graph_many_classes_and_polymorphic_cases_round_trip() {
    let classes = 250;
    let graph = large_graph(classes);
    assert_eq!(graph.plans.len(), classes);
    assert!(graph.plans.contains_key("Core::Model0@default"));
    assert!(graph.diagnose().is_empty());
    graph.validate().unwrap();

    let json = graph.to_json().unwrap();
    let compact = graph.to_compact_json().unwrap();
    assert_eq!(compact, graph.to_compact_json().unwrap());
    let decoded_compact = PlanGraph::from_compact_json(&compact).unwrap();
    assert_eq!(graph, decoded_compact);
    assert!(compact.len() < json.len());

    #[cfg(all(
        any(feature = "generator", feature = "runtime"),
        not(target_arch = "wasm32")
    ))]
    {
        let binary = graph.to_binary().unwrap();
        assert_eq!(binary, graph.to_binary().unwrap());
        let decoded = PlanGraph::from_binary(&binary).unwrap();
        assert_eq!(graph, decoded);
        assert!(binary.len() < compact.len());
        assert!(binary.len() < json.len());
        // Re-encoding the decoded graph reproduces the same bytes.
        assert_eq!(binary, decoded.to_binary().unwrap());
        assert_eq!(compact, decoded.to_compact_json().unwrap());
    }
}

#[test]
fn malformed_and_version_mismatched_wires_are_rejected() {
    let graph = expressir_graph();
    let compact = graph.to_compact_json().unwrap();

    // Wrong wire version.
    let future_wire = compact.replacen(
        r#"["lutaml.plan.wire",1,1,"#,
        &format!(r#"["lutaml.plan.wire",{},1,"#, PLAN_WIRE_VERSION + 1),
        1,
    );
    assert!(matches!(
        PlanGraph::from_compact_json(&future_wire),
        Err(PlanError::UnsupportedWireVersion { found, supported })
            if found == PLAN_WIRE_VERSION + 1 && supported == PLAN_WIRE_VERSION
    ));
    // Wrong plan version in the envelope.
    let future_plan = compact.replacen(
        r#"["lutaml.plan.wire",1,1,"#,
        &format!(r#"["lutaml.plan.wire",1,{},"#, PLAN_VERSION + 1),
        1,
    );
    assert!(matches!(
        PlanGraph::from_compact_json(&future_plan),
        Err(PlanError::UnsupportedVersion { found, .. }) if found == PLAN_VERSION + 1
    ));
    // Wrong schema identifier.
    let other_schema = compact.replace(PLAN_WIRE_SCHEMA, "other.plan.wire");
    assert!(matches!(
        PlanGraph::from_compact_json(&other_schema),
        Err(PlanError::InvalidWire { detail, .. }) if detail.contains("unsupported plan wire schema")
    ));
    // Missing elements / truncated input.
    assert!(matches!(
        PlanGraph::from_compact_json(r#"["lutaml.plan.wire"]"#),
        Err(PlanError::InvalidWire { detail, .. })
            if detail.contains("missing the wire_version element")
    ));
    assert!(matches!(
        PlanGraph::from_compact_json(&compact[..compact.len() / 2]),
        Err(PlanError::InvalidWire { detail, .. }) if detail.contains("invalid compact plan wire JSON")
    ));
    // Binary prefix and malformed payloads.
    assert!(matches!(
        PlanGraph::from_binary(b"LTPLAN01"),
        Err(PlanError::InvalidWire { detail, .. }) if detail.contains("no CBOR payload")
    ));
    assert!(matches!(
        PlanGraph::from_binary(b"not-a-blob"),
        Err(PlanError::InvalidWire { detail, .. }) if detail.contains("magic mismatch")
    ));
    assert!(matches!(
        PlanGraph::from_binary(b"LTPLAN01\xff\xff\xff"),
        Err(PlanError::InvalidWire { detail, .. })
            if detail.contains("malformed binary plan wire CBOR")
    ));
    #[cfg(all(
        any(feature = "generator", feature = "runtime"),
        not(target_arch = "wasm32")
    ))]
    {
        let binary = graph.to_binary().unwrap();
        assert!(matches!(
            PlanGraph::from_binary(&binary[..binary.len() / 2]),
            Err(PlanError::InvalidWire { detail, .. })
                if detail.contains("malformed binary plan wire CBOR")
        ));
    }
    // Exact number tokens are validated.
    let bad_number =
        r#"["lutaml.plan.wire",1,1,["plan_version","plans"],[1,0,"not-a-number",1,[1]]]"#;
    assert!(matches!(
        PlanGraph::from_compact_json(bad_number),
        Err(PlanError::InvalidWire { detail, .. })
            if detail.contains("root.plan_version") && detail.contains("invalid exact number token")
    ));
    // Duplicate decoded object keys are rejected.
    let duplicate = r#"["lutaml.plan.wire",1,1,["plan_version"],[1,0,"1",0,"2"]]"#;
    assert!(matches!(
        PlanGraph::from_compact_json(duplicate),
        Err(PlanError::InvalidWire { detail, .. }) if detail.contains("duplicate object key")
    ));
    // The existing JSON wire error shapes are unchanged.
    assert!(matches!(
        PlanGraph::from_json(r#"{"plan_version":99,"plans":{}}"#),
        Err(PlanError::UnsupportedVersion { found: 99, .. })
    ));
    assert!(PlanGraph::from_wire(b"{}").unwrap().plans.is_empty());
    let dangling = r#"{"plan_version":1,"plans":{"root":{"plan_version":1,"format":"json","model":"Root","rows":[{"kind":"model","wire":"x","attribute":"x","plan":"missing","absent_action":"set"}],"unmapped":null}}}"#;
    assert!(matches!(
        PlanGraph::from_wire(dangling.as_bytes()),
        Err(PlanError::MissingPlan { referenced, .. }) if referenced == "missing"
    ));
}

#[test]
fn diagnostics_report_every_graph_problem() {
    let mut graph = PlanGraph::new();
    graph.insert(
        "root",
        Plan::kv(
            PlanFormat::Json,
            "",
            None,
            vec![
                KvRow::model("a", "a", "missing-a"),
                KvRow::model("b", "b", "root").with_polymorphic_map(PolymorphicMap {
                    discriminator: "kind".into(),
                    cases: BTreeMap::from([("x".to_owned(), "missing-case".to_owned())]),
                    fallthrough: Some("missing-fallback".into()),
                }),
                KvRow::child_map("c", "c").with_child_plan("missing-child", "Child"),
            ],
            None,
        ),
    );
    graph.insert(
        "xml",
        Plan::xml(
            "Xml",
            None,
            vec![XmlRow {
                kind: XmlRowKind::Nested,
                plan: Some("missing-xml-plan".into()),
                ..XmlRow::default()
            }],
            None,
        ),
    );
    graph.insert(
        "empty",
        Plan::kv(PlanFormat::Json, "Empty", None, vec![], None),
    );
    let diagnostics = graph.diagnose();
    let errors: Vec<_> = diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.severity == lutaml_rs::plan::PlanDiagnosticSeverity::Error)
        .collect();
    for missing in [
        "missing-a",
        "missing-case",
        "missing-fallback",
        "missing-child",
        "missing-xml-plan",
    ] {
        assert!(
            errors
                .iter()
                .any(|diagnostic| diagnostic.code == "plan.missing_reference"
                    && diagnostic.detail.contains(missing)),
            "missing diagnostic for {missing}: {diagnostics:?}"
        );
    }
    assert!(diagnostics
        .iter()
        .any(|diagnostic| diagnostic.code == "plan.empty_model"
            && diagnostic.plan_id.as_deref() == Some("root")));
    assert!(diagnostics
        .iter()
        .any(|diagnostic| diagnostic.code == "plan.empty_rows"
            && diagnostic.plan_id.as_deref() == Some("empty")));
    // validate() still returns the first missing reference with its original
    // error shape.
    assert!(matches!(
        graph.validate(),
        Err(PlanError::MissingPlan { plan_id, .. }) if plan_id == "root"
    ));
}

#[test]
fn benchmark_binary_self_check_runs() {
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_plan-wire-bench"))
        .arg("--self-check")
        .output()
        .expect("plan-wire-bench must launch");
    assert!(
        output.status.success(),
        "self-check failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("self-check ok"));
}

#[test]
fn wire_format_names_and_availability() {
    assert_eq!(PlanWireFormat::parse("json"), Some(PlanWireFormat::Json));
    assert_eq!(
        PlanWireFormat::parse("compact-json"),
        Some(PlanWireFormat::CompactJson)
    );
    assert_eq!(PlanWireFormat::parse("cbor"), Some(PlanWireFormat::Binary));
    assert_eq!(PlanWireFormat::parse("unknown"), None);
    assert!("binary".parse::<PlanWireFormat>().is_ok());
    assert!("nope".parse::<PlanWireFormat>().is_err());
    assert!(PlanWireFormat::Json.is_available());
    assert!(PlanWireFormat::CompactJson.is_available());
    assert_eq!(
        PlanWireFormat::Binary.is_available(),
        lutaml_rs::plan::binary_available()
    );
    let graph = expressir_graph();
    assert_eq!(
        graph.to_wire(PlanWireFormat::Json).unwrap(),
        graph.to_json().unwrap().into_bytes()
    );
    assert_eq!(
        graph.to_wire(PlanWireFormat::CompactJson).unwrap(),
        graph.to_compact_json_bytes().unwrap()
    );
}
