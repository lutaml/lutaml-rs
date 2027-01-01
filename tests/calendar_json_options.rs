//! Calendar types under Ruby JSON generator options.
//!
//! `tests/fixtures/calendar_json_options/generate.rb` pins a Ruby model with
//! every calendar builtin and records `to_json(options)` through the Ruby JSON
//! profile for the generator option matrix. The generated Rust codec must
//! produce identical bytes.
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

use serde_json::Value;

fn fixture() -> Value {
    serde_json::from_str(include_str!("fixtures/calendar_json_options/cases.json")).unwrap()
}

#[test]
fn generated_calendar_codec_matches_ruby_generator_options() {
    let fixture = fixture();
    let cases = fixture["cases"].as_array().unwrap();
    assert!(!cases.is_empty());
    for case in cases {
        assert!(
            case.get("expected_output").is_some(),
            "{}: unexpected error case",
            case["id"]
        );
    }
    let bundle = fixture["bundle"].to_string();
    let snapshot = lutaml_rs::lml::load(bundle.as_bytes(), lutaml_rs::InputFormat::Json).unwrap();
    let artifacts = lutaml_rs::artifacts::Artifacts::generate(&snapshot).unwrap();
    assert!(artifacts.files.contains_key("json_codecs.rs"));
    let cases_json = serde_json::to_string(&fixture).unwrap();
    parity::yaml_consumer(
        "calendar-json-options-consumer",
        &artifacts,
        &[("cases.json", &cases_json)],
        r####"
#[cfg(test)]
mod calendar_json_option_tests {
    use super::json_codecs::*;
    use super::json_options::filter_options;
    use serde_json::Value;

    #[test]
    fn calendar_types_match_ruby_generator_options() {
        let fixture: Value =
            serde_json::from_str(include_str!("cases.json")).unwrap();
        for case in fixture["cases"].as_array().unwrap() {
            let id = case["id"].as_str().unwrap();
            let input = case["input"].as_str().unwrap();
            let options = filter_options(case["options"].as_object().unwrap())
                .unwrap_or_else(|e| panic!("{id}: {e}"));
            let model = read_CalendarJsonFixtures_CalendarRecord_json_ruby(input)
                .unwrap_or_else(|e| panic!("{id}: read: {e}"));
            let output = write_CalendarJsonFixtures_CalendarRecord_json_ruby_with_options(
                &model, &options,
            )
            .unwrap_or_else(|e| panic!("{id}: write: {e}"));
            assert_eq!(
                output,
                case["expected_output"].as_str().unwrap(),
                "{id}"
            );
        }
    }

    #[test]
    fn calendar_types_round_trip_through_the_generator_options_entry_points() {
        let fixture: Value =
            serde_json::from_str(include_str!("cases.json")).unwrap();
        let case = fixture["cases"]
            .as_array()
            .unwrap()
            .iter()
            .find(|case| case["id"] == "full-pretty_sort_keys")
            .unwrap();
        let input = case["input"].as_str().unwrap();
        let options = filter_options(case["options"].as_object().unwrap()).unwrap();
        let model = read_CalendarJsonFixtures_CalendarRecord_json_ruby(input).unwrap();
        let pretty = write_CalendarJsonFixtures_CalendarRecord_json_ruby_with_options(
            &model, &options,
        )
        .unwrap();
        let compact = write_CalendarJsonFixtures_CalendarRecord_json_ruby(&model).unwrap();
        let reparsed: Value = serde_json::from_str(&pretty).unwrap();
        let compact_value: Value = serde_json::from_str(&compact).unwrap();
        assert_eq!(reparsed, compact_value);
        // The standard (portable-exact) profile keeps calendar text as strings.
        let standard = write_CalendarJsonFixtures_CalendarRecord_json(&model).unwrap();
        let standard_value: Value = serde_json::from_str(&standard).unwrap();
        assert_eq!(standard_value["year"], Value::String("2024".into()));
    }
}
"####,
        "\"xml\",\"toml\"",
    )
    .unwrap();
}
