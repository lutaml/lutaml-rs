#![cfg(feature = "grammar")]

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use lutaml_rs::grammar::artifact::{
    compute_semantics_hash, ArtifactCache, ArtifactError, GrammarArtifact,
};
use lutaml_rs::grammar::lens::{
    canonical_json, canonical_sha256, GrammarLens, LensError, PutError,
};
use lutaml_rs::grammar::trivia::SourceRange;
use lutaml_rs::lml::bounds::LmlSecurityBounds;
use lutaml_rs::lml::parser::{
    severity_for, validate_block_comments, Diagnostic, LmlParser, DIAGNOSTIC_CODES, LML_ENTRY,
};
use serde_json::{json, Value};

const INI_INPUT: &str = "[core]\nname = x\n[extra]\ndebug = true\n";
const INI_CANONICAL_JSON: &str = r#"{"sections":[{"name":"core"},{"name":"extra"}],"settings":[{"key":"name","value":"x"},{"key":"debug","value":"true"}]}"#;
const INI_CANONICAL_PUT: &str = "[core]\n[extra]\nname = x\ndebug = true\n";
const INI_CANONICAL_SHA256: &str =
    "1ae756ad64921bd8b26a7dbaa237bae4c8a6329b02bb6f86334830f90006b307";

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("grammar")
        .join(name)
}

fn templates(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(key, template)| (key.to_string(), template.to_string()))
        .collect()
}

fn ini_lens() -> GrammarLens {
    GrammarLens::from_path(
        "ini",
        "main",
        fixture("ini.parg"),
        templates(&[
            ("sections", "[{name}]\n"),
            ("settings", "{key} = {value}\n"),
            ("comments", "{text}"),
        ]),
    )
    .expect("ini grammar loads")
}

fn ini_values() -> Value {
    json!({
        "sections": [{ "name": "core" }, { "name": "extra" }],
        "settings": [
            { "key": "name", "value": "x" },
            { "key": "debug", "value": "true" }
        ]
    })
}

fn rechecksum(mut envelope: Value) -> String {
    {
        let object = envelope.as_object_mut().expect("envelope object");
        object.remove("checksum");
        object.remove("byte_checksum");
    }
    let checksum = parsanol::parg::checksum_hex(&envelope).expect("checksum");
    envelope
        .as_object_mut()
        .unwrap()
        .insert("checksum".to_string(), Value::String(checksum));
    serde_json::to_string(&envelope).expect("serialize")
}

fn resign(mut envelope: Value) -> String {
    {
        let object = envelope.as_object_mut().expect("envelope object");
        object.remove("checksum");
        object.remove("byte_checksum");
        object.remove("semantics_hash");
    }
    let semantics = compute_semantics_hash(&envelope).expect("semantics hash");
    envelope
        .as_object_mut()
        .unwrap()
        .insert("semantics_hash".to_string(), Value::String(semantics));
    let checksum = parsanol::parg::checksum_hex(&envelope).expect("checksum");
    envelope
        .as_object_mut()
        .unwrap()
        .insert("checksum".to_string(), Value::String(checksum));
    serde_json::to_string(&envelope).expect("serialize")
}

// ---------------------------------------------------------------------------
// Artifact loading, verification, caching, packing
// ---------------------------------------------------------------------------

#[test]
fn parg_source_compiles_and_pins_identity() {
    let source = include_str!("fixtures/grammar/ini.parg");
    let artifact = GrammarArtifact::from_parg_source(source).expect("compiles");
    assert_eq!(artifact.grammar_name(), Some("IniBound"));
    assert_eq!(artifact.entry_names(), vec!["main"]);
    assert_eq!(
        artifact.source_hash(),
        lutaml_rs::grammar::artifact::source_sha256(source)
    );
    assert!(artifact.semantics_hash().starts_with("sha256:"));
    assert!(artifact.checksum().is_some());
    assert!(!artifact.is_packed());
    assert_eq!(artifact.key().source_hash, artifact.source_hash());
    assert!(
        artifact.run_tests().is_empty(),
        "embedded tests replay green"
    );
}

#[test]
fn sealed_json_verifies_checksum_source_and_semantics_hashes() {
    let artifact = GrammarArtifact::load_path(fixture("ini.parg")).expect("loads");
    let envelope_text = serde_json::to_string(artifact.envelope()).expect("envelope serializes");
    let reloaded = GrammarArtifact::from_json(&envelope_text).expect("reloads");
    assert_eq!(reloaded.source_hash(), artifact.source_hash());
    assert_eq!(reloaded.semantics_hash(), artifact.semantics_hash());

    // A tampered canonical checksum is refused by parsanol's loader.
    let mut tampered: Value = artifact.envelope().clone();
    tampered["checksum"] = Value::String("sha256:0000".to_string());
    let error = GrammarArtifact::from_json(&serde_json::to_string(&tampered).unwrap())
        .expect_err("checksum mismatch refuses");
    assert!(
        matches!(error, ArtifactError::Parsanol(_)),
        "expected parsanol checksum refusal, got {error:?}"
    );

    // A tampered semantics hash (with a re-signed checksum so the
    // canonical tier passes) is refused by our verifier.
    let mut semantics: Value = artifact.envelope().clone();
    semantics["semantics_hash"] = Value::String("sha256:00".to_string());
    let tampered_semantics = rechecksum(semantics);
    let error = GrammarArtifact::from_json(&tampered_semantics)
        .expect_err("semantics hash mismatch refuses");
    assert!(
        matches!(error, ArtifactError::SemanticsHashMismatch { .. }),
        "expected semantics mismatch, got {error:?}"
    );
    assert!(
        GrammarArtifact::pack_json(&tampered_semantics).is_err(),
        "pack_json verifies the same identity tiers before packing"
    );

    // A tampered source_hash (re-signed) is refused as well.
    let mut source_hash: Value = artifact.envelope().clone();
    source_hash["source_hash"] = Value::String("deadbeef".to_string());
    let error =
        GrammarArtifact::from_json(&resign(source_hash)).expect_err("source hash mismatch refuses");
    assert!(
        matches!(error, ArtifactError::SourceHashMismatch { .. }),
        "expected source hash mismatch, got {error:?}"
    );

    // Embedded source edits cannot hide behind a re-signed checksum.
    let mut source_edit: Value = artifact.envelope().clone();
    let source = source_edit["source"].as_str().unwrap();
    source_edit["source"] = Value::String(format!("{source} "));
    let error = GrammarArtifact::from_json(&resign(source_edit))
        .expect_err("embedded source mismatch refuses");
    assert!(
        matches!(
            error,
            ArtifactError::SemanticsHashMismatch { .. } | ArtifactError::SourceHashMismatch { .. }
        ),
        "unexpected {error:?}"
    );
}

#[test]
fn packed_carrier_round_trips_and_tampering_refuses() {
    let artifact = GrammarArtifact::from_parg_source(include_str!("fixtures/grammar/ini.parg"))
        .expect("compiles");
    let packed = artifact.to_packed();
    assert!(packed.starts_with(b"PARGBIN1"));
    assert!(GrammarArtifact::bytes_are_packed(&packed));
    GrammarArtifact::verify_packed(&packed).expect("packed verifies");

    let unpacked = GrammarArtifact::from_bytes(&packed).expect("unpacks");
    assert!(unpacked.is_packed());
    assert_eq!(unpacked.source_hash(), artifact.source_hash());
    assert_eq!(unpacked.semantics_hash(), artifact.semantics_hash());
    assert_eq!(
        unpacked.parse_and_bind("main", INI_INPUT).unwrap(),
        ini_values()
    );

    // pack_json verifies before packing.
    let envelope_text = serde_json::to_string(artifact.envelope()).unwrap();
    let repacked = GrammarArtifact::pack_json(&envelope_text).expect("packs verified json");
    assert_eq!(repacked, packed);

    // Flipping any payload byte breaks the packed sha256 digest.
    let mut corrupted = packed.clone();
    let last = corrupted.len() - 1;
    corrupted[last] ^= 0x01;
    assert!(GrammarArtifact::from_bytes(&corrupted).is_err());
    assert!(GrammarArtifact::verify_packed(&corrupted).is_err());
    assert!(GrammarArtifact::verify_packed(b"not packed").is_err());
}

