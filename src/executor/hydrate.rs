//! Explicit heap-frame-stack hydration for the key-value lane.

use super::{
    snapshot_fields, ExecutionError, Executor, FieldValue, HydratedDocument, HydratedModel,
    HydratedValue, ScalarValue,
};
use crate::host::{HostCall, HostDirection, HostRefusal, HostReply};
use crate::plan::{
    kv_partition_groups, select_scalar_member, AbsentAction, ChildMapPath, ChildMapPlan,
    KvPartitionGroup, KvRow, KvValueMap, Plan, PlanGraph, PlanId, PolymorphicMap, ScalarType,
    ValueMapAction,
};
use crate::value::{ObjectMap, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

/// A reference to a document node: borrowed from the caller's input tree, or
/// owned when a child-map row synthesizes the child document.
#[derive(Clone)]
pub(crate) enum DocRef<'a> {
    Borrowed(&'a Value),
    Owned(Rc<Value>),
}

impl<'a> DocRef<'a> {
    fn value(&self) -> &Value {
        match self {
            Self::Borrowed(value) => value,
            Self::Owned(value) => value.as_ref(),
        }
    }

    fn is_object(&self) -> bool {
        matches!(self.value(), Value::Object(_))
    }

    fn child(&self, key: &str) -> Option<DocRef<'a>> {
        match self {
            Self::Borrowed(value) => value.get(key).map(Self::Borrowed),
            Self::Owned(value) => value
                .get(key)
                .map(|child| Self::Owned(Rc::new(child.clone()))),
        }
    }

    fn array_children(&self) -> Option<Vec<DocRef<'a>>> {
        match self {
            Self::Borrowed(value) => value
                .as_array()
                .map(|items| items.iter().map(Self::Borrowed).collect()),
            Self::Owned(value) => value.as_array().map(|items| {
                items
                    .iter()
                    .map(|item| Self::Owned(Rc::new(item.clone())))
                    .collect()
            }),
        }
    }
}

struct Pending<'a> {
    attribute: String,
    collection: bool,
    items: Vec<PendingItem<'a>>,
    cursor: usize,
    built: Vec<HydratedValue>,
}

/// One resolved item of a pending model row: a child model to hydrate on the
/// frame stack, or a scalar member already cast from the wire.
enum PendingItem<'a> {
    Model {
        plan_id: PlanId,
        document: DocRef<'a>,
    },
    Value(HydratedValue),
}

struct Frame<'p, 'a> {
    plan_id: PlanId,
    plan: &'p Plan,
    rows: &'p [KvRow],
    document: DocRef<'a>,
    row_index: usize,
    fields: Vec<(String, FieldValue)>,
    present_attributes: BTreeSet<String>,
    absent_rows: Vec<usize>,
    pending: Option<Pending<'a>>,
    partition_group_of: Vec<Option<usize>>,
    partition_groups: Vec<KvPartitionGroup>,
    partition_values: BTreeMap<usize, Value>,
}

enum Step<'p, 'a> {
    NeedChild {
        plan_id: PlanId,
        document: DocRef<'a>,
    },
    Complete(HydratedModel),
    _Marker(std::marker::PhantomData<(&'p (), &'a ())>),
}

impl<'p, 'a> Frame<'p, 'a> {
    fn new(plan_id: PlanId, plan: &'p Plan, document: DocRef<'a>) -> Result<Self, ExecutionError> {
        let rows = plan
            .kv_rows()
            .ok_or_else(|| ExecutionError::UnsupportedRow {
                plan_id: plan_id.clone(),
                detail: "plan has no key-value rows".into(),
            })?;
        if !document.is_object() {
            return Err(ExecutionError::NonObjectDocument {
                plan_id: plan_id.clone(),
            });
        }
        let (partition_group_of, partition_groups) = kv_partition_groups(rows);
        Ok(Self {
            plan_id,
            plan,
            rows,
            document,
            row_index: 0,
            fields: Vec::new(),
            present_attributes: BTreeSet::new(),
            absent_rows: Vec::new(),
            pending: None,
            partition_group_of,
            partition_groups,
            partition_values: BTreeMap::new(),
        })
    }

    fn set_field(&mut self, attribute: impl Into<String>, value: FieldValue) {
        let attribute = attribute.into();
        if let Some((_, slot)) = self.fields.iter_mut().find(|(name, _)| name == &attribute) {
            *slot = value;
        } else {
            self.fields.push((attribute, value));
        }
    }

    fn field(&self, attribute: &str) -> Option<&FieldValue> {
        self.fields
            .iter()
            .find(|(name, _)| name == attribute)
            .map(|(_, value)| value)
    }

    fn deliver_child(&mut self, node_id: usize) -> Result<(), ExecutionError> {
        let Some(pending) = self.pending.as_mut() else {
            return Err(ExecutionError::UnsupportedRow {
                plan_id: self.plan_id.clone(),
                detail: "child delivered with no pending row".into(),
            });
        };
        pending.built.push(HydratedValue::Model(node_id));
        pending.cursor += 1;
        Ok(())
    }

