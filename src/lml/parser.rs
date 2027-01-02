//! Native LML parser boundary over the sealed LML PARG artifact.
//!
//! The LML language grammar lives in `lutaml`'s
//! `lib/lutaml/lml/grammar/lml.parg` and its compiled sealed artifact
//! (`lml.artifact.json`, entry `diagram`). This module wires the parser
//! boundary: it loads that sealed artifact through
//! [`crate::grammar::artifact`], runs parsanol's native parser over the
//! input, and emits structured [`Diagnostic`] records matching the Ruby
//! `Lutaml::Lml::Diagnostic` catalog (codes, severities, remedies).
//!
//! The pre-parse block-comment validation mirrors the Ruby
//! `Lutaml::Lml::Preprocessor` (`parse/LML-002`) because the grammar's
//! trivia would otherwise reject the text with an unrelated
//! expected-token failure.
//!
//! What this boundary deliberately does not do: the parsed result is the
//! parsanol shape tree. Transforming that tree into the document graph
//! (`Lutaml::Lml::Document`) is done by the native parser and runtime; the
//! `include <path>` / `require <path>` splice with cycle detection,
//! flat-namespace collision diagnostics and the per-file SHA-256 manifest is
//! implemented by [`crate::lml::include`] on the document graph.
//!
//! Upstream requirement: the sealed `lml.artifact.json` (or its packed
//! `.pargc` carrier) is not embedded in this crate. Callers supply its
//! path or bytes; a native LML parse with no artifact is refused, not
//! approximated.

#![allow(clippy::result_large_err)] // Diagnostic is the serializable Ruby-parity record.

use std::fmt;
use std::path::Path;
use std::sync::Arc;

use parsanol::batch::{
    BatchError, BatchGrammar, FlatDecodeError, FlatEvent, FlatTree,
};
use parsanol::portable::ParseError;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::grammar::artifact::{ArtifactCache, ArtifactError, GrammarArtifact};

use super::bounds::{BoundError, BoundKind, LmlSecurityBounds};

/// The entry point of the sealed LML grammar artifact.
pub const LML_ENTRY: &str = "diagram";

/// One diagnostic record: code, severity, source location, message, and
/// remedy, mirroring `Lutaml::Lml::Diagnostic`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Diagnostic {
    /// Namespaced diagnostic code (for example `parse/LML-001`).
    pub code: String,
    /// `"error"` or `"warning"`.
    pub severity: String,
    /// Source file, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    /// One-based line, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<usize>,
    /// One-based column, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub column: Option<usize>,
    /// Span length, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub length: Option<usize>,
    /// Human-readable message.
    pub message: String,
    /// Suggested remedy from the catalog.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remedy: Option<String>,
}