#[test]
fn cache_reuses_artifacts_by_source_and_semantics_hash() {
    let cache = ArtifactCache::new();
    assert!(cache.is_empty());
    let source = include_str!("fixtures/grammar/ini.parg");
    let first = cache.load_parg_source(source).expect("first load");
    assert_eq!(cache.len(), 1);
    let second = cache.load_parg_source(source).expect("second load");
    assert!(
        Arc::ptr_eq(&first, &second),
        "repeated source load must return the cached artifact without recompiling"
    );
    assert_eq!(first.key().source_hash, first.source_hash());
    assert_eq!(first.key().semantics_hash, first.semantics_hash());
    assert!(cache
        .get(first.source_hash(), first.semantics_hash())
        .is_some());

    // Loading the same artifact through the JSON tier shares the entry.
    let envelope_text = serde_json::to_string(first.envelope()).unwrap();
    let via_json = cache.load_json(&envelope_text).expect("json load");
    assert!(Arc::ptr_eq(&first, &via_json));
    assert_eq!(cache.len(), 1);

    // A different grammar adds a second key.
    let other = cache
        .load_parg_source(include_str!("fixtures/grammar/ports.parg"))
        .expect("ports load");
    assert_eq!(cache.len(), 2);
    assert_ne!(other.key(), first.key());

    cache.clear();
    assert!(cache.is_empty());
}

#[test]
fn path_loader_prefers_a_packed_sibling_for_json_artifacts() {
    let artifact = GrammarArtifact::from_parg_source(include_str!("fixtures/grammar/ini.parg"))
        .expect("compiles");
    let packed = artifact.to_packed();
    let dir = std::env::temp_dir().join(format!(
        "lutaml-rs-grammar-pack-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let json_path = dir.join("ini.artifact.json");
    let packed_path = dir.join("ini.artifact.pargc");
    std::fs::write(
        &json_path,
        serde_json::to_string(artifact.envelope()).unwrap(),
    )
    .expect("write json");
    std::fs::write(&packed_path, &packed).expect("write packed");

    let direct = GrammarArtifact::load_path(&json_path).expect("direct load sibling");
    assert!(direct.is_packed(), "the packed sibling wins");

    let cache = ArtifactCache::new();
    let loaded = cache.load_path(&json_path).expect("loads sibling");
    assert!(loaded.is_packed(), "the packed sibling wins");
    assert_eq!(
        loaded.parse_and_bind("main", INI_INPUT).unwrap(),
        ini_values()
    );

    // Clean up only the files this test created.
    let _ = std::fs::remove_file(&json_path);
    let _ = std::fs::remove_file(&packed_path);
    let _ = std::fs::remove_dir(&dir);
}

// ---------------------------------------------------------------------------
// GrammarLens: Get / Put / canonical identity / spec hooks
// ---------------------------------------------------------------------------

#[test]
fn grammar_lens_get_binding_and_canonical_identity() {
    let lens = ini_lens();
    let bound = lens.values(INI_INPUT).expect("parses");
    assert_eq!(bound, ini_values());
    assert_eq!(lens.parse_and_bind(INI_INPUT).unwrap(), ini_values());

    assert_eq!(
        canonical_json(&bound).expect("canonical"),
        INI_CANONICAL_JSON
    );
    assert_eq!(lens.canonical_json(&bound).unwrap(), INI_CANONICAL_JSON);
    assert_eq!(
        canonical_sha256(&bound).expect("sha256"),
        INI_CANONICAL_SHA256
    );
    assert_eq!(lens.canonical_sha256(&bound).unwrap(), INI_CANONICAL_SHA256);

    // Key order is irrelevant to the canonical identity.
    let reordered: Value = serde_json::from_str(
        r#"{"settings":[{"value":"x","key":"name"},{"key":"debug","value":"true"}],"sections":[{"name":"core"},{"name":"extra"}]}"#,
    )
    .unwrap();
    assert_eq!(canonical_json(&reordered).unwrap(), INI_CANONICAL_JSON);
    assert_eq!(canonical_sha256(&reordered).unwrap(), INI_CANONICAL_SHA256);

    // Uncast leaves keep their source spelling ("007" stays text).
    let leading = lens
        .values("[core]\nport = 007\n")
        .expect("leading zeros parse");
    assert_eq!(leading["settings"][0]["value"], json!("007"));

    // Bad syntax is refused, not silently bound.
    let error = lens.values("[unclosed").expect_err("syntax error");
    assert!(error.is_parse_failure(), "{error:?}");
}

#[test]
fn grammar_lens_declared_casts_and_pubid_text_values() {
    let ports = GrammarLens::from_path("ports", "main", fixture("ports.parg"), BTreeMap::new())
        .expect("ports loads");
    assert_eq!(ports.values("8080").unwrap(), json!({"port": 8080}));

    let pubid = GrammarLens::from_path("pubid", "main", fixture("pubid_gb.parg"), BTreeMap::new())
        .expect("pubid loads");
    let bound = pubid.values("T/GZAEPI 001—2018").expect("pubid parses");
    assert_eq!(
        bound,
        json!({
            "publisher_code": "T/GZAEPI",
            "number": "001",
            "year": "2018"
        })
    );
    let bound = pubid.values("GB/T 1.1-2020").expect("pubid parses");
    assert_eq!(
        bound,
        json!({
            "publisher_code": "GB/T",
            "number": "1",
            "part": "1",
            "year": "2020"
        })
    );
}

#[test]
fn grammar_lens_put_renders_templates_and_getput_holds() {
    let lens = ini_lens();
    let bound = lens.values(INI_INPUT).unwrap();
    assert_eq!(lens.write(&bound).unwrap(), INI_CANONICAL_PUT);

    // GetPut: serialize, parse again, the same model / canonical identity.
    let rendered = lens.write(&bound).unwrap();
    let rebound = lens.values(&rendered).unwrap();
    assert_eq!(rebound, bound);
    assert_eq!(
        lens.canonical_sha256(&rebound).unwrap(),
        INI_CANONICAL_SHA256
    );
}

#[test]
fn grammar_lens_writer_preserves_false_and_nil_rule() {
    let lens = GrammarLens::from_source(
        "flags",
        "main",
        include_str!("fixtures/grammar/ports.parg"),
        templates(&[("port", "port={value}\n")]),
    )
    .unwrap();
    // false renders "false", never empty.
    let false_values = json!({ "port": false });
    assert_eq!(lens.write(&false_values).unwrap(), "port=false\n");
    // A nil top-level attribute emits nothing (the Ruby nil rule).
    let null_values = json!({ "port": null });
    assert_eq!(lens.write(&null_values).unwrap(), "");
    // A present field set to false on an item object renders "false";
    // a present null field renders empty.
    let item_values = json!({ "port": { "value": false } });
    assert_eq!(lens.write(&item_values).unwrap(), "port=false\n");
    let item_null = json!({ "port": { "value": null } });
    assert_eq!(lens.write(&item_null).unwrap(), "port=\n");
}

#[test]
fn grammar_lens_writer_refuses_missing_templates_and_fields() {
    let lens = ini_lens();
    let values = json!({ "sections": [], "orphan": "x" });
    let error = lens.write(&values).unwrap_err();
    assert!(error.is_missing_template());
    assert!(matches!(
        error,
        LensError::Write(PutError::MissingTemplate { ref attribute }) if attribute == "orphan"
    ));

    let bad_template = GrammarLens::from_source(
        "ini_bad",
        "main",
        include_str!("fixtures/grammar/ini.parg"),
        templates(&[("sections", "[{no_such_field}]\n")]),
    )
    .unwrap();
    let values = json!({ "sections": [{ "name": "core" }] });
    let error = bad_template.write(&values).unwrap_err();
    assert!(error.is_missing_template());
    assert!(matches!(
        error,
        LensError::Write(PutError::MissingTemplateField { ref attribute, ref field })
            if attribute == "sections" && field == "no_such_field"
    ));

    let error = lens.write(&json!(["not", "an", "object"])).unwrap_err();
    assert!(matches!(error, LensError::Write(PutError::NotAnObject)));

    // A lens without put templates refuses a non-empty map with the
    // missing-template error.
    let unwritable =
        GrammarLens::from_path("plain", "main", fixture("ini.parg"), BTreeMap::new()).unwrap();
    assert!(!unwritable.writer_available());
    let error = unwritable.write(&ini_values()).unwrap_err();
    assert!(matches!(
        error,
        LensError::Write(PutError::MissingTemplate { .. })
    ));
}

#[test]
fn grammar_lens_render_and_derive_hooks_run_artifact_specs() {
    let source = r#"grammar CodeFmt version "1.0.0" edition 2 {
  code = ( 1*%x30-39 ) as code
  entry main: code
  bindings code {
    code -> code (string)
  }
  test main { example "0042" { code: "0042" } }
}
"#;
    let mut envelope = parsanol::parg::frontend::envelope::compile_source(source)
        .expect("fixture compiles")
        .clone();
    envelope["render"] = json!({
        "default": [
            { "type": "literal", "text": "urn:" },
            { "type": "field", "field": "code" }
        ]
    });
    envelope["derive"] = json!({ "urn": "urn:{code}" });
    let artifact = GrammarArtifact::from_json(&resign(envelope)).expect("re-signed loads");
    let lens = GrammarLens::new("code", artifact, "main", templates(&[]));

    assert_eq!(lens.render_string("0042", "default").unwrap(), "urn:0042");
    assert_eq!(lens.string_format("0042", "default").unwrap(), "urn:0042");
    assert_eq!(lens.derive_string("0042", "urn").unwrap(), "urn:0042");
    let bound = lens.values("0042").unwrap();
    assert_eq!(bound, json!({"code": "0042"}));
    assert_eq!(lens.render_bound("default", &bound).unwrap(), "urn:0042");
    assert_eq!(lens.derive("urn", &bound).unwrap(), "urn:0042");
}

// ---------------------------------------------------------------------------
// Trivia side channel (card 06, option (c))
// ---------------------------------------------------------------------------

const TRIVIA_INI_GRAMMAR: &str = r#"grammar TriviaIni version "1.0.0" edition 2 {
  nl = %x0A
  ws = *( " " / %x09 )
  line_comment = ";" ( *( !nl ANY ) ) [ nl ]
  block_comment = "/*" ( *( !"*/" ANY ) ) "*/"
  section = ( ws "[" ( 1*name_char ) as name "]" ws ) as section
  setting = ( ws key ws "=" ws value ws ) as setting
  atomic key = ( 1*key_char ) as key
  atomic value = ( 1*value_char ) as value
  atomic key_char = %x21 / %x23-2B / %x2D-3C / %x3E-7E
  atomic value_char = %x21 / %x23-2B / %x2D-3C / %x3E-7E
  atomic name_char = %x21-22 / %x24-2B / %x2D-5C / %x5E-7E
  item = ( section / setting ) as item
  list = item *( "," item ) [ "," ]
  skip = trivia capture: comments
  trivia = 1*( 1*" " / line_comment / block_comment / nl )
  bindings list {
    name -> sections[].name (string)
    key -> settings[].key (string)
    value -> settings[].value (string)
  }
  entry main: list
}
"#;

