//! Thin Python host views over the live instance graph kernel.
//!
//! Every semantic rule (casting, validation, cycle checks, mutation ordering,
//! dirty sets, residue preservation, error codes) is executed by
//! `lutaml_rs::graph::InstanceGraph`. This module only converts between Python
//! values and the kernel's neutral value maps and wraps node handles in
//! `NodeView` objects sharing one graph state.

use std::sync::{Arc, Mutex, MutexGuard};

use lutaml_rs::contracts::BuiltinType;
use lutaml_rs::executor::ScalarValue;
use lutaml_rs::graph::{
    Address, AttributeSelector, GetResult, GraphError as KernelGraphError, GraphPath, GraphValue,
    InputValue, InstanceGraph, LensKind, NodeId, OpResult, Operation, QualifiedName, ResidueToken,
    Slot,
};
use lutaml_rs::value::{ObjectMap, Value as Neutral};
use pyo3::exceptions::{PyRuntimeError, PyTypeError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::{PyBool, PyDict, PyFloat, PyInt, PyList, PyString, PyTuple};

fn graph_error(py: Python<'_>, error: &KernelGraphError) -> PyErr {
    let err = crate::GraphError::new_err(error.to_string());
    let value = err.value_bound(py);
    let _ = value.setattr("code", error.code.as_str());
    let _ = value.setattr("message", error.message.as_str());
    let _ = value.setattr("node", error.node.map(NodeId::raw));
    let _ = value.setattr("attribute", error.attribute.clone());
    let _ = value.setattr("path", error.path.clone());
    err
}

fn lock_error() -> PyErr {
    PyRuntimeError::new_err("graph state lock poisoned")
}

struct GraphState {
    graph: Mutex<InstanceGraph>,
}

impl GraphState {
    fn new(graph: InstanceGraph) -> Arc<Self> {
        Arc::new(Self {
            graph: Mutex::new(graph),
        })
    }

    fn lock(&self) -> PyResult<MutexGuard<'_, InstanceGraph>> {
        self.graph.lock().map_err(|_| lock_error())
    }

    fn apply(&self, py: Python<'_>, operation: Operation) -> PyResult<OpResult> {
        let mut graph = self.lock()?;
        graph
            .apply(operation)
            .map_err(|error| graph_error(py, &error))
    }

    fn with_graph<T>(
        &self,
        py: Python<'_>,
        f: impl FnOnce(&InstanceGraph) -> Result<T, KernelGraphError>,
    ) -> PyResult<T> {
        let graph = self.lock()?;
        f(&graph).map_err(|error| graph_error(py, &error))
    }
}

fn is_integer_spelling(text: &str) -> bool {
    let unsigned = text.strip_prefix('-').unwrap_or(text);
    !unsigned.is_empty() && unsigned.bytes().all(|byte| byte.is_ascii_digit())
}

#[allow(clippy::only_used_in_recursion)]
fn py_to_neutral(py: Python<'_>, obj: &Bound<'_, PyAny>) -> PyResult<Neutral> {
    if obj.is_none() {
        return Ok(Neutral::Null);
    }
    if obj.is_instance_of::<PyBool>() {
        return Ok(Neutral::Bool(obj.extract::<bool>()?));
    }
    if let Ok(text) = obj.downcast::<PyString>() {
        return Ok(Neutral::String(text.to_cow()?.into_owned()));
    }
    if let Ok(text) = obj.downcast::<PyInt>() {
        let rendered = text.str()?;
        return Ok(Neutral::Number(rendered.to_cow()?.into_owned()));
    }
    if let Ok(number) = obj.downcast::<PyFloat>() {
        let value = number.value();
        if !value.is_finite() {
            return Err(PyValueError::new_err(
                "non-finite float cannot be represented as a neutral value",
            ));
        }
        return Ok(Neutral::Number(lutaml_rs::values::float_wire(value)));
    }
    if let Ok(list) = obj.downcast::<PyList>() {
        let mut items = Vec::with_capacity(list.len());
        for item in list.iter() {
            items.push(py_to_neutral(py, &item)?);
        }
        return Ok(Neutral::Array(items));
    }
    if let Ok(tuple) = obj.downcast::<PyTuple>() {
        let mut items = Vec::with_capacity(tuple.len());
        for item in tuple.iter() {
            items.push(py_to_neutral(py, &item)?);
        }
        return Ok(Neutral::Array(items));
    }
    if let Ok(dict) = obj.downcast::<PyDict>() {
        let mut map = ObjectMap::new();
        for (key, value) in dict.iter() {
            let key = match key.downcast::<PyString>() {
                Ok(text) => text.to_cow()?.into_owned(),
                Err(_) => return Err(PyTypeError::new_err("neutral object keys must be strings")),
            };
            map.insert(key, py_to_neutral(py, &value)?);
        }
        return Ok(Neutral::Object(map));
    }
    Err(PyTypeError::new_err(format!(
        "unsupported Python value for neutral conversion: {}",
        obj.get_type().name()?
    )))
}

