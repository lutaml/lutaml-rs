//! Trivia capture side channel (card 06, Q1 option (c)).
//!
//! Parsanol's capture-mode skip rules (`skip = trivia capture: comments`)
//! record comment-shaped trivia units on the next successful `Named`
//! capture under a `comments:` key in the parse tree. The bindings wire
//! deliberately ignores those non-bound captures, so the lens layer
//! exposes them as a second return channel: `parse_with_trivia` returns
//! `(bound_map, trivia)`, and the writer takes both.
//!
//! The captured spans carry the text, its byte source range, and its kind
//! (the label from the skip capture's rule map, e.g. `line_comment` /
//! `block_comment`). Anchors are model-node identities derived from the
//! artifact's bindings — [`TriviaAnchor::attribute`] names the bound
//! attribute, [`TriviaAnchor::identity_field`] / `identity_value` carry
//! the node's stable key (for example a setting's key), and
//! [`TriviaAnchor::index`] is the parse-time occurrence fallback. Raw
//! source offsets are never anchors.
//!
//! # Upstream boundary
//!
//! parsanol 1.8.14 captures trivia into the raw derivation and serializes
//! the attached `comments:` units in `parse_shape` (text plus source
//! slice metadata), which is the surface this module consumes. It does
//! not yet expose a dedicated structured capture API (`parse_with_trivia`
//! / captured-span accessor, parsanol-rs#172) or a trivia channel on
//! `render_templates` (parsanol-rs#915), and the incremental re-anchor
//! tier is parsanol-rs#798. The extraction and verbatim re-anchor writer
//! here are the lens-level fallback until those land; they are gated on
//! the `grammar` feature.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// A byte range into the parsed source text (`start` inclusive, `end`
/// exclusive).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceRange {
    /// Byte offset of the first captured byte.
    pub start: usize,
    /// Byte offset one past the last captured byte.
    pub end: usize,
}

impl SourceRange {
    /// Build a range.
    pub fn new(start: usize, end: usize) -> Self {
        Self { start, end }
    }

    /// Length of the range in bytes.
    pub fn len(&self) -> usize {
        self.end.saturating_sub(self.start)
    }

    /// Whether the range is empty.
    pub fn is_empty(&self) -> bool {
        self.start >= self.end
    }
}

/// The model-node identity a trivia span precedes.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TriviaAnchor {
    /// The bound top-level attribute the anchored node belongs to, when a
    /// binding maps the capture (for example `settings`).
    pub attribute: Option<String>,
    /// The item field that identifies the anchored node stably (for
    /// example `key` for an INI setting).
    pub identity_field: Option<String>,
    /// The identity field's value at parse time (for example `debug`).
    pub identity_value: Option<String>,
    /// The parse-time occurrence index of the node inside its attribute's
    /// collection.
    pub index: Option<usize>,
    /// The raw parse-tree capture path, informational and origin only.
    pub capture_path: Vec<String>,
}

impl TriviaAnchor {
    /// A short human-readable label (`settings[key="debug"]`, or the
    /// capture path when no binding mapped the node).
    pub fn label(&self) -> String {
        match (&self.attribute, &self.identity_field, &self.identity_value) {
            (Some(attribute), Some(field), Some(value)) => {
                format!("{attribute}[{field}={value:?}]")
            }
            (Some(attribute), _, _) => match self.index {
                Some(index) => format!("{attribute}[{index}]"),
                None => attribute.clone(),
            },
            _ if !self.capture_path.is_empty() => self.capture_path.join("."),
            _ => "<root>".to_string(),
        }
    }

    /// Whether this anchor names a bound attribute node.
    pub fn is_model_anchor(&self) -> bool {
        self.attribute.is_some()
    }
}

