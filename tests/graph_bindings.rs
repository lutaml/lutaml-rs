use lutaml_rs::graph::*;
use lutaml_rs::value::Value;
use serde_json::Value as Json;

fn fixture() -> Json {
    serde_json::from_str(include_str!("fixtures/graph/binding_sequence.json")).unwrap()
}

fn schema_json(fixture: &Json) -> String {
    fixture["schema"].to_string()
}

fn expected_strings(fixture: &Json, key: &str) -> Vec<String> {
    fixture[key]
        .as_array()
        .expect("fixture string array")
        .iter()
        .map(|value| value.as_str().expect("fixture string").to_owned())
        .collect()
}

fn run_protocol_sequence() -> (Vec<String>, String) {
    let fixture = fixture();
    let mut graph = InstanceGraph::from_schema_json(&schema_json(&fixture)).unwrap();
    let mut responses = Vec::new();
    for request in fixture["requests"].as_array().unwrap() {
        let response = graph.execute_json(&request.to_string());
        responses.push(response);
    }
    (responses, graph.to_json().unwrap())
}

#[test]
fn protocol_sequence_matches_fixture_outputs_and_snapshot() {
    let fixture = fixture();
    let (responses, snapshot) = run_protocol_sequence();
    let expected_responses = expected_strings(&fixture, "responses");
    assert_eq!(
        responses.len(),
        expected_responses.len(),
        "fixture responses length"
    );
    for (index, (actual, expected)) in responses.iter().zip(&expected_responses).enumerate() {
        assert_eq!(actual, expected, "response {index} differs");
    }
    assert_eq!(
        snapshot,
        fixture["snapshot"].as_str().expect("fixture snapshot"),
        "final snapshot differs"
    );
    assert_eq!(
        snapshot,
        fixture["direct_snapshot"]
            .as_str()
            .expect("fixture direct snapshot"),
        "protocol and direct snapshots must agree"
    );

    // The same request envelope through the typed request path yields the
    // same response strings.
    let mut typed = InstanceGraph::from_schema_json(&schema_json(&fixture)).unwrap();
    for (index, request) in fixture["requests"].as_array().unwrap().iter().enumerate() {
        let parsed = GraphRequest::from_json(&request.to_string()).unwrap();
        let response = typed.execute(&parsed).to_json().unwrap();
        assert_eq!(
            response, expected_responses[index],
            "typed response {index}"
        );
    }
    assert_eq!(typed.to_json().unwrap(), snapshot);

    // Error responses carry deterministic codes and leave the graph unchanged.
    let mut graph = InstanceGraph::from_schema_json(&schema_json(&fixture)).unwrap();
    let error_cases = [
        (3, ErrorCode::CastFailed),
        (4, ErrorCode::UnknownAttribute),
        (10, ErrorCode::IndexOutOfBounds),
        (19, ErrorCode::CyclicReference),
        (20, ErrorCode::LinkNotFound),
        (27, ErrorCode::IndexOutOfBounds),
        (34, ErrorCode::RequiredAttribute),
        (35, ErrorCode::RequiredAttribute),
        (36, ErrorCode::InvalidPath),
    ];
    for (index, request) in fixture["requests"].as_array().unwrap().iter().enumerate() {
        let response_json = graph.execute_json(&request.to_string());
        let response: GraphResponse = serde_json::from_str(&response_json).unwrap();
        if let Some((_, code)) = error_cases.iter().find(|(case, _)| *case == index) {
            assert!(!response.ok, "request {index} must fail");
            assert_eq!(response.error.unwrap().code, *code, "request {index} code");
        } else {
            assert!(response.ok, "request {index} must succeed: {response_json}");
        }
    }
}

