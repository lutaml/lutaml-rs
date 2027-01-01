#![cfg(all(feature = "generator", feature = "toml"))]

#[allow(dead_code)]
mod support;

use lutaml_rs::TypeBindings;

#[test]
fn generated_toml_round_trips_mapped_arrays_and_tables() {
    let bundle = serde_json::json!({
        "lml_bundle": 1, "roots": ["Book@default"], "value_types": {}, "capabilities": ["toml"],
        "models": {"Book@default": {
            "lml": 2, "model": "Book", "register": "default",
            "attributes": [
                {"name":"title","type":{"kind":"builtin","name":"string"},"required":false,"collection":false,"default":{"present":false},"initialize_empty":false},
                {"name":"tags","type":{"kind":"builtin","name":"string"},"required":false,"collection":{"min":0,"max":null},"default":{"present":false},"initialize_empty":false},
                {"name":"details","type":{"kind":"builtin","name":"hash"},"required":false,"collection":false,"default":{"present":false},"initialize_empty":false},
                {"name":"label","type":{"kind":"builtin","name":"string"},"required":false,"collection":false,"default":{"present":false},"initialize_empty":false},
                {"name":"whole","type":{"kind":"builtin","name":"integer"},"required":false,"collection":false,"default":{"present":false},"initialize_empty":false},
                {"name":"decimal","type":{"kind":"builtin","name":"decimal"},"required":false,"collection":false,"default":{"present":false},"initialize_empty":false},
                {"name":"ratio","type":{"kind":"builtin","name":"float"},"required":false,"collection":false,"default":{"present":false},"initialize_empty":false}
            ],
            "mappings": {"toml":{"rules":[
                {"key":["book-title","old-title"],"to":"title"},
                {"key":["tags"],"to":"tags"},
                {"key":["details"],"to":"details"},
                {"key":["a.b"],"to":"label"},
                {"key":["whole"],"to":"whole"},
                {"key":["decimal"],"to":"decimal"},
                {"key":["ratio"],"to":"ratio"}
            ]}}
        }}
    });
    support::run_consumer(
        "toml-mapped-consumer",
        &serde_json::to_vec(&bundle).unwrap(),
        &[],
        r##"
#[test]
fn round_trip() {
    use toml_codecs::*;
    let model = read_Book_toml("old-title = \"Rust\"\ntags = [\"a\", \"b\"]\n[details]\nprinted = true\n").unwrap();
    let output = write_Book_toml(&model).unwrap();
    assert!(output.contains("book-title = "), "{output:?}");
    assert!(!output.contains("old-title"));
    let streamed = write_Book_toml_to(&model, Vec::new()).unwrap();
    assert_eq!(String::from_utf8(streamed).unwrap(), output);
    assert_eq!(read_Book_toml(&output).unwrap(), model);
    let quoted = json_codecs::read_Book_json_ruby(
        r#"{"title":"Rust","label":"say \"hi\"\t\u0001","whole":"1000000000000000019884624838656","decimal":"1.5","ratio":1e-5}"#,
    ).unwrap();
    let output = write_Book_toml(&quoted).unwrap();
    assert_eq!(
        output,
        "\"a.b\" = \"say \\\"hi\\\"\\t\\u0001\"\nbook-title = \"Rust\"\ndecimal = 0.15e1\nratio = 1.0e-05\nwhole = 1000000000000000019884624838656\n"
    );
    let streamed = write_Book_toml_to(&quoted, Vec::new()).unwrap();
    assert_eq!(String::from_utf8(streamed).unwrap(), output);
    assert_eq!(json_codecs::write_Book_json(&model).unwrap(),
        r#"{"title":"Rust","tags":["a","b"],"details":{"printed":true}}"#);
    let error = read_Book_toml("book-title = 2026-12-14\n").unwrap_err();
    assert_eq!(error.format.as_deref(), Some("toml"));
    assert_eq!(error.reason, contracts::ErrorReason::InvalidDocument);
    let error = read_Book_toml("book-title = [").unwrap_err();
    assert_eq!(error.format.as_deref(), Some("toml"));
}
"##,
        "\"toml\"",
        &TypeBindings::new(),
    );
}

#[test]
fn generated_toml_reads_native_datetime_kinds_through_lexical_bindings() {
    use lutaml_rs::TypeBinding;
    use serde_json::json;

    let fields = [
        ("offset", "date_time_with_timezone"),
        ("local", "date_time"),
        ("date", "date"),
        ("time", "time_without_date"),
        ("label", "string"),
        ("details", "hash"),
        ("times", "time_without_date"),
    ];
    let attributes: Vec<_> = fields
        .iter()
        .map(|(field, builtin)| {
            json!({
                "name": field, "type": {"kind": "builtin", "name": builtin}, "required": false,
                "collection": if *field == "times" { json!({"min":0,"max":null}) } else { json!(false) },
                "default": {"present": false}, "initialize_empty": false
            })
        })
        .collect();
    let rules: Vec<_> = fields
        .iter()
        .map(|(field, _)| json!({"key":[field], "to":field}))
        .collect();
    let bundle = json!({
        "lml_bundle": 1, "roots": ["Clock@default"], "value_types": {}, "capabilities": ["toml"],
        "models": {"Clock@default": {
            "lml": 2, "model": "Clock", "register": "default",
            "attributes": attributes, "mappings": {"toml": {"rules":rules}}
        }}
    });
    let bindings = fields[..4]
        .iter()
        .map(|(field, builtin)| {
            (
                format!("builtin:{builtin}"),
                TypeBinding {
                    rust_type: "crate::lexical::Lexical".into(),
                    codec: Some(format!("xml:crate::lexical::{field}")),
                },
            )
        })
        .collect();
    support::run_consumer(
        "toml-datetime-consumer",
        &serde_json::to_vec(&bundle).unwrap(),
        &[],
        r###"
mod lexical {
    // A caller-owned value type that retains the spelling accepted by its
    // lexical codec, including fractional digits and the offset.
    #[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
    #[serde(transparent)]
    pub struct Lexical(String);

    fn read(text: &str, kind_matches: bool) -> Result<Option<Lexical>, &'static str> {
        if !kind_matches {
            return Err("wrong lexical shape for caller binding");
        }
        Ok(Some(Lexical(text.into())))
    }

    fn datetime(text: &str) -> Option<&str> {
        let (date, time) = text.split_once(['T', ' '])?;
        (date.len() == 10 && time.as_bytes().get(2) == Some(&b':')).then_some(time)
    }

    macro_rules! codec {
        ($name:ident, $accepts:expr) => {
            pub mod $name {
                pub fn parse(text: &str) -> Result<Option<super::Lexical>, &'static str> {
                    super::read(text, ($accepts)(text))
                }
            }
        }
    }
    codec!(offset, |text| super::datetime(text).is_some_and(|t| t.contains(['Z', '+', '-'])));
    codec!(local, |text| super::datetime(text).is_some_and(|t| !t.contains(['Z', '+', '-'])));
    codec!(date, |text: &str| text.len() == 10 && text.as_bytes()[4] == b'-');
    codec!(time, |text: &str| text.as_bytes().get(2) == Some(&b':'));
}

#[test]
fn round_trips_all_four_native_kinds_as_quoted_output() {
    use toml_codecs::*;
    for offset in ["1979-05-27T07:32:00.123456789-07:00",
                   "1979-05-27 07:32:00.123456789123+00:00",
                   "1979-05-27T07:32:00Z"] {
        let model = read_Clock_toml(&format!(
            "offset = {offset}\nlocal = 1979-05-27 07:32:00\ndate = 1979-05-27\ntime = 07:32:00.5\ntimes = [07:32:00.500, 12:34]\nlabel = \"1979-05-27\" # 07:32:00\n"
        )).unwrap();
        let wire = write_Clock_toml(&model).unwrap();
        for (key, text) in [("offset", offset), ("local", "1979-05-27 07:32:00"),
                            ("date", "1979-05-27"), ("time", "07:32:00.5"), ("label", "1979-05-27")] {
            assert!(wire.contains(&format!("{key} = '{text}'")) ||
                    wire.contains(&format!("{key} = \"{text}\"")), "{wire}");
        }
        let json = json_codecs::write_Clock_json(&model).unwrap();
        let data: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(data["times"], serde_json::json!(["07:32:00.500", "12:34"]));
        assert_eq!(read_Clock_toml(&wire).unwrap(), model);
    }
}

#[test]
fn rejects_native_values_without_a_matching_datetime_field() {
    use toml_codecs::*;
    for (input, field, kind, declared) in [
        ("local = 1979-05-27T07:32:00-07:00", "local", "offset datetime", "date_time"),
        ("local = 1979-05-27", "local", "local date", "date_time"),
        ("label = 1979-05-27", "label", "local date", "string"),
        ("details = { nested = [07:32:00.5] }", "details", "local time", "hash"),
        ("other = 1979-05-27", "other", "local date", "untyped"),
    ] {
        let error = read_Clock_toml(input).unwrap_err();
        assert_eq!(error.reason, contracts::ErrorReason::InvalidDocument);
        assert_eq!(error.format.as_deref(), Some("toml"));
        assert_eq!(error.attribute.as_deref(), Some(field));
        assert_eq!(error.detail.unwrap(), format!("{kind} does not match {declared}"));
    }
}
"###,
        "\"toml\"",
        &bindings,
    );
}

