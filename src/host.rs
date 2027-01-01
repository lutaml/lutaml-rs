//! Host-only feature bridge and callback contract (lutaml/lutaml-rs#228).
//!
//! Sixteen reviewed inventory rows are `ruby-host-only`: they execute Ruby
//! code (custom `with:` methods, value transformers, Proc defaults, evolution
//! blocks, delegates, derived attributes, custom collections, consolidation,
//! organization and imperative element order) or operate on live Ruby objects
//! (Store-backed `Type::Reference` resolution, runtime registers, namespace
//! bindings, the allocation guard and the Ruby-side native seam).
//!
//! Those features cannot run as portable Rust code, but they need not fall
//! back to the pure-Ruby lane either. This module defines the versioned bridge
//! between the Rust engine and a host runtime such as the Magnus extension in
//! `lutaml/lutaml`:
//!
//! * [`HostFeature`] — one capability atom per inventory row, carrying the
//!   stable refusal clause and the disposition ([`HostDisposition::Callback`]
//!   when the engine can dispatch a host callback, [`HostDisposition::Boundary`]
//!   when the row is an explicit host boundary with no callback).
//! * [`HostCall`] — the versioned request (`protocol_version`), typed
//!   [`HostCallKind`], model/wire/attribute/hook context and neutral payloads.
//! * [`HostReply`] — the response: a neutral value, model field updates,
//!   an updated document, a structured refusal with a named clause, or a host
//!   error.
//! * [`HostBridge`] — the trait a host implements (an in-process Rust mock,
//!   the Magnus binding, or a process/FFI bridge over the JSON wire).
//! * [`HostBindings`] — a closure-backed bridge embedders and tests register
//!   handlers on. Unregistered calls refuse with the feature's named clause;
//!   nothing is silently skipped.
//! * [`HostCall::to_json`]/[`HostCall::from_json`] and
//!   [`HostResponse::to_json`]/[`HostResponse::from_json`] — the JSON wire for
//!   the versioned protocol.
//!
//! The plan executor consults the bridge for the hooks a compiled plan can
//! carry today: custom `with:` hook slots on key-value rows (read and write),
//! host import/export transforms keyed by `(model, attribute, direction)` and
//! executable defaults for absent `Set` rows with no static default. Calls
//! that no installed handler answers refuse with the feature clause recorded
//! in [`HostFeature::clause`], so a model never runs with a hook dropped.
//!
//! `docs/parity/host-bridge.adoc` renders the same contract and feature
//! matrix for reviewers; `docs/parity/inventory.yaml` remains the separate
//! reviewed inventory.

use crate::capability::{
    clause_by_id, clause_detail, RefusalClause, HOST_PROTOCOL, LIBRARY_NATIVE_BRIDGE,
    MODEL_CONSOLIDATION, MODEL_CUSTOM_COLLECTION, MODEL_CUSTOM_METHOD, MODEL_DELEGATE,
    MODEL_DERIVED_ATTRIBUTE, MODEL_EVOLUTION_EXECUTABLE, MODEL_EXECUTABLE_DEFAULT,
    MODEL_IMPERATIVE_ELEMENT_ORDER, MODEL_NAMESPACE_BINDING, MODEL_ORGANIZATION,
    MODEL_RUNTIME_REGISTER, MODEL_TYPE_REFERENCE, MODEL_VALUE_TRANSFORMER,
    TYPE_UNINITIALIZED_CLASS_GUARD,
};
use crate::contracts::{ContractError, ErrorReason};
use crate::value::{ObjectMap, Value};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

/// The host callback protocol version this crate speaks. A call or host bridge
/// declaring any other version refuses with the `host.protocol` clause instead
/// of being interpreted with different semantics.
pub const HOST_PROTOCOL_VERSION: u32 = 1;

fn protocol_version() -> u32 {
    HOST_PROTOCOL_VERSION
}

fn null_value() -> Value {
    Value::Null
}

/// Direction of a host callback on the wire/model axis.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HostDirection {
    /// Wire → model: deserialization, hydration, a rule's `from` hook, a
    /// transform `import` or a delegate read.
    Read,
    /// Model → wire: serialization, emission, a rule's `to` hook, a
    /// transform `export` or a delegate write.
    Write,
}

impl HostDirection {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Write => "write",
        }
    }
}

impl fmt::Display for HostDirection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One reviewed `ruby-host-only` inventory row.
///
/// The serde spelling is the inventory row id (for example
/// `"custom-method"`), so the wire payload joins directly to
/// `docs/parity/inventory.yaml` and the capability matrix.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum HostFeature {
    #[serde(rename = "type.reference")]
    TypeReference,
    #[serde(rename = "type.uninitialized-class-guard")]
    TypeUninitializedClassGuard,
    #[serde(rename = "custom-collections")]
    CustomCollections,
    #[serde(rename = "transforms")]
    Transforms,
    #[serde(rename = "transforms.ruby-proc")]
    TransformsRubyProc,
    #[serde(rename = "consolidation")]
    Consolidation,
    #[serde(rename = "organization")]
    Organization,
    #[serde(rename = "imperative-element-order")]
    ImperativeElementOrder,
    #[serde(rename = "executable-default")]
    ExecutableDefault,
    #[serde(rename = "custom-method")]
    CustomMethod,
    #[serde(rename = "delegate")]
    Delegate,
    #[serde(rename = "derived-attribute")]
    DerivedAttribute,
    #[serde(rename = "evolution-executable")]
    EvolutionExecutable,
    #[serde(rename = "register.runtime")]
    RegisterRuntime,
    #[serde(rename = "namespace.ruby-binding")]
    NamespaceRubyBinding,
    #[serde(rename = "library.native-bridge")]
    LibraryNativeBridge,
}

