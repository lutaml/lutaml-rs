//! Separate derived-format mapping spelling (`mappings.hash`, `mappings.jsonl`,
//! `mappings.yamls`) on the Rust wire, plans and generated codecs.
//!
//! `tests/fixtures/derived_mappings/generate.rb` records Ruby runtime behavior
//! for separate `hsh`/`jsonl`/`yamls` mappings and assembles the Rust wire
//! spelling from Ruby-exported twin projections. Ruby's LML v2 exporter
//! refuses divergent derived mappings; HashMap/JSONL/YAMLS parse honors the
//! declared separate mapping while Ruby's baseline emit paths (`to_jsonl`,
//! `as_yamls`) still use the json/yaml twin mapping, recorded in the fixture.
#![cfg(all(
    feature = "generator",
    feature = "xml",
    feature = "toml",
    feature = "yaml"
))]

#[cfg(feature = "generator")]
#[allow(dead_code)]
#[path = "support/parity.rs"]
mod parity;

use lutaml_rs::executor::Executor;
use lutaml_rs::plan::PlanFormat;
use lutaml_rs::portable::PortableDeclaration;
use lutaml_rs::value::Value;
use serde_json::{json, Value as Json};

fn fixture() -> Json {
    serde_json::from_str(include_str!("fixtures/derived_mappings/cases.json")).unwrap()
}

fn declaration(fixture: &Json) -> PortableDeclaration {
    PortableDeclaration::load_json(&fixture["bundle"].to_string()).unwrap()
}

