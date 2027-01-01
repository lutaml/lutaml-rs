//! Versioned compiled-plan graph and refusal gates.
//!
//! A plan graph is a table keyed by plan identifier. Nested models reference
//! child plans by identifier (`PlanId`) — never by inline expansion — so
//! recursive and mutually recursive model graphs compile as finite graphs.
//! A compile session stages every plan it builds and publishes the whole
//! table atomically only when the outermost build succeeds.

pub mod builder;
pub mod wire;
pub mod xml;

pub use builder::{PlanBuilder, PlanGraphBuilder};
pub use wire::{
    binary_available, inspect_wire, PlanBlob, PlanCache, PlanWireFormat, PlanWireInfo,
    MAX_WIRE_VALUE_DEPTH, PLAN_BINARY_MAGIC, PLAN_GRAPH_WIRE_SCHEMA, PLAN_WIRE_SCHEMA,
    PLAN_WIRE_VERSION,
};
pub use xml::{
    XmlEngineRowKind, XmlNamespaceForm, XmlRow, XmlRowKind, BUCKET_ROW_KINDS, CHILD_ROW_KINDS,
    CONTENT_KINDS, EMITTABLE_KINDS, MERGEABLE_COLLECTION_ROW_KINDS, NESTED_ROW_KINDS,
    ORDERED_ROW_KINDS, PER_NODE_ROW_KINDS, PLACEHOLDER_KINDS, SERIALIZABLE_KINDS, TEXT_ROW_KINDS,
};

use crate::contracts::{
    BuiltinType, ContractResult, CustomSerialization, TypeBindings, UnmatchedPolicy,
};
use crate::host::{HostBridge, HostCall, HostDirection, HOST_PROTOCOL_VERSION};
use crate::value::Value;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

pub type PlanId = String;

/// The plan wire version this crate implements.
pub const PLAN_VERSION: u32 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PlanFormat {
    Json,
    Yaml,
    Yamls,
    Jsonl,
    Xml,
    Toml,
    Hash,
}

impl PlanFormat {
    pub fn is_kv(self) -> bool {
        !matches!(self, Self::Xml)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Json => "json",
            Self::Yaml => "yaml",
            Self::Yamls => "yamls",
            Self::Jsonl => "jsonl",
            Self::Xml => "xml",
            Self::Toml => "toml",
            Self::Hash => "hash",
        }
    }
}

impl fmt::Display for PlanFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The compiled absent-key action (#1311).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AbsentAction {
    Set,
    Skip,
    Walk,
}

/// The `render_nil` policy attached to a compiled KV emission row.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum RenderNil {
    #[default]
    Omit,
    AsNil,
    AsEmpty,
    AsBlank,
}

impl RenderNil {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Omit => "omit",
            Self::AsNil => "as_nil",
            Self::AsEmpty => "as_empty",
            Self::AsBlank => "as_blank",
        }
    }
}

impl Serialize for RenderNil {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for RenderNil {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserialize_render_nil(deserializer, Self::AsNil)
    }
}

fn deserialize_render_nil<'de, D>(
    deserializer: D,
    affirmative: RenderNil,
) -> Result<RenderNil, D::Error>
where
    D: Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Wire {
        Bool(bool),
        Text(String),
    }
    match Wire::deserialize(deserializer)? {
        Wire::Bool(true) => Ok(affirmative),
        Wire::Bool(false) => Ok(RenderNil::Omit),
        Wire::Text(text) => match text.as_str() {
            "omit" | "omitted" => Ok(RenderNil::Omit),
            "as_nil" | "nil" => Ok(RenderNil::AsNil),
            "as_empty" | "empty" => Ok(RenderNil::AsEmpty),
            "as_blank" | "blank" => Ok(RenderNil::AsBlank),
            other => Err(serde::de::Error::custom(format!(
                "unknown render policy: {other}"
            ))),
        },
    }
}

/// A `render_empty` wire slot: `true` means `as_empty` (keep the empty
/// value), unlike `render_nil` where `true` means `as_nil`.
fn deserialize_render_empty<'de, D>(deserializer: D) -> Result<RenderNil, D::Error>
where
    D: Deserializer<'de>,
{
    deserialize_render_nil(deserializer, RenderNil::AsEmpty)
}

/// Portable scalar type identifier: a builtin registry name, or a custom
/// `Type::Value` identifier that must be bound through `type_bindings`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScalarType {
    Builtin(BuiltinType),
    Custom(String),
}

impl ScalarType {
    pub fn custom_id(&self) -> Option<&str> {
        match self {
            Self::Builtin(_) => None,
            Self::Custom(id) => Some(id),
        }
    }

    pub fn builtin(&self) -> Option<&BuiltinType> {
        match self {
            Self::Builtin(name) => Some(name),
            Self::Custom(_) => None,
        }
    }
}

impl From<BuiltinType> for ScalarType {
    fn from(value: BuiltinType) -> Self {
        Self::Builtin(value)
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum ScalarTypeWire {
    Name(String),
    Tagged {
        kind: String,
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        id: Option<String>,
    },
}

impl<'de> Deserialize<'de> for ScalarType {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        match ScalarTypeWire::deserialize(deserializer)? {
            ScalarTypeWire::Name(name) => builtin_from_name(&name)
                .map(ScalarType::Builtin)
                .map(Ok)
                .unwrap_or_else(|| Ok(ScalarType::Custom(name))),
            ScalarTypeWire::Tagged { kind, name, id } => match kind.as_str() {
                "builtin" => {
                    let name = name.ok_or_else(|| serde::de::Error::missing_field("name"))?;
                    builtin_from_name(&name)
                        .map(ScalarType::Builtin)
                        .ok_or_else(|| serde::de::Error::custom(format!("unknown builtin: {name}")))
                }
                "value" | "custom" => {
                    let id = id
                        .or(name)
                        .ok_or_else(|| serde::de::Error::missing_field("id"))?;
                    Ok(ScalarType::Custom(id))
                }
                other => Err(serde::de::Error::custom(format!(
                    "unknown scalar type kind: {other}"
                ))),
            },
        }
    }
}

impl Serialize for ScalarType {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Builtin(name) => name.serialize(serializer),
            Self::Custom(id) => {
                use serde::ser::SerializeMap;
                let mut map = serializer.serialize_map(Some(2))?;
                map.serialize_entry("kind", "value")?;
                map.serialize_entry("id", id)?;
                map.end()
            }
        }
    }
}

fn builtin_from_name(name: &str) -> Option<BuiltinType> {
    serde_json::from_value::<BuiltinType>(serde_json::Value::String(name.to_owned())).ok()
}

/// Compiled child-map path in a `child_map` row.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum ChildMapPath {
    Key,
    Value,
    Path(Vec<String>),
}

impl ChildMapPath {
    pub fn from_slice(parts: &[&str]) -> Self {
        Self::Path(parts.iter().map(|part| (*part).to_owned()).collect())
    }
}

impl Serialize for ChildMapPath {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Key => serializer.serialize_str("key"),
            Self::Value => serializer.serialize_str("value"),
            Self::Path(parts) => parts.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for ChildMapPath {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Wire {
            One(String),
            Many(Vec<String>),
        }
        match Wire::deserialize(deserializer)? {
            Wire::One(name) => match name.as_str() {
                "key" => Ok(Self::Key),
                "value" => Ok(Self::Value),
                _ => Ok(Self::Path(vec![name])),
            },
            Wire::Many(parts) => Ok(Self::Path(parts)),
        }
    }
}

/// Class-level discriminator (`polymorphic_map:`) carried by a `model` row.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PolymorphicMap {
    #[serde(alias = "key", alias = "name", alias = "attribute", alias = "field")]
    pub discriminator: String,
    #[serde(alias = "map", alias = "polymorphic_map", alias = "mapping")]
    pub cases: BTreeMap<String, PlanId>,
    /// Optional fallthrough plan; when absent, a mapped case resolving to the
    /// row's declared plan uses the row's own plan.
    #[serde(
        default,
        alias = "default",
        alias = "fallback",
        skip_serializing_if = "Option::is_none"
    )]
    pub fallthrough: Option<PlanId>,
}

/// The compiled child-map plan (child mappings, wire names, paths, keys-only
/// flag, child attribute type, nested child plan identifier).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChildMapPlan {
    #[serde(default, alias = "mappings")]
    pub child_mappings: BTreeMap<String, ChildMapPath>,
    #[serde(default, alias = "names")]
    pub wire_names: BTreeMap<String, String>,
    #[serde(default)]
    pub paths: BTreeMap<String, ChildMapPath>,
    #[serde(default)]
    pub keys_only: bool,
    #[serde(rename = "attr_type", default, alias = "attribute_type")]
    pub attr_type: String,
    #[serde(
        default,
        alias = "child_plan",
        alias = "plan_id",
        alias = "nested_plan",
        alias = "plan_ref"
    )]
    pub plan: Option<PlanId>,
}

/// The catch-all `map_unmapped` target: collected unclaimed keys and the set
/// of keys claimed by the plan's rules.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnmappedRow {
    #[serde(alias = "attribute", alias = "to")]
    pub target: String,
    #[serde(default, alias = "claimed_keys", alias = "keys")]
    pub claimed: BTreeSet<String>,
}

fn default_set() -> AbsentAction {
    AbsentAction::Set
}

fn default_skip() -> AbsentAction {
    AbsentAction::Skip
}

fn default_true() -> bool {
    true
}

pub(crate) static EMPTY_WHEN_ATTRIBUTE: BTreeMap<String, String> = BTreeMap::new();

/// Store a row's discriminator pairs only when the rule declares a partition,
/// keeping ordinary rows free of the empty-map payload (and the plan struct
/// compact on allocation-gated workloads).
#[allow(clippy::box_collection)] // null-pointer storage keeps ordinary rows small
pub(crate) fn boxed_when_attribute(
    pairs: &BTreeMap<String, String>,
) -> Option<Box<BTreeMap<String, String>>> {
    (!pairs.is_empty()).then(|| Box::new(pairs.clone()))
}

/// Scalar members are omitted from the wire when absent or empty.
#[allow(clippy::box_collection)] // matches the boxed rare-field storage on KvRow::Model
fn scalar_members_absent<T>(members: &Option<Box<Vec<T>>>) -> bool {
    members.as_ref().is_none_or(|members| members.is_empty())
}

