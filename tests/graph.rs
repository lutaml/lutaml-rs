use lutaml_rs::contracts::BuiltinType;
use lutaml_rs::executor::ScalarValue;
use lutaml_rs::graph::*;
use lutaml_rs::value::Value;

fn schema() -> GraphSchema {
    let person = ModelSpec::new("Person@default")
        .class_name("Person")
        .namespace_uri("urn:test:person")
        .local_name("person")
        .attribute(AttributeSpec::builtin(
            "Person@default",
            "name",
            BuiltinType::String,
        ))
        .attribute(AttributeSpec::builtin(
            "Person@default",
            "age",
            BuiltinType::Integer,
        ))
        .attribute(
            AttributeSpec::builtin("Person@default", "label", BuiltinType::Token)
                .with_name(QualifiedName::qualified("urn:test:labels", "display-name")),
        )
        .attribute(AttributeSpec::model(
            "Person@default",
            "address",
            "Address@default",
        ))
        .attribute(AttributeSpec::model(
            "Person@default",
            "mentor",
            "Person@default",
        ))
        .attribute(
            AttributeSpec::builtin("Person@default", "tags", BuiltinType::String).collection(),
        )
        .attribute(
            AttributeSpec::builtin("Person@default", "scores", BuiltinType::Integer).collection(),
        )
        .attribute(AttributeSpec::model("Person@default", "friends", "Person@default").collection())
        .attribute(AttributeSpec::any("Person@default", "meta"))
        .attribute(AttributeSpec::builtin(
            "Person@default",
            "a.b",
            BuiltinType::String,
        ))
        .attribute(AttributeSpec::builtin(
            "Person@default",
            "0",
            BuiltinType::String,
        ))
        .attribute(
            AttributeSpec::builtin("Person@default", "title", BuiltinType::String).required(),
        );
    let address = ModelSpec::new("Address@default")
        .class_name("Address")
        .local_name("address")
        .attribute(AttributeSpec::builtin(
            "Address@default",
            "street",
            BuiltinType::String,
        ))
        .attribute(AttributeSpec::builtin(
            "Address@default",
            "city",
            BuiltinType::String,
        ));
    GraphSchema::new().with_model(person).with_model(address)
}

fn selector(attribute_id: &str) -> AttributeSelector {
    AttributeSelector::id(attribute_id)
}

fn text(value: &GraphValue) -> Option<&str> {
    match value {
        GraphValue::Scalar(ScalarValue::Text { value, .. }) => Some(value),
        _ => None,
    }
}

fn slot_single(slot: &Slot) -> &GraphValue {
    match &slot.value {
        SlotValue::Single { value } => value,
        other => panic!("expected single slot value, got {other:?}"),
    }
}

fn slot_items(slot: &Slot) -> &[GraphValue] {
    match &slot.value {
        SlotValue::Collection { items } => items,
        other => panic!("expected collection slot value, got {other:?}"),
    }
}

fn person_graph() -> (InstanceGraph, NodeId) {
    let mut graph = InstanceGraph::new(schema());
    let root = graph.create_node("Person@default", None, None).unwrap();
    (graph, root)
}

#[test]
fn create_update_remove_and_casting() {
    let mut graph = InstanceGraph::new(schema());
    let root = graph.create_node("Person@default", None, None).unwrap();
    assert_eq!(graph.root(), Some(root));
    let node = graph.node(root).unwrap();
    assert_eq!(node.id, root);
    assert_eq!(node.model_id, "Person@default");
    assert_eq!(
        node.name,
        QualifiedName::qualified("urn:test:person", "person")
    );

    let slot = graph
        .set_attribute(root, &selector("name"), InputValue::text("Alice"))
        .unwrap();
    assert_eq!(text(slot_single(&slot)), Some("Alice"));
    assert_eq!(slot.key, AttributeKey::new("Person@default", "name"));

    graph
        .set_attribute(root, &selector("age"), InputValue::from(42i64))
        .unwrap();
    let age = graph.get_attribute(root, &selector("age")).unwrap();
    assert_eq!(text(slot_single(&age)), Some("42"));
    graph
        .set_attribute(root, &selector("age"), InputValue::text("43"))
        .unwrap();
    let age = graph.get_attribute(root, &selector("age")).unwrap();
    assert_eq!(text(slot_single(&age)), Some("43"));

    // Keyed by (namespace URI, local name) as well as (model id, attribute id).
    let name_selector = AttributeSelector::qualified_name("urn:test:labels", "display-name");
    let labelled = graph
        .set_attribute(root, &name_selector, InputValue::text("Dr"))
        .unwrap();
    assert_eq!(labelled.key, AttributeKey::new("Person@default", "label"));
    let by_key = graph.get_attribute(root, &selector("label")).unwrap();
    assert_eq!(
        by_key.name,
        QualifiedName::qualified("urn:test:labels", "display-name")
    );
    assert_eq!(text(slot_single(&by_key)), Some("Dr"));

    // Update via setting the same slot; the slot count does not grow.
    graph
        .set_attribute(root, &selector("name"), InputValue::text("Bob"))
        .unwrap();
    assert_eq!(
        graph.node(root).unwrap().slots.len(),
        3,
        "update replaces the slot in place"
    );

    // Remove an attribute; reading it yields the synthesized absent slot.
    let removed = graph.remove_attribute(root, &selector("name")).unwrap();
    assert!(removed.is_some());
    let missing = graph.get_attribute(root, &selector("name")).unwrap();
    assert!(missing.value.is_absent());

    // Remove the node itself.
    graph.remove_node(root).unwrap();
    assert_eq!(graph.root(), None);
    assert!(graph.node(root).is_none());
    assert_eq!(
        graph
            .get_attribute(root, &selector("name"))
            .unwrap_err()
            .code,
        ErrorCode::UnknownNode
    );

    // Atomic failure: a failed operation does not bump revision or node count.
    let mut graph = InstanceGraph::new(schema());
    let root = graph.create_node("Person@default", None, None).unwrap();
    let revision = graph.revision();
    let count = graph.node_count();
    let error = graph
        .set_attribute(root, &selector("age"), InputValue::text("not-an-integer"))
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::CastFailed);
    assert_eq!(graph.revision(), revision);
    assert_eq!(graph.node_count(), count);
}

#[test]
fn validation_and_casting_errors_are_deterministic() {
    let mut graph = InstanceGraph::new(schema());
    let root = graph.create_node("Person@default", None, None).unwrap();
    let address = graph.create_node("Address@default", None, None).unwrap();

    let error = graph
        .create_node("Unknown@default", None, None)
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::UnknownModel);

    let error = graph
        .set_attribute(root, &selector("missing"), InputValue::text("x"))
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::UnknownAttribute);

    let error = graph
        .set_attribute(root, &selector("age"), InputValue::text("nope"))
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::CastFailed);

    let error = graph
        .set_attribute(root, &selector("age"), InputValue::node(address))
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::TypeMismatch);

    let error = graph
        .set_attribute(root, &selector("address"), InputValue::node(root))
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::TypeMismatch);

    let error = graph
        .set_attribute(root, &selector("address"), InputValue::text("x"))
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::TypeMismatch);

    let error = graph
        .set_attribute(
            root,
            &selector("tags"),
            InputValue::collection(vec![InputValue::text("a")]),
        )
        .unwrap();
    assert!(matches!(error.value, SlotValue::Collection { .. }));
    let error = graph
        .set_attribute(root, &selector("tags"), InputValue::text("a"))
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::CollectionRequired);

    let error = graph
        .set_attribute(
            root,
            &AttributeSelector::name("name"),
            InputValue::collection(vec![InputValue::text("a")]),
        )
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::TypeMismatch);

    // Required attributes refuse removal and clearing.
    graph
        .set_attribute(root, &selector("title"), InputValue::text("Ms"))
        .unwrap();
    let error = graph
        .remove_attribute(root, &selector("title"))
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::RequiredAttribute);
    let error = graph.clear_attribute(root, &selector("title")).unwrap_err();
    assert_eq!(error.code, ErrorCode::RequiredAttribute);

    // Any-typed attributes keep raw neutral values verbatim.
    let raw = Value::object([("k", Value::string("v"))]);
    graph
        .set_attribute(root, &selector("meta"), InputValue::json(raw.clone()))
        .unwrap();
    let slot = graph.get_attribute(root, &selector("meta")).unwrap();
    assert_eq!(slot_single(&slot), &GraphValue::Raw(raw));
}

