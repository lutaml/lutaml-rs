//! Corpus integrity, comparison, and coverage accounting for the parity runner.
use lutaml_rs::{artifacts::digest, lml, InputFormat};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

pub type Result<T> = std::result::Result<T, String>;

pub fn text<'a>(value: &'a Value, key: &str) -> Result<&'a str> {
    value[key]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("missing {key}"))
}

pub fn array<'a>(value: &'a Value, key: &str) -> Result<&'a Vec<Value>> {
    value[key]
        .as_array()
        .ok_or_else(|| format!("missing array {key}"))
}

pub struct Package {
    pub name: String,
    pub index: Value,
    pub schema: Value,
}

// Legacy packages predate exporter tags. These are case associations, not an inventory.
fn legacy_tags(package: &str, id: &str) -> Result<Vec<String>> {
    let tags: &[&str] = match (package, id) {
        ("core", "core-json" | "core-json-portable-exact") => {
            &["format.json", "type.integer", "type.string", "type.boolean"]
        }
        ("core", "core-json-invalid") => &["format.json", "validation"],
        ("core", "core-xml-tree" | "core-xml-bytes") => {
            &["format.xml", "type.integer", "type.string", "type.boolean"]
        }
        ("preservation", "namespace-tree" | "namespace-bytes") => &["format.xml", "xml.namespaces"],
        ("preservation", "mixed-order-tree" | "mixed-order-bytes") => {
            &["format.xml", "xml.mixed", "xml.ordered"]
        }
        ("preservation", "ordered-tree" | "ordered-bytes") => &["format.xml", "xml.ordered"],
        ("preservation", "cdata-bytes") => &["format.xml", "xml.cdata"],
        ("preservation", "state-absent" | "state-empty") => &[
            "defaults",
            "render-default",
            "render-nil",
            "render-empty",
            "value-policy",
            "collections",
        ],
        ("preservation", "state-null" | "state-explicit-default") => &[
            "defaults",
            "render-nil",
            "render-empty",
            "value-policy",
            "collections",
        ],
        ("preservation", "cardinality-valid" | "cardinality-invalid" | "cardinality-missing") => {
            &["collections", "validation"]
        }
        ("preservation", "typed-enum-valid" | "typed-enum-invalid") => {
            &["validation", "type.integer", "type.boolean"]
        }
        ("preservation", "imported-context") => &["register"],
        _ => return Err(format!("no feature association for {package}/{id}")),
    };
    Ok(tags.iter().map(|s| (*s).into()).collect())
}

pub fn inventory(bytes: &[u8]) -> Result<Value> {
    let value: Value = serde_yaml::from_slice(bytes).map_err(|e| e.to_string())?;
    let mut ids = BTreeSet::new();
    for row in array(&value, "features")? {
        let id = text(row, "id")?;
        if !ids.insert(id) {
            return Err(format!("duplicate inventory ID {id}"));
        }
        if !matches!(
            text(row, "status")?,
            "passing" | "partial" | "missing" | "ruby-host-only"
        ) {
            return Err(format!("invalid inventory status for {id}"));
        }
        for key in ["area", "scope", "open_task", "tracking_issue"] {
            text(row, key)?;
        }
        if text(row, "status")? == "passing" && row["promotion_evidence"].is_null() {
            return Err(format!("passing feature {id} lacks promotion_evidence"));
        }
    }
    if ids.is_empty() {
        return Err("empty inventory".into());
    }
    Ok(value)
}

pub fn verify_files(files: &BTreeMap<String, Vec<u8>>, pin: &str) -> Result<Value> {
    let manifest = files.get("manifest.json").ok_or("missing manifest")?;
    if digest(manifest) != pin {
        return Err("manifest checksum mismatch".into());
    }
    let manifest: Value = serde_json::from_slice(manifest).map_err(|e| e.to_string())?;
    let mut paths = BTreeSet::new();
    for entry in array(&manifest, "files")? {
        let path = text(entry, "path")?;
        // Only flat package files are accepted; never follow a manifest path outside the package.
        if !matches!(path, "index.json" | "schema.json" | "schema.yaml") || !paths.insert(path) {
            return Err(format!("invalid manifest path {path}"));
        }
        let bytes = files.get(path).ok_or_else(|| format!("missing {path}"))?;
        if digest(bytes) != text(entry, "sha256")? {
            return Err(format!("checksum mismatch: {path}"));
        }
    }
    if paths != BTreeSet::from(["index.json", "schema.json", "schema.yaml"]) {
        return Err("manifest must cover index and both schemas".into());
    }
    Ok(manifest)
}

