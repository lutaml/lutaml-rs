//! TOML key-value plan lane through the teptris kernel.

use super::convert::{from_teptris, to_teptris};
use super::gate_lane;
use crate::contracts::BuiltinType;
use crate::executor::{EmissionLane, ExecutionError, Executor, HydratedDocument, HydrationLane};
use crate::plan::{KvRow, PlanFormat, PlanGraph, ScalarType};
use crate::value::{ObjectMap, Value};

fn invalid(error: impl ToString) -> ExecutionError {
    ExecutionError::InvalidInput {
        detail: error.to_string(),
    }
}

fn fallback(plan_id: &str, detail: impl Into<String>) -> ExecutionError {
    ExecutionError::Fallback {
        plan_id: plan_id.to_owned(),
        detail: detail.into(),
    }
}

/// The TOML lane (teptris load/dump kernels).
#[derive(Clone, Copy, Debug, Default)]
pub struct TomlLane;

impl HydrationLane for TomlLane {
    fn format(&self) -> PlanFormat {
        PlanFormat::Toml
    }

    fn family(&self) -> &'static str {
        "teptris"
    }

    fn hydrate_bytes(
        &self,
        executor: &Executor,
        graph: &PlanGraph,
        plan_id: &str,
        input: &[u8],
    ) -> Result<HydratedDocument, ExecutionError> {
        gate_lane(executor, graph, plan_id, crate::host::HostDirection::Read)?;
        let lane_value = teptris::loads(input).map_err(invalid)?;
        let neutral = from_teptris(&lane_value).map_err(|detail| fallback(plan_id, detail))?;
        executor.hydrate(graph, plan_id, &neutral)
    }
}

impl EmissionLane for TomlLane {
    fn format(&self) -> PlanFormat {
        PlanFormat::Toml
    }

    fn family(&self) -> &'static str {
        "teptris"
    }

    fn emit_bytes(
        &self,
        executor: &Executor,
        graph: &PlanGraph,
        plan_id: &str,
        document: &HydratedDocument,
    ) -> Result<Vec<u8>, ExecutionError> {
        gate_lane(executor, graph, plan_id, crate::host::HostDirection::Write)?;
        let neutral = executor.emit(graph, plan_id, document)?;
        let neutral = toml_serialize_scalars(graph, plan_id, neutral);
        let lane_value = to_teptris(&neutral).map_err(|detail| fallback(plan_id, detail))?;
        let text = teptris::dump(&lane_value).map_err(invalid)?;
        Ok(text.into_bytes())
    }
}

/// Apply the Ruby TOML scalar serializers to an already-emitted neutral
/// document. Shared by full lane emission and delta rendering so both render
/// bytes identically.
pub fn serialize_document(graph: &PlanGraph, plan_id: &str, value: Value) -> Value {
    toml_serialize_scalars(graph, plan_id, value)
}

/// Apply the Ruby TOML type serializers: booleans render as the strings
/// `"true"`/`"false"` and symbols as `":name:"` for scalar attributes.
/// Hash-typed values keep their native TOML scalars.
fn toml_serialize_scalars(graph: &PlanGraph, plan_id: &str, value: Value) -> Value {
    let Some(plan) = graph.plan(plan_id) else {
        return value;
    };
    let Some(rows) = plan.kv_rows() else {
        return value;
    };
    let Value::Object(map) = value else {
        return value;
    };
    let root_child_plan = rows.iter().find_map(|row| match row {
        KvRow::ChildMap {
            root: true,
            plan: Some(plan),
            ..
        } => Some(plan.as_str()),
        _ => None,
    });
    if let Some(child_plan) = root_child_plan {
        let entries = map
            .into_entries()
            .into_iter()
            .map(|(key, entry)| (key, serialize_child_entry(graph, child_plan, entry)))
            .collect::<Vec<_>>();
        return Value::Object(ObjectMap::from_pairs(entries));
    }
    let mut out = ObjectMap::new();
    for (key, item) in map.into_entries() {
        let row = rows.iter().find(|row| row.wire() == Some(key.as_str()));
        let item = match row {
            Some(KvRow::Scalar {
                scalar_type,
                collection,
                ..
            }) => serialize_scalar_value(scalar_type, *collection, item),
            Some(KvRow::Model {
                plan,
                collection,
                scalar_members,
                ..
            }) => {
                let scalar_members = scalar_members.as_deref().map(Vec::as_slice).unwrap_or(&[]);
                serialize_model_value(graph, plan.as_str(), scalar_members, *collection, item)
            }
            Some(KvRow::ChildMap {
                plan: Some(plan), ..
            }) => serialize_child_map_value(graph, plan.as_str(), item),
            _ => item,
        };
        out.insert(key, item);
    }
    Value::Object(out)
}

fn serialize_model_value(
    graph: &PlanGraph,
    plan: &str,
    scalar_members: &[ScalarType],
    collection: bool,
    value: Value,
) -> Value {
    let convert = |item: Value| {
        if matches!(item, Value::Object(_)) {
            toml_serialize_scalars(graph, plan, item)
        } else if !scalar_members.is_empty() {
            let member = crate::plan::select_scalar_member(scalar_members, &item);
            serialize_scalar_item(member, item)
        } else {
            item
        }
    };
    match value {
        Value::Array(items) if collection => Value::Array(items.into_iter().map(convert).collect()),
        other => convert(other),
    }
}

fn serialize_child_map_value(graph: &PlanGraph, child_plan: &str, value: Value) -> Value {
    let Value::Object(map) = value else {
        return value;
    };
    let entries = map
        .into_entries()
        .into_iter()
        .map(|(key, entry)| (key, serialize_child_entry(graph, child_plan, entry)))
        .collect::<Vec<_>>();
    Value::Object(ObjectMap::from_pairs(entries))
}

fn serialize_child_entry(graph: &PlanGraph, child_plan: &str, entry: Value) -> Value {
    if matches!(entry, Value::Object(_)) {
        toml_serialize_scalars(graph, child_plan, entry)
    } else {
        entry
    }
}

fn serialize_scalar_value(scalar_type: &ScalarType, collection: bool, value: Value) -> Value {
    if collection {
        match value {
            Value::Array(items) => Value::Array(
                items
                    .into_iter()
                    .map(|item| serialize_scalar_item(scalar_type, item))
                    .collect(),
            ),
            other => serialize_scalar_item(scalar_type, other),
        }
    } else {
        serialize_scalar_item(scalar_type, value)
    }
}

fn serialize_scalar_item(scalar_type: &ScalarType, value: Value) -> Value {
    match scalar_type {
        ScalarType::Builtin(BuiltinType::Boolean) => match value {
            Value::Bool(flag) => Value::String(flag.to_string()),
            other => other,
        },
        ScalarType::Builtin(BuiltinType::Symbol) => match value {
            Value::String(text)
                if !(text.len() >= 3 && text.starts_with(':') && text.ends_with(':')) =>
            {
                Value::String(format!(":{text}:"))
            }
            other => other,
        },
        _ => value,
    }
}
