#[allow(dead_code)]
#[path = "../src/values/mod.rs"]
mod values;
use lutaml_rs::contracts;
use lutaml_rs::contracts::{ErrorReason, NeutralValue, TypeBinding, TypeBindings};
use num_bigint::BigInt;
use num_rational::BigRational;
use std::collections::BTreeMap;
use values::{
    is_exact_decimal, is_exact_integer, parse_decimal, render_decimal, require_binding,
    validate_decimal_facets, ExactDecimal, ExactInteger,
};

#[test]
fn authored_decimal_strings_survive_serde_exactly() {
    for text in [
        "273.15", "459.67", "0.01", "1.2300", "-0.00", "+01.20", ".5", "1.",
    ] {
        let value = ExactDecimal::parse(text).unwrap();
        assert_eq!(value.as_str(), text);
        let json = serde_json::to_string(&value).unwrap();
        assert_eq!(json, serde_json::to_string(text).unwrap());
        assert_eq!(serde_json::from_str::<ExactDecimal>(&json).unwrap(), value);
    }
}
#[test]
fn decimal_arithmetic_never_uses_a_binary_float() {
    let result = parse_decimal("0.1").unwrap() + parse_decimal("0.2").unwrap();
    assert_eq!(render_decimal(&result).unwrap(), "0.3");
    assert_eq!(
        render_decimal(&(parse_decimal("20").unwrap() + parse_decimal("273.15").unwrap())).unwrap(),
        "293.15"
    );
    assert_eq!(ExactDecimal::from_rational(result).unwrap().as_str(), "0.3");
}
#[test]
fn rendering_handles_sign_and_scale() {
    for (n, d, text) in [
        (1, 8, "0.125"),
        (-1, 40, "-0.025"),
        (123, 10, "12.3"),
        (0, 7, "0"),
        (5, 1, "5"),
    ] {
        assert_eq!(
            render_decimal(&BigRational::new(n.into(), d.into())).unwrap(),
            text
        );
    }
}
#[test]
fn nonterminating_output_is_refused_by_name() {
    for d in [3, 7, 11] {
        let error = render_decimal(&BigRational::new(1.into(), d.into())).unwrap_err();
        assert_eq!(error.reason, ErrorReason::NonterminatingRational);
    }
}
#[test]
fn integer_strings_exceed_machine_and_javascript_ranges() {
    let text = "900719925474099312345678901234567890";
    let integer = ExactInteger::parse(text).unwrap();
    assert_eq!(integer.as_str(), text);
    assert_eq!(
        integer.as_bigint(),
        &BigInt::parse_bytes(text.as_bytes(), 10).unwrap()
    );
    let json = serde_json::to_string(&integer).unwrap();
    assert_eq!(
        serde_json::from_str::<ExactInteger>(&json).unwrap(),
        integer
    );
}
#[test]
fn numeric_json_cannot_cross_exact_string_boundaries() {
    for input in ["0.1", "1", "1e3", "null"] {
        assert!(serde_json::from_str::<ExactDecimal>(input).is_err());
        assert!(serde_json::from_str::<ExactInteger>(input).is_err());
    }
}
#[test]
fn invalid_decimal_and_integer_lexemes_fail() {
    for text in [
        "", "+", "-", ".", "1.2.3", " 1", "1 ", "1e2", "NaN", "Inf", "١",
    ] {
        assert!(ExactDecimal::parse(text).is_err(), "{text}");
        assert!(ExactInteger::parse(text).is_err(), "{text}");
    }
}
#[test]
fn custom_bindings_are_explicit() {
    let mut bindings = TypeBindings::new();
    assert_eq!(
        require_binding("xml_id", &bindings).unwrap_err().reason,
        ErrorReason::MissingTypeBinding
    );
    bindings.insert(
        "xml_id".into(),
        TypeBinding {
            rust_type: "XmlId".into(),
            codec: Some("XmlIdCodec".into()),
        },
    );
    assert_eq!(
        require_binding("xml_id", &bindings).unwrap().rust_type,
        "XmlId"
    );
}
#[test]
fn numeric_facets_use_exact_comparison_and_value_digits() {
    let value = ExactDecimal::parse("1.2300").unwrap();
    let facets = BTreeMap::from([
        ("min_inclusive".into(), NeutralValue::String("1.23".into())),
        ("fraction_digits".into(), NeutralValue::Unsigned(2)),
        ("total_digits".into(), NeutralValue::Unsigned(3)),
    ]);
    validate_decimal_facets(&value, &facets).unwrap();
    assert_eq!(value.rational(), &parse_decimal("1.23").unwrap());
    let bad = BTreeMap::from([("max_exclusive".into(), NeutralValue::String("1.23".into()))]);
    assert_eq!(
        validate_decimal_facets(&value, &bad).unwrap_err().reason,
        ErrorReason::InvalidDocument
    );
    let unknown = BTreeMap::from([("pattern".into(), NeutralValue::String(".*".into()))]);
    assert_eq!(
        validate_decimal_facets(&value, &unknown)
            .unwrap_err()
            .reason,
        ErrorReason::UnsupportedType
    );
}

#[test]
fn shared_ruby_exact_value_vectors_match_without_rounding() {
    let vectors: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/exact-vectors.json")).unwrap();
    for vector in vectors["decimals"].as_array().unwrap() {
        let input = vector["input"].as_str().unwrap();
        let expected = vector["canonical"].as_str().unwrap();
        assert_eq!(
            render_decimal(&parse_decimal(input).unwrap()).unwrap(),
            expected,
            "{input}"
        );
        // Authored precision is retained independently of canonical numeric form.
        assert_eq!(ExactDecimal::parse(input).unwrap().as_str(), input);
    }
    for vector in vectors["rationals"].as_array().unwrap() {
        let numerator = vector["numerator"]
            .as_str()
            .unwrap()
            .parse::<BigInt>()
            .unwrap();
        let denominator = vector["denominator"]
            .as_str()
            .unwrap()
            .parse::<BigInt>()
            .unwrap();
        let value = BigRational::new(numerator, denominator);
        if let Some(expected) = vector["canonical"].as_str() {
            assert_eq!(render_decimal(&value).unwrap(), expected, "{value}");
        } else {
            assert_eq!(vector["refusal"], "nonterminating_rational");
            assert_eq!(
                render_decimal(&value).unwrap_err().reason,
                ErrorReason::NonterminatingRational
            );
        }
    }
}

#[test]
fn portable_float_matches_ruby_vectors_and_spelling_verdicts() {
    let vectors: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/float_wire_vectors.json")).unwrap();
    let encode = vectors["encode"].as_array().unwrap();
    assert_eq!(encode.len(), 37);
    for vector in encode {
        let bits = u64::from_str_radix(vector["bits"].as_str().unwrap(), 16).unwrap();
        let wire = vector["wire"].as_str().unwrap();
        assert_eq!(values::float_wire(f64::from_bits(bits)), wire);
        let parsed = values::PortableFloat::parse(wire).unwrap();
        assert_eq!(parsed.get().to_bits(), bits, "{wire}");
        assert_eq!(
            serde_json::to_string(&parsed).unwrap(),
            serde_json::to_string(wire).unwrap()
        );
    }
    let verdicts = vectors["canonical"].as_array().unwrap();
    assert_eq!(verdicts.len(), 21);
    for verdict in verdicts {
        let text = verdict["text"].as_str().unwrap();
        let expected = verdict["canonical"].as_bool().unwrap();
        assert_eq!(values::canonical_float(text), expected, "{text:?}");
        assert_eq!(
            serde_json::from_str::<values::PortableFloat>(&serde_json::to_string(text).unwrap())
                .is_ok(),
            expected,
            "{text:?}"
        );
    }
}