/// One compiled key-value row.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum KvRow {
    Scalar {
        #[serde(alias = "name", alias = "key", alias = "wire_name")]
        wire: String,
        #[serde(alias = "to")]
        attribute: String,
        #[serde(rename = "type", alias = "portable_type", alias = "type_id")]
        scalar_type: ScalarType,
        #[serde(default)]
        collection: bool,
        #[serde(default = "default_set", alias = "absent")]
        absent_action: AbsentAction,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        default: Option<Box<Value>>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        empty_collection_default: bool,
        #[serde(default, skip_serializing_if = "RenderNil::is_omit")]
        render_nil: RenderNil,
        #[serde(
            default,
            skip_serializing_if = "RenderNil::is_omit",
            deserialize_with = "deserialize_render_empty"
        )]
        render_empty: RenderNil,
        /// A default-valued attribute stays on the wire (Ruby's
        /// `render_default: true`); the host decides presence from it.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        render_default: bool,
        #[serde(
            default,
            alias = "with",
            alias = "custom_methods",
            skip_serializing_if = "Option::is_none"
        )]
        custom: Option<CustomSerialization>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        value_map: Option<Box<BTreeMap<String, Value>>>,
        /// Discriminator pairs of a `when_attribute` partition row: wire
        /// object key => expected value. Absent on ordinary rows.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[allow(clippy::box_collection)] // null-pointer storage keeps ordinary rows small
        when_attribute: Option<Box<BTreeMap<String, String>>>,
        /// Policy for occurrences of the shared wire key that no partition
        /// row claims; absent is Ruby's `:drop`.
        #[serde(default, skip_serializing_if = "UnmatchedPolicy::is_drop")]
        unmatched: UnmatchedPolicy,
    },
    Model {
        #[serde(alias = "name", alias = "key", alias = "wire_name")]
        wire: String,
        #[serde(alias = "to")]
        attribute: String,
        #[serde(
            rename = "plan",
            alias = "plan_id",
            alias = "child_plan",
            alias = "nested_plan",
            alias = "plan_ref"
        )]
        plan: PlanId,
        #[serde(default, alias = "register", skip_serializing_if = "Option::is_none")]
        child_register: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        polymorphic_map: Option<PolymorphicMap>,
        /// Scalar member types an attribute-level polymorphic list admits
        /// alongside the model cases (`polymorphic: [Type::String, SomeModel]`).
        /// A non-object item (or non-object document for a singular row)
        /// hydrates as a scalar of the matching member type and emits back as
        /// that scalar; object items keep the model and discriminator path.
        /// Absent for pure-model rows, which stay object-only; boxed so
        /// ordinary rows stay small in allocation-gated workloads.
        #[serde(
            default,
            alias = "polymorphic_scalars",
            alias = "polymorphic_scalar_members",
            skip_serializing_if = "scalar_members_absent"
        )]
        #[allow(clippy::box_collection)] // null-pointer storage keeps ordinary rows small
        scalar_members: Option<Box<Vec<ScalarType>>>,
        #[serde(default)]
        collection: bool,
        #[serde(default = "default_set", alias = "absent")]
        absent_action: AbsentAction,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        default: Option<Box<Value>>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        empty_collection_default: bool,
        #[serde(default, skip_serializing_if = "RenderNil::is_omit")]
        render_nil: RenderNil,
        #[serde(
            default,
            skip_serializing_if = "RenderNil::is_omit",
            deserialize_with = "deserialize_render_empty"
        )]
        render_empty: RenderNil,
        /// See [`KvRow::Scalar::render_default`].
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        render_default: bool,
        #[serde(
            default,
            alias = "with",
            alias = "custom_methods",
            skip_serializing_if = "Option::is_none"
        )]
        custom: Option<CustomSerialization>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        value_map: Option<Box<BTreeMap<String, Value>>>,
        /// Discriminator pairs of a `when_attribute` partition row: wire
        /// object key => expected value. Absent on ordinary rows.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[allow(clippy::box_collection)] // null-pointer storage keeps ordinary rows small
        when_attribute: Option<Box<BTreeMap<String, String>>>,
        /// Policy for occurrences of the shared wire key that no partition
        /// row claims; absent is Ruby's `:drop`.
        #[serde(default, skip_serializing_if = "UnmatchedPolicy::is_drop")]
        unmatched: UnmatchedPolicy,
    },
    ChildMap {
        #[serde(alias = "name", alias = "key", alias = "wire_name")]
        wire: String,
        #[serde(alias = "to")]
        attribute: String,
        #[serde(default, alias = "mappings")]
        child_mappings: BTreeMap<String, ChildMapPath>,
        #[serde(default, alias = "names")]
        wire_names: BTreeMap<String, String>,
        #[serde(default)]
        paths: BTreeMap<String, ChildMapPath>,
        #[serde(default)]
        keys_only: bool,
        #[serde(rename = "attr_type", default, alias = "attribute_type")]
        attr_type: String,
        #[serde(
            default,
            alias = "plan_id",
            alias = "child_plan",
            alias = "nested_plan",
            alias = "plan_ref"
        )]
        plan: Option<PlanId>,
        #[serde(default = "default_true")]
        collection: bool,
        /// A root mapping row consumes the whole document (the keyed map is
        /// the root object) and merges its emitted entries at the root.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        root: bool,
        #[serde(default = "default_skip", alias = "absent")]
        absent_action: AbsentAction,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        default: Option<Box<Value>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        render_nil: Option<RenderNil>,
        #[serde(
            default,
            skip_serializing_if = "RenderNil::is_omit",
            deserialize_with = "deserialize_render_empty"
        )]
        render_empty: RenderNil,
        #[serde(
            default,
            alias = "with",
            alias = "custom_methods",
            skip_serializing_if = "Option::is_none"
        )]
        custom: Option<CustomSerialization>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        value_map: Option<Box<BTreeMap<String, Value>>>,
        /// Discriminator pairs of a `when_attribute` partition row for a
        /// keyed/child mapping: each occurrence is an entry value of the
        /// keyed map. Absent on ordinary rows.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[allow(clippy::box_collection)] // null-pointer storage keeps ordinary rows small
        when_attribute: Option<Box<BTreeMap<String, String>>>,
        /// Policy for keyed entries that no partition rule claims; absent is
        /// Ruby's `:drop`.
        #[serde(default, skip_serializing_if = "UnmatchedPolicy::is_drop")]
        unmatched: UnmatchedPolicy,
    },
    Unmapped {
        #[serde(alias = "attribute")]
        target: String,
        #[serde(default)]
        claimed: BTreeSet<String>,
    },
}

impl RenderNil {
    pub fn is_omit(&self) -> bool {
        matches!(self, Self::Omit)
    }
}

/// One static `value_map` action for a missing-value state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ValueMapAction {
    Nil,
    Empty,
    Omitted,
    Bool(bool),
}

/// Runtime `value_map` overrides passed to one hydration call (Ruby's
/// `from_hash({}, omitted: :empty)` options): each slot replaces the rule's
/// declared `value_map[:from]` state action for absent (`omitted`), null
/// (`nil`) or empty (`empty`) wire values. This is the trusted data binding
/// for Ruby's per-call value-map override; when a host requests the override
/// gate without supplying it, execution refuses with
/// `kv.runtime_value_map_override`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RuntimeValueMapOverrides {
    pub nil: Option<ValueMapAction>,
    pub empty: Option<ValueMapAction>,
    pub omitted: Option<ValueMapAction>,
}

impl RuntimeValueMapOverrides {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_empty(&self) -> bool {
        self.nil.is_none() && self.empty.is_none() && self.omitted.is_none()
    }

    pub fn with_nil(mut self, action: ValueMapAction) -> Self {
        self.nil = Some(action);
        self
    }

    pub fn with_empty(mut self, action: ValueMapAction) -> Self {
        self.empty = Some(action);
        self
    }

    pub fn with_omitted(mut self, action: ValueMapAction) -> Self {
        self.omitted = Some(action);
        self
    }

    /// Merge the override actions over a row's parsed `value_map` `from` state
    /// table; overrides take precedence over the declaration.
    pub fn apply_to_from(&self, map: &mut KvValueMap) {
        if let Some(action) = self.nil {
            map.from.insert("nil".to_owned(), action);
        }
        if let Some(action) = self.empty {
            map.from.insert("empty".to_owned(), action);
        }
        if let Some(action) = self.omitted {
            map.from.insert("omitted".to_owned(), action);
        }
    }
}

/// The parsed static `value_map` of a key-value row: `from` maps source
/// missing-value states (`nil`, `empty`, `omitted`) to model states, `to`
/// maps model missing-value states to wire states. The wire may carry a flat
/// map (read as `from`) or a nested `{ "from": {...}, "to": {...} }` object.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct KvValueMap {
    pub from: BTreeMap<String, ValueMapAction>,
    pub to: BTreeMap<String, ValueMapAction>,
}

fn parse_value_map_entries(
    entries: &BTreeMap<String, Value>,
    boolean_attribute: bool,
) -> Result<BTreeMap<String, ValueMapAction>, String> {
    let mut parsed = BTreeMap::new();
    for (key, value) in entries {
        let state = match key.as_str() {
            "nil" | "empty" | "omitted" => key.as_str(),
            other => return Err(format!("unknown value_map state {other}")),
        };
        let action = match value {
            Value::String(text) => match text.as_str() {
                "nil" => ValueMapAction::Nil,
                "empty" => ValueMapAction::Empty,
                "omitted" => ValueMapAction::Omitted,
                other => return Err(format!("unknown value_map action {other}")),
            },
            Value::Bool(flag) => {
                if !boolean_attribute {
                    return Err("boolean value_map actions require a boolean attribute".to_owned());
                }
                ValueMapAction::Bool(*flag)
            }
            _ => return Err("value_map actions must be symbolic strings or booleans".to_owned()),
        };
        parsed.insert(state.to_owned(), action);
    }
    Ok(parsed)
}

impl KvValueMap {
    /// Parse a static row `value_map`. Boolean actions are valid only for a
    /// boolean-typed scalar attribute.
    pub fn parse(map: &BTreeMap<String, Value>, boolean_attribute: bool) -> Result<Self, String> {
        let nested = map.keys().any(|key| key == "from" || key == "to");
        if !nested {
            let from = parse_value_map_entries(map, boolean_attribute)?;
            return Ok(Self {
                from,
                to: BTreeMap::new(),
            });
        }
        let mut from = BTreeMap::new();
        let mut to = BTreeMap::new();
        for (key, value) in map {
            let target = match key.as_str() {
                "from" => &mut from,
                "to" => &mut to,
                other => return Err(format!("unknown value_map key {other}")),
            };
            let Value::Object(entries) = value else {
                return Err(format!("value_map {key} must be an object"));
            };
            let table: BTreeMap<String, Value> = entries
                .entries()
                .iter()
                .map(|(state, action)| (state.clone(), action.clone()))
                .collect();
            *target = parse_value_map_entries(&table, boolean_attribute)?;
        }
        Ok(Self { from, to })
    }