#[test]
fn generated_toml_sorts_declared_collection_by_string_key() {
    let bundle = serde_json::json!({
        "lml_bundle": 1, "roots": ["SortedItems@default"], "value_types": {}, "capabilities": ["toml"],
        "models": {
            "SortedItems@default": {
                "lml": 2, "model": "SortedItems", "register": "default",
                "attributes": [
                    {"name": "items", "type": {"kind": "model", "id": "SortItem@default"},
                     "collection": {"min": 0, "max": null,
                        "sort": {"by": "id", "direction": "desc", "ties": "input_order", "missing": "last"}}}
                ],
                "mappings": {"toml": {"rules": [{"key": ["items"], "to": "items"}]}}
            },
            "SortItem@default": {
                "lml": 2, "model": "SortItem", "register": "default",
                "attributes": [
                    {"name": "id", "type": {"kind": "builtin", "name": "string"}},
                    {"name": "name", "type": {"kind": "builtin", "name": "string"}}
                ],
                "mappings": {"toml": {"rules": [
                    {"key": ["id"], "to": "id"},
                    {"key": ["name"], "to": "name"}
                ]}}
            }
        }
    });
    support::run_consumer(
        "toml-sorting-consumer",
        &serde_json::to_vec(&bundle).unwrap(),
        &[],
        r##"
#[test]
fn sorts_ties_and_missing_last() {
    use toml_codecs::*;
    use models::*;
    let input = "[[items]]\nname = \"absent\"\n[[items]]\nid = \"1\"\nname = \"one\"\n[[items]]\nid = \"3\"\nname = \"first\"\n[[items]]\nid = \"3\"\nname = \"second\"\n";
    let model = read_SortedItems_toml(input).unwrap();
    let Presence::Value(items) = &model.items else { panic!("items") };
    let names: Vec<&str> = items.iter().map(|item| match &item.name {
        Presence::Value(name) => name.as_str(),
        _ => panic!("name"),
    }).collect();
    assert_eq!(names, ["first", "second", "one", "absent"]);
    let output = write_SortedItems_toml(&model).unwrap();
    let positions = ["first", "second", "one", "absent"].map(|name| output.find(name).unwrap());
    assert!(positions.windows(2).all(|w| w[0] < w[1]), "{output}");
    assert_eq!(read_SortedItems_toml(&output).unwrap(), model);
}
"##,
        "\"toml\"",
        &TypeBindings::new(),
    );
}

