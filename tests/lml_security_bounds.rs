//! Grammar-declared security bounds (SOTA 2027, lutaml/lutaml#1700).
//!
//! Exercises the declarative `grammar` block bounds, documented defaults,
//! per-grammar overrides, and pre-materialization refusals across the LML
//! parser, transfers, runtime hydration, and executable codecs.

use lutaml_rs::lml::bounds::{
    BoundKind, CODE_MAX_COLLECTION_LENGTH, CODE_MAX_INPUT_BYTES, CODE_MAX_NODES,
    CODE_MAX_RECURSION_DEPTH, CODE_MAX_TREE_DEPTH, DEFAULT_MAX_COLLECTION_LENGTH,
    DEFAULT_MAX_INPUT_BYTES, DEFAULT_MAX_NODES, DEFAULT_MAX_RECURSION_DEPTH,
    DEFAULT_MAX_TREE_DEPTH,
};
use lutaml_rs::lml::{
    format_canonical, from_json_with_bounds, from_xml_with_bounds, from_yaml_with_bounds,
    parse_lml, parse_lml_with_bounds, to_json, to_xml, to_yaml, LmlErrorKind, LmlRuntime,
    LmlSecurityBounds,
};

fn assert_security(error: &lutaml_rs::lml::LmlError, code: &str) {
    assert_eq!(error.kind, LmlErrorKind::Security, "{error:?}");
    assert_eq!(error.code.as_deref(), Some(code), "{error}");
    assert!(
        error.to_string().contains(code),
        "display names the code: {error}"
    );
}

#[test]
fn security_bounds_defaults_are_conservative_and_stable() {
    let bounds = LmlSecurityBounds::default();
    assert_eq!(bounds.max_input_bytes, DEFAULT_MAX_INPUT_BYTES);
    assert_eq!(bounds.max_tree_depth, DEFAULT_MAX_TREE_DEPTH);
    assert_eq!(bounds.max_collection_length, DEFAULT_MAX_COLLECTION_LENGTH);
    assert_eq!(bounds.max_recursion_depth, DEFAULT_MAX_RECURSION_DEPTH);
    assert_eq!(bounds.max_nodes, DEFAULT_MAX_NODES);
    assert!(bounds.is_default());
    assert_eq!(bounds.grammar_entries(), Vec::new());

    assert_eq!(CODE_MAX_INPUT_BYTES, "security/LML-S01");
    assert_eq!(CODE_MAX_TREE_DEPTH, "security/LML-S02");
    assert_eq!(CODE_MAX_COLLECTION_LENGTH, "security/LML-S03");
    assert_eq!(CODE_MAX_RECURSION_DEPTH, "security/LML-S04");
    assert_eq!(CODE_MAX_NODES, "security/LML-S05");
    for kind in BoundKind::ALL {
        assert_eq!(BoundKind::from_key(kind.key()), Some(kind));
    }
    assert_eq!(BoundKind::from_key("no_such_bound"), None);

    let error = bounds
        .check_input_bytes(bounds.max_input_bytes + 1)
        .unwrap_err();
    assert_eq!(error.code(), CODE_MAX_INPUT_BYTES);
    assert_eq!(error.bound_name(), "max_input_bytes");
    assert!(error.message().contains("max_input_bytes"));
    let lml_error: lutaml_rs::lml::LmlError = error.into();
    assert_eq!(lml_error.kind, LmlErrorKind::Security);
}

