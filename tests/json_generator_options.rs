//! Ruby-generated JSON generator option oracle through the LutaML option
//! filter (`Lutaml::Json::GeneratorOptions.filter` + `JSON.generate` /
//! `JSON.pretty_generate`).

use lutaml_rs::json_options::{filter_options, JsonGeneratorOptions};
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