#[test]
fn collection_operations_and_move_ordering() {
    let (mut graph, root) = person_graph();

    graph
        .set_attribute(
            root,
            &selector("tags"),
            InputValue::collection(vec![InputValue::text("a"), InputValue::text("b")]),
        )
        .unwrap();
    assert_eq!(
        slot_items(&graph.get_attribute(root, &selector("tags")).unwrap())
            .iter()
            .filter_map(text)
            .collect::<Vec<_>>(),
        vec!["a", "b"]
    );

    let inserted = graph
        .insert_collection(root, &selector("tags"), Some(1), InputValue::text("x"))
        .unwrap();
    assert_eq!(inserted, 1);
    let slot = graph.get_attribute(root, &selector("tags")).unwrap();
    assert_eq!(
        slot_items(&slot)
            .iter()
            .filter_map(text)
            .collect::<Vec<_>>(),
        vec!["a", "x", "b"]
    );

    // Append when index is absent.
    graph
        .insert_collection(root, &selector("tags"), None, InputValue::text("c"))
        .unwrap();
    assert_eq!(
        slot_items(&graph.get_attribute(root, &selector("tags")).unwrap())
            .iter()
            .filter_map(text)
            .collect::<Vec<_>>(),
        vec!["a", "x", "b", "c"]
    );

    graph
        .set_entry(root, &selector("tags"), 0, InputValue::text("A"))
        .unwrap();
    let removed = graph.remove_entry(root, &selector("tags"), 2).unwrap();
    assert_eq!(text(&removed), Some("b"));
    assert_eq!(
        slot_items(&graph.get_attribute(root, &selector("tags")).unwrap())
            .iter()
            .filter_map(text)
            .collect::<Vec<_>>(),
        vec!["A", "x", "c"]
    );

    // Move to the final index.
    graph
        .move_collection(root, &selector("tags"), 0, 2)
        .unwrap();
    assert_eq!(
        slot_items(&graph.get_attribute(root, &selector("tags")).unwrap())
            .iter()
            .filter_map(text)
            .collect::<Vec<_>>(),
        vec!["x", "c", "A"]
    );
    assert_eq!(
        text(&graph.get_entry(root, &selector("tags"), 2).unwrap()),
        Some("A")
    );

    // Bounds and shape errors.
    let error = graph
        .insert_collection(root, &selector("tags"), Some(9), InputValue::text("z"))
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::IndexOutOfBounds);
    let error = graph
        .set_entry(root, &selector("tags"), 9, InputValue::text("z"))
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::IndexOutOfBounds);
    let error = graph.remove_entry(root, &selector("tags"), 9).unwrap_err();
    assert_eq!(error.code, ErrorCode::IndexOutOfBounds);
    let error = graph
        .move_collection(root, &selector("tags"), 0, 9)
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::IndexOutOfBounds);
    let error = graph
        .insert_collection(root, &selector("name"), Some(0), InputValue::text("z"))
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::NotACollection);

    // Collection element casting fails atomically.
    graph
        .set_attribute(
            root,
            &selector("scores"),
            InputValue::collection(vec![InputValue::from(1i64)]),
        )
        .unwrap();
    let before = graph.get_attribute(root, &selector("scores")).unwrap();
    let error = graph
        .insert_collection(root, &selector("scores"), None, InputValue::text("x"))
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::CastFailed);
    assert_eq!(
        graph.get_attribute(root, &selector("scores")).unwrap(),
        before
    );

    // Clear keeps a collection-shaped empty slot; remove drops the slot.
    graph.clear_attribute(root, &selector("tags")).unwrap();
    let cleared = graph.get_attribute(root, &selector("tags")).unwrap();
    assert!(slot_items(&cleared).is_empty());
    graph.remove_attribute(root, &selector("tags")).unwrap();
    assert!(graph
        .get_attribute(root, &selector("tags"))
        .unwrap()
        .value
        .is_absent());
}

#[test]
fn ordered_children_insert_move_remove_and_clear() {
    let (mut graph, root) = person_graph();
    let a = graph.create_node("Person@default", None, None).unwrap();
    let b = graph.create_node("Person@default", None, None).unwrap();
    let c = graph.create_node("Person@default", None, None).unwrap();

    assert_eq!(graph.attach_child(root, a, None).unwrap(), 0);
    assert_eq!(graph.attach_child(root, b, None).unwrap(), 1);
    assert_eq!(graph.attach_child(root, c, Some(1)).unwrap(), 1);
    assert_eq!(graph.children_of(root).unwrap(), &[a, c, b]);

    assert_eq!(graph.move_child(root, 0, 2).unwrap(), 2);
    assert_eq!(graph.children_of(root).unwrap(), &[c, b, a]);
    assert_eq!(graph.move_child(root, 2, 0).unwrap(), 0);
    assert_eq!(graph.children_of(root).unwrap(), &[a, c, b]);

    assert_eq!(graph.remove_child(root, 1).unwrap(), c);
    assert_eq!(graph.children_of(root).unwrap(), &[a, b]);
    let error = graph.remove_child(root, 4).unwrap_err();
    assert_eq!(error.code, ErrorCode::IndexOutOfBounds);
    let error = graph.attach_child(root, a, Some(9)).unwrap_err();
    assert_eq!(error.code, ErrorCode::IndexOutOfBounds);

    graph.clear_children(root).unwrap();
    assert!(graph.children_of(root).unwrap().is_empty());
}

#[test]
fn links_unlink_cycles_and_attach_cycles() {
    let (mut graph, root) = person_graph();
    let b = graph.create_node("Person@default", None, None).unwrap();
    let c = graph.create_node("Person@default", None, None).unwrap();

    graph.link(root, b, None).unwrap();
    graph.link(root, b, None).unwrap(); // idempotent duplicate
    assert_eq!(
        graph.links_of(root).unwrap(),
        vec![Link::new(root, b, None)]
    );

    let error = graph.link(b, root, None).unwrap_err();
    assert_eq!(error.code, ErrorCode::CyclicReference);
    let error = graph.link(root, root, None).unwrap_err();
    assert_eq!(error.code, ErrorCode::CyclicReference);

    let label = QualifiedName::unqualified("friend");
    graph.link(root, c, Some(label.clone())).unwrap();
    graph.unlink(root, b, None).unwrap();
    assert_eq!(
        graph.links_of(root).unwrap(),
        vec![Link::new(root, c, Some(label.clone()))]
    );
    let error = graph.unlink(root, b, None).unwrap_err();
    assert_eq!(error.code, ErrorCode::LinkNotFound);
    let error = graph
        .unlink(root, c, Some(QualifiedName::unqualified("other")))
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::LinkNotFound);
    graph.unlink(root, c, None).unwrap();
    assert!(graph.links().is_empty());

    // Containment attach cycles.
    graph.attach_child(root, b, None).unwrap();
    let error = graph.attach_child(b, root, None).unwrap_err();
    assert_eq!(error.code, ErrorCode::CyclicReference);
    // Combined containment+link cycle: root contains b, so b -> root is a cycle.
    let error = graph.link(b, root, None).unwrap_err();
    assert_eq!(error.code, ErrorCode::CyclicReference);
    graph.clear_children(root).unwrap();
    graph.link(b, root, None).unwrap();
    graph.unlink(b, root, None).unwrap();

    // Node-valued attribute cycles.
    graph
        .set_attribute(root, &selector("mentor"), InputValue::node(b))
        .unwrap();
    let error = graph
        .set_attribute(b, &selector("mentor"), InputValue::node(root))
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::CyclicReference);
    graph.remove_attribute(root, &selector("mentor")).unwrap();

    // Self reference through a node-valued attribute.
    graph
        .set_attribute(root, &selector("address"), InputValue::node(root))
        .unwrap_err();
}