fn neutral_to_py(py: Python<'_>, value: &Neutral) -> PyResult<Py<PyAny>> {
    match value {
        Neutral::Null => Ok(py.None()),
        Neutral::Bool(flag) => Ok(flag.into_py(py)),
        Neutral::Number(text) => {
            if is_integer_spelling(text) {
                let int_type = py.import_bound("builtins")?.getattr("int")?;
                let obj = int_type.call1((text.clone(),))?;
                return Ok(obj.unbind());
            }
            let number: f64 = text
                .parse()
                .map_err(|_| PyValueError::new_err(format!("invalid number spelling {text:?}")))?;
            if !number.is_finite() {
                return Err(PyValueError::new_err(format!(
                    "number spelling {text:?} is not finite"
                )));
            }
            Ok(PyFloat::new_bound(py, number).into_any().unbind())
        }
        Neutral::String(text) => Ok(PyString::new_bound(py, text).into_any().unbind()),
        Neutral::Array(items) => {
            let list = PyList::empty_bound(py);
            for item in items {
                list.append(neutral_to_py(py, item)?)?;
            }
            Ok(list.into_any().unbind())
        }
        Neutral::Object(map) => {
            let dict = PyDict::new_bound(py);
            for (key, item) in map.entries() {
                dict.set_item(key, neutral_to_py(py, item)?)?;
            }
            Ok(dict.into_any().unbind())
        }
    }
}

fn serde_to_py<T: serde::Serialize>(py: Python<'_>, value: &T) -> PyResult<Py<PyAny>> {
    let json = serde_json::to_value(value).map_err(|error| {
        PyValueError::new_err(format!("failed to serialize graph value: {error}"))
    })?;
    neutral_to_py(py, &Neutral::from(json))
}

fn json_text_to_py(py: Python<'_>, json_text: &str) -> PyResult<Py<PyAny>> {
    let json: serde_json::Value = serde_json::from_str(json_text)
        .map_err(|error| PyValueError::new_err(format!("invalid JSON: {error}")))?;
    neutral_to_py(py, &Neutral::from(json))
}

fn neutral_json_from_py(py: Python<'_>, obj: &Bound<'_, PyAny>) -> PyResult<String> {
    if let Ok(text) = obj.downcast::<PyString>() {
        return Ok(text.to_cow()?.into_owned());
    }
    Ok(py_to_neutral(py, obj)?.to_json_string())
}

fn selector_from_py(py: Python<'_>, obj: &Bound<'_, PyAny>) -> PyResult<AttributeSelector> {
    if let Ok(text) = obj.downcast::<PyString>() {
        return Ok(AttributeSelector::id(text.to_cow()?.into_owned()));
    }
    let json = neutral_json_from_py(py, obj)?;
    serde_json::from_str(&json)
        .map_err(|error| PyValueError::new_err(format!("invalid attribute selector: {error}")))
}

fn qualified_name_from_py(
    py: Python<'_>,
    obj: &Bound<'_, PyAny>,
) -> PyResult<Option<QualifiedName>> {
    if obj.is_none() {
        return Ok(None);
    }
    if let Ok(text) = obj.downcast::<PyString>() {
        return Ok(Some(QualifiedName::unqualified(
            text.to_cow()?.into_owned(),
        )));
    }
    let json = neutral_json_from_py(py, obj)?;
    serde_json::from_str::<QualifiedName>(&json)
        .map(Some)
        .map_err(|error| PyValueError::new_err(format!("invalid qualified name: {error}")))
}

fn residue_token_from_py(py: Python<'_>, obj: &Bound<'_, PyAny>) -> PyResult<ResidueToken> {
    let json = neutral_json_from_py(py, obj)?;
    serde_json::from_str(&json)
        .map_err(|error| PyValueError::new_err(format!("invalid residue token: {error}")))
}

fn node_id_from_py(obj: &Bound<'_, PyAny>) -> PyResult<NodeId> {
    if let Ok(view) = obj.downcast::<PyNodeView>() {
        return Ok(view.borrow().handle);
    }
    let raw: u64 = obj
        .extract()
        .map_err(|_| PyTypeError::new_err("node must be an int handle or NodeView"))?;
    Ok(NodeId::new(raw))
}

fn tagged_input_from_py(py: Python<'_>, dict: &Bound<'_, PyDict>) -> PyResult<Option<InputValue>> {
    let Some(kind) = dict.get_item("kind")? else {
        return Ok(None);
    };
    let Ok(kind) = kind.extract::<String>() else {
        return Ok(None);
    };
    if !matches!(kind.as_str(), "null" | "value" | "node" | "collection") {
        return Ok(None);
    }
    let json = py_to_neutral(py, dict.as_any())?.to_json_string();
    let input: InputValue = serde_json::from_str(&json)
        .map_err(|error| PyValueError::new_err(format!("invalid input value: {error}")))?;
    Ok(Some(input))
}

fn py_to_input_element(py: Python<'_>, obj: &Bound<'_, PyAny>) -> PyResult<InputValue> {
    if let Ok(view) = obj.downcast::<PyNodeView>() {
        return Ok(InputValue::Node(view.borrow().handle));
    }
    if let Ok(dict) = obj.downcast::<PyDict>() {
        if let Some(input) = tagged_input_from_py(py, dict)? {
            return Ok(input);
        }
    }
    let neutral = py_to_neutral(py, obj)?;
    Ok(match neutral {
        Neutral::Null => InputValue::Null,
        other => InputValue::Value(other),
    })
}