/// The Ruby `Lutaml::Lml::Diagnostic::CODES` catalog, (code, severity,
/// remedy) in declaration order.
pub const DIAGNOSTIC_CODES: &[(&str, &str, &str)] = &[
    (
        "parse/LML-001",
        "error",
        "Fix the syntax at the reported position.",
    ),
    (
        "parse/LML-002",
        "error",
        "Terminate the block comment with */.",
    ),
    (
        "parse/LML-003",
        "error",
        "Check the include path and the included file.",
    ),
    (
        "transfer/LML-T01",
        "error",
        "Pass a well-formed LML document in the transfer syntax (JSON, YAML, or XML) that declares the LML document root.",
    ),
    (
        "validation/LML-V01",
        "error",
        "Rename or remove the duplicate definition.",
    ),
    (
        "validation/LML-V02",
        "error",
        "Rename or remove the duplicate attribute.",
    ),
    (
        "validation/LML-V03",
        "error",
        "Populate the mandatory attribute on the instance.",
    ),
    (
        "validation/LML-V04",
        "error",
        "Use a value matching the declared primitive type.",
    ),
    (
        "validation/LML-V05",
        "error",
        "Use one of the values declared for the attribute.",
    ),
    (
        "validation/LML-V06",
        "error",
        "Declare the attribute or remove it from the instance.",
    ),
    (
        "validation/LML-V07",
        "error",
        "Point the reference at an existing instance or attribute.",
    ),
    (
        "validation/LML-V08",
        "error",
        "Break the reference cycle.",
    ),
    (
        "validation/LML-V09",
        "error",
        "Use a value matching the attribute pattern.",
    ),
    (
        "validation/LML-V10",
        "error",
        "Fix the attribute pattern so that it compiles.",
    ),
    (
        "validation/LML-V11",
        "error",
        "Declare a source, bind rules to defined classes, and name each grammar once.",
    ),
    (
        "hydration/LML-H01",
        "error",
        "Check the instance data against the compiled model.",
    ),
    (
        "contract/LML-C01",
        "error",
        "Check the path of the input file.",
    ),
    (
        "contract/LML-C02",
        "error",
        "Use one of the supported input formats.",
    ),
    (
        "contract/LML-C03",
        "error",
        "Check the input file and its format.",
    ),
    (
        "contract/LML-C04",
        "error",
        "Use a cardinality token such as 1, 0..1, or 0..n.",
    ),
    (
        "contract/LML-C05",
        "error",
        "Check the imported view path and the imported files.",
    ),
    (
        "contract/LML-C06",
        "warning",
        "Use a supported language version or upgrade lutaml-lml.",
    ),
    (
        "security/LML-S01",
        "error",
        "Reduce the input size or raise max_input_bytes in the grammar declaration.",
    ),
    (
        "security/LML-S02",
        "error",
        "Reduce nesting or raise max_tree_depth in the grammar declaration.",
    ),
    (
        "security/LML-S03",
        "error",
        "Reduce the collection size or raise max_collection_length in the grammar declaration.",
    ),
    (
        "security/LML-S04",
        "error",
        "Reduce recursion or raise max_recursion_depth in the grammar declaration.",
    ),
    (
        "security/LML-S05",
        "error",
        "Reduce the document size or raise max_nodes in the grammar declaration.",
    ),
];

/// The catalog severity of a code.
pub fn severity_for(code: &str) -> Option<&'static str> {
    DIAGNOSTIC_CODES
        .iter()
        .find(|(candidate, _, _)| *candidate == code)
        .map(|(_, severity, _)| *severity)
}

/// The catalog remedy of a code.
pub fn remedy_for(code: &str) -> Option<&'static str> {
    DIAGNOSTIC_CODES
        .iter()
        .find(|(candidate, _, _)| *candidate == code)
        .map(|(_, _, remedy)| *remedy)
}

impl Diagnostic {
    /// Build a diagnostic record, filling severity and remedy from the
    /// catalog (default severity `error`; unknown codes get no remedy, as
    /// the Ruby catalog would raise, but a Rust caller still gets a
    /// structured record).
    pub fn build(code: &str, message: impl Into<String>) -> Self {
        Self {
            code: code.to_string(),
            severity: severity_for(code).unwrap_or("error").to_string(),
            file: None,
            line: None,
            column: None,
            length: None,
            message: message.into(),
            remedy: remedy_for(code).map(str::to_string),
        }
    }

    /// Build a security-bound diagnostic from an exceeded grammar bound.
    pub fn from_bound(bound: &BoundError, file: Option<impl Into<String>>) -> Self {
        Self::build(bound.code(), bound.message()).with_file(file)
    }

    /// Attach the source file.
    pub fn with_file(mut self, file: Option<impl Into<String>>) -> Self {
        self.file = file.map(Into::into);
        self
    }

    /// Attach source location fields.
    pub fn with_location(
        mut self,
        line: Option<usize>,
        column: Option<usize>,
        length: Option<usize>,
    ) -> Self {
        self.line = line;
        self.column = column;
        self.length = length;
        self
    }

    /// Override the severity.
    pub fn with_severity(mut self, severity: impl Into<String>) -> Self {
        self.severity = severity.into();
        self
    }

    /// Override the remedy.
    pub fn with_remedy(mut self, remedy: Option<impl Into<String>>) -> Self {
        self.remedy = remedy.map(Into::into);
        self
    }

