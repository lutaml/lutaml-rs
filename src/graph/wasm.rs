//! `wasm-bindgen` exports for the live instance graph (issue #49).
//!
//! A JavaScript host drives the same kernel through numeric graph handles and
//! the same operation JSON accepted by every other binding:
//!
//! - `graph_create(schema_json)` / `graph_from_snapshot(snapshot_json)` allocate
//!   a graph handle;
//! - `graph_execute_json(handle, request_json)` executes one request envelope
//!   and always returns the response envelope JSON string;
//! - `graph_apply_json(handle, operation_json)` executes one operation object
//!   directly and returns the result JSON, throwing a structured `GraphError`
//!   (with `code`, `message`, `node`, `attribute`, `path`) on failure;
//! - node handle views read `graph_node_json`, `graph_attribute_json`,
//!   `graph_children_json`, `graph_links_json`, `graph_residue_json`, and
//!   `graph_compile_path_json` over stable node ids.
//!
//! All semantics live in the kernel; this module only addresses the registry
//! and converts between JS-friendly JSON and kernel types.

use super::error::{ErrorCode, GraphError};
use super::model::{AttributeSelector, NodeId, QualifiedName};
use super::node::ResidueToken;
use super::path::GraphPath;
use super::protocol::Operation;
use super::state::InstanceGraph;
use super::value::InputValue;
use crate::value::Value;
use serde_json::json;
use std::cell::RefCell;
use std::collections::BTreeMap;
use wasm_bindgen::prelude::*;

#[derive(Default)]
struct Registry {
    next_handle: u32,
    graphs: BTreeMap<u32, InstanceGraph>,
}

thread_local! {
    static REGISTRY: RefCell<Registry> = const {
        RefCell::new(Registry {
            next_handle: 1,
            graphs: BTreeMap::new(),
        })
    };
}

fn js_error(error: GraphError) -> JsValue {
    serde_wasm_bindgen::to_value(&error).unwrap_or_else(|_| JsValue::from_str(&error.message))
}

fn wire_error(message: impl Into<String>) -> JsValue {
    js_error(GraphError::new(ErrorCode::InvalidWire, message))
}

fn serialize<T: serde::Serialize>(value: &T) -> Result<String, JsValue> {
    serde_json::to_string(value).map_err(|error| wire_error(error.to_string()))
}

fn unknown_handle(handle: u32) -> JsValue {
    js_error(GraphError::new(
        ErrorCode::UnknownNode,
        format!("unknown graph handle {handle}"),
    ))
}

fn node_u32(node: NodeId) -> Result<u32, JsValue> {
    u32::try_from(node.raw()).map_err(|_| {
        wire_error(format!(
            "node id {} exceeds the wasm handle range",
            node.raw()
        ))
    })
}

fn node_id(node: u32) -> NodeId {
    NodeId::new(u64::from(node))
}

fn with_graph<T>(
    handle: u32,
    f: impl FnOnce(&InstanceGraph) -> Result<T, GraphError>,
) -> Result<T, JsValue> {
    REGISTRY.with(|registry| {
        let registry = registry.borrow();
        let graph = registry
            .graphs
            .get(&handle)
            .ok_or_else(|| unknown_handle(handle))?;
        f(graph).map_err(js_error)
    })
}

fn with_graph_mut<T>(
    handle: u32,
    f: impl FnOnce(&mut InstanceGraph) -> Result<T, GraphError>,
) -> Result<T, JsValue> {
    REGISTRY.with(|registry| {
        let mut registry = registry.borrow_mut();
        let graph = registry
            .graphs
            .get_mut(&handle)
            .ok_or_else(|| unknown_handle(handle))?;
        f(graph).map_err(js_error)
    })
}

fn parse_json<T: serde::de::DeserializeOwned>(input: &str, label: &str) -> Result<T, JsValue> {
    serde_json::from_str(input).map_err(|error| wire_error(format!("invalid {label}: {error}")))
}

