//! Rust-native lens-laws oracle over `canon-rs` (no Ruby subprocess).
//!
//! The laws are stated over a model and its encoded documents:
//!
//! * GetPut — `put(get(doc))` is canonically equivalent to `doc`.
//! * PutGet — `get(put(model))` is the same model as `model`.
//! * PutPut — `put(get(put(model)))` is canonically equivalent to `put(model)`.
//! * EditAwarePut — a programmatic mutation projects into the output and the
//!   structured canon diff reports only the edited path.
//! * ComplementStability — unmodeled residue survives get∘put after an edit,
//!   where the lane represents it (here: plan key-value unmapped extras).
//!
//! Core shapes exercise the plan executor (KV + XML), the portable runtime,
//! and the executable LML codecs, comparing XML/JSON/YAML through the
//! canon-rs canonical forms and digests.

#![cfg(feature = "canon")]

use lutaml_rs::canon::{self, Format};
use lutaml_rs::contracts::BuiltinType;
use lutaml_rs::executor::{
    Executor, FieldValue, HydratedDocument, HydratedValue, ScalarValue, XmlDocument, XmlNode,
};
use lutaml_rs::plan::{
    AbsentAction, KvRow, Plan, PlanFormat, PlanGraph, RenderNil, ScalarType, UnmappedRow,
};
use lutaml_rs::value::Value;
use std::collections::BTreeSet;

// ---------------------------------------------------------------------------
// Canon oracle helpers
// ---------------------------------------------------------------------------

fn assert_equivalent(format: Format, left: &str, right: &str, context: &str) {
    match canon::equivalent(format, left, right) {
        Ok(true) => {}
        Ok(false) => {
            let detail = canon::diff(format, left, right)
                .map(|result| result.summary())
                .unwrap_or_else(|error| error.to_string());
            panic!(
                "{context}: documents are not canonically equivalent ({detail})\nleft:  {left}\nright: {right}"
            );
        }
        Err(error) => panic!("{context}: canon comparison failed: {error}"),
    }
}

fn assert_same_canonical_identity(format: Format, left: &str, right: &str, context: &str) {
    assert_equivalent(format, left, right, context);
    assert_eq!(
        canon::canonical_bytes(format, left).unwrap(),
        canon::canonical_bytes(format, right).unwrap(),
        "{context}: canonical bytes"
    );
    assert_eq!(
        canon::canonical_digest(format, left).unwrap(),
        canon::canonical_digest(format, right).unwrap(),
        "{context}: canonical digest"
    );
}

fn normative_diff_paths(format: Format, left: &str, right: &str) -> Vec<String> {
    canon::diff(format, left, right)
        .unwrap_or_else(|error| panic!("canon diff failed: {error}"))
        .normative_differences()
        .map(|difference| difference.path.clone())
        .collect()
}

// ---------------------------------------------------------------------------
// Plan hydrate/emit lanes
// ---------------------------------------------------------------------------

fn scalar_row(wire: &str, attribute: &str, builtin: BuiltinType, collection: bool) -> KvRow {
    KvRow::Scalar {
        wire: wire.into(),
        attribute: attribute.into(),
        scalar_type: ScalarType::Builtin(builtin),
        collection,
        absent_action: AbsentAction::Set,
        default: None,
        empty_collection_default: false,
        render_nil: RenderNil::Omit,
        render_empty: RenderNil::Omit,
        custom: None,
        render_default: false,
        value_map: None,

        when_attribute: Default::default(),
        unmatched: Default::default(),
    }
}

fn model_row(wire: &str, attribute: &str, plan: &str) -> KvRow {
    KvRow::Model {
        wire: wire.into(),
        attribute: attribute.into(),
        plan: plan.into(),
        child_register: None,
        polymorphic_map: None,
        scalar_members: Vec::new(),
        collection: false,
        absent_action: AbsentAction::Set,
        default: None,
        empty_collection_default: false,
        render_nil: RenderNil::Omit,
        render_empty: RenderNil::Omit,
        custom: None,
        render_default: false,
        value_map: None,

        when_attribute: Default::default(),
        unmatched: Default::default(),
    }
}