#[test]
fn path_addressed_operations_and_escaped_segments() {
    let mut graph = InstanceGraph::new(schema());
    let root = graph.create_node("Person@default", None, None).unwrap();
    let address = graph.create_node("Address@default", None, None).unwrap();
    graph
        .set_attribute(root, &selector("address"), InputValue::node(address))
        .unwrap();
    graph
        .set_attribute(root, &selector("name"), InputValue::text("Alice"))
        .unwrap();

    // Empty path compiles to the root node.
    let root_lens = graph.compile_path(&GraphPath::parse("").unwrap()).unwrap();
    assert_eq!(root_lens.kind, LensKind::Node(root));

    let lens = graph
        .compile_path(&GraphPath::parse("address.city").unwrap())
        .unwrap();
    match &lens.kind {
        LensKind::Attribute { node, key, name } => {
            assert_eq!(*node, address);
            assert_eq!(key, &AttributeKey::new("Address@default", "city"));
            assert_eq!(name, &QualifiedName::unqualified("city"));
        }
        other => panic!("expected attribute lens, got {other:?}"),
    }

    graph
        .apply(Operation::Set {
            address: Address::path("address.city"),
            value: InputValue::text("Paris"),
        })
        .unwrap();
    let got = graph
        .apply(Operation::Get {
            address: Address::path("address.city"),
        })
        .unwrap();
    match got {
        OpResult::Got {
            result: GetResult::Slot { slot },
        } => assert_eq!(text(slot_single(&slot)), Some("Paris")),
        other => panic!("unexpected get result: {other:?}"),
    }

    // Collection paths: bracket and dotted index forms are equivalent.
    graph
        .set_attribute(
            root,
            &selector("tags"),
            InputValue::collection(vec![
                InputValue::text("a"),
                InputValue::text("b"),
                InputValue::text("c"),
            ]),
        )
        .unwrap();
    let bracket = graph
        .compile_path(&GraphPath::parse("tags[1]").unwrap())
        .unwrap();
    let dotted = graph
        .compile_path(&GraphPath::parse("tags.1").unwrap())
        .unwrap();
    assert_eq!(
        bracket.kind,
        LensKind::Entry {
            node: root,
            key: AttributeKey::new("Person@default", "tags"),
            name: QualifiedName::unqualified("tags"),
            index: 1,
        }
    );
    assert_eq!(dotted.kind, bracket.kind);

    graph
        .apply(Operation::Set {
            address: Address::path("tags[1]"),
            value: InputValue::text("B"),
        })
        .unwrap();
    let value = graph
        .apply(Operation::Get {
            address: Address::path("tags.1"),
        })
        .unwrap();
    match value {
        OpResult::Got {
            result: GetResult::Value { value },
        } => assert_eq!(text(&value), Some("B")),
        other => panic!("unexpected get result: {other:?}"),
    }
    graph
        .apply(Operation::Insert {
            address: Address::path("tags"),
            index: Some(0),
            value: InputValue::text("z"),
        })
        .unwrap();
    graph
        .apply(Operation::Move {
            address: Address::path("tags"),
            from: 0,
            to: 2,
        })
        .unwrap();
    let slot = graph.get_attribute(root, &selector("tags")).unwrap();
    assert_eq!(
        slot_items(&slot)
            .iter()
            .filter_map(text)
            .collect::<Vec<_>>(),
        vec!["a", "B", "z", "c"]
    );
    graph
        .apply(Operation::Remove {
            address: Address::path("tags[1]"),
        })
        .unwrap();
    let slot = graph.get_attribute(root, &selector("tags")).unwrap();
    assert_eq!(
        slot_items(&slot)
            .iter()
            .filter_map(text)
            .collect::<Vec<_>>(),
        vec!["a", "z", "c"]
    );

    // Escaped segments: literal dot, literal numeric segment, literal brackets.
    graph
        .set_attribute(root, &selector("a.b"), InputValue::text("dotted"))
        .unwrap();
    let dotted_attr = graph
        .compile_path(&GraphPath::parse("a\\.b").unwrap())
        .unwrap();
    assert!(matches!(
        dotted_attr.kind,
        LensKind::Attribute { key, .. }
            if key.attribute_id == "a.b"
    ));
    let got = graph
        .apply(Operation::Get {
            address: Address::path("a\\.b"),
        })
        .unwrap();
    match got {
        OpResult::Got {
            result: GetResult::Slot { slot },
        } => assert_eq!(text(slot_single(&slot)), Some("dotted")),
        other => panic!("unexpected get result: {other:?}"),
    }
    graph
        .set_attribute(root, &selector("0"), InputValue::text("numeric"))
        .unwrap();
    let numeric_attr = graph
        .compile_path(&GraphPath::parse("\\0").unwrap())
        .unwrap();
    assert!(matches!(
        numeric_attr.kind,
        LensKind::Attribute { key, .. } if key.attribute_id == "0"
    ));
    assert_eq!(
        GraphPath::parse("items\\[0\\].name").unwrap().steps(),
        &[
            PathStep::Attribute("items[0]".into()),
            PathStep::Attribute("name".into()),
        ]
    );

    // Path errors.
    for bad in ["tags..name", ".tags", "tags.", "tags[", "tags[x]", "tags[]"] {
        let error = GraphPath::parse(bad).unwrap_err();
        assert_eq!(error.code, ErrorCode::InvalidPath, "path {bad:?}");
    }
    let error = graph
        .compile_path(&GraphPath::parse("tags[9]").unwrap())
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::IndexOutOfBounds);
    let error = graph
        .compile_path(&GraphPath::parse("age.name").unwrap())
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::InvalidPath);
    let error = graph
        .compile_path(&GraphPath::parse("missing.name").unwrap())
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::UnknownAttribute);
    let error = graph
        .compile_path(&GraphPath::parse("[0]").unwrap())
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::InvalidPath);
}