fn selector_from_value(value: &serde_json::Value) -> Result<AttributeSelector, JsValue> {
    if let serde_json::Value::String(id) = value {
        return Ok(AttributeSelector::id(id.clone()));
    }
    serde_json::from_value(value.clone())
        .map_err(|error| wire_error(format!("invalid attribute selector: {error}")))
}

fn selector_from_json(input: &str) -> Result<AttributeSelector, JsValue> {
    let value: serde_json::Value = parse_json(input, "attribute selector")?;
    selector_from_value(&value)
}

fn qualified_name_from_json(input: &str) -> Result<QualifiedName, JsValue> {
    let value: serde_json::Value = parse_json(input, "qualified name")?;
    if let serde_json::Value::String(local_name) = &value {
        return Ok(QualifiedName::unqualified(local_name.clone()));
    }
    serde_json::from_value(value)
        .map_err(|error| wire_error(format!("invalid qualified name: {error}")))
}

fn decode_tagged_input(value: &serde_json::Value) -> Result<Option<InputValue>, JsValue> {
    let Some(object) = value.as_object() else {
        return Ok(None);
    };
    let Some(kind) = object.get("kind").and_then(serde_json::Value::as_str) else {
        return Ok(None);
    };
    if !matches!(kind, "null" | "value" | "node" | "collection") {
        return Ok(None);
    }
    serde_json::from_value(value.clone())
        .map(Some)
        .map_err(|error| wire_error(format!("invalid input value: {error}")))
}

/// Convert a JSON value into a kernel input: tagged input maps
/// (`{"kind":"node","node":1}`, `{"kind":"collection","items":[...]}`,
/// `{"kind":"value","value":...}`, `{"kind":"null"}`) are decoded verbatim;
/// plain arrays become collections when `collection` is true; everything else
/// is a neutral value for the kernel to cast.
fn input_from_json(value: serde_json::Value, collection: bool) -> Result<InputValue, JsValue> {
    if let Some(tagged) = decode_tagged_input(&value)? {
        return Ok(tagged);
    }
    match value {
        serde_json::Value::Null => Ok(InputValue::Null),
        serde_json::Value::Array(items) if collection => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                out.push(input_from_json(item, false)?);
            }
            Ok(InputValue::Collection(out))
        }
        other => Ok(InputValue::Value(Value::from(other))),
    }
}

fn input_from_json_text(value_json: &str, collection: bool) -> Result<InputValue, JsValue> {
    let value: serde_json::Value = parse_json(value_json, "value")?;
    input_from_json(value, collection)
}

fn attribute_collection(
    graph: &InstanceGraph,
    node: NodeId,
    selector: &AttributeSelector,
) -> Result<bool, GraphError> {
    Ok(graph.attribute_spec(node, selector)?.collection)
}

fn path_collection(graph: &InstanceGraph, path: &str) -> Result<bool, GraphError> {
    let parsed = GraphPath::parse(path)?;
    let lens = graph.compile_path(&parsed)?;
    if let Some((node, key, _)) = lens.owner() {
        let selector = AttributeSelector::key(key.model_id.clone(), key.attribute_id.clone());
        let spec = graph.attribute_spec(node, &selector)?;
        Ok(spec.collection && matches!(lens.kind, super::path::LensKind::Attribute { .. }))
    } else {
        Ok(matches!(
            lens.kind,
            super::path::LensKind::Children { .. }
                | super::path::LensKind::Links { .. }
                | super::path::LensKind::Residue { .. }
        ))
    }
}

fn apply_operation(handle: u32, operation: serde_json::Value) -> Result<String, JsValue> {
    let operation: Operation = serde_json::from_value(operation)
        .map_err(|error| wire_error(format!("invalid operation: {error}")))?;
    let result = with_graph_mut(handle, |graph| graph.apply(operation))?;
    serialize(&result)
}