#[test]
fn portable_float_refuses_json_numbers_and_non_finite_values() {
    assert!(serde_json::from_str::<values::PortableFloat>("0.71").is_err());
    assert!(serde_json::from_str::<values::PortableFloat>("1").is_err());
    assert!(values::PortableFloat::new(f64::NAN).is_err());
    assert!(values::PortableFloat::new(f64::INFINITY).is_err());
    assert!(values::PortableFloat::new(f64::NEG_INFINITY).is_err());
    // Exponent thresholds: fixed for -4 < decimal point <= 15.
    assert_eq!(values::float_wire(1e-4), "0.0001");
    assert_eq!(values::float_wire(1e-5), "1.0e-5");
    assert_eq!(values::float_wire(9.99e14), "999000000000000.0");
    assert_eq!(values::float_wire(1e15), "1.0e15");
}

/// L7: one lexical rule, shared with the loader's default/facet checks.
#[test]
fn exact_lexical_rule_is_shared_by_values_and_the_loader() {
    for ok in [
        "0", "1", "-1", "+1", "1.5", "5.", ".5", "-.5", "+.5", "007.5",
    ] {
        assert!(is_exact_decimal(ok), "{ok}");
        assert!(ExactDecimal::parse(ok).is_ok(), "{ok}");
    }
    for bad in [
        "", ".", "-.", "+", "1e2", "1_0", "1.2.3", " 1", "--1", "1,5",
    ] {
        assert!(!is_exact_decimal(bad), "{bad}");
        assert!(ExactDecimal::parse(bad).is_err(), "{bad}");
    }
    for ok in ["0", "7", "-7", "+7", "007"] {
        assert!(is_exact_integer(ok), "{ok}");
        assert!(ExactInteger::parse(ok).is_ok(), "{ok}");
    }
    for bad in ["", "+", "-", "7.", ".7", "7.0", "1e2", "--7"] {
        assert!(!is_exact_integer(bad), "{bad}");
        assert!(ExactInteger::parse(bad).is_err(), "{bad}");
    }
}

/// L2: facet names are the snake_case contract names.
#[test]
fn decimal_facets_use_contract_snake_case_names() {
    let value = ExactDecimal::parse("1.23").unwrap();
    for (name, bound, ok) in [
        ("min_inclusive", NeutralValue::String("1.23".into()), true),
        ("min_exclusive", NeutralValue::String("1.23".into()), false),
        ("max_inclusive", NeutralValue::String("1.23".into()), true),
        ("max_exclusive", NeutralValue::String("1.24".into()), true),
        ("total_digits", NeutralValue::Unsigned(3), true),
        ("total_digits", NeutralValue::Unsigned(2), false),
        ("fraction_digits", NeutralValue::Unsigned(2), true),
        ("fraction_digits", NeutralValue::Unsigned(1), false),
    ] {
        let facets = BTreeMap::from([(name.to_string(), bound)]);
        assert_eq!(
            validate_decimal_facets(&value, &facets).is_ok(),
            ok,
            "{name}"
        );
    }
    for camel in [
        "minInclusive",
        "maxExclusive",
        "totalDigits",
        "fractionDigits",
    ] {
        let facets = BTreeMap::from([(camel.to_string(), NeutralValue::Unsigned(9))]);
        assert_eq!(
            validate_decimal_facets(&value, &facets).unwrap_err().reason,
            ErrorReason::UnsupportedType,
            "{camel}"
        );
    }
}

#[test]
fn float_wire_follows_rubys_fixed_notation_window() {
    // Ruby 3.4 Float#to_s, measured: fixed through decpt 15, and at decpt 16
    // only when the shortest digits are 17 long.
    for (value, text) in [
        (1e14, "100000000000000.0"),
        (1e15, "1.0e15"),
        (1234567890123456.0, "1.234567890123456e15"),
        (1151450203773890.8, "1151450203773890.8"),
        (1.2345678901234568e16, "1.2345678901234568e16"),
        (123456789012345.0, "123456789012345.0"),
    ] {
        assert_eq!(values::float_wire(value), text, "{value:e}");
        assert!(values::canonical_float(text), "{text}");
    }
}

#[test]
fn float_wire_matches_ruby_over_a_sweep_when_given_one() {
    // RUBY_FLOAT_SWEEP: lines of "<u64 bits> <Float#to_s>" produced by ruby.
    let Ok(path) = std::env::var("RUBY_FLOAT_SWEEP") else {
        return;
    };
    let mut checked = 0;
    for line in std::fs::read_to_string(path).unwrap().lines() {
        let (bits, ruby) = line.split_once(' ').unwrap();
        let value = f64::from_bits(bits.parse().unwrap());
        assert_eq!(values::float_wire(value), ruby, "bits {bits}");
        checked += 1;
    }
    assert!(checked > 0);
}

#[test]
fn huge_decimal_parses_in_linear_time() {
    let digits = format!("1{}.{}", "7".repeat(200_000), "3".repeat(200_000));
    let started = std::time::Instant::now();
    let value = ExactDecimal::parse(&digits).unwrap();
    assert_eq!(value.as_str(), digits);
    assert!(
        started.elapsed() < std::time::Duration::from_secs(1),
        "took {:?}",
        started.elapsed()
    );
    assert!(ExactDecimal::parse(&format!("{}x", "7".repeat(400_000))).is_err());
}

#[test]
fn float_wire_rounds_exact_quarter_ties_to_even_like_ruby() {
    assert_eq!(
        values::float_wire(1_714_220_873_188_463.0 + 0.25),
        "1714220873188463.2"
    );
    assert_eq!(
        values::float_wire(1_714_220_873_188_463.0 + 0.75),
        "1714220873188463.8"
    );
}

#[test]
fn float_wire_matches_the_ruby_golden_vectors() {
    // tests/fixtures/float_vectors.json is copied from the Ruby corpus
    // (spec/fixtures/lml_conformance/float_vectors.json): hex bits -> Float#to_s.
    let vectors: Vec<serde_json::Value> =
        serde_json::from_str(include_str!("fixtures/float_vectors.json")).unwrap();
    assert!(vectors.len() > 1000);
    for vector in vectors {
        let bits = u64::from_str_radix(vector["bits"].as_str().unwrap(), 16).unwrap();
        let wire = vector["wire"].as_str().unwrap();
        let value = f64::from_bits(bits);
        assert_eq!(values::float_wire(value), wire, "bits {bits:016x}");
        assert_eq!(values::parse_float_wire(wire).unwrap().to_bits(), bits);
    }
}

