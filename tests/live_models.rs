//! Live models on the incremental tier with source offsets (issue #1702).

use lutaml_rs::graph::{
    Address, AttributeSelector, GraphSnapshot, InputValue, InstanceGraph, Operation, SourceSpan,
};
use lutaml_rs::lml::live::LiveModel;
use lutaml_rs::lml::parse_lml;
use std::path::PathBuf;

fn fixture_path(rel: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/lml")
        .join(rel)
}

fn read_fixture(rel: &str) -> String {
    std::fs::read_to_string(fixture_path(rel))
        .unwrap_or_else(|error| panic!("cannot read fixture {rel}: {error}"))
}

fn line_col(text: &str, offset: usize) -> (usize, usize) {
    let before = &text[..offset];
    let line = before.matches('\n').count() + 1;
    let column = before.rsplit('\n').next().unwrap_or("").chars().count() + 1;
    (line, column)
}

fn assert_span_matches(source: &str, span: SourceSpan, expected: &str) -> String {
    let slice = &source[span.start_offset..span.end_offset];
    assert_eq!(slice, expected, "span slice");
    let (line, column) = line_col(source, span.start_offset);
    assert_eq!((span.start_line, span.start_column), (line, column));
    let (end_line, end_column) = line_col(source, span.end_offset);
    assert_eq!((span.end_line, span.end_column), (end_line, end_column));
    slice.to_string()
}

#[test]
fn spans_offsets_and_ranges_are_exact_before_and_after_edits() {
    let source = "lml \"1.0\"\n\ninstances {\n  Studio \"paris\" {\n    location = \"Paris\"\n\n    potter = \"Marie\"\n  }\n}\n";
    let document = parse_lml(source).unwrap();
    let document_span = document.position.as_ref().unwrap().span().unwrap();
    assert_eq!(
        &source[document_span.start_offset..document_span.end_offset],
        "1.0"
    );
    assert_eq!(document_span.start_line, 1);
    assert_eq!(document_span.start_column, 6);

    let instance = &document.instances.as_ref().unwrap().instances[0];
    let instance_span = instance.position.as_ref().unwrap().span().unwrap();
    assert!(instance_span.start_offset <= source.find("Studio").unwrap());
    assert_eq!(instance_span.end_offset, source.find("}\n}\n").unwrap() + 1);
    assert_span_matches(
        source,
        instance_span,
        &source[instance_span.start_offset..instance_span.end_offset],
    );

    let location = &instance.attributes[0];
    let name_span = location.position.as_ref().unwrap().span().unwrap();
    assert_span_matches(source, name_span, "location");
    let value_span = location.value_position.as_ref().unwrap().span().unwrap();
    assert_span_matches(source, value_span, "\"Paris\"");
    let statement_span = location
        .statement_position
        .as_ref()
        .unwrap()
        .span()
        .unwrap();
    assert_span_matches(source, statement_span, "location = \"Paris\"");

    let mut live = LiveModel::from_lml(source).unwrap();
    let info = live.instances().into_iter().next().unwrap();
    let node = info.node;
    assert_eq!(info.path, "instances[0]");
    assert_eq!(live.graph().source_span(node), Some(instance_span));
    assert_eq!(
        live.graph().node(node).unwrap().source_span,
        Some(instance_span)
    );
    assert_eq!(live.value_span(node, "location"), Some(value_span));
    assert_eq!(live.statement_span(node, "location"), Some(statement_span));
    assert_eq!(live.attribute_name_span(node, "location"), Some(name_span));

    // Edit a value to a different length and verify every span afterwards.
    let result = live
        .apply(Operation::Set {
            address: Address::attribute(node, AttributeSelector::id("location")),
            value: InputValue::text("Saint-Étienne"),
        })
        .unwrap();
    assert_eq!(result, lutaml_rs::graph::OpResult::Ok);
    let expected_source = "lml \"1.0\"\n\ninstances {\n  Studio \"paris\" {\n    location = \"Saint-Étienne\"\n\n    potter = \"Marie\"\n  }\n}\n";
    assert_eq!(live.source(), expected_source);
    // Canonical fixture source + canonical splice == full re-emission (put).
    assert_eq!(live.source(), live.put());

    let new_value_span = live.value_span(node, "location").unwrap();
    assert_span_matches(live.source(), new_value_span, "\"Saint-Étienne\"");
    let potter_value = live.value_span(node, "potter").unwrap();
    assert_span_matches(live.source(), potter_value, "\"Marie\"");
    let potter_statement = live.statement_span(node, "potter").unwrap();
    assert_span_matches(live.source(), potter_statement, "potter = \"Marie\"");
    let new_node_span = live.node_span(node).unwrap();
    assert_eq!(
        &live.source()[new_node_span.start_offset..new_node_span.end_offset],
        "Studio \"paris\" {\n    location = \"Saint-Étienne\"\n\n    potter = \"Marie\"\n  }"
    );
    assert_eq!(live.graph().source_span(node), Some(new_node_span));

    // Document positions are shifted too: the re-parsed document matches the
    // incrementally maintained one semantically, and spans point at real text.
    let reparsed = parse_lml(live.source()).unwrap();
    assert_eq!(reparsed.semantic_value(), live.document().semantic_value());
    let doc_location = &live.document().instances.as_ref().unwrap().instances[0].attributes[0];
    assert_eq!(
        &live.source()[doc_location
            .value_position
            .as_ref()
            .unwrap()
            .offset
            .unwrap()
            ..doc_location
                .value_position
                .as_ref()
                .unwrap()
                .end_offset
                .unwrap()],
        "\"Saint-Étienne\""
    );
    let doc_potter = &live.document().instances.as_ref().unwrap().instances[0].attributes[1];
    assert_eq!(
        doc_potter.value_position.as_ref().unwrap().span().unwrap(),
        potter_value
    );
    let reparsed_info = &reparsed.instances.as_ref().unwrap().instances[0];
    assert_eq!(
        reparsed_info.position.as_ref().unwrap().span().unwrap(),
        new_node_span
    );

    // Spans also survive a snapshot round-trip through the graph wire.
    let snapshot = live.graph().snapshot();
    let json = snapshot.to_json().unwrap();
    let round_trip = GraphSnapshot::from_json(&json).unwrap();
    let restored = InstanceGraph::from_snapshot(round_trip).unwrap();
    assert_eq!(restored.source_span(node), Some(new_node_span));
}

