//! Explicit serialization lane orchestration over the plan wire.
//!
//! `lutaml-rs` orchestrates the lane family through their native kernels:
//! leptris-rs for XML, yeptris kernels for YAML/JSON, and teptris for TOML.
//! Lane crates are never absorbed; each format resolves to one explicit lane
//! adapter, compiled in as an opt-in feature and probed through
//! [`capability`]. Lane selection is never environment-driven: the plan's
//! format chooses the lane, and shapes a lane cannot execute refuse through
//! the plan refusal gates so the host can fall back to the Ruby path.

pub mod convert;
pub mod engine;
#[cfg(feature = "leptris")]
pub mod leptris_lane;
#[cfg(feature = "toml")]
pub mod toml_lane;
#[cfg(feature = "yaml")]
pub mod yeptris_lane;
#[cfg(feature = "yaml")]
#[allow(dead_code)]
pub(crate) mod yaml_runtime {
    include!("../codecs/yaml_runtime.rs.txt");
}

use crate::contracts::TypeBindings;
#[allow(unused_imports)]
use crate::executor::{EmissionLane, ExecutionError, Executor, HydrationLane};
use crate::plan::{Plan, PlanError, PlanFormat, PlanGraph, Refusal};
use crate::value::Value;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// The lane family that owns a format.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LaneFamily {
    Leptris,
    Yeptris,
    Teptris,
    Host,
}

impl LaneFamily {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Leptris => "leptris",
            Self::Yeptris => "yeptris",
            Self::Teptris => "teptris",
            Self::Host => "host",
        }
    }
}

/// The lane owning a plan format.
pub fn family_for(format: PlanFormat) -> LaneFamily {
    match format {
        PlanFormat::Xml => LaneFamily::Leptris,
        PlanFormat::Json | PlanFormat::Yaml | PlanFormat::Jsonl | PlanFormat::Yamls => {
            LaneFamily::Yeptris
        }
        PlanFormat::Toml => LaneFamily::Teptris,
        PlanFormat::Hash => LaneFamily::Host,
    }
}

/// A capability probe for one format's lane. `available` reports whether the
/// lane feature is compiled into this build; `supported_rows` document the
/// executable vocabulary and `refused_shapes` list the stable named refusal
/// clauses (no environment variable participates in the decision).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct LaneCapability {
    pub format: PlanFormat,
    pub family: LaneFamily,
    pub lane: &'static str,
    pub available: bool,
    pub kind: &'static str,
    pub supported_rows: Vec<&'static str>,
    pub refused_shapes: Vec<&'static str>,
}

impl LaneCapability {
    /// Whether this lane advertises support for a compiled row kind.
    pub fn supports_row(&self, row: &str) -> bool {
        self.supported_rows.contains(&row)
    }

    /// Whether this lane refuses a named clause.
    pub fn refuses(&self, clause: crate::plan::RefusalClause) -> bool {
        self.refused_shapes.contains(&clause.as_str())
    }
}

/// Probe every format's lane.
pub fn capabilities() -> Vec<LaneCapability> {
    [
        PlanFormat::Xml,
        PlanFormat::Json,
        PlanFormat::Yaml,
        PlanFormat::Yamls,
        PlanFormat::Jsonl,
        PlanFormat::Toml,
        PlanFormat::Hash,
    ]
    .into_iter()
    .map(capability)
    .collect()
}

