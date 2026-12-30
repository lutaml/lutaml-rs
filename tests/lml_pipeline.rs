//! Integration tests for the native LML document graph, JSON/YAML/XML
//! transfers, canonical formatter, `.lml` parser, and pure-LML runtime.

use lutaml_rs::lml::runtime::load as runtime_load;
use lutaml_rs::lml::*;
use serde_json::Value;
use std::collections::BTreeMap;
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

fn rs3001_names() -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(fixture_path("rs3001"))
        .unwrap()
        .filter_map(|entry| {
            let path = entry.ok()?.path();
            (path.extension()?.to_str()? == "lml")
                .then(|| path.file_name().unwrap().to_string_lossy().into_owned())
        })
        .collect();
    names.sort();
    names
}

#[test]
fn rs3001_corpus_roundtrips_byte_for_byte_with_ruby_goldens() {
    let names = rs3001_names();
    assert_eq!(names.len(), 26, "the vendored RS 3001 corpus is complete");

    for name in names {
        let source = read_fixture(&format!("rs3001/{name}"));
        let document =
            parse_lml(&source).unwrap_or_else(|error| panic!("cannot parse {name}: {error}"));

        // Canonical formatter byte identity and idempotence.
        let canonical = format_canonical(&document);
        assert_eq!(
            canonical,
            read_fixture(&format!("expected_canonical/{name}")),
            "canonical bytes for {name}"
        );
        let reparsed = parse_lml(&canonical)
            .unwrap_or_else(|error| panic!("cannot reparse canonical {name}: {error}"));
        assert_eq!(
            format_canonical(&reparsed),
            canonical,
            "canonical idempotence for {name}"
        );
        assert_eq!(
            reparsed.semantic_value(),
            document.semantic_value(),
            "canonical graph roundtrip for {name}"
        );

        // JSON transfer byte identity, fixed point and graph roundtrip.
        let json = to_json(&document).unwrap();
        assert_eq!(
            json,
            read_fixture(&format!("expected_json/{name}.json")),
            "JSON bytes for {name}"
        );
        let from_json_doc = from_json(&json).unwrap();
        assert_eq!(
            from_json_doc.semantic_value(),
            document.semantic_value(),
            "JSON graph roundtrip for {name}"
        );
        assert_eq!(to_json(&from_json_doc).unwrap(), json);
        assert_eq!(
            format_canonical(&from_json_doc),
            canonical,
            "JSON reload canonical bytes for {name}"
        );

        // YAML transfer roundtrip and fixed point.
        let yaml = to_yaml(&document).unwrap();
        let from_yaml_doc = from_yaml(&yaml)
            .unwrap_or_else(|error| panic!("cannot read YAML transfer for {name}: {error}"));
        assert_eq!(
            from_yaml_doc.semantic_value(),
            document.semantic_value(),
            "YAML graph roundtrip for {name}"
        );
        assert_eq!(to_yaml(&from_yaml_doc).unwrap(), yaml);
        assert_eq!(format_canonical(&from_yaml_doc), canonical);

        // XML transfer byte identity, fixed point and graph roundtrip.
        let xml = to_xml(&document).unwrap();
        assert_eq!(
            xml,
            read_fixture(&format!("expected_xml/{name}.xml")),
            "XML bytes for {name}"
        );
        let from_xml_doc = from_xml(&xml)
            .unwrap_or_else(|error| panic!("cannot read XML transfer for {name}: {error}"));
        assert_eq!(
            from_xml_doc.semantic_value(),
            document.semantic_value(),
            "XML graph roundtrip for {name}"
        );
        assert_eq!(to_xml(&from_xml_doc).unwrap(), xml);
        assert_eq!(format_canonical(&from_xml_doc), canonical);
    }
}

#[test]
fn shop_model_transfers_match_ruby_bytes_and_prefix_options() {
    let source = read_fixture("shop/shop.lml");
    let document = parse_lml(&source).unwrap();

    assert_eq!(
        format_canonical(&document),
        read_fixture("shop/expected.lml")
    );
    assert_eq!(
        to_json(&document).unwrap(),
        read_fixture("shop/expected.json")
    );
    assert_eq!(
        to_xml(&document).unwrap(),
        read_fixture("shop/expected.xml")
    );
    assert_eq!(
        to_xml_with_prefix(&document, None).unwrap(),
        read_fixture("shop/expected_default.xml")
    );
    assert_eq!(
        to_xml_with_prefix(&document, Some("other")).unwrap(),
        read_fixture("shop/expected_other.xml")
    );

    // A different prefix or default namespace decodes to the same graph.
    for xml in [
        to_xml(&document).unwrap(),
        to_xml_with_prefix(&document, None).unwrap(),
        to_xml_with_prefix(&document, Some("other")).unwrap(),
    ] {
        let decoded = from_xml(&xml).unwrap();
        assert_eq!(decoded.semantic_value(), document.semantic_value());
        assert_eq!(
            format_canonical(&decoded),
            read_fixture("shop/expected.lml")
        );
    }

    let json = to_json(&document).unwrap();
    let from_json_doc = from_json(&json).unwrap();
    assert_eq!(from_json_doc.semantic_value(), document.semantic_value());
    assert_eq!(
        format_canonical(&from_json_doc),
        read_fixture("shop/expected.lml")
    );

    let yaml = to_yaml(&document).unwrap();
    let from_yaml_doc = from_yaml(&yaml).unwrap();
    assert_eq!(from_yaml_doc.semantic_value(), document.semantic_value());
    assert_eq!(
        format_canonical(&from_yaml_doc),
        read_fixture("shop/expected.lml")
    );

    assert!(read_fixture("shop/expected.xml").starts_with(
        "<lml:document xmlns:lml=\"https://www.lutaml.org/ns/lml\" lml_version=\"1.0\">"
    ));
    assert!(read_fixture("shop/expected_default.xml")
        .starts_with("<document xmlns=\"https://www.lutaml.org/ns/lml\""));
    assert!(read_fixture("shop/expected_other.xml")
        .starts_with("<other:document xmlns:other=\"https://www.lutaml.org/ns/lml\""));
}

