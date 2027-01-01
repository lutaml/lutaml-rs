//! Path query/glob/filter, Path::Patch wire and host delta-put parity tests
//! ported from the Ruby `Lutaml::Path` specs.

use lutaml_rs::edit::patch::{patch_values, Patch, PatchAction, PatchValue};
use lutaml_rs::graph::query::{
    fnmatch, Condition, Literal, LiteralKind, PathExpression, QueryTarget,
};
use lutaml_rs::graph::{AttributeSpec, GraphSchema, InputValue, ModelSpec};
use lutaml_rs::portable::{
    MaterializeOptions, PortableDeclaration, PortableRuntime, RuntimeDocument,
};
use lutaml_rs::value::Value;

fn parse(path: &str) -> PathExpression {
    PathExpression::parse(path).unwrap_or_else(|error| panic!("parse {path}: {error}"))
}

#[test]
fn element_paths_match_wildcards_braces_deep_wildcards_and_charsets() {
    assert!(parse("pkg::{a,b}*::[0-9]*").matches_segments(&["pkg", "btest", "123"]));
    assert!(parse("Package::*::BaseClass").matches_segments(&["Package", "core", "BaseClass"]));
    assert!(!parse("Package::*::BaseClass").matches_segments(&["Package", "BaseClass"]));
    assert!(parse("model::{Abstract,Base}Class").matches_segments(&["model", "AbstractClass"]));
    assert!(parse("model::{Abstract,Base}Class").matches_segments(&["model", "BaseClass"]));
    assert!(!parse("model::{Abstract,Base}Class").matches_segments(&["model", "OtherClass"]));
    assert!(parse("Pkg::**::Element").matches_segments(&["Pkg", "Element"]));
    assert!(parse("Pkg::**::Element").matches_segments(&["Pkg", "a", "b", "Element"]));
    assert!(!parse("Pkg::**::Element").matches_segments(&["Other", "a", "Element"]));
    assert!(parse("Pkg::**::mid::**::End").matches_segments(&["Pkg", "a", "mid", "b", "End"]));
    assert!(parse("Pkg::**::mid::**::End").matches_segments(&["Pkg", "mid", "End"]));
    assert!(parse("**::Element").matches_segments(&["Element"]));
    assert!(parse("**::Element").matches_segments(&["a", "b", "Element"]));
    assert!(parse("Pkg::**").matches_segments(&["Pkg", "a", "b"]));
    assert!(parse("**").matches_segments(&[]));
    assert!(parse("**").matches_segments(&["a", "b", "c"]));
    assert!(parse("::Pkg::**::End").matches_segments(&["Pkg", "a", "End"]));
    assert!(!parse("::Pkg::**::End").matches_segments(&["Pkg", "a", "End", "extra"]));
    assert!(parse("Pkg::**::Element").matches_segments(&["Pkg", "a", "Element", "extra"]));
    assert!(parse("pkg::a**b::x").matches_segments(&["pkg", "aQQb", "x"]));
    assert!(!parse("pkg::a**b::x").matches_segments(&["pkg", "aQQb", "extra", "x"]));
    assert!(parse("pkg::[A-Z]*").matches_segments(&["pkg", "Class"]));
    assert!(parse("pkg::[!CV]ase").matches_segments(&["pkg", "Base"]));
    assert!(!parse("pkg::[!CV]ase").matches_segments(&["pkg", "Case"]));
    assert_eq!(
        parse("pkg::[exists]").base_steps()[1].segment.name(),
        "[exists]"
    );
    assert_eq!(
        parse("pkg::Class[.]").base_steps()[1].segment.name(),
        "Class[.]"
    );
    assert_eq!(
        parse("pkg::Class[a.b]").base_steps()[1].segment.name(),
        "Class[a.b]"
    );
    assert_eq!(
        parse("pkg::Class[a::b]").base_steps()[1].segment.name(),
        "Class[a::b]"
    );
    for (input, name) in [
        ("pkg::Class[print]", "Class[print]"),
        ("pkg::Class[standard]", "Class[standard]"),
        ("pkg::Class[min]", "Class[min]"),
        ("pkg::Class[coexists]", "Class[coexists]"),
        ("pkg::Class[éin]", "Class[éin]"),
        ("pkg::Class[🙂in]", "Class[🙂in]"),
    ] {
        let parsed = parse(input);
        assert!(parsed.is_element_path(), "{input}");
        assert_eq!(parsed.base_steps().last().unwrap().segment.name(), name);
    }
}

