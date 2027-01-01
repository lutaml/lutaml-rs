//! Portable neutral-value port of Ruby `Lutaml::Path::Lens` and
//! `Lutaml::Path::View`.
//!
//! Ruby's `Lens` compiles a parsed `Lutaml::Path` expression to a single
//! address over a model instance, `Hash` or `Array` and supports
//! `get`/`put`/`delete`/`insert`/`merge`; `View` binds a lens to a root and
//! exposes the same operations plus subviews. This module implements the same
//! rules over ordered neutral [`Value`] documents (objects, arrays and
//! scalars):
//!
//! * concrete paths resolve against object keys and array indices; a missing
//!   final object key or an index equal to the array length is a write target,
//!   while a missing intermediate container refuses with a missing-path error;
//! * paths with filters, glob patterns or deep wildcards resolve dynamically
//!   and must match exactly one node, otherwise the operation refuses with an
//!   ambiguous-path error;
//! * `get` returns `None` when nothing matches; write, delete, insert and
//!   merge refuse a missing address with a named error.
//!
//! Ruby's `Serializable#at` model extension (`ModelExtensions`) and attribute
//! reads/writes over live Ruby model objects remain Ruby-host-only; this
//! neutral port covers the same lens rules over portable data (the Ruby view
//! spec's plain hash and array cases). Named boundaries are recorded in
//! `crate::capability` (`path.model-extension`).

use super::error::GraphError;
use super::query::{evaluate_condition, PathExpression, Step};
use crate::value::{ObjectMap, Value};
use std::fmt;

/// Which single-address rule a lens operation violated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LensErrorKind {
    /// No node (or concrete write address) matches the path.
    MissingPath,
    /// More than one node matched a single-address operation.
    AmbiguousPath,
    /// The address resolved but the mutation cannot be applied there.
    Write,
    /// The path string did not parse through the shared path grammar.
    InvalidPath,
}

/// A lens or view failure carrying Ruby's operation message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LensError {
    kind: LensErrorKind,
    message: String,
}

impl LensError {
    fn new(kind: LensErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }

    pub fn kind(&self) -> LensErrorKind {
        self.kind
    }

    pub fn message(&self) -> &str {
        &self.message
    }

    pub fn is_missing(&self) -> bool {
        self.kind == LensErrorKind::MissingPath
    }

    pub fn is_ambiguous(&self) -> bool {
        self.kind == LensErrorKind::AmbiguousPath
    }

    pub fn is_write(&self) -> bool {
        self.kind == LensErrorKind::Write
    }
}

impl fmt::Display for LensError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for LensError {}

impl From<GraphError> for LensError {
    fn from(error: GraphError) -> Self {
        Self::new(LensErrorKind::InvalidPath, error.to_string())
    }
}

fn missing_address(text: &str) -> LensError {
    LensError::new(
        LensErrorKind::MissingPath,
        format!("path {text} does not resolve to an existing address"),
    )
}

fn missing_node(text: &str) -> LensError {
    LensError::new(
        LensErrorKind::MissingPath,
        format!("path {text} does not resolve to an existing node"),
    )
}

fn ambiguous(text: &str, matches: usize) -> LensError {
    LensError::new(
        LensErrorKind::AmbiguousPath,
        format!(
            "path {text} is ambiguous: matches {matches} nodes; a view requires a single address"
        ),
    )
}

/// Ruby class name of a neutral value for merge error messages, matching the
/// classes JSON-loaded Ruby data carries (`Hash`, `Array`, `String`,
/// `Integer`, `Float`, `TrueClass`, `FalseClass`, `NilClass`).
fn value_kind(value: &Value) -> &'static str {
    match value {
        Value::Null => "NilClass",
        Value::Bool(true) => "TrueClass",
        Value::Bool(false) => "FalseClass",
        Value::Number(text) => {
            if text.contains(['.', 'e', 'E']) {
                "Float"
            } else {
                "Integer"
            }
        }
        Value::String(_) => "String",
        Value::Array(_) => "Array",
        Value::Object(_) => "Hash",
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Route {
    Key(String),
    Index(usize),
}

fn route_get<'a>(root: &'a Value, route: &[Route]) -> Option<&'a Value> {
    let mut current = root;
    for hop in route {
        current = match hop {
            Route::Key(key) => current.get(key)?,
            Route::Index(index) => current.as_array()?.get(*index)?,
        };
    }
    Some(current)
}