    fn complete_pending(&mut self) -> Result<(), ExecutionError> {
        let Some(pending) = self.pending.take() else {
            return Ok(());
        };
        if pending.cursor < pending.items.len() {
            // Put it back; the caller will continue requesting children.
            self.pending = Some(pending);
            return Ok(());
        }
        let value = if pending.collection {
            HydratedValue::Array(pending.built)
        } else {
            pending
                .built
                .into_iter()
                .next()
                .unwrap_or(HydratedValue::Null)
        };
        let attribute = pending.attribute;
        self.set_field(attribute.clone(), FieldValue::Value(value));
        self.present_attributes.insert(attribute);
        Ok(())
    }
}

pub(crate) fn hydrate_document(
    executor: &Executor,
    graph: &PlanGraph,
    plan_id: &str,
    input: &Value,
) -> Result<HydratedDocument, ExecutionError> {
    let plan = graph
        .plan(plan_id)
        .ok_or_else(|| ExecutionError::UnknownPlan {
            plan_id: plan_id.to_owned(),
        })?;
    let root = Frame::new(plan_id.to_owned(), plan, DocRef::Borrowed(input))?;
    let mut stack: Vec<Frame<'_, '_>> = vec![root];
    let mut arena: Vec<HydratedModel> = Vec::new();
    loop {
        let step = advance_frame(
            executor,
            graph,
            &arena,
            stack.last_mut().expect("root frame"),
        )?;
        match step {
            Step::NeedChild {
                plan_id: child_id,
                document,
            } => {
                let child_plan =
                    graph
                        .plan(&child_id)
                        .ok_or_else(|| ExecutionError::UnknownPlan {
                            plan_id: child_id.clone(),
                        })?;
                if !child_plan.format.is_kv() {
                    return Err(ExecutionError::UnsupportedFormat {
                        plan_id: child_id.clone(),
                        format: child_plan.format,
                    });
                }
                stack.push(Frame::new(child_id, child_plan, document)?);
            }
            Step::Complete(model) => {
                let node_id = arena.len();
                arena.push(model);
                stack.pop();
                if let Some(parent) = stack.last_mut() {
                    parent.deliver_child(node_id)?;
                } else {
                    return Ok(HydratedDocument {
                        root: node_id,
                        nodes: arena,
                        namespace_prefixes: std::collections::BTreeMap::new(),
                    });
                }
            }
            Step::_Marker(_) => unreachable!(),
        }
    }
}

