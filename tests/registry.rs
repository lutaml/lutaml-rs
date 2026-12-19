//! Conformance tests for the declarative document registry (#1701).
//!
//! Covers lookup, detection, precedence, ambiguity, unknown documents, custom
//! declarations, content probes, model roots, and parse dispatch for the
//! built-in formats. Grammar-defined formats live in `registry_grammar.rs`.

use lutaml_rs::plan::PlanFormat;
use lutaml_rs::registry::{
    builtin_declarations, normalize_extension, normalize_media_type, ContentProbe,
    DocumentDeclaration, DocumentQuery, FormatKind, LookupKind, ParsedBody, Registry,
    RegistryBuilder, RegistryError,
};
use lutaml_rs::value::Value;
use serde_json::json;

const SAMPLE_XML: &str = include_str!("fixtures/registry/sample.xml");
const SAMPLE_JSON: &str = include_str!("fixtures/registry/sample.json");
const SAMPLE_YAML: &str = include_str!("fixtures/registry/sample.yaml");
const SAMPLE_TOML: &str = include_str!("fixtures/registry/sample.toml");
const SAMPLE_INI: &str = include_str!("fixtures/registry/sample.ini");
const SAMPLE_LML: &str = include_str!("fixtures/registry/sample.lml");

#[test]
fn builtin_registry_declares_all_six_formats_deterministically() {
    let registry = Registry::builtin();
    assert_eq!(
        registry.declaration_ids(),
        vec!["ini", "json", "lml", "toml", "xml", "yaml"]
    );
    assert_eq!(
        Registry::default().declaration_ids(),
        registry.declaration_ids()
    );
    let declarations = builtin_declarations();
    assert_eq!(declarations.len(), 6);
    for kind in FormatKind::BUILTIN {
        assert!(declarations
            .iter()
            .any(|declaration| declaration.format == kind));
    }
    assert_eq!(registry.declaration("xml").unwrap().format, FormatKind::Xml);
    assert_eq!(
        registry.declaration("json").unwrap().format,
        FormatKind::Json
    );
    assert_eq!(
        registry.declaration("yaml").unwrap().format,
        FormatKind::Yaml
    );
    assert_eq!(
        registry.declaration("toml").unwrap().format,
        FormatKind::Toml
    );
    assert_eq!(registry.declaration("ini").unwrap().format, FormatKind::Ini);
    assert_eq!(registry.declaration("lml").unwrap().format, FormatKind::Lml);
    assert!(Registry::empty().declarations().is_empty());
}

#[test]
fn lookups_by_identifier_extension_media_type_model_root_and_content() {
    let registry = Registry::builtin();
    assert_eq!(registry.require_declaration("yaml").unwrap().id, "yaml");
    assert!(matches!(
        registry.require_declaration("missing"),
        Err(RegistryError::Unknown {
            lookup: LookupKind::Declaration,
            ..
        })
    ));

    assert_eq!(registry.by_extension(".XML").unwrap().id, "xml");
    assert_eq!(registry.by_extension("yml").unwrap().id, "yaml");
    assert_eq!(
        registry
            .by_media_type("application/json; charset=utf-8")
            .unwrap()
            .id,
        "json"
    );
    assert_eq!(registry.by_content(b"{\"a\":1}").unwrap().id, "json");
    assert_eq!(registry.by_content(b"---\na: 1\n").unwrap().id, "yaml");
    assert_eq!(
        registry
            .by_content(b"<?xml version=\"1.0\"?><root/>")
            .unwrap()
            .id,
        "xml"
    );
    assert_eq!(registry.by_content(b"class Widget {}\n").unwrap().id, "lml");

    // Extension and media type normalizers are the documented public rules.
    assert_eq!(normalize_extension(" .JSON "), "json");
    assert_eq!(
        normalize_media_type(" Text/XML ; charset=utf-8"),
        "text/xml"
    );

    let custom = Registry::builder()
        .replace(
            DocumentDeclaration::new("catalog-xml", FormatKind::Xml)
                .with_model_roots(["catalog", "Catalog"]),
        )
        .unwrap()
        .build();
    assert_eq!(custom.by_model_root("catalog").unwrap().id, "catalog-xml");
    assert_eq!(custom.by_model_root("Catalog").unwrap().id, "catalog-xml");
}

