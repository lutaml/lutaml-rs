//! Grammar-declared parsing and traversal security bounds (SOTA 2027).
//!
//! A grammar declaration (`grammar ini { ... }`) may declare how much input
//! and structure a parser or walker will accept before it materializes
//! objects. Five bounds are recognized; every bound has a conservative
//! default so an undeclared grammar stays bounded without environment-variable
//! switches:
//!
//! | LML declaration | Rust field | Default |
//! |---|---|---|
//! | `max_input_bytes N` | `max_input_bytes` | 16 MiB |
//! | `max_tree_depth N` | `max_tree_depth` | 65,536 |
//! | `max_collection_length N` | `max_collection_length` | 65,536 |
//! | `max_recursion_depth N` | `max_recursion_depth` | 1,024 |
//! | `max_nodes N` | `max_nodes` | 1,000,000 |
//!
//! The defaults keep the crate's documented 20,000-level heap-bounded XML
//! traversal working while bounding input size, tree shape, collection
//! lengths, node counts and stack-recursive walkers. Each refusal carries a
//! deterministic structured code in the `security/LML-S*` namespace.
//!
//! The bounds are checked before object materialization: input bytes before
//! lexing, the parse shape tree before bindings are applied, materialized
//! value trees before runtime hydration, and recursive walkers before they
//! descend past the limit.

use std::fmt;

use serde::{Deserialize, Serialize};

use super::document::LmlDocument;
use super::error::{LmlError, LmlResult};

/// Default maximum input size in bytes (16 MiB).
pub const DEFAULT_MAX_INPUT_BYTES: usize = 16 * 1024 * 1024;
/// Default maximum nesting depth of a parsed shape or document tree.
pub const DEFAULT_MAX_TREE_DEPTH: usize = 65_536;
/// Default maximum length of any parsed collection (array).
pub const DEFAULT_MAX_COLLECTION_LENGTH: usize = 65_536;
/// Default maximum recursion depth of stack-recursive walkers and parsers.
pub const DEFAULT_MAX_RECURSION_DEPTH: usize = 1_024;
/// Default maximum total number of nodes in a parsed tree.
pub const DEFAULT_MAX_NODES: usize = 1_000_000;

/// Structured diagnostic code for an exceeded `max_input_bytes` bound.
pub const CODE_MAX_INPUT_BYTES: &str = "security/LML-S01";
/// Structured diagnostic code for an exceeded `max_tree_depth` bound.
pub const CODE_MAX_TREE_DEPTH: &str = "security/LML-S02";
/// Structured diagnostic code for an exceeded `max_collection_length` bound.
pub const CODE_MAX_COLLECTION_LENGTH: &str = "security/LML-S03";
/// Structured diagnostic code for an exceeded `max_recursion_depth` bound.
pub const CODE_MAX_RECURSION_DEPTH: &str = "security/LML-S04";
/// Structured diagnostic code for an exceeded `max_nodes` bound.
pub const CODE_MAX_NODES: &str = "security/LML-S05";

/// The kinds of security bound a grammar may declare.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BoundKind {
    InputBytes,
    TreeDepth,
    CollectionLength,
    RecursionDepth,
    Nodes,
}

impl BoundKind {
    /// Every bound kind in deterministic declaration order.
    pub const ALL: [BoundKind; 5] = [
        BoundKind::InputBytes,
        BoundKind::TreeDepth,
        BoundKind::CollectionLength,
        BoundKind::RecursionDepth,
        BoundKind::Nodes,
    ];

    /// The structured diagnostic code of this bound.
    pub fn code(self) -> &'static str {
        match self {
            BoundKind::InputBytes => CODE_MAX_INPUT_BYTES,
            BoundKind::TreeDepth => CODE_MAX_TREE_DEPTH,
            BoundKind::CollectionLength => CODE_MAX_COLLECTION_LENGTH,
            BoundKind::RecursionDepth => CODE_MAX_RECURSION_DEPTH,
            BoundKind::Nodes => CODE_MAX_NODES,
        }
    }

    /// The LML grammar declaration key (and JSON field name) of this bound.
    pub fn key(self) -> &'static str {
        match self {
            BoundKind::InputBytes => "max_input_bytes",
            BoundKind::TreeDepth => "max_tree_depth",
            BoundKind::CollectionLength => "max_collection_length",
            BoundKind::RecursionDepth => "max_recursion_depth",
            BoundKind::Nodes => "max_nodes",
        }
    }

    /// Resolve a declaration key to its bound kind.
    pub fn from_key(key: &str) -> Option<Self> {
        match key {
            "max_input_bytes" => Some(BoundKind::InputBytes),
            "max_tree_depth" => Some(BoundKind::TreeDepth),
            "max_collection_length" => Some(BoundKind::CollectionLength),
            "max_recursion_depth" => Some(BoundKind::RecursionDepth),
            "max_nodes" => Some(BoundKind::Nodes),
            _ => None,
        }
    }
}