    pub fn action_from(&self, state: &str) -> Option<ValueMapAction> {
        self.from.get(state).copied()
    }

    pub fn to_action(&self, state: &str) -> Option<ValueMapAction> {
        self.to.get(state).copied()
    }
}

impl KvRow {
    pub fn kind_name(&self) -> &'static str {
        match self {
            Self::Scalar { .. } => "scalar",
            Self::Model { .. } => "model",
            Self::ChildMap { .. } => "child_map",
            Self::Unmapped { .. } => "unmapped",
        }
    }

    pub fn wire(&self) -> Option<&str> {
        match self {
            Self::Scalar { wire, .. } | Self::Model { wire, .. } | Self::ChildMap { wire, .. } => {
                Some(wire)
            }
            Self::Unmapped { .. } => None,
        }
    }

    pub fn attribute(&self) -> Option<&str> {
        match self {
            Self::Scalar { attribute, .. }
            | Self::Model { attribute, .. }
            | Self::ChildMap { attribute, .. } => Some(attribute),
            Self::Unmapped { .. } => None,
        }
    }

    pub fn collection(&self) -> bool {
        match self {
            Self::Scalar { collection, .. } | Self::Model { collection, .. } => *collection,
            Self::ChildMap { collection, .. } => *collection,
            Self::Unmapped { .. } => false,
        }
    }

    /// Scalar member types admitted by a polymorphic model row. Empty for
    /// every other row kind and for pure-model rows.
    pub fn scalar_members(&self) -> &[ScalarType] {
        match self {
            Self::Model { scalar_members, .. } => {
                scalar_members.as_deref().map(Vec::as_slice).unwrap_or(&[])
            }
            _ => &[],
        }
    }

    /// Whether a model row admits scalar members alongside its model cases.
    pub fn admits_scalars(&self) -> bool {
        !self.scalar_members().is_empty()
    }

    pub fn absent_action(&self) -> Option<AbsentAction> {
        match self {
            Self::Scalar { absent_action, .. }
            | Self::Model { absent_action, .. }
            | Self::ChildMap { absent_action, .. } => Some(*absent_action),
            Self::Unmapped { .. } => None,
        }
    }

    pub fn render_nil(&self) -> RenderNil {
        match self {
            Self::Scalar { render_nil, .. } | Self::Model { render_nil, .. } => *render_nil,
            Self::ChildMap { render_nil, .. } => render_nil.unwrap_or_default(),
            Self::Unmapped { .. } => RenderNil::Omit,
        }
    }

    /// The empty-value emission policy carried by the row. Missing legacy
    /// fields default to `omit`, matching Ruby's `render_empty: false`.
    pub fn render_empty(&self) -> RenderNil {
        match self {
            Self::Scalar { render_empty, .. } | Self::Model { render_empty, .. } => *render_empty,
            Self::ChildMap { render_empty, .. } => *render_empty,
            Self::Unmapped { .. } => RenderNil::Omit,
        }
    }

    /// Whether a default-valued attribute is rendered (Ruby's
    /// `render_default: true`). Missing on the legacy wire, so it defaults
    /// to `false`; child-map rows never carry it.
    pub fn render_default(&self) -> bool {
        match self {
            Self::Scalar { render_default, .. } | Self::Model { render_default, .. } => {
                *render_default
            }
            Self::ChildMap { .. } | Self::Unmapped { .. } => false,
        }
    }

    /// Whether a child-map row consumes and emits at the document root
    /// (`root_mappings:`).
    pub fn is_root_map(&self) -> bool {
        matches!(self, Self::ChildMap { root: true, .. })
    }

    pub fn custom(&self) -> Option<&CustomSerialization> {
        match self {
            Self::Scalar { custom, .. }
            | Self::Model { custom, .. }
            | Self::ChildMap { custom, .. } => custom.as_ref(),
            Self::Unmapped { .. } => None,
        }
    }

    pub fn value_map(&self) -> Option<&BTreeMap<String, Value>> {
        match self {
            Self::Scalar { value_map, .. }
            | Self::Model { value_map, .. }
            | Self::ChildMap { value_map, .. } => value_map.as_deref(),
            Self::Unmapped { .. } => None,
        }
    }

    /// The row's `when_attribute` discriminator pairs (empty for an ordinary
    /// rule or row kinds that do not carry partitions).
    pub fn when_attribute(&self) -> &BTreeMap<String, String> {
        match self {
            Self::Scalar { when_attribute, .. }
            | Self::Model { when_attribute, .. }
            | Self::ChildMap { when_attribute, .. } => {
                when_attribute.as_deref().unwrap_or(&EMPTY_WHEN_ATTRIBUTE)
            }
            Self::Unmapped { .. } => &EMPTY_WHEN_ATTRIBUTE,
        }
    }

    /// Whether the row declares a `when_attribute` partition.
    pub fn is_partition(&self) -> bool {
        !self.when_attribute().is_empty()
    }

    /// The row's `unmatched` policy (Ruby default `:drop`).
    pub fn unmatched(&self) -> UnmatchedPolicy {
        match self {
            Self::Scalar { unmatched, .. }
            | Self::Model { unmatched, .. }
            | Self::ChildMap { unmatched, .. } => *unmatched,
            Self::Unmapped { .. } => UnmatchedPolicy::Drop,
        }
    }

    /// Parse this row's static `value_map`. Only scalar rows support one; an
    /// empty map is treated as absent. Errors are clause-shaped:
    /// `kv.value_map_non_scalar` for non-scalar rows and
    /// `kv.value_map_unsupported` for malformed entries.
    pub fn parsed_value_map(&self) -> Result<Option<KvValueMap>, RefusalClause> {
        let Some(map) = self.value_map() else {
            return Ok(None);
        };
        if map.is_empty() {
            return Ok(None);
        }
        let boolean = match self {
            Self::Scalar { scalar_type, .. } => {
                matches!(scalar_type, ScalarType::Builtin(BuiltinType::Boolean))
            }
            _ => return Err(RefusalClause::KvValueMapNonScalar),
        };
        KvValueMap::parse(map, boolean)
            .map(Some)
            .map_err(|_| RefusalClause::KvValueMapUnsupported)
    }

    pub fn child_map_plan(&self) -> Option<ChildMapPlan> {
        match self {
            Self::ChildMap {
                child_mappings,
                wire_names,
                paths,
                keys_only,
                attr_type,
                plan,
                ..
            } => Some(ChildMapPlan {
                child_mappings: child_mappings.clone(),
                wire_names: wire_names.clone(),
                paths: paths.clone(),
                keys_only: *keys_only,
                attr_type: attr_type.clone(),
                plan: plan.clone(),
            }),
            _ => None,
        }
    }

    pub fn default_value(&self) -> Option<&Value> {
        match self {
            Self::Scalar { default, .. }
            | Self::Model { default, .. }
            | Self::ChildMap { default, .. } => default.as_deref(),
            Self::Unmapped { .. } => None,
        }
    }

    pub fn empty_collection_default(&self) -> bool {
        match self {
            Self::Scalar {
                empty_collection_default,
                ..
            }
            | Self::Model {
                empty_collection_default,
                ..
            } => *empty_collection_default,
            _ => false,
        }
    }

    pub fn as_unmapped(&self) -> Option<UnmappedRow> {
        match self {
            Self::Unmapped { target, claimed } => Some(UnmappedRow {
                target: target.clone(),
                claimed: claimed.clone(),
            }),
            _ => None,
        }
    }
}

/// One `when_attribute` partition group of a key-value plan: every scalar or
/// model row sharing one wire key when at least one row declares discriminator
/// pairs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct KvPartitionGroup {
    pub wire: String,
    pub rows: Vec<usize>,
    pub has_plain: bool,
    pub raise: bool,
    /// Every row in the group maps a keyed child map, so occurrences are
    /// map entries and emission merges one object rather than an array.
    pub keyed: bool,
    /// The keyed group is a root mapping (entries merge at the document root).
    pub root: bool,
}

/// Group the scalar/model rows of a key-value plan by their shared wire key.
/// Returns `(row index -> group index, groups)` in first-row order. Empty when
/// no row declares `when_attribute`.
pub(crate) fn kv_partition_groups(rows: &[KvRow]) -> (Vec<Option<usize>>, Vec<KvPartitionGroup>) {
    if !rows.iter().any(KvRow::is_partition) {
        return (Vec::new(), Vec::new());
    }
    let mut groups: Vec<KvPartitionGroup> = Vec::new();
    let mut group_of: Vec<Option<usize>> = vec![None; rows.len()];
    for row in rows {
        if !row.is_partition()
            || !matches!(
                row,
                KvRow::Scalar { .. } | KvRow::Model { .. } | KvRow::ChildMap { .. }
            )
        {
            continue;
        }
        let Some(wire) = row.wire() else { continue };
        if !groups.iter().any(|group| group.wire == wire) {
            groups.push(KvPartitionGroup {
                wire: wire.to_owned(),
                rows: Vec::new(),
                has_plain: false,
                raise: false,
                keyed: false,
                root: false,
            });
        }
    }
    if groups.is_empty() {
        return (group_of, groups);
    }
    for (index, row) in rows.iter().enumerate() {
        if !matches!(
            row,
            KvRow::Scalar { .. } | KvRow::Model { .. } | KvRow::ChildMap { .. }
        ) {
            continue;
        }
        let Some(wire) = row.wire() else { continue };
        let Some(gid) = groups.iter().position(|group| group.wire == wire) else {
            continue;
        };
        groups[gid].rows.push(index);
        group_of[index] = Some(gid);
        if row.is_partition() {
            if row.unmatched().is_raise() {
                groups[gid].raise = true;
            }
        } else {
            groups[gid].has_plain = true;
        }
    }
    for group in &mut groups {
        group.keyed = group
            .rows
            .iter()
            .all(|&index| matches!(rows[index], KvRow::ChildMap { .. }));
        group.root = group
            .rows
            .iter()
            .any(|&index| matches!(rows[index], KvRow::ChildMap { root: true, .. }));
    }
    (group_of, groups)
}

impl From<UnmappedRow> for KvRow {
    fn from(row: UnmappedRow) -> Self {
        Self::Unmapped {
            target: row.target,
            claimed: row.claimed,
        }
    }
}

/// Pick the scalar member that owns a non-object wire value, mirroring Ruby's
/// `Attribute#polymorphic_member_type_for`: the first member whose cast keeps
/// the value's JSON scalar shape, falling back to the first declared member.
/// `members` must be non-empty.
pub fn select_scalar_member<'a>(members: &'a [ScalarType], value: &Value) -> &'a ScalarType {
    members
        .iter()
        .find(|member| scalar_member_shape_matches(member, value))
        .unwrap_or(&members[0])
}