pub fn validate_index(
    name: &str,
    index: &mut Value,
    inventory: &Value,
    checksum: &str,
) -> Result<()> {
    if index["corpus"] != 1 {
        return Err("unsupported corpus version".into());
    }
    text(index, "generation")?;
    text(index, "source_revision")?;
    let known: BTreeSet<_> = array(inventory, "features")?
        .iter()
        .map(|f| f["id"].as_str().unwrap())
        .collect();
    let mut ids = BTreeSet::new();
    let default_wire = index["wire_profile"]
        .as_str()
        .unwrap_or("ruby-native-v1")
        .to_owned();
    let default_data = index["data_profile"]
        .as_str()
        .unwrap_or("exact-values-decimal-v1")
        .to_owned();
    let cases = index["cases"].as_array_mut().ok_or("missing cases")?;
    if cases.is_empty() {
        return Err("empty corpus".into());
    }
    for case in cases {
        let id = text(case, "id")?.to_owned();
        if !ids.insert(id.clone()) {
            return Err(format!("duplicate case {id}"));
        }
        if text(case, "lml_checksum")? != checksum {
            return Err(format!("schema identity mismatch: {id}"));
        }
        text(case, "model_id")?;
        text(case, "format")?;
        if case.get("input").is_none() || case.get("expected_error").is_none() {
            return Err(format!("incomplete case: {id}"));
        }
        if case["expected_error"].is_null() {
            if case.get("expected_data").is_none() || case["expected_output"].is_null() {
                return Err(format!("missing success expectation: {id}"));
            }
        } else {
            text(&case["expected_error"], "reason")?;
        }
        if !matches!(text(case, "comparison")?, "data" | "bytes" | "xml_tree") {
            return Err(format!("unknown comparison: {id}"));
        }
        let tags: Vec<String> = if name == "parity" {
            let tags: Vec<String> =
                serde_json::from_value(case["feature_ids"].clone()).map_err(|e| e.to_string())?;
            if !tags
                .iter()
                .any(|t| Some(t.as_str()) == case["feature_id"].as_str())
            {
                return Err(format!("missing primary tag: {id}"));
            }
            tags
        } else {
            legacy_tags(name, &id)?
        };
        if tags.is_empty() || tags.iter().any(|t| !known.contains(t.as_str())) {
            return Err(format!("unknown or empty feature tags: {id}"));
        }
        case["feature_ids"] = json!(tags);
        if case.get("wire_profile").is_none() {
            case["wire_profile"] = json!(default_wire);
        }
        if case.get("data_profile").is_none() {
            case["data_profile"] = json!(default_data);
        }
    }
    if let Some(profiles) = index["profiles"].as_object() {
        for profile in profiles.values() {
            for id in array(profile, "required_case_ids")? {
                if !id.as_str().is_some_and(|id| ids.contains(id)) {
                    return Err(format!("missing required case {id}"));
                }
            }
        }
    }
    if let Some(refused) = index["refused"].as_array() {
        for row in refused {
            if !known.contains(text(row, "feature_id")?) {
                return Err("unknown refusal feature".into());
            }
        }
    }
    Ok(())
}