// ---- Graph lifecycle --------------------------------------------------------

#[wasm_bindgen]
pub fn graph_create(schema_json: &str) -> Result<u32, JsValue> {
    let graph = InstanceGraph::from_schema_json(schema_json).map_err(js_error)?;
    Ok(REGISTRY.with(|registry| {
        let mut registry = registry.borrow_mut();
        let handle = registry.next_handle;
        registry.next_handle = registry.next_handle.wrapping_add(1).max(1);
        registry.graphs.insert(handle, graph);
        handle
    }))
}

#[wasm_bindgen]
pub fn graph_from_snapshot(snapshot_json: &str) -> Result<u32, JsValue> {
    let graph = InstanceGraph::from_json(snapshot_json).map_err(js_error)?;
    Ok(REGISTRY.with(|registry| {
        let mut registry = registry.borrow_mut();
        let handle = registry.next_handle;
        registry.next_handle = registry.next_handle.wrapping_add(1).max(1);
        registry.graphs.insert(handle, graph);
        handle
    }))
}

#[wasm_bindgen]
pub fn graph_destroy(handle: u32) -> bool {
    REGISTRY.with(|registry| registry.borrow_mut().graphs.remove(&handle).is_some())
}

// ---- Protocol / state -------------------------------------------------------

/// Execute one request envelope and return the response envelope JSON string.
/// The kernel always returns a response envelope; this function only fails
/// for an unknown graph handle.
#[wasm_bindgen]
pub fn graph_execute_json(handle: u32, request_json: &str) -> Result<String, JsValue> {
    with_graph_mut(handle, |graph| Ok(graph.execute_json(request_json)))
}

/// Execute one operation object (`{"op": ...}`) directly, returning the
/// result JSON string.
#[wasm_bindgen]
pub fn graph_apply_json(handle: u32, operation_json: &str) -> Result<String, JsValue> {
    let operation: serde_json::Value = parse_json(operation_json, "operation")?;
    apply_operation(handle, operation)
}

#[wasm_bindgen]
pub fn graph_snapshot_json(handle: u32) -> Result<String, JsValue> {
    with_graph(handle, |graph| graph.to_json())
}

/// Delta put for a graph snapshot: returns the snapshot JSON bytes equal to
/// `graph_snapshot_json`, reusing unchanged node records from `previous_json`.
#[wasm_bindgen]
pub fn graph_delta_put_json(handle: u32, previous_json: &str) -> Result<String, JsValue> {
    with_graph(handle, |graph| {
        graph
            .delta_put_json(previous_json)
            .map_err(|error| GraphError::new(ErrorCode::InvalidOperation, error.to_string()))
    })
}

#[wasm_bindgen]
pub fn graph_schema_json(handle: u32) -> Result<String, JsValue> {
    with_graph(handle, |graph| graph.schema_json())
}

#[wasm_bindgen]
pub fn graph_summary_json(handle: u32) -> Result<String, JsValue> {
    with_graph(handle, |graph| {
        let root = graph.root().map(|id| id.raw());
        Ok(serde_json::to_string(&json!({
            "revision": graph.revision(),
            "root": root,
            "node_count": graph.node_count(),
        }))
        .unwrap_or_else(|_| "{}".to_owned()))
    })
}

#[wasm_bindgen]
pub fn graph_revision(handle: u32) -> Result<u32, JsValue> {
    let revision = with_graph(handle, |graph| Ok(graph.revision()))?;
    u32::try_from(revision)
        .map_err(|_| wire_error(format!("revision {revision} exceeds the wasm handle range")))
}

#[wasm_bindgen]
pub fn graph_root(handle: u32) -> Result<Option<u32>, JsValue> {
    match with_graph(handle, |graph| Ok(graph.root()))? {
        Some(node) => Ok(Some(node_u32(node)?)),
        None => Ok(None),
    }
}

