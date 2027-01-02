#![cfg(feature = "generator")]

#[path = "support/parity.rs"]
mod parity;
#[cfg(feature = "xml")]
#[path = "support/parity_builtins.rs"]
mod parity_builtins;
#[cfg(feature = "xml")]
#[path = "support/parity_collections.rs"]
mod parity_collections;
#[cfg(feature = "xml")]
#[path = "support/parity_rdf.rs"]
mod parity_rdf;
#[cfg(feature = "xml")]
#[path = "support/parity_validation.rs"]
mod parity_validation;
#[cfg(feature = "xml")]
#[path = "support/parity_when_attribute.rs"]
mod parity_when_attribute;
#[cfg(feature = "xml")]
#[path = "support/parity_xml.rs"]
mod parity_xml;
#[cfg(feature = "xml")]
#[allow(dead_code)]
mod support;

use parity::*;
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).to_path_buf()
}
fn fixtures() -> PathBuf {
    root().join("tests/fixtures/lutaml_corpus")
}
fn source() -> Value {
    serde_json::from_str(include_str!("fixtures/lutaml_corpus/source.json")).unwrap()
}
fn feature_inventory() -> Value {
    inventory(include_bytes!("../docs/parity/inventory.yaml")).unwrap()
}
fn packages() -> Vec<Package> {
    let source = source();
    ["core", "preservation", "parity"]
        .iter()
        .map(|name| {
            load_package(
                &fixtures(),
                name,
                source["manifests"][name].as_str().unwrap(),
                &feature_inventory(),
            )
            .unwrap()
        })
        .collect()
}

fn unexecuted_case_detail(case: &Value) -> String {
    match case["format"].as_str().unwrap() {
        "json" | "xml" => "required case was not executed".to_owned(),
        "yaml" | "yamls" if cfg!(feature = "yaml") => {
            "required YAML case was not executed".to_owned()
        }
        "yaml" | "yamls" => {
            "generated YAML codec requires the `yaml` feature; required case was not executed"
                .to_owned()
        }
        "yamlld" if cfg!(feature = "yaml") => "required YAML-LD case was not executed".to_owned(),
        "yamlld" => {
            "generated YAML-LD codec requires the `yaml` feature; required case was not executed"
                .to_owned()
        }
        "jsonld" | "turtle" => "required RDF case was not executed".to_owned(),
        format => {
            format!("no generated Rust {format} codec; required case was not executed")
        }
    }
}

#[test]
#[cfg(not(feature = "yaml"))]
fn sample_yaml_cases_report_the_missing_yaml_feature() {
    let package = &packages()[2];
    for id in ["sample-yaml", "sample-defaults"] {
        let case = package.index["cases"]
            .as_array()
            .unwrap()
            .iter()
            .find(|case| case["id"] == id)
            .unwrap();
        let row = case_result(package, case, None, Some(&unexecuted_case_detail(case)));
        assert_eq!(row["status"], "failed", "{id}");
        assert_eq!(row["executed"], false, "{id}");
        assert!(
            row["detail"]
                .as_str()
                .unwrap()
                .contains("requires the `yaml` feature"),
            "{id}: {}",
            row["detail"]
        );
    }
}

#[test]
fn unfinished_types_and_facets_link_to_tagged_follow_up_cards() {
    let inventory = feature_inventory();
    let docs = root().join("docs/parity");
    for row in inventory["features"].as_array().unwrap() {
        let id = row["id"].as_str().unwrap();
        if !(id.starts_with("type.") || id.starts_with("restriction."))
            || !matches!(row["status"].as_str(), Some("partial" | "missing"))
        {
            continue;
        }
        let task = row["open_task"].as_str().unwrap();
        let anchor = task
            .strip_prefix("builtin-follow-ups.adoc#")
            .unwrap_or_else(|| panic!("{id} needs a dedicated follow-up card, found {task}"));
        let cards = fs::read_to_string(docs.join("builtin-follow-ups.adoc")).unwrap();
        let marker = format!("[[{anchor}]]");
        let card = cards
            .split_once(&marker)
            .unwrap_or_else(|| panic!("{id} links to missing card {anchor}"))
            .1
            .split("[[")
            .next()
            .unwrap();
        assert!(
            card.lines().any(|line| line == "Status:: Open"),
            "{id}: {anchor} must be open"
        );
        assert!(
            card.lines()
                .find_map(|line| line.strip_prefix("Feature IDs:: "))
                .is_some_and(|tags| tags.split(", ").any(|tag| tag == id)),
            "{id} is missing from the feature IDs on {anchor}"
        );
    }
}