#[test]
fn ruby_calendar_scalars_canonicalize_like_ruby() {
    use contracts::BuiltinType as B;
    let cases: &[(B, &str, &str)] = &[
        (B::Date, "2024-01-01", "2024-01-01"),
        (B::Date, "2024-01-01T12:00:00Z", "2024-01-01T12:00:00+00:00"),
        (B::Date, "2019-12-02+08:00", "2019-12-02T00:00:00+08:00"),
        (B::Date, "2019-12-02-05:00", "2019-12-02T00:00:00-05:00"),
        (
            B::Date,
            "2024-01-01T12:00:00.123456Z",
            "2024-01-01T12:00:00.123456+00:00",
        ),
        (
            B::DateWithTimezone,
            "2024-01-01Z",
            "2024-01-01T00:00:00+00:00",
        ),
        (
            B::DateWithTimezone,
            "2024-01-01+08:00",
            "2024-01-01T00:00:00+08:00",
        ),
        (
            B::DateWithTimezone,
            "2024-01-01+24:00",
            "2024-01-01T00:00:00+24:00",
        ),
        (B::DateWithTimezone, "2024-01-01", "2024-01-01"),
        (
            B::DateWithTimezone,
            "2024-01-01+25:00",
            "2024-01-01T00:00:00+25:00",
        ),
        (
            B::DateTimeWithTimezone,
            "2024-01-01T12:00:00",
            "2024-01-01T12:00:00+00:00",
        ),
        (B::DateTime, "2024-01-01+08:00", "2024-01-01T08:00:00+00:00"),
        (
            B::Time,
            "2024-01-01T12:00:00+00:00",
            "2024-01-01T12:00:00+00:00",
        ),
        (B::Time, "2024-01-01T12:00:00-00:00", "2024-01-01T12:00:00Z"),
        (B::TimeWithoutDate, "2024-01-01T24:00:00", "00:00:00"),
        (
            B::DateTime,
            "2024-01-01T12:00:00Z",
            "2024-01-01T12:00:00+00:00",
        ),
        (
            B::DateTime,
            "2024-01-01T12:00:00",
            "2024-01-01T12:00:00+00:00",
        ),
        (B::DateTime, "2024-01-01", "2024-01-01T00:00:00+00:00"),
        (
            B::DateTime,
            "2024-01-01 12:00:00",
            "2024-01-01T12:00:00+00:00",
        ),
        (
            B::DateTime,
            "2018-04-15T10:30:00.500Z",
            "2018-04-15T10:30:00.500+00:00",
        ),
        (
            B::DateTime,
            "2018-04-15T10:30:00.1234Z",
            "2018-04-15T10:30:00.123400+00:00",
        ),
        (
            B::DateTime,
            "2018-04-15T10:30:00.1234567Z",
            "2018-04-15T10:30:00.123456+00:00",
        ),
        (
            B::DateTimeWithTimezone,
            "2024-01-01T12:00:00+08:00",
            "2024-01-01T12:00:00+08:00",
        ),
        (B::TimeWithoutDate, "07:00:00", "07:00:00"),
        (B::TimeWithoutDate, "12:34:56.789", "12:34:56"),
        (B::TimeWithoutDate, "12:34:56Z", "12:34:56"),
        (B::TimeWithoutDate, "12:00:60", "12:01:00"),
        (B::Time, "2024-01-01T12:00:00Z", "2024-01-01T12:00:00Z"),
        (
            B::Time,
            "2024-01-01T12:00:00.500Z",
            "2024-01-01T12:00:00.500000Z",
        ),
        (
            B::Time,
            "2024-01-01T12:00:00.500+08:00",
            "2024-01-01T12:00:00.500+08:00",
        ),
    ];
    for (builtin, input, expected) in cases {
        assert_eq!(
            values::lexical::canonical_builtin_text(builtin, input).unwrap(),
            *expected,
            "{builtin:?} {input}"
        );
    }
    let invalid: &[(B, &str)] = &[
        (B::Date, "2023-02-29"),
        (B::Date, "2024-13-01"),
        (B::DateTime, "not a date"),
        (B::TimeWithoutDate, "12:60:00"),
        (B::TimeWithoutDate, "12:00:61"),
    ];
    for (builtin, input) in invalid {
        assert!(
            values::lexical::canonical_builtin_text(builtin, input).is_err(),
            "{builtin:?} {input}"
        );
    }
}

#[test]
fn ruby_duration_g_day_and_list_scalars_match_ruby() {
    use contracts::BuiltinType as B;
    let valid: &[(B, &str)] = &[
        (B::Duration, "P1Y2M3DT4H5M6S"),
        (B::Duration, "PT0.5S"),
        (B::Duration, "P0D"),
        (B::DayTimeDuration, "P1DT2H"),
        (B::DayTimeDuration, "-P1DT2H"),
        (B::DayTimeDuration, "PT4H5M6.5S"),
        (B::YearMonthDuration, "P1Y6M"),
        (B::YearMonthDuration, "-P9M"),
        (B::GYear, "2026"),
        (B::GYear, "0942"),
        (B::GYear, "-2026"),
        (B::GYear, "2026Z"),
        (B::GYear, "2026+05:30"),
        (B::GYearMonth, "0942-01Z"),
        (B::GYearMonth, "-2026-11"),
        (B::GMonth, "--11"),
        (B::GMonth, "--11+05:30"),
        (B::GMonthDay, "--11-24"),
        (B::GMonthDay, "--02-30"),
        (B::GDay, "---24Z"),
        (B::IdRefs, "a1 b2"),
        (B::IdRefs, "a1  b2"),
        (B::IdRefs, "a1 b-c.d"),
        (B::NmTokens, "en-US de-DE"),
        (B::NmTokens, "a.b:c-d"),
    ];
    for (builtin, input) in valid {
        assert_eq!(
            values::lexical::canonical_builtin_text(builtin, input).unwrap(),
            *input,
            "{builtin:?} {input}"
        );
    }
    // Ruby's string-backed builtins cast and serialize any string verbatim;
    // their valid? predicates carry the pattern verdicts.
    let echoed: &[(B, &str)] = &[
        (B::Duration, "P"),
        (B::Duration, "PT"),
        (B::Duration, "P1.5D"),
        (B::DayTimeDuration, "P1Y"),
        (B::DayTimeDuration, "P1DT"),
        (B::YearMonthDuration, "P1D"),
        (B::YearMonthDuration, "P1Y2M3Y"),
        (B::GYear, "26"),
        (B::GYearMonth, "2026-13"),
        (B::GMonth, "--13"),
        (B::GMonth, "--00"),
        (B::GMonthDay, "--11-32"),
        (B::GDay, "---00"),
        (B::IdRefs, "1a"),
        (B::IdRefs, " a1"),
        (B::NmTokens, "a,b"),
        (B::NmTokens, ""),
    ];
    for (builtin, input) in echoed {
        assert_eq!(
            values::lexical::canonical_builtin_text(builtin, input).unwrap(),
            *input,
            "{builtin:?} {input}"
        );
    }
    assert!(!values::lexical::valid_day_time_duration("P1Y"));
    assert!(!values::lexical::valid_day_time_duration("P1DT"));
    assert!(values::lexical::valid_day_time_duration("P1DT2H"));
    assert!(!values::lexical::valid_year_month_duration("P1D"));
    assert!(values::lexical::valid_year_month_duration("P1Y6M"));
    assert!(!values::lexical::valid_g_year("26"));
    assert!(!values::lexical::valid_g_month("--13"));
    assert!(!values::lexical::valid_g_month_day("--11-32"));
    assert!(!values::lexical::valid_g_day("---00"));
    // Ruby IdRefs/NmTokens cast verbatim and declare no pattern facet; the
    // valid? predicates carry the XML Schema member rules.
    assert!(!values::lexical::valid_idrefs("1a"));
    assert!(!values::lexical::valid_idrefs(" a1"));
    assert!(!values::lexical::valid_nmtokens("a,b"));
    assert!(!values::lexical::valid_nmtokens(""));
}

