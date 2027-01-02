//! XML sequence positional-order validation: generated codecs raise Ruby's
//! `IncorrectSequenceError` / choice bound messages on hydrated XML.
//! The fixture bundle and expected outcomes come from the pinned Ruby
//! baseline (`tests/fixtures/sequence_parity/generate.rb`).
#![cfg(all(feature = "generator", feature = "xml"))]

use lutaml_rs::contracts::{ModelEmitter, TypeBindings, XmlCodecEmitter};
use lutaml_rs::generator::{model_names, RustEmitter};
use lutaml_rs::xml::RustXmlEmitter;
use serde_json::Value;
use std::io::Write;
use std::process::{Command, Stdio};

const BUNDLE: &str = include_str!("fixtures/sequence_parity/bundle.json");
const CASES: &str = include_str!("fixtures/sequence_parity/cases.json");

fn build_consumer() -> std::path::PathBuf {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let dir = root.join("target/sequence-parity-consumer");
    std::fs::create_dir_all(dir.join("src")).unwrap();
    let bundle: lutaml_rs::contracts::Bundle = serde_json::from_str(BUNDLE).unwrap();
    let models = RustEmitter
        .generate_models(&bundle, &TypeBindings::new())
        .unwrap();
    let codecs = RustXmlEmitter
        .generate_xml_codecs(&bundle, &TypeBindings::new())
        .unwrap();
    let names = model_names(&bundle).unwrap();
    let doc = &names["SequenceParity::Doc@default"];
    let choice = &names["SequenceParity::ChoiceDoc@default"];
    let main = format!(
        r#"
use sequence_consumer::{{contracts::*, xml_codecs}};
use serde_json::{{json, Value}};

fn result<T>(read: Result<T, Box<ContractError>>, write: impl FnOnce(&T) -> Result<String, Box<ContractError>>) -> Value {{
    match read {{
        Ok(model) => match write(&model) {{
            Ok(output) => json!({{"ok": output}}),
            Err(e) => json!({{"write_error": serde_json::to_value(&*e).unwrap()}}),
        }},
        Err(e) => json!({{"err": serde_json::to_value(&*e).unwrap()}}),
    }}
}}

fn main() {{
    let mut input = String::new();
    std::io::Read::read_to_string(&mut std::io::stdin(), &mut input).unwrap();
    let op: Value = serde_json::from_str(&input).unwrap();
    let xml = op["xml"].as_str().unwrap_or("");
    let model = op["model"].as_str().unwrap_or("");
    let out = match model {{
        "SequenceParity::Doc@default" => result(
            xml_codecs::read_{doc}_xml(xml.as_bytes()),
            xml_codecs::write_{doc}_xml,
        ),
        "SequenceParity::ChoiceDoc@default" => result(
            xml_codecs::read_{choice}_xml(xml.as_bytes()),
            xml_codecs::write_{choice}_xml,
        ),
        _ => json!({{"err": {{"reason": "invalid_document", "detail": "unknown model"}}}}),
    }};
    print!("{{out}}");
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
            "[package]\nname=\"sequence-consumer\"\nversion=\"0.0.0\"\nedition=\"2021\"\n[workspace]\n[dependencies]\nlutaml-rs={{path={}, default-features=false, features=[\"xml\"]}}\nserde={{version=\"1.0\",features=[\"derive\"]}}\nserde_json={{version=\"1.0\",features=[\"arbitrary_precision\"]}}\nnum-bigint=\"=0.4.6\"\nnum-rational=\"=0.4.2\"\nnum-traits=\"=0.2.19\"\nmoxml=\"=0.1.19\"\nleptris=\"=1.10.41\"\nyeptris=\"=0.6.132\"\nteptris=\"=0.4.12\"\n",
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
        "sequence consumer failed to compile:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    target.join("debug/sequence-consumer")
}

fn normalize(xml: &str) -> String {
    xml.chars().filter(|c| !c.is_whitespace()).collect()
}

#[test]
fn generated_xml_sequence_validation_matches_ruby_cases() {
    static BINARY: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
    let binary = BINARY.get_or_init(build_consumer);
    let cases: Value = serde_json::from_str(CASES).unwrap();
    let mut passed = 0;
    for case in cases["cases"].as_array().unwrap() {
        let id = case["id"].as_str().unwrap();
        let model = case["model"].as_str().unwrap();
        let op = serde_json::json!({"model": model, "xml": case["xml"].as_str().unwrap()});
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
            .write_all(op.to_string().as_bytes())
            .unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(
            output.status.success(),
            "{id}: consumer died: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let result: Value = serde_json::from_slice(&output.stdout).unwrap();
        if case["status"] == "ok" {
            assert!(
                result.get("err").is_none(),
                "{id}: expected read success, got {result}"
            );
            if case["check_output"] == true {
                let written = result["ok"]
                    .as_str()
                    .unwrap_or_else(|| panic!("{id}: expected output, got {result}"));
                assert_eq!(
                    normalize(written),
                    normalize(case["expected_output"].as_str().unwrap()),
                    "{id}: {written}"
                );
            }
        } else {
            let error = result
                .get("err")
                .unwrap_or_else(|| panic!("{id}: expected error, got {result}"));
            assert_eq!(error["reason"], "invalid_document", "{id}: {error}");
            let detail = error["detail"].as_str().unwrap_or("");
            assert!(
                detail.contains(case["error"].as_str().unwrap()),
                "{id}: expected {:?} in detail {detail:?}",
                case["error"]
            );
        }
        passed += 1;
    }
    assert_eq!(passed, 9);
}
