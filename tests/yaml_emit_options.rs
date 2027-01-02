//! Ruby-generated YAML and YAML-LD representation-option oracle
//! (`tests/fixtures/yaml_emit_options/generate.rb`).
//!
//! Every valid Psych option combination (indentation, line_width including
//! folded `>-` blocks and `|2-` indicators, canonical, header and their
//! combinations) is emitted through yeptris `EmitOptions::psych(true)` and
//! compared byte-for-byte with the Ruby adapter output. Psych's option
//! validation errors (`line_width` below -1 or beyond the C int range)
//! refuse with the named representation-options clause and Ruby's message.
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

#[test]
fn yaml_option_matrix_matches_ruby_bytes() {
    let fixture = fixture();
    let data = fixture["data"].as_object().unwrap();
    let cases = fixture["yaml"].as_array().unwrap();
    assert!(!cases.is_empty());
    let mut matched = 0usize;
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
        let output = lutaml_rs::yamlld::generate_with_options(&value, &options)
            .unwrap_or_else(|error| panic!("{name}: {error}"));
        assert_eq!(output, expected, "{name}");
        matched += 1;
    }
    assert_eq!(matched + errored, cases.len());
    assert_eq!(errored, data.len() * 2, "line_width range errors");
    assert!(matched > 0);
}

#[test]
fn yamlld_option_matrix_matches_ruby_bytes() {
    let fixture = fixture();
    let data = fixture["data"].as_object().unwrap();
    let cases = fixture["yamlld"].as_array().unwrap();
    assert!(!cases.is_empty());
    for case in cases {
        let name = case["name"].as_str().unwrap();
        let value = data[case["data"].as_str().unwrap()].clone();
        let options = options(case);
        let expected = case["output"].as_str().unwrap();
        let output = lutaml_rs::yamlld::generate_with_options(&value, &options)
            .unwrap_or_else(|error| panic!("{name}: {error}"));
        assert_eq!(output, expected, "{name}");
    }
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
    let line_width_40 = YamlSerializeOptions {
        line_width: Some(40),
        ..YamlSerializeOptions::default()
    };
    let line_width_0 = YamlSerializeOptions {
        line_width: Some(0),
        ..YamlSerializeOptions::default()
    };
    let canonical = YamlSerializeOptions {
        canonical: true,
        ..YamlSerializeOptions::default()
    };
    let canonical_header = YamlSerializeOptions {
        canonical: true,
        header: true,
        ..YamlSerializeOptions::default()
    };
    // Psych renders a null, empty mapping or empty sequence root inline
    // regardless of indentation or line_width (yeptris would place the empty
    // collection on the next line); header adds the directive before the
    // inline root.
    for (value, inline, canonical_body) in [
        (serde_json::json!({}), "{}", "\n{}"),
        (serde_json::json!([]), "[]", "\n[]"),
        (Value::Null, "", "\n!!null \"\""),
    ] {
        let expected = if inline.is_empty() {
            "---\n".to_owned()
        } else {
            format!("--- {inline}\n")
        };
        for options in [&indent4, &line_width_40, &line_width_0] {
            assert_eq!(
                lutaml_rs::yamlld::generate_with_options(&value, options).unwrap(),
                expected
            );
        }
        assert_eq!(
            lutaml_rs::yamlld::generate_with_options(&value, &header).unwrap(),
            format!("%YAML 1.1\n{expected}")
        );
        // Canonical leaf roots take Psych's libyaml canonical document
        // through yeptris psych mode.
        let canonical_expected = format!("---{canonical_body}\n");
        assert_eq!(
            lutaml_rs::yamlld::generate_with_options(&value, &canonical).unwrap(),
            canonical_expected
        );
        assert_eq!(
            lutaml_rs::yamlld::generate_with_options(&value, &canonical_header).unwrap(),
            format!("%YAML 1.1\n{canonical_expected}")
        );
    }
}

#[test]
fn yaml_option_scalar_roots_match_ruby_psych() {
    let options = |name: &str| match name {
        "default" => YamlSerializeOptions::default(),
        "header" => YamlSerializeOptions {
            header: true,
            ..YamlSerializeOptions::default()
        },
        "canonical" => YamlSerializeOptions {
            canonical: true,
            ..YamlSerializeOptions::default()
        },
        "indent4" => YamlSerializeOptions {
            indentation: 4,
            ..YamlSerializeOptions::default()
        },
        "lw0" => YamlSerializeOptions {
            line_width: Some(0),
            ..YamlSerializeOptions::default()
        },
        "lw40" => YamlSerializeOptions {
            line_width: Some(40),
            ..YamlSerializeOptions::default()
        },
        other => panic!("unknown option set {other}"),
    };
    // Ruby Psych YAML.dump scalar-root bytes across the option matrix.
    let cases: &[(Value, &[(&str, &str)])] = &[
        (
            serde_json::json!("hello"),
            &[
                ("default", "--- hello\n"),
                ("header", "%YAML 1.1\n--- hello\n"),
                ("canonical", "---\n\"hello\"\n"),
                ("indent4", "--- hello\n"),
                ("lw0", "--- >-\n  hello\n"),
                ("lw40", "--- hello\n"),
            ],
        ),
        (
            serde_json::json!("has: colon"),
            &[
                ("default", "--- 'has: colon'\n"),
                ("header", "%YAML 1.1\n--- 'has: colon'\n"),
                ("canonical", "---\n\"has: colon\"\n"),
                ("lw0", "--- >-\n  has: colon\n"),
            ],
        ),
        (
            serde_json::json!("yes"),
            &[
                ("default", "--- 'yes'\n"),
                ("canonical", "---\n\"yes\"\n"),
                ("lw0", "--- >-\n  yes\n"),
            ],
        ),
        (
            serde_json::json!(" y"),
            &[
                ("default", "--- \" y\"\n"),
                ("canonical", "---\n\" y\"\n"),
                ("lw0", "--- >2-\n   y\n"),
            ],
        ),
        (
            serde_json::json!("line1\nline2"),
            &[
                ("default", "--- |-\n  line1\n  line2\n"),
                ("header", "%YAML 1.1\n--- |-\n  line1\n  line2\n"),
                ("canonical", "---\n\"line1\\nline2\"\n"),
                ("indent4", "--- |-\n    line1\n    line2\n"),
                ("lw0", "--- |-\n  line1\n  line2\n"),
            ],
        ),
        (
            serde_json::json!(7),
            &[
                ("default", "--- 7\n"),
                ("canonical", "---\n! \"7\"\n"),
                ("lw0", "--- 7\n"),
            ],
        ),
        (
            serde_json::json!(1.5),
            &[("default", "--- 1.5\n"), ("canonical", "---\n! \"1.5\"\n")],
        ),
        (
            serde_json::json!(true),
            &[
                ("default", "--- true\n"),
                ("canonical", "---\n! \"true\"\n"),
            ],
        ),
    ];
    for (value, rows) in cases {
        for (name, expected) in *rows {
            let output = lutaml_rs::yamlld::generate_with_options(value, &options(name)).unwrap();
            assert_eq!(output, *expected, "{value}/{name}");
        }
    }
}