/// How the engine treats a host-only feature when a host bridge is installed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HostDisposition {
    /// The engine dispatches a typed [`HostCall`] to the installed bridge and
    /// refuses with the feature clause when no handler answers.
    Callback,
    /// An explicit host boundary: no callback is dispatched and the feature
    /// always refuses with its named clause.
    Boundary,
}

impl HostDisposition {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Callback => "callback",
            Self::Boundary => "boundary",
        }
    }
}

impl HostFeature {
    /// Every reviewed host-only row, in inventory order.
    pub const ALL: [HostFeature; 16] = [
        HostFeature::TypeReference,
        HostFeature::TypeUninitializedClassGuard,
        HostFeature::CustomCollections,
        HostFeature::Transforms,
        HostFeature::TransformsRubyProc,
        HostFeature::Consolidation,
        HostFeature::Organization,
        HostFeature::ImperativeElementOrder,
        HostFeature::ExecutableDefault,
        HostFeature::CustomMethod,
        HostFeature::Delegate,
        HostFeature::DerivedAttribute,
        HostFeature::EvolutionExecutable,
        HostFeature::RegisterRuntime,
        HostFeature::NamespaceRubyBinding,
        HostFeature::LibraryNativeBridge,
    ];

    /// The inventory row id (for example `custom-method`).
    pub fn inventory_id(self) -> &'static str {
        match self {
            Self::TypeReference => "type.reference",
            Self::TypeUninitializedClassGuard => "type.uninitialized-class-guard",
            Self::CustomCollections => "custom-collections",
            Self::Transforms => "transforms",
            Self::TransformsRubyProc => "transforms.ruby-proc",
            Self::Consolidation => "consolidation",
            Self::Organization => "organization",
            Self::ImperativeElementOrder => "imperative-element-order",
            Self::ExecutableDefault => "executable-default",
            Self::CustomMethod => "custom-method",
            Self::Delegate => "delegate",
            Self::DerivedAttribute => "derived-attribute",
            Self::EvolutionExecutable => "evolution-executable",
            Self::RegisterRuntime => "register.runtime",
            Self::NamespaceRubyBinding => "namespace.ruby-binding",
            Self::LibraryNativeBridge => "library.native-bridge",
        }
    }

    /// Parse an inventory row id back into its feature atom.
    pub fn from_inventory_id(id: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .copied()
            .find(|feature| feature.inventory_id() == id)
    }

    /// The stable named refusal clause recorded for this row.
    pub fn clause(self) -> &'static RefusalClause {
        match self {
            Self::TypeReference => &MODEL_TYPE_REFERENCE,
            Self::TypeUninitializedClassGuard => &TYPE_UNINITIALIZED_CLASS_GUARD,
            Self::CustomCollections => &MODEL_CUSTOM_COLLECTION,
            Self::Transforms | Self::TransformsRubyProc => &MODEL_VALUE_TRANSFORMER,
            Self::Consolidation => &MODEL_CONSOLIDATION,
            Self::Organization => &MODEL_ORGANIZATION,
            Self::ImperativeElementOrder => &MODEL_IMPERATIVE_ELEMENT_ORDER,
            Self::ExecutableDefault => &MODEL_EXECUTABLE_DEFAULT,
            Self::CustomMethod => &MODEL_CUSTOM_METHOD,
            Self::Delegate => &MODEL_DELEGATE,
            Self::DerivedAttribute => &MODEL_DERIVED_ATTRIBUTE,
            Self::EvolutionExecutable => &MODEL_EVOLUTION_EXECUTABLE,
            Self::RegisterRuntime => &MODEL_RUNTIME_REGISTER,
            Self::NamespaceRubyBinding => &MODEL_NAMESPACE_BINDING,
            Self::LibraryNativeBridge => &LIBRARY_NATIVE_BRIDGE,
        }
    }

    /// Whether the engine dispatches a host callback for this feature or keeps
    /// it as an explicit refusal boundary.
    pub fn disposition(self) -> HostDisposition {
        match self {
            Self::TypeUninitializedClassGuard | Self::LibraryNativeBridge => {
                HostDisposition::Boundary
            }
            _ => HostDisposition::Callback,
        }
    }

    /// The host capability matrix atom for this feature (`host.<name>`).
    pub fn capability_atom(self) -> &'static str {
        match self {
            Self::TypeReference => "host.reference",
            Self::TypeUninitializedClassGuard => "host.class-allocation-guard",
            Self::CustomCollections => "host.collection",
            Self::Transforms | Self::TransformsRubyProc => "host.transform",
            Self::Consolidation => "host.consolidation",
            Self::Organization => "host.organization",
            Self::ImperativeElementOrder => "host.imperative-element-order",
            Self::ExecutableDefault => "host.executable-default",
            Self::CustomMethod => "host.custom-method",
            Self::Delegate => "host.delegate",
            Self::DerivedAttribute => "host.derived-attribute",
            Self::EvolutionExecutable => "host.evolution-hook",
            Self::RegisterRuntime => "host.runtime-register",
            Self::NamespaceRubyBinding => "host.namespace-binding",
            Self::LibraryNativeBridge => "host.native-bridge",
        }
    }
}