fn advance_frame<'p, 'a>(
    executor: &Executor,
    graph: &PlanGraph,
    arena: &[HydratedModel],
    frame: &mut Frame<'p, 'a>,
) -> Result<Step<'p, 'a>, ExecutionError> {
    loop {
        // Finish any pending child request first.
        let next = match frame.pending.as_mut() {
            Some(pending) => {
                let mut next = None;
                while pending.cursor < pending.items.len() {
                    match &pending.items[pending.cursor] {
                        PendingItem::Value(value) => {
                            pending.built.push(value.clone());
                            pending.cursor += 1;
                        }
                        PendingItem::Model { plan_id, document } => {
                            next = Some((plan_id.clone(), document.clone()));
                            break;
                        }
                    }
                }
                next
            }
            None => None,
        };
        if let Some((plan_id, document)) = next {
            return Ok(Step::NeedChild { plan_id, document });
        }
        frame.complete_pending()?;

        if frame.row_index >= frame.rows.len() {
            return finalize_frame(executor, frame).map(Step::Complete);
        }

        let index = frame.row_index;
        let row = &frame.rows[index];
        frame.row_index += 1;

        if let KvRow::Unmapped { .. } = row {
            continue;
        }
        let wire = row
            .wire()
            .expect("non-unmapped row carries a wire name")
            .to_owned();
        let attribute = row
            .attribute()
            .expect("non-unmapped row carries an attribute")
            .to_owned();
        // A root mapping row (`root_mappings:`) reads the whole document as
        // its keyed map; the wire key is not looked up.
        let filtered = if let Some(gid) = frame.partition_group_of.get(index).copied().flatten() {
            if !frame.partition_values.contains_key(&index) {
                let source = if let Some(source) = frame.document.child(&wire) {
                    Some(source)
                } else if row.is_root_map() {
                    Some(frame.document.clone())
                } else {
                    None
                };
                if let Some(source) = source {
                    let rows = frame.rows;
                    let group = frame.partition_groups[gid].clone();
                    let value = source.value();
                    let occurrences: Vec<&Value> = if group.keyed {
                        match value {
                            Value::Object(entries) => {
                                entries.entries().iter().map(|(_, item)| item).collect()
                            }
                            other => vec![other],
                        }
                    } else {
                        match value {
                            Value::Array(items) => items.iter().collect(),
                            other => vec![other],
                        }
                    };
                    if group.raise && !group.has_plain {
                        let tested = partition_tested_names(rows, &group);
                        for item in &occurrences {
                            let claimed = group.rows.iter().any(|&ri| {
                                let sibling = &rows[ri];
                                sibling.is_partition()
                                    && kv_item_matches_when(item, sibling.when_attribute())
                            });
                            if !claimed {
                                return Err(ExecutionError::UnknownDiscriminator {
                                    plan_id: frame.plan_id.clone(),
                                    detail: kv_unmatched_detail(&wire, item, &tested),
                                });
                            }
                        }
                    }
                    let mut computed = Vec::with_capacity(group.rows.len());
                    for &ri in &group.rows {
                        let sibling = &rows[ri];
                        let matches = |item: &Value| {
                            if sibling.is_partition() {
                                kv_item_matches_when(item, sibling.when_attribute())
                            } else {
                                !group.rows.iter().any(|&si| {
                                    let candidate = &rows[si];
                                    candidate.is_partition()
                                        && kv_item_matches_when(item, candidate.when_attribute())
                                })
                            }
                        };
                        let filtered = if value.is_null() {
                            Value::Null
                        } else if group.keyed {
                            match value {
                                Value::Object(entries) => {
                                    let mut out = ObjectMap::new();
                                    for (key, item) in entries.entries() {
                                        if matches(item) {
                                            out.insert(key.clone(), item.clone());
                                        }
                                    }
                                    Value::Object(out)
                                }
                                other => other.clone(),
                            }
                        } else {
                            let selected: Vec<Value> = occurrences
                                .iter()
                                .filter(|item| matches(item))
                                .map(|item| (*item).clone())
                                .collect();
                            if matches!(value, Value::Array(_)) {
                                Value::Array(selected)
                            } else if let Some(first) = selected.into_iter().next() {
                                first
                            } else if sibling.collection() {
                                Value::Array(Vec::new())
                            } else {
                                Value::Null
                            }
                        };
                        computed.push((ri, filtered));
                    }
                    for (ri, filtered) in computed {
                        frame.partition_values.insert(ri, filtered);
                    }
                }
            }
            frame.partition_values.get(&index).cloned()
        } else {
            None
        };
        let document = if let Some(filtered) = filtered {
            DocRef::Owned(Rc::new(filtered))
        } else if row.is_root_map() {
            frame.document.clone()
        } else {
            let Some(document) = frame.document.child(&wire) else {
                frame.absent_rows.push(index);
                continue;
            };
            document
        };
        let hook_only = frame.plan.is_hook_only_row(index);
        if let Some(custom) = row.custom() {
            if let Some(hook) = &custom.from {
                let call_attribute = if hook_only {
                    None
                } else {
                    row.attribute().map(str::to_owned)
                };
                let model_fields = snapshot_fields(&frame.fields, arena);
                let mut call = HostCall::custom_method(
                    frame.plan.model.clone(),
                    hook.clone(),
                    HostDirection::Read,
                )
                .with_wire(wire.clone())
                .with_value(document.value().clone())
                .with_model_fields(model_fields);
                if let Some(attribute) = &call_attribute {
                    call = call.with_attribute(attribute.clone());
                }
                let reply = executor.invoke_host(&call)?;
                match reply {
                    HostReply::Model { fields } => {
                        apply_host_fields(
                            executor,
                            &frame.plan_id,
                            frame.plan,
                            &call,
                            &fields,
                            &mut frame.fields,
                            &mut frame.present_attributes,
                        )?;
                    }
                    HostReply::Value { value } => match &call_attribute {
                        Some(attribute) => {
                            let fields =
                                Value::Object(ObjectMap::from_pairs([(attribute.clone(), value)]));
                            apply_host_fields(
                                executor,
                                &frame.plan_id,
                                frame.plan,
                                &call,
                                &fields,
                                &mut frame.fields,
                                &mut frame.present_attributes,
                            )?;
                        }
                        None => {
                            return Err(HostRefusal::unexpected_reply(
                                &call,
                                "custom read hook for a hook-only rule returned a bare value; return an object of model fields",
                            )
                            .into());
                        }
                    },
                    HostReply::Document { .. } => {
                        return Err(HostRefusal::unexpected_reply(
                            &call,
                            "custom read hook returned a document; return model fields",
                        )
                        .into());
                    }
                    HostReply::Refused { .. } | HostReply::Error { .. } => {
                        unreachable!("dispatch maps refusal and error replies into HostRefusal")
                    }
                }
                continue;
            }
        }
        if hook_only {
            // A hook-only rule carries no model attribute; with no read hook
            // there is nothing to hydrate from the wire key.
            continue;
        }
        let transformed_value =
            if executor.host_bridge().is_some() && matches!(row, KvRow::Scalar { .. }) {
                let attribute = row.attribute().unwrap_or("");
                let call = HostCall::transform(
                    frame.plan.model.clone(),
                    attribute.to_owned(),
                    HostDirection::Read,
                )
                .with_wire(wire.clone());
                if executor.host_handles(&call) {
                    Some(executor.invoke_host_value(&call, document.value().clone())?)
                } else {
                    None
                }
            } else {
                None
            };
        let scalar_input = transformed_value
            .as_ref()
            .unwrap_or_else(|| document.value());
        match row {
            KvRow::Scalar { collection, .. } => {
                if let Some(field) =
                    hydrate_scalar_row(executor, &frame.plan_id, row, scalar_input)?
                {
                    frame.set_field(attribute.clone(), field);
                    frame.present_attributes.insert(attribute);
                }
                let _ = collection;
            }
            KvRow::Model {
                plan: child_plan_id,
                polymorphic_map,
                collection,
                scalar_members,
                ..
            } => {
                let scalar_members = scalar_members.as_deref().map(Vec::as_slice).unwrap_or(&[]);
                if document.value().is_null() {
                    frame.set_field(attribute.clone(), FieldValue::Null);
                    frame.present_attributes.insert(attribute);
                    continue;
                }
                let raw_items: Vec<DocRef<'a>> = if *collection {
                    match &document {
                        DocRef::Borrowed(borrowed) => match borrowed.as_array() {
                            Some(array) => array.iter().map(DocRef::Borrowed).collect(),
                            None => vec![document.clone()],
                        },
                        DocRef::Owned(_) => match document.array_children() {
                            Some(items) => items,
                            None => vec![document.clone()],
                        },
                    }
                } else {
                    vec![document.clone()]
                };
                if raw_items.is_empty() {
                    frame.set_field(
                        attribute.clone(),
                        FieldValue::Value(HydratedValue::Array(Vec::new())),
                    );
                    frame.present_attributes.insert(attribute);
                    continue;
                }
                let mut items = Vec::with_capacity(raw_items.len());
                for item in &raw_items {
                    if item.is_object() {
                        let resolved = resolve_model_plan(
                            child_plan_id,
                            polymorphic_map.as_ref(),
                            item.value(),
                            &frame.plan_id,
                        )?;
                        items.push(PendingItem::Model {
                            plan_id: resolved,
                            document: item.clone(),
                        });
                    } else if !scalar_members.is_empty() {
                        items.push(PendingItem::Value(cast_scalar_member(
                            executor,
                            scalar_members,
                            item.value(),
                        )?));
                    } else {
                        return Err(ExecutionError::Fallback {
                            plan_id: frame.plan_id.clone(),
                            detail: "non-object document where a model was expected".into(),
                        });
                    }
                }
                frame.pending = Some(Pending {
                    attribute,
                    collection: *collection,
                    items,
                    cursor: 0,
                    built: Vec::new(),
                });
            }
            KvRow::ChildMap {
                collection,
                child_mappings,
                wire_names,
                paths,
                keys_only,
                attr_type,
                plan: row_plan,
                ..
            } => {
                if document.value().is_null() {
                    frame.set_field(attribute.clone(), FieldValue::Null);
                    frame.present_attributes.insert(attribute);
                    continue;
                }
                let object =
                    document
                        .value()
                        .as_object()
                        .ok_or_else(|| ExecutionError::Fallback {
                            plan_id: frame.plan_id.clone(),
                            detail: "non-object value where a child_map expects an object".into(),
                        })?;
                if !*collection {
                    return Err(ExecutionError::UnsupportedRow {
                        plan_id: frame.plan_id.clone(),
                        detail: "singular child_map row".into(),
                    });
                }
                let child_plan_view = ChildMapPlan {
                    child_mappings: child_mappings.clone(),
                    wire_names: wire_names.clone(),
                    paths: paths.clone(),
                    keys_only: *keys_only,
                    attr_type: attr_type.clone(),
                    plan: row_plan.clone(),
                };
                let child_plan_id =
                    resolve_child_map_plan(graph, &child_plan_view, &frame.plan_id)?;
                let keys_only = child_plan_view.keys_only
                    && object
                        .entries()
                        .iter()
                        .all(|(_, value)| value.as_object().is_some());
                let mut items = Vec::with_capacity(object.len());
                for (child_key, child_value) in object.entries() {
                    let mut child_hash = ObjectMap::new();
                    for attr_name in child_plan_view.child_mappings.keys() {
                        let path = child_plan_view
                            .paths
                            .get(attr_name)
                            .or_else(|| child_plan_view.child_mappings.get(attr_name))
                            .cloned()
                            .unwrap_or(ChildMapPath::Value);
                        let wire_name = child_plan_view
                            .wire_names
                            .get(attr_name)
                            .cloned()
                            .unwrap_or_else(|| attr_name.clone());
                        let extracted = extract_child_path(&path, child_key, child_value);
                        child_hash.insert(wire_name, extracted);
                    }
                    if keys_only {
                        if let Some(child_object) = child_value.as_object() {
                            for (key, value) in child_object.entries() {
                                child_hash.insert(key.clone(), value.clone());
                            }
                        }
                    }
                    items.push(PendingItem::Model {
                        plan_id: child_plan_id.clone(),
                        document: DocRef::Owned(Rc::new(Value::Object(child_hash))),
                    });
                }
                if items.is_empty() {
                    frame.set_field(
                        attribute.clone(),
                        FieldValue::Value(HydratedValue::Array(Vec::new())),
                    );
                    frame.present_attributes.insert(attribute);
                    continue;
                }
                frame.pending = Some(Pending {
                    attribute,
                    collection: true,
                    items,
                    cursor: 0,
                    built: Vec::new(),
                });
            }
            KvRow::Unmapped { .. } => unreachable!(),
        }
    }
}