#[test]
fn dirty_sets_and_mutation_order() {
    let mut graph = InstanceGraph::new(schema());
    graph.clear_dirty();
    let root = graph.create_node("Person@default", None, None).unwrap();
    assert!(graph.dirty_nodes().contains(&root));
    assert!(graph.dirty().has_aspect(root, DirtyAspect::Created));

    graph.clear_dirty();
    assert!(graph.dirty_nodes().is_empty());
    assert!(graph.dirty_attributes(root).is_none());

    graph
        .set_attribute(root, &selector("name"), InputValue::text("A"))
        .unwrap();
    let key = AttributeKey::new("Person@default", "name");
    assert!(graph.dirty_nodes().contains(&root));
    assert!(graph.dirty_attributes(root).unwrap().contains(&key));
    assert!(graph.dirty().is_attribute_dirty(root, &key));
    assert_eq!(graph.dirty_nodes().len(), 1);

    let child = graph.create_node("Person@default", None, None).unwrap();
    graph.clear_dirty();
    graph.attach_child(root, child, None).unwrap();
    assert!(graph.dirty().has_aspect(root, DirtyAspect::Children));
    assert!(!graph.dirty().has_aspect(child, DirtyAspect::Children));

    graph.clear_dirty();
    graph.link(root, child, None).unwrap();
    assert!(graph.dirty().has_aspect(root, DirtyAspect::Links));

    graph.clear_dirty();
    let token = ResidueToken::new("comment", Value::string("hello"));
    graph.add_residue(root, token).unwrap();
    assert!(graph.dirty().has_aspect(root, DirtyAspect::Residue));
    assert_eq!(graph.residue_of(root).unwrap().len(), 1);
    // Edits preserve the attached residue.
    graph
        .set_attribute(root, &selector("name"), InputValue::text("B"))
        .unwrap();
    assert_eq!(graph.residue_of(root).unwrap()[0].kind, "comment");

    let log = graph.mutation_log();
    assert!(!log.is_empty());
    for pair in log.windows(2) {
        assert!(pair[0].seq < pair[1].seq);
    }
    assert_eq!(log.last().unwrap().seq, graph.revision());
    assert_eq!(log.last().unwrap().op, "set");

    // Removing a node marks it removed and marks every node whose references
    // were stripped.
    graph.remove_node(child).unwrap();
    assert!(graph.dirty().has_aspect(child, DirtyAspect::Removed));
    assert!(graph.dirty().has_aspect(root, DirtyAspect::Links));
}

#[test]
fn snapshot_and_wire_round_trip_preserves_state() {
    let (mut graph, root) = person_graph();
    let address = graph.create_node("Address@default", None, None).unwrap();
    let friend = graph.create_node("Person@default", None, None).unwrap();
    graph
        .set_attribute(root, &selector("name"), InputValue::text("Alice"))
        .unwrap();
    graph
        .set_attribute(root, &selector("address"), InputValue::node(address))
        .unwrap();
    graph
        .set_attribute(address, &selector("city"), InputValue::text("Paris"))
        .unwrap();
    graph
        .set_attribute(
            root,
            &selector("friends"),
            InputValue::collection(vec![InputValue::node(friend)]),
        )
        .unwrap();
    graph.attach_child(root, address, None).unwrap();
    graph
        .link(root, friend, Some(QualifiedName::unqualified("knows")))
        .unwrap();
    graph
        .add_residue(
            root,
            ResidueToken::new("pi", Value::string("target=\"x\""))
                .with_name(QualifiedName::unqualified("target")),
        )
        .unwrap();

    let snapshot = graph.snapshot();
    let json = snapshot.to_json().unwrap();
    let parsed = GraphSnapshot::from_json(&json).unwrap();
    assert_eq!(parsed, snapshot);
    let restored = InstanceGraph::from_snapshot(parsed).unwrap();
    assert_eq!(restored, graph);
    let mut mutable = graph.clone();
    mutable
        .set_attribute(root, &selector("name"), InputValue::text("Changed"))
        .unwrap();
    mutable.restore(snapshot.clone()).unwrap();
    assert_eq!(mutable, graph);
    assert_eq!(
        restored.get_attribute(address, &selector("city")).unwrap(),
        graph.get_attribute(address, &selector("city")).unwrap()
    );
    assert_eq!(restored.residue_of(root).unwrap().len(), 1);
    assert_eq!(restored.revision(), graph.revision());
    assert_eq!(restored.dirty(), graph.dirty());

    let graph_json = graph.to_json().unwrap();
    let from_json = InstanceGraph::from_json(&graph_json).unwrap();
    assert_eq!(from_json, graph);

    // Corrupt snapshots are refused with deterministic codes.
    let mut bad = serde_json::to_value(graph.snapshot()).unwrap();
    bad["graph_version"] = serde_json::json!(99);
    let error = GraphSnapshot::from_json(&bad.to_string()).unwrap_err();
    assert_eq!(error.code, ErrorCode::UnsupportedVersion);
    let error = InstanceGraph::from_json("{not json").unwrap_err();
    assert_eq!(error.code, ErrorCode::InvalidWire);
    let mut missing = serde_json::to_value(graph.snapshot()).unwrap();
    missing["root"] = serde_json::json!(999);
    let error = InstanceGraph::from_snapshot(serde_json::from_value(missing).unwrap()).unwrap_err();
    assert_eq!(error.code, ErrorCode::InvalidWire);
}

#[test]
fn operation_protocol_json_request_response() {
    let mut graph = InstanceGraph::new(schema());
    let root = graph.create_node("Person@default", None, None).unwrap();

    let request = GraphRequest::new(Operation::Set {
        address: Address::attribute(root, AttributeSelector::id("name")),
        value: InputValue::text("Alice"),
    })
    .with_id("req-1");
    let encoded = serde_json::to_string(&request).unwrap();
    let decoded = GraphRequest::from_json(&encoded).unwrap();
    assert_eq!(decoded, request);
    let response = graph.execute(&decoded);
    assert!(response.ok);
    assert_eq!(response.request_id.as_deref(), Some("req-1"));
    assert_eq!(response.revision, graph.revision());
    assert_eq!(response.result, Some(OpResult::Ok));
    let response_json = response.to_json().unwrap();
    let response_round: GraphResponse = serde_json::from_str(&response_json).unwrap();
    assert_eq!(response_round, response);

    let get_json = graph.execute_json(
        r#"{
          "request_id": "req-2",
          "operation": {
            "op": "get",
            "address": {
              "kind": "attribute",
              "node": 1,
              "selector": {"by": "id", "attribute_id": "name"}
            }
          }
        }"#,
    );
    let get_response: GraphResponse = serde_json::from_str(&get_json).unwrap();
    assert!(get_response.ok);
    assert_eq!(get_response.request_id.as_deref(), Some("req-2"));
    match get_response.result.unwrap() {
        OpResult::Got {
            result: GetResult::Slot { slot },
        } => assert_eq!(text(slot_single(&slot)), Some("Alice")),
        other => panic!("unexpected result: {other:?}"),
    }

    // Path-addressed JSON request.
    let path_response =
        graph.execute_json(r#"{"operation":{"op":"get","address":{"kind":"path","path":"name"}}}"#);
    let path_response: GraphResponse = serde_json::from_str(&path_response).unwrap();
    assert!(path_response.ok);

    // Invalid wire and failing operation both produce `ok: false` responses.
    let bad = graph.execute_json("{ ");
    let bad: GraphResponse = serde_json::from_str(&bad).unwrap();
    assert!(!bad.ok);
    assert_eq!(bad.error.unwrap().code, ErrorCode::InvalidWire);

    let revision = graph.revision();
    let error_response = graph.execute(&GraphRequest::new(Operation::Create {
        model_id: "Missing@default".into(),
        name: None,
        namespace_prefix: None,
        parent: None,
        attribute: None,
        index: None,
    }));
    assert!(!error_response.ok);
    assert_eq!(error_response.error.unwrap().code, ErrorCode::UnknownModel);
    assert_eq!(graph.revision(), revision);
}