fn kv_plan_graph(format: PlanFormat) -> PlanGraph {
    let rows = vec![
        scalar_row("title", "title", BuiltinType::String, false),
        scalar_row("count", "count", BuiltinType::Integer, false),
        scalar_row("tags", "tags", BuiltinType::String, true),
        model_row("child", "child", "child@default"),
    ];
    let child_rows = vec![scalar_row("label", "label", BuiltinType::String, false)];
    let mut graph = PlanGraph::new();
    graph.insert(
        "record@default",
        Plan::kv(
            format,
            "Record@default",
            Some("default".into()),
            rows,
            Some(UnmappedRow {
                target: "extra".into(),
                claimed: BTreeSet::from([
                    "title".into(),
                    "count".into(),
                    "tags".into(),
                    "child".into(),
                ]),
            }),
        ),
    );
    graph.insert(
        "child@default",
        Plan::kv(
            format,
            "Child@default",
            Some("default".into()),
            child_rows,
            None,
        ),
    );
    graph.validate().unwrap();
    graph
}

fn parse_yaml_value(source: &str) -> Value {
    #[cfg(feature = "generator")]
    {
        let parsed: serde_json::Value = serde_yaml::from_str(source).unwrap();
        Value::from(parsed)
    }
    #[cfg(not(feature = "generator"))]
    {
        let _ = source;
        panic!("YAML lens tests require the generator feature (serde_yaml)")
    }
}

fn render_yaml_value(value: &Value) -> String {
    #[cfg(feature = "generator")]
    {
        serde_yaml::to_string(value).unwrap()
    }
    #[cfg(not(feature = "generator"))]
    {
        let _ = value;
        panic!("YAML lens tests require the generator feature (serde_yaml)")
    }
}

fn parse_document(format: PlanFormat, source: &str) -> Value {
    match format {
        PlanFormat::Json => Value::parse_json(source).unwrap(),
        PlanFormat::Yaml => parse_yaml_value(source),
        other => panic!("unsupported lens format: {other}"),
    }
}

fn render_document(format: PlanFormat, value: &Value) -> String {
    match format {
        PlanFormat::Json => value.to_json_string(),
        PlanFormat::Yaml => render_yaml_value(value),
        other => panic!("unsupported lens format: {other}"),
    }
}

struct KvLens {
    graph: PlanGraph,
    plan_id: &'static str,
    format: PlanFormat,
    canon_format: Format,
}

impl KvLens {
    fn new(format: PlanFormat, canon_format: Format) -> Self {
        Self {
            graph: kv_plan_graph(format),
            plan_id: "record@default",
            format,
            canon_format,
        }
    }

    fn get(&self, source: &str) -> HydratedDocument {
        let value = parse_document(self.format, source);
        Executor::new()
            .hydrate(&self.graph, self.plan_id, &value)
            .expect("plan hydrate")
    }

    fn put(&self, model: &HydratedDocument) -> String {
        let value = Executor::new()
            .emit(&self.graph, self.plan_id, model)
            .expect("plan emit");
        render_document(self.format, &value)
    }
}

fn set_root_string(model: &mut HydratedDocument, attribute: &str, value: &str) {
    model.set_root_field(
        attribute,
        FieldValue::Value(HydratedValue::Scalar(ScalarValue::Text {
            builtin: BuiltinType::String,
            value: value.into(),
        })),
    );
}

