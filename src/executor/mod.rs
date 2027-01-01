//! Explicit frame-stack plan executor for key-value formats.
//!
//! Hydration and emission use heap-allocated frame stacks with one frame per
//! model under construction, so depth is bounded by the heap and never by the
//! call stack (a 20,000-level recursive model graph hydrates and emits
//! without overflow). Hydrated models live in a flat arena; nested models are
//! `NodeId` references, keeping both the object graph and its drop shallow.

pub mod cast;
mod delta;
mod emit;
mod hydrate;
pub mod xml;

pub use cast::cast_builtin;
pub use xml::{XmlAttribute, XmlDocument, XmlElement, XmlName, XmlNamespaceDecl, XmlNode};

use crate::contracts::{BuiltinType, ContentToken, TypeBindings};
use crate::host::{self, HostBridge, HostCall, HostDirection, HostRefusal, HostReply};
use crate::plan::{
    KvRow, KvValueMap, PlanError, PlanFormat, PlanGraph, PlanId, Refusal, RuntimeValueMapOverrides,
    ScalarType,
};
use crate::value::{ObjectMap, Value};
use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

pub type NodeId = usize;

/// A cast scalar value: booleans, or a typed exact lexical string.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScalarValue {
    Boolean(bool),
    Text { builtin: BuiltinType, value: String },
}

impl ScalarValue {
    pub fn text(builtin: BuiltinType, value: impl Into<String>) -> Self {
        Self::Text {
            builtin,
            value: value.into(),
        }
    }

    pub fn is_boolean(&self) -> bool {
        matches!(self, Self::Boolean(_))
    }

    pub fn as_boolean(&self) -> Option<bool> {
        match self {
            Self::Boolean(value) => Some(*value),
            Self::Text { .. } => None,
        }
    }

    pub fn builtin(&self) -> Option<&BuiltinType> {
        match self {
            Self::Text { builtin, .. } => Some(builtin),
            Self::Boolean(_) => None,
        }
    }

    pub fn as_text(&self) -> Option<&str> {
        match self {
            Self::Text { value, .. } => Some(value),
            Self::Boolean(_) => None,
        }
    }

    pub fn text_value(&self) -> Option<&str> {
        self.as_text()
    }
}

/// A hydrated attribute value. Nested models are arena references, so the
/// value tree itself is shallow for recursive model graphs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HydratedValue {
    Null,
    Scalar(ScalarValue),
    Array(Vec<HydratedValue>),
    /// A neutral value carried verbatim (builtin `hash`, unmapped extras).
    Raw(Value),
    Model(NodeId),
}

impl HydratedValue {
    pub fn as_scalar(&self) -> Option<&ScalarValue> {
        match self {
            Self::Scalar(value) => Some(value),
            _ => None,
        }
    }

    pub fn as_text(&self) -> Option<&str> {
        self.as_scalar().and_then(ScalarValue::as_text)
    }

    pub fn as_boolean(&self) -> Option<bool> {
        self.as_scalar().and_then(ScalarValue::as_boolean)
    }

    pub fn as_array(&self) -> Option<&[HydratedValue]> {
        match self {
            Self::Array(items) => Some(items),
            _ => None,
        }
    }

    pub fn as_model(&self) -> Option<NodeId> {
        match self {
            Self::Model(id) => Some(*id),
            _ => None,
        }
    }

    pub fn as_raw(&self) -> Option<&Value> {
        match self {
            Self::Raw(value) => Some(value),
            _ => None,
        }
    }

    pub fn is_null(&self) -> bool {
        matches!(self, Self::Null)
    }
}

/// Per-attribute field state. `Absent` is distinct from an explicit `Null`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FieldValue {
    Absent,
    Null,
    Value(HydratedValue),
}

impl FieldValue {
    pub fn is_absent(&self) -> bool {
        matches!(self, Self::Absent)
    }

    pub fn is_null(&self) -> bool {
        matches!(self, Self::Null)
    }

    pub fn value(&self) -> Option<&HydratedValue> {
        match self {
            Self::Value(value) => Some(value),
            Self::Absent | Self::Null => None,
        }
    }

    pub fn into_value(self) -> Option<HydratedValue> {
        match self {
            Self::Value(value) => Some(value),
            Self::Absent | Self::Null => None,
        }
    }
}

