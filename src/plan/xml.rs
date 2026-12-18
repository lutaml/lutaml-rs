//! XML compiled-row vocabulary from the plan schema specification.
//!
//! The executor in this card implements the key-value lanes; the XML row
//! vocabulary is parsed, typed, classified, and gated so host bindings and a
//! later XML executor consume one vocabulary.

use super::{PlanId, ScalarType};
use crate::contracts::CustomSerialization;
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
        }
    }

    /// `PlanSerializer::SERIALIZABLE_KINDS`.
    pub const fn is_serializable(self) -> bool {
        matches!(
            self,
            Self::Scalar
                | Self::CollectionNative
                | Self::CollectionCb
                | Self::Nested
                | Self::OrderedDeferred
                | Self::Raw
                | Self::Content
                | Self::ContentDeferred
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
            Self::Scalar | Self::CollectionNative | Self::CollectionCb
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
    XmlRowKind::Nested,
    XmlRowKind::OrderedDeferred,
    XmlRowKind::Raw,
    XmlRowKind::Content,
    XmlRowKind::ContentDeferred,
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
];

/// `NativeEmission::NESTED_ROW_KINDS` — rows whose values the subtree gate
/// walks.
pub const NESTED_ROW_KINDS: &[XmlRowKind] = &[XmlRowKind::Nested, XmlRowKind::OrderedDeferred];

/// `NativeEmission::EMITTABLE_KINDS` — every kind the plan serializer may
/// emit.
pub const EMITTABLE_KINDS: &[XmlRowKind] = SERIALIZABLE_KINDS;

/// `NativeEmission::ORDERED_ROW_KINDS` — the ordered/deferred kinds.
pub const ORDERED_ROW_KINDS: &[XmlRowKind] = &[XmlRowKind::OrderedDeferred];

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
}

impl XmlRow {
    pub fn kind(&self) -> XmlRowKind {
        self.kind
    }

    pub fn has_custom_hook(&self) -> bool {
        self.custom
            .as_ref()
            .is_some_and(|custom| custom.from.is_some() || custom.to.is_some())
    }

    pub fn is_deferred(&self) -> bool {
        matches!(self.kind, XmlRowKind::Raw | XmlRowKind::OrderedDeferred)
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
