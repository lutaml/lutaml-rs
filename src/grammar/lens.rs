//! Native `GrammarLens` execution over the PARG bindings wire.
//!
//! A grammar lens is a bidirectional format defined by a PARG grammar
//! (rung 6, `lutaml/lutaml#1437`):
//!
//! - **Get** — [`GrammarLens::values`] runs `parse_and_bind(entry, input)`
//!   and returns the text-valued bound map. Only the grammar's declared
//!   casts convert values: an uncast or string-binding leaf keeps its
//!   source spelling (`"007"` stays `"007"`).
//! - **Put** — [`GrammarLens::write`] renders a bound value map through the
//!   `put <attr> "<template>"` templates using parsanol's
//!   `render_templates` (parsanol-rs#915 parity). `false` renders
//!   `"false"`, `null` renders empty, and an unmapped attribute or a
//!   template field the captures lack is refused as
//!   [`PutError::MissingTemplate`] / [`PutError::MissingTemplateField`]
//!   (the Ruby `MissingTemplateError` conditions).
//! - **Canonical identity (Law 1)** — [`canonical_json`] and
//!   [`canonical_sha256`] delegate to parsanol's RFC 8785 canonicalizer
//!   (parsanol-rs#924): UTF-16 key order, ECMAScript float spelling.
//! - **String formats & derived fields** — [`GrammarLens::render_string`] /
//!   [`GrammarLens::string_format`] and [`GrammarLens::derive_string`] run
//!   the artifact's `render` and `derive` specs natively.
//! - **Trivia (card 06, option (c))** — [`GrammarLens::parse_with_trivia`]
//!   returns `(bound_map, trivia)` and [`GrammarLens::write_with_trivia`]
//!   takes both, re-anchoring captured comments by model-node identity.

use std::collections::BTreeMap;
use std::fmt;
use std::path::Path;
use std::sync::Arc;

use parsanol::parg::canonical::{canonical_json as jcs_json, CanonicalError};
use parsanol::parg::writer::{render_templates, WriterError};
use serde_json::{Map, Value};

use super::artifact::{ArtifactCache, ArtifactError, GrammarArtifact};
use super::trivia::{extract_trivia, TriviaSpan};
use crate::lml::bounds::{BoundError, LmlSecurityBounds};

/// Refusals of the reverse writer (`put`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PutError {
    /// The value map handed to the writer was not a JSON object.
    NotAnObject,
    /// A bound attribute has no emission template (the Ruby
    /// `MissingTemplateError` for an unmapped attribute).
    MissingTemplate {
        /// Attribute whose value would otherwise be dropped.
        attribute: String,
    },
    /// A template names a field the item's captures do not carry (the
    /// Ruby `MissingTemplateError` for an absent field).
    MissingTemplateField {
        /// Attribute whose template asked for the field.
        attribute: String,
        /// Field name that is not present in the item.
        field: String,
    },
    /// Invalid JSON at a text boundary (kept for parity with parsanol's
    /// writer error shape).
    InvalidJson(String),
}

impl fmt::Display for PutError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PutError::NotAnObject => {
                write!(f, "the values to write must be a JSON object")
            }
            PutError::MissingTemplate { attribute } => {
                write!(f, "no emission template for the attribute '{attribute}'")
            }
            PutError::MissingTemplateField { attribute, field } => {
                write!(
                    f,
                    "the emission template for '{attribute}' references the absent field '{field}'"
                )
            }
            PutError::InvalidJson(message) => write!(f, "{message}"),
        }
    }
}

impl std::error::Error for PutError {}

impl From<WriterError> for PutError {
    fn from(error: WriterError) -> Self {
        match error {
            WriterError::NotAnObject => PutError::NotAnObject,
            WriterError::MissingTemplate { attribute } => PutError::MissingTemplate { attribute },
            WriterError::AbsentField { attribute, field } => {
                PutError::MissingTemplateField { attribute, field }
            }
            WriterError::InvalidJson(message) => PutError::InvalidJson(message),
        }
    }
}

