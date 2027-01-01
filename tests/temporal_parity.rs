//! #218: generated temporal/duration value types expose the Ruby-compatible
//! accessor and predicate surface, map Ruby cast-nil to omitted fields, and
//! refuse host-date-dependent lexemes with a named error.
#![cfg(feature = "generator")]

#[allow(dead_code)]
mod support;

fn temporal_bundle() -> String {
    let fixture: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/temporal_scalars_corpus.json")).unwrap();
    let mut bundle = fixture["bundle"].clone();
    // The shared consumer harness has no direct yeptris dependency; the
    // temporal parity replay covers YAML over its dedicated consumer.
    if let Some(models) = bundle["models"].as_object_mut() {
        for model in models.values_mut() {
            if let Some(mappings) = model.get_mut("mappings").and_then(|v| v.as_object_mut()) {
                mappings.remove("yaml");
            }
        }
    }
    if let Some(capabilities) = bundle["capabilities"].as_array_mut() {
        capabilities.retain(|capability| capability.as_str() != Some("yaml"));
    }
    bundle.to_string()
}

fn consumer_features() -> String {
    let mut features = Vec::new();
    if cfg!(feature = "xml") {
        features.push("\"xml\"");
    }
    if cfg!(feature = "toml") {
        features.push("\"toml\"");
    }
    features.join(",")
}