#[test]
fn executable_and_declarative_transforms_keep_named_contract_rejections() {
    use lutaml_rs::{lml, ErrorReason, InputFormat};

    let package = &packages()[1];
    let id = "LmlPreservation::States@default";
    for (key, declaration) in [
        ("transform", json!({"proc": "->(value) { value.strip }"})),
        ("transform", json!({"import": "strip"})),
        ("with", json!({"from": {"nil": "omitted"}})),
    ] {
        let mut schema = package.schema.clone();
        schema["models"][id]["mappings"]["json"]["rules"][0][key] = declaration;
        let bytes = serde_json::to_vec(&schema).unwrap();
        let Err(error) = lml::load(&bytes, InputFormat::Json) else {
            panic!("{key} unexpectedly accepted");
        };
        assert_eq!(error.reason, ErrorReason::UnsupportedMapping);
        assert!(error
            .location
            .ends_with(&format!("/mappings/json/rules/0/{key}")));
    }
}

#[test]
fn manifests_pin_every_byte_before_replay() {
    assert!(packages()
        .iter()
        .all(|p| !p.schema["models"].as_object().unwrap().is_empty()));
    assert_eq!(
        packages()
            .iter()
            .map(|p| p.index["cases"].as_array().unwrap().len())
            .sum::<usize>(),
        41
    );
    let files: BTreeMap<String, Vec<u8>> =
        ["manifest.json", "index.json", "schema.json", "schema.yaml"]
            .iter()
            .map(|p| {
                (
                    (*p).into(),
                    fs::read(fixtures().join("core").join(p)).unwrap(),
                )
            })
            .collect();
    let pin = source()["manifests"]["core"].as_str().unwrap().to_owned();
    for path in files.keys() {
        let mut corrupt = files.clone();
        corrupt.get_mut(path).unwrap().push(b' ');
        assert!(
            verify_files(&corrupt, &pin).is_err(),
            "accepted edited {path}"
        );
        let mut missing = files.clone();
        missing.remove(path);
        assert!(
            verify_files(&missing, &pin).is_err(),
            "accepted missing {path}"
        );
    }
    for path in ["../schema.json", "index.json"] {
        let mut forged = files.clone();
        let mut manifest: Value = serde_json::from_slice(&forged["manifest.json"]).unwrap();
        manifest["files"][1]["path"] = json!(path);
        let bytes = serde_json::to_vec(&manifest).unwrap();
        let pin = lutaml_rs::artifacts::digest(&bytes);
        forged.insert("manifest.json".into(), bytes);
        assert!(verify_files(&forged, &pin).is_err());
    }
}

#[cfg(feature = "xml")]
#[test]
fn declarative_sorting_is_reported_separately_from_host_only_collections() {
    let case = parity_collections::unsupported_sorting(&packages()[1]);
    let report = report(&feature_inventory(), vec![case], vec![], json!({}));
    let feature = |id: &str| {
        report["features"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["id"] == id)
            .unwrap()
    };
    assert_eq!(feature("collections.sorting")["status"], "failed");
    assert_eq!(feature("custom-collections")["status"], "ruby-host-only");
}

#[test]
fn missing_required_cases_and_unknown_tags_are_rejected() {
    let all = packages();
    let core = &all[0];
    let mut index = core.index.clone();
    let checksum = index["cases"][0]["lml_checksum"]
        .as_str()
        .unwrap()
        .to_owned();
    index["cases"].as_array_mut().unwrap().pop();
    assert!(
        validate_index("core", &mut index, &feature_inventory(), &checksum)
            .unwrap_err()
            .contains("missing required case")
    );
    let mut index = core.index.clone();
    let duplicate = index["cases"][0].clone();
    index["cases"].as_array_mut().unwrap().push(duplicate);
    assert!(
        validate_index("core", &mut index, &feature_inventory(), &checksum)
            .unwrap_err()
            .contains("duplicate")
    );
    let mut index = all[2].index.clone();
    let checksum = index["cases"][0]["lml_checksum"]
        .as_str()
        .unwrap()
        .to_owned();
    index["cases"][0]["feature_ids"] = json!(["format.json", "invented"]);
    assert!(
        validate_index("parity", &mut index, &feature_inventory(), &checksum)
            .unwrap_err()
            .contains("feature tags")
    );
    let mut index = all[2].index.clone();
    index["cases"][0]
        .as_object_mut()
        .unwrap()
        .remove("expected_output");
    assert!(validate_index("parity", &mut index, &feature_inventory(), &checksum).is_err());
    let mut index = all[2].index.clone();
    index["refused"][0]["feature_id"] = json!("invented");
    assert!(validate_index("parity", &mut index, &feature_inventory(), &checksum).is_err());
    let mut inventory_doc = feature_inventory();
    let duplicate = inventory_doc["features"][0].clone();
    inventory_doc["features"]
        .as_array_mut()
        .unwrap()
        .push(duplicate);
    assert!(inventory(&serde_json::to_vec(&inventory_doc).unwrap())
        .unwrap_err()
        .contains("duplicate"));
}