#[test]
fn path_expressions_parse_conditions_and_round_trip() {
    let cmp = parse("obj.contributor[role.type='publisher']");
    assert_eq!(
        cmp.attribute_steps().last().unwrap().condition.as_ref(),
        Some(&Condition::Comparison {
            lhs: lutaml_rs::graph::query::AttributeRef::new(vec!["role".into(), "type".into()]),
            op: "=".into(),
            rhs: Literal::new("publisher", LiteralKind::String),
        })
    );
    let membership = parse("obj.docidentifier[type in ('ISBN','ISSN','DOI')]");
    match membership
        .attribute_steps()
        .last()
        .unwrap()
        .condition
        .as_ref()
        .unwrap()
    {
        Condition::Membership { literals, .. } => assert_eq!(
            literals.iter().map(|l| l.source()).collect::<Vec<_>>(),
            vec!["ISBN", "ISSN", "DOI"]
        ),
        other => panic!("expected membership, got {other:?}"),
    }
    assert_eq!(
        parse("obj.contributor[exists]")
            .attribute_steps()
            .last()
            .unwrap()
            .condition
            .as_ref(),
        Some(&Condition::Existence)
    );
    match parse("obj.x[a='1' || b='2' && c='3']")
        .conditions()
        .first()
        .copied()
        .unwrap()
    {
        Condition::Binary {
            operator, right, ..
        } => {
            assert_eq!(operator, "||");
            assert!(matches!(
                right.as_ref(),
                Condition::Binary { operator, .. } if operator.as_str() == "&&"
            ));
        }
        other => panic!("expected binary, got {other:?}"),
    }
    match parse("obj.x[(a='1' || b='2') && c='3']")
        .conditions()
        .first()
        .copied()
        .unwrap()
    {
        Condition::Binary { operator, left, .. } => {
            assert_eq!(operator, "&&");
            assert!(matches!(
                left.as_ref(),
                Condition::Binary { operator, .. } if operator.as_str() == "||"
            ));
        }
        other => panic!("expected binary, got {other:?}"),
    }
    // Word operator boundaries and attribute names colliding with keywords.
    assert!(PathExpression::parse("obj.x[existsand b='2']").is_err());
    assert!(PathExpression::parse("obj.x[a='1' android='2']").is_err());
    assert!(PathExpression::parse("obj.x[a='1' and b='2']").is_ok());
    for word in ["exists", "in", "and"] {
        let parsed = parse(&format!("obj.x[{word}='1']"));
        match parsed.conditions().first().unwrap() {
            Condition::Comparison { lhs, .. } => {
                assert_eq!(lhs.names(), &[word.to_string()][..])
            }
            other => panic!("expected comparison, got {other:?}"),
        }
    }
    // Escaped dot and escaped quote round trips.
    let escaped = parse("obj.x[a\\.b='x']");
    match escaped.conditions().first().unwrap() {
        Condition::Comparison { lhs, .. } => assert_eq!(lhs.names(), ["a.b"]),
        other => panic!("{other:?}"),
    }
    assert_eq!(escaped.to_string(), "obj.x[a\\.b='x']");
    let quoted = parse("obj.x[a='O\\'Reilly']");
    match quoted.conditions().first().unwrap() {
        Condition::Comparison { rhs, .. } => assert_eq!(rhs.source(), "O'Reilly"),
        other => panic!("{other:?}"),
    }
    assert_eq!(quoted.to_string(), "obj.x[a='O\\'Reilly']");
    let empty = parse("obj.x[a='']");
    match empty.conditions().first().unwrap() {
        Condition::Comparison { rhs, .. } => assert_eq!(rhs.source(), ""),
        other => panic!("{other:?}"),
    }
    assert_eq!(empty.to_string(), "obj.x[a='']");
    for input in [
        "Element",
        "::Package::Element",
        "Package::*::Base*",
        "core\\::types::Element",
        "obj.edition.number",
        "::Shapes::Rectangle.width",
        "obj.contributor[role.type='author']",
        "obj.x[(a='1' || b='2') && c='3']",
        "obj.docidentifier[type in ('ISBN','DOI')]",
        "obj.contributor[exists]",
        "obj.contributor.**[name='ISO']",
        "obj.d[n in (1,2)]",
    ] {
        let parsed = parse(input);
        let rendered = parsed.to_string();
        assert_eq!(parse(&rendered), parsed, "round trip {input} -> {rendered}");
    }
    for invalid in [
        "",
        "pkg::::element",
        "\\::Rectangle",
        "\\.width",
        "obj.contributor[role.type=]",
        "pkg::x[a=b]",
        "pkg::Class[=]",
        "pkg::y[<]",
        "obj.x[existsand b='2']",
    ] {
        assert!(PathExpression::parse(invalid).is_err(), "{invalid}");
    }
    assert!(parse("contributor[exists]").conditions().len() == 1);
    assert!(parse("obj.contributor.**[name='ISO']")
        .attribute_steps()
        .last()
        .unwrap()
        .segment
        .deep_wildcard());
}