#[test]
fn ruby_pattern_scalars_match_ruby() {
    use contracts::BuiltinType as B;
    let valid: &[(B, &str)] = &[
        (B::Token, "token_1"),
        (B::Token, "é1"),
        (B::Token, "_x"),
        (B::EmailAddress, "a@b"),
        (B::EmailAddress, "a@b@c"),
        (B::EmailAddress, "a b@c"),
        (B::IpV6Address, "2001:db8::1"),
        (B::IpV6Address, "fe80::1%eth0"),
        (B::IpV6Address, "::ffff:192.0.2.1"),
        (B::UriReference, "relative/path"),
        (B::Hostname, "two words"),
        (B::Uuid, "123e4567-e89b-52d3-a456-426614174000"),
        (B::Base64Binary, "SGVsbG8="),
        (B::HexBinary, "0aFF"),
    ];
    for (builtin, input) in valid {
        assert_eq!(
            values::lexical::canonical_builtin_text(builtin, input).unwrap(),
            *input,
            "{builtin:?} {input}"
        );
    }
    // Ruby's string-backed pattern types cast and serialize verbatim; the
    // pattern rejection lives in their valid? predicates and generated model
    // validation (matching Ruby's pattern facets).
    for (builtin, input) in [
        (B::EmailAddress, "@b"),
        (B::EmailAddress, "a@"),
        (B::IpV6Address, "xyz"),
        (B::UriReference, ""),
        (B::UriReference, " https://x"),
        (B::UriReference, " relative/path "),
        (B::Uuid, "123e4567-e89b-12d3-a456-426614174000"),
        (B::Base64Binary, "abc"),
        (B::HexBinary, "abc"),
        (B::Token, "1token"),
        (B::Token, "a b"),
        (B::Hostname, " host"),
        (B::Hostname, "a\nb"),
    ] {
        assert_eq!(
            values::lexical::canonical_builtin_text(&builtin, input).unwrap(),
            input,
            "{builtin:?} {input}"
        );
    }
    assert!(!values::lexical::valid_email_address("@b"));
    assert!(!values::lexical::valid_email_address("a@"));
    assert!(!values::lexical::valid_ipv6("xyz"));
    assert!(!values::lexical::valid_ipv6("fe80:1::2%eth0"));
    assert!(values::lexical::valid_ipv6("fe80:::1%eth0"));
    assert!(!values::lexical::valid_uri_reference(""));
    assert!(!values::lexical::valid_uri_reference(" https://x"));
    assert!(!values::lexical::valid_uri_reference(" relative/path "));
    assert!(!values::lexical::valid_uuid(
        "123e4567-e89b-12d3-a456-426614174000"
    ));
    assert!(!values::lexical::valid_base64("abc"));
    assert!(!values::lexical::valid_hex("abc"));
    assert!(!values::lexical::valid_token("1token"));
    assert!(!values::lexical::valid_token("a b"));
    assert!(!values::lexical::valid_hostname(" host"));
    assert!(!values::lexical::valid_hostname("a\nb"));
}

/// #117: Ruby `Uri.valid_uri?` (URI.parse with the RFC 3986 parser).
#[test]
fn ruby_uri_parser_acceptance_matches_valid_uri() {
    use values::lexical::valid_uri;
    for ok in [
        "https://example.com/path",
        "http://example.com",
        "ftp://ftp.example.com/file.txt",
        "file:///path/to/file.xml",
        "mailto:user@example.com",
        "https://example.com/path?param=value&other=123",
        "https://example.com/path#section",
        "https://example.com/path%20with%20spaces",
        "/relative/path",
        "urn:isbn:0451450523",
        "",
        "a:b",
        "//host/path",
        "///path",
        "http://[::1]:80/",
        "http://[v1.x]:80/",
        "http://user:pass@example.com:8080/path?query=value#fragment",
        "http:///path",
        "mailto:?subject=x",
        // Opaque URIs fold the query into the opaque part; non-opaque queries
        // accept a percent sign unless it is followed by two non-hex bytes.
        "urn:x?%!!",
        "foo:bar?%!!",
        "mailto:a@b?%!!",
        "a?%2g",
        "ftp:/x",
    ] {
        assert!(valid_uri(ok), "{ok:?}");
    }
    for bad in [
        "http://[invalid",
        "http://example.com/path with spaces",
        "http://exa\tmple.com",
        "a b",
        " no ",
        "a\nb",
        "http://example.com/<x>",
        "http://example.com/x|y",
        "http://example.com/%zz",
        "http://example.com/%2",
        "://x",
        "http://[v.x]/",
        "http://[V1.x]/",
        "http://[]/",
        "http://[1.2.3.4]/",
        "http://example.com:abc",
        "1http://x",
        "http://exämple.com",
        // Ruby's URI::MailTo raises InvalidComponentError for these; the Rust
        // predicate reports them as not valid.
        "mailto:",
        "mailto:x",
        "mailto://x",
        // URI::Generic#query= rejects %\H\H outside opaque URIs; URI::FTP and
        // URI::LDAP/URI::LDAPS reject opaque paths, and LDAP rejects fragments.
        "a?%gg",
        "a?%%!",
        "http://h?%!!",
        "ftp:x",
        "FTP:x",
        "ldap:x",
        "ldap://host/x#f",
        "ldap://host/x#",
        "ldaps:x",
    ] {
        assert!(!valid_uri(bad), "{bad:?}");
    }
}

/// #116: Ruby `Base64Binary.encode/decode` and `HexBinary.encode/decode`.
#[test]
fn binary_codec_helpers_match_ruby() {
    use values::binary::{base64_decode, base64_encode, hex_decode, hex_encode};
    assert_eq!(base64_encode(b"Hello"), "SGVsbG8=");
    assert_eq!(base64_encode(b""), "");
    assert_eq!(base64_encode(&[0x00, 0x01, 0xff]), "AAH/");
    assert_eq!(base64_decode("SGVsbG8=").unwrap(), b"Hello".to_vec());
    assert_eq!(base64_decode("").unwrap(), Vec::<u8>::new());
    assert_eq!(base64_decode("AB==").unwrap_err(), "invalid base64");
    assert_eq!(base64_decode("abc").unwrap_err(), "invalid base64");
    assert_eq!(base64_decode("SGVsbG8=\n").unwrap_err(), "invalid base64");

    assert_eq!(hex_encode(b"Hello"), "48656c6c6f");
    assert_eq!(hex_encode(&[0x00, 0x01, 0xff]), "0001ff");
    assert_eq!(hex_decode("48656C6C6F"), b"Hello".to_vec());
    assert_eq!(hex_decode("abc"), vec![0xab, 0xc0]);
    assert_eq!(hex_decode("zz"), vec![0x33]);
    assert_eq!(hex_decode("0x41"), vec![0x01, 0x41]);
}

