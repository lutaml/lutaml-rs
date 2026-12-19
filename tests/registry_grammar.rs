//! Grammar-defined format conformance tests for the document registry.
//!
//! Runs only with `--features grammar` (parsanol declares a newer toolchain
//! floor than the default build).

#![cfg(feature = "grammar")]

use std::collections::BTreeMap;
use std::path::PathBuf;

use lutaml_rs::grammar::GrammarLens;
use lutaml_rs::registry::{
    ContentProbe, DocumentDeclaration, DocumentQuery, FormatKind, LookupKind, Registry,
    RegistryBuilder, RegistryError,
};
use lutaml_rs::value::Value;

const INI_INPUT: &str = "[core]\nname = x\n[extra]\ndebug = true\n";

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("grammar")
        .join(name)
}

fn ini_lens() -> GrammarLens {
    GrammarLens::from_path("ini-registry", "main", fixture("ini.parg"), BTreeMap::new())
        .expect("ini grammar loads")
}

fn ports_lens() -> GrammarLens {
    GrammarLens::from_path(
        "ports-registry",
        "main",
        fixture("ports.parg"),
        BTreeMap::new(),
    )
    .expect("ports grammar loads")
}

fn ini_expected() -> Value {
    Value::parse_json(
        r#"{"sections":[{"name":"core"},{"name":"extra"}],"settings":[{"key":"name","value":"x"},{"key":"debug","value":"true"}]}"#,
    )
    .unwrap()
}

#[test]
fn grammar_defined_format_detects_and_parses_through_registered_lens() {
    let registry = Registry::builder()
        .register_grammar(
            DocumentDeclaration::new("ini-lens", FormatKind::Grammar)
                .with_extensions(["ini2"])
                .with_media_types(["application/x-ini-lens"])
                .with_probes([ContentProbe::leading("[")])
                .with_model_roots(["IniDocument"]),
            ini_lens(),
        )
        .unwrap()
        .build();

    let detection = registry
        .detect(&DocumentQuery::from_path("conf/app.ini2"))
        .unwrap();
    assert_eq!(detection.declaration, "ini-lens");
    assert_eq!(detection.format, FormatKind::Grammar);
    assert_eq!(detection.matched_by, LookupKind::Extension);
    assert_eq!(detection.matched_value.as_deref(), Some("ini2"));

    // Content probe selection.
    let detection = registry
        .detect(&DocumentQuery::new().with_content(INI_INPUT.as_bytes()))
        .unwrap();
    assert_eq!(detection.declaration, "ini-lens");
    assert_eq!(detection.matched_by, LookupKind::Content);

    // Model root selection.
    let detection = registry
        .detect(&DocumentQuery::new().with_model_root("IniDocument"))
        .unwrap();
    assert_eq!(detection.declaration, "ini-lens");
    assert_eq!(detection.matched_by, LookupKind::ModelRoot);
    assert_eq!(detection.model_root.as_deref(), Some("IniDocument"));

    let parsed = registry
        .parse(
            &DocumentQuery::new()
                .with_extension("ini2")
                .with_content(INI_INPUT.as_bytes()),
        )
        .unwrap();
    assert_eq!(parsed.declaration(), "ini-lens");
    assert_eq!(parsed.format(), FormatKind::Grammar);
    assert_eq!(parsed.as_value().unwrap(), &ini_expected());
}