/// The typed kind of a host callback.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HostCallKind {
    /// A rule's `with: { from:, to: }` custom serialization method.
    CustomMethod,
    /// A rule/attribute value transform (`import` on read, `export` on write).
    Transform,
    /// An executable (Proc/lambda/delegated) attribute default.
    ExecutableDefault,
    /// An executable evolution step (`wire_merge with:` or `detect_version`).
    EvolutionHook,
    /// A delegated attribute read or write.
    Delegate,
    /// A derived (method-backed) attribute read.
    DerivedAttribute,
    /// A custom collection class operation.
    CollectionOperation,
    /// A `Type::Reference` key resolution through the host Store.
    ReferenceResolve,
    /// A live runtime register mutation or lookup.
    RuntimeRegister,
    /// A live namespace binding lookup.
    NamespaceBinding,
    /// An imperative element-order callback.
    ImperativeElementOrder,
    /// A consolidation map group/dispatch callback.
    Consolidation,
    /// A collection organization callback.
    Organization,
}

impl HostCallKind {
    /// The reviewed host-only feature this call serves.
    pub fn feature(self) -> HostFeature {
        match self {
            Self::CustomMethod => HostFeature::CustomMethod,
            Self::Transform => HostFeature::TransformsRubyProc,
            Self::ExecutableDefault => HostFeature::ExecutableDefault,
            Self::EvolutionHook => HostFeature::EvolutionExecutable,
            Self::Delegate => HostFeature::Delegate,
            Self::DerivedAttribute => HostFeature::DerivedAttribute,
            Self::CollectionOperation => HostFeature::CustomCollections,
            Self::ReferenceResolve => HostFeature::TypeReference,
            Self::RuntimeRegister => HostFeature::RegisterRuntime,
            Self::NamespaceBinding => HostFeature::NamespaceRubyBinding,
            Self::ImperativeElementOrder => HostFeature::ImperativeElementOrder,
            Self::Consolidation => HostFeature::Consolidation,
            Self::Organization => HostFeature::Organization,
        }
    }

    pub fn clause(self) -> &'static RefusalClause {
        self.feature().clause()
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::CustomMethod => "custom_method",
            Self::Transform => "transform",
            Self::ExecutableDefault => "executable_default",
            Self::EvolutionHook => "evolution_hook",
            Self::Delegate => "delegate",
            Self::DerivedAttribute => "derived_attribute",
            Self::CollectionOperation => "collection_operation",
            Self::ReferenceResolve => "reference_resolve",
            Self::RuntimeRegister => "runtime_register",
            Self::NamespaceBinding => "namespace_binding",
            Self::ImperativeElementOrder => "imperative_element_order",
            Self::Consolidation => "consolidation",
            Self::Organization => "organization",
        }
    }
}

impl fmt::Display for HostCallKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A versioned host callback request.
///
/// Every call carries the protocol version, a typed kind, the model name the
/// hook belongs to and neutral payloads. Optional context fields are omitted
/// from the JSON wire when absent, so a call round-trips to a stable shape
/// that a Magnus bridge or an out-of-process host can decode.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostCall {
    #[serde(default = "protocol_version")]
    pub protocol_version: u32,
    pub kind: HostCallKind,
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attribute: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wire: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hook: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub direction: Option<HostDirection>,
    #[serde(default = "null_value", skip_serializing_if = "Value::is_null")]
    pub value: Value,
    /// The model's hydrated fields as a neutral object (custom hooks,
    /// delegates and derived reads; never the whole document).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_fields: Option<Value>,
    /// The wire document: the input document for a read or the output document
    /// built so far for a write hook.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub document: Option<Value>,
    /// Feature-specific context (for example a reference target model id).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<Value>,
}

impl HostCall {
    pub fn new(kind: HostCallKind, model: impl Into<String>) -> Self {
        Self {
            protocol_version: HOST_PROTOCOL_VERSION,
            kind,
            model: model.into(),
            plan_id: None,
            attribute: None,
            wire: None,
            hook: None,
            direction: None,
            value: Value::Null,
            model_fields: None,
            document: None,
            context: None,
        }
    }

    /// A custom `with:` serialization hook call. The caller sets the wire,
    /// attribute, payload and documents with the `with_*` builders.
    pub fn custom_method(
        model: impl Into<String>,
        hook: impl Into<String>,
        direction: HostDirection,
    ) -> Self {
        Self::new(HostCallKind::CustomMethod, model)
            .with_hook(hook)
            .with_direction(direction)
    }

    /// A value transform call (`import` on read, `export` on write).
    pub fn transform(
        model: impl Into<String>,
        attribute: impl Into<String>,
        direction: HostDirection,
    ) -> Self {
        Self::new(HostCallKind::Transform, model)
            .with_attribute(attribute)
            .with_direction(direction)
    }

    /// An executable default call for an absent attribute.
    pub fn executable_default(model: impl Into<String>, attribute: impl Into<String>) -> Self {
        Self::new(HostCallKind::ExecutableDefault, model).with_attribute(attribute)
    }

    /// An executable evolution step call (`step` names the step or hook).
    pub fn evolution_hook(model: impl Into<String>, step: impl Into<String>) -> Self {
        Self::new(HostCallKind::EvolutionHook, model).with_hook(step)
    }

    /// A delegated attribute read or write call.
    pub fn delegate(
        model: impl Into<String>,
        attribute: impl Into<String>,
        direction: HostDirection,
    ) -> Self {
        Self::new(HostCallKind::Delegate, model)
            .with_attribute(attribute)
            .with_direction(direction)
    }

    /// A derived attribute read call.
    pub fn derived_attribute(model: impl Into<String>, attribute: impl Into<String>) -> Self {
        Self::new(HostCallKind::DerivedAttribute, model).with_attribute(attribute)
    }

    /// A custom collection class operation call.
    pub fn collection_operation(
        model: impl Into<String>,
        attribute: impl Into<String>,
        operation: impl Into<String>,
    ) -> Self {
        Self::new(HostCallKind::CollectionOperation, model)
            .with_attribute(attribute)
            .with_hook(operation)
    }