/// Errors raised by grammar-lens operations.
#[derive(Debug)]
pub enum LensError {
    /// Artifact loading/verification failed.
    Artifact(ArtifactError),
    /// The reverse writer refused the value tree.
    Write(PutError),
    /// The canonical JSON gate refused a value (non-finite float).
    Canonical(CanonicalError),
    /// A grammar-spec hook (derive/render) failed.
    Spec(parsanol::PargError),
    /// A grammar-declared security bound was exceeded before materialization.
    Bounds(BoundError),
}

impl fmt::Display for LensError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LensError::Artifact(error) => write!(f, "{error}"),
            LensError::Write(error) => write!(f, "{error}"),
            LensError::Canonical(error) => write!(f, "{error}"),
            LensError::Spec(error) => write!(f, "{error}"),
            LensError::Bounds(error) => write!(f, "{}", error.message()),
        }
    }
}

impl std::error::Error for LensError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            LensError::Artifact(error) => Some(error),
            LensError::Write(error) => Some(error),
            LensError::Canonical(error) => Some(error),
            LensError::Spec(error) => Some(error),
            LensError::Bounds(error) => Some(error),
        }
    }
}

impl From<ArtifactError> for LensError {
    fn from(error: ArtifactError) -> Self {
        LensError::Artifact(error)
    }
}

impl From<PutError> for LensError {
    fn from(error: PutError) -> Self {
        LensError::Write(error)
    }
}

impl From<WriterError> for LensError {
    fn from(error: WriterError) -> Self {
        LensError::Write(PutError::from(error))
    }
}

impl From<CanonicalError> for LensError {
    fn from(error: CanonicalError) -> Self {
        LensError::Canonical(error)
    }
}

impl From<parsanol::PargError> for LensError {
    fn from(error: parsanol::PargError) -> Self {
        LensError::Spec(error)
    }
}

impl From<BoundError> for LensError {
    fn from(error: BoundError) -> Self {
        LensError::Bounds(error)
    }
}

impl LensError {
    /// Whether this is a missing-template refusal (either an unmapped
    /// attribute or a template referencing an absent field).
    pub fn is_missing_template(&self) -> bool {
        matches!(
            self,
            LensError::Write(
                PutError::MissingTemplate { .. } | PutError::MissingTemplateField { .. }
            )
        )
    }

    /// Whether this is an exceeded grammar security bound.
    pub fn is_bounds_violation(&self) -> bool {
        matches!(self, LensError::Bounds(_))
    }

    /// The structured security diagnostic code, when this is a bounds
    /// refusal (`security/LML-S01` ... `security/LML-S05`).
    pub fn bounds_code(&self) -> Option<&'static str> {
        match self {
            LensError::Bounds(bound) => Some(bound.code()),
            _ => None,
        }
    }

    /// Whether the error is a parse failure (`parse_shape` /
    /// `parse_and_bind`).
    pub fn is_parse_failure(&self) -> bool {
        match self {
            LensError::Artifact(ArtifactError::Parsanol(error)) => {
                matches!(
                    error,
                    parsanol::PargError::ParseFailed(_) | parsanol::PargError::ParseWire { .. }
                )
            }
            LensError::Spec(parsanol::PargError::ParseFailed(_))
            | LensError::Spec(parsanol::PargError::ParseWire { .. }) => true,
            _ => false,
        }
    }
}

/// RFC 8785 canonical JSON of a value tree (parsanol's canonicalizer).
pub fn canonical_json(value: &Value) -> Result<String, LensError> {
    jcs_json(value).map_err(LensError::Canonical)
}

/// The lowercase hex sha256 of [`canonical_json`].
pub fn canonical_sha256(value: &Value) -> Result<String, LensError> {
    parsanol::parg::canonical::canonical_sha256(value).map_err(LensError::Canonical)
}

/// A grammar-defined lens: an artifact, an entry, and optional emission
/// templates for the reverse writer.
#[derive(Clone, Debug)]
pub struct GrammarLens {
    format: String,
    entry: String,
    artifact: Arc<GrammarArtifact>,
    templates: BTreeMap<String, String>,
    bounds: LmlSecurityBounds,
}