#[test]
fn direct_kernel_sequence_matches_fixture_snapshot() {
    let fixture = fixture();
    let mut graph = InstanceGraph::from_schema_json(&schema_json(&fixture)).unwrap();

    let created = graph
        .apply(Operation::Create {
            model_id: "Person@default".into(),
            name: None,
            namespace_prefix: None,
            parent: None,
            attribute: None,
            index: None,
        })
        .unwrap();
    let root = match created {
        OpResult::Created { node } => node,
        other => panic!("unexpected create result: {other:?}"),
    };
    let name = AttributeSelector::id("name");
    let age = AttributeSelector::id("age");
    graph
        .apply(Operation::Set {
            address: Address::attribute(root, name.clone()),
            value: InputValue::text("Alice"),
        })
        .unwrap();
    graph
        .apply(Operation::Set {
            address: Address::attribute(root, age.clone()),
            value: InputValue::from(30i64),
        })
        .unwrap();
    assert_eq!(
        graph
            .apply(Operation::Set {
                address: Address::attribute(root, age.clone()),
                value: InputValue::text("not-an-int"),
            })
            .unwrap_err()
            .code,
        ErrorCode::CastFailed
    );
    assert_eq!(
        graph
            .apply(Operation::Set {
                address: Address::attribute(root, AttributeSelector::id("missing")),
                value: InputValue::text("x"),
            })
            .unwrap_err()
            .code,
        ErrorCode::UnknownAttribute
    );
    let address = match graph
        .apply(Operation::Create {
            model_id: "Address@default".into(),
            name: None,
            namespace_prefix: None,
            parent: None,
            attribute: None,
            index: None,
        })
        .unwrap()
    {
        OpResult::Created { node } => node,
        other => panic!("unexpected create result: {other:?}"),
    };
    graph
        .apply(Operation::Set {
            address: Address::attribute(root, AttributeSelector::id("address")),
            value: InputValue::node(address),
        })
        .unwrap();
    graph
        .apply(Operation::Set {
            address: Address::path("address.city"),
            value: InputValue::text("Paris"),
        })
        .unwrap();
    let friend = match graph
        .apply(Operation::Create {
            model_id: "Person@default".into(),
            name: None,
            namespace_prefix: None,
            parent: Some(root),
            attribute: Some(AttributeSelector::id("friends")),
            index: None,
        })
        .unwrap()
    {
        OpResult::Created { node } => node,
        other => panic!("unexpected create result: {other:?}"),
    };
    graph
        .apply(Operation::Set {
            address: Address::path("friends[0].name"),
            value: InputValue::text("Bob"),
        })
        .unwrap();
    assert_eq!(
        graph
            .apply(Operation::Set {
                address: Address::path("tags[9]"),
                value: InputValue::text("A"),
            })
            .unwrap_err()
            .code,
        ErrorCode::IndexOutOfBounds
    );
    graph
        .apply(Operation::Set {
            address: Address::attribute(root, AttributeSelector::id("tags")),
            value: InputValue::collection(vec![InputValue::text("a"), InputValue::text("b")]),
        })
        .unwrap();
    graph
        .apply(Operation::Insert {
            address: Address::attribute(root, AttributeSelector::id("tags")),
            index: Some(1),
            value: InputValue::text("x"),
        })
        .unwrap();
    graph
        .apply(Operation::Move {
            address: Address::path("tags"),
            from: 0,
            to: 2,
        })
        .unwrap();
    graph
        .apply(Operation::Remove {
            address: Address::path("tags[1]"),
        })
        .unwrap();
    graph
        .apply(Operation::Set {
            address: Address::path("tags[0]"),
            value: InputValue::text("A"),
        })
        .unwrap();
    let other = match graph
        .apply(Operation::Create {
            model_id: "Person@default".into(),
            name: None,
            namespace_prefix: None,
            parent: None,
            attribute: None,
            index: None,
        })
        .unwrap()
    {
        OpResult::Created { node } => node,
        other => panic!("unexpected create result: {other:?}"),
    };
    let label = Some(QualifiedName::unqualified("knows"));
    graph
        .apply(Operation::Link {
            from: root,
            to: other,
            label: label.clone(),
        })
        .unwrap();
    graph
        .apply(Operation::Link {
            from: root,
            to: other,
            label: label.clone(),
        })
        .unwrap();
    assert_eq!(
        graph
            .apply(Operation::Link {
                from: other,
                to: root,
                label: None,
            })
            .unwrap_err()
            .code,
        ErrorCode::CyclicReference
    );
    assert_eq!(
        graph
            .apply(Operation::Unlink {
                from: root,
                to: other,
                label: Some(QualifiedName::unqualified("other")),
            })
            .unwrap_err()
            .code,
        ErrorCode::LinkNotFound
    );
    match graph
        .apply(Operation::Get {
            address: Address::path("tags[0]"),
        })
        .unwrap()
    {
        OpResult::Got {
            result: GetResult::Value { value },
        } => assert_eq!(
            value.as_scalar().and_then(|scalar| scalar.as_text()),
            Some("A")
        ),
        other => panic!("unexpected get result: {other:?}"),
    }
    let child = match graph
        .apply(Operation::Create {
            model_id: "Person@default".into(),
            name: None,
            namespace_prefix: None,
            parent: Some(root),
            attribute: None,
            index: None,
        })
        .unwrap()
    {
        OpResult::Created { node } => node,
        other => panic!("unexpected create result: {other:?}"),
    };
    let extra = match graph
        .apply(Operation::Create {
            model_id: "Person@default".into(),
            name: None,
            namespace_prefix: None,
            parent: None,
            attribute: None,
            index: None,
        })
        .unwrap()
    {
        OpResult::Created { node } => node,
        other => panic!("unexpected create result: {other:?}"),
    };
    graph
        .apply(Operation::Insert {
            address: Address::Children { node: root },
            index: None,
            value: InputValue::node(extra),
        })
        .unwrap();
    graph
        .apply(Operation::Move {
            address: Address::Children { node: root },
            from: 0,
            to: 1,
        })
        .unwrap();
    graph
        .apply(Operation::Remove {
            address: Address::Child {
                node: root,
                index: 1,
            },
        })
        .unwrap();
    assert_eq!(
        graph
            .apply(Operation::Move {
                address: Address::path("tags"),
                from: 0,
                to: 99,
            })
            .unwrap_err()
            .code,
        ErrorCode::IndexOutOfBounds
    );
    graph
        .apply(Operation::AddResidue {
            node: root,
            token: ResidueToken::new("comment", Value::string("hello")).with_position(0),
        })
        .unwrap();
    graph
        .apply(Operation::Set {
            address: Address::attribute(root, AttributeSelector::id("meta")),
            value: InputValue::json(Value::object([
                ("k", Value::string("v")),
                ("n", Value::number("2")),
            ])),
        })
        .unwrap();
    graph
        .apply(Operation::Set {
            address: Address::attribute(
                root,
                AttributeSelector::qualified_name("urn:test:labels", "display-name"),
            ),
            value: InputValue::text("Dr"),
        })
        .unwrap();
    graph
        .apply(Operation::Clear {
            address: Address::path("meta"),
        })
        .unwrap();
    graph
        .apply(Operation::Remove {
            address: Address::path("address.city"),
        })
        .unwrap();
    graph
        .apply(Operation::Set {
            address: Address::attribute(root, AttributeSelector::id("title")),
            value: InputValue::text("Ms"),
        })
        .unwrap();
    assert_eq!(
        graph
            .apply(Operation::Remove {
                address: Address::attribute(root, AttributeSelector::id("title")),
            })
            .unwrap_err()
            .code,
        ErrorCode::RequiredAttribute
    );
    assert_eq!(
        graph
            .apply(Operation::Remove {
                address: Address::path("title"),
            })
            .unwrap_err()
            .code,
        ErrorCode::RequiredAttribute
    );
    assert_eq!(
        graph
            .apply(Operation::Get {
                address: Address::path("tags..name"),
            })
            .unwrap_err()
            .code,
        ErrorCode::InvalidPath
    );
    let mentor = match graph
        .apply(Operation::Create {
            model_id: "Person@default".into(),
            name: None,
            namespace_prefix: None,
            parent: Some(root),
            attribute: Some(AttributeSelector::id("mentor")),
            index: None,
        })
        .unwrap()
    {
        OpResult::Created { node } => node,
        other => panic!("unexpected create result: {other:?}"),
    };
    assert_eq!(
        graph
            .get_attribute(root, &AttributeSelector::id("mentor"))
            .unwrap()
            .value
            .single(),
        Some(&GraphValue::Node(mentor))
    );
    match graph
        .apply(Operation::Get {
            address: Address::path("address.city"),
        })
        .unwrap()
    {
        OpResult::Got {
            result: GetResult::Slot { slot },
        } => assert!(slot.value.is_absent()),
        other => panic!("unexpected get result: {other:?}"),
    }
    graph
        .apply(Operation::Remove {
            address: Address::path("tags"),
        })
        .unwrap();
    let slot = graph
        .get_attribute(root, &AttributeSelector::id("name"))
        .unwrap();
    assert_eq!(
        slot.value.single().and_then(|value| match value {
            GraphValue::Scalar(scalar) => scalar.as_text(),
            _ => None,
        }),
        Some("Alice")
    );
    let removable = match graph
        .apply(Operation::Create {
            model_id: "Person@default".into(),
            name: None,
            namespace_prefix: None,
            parent: None,
            attribute: None,
            index: None,
        })
        .unwrap()
    {
        OpResult::Created { node } => node,
        other => panic!("unexpected create result: {other:?}"),
    };
    graph
        .apply(Operation::Remove {
            address: Address::Node { node: removable },
        })
        .unwrap();
    graph
        .apply(Operation::Set {
            address: Address::attribute(root, name),
            value: InputValue::text("Alicia"),
        })
        .unwrap();
    // Variables retained to mirror the fixture's node allocation order.
    assert_eq!(friend.raw(), 3);
    assert_eq!(child.raw(), 5);
    assert_eq!(extra.raw(), 6);

    assert_eq!(
        graph.to_json().unwrap(),
        fixture["direct_snapshot"]
            .as_str()
            .expect("fixture direct snapshot"),
        "direct kernel snapshot differs"
    );
}