#[wasm_bindgen]
pub fn graph_nodes_json(handle: u32) -> Result<String, JsValue> {
    with_graph(handle, |graph| {
        let ids: Vec<u64> = graph.nodes().keys().map(|node| node.raw()).collect();
        Ok(serde_json::to_string(&ids).unwrap_or_else(|_| "[]".to_owned()))
    })
}

#[wasm_bindgen]
pub fn graph_dirty_json(handle: u32) -> Result<String, JsValue> {
    with_graph(handle, |graph| {
        serde_json::to_string(graph.dirty())
            .map_err(|error| GraphError::new(ErrorCode::InvalidWire, error.to_string()))
    })
}

#[wasm_bindgen]
pub fn graph_clear_dirty(handle: u32) -> Result<(), JsValue> {
    with_graph_mut(handle, |graph| {
        graph.clear_dirty();
        Ok(())
    })
}

#[wasm_bindgen]
pub fn graph_mutation_log_json(handle: u32) -> Result<String, JsValue> {
    with_graph(handle, |graph| {
        serde_json::to_string(graph.mutation_log())
            .map_err(|error| GraphError::new(ErrorCode::InvalidWire, error.to_string()))
    })
}

// ---- Node handle views ------------------------------------------------------

#[wasm_bindgen]
pub fn graph_node_json(handle: u32, node: u32) -> Result<String, JsValue> {
    with_graph(handle, |graph| {
        let node = graph.require_node(node_id(node))?;
        Ok(serde_json::to_string(node).unwrap_or_else(|_| "null".to_owned()))
    })
}

#[wasm_bindgen]
pub fn graph_attribute_json(
    handle: u32,
    node: u32,
    selector_json: &str,
) -> Result<String, JsValue> {
    let selector = selector_from_json(selector_json)?;
    with_graph(handle, |graph| {
        let slot = graph.get_attribute(node_id(node), &selector)?;
        Ok(serde_json::to_string(&slot).unwrap_or_else(|_| "null".to_owned()))
    })
}

#[wasm_bindgen]
pub fn graph_entry_json(
    handle: u32,
    node: u32,
    selector_json: &str,
    index: u32,
) -> Result<String, JsValue> {
    let selector = selector_from_json(selector_json)?;
    with_graph(handle, |graph| {
        let value = graph.get_entry(node_id(node), &selector, index as usize)?;
        Ok(serde_json::to_string(&value).unwrap_or_else(|_| "null".to_owned()))
    })
}

#[wasm_bindgen]
pub fn graph_children_json(handle: u32, node: u32) -> Result<String, JsValue> {
    with_graph(handle, |graph| {
        let ids: Vec<u64> = graph
            .children_of(node_id(node))?
            .iter()
            .map(|id| id.raw())
            .collect();
        Ok(serde_json::to_string(&ids).unwrap_or_else(|_| "[]".to_owned()))
    })
}

#[wasm_bindgen]
pub fn graph_links_json(handle: u32, node: u32) -> Result<String, JsValue> {
    with_graph(handle, |graph| {
        let links = graph.links_of(node_id(node))?;
        Ok(serde_json::to_string(&links).unwrap_or_else(|_| "[]".to_owned()))
    })
}

#[wasm_bindgen]
pub fn graph_residue_json(handle: u32, node: u32) -> Result<String, JsValue> {
    with_graph(handle, |graph| {
        let residue = graph.residue_of(node_id(node))?;
        Ok(serde_json::to_string(residue).unwrap_or_else(|_| "[]".to_owned()))
    })
}

/// Compile a dotted path from `base` (or the graph root when `base` is
/// omitted) and return the neutral lens map as JSON.
#[wasm_bindgen]
pub fn graph_compile_path_json(
    handle: u32,
    base: Option<u32>,
    path: &str,
) -> Result<String, JsValue> {
    with_graph(handle, |graph| {
        let parsed = GraphPath::parse(path)?;
        let lens = match base {
            Some(base) => graph.compile_path_from(node_id(base), &parsed)?,
            None => graph.compile_path(&parsed)?,
        };
        Ok(lens.to_neutral().to_json_string())
    })
}