#[test]
fn grammar_declaration_carries_security_bounds_through_transfers() {
    let source = include_str!("fixtures/lml/grammar_lens/bounded_ini.lml");
    let document = parse_lml(source).unwrap();
    let grammar = &document.grammars[0];
    assert_eq!(grammar.name.as_deref(), Some("ini"));
    assert_eq!(grammar.bounds.max_input_bytes, 64);
    assert_eq!(grammar.bounds.max_tree_depth, 16);
    assert_eq!(grammar.bounds.max_collection_length, 8);
    assert_eq!(grammar.bounds.max_recursion_depth, 12);
    assert_eq!(grammar.bounds.max_nodes, 1000);
    assert!(!grammar.bounds.is_default());
    assert_eq!(grammar.security_bounds(), &grammar.bounds);

    let canonical = format_canonical(&document);
    for line in [
        "max_input_bytes 64",
        "max_tree_depth 16",
        "max_collection_length 8",
        "max_recursion_depth 12",
        "max_nodes 1000",
    ] {
        assert!(canonical.contains(line), "missing {line} in {canonical}");
    }
    let reparsed = parse_lml(&canonical).unwrap();
    assert_eq!(reparsed.grammars[0].bounds, grammar.bounds);

    // Bounds survive JSON, YAML, and XML transfers exactly.
    let json = to_json(&document).unwrap();
    assert!(json.contains("\"bounds\""));
    let yaml = to_yaml(&document).unwrap();
    let xml = to_xml(&document).unwrap();
    assert!(xml.contains("bounds>"), "{xml}");
    assert!(xml.contains("max_input_bytes"), "{xml}");
    for decoded in [
        from_json_with_bounds(&json, &LmlSecurityBounds::default()).unwrap(),
        from_yaml_with_bounds(&yaml, &LmlSecurityBounds::default()).unwrap(),
        from_xml_with_bounds(&xml, &LmlSecurityBounds::default()).unwrap(),
    ] {
        assert_eq!(decoded.grammars[0].bounds, grammar.bounds);
    }

    // A grammar without explicit bounds keeps defaults and transfers no
    // bounds fields, preserving existing fixtures byte for byte.
    let default_document = parse_lml("grammar g {\n  source \"g.parg\"\n}\n").unwrap();
    assert_eq!(
        default_document.grammars[0].bounds,
        LmlSecurityBounds::default()
    );
    assert!(!to_json(&default_document).unwrap().contains("\"bounds\""));
    assert!(!to_xml(&default_document).unwrap().contains("<bounds>"));

    // The nested `bounds { ... }` form is equivalent to direct keys.
    let block =
        parse_lml("grammar g {\n  bounds {\n    max_tree_depth 4\n    max_nodes 12\n  }\n}\n")
            .unwrap();
    assert_eq!(block.grammars[0].bounds.max_tree_depth, 4);
    assert_eq!(block.grammars[0].bounds.max_nodes, 12);
    assert_eq!(
        block.grammars[0].bounds.max_input_bytes,
        DEFAULT_MAX_INPUT_BYTES
    );

    // Malformed bound values are refused with a parse error.
    let invalid = parse_lml("grammar g {\n  max_tree_depth nope\n}\n").unwrap_err();
    assert_eq!(invalid.kind, LmlErrorKind::Parse);
    let unknown = parse_lml("grammar g {\n  bounds { max_bogus 3 }\n}\n").unwrap_err();
    assert_eq!(unknown.kind, LmlErrorKind::Parse);
}

#[test]
fn native_lml_parser_enforces_bounds_before_returning_documents() {
    let simple = "class A { attribute x, String { default: 1 } }";
    // The default bounds accept ordinary documents.
    assert!(parse_lml(simple).is_ok());

    let input_bounds = LmlSecurityBounds {
        max_input_bytes: 4,
        ..Default::default()
    };
    let error = parse_lml_with_bounds(simple, &input_bounds).unwrap_err();
    assert_security(&error, CODE_MAX_INPUT_BYTES);

    let collection_bounds = LmlSecurityBounds {
        max_collection_length: 2,
        ..Default::default()
    };
    let error = parse_lml_with_bounds(
        "class A { attribute x, String { default: [1, 2, 3] } }",
        &collection_bounds,
    )
    .unwrap_err();
    assert_security(&error, CODE_MAX_COLLECTION_LENGTH);

    let recursion_bounds = LmlSecurityBounds {
        max_recursion_depth: 7,
        ..Default::default()
    };
    assert!(parse_lml_with_bounds(simple, &recursion_bounds).is_ok());
    let error = parse_lml_with_bounds(
        "class A { attribute x, String { default: [[1]] } }",
        &recursion_bounds,
    )
    .unwrap_err();
    assert_security(&error, CODE_MAX_RECURSION_DEPTH);

    let tree_bounds = LmlSecurityBounds {
        max_tree_depth: 1,
        ..Default::default()
    };
    let error = parse_lml_with_bounds(simple, &tree_bounds).unwrap_err();
    assert_security(&error, CODE_MAX_TREE_DEPTH);

    let node_bounds = LmlSecurityBounds {
        max_nodes: 2,
        ..Default::default()
    };
    let error = parse_lml_with_bounds(simple, &node_bounds).unwrap_err();
    assert_security(&error, CODE_MAX_NODES);
}

