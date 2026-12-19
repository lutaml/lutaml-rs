//! Language-neutral operation protocol: typed operations, addresses, lenses,
//! and JSON request/response envelopes shared by every host binding.
//!
//! # Wire shape
//!
//! A request carries one [`Operation`], tagged by `"op"`. Attribute addresses
//! use either keying: `{"by":"key","model_id":"Person@default",
//! "attribute_id":"name"}` for `(model id, attribute id)`, or
//! `{"by":"name","namespace_uri":"urn:test:labels","local_name":"display-name"}`
//! for `(namespace URI, local name)`. Path addresses carry the dotted path
//! string (`"address.city"`, `"friends[0].name"`). Input values are tagged
//! (`{"kind":"value","value":...}`, `{"kind":"node","node":1}`,
//! `{"kind":"null"}`, `{"kind":"collection","items":[...]}`) and are cast and
//! validated by the kernel.
//!
//! ```json
//! {
//!   "request_id": "req-1",
//!   "operation": {
//!     "op": "set",
//!     "address": {
//!       "kind": "attribute",
//!       "node": 1,
//!       "selector": {"by": "id", "attribute_id": "name"}
//!     },
//!     "value": {"kind": "value", "value": "Alice"}
//!   }
//! }
//! ```
//!
//! A response is `{"request_id":"req-1","ok":true,"result":{"kind":"ok"},
//! "revision":2}` on success, or `{"ok":false,"error":{"code":"cast_failed",
//! "message":"..."},"revision":2}` on failure. `execute_json` always returns
//! a response envelope; a failed operation leaves the graph state and
//! revision unchanged. Graph state itself crosses the boundary through
//! [`GraphSnapshot`](super::state::GraphSnapshot).

use super::error::{ErrorCode, GraphError};
use super::model::{AttributeKey, AttributeSelector, NodeId, QualifiedName};
use super::node::{Link, LinkEdge, Node, ResidueToken, Slot, SlotValue};
use super::path::{GraphPath, Lens, LensKind};
use super::state::InstanceGraph;
pub use super::state::GRAPH_WIRE_VERSION;
use super::value::{GraphValue, InputValue};
use crate::value::Value;
use serde::{Deserialize, Serialize};

/// A handle-based or path-addressed target for an operation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Address {
    Node {
        node: NodeId,
    },
    Attribute {
        node: NodeId,
        selector: AttributeSelector,
    },
    Entry {
        node: NodeId,
        selector: AttributeSelector,
        index: usize,
    },
    Children {
        node: NodeId,
    },
    Child {
        node: NodeId,
        index: usize,
    },
    Links {
        node: NodeId,
    },
    Residue {
        node: NodeId,
    },
    Path {
        path: String,
    },
}

impl Address {
    pub fn node(node: NodeId) -> Self {
        Self::Node { node }
    }

    pub fn attribute(node: NodeId, selector: AttributeSelector) -> Self {
        Self::Attribute { node, selector }
    }

    pub fn entry(node: NodeId, selector: AttributeSelector, index: usize) -> Self {
        Self::Entry {
            node,
            selector,
            index,
        }
    }

    pub fn path(path: impl Into<String>) -> Self {
        Self::Path { path: path.into() }
    }
}

/// The operation wire vocabulary. The `op` tag names the operation; every
/// path-addressed form parses and compiles the path to a [`Lens`] before
/// executing against the graph.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Operation {
    Create {
        model_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<QualifiedName>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        namespace_prefix: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parent: Option<NodeId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        attribute: Option<AttributeSelector>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        index: Option<usize>,
    },
    Get {
        address: Address,
    },
    Set {
        address: Address,
        value: InputValue,
    },
    Insert {
        address: Address,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        index: Option<usize>,
        value: InputValue,
    },
    Remove {
        address: Address,
    },
    Move {
        address: Address,
        from: usize,
        to: usize,
    },
    Link {
        from: NodeId,
        to: NodeId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<QualifiedName>,
    },
    Unlink {
        from: NodeId,
        to: NodeId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<QualifiedName>,
    },
    Clear {
        address: Address,
    },
    AddResidue {
        node: NodeId,
        token: ResidueToken,
    },
}

