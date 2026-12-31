//! Tooling/diagnostics parity: capability probe, named refusal clauses,
//! parser diagnostic catalog, source offsets, and live-model diagnostics.

use lutaml_rs::graph::{Address, Operation};
use lutaml_rs::lml::capabilities::{
    capability, refusal, tooling_capabilities, tooling_refusals, REFUSAL_BINDING_PYTHON,
    REFUSAL_BINDING_RUBY, REFUSAL_CLI_LUTAML_LML_RUBY_HOST, REFUSAL_LIVE_TRANSFER_SPANS,
    REFUSAL_LIVE_UNSUPPORTED_SHAPE, REFUSAL_SCHEMA_MODEL_CLASSES, REFUSAL_SCHEMA_RELAXNG,
    REFUSAL_SCHEMA_UNSUPPORTED_OPTION, REFUSAL_SCHEMA_XSD,
};
use lutaml_rs::lml::live::LiveModel;
use lutaml_rs::lml::schema::{REFUSAL_DEFAULT_VALUE, REFUSAL_ENUM_FROM_TABLE};
use lutaml_rs::lml::{parse_lml, LmlErrorKind};

const TOOLING_DOC: &str = include_str!("../docs/parity/lml-tooling.adoc");

#[test]
fn capability_probe_reports_build_facts_and_matches_the_doc() {
    let capabilities = tooling_capabilities();
    let ids: Vec<&str> = capabilities.iter().map(|entry| entry.id.as_str()).collect();
    assert!(ids.contains(&"lml.include_resolution"));
    assert!(ids.contains(&"lml.include_manifest_sha256"));
    assert!(ids.contains(&"lml.schema.json"));
    assert!(ids.contains(&"lml.schema.yaml"));
    assert!(ids.contains(&"lml.live_models"));
    assert!(ids.contains(&"lml.source_spans"));
    assert_eq!(
        ids.len(),
        ids.iter().collect::<std::collections::BTreeSet<_>>().len()
    );

    let grammar = capability("lml.parser_diagnostics").unwrap();
    assert_eq!(grammar.available, cfg!(feature = "grammar"));
    assert_eq!(
        capability("lml.grammar_lens").unwrap().available,
        cfg!(feature = "grammar")
    );
    assert!(capability("lml.include_resolution").unwrap().available);
    assert!(capability("lml.schema.json").unwrap().available);
    assert!(capability("lml.cli.lutaml_lml_commands").unwrap().available);
    assert!(capability("lml.executor").unwrap().available);
    assert!(capability("lml.model_schema_lowering").unwrap().available);
    assert!(capability("lml.ruby_source_generator").unwrap().available);
    assert!(capability("lml.tooling_json").unwrap().available);
    assert!(!capability("binding.ruby.lml_tooling").unwrap().available);
    assert!(!capability("binding.python.lml_tooling").unwrap().available);
    assert!(capability("lml.no_such_capability").is_none());

    for entry in &capabilities {
        assert!(
            TOOLING_DOC.contains(&entry.id),
            "docs/parity/lml-tooling.adoc must document capability {}",
            entry.id
        );
    }

    // Capability records serialize deterministically for tooling probes.
    let json = serde_json::to_value(&capabilities).unwrap();
    assert!(json.is_array());
    assert_eq!(json[0]["id"], capabilities[0].id);
}

#[test]
fn refusal_clauses_are_named_unique_and_documented() {
    let refusals = tooling_refusals();
    let mut ids = std::collections::BTreeSet::new();
    for entry in &refusals {
        assert!(
            ids.insert(entry.id.clone()),
            "duplicate refusal {}",
            entry.id
        );
        assert!(
            TOOLING_DOC.contains(&entry.id),
            "undocumented refusal {}",
            entry.id
        );
        assert!(
            ["schema", "live", "cli", "binding"].contains(&entry.scope.as_str()),
            "invalid scope {} for {}",
            entry.scope,
            entry.id
        );
    }
    for id in [
        REFUSAL_ENUM_FROM_TABLE,
        REFUSAL_DEFAULT_VALUE,
        REFUSAL_SCHEMA_UNSUPPORTED_OPTION,
        REFUSAL_SCHEMA_XSD,
        REFUSAL_SCHEMA_RELAXNG,
        REFUSAL_SCHEMA_MODEL_CLASSES,
        REFUSAL_LIVE_UNSUPPORTED_SHAPE,
        REFUSAL_LIVE_TRANSFER_SPANS,
        REFUSAL_CLI_LUTAML_LML_RUBY_HOST,
        REFUSAL_BINDING_RUBY,
        REFUSAL_BINDING_PYTHON,
    ] {
        assert!(ids.contains(id), "missing refusal clause {id}");
        assert!(refusal(id).is_some());
        assert!(TOOLING_DOC.contains(id), "missing doc for {id}");
    }
    assert!(refusal("no/such/refusal").is_none());
}