/// One hydrated model instance in the document arena.
///
/// `present_attributes` records the attributes hydrated from a key actually
/// present in the source document (as opposed to values materialized by the
/// compiled absent action for an omitted key). Host bindings use it to honor
/// the Ruby construction seam: custom-`new` classes receive only present
/// attributes, and absent aliases must not clobber a present sibling.
///
/// Equality compares the wire-visible state (`plan_id`, `model`, `fields`);
/// presence is host-side provenance and is not carried by the document wire.
#[derive(Clone, Debug)]
pub struct HydratedModel {
    pub plan_id: PlanId,
    pub model: String,
    pub fields: Vec<(String, FieldValue)>,
    pub present_attributes: std::collections::BTreeSet<String>,
    /// Ordered-content tokens for mixed-content models: the document order of
    /// element children and text segments, referencing `(attribute, index)`.
    pub content_order: Vec<ContentToken>,
}

impl PartialEq for HydratedModel {
    fn eq(&self, other: &Self) -> bool {
        self.plan_id == other.plan_id
            && self.model == other.model
            && self.fields == other.fields
            && self.content_order == other.content_order
    }
}

impl Eq for HydratedModel {}

impl HydratedModel {
    pub fn new(plan_id: impl Into<PlanId>, model: impl Into<String>) -> Self {
        Self {
            plan_id: plan_id.into(),
            model: model.into(),
            fields: Vec::new(),
            present_attributes: std::collections::BTreeSet::new(),
            content_order: Vec::new(),
        }
    }

    /// Whether `attribute` was hydrated from a key present in the document.
    pub fn is_present(&self, attribute: &str) -> bool {
        self.present_attributes.contains(attribute)
    }

    pub fn field(&self, attribute: &str) -> Option<&FieldValue> {
        self.fields
            .iter()
            .find(|(name, _)| name == attribute)
            .map(|(_, value)| value)
    }

    pub fn field_mut(&mut self, attribute: &str) -> Option<&mut FieldValue> {
        self.fields
            .iter_mut()
            .find(|(name, _)| name == attribute)
            .map(|(_, value)| value)
    }

    pub fn value(&self, attribute: &str) -> Option<&HydratedValue> {
        self.field(attribute).and_then(FieldValue::value)
    }

    pub fn set_field(&mut self, attribute: impl Into<String>, value: FieldValue) {
        let attribute = attribute.into();
        if let Some((_, slot)) = self.fields.iter_mut().find(|(name, _)| name == &attribute) {
            *slot = value;
        } else {
            self.fields.push((attribute, value));
        }
    }
}

/// A hydrated document: root instance plus the flat node arena.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HydratedDocument {
    pub root: NodeId,
    pub nodes: Vec<HydratedModel>,
    /// Namespace prefixes observed on the parsed document (`uri` → prefix).
    /// XML emission uses them to preserve prefixed input spellings.
    pub namespace_prefixes: BTreeMap<String, String>,
}

/// Convert one hydrated attribute value into its neutral document shape.
///
/// Nested model nodes are expanded through [`model_snapshot`]; arrays map
/// their items; raw values are carried verbatim; scalar lexical text keeps its
/// exact spelling.
pub(crate) fn hydrated_value_neutral(value: &HydratedValue, nodes: &[HydratedModel]) -> Value {
    match value {
        HydratedValue::Null => Value::Null,
        HydratedValue::Scalar(scalar) => match scalar {
            ScalarValue::Boolean(flag) => Value::Bool(*flag),
            ScalarValue::Text { value, .. } => Value::String(value.clone()),
        },
        HydratedValue::Array(items) => Value::Array(
            items
                .iter()
                .map(|item| hydrated_value_neutral(item, nodes))
                .collect(),
        ),
        HydratedValue::Raw(value) => value.clone(),
        HydratedValue::Model(node) => model_snapshot(nodes, *node),
    }
}

/// Expand a hydrated model node into a neutral object (attribute name →
/// neutral value), omitting absent fields.
pub(crate) fn model_snapshot(nodes: &[HydratedModel], node: NodeId) -> Value {
    snapshot_fields(&nodes[node].fields, nodes)
}

