//! Live models on the incremental tier with source offsets (issue #1702).
//!
//! A [`LiveModel`] loads `.lml` text into a graph-backed live instance model:
//! every instance in the document becomes a node of the kernel
//! [`InstanceGraph`], carrying its declared model class and a [`SourceSpan`]
//! in node metadata. Graph operations (`set`, `insert`, `remove`, `move`)
//! update both the document graph and an incrementally maintained source
//! text; spans are shifted by each edit so diagnostics stay anchored to real
//! byte offsets and line/column ranges.
//!
//! Supported shapes are instance attributes holding literals or literal
//! collections (arrays), with nested instances represented as child nodes.
//! Edits splice the smallest source range that expresses the change; when
//! the source matches the canonical formatter layout the incrementally edited
//! source equals a full re-emission (`put`) byte for byte. Shapes that cannot
//! be represented incrementally are refused with an explicit
//! `live/unsupported_shape` diagnostic instead of silently drifting.
//!
//! Document comments and unmodeled instance residue (`#` comments and block
//! definitions) are attached to graph nodes through the existing complement
//! residue slots, so they survive graph edits.
//!
//! # Documented gaps
//!
//! - Source spans are tracked for `.lml` text and the LML XML transfer. The
//!   JSON and YAML transfer adapters decode through serde and currently carry
//!   no source positions, and the standalone XML codec tree
//!   (`crate::xml::tree`) is unpositioned.
//! - The live graph covers instance nodes: top-level `instance`, `instances`
//!   collections, nested `instance` blocks, and attribute instance lists.
//!   Declaration edits, node creation/deletion, links, and node-valued
//!   attribute edits are refused with a `live/unsupported_shape` diagnostic
//!   (with rollback) rather than drifted. Instances inside enum value members
//!   remain document-only.
//! - Inserted and removed attribute lines follow the canonical formatter
//!   layout (one blank line between members). On a non-canonical source the
//!   incremental splice stays semantically valid, but `source()` can differ in
//!   whitespace from the canonical `put()`; byte-for-byte equality is expected
//!   on canonical sources.
//! - The line index used to recompute line/column positions is rebuilt from
//!   the edited source on each edit (the document/span tables are updated
//!   incrementally without a reparse, but the index build is O(source length)).

#![allow(clippy::result_large_err)] // LiveDiagnostic is the serializable diagnostic record.

use super::document::*;
use super::error::LmlError;
use super::formatter::{format_canonical, quote_scalar, render_assignment, render_literal_value};
use super::parse::parse_lml;
use super::runtime::{compile_model, CompiledAttribute, CompiledModel, CompiledTypeRef};
use crate::contracts::BuiltinType;
use crate::executor::{cast_builtin, ScalarValue};
use crate::graph::{
    Address, AttributeSelector, AttributeSpec, AttributeType, ErrorCode, GraphError, GraphPath,
    GraphSchema, GraphValue, InputValue, InstanceGraph, LensKind, ModelSpec, NodeId, OpResult,
    Operation, QualifiedName, ResidueToken, SlotValue, SourceSpan,
};
use crate::value::Value as NeutralValue;
use serde::{Deserialize, Serialize};
use serde_json::Value as JsonValue;
use std::collections::BTreeMap;
use std::fmt;

const ROOT_MODEL_ID: &str = "LmlDocument@live";
const FALLBACK_MODEL_ID: &str = "LmlInstance";

/// A structured live-model diagnostic carrying a real source span.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveDiagnostic {
    /// Stable diagnostic code (for example `parse/LML-001`,
    /// `validation/LML-V04`, or `live/unsupported_shape`).
    pub code: String,
    /// `"error"` or `"warning"`.
    pub severity: String,
    /// Human-readable message.
    pub message: String,
    /// The anchored source span, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub span: Option<SourceSpan>,
    /// The live document path the diagnostic refers to, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// Suggested remedy, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remedy: Option<String>,
}

impl LiveDiagnostic {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            severity: "error".into(),
            message: message.into(),
            span: None,
            path: None,
            remedy: None,
        }
    }

    pub fn with_span(mut self, span: Option<SourceSpan>) -> Self {
        self.span = span;
        self
    }

    pub fn with_path(mut self, path: Option<String>) -> Self {
        self.path = path;
        self
    }

    pub fn with_remedy(mut self, remedy: Option<String>) -> Self {
        self.remedy = remedy;
        self
    }

    /// Whether this diagnostic is an unsupported-shape refusal from the live
    /// bridge rather than a document error.
    pub fn is_unsupported_shape(&self) -> bool {
        self.code == "live/unsupported_shape"
    }
}

impl fmt::Display for LiveDiagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(span) = self.span {
            write!(
                f,
                "{}:{}: [{}] {}",
                span.start_line, span.start_column, self.code, self.message
            )?;
        } else {
            write!(f, "[{}] {}", self.code, self.message)?;
        }
        if let Some(remedy) = &self.remedy {
            write!(f, " (remedy: {remedy})")?;
        }
        Ok(())
    }
}

impl std::error::Error for LiveDiagnostic {}

/// Public summary of one instance node in a [`LiveModel`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveInstanceInfo {
    pub node: NodeId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub type_name: String,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub span: Option<SourceSpan>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum InstanceStep {
    Top,
    Collection(usize),
    Nested,
    Attribute { attribute: usize, instance: usize },
}

#[derive(Clone, Debug, Default)]
struct AttributeBinding {
    name_span: Option<SourceSpan>,
    value_span: Option<SourceSpan>,
    statement_span: Option<SourceSpan>,
}

#[derive(Clone, Debug)]
struct InstanceBinding {
    locator: Vec<InstanceStep>,
    path: String,
    name: Option<String>,
    type_name: String,
    span: Option<SourceSpan>,
    attributes: BTreeMap<String, AttributeBinding>,
}

/// A graph-backed live LML model with incremental source and span tracking.
#[derive(Clone, Debug)]
pub struct LiveModel {
    source: String,
    document: LmlDocument,
    compiled: CompiledModel,
    graph: InstanceGraph,
    root: NodeId,
    bindings: BTreeMap<NodeId, InstanceBinding>,
    instance_nodes: Vec<NodeId>,
}

impl LiveModel {
    /// Parse LML text, compile its model, build the graph-backed live model,
    /// and attach source spans to every instance node.
    pub fn from_lml(source: impl Into<String>) -> Result<Self, LiveDiagnostic> {
        let source = source.into();
        let document = parse_lml(&source).map_err(|error| diagnostic_from_lml_error(&error))?;
        let compiled = compile_model(&document);
        let schema = build_schema(&document, &compiled);
        let mut graph = InstanceGraph::new(schema);
        let document_span = document.position.as_ref().and_then(SourcePosition::span);
        let root = graph
            .create_node(
                ROOT_MODEL_ID,
                Some(QualifiedName::unqualified("document")),
                None,
            )
            .map_err(|error| diagnostic_for_graph_error(&error, document_span, None))?;
        let _ = graph.set_source_span(root, document_span);
        for (index, comment) in document.comments.iter().enumerate() {
            let token = ResidueToken::new("comment", NeutralValue::string(comment.clone()))
                .with_position(index);
            let _ = graph.add_residue(root, token);
        }
        let mut model = Self {
            source,
            document,
            compiled,
            graph,
            root,
            bindings: BTreeMap::new(),
            instance_nodes: Vec::new(),
        };
        {
            let Self {
                document,
                graph,
                bindings,
                instance_nodes,
                ..
            } = &mut model;
            let doc: &LmlDocument = document;
            if let Some(instance) = doc.instance.as_deref() {
                build_instance_tree(
                    graph,
                    bindings,
                    instance_nodes,
                    root,
                    vec![InstanceStep::Top],
                    "instance".to_string(),
                    instance,
                )?;
            }
            if let Some(collection) = &doc.instances {
                for (index, instance) in collection.instances.iter().enumerate() {
                    build_instance_tree(
                        graph,
                        bindings,
                        instance_nodes,
                        root,
                        vec![InstanceStep::Collection(index)],
                        format!("instances[{index}]"),
                        instance,
                    )?;
                }
            }
        }
        Ok(model)
    }

    /// The incrementally maintained source text.
    pub fn source(&self) -> &str {
        &self.source
    }

    /// The live document model graph.
    pub fn document(&self) -> &LmlDocument {
        &self.document
    }

    /// The compiled model view of the document declarations.
    pub fn compiled(&self) -> &CompiledModel {
        &self.compiled
    }

    /// The graph kernel holding the live instance nodes.
    pub fn graph(&self) -> &InstanceGraph {
        &self.graph
    }

    /// The synthetic document root node.
    pub fn root(&self) -> NodeId {
        self.root
    }

    /// The instance node handles in document order.
    pub fn instance_nodes(&self) -> &[NodeId] {
        &self.instance_nodes
    }

    /// Summaries of every live instance node in document order.
    pub fn instances(&self) -> Vec<LiveInstanceInfo> {
        self.instance_nodes
            .iter()
            .filter_map(|node| self.instance_info(*node))
            .collect()
    }

    /// The summary of one live instance node.
    pub fn instance_info(&self, node: NodeId) -> Option<LiveInstanceInfo> {
        self.bindings.get(&node).map(|binding| LiveInstanceInfo {
            node,
            name: binding.name.clone(),
            type_name: binding.type_name.clone(),
            path: binding.path.clone(),
            span: binding.span,
        })
    }

    /// Resolve a document path such as `instances[0]` to its node handle.
    pub fn node_for_path(&self, path: &str) -> Option<NodeId> {
        self.bindings
            .iter()
            .find(|(_, binding)| binding.path == path)
            .map(|(node, _)| *node)
    }