fn py_to_input(py: Python<'_>, obj: &Bound<'_, PyAny>, collection: bool) -> PyResult<InputValue> {
    if let Ok(view) = obj.downcast::<PyNodeView>() {
        return Ok(InputValue::Node(view.borrow().handle));
    }
    if let Ok(dict) = obj.downcast::<PyDict>() {
        if let Some(input) = tagged_input_from_py(py, dict)? {
            return Ok(input);
        }
    }
    if collection {
        if let Ok(list) = obj.downcast::<PyList>() {
            let mut items = Vec::with_capacity(list.len());
            for item in list.iter() {
                items.push(py_to_input_element(py, &item)?);
            }
            return Ok(InputValue::Collection(items));
        }
        if let Ok(tuple) = obj.downcast::<PyTuple>() {
            let mut items = Vec::with_capacity(tuple.len());
            for item in tuple.iter() {
                items.push(py_to_input_element(py, &item)?);
            }
            return Ok(InputValue::Collection(items));
        }
    }
    let neutral = py_to_neutral(py, obj)?;
    Ok(match neutral {
        Neutral::Null => InputValue::Null,
        other => InputValue::Value(other),
    })
}

fn builtin_text_to_py(py: Python<'_>, builtin: &BuiltinType, text: &str) -> PyResult<Py<PyAny>> {
    match builtin {
        BuiltinType::Integer | BuiltinType::PositiveInteger | BuiltinType::NonNegativeInteger => {
            let int_type = py.import_bound("builtins")?.getattr("int")?;
            let obj = int_type.call1((text.to_owned(),))?;
            Ok(obj.unbind())
        }
        BuiltinType::Float => {
            let value: f64 = text
                .parse()
                .map_err(|_| PyValueError::new_err(format!("invalid float spelling {text:?}")))?;
            if !value.is_finite() {
                return Err(PyValueError::new_err(format!(
                    "float spelling {text:?} is not finite"
                )));
            }
            Ok(PyFloat::new_bound(py, value).into_any().unbind())
        }
        _ => Ok(PyString::new_bound(py, text).into_any().unbind()),
    }
}

fn graph_value_to_py(
    py: Python<'_>,
    state: &Arc<GraphState>,
    value: &GraphValue,
) -> PyResult<Py<PyAny>> {
    match value {
        GraphValue::Null => Ok(py.None()),
        GraphValue::Scalar(ScalarValue::Boolean(flag)) => Ok(flag.into_py(py)),
        GraphValue::Scalar(ScalarValue::Text { builtin, value }) => {
            builtin_text_to_py(py, builtin, value)
        }
        GraphValue::Raw(value) => neutral_to_py(py, value),
        GraphValue::Node(node) => {
            let view = Py::new(
                py,
                PyNodeView {
                    state: Arc::clone(state),
                    handle: *node,
                },
            )?;
            Ok(view.into_any())
        }
    }
}

fn slot_to_py(py: Python<'_>, slot: &Slot) -> PyResult<Py<PyAny>> {
    serde_to_py(py, slot)
}

fn get_result_to_py(
    py: Python<'_>,
    state: &Arc<GraphState>,
    result: &GetResult,
) -> PyResult<Py<PyAny>> {
    match result {
        GetResult::Node { node } => {
            let view = Py::new(
                py,
                PyNodeView {
                    state: Arc::clone(state),
                    handle: node.id,
                },
            )?;
            Ok(view.into_any())
        }
        GetResult::Slot { slot } => slot_to_py(py, slot),
        GetResult::Value { value } => graph_value_to_py(py, state, value),
        GetResult::NodeIds { nodes } => {
            let list = PyList::empty_bound(py);
            for node in nodes {
                let view = Py::new(
                    py,
                    PyNodeView {
                        state: Arc::clone(state),
                        handle: *node,
                    },
                )?;
                list.append(view)?;
            }
            Ok(list.into_any().unbind())
        }
        GetResult::Links { links } => serde_to_py(py, links),
        GetResult::Residue { tokens } => serde_to_py(py, tokens),
    }
}

fn path_collection(graph: &InstanceGraph, path: &str) -> Result<bool, KernelGraphError> {
    let parsed = GraphPath::parse(path)?;
    let lens = graph.compile_path(&parsed)?;
    if let Some((node, key, _)) = lens.owner() {
        if matches!(lens.kind, LensKind::Attribute { .. }) {
            let selector = AttributeSelector::key(key.model_id.clone(), key.attribute_id.clone());
            return Ok(graph.attribute_spec(node, &selector)?.collection);
        }
    }
    Ok(false)
}

#[pyclass(name = "NodeView", module = "lutaml._lutaml_native")]
struct PyNodeView {
    state: Arc<GraphState>,
    handle: NodeId,
}

impl PyNodeView {
    fn apply(&self, py: Python<'_>, operation: Operation) -> PyResult<OpResult> {
        self.state.apply(py, operation)
    }

    fn child_views(&self, py: Python<'_>) -> PyResult<Vec<Py<PyNodeView>>> {
        let children = self.state.with_graph(py, |graph| {
            graph.children_of(self.handle).map(|ids| ids.to_vec())
        })?;
        let mut views = Vec::with_capacity(children.len());
        for handle in children {
            views.push(Py::new(
                py,
                PyNodeView {
                    state: Arc::clone(&self.state),
                    handle,
                },
            )?);
        }
        Ok(views)
    }
}

#[pymethods]
impl PyNodeView {
    #[getter]
    fn handle(&self) -> u64 {
        self.handle.raw()
    }