#[test]
fn omitted_execution_is_a_feature_failure_and_uncovered_is_not_passing() {
    let all = packages();
    let core = &all[0];
    let case = &core.index["cases"][4];
    let missing = case_result(core, case, None, None);
    assert_eq!(missing["status"], "failed");
    assert_eq!(missing["executed"], false);
    let report = report(&feature_inventory(), vec![missing], vec![], json!({}));
    assert_eq!(
        report["expected_case_ids"],
        json!(["core/core-json-portable-exact"])
    );
    assert_eq!(report["executed_case_ids"], json!([]));
    let feature = |id: &str| {
        report["features"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["id"] == id)
            .unwrap()
    };
    assert_eq!(feature("format.json")["status"], "failed");
    assert_eq!(feature("format.xml")["status"], "uncovered");
    assert!(markdown(&report).contains("Executed 0 of 1 expected cases"));
    let actual = json!({"data":case["expected_data"],"output":case["expected_output"]});
    let passed = case_result(core, case, Some(&actual), None);
    let report = report_with_refusal(passed);
    assert_eq!(
        report["features"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["id"] == "format.json")
            .unwrap()["status"],
        "failed"
    );
}

fn report_with_refusal(passed: Value) -> Value {
    report(
        &feature_inventory(),
        vec![passed],
        vec![json!({"feature_id":"format.json","reason":"unsupported"})],
        json!({}),
    )
}

#[test]
fn comparisons_keep_bytes_data_and_rejections_distinct() {
    let mut case = json!({"comparison":"data","format":"json","expected_data":{"n":"42"},"expected_output":"{\"n\":42,\"b\":true}"});
    let actual = json!({"data":{"n":"42"},"output":"{ \"b\": true, \"n\": 42 }"});
    assert!(compare(&case, &actual).is_ok());
    case["comparison"] = json!("bytes");
    assert!(compare(&case, &actual).is_err());
    case["expected_error"] = json!({"reason":"invalid_document"});
    assert!(compare(&case, &actual).is_err());
    assert!(compare(&case, &json!({"error":{"reason":"invalid_document"}})).is_ok());
    assert!(compare(&case, &json!({"error":{"reason":"missing_type_binding"}})).is_err());
    case["expected_error"]["model_id"] = json!("Expected@default");
    assert!(compare(
        &case,
        &json!({"error":{"reason":"invalid_document","model_id":"Other@default"}})
    )
    .is_err());
    case["expected_error"] = Value::Null;
    case["comparison"] = json!("data");
    let wrong_data = json!({"data":{"n":42},"output":case["expected_output"]});
    assert!(compare(&case, &wrong_data).is_err());
}

#[test]
#[cfg(feature = "xml")]
fn xml_comparison_resolves_names_and_preserves_text_order_and_whitespace() {
    assert_eq!(
        xml_tree("<p:r xmlns:p='urn:x' b='2' a='1'>a<![CDATA[b]]><p:c/></p:r>").unwrap(),
        xml_tree("<r xmlns='urn:x' a='1' b='2'>ab<c/></r>").unwrap()
    );
    for other in [
        "<r xmlns='urn:y'>ab<c/></r>",
        "<r xmlns='urn:x'><c/>ab</r>",
        "<r xmlns='urn:x'>ab <c/></r>",
    ] {
        assert_ne!(
            xml_tree("<r xmlns='urn:x'>ab<c/></r>").unwrap(),
            xml_tree(other).unwrap()
        );
    }
}

// Default features do not include XML. Re-enter only this integration target with XML enabled;
// generated consumers still use the shared rust-lml helper and its pinned dependencies.
#[test]
#[cfg(feature = "xml")]
fn xml_supplemental_corpus_cases_pass() {
    let rows = parity_xml::cases();
    assert!(
        rows.len() >= 180,
        "expected the XML fixture cases, got {}",
        rows.len()
    );
    for row in &rows {
        assert_eq!(row["status"], "passing", "XML corpus case failed: {row}");
        assert_eq!(row["executed"], true, "XML corpus case skipped: {row}");
    }
}

#[test]
#[cfg(feature = "xml")]
fn rdf_supplemental_corpus_cases_pass() {
    let rows = parity_rdf::cases();
    assert!(
        rows.len() >= 40,
        "expected the RDF fixture cases, got {}",
        rows.len()
    );
    for row in &rows {
        assert_eq!(row["status"], "passing", "RDF corpus case failed: {row}");
        assert_eq!(row["executed"], true, "RDF corpus case skipped: {row}");
    }
}

