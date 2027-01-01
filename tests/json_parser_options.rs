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
                let output = case["output"].as_str().unwrap();
                let neutral = Value::parse_json_with_options(input, &options)
                    .unwrap_or_else(|error| panic!("{id}: {error}"));
                assert_eq!(neutral.to_json(), output, "{id}");
                let parsed = options
                    .parse(input)
                    .unwrap_or_else(|error| panic!("{id}: {error}"));
                if output.contains("NaN") || output.contains("Infinity") {
                    // serde_json has no non-finite number; the neutral value
                    // keeps the Ruby spellings, the serde conversion maps them
                    // to null.
                    assert_eq!(
                        serde_json::to_string(&parsed).unwrap(),
                        "[null,null,null]",
                        "{id}"
                    );
                } else {
                    assert_eq!(serde_json::to_string(&parsed).unwrap(), output, "{id}");
                }
                if let Some(keys) = case["keys"].as_array() {
                    let object = parsed.as_object().unwrap();
                    let actual: Vec<&str> = object.keys().map(String::as_str).collect();
                    let expected: Vec<&str> =
                        keys.iter().map(|key| key.as_str().unwrap()).collect();
                    assert_eq!(actual, expected, "{id}: key order");
                }
            }
            "error" => {
                let expected = case["error"].as_str().unwrap();
                let error = options
                    .parse(input)
                    .expect_err(&format!("{id}: expected parse error"));
                match case["error_class"].as_str().unwrap() {
                    "JSON::NestingError" | "ArgumentError" => {
                        assert_eq!(error.to_string(), expected, "{id}")
                    }
                    _ if expected.starts_with("duplicate key") => {
                        assert!(error.to_string().contains("duplicate key"), "{id}: {error}")
                    }
                    _ => assert!(!error.to_string().is_empty(), "{id}"),
                }
                assert!(
                    Value::parse_json_with_options(input, &options).is_err(),
                    "{id}: neutral parser accepted invalid input"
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
    assert_eq!(JsonParserOptions::default().max_nesting, Some(100));
    assert!(!JsonParserOptions::default().allow_nan);
    assert_eq!(
        filter_parser_options(
            &json!({"allow_nan": "yes", "max_nesting": 5})
                .as_object()
                .unwrap()
                .clone()
        ),
        JsonParserOptions {
            allow_nan: true,
            max_nesting: Some(5),
            ..JsonParserOptions::default()
        }
    );
    assert_eq!(
        filter_parser_options(
            &json!({"allow_nan": null, "max_nesting": false})
                .as_object()
                .unwrap()
                .clone()
        ),
        JsonParserOptions {
            max_nesting: None,
            ..JsonParserOptions::default()
        }
    );
    assert_eq!(
        filter_parser_options(&json!({"max_nesting": 2.5}).as_object().unwrap().clone())
            .max_nesting,
        Some(2)
    );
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
fn parser_options_match_ruby_nesting_nonfinite_and_number_rules() {
    // Ruby JSON.parse nesting: max_nesting n accepts n container levels.
    assert_eq!(
        JsonParserOptions::strict()
            .with_max_nesting(Some(2))
            .parse(r#"[[1]]"#)
            .unwrap()
            .to_string(),
        "[[1]]"
    );
    for (limit, input, expected) in [
        (Some(1), "[[1]]", "nesting of 2 is too deep"),
        (Some(2), "[[[1]]]", "nesting of 3 is too deep"),
        (
            Some(100),
            &format!("{}1{}", "[".repeat(101), "]".repeat(101)),
            "nesting of 101 is too deep",
        ),
        (Some(-1), "[1]", "max_nesting must be >= 0 (got -1)"),
    ] {
        let error = JsonParserOptions::strict()
            .with_max_nesting(limit)
            .parse(input)
            .expect_err(&format!("max_nesting {limit:?} must reject"));
        assert_eq!(error.to_string(), expected, "max_nesting {limit:?}");
    }
    for limit in [None, Some(0)] {
        let deep = format!("{}1{}", "[".repeat(120), "]".repeat(120));
        assert!(JsonParserOptions::strict()
            .with_max_nesting(limit)
            .parse(&deep)
            .is_ok());
    }
    // allow_nan accepts exactly Ruby's three bare literals in the neutral
    // parser; serde_json has no non-finite number and yields null.
    let error = JsonParserOptions::strict()
        .parse("[NaN]")
        .expect_err("NaN is rejected by default");
    assert!(!error.to_string().is_empty());
    let options = JsonParserOptions::strict().with_allow_nan(true);
    let neutral = options.parse_neutral("[NaN,Infinity,-Infinity]").unwrap();
    assert_eq!(neutral.to_json(), "[NaN,Infinity,-Infinity]");
    assert_eq!(
        serde_json::to_string(&options.parse("[NaN,Infinity,-Infinity]").unwrap()).unwrap(),
        "[null,null,null]"
    );
}

#[test]
fn parser_options_preserve_ruby_numbers_and_wide_integers() {
    // The neutral store keeps exact lexical spellings; the serde (Ruby
    // JSON.parse + JSON.generate) surface normalizes floats through Ruby's
    // shortest float printer while wide integers stay exact numbers.
    let lexical = r#"{"a":1.50,"b":1E21,"c":1e-7,"d":-0.0}"#;
    let neutral = JsonParserOptions::strict().parse_neutral(lexical).unwrap();
    assert_eq!(neutral.to_json(), lexical);
    assert_eq!(
        JsonParserOptions::strict()
            .parse(lexical)
            .unwrap()
            .to_string(),
        r#"{"a":1.5,"b":1e+21,"c":0.0000001,"d":-0.0}"#
    );
    let wide = r#"{"a":123456789012345678901234567890,"b":-123456789012345678901234567890}"#;
    let neutral = JsonParserOptions::strict().parse_neutral(wide).unwrap();
    assert_eq!(neutral.to_json(), wide);
    assert_eq!(
        JsonParserOptions::strict().parse(wide).unwrap().to_string(),
        wide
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
                    let output = case["output"].as_str().unwrap();
                    let neutral = options
                        .parse_neutral(input)
                        .unwrap_or_else(|e| panic!("{id}: {e}"));
                    assert_eq!(neutral.to_json(), output, "{id}");
                    let parsed = result.unwrap_or_else(|e| panic!("{id}: {e}"));
                    if output.contains("NaN") || output.contains("Infinity") {
                        assert_eq!(
                            serde_json::to_string(&parsed).unwrap(),
                            "[null,null,null]",
                            "{id}"
                        );
                    } else {
                        assert_eq!(
                            serde_json::to_string(&parsed).unwrap(),
                            output,
                            "{id}"
                        );
                    }
                }
                "error" => {
                    let expected = case["error"].as_str().unwrap();
                    let error = result.expect_err(id);
                    match case["error_class"].as_str().unwrap() {
                        "JSON::NestingError" | "ArgumentError" => {
                            assert_eq!(error.to_string(), expected, "{id}")
                        }
                        _ if expected.starts_with("duplicate key") => {
                            assert!(error.to_string().contains("duplicate key"), "{id}: {error}")
                        }
                        _ => assert!(!error.to_string().is_empty(), "{id}"),
                    }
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
        // max_nesting rides the generated reader option surface (Ruby's
        // LutaML adapter forwards max_nesting to JSON.parse).
        let nested = r#"{"a":{"x":1}}"#;
        let error = read_JsonParserFixtures_DupRecord_json_with_options(
            nested,
            &JsonParserOptions {
                max_nesting: Some(1),
                ..JsonParserOptions::default()
            },
        )
        .expect_err("max_nesting 1 must reject two container levels");
        assert!(
            error
                .detail
                .as_deref()
                .is_some_and(|detail| detail.contains("nesting of 2 is too deep")),
            "{error}"
        );
        let flat = r#"{"a":"1","b":"2"}"#;
        let model = read_JsonParserFixtures_DupRecord_json_with_options(
            flat,
            &JsonParserOptions {
                max_nesting: Some(2),
                ..JsonParserOptions::default()
            },
        )
        .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(model.a, Presence::Value("1".into()));
        assert_eq!(model.b, Presence::Value("2".into()));
        let error = read_JsonParserFixtures_DupRecord_json_with_options(
            flat,
            &JsonParserOptions {
                max_nesting: Some(-1),
                ..JsonParserOptions::default()
            },
        )
        .expect_err("negative max_nesting must fail");
        assert!(
            error
                .detail
                .as_deref()
                .is_some_and(|detail| detail.contains("max_nesting must be >= 0 (got -1)")),
            "{error}"
        );
        assert!(read_JsonParserFixtures_DupRecord_json_with_options(
            flat,
            &JsonParserOptions {
                max_nesting: Some(0),
                ..JsonParserOptions::default()
            }
        )
        .is_ok());
    }
}
"####,
        "\"xml\",\"toml\"",
    )
    .unwrap();
}