/// #118: Ruby `QName` accessors (`prefix`, `local_name`, `from_parts`).
#[test]
fn qname_accessors_match_ruby() {
    use values::qname::QName;
    let qname = QName::parse("xs:string");
    assert_eq!(qname.prefix(), Some("xs"));
    assert_eq!(qname.local_name(), Some("string"));
    assert_eq!(qname.namespace_uri(), None);
    assert_eq!(qname.value(), Some("xs:string"));

    let multi = QName::parse("prefix:local:name");
    assert_eq!(multi.prefix(), Some("prefix"));
    assert_eq!(multi.local_name(), Some("local:name"));

    let unprefixed = QName::parse("elementName");
    assert_eq!(unprefixed.prefix(), None);
    assert_eq!(unprefixed.local_name(), Some("elementName"));

    let empty = QName::parse("");
    assert_eq!(empty.prefix(), None);
    assert_eq!(empty.local_name(), None);

    let parts = QName::from_parts("element", Some("ex"), Some("https://example.com"));
    assert_eq!(parts.prefix(), Some("ex"));
    assert_eq!(parts.local_name(), Some("element"));
    assert_eq!(parts.namespace_uri(), Some("https://example.com"));
    assert_eq!(parts.to_string(), "ex:element");
}

/// #122: identifier list tokenization matches Ruby's IDREF/NMTOKEN patterns,
/// including Ruby's ASCII `\s` separators and leading/trailing rejection.
#[test]
fn identifier_list_tokenization_matches_ruby() {
    use values::lexical::{tokenize_idrefs, tokenize_nmtokens, valid_idrefs, valid_nmtokens};
    for (text, members) in [
        ("a1 b2", vec!["a1", "b2"]),
        ("a1  b2", vec!["a1", "b2"]),
        ("a1\tb2\nc3", vec!["a1", "b2", "c3"]),
        ("a1\x0cb2\u{000b}c3", vec!["a1", "b2", "c3"]),
        ("a.b-c_d", vec!["a.b-c_d"]),
    ] {
        assert_eq!(tokenize_idrefs(text), Some(members.clone()), "{text}");
        assert!(valid_idrefs(text), "{text}");
    }
    for bad in ["", " a1", "a1 ", "1a", "a1,b2", "a1\u{00a0}b2"] {
        assert_eq!(tokenize_idrefs(bad), None, "{bad}");
        assert!(!valid_idrefs(bad), "{bad}");
    }
    for (text, members) in [
        ("en-US de-DE", vec!["en-US", "de-DE"]),
        ("a.b:c-d  x_1", vec!["a.b:c-d", "x_1"]),
        ("a\tb\nc", vec!["a", "b", "c"]),
    ] {
        assert_eq!(tokenize_nmtokens(text), Some(members.clone()), "{text}");
        assert!(valid_nmtokens(text), "{text}");
    }
    for bad in ["", " en-US", "en-US ", "a,b", "é", "a\u{00a0}b"] {
        assert_eq!(tokenize_nmtokens(bad), None, "{bad}");
        assert!(!valid_nmtokens(bad), "{bad}");
    }
}