    /// The source span of an instance node.
    pub fn node_span(&self, node: NodeId) -> Option<SourceSpan> {
        self.bindings
            .get(&node)
            .and_then(|binding| binding.span)
            .or_else(|| self.graph.source_span(node))
    }

    /// The span of an attribute's assigned value expression.
    pub fn value_span(&self, node: NodeId, attribute: &str) -> Option<SourceSpan> {
        self.bindings
            .get(&node)
            .and_then(|binding| binding.attributes.get(attribute))
            .and_then(|attr| attr.value_span)
    }

    /// The span of an attribute's full assignment statement.
    pub fn statement_span(&self, node: NodeId, attribute: &str) -> Option<SourceSpan> {
        self.bindings
            .get(&node)
            .and_then(|binding| binding.attributes.get(attribute))
            .and_then(|attr| attr.statement_span)
    }

    /// The span of an attribute's name token.
    pub fn attribute_name_span(&self, node: NodeId, attribute: &str) -> Option<SourceSpan> {
        self.bindings
            .get(&node)
            .and_then(|binding| binding.attributes.get(attribute))
            .and_then(|attr| attr.name_span)
    }

    /// Full canonical re-emission (`put`) of the live document model.
    pub fn put(&self) -> String {
        format_canonical(&self.document)
    }

    /// Alias for [`LiveModel::put`].
    pub fn to_lml(&self) -> String {
        self.put()
    }

    /// Execute one graph operation and incrementally synchronize the document
    /// model and source text. A failed or unsupported operation leaves the
    /// live model, graph, and source unchanged.
    pub fn apply(&mut self, operation: Operation) -> Result<OpResult, LiveDiagnostic> {
        let graph_checkpoint = self.graph.snapshot();
        let document_checkpoint = self.document.clone();
        let source_checkpoint = self.source.clone();
        let bindings_checkpoint = self.bindings.clone();
        match self.apply_inner(operation) {
            Ok(result) => Ok(result),
            Err(diagnostic) => {
                self.source = source_checkpoint;
                self.document = document_checkpoint;
                self.bindings = bindings_checkpoint;
                let _ = self.graph.restore(graph_checkpoint);
                Err(diagnostic)
            }
        }
    }

    fn apply_inner(&mut self, operation: Operation) -> Result<OpResult, LiveDiagnostic> {
        let target = self.resolve_operation_target(&operation)?;
        let result = self.graph.apply(operation).map_err(|error| {
            let node = target.as_ref().map(|target| target.node);
            let attribute = target
                .as_ref()
                .and_then(|target| target.attribute.as_deref());
            self.graph_error_diagnostic(&error, node, attribute)
        })?;
        if let Some(target) = target {
            self.sync_after_operation(&target)?;
        }
        Ok(result)
    }

    /// Validate the live document: schema declarations plus instance
    /// requirements, primitive types, value sets, patterns, and attribute
    /// names. Each diagnostic carries the source span of the offending node
    /// or value.
    pub fn validate(&self) -> Vec<LiveDiagnostic> {
        let mut diagnostics = Vec::new();
        validate_schema(&self.document, &mut diagnostics);
        validate_instances(&self.document, &self.compiled, &mut diagnostics);
        diagnostics
    }

    // ---- target resolution --------------------------------------------------

    fn resolve_operation_target(
        &self,
        operation: &Operation,
    ) -> Result<Option<ResolvedTarget>, LiveDiagnostic> {
        match operation {
            Operation::Create { .. } => Err(self.unsupported(
                "creating graph nodes is not supported by the live LML bridge",
                self.root_span(),
                Some("document".into()),
            )),
            Operation::Link { from, .. } | Operation::Unlink { from, .. } => Err(self.unsupported(
                "graph links are not mirrored into LML source",
                self.error_span(Some(*from), None),
                self.error_path(Some(*from), None),
            )),
            Operation::AddResidue { .. } | Operation::Get { .. } => Ok(None),
            Operation::Set { address, .. }
            | Operation::Insert { address, .. }
            | Operation::Move { address, .. } => {
                Ok(Some(self.resolve_address(address, AddressOp::Update)?))
            }
            Operation::Remove { address } => {
                Ok(Some(self.resolve_address(address, AddressOp::Remove)?))
            }
            Operation::Clear { address } => {
                Ok(Some(self.resolve_address(address, AddressOp::Clear)?))
            }
        }
    }

    fn resolve_address(
        &self,
        address: &Address,
        operation: AddressOp,
    ) -> Result<ResolvedTarget, LiveDiagnostic> {
        match address {
            Address::Node { node } => Err(self.unsupported(
                "node-level edits are not supported by the live LML bridge",
                self.error_span(Some(*node), None),
                self.error_path(Some(*node), None),
            )),
            Address::Attribute { node, selector } => {
                let attribute = self.resolve_attribute(*node, selector)?;
                let kind = match operation {
                    AddressOp::Remove => SyncKind::RemoveAttribute,
                    AddressOp::Clear => SyncKind::Clear,
                    AddressOp::Update => SyncKind::Update,
                };
                Ok(ResolvedTarget {
                    node: *node,
                    attribute: Some(attribute),
                    kind,
                })
            }
            Address::Entry { node, selector, .. } => {
                let attribute = self.resolve_attribute(*node, selector)?;
                let kind = match operation {
                    AddressOp::Clear | AddressOp::Remove => SyncKind::Update,
                    AddressOp::Update => SyncKind::Update,
                };
                Ok(ResolvedTarget {
                    node: *node,
                    attribute: Some(attribute),
                    kind,
                })
            }
            Address::Path { path } => {
                let parsed = GraphPath::parse(path).map_err(|error| {
                    diagnostic_for_graph_error(&error, self.root_span(), Some(path.clone()))
                })?;
                let lens = self
                    .graph
                    .compile_path(&parsed)
                    .map_err(|error| self.graph_error_diagnostic(&error, Some(self.root), None))?;
                match lens.kind {
                    LensKind::Node(node) => Err(self.unsupported(
                        "node-level path edits are not supported by the live LML bridge",
                        self.error_span(Some(node), None),
                        self.error_path(Some(node), None),
                    )),
                    LensKind::Attribute { node, key, .. } => Ok(ResolvedTarget {
                        node,
                        attribute: Some(key.attribute_id.clone()),
                        kind: match operation {
                            AddressOp::Remove => SyncKind::RemoveAttribute,
                            AddressOp::Clear => SyncKind::Clear,
                            AddressOp::Update => SyncKind::Update,
                        },
                    }),
                    LensKind::Entry { node, key, .. } => Ok(ResolvedTarget {
                        node,
                        attribute: Some(key.attribute_id.clone()),
                        kind: SyncKind::Update,
                    }),
                    LensKind::Children { node }
                    | LensKind::Child { node, .. }
                    | LensKind::Links { node }
                    | LensKind::Link { node, .. }
                    | LensKind::Residue { node } => Err(self.unsupported(
                        "only attribute and collection-entry addresses are synced to LML source",
                        self.error_span(Some(node), None),
                        self.error_path(Some(node), None),
                    )),
                }
            }
            Address::Children { node }
            | Address::Child { node, .. }
            | Address::Links { node }
            | Address::Residue { node } => Err(self.unsupported(
                "only attribute and collection-entry addresses are synced to LML source",
                self.error_span(Some(*node), None),
                self.error_path(Some(*node), None),
            )),
        }
    }

    fn resolve_attribute(
        &self,
        node: NodeId,
        selector: &AttributeSelector,
    ) -> Result<String, LiveDiagnostic> {
        if !self.bindings.contains_key(&node) {
            return Err(self.unsupported(
                "the addressed node is not a live LML instance",
                self.error_span(Some(node), None),
                self.error_path(Some(node), None),
            ));
        }
        self.graph
            .attribute_spec(node, selector)
            .map(|spec| spec.attribute_id)
            .map_err(|error| self.graph_error_diagnostic(&error, Some(node), None))
    }

    // ---- synchronization ----------------------------------------------------

    fn sync_after_operation(&mut self, target: &ResolvedTarget) -> Result<(), LiveDiagnostic> {
        let attribute = match &target.attribute {
            Some(attribute) => attribute.clone(),
            None => return Ok(()),
        };
        match target.kind {
            SyncKind::RemoveAttribute => self.remove_instance_attribute(target.node, &attribute),
            SyncKind::Clear => {
                let slot = self
                    .graph
                    .get_attribute(target.node, &AttributeSelector::id(attribute.clone()))
                    .map_err(|error| {
                        self.graph_error_diagnostic(&error, Some(target.node), Some(&attribute))
                    })?;
                match slot.value {
                    SlotValue::Collection { .. } => {
                        self.update_instance_attribute(target.node, &attribute)
                    }
                    _ => self.remove_instance_attribute(target.node, &attribute),
                }
            }
            SyncKind::Update => {
                let slot = self
                    .graph
                    .get_attribute(target.node, &AttributeSelector::id(attribute.clone()))
                    .map_err(|error| {
                        self.graph_error_diagnostic(&error, Some(target.node), Some(&attribute))
                    })?;
                match slot.value {
                    SlotValue::Absent => self.remove_instance_attribute(target.node, &attribute),
                    _ => self.update_instance_attribute(target.node, &attribute),
                }
            }
        }
    }

