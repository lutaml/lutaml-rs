//! Ruby-generated YAML and YAML-LD representation-option oracle
//! (`tests/fixtures/yaml_emit_options/generate.rb`).
//!
//! Supported Psych option combinations are re-emitted through yeptris
//! `EmitOptions` and compared byte-for-byte with the Ruby adapter output.
//! Combinations that need an emitter capability yeptris does not provide
//! (Psych's libyaml canonical form, folded-block `line_width`, explicit
//! literal indentation indicators) must refuse with the named
//! representation-options clause, never emit different bytes.
#![cfg(all(feature = "generator", feature = "yaml"))]

use lutaml_rs::yaml_options::{filter_yaml_options, YamlSerializeOptions};
use serde_json::Value;

const FIXTURE: &str = include_str!("fixtures/yaml_emit_options/cases.json");

fn fixture() -> Value {
    serde_json::from_str(FIXTURE).unwrap()
}

fn options(case: &Value) -> YamlSerializeOptions {
    filter_yaml_options(case["options"].as_object().unwrap()).unwrap()
}

/// Case names whose Psych output requires a yeptris capability that does not
/// exist, keyed to the refusal detail marker.
fn expected_refusals() -> Vec<(String, &'static str)> {
    let shapes = [
        "short",
        "wrap",
        "long",
        "multiline",
        "lead_multiline",
        "lead_multiline_trailing",
        "special",
    ];
    let mut out = Vec::new();
    for shape in shapes {
        for option in ["canonical", "canonical_indent4"] {
            out.push((format!("{shape}/{option}"), "canonical"));
        }
    }
    // Psych's YAMLTree selects its folded-block scalar style when a string
    // (key or value) is longer than line_width; yeptris cannot emit it.
    for (shape, option) in [
        ("short", "line_width_0"),
        ("short", "line_width_5"),
        ("wrap", "line_width_0"),
        ("wrap", "line_width_5"),
        ("long", "line_width_0"),
        ("long", "line_width_5"),
        ("long", "line_width_20"),
        ("long", "line_width_40"),
        ("long", "line_width_80"),
        ("long", "indent4_line_width_40"),
        ("multiline", "line_width_0"),
        ("lead_multiline", "line_width_0"),
        ("lead_multiline_trailing", "line_width_0"),
        ("special", "line_width_0"),
        ("special", "line_width_5"),
    ] {
        out.push((format!("{shape}/{option}"), "folded-block"));
    }
    // Re-emitting a literal block that needs an explicit indentation
    // indicator: Psych writes `|2-`, yeptris writes `|-2`.
    for option in [
        "indent3",
        "indent4",
        "indent9",
        "line_width_unbounded",
        "line_width_5",
        "line_width_20",
        "line_width_40",
        "line_width_100",
        "indent4_line_width_40",
        "indent4_line_width_unbounded",
        "indent4_line_width_100",
        "indent4_header",
        "line_width_unbounded_header",
    ] {
        out.push(("lead_multiline/".to_owned() + option, "|2-"));
    }
    out
}

#[test]
fn yaml_option_matrix_matches_ruby_or_refuses_by_named_clause() {
    let fixture = fixture();
    let data = fixture["data"].as_object().unwrap();
    let refusals = expected_refusals();
    let cases = fixture["yaml"].as_array().unwrap();
    assert!(!cases.is_empty());
    let mut matched = 0usize;
    let mut refused = 0usize;
    let mut errored = 0usize;
    for case in cases {
        let name = case["name"].as_str().unwrap();
        let value = data[case["data"].as_str().unwrap()].clone();
        let options = options(case);
        if let Some(ruby_error) = case.get("error").and_then(Value::as_str) {
            let message = ruby_error.split_once(": ").unwrap().1;
            let error = options.plan(&value).unwrap_err();
            assert_eq!(error.detail, message, "{name}");
            assert_eq!(
                error.refusal_clause(),
                "format.yaml.representation-options",
                "{name}"
            );
            errored += 1;
            continue;
        }
        let expected = case["output"].as_str().unwrap();
        let expected_refusal = refusals.iter().find(|(refused, _)| refused == name);
        let plan = options.plan(&value);
        match plan {
            Ok(plan) => {
                assert!(
                    expected_refusal.is_none(),
                    "{name}: expected refusal {expected_refusal:?}, planned {plan:?}"
                );
                let output = lutaml_rs::yamlld::generate_with_options(&value, &options)
                    .unwrap_or_else(|error| panic!("{name}: {error}"));
                assert_eq!(output, expected, "{name}");
                matched += 1;
            }
            Err(error) => {
                let marker = expected_refusal
                    .unwrap_or_else(|| panic!("{name}: unexpected refusal {}", error.detail))
                    .1;
                assert!(
                    error.detail.contains(marker),
                    "{name}: detail {:?} lacks {marker:?}",
                    error.detail
                );
                let refusal = lutaml_rs::yamlld::generate_with_options(&value, &options)
                    .expect_err("unsupported option must refuse");
                assert_eq!(
                    refusal.refusal_clause(),
                    Some("format.yamlld.representation-options"),
                    "{name}: {refusal}"
                );
                assert!(
                    refusal
                        .to_string()
                        .contains("refused clause format.yamlld.representation-options:"),
                    "{name}: {refusal}"
                );
                refused += 1;
            }
        }
    }
    assert_eq!(matched + refused + errored, cases.len());
    assert_eq!(errored, data.len() * 2, "line_width range errors");
    assert!(refused > 0 && matched > 0);
}