#[test]
fn inserting_an_absent_declared_attribute_matches_canonical_put() {
    let source = "lml \"1.0\"\n\nmodels M {\n  class Studio {\n    attribute location, String\n\n    attribute potter, String\n  }\n}\n\ninstances {\n  Studio \"paris\" {\n    location = \"Paris\"\n  }\n}\n";
    let mut live = LiveModel::from_lml(source).unwrap();
    assert_eq!(live.put(), source);
    let node = live.instances()[0].node;
    live.apply(Operation::Set {
        address: Address::attribute(node, AttributeSelector::id("potter")),
        value: InputValue::text("Marie"),
    })
    .unwrap();
    let expected = "lml \"1.0\"\n\nmodels M {\n  class Studio {\n    attribute location, String\n\n    attribute potter, String\n  }\n}\n\ninstances {\n  Studio \"paris\" {\n    location = \"Paris\"\n\n    potter = \"Marie\"\n  }\n}\n";
    assert_eq!(live.source(), expected);
    assert_eq!(live.source(), live.put());
    assert_eq!(
        live.value_span(node, "potter")
            .map(|span| &live.source()[span.start_offset..span.end_offset]),
        Some("\"Marie\"")
    );
    let reparsed = parse_lml(live.source()).unwrap();
    assert_eq!(reparsed.semantic_value(), live.document().semantic_value());

    // Removing it restores the original canonical layout byte for byte.
    live.apply(Operation::Remove {
        address: Address::attribute(node, AttributeSelector::id("potter")),
    })
    .unwrap();
    assert_eq!(live.source(), source);
    assert_eq!(live.source(), live.put());
    assert!(live.value_span(node, "potter").is_none());
}