fn scalar_member_shape_matches(member: &ScalarType, value: &Value) -> bool {
    let ScalarType::Builtin(builtin) = member else {
        return false;
    };
    match value {
        Value::Bool(_) => matches!(builtin, BuiltinType::Boolean),
        Value::Number(_) => matches!(
            builtin,
            BuiltinType::Integer
                | BuiltinType::PositiveInteger
                | BuiltinType::NonNegativeInteger
                | BuiltinType::Decimal
                | BuiltinType::Rational
                | BuiltinType::Float
        ),
        Value::String(_) => matches!(
            builtin,
            BuiltinType::String
                | BuiltinType::Token
                | BuiltinType::Uri
                | BuiltinType::UriReference
                | BuiltinType::Email
                | BuiltinType::EmailAddress
                | BuiltinType::Hostname
                | BuiltinType::Ip
                | BuiltinType::IpV4Address
                | BuiltinType::IpV6Address
                | BuiltinType::Uuid
                | BuiltinType::Base64Binary
                | BuiltinType::HexBinary
                | BuiltinType::IdRefs
                | BuiltinType::NmTokens
                | BuiltinType::GYear
                | BuiltinType::GYearMonth
                | BuiltinType::GMonth
                | BuiltinType::GMonthDay
                | BuiltinType::GDay
        ),
        _ => false,
    }
}

/// Rows of a plan, typed by the plan's format lane.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlanRows {
    Kv(Vec<KvRow>),
    Xml(Vec<XmlRow>),
}

/// Optional root element namespace metadata for an XML plan.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct XmlRootNamespace {
    #[serde(alias = "href")]
    pub uri: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefix: Option<String>,
}

/// One versioned plan envelope.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    pub plan_version: u32,
    pub format: PlanFormat,
    pub model: String,
    pub register: Option<String>,
    pub rows: PlanRows,
    pub unmapped: Option<UnmappedRow>,
    /// XML root element name (when the plan carries one; the model id is
    /// the fallback).
    pub root: Option<String>,
    /// XML root element namespace metadata.
    pub namespace: Option<XmlRootNamespace>,
    /// XML mixed-content flag: document order of child elements and text is
    /// preserved through `HydratedModel::content_order`.
    pub mixed_content: Option<bool>,
    /// XML ordered-content metadata (`element_order`).
    pub element_order: Option<Vec<String>>,
    pub ordered: Option<bool>,
    /// Row indices of hook-only key-value rules (`custom` without a mapped
    /// attribute). These rows carry hook names for the host bridge and have no
    /// model attribute of their own, so the ordinary row path skips them.
    pub hook_only_rows: Vec<usize>,
}

impl Plan {
    pub fn kv(
        format: PlanFormat,
        model: impl Into<String>,
        register: Option<String>,
        rows: Vec<KvRow>,
        unmapped: Option<UnmappedRow>,
    ) -> Self {
        Self {
            plan_version: PLAN_VERSION,
            format,
            model: model.into(),
            register,
            rows: PlanRows::Kv(rows),
            unmapped,
            root: None,
            namespace: None,
            mixed_content: None,
            element_order: None,
            ordered: None,
            hook_only_rows: Vec::new(),
        }
    }

    pub fn xml(
        model: impl Into<String>,
        register: Option<String>,
        rows: Vec<XmlRow>,
        element_order: Option<Vec<String>>,
    ) -> Self {
        Self {
            plan_version: PLAN_VERSION,
            format: PlanFormat::Xml,
            model: model.into(),
            register,
            rows: PlanRows::Xml(rows),
            unmapped: None,
            root: None,
            namespace: None,
            mixed_content: None,
            element_order,
            ordered: None,
            hook_only_rows: Vec::new(),
        }
    }

    /// Mark key-value rows whose rule is hook-only (`custom` without a mapped
    /// attribute).
    pub fn with_hook_only_rows(mut self, rows: Vec<usize>) -> Self {
        self.hook_only_rows = rows;
        self
    }

    /// Whether the key-value row at `index` is a hook-only rule.
    pub fn is_hook_only_row(&self, index: usize) -> bool {
        self.hook_only_rows.contains(&index)
    }

    /// Attach an explicit XML root element name.
    pub fn with_root(mut self, root: impl Into<String>) -> Self {
        self.root = Some(root.into());
        self
    }

    /// Attach XML root element namespace metadata.
    pub fn with_namespace(mut self, uri: impl Into<String>, prefix: Option<String>) -> Self {
        self.namespace = Some(XmlRootNamespace {
            uri: uri.into(),
            prefix,
        });
        self
    }

    /// Mark the plan as mixed-content (document-order content tokens).
    pub fn with_mixed_content(mut self, mixed: bool) -> Self {
        self.mixed_content = Some(mixed);
        self
    }

    /// The XML root element name: explicit `root`, else the model name
    /// (with any `::` path or `@register` suffix stripped).
    pub fn root_element_name(&self) -> String {
        if let Some(root) = &self.root {
            return root.clone();
        }
        let model = self.model.as_str();
        let model = model.split_once('@').map(|(name, _)| name).unwrap_or(model);
        model.rsplit("::").next().unwrap_or(model).to_owned()
    }

    pub fn kv_rows(&self) -> Option<&[KvRow]> {
        match &self.rows {
            PlanRows::Kv(rows) => Some(rows),
            PlanRows::Xml(_) => None,
        }
    }

    pub fn xml_rows(&self) -> Option<&[XmlRow]> {
        match &self.rows {
            PlanRows::Xml(rows) => Some(rows),
            PlanRows::Kv(_) => None,
        }
    }

    /// Any unmapped row, taking the envelope slot first and then scanning
    /// inline `unmapped` rows.
    pub fn unmapped_row(&self) -> Option<UnmappedRow> {
        if let Some(unmapped) = &self.unmapped {
            return Some(unmapped.clone());
        }
        self.kv_rows()
            .and_then(|rows| rows.iter().find_map(KvRow::as_unmapped))
    }

    /// Nested plan identifiers referenced by this plan.
    pub fn referenced_plans(&self) -> Vec<PlanId> {
        let mut refs = Vec::new();
        match &self.rows {
            PlanRows::Kv(rows) => {
                for row in rows {
                    match row {
                        KvRow::Model {
                            plan,
                            polymorphic_map,
                            ..
                        } => {
                            refs.push(plan.clone());
                            if let Some(map) = polymorphic_map {
                                refs.extend(map.cases.values().cloned());
                                if let Some(fallthrough) = &map.fallthrough {
                                    refs.push(fallthrough.clone());
                                }
                            }
                        }
                        KvRow::ChildMap {
                            plan: Some(plan), ..
                        } => refs.push(plan.clone()),
                        _ => {}
                    }
                }
            }
            PlanRows::Xml(rows) => {
                for row in rows {
                    if let Some(plan) = &row.plan {
                        refs.push(plan.clone());
                    }
                }
            }
        }
        refs
    }

    /// Refusal gate for plan execution under the supplied type bindings.
    /// XML plans use the XML hydration gate; key-value plans use the KV gate.
    pub fn refusals(&self, type_bindings: &TypeBindings) -> Vec<Refusal> {
        if self.format == PlanFormat::Xml {
            return self.xml_hydration_refusals(type_bindings);
        }
        let mut refusals = Vec::new();
        let Some(rows) = self.kv_rows() else {
            return refusals;
        };
        for row in rows {
            let attribute = row.attribute().unwrap_or("").to_owned();
            if let Some(custom) = row.custom() {
                // Every declared hook slot is refused by key and name; a
                // bidirectional rule contributes both its read and write
                // slots (each direction has its own install seam).
                for (direction, hook) in [
                    (HostDirection::Read, custom.from.as_ref()),
                    (HostDirection::Write, custom.to.as_ref()),
                ] {
                    if let Some(hook) = hook {
                        refusals.push(Refusal::CustomMethod {
                            plan: self.model.clone(),
                            attribute: attribute.clone(),
                            hook: hook.clone(),
                            direction: Some(direction),
                            clause: RefusalClause::KvCustomMethod,
                        });
                    }
                }
            }
            if let Some(map) = row.value_map() {
                if !map.is_empty() {
                    match row.parsed_value_map() {
                        Ok(_) => {}
                        Err(clause) => refusals.push(Refusal::UnsupportedShape {
                            plan: self.model.clone(),
                            detail: match clause {
                                RefusalClause::KvValueMapNonScalar => {
                                    "value_map is only supported on scalar rows".into()
                                }
                                _ => "unsupported value_map entry".into(),
                            },
                            clause,
                        }),
                    }
                }
            }
            if let KvRow::ChildMap {
                collection,
                plan,
                attr_type,
                ..
            } = row
            {
                if !*collection {
                    refusals.push(Refusal::UnsupportedShape {
                        plan: self.model.clone(),
                        detail: "singular child_map row".into(),
                        clause: RefusalClause::KvChildMapSingular,
                    });
                }
                if plan.is_none() && attr_type.trim().is_empty() {
                    refusals.push(Refusal::UnsupportedShape {
                        plan: self.model.clone(),
                        detail: "child_map row carries no nested plan reference".into(),
                        clause: RefusalClause::KvChildMapMissingPlan,
                    });
                }
            }
            if let KvRow::Scalar {
                scalar_type: ScalarType::Custom(type_id),
                ..
            } = row
            {
                if !binding_present(type_bindings, type_id) {
                    refusals.push(Refusal::CustomTypeWithoutBinding {
                        plan: self.model.clone(),
                        attribute: attribute.clone(),
                        type_id: type_id.clone(),
                        clause: RefusalClause::KvUnboundCustomType,
                    });
                }
            }
            if let KvRow::Model {
                scalar_members: Some(members),
                ..
            } = row
            {
                for member in members.iter() {
                    if let ScalarType::Custom(type_id) = member {
                        if !binding_present(type_bindings, type_id) {
                            refusals.push(Refusal::CustomTypeWithoutBinding {
                                plan: self.model.clone(),
                                attribute: attribute.clone(),
                                type_id: type_id.clone(),
                                clause: RefusalClause::KvUnboundCustomType,
                            });
                        }
                    }
                }
            }
        }
        refusals
    }

    /// Refusals that remain for one execution phase after consulting an
    /// installed host bridge.
    ///
    /// Hydration (`HostDirection::Read`) consults `from` hook slots and
    /// emission (`HostDirection::Write`) consults `to` hook slots. A
    /// key-value custom hook slot handled by the bridge no longer refuses and
    /// the other phase's hook refusals do not block this phase. XML hook rows
    /// (which carry no direction) and every non-hook refusal still refuse.
    pub fn refusals_with_host(
        &self,
        type_bindings: &TypeBindings,
        host: Option<&dyn HostBridge>,
        phase: HostDirection,
    ) -> Vec<Refusal> {
        let mut refusals = self.refusals(type_bindings);
        refusals.retain(|refusal| !self.host_resolves_refusal(host, refusal, phase));
        refusals
    }