    /// A `Type::Reference` resolution call. `target` is the referenced model
    /// id carried in the `context` slot; the key travels in `value`.
    pub fn reference_resolve(
        model: impl Into<String>,
        attribute: impl Into<String>,
        target: impl Into<String>,
    ) -> Self {
        Self::new(HostCallKind::ReferenceResolve, model)
            .with_attribute(attribute)
            .with_context(Value::String(target.into()))
    }

    /// A runtime register operation call.
    pub fn runtime_register(model: impl Into<String>, operation: impl Into<String>) -> Self {
        Self::new(HostCallKind::RuntimeRegister, model).with_hook(operation)
    }

    /// A live namespace binding lookup call.
    pub fn namespace_binding(model: impl Into<String>, operation: impl Into<String>) -> Self {
        Self::new(HostCallKind::NamespaceBinding, model).with_hook(operation)
    }

    /// An imperative element-order callback call.
    pub fn imperative_element_order(
        model: impl Into<String>,
        attribute: impl Into<String>,
        operation: impl Into<String>,
    ) -> Self {
        Self::new(HostCallKind::ImperativeElementOrder, model)
            .with_attribute(attribute)
            .with_hook(operation)
    }

    /// A consolidation map group/dispatch callback call.
    pub fn consolidation(model: impl Into<String>, operation: impl Into<String>) -> Self {
        Self::new(HostCallKind::Consolidation, model).with_hook(operation)
    }

    /// A collection organization callback call.
    pub fn organization(model: impl Into<String>, operation: impl Into<String>) -> Self {
        Self::new(HostCallKind::Organization, model).with_hook(operation)
    }

    pub fn with_plan_id(mut self, plan_id: impl Into<String>) -> Self {
        self.plan_id = Some(plan_id.into());
        self
    }

    pub fn with_attribute(mut self, attribute: impl Into<String>) -> Self {
        self.attribute = Some(attribute.into());
        self
    }

    pub fn with_wire(mut self, wire: impl Into<String>) -> Self {
        self.wire = Some(wire.into());
        self
    }

    pub fn with_hook(mut self, hook: impl Into<String>) -> Self {
        self.hook = Some(hook.into());
        self
    }

    pub fn with_direction(mut self, direction: HostDirection) -> Self {
        self.direction = Some(direction);
        self
    }

    pub fn with_value(mut self, value: impl Into<Value>) -> Self {
        self.value = value.into();
        self
    }

    pub fn with_model_fields(mut self, model_fields: impl Into<Value>) -> Self {
        self.model_fields = Some(model_fields.into());
        self
    }

    pub fn with_document(mut self, document: impl Into<Value>) -> Self {
        self.document = Some(document.into());
        self
    }

    pub fn with_context(mut self, context: impl Into<Value>) -> Self {
        self.context = Some(context.into());
        self
    }

    pub fn feature(&self) -> HostFeature {
        self.kind.feature()
    }

    pub fn clause(&self) -> &'static RefusalClause {
        self.kind.clause()
    }

    /// A compact human description naming the callback target for diagnostics.
    pub fn describe(&self) -> String {
        let mut parts = vec![self.kind.as_str().to_owned(), self.model.clone()];
        if let Some(attribute) = &self.attribute {
            parts.push(format!("attribute {attribute}"));
        }
        if let Some(wire) = &self.wire {
            parts.push(format!("wire {wire}"));
        }
        if let Some(hook) = &self.hook {
            parts.push(format!("hook {hook}"));
        }
        if let Some(direction) = self.direction {
            parts.push(direction.as_str().to_owned());
        }
        parts.join(" ")
    }

    /// Encode this call on the JSON protocol wire.
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).expect("a HostCall is always JSON-serializable")
    }

    /// Decode a call from the JSON protocol wire, rejecting unsupported
    /// protocol versions and malformed payloads with a structured error.
    pub fn from_json(input: &str) -> Result<Self, HostProtocolError> {
        let call: HostCall =
            serde_json::from_str(input).map_err(|error| HostProtocolError::InvalidWire {
                detail: error.to_string(),
            })?;
        if call.protocol_version != HOST_PROTOCOL_VERSION {
            return Err(HostProtocolError::UnsupportedVersion {
                found: call.protocol_version,
                supported: HOST_PROTOCOL_VERSION,
            });
        }
        Ok(call)
    }
}

/// A response from a host callback.
///
/// `Model` and `Document` carry object payloads; a non-object payload is a
/// protocol error detected when the reply is consumed. `Refused` carries a
/// stable clause id (unknown ids are normalised to the call's feature clause)
/// and `Error` reports a host failure; both surface as structured refusals so
/// a host failure is never mistaken for a null value.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum HostReply {
    Value {
        value: Value,
    },
    /// Attribute updates produced by a custom read hook: attribute name →
    /// neutral value.
    Model {
        fields: Value,
    },
    /// The updated wire document produced by a custom write hook.
    Document {
        document: Value,
    },
    Refused {
        clause: String,
        detail: String,
    },
    Error {
        detail: String,
    },
}

impl HostReply {
    pub fn value(value: impl Into<Value>) -> Self {
        Self::Value {
            value: value.into(),
        }
    }

    pub fn model_fields(fields: impl Into<Value>) -> Self {
        Self::Model {
            fields: fields.into(),
        }
    }

    pub fn model_object(fields: ObjectMap) -> Self {
        Self::Model {
            fields: Value::Object(fields),
        }
    }

    pub fn document(document: impl Into<Value>) -> Self {
        Self::Document {
            document: document.into(),
        }
    }