#[test]
fn validation_and_parse_diagnostics_carry_real_spans() {
    // Syntax error: byte offset, line, and column point at the offending text.
    let bad = "lml \"1.0\"\n@bogus\n";
    let diagnostic = LiveModel::from_lml(bad).expect_err("syntax error");
    assert_eq!(diagnostic.code, "parse/LML-001");
    let span = diagnostic.span.expect("syntax span");
    assert_eq!(span.start_offset, bad.find("@bogus").unwrap());
    assert_eq!((span.start_line, span.start_column), (2, 1));
    let parse_error = parse_lml(bad).unwrap_err();
    assert_eq!(parse_error.span, Some(span));

    // Unterminated block comments use the pre-processor code.
    let comment = "lml \"1.0\"\n/* open";
    let diagnostic = LiveModel::from_lml(comment).expect_err("comment error");
    assert_eq!(diagnostic.code, "parse/LML-002");
    assert!(diagnostic.span.is_some());

    // Schema diagnostics: duplicate definitions and attributes.
    let duplicate_source = "lml \"1.0\"\n\nclass Dup {\n  attribute x, String\n\n  attribute x, String\n}\n\nclass Dup {\n  attribute y, String\n}\n";
    let live = LiveModel::from_lml(duplicate_source).unwrap();
    let diagnostics = live.validate();
    let duplicate_class = diagnostics
        .iter()
        .find(|diagnostic| diagnostic.code == "validation/LML-V01")
        .expect("duplicate class diagnostic");
    let span = duplicate_class.span.unwrap();
    assert_span_matches(duplicate_source, span, "Dup");
    assert_eq!(
        span.start_offset,
        duplicate_source.rfind("class Dup").unwrap() + 6
    );
    let duplicate_attribute = diagnostics
        .iter()
        .find(|diagnostic| diagnostic.code == "validation/LML-V02")
        .expect("duplicate attribute diagnostic");
    let span = duplicate_attribute.span.unwrap();
    assert_eq!(&duplicate_source[span.start_offset..span.end_offset], "x");
    assert_eq!(
        span.start_offset,
        duplicate_source.rfind("attribute x, String").unwrap() + 10
    );

    // Instance validation diagnostics.
    let source = "lml \"1.0\"\n\nclass Item {\n  attribute count {\n    type Integer\n    cardinality 1\n  }\n\n  attribute name {\n    type String\n    pattern /[a-z0-9]+/\n  }\n\n  attribute kind {\n    type String\n    values { \"a\", \"b\" }\n  }\n}\n\ninstance Item {\n  count = \"nope\"\n\n  name = \"ZZ\"\n\n  kind = \"c\"\n}\n";
    let live = LiveModel::from_lml(source).unwrap();
    let diagnostics = live.validate();

    let type_error = diagnostics
        .iter()
        .find(|diagnostic| diagnostic.code == "validation/LML-V04")
        .expect("type diagnostic");
    let span = type_error.span.unwrap();
    assert_span_matches(source, span, "\"nope\"");

    let pattern_error = diagnostics
        .iter()
        .find(|diagnostic| diagnostic.code == "validation/LML-V09")
        .expect("pattern diagnostic");
    let span = pattern_error.span.unwrap();
    assert_span_matches(source, span, "\"ZZ\"");

    let value_set_error = diagnostics
        .iter()
        .find(|diagnostic| diagnostic.code == "validation/LML-V05")
        .expect("value set diagnostic");
    let span = value_set_error.span.unwrap();
    assert_span_matches(source, span, "\"c\"");

    // Required attribute missing: span is the instance header/body.
    let required_source = "lml \"1.0\"\n\nclass Item {\n  attribute count {\n    type Integer\n    cardinality 1\n  }\n}\n\ninstance Item {\n  definition \"empty\"\n}\n";
    let required = LiveModel::from_lml(required_source).unwrap();
    let diagnostics = required.validate();
    let missing = diagnostics
        .iter()
        .find(|diagnostic| diagnostic.code == "validation/LML-V03")
        .expect("required diagnostic");
    let span = missing.span.unwrap();
    let first_line = required_source[span.start_offset..span.end_offset]
        .lines()
        .next()
        .unwrap();
    assert_eq!(first_line, "instance Item {");
    assert_eq!((span.start_line, span.start_column), (10, 1));

    // Type errors during a live edit carry the attribute value span and roll
    // the graph back atomically.
    let typed = "lml \"1.0\"\n\nclass Item {\n  attribute count, Integer\n}\n\ninstance Item {\n  count = 1\n}\n";
    let mut live = LiveModel::from_lml(typed).unwrap();
    let node = live.instances()[0].node;
    let revision = live.graph().revision();
    let error = live
        .apply(Operation::Set {
            address: Address::attribute(node, AttributeSelector::id("count")),
            value: InputValue::text("oops"),
        })
        .unwrap_err();
    assert_eq!(error.code, "validation/LML-V04");
    let span = error.span.expect("edit type span");
    assert_span_matches(typed, span, "1");
    assert_eq!(live.source(), typed);
    assert_eq!(live.graph().revision(), revision);
    assert_eq!(live.put(), typed);
}