    /// The `path:line:col: ` prefix used by [`Display`], empty when no
    /// location fields are present.
    pub fn location(&self) -> String {
        let parts: Vec<String> = [
            self.file.clone(),
            self.line.map(|value| value.to_string()),
            self.column.map(|value| value.to_string()),
        ]
        .into_iter()
        .flatten()
        .collect();
        if parts.is_empty() {
            String::new()
        } else {
            format!("{}: ", parts.join(":"))
        }
    }
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{location}[{code}] {message}",
            location = self.location(),
            code = self.code,
            message = self.message
        )?;
        if let Some(remedy) = self.remedy.as_deref().filter(|remedy| !remedy.is_empty()) {
            write!(f, "\n  remedy: {remedy}")?;
        }
        Ok(())
    }
}

impl std::error::Error for Diagnostic {}

/// Pre-parse validation matching `Lutaml::Lml::Preprocessor`: a `/*`
/// opened outside a string literal or line comment must close before end
/// of input (`parse/LML-002`).
pub fn validate_block_comments(text: &str, file: Option<&str>) -> Result<(), Diagnostic> {
    let chars: Vec<char> = text.chars().collect();
    let mut quote: Option<char> = None;
    let mut open_index: Option<usize> = None;
    let mut pos = 0usize;
    while pos < chars.len() {
        let ch = chars[pos];
        if let Some(active) = quote {
            if ch == '\\' {
                pos += 2;
                continue;
            }
            if ch == active {
                quote = None;
            }
            pos += 1;
            continue;
        }
        if open_index.is_some() {
            if chars[pos] == '*' && chars.get(pos + 1) == Some(&'/') {
                open_index = None;
                pos += 2;
                continue;
            }
            pos += 1;
            continue;
        }
        if ch == '"' || ch == '\'' {
            quote = Some(ch);
            pos += 1;
            continue;
        }
        if ch == '/' && chars.get(pos + 1) == Some(&'/') {
            // Skip to the newline (or end of input).
            while pos < chars.len() && chars[pos] != '\n' {
                pos += 1;
            }
            continue;
        }
        if ch == '/' && chars.get(pos + 1) == Some(&'*') {
            open_index = Some(pos);
            pos += 2;
            continue;
        }
        pos += 1;
    }
    let Some(open) = open_index else {
        return Ok(());
    };
    let prefix: String = chars[..open].iter().collect();
    let line = prefix.matches('\n').count() + 1;
    let column = match prefix.rfind('\n') {
        Some(index) => prefix[index + 1..].chars().count() + 1,
        None => prefix.chars().count() + 1,
    };
    Err(
        Diagnostic::build("parse/LML-002", "unterminated block comment")
            .with_file(file)
            .with_location(Some(line), Some(column), None),
    )
}

/// A native LML parser bound to a sealed LML PARG artifact.
#[derive(Clone, Debug)]
pub struct LmlParser {
    artifact: Arc<GrammarArtifact>,
    entry: String,
    bounds: LmlSecurityBounds,
    /// The compiled batch grammar for the sealed entry, built once from
    /// the artifact so every compact parse reuses the decoded grammar and
    /// its precomputed analyses (parsanol-rs#1263 / lutaml-rs#231).
    batch: Result<Arc<BatchGrammar>, String>,
}

impl LmlParser {
    fn compile_batch(
        artifact: &GrammarArtifact,
        entry: &str,
    ) -> Result<Arc<BatchGrammar>, String> {
        BatchGrammar::from_artifact(artifact.parsanol(), entry)
            .map(Arc::new)
            .map_err(|error| error.to_string())
    }

    /// Build a parser over a verified artifact (entry defaults to the
    /// sealed LML artifact's `diagram` entry).
    pub fn from_artifact(artifact: impl Into<Arc<GrammarArtifact>>) -> Self {
        let artifact = artifact.into();
        let bounds = artifact.security_bounds();
        let entry = LML_ENTRY.to_string();
        let batch = Self::compile_batch(&artifact, &entry);
        Self {
            artifact,
            entry,
            bounds,
            batch,
        }
    }