/// The result of a `get` operation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum GetResult {
    Node { node: Node },
    Slot { slot: Slot },
    Value { value: GraphValue },
    NodeIds { nodes: Vec<NodeId> },
    Links { links: Vec<Link> },
    Residue { tokens: Vec<ResidueToken> },
}

/// The result of any successful operation.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum OpResult {
    Created { node: NodeId },
    Got { result: GetResult },
    Ok,
}

/// One operation request envelope.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GraphRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    pub operation: Operation,
}

impl GraphRequest {
    pub fn new(operation: Operation) -> Self {
        Self {
            request_id: None,
            operation,
        }
    }

    pub fn with_id(mut self, request_id: impl Into<String>) -> Self {
        self.request_id = Some(request_id.into());
        self
    }

    pub fn from_json(input: &str) -> Result<Self, GraphError> {
        serde_json::from_str(input)
            .map_err(|error| GraphError::new(ErrorCode::InvalidWire, error.to_string()))
    }
}

/// One operation response envelope. Failed operations carry `ok: false` and a
/// deterministic [`GraphError`]; the graph state is left unchanged.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GraphResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<OpResult>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<GraphError>,
    pub revision: u64,
}

impl GraphResponse {
    pub fn to_json(&self) -> Result<String, GraphError> {
        serde_json::to_string(self)
            .map_err(|error| GraphError::new(ErrorCode::InvalidWire, error.to_string()))
    }
}

fn type_mismatch(owner: NodeId, detail: impl Into<String>) -> GraphError {
    GraphError::new(ErrorCode::TypeMismatch, detail).with_node(owner)
}

fn node_from_neutral(owner: NodeId, value: &Value, label: &str) -> Result<NodeId, GraphError> {
    match value {
        Value::Number(text) => text.parse::<u64>().map(NodeId::new).map_err(|_| {
            type_mismatch(
                owner,
                format!("{label} requires a node handle, got number {text:?}"),
            )
        }),
        Value::Object(object) => {
            if let Some(node) = object.get("node") {
                return node_from_neutral(owner, node, label);
            }
            Err(type_mismatch(
                owner,
                format!("{label} requires a node handle object"),
            ))
        }
        _ => Err(type_mismatch(
            owner,
            format!("{label} requires a node input"),
        )),
    }
}

fn node_from_input(owner: NodeId, input: InputValue, label: &str) -> Result<NodeId, GraphError> {
    match input {
        InputValue::Node(node) => Ok(node),
        InputValue::Value(value) => node_from_neutral(owner, &value, label),
        InputValue::Null => Err(type_mismatch(
            owner,
            format!("{label} requires a node input"),
        )),
        InputValue::Collection(_) => Err(type_mismatch(
            owner,
            format!("{label} requires a single node input"),
        )),
    }
}

fn children_from_input(owner: NodeId, input: InputValue) -> Result<Vec<NodeId>, GraphError> {
    match input {
        InputValue::Null => Ok(Vec::new()),
        InputValue::Collection(items) => items
            .into_iter()
            .map(|item| node_from_input(owner, item, "children"))
            .collect(),
        InputValue::Value(Value::Array(items)) => items
            .iter()
            .map(|item| node_from_neutral(owner, item, "children"))
            .collect(),
        _ => Err(type_mismatch(
            owner,
            "children requires a collection of node inputs",
        )),
    }
}

fn qualified_name_from_neutral(owner: NodeId, value: &Value) -> Result<QualifiedName, GraphError> {
    match value {
        Value::String(local_name) => Ok(QualifiedName::unqualified(local_name.clone())),
        Value::Object(object) => {
            let local_name = object
                .get("local_name")
                .and_then(Value::as_str)
                .ok_or_else(|| type_mismatch(owner, "qualified name requires local_name"))?;
            let namespace_uri = match object.get("namespace_uri") {
                None | Some(Value::Null) => None,
                Some(Value::String(uri)) => Some(uri.clone()),
                Some(_) => {
                    return Err(type_mismatch(
                        owner,
                        "qualified name namespace_uri must be a string",
                    ))
                }
            };
            Ok(QualifiedName {
                namespace_uri,
                local_name: local_name.to_owned(),
            })
        }
        _ => Err(type_mismatch(
            owner,
            "qualified name requires a string or object",
        )),
    }
}