/// #123/#124/#125: the Ruby-native coercion helpers match the pinned Ruby
/// baseline's cast/serialization behavior.
#[test]
fn ruby_native_cast_helpers_match_ruby() {
    use values::facets::{
        canonical_integer_text, decimal_f_spelling, ruby_bigdecimal_lexeme, ruby_bigdecimal_to_s,
        ruby_bigdecimal_toml_lexeme, ruby_boolean_value, ruby_decimal_value, ruby_float_to_s,
        ruby_hash_normalize, ruby_hash_value, ruby_integer_cast, ruby_integer_cast_result,
        ruby_integer_encode_text, ruby_integer_native, ruby_json_float, ruby_json_text_value,
        ruby_string_to_f, ruby_symbol_name, ruby_symbol_wire, ruby_to_s, ruby_valid_integer_domain,
    };
    // Ruby Type::Integer.cast
    assert_eq!(ruby_integer_cast("0123").as_deref(), Some("83"));
    assert_eq!(ruby_integer_cast("08").as_deref(), Some("8"));
    assert_eq!(ruby_integer_cast(" 123 ").as_deref(), Some("123"));
    assert_eq!(ruby_integer_cast("1_0").as_deref(), Some("10"));
    assert_eq!(ruby_integer_cast("123.45").as_deref(), Some("123"));
    assert_eq!(ruby_integer_cast("-1.9").as_deref(), Some("-1"));
    assert_eq!(ruby_integer_cast("1.23e2").as_deref(), Some("123"));
    assert_eq!(ruby_integer_cast("0x10"), None);
    assert_eq!(ruby_integer_cast("not an integer"), None);
    assert_eq!(
        ruby_integer_encode_text("900719925474099312345678901234567890").as_deref(),
        Some("900719925474099312345678901234567890")
    );
    assert_eq!(canonical_integer_text("-000").as_deref(), Some("0"));
    // Ruby Type::Float.cast / String#to_f
    assert_eq!(ruby_string_to_f("abc"), 0.0);
    assert_eq!(ruby_string_to_f(" 1.50 "), 1.5);
    assert_eq!(ruby_string_to_f("1.2e2x"), 120.0);
    assert_eq!(ruby_float_to_s(1e-5), "1.0e-05");
    assert_eq!(ruby_float_to_s(1e20), "1.0e+20");
    // Ruby Type::Decimal.cast / BigDecimal#to_s / to_s("F")
    assert_eq!(decimal_f_spelling("0.15e1").as_deref(), Some("1.5"));
    assert_eq!(decimal_f_spelling("1.2300").as_deref(), Some("1.23"));
    assert_eq!(decimal_f_spelling("0").as_deref(), Some("0.0"));
    assert_eq!(ruby_bigdecimal_to_s("123.45").as_deref(), Some("0.12345e3"));
    assert_eq!(
        ruby_decimal_value(&serde_json::json!(0.15)).as_deref(),
        Some("0.15")
    );
    assert_eq!(
        ruby_decimal_value(&serde_json::json!("0.12345e3")).as_deref(),
        Some("123.45")
    );
    // Ruby Type::Boolean.cast
    assert_eq!(ruby_boolean_value(&serde_json::json!("TRUE")), Ok(true));
    assert_eq!(ruby_boolean_value(&serde_json::json!("n")), Ok(false));
    assert_eq!(ruby_boolean_value(&serde_json::json!(1)), Ok(true));
    assert_eq!(ruby_boolean_value(&serde_json::json!(0)), Ok(false));
    assert!(ruby_boolean_value(&serde_json::json!("other")).is_err());
    // Ruby Type::Symbol cast/serialization
    assert_eq!(ruby_symbol_name(":test:").as_deref(), Some("test"));
    assert_eq!(ruby_symbol_name("plain").as_deref(), Some("plain"));
    assert_eq!(ruby_symbol_name(""), None);
    assert_eq!(ruby_symbol_wire("plain"), ":plain:");
    // Ruby Hostname/String object-to-string coercion (Ruby 4.0 inspect form)
    assert_eq!(ruby_to_s(&serde_json::json!(123)), "123");
    assert_eq!(ruby_to_s(&serde_json::json!(["a", 1])), "[\"a\", 1]");
    assert_eq!(ruby_to_s(&serde_json::json!({"a": 1})), "{\"a\" => 1}");
    // Ruby Hash.cast Array#to_h, and the JSON-text resolution of wrapped
    // Value subclasses (lutaml#1394).
    assert_eq!(
        ruby_hash_value(&serde_json::json!([["a", 1], ["b", 2]])),
        Some(serde_json::json!({"a": 1, "b": 2}))
    );
    assert_eq!(ruby_json_text_value("123"), Some(serde_json::json!(123)));
    assert_eq!(ruby_json_text_value("true"), Some(serde_json::json!(true)));
    assert_eq!(ruby_json_text_value("abc"), None);

    // #220: binary64 string casts, FloatDomainError, BigDecimal specials and
    // underscores, String#to_f separators, Ruby JSON fpconv windows and
    // text-node hash normalization.
    assert_eq!(
        ruby_integer_cast("9999999999999999999999999999999999999999").as_deref(),
        Some("10000000000000000303786028427003666890752")
    );
    assert_eq!(
        ruby_integer_cast("1e30").as_deref(),
        Some("1000000000000000019884624838656")
    );
    assert!(ruby_integer_cast_result("1e400")
        .unwrap_err()
        .contains("FloatDomainError"));
    assert_eq!(
        ruby_integer_native(&serde_json::json!("1.23e2")).unwrap(),
        Some("123".into())
    );
    assert_eq!(
        ruby_valid_integer_domain(&serde_json::json!("-0"), false),
        Ok(true)
    );
    assert!(ruby_valid_integer_domain(&serde_json::json!("1e400"), true)
        .unwrap_err()
        .contains("FloatDomainError"));
    assert_eq!(decimal_f_spelling("NaN").as_deref(), Some("NaN"));
    assert_eq!(decimal_f_spelling("+Infinity").as_deref(), Some("Infinity"));
    assert_eq!(
        decimal_f_spelling("-Infinity").as_deref(),
        Some("-Infinity")
    );
    assert_eq!(ruby_bigdecimal_to_s("NaN").as_deref(), Some("NaN"));
    // toml_rb BigDecimal lexeme classification and canonical spelling.
    assert_eq!(ruby_bigdecimal_lexeme("0.15e1").as_deref(), Some("0.15e1"));
    assert_eq!(ruby_bigdecimal_lexeme("0.15e+1").as_deref(), Some("0.15e1"));
    assert_eq!(ruby_bigdecimal_lexeme("-0.5e+0").as_deref(), Some("-0.5e0"));
    assert_eq!(
        ruby_bigdecimal_lexeme("0.1500e+2").as_deref(),
        Some("0.15e2")
    );
    assert_eq!(ruby_bigdecimal_lexeme("0.1e-2").as_deref(), Some("0.1e-2"));
    assert_eq!(ruby_bigdecimal_lexeme("-0.000e+1").as_deref(), Some("-0.0"));
    assert_eq!(ruby_bigdecimal_lexeme("1.0e+15"), None);
    assert_eq!(ruby_bigdecimal_lexeme("0.0001"), None);
    assert_eq!(ruby_bigdecimal_lexeme("0.0"), None);
    assert_eq!(ruby_bigdecimal_lexeme("0.15"), None);
    assert_eq!(
        ruby_bigdecimal_toml_lexeme("1.5").as_deref(),
        Some("0.15e1")
    );
    assert_eq!(
        ruby_bigdecimal_toml_lexeme("1.2300").as_deref(),
        Some("0.123e1")
    );
    assert_eq!(ruby_bigdecimal_toml_lexeme("NaN"), None);
    assert_eq!(ruby_bigdecimal_toml_lexeme("Infinity"), None);
    assert_eq!(ruby_bigdecimal_toml_lexeme("-Infinity"), None);
    assert_eq!(decimal_f_spelling("1_0.5").as_deref(), Some("10.5"));
    assert_eq!(decimal_f_spelling("1_0").as_deref(), Some("10.0"));
    assert_eq!(ruby_string_to_f("1_0.5"), 10.5);
    assert_eq!(ruby_string_to_f("1e1_0"), 1e10);
    assert_eq!(ruby_string_to_f("1e400"), f64::INFINITY);
    assert_eq!(ruby_json_float(1e-5), "0.00001");
    assert_eq!(ruby_json_float(1e20), "1e+20");
    assert_eq!(ruby_json_float(1e23), "1e+23");
    assert_eq!(
        ruby_hash_normalize(&serde_json::json!({"a": {"text": "hi"}, "b": 1})),
        serde_json::json!({"a": "hi", "b": 1})
    );
    assert_eq!(
        ruby_hash_normalize(&serde_json::json!({"text": "hi"})),
        serde_json::json!("hi")
    );
}

/// #123: Ruby Token uses Unicode General_Category Letter/Number, not Rust's
/// broader `char::is_alphabetic` (combining marks are excluded).
#[test]
fn token_pattern_uses_ruby_unicode_categories() {
    use values::lexical::valid_token;
    for ok in ["simple", "_private.v2-final", "label3", "é1", "\u{00e9}"] {
        assert!(valid_token(ok), "{ok}");
    }
    for bad in ["3rd", "with space", "", "e\u{0301}", "a\u{00a0}b"] {
        assert!(!valid_token(bad), "{bad}");
    }
}

/// #128: temporal ordered facets compare canonical instants across offsets.
#[test]
fn temporal_facet_helpers_compare_instants() {
    use values::facets::{temporal_compare, temporal_parse_ok};
    assert!(temporal_parse_ok("2020-01-01"));
    assert!(temporal_parse_ok("2020-01-01T01:00:00+01:00"));
    assert!(!temporal_parse_ok("2020-02-30"));
    assert_eq!(
        temporal_compare("2020-01-01T01:00:00+01:00", "2020-01-01T00:00:00+00:00"),
        Some(std::cmp::Ordering::Equal)
    );
    assert_eq!(
        temporal_compare("1999-12-31", "2000-01-01"),
        Some(std::cmp::Ordering::Less)
    );
}