    fn update_instance_attribute(
        &mut self,
        node: NodeId,
        attribute: &str,
    ) -> Result<(), LiveDiagnostic> {
        let slot = self
            .graph
            .get_attribute(node, &AttributeSelector::id(attribute.to_string()))
            .map_err(|error| self.graph_error_diagnostic(&error, Some(node), Some(attribute)))?;
        let element_builtin = self.element_builtin(node, attribute);
        let literal = slot_to_literal(&slot.value, element_builtin.as_ref()).map_err(|detail| {
            self.unsupported(
                &detail,
                self.error_span(Some(node), Some(attribute)),
                self.error_path(Some(node), Some(attribute)),
            )
        })?;
        let literal_opt = if literal.is_null() {
            None
        } else {
            Some(literal.clone())
        };
        let rendered = render_literal_value(literal_opt.as_ref());
        let locator = self
            .bindings
            .get(&node)
            .map(|binding| binding.locator.clone())
            .ok_or_else(|| {
                self.unsupported(
                    "the addressed node is not a live LML instance",
                    self.error_span(Some(node), None),
                    self.error_path(Some(node), None),
                )
            })?;
        let existing = locate_instance(&self.document, &locator).and_then(|instance| {
            instance
                .attributes
                .iter()
                .position(|attr| attr.name_str() == attribute && !is_residue_attribute(attr))
        });
        let type_name = literal.inferred_type();
        match existing {
            Some(index) => {
                let span = self
                    .bindings
                    .get(&node)
                    .and_then(|binding| binding.attributes.get(attribute))
                    .and_then(|binding| binding.value_span)
                    .or_else(|| {
                        locate_instance(&self.document, &locator)
                            .and_then(|instance| instance.attributes.get(index))
                            .and_then(|attr| attr.value_position.as_ref())
                            .and_then(SourcePosition::span)
                    });
                let Some(span) = span else {
                    return Err(self.unsupported(
                        "the attribute has no value span to edit incrementally",
                        self.error_span(Some(node), Some(attribute)),
                        self.error_path(Some(node), Some(attribute)),
                    ));
                };
                let edit = TextEdit {
                    start: span.start_offset,
                    end: span.end_offset,
                    replacement: rendered.clone(),
                };
                self.apply_text_edit(&edit)?;
                let new_span = self.span_from_offsets(edit.start, edit.start + rendered.len());
                let missing_instance = self.unsupported(
                    "the live instance could not be located in the document",
                    Some(new_span),
                    self.error_path(Some(node), Some(attribute)),
                );
                let missing_attribute = self.unsupported(
                    "the live attribute could not be located in the instance",
                    Some(new_span),
                    self.error_path(Some(node), Some(attribute)),
                );
                let instance =
                    locate_instance_mut(&mut self.document, &locator).ok_or(missing_instance)?;
                let attr = instance
                    .attributes
                    .get_mut(index)
                    .ok_or(missing_attribute)?;
                attr.r#type = Some(type_name);
                attr.value = literal_opt;
                attr.value_position = Some(SourcePosition::from_span(new_span, None));
                if let Some(binding) = self.bindings.get_mut(&node) {
                    if let Some(attr_binding) = binding.attributes.get_mut(attribute) {
                        attr_binding.value_span = Some(new_span);
                    }
                }
                Ok(())
            }
            None => {
                let instance_span = self.node_span(node).ok_or_else(|| {
                    self.unsupported(
                        "the instance has no source span for inserting an attribute",
                        self.error_span(Some(node), None),
                        self.error_path(Some(node), None),
                    )
                })?;
                let plan = plan_insert_attribute(
                    &self.source,
                    instance_span,
                    attribute,
                    literal_opt.as_ref(),
                )
                .map_err(|detail| {
                    self.unsupported(
                        &detail,
                        Some(instance_span),
                        self.error_path(Some(node), Some(attribute)),
                    )
                })?;
                self.apply_text_edit(&plan.edit)?;
                let name_span = self.span_from_offsets(plan.name_start, plan.name_end);
                let value_span = self.span_from_offsets(plan.value_start, plan.value_end);
                let statement_span =
                    self.span_from_offsets(plan.assignment_start, plan.assignment_end);
                let new_attribute = LmlAttribute {
                    name: Some(attribute.to_string()),
                    visibility: "public".into(),
                    r#type: Some(type_name),
                    value: literal_opt,
                    position: Some(SourcePosition::from_span(name_span, None)),
                    value_position: Some(SourcePosition::from_span(value_span, None)),
                    statement_position: Some(SourcePosition::from_span(statement_span, None)),
                    ..Default::default()
                };
                let missing_instance = self.unsupported(
                    "the live instance could not be located in the document",
                    Some(statement_span),
                    self.error_path(Some(node), Some(attribute)),
                );
                let instance =
                    locate_instance_mut(&mut self.document, &locator).ok_or(missing_instance)?;
                instance.attributes.push(new_attribute);
                if let Some(binding) = self.bindings.get_mut(&node) {
                    binding.attributes.insert(
                        attribute.to_string(),
                        AttributeBinding {
                            name_span: Some(name_span),
                            value_span: Some(value_span),
                            statement_span: Some(statement_span),
                        },
                    );
                }
                Ok(())
            }
        }
    }

    fn remove_instance_attribute(
        &mut self,
        node: NodeId,
        attribute: &str,
    ) -> Result<(), LiveDiagnostic> {
        let locator = self
            .bindings
            .get(&node)
            .map(|binding| binding.locator.clone())
            .ok_or_else(|| {
                self.unsupported(
                    "the addressed node is not a live LML instance",
                    self.error_span(Some(node), None),
                    self.error_path(Some(node), None),
                )
            })?;
        let (index, span) = {
            let Some(instance) = locate_instance(&self.document, &locator) else {
                return Ok(());
            };
            let Some(index) = instance
                .attributes
                .iter()
                .position(|attr| attr.name_str() == attribute && !is_residue_attribute(attr))
            else {
                if let Some(binding) = self.bindings.get_mut(&node) {
                    binding.attributes.remove(attribute);
                }
                return Ok(());
            };
            let attr = &instance.attributes[index];
            let span = attr
                .statement_position
                .as_ref()
                .and_then(SourcePosition::span)
                .or_else(|| {
                    self.bindings
                        .get(&node)
                        .and_then(|binding| binding.attributes.get(attribute))
                        .and_then(|binding| {
                            binding
                                .statement_span
                                .or(binding.value_span)
                                .or(binding.name_span)
                        })
                })
                .or_else(|| attr.position.as_ref().and_then(SourcePosition::span))
                .or_else(|| {
                    self.bindings
                        .get(&node)
                        .and_then(|binding| binding.attributes.get(attribute))
                        .and_then(|binding| binding.name_span)
                });
            (index, span)
        };
        let Some(span) = span else {
            return Err(self.unsupported(
                "the attribute has no statement span to remove incrementally",
                self.error_span(Some(node), Some(attribute)),
                self.error_path(Some(node), Some(attribute)),
            ));
        };
        let (start, end) = expand_line_removal(&self.source, span);
        let edit = TextEdit {
            start,
            end,
            replacement: String::new(),
        };
        if let Some(binding) = self.bindings.get_mut(&node) {
            binding.attributes.remove(attribute);
        }
        self.apply_text_edit(&edit)?;
        if let Some(instance) = locate_instance_mut(&mut self.document, &locator) {
            if index < instance.attributes.len()
                && instance.attributes[index].name_str() == attribute
            {
                instance.attributes.remove(index);
            } else if let Some(position) = instance
                .attributes
                .iter()
                .position(|attr| attr.name_str() == attribute && !is_residue_attribute(attr))
            {
                instance.attributes.remove(position);
            }
        }
        Ok(())
    }

    fn apply_text_edit(&mut self, edit: &TextEdit) -> Result<(), LiveDiagnostic> {
        let len = self.source.len();
        if edit.start > edit.end
            || edit.end > len
            || !self.source.is_char_boundary(edit.start)
            || !self.source.is_char_boundary(edit.end)
        {
            return Err(self.unsupported(
                "the edit range is not valid for the current source",
                self.root_span(),
                None,
            ));
        }
        let removed = edit.end - edit.start;
        let mut new_source = String::with_capacity(
            len.saturating_sub(removed)
                .saturating_add(edit.replacement.len()),
        );
        new_source.push_str(&self.source[..edit.start]);
        new_source.push_str(&edit.replacement);
        new_source.push_str(&self.source[edit.end..]);
        let lines = LineIndex::new(&new_source);
        for binding in self.bindings.values_mut() {
            transform_span(&mut binding.span, edit, &lines, &new_source);
            for attr in binding.attributes.values_mut() {
                transform_span(&mut attr.name_span, edit, &lines, &new_source);
                transform_span(&mut attr.value_span, edit, &lines, &new_source);
                transform_span(&mut attr.statement_span, edit, &lines, &new_source);
            }
        }
        {
            let source = &new_source;
            walk_positions(&mut self.document, &mut |position| {
                transform_position(position, edit, &lines, source);
            });
        }
        self.source = new_source;
        for (node, binding) in &self.bindings {
            let _ = self.graph.set_source_span(*node, binding.span);
        }
        let root_span = self
            .document
            .position
            .as_ref()
            .and_then(SourcePosition::span);
        let _ = self.graph.set_source_span(self.root, root_span);
        Ok(())
    }

    fn span_from_offsets(&self, start: usize, end: usize) -> SourceSpan {
        let lines = LineIndex::new(&self.source);
        let (start_line, start_column) = lines.line_column(&self.source, start);
        let (end_line, end_column) = lines.line_column(&self.source, end);
        SourceSpan::new(start, end, start_line, start_column, end_line, end_column)
    }

    // ---- helpers ------------------------------------------------------------

    fn element_builtin(&self, node: NodeId, attribute: &str) -> Option<BuiltinType> {
        let owner = self.graph.node(node)?;
        let model = self.graph.schema().model(&owner.model_id)?;
        let spec = model.attribute_by_id(attribute)?;
        match &spec.value_type {
            AttributeType::Builtin { name } => Some(name.clone()),
            _ => None,
        }
    }

    fn root_span(&self) -> Option<SourceSpan> {
        self.document
            .position
            .as_ref()
            .and_then(SourcePosition::span)
    }