#[test]
fn detection_selects_each_builtin_format_by_extension_media_type_or_content() {
    let registry = Registry::builtin();
    let cases = [
        (
            DocumentQuery::from_path("dir/sample.xml"),
            "xml",
            LookupKind::Extension,
        ),
        (
            DocumentQuery::from_path("dir/sample.json"),
            "json",
            LookupKind::Extension,
        ),
        (
            DocumentQuery::from_path("dir/sample.yaml"),
            "yaml",
            LookupKind::Extension,
        ),
        (
            DocumentQuery::from_path("dir/sample.yml"),
            "yaml",
            LookupKind::Extension,
        ),
        (
            DocumentQuery::from_path("dir/sample.toml"),
            "toml",
            LookupKind::Extension,
        ),
        (
            DocumentQuery::from_path("dir/sample.ini"),
            "ini",
            LookupKind::Extension,
        ),
        (
            DocumentQuery::from_path("dir/sample.lml"),
            "lml",
            LookupKind::Extension,
        ),
        (
            DocumentQuery::from_path("dir/sample.lutaml"),
            "lml",
            LookupKind::Extension,
        ),
        (
            DocumentQuery::new().with_media_type("application/xml"),
            "xml",
            LookupKind::MediaType,
        ),
        (
            DocumentQuery::new().with_media_type("application/json"),
            "json",
            LookupKind::MediaType,
        ),
        (
            DocumentQuery::new().with_media_type("text/yaml"),
            "yaml",
            LookupKind::MediaType,
        ),
        (
            DocumentQuery::new().with_media_type("application/toml"),
            "toml",
            LookupKind::MediaType,
        ),
        (
            DocumentQuery::new().with_media_type("text/ini"),
            "ini",
            LookupKind::MediaType,
        ),
        (
            DocumentQuery::new().with_media_type("application/lml"),
            "lml",
            LookupKind::MediaType,
        ),
        (
            DocumentQuery::new().with_content(SAMPLE_XML.as_bytes()),
            "xml",
            LookupKind::Content,
        ),
        (
            DocumentQuery::new().with_content(SAMPLE_JSON.as_bytes()),
            "json",
            LookupKind::Content,
        ),
        (
            DocumentQuery::new().with_content(SAMPLE_YAML.as_bytes()),
            "yaml",
            LookupKind::Content,
        ),
        (
            DocumentQuery::new().with_content(SAMPLE_LML.as_bytes()),
            "lml",
            LookupKind::Content,
        ),
    ];
    for (query, expected, matched_by) in cases {
        let detection = registry.detect(&query).unwrap();
        assert_eq!(detection.declaration, expected, "{query:?}");
        assert_eq!(detection.matched_by, matched_by, "{query:?}");
        assert_eq!(detection.format.as_str(), expected);
    }
}

#[test]
fn precedence_is_explicit_then_media_then_root_then_extension_then_content() {
    let registry = Registry::builder()
        .replace(
            DocumentDeclaration::new("catalog-xml", FormatKind::Xml).with_model_roots(["catalog"]),
        )
        .unwrap()
        .build();

    // Explicit declaration beats all other evidence.
    let detection = registry
        .detect(
            &DocumentQuery::new()
                .with_format("json")
                .with_path("doc.xml")
                .with_media_type("application/xml")
                .with_model_root("catalog")
                .with_content(SAMPLE_XML.as_bytes()),
        )
        .unwrap();
    assert_eq!(detection.declaration, "json");
    assert_eq!(detection.matched_by, LookupKind::Declaration);
    assert_eq!(detection.matched_value.as_deref(), Some("json"));

    // Media type beats model root, extension, and content.
    let detection = registry
        .detect(
            &DocumentQuery::new()
                .with_media_type("text/yaml")
                .with_path("doc.xml")
                .with_model_root("catalog")
                .with_content(SAMPLE_XML.as_bytes()),
        )
        .unwrap();
    assert_eq!(detection.declaration, "yaml");
    assert_eq!(detection.matched_by, LookupKind::MediaType);

    // Model root (here derived from the XML root element) beats extension.
    let detection = registry
        .detect(
            &DocumentQuery::new()
                .with_path("doc.xml")
                .with_content(SAMPLE_XML.as_bytes()),
        )
        .unwrap();
    assert_eq!(detection.declaration, "catalog-xml");
    assert_eq!(detection.matched_by, LookupKind::ModelRoot);
    assert_eq!(detection.matched_value.as_deref(), Some("catalog"));
    assert_eq!(detection.model_root.as_deref(), Some("catalog"));

    // Extension beats content: built-in xml still wins for an xml path when
    // no model root declaration matches.
    let detection = registry
        .detect(
            &DocumentQuery::new()
                .with_path("doc.xml")
                .with_content("<other/>"),
        )
        .unwrap();
    assert_eq!(detection.declaration, "xml");
    assert_eq!(detection.matched_by, LookupKind::Extension);
    assert_eq!(detection.model_root, None);

    // Explicit model root query is equivalent to the derived root tier.
    let detection = registry
        .detect(&DocumentQuery::new().with_model_root("catalog"))
        .unwrap();
    assert_eq!(detection.declaration, "catalog-xml");
    assert_eq!(detection.matched_by, LookupKind::ModelRoot);
    assert_eq!(detection.model_root.as_deref(), Some("catalog"));
}

