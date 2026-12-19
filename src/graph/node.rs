//! Node records, attribute slots, links, complement residue, and dirty state.

use super::model::{AttributeKey, NodeId, QualifiedName};
use super::source::SourceSpan;
use super::value::GraphValue;
use crate::value::Value;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// A stored attribute slot value: absent, a single value, or an ordered
/// collection of values.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SlotValue {
    Absent,
    Single { value: GraphValue },
    Collection { items: Vec<GraphValue> },
}

impl SlotValue {
    pub fn is_absent(&self) -> bool {
        matches!(self, Self::Absent)
    }

    pub fn single(&self) -> Option<&GraphValue> {
        match self {
            Self::Single { value } => Some(value),
            _ => None,
        }
    }

    pub fn collection(&self) -> Option<&[GraphValue]> {
        match self {
            Self::Collection { items } => Some(items),
            _ => None,
        }
    }

    pub fn into_collection(self) -> Option<Vec<GraphValue>> {
        match self {
            Self::Collection { items } => Some(items),
            _ => None,
        }
    }
}

/// One attribute slot keyed by `(model id, attribute id)` and carrying its
/// `(namespace URI, local name)` wire name.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Slot {
    pub key: AttributeKey,
    pub name: QualifiedName,
    pub value: SlotValue,
}

impl Slot {
    pub fn new(key: AttributeKey, name: QualifiedName, value: SlotValue) -> Self {
        Self { key, name, value }
    }
}

/// One outgoing link edge stored on its source node.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct LinkEdge {
    pub to: NodeId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<QualifiedName>,
}

impl LinkEdge {
    pub fn new(to: NodeId, label: Option<QualifiedName>) -> Self {
        Self { to, label }
    }
}

/// A graph-level link record (`from` owns the stored edge to `to`).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Link {
    pub from: NodeId,
    pub to: NodeId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<QualifiedName>,
}

impl Link {
    pub fn new(from: NodeId, to: NodeId, label: Option<QualifiedName>) -> Self {
        Self { from, to, label }
    }
}

fn default_residue_payload() -> Value {
    Value::Null
}

/// One unmodeled complement residue token attached to a node (unknown child,
/// comment, processing instruction, namespace spelling, or other arbitrary
/// payload). Residue tokens stay in attachment order and survive edits.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResidueToken {
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<QualifiedName>,
    #[serde(default = "default_residue_payload")]
    pub payload: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<usize>,
}

impl ResidueToken {
    pub fn new(kind: impl Into<String>, payload: impl Into<Value>) -> Self {
        Self {
            kind: kind.into(),
            name: None,
            payload: payload.into(),
            position: None,
        }
    }

    pub fn with_name(mut self, name: QualifiedName) -> Self {
        self.name = Some(name);
        self
    }

    pub fn with_position(mut self, position: usize) -> Self {
        self.position = Some(position);
        self
    }
}

/// A graph node with stable handle and model metadata.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Node {
    pub id: NodeId,
    /// Model/class id registered in the graph schema.
    pub model_id: String,
    /// Namespace/local names of this node instance.
    pub name: QualifiedName,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace_prefix: Option<String>,
    #[serde(default)]
    pub slots: Vec<Slot>,
    /// Ordered structural child handles (containment edges).
    #[serde(default)]
    pub children: Vec<NodeId>,
    /// Ordered outgoing links.
    #[serde(default)]
    pub links: Vec<LinkEdge>,
    /// Ordered complement-residue tokens attached to this node.
    #[serde(default)]
    pub residue: Vec<ResidueToken>,
    /// Source span this node was loaded from, when the loader supplies one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_span: Option<SourceSpan>,
}

impl Node {
    pub fn new(
        id: NodeId,
        model_id: impl Into<String>,
        name: QualifiedName,
        namespace_prefix: Option<String>,
    ) -> Self {
        Self {
            id,
            model_id: model_id.into(),
            name,
            namespace_prefix,
            slots: Vec::new(),
            children: Vec::new(),
            links: Vec::new(),
            residue: Vec::new(),
            source_span: None,
        }
    }

    /// Attach a source span to this node.
    pub fn with_source_span(mut self, span: Option<SourceSpan>) -> Self {
        self.source_span = span;
        self
    }

    pub fn slot(&self, key: &AttributeKey) -> Option<&Slot> {
        self.slots.iter().find(|slot| &slot.key == key)
    }

    pub fn slot_mut(&mut self, key: &AttributeKey) -> Option<&mut Slot> {
        self.slots.iter_mut().find(|slot| &slot.key == key)
    }