    pub fn refused(clause: &RefusalClause, detail: impl Into<String>) -> Self {
        Self::Refused {
            clause: clause.id.to_owned(),
            detail: detail.into(),
        }
    }

    pub fn error(detail: impl Into<String>) -> Self {
        Self::Error {
            detail: detail.into(),
        }
    }
}

/// The versioned response envelope carried over a wire bridge.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostResponse {
    #[serde(default = "protocol_version")]
    pub protocol_version: u32,
    pub reply: HostReply,
}

impl HostResponse {
    pub fn new(reply: HostReply) -> Self {
        Self {
            protocol_version: HOST_PROTOCOL_VERSION,
            reply,
        }
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string(self).expect("a HostResponse is always JSON-serializable")
    }

    pub fn from_json(input: &str) -> Result<Self, HostProtocolError> {
        let response: HostResponse =
            serde_json::from_str(input).map_err(|error| HostProtocolError::InvalidWire {
                detail: error.to_string(),
            })?;
        if response.protocol_version != HOST_PROTOCOL_VERSION {
            return Err(HostProtocolError::UnsupportedVersion {
                found: response.protocol_version,
                supported: HOST_PROTOCOL_VERSION,
            });
        }
        Ok(response)
    }

    /// Validate the wire envelope and return the reply.
    pub fn into_reply(self) -> Result<HostReply, HostProtocolError> {
        if self.protocol_version != HOST_PROTOCOL_VERSION {
            return Err(HostProtocolError::UnsupportedVersion {
                found: self.protocol_version,
                supported: HOST_PROTOCOL_VERSION,
            });
        }
        Ok(self.reply)
    }
}

/// A structured protocol failure. It carries the stable `host.protocol`
/// clause so a wire or version mismatch is refusal-shaped, never an ad-hoc
/// string.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HostProtocolError {
    UnsupportedVersion { found: u32, supported: u32 },
    InvalidWire { detail: String },
}

impl HostProtocolError {
    pub fn clause() -> &'static RefusalClause {
        &HOST_PROTOCOL
    }

    /// The structured refusal detail line (`refused clause host.protocol: ...`).
    pub fn line(&self) -> String {
        clause_detail(&HOST_PROTOCOL, self.to_string())
    }
}

impl fmt::Display for HostProtocolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedVersion { found, supported } => write!(
                f,
                "host callback protocol version {found} does not match supported version {supported}"
            ),
            Self::InvalidWire { detail } => write!(f, "invalid host callback wire: {detail}"),
        }
    }
}

impl std::error::Error for HostProtocolError {}

/// A structured refusal produced by the host bridge contract.
///
/// `clause` is the stable refusal clause the caller can recover through
/// [`ContractError::refusal_clause`]; `feature` is the tried host-only row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostRefusal {
    pub feature: HostFeature,
    pub clause: &'static RefusalClause,
    pub detail: String,
    pub model: Option<String>,
    pub attribute: Option<String>,
    pub hook: Option<String>,
}

impl HostRefusal {
    pub fn new(feature: HostFeature, detail: impl Into<String>) -> Self {
        Self {
            feature,
            clause: feature.clause(),
            detail: detail.into(),
            model: None,
            attribute: None,
            hook: None,
        }
    }

    pub fn with_clause(
        feature: HostFeature,
        clause: &'static RefusalClause,
        detail: impl Into<String>,
    ) -> Self {
        Self {
            feature,
            clause,
            detail: detail.into(),
            model: None,
            attribute: None,
            hook: None,
        }
    }

    /// The refusal for a call: unhandled by a bridge, refused by a handler, or
    /// failed in the host.
    pub fn from_call(
        call: &HostCall,
        clause: &'static RefusalClause,
        detail: impl Into<String>,
    ) -> Self {
        Self::with_clause(call.feature(), clause, detail).for_call(call)
    }

    pub fn unhandled(call: &HostCall) -> Self {
        Self::from_call(
            call,
            call.clause(),
            format!(
                "no host callback handled {}; install a host bridge handler or remove the declaration",
                call.describe()
            ),
        )
    }

    pub fn unexpected_reply(call: &HostCall, detail: impl Into<String>) -> Self {
        Self::from_call(call, call.clause(), detail)
    }

    fn for_call(mut self, call: &HostCall) -> Self {
        self.model = Some(call.model.clone());
        self.attribute = call.attribute.clone();
        self.hook = call.hook.clone();
        self
    }

    /// The contract error reason this refusal maps to.
    pub fn reason(&self) -> ErrorReason {
        match self.feature {
            HostFeature::CustomMethod => ErrorReason::CustomSerialization,
            HostFeature::ExecutableDefault => ErrorReason::LambdaDefault,
            HostFeature::ImperativeElementOrder => ErrorReason::ImperativeElementOrder,
            _ => ErrorReason::UnsupportedMapping,
        }
    }

    /// The structured detail line (`refused clause <id>: <detail>`).
    pub fn line(&self) -> String {
        clause_detail(self.clause, &self.detail)
    }

    /// Convert to the shared contract error shape for host integration.
    pub fn to_contract_error(&self) -> Box<ContractError> {
        Box::new(ContractError {
            reason: self.reason(),
            model_id: self.model.clone(),
            attribute: self.attribute.clone(),
            format: None,
            rule: self.hook.clone(),
            location: "/host".into(),
            klass: None,
            detail: Some(self.line()),
        })
    }
}

impl fmt::Display for HostRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.line())
    }
}

impl std::error::Error for HostRefusal {}