fn resolve_child_map_plan(
    graph: &PlanGraph,
    plan: &ChildMapPlan,
    owner: &str,
) -> Result<PlanId, ExecutionError> {
    if let Some(plan_id) = &plan.plan {
        if graph.plan(plan_id).is_some() {
            return Ok(plan_id.clone());
        }
        return Err(ExecutionError::UnknownPlan {
            plan_id: plan_id.clone(),
        });
    }
    if !plan.attr_type.is_empty() && graph.plan(&plan.attr_type).is_some() {
        return Ok(plan.attr_type.clone());
    }
    Err(ExecutionError::UnsupportedRow {
        plan_id: owner.to_owned(),
        detail: "child_map row carries no nested plan reference".into(),
    })
}

fn extract_child_path(path: &ChildMapPath, key: &str, value: &Value) -> Value {
    match path {
        ChildMapPath::Key => Value::String(key.to_owned()),
        ChildMapPath::Value => value.clone(),
        ChildMapPath::Path(parts) => {
            let mut current = value;
            for part in parts {
                match current.get(part) {
                    Some(next) => current = next,
                    None => return Value::Null,
                }
            }
            current.clone()
        }
    }
}

/// Cast a non-object wire value through the scalar member type that owns it
/// (`polymorphic: [Type::String, SomeModel]`). A null item stays null, like
/// Ruby's `Type::Value.cast(nil)`.
fn cast_scalar_member(
    executor: &Executor,
    members: &[ScalarType],
    value: &Value,
) -> Result<HydratedValue, ExecutionError> {
    if value.is_null() {
        return Ok(HydratedValue::Null);
    }
    let member = select_scalar_member(members, value);
    executor.cast_scalar_type(member, value)
}