fn route_get_mut<'a>(root: &'a mut Value, route: &[Route]) -> Option<&'a mut Value> {
    let mut current = root;
    for hop in route {
        current = match (current, hop) {
            (Value::Object(map), Route::Key(key)) => map.get_mut(key)?,
            (Value::Array(items), Route::Index(index)) => items.get_mut(*index)?,
            _ => return None,
        };
    }
    Some(current)
}

/// A resolved address: an existing node, a missing final object key, or an
/// array append position (the concrete write targets of Ruby's `LensSlot`).
#[derive(Clone, Debug, PartialEq, Eq)]
enum Slot {
    Existing { route: Vec<Route> },
    MissingKey { parent: Vec<Route>, key: String },
    MissingAppend { parent: Vec<Route>, index: usize },
}

impl Slot {
    fn existing(route: Vec<Route>) -> Self {
        Self::Existing { route }
    }

    fn existing_route(&self) -> Option<&[Route]> {
        match self {
            Self::Existing { route } => Some(route),
            _ => None,
        }
    }
}

fn child_route(route: &[Route], hop: Route) -> Vec<Route> {
    let mut next = Vec::with_capacity(route.len() + 1);
    next.extend_from_slice(route);
    next.push(hop);
    next
}

fn is_concrete_index_name(name: &str) -> bool {
    !name.is_empty() && name.chars().all(|ch| ch.is_ascii_digit())
}

fn parse_index(name: &str) -> Option<usize> {
    name.parse::<usize>().ok()
}

/// Collect descendant slots depth-first pre-order, skipping null values and
/// repeated nodes by identity, matching Ruby `LensCollections`.
fn collect_descendants<'a>(
    value: &'a Value,
    route: &[Route],
    seen: &mut Vec<*const Value>,
    out: &mut Vec<(Vec<Route>, &'a Value)>,
) {
    match value {
        Value::Object(map) => {
            for (key, child) in map.entries() {
                if child.is_null() {
                    continue;
                }
                let next = child_route(route, Route::Key(key.to_string()));
                let pointer = child as *const Value;
                if !seen.contains(&pointer) {
                    seen.push(pointer);
                    out.push((next.clone(), child));
                }
                collect_descendants(child, &next, seen, out);
            }
        }
        Value::Array(items) => {
            for (index, child) in items.iter().enumerate() {
                if child.is_null() {
                    continue;
                }
                let next = child_route(route, Route::Index(index));
                let pointer = child as *const Value;
                if !seen.contains(&pointer) {
                    seen.push(pointer);
                    out.push((next.clone(), child));
                }
                collect_descendants(child, &next, seen, out);
            }
        }
        _ => {}
    }
}

/// `LensMatching#match_step` for one slot value.
fn match_step(value: &Value, route: &[Route], step: &Step, out: &mut Vec<Slot>) {
    match value {
        Value::Array(items) => match_collection_step(items, route, step, out),
        Value::Object(map) => named_object_slots(map, route, step, out),
        _ => {}
    }
}

/// `LensMatching#match_collection_step`: a concrete numeric step indexes the
/// array; any other step is matched against every element.
fn match_collection_step(items: &[Value], route: &[Route], step: &Step, out: &mut Vec<Slot>) {
    if !step.segment.pattern() && is_concrete_index_name(step.segment.name()) {
        let Some(index) = parse_index(step.segment.name()) else {
            return;
        };
        let Some(item) = items.get(index) else {
            return;
        };
        if step
            .condition
            .as_ref()
            .is_none_or(|condition| evaluate_condition(condition, item))
        {
            out.push(Slot::existing(child_route(route, Route::Index(index))));
        }
        return;
    }
    for (index, item) in items.iter().enumerate() {
        match_step(item, &child_route(route, Route::Index(index)), step, out);
    }
}

