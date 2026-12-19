//! Explicit heap-frame-stack emission for the key-value lane.

use super::{
    ExecutionError, Executor, FieldValue, HydratedDocument, HydratedValue, NodeId, ScalarValue,
};
use crate::plan::{
    ChildMapPath, ChildMapPlan, KvRow, KvValueMap, Plan, PlanGraph, Refusal, RenderNil,
    ValueMapAction,
};
use crate::value::{ObjectMap, Value};
use std::collections::BTreeSet;

pub(super) enum EmitItem {
    Model(NodeId),
    Immediate(Value),
}

enum EmitPendingKind {
    Model,
    ChildMap(ChildMapPlan),
}

struct EmitPending {
    wire: String,
    collection: bool,
    root: bool,
    render_empty: RenderNil,
    kind: EmitPendingKind,
    items: Vec<EmitItem>,
    cursor: usize,
    built: Vec<Value>,
}

struct EmitFrame<'p, 'd> {
    node_id: NodeId,
    plan: &'p Plan,
    rows: &'p [KvRow],
    document: &'d HydratedDocument,
    row_index: usize,
    output: ObjectMap,
    pending: Option<EmitPending>,
}

enum EmitStep {
    NeedChild { node_id: NodeId },
    Complete(Value),
}

impl<'p, 'd> EmitFrame<'p, 'd> {
    fn new(
        plan: &'p Plan,
        node_id: NodeId,
        document: &'d HydratedDocument,
    ) -> Result<Self, ExecutionError> {
        let plan_id = document.node(node_id).plan_id.clone();
        let rows = plan
            .kv_rows()
            .ok_or_else(|| ExecutionError::UnsupportedRow {
                plan_id,
                detail: "plan has no key-value rows".into(),
            })?;
        Ok(Self {
            node_id,
            plan,
            rows,
            document,
            row_index: 0,
            output: ObjectMap::new(),
            pending: None,
        })
    }

    fn deliver_child(&mut self, value: Value) -> Result<(), ExecutionError> {
        let Some(pending) = self.pending.as_mut() else {
            return Err(ExecutionError::UnsupportedRow {
                plan_id: self.document.node(self.node_id).plan_id.clone(),
                detail: "child value delivered with no pending row".into(),
            });
        };
        pending.built.push(value);
        pending.cursor += 1;
        Ok(())
    }

    fn complete_pending(&mut self) -> Result<(), ExecutionError> {
        let Some(pending) = self.pending.take() else {
            return Ok(());
        };
        if pending.cursor < pending.items.len() {
            self.pending = Some(pending);
            return Ok(());
        }
        match pending.kind {
            EmitPendingKind::Model => {
                let value = if pending.collection {
                    Value::Array(pending.built)
                } else {
                    pending.built.into_iter().next().unwrap_or(Value::Null)
                };
                let is_empty =
                    pending.collection && matches!(&value, Value::Array(items) if items.is_empty());
                if let Some(value) = apply_render_empty(pending.render_empty, value, is_empty) {
                    self.output.insert(pending.wire, value);
                }
            }
            EmitPendingKind::ChildMap(plan) => {
                let mapped = transform_child_map(
                    &plan,
                    pending.built,
                    &self.document.node(self.node_id).plan_id,
                )?;
                if pending.root {
                    // A root mapping's keyed entries are the document root.
                    if let Value::Object(entries) = mapped {
                        for (key, value) in entries.entries() {
                            self.output.insert(key.clone(), value.clone());
                        }
                    }
                } else {
                    let is_empty = matches!(&mapped, Value::Object(entries) if entries.is_empty());
                    if let Some(value) = apply_render_empty(pending.render_empty, mapped, is_empty)
                    {
                        self.output.insert(pending.wire, value);
                    }
                }
            }
        }
        Ok(())
    }
}

pub(crate) fn emit_document(
    executor: &Executor,
    graph: &PlanGraph,
    plan_id: &str,
    document: &HydratedDocument,
) -> Result<Value, ExecutionError> {
    emit_document_node(executor, graph, plan_id, document, document.root)
}