#[test]
fn generated_temporal_newtypes_expose_ruby_accessors_and_nil_cast_policy() {
    let bundle = temporal_bundle();
    let features = consumer_features();
    support::run_consumer(
        "temporal-parity-consumer",
        bundle.as_bytes(),
        &[],
        r##"
#[cfg(test)]
mod temporal {
    use super::json_codecs::*;
    use super::models::*;

    #[test]
    fn duration_component_readers_and_predicates() {
        let dur = LutamlDuration::parse("P1Y2M3DT4H5M6.5S").unwrap();
        assert_eq!(dur.years(), Some(1));
        assert_eq!(dur.months(), Some(2));
        assert_eq!(dur.days(), Some(3));
        assert_eq!(dur.hours(), Some(4));
        assert_eq!(dur.minutes(), Some(5));
        assert_eq!(dur.seconds(), Some(6.5));
        let bad = LutamlDuration::parse("bogus").unwrap();
        assert_eq!(bad.years(), None);
        assert_eq!(bad.seconds(), None);
        let dtd = LutamlDayTimeDuration::parse("P1DT2H").unwrap();
        assert_eq!(dtd.days(), Some(1));
        assert_eq!(dtd.hours(), Some(2));
        assert_eq!(dtd.seconds(), Some(0.0));
        assert!(dtd.is_valid());
        assert!(LutamlDayTimeDuration::valid("P1DT2H"));
        assert!(!LutamlDayTimeDuration::valid("P1Y"));
        // Ruby's Duration.new reader regex has no leading sign.
        let negative = LutamlDayTimeDuration::parse("-P1DT2H").unwrap();
        assert_eq!(negative.days(), None);
        let ymd = LutamlYearMonthDuration::parse("P1Y6M").unwrap();
        assert_eq!(ymd.years(), Some(1));
        assert_eq!(ymd.months(), Some(6));
        assert!(ymd.is_valid());
        assert!(!LutamlYearMonthDuration::valid("P1D"));
    }

    #[test]
    fn gregorian_partial_calendar_accessors_and_predicates() {
        let gy = LutamlGYear::parse("2026+05:30").unwrap();
        assert_eq!(gy.year(), Some(2026));
        assert_eq!(gy.timezone(), Some("+05:30"));
        assert_eq!(gy.timezone_offset_minutes(), Some(330));
        assert!(gy.is_valid());
        assert!(LutamlGYear::valid("0942"));
        assert!(!LutamlGYear::valid("26"));
        let gym = LutamlGYearMonth::parse("-2026-11").unwrap();
        assert_eq!(gym.year(), Some(-2026));
        assert_eq!(gym.month(), Some(11));
        assert_eq!(gym.timezone(), None);
        let gm = LutamlGMonth::parse("--11Z").unwrap();
        assert_eq!(gm.month(), Some(11));
        assert_eq!(gm.timezone(), Some("Z"));
        assert_eq!(gm.timezone_offset_minutes(), Some(0));
        let gmd = LutamlGMonthDay::parse("--11-24+25:00").unwrap();
        assert_eq!(gmd.month(), Some(11));
        assert_eq!(gmd.day(), Some(24));
        assert_eq!(gmd.timezone_offset_minutes(), Some(1500));
        let gd = LutamlGDay::parse("---24Z").unwrap();
        assert_eq!(gd.day(), Some(24));
        // Invalid lexemes still parse verbatim (Ruby cast), and the predicate rejects them.
        let invalid = LutamlGMonth::parse("--13").unwrap();
        assert_eq!(invalid.month(), None);
        assert!(!invalid.is_valid());
    }

    #[test]
    fn ruby_cast_nil_omits_fields_and_host_dates_are_named_rejections() {
        let model = read_LutamlTemporalParity_Temporal_json_ruby(
            r#"{"date":"2019-12-02+08:00","date_time":"2024-01-01T12:00:00Z","time":"2024-01-01T12:00:00Z","time_without_date":"12:34:56","date_with_timezone":"2019-09-28Z","date_time_with_timezone":"2024-01-01T12:00:00+08:00"}"#,
        )
        .unwrap();
        let Presence::Value(date) = &model.date else { panic!("date") };
        assert_eq!(date.as_str(), "2019-12-02T00:00:00+08:00");
        let Presence::Value(date_time) = &model.date_time else { panic!("date_time") };
        assert_eq!(date_time.as_str(), "2024-01-01T12:00:00+00:00");
        let Presence::Value(time) = &model.time else { panic!("time") };
        assert_eq!(time.as_str(), "2024-01-01T12:00:00Z");
        let Presence::Value(twd) = &model.time_without_date else { panic!("time_without_date") };
        assert_eq!(twd.as_str(), "12:34:56");
        let Presence::Value(dwt) = &model.date_with_timezone else { panic!("date_with_timezone") };
        assert_eq!(dwt.as_str(), "2019-09-28T00:00:00+00:00");
        let Presence::Value(dtwt) = &model.date_time_with_timezone else { panic!("date_time_with_timezone") };
        assert_eq!(dtwt.as_str(), "2024-01-01T12:00:00+08:00");

        // Ruby cast nil omits the field on the ruby-native wire profile.
        let omitted = read_LutamlTemporalParity_Temporal_json_ruby(
            r#"{"date":"not a date","date_with_timezone":"2023-02-29Z","date_time":"not a date","date_time_with_timezone":"not a date","time":"not a time","time_without_date":"24:00:00"}"#,
        )
        .unwrap();
        assert_eq!(
            write_LutamlTemporalParity_Temporal_json_ruby(&omitted).unwrap(),
            "{}"
        );

        // Host-date-dependent lexemes are refused with the named detail.
        let error = read_LutamlTemporalParity_Temporal_json_ruby(r#"{"date":"Jan 1"}"#)
            .expect_err("host-date-dependent date must be refused");
        assert!(
            error
                .detail
                .as_deref()
                .is_some_and(|detail| detail.contains("host-date-dependent")),
            "{error:?}"
        );
        let error = read_LutamlTemporalParity_Temporal_json_ruby(r#"{"time":"12:00"}"#)
            .expect_err("time-only input must be refused");
        assert!(
            error
                .detail
                .as_deref()
                .is_some_and(|detail| detail.contains("host-date-dependent")),
            "{error:?}"
        );
        // JSON integers reach Ruby Time.cast as Integer, which also fills the host date.
        let error = read_LutamlTemporalParity_Temporal_json_ruby(r#"{"time":12}"#)
            .expect_err("integer Time input must be refused");
        assert!(
            error
                .detail
                .as_deref()
                .is_some_and(|detail| detail.contains("host-date-dependent")),
            "{error:?}"
        );
    }

    #[test]
    fn predicates_dispatch_from_ruby_valid_patterns() {
        assert!(LutamlDateWithTimezone::valid("2019-09-28Z"));
        assert!(!LutamlDateWithTimezone::valid("2019-09-28"));
        assert!(LutamlDateWithTimezone::parse("2019-09-28Z").unwrap().is_valid());
        assert!(LutamlDateTimeWithTimezone::valid("2024-01-01T12:00:00+08:00"));
        assert!(!LutamlDateTimeWithTimezone::valid("2024-01-01T12:00:00"));
        assert!(LutamlDateTimeWithTimezone::parse("2024-01-01T12:00:00")
            .unwrap()
            .is_valid());
    }
}
"##,
        &features,
        &Default::default(),
    );
}