/// Probe one format's lane.
pub fn capability(format: PlanFormat) -> LaneCapability {
    let family = family_for(format);
    let available = match format {
        PlanFormat::Xml => cfg!(feature = "leptris"),
        PlanFormat::Json | PlanFormat::Yaml | PlanFormat::Yamls | PlanFormat::Jsonl => {
            cfg!(feature = "yaml")
        }
        PlanFormat::Toml => cfg!(feature = "toml"),
        PlanFormat::Hash => true,
    };
    let (kind, supported_rows, refused_shapes) = match format {
        PlanFormat::Xml => (
            "xml-plan",
            vec![
                "scalar",
                "collection_native",
                "spelling",
                "nested",
                "ordered_deferred",
                "raw",
                "content",
                "content_deferred",
                "attribute",
            ],
            vec![
                "xml.collection_cb_row",
                "xml.child_deferred_row",
                "xml.custom_method_row",
                "xml.polymorphic_row",
                "xml.wildcard_any_row",
                "xml.instance_dependent_spelling",
                "xml.ordered_without_element_order",
                "xml.ordered_deferred_without_element_order",
                "xml.row_not_serializable",
                "xml.attribute_row_kind",
                "xml.attribute_row_misplaced",
                "xml.unbound_custom_type",
                "xml.unsupported_row",
            ],
        ),
        PlanFormat::Json | PlanFormat::Yaml | PlanFormat::Yamls | PlanFormat::Jsonl => (
            "kv-plan",
            vec!["scalar", "model", "child_map", "unmapped"],
            vec![
                "kv.custom_method",
                "kv.unbound_custom_type",
                "kv.runtime_value_map_override",
                "kv.value_map_unsupported",
                "kv.value_map_non_scalar",
                "kv.child_map_singular",
                "kv.child_map_missing_plan",
            ],
        ),
        PlanFormat::Toml => (
            "kv-plan",
            vec!["scalar", "model", "child_map", "unmapped"],
            vec![
                "kv.custom_method",
                "kv.unbound_custom_type",
                "kv.runtime_value_map_override",
                "kv.value_map_unsupported",
                "kv.value_map_non_scalar",
                "kv.child_map_singular",
                "kv.child_map_missing_plan",
                "kv.null_default",
                "kv.render_nil_as_nil",
                "kv.render_empty_as_nil",
            ],
        ),
        PlanFormat::Hash => (
            "kv-plan",
            vec!["scalar", "model", "child_map", "unmapped"],
            vec![
                "kv.custom_method",
                "kv.unbound_custom_type",
                "kv.runtime_value_map_override",
                "kv.value_map_unsupported",
                "kv.value_map_non_scalar",
                "kv.child_map_singular",
                "kv.child_map_missing_plan",
            ],
        ),
    };
    LaneCapability {
        format,
        family,
        lane: family.as_str(),
        available,
        kind,
        supported_rows,
        refused_shapes,
    }
}

/// Whether a format's native lane is compiled into this build.
pub fn is_available(format: PlanFormat) -> bool {
    capability(format).available
}

/// Additional refusal gates a specific lane imposes on a plan beyond the
/// shared plan gates (for example TOML's no-null contract).
pub fn lane_refusals(plan: &Plan, _bindings: &TypeBindings) -> Vec<Refusal> {
    let mut refusals = Vec::new();
    match plan.format {
        PlanFormat::Toml => {
            if let Some(rows) = plan.kv_rows() {
                for row in rows {
                    if row.render_nil() == crate::plan::RenderNil::AsNil {
                        refusals.push(Refusal::UnsupportedShape {
                            plan: plan.model.clone(),
                            detail: "toml has no null value (render_nil as_nil)".into(),
                            clause: crate::plan::RefusalClause::KvRenderNilAsNil,
                        });
                    }
                    if row.render_empty() == crate::plan::RenderNil::AsNil {
                        refusals.push(Refusal::UnsupportedShape {
                            plan: plan.model.clone(),
                            detail: "toml has no null value (render_empty as_nil)".into(),
                            clause: crate::plan::RefusalClause::KvRenderEmptyAsNil,
                        });
                    }
                    if let Some(Value::Null) = row.default_value() {
                        if row.absent_action() == Some(crate::plan::AbsentAction::Set) {
                            refusals.push(Refusal::UnsupportedShape {
                                plan: plan.model.clone(),
                                detail: "toml has no null default value".into(),
                                clause: crate::plan::RefusalClause::KvNullDefault,
                            });
                        }
                    }
                }
            }
        }
        PlanFormat::Xml => {
            refusals.extend(plan.xml_hydration_refusals(_bindings));
        }
        _ => {}
    }
    refusals
}