#[test]
fn fixture_put_identity_and_incremental_edits_match_full_reemission() {
    let names: Vec<String> = std::fs::read_dir(fixture_path("expected_canonical"))
        .unwrap()
        .filter_map(|entry| {
            let path = entry.ok()?.path();
            (path.extension()?.to_str()? == "lml")
                .then(|| path.file_name().unwrap().to_string_lossy().into_owned())
        })
        .collect();
    assert_eq!(names.len(), 26);
    for name in &names {
        let source = read_fixture(&format!("expected_canonical/{name}"));
        let live = LiveModel::from_lml(source.clone()).unwrap();
        assert_eq!(live.source(), source, "identity source for {name}");
        assert_eq!(live.put(), source, "identity put for {name}");
        assert!(
            live.validate().is_empty(),
            "clean fixture {name} produced {:?}",
            live.validate()
        );
    }

    // Scalar edit.
    let mut live =
        LiveModel::from_lml(read_fixture("expected_canonical/12_instance_named.lml")).unwrap();
    let node = live.instances()[0].node;
    live.apply(Operation::Set {
        address: Address::attribute(node, AttributeSelector::id("location")),
        value: InputValue::text("Lyon"),
    })
    .unwrap();
    assert_eq!(live.source(), live.put());
    assert!(live.source().contains("location = \"Lyon\""));
    assert_eq!(
        parse_lml(live.source()).unwrap().semantic_value(),
        live.document().semantic_value()
    );

    // Collection insert, entry set, move, and remove.
    let mut live = LiveModel::from_lml(read_fixture(
        "expected_canonical/13_instances_collection_refs.lml",
    ))
    .unwrap();
    let nodes = live.instances();
    let blue = nodes
        .iter()
        .find(|info| info.name.as_deref() == Some("blue_matte"))
        .unwrap()
        .node;
    let selector = AttributeSelector::id("components");
    live.apply(Operation::Insert {
        address: Address::attribute(blue, selector.clone()),
        index: Some(1),
        value: InputValue::text("alumina"),
    })
    .unwrap();
    assert_eq!(live.source(), live.put());
    assert!(live
        .source()
        .contains("components = [\"silica\", \"alumina\", \"cobalt\"]"));
    live.apply(Operation::Set {
        address: Address::entry(blue, selector.clone(), 0),
        value: InputValue::text("quartz"),
    })
    .unwrap();
    assert_eq!(live.source(), live.put());
    live.apply(Operation::Move {
        address: Address::attribute(blue, selector.clone()),
        from: 0,
        to: 2,
    })
    .unwrap();
    assert_eq!(live.source(), live.put());
    live.apply(Operation::Remove {
        address: Address::entry(blue, selector.clone(), 1),
    })
    .unwrap();
    assert_eq!(live.source(), live.put());
    assert_eq!(
        parse_lml(live.source()).unwrap().semantic_value(),
        live.document().semantic_value()
    );
    let value_span = live.value_span(blue, "components").unwrap();
    assert_eq!(
        &live.source()[value_span.start_offset..value_span.end_offset],
        "[\"alumina\", \"quartz\"]"
    );

    // Attribute removal preserves the instance's complement residue
    // (definition block) and matches canonical put.
    let mut live = LiveModel::from_lml(read_fixture(
        "expected_canonical/19_top_level_instance_definition.lml",
    ))
    .unwrap();
    let node = live.instances()[0].node;
    let residue_before = live.graph().residue_of(node).unwrap().to_vec();
    assert!(residue_before
        .iter()
        .any(|token| token.kind == "definition"));
    live.apply(Operation::Remove {
        address: Address::attribute(node, AttributeSelector::id("potter")),
    })
    .unwrap();
    assert_eq!(live.source(), live.put());
    assert!(!live.source().contains("potter = "));
    assert!(live.source().contains("Marie's studio in Paris."));
    assert_eq!(
        live.graph().residue_of(node).unwrap(),
        residue_before.as_slice()
    );
    assert_eq!(
        parse_lml(live.source()).unwrap().semantic_value(),
        live.document().semantic_value()
    );

    // Quoted keys are spliced with canonical quoting.
    let mut live =
        LiveModel::from_lml(read_fixture("expected_canonical/26_quoted_keys.lml")).unwrap();
    let node = live.instances()[0].node;
    live.apply(Operation::Set {
        address: Address::attribute(node, AttributeSelector::id("art code")),
        value: InputValue::text("B-2"),
    })
    .unwrap();
    assert_eq!(live.source(), live.put());
    assert!(live.source().contains("\"art code\" = \"B-2\""));

    // Empty/null values round-trip.
    let mut live =
        LiveModel::from_lml(read_fixture("expected_canonical/24_null_and_empty.lml")).unwrap();
    let node = live.instances()[0].node;
    live.apply(Operation::Set {
        address: Address::attribute(node, AttributeSelector::id("note")),
        value: InputValue::text(""),
    })
    .unwrap();
    live.apply(Operation::Set {
        address: Address::attribute(node, AttributeSelector::id("absent")),
        value: InputValue::null(),
    })
    .unwrap();
    assert_eq!(live.source(), live.put());
}

