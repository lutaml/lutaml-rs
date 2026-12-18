#![cfg(feature = "canon")]

use lutaml_rs::canon::{
    self, CanonErrorKind, CompareOptions, DiffCode, Dimension, Format, Profile,
};
use lutaml_rs::contracts::ErrorReason;
use lutaml_rs::plan::PlanFormat;

fn is_sha256_hex(text: &str) -> bool {
    text.len() == 64
        && text
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
}

#[test]
fn format_and_profile_mapping_is_shared_with_plan_formats() {
    assert_eq!(Format::ALL.len(), 3);
    for format in Format::ALL {
        assert_eq!(Format::from_name(format.as_str()).unwrap(), format);
        assert_eq!(Format::from_canon(format.to_canon()), format);
        assert_eq!(format.to_string(), format.as_str());
        assert_eq!(format.to_canon().as_str(), format.as_str());
    }
    assert_eq!(Format::from_name("YML").unwrap(), Format::Yaml);
    assert_eq!(
        Format::from_name("toml").unwrap_err().kind,
        CanonErrorKind::UnsupportedFormat
    );
    assert_eq!(Format::from_plan_format(PlanFormat::Xml), Some(Format::Xml));
    assert_eq!(
        Format::from_plan_format(PlanFormat::Json),
        Some(Format::Json)
    );
    assert_eq!(
        Format::from_plan_format(PlanFormat::Yaml),
        Some(Format::Yaml)
    );
    assert_eq!(Format::from_plan_format(PlanFormat::Toml), None);
    assert_eq!(Format::from_plan_format(PlanFormat::Hash), None);
    assert_eq!(Format::try_from(PlanFormat::Json).unwrap(), Format::Json);
    assert_eq!(
        Format::try_from(PlanFormat::Toml).unwrap_err().kind,
        CanonErrorKind::UnsupportedFormat
    );

    assert_eq!(canon::parse_profile("default").unwrap(), Profile::Default);
    assert_eq!(canon::parse_profile("STRICT").unwrap(), Profile::Strict);
    assert_eq!(canon::parse_profile("rendered").unwrap(), Profile::Rendered);
    assert_eq!(
        canon::parse_profile("spec-friendly").unwrap(),
        Profile::SpecFriendly
    );
    assert_eq!(
        canon::parse_profile("content_only").unwrap(),
        Profile::ContentOnly
    );
    assert_eq!(
        canon::parse_profile("made-up").unwrap_err().kind,
        CanonErrorKind::UnsupportedProfile
    );

    #[cfg(feature = "generator")]
    {
        use lutaml_rs::lml::ModelFormat;
        assert_eq!(
            Format::from_model_format(ModelFormat::Xml),
            Some(Format::Xml)
        );
        assert_eq!(
            Format::from_model_format(ModelFormat::Json),
            Some(Format::Json)
        );
        assert_eq!(
            Format::from_model_format(ModelFormat::Yaml),
            Some(Format::Yaml)
        );
        assert_eq!(Format::from_model_format(ModelFormat::Toml), None);
    }
}