// ---- Direct operations ------------------------------------------------------

#[wasm_bindgen]
pub fn graph_create_node(handle: u32, model_id: &str) -> Result<u32, JsValue> {
    let node = with_graph_mut(handle, |graph| {
        let result = graph.apply(Operation::Create {
            model_id: model_id.to_owned(),
            name: None,
            namespace_prefix: None,
            parent: None,
            attribute: None,
            index: None,
        })?;
        match result {
            super::protocol::OpResult::Created { node } => Ok(node),
            _ => Err(GraphError::new(
                ErrorCode::InvalidOperation,
                "create did not return a node handle",
            )),
        }
    })?;
    node_u32(node)
}

#[wasm_bindgen]
pub fn graph_set_attribute_json(
    handle: u32,
    node: u32,
    selector_json: &str,
    value_json: &str,
) -> Result<(), JsValue> {
    let selector = selector_from_json(selector_json)?;
    let collection = with_graph(handle, |graph| {
        attribute_collection(graph, node_id(node), &selector)
    })?;
    let value = input_from_json_text(value_json, collection)?;
    apply_operation(
        handle,
        json!({
            "op": "set",
            "address": {"kind": "attribute", "node": node_id(node).raw(), "selector": selector},
            "value": serde_json::to_value(&value).map_err(|e| wire_error(e.to_string()))?,
        }),
    )?;
    Ok(())
}

#[wasm_bindgen]
pub fn graph_remove_attribute_json(
    handle: u32,
    node: u32,
    selector_json: &str,
) -> Result<(), JsValue> {
    let selector = selector_from_json(selector_json)?;
    apply_operation(
        handle,
        json!({
            "op": "remove",
            "address": {"kind": "attribute", "node": node_id(node).raw(), "selector": selector},
        }),
    )?;
    Ok(())
}

#[wasm_bindgen]
pub fn graph_clear_attribute_json(
    handle: u32,
    node: u32,
    selector_json: &str,
) -> Result<(), JsValue> {
    let selector = selector_from_json(selector_json)?;
    apply_operation(
        handle,
        json!({
            "op": "clear",
            "address": {"kind": "attribute", "node": node_id(node).raw(), "selector": selector},
        }),
    )?;
    Ok(())
}

#[wasm_bindgen]
pub fn graph_insert_json(
    handle: u32,
    node: u32,
    selector_json: &str,
    value_json: &str,
    index: Option<u32>,
) -> Result<(), JsValue> {
    let selector = selector_from_json(selector_json)?;
    let value = input_from_json_text(value_json, false)?;
    let mut operation = json!({
        "op": "insert",
        "address": {"kind": "attribute", "node": node_id(node).raw(), "selector": selector},
        "value": serde_json::to_value(&value).map_err(|e| wire_error(e.to_string()))?,
    });
    if let Some(index) = index {
        operation["index"] = json!(index);
    }
    apply_operation(handle, operation)?;
    Ok(())
}

#[wasm_bindgen]
pub fn graph_set_entry_json(
    handle: u32,
    node: u32,
    selector_json: &str,
    index: u32,
    value_json: &str,
) -> Result<(), JsValue> {
    let selector = selector_from_json(selector_json)?;
    let value = input_from_json_text(value_json, false)?;
    apply_operation(
        handle,
        json!({
            "op": "set",
            "address": {
                "kind": "entry",
                "node": node_id(node).raw(),
                "selector": selector,
                "index": index
            },
            "value": serde_json::to_value(&value).map_err(|e| wire_error(e.to_string()))?,
        }),
    )?;
    Ok(())
}

