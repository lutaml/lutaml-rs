//! The kernel-owned instance graph: state, mutation operations, cycle
//! detection, dirty tracking, paths, and snapshot wire state.

use super::error::{ErrorCode, GraphError};
use super::model::{
    AttributeKey, AttributeSelector, AttributeSpec, AttributeType, GraphSchema, NodeId,
    QualifiedName,
};
use super::node::{
    DirtyAspect, DirtyState, Link, LinkEdge, MutationRecord, Node, ResidueToken, Slot, SlotValue,
};
use super::path::{GraphPath, Lens, LensKind, PathStep};
use super::source::SourceSpan;
use super::value::{graph_value_from_hydrated, GraphValue, InputValue};
use crate::edit::{DeltaError, DELTA_SCHEMA_CHANGED, DELTA_UNSUPPORTED};
use crate::executor::cast_builtin;
use crate::value::Value;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

/// Wire/state version of the live instance graph.
pub const GRAPH_WIRE_VERSION: u32 = 1;

fn default_graph_version() -> u32 {
    GRAPH_WIRE_VERSION
}

/// A complete, self-contained graph state snapshot. Includes the schema,
/// node arena, root handle, revision counter, mutation log, and dirty sets.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GraphSnapshot {
    #[serde(default = "default_graph_version")]
    pub graph_version: u32,
    pub schema: GraphSchema,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root: Option<NodeId>,
    #[serde(default)]
    pub nodes: Vec<Node>,
    pub next_node_id: u64,
    #[serde(default)]
    pub revision: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mutation_log: Vec<MutationRecord>,
    #[serde(default, skip_serializing_if = "DirtyState::is_empty")]
    pub dirty: DirtyState,
}

impl GraphSnapshot {
    pub fn to_json(&self) -> Result<String, GraphError> {
        serde_json::to_string(self)
            .map_err(|error| GraphError::new(ErrorCode::InvalidWire, error.to_string()))
    }

    pub fn from_json(input: &str) -> Result<Self, GraphError> {
        let snapshot: Self = serde_json::from_str(input)
            .map_err(|error| GraphError::new(ErrorCode::InvalidWire, error.to_string()))?;
        if snapshot.graph_version != GRAPH_WIRE_VERSION {
            return Err(GraphError::new(
                ErrorCode::UnsupportedVersion,
                format!(
                    "unsupported graph_version {} (supported: {GRAPH_WIRE_VERSION})",
                    snapshot.graph_version
                ),
            ));
        }
        Ok(snapshot)
    }
}

/// The live typed instance graph.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstanceGraph {
    schema: GraphSchema,
    root: Option<NodeId>,
    nodes: BTreeMap<NodeId, Node>,
    next_node_id: u64,
    revision: u64,
    mutation_log: Vec<MutationRecord>,
    dirty: DirtyState,
}

impl InstanceGraph {
    pub fn new(schema: GraphSchema) -> Self {
        Self {
            schema,
            root: None,
            nodes: BTreeMap::new(),
            next_node_id: 1,
            revision: 0,
            mutation_log: Vec::new(),
            dirty: DirtyState::new(),
        }
    }

    pub fn with_schema(schema: GraphSchema) -> Self {
        Self::new(schema)
    }

    /// Validate a schema and create an empty graph from it.
    pub fn from_schema(schema: GraphSchema) -> Result<Self, GraphError> {
        schema.validate()?;
        Ok(Self::new(schema))
    }

    /// Parse a schema document and create an empty graph from it. This is the
    /// shared constructor every host binding uses for graph creation/schema
    /// registration.
    pub fn from_schema_json(input: &str) -> Result<Self, GraphError> {
        let schema = GraphSchema::from_json(input)?;
        Self::from_schema(schema)
    }

    pub fn schema_json(&self) -> Result<String, GraphError> {
        self.schema.to_json()
    }

    pub fn schema(&self) -> &GraphSchema {
        &self.schema
    }

    pub fn root(&self) -> Option<NodeId> {
        self.root
    }

    pub fn root_node(&self) -> Option<&Node> {
        self.root.and_then(|id| self.nodes.get(&id))
    }

    pub fn node(&self, node: NodeId) -> Option<&Node> {
        self.nodes.get(&node)
    }

    pub fn nodes(&self) -> &BTreeMap<NodeId, Node> {
        &self.nodes
    }