/// `LensMatching#named_slots` plus `filter_after_condition`: matching object
/// keys contribute their slots (an array-valued match expands to its elements
/// before a condition filters the candidates).
fn named_object_slots(map: &ObjectMap, route: &[Route], step: &Step, out: &mut Vec<Slot>) {
    let mut matched: Vec<(Vec<Route>, &Value)> = Vec::new();
    for (key, value) in map.entries() {
        if !step.segment.matches(key) {
            continue;
        }
        matched.push((child_route(route, Route::Key(key.to_string())), value));
    }
    let Some(condition) = step.condition.as_ref() else {
        for (matched_route, _) in matched {
            out.push(Slot::existing(matched_route));
        }
        return;
    };
    for (matched_route, value) in matched {
        match value {
            Value::Array(items) => {
                for (index, item) in items.iter().enumerate() {
                    if evaluate_condition(condition, item) {
                        out.push(Slot::existing(child_route(
                            &matched_route,
                            Route::Index(index),
                        )));
                    }
                }
            }
            other => {
                if evaluate_condition(condition, other) {
                    out.push(Slot::existing(matched_route));
                }
            }
        }
    }
}

/// `LensConcrete#concrete_step_matches`: exact object keys, numeric array
/// indices, and terminal write targets when `allow_missing` is set.
fn concrete_step_matches(
    value: &Value,
    route: &[Route],
    step: &Step,
    allow_missing: bool,
    out: &mut Vec<Slot>,
) {
    match value {
        Value::Array(items) => {
            if is_concrete_index_name(step.segment.name()) {
                let Some(index) = parse_index(step.segment.name()) else {
                    return;
                };
                if index < items.len() {
                    out.push(Slot::existing(child_route(route, Route::Index(index))));
                } else if allow_missing && index == items.len() {
                    out.push(Slot::MissingAppend {
                        parent: route.to_vec(),
                        index,
                    });
                }
            } else {
                for (index, item) in items.iter().enumerate() {
                    concrete_step_matches(
                        item,
                        &child_route(route, Route::Index(index)),
                        step,
                        allow_missing,
                        out,
                    );
                }
            }
        }
        Value::Object(map) => {
            let mut found = false;
            for (key, _) in map.entries() {
                if key.as_str() == step.segment.name() {
                    out.push(Slot::existing(child_route(
                        route,
                        Route::Key(key.to_string()),
                    )));
                    found = true;
                }
            }
            if !found && allow_missing {
                out.push(Slot::MissingKey {
                    parent: route.to_vec(),
                    key: step.segment.name().to_owned(),
                });
            }
        }
        _ => {}
    }
}

/// A compiled, single-address path over neutral values (Ruby
/// `Lutaml::Path::Lens`).
///
/// Compilation parses the path once; the lens is reusable against any root
/// whose shape matches. Two lenses compare equal when their compiled steps are
/// equal, matching Ruby's structural `==`.
#[derive(Clone, Debug)]
pub struct Lens {
    steps: Vec<Step>,
    text: String,
}

impl PartialEq for Lens {
    fn eq(&self, other: &Self) -> bool {
        self.steps == other.steps
    }
}

impl Eq for Lens {}

impl Lens {
    /// Compiles a path string through the shared `Lutaml::Path` grammar.
    /// Parse failures keep the deterministic `InvalidPath` graph error.
    pub fn compile(path: &str) -> Result<Self, GraphError> {
        let expression = PathExpression::parse_instance(path)?;
        Ok(Self::from_expression(expression))
    }