/// One captured trivia span (a comment unit from a capture-mode skip
/// rule).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TriviaSpan {
    /// The captured text, verbatim.
    pub text: String,
    /// The capture label declared by the skip capture rule map
    /// (`line_comment`, `block_comment`, …).
    pub kind: String,
    /// The span's byte range in the source input.
    pub range: SourceRange,
    /// The model-node identity the span precedes.
    pub anchor: TriviaAnchor,
    /// The source line terminator immediately following the captured
    /// span (empty when the span is inline or at end of input). Kept
    /// separate from `text` so the captured text stays exactly what the
    /// parser recorded while the writer preserves the source layout.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub line_ending: String,
}

impl TriviaSpan {
    /// Build a trivia span.
    pub fn new(
        text: impl Into<String>,
        kind: impl Into<String>,
        range: SourceRange,
        anchor: TriviaAnchor,
    ) -> Self {
        Self {
            text: text.into(),
            kind: kind.into(),
            range,
            anchor,
            line_ending: String::new(),
        }
    }

    /// The one-based line and column of the span start, counted the way
    /// parsanol's slice wire counts them (columns count characters).
    pub fn line_column(&self, input: &str) -> (usize, usize) {
        line_column(input, self.range.start)
    }
}

/// One-based line and character column at a byte offset.
pub fn line_column(input: &str, offset: usize) -> (usize, usize) {
    let mut offset = offset.min(input.len());
    while offset > 0 && !input.is_char_boundary(offset) {
        offset -= 1;
    }
    let before = &input[..offset];
    let line = before.matches('\n').count() + 1;
    let tail = match before.rfind('\n') {
        Some(index) => &before[index + 1..],
        None => before,
    };
    (line, tail.chars().count() + 1)
}

/// Binding metadata derived from an artifact's binding list.
struct BindingField {
    capture: String,
    attribute: String,
    field: Option<String>,
    is_array: bool,
}

fn binding_fields(bindings: &[Value]) -> Vec<BindingField> {
    let mut fields = Vec::new();
    for binding in bindings {
        let Some(object) = binding.as_object() else {
            continue;
        };
        let capture = object
            .get("capture")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let path = object
            .get("path")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if path.is_empty() {
            continue;
        }
        if let Some((prefix, rest)) = path.split_once("[]") {
            let attribute = prefix.to_string();
            let field = rest
                .trim_start_matches('.')
                .split('.')
                .next()
                .filter(|field| !field.is_empty())
                .map(str::to_string);
            fields.push(BindingField {
                capture,
                attribute,
                field,
                is_array: true,
            });
        } else {
            let (attribute, field) = match path.split_once('.') {
                Some((attribute, rest)) => (
                    attribute.to_string(),
                    Some(rest.split('.').next().unwrap_or(rest).to_string()),
                ),
                None => (path.to_string(), None),
            };
            fields.push(BindingField {
                capture,
                attribute,
                field,
                is_array: false,
            });
        }
    }
    fields
}

/// The keys of a parsanol wire capture leaf, matching the bindings
/// engine's `LEAF_KEYS`: a subtree with any other key is a group even
/// when one of its captures is named `value` (for example an INI
/// setting subtree `{key: <leaf>, value: <leaf>}`).
const LEAF_KEYS: [&str; 5] = ["value", "line", "column", "offset", "length"];

fn is_slice_leaf(value: &Value) -> bool {
    value.as_object().is_some_and(|object| {
        object.contains_key("value") && object.keys().all(|key| LEAF_KEYS.contains(&key.as_str()))
    })
}

fn scalar_text(value: &Value) -> Option<String> {
    if is_slice_leaf(value) {
        return value.get("value").and_then(scalar_text);
    }
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(flag) => Some(flag.to_string()),
        _ => None,
    }
}