#[test]
fn grammar_lens_blocks_parse_render_and_roundtrip() {
    for name in ["ini_block", "pubid_gb"] {
        let source = read_fixture(&format!("grammar_lens/{name}.lml"));
        let document = parse_lml(&source).unwrap();
        let canonical = format_canonical(&document);
        assert_eq!(
            canonical,
            read_fixture(&format!("grammar_lens/expected_{name}.lml")),
            "grammar canonical bytes for {name}"
        );
        assert_eq!(
            to_json(&document).unwrap(),
            read_fixture(&format!("grammar_lens/expected_{name}.json")),
            "grammar JSON bytes for {name}"
        );
        let reparsed = parse_lml(&canonical).unwrap();
        assert_eq!(format_canonical(&reparsed), canonical);

        let json = to_json(&document).unwrap();
        let yaml = to_yaml(&document).unwrap();
        let xml = to_xml(&document).unwrap();
        for decoded in [
            from_json(&json).unwrap(),
            from_yaml(&yaml).unwrap(),
            from_xml(&xml).unwrap(),
        ] {
            assert_eq!(decoded.semantic_value(), document.semantic_value());
        }
    }

    let ini = parse_lml(&read_fixture("grammar_lens/ini_block.lml")).unwrap();
    let grammar = &ini.grammars[0];
    assert_eq!(grammar.name.as_deref(), Some("ini"));
    assert_eq!(grammar.source.as_deref(), Some("ini.parg"));
    assert_eq!(grammar.root.as_deref(), Some("main"));
    assert_eq!(
        grammar.rule_bindings(),
        vec![
            ("section".to_string(), "Section".to_string()),
            ("setting".to_string(), "Setting".to_string()),
        ]
    );
    assert_eq!(
        grammar.put_templates(),
        vec![
            ("sections".to_string(), "[{name}]\n".to_string()),
            ("settings".to_string(), "{key} = {value}\n".to_string()),
        ]
    );

    let pubid = parse_lml(&read_fixture("grammar_lens/pubid_gb.lml")).unwrap();
    assert_eq!(
        pubid.grammars[0].rule_bindings(),
        vec![("identifier".to_string(), "GbIdentifier".to_string())]
    );
    assert_eq!(pubid.grammars[0].put_templates().len(), 4);
}

#[test]
fn document_profiles_parse_projection_declarations_and_roundtrip() {
    let source = r#"lml "1.0"

profile math {
  projection mathml { target: "mathml" }
  projection svg {
    target: "svg"
  }
}

profile iso-standard {
  class Section.Foreword {
    role: section
    content: {
      title: region(iso-standard.foreword)
    }
  }
  projection clause-html { target: "html" }
}

models Math {
  class Formula { attribute body, String }
}
"#;
    let document = parse_lml(source).unwrap();
    assert_eq!(document.profiles.len(), 2);

    let math = &document.profiles[0];
    assert_eq!(math.name.as_deref(), Some("math"));
    assert_eq!(math.projections.len(), 2);
    assert_eq!(math.projections[0].name.as_deref(), Some("mathml"));
    assert_eq!(math.projections[0].target.as_deref(), Some("mathml"));
    assert_eq!(math.projections[1].name.as_deref(), Some("svg"));
    assert_eq!(math.projections[1].target.as_deref(), Some("svg"));

    let iso_standard = &document.profiles[1];
    assert_eq!(iso_standard.name.as_deref(), Some("iso-standard"));
    assert_eq!(iso_standard.projections.len(), 1);
    assert_eq!(
        iso_standard.projections[0].name.as_deref(),
        Some("clause-html")
    );
    assert_eq!(iso_standard.projections[0].target.as_deref(), Some("html"));

    let runtime = LmlRuntime::from_lml(source).unwrap();
    assert_eq!(runtime.model().profiles.len(), 2);
    assert_eq!(runtime.model().profiles[0].name, "math");
    assert_eq!(
        runtime.model().profiles[0].projections,
        vec![
            CompiledProjection {
                name: "mathml".into(),
                target: "mathml".into(),
            },
            CompiledProjection {
                name: "svg".into(),
                target: "svg".into(),
            },
        ]
    );
    let iso_profile = runtime.profile("iso-standard").unwrap();
    assert_eq!(iso_profile.projections.len(), 1);
    assert_eq!(iso_profile.projections[0].name, "clause-html");
    assert_eq!(iso_profile.projections[0].target, "html");

    let canonical = format_canonical(&document);
    assert!(canonical.contains("profile math {"), "{canonical}");
    assert!(
        canonical.contains("  projection mathml { target: \"mathml\" }"),
        "{canonical}"
    );
    assert!(canonical.contains("profile iso-standard {"), "{canonical}");
    let reparsed = parse_lml(&canonical).unwrap();
    assert_eq!(reparsed.semantic_value(), document.semantic_value());
    assert_eq!(format_canonical(&reparsed), canonical);

    let json = to_json(&document).unwrap();
    let yaml = to_yaml(&document).unwrap();
    let xml = to_xml(&document).unwrap();
    for decoded in [
        from_json(&json).unwrap(),
        from_yaml(&yaml).unwrap(),
        from_xml(&xml).unwrap(),
    ] {
        assert_eq!(decoded.semantic_value(), document.semantic_value());
        assert_eq!(decoded.profiles.len(), 2);
        assert_eq!(
            decoded.profiles[0].projections[1].target.as_deref(),
            Some("svg")
        );
    }
}

