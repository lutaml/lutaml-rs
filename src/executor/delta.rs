//! Incremental projection (delta put) for compiled key-value plan documents.
//!
//! Given the previous emitted neutral document and the current hydrated
//! document, the delta emitter produces a document value identical to a full
//! emission while reusing previous emitted subtrees for unchanged nested
//! model nodes (and unchanged collection items). Scalar cells are recomputed
//! directly, so malformed previous documents never leak extra keys. Shapes
//! without an incremental lane refuse with a named [`DeltaError`] clause from
//! [`crate::edit`].

use super::emit::{
    apply_render_empty, apply_render_nil, build_model_items, emit_document_node, emit_scalar_value,
    EmitItem,
};
use super::{
    ExecutionError, Executor, FieldValue, HydratedDocument, HydratedModel, HydratedValue, NodeId,
};
use crate::edit::{validate_plan_delta_support, DeltaError, DELTA_UNSUPPORTED};
use crate::plan::{KvRow, PlanGraph};
use crate::value::{ObjectMap, Value};
use std::collections::BTreeSet;

impl Executor {
    /// Emit `document` as a delta against `previous` (a previous full emission
    /// for `plan_id`). The returned neutral value is equal to `emit`, while
    /// unchanged nested model subtrees and collection items are reused from
    /// `previous` without re-emission.
    ///
    /// Unsupported plan shapes are refused with a named clause such as
    /// [`DELTA_UNSUPPORTED`] instead of returning a partial document.
    pub fn delta_put(
        &self,
        graph: &PlanGraph,
        plan_id: &str,
        previous: &Value,
        document: &HydratedDocument,
    ) -> Result<Value, DeltaError> {
        validate_plan_delta_support(graph, plan_id)?;
        if !matches!(previous, Value::Object(_)) {
            return self
                .emit(graph, plan_id, document)
                .map_err(|error| DeltaError::new(DELTA_UNSUPPORTED, error.to_string()));
        }
        let previous_document = match self.hydrate(graph, plan_id, previous) {
            Ok(document) => document,
            Err(_) => {
                return self
                    .emit(graph, plan_id, document)
                    .map_err(|error| DeltaError::new(DELTA_UNSUPPORTED, error.to_string()))
            }
        };
        let previous_node = PreviousNode {
            document: &previous_document,
            node_id: previous_document.root,
            value: previous,
        };
        delta_emit_node(
            self,
            graph,
            plan_id,
            document,
            document.root,
            Some(&previous_node),
        )
        .map_err(|error| DeltaError::new(DELTA_UNSUPPORTED, error.to_string()))
    }
}

fn previous_piece_fits_plan(graph: &PlanGraph, plan_id: &str, piece: &Value) -> bool {
    let Some(plan) = graph.plan(plan_id) else {
        return false;
    };
    let Some(rows) = plan.kv_rows() else {
        return false;
    };
    let allowed: BTreeSet<&str> = rows.iter().filter_map(KvRow::wire).collect();
    fn object_fits(object: &ObjectMap, allowed: &BTreeSet<&str>) -> bool {
        object.keys().all(|key| allowed.contains(key))
    }
    match piece {
        Value::Object(object) => object_fits(object, &allowed),
        Value::Array(items) => items.iter().all(|item| match item {
            Value::Object(object) => object_fits(object, &allowed),
            _ => true,
        }),
        _ => true,
    }
}

fn previous_child_ids(model: Option<&HydratedModel>, attribute: &str) -> Vec<Option<NodeId>> {
    match model.and_then(|model| model.value(attribute)) {
        Some(HydratedValue::Model(id)) => vec![Some(*id)],
        Some(HydratedValue::Array(items)) => items.iter().map(HydratedValue::as_model).collect(),
        _ => Vec::new(),
    }
}

fn previous_piece<'a>(
    previous_value: Option<&'a Value>,
    wire: &str,
    collection: bool,
    index: usize,
) -> Option<&'a Value> {
    let previous_object = previous_value.and_then(Value::as_object)?;
    let wire_value = previous_object.get(wire)?;
    if collection {
        wire_value.as_array().and_then(|items| items.get(index))
    } else if index == 0 {
        Some(wire_value)
    } else {
        None
    }
}

fn field_values_equal<'a>(
    current: &'a FieldValue,
    previous: &'a FieldValue,
    stack: &mut Vec<(NodeId, NodeId)>,
) -> bool {
    match (current, previous) {
        (FieldValue::Absent, FieldValue::Absent) | (FieldValue::Null, FieldValue::Null) => true,
        (FieldValue::Value(current), FieldValue::Value(previous)) => {
            hydrated_values_equal(current, previous, stack)
        }
        _ => false,
    }
}

fn hydrated_values_equal<'a>(
    current: &'a HydratedValue,
    previous: &'a HydratedValue,
    stack: &mut Vec<(NodeId, NodeId)>,
) -> bool {
    match (current, previous) {
        (HydratedValue::Null, HydratedValue::Null) => true,
        (HydratedValue::Scalar(current), HydratedValue::Scalar(previous)) => current == previous,
        (HydratedValue::Raw(current), HydratedValue::Raw(previous)) => current == previous,
        (HydratedValue::Model(current), HydratedValue::Model(previous)) => {
            stack.push((*current, *previous));
            true
        }
        (HydratedValue::Array(current), HydratedValue::Array(previous)) => {
            current.len() == previous.len()
                && current
                    .iter()
                    .zip(previous.iter())
                    .all(|(current, previous)| hydrated_values_equal(current, previous, stack))
        }
        _ => false,
    }
}

