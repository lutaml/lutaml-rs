//! XML compiled-row vocabulary from the plan schema specification.
//!
//! The executor in this card implements the key-value lanes; the XML row
//! vocabulary is parsed, typed, classified, and gated so host bindings and a
//! later XML executor consume one vocabulary.

use super::{PlanId, ScalarType};
use crate::contracts::{CustomSerialization, Discriminator, UnmatchedPolicy};
use serde::{Deserialize, Deserializer, Serialize};
/// The compiled row kind emitted by the XML plan compiler.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum XmlRowKind {
    Scalar,
    CollectionNative,
    CollectionCb,
    Spelling,
    Nested,
    OrderedDeferred,
    ChildDeferred,
    CustomMethod,
    Polymorphic,
    Raw,
    Content,
    ContentDeferred,
    WildcardAny,
    /// An XML attribute row (extension; the equivalent wire marker is
    /// `attribute_row: true` on a scalar row).
    Attribute,
}

/// The engine-facing row kind a compiled row maps to through its capture
/// shape, not one-to-one (see the spec table).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum XmlEngineRowKind {
    Scalar,
    Collection,
    Callback,
    Nested,
    Content,
    Raw,
    Wildcard,
}

impl XmlRowKind {
    pub const fn wire_name(self) -> &'static str {
        match self {
            Self::Scalar => "scalar",
            Self::CollectionNative => "collection_native",
            Self::CollectionCb => "collection_cb",
            Self::Spelling => "spelling",
            Self::Nested => "nested",
            Self::OrderedDeferred => "ordered_deferred",
            Self::ChildDeferred => "child_deferred",
            Self::CustomMethod => "custom_method",
            Self::Polymorphic => "polymorphic",
            Self::Raw => "raw",
            Self::Content => "content",
            Self::ContentDeferred => "content_deferred",
            Self::WildcardAny => "wildcard_any",
            Self::Attribute => "attribute",
        }
    }

    pub const fn engine_kind(self) -> XmlEngineRowKind {
        match self {
            Self::Scalar => XmlEngineRowKind::Scalar,
            Self::CollectionNative => XmlEngineRowKind::Collection,
            Self::CollectionCb | Self::Spelling => XmlEngineRowKind::Callback,
            Self::Nested => XmlEngineRowKind::Nested,
            Self::OrderedDeferred
            | Self::ChildDeferred
            | Self::CustomMethod
            | Self::Polymorphic
            | Self::Raw => XmlEngineRowKind::Raw,
            Self::Content | Self::ContentDeferred => XmlEngineRowKind::Content,
            Self::WildcardAny => XmlEngineRowKind::Wildcard,
            Self::Attribute => XmlEngineRowKind::Scalar,
        }
    }

    /// `PlanSerializer::SERIALIZABLE_KINDS`.
    pub const fn is_serializable(self) -> bool {
        matches!(
            self,
            Self::Scalar
                | Self::CollectionNative
                | Self::CollectionCb
                | Self::Spelling
                | Self::Nested
                | Self::OrderedDeferred
                | Self::Raw
                | Self::Content
                | Self::ContentDeferred
                | Self::Attribute
        )
    }

    /// `PlanSerializer::CONTENT_KINDS`.
    pub const fn is_content(self) -> bool {
        matches!(self, Self::Content | Self::ContentDeferred)
    }

    /// `PlanSerializer::PLACEHOLDER_KINDS`.
    pub const fn is_placeholder(self) -> bool {
        matches!(
            self,
            Self::Scalar
                | Self::CollectionNative
                | Self::CollectionCb
                | Self::Nested
                | Self::OrderedDeferred
        )
    }

    /// `NativeEmission::TEXT_ROW_KINDS`.
    pub const fn is_text(self) -> bool {
        matches!(
            self,
            Self::Scalar | Self::CollectionNative | Self::CollectionCb | Self::Attribute
        )
    }

    /// `NativeEmission::NESTED_ROW_KINDS` / `CHILD_ROW_KINDS`.
    pub const fn is_nested(self) -> bool {
        matches!(self, Self::Nested | Self::OrderedDeferred)
    }

    /// `PER_NODE_ROW_KINDS`.
    pub const fn is_per_node(self) -> bool {
        matches!(
            self,
            Self::Nested | Self::OrderedDeferred | Self::ChildDeferred
        )
    }

    /// `BUCKET_ROW_KINDS`.
    pub const fn is_bucket(self) -> bool {
        matches!(
            self,
            Self::Nested
                | Self::OrderedDeferred
                | Self::ChildDeferred
                | Self::CustomMethod
                | Self::Polymorphic
        )
    }

    /// `MERGEABLE_COLLECTION_ROW_KINDS` (including the legacy `collection`
    /// spelling named in the constant table).
    pub const fn is_mergeable_collection(self) -> bool {
        matches!(
            self,
            Self::Scalar | Self::CollectionNative | Self::CollectionCb
        )
    }

    /// `PlanCompiler::ROW_KINDS_NS_UNQUALIFIED`, expressed through engine
    /// row kinds: name-matched element rows that take the unqualified form on
    /// a namespace-less model.
    pub const fn is_unqualified_name_row(self) -> bool {
        matches!(
            self,
            Self::Scalar
                | Self::CollectionNative
                | Self::Spelling
                | Self::Nested
                | Self::CollectionCb
        )
    }
}