    fn host_resolves_refusal(
        &self,
        host: Option<&dyn HostBridge>,
        refusal: &Refusal,
        phase: HostDirection,
    ) -> bool {
        let Refusal::CustomMethod {
            attribute,
            hook,
            direction: Some(direction),
            clause: RefusalClause::KvCustomMethod,
            ..
        } = refusal
        else {
            return false;
        };
        let Some(host) = host else {
            return false;
        };
        if *direction != phase {
            // The other phase's hook slot is not part of this execution.
            return true;
        }
        if host.protocol_version() != HOST_PROTOCOL_VERSION {
            return false;
        }
        let Some(rows) = self.kv_rows() else {
            return false;
        };
        rows.iter().enumerate().any(|(index, row)| {
            if row.attribute().unwrap_or("") != attribute {
                return false;
            }
            let Some(custom) = row.custom() else {
                return false;
            };
            let matches_hook = match direction {
                HostDirection::Read => custom.from.as_deref() == Some(hook.as_str()),
                HostDirection::Write => custom.to.as_deref() == Some(hook.as_str()),
            };
            if !matches_hook {
                return false;
            }
            let mut call = HostCall::custom_method(self.model.clone(), hook.clone(), *direction)
                .with_wire(row.wire().unwrap_or_default().to_owned());
            if !self.is_hook_only_row(index) {
                call = call.with_attribute(attribute.clone());
            }
            host.handles(&call)
        })
    }

    /// Refusal gate for XML native serialization: only
    /// `PlanSerializer::SERIALIZABLE_KINDS` and no ordered content without
    /// `element_order`.
    pub fn xml_serialization_refusals(&self) -> Vec<Refusal> {
        let mut refusals = Vec::new();
        let Some(rows) = self.xml_rows() else {
            return refusals;
        };
        if self.ordered == Some(true) && self.element_order.is_none() {
            refusals.push(Refusal::UnsupportedShape {
                plan: self.model.clone(),
                detail: "ordered model without element_order".into(),
                clause: RefusalClause::XmlOrderedWithoutElementOrder,
            });
        }
        for row in rows {
            if row.kind == XmlRowKind::CustomMethod || row.has_custom_hook() {
                refusals.push(Refusal::CustomMethod {
                    plan: self.model.clone(),
                    attribute: row.attribute.clone().unwrap_or_default(),
                    hook: row
                        .custom
                        .as_ref()
                        .and_then(|custom| custom.from.clone().or_else(|| custom.to.clone()))
                        .unwrap_or_else(|| "custom_method".into()),
                    direction: None,
                    clause: RefusalClause::XmlCustomMethodRow,
                });
            }
            let native_polymorphic =
                row.kind == XmlRowKind::Polymorphic && row.discriminator.is_some();
            if !row.kind.is_serializable() && !native_polymorphic {
                refusals.push(Refusal::XmlRowNotSerializable {
                    plan: self.model.clone(),
                    row_kind: row.kind,
                    clause: RefusalClause::for_xml_row_kind(row.kind)
                        .unwrap_or(RefusalClause::XmlRowNotSerializable),
                });
            }
            if row.kind == XmlRowKind::OrderedDeferred && self.element_order.is_none() {
                refusals.push(Refusal::UnsupportedShape {
                    plan: self.model.clone(),
                    detail: "ordered_deferred row without element_order".into(),
                    clause: RefusalClause::XmlOrderedDeferredWithoutElementOrder,
                });
            }
        }
        refusals
    }

    /// Refusal gate for XML hydration into the native engine.
    pub fn xml_hydration_refusals(&self, type_bindings: &TypeBindings) -> Vec<Refusal> {
        let mut refusals = Vec::new();
        let Some(rows) = self.xml_rows() else {
            return refusals;
        };
        if self.ordered == Some(true) && self.element_order.is_none() {
            refusals.push(Refusal::UnsupportedShape {
                plan: self.model.clone(),
                detail: "ordered model without element_order".into(),
                clause: RefusalClause::XmlOrderedWithoutElementOrder,
            });
        }
        for row in rows {
            let attribute = row.attribute.clone().unwrap_or_default();
            if row.kind == XmlRowKind::CustomMethod || row.has_custom_hook() {
                refusals.push(Refusal::CustomMethod {
                    plan: self.model.clone(),
                    attribute: attribute.clone(),
                    hook: row
                        .custom
                        .as_ref()
                        .and_then(|custom| custom.from.clone().or_else(|| custom.to.clone()))
                        .unwrap_or_else(|| "custom_method".into()),
                    direction: None,
                    clause: RefusalClause::XmlCustomMethodRow,
                });
            }
            match row.kind {
                XmlRowKind::WildcardAny => refusals.push(Refusal::UnsupportedShape {
                    plan: self.model.clone(),
                    detail: "wildcard_any row".into(),
                    clause: RefusalClause::XmlWildcardAnyRow,
                }),
                XmlRowKind::CollectionCb if row.is_attribute() => {
                    refusals.push(Refusal::UnsupportedShape {
                        plan: self.model.clone(),
                        detail: format!("xml attribute row kind {}", row.kind.wire_name()),
                        clause: RefusalClause::XmlAttributeRowKind,
                    })
                }
                XmlRowKind::CollectionCb => refusals.push(Refusal::UnsupportedShape {
                    plan: self.model.clone(),
                    detail: "callback row".into(),
                    clause: RefusalClause::XmlCollectionCbRow,
                }),
                XmlRowKind::ChildDeferred => refusals.push(Refusal::UnsupportedShape {
                    plan: self.model.clone(),
                    detail: "child_deferred row".into(),
                    clause: RefusalClause::XmlChildDeferredRow,
                }),
                XmlRowKind::Polymorphic if row.discriminator.is_none() => {
                    refusals.push(Refusal::UnsupportedShape {
                        plan: self.model.clone(),
                        detail: "polymorphic row".into(),
                        clause: RefusalClause::XmlPolymorphicRow,
                    })
                }
                XmlRowKind::OrderedDeferred if self.element_order.is_none() => {
                    refusals.push(Refusal::UnsupportedShape {
                        plan: self.model.clone(),
                        detail: "ordered_deferred row without element_order".into(),
                        clause: RefusalClause::XmlOrderedDeferredWithoutElementOrder,
                    })
                }
                _ => {}
            }
            if row.instance_dependent {
                refusals.push(Refusal::UnsupportedShape {
                    plan: self.model.clone(),
                    detail: "instance-dependent namespaced spelling".into(),
                    clause: RefusalClause::XmlInstanceDependentSpelling,
                });
            }
            if let Some(ScalarType::Custom(type_id)) = &row.value_type {
                if !binding_present(type_bindings, type_id) {
                    refusals.push(Refusal::CustomTypeWithoutBinding {
                        plan: self.model.clone(),
                        attribute: attribute.clone(),
                        type_id: type_id.clone(),
                        clause: RefusalClause::XmlUnboundCustomType,
                    });
                }
            }
        }
        refusals
    }
}

fn binding_present(type_bindings: &TypeBindings, type_id: &str) -> bool {
    type_bindings
        .get(type_id)
        .is_some_and(|binding| !binding.rust_type.trim().is_empty())
}

// ---- Plan wire serialization -------------------------------------------------

impl Serialize for Plan {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let row_values: Vec<serde_json::Value> = match &self.rows {
            PlanRows::Kv(rows) => rows
                .iter()
                .map(serde_json::to_value)
                .collect::<Result<_, _>>()
                .map_err(serde::ser::Error::custom)?,
            PlanRows::Xml(rows) => rows
                .iter()
                .map(serde_json::to_value)
                .collect::<Result<_, _>>()
                .map_err(serde::ser::Error::custom)?,
        };
        let mut count = 6;
        if self.root.is_some() {
            count += 1;
        }
        if self.namespace.is_some() {
            count += 1;
        }
        if self.mixed_content.is_some() {
            count += 1;
        }
        if self.element_order.is_some() {
            count += 1;
        }
        if self.ordered.is_some() {
            count += 1;
        }
        if !self.hook_only_rows.is_empty() {
            count += 1;
        }
        let mut map = serializer.serialize_map(Some(count))?;
        map.serialize_entry("plan_version", &self.plan_version)?;
        map.serialize_entry("format", &self.format)?;
        map.serialize_entry("model", &self.model)?;
        map.serialize_entry("register", &self.register)?;
        map.serialize_entry("rows", &row_values)?;
        map.serialize_entry("unmapped", &self.unmapped)?;
        if let Some(root) = &self.root {
            map.serialize_entry("root", root)?;
        }
        if let Some(namespace) = &self.namespace {
            map.serialize_entry("namespace", namespace)?;
        }
        if let Some(mixed) = &self.mixed_content {
            map.serialize_entry("mixed_content", mixed)?;
        }
        if let Some(order) = &self.element_order {
            map.serialize_entry("element_order", order)?;
        }
        if let Some(ordered) = &self.ordered {
            map.serialize_entry("ordered", ordered)?;
        }
        if !self.hook_only_rows.is_empty() {
            map.serialize_entry("hook_only_rows", &self.hook_only_rows)?;
        }
        map.end()
    }
}

/// Accept both flat child_map rows and rows carrying a nested
/// `child_plan` object (the compiled child-map plan descriptor).
fn normalize_kv_row_value(mut value: serde_json::Value) -> serde_json::Value {
    let Some(object) = value.as_object_mut() else {
        return value;
    };
    let default = object.get("default").cloned();
    if let Some(default_value) = default {
        if let Some(default_object) = default_value.as_object() {
            if let Some(serde_json::Value::Bool(present)) = default_object.get("present") {
                if !*present {
                    object.remove("default");
                } else if let Some(value) = default_object.get("value") {
                    object.insert("default".to_owned(), value.clone());
                }
            }
        }
    }
    if object.get("kind").and_then(serde_json::Value::as_str) != Some("child_map") {
        return value;
    }
    let Some(nested) = object.remove("child_plan") else {
        return value;
    };
    match nested {
        serde_json::Value::Object(map) => {
            for (key, nested_value) in map {
                let target_key = match key.as_str() {
                    "child_plan" | "child_plan_id" | "plan_id" => "plan".to_owned(),
                    other => other.to_owned(),
                };
                object.entry(target_key).or_insert(nested_value);
            }
        }
        serde_json::Value::String(plan_id) => {
            object
                .entry("plan".to_owned())
                .or_insert(serde_json::Value::String(plan_id));
        }
        _ => {}
    }
    value
}

