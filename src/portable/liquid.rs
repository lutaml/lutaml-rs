//! Portable subset of Ruby's `Lutaml::Model::Liquefiable` drops.
//!
//! Ruby's Liquid integration is a host mechanism: `to_liquid` builds a
//! `Liquid::Drop` subclass, `liquid { map "key", to: :method }` can target
//! arbitrary Ruby methods, `liquid_class` selects a custom drop class, and
//! `Liquid::IndexedAccess#liquid_fetch` delegates to a user-defined `[]`.
//! Template rendering itself requires the Liquid gem.
//!
//! The portable subset is the value projection a drop performs: every declared
//! attribute is exposed under its name, nested models become nested drops and
//! collections become arrays of drops. A declarative drop mapping may expose
//! additional keys, but only when the target is a declared attribute; a
//! mapping to any other Ruby method is refused as host-only. Bracket lookup
//! (`liquid_fetch`) resolves the same exposed keys and returns nil (JSON
//! `null`) for an unknown key, matching Liquid's drop lookup of an absent
//! method.
use crate::capability::MODEL_LIQUID;
use crate::contracts::{ContractError, ContractResult, ErrorReason, TypeRef};
use crate::portable::MaterializedDeclaration;
use crate::value::{ObjectMap, Value};
use std::collections::BTreeMap;

/// Declarative drop key mappings for one model: template key -> attribute.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DropMappings {
    entries: Vec<(String, String)>,
}

impl DropMappings {
    pub fn new<I, K, T>(entries: I) -> Self
    where
        I: IntoIterator<Item = (K, T)>,
        K: Into<String>,
        T: Into<String>,
    {
        let mut mappings = Self::default();
        for (key, target) in entries {
            mappings.insert(key, target);
        }
        mappings
    }

    pub fn insert(&mut self, key: impl Into<String>, target: impl Into<String>) {
        let key = key.into();
        let target = target.into();
        if let Some(slot) = self.entries.iter_mut().find(|(k, _)| k == &key) {
            slot.1 = target;
        } else {
            self.entries.push((key, target));
        }
    }

    pub fn entries(&self) -> &[(String, String)] {
        &self.entries
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// Trusted declarative drop mappings, keyed by model ID.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LiquidBindings {
    mappings: BTreeMap<String, DropMappings>,
}

impl LiquidBindings {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn insert(&mut self, model_id: impl Into<String>, mappings: DropMappings) {
        self.mappings.insert(model_id.into(), mappings);
    }

    pub fn mappings(&self, model_id: &str) -> Option<&DropMappings> {
        self.mappings.get(model_id)
    }

