//! Graph value terms: cast scalar results, raw neutral values, node handles,
//! and operation input values.

use super::error::{ErrorCode, GraphError};
use super::model::NodeId;
use crate::contracts::BuiltinType;
use crate::executor::ScalarValue;
use crate::value::Value;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// A value stored in a graph slot or collection entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GraphValue {
    Null,
    Scalar(ScalarValue),
    /// A raw neutral value preserved verbatim (builtin `hash`, `Any`, or a
    /// residue-shaped payload).
    Raw(Value),
    Node(NodeId),
}

impl GraphValue {
    pub fn null() -> Self {
        Self::Null
    }

    pub fn scalar(value: ScalarValue) -> Self {
        Self::Scalar(value)
    }

    pub fn raw(value: Value) -> Self {
        Self::Raw(value)
    }

    pub fn node(id: NodeId) -> Self {
        Self::Node(id)
    }

    pub fn is_null(&self) -> bool {
        matches!(self, Self::Null)
    }

    pub fn as_scalar(&self) -> Option<&ScalarValue> {
        match self {
            Self::Scalar(value) => Some(value),
            _ => None,
        }
    }

    pub fn as_node(&self) -> Option<NodeId> {
        match self {
            Self::Node(id) => Some(*id),
            _ => None,
        }
    }

    pub fn as_raw(&self) -> Option<&Value> {
        match self {
            Self::Raw(value) => Some(value),
            _ => None,
        }
    }

    /// Recover a neutral JSON value for this scalar/raw term. `Null` becomes
    /// JSON null; scalar text becomes its lexical string, booleans a boolean;
    /// node handles have no neutral form.
    pub fn to_neutral(&self) -> Option<Value> {
        match self {
            Self::Null => Some(Value::Null),
            Self::Raw(value) => Some(value.clone()),
            Self::Scalar(ScalarValue::Boolean(flag)) => Some(Value::Bool(*flag)),
            Self::Scalar(ScalarValue::Text { value, .. }) => Some(Value::string(value.clone())),
            Self::Node(_) => None,
        }
    }
}

impl From<ScalarValue> for GraphValue {
    fn from(value: ScalarValue) -> Self {
        Self::Scalar(value)
    }
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum GraphValueWire {
    Null,
    Boolean { value: bool },
    Text { builtin: BuiltinType, value: String },
    Raw { value: Value },
    Node { node: NodeId },
}

impl Serialize for GraphValue {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        match self {
            Self::Null => {
                let mut map = serializer.serialize_map(Some(1))?;
                map.serialize_entry("kind", "null")?;
                map.end()
            }
            Self::Scalar(ScalarValue::Boolean(flag)) => {
                let mut map = serializer.serialize_map(Some(2))?;
                map.serialize_entry("kind", "boolean")?;
                map.serialize_entry("value", flag)?;
                map.end()
            }
            Self::Scalar(ScalarValue::Text { builtin, value }) => {
                let mut map = serializer.serialize_map(Some(3))?;
                map.serialize_entry("kind", "text")?;
                map.serialize_entry("builtin", builtin)?;
                map.serialize_entry("value", value)?;
                map.end()
            }
            Self::Raw(value) => {
                let mut map = serializer.serialize_map(Some(2))?;
                map.serialize_entry("kind", "raw")?;
                map.serialize_entry("value", value)?;
                map.end()
            }
            Self::Node(node) => {
                let mut map = serializer.serialize_map(Some(2))?;
                map.serialize_entry("kind", "node")?;
                map.serialize_entry("node", node)?;
                map.end()
            }
        }
    }
}

impl<'de> Deserialize<'de> for GraphValue {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(match GraphValueWire::deserialize(deserializer)? {
            GraphValueWire::Null => Self::Null,
            GraphValueWire::Boolean { value } => Self::Scalar(ScalarValue::Boolean(value)),
            GraphValueWire::Text { builtin, value } => {
                Self::Scalar(ScalarValue::Text { builtin, value })
            }
            GraphValueWire::Raw { value } => Self::Raw(value),
            GraphValueWire::Node { node } => Self::Node(node),
        })
    }
}

/// Operation input value: neutral JSON cast through the slot's declared type,
/// a node handle, an explicit null, or a collection of inputs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InputValue {
    Null,
    Value(Value),
    Node(NodeId),
    Collection(Vec<InputValue>),
}

