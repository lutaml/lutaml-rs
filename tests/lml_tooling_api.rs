//! LML tooling parity tests: binding-neutral JSON tooling dispatch (include
//! manifests, schema generation, Ruby source generation) and the `lutaml-lml`
//! CLI commands (`verify`, `generate-ruby`) plus the Ruby-host `export` and
//! `import` boundaries.
#![cfg(feature = "generator")]

use lutaml_rs::lml::ruby_source::{generate_ruby, generate_ruby_sources};
use lutaml_rs::lml::tooling::tooling_json;
use lutaml_rs::lml::{parse_lml, LmlRuntime};
use lutaml_rs::value::Value;
use std::path::{Path, PathBuf};
use std::process::Command;

fn temp_dir(name: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!(
        "lutaml-rs-lml-tooling-{}-{}-{}",
        name,
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&path).unwrap();
    path
}

fn fixture(name: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/portable")
        .join(name);
    std::fs::read_to_string(path).unwrap()
}

#[test]
fn tooling_json_exposes_include_manifest_and_schemas() {
    let dir = temp_dir("include");
    let part = dir.join("part.lml");
    let main = dir.join("main.lml");
    std::fs::write(&part, "class Part {\n  attribute name, String\n}\n").unwrap();
    std::fs::write(&main, "include \"part.lml\"\n\nclass Root {\n  attribute part, Part\n  attribute count, Integer\n}\n").unwrap();

    let request = Value::object([
        ("command", Value::string("include_manifest")),
        ("source", Value::string(main.to_string_lossy().into_owned())),
        ("path", Value::Bool(true)),
    ]);
    let response = lutaml_rs::lml::tooling::tooling_command(&request).unwrap();
    let manifest = response.get("manifest").unwrap().as_array().unwrap();
    assert_eq!(manifest.len(), 2, "{manifest:?}");
    assert_eq!(
        manifest[0].get("sha256").unwrap(),
        &Value::string(lutaml_rs::lml::IncludeFile::digest(
            &std::fs::read(&main).unwrap()
        ))
    );
    assert!(manifest[0]
        .get("path")
        .unwrap()
        .as_str()
        .unwrap()
        .ends_with("main.lml"));
    assert!(manifest[1]
        .get("path")
        .unwrap()
        .as_str()
        .unwrap()
        .ends_with("part.lml"));

    // Inline source with an include resolves relative to the working dir; a
    // manifest of just the resolved include file is returned.
    let json = tooling_json(
        r#"{"command":"json_schema","source":"class Root {\n  attribute count, Integer\n}"}"#,
    )
    .unwrap();
    let value = Value::parse_json(&json).unwrap();
    let schema: serde_json::Value =
        serde_json::from_str(value.get("schema").unwrap().as_str().unwrap()).unwrap();
    assert_eq!(
        schema["$schema"],
        "https://json-schema.org/draft/2020-12/schema"
    );
    assert!(schema["$defs"]["Root"]["properties"]["count"].is_object());

    let yaml = tooling_json(
        r#"{"command":"yaml_schema","source":"class Root {\n  attribute name, String\n}","options":{"id":"urn:root","description":"Root doc","pretty":false}}"#,
    )
    .unwrap();
    let value = Value::parse_json(&yaml).unwrap();
    let yaml_schema = value.get("schema").unwrap().as_str().unwrap();
    assert!(yaml_schema.starts_with("%YAML 1.1"), "{yaml_schema}");
    assert!(yaml_schema.contains("urn:root"), "{yaml_schema}");
    assert!(yaml_schema.contains("Root doc"), "{yaml_schema}");

    let error = tooling_json(
        r#"{"command":"json_schema","source":"class Root {}","options":{"bogus":true}}"#,
    )
    .unwrap_err();
    assert!(
        error.to_string().contains("schema/unsupported_option"),
        "{error}"
    );

    let generated = tooling_json(
        r#"{"command":"generate_ruby","source":"lml \"1.0\"\nmodels M { class Widget { attribute name, String } }","namespace":"Demo::Models"}"#,
    )
    .unwrap();
    let value = Value::parse_json(&generated).unwrap();
    let files = value.get("files").unwrap().as_object().unwrap();
    assert!(files.contains_key("demo/models.rb"), "{files:?}");
    assert!(files.contains_key("demo/models/_lutaml_base.rb"));
    assert!(files.contains_key("demo/models/widget.rb"));

    assert!(tooling_json(r#"{"command":"nope"}"#).is_err());
    assert!(tooling_json("not json").is_err());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn ruby_source_generator_matches_the_ruby_layout_and_contracts() {
    let source = r#"
lml "1.0"

models Ceramics {
  namespace CeramicsNs {
    uri "http://example.com/ceramics"
    prefix "cer"
  }

  class Ceramic {
    attribute location, String
    attribute kiln, String { cardinality 0..1 }
  }
}

mapping xml Ceramic {
  element "ceramic"
  namespace CeramicsNs
  map_element "location" location
  map_attribute "kiln" kiln
}
"#;
    let documents = vec![parse_lml(source).unwrap()];
    let sources = generate_ruby_sources(&documents, "MyGem::Models").unwrap();
    assert!(sources.contains_key("my_gem/models.rb"));
    assert!(sources.contains_key("my_gem/models/_lutaml_base.rb"));
    assert!(sources.contains_key("my_gem/models/ceramic.rb"));
    let entry = &sources["my_gem/models.rb"];
    assert!(entry.contains("require_relative \"models/_lutaml_base\""));
    assert!(entry.contains("require_relative \"models/ceramic\""));
    let base = &sources["my_gem/models/_lutaml_base.rb"];
    assert!(base.contains("class CeramicsNs < Lutaml::Xml::Namespace"));
    assert!(base.contains("uri \"http://example.com/ceramics\""));
    assert!(base.contains("prefix_default \"cer\""));
    assert!(base.contains("class Ceramic < Lutaml::Model::Serializable"));
    let model = &sources["my_gem/models/ceramic.rb"];
    assert!(model.contains("module MyGem"));
    assert!(model.contains("module Models"));
    assert!(model.contains("class Ceramic < Lutaml::Model::Serializable"));
    assert!(
        model.contains("attribute :location, :string, default: nil"),
        "{model}"
    );
    assert!(
        model.contains("attribute :kiln, :string, default: nil"),
        "{model}"
    );
    assert!(model.contains("xml do |m|"), "{model}");
    assert!(model.contains("m.element \"ceramic\""), "{model}");
    assert!(model.contains("m.namespace CeramicsNs"), "{model}");
    assert!(
        model.contains("m.map_element \"location\", to: :location"),
        "{model}"
    );
    assert!(
        model.contains("m.map_attribute \"kiln\", to: :kiln"),
        "{model}"
    );

    // Enum values, inline value sets, package members and unknown types.
    let rich = r#"
lml "1.0"
package Ceramics {
  class CeramicTile {
    attribute dimensions { type float cardinality 2 }
    attribute firing_profile, FiringProfile
    attribute state, State { values { low, high } }
  }
  enum FiringProfile {
    value low
    value high {
      definition "High firing"
    }
  }
}
"#;
    let sources = generate_ruby(&rich, "Demo").unwrap();
    assert!(
        sources.contains_key("demo/ceramic_tile.rb"),
        "{:?}",
        sources.keys()
    );
    assert!(sources.contains_key("demo/firing_profile.rb"));
    assert!(sources.contains_key("demo/ceramic_tile_state_values.rb"));
    let tile = &sources["demo/ceramic_tile.rb"];
    assert!(
        tile.contains("attribute :dimensions, :float, collection: true"),
        "{tile}"
    );
    assert!(
        tile.contains("attribute :firing_profile, FiringProfile"),
        "{tile}"
    );
    assert!(
        tile.contains("attribute :state, CeramicTileStateValues"),
        "{tile}"
    );
    let firing = &sources["demo/firing_profile.rb"];
    assert!(firing.contains("values: [\"low\", \"high\"]"), "{firing}");
    assert!(firing.contains("default: \"low\""), "{firing}");
    assert!(firing.contains("\"High firing\""), "{firing}");

    // Namespace validation.
    assert!(generate_ruby("class A {}", "lowercase").is_err());
    assert!(generate_ruby("class A {}", "::").is_err());
    assert!(generate_ruby("class A {}", "Ok::Good").is_ok());
}

#[test]
fn lutaml_lml_cli_verify_and_generate_ruby_commands() {
    let binary = env!("CARGO_BIN_EXE_lutaml-lml");
    let dir = temp_dir("cli");

    // Help and unknown command.
    let help = Command::new(binary).arg("--help").output().unwrap();
    assert!(help.status.success());
    assert!(String::from_utf8_lossy(&help.stdout).contains("lutaml-lml COMMAND"));
    let unknown = Command::new(binary).arg("bogus").output().unwrap();
    assert!(!unknown.status.success());
    assert!(String::from_utf8_lossy(&unknown.stderr)
        .contains("expected export, verify, import or generate-ruby"));

    // verify passes a complete exporter-form bundle.
    let good = dir.join("good.json");
    std::fs::write(&good, fixture("ruby_marker_bundle.json")).unwrap();
    let verified = Command::new(binary)
        .arg("verify")
        .arg(&good)
        .output()
        .unwrap();
    assert!(
        verified.status.success(),
        "{}",
        String::from_utf8_lossy(&verified.stderr)
    );
    // verify refuses a sparse bundle that cannot re-derive.
    let sparse = dir.join("sparse.json");
    std::fs::write(&sparse, fixture("contract_bundle.json")).unwrap();
    let failed = Command::new(binary)
        .arg("verify")
        .arg(&sparse)
        .output()
        .unwrap();
    assert!(!failed.status.success());
    assert!(
        String::from_utf8_lossy(&failed.stderr).contains("does not re-derive"),
        "{}",
        String::from_utf8_lossy(&failed.stderr)
    );
    let missing = Command::new(binary)
        .arg("verify")
        .arg(dir.join("missing.json"))
        .output()
        .unwrap();
    assert!(!missing.status.success());

    // generate-ruby writes the entry point, base and model files.
    let source = dir.join("ini.lml");
    std::fs::write(
        &source,
        "lml \"1.0\"\n\nmodels Ini {\n  class IniFile {\n    attribute sections, Section { cardinality 0..n }\n    attribute comments, String { cardinality 0..n }\n  }\n  class Section {\n    attribute name, String\n  }\n}\n",
    )
    .unwrap();
    let out = dir.join("lib");
    let generated = Command::new(binary)
        .arg("generate-ruby")
        .arg(&source)
        .arg("--namespace")
        .arg("CliGen")
        .arg("-o")
        .arg(&out)
        .output()
        .unwrap();
    assert!(
        generated.status.success(),
        "{}",
        String::from_utf8_lossy(&generated.stderr)
    );
    assert!(out.join("cli_gen.rb").is_file());
    assert!(out.join("cli_gen/_lutaml_base.rb").is_file());
    let ini = std::fs::read_to_string(out.join("cli_gen/ini_file.rb")).unwrap();
    assert!(ini.contains("class IniFile < Lutaml::Model::Serializable"));
    assert!(
        ini.contains("attribute :sections, Section, collection: true"),
        "{ini}"
    );
    assert!(
        ini.contains("attribute :comments, :string, collection: true"),
        "{ini}"
    );
    assert!(out.join("cli_gen/section.rb").is_file());

    // Missing arguments and namespace errors fail with the Ruby-style message.
    let missing_namespace = Command::new(binary)
        .arg("generate-ruby")
        .arg(&source)
        .arg("-o")
        .arg(&out)
        .output()
        .unwrap();
    assert!(!missing_namespace.status.success());
    assert!(String::from_utf8_lossy(&missing_namespace.stderr).contains("--namespace"));
    let bad_namespace = Command::new(binary)
        .arg("generate-ruby")
        .arg(&source)
        .arg("--namespace")
        .arg("bad")
        .arg("-o")
        .arg(&out)
        .output()
        .unwrap();
    assert!(!bad_namespace.status.success());
    assert!(String::from_utf8_lossy(&bad_namespace.stderr).contains("namespace"));

    // export/import are explicit Ruby-host boundaries.
    for command in ["export", "import"] {
        let boundary = Command::new(binary)
            .arg(command)
            .arg("Whatever")
            .output()
            .unwrap();
        assert!(!boundary.status.success());
        assert!(
            String::from_utf8_lossy(&boundary.stderr).contains("Ruby-host-only boundary"),
            "{command}: {}",
            String::from_utf8_lossy(&boundary.stderr)
        );
    }

    // The include manifest matches LmlRuntime::include_manifest for file loads.
    let runtime = LmlRuntime::from_file(&source).unwrap();
    assert_eq!(runtime.include_manifest().len(), 1);
    assert!(runtime.include_manifest()[0].sha256.starts_with("sha256:"));
    let _ = std::fs::remove_dir_all(&dir);
}