/// Walk the shape BFS in the same order as parsanol's capture collector,
/// recording the occurrence ordinal of every `(capture, pointer)` value.
fn capture_occurrences(shape: &Value) -> std::collections::HashMap<(String, String), usize> {
    use std::collections::{HashMap, VecDeque};
    let mut occurrences = HashMap::new();
    let mut counters: HashMap<String, usize> = HashMap::new();
    let mut queue: VecDeque<(String, &Value)> = VecDeque::new();
    queue.push_back((String::new(), shape));
    while let Some((pointer, node)) = queue.pop_front() {
        match node {
            Value::Object(object) => {
                for (key, value) in object {
                    let child_pointer = format!("{pointer}/{}", escape_pointer(key));
                    let ordinal = counters.entry(key.clone()).or_insert(0);
                    occurrences.insert((key.clone(), child_pointer.clone()), *ordinal);
                    *ordinal += 1;
                    if !is_slice_leaf(value) {
                        queue.push_back((child_pointer, value));
                    }
                }
            }
            Value::Array(items) => {
                for (index, item) in items.iter().enumerate() {
                    queue.push_back((format!("{pointer}/{index}"), item));
                }
            }
            _ => {}
        }
    }
    occurrences
}

fn escape_pointer(key: &str) -> String {
    key.replace('~', "~0").replace('/', "~1")
}

/// Find the first `(capture, field, pointer, scalar)` binding capture in a
/// subtree, in object insertion order.
fn find_binding_capture(
    value: &Value,
    pointer: &str,
    fields_by_capture: &std::collections::HashMap<&str, Vec<&BindingField>>,
    out: &mut Vec<(String, String, String)>,
) {
    match value {
        Value::Object(object) => {
            if is_slice_leaf(value) {
                return;
            }
            for (key, child) in object {
                if key == "comments" {
                    continue;
                }
                let child_pointer = format!("{pointer}/{}", escape_pointer(key));
                if fields_by_capture.contains_key(key.as_str()) {
                    if let Some(text) = scalar_text(child) {
                        out.push((key.clone(), child_pointer.clone(), text));
                    }
                }
                if !is_slice_leaf(child) {
                    find_binding_capture(child, &child_pointer, fields_by_capture, out);
                }
            }
        }
        Value::Array(items) => {
            for (index, item) in items.iter().enumerate() {
                find_binding_capture(item, &format!("{pointer}/{index}"), fields_by_capture, out);
            }
        }
        _ => {}
    }
}

/// Extract captured trivia spans from a parsanol-shape tree.
///
/// `bindings` is the artifact's binding list for the parsed entry; it is
/// used to derive model-node anchors. When a comment is not covered by a
/// binding, the anchor falls back to the raw capture path.
pub fn extract_trivia(shape: &Value, bindings: &[Value], input: &str) -> Vec<TriviaSpan> {
    let fields = binding_fields(bindings);
    let mut fields_by_capture: std::collections::HashMap<&str, Vec<&BindingField>> =
        std::collections::HashMap::new();
    for field in &fields {
        fields_by_capture
            .entry(field.capture.as_str())
            .or_default()
            .push(field);
    }
    let occurrences = capture_occurrences(shape);
    let mut spans = Vec::new();
    let mut capture_path = Vec::new();
    walk_shape(
        shape,
        "",
        &mut capture_path,
        &fields,
        &fields_by_capture,
        &occurrences,
        &mut spans,
        input,
    );
    spans
}

#[allow(clippy::too_many_arguments)]
fn walk_shape(
    value: &Value,
    pointer: &str,
    capture_path: &mut Vec<String>,
    fields: &[BindingField],
    fields_by_capture: &std::collections::HashMap<&str, Vec<&BindingField>>,
    occurrences: &std::collections::HashMap<(String, String), usize>,
    spans: &mut Vec<TriviaSpan>,
    input: &str,
) {
    match value {
        Value::Object(object) => {
            if is_slice_leaf(value) {
                return;
            }
            if let Some(Value::Array(units)) = object.get("comments") {
                let sibling_keys: Vec<&str> = object
                    .keys()
                    .filter(|key| key.as_str() != "comments")
                    .map(String::as_str)
                    .collect();
                let mut anchor_path = capture_path.clone();
                if anchor_path.is_empty() {
                    anchor_path.extend(sibling_keys.iter().map(|key| key.to_string()));
                }
                let anchor = resolve_anchor(
                    value,
                    pointer,
                    fields,
                    fields_by_capture,
                    occurrences,
                    &anchor_path,
                );
                for unit in units {
                    if let Some(span) = parse_comment_unit(unit, &anchor, input) {
                        spans.push(span);
                    }
                }
            }
            for (key, child) in object {
                if key == "comments" {
                    continue;
                }
                let child_pointer = format!("{pointer}/{}", escape_pointer(key));
                let pushed = !is_slice_leaf(child);
                if pushed {
                    capture_path.push(key.clone());
                }
                walk_shape(
                    child,
                    &child_pointer,
                    capture_path,
                    fields,
                    fields_by_capture,
                    occurrences,
                    spans,
                    input,
                );
                if pushed {
                    capture_path.pop();
                }
            }
        }
        Value::Array(items) => {
            for (index, item) in items.iter().enumerate() {
                walk_shape(
                    item,
                    &format!("{pointer}/{index}"),
                    capture_path,
                    fields,
                    fields_by_capture,
                    occurrences,
                    spans,
                    input,
                );
            }
        }
        _ => {}
    }
}

