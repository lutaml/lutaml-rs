//! LML profile interchange parity tests (LutaML Profile 1, lutaml/lutaml#2111,
//! lutaml/lutaml-rs#205): the normative profile corpus, canonical/JSON golden
//! parity with the Ruby engine, fixed points and profile capability APIs.

use lutaml_rs::lml::*;
use std::path::PathBuf;

fn fixture_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/lml")
}

fn read_fixture(rel: &str) -> String {
    std::fs::read_to_string(fixture_root().join(rel))
        .unwrap_or_else(|error| panic!("cannot read fixture {rel}: {error}"))
}

fn expectations() -> serde_json::Value {
    serde_json::from_str(&read_fixture("profiles/expectations.json")).unwrap()
}

#[test]
fn builtin_registry_exposes_the_reserved_profiles() {
    let registry = ProfileRegistry::builtin();
    let names = registry.profile_names();
    assert!(names.contains(&"primmel".to_string()), "{names:?}");
    assert!(names.contains(&"selagraph".to_string()), "{names:?}");

    let primmel = registry.resolve("primmel", Some("1.0")).unwrap();
    assert_eq!(primmel.namespace, "primmel");
    assert_eq!(primmel.uri, "urn:primmel:vocab:");
    assert_eq!(primmel.evaluator.as_deref(), Some("primmel-runtime"));
    assert_eq!(
        primmel.constructs,
        vec!["primmel::Check", "primmel::Requirement"]
    );

    let selagraph = registry.resolve("selagraph", Some("1.0")).unwrap();
    assert_eq!(selagraph.namespace, "selm");
    assert_eq!(selagraph.uri, "https://www.selagraph.org/ns/selm#");
    assert_eq!(selagraph.evaluator.as_deref(), Some("selagraph-engine"));
    assert_eq!(
        selagraph.constructs,
        vec!["selm::Document", "selm::Section"]
    );

    let declaration = registry.capability_declaration();
    assert_eq!(
        declaration["evaluators"],
        serde_json::json!(["primmel-runtime", "selagraph-engine"])
    );
    assert_eq!(declaration["profiles"].as_array().unwrap().len(), 2);

    // Exact version matching (LutaML Profile 1).
    assert!(registry.resolve("primmel", Some("1.0")).is_some());
    assert!(registry.resolve("primmel", Some("1.0.0")).is_none());
}

#[test]
fn profile_fixtures_match_ruby_goldens_and_are_fixed_points() {
    let expectations = expectations();
    for relative in expectations["positive"].as_array().unwrap() {
        let relative = relative.as_str().unwrap();
        let source = read_fixture(&format!("profiles/{relative}"));
        let document =
            parse_lml(&source).unwrap_or_else(|error| panic!("cannot parse {relative}: {error}"));
        let canonical = format_canonical(&document);
        assert_eq!(
            canonical,
            read_fixture(&format!("profiles/expected_canonical/{relative}")),
            "canonical golden for {relative}"
        );
        assert_eq!(
            to_json(&document).unwrap(),
            read_fixture(&format!("profiles/expected_json/{relative}.json")),
            "JSON golden for {relative}"
        );
        let reparsed = parse_lml(&canonical)
            .unwrap_or_else(|error| panic!("cannot reparse canonical {relative}: {error}"));
        assert_eq!(
            format_canonical(&reparsed),
            canonical,
            "canonical fixed point {relative}"
        );
        let from_json = from_json(&to_json(&document).unwrap())
            .unwrap_or_else(|error| panic!("cannot read JSON transfer {relative}: {error}"));
        assert_eq!(
            format_canonical(&from_json),
            canonical,
            "JSON roundtrip {relative}"
        );
    }
}

#[test]
fn construct_fixtures_match_ruby_goldens_and_are_fixed_points() {
    let expectations: serde_json::Value =
        serde_json::from_str(&read_fixture("constructs/expectations.json")).unwrap();
    for relative in expectations["fixtures"].as_array().unwrap() {
        let relative = relative.as_str().unwrap();
        let source = read_fixture(&format!("constructs/{relative}"));
        let document =
            parse_lml(&source).unwrap_or_else(|error| panic!("cannot parse {relative}: {error}"));
        let canonical = format_canonical(&document);
        assert_eq!(
            canonical,
            read_fixture(&format!("constructs/expected_canonical/{relative}")),
            "canonical golden for {relative}"
        );
        assert_eq!(
            to_json(&document).unwrap(),
            read_fixture(&format!("constructs/expected_json/{relative}.json")),
            "JSON golden for {relative}"
        );
        let reparsed = parse_lml(&canonical)
            .unwrap_or_else(|error| panic!("cannot reparse canonical {relative}: {error}"));
        assert_eq!(
            format_canonical(&reparsed),
            canonical,
            "canonical fixed point {relative}"
        );
    }
}