#[test]
fn priority_breaks_within_tier_ties_and_equal_priority_is_ambiguous() {
    let registry = RegistryBuilder::new()
        .register(
            DocumentDeclaration::new("alpha", FormatKind::Custom)
                .with_extensions(["conf"])
                .with_priority(1),
        )
        .unwrap()
        .register(
            DocumentDeclaration::new("beta", FormatKind::Custom)
                .with_extensions(["conf"])
                .with_priority(5),
        )
        .unwrap()
        .build();
    let detection = registry
        .detect(&DocumentQuery::from_path("app.conf"))
        .unwrap();
    assert_eq!(detection.declaration, "beta");
    assert_eq!(detection.matched_by, LookupKind::Extension);

    let tied = RegistryBuilder::new()
        .register(DocumentDeclaration::new("zeta", FormatKind::Custom).with_extensions(["x"]))
        .unwrap()
        .register(DocumentDeclaration::new("beta", FormatKind::Custom).with_extensions(["x"]))
        .unwrap()
        .register(DocumentDeclaration::new("alpha", FormatKind::Custom).with_extensions(["x"]))
        .unwrap()
        .build();
    let error = tied
        .detect(&DocumentQuery::from_path("file.x"))
        .unwrap_err();
    assert_eq!(
        error,
        RegistryError::Ambiguous {
            lookup: LookupKind::Extension,
            value: Some("x".to_owned()),
            candidates: vec!["alpha".to_owned(), "beta".to_owned(), "zeta".to_owned()],
        }
    );

    // Highest-priority declarations tie while a lower one exists: only the
    // top-priority identifiers are candidates.
    let mixed = RegistryBuilder::new()
        .register(
            DocumentDeclaration::new("low", FormatKind::Custom)
                .with_extensions(["y"])
                .with_priority(0),
        )
        .unwrap()
        .register(
            DocumentDeclaration::new("b", FormatKind::Custom)
                .with_extensions(["y"])
                .with_priority(4),
        )
        .unwrap()
        .register(
            DocumentDeclaration::new("a", FormatKind::Custom)
                .with_extensions(["y"])
                .with_priority(4),
        )
        .unwrap()
        .build();
    let error = mixed
        .detect(&DocumentQuery::from_path("file.y"))
        .unwrap_err();
    assert_eq!(
        error,
        RegistryError::Ambiguous {
            lookup: LookupKind::Extension,
            value: Some("y".to_owned()),
            candidates: vec!["a".to_owned(), "b".to_owned()],
        }
    );
}

#[test]
fn unknown_and_ambiguous_errors_are_structured_and_deterministic() {
    let registry = Registry::builtin();
    assert_eq!(
        registry
            .detect(&DocumentQuery::from_path("file.unknown"))
            .unwrap_err(),
        RegistryError::Unknown {
            lookup: LookupKind::Extension,
            value: Some("unknown".to_owned()),
        }
    );
    assert_eq!(
        registry
            .detect(&DocumentQuery::new().with_format("missing"))
            .unwrap_err(),
        RegistryError::Unknown {
            lookup: LookupKind::Declaration,
            value: Some("missing".to_owned()),
        }
    );
    assert_eq!(
        registry
            .detect(&DocumentQuery::new().with_content(b"%%%%".as_slice()))
            .unwrap_err(),
        RegistryError::Unknown {
            lookup: LookupKind::Content,
            value: None,
        }
    );
    assert_eq!(
        registry.detect(&DocumentQuery::new()).unwrap_err(),
        RegistryError::NoEvidence
    );

    // Media type is the highest-precedence supplied evidence, so an unknown
    // media type is the reported lookup even when an unknown extension is also
    // supplied.
    assert_eq!(
        registry
            .detect(
                &DocumentQuery::new()
                    .with_media_type("application/x-nope")
                    .with_path("file.nope"),
            )
            .unwrap_err(),
        RegistryError::Unknown {
            lookup: LookupKind::MediaType,
            value: Some("application/x-nope".to_owned()),
        }
    );

    let ambiguous = RegistryBuilder::new()
        .register(DocumentDeclaration::new("b", FormatKind::Custom).with_extensions(["z"]))
        .unwrap()
        .register(DocumentDeclaration::new("a", FormatKind::Custom).with_extensions(["z"]))
        .unwrap()
        .build();
    assert_eq!(
        ambiguous.by_extension("z").unwrap_err(),
        RegistryError::Ambiguous {
            lookup: LookupKind::Extension,
            value: Some("z".to_owned()),
            candidates: vec!["a".to_owned(), "b".to_owned()],
        }
    );
}