    fn error_span(&self, node: Option<NodeId>, attribute: Option<&str>) -> Option<SourceSpan> {
        self.locate_error(node, attribute).0
    }

    fn error_path(&self, node: Option<NodeId>, attribute: Option<&str>) -> Option<String> {
        self.locate_error(node, attribute).1
    }

    fn locate_error(
        &self,
        node: Option<NodeId>,
        attribute: Option<&str>,
    ) -> (Option<SourceSpan>, Option<String>) {
        if let Some(node) = node {
            if let Some(binding) = self.bindings.get(&node) {
                let attr_binding = attribute.and_then(|name| binding.attributes.get(name));
                let span = attr_binding
                    .and_then(|attr| attr.value_span.or(attr.statement_span).or(attr.name_span))
                    .or(binding.span);
                let path = match attribute {
                    Some(name) => Some(format!("{}.{name}", binding.path)),
                    None => Some(binding.path.clone()),
                };
                return (span, path);
            }
            if let Some(span) = self.graph.source_span(node) {
                return (Some(span), None);
            }
        }
        (self.root_span(), None)
    }

    fn graph_error_diagnostic(
        &self,
        error: &GraphError,
        node: Option<NodeId>,
        attribute: Option<&str>,
    ) -> LiveDiagnostic {
        let (span, path) = self.locate_error(node, attribute);
        diagnostic_for_graph_error(error, span, path)
    }