fn link_edge_from_neutral(owner: NodeId, value: &Value) -> Result<LinkEdge, GraphError> {
    let object = value.as_object().ok_or_else(|| {
        type_mismatch(
            owner,
            "link descriptor requires an object with a `to` node handle",
        )
    })?;
    let to_value = object
        .get("to")
        .ok_or_else(|| type_mismatch(owner, "link descriptor requires `to`"))?;
    let to = node_from_neutral(owner, to_value, "link.to")?;
    let label = match object.get("label") {
        None | Some(Value::Null) => None,
        Some(value) => Some(qualified_name_from_neutral(owner, value)?),
    };
    Ok(LinkEdge::new(to, label))
}

fn link_edge_from_input(owner: NodeId, input: InputValue) -> Result<LinkEdge, GraphError> {
    match input {
        InputValue::Node(to) => Ok(LinkEdge::new(to, None)),
        InputValue::Value(value) => link_edge_from_neutral(owner, &value),
        InputValue::Null => Err(type_mismatch(
            owner,
            "link input requires a node or link descriptor",
        )),
        InputValue::Collection(_) => Err(type_mismatch(
            owner,
            "link input requires a single node or link descriptor",
        )),
    }
}

fn links_from_input(owner: NodeId, input: InputValue) -> Result<Vec<LinkEdge>, GraphError> {
    match input {
        InputValue::Null => Ok(Vec::new()),
        InputValue::Collection(items) => items
            .into_iter()
            .map(|item| link_edge_from_input(owner, item))
            .collect(),
        InputValue::Value(Value::Array(items)) => items
            .iter()
            .map(|item| link_edge_from_neutral(owner, item))
            .collect(),
        _ => Err(type_mismatch(
            owner,
            "links requires a collection of node or link descriptor inputs",
        )),
    }
}

fn residue_token_from_neutral(owner: NodeId, value: &Value) -> Result<ResidueToken, GraphError> {
    let object = value
        .as_object()
        .ok_or_else(|| type_mismatch(owner, "residue token requires an object with a `kind`"))?;
    let kind = object
        .get("kind")
        .and_then(Value::as_str)
        .ok_or_else(|| type_mismatch(owner, "residue token requires a string `kind`"))?;
    let payload = object.get("payload").cloned().unwrap_or(Value::Null);
    let mut token = ResidueToken::new(kind, payload);
    if let Some(name) = object.get("name").filter(|value| !value.is_null()) {
        token = token.with_name(qualified_name_from_neutral(owner, name)?);
    }
    if let Some(position) = object.get("position").filter(|value| !value.is_null()) {
        let text = position.as_number().ok_or_else(|| {
            type_mismatch(
                owner,
                "residue token position must be a non-negative integer",
            )
        })?;
        let parsed = text.parse::<usize>().map_err(|_| {
            type_mismatch(
                owner,
                "residue token position must be a non-negative integer",
            )
        })?;
        token = token.with_position(parsed);
    }
    Ok(token)
}

fn residue_token_from_input(owner: NodeId, input: InputValue) -> Result<ResidueToken, GraphError> {
    match input {
        InputValue::Value(value) => residue_token_from_neutral(owner, &value),
        _ => Err(type_mismatch(
            owner,
            "residue input requires a residue token descriptor object",
        )),
    }
}

fn residue_from_input(owner: NodeId, input: InputValue) -> Result<Vec<ResidueToken>, GraphError> {
    match input {
        InputValue::Null => Ok(Vec::new()),
        InputValue::Collection(items) => items
            .into_iter()
            .map(|item| residue_token_from_input(owner, item))
            .collect(),
        InputValue::Value(Value::Array(items)) => items
            .iter()
            .map(|item| residue_token_from_neutral(owner, item))
            .collect(),
        _ => Err(type_mismatch(
            owner,
            "residue requires a collection of residue token descriptors",
        )),
    }
}

impl InstanceGraph {
    /// Execute one request, returning a response envelope. A failed operation
    /// rolls back every partial mutation.
    pub fn execute(&mut self, request: &GraphRequest) -> GraphResponse {
        match self.apply(request.operation.clone()) {
            Ok(result) => GraphResponse {
                request_id: request.request_id.clone(),
                ok: true,
                result: Some(result),
                error: None,
                revision: self.revision(),
            },
            Err(error) => GraphResponse {
                request_id: request.request_id.clone(),
                ok: false,
                result: None,
                error: Some(error),
                revision: self.revision(),
            },
        }
    }