#[wasm_bindgen]
pub fn graph_remove_entry_json(
    handle: u32,
    node: u32,
    selector_json: &str,
    index: u32,
) -> Result<(), JsValue> {
    let selector = selector_from_json(selector_json)?;
    apply_operation(
        handle,
        json!({
            "op": "remove",
            "address": {
                "kind": "entry",
                "node": node_id(node).raw(),
                "selector": selector,
                "index": index
            },
        }),
    )?;
    Ok(())
}

#[wasm_bindgen]
pub fn graph_move_json(
    handle: u32,
    node: u32,
    selector_json: &str,
    from: u32,
    to: u32,
) -> Result<(), JsValue> {
    let selector = selector_from_json(selector_json)?;
    apply_operation(
        handle,
        json!({
            "op": "move",
            "address": {"kind": "attribute", "node": node_id(node).raw(), "selector": selector},
            "from": from,
            "to": to,
        }),
    )?;
    Ok(())
}

#[wasm_bindgen]
pub fn graph_link(
    handle: u32,
    from: u32,
    to: u32,
    label_json: Option<String>,
) -> Result<(), JsValue> {
    let mut operation = json!({
        "op": "link",
        "from": node_id(from).raw(),
        "to": node_id(to).raw(),
    });
    if let Some(label) = label_json.filter(|label| !label.is_empty()) {
        operation["label"] = serde_json::to_value(qualified_name_from_json(&label)?)
            .map_err(|e| wire_error(e.to_string()))?;
    }
    apply_operation(handle, operation)?;
    Ok(())
}

#[wasm_bindgen]
pub fn graph_unlink(
    handle: u32,
    from: u32,
    to: u32,
    label_json: Option<String>,
) -> Result<(), JsValue> {
    let mut operation = json!({
        "op": "unlink",
        "from": node_id(from).raw(),
        "to": node_id(to).raw(),
    });
    if let Some(label) = label_json.filter(|label| !label.is_empty()) {
        operation["label"] = serde_json::to_value(qualified_name_from_json(&label)?)
            .map_err(|e| wire_error(e.to_string()))?;
    }
    apply_operation(handle, operation)?;
    Ok(())
}

#[wasm_bindgen]
pub fn graph_attach_child(
    handle: u32,
    parent: u32,
    child: u32,
    index: Option<u32>,
) -> Result<(), JsValue> {
    let mut operation = json!({
        "op": "insert",
        "address": {"kind": "children", "node": node_id(parent).raw()},
        "value": {"kind": "node", "node": node_id(child).raw()},
    });
    if let Some(index) = index {
        operation["index"] = json!(index);
    }
    apply_operation(handle, operation)?;
    Ok(())
}

#[wasm_bindgen]
pub fn graph_remove_child(handle: u32, parent: u32, index: u32) -> Result<(), JsValue> {
    apply_operation(
        handle,
        json!({
            "op": "remove",
            "address": {"kind": "child", "node": node_id(parent).raw(), "index": index},
        }),
    )?;
    Ok(())
}

#[wasm_bindgen]
pub fn graph_move_child(handle: u32, parent: u32, from: u32, to: u32) -> Result<(), JsValue> {
    apply_operation(
        handle,
        json!({
            "op": "move",
            "address": {"kind": "children", "node": node_id(parent).raw()},
            "from": from,
            "to": to,
        }),
    )?;
    Ok(())
}

#[wasm_bindgen]
pub fn graph_clear_children(handle: u32, node: u32) -> Result<(), JsValue> {
    apply_operation(
        handle,
        json!({
            "op": "clear",
            "address": {"kind": "children", "node": node_id(node).raw()},
        }),
    )?;
    Ok(())
}

#[wasm_bindgen]
pub fn graph_clear_links(handle: u32, node: u32) -> Result<(), JsValue> {
    apply_operation(
        handle,
        json!({
            "op": "clear",
            "address": {"kind": "links", "node": node_id(node).raw()},
        }),
    )?;
    Ok(())
}