fn trivia_lens() -> GrammarLens {
    GrammarLens::from_source(
        "ini_trivia",
        "main",
        TRIVIA_INI_GRAMMAR,
        templates(&[
            ("sections", "[{name}],\n"),
            ("settings", "{key} = {value},\n"),
        ]),
    )
    .expect("trivia grammar compiles")
}

#[test]
fn trivia_capture_spans_surface_alongside_the_bound_map() {
    let source = r##"grammar ConformanceTriviaCapture version "1.0.0" edition 2 {
  line_comment = "//" ( *( !newline ANY ) )
  block_comment = "/*" ( *( !"*/" ANY ) ) "*/"
  newline = %x0A
  word = ( 1*( ALPHA ) ) as word
  num = ( 1*( DIGIT ) ) as num
  item = ( word / num ) as item
  list = ( item *( "," item ) ) as list
  skip = trivia capture: comments
  trivia = 1*( ( 1*" " ) / line_comment / block_comment / newline )
  entry document: list
}
"##;
    let lens = GrammarLens::from_source("tc", "document", source, BTreeMap::new())
        .expect("trivia fixture compiles");

    let input = "alpha /* intro */ , 42";
    let (bound, trivia) = lens.parse_with_trivia(input).expect("parses");
    assert_eq!(bound, json!({}));
    assert_eq!(trivia.len(), 1);
    let span = &trivia[0];
    assert_eq!(span.text, "/* intro */");
    assert_eq!(span.kind, "block_comment");
    assert_eq!(span.range, SourceRange::new(6, 17));
    assert_eq!(&input[span.range.start..span.range.end], span.text);
    assert_eq!(span.line_column(input), (1, 7));
    assert!(!span.anchor.capture_path.is_empty());

    let input = "alpha // head\n, 42";
    let (_, trivia) = lens.parse_with_trivia(input).expect("parses");
    assert_eq!(trivia.len(), 1);
    assert_eq!(trivia[0].text, "// head");
    assert_eq!(trivia[0].line_ending, "\n");
    assert_eq!(trivia[0].kind, "line_comment");
    assert_eq!(trivia[0].range, SourceRange::new(6, 13));
    assert_eq!(
        &input[trivia[0].range.start..trivia[0].range.end],
        "// head"
    );

    let (bound, trivia) = lens.parse_with_trivia("alpha, 42").expect("parses");
    assert_eq!(bound, json!({}));
    assert!(trivia.is_empty());
    assert_eq!(lens.values("alpha, 42").unwrap(), bound);
}

#[test]
fn trivia_ini_parse_edit_write_reparse_preserves_comments() {
    let lens = trivia_lens();
    let input = "; top\n[core],\nname = x,\n; before debug\ndebug = true,\n";
    let (mut bound, trivia) = lens.parse_with_trivia(input).expect("parses");
    assert_eq!(
        bound,
        json!({
            "sections": [{ "name": "core" }],
            "settings": [
                { "key": "name", "value": "x" },
                { "key": "debug", "value": "true" }
            ]
        })
    );
    assert_eq!(trivia.len(), 2, "trivia: {trivia:?}");
    assert_eq!(trivia[0].text, "; top");
    assert_eq!(trivia[0].line_ending, "\n");
    assert_eq!(trivia[0].kind, "line_comment");
    assert_eq!(trivia[0].anchor.attribute.as_deref(), Some("sections"));
    assert_eq!(trivia[0].anchor.identity_field.as_deref(), Some("name"));
    assert_eq!(trivia[0].anchor.identity_value.as_deref(), Some("core"));
    assert_eq!(trivia[1].text, "; before debug");
    assert_eq!(trivia[1].line_ending, "\n");
    assert_eq!(trivia[1].kind, "line_comment");
    assert_eq!(trivia[1].anchor.attribute.as_deref(), Some("settings"));
    assert_eq!(trivia[1].anchor.identity_field.as_deref(), Some("key"));
    assert_eq!(trivia[1].anchor.identity_value.as_deref(), Some("debug"));
    for span in &trivia {
        assert_eq!(
            &input[span.range.start..span.range.end],
            span.text,
            "range slices back to the captured text"
        );
    }

    // Empty-trivia write is exactly the canonical Put.
    assert_eq!(
        lens.write_with_trivia(&bound, &[]).unwrap(),
        lens.write(&bound).unwrap()
    );

    // The untouched write reproduces the input text and the comment
    // stays before the setting it was attached to.
    assert_eq!(lens.write_with_trivia(&bound, &trivia).unwrap(), input);

    // Edit: reorder settings (debug first) and change the name value.
    bound["settings"] = json!([
        { "key": "debug", "value": "true" },
        { "key": "name", "value": "y" }
    ]);
    let written = lens
        .write_with_trivia(&bound, &trivia)
        .expect("writes with trivia");
    assert_eq!(
        written,
        "; top\n[core],\n; before debug\ndebug = true,\nname = y,\n"
    );

    // Re-parse: the edit is present and every comment is preserved at
    // its re-anchored node.
    let (again, again_trivia) = lens.parse_with_trivia(&written).expect("re-parses");
    assert_eq!(
        again,
        json!({
            "sections": [{ "name": "core" }],
            "settings": [
                { "key": "debug", "value": "true" },
                { "key": "name", "value": "y" }
            ]
        })
    );
    assert_eq!(
        again_trivia
            .iter()
            .map(|span| span.text.as_str())
            .collect::<Vec<_>>(),
        vec!["; top", "; before debug"]
    );
    assert!(again_trivia.iter().all(|span| span.line_ending == "\n"));
    assert_eq!(
        again_trivia[1].anchor.identity_value.as_deref(),
        Some("debug")
    );

    // Insertion of a new item before the anchored item keeps the comment
    // with its identity (index changes, identity match re-anchors it).
    let mut inserted = again.clone();
    inserted["settings"] = json!([
        { "key": "alpha", "value": "1" },
        { "key": "debug", "value": "true" },
        { "key": "name", "value": "y" }
    ]);
    let reordered = lens
        .write_with_trivia(&inserted, &again_trivia)
        .expect("writes reordered");
    assert_eq!(
        reordered,
        "; top\n[core],\nalpha = 1,\n; before debug\ndebug = true,\nname = y,\n"
    );
}

