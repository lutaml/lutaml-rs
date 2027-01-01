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
use crate::capability::{
    RefusalClause, LIQUID_CUSTOM_DROP, LIQUID_INDEXED_ACCESS, LIQUID_TEMPLATE, MODEL_LIQUID,
};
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
    custom_drops: BTreeMap<String, String>,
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

    /// Declares a Ruby `liquid_class` custom drop class for a model. The
    /// custom class is executable host code, so projecting the model refuses
    /// with the named `liquid.custom-drop` clause.
    pub fn set_custom_drop(&mut self, model_id: impl Into<String>, class_name: impl Into<String>) {
        self.custom_drops.insert(model_id.into(), class_name.into());
    }

    pub fn custom_drop(&self, model_id: &str) -> Option<&str> {
        self.custom_drops.get(model_id).map(String::as_str)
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

fn refuse_liquid(
    model_id: Option<&str>,
    clause: &'static RefusalClause,
    detail: impl Into<String>,
) -> Box<ContractError> {
    let detail = detail.into();
    let mut error = liquid_failure(
        ErrorReason::UnsupportedMapping,
        crate::capability::clause_detail(clause, &detail),
    );
    error.model_id = model_id.map(str::to_owned);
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
    if let Some(class_name) = bindings.custom_drop(model_id) {
        return Err(refuse_liquid(
            Some(model_id),
            &LIQUID_CUSTOM_DROP,
            format!(
                "custom drop class {class_name:?} for {model_id} is a Ruby host class; remove liquid_class and use declarative drop mappings"
            ),
        ));
    }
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

/// A Liquid bracket key: an integer index or a string name.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum LiquidKey {
    Index(i64),
    Name(String),
}

impl LiquidKey {
    pub fn index(index: i64) -> Self {
        Self::Index(index)
    }

    pub fn name(name: impl Into<String>) -> Self {
        Self::Name(name.into())
    }
}

impl From<i64> for LiquidKey {
    fn from(index: i64) -> Self {
        Self::Index(index)
    }
}

impl From<&str> for LiquidKey {
    fn from(name: &str) -> Self {
        Self::Name(name.to_owned())
    }
}

impl From<String> for LiquidKey {
    fn from(name: String) -> Self {
        Self::Name(name)
    }
}

fn array_index(items: &[Value], index: i64) -> Option<usize> {
    if index >= 0 {
        usize::try_from(index).ok()
    } else {
        let back = usize::try_from(index.unsigned_abs()).ok()?;
        items.len().checked_sub(back)
    }
}

/// Bracket lookup with an integer or string key (`drop[key]`):
/// integer keys index arrays with Ruby `Array#[]` semantics (negative
/// indices count from the end) and name keys read object fields. Unknown
/// keys return nil (`null`).
pub fn liquid_fetch_key(drop: &Value, key: &LiquidKey) -> Value {
    match key {
        LiquidKey::Name(name) => liquid_fetch(drop, name),
        LiquidKey::Index(index) => drop
            .as_array()
            .and_then(|items| array_index(items, *index).and_then(|at| items.get(at)))
            .cloned()
            .unwrap_or(Value::Null),
    }
}

/// Declarative equivalent of a Ruby `Liquid::IndexedAccess#liquid_fetch`
/// ([`collection`](Self::collection) plus an optional
/// [`key_attribute`](Self::key_attribute)).
///
/// Ruby's `IndexedAccess` delegates bracket lookup to a user-defined `[]`
/// method. A binding names the collection attribute bracket lookup traverses
/// and, for string keys, the attribute matched against each item (`items` /
/// `name` in the Ruby indexed-access spec).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IndexedAccess {
    collection: String,
    key_attribute: Option<String>,
}

impl IndexedAccess {
    pub fn new(collection: impl Into<String>) -> Self {
        Self {
            collection: collection.into(),
            key_attribute: None,
        }
    }