#[derive(Deserialize)]
struct RawPlan {
    #[serde(default)]
    plan_version: Option<u32>,
    format: PlanFormat,
    model: String,
    #[serde(default)]
    register: Option<String>,
    #[serde(default)]
    rows: Vec<serde_json::Value>,
    #[serde(default)]
    unmapped: Option<UnmappedRow>,
    #[serde(default)]
    root: Option<String>,
    #[serde(default)]
    namespace: Option<XmlRootNamespace>,
    #[serde(default)]
    mixed_content: Option<bool>,
    #[serde(default)]
    element_order: Option<Vec<String>>,
    #[serde(default)]
    ordered: Option<bool>,
    #[serde(default)]
    hook_only_rows: Vec<usize>,
}

impl<'de> Deserialize<'de> for Plan {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = RawPlan::deserialize(deserializer)?;
        let rows = match raw.format {
            PlanFormat::Xml => PlanRows::Xml(
                raw.rows
                    .into_iter()
                    .map(serde_json::from_value::<XmlRow>)
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(serde::de::Error::custom)?,
            ),
            _ => PlanRows::Kv(
                raw.rows
                    .into_iter()
                    .map(normalize_kv_row_value)
                    .map(serde_json::from_value::<KvRow>)
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(serde::de::Error::custom)?,
            ),
        };
        Ok(Plan {
            plan_version: raw.plan_version.unwrap_or(PLAN_VERSION),
            format: raw.format,
            model: raw.model,
            register: raw.register,
            rows,
            unmapped: raw.unmapped,
            root: raw.root,
            namespace: raw.namespace,
            mixed_content: raw.mixed_content,
            element_order: raw.element_order,
            ordered: raw.ordered,
            hook_only_rows: raw.hook_only_rows,
        })
    }
}

// ---- Graph -------------------------------------------------------------------

/// A plan graph keyed by plan identifier.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlanGraph {
    pub plan_version: u32,
    pub plans: BTreeMap<PlanId, Plan>,
}

impl Default for PlanGraph {
    fn default() -> Self {
        Self::new()
    }
}

impl PlanGraph {
    pub fn new() -> Self {
        Self {
            plan_version: PLAN_VERSION,
            plans: BTreeMap::new(),
        }
    }

    pub fn insert(&mut self, id: impl Into<PlanId>, plan: Plan) {
        self.plans.insert(id.into(), plan);
    }

    pub fn plan(&self, id: &str) -> Option<&Plan> {
        self.plans.get(id)
    }

    pub fn from_plan(id: impl Into<PlanId>, plan: Plan) -> Result<Self, PlanError> {
        let mut graph = Self::new();
        graph.plans.insert(id.into(), plan);
        graph.validate()?;
        Ok(graph)
    }

    /// Parse the graph wire: `{ "plan_version": 1, "plans": { id: envelope } }`,
    /// or a bare `{ id: envelope }` table.
    pub fn from_json(input: &str) -> Result<Self, PlanError> {
        let value: serde_json::Value =
            serde_json::from_str(input).map_err(|error| PlanError::InvalidWire {
                plan_id: None,
                detail: error.to_string(),
            })?;
        Self::from_value(value)
    }

    pub fn from_json_bytes(bytes: &[u8]) -> Result<Self, PlanError> {
        let input = std::str::from_utf8(bytes).map_err(|error| PlanError::InvalidWire {
            plan_id: None,
            detail: error.to_string(),
        })?;
        Self::from_json(input)
    }

    pub fn from_value(value: serde_json::Value) -> Result<Self, PlanError> {
        let serde_json::Value::Object(map) = value else {
            return Err(PlanError::InvalidWire {
                plan_id: None,
                detail: "plan graph wire must be an object".into(),
            });
        };
        let graph_version = match map.get("plan_version") {
            Some(value) => value
                .as_u64()
                .and_then(|version| u32::try_from(version).ok())
                .ok_or_else(|| PlanError::InvalidWire {
                    plan_id: None,
                    detail: "plan_version must be an unsigned integer".into(),
                })?,
            None => PLAN_VERSION,
        };
        if graph_version != PLAN_VERSION {
            return Err(PlanError::UnsupportedVersion {
                plan_id: "<graph>".into(),
                found: graph_version,
                supported: PLAN_VERSION,
            });
        }
        let table = match map.get("plans") {
            Some(serde_json::Value::Object(plans)) => plans.clone(),
            Some(_) => {
                return Err(PlanError::InvalidWire {
                    plan_id: None,
                    detail: "plans must be an object keyed by plan id".into(),
                })
            }
            None => {
                let mut table = serde_json::Map::new();
                for (key, value) in map {
                    if key == "plan_version" {
                        continue;
                    }
                    table.insert(key, value);
                }
                table
            }
        };
        let mut plans = BTreeMap::new();
        for (id, value) in table {
            let plan: Plan =
                serde_json::from_value(value).map_err(|error| PlanError::InvalidWire {
                    plan_id: Some(id.clone()),
                    detail: error.to_string(),
                })?;
            plans.insert(id, plan);
        }
        let graph = PlanGraph {
            plan_version: graph_version,
            plans,
        };
        graph.validate()?;
        Ok(graph)
    }

    pub fn to_json(&self) -> Result<String, PlanError> {
        serde_json::to_string(self).map_err(|error| PlanError::InvalidWire {
            plan_id: None,
            detail: error.to_string(),
        })
    }

    pub fn to_value(&self) -> Result<serde_json::Value, PlanError> {
        serde_json::to_value(self).map_err(|error| PlanError::InvalidWire {
            plan_id: None,
            detail: error.to_string(),
        })
    }