/// The host callback contract a runtime implements.
///
/// An in-process implementation (a Rust test mock or an embedder) implements
/// this trait directly. The Ruby Magnus extension implements it by dispatching
/// the call to registered Ruby methods under the GVL, and a process bridge can
/// encode [`HostCall`] and decode [`HostResponse`] on the JSON wire.
///
/// `handles` is introspected before execution so the plan gate and the
/// executor can distinguish "the host will run this hook" from "the hook is
/// unhandled and must refuse with its clause". The default assumes the bridge
/// handles every callback feature; implementations that handle only some
/// hooks must override it (or use [`HostBindings`]).
pub trait HostBridge: Send + Sync {
    /// The protocol version this bridge implements.
    fn protocol_version(&self) -> u32 {
        HOST_PROTOCOL_VERSION
    }

    /// Whether this host has a handler for the call.
    fn handles(&self, call: &HostCall) -> bool {
        let _ = call;
        true
    }

    /// Execute the call and return a reply. The reply must be a value, model
    /// fields or document; `Refused`/`Error` are structured refusals.
    fn invoke(&self, call: &HostCall) -> HostReply;
}

type HostHandler = Arc<dyn Fn(&HostCall) -> HostReply + Send + Sync>;

/// A closure-backed [`HostBridge`] for embedders, mock hosts and tests.
///
/// Handlers are registered per callback key. A call with no registered
/// handler is not handled (`handles` is false) and invoking it refuses with
/// the call's feature clause, so an unregistered hook can never be silently
/// dropped.
#[derive(Clone, Default)]
pub struct HostBindings {
    custom_methods: BTreeMap<(String, String, HostDirection), HostHandler>,
    transforms: BTreeMap<(String, String, HostDirection), HostHandler>,
    defaults: BTreeMap<(String, String), HostHandler>,
    evolution: BTreeMap<(String, String), HostHandler>,
    delegates: BTreeMap<(String, String, HostDirection), HostHandler>,
    derived: BTreeMap<(String, String), HostHandler>,
    collections: BTreeMap<(String, String, String), HostHandler>,
    references: BTreeMap<(String, String), HostHandler>,
    generic: BTreeMap<HostFeature, HostHandler>,
}

impl HostBindings {
    pub fn new() -> Self {
        Self::default()
    }

    fn boxed(handler: impl Fn(&HostCall) -> HostReply + Send + Sync + 'static) -> HostHandler {
        Arc::new(handler)
    }

    /// Register a custom `with:` hook handler keyed by model, hook name and
    /// direction.
    pub fn custom_method(
        mut self,
        model: impl Into<String>,
        hook: impl Into<String>,
        direction: HostDirection,
        handler: impl Fn(&HostCall) -> HostReply + Send + Sync + 'static,
    ) -> Self {
        self.custom_methods
            .insert((model.into(), hook.into(), direction), Self::boxed(handler));
        self
    }

    /// Register a value transform handler keyed by model, attribute and
    /// direction (`Read` imports, `Write` exports).
    pub fn transform(
        mut self,
        model: impl Into<String>,
        attribute: impl Into<String>,
        direction: HostDirection,
        handler: impl Fn(&HostCall) -> HostReply + Send + Sync + 'static,
    ) -> Self {
        self.transforms.insert(
            (model.into(), attribute.into(), direction),
            Self::boxed(handler),
        );
        self
    }

    /// Register an executable default handler keyed by model and attribute.
    pub fn executable_default(
        mut self,
        model: impl Into<String>,
        attribute: impl Into<String>,
        handler: impl Fn(&HostCall) -> HostReply + Send + Sync + 'static,
    ) -> Self {
        self.defaults
            .insert((model.into(), attribute.into()), Self::boxed(handler));
        self
    }

    /// Register an executable evolution step handler keyed by model and step.
    pub fn evolution_hook(
        mut self,
        model: impl Into<String>,
        step: impl Into<String>,
        handler: impl Fn(&HostCall) -> HostReply + Send + Sync + 'static,
    ) -> Self {
        self.evolution
            .insert((model.into(), step.into()), Self::boxed(handler));
        self
    }

    /// Register a delegate handler keyed by model, attribute and direction.
    pub fn delegate(
        mut self,
        model: impl Into<String>,
        attribute: impl Into<String>,
        direction: HostDirection,
        handler: impl Fn(&HostCall) -> HostReply + Send + Sync + 'static,
    ) -> Self {
        self.delegates.insert(
            (model.into(), attribute.into(), direction),
            Self::boxed(handler),
        );
        self
    }

    /// Register a derived attribute reader keyed by model and attribute.
    pub fn derived_attribute(
        mut self,
        model: impl Into<String>,
        attribute: impl Into<String>,
        handler: impl Fn(&HostCall) -> HostReply + Send + Sync + 'static,
    ) -> Self {
        self.derived
            .insert((model.into(), attribute.into()), Self::boxed(handler));
        self
    }

    /// Register a custom collection operation handler keyed by model,
    /// attribute and operation.
    pub fn collection_operation(
        mut self,
        model: impl Into<String>,
        attribute: impl Into<String>,
        operation: impl Into<String>,
        handler: impl Fn(&HostCall) -> HostReply + Send + Sync + 'static,
    ) -> Self {
        self.collections.insert(
            (model.into(), attribute.into(), operation.into()),
            Self::boxed(handler),
        );
        self
    }

    /// Register a `Type::Reference` resolution handler keyed by model and
    /// attribute.
    pub fn reference(
        mut self,
        model: impl Into<String>,
        attribute: impl Into<String>,
        handler: impl Fn(&HostCall) -> HostReply + Send + Sync + 'static,
    ) -> Self {
        self.references
            .insert((model.into(), attribute.into()), Self::boxed(handler));
        self
    }