/// Generated TOML codec replay of the Ruby render-policy corpus
/// (`tests/fixtures/render_policy_parity/cases.json`): the same ParityRender
/// model's TOML mapping resolves to nil-omitting policies, so absent and nil
/// values render nothing and empty strings follow `render_empty: :as_empty`.
#[test]
fn generated_toml_codecs_match_ruby_render_policy_cases() {
    let bundle = include_str!("fixtures/render_policy_bundle.json");
    let cases = include_str!("fixtures/render_policy_parity/cases.json");
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let snapshot = lutaml_rs::lml::load(bundle.as_bytes(), lutaml_rs::InputFormat::Json).unwrap();
    let artifacts =
        lutaml_rs::artifacts::Artifacts::generate_with(&snapshot, &TypeBindings::new()).unwrap();
    let dir = root.join("target/toml-render-policy-consumer");
    let src = dir.join("src");
    std::fs::create_dir_all(&src).unwrap();
    for name in [
        "models.rs",
        "parg_bindings.rs",
        "json_codecs.rs",
        "toml_codecs.rs",
    ] {
        if let Some(contents) = artifacts.files.get(name) {
            std::fs::write(src.join(name), contents).unwrap();
        }
    }
    let tests = format!(
        r##"
const CASES: &str = {:?};
#[cfg(test)]
mod tests {{
    use super::CASES;
    use super::toml_codecs::*;
    use serde_json::Value;
    #[test]
    fn render_policy_cases_match_ruby() {{
        let cases: Value = serde_json::from_str(CASES).unwrap();
        for case in cases["cases"].as_array().unwrap() {{
            let id = case["id"].as_str().unwrap();
            let input = case["toml_input"].as_str().unwrap();
            let model = read_ParityRender_toml(input).unwrap_or_else(|e| panic!("{{id}}: {{e}}"));
            let out = write_ParityRender_toml(&model).unwrap();
            assert_eq!(out, case["toml"].as_str().unwrap(), "{{id}}: {{out:?}}");
            let json_model = super::json_codecs::read_ParityRender_json_ruby(case["input"].as_str().unwrap())
                .unwrap_or_else(|e| panic!("{{id}} json: {{e}}"));
            let out = write_ParityRender_toml(&json_model).unwrap();
            assert_eq!(out, case["toml"].as_str().unwrap(), "{{id}} json->toml: {{out:?}}");
        }}
    }}
}}
"##,
        cases
    );
    std::fs::write(
        src.join("lib.rs"),
        format!(
            "pub use lutaml_rs::{{contracts, json_options, values}};\npub mod models;\npub mod json_codecs;\npub mod toml_codecs;\n{tests}"
        ),
    )
    .unwrap();
    std::fs::write(
        dir.join("Cargo.toml"),
        format!(
            "[package]\nname=\"toml-render-policy-consumer\"\nversion=\"0.0.0\"\nedition=\"2021\"\n[workspace]\n[dependencies]\nlutaml-rs={{path={}, default-features=false, features=[\"toml\"]}}\nserde={{version=\"1.0\",features=[\"derive\"]}}\nserde_json={{version=\"1.0\",features=[\"arbitrary_precision\",\"preserve_order\"]}}\nnum-bigint=\"=0.4.6\"\nnum-rational=\"=0.4.2\"\nnum-traits=\"=0.2.19\"\nmoxml=\"=0.1.19\"\nleptris=\"=1.10.41\"\nyeptris=\"=0.6.132\"\nteptris=\"=0.4.13\"\n",
            serde_json::to_string(root.to_str().unwrap()).unwrap()
        ),
    )
    .unwrap();
    let output = std::process::Command::new(env!("CARGO"))
        .args(["test", "--offline", "--manifest-path"])
        .arg(dir.join("Cargo.toml"))
        .args(["--", "--nocapture", "--test-threads=1"])
        .env("CARGO_BUILD_JOBS", "1")
        .env("CARGO_TARGET_DIR", root.join("target/xml-consumer-build"))
        .output()
        .unwrap();
    let log = [output.stdout.as_slice(), output.stderr.as_slice()].concat();
    std::fs::write(dir.join("test-output.log"), &log).unwrap();
    assert!(
        output.status.success(),
        "toml render-policy consumer failed:\n{}",
        String::from_utf8_lossy(&log)
    );
}

