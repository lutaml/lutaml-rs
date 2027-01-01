//! Trusted host-callback and binding contracts for the executable seams.
//!
//! Ruby's portable LML contract carries names and declarative steps, never
//! executable Ruby bodies. The four host-only seams have explicit contracts:
//!
//! * `ExecutableDefaultBindings` — callable (`proc`/`lambda`) defaults resolved
//!   by the host into declarative constants before validation. An unresolved
//!   executable default still refuses with clause `model.executable-default`.
//! * `EvolutionBindings` — `detect_version` and `wire_merge with:` callbacks
//!   used by the evolution runner. Without a callback, those steps refuse with
//!   clause `model.evolution-executable`.
//! * `SerializationHookBindings` — named hook bodies installed by the host;
//!   an uninstalled slot refuses with clause `model.custom-method`. Generated
//!   JSON/XML codecs use their emitted hook traits; this table is the portable
//!   plan-side callback contract.
//! * `RuntimeValueMapOverrides` (in `plan`) — trusted state-action data for
//!   Ruby's per-call `nil:`/`empty:`/`omitted:` value-map overrides; without it
//!   the executor refuses with `kv.runtime_value_map_override`.

use super::bindings::HookDirection;
use crate::contracts::{ContractError, ContractResult, ErrorReason};
use crate::lml::Node;
use crate::value::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::Arc;

fn error(
    reason: ErrorReason,
    model_id: Option<&str>,
    location: impl Into<String>,
    detail: impl Into<String>,
) -> Box<ContractError> {
    Box::new(ContractError {
        reason,
        model_id: model_id.map(str::to_owned),
        attribute: None,
        format: None,
        rule: None,
        location: location.into(),
        klass: model_id.map(str::to_owned),
        detail: Some(detail.into()),
    })
}

fn node_from_json(value: &serde_json::Value) -> Node {
    match value {
        serde_json::Value::Null => Node::Null,
        serde_json::Value::Bool(flag) => Node::Bool(*flag),
        serde_json::Value::Number(number) => Node::Number(number.clone()),
        serde_json::Value::String(text) => Node::String(text.clone()),
        serde_json::Value::Array(items) => Node::Array(items.iter().map(node_from_json).collect()),
        serde_json::Value::Object(map) => Node::Object(
            map.iter()
                .map(|(key, item)| (key.clone(), node_from_json(item)))
                .collect(),
        ),
    }
}

/// Resolver for one executable default: invoked by the host to produce the
/// declarative constant the model's Proc/lambda default stands for.
pub type DefaultResolverFn = Arc<dyn Fn() -> serde_json::Value + Send + Sync>;

/// Trusted bindings for executable (`proc`/`lambda`) defaults: the host
/// computes the constant once before validation, so an unbound executable
/// default keeps refusing with clause `model.executable-default`.
#[derive(Default, Clone)]
pub struct ExecutableDefaultBindings {
    resolvers: BTreeMap<(String, String), DefaultResolverFn>,
}

impl fmt::Debug for ExecutableDefaultBindings {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ExecutableDefaultBindings")
            .field("keys", &self.resolvers.keys().collect::<Vec<_>>())
            .finish()
    }
}

impl ExecutableDefaultBindings {
    pub fn new() -> Self {
        Self::default()
    }

    /// Bind a host callback for `model_id`'s `attribute` Proc/lambda default.
    pub fn bind(
        mut self,
        model_id: impl Into<String>,
        attribute: impl Into<String>,
        resolver: impl Fn() -> serde_json::Value + Send + Sync + 'static,
    ) -> Self {
        self.resolvers
            .insert((model_id.into(), attribute.into()), Arc::new(resolver));
        self
    }

    /// Bind a constant as the resolved value of the executable default.
    pub fn bind_constant(
        self,
        model_id: impl Into<String>,
        attribute: impl Into<String>,
        value: serde_json::Value,
    ) -> Self {
        self.bind(model_id, attribute, move || value.clone())
    }

    pub fn is_empty(&self) -> bool {
        self.resolvers.is_empty()
    }

    /// Replace every bound executable default in a declaration draft tree
    /// with the resolved `{"present": true, "value": ...}` declaration. An
    /// executable default with no binding is left untouched for validation to
    /// refuse with `model.executable-default`. Every binding must match one
    /// executable default.
    pub fn apply_to_tree(
        &self,
        tree: &mut Node,
        used: &mut BTreeSet<(String, String)>,
    ) -> ContractResult<()> {
        if let Some(models) = tree.get_mut("models").and_then(Node::object_mut) {
            for (model_id, doc) in models.iter_mut() {
                let Some(attributes) = doc.get_mut("attributes").and_then(Node::array_mut) else {
                    continue;
                };
                for attribute in attributes.iter_mut() {
                    let Some(name) = attribute
                        .get("name")
                        .and_then(Node::string)
                        .map(str::to_owned)
                    else {
                        continue;
                    };
                    let Some(default) = attribute.get_mut("default") else {
                        continue;
                    };
                    let executable =
                        default.get("proc").is_some() || default.get("lambda").is_some();
                    if !executable {
                        continue;
                    }
                    let key = (model_id.clone(), name);
                    let Some(resolver) = self.resolvers.get(&key) else {
                        continue;
                    };
                    let value = node_from_json(&resolver());
                    *default = Node::Object(vec![
                        ("present".into(), Node::Bool(true)),
                        ("value".into(), value),
                    ]);
                    used.insert(key);
                }
            }
        }
        self.reject_unused(used)
    }