#[test]
fn canonical_formatter_quoting_numbers_comments_and_definitions() {
    // Float formatting mirrors Ruby's canonical formatter quirks, including
    // the exponent expansion and its trailing zero for small values.
    let cases = [
        (
            "instance X { a = 0.0000000001 }",
            "instance X {\n  a = 0.00000000010\n}\n",
        ),
        ("instance X { a = 1.50 }", "instance X {\n  a = 1.5\n}\n"),
        ("instance X { a = 100.0 }", "instance X {\n  a = 100.0\n}\n"),
        (
            "instance X { a = 0.00001 }",
            "instance X {\n  a = 0.000010\n}\n",
        ),
        ("instance X { a = -0.0 }", "instance X {\n  a = -0.0\n}\n"),
    ];
    for (source, expected) in cases {
        let document = parse_lml(source).unwrap();
        let canonical = format_canonical(&document);
        assert_eq!(canonical, expected, "source: {source}");
        let reparsed = parse_lml(&canonical).unwrap();
        assert_eq!(format_canonical(&reparsed), canonical);
        let original_value = document.instance.as_ref().unwrap().attributes[0]
            .value
            .as_ref()
            .unwrap()
            .as_value()
            .as_f64()
            .unwrap();
        let reparsed_value = reparsed.instance.as_ref().unwrap().attributes[0]
            .value
            .as_ref()
            .unwrap()
            .as_value()
            .as_f64()
            .unwrap();
        assert_eq!(original_value, reparsed_value, "source: {source}");
    }

    // Values that would re-parse as other literals stay quoted.
    let source = r#"instance X {
  a = "null"
  b = "01"
  c = "2dCi9o"
  d = "0x10"
  e = "1.50"
  f = "true"
  g = "with space"
  h = "quote\"x"
  i = "back\\slash"
  j = "üñï🎨"
}"#;
    let document = parse_lml(source).unwrap();
    let canonical = format_canonical(&document);
    for expected in [
        "a = \"null\"",
        "b = \"01\"",
        "c = \"2dCi9o\"",
        "d = \"0x10\"",
        "e = \"1.50\"",
        "f = \"true\"",
        "g = \"with space\"",
        "h = \"quote\\\"x\"",
        "i = \"back\\\\slash\"",
        "j = \"üñï🎨\"",
    ] {
        assert!(
            canonical.contains(expected),
            "missing {expected} in {canonical}"
        );
    }
    let reparsed = parse_lml(&canonical).unwrap();
    assert_eq!(format_canonical(&reparsed), canonical);
    let values: Vec<_> = reparsed
        .instance
        .unwrap()
        .attributes
        .into_iter()
        .map(|attribute| attribute.value.unwrap().as_str().unwrap().to_string())
        .collect();
    assert_eq!(
        values,
        vec![
            "null",
            "01",
            "2dCi9o",
            "0x10",
            "1.50",
            "true",
            "with space",
            "quote\"x",
            "back\\slash",
            "üñï🎨"
        ]
    );

    // A quoted key with a trailing colon keeps the colon as content.
    let document = parse_lml(r#"instance X { "key:" = "v" }"#).unwrap();
    let canonical = format_canonical(&document);
    assert!(canonical.contains("\"key:\" = \"v\""), "{canonical}");
    let reparsed = parse_lml(&canonical).unwrap();
    let attribute = &reparsed.instance.unwrap().attributes[0];
    assert_eq!(attribute.name.as_deref(), Some("key:"));
    assert_eq!(attribute.value, Some(LmlLiteral::string("v")));

    // A signed number is read as a number.
    let signed = parse_lml("instance X { v = -618435539813391527 }").unwrap();
    let attribute = &signed.instance.as_ref().unwrap().attributes[0];
    assert_eq!(
        attribute.value.as_ref().unwrap().as_value().to_string(),
        "-618435539813391527"
    );
    assert!(format_canonical(&signed).contains("v = -618435539813391527"));

    // Comments, empty comments, and multi-line definition blocks keep their
    // escaped braces through a canonical round trip.
    let source = "lml \"1.0\"\n\n** top\n\n*|block\ncomment|*\n\nclass A {\n  ** inner\n  **\n  definition {\n    line one\n    uses \\{braces\\}\n  }\n  attribute x, String\n}\n";
    let document = parse_lml(source).unwrap();
    assert_eq!(document.comments, vec!["top", "block\ncomment"]);
    assert_eq!(document.classes[0].comments, vec!["inner", ""]);
    assert_eq!(
        document.classes[0].definition.as_deref(),
        Some("line one\nuses {braces}")
    );
    let canonical = format_canonical(&document);
    assert!(canonical.contains("** top"));
    assert!(canonical.contains("*|block\ncomment|*"));
    assert!(canonical.contains("  ** inner"));
    assert!(canonical.contains("\\{braces\\}"));
    let reparsed = parse_lml(&canonical).unwrap();
    assert_eq!(reparsed.comments, document.comments);
    assert_eq!(reparsed.classes[0].comments, document.classes[0].comments);
    assert_eq!(
        reparsed.classes[0].definition,
        document.classes[0].definition
    );
    assert_eq!(format_canonical(&reparsed), canonical);
}