fn resolve_anchor(
    object: &Value,
    pointer: &str,
    fields: &[BindingField],
    fields_by_capture: &std::collections::HashMap<&str, Vec<&BindingField>>,
    occurrences: &std::collections::HashMap<(String, String), usize>,
    capture_path: &[String],
) -> TriviaAnchor {
    let mut matches = Vec::new();
    find_binding_capture(object, pointer, fields_by_capture, &mut matches);

    // Choose the first attribute in binding order that has a capture in
    // the anchored subtree.
    let attribute_match = fields
        .iter()
        .find(|field| {
            matches
                .iter()
                .any(|(capture, _, _)| capture == &field.capture)
        })
        .map(|field| field.attribute.clone());

    let mut anchor = TriviaAnchor {
        attribute: attribute_match,
        identity_field: None,
        identity_value: None,
        index: None,
        capture_path: capture_path.to_vec(),
    };
    let Some(attribute) = anchor.attribute.clone() else {
        return anchor;
    };

    // Prefer the first field-bearing binding of the attribute that
    // appears in the anchored subtree as the stable identity.
    let identity = fields
        .iter()
        .filter(|field| field.attribute == attribute && field.is_array)
        .find_map(|field| {
            matches
                .iter()
                .find(|(capture, _, _)| capture == &field.capture)
                .map(|(capture, ptr, text)| {
                    (
                        field.field.clone(),
                        capture.clone(),
                        ptr.clone(),
                        text.clone(),
                    )
                })
        });
    if let Some((field, capture, ptr, text)) = identity {
        anchor.identity_field = field;
        anchor.identity_value = Some(text);
        anchor.index = occurrences.get(&(capture, ptr)).copied();
    }
    anchor
}

fn parse_comment_unit(unit: &Value, anchor: &TriviaAnchor, input: &str) -> Option<TriviaSpan> {
    let object = unit.as_object()?;
    for (kind, body) in object {
        // Tagged repetition markers occasionally remain on raw shapes.
        if kind.starts_with(':') {
            continue;
        }
        let (text, offset) = match body {
            Value::String(text) => (text.clone(), None),
            Value::Object(map) => {
                let text = map
                    .get("value")
                    .and_then(Value::as_str)
                    .map(str::to_string)?;
                let offset = map
                    .get("offset")
                    .and_then(Value::as_u64)
                    .map(|value| value as usize);
                (text, offset)
            }
            _ => continue,
        };
        let start = offset.unwrap_or(0);
        let range = SourceRange::new(start, start + text.len());
        let mut line_ending = String::new();
        if offset.is_some() && input.get(range.start..range.end) == Some(text.as_str()) {
            let tail = &input[range.end..];
            if tail.starts_with("\r\n") {
                line_ending.push_str("\r\n");
            } else if tail.starts_with('\n') || tail.starts_with('\r') {
                line_ending.push_str(&tail[..1]);
            }
        }
        let mut span = TriviaSpan::new(text, kind.clone(), range, anchor.clone());
        span.line_ending = line_ending;
        return Some(span);
    }
    None
}
