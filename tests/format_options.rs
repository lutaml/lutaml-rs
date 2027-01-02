//! Ruby option and host-boundary evidence for Hash, TOML and YAML.
//!
//! `tests/fixtures/format_options/generate.rb` records:
//! * Ruby Hash/TOML adapters accept and ignore option arguments;
//! * Ruby's standard YAML adapter forwards Psych representation options
//!   (indentation, line_width, canonical, header), which lutaml-rs wires
//!   through yeptris `EmitOptions` for Psych byte parity across the option
//!   matrix; invalid Psych option values refuse with clause
//!   `format.yaml.representation-options`;
//! * Ruby YAML casts a naive timestamp in the host timezone, while Rust
//!   canonicalizes it as UTC (host-local boundary);
//! * Ruby YAML casts `.inf`/`-.inf`/`.nan` to non-finite Floats, outside the
//!   finite portable float contract.
#![cfg(feature = "generator")]

use lutaml_rs::capability::clause_by_id;
use lutaml_rs::contracts::{BuiltinType, ErrorReason};
use lutaml_rs::values::lexical::canonical_builtin_text;
use lutaml_rs::values::PortableFloat;
use lutaml_rs::yaml_options::{filter_yaml_options, YamlSerializeOptions};
use serde_json::Value;

fn fixture() -> Value {
    serde_json::from_str(include_str!("fixtures/format_options/cases.json")).unwrap()
}

fn format_options_record() -> Value {
    serde_json::json!({
        "title": "a very long title ".repeat(5),
        "meta": {
            "nested": {"k": "v"},
            "list": [{"x": 1}]
        }
    })
}

#[test]
fn hash_and_toml_adapters_ignore_options_like_ruby() {
    let fixture = fixture();
    assert_eq!(
        fixture["hash"]["to_hash"],
        fixture["hash"]["to_hash_with_options"]
    );
    assert_eq!(
        fixture["toml"]["to_toml"],
        fixture["toml"]["to_toml_with_options"]
    );
    // Hash keeps its separate mapping (hsh) while JSON uses its own.
    let hash_object = fixture["hash"]["to_hash"].as_object().unwrap();
    assert!(hash_object.contains_key("hash_title"));
    assert!(!hash_object.contains_key("title"));
    assert!(fixture["hash"]["to_json"]
        .as_str()
        .unwrap()
        .contains("\"title\""));
}

#[test]
fn yaml_representation_options_match_ruby_bytes() {
    let fixture = fixture();
    let yaml = &fixture["yaml"];
    // Ruby's standard adapter changes bytes for every representation option.
    let default = yaml["default"].as_str().unwrap();
    for key in ["indentation", "line_width", "canonical", "header"] {
        assert_ne!(default, yaml[key].as_str().unwrap(), "{key}");
    }
    assert!(default.starts_with("---\n"));
    assert!(yaml["header"]
        .as_str()
        .unwrap()
        .starts_with("%YAML 1.1\n---\n"));
    assert!(yaml["indentation"]
        .as_str()
        .unwrap()
        .contains("\n    nested:"));

    let default_options = YamlSerializeOptions::default();
    assert!(default_options.is_default());
    assert!(default_options.validate().is_ok());
    let default_plan = default_options.plan(&format_options_record()).unwrap();
    assert!(default_plan.default_layout);
    assert_eq!(default_plan.indent, 2);
    assert_eq!(default_plan.line_width, None);
    assert!(!default_plan.canonical);
    assert!(!default_plan.header);

    // indentation is wired through yeptris EmitOptions::indent.
    let indented = YamlSerializeOptions {
        indentation: 4,
        ..YamlSerializeOptions::default()
    };
    assert!(indented.validate().is_ok());
    let plan = indented.plan(&format_options_record()).unwrap();
    assert!(!plan.default_layout);
    assert_eq!(plan.indent, 4);
    assert_eq!(plan.line_width, None);
    // libyaml resets indentation outside 2..=9 to 2 (Ruby parity).
    for out_of_range in [0, 1, 10, 20] {
        let plan = YamlSerializeOptions {
            indentation: out_of_range,
            ..YamlSerializeOptions::default()
        }
        .plan(&serde_json::json!({"a": "b"}))
        .unwrap();
        assert_eq!(plan.indent, 2, "indentation {out_of_range}");
        assert!(plan.default_layout, "indentation {out_of_range}");
    }

    // header is the %YAML 1.1 directive Psych emits before the document.
    let header = YamlSerializeOptions {
        header: true,
        ..YamlSerializeOptions::default()
    };
    assert!(header.validate().is_ok());
    let plan = header.plan(&format_options_record()).unwrap();
    assert!(plan.header);
    assert!(plan.default_layout);

    // line_width -1 (unbounded) maps to LineWidth::Unbounded.
    let unbounded = YamlSerializeOptions {
        line_width: Some(-1),
        ..YamlSerializeOptions::default()
    };
    let plan = unbounded.plan(&format_options_record()).unwrap();
    assert_eq!(plan.line_width, Some(-1));
    assert!(!plan.default_layout);

    // A positive line_width is carried raw: Psych's YAMLTree folded-style
    // selection uses the raw width even where libyaml clamps the folding
    // column, so widths at or below twice the indent stay distinct from the
    // absent option.
    let narrow = YamlSerializeOptions {
        line_width: Some(20),
        ..YamlSerializeOptions::default()
    };
    let plan = narrow.plan(&format_options_record()).unwrap();
    assert_eq!(plan.line_width, Some(20));
    assert!(!plan.default_layout);
    let clamped = YamlSerializeOptions {
        line_width: Some(1),
        ..YamlSerializeOptions::default()
    };
    let plan = clamped.plan(&serde_json::json!({"a": "b"})).unwrap();
    assert_eq!(plan.line_width, Some(1));
    assert_eq!(plan.indent, 2);
    assert!(!plan.default_layout);

    // canonical rides yeptris EmitOptions::canonical with psych mode.
    let canonical = YamlSerializeOptions {
        canonical: true,
        ..YamlSerializeOptions::default()
    };
    assert!(canonical.validate().is_ok());
    let plan = canonical.plan(&format_options_record()).unwrap();
    assert!(plan.canonical);
    assert!(!plan.default_layout);

    // Psych's line_width validation errors: ArgumentError below -1 and
    // RangeError above the C int range.
    let negative = YamlSerializeOptions {
        line_width: Some(-2),
        ..YamlSerializeOptions::default()
    }
    .validate()
    .unwrap_err();
    assert_eq!(
        negative.detail,
        "Invalid line_width -2, must be non-negative or -1 for unlimited."
    );
    let too_big = YamlSerializeOptions {
        line_width: Some(2_147_483_648),
        ..YamlSerializeOptions::default()
    }
    .validate()
    .unwrap_err();
    assert_eq!(
        too_big.detail,
        "integer 2147483648 too big to convert to 'int'"
    );
    // Option validation errors keep the named contract shape.
    let clause = clause_by_id("format.yaml.representation-options").unwrap();
    assert_eq!(clause.id, "format.yaml.representation-options");
    assert_eq!(negative.refusal_clause(), clause.id);
    assert!(negative
        .to_string()
        .contains("refused clause format.yaml.representation-options:"));
    let contract = negative.to_contract_error(Some("Model@default"));
    assert_eq!(contract.reason, ErrorReason::UnsupportedMapping);
    assert_eq!(contract.format.as_deref(), Some("yaml"));
    assert_eq!(contract.model_id.as_deref(), Some("Model@default"));
    assert!(contract
        .detail
        .as_deref()
        .unwrap()
        .contains("refused clause format.yaml.representation-options:"));

    // Ruby-byte parity across the option matrix (yeptris psych emitter).
    #[cfg(feature = "yaml")]
    {
        let record = format_options_record();
        for (options, key) in [
            (YamlSerializeOptions::default(), "default"),
            (indented.clone(), "indentation"),
            (narrow.clone(), "line_width"),
            (canonical.clone(), "canonical"),
            (header.clone(), "header"),
        ] {
            assert_eq!(
                lutaml_rs::yamlld::generate_with_options(&record, &options).unwrap(),
                yaml[key].as_str().unwrap(),
                "{key}"
            );
        }
        let lead_multiline = serde_json::json!({"text": "  indented\nline2"});
        assert_eq!(
            lutaml_rs::yamlld::generate_with_options(&lead_multiline, &unbounded).unwrap(),
            "---\ntext: |2-\n    indented\n  line2\n"
        );
    }
}