#[test]
fn nested_instances_edit_and_spans_hold_at_depth() {
    const DEPTH: usize = 40;
    let mut source = String::from("lml \"1.0\"\n\nclass Node {\n  attribute name, String\n\n  attribute child, Node\n}\n\ninstance Node {\n  name = \"root\"\n");
    for level in 1..=DEPTH {
        source.push_str(&format!(
            "\n  child = instance Node {{\n    name = \"value{level}\"\n"
        ));
    }
    for _ in 0..DEPTH {
        source.push_str("  }\n");
    }
    source.push_str("}\n");

    let parsed = parse_lml(&source).unwrap();
    assert!(parsed.instance.is_some());
    let seeded = LiveModel::from_lml(source).unwrap();
    let canonical = seeded.put();
    let mut live = LiveModel::from_lml(canonical.clone()).unwrap();
    assert_eq!(live.source(), canonical);
    assert_eq!(live.put(), canonical);

    let instances = live.instances();
    assert_eq!(instances.len(), DEPTH + 1);
    let deepest = instances.last().unwrap();
    let value_span = live.value_span(deepest.node, "name").unwrap();
    assert_span_matches(live.source(), value_span, "\"value40\"");

    live.apply(Operation::Set {
        address: Address::attribute(deepest.node, AttributeSelector::id("name")),
        value: InputValue::text("edited-at-depth-with-longer-text"),
    })
    .unwrap();
    assert_eq!(live.source(), live.put());
    let new_span = live.value_span(deepest.node, "name").unwrap();
    assert_span_matches(
        live.source(),
        new_span,
        "\"edited-at-depth-with-longer-text\"",
    );
    // Every instance span still points at its real source slice and carries
    // consistent line/column endpoints after the deep edit.
    for info in live.instances() {
        let span = info.span.expect("instance span");
        let slice = &live.source()[span.start_offset..span.end_offset];
        assert!(
            slice.starts_with("instance Node {"),
            "stale span for {}: {slice}",
            info.path
        );
        assert_eq!(
            line_col(live.source(), span.start_offset),
            (span.start_line, span.start_column)
        );
        assert_eq!(
            line_col(live.source(), span.end_offset),
            (span.end_line, span.end_column)
        );
        assert_eq!(live.graph().source_span(info.node), Some(span));
    }
    assert_eq!(
        parse_lml(live.source()).unwrap().semantic_value(),
        live.document().semantic_value()
    );
}

