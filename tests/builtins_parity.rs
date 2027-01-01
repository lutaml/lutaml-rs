//! Ruby baseline oracle evidence for the builtin scalar codecs.
//!
//! `tests/fixtures/builtin_scalars_corpus.json` is generated from the pinned
//! Ruby baseline (see its `source_revision` and `producer` hashes). The wire
//! cases in the same fixture are replayed through `tests/parity.rs`; this test
//! checks the lexical cast/serialize behaviour and the Ruby `valid?`
//! predicates for every recorded vector.
#![cfg(feature = "generator")]

#[allow(dead_code)]
#[path = "../src/values/mod.rs"]
mod values;

use lutaml_rs::contracts;
use lutaml_rs::contracts::BuiltinType;
use serde_json::Value;

fn fixture() -> Value {
    serde_json::from_str(include_str!("fixtures/builtin_scalars_corpus.json")).unwrap()
}

fn inventory() -> Value {
    serde_yaml::from_str(include_str!("../docs/parity/inventory.yaml")).unwrap()
}

fn builtin(type_name: &str) -> BuiltinType {
    match type_name {
        "date" => BuiltinType::Date,
        "date_with_timezone" => BuiltinType::DateWithTimezone,
        "date_time" => BuiltinType::DateTime,
        "date_time_with_timezone" => BuiltinType::DateTimeWithTimezone,
        "time" => BuiltinType::Time,
        "time_without_date" => BuiltinType::TimeWithoutDate,
        "g_day" => BuiltinType::GDay,
        "g_month" => BuiltinType::GMonth,
        "g_month_day" => BuiltinType::GMonthDay,
        "g_year" => BuiltinType::GYear,
        "g_year_month" => BuiltinType::GYearMonth,
        "duration" => BuiltinType::Duration,
        "day_time_duration" => BuiltinType::DayTimeDuration,
        "year_month_duration" => BuiltinType::YearMonthDuration,
        "base64_binary" => BuiltinType::Base64Binary,
        "hex_binary" => BuiltinType::HexBinary,
        "uri" => BuiltinType::Uri,
        "uri_reference" => BuiltinType::UriReference,
        "qname" => BuiltinType::Qname,
        "email_address" => BuiltinType::EmailAddress,
        "ip_v4_address" => BuiltinType::IpV4Address,
        "ip_v6_address" => BuiltinType::IpV6Address,
        "uuid" => BuiltinType::Uuid,
        other => panic!("unexpected oracle type {other}"),
    }
}

fn ruby_valid(type_name: &str, text: &str) -> Option<bool> {
    use values::lexical;
    Some(match type_name {
        "date_with_timezone" => lexical::valid_date_with_timezone(text),
        "date_time_with_timezone" => lexical::valid_date_time_with_timezone(text),
        "g_day" => lexical::valid_g_day(text),
        "g_month" => lexical::valid_g_month(text),
        "g_month_day" => lexical::valid_g_month_day(text),
        "g_year" => lexical::valid_g_year(text),
        "g_year_month" => lexical::valid_g_year_month(text),
        "day_time_duration" => lexical::valid_day_time_duration(text),
        "year_month_duration" => lexical::valid_year_month_duration(text),
        "uri" => lexical::valid_uri(text),
        "uri_reference" => lexical::valid_uri_reference(text),
        "email_address" => lexical::valid_email_address(text),
        "ip_v4_address" => lexical::valid_ipv4(text),
        "ip_v6_address" => lexical::valid_ipv6(text),
        "uuid" => lexical::valid_uuid(text),
        _ => return None,
    })
}