    pub fn node_count(&self) -> usize {
        self.nodes.len()
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn mutation_log(&self) -> &[MutationRecord] {
        &self.mutation_log
    }

    pub fn dirty(&self) -> &DirtyState {
        &self.dirty
    }

    /// Materialize the dirty sets as a neutral value map
    /// (`{"nodes": [...], "attributes": [...], "aspects": [...]}`).
    pub fn dirty_value(&self) -> Result<Value, GraphError> {
        serde_json::to_value(&self.dirty)
            .map(Value::from)
            .map_err(|error| GraphError::new(ErrorCode::InvalidWire, error.to_string()))
    }

    /// Materialize the ordered mutation log as a neutral value map array.
    pub fn mutation_log_value(&self) -> Result<Value, GraphError> {
        serde_json::to_value(&self.mutation_log)
            .map(Value::from)
            .map_err(|error| GraphError::new(ErrorCode::InvalidWire, error.to_string()))
    }

    pub fn dirty_nodes(&self) -> &BTreeSet<NodeId> {
        self.dirty.dirty_nodes()
    }

    pub fn dirty_attributes(&self, node: NodeId) -> Option<&BTreeSet<AttributeKey>> {
        self.dirty.dirty_attributes(node)
    }

    pub fn dirty_aspects(&self, node: NodeId) -> Option<&BTreeSet<DirtyAspect>> {
        self.dirty.dirty_aspects(node)
    }

    pub fn clear_dirty(&mut self) {
        self.dirty.clear();
    }

    /// Attach or clear the source span metadata of a node. Span metadata is
    /// not a structural mutation and does not bump the revision or dirty sets.
    pub fn set_source_span(
        &mut self,
        node: NodeId,
        span: Option<SourceSpan>,
    ) -> Result<(), GraphError> {
        let owner = self
            .nodes
            .get_mut(&node)
            .ok_or_else(|| unknown_node(node))?;
        owner.source_span = span;
        Ok(())
    }

    /// The source span metadata attached to a node, when present.
    pub fn source_span(&self, node: NodeId) -> Option<SourceSpan> {
        self.nodes.get(&node).and_then(|owner| owner.source_span)
    }

    pub fn require_node(&self, node: NodeId) -> Result<&Node, GraphError> {
        self.nodes.get(&node).ok_or_else(|| unknown_node(node))
    }

    pub fn set_root(&mut self, node: NodeId) -> Result<(), GraphError> {
        self.require_node(node)?;
        if self.root == Some(node) {
            return Ok(());
        }
        self.root = Some(node);
        self.dirty.mark_node(node);
        self.record("set_root", Some(node), None, None, None);
        Ok(())
    }

    fn record(
        &mut self,
        op: &str,
        node: Option<NodeId>,
        attribute: Option<String>,
        index: Option<usize>,
        path: Option<String>,
    ) {
        self.revision += 1;
        let seq = self.revision;
        self.mutation_log.push(MutationRecord {
            seq,
            op: op.to_owned(),
            node,
            attribute,
            index,
            path,
        });
    }

    // ---- Node lifecycle -----------------------------------------------------

    /// Create a standalone node. The first node created becomes the graph root.
    pub fn create_node(
        &mut self,
        model_id: &str,
        name: Option<QualifiedName>,
        namespace_prefix: Option<String>,
    ) -> Result<NodeId, GraphError> {
        let default_name = self
            .schema
            .model(model_id)
            .ok_or_else(|| {
                GraphError::new(ErrorCode::UnknownModel, format!("unknown model {model_id}"))
            })?
            .default_name();
        let name = name.unwrap_or(default_name);
        let id = NodeId(self.next_node_id);
        self.next_node_id += 1;
        self.nodes
            .insert(id, Node::new(id, model_id, name, namespace_prefix));
        if self.root.is_none() {
            self.root = Some(id);
        }
        self.dirty.mark_aspect(id, DirtyAspect::Created);
        self.record("create", Some(id), None, None, None);
        Ok(id)
    }

    /// Remove a node from the arena and strip every reference to it from other
    /// nodes (slot node values become null, collection entries/children/links
    /// pointing at it are removed). Shared nodes are only deleted by this
    /// explicit removal; removing one reference never deletes the node.
    pub fn remove_node(&mut self, node: NodeId) -> Result<(), GraphError> {
        self.require_node(node)?;
        self.nodes.remove(&node).ok_or_else(|| unknown_node(node))?;
        if self.root == Some(node) {
            self.root = None;
        }
        let mut affected_attributes: Vec<(NodeId, AttributeKey)> = Vec::new();
        let mut affected_children: Vec<NodeId> = Vec::new();
        let mut affected_links: Vec<NodeId> = Vec::new();
        for (other_id, other) in self.nodes.iter_mut() {
            let other_id = *other_id;
            let mut changed_keys = Vec::new();
            for slot in &mut other.slots {
                let replace_single = match &slot.value {
                    SlotValue::Single {
                        value: GraphValue::Node(id),
                    } => *id == node,
                    _ => false,
                };
                if replace_single {
                    slot.value = SlotValue::Single {
                        value: GraphValue::Null,
                    };
                    changed_keys.push(slot.key.clone());
                    continue;
                }
                if let SlotValue::Collection { items } = &mut slot.value {
                    let before = items.len();
                    items.retain(|item| !matches!(item, GraphValue::Node(id) if *id == node));
                    if items.len() != before {
                        changed_keys.push(slot.key.clone());
                    }
                }
            }
            for key in changed_keys {
                affected_attributes.push((other_id, key));
            }
            let before_children = other.children.len();
            other.children.retain(|id| *id != node);
            if other.children.len() != before_children {
                affected_children.push(other_id);
            }
            let before_links = other.links.len();
            other.links.retain(|edge| edge.to != node);
            if other.links.len() != before_links {
                affected_links.push(other_id);
            }
        }
        for (other, key) in affected_attributes {
            self.dirty.mark_attribute(other, key);
        }
        for other in affected_children {
            self.dirty.mark_aspect(other, DirtyAspect::Children);
        }
        for other in affected_links {
            self.dirty.mark_aspect(other, DirtyAspect::Links);
        }
        self.dirty.mark_aspect(node, DirtyAspect::Removed);
        self.record("remove_node", Some(node), None, None, None);
        Ok(())
    }

    /// Clear a node's slots, children, links, and residue while keeping the
    /// node handle alive. Required declared attributes refuse the clear.
    pub fn clear_node(&mut self, node: NodeId) -> Result<(), GraphError> {
        let removed_keys = {
            let owner = self.require_node(node)?;
            let model = self.schema.model(&owner.model_id);
            if let Some(model) = model {
                for spec in model
                    .attributes
                    .iter()
                    .filter(|attribute| attribute.required)
                {
                    let key = AttributeKey::new(spec.model_id.clone(), spec.attribute_id.clone());
                    if owner.slot(&key).is_some() {
                        return Err(required_attribute(node, &key));
                    }
                }
            }
            let keys: Vec<AttributeKey> = owner.slots.iter().map(|slot| slot.key.clone()).collect();
            let changed = !owner.slots.is_empty()
                || !owner.children.is_empty()
                || !owner.links.is_empty()
                || !owner.residue.is_empty();
            (keys, changed)
        };
        if !removed_keys.1 {
            return Ok(());
        }
        if let Some(owner) = self.nodes.get_mut(&node) {
            owner.slots.clear();
            owner.children.clear();
            owner.links.clear();
            owner.residue.clear();
        }
        for key in removed_keys.0 {
            self.dirty.mark_attribute(node, key);
        }
        self.dirty.mark_aspect(node, DirtyAspect::Children);
        self.dirty.mark_aspect(node, DirtyAspect::Links);
        self.dirty.mark_aspect(node, DirtyAspect::Residue);
        self.record("clear_node", Some(node), None, None, None);
        Ok(())
    }

    // ---- Attribute lookup and casting --------------------------------------

    fn spec_for_selector(
        &self,
        owner: &Node,
        selector: &AttributeSelector,
    ) -> Result<AttributeSpec, GraphError> {
        match selector {
            AttributeSelector::Key {
                model_id,
                attribute_id,
            } => {
                let model = self.schema.model(model_id).ok_or_else(|| {
                    GraphError::new(ErrorCode::UnknownModel, format!("unknown model {model_id}"))
                        .with_node(owner.id)
                })?;
                model.attribute_by_id(attribute_id).cloned().ok_or_else(|| {
                    GraphError::new(
                        ErrorCode::UnknownAttribute,
                        format!("unknown attribute {attribute_id} on model {model_id}"),
                    )
                    .with_node(owner.id)
                    .with_attribute(attribute_id.clone())
                })
            }
            AttributeSelector::Id { attribute_id } => {
                let model = self.schema.model(&owner.model_id).ok_or_else(|| {
                    GraphError::new(
                        ErrorCode::UnknownModel,
                        format!("unknown model {}", owner.model_id),
                    )
                    .with_node(owner.id)
                })?;
                model.attribute_by_id(attribute_id).cloned().ok_or_else(|| {
                    GraphError::new(
                        ErrorCode::UnknownAttribute,
                        format!(
                            "unknown attribute {attribute_id} on model {}",
                            owner.model_id
                        ),
                    )
                    .with_node(owner.id)
                    .with_attribute(attribute_id.clone())
                })
            }
            AttributeSelector::Name {
                namespace_uri,
                local_name,
            } => {
                let name = QualifiedName {
                    namespace_uri: namespace_uri.clone(),
                    local_name: local_name.clone(),
                };
                let model = self.schema.model(&owner.model_id).ok_or_else(|| {
                    GraphError::new(
                        ErrorCode::UnknownModel,
                        format!("unknown model {}", owner.model_id),
                    )
                    .with_node(owner.id)
                })?;
                model.attribute_by_name(&name).cloned().ok_or_else(|| {
                    GraphError::new(
                        ErrorCode::UnknownAttribute,
                        format!(
                            "unknown attribute ({:?}, {local_name}) on model {}",
                            namespace_uri, owner.model_id
                        ),
                    )
                    .with_node(owner.id)
                    .with_attribute(local_name.clone())
                })
            }
        }
    }

    fn resolve_slot_location(
        &self,
        owner: &Node,
        selector: &AttributeSelector,
    ) -> Result<(AttributeKey, QualifiedName, Option<usize>), GraphError> {
        match selector {
            AttributeSelector::Key {
                model_id,
                attribute_id,
            } => {
                let key = AttributeKey::new(model_id.clone(), attribute_id.clone());
                if let Some((index, slot)) = owner
                    .slots
                    .iter()
                    .enumerate()
                    .find(|(_, slot)| slot.key == key)
                {
                    return Ok((key, slot.name.clone(), Some(index)));
                }
                if let Some(spec) = self
                    .schema
                    .model(model_id)
                    .and_then(|model| model.attribute_by_id(attribute_id))
                {
                    return Ok((
                        AttributeKey::new(spec.model_id.clone(), spec.attribute_id.clone()),
                        spec.name.clone(),
                        None,
                    ));
                }
                Err(GraphError::new(
                    ErrorCode::UnknownAttribute,
                    format!("unknown attribute {attribute_id} on model {model_id}"),
                )
                .with_node(owner.id)
                .with_attribute(attribute_id.clone()))
            }
            AttributeSelector::Id { attribute_id } => self.resolve_slot_location(
                owner,
                &AttributeSelector::Key {
                    model_id: owner.model_id.clone(),
                    attribute_id: attribute_id.clone(),
                },
            ),
            AttributeSelector::Name {
                namespace_uri,
                local_name,
            } => {
                let name = QualifiedName {
                    namespace_uri: namespace_uri.clone(),
                    local_name: local_name.clone(),
                };
                if let Some((index, slot)) = owner
                    .slots
                    .iter()
                    .enumerate()
                    .find(|(_, slot)| slot.name == name)
                {
                    return Ok((slot.key.clone(), slot.name.clone(), Some(index)));
                }
                if let Some(spec) = self
                    .schema
                    .model(&owner.model_id)
                    .and_then(|model| model.attribute_by_name(&name))
                {
                    return Ok((
                        AttributeKey::new(spec.model_id.clone(), spec.attribute_id.clone()),
                        spec.name.clone(),
                        None,
                    ));
                }
                Err(GraphError::new(
                    ErrorCode::UnknownAttribute,
                    format!(
                        "unknown attribute ({:?}, {local_name}) on model {}",
                        namespace_uri, owner.model_id
                    ),
                )
                .with_node(owner.id)
                .with_attribute(local_name.clone()))
            }
        }
    }

    fn cast_element(
        &self,
        parent: NodeId,
        spec: &AttributeSpec,
        input: InputValue,
    ) -> Result<GraphValue, GraphError> {
        match input {
            InputValue::Collection(_) => Err(type_mismatch(
                parent,
                spec,
                "expected a single value, got a collection",
            )),
            InputValue::Null => Ok(GraphValue::Null),
            InputValue::Node(target) => {
                let target_node = self.nodes.get(&target).ok_or_else(|| {
                    unknown_node(target).with_attribute(spec.attribute_id.clone())
                })?;
                match &spec.value_type {
                    AttributeType::Model { model_id } => {
                        if &target_node.model_id != model_id {
                            return Err(type_mismatch(
                                parent,
                                spec,
                                &format!(
                                    "attribute expects model {model_id}, got model {}",
                                    target_node.model_id
                                ),
                            ));
                        }
                        self.check_attach_cycle(parent, target, Some(&spec.attribute_id))?;
                        Ok(GraphValue::Node(target))
                    }
                    AttributeType::Any => {
                        self.check_attach_cycle(parent, target, Some(&spec.attribute_id))?;
                        Ok(GraphValue::Node(target))
                    }
                    AttributeType::Builtin { name } => Err(type_mismatch(
                        parent,
                        spec,
                        &format!(
                            "attribute is bound to builtin {} and cannot hold a node",
                            builtin_label(name)
                        ),
                    )),
                }
            }
            InputValue::Value(value) => match &spec.value_type {
                AttributeType::Builtin { name } => {
                    let casted = cast_builtin(name, &value).map_err(|error| {
                        GraphError::new(ErrorCode::CastFailed, error.to_string())
                            .with_node(parent)
                            .with_attribute(spec.attribute_id.clone())
                    })?;
                    graph_value_from_hydrated(casted).map_err(|error| {
                        error
                            .with_node(parent)
                            .with_attribute(spec.attribute_id.clone())
                    })
                }
                AttributeType::Model { model_id } => Err(type_mismatch(
                    parent,
                    spec,
                    &format!("attribute expects a node of model {model_id}"),
                )),
                AttributeType::Any => match value {
                    Value::Null => Ok(GraphValue::Null),
                    other => Ok(GraphValue::Raw(other)),
                },
            },
        }
    }

    fn cast_slot_value(
        &self,
        parent: NodeId,
        spec: &AttributeSpec,
        input: InputValue,
    ) -> Result<SlotValue, GraphError> {
        if spec.collection {
            match input {
                InputValue::Null => Ok(SlotValue::Collection { items: Vec::new() }),
                InputValue::Collection(items) => {
                    let mut casted = Vec::with_capacity(items.len());
                    for item in items {
                        casted.push(self.cast_element(parent, spec, item)?);
                    }
                    Ok(SlotValue::Collection { items: casted })
                }
                _ => Err(GraphError::new(
                    ErrorCode::CollectionRequired,
                    format!(
                        "collection attribute {} requires a collection input",
                        spec.attribute_id
                    ),
                )
                .with_node(parent)
                .with_attribute(spec.attribute_id.clone())),
            }
        } else {
            match input {
                InputValue::Collection(_) => Err(type_mismatch(
                    parent,
                    spec,
                    "single-valued attribute cannot accept a collection",
                )),
                other => Ok(SlotValue::Single {
                    value: self.cast_element(parent, spec, other)?,
                }),
            }
        }
    }

    fn check_attach_cycle(
        &self,
        parent: NodeId,
        child: NodeId,
        attribute: Option<&str>,
    ) -> Result<(), GraphError> {
        if parent == child || self.reaches(child, parent) {
            let error = GraphError::new(
                ErrorCode::CyclicReference,
                format!("attaching node {child} under node {parent} would create a cycle"),
            )
            .with_node(parent);
            return Err(match attribute {
                Some(attribute) => error.with_attribute(attribute.to_owned()),
                None => error,
            });
        }
        Ok(())
    }

    fn neighbors_of_node(node: &Node) -> Vec<NodeId> {
        let mut out = Vec::new();
        out.extend(node.children.iter().copied());
        for slot in &node.slots {
            match &slot.value {
                SlotValue::Single {
                    value: GraphValue::Node(id),
                } => out.push(*id),
                SlotValue::Collection { items } => {
                    out.extend(items.iter().filter_map(|item| match item {
                        GraphValue::Node(id) => Some(*id),
                        _ => None,
                    }));
                }
                _ => {}
            }
        }
        for edge in &node.links {
            out.push(edge.to);
        }
        out
    }

    fn neighbors(&self, node: NodeId) -> Vec<NodeId> {
        match self.nodes.get(&node) {
            Some(node) => Self::neighbors_of_node(node),
            None => Vec::new(),
        }
    }

    /// Whether `target` is reachable from `start` through containment or link
    /// edges (starting at `start` itself counts).
    pub fn reaches(&self, start: NodeId, target: NodeId) -> bool {
        if start == target {
            return true;
        }
        let mut seen = BTreeSet::new();
        let mut queue = VecDeque::new();
        seen.insert(start);
        queue.push_back(start);
        while let Some(current) = queue.pop_front() {
            for next in self.neighbors(current) {
                if next == target {
                    return true;
                }
                if seen.insert(next) {
                    queue.push_back(next);
                }
            }
        }
        false
    }

    // ---- Attribute operations ----------------------------------------------

    /// Resolve an attribute selector against a node's model metadata.
    pub fn attribute_spec(
        &self,
        node: NodeId,
        selector: &AttributeSelector,
    ) -> Result<AttributeSpec, GraphError> {
        let owner = self.require_node(node)?;
        self.spec_for_selector(owner, selector)
    }

    pub fn get_attribute(
        &self,
        node: NodeId,
        selector: &AttributeSelector,
    ) -> Result<Slot, GraphError> {
        let owner = self.require_node(node)?;
        let (key, name, existing_index) = self.resolve_slot_location(owner, selector)?;
        match existing_index {
            Some(index) => Ok(owner.slots[index].clone()),
            None => Ok(Slot::new(key, name, SlotValue::Absent)),
        }
    }

    pub fn set_attribute(
        &mut self,
        node: NodeId,
        selector: &AttributeSelector,
        input: InputValue,
    ) -> Result<Slot, GraphError> {
        let (spec, key, name) = {
            let owner = self.require_node(node)?;
            let spec = self.spec_for_selector(owner, selector)?;
            let key = AttributeKey::new(spec.model_id.clone(), spec.attribute_id.clone());
            let name = spec.name.clone();
            (spec, key, name)
        };
        let value = self.cast_slot_value(node, &spec, input)?;
        let slot = Slot::new(key.clone(), name, value);
        self.store_slot(node, slot.clone());
        self.dirty.mark_attribute(node, key.clone());
        self.record("set", Some(node), Some(key.to_string()), None, None);
        Ok(slot)
    }

    pub fn get_entry(
        &self,
        node: NodeId,
        selector: &AttributeSelector,
        index: usize,
    ) -> Result<GraphValue, GraphError> {
        let owner = self.require_node(node)?;
        let (key, _name, existing_index) = self.resolve_slot_location(owner, selector)?;
        let Some(slot_index) = existing_index else {
            return Err(index_out_of_bounds(node, &key, index, 0));
        };
        let slot = &owner.slots[slot_index];
        let items = match &slot.value {
            SlotValue::Collection { items } => items,
            _ => return Err(not_a_collection(node, &key)),
        };
        items
            .get(index)
            .cloned()
            .ok_or_else(|| index_out_of_bounds(node, &key, index, items.len()))
    }

    pub fn insert_collection(
        &mut self,
        node: NodeId,
        selector: &AttributeSelector,
        index: Option<usize>,
        input: InputValue,
    ) -> Result<usize, GraphError> {
        let (spec, key, name) = {
            let owner = self.require_node(node)?;
            let spec = self.spec_for_selector(owner, selector)?;
            let key = AttributeKey::new(spec.model_id.clone(), spec.attribute_id.clone());
            let name = spec.name.clone();
            (spec, key, name)
        };
        if !spec.collection {
            return Err(not_a_collection(node, &key));
        }
        let value = self.cast_element(node, &spec, input)?;
        let existing = {
            let owner = self.require_node(node)?;
            owner
                .slot(&key)
                .or_else(|| owner.slot_by_name(&name))
                .map(|slot| slot.value.clone())
        };
        let mut items = match existing {
            None | Some(SlotValue::Absent) => Vec::new(),
            Some(SlotValue::Collection { items }) => items,
            Some(SlotValue::Single {
                value: GraphValue::Null,
            }) => Vec::new(),
            Some(_) => return Err(not_a_collection(node, &key)),
        };
        let position = index.unwrap_or(items.len());
        if position > items.len() {
            return Err(index_out_of_bounds(node, &key, position, items.len()));
        }
        items.insert(position, value);
        self.store_slot(
            node,
            Slot::new(key.clone(), name, SlotValue::Collection { items }),
        );
        self.dirty.mark_attribute(node, key.clone());
        self.record(
            "insert",
            Some(node),
            Some(key.to_string()),
            Some(position),
            None,
        );
        Ok(position)
    }

    pub fn set_entry(
        &mut self,
        node: NodeId,
        selector: &AttributeSelector,
        index: usize,
        input: InputValue,
    ) -> Result<GraphValue, GraphError> {
        let (spec, key, name) = {
            let owner = self.require_node(node)?;
            let spec = self.spec_for_selector(owner, selector)?;
            let key = AttributeKey::new(spec.model_id.clone(), spec.attribute_id.clone());
            let name = spec.name.clone();
            (spec, key, name)
        };
        if !spec.collection {
            return Err(not_a_collection(node, &key));
        }
        let value = self.cast_element(node, &spec, input)?;
        let mut items = {
            let owner = self.require_node(node)?;
            let slot = owner
                .slot(&key)
                .or_else(|| owner.slot_by_name(&name))
                .ok_or_else(|| index_out_of_bounds(node, &key, index, 0))?;
            match &slot.value {
                SlotValue::Collection { items } => items.clone(),
                _ => return Err(not_a_collection(node, &key)),
            }
        };
        if index >= items.len() {
            return Err(index_out_of_bounds(node, &key, index, items.len()));
        }
        items[index] = value.clone();
        self.store_slot(
            node,
            Slot::new(key.clone(), name, SlotValue::Collection { items }),
        );
        self.dirty.mark_attribute(node, key.clone());
        self.record(
            "set_entry",
            Some(node),
            Some(key.to_string()),
            Some(index),
            None,
        );
        Ok(value)
    }

    pub fn remove_entry(
        &mut self,
        node: NodeId,
        selector: &AttributeSelector,
        index: usize,
    ) -> Result<GraphValue, GraphError> {
        let (key, name, mut items) = {
            let owner = self.require_node(node)?;
            let (key, name, slot_index) = self.resolve_slot_location(owner, selector)?;
            let Some(slot_index) = slot_index else {
                return Err(index_out_of_bounds(node, &key, index, 0));
            };
            let items = match &owner.slots[slot_index].value {
                SlotValue::Collection { items } => items.clone(),
                _ => return Err(not_a_collection(node, &key)),
            };
            (key, name, items)
        };
        if index >= items.len() {
            return Err(index_out_of_bounds(node, &key, index, items.len()));
        }
        let removed = items.remove(index);
        self.store_slot(
            node,
            Slot::new(key.clone(), name, SlotValue::Collection { items }),
        );
        self.dirty.mark_attribute(node, key.clone());
        self.record(
            "remove_entry",
            Some(node),
            Some(key.to_string()),
            Some(index),
            None,
        );
        Ok(removed)
    }

    /// Move an entry within a collection attribute from `from` to the final
    /// index `to`.
    pub fn move_collection(
        &mut self,
        node: NodeId,
        selector: &AttributeSelector,
        from: usize,
        to: usize,
    ) -> Result<usize, GraphError> {
        let (key, name, mut items) = {
            let owner = self.require_node(node)?;
            let (key, name, slot_index) = self.resolve_slot_location(owner, selector)?;
            let Some(slot_index) = slot_index else {
                return Err(index_out_of_bounds(node, &key, from, 0));
            };
            let items = match &owner.slots[slot_index].value {
                SlotValue::Collection { items } => items.clone(),
                _ => return Err(not_a_collection(node, &key)),
            };
            (key, name, items)
        };
        if from >= items.len() {
            return Err(index_out_of_bounds(node, &key, from, items.len()));
        }
        if to >= items.len() {
            return Err(index_out_of_bounds(node, &key, to, items.len()));
        }
        if from == to {
            return Ok(to);
        }
        let item = items.remove(from);
        items.insert(to, item);
        self.store_slot(
            node,
            Slot::new(key.clone(), name, SlotValue::Collection { items }),
        );
        self.dirty.mark_attribute(node, key.clone());
        self.record("move", Some(node), Some(key.to_string()), Some(to), None);
        Ok(to)
    }

    pub fn remove_attribute(
        &mut self,
        node: NodeId,
        selector: &AttributeSelector,
    ) -> Result<Option<Slot>, GraphError> {
        let (spec, key, name) = {
            let owner = self.require_node(node)?;
            let spec = self.spec_for_selector(owner, selector)?;
            let key = AttributeKey::new(spec.model_id.clone(), spec.attribute_id.clone());
            let name = spec.name.clone();
            (spec, key, name)
        };
        if spec.required {
            return Err(required_attribute(node, &key));
        }
        let removed = {
            let owner = self
                .nodes
                .get_mut(&node)
                .ok_or_else(|| unknown_node(node))?;
            if owner.slot(&key).is_some() {
                owner.remove_slot(&key)
            } else if let Some(index) = owner.slots.iter().position(|slot| slot.name == name) {
                Some(owner.slots.remove(index))
            } else {
                None
            }
        };
        if removed.is_some() {
            self.dirty.mark_attribute(node, key.clone());
            self.record(
                "remove_attribute",
                Some(node),
                Some(key.to_string()),
                None,
                None,
            );
        }
        Ok(removed)
    }

    pub fn clear_attribute(
        &mut self,
        node: NodeId,
        selector: &AttributeSelector,
    ) -> Result<(), GraphError> {
        let (spec, key, name) = {
            let owner = self.require_node(node)?;
            let spec = self.spec_for_selector(owner, selector)?;
            let key = AttributeKey::new(spec.model_id.clone(), spec.attribute_id.clone());
            let name = spec.name.clone();
            (spec, key, name)
        };
        if spec.required {
            return Err(required_attribute(node, &key));
        }
        let changed = {
            let owner = self
                .nodes
                .get_mut(&node)
                .ok_or_else(|| unknown_node(node))?;
            let index = owner
                .slots
                .iter()
                .position(|slot| slot.key == key || slot.name == name);
            match index {
                None => false,
                Some(index) if spec.collection => {
                    let already_empty = matches!(
                        &owner.slots[index].value,
                        SlotValue::Collection { items } if items.is_empty()
                    );
                    if already_empty {
                        false
                    } else {
                        owner.slots[index].value = SlotValue::Collection { items: Vec::new() };
                        true
                    }
                }
                Some(index) => {
                    owner.slots.remove(index);
                    true
                }
            }
        };
        if changed {
            self.dirty.mark_attribute(node, key.clone());
            self.record("clear", Some(node), Some(key.to_string()), None, None);
        }
        Ok(())
    }

    // ---- Ordered children ---------------------------------------------------

    pub fn attach_child(
        &mut self,
        parent: NodeId,
        child: NodeId,
        index: Option<usize>,
    ) -> Result<usize, GraphError> {
        self.require_node(parent)?;
        self.require_node(child)?;
        self.check_attach_cycle(parent, child, None)?;
        let len = self.require_node(parent)?.children.len();
        let position = index.unwrap_or(len);
        if position > len {
            return Err(GraphError::new(
                ErrorCode::IndexOutOfBounds,
                format!("child index {position} out of bounds for length {len}"),
            )
            .with_node(parent));
        }
        if let Some(owner) = self.nodes.get_mut(&parent) {
            owner.children.insert(position, child);
        }
        self.dirty.mark_aspect(parent, DirtyAspect::Children);
        self.record("attach", Some(parent), None, Some(position), None);
        Ok(position)
    }

    pub fn remove_child(&mut self, parent: NodeId, index: usize) -> Result<NodeId, GraphError> {
        let removed = {
            let owner = self
                .nodes
                .get_mut(&parent)
                .ok_or_else(|| unknown_node(parent))?;
            if index >= owner.children.len() {
                let len = owner.children.len();
                return Err(GraphError::new(
                    ErrorCode::IndexOutOfBounds,
                    format!("child index {index} out of bounds for length {len}"),
                )
                .with_node(parent));
            }
            owner.children.remove(index)
        };
        self.dirty.mark_aspect(parent, DirtyAspect::Children);
        self.record("remove_child", Some(parent), None, Some(index), None);
        Ok(removed)
    }

    pub fn move_child(
        &mut self,
        parent: NodeId,
        from: usize,
        to: usize,
    ) -> Result<usize, GraphError> {
        let len = self.require_node(parent)?.children.len();
        if from >= len {
            return Err(GraphError::new(
                ErrorCode::IndexOutOfBounds,
                format!("child index {from} out of bounds for length {len}"),
            )
            .with_node(parent));
        }
        if to >= len {
            return Err(GraphError::new(
                ErrorCode::IndexOutOfBounds,
                format!("child index {to} out of bounds for length {len}"),
            )
            .with_node(parent));
        }
        if from == to {
            return Ok(to);
        }
        if let Some(owner) = self.nodes.get_mut(&parent) {
            let child = owner.children.remove(from);
            owner.children.insert(to, child);
        }
        self.dirty.mark_aspect(parent, DirtyAspect::Children);
        self.record("move_child", Some(parent), None, Some(to), None);
        Ok(to)
    }

    pub fn clear_children(&mut self, parent: NodeId) -> Result<(), GraphError> {
        let changed = {
            let owner = self
                .nodes
                .get_mut(&parent)
                .ok_or_else(|| unknown_node(parent))?;
            let changed = !owner.children.is_empty();
            owner.children.clear();
            changed
        };
        if changed {
            self.dirty.mark_aspect(parent, DirtyAspect::Children);
            self.record("clear_children", Some(parent), None, None, None);
        }
        Ok(())
    }

    pub fn children_of(&self, node: NodeId) -> Result<&[NodeId], GraphError> {
        Ok(&self.require_node(node)?.children)
    }

    /// Replace the ordered structural child list of `parent`. Every child
    /// must exist and must not close a containment/link cycle through
    /// `parent`.
    pub fn set_children(
        &mut self,
        parent: NodeId,
        children: Vec<NodeId>,
    ) -> Result<(), GraphError> {
        self.require_node(parent)?;
        for child in &children {
            self.require_node(*child)?;
            self.check_attach_cycle(parent, *child, None)?;
        }
        let unchanged = self.require_node(parent)?.children == children;
        if unchanged {
            return Ok(());
        }
        if let Some(owner) = self.nodes.get_mut(&parent) {
            owner.children = children;
        }
        self.dirty.mark_aspect(parent, DirtyAspect::Children);
        self.record("set_children", Some(parent), None, None, None);
        Ok(())
    }

    /// Replace one structural child by index.
    pub fn set_child(
        &mut self,
        parent: NodeId,
        index: usize,
        child: NodeId,
    ) -> Result<(), GraphError> {
        self.require_node(parent)?;
        self.require_node(child)?;
        let len = self.require_node(parent)?.children.len();
        if index >= len {
            return Err(GraphError::new(
                ErrorCode::IndexOutOfBounds,
                format!("child index {index} out of bounds for length {len}"),
            )
            .with_node(parent));
        }
        self.check_attach_cycle(parent, child, None)?;
        if self.require_node(parent)?.children[index] == child {
            return Ok(());
        }
        if let Some(owner) = self.nodes.get_mut(&parent) {
            owner.children[index] = child;
        }
        self.dirty.mark_aspect(parent, DirtyAspect::Children);
        self.record("set_child", Some(parent), None, Some(index), None);
        Ok(())
    }

    // ---- Links --------------------------------------------------------------

    /// Add a directed link. Self links and links that would close a cycle
    /// across the combined containment+link graph are refused. Duplicate
    /// identical edges are idempotent.
    pub fn link(
        &mut self,
        from: NodeId,
        to: NodeId,
        label: Option<QualifiedName>,
    ) -> Result<(), GraphError> {
        self.require_node(from)?;
        self.require_node(to)?;
        if from == to || self.reaches(to, from) {
            return Err(GraphError::new(
                ErrorCode::CyclicReference,
                format!("linking node {from} to node {to} would create a cycle"),
            )
            .with_node(from));
        }
        let edge = LinkEdge::new(to, label);
        let exists = self
            .require_node(from)?
            .links
            .iter()
            .any(|existing| existing.to == edge.to && existing.label == edge.label);
        if exists {
            return Ok(());
        }
        if let Some(source) = self.nodes.get_mut(&from) {
            source.links.push(edge);
        }
        self.dirty.mark_aspect(from, DirtyAspect::Links);
        self.record("link", Some(from), None, None, None);
        Ok(())
    }

    /// Remove links from `from` to `to`. With `label: None`, every link to
    /// `to` is removed; with `label: Some(name)`, only that labelled link.
    pub fn unlink(
        &mut self,
        from: NodeId,
        to: NodeId,
        label: Option<QualifiedName>,
    ) -> Result<(), GraphError> {
        self.require_node(from)?;
        self.require_node(to)?;
        let removed = {
            let source = self
                .nodes
                .get_mut(&from)
                .ok_or_else(|| unknown_node(from))?;
            let before = source.links.len();
            source.links.retain(|edge| {
                let matches_to = edge.to == to;
                let matches_label = match &label {
                    Some(expected) => edge.label.as_ref() == Some(expected),
                    None => true,
                };
                !(matches_to && matches_label)
            });
            before - source.links.len()
        };
        if removed == 0 {
            return Err(GraphError::new(
                ErrorCode::LinkNotFound,
                format!("no link from node {from} to node {to}"),
            )
            .with_node(from));
        }
        self.dirty.mark_aspect(from, DirtyAspect::Links);
        self.record("unlink", Some(from), None, None, None);
        Ok(())
    }

    fn check_link_edge(&self, from: NodeId, to: NodeId) -> Result<(), GraphError> {
        self.require_node(from)?;
        self.require_node(to)?;
        if from == to || self.reaches(to, from) {
            return Err(GraphError::new(
                ErrorCode::CyclicReference,
                format!("linking node {from} to node {to} would create a cycle"),
            )
            .with_node(from));
        }
        Ok(())
    }

    /// Replace the ordered outgoing link list of `from`.
    pub fn set_links(&mut self, from: NodeId, edges: Vec<LinkEdge>) -> Result<(), GraphError> {
        self.require_node(from)?;
        for edge in &edges {
            self.check_link_edge(from, edge.to)?;
        }
        if self.require_node(from)?.links == edges {
            return Ok(());
        }
        if let Some(source) = self.nodes.get_mut(&from) {
            source.links = edges;
        }
        self.dirty.mark_aspect(from, DirtyAspect::Links);
        self.record("set_links", Some(from), None, None, None);
        Ok(())
    }

    /// Replace one outgoing link edge by index.
    pub fn set_link(
        &mut self,
        from: NodeId,
        index: usize,
        edge: LinkEdge,
    ) -> Result<(), GraphError> {
        self.require_node(from)?;
        let len = self.require_node(from)?.links.len();
        if index >= len {
            return Err(GraphError::new(
                ErrorCode::IndexOutOfBounds,
                format!("link index {index} out of bounds for length {len}"),
            )
            .with_node(from));
        }
        self.check_link_edge(from, edge.to)?;
        if self.require_node(from)?.links[index] == edge {
            return Ok(());
        }
        if let Some(source) = self.nodes.get_mut(&from) {
            source.links[index] = edge;
        }
        self.dirty.mark_aspect(from, DirtyAspect::Links);
        self.record("set_link", Some(from), None, Some(index), None);
        Ok(())
    }

    /// Insert an outgoing link edge at `index` (append when `None`).
    pub fn insert_link(
        &mut self,
        from: NodeId,
        index: Option<usize>,
        edge: LinkEdge,
    ) -> Result<usize, GraphError> {
        self.require_node(from)?;
        self.check_link_edge(from, edge.to)?;
        let len = self.require_node(from)?.links.len();
        let position = index.unwrap_or(len);
        if position > len {
            return Err(GraphError::new(
                ErrorCode::IndexOutOfBounds,
                format!("link index {position} out of bounds for length {len}"),
            )
            .with_node(from));
        }
        if let Some(source) = self.nodes.get_mut(&from) {
            source.links.insert(position, edge);
        }
        self.dirty.mark_aspect(from, DirtyAspect::Links);
        self.record("insert_link", Some(from), None, Some(position), None);
        Ok(position)
    }

    /// Remove the outgoing link edge at `index`.
    pub fn remove_link(&mut self, from: NodeId, index: usize) -> Result<LinkEdge, GraphError> {
        let removed = {
            let source = self
                .nodes
                .get_mut(&from)
                .ok_or_else(|| unknown_node(from))?;
            let len = source.links.len();
            if index >= len {
                return Err(GraphError::new(
                    ErrorCode::IndexOutOfBounds,
                    format!("link index {index} out of bounds for length {len}"),
                )
                .with_node(from));
            }
            source.links.remove(index)
        };
        self.dirty.mark_aspect(from, DirtyAspect::Links);
        self.record("remove_link", Some(from), None, Some(index), None);
        Ok(removed)
    }

    /// Move an outgoing link edge from `from_index` to the final `to_index`.
    pub fn move_link(
        &mut self,
        from: NodeId,
        from_index: usize,
        to_index: usize,
    ) -> Result<usize, GraphError> {
        let len = self.require_node(from)?.links.len();
        if from_index >= len {
            return Err(GraphError::new(
                ErrorCode::IndexOutOfBounds,
                format!("link index {from_index} out of bounds for length {len}"),
            )
            .with_node(from));
        }
        if to_index >= len {
            return Err(GraphError::new(
                ErrorCode::IndexOutOfBounds,
                format!("link index {to_index} out of bounds for length {len}"),
            )
            .with_node(from));
        }
        if from_index == to_index {
            return Ok(to_index);
        }
        if let Some(source) = self.nodes.get_mut(&from) {
            let edge = source.links.remove(from_index);
            source.links.insert(to_index, edge);
        }
        self.dirty.mark_aspect(from, DirtyAspect::Links);
        self.record("move_link", Some(from), None, Some(to_index), None);
        Ok(to_index)
    }

    pub fn links(&self) -> Vec<Link> {
        let mut links = Vec::new();
        for node in self.nodes.values() {
            for edge in &node.links {
                links.push(Link::new(node.id, edge.to, edge.label.clone()));
            }
        }
        links
    }

    pub fn links_of(&self, node: NodeId) -> Result<Vec<Link>, GraphError> {
        let source = self.require_node(node)?;
        Ok(source
            .links
            .iter()
            .map(|edge| Link::new(node, edge.to, edge.label.clone()))
            .collect())
    }

    pub fn clear_links(&mut self, node: NodeId) -> Result<(), GraphError> {
        let changed = {
            let owner = self
                .nodes
                .get_mut(&node)
                .ok_or_else(|| unknown_node(node))?;
            let changed = !owner.links.is_empty();
            owner.links.clear();
            changed
        };
        if changed {
            self.dirty.mark_aspect(node, DirtyAspect::Links);
            self.record("clear_links", Some(node), None, None, None);
        }
        Ok(())
    }

    // ---- Complement residue -------------------------------------------------

    /// Attach an arbitrary residue token to a node; tokens stay in attachment
    /// order and survive attribute/collection edits.
    pub fn add_residue(&mut self, node: NodeId, token: ResidueToken) -> Result<usize, GraphError> {
        let index = {
            let owner = self
                .nodes
                .get_mut(&node)
                .ok_or_else(|| unknown_node(node))?;
            owner.residue.push(token);
            owner.residue.len() - 1
        };
        self.dirty.mark_aspect(node, DirtyAspect::Residue);
        self.record("add_residue", Some(node), None, Some(index), None);
        Ok(index)
    }

    pub fn residue_of(&self, node: NodeId) -> Result<&[ResidueToken], GraphError> {
        Ok(&self.require_node(node)?.residue)
    }

    /// Replace every complement-residue token attached to `node`.
    pub fn set_residue(
        &mut self,
        node: NodeId,
        tokens: Vec<ResidueToken>,
    ) -> Result<(), GraphError> {
        let unchanged = self.require_node(node)?.residue == tokens;
        if unchanged {
            return Ok(());
        }
        if let Some(owner) = self.nodes.get_mut(&node) {
            owner.residue = tokens;
        }
        self.dirty.mark_aspect(node, DirtyAspect::Residue);
        self.record("set_residue", Some(node), None, None, None);
        Ok(())
    }

    /// Insert a residue token at `index` (append when `None`), preserving
    /// attachment order of the remaining tokens.
    pub fn insert_residue(
        &mut self,
        node: NodeId,
        index: Option<usize>,
        token: ResidueToken,
    ) -> Result<usize, GraphError> {
        let len = self.require_node(node)?.residue.len();
        let position = index.unwrap_or(len);
        if position > len {
            return Err(GraphError::new(
                ErrorCode::IndexOutOfBounds,
                format!("residue index {position} out of bounds for length {len}"),
            )
            .with_node(node));
        }
        if let Some(owner) = self.nodes.get_mut(&node) {
            owner.residue.insert(position, token);
        }
        self.dirty.mark_aspect(node, DirtyAspect::Residue);
        self.record("insert_residue", Some(node), None, Some(position), None);
        Ok(position)
    }

    pub fn clear_residue(&mut self, node: NodeId) -> Result<usize, GraphError> {
        let removed = {
            let owner = self
                .nodes
                .get_mut(&node)
                .ok_or_else(|| unknown_node(node))?;
            let removed = owner.residue.len();
            owner.residue.clear();
            removed
        };
        if removed > 0 {
            self.dirty.mark_aspect(node, DirtyAspect::Residue);
            self.record("clear_residue", Some(node), None, None, None);
        }
        Ok(removed)
    }

    // ---- Path compilation ---------------------------------------------------

    pub fn compile_path(&self, path: &GraphPath) -> Result<Lens, GraphError> {
        let root = self.root.ok_or_else(|| {
            GraphError::new(ErrorCode::UnknownNode, "graph has no root node").with_path(path.raw())
        })?;
        self.compile_path_from(root, path)
    }

    pub fn compile_path_from(&self, base: NodeId, path: &GraphPath) -> Result<Lens, GraphError> {
        self.require_node(base)?;
        if path.is_root() {
            return Ok(Lens::new(path.clone(), LensKind::Node(base)));
        }
        let steps = path.steps();
        let mut current = base;
        let mut cursor = 0;
        loop {
            if cursor >= steps.len() {
                return Ok(Lens::new(path.clone(), LensKind::Node(current)));
            }
            match &steps[cursor] {
                PathStep::Index(_) => {
                    return Err(GraphError::new(
                        ErrorCode::InvalidPath,
                        format!(
                            "collection index must follow an attribute or structural selector in path {:?}",
                            path.raw()
                        ),
                    )
                    .with_path(path.raw()));
                }
                PathStep::Attribute(segment) => {
                    let (key, name) = self.resolve_path_attribute(current, segment, path)?;
                    cursor += 1;
                    let index_step = if cursor < steps.len() {
                        match steps[cursor] {
                            PathStep::Index(index) => Some(index),
                            _ => None,
                        }
                    } else {
                        None
                    };
                    if let Some(index) = index_step {
                        let value = {
                            let owner = self.require_node(current)?;
                            let slot = owner
                                .slot(&key)
                                .or_else(|| owner.slot_by_name(&name))
                                .ok_or_else(|| path_index_out_of_bounds(path, current, index, 0))?;
                            let items = match &slot.value {
                                SlotValue::Collection { items } => items,
                                _ => {
                                    return Err(GraphError::new(
                                        ErrorCode::NotACollection,
                                        format!("attribute {} is not a collection", key),
                                    )
                                    .with_node(current)
                                    .with_attribute(key.to_string())
                                    .with_path(path.raw()))
                                }
                            };
                            items.get(index).cloned().ok_or_else(|| {
                                path_index_out_of_bounds(path, current, index, items.len())
                            })?
                        };
                        cursor += 1;
                        if cursor == steps.len() {
                            return Ok(Lens::new(
                                path.clone(),
                                LensKind::Entry {
                                    node: current,
                                    key,
                                    name,
                                    index,
                                },
                            ));
                        }
                        let GraphValue::Node(child) = value else {
                            return Err(GraphError::new(
                                ErrorCode::InvalidPath,
                                format!(
                                    "path {:?} traverses a non-node collection entry",
                                    path.raw()
                                ),
                            )
                            .with_path(path.raw()));
                        };
                        self.require_node(child)?;
                        current = child;
                        continue;
                    }
                    if cursor == steps.len() {
                        return Ok(Lens::new(
                            path.clone(),
                            LensKind::Attribute {
                                node: current,
                                key,
                                name,
                            },
                        ));
                    }
                    // Traverse a single-valued node attribute.
                    let child = {
                        let owner = self.require_node(current)?;
                        let slot = owner.slot(&key).or_else(|| owner.slot_by_name(&name));
                        match slot.map(|slot| &slot.value) {
                            Some(SlotValue::Single {
                                value: GraphValue::Node(child),
                            }) => *child,
                            _ => {
                                return Err(GraphError::new(
                                    ErrorCode::InvalidPath,
                                    format!("path {:?} traverses a non-node attribute", path.raw()),
                                )
                                .with_node(current)
                                .with_attribute(key.to_string())
                                .with_path(path.raw()))
                            }
                        }
                    };
                    self.require_node(child)?;
                    current = child;
                }
                PathStep::Children => {
                    cursor += 1;
                    let index_step = if cursor < steps.len() {
                        match steps[cursor] {
                            PathStep::Index(index) => Some(index),
                            _ => None,
                        }
                    } else {
                        None
                    };
                    if let Some(index) = index_step {
                        cursor += 1;
                        let children = &self.require_node(current)?.children;
                        let child = *children.get(index).ok_or_else(|| {
                            path_index_out_of_bounds(path, current, index, children.len())
                        })?;
                        self.require_node(child)?;
                        if cursor == steps.len() {
                            return Ok(Lens::new(
                                path.clone(),
                                LensKind::Child {
                                    node: current,
                                    index,
                                },
                            ));
                        }
                        current = child;
                        continue;
                    }
                    if cursor == steps.len() {
                        return Ok(Lens::new(
                            path.clone(),
                            LensKind::Children { node: current },
                        ));
                    }
                    return Err(GraphError::new(
                        ErrorCode::InvalidPath,
                        format!(
                            "path {:?} requires an index after @children to traverse",
                            path.raw()
                        ),
                    )
                    .with_node(current)
                    .with_path(path.raw()));
                }
                PathStep::Links => {
                    cursor += 1;
                    let index_step = if cursor < steps.len() {
                        match steps[cursor] {
                            PathStep::Index(index) => Some(index),
                            _ => None,
                        }
                    } else {
                        None
                    };
                    if let Some(index) = index_step {
                        cursor += 1;
                        let links = &self.require_node(current)?.links;
                        let target = links
                            .get(index)
                            .ok_or_else(|| {
                                path_index_out_of_bounds(path, current, index, links.len())
                            })?
                            .to;
                        self.require_node(target)?;
                        if cursor == steps.len() {
                            return Ok(Lens::new(
                                path.clone(),
                                LensKind::Link {
                                    node: current,
                                    index,
                                },
                            ));
                        }
                        current = target;
                        continue;
                    }
                    if cursor == steps.len() {
                        return Ok(Lens::new(path.clone(), LensKind::Links { node: current }));
                    }
                    return Err(GraphError::new(
                        ErrorCode::InvalidPath,
                        format!(
                            "path {:?} requires an index after @links to traverse",
                            path.raw()
                        ),
                    )
                    .with_node(current)
                    .with_path(path.raw()));
                }
                PathStep::Residue => {
                    cursor += 1;
                    if cursor != steps.len() {
                        return Err(GraphError::new(
                            ErrorCode::InvalidPath,
                            format!("path {:?} cannot traverse through @residue", path.raw()),
                        )
                        .with_node(current)
                        .with_path(path.raw()));
                    }
                    return Ok(Lens::new(path.clone(), LensKind::Residue { node: current }));
                }
            }
        }
    }

    fn resolve_path_attribute(
        &self,
        node: NodeId,
        segment: &str,
        path: &GraphPath,
    ) -> Result<(AttributeKey, QualifiedName), GraphError> {
        let owner = self.require_node(node)?;
        let node_key = AttributeKey::new(owner.model_id.clone(), segment.to_owned());
        if let Some(slot) = owner.slot(&node_key) {
            return Ok((slot.key.clone(), slot.name.clone()));
        }
        let model = self.schema.model(&owner.model_id);
        if let Some(spec) = model.and_then(|model| model.attribute_by_id(segment)) {
            return Ok((
                AttributeKey::new(spec.model_id.clone(), spec.attribute_id.clone()),
                spec.name.clone(),
            ));
        }
        if let Some(model) = model {
            let mut matches = model.attributes_by_local_name(segment);
            match (matches.next(), matches.next()) {
                (Some(_), Some(_)) => {
                    return Err(GraphError::new(
                        ErrorCode::AmbiguousAttribute,
                        format!(
                            "attribute segment {segment:?} is ambiguous on model {}",
                            owner.model_id
                        ),
                    )
                    .with_node(node)
                    .with_attribute(segment.to_owned())
                    .with_path(path.raw()));
                }
                (Some(spec), None) => {
                    return Ok((
                        AttributeKey::new(spec.model_id.clone(), spec.attribute_id.clone()),
                        spec.name.clone(),
                    ));
                }
                (None, _) => {}
            }
        }
        let matched: Vec<&Slot> = owner
            .slots
            .iter()
            .filter(|slot| slot.name.local_name == segment)
            .collect();
        match matched.len() {
            1 => Ok((matched[0].key.clone(), matched[0].name.clone())),
            0 => Err(GraphError::new(
                ErrorCode::UnknownAttribute,
                format!(
                    "unknown attribute segment {segment:?} on model {}",
                    owner.model_id
                ),
            )
            .with_node(node)
            .with_attribute(segment.to_owned())
            .with_path(path.raw())),
            _ => Err(GraphError::new(
                ErrorCode::AmbiguousAttribute,
                format!("attribute segment {segment:?} matches multiple slots on node {node}"),
            )
            .with_node(node)
            .with_attribute(segment.to_owned())
            .with_path(path.raw())),
        }
    }

    // ---- Snapshot / restore -------------------------------------------------

    /// Emit a delta snapshot against `previous`: value- and byte-identical to
    /// [`InstanceGraph::snapshot`] (and its JSON form), while reusing
    /// unchanged node records from the previous snapshot. Nodes marked in the
    /// graph dirty set (or whose stored state changed, such as source spans
    /// updated without a revision bump) are refreshed from the current arena.
    ///
    /// A changed schema or an unsupported previous wire version refuses with a
    /// named [`DeltaError`] clause instead of producing a partial snapshot.
    pub fn delta_put(&self, previous: &GraphSnapshot) -> Result<GraphSnapshot, DeltaError> {
        if previous.graph_version != GRAPH_WIRE_VERSION {
            return Err(DeltaError::new(
                DELTA_UNSUPPORTED,
                format!(
                    "unsupported previous graph_version {} (supported: {GRAPH_WIRE_VERSION})",
                    previous.graph_version
                ),
            ));
        }
        if previous.schema != self.schema {
            return Err(DeltaError::new(
                DELTA_SCHEMA_CHANGED,
                "delta put requires the previous snapshot schema to match the current schema",
            ));
        }
        let previous_nodes: BTreeMap<NodeId, &Node> =
            previous.nodes.iter().map(|node| (node.id, node)).collect();
        let mut nodes = Vec::with_capacity(self.nodes.len());
        for (id, current) in &self.nodes {
            let node = if self.dirty.is_node_dirty(*id) {
                current.clone()
            } else {
                match previous_nodes.get(id) {
                    Some(prior) if *prior == current => (*prior).clone(),
                    _ => current.clone(),
                }
            };
            nodes.push(node);
        }
        Ok(GraphSnapshot {
            graph_version: GRAPH_WIRE_VERSION,
            schema: self.schema.clone(),
            root: self.root,
            nodes,
            next_node_id: self.next_node_id,
            revision: self.revision,
            mutation_log: self.mutation_log.clone(),
            dirty: self.dirty.clone(),
        })
    }

    /// Parse a previous snapshot JSON document and return the delta snapshot
    /// JSON bytes (byte-identical to [`InstanceGraph::to_json`]).
    pub fn delta_put_json(&self, previous_json: &str) -> Result<String, DeltaError> {
        let previous = GraphSnapshot::from_json(previous_json)
            .map_err(|error| DeltaError::new(DELTA_UNSUPPORTED, error.to_string()))?;
        self.delta_put(&previous)?
            .to_json()
            .map_err(|error| DeltaError::new(DELTA_UNSUPPORTED, error.to_string()))
    }

    pub fn snapshot(&self) -> GraphSnapshot {
        GraphSnapshot {
            graph_version: GRAPH_WIRE_VERSION,
            schema: self.schema.clone(),
            root: self.root,
            nodes: self.nodes.values().cloned().collect(),
            next_node_id: self.next_node_id,
            revision: self.revision,
            mutation_log: self.mutation_log.clone(),
            dirty: self.dirty.clone(),
        }
    }

    pub fn from_snapshot(snapshot: GraphSnapshot) -> Result<Self, GraphError> {
        let GraphSnapshot {
            graph_version,
            schema,
            root,
            nodes: node_list,
            next_node_id,
            revision,
            mutation_log,
            dirty,
        } = snapshot;
        if graph_version != GRAPH_WIRE_VERSION {
            return Err(GraphError::new(
                ErrorCode::UnsupportedVersion,
                format!(
                    "unsupported graph_version {graph_version} (supported: {GRAPH_WIRE_VERSION})"
                ),
            ));
        }
        schema.validate()?;
        let mut nodes = BTreeMap::new();
        let mut max_id = 0u64;
        for node in node_list {
            let id = node.id;
            if id.raw() == 0 {
                return Err(GraphError::new(
                    ErrorCode::InvalidWire,
                    "node id must be nonzero",
                ));
            }
            if nodes.insert(id, node).is_some() {
                return Err(GraphError::new(
                    ErrorCode::InvalidWire,
                    "duplicate node id in graph state",
                ));
            }
            max_id = max_id.max(id.raw());
        }
        if let Some(root) = root.filter(|root| !nodes.contains_key(root)) {
            return Err(GraphError::new(
                ErrorCode::InvalidWire,
                format!("root node {root} is not present in graph state"),
            ));
        }
        if next_node_id == 0 || next_node_id <= max_id {
            return Err(GraphError::new(
                ErrorCode::InvalidWire,
                format!("next_node_id {next_node_id} must exceed the highest node id {max_id}"),
            ));
        }
        for node in nodes.values() {
            for child in &node.children {
                if !nodes.contains_key(child) {
                    return Err(GraphError::new(
                        ErrorCode::InvalidWire,
                        format!("node {} references missing child {child}", node.id),
                    )
                    .with_node(node.id));
                }
            }
            for edge in &node.links {
                if !nodes.contains_key(&edge.to) {
                    return Err(GraphError::new(
                        ErrorCode::InvalidWire,
                        format!("node {} links to missing node {}", node.id, edge.to),
                    )
                    .with_node(node.id));
                }
            }
            for slot in &node.slots {
                match &slot.value {
                    SlotValue::Single {
                        value: GraphValue::Node(id),
                    } if !nodes.contains_key(id) => {
                        return Err(GraphError::new(
                            ErrorCode::InvalidWire,
                            format!(
                                "node {} attribute {} references missing node {id}",
                                node.id, slot.key
                            ),
                        )
                        .with_node(node.id)
                        .with_attribute(slot.key.to_string()));
                    }
                    SlotValue::Collection { items } => {
                        for item in items {
                            let missing = match item {
                                GraphValue::Node(id) if !nodes.contains_key(id) => Some(*id),
                                _ => None,
                            };
                            if let Some(id) = missing {
                                return Err(GraphError::new(
                                    ErrorCode::InvalidWire,
                                    format!(
                                        "node {} attribute {} references missing node {id}",
                                        node.id, slot.key
                                    ),
                                )
                                .with_node(node.id)
                                .with_attribute(slot.key.to_string()));
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        let graph = Self {
            schema,
            root,
            nodes,
            next_node_id,
            revision,
            mutation_log,
            dirty,
        };
        graph.validate_acyclic()?;
        Ok(graph)
    }

    pub fn restore(&mut self, snapshot: GraphSnapshot) -> Result<(), GraphError> {
        *self = Self::from_snapshot(snapshot)?;
        Ok(())
    }

    pub fn to_json(&self) -> Result<String, GraphError> {
        self.snapshot().to_json()
    }

    pub fn from_json(input: &str) -> Result<Self, GraphError> {
        let snapshot = GraphSnapshot::from_json(input)?;
        Self::from_snapshot(snapshot)
    }

    fn validate_acyclic(&self) -> Result<(), GraphError> {
        let mut indegree: BTreeMap<NodeId, usize> =
            self.nodes.keys().map(|id| (*id, 0usize)).collect();
        for node in self.nodes.values() {
            for target in Self::neighbors_of_node(node) {
                if let Some(count) = indegree.get_mut(&target) {
                    *count += 1;
                }
            }
        }
        let mut queue: VecDeque<NodeId> = indegree
            .iter()
            .filter(|(_, degree)| **degree == 0)
            .map(|(id, _)| *id)
            .collect();
        let mut visited = 0usize;
        while let Some(current) = queue.pop_front() {
            visited += 1;
            if let Some(node) = self.nodes.get(&current) {
                for target in Self::neighbors_of_node(node) {
                    if let Some(degree) = indegree.get_mut(&target) {
                        *degree -= 1;
                        if *degree == 0 {
                            queue.push_back(target);
                        }
                    }
                }
            }
        }
        if visited != self.nodes.len() {
            return Err(GraphError::new(
                ErrorCode::CyclicReference,
                "graph state contains a cycle",
            ));
        }
        Ok(())
    }

    fn store_slot(&mut self, node: NodeId, slot: Slot) {
        if let Some(owner) = self.nodes.get_mut(&node) {
            store_slot_on(owner, slot);
        }
    }
}

fn store_slot_on(owner: &mut Node, slot: Slot) -> Option<Slot> {
    if let Some(index) = owner
        .slots
        .iter()
        .position(|existing| existing.key == slot.key || existing.name == slot.name)
    {
        return Some(std::mem::replace(&mut owner.slots[index], slot));
    }
    owner.slots.push(slot);
    None
}

fn builtin_label(builtin: &crate::contracts::BuiltinType) -> String {
    serde_json::to_value(builtin)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_else(|| format!("{builtin:?}"))
}

fn unknown_node(node: NodeId) -> GraphError {
    GraphError::new(ErrorCode::UnknownNode, format!("unknown node {node}")).with_node(node)
}

fn type_mismatch(node: NodeId, spec: &AttributeSpec, detail: &str) -> GraphError {
    GraphError::new(
        ErrorCode::TypeMismatch,
        format!("attribute {}: {detail}", spec.attribute_id),
    )
    .with_node(node)
    .with_attribute(spec.attribute_id.clone())
}

fn not_a_collection(node: NodeId, key: &AttributeKey) -> GraphError {
    GraphError::new(
        ErrorCode::NotACollection,
        format!("attribute {key} is not a collection"),
    )
    .with_node(node)
    .with_attribute(key.to_string())
}

fn index_out_of_bounds(node: NodeId, key: &AttributeKey, index: usize, len: usize) -> GraphError {
    GraphError::new(
        ErrorCode::IndexOutOfBounds,
        format!("index {index} is out of bounds for length {len} on attribute {key}"),
    )
    .with_node(node)
    .with_attribute(key.to_string())
}

fn path_index_out_of_bounds(
    path: &GraphPath,
    node: NodeId,
    index: usize,
    len: usize,
) -> GraphError {
    GraphError::new(
        ErrorCode::IndexOutOfBounds,
        format!(
            "index {index} is out of bounds for length {len} in path {:?}",
            path.raw()
        ),
    )
    .with_node(node)
    .with_path(path.raw())
}

fn required_attribute(node: NodeId, key: &AttributeKey) -> GraphError {
    GraphError::new(
        ErrorCode::RequiredAttribute,
        format!("required attribute {key} cannot be removed or cleared"),
    )
    .with_node(node)
    .with_attribute(key.to_string())
}