/// Emit one hydrated model node (the document root or a nested child node)
/// through its plan. Used by both full emission and incremental delta put.
pub(super) fn emit_document_node(
    executor: &Executor,
    graph: &PlanGraph,
    plan_id: &str,
    document: &HydratedDocument,
    root_id: NodeId,
) -> Result<Value, ExecutionError> {
    let plan = graph
        .plan(plan_id)
        .ok_or_else(|| ExecutionError::UnknownPlan {
            plan_id: plan_id.to_owned(),
        })?;
    let mut active: BTreeSet<NodeId> = BTreeSet::new();
    active.insert(root_id);
    let mut stack: Vec<EmitFrame<'_, '_>> = vec![EmitFrame::new(plan, root_id, document)?];
    loop {
        let step = {
            let frame = stack.last_mut().expect("root frame");
            advance_emit_frame(executor, graph, frame)?
        };
        match step {
            EmitStep::NeedChild { node_id } => {
                let node = document.node(node_id);
                if active.contains(&node_id) {
                    return Err(ExecutionError::CyclicModel {
                        plan_id: node.plan_id.clone(),
                        model: node.model.clone(),
                    });
                }
                let child_plan =
                    graph
                        .plan(&node.plan_id)
                        .ok_or_else(|| ExecutionError::UnknownPlan {
                            plan_id: node.plan_id.clone(),
                        })?;
                if !child_plan.format.is_kv() {
                    return Err(ExecutionError::UnsupportedFormat {
                        plan_id: node.plan_id.clone(),
                        format: child_plan.format,
                    });
                }
                active.insert(node_id);
                stack.push(EmitFrame::new(child_plan, node_id, document)?);
            }
            EmitStep::Complete(value) => {
                let frame = stack.pop().expect("root frame");
                active.remove(&frame.node_id);
                match stack.last_mut() {
                    Some(parent) => parent.deliver_child(value)?,
                    None => return Ok(value),
                }
            }
        }
    }
}