    /// Register a handler for a feature that carries no per-key context
    /// (runtime register, namespace binding, imperative element order,
    /// consolidation, organization).
    pub fn on(
        mut self,
        feature: HostFeature,
        handler: impl Fn(&HostCall) -> HostReply + Send + Sync + 'static,
    ) -> Self {
        self.generic.insert(feature, Self::boxed(handler));
        self
    }

    fn custom_key(call: &HostCall) -> (String, String, HostDirection) {
        (
            call.model.clone(),
            call.hook.clone().unwrap_or_default(),
            call.direction.unwrap_or(HostDirection::Read),
        )
    }

    fn transform_key(call: &HostCall) -> (String, String, HostDirection) {
        (
            call.model.clone(),
            call.attribute.clone().unwrap_or_default(),
            call.direction.unwrap_or(HostDirection::Read),
        )
    }

    fn attribute_key(call: &HostCall) -> (String, String) {
        (
            call.model.clone(),
            call.attribute.clone().unwrap_or_default(),
        )
    }

    fn delegate_key(call: &HostCall) -> (String, String, HostDirection) {
        Self::transform_key(call)
    }

    fn collection_key(call: &HostCall) -> (String, String, String) {
        (
            call.model.clone(),
            call.attribute.clone().unwrap_or_default(),
            call.hook.clone().unwrap_or_default(),
        )
    }

    fn evolution_key(call: &HostCall) -> (String, String) {
        (call.model.clone(), call.hook.clone().unwrap_or_default())
    }

    fn lookup(&self, call: &HostCall) -> Option<&HostHandler> {
        match call.kind {
            HostCallKind::CustomMethod => self.custom_methods.get(&Self::custom_key(call)),
            HostCallKind::Transform => self.transforms.get(&Self::transform_key(call)),
            HostCallKind::ExecutableDefault => self.defaults.get(&Self::attribute_key(call)),
            HostCallKind::EvolutionHook => self.evolution.get(&Self::evolution_key(call)),
            HostCallKind::Delegate => self.delegates.get(&Self::delegate_key(call)),
            HostCallKind::DerivedAttribute => self.derived.get(&Self::attribute_key(call)),
            HostCallKind::CollectionOperation => self.collections.get(&Self::collection_key(call)),
            HostCallKind::ReferenceResolve => self.references.get(&Self::attribute_key(call)),
            HostCallKind::RuntimeRegister
            | HostCallKind::NamespaceBinding
            | HostCallKind::ImperativeElementOrder
            | HostCallKind::Consolidation
            | HostCallKind::Organization => self.generic.get(&call.kind.feature()),
        }
    }
}

impl fmt::Debug for HostBindings {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HostBindings")
            .field("custom_methods", &self.custom_methods.len())
            .field("transforms", &self.transforms.len())
            .field("defaults", &self.defaults.len())
            .field("evolution", &self.evolution.len())
            .field("delegates", &self.delegates.len())
            .field("derived", &self.derived.len())
            .field("collections", &self.collections.len())
            .field("references", &self.references.len())
            .field("generic", &self.generic.keys().collect::<Vec<_>>())
            .finish()
    }
}

impl HostBridge for HostBindings {
    fn handles(&self, call: &HostCall) -> bool {
        self.lookup(call).is_some()
    }

    fn invoke(&self, call: &HostCall) -> HostReply {
        match self.lookup(call) {
            Some(handler) => handler(call),
            None => HostReply::refused(
                call.clause(),
                format!("no host handler for {}", call.describe()),
            ),
        }
    }
}

/// Invoke a bridge with protocol-version and handler checks, normalising the
/// reply into a structured outcome.
pub fn invoke_bridge(bridge: &dyn HostBridge, call: &HostCall) -> HostReply {
    if bridge.protocol_version() != HOST_PROTOCOL_VERSION {
        return protocol_mismatch(HOST_PROTOCOL_VERSION, bridge.protocol_version());
    }
    if call.protocol_version != HOST_PROTOCOL_VERSION {
        return protocol_mismatch(HOST_PROTOCOL_VERSION, call.protocol_version);
    }
    if !bridge.handles(call) {
        let refusal = HostRefusal::unhandled(call);
        return HostReply::refused(refusal.clause, refusal.detail);
    }
    normalize_reply(call, bridge.invoke(call))
}

fn protocol_mismatch(supported: u32, found: u32) -> HostReply {
    HostReply::refused(
        &HOST_PROTOCOL,
        format!(
            "host callback protocol version {found} does not match supported version {supported}"
        ),
    )
}

fn normalize_reply(call: &HostCall, reply: HostReply) -> HostReply {
    match reply {
        HostReply::Refused { clause, detail } => match clause_by_id(&clause) {
            Some(entry) => HostReply::Refused {
                clause: entry.id.to_owned(),
                detail,
            },
            None => HostReply::Refused {
                clause: call.clause().id.to_owned(),
                detail: format!("host refused with unknown clause {clause:?}: {detail}"),
            },
        },
        other => other,
    }
}

/// Dispatch a call to an installed bridge, returning a structured refusal when
/// no bridge is installed, the bridge does not handle the call, the protocol
/// version mismatches or the host refuses/fails.
pub fn dispatch(
    bridge: Option<&dyn HostBridge>,
    call: &HostCall,
) -> Result<HostReply, HostRefusal> {
    let Some(bridge) = bridge else {
        return Err(HostRefusal::from_call(
            call,
            call.clause(),
            format!(
                "no host bridge is installed for {}; install a HostBridge handler or use the declaration-only refusal path",
                call.describe()
            ),
        ));
    };
    match invoke_bridge(bridge, call) {
        reply
        @ (HostReply::Value { .. } | HostReply::Model { .. } | HostReply::Document { .. }) => {
            Ok(reply)
        }
        HostReply::Refused { clause, detail } => {
            let clause = clause_by_id(&clause).unwrap_or_else(|| call.clause());
            Err(HostRefusal::from_call(call, clause, detail))
        }
        HostReply::Error { detail } => Err(HostRefusal::from_call(
            call,
            call.clause(),
            format!("host callback failed: {detail}"),
        )),
    }
}

