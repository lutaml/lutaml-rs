//! XML union rows: generated XML codecs select the first conforming member
//! (scalar or model) and fall back to the widest model member, matching Ruby
//! `Type::Union` on XML hydration. The bundle and cases come from
//! `tests/fixtures/union_parity/generate.rb`.
#![cfg(all(feature = "generator", feature = "xml"))]

use lutaml_rs::contracts::{ModelEmitter, TypeBindings, XmlCodecEmitter};
use lutaml_rs::generator::{model_names, RustEmitter};
use lutaml_rs::xml::RustXmlEmitter;
use serde_json::Value;
use std::io::Write;
use std::process::{Command, Stdio};

const BUNDLE: &str = include_str!("fixtures/union_parity/bundle.json");
const CASES: &str = include_str!("fixtures/union_parity/cases.json");
const MODEL: &str = "UnionParity::Holder@default";

fn build_consumer() -> std::path::PathBuf {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let dir = root.join("target/union-parity-consumer");
    std::fs::create_dir_all(dir.join("src")).unwrap();
    let bundle: lutaml_rs::contracts::Bundle = serde_json::from_str(BUNDLE).unwrap();
    let models = RustEmitter
        .generate_models(&bundle, &TypeBindings::new())
        .unwrap();
    let codecs = RustXmlEmitter
        .generate_xml_codecs(&bundle, &TypeBindings::new())
        .unwrap();
    let names = model_names(&bundle).unwrap();
    let holder = &names[MODEL];
    let with_unit = &names["UnionParity::WithUnit@default"];
    let celsius = &names["UnionParity::Celsius@default"];
    let main = format!(
        r#"
use union_consumer::models::*;
use union_consumer::xml_codecs;
use serde_json::{{json, Value}};

fn enc_int(v: &ExactInteger) -> Value {{
    json!({{"kind": "integer", "value": v.as_str()}})
}}
fn enc_string(v: &String) -> Value {{
    json!({{"kind": "string", "value": v}})
}}
fn enc_float(v: &PortableFloat) -> Value {{
    json!({{"kind": "float", "value": v.to_wire()}})
}}
fn enc_with_unit(u: &{with_unit}) -> Value {{
    let mut fields = serde_json::Map::new();
    if let Presence::Value(n) = &u.number {{
        fields.insert("number".into(), enc_float(n));
    }}
    if let Presence::Value(s) = &u.unit {{
        fields.insert("unit".into(), enc_string(s));
    }}
    json!({{"kind": "model", "name": "WithUnit", "fields": Value::Object(fields)}})
}}
fn enc_celsius(c: &{celsius}) -> Value {{
    let mut fields = serde_json::Map::new();
    if let Presence::Value(v) = &c.celsius {{
        fields.insert("celsius".into(), enc_float(v));
    }}
    json!({{"kind": "model", "name": "Celsius", "fields": Value::Object(fields)}})
}}
fn enc_holder(m: &{holder}) -> Value {{
    let v = match &m.v {{
        Presence::Value({holder}_v_Union::Case0(v)) => enc_int(v),
        Presence::Value({holder}_v_Union::Case1(v)) => enc_with_unit(v),
        Presence::Value({holder}_v_Union::Case2(v)) => enc_celsius(v),
        Presence::Value({holder}_v_Union::Case3(v)) => enc_string(v),
        _ => Value::Null,
    }};
    let w = match &m.w {{
        Presence::Value({holder}_w_Union::Case0(v)) => enc_with_unit(v),
        Presence::Value({holder}_w_Union::Case1(v)) => enc_celsius(v),
        _ => Value::Null,
    }};
    let n = match &m.n {{
        Presence::Value({holder}_n_Union::Case0(v)) => enc_int(v),
        _ => Value::Null,
    }};
    let vs = match &m.vs {{
        Presence::Value(items) => Value::Array(items.iter().map(|item| match item {{
            {holder}_vs_Union::Case0(v) => enc_int(v),
            {holder}_vs_Union::Case1(v) => enc_string(v),
        }}).collect()),
        _ => json!([]),
    }};
    json!({{"v": v, "w": w, "n": n, "vs": vs}})
}}

fn main() {{
    let mut xml = String::new();
    std::io::Read::read_to_string(&mut std::io::stdin(), &mut xml).unwrap();
    match xml_codecs::read_{holder}_xml(xml.as_bytes()) {{
        Ok(m) => match xml_codecs::write_{holder}_xml(&m) {{
            Ok(output) => print!("{{}}", json!({{"ok": {{"semantic": enc_holder(&m), "output": output}}}})),
            Err(e) => print!("{{}}", json!({{"err": serde_json::to_value(&*e).unwrap()}})),
        }},
        Err(e) => print!("{{}}", json!({{"err": serde_json::to_value(&*e).unwrap()}})),
    }}
}}
"#
    );
    std::fs::write(dir.join("src/main.rs"), main).unwrap();
    std::fs::write(dir.join("src/models.rs"), &models["models.rs"]).unwrap();
    std::fs::write(dir.join("src/xml_codecs.rs"), &codecs["xml_codecs.rs"]).unwrap();
    std::fs::write(
        dir.join("src/lib.rs"),
        "pub mod contracts { pub use lutaml_rs::contracts::*; }\npub mod values { pub use lutaml_rs::values::*; }\npub mod xml_rt { pub use lutaml_rs::xml::*; }\npub mod models;\npub mod xml_codecs;\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("Cargo.toml"),
        format!(
            "[package]\nname=\"union-consumer\"\nversion=\"0.0.0\"\nedition=\"2021\"\n[workspace]\n[dependencies]\nlutaml-rs={{path={}, default-features=false, features=[\"xml\"]}}\nserde={{version=\"1.0\",features=[\"derive\"]}}\nserde_json={{version=\"1.0\",features=[\"arbitrary_precision\"]}}\nnum-bigint=\"=0.4.6\"\nnum-rational=\"=0.4.2\"\nnum-traits=\"=0.2.19\"\nmoxml=\"=0.1.19\"\nleptris=\"=1.10.41\"\nyeptris=\"=0.6.131\"\nteptris=\"=0.4.12\"\n",
            serde_json::to_string(root.to_str().unwrap()).unwrap()
        ),
    )
    .unwrap();
    let target = root.join("target/xml-consumer-build");
    let output = Command::new(env!("CARGO"))
        .args(["build", "--offline", "--manifest-path"])
        .arg(dir.join("Cargo.toml"))
        .env("CARGO_BUILD_JOBS", "1")
        .env("CARGO_TARGET_DIR", &target)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "union consumer failed to compile:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    target.join("debug/union-consumer")
}

fn normalize(xml: &str) -> String {
    xml.chars().filter(|c| !c.is_whitespace()).collect()
}

#[test]
fn generated_xml_union_rows_match_ruby_cases() {
    static BINARY: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
    let binary = BINARY.get_or_init(build_consumer);
    let cases: Value = serde_json::from_str(CASES).unwrap();
    let mut passed = 0;
    for case in cases["cases"].as_array().unwrap() {
        let id = case["id"].as_str().unwrap();
        let xml = case["xml"].as_str().unwrap();
        let mut child = Command::new(binary)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(xml.as_bytes())
            .unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(
            output.status.success(),
            "{id}: consumer died: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let result: Value = serde_json::from_slice(&output.stdout).unwrap();
        let ok = result["ok"]
            .as_object()
            .unwrap_or_else(|| panic!("{id}: expected ok, got {result}"));
        assert_eq!(ok["semantic"], case["semantic"], "{id}");
        if case["check_output"] == true {
            let written = ok["output"].as_str().unwrap();
            assert_eq!(
                normalize(written),
                case["output"].as_str().unwrap(),
                "{id}: {written}"
            );
        }
        passed += 1;
    }
    assert_eq!(passed, 15);
}
