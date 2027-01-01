//! Ruby `JSON.parse` duplicate-key option parity (json 3.x).
//!
//! The fixture `tests/fixtures/json_parser_options/cases.json` is generated
//! by `tests/fixtures/json_parser_options/generate.rb`. It records both the
//! Ruby JSON parser (`JSON.parse(..., allow_duplicate_key:)`) and LutaML's
//! adapter (`from_json`), which delegates to `JSON.parse(json)` and therefore
//! rejects duplicate keys regardless of a passed option. The Rust default
//! matches LutaML's rejection; `JsonParserOptions` and the generated
//! `read_*_json_with_options` entry points expose Ruby's parser option.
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

use lutaml_rs::json_options::{filter_parser_options, JsonParserOptions};
use lutaml_rs::value::Value;
use serde_json::{json, Value as Json};

fn fixture() -> Json {
    serde_json::from_str(include_str!("fixtures/json_parser_options/cases.json")).unwrap()
}

#[test]
fn ruby_parse_duplicate_key_cases_match_core_parser() {
    let fixture = fixture();
    let cases = fixture["parse_cases"].as_array().unwrap();
    assert!(!cases.is_empty());
    for case in cases {
        let id = case["id"].as_str().unwrap();
        let input = case["input"].as_str().unwrap();
        let options = filter_parser_options(case["options"].as_object().unwrap());
        match case["status"].as_str().unwrap() {
            "ok" => {
                let neutral = Value::parse_json_with_options(input, &options)
                    .unwrap_or_else(|error| panic!("{id}: {error}"));
                assert_eq!(neutral.to_json(), case["output"].as_str().unwrap(), "{id}");
                let parsed = options
                    .parse(input)
                    .unwrap_or_else(|error| panic!("{id}: {error}"));
                assert_eq!(
                    serde_json::to_string(&parsed).unwrap(),
                    case["output"].as_str().unwrap(),
                    "{id}"
                );
                if let Some(keys) = case["keys"].as_array() {
                    let object = parsed.as_object().unwrap();
                    let actual: Vec<&str> = object.keys().map(String::as_str).collect();
                    let expected: Vec<&str> =
                        keys.iter().map(|key| key.as_str().unwrap()).collect();
                    assert_eq!(actual, expected, "{id}: key order");
                }
            }
            "error" => {
                let error = options
                    .parse(input)
                    .expect_err(&format!("{id}: expected duplicate-key error"));
                assert!(error.to_string().contains("duplicate key"), "{id}: {error}");
                assert!(
                    Value::parse_json_with_options(input, &options).is_err(),
                    "{id}: neutral parser accepted the duplicate key"
                );
            }
            other => panic!("{id}: unknown status {other}"),
        }
    }
}