impl GrammarLens {
    /// Build a lens over an already verified artifact.
    pub fn new(
        format: impl Into<String>,
        artifact: impl Into<Arc<GrammarArtifact>>,
        entry: impl Into<String>,
        templates: BTreeMap<String, String>,
    ) -> Self {
        let artifact = artifact.into();
        let bounds = artifact.security_bounds();
        Self {
            format: format.into(),
            entry: entry.into(),
            artifact,
            templates,
            bounds,
        }
    }

    /// Compile a `.parg` source and build a lens over it.
    pub fn from_source(
        format: impl Into<String>,
        entry: impl Into<String>,
        source: &str,
        templates: BTreeMap<String, String>,
    ) -> Result<Self, LensError> {
        let artifact = GrammarArtifact::from_parg_source(source)?;
        Ok(Self::new(format, Arc::new(artifact), entry, templates))
    }

    /// Load a grammar (`.parg`, sealed `.json`, or packed `.pargc`) from a
    /// path through the process-wide cache and build a lens over it.
    pub fn from_path(
        format: impl Into<String>,
        entry: impl Into<String>,
        path: impl AsRef<Path>,
        templates: BTreeMap<String, String>,
    ) -> Result<Self, LensError> {
        let artifact = ArtifactCache::global().load_path(path)?;
        Ok(Self::new(format, artifact, entry, templates))
    }

    /// The lens's format name.
    pub fn format(&self) -> &str {
        &self.format
    }

    /// The artifact entry this lens parses.
    pub fn entry(&self) -> &str {
        &self.entry
    }

    /// The verified artifact backing the lens.
    pub fn artifact(&self) -> &Arc<GrammarArtifact> {
        &self.artifact
    }

    /// The emission templates keyed by bound attribute.
    pub fn templates(&self) -> &BTreeMap<String, String> {
        &self.templates
    }

    /// The constrained-generation descriptor derived from this lens's
    /// verified artifact and entry.
    pub fn constraint_descriptor(
        &self,
    ) -> Result<super::constrained::ConstraintDescriptor, super::constrained::ConstraintError> {
        super::constrained::ConstraintDescriptor::from_artifact(&self.artifact, &self.entry)
    }

    /// A constrained generator over the same verified artifact entry this
    /// lens parses with (the shared grammar semantics, bindings, and
    /// canonical identity).
    pub fn constrained_decoder(
        &self,
    ) -> Result<super::constrained::ConstrainedDecoder, super::constrained::ConstraintError> {
        super::constrained::ConstrainedDecoder::new(self.artifact.clone(), &self.entry)
    }

    /// Whether the lens carries emission templates.
    pub fn writer_available(&self) -> bool {
        !self.templates.is_empty()
    }

    /// The effective grammar security bounds enforced by this lens.
    pub fn bounds(&self) -> &LmlSecurityBounds {
        &self.bounds
    }

    /// Override the effective grammar security bounds (per-grammar overrides
    /// declared in the LML `grammar` block).
    pub fn with_bounds(mut self, bounds: LmlSecurityBounds) -> Self {
        self.bounds = bounds;
        self
    }

    fn check_shape_bounds(&self, shape: &Value) -> Result<(), LensError> {
        self.bounds
            .check_json_tree(shape)
            .map_err(LensError::Bounds)
    }

    fn check_bound_bounds(&self, bound: &Value) -> Result<(), LensError> {
        self.bounds
            .check_json_tree(bound)
            .map_err(LensError::Bounds)?;
        self.bounds
            .check_json_walker(bound)
            .map_err(LensError::Bounds)
    }

    fn bounded_values(&self, input: &str) -> Result<Value, LensError> {
        self.bounds.check_input(input).map_err(LensError::Bounds)?;
        let shape = self.artifact.parse_shape(&self.entry, input)?;
        self.check_shape_bounds(&shape)?;
        let bound = self.artifact.apply_bindings(&self.entry, &shape)?;
        self.check_bound_bounds(&bound)?;
        Ok(bound)
    }