// ---------------------------------------------------------------------------
// LML parser boundary and structured diagnostics
// ---------------------------------------------------------------------------

#[test]
fn lml_parser_parses_through_the_sealed_artifact() {
    let parser = LmlParser::from_path(fixture("lml.artifact.json")).expect("sealed artifact loads");
    assert_eq!(parser.entry(), LML_ENTRY);
    let input = r#"lml "1.0"
models Ini {
  class Setting {
    attribute key, String { cardinality 1 }
  }
}
"#;
    let tree = parser.parse(input).expect("LML parses");
    assert!(tree.is_object(), "expected shape object: {tree}");
    let rendered = serde_json::to_string(&tree).unwrap();
    assert!(rendered.contains("Setting"), "{rendered}");
    assert!(rendered.contains("key"), "{rendered}");

    // A packed carrier of the same artifact parses identically.
    let packed = parser.artifact().to_packed();
    assert!(GrammarArtifact::bytes_are_packed(&packed));
    let packed_parser = LmlParser::from_bytes(&packed).expect("packed loads");
    assert_eq!(packed_parser.parse(input).unwrap(), tree);
}

#[test]
fn lml_parser_parses_every_rs3001_fixture() {
    let parser = LmlParser::from_path(fixture("lml.artifact.json")).expect("sealed artifact loads");
    let dir = fixture("rs3001");
    let mut paths: Vec<PathBuf> = std::fs::read_dir(&dir)
        .expect("rs3001 fixture directory")
        .map(|entry| entry.expect("dir entry").path())
        .filter(|path| path.extension().and_then(|ext| ext.to_str()) == Some("lml"))
        .collect();
    paths.sort();
    assert_eq!(paths.len(), 26, "the RS 3001 fixture set is complete");
    for path in paths {
        let input = std::fs::read_to_string(&path).expect("fixture readable");
        let file = path.file_name().unwrap().to_string_lossy();
        parser
            .parse_file(&input, Some(file.to_string()))
            .unwrap_or_else(|error| panic!("{file}: {error}"));
    }
}

#[test]
fn lml_parser_emits_structured_parse_diagnostics() {
    let parser = LmlParser::from_path(fixture("lml.artifact.json")).expect("sealed artifact loads");
    let error = parser
        .parse_file("models M { class { } }", Some("bad.lml"))
        .expect_err("malformed LML is refused");
    assert_eq!(error.code, "parse/LML-001");
    assert_eq!(error.severity, "error");
    assert_eq!(error.file.as_deref(), Some("bad.lml"));
    assert_eq!(
        error.remedy.as_deref(),
        Some("Fix the syntax at the reported position.")
    );
    assert!(
        error.message.to_lowercase().contains("parse failed"),
        "{error}"
    );
    assert!(error.to_string().starts_with("bad.lml:"), "{error}");
    assert!(error.to_string().contains("[parse/LML-001]"));
}

#[test]
fn lml_preprocessor_rejects_unterminated_block_comment() {
    let input = "class X {\n/* never closed\n";
    let error = validate_block_comments(input, Some("bad.lml")).expect_err("refuses");
    assert_eq!(error.code, "parse/LML-002");
    assert_eq!(error.severity, "error");
    assert_eq!(error.file.as_deref(), Some("bad.lml"));
    assert_eq!(error.line, Some(2));
    assert_eq!(error.column, Some(1));
    assert_eq!(
        error.remedy.as_deref(),
        Some("Terminate the block comment with */.")
    );
    assert_eq!(
        error.to_string(),
        "bad.lml:2:1: [parse/LML-002] unterminated block comment\n  remedy: Terminate the block comment with */."
    );

    // Quotes and line comments shield `/*`.
    assert!(validate_block_comments("title \"/* ok */\"", None).is_ok());
    assert!(validate_block_comments("// /* line comment\nclass A {}", None).is_ok());
    assert!(validate_block_comments("/* closed */ class A {}", None).is_ok());
    assert!(validate_block_comments("'/* single quoted */'", None).is_ok());
    // Escaped quotes do not close the string early.
    assert!(validate_block_comments("\"a \\\" /* still string\"", None).is_ok());
}

#[test]
fn lml_parser_maps_preprocessor_diagnostic_with_file() {
    let parser = LmlParser::from_path(fixture("lml.artifact.json")).expect("sealed artifact loads");
    let error = parser
        .parse_file("class A {\n  /* open", Some("x.lml"))
        .expect_err("unterminated comment refused before parse");
    assert_eq!(error.code, "parse/LML-002");
    assert_eq!(error.file.as_deref(), Some("x.lml"));
    assert_eq!(error.line, Some(2));
    assert_eq!(error.column, Some(3));
}

fn json_stats(value: &Value) -> (usize, usize, usize) {
    // (max container depth, max array length, total nodes)
    let mut stack = vec![(value, 0usize)];
    let (mut depth, mut arrays, mut nodes) = (0usize, 0usize, 0usize);
    while let Some((node, current)) = stack.pop() {
        nodes += 1;
        match node {
            Value::Array(items) => {
                let next = current + 1;
                depth = depth.max(next);
                arrays = arrays.max(items.len());
                for item in items {
                    stack.push((item, next));
                }
            }
            Value::Object(map) => {
                let next = current + 1;
                depth = depth.max(next);
                for item in map.values() {
                    stack.push((item, next));
                }
            }
            _ => {}
        }
    }
    (depth, arrays, nodes)
}

