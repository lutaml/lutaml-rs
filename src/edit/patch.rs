//! Rust port of Ruby `Lutaml::Path::Patch`: ordered, immutable put/delete
//! operations over neutral values, the versioned JSON wire format
//! (`{"version":1,"operations":[...]}`), the tagged value codec
//! (`__lutaml_path_type__`), structural diffing, and patch composition.
//!
//! Paths use the Ruby `Lutaml::Path` grammar (dotted attribute/index steps,
//! `\::` and `\.` escapes) parsed by
//! [`crate::graph::query::PathExpression`]. Applying a patch mutates a
//! neutral [`Value`] document in place: final hash keys are created on put,
//! array puts append only at the end, and missing targets refuse with
//! [`PatchError`].

use crate::graph::query::{Condition, PathExpression, Segment, Step};
use crate::value::{ObjectMap, Value};
use std::fmt;

/// Pattern-key marker for tagged patch values.
pub const TYPE_KEY: &str = "__lutaml_path_type__";
/// The patch wire format version.
pub const FORMAT_VERSION: u64 = 1;

/// A patch failure with a deterministic message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PatchError {
    pub message: String,
}

impl PatchError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl fmt::Display for PatchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for PatchError {}

/// A patch operation action.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PatchAction {
    Put,
    Delete,
}

impl PatchAction {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Put => "put",
            Self::Delete => "delete",
        }
    }
}

/// A decoded patch payload value. Unlike a plain neutral [`Value`], this
/// preserves Ruby's tagged wire kinds (symbols, temporals, non-string-keyed
/// hashes and models) so `from_json`/`to_h` round-trips are exact.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PatchValue {
    Null,
    Bool(bool),
    Number(String),
    String(String),
    Array(Vec<PatchValue>),
    /// A string-keyed object whose keys are not tagged.
    Object(ObjectMapOfPatch),
    /// A non-plain hash encoded as `{"__lutaml_path_type__":"hash","entries":...}`.
    Hash(Vec<(PatchValue, PatchValue)>),
    Symbol(String),
    Date(String),
    DateTime(String),
    Time(String),
    Model {
        class: String,
        value: Box<PatchValue>,
    },
    /// An unencodable host value (Ruby `Object.new`); `to_neutral` refuses it.
    Unserializable(String),
}

/// Ordered map used by [`PatchValue::Object`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ObjectMapOfPatch {
    entries: Vec<(String, PatchValue)>,
}

impl ObjectMapOfPatch {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn insert(&mut self, key: impl Into<String>, value: PatchValue) {
        let key = key.into();
        if let Some(slot) = self.entries.iter_mut().find(|(k, _)| k == &key) {
            slot.1 = value;
        } else {
            self.entries.push((key, value));
        }
    }

    pub fn get(&self, key: &str) -> Option<&PatchValue> {
        self.entries.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    pub fn contains_key(&self, key: &str) -> bool {
        self.entries.iter().any(|(k, _)| k == key)
    }

    pub fn entries(&self) -> &[(String, PatchValue)] {
        &self.entries
    }
}

impl PatchValue {
    /// Encode a neutral value with Ruby `PatchCodec.encode_value` semantics:
    /// JSON scalars/arrays pass through; string-keyed objects without the
    /// tag key stay plain; everything else is wrapped with tags.
    pub fn from_neutral(value: &Value) -> Self {
        match value {
            Value::Null => Self::Null,
            Value::Bool(flag) => Self::Bool(*flag),
            Value::Number(text) => Self::Number(text.clone()),
            Value::String(text) => Self::String(text.clone()),
            Value::Array(items) => Self::Array(items.iter().map(Self::from_neutral).collect()),
            Value::Object(map) => {
                let plain = map.keys().all(|key| key != TYPE_KEY);
                if plain {
                    let mut object = ObjectMapOfPatch::new();
                    for (key, item) in map.iter() {
                        object.insert(key, Self::from_neutral(item));
                    }
                    Self::Object(object)
                } else {
                    Self::Hash(
                        map.iter()
                            .map(|(key, item)| {
                                (Self::String(key.to_string()), Self::from_neutral(item))
                            })
                            .collect(),
                    )
                }
            }
        }
    }