fn resolve_model_plan(
    declared: &str,
    polymorphic: Option<&PolymorphicMap>,
    document: &Value,
    owner: &str,
) -> Result<PlanId, ExecutionError> {
    let Some(poly) = polymorphic else {
        return Ok(declared.to_owned());
    };
    let Some(object) = document.as_object() else {
        return Err(ExecutionError::Fallback {
            plan_id: owner.to_owned(),
            detail: "polymorphic child document is not an object".into(),
        });
    };
    let discriminator = match object.get(&poly.discriminator) {
        Some(Value::String(text)) => Some(text.clone()),
        Some(Value::Number(number)) => Some(number.clone()),
        Some(Value::Bool(flag)) => Some(if *flag { "true" } else { "false" }.to_owned()),
        _ => None,
    };
    if let Some(key) = discriminator {
        if let Some(case_plan) = poly.cases.get(&key) {
            return Ok(case_plan.clone());
        }
    }
    if let Some(fallthrough) = &poly.fallthrough {
        return Ok(fallthrough.clone());
    }
    Err(ExecutionError::UnknownDiscriminator {
        plan_id: owner.to_owned(),
        detail: format!(
            "discriminator {:?} does not match any polymorphic map case",
            poly.discriminator
        ),
    })
}

fn hydrate_scalar_field(
    executor: &Executor,
    plan_id: &str,
    scalar_type: &ScalarType,
    collection: bool,
    value: &Value,
) -> Result<FieldValue, ExecutionError> {
    if value.is_null() {
        return Ok(FieldValue::Null);
    }
    let cast_one = |item: &Value| -> Result<HydratedValue, ExecutionError> {
        if item.is_null() {
            return Ok(HydratedValue::Null);
        }
        executor.cast_scalar_type(scalar_type, item)
    };
    if collection {
        let items = match value {
            Value::Array(items) => items.iter().map(cast_one).collect::<Result<Vec<_>, _>>()?,
            other => vec![cast_one(other)?],
        };
        Ok(FieldValue::Value(HydratedValue::Array(items)))
    } else {
        let _ = plan_id;
        Ok(FieldValue::Value(cast_one(value)?))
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

fn empty_scalar_field(scalar_type: &ScalarType, collection: bool) -> FieldValue {
    if collection {
        FieldValue::Value(HydratedValue::Array(Vec::new()))
    } else {
        let builtin = match scalar_type {
            ScalarType::Builtin(builtin) => builtin.clone(),
            ScalarType::Custom(_) => crate::contracts::BuiltinType::String,
        };
        let builtin = if matches!(builtin, crate::contracts::BuiltinType::String) {
            builtin
        } else {
            crate::contracts::BuiltinType::String
        };
        FieldValue::Value(HydratedValue::Scalar(ScalarValue::text(builtin, "")))
    }
}

fn apply_from_action(
    scalar_type: &ScalarType,
    collection: bool,
    action: ValueMapAction,
    was_empty_state: bool,
    value: &Value,
    executor: &Executor,
    plan_id: &str,
) -> Result<Option<FieldValue>, ExecutionError> {
    Ok(match action {
        ValueMapAction::Nil => Some(FieldValue::Null),
        ValueMapAction::Omitted => None,
        ValueMapAction::Empty => {
            if was_empty_state {
                return hydrate_scalar_field(executor, plan_id, scalar_type, collection, value)
                    .map(Some);
            }
            Some(empty_scalar_field(scalar_type, collection))
        }
        ValueMapAction::Bool(flag) => Some(FieldValue::Value(HydratedValue::Scalar(
            ScalarValue::Boolean(flag),
        ))),
    })
}

fn row_value_map(
    executor: &Executor,
    row: &KvRow,
    plan_id: &str,
) -> Result<Option<KvValueMap>, ExecutionError> {
    executor.effective_value_map(row, plan_id)
}

fn hydrate_scalar_row(
    executor: &Executor,
    plan_id: &str,
    row: &KvRow,
    value: &Value,
) -> Result<Option<FieldValue>, ExecutionError> {
    let KvRow::Scalar {
        scalar_type,
        collection,
        ..
    } = row
    else {
        return hydrate_scalar_field(
            executor,
            plan_id,
            &ScalarType::Builtin(crate::contracts::BuiltinType::String),
            row.collection(),
            value,
        )
        .map(Some);
    };
    let collection = *collection;
    let map = row_value_map(executor, row, plan_id)?;
    if value.is_null() {
        if let Some(action) = map.as_ref().and_then(|m| m.action_from("nil")) {
            return apply_from_action(
                scalar_type,
                collection,
                action,
                false,
                value,
                executor,
                plan_id,
            );
        }
        return Ok(Some(FieldValue::Null));
    }
    if value_is_empty(value) {
        if let Some(action) = map.as_ref().and_then(|m| m.action_from("empty")) {
            return apply_from_action(
                scalar_type,
                collection,
                action,
                true,
                value,
                executor,
                plan_id,
            );
        }
    }
    hydrate_scalar_field(executor, plan_id, scalar_type, collection, value).map(Some)
}

/// Apply the attribute updates returned by a custom read hook to the current
/// hydration frame. Scalar attributes cast through their plan row; any other
/// value (model-typed or undeclared fields) is stored as a neutral raw value.
fn apply_host_fields(
    executor: &Executor,
    plan_id: &str,
    plan: &Plan,
    call: &HostCall,
    fields: &Value,
    frame_fields: &mut Vec<(String, FieldValue)>,
    present_attributes: &mut BTreeSet<String>,
) -> Result<(), ExecutionError> {
    let Some(object) = fields.as_object() else {
        return Err(HostRefusal::unexpected_reply(
            call,
            format!(
                "custom read hook must return an object of model fields, got {}",
                fields.to_json_string()
            ),
        )
        .into());
    };
    for (attribute, value) in object.entries() {
        let scalar_row = plan.kv_rows().and_then(|rows| {
            rows.iter()
                .enumerate()
                .rev()
                .find(|(index, row)| {
                    !plan.is_hook_only_row(*index)
                        && row.attribute() == Some(attribute.as_str())
                        && matches!(row, KvRow::Scalar { .. })
                })
                .map(|(_, row)| row)
        });
        let field = match scalar_row {
            Some(KvRow::Scalar {
                scalar_type,
                collection,
                ..
            }) => hydrate_scalar_field(executor, plan_id, scalar_type, *collection, value)?,
            _ => FieldValue::Value(HydratedValue::Raw(value.clone())),
        };
        if let Some((_, slot)) = frame_fields.iter_mut().find(|(name, _)| name == attribute) {
            *slot = field;
        } else {
            frame_fields.push((attribute.clone(), field));
        }
        present_attributes.insert(attribute.clone());
    }
    Ok(())
}

fn finalize_frame(
    executor: &Executor,
    frame: &mut Frame<'_, '_>,
) -> Result<HydratedModel, ExecutionError> {
    // Apply absent rows in declaration order.
    let absent_rows = std::mem::take(&mut frame.absent_rows);
    for index in absent_rows {
        if frame.plan.is_hook_only_row(index) {
            // Hook-only rules carry no model attribute to default.
            continue;
        }
        let row = &frame.rows[index];
        let attribute = row
            .attribute()
            .expect("absent row carries an attribute")
            .to_owned();
        // Runtime `omitted` override wins over the compiled absent action
        // for rows without a declared default (Ruby's `from_hash({}, omitted:
        // :empty)` keeps a declared default and maps the plain absent row).
        if let Some(override_action) = executor.runtime_value_map_overrides().omitted {
            if row.default_value().is_none() && !frame.present_attributes.contains(&attribute) {
                if let KvRow::Scalar {
                    scalar_type,
                    collection,
                    ..
                } = row
                {
                    let field = apply_from_action(
                        scalar_type,
                        *collection,
                        override_action,
                        false,
                        &Value::Null,
                        executor,
                        &frame.plan_id,
                    )?;
                    match field {
                        Some(field) => frame.set_field(attribute, field),
                        None => {
                            if frame.field(&attribute).is_none() {
                                frame.set_field(attribute, FieldValue::Absent);
                            }
                        }
                    }
                    continue;
                }
            }
        }
        let action = row.absent_action().unwrap_or(AbsentAction::Skip);
        match action {
            AbsentAction::Set => {
                if frame.present_attributes.contains(&attribute) {
                    // An alias sibling row hydrated the attribute; the absent
                    // spelling must not clobber real data.
                    continue;
                }
                let field = absent_set_value(executor, &frame.plan_id, &frame.plan.model, row)?;
                match field {
                    Some(field) => frame.set_field(attribute, field),
                    None => {
                        if frame.field(&attribute).is_none() {
                            frame.set_field(attribute, FieldValue::Absent);
                        }
                    }
                }
            }
            AbsentAction::Skip => {
                if frame.field(&attribute).is_none() {
                    frame.set_field(attribute, FieldValue::Absent);
                }
            }
            AbsentAction::Walk => {
                return Err(ExecutionError::Fallback {
                    plan_id: frame.plan_id.clone(),
                    detail: format!("absent attribute {attribute} requires the interpretive walk"),
                });
            }
        }
    }

    // Collect unclaimed document keys into the unmapped target.
    if let Some(unmapped) = frame.plan.unmapped_row() {
        if let Some(object) = frame.document.value().as_object() {
            let mut extras = Vec::new();
            for (key, value) in object.entries() {
                if !unmapped.claimed.contains(key) {
                    extras.push((key.clone(), value.clone()));
                }
            }
            if !extras.is_empty() {
                let merged = match frame.field(&unmapped.target) {
                    Some(FieldValue::Value(HydratedValue::Raw(Value::Object(existing)))) => {
                        let mut map = existing.clone();
                        for (key, value) in extras {
                            map.insert(key, value);
                        }
                        Value::Object(map)
                    }
                    _ => Value::Object(ObjectMap::from_pairs(extras)),
                };
                frame.set_field(
                    unmapped.target,
                    FieldValue::Value(HydratedValue::Raw(merged)),
                );
            }
        }
    }

    Ok(HydratedModel {
        plan_id: frame.plan_id.clone(),
        model: frame.plan.model.clone(),
        fields: std::mem::take(&mut frame.fields),
        present_attributes: std::mem::take(&mut frame.present_attributes),
        content_order: Vec::new(),
    })
}

fn absent_set_value(
    executor: &Executor,
    plan_id: &str,
    model: &str,
    row: &KvRow,
) -> Result<Option<FieldValue>, ExecutionError> {
    let collection = row.collection();
    let map = row_value_map(executor, row, plan_id)?;
    if let Some(default) = row.default_value() {
        return match row {
            KvRow::Scalar { scalar_type, .. } => {
                if let Some(state) = default_state(default) {
                    if let Some(action) = map.as_ref().and_then(|m| m.action_from(state)) {
                        return apply_from_action(
                            scalar_type,
                            collection,
                            action,
                            state == "empty",
                            default,
                            executor,
                            plan_id,
                        );
                    }
                }
                hydrate_scalar_field(executor, plan_id, scalar_type, collection, default).map(Some)
            }
            KvRow::Model { .. } | KvRow::ChildMap { .. } => {
                if default.is_null() {
                    Ok(Some(FieldValue::Null))
                } else {
                    Err(ExecutionError::Fallback {
                        plan_id: plan_id.to_owned(),
                        detail: "malformed plan: Set absent action with a non-nil model default"
                            .into(),
                    })
                }
            }
            KvRow::Unmapped { .. } => Ok(Some(FieldValue::Absent)),
        };
    }
    // A host executable default runs for an absent Set row with no static
    // default. The bridge is consulted only when it handles the call; the
    // returned neutral value casts through the row's scalar type.
    if executor.host_bridge().is_some() {
        if let Some(attribute) = row.attribute() {
            let call = HostCall::executable_default(model.to_owned(), attribute.to_owned());
            if executor.host_handles(&call) {
                let value = executor.invoke_host_value(&call, Value::Null)?;
                return match row {
                    KvRow::Scalar {
                        scalar_type,
                        collection,
                        ..
                    } => hydrate_scalar_field(executor, plan_id, scalar_type, *collection, &value)
                        .map(Some),
                    KvRow::Model { .. } | KvRow::ChildMap { .. } => {
                        if value.is_null() {
                            Ok(Some(FieldValue::Null))
                        } else {
                            Ok(Some(FieldValue::Value(HydratedValue::Raw(value))))
                        }
                    }
                    KvRow::Unmapped { .. } => Ok(Some(FieldValue::Absent)),
                };
            }
        }
    }
    if let KvRow::Scalar {
        scalar_type,
        collection,
        ..
    } = row
    {
        if *collection && row.empty_collection_default() {
            if let Some(action) = map.as_ref().and_then(|m| m.action_from("empty")) {
                return match action {
                    ValueMapAction::Nil => Ok(Some(FieldValue::Null)),
                    ValueMapAction::Omitted => Ok(None),
                    ValueMapAction::Empty => Ok(Some(empty_scalar_field(scalar_type, true))),
                    ValueMapAction::Bool(flag) => Ok(Some(FieldValue::Value(
                        HydratedValue::Scalar(ScalarValue::Boolean(flag)),
                    ))),
                };
            }
            return Ok(Some(FieldValue::Value(HydratedValue::Array(Vec::new()))));
        }
        if let Some(action) = map.as_ref().and_then(|m| m.action_from("omitted")) {
            return match action {
                ValueMapAction::Nil => Ok(Some(FieldValue::Null)),
                ValueMapAction::Omitted => Ok(None),
                ValueMapAction::Empty => Ok(Some(empty_scalar_field(scalar_type, *collection))),
                ValueMapAction::Bool(flag) => Ok(Some(FieldValue::Value(HydratedValue::Scalar(
                    ScalarValue::Boolean(flag),
                )))),
            };
        }
    }
    if collection && row.empty_collection_default() {
        return Ok(Some(FieldValue::Value(HydratedValue::Array(Vec::new()))));
    }
    Ok(Some(FieldValue::Null))
}

fn default_state(value: &Value) -> Option<&'static str> {
    if value.is_null() {
        Some("nil")
    } else if value_is_empty(value) {
        Some("empty")
    } else {
        None
    }
}

/// Whether a key-value occurrence satisfies every `when_attribute` pair: the
/// item must be an object whose key carries the expected value under Ruby's
/// `actual.to_s == expected.to_s` comparison.
pub(crate) fn kv_item_matches_when(item: &Value, pairs: &BTreeMap<String, String>) -> bool {
    let Some(object) = item.as_object() else {
        return false;
    };
    pairs.iter().all(|(name, expected)| {
        object
            .get(name)
            .and_then(ruby_wire_text)
            .is_some_and(|actual| actual == *expected)
    })
}

/// The Ruby `to_s` spelling of a non-nil wire value used by the discriminator
/// comparison (`nil` never matches).
fn ruby_wire_text(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.clone()),
        Value::Bool(flag) => Some(flag.to_string()),
        Value::Null => None,
        other => Some(other.to_json_string()),
    }
}