pub const SERIALIZABLE_KINDS: &[XmlRowKind] = &[
    XmlRowKind::Scalar,
    XmlRowKind::CollectionNative,
    XmlRowKind::CollectionCb,
    XmlRowKind::Spelling,
    XmlRowKind::Nested,
    XmlRowKind::OrderedDeferred,
    XmlRowKind::Raw,
    XmlRowKind::Content,
    XmlRowKind::ContentDeferred,
    XmlRowKind::Attribute,
];

pub const CONTENT_KINDS: &[XmlRowKind] = &[XmlRowKind::Content, XmlRowKind::ContentDeferred];

/// `PlanHydrator::CHILD_ROW_KINDS` — rows whose child type and plan resolve
/// once per plan.
pub const CHILD_ROW_KINDS: &[XmlRowKind] = &[XmlRowKind::Nested, XmlRowKind::OrderedDeferred];

/// `PlanCompiler::PER_NODE_ROW_KINDS` — kinds that may claim a contested
/// element name.
pub const PER_NODE_ROW_KINDS: &[XmlRowKind] = &[
    XmlRowKind::Nested,
    XmlRowKind::OrderedDeferred,
    XmlRowKind::ChildDeferred,
];

/// `PlanCompiler::BUCKET_ROW_KINDS` — rows that read per-name source-node
/// buckets.
pub const BUCKET_ROW_KINDS: &[XmlRowKind] = &[
    XmlRowKind::Nested,
    XmlRowKind::OrderedDeferred,
    XmlRowKind::ChildDeferred,
    XmlRowKind::CustomMethod,
    XmlRowKind::Polymorphic,
];

/// `PlanCompiler::MERGEABLE_COLLECTION_ROW_KINDS` — rows a collection
/// attribute shared by several rules may merge across.
pub const MERGEABLE_COLLECTION_ROW_KINDS: &[XmlRowKind] = &[
    XmlRowKind::Scalar,
    XmlRowKind::CollectionNative,
    XmlRowKind::CollectionCb,
];

/// `PlanSerializer::PLACEHOLDER_KINDS` — rows whose nil or empty value may
/// still render one element.
pub const PLACEHOLDER_KINDS: &[XmlRowKind] = &[
    XmlRowKind::Scalar,
    XmlRowKind::CollectionNative,
    XmlRowKind::CollectionCb,
    XmlRowKind::Nested,
    XmlRowKind::OrderedDeferred,
];

/// `NativeEmission::TEXT_ROW_KINDS` — rows whose text a type's own `to_xml`
/// hook may spell.
pub const TEXT_ROW_KINDS: &[XmlRowKind] = &[
    XmlRowKind::Scalar,
    XmlRowKind::CollectionNative,
    XmlRowKind::CollectionCb,
    XmlRowKind::Attribute,
];

/// `NativeEmission::NESTED_ROW_KINDS` — rows whose values the subtree gate
/// walks.
pub const NESTED_ROW_KINDS: &[XmlRowKind] = &[XmlRowKind::Nested, XmlRowKind::OrderedDeferred];

/// `NativeEmission::EMITTABLE_KINDS` — every kind the plan serializer may
/// emit.
pub const EMITTABLE_KINDS: &[XmlRowKind] = SERIALIZABLE_KINDS;

/// `NativeEmission::ORDERED_ROW_KINDS` — the ordered/deferred kinds.
pub const ORDERED_ROW_KINDS: &[XmlRowKind] = &[XmlRowKind::OrderedDeferred];