pub fn load_package(root: &Path, name: &str, pin: &str, inventory: &Value) -> Result<Package> {
    let files: BTreeMap<_, _> = ["manifest.json", "index.json", "schema.json", "schema.yaml"]
        .iter()
        .map(|path| {
            fs::read(root.join(name).join(path))
                .map(|bytes| ((*path).to_owned(), bytes))
                .map_err(|e| e.to_string())
        })
        .collect::<Result<_>>()?;
    let manifest = verify_files(&files, pin)?;
    let checksum = text(&manifest, "lml_checksum")?;
    for (path, format) in [
        ("schema.json", InputFormat::Json),
        ("schema.yaml", InputFormat::Yaml),
    ] {
        lml::load(&files[path], format)
            .map_err(|e| e.to_string())?
            .verify_checksum(checksum)
            .map_err(|e| e.to_string())?;
    }
    let mut index: Value =
        serde_json::from_slice(&files["index.json"]).map_err(|e| e.to_string())?;
    validate_index(name, &mut index, inventory, checksum)?;
    Ok(Package {
        name: name.into(),
        index,
        schema: serde_json::from_slice(&files["schema.json"]).map_err(|e| e.to_string())?,
    })
}

#[cfg(feature = "xml")]
pub fn xml_tree(xml: &str) -> Result<Value> {
    use lutaml_rs::xml::moxml_binding::moxml::document::{
        ContentRow, Document, ElementRow, ParserPolicy,
    };
    fn tree(rows: &[ElementRow], at: usize) -> Result<Value> {
        let row = &rows[at];
        let mut attrs: Vec<_> = row
            .attributes
            .iter()
            .map(|a| {
                json!([
                    [a.name.namespace.as_deref().unwrap_or(""), a.name.local],
                    a.value
                ])
            })
            .collect();
        attrs.sort_by_key(|a| a.to_string());
        let mut children = Vec::new();
        for child in &row.content {
            match child {
                ContentRow::Element(i) => children.push(tree(rows, *i)?),
                ContentRow::Text(s) | ContentRow::CData(s) => {
                    if let Some(Value::String(last)) = children.last_mut() {
                        last.push_str(s);
                    } else {
                        children.push(json!(s));
                    }
                }
                _ => return Err("unsupported XML node".into()),
            }
        }
        Ok(json!([
            [row.name.namespace.as_deref().unwrap_or(""), row.name.local],
            attrs,
            children
        ]))
    }
    let doc = Document::parse_with(xml.as_bytes(), &ParserPolicy::default())
        .map_err(|e| e.to_string())?;
    let rows = doc.element_rows();
    if rows.is_empty() {
        return Err("missing XML root".into());
    }
    tree(&rows, 0)
}

pub fn compare(case: &Value, actual: &Value) -> Result<()> {
    if !case["expected_error"].is_null() {
        // Ruby exception class names are host-specific; preserve the portable error contract.
        if ["reason", "model_id", "format", "location"]
            .iter()
            .all(|key| {
                case["expected_error"].get(key).is_none()
                    || actual["error"][key] == case["expected_error"][key]
            })
            && (case["expected_error"].get("attribute").is_none()
                || actual["error"]["attribute"] == case["expected_error"]["attribute"])
        {
            return Ok(());
        }
        return Err(format!("rejection mismatch: {}", actual["error"]));
    }
    if !actual["error"].is_null() {
        return Err(format!("parse/serialize failed: {}", actual["error"]));
    }
    if actual["data"] != case["expected_data"] {
        return Err(format!(
            "data mismatch: expected {}, got {}",
            case["expected_data"], actual["data"]
        ));
    }
    let expected = &case["expected_output"];
    let output = &actual["output"];
    let same = match text(case, "comparison")? {
        "bytes" => expected == output,
        "data" if case["format"] == "json" => {
            let parse = |v: &Value| -> Result<Value> {
                serde_json::from_str(v.as_str().ok_or("expected JSON text")?)
                    .map_err(|e| e.to_string())
            };
            parse(expected)? == parse(output)?
        }
        "data" => expected == output,
        #[cfg(feature = "xml")]
        "xml_tree" => {
            xml_tree(expected.as_str().ok_or("expected XML text")?)?
                == xml_tree(output.as_str().ok_or("expected XML output")?)?
        }
        mode => return Err(format!("unsupported comparison {mode}")),
    };
    if same {
        Ok(())
    } else {
        Err(format!(
            "output mismatch: expected {expected}, got {output}"
        ))
    }
}