    /// **Get:** parse `input` and return the text-valued bound map. Input
    /// bytes, the parse shape tree, and the bound value tree are checked
    /// against the grammar's security bounds before materialization.
    pub fn values(&self, input: &str) -> Result<Value, LensError> {
        self.bounded_values(input)
    }

    /// Alias for [`Self::values`].
    pub fn parse_and_bind(&self, input: &str) -> Result<Value, LensError> {
        self.values(input)
    }

    /// The parse tree the bindings consume for `input`.
    pub fn parse_shape(&self, input: &str) -> Result<Value, LensError> {
        self.bounds.check_input(input).map_err(LensError::Bounds)?;
        let shape = self.artifact.parse_shape(&self.entry, input)?;
        self.check_shape_bounds(&shape)?;
        Ok(shape)
    }

    /// **Put:** render a bound value map through the emission templates.
    pub fn write(&self, values: &Value) -> Result<String, LensError> {
        render_templates(values, &self.templates)
            .map_err(PutError::from)
            .map_err(LensError::from)
    }

    /// Canonical JSON of a value tree.
    pub fn canonical_json(&self, value: &Value) -> Result<String, LensError> {
        canonical_json(value)
    }

    /// `sha256(JCS(value tree))`.
    pub fn canonical_sha256(&self, value: &Value) -> Result<String, LensError> {
        canonical_sha256(value)
    }

    /// Evaluate a named derive spec against a bound map.
    pub fn derive(&self, name: &str, bound: &Value) -> Result<String, LensError> {
        self.artifact.derive(name, bound).map_err(LensError::from)
    }

    /// Parse, bind, and evaluate a derive spec in one step.
    pub fn derive_string(&self, input: &str, name: &str) -> Result<String, LensError> {
        let bound = self.bounded_values(input)?;
        self.artifact.derive(name, &bound).map_err(LensError::from)
    }

    /// Parse, bind, and render a named render variant (the
    /// `string_format` hook).
    pub fn render_string(&self, input: &str, variant: &str) -> Result<String, LensError> {
        let bound = self.bounded_values(input)?;
        self.render_bound(variant, &bound)
    }

    /// Alias for [`Self::render_string`], the grammar-backed
    /// `string_format` hook.
    pub fn string_format(&self, input: &str, variant: &str) -> Result<String, LensError> {
        self.render_string(input, variant)
    }

    /// Render a named render variant against an already-bound map.
    pub fn render_bound(&self, variant: &str, bound: &Value) -> Result<String, LensError> {
        parsanol::parg::render::apply(self.artifact.render_spec(), variant, bound)
            .map_err(LensError::from)
    }

    /// **Option (c) parse:** return `(bound_map, trivia)`. The bound map
    /// is identical to [`Self::values`]; trivia carries every captured
    /// skip-comment span with its source range, kind, and model-node
    /// anchor.
    pub fn parse_with_trivia(&self, input: &str) -> Result<(Value, Vec<TriviaSpan>), LensError> {
        self.bounds.check_input(input).map_err(LensError::Bounds)?;
        let shape = self.artifact.parse_shape(&self.entry, input)?;
        self.check_shape_bounds(&shape)?;
        let bound = self.artifact.apply_bindings(&self.entry, &shape)?;
        self.check_bound_bounds(&bound)?;
        let trivia = extract_trivia(&shape, self.artifact.bindings(&self.entry), input);
        Ok((bound, trivia))
    }