fn ensure_available(format: PlanFormat) -> Result<(), ExecutionError> {
    if is_available(format) {
        return Ok(());
    }
    Err(ExecutionError::LaneUnavailable {
        format,
        lane: family_for(format).as_str(),
    })
}

fn plan_format(graph: &PlanGraph, plan_id: &str) -> Result<PlanFormat, ExecutionError> {
    graph
        .plan(plan_id)
        .map(|plan| plan.format)
        .ok_or_else(|| ExecutionError::UnknownPlan {
            plan_id: plan_id.to_owned(),
        })
}

/// Hydrate lane-native bytes through the plan wire.
pub fn hydrate_lane(
    executor: &Executor,
    graph: &PlanGraph,
    plan_id: &str,
    input: &[u8],
) -> Result<crate::executor::HydratedDocument, ExecutionError> {
    let format = plan_format(graph, plan_id)?;
    ensure_available(format)?;
    match format {
        PlanFormat::Xml => {
            #[cfg(feature = "leptris")]
            {
                leptris_lane::LeptrisLane.hydrate_bytes(executor, graph, plan_id, input)
            }
            #[cfg(not(feature = "leptris"))]
            {
                let _ = input;
                Err(ExecutionError::LaneUnavailable {
                    format,
                    lane: "leptris",
                })
            }
        }
        PlanFormat::Json => {
            #[cfg(feature = "yaml")]
            {
                yeptris_lane::JsonLane.hydrate_bytes(executor, graph, plan_id, input)
            }
            #[cfg(not(feature = "yaml"))]
            {
                let _ = input;
                Err(ExecutionError::LaneUnavailable {
                    format,
                    lane: "yeptris",
                })
            }
        }
        PlanFormat::Yaml => {
            #[cfg(feature = "yaml")]
            {
                yeptris_lane::YamlLane.hydrate_bytes(executor, graph, plan_id, input)
            }
            #[cfg(not(feature = "yaml"))]
            {
                let _ = input;
                Err(ExecutionError::LaneUnavailable {
                    format,
                    lane: "yeptris",
                })
            }
        }
        PlanFormat::Toml => {
            #[cfg(feature = "toml")]
            {
                toml_lane::TomlLane.hydrate_bytes(executor, graph, plan_id, input)
            }
            #[cfg(not(feature = "toml"))]
            {
                let _ = input;
                Err(ExecutionError::LaneUnavailable {
                    format,
                    lane: "teptris",
                })
            }
        }
        PlanFormat::Jsonl | PlanFormat::Yamls => Err(ExecutionError::InvalidInput {
            detail: format!("format {format} is a stream; use hydrate_stream_lane"),
        }),
        PlanFormat::Hash => {
            let value = Value::parse_json(std::str::from_utf8(input).map_err(|error| {
                ExecutionError::InvalidInput {
                    detail: error.to_string(),
                }
            })?)
            .map_err(|error| ExecutionError::InvalidInput {
                detail: error.to_string(),
            })?;
            executor.hydrate(graph, plan_id, &value)
        }
    }
}