#[test]
fn shared_node_views_and_reference_stripping() {
    let (mut graph, root) = person_graph();
    let other = graph.create_node("Person@default", None, None).unwrap();
    let shared = graph.create_node("Person@default", None, None).unwrap();
    let address = graph.create_node("Address@default", None, None).unwrap();

    // Share one node through two parents' collections and a node attribute.
    graph
        .insert_collection(root, &selector("friends"), None, InputValue::node(shared))
        .unwrap();
    graph
        .insert_collection(other, &selector("friends"), None, InputValue::node(shared))
        .unwrap();
    graph
        .set_attribute(root, &selector("address"), InputValue::node(address))
        .unwrap();
    graph
        .set_attribute(other, &selector("address"), InputValue::node(address))
        .unwrap();

    // Mutating the shared child through one path is visible through the other.
    graph
        .apply(Operation::Set {
            address: Address::path("friends[0].name"),
            value: InputValue::text("Shared"),
        })
        .unwrap();
    let shared_via_other = graph.get_entry(other, &selector("friends"), 0).unwrap();
    assert_eq!(shared_via_other, GraphValue::Node(shared));
    assert_eq!(
        text(slot_single(
            &graph.get_attribute(shared, &selector("name")).unwrap()
        )),
        Some("Shared")
    );
    graph
        .apply(Operation::Set {
            address: Address::path("address.city"),
            value: InputValue::text("Rome"),
        })
        .unwrap();
    assert_eq!(
        text(slot_single(
            &graph.get_attribute(address, &selector("city")).unwrap()
        )),
        Some("Rome")
    );

    // Host views over the same handle are the same shared node.
    let view = graph.view(root).unwrap();
    let shared_view = NodeView::new(shared);
    assert_eq!(view.handle(), root);
    assert!(HostView::shares_node(&shared_view, &NodeView::new(shared)));
    assert_eq!(shared_view.node_id(), shared);
    assert_eq!(
        shared_view.compile_path_str(&graph, "name").unwrap().kind,
        LensKind::Attribute {
            node: shared,
            key: AttributeKey::new("Person@default", "name"),
            name: QualifiedName::unqualified("name"),
        }
    );

    // Removing one reference leaves the node and the other reference intact.
    graph.remove_entry(root, &selector("friends"), 0).unwrap();
    assert!(graph.node(shared).is_some());
    assert_eq!(
        graph.get_entry(other, &selector("friends"), 0).unwrap(),
        GraphValue::Node(shared)
    );
    graph.remove_attribute(root, &selector("address")).unwrap();
    assert!(graph.node(address).is_some());

    // Explicit node removal strips every remaining reference.
    graph.remove_node(shared).unwrap();
    assert!(graph.node(shared).is_none());
    let other_friends = graph.get_attribute(other, &selector("friends")).unwrap();
    assert!(slot_items(&other_friends).is_empty());

    let other_address = graph.get_attribute(other, &selector("address")).unwrap();
    assert_eq!(slot_single(&other_address), &GraphValue::Node(address));
    graph.remove_node(address).unwrap();
    let other_address = graph.get_attribute(other, &selector("address")).unwrap();
    assert_eq!(slot_single(&other_address), &GraphValue::Null);
}

#[test]
fn residue_and_schema_survive_edits_and_round_trip() {
    let (mut graph, root) = person_graph();
    let token = ResidueToken::new(
        "unknown_element",
        Value::object([("text", Value::string("<x/>"))]),
    )
    .with_name(QualifiedName::qualified("urn:other", "x"))
    .with_position(2);
    let index = graph.add_residue(root, token.clone()).unwrap();
    assert_eq!(index, 0);
    graph
        .set_attribute(root, &selector("name"), InputValue::text("Alice"))
        .unwrap();
    graph
        .insert_collection(root, &selector("tags"), None, InputValue::text("t"))
        .unwrap();
    assert_eq!(graph.residue_of(root).unwrap(), &[token]);

    let restored = InstanceGraph::from_json(&graph.to_json().unwrap()).unwrap();
    assert_eq!(
        restored.residue_of(root).unwrap(),
        graph.residue_of(root).unwrap()
    );
    assert_eq!(restored, graph);

    assert_eq!(graph.clear_residue(root).unwrap(), 1);
    assert!(graph.residue_of(root).unwrap().is_empty());

    // Schema metadata round-trips with the graph state.
    let schema = restored.schema();
    let model = schema.model("Person@default").unwrap();
    assert_eq!(model.class_name.as_deref(), Some("Person"));
    assert!(model
        .attribute_by_name(&QualifiedName::qualified("urn:test:labels", "display-name"))
        .is_some());
}