    pub fn slot_by_name(&self, name: &QualifiedName) -> Option<&Slot> {
        self.slots.iter().find(|slot| &slot.name == name)
    }

    pub fn slot_index(&self, key: &AttributeKey) -> Option<usize> {
        self.slots.iter().position(|slot| &slot.key == key)
    }

    /// Replace an existing slot in place or append it; returns the previous
    /// slot when one was replaced.
    pub fn set_slot(&mut self, slot: Slot) -> Option<Slot> {
        if let Some(existing) = self.slots.iter_mut().find(|item| item.key == slot.key) {
            return Some(std::mem::replace(existing, slot));
        }
        self.slots.push(slot);
        None
    }

    pub fn remove_slot(&mut self, key: &AttributeKey) -> Option<Slot> {
        let index = self.slot_index(key)?;
        Some(self.slots.remove(index))
    }
}

/// Structural mutation aspects tracked per node.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DirtyAspect {
    Created,
    Removed,
    Children,
    Links,
    Residue,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NodeDirty {
    pub node: NodeId,
    #[serde(default)]
    pub attributes: BTreeSet<AttributeKey>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NodeAspectDirty {
    pub node: NodeId,
    #[serde(default)]
    pub aspects: BTreeSet<DirtyAspect>,
}

/// Per-instance and per-node dirty sets updated by every successful mutation.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DirtyState {
    #[serde(default)]
    pub nodes: BTreeSet<NodeId>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attributes: Vec<NodeDirty>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub aspects: Vec<NodeAspectDirty>,
}

impl DirtyState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty() && self.attributes.is_empty() && self.aspects.is_empty()
    }

    /// Mark a node dirty in the per-instance set.
    pub fn mark_node(&mut self, node: NodeId) {
        self.nodes.insert(node);
    }

    /// Mark one attribute slot dirty on a node.
    pub fn mark_attribute(&mut self, node: NodeId, key: AttributeKey) {
        self.nodes.insert(node);
        let position = match self
            .attributes
            .binary_search_by_key(&node, |entry| entry.node)
        {
            Ok(index) => index,
            Err(index) => {
                self.attributes.insert(
                    index,
                    NodeDirty {
                        node,
                        attributes: BTreeSet::new(),
                    },
                );
                index
            }
        };
        self.attributes[position].attributes.insert(key);
    }

    /// Mark one structural aspect dirty on a node.
    pub fn mark_aspect(&mut self, node: NodeId, aspect: DirtyAspect) {
        self.nodes.insert(node);
        let position = match self.aspects.binary_search_by_key(&node, |entry| entry.node) {
            Ok(index) => index,
            Err(index) => {
                self.aspects.insert(
                    index,
                    NodeAspectDirty {
                        node,
                        aspects: BTreeSet::new(),
                    },
                );
                index
            }
        };
        self.aspects[position].aspects.insert(aspect);
    }

    pub fn dirty_nodes(&self) -> &BTreeSet<NodeId> {
        &self.nodes
    }

    pub fn dirty_attributes(&self, node: NodeId) -> Option<&BTreeSet<AttributeKey>> {
        self.attributes
            .iter()
            .find(|entry| entry.node == node)
            .map(|entry| &entry.attributes)
    }

    pub fn dirty_aspects(&self, node: NodeId) -> Option<&BTreeSet<DirtyAspect>> {
        self.aspects
            .iter()
            .find(|entry| entry.node == node)
            .map(|entry| &entry.aspects)
    }

    pub fn is_node_dirty(&self, node: NodeId) -> bool {
        self.nodes.contains(&node)
    }

    pub fn is_attribute_dirty(&self, node: NodeId, key: &AttributeKey) -> bool {
        self.dirty_attributes(node)
            .is_some_and(|keys| keys.contains(key))
    }

    pub fn has_aspect(&self, node: NodeId, aspect: DirtyAspect) -> bool {
        self.dirty_aspects(node)
            .is_some_and(|aspects| aspects.contains(&aspect))
    }

    /// Forget all dirty markers.
    pub fn clear(&mut self) {
        self.nodes.clear();
        self.attributes.clear();
        self.aspects.clear();
    }

    /// Forget dirty markers for one node.
    pub fn clear_node(&mut self, node: NodeId) {
        self.nodes.remove(&node);
        self.attributes.retain(|entry| entry.node != node);
        self.aspects.retain(|entry| entry.node != node);
    }
}

/// One ordered mutation record. `seq` equals the graph revision after the
/// mutation, so records order mutations deterministically.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MutationRecord {
    pub seq: u64,
    pub op: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node: Option<NodeId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attribute: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub index: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
}