#[test]
#[cfg(not(feature = "xml"))]
fn replay_corpus() {
    for file in ["report.json", "summary.md"] {
        let _ = fs::remove_file(root().join("target/parity").join(file));
    }
    let output = std::process::Command::new(env!("CARGO"))
        .current_dir(root())
        .args([
            "test",
            "--offline",
            "--features",
            match (cfg!(feature = "toml"), cfg!(feature = "yaml")) {
                (true, true) => "xml,toml,yaml",
                (true, false) => "xml,toml",
                (false, true) => "xml,yaml",
                (false, false) => "xml",
            },
            "--test",
            "parity",
            "--",
            "--nocapture",
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[cfg(feature = "xml")]
fn model_schema(schema: &Value, id: &str) -> Value {
    // Retain the complete transitive model graph; an unrelated unsupported model must not
    // prevent a supported case from reaching its reader. The declarations themselves are unchanged.
    fn references(
        value: &Value,
        models: &serde_json::Map<String, Value>,
        ids: &mut std::collections::BTreeSet<String>,
    ) {
        match value {
            Value::String(id) if models.contains_key(id) => {
                if ids.insert(id.clone()) {
                    references(&models[id], models, ids);
                }
            }
            Value::Array(values) => {
                for value in values {
                    references(value, models, ids);
                }
            }
            Value::Object(values) => {
                for value in values.values() {
                    references(value, models, ids);
                }
            }
            _ => (),
        }
    }
    let mut selected = schema.clone();
    let mut ids = std::collections::BTreeSet::new();
    let models = schema["models"].as_object().unwrap();
    references(&json!(id), models, &mut ids);
    // A type substitution is part of the model graph: its source and target
    // models both participate in validation and generation.
    if let Some(table) = schema.get("type_substitutions").and_then(Value::as_object) {
        for (source, target) in table {
            references(&json!(source), models, &mut ids);
            references(target, models, &mut ids);
        }
    }
    selected["models"]
        .as_object_mut()
        .unwrap()
        .retain(|id, _| ids.contains(id));
    selected["roots"] = json!([id]);
    selected
}

#[cfg(feature = "xml")]
fn replay_model(
    package: &Package,
    model_id: &str,
    cases: &[Value],
    serial: usize,
) -> Result<BTreeMap<String, Value>> {
    use lutaml_rs::{
        artifacts::Artifacts,
        generator::{member_identifier, model_names},
        lml, InputFormat, TypeBindings,
    };
    let mut schema = model_schema(&package.schema, model_id);
    if !cases.iter().any(|case| case["format"] == "xml") {
        for model in schema["models"].as_object_mut().unwrap().values_mut() {
            if model.get("choices").is_some() {
                continue;
            }
            if let Some(mappings) = model.get_mut("mappings").and_then(Value::as_object_mut) {
                mappings.remove("xml");
            }
        }
    }
    let bytes = serde_json::to_vec(&schema).unwrap();
    let snapshot = lml::load(&bytes, InputFormat::Json).map_err(|e| e.to_string())?;
    let bindings = TypeBindings::new();
    // Preflight gives unsupported declarations an ordinary report entry instead of a helper panic.
    let artifacts = Artifacts::generate_with(&snapshot, &bindings)
        .map_err(|e| format!("generation failed: {e}"))?;
    let bundle = snapshot.bundle().map_err(|e| e.to_string())?;
    let name = model_names(&bundle).map_err(|e| e.to_string())?[model_id].clone();
    let model = &schema["models"][model_id];
    let mut arms = String::new();
    for format in [
        "json", "hash", "jsonl", "xml", "toml", "yaml", "yamls", "lml", "jsonld", "yamlld",
        "turtle",
    ] {
        if !cases.iter().any(|c| c["format"] == format) {
            continue;
        }
        if cases.iter().any(|case| case["choice_validation"] == true) {
            arms += &parity_collections::choice_arm(&name);
            continue;
        }
        let input = if format == "xml" {
            "input.as_bytes()"
        } else {
            "input"
        };
        let mut capture = "let mut data = serde_json::to_value(m).unwrap();\n".to_owned();
        for attr in model["attributes"].as_array().unwrap() {
            let key = attr["name"].as_str().unwrap();
            let field = member_identifier(key);
            // The Ruby neutral projection keeps floats as numbers; model serde uses strings.
            // Inspect the typed value without changing the serialized wire expectation.
            let builtin_float =
                attr["type"]["kind"] == "builtin" && attr["type"]["name"] == "float";
            let named_float = attr["type"]["kind"] == "value"
                && attr["type"]["id"]
                    .as_str()
                    .and_then(|id| package.schema["value_types"][id]["base"].as_str())
                    == Some("float");
            if builtin_float || named_float {
                // The Ruby neutral projection keeps floats as numbers whose
                // JSON spelling follows json 3.3.2 fpconv_dtoa; render the
                // captured f64 the same way so expected_data compares equal.
                let scalar = if builtin_float {
                    "serde_json::from_str::<Value>(&values::facets::ruby_json_float(v.get())).unwrap()".to_owned()
                } else {
                    "serde_json::from_str::<Value>(&values::facets::ruby_json_float(v.as_str().parse::<f64>().unwrap())).unwrap()".to_owned()
                };
                let value = if attr["collection"] == false {
                    scalar
                } else if builtin_float {
                    "Value::Array(v.iter().map(|f| serde_json::from_str::<Value>(&values::facets::ruby_json_float(f.get())).unwrap()).collect())".to_owned()
                } else {
                    "Value::Array(v.iter().map(|f| serde_json::from_str::<Value>(&values::facets::ruby_json_float(f.as_str().parse::<f64>().unwrap())).unwrap()).collect())".to_owned()
                };
                capture += &format!("if let models::Presence::Value(v) = &m.{field} {{ data[{key:?}] = {value}; }}\n");
            }
            // This legacy model's expected_data includes field provenance, not only values.
            if model_id == "LmlPreservation::States@default" {
                let provenance = if attr["default"]["present"] == true {
                    format!("if m.__lml_applied.contains({key:?}) {{ \"default\" }} else {{ \"present\" }}")
                } else if attr["initialize_empty"] == true {
                    format!("if !authored.contains_key({key:?}) && data[{key:?}] == json!([]) {{ \"initialized_empty\" }} else {{ \"present\" }}")
                } else {
                    "\"present\"".into()
                };
                capture += &format!("let state = match &m.{field} {{ models::Presence::Absent => \"absent\", models::Presence::Null => \"present\", models::Presence::Value(_) => {provenance} }}; data[{key:?}] = json!({{\"state\":state,\"value\":data[{key:?}]}});\n");
            } else {
                capture +=
                    &format!("if data.get({key:?}).is_none() {{ data[{key:?}] = Value::Null; }}\n");
            }
            if package.name == "when-attribute" && attr["collection"] != false {
                capture += &format!(
                    "if data.get({key:?}).is_none_or(Value::is_null) {{ data[{key:?}] = json!([]); }}\n"
                );
            }
        }
        if package.name == "when-attribute" {
            capture.push_str("data.as_object_mut().unwrap().remove(\"__lml_content\");\n");
        }
        let reread = if format == "json" && cases.iter().any(|case| case["reread"] == true) {
            format!("assert_eq!(json_codecs::read_{name}_json_ruby(&output).unwrap(), m);")
        } else {
            String::new()
        };
        let authored = if model_id == "LmlPreservation::States@default" {
            "let authored: serde_json::Map<String, Value> = serde_json::from_str(input).unwrap();
             if authored.is_empty() {
                 let standard = json_codecs::read_LmlPreservation_States_json(input).unwrap();
                 assert!(matches!(standard.items, models::Presence::Absent));
                 assert!(matches!(standard.fallback, models::Presence::Absent));
                 assert_eq!(json_codecs::write_LmlPreservation_States_json(&standard).unwrap(), \"{}\");
                 assert_eq!(json_codecs::write_LmlPreservation_States_json(&m).unwrap(),
                     \"{\\\"fallback\\\":\\\"default\\\",\\\"items\\\":[]}\");
             }"
        } else {
            ""
        };
        let capture =
            format!("let capture = |m: &models::{name}| {{ {authored} {capture} data }};");
        if format == "yamls" {
            arms += &format!(
                r#"
"yamls" => {{ {capture}
    match yaml_codecs::read_{name}_yamls(input, |_| {{}}) {{
        Ok(models) => {{
            let data: Vec<_> = models.iter().map(capture).collect();
            match yaml_codecs::write_{name}_yamls(&models) {{
                Ok(output) => json!({{"data": data, "output": output}}),
                Err(e) => json!({{"error": e}}),
            }}
        }},
        Err(e) => json!({{"error": e}}),
    }}
}},
"#
            );
            continue;
        }
        let (read, write, data) = match format {
            "hash" => (
                format!("json_codecs::read_{name}_hash(case[\"input\"].as_object().unwrap())"),
                format!("json_codecs::write_{name}_hash(&m)"),
                "capture(&m)",
            ),
            "jsonl" => (
                format!("json_codecs::read_{name}_jsonl(input, |line,e| panic!(\"unexpected JSONL warning at {{line}}: {{e}}\"))"),
                format!("json_codecs::write_{name}_jsonl(&m)"),
                "Value::Array(m.iter().map(capture).collect())",
            ),
            "json" => (
                format!("if ruby {{ json_codecs::read_{name}_json_ruby(input) }} else {{ json_codecs::read_{name}_json(input) }}"),
                format!("if ruby {{ json_codecs::write_{name}_json_ruby(&m) }} else {{ json_codecs::write_{name}_json(&m) }}"),
                "capture(&m)",
            ),
            "toml" => (
                format!("toml_codecs::read_{name}_toml(input)"),
                format!("toml_codecs::write_{name}_toml(&m)"),
                "capture(&m)",
            ),
            "xml" => (
                format!("xml_codecs::read_{name}_xml({input})"),
                format!("xml_codecs::write_{name}_xml(&m)"),
                "capture(&m)",
            ),
            "yaml" => (
                format!("yaml_codecs::read_{name}_yaml(input)"),
                format!("yaml_codecs::write_{name}_yaml(&m)"),
                "capture(&m)",
            ),
            "lml" => (
                format!("lml_codecs::read_{name}_lml(input)"),
                format!("lml_codecs::write_{name}_lml(&m)"),
                "capture(&m)",
            ),
            "jsonld" => (
                format!("rdf_codecs::read_{name}_jsonld(input)"),
                format!("rdf_codecs::write_{name}_jsonld(&m)"),
                "capture(&m)",
            ),
            "yamlld" => (
                format!("rdf_codecs::read_{name}_yamlld(input)"),
                format!("rdf_codecs::write_{name}_yamlld(&m)"),
                "capture(&m)",
            ),
            "turtle" => (
                format!("rdf_codecs::read_{name}_turtle(input)"),
                format!("rdf_codecs::write_{name}_turtle(&m)"),
                "capture(&m)",
            ),
            _ => unreachable!(),
        };
        arms += &format!(
            r#"{format:?} => {{ {capture}
            match {read} {{
                Ok(m) => match {write} {{
                    Ok(output) => {{ {reread} json!({{"data":{data},"output":output}}) }},
                    Err(e) => json!({{"error":e}}),
                }},
                Err(e) => json!({{"error":e}}),
            }}
        }},"#
        );
    }
    let jsonl_options_test = if cases.iter().any(|c| c["id"] == "vase-jsonl") {
        format!(
            r#"
#[test] fn jsonl_blank_and_bad_lines() {{
    let mut warnings = Vec::new();
    let records = json_codecs::read_{name}_jsonl(
        " \r\n{{\"height\":12.5}}\r\n{{ invalid\n\n{{\"height\":4.25}}",
        |line, _| warnings.push(line),
    ).unwrap();
    assert_eq!(warnings, [3]);
    assert_eq!(json_codecs::write_{name}_jsonl(&records).unwrap(),
        "{{\"height\":12.5}}\n{{\"height\":4.25}}");
    assert!(json_codecs::read_{name}_jsonl("{{\"height\":false}}", |_, _| {{
        panic!("a model error was reported as a syntax warning");
    }}).is_err());
}}
"#
        )
    } else {
        String::new()
    };
    let output_path = root().join(format!("target/parity/consumer-{serial}.json"));
    if output_path.exists() {
        fs::remove_file(&output_path).map_err(|e| e.to_string())?;
    }
    let tail = format!(
        r#"
#[cfg(test)] mod parity_replay {{
use super::*;
use serde_json::{{json, Value}};
{jsonl_options_test}
#[test] fn replay() {{
 let cases: Vec<Value> = serde_json::from_str(include_str!("cases.json")).unwrap();
 let mut results = serde_json::Map::new();
 for case in cases {{
  let input = case["input"].as_str().unwrap_or_default();
  let ruby = case["wire_profile"] == "ruby-native-v1"
      || matches!(case["id"].as_str(), Some(
          "state-absent" | "state-null" | "state-empty" | "state-explicit-default"
          | "typed-enum-valid" | "typed-enum-invalid"
      ));
  let actual = std::panic::catch_unwind(|| match case["format"].as_str().unwrap() {{ {arms} other => panic!("unsupported format {{other}}") }})
    .unwrap_or_else(|_| json!({{"error":{{"reason":"harness_panic"}}}}));
  results.insert(case["id"].as_str().unwrap().to_owned(), actual);
  std::fs::write({output_path:?}, serde_json::to_vec_pretty(&results).unwrap()).unwrap();
 }}
}}
}}
"#,
        output_path = output_path.to_str().unwrap()
    );
    let cases_json = serde_json::to_string(cases).unwrap();
    let mut features = vec!["\"xml\""];
    if cfg!(feature = "toml") {
        features.push("\"toml\"");
    }
    if cfg!(feature = "yaml") && cases.iter().any(|case| case["format"] == "yamlld") {
        features.push("\"yaml\"");
    }
    let consumer_features = features.join(",");
    #[cfg(feature = "yaml")]
    if artifacts.files.contains_key("yaml_codecs.rs") {
        parity::yaml_consumer(
            &format!("parity-yaml-consumer-{serial}"),
            &artifacts,
            &[("cases.json", &cases_json)],
            &tail,
            &consumer_features,
        )?;
        return serde_json::from_slice(&fs::read(output_path).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string());
    }
    let _ = artifacts;
    let output = support::consumer_output(
        &format!("parity-consumer-{serial}"),
        &bytes,
        &[("cases.json", &cases_json)],
        &tail,
        &consumer_features,
        &bindings,
    );
    if !output.status.success() {
        return Err(format!(
            "consumer failed; see target/parity-consumer-{serial}/test-output.log"
        ));
    }
    serde_json::from_slice(&fs::read(output_path).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())
}