#[test]
fn structural_path_lenses_address_children_links_and_residue() {
    use lutaml_rs::edit::RESIDUE_MOVE_UNSUPPORTED;
    use lutaml_rs::value::Value as Neutral;

    let (mut graph, root) = person_graph();
    let a = graph.create_node("Person@default", None, None).unwrap();
    let b = graph.create_node("Person@default", None, None).unwrap();
    let link_a = graph.create_node("Person@default", None, None).unwrap();
    let link_b = graph.create_node("Person@default", None, None).unwrap();

    // Parse shapes for structural selectors; escaped selectors stay literal
    // attributes.
    assert_eq!(
        GraphPath::parse("@children").unwrap().steps(),
        &[PathStep::Children]
    );
    assert_eq!(
        GraphPath::parse("@children[0]").unwrap().steps(),
        &[PathStep::Children, PathStep::Index(0)]
    );
    assert_eq!(
        GraphPath::parse("@children.1").unwrap().steps(),
        &[PathStep::Children, PathStep::Index(1)]
    );
    assert_eq!(
        GraphPath::parse("@links[0].name").unwrap().steps(),
        &[
            PathStep::Links,
            PathStep::Index(0),
            PathStep::Attribute("name".into()),
        ]
    );
    assert_eq!(
        GraphPath::parse("@residue").unwrap().steps(),
        &[PathStep::Residue]
    );
    assert_eq!(
        GraphPath::parse("\\@children").unwrap().steps(),
        &[PathStep::Attribute("@children".into())]
    );
    for bad in ["@unknown", "@", "@children[0]x", "@residue[0]"] {
        let error = GraphPath::parse(bad);
        if bad == "@residue[0]" {
            // Parsed structurally, rejected at compile time below.
            assert!(error.is_ok(), "parse {bad:?}");
        } else {
            assert_eq!(
                error.unwrap_err().code,
                ErrorCode::InvalidPath,
                "parse {bad:?}"
            );
        }
    }

    graph.attach_child(root, a, None).unwrap();
    graph.attach_child(root, b, None).unwrap();

    // Compile structural lenses.
    let children_lens = graph
        .compile_path(&GraphPath::parse("@children").unwrap())
        .unwrap();
    assert_eq!(children_lens.kind, LensKind::Children { node: root });
    assert_eq!(children_lens.kind_name(), "children");
    assert_eq!(
        children_lens
            .to_neutral()
            .get("kind")
            .and_then(Neutral::as_str),
        Some("children")
    );
    assert_eq!(
        children_lens
            .to_neutral()
            .get("node")
            .and_then(Neutral::as_number),
        Some(root.raw().to_string().as_str())
    );
    let child_lens = graph
        .compile_path(&GraphPath::parse("@children[1]").unwrap())
        .unwrap();
    assert_eq!(
        child_lens.kind,
        LensKind::Child {
            node: root,
            index: 1
        }
    );
    assert_eq!(child_lens.index(), Some(1));
    assert_eq!(child_lens.kind_name(), "child");
    assert_eq!(
        child_lens
            .to_neutral()
            .get("kind")
            .and_then(Neutral::as_str),
        Some("child")
    );
    assert_eq!(
        child_lens
            .to_neutral()
            .get("index")
            .and_then(Neutral::as_number),
        Some("1")
    );
    let links_lens = graph
        .compile_path(&GraphPath::parse("@links").unwrap())
        .unwrap();
    assert_eq!(links_lens.kind, LensKind::Links { node: root });
    assert_eq!(links_lens.kind_name(), "links");
    let residue_lens = graph
        .compile_path(&GraphPath::parse("@residue").unwrap())
        .unwrap();
    assert_eq!(residue_lens.kind, LensKind::Residue { node: root });
    assert_eq!(residue_lens.kind_name(), "residue");
    assert_eq!(
        residue_lens
            .to_neutral()
            .get("kind")
            .and_then(Neutral::as_str),
        Some("residue")
    );
    for (path, code) in [
        ("@children.name", ErrorCode::InvalidPath),
        ("@children[9]", ErrorCode::IndexOutOfBounds),
        ("@links[9]", ErrorCode::IndexOutOfBounds),
        ("@residue[0]", ErrorCode::InvalidPath),
        ("@residue.name", ErrorCode::InvalidPath),
    ] {
        let error = graph
            .compile_path(&GraphPath::parse(path).unwrap())
            .unwrap_err();
        assert_eq!(error.code, code, "compile {path:?}");
    }

    // Children operations through path addresses.
    assert_eq!(
        graph
            .apply(Operation::Get {
                address: Address::path("@children"),
            })
            .unwrap(),
        OpResult::Got {
            result: GetResult::NodeIds { nodes: vec![a, b] },
        }
    );
    let got_child = graph
        .apply(Operation::Get {
            address: Address::path("@children[1]"),
        })
        .unwrap();
    assert!(matches!(
        got_child,
        OpResult::Got {
            result: GetResult::Node { .. }
        }
    ));
    graph
        .apply(Operation::Set {
            address: Address::path("@children"),
            value: InputValue::collection(vec![InputValue::node(b), InputValue::node(a)]),
        })
        .unwrap();
    assert_eq!(graph.children_of(root).unwrap(), &[b, a]);
    assert!(graph.dirty().has_aspect(root, DirtyAspect::Children));
    graph
        .apply(Operation::Set {
            address: Address::path("@children[0]"),
            value: InputValue::node(link_a),
        })
        .unwrap();
    assert_eq!(graph.children_of(root).unwrap(), &[link_a, a]);
    graph
        .apply(Operation::Set {
            address: Address::path("@children[0].name"),
            value: InputValue::text("Renamed"),
        })
        .unwrap();
    assert_eq!(
        text(slot_single(
            &graph.get_attribute(link_a, &selector("name")).unwrap()
        )),
        Some("Renamed")
    );
    graph
        .apply(Operation::Insert {
            address: Address::path("@children"),
            index: Some(0),
            value: InputValue::node(b),
        })
        .unwrap();
    assert_eq!(graph.children_of(root).unwrap(), &[b, link_a, a]);
    graph
        .apply(Operation::Move {
            address: Address::path("@children"),
            from: 0,
            to: 2,
        })
        .unwrap();
    assert_eq!(graph.children_of(root).unwrap(), &[link_a, a, b]);
    graph
        .apply(Operation::Remove {
            address: Address::path("@children[1]"),
        })
        .unwrap();
    assert_eq!(graph.children_of(root).unwrap(), &[link_a, b]);
    graph
        .apply(Operation::Clear {
            address: Address::path("@children"),
        })
        .unwrap();
    assert!(graph.children_of(root).unwrap().is_empty());
    graph.attach_child(root, a, None).unwrap();
    assert_eq!(
        graph
            .apply(Operation::Insert {
                address: Address::path("@children[0]"),
                index: None,
                value: InputValue::node(b),
            })
            .unwrap_err()
            .code,
        ErrorCode::InvalidOperation
    );
    graph.remove_child(root, 0).unwrap();
    assert_eq!(
        graph
            .apply(Operation::Set {
                address: Address::path("@children"),
                value: InputValue::text("not a node"),
            })
            .unwrap_err()
            .code,
        ErrorCode::TypeMismatch
    );

    // Links operations: positional edges, labels, descriptor objects.
    graph
        .apply(Operation::Set {
            address: Address::path("@links"),
            value: InputValue::collection(vec![
                InputValue::node(link_a),
                InputValue::Value(Neutral::object([
                    ("to", Neutral::number(link_b.raw().to_string())),
                    ("label", Neutral::string("knows")),
                ])),
            ]),
        })
        .unwrap();
    let edges = graph.links_of(root).unwrap();
    assert_eq!(edges.len(), 2);
    assert_eq!(edges[0].to, link_a);
    assert_eq!(edges[1].to, link_b);
    assert_eq!(edges[1].label, Some(QualifiedName::unqualified("knows")));
    let link_lens = graph
        .compile_path(&GraphPath::parse("@links[1]").unwrap())
        .unwrap();
    assert_eq!(
        link_lens.kind,
        LensKind::Link {
            node: root,
            index: 1
        }
    );
    assert_eq!(link_lens.index(), Some(1));
    assert_eq!(link_lens.kind_name(), "link");
    assert_eq!(
        link_lens.to_neutral().get("kind").and_then(Neutral::as_str),
        Some("link")
    );
    match graph
        .apply(Operation::Get {
            address: Address::path("@links"),
        })
        .unwrap()
    {
        OpResult::Got {
            result: GetResult::Links { links },
        } => assert_eq!(links.len(), 2),
        other => panic!("unexpected links get: {other:?}"),
    }
    match graph
        .apply(Operation::Get {
            address: Address::path("@links[1]"),
        })
        .unwrap()
    {
        OpResult::Got {
            result: GetResult::Links { links },
        } => {
            assert_eq!(links.len(), 1);
            assert_eq!(links[0].to, link_b);
        }
        other => panic!("unexpected link get: {other:?}"),
    }
    graph
        .apply(Operation::Set {
            address: Address::path("@links[1].name"),
            value: InputValue::text("Linked"),
        })
        .unwrap();
    assert_eq!(
        text(slot_single(
            &graph.get_attribute(link_b, &selector("name")).unwrap()
        )),
        Some("Linked")
    );
    graph
        .apply(Operation::Set {
            address: Address::path("@links[0]"),
            value: InputValue::Value(Neutral::object([
                ("to", Neutral::number(link_a.raw().to_string())),
                ("label", Neutral::string("other")),
            ])),
        })
        .unwrap();
    assert_eq!(
        graph.links_of(root).unwrap()[0].label,
        Some(QualifiedName::unqualified("other"))
    );
    graph
        .apply(Operation::Insert {
            address: Address::path("@links"),
            index: Some(0),
            value: InputValue::Value(Neutral::object([
                ("to", Neutral::number(link_b.raw().to_string())),
                ("label", Neutral::string("inserted")),
            ])),
        })
        .unwrap();
    assert_eq!(graph.links_of(root).unwrap().len(), 3);
    graph
        .apply(Operation::Move {
            address: Address::path("@links"),
            from: 0,
            to: 2,
        })
        .unwrap();
    assert_eq!(
        graph.links_of(root).unwrap()[2].label,
        Some(QualifiedName::unqualified("inserted"))
    );
    graph
        .apply(Operation::Remove {
            address: Address::path("@links[1]"),
        })
        .unwrap();
    assert_eq!(graph.links_of(root).unwrap().len(), 2);
    graph
        .apply(Operation::Remove {
            address: Address::path("@links"),
        })
        .unwrap();
    assert!(graph.links_of(root).unwrap().is_empty());
    // Combined containment/link cycles stay refused through path set.
    graph
        .apply(Operation::Insert {
            address: Address::path("@children"),
            index: None,
            value: InputValue::node(a),
        })
        .unwrap();
    let mut cyclic = graph.clone();
    cyclic.set_root(a).unwrap();
    assert_eq!(
        cyclic
            .apply(Operation::Insert {
                address: Address::path("@links"),
                index: None,
                value: InputValue::node(root),
            })
            .unwrap_err()
            .code,
        ErrorCode::CyclicReference
    );

    // Residue paths: set/get/insert/remove/clear and named move refusal.
    graph
        .apply(Operation::Set {
            address: Address::path("@residue"),
            value: InputValue::collection(vec![
                InputValue::Value(Neutral::object([
                    ("kind", Neutral::string("comment")),
                    ("payload", Neutral::string("hello")),
                    ("position", Neutral::number("0")),
                ])),
                InputValue::Value(Neutral::object([
                    ("kind", Neutral::string("unknown_element")),
                    ("payload", Neutral::string("<x/>")),
                    (
                        "name",
                        Neutral::object([
                            ("local_name", Neutral::string("x")),
                            ("namespace_uri", Neutral::string("urn:other")),
                        ]),
                    ),
                ])),
            ]),
        })
        .unwrap();
    let residue = graph.residue_of(root).unwrap();
    assert_eq!(residue.len(), 2);
    assert_eq!(residue[0].kind, "comment");
    assert_eq!(residue[0].position, Some(0));
    assert_eq!(
        residue[1].name,
        Some(QualifiedName::qualified("urn:other", "x"))
    );
    match graph
        .apply(Operation::Get {
            address: Address::path("@residue"),
        })
        .unwrap()
    {
        OpResult::Got {
            result: GetResult::Residue { tokens },
        } => assert_eq!(tokens.len(), 2),
        other => panic!("unexpected residue get: {other:?}"),
    }
    graph
        .apply(Operation::Insert {
            address: Address::path("@residue"),
            index: Some(0),
            value: InputValue::Value(Neutral::object([
                ("kind", Neutral::string("pi")),
                ("payload", Neutral::string("target=\"x\"")),
            ])),
        })
        .unwrap();
    assert_eq!(graph.residue_of(root).unwrap()[0].kind, "pi");
    let error = graph
        .apply(Operation::Move {
            address: Address::path("@residue"),
            from: 0,
            to: 1,
        })
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::InvalidOperation);
    assert!(error.message.contains(RESIDUE_MOVE_UNSUPPORTED));
    graph
        .apply(Operation::Remove {
            address: Address::path("@residue"),
        })
        .unwrap();
    assert!(graph.residue_of(root).unwrap().is_empty());
    graph
        .apply(Operation::Insert {
            address: Address::path("@residue"),
            index: None,
            value: InputValue::Value(Neutral::object([
                ("kind", Neutral::string("comment")),
                ("payload", Neutral::string("bye")),
            ])),
        })
        .unwrap();
    graph
        .apply(Operation::Clear {
            address: Address::path("@residue"),
        })
        .unwrap();
    assert!(graph.residue_of(root).unwrap().is_empty());
}