#[test]
fn lens_and_dirty_helpers_materialize_neutral_maps() {
    let fixture = fixture();
    let mut graph = InstanceGraph::from_schema_json(&schema_json(&fixture)).unwrap();
    assert_eq!(
        graph.schema_json().unwrap(),
        GraphSchema::from_json(&schema_json(&fixture))
            .unwrap()
            .to_json()
            .unwrap()
    );
    graph.clear_dirty();
    let root = graph.create_node("Person@default", None, None).unwrap();
    graph
        .set_attribute(
            root,
            &AttributeSelector::id("name"),
            InputValue::text("Alice"),
        )
        .unwrap();
    let address = graph.create_node("Address@default", None, None).unwrap();
    graph
        .set_attribute(
            root,
            &AttributeSelector::id("address"),
            InputValue::node(address),
        )
        .unwrap();
    graph
        .set_attribute(
            address,
            &AttributeSelector::id("city"),
            InputValue::text("Paris"),
        )
        .unwrap();

    let lens = graph
        .compile_path(&GraphPath::parse("address.city").unwrap())
        .unwrap();
    assert_eq!(lens.kind_name(), "attribute");
    assert_eq!(lens.index(), None);
    assert_eq!(
        lens.to_neutral().get("kind").and_then(Value::as_str),
        Some("attribute")
    );
    assert_eq!(
        lens.to_neutral()
            .get("name")
            .and_then(|name| name.get("local_name"))
            .and_then(Value::as_str),
        Some("city")
    );
    graph
        .set_attribute(
            root,
            &AttributeSelector::id("tags"),
            InputValue::collection(vec![InputValue::text("a")]),
        )
        .unwrap();
    let entry = graph
        .compile_path(&GraphPath::parse("tags[0]").unwrap())
        .unwrap();
    assert_eq!(entry.kind_name(), "entry");
    assert_eq!(entry.index(), Some(0));
    assert_eq!(
        entry.to_neutral().get("index").and_then(Value::as_number),
        Some("0")
    );

    let dirty = graph.dirty_value().unwrap();
    let nodes = dirty.get("nodes").and_then(Value::as_array).unwrap();
    assert!(nodes.iter().any(|node| node.as_number() == Some("1")));
    assert!(nodes.iter().any(|node| node.as_number() == Some("2")));
    let attributes = dirty.get("attributes").and_then(Value::as_array).unwrap();
    assert!(attributes.iter().any(|entry| entry
        .get("attributes")
        .and_then(Value::as_array)
        .is_some_and(|keys| keys
            .iter()
            .any(|key| key.get("attribute_id").and_then(Value::as_str) == Some("name")))));
    let log = graph.mutation_log_value().unwrap();
    assert_eq!(log.as_array().unwrap().len(), graph.mutation_log().len());
    graph.clear_dirty();
    assert!(graph
        .dirty_value()
        .unwrap()
        .get("nodes")
        .and_then(Value::as_array)
        .unwrap()
        .is_empty());

    // Builtin cast sanity: the exposed cast contract stays kernel-owned.
    let slot = graph
        .get_attribute(root, &AttributeSelector::id("name"))
        .unwrap();
    assert!(matches!(
        slot.value.single(),
        Some(GraphValue::Scalar(
            lutaml_rs::executor::ScalarValue::Text { .. }
        ))
    ));
}