    #[getter]
    fn node_id(&self) -> u64 {
        self.handle.raw()
    }

    #[getter]
    fn id(&self) -> u64 {
        self.handle.raw()
    }

    fn __repr__(&self) -> String {
        format!("<NodeView {}>", self.handle.raw())
    }

    fn __eq__(&self, other: &Bound<'_, PyAny>) -> bool {
        other
            .downcast::<PyNodeView>()
            .map(|view| view.borrow().handle == self.handle)
            .unwrap_or(false)
    }

    fn __hash__(&self) -> isize {
        self.handle.raw() as isize
    }

    #[getter]
    fn model_id(&self, py: Python<'_>) -> PyResult<String> {
        self.state.with_graph(py, |graph| {
            Ok(graph.require_node(self.handle)?.model_id.clone())
        })
    }

    #[getter]
    fn name(&self, py: Python<'_>) -> PyResult<Py<PyAny>> {
        let name = self.state.with_graph(py, |graph| {
            Ok(graph.require_node(self.handle)?.name.clone())
        })?;
        serde_to_py(py, &name)
    }

    #[getter]
    fn namespace_prefix(&self, py: Python<'_>) -> PyResult<Option<String>> {
        self.state.with_graph(py, |graph| {
            Ok(graph.require_node(self.handle)?.namespace_prefix.clone())
        })
    }

    fn node(&self, py: Python<'_>) -> PyResult<Py<PyAny>> {
        let node = self
            .state
            .with_graph(py, |graph| Ok(graph.require_node(self.handle)?.clone()))?;
        serde_to_py(py, &node)
    }

    fn attribute(&self, py: Python<'_>, selector: &Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
        let selector = selector_from_py(py, selector)?;
        let slot = self
            .state
            .with_graph(py, |graph| graph.get_attribute(self.handle, &selector))?;
        slot_to_py(py, &slot)
    }

    fn set_attribute(
        &self,
        py: Python<'_>,
        selector: &Bound<'_, PyAny>,
        value: &Bound<'_, PyAny>,
    ) -> PyResult<()> {
        let selector = selector_from_py(py, selector)?;
        let collection = self.state.with_graph(py, |graph| {
            Ok(graph.attribute_spec(self.handle, &selector)?.collection)
        })?;
        let value = py_to_input(py, value, collection)?;
        self.apply(
            py,
            Operation::Set {
                address: Address::attribute(self.handle, selector),
                value,
            },
        )?;
        Ok(())
    }

    fn remove_attribute(&self, py: Python<'_>, selector: &Bound<'_, PyAny>) -> PyResult<()> {
        let selector = selector_from_py(py, selector)?;
        self.apply(
            py,
            Operation::Remove {
                address: Address::attribute(self.handle, selector),
            },
        )?;
        Ok(())
    }

    fn clear_attribute(&self, py: Python<'_>, selector: &Bound<'_, PyAny>) -> PyResult<()> {
        let selector = selector_from_py(py, selector)?;
        self.apply(
            py,
            Operation::Clear {
                address: Address::attribute(self.handle, selector),
            },
        )?;
        Ok(())
    }

    #[pyo3(signature = (selector, value, index = None))]
    fn insert(
        &self,
        py: Python<'_>,
        selector: &Bound<'_, PyAny>,
        value: &Bound<'_, PyAny>,
        index: Option<usize>,
    ) -> PyResult<()> {
        let selector = selector_from_py(py, selector)?;
        let value = py_to_input_element(py, value)?;
        self.apply(
            py,
            Operation::Insert {
                address: Address::attribute(self.handle, selector),
                index,
                value,
            },
        )?;
        Ok(())
    }

    fn get_entry(
        &self,
        py: Python<'_>,
        selector: &Bound<'_, PyAny>,
        index: usize,
    ) -> PyResult<Py<PyAny>> {
        let selector = selector_from_py(py, selector)?;
        let value = self
            .state
            .with_graph(py, |graph| graph.get_entry(self.handle, &selector, index))?;
        graph_value_to_py(py, &self.state, &value)
    }

    fn set_entry(
        &self,
        py: Python<'_>,
        selector: &Bound<'_, PyAny>,
        index: usize,
        value: &Bound<'_, PyAny>,
    ) -> PyResult<()> {
        let selector = selector_from_py(py, selector)?;
        let value = py_to_input_element(py, value)?;
        self.apply(
            py,
            Operation::Set {
                address: Address::entry(self.handle, selector, index),
                value,
            },
        )?;
        Ok(())
    }

    fn remove_entry(
        &self,
        py: Python<'_>,
        selector: &Bound<'_, PyAny>,
        index: usize,
    ) -> PyResult<()> {
        let selector = selector_from_py(py, selector)?;
        self.apply(
            py,
            Operation::Remove {
                address: Address::entry(self.handle, selector, index),
            },
        )?;
        Ok(())
    }

    fn move_entry(
        &self,
        py: Python<'_>,
        selector: &Bound<'_, PyAny>,
        from: usize,
        to: usize,
    ) -> PyResult<()> {
        let selector = selector_from_py(py, selector)?;
        self.apply(
            py,
            Operation::Move {
                address: Address::attribute(self.handle, selector),
                from,
                to,
            },
        )?;
        Ok(())
    }