#[test]
fn structural_paths_work_through_protocol_json_requests() {
    let (mut graph, root) = person_graph();
    let a = graph.create_node("Person@default", None, None).unwrap();
    let b = graph.create_node("Person@default", None, None).unwrap();
    let schema = graph.schema_json().unwrap();
    let mut protocol = InstanceGraph::from_schema_json(&schema).unwrap();
    let root_p = protocol.create_node("Person@default", None, None).unwrap();
    let a_p = protocol.create_node("Person@default", None, None).unwrap();
    let b_p = protocol.create_node("Person@default", None, None).unwrap();
    assert_eq!(root_p, root);
    assert_eq!(a_p, a);
    assert_eq!(b_p, b);

    let set_children = serde_json::json!({
        "request_id": "children-set",
        "operation": {
            "op": "set",
            "address": {"kind": "path", "path": "@children"},
            "value": {"kind": "collection", "items": [
                {"kind": "node", "node": a_p.raw()},
                {"kind": "node", "node": b_p.raw()}
            ]}
        }
    });
    let response = protocol.execute_json(&set_children.to_string());
    let response: GraphResponse = serde_json::from_str(&response).unwrap();
    assert!(response.ok, "{response:?}");
    assert_eq!(protocol.children_of(root_p).unwrap(), &[a_p, b_p]);

    let get_children = serde_json::json!({
        "operation": {"op": "get", "address": {"kind": "path", "path": "@children[1]"}}
    });
    let response: GraphResponse =
        serde_json::from_str(&protocol.execute_json(&get_children.to_string())).unwrap();
    assert!(response.ok, "{response:?}");
    match response.result.unwrap() {
        OpResult::Got {
            result: GetResult::Node { node },
        } => assert_eq!(node.id, b_p),
        other => panic!("unexpected get result: {other:?}"),
    }

    let link = serde_json::json!({
        "operation": {
            "op": "link", "from": root_p.raw(), "to": a_p.raw(),
            "label": {"local_name": "knows"}
        }
    });
    let response: GraphResponse =
        serde_json::from_str(&protocol.execute_json(&link.to_string())).unwrap();
    assert!(response.ok, "{response:?}");
    let get_links = serde_json::json!({
        "operation": {"op": "get", "address": {"kind": "path", "path": "@links[0]"}}
    });
    let response: GraphResponse =
        serde_json::from_str(&protocol.execute_json(&get_links.to_string())).unwrap();
    assert!(response.ok, "{response:?}");
    match response.result.unwrap() {
        OpResult::Got {
            result: GetResult::Links { links },
        } => {
            assert_eq!(links.len(), 1);
            assert_eq!(links[0].to, a_p);
        }
        other => panic!("unexpected links result: {other:?}"),
    }

    let add_residue = serde_json::json!({
        "operation": {
            "op": "add_residue",
            "node": root_p.raw(),
            "token": {"kind": "comment", "payload": "protect"}
        }
    });
    let response: GraphResponse =
        serde_json::from_str(&protocol.execute_json(&add_residue.to_string())).unwrap();
    assert!(response.ok, "{response:?}");
    let get_residue = serde_json::json!({
        "operation": {"op": "get", "address": {"kind": "path", "path": "@residue"}}
    });
    let response: GraphResponse =
        serde_json::from_str(&protocol.execute_json(&get_residue.to_string())).unwrap();
    assert!(response.ok, "{response:?}");
    match response.result.unwrap() {
        OpResult::Got {
            result: GetResult::Residue { tokens },
        } => assert_eq!(tokens.len(), 1),
        other => panic!("unexpected residue result: {other:?}"),
    }
    let invalid = serde_json::json!({
        "operation": {"op": "get", "address": {"kind": "path", "path": "@bogus"}}
    });
    let response: GraphResponse =
        serde_json::from_str(&protocol.execute_json(&invalid.to_string())).unwrap();
    assert!(!response.ok);
    assert_eq!(response.error.unwrap().code, ErrorCode::InvalidPath);
}