pub fn case_result(
    package: &Package,
    case: &Value,
    actual: Option<&Value>,
    failure: Option<&str>,
) -> Value {
    let error = match actual {
        Some(actual) => compare(case, actual).err(),
        None => Some(failure.unwrap_or("required case was not executed").into()),
    };
    let error = error.map(|detail| {
        if case["id"] == "vase-toml" && detail.starts_with("output mismatch:") {
            format!("{detail}. Follow-up: TOML parity with the pinned Ruby emitter")
        } else {
            detail
        }
    });
    json!({"id": format!("{}/{}", package.name, case["id"].as_str().unwrap()), "case_id":case["id"],
        "package":package.name, "feature_ids":case["feature_ids"], "model_id":case["model_id"],
        "format":case["format"], "comparison":case["comparison"], "wire_profile":case["wire_profile"], "data_profile":case["data_profile"],
        "backend":match case["format"].as_str() {Some("xml") => Some("moxml"), Some("toml") => Some("teptris"), Some("yaml" | "yamls") if cfg!(feature = "yaml") => Some("yeptris"), Some("lml") => Some("generated-lml"), Some("jsonld" | "yamlld" | "turtle") => Some("rdf-codecs"), Some("json" | "hash" | "jsonl") => Some("generated-json"), _ => None}, "target_profile":"rust-native",
        "ruby_revision":package.index["source_revision"], "executed":actual.is_some(),
        "status":if error.is_none() {"passing"} else {"failed"}, "detail":error, "actual":actual})
}

pub fn report(
    inventory: &Value,
    cases: Vec<Value>,
    refusals: Vec<Value>,
    provenance: Value,
) -> Value {
    let mut features = Vec::new();
    for feature in inventory["features"].as_array().unwrap() {
        let id = &feature["id"];
        let matched: Vec<_> = cases
            .iter()
            .filter(|c| c["feature_ids"].as_array().unwrap().contains(id))
            .collect();
        let refused: Vec<_> = refusals.iter().filter(|r| &r["feature_id"] == id).collect();
        let status =
            if feature["status"] == "ruby-host-only" && matched.is_empty() && refused.is_empty() {
                "ruby-host-only"
            } else if matched.iter().any(|c| c["status"] != "passing") || !refused.is_empty() {
                "failed"
            } else if matched.is_empty() {
                "uncovered"
            } else {
                "passing"
            };
        features.push(json!({"id":id,"area":feature["area"],"inventory_status":feature["status"],"scope":feature["scope"],
            "open_task":feature["open_task"],"status":status,"expected_case_ids":matched.iter().map(|c| &c["id"]).collect::<Vec<_>>(),
            "executed_case_ids":matched.iter().filter(|c| c["executed"] == true).map(|c| &c["id"]).collect::<Vec<_>>(),"refused":refused}));
    }
    json!({"schema_version":1,"provenance":provenance,"expected_case_ids":cases.iter().map(|c| &c["id"]).collect::<Vec<_>>(),
        "executed_case_ids":cases.iter().filter(|c| c["executed"] == true).map(|c| &c["id"]).collect::<Vec<_>>(),
        "status":if cases.iter().all(|c| c["status"] == "passing") && refusals.is_empty() {"passing"} else {"failed"},
        "cases":cases,"features":features,"refused":refusals})
}