    /// Encode to the tagged wire JSON value.
    pub fn to_wire(&self) -> Result<Value, PatchError> {
        match self {
            Self::Null => Ok(Value::Null),
            Self::Bool(flag) => Ok(Value::Bool(*flag)),
            Self::Number(text) => Ok(Value::Number(text.clone())),
            Self::String(text) => Ok(Value::String(text.clone())),
            Self::Array(items) => Ok(Value::Array(
                items
                    .iter()
                    .map(Self::to_wire)
                    .collect::<Result<Vec<_>, _>>()?,
            )),
            Self::Object(object) => {
                let mut map = ObjectMap::new();
                for (key, item) in object.entries() {
                    map.insert(key.clone(), item.to_wire()?);
                }
                Ok(Value::Object(map))
            }
            Self::Hash(entries) => {
                let pairs: Result<Vec<Value>, _> = entries
                    .iter()
                    .map(|(key, value)| Ok(Value::Array(vec![key.to_wire()?, value.to_wire()?])))
                    .collect();
                Ok(tagged("hash", [("entries", Value::Array(pairs?))]))
            }
            Self::Symbol(name) => Ok(tagged("symbol", [("value", Value::string(name.clone()))])),
            Self::Date(text) => Ok(tagged("date", [("value", Value::string(text.clone()))])),
            Self::DateTime(text) => {
                Ok(tagged("datetime", [("value", Value::string(text.clone()))]))
            }
            Self::Time(text) => Ok(tagged("time", [("value", Value::string(text.clone()))])),
            Self::Model { class, value } => Ok(tagged(
                "model",
                [
                    ("class", Value::string(class.clone())),
                    ("value", value.to_wire()?),
                ],
            )),
            Self::Unserializable(kind) => Err(PatchError::new(format!(
                "cannot serialize patch value of type {kind}"
            ))),
        }
    }

    /// Decode from a tagged wire value with Ruby `PatchDecode` semantics.
    pub fn from_wire(value: &Value) -> Result<Self, PatchError> {
        match value {
            Value::Null => Ok(Self::Null),
            Value::Bool(flag) => Ok(Self::Bool(*flag)),
            Value::Number(text) => Ok(Self::Number(text.clone())),
            Value::String(text) => Ok(Self::String(text.clone())),
            Value::Array(items) => Ok(Self::Array(
                items
                    .iter()
                    .map(Self::from_wire)
                    .collect::<Result<Vec<_>, _>>()?,
            )),
            Value::Object(map) => match map.get(TYPE_KEY).and_then(Value::as_str) {
                Some(tag) => Self::decode_tagged(tag, map),
                None => {
                    let mut object = ObjectMapOfPatch::new();
                    for (key, item) in map.iter() {
                        object.insert(key, Self::from_wire(item)?);
                    }
                    Ok(Self::Object(object))
                }
            },
        }
    }

    fn decode_tagged(tag: &str, map: &ObjectMap) -> Result<Self, PatchError> {
        let field = |key: &str| map.get(key);
        match tag {
            "model" => {
                let class = field("class")
                    .and_then(Value::as_str)
                    .filter(|name| !name.is_empty())
                    .ok_or_else(|| PatchError::new("encoded model is missing its class name"))?
                    .to_string();
                let raw = field("value")
                    .ok_or_else(|| PatchError::new("encoded model is missing its value"))?;
                let value = Self::from_wire(raw)?;
                Ok(Self::Model {
                    class,
                    value: Box::new(value),
                })
            }
            "symbol" => {
                let name = field("value")
                    .and_then(Value::as_str)
                    .ok_or_else(|| PatchError::new("encoded symbol value must be a String"))?;
                Ok(Self::Symbol(name.to_string()))
            }
            "date" | "datetime" | "time" => {
                let text = field("value").and_then(Value::as_str).ok_or_else(|| {
                    PatchError::new(format!("encoded {tag} value must be a String"))
                })?;
                match tag {
                    "date" => Ok(Self::Date(text.to_string())),
                    "datetime" => Ok(Self::DateTime(text.to_string())),
                    _ => Ok(Self::Time(text.to_string())),
                }
            }
            "hash" => {
                let entries = field("entries")
                    .and_then(Value::as_array)
                    .ok_or_else(|| PatchError::new("encoded hash is missing its entries"))?;
                let mut decoded = Vec::with_capacity(entries.len());
                for pair in entries {
                    let pair = pair.as_array().filter(|p| p.len() == 2).ok_or_else(|| {
                        PatchError::new("encoded hash entry must be a [key, value] pair")
                    })?;
                    decoded.push((Self::from_wire(&pair[0])?, Self::from_wire(&pair[1])?));
                }
                Ok(Self::Hash(decoded))
            }
            other => Err(PatchError::new(format!(
                "unknown encoded value tag {:?}",
                other
            ))),
        }
    }