#[test]
fn diagnostic_catalog_matches_ruby_codes() {
    assert_eq!(DIAGNOSTIC_CODES.len(), 27);
    let codes: Vec<&str> = DIAGNOSTIC_CODES.iter().map(|(code, _, _)| *code).collect();
    for required in [
        "parse/LML-001",
        "parse/LML-002",
        "parse/LML-003",
        "transfer/LML-T01",
        "validation/LML-V01",
        "validation/LML-V11",
        "hydration/LML-H01",
        "contract/LML-C01",
        "contract/LML-C06",
        "security/LML-S01",
        "security/LML-S02",
        "security/LML-S03",
        "security/LML-S04",
        "security/LML-S05",
    ] {
        assert!(codes.contains(&required), "missing {required}");
    }
    assert_eq!(severity_for("contract/LML-C06"), Some("warning"));
    assert_eq!(severity_for("parse/LML-001"), Some("error"));
    assert_eq!(severity_for("no/such"), None);

    let diagnostic = Diagnostic::build("parse/LML-003", "cannot read include")
        .with_file(Some("main.lml"))
        .with_location(Some(4), Some(2), Some(5));
    assert_eq!(diagnostic.severity, "error");
    assert_eq!(diagnostic.length, Some(5));
    assert_eq!(
        diagnostic.remedy.as_deref(),
        Some("Check the include path and the included file.")
    );
    assert_eq!(diagnostic.location(), "main.lml:4:2: ");
    assert!(diagnostic
        .to_string()
        .contains("[parse/LML-003] cannot read include"));
    assert!(diagnostic
        .to_string()
        .contains("remedy: Check the include path"));

    let warning = Diagnostic::build("contract/LML-C06", "old version");
    assert_eq!(warning.severity, "warning");
    assert!(warning.location().is_empty());
    assert!(warning.remedy.is_some());
}

// ---------------------------------------------------------------------------
// Grammar-constrained generation (issue #1699)
// ---------------------------------------------------------------------------

use lutaml_rs::grammar::constrained::{
    ArtifactIdentity, ConstrainedDecoder, ConstrainedState, ConstraintDescriptor, ConstraintError,
    GenerationStatus, GrammarDeclaration, RuleBinding, DESCRIPTOR_FORMAT,
};
use lutaml_rs::lml::parse_lml;

const CONSTRAINED_GOLDEN: &str = include_str!("fixtures/grammar/constrained_states.json");

fn constrained_golden() -> Value {
    serde_json::from_str(CONSTRAINED_GOLDEN).expect("constrained golden fixture parses")
}

fn grammar_file(name: &str) -> &'static str {
    match name {
        "ini" => "ini.parg",
        "ports" => "ports.parg",
        "pubid" => "pubid_gb.parg",
        other => panic!("unknown constrained golden grammar {other:?}"),
    }
}

#[test]
fn constrained_descriptor_is_derived_from_the_verified_artifact() {
    let artifact = GrammarArtifact::load_path(fixture("ini.parg")).expect("ini loads");
    let descriptor = ConstraintDescriptor::from_artifact(&artifact, "main").expect("descriptor");
    assert_eq!(descriptor.format, DESCRIPTOR_FORMAT);
    assert_eq!(descriptor.source_hash, artifact.source_hash());
    assert_eq!(descriptor.semantics_hash, artifact.semantics_hash());
    assert_eq!(descriptor.checksum.as_deref(), artifact.checksum());
    assert_eq!(descriptor.grammar.as_deref(), Some("IniBound"));
    assert_eq!(descriptor.version.as_deref(), Some("1.0.0"));
    assert_eq!(descriptor.entry, "main");
    assert_eq!(descriptor.root, "ini");
    assert_eq!(descriptor.bindings, artifact.bindings("main"));
    assert_eq!(descriptor.terminals.len(), 18);
    assert!(descriptor
        .terminals
        .iter()
        .all(|terminal| terminal.kind == lutaml_rs::grammar::TerminalKind::Class));
    assert_eq!(descriptor.declaration, None);
    assert_eq!(
        descriptor.compute_digest().unwrap(),
        descriptor.descriptor_sha256
    );

    // Deterministic derivation: same artifact and entry give identical bytes.
    let again = ConstraintDescriptor::from_artifact(&artifact, "main").unwrap();
    assert_eq!(descriptor, again);
    assert_eq!(descriptor.to_json(), again.to_json());
    let via_path = ConstraintDescriptor::from_path(fixture("ini.parg"), "main").unwrap();
    assert_eq!(descriptor, via_path);
    let round = ConstraintDescriptor::from_json(&descriptor.to_json()).unwrap();
    assert_eq!(descriptor, round);

    // Terminals come from the artifact grammar atoms, not a second grammar.
    let grammar = artifact.parsanol().grammar("main").unwrap();
    let mut expected = std::collections::BTreeSet::new();
    for atom in &grammar.atoms {
        match atom {
            parsanol::portable::grammar::Atom::Str { pattern } => {
                expected.insert((lutaml_rs::grammar::TerminalKind::Literal, pattern.clone()));
            }
            parsanol::portable::grammar::Atom::Re { pattern } => {
                expected.insert((lutaml_rs::grammar::TerminalKind::Class, pattern.clone()));
            }
            _ => {}
        }
    }
    let actual: std::collections::BTreeSet<_> = descriptor
        .terminals
        .iter()
        .map(|terminal| (terminal.kind, terminal.pattern.clone()))
        .collect();
    assert_eq!(actual, expected);

    // Ports declares one class terminal and one binding.
    let ports = GrammarArtifact::load_path(fixture("ports.parg")).unwrap();
    let ports_descriptor = ConstraintDescriptor::from_artifact(&ports, "main").unwrap();
    assert_eq!(ports_descriptor.root, "main");
    assert_eq!(ports_descriptor.terminals.len(), 1);
    assert_eq!(ports_descriptor.terminals[0].pattern, r"[\x30-\x39]");
    assert_eq!(ports_descriptor.bindings.len(), 1);
}