#[test]
fn unsupported_shapes_are_refused_with_spans_and_no_drift() {
    let source = "lml \"1.0\"\n\nclass Item {\n  attribute name, String\n\n  attribute child, Item\n}\n\ninstances {\n  Item \"one\" {\n    name = \"a\"\n  }\n\n  Item \"two\" {\n    name = \"b\"\n  }\n}\n";
    let mut live = LiveModel::from_lml(source).unwrap();
    let nodes = live.instances();
    let first = nodes[0].node;
    let second = nodes[1].node;
    let revision = live.graph().revision();

    // Node creation is not mirrored into LML source.
    let error = live
        .apply(Operation::Create {
            model_id: "Item".into(),
            name: None,
            namespace_prefix: None,
            parent: None,
            attribute: None,
            index: None,
        })
        .unwrap_err();
    assert!(error.is_unsupported_shape());
    assert_eq!(error.code, "live/unsupported_shape");
    assert!(error.span.is_some());
    assert_eq!(live.graph().revision(), revision);
    assert_eq!(live.source(), source);

    // Node removal is refused.
    let error = live
        .apply(Operation::Remove {
            address: Address::node(first),
        })
        .unwrap_err();
    assert!(error.is_unsupported_shape());
    let span = error.span.unwrap();
    assert_eq!(
        &source[span.start_offset..span.end_offset],
        "Item \"one\" {\n    name = \"a\"\n  }"
    );
    assert_eq!(live.graph().revision(), revision);

    // Node-valued attributes cannot be spliced as literals; the graph edit is
    // rolled back and the diagnostic points at the attribute.
    let error = live
        .apply(Operation::Set {
            address: Address::attribute(first, AttributeSelector::id("child")),
            value: InputValue::node(second),
        })
        .unwrap_err();
    assert!(error.is_unsupported_shape());
    assert!(error.span.is_some());
    assert_eq!(live.graph().revision(), revision);
    assert_eq!(live.source(), source);
    assert_eq!(
        live.document().semantic_value(),
        parse_lml(source).unwrap().semantic_value()
    );
    assert!(live
        .graph()
        .get_attribute(first, &AttributeSelector::id("child"))
        .unwrap()
        .value
        .is_absent());
    assert_eq!(
        live.graph()
            .get_attribute(first, &AttributeSelector::id("name"))
            .unwrap()
            .value
            .single()
            .and_then(|value| match value {
                lutaml_rs::graph::GraphValue::Scalar(lutaml_rs::executor::ScalarValue::Text {
                    value,
                    ..
                }) => Some(value.as_str()),
                _ => None,
            }),
        Some("a")
    );

    // Editing a residue-only attribute is a real diagnostic, not a panic.
    let residue_source = "lml \"1.0\"\n\ninstance Item {\n  # keep me\n  name = \"a\"\n}\n";
    let mut live = LiveModel::from_lml(residue_source).unwrap();
    let node = live.instances()[0].node;
    let error = live
        .apply(Operation::Set {
            address: Address::attribute(node, AttributeSelector::id("Comment")),
            value: InputValue::text("new"),
        })
        .unwrap_err();
    assert_eq!(error.code, "validation/LML-V06");
    assert!(error.span.is_some());
    assert_eq!(live.source(), residue_source);
    assert!(live
        .graph()
        .residue_of(node)
        .unwrap()
        .iter()
        .any(|token| token.kind == "comment"));
}