/// Expand a field list into a neutral object using the same rules as
/// [`model_snapshot`]. Used by hydration hooks, where the current frame's
/// fields are not yet a document node.
pub(crate) fn snapshot_fields<'a>(
    fields: &'a [(String, FieldValue)],
    nodes: &'a [HydratedModel],
) -> Value {
    struct SnapshotFrame<'a> {
        fields: &'a [(String, FieldValue)],
        index: usize,
        object: ObjectMap,
        pending_field: Option<String>,
    }

    let mut stack = vec![SnapshotFrame {
        fields,
        index: 0,
        object: ObjectMap::new(),
        pending_field: None,
    }];
    let mut child_value: Option<Value> = None;
    loop {
        let frame = stack.last_mut().expect("snapshot stack is never empty");
        if let (Some(field), Some(value)) = (frame.pending_field.take(), child_value.take()) {
            frame.object.insert(field, value);
        }
        if frame.index >= frame.fields.len() {
            let value = Value::Object(std::mem::take(&mut frame.object));
            stack.pop();
            match stack.last_mut() {
                Some(_) => {
                    child_value = Some(value);
                    continue;
                }
                None => return value,
            }
        }
        let (name, field) = &frame.fields[frame.index];
        frame.index += 1;
        match field {
            FieldValue::Absent => {}
            FieldValue::Null => {
                frame.object.insert(name.clone(), Value::Null);
            }
            FieldValue::Value(HydratedValue::Model(child)) => {
                frame.pending_field = Some(name.clone());
                stack.push(SnapshotFrame {
                    fields: &nodes[*child].fields,
                    index: 0,
                    object: ObjectMap::new(),
                    pending_field: None,
                });
            }
            FieldValue::Value(value) => {
                let converted = hydrated_value_neutral(value, nodes);
                frame.object.insert(name.clone(), converted);
            }
        }
    }
}

impl HydratedDocument {
    /// Neutral object snapshot of one model node (attribute name → neutral
    /// value), used for host callback context.
    pub fn snapshot(&self, node: NodeId) -> Value {
        model_snapshot(&self.nodes, node)
    }

    pub fn new(plan_id: impl Into<PlanId>, model: impl Into<String>) -> Self {
        Self {
            root: 0,
            nodes: vec![HydratedModel::new(plan_id, model)],
            namespace_prefixes: BTreeMap::new(),
        }
    }

    pub fn from_node(plan_id: impl Into<PlanId>, model: impl Into<String>) -> (Self, NodeId) {
        Self {
            root: 0,
            nodes: vec![HydratedModel::new(plan_id, model)],
            namespace_prefixes: BTreeMap::new(),
        }
        .into_pair()
    }

    fn into_pair(self) -> (Self, NodeId) {
        let root = self.root;
        (self, root)
    }

    pub fn add_node(&mut self, plan_id: impl Into<PlanId>, model: impl Into<String>) -> NodeId {
        let id = self.nodes.len();
        self.nodes.push(HydratedModel::new(plan_id, model));
        id
    }

    pub fn node(&self, id: NodeId) -> &HydratedModel {
        &self.nodes[id]
    }

    pub fn node_mut(&mut self, id: NodeId) -> &mut HydratedModel {
        &mut self.nodes[id]
    }

    pub fn root_node(&self) -> &HydratedModel {
        &self.nodes[self.root]
    }

    pub fn root_model_mut(&mut self) -> &mut HydratedModel {
        &mut self.nodes[self.root]
    }

    pub fn set_field(&mut self, node: NodeId, attribute: impl Into<String>, value: FieldValue) {
        self.nodes[node].set_field(attribute, value);
    }

    pub fn set_root_field(&mut self, attribute: impl Into<String>, value: FieldValue) {
        self.nodes[self.root].set_field(attribute, value);
    }

    pub fn field(&self, node: NodeId, attribute: &str) -> Option<&FieldValue> {
        self.nodes[node].field(attribute)
    }
}

/// A host-supplied native cast for an explicitly bound custom value type.
pub type CustomCastFn = fn(&Value) -> Result<HydratedValue, ExecutionError>;

/// Execution options for hydration.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HydrateOptions {
    /// Runtime value-map overrides (`nil:`, `empty:`, `omitted:`) force the
    /// interpretive absent path, which this native executor refuses.
    pub runtime_value_map_override: bool,
}