    /// Parse the trusted table `{ "Model@register": { "key": "attribute" } }`.
    pub fn from_json(input: &str) -> ContractResult<Self> {
        let value: serde_json::Value = serde_json::from_str(input).map_err(|error| {
            liquid_failure(
                ErrorReason::InvalidDocument,
                format!("liquid bindings are not JSON: {error}"),
            )
        })?;
        let table = value.as_object().ok_or_else(|| {
            liquid_failure(
                ErrorReason::InvalidDocument,
                "liquid bindings must be an object keyed by model ID",
            )
        })?;
        let mut bindings = Self::new();
        for (model_id, entries) in table {
            let entries = entries.as_object().ok_or_else(|| {
                liquid_failure(
                    ErrorReason::InvalidDocument,
                    format!("liquid mappings for {model_id} must be an object"),
                )
            })?;
            let mut mappings = DropMappings::default();
            for (key, target) in entries {
                let target = target.as_str().ok_or_else(|| {
                    liquid_failure(
                        ErrorReason::InvalidDocument,
                        format!("liquid mapping {model_id}.{key} must name an attribute"),
                    )
                })?;
                mappings.insert(key.clone(), target);
            }
            bindings.insert(model_id.clone(), mappings);
        }
        Ok(bindings)
    }
}

fn liquid_failure(reason: ErrorReason, detail: impl Into<String>) -> Box<ContractError> {
    Box::new(ContractError {
        reason,
        model_id: None,
        attribute: None,
        format: None,
        rule: None,
        location: String::new(),
        klass: None,
        detail: Some(detail.into()),
    })
}

fn host_only(model_id: &str, detail: impl Into<String>) -> Box<ContractError> {
    let detail = detail.into();
    let mut error = liquid_failure(
        ErrorReason::UnsupportedMapping,
        crate::capability::clause_detail(
            &MODEL_LIQUID,
            format!("liquid drop {detail} is a Ruby host feature"),
        ),
    );
    error.model_id = Some(model_id.to_owned());
    error
}

/// Project one model instance into its Liquid drop value.
///
/// `data` is an object keyed by declared attribute names. Every declared
/// attribute is exposed under its own name (absent values become null), nested
/// models become nested drops, and collections become arrays of drops.
pub fn liquid_drop(
    declaration: &MaterializedDeclaration,
    bindings: &LiquidBindings,
    model_id: &str,
    data: &Value,
) -> ContractResult<Value> {
    project(declaration, bindings, model_id, data, 0)
}

fn project(
    declaration: &MaterializedDeclaration,
    bindings: &LiquidBindings,
    model_id: &str,
    data: &Value,
    depth: usize,
) -> ContractResult<Value> {
    if depth >= 128 {
        return Err(liquid_failure(
            ErrorReason::InvalidDocument,
            "liquid drop nesting exceeds the depth limit",
        ));
    }
    let model = declaration.model(model_id).ok_or_else(|| {
        let mut error = liquid_failure(
            ErrorReason::DanglingReference,
            format!("unknown liquid drop model {model_id}"),
        );
        error.model_id = Some(model_id.to_owned());
        error
    })?;
    let fields = data.as_object().ok_or_else(|| {
        let mut error = liquid_failure(
            ErrorReason::InvalidDocument,
            "liquid drop data must be an object keyed by attribute name",
        );
        error.model_id = Some(model_id.to_owned());
        error
    })?;
    let mappings = bindings.mappings(model_id);
    if let Some(mappings) = mappings {
        for (key, target) in mappings.entries() {
            if key.is_empty() {
                return Err(host_only(model_id, "mapping has an empty key"));
            }
            if model.attribute(target).is_none() {
                return Err(host_only(
                    model_id,
                    format!(
                        "mapping {key:?} targets {target:?}, which is not a declared attribute"
                    ),
                ));
            }
        }
    }
    let mut drop = ObjectMap::new();
    for attribute in &model.attributes {
        let value = fields.get(&attribute.name).unwrap_or(&Value::Null);
        let liquefied = liquefy(declaration, bindings, attribute, value, depth)?;
        drop.insert(attribute.name.clone(), liquefied);
    }
    if let Some(mappings) = mappings {
        for (key, target) in mappings.entries() {
            let value = fields.get(target).unwrap_or(&Value::Null);
            let attribute = model.attribute(target).expect("validated mapping target");
            let liquefied = liquefy(declaration, bindings, attribute, value, depth)?;
            drop.insert(key.clone(), liquefied);
        }
    }
    Ok(Value::Object(drop))
}

fn liquefy(
    declaration: &MaterializedDeclaration,
    bindings: &LiquidBindings,
    attribute: &crate::portable::MaterializedAttribute,
    value: &Value,
    depth: usize,
) -> ContractResult<Value> {
    let collection = attribute.is_collection();
    if collection {
        return match value {
            Value::Array(items) => {
                let mut out = Vec::with_capacity(items.len());
                for item in items {
                    out.push(liquefy_item(declaration, bindings, attribute, item, depth)?);
                }
                Ok(Value::Array(out))
            }
            other => Ok(other.clone()),
        };
    }
    liquefy_item(declaration, bindings, attribute, value, depth)
}

fn liquefy_item(
    declaration: &MaterializedDeclaration,
    bindings: &LiquidBindings,
    attribute: &crate::portable::MaterializedAttribute,
    value: &Value,
    depth: usize,
) -> ContractResult<Value> {
    if value.is_null() {
        return Ok(Value::Null);
    }
    let target = match &attribute.document.value_type {
        TypeRef::Model { id } => Some(id.clone()),
        TypeRef::Union { .. } | TypeRef::Builtin { .. } | TypeRef::Value { .. } => None,
    };
    let Some(target) = target else {
        return Ok(value.clone());
    };
    project(declaration, bindings, &target, value, depth + 1)
}

/// Bracket lookup over a drop value (`drop["key"]`). Unknown keys resolve to
/// nil (`null`); custom `[]` overrides and `Liquid::IndexedAccess` are Ruby
/// host methods and are not part of the portable subset.
pub fn liquid_fetch(drop: &Value, key: &str) -> Value {
    drop.get(key).cloned().unwrap_or(Value::Null)
}