    /// Build a parser over an artifact with a custom entry name.
    pub fn with_entry(artifact: impl Into<Arc<GrammarArtifact>>, entry: impl Into<String>) -> Self {
        let artifact = artifact.into();
        let bounds = artifact.security_bounds();
        let entry = entry.into();
        let batch = Self::compile_batch(&artifact, &entry);
        Self {
            artifact,
            entry,
            bounds,
            batch,
        }
    }

    /// The effective grammar security bounds enforced by this parser.
    pub fn bounds(&self) -> &LmlSecurityBounds {
        &self.bounds
    }

    /// Override the effective grammar security bounds.
    pub fn with_bounds(mut self, bounds: LmlSecurityBounds) -> Self {
        self.bounds = bounds;
        self
    }

    /// Load the sealed LML artifact from a path (`.json`, `.pargc`, or
    /// `.parg` source) through the process-wide cache.
    pub fn from_path(path: impl AsRef<Path>) -> Result<Self, ArtifactError> {
        let artifact = ArtifactCache::global().load_path(path)?;
        Ok(Self::from_artifact(artifact))
    }

    /// Load the sealed LML artifact bytes (sealed JSON or packed
    /// `PARGBIN1`) through the process-wide cache.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, ArtifactError> {
        let artifact = ArtifactCache::global().load_bytes(bytes)?;
        Ok(Self::from_artifact(artifact))
    }

    /// The underlying verified artifact.
    pub fn artifact(&self) -> &Arc<GrammarArtifact> {
        &self.artifact
    }

    /// The artifact entry this parser invokes.
    pub fn entry(&self) -> &str {
        &self.entry
    }

    /// Parse an LML source string and return the parsanol shape tree.
    pub fn parse(&self, input: &str) -> Result<Value, Diagnostic> {
        self.parse_file(input, None::<&str>)
    }

    /// Parse an LML source string with a source file name attached to any
    /// diagnostic.
    pub fn parse_file(
        &self,
        input: &str,
        file: Option<impl Into<String>>,
    ) -> Result<Value, Diagnostic> {
        let file = file.map(Into::into);
        if let Err(bound) = self.bounds.check_input(input) {
            return Err(Diagnostic::from_bound(&bound, file));
        }
        validate_block_comments(input, file.as_deref())?;
        match self.artifact.parse_shape(&self.entry, input) {
            Ok(tree) => {
                if let Err(bound) = self
                    .bounds
                    .check_json_tree(&tree)
                    .and_then(|()| self.bounds.check_json_walker(&tree))
                {
                    return Err(Diagnostic::from_bound(&bound, file));
                }
                Ok(tree)
            }
            Err(ArtifactError::Parsanol(parsanol::PargError::ParseWire {
                line,
                column,
                expected,
                ..
            })) => Err(Diagnostic::build(
                "parse/LML-001",
                format!("parse failed: expected {}", expected.join(", ")),
            )
            .with_file(file)
            .with_location(Some(line), Some(column), None)),
            Err(error) => {
                Err(Diagnostic::build("parse/LML-001", error.to_string()).with_file(file))
            }
        }
    }

    /// Parse an LML source string through the compact batch lane and return
    /// the parslet-compatible flat tree (parsanol's tagged-u64 wire): capture
    /// keys plus zero-copy slices of `input`, without the per-leaf 5-key
    /// shape objects.
    pub fn parse_flat(&self, input: &str) -> Result<FlatTree, Diagnostic> {
        self.parse_flat_file(input, None::<&str>)
    }

    /// [`Self::parse_flat`] with a source file name attached to any
    /// diagnostic.
    pub fn parse_flat_file(
        &self,
        input: &str,
        file: Option<impl Into<String>>,
    ) -> Result<FlatTree, Diagnostic> {
        let mut tree = FlatTree::default();
        self.parse_flat_into_file(input, &mut tree, file)?;
        Ok(tree)
    }

    /// Parse through the compact batch lane into a caller-owned tree,
    /// reusing its cell allocation across calls.
    pub fn parse_flat_into(&self, input: &str, tree: &mut FlatTree) -> Result<(), Diagnostic> {
        self.parse_flat_into_file(input, tree, None::<&str>)
    }

    /// [`Self::parse_flat_into`] with a source file name attached to any
    /// diagnostic.
    pub fn parse_flat_into_file(
        &self,
        input: &str,
        tree: &mut FlatTree,
        file: Option<impl Into<String>>,
    ) -> Result<(), Diagnostic> {
        let file = file.map(Into::into);
        if let Err(bound) = self.bounds.check_input(input) {
            return Err(Diagnostic::from_bound(&bound, file));
        }
        validate_block_comments(input, file.as_deref())?;
        let grammar = match &self.batch {
            Ok(grammar) => grammar,
            Err(error) => {
                return Err(Diagnostic::build(
                    "parse/LML-001",
                    format!("batch grammar unavailable: {error}"),
                )
                .with_file(file));
            }
        };
        if let Err(error) = grammar.parse_into(input, tree) {
            return Err(flat_parse_diagnostic(input, file, error));
        }
        match check_flat_bounds(&self.bounds, input, tree) {
            Ok(()) => Ok(()),
            Err(FlatCheckError::Bound(bound)) => Err(Diagnostic::from_bound(&bound, file)),
            Err(FlatCheckError::Decode(error)) => Err(Diagnostic::build(
                "parse/LML-001",
                format!("invalid flat parse wire: {error}"),
            )
            .with_file(file)),
        }
    }

    /// Parse many inputs through the compact batch lane, one fresh tree per
    /// input.
    pub fn parse_batch<'a, I>(&self, inputs: I) -> Vec<Result<FlatTree, Diagnostic>>
    where
        I: IntoIterator<Item = &'a str>,
    {
        inputs
            .into_iter()
            .map(|input| self.parse_flat(input))
            .collect()
    }

    /// Parse many inputs through one reusable tree buffer; `visit` is called
    /// with each input and its result, and the allocation is kept to the
    /// largest input seen.
    pub fn parse_batch_each<'a, I, F>(&self, inputs: I, mut visit: F)
    where
        I: IntoIterator<Item = &'a str>,
        F: FnMut(usize, &'a str, Result<&FlatTree, Diagnostic>),
    {
        let mut tree = FlatTree::default();
        for (index, input) in inputs.into_iter().enumerate() {
            match self.parse_flat_into(input, &mut tree) {
                Ok(()) => visit(index, input, Ok(&tree)),
                Err(error) => visit(index, input, Err(error)),
            }
        }
    }

    /// Read and parse an LML file through the compact batch lane.
    pub fn parse_flat_path(&self, path: impl AsRef<Path>) -> Result<FlatTree, Diagnostic> {
        let path = path.as_ref();
        let file_name = path.display().to_string();
        if let Ok(metadata) = std::fs::metadata(path) {
            let length = usize::try_from(metadata.len()).unwrap_or(usize::MAX);
            if let Err(bound) = self.bounds.check_input_bytes(length) {
                return Err(Diagnostic::from_bound(&bound, Some(file_name)));
            }
        }
        let text = std::fs::read_to_string(path).map_err(|error| {
            Diagnostic::build("parse/LML-001", format!("cannot read {file_name}: {error}"))
                .with_file(Some(file_name.clone()))
        })?;
        self.parse_flat_file(&text, Some(file_name))
    }

    /// The compiled batch grammar when the sealed entry compiled at
    /// construction; it is shared by every compact parse call.
    pub fn batch_grammar(&self) -> Option<&BatchGrammar> {
        self.batch.as_ref().ok().map(Arc::as_ref)
    }

    /// Read and parse an LML file, attaching the path to diagnostics.
    pub fn parse_path(&self, path: impl AsRef<Path>) -> Result<Value, Diagnostic> {
        let path = path.as_ref();
        if let Ok(metadata) = std::fs::metadata(path) {
            let length = usize::try_from(metadata.len()).unwrap_or(usize::MAX);
            if let Err(bound) = self.bounds.check_input_bytes(length) {
                return Err(Diagnostic::from_bound(
                    &bound,
                    Some(path.display().to_string()),
                ));
            }
        }
        let text = std::fs::read_to_string(path).map_err(|error| {
            Diagnostic::build(
                "parse/LML-001",
                format!("cannot read {}: {error}", path.display()),
            )
            .with_file(Some(path.display().to_string()))
        })?;
        self.parse_file(&text, Some(path.display().to_string()))
    }
}