#[test]
fn content_probes_support_magic_leading_and_line_prefix() {
    let registry = RegistryBuilder::new()
        .register(
            DocumentDeclaration::new("magic", FormatKind::Custom)
                .with_probes([ContentProbe::magic_at(2, [0xde, 0xad])]),
        )
        .unwrap()
        .register(
            DocumentDeclaration::new("leading", FormatKind::Custom)
                .with_probes([ContentProbe::leading("LEAD")]),
        )
        .unwrap()
        .register(
            DocumentDeclaration::new("line", FormatKind::Custom)
                .with_probes([ContentProbe::line_prefix("[section]")]),
        )
        .unwrap()
        .build();
    assert_eq!(
        registry.by_content(b"xx").unwrap_err(),
        RegistryError::Unknown {
            lookup: LookupKind::Content,
            value: None,
        }
    );
    assert_eq!(registry.by_content(b"xx\xde\xad\x00").unwrap().id, "magic");
    assert_eq!(
        registry
            .by_content(b"\xef\xbb\xbf  \n\tLEADing")
            .unwrap()
            .id,
        "leading"
    );
    assert_eq!(
        registry
            .by_content(b"\n   \n  [section]\nkey=v")
            .unwrap()
            .id,
        "line"
    );

    // Invalid probes are refused at registration.
    let error = RegistryBuilder::new()
        .register(
            DocumentDeclaration::new("bad", FormatKind::Custom)
                .with_probes([ContentProbe::magic(Vec::new())]),
        )
        .unwrap_err();
    assert!(matches!(
        error,
        RegistryError::InvalidDeclaration { ref id, .. } if id == "bad"
    ));
}

#[test]
fn declarations_validate_normalize_and_round_trip_through_json() {
    let declaration = DocumentDeclaration::new("  custom  ", FormatKind::Custom)
        .with_extensions([".FOO", "foo", " bar "])
        .with_media_types(["Application/Vnd.Test+Json; charset=utf-8"])
        .with_model_roots([" Root ", "Root"])
        .with_priority(7);
    let registry = RegistryBuilder::new()
        .register(declaration)
        .unwrap()
        .build();
    let stored = registry.declaration("custom").unwrap();
    assert_eq!(stored.extensions, vec!["bar", "foo"]);
    assert_eq!(stored.media_types, vec!["application/vnd.test+json"]);
    assert_eq!(stored.model_roots, vec!["Root"]);
    assert_eq!(stored.priority, 7);

    let wire = serde_json::to_value(stored).unwrap();
    assert_eq!(wire["format"], json!("custom"));
    let round_trip: DocumentDeclaration = serde_json::from_value(wire).unwrap();
    assert_eq!(&round_trip, stored);

    let duplicate = RegistryBuilder::builtin()
        .register(DocumentDeclaration::new("xml", FormatKind::Xml))
        .unwrap_err();
    assert_eq!(
        duplicate,
        RegistryError::DuplicateDeclaration {
            id: "xml".to_owned()
        }
    );

    let empty_id = RegistryBuilder::new()
        .register(DocumentDeclaration::new("  ", FormatKind::Custom))
        .unwrap_err();
    assert!(matches!(
        empty_id,
        RegistryError::InvalidDeclaration { ref id, .. } if id.is_empty()
    ));

    let invalids = [
        (
            DocumentDeclaration::new("bad-ext", FormatKind::Custom).with_extensions(["a/b"]),
            "bad-ext",
        ),
        (
            DocumentDeclaration::new("bad-mime", FormatKind::Custom).with_media_types(["json"]),
            "bad-mime",
        ),
        (
            DocumentDeclaration::new("bad-root", FormatKind::Custom).with_model_roots(["  "]),
            "bad-root",
        ),
    ];
    for (declaration, expected_id) in invalids {
        let error = RegistryBuilder::new().register(declaration).unwrap_err();
        match error {
            RegistryError::InvalidDeclaration { id, .. } => assert_eq!(id, expected_id),
            other => panic!("expected InvalidDeclaration, got {other:?}"),
        }
    }
}