#[test]
fn xml_transfer_carries_source_spans() {
    let xml = read_fixture("expected_xml/12_instance_named.lml.xml");
    let document = lutaml_rs::lml::LmlDocument::from_xml(&xml).unwrap();
    let root_span = document.position.as_ref().unwrap().span().unwrap();
    assert_eq!(root_span.start_offset, 0);
    assert_eq!(
        &xml[root_span.start_offset..root_span.end_offset],
        xml.trim_end()
    );
    assert_eq!((root_span.start_line, root_span.start_column), (1, 1));

    let class = &document.classes[0];
    let class_span = class.position.as_ref().unwrap().span().unwrap();
    let class_slice = &xml[class_span.start_offset..class_span.end_offset];
    assert!(class_slice.starts_with("<lml:class>"));
    assert!(class_slice.ends_with("</lml:class>"));
    assert!(class_slice.contains("<lml:name>Studio</lml:name>"));
    assert_eq!(
        line_col(&xml, class_span.start_offset),
        (class_span.start_line, class_span.start_column)
    );
    assert_eq!(
        line_col(&xml, class_span.end_offset),
        (class_span.end_line, class_span.end_column)
    );

    let attribute = &class.attributes[0];
    let attribute_span = attribute.position.as_ref().unwrap().span().unwrap();
    let attribute_slice = &xml[attribute_span.start_offset..attribute_span.end_offset];
    assert!(attribute_slice.starts_with("<lml:attribute>"));
    assert!(attribute_slice.contains("<lml:name>location</lml:name>"));

    let instance = &document.instances.as_ref().unwrap().instances[0];
    let instance_span = instance.position.as_ref().unwrap().span().unwrap();
    let instance_slice = &xml[instance_span.start_offset..instance_span.end_offset];
    assert!(instance_slice.starts_with("<lml:instance>"));
    assert!(instance_slice.ends_with("</lml:instance>"));
    assert!(instance_slice.contains("<lml:literal_value>\"Paris\"</lml:literal_value>"));
}

#[test]
fn structural_path_edits_are_refused_without_drift_and_residue_survives() {
    let source = "lml \"1.0\"\n\nclass Item {\n  attribute name, String\n}\n\ninstance Item \"one\" {\n  name = \"a\"\n  definition \"kept residue\"\n}\n";
    let mut live = LiveModel::from_lml(source).unwrap();
    let node = live.instances()[0].node;
    let source_before = live.source().to_string();
    let snapshot_before = live.graph().to_json().unwrap();
    let residue_before = live.graph().residue_of(node).unwrap().to_vec();
    assert!(!residue_before.is_empty());

    for operation in [
        Operation::Set {
            address: Address::path("@children"),
            value: InputValue::collection(vec![InputValue::node(node)]),
        },
        Operation::Set {
            address: Address::path("@residue"),
            value: InputValue::null(),
        },
    ] {
        let error = live.apply(operation).unwrap_err();
        assert!(
            error.is_unsupported_shape(),
            "expected unsupported shape, got {}",
            error.code
        );
        assert_eq!(live.source(), source_before);
        assert_eq!(live.graph().to_json().unwrap(), snapshot_before);
        assert_eq!(
            live.graph().residue_of(node).unwrap(),
            residue_before.as_slice()
        );
    }
    assert_eq!(live.source(), source_before);
    assert_eq!(
        live.graph().residue_of(node).unwrap(),
        residue_before.as_slice()
    );
}