/// Map a batch parse failure to the `parse/LML-001` diagnostic record,
/// reporting the source location carried by the portable parser error.
fn flat_parse_diagnostic(input: &str, file: Option<String>, error: BatchError) -> Diagnostic {
    let (message, position) = match &error {
        BatchError::Parse(ParseError::Failed { position }) => {
            (format!("parse failed: {error}"), Some(*position))
        }
        BatchError::Parse(ParseError::Incomplete { actual, .. }) => {
            (format!("parse failed: {error}"), Some(*actual))
        }
        other => (other.to_string(), None),
    };
    let diagnostic = Diagnostic::build("parse/LML-001", message).with_file(file);
    match position {
        Some(offset) => {
            let (line, column) = line_column(input, offset);
            diagnostic.with_location(Some(line), Some(column), None)
        }
        None => diagnostic,
    }
}

/// One-based line and character column of a byte offset in `input`.
fn line_column(input: &str, offset: usize) -> (usize, usize) {
    let mut offset = offset.min(input.len());
    while offset > 0 && !input.is_char_boundary(offset) {
        offset -= 1;
    }
    let prefix = &input[..offset];
    let line = prefix.bytes().filter(|byte| *byte == b'\n').count() + 1;
    let column = prefix.rsplit('\n').next().unwrap_or("").chars().count() + 1;
    (line, column)
}