/// The native KV plan executor.
#[derive(Clone, Default)]
pub struct Executor {
    type_bindings: TypeBindings,
    custom_casts: BTreeMap<String, CustomCastFn>,
    /// Preserve the authored exact decimal lexical text (including signed zero
    /// and authored precision) when casting; the portable declaration runtime
    /// uses this for byte-identical round trips of Ruby's BigDecimal wire.
    preserve_decimal_lexical: bool,
    /// Optional host callback bridge for executable hook slots, value
    /// transforms and executable defaults (lutaml-rs#228).
    host_bridge: Option<Arc<dyn HostBridge>>,
    /// Trusted binding table for runtime `value_map` overrides
    /// (`nil:`, `empty:`, `omitted:` state actions).
    runtime_value_map_overrides: RuntimeValueMapOverrides,
}

impl Executor {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_type_bindings(mut self, type_bindings: TypeBindings) -> Self {
        self.type_bindings = type_bindings;
        self
    }

    pub fn type_bindings(&self) -> &TypeBindings {
        &self.type_bindings
    }

    pub fn with_custom_cast(mut self, type_id: impl Into<String>, caster: CustomCastFn) -> Self {
        self.custom_casts.insert(type_id.into(), caster);
        self
    }

    pub fn with_portable_decimal_lexical(mut self, preserve: bool) -> Self {
        self.preserve_decimal_lexical = preserve;
        self
    }

    /// Install a host callback bridge for executable hook slots, value
    /// transforms and executable defaults.
    pub fn with_host_bridge(mut self, bridge: Arc<dyn HostBridge>) -> Self {
        self.host_bridge = Some(bridge);
        self
    }

    pub fn host_bridge(&self) -> Option<&dyn HostBridge> {
        self.host_bridge.as_deref()
    }

    /// Install the trusted runtime `value_map` override table. With it
    /// installed, hydration accepts the `runtime_value_map_override` request
    /// and overlays the state actions on each row's declared `from` map.
    pub fn with_runtime_value_map_overrides(mut self, overrides: RuntimeValueMapOverrides) -> Self {
        self.runtime_value_map_overrides = overrides;
        self
    }

    pub fn runtime_value_map_overrides(&self) -> &RuntimeValueMapOverrides {
        &self.runtime_value_map_overrides
    }

    /// A row's parsed `value_map` with the runtime overrides merged over its
    /// `from` state table (overrides take precedence).
    pub(crate) fn effective_value_map(
        &self,
        row: &KvRow,
        plan_id: &str,
    ) -> Result<Option<KvValueMap>, ExecutionError> {
        let parsed = row.parsed_value_map().map_err(|clause| {
            ExecutionError::Refusal(Refusal::UnsupportedShape {
                plan: plan_id.to_owned(),
                detail: "unsupported value_map entry".into(),
                clause,
            })
        })?;
        if self.runtime_value_map_overrides.is_empty() {
            return Ok(parsed);
        }
        let mut map = parsed.unwrap_or_default();
        self.runtime_value_map_overrides.apply_to_from(&mut map);
        Ok(Some(map))
    }

    pub fn register_custom_cast(&mut self, type_id: impl Into<String>, caster: CustomCastFn) {
        self.custom_casts.insert(type_id.into(), caster);
    }

    /// Hydrate a neutral document through the root plan.
    pub fn hydrate(
        &self,
        graph: &PlanGraph,
        plan_id: &str,
        input: &Value,
    ) -> Result<HydratedDocument, ExecutionError> {
        self.hydrate_with_options(graph, plan_id, input, &HydrateOptions::default())
    }

    pub fn hydrate_with_options(
        &self,
        graph: &PlanGraph,
        plan_id: &str,
        input: &Value,
        options: &HydrateOptions,
    ) -> Result<HydratedDocument, ExecutionError> {
        if options.runtime_value_map_override && self.runtime_value_map_overrides.is_empty() {
            return Err(ExecutionError::Refusal(Refusal::RuntimeValueMapOverride {
                plan: plan_id.to_owned(),
                attribute: None,
                clause: crate::plan::RefusalClause::KvRuntimeValueMapOverride,
            }));
        }
        self.gate_reachable(graph, plan_id, HostDirection::Read)?;
        let plan = graph
            .plan(plan_id)
            .ok_or_else(|| ExecutionError::UnknownPlan {
                plan_id: plan_id.to_owned(),
            })?;
        if plan.format == PlanFormat::Xml {
            return xml::hydrate_document(self, graph, plan_id, input);
        }
        if !plan.format.is_kv() {
            return Err(ExecutionError::UnsupportedFormat {
                plan_id: plan_id.to_owned(),
                format: plan.format,
            });
        }
        hydrate::hydrate_document(self, graph, plan_id, input)
    }