fn advance_emit_frame(
    executor: &Executor,
    _graph: &PlanGraph,
    frame: &mut EmitFrame<'_, '_>,
) -> Result<EmitStep, ExecutionError> {
    let _ = executor;
    loop {
        if let Some(pending) = &mut frame.pending {
            while pending.cursor < pending.items.len() {
                match &pending.items[pending.cursor] {
                    EmitItem::Immediate(value) => {
                        let value = value.clone();
                        pending.built.push(value);
                        pending.cursor += 1;
                    }
                    EmitItem::Model(node_id) => {
                        return Ok(EmitStep::NeedChild { node_id: *node_id })
                    }
                }
            }
            frame.complete_pending()?;
        }

        if frame.row_index >= frame.rows.len() {
            // Merge unmapped extras after mapped rules; mapped keys win.
            if let Some(unmapped) = frame.plan.unmapped_row() {
                if let Some(FieldValue::Value(HydratedValue::Raw(Value::Object(map)))) =
                    frame.document.node(frame.node_id).field(&unmapped.target)
                {
                    for (key, value) in map.entries() {
                        frame.output.insert_if_absent(key.clone(), value.clone());
                    }
                }
            }
            return Ok(EmitStep::Complete(Value::Object(std::mem::take(
                &mut frame.output,
            ))));
        }

        let rows = frame.rows;
        let index = frame.row_index;
        let row = &rows[index];
        frame.row_index += 1;
        let plan_id = frame.document.node(frame.node_id).plan_id.clone();
        let value_map = row.parsed_value_map().map_err(|clause| {
            ExecutionError::Refusal(Refusal::UnsupportedShape {
                plan: plan_id.clone(),
                detail: "unsupported value_map entry".into(),
                clause,
            })
        })?;

        match row {
            KvRow::Unmapped { .. } => continue,
            KvRow::Scalar {
                wire,
                attribute,
                collection,
                render_nil,
                render_empty,
                ..
            } => {
                let field = frame.document.node(frame.node_id).field(attribute);
                let to_action = |state: &str| {
                    value_map
                        .as_ref()
                        .and_then(|m: &KvValueMap| m.to_action(state))
                };
                match field {
                    None | Some(FieldValue::Absent) => {
                        if let Some(action) = to_action("omitted") {
                            if let Some(value) = apply_value_map_to(action, *collection, None) {
                                frame.output.insert(wire.clone(), value);
                            }
                        } else if let Some(value) = apply_render_nil(*render_nil, *collection) {
                            frame.output.insert(wire.clone(), value);
                        }
                    }
                    Some(FieldValue::Null) => {
                        if let Some(action) = to_action("nil") {
                            if let Some(value) =
                                apply_value_map_to(action, *collection, Some(Value::Null))
                            {
                                frame.output.insert(wire.clone(), value);
                            }
                        } else if let Some(value) = apply_render_nil(*render_nil, *collection) {
                            frame.output.insert(wire.clone(), value);
                        }
                    }
                    Some(FieldValue::Value(HydratedValue::Null)) => {
                        if let Some(action) = to_action("nil") {
                            if let Some(value) =
                                apply_value_map_to(action, *collection, Some(Value::Null))
                            {
                                frame.output.insert(wire.clone(), value);
                            }
                        } else if let Some(value) = apply_render_nil(*render_nil, *collection) {
                            frame.output.insert(wire.clone(), value);
                        }
                    }
                    Some(FieldValue::Value(value)) => {
                        let emitted = convert_field_value(value, &plan_id)?;
                        let is_empty = value_is_empty(&emitted);
                        if is_empty {
                            if let Some(action) = to_action("empty") {
                                if let Some(value) =
                                    apply_value_map_to(action, *collection, Some(emitted))
                                {
                                    frame.output.insert(wire.clone(), value);
                                }
                            } else if let Some(emitted) =
                                apply_render_empty(*render_empty, emitted, true)
                            {
                                frame.output.insert(wire.clone(), emitted);
                            }
                        } else {
                            frame.output.insert(wire.clone(), emitted);
                        }
                    }
                }
            }
            KvRow::Model {
                wire,
                attribute,
                collection,
                render_nil,
                render_empty,
                ..
            } => {
                let field = frame.document.node(frame.node_id).field(attribute);
                match field.and_then(FieldValue::value) {
                    None => {
                        if let Some(value) = apply_render_nil(*render_nil, *collection) {
                            frame.output.insert(wire.clone(), value);
                        }
                    }
                    Some(HydratedValue::Null) => {
                        if let Some(value) = apply_render_nil(*render_nil, *collection) {
                            frame.output.insert(wire.clone(), value);
                        }
                    }
                    Some(value) => {
                        let items = build_model_items(value, *collection, &plan_id)?;
                        frame.pending = Some(EmitPending {
                            wire: wire.clone(),
                            collection: *collection,
                            root: false,
                            render_empty: *render_empty,
                            kind: EmitPendingKind::Model,
                            items,
                            cursor: 0,
                            built: Vec::new(),
                        });
                    }
                }
            }
            KvRow::ChildMap {
                wire,
                attribute,
                collection,
                root,
                render_nil,
                render_empty,
                child_mappings,
                wire_names,
                paths,
                keys_only,
                attr_type,
                plan: row_plan,
                ..
            } => {
                let field = frame.document.node(frame.node_id).field(attribute);
                match field.and_then(FieldValue::value) {
                    None => {
                        if let Some(value) =
                            apply_render_nil(render_nil.unwrap_or_default(), *collection)
                        {
                            frame.output.insert(wire.clone(), value);
                        }
                    }
                    Some(HydratedValue::Null) => {
                        if let Some(value) =
                            apply_render_nil(render_nil.unwrap_or_default(), *collection)
                        {
                            frame.output.insert(wire.clone(), value);
                        }
                    }
                    Some(value) => {
                        let items = build_child_map_items(value, &plan_id)?;
                        let child_plan = ChildMapPlan {
                            child_mappings: child_mappings.clone(),
                            wire_names: wire_names.clone(),
                            paths: paths.clone(),
                            keys_only: *keys_only,
                            attr_type: attr_type.clone(),
                            plan: row_plan.clone(),
                        };
                        frame.pending = Some(EmitPending {
                            wire: wire.clone(),
                            collection: *collection,
                            root: *root,
                            render_empty: *render_empty,
                            kind: EmitPendingKind::ChildMap(child_plan),
                            items,
                            cursor: 0,
                            built: Vec::new(),
                        });
                    }
                }
            }
        }
    }
}