/// Semantic equality of two hydrated subtrees (including every referenced
/// descendant model). Node ids are compared by structure, not by arena index,
/// so a leaf edit anywhere below the root is detected.
fn subtrees_equal(
    current: &HydratedDocument,
    previous: &HydratedDocument,
    current_root: NodeId,
    previous_root: NodeId,
) -> bool {
    let mut stack = vec![(current_root, previous_root)];
    let mut seen = BTreeSet::new();
    while let Some((current_id, previous_id)) = stack.pop() {
        if !seen.insert((current_id, previous_id)) {
            continue;
        }
        let (Some(current_model), Some(previous_model)) = (
            current.nodes.get(current_id),
            previous.nodes.get(previous_id),
        ) else {
            return false;
        };
        if current_model.plan_id != previous_model.plan_id
            || current_model.model != previous_model.model
            || current_model.content_order != previous_model.content_order
            || current_model.fields.len() != previous_model.fields.len()
        {
            return false;
        }
        for ((current_name, current_value), (previous_name, previous_value)) in current_model
            .fields
            .iter()
            .zip(previous_model.fields.iter())
        {
            if current_name != previous_name
                || !field_values_equal(current_value, previous_value, &mut stack)
            {
                return false;
            }
        }
    }
    true
}

struct PreviousNode<'a> {
    document: &'a HydratedDocument,
    node_id: NodeId,
    value: &'a Value,
}

fn delta_emit_node(
    executor: &Executor,
    graph: &PlanGraph,
    plan_id: &str,
    document: &HydratedDocument,
    node_id: NodeId,
    previous: Option<&PreviousNode<'_>>,
) -> Result<Value, ExecutionError> {
    let plan = graph
        .plan(plan_id)
        .ok_or_else(|| ExecutionError::UnknownPlan {
            plan_id: plan_id.to_owned(),
        })?;
    let rows = plan
        .kv_rows()
        .ok_or_else(|| ExecutionError::UnsupportedRow {
            plan_id: plan_id.to_owned(),
            detail: "plan has no key-value rows".into(),
        })?;
    let current = document.node(node_id);
    let previous_document = previous.map(|previous| previous.document);
    let previous_value = previous.map(|previous| previous.value);
    let previous_node = previous.and_then(|previous| previous.document.nodes.get(previous.node_id));
    let mut output = ObjectMap::new();

    for row in rows {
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
                let field = current.field(attribute);
                if let Some(emitted) = emit_scalar_value(
                    field.and_then(FieldValue::value),
                    *collection,
                    *render_nil,
                    *render_empty,
                    plan_id,
                )? {
                    output.insert(wire.clone(), emitted);
                }
            }
            KvRow::Model {
                wire,
                attribute,
                collection,
                render_nil,
                render_empty,
                scalar_members,
                ..
            } => {
                let scalar_members = scalar_members.as_deref().map(Vec::as_slice).unwrap_or(&[]);
                let field = current.field(attribute);
                match field.and_then(FieldValue::value) {
                    None | Some(HydratedValue::Null) => {
                        if let Some(value) = apply_render_nil(*render_nil, *collection) {
                            output.insert(wire.clone(), value);
                        }
                    }
                    Some(value) => {
                        let items = build_model_items(value, *collection, scalar_members, plan_id)?;
                        let previous_children = previous_child_ids(previous_node, attribute);
                        let mut built = Vec::with_capacity(items.len());
                        for (index, item) in items.into_iter().enumerate() {
                            match item {
                                EmitItem::Immediate(value) => built.push(value),
                                EmitItem::Model(child_id) => {
                                    let child_model = document.node(child_id);
                                    let prior_child_id =
                                        previous_children.get(index).copied().flatten();
                                    let prior_piece =
                                        previous_piece(previous_value, wire, *collection, index);
                                    let reused =
                                        match (previous_document, prior_child_id, prior_piece) {
                                            (Some(previous_doc), Some(prior_id), Some(piece)) => {
                                                let fits = previous_piece_fits_plan(
                                                    graph,
                                                    &child_model.plan_id,
                                                    piece,
                                                );
                                                if fits
                                                    && subtrees_equal(
                                                        document,
                                                        previous_doc,
                                                        child_id,
                                                        prior_id,
                                                    )
                                                {
                                                    Some(piece.clone())
                                                } else {
                                                    None
                                                }
                                            }
                                            _ => None,
                                        };
                                    let child_value = match reused {
                                        Some(value) => value,
                                        None => emit_document_node(
                                            executor,
                                            graph,
                                            &child_model.plan_id,
                                            document,
                                            child_id,
                                        )?,
                                    };
                                    built.push(child_value);
                                }
                            }
                        }
                        let value = if *collection {
                            Value::Array(built)
                        } else {
                            built.into_iter().next().unwrap_or(Value::Null)
                        };
                        let is_empty = *collection
                            && matches!(&value, Value::Array(items) if items.is_empty());
                        if let Some(value) = apply_render_empty(*render_empty, value, is_empty) {
                            output.insert(wire.clone(), value);
                        }
                    }
                }
            }
            KvRow::ChildMap { .. } => {
                return Err(ExecutionError::UnsupportedRow {
                    plan_id: plan_id.to_owned(),
                    detail: "child-map rows are refused by delta put".into(),
                })
            }
        }
    }
    Ok(Value::Object(output))
}