/// Emit a hydrated document to lane-native bytes through the plan wire.
pub fn emit_lane(
    executor: &Executor,
    graph: &PlanGraph,
    plan_id: &str,
    document: &crate::executor::HydratedDocument,
) -> Result<Vec<u8>, ExecutionError> {
    let format = plan_format(graph, plan_id)?;
    ensure_available(format)?;
    match format {
        PlanFormat::Xml => {
            #[cfg(feature = "leptris")]
            {
                leptris_lane::LeptrisLane.emit_bytes(executor, graph, plan_id, document)
            }
            #[cfg(not(feature = "leptris"))]
            {
                let _ = document;
                Err(ExecutionError::LaneUnavailable {
                    format,
                    lane: "leptris",
                })
            }
        }
        PlanFormat::Json => {
            #[cfg(feature = "yaml")]
            {
                yeptris_lane::JsonLane.emit_bytes(executor, graph, plan_id, document)
            }
            #[cfg(not(feature = "yaml"))]
            {
                let _ = document;
                Err(ExecutionError::LaneUnavailable {
                    format,
                    lane: "yeptris",
                })
            }
        }
        PlanFormat::Yaml => {
            #[cfg(feature = "yaml")]
            {
                yeptris_lane::YamlLane.emit_bytes(executor, graph, plan_id, document)
            }
            #[cfg(not(feature = "yaml"))]
            {
                let _ = document;
                Err(ExecutionError::LaneUnavailable {
                    format,
                    lane: "yeptris",
                })
            }
        }
        PlanFormat::Toml => {
            #[cfg(feature = "toml")]
            {
                toml_lane::TomlLane.emit_bytes(executor, graph, plan_id, document)
            }
            #[cfg(not(feature = "toml"))]
            {
                let _ = document;
                Err(ExecutionError::LaneUnavailable {
                    format,
                    lane: "teptris",
                })
            }
        }
        PlanFormat::Jsonl | PlanFormat::Yamls => Err(ExecutionError::InvalidInput {
            detail: format!("format {format} is a stream; use emit_stream_lane"),
        }),
        PlanFormat::Hash => {
            let value = executor.emit(graph, plan_id, document)?;
            Ok(value.to_json_string().into_bytes())
        }
    }
}

/// Hydrate every document of a stream plan (`jsonl`, `yamls`); single-document
/// formats operate on their one document. Malformed stream lines/documents are
/// skipped and reported through `warn` (Ruby's adapter warning contract).
pub fn hydrate_stream_lane(
    executor: &Executor,
    graph: &PlanGraph,
    plan_id: &str,
    input: &[u8],
) -> Result<Vec<crate::executor::HydratedDocument>, ExecutionError> {
    hydrate_stream_lane_with(executor, graph, plan_id, input, &mut |_| {})
}

/// [`hydrate_stream_lane`] with a warning sink.
pub fn hydrate_stream_lane_with(
    executor: &Executor,
    graph: &PlanGraph,
    plan_id: &str,
    input: &[u8],
    warn: &mut dyn FnMut(&str),
) -> Result<Vec<crate::executor::HydratedDocument>, ExecutionError> {
    let format = plan_format(graph, plan_id)?;
    ensure_available(format)?;
    match format {
        PlanFormat::Jsonl => {
            gate_lane(executor, graph, plan_id, crate::host::HostDirection::Read)?;
            let text =
                std::str::from_utf8(input).map_err(|error| ExecutionError::InvalidInput {
                    detail: error.to_string(),
                })?;
            let mut documents = Vec::new();
            for line in text.split('\n') {
                if line.trim().is_empty() {
                    continue;
                }
                let value = match Value::parse_json(line) {
                    Ok(value) => value,
                    Err(error) => {
                        warn(&format!("Skipping invalid line: {error}"));
                        continue;
                    }
                };
                documents.push(executor.hydrate(graph, plan_id, &value)?);
            }
            Ok(documents)
        }
        PlanFormat::Yamls => {
            #[cfg(feature = "yaml")]
            {
                gate_lane(executor, graph, plan_id, crate::host::HostDirection::Read)?;
                let (documents, warnings) = yaml_runtime::yaml11_parse_stream(input)
                    .map_err(|detail| ExecutionError::InvalidInput { detail })?;
                for warning in warnings {
                    warn(&warning);
                }
                let mut hydrated = Vec::with_capacity(documents.len());
                for document in documents {
                    if document.is_null() {
                        continue;
                    }
                    hydrated.push(executor.hydrate(graph, plan_id, &Value::from(document))?);
                }
                Ok(hydrated)
            }
            #[cfg(not(feature = "yaml"))]
            {
                let _ = (input, warn);
                Err(ExecutionError::LaneUnavailable {
                    format,
                    lane: "yeptris",
                })
            }
        }
        _ => Ok(vec![hydrate_lane(executor, graph, plan_id, input)?]),
    }
}