    /// Sets the item attribute string keys match (`items.find { |i| i.name == key }`).
    pub fn with_key_attribute(mut self, attribute: impl Into<String>) -> Self {
        self.key_attribute = Some(attribute.into());
        self
    }

    pub fn collection(&self) -> &str {
        &self.collection
    }

    pub fn key_attribute(&self) -> Option<&str> {
        self.key_attribute.as_deref()
    }
}

/// Trusted declarative indexed-access bindings, keyed by model ID.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LiquidIndexBindings {
    entries: BTreeMap<String, IndexedAccess>,
}

impl LiquidIndexBindings {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn insert(&mut self, model_id: impl Into<String>, access: IndexedAccess) {
        self.entries.insert(model_id.into(), access);
    }

    pub fn get(&self, model_id: &str) -> Option<&IndexedAccess> {
        self.entries.get(model_id)
    }

    /// Parse the trusted table
    /// `{ "Model@register": { "collection": "items", "key_attribute": "name" } }`.
    pub fn from_json(input: &str) -> ContractResult<Self> {
        let value: serde_json::Value = serde_json::from_str(input).map_err(|error| {
            liquid_failure(
                ErrorReason::InvalidDocument,
                format!("liquid indexed bindings are not JSON: {error}"),
            )
        })?;
        let table = value.as_object().ok_or_else(|| {
            liquid_failure(
                ErrorReason::InvalidDocument,
                "liquid indexed bindings must be an object keyed by model ID",
            )
        })?;
        let mut bindings = Self::new();
        for (model_id, entry) in table {
            let entry = entry.as_object().ok_or_else(|| {
                liquid_failure(
                    ErrorReason::InvalidDocument,
                    format!("liquid indexed binding for {model_id} must be an object"),
                )
            })?;
            for key in entry.keys() {
                if key.as_str() != "collection" && key.as_str() != "key_attribute" {
                    return Err(liquid_failure(
                        ErrorReason::InvalidDocument,
                        format!("unknown liquid indexed binding field {key:?} for {model_id}"),
                    ));
                }
            }
            let collection = entry
                .get("collection")
                .and_then(serde_json::Value::as_str)
                .filter(|name| !name.is_empty())
                .ok_or_else(|| {
                    liquid_failure(
                        ErrorReason::InvalidDocument,
                        format!("liquid indexed binding for {model_id} requires a collection name"),
                    )
                })?;
            let mut access = IndexedAccess::new(collection);
            match entry.get("key_attribute") {
                None | Some(serde_json::Value::Null) => {}
                Some(serde_json::Value::String(attribute)) if !attribute.is_empty() => {
                    access = access.with_key_attribute(attribute.clone());
                }
                Some(_) => {
                    return Err(liquid_failure(
                        ErrorReason::InvalidDocument,
                        format!(
                            "liquid indexed binding key_attribute for {model_id} must be a non-empty string"
                        ),
                    ));
                }
            }
            bindings.insert(model_id.clone(), access);
        }
        Ok(bindings)
    }
}

