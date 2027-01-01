//! Ruby option and host-boundary evidence for Hash, TOML and YAML.
//!
//! `tests/fixtures/format_options/generate.rb` records:
//! * Ruby Hash/TOML adapters accept and ignore option arguments;
//! * Ruby's standard YAML adapter forwards Psych representation options
//!   (indentation, line_width, canonical, header), which the portable writer
//!   refuses with clause `format.yaml.representation-options`;
//! * Ruby YAML casts a naive timestamp in the host timezone, while Rust
//!   canonicalizes it as UTC (host-local boundary);
//! * Ruby YAML casts `.inf`/`-.inf`/`.nan` to non-finite Floats, outside the
//!   finite portable float contract.
#![cfg(feature = "generator")]

use lutaml_rs::capability::clause_by_id;
use lutaml_rs::contracts::{BuiltinType, ErrorReason};
use lutaml_rs::values::lexical::canonical_builtin_text;
use lutaml_rs::values::PortableFloat;
use lutaml_rs::yaml_options::{ensure_default, filter_yaml_options, YamlSerializeOptions};
use serde_json::Value;

fn fixture() -> Value {
    serde_json::from_str(include_str!("fixtures/format_options/cases.json")).unwrap()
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
fn yaml_representation_options_refuse_with_named_clause() {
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
    assert!(ensure_default(&default_options, "Model@default").is_ok());

    let clause = clause_by_id("format.yaml.representation-options").unwrap();
    assert_eq!(clause.id, "format.yaml.representation-options");
    for options in [
        YamlSerializeOptions {
            indentation: 4,
            ..YamlSerializeOptions::default()
        },
        YamlSerializeOptions {
            line_width: 20,
            ..YamlSerializeOptions::default()
        },
        YamlSerializeOptions {
            canonical: true,
            ..YamlSerializeOptions::default()
        },
        YamlSerializeOptions {
            header: true,
            ..YamlSerializeOptions::default()
        },
    ] {
        let error = options.validate().unwrap_err();
        assert_eq!(error.refusal_clause(), clause.id);
        assert!(error
            .to_string()
            .contains("refused clause format.yaml.representation-options:"));
        let contract = error.to_contract_error(Some("Model@default"));
        assert_eq!(contract.reason, ErrorReason::UnsupportedMapping);
        assert_eq!(contract.format.as_deref(), Some("yaml"));
        assert_eq!(contract.model_id.as_deref(), Some("Model@default"));
        assert!(contract
            .detail
            .as_deref()
            .unwrap()
            .contains("refused clause format.yaml.representation-options:"));
    }
    let error = ensure_default(
        &YamlSerializeOptions {
            indentation: 4,
            ..YamlSerializeOptions::default()
        },
        "Model@default",
    )
    .unwrap_err();
    assert_eq!(error.reason, ErrorReason::UnsupportedMapping);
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
            line_width: 20,
            canonical: true,
            header: true,
        }
    );
    assert_eq!(
        filter_yaml_options(serde_json::json!({}).as_object().unwrap()).unwrap(),
        YamlSerializeOptions::default()
    );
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