    fn children(&self, py: Python<'_>) -> PyResult<Vec<Py<PyNodeView>>> {
        self.child_views(py)
    }

    #[pyo3(signature = (to, label = None))]
    fn link(
        &self,
        py: Python<'_>,
        to: &Bound<'_, PyAny>,
        label: Option<&Bound<'_, PyAny>>,
    ) -> PyResult<()> {
        let to = node_id_from_py(to)?;
        let label = match label {
            Some(label) if !label.is_none() => qualified_name_from_py(py, label)?,
            _ => None,
        };
        self.apply(
            py,
            Operation::Link {
                from: self.handle,
                to,
                label,
            },
        )?;
        Ok(())
    }

    #[pyo3(signature = (to, label = None))]
    fn unlink(
        &self,
        py: Python<'_>,
        to: &Bound<'_, PyAny>,
        label: Option<&Bound<'_, PyAny>>,
    ) -> PyResult<()> {
        let to = node_id_from_py(to)?;
        let label = match label {
            Some(label) if !label.is_none() => qualified_name_from_py(py, label)?,
            _ => None,
        };
        self.apply(
            py,
            Operation::Unlink {
                from: self.handle,
                to,
                label,
            },
        )?;
        Ok(())
    }

    fn links(&self, py: Python<'_>) -> PyResult<Py<PyAny>> {
        let links = self
            .state
            .with_graph(py, |graph| graph.links_of(self.handle))?;
        serde_to_py(py, &links)
    }

    fn residue(&self, py: Python<'_>) -> PyResult<Py<PyAny>> {
        let residue = self
            .state
            .with_graph(py, |graph| Ok(graph.residue_of(self.handle)?.to_vec()))?;
        serde_to_py(py, &residue)
    }

    fn compile_path(&self, py: Python<'_>, path: &str) -> PyResult<Py<PyAny>> {
        let lens = self.state.with_graph(py, |graph| {
            let parsed = GraphPath::parse(path)?;
            graph.compile_path_from(self.handle, &parsed)
        })?;
        neutral_to_py(py, &lens.to_neutral())
    }
}

#[pyclass(name = "Graph", module = "lutaml._lutaml_native")]
struct PyGraph {
    state: Arc<GraphState>,
}

#[pymethods]
impl PyGraph {
    #[new]
    fn new(py: Python<'_>, schema: &Bound<'_, PyAny>) -> PyResult<Self> {
        Self::from_schema(py, schema)
    }

    #[staticmethod]
    fn from_schema(py: Python<'_>, schema: &Bound<'_, PyAny>) -> PyResult<Self> {
        let json = neutral_json_from_py(py, schema)?;
        let graph =
            InstanceGraph::from_schema_json(&json).map_err(|error| graph_error(py, &error))?;
        Ok(Self {
            state: GraphState::new(graph),
        })
    }

    #[staticmethod]
    fn from_snapshot(py: Python<'_>, snapshot: &Bound<'_, PyAny>) -> PyResult<Self> {
        let json = neutral_json_from_py(py, snapshot)?;
        let graph = InstanceGraph::from_json(&json).map_err(|error| graph_error(py, &error))?;
        Ok(Self {
            state: GraphState::new(graph),
        })
    }

    fn schema_json(&self, py: Python<'_>) -> PyResult<String> {
        self.state.with_graph(py, |graph| graph.schema_json())
    }

    fn schema(&self, py: Python<'_>) -> PyResult<Py<PyAny>> {
        let json = self.schema_json(py)?;
        json_text_to_py(py, &json)
    }

    fn snapshot_json(&self, py: Python<'_>) -> PyResult<String> {
        self.state.with_graph(py, |graph| graph.to_json())
    }

    fn revision(&self, py: Python<'_>) -> PyResult<u64> {
        self.state.with_graph(py, |graph| Ok(graph.revision()))
    }

    fn root(&self, py: Python<'_>) -> PyResult<Option<Py<PyNodeView>>> {
        let root = self.state.with_graph(py, |graph| Ok(graph.root()))?;
        match root {
            Some(handle) => Ok(Some(Py::new(
                py,
                PyNodeView {
                    state: Arc::clone(&self.state),
                    handle,
                },
            )?)),
            None => Ok(None),
        }
    }

    fn node_ids(&self, py: Python<'_>) -> PyResult<Vec<u64>> {
        self.state.with_graph(py, |graph| {
            Ok(graph.nodes().keys().map(|node| node.raw()).collect())
        })
    }

    fn node(&self, py: Python<'_>, node: &Bound<'_, PyAny>) -> PyResult<Py<PyNodeView>> {
        let handle = node_id_from_py(node)?;
        self.state.with_graph(py, |graph| {
            graph.require_node(handle)?;
            Ok(())
        })?;
        Py::new(
            py,
            PyNodeView {
                state: Arc::clone(&self.state),
                handle,
            },
        )
    }

    fn nodes(&self, py: Python<'_>) -> PyResult<Vec<Py<PyNodeView>>> {
        let ids = self.node_ids(py)?;
        let mut views = Vec::with_capacity(ids.len());
        for raw in ids {
            views.push(Py::new(
                py,
                PyNodeView {
                    state: Arc::clone(&self.state),
                    handle: NodeId::new(raw),
                },
            )?);
        }
        Ok(views)
    }