/// Emit documents through a stream plan (`jsonl`, `yamls`); single-document
/// formats require one document.
pub fn emit_stream_lane(
    executor: &Executor,
    graph: &PlanGraph,
    plan_id: &str,
    documents: &[crate::executor::HydratedDocument],
) -> Result<Vec<u8>, ExecutionError> {
    let format = plan_format(graph, plan_id)?;
    ensure_available(format)?;
    match format {
        PlanFormat::Jsonl => {
            gate_lane(executor, graph, plan_id, crate::host::HostDirection::Write)?;
            let mut lines = Vec::with_capacity(documents.len());
            for document in documents {
                let value = executor.emit(graph, plan_id, document)?;
                let value = ruby_stream_value(graph, plan_id, value);
                lines.push(value.to_json_string());
            }
            Ok(lines.join("\n").into_bytes())
        }
        PlanFormat::Yamls => {
            #[cfg(feature = "yaml")]
            {
                gate_lane(executor, graph, plan_id, crate::host::HostDirection::Write)?;
                let mut out = String::new();
                for (index, document) in documents.iter().enumerate() {
                    let value = executor.emit(graph, plan_id, document)?;
                    let value = ruby_stream_value(graph, plan_id, value);
                    let json: serde_json::Value = value.into();
                    let mut text = yaml_runtime::yaml_psych_dump(&json)
                        .map_err(|detail| ExecutionError::InvalidInput { detail })?;
                    if text.ends_with('\n') {
                        text.pop();
                    }
                    if index > 0 {
                        out.push('\n');
                    }
                    out.push_str(&text);
                }
                Ok(out.into_bytes())
            }
            #[cfg(not(feature = "yaml"))]
            {
                let _ = documents;
                Err(ExecutionError::LaneUnavailable {
                    format,
                    lane: "yeptris",
                })
            }
        }
        _ => {
            if documents.len() != 1 {
                return Err(ExecutionError::InvalidInput {
                    detail: format!(
                        "format {format} is single-document; got {} documents",
                        documents.len()
                    ),
                });
            }
            emit_lane(executor, graph, plan_id, &documents[0])
        }
    }
}