#[test]
fn yaml_option_filter_reads_ruby_psych_keys() {
    let map = serde_json::json!({
        "indentation": 4,
        "line_width": 20,
        "canonical": true,
        "header": true,
        "pretty": true,
        "register": "default",
    });
    let options = filter_yaml_options(map.as_object().unwrap()).unwrap();
    assert_eq!(
        options,
        YamlSerializeOptions {
            indentation: 4,
            line_width: Some(20),
            canonical: true,
            header: true,
        }
    );
    assert_eq!(
        filter_yaml_options(serde_json::json!({}).as_object().unwrap()).unwrap(),
        YamlSerializeOptions::default()
    );
    let header_only = filter_yaml_options(
        serde_json::json!({"header": true, "pretty": true})
            .as_object()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(header_only.line_width, None);
    for (key, value) in [
        ("indentation", serde_json::json!("4")),
        ("line_width", serde_json::json!(true)),
        ("canonical", serde_json::json!(1)),
        ("header", serde_json::json!("yes")),
    ] {
        let mut map = serde_json::Map::new();
        map.insert(key.to_owned(), value);
        assert!(filter_yaml_options(&map).is_err(), "{key}");
    }
}

#[test]
fn host_local_yaml_timestamp_and_non_finite_float_boundaries_are_recorded() {
    let fixture = fixture();
    let host = &fixture["host_local_timestamp"];
    assert_eq!(host["tz"], "Asia/Singapore");
    // Ruby resolves the naive timestamp in the host timezone (+08:00).
    assert_eq!(host["at"], "2024-01-01T20:00:00+08:00");
    // The portable Rust lexical cast is host-independent and treats a naive
    // timestamp as UTC.
    let rust = canonical_builtin_text(&BuiltinType::DateTime, "2024-01-01 12:00:00").unwrap();
    assert_eq!(rust, "2024-01-01T12:00:00+00:00");
    assert_eq!(
        canonical_builtin_text(&BuiltinType::DateTime, "2024-01-01T12:00:00Z").unwrap(),
        "2024-01-01T12:00:00+00:00"
    );

    // Ruby reads YAML non-finite floats into Float::INFINITY/NaN and dumps
    // them back as .inf/-.inf/.nan; the portable float contract is finite-only.
    for (token, info) in [
        (".inf", "Infinity"),
        ("-.inf", "-Infinity"),
        (".nan", "NaN"),
    ] {
        assert_eq!(fixture["nonfinite_float"][token]["ratio"], info);
        assert!(fixture["nonfinite_float"][token]["yaml"]
            .as_str()
            .unwrap()
            .contains(token));
        assert!(PortableFloat::new(f64::INFINITY).is_err());
        assert!(PortableFloat::new(f64::NEG_INFINITY).is_err());
        assert!(PortableFloat::new(f64::NAN).is_err());
    }
}
