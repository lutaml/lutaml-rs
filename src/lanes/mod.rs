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
        PlanFormat::Json | PlanFormat::Yaml => LaneFamily::Yeptris,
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
        PlanFormat::Json | PlanFormat::Yaml => cfg!(feature = "yaml"),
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
                "xml.spelling_row",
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
        PlanFormat::Json | PlanFormat::Yaml => (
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
        PlanFormat::Hash => {
            let value = executor.emit(graph, plan_id, document)?;
            Ok(value.to_json_string().into_bytes())
        }
    }
}

/// Gate helper used by lane adapters before executing a plan.
pub fn gate_plan(plan: &Plan, bindings: &TypeBindings) -> Result<(), PlanError> {
    if let Some(refusal) = plan.refusals(bindings).into_iter().next() {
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
        match gate_plan(plan, executor.type_bindings()) {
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