    /// Execute one operation atomically. On error the graph is restored to its
    /// pre-operation snapshot.
    pub fn apply(&mut self, operation: Operation) -> Result<OpResult, GraphError> {
        let checkpoint = self.snapshot();
        match self.apply_inner(operation) {
            Ok(result) => Ok(result),
            Err(error) => {
                let _ = self.restore(checkpoint);
                Err(error)
            }
        }
    }

    /// Parse a request JSON string and execute it, always returning a JSON
    /// response envelope.
    pub fn execute_json(&mut self, input: &str) -> String {
        let response = match GraphRequest::from_json(input) {
            Ok(request) => self.execute(&request),
            Err(error) => GraphResponse {
                request_id: None,
                ok: false,
                result: None,
                error: Some(error),
                revision: self.revision(),
            },
        };
        response
            .to_json()
            .unwrap_or_else(|_| "{\"ok\":false,\"revision\":0}".to_owned())
    }

    fn apply_inner(&mut self, operation: Operation) -> Result<OpResult, GraphError> {
        match operation {
            Operation::Create {
                model_id,
                name,
                namespace_prefix,
                parent,
                attribute,
                index,
            } => {
                let node = self.create_node(&model_id, name, namespace_prefix)?;
                if let Some(parent) = parent {
                    match attribute {
                        Some(selector) => {
                            let spec = self.attribute_spec(parent, &selector)?;
                            if spec.collection {
                                self.insert_collection(
                                    parent,
                                    &selector,
                                    index,
                                    InputValue::Node(node),
                                )?;
                            } else {
                                if index.is_some() {
                                    return Err(GraphError::new(
                                        ErrorCode::InvalidOperation,
                                        "index is only valid for a collection attribute",
                                    )
                                    .with_node(parent));
                                }
                                self.set_attribute(parent, &selector, InputValue::Node(node))?;
                            }
                        }
                        None => {
                            self.attach_child(parent, node, index)?;
                        }
                    }
                }
                Ok(OpResult::Created { node })
            }
            Operation::Get { address } => {
                let result = self.get_address(&address)?;
                Ok(OpResult::Got { result })
            }
            Operation::Set { address, value } => {
                self.set_address(&address, value)?;
                Ok(OpResult::Ok)
            }
            Operation::Insert {
                address,
                index,
                value,
            } => {
                self.insert_address(&address, index, value)?;
                Ok(OpResult::Ok)
            }
            Operation::Remove { address } => {
                self.remove_address(&address)?;
                Ok(OpResult::Ok)
            }
            Operation::Move { address, from, to } => {
                self.move_address(&address, from, to)?;
                Ok(OpResult::Ok)
            }
            Operation::Link { from, to, label } => {
                self.link(from, to, label)?;
                Ok(OpResult::Ok)
            }
            Operation::Unlink { from, to, label } => {
                self.unlink(from, to, label)?;
                Ok(OpResult::Ok)
            }
            Operation::Clear { address } => {
                self.clear_address(&address)?;
                Ok(OpResult::Ok)
            }
            Operation::AddResidue { node, token } => {
                self.add_residue(node, token)?;
                Ok(OpResult::Ok)
            }
        }
    }

    fn keyed_selector(key: &AttributeKey) -> AttributeSelector {
        AttributeSelector::Key {
            model_id: key.model_id.clone(),
            attribute_id: key.attribute_id.clone(),
        }
    }

    fn compile_path_address(&self, path: &str) -> Result<Lens, GraphError> {
        let parsed = GraphPath::parse(path)?;
        self.compile_path(&parsed)
    }

    fn get_lens_slot(
        &self,
        node: NodeId,
        key: &AttributeKey,
        name: &QualifiedName,
    ) -> Result<Slot, GraphError> {
        let owner = self.require_node(node)?;
        if let Some(slot) = owner.slot(key).or_else(|| owner.slot_by_name(name)) {
            Ok(slot.clone())
        } else {
            Ok(Slot::new(key.clone(), name.clone(), SlotValue::Absent))
        }
    }