#[test]
fn unknown_and_own_profiles_resolve_with_contract_diagnostics() {
    let registry = ProfileRegistry::builtin();

    let unknown = parse_lml(&read_fixture("profiles/unknown/document.lml")).unwrap();
    let resolution = resolve_profile_requirements(&unknown, &registry);
    assert!(resolution.valid());
    assert!(resolution
        .diagnostics
        .iter()
        .any(|diagnostic| diagnostic.code == "LML-PROF-UNKNOWN-PROFILE"
            && diagnostic.severity == "warning"));
    assert_eq!(resolution.unknown[0].require_text(), "acme/2.0");
    let capability = &resolution.capabilities[0];
    assert_eq!(capability.name, "acme");
    assert_eq!(capability.namespace.as_deref(), Some("acme"));
    assert_eq!(capability.uri.as_deref(), Some("urn:acme:vocab:"));
    assert!(!capability.available);

    let own = parse_lml(&read_fixture("profiles/primmel/document.lml")).unwrap();
    let resolution = resolve_profile_requirements(&own, &registry);
    assert!(resolution.valid(), "{:?}", resolution.diagnostics);
    assert_eq!(resolution.requirements[0].require_text(), "primmel/1.0");
    assert_eq!(resolution.profiles[0].name, "primmel");
    assert!(resolution.capabilities[0].available);

    let mixed = parse_lml(&read_fixture("profiles/mixed/document.lml")).unwrap();
    let resolution = resolve_profile_requirements(&mixed, &registry);
    assert!(resolution.valid(), "{:?}", resolution.diagnostics);
    let names: Vec<&str> = resolution
        .capabilities
        .iter()
        .map(|capability| capability.name.as_str())
        .collect();
    assert!(names.contains(&"primmel"));
    assert!(names.contains(&"selagraph"));

    let malformed = parse_lml(&read_fixture(
        "profiles/negative/malformed-manifest-missing-field.lml",
    ))
    .unwrap();
    let resolution = resolve_profile_requirements(&malformed, &registry);
    assert!(!resolution.valid());
    assert!(resolution
        .diagnostics
        .iter()
        .any(|diagnostic| diagnostic.code == "LML-PROF-MANIFEST-INVALID"));
    assert!(LmlProfile::from_document(&malformed).is_err());

    let conflicting = parse_lml(&read_fixture(
        "profiles/negative/conflicting-profile-versions.lml",
    ))
    .unwrap();
    let resolution = resolve_profile_requirements(&conflicting, &registry);
    assert!(!resolution.valid());
    assert!(resolution
        .diagnostics
        .iter()
        .any(|diagnostic| diagnostic.code == "LML-PROF-CONFLICT"));
}

#[test]
fn runtime_profile_api_matches_the_ruby_engine() {
    let source = read_fixture("profiles/primmel/document.lml");
    let runtime = LmlRuntime::from_lml(&source).unwrap();
    assert_eq!(runtime.profile_requirements().len(), 1);
    assert_eq!(
        format_canonical(runtime.document()),
        read_fixture("profiles/expected_canonical/primmel/document.lml")
    );
    let registry = ProfileRegistry::builtin();
    let resolution = runtime.resolve_profiles(&registry);
    assert!(resolution.valid());
    assert_eq!(runtime.profile_capabilities(&registry)[0].name, "primmel");
    runtime.validate_profiles(&registry).unwrap();

    let manifest = LmlRuntime::from_lml(&read_fixture("profiles/primmel/profile.lml")).unwrap();
    let profile = manifest.validate_profile_manifest().unwrap();
    assert_eq!(profile.name, "primmel");
    assert_eq!(profile.version, "1.0");
    assert_eq!(
        manifest.profile("primmel").unwrap().uri,
        "urn:primmel:vocab:"
    );
}