    /// Hydrate a `serde_json::Value` document.
    pub fn hydrate_serde(
        &self,
        graph: &PlanGraph,
        plan_id: &str,
        input: &serde_json::Value,
    ) -> Result<HydratedDocument, ExecutionError> {
        let value = Value::from(input);
        self.hydrate(graph, plan_id, &value)
    }

    /// Parse JSON with the crate's iterative parser, then hydrate.
    pub fn hydrate_json(
        &self,
        graph: &PlanGraph,
        plan_id: &str,
        input: &str,
    ) -> Result<HydratedDocument, ExecutionError> {
        let value = Value::parse_json(input).map_err(|error| ExecutionError::InvalidInput {
            detail: error.to_string(),
        })?;
        self.hydrate(graph, plan_id, &value)
    }

    /// Emit a hydrated document through the root plan with the explicit
    /// frame-stack serializer.
    pub fn emit(
        &self,
        graph: &PlanGraph,
        plan_id: &str,
        document: &HydratedDocument,
    ) -> Result<Value, ExecutionError> {
        self.gate_reachable(graph, plan_id, HostDirection::Write)?;
        let plan = graph
            .plan(plan_id)
            .ok_or_else(|| ExecutionError::UnknownPlan {
                plan_id: plan_id.to_owned(),
            })?;
        if plan.format == PlanFormat::Xml {
            return xml::emit_document(self, graph, plan_id, document);
        }
        if !plan.format.is_kv() {
            return Err(ExecutionError::UnsupportedFormat {
                plan_id: plan_id.to_owned(),
                format: plan.format,
            });
        }
        emit::emit_document(self, graph, plan_id, document)
    }

    /// Emit using the root node's own plan id.
    pub fn emit_root(
        &self,
        graph: &PlanGraph,
        document: &HydratedDocument,
    ) -> Result<Value, ExecutionError> {
        let plan_id = document.root_node().plan_id.clone();
        self.emit(graph, &plan_id, document)
    }

    /// Cast a declared row scalar type.
    pub(crate) fn cast_scalar_type(
        &self,
        scalar_type: &ScalarType,
        value: &Value,
    ) -> Result<HydratedValue, ExecutionError> {
        match scalar_type {
            ScalarType::Builtin(builtin) => {
                if self.preserve_decimal_lexical
                    && matches!(builtin, BuiltinType::Decimal | BuiltinType::Rational)
                {
                    if let Value::String(text) = value {
                        if crate::values::is_exact_decimal(text)
                            && crate::values::ExactDecimal::parse(text).is_ok()
                        {
                            return Ok(HydratedValue::Scalar(ScalarValue::Text {
                                builtin: builtin.clone(),
                                value: text.clone(),
                            }));
                        }
                    }
                }
                cast_builtin(builtin, value)
            }
            ScalarType::Custom(type_id) => {
                let binding = self
                    .type_bindings
                    .get(type_id)
                    .filter(|binding| !binding.rust_type.trim().is_empty());
                if binding.is_none() {
                    return Err(ExecutionError::Refusal(Refusal::CustomTypeWithoutBinding {
                        plan: String::new(),
                        attribute: String::new(),
                        type_id: type_id.clone(),
                        clause: crate::plan::RefusalClause::KvUnboundCustomType,
                    }));
                }
                let Some(caster) = self.custom_casts.get(type_id) else {
                    return Err(ExecutionError::CustomType {
                        type_id: type_id.clone(),
                        detail: "bound custom type has no native caster registered".into(),
                    });
                };
                caster(value)
            }
        }
    }