#[test]
fn fnmatch_handles_globs_and_brace_alternation() {
    assert!(fnmatch("Base*", "BaseClass", true));
    assert!(fnmatch("*", "anything", true));
    assert!(fnmatch("a?c", "abc", true));
    assert!(!fnmatch("a?c", "ac", true));
    assert!(fnmatch("[A-Z]*", "Class", true));
    assert!(fnmatch("[!CV]ase", "Base", true));
    assert!(!fnmatch("[!CV]ase", "Case", true));
    assert!(fnmatch("{Abstract,Base}Class", "BaseClass", true));
    assert!(fnmatch("{Abstract,Base}Class", "AbstractClass", true));
    assert!(!fnmatch("{Abstract,Base}Class", "OtherClass", true));
    assert!(fnmatch("a\\*b", "a*b", true));
    assert!(!fnmatch("a\\*b", "axb", true));
}

fn document_json() -> Value {
    Value::parse_json(
        r#"{
          "title": "Standard X",
          "contributor": [
            {"role": {"type": "publisher"}, "organization": {"name": "ISO", "type": "standards"}},
            {"role": {"type": "author"}, "organization": {"name": "ACME", "type": "company"}},
            {"role": {"type": "author"}, "organization": {"name": "IEC", "type": "standards"}}
          ],
          "docidentifier": [
            {"type": "ISBN", "id": "978-1"},
            {"type": "ISSN", "id": "1234-5"},
            {"type": "DOI", "id": "10.1/x"}
          ]
        }"#,
    )
    .unwrap()
}

fn strings(value: &Value) -> Vec<String> {
    value
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|item| item.as_str().map(str::to_string))
        .collect()
}