fn check_kv_lens_laws(lens: &KvLens, source: &str, label: &str) {
    let format = lens.canon_format;
    let edit_value = "Edited by canon lens";

    // GetPut: put(get(doc)) ≡ doc.
    let model = lens.get(source);
    let emitted = lens.put(&model);
    assert_same_canonical_identity(format, source, &emitted, &format!("{label} get_put"));

    // PutGet: get(put(model)) ≡ model, and the model re-emits identically.
    let reparsed = lens.get(&emitted);
    assert_eq!(reparsed, model, "{label} put_get model identity");
    let re_emitted = lens.put(&reparsed);
    assert_same_canonical_identity(
        format,
        &emitted,
        &re_emitted,
        &format!("{label} put_get re-emit"),
    );

    // PutPut: put(get(put(model))) ≡ put(model).
    let first = emitted;
    let second = lens.put(&lens.get(&first));
    assert_same_canonical_identity(format, &first, &second, &format!("{label} put_put"));

    // EditAwarePut: only the edited path changes, and it is projected.
    let mut edited_model = model.clone();
    set_root_string(&mut edited_model, "title", edit_value);
    let edited = lens.put(&edited_model);
    assert!(
        edited.contains(edit_value),
        "{label} edit missing from output: {edited}"
    );
    let reparsed_edited = lens.get(&edited);
    assert_eq!(
        reparsed_edited
            .root_node()
            .value("title")
            .and_then(HydratedValue::as_text),
        Some(edit_value),
        "{label} edited model survives get"
    );
    assert_eq!(
        lens.root_string(&reparsed_edited, "title").as_deref(),
        Some(edit_value),
        "{label} edited model re-reads"
    );
    let paths = normative_diff_paths(format, &first, &edited);
    assert!(
        !paths.is_empty(),
        "{label} edit-aware put reported no change"
    );
    assert!(
        paths.iter().all(|path| path.contains("title")),
        "{label} edit-aware put changed unexpected paths: {paths:?}"
    );
    let re_emitted_edit = lens.put(&reparsed_edited);
    assert_same_canonical_identity(
        format,
        &edited,
        &re_emitted_edit,
        &format!("{label} edit_aware_put re-emit"),
    );

    // ComplementStability: unmapped extras survive the edit and re-emit.
    let extra = reparsed_edited
        .root_node()
        .value("extra")
        .and_then(HydratedValue::as_raw)
        .expect("unmapped extras are collected into the model");
    assert_eq!(
        extra.get("residue"),
        Some(&Value::string("keep-me")),
        "{label} residue token"
    );
    assert_eq!(
        extra.get("meta"),
        Some(&Value::object([("flag", Value::Bool(true))])),
        "{label} nested residue"
    );
    let stable = lens.put(&reparsed_edited);
    assert_same_canonical_identity(
        format,
        &edited,
        &stable,
        &format!("{label} complement_stability"),
    );
    let paths = normative_diff_paths(format, &first, &stable);
    assert!(
        paths.iter().all(|path| path.contains("title")),
        "{label} complement stability changed unexpected paths: {paths:?}"
    );
}

impl KvLens {
    fn root_string(&self, model: &HydratedDocument, attribute: &str) -> Option<String> {
        model
            .root_node()
            .value(attribute)
            .and_then(HydratedValue::as_text)
            .map(str::to_owned)
    }
}

const KV_JSON_SOURCE: &str = r#"{
  "title": "First",
  "count": "2",
  "tags": ["a", "b"],
  "child": {"label": "inner"},
  "residue": "keep-me",
  "meta": {"flag": true}
}"#;

#[cfg(feature = "generator")]
const KV_YAML_SOURCE: &str = "\
title: First
count: '2'
tags:
  - a
  - b
child:
  label: inner
residue: keep-me
meta:
  flag: true
";

#[test]
fn plan_kv_json_satisfies_get_put_put_get_put_put_edit_aware_and_complement() {
    let lens = KvLens::new(PlanFormat::Json, Format::Json);
    check_kv_lens_laws(&lens, KV_JSON_SOURCE, "plan/json");
}

#[cfg(feature = "generator")]
#[test]
fn plan_kv_yaml_satisfies_get_put_put_get_put_put_edit_aware_and_complement() {
    let lens = KvLens::new(PlanFormat::Yaml, Format::Yaml);
    check_kv_lens_laws(&lens, KV_YAML_SOURCE, "plan/yaml");
}

// ---------------------------------------------------------------------------
// Plan XML hydrate/emit lane
// ---------------------------------------------------------------------------

fn xml_plan_graph() -> PlanGraph {
    use lutaml_rs::plan::{Plan, XmlRow, XmlRowKind};

    let rows = vec![
        XmlRow {
            kind: XmlRowKind::Attribute,
            attribute: Some("id".into()),
            spelling: vec!["id".into()],
            value_type: Some(ScalarType::Builtin(BuiltinType::String)),
            ..XmlRow::default()
        },
        XmlRow {
            kind: XmlRowKind::Scalar,
            attribute: Some("title".into()),
            spelling: vec!["title".into()],
            value_type: Some(ScalarType::Builtin(BuiltinType::String)),
            ..XmlRow::default()
        },
        XmlRow {
            kind: XmlRowKind::Scalar,
            attribute: Some("count".into()),
            spelling: vec!["count".into()],
            value_type: Some(ScalarType::Builtin(BuiltinType::Integer)),
            ..XmlRow::default()
        },
        XmlRow {
            kind: XmlRowKind::CollectionNative,
            attribute: Some("tags".into()),
            spelling: vec!["tag".into()],
            value_type: Some(ScalarType::Builtin(BuiltinType::String)),
            ..XmlRow::default()
        },
        XmlRow {
            kind: XmlRowKind::Nested,
            attribute: Some("child".into()),
            spelling: vec!["child".into()],
            plan: Some("child@default".into()),
            ..XmlRow::default()
        },
    ];
    let child_rows = vec![XmlRow {
        kind: XmlRowKind::Scalar,
        attribute: Some("label".into()),
        spelling: vec!["label".into()],
        value_type: Some(ScalarType::Builtin(BuiltinType::String)),
        ..XmlRow::default()
    }];
    let mut graph = PlanGraph::new();
    graph.insert(
        "record@default",
        Plan::xml("Record@default", Some("default".into()), rows, None).with_root("record"),
    );
    graph.insert(
        "child@default",
        Plan::xml("Child@default", Some("default".into()), child_rows, None).with_root("child"),
    );
    graph.validate().unwrap();
    graph
}