pub fn markdown(report: &Value) -> String {
    let mut out = format!("# Ruby / Rust corpus parity\n\nStatus: **{}**. Executed {} of {} expected cases.\n\nA passing row covers only its listed cases; it does not promote the reviewed inventory scope.\n\n| Feature | Inventory | Corpus status | Executed / expected |\n| --- | --- | --- | --- |\n",
        report["status"].as_str().unwrap(),report["executed_case_ids"].as_array().unwrap().len(),report["expected_case_ids"].as_array().unwrap().len());
    for f in report["features"].as_array().unwrap() {
        out += &format!(
            "| {} | {} | {} | {} / {} |\n",
            f["id"].as_str().unwrap(),
            f["inventory_status"].as_str().unwrap(),
            f["status"].as_str().unwrap(),
            f["executed_case_ids"].as_array().unwrap().len(),
            f["expected_case_ids"].as_array().unwrap().len()
        );
    }
    out += "\n## Case results\n\n";
    for c in report["cases"].as_array().unwrap() {
        out += &format!(
            "- `{}`: **{}** ({}, {}, executed: {}){}\n",
            c["id"].as_str().unwrap(),
            c["status"].as_str().unwrap(),
            c["wire_profile"].as_str().unwrap(),
            c["comparison"].as_str().unwrap(),
            c["executed"],
            c["detail"]
                .as_str()
                .map(|s| format!(" — {}", s.replace('\n', " ")))
                .unwrap_or_default()
        );
    }
    out += "\n## Exporter refusals\n\n";
    for refusal in report["refused"].as_array().unwrap() {
        out += &format!(
            "- `{}`: {} — {}\n",
            refusal["feature_id"].as_str().unwrap(),
            refusal["reason"].as_str().unwrap_or("unsupported"),
            refusal["detail"].as_str().unwrap_or("").replace('\n', " ")
        );
    }
    out
}

/// Builds a generated consumer crate that links yeptris directly for the
/// generated YAML/YAMLS codecs.
#[cfg(feature = "yaml")]
#[cfg_attr(not(feature = "xml"), allow(dead_code))]
pub fn yaml_consumer(
    name: &str,
    artifacts: &lutaml_rs::artifacts::Artifacts,
    extra: &[(&str, &str)],
    tests: &str,
    features: &str,
) -> Result<()> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let dir = root.join("target").join(name);
    let src = dir.join("src");
    std::fs::create_dir_all(&src).map_err(|e| e.to_string())?;
    for (path, contents) in &artifacts.files {
        if path != "manifest.json" && path != "mod.rs" {
            std::fs::write(src.join(path), contents).map_err(|e| e.to_string())?;
        }
    }
    for (path, contents) in extra {
        std::fs::write(src.join(path), contents).map_err(|e| e.to_string())?;
    }
    std::fs::write(
        src.join("lib.rs"),
        format!("{}\n{tests}", artifacts.files["mod.rs"]),
    )
    .map_err(|e| e.to_string())?;
    std::fs::write(
        dir.join("Cargo.toml"),
        format!(
            r#"[package]
name = {name:?}
version = "0.0.0"
edition = "2021"
[dependencies]
lutaml-rs = {{ path = {}, default-features = false, features = [{features}] }}
serde = {{ version = "1.0", features = ["derive"] }}
serde_json = {{ version = "1.0", features = ["arbitrary_precision", "preserve_order"] }}
num-bigint = "=0.4.6"
num-rational = "=0.4.2"
num-traits = "=0.2.19"
moxml = "=0.1.19"
leptris = "=1.10.29"
teptris = "=0.4.12"
yeptris = "=0.6.120"
"#,
            serde_json::to_string(root.to_str().unwrap()).unwrap()
        ),
    )
    .map_err(|e| e.to_string())?;
    // Pin the generated consumer's dependency graph to the workspace lock so
    // the offline YAML consumer build resolves the same engine crate versions
    // that the workspace tests (the consumer Cargo.toml only narrows yeptris).
    std::fs::write(dir.join("Cargo.lock"), include_str!("../../Cargo.lock")).unwrap();
    let output = std::process::Command::new(env!("CARGO"))
        .args(["test", "--offline", "--manifest-path"])
        .arg(dir.join("Cargo.toml"))
        .args(["--", "--nocapture", "--test-threads=1"])
        .env("CARGO_BUILD_JOBS", "1")
        .env("CARGO_TARGET_DIR", root.join("target/parity-yaml-build"))
        .output()
        .map_err(|e| e.to_string())?;
    let log = dir.join("test-output.log");
    std::fs::write(&log, [output.stdout, output.stderr].concat()).map_err(|e| e.to_string())?;
    if output.status.success() {
        Ok(())
    } else {
        Err(format!("consumer failed; see {}", log.display()))
    }
}