    fn unsupported(
        &self,
        message: &str,
        span: Option<SourceSpan>,
        path: Option<String>,
    ) -> LiveDiagnostic {
        LiveDiagnostic::new("live/unsupported_shape", message)
            .with_span(span)
            .with_path(path)
            .with_remedy(Some(
                "Edit only instance attribute values or literal collections through the live model."
                    .into(),
            ))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AddressOp {
    Update,
    Remove,
    Clear,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SyncKind {
    Update,
    RemoveAttribute,
    Clear,
}

#[derive(Clone, Debug)]
struct ResolvedTarget {
    node: NodeId,
    attribute: Option<String>,
    kind: SyncKind,
}

// ---------------------------------------------------------------------------
// Schema construction
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ObservedKind {
    Bool,
    Integer,
    Float,
    String,
}

#[derive(Clone, Debug, Default)]
struct ObservedAttr {
    collection: bool,
    saw_instances: bool,
    kind: Option<ObservedKind>,
    ambiguous: bool,
}

impl ObservedAttr {
    fn add_kind(&mut self, kind: ObservedKind) {
        if self.ambiguous {
            return;
        }
        match self.kind {
            None => self.kind = Some(kind),
            Some(existing) if existing == kind => {}
            Some(_) => {
                self.kind = None;
                self.ambiguous = true;
            }
        }
    }

    fn observe_literal(&mut self, literal: &LmlLiteral) {
        match literal.as_value() {
            JsonValue::Null => {}
            JsonValue::Array(items) => {
                self.collection = true;
                for item in items {
                    self.observe_value(item);
                }
            }
            value => self.observe_value(value),
        }
    }

    fn observe_value(&mut self, value: &JsonValue) {
        match value {
            JsonValue::Null => {}
            JsonValue::Bool(_) => self.add_kind(ObservedKind::Bool),
            JsonValue::Number(number) => {
                if number.is_f64() {
                    self.add_kind(ObservedKind::Float);
                } else {
                    self.add_kind(ObservedKind::Integer);
                }
            }
            JsonValue::String(_) => self.add_kind(ObservedKind::String),
            JsonValue::Array(_) | JsonValue::Object(_) => {
                self.kind = None;
                self.ambiguous = true;
            }
        }
    }
}

fn build_schema(document: &LmlDocument, compiled: &CompiledModel) -> GraphSchema {
    let mut models: BTreeMap<String, ModelSpec> = BTreeMap::new();
    models.insert(
        ROOT_MODEL_ID.to_string(),
        ModelSpec::new(ROOT_MODEL_ID).class_name("LmlDocument"),
    );
    for (name, class) in &compiled.classes {
        let mut spec = ModelSpec::new(name.clone()).class_name(class.name.clone());
        for attribute in &class.attributes {
            spec = spec.attribute(attribute_spec_from_compiled(name, attribute));
        }
        models.insert(name.clone(), spec);
    }
    let mut observed: BTreeMap<String, BTreeMap<String, ObservedAttr>> = BTreeMap::new();
    walk_instances(document, &mut |instance| {
        let model_id = instance_model_id(instance);
        let entry = observed.entry(model_id).or_default();
        for attribute in &instance.attributes {
            if is_residue_attribute(attribute) {
                continue;
            }
            let name = attribute.name_str().to_string();
            let obs = entry.entry(name).or_default();
            if let Some(literal) = &attribute.value {
                obs.observe_literal(literal);
            }
            if !attribute.instances.is_empty() {
                obs.saw_instances = true;
                obs.kind = None;
                obs.ambiguous = true;
                if attribute.instances.len() > 1 {
                    obs.collection = true;
                }
            }
        }
    });
    for (model_id, attrs) in observed {
        let model = models
            .entry(model_id.clone())
            .or_insert_with(|| ModelSpec::new(model_id.clone()).class_name(model_id.clone()));
        for (name, obs) in attrs {
            if let Some(existing) = model
                .attributes
                .iter_mut()
                .find(|attribute| attribute.attribute_id == name)
            {
                if obs.collection {
                    existing.collection = true;
                }
                continue;
            }
            let value_type = if obs.saw_instances {
                AttributeType::Any
            } else {
                match (&obs.kind, obs.ambiguous) {
                    (Some(kind), false) => match kind {
                        ObservedKind::Bool => AttributeType::builtin(BuiltinType::Boolean),
                        ObservedKind::Integer => AttributeType::builtin(BuiltinType::Integer),
                        ObservedKind::Float => AttributeType::builtin(BuiltinType::Float),
                        ObservedKind::String => AttributeType::builtin(BuiltinType::String),
                    },
                    _ => AttributeType::Any,
                }
            };
            let mut attribute = AttributeSpec::new(model_id.clone(), name, value_type);
            attribute.collection = obs.collection;
            model.attributes.push(attribute);
        }
    }
    if !models.contains_key(FALLBACK_MODEL_ID) {
        models.insert(
            FALLBACK_MODEL_ID.to_string(),
            ModelSpec::new(FALLBACK_MODEL_ID).class_name("LmlInstance"),
        );
    }
    let mut schema = GraphSchema::new();
    for model in models.into_values() {
        schema.register(model);
    }
    schema
}

fn attribute_spec_from_compiled(model_name: &str, attribute: &CompiledAttribute) -> AttributeSpec {
    let (value_type, resolved_collection) = value_type_from_resolved(&attribute.resolved_type);
    let mut spec = AttributeSpec::new(model_name, attribute.name.clone(), value_type);
    spec.collection = attribute.collection || resolved_collection;
    spec.required = attribute.required;
    spec
}

fn value_type_from_resolved(resolved: &CompiledTypeRef) -> (AttributeType, bool) {
    match resolved {
        CompiledTypeRef::Builtin(name) => match builtin_from_name(name) {
            Some(builtin) => (AttributeType::builtin(builtin), false),
            None => (AttributeType::Any, false),
        },
        CompiledTypeRef::Collection(inner) => {
            let (value_type, _) = value_type_from_resolved(inner);
            (value_type, true)
        }
        CompiledTypeRef::Model(_) | CompiledTypeRef::Unknown(_) => (AttributeType::Any, false),
    }
}

fn builtin_from_name(name: &str) -> Option<BuiltinType> {
    match name.to_ascii_lowercase().as_str() {
        "string" | "str" => Some(BuiltinType::String),
        "uri" => Some(BuiltinType::Uri),
        "token" => Some(BuiltinType::Token),
        "integer" | "int" => Some(BuiltinType::Integer),
        "positive_integer" => Some(BuiltinType::PositiveInteger),
        "non_negative_integer" => Some(BuiltinType::NonNegativeInteger),
        "float" | "double" => Some(BuiltinType::Float),
        "decimal" | "number" => Some(BuiltinType::Decimal),
        "rational" => Some(BuiltinType::Rational),
        "boolean" | "bool" => Some(BuiltinType::Boolean),
        "date" => Some(BuiltinType::Date),
        "time" => Some(BuiltinType::Time),
        "date_time" | "datetime" => Some(BuiltinType::DateTime),
        "date_with_timezone" => Some(BuiltinType::DateWithTimezone),
        "date_time_with_timezone" => Some(BuiltinType::DateTimeWithTimezone),
        "day_time_duration" => Some(BuiltinType::DayTimeDuration),
        "year_month_duration" => Some(BuiltinType::YearMonthDuration),
        "base64_binary" => Some(BuiltinType::Base64Binary),
        "hex_binary" => Some(BuiltinType::HexBinary),
        "qname" | "q_name" => Some(BuiltinType::Qname),
        "email" => Some(BuiltinType::Email),
        "email_address" => Some(BuiltinType::EmailAddress),
        "hostname" => Some(BuiltinType::Hostname),
        "ip" => Some(BuiltinType::Ip),
        "ip_v4_address" => Some(BuiltinType::IpV4Address),
        "ip_v6_address" => Some(BuiltinType::IpV6Address),
        "symbol" => Some(BuiltinType::Symbol),
        "hash" => Some(BuiltinType::Hash),
        "reference" => Some(BuiltinType::Reference),
        "uri_reference" => Some(BuiltinType::UriReference),
        "uuid" => Some(BuiltinType::Uuid),
        "g_year" => Some(BuiltinType::GYear),
        "g_year_month" => Some(BuiltinType::GYearMonth),
        "g_month" => Some(BuiltinType::GMonth),
        "g_month_day" => Some(BuiltinType::GMonthDay),
        "g_day" => Some(BuiltinType::GDay),
        "idrefs" => Some(BuiltinType::IdRefs),
        "nmtokens" => Some(BuiltinType::NmTokens),
        _ => None,
    }
}

fn instance_model_id(instance: &LmlInstance) -> String {
    instance
        .r#type
        .clone()
        .filter(|name| !name.is_empty())
        .or_else(|| instance.isa.clone().filter(|name| !name.is_empty()))
        .unwrap_or_else(|| FALLBACK_MODEL_ID.to_string())
}

fn is_residue_attribute(attribute: &LmlAttribute) -> bool {
    let name = attribute.name_str();
    if name.is_empty() || name == "Comment" {
        return true;
    }
    attribute.value.is_none() && attribute.instances.is_empty() && attribute.definition.is_some()
}

fn residue_kind_text(attribute: &LmlAttribute) -> (&'static str, String) {
    let name = attribute.name_str();
    if name == "Comment" {
        let text = attribute
            .value
            .as_ref()
            .map(|literal| match literal.as_value() {
                JsonValue::String(text) => text.clone(),
                other => other.to_string(),
            })
            .unwrap_or_default();
        return ("comment", text);
    }
    if let Some(definition) = &attribute.definition {
        return ("definition", definition.clone());
    }
    (
        "residue",
        attribute
            .value
            .as_ref()
            .map(|literal| literal.as_value().to_string())
            .unwrap_or_default(),
    )
}

fn walk_instances<'a>(document: &'a LmlDocument, visit: &mut impl FnMut(&'a LmlInstance)) {
    fn walk<'a>(instance: &'a LmlInstance, visit: &mut impl FnMut(&'a LmlInstance)) {
        visit(instance);
        for attribute in &instance.attributes {
            for child in &attribute.instances {
                walk(child, visit);
            }
        }
        for entry in &instance.template {
            for child in &entry.instances {
                walk(child, visit);
            }
        }
        if let Some(nested) = instance.instance.as_deref() {
            walk(nested, visit);
        }
    }
    if let Some(instance) = document.instance.as_deref() {
        walk(instance, visit);
    }
    if let Some(collection) = &document.instances {
        for instance in &collection.instances {
            walk(instance, visit);
        }
    }
}

// ---------------------------------------------------------------------------
// Graph population
// ---------------------------------------------------------------------------

fn build_instance_tree(
    graph: &mut InstanceGraph,
    bindings: &mut BTreeMap<NodeId, InstanceBinding>,
    instance_nodes: &mut Vec<NodeId>,
    parent: NodeId,
    locator: Vec<InstanceStep>,
    path: String,
    instance: &LmlInstance,
) -> Result<NodeId, LiveDiagnostic> {
    let model_id = instance_model_id(instance);
    let display_name = instance
        .name
        .clone()
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| model_id.clone());
    let span = instance.position.as_ref().and_then(SourcePosition::span);
    let node = graph
        .create_node(
            &model_id,
            Some(QualifiedName::unqualified(display_name)),
            None,
        )
        .map_err(|error| diagnostic_for_graph_error(&error, span, Some(path.clone())))?;
    graph
        .attach_child(parent, node, None)
        .map_err(|error| diagnostic_for_graph_error(&error, span, Some(path.clone())))?;
    let _ = graph.set_source_span(node, span);
    instance_nodes.push(node);
    let mut binding = InstanceBinding {
        locator: locator.clone(),
        path: path.clone(),
        name: instance.name.clone(),
        type_name: model_id.clone(),
        span,
        attributes: BTreeMap::new(),
    };
    for (index, attribute) in instance.attributes.iter().enumerate() {
        if is_residue_attribute(attribute) {
            let (kind, text) = residue_kind_text(attribute);
            let token = ResidueToken::new(kind, NeutralValue::string(text)).with_position(index);
            graph
                .add_residue(node, token)
                .map_err(|error| diagnostic_for_graph_error(&error, span, Some(path.clone())))?;
            continue;
        }
        let name = attribute.name_str().to_string();
        let mut child_nodes = Vec::new();
        for (child_index, child) in attribute.instances.iter().enumerate() {
            let mut child_locator = locator.clone();
            child_locator.push(InstanceStep::Attribute {
                attribute: index,
                instance: child_index,
            });
            let child_node = build_instance_tree(
                graph,
                bindings,
                instance_nodes,
                node,
                child_locator,
                format!("{path}.{name}[{child_index}]"),
                child,
            )?;
            child_nodes.push(child_node);
        }
        let spec = graph
            .schema()
            .model(&model_id)
            .and_then(|model| model.attribute_by_id(&name))
            .cloned();
        let input = if !child_nodes.is_empty() {
            let collection = spec.as_ref().is_some_and(|spec| spec.collection);
            if child_nodes.len() == 1 && !collection {
                InputValue::node(child_nodes[0])
            } else {
                InputValue::Collection(
                    child_nodes
                        .iter()
                        .map(|node| InputValue::node(*node))
                        .collect(),
                )
            }
        } else {
            match &attribute.value {
                Some(literal) => literal_to_input(literal, spec.as_ref()),
                None => InputValue::Null,
            }
        };
        if let Err(error) = graph.set_attribute(node, &AttributeSelector::id(name.clone()), input) {
            // A value that does not cast against its declared type stays in
            // the document so `validate()` reports it with a real span; the
            // graph slot is left absent until a valid edit populates it.
            if !matches!(error.code, ErrorCode::CastFailed | ErrorCode::TypeMismatch) {
                return Err(diagnostic_for_graph_error(
                    &error,
                    attribute_span(attribute).or(span),
                    Some(format!("{path}.{name}")),
                ));
            }
        }
        binding.attributes.insert(
            name,
            AttributeBinding {
                name_span: attribute.position.as_ref().and_then(SourcePosition::span),
                value_span: attribute
                    .value_position
                    .as_ref()
                    .and_then(SourcePosition::span),
                statement_span: attribute
                    .statement_position
                    .as_ref()
                    .and_then(SourcePosition::span),
            },
        );
    }
    if let Some(nested) = instance.instance.as_deref() {
        let mut nested_locator = locator.clone();
        nested_locator.push(InstanceStep::Nested);
        build_instance_tree(
            graph,
            bindings,
            instance_nodes,
            node,
            nested_locator,
            format!("{path}.instance"),
            nested,
        )?;
    }
    bindings.insert(node, binding);
    Ok(node)
}

fn attribute_span(attribute: &LmlAttribute) -> Option<SourceSpan> {
    attribute
        .value_position
        .as_ref()
        .and_then(SourcePosition::span)
        .or_else(|| attribute.position.as_ref().and_then(SourcePosition::span))
        .or_else(|| {
            attribute
                .statement_position
                .as_ref()
                .and_then(SourcePosition::span)
        })
}

fn literal_to_input(literal: &LmlLiteral, spec: Option<&AttributeSpec>) -> InputValue {
    let collection = spec.is_some_and(|spec| spec.collection);
    let value_type = spec.map(|spec| &spec.value_type);
    if collection {
        let items = match literal.as_value() {
            JsonValue::Array(items) => items
                .iter()
                .map(|item| literal_item_input(&LmlLiteral(item.clone()), value_type))
                .collect(),
            _ => vec![literal_item_input(literal, value_type)],
        };
        InputValue::Collection(items)
    } else {
        literal_item_input(literal, value_type)
    }
}

fn literal_item_input(literal: &LmlLiteral, value_type: Option<&AttributeType>) -> InputValue {
    if matches!(literal.as_value(), JsonValue::Null) {
        return InputValue::Null;
    }
    if matches!(
        value_type,
        Some(AttributeType::Builtin {
            name: BuiltinType::Reference
        })
    ) {
        if let Some(path) = literal.reference_path() {
            return InputValue::text(path.to_string());
        }
    }
    InputValue::Value(NeutralValue::from(literal.as_value().clone()))
}

fn slot_to_literal(
    slot: &SlotValue,
    element_builtin: Option<&BuiltinType>,
) -> Result<LmlLiteral, String> {
    match slot {
        SlotValue::Absent => Err("the attribute slot is absent and cannot be written".into()),
        SlotValue::Single { value } => graph_value_to_literal(value, element_builtin),
        SlotValue::Collection { items } => {
            let mut literals = Vec::with_capacity(items.len());
            for item in items {
                literals.push(graph_value_to_literal(item, element_builtin)?);
            }
            Ok(LmlLiteral::array(literals))
        }
    }
}

fn graph_value_to_literal(
    value: &GraphValue,
    element_builtin: Option<&BuiltinType>,
) -> Result<LmlLiteral, String> {
    Ok(match value {
        GraphValue::Null => LmlLiteral::null(),
        GraphValue::Raw(raw) => LmlLiteral(raw.to_serde_json()),
        GraphValue::Node(_) => {
            return Err("node-valued attributes cannot be written as LML literals".into())
        }
        GraphValue::Scalar(ScalarValue::Boolean(flag)) => LmlLiteral::bool(*flag),
        GraphValue::Scalar(ScalarValue::Text {
            builtin: text_builtin,
            value,
        }) => {
            let builtin = element_builtin.unwrap_or(text_builtin);
            match builtin {
                BuiltinType::Reference => LmlLiteral::reference(value.clone()),
                BuiltinType::Integer
                | BuiltinType::PositiveInteger
                | BuiltinType::NonNegativeInteger
                | BuiltinType::Float
                | BuiltinType::Decimal
                | BuiltinType::Rational => match serde_json::from_str::<JsonValue>(value) {
                    Ok(number @ JsonValue::Number(_)) => LmlLiteral(number),
                    _ => LmlLiteral::string(value.clone()),
                },
                BuiltinType::Boolean => match value.as_str() {
                    "true" => LmlLiteral::bool(true),
                    "false" => LmlLiteral::bool(false),
                    _ => LmlLiteral::string(value.clone()),
                },
                _ => LmlLiteral::string(value.clone()),
            }
        }
    })
}

// ---------------------------------------------------------------------------
// Source editing primitives
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
struct TextEdit {
    start: usize,
    end: usize,
    replacement: String,
}

impl TextEdit {
    fn delta(&self) -> isize {
        self.replacement.len() as isize - (self.end - self.start) as isize
    }

    fn is_insertion(&self) -> bool {
        self.start == self.end
    }
}

#[derive(Clone, Debug)]
struct LineIndex {
    starts: Vec<usize>,
}

impl LineIndex {
    fn new(text: &str) -> Self {
        let mut starts = vec![0usize];
        for (index, byte) in text.bytes().enumerate() {
            if byte == b'\n' {
                starts.push(index + 1);
            }
        }
        Self { starts }
    }

    fn line_column(&self, text: &str, offset: usize) -> (usize, usize) {
        let mut offset = offset.min(text.len());
        while offset > 0 && !text.is_char_boundary(offset) {
            offset -= 1;
        }
        let index = match self.starts.binary_search(&offset) {
            Ok(index) => index,
            Err(index) => index.saturating_sub(1),
        };
        let line_start = self.starts[index.min(self.starts.len() - 1)];
        let column = text
            .get(line_start..offset)
            .map(|slice| slice.chars().count() + 1)
            .unwrap_or(1);
        (index + 1, column)
    }
}

fn transform_range(start: usize, end: usize, edit: &TextEdit) -> Option<(usize, usize)> {
    let delta = edit.delta();
    if edit.is_insertion() {
        let point = edit.start;
        if start < point && end <= point {
            return Some((start, end));
        }
        if start < point && end > point {
            return Some((start, (end as isize + delta) as usize));
        }
        if start >= point {
            return Some((
                (start as isize + delta) as usize,
                (end as isize + delta) as usize,
            ));
        }
        return None;
    }
    if end <= edit.start {
        Some((start, end))
    } else if start >= edit.end {
        Some((
            (start as isize + delta) as usize,
            (end as isize + delta) as usize,
        ))
    } else if start <= edit.start && end >= edit.end {
        Some((start, (end as isize + delta) as usize))
    } else {
        None
    }
}

fn transform_span(span: &mut Option<SourceSpan>, edit: &TextEdit, lines: &LineIndex, text: &str) {
    let Some(current) = *span else { return };
    match transform_range(current.start_offset, current.end_offset, edit) {
        Some((start, end)) => {
            let (start_line, start_column) = lines.line_column(text, start);
            let (end_line, end_column) = lines.line_column(text, end);
            *span = Some(SourceSpan::new(
                start,
                end,
                start_line,
                start_column,
                end_line,
                end_column,
            ));
        }
        None => *span = None,
    }
}

fn transform_position(
    position: &mut SourcePosition,
    edit: &TextEdit,
    lines: &LineIndex,
    text: &str,
) {
    let Some(offset) = position.offset else {
        return;
    };
    let end = position
        .end_offset
        .unwrap_or_else(|| offset + position.length.unwrap_or(0));
    match transform_range(offset, end, edit) {
        Some((start, new_end)) => {
            let (line, column) = lines.line_column(text, start);
            let (end_line, end_column) = lines.line_column(text, new_end);
            let had_length = position.length.is_some();
            position.offset = Some(start);
            position.end_offset = Some(new_end);
            position.line = Some(line);
            position.column = Some(column);
            position.end_line = Some(end_line);
            position.end_column = Some(end_column);
            if had_length {
                position.length = Some(new_end.saturating_sub(start));
            }
        }
        None => {
            position.offset = None;
            position.end_offset = None;
            position.line = None;
            position.column = None;
            position.end_line = None;
            position.end_column = None;
            position.length = None;
        }
    }
}

fn expand_line_removal(source: &str, span: SourceSpan) -> (usize, usize) {
    let start = span.start_offset.min(source.len());
    let end = span.end_offset.min(source.len()).max(start);
    let line_start = source[..start].rfind('\n').map(|i| i + 1).unwrap_or(0);
    let line_end = match source[end..].find('\n') {
        Some(index) => end + index + 1,
        None => source.len(),
    };
    let mut remove_start = line_start;
    let mut remove_end = line_end;
    let mut removed_prev_blank = false;
    if line_start > 0 {
        let previous_end = line_start - 1;
        let previous_start = source[..previous_end]
            .rfind('\n')
            .map(|i| i + 1)
            .unwrap_or(0);
        if source[previous_start..previous_end].trim().is_empty() {
            remove_start = previous_start;
            removed_prev_blank = true;
        }
    }
    if !removed_prev_blank && remove_end < source.len() {
        let next_end = match source[remove_end..].find('\n') {
            Some(index) => remove_end + index + 1,
            None => source.len(),
        };
        if source[remove_end..next_end].trim().is_empty() {
            remove_end = next_end;
        }
    }
    (remove_start, remove_end)
}

struct InsertPlan {
    edit: TextEdit,
    assignment_start: usize,
    assignment_end: usize,
    value_start: usize,
    value_end: usize,
    name_start: usize,
    name_end: usize,
}

fn plan_insert_attribute(
    source: &str,
    instance_span: SourceSpan,
    name: &str,
    literal: Option<&LmlLiteral>,
) -> Result<InsertPlan, String> {
    let start = instance_span.start_offset.min(source.len());
    let end = instance_span.end_offset.min(source.len()).max(start);
    let slice = source
        .get(start..end)
        .ok_or_else(|| "instance span is out of range".to_string())?;
    let close_relative = slice
        .rfind('}')
        .ok_or_else(|| "instance has no closing brace".to_string())?;
    let close = start + close_relative;
    let raw_line_start = source[..close].rfind('\n').map(|i| i + 1).unwrap_or(0);
    let (line_start, indent) = if source[raw_line_start..close]
        .chars()
        .all(|ch| ch == ' ' || ch == '\t')
    {
        (raw_line_start, source[raw_line_start..close].to_string())
    } else {
        (close, String::new())
    };
    let before = &source[..line_start];
    let body_nonempty = !before.trim_end().ends_with('{');
    let attr_indent = format!("{indent}  ");
    let assignment = render_assignment(name, literal, false);
    let line_text = format!("{attr_indent}{assignment}");
    let leading = if body_nonempty { "\n" } else { "" };
    let replacement = format!("{leading}{line_text}\n");
    let edit = TextEdit {
        start: line_start,
        end: line_start,
        replacement,
    };
    let attr_start = line_start + leading.len();
    let assignment_start = attr_start + attr_indent.len();
    let assignment_end = assignment_start + assignment.len();
    let rendered_len = render_literal_value(literal).len();
    let value_start = assignment_end.saturating_sub(rendered_len);
    let value_end = assignment_end;
    let name_text = quote_scalar(name);
    let name_start = assignment_start;
    let name_end = name_start + name_text.len();
    Ok(InsertPlan {
        edit,
        assignment_start,
        assignment_end,
        value_start,
        value_end,
        name_start,
        name_end,
    })
}

// ---------------------------------------------------------------------------
// Position walking
// ---------------------------------------------------------------------------

fn walk_positions(document: &mut LmlDocument, visit: &mut impl FnMut(&mut SourcePosition)) {
    if let Some(position) = document.position.as_mut() {
        visit(position);
    }
    for class in &mut document.classes {
        walk_class_positions(class, visit);
    }
    for package in &mut document.packages {
        walk_package_positions(package, visit);
    }
    for enumeration in &mut document.enums {
        walk_enum_positions(enumeration, visit);
    }
    for data_type in &mut document.data_types {
        walk_data_type_positions(data_type, visit);
    }
    for primitive in &mut document.primitives {
        walk_primitive_positions(primitive, visit);
    }
    for mapping in &mut document.serialization_mappings {
        if let Some(position) = mapping.position.as_mut() {
            visit(position);
        }
    }
    for association in &mut document.associations {
        if let Some(position) = association.position.as_mut() {
            visit(position);
        }
    }
    for diagram in &mut document.diagrams {
        if let Some(position) = diagram.position.as_mut() {
            visit(position);
        }
    }
    if let Some(instance) = document.instance.as_deref_mut() {
        walk_instance_positions(instance, visit);
    }
    if let Some(collection) = document.instances.as_mut() {
        walk_instance_collection_positions(collection, visit);
    }
    for grammar in &mut document.grammars {
        if let Some(position) = grammar.position.as_mut() {
            visit(position);
        }
    }
}

fn walk_attribute_positions(
    attribute: &mut LmlAttribute,
    visit: &mut impl FnMut(&mut SourcePosition),
) {
    if let Some(position) = attribute.position.as_mut() {
        visit(position);
    }
    if let Some(position) = attribute.value_position.as_mut() {
        visit(position);
    }
    if let Some(position) = attribute.statement_position.as_mut() {
        visit(position);
    }
    for property in &mut attribute.properties {
        walk_attribute_positions(property, visit);
    }
    for nested in &mut attribute.attributes {
        walk_attribute_positions(nested, visit);
    }
    for instance in &mut attribute.instances {
        walk_instance_positions(instance, visit);
    }
}

fn walk_instance_positions(
    instance: &mut LmlInstance,
    visit: &mut impl FnMut(&mut SourcePosition),
) {
    if let Some(position) = instance.position.as_mut() {
        visit(position);
    }
    for attribute in &mut instance.attributes {
        walk_attribute_positions(attribute, visit);
    }
    for entry in &mut instance.template {
        walk_attribute_positions(entry, visit);
    }
    if let Some(nested) = instance.instance.as_deref_mut() {
        walk_instance_positions(nested, visit);
    }
}

fn walk_instance_collection_positions(
    collection: &mut LmlInstanceCollection,
    visit: &mut impl FnMut(&mut SourcePosition),
) {
    if let Some(position) = collection.position.as_mut() {
        visit(position);
    }
    for instance in &mut collection.instances {
        walk_instance_positions(instance, visit);
    }
    for import in &mut collection.imports {
        for attribute in &mut import.attributes {
            walk_attribute_positions(attribute, visit);
        }
    }
    for export in &mut collection.exports {
        for attribute in &mut export.attributes {
            walk_attribute_positions(attribute, visit);
        }
    }
}

fn walk_class_positions(class: &mut LmlUmlClass, visit: &mut impl FnMut(&mut SourcePosition)) {
    if let Some(position) = class.position.as_mut() {
        visit(position);
    }
    for attribute in &mut class.attributes {
        walk_attribute_positions(attribute, visit);
    }
    for constraint in &mut class.constraints {
        if let Some(position) = constraint.position.as_mut() {
            visit(position);
        }
    }
    for operation in &mut class.operations {
        if let Some(position) = operation.position.as_mut() {
            visit(position);
        }
    }
    for data_type in &mut class.data_types {
        walk_data_type_positions(data_type, visit);
    }
    for association in &mut class.associations {
        if let Some(position) = association.position.as_mut() {
            visit(position);
        }
    }
    for mapping in &mut class.serialization_mappings {
        if let Some(position) = mapping.position.as_mut() {
            visit(position);
        }
    }
    if let Some(namespace) = class.xml_namespace.as_mut() {
        if let Some(position) = namespace.position.as_mut() {
            visit(position);
        }
    }
}

fn walk_enum_positions(enumeration: &mut LmlEnum, visit: &mut impl FnMut(&mut SourcePosition)) {
    if let Some(position) = enumeration.position.as_mut() {
        visit(position);
    }
    for attribute in &mut enumeration.attributes {
        walk_attribute_positions(attribute, visit);
    }
    for field in &mut enumeration.member_fields {
        if let Some(position) = field.position.as_mut() {
            visit(position);
        }
    }
    for operation in &mut enumeration.operations {
        if let Some(position) = operation.position.as_mut() {
            visit(position);
        }
    }
    for value in &mut enumeration.values {
        if let Some(position) = value.position.as_mut() {
            visit(position);
        }
    }
}

fn walk_data_type_positions(
    data_type: &mut LmlDataType,
    visit: &mut impl FnMut(&mut SourcePosition),
) {
    if let Some(position) = data_type.position.as_mut() {
        visit(position);
    }
    for attribute in &mut data_type.attributes {
        walk_attribute_positions(attribute, visit);
    }
    for constraint in &mut data_type.constraints {
        if let Some(position) = constraint.position.as_mut() {
            visit(position);
        }
    }
    for operation in &mut data_type.operations {
        if let Some(position) = operation.position.as_mut() {
            visit(position);
        }
    }
    for nested in &mut data_type.data_types {
        walk_data_type_positions(nested, visit);
    }
    for association in &mut data_type.associations {
        if let Some(position) = association.position.as_mut() {
            visit(position);
        }
    }
    for mapping in &mut data_type.serialization_mappings {
        if let Some(position) = mapping.position.as_mut() {
            visit(position);
        }
    }
}

fn walk_primitive_positions(
    primitive: &mut LmlPrimitiveType,
    visit: &mut impl FnMut(&mut SourcePosition),
) {
    if let Some(position) = primitive.position.as_mut() {
        visit(position);
    }
    for attribute in &mut primitive.attributes {
        walk_attribute_positions(attribute, visit);
    }
    for operation in &mut primitive.operations {
        if let Some(position) = operation.position.as_mut() {
            visit(position);
        }
    }
    for association in &mut primitive.associations {
        if let Some(position) = association.position.as_mut() {
            visit(position);
        }
    }
}

fn walk_package_positions(package: &mut LmlPackage, visit: &mut impl FnMut(&mut SourcePosition)) {
    if let Some(position) = package.position.as_mut() {
        visit(position);
    }
    for class in &mut package.classes {
        walk_class_positions(class, visit);
    }
    for enumeration in &mut package.enums {
        walk_enum_positions(enumeration, visit);
    }
    for data_type in &mut package.data_types {
        walk_data_type_positions(data_type, visit);
    }
    for nested in &mut package.packages {
        walk_package_positions(nested, visit);
    }
    for diagram in &mut package.diagrams {
        if let Some(position) = diagram.position.as_mut() {
            visit(position);
        }
    }
}

// ---------------------------------------------------------------------------
// Instance locators
// ---------------------------------------------------------------------------

fn locate_instance<'a>(
    document: &'a LmlDocument,
    locator: &[InstanceStep],
) -> Option<&'a LmlInstance> {
    let first = locator.first()?;
    match first {
        InstanceStep::Top => locate_in_instance(document.instance.as_deref()?, &locator[1..]),
        InstanceStep::Collection(index) => locate_in_instance(
            document.instances.as_ref()?.instances.get(*index)?,
            &locator[1..],
        ),
        _ => None,
    }
}