/// One exceeded bound: the kind, the configured limit, the observed value,
/// and an optional structural path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BoundError {
    /// Which bound was exceeded.
    pub kind: BoundKind,
    /// The configured limit.
    pub limit: usize,
    /// The observed value that exceeded [`BoundError::limit`].
    pub actual: usize,
    /// Optional structural path where the limit was exceeded.
    pub path: Option<String>,
}

impl BoundError {
    /// Build an exceeded-bound record.
    pub fn new(kind: BoundKind, limit: usize, actual: usize) -> Self {
        Self {
            kind,
            limit,
            actual,
            path: None,
        }
    }

    /// Attach a structural path.
    pub fn at(mut self, path: impl Into<String>) -> Self {
        self.path = Some(path.into());
        self
    }

    /// The structured diagnostic code.
    pub fn code(&self) -> &'static str {
        self.kind.code()
    }

    /// The LML grammar declaration key of the exceeded bound.
    pub fn bound_name(&self) -> &'static str {
        self.kind.key()
    }

    /// The deterministic, human-readable message identifying the bound.
    pub fn message(&self) -> String {
        let base = match self.kind {
            BoundKind::InputBytes => format!(
                "input size {} bytes exceeds max_input_bytes {}",
                self.actual, self.limit
            ),
            BoundKind::TreeDepth => format!(
                "tree depth {} exceeds max_tree_depth {}",
                self.actual, self.limit
            ),
            BoundKind::CollectionLength => format!(
                "collection length {} exceeds max_collection_length {}",
                self.actual, self.limit
            ),
            BoundKind::RecursionDepth => format!(
                "walker recursion depth {} exceeds max_recursion_depth {}",
                self.actual, self.limit
            ),
            BoundKind::Nodes => format!(
                "node count {} exceeds max_nodes {}",
                self.actual, self.limit
            ),
        };
        match self.path.as_deref() {
            Some(path) if !path.is_empty() => format!("{base} at {path}"),
            _ => base,
        }
    }
}

impl fmt::Display for BoundError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.message())
    }
}

impl std::error::Error for BoundError {}

impl From<BoundError> for LmlError {
    fn from(bound: BoundError) -> Self {
        LmlError::security(bound.code(), bound.message())
    }
}

fn default_max_input_bytes() -> usize {
    DEFAULT_MAX_INPUT_BYTES
}

fn default_max_tree_depth() -> usize {
    DEFAULT_MAX_TREE_DEPTH
}

fn default_max_collection_length() -> usize {
    DEFAULT_MAX_COLLECTION_LENGTH
}

fn default_max_recursion_depth() -> usize {
    DEFAULT_MAX_RECURSION_DEPTH
}

fn default_max_nodes() -> usize {
    DEFAULT_MAX_NODES
}

fn is_default_max_input_bytes(value: &usize) -> bool {
    *value == DEFAULT_MAX_INPUT_BYTES
}

fn is_default_max_tree_depth(value: &usize) -> bool {
    *value == DEFAULT_MAX_TREE_DEPTH
}

fn is_default_max_collection_length(value: &usize) -> bool {
    *value == DEFAULT_MAX_COLLECTION_LENGTH
}

fn is_default_max_recursion_depth(value: &usize) -> bool {
    *value == DEFAULT_MAX_RECURSION_DEPTH
}

fn is_default_max_nodes(value: &usize) -> bool {
    *value == DEFAULT_MAX_NODES
}

/// Grammar-declared parsing and traversal security bounds.
///
/// Every field defaults to its documented conservative default. A grammar
/// declaration overrides only the fields it names; unspecified fields keep
/// their defaults. Serialization omits fields equal to their defaults, so a
/// grammar without explicit bounds transfers byte-for-byte as before.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LmlSecurityBounds {
    /// Maximum accepted input size in bytes.
    #[serde(
        default = "default_max_input_bytes",
        skip_serializing_if = "is_default_max_input_bytes"
    )]
    pub max_input_bytes: usize,
    /// Maximum nesting depth of a parsed tree.
    #[serde(
        default = "default_max_tree_depth",
        skip_serializing_if = "is_default_max_tree_depth"
    )]
    pub max_tree_depth: usize,
    /// Maximum length of any parsed collection.
    #[serde(
        default = "default_max_collection_length",
        skip_serializing_if = "is_default_max_collection_length"
    )]
    pub max_collection_length: usize,
    /// Maximum recursion depth of a recursive walker or parser.
    #[serde(
        default = "default_max_recursion_depth",
        skip_serializing_if = "is_default_max_recursion_depth"
    )]
    pub max_recursion_depth: usize,
    /// Maximum total number of nodes in a parsed tree.
    #[serde(
        default = "default_max_nodes",
        skip_serializing_if = "is_default_max_nodes"
    )]
    pub max_nodes: usize,
}