    fn execute_json(&self, request_json: &str) -> PyResult<String> {
        let mut graph = self.state.lock()?;
        Ok(graph.execute_json(request_json))
    }

    fn apply(&self, py: Python<'_>, operation: &Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
        let json = neutral_json_from_py(py, operation)?;
        let operation: Operation = serde_json::from_str(&json)
            .map_err(|error| PyValueError::new_err(format!("invalid operation: {error}")))?;
        let result = self.state.apply(py, operation)?;
        serde_to_py(py, &result)
    }

    #[allow(clippy::too_many_arguments)]
    #[pyo3(signature = (model_id, name = None, namespace_prefix = None, parent = None, attribute = None, index = None))]
    fn create(
        &self,
        py: Python<'_>,
        model_id: &str,
        name: Option<&Bound<'_, PyAny>>,
        namespace_prefix: Option<&str>,
        parent: Option<&Bound<'_, PyAny>>,
        attribute: Option<&Bound<'_, PyAny>>,
        index: Option<usize>,
    ) -> PyResult<Py<PyNodeView>> {
        let name = match name {
            Some(name) => qualified_name_from_py(py, name)?,
            None => None,
        };
        let parent = match parent {
            Some(parent) if !parent.is_none() => Some(node_id_from_py(parent)?),
            _ => None,
        };
        let attribute = match attribute {
            Some(attribute) if !attribute.is_none() => Some(selector_from_py(py, attribute)?),
            _ => None,
        };
        let result = self.state.apply(
            py,
            Operation::Create {
                model_id: model_id.to_owned(),
                name,
                namespace_prefix: namespace_prefix.map(str::to_owned),
                parent,
                attribute,
                index,
            },
        )?;
        match result {
            OpResult::Created { node } => Py::new(
                py,
                PyNodeView {
                    state: Arc::clone(&self.state),
                    handle: node,
                },
            ),
            other => Err(PyRuntimeError::new_err(format!(
                "unexpected create result: {other:?}"
            ))),
        }
    }

    fn get_attribute(
        &self,
        py: Python<'_>,
        node: &Bound<'_, PyAny>,
        selector: &Bound<'_, PyAny>,
    ) -> PyResult<Py<PyAny>> {
        let node = node_id_from_py(node)?;
        let selector = selector_from_py(py, selector)?;
        let slot = self
            .state
            .with_graph(py, |graph| graph.get_attribute(node, &selector))?;
        slot_to_py(py, &slot)
    }

    fn set_attribute(
        &self,
        py: Python<'_>,
        node: &Bound<'_, PyAny>,
        selector: &Bound<'_, PyAny>,
        value: &Bound<'_, PyAny>,
    ) -> PyResult<()> {
        let node = node_id_from_py(node)?;
        let selector = selector_from_py(py, selector)?;
        let collection = self.state.with_graph(py, |graph| {
            Ok(graph.attribute_spec(node, &selector)?.collection)
        })?;
        let value = py_to_input(py, value, collection)?;
        self.state.apply(
            py,
            Operation::Set {
                address: Address::attribute(node, selector),
                value,
            },
        )?;
        Ok(())
    }

    fn remove_attribute(
        &self,
        py: Python<'_>,
        node: &Bound<'_, PyAny>,
        selector: &Bound<'_, PyAny>,
    ) -> PyResult<()> {
        let node = node_id_from_py(node)?;
        let selector = selector_from_py(py, selector)?;
        self.state.apply(
            py,
            Operation::Remove {
                address: Address::attribute(node, selector),
            },
        )?;
        Ok(())
    }

    fn clear_attribute(
        &self,
        py: Python<'_>,
        node: &Bound<'_, PyAny>,
        selector: &Bound<'_, PyAny>,
    ) -> PyResult<()> {
        let node = node_id_from_py(node)?;
        let selector = selector_from_py(py, selector)?;
        self.state.apply(
            py,
            Operation::Clear {
                address: Address::attribute(node, selector),
            },
        )?;
        Ok(())
    }

    #[pyo3(signature = (node, selector, value, index = None))]
    fn insert(
        &self,
        py: Python<'_>,
        node: &Bound<'_, PyAny>,
        selector: &Bound<'_, PyAny>,
        value: &Bound<'_, PyAny>,
        index: Option<usize>,
    ) -> PyResult<()> {
        let node = node_id_from_py(node)?;
        let selector = selector_from_py(py, selector)?;
        let value = py_to_input_element(py, value)?;
        self.state.apply(
            py,
            Operation::Insert {
                address: Address::attribute(node, selector),
                index,
                value,
            },
        )?;
        Ok(())
    }

    fn get_entry(
        &self,
        py: Python<'_>,
        node: &Bound<'_, PyAny>,
        selector: &Bound<'_, PyAny>,
        index: usize,
    ) -> PyResult<Py<PyAny>> {
        let node = node_id_from_py(node)?;
        let selector = selector_from_py(py, selector)?;
        let value = self
            .state
            .with_graph(py, |graph| graph.get_entry(node, &selector, index))?;
        graph_value_to_py(py, &self.state, &value)
    }

    fn set_entry(
        &self,
        py: Python<'_>,
        node: &Bound<'_, PyAny>,
        selector: &Bound<'_, PyAny>,
        index: usize,
        value: &Bound<'_, PyAny>,
    ) -> PyResult<()> {
        let node = node_id_from_py(node)?;
        let selector = selector_from_py(py, selector)?;
        let value = py_to_input_element(py, value)?;
        self.state.apply(
            py,
            Operation::Set {
                address: Address::entry(node, selector, index),
                value,
            },
        )?;
        Ok(())
    }