    /// Compiles an already parsed path expression.
    pub fn from_expression(expression: PathExpression) -> Self {
        let text = expression.to_string();
        let steps = expression
            .steps()
            .into_iter()
            .cloned()
            .collect::<Vec<Step>>();
        Self { steps, text }
    }

    /// The normalized path text (`Lens#to_s`).
    pub fn text(&self) -> &str {
        &self.text
    }

    /// The compiled steps in traversal order.
    pub fn steps(&self) -> &[Step] {
        &self.steps
    }

    /// A new lens addressing `other` relative to this lens (`Lens#join`).
    pub fn join(&self, other: &Lens) -> Lens {
        let mut steps = self.steps.clone();
        steps.extend(other.steps.iter().cloned());
        Lens {
            steps,
            text: format!("{}.{}", self.text, other.text),
        }
    }

    fn dynamic(&self) -> bool {
        self.steps.iter().any(|step| {
            step.condition.is_some() || step.segment.pattern() || step.segment.deep_wildcard()
        })
    }

    /// Resolves the path to at most one existing slot (`LensMatcher#locate`).
    fn locate(&self, root: &Value) -> Result<Option<Slot>, LensError> {
        let mut slots = vec![Slot::existing(Vec::new())];
        for step in &self.steps {
            let mut next: Vec<Slot> = Vec::new();
            let mut seen: Vec<*const Value> = Vec::new();
            for slot in &slots {
                let Some(route) = slot.existing_route() else {
                    continue;
                };
                let Some(value) = route_get(root, route) else {
                    continue;
                };
                if step.segment.deep_wildcard() {
                    let mut descendants: Vec<(Vec<Route>, &Value)> = Vec::new();
                    collect_descendants(value, route, &mut seen, &mut descendants);
                    for (descendant_route, descendant) in descendants {
                        if step
                            .condition
                            .as_ref()
                            .is_none_or(|condition| evaluate_condition(condition, descendant))
                        {
                            next.push(Slot::existing(descendant_route));
                        }
                    }
                } else {
                    match_step(value, route, step, &mut next);
                }
            }
            slots = next;
        }
        match slots.len() {
            0 => Ok(None),
            1 => Ok(slots.into_iter().next()),
            count => Err(ambiguous(&self.text, count)),
        }
    }

    /// Resolves a concrete write address, allowing only the final step to be
    /// missing (`LensConcrete#concrete_target`).
    fn concrete_target(&self, root: &Value) -> Result<Slot, LensError> {
        let last_index = self.steps.len().saturating_sub(1);
        let mut current = vec![Slot::existing(Vec::new())];
        for (index, step) in self.steps.iter().enumerate() {
            let allow_missing = index == last_index;
            let mut next: Vec<Slot> = Vec::new();
            for slot in &current {
                let Some(route) = slot.existing_route() else {
                    continue;
                };
                let Some(value) = route_get(root, route) else {
                    continue;
                };
                concrete_step_matches(value, route, step, allow_missing, &mut next);
            }
            if next.is_empty() {
                return Err(missing_address(&self.text));
            }
            current = next;
        }
        match current.len() {
            0 => Err(missing_address(&self.text)),
            1 => Ok(current.into_iter().next().expect("single slot")),
            count => Err(ambiguous(&self.text, count)),
        }
    }

    fn locate_for_write(&self, root: &Value) -> Result<Slot, LensError> {
        if self.dynamic() {
            self.locate(root)?.ok_or_else(|| missing_node(&self.text))
        } else {
            self.concrete_target(root)
        }
    }

    fn locate_existing(&self, root: &Value) -> Result<Vec<Route>, LensError> {
        match self.locate(root)? {
            Some(Slot::Existing { route }) => Ok(route),
            Some(_) => Err(missing_node(&self.text)),
            None => Err(missing_node(&self.text)),
        }
    }

    /// Reads the value at the path. Returns `None` when nothing matches and
    /// refuses when more than one node matches.
    pub fn get(&self, root: &Value) -> Result<Option<Value>, LensError> {
        match self.locate(root)? {
            Some(Slot::Existing { route }) => Ok(route_get(root, &route).cloned()),
            Some(_) => Ok(None),
            None => Ok(None),
        }
    }