#[test]
fn constrained_descriptor_pins_golden_and_refuses_stale_identity() {
    let golden = constrained_golden();
    assert_eq!(golden["format"], DESCRIPTOR_FORMAT);
    let descriptors = golden["descriptors"].as_object().unwrap();
    for (name, pin) in descriptors {
        let entry = pin["entry"].as_str().unwrap();

        // The envelope checksum includes the parsanol compiler version,
        // so a pure dependency bump changes checksum and descriptor_sha256
        // (which digests the checksum) without any grammar change. Pin
        // the checksum against the compiled artifact's own verified
        // envelope and keep source_hash, semantics_hash, terminals,
        // bindings and the state cases as the cross-runtime contract.
        let artifact = GrammarArtifact::load_path(fixture(grammar_file(name))).unwrap();
        let identity = ArtifactIdentity::of(&artifact);
        let decoder =
            ConstrainedDecoder::with_identity(artifact.clone(), entry, &identity).unwrap();
        let descriptor = decoder.descriptor();
        assert_eq!(descriptor.format, pin["format"], "{name}");
        assert_eq!(descriptor.entry, pin["entry"], "{name}");
        assert_eq!(descriptor.root, pin["root"], "{name}");
        assert_eq!(
            descriptor.grammar.as_deref(),
            pin["grammar"].as_str(),
            "{name}"
        );
        assert_eq!(
            descriptor.version.as_deref(),
            pin["version"].as_str(),
            "{name}"
        );
        assert_eq!(descriptor.source_hash, pin["source_hash"], "{name}");
        assert_eq!(descriptor.semantics_hash, pin["semantics_hash"], "{name}");
        assert_eq!(
            descriptor.checksum.as_deref(),
            artifact.checksum(),
            "{name}"
        );
        assert_eq!(
            descriptor.terminals.len() as u64,
            pin["terminal_count"].as_u64().unwrap(),
            "{name}"
        );
        assert_eq!(
            descriptor.bindings.len() as u64,
            pin["binding_count"].as_u64().unwrap(),
            "{name}"
        );
        assert_eq!(
            descriptor.compute_digest().unwrap(),
            descriptor.descriptor_sha256,
            "{name}"
        );
        // The descriptor round-trips through its canonical JSON.
        let reloaded = ConstraintDescriptor::from_json(&descriptor.to_json()).unwrap();
        assert_eq!(&reloaded, descriptor, "{name}");
    }

    let ini = GrammarArtifact::load_path(fixture("ini.parg")).unwrap();
    let ports = GrammarArtifact::load_path(fixture("ports.parg")).unwrap();
    let ini_identity = ArtifactIdentity::of(&ini);
    let ports_identity = ArtifactIdentity::of(&ports);
    assert!(ini_identity.matches(&ini_identity));
    assert!(!ini_identity.matches(&ports_identity));

    // A matching identity opens; a mismatched pin refuses.
    let decoder = ConstrainedDecoder::with_identity(ini.clone(), "main", &ini_identity).unwrap();
    assert_eq!(decoder.descriptor().source_hash, ini_identity.source_hash);
    let error = ConstrainedDecoder::with_identity(ports.clone(), "main", &ini_identity)
        .expect_err("stale identity refuses");
    assert!(matches!(error, ConstraintError::IdentityMismatch { .. }));

    // A descriptor built for ini is refused against the ports artifact.
    let ini_descriptor = decoder.descriptor().clone();
    let error = ConstrainedDecoder::from_descriptor(ports.clone(), &ini_descriptor)
        .expect_err("stale descriptor refuses against another artifact");
    assert!(matches!(error, ConstraintError::IdentityMismatch { .. }));

    // A descriptor with the correct artifact identity but a stale expected
    // pin refuses via from_json_with_identity.
    let ini_json = ini_descriptor.to_json();
    let error = ConstraintDescriptor::from_json_with_identity(&ini_json, &ports_identity)
        .expect_err("stale expected identity refuses");
    assert!(matches!(error, ConstraintError::IdentityMismatch { .. }));
    let parsed = ConstraintDescriptor::from_json_with_identity(&ini_json, &ini_identity).unwrap();
    assert_eq!(parsed, ini_descriptor);

    // Tampering with the descriptor digest is refused.
    let mut tampered: Value = serde_json::from_str(&ini_json).unwrap();
    tampered["descriptor_sha256"] =
        json!("0000000000000000000000000000000000000000000000000000000000000000");
    let error = ConstraintDescriptor::from_json(&tampered.to_string())
        .expect_err("tampered digest refuses");
    assert!(matches!(
        error,
        ConstraintError::DescriptorDigestMismatch { .. }
    ));

    // A stale source hash re-sealed with a fresh digest still fails the
    // expected identity pin.
    let mut stale: ConstraintDescriptor =
        serde_json::from_str(&ini_json).expect("descriptor deserializes");
    stale.source_hash = "deadbeef".repeat(8);
    stale.descriptor_sha256 = stale.compute_digest().unwrap();
    let stale_json = stale.to_json();
    let error = ConstraintDescriptor::from_json_with_identity(&stale_json, &ini_identity)
        .expect_err("stale source_hash refuses");
    assert!(matches!(error, ConstraintError::IdentityMismatch { .. }));

    // An unsupported format is refused even with a valid digest.
    let mut other_format: ConstraintDescriptor =
        serde_json::from_str(&ini_json).expect("descriptor deserializes");
    other_format.format = "lutaml-constrained/v999".to_string();
    other_format.descriptor_sha256 = other_format.compute_digest().unwrap();
    let error = ConstraintDescriptor::from_json(&other_format.to_json())
        .expect_err("unknown descriptor format refuses");
    assert!(matches!(error, ConstraintError::InvalidDescriptor(_)));

    // Unknown entries are refused by name.
    let error = ConstraintDescriptor::from_artifact(&ini, "missing").unwrap_err();
    assert!(matches!(
        error,
        ConstraintError::UnknownEntry { ref entry, ref entries }
            if entry == "missing" && entries == &vec!["main".to_string()]
    ));

    // A wrong checksum pin is refused even when the hashes match.
    let wrong_checksum = ArtifactIdentity {
        checksum: Some("sha256:00".to_string()),
        ..ini_identity.clone()
    };
    let error = ConstraintDescriptor::from_json_with_identity(&ini_json, &wrong_checksum)
        .expect_err("wrong checksum pin refuses");
    assert!(matches!(error, ConstraintError::IdentityMismatch { .. }));
}

#[test]
fn constrained_descriptor_records_the_lml_grammar_declaration() {
    let document = parse_lml(include_str!("fixtures/lml/grammar_lens/ini_block.lml"))
        .expect("grammar lens LML parses");
    let declaration = &document.grammars[0];
    let artifact = GrammarArtifact::load_path(fixture("ini.parg")).unwrap();
    let descriptor =
        ConstraintDescriptor::from_artifact_with_declaration(&artifact, "main", Some(declaration))
            .expect("declaration attaches");
    let attached = descriptor
        .declaration
        .as_ref()
        .expect("declaration recorded");
    assert_eq!(attached.name.as_deref(), Some("ini"));
    assert_eq!(attached.source.as_deref(), Some("ini.parg"));
    assert_eq!(attached.root.as_deref(), Some("main"));
    assert_eq!(
        attached.bindings,
        vec![
            RuleBinding {
                rule: "section".to_string(),
                class: "Section".to_string(),
            },
            RuleBinding {
                rule: "setting".to_string(),
                class: "Setting".to_string(),
            },
        ]
    );
    assert_eq!(attached.put_templates.len(), 2);
    assert_eq!(attached.put_templates[0].attribute, "sections");
    assert_eq!(attached.put_templates[0].template, "[{name}]\n");
    assert_eq!(attached.bounds, LmlSecurityBounds::default());

    // The declaration is part of the descriptor identity: its digest differs
    // from the declaration-free descriptor, round-trips, and converts back.
    let plain = ConstraintDescriptor::from_artifact(&artifact, "main").unwrap();
    assert_ne!(descriptor.descriptor_sha256, plain.descriptor_sha256);
    let round = ConstraintDescriptor::from_json(&descriptor.to_json()).unwrap();
    assert_eq!(round, descriptor);
    let restored: GrammarDeclaration = attached.clone();
    let lml = restored.to_lml();
    assert_eq!(
        lml.rule_bindings(),
        vec![
            ("section".to_string(), "Section".to_string()),
            ("setting".to_string(), "Setting".to_string()),
        ]
    );
    assert_eq!(lml.put_templates().len(), 2);
    assert_eq!(lml.bounds, LmlSecurityBounds::default());

    // Declared security bounds survive the descriptor round-trip.
    let mut bounded_declaration = declaration.clone();
    bounded_declaration.bounds.max_input_bytes = 16;
    let bounded_descriptor = ConstraintDescriptor::from_artifact_with_declaration(
        &artifact,
        "main",
        Some(&bounded_declaration),
    )
    .unwrap();
    let bounded = bounded_descriptor.declaration.as_ref().unwrap();
    assert_eq!(bounded.bounds.max_input_bytes, 16);
    assert_eq!(bounded.to_lml().bounds.max_input_bytes, 16);
    assert_ne!(
        bounded_descriptor.descriptor_sha256,
        descriptor.descriptor_sha256
    );

    // A declaration whose root disagrees with the artifact is refused.
    let wrong_root = lutaml_rs::lml::LmlGrammarDeclaration {
        root: Some("not_ini".to_string()),
        ..Default::default()
    };
    let error =
        ConstraintDescriptor::from_artifact_with_declaration(&artifact, "main", Some(&wrong_root))
            .unwrap_err();
    assert!(matches!(
        error,
        ConstraintError::DeclarationRootMismatch { ref declared, ref artifact_root }
            if declared == "not_ini" && artifact_root == "ini"
    ));
}

#[test]
fn constrained_decoder_shares_artifact_security_bounds() {
    let artifact = GrammarArtifact::load_path(fixture("ini.parg")).expect("loads");
    let mut envelope = artifact.envelope().clone();
    envelope["bounds"] = json!({"max_input_bytes": 8, "max_tree_depth": 4});
    let bounded = GrammarArtifact::from_json(&resign(envelope)).expect("signed bounded artifact");
    let descriptor = ConstraintDescriptor::from_artifact(&bounded, "main").unwrap();
    let bounds = descriptor.bounds.as_ref().expect("bounds recorded");
    assert_eq!(bounds.max_input_bytes, 8);
    assert_eq!(bounds.max_tree_depth, 4);
    let decoder = ConstrainedDecoder::new(std::sync::Arc::new(bounded), "main").unwrap();
    assert_eq!(
        decoder
            .descriptor()
            .bounds
            .as_ref()
            .unwrap()
            .max_input_bytes,
        8
    );
    assert!(decoder.state("[core]").is_ok());

    // Oversized prefixes are refused with the shared bounds code before
    // probing or generation.
    let error = decoder.state("[core]\nname = x\n").unwrap_err();
    assert!(matches!(
        error,
        ConstraintError::Bounds(ref bound) if bound.code() == "security/LML-S01"
    ));
    assert!(error.to_string().contains("max_input_bytes"));
    let error = decoder
        .generate_from("[", &["core]\nname = x\n".to_string()], 2)
        .unwrap_err();
    assert!(matches!(
        error,
        ConstraintError::Bounds(ref bound) if bound.code() == "security/LML-S01"
    ));

    // The default artifact declares no bounds and accepts the same input.
    let plain = ConstrainedDecoder::from_path(fixture("ini.parg"), "main").unwrap();
    assert!(plain.descriptor().bounds.is_none());
    let generated = plain
        .generate_from("[", &["core]\nname = x\n".to_string()], 2)
        .unwrap();
    assert!(generated.complete);
}