fn xml_neutral_input() -> Value {
    Value::parse_json(
        r#"{
          "name": "record",
          "attributes": [{"name": "id", "value": "r1"}],
          "content": [
            {"name": "title", "content": ["First"]},
            {"name": "count", "content": ["2"]},
            {"name": "tag", "content": ["a"]},
            {"name": "tag", "content": ["b"]},
            {"name": "child", "content": [
              {"name": "label", "content": ["inner"]}
            ]}
          ]
        }"#,
    )
    .unwrap()
}

fn xml_escape_text(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn xml_escape_attr(text: &str) -> String {
    xml_escape_text(text)
        .replace('"', "&quot;")
        .replace('\n', "&#10;")
}

fn xml_local_name(name: &lutaml_rs::executor::XmlName) -> String {
    match &name.prefix {
        Some(prefix) if !prefix.is_empty() => format!("{prefix}:{}", name.local),
        _ => name.local.clone(),
    }
}

fn write_xml_element(element: &lutaml_rs::executor::XmlElement, out: &mut String) {
    let name = xml_local_name(&element.name);
    out.push('<');
    out.push_str(&name);
    for decl in &element.namespaces {
        match &decl.prefix {
            Some(prefix) => {
                out.push_str(&format!(
                    " xmlns:{prefix}=\"{}\"",
                    xml_escape_attr(&decl.uri)
                ));
            }
            None => {
                out.push_str(&format!(" xmlns=\"{}\"", xml_escape_attr(&decl.uri)));
            }
        }
    }
    for attribute in &element.attributes {
        out.push_str(&format!(
            " {}=\"{}\"",
            xml_local_name(&attribute.name),
            xml_escape_attr(&attribute.value)
        ));
    }
    if element.content.is_empty() {
        out.push_str("/>");
        return;
    }
    out.push('>');
    for node in &element.content {
        match node {
            XmlNode::Element(child) => write_xml_element(child, out),
            XmlNode::Text(text) => out.push_str(&xml_escape_text(text)),
            XmlNode::CData(text) => out.push_str(&format!("<![CDATA[{text}]]>")),
            XmlNode::Comment(text) => out.push_str(&format!("<!--{text}-->")),
            XmlNode::ProcessingInstruction { target, data } => {
                if data.is_empty() {
                    out.push_str(&format!("<?{target}?>"));
                } else {
                    out.push_str(&format!("<?{target} {data}?>"));
                }
            }
        }
    }
    out.push_str("</");
    out.push_str(&name);
    out.push('>');
}

fn neutral_xml_to_string(value: &Value) -> String {
    let document = XmlDocument::from_value(value).expect("neutral XML document");
    let mut out = String::new();
    write_xml_element(&document.root, &mut out);
    out
}

#[test]
fn plan_xml_satisfies_canonical_lens_laws() {
    let graph = xml_plan_graph();
    let executor = Executor::new();
    let neutral = xml_neutral_input();
    let source_xml = neutral_xml_to_string(&neutral);

    // GetPut: emit(hydrate(doc)) is canonically equivalent to doc.
    let model = executor
        .hydrate(&graph, "record@default", &neutral)
        .unwrap();
    let emitted_neutral = executor.emit(&graph, "record@default", &model).unwrap();
    let emitted_xml = neutral_xml_to_string(&emitted_neutral);
    assert_same_canonical_identity(Format::Xml, &source_xml, &emitted_xml, "plan/xml get_put");

    // PutGet: hydrate(emit(model)) is the same model.
    let reparsed = executor
        .hydrate(&graph, "record@default", &emitted_neutral)
        .unwrap();
    assert_eq!(reparsed, model, "plan/xml put_get model identity");
    let re_emitted =
        neutral_xml_to_string(&executor.emit(&graph, "record@default", &reparsed).unwrap());
    assert_same_canonical_identity(
        Format::Xml,
        &emitted_xml,
        &re_emitted,
        "plan/xml put_get re-emit",
    );

    // PutPut.
    let second_neutral = executor.emit(&graph, "record@default", &reparsed).unwrap();
    let second = neutral_xml_to_string(&second_neutral);
    assert_same_canonical_identity(Format::Xml, &emitted_xml, &second, "plan/xml put_put");

    // EditAwarePut: editing `title` projects and only `title` changes.
    let mut edited_model = model.clone();
    set_root_string(&mut edited_model, "title", "Edited by canon lens");
    let edited_neutral = executor
        .emit(&graph, "record@default", &edited_model)
        .unwrap();
    let edited_xml = neutral_xml_to_string(&edited_neutral);
    assert!(edited_xml.contains("Edited by canon lens"), "{edited_xml}");
    let reparsed_edited = executor
        .hydrate(&graph, "record@default", &edited_neutral)
        .unwrap();
    assert_eq!(
        reparsed_edited
            .root_node()
            .value("title")
            .and_then(HydratedValue::as_text),
        Some("Edited by canon lens")
    );
    let paths = normative_diff_paths(Format::Xml, &emitted_xml, &edited_xml);
    assert!(
        !paths.is_empty(),
        "plan/xml edit-aware put reported no change"
    );
    assert!(
        paths.iter().all(|path| path.contains("title")),
        "plan/xml edit-aware put changed unexpected paths: {paths:?}"
    );
}

#[test]
fn plan_xml_unmodeled_residue_is_a_documented_degradation_under_canon() {
    // XML plans rebuild emitted documents from mapped rows: unmodeled child
    // elements are not a represented complement. The fallback assertion is
    // that the mapped values still round-trip canonically while the residue
    // is dropped.
    let graph = xml_plan_graph();
    let executor = Executor::new();
    let mut neutral = xml_neutral_input();
    if let Value::Object(map) = &mut neutral {
        if let Some(Value::Array(content)) = map.get_mut("content") {
            content.push(Value::parse_json(r#"{"name":"extra","content":["residue"]}"#).unwrap());
        }
    }
    let source = neutral_xml_to_string(&neutral);
    assert!(source.contains("<extra>residue</extra>"), "{source}");
    let model = executor
        .hydrate(&graph, "record@default", &neutral)
        .unwrap();
    let emitted = neutral_xml_to_string(&executor.emit(&graph, "record@default", &model).unwrap());
    assert!(!emitted.contains("residue"), "{emitted}");
    assert!(!canon::equivalent(Format::Xml, &source, &emitted).unwrap());
    // Mapped content is unchanged: compare against the residue-free source.
    assert_same_canonical_identity(
        Format::Xml,
        &neutral_xml_to_string(&xml_neutral_input()),
        &emitted,
        "plan/xml residue fallback",
    );
}

// ---------------------------------------------------------------------------
// Portable runtime and executable LML codecs (generator feature)
// ---------------------------------------------------------------------------

#[cfg(feature = "generator")]
mod generator_surfaces {
    use super::*;
    use lutaml_rs::lml::{LmlRuntime, ModelFormat, ModelInstance, ModelValue};
    use lutaml_rs::portable::{MaterializeOptions, PortableDeclaration, PortableRuntime};
    use lutaml_rs::value::Value as DocValue;

    const MODEL_ID: &str = "Interop::Rec@default";
    const PORTABLE_FIXTURE: &str = include_str!("fixtures/ruby_portable_interop.json");

    fn portable_runtime() -> (PortableRuntime, Vec<String>) {
        let fixture: serde_json::Value = serde_json::from_str(PORTABLE_FIXTURE).unwrap();
        let bundle = serde_json::to_string(&fixture["bundle"]).unwrap();
        let declaration = PortableDeclaration::load_json(&bundle).unwrap();
        let runtime = PortableRuntime::new(declaration, MaterializeOptions::default()).unwrap();
        let outputs = fixture["outputs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|value| value.as_str().unwrap().to_owned())
            .collect();
        (runtime, outputs)
    }

    fn set_runtime_string(document: &mut HydratedDocument, attribute: &str, value: &str) {
        document.set_root_field(
            attribute,
            FieldValue::Value(HydratedValue::Scalar(ScalarValue::Text {
                builtin: BuiltinType::String,
                value: value.into(),
            })),
        );
    }

    #[test]
    fn portable_runtime_json_satisfies_canonical_lens_laws() {
        let (runtime, outputs) = portable_runtime();
        assert_eq!(outputs.len(), 3);
        for (index, source) in outputs.iter().enumerate() {
            let label = format!("portable/json#{index}");
            let model = runtime.hydrate_json(MODEL_ID, source).unwrap();
            let emitted = runtime.emit_json(&model).unwrap();
            assert_same_canonical_identity(
                Format::Json,
                source,
                &emitted,
                &format!("{label} get_put"),
            );

            let reparsed = runtime.hydrate_json(MODEL_ID, &emitted).unwrap();
            assert_eq!(reparsed, model, "{label} put_get model identity");
            let re_emitted = runtime.emit_json(&reparsed).unwrap();
            assert_same_canonical_identity(
                Format::Json,
                &emitted,
                &re_emitted,
                &format!("{label} put_put"),
            );
        }

        // EditAwarePut on the first record (which carries `label`).
        let source = &outputs[0];
        let model = runtime.hydrate_json(MODEL_ID, source).unwrap();
        let emitted = runtime.emit_json(&model).unwrap();
        let mut edited_model = model.clone();
        set_runtime_string(&mut edited_model, "label", "Edited by canon lens");
        let edited = runtime.emit_json(&edited_model).unwrap();
        assert!(edited.contains("Edited by canon lens"), "{edited}");
        let paths = normative_diff_paths(Format::Json, &emitted, &edited);
        assert!(!paths.is_empty(), "portable/json edit reported no change");
        assert!(
            paths.iter().all(|path| path.contains("label")),
            "portable/json edit changed unexpected paths: {paths:?}"
        );
        let reparsed = runtime.hydrate_json(MODEL_ID, &edited).unwrap();
        assert_eq!(
            reparsed
                .root_node()
                .value("label")
                .and_then(HydratedValue::as_text),
            Some("Edited by canon lens")
        );
        assert_eq!(
            runtime.emit_json(&reparsed).unwrap(),
            edited,
            "portable/json edited document re-emits"
        );
    }

    #[test]
    fn portable_runtime_yaml_shares_canonical_identity() {
        let (runtime, outputs) = portable_runtime();
        let source_json = &outputs[0];
        let value = DocValue::parse_json(source_json).unwrap();
        let source_yaml = serde_yaml::to_string(&value).unwrap();
        let model = runtime.hydrate(PlanFormat::Yaml, MODEL_ID, &value).unwrap();
        let emitted_value = runtime.emit(PlanFormat::Yaml, MODEL_ID, &model).unwrap();
        let emitted_yaml = serde_yaml::to_string(&emitted_value).unwrap();
        assert_same_canonical_identity(
            Format::Yaml,
            &source_yaml,
            &emitted_yaml,
            "portable/yaml get_put",
        );
        let reparsed = runtime
            .hydrate(PlanFormat::Yaml, MODEL_ID, &emitted_value)
            .unwrap();
        assert_eq!(reparsed, model, "portable/yaml put_get model identity");
        let re_emitted_value = runtime.emit(PlanFormat::Yaml, MODEL_ID, &reparsed).unwrap();
        let re_emitted_yaml = serde_yaml::to_string(&re_emitted_value).unwrap();
        assert_same_canonical_identity(
            Format::Yaml,
            &emitted_yaml,
            &re_emitted_yaml,
            "portable/yaml put_put",
        );
        // Canonical JSON identity is preserved alongside YAML.
        assert_eq!(
            canon::canonical_digest(Format::Json, source_json).unwrap(),
            canon::canonical_digest(Format::Json, &runtime.emit_json(&model).unwrap()).unwrap()
        );
    }

    const RECORD_LML: &str = r#"class Record {
  attribute id, String
  attribute title, String
  attribute count, Integer
  attribute tags, String { cardinality 0..n }
}

mapping xml Record {
  element "record"
  map_attribute "id" id
  map_element "title" title
  map_element "count" count
  map_element "tag" tags
}

mapping key_value Record {
  map "id" id
  map "title" title
  map "count" count
  map "tag" tags
}
"#;

    const RECORD_XML: &str =
        r#"<record id="r1"><title>First</title><count>2</count><tag>a</tag><tag>b</tag></record>"#;
    const RECORD_JSON: &str = r#"{"id":"r1","title":"First","count":2,"tag":["a","b"]}"#;
    const RECORD_YAML: &str = "\
id: r1
title: First
count: 2
tag:
  - a
  - b
";

    fn record_codec() -> (LmlRuntime, lutaml_rs::lml::ModelCodec) {
        let runtime = LmlRuntime::from_lml(RECORD_LML).unwrap();
        let codec = runtime.codec("Record").unwrap();
        (runtime, codec)
    }

    fn assert_lml_format_laws(
        codec: &lutaml_rs::lml::ModelCodec,
        format: ModelFormat,
        source: &str,
        label: &str,
    ) -> ModelInstance {
        let canon_format = Format::from_model_format(format).unwrap();
        let model = codec.from_format(format, source).unwrap();
        let emitted = codec.to_format(format, &model).unwrap();
        assert_same_canonical_identity(canon_format, source, &emitted, &format!("{label} get_put"));

        let reparsed = codec.from_format(format, &emitted).unwrap();
        assert_eq!(reparsed, model, "{label} put_get model identity");
        let re_emitted = codec.to_format(format, &reparsed).unwrap();
        assert_same_canonical_identity(
            canon_format,
            &emitted,
            &re_emitted,
            &format!("{label} put_put"),
        );

        // EditAwarePut: only the edited title path changes.
        let mut edited = model.clone();
        edited.set("title", ModelValue::string("Edited by canon lens"));
        let edited_output = codec.to_format(format, &edited).unwrap();
        assert!(
            edited_output.contains("Edited by canon lens"),
            "{label} edit not projected: {edited_output}"
        );
        let reparsed_edited = codec.from_format(format, &edited_output).unwrap();
        assert_eq!(
            reparsed_edited.get("title").and_then(ModelValue::as_str),
            Some("Edited by canon lens")
        );
        assert_eq!(reparsed_edited, edited, "{label} edited model survives get");
        let paths = normative_diff_paths(canon_format, &emitted, &edited_output);
        assert!(
            !paths.is_empty(),
            "{label} edit-aware put reported no change"
        );
        assert!(
            paths.iter().all(|path| path.contains("title")),
            "{label} edit-aware put changed unexpected paths: {paths:?}"
        );
        let re_emitted_edit = codec.to_format(format, &reparsed_edited).unwrap();
        assert_same_canonical_identity(
            canon_format,
            &edited_output,
            &re_emitted_edit,
            &format!("{label} edit_aware_put re-emit"),
        );
        model
    }

    #[test]
    fn lml_codecs_satisfy_canonical_lens_laws_and_cross_format_identity() {
        let (_runtime, codec) = record_codec();
        let from_xml = assert_lml_format_laws(&codec, ModelFormat::Xml, RECORD_XML, "lml/xml");
        let from_json = assert_lml_format_laws(&codec, ModelFormat::Json, RECORD_JSON, "lml/json");
        let from_yaml = assert_lml_format_laws(&codec, ModelFormat::Yaml, RECORD_YAML, "lml/yaml");

        assert_eq!(from_xml, from_json);
        assert_eq!(from_xml, from_yaml);

        // The same model emitted from documents parsed in different formats
        // shares one canonical identity per target format.
        for (format, model) in [
            (ModelFormat::Xml, &from_xml),
            (ModelFormat::Json, &from_json),
            (ModelFormat::Yaml, &from_yaml),
        ] {
            let canon_format = Format::from_model_format(format).unwrap();
            let emitted = codec.to_format(format, model).unwrap();
            let reference = codec.to_format(format, &from_xml).unwrap();
            assert_same_canonical_identity(
                canon_format,
                &emitted,
                &reference,
                &format!("lml cross-format {format}"),
            );
        }

        // Cross-format canonical JSON identity: XML and YAML sources encode
        // the same JSON canonical digest.
        let xml_to_json = codec.to_json(&from_xml).unwrap();
        let yaml_to_json = codec.to_json(&from_yaml).unwrap();
        assert_same_canonical_identity(
            Format::Json,
            &xml_to_json,
            &yaml_to_json,
            "lml json identity",
        );
    }
}