/// Emit one scalar row cell (shared by full emission and delta put).
pub(super) fn emit_scalar_value(
    value: Option<&HydratedValue>,
    collection: bool,
    render_nil: RenderNil,
    render_empty: RenderNil,
    plan_id: &str,
) -> Result<Option<Value>, ExecutionError> {
    match value {
        None | Some(HydratedValue::Null) => Ok(apply_render_nil(render_nil, collection)),
        Some(value) => {
            let emitted = convert_field_value(value, plan_id)?;
            let is_empty = value_is_empty(&emitted);
            Ok(apply_render_empty(render_empty, emitted, is_empty))
        }
    }
}

pub(super) fn build_model_items(
    value: &HydratedValue,
    collection: bool,
    plan_id: &str,
) -> Result<Vec<EmitItem>, ExecutionError> {
    match value {
        HydratedValue::Model(node_id) => Ok(vec![EmitItem::Model(*node_id)]),
        HydratedValue::Array(items) => {
            if !collection {
                return Err(ExecutionError::UnsupportedRow {
                    plan_id: plan_id.to_owned(),
                    detail: "array value on a singular model row".into(),
                });
            }
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                match item {
                    HydratedValue::Model(node_id) => out.push(EmitItem::Model(*node_id)),
                    HydratedValue::Null => out.push(EmitItem::Immediate(Value::Null)),
                    HydratedValue::Raw(value) => out.push(EmitItem::Immediate(value.clone())),
                    _ => {
                        return Err(ExecutionError::UnsupportedRow {
                            plan_id: plan_id.to_owned(),
                            detail: "non-model item in a model collection".into(),
                        })
                    }
                }
            }
            Ok(out)
        }
        HydratedValue::Raw(value) => Ok(vec![EmitItem::Immediate(value.clone())]),
        HydratedValue::Scalar(_) => Err(ExecutionError::UnsupportedRow {
            plan_id: plan_id.to_owned(),
            detail: "scalar value on a model row".into(),
        }),
        HydratedValue::Null => Ok(vec![EmitItem::Immediate(Value::Null)]),
    }
}

fn build_child_map_items(
    value: &HydratedValue,
    plan_id: &str,
) -> Result<Vec<EmitItem>, ExecutionError> {
    match value {
        HydratedValue::Model(node_id) => Ok(vec![EmitItem::Model(*node_id)]),
        HydratedValue::Array(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                match item {
                    HydratedValue::Model(node_id) => out.push(EmitItem::Model(*node_id)),
                    HydratedValue::Null => out.push(EmitItem::Immediate(Value::Null)),
                    _ => {
                        return Err(ExecutionError::UnsupportedRow {
                            plan_id: plan_id.to_owned(),
                            detail: "non-model item in a child_map collection".into(),
                        })
                    }
                }
            }
            Ok(out)
        }
        HydratedValue::Null => Ok(Vec::new()),
        HydratedValue::Raw(_) | HydratedValue::Scalar(_) => Err(ExecutionError::UnsupportedRow {
            plan_id: plan_id.to_owned(),
            detail: "non-model value on a child_map row".into(),
        }),
    }
}

pub(super) fn convert_field_value(
    value: &HydratedValue,
    plan_id: &str,
) -> Result<Value, ExecutionError> {
    match value {
        HydratedValue::Null => Ok(Value::Null),
        HydratedValue::Scalar(scalar) => Ok(scalar_value(scalar)),
        HydratedValue::Raw(value) => Ok(value.clone()),
        HydratedValue::Array(items) => items
            .iter()
            .map(|item| convert_field_value(item, plan_id))
            .collect::<Result<Vec<_>, _>>()
            .map(Value::Array),
        HydratedValue::Model(_) => Err(ExecutionError::UnsupportedRow {
            plan_id: plan_id.to_owned(),
            detail: "model value on a scalar row".into(),
        }),
    }
}

fn scalar_value(scalar: &ScalarValue) -> Value {
    match scalar {
        ScalarValue::Boolean(flag) => Value::Bool(*flag),
        ScalarValue::Text { value, .. } => Value::String(value.clone()),
    }
}

fn value_is_empty(value: &Value) -> bool {
    match value {
        Value::String(text) => text.is_empty(),
        Value::Array(items) => items.is_empty(),
        Value::Object(map) => map.is_empty(),
        _ => false,
    }
}