#[wasm_bindgen]
pub fn graph_clear_residue(handle: u32, node: u32) -> Result<(), JsValue> {
    apply_operation(
        handle,
        json!({
            "op": "clear",
            "address": {"kind": "residue", "node": node_id(node).raw()},
        }),
    )?;
    Ok(())
}

#[wasm_bindgen]
pub fn graph_add_residue_json(handle: u32, node: u32, token_json: &str) -> Result<(), JsValue> {
    let token: ResidueToken = parse_json(token_json, "residue token")?;
    apply_operation(
        handle,
        json!({
            "op": "add_residue",
            "node": node_id(node).raw(),
            "token": serde_json::to_value(token).map_err(|e| wire_error(e.to_string()))?,
        }),
    )?;
    Ok(())
}

#[wasm_bindgen]
pub fn graph_clear_node(handle: u32, node: u32) -> Result<(), JsValue> {
    apply_operation(
        handle,
        json!({"op": "clear", "address": {"kind": "node", "node": node_id(node).raw()}}),
    )?;
    Ok(())
}

#[wasm_bindgen]
pub fn graph_remove_node(handle: u32, node: u32) -> Result<(), JsValue> {
    apply_operation(
        handle,
        json!({"op": "remove", "address": {"kind": "node", "node": node_id(node).raw()}}),
    )?;
    Ok(())
}

#[wasm_bindgen]
pub fn graph_set_root(handle: u32, node: u32) -> Result<(), JsValue> {
    with_graph_mut(handle, |graph| graph.set_root(node_id(node)))?;
    Ok(())
}

// ---- Path-addressed operations ---------------------------------------------

#[wasm_bindgen]
pub fn graph_get_path_json(handle: u32, path: &str) -> Result<String, JsValue> {
    apply_operation(
        handle,
        json!({"op": "get", "address": {"kind": "path", "path": path}}),
    )
}

#[wasm_bindgen]
pub fn graph_set_path_json(handle: u32, path: &str, value_json: &str) -> Result<(), JsValue> {
    let collection = with_graph(handle, |graph| path_collection(graph, path))?;
    let value = input_from_json_text(value_json, collection)?;
    apply_operation(
        handle,
        json!({
            "op": "set",
            "address": {"kind": "path", "path": path},
            "value": serde_json::to_value(&value).map_err(|e| wire_error(e.to_string()))?,
        }),
    )?;
    Ok(())
}

#[wasm_bindgen]
pub fn graph_insert_path_json(
    handle: u32,
    path: &str,
    value_json: &str,
    index: Option<u32>,
) -> Result<(), JsValue> {
    let value = input_from_json_text(value_json, false)?;
    let mut operation = json!({
        "op": "insert",
        "address": {"kind": "path", "path": path},
        "value": serde_json::to_value(&value).map_err(|e| wire_error(e.to_string()))?,
    });
    if let Some(index) = index {
        operation["index"] = json!(index);
    }
    apply_operation(handle, operation)?;
    Ok(())
}

#[wasm_bindgen]
pub fn graph_remove_path_json(handle: u32, path: &str) -> Result<(), JsValue> {
    apply_operation(
        handle,
        json!({"op": "remove", "address": {"kind": "path", "path": path}}),
    )?;
    Ok(())
}

#[wasm_bindgen]
pub fn graph_move_path_json(handle: u32, path: &str, from: u32, to: u32) -> Result<(), JsValue> {
    apply_operation(
        handle,
        json!({
            "op": "move",
            "address": {"kind": "path", "path": path},
            "from": from,
            "to": to,
        }),
    )?;
    Ok(())
}

#[wasm_bindgen]
pub fn graph_clear_path_json(handle: u32, path: &str) -> Result<(), JsValue> {
    apply_operation(
        handle,
        json!({"op": "clear", "address": {"kind": "path", "path": path}}),
    )?;
    Ok(())
}
