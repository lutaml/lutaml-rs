//! Dotted attribute/index paths with escaped segments, compiled to lenses.

use super::error::{ErrorCode, GraphError};
use super::model::{AttributeKey, NodeId, QualifiedName};
use crate::value::Value;
use std::fmt;
use std::str::FromStr;

/// One path segment: an attribute name/id or a collection index.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum PathStep {
    Attribute(String),
    Index(usize),
}

/// A parsed path. Syntax:
///
/// - segments are separated by `.`;
/// - `items[0]` and `items.0` both select collection index 0 (a segment made
///   only of digits, or `[digits]`, is an index);
/// - `\` escapes the next character (`.`, `[`, `]`, `\`, or anything else),
///   making the whole segment a literal attribute name even when numeric
///   (`\0` is attribute `"0"`, `a\.b` is attribute `"a.b"`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct GraphPath {
    raw: String,
    steps: Vec<PathStep>,
}

impl GraphPath {
    pub fn root() -> Self {
        Self {
            raw: String::new(),
            steps: Vec::new(),
        }
    }

    pub fn parse(raw: &str) -> Result<Self, GraphError> {
        if raw.is_empty() {
            return Ok(Self::root());
        }
        let chars: Vec<char> = raw.chars().collect();
        let mut steps = Vec::new();
        let mut i = 0;
        while i < chars.len() {
            if chars[i] == '.' {
                return Err(invalid_path(raw, "empty path segment"));
            }
            let mut name = String::new();
            let mut escaped = false;
            let mut index = None;
            let mut saw_bracket = false;
            while i < chars.len() {
                match chars[i] {
                    '\\' => {
                        if saw_bracket {
                            return Err(invalid_path(raw, "escape after collection index"));
                        }
                        i += 1;
                        if i >= chars.len() {
                            return Err(invalid_path(raw, "trailing escape"));
                        }
                        name.push(chars[i]);
                        escaped = true;
                        i += 1;
                    }
                    '.' => {
                        i += 1;
                        if i == chars.len() {
                            return Err(invalid_path(raw, "trailing separator"));
                        }
                        break;
                    }
                    '[' => {
                        if saw_bracket {
                            return Err(invalid_path(raw, "duplicate collection index"));
                        }
                        i += 1;
                        let start = i;
                        while i < chars.len() && chars[i].is_ascii_digit() {
                            i += 1;
                        }
                        if i == start {
                            return Err(invalid_path(raw, "collection index requires digits"));
                        }
                        if i >= chars.len() || chars[i] != ']' {
                            return Err(invalid_path(raw, "unterminated collection index"));
                        }
                        let digits: String = chars[start..i].iter().collect();
                        let parsed = digits
                            .parse::<usize>()
                            .map_err(|_| invalid_path(raw, "collection index out of range"))?;
                        index = Some(parsed);
                        saw_bracket = true;
                        i += 1;
                    }
                    ']' => return Err(invalid_path(raw, "unexpected ']'")),
                    c => {
                        if saw_bracket {
                            return Err(invalid_path(
                                raw,
                                "unexpected character after collection index",
                            ));
                        }
                        name.push(c);
                        i += 1;
                    }
                }
            }
            if name.is_empty() && index.is_none() {
                return Err(invalid_path(raw, "empty path segment"));
            }
            if let Some(parsed) = index {
                if !name.is_empty() {
                    steps.push(PathStep::Attribute(name));
                }
                steps.push(PathStep::Index(parsed));
            } else if !escaped && !name.is_empty() && name.chars().all(|c| c.is_ascii_digit()) {
                let parsed = name
                    .parse::<usize>()
                    .map_err(|_| invalid_path(raw, "collection index out of range"))?;
                steps.push(PathStep::Index(parsed));
            } else {
                steps.push(PathStep::Attribute(name));
            }
        }
        Ok(Self {
            raw: raw.to_owned(),
            steps,
        })
    }

    pub fn raw(&self) -> &str {
        &self.raw
    }

    pub fn steps(&self) -> &[PathStep] {
        &self.steps
    }

    pub fn is_root(&self) -> bool {
        self.steps.is_empty()
    }
}

impl fmt::Display for GraphPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.raw)
    }
}

impl FromStr for GraphPath {
    type Err = GraphError;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        Self::parse(raw)
    }
}

fn invalid_path(raw: &str, detail: &str) -> GraphError {
    GraphError::new(
        ErrorCode::InvalidPath,
        format!("invalid path {raw:?}: {detail}"),
    )
    .with_path(raw)
}

/// A compiled path: a node handle, an attribute slot address, or one
/// collection entry address. Operations execute against a lens without
/// re-parsing the path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lens {
    pub path: GraphPath,
    pub kind: LensKind,
}

impl Lens {
    pub fn new(path: GraphPath, kind: LensKind) -> Self {
        Self { path, kind }
    }

    pub fn node_id(&self) -> Option<NodeId> {
        match &self.kind {
            LensKind::Node(node) => Some(*node),
            LensKind::Attribute { node, .. } | LensKind::Entry { node, .. } => Some(*node),
        }
    }

    pub fn owner(&self) -> Option<(NodeId, &AttributeKey, &QualifiedName)> {
        match &self.kind {
            LensKind::Attribute { node, key, name }
            | LensKind::Entry {
                node, key, name, ..
            } => Some((*node, key, name)),
            LensKind::Node(_) => None,
        }
    }

    /// The wire name of this lens kind (`node`, `attribute`, or `entry`).
    pub fn kind_name(&self) -> &'static str {
        match &self.kind {
            LensKind::Node(_) => "node",
            LensKind::Attribute { .. } => "attribute",
            LensKind::Entry { .. } => "entry",
        }
    }

    /// The addressed collection index for an entry lens.
    pub fn index(&self) -> Option<usize> {
        match &self.kind {
            LensKind::Entry { index, .. } => Some(*index),
            _ => None,
        }
    }

    /// A neutral value map describing this compiled lens, shared by every
    /// host binding's `compile_path` surface.
    pub fn to_neutral(&self) -> Value {
        let path = Value::string(self.path.raw());
        match &self.kind {
            LensKind::Node(node) => Value::object([
                ("path", path),
                ("kind", Value::string("node")),
                ("node", Value::number(node.raw().to_string())),
            ]),
            LensKind::Attribute { node, key, name } => Value::object([
                ("path", path),
                ("kind", Value::string("attribute")),
                ("node", Value::number(node.raw().to_string())),
                ("model_id", Value::string(key.model_id.clone())),
                ("attribute_id", Value::string(key.attribute_id.clone())),
                ("name", qualified_name_neutral(name)),
            ]),
            LensKind::Entry {
                node,
                key,
                name,
                index,
            } => Value::object([
                ("path", path),
                ("kind", Value::string("entry")),
                ("node", Value::number(node.raw().to_string())),
                ("model_id", Value::string(key.model_id.clone())),
                ("attribute_id", Value::string(key.attribute_id.clone())),
                ("name", qualified_name_neutral(name)),
                ("index", Value::number(index.to_string())),
            ]),
        }
    }
}

fn qualified_name_neutral(name: &QualifiedName) -> Value {
    let mut pairs = vec![("local_name", Value::string(name.local_name.clone()))];
    if let Some(uri) = &name.namespace_uri {
        pairs.push(("namespace_uri", Value::string(uri.clone())));
    }
    Value::object(pairs)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LensKind {
    Node(NodeId),
    Attribute {
        node: NodeId,
        key: AttributeKey,
        name: QualifiedName,
    },
    Entry {
        node: NodeId,
        key: AttributeKey,
        name: QualifiedName,
        index: usize,
    },
}