#[test]
fn canonical_bytes_and_digests_pin_xml_json_and_yaml_identities() {
    assert_eq!(
        canon::canonical_form(Format::Xml, r#"<r b="2" a="1"/>"#).unwrap(),
        r#"<r a="1" b="2"></r>"#
    );
    assert_eq!(
        canon::canonical_bytes(Format::Xml, r#"<r b="2" a="1"/>"#).unwrap(),
        br#"<r a="1" b="2"></r>"#.to_vec()
    );
    assert_eq!(
        canon::canonical_digest(Format::Xml, r#"<r b="2" a="1"/>"#).unwrap(),
        "c26e858d13007de4510422bd23a80bd7fd6bababd661a242586896ab2fae7023"
    );
    assert!(is_sha256_hex(
        &canon::canonical_digest(Format::Xml, "<root/>").unwrap()
    ));
    // Whitespace-only text and attribute order do not change the identity.
    assert_eq!(
        canon::canonical_digest(Format::Xml, "<r>\n  <a>1</a>\n</r>").unwrap(),
        canon::canonical_digest(Format::Xml, "<r><a>1</a></r>").unwrap()
    );

    assert_eq!(
        canon::canonical_form(Format::Json, r#"{ "b": 2, "a": 1 }"#).unwrap(),
        r#"{"a":1,"b":2}"#
    );
    assert_eq!(
        canon::canonical_digest(Format::Json, r#"{"b":2,"a":1}"#).unwrap(),
        "43258cff783fe7036d8a43033f830adfc60ec037382473548ac742b888292777"
    );
    assert_eq!(
        canon::canonical_digest(Format::Json, r#"{"b":2,"a":1}"#).unwrap(),
        canon::canonical_digest(Format::Json, r#"{"a":1,"b":2}"#).unwrap()
    );

    assert_eq!(
        canon::canonical_form(Format::Yaml, "z: 3\na: 1\n").unwrap(),
        "---\na: 1\nz: 3\n"
    );
    assert_eq!(
        canon::canonical_digest(Format::Yaml, "z: 3\na: 1\n").unwrap(),
        "d020a4f0598011aa0e7587623727901ad8eba3f705dfba9f5e1864cdfb6dc4e6"
    );
    assert_eq!(
        canon::canonical_digest(Format::Yaml, "a: 1\nz: 3\n").unwrap(),
        canon::canonical_digest(Format::Yaml, "z: 3\na: 1\n").unwrap()
    );

    // XML and YAML digests agree with Ruby Canon's digest contract.
    assert_eq!(
        canon::ruby_canonical_digest(Format::Xml, r#"<r b="2" a="1"/>"#).unwrap(),
        canon::canonical_digest(Format::Xml, r#"<r b="2" a="1"/>"#).unwrap()
    );
    assert_eq!(
        canon::ruby_canonical_digest(Format::Yaml, "z: 3\na: 1\n").unwrap(),
        canon::canonical_digest(Format::Yaml, "z: 3\na: 1\n").unwrap()
    );
}

#[test]
fn xml_comments_are_dropped_by_default_and_retained_by_option() {
    let input = "<r><!-- c --><a/></r>";
    assert_eq!(
        canon::canonical_form(Format::Xml, input).unwrap(),
        "<r><a></a></r>"
    );
    assert_eq!(
        canon::canonical_form_with(
            Format::Xml,
            input,
            &canon::CanonicalizeOptions::with_comments(),
        )
        .unwrap(),
        "<r><!-- c --><a></a></r>"
    );
    let dropped = canon::canonical_digest(Format::Xml, input).unwrap();
    assert_eq!(
        dropped,
        canon::canonical_digest(Format::Xml, "<r><a/></r>").unwrap()
    );
    assert_ne!(
        dropped,
        "91fc3a5c44f88744c184d60fbd59091ca4ebf76da5a67b603cf03449a9a8bd4d"
    );
}

#[test]
fn equivalent_and_diff_expose_structured_canon_oracle_results() {
    assert!(
        canon::equivalent(Format::Xml, r#"<r b="2" a="1"/>"#, r#"<r a="1" b="2"></r>"#).unwrap()
    );
    assert!(!canon::equivalent(Format::Xml, "<r><a>1</a></r>", "<r><a>2</a></r>").unwrap());

    let xml_diff = canon::diff(
        Format::Xml,
        "<root><a>1</a></root>",
        "<root><a>2</a></root>",
    )
    .unwrap();
    assert!(!xml_diff.is_equivalent());
    assert!(!xml_diff.normative_differences().next().is_none());
    assert!(!xml_diff.summary().is_empty());
    assert!(xml_diff.differences.iter().any(|difference| {
        matches!(difference.dimension, Dimension::TextContent)
            || difference.code == DiffCode::UnequalTextContents
    }));

    // Under spec_friendly XML comments are informative, not normative.
    let comments = canon::diff_with_profile(
        Format::Xml,
        "<r><!--a--><x/></r>",
        "<r><!--b--><x/></r>",
        Profile::SpecFriendly,
    )
    .unwrap();
    assert!(comments.is_equivalent());
    assert!(!comments.differences.is_empty());
    assert!(comments
        .differences
        .iter()
        .all(|difference| !difference.normative));
    assert!(comments
        .differences
        .iter()
        .all(|difference| difference.dimension == Dimension::Comments));

    // JSON key order is ignored by default and normative under strict.
    assert!(canon::equivalent(Format::Json, r#"{"a":1,"b":2}"#, r#"{"b":2,"a":1}"#).unwrap());
    let strict = canon::diff_with_profile(
        Format::Json,
        r#"{"a":1,"b":2}"#,
        r#"{"b":2,"a":1}"#,
        Profile::Strict,
    )
    .unwrap();
    assert!(!strict.is_equivalent());
    assert!(strict
        .differences
        .iter()
        .any(|difference| difference.code == DiffCode::UnequalHashKeyOrder));

    let json_diff = canon::diff(Format::Json, r#"{"a":1}"#, r#"{"a":2}"#).unwrap();
    assert!(!json_diff.is_equivalent());
    let difference = json_diff
        .differences
        .iter()
        .find(|difference| difference.path == "a")
        .expect("JSON diff reports the changed path");
    assert_eq!(difference.code, DiffCode::UnequalPrimitives);
    assert_eq!(difference.dimension, Dimension::Value);
    assert!(difference.normative);
    assert_eq!(
        json_diff.normative_differences().count(),
        json_diff.differences.len()
    );

    // YAML and JSON comparisons share key-order-insensitive semantics.
    assert!(canon::equivalent(Format::Yaml, "a: 1\nb: 2\n", "b: 2\na: 1\n").unwrap());
    assert!(!canon::equivalent(Format::Yaml, "a: 1\n", "a: 2\n").unwrap());

    let same = canon::compare(
        Format::Json,
        r#"{"a":1}"#,
        Format::Json,
        r#"{ "a": 1 }"#,
        &CompareOptions::new(Profile::Default),
    )
    .unwrap();
    assert!(same.is_equivalent());

    let mismatch = canon::compare(
        Format::Xml,
        "<r/>",
        Format::Json,
        "{}",
        &CompareOptions::default(),
    )
    .unwrap_err();
    assert_eq!(mismatch.kind, CanonErrorKind::FormatMismatch);
    assert_eq!(mismatch.format, Some(Format::Xml));
}

#[test]
fn canon_errors_carry_format_and_map_to_contract_reasons() {
    for (format, input) in [
        (Format::Xml, "<r>"),
        (Format::Json, "{"),
        (Format::Yaml, "a: [1"),
    ] {
        let error = canon::canonical_form(format, input).unwrap_err();
        assert_eq!(error.kind, CanonErrorKind::Parse, "{format}: {error}");
        assert_eq!(error.format, Some(format));
        assert_eq!(error.reason(), ErrorReason::InvalidDocument);
    }

    let rendered_json =
        canon::diff_with_profile(Format::Json, r#"{"a":1}"#, r#"{"a":2}"#, Profile::Rendered)
            .unwrap_err();
    assert_eq!(rendered_json.kind, CanonErrorKind::UnsupportedProfile);
    assert_eq!(rendered_json.format, Some(Format::Json));
    assert_eq!(rendered_json.reason(), ErrorReason::UnsupportedFormat);
    let contract = rendered_json.to_contract_error();
    assert_eq!(contract.reason, ErrorReason::UnsupportedFormat);
    assert_eq!(contract.format.as_deref(), Some("json"));
    assert_eq!(contract.location, "/canon");
    let boxed: Box<lutaml_rs::contracts::ContractError> = rendered_json.clone().into();
    assert_eq!(boxed, contract);

    // Refusals (relative namespace URI, duplicate JSON key) are classified.
    let relative_ns =
        canon::canonical_form(Format::Xml, r#"<r xmlns:a="relative/uri"/>"#).unwrap_err();
    assert_eq!(relative_ns.kind, CanonErrorKind::Refusal);
    let duplicate = canon::canonical_form(Format::Json, r#"{"a":1,"a":2}"#).unwrap_err();
    assert_eq!(duplicate.kind, CanonErrorKind::Refusal);
}

#[test]
fn diff_json_renders_the_shared_binding_comparison_shape() {
    let wire = canon::diff_json(Format::Json, r#"{"a":1}"#, r#"{"a":2}"#, None).unwrap();
    let parsed: serde_json::Value = serde_json::from_str(&wire).unwrap();
    assert_eq!(parsed["format"], "json");
    assert_eq!(parsed["profile"], "default");
    assert_eq!(parsed["equivalent"], false);
    assert_eq!(parsed["differences"][0]["path"], "a");
    assert_eq!(parsed["differences"][0]["code"], "unequal_primitives");
    assert_eq!(parsed["differences"][0]["dimension"], "value");
    assert_eq!(parsed["differences"][0]["normative"], true);

    let strict = canon::diff_json(
        Format::Xml,
        "<r><!--a--><x/></r>",
        "<r><!--b--><x/></r>",
        Some(Profile::SpecFriendly),
    )
    .unwrap();
    let parsed: serde_json::Value = serde_json::from_str(&strict).unwrap();
    assert_eq!(parsed["format"], "xml");
    assert_eq!(parsed["profile"], "spec_friendly");
    assert_eq!(parsed["equivalent"], true);
    assert_eq!(parsed["differences"][0]["dimension"], "comments");
    assert_eq!(parsed["differences"][0]["normative"], false);
}