    /// Convert to a neutral value for applying against plain JSON-like data.
    pub fn to_neutral(&self) -> Result<Value, PatchError> {
        match self {
            Self::Null => Ok(Value::Null),
            Self::Bool(flag) => Ok(Value::Bool(*flag)),
            Self::Number(text) => Ok(Value::Number(text.clone())),
            Self::String(text) => Ok(Value::String(text.clone())),
            Self::Array(items) => Ok(Value::Array(
                items
                    .iter()
                    .map(Self::to_neutral)
                    .collect::<Result<Vec<_>, _>>()?,
            )),
            Self::Object(object) => {
                let mut map = ObjectMap::new();
                for (key, item) in object.entries() {
                    map.insert(key.clone(), item.to_neutral()?);
                }
                Ok(Value::Object(map))
            }
            Self::Hash(entries) => {
                let mut map = ObjectMap::new();
                for (key, value) in entries {
                    let key = match key {
                        Self::String(text) => text.clone(),
                        Self::Symbol(name) => name.clone(),
                        other => other.to_neutral()?.to_json_string(),
                    };
                    map.insert(key, value.to_neutral()?);
                }
                Ok(Value::Object(map))
            }
            Self::Symbol(name) => Ok(Value::string(name.clone())),
            Self::Date(text) | Self::DateTime(text) | Self::Time(text) => {
                Ok(Value::string(text.clone()))
            }
            Self::Model { value, .. } => value.to_neutral(),
            Self::Unserializable(kind) => Err(PatchError::new(format!(
                "cannot serialize patch value of type {kind}"
            ))),
        }
    }
}

fn tagged<const N: usize>(tag: &str, fields: [(&str, Value); N]) -> Value {
    let mut map = ObjectMap::new();
    map.insert(TYPE_KEY, Value::string(tag));
    for (key, value) in fields {
        map.insert(key, value);
    }
    Value::Object(map)
}

/// One patch operation: put (replace/add) or delete at a compiled path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PatchOperation {
    action: PatchAction,
    path: String,
    parsed: PathExpression,
    value: Option<PatchValue>,
}

impl PatchOperation {
    /// Build a put operation from a neutral value.
    pub fn put(path: impl Into<String>, value: Value) -> Result<Self, PatchError> {
        Self::with_patch_value(
            PatchAction::Put,
            path.into(),
            Some(PatchValue::from_neutral(&value)),
        )
    }

    /// Build a delete operation.
    pub fn delete(path: impl Into<String>) -> Result<Self, PatchError> {
        Self::with_patch_value(PatchAction::Delete, path.into(), None)
    }

    /// Build an operation from a decoded payload value.
    pub fn with_patch_value(
        action: PatchAction,
        path: impl Into<String>,
        value: Option<PatchValue>,
    ) -> Result<Self, PatchError> {
        let raw = path.into();
        let parsed = PathExpression::parse(&raw)
            .map_err(|error| PatchError::new(format!("invalid patch path: {}", error.message)))?;
        let normalized = parsed.to_string();
        Ok(Self {
            action,
            path: normalized,
            parsed,
            value,
        })
    }

    pub fn action(&self) -> PatchAction {
        self.action
    }

    pub fn path(&self) -> &str {
        &self.path
    }

    pub fn value(&self) -> Option<&PatchValue> {
        self.value.as_ref()
    }

    pub fn is_put(&self) -> bool {
        self.action == PatchAction::Put
    }

    pub fn is_delete(&self) -> bool {
        self.action == PatchAction::Delete
    }

    /// The wire Hash form (`{"op": ..., "path": ...}` plus `value` on put).
    pub fn to_neutral(&self) -> Result<Value, PatchError> {
        let mut map = ObjectMap::new();
        map.insert("op", Value::string(self.action.as_str()));
        map.insert("path", Value::string(self.path.clone()));
        if self.action == PatchAction::Put {
            let value = self
                .value
                .as_ref()
                .ok_or_else(|| PatchError::new("put operation is missing its value"))?;
            map.insert("value", value.to_wire()?);
        }
        Ok(Value::Object(map))
    }