    pub(crate) fn gate_reachable(
        &self,
        graph: &PlanGraph,
        plan_id: &str,
        phase: HostDirection,
    ) -> Result<(), ExecutionError> {
        graph.validate().map_err(ExecutionError::Plan)?;
        let mut seen = std::collections::BTreeSet::new();
        let mut queue = vec![plan_id.to_owned()];
        while let Some(id) = queue.pop() {
            if !seen.insert(id.clone()) {
                continue;
            }
            let plan = graph.plan(&id).ok_or_else(|| ExecutionError::UnknownPlan {
                plan_id: id.clone(),
            })?;
            if let Some(refusal) = plan
                .refusals_with_host(&self.type_bindings, self.host_bridge.as_deref(), phase)
                .into_iter()
                .next()
            {
                return Err(ExecutionError::Refusal(refusal));
            }
            for referenced in plan.referenced_plans() {
                queue.push(referenced);
            }
        }
        Ok(())
    }

    /// Whether an installed host bridge with a matching protocol version has
    /// a handler for `call`.
    pub(crate) fn host_handles(&self, call: &HostCall) -> bool {
        match self.host_bridge.as_deref() {
            Some(bridge) => {
                bridge.protocol_version() == crate::host::HOST_PROTOCOL_VERSION
                    && bridge.handles(call)
            }
            None => false,
        }
    }

    /// Dispatch a host callback through the installed bridge.
    pub(crate) fn invoke_host(&self, call: &HostCall) -> Result<HostReply, ExecutionError> {
        host::dispatch(self.host_bridge.as_deref(), call).map_err(ExecutionError::HostRefusal)
    }

    /// Dispatch a host callback whose reply must be a neutral value.
    pub(crate) fn invoke_host_value(
        &self,
        call: &HostCall,
        value: Value,
    ) -> Result<Value, ExecutionError> {
        let call = call.clone().with_value(value);
        host::dispatch_value(self.host_bridge.as_deref(), &call)
            .map_err(ExecutionError::HostRefusal)
    }
}

/// A hydration lane adapter: turns lane-native bytes into a hydrated
/// document through the plan graph. Lanes are explicit per format; shape
/// refusals surface as `ExecutionError::Refusal`/`Fallback`, never a guess.
pub trait HydrationLane {
    fn format(&self) -> PlanFormat;
    fn family(&self) -> &'static str;
    fn hydrate_bytes(
        &self,
        executor: &Executor,
        graph: &PlanGraph,
        plan_id: &str,
        input: &[u8],
    ) -> Result<HydratedDocument, ExecutionError>;
}

/// An emission lane adapter: turns a hydrated document into lane-native
/// bytes through the plan graph.
pub trait EmissionLane {
    fn format(&self) -> PlanFormat;
    fn family(&self) -> &'static str;
    fn emit_bytes(
        &self,
        executor: &Executor,
        graph: &PlanGraph,
        plan_id: &str,
        document: &HydratedDocument,
    ) -> Result<Vec<u8>, ExecutionError>;
}

impl Executor {
    /// Hydrate lane-native bytes using the format's explicit lane adapter.
    pub fn hydrate_lane(
        &self,
        graph: &PlanGraph,
        plan_id: &str,
        input: &[u8],
    ) -> Result<HydratedDocument, ExecutionError> {
        crate::lanes::hydrate_lane(self, graph, plan_id, input)
    }

    /// Emit lane-native bytes using the format's explicit lane adapter.
    pub fn emit_lane(
        &self,
        graph: &PlanGraph,
        plan_id: &str,
        document: &HydratedDocument,
    ) -> Result<Vec<u8>, ExecutionError> {
        crate::lanes::emit_lane(self, graph, plan_id, document)
    }

    /// Hydrate every document of a stream plan (`jsonl`, `yamls`).
    pub fn hydrate_stream_lane(
        &self,
        graph: &PlanGraph,
        plan_id: &str,
        input: &[u8],
    ) -> Result<Vec<HydratedDocument>, ExecutionError> {
        crate::lanes::hydrate_stream_lane(self, graph, plan_id, input)
    }

    /// Emit documents through a stream plan (`jsonl`, `yamls`).
    pub fn emit_stream_lane(
        &self,
        graph: &PlanGraph,
        plan_id: &str,
        documents: &[HydratedDocument],
    ) -> Result<Vec<u8>, ExecutionError> {
        crate::lanes::emit_stream_lane(self, graph, plan_id, documents)
    }
}