/// #218: Ruby Date.parse/DateTime.parse/Time.parse grammar shared by the
/// executor and generated newtypes, recorded from the Ruby baseline.
#[test]
fn temporal_grammar_matches_the_recorded_ruby_forms() {
    use contracts::BuiltinType as B;
    let cases: &[(B, &str, &str)] = &[
        // Month names, ordinals, VMS and JIS era dates.
        (B::Date, "Jan 1, 2024", "2024-01-01"),
        (B::Date, "January 1, 2024", "2024-01-01"),
        (B::Date, "1 Jan 2024", "2024-01-01"),
        (B::Date, "1st Jan 2024", "2024-01-01"),
        (B::Date, "24th Jan 2024", "2024-01-24"),
        (B::Date, "02-Jan-2024", "2024-01-02"),
        (B::Date, "2024-Jan-02", "2024-01-02"),
        (B::Date, "Jan 2024", "2024-01-01"),
        (B::Date, "Sept 1, 2024", "2024-09-01"),
        (B::Date, "Mon, 01 Jan 2024 12:00:00 +0000", "2024-01-01"),
        (B::Date, "H30.1.2", "2018-01-02"),
        (B::Date, "30.1.2", "2030-01-02"),
        // Ordinal and ISO week dates, plus the 1582 Italy reform cutover.
        (B::Date, "2024-001", "2024-01-01"),
        (B::Date, "2024-366", "2024-12-31"),
        (B::Date, "2024-W01-1", "2024-01-01"),
        (B::Date, "2020-W53-7", "2021-01-03"),
        (B::Date, "1500-02-29", "1500-02-29"),
        (B::Date, "1582-10-04", "1582-10-04"),
        (B::Date, "1582-10-15", "1582-10-15"),
        (B::Date, "-0001-01-01", "-0001-01-01"),
        (B::Date, "0000-01-01", "0000-01-01"),
        (B::Date, "10000-01-01", "10000-01-01"),
        (
            B::Date,
            "99999999999999999999-01-01",
            "99999999999999999999-01-01",
        ),
        // Slash/dot forms and component heuristics.
        (B::Date, "01/02/2024", "2024-02-01"),
        (B::Date, "01.02.2024", "2024-02-01"),
        (B::Date, "2024/01/02", "2024-01-02"),
        (B::Date, "2024.01.02", "2024-01-02"),
        (B::Date, "01-02-2024", "2024-02-01"),
        // Date.cast timezone paths (raw offset preservation for bare dates).
        (B::Date, "2019-09-28Z", "2019-09-28T00:00:00+00:00"),
        (B::Date, "2019-12-02+08:00", "2019-12-02T00:00:00+08:00"),
        (B::Date, "2019-12-02-05:00", "2019-12-02T00:00:00-05:00"),
        (B::Date, "2024-01-01+24:00", "2024-01-01T00:00:00+24:00"),
        (B::Date, "2024-01-01+24:60", "2024-01-01T00:00:00+25:00"),
        (B::Date, "2024-01-01+99:99", "2024-01-01T00:00:00+100:39"),
        (B::Date, "2024-01-01-00:60", "2024-01-01T00:00:00-01:00"),
        (B::Date, "2024-01-01T12:00:00Z", "2024-01-01T12:00:00+00:00"),
        (B::Date, "2024-01-01T12:00:00z", "2024-01-01"),
        (B::Date, "2019-09-28+24:60", "2019-09-28T00:00:00+25:00"),
        // DateTime.parse zones, offsets, fractions and time quirks.
        (
            B::DateTime,
            "2024-01-01 12:00:00 UTC",
            "2024-01-01T12:00:00+00:00",
        ),
        (
            B::DateTime,
            "2024-01-01 12:00:00 EST",
            "2024-01-01T12:00:00-05:00",
        ),
        (
            B::DateTime,
            "2024-01-01 12:00:00 CET",
            "2024-01-01T12:00:00+01:00",
        ),
        (
            B::DateTime,
            "2024-01-01 12:00:00 CEST dst",
            "2024-01-01T12:00:00+03:00",
        ),
        (
            B::DateTime,
            "2024-01-01 12:00:00 Eastern Standard Time",
            "2024-01-01T12:00:00-05:00",
        ),
        (
            B::DateTime,
            "2024-01-01 12:00:00 NZST",
            "2024-01-01T12:00:00+12:00",
        ),
        (
            B::DateTime,
            "2024-01-01 12:00:00 +0800",
            "2024-01-01T12:00:00+08:00",
        ),
        (
            B::DateTime,
            "2024-01-01 12:00:00 +08",
            "2024-01-01T12:00:00+08:00",
        ),
        (
            B::DateTime,
            "2024-01-01 12:00:00 +08:30:15",
            "2024-01-01T12:00:00+08:30",
        ),
        (
            B::DateTime,
            "2024-01-01 12:00:00 gmt+08:00",
            "2024-01-01T12:00:00+08:00",
        ),
        (
            B::DateTime,
            "2024-01-01T12:00:00+05.5",
            "2024-01-01T12:00:00+05:30",
        ),
        (
            B::DateTime,
            "2024-01-01T12:00:00+05.33333333",
            "2024-01-01T12:00:00+05:19",
        ),
        (
            B::DateTime,
            "2024-01-01T12:00:00+24:00",
            "2024-01-01T12:00:00+00:00",
        ),
        (
            B::DateTime,
            "2024-01-01T12:00:00+23:59",
            "2024-01-01T12:00:00+23:59",
        ),
        (
            B::DateTime,
            "2024-01-01T12:00:00+2359",
            "2024-01-01T12:00:00+23:59",
        ),
        (
            B::DateTime,
            "2024-01-01T24:00:00Z",
            "2024-01-02T00:00:00+00:00",
        ),
        (
            B::DateTime,
            "2024-01-01T12:00:60Z",
            "2024-01-01T12:00:59+00:00",
        ),
        (
            B::DateTime,
            "2024-01-01 12:00 pm",
            "2024-01-01T12:00:00+00:00",
        ),
        (
            B::DateTime,
            "2024-01-01 12:00 AM",
            "2024-01-01T00:00:00+00:00",
        ),
        (
            B::DateTime,
            "2024-01-01T12:00:00.5+08:00",
            "2024-01-01T12:00:00.500+08:00",
        ),
        (B::DateTime, "20240101T120000Z", "2024-01-01T12:00:00+00:00"),
        (B::DateTime, "202401011200", "2024-01-01T12:00:00+00:00"),
        (B::DateTime, "2024-01-01+08:00", "2024-01-01T08:00:00+00:00"),
        // Time.parse offsets, UTC-vs-fixed rendering and lenient days.
        (B::Time, "2024-01-01 12:00:00 UTC", "2024-01-01T12:00:00Z"),
        (
            B::Time,
            "2024-01-01 12:00:00 GMT",
            "2024-01-01T12:00:00+00:00",
        ),
        (
            B::Time,
            "2024-01-01 12:00:00 CET",
            "2024-01-01T12:00:00+00:00",
        ),
        (
            B::Time,
            "2024-01-01 12:00:00 EST",
            "2024-01-01T12:00:00-05:00",
        ),
        (B::Time, "2024-01-01T12:00:00-00:00", "2024-01-01T12:00:00Z"),
        (
            B::Time,
            "2024-01-01T12:00:00+00:00",
            "2024-01-01T12:00:00+00:00",
        ),
        (B::Time, "2024-02-30", "2024-03-01T00:00:00+00:00"),
        (
            B::Time,
            "2024-01-01T25:00:00+08:00",
            "2024-01-02T01:00:00+08:00",
        ),
        (B::Time, "2024-01-01T24:00:00Z", "2024-01-02T00:00:00Z"),
        (B::Time, "2024-01-01T12:00:60Z", "2024-01-01T12:01:00Z"),
        (
            B::Time,
            "2024-01-01T12:00:00.500Z",
            "2024-01-01T12:00:00.500000Z",
        ),
        (
            B::Time,
            "2024-01-01T12:00:00.500+08:00",
            "2024-01-01T12:00:00.500+08:00",
        ),
        (
            B::Time,
            "2024-01-01 12:00:00 +08:30:15",
            "2024-01-01T12:00:00+08:30",
        ),
        // TimeWithoutDate keeps only the time-of-day.
        (B::TimeWithoutDate, "12:00:60", "12:01:00"),
        (B::TimeWithoutDate, "2024-01-01T24:00:00", "00:00:00"),
        (B::TimeWithoutDate, "2024-01-01T12:00:00+05:30", "12:00:00"),
        (B::TimeWithoutDate, "2024-01-32T00:00:00+08:00", "00:00:00"),
    ];
    for (builtin, input, expected) in cases {
        assert_eq!(
            values::lexical::canonical_builtin_text(builtin, input).unwrap(),
            *expected,
            "{builtin:?} {input}"
        );
    }
}