    /// Apply this operation to a neutral value in place.
    pub fn apply(&self, root: &mut Value) -> Result<(), PatchError> {
        if self.parsed.absolute() {
            return Err(PatchError::new("cannot patch a root value in place"));
        }
        let steps = self.parsed.steps();
        if steps.is_empty() {
            return Err(PatchError::new("cannot patch a root value in place"));
        }
        match self.action {
            PatchAction::Put => {
                let value = self
                    .value
                    .as_ref()
                    .ok_or_else(|| PatchError::new("put operation is missing its value"))?
                    .to_neutral()?;
                apply_put(root, &steps, value, &self.path)
            }
            PatchAction::Delete => apply_delete(root, &steps, &self.path),
        }
    }
}

fn concrete_step<'a>(step: &'a Step, path: &str) -> Result<&'a Segment, PatchError> {
    if step.condition.is_some() || step.segment.pattern() || step.segment.deep_wildcard() {
        let condition: Option<&Condition> = step.condition.as_ref();
        return Err(PatchError::new(format!(
            "path {path} is dynamic (condition={}, pattern={}) and cannot be applied as a single address",
            condition.is_some(),
            step.segment.pattern()
        )));
    }
    Ok(&step.segment)
}

fn apply_put(
    node: &mut Value,
    steps: &[&Step],
    value: Value,
    path: &str,
) -> Result<(), PatchError> {
    let first = concrete_step(steps[0], path)?;
    let name = first.name();
    match node {
        Value::Object(map) => {
            if steps.len() == 1 {
                map.insert(name.to_string(), value);
                return Ok(());
            }
            let child = map.get_mut(name).ok_or_else(|| {
                PatchError::new(format!(
                    "path {path} does not resolve to an existing address"
                ))
            })?;
            apply_put(child, &steps[1..], value, path)
        }
        Value::Array(items) => {
            let Some(index) = parse_index(name) else {
                return Err(PatchError::new(format!(
                    "path {path} does not resolve to an existing address"
                )));
            };
            if steps.len() == 1 {
                if index < items.len() {
                    items[index] = value;
                    return Ok(());
                }
                if index == items.len() {
                    items.push(value);
                    return Ok(());
                }
                return Err(PatchError::new(format!(
                    "path {path} does not resolve to an existing address"
                )));
            }
            let child = items.get_mut(index).ok_or_else(|| {
                PatchError::new(format!(
                    "path {path} does not resolve to an existing address"
                ))
            })?;
            apply_put(child, &steps[1..], value, path)
        }
        _ => Err(PatchError::new(format!(
            "path {path} does not resolve to an existing address"
        ))),
    }
}

fn apply_delete(node: &mut Value, steps: &[&Step], path: &str) -> Result<(), PatchError> {
    let first = concrete_step(steps[0], path)?;
    let name = first.name();
    match node {
        Value::Object(map) => {
            if steps.len() == 1 {
                if map.get(name).is_none() {
                    return Err(PatchError::new(format!(
                        "path {path} does not resolve to an existing node"
                    )));
                }
                let entries = map.entries().to_vec();
                let mut rebuilt = ObjectMap::new();
                for (key, value) in entries {
                    if key != name {
                        rebuilt.insert(key, value);
                    }
                }
                *map = rebuilt;
                return Ok(());
            }
            let child = map.get_mut(name).ok_or_else(|| {
                PatchError::new(format!("path {path} does not resolve to an existing node"))
            })?;
            apply_delete(child, &steps[1..], path)
        }
        Value::Array(items) => {
            let Some(index) = parse_index(name) else {
                return Err(PatchError::new(format!(
                    "path {path} does not resolve to an existing node"
                )));
            };
            if index >= items.len() {
                return Err(PatchError::new(format!(
                    "path {path} does not resolve to an existing node"
                )));
            }
            if steps.len() == 1 {
                items.remove(index);
                return Ok(());
            }
            apply_delete(&mut items[index], &steps[1..], path)
        }
        _ => Err(PatchError::new(format!(
            "path {path} does not resolve to an existing node"
        ))),
    }
}

fn parse_index(name: &str) -> Option<usize> {
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    name.parse().ok()
}

/// An ordered, immutable patch: a sequence of put/delete operations.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Patch {
    operations: Vec<PatchOperation>,
}

impl Patch {
    pub fn new(operations: Vec<PatchOperation>) -> Self {
        Self { operations }
    }

