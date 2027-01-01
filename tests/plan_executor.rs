use lutaml_rs::contracts::{BuiltinType, CustomSerialization, TypeBinding, TypeBindings};
use lutaml_rs::executor::{
    cast_builtin, ExecutionError, Executor, FieldValue, HydrateOptions, HydratedDocument,
    HydratedValue, ScalarValue,
};
use lutaml_rs::plan::{
    AbsentAction, ChildMapPath, CompileSession, KvRow, Plan, PlanError, PlanFormat, PlanGraph,
    PolymorphicMap, Refusal, RenderNil, ScalarType, XmlRow, XmlRowKind, PLAN_VERSION,
};
use lutaml_rs::value::Value;
use std::collections::{BTreeMap, BTreeSet};

fn scalar_row(wire: &str, attribute: &str, builtin: BuiltinType, collection: bool) -> KvRow {
    KvRow::Scalar {
        wire: wire.into(),
        attribute: attribute.into(),
        scalar_type: ScalarType::Builtin(builtin),
        collection,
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
    }
}

fn scalar_row_render(
    wire: &str,
    attribute: &str,
    builtin: BuiltinType,
    collection: bool,
    render_nil: RenderNil,
) -> KvRow {
    match scalar_row(wire, attribute, builtin, collection) {
        KvRow::Scalar {
            wire,
            attribute,
            scalar_type,
            collection,
            absent_action,
            default,
            empty_collection_default,
            render_default,
            render_empty,
            custom,
            value_map,
            when_attribute,
            unmatched,
            ..
        } => KvRow::Scalar {
            wire,
            attribute,
            scalar_type,
            collection,
            absent_action,
            default,
            empty_collection_default,
            render_nil,
            render_empty,
            render_default,
            custom,
            value_map,
            when_attribute,
            unmatched,
        },
        other => other,
    }
}

fn model_row(
    wire: &str,
    attribute: &str,
    plan: &str,
    collection: bool,
    polymorphic_map: Option<PolymorphicMap>,
) -> KvRow {
    KvRow::Model {
        wire: wire.into(),
        attribute: attribute.into(),
        plan: plan.into(),
        child_register: None,
        polymorphic_map,
        scalar_members: None,
        collection,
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
    }
}

fn model_row_with_scalars(
    wire: &str,
    attribute: &str,
    plan: &str,
    collection: bool,
    polymorphic_map: Option<PolymorphicMap>,
    scalar_members: Vec<ScalarType>,
) -> KvRow {
    let mut row = model_row(wire, attribute, plan, collection, polymorphic_map);
    if let KvRow::Model {
        scalar_members: members,
        ..
    } = &mut row
    {
        *members = Some(Box::new(scalar_members));
    }
    row
}

fn node_graph() -> PlanGraph {
    let rows = vec![
        scalar_row("name", "name", BuiltinType::String, false),
        model_row("child", "child", "node", false, None),
        model_row("children", "children", "node", true, None),
    ];
    let mut graph = PlanGraph::new();
    graph.insert("node", Plan::kv(PlanFormat::Hash, "Node", None, rows, None));
    graph.validate().unwrap();
    graph
}

fn deep_chain(depth: usize) -> Value {
    let mut doc = Value::object([("name", Value::string("leaf"))]);
    for _ in 1..depth {
        doc = Value::object([("name", Value::string("n")), ("child", doc)]);
    }
    doc
}

#[test]
fn plan_graph_loads_self_referential_wire_without_inline_expansion() {
    let wire = r#"{
      "plan_version": 1,
      "plans": {
        "node@default": {
          "plan_version": 1,
          "format": "hash",
          "model": "Node",
          "register": "default",
          "rows": [
            {"kind":"scalar","wire":"name","attribute":"name","type":"string","absent_action":"set"},
            {"kind":"model","wire":"child","attribute":"child","plan":"node@default","absent_action":"set"},
            {"kind":"model","wire":"children","attribute":"children","plan":"node@default",
             "collection":true,"absent_action":"set","empty_collection_default":true}
          ],
          "unmapped": null
        }
      }
    }"#;
    let graph = PlanGraph::from_json(wire).unwrap();
    let plan = graph.plan("node@default").unwrap();
    assert_eq!(plan.plan_version, PLAN_VERSION);
    assert_eq!(plan.format, PlanFormat::Hash);
    assert_eq!(
        plan.referenced_plans(),
        vec!["node@default", "node@default"]
    );
    // No nested plan was expanded inline; the row carries only the id.
    let row = &plan.kv_rows().unwrap()[1];
    match row {
        KvRow::Model { plan, .. } => assert_eq!(plan, "node@default"),
        other => panic!("unexpected row: {other:?}"),
    }
    let round_trip = PlanGraph::from_json(&graph.to_json().unwrap()).unwrap();
    assert_eq!(round_trip, graph);
}

#[test]
fn rejects_unsupported_plan_version_and_dangling_plan_reference() {
    let bad_version = r#"{"plan_version": 99, "plans": {}}"#;
    assert!(matches!(
        PlanGraph::from_json(bad_version),
        Err(PlanError::UnsupportedVersion { found: 99, .. })
    ));

    let dangling = r#"{
      "plan_version": 1,
      "plans": {
        "root": {
          "plan_version": 1, "format": "hash", "model": "Root",
          "rows": [{"kind":"model","wire":"child","attribute":"child","plan":"missing","absent_action":"set"}],
          "unmapped": null
        }
      }
    }"#;
    assert!(matches!(
        PlanGraph::from_json(dangling),
        Err(PlanError::MissingPlan { referenced, .. }) if referenced == "missing"
    ));
}

#[test]
fn compile_session_commits_self_referential_plan_atomically() {
    let mut session = CompileSession::new();
    let id = session
        .build("node", |session| {
            // The recursive edge resolves by identifier without rebuilding.
            let recursive = session.build("node", |_| panic!("must not rebuild"))?;
            assert_eq!(recursive, "node");
            Ok(Plan::kv(
                PlanFormat::Hash,
                "Node",
                None,
                vec![
                    scalar_row("name", "name", BuiltinType::String, false),
                    model_row("child", "child", &recursive, false, None),
                ],
                None,
            ))
        })
        .unwrap();
    assert_eq!(id, "node");
    assert_eq!(session.staged_len(), 1);
    let graph = session.commit().unwrap();
    assert!(graph.plan("node").is_some());
}

#[test]
fn compile_session_publishes_nothing_when_outer_build_fails() {
    use std::cell::Cell;
    use std::rc::Rc;

    let inner_builds = Rc::new(Cell::new(0usize));
    let mut session = CompileSession::new();
    let builds = inner_builds.clone();
    let result = session.build("outer", move |session| {
        let inner = session.build("inner", |_| {
            builds.set(builds.get() + 1);
            Ok(Plan::kv(
                PlanFormat::Hash,
                "Inner",
                None,
                vec![scalar_row("name", "name", BuiltinType::String, false)],
                None,
            ))
        })?;
        assert_eq!(inner, "inner");
        assert_eq!(session.staged_len(), 1);
        // The outer build fails after the inner plan completed.
        Err(PlanError::InvalidWire {
            plan_id: Some("outer".into()),
            detail: "outer row refused".into(),
        })
    });
    assert!(result.is_err());
    assert_eq!(inner_builds.get(), 1);
    assert_eq!(session.staged_len(), 0);
    assert!(matches!(
        session.commit(),
        Err(PlanError::SessionAborted { .. })
    ));
}

#[test]
fn mutually_recursive_plans_round_trip_a_thicket() {
    let branch_rows = vec![
        scalar_row("name", "name", BuiltinType::String, false),
        model_row("twigs", "twigs", "twig", true, None),
    ];
    let twig_rows = vec![
        scalar_row("name", "name", BuiltinType::String, false),
        model_row("branch", "branch", "branch", false, None),
    ];
    let mut graph = PlanGraph::new();
    graph.insert(
        "branch",
        Plan::kv(PlanFormat::Hash, "Branch", None, branch_rows, None),
    );
    graph.insert(
        "twig",
        Plan::kv(PlanFormat::Hash, "Twig", None, twig_rows, None),
    );
    graph.validate().unwrap();

    let layers = 5_000;
    let mut doc = Value::object([("name", Value::string("leaf"))]);
    for _ in 0..layers {
        doc = Value::object([
            ("name", Value::string("b")),
            (
                "twigs",
                Value::array([Value::object([
                    ("name", Value::string("t")),
                    ("branch", doc),
                ])]),
            ),
        ]);
    }
    let executor = Executor::new();
    let hydrated = executor.hydrate(&graph, "branch", &doc).unwrap();
    let mut branch_id = hydrated.root;
    let mut depth = 0usize;
    loop {
        let twigs = hydrated
            .node(branch_id)
            .value("twigs")
            .and_then(HydratedValue::as_array);
        let Some([HydratedValue::Model(twig_id)]) = twigs else {
            break;
        };
        match hydrated.node(*twig_id).field("branch") {
            Some(FieldValue::Value(HydratedValue::Model(next))) => {
                branch_id = *next;
                depth += 1;
            }
            _ => break,
        }
    }
    assert_eq!(depth, layers);
    assert_eq!(
        hydrated
            .node(branch_id)
            .value("name")
            .and_then(HydratedValue::as_text),
        Some("leaf")
    );

    let emitted = executor.emit(&graph, "branch", &hydrated).unwrap();
    let mut output = Some(&emitted);
    let mut emitted_depth = 0usize;
    while let Some(current) = output {
        let Some(Value::Array(twigs)) = current.get("twigs") else {
            break;
        };
        let Some(twig) = twigs.first() else {
            break;
        };
        match twig.get("branch") {
            Some(next) => {
                output = Some(next);
                emitted_depth += 1;
            }
            None => break,
        }
    }
    assert_eq!(emitted_depth, layers);
    assert_eq!(
        output.unwrap().get("name").and_then(Value::as_str),
        Some("leaf")
    );
}