#[test]
fn complement_residue_survives_operations_and_snapshot_protocol_round_trip() {
    use lutaml_rs::value::Value as Neutral;

    let (mut graph, root) = person_graph();
    let child = graph.create_node("Person@default", None, None).unwrap();
    let other = graph.create_node("Person@default", None, None).unwrap();
    let root_token = ResidueToken::new("comment", Neutral::string("root residue")).with_position(1);
    let child_token = ResidueToken::new("unknown_element", Neutral::string("<x/>"))
        .with_name(QualifiedName::qualified("urn:other", "x"))
        .with_position(0);
    graph.add_residue(root, root_token.clone()).unwrap();
    graph.add_residue(child, child_token.clone()).unwrap();

    // Every class of graph mutation leaves attached residue in place.
    graph
        .set_attribute(root, &selector("name"), InputValue::text("Alice"))
        .unwrap();
    graph
        .insert_collection(root, &selector("tags"), None, InputValue::text("a"))
        .unwrap();
    graph
        .set_attribute(root, &selector("tags"), InputValue::collection(vec![]))
        .unwrap();
    graph
        .insert_collection(root, &selector("tags"), None, InputValue::text("b"))
        .unwrap();
    graph
        .move_collection(root, &selector("tags"), 0, 0)
        .unwrap();
    graph.remove_entry(root, &selector("tags"), 0).unwrap();
    graph.attach_child(root, child, None).unwrap();
    graph.attach_child(root, other, Some(0)).unwrap();
    graph.move_child(root, 0, 1).unwrap();
    graph.remove_child(root, 1).unwrap();
    graph
        .set_attribute(root, &selector("mentor"), InputValue::node(other))
        .unwrap();
    graph.link(root, other, None).unwrap();
    graph.set_link(root, 0, LinkEdge::new(child, None)).unwrap();
    graph.move_link(root, 0, 0).unwrap();
    graph
        .insert_link(root, Some(0), LinkEdge::new(other, None))
        .unwrap();
    graph.remove_link(root, 0).unwrap();
    graph.remove_link(root, 0).unwrap();
    graph.set_children(root, vec![child]).unwrap();
    assert_eq!(
        graph.residue_of(root).unwrap(),
        std::slice::from_ref(&root_token)
    );
    assert_eq!(
        graph.residue_of(child).unwrap(),
        std::slice::from_ref(&child_token)
    );
    for op in graph.mutation_log().iter().rev().take(15) {
        assert_ne!(op.op, "clear_residue");
    }

    // Snapshot JSON round-trip preserves residue tokens in attachment order.
    let snapshot_json = graph.to_json().unwrap();
    let restored = InstanceGraph::from_json(&snapshot_json).unwrap();
    assert_eq!(
        restored.residue_of(root).unwrap(),
        std::slice::from_ref(&root_token)
    );
    assert_eq!(
        restored.residue_of(child).unwrap(),
        std::slice::from_ref(&child_token)
    );

    // Protocol round trip: snapshot -> protocol get -> add -> get -> clear.
    let mut protocol = InstanceGraph::from_json(&snapshot_json).unwrap();
    let get = serde_json::json!({
        "operation": {"op": "get", "address": {"kind": "residue", "node": root.raw()}}
    });
    let response: GraphResponse =
        serde_json::from_str(&protocol.execute_json(&get.to_string())).unwrap();
    assert!(response.ok, "{response:?}");
    match response.result.unwrap() {
        OpResult::Got {
            result: GetResult::Residue { tokens },
        } => assert_eq!(tokens, vec![root_token.clone()]),
        other => panic!("unexpected residue get: {other:?}"),
    }
    graph
        .add_residue(root, ResidueToken::new("pi", Neutral::string("x")))
        .unwrap();
    protocol = InstanceGraph::from_json(&graph.to_json().unwrap()).unwrap();
    assert_eq!(protocol.residue_of(root).unwrap().len(), 2);
    let clear = serde_json::json!({
        "operation": {"op": "clear", "address": {"kind": "path", "path": "@residue"}}
    });
    let response: GraphResponse =
        serde_json::from_str(&protocol.execute_json(&clear.to_string())).unwrap();
    assert!(response.ok, "{response:?}");
    assert!(protocol.residue_of(root).unwrap().is_empty());
    // Residue attached to the other node is untouched.
    assert_eq!(protocol.residue_of(child).unwrap(), &[child_token]);
}

#[test]
fn graph_delta_put_matches_full_snapshot_and_refuses_unsupported_changes() {
    use lutaml_rs::edit::{DELTA_SCHEMA_CHANGED, DELTA_UNSUPPORTED};

    let (mut graph, root) = person_graph();
    let address = graph.create_node("Address@default", None, None).unwrap();
    graph
        .set_attribute(root, &selector("address"), InputValue::node(address))
        .unwrap();
    graph
        .set_attribute(address, &selector("city"), InputValue::text("Paris"))
        .unwrap();
    let mut previous = graph.snapshot();
    graph.clear_dirty();

    type GraphEdit = Box<dyn Fn(&mut InstanceGraph)>;
    let edits: Vec<GraphEdit> = vec![
        Box::new(move |graph| {
            graph
                .set_attribute(root, &selector("name"), InputValue::text("Alice"))
                .unwrap();
        }),
        Box::new(move |graph| {
            graph
                .insert_collection(root, &selector("tags"), None, InputValue::text("one"))
                .unwrap();
        }),
        Box::new(move |graph| {
            graph
                .set_attribute(address, &selector("city"), InputValue::text("Lyon"))
                .unwrap();
        }),
        Box::new(move |graph| {
            graph.attach_child(address, root, Some(0)).ok();
        }),
        Box::new(move |graph| {
            graph
                .link(root, address, Some(QualifiedName::unqualified("knows")))
                .unwrap();
        }),
        Box::new(move |graph| {
            graph
                .add_residue(root, ResidueToken::new("comment", Value::string("keep")))
                .unwrap();
        }),
        Box::new(move |graph| {
            graph.remove_entry(root, &selector("tags"), 0).unwrap();
        }),
    ];
    for (index, edit) in edits.iter().enumerate() {
        edit(&mut graph);
        let delta = graph.delta_put(&previous).unwrap();
        let full = graph.snapshot();
        assert_eq!(delta, full, "delta snapshot edit {index}");
        assert_eq!(
            delta.to_json().unwrap(),
            graph.to_json().unwrap(),
            "delta snapshot bytes edit {index}"
        );
        let previous_json = previous.to_json().unwrap();
        assert_eq!(
            graph.delta_put_json(&previous_json).unwrap(),
            graph.to_json().unwrap(),
            "delta snapshot json edit {index}"
        );
        assert_eq!(
            serde_json::to_value(&delta).unwrap(),
            serde_json::to_value(&full).unwrap(),
            "delta serde value edit {index}"
        );
        previous = delta;
        graph.clear_dirty();
    }

    // A source-span refresh without a dirty marker still matches full state.
    let span = SourceSpan::new(0, 5, 1, 1, 1, 6);
    graph.set_source_span(root, Some(span)).unwrap();
    let delta = graph.delta_put(&previous).unwrap();
    assert_eq!(delta, graph.snapshot());
    assert_eq!(delta.to_json().unwrap(), graph.to_json().unwrap());

    // Schema change refuses with a named clause.
    let empty = InstanceGraph::new(GraphSchema::new());
    let error = empty.delta_put(&previous).unwrap_err();
    assert_eq!(error.clause, DELTA_SCHEMA_CHANGED);
    // Unsupported previous wire version refuses with the base clause.
    let mut bad_version = previous.clone();
    bad_version.graph_version = 99;
    let error = graph.delta_put(&bad_version).unwrap_err();
    assert_eq!(error.clause, DELTA_UNSUPPORTED);
    let error = graph.delta_put_json("{ not json").unwrap_err();
    assert_eq!(error.clause, DELTA_UNSUPPORTED);
}

#[test]
fn editing_followup_surfaces_are_named_refusals() {
    use lutaml_rs::edit::{
        unsupported_clause, HOST_DELTA_PUT_UNSUPPORTED, PATH_FILTER_UNSUPPORTED,
        PATH_PATCH_WIRE_UNSUPPORTED,
    };
    assert_eq!(
        unsupported_clause("path_filter"),
        Some(PATH_FILTER_UNSUPPORTED)
    );
    assert_eq!(
        unsupported_clause("path_patch_wire"),
        Some(PATH_PATCH_WIRE_UNSUPPORTED)
    );
    assert_eq!(
        unsupported_clause("host_delta_put"),
        Some(HOST_DELTA_PUT_UNSUPPORTED)
    );
    assert_eq!(PATH_FILTER_UNSUPPORTED, "edit.path_filter_unsupported");
    assert_eq!(
        PATH_PATCH_WIRE_UNSUPPORTED,
        "edit.path_patch_wire_unsupported"
    );
    assert_eq!(
        HOST_DELTA_PUT_UNSUPPORTED,
        "edit.host_delta_put_unsupported"
    );
    assert_eq!(unsupported_clause("unknown"), None);
}