#[test]
fn structural_path_lenses_extend_compiled_lens_neutral_maps() {
    let fixture = fixture();
    let mut graph = InstanceGraph::from_schema_json(&schema_json(&fixture)).unwrap();
    let root = graph.create_node("Person@default", None, None).unwrap();
    let child = graph.create_node("Person@default", None, None).unwrap();
    let target = graph.create_node("Person@default", None, None).unwrap();
    graph.attach_child(root, child, None).unwrap();
    graph
        .link(root, target, Some(QualifiedName::unqualified("knows")))
        .unwrap();
    graph
        .add_residue(root, ResidueToken::new("comment", Value::string("hello")))
        .unwrap();

    let view = graph.view(root).unwrap();
    assert_eq!(view.children(&graph).unwrap(), &[child]);
    assert_eq!(view.links(&graph).unwrap().len(), 1);
    assert_eq!(view.residue(&graph).unwrap().len(), 1);

    let children = view.compile_path_str(&graph, "@children").unwrap();
    assert_eq!(children.kind_name(), "children");
    assert_eq!(children.node_id(), Some(root));
    assert_eq!(
        children.to_neutral().get("kind").and_then(Value::as_str),
        Some("children")
    );
    assert_eq!(
        children.to_neutral().get("node").and_then(Value::as_number),
        Some("1")
    );
    let child_lens = view.compile_path_str(&graph, "@children[0]").unwrap();
    assert_eq!(child_lens.kind_name(), "child");
    assert_eq!(child_lens.index(), Some(0));
    assert_eq!(child_lens.node_id(), Some(root));
    assert_eq!(
        child_lens.to_neutral().get("kind").and_then(Value::as_str),
        Some("child")
    );
    assert_eq!(
        child_lens
            .to_neutral()
            .get("index")
            .and_then(Value::as_number),
        Some("0")
    );
    let links = view.compile_path_str(&graph, "@links").unwrap();
    assert_eq!(links.kind_name(), "links");
    assert_eq!(
        links.to_neutral().get("kind").and_then(Value::as_str),
        Some("links")
    );
    let link = view.compile_path_str(&graph, "@links[0]").unwrap();
    assert_eq!(link.kind_name(), "link");
    assert_eq!(link.index(), Some(0));
    assert_eq!(
        link.to_neutral().get("kind").and_then(Value::as_str),
        Some("link")
    );
    let residue = view.compile_path_str(&graph, "@residue").unwrap();
    assert_eq!(residue.kind_name(), "residue");
    assert_eq!(residue.node_id(), Some(root));
    assert_eq!(
        residue.to_neutral().get("kind").and_then(Value::as_str),
        Some("residue")
    );

    // Escaped structural names stay literal attribute paths.
    let literal = GraphPath::parse("\\@children").unwrap();
    assert_eq!(literal.steps(), &[PathStep::Attribute("@children".into())]);

    // Shared protocol surface: compile the same paths through JSON before
    // and after snapshot round trips.
    let restored = InstanceGraph::from_json(&graph.to_json().unwrap()).unwrap();
    assert_eq!(
        restored
            .compile_path(&GraphPath::parse("@children[0]").unwrap())
            .unwrap()
            .kind_name(),
        "child"
    );
    assert_eq!(
        restored
            .compile_path(&GraphPath::parse("@links[0]").unwrap())
            .unwrap()
            .kind_name(),
        "link"
    );
}