impl Default for LmlSecurityBounds {
    fn default() -> Self {
        Self {
            max_input_bytes: DEFAULT_MAX_INPUT_BYTES,
            max_tree_depth: DEFAULT_MAX_TREE_DEPTH,
            max_collection_length: DEFAULT_MAX_COLLECTION_LENGTH,
            max_recursion_depth: DEFAULT_MAX_RECURSION_DEPTH,
            max_nodes: DEFAULT_MAX_NODES,
        }
    }
}

impl LmlSecurityBounds {
    /// Whether every field equals its documented default.
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// The non-default declarations in deterministic order as
    /// `(key, value)` pairs, suitable for canonical LML emission.
    pub fn grammar_entries(&self) -> Vec<(&'static str, usize)> {
        let defaults = Self::default();
        BoundKind::ALL
            .into_iter()
            .filter_map(|kind| {
                let value = self.value_for(kind);
                (value != defaults.value_for(kind)).then_some((kind.key(), value))
            })
            .collect()
    }

    /// All declaration entries (including defaults) in deterministic order.
    pub fn all_entries(&self) -> Vec<(&'static str, usize)> {
        BoundKind::ALL
            .into_iter()
            .map(|kind| (kind.key(), self.value_for(kind)))
            .collect()
    }

    /// The value of one bound kind.
    pub fn value_for(&self, kind: BoundKind) -> usize {
        match kind {
            BoundKind::InputBytes => self.max_input_bytes,
            BoundKind::TreeDepth => self.max_tree_depth,
            BoundKind::CollectionLength => self.max_collection_length,
            BoundKind::RecursionDepth => self.max_recursion_depth,
            BoundKind::Nodes => self.max_nodes,
        }
    }

    /// Set one bound kind.
    pub fn set(&mut self, kind: BoundKind, value: usize) {
        match kind {
            BoundKind::InputBytes => self.max_input_bytes = value,
            BoundKind::TreeDepth => self.max_tree_depth = value,
            BoundKind::CollectionLength => self.max_collection_length = value,
            BoundKind::RecursionDepth => self.max_recursion_depth = value,
            BoundKind::Nodes => self.max_nodes = value,
        }
    }

    /// Set a bound by its declaration key. Returns whether the key is known.
    pub fn set_key(&mut self, key: &str, value: usize) -> bool {
        match BoundKind::from_key(key) {
            Some(kind) => {
                self.set(kind, value);
                true
            }
            None => false,
        }
    }

    /// Check an input byte length before lexing.
    pub fn check_input_bytes(&self, actual: usize) -> Result<(), BoundError> {
        if actual > self.max_input_bytes {
            return Err(BoundError::new(
                BoundKind::InputBytes,
                self.max_input_bytes,
                actual,
            ));
        }
        Ok(())
    }

    /// Check an input string length before lexing.
    pub fn check_input(&self, input: &str) -> Result<(), BoundError> {
        self.check_input_bytes(input.len())
    }

    /// Check a tree nesting depth.
    pub fn check_tree_depth(&self, depth: usize) -> Result<(), BoundError> {
        if depth > self.max_tree_depth {
            return Err(BoundError::new(
                BoundKind::TreeDepth,
                self.max_tree_depth,
                depth,
            ));
        }
        Ok(())
    }

    /// Check a collection length.
    pub fn check_collection_length(&self, len: usize) -> Result<(), BoundError> {
        if len > self.max_collection_length {
            return Err(BoundError::new(
                BoundKind::CollectionLength,
                self.max_collection_length,
                len,
            ));
        }
        Ok(())
    }

    /// Check a walker recursion depth.
    pub fn check_recursion_depth(&self, depth: usize) -> Result<(), BoundError> {
        if depth > self.max_recursion_depth {
            return Err(BoundError::new(
                BoundKind::RecursionDepth,
                self.max_recursion_depth,
                depth,
            ));
        }
        Ok(())
    }

    /// Check a total node count.
    pub fn check_node_count(&self, count: usize) -> Result<(), BoundError> {
        if count > self.max_nodes {
            return Err(BoundError::new(BoundKind::Nodes, self.max_nodes, count));
        }
        Ok(())
    }