#[test]
#[cfg(feature = "xml")]
fn replay_corpus() {
    let directory = root().join("target/parity");
    fs::create_dir_all(&directory).unwrap();
    // Remove stale reports even if package validation fails before any execution.
    for file in ["report.json", "summary.md"] {
        let _ = fs::remove_file(directory.join(file));
    }
    let mut packages = packages();
    packages.extend(parity_builtins::packages(&feature_inventory()));
    packages.extend(parity_collections::packages(&feature_inventory()));
    packages.extend(parity_validation::packages(&feature_inventory()));
    packages.push(parity_when_attribute::package(&feature_inventory()));
    let mut results = Vec::new();
    let mut refusals = Vec::new();
    let mut serial = 0;
    for package in &packages {
        let cases = package.index["cases"].as_array().unwrap();
        let mut groups: BTreeMap<&str, Vec<Value>> = BTreeMap::new();
        for case in cases {
            if matches!(
                case["format"].as_str(),
                Some("json" | "hash" | "jsonl" | "xml" | "lml")
            ) || (cfg!(feature = "toml") && case["format"] == "toml")
                || (cfg!(feature = "yaml")
                    && matches!(case["format"].as_str(), Some("yaml" | "yamls" | "yamlld")))
                || matches!(case["format"].as_str(), Some("jsonld" | "turtle"))
            {
                groups
                    .entry(case["model_id"].as_str().unwrap())
                    .or_default()
                    .push(case.clone());
            }
        }
        let mut actual = BTreeMap::new();
        let mut failures = BTreeMap::new();
        for (model, cases) in groups {
            serial += 1;
            let replay = std::panic::catch_unwind(|| replay_model(package, model, &cases, serial))
                .unwrap_or_else(|_| {
                    Err(format!(
                        "consumer helper panicked; see target/parity-consumer-{serial}"
                    ))
                });
            match replay {
                Ok(rows) => actual.extend(rows),
                Err(reason) => {
                    for case in cases {
                        failures.insert(case["id"].as_str().unwrap().to_owned(), reason.clone());
                    }
                }
            }
        }
        for case in cases {
            let id = case["id"].as_str().unwrap();
            let unsupported = unexecuted_case_detail(case);
            results.push(case_result(
                package,
                case,
                actual.get(id),
                failures.get(id).map(String::as_str).or(Some(&unsupported)),
            ));
        }
        if let Some(rows) = package.index["refused"].as_array() {
            refusals.extend(rows.iter().cloned());
        }
    }
    results.push(parity_collections::ruby_method_collection(
        &packages[1],
        &feature_inventory(),
    ));
    results.push(parity_collections::supported_union(
        &packages[1],
        &feature_inventory(),
    ));
    results.extend(parity_rdf::cases());
    results.extend(parity_xml::cases());
    let revision = std::process::Command::new("git")
        .current_dir(root())
        .args(["rev-parse", "HEAD"])
        .output()
        .unwrap();
    let mut provenance = source();
    provenance["rust_revision"] = json!(String::from_utf8_lossy(&revision.stdout).trim());
    provenance["inventory_sha256"] = json!(lutaml_rs::artifacts::digest(include_bytes!(
        "../docs/parity/inventory.yaml"
    )));
    let report = report(&feature_inventory(), results, refusals, provenance);
    fs::write(
        directory.join("report.json"),
        serde_json::to_vec_pretty(&report).unwrap(),
    )
    .unwrap();
    fs::write(directory.join("summary.md"), markdown(&report)).unwrap();
    // Keep the established passing floor and assert the newly supported Ruby round trips.
    // Other gaps remain visible in the report.
    for id in [
        "core/core-json",
        "parity/vase-json",
        "parity/vase-hash",
        "parity/vase-jsonl",
        "core/core-json-invalid",
        "core/core-json-portable-exact",
        "preservation/cdata-bytes",
        "preservation/cardinality-valid",
        "preservation/cardinality-invalid",
        "preservation/cardinality-missing",
        "preservation/state-absent",
        "preservation/state-null",
        "preservation/state-empty",
        "preservation/state-explicit-default",
        "preservation/typed-enum-valid",
        "preservation/typed-enum-invalid",
        "preservation/imported-context",
    ] {
        let row = report["cases"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["id"] == id)
            .unwrap();
        assert_eq!(row["status"], "passing", "baseline regression: {row}");
    }
    for row in report["cases"].as_array().unwrap().iter().filter(|row| {
        matches!(
            row["package"].as_str(),
            Some(
                "model-choices"
                    | "polymorphic-kennel"
                    | "collection-sorting"
                    | "builtin-scalars"
                    | "when-attribute",
            )
        ) || row["id"]
            .as_str()
            .unwrap()
            .starts_with("preservation/state-")
            || row["id"] == "preservation/ruby-method-class-binding"
    }) {
        assert_eq!(
            row["status"], "passing",
            "collection/choice regression: {row}"
        );
    }
    for row in report["cases"].as_array().unwrap().iter().filter(|row| {
        matches!(
            row["package"].as_str(),
            Some("builtin-parity" | "validation-parity")
        )
    }) {
        assert_eq!(row["status"], "passing", "parity regression: {row}");
    }
    for row in report["cases"].as_array().unwrap().iter().filter(|row| {
        row["package"] == "temporal-scalars"
            && match row["format"].as_str() {
                Some("json" | "xml" | "lml") => true,
                Some("toml") => cfg!(feature = "toml"),
                Some("yaml") => cfg!(feature = "yaml"),
                _ => false,
            }
    }) {
        assert_eq!(
            row["status"], "passing",
            "temporal parity regression: {row}"
        );
    }
    for row in report["cases"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| row["package"] == "scalar-parity")
    {
        // YAML and TOML cells run only when their codec features are compiled.
        if (row["format"] == "yaml" && !cfg!(feature = "yaml"))
            || (row["format"] == "toml" && !cfg!(feature = "toml"))
        {
            continue;
        }
        assert_eq!(row["status"], "passing", "scalar parity regression: {row}");
    }
    #[cfg(feature = "yaml")]
    for id in [
        "parity/vase-yamls",
        "parity/sample-yaml",
        "parity/sample-defaults",
    ] {
        let row = report["cases"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["id"] == id)
            .unwrap();
        assert_eq!(row["status"], "passing", "YAML parity regression: {row}");
    }
    for id in [
        "register-resolution/register-one-json",
        "register-resolution/register-two-json",
        "register-resolution/namespace-one-xml",
        "register-resolution/namespace-two-xml",
        "type-substitution/substitution-json",
    ] {
        let row = report["cases"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["id"] == id)
            .unwrap_or_else(|| panic!("missing resolution parity case {id}"));
        assert_eq!(
            row["status"], "passing",
            "resolution parity regression: {row}"
        );
    }
    let vase = report["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == "parity/vase-xml")
        .unwrap();
    let lml = report["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == "parity/vase-lml")
        .unwrap();
    assert_eq!(lml["status"], "passing", "LML parity regression: {lml}");
    let expected = packages[2].index["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == "vase-xml")
        .unwrap();
    assert_eq!(
        vase["actual"]["data"], expected["expected_data"],
        "typed float projection must match Ruby neutral values"
    );
    #[cfg(feature = "toml")]
    {
        let row = report["cases"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["id"] == "parity/vase-toml")
            .unwrap();
        let expected = packages[2].index["cases"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["id"] == "vase-toml")
            .unwrap();
        assert_eq!(row["executed"], true, "TOML must execute: {row}");
        assert_eq!(row["status"], "passing", "TOML parity regression: {row}");
        assert_eq!(row["actual"]["data"], expected["expected_data"]);
        let parse = |wire: &Value| {
            lutaml_rs::toml_rt::parse(wire.as_str().expect("TOML text"), "Vase@default").unwrap()
        };
        assert_eq!(
            parse(&row["actual"]["output"]),
            parse(&expected["expected_output"])
        );
    }
    let rdf_row = |id: &str| {
        report["cases"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["id"] == id)
            .unwrap_or_else(|| panic!("missing RDF parity case {id}"))
    };
    for id in [
        "parity/rdf-concept-jsonld",
        "parity/rdf-concept-turtle",
        "parity/rdf-typed-jsonld",
        "parity/rdf-typed-turtle",
        "parity/rdf-member-jsonld",
        "parity/rdf-member-turtle",
        "parity/rdf-uri-turtle",
    ] {
        let row = rdf_row(id);
        assert_eq!(row["executed"], true, "RDF case must execute: {row}");
        assert_eq!(row["status"], "passing", "RDF parity regression: {row}");
    }
    #[cfg(feature = "yaml")]
    for id in ["parity/rdf-concept-yamlld", "parity/rdf-typed-yamlld"] {
        let row = rdf_row(id);
        assert_eq!(row["executed"], true, "YAML-LD case must execute: {row}");
        assert_eq!(row["status"], "passing", "YAML-LD parity regression: {row}");
    }
    println!("Parity report: {}", directory.join("report.json").display());
}