#[test]
fn resolver_matches_ruby_path_resolution_spec() {
    let document = document_json();
    assert_eq!(
        parse("title").resolve(&document),
        Value::string("Standard X")
    );
    assert_eq!(
        parse("contributor")
            .resolve(&document)
            .as_array()
            .unwrap()
            .len(),
        3
    );
    assert_eq!(
        strings(&parse("contributor[role.type='publisher'].organization.name").resolve(&document)),
        vec!["ISO"]
    );
    assert_eq!(
        strings(
            &parse("contributor[role.type='author' && organization.type='standards'].organization.name")
                .resolve(&document)
        ),
        vec!["IEC"]
    );
    let mut membership =
        strings(&parse("docidentifier[type in ('ISBN','ISSN')].id").resolve(&document));
    membership.sort();
    assert_eq!(membership, vec!["1234-5", "978-1"]);
    let mut negated = strings(&parse("docidentifier[type!='ISBN'].id").resolve(&document));
    negated.sort();
    assert_eq!(negated, vec!["10.1/x", "1234-5"]);
    let mut existing = strings(&parse("contributor[exists].organization.name").resolve(&document));
    existing.sort();
    assert_eq!(existing, vec!["ACME", "IEC", "ISO"]);
    let mut wildcard = strings(
        &parse("contributor[organization.type='stand*'].organization.name").resolve(&document),
    );
    wildcard.sort();
    assert_eq!(wildcard, vec!["IEC", "ISO"]);
    let mut types = strings(&parse("*.type").resolve(&document));
    types.sort();
    assert_eq!(types, vec!["DOI", "ISBN", "ISSN"]);
    let deep = parse("contributor.**[name='ISO']").resolve(&document);
    let deep = deep.as_array().unwrap();
    assert_eq!(deep.len(), 1);
    assert_eq!(deep[0].get("name"), Some(&Value::string("ISO")));

    let hash = Value::parse_json(r#"{"contributor": [{"role": {"type": "publisher"}}]}"#).unwrap();
    assert_eq!(
        parse("contributor.role.type").resolve(&hash),
        Value::string("publisher")
    );
    assert!(!parse("contributor[role.type='publisher']")
        .resolve(&hash)
        .as_array()
        .unwrap()
        .is_empty());
}

fn person_schema() -> GraphSchema {
    let person = ModelSpec::new("Person@default")
        .class_name("Person")
        .local_name("Person")
        .attribute(AttributeSpec::builtin(
            "Person@default",
            "name",
            lutaml_rs::contracts::BuiltinType::String,
        ))
        .attribute(AttributeSpec::builtin(
            "Person@default",
            "role",
            lutaml_rs::contracts::BuiltinType::String,
        ))
        .attribute(
            AttributeSpec::model("Person@default", "friends", "Person@default").collection(),
        );
    GraphSchema::new().with_model(person)
}

#[test]
fn graph_query_resolves_filters_globs_and_deep_wildcards() {
    let mut graph = lutaml_rs::graph::InstanceGraph::new(person_schema());
    let root = graph.create_node("Person@default", None, None).unwrap();
    graph
        .set_attribute(
            root,
            &lutaml_rs::graph::AttributeSelector::id("name"),
            InputValue::text("Alice"),
        )
        .unwrap();
    graph
        .set_attribute(
            root,
            &lutaml_rs::graph::AttributeSelector::id("role"),
            InputValue::text("author"),
        )
        .unwrap();
    let bob = graph.create_node("Person@default", None, None).unwrap();
    graph
        .set_attribute(
            bob,
            &lutaml_rs::graph::AttributeSelector::id("name"),
            InputValue::text("Bob"),
        )
        .unwrap();
    graph
        .set_attribute(
            bob,
            &lutaml_rs::graph::AttributeSelector::id("role"),
            InputValue::text("publisher"),
        )
        .unwrap();
    let carol = graph.create_node("Person@default", None, None).unwrap();
    graph
        .set_attribute(
            carol,
            &lutaml_rs::graph::AttributeSelector::id("name"),
            InputValue::text("Carol"),
        )
        .unwrap();
    graph
        .set_attribute(
            carol,
            &lutaml_rs::graph::AttributeSelector::id("role"),
            InputValue::text("author"),
        )
        .unwrap();
    graph
        .insert_collection(
            root,
            &lutaml_rs::graph::AttributeSelector::id("friends"),
            None,
            InputValue::node(bob),
        )
        .unwrap();
    graph
        .insert_collection(
            root,
            &lutaml_rs::graph::AttributeSelector::id("friends"),
            None,
            InputValue::node(carol),
        )
        .unwrap();

    // Concrete attribute lookup.
    let matches = graph.query_path_str("name").unwrap();
    assert_eq!(matches.len(), 1);
    assert!(matches!(matches[0], QueryTarget::Attribute { .. }));

    // Filter over the root node's attributes.
    let matches = graph.query_path_str("role[role='author']").unwrap();
    assert_eq!(matches.len(), 0, "a scalar candidate has no role attribute");

    // Glob and filter across a collection of child models.
    let matches = graph.query_path_str("friends[name='Bob']").unwrap();
    assert_eq!(matches.len(), 1);
    match &matches[0] {
        QueryTarget::Entry { index, .. } => assert_eq!(*index, 0),
        other => panic!("expected entry, got {other:?}"),
    }
    let matches = graph.query_path_str("friends[*]").unwrap();
    assert_eq!(
        matches.len(),
        0,
        "bracket globs are charset names in this grammar"
    );
    let matches = graph.query_path_str("friends.*").unwrap();
    // Each friend matches its two scalar attributes (name, role).
    assert_eq!(matches.len(), 4);
    let matches = graph.query_path_str("friends[role='author'].name").unwrap();
    assert_eq!(matches.len(), 1);
    match &matches[0] {
        QueryTarget::Attribute { node, .. } => assert_eq!(*node, carol),
        other => panic!("expected attribute, got {other:?}"),
    }
    let matches = graph.query_path_str("friends[exists].name").unwrap();
    assert_eq!(matches.len(), 2);
    let matches = graph.query_path_str("**.name").unwrap();
    // Both friends are descendants of the root; the deep wildcard does not
    // include the starting node itself.
    assert_eq!(matches.len(), 2);
    let matches = graph.query_path_str("**[name='Carol']").unwrap();
    assert_eq!(matches.len(), 1);
    let neutral = matches[0].to_neutral();
    assert_eq!(neutral.get("kind"), Some(&Value::string("entry")));
    assert!(graph.query_path_str("friends..name").is_err());
}

#[test]
fn patch_wire_compose_apply_and_diff_match_ruby_specs() {
    let left = Value::parse_json(r#"{"a":1,"b":["x","y","z"],"c":{"d":1},"gone":true}"#).unwrap();
    let right = Value::parse_json(r#"{"a":2,"b":["x"],"c":{"d":1,"e":2},"new":[1,2]}"#).unwrap();
    let patch = patch_values(&left, &right).unwrap();
    let paths: Vec<(String, String)> = patch
        .operations()
        .iter()
        .map(|op| (op.action().as_str().to_string(), op.path().to_string()))
        .collect();
    assert!(paths.contains(&("put".into(), "a".into())));
    assert!(paths.contains(&("delete".into(), "b.2".into())));
    assert!(paths.contains(&("delete".into(), "b.1".into())));
    assert!(paths.contains(&("put".into(), "c.e".into())));
    assert!(paths.contains(&("delete".into(), "gone".into())));
    assert!(paths.contains(&("put".into(), "new".into())));
    let deleted: Vec<&str> = paths
        .iter()
        .filter(|(op, _)| op == "delete")
        .map(|(_, path)| path.as_str())
        .collect();
    assert!(deleted.contains(&"b.2"));
    let mut result = left.clone();
    patch.apply(&mut result).unwrap();
    assert_eq!(result, right);

    let hash = patch.to_neutral().unwrap();
    assert_eq!(hash.get("version"), Some(&Value::number("1")));
    let from_h = Patch::from_h(&hash).unwrap();
    assert_eq!(from_h.to_neutral().unwrap(), hash);
    let from_json = Patch::from_json(&patch.to_json().unwrap()).unwrap();
    assert_eq!(from_json, patch);
    assert_eq!(patch.compose(&patch).len(), patch.len() * 2);

    // Escaped dots in keys.
    let left = Value::parse_json(r#"{"a.b":{"x":1}}"#).unwrap();
    let right = Value::parse_json(r#"{"a.b":{"x":2}}"#).unwrap();
    let patch = patch_values(&left, &right).unwrap();
    assert_eq!(patch.operations()[0].path(), "a\\.b.x");
    let mut result = left.clone();
    Patch::from_json(&patch.to_json().unwrap())
        .unwrap()
        .apply(&mut result)
        .unwrap();
    assert_eq!(result, right);

    // Root arrays.
    let left = Value::parse_json(r#"["a",{"x":1},"b","c"]"#).unwrap();
    let right = Value::parse_json(r#"["a",{"x":2},"d"]"#).unwrap();
    let patch = patch_values(&left, &right).unwrap();
    let mut result = left.clone();
    patch.apply(&mut result).unwrap();
    assert_eq!(result, right);

    // Root scalar/type mismatch refuses.
    assert!(patch_values(
        &Value::parse_json("{}").unwrap(),
        &Value::parse_json("[]").unwrap()
    )
    .is_err());
    assert!(patch_values(&Value::string("a"), &Value::string("b")).is_err());

    // Entries compilation and delete ordering.
    let entries = vec![
        Value::parse_json(r#"{"path":"b[2]","left":"z","right":null}"#).unwrap(),
        Value::parse_json(r#"{"path":"b[1]","left":"y","right":null}"#).unwrap(),
        Value::parse_json(r#"{"path":"a","left":1,"right":2}"#).unwrap(),
    ];
    let compiled = Patch::from_entries(&entries).unwrap();
    let rendered: Vec<(PatchAction, &str)> = compiled
        .operations()
        .iter()
        .map(|op| (op.action(), op.path()))
        .collect();
    assert_eq!(
        rendered,
        vec![
            (PatchAction::Put, "a"),
            (PatchAction::Delete, "b.2"),
            (PatchAction::Delete, "b.1"),
        ]
    );

    // Tagged value wire codec.
    let symbol = PatchValue::symbol("foo");
    let wire = symbol.to_wire().unwrap();
    assert_eq!(
        wire.get("__lutaml_path_type__"),
        Some(&Value::string("symbol"))
    );
    assert_eq!(PatchValue::from_wire(&wire).unwrap(), symbol);
    let date = PatchValue::date("2024-02-03");
    assert_eq!(
        PatchValue::from_wire(&date.to_wire().unwrap()).unwrap(),
        date
    );
    let model = PatchValue::model(
        "LpPatchSpec::Item",
        PatchValue::from_neutral(
            &Value::parse_json(r#"{"name":"four","when":"2024-07-08"}"#).unwrap(),
        ),
    );
    let wire = model.to_wire().unwrap();
    assert_eq!(
        wire.get("__lutaml_path_type__"),
        Some(&Value::string("model"))
    );
    assert_eq!(wire.get("class"), Some(&Value::string("LpPatchSpec::Item")));
    assert_eq!(PatchValue::from_wire(&wire).unwrap(), model);

    // Malformed patch data errors.
    for (input, expected) in [
        ("[]", "must be a Hash"),
        ("{}", "unsupported patch version"),
        (
            r#"{"version":2,"operations":[]}"#,
            "unsupported patch version",
        ),
        (
            r#"{"version":1,"operations":{}}"#,
            "operations must be an Array",
        ),
        (
            r#"{"version":1,"operations":["x"]}"#,
            "operation must be a Hash",
        ),
        (
            r#"{"version":1,"operations":[{"op":"noop","path":"title"}]}"#,
            "unknown patch operation",
        ),
        (
            r#"{"version":1,"operations":[{"op":"put","path":"a"}]}"#,
            "missing its value",
        ),
        (
            r#"{"version":1,"operations":[{"op":"put","path":"","value":1}]}"#,
            "path must be a String",
        ),
        ("not json", "invalid patch JSON"),
    ] {
        let error = Patch::from_json(input).unwrap_err();
        assert!(
            error.to_string().contains(expected),
            "{input}: {error} expected {expected}"
        );
    }
    // Symbol-keyed patch hash and put/delete application.
    let patch = Patch::from_h(
        &Value::parse_json(
            r#"{"version":1,"operations":[{"op":"put","path":"title","value":"Symbolized"}]}"#,
        )
        .unwrap(),
    )
    .unwrap();
    let mut doc = Value::parse_json(r#"{"title":"Old"}"#).unwrap();
    patch.apply(&mut doc).unwrap();
    assert_eq!(doc.get("title"), Some(&Value::string("Symbolized")));
    let delete =
        Patch::from_json(r#"{"version":1,"operations":[{"op":"delete","path":"title"}]}"#).unwrap();
    delete.apply(&mut doc).unwrap();
    assert_eq!(doc.get("title"), None);
    assert!(delete.apply(&mut doc).is_err());
}

#[test]
fn portable_runtime_exposes_delta_put_to_hosts() {
    let bundle = r#"{
      "lml_bundle": 1,
      "roots": ["Example::Node@default"],
      "models": {
        "Example::Node@default": {
          "lml": 2,
          "model": "Example::Node",
          "register": "default",
          "attributes": [
            {"name": "value", "type": {"kind": "builtin", "name": "string"}, "required": false, "collection": false, "default": {"present": false}, "initialize_empty": false}
          ],
          "mappings": {
            "json": {"rules": [{"key": ["value"], "to": "value"}]}
          }
        }
      },
      "value_types": {},
      "capabilities": ["json"]
    }"#;
    let declaration = PortableDeclaration::load_json(bundle).unwrap();
    let runtime = PortableRuntime::new(declaration, MaterializeOptions::default()).unwrap();
    let document = runtime
        .hydrate_json("Example::Node@default", r#"{"value":"first"}"#)
        .unwrap();
    let document_json = RuntimeDocument::to_json(&document).unwrap();
    let previous = runtime.emit_json(&document).unwrap();
    let delta = runtime
        .delta_put_json("Example::Node@default", &previous, &document_json)
        .unwrap();
    assert_eq!(delta, previous);
    let changed = runtime
        .hydrate_json("Example::Node@default", r#"{"value":"second"}"#)
        .unwrap();
    let delta = runtime
        .delta_put_json(
            "Example::Node@default",
            &previous,
            &RuntimeDocument::to_json(&changed).unwrap(),
        )
        .unwrap();
    assert_eq!(delta, runtime.emit_json(&changed).unwrap());
    assert!(runtime
        .delta_put_json("Missing", &previous, &document_json)
        .is_err());
}

#[cfg(all(feature = "yaml", feature = "toml"))]
#[test]
fn delta_yaml_and_toml_rendering_adapters_match_full_lane_emission() {
    use lutaml_rs::contracts::BuiltinType;
    use lutaml_rs::edit::{delta_put_toml, delta_put_yaml};
    use lutaml_rs::executor::{EmissionLane, Executor, FieldValue, HydratedValue, ScalarValue};
    use lutaml_rs::lanes::toml_lane::TomlLane;
    use lutaml_rs::lanes::yeptris_lane::YamlLane;
    use lutaml_rs::plan::{
        AbsentAction, KvRow, Plan, PlanFormat, PlanGraph, RenderNil, ScalarType,
    };

    let scalar = |wire: &str, attribute: &str, builtin: BuiltinType| KvRow::Scalar {
        wire: wire.into(),
        attribute: attribute.into(),
        scalar_type: ScalarType::Builtin(builtin),
        collection: false,
        absent_action: AbsentAction::Set,
        default: None,
        empty_collection_default: false,
        render_nil: RenderNil::Omit,
        render_empty: RenderNil::Omit,
        render_default: false,
        custom: None,
        value_map: None,

        when_attribute: Default::default(),
        unmatched: Default::default(),
    };
    let model = |wire: &str, attribute: &str, plan: &str| KvRow::Model {
        wire: wire.into(),
        attribute: attribute.into(),
        plan: plan.into(),
        child_register: None,
        polymorphic_map: None,
        scalar_members: Vec::new(),
        collection: false,
        absent_action: AbsentAction::Set,
        default: None,
        empty_collection_default: false,
        render_nil: RenderNil::Omit,
        render_empty: RenderNil::Omit,
        render_default: false,
        custom: None,
        value_map: None,

        when_attribute: Default::default(),
        unmatched: Default::default(),
    };
    let executor = Executor::new();
    for format in [PlanFormat::Yaml, PlanFormat::Toml] {
        let mut graph = PlanGraph::new();
        graph.insert(
            "leaf",
            Plan::kv(
                format,
                "Leaf",
                None,
                vec![scalar("value", "value", BuiltinType::String)],
                None,
            ),
        );
        graph.insert(
            "root",
            Plan::kv(
                format,
                "Root",
                None,
                vec![
                    scalar("title", "title", BuiltinType::String),
                    model("meta", "meta", "leaf"),
                ],
                None,
            ),
        );
        graph.validate().unwrap();
        let input = Value::parse_json(r#"{"title":"first","meta":{"value":"a"}}"#).unwrap();
        let mut document = executor.hydrate(&graph, "root", &input).unwrap();
        let previous = executor.emit(&graph, "root", &document).unwrap();
        let meta = document
            .root_node()
            .value("meta")
            .and_then(HydratedValue::as_model)
            .unwrap();
        document.set_field(
            document.root,
            "title",
            FieldValue::Value(HydratedValue::Scalar(ScalarValue::text(
                BuiltinType::String,
                "second",
            ))),
        );
        document.set_field(
            meta,
            "value",
            FieldValue::Value(HydratedValue::Scalar(ScalarValue::text(
                BuiltinType::String,
                "b",
            ))),
        );
        let previous_json = previous.to_json_string();
        match format {
            PlanFormat::Yaml => {
                let lane = YamlLane;
                let full = lane
                    .emit_bytes(&executor, &graph, "root", &document)
                    .unwrap();
                let delta =
                    delta_put_yaml(&executor, &graph, "root", &previous_json, &document).unwrap();
                assert_eq!(delta.as_bytes(), full.as_slice(), "yaml delta bytes");
                assert!(delta.contains("second"), "{delta}");
            }
            PlanFormat::Toml => {
                let lane = TomlLane;
                let full = lane
                    .emit_bytes(&executor, &graph, "root", &document)
                    .unwrap();
                let delta =
                    delta_put_toml(&executor, &graph, "root", &previous_json, &document).unwrap();
                assert_eq!(delta.as_bytes(), full.as_slice(), "toml delta bytes");
                assert!(delta.contains("second"), "{delta}");
            }
            _ => unreachable!(),
        }
    }
}