#[test]
fn typed_literals_references_and_empty_values_survive_transfers() {
    let source = r#"instance X {
  a = null
  b = ""
  c = []
  d = [1, "1", false, null]
  e = ref:(Glazes.blue)
  f = { k = 1, s = "1", b = false, n = null }
}"#;
    let document = parse_lml(source).unwrap();
    let attributes = &document.instance.as_ref().unwrap().attributes;
    let by_name: BTreeMap<&str, &LmlAttribute> = attributes
        .iter()
        .map(|attribute| (attribute.name_str(), attribute))
        .collect();

    assert_eq!(by_name["a"].value, None);
    assert_eq!(by_name["a"].r#type.as_deref(), Some("Null"));
    assert_eq!(by_name["b"].value, Some(LmlLiteral::string("")));
    assert_eq!(by_name["b"].r#type.as_deref(), Some("String"));
    assert_eq!(by_name["c"].value, Some(LmlLiteral::array(Vec::new())));
    assert_eq!(by_name["c"].r#type.as_deref(), Some("String[]"));
    let list = by_name["d"].value.as_ref().unwrap().as_array().unwrap();
    assert_eq!(list.len(), 4);
    assert_eq!(list[0], Value::from(1));
    assert_eq!(list[1], Value::String("1".into()));
    assert_eq!(list[2], Value::Bool(false));
    assert_eq!(list[3], Value::Null);
    assert_eq!(by_name["d"].r#type.as_deref(), Some("Null[]"));
    assert_eq!(by_name["e"].reference(), Some("Glazes.blue"));
    let map = by_name["f"].value.as_ref().unwrap().as_object().unwrap();
    assert_eq!(map["k"], Value::from(1));
    assert_eq!(map["s"], Value::String("1".into()));
    assert_eq!(map["b"], Value::Bool(false));
    assert_eq!(map["n"], Value::Null);

    // Reference literal from fixture 13 is typed before and after each transfer.
    let reference_doc =
        parse_lml(&read_fixture("rs3001/13_instances_collection_refs.lml")).unwrap();
    let tile = reference_doc
        .instances
        .as_ref()
        .unwrap()
        .instances
        .iter()
        .find(|instance| instance.name.as_deref() == Some("tile_002"))
        .unwrap();
    assert_eq!(tile.attributes[0].reference(), Some("Glazes.blue_matte"));
    let typed_reference = tile.attributes[0].typed_reference().unwrap();
    assert_eq!(typed_reference.path(), "Glazes.blue_matte");
    assert_eq!(typed_reference.segments(), vec!["Glazes", "blue_matte"]);
    assert_eq!(
        typed_reference.to_literal(),
        LmlLiteral::reference("Glazes.blue_matte")
    );
    assert_eq!(
        by_name["e"].typed_reference().unwrap().path(),
        "Glazes.blue"
    );

    let json = to_json(&document).unwrap();
    let yaml = to_yaml(&document).unwrap();
    let xml = to_xml(&document).unwrap();
    for decoded in [
        from_json(&json).unwrap(),
        from_yaml(&yaml).unwrap(),
        from_xml(&xml).unwrap(),
    ] {
        assert_eq!(decoded.semantic_value(), document.semantic_value());
        let decoded_attributes = &decoded.instance.as_ref().unwrap().attributes;
        let decoded_by_name: BTreeMap<&str, &LmlAttribute> = decoded_attributes
            .iter()
            .map(|attribute| (attribute.name_str(), attribute))
            .collect();
        assert_eq!(decoded_by_name["a"].value, None);
        assert_eq!(decoded_by_name["b"].value, Some(LmlLiteral::string("")));
        assert_eq!(decoded_by_name["c"].value, Some(LmlLiteral::array(vec![])));
        assert_eq!(decoded_by_name["e"].reference(), Some("Glazes.blue"));
        let map = decoded_by_name["f"]
            .value
            .as_ref()
            .unwrap()
            .as_object()
            .unwrap();
        assert_eq!(map["k"], Value::from(1));
        assert_eq!(map["s"], Value::String("1".into()));
        assert_eq!(map["b"], Value::Bool(false));
        assert_eq!(map["n"], Value::Null);
        let list = decoded_by_name["d"]
            .value
            .as_ref()
            .unwrap()
            .as_array()
            .unwrap();
        assert_eq!(
            list,
            &[
                Value::from(1),
                Value::String("1".into()),
                Value::Bool(false),
                Value::Null
            ]
        );
    }

    // A typed reference survives every transfer as a typed reference.
    let json = to_json(&reference_doc).unwrap();
    let yaml = to_yaml(&reference_doc).unwrap();
    let xml = to_xml(&reference_doc).unwrap();
    for decoded in [
        from_json(&json).unwrap(),
        from_yaml(&yaml).unwrap(),
        from_xml(&xml).unwrap(),
    ] {
        let tile = decoded
            .instances
            .as_ref()
            .unwrap()
            .instances
            .iter()
            .find(|instance| instance.name.as_deref() == Some("tile_002"))
            .unwrap();
        assert_eq!(tile.attributes[0].reference(), Some("Glazes.blue_matte"));
    }
}

#[test]
fn empty_string_entries_lists_and_model_versions_survive_all_transfers() {
    let document = LmlDocument {
        lml_version: Some("1.0".into()),
        comments: vec!["".into(), "a\nb".into()],
        requires: vec!["".into()],
        include_paths: vec!["".into()],
        groups: vec![LmlGroup {
            id: Some("g".into()),
            values: vec!["".into()],
            groups: vec![LmlGroup {
                id: Some("inner".into()),
                values: vec![],
                groups: vec![],
            }],
        }],
        fidelity: Some(LmlFidelity {
            hide_members: Some(false),
            hide_other_classes: Some(true),
        }),
        show_filter: Some(LmlViewFilter {
            entity_names: vec!["".into()],
        }),
        hide_filter: Some(LmlViewFilter {
            entity_names: vec!["X".into()],
        }),
        model_versions: vec![
            ("My Model".into(), "1".into()),
            ("2024Model".into(), "1.0".into()),
            ("A & \"B\" <C>".into(), "2&3".into()),
            ("ns:Model".into(), "".into()),
        ],
        view_imports: vec![LmlViewImport {
            path: Some("".into()),
        }],
        classes: vec![LmlUmlClass {
            name: Some("A".into()),
            stereotype: vec!["".into()],
            nested_classifier: vec!["".into()],
            visibility: "public".into(),
            comments: vec!["".into()],
            ..Default::default()
        }],
        packages: vec![LmlPackage {
            name: Some("P".into()),
            contents: vec!["".into()],
            visibility: "public".into(),
            ..Default::default()
        }],
        ..Default::default()
    };

    let json = to_json(&document).unwrap();
    let yaml = to_yaml(&document).unwrap();
    let xml = to_xml(&document).unwrap();

    assert!(xml.contains("<lml:comment/>"));
    assert!(xml.contains("<lml:require/>"));
    assert!(xml.contains("<lml:include/>"));
    assert!(xml.contains("<lml:value/>"));
    assert!(xml.contains("<lml:entity_name/>"));
    assert!(xml.contains("name=\"A &amp; &quot;B&quot; &lt;C&gt;\""));
    assert!(xml.contains("<lml:version name=\"ns:Model\"></lml:version>"));

    for decoded in [
        from_json(&json).unwrap(),
        from_yaml(&yaml).unwrap(),
        from_xml(&xml).unwrap(),
    ] {
        assert_eq!(decoded.semantic_value(), document.semantic_value());
        assert_eq!(decoded.comments, vec!["".to_string(), "a\nb".to_string()]);
        assert_eq!(decoded.requires, vec!["".to_string()]);
        assert_eq!(decoded.include_paths, vec!["".to_string()]);
        assert_eq!(decoded.groups[0].values, vec!["".to_string()]);
        assert_eq!(
            decoded.show_filter.as_ref().unwrap().entity_names,
            vec!["".to_string()]
        );
        assert_eq!(
            decoded.model_versions,
            vec![
                ("My Model".to_string(), "1".to_string()),
                ("2024Model".to_string(), "1.0".to_string()),
                ("A & \"B\" <C>".to_string(), "2&3".to_string()),
                ("ns:Model".to_string(), "".to_string()),
            ]
        );
        assert_eq!(decoded.classes[0].stereotype, vec!["".to_string()]);
        assert_eq!(decoded.classes[0].nested_classifier, vec!["".to_string()]);
        assert_eq!(decoded.packages[0].contents, vec!["".to_string()]);
        assert_eq!(decoded.fidelity, document.fidelity);
    }

    // XML prefix variants keep the same graph.
    for prefix in [None, Some("other")] {
        let xml = to_xml_with_prefix(&document, prefix).unwrap();
        let decoded = from_xml(&xml).unwrap();
        assert_eq!(decoded.semantic_value(), document.semantic_value());
    }
}

#[test]
fn populated_graph_covers_every_node_kind_and_transfers_cleanly() {
    let input = read_fixture("populated/populated.json");
    let document = from_json(&input).unwrap();

    // JSON fixed point is byte-identical to the pinned Ruby producer bytes.
    assert_eq!(to_json(&document).unwrap(), input);

    // Every model layer field is present and typed.
    assert_eq!(document.name.as_deref(), Some("Shop"));
    assert_eq!(
        document.model_versions,
        vec![
            ("Shop".to_string(), "2.0".to_string()),
            ("Inventory View".to_string(), "".to_string()),
        ]
    );
    assert_eq!(document.groups[0].groups[0].values, vec!["".to_string()]);
    assert_eq!(
        document.fidelity.as_ref().unwrap().hide_other_classes,
        Some(true)
    );
    assert_eq!(document.comments, vec!["Inventory model", ""]);
    assert_eq!(document.requires, vec!["inventory.lml", ""]);
    assert_eq!(document.include_paths, vec!["storage.lml", ""]);
    assert_eq!(
        document.show_filter.as_ref().unwrap().entity_names,
        vec!["Item", "Stock"]
    );
    assert_eq!(
        document.hide_filter.as_ref().unwrap().entity_names,
        vec![""]
    );
    assert_eq!(document.view_imports.len(), 1);

    let item = document
        .classes
        .iter()
        .find(|class| class.name.as_deref() == Some("Item"))
        .unwrap();
    assert_eq!(item.parent_class.as_deref(), Some("Base"));
    assert!(item.is_abstract);
    assert_eq!(item.comments, vec!["First", "", "Last"]);
    assert_eq!(item.operations.len(), 1);
    assert_eq!(item.operations[0].owned_parameter[0].direction, "inout");
    assert_eq!(item.operations[0].owned_parameter[1].direction, "out");
    assert_eq!(item.constraints.len(), 1);
    assert_eq!(item.constraints[0].body.as_deref(), Some("count > 0"));
    assert_eq!(item.associations.len(), 1);
    assert_eq!(
        item.associations[0]
            .owner_end_cardinality
            .as_ref()
            .unwrap()
            .min
            .as_deref(),
        Some("1")
    );
    assert_eq!(
        item.associations[0]
            .action
            .as_ref()
            .unwrap()
            .verb
            .as_deref(),
        Some("stores")
    );
    let attribute = &item.attributes[0];
    assert_eq!(attribute.visibility, "private");
    assert_eq!(attribute.value_set, vec!["A", "", "B"]);
    let value = attribute.value.as_ref().unwrap().as_array().unwrap();
    assert_eq!(
        value,
        &[
            Value::from(1),
            Value::String("1".into()),
            Value::Bool(false),
            Value::Null
        ]
    );
    assert_eq!(
        attribute.attributes[0].value,
        Some(LmlLiteral::array(vec![]))
    );
    assert_eq!(attribute.instances[0].name.as_deref(), Some("detail"));
    assert_eq!(
        attribute.instances[0].template[0].name.as_deref(),
        Some("tpl")
    );
    assert_eq!(item.serialization_mappings.len(), 1);
    assert_eq!(
        item.serialization_mappings[0].element_name.as_deref(),
        Some("item")
    );
    assert_eq!(
        item.xml_namespace.as_ref().unwrap().uri.as_deref(),
        Some("urn:example:stock")
    );
    assert_eq!(item.derived_fields[0].name.as_deref(), Some("urn"));

    let enumeration = &document.enums[0];
    assert_eq!(enumeration.name.as_deref(), Some("Grade"));
    assert_eq!(enumeration.member_fields.len(), 1);
    assert_eq!(enumeration.from_table_name.as_deref(), Some("grades"));
    assert_eq!(enumeration.values.len(), 2);
    assert_eq!(document.packages[0].default_string_formats.len(), 1);
    assert_eq!(
        document.diagrams[0].package_name.as_deref(),
        Some("Storage")
    );
    assert_eq!(document.primitives[0].keyword, "scalar");

    let collection = document.instances.as_ref().unwrap();
    assert_eq!(collection.name.as_deref(), Some("Catalog"));
    assert_eq!(collection.imports.len(), 1);
    assert_eq!(collection.exports.len(), 1);
    assert_eq!(collection.collections.len(), 1);
    assert_eq!(collection.collections[0].includes, vec!["main_item", ""]);
    assert_eq!(collection.collections[0].validations.len(), 2);
    assert_eq!(collection.instances[0].parent.as_deref(), Some("root_item"));
    assert_eq!(
        collection.instances[0].attributes[1].reference(),
        Some("Catalog.main_item")
    );
    assert_eq!(collection.instances[0].template.len(), 1);
    let grammar = &document.grammars[0];
    assert_eq!(grammar.name.as_deref(), Some("ini"));
    assert_eq!(
        grammar.rule_bindings(),
        vec![("section".to_string(), "Section".to_string())]
    );
    assert_eq!(grammar.put_templates()[0].1, "[{name}]\n");
    assert_eq!(document.serialization_mappings.len(), 1);

    // Canonical rendering is deterministic and a fixed point.
    let canonical = format_canonical(&document);
    assert_eq!(format_canonical(&document), canonical);
    assert_eq!(format_canonical(&parse_lml(&canonical).unwrap()), canonical);
    assert!(canonical.contains("grammar ini {"));
    assert!(canonical.contains("mapping xml Item {"));
    // The Ruby-produced canonical text for the same graph parses into the
    // native document graph and canonicalizes to a stable fixed point.
    let ruby_canonical = read_fixture("populated/expected.lml");
    let ruby_document = parse_lml(&ruby_canonical).unwrap();
    assert_eq!(ruby_document.associations.len(), 1);
    assert_eq!(
        ruby_document.instances.as_ref().unwrap().name.as_deref(),
        Some("Catalog")
    );
    assert_eq!(ruby_document.view_imports.len(), 2);
    let ruby_rendered = format_canonical(&ruby_document);
    assert_eq!(
        format_canonical(&parse_lml(&ruby_rendered).unwrap()),
        ruby_rendered
    );
    assert!(ruby_rendered.contains("association storedAt {"));
    assert!(ruby_rendered.contains("instances Catalog {"));
    assert!(ruby_rendered.contains("view Shop {"));

    // YAML and XML transfers preserve the graph and fixed-point text.
    let yaml = to_yaml(&document).unwrap();
    let from_yaml_doc = from_yaml(&yaml).unwrap();
    assert_eq!(from_yaml_doc.semantic_value(), document.semantic_value());
    assert_eq!(to_yaml(&from_yaml_doc).unwrap(), yaml);

    let xml = to_xml(&document).unwrap();
    let from_xml_doc = from_xml(&xml).unwrap();
    assert_eq!(from_xml_doc.semantic_value(), document.semantic_value());
    assert_eq!(to_xml(&from_xml_doc).unwrap(), xml);

    // The fully populated Ruby-produced XML parses and re-emits byte for byte.
    let expected_xml = read_fixture("populated/expected.xml");
    let from_expected = from_xml(&expected_xml).unwrap();
    assert_eq!(to_xml(&from_expected).unwrap(), expected_xml);
    assert_eq!(
        from_expected
            .classes
            .iter()
            .find(|c| c.name.as_deref() == Some("Item"))
            .unwrap()
            .attributes
            .len(),
        1
    );
    assert_eq!(
        from_expected.packages[0].default_string_formats[0]
            .artifact
            .as_deref(),
        Some("pubid/iso")
    );
}

#[test]
fn parse_positions_do_not_pollute_transfers() {
    let document = parse_lml(&read_fixture("rs3001/04_attribute_definition_form.lml")).unwrap();
    let document_position = document.position.as_ref().unwrap();
    assert_eq!(document_position.line, Some(1));
    assert_eq!(document_position.column, Some(6));
    assert_eq!(document_position.length, Some(3));

    let class = &document.classes[0];
    let class_position = class.position.as_ref().unwrap();
    assert_eq!(class_position.line, Some(4));
    assert_eq!(class_position.column, Some(9));
    assert_eq!(class_position.length, Some(6));

    let attribute_position = class.attributes[0].position.as_ref().unwrap();
    assert_eq!(attribute_position.line, Some(5));
    assert_eq!(attribute_position.column, Some(15));
    assert_eq!(attribute_position.length, Some(8));

    let json = to_json(&document).unwrap();
    let xml = to_xml(&document).unwrap();
    assert!(!json.contains("position"));
    assert!(!json.contains("\"line\""));
    assert!(!xml.contains("position"));
}

#[test]
fn pure_lml_runtime_loads_compiles_hydrates_and_writes_back() {
    // Compilation of a model document from LML text.
    let runtime = LmlRuntime::from_lml(&read_fixture("shop/shop.lml")).unwrap();
    assert_eq!(runtime.model().name.as_deref(), Some("Shop"));
    assert_eq!(
        runtime.model().versions.get("Shop").map(String::as_str),
        Some("2.0.0")
    );
    let item = runtime.class("Item").unwrap();
    assert_eq!(item.parent.as_deref(), Some("Base"));
    assert_eq!(
        item.attributes
            .iter()
            .map(|attribute| attribute.name.as_str())
            .collect::<Vec<_>>(),
        vec!["price", "kind", "sku", "note"]
    );
    let price = &item.attributes[0];
    assert_eq!(
        price.resolved_type,
        CompiledTypeRef::Collection(Box::new(CompiledTypeRef::Builtin("float".into())))
    );
    assert!(price.collection);
    assert_eq!(
        price.cardinality.as_ref().unwrap().max.as_deref(),
        Some("n")
    );
    assert!(!price.required);
    assert_eq!(item.attributes[1].values, vec!["a", "b"]);
    assert_eq!(item.attributes[2].pattern.as_deref(), Some("a[0-9]+"));
    assert_eq!(item.attributes[3].default, Some(LmlLiteral::string("none")));
    assert_eq!(
        runtime.enum_definition("Grade").unwrap().values,
        vec!["good", "ok"]
    );
    // Package members flatten into the compiled model.
    assert!(runtime.class("Bin").is_some());
    assert_eq!(runtime.enum_definition("Size").unwrap().values, vec!["s"]);
    assert_eq!(
        runtime.class("Bin").unwrap().attributes[0].resolved_type,
        CompiledTypeRef::Builtin("string".into())
    );
    let namespace = runtime.namespace("ShopNs").unwrap();
    assert_eq!(namespace.uri.as_deref(), Some("https://example.org/shop"));
    assert_eq!(namespace.prefix.as_deref(), Some("shop"));

    // Grammar lens metadata is exposed by the runtime.
    let grammar_runtime =
        LmlRuntime::from_lml(&read_fixture("grammar_lens/ini_block.lml")).unwrap();
    let grammar = grammar_runtime.grammar("ini").unwrap();
    assert_eq!(
        grammar.rule_bindings(),
        vec![
            ("section".to_string(), "Section".to_string()),
            ("setting".to_string(), "Setting".to_string()),
        ]
    );
    assert_eq!(
        grammar.put_templates()[0],
        ("sections".to_string(), "[{name}]\n".to_string())
    );

    // Instance hydration (named instances, references, definitions).
    let refs =
        LmlRuntime::from_lml(&read_fixture("rs3001/13_instances_collection_refs.lml")).unwrap();
    let blue = refs.hydrate("blue_matte").unwrap();
    assert_eq!(blue.type_name.as_deref(), Some("GlazeFormula"));
    assert_eq!(
        blue.attributes["components"]
            .value
            .as_ref()
            .unwrap()
            .as_array()
            .unwrap()
            .len(),
        2
    );
    let tile = refs.hydrate("tile_002").unwrap();
    assert_eq!(
        tile.attributes["glaze"].reference.as_deref(),
        Some("Glazes.blue_matte")
    );
    assert!(refs.hydrate("missing").is_none());
    assert_eq!(refs.hydrate_all().len(), 2);

    let defined =
        LmlRuntime::from_lml(&read_fixture("rs3001/19_top_level_instance_definition.lml")).unwrap();
    let studio = defined.hydrate("Studio").unwrap();
    assert_eq!(
        studio.definition.as_deref(),
        Some("Marie's studio in Paris.")
    );
    assert_eq!(
        studio.attributes["location"].value,
        Some(LmlLiteral::string("Paris"))
    );

    let value_runtime = LmlRuntime::from_lml(
        "instance Data { type ValidationChecks checks = [instance Iho::Check { dev_id = \"S1\" terminate = true }] }",
    )
    .unwrap();
    let data = &value_runtime.hydrate_all()[0];
    assert_eq!(
        data.attributes["type"].value,
        Some(LmlLiteral::string("ValidationChecks"))
    );
    let checks = &data.attributes["checks"];
    assert_eq!(checks.instances.len(), 1);
    assert_eq!(checks.instances[0].type_name.as_deref(), Some("Iho::Check"));
    assert_eq!(
        checks.instances[0].attributes["dev_id"].value,
        Some(LmlLiteral::string("S1"))
    );

    // Transfer constructors produce equivalent compiled models.
    let from_json_runtime = LmlRuntime::from_json(&read_fixture("shop/expected.json")).unwrap();
    assert_eq!(from_json_runtime.class("Item").unwrap().attributes.len(), 4);
    let from_xml_runtime = LmlRuntime::from_xml(&read_fixture("shop/expected.xml")).unwrap();
    assert_eq!(from_xml_runtime.class("Item").unwrap().attributes.len(), 4);
    let yaml = runtime.to_yaml().unwrap();
    let from_yaml_runtime = LmlRuntime::from_yaml(&yaml).unwrap();
    assert_eq!(from_yaml_runtime.class("Item").unwrap().attributes.len(), 4);

    // Writeback APIs and file loading.
    assert_eq!(runtime.to_lml(), format_canonical(runtime.document()));
    assert_eq!(
        runtime.to_json().unwrap(),
        read_fixture("shop/expected.json")
    );
    assert_eq!(runtime.to_xml().unwrap(), read_fixture("shop/expected.xml"));

    let base = format!("lutaml-rs-lml-pipeline-{}-writeback", std::process::id());
    let temp_dir = std::env::temp_dir();
    let paths = [
        temp_dir.join(format!("{base}.lml")),
        temp_dir.join(format!("{base}.json")),
        temp_dir.join(format!("{base}.yaml")),
        temp_dir.join(format!("{base}.xml")),
    ];
    runtime.write_lml(&paths[0]).unwrap();
    runtime.write_json(&paths[1]).unwrap();
    runtime.write_yaml(&paths[2]).unwrap();
    runtime.write_xml(&paths[3]).unwrap();

    let loaded = LmlRuntime::from_file(&paths[0]).unwrap();
    assert_eq!(loaded.class("Item").unwrap().name, "Item");
    assert_eq!(
        LmlDocument::from_file(&paths[0]).unwrap().name.as_deref(),
        Some("Shop")
    );
    assert_eq!(
        LmlDocument::from_lml("class Inline { attribute x, String }")
            .unwrap()
            .classes[0]
            .name
            .as_deref(),
        Some("Inline")
    );
    assert_eq!(
        std::fs::read_to_string(&paths[1]).unwrap(),
        read_fixture("shop/expected.json")
    );
    assert_eq!(
        std::fs::read_to_string(&paths[3]).unwrap(),
        read_fixture("shop/expected.xml")
    );
    assert!(
        LmlRuntime::from_yaml(&std::fs::read_to_string(&paths[2]).unwrap())
            .unwrap()
            .class("Item")
            .is_some()
    );
    assert_eq!(
        LmlRuntime::from_json(&std::fs::read_to_string(&paths[1]).unwrap())
            .unwrap()
            .class("Item")
            .unwrap()
            .attributes
            .len(),
        4
    );

    let loaded_by_path = runtime_load(&paths[0].to_string_lossy()).unwrap();
    assert_eq!(loaded_by_path.class("Item").unwrap().name, "Item");
    let loaded_by_text = runtime_load("class Inline { attribute x, String }").unwrap();
    assert_eq!(
        loaded_by_text.class("Inline").unwrap().attributes[0].name,
        "x"
    );

    for path in paths {
        let _ = std::fs::remove_file(path);
    }
}

#[test]
fn malformed_lml_and_transfers_return_structured_errors() {
    let parse_error = parse_lml("class Broken {").unwrap_err();
    assert_eq!(parse_error.kind, LmlErrorKind::Parse);
    assert!(parse_error.line.is_some());
    assert!(parse_error.column.is_some());
    assert!(parse_lml("@@@").is_err());

    let json_error = from_json("{not json").unwrap_err();
    assert_eq!(json_error.kind, LmlErrorKind::Transfer);

    let yaml_error = from_yaml("classes: [unterminated\n").unwrap_err();
    assert_eq!(yaml_error.kind, LmlErrorKind::Transfer);
    // Aliases are refused by the raw YAML adapter.
    let alias_error = from_yaml("classes: &a []\nother: *a\n").unwrap_err();
    assert_eq!(alias_error.kind, LmlErrorKind::Transfer);

    let xml_error = from_xml("<lml:document>").unwrap_err();
    assert_eq!(xml_error.kind, LmlErrorKind::Transfer);
    let wrong_root = from_xml("<foo/>").unwrap_err();
    assert_eq!(wrong_root.kind, LmlErrorKind::Transfer);
    let mismatched = from_xml("<lml:document></lml:other>").unwrap_err();
    assert_eq!(mismatched.kind, LmlErrorKind::Transfer);
}