#[test]
fn ruby_path_parity_fixture_matches_parse_steps_and_invalid_paths() {
    let fixture: Json =
        serde_json::from_str(include_str!("fixtures/graph/ruby_path_parity.json")).unwrap();
    for case in fixture["cases"].as_array().unwrap() {
        let path = case["path"].as_str().unwrap();
        let parsed = GraphPath::parse(path)
            .unwrap_or_else(|error| panic!("fixture path {path:?} failed to parse: {error}"));
        let steps: Vec<String> = parsed
            .steps()
            .iter()
            .map(|step| match step {
                PathStep::Attribute(name) => format!("attr:{name}"),
                PathStep::Index(index) => format!("index:{index}"),
                PathStep::Children => "children".into(),
                PathStep::Links => "links".into(),
                PathStep::Residue => "residue".into(),
            })
            .collect();
        let expected: Vec<String> = case["steps"]
            .as_array()
            .unwrap()
            .iter()
            .map(|step| step.as_str().unwrap().to_owned())
            .collect();
        assert_eq!(steps, expected, "path {path:?}");
        assert_eq!(parsed.raw(), path);
    }
    for path in fixture["invalid"].as_array().unwrap() {
        let path = path.as_str().unwrap();
        let error = GraphPath::parse(path).unwrap_err();
        assert_eq!(error.code, ErrorCode::InvalidPath, "invalid path {path:?}");
        assert_eq!(error.path.as_deref(), Some(path));
    }
}

