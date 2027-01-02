#![cfg(feature = "generator")]

use lutaml_rs::{generator::RustEmitter, lml, InputFormat, ModelEmitter, TypeBindings};
use std::{fs, path::PathBuf, process::Command};

struct Consumer(PathBuf);

impl Drop for Consumer {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn public_generator_compiles_fixture_models_with_serde() {
    let snapshot = lml::load(
        include_bytes!("fixtures/generator_bundle.json"),
        InputFormat::Json,
    )
    .unwrap();
    let sources = RustEmitter
        .generate_models(&snapshot.bundle().unwrap(), &TypeBindings::new())
        .unwrap();

    let consumer = Consumer(std::env::temp_dir().join(format!(
        "lutaml-generator-integration-{}",
        std::process::id()
    )));
    fs::create_dir(&consumer.0).unwrap();
    let src = consumer.0.join("src");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("models.rs"), &sources["models.rs"]).unwrap();
    let root = serde_json::to_string(env!("CARGO_MANIFEST_DIR")).unwrap();
    fs::write(
        consumer.0.join("Cargo.toml"),
        format!(
            r#"[package]
name = "generator-integration-consumer"
version = "0.0.0"
edition = "2021"
[dependencies]
lutaml-rs = {{ path = {root}, default-features = false, features = ["runtime"] }}
serde = {{ version = "1.0", features = ["derive"] }}
serde_json = {{ version = "1.0", features = ["arbitrary_precision"] }}
moxml = "=0.1.19"
leptris = "=1.10.41"
teptris = "=0.4.13"
yeptris = "=0.6.132"
"#
        ),
    )
    .unwrap();
    fs::write(
        src.join("main.rs"),
        r#"mod models;
use models::{Book, Presence};
fn main() {
    let wire = serde_json::json!({"title": "Portable LML"});
    let book: Book = serde_json::from_value(wire.clone()).unwrap();
    assert_eq!(book.title, Presence::Value("Portable LML".into()));
    book.validate().unwrap();
    assert_eq!(serde_json::to_value(&book).unwrap(), wire);
    let missing: Book = serde_json::from_str("{}").unwrap();
    assert!(missing.validate().is_err());
}
"#,
    )
    .unwrap();
    let result = Command::new(env!("CARGO"))
        .args(["run", "--offline", "--quiet"])
        .current_dir(&consumer.0)
        .env("CARGO_TARGET_DIR", consumer.0.join("target"))
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "generated consumer failed:\n{}\n{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
}