    pub fn operations(&self) -> &[PatchOperation] {
        &self.operations
    }

    pub fn len(&self) -> usize {
        self.operations.len()
    }

    pub fn is_empty(&self) -> bool {
        self.operations.is_empty()
    }

    /// Parse a patch from its Hash form.
    pub fn from_h(value: &Value) -> Result<Self, PatchError> {
        let map = match value {
            Value::Object(map) => map,
            _ => return Err(PatchError::new("patch data must be a Hash")),
        };
        match map.get("version") {
            Some(Value::Number(text)) if text.as_str() == "1" => {}
            Some(other) => {
                return Err(PatchError::new(format!(
                    "unsupported patch version {}",
                    other.to_json_string()
                )))
            }
            None => return Err(PatchError::new("unsupported patch version nil")),
        }
        let raw = match map.get("operations") {
            Some(Value::Array(items)) => items,
            Some(Value::Null) | None => {
                return Err(PatchError::new("patch operations must be an Array"))
            }
            Some(_) => return Err(PatchError::new("patch operations must be an Array")),
        };
        let mut operations = Vec::with_capacity(raw.len());
        for item in raw {
            operations.push(parse_operation(item)?);
        }
        Ok(Self { operations })
    }

    /// Parse a patch from JSON text.
    pub fn from_json(input: &str) -> Result<Self, PatchError> {
        let value = Value::parse_json(input)
            .map_err(|error| PatchError::new(format!("invalid patch JSON: {error}")))?;
        Self::from_h(&value)
    }

    /// The wire Hash form `{"version": 1, "operations": [...]}`.
    pub fn to_neutral(&self) -> Result<Value, PatchError> {
        let mut map = ObjectMap::new();
        map.insert("version", Value::number(FORMAT_VERSION.to_string()));
        let mut operations = Vec::with_capacity(self.operations.len());
        for operation in &self.operations {
            operations.push(operation.to_neutral()?);
        }
        map.insert("operations", Value::Array(operations));
        Ok(Value::Object(map))
    }

    /// The wire JSON text.
    pub fn to_json(&self) -> Result<String, PatchError> {
        Ok(self.to_neutral()?.to_json_string())
    }

    /// Apply every operation in order to a neutral value in place.
    pub fn apply(&self, root: &mut Value) -> Result<(), PatchError> {
        for operation in &self.operations {
            operation.apply(root)?;
        }
        Ok(())
    }

    /// Apply to an owned value and return it.
    pub fn apply_owned(self, mut root: Value) -> Result<Value, PatchError> {
        self.apply(&mut root)?;
        Ok(root)
    }

    /// Compose two patches in order.
    pub fn compose(&self, other: &Patch) -> Patch {
        let mut operations = self.operations.clone();
        operations.extend(other.operations.iter().cloned());
        Patch { operations }
    }

    /// Compile diff entries (`{path, left, right}` maps) into a patch.
    pub fn from_entries(entries: &[Value]) -> Result<Self, PatchError> {
        let mut puts = Vec::new();
        let mut deletes = Vec::new();
        for entry in entries {
            let map = match entry {
                Value::Object(map) => map,
                _ => {
                    return Err(PatchError::new(
                        "diff entry must be a Hash with path, left and right",
                    ))
                }
            };
            let path = map
                .get("path")
                .ok_or_else(|| PatchError::new("diff entry is missing its path"))?;
            let left = map.get("left").cloned().unwrap_or(Value::Null);
            let right = map.get("right").cloned().unwrap_or(Value::Null);
            if left.is_null() && right.is_null() {
                continue;
            }
            let normalized = normalize_entry_path(path)?;
            if right.is_null() && !left.is_null() {
                deletes.push(PatchOperation::delete(normalized)?);
            } else {
                puts.push(PatchOperation::put(normalized, right)?);
            }
        }
        deletes.sort_by(|a, b| {
            let a_index = terminal_index(&a.parsed);
            let b_index = terminal_index(&b.parsed);
            b_index.cmp(&a_index).then_with(|| a.path.cmp(&b.path))
        });
        puts.extend(deletes);
        Ok(Patch { operations: puts })
    }
}