fn wire_dump(wire: &str) -> String {
    lutaml_rs::toml_rt::dump(wire, "TomlParity@default").unwrap()
}

#[test]
fn toml_dump_matches_ruby_toml_rb_fixture() {
    // tests/fixtures/toml_parity/generate.rb records Ruby toml_rb 6.1.0
    // output for the same wire values: keys, strings, implicit parents,
    // table/AoT ordering, BigDecimal and arbitrary-precision integer lexemes,
    // Float#inspect floats and exact numbers in arrays/inline tables.
    let fixture: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/toml_parity/cases.json")).unwrap();
    assert_eq!(fixture["toml_rb_version"], "6.1.0");
    for case in fixture["cases"].as_array().unwrap() {
        let id = case["id"].as_str().unwrap();
        let wire = case["wire"].as_str().unwrap();
        let expected = case["expected"].as_str().unwrap();
        assert_eq!(wire_dump(wire), expected, "{id}");
        let streamed = lutaml_rs::toml_rt::dump_to(wire, id, Vec::new()).unwrap();
        assert_eq!(
            String::from_utf8(streamed).unwrap(),
            expected,
            "{id} streamed"
        );
    }
}

struct CountingSink {
    bytes: Vec<u8>,
    writes: usize,
}

impl std::io::Write for CountingSink {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.bytes.extend_from_slice(buf);
        self.writes += 1;
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[derive(Debug)]
struct FailingSink;

impl std::io::Write for FailingSink {
    fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
        Err(std::io::Error::other("disk full"))
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[test]
fn toml_dump_to_streams_with_writer_byte_parity() {
    let long_key_wire = format!("{{{:?}:1}}", "k".repeat(300));
    let shapes = [
        r##"{"title":"hi","count":3,"ratio":0.00001}"##,
        r##"{"label":"hi","extra":{},"items":{"a":{"path":{"name":"A"}}}}"##,
        r##"{"big":900719925474099312345678901234567890,"dec":0.15e1}"##,
        r##"{"a":{"x":1,"b":{"y":2}},"items":[{"x":1},{"x":2}],"t":{"q":1}}"##,
        long_key_wire.as_str(),
    ];
    for wire in shapes {
        let expected = lutaml_rs::toml_rt::dump(wire, "TomlParity@default").unwrap();
        let streamed = lutaml_rs::toml_rt::dump_to(wire, "TomlParity@default", Vec::new()).unwrap();
        assert_eq!(String::from_utf8(streamed).unwrap(), expected, "{wire}");
    }
    // A large flat document streams in chunks to the sink before finish.
    let mut wire = String::from("{");
    for index in 0..2000 {
        if index > 0 {
            wire.push(',');
        }
        wire.push_str(&format!(
            "\"key{index}\":\"value-{index}-padding-padding-padding\""
        ));
    }
    wire.push('}');
    let expected = lutaml_rs::toml_rt::dump(&wire, "TomlParity@default").unwrap();
    let sink = lutaml_rs::toml_rt::dump_to(
        &wire,
        "TomlParity@default",
        CountingSink {
            bytes: Vec::new(),
            writes: 0,
        },
    )
    .unwrap();
    assert_eq!(String::from_utf8(sink.bytes).unwrap(), expected);
    assert!(
        sink.writes > 1,
        "expected incremental sink writes, got {}",
        sink.writes
    );
    // Sink failures are reported as invalid-document output errors.
    let error =
        lutaml_rs::toml_rt::dump_to(r##"{"a":1}"##, "TomlParity@default", FailingSink).unwrap_err();
    assert_eq!(
        error.reason,
        lutaml_rs::contracts::ErrorReason::InvalidDocument
    );
    assert!(
        error.detail.as_deref().unwrap().contains("disk full"),
        "{error:?}"
    );
}