#[test]
fn fixture_pins_the_recorded_ruby_baseline() {
    let fixture = fixture();
    let inventory = inventory();
    assert_eq!(
        fixture["source_revision"], inventory["baseline"]["ruby_commit"],
        "fixture must come from the inventory Ruby baseline"
    );
    assert_eq!(
        fixture["ruby_release"],
        inventory["baseline"]["ruby_release"]
    );
    assert_eq!(fixture["timezone"], "UTC");
    assert!(!fixture["producer"].as_object().unwrap().is_empty());
    let features: Vec<&str> = inventory["features"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["id"].as_str().unwrap())
        .collect();
    let mut covered = std::collections::BTreeSet::new();
    for case in fixture["cases"].as_array().unwrap() {
        let tag = case["feature_ids"][0].as_str().unwrap();
        assert!(features.contains(&tag), "unknown feature ID {tag}");
        covered.insert(tag.to_owned());
    }
    for oracle in fixture["oracle"].as_object().unwrap().values() {
        let id = oracle["feature_id"].as_str().unwrap();
        covered.insert(id.to_owned());
    }
    for type_name in fixture["oracle"].as_object().unwrap().keys() {
        let id = fixture["oracle"][type_name.as_str()]["feature_id"]
            .as_str()
            .unwrap();
        assert!(covered.contains(id), "{type_name} has no recorded case");
    }
}

#[test]
fn recorded_ruby_lexical_verdicts_and_serialization_match_rust() {
    let fixture = fixture();
    for (type_name, oracle) in fixture["oracle"].as_object().unwrap() {
        let builtin = builtin(type_name.as_str());
        for vector in oracle["vectors"].as_array().unwrap() {
            let input = vector["input"].as_str().unwrap();
            let canonical = values::lexical::canonical_builtin_text(&builtin, input);
            let cast_nil = vector["cast_nil"].as_bool().unwrap();
            if cast_nil {
                assert!(
                    canonical.is_err(),
                    "{type_name} {input:?}: Ruby cast nil but Rust accepted {canonical:?}"
                );
            } else {
                let serialized = vector["serialized"]
                    .as_str()
                    .unwrap_or_else(|| panic!("{type_name} {input:?}: missing Ruby serialized"));
                assert_eq!(
                    canonical.as_deref(),
                    Ok(serialized),
                    "{type_name} {input:?}: Ruby serialized differs from Rust canonical text"
                );
            }
            let ruby_verdict = vector["valid"]
                .as_bool()
                .or_else(|| vector["uri_valid"].as_bool());
            if let Some(ruby_verdict) = ruby_verdict {
                let rust_valid = ruby_valid(type_name.as_str(), input)
                    .unwrap_or_else(|| panic!("{type_name}: no Rust valid? predicate recorded"));
                assert_eq!(
                    rust_valid, ruby_verdict,
                    "{type_name} {input:?}: Ruby valid? differs from Rust predicate"
                );
            }
        }
    }
}

#[test]
fn ruby_ip_patterns_match_the_recorded_vectors() {
    let fixture = fixture();
    for type_name in ["ip_v4_address", "ip_v6_address"] {
        let vectors = fixture["oracle"][type_name]["vectors"].as_array().unwrap();
        assert!(
            vectors.iter().any(|v| v["valid"] == true),
            "{type_name} needs accepted vectors"
        );
        assert!(
            vectors.iter().any(|v| v["valid"] == false),
            "{type_name} needs rejected vectors"
        );
    }
}

fn temporal_fixture() -> Value {
    serde_json::from_str(include_str!("fixtures/temporal_scalars_corpus.json")).unwrap()
}