/// Apply a row's `render_empty` policy to a present value. Empty strings,
/// arrays and objects are the KV empty shapes (Ruby `Utils.empty?`).
pub(super) fn apply_render_empty(policy: RenderNil, value: Value, is_empty: bool) -> Option<Value> {
    if !is_empty {
        return Some(value);
    }
    match policy {
        RenderNil::Omit => None,
        RenderNil::AsNil => Some(Value::Null),
        RenderNil::AsEmpty | RenderNil::AsBlank => Some(value),
    }
}

pub(super) fn apply_render_nil(policy: RenderNil, collection: bool) -> Option<Value> {
    match policy {
        RenderNil::Omit => None,
        RenderNil::AsNil => Some(Value::Null),
        RenderNil::AsEmpty | RenderNil::AsBlank => Some(if collection {
            Value::Array(Vec::new())
        } else {
            Value::String(String::new())
        }),
    }
}

fn apply_value_map_to(
    action: ValueMapAction,
    collection: bool,
    original: Option<Value>,
) -> Option<Value> {
    match action {
        ValueMapAction::Omitted => None,
        ValueMapAction::Nil => Some(Value::Null),
        ValueMapAction::Empty => Some(match original {
            Some(value) if value_is_empty(&value) => value,
            _ => {
                if collection {
                    Value::Array(Vec::new())
                } else {
                    Value::String(String::new())
                }
            }
        }),
        ValueMapAction::Bool(flag) => Some(Value::Bool(flag)),
    }
}

fn value_to_key(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Number(number) => number.clone(),
        Value::Bool(flag) => flag.to_string(),
        Value::Null => String::new(),
        other => other.to_json_string(),
    }
}

fn transform_child_map(
    plan: &ChildMapPlan,
    children: Vec<Value>,
    plan_id: &str,
) -> Result<Value, ExecutionError> {
    let mut result = ObjectMap::new();
    for child in children {
        if child.is_null() {
            continue;
        }
        let Some(object) = child.as_object() else {
            return Err(ExecutionError::UnsupportedRow {
                plan_id: plan_id.to_owned(),
                detail: "child_map child did not emit an object".into(),
            });
        };
        let mut key: Option<String> = None;
        let mut key_wire: Option<String> = None;
        let mut direct: Option<Value> = None;
        let mut path_map = ObjectMap::new();
        let mut mapped_wires: BTreeSet<String> = BTreeSet::new();
        for (attr_name, path) in &plan.child_mappings {
            let wire = plan
                .wire_names
                .get(attr_name)
                .cloned()
                .unwrap_or_else(|| attr_name.clone());
            mapped_wires.insert(wire.clone());
            let effective_path = plan.paths.get(attr_name).unwrap_or(path);
            let Some(attr_value) = object.get(&wire) else {
                continue;
            };
            match effective_path {
                ChildMapPath::Key => {
                    key = Some(value_to_key(attr_value));
                    key_wire = Some(wire.clone());
                }
                ChildMapPath::Value => {
                    direct = Some(attr_value.clone());
                }
                ChildMapPath::Path(parts) => {
                    if parts.is_empty() {
                        direct = Some(attr_value.clone());
                    } else {
                        insert_nested_path(&mut path_map, parts, attr_value.clone());
                    }
                }
            }
        }
        let value = if plan.keys_only {
            let mut remaining = ObjectMap::new();
            for (child_key, child_value) in object.entries() {
                if Some(child_key) == key_wire.as_ref() || mapped_wires.contains(child_key) {
                    continue;
                }
                remaining.insert(child_key.clone(), child_value.clone());
            }
            if remaining.is_empty() {
                Value::Null
            } else {
                Value::Object(remaining)
            }
        } else if let Some(direct) = direct {
            direct
        } else if path_map.is_empty() {
            Value::Null
        } else {
            Value::Object(path_map)
        };
        let key = key.unwrap_or_default();
        result.insert(key, value);
    }
    Ok(Value::Object(result))
}

fn insert_nested_path(root: &mut ObjectMap, parts: &[String], value: Value) {
    if parts.is_empty() {
        return;
    }
    let mut current = root;
    for part in &parts[..parts.len() - 1] {
        if !matches!(current.get(part), Some(Value::Object(_))) {
            current.insert(part.clone(), Value::Object(ObjectMap::new()));
        }
        match current.get_mut(part) {
            Some(Value::Object(next)) => current = next,
            _ => return,
        }
    }
    current.insert(parts[parts.len() - 1].clone(), value);
}