    fn get_lens_entry(
        &self,
        node: NodeId,
        key: &AttributeKey,
        name: &QualifiedName,
        index: usize,
    ) -> Result<GraphValue, GraphError> {
        let owner = self.require_node(node)?;
        let slot = owner
            .slot(key)
            .or_else(|| owner.slot_by_name(name))
            .ok_or_else(|| {
                GraphError::new(
                    ErrorCode::IndexOutOfBounds,
                    format!("index {index} is out of bounds for length 0"),
                )
                .with_node(node)
                .with_attribute(key.to_string())
            })?;
        let items = match &slot.value {
            SlotValue::Collection { items } => items,
            _ => {
                return Err(GraphError::new(
                    ErrorCode::NotACollection,
                    format!("attribute {key} is not a collection"),
                )
                .with_node(node)
                .with_attribute(key.to_string()))
            }
        };
        items.get(index).cloned().ok_or_else(|| {
            GraphError::new(
                ErrorCode::IndexOutOfBounds,
                format!("index {index} is out of bounds for length {}", items.len()),
            )
            .with_node(node)
            .with_attribute(key.to_string())
        })
    }

    fn get_address(&self, address: &Address) -> Result<GetResult, GraphError> {
        match address {
            Address::Node { node } => Ok(GetResult::Node {
                node: self.require_node(*node)?.clone(),
            }),
            Address::Attribute { node, selector } => {
                let slot = self.get_attribute(*node, selector)?;
                Ok(GetResult::Slot { slot })
            }
            Address::Entry {
                node,
                selector,
                index,
            } => {
                let value = self.get_entry(*node, selector, *index)?;
                Ok(GetResult::Value { value })
            }
            Address::Children { node } => {
                let nodes = self.children_of(*node)?.to_vec();
                Ok(GetResult::NodeIds { nodes })
            }
            Address::Child { node, index } => {
                let child = {
                    let owner = self.require_node(*node)?;
                    owner.children.get(*index).copied().ok_or_else(|| {
                        GraphError::new(
                            ErrorCode::IndexOutOfBounds,
                            format!(
                                "child index {index} is out of bounds for length {}",
                                owner.children.len()
                            ),
                        )
                        .with_node(*node)
                    })?
                };
                Ok(GetResult::Node {
                    node: self.require_node(child)?.clone(),
                })
            }
            Address::Links { node } => Ok(GetResult::Links {
                links: self.links_of(*node)?,
            }),
            Address::Residue { node } => Ok(GetResult::Residue {
                tokens: self.residue_of(*node)?.to_vec(),
            }),
            Address::Path { path } => {
                let lens = self.compile_path_address(path)?;
                match lens.kind {
                    LensKind::Node(node) => Ok(GetResult::Node {
                        node: self.require_node(node)?.clone(),
                    }),
                    LensKind::Attribute { node, key, name } => Ok(GetResult::Slot {
                        slot: self.get_lens_slot(node, &key, &name)?,
                    }),
                    LensKind::Entry {
                        node,
                        key,
                        name,
                        index,
                    } => Ok(GetResult::Value {
                        value: self.get_lens_entry(node, &key, &name, index)?,
                    }),
                    LensKind::Children { node } => Ok(GetResult::NodeIds {
                        nodes: self.children_of(node)?.to_vec(),
                    }),
                    LensKind::Child { node, index } => {
                        let children = self.children_of(node)?;
                        let child = children.get(index).copied().ok_or_else(|| {
                            GraphError::new(
                                ErrorCode::IndexOutOfBounds,
                                format!(
                                    "child index {index} is out of bounds for length {}",
                                    children.len()
                                ),
                            )
                            .with_node(node)
                        })?;
                        Ok(GetResult::Node {
                            node: self.require_node(child)?.clone(),
                        })
                    }
                    LensKind::Links { node } => Ok(GetResult::Links {
                        links: self.links_of(node)?,
                    }),
                    LensKind::Link { node, index } => {
                        let link =
                            self.links_of(node)?.into_iter().nth(index).ok_or_else(|| {
                                GraphError::new(
                                    ErrorCode::IndexOutOfBounds,
                                    format!("link index {index} is out of bounds"),
                                )
                                .with_node(node)
                            })?;
                        Ok(GetResult::Links { links: vec![link] })
                    }
                    LensKind::Residue { node } => Ok(GetResult::Residue {
                        tokens: self.residue_of(node)?.to_vec(),
                    }),
                }
            }
        }
    }