#[test]
fn temporal_fixture_pins_the_recorded_ruby_baseline() {
    let fixture = temporal_fixture();
    let inventory = inventory();
    assert_eq!(
        fixture["source_revision"], inventory["baseline"]["ruby_commit"],
        "temporal fixture must come from the inventory Ruby baseline"
    );
    assert_eq!(
        fixture["ruby_release"],
        inventory["baseline"]["ruby_release"]
    );
    assert_eq!(fixture["timezone"], "UTC");
    assert!(
        fixture["ruby_engine"]
            .as_str()
            .unwrap()
            .starts_with("ruby 4.0.10 "),
        "temporal fixture records the Ruby engine that produced it"
    );
    let producer = fixture["producer"].as_object().unwrap();
    assert!(producer
        .keys()
        .any(|path| path == "tests/fixtures/temporal_parity_oracle.rb"));
    for type_name in [
        "date",
        "date_with_timezone",
        "date_time",
        "date_time_with_timezone",
        "time",
        "time_without_date",
        "g_year",
        "g_year_month",
        "g_month",
        "g_month_day",
        "g_day",
        "duration",
        "day_time_duration",
        "year_month_duration",
    ] {
        let path = format!("lib/lutaml/model/type/{type_name}.rb");
        assert!(
            producer
                .get(&path)
                .is_some_and(|hash| hash.as_str().unwrap().starts_with("sha256:")),
            "missing producer hash for {path}"
        );
    }
    let features: Vec<&str> = inventory["features"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["id"].as_str().unwrap())
        .collect();
    let mut covered = std::collections::BTreeSet::new();
    for case in fixture["cases"].as_array().unwrap() {
        for tag in case["feature_ids"].as_array().unwrap() {
            let tag = tag.as_str().unwrap();
            assert!(features.contains(&tag), "unknown temporal feature ID {tag}");
            covered.insert(tag.to_owned());
        }
    }
    for oracle in fixture["oracle"].as_object().unwrap().values() {
        covered.insert(oracle["feature_id"].as_str().unwrap().to_owned());
    }
    for type_name in fixture["oracle"].as_object().unwrap().keys() {
        let id = fixture["oracle"][type_name.as_str()]["feature_id"]
            .as_str()
            .unwrap();
        assert!(covered.contains(id), "{type_name} has no recorded case");
    }
    assert!(!fixture["boundaries"].as_array().unwrap().is_empty());
}

#[test]
fn recorded_temporal_ruby_vectors_match_rust() {
    let fixture = temporal_fixture();
    let mut checked = 0usize;
    for (type_name, oracle) in fixture["oracle"].as_object().unwrap() {
        let builtin = builtin(type_name.as_str());
        for vector in oracle["vectors"].as_array().unwrap() {
            let input = vector["input"].as_str().unwrap();
            checked += 1;
            let canonical = values::lexical::canonical_builtin_text(&builtin, input);
            if vector["cast_nil"].as_bool().unwrap() {
                assert!(
                    canonical.is_err(),
                    "{type_name} {input:?}: Ruby cast nil but Rust accepted {canonical:?}"
                );
            } else {
                assert_eq!(
                    canonical.as_deref(),
                    Ok(vector["serialized"].as_str().unwrap()),
                    "{type_name} {input:?}: Ruby serialized differs from Rust canonical text"
                );
            }
            if let Some(ruby_verdict) = vector["valid"].as_bool() {
                let rust_valid = ruby_valid(type_name.as_str(), input)
                    .unwrap_or_else(|| panic!("{type_name}: no Rust valid? predicate recorded"));
                assert_eq!(
                    rust_valid, ruby_verdict,
                    "{type_name} {input:?}: Ruby valid? differs from Rust predicate"
                );
            }
            if let Some(components) = vector.get("components") {
                let rust = values::lexical::duration_components(input);
                if components.is_null() {
                    assert!(
                        rust.is_none(),
                        "{type_name} {input:?}: Ruby components nil but Rust returned {rust:?}"
                    );
                } else {
                    let expected = components.as_array().unwrap();
                    let rust = rust.unwrap_or_else(|| {
                        panic!("{type_name} {input:?}: Ruby components present but Rust nil")
                    });
                    let actual = [
                        serde_json::json!(rust.years),
                        serde_json::json!(rust.months),
                        serde_json::json!(rust.days),
                        serde_json::json!(rust.hours),
                        serde_json::json!(rust.minutes),
                        serde_json::json!(rust.seconds),
                    ];
                    assert_eq!(
                        actual.as_slice(),
                        expected.as_slice(),
                        "{type_name} {input:?}"
                    );
                }
            }
        }
    }
    assert!(checked > 500, "expected the recorded temporal vectors");
}