    pub fn reject_unused(&self, used: &BTreeSet<(String, String)>) -> ContractResult<()> {
        for (model_id, attribute) in self.resolvers.keys() {
            if !used.contains(&(model_id.clone(), attribute.clone())) {
                return Err(error(
                    ErrorReason::InvalidDocument,
                    Some(model_id),
                    "/bindings",
                    format!(
                        "executable default binding {attribute} matched no Proc or lambda default of an exported model"
                    ),
                ));
            }
        }
        Ok(())
    }
}

/// Callback resolving the source model of an older wire document.
pub type DetectVersionFn = Arc<dyn Fn(&Value) -> Option<String> + Send + Sync>;
/// Callback implementing a `wire_merge with:` step over the declared source
/// values in declaration order.
pub type WireMergeFn = Arc<dyn Fn(&[Value]) -> Result<Value, String> + Send + Sync>;

/// Trusted host callbacks for executable evolution bodies. `duplicate`
/// callbacks are keyed by `(target_model_id, to_key)`.
#[derive(Default, Clone)]
pub struct EvolutionBindings {
    detect_version: Option<DetectVersionFn>,
    wire_merge: BTreeMap<(String, String), WireMergeFn>,
}

impl fmt::Debug for EvolutionBindings {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EvolutionBindings")
            .field("detect_version", &self.detect_version.is_some())
            .field("wire_merge", &self.wire_merge.keys().collect::<Vec<_>>())
            .finish()
    }
}

impl EvolutionBindings {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_detect_version(
        mut self,
        detect: impl Fn(&Value) -> Option<String> + Send + Sync + 'static,
    ) -> Self {
        self.detect_version = Some(Arc::new(detect));
        self
    }

    pub fn with_wire_merge(
        mut self,
        target_model_id: impl Into<String>,
        to_key: impl Into<String>,
        merge: impl Fn(&[Value]) -> Result<Value, String> + Send + Sync + 'static,
    ) -> Self {
        self.wire_merge
            .insert((target_model_id.into(), to_key.into()), Arc::new(merge));
        self
    }

    pub fn is_empty(&self) -> bool {
        self.detect_version.is_none() && self.wire_merge.is_empty()
    }

    pub fn detect_version(&self, input: &Value) -> Option<String> {
        self.detect_version
            .as_ref()
            .and_then(|detect| detect(input))
    }

    pub fn has_detect_version(&self) -> bool {
        self.detect_version.is_some()
    }

    pub fn wire_merge(&self, target_model_id: &str, to_key: &str) -> Option<&WireMergeFn> {
        self.wire_merge
            .get(&(target_model_id.to_owned(), to_key.to_owned()))
    }
}

/// One executable serialization hook invocation handed to a host callback.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HookInvocation {
    pub model_id: String,
    pub attribute: String,
    pub hook: String,
    pub direction: HookDirection,
    /// The wire value the hook reads (Read) or the field value it writes
    /// (Write).
    pub value: Value,
}

/// Host callback executing one named hook body. Read hooks return the field
/// value to hydrate; write hooks return the wire value to emit.
pub type HookCallbackFn = Arc<dyn Fn(&HookInvocation) -> Result<Value, String> + Send + Sync>;

/// Trusted binding table for executable hook bodies in portable plan
/// execution. An unbound hook slot refuses with clause `model.custom-method`.
#[derive(Default, Clone)]
pub struct SerializationHookBindings {
    handlers: BTreeMap<(String, String), HookCallbackFn>,
}

impl fmt::Debug for SerializationHookBindings {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SerializationHookBindings")
            .field("keys", &self.handlers.keys().collect::<Vec<_>>())
            .finish()
    }
}

impl SerializationHookBindings {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn bind(
        mut self,
        model_id: impl Into<String>,
        hook: impl Into<String>,
        callback: impl Fn(&HookInvocation) -> Result<Value, String> + Send + Sync + 'static,
    ) -> Self {
        self.handlers
            .insert((model_id.into(), hook.into()), Arc::new(callback));
        self
    }

    pub fn is_empty(&self) -> bool {
        self.handlers.is_empty()
    }

    pub fn is_bound(&self, model_id: &str, hook: &str) -> bool {
        self.handlers
            .contains_key(&(model_id.to_owned(), hook.to_owned()))
    }

    /// Run an installed hook body; a missing slot refuses by name with the
    /// `model.custom-method` clause.
    pub fn invoke(&self, invocation: &HookInvocation) -> ContractResult<Value> {
        let Some(handler) = self
            .handlers
            .get(&(invocation.model_id.clone(), invocation.hook.clone()))
        else {
            return Err(error(
                ErrorReason::CustomSerialization,
                Some(&invocation.model_id),
                "/hooks",
                crate::capability::clause_detail(
                    &crate::capability::MODEL_CUSTOM_METHOD,
                    format!(
                        "named serialization hook {} has no installed host callback; install it through SerializationHookBindings or the generated hook trait",
                        invocation.hook
                    ),
                ),
            ));
        };
        handler(invocation).map_err(|detail| {
            error(
                ErrorReason::CustomSerialization,
                Some(&invocation.model_id),
                "/hooks",
                crate::capability::clause_detail(
                    &crate::capability::MODEL_CUSTOM_METHOD,
                    format!("hook {} failed: {detail}", invocation.hook),
                ),
            )
        })
    }
}