#[test]
fn constrained_states_match_the_cross_runtime_golden_fixture() {
    let golden = constrained_golden();
    let cases = golden["cases"].as_array().expect("golden cases");
    assert!(!cases.is_empty());
    let mut decoders: BTreeMap<&str, ConstrainedDecoder> = BTreeMap::new();
    for case in cases {
        let grammar = case["grammar"].as_str().unwrap();
        let entry = case["entry"].as_str().unwrap();
        let prefix = case["prefix"].as_str().unwrap();
        let vocabulary: Vec<String> = case["vocabulary"]
            .as_array()
            .unwrap()
            .iter()
            .map(|value| value.as_str().unwrap().to_string())
            .collect();
        let decoder = decoders.entry(grammar).or_insert_with(|| {
            ConstrainedDecoder::from_path(fixture(grammar_file(grammar)), entry).unwrap()
        });
        let state = decoder.state(prefix).unwrap();
        assert_eq!(
            serde_json::to_value(&state).unwrap(),
            case["state"],
            "state mismatch for {grammar} at {prefix:?}"
        );
        let allowed_tokens = decoder.allowed_tokens(prefix, &vocabulary).unwrap();
        assert_eq!(
            json!(allowed_tokens),
            case["allowed_tokens"],
            "allowed token mismatch for {grammar} at {prefix:?}"
        );
        // The serialized state deserializes back to the same record.
        let round: ConstrainedState =
            serde_json::from_value(case["state"].clone()).expect("state round-trips");
        assert_eq!(round, state);
    }
}

#[test]
fn constrained_states_report_completion_transitions_and_refusals() {
    // Ports: digits are alive from the start, any digit run completes, and a
    // non-digit prefix is dead with no allowed continuation.
    let ports = ConstrainedDecoder::from_path(fixture("ports.parg"), "main").unwrap();
    let empty = ports.state("").unwrap();
    assert_eq!(empty.status, GenerationStatus::Alive);
    assert!(!empty.complete && empty.viable);
    assert_eq!(
        empty.allowed_characters,
        ["0", "1", "2", "3", "4", "5", "6", "7", "8", "9"]
            .iter()
            .map(|ch| ch.to_string())
            .collect::<Vec<_>>()
    );
    assert_eq!(empty.allowed_terminals.len(), 1);
    assert_eq!(empty.position, 0);

    let next = ports.advance(&empty, "8").unwrap();
    assert_eq!(next.prefix, "8");
    assert_eq!(next.position, 1);
    assert_eq!(next.status, GenerationStatus::Complete);
    assert!(next.complete && next.viable);
    assert_eq!(ports.step("", "8").unwrap(), GenerationStatus::Complete);
    assert_eq!(ports.step("", "x").unwrap(), GenerationStatus::Dead);

    let dead = ports.state("x").unwrap();
    assert_eq!(dead.status, GenerationStatus::Dead);
    assert!(!dead.complete && !dead.viable);
    assert!(dead.allowed_characters.is_empty());
    assert!(dead.allowed_terminals.is_empty());
    let dead_after = ports.state("80x").unwrap();
    assert_eq!(dead_after.status, GenerationStatus::Dead);

    // INI: an unclosed section is alive (the closing bracket is allowed); an
    // invalid setting opener is dead; a complete setting is complete.
    let ini = ConstrainedDecoder::from_path(fixture("ini.parg"), "main").unwrap();
    let unclosed = ini.state("[unclosed").unwrap();
    assert_eq!(unclosed.status, GenerationStatus::Alive);
    assert!(unclosed.allowed_characters.contains(&"]".to_string()));
    assert!(unclosed
        .allowed_terminals
        .iter()
        .any(|terminal| terminal.pattern == r"[\]]"));
    let invalid = ini.state("=novalue").unwrap();
    assert_eq!(invalid.status, GenerationStatus::Dead);
    assert!(invalid.allowed_characters.is_empty());
    assert!(invalid.allowed_terminals.is_empty());
    let invalid_section = ini.state("[core]=").unwrap();
    assert_eq!(invalid_section.status, GenerationStatus::Dead);
    let complete = ini.state("[core]\nname =").unwrap();
    assert_eq!(complete.status, GenerationStatus::Complete);
    assert!(complete.complete);
    let current = ini.state("[core]").unwrap();
    assert_eq!(current.status, GenerationStatus::Complete);
    let advance = ini.advance(&current, "\nname = x").unwrap();
    assert_eq!(advance.status, GenerationStatus::Complete);
    assert_eq!(advance.prefix, "[core]\nname = x");

    // Pubid: a partial publisher code is alive (the continuation characters
    // are reported), a complete identifier has no further characters.
    let pubid = ConstrainedDecoder::from_path(fixture("pubid_gb.parg"), "main").unwrap();
    let partial = pubid.state("GB/").unwrap();
    assert_eq!(partial.status, GenerationStatus::Alive);
    assert_eq!(
        partial.allowed_characters,
        vec!["T".to_string(), "Z".to_string()]
    );
    let complete_pubid = pubid.state("GB/T 1.1-2020").unwrap();
    assert_eq!(complete_pubid.status, GenerationStatus::Complete);
    assert!(complete_pubid.allowed_characters.is_empty());
    let dead_pubid = pubid.state("nonsense").unwrap();
    assert_eq!(dead_pubid.status, GenerationStatus::Dead);
}

#[test]
fn constrained_generation_parses_through_the_lens_and_materializes_the_model() {
    // The lens and the constrained decoder share the verified artifact.
    let lens = ini_lens();
    let decoder = lens.constrained_decoder().expect("lens has decoder");
    assert_eq!(decoder.descriptor(), &lens.constraint_descriptor().unwrap());
    assert_eq!(decoder.identity(), ArtifactIdentity::of(lens.artifact()));

    // INI: generate from a non-complete prefix with one completion token.
    let generated = decoder
        .generate_from("[", &["core]\nname = x\n".to_string()], 4)
        .expect("generates");
    assert!(generated.complete, "{generated:?}");
    assert_eq!(generated.text, "[core]\nname = x\n");
    assert_eq!(generated.tokens, vec!["core]\nname = x\n".to_string()]);
    let bound = lens.values(&generated.text).expect("generated INI parses");
    assert_eq!(
        bound,
        json!({
            "sections": [{ "name": "core" }],
            "settings": [{ "key": "name", "value": "x" }]
        })
    );

    // Ports: the declared cast materializes the integer model.
    let ports_lens =
        GrammarLens::from_path("ports", "main", fixture("ports.parg"), BTreeMap::new())
            .expect("ports lens");
    let ports_decoder = ports_lens.constrained_decoder().unwrap();
    let generated = ports_decoder
        .generate(&["8080".to_string()], 4)
        .expect("ports generates");
    assert!(generated.complete);
    assert_eq!(generated.text, "8080");
    assert_eq!(
        ports_lens.values(&generated.text).unwrap(),
        json!({ "port": 8080 })
    );

    // Pubid: greedy token generation stops at the first complete identifier
    // ("GB/T 1.1", the year optional); a single full-token vocabulary emits
    // the full four-field model. Both parse with zero syntax errors.
    let pubid_lens =
        GrammarLens::from_path("pubid", "main", fixture("pubid_gb.parg"), BTreeMap::new())
            .expect("pubid lens");
    let pubid_decoder = pubid_lens.constrained_decoder().unwrap();
    let partial = pubid_decoder
        .generate(
            &[
                "GB/T".to_string(),
                " ".to_string(),
                "1.1".to_string(),
                "-2020".to_string(),
            ],
            8,
        )
        .expect("pubid generates");
    assert!(partial.complete);
    assert_eq!(partial.text, "GB/T 1.1");
    assert_eq!(
        partial.tokens,
        vec!["GB/T".to_string(), " ".to_string(), "1.1".to_string()]
    );
    assert_eq!(
        pubid_lens.values(&partial.text).unwrap(),
        json!({ "publisher_code": "GB/T", "number": "1", "part": "1" })
    );

    let full = pubid_decoder
        .generate(&["GB/T 1.1-2020".to_string()], 4)
        .expect("pubid full generates");
    assert!(full.complete);
    assert_eq!(full.text, "GB/T 1.1-2020");
    assert_eq!(
        pubid_lens.values(&full.text).unwrap(),
        json!({
            "publisher_code": "GB/T",
            "number": "1",
            "part": "1",
            "year": "2020"
        })
    );

    // A token vocabulary unable to complete reports complete = false rather
    // than failing; the generated text is still parse-checked.
    let incomplete = ports_decoder
        .generate(&[], 4)
        .expect("empty vocabulary is a no-op");
    assert!(!incomplete.complete);
    assert_eq!(incomplete.text, "");
}