fn locate_in_instance<'a>(
    instance: &'a LmlInstance,
    locator: &[InstanceStep],
) -> Option<&'a LmlInstance> {
    let Some(first) = locator.first() else {
        return Some(instance);
    };
    match first {
        InstanceStep::Nested => locate_in_instance(instance.instance.as_deref()?, &locator[1..]),
        InstanceStep::Attribute {
            attribute,
            instance: index,
        } => {
            let attr = instance.attributes.get(*attribute)?;
            locate_in_instance(attr.instances.get(*index)?, &locator[1..])
        }
        _ => None,
    }
}

fn locate_instance_mut<'a>(
    document: &'a mut LmlDocument,
    locator: &[InstanceStep],
) -> Option<&'a mut LmlInstance> {
    let first = locator.first()?;
    match first {
        InstanceStep::Top => {
            locate_in_instance_mut(document.instance.as_deref_mut()?, &locator[1..])
        }
        InstanceStep::Collection(index) => locate_in_instance_mut(
            document.instances.as_mut()?.instances.get_mut(*index)?,
            &locator[1..],
        ),
        _ => None,
    }
}

fn locate_in_instance_mut<'a>(
    instance: &'a mut LmlInstance,
    locator: &[InstanceStep],
) -> Option<&'a mut LmlInstance> {
    let Some(first) = locator.first() else {
        return Some(instance);
    };
    match first {
        InstanceStep::Nested => {
            locate_in_instance_mut(instance.instance.as_deref_mut()?, &locator[1..])
        }
        InstanceStep::Attribute {
            attribute,
            instance: index,
        } => {
            let attr = instance.attributes.get_mut(*attribute)?;
            locate_in_instance_mut(attr.instances.get_mut(*index)?, &locator[1..])
        }
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Diagnostics and validation
// ---------------------------------------------------------------------------

fn diagnostic_from_lml_error(error: &LmlError) -> LiveDiagnostic {
    let code = error.code.clone().unwrap_or_else(|| {
        if error.message.to_ascii_lowercase().contains("block comment") {
            "parse/LML-002".into()
        } else {
            "parse/LML-001".into()
        }
    });
    let remedy = match code.as_str() {
        "parse/LML-001" => Some("Fix the syntax at the reported position."),
        "parse/LML-002" => Some("Terminate the block comment with */."),
        _ => None,
    };
    let mut diagnostic = LiveDiagnostic::new(code, error.message.clone());
    if let Some(remedy) = remedy {
        diagnostic.remedy = Some(remedy.to_string());
    }
    if let Some(span) = error.span {
        diagnostic.span = Some(span);
    } else if let (Some(line), Some(column)) = (error.line, error.column) {
        diagnostic.span = Some(SourceSpan::new(0, 0, line, column, line, column));
    }
    diagnostic
}

fn diagnostic_for_graph_error(
    error: &GraphError,
    span: Option<SourceSpan>,
    path: Option<String>,
) -> LiveDiagnostic {
    let normalized = match error.code {
        ErrorCode::CastFailed | ErrorCode::TypeMismatch => Some((
            "validation/LML-V04",
            "Use a value matching the declared primitive type.",
        )),
        ErrorCode::RequiredAttribute => Some((
            "validation/LML-V03",
            "Populate the mandatory attribute on the instance.",
        )),
        ErrorCode::UnknownAttribute => Some((
            "validation/LML-V06",
            "Declare the attribute or remove it from the instance.",
        )),
        _ => None,
    };
    match normalized {
        Some((code, remedy)) => LiveDiagnostic::new(code, error.message.clone())
            .with_span(span)
            .with_path(path)
            .with_remedy(Some(remedy.into())),
        None => LiveDiagnostic::new(format!("graph/{}", error.code.as_str()), error.to_string())
            .with_span(span)
            .with_path(path),
    }
}

fn validate_schema(document: &LmlDocument, diagnostics: &mut Vec<LiveDiagnostic>) {
    let mut class_names: BTreeMap<String, SourceSpan> = BTreeMap::new();
    for class in &document.classes {
        check_class_schema(class, &mut class_names, diagnostics);
    }
    for package in &document.packages {
        check_package_schema(package, &mut class_names, diagnostics);
    }
}

fn check_package_schema(
    package: &LmlPackage,
    class_names: &mut BTreeMap<String, SourceSpan>,
    diagnostics: &mut Vec<LiveDiagnostic>,
) {
    for class in &package.classes {
        check_class_schema(class, class_names, diagnostics);
    }
    for nested in &package.packages {
        check_package_schema(nested, class_names, diagnostics);
    }
}

fn check_class_schema(
    class: &LmlUmlClass,
    class_names: &mut BTreeMap<String, SourceSpan>,
    diagnostics: &mut Vec<LiveDiagnostic>,
) {
    let class_name = class.name_str();
    if !class_name.is_empty() {
        if class_names.contains_key(class_name) {
            diagnostics.push(
                LiveDiagnostic::new(
                    "validation/LML-V01",
                    format!("duplicate definition of class {class_name}"),
                )
                .with_span(class.position.as_ref().and_then(SourcePosition::span))
                .with_path(Some(format!("class:{class_name}")))
                .with_remedy(Some("Rename or remove the duplicate definition.".into())),
            );
        } else if let Some(span) = class.position.as_ref().and_then(SourcePosition::span) {
            class_names.insert(class_name.to_string(), span);
        }
    }
    let mut attribute_names: BTreeMap<&str, ()> = BTreeMap::new();
    for attribute in &class.attributes {
        let name = attribute.name_str();
        if name.is_empty() {
            continue;
        }
        if attribute_names.insert(name, ()).is_some() {
            diagnostics.push(
                LiveDiagnostic::new(
                    "validation/LML-V02",
                    format!("duplicate attribute {name} on class {class_name}"),
                )
                .with_span(
                    attribute
                        .position
                        .as_ref()
                        .and_then(SourcePosition::span)
                        .or_else(|| class.position.as_ref().and_then(SourcePosition::span)),
                )
                .with_path(Some(format!("class:{class_name}.attribute:{name}")))
                .with_remedy(Some("Rename or remove the duplicate attribute.".into())),
            );
        }
    }
}

fn validate_instances(
    document: &LmlDocument,
    compiled: &CompiledModel,
    diagnostics: &mut Vec<LiveDiagnostic>,
) {
    fn walk(
        instance: &LmlInstance,
        path: &str,
        compiled: &CompiledModel,
        diagnostics: &mut Vec<LiveDiagnostic>,
    ) {
        validate_one_instance(instance, path, compiled, diagnostics);
        for attribute in &instance.attributes {
            let name = attribute.name_str();
            for (child_index, child) in attribute.instances.iter().enumerate() {
                walk(
                    child,
                    &format!("{path}.{name}[{child_index}]"),
                    compiled,
                    diagnostics,
                );
            }
        }
        if let Some(nested) = instance.instance.as_deref() {
            walk(nested, &format!("{path}.instance"), compiled, diagnostics);
        }
    }
    if let Some(instance) = document.instance.as_deref() {
        walk(instance, "instance", compiled, diagnostics);
    }
    if let Some(collection) = &document.instances {
        for (index, instance) in collection.instances.iter().enumerate() {
            walk(
                instance,
                &format!("instances[{index}]"),
                compiled,
                diagnostics,
            );
        }
    }
}

fn validate_one_instance(
    instance: &LmlInstance,
    path: &str,
    compiled: &CompiledModel,
    diagnostics: &mut Vec<LiveDiagnostic>,
) {
    let model_id = instance_model_id(instance);
    let class = compiled.classes.get(&model_id);
    let instance_span = instance.position.as_ref().and_then(SourcePosition::span);
    if let Some(class) = class {
        for attribute_def in &class.attributes {
            if !attribute_def.required {
                continue;
            }
            let present = instance.attributes.iter().any(|attribute| {
                attribute.name_str() == attribute_def.name
                    && (attribute
                        .value
                        .as_ref()
                        .is_some_and(|literal| !literal.is_null())
                        || !attribute.instances.is_empty())
            });
            if !present {
                diagnostics.push(
                    LiveDiagnostic::new(
                        "validation/LML-V03",
                        format!(
                            "required attribute {} is missing on instance {}",
                            attribute_def.name, model_id
                        ),
                    )
                    .with_span(instance_span)
                    .with_path(Some(format!("{path}.{}", attribute_def.name)))
                    .with_remedy(Some(
                        "Populate the mandatory attribute on the instance.".into(),
                    )),
                );
            }
        }
        for attribute in &instance.attributes {
            if is_residue_attribute(attribute) {
                continue;
            }
            let name = attribute.name_str();
            let value_span = attribute
                .value_position
                .as_ref()
                .and_then(SourcePosition::span)
                .or_else(|| attribute_span(attribute));
            let attribute_def = class.attributes.iter().find(|def| def.name == name);
            let Some(attribute_def) = attribute_def else {
                if name != "definition" && name != "Comment" {
                    diagnostics.push(
                        LiveDiagnostic::new(
                            "validation/LML-V06",
                            format!("attribute {name} is not declared on class {model_id}"),
                        )
                        .with_span(
                            attribute
                                .position
                                .as_ref()
                                .and_then(SourcePosition::span)
                                .or(value_span),
                        )
                        .with_path(Some(format!("{path}.{name}")))
                        .with_remedy(Some(
                            "Declare the attribute or remove it from the instance.".into(),
                        )),
                    );
                }
                continue;
            };
            if let Some(literal) = &attribute.value {
                if !attribute_def.values.is_empty() {
                    let mut allowed = true;
                    check_value_set(literal, &attribute_def.values, &mut |text| {
                        allowed = false;
                        diagnostics.push(
                            LiveDiagnostic::new(
                                "validation/LML-V05",
                                format!(
                                    "value {text:?} of {name} is not one of the declared values"
                                ),
                            )
                            .with_span(value_span)
                            .with_path(Some(format!("{path}.{name}")))
                            .with_remedy(Some(
                                "Use one of the values declared for the attribute.".into(),
                            )),
                        );
                    });
                    let _ = allowed;
                }
                if let Some(pattern) = &attribute_def.pattern {
                    match regex::Regex::new(pattern) {
                        Err(error) => diagnostics.push(
                            LiveDiagnostic::new(
                                "validation/LML-V10",
                                format!("pattern /{pattern}/ does not compile: {error}"),
                            )
                            .with_span(
                                attribute
                                    .position
                                    .as_ref()
                                    .and_then(SourcePosition::span)
                                    .or(value_span),
                            )
                            .with_path(Some(format!("{path}.{name}")))
                            .with_remedy(Some(
                                "Fix the attribute pattern so that it compiles.".into(),
                            )),
                        ),
                        Ok(regex) => {
                            let mut mismatch = None;
                            check_pattern(literal, &regex, &mut |text| {
                                if mismatch.is_none() {
                                    mismatch = Some(text);
                                }
                            });
                            if let Some(text) = mismatch {
                                diagnostics.push(
                                    LiveDiagnostic::new(
                                        "validation/LML-V09",
                                        format!(
                                            "value {text:?} of {name} does not match /{pattern}/"
                                        ),
                                    )
                                    .with_span(value_span)
                                    .with_path(Some(format!("{path}.{name}")))
                                    .with_remedy(Some(
                                        "Use a value matching the attribute pattern.".into(),
                                    )),
                                );
                            }
                        }
                    }
                }
                if let Some(builtin) = builtin_of_resolved(&attribute_def.resolved_type) {
                    let mut errors = Vec::new();
                    check_literal_type(literal, &builtin, &mut |detail| errors.push(detail));
                    for detail in errors {
                        diagnostics.push(
                            LiveDiagnostic::new(
                                "validation/LML-V04",
                                format!("attribute {name}: {detail}"),
                            )
                            .with_span(value_span)
                            .with_path(Some(format!("{path}.{name}")))
                            .with_remedy(Some(
                                "Use a value matching the declared primitive type.".into(),
                            )),
                        );
                    }
                }
            }
        }
    }
}

fn builtin_of_resolved(resolved: &CompiledTypeRef) -> Option<BuiltinType> {
    match resolved {
        CompiledTypeRef::Collection(inner) => builtin_of_resolved(inner),
        CompiledTypeRef::Builtin(name) => builtin_from_name(name),
        _ => None,
    }
}

fn literal_scalar_text(literal: &LmlLiteral) -> Option<String> {
    match literal.as_value() {
        JsonValue::String(text) => Some(text.clone()),
        JsonValue::Bool(flag) => Some(flag.to_string()),
        JsonValue::Number(number) => Some(number.to_string()),
        _ => None,
    }
}

fn check_value_set(literal: &LmlLiteral, values: &[String], on_error: &mut impl FnMut(String)) {
    match literal.as_value() {
        JsonValue::Null => {}
        JsonValue::Array(items) => {
            for item in items {
                check_value_set(&LmlLiteral(item.clone()), values, on_error);
            }
        }
        _ => {
            if let Some(text) = literal_scalar_text(literal) {
                if !values.contains(&text) {
                    on_error(text);
                }
            }
        }
    }
}

fn check_pattern(literal: &LmlLiteral, regex: &regex::Regex, on_error: &mut impl FnMut(String)) {
    match literal.as_value() {
        JsonValue::Null => {}
        JsonValue::Array(items) => {
            for item in items {
                check_pattern(&LmlLiteral(item.clone()), regex, on_error);
            }
        }
        _ => {
            if let Some(text) = literal_scalar_text(literal) {
                if !regex.is_match(&text) {
                    on_error(text);
                }
            }
        }
    }
}

fn check_literal_type(
    literal: &LmlLiteral,
    builtin: &BuiltinType,
    on_error: &mut impl FnMut(String),
) {
    match literal.as_value() {
        JsonValue::Null => {}
        JsonValue::Array(items) => {
            for item in items {
                check_literal_type(&LmlLiteral(item.clone()), builtin, on_error);
            }
        }
        _ => {
            let value = if matches!(builtin, BuiltinType::Reference) {
                match literal.reference_path() {
                    Some(path) => NeutralValue::string(path),
                    None => NeutralValue::from(literal.as_value().clone()),
                }
            } else {
                NeutralValue::from(literal.as_value().clone())
            };
            if let Err(error) = cast_builtin(builtin, &value) {
                on_error(error.to_string());
            }
        }
    }
}