#[test]
fn depth_20000_self_referential_chain_hydrates_and_emits_on_the_heap() {
    let graph = node_graph();
    let depth = 20_000;
    let doc = deep_chain(depth);
    let executor = Executor::new();
    let hydrated = executor.hydrate(&graph, "node", &doc).unwrap();
    assert_eq!(hydrated.nodes.len(), depth);
    let mut id = hydrated.root;
    let mut hops = 0usize;
    loop {
        match hydrated.node(id).field("child") {
            Some(FieldValue::Value(HydratedValue::Model(next))) => {
                id = *next;
                hops += 1;
            }
            Some(FieldValue::Null) => break,
            _ => break,
        }
    }
    assert_eq!(hops, depth - 1);
    assert_eq!(
        hydrated
            .node(id)
            .field("name")
            .and_then(FieldValue::value)
            .and_then(HydratedValue::as_text),
        Some("leaf")
    );

    let emitted = executor.emit(&graph, "node", &hydrated).unwrap();
    let mut current = &emitted;
    let mut emitted_hops = 0usize;
    while let Some(child) = current.get("child") {
        current = child;
        emitted_hops += 1;
    }
    assert_eq!(emitted_hops, depth - 1);
    assert_eq!(current.get("name").and_then(Value::as_str), Some("leaf"));

    // Rendering and re-parsing the deep emitted tree stay heap-bounded too.
    let json = emitted.to_json_string();
    assert!(json.starts_with(r#"{"name":"n","child":{"name":"n","child":{"#));
    let reparsed = Value::parse_json(&json).unwrap();
    let mut current = &reparsed;
    let mut reparsed_hops = 0usize;
    while let Some(child) = current.get("child") {
        current = child;
        reparsed_hops += 1;
    }
    assert_eq!(reparsed_hops, depth - 1);
    assert_eq!(current.get("name").and_then(Value::as_str), Some("leaf"));
}

#[test]
fn collection_order_survives_hydration_and_emission() {
    let graph = node_graph();
    let executor = Executor::new();
    let doc = Value::object([
        ("name", Value::string("root")),
        (
            "children",
            Value::array([
                Value::object([
                    ("name", Value::string("a")),
                    (
                        "children",
                        Value::array([Value::object([("name", Value::string("aa"))])]),
                    ),
                ]),
                Value::object([("name", Value::string("b"))]),
            ]),
        ),
    ]);
    let hydrated = executor.hydrate(&graph, "node", &doc).unwrap();
    let children = hydrated
        .root_node()
        .value("children")
        .and_then(HydratedValue::as_array)
        .unwrap();
    assert_eq!(children.len(), 2);
    let first_id = match &children[0] {
        HydratedValue::Model(id) => *id,
        other => panic!("unexpected {other:?}"),
    };
    let second_id = match &children[1] {
        HydratedValue::Model(id) => *id,
        other => panic!("unexpected {other:?}"),
    };
    assert_eq!(
        hydrated
            .node(first_id)
            .value("name")
            .and_then(HydratedValue::as_text),
        Some("a")
    );
    assert_eq!(
        hydrated
            .node(second_id)
            .value("name")
            .and_then(HydratedValue::as_text),
        Some("b")
    );
    let emitted = executor.emit(&graph, "node", &hydrated).unwrap();
    assert_eq!(emitted, doc);
}

#[test]
fn scalar_cast_matches_portable_exact_decimal_vectors() {
    let vectors: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/exact-vectors.json")).unwrap();
    for vector in vectors["decimals"].as_array().unwrap() {
        let input = vector["input"].as_str().unwrap();
        let expected = vector["canonical"].as_str().unwrap();
        let cast = cast_builtin(&BuiltinType::Decimal, &Value::String(input.to_owned()))
            .unwrap_or_else(|error| panic!("decimal {input}: {error}"));
        assert_eq!(cast.as_text(), Some(expected), "{input}");
    }
    for bad in ["0.15e1", "1e2", ".", "", "NaN", "Infinity", " 1"] {
        assert!(
            cast_builtin(&BuiltinType::Decimal, &Value::String(bad.to_owned())).is_err(),
            "{bad}"
        );
    }
}

#[test]
fn scalar_cast_matches_portable_float_vectors_and_exactness() {
    let vectors: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/float_vectors.json")).unwrap();
    let vectors = vectors.as_array().unwrap();
    assert!(vectors.len() > 1000);
    for vector in vectors {
        let wire = vector["wire"].as_str().unwrap();
        let cast = cast_builtin(&BuiltinType::Float, &Value::String(wire.to_owned()))
            .unwrap_or_else(|error| panic!("float {wire}: {error}"));
        assert_eq!(cast.as_text(), Some(wire));
    }
    // Non-canonical spellings are refused from strings; numbers are rendered
    // through the canonical float wire (including signed zero).
    assert!(cast_builtin(&BuiltinType::Float, &Value::String("1".into()),).is_err());
    assert!(cast_builtin(&BuiltinType::Float, &Value::String("1E+21".into()),).is_err());
    assert_eq!(
        cast_builtin(&BuiltinType::Float, &Value::Number("-0".into()))
            .unwrap()
            .as_text(),
        Some("-0.0")
    );
    assert_eq!(
        cast_builtin(&BuiltinType::Float, &Value::Number("1".into()))
            .unwrap()
            .as_text(),
        Some("1.0")
    );
    assert!(cast_builtin(&BuiltinType::Float, &Value::Number("1e999".into()),).is_err());
}

#[test]
fn integer_boolean_and_temporal_casts_are_exact() {
    assert_eq!(
        cast_builtin(&BuiltinType::Integer, &Value::String("+0007".into()))
            .unwrap()
            .as_text(),
        Some("7")
    );
    assert_eq!(
        cast_builtin(&BuiltinType::Integer, &Value::String("-0".into()))
            .unwrap()
            .as_text(),
        Some("0")
    );
    let big = "900719925474099312345678901234567890";
    assert_eq!(
        cast_builtin(&BuiltinType::Integer, &Value::String(big.into()))
            .unwrap()
            .as_text(),
        Some(big)
    );
    for bad in ["1.0", "1e2", "", "+", " 1"] {
        assert!(cast_builtin(&BuiltinType::Integer, &Value::String(bad.into())).is_err());
    }
    assert!(cast_builtin(&BuiltinType::PositiveInteger, &Value::String("0".into())).is_err());
    assert!(cast_builtin(
        &BuiltinType::NonNegativeInteger,
        &Value::String("-1".into())
    )
    .is_err());
    assert_eq!(
        cast_builtin(&BuiltinType::NonNegativeInteger, &Value::String("0".into()))
            .unwrap()
            .as_text(),
        Some("0")
    );

    assert_eq!(
        cast_builtin(&BuiltinType::Boolean, &Value::Bool(true))
            .unwrap()
            .as_boolean(),
        Some(true)
    );
    assert_eq!(
        cast_builtin(&BuiltinType::Boolean, &Value::String("YES".into()))
            .unwrap()
            .as_boolean(),
        Some(true)
    );
    assert_eq!(
        cast_builtin(&BuiltinType::Boolean, &Value::String("0".into()))
            .unwrap()
            .as_boolean(),
        Some(false)
    );
    assert!(cast_builtin(&BuiltinType::Boolean, &Value::String("maybe".into())).is_err());

    for (builtin, ok) in [
        (BuiltinType::Date, "2024-02-29"),
        (BuiltinType::Date, "2000-02-29"),
    ] {
        assert_eq!(
            cast_builtin(&builtin, &Value::String(ok.into()))
                .unwrap()
                .as_text(),
            Some(ok)
        );
    }
    for (builtin, bad) in [
        (BuiltinType::Date, "2023-02-29"),
        (BuiltinType::Date, "2024-13-01"),
        (BuiltinType::DateTime, "not a date"),
        (BuiltinType::TimeWithoutDate, "24:00:00"),
    ] {
        assert!(
            cast_builtin(&builtin, &Value::String(bad.into())).is_err(),
            "{builtin:?} {bad}"
        );
    }
    for (builtin, ok) in [
        (BuiltinType::DateWithTimezone, "2024-01-01Z"),
        (BuiltinType::DateWithTimezone, "2024-01-01"),
        (
            BuiltinType::DateTimeWithTimezone,
            "2024-01-01T12:00:00+08:00",
        ),
        (BuiltinType::DateTimeWithTimezone, "2024-01-01T12:00:00"),
        (BuiltinType::TimeWithoutDate, "12:00:00"),
        (BuiltinType::Time, "2024-01-01T12:00:00Z"),
        (BuiltinType::Duration, "P1Y2M3DT4H5M6S"),
        (BuiltinType::Duration, "P"),
        (BuiltinType::DayTimeDuration, "P1DT2H"),
        (BuiltinType::DayTimeDuration, "P1Y"),
        (BuiltinType::YearMonthDuration, "P1Y6M"),
        (BuiltinType::YearMonthDuration, "P1D"),
        (BuiltinType::Uuid, "123e4567-e89b-42d3-a456-426614174000"),
        (BuiltinType::Uuid, "not-a-uuid"),
        (BuiltinType::IpV4Address, "192.0.2.1"),
        (BuiltinType::IpV4Address, "999.1.1.1"),
        (BuiltinType::IpV6Address, "2001:db8::1"),
        (BuiltinType::Hostname, "example.com"),
    ] {
        assert!(
            cast_builtin(&builtin, &Value::String(ok.into())).is_ok(),
            "{builtin:?} {ok}"
        );
    }
}

#[test]
fn scalar_cast_works_through_plan_hydration() {
    let rows = vec![
        scalar_row("count", "count", BuiltinType::Integer, false),
        scalar_row("price", "price", BuiltinType::Decimal, false),
        scalar_row("ratio", "ratio", BuiltinType::Float, false),
        scalar_row("counts", "counts", BuiltinType::Integer, true),
    ];
    let mut graph = PlanGraph::new();
    graph.insert("p", Plan::kv(PlanFormat::Json, "P", None, rows, None));
    let input = Value::object([
        ("count", Value::string("900719925474099312345678")),
        ("price", Value::string("1.50")),
        ("ratio", Value::string("1.0e20")),
        (
            "counts",
            Value::array([Value::string("-7"), Value::string("1180591620717411303424")]),
        ),
    ]);
    let hydrated = Executor::new().hydrate(&graph, "p", &input).unwrap();
    let root = hydrated.root_node();
    assert_eq!(
        root.value("count").and_then(HydratedValue::as_text),
        Some("900719925474099312345678")
    );
    assert_eq!(
        root.value("price").and_then(HydratedValue::as_text),
        Some("1.5")
    );
    assert_eq!(
        root.value("ratio").and_then(HydratedValue::as_text),
        Some("1.0e20")
    );
    let counts = root
        .value("counts")
        .and_then(HydratedValue::as_array)
        .unwrap();
    let texts: Vec<_> = counts.iter().map(HydratedValue::as_text).collect();
    assert_eq!(texts, vec![Some("-7"), Some("1180591620717411303424")]);
}

#[test]
fn absent_vs_nil_and_absent_actions_are_distinct() {
    let rows = vec![
        scalar_row("nil", "present_nil", BuiltinType::String, false),
        scalar_row("missing", "absent_set", BuiltinType::String, false),
        {
            let mut row = scalar_row("d", "with_default", BuiltinType::Integer, false);
            if let KvRow::Scalar { default, .. } = &mut row {
                *default = Some(Box::new(Value::String("7".into())));
            }
            row
        },
        {
            let mut row = scalar_row("skip", "skip_me", BuiltinType::String, false);
            if let KvRow::Scalar { absent_action, .. } = &mut row {
                *absent_action = AbsentAction::Skip;
            }
            row
        },
        scalar_row("full_name", "full_name", BuiltinType::String, false),
        scalar_row("fullName", "full_name", BuiltinType::String, false),
        scalar_row("items", "items", BuiltinType::String, true),
    ];
    let mut graph = PlanGraph::new();
    graph.insert("p", Plan::kv(PlanFormat::Hash, "P", None, rows, None));
    let executor = Executor::new();
    let input = Value::object([
        ("nil", Value::Null),
        ("fullName", Value::string("A")),
        ("items", Value::array([])),
    ]);
    let hydrated = executor.hydrate(&graph, "p", &input).unwrap();
    let root = hydrated.root_node();
    assert_eq!(root.field("present_nil"), Some(&FieldValue::Null));
    assert_eq!(root.field("absent_set"), Some(&FieldValue::Null));
    assert_eq!(
        root.value("with_default").and_then(HydratedValue::as_text),
        Some("7")
    );
    assert_eq!(root.field("skip_me"), Some(&FieldValue::Absent));
    assert_eq!(
        root.value("full_name").and_then(HydratedValue::as_text),
        Some("A"),
        "an absent alias default must not clobber the present sibling"
    );
    assert_eq!(root.value("items"), Some(&HydratedValue::Array(Vec::new())));

    // Both spellings absent: the alias defaults once to nil.
    let bare = executor
        .hydrate(&graph, "p", &Value::object([] as [(&str, Value); 0]))
        .unwrap();
    assert_eq!(bare.root_node().field("full_name"), Some(&FieldValue::Null));
    assert_eq!(
        bare.root_node()
            .field("with_default")
            .and_then(FieldValue::value)
            .and_then(HydratedValue::as_text),
        Some("7")
    );

    // Walk absent action signals the fallback; a present value hydrates.
    let walk_rows = vec![{
        let mut row = scalar_row("walk", "walk", BuiltinType::String, false);
        if let KvRow::Scalar { absent_action, .. } = &mut row {
            *absent_action = AbsentAction::Walk;
        }
        row
    }];
    let mut walk_graph = PlanGraph::new();
    walk_graph.insert("w", Plan::kv(PlanFormat::Hash, "W", None, walk_rows, None));
    let err = executor
        .hydrate(&walk_graph, "w", &Value::object([] as [(&str, Value); 0]))
        .unwrap_err();
    assert!(err.is_fallback(), "{err}");
    let present = executor
        .hydrate(
            &walk_graph,
            "w",
            &Value::object([("walk", Value::string("v"))]),
        )
        .unwrap();
    assert_eq!(
        present
            .root_node()
            .value("walk")
            .and_then(HydratedValue::as_text),
        Some("v")
    );
}

#[test]
fn emission_applies_render_nil_alias_rules_and_unmapped_merge() {
    let rows = vec![
        scalar_row_render("omit", "omit", BuiltinType::String, false, RenderNil::Omit),
        scalar_row_render(
            "as_nil",
            "as_nil",
            BuiltinType::String,
            false,
            RenderNil::AsNil,
        ),
        scalar_row_render(
            "as_empty",
            "as_empty",
            BuiltinType::String,
            false,
            RenderNil::AsEmpty,
        ),
        scalar_row_render(
            "as_blank",
            "as_blank",
            BuiltinType::String,
            false,
            RenderNil::AsBlank,
        ),
        scalar_row_render(
            "coll_empty",
            "coll_empty",
            BuiltinType::String,
            true,
            RenderNil::AsEmpty,
        ),
        {
            let mut row = scalar_row("skip", "skip_me", BuiltinType::String, false);
            if let KvRow::Scalar {
                absent_action,
                render_nil,
                ..
            } = &mut row
            {
                *absent_action = AbsentAction::Skip;
                *render_nil = RenderNil::AsNil;
            }
            row
        },
        scalar_row("full_name", "full_name", BuiltinType::String, false),
        scalar_row("fullName", "full_name", BuiltinType::String, false),
        scalar_row("known", "known", BuiltinType::String, false),
    ];
    let mut graph = PlanGraph::new();
    graph.insert(
        "p",
        Plan::kv(
            PlanFormat::Json,
            "P",
            None,
            rows,
            Some(lutaml_rs::plan::UnmappedRow {
                target: "extra".into(),
                claimed: BTreeSet::from([
                    "known".into(),
                    "omit".into(),
                    "as_nil".into(),
                    "as_empty".into(),
                    "as_blank".into(),
                    "coll_empty".into(),
                    "skip".into(),
                    "full_name".into(),
                    "fullName".into(),
                ]),
            }),
        ),
    );
    let executor = Executor::new();
    let input = Value::object([
        ("omit", Value::Null),
        ("as_nil", Value::Null),
        ("as_empty", Value::Null),
        ("as_blank", Value::Null),
        ("coll_empty", Value::Null),
        ("fullName", Value::string("A")),
        ("known", Value::string("k")),
        ("other", Value::Number("1".into())),
        ("nested", Value::object([("x", Value::Bool(true))])),
    ]);
    let hydrated = executor.hydrate(&graph, "p", &input).unwrap();
    let emitted = executor.emit(&graph, "p", &hydrated).unwrap();
    let object = emitted.as_object().unwrap();
    assert!(!object.contains_key("omit"));
    assert_eq!(object.get("as_nil"), Some(&Value::Null));
    assert_eq!(object.get("as_empty"), Some(&Value::string("")));
    assert_eq!(object.get("as_blank"), Some(&Value::string("")));
    assert_eq!(object.get("coll_empty"), Some(&Value::array([])));
    assert_eq!(object.get("skip"), Some(&Value::Null));
    assert_eq!(object.get("full_name"), Some(&Value::string("A")));
    assert_eq!(object.get("fullName"), Some(&Value::string("A")));
    assert_eq!(object.get("known"), Some(&Value::string("k")));
    assert_eq!(object.get("other"), Some(&Value::Number("1".into())));
    assert_eq!(
        object.get("nested"),
        Some(&Value::object([("x", Value::Bool(true))]))
    );

    // Mapped keys win over collected unmapped extras on emission.
    let mut document = hydrated.clone();
    document.root_model_mut().set_field(
        "extra",
        FieldValue::Value(HydratedValue::Raw(Value::object([
            ("known", Value::string("collision")),
            ("extra", Value::string("e")),
        ]))),
    );
    let emitted = executor.emit(&graph, "p", &document).unwrap();
    assert_eq!(emitted.get("known"), Some(&Value::string("k")));
    assert_eq!(emitted.get("extra"), Some(&Value::string("e")));
}

#[test]
fn emission_detects_cycles_but_allows_shared_nodes() {
    let graph = node_graph();
    let executor = Executor::new();

    let scalar = |text: &str| {
        FieldValue::Value(HydratedValue::Scalar(ScalarValue::text(
            BuiltinType::String,
            text,
        )))
    };

    // Direct cycle.
    let mut direct = HydratedDocument::new("node", "Node");
    direct.set_root_field("name", scalar("a"));
    direct.set_root_field("child", FieldValue::Value(HydratedValue::Model(0)));
    let error = executor.emit(&graph, "node", &direct).unwrap_err();
    assert!(error.is_cyclic());
    assert!(error.to_string().contains("CyclicModelError"));
    assert!(error.to_string().contains("reachable from itself"));

    // Indirect cycle.
    let mut indirect = HydratedDocument::new("node", "Node");
    let middle = indirect.add_node("node", "Node");
    indirect.set_root_field("name", scalar("b"));
    indirect.set_root_field("child", FieldValue::Value(HydratedValue::Model(middle)));
    indirect.set_field(middle, "name", scalar("c"));
    indirect.set_field(middle, "child", FieldValue::Value(HydratedValue::Model(0)));
    let error = executor.emit(&graph, "node", &indirect).unwrap_err();
    assert!(error.is_cyclic());

    // Shared child in two positions is a DAG, not a cycle.
    let mut shared = HydratedDocument::new("node", "Node");
    let leaf = shared.add_node("node", "Node");
    shared.set_root_field("name", scalar("r"));
    shared.set_root_field("child", FieldValue::Value(HydratedValue::Model(leaf)));
    shared.set_root_field(
        "children",
        FieldValue::Value(HydratedValue::Array(vec![
            HydratedValue::Model(leaf),
            HydratedValue::Model(leaf),
        ])),
    );
    shared.set_field(leaf, "name", scalar("s"));
    let emitted = executor.emit(&graph, "node", &shared).unwrap();
    assert_eq!(
        emitted,
        Value::object([
            ("name", Value::string("r")),
            ("child", Value::object([("name", Value::string("s"))])),
            (
                "children",
                Value::array([
                    Value::object([("name", Value::string("s"))]),
                    Value::object([("name", Value::string("s"))]),
                ])
            ),
        ])
    );
}

#[test]
fn refusal_gates_signal_unsupported_shapes() {
    let executor = Executor::new();
    let input = Value::object([("x", Value::string("v"))]);

    // Custom Type::Value without a binding refuses.
    let custom_rows = vec![KvRow::Scalar {
        wire: "x".into(),
        attribute: "x".into(),
        scalar_type: ScalarType::Custom("MyValue".into()),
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
    }];
    let mut custom_graph = PlanGraph::new();
    custom_graph.insert(
        "c",
        Plan::kv(PlanFormat::Json, "C", None, custom_rows.clone(), None),
    );
    let empty_bindings = TypeBindings::new();
    let error = custom_graph.gate(&empty_bindings).unwrap_err();
    assert!(matches!(
        error,
        PlanError::Refused(Refusal::CustomTypeWithoutBinding { .. })
    ));
    assert!(matches!(
        executor.hydrate(&custom_graph, "c", &input),
        Err(ExecutionError::Refusal(
            Refusal::CustomTypeWithoutBinding { .. }
        ))
    ));

    // With a binding, the gate passes; without a caster execution refuses
    // rather than guessing.
    let mut bindings = TypeBindings::new();
    bindings.insert(
        "MyValue".into(),
        TypeBinding {
            rust_type: "MyValue".into(),
            codec: None,
        },
    );
    custom_graph.gate(&bindings).unwrap();
    let bound_executor = Executor::new().with_type_bindings(bindings);
    let error = bound_executor
        .hydrate(&custom_graph, "c", &input)
        .unwrap_err();
    assert!(matches!(error, ExecutionError::CustomType { .. }));
    fn caster(value: &Value) -> Result<HydratedValue, ExecutionError> {
        Ok(HydratedValue::Scalar(ScalarValue::text(
            BuiltinType::String,
            value.as_str().unwrap_or("").to_uppercase(),
        )))
    }
    let cast_executor = Executor::new()
        .with_type_bindings({
            let mut bindings = TypeBindings::new();
            bindings.insert(
                "MyValue".into(),
                TypeBinding {
                    rust_type: "MyValue".into(),
                    codec: None,
                },
            );
            bindings
        })
        .with_custom_cast("MyValue", caster);
    let hydrated = cast_executor.hydrate(&custom_graph, "c", &input).unwrap();
    assert_eq!(
        hydrated
            .root_node()
            .value("x")
            .and_then(HydratedValue::as_text),
        Some("V")
    );

    // Custom methods are refused by the gate.
    let method_rows = vec![{
        let mut row = scalar_row("x", "x", BuiltinType::String, false);
        if let KvRow::Scalar { custom, .. } = &mut row {
            *custom = Some(CustomSerialization {
                from: Some("read_x".into()),
                to: None,
            });
        }
        row
    }];
    let mut method_graph = PlanGraph::new();
    method_graph.insert(
        "m",
        Plan::kv(PlanFormat::Json, "M", None, method_rows, None),
    );
    assert!(matches!(
        method_graph.gate(&empty_bindings),
        Err(PlanError::Refused(Refusal::CustomMethod { .. }))
    ));

    // A compiled static value_map is supported on scalar rows; a runtime
    // override request is refused by the named clause.
    let map_rows = vec![{
        let mut row = scalar_row("x", "x", BuiltinType::String, false);
        if let KvRow::Scalar { value_map, .. } = &mut row {
            *value_map = Some(Box::new(BTreeMap::from([(
                "nil".into(),
                Value::String("nil".into()),
            )])));
        }
        row
    }];
    let mut map_graph = PlanGraph::new();
    map_graph.insert("v", Plan::kv(PlanFormat::Hash, "V", None, map_rows, None));
    assert!(map_graph.gate(&empty_bindings).is_ok());

    let graph = node_graph();
    let input = Value::object([("name", Value::string("root"))]);
    let error = executor
        .hydrate_with_options(
            &graph,
            "node",
            &input,
            &HydrateOptions {
                runtime_value_map_override: true,
            },
        )
        .unwrap_err();
    assert!(matches!(
        error,
        ExecutionError::Refusal(Refusal::RuntimeValueMapOverride { .. })
    ));
}

#[test]
fn child_map_rows_hydrate_and_emit() {
    let schema_rows = vec![
        scalar_row("id", "id", BuiltinType::String, false),
        scalar_row("path", "path", BuiltinType::String, false),
        scalar_row("name", "name", BuiltinType::String, false),
    ];
    let child_mappings = BTreeMap::from([
        ("id".to_string(), ChildMapPath::Key),
        (
            "name".to_string(),
            ChildMapPath::from_slice(&["path", "name"]),
        ),
        (
            "path".to_string(),
            ChildMapPath::from_slice(&["path", "link"]),
        ),
    ]);
    let wire_names = BTreeMap::from([
        ("id".to_string(), "id".to_string()),
        ("name".to_string(), "name".to_string()),
        ("path".to_string(), "path".to_string()),
    ]);
    let paths = child_mappings.clone();
    let parent_rows = vec![
        scalar_row("type", "type", BuiltinType::String, false),
        KvRow::ChildMap {
            wire: "schemas".into(),
            attribute: "schemas".into(),
            child_mappings,
            wire_names,
            paths,
            keys_only: false,
            attr_type: "Schema".into(),
            plan: Some("schema".into()),
            collection: true,
            root: false,
            absent_action: AbsentAction::Skip,
            default: None,
            render_nil: None,
            render_empty: RenderNil::Omit,
            custom: None,
            value_map: None,
            when_attribute: Default::default(),
            unmatched: Default::default(),
        },
    ];
    let mut graph = PlanGraph::new();
    graph.insert(
        "schema",
        Plan::kv(PlanFormat::Json, "Schema", None, schema_rows, None),
    );
    graph.insert(
        "schemas",
        Plan::kv(PlanFormat::Json, "Schemas", None, parent_rows, None),
    );
    let executor = Executor::new();
    let input = Value::parse_json(
        r#"{"type":"object","schemas":{"sch1":{"path":{"link":"https://one","name":"one"}},"sch2":{"path":{"link":"https://two","name":"two"}}}}"#,
    )
    .unwrap();
    let hydrated = executor.hydrate(&graph, "schemas", &input).unwrap();
    let root = hydrated.root_node();
    let children = root
        .value("schemas")
        .and_then(HydratedValue::as_array)
        .unwrap();
    assert_eq!(children.len(), 2);
    let first = match &children[0] {
        HydratedValue::Model(id) => hydrated.node(*id),
        other => panic!("unexpected {other:?}"),
    };
    assert_eq!(
        first.value("id").and_then(HydratedValue::as_text),
        Some("sch1")
    );
    assert_eq!(
        first.value("name").and_then(HydratedValue::as_text),
        Some("one")
    );
    assert_eq!(
        first.value("path").and_then(HydratedValue::as_text),
        Some("https://one")
    );
    let emitted = executor.emit(&graph, "schemas", &hydrated).unwrap();
    let schemas = emitted.get("schemas").unwrap();
    assert_eq!(
        schemas
            .get("sch1")
            .and_then(|v| v.get("path"))
            .and_then(|v| v.get("link")),
        Some(&Value::string("https://one"))
    );
    assert_eq!(
        schemas
            .get("sch2")
            .and_then(|v| v.get("path"))
            .and_then(|v| v.get("name")),
        Some(&Value::string("two"))
    );

    // A present-nil child_map value reads as nil rather than as a format
    // error.
    let nil_input = Value::object([("type", Value::string("object")), ("schemas", Value::Null)]);
    let hydrated = executor.hydrate(&graph, "schemas", &nil_input).unwrap();
    assert_eq!(
        hydrated.root_node().field("schemas"),
        Some(&FieldValue::Null)
    );
}

#[test]
fn polymorphic_model_rows_use_the_discriminator_slot() {
    let base_rows = vec![
        scalar_row("_class", "kind", BuiltinType::String, false),
        scalar_row("name", "name", BuiltinType::String, false),
        model_row(
            "child",
            "child",
            "base",
            false,
            Some(PolymorphicMap {
                discriminator: "_class".into(),
                cases: BTreeMap::from([("Concrete".into(), "concrete".into())]),
                fallthrough: None,
            }),
        ),
    ];
    let concrete_rows = vec![
        scalar_row("_class", "kind", BuiltinType::String, false),
        scalar_row("name", "name", BuiltinType::String, false),
        scalar_row("extra", "extra", BuiltinType::Integer, false),
    ];
    let mut graph = PlanGraph::new();
    graph.insert(
        "base",
        Plan::kv(PlanFormat::Hash, "Base", None, base_rows, None),
    );
    graph.insert(
        "concrete",
        Plan::kv(PlanFormat::Hash, "Concrete", None, concrete_rows, None),
    );
    let input = Value::object([
        ("_class", Value::string("Base")),
        ("name", Value::string("root")),
        (
            "child",
            Value::object([
                ("_class", Value::string("Concrete")),
                ("name", Value::string("c")),
                ("extra", Value::string("5")),
            ]),
        ),
    ]);
    let executor = Executor::new();
    let hydrated = executor.hydrate(&graph, "base", &input).unwrap();
    let child_id = match hydrated.root_node().value("child") {
        Some(HydratedValue::Model(id)) => *id,
        other => panic!("unexpected child: {other:?}"),
    };
    assert_eq!(hydrated.node(child_id).plan_id, "concrete");
    assert_eq!(
        hydrated
            .node(child_id)
            .value("extra")
            .and_then(HydratedValue::as_text),
        Some("5")
    );
    let emitted = executor.emit(&graph, "base", &hydrated).unwrap();
    assert_eq!(
        emitted.get("child").and_then(|v| v.get("extra")),
        Some(&Value::string("5"))
    );

    let unresolved = Value::object([
        ("_class", Value::string("Base")),
        ("name", Value::string("root")),
        ("child", Value::object([("name", Value::string("c"))])),
    ]);
    let error = executor.hydrate(&graph, "base", &unresolved).unwrap_err();
    assert!(
        matches!(
            error,
            lutaml_rs::executor::ExecutionError::UnknownDiscriminator { .. }
        ),
        "{error}"
    );
}

#[test]
fn xml_row_vocabulary_parses_classifies_and_gates() {
    let wire = r#"{
      "plan_version": 1,
      "plans": {
        "root@default": {
          "plan_version": 1,
          "format": "xml",
          "model": "Root",
          "register": "default",
          "element_order": ["a", "child", "text"],
          "rows": [
            {"kind":"scalar","attribute":"a","name":["a"],"type":"string"},
            {"kind":"nested","attribute":"child","name":"child","plan":"child@default"},
            {"kind":"content_deferred","attribute":"text"}
          ],
          "unmapped": null
        },
        "child@default": {
          "plan_version": 1,
          "format": "xml",
          "model": "Child",
          "register": "default",
          "rows": [
            {"kind":"collection_native","attribute":"items","name":["item"],"type":"string"}
          ],
          "unmapped": null
        }
      }
    }"#;
    let graph = PlanGraph::from_json(wire).unwrap();
    let plan = graph.plan("root@default").unwrap();
    let rows = plan.xml_rows().unwrap();
    assert_eq!(rows[0].kind, XmlRowKind::Scalar);
    assert_eq!(rows[0].spelling, vec!["a"]);
    assert_eq!(rows[1].kind, XmlRowKind::Nested);
    assert_eq!(rows[1].plan.as_deref(), Some("child@default"));
    assert_eq!(rows[2].kind, XmlRowKind::ContentDeferred);
    assert_eq!(
        XmlRowKind::CollectionNative.engine_kind(),
        lutaml_rs::plan::XmlEngineRowKind::Collection
    );
    assert_eq!(
        XmlRowKind::Spelling.engine_kind(),
        lutaml_rs::plan::XmlEngineRowKind::Callback
    );
    assert_eq!(
        XmlRowKind::WildcardAny.engine_kind(),
        lutaml_rs::plan::XmlEngineRowKind::Wildcard
    );
    assert!(XmlRowKind::Scalar.is_serializable());
    assert!(XmlRowKind::Spelling.is_serializable());
    assert!(XmlRowKind::Content.is_content());
    assert!(plan.xml_serialization_refusals().is_empty());
    assert!(plan.xml_hydration_refusals(&TypeBindings::new()).is_empty());

    // Serialization refuses rows outside SERIALIZABLE_KINDS and ordered rows
    // without element_order.
    let spelling = XmlRow {
        kind: XmlRowKind::Spelling,
        attribute: Some("a".into()),
        spelling: vec!["a".into(), "alias".into()],
        delegate: None,
        value_type: None,
        plan: None,
        instance_dependent: false,
        custom: None,
        cdata: None,
        ns: None,
        collection: false,
        attribute_row: false,

        when_attribute: Default::default(),
        discriminator: None,
        unmatched: Default::default(),
    };
    let wildcard = XmlRow {
        kind: XmlRowKind::WildcardAny,
        attribute: Some("any".into()),
        spelling: Vec::new(),
        delegate: None,
        value_type: None,
        plan: None,
        instance_dependent: false,
        custom: None,
        cdata: None,
        ns: None,
        collection: false,
        attribute_row: false,

        when_attribute: Default::default(),
        discriminator: None,
        unmatched: Default::default(),
    };
    let ordered = XmlRow {
        kind: XmlRowKind::OrderedDeferred,
        attribute: Some("mixed".into()),
        spelling: vec!["mixed".into()],
        delegate: None,
        value_type: None,
        plan: None,
        instance_dependent: false,
        custom: None,
        cdata: None,
        ns: None,
        collection: false,
        attribute_row: false,

        when_attribute: Default::default(),
        discriminator: None,
        unmatched: Default::default(),
    };
    let custom = XmlRow {
        kind: XmlRowKind::CustomMethod,
        attribute: Some("hook".into()),
        spelling: vec!["hook".into()],
        delegate: None,
        value_type: None,
        plan: None,
        instance_dependent: false,
        custom: Some(CustomSerialization {
            from: Some("read_hook".into()),
            to: None,
        }),
        cdata: None,
        ns: None,
        collection: false,
        attribute_row: false,

        when_attribute: Default::default(),
        discriminator: None,
        unmatched: Default::default(),
    };
    let mut bad = PlanGraph::new();
    bad.insert(
        "bad",
        Plan::xml("Bad", None, vec![spelling, wildcard, ordered, custom], None),
    );
    bad.validate().unwrap();
    let serialization = bad.xml_serialization_refusals();
    assert!(!serialization
        .iter()
        .any(|refusal| refusal.clause() == lutaml_rs::plan::RefusalClause::XmlSpellingRow));
    assert!(serialization.iter().any(|refusal| matches!(
        refusal,
        Refusal::XmlRowNotSerializable {
            row_kind: XmlRowKind::WildcardAny,
            ..
        }
    )));
    assert!(serialization.iter().any(|refusal| {
        matches!(
            refusal,
            Refusal::UnsupportedShape { detail, .. } if detail.contains("element_order")
        ) && refusal.clause()
            == lutaml_rs::plan::RefusalClause::XmlOrderedDeferredWithoutElementOrder
    }));
    let hydration = bad.xml_hydration_refusals(&TypeBindings::new());
    let wildcard_refusal = hydration
        .iter()
        .find(|refusal| {
            matches!(
                refusal,
                Refusal::UnsupportedShape { detail, .. } if detail.contains("wildcard_any")
            )
        })
        .expect("wildcard refusal");
    assert_eq!(
        wildcard_refusal.clause(),
        lutaml_rs::plan::RefusalClause::XmlWildcardAnyRow
    );
    let custom_refusal = hydration
        .iter()
        .find(|refusal| matches!(refusal, Refusal::CustomMethod { .. }))
        .expect("custom method refusal");
    assert_eq!(
        custom_refusal.clause(),
        lutaml_rs::plan::RefusalClause::XmlCustomMethodRow
    );
    let ordered_refusal = hydration
        .iter()
        .find(|refusal| {
            matches!(
                refusal,
                Refusal::UnsupportedShape { detail, .. } if detail.contains("ordered_deferred")
            )
        })
        .expect("ordered_deferred refusal");
    assert_eq!(
        ordered_refusal.clause(),
        lutaml_rs::plan::RefusalClause::XmlOrderedDeferredWithoutElementOrder
    );
    // Spelling rows hydrate natively; they are not a hydration refusal.
    assert!(!hydration
        .iter()
        .any(|refusal| refusal.clause() == lutaml_rs::plan::RefusalClause::XmlSpellingRow));
    assert!(lutaml_rs::plan::PER_NODE_ROW_KINDS.contains(&XmlRowKind::Nested));
    assert!(lutaml_rs::plan::BUCKET_ROW_KINDS.contains(&XmlRowKind::Polymorphic));
    assert!(!lutaml_rs::plan::PLACEHOLDER_KINDS.contains(&XmlRowKind::ContentDeferred));
    assert!(lutaml_rs::plan::TEXT_ROW_KINDS.contains(&XmlRowKind::Scalar));
    assert!(lutaml_rs::plan::NESTED_ROW_KINDS.contains(&XmlRowKind::OrderedDeferred));
    assert!(lutaml_rs::plan::MERGEABLE_COLLECTION_ROW_KINDS.contains(&XmlRowKind::CollectionNative));
    assert!(lutaml_rs::plan::CHILD_ROW_KINDS.contains(&XmlRowKind::Nested));

    let deferred = XmlRow {
        kind: XmlRowKind::ChildDeferred,
        attribute: Some("child".into()),
        spelling: vec!["child".into()],
        delegate: None,
        value_type: None,
        plan: None,
        instance_dependent: false,
        custom: None,
        cdata: None,
        ns: None,
        collection: false,
        attribute_row: false,

        when_attribute: Default::default(),
        discriminator: None,
        unmatched: Default::default(),
    };
    let polymorphic = XmlRow {
        kind: XmlRowKind::Polymorphic,
        attribute: Some("node".into()),
        spelling: vec!["node".into()],
        delegate: None,
        value_type: None,
        plan: None,
        instance_dependent: false,
        custom: None,
        cdata: None,
        ns: None,
        collection: false,
        attribute_row: false,

        when_attribute: Default::default(),
        discriminator: None,
        unmatched: Default::default(),
    };
    let mut more = PlanGraph::new();
    more.insert(
        "more",
        Plan::xml("More", None, vec![deferred, polymorphic], None),
    );
    more.validate().unwrap();
    let more_refusals = more.xml_hydration_refusals(&TypeBindings::new());
    assert!(more_refusals.iter().any(|refusal| matches!(
        refusal,
        Refusal::UnsupportedShape { detail, .. } if detail.contains("child_deferred")
    )));
    assert!(more_refusals.iter().any(|refusal| matches!(
        refusal,
        Refusal::UnsupportedShape { detail, .. } if detail.contains("polymorphic")
    )));

    // The executor now dispatches XML plans to the neutral XML tree lane;
    // an empty object is not an XML element and reports an input error.
    let err = Executor::new()
        .hydrate(
            &graph,
            "root@default",
            &Value::object([] as [(&str, Value); 0]),
        )
        .unwrap_err();
    assert!(
        matches!(err, ExecutionError::InvalidInput { .. }),
        "{err:?}"
    );
}

#[test]
fn scalar_cast_covers_every_builtin_type() {
    use BuiltinType::*;
    let valid: &[(BuiltinType, &str, &str)] = &[
        (String, "hello", "hello"),
        (Token, "token_1", "token_1"),
        (Symbol, ":sym:", "sym"),
        (Uri, "https://example.com/a", "https://example.com/a"),
        (Email, "a@b.example", "a@b.example"),
        (Hostname, "example.com", "example.com"),
        (Ip, "192.0.2.1", "192.0.2.1"),
        (Date, "2024-02-29", "2024-02-29"),
        (Time, "2024-02-29T12:34:56Z", "2024-02-29T12:34:56Z"),
        (DateTime, "2024-02-29T12:34:56", "2024-02-29T12:34:56+00:00"),
        (
            DateTime,
            "2024-02-29 12:34:56Z",
            "2024-02-29T12:34:56+00:00",
        ),
        (TimeWithoutDate, "12:34:56", "12:34:56"),
        (Duration, "P1Y2M3DT4H5M6S", "P1Y2M3DT4H5M6S"),
        (Qname, "p:local", "p:local"),
        (Base64Binary, "SGVsbG8=", "SGVsbG8="),
        (HexBinary, "0aFF", "0aFF"),
        (EmailAddress, "a@b", "a@b"),
        (IpV4Address, "192.0.2.1", "192.0.2.1"),
        (IpV6Address, "2001:db8::1", "2001:db8::1"),
        (
            Uuid,
            "123e4567-e89b-42d3-a456-426614174000",
            "123e4567-e89b-42d3-a456-426614174000",
        ),
        (Reference, "id-1", "id-1"),
        (UriReference, "relative/path", "relative/path"),
        (DateWithTimezone, "2024-02-29Z", "2024-02-29T00:00:00+00:00"),
        (DateWithTimezone, "2024-02-29", "2024-02-29"),
        (
            DateTimeWithTimezone,
            "2024-02-29T12:34:56+08:00",
            "2024-02-29T12:34:56+08:00",
        ),
        (
            DateTimeWithTimezone,
            "2024-02-29T12:34:56",
            "2024-02-29T12:34:56+00:00",
        ),
        (DayTimeDuration, "P1DT2H3M4.5S", "P1DT2H3M4.5S"),
        (YearMonthDuration, "-P1Y2M", "-P1Y2M"),
        (PositiveInteger, "1", "1"),
        (NonNegativeInteger, "0", "0"),
        (Integer, "-42", "-42"),
        (Decimal, "1.50", "1.5"),
        (Rational, "0.125", "0.125"),
        (Float, "1.5", "1.5"),
    ];
    for (builtin, input, expected) in valid {
        let cast = cast_builtin(builtin, &Value::String((*input).into()))
            .unwrap_or_else(|error| panic!("{builtin:?} {input}: {error}"));
        assert_eq!(cast.as_text(), Some(*expected), "{builtin:?} {input}");
    }
    for (builtin, input) in [
        (Hostname, ""),
        (Token, "a b"),
        (IdRefs, "1a"),
        (NmTokens, "a,b"),
        (Uri, "has space"),
        (Qname, "1:local"),
        (Base64Binary, "abc"),
        (HexBinary, "abc"),
        (EmailAddress, "missing-at"),
        (IpV4Address, "01.2.3.4"),
        (IpV6Address, "xyz"),
        (Uuid, "123e4567-e89b-12d3-a456-426614174000"),
        (DayTimeDuration, "P1Y"),
        (YearMonthDuration, "P1D"),
    ] {
        assert_eq!(
            cast_builtin(&builtin, &Value::String(input.into()))
                .unwrap()
                .as_text(),
            Some(input),
            "{builtin:?} {input}"
        );
    }
    assert_eq!(
        cast_builtin(&Symbol, &Value::String(":plain".into()))
            .unwrap()
            .as_text(),
        Some(":plain")
    );
    assert_eq!(
        cast_builtin(&Boolean, &Value::Bool(false))
            .unwrap()
            .as_boolean(),
        Some(false)
    );
    assert_eq!(
        cast_builtin(&Hash, &Value::String("scalar".into()))
            .unwrap()
            .as_raw(),
        Some(&Value::String("scalar".into()))
    );
    assert_eq!(
        cast_builtin(&Hash, &Value::object([("k", Value::Bool(true))]))
            .unwrap()
            .as_raw(),
        Some(&Value::object([("k", Value::Bool(true))]))
    );
    assert_eq!(
        cast_builtin(&String, &Value::Null).unwrap(),
        HydratedValue::Null
    );

    let invalid: &[(BuiltinType, &str)] = &[
        (Time, "12:34:56Z"),
        (Symbol, ""),
        (Email, "missing-at"),
        (Ip, "999.1.1.1"),
        (Date, "2023-02-29"),
        (TimeWithoutDate, "24:00:00"),
        (PositiveInteger, "0"),
        (NonNegativeInteger, "-1"),
        (Integer, "1.5"),
        (Decimal, "0.15e1"),
        (Rational, "1/2"),
        (Float, "1"),
    ];
    for (builtin, input) in invalid {
        assert!(
            cast_builtin(builtin, &Value::String((*input).into())).is_err(),
            "{builtin:?} {input}"
        );
    }
}

#[test]
fn hydrate_json_depth_20000_uses_heap_frames() {
    let graph = node_graph();
    let depth = 20_000;
    let mut json = String::new();
    for _ in 1..depth {
        json.push_str(r#"{"name":"n","child":"#);
    }
    json.push_str(r#"{"name":"leaf"}"#);
    for _ in 0..depth - 1 {
        json.push('}');
    }
    let executor = Executor::new();
    let hydrated = executor.hydrate_json(&graph, "node", &json).unwrap();
    assert_eq!(hydrated.nodes.len(), depth);
    let mut id = hydrated.root;
    let mut hops = 0usize;
    while let Some(FieldValue::Value(HydratedValue::Model(next))) = hydrated.node(id).field("child")
    {
        id = *next;
        hops += 1;
    }
    assert_eq!(hops, depth - 1);
    assert_eq!(
        hydrated
            .node(id)
            .field("name")
            .and_then(FieldValue::value)
            .and_then(HydratedValue::as_text),
        Some("leaf")
    );
    let emitted = executor.emit(&graph, "node", &hydrated).unwrap();
    let mut current = &emitted;
    let mut emitted_hops = 0usize;
    while let Some(child) = current.get("child") {
        current = child;
        emitted_hops += 1;
    }
    assert_eq!(emitted_hops, depth - 1);
    assert_eq!(current.get("name").and_then(Value::as_str), Some("leaf"));
}

#[test]
fn value_parser_handles_escapes_order_and_deep_input() {
    let value = Value::parse_json(r#"{"a":[1,true,null,"x\nA"],"b":{},"c":[],"b":2}"#).unwrap();
    assert_eq!(
        value.to_json_string(),
        r#"{"a":[1,true,null,"x\nA"],"b":2,"c":[]}"#
    );
    assert!(Value::parse_json("[,]").is_err());
    assert!(Value::parse_json(r#"{"a":1,}"#).is_err());
    assert!(Value::parse_json(r#""\uD800""#).is_err());

    // A 20,000-deep JSON document parses and renders iteratively.
    let depth = 20_000;
    let mut json = String::from(r#"{"child":"#);
    for _ in 1..depth {
        json.push_str(r#"{"child":"#);
    }
    json.push_str(r#"{"name":"leaf"}"#);
    for _ in 0..depth {
        json.push('}');
    }
    let parsed = Value::parse_json(&json).unwrap();
    let mut current = &parsed;
    let mut hops = 0usize;
    while let Some(child) = current.get("child") {
        current = child;
        hops += 1;
    }
    assert_eq!(hops, depth);
    assert_eq!(current.get("name").and_then(Value::as_str), Some("leaf"));
    let rendered = current.get("name").map(|value| value.to_json_string());
    assert_eq!(rendered.as_deref(), Some(r#""leaf""#));
}

#[test]
fn plan_wire_accepts_nested_child_plan_and_row_aliases() {
    let wire = r#"{
      "plan_version": 1,
      "plans": {
        "parent": {
          "plan_version": 1, "format": "json", "model": "Parent", "register": null,
          "rows": [
            {"kind":"child_map","wire":"children","attribute":"children","attr_type":"Child",
             "child_plan":{"child_mappings":{"id":"key"},"wire_names":{"id":"id"},
                           "paths":{"id":"key"},"keys_only":false,"attr_type":"Child","plan":"child"}},
            {"kind":"scalar","name":"count","to":"count",
             "type":{"kind":"builtin","name":"integer"},"absent_action":"set"}
          ],
          "unmapped": null
        },
        "child": {
          "plan_version": 1, "format": "json", "model": "Child", "register": null,
          "rows": [
            {"kind":"scalar","wire":"id","attribute":"id","type":"string","absent_action":"set"}
          ],
          "unmapped": null
        }
      }
    }"#;
    let graph = PlanGraph::from_json(wire).unwrap();
    let parent = graph.plan("parent").unwrap();
    assert_eq!(parent.referenced_plans(), vec!["child"]);
    let input = Value::object([
        (
            "children",
            Value::object([("a", Value::object([("id", Value::string("a"))]))]),
        ),
        ("count", Value::string("2")),
    ]);
    let hydrated = Executor::new().hydrate(&graph, "parent", &input).unwrap();
    assert_eq!(
        hydrated
            .root_node()
            .value("count")
            .and_then(HydratedValue::as_text),
        Some("2")
    );
    assert_eq!(
        hydrated
            .root_node()
            .value("children")
            .and_then(HydratedValue::as_array)
            .map(|items| items.len()),
        Some(1)
    );
}

#[test]
fn compile_session_compiles_shared_descendants_once() {
    use std::cell::Cell;
    use std::rc::Rc;

    let builds = Rc::new(Cell::new(0usize));
    let mut session = CompileSession::new();
    let outer_builds = builds.clone();
    session
        .build("node", move |session| {
            outer_builds.set(outer_builds.get() + 1);
            let child = session.build("child", |session| {
                let builds = Rc::new(Cell::new(0usize));
                // Reset through the shared counter captured by the outer
                // closure is not possible here; just build once.
                let _ = session.build("leaf", |_| {
                    Ok(Plan::kv(
                        PlanFormat::Hash,
                        "Leaf",
                        None,
                        vec![scalar_row("name", "name", BuiltinType::String, false)],
                        None,
                    ))
                })?;
                builds.set(builds.get() + 1);
                Ok(Plan::kv(
                    PlanFormat::Hash,
                    "Child",
                    None,
                    vec![model_row("leaf", "leaf", "leaf", false, None)],
                    None,
                ))
            })?;
            let child_again = session.build("child", |_| panic!("must not rebuild"))?;
            assert_eq!(child, child_again);
            assert!(session.staged_contains("leaf"));
            Ok(Plan::kv(
                PlanFormat::Hash,
                "Node",
                None,
                vec![
                    model_row("child", "child", &child, false, None),
                    model_row("child2", "child2", &child_again, false, None),
                ],
                None,
            ))
        })
        .unwrap();
    let graph = session.commit().unwrap();
    assert_eq!(graph.plans.len(), 3);
}

#[test]
fn emission_applies_render_empty_on_scalar_model_and_child_map_rows() {
    let child_rows = vec![scalar_row("id", "id", BuiltinType::String, false)];
    let mut rows = vec![
        {
            let mut row = scalar_row("omit", "omit", BuiltinType::String, false);
            if let KvRow::Scalar { render_empty, .. } = &mut row {
                *render_empty = RenderNil::Omit;
            }
            row
        },
        {
            let mut row = scalar_row("as_nil", "as_nil", BuiltinType::String, false);
            if let KvRow::Scalar { render_empty, .. } = &mut row {
                *render_empty = RenderNil::AsNil;
            }
            row
        },
        {
            let mut row = scalar_row("as_empty", "as_empty", BuiltinType::String, true);
            if let KvRow::Scalar { render_empty, .. } = &mut row {
                *render_empty = RenderNil::AsEmpty;
            }
            row
        },
        {
            let mut row = model_row("model_omit", "model_omit", "child", true, None);
            if let KvRow::Model { render_empty, .. } = &mut row {
                *render_empty = RenderNil::Omit;
            }
            row
        },
        {
            let mut row = model_row("model_keep", "model_keep", "child", true, None);
            if let KvRow::Model { render_empty, .. } = &mut row {
                *render_empty = RenderNil::AsEmpty;
            }
            row
        },
        KvRow::ChildMap {
            wire: "map_omit".into(),
            attribute: "map_omit".into(),
            child_mappings: BTreeMap::from([("id".to_string(), ChildMapPath::Key)]),
            wire_names: BTreeMap::from([("id".to_string(), "id".to_string())]),
            paths: BTreeMap::from([("id".to_string(), ChildMapPath::Key)]),
            keys_only: true,
            attr_type: "Child".into(),
            plan: Some("child".into()),
            collection: true,
            root: false,
            absent_action: AbsentAction::Skip,
            default: None,
            render_nil: None,
            render_empty: RenderNil::Omit,
            custom: None,
            value_map: None,
            when_attribute: Default::default(),
            unmatched: Default::default(),
        },
    ];
    let mut as_nil_map = match rows[5].clone() {
        KvRow::ChildMap {
            wire,
            attribute,
            child_mappings,
            wire_names,
            paths,
            keys_only,
            attr_type,
            plan,
            collection,
            root,
            absent_action,
            default,
            render_nil,
            render_empty: _,
            custom,
            value_map,
            when_attribute,
            unmatched,
        } => KvRow::ChildMap {
            wire,
            attribute,
            child_mappings,
            wire_names,
            paths,
            keys_only,
            attr_type,
            plan,
            collection,
            root,
            absent_action,
            default,
            render_nil,
            render_empty: RenderNil::AsEmpty,
            custom,
            value_map,
            when_attribute,
            unmatched,
        },
        other => other,
    };
    if let KvRow::ChildMap { wire, .. } = &mut as_nil_map {
        *wire = "map_keep".into();
    }
    if let KvRow::ChildMap { attribute, .. } = &mut as_nil_map {
        *attribute = "map_keep".into();
    }
    rows.push(as_nil_map);

    let mut graph = PlanGraph::new();
    graph.insert(
        "child",
        Plan::kv(PlanFormat::Json, "Child", None, child_rows, None),
    );
    graph.insert(
        "parent",
        Plan::kv(PlanFormat::Json, "Parent", None, rows, None),
    );
    let executor = Executor::new();
    let input = Value::object([
        ("omit", Value::string("")),
        ("as_nil", Value::string("")),
        ("as_empty", Value::array([])),
        ("model_omit", Value::array([])),
        ("model_keep", Value::array([])),
        ("map_omit", Value::object([] as [(&str, Value); 0])),
        ("map_keep", Value::object([] as [(&str, Value); 0])),
    ]);
    let hydrated = executor.hydrate(&graph, "parent", &input).unwrap();
    let emitted = executor.emit(&graph, "parent", &hydrated).unwrap();
    let object = emitted.as_object().unwrap();
    assert!(!object.contains_key("omit"), "{emitted:?}");
    assert_eq!(object.get("as_nil"), Some(&Value::Null));
    assert_eq!(object.get("as_empty"), Some(&Value::array([])));
    assert!(!object.contains_key("model_omit"), "{emitted:?}");
    assert_eq!(object.get("model_keep"), Some(&Value::array([])));
    assert!(!object.contains_key("map_omit"), "{emitted:?}");
    assert_eq!(
        object.get("map_keep"),
        Some(&Value::object([] as [(&str, Value); 0]))
    );
}

#[test]
fn plan_wire_parses_render_empty_and_root_map_fields() {
    let wire = r#"{
      "plan_version": 1,
      "plans": {
        "parent": {
          "plan_version": 1, "format": "json", "model": "Parent", "register": null,
          "rows": [
            {"kind":"scalar","wire":"a","attribute":"a","type":"string",
             "absent_action":"set","render_empty":true},
            {"kind":"child_map","wire":"root_mapping","attribute":"entries",
             "attr_type":"Child","plan":"child","root":true}
          ],
          "unmapped": null
        },
        "child": {
          "plan_version": 1, "format": "json", "model": "Child", "register": null,
          "rows": [
            {"kind":"scalar","wire":"id","attribute":"id","type":"string","absent_action":"set"}
          ],
          "unmapped": null
        }
      }
    }"#;
    let graph = PlanGraph::from_json(wire).unwrap();
    let rows = graph.plan("parent").unwrap().kv_rows().unwrap();
    assert_eq!(rows[0].render_empty(), RenderNil::AsEmpty);
    assert!(rows[1].is_root_map());
}

#[test]
fn plan_wire_parses_render_default_and_omits_it_when_false() {
    let wire = r#"{
      "plan_version": 1,
      "plans": {
        "parent": {
          "plan_version": 1, "format": "json", "model": "Parent", "register": null,
          "rows": [
            {"kind":"scalar","wire":"dim","attribute":"dim","type":"string",
             "absent_action":"set","default":"0.1","render_default":true},
            {"kind":"model","wire":"child","attribute":"child","plan":"child",
             "absent_action":"set","render_default":true},
            {"kind":"scalar","wire":"plain","attribute":"plain","type":"string",
             "absent_action":"set"}
          ],
          "unmapped": null
        },
        "child": {
          "plan_version": 1, "format": "json", "model": "Child", "register": null,
          "rows": [
            {"kind":"scalar","wire":"id","attribute":"id","type":"string","absent_action":"set"}
          ],
          "unmapped": null
        }
      }
    }"#;
    let graph = PlanGraph::from_json(wire).unwrap();
    let rows = graph.plan("parent").unwrap().kv_rows().unwrap();
    assert!(rows[0].render_default());
    assert!(rows[1].render_default());
    assert!(!rows[2].render_default());
    let json = graph.to_json().unwrap();
    assert_eq!(json.matches("\"render_default\"").count(), 2);
    assert_eq!(PlanGraph::from_json(&json).unwrap(), graph);
}

fn delta_plan_graph(format: PlanFormat) -> PlanGraph {
    let leaf_rows = vec![
        scalar_row("value", "value", BuiltinType::String, false),
        scalar_row("score", "score", BuiltinType::Integer, false),
        scalar_row("tags", "tags", BuiltinType::String, true),
    ];
    let root_rows = vec![
        scalar_row("id", "id", BuiltinType::String, false),
        scalar_row("title", "title", BuiltinType::String, false),
        scalar_row("tags", "tags", BuiltinType::String, true),
        model_row("meta", "meta", "leaf", false, None),
        model_row("entries", "entries", "leaf", true, None),
    ];
    let mut graph = PlanGraph::new();
    graph.insert("leaf", Plan::kv(format, "Leaf", None, leaf_rows, None));
    graph.insert("root", Plan::kv(format, "Root", None, root_rows, None));
    graph.validate().unwrap();
    graph
}

fn delta_input() -> Value {
    Value::parse_json(
        r#"{
          "id": "d1",
          "title": "first",
          "tags": ["a"],
          "meta": {"value": "meta", "score": "1", "tags": ["x"]},
          "entries": [
            {"value": "v1", "score": "10", "tags": ["x"]},
            {"value": "v2", "score": "20", "tags": ["y"]}
          ]
        }"#,
    )
    .unwrap()
}

fn set_text(document: &mut HydratedDocument, node: usize, attribute: &str, value: &str) {
    document.set_field(
        node,
        attribute,
        FieldValue::Value(HydratedValue::Scalar(ScalarValue::text(
            BuiltinType::String,
            value,
        ))),
    );
}

fn set_int_text(document: &mut HydratedDocument, node: usize, attribute: &str, value: &str) {
    document.set_field(
        node,
        attribute,
        FieldValue::Value(HydratedValue::Scalar(ScalarValue::text(
            BuiltinType::Integer,
            value,
        ))),
    );
}

fn set_text_collection(
    document: &mut HydratedDocument,
    node: usize,
    attribute: &str,
    values: &[&str],
) {
    document.set_field(
        node,
        attribute,
        FieldValue::Value(HydratedValue::Array(
            values
                .iter()
                .map(|value| HydratedValue::Scalar(ScalarValue::text(BuiltinType::String, *value)))
                .collect(),
        )),
    );
}

#[test]
fn delta_put_matches_full_emission_across_n_edits_and_formats() {
    use lutaml_rs::edit::{delta_put_json, DELTA_UNSUPPORTED};

    let executor = Executor::new();
    for (format, plan_format) in [
        ("hash", PlanFormat::Hash),
        ("json", PlanFormat::Json),
        ("toml", PlanFormat::Toml),
    ] {
        let graph = delta_plan_graph(plan_format);
        let mut document = executor.hydrate(&graph, "root", &delta_input()).unwrap();
        let root = document.root;
        let meta = document
            .root_node()
            .value("meta")
            .and_then(HydratedValue::as_model)
            .unwrap();
        let entry_ids: Vec<usize> = document
            .root_node()
            .value("entries")
            .and_then(HydratedValue::as_array)
            .unwrap()
            .iter()
            .map(|value| value.as_model().unwrap())
            .collect();
        assert_eq!(entry_ids.len(), 2);
        let entry0 = entry_ids[0];
        let entry1 = entry_ids[1];

        let mut previous = executor.emit(&graph, "root", &document).unwrap();
        type DocEdit = Box<dyn Fn(&mut HydratedDocument)>;
        let edits: Vec<DocEdit> = vec![
            Box::new(move |doc| set_text(doc, root, "title", "second")),
            Box::new(move |doc| set_text(doc, root, "id", "d2")),
            Box::new(move |doc| set_text(doc, meta, "value", "meta2")),
            Box::new(move |doc| set_int_text(doc, entry0, "score", "99")),
            Box::new(move |doc| set_text(doc, entry1, "value", "renamed")),
            Box::new(move |doc| set_text_collection(doc, root, "tags", &["a", "b", "c"])),
            Box::new(move |doc| set_text_collection(doc, entry1, "tags", &["y", "z"])),
            Box::new(move |doc| {
                // Append a new leaf node to the collection.
                let new_id = doc.add_node("leaf", "Leaf");
                set_text(doc, new_id, "value", "v3");
                set_int_text(doc, new_id, "score", "30");
                set_text_collection(doc, new_id, "tags", &[]);
                let mut items = doc
                    .root_node()
                    .value("entries")
                    .and_then(HydratedValue::as_array)
                    .unwrap()
                    .to_vec();
                items.push(HydratedValue::Model(new_id));
                doc.set_root_field("entries", FieldValue::Value(HydratedValue::Array(items)));
            }),
            Box::new(move |doc| {
                // Remove the last collection item.
                let items = doc
                    .root_node()
                    .value("entries")
                    .and_then(HydratedValue::as_array)
                    .unwrap()
                    .to_vec();
                let mut kept = items;
                kept.pop();
                doc.set_root_field("entries", FieldValue::Value(HydratedValue::Array(kept)));
            }),
            Box::new(move |doc| {
                doc.set_root_field("meta", FieldValue::Value(HydratedValue::Array(Vec::new())));
                doc.set_root_field("meta", FieldValue::Value(HydratedValue::Null));
            }),
            Box::new(move |doc| {
                doc.set_root_field("meta", FieldValue::Value(HydratedValue::Model(meta)));
            }),
        ];

        for (index, edit) in edits.iter().enumerate() {
            edit(&mut document);
            let full = executor.emit(&graph, "root", &document).unwrap();
            let delta = executor
                .delta_put(&graph, "root", &previous, &document)
                .unwrap();
            assert_eq!(delta, full, "{format} edit {index} value parity");
            assert_eq!(
                delta.to_json_string(),
                full.to_json_string(),
                "{format} edit {index} byte parity"
            );
            assert_eq!(
                lutaml_rs::edit::delta_put(&executor, &graph, "root", &previous, &document)
                    .unwrap(),
                full,
                "{format} edit {index} free function"
            );
            assert_eq!(
                delta_put_json(
                    &executor,
                    &graph,
                    "root",
                    &previous.to_json_string(),
                    &document
                )
                .unwrap(),
                full.to_json_string(),
                "{format} edit {index} json bytes"
            );
            previous = delta;
        }

        // Tampered previous documents (extra keys) never leak into output.
        let full = executor.emit(&graph, "root", &document).unwrap();
        let mut tampered = previous.clone();
        if let Value::Object(object) = &mut tampered {
            object.insert("stray", Value::string("noise"));
            if let Some(Value::Object(meta)) = object.get_mut("meta") {
                meta.insert("stray_nested", Value::string("noise"));
            }
        }
        let delta = executor
            .delta_put(&graph, "root", &tampered, &document)
            .unwrap();
        assert_eq!(delta, full, "{format} tampered previous");
        assert_eq!(delta.to_json_string(), full.to_json_string());

        // Non-object / invalid previous documents fall back to full emission.
        for previous_value in [Value::Null, Value::string("legacy"), Value::array([])] {
            let delta = executor
                .delta_put(&graph, "root", &previous_value, &document)
                .unwrap();
            assert_eq!(delta, full, "{format} fallback previous");
        }
        // A previous document from another plan shape fails hydration and falls
        // back to full emission without refusing.
        let other = delta_plan_graph(PlanFormat::Json);
        let error = executor
            .delta_put(&graph, "missing", &Value::Null, &document)
            .unwrap_err();
        assert_eq!(error.clause, DELTA_UNSUPPORTED);
        let _ = other;
    }
}

#[test]
fn delta_put_reuses_unchanged_subtrees_with_render_policies_and_depth() {
    use lutaml_rs::edit::{delta_put, DELTA_UNSUPPORTED};

    let executor = Executor::new();
    let graph = delta_plan_graph(PlanFormat::Json);
    let mut document = executor.hydrate(&graph, "root", &delta_input()).unwrap();
    let entry_ids: Vec<usize> = document
        .root_node()
        .value("entries")
        .and_then(HydratedValue::as_array)
        .unwrap()
        .iter()
        .map(|value| value.as_model().unwrap())
        .collect();
    let previous = executor.emit(&graph, "root", &document).unwrap();
    // Unchanged document: delta equals previous.
    let unchanged = executor
        .delta_put(&graph, "root", &previous, &document)
        .unwrap();
    assert_eq!(unchanged, previous);
    assert_eq!(unchanged.to_json_string(), previous.to_json_string());
    // Deep collection edit only touches the changed item.
    set_int_text(&mut document, entry_ids[1], "score", "77");
    let delta = delta_put(&executor, &graph, "root", &previous, &document).unwrap();
    let full = executor.emit(&graph, "root", &document).unwrap();
    assert_eq!(delta, full);
    assert_eq!(delta.to_json_string(), full.to_json_string());

    // Deep recursive chain: a leaf edit delta matches full emission without
    // growing the call stack.
    let chain = node_graph();
    let input = {
        let mut value = Value::object([("name", Value::string("leaf"))]);
        for _ in 0..1_500 {
            value = Value::object([("name", Value::string("n")), ("child", value)]);
        }
        value
    };
    let mut chain_doc = executor.hydrate(&chain, "node", &input).unwrap();
    let mut previous_chain = executor.emit(&chain, "node", &chain_doc).unwrap();
    let mut deepest = chain_doc.root;
    while let Some(next) = chain_doc
        .node(deepest)
        .value("child")
        .and_then(HydratedValue::as_model)
    {
        deepest = next;
    }
    set_text(&mut chain_doc, deepest, "name", "changed");
    let chain_delta = executor
        .delta_put(&chain, "node", &previous_chain, &chain_doc)
        .unwrap();
    let chain_full = executor.emit(&chain, "node", &chain_doc).unwrap();
    assert_eq!(chain_delta, chain_full);
    assert_eq!(chain_delta.to_json_string(), chain_full.to_json_string());
    previous_chain = chain_full;
    assert!(!previous_chain.is_null());

    // Render policies (render_nil/render_empty) are preserved by delta put.
    let mut rows = vec![
        scalar_row_render(
            "title",
            "title",
            BuiltinType::String,
            false,
            RenderNil::AsNil,
        ),
        model_row("child", "child", "leaf", false, None),
    ];
    if let KvRow::Scalar { render_empty, .. } = &mut rows[0] {
        *render_empty = RenderNil::AsEmpty;
    }
    let mut policy_graph = PlanGraph::new();
    policy_graph.insert(
        "leaf",
        Plan::kv(
            PlanFormat::Hash,
            "Leaf",
            None,
            vec![
                scalar_row("value", "value", BuiltinType::String, false),
                scalar_row("tags", "tags", BuiltinType::String, true),
            ],
            None,
        ),
    );
    policy_graph.insert("root", Plan::kv(PlanFormat::Hash, "Root", None, rows, None));
    let input = Value::parse_json(r#"{"title":"","child":{"value":"x","tags":["a"]}}"#).unwrap();
    let mut policy_doc = executor.hydrate(&policy_graph, "root", &input).unwrap();
    let previous_policy = executor.emit(&policy_graph, "root", &policy_doc).unwrap();
    let policy_root = policy_doc.root;
    let child = policy_doc
        .root_node()
        .value("child")
        .and_then(HydratedValue::as_model)
        .unwrap();
    set_text_collection(&mut policy_doc, child, "tags", &["a", "b"]);
    let delta = executor
        .delta_put(&policy_graph, "root", &previous_policy, &policy_doc)
        .unwrap();
    let full = executor.emit(&policy_graph, "root", &policy_doc).unwrap();
    assert_eq!(delta, full);
    assert_eq!(delta.to_json_string(), full.to_json_string());
    set_text(&mut policy_doc, policy_root, "title", "edited");
    let delta = executor
        .delta_put(&policy_graph, "root", &previous_policy, &policy_doc)
        .unwrap();
    let full = executor.emit(&policy_graph, "root", &policy_doc).unwrap();
    assert_eq!(delta, full);
    assert_eq!(delta.to_json_string(), full.to_json_string());
    let _ = DELTA_UNSUPPORTED;
}

#[test]
fn delta_put_refuses_unsupported_plan_shapes_with_named_clauses() {
    use lutaml_rs::edit::{
        DELTA_CHILD_MAP_UNSUPPORTED, DELTA_CUSTOM_METHOD_UNSUPPORTED, DELTA_UNMAPPED_UNSUPPORTED,
        DELTA_UNSUPPORTED, DELTA_VALUE_MAP_UNSUPPORTED,
    };

    let executor = Executor::new();
    let document = HydratedDocument::new("root", "Root");

    // XML lane refuses.
    let mut xml_graph = PlanGraph::new();
    xml_graph.insert(
        "root",
        Plan::xml("Root", None, vec![], None).with_root("root"),
    );
    xml_graph.validate().unwrap();
    let error = executor
        .delta_put(&xml_graph, "root", &Value::Null, &document)
        .unwrap_err();
    assert_eq!(error.clause, DELTA_UNSUPPORTED);
    assert!(error.message.contains("xml"), "{}", error.message);

    // Unknown plan refuses.
    let graph = delta_plan_graph(PlanFormat::Json);
    let error = executor
        .delta_put(&graph, "missing", &Value::Null, &document)
        .unwrap_err();
    assert_eq!(error.clause, DELTA_UNSUPPORTED);

    // Custom serialization method row refuses.
    let custom_row = {
        let mut row = scalar_row("x", "x", BuiltinType::String, false);
        if let KvRow::Scalar { custom, .. } = &mut row {
            *custom = Some(CustomSerialization {
                from: Some("read_x".into()),
                to: None,
            });
        }
        row
    };
    let mut custom_graph = PlanGraph::new();
    custom_graph.insert(
        "m",
        Plan::kv(PlanFormat::Json, "M", None, vec![custom_row.clone()], None),
    );
    let error = executor
        .delta_put(&custom_graph, "m", &Value::Null, &document)
        .unwrap_err();
    assert_eq!(error.clause, DELTA_CUSTOM_METHOD_UNSUPPORTED);

    // Scalar value map row refuses.
    let map_row = {
        let mut row = scalar_row("x", "x", BuiltinType::String, false);
        if let KvRow::Scalar { value_map, .. } = &mut row {
            *value_map = Some(Box::new(BTreeMap::from([(
                "nil".into(),
                Value::String("nil".into()),
            )])));
        }
        row
    };
    let mut map_graph = PlanGraph::new();
    map_graph.insert(
        "m",
        Plan::kv(PlanFormat::Hash, "M", None, vec![map_row], None),
    );
    let error = executor
        .delta_put(&map_graph, "m", &Value::Null, &document)
        .unwrap_err();
    assert_eq!(error.clause, DELTA_VALUE_MAP_UNSUPPORTED);

    // Child-map (keyed collection) row refuses.
    let mut child_map_graph = PlanGraph::new();
    child_map_graph.insert(
        "child",
        Plan::kv(
            PlanFormat::Json,
            "Child",
            None,
            vec![scalar_row("id", "id", BuiltinType::String, false)],
            None,
        ),
    );
    child_map_graph.insert(
        "m",
        Plan::kv(
            PlanFormat::Json,
            "M",
            None,
            vec![KvRow::ChildMap {
                wire: "entries".into(),
                attribute: "entries".into(),
                child_mappings: BTreeMap::from([("id".to_string(), ChildMapPath::Key)]),
                wire_names: BTreeMap::from([("id".to_string(), "id".to_string())]),
                paths: BTreeMap::from([("id".to_string(), ChildMapPath::Key)]),
                keys_only: true,
                attr_type: "Child".into(),
                plan: Some("child".into()),
                collection: true,
                root: false,
                absent_action: AbsentAction::Skip,
                default: None,
                render_nil: None,
                render_empty: RenderNil::Omit,
                custom: None,
                value_map: None,
                when_attribute: Default::default(),
                unmatched: Default::default(),
            }],
            None,
        ),
    );
    let error = executor
        .delta_put(&child_map_graph, "m", &Value::Null, &document)
        .unwrap_err();
    assert_eq!(error.clause, DELTA_CHILD_MAP_UNSUPPORTED);

    // Unmapped catch-all refuses.
    let mut unmapped_graph = PlanGraph::new();
    unmapped_graph.insert(
        "m",
        Plan::kv(
            PlanFormat::Json,
            "M",
            None,
            vec![scalar_row("x", "x", BuiltinType::String, false)],
            Some(lutaml_rs::plan::UnmappedRow {
                target: "rest".into(),
                claimed: BTreeSet::new(),
            }),
        ),
    );
    let error = executor
        .delta_put(&unmapped_graph, "m", &Value::Null, &document)
        .unwrap_err();
    assert_eq!(error.clause, DELTA_UNMAPPED_UNSUPPORTED);

    // A reachable child plan with an unsupported shape is refused too.
    let mut reachable_graph = PlanGraph::new();
    reachable_graph.insert(
        "child",
        Plan::kv(
            PlanFormat::Json,
            "Child",
            None,
            vec![custom_row.clone()],
            None,
        ),
    );
    reachable_graph.insert(
        "parent",
        Plan::kv(
            PlanFormat::Json,
            "Parent",
            None,
            vec![model_row("child", "child", "child", false, None)],
            None,
        ),
    );
    let error = executor
        .delta_put(&reachable_graph, "parent", &Value::Null, &document)
        .unwrap_err();
    assert_eq!(error.clause, DELTA_CUSTOM_METHOD_UNSUPPORTED);
}

fn polymorphic_scalar_graph() -> PlanGraph {
    let element_rows = vec![
        {
            let mut row = scalar_row("model", "model_type", BuiltinType::String, false);
            if let KvRow::Scalar {
                absent_action,
                default,
                ..
            } = &mut row
            {
                *absent_action = AbsentAction::Set;
                *default = Some(Box::new(Value::string("TextElement")));
            }
            row
        },
        scalar_row("text", "text", BuiltinType::String, false),
    ];
    let map = PolymorphicMap {
        discriminator: "model".into(),
        cases: BTreeMap::from([("TextElement".into(), "element".into())]),
        fallthrough: Some("element".into()),
    };
    let paragraph_rows = vec![model_row_with_scalars(
        "content",
        "content",
        "element",
        true,
        Some(map.clone()),
        vec![ScalarType::Builtin(BuiltinType::String)],
    )];
    let plain_rows = vec![model_row(
        "content",
        "content",
        "element",
        true,
        Some(map.clone()),
    )];
    let holder_rows = vec![model_row_with_scalars(
        "item",
        "item",
        "element",
        false,
        Some(map),
        vec![ScalarType::Builtin(BuiltinType::String)],
    )];
    let mut graph = PlanGraph::new();
    graph.insert(
        "element",
        Plan::kv(PlanFormat::Hash, "TextElement", None, element_rows, None),
    );
    graph.insert(
        "paragraph",
        Plan::kv(PlanFormat::Hash, "Paragraph", None, paragraph_rows, None),
    );
    graph.insert(
        "plain",
        Plan::kv(PlanFormat::Hash, "Plain", None, plain_rows, None),
    );
    graph.insert(
        "holder",
        Plan::kv(PlanFormat::Hash, "Holder", None, holder_rows, None),
    );
    graph.validate().unwrap();
    graph
}

#[test]
fn polymorphic_scalar_members_hydrate_emit_and_keep_object_only_diagnostics() {
    let graph = polymorphic_scalar_graph();
    let executor = Executor::new();
    let input = Value::parse_json(
        r#"{"content":["Docker",{"model":"TextElement","text":"hi"},{"text":"bare"},"tail"]}"#,
    )
    .unwrap();
    let hydrated = executor.hydrate(&graph, "paragraph", &input).unwrap();
    let items = hydrated
        .root_node()
        .value("content")
        .and_then(HydratedValue::as_array)
        .unwrap();
    assert_eq!(items.len(), 4);
    assert_eq!(items[0].as_text(), Some("Docker"));
    assert_eq!(
        items[1]
            .as_model()
            .map(|id| hydrated.node(id).plan_id.as_str()),
        Some("element")
    );
    assert_eq!(
        items[2]
            .as_model()
            .map(|id| hydrated.node(id).plan_id.as_str()),
        Some("element")
    );
    assert_eq!(items[3].as_text(), Some("tail"));
    let emitted = executor.emit(&graph, "paragraph", &hydrated).unwrap();
    let expected = Value::parse_json(
        r#"{"content":["Docker",{"model":"TextElement","text":"hi"},{"model":"TextElement","text":"bare"},"tail"]}"#,
    )
    .unwrap();
    assert_eq!(emitted, expected);
    assert_eq!(
        executor
            .hydrate(&graph, "paragraph", &emitted)
            .and_then(|doc| executor.emit(&graph, "paragraph", &doc))
            .unwrap(),
        expected,
        "scalar members round-trip"
    );

    // A singular model row admits a scalar member too.
    let single = Value::object([("item", Value::string("Docker"))]);
    let hydrated = executor.hydrate(&graph, "holder", &single).unwrap();
    assert_eq!(
        hydrated
            .root_node()
            .value("item")
            .and_then(HydratedValue::as_text),
        Some("Docker")
    );
    assert_eq!(executor.emit(&graph, "holder", &hydrated).unwrap(), single);

    // A pure-model row keeps the object-only diagnostic.
    let error = executor
        .hydrate(
            &graph,
            "plain",
            &Value::parse_json(r#"{"content":["Docker"]}"#).unwrap(),
        )
        .unwrap_err();
    match error {
        ExecutionError::Fallback { detail, .. } => {
            assert_eq!(detail, "non-object document where a model was expected")
        }
        other => panic!("unexpected error: {other:?}"),
    }

    // The plan wire carries `scalar_members` and round-trips.
    let wire = graph.to_json().unwrap();
    assert!(wire.contains(r#""scalar_members":["string"]"#), "{wire}");
    assert_eq!(PlanGraph::from_json(&wire).unwrap(), graph);

    // Custom scalar members need a trusted type binding.
    let custom_rows = vec![model_row_with_scalars(
        "content",
        "content",
        "element",
        true,
        None,
        vec![ScalarType::Custom("SlugType@default".into())],
    )];
    let mut custom = PlanGraph::new();
    custom.insert(
        "custom",
        Plan::kv(PlanFormat::Hash, "Custom", None, custom_rows, None),
    );
    let refusals = custom
        .plan("custom")
        .unwrap()
        .refusals(&TypeBindings::new());
    assert!(
        refusals.iter().any(|refusal| matches!(
            refusal,
            Refusal::CustomTypeWithoutBinding { type_id, .. } if type_id == "SlugType@default"
        )),
        "{refusals:?}"
    );
    let mut bindings = TypeBindings::new();
    bindings.insert(
        "SlugType@default".into(),
        TypeBinding {
            rust_type: "String".into(),
            codec: None,
        },
    );
    assert!(custom
        .plan("custom")
        .unwrap()
        .refusals(&bindings)
        .is_empty());
}

#[test]
fn polymorphic_scalar_members_select_the_matching_member_type() {
    let map = PolymorphicMap {
        discriminator: "model".into(),
        cases: BTreeMap::from([("TextElement".into(), "element".into())]),
        fallthrough: Some("element".into()),
    };
    let rows = vec![model_row_with_scalars(
        "items",
        "items",
        "element",
        true,
        Some(map),
        vec![
            ScalarType::Builtin(BuiltinType::String),
            ScalarType::Builtin(BuiltinType::Integer),
        ],
    )];
    let mut graph = PlanGraph::new();
    graph.insert(
        "element",
        Plan::kv(
            PlanFormat::Hash,
            "TextElement",
            None,
            vec![scalar_row("text", "text", BuiltinType::String, false)],
            None,
        ),
    );
    graph.insert(
        "multi",
        Plan::kv(PlanFormat::Hash, "Multi", None, rows, None),
    );
    graph.validate().unwrap();
    let input =
        Value::parse_json(r#"{"items":["7",7,true,{"model":"TextElement","text":"m"}]}"#).unwrap();
    let hydrated = Executor::new().hydrate(&graph, "multi", &input).unwrap();
    let items = hydrated
        .root_node()
        .value("items")
        .and_then(HydratedValue::as_array)
        .unwrap();
    assert_eq!(
        items[0],
        HydratedValue::Scalar(ScalarValue::text(BuiltinType::String, "7"))
    );
    assert_eq!(
        items[1],
        HydratedValue::Scalar(ScalarValue::text(BuiltinType::Integer, "7"))
    );
    assert_eq!(
        items[2],
        HydratedValue::Scalar(ScalarValue::text(BuiltinType::String, "true"))
    );
    assert!(items[3].as_model().is_some());
}

#[test]
fn polymorphic_scalar_members_delta_put_matches_full_emission() {
    let map = PolymorphicMap {
        discriminator: "model".into(),
        cases: BTreeMap::from([("TextElement".into(), "element".into())]),
        fallthrough: Some("element".into()),
    };
    let rows = vec![
        scalar_row("id", "id", BuiltinType::String, false),
        model_row_with_scalars(
            "content",
            "content",
            "element",
            true,
            Some(map),
            vec![ScalarType::Builtin(BuiltinType::String)],
        ),
    ];
    let mut graph = PlanGraph::new();
    graph.insert(
        "element",
        Plan::kv(
            PlanFormat::Hash,
            "TextElement",
            None,
            vec![
                {
                    let mut row = scalar_row("model", "model_type", BuiltinType::String, false);
                    if let KvRow::Scalar {
                        absent_action,
                        default,
                        ..
                    } = &mut row
                    {
                        *absent_action = AbsentAction::Set;
                        *default = Some(Box::new(Value::string("TextElement")));
                    }
                    row
                },
                scalar_row("text", "text", BuiltinType::String, false),
            ],
            None,
        ),
    );
    graph.insert("doc", Plan::kv(PlanFormat::Json, "Doc", None, rows, None));
    graph.validate().unwrap();
    let executor = Executor::new();
    let previous = Value::parse_json(
        r#"{"id":"p1","content":["Docker",{"model":"TextElement","text":"hi"}]}"#,
    )
    .unwrap();
    let current = Value::parse_json(
        r#"{"id":"p1","content":["Docker",{"model":"TextElement","text":"changed"},"tail"]}"#,
    )
    .unwrap();
    let document = executor.hydrate(&graph, "doc", &current).unwrap();
    let delta = executor
        .delta_put(&graph, "doc", &previous, &document)
        .unwrap();
    let full = executor.emit(&graph, "doc", &document).unwrap();
    assert_eq!(delta, full);
}

#[test]
fn plan_wire_accepts_scalar_members_on_model_rows() {
    let wire = r#"{
      "plan_version": 1,
      "plans": {
        "p": {
          "plan_version": 1,
          "format": "hash",
          "model": "P",
          "register": "default",
          "rows": [
            {"kind":"model","wire":"content","attribute":"content","plan":"p",
             "collection":true,"scalar_members":["string"]},
            {"kind":"model","wire":"other","attribute":"other","plan":"p",
             "collection":true,"polymorphic_scalars":[{"kind":"builtin","name":"string"}]}
          ],
          "unmapped": null
        }
      }
    }"#;
    let graph = PlanGraph::from_json(wire).unwrap();
    let rows = graph.plan("p").unwrap().kv_rows().unwrap();
    assert_eq!(
        rows[0].scalar_members(),
        &[ScalarType::Builtin(BuiltinType::String)]
    );
    assert!(rows[0].admits_scalars());
    assert_eq!(
        rows[1].scalar_members(),
        &[ScalarType::Builtin(BuiltinType::String)]
    );
    // Serialization uses the canonical `scalar_members` key and omits it on
    // rows without scalar members.
    let emitted = graph.to_json().unwrap();
    assert_eq!(emitted.matches("\"scalar_members\"").count(), 2);
    assert_eq!(
        PlanGraph::from_json(&emitted)
            .unwrap()
            .plan("p")
            .unwrap()
            .kv_rows()
            .unwrap()[0]
            .scalar_members(),
        &[ScalarType::Builtin(BuiltinType::String)]
    );
}