#[test]
fn parse_errors_carry_diagnostic_codes_and_byte_spans() {
    let bad = "lml \"1.0\"\n@bogus\n";
    let error = parse_lml(bad).unwrap_err();
    assert_eq!(error.kind, LmlErrorKind::Parse);
    assert_eq!(error.code.as_deref(), Some("parse/LML-001"));
    let span = error.span.expect("syntax span");
    assert_eq!(span.start_offset, bad.find('@').unwrap());
    assert_eq!(&bad[span.start_offset..span.end_offset], "@");
    assert_eq!((span.start_line, span.start_column), (2, 1));
    assert_eq!((error.line, error.column), (Some(2), Some(1)));
    assert!(error.to_string().contains("[parse/LML-001]"), "{error}");

    let comment = "class A {\n  /* open";
    let error = parse_lml(comment).unwrap_err();
    assert_eq!(error.code.as_deref(), Some("parse/LML-002"));
    let span = error.span.expect("comment span");
    assert_eq!(span.start_offset, comment.find("/*").unwrap());
    assert_eq!((span.start_line, span.start_column), (2, 3));
    assert_eq!((error.line, error.column), (Some(2), Some(3)));
    assert!(comment[span.start_offset..span.end_offset].starts_with('/'));
    assert!(error.to_string().contains("[parse/LML-002]"), "{error}");

    let bom = "\u{feff}class A {}";
    let error = parse_lml(bom).unwrap_err();
    assert_eq!(error.code.as_deref(), Some("parse/LML-001"));
    let span = error.span.expect("BOM span");
    assert_eq!(span.start_offset, 0);
    assert_eq!(span.end_offset, '\u{feff}'.len_utf8());
    assert_eq!((span.start_line, span.start_column), (1, 1));
}

#[test]
fn declaration_positions_are_byte_accurate_with_multibyte_prefixes() {
    let source = "lml \"1.0\"\n// café note\nclass Widget {\n  attribute count, String\n}\n";
    let document = parse_lml(source).unwrap();

    let class = &document.classes[0];
    let position = class.position.as_ref().expect("class position");
    let (start, end) = position.byte_range().expect("class byte range");
    assert_eq!(&source[start..end], "Widget");
    assert_eq!(start, source.find("Widget").unwrap());
    assert_eq!(position.line, Some(3));
    assert_eq!(position.column, Some(7));
    let span = position.span().expect("class span");
    assert_eq!((span.start_line, span.start_column), (3, 7));
    assert_eq!(span.start_offset, start);
    assert_eq!(span.end_offset, end);

    let attribute = &class.attributes[0];
    let position = attribute.position.as_ref().expect("attribute position");
    let (start, end) = position.byte_range().expect("attribute byte range");
    assert_eq!(&source[start..end], "count");
    assert_eq!(start, source.find("count").unwrap());
    assert_eq!(position.line, Some(4));
    assert_eq!(position.column, Some(13));
}

#[test]
fn live_diagnostics_reuse_parser_codes_and_remedies() {
    let syntax = LiveModel::from_lml("lml \"1.0\"\n@bogus\n").expect_err("syntax error");
    assert_eq!(syntax.code, "parse/LML-001");
    assert_eq!(
        syntax.remedy.as_deref(),
        Some("Fix the syntax at the reported position.")
    );
    assert!(syntax.span.is_some());

    let comment = LiveModel::from_lml("lml \"1.0\"\n/* open").expect_err("comment error");
    assert_eq!(comment.code, "parse/LML-002");
    assert_eq!(
        comment.remedy.as_deref(),
        Some("Terminate the block comment with */.")
    );

    let source = "lml \"1.0\"\nclass Item {\n  attribute name, String\n}\ninstance Item {\n  name = \"a\"\n}\n";
    let mut live = LiveModel::from_lml(source).unwrap();
    let node = live.instances()[0].node;
    let error = live
        .apply(Operation::Remove {
            address: Address::node(node),
        })
        .unwrap_err();
    assert_eq!(error.code, REFUSAL_LIVE_UNSUPPORTED_SHAPE);
    assert_eq!(live.source(), source);
}

#[cfg(feature = "grammar")]
mod grammar_catalog {
    use lutaml_rs::lml::parser::{remedy_for, severity_for, Diagnostic, DIAGNOSTIC_CODES};