fn parse_operation(raw: &Value) -> Result<PatchOperation, PatchError> {
    let map = match raw {
        Value::Object(map) => map,
        _ => return Err(PatchError::new("patch operation must be a Hash")),
    };
    let action = map
        .get("op")
        .map(|value| match value {
            Value::String(text) => text.clone(),
            Value::Null => String::new(),
            other => other.to_json_string(),
        })
        .unwrap_or_default();
    let path = match map.get("path") {
        Some(Value::String(text)) if !text.is_empty() => text.clone(),
        _ => return Err(PatchError::new("patch operation path must be a String")),
    };
    match action.as_str() {
        "put" => {
            let value = map
                .get("value")
                .ok_or_else(|| PatchError::new("put operation is missing its value"))?;
            let decoded = PatchValue::from_wire(value)?;
            PatchOperation::with_patch_value(PatchAction::Put, path, Some(decoded))
        }
        "delete" => PatchOperation::with_patch_value(PatchAction::Delete, path, None),
        other => Err(PatchError::new(format!(
            "unknown patch operation {:?}",
            other
        ))),
    }
}

fn terminal_index(parsed: &PathExpression) -> i64 {
    let Some(step) = parsed.steps().last().copied() else {
        return -1;
    };
    if step.segment.pattern() || step.segment.deep_wildcard() {
        return -1;
    }
    if step.segment.name().chars().all(|c| c.is_ascii_digit()) && !step.segment.name().is_empty() {
        step.segment.name().parse::<i64>().unwrap_or(-1)
    } else {
        -1
    }
}

fn normalize_entry_path(path: &Value) -> Result<String, PatchError> {
    match path {
        Value::String(text) => {
            if text.is_empty() {
                return Err(PatchError::new("diff entry path is empty"));
            }
            if !text.contains('[') {
                return Ok(text.clone());
            }
            let tokens = parse_diff_path(text)?;
            format_path(&tokens)
        }
        Value::Array(segments) => {
            let mut parsed = Vec::with_capacity(segments.len());
            for segment in segments {
                match segment {
                    Value::Number(text) => {
                        parsed.push(DiffSegment::Index(text.parse::<usize>().map_err(|_| {
                            PatchError::new(format!(
                                "diff entry index cannot be negative or out of range: {text}"
                            ))
                        })?))
                    }
                    Value::String(text) => parsed.push(DiffSegment::Name(text.clone())),
                    _ => {
                        return Err(PatchError::new(format!(
                            "unsupported diff entry path {}",
                            path.to_json_string()
                        )))
                    }
                }
            }
            format_path(&parsed)
        }
        _ => Err(PatchError::new(format!(
            "unsupported diff entry path {}",
            path.to_json_string()
        ))),
    }
}

enum DiffSegment {
    Name(String),
    Index(usize),
}

fn parse_diff_path(path: &str) -> Result<Vec<DiffSegment>, PatchError> {
    let mut tokens = Vec::new();
    let chars: Vec<char> = path.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '[' {
            let start = i + 1;
            let mut end = start;
            while end < chars.len() && chars[end].is_ascii_digit() {
                end += 1;
            }
            if end > start && end < chars.len() && chars[end] == ']' {
                let digits: String = chars[start..end].iter().collect();
                tokens.push(DiffSegment::Index(
                    digits
                        .parse::<usize>()
                        .map_err(|_| PatchError::new("diff entry index out of range"))?,
                ));
                i = end + 1;
                continue;
            }
        }
        if chars[i] == '.' {
            i += 1;
            continue;
        }
        let start = i;
        while i < chars.len() && chars[i] != '.' && chars[i] != '[' {
            i += 1;
        }
        let name: String = chars[start..i].iter().collect();
        if !name.is_empty() {
            tokens.push(DiffSegment::Name(name));
        }
    }
    if tokens.is_empty() {
        return Err(PatchError::new("diff entry path is empty"));
    }
    Ok(tokens)
}

fn format_path(segments: &[DiffSegment]) -> Result<String, PatchError> {
    if segments.is_empty() {
        return Err(PatchError::new("diff entry path is empty"));
    }
    let mut out = String::new();
    for (index, segment) in segments.iter().enumerate() {
        let rendered = match segment {
            DiffSegment::Index(value) => value.to_string(),
            DiffSegment::Name(name) => escape_segment(name),
        };
        if index == 0 {
            out.push_str(&rendered);
        } else {
            out.push('.');
            out.push_str(&rendered);
        }
    }
    Ok(out)
}