    /// Check a parsed JSON-shaped tree: nesting depth (`max_tree_depth`),
    /// every array length (`max_collection_length`), and total nodes
    /// (`max_nodes`). The walk uses an explicit heap stack.
    pub fn check_json_tree(&self, value: &serde_json::Value) -> Result<(), BoundError> {
        let mut stack: Vec<(&serde_json::Value, usize)> = vec![(value, 0)];
        let mut nodes = 0usize;
        while let Some((node, depth)) = stack.pop() {
            nodes += 1;
            self.check_node_count(nodes)?;
            match node {
                serde_json::Value::Array(items) => {
                    let depth = depth + 1;
                    self.check_tree_depth(depth)?;
                    self.check_collection_length(items.len())?;
                    for item in items.iter().rev() {
                        stack.push((item, depth));
                    }
                }
                serde_json::Value::Object(map) => {
                    let depth = depth + 1;
                    self.check_tree_depth(depth)?;
                    for item in map.values() {
                        stack.push((item, depth));
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// Check the recursive walker depth of a parsed JSON-shaped tree
    /// (`max_recursion_depth`), using an explicit heap stack.
    pub fn check_json_walker(&self, value: &serde_json::Value) -> Result<(), BoundError> {
        let mut stack: Vec<(&serde_json::Value, usize)> = vec![(value, 0)];
        while let Some((node, depth)) = stack.pop() {
            match node {
                serde_json::Value::Array(items) => {
                    let depth = depth + 1;
                    self.check_recursion_depth(depth)?;
                    for item in items {
                        stack.push((item, depth));
                    }
                }
                serde_json::Value::Object(map) => {
                    let depth = depth + 1;
                    self.check_recursion_depth(depth)?;
                    for item in map.values() {
                        stack.push((item, depth));
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// Validate a document graph's shape and walker depth before runtime
    /// compilation or materialization.
    pub fn validate_document(&self, document: &LmlDocument) -> LmlResult<()> {
        let value = serde_json::to_value(document)
            .map_err(|error| LmlError::invalid(format!("cannot inspect document: {error}")))?;
        self.check_json_tree(&value)?;
        self.check_json_walker(&value)?;
        Ok(())
    }
}

/// Structural shape of an XML document measured ahead of materialization:
/// maximum element nesting depth, maximum direct child-element count of any
/// element, and total element count.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct XmlShape {
    /// Maximum element nesting depth (a root-only document has depth 1).
    pub max_depth: usize,
    /// Maximum number of direct child elements of any element.
    pub max_children: usize,
    /// Total number of elements.
    pub nodes: usize,
}

/// Scan an XML text for its structural shape without building a tree. The
/// scan is deliberately tolerant: malformed XML is rejected later by the
/// executor, while well-formed XML is measured before any materialization so
/// the structural bounds can refuse oversized input first.
pub fn scan_xml_shape(input: &str) -> XmlShape {
    let bytes = input.as_bytes();
    let mut shape = XmlShape::default();
    let mut stack: Vec<usize> = Vec::new();
    let mut pos = 0usize;
    while pos < bytes.len() {
        let Some(offset) = input[pos..].find('<') else {
            break;
        };
        pos += offset;
        if input[pos..].starts_with("<!--") {
            pos = match input[pos..].find("-->") {
                Some(end) => pos + end + 3,
                None => break,
            };
            continue;
        }
        if input[pos..].starts_with("<![CDATA[") {
            pos = match input[pos..].find("]]>") {
                Some(end) => pos + end + 3,
                None => break,
            };
            continue;
        }
        if input[pos..].starts_with("<?") {
            pos = match input[pos..].find("?>") {
                Some(end) => pos + end + 2,
                None => break,
            };
            continue;
        }
        if input[pos..].starts_with("<!") {
            pos = match input[pos..].find('>') {
                Some(end) => pos + end + 1,
                None => break,
            };
            continue;
        }
        if input[pos..].starts_with("</") {
            pos = match input[pos..].find('>') {
                Some(end) => pos + end + 1,
                None => break,
            };
            stack.pop();
            continue;
        }
        // Opening tag: find '>' outside quoted attribute values.
        let mut end = pos + 1;
        let mut quote: Option<u8> = None;
        while end < bytes.len() {
            let byte = bytes[end];
            match quote {
                Some(active) if byte == active => quote = None,
                Some(_) => {}
                None if byte == b'"' || byte == b'\'' => quote = Some(byte),
                None if byte == b'>' => break,
                None => {}
            }
            end += 1;
        }
        if end >= bytes.len() {
            break;
        }
        let mut last = end;
        while last > pos + 1 && bytes[last - 1].is_ascii_whitespace() {
            last -= 1;
        }
        let self_closing = last > pos + 1 && bytes[last - 1] == b'/';
        shape.nodes = shape.nodes.saturating_add(1);
        let depth = stack.len().saturating_add(1);
        shape.max_depth = shape.max_depth.max(depth);
        if let Some(children) = stack.last_mut() {
            *children = children.saturating_add(1);
            shape.max_children = shape.max_children.max(*children);
        }
        if !self_closing {
            stack.push(0);
        }
        pos = end + 1;
    }
    shape
}