#[test]
fn yamlld_option_matrix_matches_ruby_or_refuses_by_named_clause() {
    let fixture = fixture();
    let data = fixture["data"].as_object().unwrap();
    let refusals = [
        ("long/line_width_40", "folded-block"),
        ("long/canonical", "canonical"),
    ];
    let mut matched = 0usize;
    let mut refused = 0usize;
    for case in fixture["yamlld"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let value = data[case["data"].as_str().unwrap()].clone();
        let options = options(case);
        let expected = case["output"].as_str().unwrap();
        if let Some((_, marker)) = refusals.iter().find(|(refused, _)| *refused == name) {
            let error = lutaml_rs::yamlld::generate_with_options(&value, &options)
                .expect_err("unsupported option must refuse");
            assert_eq!(
                error.refusal_clause(),
                Some("format.yamlld.representation-options"),
                "{name}"
            );
            assert!(error.to_string().contains(marker), "{name}: {error}");
            refused += 1;
        } else {
            let output = lutaml_rs::yamlld::generate_with_options(&value, &options)
                .unwrap_or_else(|error| panic!("{name}: {error}"));
            assert_eq!(output, expected, "{name}");
            matched += 1;
        }
    }
    assert_eq!(matched, 5);
    assert_eq!(refused, 2);
}

#[test]
fn yaml_option_error_cases_carry_ruby_messages() {
    let fixture = fixture();
    let data = &fixture["data"]["short"];
    for (option, ruby_message) in [
        (
            "line_width_negative_two",
            "Invalid line_width -2, must be non-negative or -1 for unlimited.",
        ),
        (
            "line_width_too_big",
            "integer 2147483648 too big to convert to 'int'",
        ),
    ] {
        let case = fixture["yaml"]
            .as_array()
            .unwrap()
            .iter()
            .find(|case| case["name"] == format!("short/{option}"))
            .unwrap();
        assert!(case["error"].as_str().unwrap().ends_with(ruby_message));
        let error = options(case).plan(data).unwrap_err();
        assert_eq!(error.detail, ruby_message);
        assert_eq!(error.refusal_clause(), "format.yaml.representation-options");
    }
}

#[test]
fn yaml_option_leaf_roots_keep_psych_inline_form() {
    let indent4 = YamlSerializeOptions {
        indentation: 4,
        ..YamlSerializeOptions::default()
    };
    let header = YamlSerializeOptions {
        header: true,
        ..YamlSerializeOptions::default()
    };
    // Psych renders a null, empty mapping or empty sequence root inline
    // regardless of indentation (yeptris would place it on the next line).
    for (value, inline) in [
        (serde_json::json!({}), "{}"),
        (serde_json::json!([]), "[]"),
        (Value::Null, ""),
    ] {
        let expected = if inline.is_empty() {
            "---\n".to_owned()
        } else {
            format!("--- {inline}\n")
        };
        assert_eq!(
            lutaml_rs::yamlld::generate_with_options(&value, &indent4).unwrap(),
            expected
        );
        assert_eq!(
            lutaml_rs::yamlld::generate_with_options(&value, &header).unwrap(),
            format!("%YAML 1.1\n{expected}")
        );
    }
}