#[test]
fn grammar_defined_format_parses_declared_casts_and_priority_overrides_builtin() {
    let registry = Registry::builder()
        .register_grammar(
            DocumentDeclaration::new("ports-lens", FormatKind::Grammar)
                .with_extensions(["ports"])
                .with_model_roots(["port"]),
            ports_lens(),
        )
        .unwrap()
        .register_grammar(
            DocumentDeclaration::new("ini-lens", FormatKind::Grammar)
                .with_extensions(["ini"])
                .with_priority(10),
            ini_lens(),
        )
        .unwrap()
        .build();

    // The higher-priority grammar declaration wins the `.ini` extension over
    // the built-in INI declaration at the same evidence tier.
    let detection = registry
        .detect(&DocumentQuery::from_path("conf/app.ini"))
        .unwrap();
    assert_eq!(detection.declaration, "ini-lens");
    assert_eq!(detection.matched_by, LookupKind::Extension);
    assert_eq!(detection.format, FormatKind::Grammar);

    let parsed = registry
        .parse(&DocumentQuery::from_path("conf/app.ini").with_content(INI_INPUT.as_bytes()))
        .unwrap();
    assert_eq!(parsed.declaration(), "ini-lens");
    assert_eq!(parsed.as_value().unwrap(), &ini_expected());

    // Grammar-defined casts convert the bound leaf (integer `8080`).
    let parsed = registry
        .parse(&DocumentQuery::from_path("port.ports").with_content(b"8080".as_slice()))
        .unwrap();
    assert_eq!(parsed.declaration(), "ports-lens");
    assert_eq!(
        parsed.as_value().unwrap(),
        &Value::parse_json(r#"{"port":8080}"#).unwrap()
    );
}

#[test]
fn grammar_declaration_without_lens_and_bad_registration_are_structured_errors() {
    // A grammar declaration registered without a lens still detects but
    // refuses parsing with a structured error.
    let registry = RegistryBuilder::builtin()
        .replace(DocumentDeclaration::new("orphan", FormatKind::Grammar).with_extensions(["orph"]))
        .unwrap()
        .build();
    let detection = registry
        .detect(&DocumentQuery::from_path("x.orph"))
        .unwrap();
    assert_eq!(detection.declaration, "orphan");
    let error = registry
        .parse(&DocumentQuery::from_path("x.orph").with_content(b"data".as_slice()))
        .unwrap_err();
    assert!(matches!(
        error,
        RegistryError::Parse { ref declaration, format: FormatKind::Grammar, ref detail }
            if declaration == "orphan" && detail.contains("no grammar lens")
    ));

    // register_grammar requires format grammar.
    let error = RegistryBuilder::new()
        .register_grammar(
            DocumentDeclaration::new("wrong", FormatKind::Xml),
            ini_lens(),
        )
        .unwrap_err();
    assert!(matches!(
        error,
        RegistryError::InvalidDeclaration { ref id, .. } if id == "wrong"
    ));

    // Grammar parse failures surface as Parse errors naming the declaration.
    let registry = Registry::builder()
        .register_grammar(
            DocumentDeclaration::new("ini-lens", FormatKind::Grammar).with_extensions(["ini2"]),
            ini_lens(),
        )
        .unwrap()
        .build();
    let error = registry
        .parse(&DocumentQuery::from_path("x.ini2").with_content(b"[unclosed".as_slice()))
        .unwrap_err();
    assert!(matches!(
        error,
        RegistryError::Parse { ref declaration, format: FormatKind::Grammar, .. }
            if declaration == "ini-lens"
    ));
}

#[test]
fn grammar_declaration_equal_priority_with_other_declaration_is_ambiguous() {
    let registry = Registry::builder()
        .register(DocumentDeclaration::new("other", FormatKind::Custom).with_extensions(["shared"]))
        .unwrap()
        .register_grammar(
            DocumentDeclaration::new("ini-lens", FormatKind::Grammar).with_extensions(["shared"]),
            ini_lens(),
        )
        .unwrap()
        .build();
    let error = registry
        .detect(&DocumentQuery::from_path("x.shared"))
        .unwrap_err();
    assert_eq!(
        error,
        RegistryError::Ambiguous {
            lookup: LookupKind::Extension,
            value: Some("shared".to_owned()),
            candidates: vec!["ini-lens".to_owned(), "other".to_owned()],
        }
    );
}

#[test]
fn grammar_lens_can_be_replaced_and_removed() {
    let builder = RegistryBuilder::new()
        .register_grammar(
            DocumentDeclaration::new("ini-lens", FormatKind::Grammar).with_extensions(["ini2"]),
            ini_lens(),
        )
        .unwrap()
        .replace_grammar(
            DocumentDeclaration::new("ini-lens", FormatKind::Grammar).with_extensions(["ini3"]),
            ini_lens(),
        )
        .unwrap();
    let registry = builder.build();
    assert_eq!(
        registry
            .detect(&DocumentQuery::from_path("x.ini3"))
            .unwrap()
            .declaration,
        "ini-lens"
    );
    assert!(registry
        .detect(&DocumentQuery::from_path("x.ini2"))
        .is_err());

    // The builder can remove the declaration and its lens.
    let mut builder = RegistryBuilder::builtin();
    assert!(builder.unregister("xml").is_some());
    let registry = builder.build();
    assert!(registry.declaration("xml").is_none());
    assert!(registry.detect(&DocumentQuery::from_path("x.xml")).is_err());
}