#[test]
fn format_kinds_integrate_with_existing_plan_formats() {
    assert_eq!(FormatKind::Xml.plan_format(), Some(PlanFormat::Xml));
    assert_eq!(FormatKind::Json.plan_format(), Some(PlanFormat::Json));
    assert_eq!(FormatKind::Yaml.plan_format(), Some(PlanFormat::Yaml));
    assert_eq!(FormatKind::Toml.plan_format(), Some(PlanFormat::Toml));
    assert_eq!(FormatKind::Ini.plan_format(), None);
    assert_eq!(FormatKind::Lml.plan_format(), None);
    assert_eq!(FormatKind::Grammar.plan_format(), None);
    assert_eq!(FormatKind::Custom.plan_format(), None);
    assert!(FormatKind::Xml.is_builtin());
    assert!(!FormatKind::Grammar.is_builtin());
}

#[test]
fn parse_dispatches_xml_json_and_ini_without_optional_parsers() {
    let registry = Registry::builtin();
    let parsed = registry
        .parse(&DocumentQuery::from_path("sample.xml").with_content(SAMPLE_XML.as_bytes()))
        .unwrap();
    assert_eq!(parsed.declaration(), "xml");
    assert_eq!(parsed.detection.matched_by, LookupKind::Extension);
    let root = parsed.as_xml().expect("xml body");
    assert_eq!(root.local_name, "catalog");
    assert_eq!(root.namespace.as_deref(), Some("urn:example:catalog"));
    assert_eq!(root.child("item").unwrap().text, "Widget");

    let parsed = registry
        .parse(&DocumentQuery::new().with_content(SAMPLE_JSON.as_bytes()))
        .unwrap();
    assert_eq!(parsed.declaration(), "json");
    let value = parsed.as_value().expect("json value");
    assert_eq!(
        value
            .get("catalog")
            .unwrap()
            .get("items")
            .unwrap()
            .as_array()
            .unwrap()[0]
            .get("code")
            .unwrap()
            .as_str(),
        Some("A")
    );

    let parsed = registry
        .parse(&DocumentQuery::from_path("sample.ini").with_content(SAMPLE_INI.as_bytes()))
        .unwrap();
    assert_eq!(parsed.declaration(), "ini");
    let expected = Value::parse_json(
        r#"{"sections":[{"name":"core"},{"name":"extra"}],"settings":[{"key":"name","value":"x"},{"key":"debug","value":"true"}]}"#,
    )
    .unwrap();
    assert_eq!(parsed.as_value().unwrap(), &expected);

    // Explicit parse with a named declaration does not need detection.
    let body = registry.parse_bytes("json", br#"{"k":[1,2]}"#).unwrap();
    assert_eq!(
        body.as_value().unwrap(),
        &Value::parse_json(r#"{"k":[1,2]}"#).unwrap()
    );
}

#[test]
fn parse_refuses_missing_content_and_malformed_documents() {
    let registry = Registry::builtin();
    assert_eq!(
        registry
            .parse(&DocumentQuery::from_path("sample.json"))
            .unwrap_err(),
        RegistryError::MissingContent {
            declaration: "json".to_owned()
        }
    );
    let error = registry
        .parse(&DocumentQuery::from_path("sample.json").with_content(b"{not json".as_slice()))
        .unwrap_err();
    assert!(matches!(
        error,
        RegistryError::Parse { ref declaration, format: FormatKind::Json, .. } if declaration == "json"
    ));

    let error = registry
        .parse(&DocumentQuery::from_path("sample.xml").with_content(b"<unclosed>".as_slice()))
        .unwrap_err();
    assert!(matches!(
        error,
        RegistryError::Parse { ref declaration, format: FormatKind::Xml, .. } if declaration == "xml"
    ));

    let error = registry
        .parse(&DocumentQuery::from_path("sample.ini").with_content(b"[unclosed".as_slice()))
        .unwrap_err();
    assert!(matches!(
        error,
        RegistryError::Parse { ref declaration, format: FormatKind::Ini, .. } if declaration == "ini"
    ));
    assert!(registry
        .parse(&DocumentQuery::from_path("sample.ini").with_content(b"=novalue".as_slice()))
        .is_err());

    // Custom formats are detection-only; parsing is a structured refusal.
    let custom = RegistryBuilder::new()
        .register(DocumentDeclaration::new("custom", FormatKind::Custom).with_extensions(["cst"]))
        .unwrap()
        .build();
    let error = custom
        .parse(&DocumentQuery::from_path("x.cst").with_content(b"data".as_slice()))
        .unwrap_err();
    assert!(matches!(
        error,
        RegistryError::Parse { ref declaration, format: FormatKind::Custom, .. } if declaration == "custom"
    ));

    let error = registry.parse_bytes("json", b"\xff").unwrap_err();
    assert!(matches!(
        error,
        RegistryError::Parse { ref detail, .. } if detail.contains("UTF-8")
    ));
}

#[cfg(feature = "generator")]
#[test]
fn parse_dispatches_yaml_toml_and_lml() {
    let registry = Registry::builtin();

    let parsed = registry
        .parse(&DocumentQuery::from_path("sample.yaml").with_content(SAMPLE_YAML.as_bytes()))
        .unwrap();
    assert_eq!(parsed.declaration(), "yaml");
    let value = parsed.as_value().expect("yaml value");
    assert_eq!(
        value
            .get("catalog")
            .unwrap()
            .get("items")
            .unwrap()
            .as_array()
            .unwrap()[0]
            .get("code")
            .unwrap()
            .as_str(),
        Some("A")
    );

    let parsed = registry
        .parse(&DocumentQuery::from_path("sample.toml").with_content(SAMPLE_TOML.as_bytes()))
        .unwrap();
    assert_eq!(parsed.declaration(), "toml");
    let value = parsed.as_value().expect("toml value");
    assert_eq!(
        value.get("title").unwrap().as_str(),
        Some("Registry fixture")
    );
    assert_eq!(
        value
            .get("server")
            .unwrap()
            .get("port")
            .unwrap()
            .as_number(),
        Some("8080")
    );

    let parsed = registry
        .parse(&DocumentQuery::from_path("sample.lml").with_content(SAMPLE_LML.as_bytes()))
        .unwrap();
    assert_eq!(parsed.declaration(), "lml");
    let value = parsed.as_value().expect("lml value");
    assert_eq!(
        value.get("classes").unwrap().as_array().unwrap()[0]
            .get("name")
            .unwrap()
            .as_str(),
        Some("Widget")
    );

    let error = registry
        .parse(&DocumentQuery::from_path("sample.yaml").with_content(b"a: [1".as_slice()))
        .unwrap_err();
    assert!(matches!(
        error,
        RegistryError::Parse { ref declaration, format: FormatKind::Yaml, .. } if declaration == "yaml"
    ));

    let error = registry
        .parse(&DocumentQuery::from_path("sample.toml").with_content(b"key = [".as_slice()))
        .unwrap_err();
    assert!(matches!(
        error,
        RegistryError::Parse { ref declaration, format: FormatKind::Toml, .. } if declaration == "toml"
    ));

    let error = registry
        .parse(
            &DocumentQuery::from_path("sample.lml").with_content("\u{feff}class X {}".as_bytes()),
        )
        .unwrap_err();
    assert!(matches!(
        error,
        RegistryError::Parse { ref declaration, format: FormatKind::Lml, .. } if declaration == "lml"
    ));
}

#[test]
fn custom_declarations_can_bind_builtin_parsers_with_model_roots() {
    let registry = Registry::builder()
        .replace(
            DocumentDeclaration::new("catalog-xml", FormatKind::Xml)
                .with_extensions(["catxml"])
                .with_media_types(["application/vnd.example.catalog+xml"])
                .with_model_roots(["catalog"]),
        )
        .unwrap()
        .build();
    let detection = registry
        .detect(&DocumentQuery::new().with_media_type("application/vnd.example.catalog+xml"))
        .unwrap();
    assert_eq!(detection.declaration, "catalog-xml");
    assert_eq!(detection.format, FormatKind::Xml);

    let parsed = registry
        .parse(
            &DocumentQuery::new()
                .with_content(SAMPLE_XML.as_bytes())
                .with_extension("catxml"),
        )
        .unwrap();
    assert_eq!(parsed.declaration(), "catalog-xml");
    assert_eq!(parsed.model_root(), Some("catalog"));
    assert_eq!(parsed.as_xml().unwrap().local_name, "catalog");
    match parsed.body {
        ParsedBody::Xml(element) => assert_eq!(element.local_name, "catalog"),
        ParsedBody::Value(_) => panic!("expected XML body"),
    }
}