/// Ruby stream output writes numeric scalar rows as JSON/YAML numbers (the
/// plan executor keeps exact scalars as text for the portable boundary).
pub(crate) fn ruby_stream_value(graph: &PlanGraph, plan_id: &str, value: Value) -> Value {
    let Some(plan) = graph.plan(plan_id) else {
        return value;
    };
    let Some(rows) = plan.kv_rows() else {
        return value;
    };
    let Value::Object(map) = value else {
        return value;
    };
    let mut out = crate::value::ObjectMap::new();
    for (key, item) in map.into_entries() {
        let row = rows.iter().find(|row| row.wire() == Some(key.as_str()));
        let item = match row {
            Some(crate::plan::KvRow::Scalar {
                scalar_type:
                    crate::plan::ScalarType::Builtin(
                        crate::contracts::BuiltinType::Integer
                        | crate::contracts::BuiltinType::PositiveInteger
                        | crate::contracts::BuiltinType::NonNegativeInteger
                        | crate::contracts::BuiltinType::Float,
                    ),
                collection,
                ..
            }) => {
                let convert = |value: Value| match value {
                    Value::String(text)
                        if serde_json::from_str::<serde_json::Value>(&text)
                            .is_ok_and(|parsed| parsed.is_number()) =>
                    {
                        Value::Number(text)
                    }
                    other => other,
                };
                if *collection {
                    match item {
                        Value::Array(items) => {
                            Value::Array(items.into_iter().map(convert).collect())
                        }
                        other => convert(other),
                    }
                } else {
                    convert(item)
                }
            }
            Some(crate::plan::KvRow::Model {
                plan: child_plan,
                collection,
                scalar_members,
                ..
            }) => {
                let child_plan = child_plan.to_owned();
                let scalar_members = scalar_members.as_deref().map(Vec::as_slice).unwrap_or(&[]);
                let convert = |item: Value| match item {
                    Value::Object(_) => ruby_stream_value(graph, &child_plan, item),
                    other if !scalar_members.is_empty() => {
                        let member = crate::plan::select_scalar_member(scalar_members, &other);
                        match member {
                            crate::plan::ScalarType::Builtin(
                                crate::contracts::BuiltinType::Integer
                                | crate::contracts::BuiltinType::PositiveInteger
                                | crate::contracts::BuiltinType::NonNegativeInteger
                                | crate::contracts::BuiltinType::Float,
                            ) => match other {
                                Value::String(text)
                                    if serde_json::from_str::<serde_json::Value>(&text)
                                        .is_ok_and(|parsed| parsed.is_number()) =>
                                {
                                    Value::Number(text)
                                }
                                other => other,
                            },
                            _ => other,
                        }
                    }
                    other => other,
                };
                if *collection {
                    match item {
                        Value::Array(items) => {
                            Value::Array(items.into_iter().map(convert).collect())
                        }
                        other => convert(other),
                    }
                } else {
                    convert(item)
                }
            }
            _ => item,
        };
        out.insert(key, item);
    }
    Value::Object(out)
}

/// Gate helper used by lane adapters before executing a plan.
pub fn gate_plan(plan: &Plan, bindings: &TypeBindings) -> Result<(), PlanError> {
    gate_plan_with_host(plan, bindings, None, crate::host::HostDirection::Read)
}

/// Gate helper for one execution phase with an optional host bridge: a
/// key-value custom hook slot handled by the bridge passes, while unhandled
/// hooks and every other refusal stay.
pub fn gate_plan_with_host(
    plan: &Plan,
    bindings: &TypeBindings,
    host: Option<&dyn crate::host::HostBridge>,
    phase: crate::host::HostDirection,
) -> Result<(), PlanError> {
    if let Some(refusal) = plan
        .refusals_with_host(bindings, host, phase)
        .into_iter()
        .next()
    {
        return Err(PlanError::Refused(refusal));
    }
    if let Some(refusal) = lane_refusals(plan, bindings).into_iter().next() {
        return Err(PlanError::Refused(refusal));
    }
    Ok(())
}

/// Gate every plan reachable from `plan_id` before touching lane bytes.
#[allow(dead_code)]
pub(crate) fn gate_lane(
    executor: &Executor,
    graph: &PlanGraph,
    plan_id: &str,
    phase: crate::host::HostDirection,
) -> Result<(), ExecutionError> {
    graph.validate().map_err(ExecutionError::Plan)?;
    let mut seen = BTreeSet::new();
    let mut queue = vec![plan_id.to_owned()];
    while let Some(id) = queue.pop() {
        if !seen.insert(id.clone()) {
            continue;
        }
        let plan = graph.plan(&id).ok_or_else(|| ExecutionError::UnknownPlan {
            plan_id: id.clone(),
        })?;
        match gate_plan_with_host(
            plan,
            executor.type_bindings(),
            executor.host_bridge(),
            phase,
        ) {
            Ok(()) => {}
            Err(PlanError::Refused(refusal)) => {
                return Err(ExecutionError::Refusal(refusal));
            }
            Err(other) => return Err(ExecutionError::Plan(other)),
        }
        for referenced in plan.referenced_plans() {
            queue.push(referenced);
        }
    }
    Ok(())
}
