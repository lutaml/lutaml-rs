//! Deterministic error codes returned by every graph operation.

use super::model::NodeId;
use serde::{Deserialize, Serialize};
use std::fmt;

/// Stable machine-readable error codes. Bindings compare on these codes rather
/// than on message text.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    UnknownModel,
    UnknownNode,
    UnknownAttribute,
    AmbiguousAttribute,
    TypeMismatch,
    CastFailed,
    NotACollection,
    CollectionRequired,
    IndexOutOfBounds,
    CyclicReference,
    LinkNotFound,
    InvalidPath,
    InvalidOperation,
    RequiredAttribute,
    InvalidWire,
    UnsupportedVersion,
    DuplicateModel,
    DuplicateAttribute,
}

impl ErrorCode {
    /// The stable wire spelling of this code.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::UnknownModel => "unknown_model",
            Self::UnknownNode => "unknown_node",
            Self::UnknownAttribute => "unknown_attribute",
            Self::AmbiguousAttribute => "ambiguous_attribute",
            Self::TypeMismatch => "type_mismatch",
            Self::CastFailed => "cast_failed",
            Self::NotACollection => "not_a_collection",
            Self::CollectionRequired => "collection_required",
            Self::IndexOutOfBounds => "index_out_of_bounds",
            Self::CyclicReference => "cyclic_reference",
            Self::LinkNotFound => "link_not_found",
            Self::InvalidPath => "invalid_path",
            Self::InvalidOperation => "invalid_operation",
            Self::RequiredAttribute => "required_attribute",
            Self::InvalidWire => "invalid_wire",
            Self::UnsupportedVersion => "unsupported_version",
            Self::DuplicateModel => "duplicate_model",
            Self::DuplicateAttribute => "duplicate_attribute",
        }
    }
}

impl fmt::Display for ErrorCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A graph operation failure. `code` is stable; `message` is diagnostic.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GraphError {
    pub code: ErrorCode,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node: Option<NodeId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attribute: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
}

impl GraphError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            node: None,
            attribute: None,
            path: None,
        }
    }

    pub fn with_node(mut self, node: NodeId) -> Self {
        self.node = Some(node);
        self
    }

    pub fn with_attribute(mut self, attribute: impl Into<String>) -> Self {
        self.attribute = Some(attribute.into());
        self
    }

    pub fn with_path(mut self, path: impl Into<String>) -> Self {
        self.path = Some(path.into());
        self
    }
}

impl fmt::Display for GraphError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)?;
        if let Some(node) = self.node {
            write!(f, " (node {node})")?;
        }
        if let Some(attribute) = &self.attribute {
            write!(f, " (attribute {attribute})")?;
        }
        if let Some(path) = &self.path {
            write!(f, " (path {path})")?;
        }
        Ok(())
    }
}

impl std::error::Error for GraphError {}
