//! Editing parity surfaces shared by the graph kernel and the plan executor.
//!
//! This module names the incremental delta-put refusals and the complement
//! residue transitions that remain unsupported. The executable delta-put
//! implementations live on [`crate::executor::Executor`] (plan documents)
//! and [`crate::graph::InstanceGraph`] (graph snapshots); both return
//! [`DeltaError`] carrying a stable named clause from this module.

pub mod patch;

use crate::executor::{Executor, HydratedDocument};
use crate::plan::{KvRow, PlanGraph};
use crate::value::Value;
use std::collections::BTreeSet;
use std::fmt;

/// Base refusal clause for delta put on a shape without incremental support.
pub const DELTA_UNSUPPORTED: &str = "edit.delta_unsupported";
/// A plan row uses a custom serialization method.
pub const DELTA_CUSTOM_METHOD_UNSUPPORTED: &str = "edit.delta_custom_method_unsupported";
/// A plan row carries a scalar value map.
pub const DELTA_VALUE_MAP_UNSUPPORTED: &str = "edit.delta_value_map_unsupported";
/// A plan row is a keyed/root child-map collection.
pub const DELTA_CHILD_MAP_UNSUPPORTED: &str = "edit.delta_child_map_unsupported";
/// A plan carries an unmapped catch-all row.
pub const DELTA_UNMAPPED_UNSUPPORTED: &str = "edit.delta_unmapped_unsupported";
/// The previous graph snapshot schema differs from the current schema.
pub const DELTA_SCHEMA_CHANGED: &str = "edit.delta_schema_changed";
/// Complement residue tokens cannot be reordered or moved between nodes.
pub const RESIDUE_MOVE_UNSUPPORTED: &str = "edit.residue_move_unsupported";
/// Removing a node discards the residue tokens attached to that node.
pub const RESIDUE_NODE_REMOVAL: &str = "edit.residue_node_removal";

/// Named refusal clauses for editing surfaces outside this crate's executable
/// implementation. Filter/glob/deep-wildcard path queries live in
/// [`crate::graph::query`], the `Path::Patch` wire lives in
/// [`patch`], and host bindings expose delta put through the portable wasm
/// runtime and the graph wasm surface; no refusal clause covers them.
pub const UNSUPPORTED_SURFACES: &[(&str, &str)] = &[];

/// Look up the named refusal clause for an editing surface key.
pub fn unsupported_clause(surface: &str) -> Option<&'static str> {
    UNSUPPORTED_SURFACES
        .iter()
        .find(|(key, _)| *key == surface)
        .map(|(_, clause)| *clause)
}

/// A deterministic delta-put refusal naming the unsupported capability.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeltaError {
    pub clause: String,
    pub message: String,
}

impl DeltaError {
    pub fn new(clause: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            clause: clause.into(),
            message: message.into(),
        }
    }

    pub fn unsupported(message: impl Into<String>) -> Self {
        Self::new(DELTA_UNSUPPORTED, message)
    }

    /// The stable named refusal clause.
    pub fn clause(&self) -> &str {
        &self.clause
    }
}

impl fmt::Display for DeltaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.clause, self.message)
    }
}

impl std::error::Error for DeltaError {}

