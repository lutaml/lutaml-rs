//! Include/require resolution parity with `Lutaml::Lml::IncludeResolver`.
//!
//! The self-contained fixtures under `tests/fixtures/lml/includes/` mirror
//! the cases in the Ruby `include_resolver_spec.rb`: top-level include,
//! include inside a `models` body, nested relative includes, cycles,
//! flat-namespace collisions, unreadable includes, and the per-file SHA-256
//! manifest requested by issue #74.

use lutaml_rs::lml::{parse_lml, LmlErrorKind, LmlRuntime};
use std::path::PathBuf;

fn fixture_path(rel: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/lml/includes")
        .join(rel)
}

fn load(rel: &str) -> LmlRuntime {
    let path = fixture_path(rel);
    LmlRuntime::from_file(&path).unwrap_or_else(|error| panic!("cannot load {rel}: {error}"))
}

fn class_names(runtime: &LmlRuntime) -> Vec<String> {
    let mut names: Vec<String> = runtime
        .document()
        .classes
        .iter()
        .filter_map(|class| class.name.clone())
        .collect();
    names.sort();
    names
}

#[test]
fn include_splices_top_level_and_models_body_declarations() {
    for rel in ["main.lml", "models_body_main.lml"] {
        let runtime = load(rel);
        assert_eq!(
            class_names(&runtime),
            vec!["Mine".to_string(), "Shared".to_string()],
            "{rel} classes"
        );
        assert!(runtime.class("Mine").is_some(), "{rel}");
        assert!(runtime.class("Shared").is_some(), "{rel}");
        assert!(
            runtime.document().include_paths.is_empty(),
            "{rel}: include paths are consumed"
        );
        assert!(
            runtime.document().requires.is_empty(),
            "{rel}: requires are consumed"
        );
    }
}

#[test]
fn nested_includes_resolve_relative_to_the_including_file() {
    let runtime = load("main_relative.lml");
    assert_eq!(class_names(&runtime), vec!["Inner".to_string()]);
    assert!(runtime.class("Inner").is_some());
}

#[test]
fn cyclic_includes_are_refused() {
    let error = LmlRuntime::from_file(fixture_path("main_cycle.lml")).unwrap_err();
    assert_eq!(error.kind, LmlErrorKind::Validation, "{error:?}");
    assert_eq!(error.code.as_deref(), Some("parse/LML-003"));
    assert!(
        error.message.contains("circular include detected"),
        "{error}"
    );
    assert!(
        error.message.contains("cycle_a.lml"),
        "names the cycle entry: {error}"
    );
}

#[test]
fn missing_include_is_refused_with_diagnostic() {
    let error = LmlRuntime::from_file(fixture_path("main_missing.lml")).unwrap_err();
    assert_eq!(error.kind, LmlErrorKind::Validation, "{error:?}");
    assert_eq!(error.code.as_deref(), Some("parse/LML-003"));
    assert!(error.message.contains("cannot read include"), "{error}");
    assert!(error.message.contains("nope.lml"), "{error}");

    // Inline text also refuses a missing include (resolved against the
    // current directory), while a missing `require` stays tolerated for
    // inline round-trips.
    let inline =
        LmlRuntime::from_lml("include \"definitely-not-present-issue-74.lml\"").unwrap_err();
    assert_eq!(inline.code.as_deref(), Some("parse/LML-003"));
    let tolerated =
        LmlRuntime::from_lml("require \"definitely-not-present-issue-74.lml\"\nclass Kept { }")
            .unwrap();
    assert!(tolerated.class("Kept").is_some());
}

#[test]
fn flat_namespace_collision_is_refused() {
    let error = LmlRuntime::from_file(fixture_path("main_collision.lml")).unwrap_err();
    assert_eq!(error.kind, LmlErrorKind::Validation, "{error:?}");
    assert_eq!(error.code.as_deref(), Some("validation/LML-V01"));
    assert!(
        error.message.contains("duplicate declaration \"Mine\""),
        "{error}"
    );
    assert!(
        error.message.contains("collision_shared.lml"),
        "names the included file: {error}"
    );
    assert!(
        error.message.contains("flat namespace"),
        "states the flat-namespace rule: {error}"
    );
}

#[test]
fn include_splices_every_declaration_collection() {
    let runtime = load("main_declarations.lml");
    assert!(runtime.class("SharedDecl").is_some());
    assert!(runtime.class("Root").is_some());
    assert!(runtime.enum_definition("SharedEnum").is_some());
    assert!(runtime.data_type("SharedType").is_some());
    assert_eq!(
        runtime.enum_definition("SharedEnum").unwrap().values,
        vec!["alpha"]
    );
}

#[test]
fn include_manifest_lists_each_file_with_sha256() {
    let main_path = fixture_path("main.lml");
    let shared_path = fixture_path("shared.lml");
    let runtime = load("main.lml");
    let manifest = runtime.include_manifest();
    assert_eq!(manifest.len(), 2, "{manifest:?}");
    assert_eq!(manifest[0].path, main_path.to_string_lossy());
    assert_eq!(manifest[0].sha256, digest_file(&main_path));
    assert_eq!(manifest[1].path, shared_path.to_string_lossy());
    assert_eq!(manifest[1].sha256, digest_file(&shared_path));
    assert!(manifest
        .iter()
        .all(|entry| entry.sha256.starts_with("sha256:")));

    // Entries verify against the exact bytes and refuse tampered bytes.
    manifest[0]
        .verify(&std::fs::read(&main_path).unwrap())
        .unwrap();
    assert!(manifest[0].verify(b"tampered").is_err());

    // Depth-first resolution order: root, middle, nested inner.
    let nested = load("main_relative.lml");
    let paths: Vec<&str> = nested
        .include_manifest()
        .iter()
        .map(|entry| entry.path.as_str())
        .collect();
    assert_eq!(paths.len(), 3, "{paths:?}");
    assert!(paths[0].ends_with("/main_relative.lml"), "{paths:?}");
    assert!(paths[1].ends_with("/middle_relative.lml"), "{paths:?}");
    assert!(paths[2].ends_with("/sub/inner.lml"), "{paths:?}");

    // `require` participates in the same manifest.
    let required = load("main_require.lml");
    let paths: Vec<&str> = required
        .include_manifest()
        .iter()
        .map(|entry| entry.path.as_str())
        .collect();
    assert_eq!(paths.len(), 2, "{paths:?}");
    assert!(paths[0].ends_with("/main_require.lml"), "{paths:?}");
    assert!(paths[1].ends_with("/shared.lml"), "{paths:?}");

    // Inline text has no root entry; documents from transfers have none.
    let inline = LmlRuntime::from_lml("class Inline { }").unwrap();
    assert!(inline.include_manifest().is_empty());
}

#[test]
fn unresolved_include_syntax_is_carried_by_the_document_graph() {
    // Parsing alone does not read files; resolution is a loader concern.
    let document = parse_lml("include \"shared.lml\"\nclass Graph { }").unwrap();
    assert_eq!(document.include_paths, vec!["shared.lml".to_string()]);
    assert_eq!(document.classes.len(), 1);
}

fn digest_file(path: &std::path::Path) -> String {
    let bytes = std::fs::read(path).unwrap();
    lutaml_rs::lml::IncludeFile::digest(&bytes)
}