    fn set_address(&mut self, address: &Address, value: InputValue) -> Result<(), GraphError> {
        match address {
            Address::Attribute { node, selector } => {
                self.set_attribute(*node, selector, value)?;
                Ok(())
            }
            Address::Entry {
                node,
                selector,
                index,
            } => {
                self.set_entry(*node, selector, *index, value)?;
                Ok(())
            }
            Address::Path { path } => {
                let lens = self.compile_path_address(path)?;
                match lens.kind {
                    LensKind::Attribute { node, key, .. } => {
                        self.set_attribute(node, &Self::keyed_selector(&key), value)?;
                        Ok(())
                    }
                    LensKind::Entry {
                        node, key, index, ..
                    } => {
                        self.set_entry(node, &Self::keyed_selector(&key), index, value)?;
                        Ok(())
                    }
                    LensKind::Children { node } => {
                        let children = children_from_input(node, value)?;
                        self.set_children(node, children)?;
                        Ok(())
                    }
                    LensKind::Child { node, index } => {
                        let child = node_from_input(node, value, "child")?;
                        self.set_child(node, index, child)?;
                        Ok(())
                    }
                    LensKind::Links { node } => {
                        let edges = links_from_input(node, value)?;
                        self.set_links(node, edges)?;
                        Ok(())
                    }
                    LensKind::Link { node, index } => {
                        let edge = link_edge_from_input(node, value)?;
                        self.set_link(node, index, edge)?;
                        Ok(())
                    }
                    LensKind::Residue { node } => {
                        let tokens = residue_from_input(node, value)?;
                        self.set_residue(node, tokens)?;
                        Ok(())
                    }
                    LensKind::Node(_) => Err(invalid_operation(
                        "set requires an attribute, collection entry, or structural address",
                    )),
                }
            }
            _ => Err(invalid_operation(
                "set requires an attribute or collection entry address",
            )),
        }
    }

    fn insert_address(
        &mut self,
        address: &Address,
        index: Option<usize>,
        value: InputValue,
    ) -> Result<(), GraphError> {
        match address {
            Address::Attribute { node, selector } => {
                self.insert_collection(*node, selector, index, value)?;
                Ok(())
            }
            Address::Children { node } => {
                let InputValue::Node(child) = value else {
                    return Err(GraphError::new(
                        ErrorCode::TypeMismatch,
                        "inserting into children requires a node input",
                    )
                    .with_node(*node));
                };
                self.attach_child(*node, child, index)?;
                Ok(())
            }
            Address::Path { path } => {
                let lens = self.compile_path_address(path)?;
                match lens.kind {
                    LensKind::Attribute { node, key, .. } => {
                        self.insert_collection(node, &Self::keyed_selector(&key), index, value)?;
                        Ok(())
                    }
                    LensKind::Children { node } => {
                        let child = node_from_input(node, value, "child")?;
                        self.attach_child(node, child, index)?;
                        Ok(())
                    }
                    LensKind::Links { node } => {
                        let edge = link_edge_from_input(node, value)?;
                        self.insert_link(node, index, edge)?;
                        Ok(())
                    }
                    LensKind::Residue { node } => {
                        let token = residue_token_from_input(node, value)?;
                        self.insert_residue(node, index, token)?;
                        Ok(())
                    }
                    _ => Err(invalid_operation(
                        "insert requires a collection attribute, children, links, or residue address",
                    )),
                }
            }
            _ => Err(invalid_operation(
                "insert requires a collection attribute or children address",
            )),
        }
    }