enum FlatCheckError {
    Bound(BoundError),
    Decode(FlatDecodeError),
}

struct FlatFrame {
    is_array: bool,
    count: usize,
}

/// Enforce the security bounds on a flat parse tree with the same metrics
/// as [`LmlSecurityBounds::check_json_tree`] and
/// [`LmlSecurityBounds::check_json_walker`]: node count, container depth,
/// stack-walker recursion depth, and array lengths. Hash keys are labels,
/// not nodes, matching the JSON shape representation.
fn check_flat_bounds(
    bounds: &LmlSecurityBounds,
    input: &str,
    tree: &FlatTree,
) -> Result<(), FlatCheckError> {
    let mut frames: Vec<FlatFrame> = Vec::new();
    let mut nodes = 0usize;
    let mut bound_error: Option<BoundError> = None;
    let visited = tree.visit(input, |event| {
        if bound_error.is_some() {
            return;
        }
        match event {
            FlatEvent::Key(_) => {}
            FlatEvent::ArrayStart | FlatEvent::HashStart => {
                let is_array = matches!(event, FlatEvent::ArrayStart);
                nodes += 1;
                if let Err(error) = bounds.check_node_count(nodes) {
                    bound_error = Some(error);
                    return;
                }
                if let Some(parent) = frames.last_mut() {
                    if parent.is_array {
                        parent.count += 1;
                    }
                }
                let depth = frames.len() + 1;
                if let Err(error) = bounds
                    .check_tree_depth(depth)
                    .and_then(|()| bounds.check_recursion_depth(depth))
                {
                    bound_error = Some(error);
                    return;
                }
                frames.push(FlatFrame { is_array, count: 0 });
            }
            FlatEvent::ArrayEnd => {
                if let Some(frame) = frames.pop() {
                    if let Err(error) = bounds.check_collection_length(frame.count) {
                        bound_error = Some(error);
                    }
                }
            }
            FlatEvent::HashEnd => {
                frames.pop();
            }
            FlatEvent::Nil
            | FlatEvent::Bool(_)
            | FlatEvent::Int(_)
            | FlatEvent::Float(_)
            | FlatEvent::Str(_)
            | FlatEvent::Inline(_)
            | FlatEvent::Symbol(_) => {
                nodes += 1;
                if let Err(error) = bounds.check_node_count(nodes) {
                    bound_error = Some(error);
                    return;
                }
                if let Some(parent) = frames.last_mut() {
                    if parent.is_array {
                        parent.count += 1;
                    }
                }
            }
        }
    });
    if let Some(error) = bound_error {
        return Err(FlatCheckError::Bound(error));
    }
    visited.map_err(FlatCheckError::Decode)
}