/// Validate that a plan and every reachable child plan use shapes supported
/// by incremental delta put. Unsupported shapes refuse with a named clause
/// instead of silently falling back or emitting a partial document.
pub fn validate_plan_delta_support(graph: &PlanGraph, plan_id: &str) -> Result<(), DeltaError> {
    let mut stack = vec![plan_id.to_owned()];
    let mut seen = BTreeSet::new();
    while let Some(current) = stack.pop() {
        if !seen.insert(current.clone()) {
            continue;
        }
        let plan = graph.plan(&current).ok_or_else(|| {
            DeltaError::unsupported(format!("delta put requires a known plan, got {current}"))
        })?;
        if !plan.format.is_kv() {
            return Err(DeltaError::new(
                DELTA_UNSUPPORTED,
                format!(
                    "delta put is not compiled for the {} lane ({}_lane_not_compiled_for_delta)",
                    plan.format, plan.format
                ),
            ));
        }
        if plan.unmapped_row().is_some() {
            return Err(DeltaError::new(
                DELTA_UNMAPPED_UNSUPPORTED,
                format!("plan {current} carries an unmapped catch-all row"),
            ));
        }
        let rows = plan.kv_rows().ok_or_else(|| {
            DeltaError::unsupported(format!("plan {current} has no key-value rows"))
        })?;
        for row in rows {
            if row.custom().is_some() {
                return Err(DeltaError::new(
                    DELTA_CUSTOM_METHOD_UNSUPPORTED,
                    format!("plan {current} uses a custom serialization method"),
                ));
            }
            if row.value_map().is_some() {
                return Err(DeltaError::new(
                    DELTA_VALUE_MAP_UNSUPPORTED,
                    format!("plan {current} uses a scalar value map"),
                ));
            }
            match row {
                KvRow::ChildMap { .. } => {
                    return Err(DeltaError::new(
                        DELTA_CHILD_MAP_UNSUPPORTED,
                        format!("plan {current} uses a child-map (keyed collection) row"),
                    ));
                }
                KvRow::Unmapped { .. } => {
                    return Err(DeltaError::new(
                        DELTA_UNMAPPED_UNSUPPORTED,
                        format!("plan {current} uses an unmapped catch-all row"),
                    ));
                }
                KvRow::Model { plan, .. } => stack.push(plan.clone()),
                KvRow::Scalar { .. } => {}
            }
        }
    }
    Ok(())
}

/// Free-function form of [`Executor::delta_put`].
pub fn delta_put(
    executor: &Executor,
    graph: &PlanGraph,
    plan_id: &str,
    previous: &Value,
    document: &HydratedDocument,
) -> Result<Value, DeltaError> {
    executor.delta_put(graph, plan_id, previous, document)
}

/// Parse a previous JSON document and return the delta-put JSON bytes.
pub fn delta_put_json(
    executor: &Executor,
    graph: &PlanGraph,
    plan_id: &str,
    previous_json: &str,
    document: &HydratedDocument,
) -> Result<String, DeltaError> {
    let previous = Value::parse_json(previous_json)
        .map_err(|error| DeltaError::new(DELTA_UNSUPPORTED, error.to_string()))?;
    Ok(executor
        .delta_put(graph, plan_id, &previous, document)?
        .to_json_string())
}

/// Parse a previous JSON document and render the delta through the YAML lane
/// (yeptris), producing the same bytes as a full YAML lane emission.
#[cfg(feature = "yaml")]
pub fn delta_put_yaml(
    executor: &Executor,
    graph: &PlanGraph,
    plan_id: &str,
    previous_json: &str,
    document: &HydratedDocument,
) -> Result<String, DeltaError> {
    let previous = Value::parse_json(previous_json)
        .map_err(|error| DeltaError::new(DELTA_UNSUPPORTED, error.to_string()))?;
    let delta = executor.delta_put(graph, plan_id, &previous, document)?;
    let lane = crate::lanes::convert::to_yeptris(&delta)
        .map_err(|detail| DeltaError::new(DELTA_UNSUPPORTED, detail))?;
    yeptris::to_string(&lane).map_err(|error| DeltaError::new(DELTA_UNSUPPORTED, error.to_string()))
}

/// Parse a previous JSON document and render the delta through the TOML lane
/// (teptris), producing the same bytes as a full TOML lane emission.
#[cfg(feature = "toml")]
pub fn delta_put_toml(
    executor: &Executor,
    graph: &PlanGraph,
    plan_id: &str,
    previous_json: &str,
    document: &HydratedDocument,
) -> Result<String, DeltaError> {
    let previous = Value::parse_json(previous_json)
        .map_err(|error| DeltaError::new(DELTA_UNSUPPORTED, error.to_string()))?;
    let delta = executor.delta_put(graph, plan_id, &previous, document)?;
    let serialized = crate::lanes::toml_lane::serialize_document(graph, plan_id, delta);
    let lane = crate::lanes::convert::to_teptris(&serialized)
        .map_err(|detail| DeltaError::new(DELTA_UNSUPPORTED, detail))?;
    teptris::dump(&lane).map_err(|error| DeltaError::new(DELTA_UNSUPPORTED, error.to_string()))
}