fn wires(graph: &lutaml_rs::plan::PlanGraph, plan_id: &str) -> Vec<String> {
    let rows = serde_json::to_value(graph.plan(plan_id).unwrap().kv_rows().unwrap()).unwrap();
    rows.as_array()
        .unwrap()
        .iter()
        .map(|row| row["wire"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn separate_derived_mappings_compile_and_execute_on_plans() {
    let fixture = fixture();
    let declaration = declaration(&fixture);
    let executor = Executor::new();

    // Hash: separate mapping is honored symmetrically (matches Ruby).
    let hash = declaration.plan_graph(PlanFormat::Hash).unwrap();
    assert_eq!(
        wires(&hash, "DerivedFixtures::HashRecord@default"),
        vec!["hash_title", "flag"]
    );
    let input = Value::parse_json(r#"{"hash_title":"y","flag":false}"#).unwrap();
    let hydrated = executor
        .hydrate(&hash, "DerivedFixtures::HashRecord@default", &input)
        .unwrap();
    let emitted = executor
        .emit(&hash, "DerivedFixtures::HashRecord@default", &hydrated)
        .unwrap();
    assert_eq!(emitted.to_json(), r#"{"hash_title":"y","flag":false}"#);
    // JSON keeps its own mapping.
    let json_plan = declaration.plan_graph(PlanFormat::Json).unwrap();
    assert_eq!(
        wires(&json_plan, "DerivedFixtures::HashRecord@default"),
        vec!["json_title", "flag"]
    );
    let json_input = Value::parse_json(r#"{"json_title":"y","flag":false}"#).unwrap();
    let hydrated = executor
        .hydrate(
            &json_plan,
            "DerivedFixtures::HashRecord@default",
            &json_input,
        )
        .unwrap();
    let emitted = executor
        .emit(&json_plan, "DerivedFixtures::HashRecord@default", &hydrated)
        .unwrap();
    assert_eq!(emitted.to_json(), r#"{"json_title":"y","flag":false}"#);

    // JSONL and YAMLS plans select their separate mappings.
    let jsonl = declaration.plan_graph(PlanFormat::Jsonl).unwrap();
    assert_eq!(
        wires(&jsonl, "DerivedFixtures::JsonlRecord@default"),
        vec!["jsonl_text", "num"]
    );
    let yamls = declaration.plan_graph(PlanFormat::Yamls).unwrap();
    assert_eq!(
        wires(&yamls, "DerivedFixtures::YamlsRecord@default"),
        vec!["yamls_text", "num"]
    );
    let yaml = declaration.plan_graph(PlanFormat::Yaml).unwrap();
    assert_eq!(
        wires(&yaml, "DerivedFixtures::YamlsRecord@default"),
        vec!["yaml_text", "num"]
    );
}

#[test]
fn separate_derived_mappings_parse_and_emit_through_stream_lanes() {
    let fixture = fixture();
    let declaration = declaration(&fixture);
    let executor = Executor::new();
    let jsonl_fixture = &fixture["jsonl"];
    let jsonl = declaration.plan_graph(PlanFormat::Jsonl).unwrap();
    let plan_id = "DerivedFixtures::JsonlRecord@default";

    // Parsing honors the declared `mappings.jsonl`, like Ruby's
    // `JsonlDirectory.from_jsonl`: the `jsonl_text` input populates `text`.
    let input = jsonl_fixture["input"].as_str().unwrap();
    let records = executor
        .hydrate_stream_lane(&jsonl, plan_id, input.as_bytes())
        .unwrap();
    assert_eq!(records.len(), 2);
    let emitted = executor
        .emit_stream_lane(&jsonl, plan_id, &records)
        .unwrap();
    assert_eq!(
        String::from_utf8(emitted).unwrap(),
        jsonl_fixture["symmetric_emit"].as_str().unwrap()
    );
    // Ruby's baseline to_jsonl emit uses the JSON twin mapping instead.
    assert_eq!(jsonl_fixture["ruby_emit_mapping"], "json");
    assert!(jsonl_fixture["ruby_emit"]
        .as_str()
        .unwrap()
        .contains("json_text"));

    // YAMLS parse honors `mappings.yamls`; emit uses it symmetrically.
    let yamls_fixture = &fixture["yamls"];
    let yamls = declaration.plan_graph(PlanFormat::Yamls).unwrap();
    let plan_id = "DerivedFixtures::YamlsRecord@default";
    let docs = executor
        .hydrate_stream_lane(
            &yamls,
            plan_id,
            yamls_fixture["input"].as_str().unwrap().as_bytes(),
        )
        .unwrap();
    assert_eq!(docs.len(), 2);
    let emitted = executor.emit_stream_lane(&yamls, plan_id, &docs).unwrap();
    assert_eq!(
        String::from_utf8(emitted).unwrap(),
        yamls_fixture["symmetric_stream"].as_str().unwrap()
    );
    // Ruby's baseline as_yamls emit still uses the yaml twin mapping.
    assert_eq!(
        yamls_fixture["ruby_as_yamls"],
        json!({"yaml_text": "a", "num": 1})
    );
    assert_eq!(
        yamls_fixture["symmetric_as_yamls"],
        json!({"yamls_text": "a", "num": 1})
    );
}

#[test]
fn generated_codecs_honor_separate_derived_mappings() {
    let fixture = fixture();
    let bundle = fixture["bundle"].to_string();
    let snapshot = lutaml_rs::lml::load(bundle.as_bytes(), lutaml_rs::InputFormat::Json).unwrap();
    let artifacts = lutaml_rs::artifacts::Artifacts::generate(&snapshot).unwrap();
    assert!(artifacts.files.contains_key("json_codecs.rs"));
    assert!(artifacts.files.contains_key("yaml_codecs.rs"));
    let cases_json = serde_json::to_string(&fixture).unwrap();
    parity::yaml_consumer(
        "derived-mappings-consumer",
        &artifacts,
        &[("cases.json", &cases_json)],
        r####"
#[cfg(test)]
mod derived_mapping_tests {
    use super::json_codecs::*;
    use super::yaml_codecs::*;
    use super::models::*;
    use serde_json::{json, Map, Value};

    fn fixture() -> Value {
        serde_json::from_str(include_str!("cases.json")).unwrap()
    }

    #[test]
    fn hash_codec_uses_the_separate_hash_mapping() {
        let fixture = fixture();
        let input: Map<String, Value> =
            serde_json::from_value(json!({"hash_title":"y","flag":false})).unwrap();
        let model = read_DerivedFixtures_HashRecord_hash(&input).unwrap();
        assert_eq!(model.title, Presence::Value("y".into()));
        assert_eq!(model.flag, Presence::Value(false));
        let emitted = write_DerivedFixtures_HashRecord_hash(&model).unwrap();
        assert_eq!(
            Value::Object(emitted),
            json!({"hash_title":"y","flag":false})
        );
        let model = DerivedFixtures_HashRecord {
            title: Presence::Value("x".into()),
            flag: Presence::Value(true),
        };
        assert_eq!(
            Value::Object(write_DerivedFixtures_HashRecord_hash(&model).unwrap()),
            fixture["hash"]["to_hash"]
        );
        assert_eq!(
            write_DerivedFixtures_HashRecord_json(&model).unwrap(),
            fixture["hash"]["to_json"].as_str().unwrap()
        );
    }

    #[test]
    fn jsonl_codec_uses_the_separate_jsonl_mapping() {
        let fixture = fixture();
        let input = fixture["jsonl"]["input"].as_str().unwrap();
        let mut warnings = Vec::new();
        let records = read_DerivedFixtures_JsonlRecord_jsonl(input, |line, _| {
            warnings.push(line)
        })
        .unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(records.len(), 2);
        assert_eq!(records[0].text, Presence::Value("a".into()));
        assert_eq!(records[1].text, Presence::Value("c".into()));
        let Presence::Value(num) = &records[0].num else {
            panic!("num missing");
        };
        assert_eq!(num.as_str(), "1");
        assert_eq!(
            write_DerivedFixtures_JsonlRecord_jsonl(&records).unwrap(),
            fixture["jsonl"]["symmetric_emit"].as_str().unwrap()
        );
        // Ruby's recorded baseline emits with the JSON twin mapping.
        assert_eq!(fixture["jsonl"]["ruby_emit_mapping"], "json");
        assert!(fixture["jsonl"]["ruby_emit"]
            .as_str()
            .unwrap()
            .contains("json_text"));
    }

    #[test]
    fn yamls_codec_uses_the_separate_yamls_mapping() {
        let fixture = fixture();
        let input = fixture["yamls"]["input"].as_str().unwrap();
        let docs = read_DerivedFixtures_YamlsRecord_yamls(input, |_| {
            panic!("valid yamls")
        })
        .unwrap();
        assert_eq!(docs.len(), 2);
        assert_eq!(docs[0].text, Presence::Value("a".into()));
        let Presence::Value(num) = &docs[1].num else {
            panic!("num missing");
        };
        assert_eq!(num.as_str(), "2");
        assert_eq!(
            write_DerivedFixtures_YamlsRecord_yamls(&docs).unwrap(),
            fixture["yamls"]["symmetric_stream"].as_str().unwrap()
        );
        // The base YAML codec keeps the yaml twin mapping.
        assert_eq!(
            write_DerivedFixtures_YamlsRecord_yaml(&docs[0]).unwrap(),
            fixture["yamls"]["ruby_yaml_documents"][0].as_str().unwrap()
        );
        // The YAML options entry point accepts the Psych defaults, wires
        // indentation/header through yeptris, and refuses canonical with the
        // named clause.
        let default_options = lutaml_rs::yaml_options::YamlSerializeOptions::default();
        let default_output = write_DerivedFixtures_YamlsRecord_yaml(&docs[0]).unwrap();
        assert_eq!(
            write_DerivedFixtures_YamlsRecord_yaml_with_options(&docs[0], &default_options)
                .unwrap(),
            default_output
        );
        let custom = lutaml_rs::yaml_options::YamlSerializeOptions {
            indentation: 4,
            ..lutaml_rs::yaml_options::YamlSerializeOptions::default()
        };
        assert_eq!(
            write_DerivedFixtures_YamlsRecord_yaml_with_options(&docs[0], &custom).unwrap(),
            default_output,
            "flat mapping is unchanged by indentation"
        );
        let header = lutaml_rs::yaml_options::YamlSerializeOptions {
            header: true,
            ..lutaml_rs::yaml_options::YamlSerializeOptions::default()
        };
        assert_eq!(
            write_DerivedFixtures_YamlsRecord_yaml_with_options(&docs[0], &header).unwrap(),
            format!("%YAML 1.1\n{default_output}")
        );
        let canonical = lutaml_rs::yaml_options::YamlSerializeOptions {
            canonical: true,
            ..lutaml_rs::yaml_options::YamlSerializeOptions::default()
        };
        let error =
            write_DerivedFixtures_YamlsRecord_yaml_with_options(&docs[0], &canonical).unwrap_err();
        assert_eq!(
            error.reason,
            super::contracts::ErrorReason::UnsupportedMapping
        );
        assert!(error
            .detail
            .as_deref()
            .unwrap()
            .contains("refused clause format.yaml.representation-options:"));
        assert!(error.detail.as_deref().unwrap().contains("canonical"));
    }
}
"####,
        "\"xml\",\"toml\"",
    )
    .unwrap();
}