/// A row's namespace matching form. Absence of a form means the lenient
/// local-name match; the explicit forms follow the descriptor's
/// `PLAN_NS_*` vocabulary plus the blank/unqualified namespaced spellings.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum XmlNamespaceForm {
    /// No namespace (`xmlns=""` / unprefixed no-URI binding).
    None,
    /// Unprefixed spelling binding regardless of the effective URI.
    Unqualified,
    /// Any namespace.
    Any,
    /// A no-namespace element that opts out of an in-scope default xmlns.
    Blank,
    /// Inherit the enclosing element's namespace.
    Inherit,
    /// Exact namespace URI, with an optional intended wire prefix.
    Exact { uri: String, prefix: Option<String> },
}

impl XmlNamespaceForm {
    pub fn exact(uri: impl Into<String>, prefix: Option<String>) -> Self {
        Self::Exact {
            uri: uri.into(),
            prefix,
        }
    }

    pub fn uri(&self) -> Option<&str> {
        match self {
            Self::Exact { uri, .. } => Some(uri.as_str()),
            _ => None,
        }
    }

    pub fn prefix(&self) -> Option<&str> {
        match self {
            Self::Exact { prefix, .. } => prefix.as_deref(),
            _ => None,
        }
    }
}

impl Serialize for XmlNamespaceForm {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        match self {
            Self::None => serializer.serialize_str("none"),
            Self::Unqualified => serializer.serialize_str("unqualified"),
            Self::Any => serializer.serialize_str("any"),
            Self::Blank => serializer.serialize_str("blank"),
            Self::Inherit => serializer.serialize_str("inherit"),
            Self::Exact { uri, prefix } => {
                let mut map =
                    serializer.serialize_map(Some(if prefix.is_some() { 3 } else { 2 }))?;
                map.serialize_entry("mode", "exact")?;
                map.serialize_entry("uri", uri)?;
                if let Some(prefix) = prefix {
                    map.serialize_entry("prefix", prefix)?;
                }
                map.end()
            }
        }
    }
}

impl<'de> Deserialize<'de> for XmlNamespaceForm {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Wire {
            Text(String),
            Map(serde_json::Map<String, serde_json::Value>),
        }
        let named = |name: &str| -> Result<XmlNamespaceForm, D::Error> {
            match name {
                "none" | "no_namespace" => Ok(XmlNamespaceForm::None),
                "unqualified" => Ok(XmlNamespaceForm::Unqualified),
                "any" | "any_namespace" => Ok(XmlNamespaceForm::Any),
                "blank" => Ok(XmlNamespaceForm::Blank),
                "inherit" => Ok(XmlNamespaceForm::Inherit),
                other => Err(serde::de::Error::custom(format!(
                    "unknown xml namespace form: {other}"
                ))),
            }
        };
        match Wire::deserialize(deserializer)? {
            Wire::Text(text) => named(&text),
            Wire::Map(map) => {
                if let Some(mode) = map.get("mode").and_then(serde_json::Value::as_str) {
                    if mode != "exact" {
                        return named(mode);
                    }
                    let uri = map
                        .get("uri")
                        .or_else(|| map.get("exact"))
                        .and_then(serde_json::Value::as_str)
                        .ok_or_else(|| serde::de::Error::missing_field("uri"))?;
                    let prefix = map
                        .get("prefix")
                        .and_then(serde_json::Value::as_str)
                        .map(str::to_owned);
                    return Ok(XmlNamespaceForm::Exact {
                        uri: uri.to_owned(),
                        prefix,
                    });
                }
                if let Some(exact) = map.get("exact") {
                    let uri = exact.as_str().ok_or_else(|| {
                        serde::de::Error::custom("exact namespace must be a URI string")
                    })?;
                    let prefix = map
                        .get("prefix")
                        .and_then(serde_json::Value::as_str)
                        .map(str::to_owned);
                    return Ok(XmlNamespaceForm::Exact {
                        uri: uri.to_owned(),
                        prefix,
                    });
                }
                if let Some(uri) = map.get("uri").and_then(serde_json::Value::as_str) {
                    let prefix = map
                        .get("prefix")
                        .and_then(serde_json::Value::as_str)
                        .map(str::to_owned);
                    return Ok(XmlNamespaceForm::Exact {
                        uri: uri.to_owned(),
                        prefix,
                    });
                }
                Err(serde::de::Error::custom(
                    "xml namespace form object requires mode or exact/uri",
                ))
            }
        }
    }
}