// Grammar-declared security bounds (SOTA 2027, lutaml/lutaml#1700)
// ---------------------------------------------------------------------------

#[test]
fn grammar_lens_enforces_declared_security_bounds() {
    let lens = ini_lens();
    assert_eq!(lens.bounds(), &LmlSecurityBounds::default());
    assert!(lens.values(INI_INPUT).is_ok());

    // Oversized input is refused before parsing.
    let input_bounds = LmlSecurityBounds {
        max_input_bytes: 8,
        ..Default::default()
    };
    let error = lens
        .clone()
        .with_bounds(input_bounds.clone())
        .values(INI_INPUT)
        .unwrap_err();
    assert!(error.is_bounds_violation(), "{error:?}");
    assert_eq!(error.bounds_code(), Some("security/LML-S01"));
    assert!(error.to_string().contains("max_input_bytes"), "{error}");
    assert!(lens
        .clone()
        .with_bounds(input_bounds)
        .parse_shape(INI_INPUT)
        .unwrap_err()
        .is_bounds_violation());

    // Over-deep parse shape trees are refused before bindings materialize
    // the value map.
    let shape = lens.parse_shape(INI_INPUT).unwrap();
    let (depth, _, _) = json_stats(&shape);
    assert!(depth > 1);
    let tree_bounds = LmlSecurityBounds {
        max_tree_depth: depth - 1,
        ..Default::default()
    };
    let error = lens
        .clone()
        .with_bounds(tree_bounds)
        .values(INI_INPUT)
        .unwrap_err();
    assert_eq!(error.bounds_code(), Some("security/LML-S02"));
    assert!(error.to_string().contains("max_tree_depth"), "{error}");

    // Oversized collections are refused with the collection code.
    let collection_bounds = LmlSecurityBounds {
        max_collection_length: 1,
        ..Default::default()
    };
    let error = lens
        .clone()
        .with_bounds(collection_bounds)
        .values(INI_INPUT)
        .unwrap_err();
    assert_eq!(error.bounds_code(), Some("security/LML-S03"));
    assert!(
        error.to_string().contains("max_collection_length"),
        "{error}"
    );

    // Walker recursion depth over the bound value tree is refused.
    let recursion_bounds = LmlSecurityBounds {
        max_recursion_depth: 1,
        ..Default::default()
    };
    let error = lens
        .clone()
        .with_bounds(recursion_bounds)
        .values(INI_INPUT)
        .unwrap_err();
    assert_eq!(error.bounds_code(), Some("security/LML-S04"));
    assert!(error.to_string().contains("max_recursion_depth"), "{error}");

    // Node-count bounds also apply before materialization.
    let node_bounds = LmlSecurityBounds {
        max_nodes: 2,
        ..Default::default()
    };
    let error = lens
        .clone()
        .with_bounds(node_bounds)
        .values(INI_INPUT)
        .unwrap_err();
    assert_eq!(error.bounds_code(), Some("security/LML-S05"));

    // Per-grammar overrides that fit the bound accept the same input.
    let overridden = LmlSecurityBounds {
        max_input_bytes: INI_INPUT.len(),
        max_tree_depth: depth,
        max_collection_length: 8,
        max_recursion_depth: 8,
        max_nodes: 1000,
    };
    assert_eq!(
        lens.clone()
            .with_bounds(overridden)
            .values(INI_INPUT)
            .unwrap(),
        ini_values()
    );

    // Derived and rendered hooks take the same bounded path.
    let derived = GrammarLens::from_source(
        "ports",
        "main",
        include_str!("fixtures/grammar/ports.parg"),
        BTreeMap::new(),
    )
    .unwrap()
    .with_bounds(LmlSecurityBounds {
        max_input_bytes: 2,
        ..Default::default()
    });
    let error = derived.render_string("8080", "default").unwrap_err();
    assert_eq!(error.bounds_code(), Some("security/LML-S01"));
}

#[test]
fn sealed_artifact_bounds_flow_into_lenses_and_lml_parser() {
    let artifact = GrammarArtifact::load_path(fixture("ini.parg")).expect("loads");
    assert!(artifact.bounds().is_none());
    let mut envelope = artifact.envelope().clone();
    envelope["bounds"] = json!({"max_input_bytes": 8, "max_tree_depth": 4});
    let bounded = GrammarArtifact::from_json(&resign(envelope)).expect("signed bounded artifact");
    assert_eq!(bounded.bounds().unwrap().max_input_bytes, 8);
    assert_eq!(bounded.bounds().unwrap().max_tree_depth, 4);
    let lens = GrammarLens::new("ini", Arc::new(bounded), "main", BTreeMap::new());
    assert_eq!(lens.bounds().max_input_bytes, 8);
    assert_eq!(
        lens.values(INI_INPUT).unwrap_err().bounds_code(),
        Some("security/LML-S01")
    );

    let parser = LmlParser::from_path(fixture("lml.artifact.json")).expect("sealed artifact loads");
    assert_eq!(parser.bounds(), &LmlSecurityBounds::default());
    let input = "class A { attribute x, String }";
    let input_bounds = LmlSecurityBounds {
        max_input_bytes: 8,
        ..Default::default()
    };
    let error = parser
        .clone()
        .with_bounds(input_bounds)
        .parse_file(input, Some("x.lml"))
        .unwrap_err();
    assert_eq!(error.code, "security/LML-S01");
    assert_eq!(error.severity, "error");
    assert_eq!(error.file.as_deref(), Some("x.lml"));
    assert!(error.remedy.is_some());
    assert!(error.to_string().contains("max_input_bytes"), "{error}");

    let shape = parser.parse(input).unwrap();
    let (depth, _, _) = json_stats(&shape);
    assert!(depth > 1);
    let tree_bounds = LmlSecurityBounds {
        max_tree_depth: depth - 1,
        ..Default::default()
    };
    let error = parser
        .clone()
        .with_bounds(tree_bounds)
        .parse(input)
        .unwrap_err();
    assert_eq!(error.code, "security/LML-S02");
    let recursion_bounds = LmlSecurityBounds {
        max_recursion_depth: 1,
        ..Default::default()
    };
    let error = parser
        .with_bounds(recursion_bounds)
        .parse(input)
        .unwrap_err();
    assert_eq!(error.code, "security/LML-S04");
    assert_eq!(severity_for("security/LML-S01"), Some("error"));
}