#[test]
fn parser_option_filter_matches_ruby_truthiness() {
    assert!(!filter_parser_options(&json!({}).as_object().unwrap().clone()).allow_duplicate_key);
    assert!(
        !filter_parser_options(
            &json!({"allow_duplicate_key": false})
                .as_object()
                .unwrap()
                .clone()
        )
        .allow_duplicate_key
    );
    assert!(
        !filter_parser_options(
            &json!({"allow_duplicate_key": null})
                .as_object()
                .unwrap()
                .clone()
        )
        .allow_duplicate_key
    );
    for truthy in [
        json!(true),
        json!(0),
        json!(""),
        json!("yes"),
        json!([]),
        json!({}),
    ] {
        let options = filter_parser_options(
            &json!({"allow_duplicate_key": truthy, "pretty": true, "register": "default"})
                .as_object()
                .unwrap()
                .clone(),
        );
        assert!(options.allow_duplicate_key, "{truthy}");
    }
    assert_eq!(JsonParserOptions::default(), JsonParserOptions::strict());
    assert!(JsonParserOptions::allow_duplicate_keys().allow_duplicate_key);
    assert!(JsonParserOptions::strict()
        .parse(r#"{"a":1,"a":2}"#)
        .is_err());
    assert_eq!(
        JsonParserOptions::allow_duplicate_keys()
            .parse(r#"{"a":1,"b":2,"a":3}"#)
            .unwrap()
            .to_string(),
        r#"{"a":3,"b":2}"#
    );
}

#[test]
fn generated_readers_match_ruby_parser_and_model_cases() {
    let fixture = fixture();
    let bundle = fixture["bundle"].to_string();
    let snapshot = lutaml_rs::lml::load(bundle.as_bytes(), lutaml_rs::InputFormat::Json).unwrap();
    let artifacts = lutaml_rs::artifacts::Artifacts::generate(&snapshot).unwrap();
    assert!(artifacts.files.contains_key("json_codecs.rs"));
    let cases_json = serde_json::to_string(&fixture).unwrap();
    parity::yaml_consumer(
        "json-parser-options-consumer",
        &artifacts,
        &[("cases.json", &cases_json)],
        r####"
#[cfg(test)]
mod parser_option_tests {
    use super::json_codecs::*;
    use super::json_options::{filter_parser_options, JsonParserOptions};
    use super::models::*;
    use serde_json::Value;

    fn fixture() -> Value {
        serde_json::from_str(include_str!("cases.json")).unwrap()
    }

    #[test]
    fn ruby_parse_cases_match_generated_option_type() {
        let fixture = fixture();
        for case in fixture["parse_cases"].as_array().unwrap() {
            let id = case["id"].as_str().unwrap();
            let input = case["input"].as_str().unwrap();
            let options = filter_parser_options(case["options"].as_object().unwrap());
            let result = options.parse(input);
            match case["status"].as_str().unwrap() {
                "ok" => {
                    let parsed = result.unwrap_or_else(|e| panic!("{id}: {e}"));
                    assert_eq!(
                        serde_json::to_string(&parsed).unwrap(),
                        case["output"].as_str().unwrap(),
                        "{id}"
                    );
                }
                "error" => {
                    let error = result.expect_err(id);
                    assert!(error.to_string().contains("duplicate key"), "{id}: {error}");
                }
                other => panic!("{id}: {other}"),
            }
        }
    }

    #[test]
    fn generated_readers_default_strict_and_option_allows_duplicates() {
        let fixture = fixture();
        for case in fixture["model_cases"].as_array().unwrap() {
            let id = case["id"].as_str().unwrap();
            let input = case["input"].as_str().unwrap();
            match case["status"].as_str().unwrap() {
                "ok" => {
                    let model = read_JsonParserFixtures_DupRecord_json(input)
                        .unwrap_or_else(|e| panic!("{id}: {e}"));
                    assert_eq!(model.a, Presence::Value(case["a"].as_str().unwrap().into()), "{id}");
                    assert_eq!(model.b, Presence::Value(case["b"].as_str().unwrap().into()), "{id}");
                }
                "error" => {
                    assert!(
                        read_JsonParserFixtures_DupRecord_json(input).is_err(),
                        "{id}: default reader accepted a duplicate key"
                    );
                }
                other => panic!("{id}: {other}"),
            }
        }
        let duplicate = r#"{"a":"1","b":"2","a":"3"}"#;
        assert!(read_JsonParserFixtures_DupRecord_json(duplicate).is_err());
        assert!(read_JsonParserFixtures_DupRecord_json_with_options(
            duplicate,
            &JsonParserOptions::strict()
        )
        .is_err());
        for reader in [
            read_JsonParserFixtures_DupRecord_json_with_options
                as fn(&str, &JsonParserOptions) -> super::contracts::ContractResult<JsonParserFixtures_DupRecord>,
            read_JsonParserFixtures_DupRecord_json_ruby_with_options,
        ] {
            let model = reader(duplicate, &JsonParserOptions::allow_duplicate_keys())
                .unwrap_or_else(|e| panic!("{e}"));
            assert_eq!(model.a, Presence::Value("3".into()));
            assert_eq!(model.b, Presence::Value("2".into()));
            let wire = write_JsonParserFixtures_DupRecord_json_ruby(&model).unwrap();
            assert_eq!(wire, r#"{"a":"3","b":"2"}"#);
            let wire = write_JsonParserFixtures_DupRecord_json(&model).unwrap();
            assert_eq!(wire, r#"{"a":"3","b":"2"}"#);
        }
        // Nested duplicate keys follow the same option.
        let nested = r#"{"a":"1","b":"2"}"#;
        assert!(read_JsonParserFixtures_DupRecord_json_with_options(
            nested,
            &JsonParserOptions::allow_duplicate_keys()
        )
        .is_ok());
    }
}
"####,
        "\"xml\",\"toml\"",
    )
    .unwrap();
}