/// Portable indexed bracket lookup over a projected drop
/// (`drop[key]` for models declaring `Liquid::IndexedAccess`).
///
/// Integer keys index the bound collection attribute with Ruby `Array#[]`
/// semantics. String keys match the declared `key_attribute` of each item in
/// that collection. A model without a binding has no portable indexed access,
/// so lookup resolves like a plain drop (nil for an unknown key); a binding
/// that names a missing/non-collection attribute, or a string lookup without
/// `key_attribute`, refuses with the named `liquid.indexed-access` clause.
pub fn liquid_index_fetch(
    declaration: &MaterializedDeclaration,
    bindings: &LiquidIndexBindings,
    model_id: &str,
    drop: &Value,
    key: &LiquidKey,
) -> ContractResult<Value> {
    let model = declaration.model(model_id).ok_or_else(|| {
        let mut error = liquid_failure(
            ErrorReason::DanglingReference,
            format!("unknown liquid drop model {model_id}"),
        );
        error.model_id = Some(model_id.to_owned());
        error
    })?;
    let Some(access) = bindings.get(model_id) else {
        return Ok(Value::Null);
    };
    let Some(attribute) = model.attribute(access.collection()) else {
        return Err(refuse_liquid(
            Some(model_id),
            &LIQUID_INDEXED_ACCESS,
            format!(
                "indexed-access collection {:?} for {model_id} is not a declared attribute",
                access.collection()
            ),
        ));
    };
    if !attribute.is_collection() {
        return Err(refuse_liquid(
            Some(model_id),
            &LIQUID_INDEXED_ACCESS,
            format!(
                "indexed-access attribute {:?} for {model_id} is not a collection",
                access.collection()
            ),
        ));
    }
    let Some(Value::Array(items)) = drop.get(access.collection()) else {
        return Ok(Value::Null);
    };
    match key {
        LiquidKey::Index(index) => Ok(array_index(items, *index)
            .and_then(|at| items.get(at))
            .cloned()
            .unwrap_or(Value::Null)),
        LiquidKey::Name(name) => {
            let Some(key_attribute) = access.key_attribute() else {
                return Err(refuse_liquid(
                    Some(model_id),
                    &LIQUID_INDEXED_ACCESS,
                    format!(
                        "indexed-access string key {name:?} for {model_id} requires a key_attribute binding; the Ruby [] method is host code"
                    ),
                ));
            };
            let found = items.iter().find(|item| {
                item.get(key_attribute).and_then(Value::as_str) == Some(name.as_str())
            });
            Ok(found.cloned().unwrap_or(Value::Null))
        }
    }
}

/// Host callback contract for Liquid template rendering.
///
/// The crate never implements Liquid template semantics; a host that embeds
/// the Liquid engine implements this trait. `context` is the projected drop
/// value (typically an object of named drops).
pub trait LiquidTemplateRenderer {
    fn render(&self, template: &str, context: &Value) -> Result<String, String>;
}

/// Dispatches template rendering to a host renderer or refuses with the named
/// `liquid.template` clause when none is installed.
pub fn render_liquid_template(
    renderer: Option<&dyn LiquidTemplateRenderer>,
    template: &str,
    context: &Value,
) -> ContractResult<String> {
    match renderer {
        Some(renderer) => renderer.render(template, context).map_err(|detail| {
            liquid_failure(
                ErrorReason::InvalidDocument,
                crate::capability::clause_detail(
                    &LIQUID_TEMPLATE,
                    format!("host Liquid renderer failed: {detail}"),
                ),
            )
        }),
        None => Err(refuse_liquid(
            None,
            &LIQUID_TEMPLATE,
            "Liquid template rendering requires a host renderer; pass a LiquidTemplateRenderer",
        )),
    }
}

/// Host callback contract for a Ruby `Liquid::IndexedAccess#liquid_fetch`
/// (a user-defined `[]` method).
pub trait LiquidIndexAccess {
    fn liquid_fetch(&self, drop: &Value, key: &LiquidKey) -> Result<Value, String>;
}

/// Dispatches an indexed-access lookup to a host callback or refuses with the
/// named `liquid.indexed-access` clause when none is installed.
pub fn dispatch_liquid_index_access(
    callback: Option<&dyn LiquidIndexAccess>,
    drop: &Value,
    key: &LiquidKey,
) -> ContractResult<Value> {
    match callback {
        Some(callback) => callback.liquid_fetch(drop, key).map_err(|detail| {
            liquid_failure(
                ErrorReason::InvalidDocument,
                crate::capability::clause_detail(
                    &LIQUID_INDEXED_ACCESS,
                    format!("host indexed-access callback failed: {detail}"),
                ),
            )
        }),
        None => Err(refuse_liquid(
            None,
            &LIQUID_INDEXED_ACCESS,
            "Liquid::IndexedAccess delegates to a Ruby-defined [] method; pass a LiquidIndexAccess callback",
        )),
    }
}