    /// Replaces the value at the path, creating a missing final object key or
    /// appending at an array's end. Returns the written value.
    pub fn put(&self, root: &mut Value, value: Value) -> Result<Value, LensError> {
        let slot = self.locate_for_write(root)?;
        match slot {
            Slot::Existing { route } => {
                let target = route_get_mut(root, &route).ok_or_else(|| missing_node(&self.text))?;
                *target = value.clone();
            }
            Slot::MissingKey { parent, key } => {
                let container =
                    route_get_mut(root, &parent).ok_or_else(|| missing_node(&self.text))?;
                match container {
                    Value::Object(map) => {
                        map.insert(key, value.clone());
                    }
                    _ => {
                        return Err(LensError::new(
                            LensErrorKind::Write,
                            format!("cannot write path {}: unsupported container", self.text),
                        ));
                    }
                }
            }
            Slot::MissingAppend { parent, index } => {
                let container =
                    route_get_mut(root, &parent).ok_or_else(|| missing_node(&self.text))?;
                match container {
                    Value::Array(items) if index == items.len() => items.push(value.clone()),
                    Value::Array(items) => {
                        return Err(LensError::new(
                            LensErrorKind::Write,
                            format!(
                                "path {} insert index {index} out of bounds (0..{})",
                                self.text,
                                items.len()
                            ),
                        ));
                    }
                    _ => {
                        return Err(LensError::new(
                            LensErrorKind::Write,
                            format!("cannot write path {}: unsupported container", self.text),
                        ));
                    }
                }
            }
        }
        Ok(value)
    }

    /// Removes the addressed value (object key or array element) and returns
    /// it. Missing addresses refuse rather than deleting silently.
    pub fn delete(&self, root: &mut Value) -> Result<Value, LensError> {
        let route = self.locate_existing(root)?;
        let (last, parent_route) = route.split_last().ok_or_else(|| missing_node(&self.text))?;
        let parent = route_get_mut(root, parent_route).ok_or_else(|| missing_node(&self.text))?;
        match (parent, last) {
            (Value::Object(map), Route::Key(key)) => {
                map.remove(key).ok_or_else(|| missing_node(&self.text))
            }
            (Value::Array(items), Route::Index(index)) if *index < items.len() => {
                Ok(items.remove(*index))
            }
            _ => Err(LensError::new(
                LensErrorKind::Write,
                format!("cannot delete path {}: unsupported container", self.text),
            )),
        }
    }

    /// Inserts `value` into the collection at the path: appended when `at` is
    /// `None`, otherwise inserted at the given index (`0..=len`).
    pub fn insert(&self, root: &mut Value, value: Value, at: Option<i64>) -> Result<(), LensError> {
        let route = self.locate_existing(root)?;
        let collection = route_get_mut(root, &route).ok_or_else(|| missing_node(&self.text))?;
        let Value::Array(items) = collection else {
            return Err(LensError::new(
                LensErrorKind::Write,
                format!("path {} does not address a collection", self.text),
            ));
        };
        match at {
            None => {
                items.push(value);
                Ok(())
            }
            Some(index) => {
                let out_of_bounds = index < 0 || (index as usize) > items.len();
                if out_of_bounds {
                    return Err(LensError::new(
                        LensErrorKind::Write,
                        format!(
                            "path {} insert index {index} out of bounds (0..{})",
                            self.text,
                            items.len()
                        ),
                    ));
                }
                items.insert(index as usize, value);
                Ok(())
            }
        }
    }

    /// Appends `value` to the collection at the path (`Lens#append`).
    pub fn append(&self, root: &mut Value, value: Value) -> Result<(), LensError> {
        self.insert(root, value, None)
    }