    /// Structural validation: supported version, graph closure (every plan
    /// reference resolves; self-references are legal), and format/row match.
    pub fn validate(&self) -> Result<(), PlanError> {
        if self.plan_version != PLAN_VERSION {
            return Err(PlanError::UnsupportedVersion {
                plan_id: "<graph>".into(),
                found: self.plan_version,
                supported: PLAN_VERSION,
            });
        }
        for (id, plan) in &self.plans {
            if plan.plan_version != PLAN_VERSION {
                return Err(PlanError::UnsupportedVersion {
                    plan_id: id.clone(),
                    found: plan.plan_version,
                    supported: PLAN_VERSION,
                });
            }
            match plan.format {
                PlanFormat::Xml => {
                    if !matches!(plan.rows, PlanRows::Xml(_)) {
                        return Err(PlanError::InvalidWire {
                            plan_id: Some(id.clone()),
                            detail: "xml plan carries key-value rows".into(),
                        });
                    }
                }
                _ => {
                    if !matches!(plan.rows, PlanRows::Kv(_)) {
                        return Err(PlanError::InvalidWire {
                            plan_id: Some(id.clone()),
                            detail: "key-value plan carries xml rows".into(),
                        });
                    }
                }
            }
            for referenced in plan.referenced_plans() {
                if !self.plans.contains_key(&referenced) {
                    return Err(PlanError::MissingPlan {
                        plan_id: id.clone(),
                        referenced,
                    });
                }
            }
            // Child-map plans may omit the plan id (legacy attr_type); a
            // dangling explicit reference is still a graph-closure failure.
            if let Some(rows) = plan.kv_rows() {
                for row in rows {
                    if let KvRow::ChildMap {
                        plan: Some(plan_id),
                        ..
                    } = row
                    {
                        if !self.plans.contains_key(plan_id) {
                            return Err(PlanError::MissingPlan {
                                plan_id: id.clone(),
                                referenced: plan_id.clone(),
                            });
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// Collect every structural validation diagnostic in one pass, including
    /// the errors [`PlanGraph::validate`] reports and non-fatal warnings such
    /// as an empty model name or a plan with no rows.
    ///
    /// `validate()` keeps its first-error contract and error shapes; this
    /// method is the diagnostic companion for tooling and host bindings that
    /// want to report all graph problems together.
    pub fn diagnose(&self) -> Vec<PlanDiagnostic> {
        let mut diagnostics = Vec::new();
        if self.plan_version != PLAN_VERSION {
            diagnostics.push(PlanDiagnostic {
                severity: PlanDiagnosticSeverity::Error,
                code: "graph.unsupported_version",
                plan_id: None,
                row_index: None,
                detail: format!(
                    "graph plan_version {} is not supported (supported: {})",
                    self.plan_version, PLAN_VERSION
                ),
            });
        }
        for (id, plan) in &self.plans {
            if plan.plan_version != PLAN_VERSION {
                diagnostics.push(PlanDiagnostic {
                    severity: PlanDiagnosticSeverity::Error,
                    code: "plan.unsupported_version",
                    plan_id: Some(id.clone()),
                    row_index: None,
                    detail: format!(
                        "plan_version {} is not supported (supported: {})",
                        plan.plan_version, PLAN_VERSION
                    ),
                });
            }
            match plan.format {
                PlanFormat::Xml => {
                    if !matches!(plan.rows, PlanRows::Xml(_)) {
                        diagnostics.push(PlanDiagnostic {
                            severity: PlanDiagnosticSeverity::Error,
                            code: "plan.format_row_mismatch",
                            plan_id: Some(id.clone()),
                            row_index: None,
                            detail: "xml plan carries key-value rows".into(),
                        });
                    }
                }
                _ => {
                    if !matches!(plan.rows, PlanRows::Kv(_)) {
                        diagnostics.push(PlanDiagnostic {
                            severity: PlanDiagnosticSeverity::Error,
                            code: "plan.format_row_mismatch",
                            plan_id: Some(id.clone()),
                            row_index: None,
                            detail: "key-value plan carries xml rows".into(),
                        });
                    }
                }
            }
            if plan.model.is_empty() {
                diagnostics.push(PlanDiagnostic {
                    severity: PlanDiagnosticSeverity::Warning,
                    code: "plan.empty_model",
                    plan_id: Some(id.clone()),
                    row_index: None,
                    detail: "plan model name is empty".into(),
                });
            }
            match &plan.rows {
                PlanRows::Kv(rows) => {
                    if rows.is_empty() {
                        diagnostics.push(PlanDiagnostic {
                            severity: PlanDiagnosticSeverity::Warning,
                            code: "plan.empty_rows",
                            plan_id: Some(id.clone()),
                            row_index: None,
                            detail: "plan has no rows".into(),
                        });
                    }
                    for (index, row) in rows.iter().enumerate() {
                        match row {
                            KvRow::Model {
                                plan: referenced,
                                polymorphic_map,
                                ..
                            } => {
                                if !self.plans.contains_key(referenced) {
                                    diagnostics.push(PlanDiagnostic {
                                        severity: PlanDiagnosticSeverity::Error,
                                        code: "plan.missing_reference",
                                        plan_id: Some(id.clone()),
                                        row_index: Some(index),
                                        detail: format!(
                                            "model row references missing plan {referenced:?}"
                                        ),
                                    });
                                }
                                if let Some(map) = polymorphic_map {
                                    for (case, target) in &map.cases {
                                        if !self.plans.contains_key(target) {
                                            diagnostics.push(PlanDiagnostic {
                                                severity: PlanDiagnosticSeverity::Error,
                                                code: "plan.missing_reference",
                                                plan_id: Some(id.clone()),
                                                row_index: Some(index),
                                                detail: format!(
                                                    "polymorphic case {case:?} references missing plan {target:?}"
                                                ),
                                            });
                                        }
                                    }
                                    if let Some(fallthrough) = &map.fallthrough {
                                        if !self.plans.contains_key(fallthrough) {
                                            diagnostics.push(PlanDiagnostic {
                                                severity: PlanDiagnosticSeverity::Error,
                                                code: "plan.missing_reference",
                                                plan_id: Some(id.clone()),
                                                row_index: Some(index),
                                                detail: format!(
                                                    "polymorphic fallthrough references missing plan {fallthrough:?}"
                                                ),
                                            });
                                        }
                                    }
                                }
                            }
                            KvRow::ChildMap {
                                plan: Some(referenced),
                                ..
                            } => {
                                if !self.plans.contains_key(referenced) {
                                    diagnostics.push(PlanDiagnostic {
                                        severity: PlanDiagnosticSeverity::Error,
                                        code: "plan.missing_reference",
                                        plan_id: Some(id.clone()),
                                        row_index: Some(index),
                                        detail: format!(
                                            "child-map row references missing plan {referenced:?}"
                                        ),
                                    });
                                }
                            }
                            KvRow::Scalar { .. }
                            | KvRow::ChildMap { plan: None, .. }
                            | KvRow::Unmapped { .. } => {}
                        }
                    }
                }
                PlanRows::Xml(rows) => {
                    if rows.is_empty() {
                        diagnostics.push(PlanDiagnostic {
                            severity: PlanDiagnosticSeverity::Warning,
                            code: "plan.empty_rows",
                            plan_id: Some(id.clone()),
                            row_index: None,
                            detail: "plan has no rows".into(),
                        });
                    }
                    for (index, row) in rows.iter().enumerate() {
                        if let Some(referenced) = &row.plan {
                            if !self.plans.contains_key(referenced) {
                                diagnostics.push(PlanDiagnostic {
                                    severity: PlanDiagnosticSeverity::Error,
                                    code: "plan.missing_reference",
                                    plan_id: Some(id.clone()),
                                    row_index: Some(index),
                                    detail: format!(
                                        "xml row references missing plan {referenced:?}"
                                    ),
                                });
                            }
                        }
                    }
                }
            }
        }
        diagnostics
    }

    /// First key-value refusal under the supplied bindings, if any.
    pub fn gate(&self, type_bindings: &TypeBindings) -> Result<(), PlanError> {
        for (id, plan) in &self.plans {
            if let Some(refusal) = plan.refusals(type_bindings).into_iter().next() {
                let _ = id;
                return Err(PlanError::Refused(refusal));
            }
        }
        Ok(())
    }

    /// All key-value refusals under the supplied bindings.
    pub fn refusals(&self, type_bindings: &TypeBindings) -> Vec<Refusal> {
        let mut all = Vec::new();
        for plan in self.plans.values() {
            all.extend(plan.refusals(type_bindings));
        }
        all
    }

    /// Gate for a runtime value-map override request. The engine refuses so
    /// the host keeps the interpretive walk for that node.
    pub fn gate_runtime_overrides(
        &self,
        type_bindings: &TypeBindings,
        runtime_value_map_override: bool,
    ) -> Result<(), PlanError> {
        if runtime_value_map_override {
            let plan = self
                .plans
                .keys()
                .next()
                .cloned()
                .unwrap_or_else(|| "<graph>".into());
            return Err(PlanError::Refused(Refusal::RuntimeValueMapOverride {
                plan,
                attribute: None,
                clause: RefusalClause::KvRuntimeValueMapOverride,
            }));
        }
        self.gate(type_bindings)
    }

    /// Refusals for every XML plan in the graph at serialization time.
    pub fn xml_serialization_refusals(&self) -> Vec<Refusal> {
        let mut all = Vec::new();
        for plan in self.plans.values() {
            all.extend(plan.xml_serialization_refusals());
        }
        all
    }

    /// Refusals for every XML plan in the graph at hydration time.
    pub fn xml_hydration_refusals(&self, type_bindings: &TypeBindings) -> Vec<Refusal> {
        let mut all = Vec::new();
        for plan in self.plans.values() {
            all.extend(plan.xml_hydration_refusals(type_bindings));
        }
        all
    }
}

impl std::str::FromStr for PlanGraph {
    type Err = PlanError;

    fn from_str(input: &str) -> Result<Self, Self::Err> {
        Self::from_json(input)
    }
}

impl Serialize for PlanGraph {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut map = serializer.serialize_map(Some(2))?;
        map.serialize_entry("plan_version", &self.plan_version)?;
        map.serialize_entry("plans", &self.plans)?;
        map.end()
    }
}

impl<'de> Deserialize<'de> for PlanGraph {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = serde_json::Value::deserialize(deserializer)?;
        PlanGraph::from_value(value).map_err(serde::de::Error::custom)
    }
}

// ---- Errors and refusals -----------------------------------------------------

/// Stable, named refusal clause identifiers. Each unsupported XML or
/// key-value shape refuses with one of these clauses so hosts, tests and
/// capability probes share a single vocabulary.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RefusalClause {
    // XML shapes
    XmlSpellingRow,
    XmlCollectionCbRow,
    XmlChildDeferredRow,
    XmlCustomMethodRow,
    XmlPolymorphicRow,
    XmlWildcardAnyRow,
    XmlInstanceDependentSpelling,
    XmlOrderedWithoutElementOrder,
    XmlOrderedDeferredWithoutElementOrder,
    XmlRowNotSerializable,
    XmlAttributeRowKind,
    XmlAttributeRowMisplaced,
    XmlUnboundCustomType,
    XmlUnsupportedRow,
    // Key-value shapes
    KvCustomMethod,
    KvRuntimeValueMapOverride,
    KvUnboundCustomType,
    KvValueMapUnsupported,
    KvValueMapNonScalar,
    KvChildMapSingular,
    KvChildMapMissingPlan,
    KvRenderNilAsNil,
    KvRenderEmptyAsNil,
    KvNullDefault,
    KvUnsupportedShape,
    // Generic fallback
    UnsupportedShape,
}

impl RefusalClause {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::XmlSpellingRow => "xml.spelling_row",
            Self::XmlCollectionCbRow => "xml.collection_cb_row",
            Self::XmlChildDeferredRow => "xml.child_deferred_row",
            Self::XmlCustomMethodRow => "xml.custom_method_row",
            Self::XmlPolymorphicRow => "xml.polymorphic_row",
            Self::XmlWildcardAnyRow => "xml.wildcard_any_row",
            Self::XmlInstanceDependentSpelling => "xml.instance_dependent_spelling",
            Self::XmlOrderedWithoutElementOrder => "xml.ordered_without_element_order",
            Self::XmlOrderedDeferredWithoutElementOrder => {
                "xml.ordered_deferred_without_element_order"
            }
            Self::XmlRowNotSerializable => "xml.row_not_serializable",
            Self::XmlAttributeRowKind => "xml.attribute_row_kind",
            Self::XmlAttributeRowMisplaced => "xml.attribute_row_misplaced",
            Self::XmlUnboundCustomType => "xml.unbound_custom_type",
            Self::XmlUnsupportedRow => "xml.unsupported_row",
            Self::KvCustomMethod => "kv.custom_method",
            Self::KvRuntimeValueMapOverride => "kv.runtime_value_map_override",
            Self::KvUnboundCustomType => "kv.unbound_custom_type",
            Self::KvValueMapUnsupported => "kv.value_map_unsupported",
            Self::KvValueMapNonScalar => "kv.value_map_non_scalar",
            Self::KvChildMapSingular => "kv.child_map_singular",
            Self::KvChildMapMissingPlan => "kv.child_map_missing_plan",
            Self::KvRenderNilAsNil => "kv.render_nil_as_nil",
            Self::KvRenderEmptyAsNil => "kv.render_empty_as_nil",
            Self::KvNullDefault => "kv.null_default",
            Self::KvUnsupportedShape => "kv.unsupported_shape",
            Self::UnsupportedShape => "plan.unsupported_shape",
        }
    }

    /// Parse a clause identifier back to its enum variant.
    pub fn named(name: &str) -> Option<Self> {
        match name {
            "xml.spelling_row" => Some(Self::XmlSpellingRow),
            "xml.collection_cb_row" => Some(Self::XmlCollectionCbRow),
            "xml.child_deferred_row" => Some(Self::XmlChildDeferredRow),
            "xml.custom_method_row" => Some(Self::XmlCustomMethodRow),
            "xml.polymorphic_row" => Some(Self::XmlPolymorphicRow),
            "xml.wildcard_any_row" => Some(Self::XmlWildcardAnyRow),
            "xml.instance_dependent_spelling" => Some(Self::XmlInstanceDependentSpelling),
            "xml.ordered_without_element_order" => Some(Self::XmlOrderedWithoutElementOrder),
            "xml.ordered_deferred_without_element_order" => {
                Some(Self::XmlOrderedDeferredWithoutElementOrder)
            }
            "xml.row_not_serializable" => Some(Self::XmlRowNotSerializable),
            "xml.attribute_row_kind" => Some(Self::XmlAttributeRowKind),
            "xml.attribute_row_misplaced" => Some(Self::XmlAttributeRowMisplaced),
            "xml.unbound_custom_type" => Some(Self::XmlUnboundCustomType),
            "xml.unsupported_row" => Some(Self::XmlUnsupportedRow),
            "kv.custom_method" => Some(Self::KvCustomMethod),
            "kv.runtime_value_map_override" => Some(Self::KvRuntimeValueMapOverride),
            "kv.unbound_custom_type" => Some(Self::KvUnboundCustomType),
            "kv.value_map_unsupported" => Some(Self::KvValueMapUnsupported),
            "kv.value_map_non_scalar" => Some(Self::KvValueMapNonScalar),
            "kv.child_map_singular" => Some(Self::KvChildMapSingular),
            "kv.child_map_missing_plan" => Some(Self::KvChildMapMissingPlan),
            "kv.render_nil_as_nil" => Some(Self::KvRenderNilAsNil),
            "kv.render_empty_as_nil" => Some(Self::KvRenderEmptyAsNil),
            "kv.null_default" => Some(Self::KvNullDefault),
            "kv.unsupported_shape" => Some(Self::KvUnsupportedShape),
            "plan.unsupported_shape" => Some(Self::UnsupportedShape),
            _ => None,
        }
    }

    /// The named clause for an XML row kind that cannot execute natively.
    pub fn for_xml_row_kind(kind: XmlRowKind) -> Option<Self> {
        match kind {
            XmlRowKind::Spelling => Some(Self::XmlSpellingRow),
            XmlRowKind::CollectionCb => Some(Self::XmlCollectionCbRow),
            XmlRowKind::ChildDeferred => Some(Self::XmlChildDeferredRow),
            XmlRowKind::CustomMethod => Some(Self::XmlCustomMethodRow),
            XmlRowKind::Polymorphic => Some(Self::XmlPolymorphicRow),
            XmlRowKind::WildcardAny => Some(Self::XmlWildcardAnyRow),
            _ => None,
        }
    }
}

impl fmt::Display for RefusalClause {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl Serialize for RefusalClause {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for RefusalClause {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        Self::named(&text)
            .ok_or_else(|| serde::de::Error::custom(format!("unknown refusal clause: {text}")))
    }
}

/// A refusal gate outcome: the host keeps the interpretive Ruby path for that
/// model; the engine never guesses a cast or absent outcome.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Refusal {
    CustomMethod {
        plan: String,
        attribute: String,
        hook: String,
        /// The hook's direction for key-value rows (`Some`), absent for XML
        /// rows where the hook body is always host-refused.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        direction: Option<HostDirection>,
        clause: RefusalClause,
    },
    CustomTypeWithoutBinding {
        plan: String,
        attribute: String,
        type_id: String,
        clause: RefusalClause,
    },
    RuntimeValueMapOverride {
        plan: String,
        attribute: Option<String>,
        clause: RefusalClause,
    },
    UnsupportedShape {
        plan: String,
        detail: String,
        clause: RefusalClause,
    },
    XmlRowNotSerializable {
        plan: String,
        row_kind: XmlRowKind,
        clause: RefusalClause,
    },
}

impl Refusal {
    /// The stable named clause for this refusal, when one applies.
    pub fn refusal_clause(&self) -> Option<&'static crate::capability::RefusalClause> {
        match self {
            Self::CustomMethod { .. } => Some(&crate::capability::MODEL_CUSTOM_METHOD),
            Self::RuntimeValueMapOverride { .. } => Some(&crate::capability::MODEL_VALUE_MAP),
            Self::CustomTypeWithoutBinding { .. }
            | Self::UnsupportedShape { .. }
            | Self::XmlRowNotSerializable { .. } => None,
        }
    }