    fn remove_address(&mut self, address: &Address) -> Result<(), GraphError> {
        match address {
            Address::Node { node } => self.remove_node(*node),
            Address::Attribute { node, selector } => {
                self.remove_attribute(*node, selector)?;
                Ok(())
            }
            Address::Entry {
                node,
                selector,
                index,
            } => {
                self.remove_entry(*node, selector, *index)?;
                Ok(())
            }
            Address::Child { node, index } => {
                self.remove_child(*node, *index)?;
                Ok(())
            }
            Address::Children { node } => self.clear_children(*node),
            Address::Path { path } => {
                let lens = self.compile_path_address(path)?;
                match lens.kind {
                    LensKind::Node(node) => self.remove_node(node),
                    LensKind::Attribute { node, key, .. } => {
                        self.remove_attribute(node, &Self::keyed_selector(&key))?;
                        Ok(())
                    }
                    LensKind::Entry {
                        node, key, index, ..
                    } => {
                        self.remove_entry(node, &Self::keyed_selector(&key), index)?;
                        Ok(())
                    }
                    LensKind::Children { node } => self.clear_children(node),
                    LensKind::Child { node, index } => {
                        self.remove_child(node, index)?;
                        Ok(())
                    }
                    LensKind::Links { node } => self.clear_links(node),
                    LensKind::Link { node, index } => {
                        self.remove_link(node, index)?;
                        Ok(())
                    }
                    LensKind::Residue { node } => {
                        self.clear_residue(node)?;
                        Ok(())
                    }
                }
            }
            Address::Links { .. } | Address::Residue { .. } => Err(invalid_operation(
                "remove cannot address links or residue; use clear",
            )),
        }
    }

    fn move_address(
        &mut self,
        address: &Address,
        from: usize,
        to: usize,
    ) -> Result<(), GraphError> {
        match address {
            Address::Attribute { node, selector } => {
                self.move_collection(*node, selector, from, to)?;
                Ok(())
            }
            Address::Children { node } => {
                self.move_child(*node, from, to)?;
                Ok(())
            }
            Address::Path { path } => {
                let lens = self.compile_path_address(path)?;
                match lens.kind {
                    LensKind::Attribute { node, key, .. } => {
                        self.move_collection(node, &Self::keyed_selector(&key), from, to)?;
                        Ok(())
                    }
                    LensKind::Children { node } => {
                        self.move_child(node, from, to)?;
                        Ok(())
                    }
                    LensKind::Links { node } => {
                        self.move_link(node, from, to)?;
                        Ok(())
                    }
                    LensKind::Residue { .. } => Err(invalid_operation(
                        "edit.residue_move_unsupported: residue tokens cannot be moved; remove or re-insert them",
                    )),
                    _ => Err(invalid_operation(
                        "move requires a collection attribute, children, or links address",
                    )),
                }
            }
            Address::Residue { .. } => Err(invalid_operation(
                "edit.residue_move_unsupported: residue tokens cannot be moved; remove or re-insert them",
            )),
            _ => Err(invalid_operation(
                "move requires a collection attribute, children, or links address",
            )),
        }
    }

    fn clear_address(&mut self, address: &Address) -> Result<(), GraphError> {
        match address {
            Address::Node { node } => self.clear_node(*node),
            Address::Attribute { node, selector } => self.clear_attribute(*node, selector),
            Address::Children { node } => self.clear_children(*node),
            Address::Links { node } => self.clear_links(*node),
            Address::Residue { node } => {
                self.clear_residue(*node)?;
                Ok(())
            }
            Address::Path { path } => {
                let lens = self.compile_path_address(path)?;
                match lens.kind {
                    LensKind::Node(node) => self.clear_node(node),
                    LensKind::Attribute { node, key, .. } => {
                        self.clear_attribute(node, &Self::keyed_selector(&key))
                    }
                    LensKind::Children { node } => self.clear_children(node),
                    LensKind::Links { node } => self.clear_links(node),
                    LensKind::Residue { node } => {
                        self.clear_residue(node)?;
                        Ok(())
                    }
                    LensKind::Entry { .. } | LensKind::Child { .. } | LensKind::Link { .. } => {
                        Err(invalid_operation(
                            "clear requires a node, attribute, children, links, or residue address",
                        ))
                    }
                }
            }
            Address::Entry { .. } | Address::Child { .. } => Err(invalid_operation(
                "clear requires a node, attribute, children, links, or residue address",
            )),
        }
    }
}

fn invalid_operation(detail: &str) -> GraphError {
    GraphError::new(ErrorCode::InvalidOperation, detail)
}