fn escape_segment(name: &str) -> String {
    let chars: Vec<char> = name.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == ':' && i + 1 < chars.len() && chars[i + 1] == ':' {
            out.push_str("\\::");
            i += 2;
        } else if chars[i] == '.' {
            out.push_str("\\.");
            i += 1;
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Structural diff (Ruby `Lutaml::Path::Differ`)
// ---------------------------------------------------------------------------

/// Build a patch transforming `left` into `right` for neutral values.
/// Follows Ruby `Differ.operations`: common keys/indices are diffed first,
/// object additions then removals, array additions or descending removals.
pub fn patch_values(left: &Value, right: &Value) -> Result<Patch, PatchError> {
    let mut operations = Vec::new();
    diff_node(left, right, &mut Vec::new(), &mut operations)?;
    Ok(Patch { operations })
}

#[derive(Clone, Debug)]
enum PathToken {
    Name(String),
    Index(usize),
}

fn diff_node(
    left: &Value,
    right: &Value,
    path: &mut Vec<PathToken>,
    result: &mut Vec<PatchOperation>,
) -> Result<(), PatchError> {
    if left == right {
        return Ok(());
    }
    match (left, right) {
        (Value::Object(left), Value::Object(right)) => {
            for (key, left_value) in left.iter() {
                if let Some(right_value) = right.get(key) {
                    path.push(PathToken::Name(key.to_string()));
                    diff_node(left_value, right_value, path, result)?;
                    path.pop();
                }
            }
            for (key, right_value) in right.iter() {
                if left.get(key).is_none() {
                    path.push(PathToken::Name(key.to_string()));
                    add_put(path, right_value, result)?;
                    path.pop();
                }
            }
            for (key, _) in left.iter() {
                if right.get(key).is_none() {
                    path.push(PathToken::Name(key.to_string()));
                    add_delete(path, result)?;
                    path.pop();
                }
            }
            Ok(())
        }
        (Value::Array(left), Value::Array(right)) => {
            let common = left.len().min(right.len());
            for index in 0..common {
                path.push(PathToken::Index(index));
                diff_node(&left[index], &right[index], path, result)?;
                path.pop();
            }
            match right.len().cmp(&left.len()) {
                std::cmp::Ordering::Greater => {
                    for (index, item) in right.iter().enumerate().skip(left.len()) {
                        path.push(PathToken::Index(index));
                        add_put(path, item, result)?;
                        path.pop();
                    }
                }
                std::cmp::Ordering::Less => {
                    for index in (right.len()..left.len()).rev() {
                        path.push(PathToken::Index(index));
                        add_delete(path, result)?;
                        path.pop();
                    }
                }
                std::cmp::Ordering::Equal => {}
            }
            Ok(())
        }
        _ => add_put(path, right, result),
    }
}

fn add_put(
    path: &[PathToken],
    value: &Value,
    result: &mut Vec<PatchOperation>,
) -> Result<(), PatchError> {
    let rendered = format_diff_path(path)?;
    result.push(PatchOperation::put(rendered, value.clone())?);
    Ok(())
}

fn add_delete(path: &[PathToken], result: &mut Vec<PatchOperation>) -> Result<(), PatchError> {
    let rendered = format_diff_path(path)?;
    result.push(PatchOperation::delete(rendered)?);
    Ok(())
}

fn format_diff_path(path: &[PathToken]) -> Result<String, PatchError> {
    if path.is_empty() {
        return Err(PatchError::new("cannot patch a root value in place"));
    }
    let mut out = String::new();
    for (index, token) in path.iter().enumerate() {
        let rendered = match token {
            PathToken::Index(value) => value.to_string(),
            PathToken::Name(name) => escape_segment(name),
        };
        if index == 0 {
            out.push_str(&rendered);
        } else {
            out.push('.');
            out.push_str(&rendered);
        }
    }
    Ok(out)
}

// Re-export helpers useful to callers building tagged values directly.
impl PatchValue {
    pub fn symbol(name: impl Into<String>) -> Self {
        Self::Symbol(name.into())
    }

    pub fn date(text: impl Into<String>) -> Self {
        Self::Date(text.into())
    }

    pub fn date_time(text: impl Into<String>) -> Self {
        Self::DateTime(text.into())
    }

    pub fn time(text: impl Into<String>) -> Self {
        Self::Time(text.into())
    }

    pub fn model(class: impl Into<String>, value: PatchValue) -> Self {
        Self::Model {
            class: class.into(),
            value: Box::new(value),
        }
    }
}