    fn remove_entry(
        &self,
        py: Python<'_>,
        node: &Bound<'_, PyAny>,
        selector: &Bound<'_, PyAny>,
        index: usize,
    ) -> PyResult<()> {
        let node = node_id_from_py(node)?;
        let selector = selector_from_py(py, selector)?;
        self.state.apply(
            py,
            Operation::Remove {
                address: Address::entry(node, selector, index),
            },
        )?;
        Ok(())
    }

    fn move_entry(
        &self,
        py: Python<'_>,
        node: &Bound<'_, PyAny>,
        selector: &Bound<'_, PyAny>,
        from: usize,
        to: usize,
    ) -> PyResult<()> {
        let node = node_id_from_py(node)?;
        let selector = selector_from_py(py, selector)?;
        self.state.apply(
            py,
            Operation::Move {
                address: Address::attribute(node, selector),
                from,
                to,
            },
        )?;
        Ok(())
    }

    #[pyo3(signature = (parent, child, index = None))]
    fn attach_child(
        &self,
        py: Python<'_>,
        parent: &Bound<'_, PyAny>,
        child: &Bound<'_, PyAny>,
        index: Option<usize>,
    ) -> PyResult<()> {
        let parent = node_id_from_py(parent)?;
        let child = node_id_from_py(child)?;
        self.state.apply(
            py,
            Operation::Insert {
                address: Address::Children { node: parent },
                index,
                value: InputValue::Node(child),
            },
        )?;
        Ok(())
    }

    fn remove_child(
        &self,
        py: Python<'_>,
        parent: &Bound<'_, PyAny>,
        index: usize,
    ) -> PyResult<()> {
        let parent = node_id_from_py(parent)?;
        self.state.apply(
            py,
            Operation::Remove {
                address: Address::Child {
                    node: parent,
                    index,
                },
            },
        )?;
        Ok(())
    }

    fn move_child(
        &self,
        py: Python<'_>,
        parent: &Bound<'_, PyAny>,
        from: usize,
        to: usize,
    ) -> PyResult<()> {
        let parent = node_id_from_py(parent)?;
        self.state.apply(
            py,
            Operation::Move {
                address: Address::Children { node: parent },
                from,
                to,
            },
        )?;
        Ok(())
    }

    fn clear_children(&self, py: Python<'_>, node: &Bound<'_, PyAny>) -> PyResult<()> {
        let node = node_id_from_py(node)?;
        self.state.apply(
            py,
            Operation::Clear {
                address: Address::Children { node },
            },
        )?;
        Ok(())
    }

    fn children(&self, py: Python<'_>, node: &Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
        let node = node_id_from_py(node)?;
        let result = self
            .state
            .with_graph(py, |graph| graph.children_of(node).map(|ids| ids.to_vec()))?;
        let list = PyList::empty_bound(py);
        for handle in result {
            let view = Py::new(
                py,
                PyNodeView {
                    state: Arc::clone(&self.state),
                    handle,
                },
            )?;
            list.append(view)?;
        }
        Ok(list.into_any().unbind())
    }

    #[pyo3(signature = (from, to, label = None))]
    fn link(
        &self,
        py: Python<'_>,
        from: &Bound<'_, PyAny>,
        to: &Bound<'_, PyAny>,
        label: Option<&Bound<'_, PyAny>>,
    ) -> PyResult<()> {
        let from = node_id_from_py(from)?;
        let to = node_id_from_py(to)?;
        let label = match label {
            Some(label) if !label.is_none() => qualified_name_from_py(py, label)?,
            _ => None,
        };
        self.state.apply(py, Operation::Link { from, to, label })?;
        Ok(())
    }

    #[pyo3(signature = (from, to, label = None))]
    fn unlink(
        &self,
        py: Python<'_>,
        from: &Bound<'_, PyAny>,
        to: &Bound<'_, PyAny>,
        label: Option<&Bound<'_, PyAny>>,
    ) -> PyResult<()> {
        let from = node_id_from_py(from)?;
        let to = node_id_from_py(to)?;
        let label = match label {
            Some(label) if !label.is_none() => qualified_name_from_py(py, label)?,
            _ => None,
        };
        self.state
            .apply(py, Operation::Unlink { from, to, label })?;
        Ok(())
    }

    fn links(&self, py: Python<'_>, node: &Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
        let node = node_id_from_py(node)?;
        let links = self.state.with_graph(py, |graph| graph.links_of(node))?;
        serde_to_py(py, &links)
    }

    fn clear_links(&self, py: Python<'_>, node: &Bound<'_, PyAny>) -> PyResult<()> {
        let node = node_id_from_py(node)?;
        self.state.apply(
            py,
            Operation::Clear {
                address: Address::Links { node },
            },
        )?;
        Ok(())
    }

    fn add_residue(
        &self,
        py: Python<'_>,
        node: &Bound<'_, PyAny>,
        token: &Bound<'_, PyAny>,
    ) -> PyResult<()> {
        let node = node_id_from_py(node)?;
        let token = residue_token_from_py(py, token)?;
        self.state
            .apply(py, Operation::AddResidue { node, token })?;
        Ok(())
    }