impl fmt::Debug for Executor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Executor")
            .field(
                "type_bindings",
                &self.type_bindings.keys().collect::<Vec<_>>(),
            )
            .field("preserve_decimal_lexical", &self.preserve_decimal_lexical)
            .field(
                "custom_casts",
                &self.custom_casts.keys().collect::<Vec<_>>(),
            )
            .field("host_bridge", &self.host_bridge.is_some())
            .field(
                "runtime_value_map_overrides",
                &self.runtime_value_map_overrides,
            )
            .finish()
    }
}

/// Errors returned by the native executor. `Fallback` signals a shape the
/// plan does not cover (the host unwinds to the Ruby interpretive path);
/// `CyclicModel` is the `CyclicModelError` parity error.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExecutionError {
    Plan(PlanError),
    Refusal(Refusal),
    /// A host callback was required but no installed bridge handled it, the
    /// host refused it, or the host failed.
    HostRefusal(HostRefusal),
    UnknownPlan {
        plan_id: String,
    },
    UnsupportedFormat {
        plan_id: String,
        format: PlanFormat,
    },
    /// The format's compiled lane is not available in this build.
    LaneUnavailable {
        format: PlanFormat,
        lane: &'static str,
    },
    InvalidInput {
        detail: String,
    },
    NonObjectDocument {
        plan_id: String,
    },
    Fallback {
        plan_id: String,
        detail: String,
    },
    /// A polymorphic member document carried no matching discriminator value.
    UnknownDiscriminator {
        plan_id: String,
        detail: String,
    },
    Cast {
        builtin: String,
        value: String,
        detail: String,
    },
    CustomType {
        type_id: String,
        detail: String,
    },
    UnsupportedRow {
        plan_id: String,
        detail: String,
    },
    CyclicModel {
        plan_id: String,
        model: String,
    },
}

impl ExecutionError {
    pub fn is_cyclic(&self) -> bool {
        matches!(self, Self::CyclicModel { .. })
    }

    pub fn is_fallback(&self) -> bool {
        matches!(self, Self::Fallback { .. })
    }

    pub fn is_refusal(&self) -> bool {
        matches!(self, Self::Refusal(_) | Self::HostRefusal(_))
    }
}

impl fmt::Display for ExecutionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Plan(error) => write!(f, "{error}"),
            Self::Refusal(refusal) => write!(f, "refused: {refusal}"),
            Self::HostRefusal(refusal) => write!(f, "refused: {refusal}"),
            Self::UnknownPlan { plan_id } => write!(f, "unknown plan: {plan_id}"),
            Self::UnsupportedFormat { plan_id, format } => {
                write!(f, "plan {plan_id}: format {format} is not executable here")
            }
            Self::LaneUnavailable { format, lane } => {
                write!(
                    f,
                    "format {format}: lane {lane} is not enabled in this build"
                )
            }
            Self::InvalidInput { detail } => write!(f, "invalid input: {detail}"),
            Self::NonObjectDocument { plan_id } => {
                write!(f, "plan {plan_id}: document must be an object")
            }
            Self::Fallback { plan_id, detail } => {
                write!(f, "plan {plan_id}: fallback to interpretive walk: {detail}")
            }
            Self::UnknownDiscriminator { plan_id, detail } => {
                write!(f, "plan {plan_id}: unknown discriminator: {detail}")
            }
            Self::Cast {
                builtin,
                value,
                detail,
            } => write!(f, "cast to {builtin} failed for {value}: {detail}"),
            Self::CustomType { type_id, detail } => {
                write!(f, "custom type {type_id}: {detail}")
            }
            Self::UnsupportedRow { plan_id, detail } => {
                write!(f, "plan {plan_id}: unsupported row: {detail}")
            }
            Self::CyclicModel { plan_id, model } => write!(
                f,
                "CyclicModelError: model {model} (plan {plan_id}) is reachable from itself"
            ),
        }
    }
}

impl std::error::Error for ExecutionError {}

impl From<PlanError> for ExecutionError {
    fn from(error: PlanError) -> Self {
        Self::Plan(error)
    }
}

impl From<Refusal> for ExecutionError {
    fn from(refusal: Refusal) -> Self {
        Self::Refusal(refusal)
    }
}

impl From<HostRefusal> for ExecutionError {
    fn from(refusal: HostRefusal) -> Self {
        Self::HostRefusal(refusal)
    }
}