/// One XML compiled row: `[rule, attribute, kind, spelling, delegate, type]`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct XmlRow {
    pub kind: XmlRowKind,
    #[serde(default, alias = "to")]
    pub attribute: Option<String>,
    #[serde(
        default,
        alias = "name",
        alias = "wire",
        alias = "spellings",
        deserialize_with = "deserialize_string_list",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub spelling: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delegate: Option<String>,
    #[serde(
        rename = "type",
        default,
        alias = "portable_type",
        alias = "type_id",
        skip_serializing_if = "Option::is_none"
    )]
    pub value_type: Option<ScalarType>,
    #[serde(
        default,
        alias = "plan_id",
        alias = "child_plan",
        skip_serializing_if = "Option::is_none"
    )]
    pub plan: Option<PlanId>,
    /// Instance-dependent namespaced spellings refuse to the Ruby path.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub instance_dependent: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom: Option<CustomSerialization>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cdata: Option<bool>,
    /// Namespace matching form for the row's element/attribute name.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        alias = "namespace_form"
    )]
    pub ns: Option<XmlNamespaceForm>,
    /// A nested row whose attribute is a collection (the XML compiler's
    /// nested element rows carry no collection kind).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub collection: bool,
    /// Attribute-row marker for plans that spell attribute rows as scalar.
    #[serde(
        default,
        skip_serializing_if = "std::ops::Not::not",
        alias = "is_attribute"
    )]
    pub attribute_row: bool,
    /// Rule-level polymorphic discriminator (`attribute` selected on the
    /// instance and the wire tag => child plan case map). Only populated on
    /// `Polymorphic` rows compiled from a rule `discriminator`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discriminator: Option<Box<Discriminator>>,
    /// Discriminator pairs of a `when_attribute` partition row (wire sibling
    /// attribute name => expected value). Absent on ordinary rows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[allow(clippy::box_collection)] // null-pointer storage keeps ordinary rows small
    pub when_attribute: Option<Box<std::collections::BTreeMap<String, String>>>,
    /// Policy for occurrences of the shared element name that no partition
    /// row claims; absent is Ruby's `:drop`.
    #[serde(default, skip_serializing_if = "UnmatchedPolicy::is_drop")]
    pub unmatched: UnmatchedPolicy,
}

impl Default for XmlRow {
    fn default() -> Self {
        Self {
            kind: XmlRowKind::Scalar,
            attribute: None,
            spelling: Vec::new(),
            delegate: None,
            value_type: None,
            plan: None,
            instance_dependent: false,
            custom: None,
            cdata: None,
            ns: None,
            collection: false,
            attribute_row: false,
            discriminator: None,
            when_attribute: None,
            unmatched: UnmatchedPolicy::Drop,
        }
    }
}

impl XmlRow {
    pub fn kind(&self) -> XmlRowKind {
        self.kind
    }

    /// The row's `when_attribute` discriminator pairs (empty for an ordinary
    /// rule).
    pub fn when_attribute(&self) -> &std::collections::BTreeMap<String, String> {
        self.when_attribute
            .as_deref()
            .unwrap_or(&super::EMPTY_WHEN_ATTRIBUTE)
    }

    /// The row belongs to a `when_attribute` partition (it declares at least
    /// one discriminator pair).
    pub fn is_partition(&self) -> bool {
        !self.when_attribute().is_empty()
    }

    /// Whether a child element carrying `attributes` satisfies every declared
    /// discriminator pair. A missing attribute never matches.
    pub fn matches_when_attribute(&self, attribute: impl Fn(&str) -> Option<String>) -> bool {
        self.when_attribute()
            .iter()
            .all(|(name, expected)| attribute(name).is_some_and(|value| value == *expected))
    }

    pub fn has_custom_hook(&self) -> bool {
        self.custom
            .as_ref()
            .is_some_and(|custom| custom.from.is_some() || custom.to.is_some())
    }

    pub fn is_deferred(&self) -> bool {
        matches!(self.kind, XmlRowKind::Raw | XmlRowKind::OrderedDeferred)
    }

    /// Whether the row binds an XML attribute rather than a child element.
    pub fn is_attribute(&self) -> bool {
        self.kind == XmlRowKind::Attribute || self.attribute_row
    }

    /// Candidate wire spellings for the row, falling back to the target
    /// attribute name when the compiled row carries no spelling.
    pub fn names(&self) -> Vec<String> {
        if !self.spelling.is_empty() {
            return self.spelling.clone();
        }
        self.attribute.iter().cloned().collect()
    }
}

fn deserialize_string_list<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<String>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum OneOrMany {
        One(String),
        Many(Vec<String>),
    }
    let value = Option::<OneOrMany>::deserialize(deserializer)?;
    Ok(match value {
        None => Vec::new(),
        Some(OneOrMany::One(name)) => vec![name],
        Some(OneOrMany::Many(names)) => names,
    })
}