    fn residue(&self, py: Python<'_>, node: &Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
        let node = node_id_from_py(node)?;
        let residue = self
            .state
            .with_graph(py, |graph| Ok(graph.residue_of(node)?.to_vec()))?;
        serde_to_py(py, &residue)
    }

    fn clear_residue(&self, py: Python<'_>, node: &Bound<'_, PyAny>) -> PyResult<()> {
        let node = node_id_from_py(node)?;
        self.state.apply(
            py,
            Operation::Clear {
                address: Address::Residue { node },
            },
        )?;
        Ok(())
    }

    fn clear_node(&self, py: Python<'_>, node: &Bound<'_, PyAny>) -> PyResult<()> {
        let node = node_id_from_py(node)?;
        self.state.apply(
            py,
            Operation::Clear {
                address: Address::Node { node },
            },
        )?;
        Ok(())
    }

    fn remove_node(&self, py: Python<'_>, node: &Bound<'_, PyAny>) -> PyResult<()> {
        let node = node_id_from_py(node)?;
        self.state.apply(
            py,
            Operation::Remove {
                address: Address::Node { node },
            },
        )?;
        Ok(())
    }

    fn set_root(&self, py: Python<'_>, node: &Bound<'_, PyAny>) -> PyResult<()> {
        let node = node_id_from_py(node)?;
        let mut graph = self.state.lock()?;
        graph
            .set_root(node)
            .map_err(|error| graph_error(py, &error))?;
        Ok(())
    }

    fn compile_path(&self, py: Python<'_>, path: &str) -> PyResult<Py<PyAny>> {
        let lens = self.state.with_graph(py, |graph| {
            let parsed = GraphPath::parse(path)?;
            graph.compile_path(&parsed)
        })?;
        neutral_to_py(py, &lens.to_neutral())
    }

    fn get_path(&self, py: Python<'_>, path: &str) -> PyResult<Py<PyAny>> {
        let result = self.state.apply(
            py,
            Operation::Get {
                address: Address::path(path),
            },
        )?;
        match result {
            OpResult::Got { result } => get_result_to_py(py, &self.state, &result),
            other => Err(PyRuntimeError::new_err(format!(
                "unexpected get result: {other:?}"
            ))),
        }
    }

    fn set_path(&self, py: Python<'_>, path: &str, value: &Bound<'_, PyAny>) -> PyResult<()> {
        let collection = self
            .state
            .with_graph(py, |graph| path_collection(graph, path))?;
        let value = py_to_input(py, value, collection)?;
        self.state.apply(
            py,
            Operation::Set {
                address: Address::path(path),
                value,
            },
        )?;
        Ok(())
    }

    #[pyo3(signature = (path, value, index = None))]
    fn insert_path(
        &self,
        py: Python<'_>,
        path: &str,
        value: &Bound<'_, PyAny>,
        index: Option<usize>,
    ) -> PyResult<()> {
        let value = py_to_input_element(py, value)?;
        self.state.apply(
            py,
            Operation::Insert {
                address: Address::path(path),
                index,
                value,
            },
        )?;
        Ok(())
    }

    fn remove_path(&self, py: Python<'_>, path: &str) -> PyResult<()> {
        self.state.apply(
            py,
            Operation::Remove {
                address: Address::path(path),
            },
        )?;
        Ok(())
    }

    fn move_path(&self, py: Python<'_>, path: &str, from: usize, to: usize) -> PyResult<()> {
        self.state.apply(
            py,
            Operation::Move {
                address: Address::path(path),
                from,
                to,
            },
        )?;
        Ok(())
    }

    fn clear_path(&self, py: Python<'_>, path: &str) -> PyResult<()> {
        self.state.apply(
            py,
            Operation::Clear {
                address: Address::path(path),
            },
        )?;
        Ok(())
    }

    fn dirty(&self, py: Python<'_>) -> PyResult<Py<PyAny>> {
        let value = self.state.with_graph(py, |graph| graph.dirty_value())?;
        neutral_to_py(py, &value)
    }

    fn mutation_log(&self, py: Python<'_>) -> PyResult<Py<PyAny>> {
        let value = self
            .state
            .with_graph(py, |graph| graph.mutation_log_value())?;
        neutral_to_py(py, &value)
    }

    fn clear_dirty(&self) -> PyResult<()> {
        let mut graph = self.state.lock()?;
        graph.clear_dirty();
        Ok(())
    }
}

/// Convert a Python value to its neutral value map (validating and
/// canonicalizing numbers the way the kernel's ordered neutral value does).
#[pyfunction]
fn to_neutral(py: Python<'_>, value: &Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
    let neutral = py_to_neutral(py, value)?;
    neutral_to_py(py, &neutral)
}

/// Convert a neutral value map back to native Python values.
#[pyfunction]
fn from_neutral(py: Python<'_>, value: &Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
    let neutral = py_to_neutral(py, value)?;
    neutral_to_py(py, &neutral)
}

pub(crate) fn register(module: &Bound<'_, PyModule>) -> PyResult<()> {
    module.add_class::<PyGraph>()?;
    module.add_class::<PyNodeView>()?;
    module.add_function(wrap_pyfunction!(to_neutral, module)?)?;
    module.add_function(wrap_pyfunction!(from_neutral, module)?)?;
    Ok(())
}