    /// Shallow-merges an object `value` into the object at the path
    /// (`Lens#merge`).
    pub fn merge(&self, root: &mut Value, value: Value) -> Result<(), LensError> {
        let route = self.locate_existing(root)?;
        let target = route_get_mut(root, &route).ok_or_else(|| missing_node(&self.text))?;
        match (target, value) {
            (Value::Object(map), Value::Object(incoming)) => {
                for (key, item) in incoming.into_entries() {
                    map.insert(key, item);
                }
                Ok(())
            }
            (current, incoming) => Err(LensError::new(
                LensErrorKind::Write,
                format!(
                    "cannot merge {} into {} at path {}",
                    value_kind(&incoming),
                    value_kind(&*current),
                    self.text
                ),
            )),
        }
    }
}

/// A lens bound to a mutable neutral root (Ruby `Lutaml::Path::View`).
///
/// A view reads, replaces, deletes, inserts into and merges into the addressed
/// location through its root; `at` projects a subview bound to the same root.
pub struct View<'a> {
    root: &'a mut Value,
    lens: Lens,
}

impl<'a> View<'a> {
    /// Binds a view to `root` at `path`.
    pub fn new(root: &'a mut Value, path: &str) -> Result<Self, GraphError> {
        Ok(Self {
            root,
            lens: Lens::compile(path)?,
        })
    }

    /// Binds a view to a compiled lens.
    pub fn with_lens(root: &'a mut Value, lens: Lens) -> Self {
        Self { root, lens }
    }

    /// The compiled lens behind this view.
    pub fn lens(&self) -> &Lens {
        &self.lens
    }

    /// The normalized path address (`View#path`).
    pub fn path(&self) -> &str {
        self.lens.text()
    }

    /// The value at the addressed path (`View#value`).
    pub fn value(&self) -> Result<Option<Value>, LensError> {
        self.lens.get(self.root)
    }

    /// Replaces the addressed value and returns it (`View#set`).
    pub fn set(&mut self, value: Value) -> Result<Value, LensError> {
        self.lens.put(self.root, value)
    }

    /// Deletes the addressed value and returns it (`View#delete`).
    pub fn delete(&mut self) -> Result<Value, LensError> {
        self.lens.delete(self.root)
    }

    /// Deletes the element at `index` of the collection addressed by this
    /// view (`View#delete_at`).
    pub fn delete_at(&mut self, index: i64) -> Result<Value, LensError> {
        let mut sub = self
            .at(&index.to_string())
            .map_err(|error| LensError::new(LensErrorKind::Write, error.to_string()))?;
        sub.delete()
    }

    /// Inserts `value` into the addressed collection, optionally at `at`
    /// (`View#insert`).
    pub fn insert(&mut self, value: Value, at: Option<i64>) -> Result<(), LensError> {
        self.lens.insert(self.root, value, at)
    }

    /// Inserts `value` at `index` in the addressed collection (`View#insert_at`).
    pub fn insert_at(&mut self, index: i64, value: Value) -> Result<(), LensError> {
        self.lens.insert(self.root, value, Some(index))
    }

    /// Appends `value` to the addressed collection (`View#append`).
    pub fn append(&mut self, value: Value) -> Result<(), LensError> {
        self.lens.append(self.root, value)
    }

    /// Alias of [`View::append`] (`View#push`).
    pub fn push(&mut self, value: Value) -> Result<(), LensError> {
        self.lens.append(self.root, value)
    }

    /// Shallow-merges an object into the addressed object (`View#merge`).
    pub fn merge(&mut self, value: Value) -> Result<(), LensError> {
        self.lens.merge(self.root, value)
    }

    /// A subview addressed by `path` relative to this view, bound to the same
    /// root (`View#at`).
    pub fn at<'b>(&'b mut self, path: &str) -> Result<View<'b>, GraphError> {
        let sub = Lens::compile(path)?;
        let joined = self.lens.join(&sub);
        Ok(View {
            root: &mut *self.root,
            lens: joined,
        })
    }
}