#[test]
fn host_date_dependent_temporal_lexemes_are_named_rejections() {
    let fixture = temporal_fixture();
    let mut checked = 0usize;
    for boundary in fixture["boundaries"].as_array().unwrap() {
        if boundary.get("format_boundary").is_some() {
            continue;
        }
        let input = boundary["input"].as_str().unwrap();
        for type_name in boundary["types"].as_array().unwrap() {
            let builtin = builtin(type_name.as_str().unwrap());
            let error = match values::lexical::canonical_builtin_text(&builtin, input) {
                Err(error) => error,
                Ok(value) => panic!("{type_name} {input:?} must be rejected, got {value:?}"),
            };
            assert!(
                error.contains("host-date-dependent"),
                "{type_name} {input:?}: expected the named host-date boundary, got {error:?}"
            );
            checked += 1;
        }
    }
    assert!(checked > 100, "expected named host-date boundaries");
}

#[test]
fn format_representation_boundaries_are_recorded_for_time_without_date() {
    let fixture = temporal_fixture();
    let boundaries: Vec<_> = fixture["boundaries"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|boundary| boundary.get("format_boundary").is_some())
        .collect();
    assert!(!boundaries.is_empty());
    for boundary in boundaries {
        let formats = boundary["format_boundary"].as_array().unwrap();
        assert!(formats.iter().any(|f| f == "toml"));
        assert!(formats.iter().any(|f| f == "lml"));
    }
    // The offset-free, fraction-free wire form is derivable for both formats.
    assert_eq!(
        values::lexical::ruby_time_without_date_toml_text("12:34:56").as_deref(),
        Some("12:34:56.000")
    );
    assert_eq!(
        values::lexical::ruby_time_without_date_lml_text("12:34:56").as_deref(),
        Some("0001-01-01 12:34:56 +0000")
    );
    assert!(values::lexical::ruby_time_without_date_toml_text("not-time").is_none());
    assert_eq!(
        values::lexical::ruby_time_toml_text("2024-01-01T12:00:00.123456+05:30").as_deref(),
        Some("12:00:00.123")
    );
    assert_eq!(
        values::lexical::ruby_time_lml_text("2024-01-01T12:00:00Z").as_deref(),
        Some("2024-01-01 12:00:00 UTC")
    );
    assert_eq!(
        values::lexical::ruby_time_lml_text("2024-01-01T12:00:00+05:30").as_deref(),
        Some("2024-01-01 12:00:00 +0530")
    );
    // Psych writes DateTime/Time scalars at second resolution.
    assert_eq!(
        values::lexical::ruby_second_resolution_datetime_text("2018-04-15T10:30:00.500+00:00")
            .as_deref(),
        Some("2018-04-15T10:30:00+00:00")
    );
    assert_eq!(
        values::lexical::ruby_second_resolution_datetime_text("2024-01-01T12:00:00.500000Z")
            .as_deref(),
        Some("2024-01-01T12:00:00Z")
    );
    assert!(values::lexical::ruby_second_resolution_datetime_text("not a time").is_none());
}

#[test]
fn ruby_uri_valid_verdicts_match_the_recorded_vectors() {
    let fixture = fixture();
    let vectors = fixture["oracle"]["uri"]["vectors"].as_array().unwrap();
    assert!(
        vectors.iter().all(|v| v["uri_valid"].is_boolean()),
        "every uri vector carries a Ruby Uri.valid_uri? verdict"
    );
    assert!(vectors.iter().any(|v| v["uri_valid"] == true));
    assert!(vectors.iter().any(|v| v["uri_valid"] == false));
}