    /// The Ruby `Lutaml::Lml::Diagnostic::CODES` catalog: code, severity,
    /// remedy. Kept verbatim from `lib/lutaml/lml/diagnostic.rb`.
    const RUBY_CODES: &[(&str, &str, &str)] = &[
        (
            "parse/LML-001",
            "error",
            "Fix the syntax at the reported position.",
        ),
        (
            "parse/LML-002",
            "error",
            "Terminate the block comment with */.",
        ),
        (
            "parse/LML-003",
            "error",
            "Check the include path and the included file.",
        ),
        (
            "transfer/LML-T01",
            "error",
            "Pass a well-formed LML document in the transfer syntax (JSON, YAML, or XML) that declares the LML document root.",
        ),
        (
            "validation/LML-V01",
            "error",
            "Rename or remove the duplicate definition.",
        ),
        (
            "validation/LML-V02",
            "error",
            "Rename or remove the duplicate attribute.",
        ),
        (
            "validation/LML-V03",
            "error",
            "Populate the mandatory attribute on the instance.",
        ),
        (
            "validation/LML-V04",
            "error",
            "Use a value matching the declared primitive type.",
        ),
        (
            "validation/LML-V05",
            "error",
            "Use one of the values declared for the attribute.",
        ),
        (
            "validation/LML-V06",
            "error",
            "Declare the attribute or remove it from the instance.",
        ),
        (
            "validation/LML-V07",
            "error",
            "Point the reference at an existing instance or attribute.",
        ),
        (
            "validation/LML-V08",
            "error",
            "Break the reference cycle.",
        ),
        (
            "validation/LML-V09",
            "error",
            "Use a value matching the attribute pattern.",
        ),
        (
            "validation/LML-V10",
            "error",
            "Fix the attribute pattern so that it compiles.",
        ),
        (
            "validation/LML-V11",
            "error",
            "Declare a source, bind rules to defined classes, and name each grammar once.",
        ),
        (
            "hydration/LML-H01",
            "error",
            "Check the instance data against the compiled model.",
        ),
        (
            "contract/LML-C01",
            "error",
            "Check the path of the input file.",
        ),
        (
            "contract/LML-C02",
            "error",
            "Use one of the supported input formats.",
        ),
        (
            "contract/LML-C03",
            "error",
            "Check the input file and its format.",
        ),
        (
            "contract/LML-C04",
            "error",
            "Use a cardinality token such as 1, 0..1, or 0..n.",
        ),
        (
            "contract/LML-C05",
            "error",
            "Check the imported view path and the imported files.",
        ),
        (
            "contract/LML-C06",
            "warning",
            "Use a supported language version or upgrade lutaml-lml.",
        ),
    ];

    #[test]
    fn diagnostic_catalog_matches_every_ruby_code_severity_and_remedy() {
        for (code, severity, remedy) in RUBY_CODES {
            let entry = DIAGNOSTIC_CODES
                .iter()
                .find(|(candidate, _, _)| candidate == code)
                .unwrap_or_else(|| panic!("missing Ruby diagnostic code {code}"));
            assert_eq!(entry.1, *severity, "severity for {code}");
            assert_eq!(entry.2, *remedy, "remedy for {code}");
            assert_eq!(severity_for(code), Some(*severity));
            assert_eq!(remedy_for(code), Some(*remedy));
        }
        assert_eq!(RUBY_CODES.len(), 22);
        // Rust adds the five grammar security-bound codes after the Ruby set.
        assert_eq!(DIAGNOSTIC_CODES.len(), RUBY_CODES.len() + 5);
        for code in [
            "security/LML-S01",
            "security/LML-S02",
            "security/LML-S03",
            "security/LML-S04",
            "security/LML-S05",
        ] {
            assert!(DIAGNOSTIC_CODES.iter().any(|entry| entry.0 == code));
        }
    }

    #[test]
    fn diagnostic_records_render_and_serialize_like_ruby() {
        let diagnostic = Diagnostic::build("validation/LML-V01", "duplicate class Dup")
            .with_file(Some("models.lml"))
            .with_location(Some(4), Some(2), Some(3));
        assert_eq!(
            diagnostic.to_string(),
            "models.lml:4:2: [validation/LML-V01] duplicate class Dup\n  remedy: Rename or remove the duplicate definition."
        );
        let value = serde_json::to_value(&diagnostic).unwrap();
        assert_eq!(value["code"], "validation/LML-V01");
        assert_eq!(value["severity"], "error");
        assert_eq!(value["file"], "models.lml");
        assert_eq!(value["line"], 4);
        assert_eq!(value["column"], 2);
        assert_eq!(value["length"], 3);
        assert_eq!(
            value["remedy"],
            "Rename or remove the duplicate definition."
        );

        let warning = Diagnostic::build("contract/LML-C06", "old language version");
        assert_eq!(warning.severity, "warning");
        assert!(warning.location().is_empty());
        assert_eq!(
            warning.to_string(),
            "[contract/LML-C06] old language version\n  remedy: Use a supported language version or upgrade lutaml-lml."
        );
    }
}