#[test]
fn editing_parity_fixture_replays_responses_and_snapshot() {
    let fixture: Json =
        serde_json::from_str(include_str!("fixtures/graph/editing_parity.json")).unwrap();
    let mut graph = InstanceGraph::from_schema_json(&schema_json(&fixture)).unwrap();
    let mut responses = Vec::new();
    for request in fixture["requests"].as_array().unwrap() {
        responses.push(graph.execute_json(&request.to_string()));
    }
    let expected = expected_strings(&fixture, "responses");
    assert_eq!(responses.len(), expected.len());
    for (index, (actual, expected)) in responses.iter().zip(&expected).enumerate() {
        assert_eq!(actual, expected, "response {index} differs");
    }
    assert_eq!(
        graph.to_json().unwrap(),
        fixture["snapshot"].as_str().unwrap(),
        "editing fixture snapshot differs"
    );
    // The typed request path yields byte-identical responses and snapshots.
    let mut typed = InstanceGraph::from_schema_json(&schema_json(&fixture)).unwrap();
    for (index, request) in fixture["requests"].as_array().unwrap().iter().enumerate() {
        let parsed = GraphRequest::from_json(&request.to_string()).unwrap();
        let response = typed.execute(&parsed).to_json().unwrap();
        assert_eq!(response, expected[index], "typed response {index}");
    }
    assert_eq!(typed.to_json().unwrap(), graph.to_json().unwrap());
    // Failure responses carry named clauses / deterministic codes.
    let failed: Vec<(String, String)> = responses
        .iter()
        .filter_map(|raw| {
            let response: GraphResponse = serde_json::from_str(raw).unwrap();
            if response.ok {
                None
            } else {
                let error = response.error.unwrap();
                Some((error.code.as_str().to_owned(), error.message))
            }
        })
        .collect();
    assert_eq!(failed.len(), 3, "{failed:?}");
    assert_eq!(failed[0].0, "invalid_operation");
    assert!(failed[0].1.contains("edit.residue_move_unsupported"));
    assert_eq!(failed[1].0, "index_out_of_bounds");
    assert_eq!(failed[2].0, "invalid_path");
}