/// Discriminator keys tested by a partition group, in declaration order and
/// without duplicates.
fn partition_tested_names(rows: &[KvRow], group: &KvPartitionGroup) -> Vec<String> {
    let mut tested: Vec<String> = Vec::new();
    for &ri in &group.rows {
        for name in rows[ri].when_attribute().keys() {
            if !tested.contains(name) {
                tested.push(name.clone());
            }
        }
    }
    tested
}

/// Ruby's `inspect` spelling of a wire value in the unclaimed-item diagnostic.
fn ruby_inspect(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(format!(
            "\"{}\"",
            text.replace('\\', "\\\\").replace('"', "\\\"")
        )),
        Value::Number(number) => Some(number.clone()),
        Value::Bool(flag) => Some(flag.to_string()),
        Value::Null => None,
        other => Some(other.to_json_string()),
    }
}

/// The `unmatched: :raise` diagnostic Ruby raises as
/// `Lutaml::Model::UnknownDiscriminatorError` for key-value formats.
fn kv_unmatched_detail(wire: &str, item: &Value, tested: &[String]) -> String {
    let object = item.as_object();
    let values: Vec<String> = tested
        .iter()
        .filter_map(|name| {
            let value = object?.get(name)?;
            if matches!(value, Value::Null | Value::Bool(false)) {
                return None;
            }
            Some(format!("{name}={}", ruby_inspect(value)?))
        })
        .collect();
    format!(
        "Item at <{wire}> ({}) is claimed by no rule: it matches no when_attribute discriminator and no plain rule shares the key. Cover the value, add a plain rule, or opt out with unmatched: :drop",
        values.join(", ")
    )
}