/// Dispatch a call whose reply must be a neutral value, returning the value or
/// a structured refusal.
pub fn dispatch_value(
    bridge: Option<&dyn HostBridge>,
    call: &HostCall,
) -> Result<Value, HostRefusal> {
    match dispatch(bridge, call)? {
        HostReply::Value { value } => Ok(value),
        HostReply::Model { .. } => Err(HostRefusal::unexpected_reply(
            call,
            format!(
                "host callback returned model fields where a value was expected for {}",
                call.describe()
            ),
        )),
        HostReply::Document { .. } => Err(HostRefusal::unexpected_reply(
            call,
            format!(
                "host callback returned a document where a value was expected for {}",
                call.describe()
            ),
        )),
        HostReply::Refused { .. } | HostReply::Error { .. } => unreachable!(
            "dispatch maps refusal and error replies into HostRefusal before returning"
        ),
    }
}

fn dispatch_payload(
    bridge: Option<&dyn HostBridge>,
    call: &HostCall,
    payload: Value,
) -> Result<Value, HostRefusal> {
    dispatch_value(bridge, &call.clone().with_value(payload))
}

/// Dispatch a value transform (`import` on [`HostDirection::Read`], `export`
/// on [`HostDirection::Write`]).
pub fn transform(
    bridge: Option<&dyn HostBridge>,
    call: &HostCall,
    value: Value,
) -> Result<Value, HostRefusal> {
    dispatch_payload(bridge, call, value)
}

/// Dispatch an executable default lookup for `call`'s model and attribute.
pub fn executable_default(
    bridge: Option<&dyn HostBridge>,
    call: &HostCall,
) -> Result<Value, HostRefusal> {
    dispatch_value(bridge, call)
}

/// Dispatch an executable evolution step (`wire_merge with:` or
/// `detect_version`).
pub fn evolution_hook(
    bridge: Option<&dyn HostBridge>,
    call: &HostCall,
    value: Value,
) -> Result<Value, HostRefusal> {
    dispatch_payload(bridge, call, value)
}

/// Dispatch a delegated attribute read or write.
pub fn delegate(
    bridge: Option<&dyn HostBridge>,
    call: &HostCall,
    value: Value,
) -> Result<Value, HostRefusal> {
    dispatch_payload(bridge, call, value)
}

/// Dispatch a derived attribute read.
pub fn derived_attribute(
    bridge: Option<&dyn HostBridge>,
    call: &HostCall,
) -> Result<Value, HostRefusal> {
    dispatch_value(bridge, call)
}

/// Dispatch a custom collection class operation.
pub fn collection_operation(
    bridge: Option<&dyn HostBridge>,
    call: &HostCall,
    value: Value,
) -> Result<Value, HostRefusal> {
    dispatch_payload(bridge, call, value)
}

/// Dispatch a `Type::Reference` resolution through the host Store.
pub fn reference_resolve(
    bridge: Option<&dyn HostBridge>,
    call: &HostCall,
    key: Value,
) -> Result<Value, HostRefusal> {
    dispatch_payload(bridge, call, key)
}

/// Dispatch a runtime register mutation or lookup.
pub fn runtime_register(
    bridge: Option<&dyn HostBridge>,
    call: &HostCall,
    value: Value,
) -> Result<Value, HostRefusal> {
    dispatch_payload(bridge, call, value)
}

/// Dispatch a live namespace binding lookup.
pub fn namespace_binding(
    bridge: Option<&dyn HostBridge>,
    call: &HostCall,
    value: Value,
) -> Result<Value, HostRefusal> {
    dispatch_payload(bridge, call, value)
}

/// Dispatch an imperative element-order callback.
pub fn imperative_element_order(
    bridge: Option<&dyn HostBridge>,
    call: &HostCall,
    value: Value,
) -> Result<Value, HostRefusal> {
    dispatch_payload(bridge, call, value)
}

/// Dispatch a consolidation map group/dispatch callback.
pub fn consolidation(
    bridge: Option<&dyn HostBridge>,
    call: &HostCall,
    value: Value,
) -> Result<Value, HostRefusal> {
    dispatch_payload(bridge, call, value)
}

/// Dispatch a collection organization callback.
pub fn organization(
    bridge: Option<&dyn HostBridge>,
    call: &HostCall,
    value: Value,
) -> Result<Value, HostRefusal> {
    dispatch_payload(bridge, call, value)
}

/// The refusal for a host boundary that has no callback (the allocation guard
/// and the Ruby native seam). Always refuses with the feature clause; an
/// installed bridge does not change the outcome.
pub fn boundary_refusal(feature: HostFeature, detail: impl Into<String>) -> HostRefusal {
    HostRefusal::new(feature, detail)
}

/// Host features that have an explicit boundary rather than a callback.
pub fn boundary_features() -> Vec<HostFeature> {
    HostFeature::ALL
        .iter()
        .copied()
        .filter(|feature| feature.disposition() == HostDisposition::Boundary)
        .collect()
}

/// Host features the engine can dispatch through a [`HostBridge`].
pub fn callback_features() -> Vec<HostFeature> {
    HostFeature::ALL
        .iter()
        .copied()
        .filter(|feature| feature.disposition() == HostDisposition::Callback)
        .collect()
}