#[test]
fn transfers_enforce_bounds_before_document_materialization() {
    let document_json = r#"{"classes":[{"name":"A"},{"name":"B"}]}"#;

    let input_bounds = LmlSecurityBounds {
        max_input_bytes: 4,
        ..Default::default()
    };
    assert_security(
        &from_json_with_bounds(document_json, &input_bounds).unwrap_err(),
        CODE_MAX_INPUT_BYTES,
    );
    assert_security(
        &from_yaml_with_bounds("classes: []\n", &input_bounds).unwrap_err(),
        CODE_MAX_INPUT_BYTES,
    );
    assert_security(
        &from_xml_with_bounds("<document/>", &input_bounds).unwrap_err(),
        CODE_MAX_INPUT_BYTES,
    );

    let depth_bounds = LmlSecurityBounds {
        max_tree_depth: 2,
        ..Default::default()
    };
    assert_security(
        &from_json_with_bounds(document_json, &depth_bounds).unwrap_err(),
        CODE_MAX_TREE_DEPTH,
    );
    assert_security(
        &from_yaml_with_bounds("classes:\n- name: A\n", &depth_bounds).unwrap_err(),
        CODE_MAX_TREE_DEPTH,
    );
    assert_security(
        &from_xml_with_bounds("<document><class/></document>", &depth_bounds).unwrap_err(),
        CODE_MAX_TREE_DEPTH,
    );

    let collection_bounds = LmlSecurityBounds {
        max_collection_length: 1,
        ..Default::default()
    };
    assert_security(
        &from_json_with_bounds(document_json, &collection_bounds).unwrap_err(),
        CODE_MAX_COLLECTION_LENGTH,
    );
    assert_security(
        &from_yaml_with_bounds("classes:\n- name: A\n- name: B\n", &collection_bounds).unwrap_err(),
        CODE_MAX_COLLECTION_LENGTH,
    );
    assert_security(
        &from_xml_with_bounds("<document><class/><class/></document>", &collection_bounds)
            .unwrap_err(),
        CODE_MAX_COLLECTION_LENGTH,
    );

    let recursion_bounds = LmlSecurityBounds {
        max_recursion_depth: 1,
        ..Default::default()
    };
    assert_security(
        &from_json_with_bounds(r#"{"classes":[{}]}"#, &recursion_bounds).unwrap_err(),
        CODE_MAX_RECURSION_DEPTH,
    );
    assert_security(
        &from_yaml_with_bounds("classes:\n- name: A\n", &recursion_bounds).unwrap_err(),
        CODE_MAX_RECURSION_DEPTH,
    );

    // Within the override, the same document materializes normally.
    let permissive = LmlSecurityBounds {
        max_input_bytes: 4096,
        ..Default::default()
    };
    assert!(from_json_with_bounds(document_json, &permissive).is_ok());
}

#[test]
fn runtime_and_codecs_enforce_bounds_before_hydration() {
    let source = r#"lml "1.0"

models Shop {
  class Item {
    attribute name, String
    attribute tags, String { cardinality 0..n }
    attribute child, Item
  }
}
grammar g {
  max_input_bytes 512
  max_collection_length 4
}
"#;
    let runtime = LmlRuntime::from_lml(source).unwrap();
    let bounds = runtime.grammar_bounds("g").unwrap();
    assert_eq!(bounds.max_input_bytes, 512);
    assert_eq!(bounds.max_collection_length, 4);
    assert_eq!(bounds.max_tree_depth, DEFAULT_MAX_TREE_DEPTH);
    assert_eq!(runtime.grammar("g").unwrap().bounds, *bounds);

    let codec = runtime.codec("Item").unwrap();
    assert!(codec.from_json(r#"{"name":"a"}"#).is_ok());

    let input_bounds = LmlSecurityBounds {
        max_input_bytes: 4,
        ..Default::default()
    };
    assert_security(
        &codec
            .clone()
            .with_bounds(input_bounds.clone())
            .from_json(r#"{"name":"a"}"#)
            .unwrap_err(),
        CODE_MAX_INPUT_BYTES,
    );

    let collection_bounds = LmlSecurityBounds {
        max_collection_length: 1,
        ..Default::default()
    };
    assert_security(
        &codec
            .clone()
            .with_bounds(collection_bounds)
            .from_json(r#"{"tags":["a","b"]}"#)
            .unwrap_err(),
        CODE_MAX_COLLECTION_LENGTH,
    );

    let tree_bounds = LmlSecurityBounds {
        max_tree_depth: 2,
        ..Default::default()
    };
    assert_security(
        &codec
            .clone()
            .with_bounds(tree_bounds)
            .from_json(r#"{"child":{"child":{}}}"#)
            .unwrap_err(),
        CODE_MAX_TREE_DEPTH,
    );

    let recursion_bounds = LmlSecurityBounds {
        max_recursion_depth: 1,
        ..Default::default()
    };
    assert_security(
        &codec
            .clone()
            .with_bounds(recursion_bounds)
            .from_json(r#"{"child":{"child":{}}}"#)
            .unwrap_err(),
        CODE_MAX_RECURSION_DEPTH,
    );

    // XML codec bounds are checked on the input text before the heap-bounded
    // executor materializes anything.
    let xml_depth_bounds = LmlSecurityBounds {
        max_tree_depth: 1,
        ..Default::default()
    };
    assert_security(
        &codec
            .clone()
            .with_bounds(xml_depth_bounds)
            .from_xml("<Item><child><name>x</name></child></Item>")
            .unwrap_err(),
        CODE_MAX_TREE_DEPTH,
    );
    assert_security(
        &codec
            .clone()
            .with_bounds(input_bounds)
            .from_xml("<Item/>")
            .unwrap_err(),
        CODE_MAX_INPUT_BYTES,
    );

    // Recursive runtime hydration is bounded by max_recursion_depth.
    let nested = LmlRuntime::from_lml(
        "instance \"a\" {\n  instance \"b\" {\n    instance \"c\" {\n    }\n  }\n}\n",
    )
    .unwrap();
    assert!(nested.try_hydrate("a").unwrap().is_some());
    let shallow = LmlSecurityBounds {
        max_recursion_depth: 2,
        ..Default::default()
    };
    let error = nested.try_hydrate_with_bounds("a", &shallow).unwrap_err();
    assert_security(&error, CODE_MAX_RECURSION_DEPTH);
    let deep_enough = LmlSecurityBounds {
        max_recursion_depth: 4,
        ..Default::default()
    };
    assert!(nested
        .try_hydrate_with_bounds("a", &deep_enough)
        .unwrap()
        .is_some());
}