    /// The stable named clause for this refusal.
    pub fn clause(&self) -> RefusalClause {
        match self {
            Self::CustomMethod { clause, .. }
            | Self::CustomTypeWithoutBinding { clause, .. }
            | Self::RuntimeValueMapOverride { clause, .. }
            | Self::UnsupportedShape { clause, .. }
            | Self::XmlRowNotSerializable { clause, .. } => *clause,
        }
    }

    /// The stable clause identifier string (for example `xml.spelling_row`).
    pub fn clause_id(&self) -> &'static str {
        self.clause().as_str()
    }
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::CustomMethod {
                plan,
                attribute,
                hook,
                ..
            } => write!(
                f,
                "plan {plan} attribute {attribute}: custom method hook {hook} is refused"
            ),
            Self::CustomTypeWithoutBinding {
                plan,
                attribute,
                type_id,
                ..
            } => write!(
                f,
                "plan {plan} attribute {attribute}: custom value type {type_id} has no type binding"
            ),
            Self::RuntimeValueMapOverride {
                plan, attribute, ..
            } => {
                write!(
                    f,
                    "plan {plan}: runtime value_map override{} is refused",
                    attribute
                        .as_ref()
                        .map(|attribute| format!(" on {attribute}"))
                        .unwrap_or_default()
                )
            }
            Self::UnsupportedShape { plan, detail, .. } => {
                write!(f, "plan {plan}: unsupported shape: {detail}")
            }
            Self::XmlRowNotSerializable { plan, row_kind, .. } => write!(
                f,
                "plan {plan}: xml row kind {} is not serialize-shaped",
                row_kind.wire_name()
            ),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlanError {
    UnsupportedVersion {
        plan_id: String,
        found: u32,
        supported: u32,
    },
    /// A compact/binary plan wire envelope carries a wire_version this crate
    /// does not implement.
    UnsupportedWireVersion {
        found: u32,
        supported: u32,
    },
    MissingPlan {
        plan_id: String,
        referenced: String,
    },
    InvalidWire {
        plan_id: Option<PlanId>,
        detail: String,
    },
    Refused(Refusal),
    SessionAborted {
        detail: String,
    },
    /// A precompiled plan blob could not be read from or written to disk.
    Io {
        path: Option<String>,
        detail: String,
    },
}

impl PlanError {
    /// The stable named clause carried by a refused plan error, if any.
    pub fn refusal_clause(&self) -> Option<&'static crate::capability::RefusalClause> {
        match self {
            Self::Refused(refusal) => refusal.refusal_clause(),
            _ => None,
        }
    }
}

impl fmt::Display for PlanError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedVersion {
                plan_id,
                found,
                supported,
            } => write!(
                f,
                "plan {plan_id}: unsupported plan_version {found} (supported: {supported})"
            ),
            Self::UnsupportedWireVersion { found, supported } => write!(
                f,
                "unsupported plan wire version {found} (supported: {supported})"
            ),
            Self::MissingPlan {
                plan_id,
                referenced,
            } => write!(
                f,
                "plan {plan_id}: referenced plan {referenced} is not in the graph"
            ),
            Self::InvalidWire { plan_id, detail } => match plan_id {
                Some(plan_id) => write!(f, "plan {plan_id}: invalid wire: {detail}"),
                None => write!(f, "invalid plan wire: {detail}"),
            },
            Self::Refused(refusal) => write!(f, "refused: {refusal}"),
            Self::SessionAborted { detail } => {
                write!(f, "compile session aborted; nothing committed: {detail}")
            }
            Self::Io { path, detail } => match path {
                Some(path) => write!(f, "plan blob I/O error at {path}: {detail}"),
                None => write!(f, "plan blob I/O error: {detail}"),
            },
        }
    }
}

impl std::error::Error for PlanError {}

impl From<Refusal> for PlanError {
    fn from(refusal: Refusal) -> Self {
        Self::Refused(refusal)
    }
}

/// Severity of a [`PlanDiagnostic`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PlanDiagnosticSeverity {
    Error,
    Warning,
}

impl PlanDiagnosticSeverity {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Error => "error",
            Self::Warning => "warning",
        }
    }
}

impl fmt::Display for PlanDiagnosticSeverity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One structured diagnostic from [`PlanGraph::diagnose`]: a stable code, the
/// plan (and row, when applicable) it belongs to, and a human-readable detail.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlanDiagnostic {
    pub severity: PlanDiagnosticSeverity,
    pub code: &'static str,
    pub plan_id: Option<PlanId>,
    pub row_index: Option<usize>,
    pub detail: String,
}

impl fmt::Display for PlanDiagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}", self.severity, self.code)?;
        if let Some(plan_id) = &self.plan_id {
            write!(f, " plan {plan_id}")?;
        }
        if let Some(index) = self.row_index {
            write!(f, " row {index}")?;
        }
        write!(f, ": {}", self.detail)
    }
}

// ---- Compile session ---------------------------------------------------------

/// A compile session that stages plans and commits them atomically.
///
/// Recursion is resolved through the identifier: while a plan is being built,
/// a nested request for the same id returns the id immediately (the cycle
/// point). If any build in the session fails, the session is poisoned and
/// `commit` returns an error without publishing anything, so a completed inner
/// plan can never reference rows from a failed outer build.
#[derive(Clone, Debug, Default)]
pub struct CompileSession {
    staged: BTreeMap<PlanId, Plan>,
    building: BTreeSet<PlanId>,
    failed: Option<String>,
}

impl CompileSession {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_building(&self, id: &str) -> bool {
        self.building.contains(id)
    }

    pub fn staged_len(&self) -> usize {
        self.staged.len()
    }

    pub fn staged_contains(&self, id: &str) -> bool {
        self.staged.contains_key(id)
    }

    /// Build and stage one plan. Calling `build` with an id already staged or
    /// currently under construction returns the id without invoking `builder`
    /// — the self-referential/mutually recursive edge.
    pub fn build<F>(&mut self, id: impl Into<PlanId>, builder: F) -> Result<PlanId, PlanError>
    where
        F: FnOnce(&mut CompileSession) -> Result<Plan, PlanError>,
    {
        let id = id.into();
        if let Some(detail) = &self.failed {
            return Err(PlanError::SessionAborted {
                detail: detail.clone(),
            });
        }
        if self.staged.contains_key(&id) || self.building.contains(&id) {
            return Ok(id);
        }
        self.building.insert(id.clone());
        let result = builder(self);
        self.building.remove(&id);
        match result {
            Ok(plan) => {
                if let Some(detail) = &self.failed {
                    return Err(PlanError::SessionAborted {
                        detail: detail.clone(),
                    });
                }
                self.staged.insert(id.clone(), plan);
                Ok(id)
            }
            Err(error) => {
                self.failed = Some(error.to_string());
                self.staged.clear();
                Err(error)
            }
        }
    }

    /// Discard all staged plans and poison the session.
    pub fn abort(&mut self) {
        self.failed = Some("compile session aborted".into());
        self.staged.clear();
    }

    /// Atomically publish all staged plans as a validated `PlanGraph`.
    pub fn commit(self) -> Result<PlanGraph, PlanError> {
        if let Some(detail) = self.failed {
            return Err(PlanError::SessionAborted { detail });
        }
        let graph = PlanGraph {
            plan_version: PLAN_VERSION,
            plans: self.staged,
        };
        graph.validate()?;
        Ok(graph)
    }
}

/// Compatibility alias for callers that name the graph a table.
pub type PlanGraphTable = BTreeMap<PlanId, Plan>;

/// Convenience helper: number of refusals in a graph.
pub fn refusal_count(graph: &PlanGraph, type_bindings: &TypeBindings) -> usize {
    graph.refusals(type_bindings).len()
}

/// Helpers used by the generated-type bridge: a `ContractResult` adapter.
pub fn bindings_from_contracts(bindings: &TypeBindings) -> &TypeBindings {
    bindings
}

/// Keep the `ContractResult` alias referenced by doc links without pulling
/// contract error wrapping into the plan API.
pub type PlanContractResult<T> = ContractResult<T>;
