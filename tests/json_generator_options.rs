//! Ruby-generated JSON generator option oracle through the LutaML option
//! filter (`Lutaml::Json::GeneratorOptions.filter` + `JSON.generate` /
//! `JSON.pretty_generate`).

use lutaml_rs::json_options::{filter_options, JsonGeneratorOptions, JsonParserOptions};
use serde_json::Value;

const FIXTURE: &str = include_str!("fixtures/json_generator_options/cases.json");

fn fixture() -> Value {
    serde_json::from_str(FIXTURE).unwrap()
}

#[test]
fn json_generator_options_match_ruby() {
    let fixture = fixture();
    let data_sources = fixture["data"].as_object().unwrap();
    for case in fixture["cases"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let source = case["data"].as_str().unwrap();
        let data: Value = serde_json::from_str(data_sources[source].as_str().unwrap()).unwrap();
        let options_map = case["options"].as_object().unwrap().clone();
        let result = filter_options(&options_map)
            .and_then(|options: JsonGeneratorOptions| options.generate(&data));
        match case.get("error") {
            Some(expected) => match result {
                Err(error) => {
                    assert_eq!(error.to_string(), expected.as_str().unwrap(), "{name}")
                }
                Ok(output) => panic!("{name}: expected error, got {output}"),
            },
            None => match result {
                Ok(output) => assert_eq!(output, case["output"].as_str().unwrap(), "{name}"),
                Err(error) => panic!("{name}: unexpected error {error}"),
            },
        }
    }
}

#[test]
fn json_generator_default_state_is_compact_and_pretty_sets_defaults() {
    let value: Value = serde_json::from_str(r#"{"a":[1,2],"b":"x"}"#).unwrap();
    assert_eq!(
        JsonGeneratorOptions::default().generate(&value).unwrap(),
        r#"{"a":[1,2],"b":"x"}"#
    );
    assert_eq!(
        JsonGeneratorOptions::pretty().generate(&value).unwrap(),
        "{\n  \"a\": [\n    1,\n    2\n  ],\n  \"b\": \"x\"\n}"
    );
}

#[test]
fn json_generator_preserves_wide_integers_and_orders_unicode_keys() {
    let wide: Value =
        serde_json::from_str(r#"{"a":123456789012345678901234567890,"b":-1}"#).unwrap();
    assert_eq!(
        JsonGeneratorOptions::default().generate(&wide).unwrap(),
        r#"{"a":123456789012345678901234567890,"b":-1}"#
    );
    let unicode: Value =
        serde_json::from_str("{\"\u{10000}\":1,\"\u{ffff}\":2,\"é\":3,\"z\":4,\"A\":5}").unwrap();
    let sorted = JsonGeneratorOptions {
        sort_keys: true,
        ..JsonGeneratorOptions::default()
    };
    assert_eq!(
        sorted.generate(&unicode).unwrap(),
        "{\"A\":5,\"z\":4,\"é\":3,\"\u{ffff}\":2,\"\u{10000}\":1}"
    );
    let canonical = JsonGeneratorOptions {
        rfc8785: true,
        ..JsonGeneratorOptions::default()
    };
    assert_eq!(
        canonical.generate(&unicode).unwrap(),
        "{\"A\":5,\"z\":4,\"é\":3,\"\u{10000}\":1,\"\u{ffff}\":2}"
    );
}

#[test]
fn json_parser_options_match_ruby_in_both_feature_lanes() {
    let lexical = r#"{"a":1.50,"b":1E21,"c":1e-7}"#;
    let neutral = JsonParserOptions::strict().parse_neutral(lexical).unwrap();
    assert_eq!(neutral.to_json(), lexical);
    assert_eq!(
        JsonParserOptions::strict()
            .parse(lexical)
            .unwrap()
            .to_string(),
        r#"{"a":1.5,"b":1e+21,"c":0.0000001}"#
    );
    let error = JsonParserOptions::strict()
        .with_max_nesting(Some(1))
        .parse("[[1]]")
        .unwrap_err();
    assert_eq!(error.to_string(), "nesting of 2 is too deep");
    let neutral = JsonParserOptions::strict()
        .with_allow_nan(true)
        .parse_neutral("[NaN,Infinity,-Infinity]")
        .unwrap();
    assert_eq!(neutral.to_json(), "[NaN,Infinity,-Infinity]");
    let wide = r#"{"a":123456789012345678901234567890}"#;
    assert_eq!(
        JsonParserOptions::strict().parse(wide).unwrap().to_string(),
        wide
    );
}