    /// **Option (c) write:** render `values` through the emission
    /// templates, re-emitting each trivia span verbatim before its
    /// re-anchored model node.
    ///
    /// Re-anchoring matches the span's identity field/value first (so a
    /// reordered collection keeps each comment with its node), then falls
    /// back to the parse-time index. Spans whose anchor item no longer
    /// exists are emitted before their attribute; spans whose anchor
    /// attribute no longer exists are appended at the end in their
    /// original order, so comments survive an edit that removes their
    /// node.
    pub fn write_with_trivia(
        &self,
        values: &Value,
        trivia: &[TriviaSpan],
    ) -> Result<String, LensError> {
        if trivia.is_empty() {
            return self.write(values);
        }
        let map = values
            .as_object()
            .ok_or(LensError::Write(PutError::NotAnObject))?;

        let mut by_attribute: BTreeMap<&str, Vec<(usize, &TriviaSpan)>> = BTreeMap::new();
        for (index, span) in trivia.iter().enumerate() {
            if let Some(attribute) = span.anchor.attribute.as_deref() {
                by_attribute
                    .entry(attribute)
                    .or_default()
                    .push((index, span));
            }
        }
        let mut emitted = vec![false; trivia.len()];
        let mut out = String::new();

        for (attribute, value) in map {
            self.templates.get(attribute).ok_or_else(|| {
                LensError::Write(PutError::MissingTemplate {
                    attribute: attribute.clone(),
                })
            })?;
            let spans = by_attribute.remove(attribute.as_str()).unwrap_or_default();
            let mut attribute_prefix = Vec::new();
            let mut item_prefix: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
            let items = value.as_array();

            for (original_index, span) in spans {
                let target = anchor_target(&span.anchor, items);
                match target {
                    Some(index) => item_prefix.entry(index).or_default().push(original_index),
                    None => attribute_prefix.push(original_index),
                }
            }

            for index in attribute_prefix {
                emit_trivia(&mut out, &trivia[index]);
                emitted[index] = true;
            }

            if let Some(items) = items {
                for (index, item) in items.iter().enumerate() {
                    if let Some(indices) = item_prefix.remove(&index) {
                        for span_index in indices {
                            emit_trivia(&mut out, &trivia[span_index]);
                            emitted[span_index] = true;
                        }
                    }
                    out.push_str(&render_item(attribute, item, &self.templates)?);
                }
                // Anchors that point past the (possibly shortened) array
                // survive at the end.
            } else {
                out.push_str(&self.write_single(attribute, value)?);
            }
        }

        for (index, span) in trivia.iter().enumerate() {
            if !emitted[index] {
                emit_trivia(&mut out, span);
            }
        }
        Ok(out)
    }

    fn write_single(&self, attribute: &str, value: &Value) -> Result<String, LensError> {
        let mut object = Map::new();
        object.insert(attribute.to_string(), value.clone());
        Ok(render_templates(&Value::Object(object), &self.templates)?)
    }
}

fn emit_trivia(out: &mut String, span: &TriviaSpan) {
    out.push_str(&span.text);
    out.push_str(&span.line_ending);
}

fn render_item(
    attribute: &str,
    item: &Value,
    templates: &BTreeMap<String, String>,
) -> Result<String, LensError> {
    // Wrapping the item in a one-element array goes through parsanol's
    // per-item render path, preserving its exact field/absent/null rules.
    let mut object = Map::new();
    object.insert(attribute.to_string(), Value::Array(vec![item.clone()]));
    Ok(render_templates(&Value::Object(object), templates)?)
}

fn scalar_match(value: &Value, expected: &str) -> bool {
    match value {
        Value::String(text) => text == expected,
        Value::Number(number) => number.to_string() == expected,
        Value::Bool(flag) => flag.to_string() == expected,
        Value::Object(object) => object
            .get("value")
            .is_some_and(|value| scalar_match(value, expected)),
        _ => false,
    }
}

fn anchor_target(
    anchor: &super::trivia::TriviaAnchor,
    items: Option<&Vec<Value>>,
) -> Option<usize> {
    let items = items?;
    if let (Some(field), Some(expected)) = (&anchor.identity_field, &anchor.identity_value) {
        if let Some(index) = items.iter().position(|item| {
            item.as_object()
                .and_then(|object| object.get(field))
                .is_some_and(|value| scalar_match(value, expected))
        }) {
            return Some(index);
        }
    }
    if let Some(index) = anchor.index {
        if index < items.len() {
            return Some(index);
        }
    }
    None
}