/// #218: invalid lexemes and Ruby cast-nil inputs are rejected by the Rust
/// contract, and host-date-dependent lexemes carry the named boundary.
#[test]
fn temporal_invalid_lexemes_and_host_boundaries_are_named() {
    use contracts::BuiltinType as B;
    for (builtin, input) in [
        (B::Date, "2023-02-29"),
        (B::Date, "2024-13-01"),
        (B::Date, "2024-04-31"),
        (B::Date, "2024-01-32"),
        (B::Date, "2024-02-30"),
        (B::Date, "1700-02-29"),
        (B::Date, "1582-10-05"),
        (B::Date, "1582-10-14"),
        (B::Date, "2024-W53-1"),
        (B::Date, "2024-000"),
        (B::Date, "2024-367"),
        (B::Date, "not a date"),
        (B::Date, "2024"),
        (B::Date, "2024年01月01日"),
        (B::DateTime, "2024-01-01T12:60:00Z"),
        (B::DateTime, "2024-01-01T12:00:61Z"),
        (B::DateTime, "2024-01-01T24:00:01Z"),
        (B::Time, "2024-01-01T25:00:00Z"),
        (B::Time, "2024-01-01T12:60:00Z"),
        (B::Time, "2024-01-01T12:00:61Z"),
        (B::Time, "2024-01-32"),
        (B::Time, "not a time"),
        (B::TimeWithoutDate, "24:00:00"),
        (B::TimeWithoutDate, "12:60:00"),
        (B::TimeWithoutDate, "12:00:61"),
        (B::TimeWithoutDate, "not a time"),
    ] {
        assert!(
            values::lexical::canonical_builtin_text(&builtin, input).is_err(),
            "{builtin:?} {input}"
        );
    }
    for (builtin, input) in [
        (B::Date, "Jan 1"),
        (B::Date, "W011"),
        (B::Date, "--11-24"),
        (B::Date, "---24"),
        (B::Date, "07:00:00Z"),
        (B::DateTime, "12:00"),
        (B::DateTime, "7:30"),
        (B::DateTime, "07:00:00"),
        (B::DateTime, "24:00:00"),
        (B::DateTime, "12:00:60"),
        (B::Time, "12:00"),
        (B::Time, "07:00:00"),
        (B::Time, "24:00:00"),
        (B::Time, "12:00:00+05:30"),
        (B::Time, "12:00:00Z"),
        (B::TimeWithoutDate, "PT2M30.5S"),
    ] {
        let error = match values::lexical::canonical_builtin_text(&builtin, input) {
            Err(error) => error,
            Ok(value) => panic!("{builtin:?} {input} must be a named boundary, got {value:?}"),
        };
        assert!(
            error.contains("host-date-dependent"),
            "{builtin:?} {input}: {error}"
        );
    }
    // Ruby Date._parse enforces a 128-character limit (ArgumentError -> nil).
    let long = format!("2024-01-01{}", " ".repeat(120));
    for builtin in [B::Date, B::DateTime, B::Time, B::TimeWithoutDate] {
        assert!(values::lexical::canonical_builtin_text(&builtin, &long).is_err());
    }
}

/// #218: Ruby cast outcomes distinguish nil, canonical text and host-date
/// boundaries (the generated codecs map nil to an omitted field).
#[test]
fn temporal_ruby_cast_outcomes_classify_nil_text_and_host_boundaries() {
    use contracts::BuiltinType as B;
    use values::lexical::{ruby_temporal_cast, RubyCast};
    assert_eq!(
        ruby_temporal_cast(&B::Date, "not a date"),
        Some(RubyCast::Nil)
    );
    assert_eq!(
        ruby_temporal_cast(&B::Date, "2024-01-01"),
        Some(RubyCast::Text("2024-01-01".into()))
    );
    assert!(matches!(
        ruby_temporal_cast(&B::Date, "Jan 1"),
        Some(RubyCast::HostDependent(_))
    ));
    assert_eq!(
        ruby_temporal_cast(&B::Time, "not a time"),
        Some(RubyCast::Nil)
    );
    assert_eq!(
        ruby_temporal_cast(&B::Time, "2024-01-01T12:00:00Z"),
        Some(RubyCast::Text("2024-01-01T12:00:00Z".into()))
    );
    assert!(matches!(
        ruby_temporal_cast(&B::Time, "12:00"),
        Some(RubyCast::HostDependent(_))
    ));
    assert_eq!(
        ruby_temporal_cast(&B::TimeWithoutDate, "12:00"),
        Some(RubyCast::Text("12:00:00".into()))
    );
    assert_eq!(ruby_temporal_cast(&B::Integer, "1"), None);
}

/// #218: Ruby Duration component readers and G* partial calendar accessors.
#[test]
fn duration_components_and_partial_values_match_ruby() {
    use values::lexical::{
        duration_components, partial_values, partial_zone_offset_minutes, DurationComponents,
    };
    assert_eq!(
        duration_components("P1Y2M3DT4H5M6.5S"),
        Some(DurationComponents {
            years: 1,
            months: 2,
            days: 3,
            hours: 4,
            minutes: 5,
            seconds: 6.5,
        })
    );
    assert_eq!(
        duration_components("PT1H"),
        Some(DurationComponents {
            years: 0,
            months: 0,
            days: 0,
            hours: 1,
            minutes: 0,
            seconds: 0.0,
        })
    );
    // Ruby Duration.new regex has no leading sign.
    assert_eq!(duration_components("-P1DT2H"), None);
    assert_eq!(duration_components("bogus"), None);
    assert_eq!(duration_components("P1.5D"), None);

    let (g_year, zone) = partial_values("g_year", "2026+05:30").unwrap();
    assert_eq!(
        (g_year.year, g_year.month, g_year.day),
        (Some(2026), None, None)
    );
    assert_eq!(zone, Some("+05:30"));
    assert_eq!(partial_zone_offset_minutes("+05:30"), Some(330));
    let (gym, _) = partial_values("g_year_month", "-2026-11").unwrap();
    assert_eq!((gym.year, gym.month), (Some(-2026), Some(11)));
    let (gm, _) = partial_values("g_month", "--11Z").unwrap();
    assert_eq!(
        (gm.month, partial_zone_offset_minutes("Z")),
        (Some(11), Some(0))
    );
    let (gmd, zone) = partial_values("g_month_day", "--11-24+25:00").unwrap();
    assert_eq!((gmd.month, gmd.day), (Some(11), Some(24)));
    assert_eq!(partial_zone_offset_minutes(zone.unwrap()), Some(1500));
    let (gd, _) = partial_values("g_day", "---24Z").unwrap();
    assert_eq!(gd.day, Some(24));
    assert!(partial_values("g_month", "--13").is_none());
}