impl InputValue {
    pub fn null() -> Self {
        Self::Null
    }

    pub fn json(value: Value) -> Self {
        match value {
            Value::Null => Self::Null,
            other => Self::Value(other),
        }
    }

    pub fn text(value: impl Into<String>) -> Self {
        Self::Value(Value::string(value))
    }

    pub fn node(node: NodeId) -> Self {
        Self::Node(node)
    }

    pub fn collection(items: Vec<InputValue>) -> Self {
        Self::Collection(items)
    }

    /// Encode a neutral document value from a host binding: `null` becomes
    /// [`InputValue::Null`], arrays become a collection when `collection` is
    /// true (and a neutral array otherwise), and everything else is carried
    /// as a neutral [`Value`] for the kernel to cast.
    pub fn from_neutral(value: Value, collection: bool) -> Self {
        match value {
            Value::Null => Self::Null,
            Value::Array(items) if collection => Self::Collection(
                items
                    .into_iter()
                    .map(|item| Self::from_neutral(item, false))
                    .collect(),
            ),
            other => Self::Value(other),
        }
    }
}

impl From<Value> for InputValue {
    fn from(value: Value) -> Self {
        Self::json(value)
    }
}

impl From<&str> for InputValue {
    fn from(value: &str) -> Self {
        Self::text(value)
    }
}

impl From<String> for InputValue {
    fn from(value: String) -> Self {
        Self::text(value)
    }
}

impl From<bool> for InputValue {
    fn from(value: bool) -> Self {
        Self::Value(Value::Bool(value))
    }
}

impl From<i64> for InputValue {
    fn from(value: i64) -> Self {
        Self::Value(Value::number(value.to_string()))
    }
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum InputValueWire {
    Null,
    Value { value: Value },
    Node { node: NodeId },
    Collection { items: Vec<InputValue> },
}

impl Serialize for InputValue {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        match self {
            Self::Null => {
                let mut map = serializer.serialize_map(Some(1))?;
                map.serialize_entry("kind", "null")?;
                map.end()
            }
            Self::Value(value) => {
                let mut map = serializer.serialize_map(Some(2))?;
                map.serialize_entry("kind", "value")?;
                map.serialize_entry("value", value)?;
                map.end()
            }
            Self::Node(node) => {
                let mut map = serializer.serialize_map(Some(2))?;
                map.serialize_entry("kind", "node")?;
                map.serialize_entry("node", node)?;
                map.end()
            }
            Self::Collection(items) => {
                let mut map = serializer.serialize_map(Some(2))?;
                map.serialize_entry("kind", "collection")?;
                map.serialize_entry("items", items)?;
                map.end()
            }
        }
    }
}

impl<'de> Deserialize<'de> for InputValue {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(match InputValueWire::deserialize(deserializer)? {
            InputValueWire::Null => Self::Null,
            InputValueWire::Value { value } => Self::Value(value),
            InputValueWire::Node { node } => Self::Node(node),
            InputValueWire::Collection { items } => Self::Collection(items),
        })
    }
}

/// Convert a neutral [`Value`] into a `GraphValue` without casting (used for
/// dynamic `Any`/raw contexts and diagnostics).
pub fn raw_value(value: Value) -> Result<GraphValue, GraphError> {
    match value {
        Value::Null => Ok(GraphValue::Null),
        other => Ok(GraphValue::Raw(other)),
    }
}

/// Map a hydrated executor value produced by `cast_builtin` into a graph
/// value. Arrays and model references are not valid scalar cast results.
pub fn graph_value_from_hydrated(
    value: crate::executor::HydratedValue,
) -> Result<GraphValue, GraphError> {
    match value {
        crate::executor::HydratedValue::Null => Ok(GraphValue::Null),
        crate::executor::HydratedValue::Scalar(scalar) => Ok(GraphValue::Scalar(scalar)),
        crate::executor::HydratedValue::Raw(value) => Ok(GraphValue::Raw(value)),
        crate::executor::HydratedValue::Array(_) => Err(GraphError::new(
            ErrorCode::CastFailed,
            "a scalar cast returned a collection value",
        )),
        crate::executor::HydratedValue::Model(_) => Err(GraphError::new(
            ErrorCode::CastFailed,
            "a scalar cast returned a model reference",
        )),
    }
}
