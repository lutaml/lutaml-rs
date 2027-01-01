//! Wire types shared by loaders, emitters, generated runtimes and wasm adapters.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;

pub type ModelId = String;
pub type ValueTypeId = String;
pub type SourceMap = BTreeMap<String, String>;
pub type ContractResult<T> = Result<T, Box<ContractError>>;
pub type ExactInteger = num_bigint::BigInt;
pub type ExactRational = num_rational::BigRational;

/// Neutral data deliberately has no floating-point variant. Exact values cross
/// the portable boundary as strings; these integers are structural metadata.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum NeutralValue {
    Null,
    Boolean(bool),
    Signed(i64),
    Unsigned(u64),
    String(String),
    Array(Vec<NeutralValue>),
    Object(BTreeMap<String, NeutralValue>),
}

// Decode through the arbitrary-precision JSON number representation. Serde's
// untagged fallback could otherwise mistake its private number map for an
// ordinary object and admit fractional structural metadata.
impl<'de> Deserialize<'de> for NeutralValue {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        fn convert(value: serde_json::Value) -> Result<NeutralValue, &'static str> {
            use serde_json::Value;
            match value {
                Value::Null => Ok(NeutralValue::Null),
                Value::Bool(v) => Ok(NeutralValue::Boolean(v)),
                Value::String(v) => Ok(NeutralValue::String(v)),
                Value::Number(v) => {
                    if let Some(v) = v.as_i64() {
                        Ok(NeutralValue::Signed(v))
                    } else if let Some(v) = v.as_u64() {
                        Ok(NeutralValue::Unsigned(v))
                    } else {
                        Err("structural numbers must be bounded integers; exact values require strings")
                    }
                }
                Value::Array(v) => v
                    .into_iter()
                    .map(convert)
                    .collect::<Result<Vec<_>, _>>()
                    .map(NeutralValue::Array),
                Value::Object(v) => v
                    .into_iter()
                    .map(|(key, value)| convert(value).map(|value| (key, value)))
                    .collect::<Result<BTreeMap<_, _>, _>>()
                    .map(NeutralValue::Object),
            }
        }
        convert(serde_json::Value::deserialize(d)?).map_err(serde::de::Error::custom)
    }
}

/// Instance fields distinguish absent, explicit null, and a present value.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Presence<T> {
    #[default]
    Absent,
    Null,
    Value(T),
}

/// Defaults use the portable boolean tag, including an explicit null value.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum DefaultValue {
    #[default]
    Absent,
    Present(NeutralValue),
}
impl Serialize for DefaultValue {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut map =
            serializer.serialize_map(Some(if matches!(self, Self::Absent) { 1 } else { 2 }))?;
        map.serialize_entry("present", &matches!(self, Self::Present(_)))?;
        if let Self::Present(value) = self {
            map.serialize_entry("value", value)?;
        }
        map.end()
    }
}
impl<'de> Deserialize<'de> for DefaultValue {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let mut map = BTreeMap::<String, NeutralValue>::deserialize(deserializer)?;
        let present = map.remove("present");
        let value = map.remove("value");
        if !map.is_empty() {
            return Err(serde::de::Error::custom("unknown default member"));
        }
        match (present, value) {
            (Some(NeutralValue::Boolean(false)), None) => Ok(Self::Absent),
            (Some(NeutralValue::Boolean(true)), Some(value)) => Ok(Self::Present(value)),
            _ => Err(serde::de::Error::custom(
                "default requires present:false or present:true with value",
            )),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TypeRef {
    Builtin { name: BuiltinType },
    Model { id: ModelId },
    Value { id: ValueTypeId },
    Union { members: Vec<TypeRef> },
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BuiltinType {
    String,
    Token,
    Uri,
    Email,
    Hostname,
    Ip,
    Boolean,
    Integer,
    Decimal,
    Rational,
    Float,
    Date,
    Time,
    DateTime,
    TimeWithoutDate,
    Duration,
    Qname,
    Base64Binary,
    HexBinary,
    Symbol,
    Hash,
    EmailAddress,
    IpV4Address,
    IpV6Address,
    Uuid,
    Reference,
    UriReference,
    DateWithTimezone,
    DateTimeWithTimezone,
    DayTimeDuration,
    YearMonthDuration,
    PositiveInteger,
    NonNegativeInteger,
    GYear,
    GYearMonth,
    GMonth,
    GMonthDay,
    GDay,
    #[serde(rename = "idrefs")]
    IdRefs,
    #[serde(rename = "nmtokens")]
    NmTokens,
}
impl BuiltinType {
    /// Integer-like builtins (the contract defines no bounds for the signed variants).
    pub fn is_integer(&self) -> bool {
        matches!(
            self,
            Self::Integer | Self::PositiveInteger | Self::NonNegativeInteger
        )
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Collection {
    Scalar(ScalarCollection),
    Bounded {
        min: u64,
        max: Option<u64>,
        #[serde(rename = "class", skip_serializing_if = "Option::is_none")]
        class_binding: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        sort: Option<CollectionSort>,
    },
}
/// Stable sort of a collection of models by a declared scalar member.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CollectionSort {
    pub by: String,
    pub direction: SortDirection,
    pub ties: SortTies,
    pub missing: SortMissing,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SortDirection {
    Asc,
    Desc,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SortTies {
    InputOrder,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SortMissing {
    Last,
}

impl Collection {
    pub fn sort(&self) -> Option<&CollectionSort> {
        match self {
            Self::Bounded { sort, .. } => sort.as_ref(),
            Self::Scalar(_) => None,
        }
    }
}

/// Scalar collection metadata is exactly false, never true.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScalarCollection;
impl Default for Collection {
    fn default() -> Self {
        Self::Scalar(ScalarCollection)
    }
}
impl Serialize for ScalarCollection {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_bool(false)
    }
}
impl<'de> Deserialize<'de> for ScalarCollection {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        if bool::deserialize(d)? {
            Err(serde::de::Error::custom("scalar collection must be false"))
        } else {
            Ok(Self)
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Discriminator {
    pub attribute: String,
    pub cases: BTreeMap<String, ModelId>,
    /// A hoisted class-level `polymorphic_map` requires the discriminator on
    /// the wire (Ruby raises for a missing map key); rule-level discriminators
    /// fall back to the declared base model when the tag is absent.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub strict: bool,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attribute {
    pub name: String,
    #[serde(rename = "type")]
    pub value_type: TypeRef,
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub collection: Collection,
    #[serde(default)]
    pub default: DefaultValue,
    #[serde(default)]
    pub initialize_empty: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub discriminator: Option<Discriminator>,
    /// Scalar member types of an attribute-level polymorphic list
    /// (`polymorphic: [Type::String, SomeModel]`), in declaration order. Each
    /// member is a builtin or value type; a non-object document (or
    /// non-object item in a collection) hydrates as a scalar of the matching
    /// member type and emits back as that scalar. Boxed so ordinary
    /// attributes stay small in allocation-gated workloads.
    #[serde(default, skip_serializing_if = "scalar_members_absent")]
    #[allow(clippy::box_collection)] // null-pointer storage keeps attribute payloads small
    pub scalar_members: Option<Box<Vec<TypeRef>>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reference: Option<ModelId>,
    #[serde(rename = "values", skip_serializing_if = "Option::is_none")]
    pub enumeration: Option<Vec<NeutralValue>>,
    /// Layer-1 attribute constraint facets. Canonical facet keys match the
    /// named-value vocabulary (`length`, `min_length`, `max_length`, `pattern`,
    /// `min_inclusive`, `max_inclusive`, `min_exclusive`, `max_exclusive`,
    /// `total_digits`, `fraction_digits`) plus the Ruby Layer-1 `signed`
    /// boolean. Layer-2 named value facets stay on the referenced value type;
    /// both layers are merged conjunctively at validation time. Boxed so
    /// bundles without attribute facets keep their per-attribute footprint
    /// under the runtime ledger.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[allow(clippy::box_collection)] // null-pointer storage keeps ordinary attributes small
    pub facets: Option<Box<BTreeMap<String, NeutralValue>>>,
}

#[allow(clippy::box_collection)] // matches the boxed rare-field storage on Attribute
fn scalar_members_absent<T>(members: &Option<Box<Vec<T>>>) -> bool {
    members.as_ref().is_none_or(|members| members.is_empty())
}

impl Attribute {
    /// Scalar member types of an attribute-level polymorphic list, in
    /// declaration order (empty for ordinary attributes).
    pub fn scalar_members(&self) -> &[TypeRef] {
        self.scalar_members
            .as_deref()
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ValueType {
    pub base: BuiltinType,
    pub facets: BTreeMap<String, NeutralValue>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OrderedContent {
    pub member: String,
    pub version: u32,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum TextSource {
    Member { attribute: String, index: u64 },
    Literal { literal: String },
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ContentToken {
    Element {
        attribute: String,
        index: u64,
    },
    Text {
        #[serde(flatten)]
        source: TextSource,
    },
    Cdata {
        #[serde(flatten)]
        source: TextSource,
    },
    /// An XML comment, kept where it was read. `literal` is the comment body.
    Comment {
        literal: String,
    },
    /// An XML processing instruction, kept where it was read.
    ProcessingInstruction {
        target: String,
        data: String,
    },
    /// Input attribute order. A reader records one token per present XML
    /// attribute, in input order, only when that order differs from the
    /// declaration order. A writer emits the listed attributes first, in token
    /// order, then the others in declaration order. `index` is always 0.
    Attribute {
        attribute: String,
        index: u64,
    },
}
/// W3C `elementFormDefault` / `attributeFormDefault` value of a namespace
/// class declaration.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum XmlFormDefault {
    Qualified,
    Unqualified,
}

/// Ruby namespace-class metadata carried by a mapping-level namespace:
/// `schema_location` emits a root `xsi:schemaLocation` hint and the form
/// defaults resolve inherited rule namespaces. Rule namespaces never carry
/// these fields.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct XmlNamespaceMetadata {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema_location: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub element_form_default: Option<XmlFormDefault>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attribute_form_default: Option<XmlFormDefault>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum Namespace {
    #[default]
    Inherit,
    Unqualified,
    Uri {
        uri: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        prefix: Option<String>,
    },
}
/// Ruby accepts boolean and string policies. Unknown strings remain data and
/// must be refused by a target that cannot implement their declared behavior.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum RenderAction {
    #[default]
    Absent,
    Omit,
    Nil,
    Blank,
    AsNil,
    AsBlank,
    /// Ruby `render_nil: :as_empty` / `render_empty: :as_empty`: a nil or
    /// empty value is rendered as the empty value of its shape (for key-value
    /// mappings an empty string or empty array).
    AsEmpty,
    Boolean(bool),
    Other(String),
}
impl RenderAction {
    pub fn is_absent(&self) -> bool {
        matches!(self, Self::Absent)
    }
}
impl From<bool> for RenderAction {
    fn from(value: bool) -> Self {
        Self::Boolean(value)
    }
}
impl Serialize for RenderAction {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Absent => Err(serde::ser::Error::custom("absent policy must be omitted")),
            Self::Boolean(v) => s.serialize_bool(*v),
            Self::Other(v) => s.serialize_str(v),
            v => s.serialize_str(match v {
                Self::Omit => "omit",
                Self::Nil => "nil",
                Self::Blank => "blank",
                Self::AsNil => "as_nil",
                Self::AsBlank => "as_blank",
                Self::AsEmpty => "as_empty",
                _ => unreachable!(),
            }),
        }
    }
}
impl<'de> Deserialize<'de> for RenderAction {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Policy {
            Boolean(bool),
            Text(String),
        }
        Ok(match Policy::deserialize(d)? {
            Policy::Boolean(v) => Self::Boolean(v),
            Policy::Text(v) => match v.as_str() {
                "omit" => Self::Omit,
                "nil" => Self::Nil,
                "blank" => Self::Blank,
                "as_nil" => Self::AsNil,
                "as_blank" => Self::AsBlank,
                "as_empty" => Self::AsEmpty,
                _ => Self::Other(v),
            },
        })
    }
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RenderPolicy {
    #[serde(default, skip_serializing_if = "RenderAction::is_absent")]
    pub nil: RenderAction,
    #[serde(default, skip_serializing_if = "RenderAction::is_absent")]
    pub empty: RenderAction,
    #[serde(default, skip_serializing_if = "RenderAction::is_absent")]
    pub default: RenderAction,
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum XmlRuleKind {
    #[default]
    #[serde(skip)]
    Unspecified,
    Attribute,
    Element,
    Content,
    Sequence,
    Choice,
    /// Ruby `map_all_attributes`: collects every attribute no other rule claims.
    AnyAttribute,
}
impl XmlRuleKind {
    fn is_unspecified(&self) -> bool {
        matches!(self, Self::Unspecified)
    }
}
/// Ruby `unmatched:` policy of a `when_attribute` partition rule: an
/// occurrence on the shared wire name that no rule claims is either dropped
/// (the default) or refused with an unknown-discriminator diagnostic.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnmatchedPolicy {
    #[default]
    Drop,
    Raise,
}
impl UnmatchedPolicy {
    pub fn is_drop(&self) -> bool {
        matches!(self, Self::Drop)
    }

    pub fn is_raise(&self) -> bool {
        matches!(self, Self::Raise)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Drop => "drop",
            Self::Raise => "raise",
        }
    }
}
/// Ruby `map_element ..., raw: :element | :content`. `element` carries a
/// complete XML element string (captured outer XML, injected as fragments);
/// `content` carries the element's inner XML (captured children, injected
/// inside the mapped element wrapper). Legacy `raw: true` is `element`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum XmlRawMode {
    Element,
    Content,
}

fn deserialize_optional_raw<'de, D>(deserializer: D) -> Result<Option<XmlRawMode>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Wire {
        Bool(bool),
        Text(String),
    }
    Ok(match Option::<Wire>::deserialize(deserializer)? {
        None => None,
        Some(Wire::Bool(true)) => Some(XmlRawMode::Element),
        Some(Wire::Bool(false)) => None,
        Some(Wire::Text(text)) => match text.as_str() {
            "element" => Some(XmlRawMode::Element),
            "content" => Some(XmlRawMode::Content),
            other => {
                return Err(serde::de::Error::custom(format!(
                    "raw must be \"element\" or \"content\", got {other:?}"
                )))
            }
        },
    })
}

/// Shared declarative rule shape: XML groups recursively carry full rules,
/// while JSON/YAML rules carry ordered key aliases. Defaults retain old callers.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct XmlRule {
    #[serde(default, skip_serializing_if = "XmlRuleKind::is_unspecified")]
    pub kind: XmlRuleKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub key: Vec<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub to: String,
    #[serde(default)]
    pub namespace: Namespace,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefix: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cdata: Option<bool>,
    /// Ruby `raw: :element | :content` (element rules only).
    #[serde(
        default,
        deserialize_with = "deserialize_optional_raw",
        skip_serializing_if = "Option::is_none"
    )]
    pub raw: Option<XmlRawMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub render: Option<RenderPolicy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discriminator: Option<Discriminator>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub members: Option<Vec<XmlRule>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<NeutralValue>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<NeutralValue>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub child_mappings: Option<BTreeMap<String, NeutralValue>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root_mappings: Option<BTreeMap<String, NeutralValue>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub polymorphic_map: Option<BTreeMap<String, String>>,
    /// Names (never bodies) of handwritten serialization hooks; key-value rules only.
    /// A rule with `custom` may omit `to` (a hook-only rule: `to` is then empty).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom: Option<CustomSerialization>,
    /// Ruby `when_attribute: { name => value }`: the rule claims only the
    /// occurrences whose sibling attribute (XML) or object key (key-value)
    /// carries every expected value. Several same-name rules partition the
    /// occurrences; a rule without the pairs claims the unclaimed complement.
    /// Boxed only when the rule declares pairs so ordinary rules stay compact.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[allow(clippy::box_collection)] // null-pointer storage keeps ordinary rules small
    pub when_attribute: Option<Box<BTreeMap<String, String>>>,
    /// Policy for occurrences no `when_attribute` rule claims; absent is
    /// Ruby's `:drop`.
    #[serde(default, skip_serializing_if = "UnmatchedPolicy::is_drop")]
    pub unmatched: UnmatchedPolicy,
}
impl XmlRule {
    /// The rule's `when_attribute` discriminator pairs (empty for an ordinary
    /// rule).
    pub fn when_attribute(&self) -> &BTreeMap<String, String> {
        self.when_attribute
            .as_deref()
            .unwrap_or(&EMPTY_RULE_WHEN_ATTRIBUTE)
    }

    /// Whether the rule declares a `when_attribute` partition.
    pub fn is_partition(&self) -> bool {
        !self.when_attribute().is_empty()
    }
}
static EMPTY_RULE_WHEN_ATTRIBUTE: BTreeMap<String, String> = BTreeMap::new();
/// `to` is the WRITE hook `(model, document)`, `from` the READ hook `(model, value)`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CustomSerialization {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct XmlRoot {
    pub element: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mixed: Option<bool>,
    #[serde(flatten)]
    pub metadata: BTreeMap<String, NeutralValue>,
}
/// Legacy read compatibility. Canonical XML sequences contain full XmlRules.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Compositor {
    Sequence {
        members: Vec<CompositorMember>,
        min: u64,
        max: Option<u64>,
    },
    Choice {
        members: Vec<CompositorMember>,
        min: u64,
        max: Option<u64>,
    },
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum CompositorMember {
    Attribute(String),
    Group(Box<Compositor>),
}
impl From<Compositor> for XmlRule {
    fn from(group: Compositor) -> Self {
        let (kind, members, min, max) = match group {
            Compositor::Sequence { members, min, max } => {
                (XmlRuleKind::Sequence, members, min, max)
            }
            Compositor::Choice { members, min, max } => (XmlRuleKind::Choice, members, min, max),
        };
        Self {
            kind,
            members: Some(
                members
                    .into_iter()
                    .map(|member| match member {
                        CompositorMember::Attribute(to) => Self {
                            kind: XmlRuleKind::Element,
                            to,
                            ..Default::default()
                        },
                        CompositorMember::Group(group) => (*group).into(),
                    })
                    .collect(),
            ),
            min: Some(NeutralValue::Unsigned(min)),
            max: Some(
                max.map(NeutralValue::Unsigned)
                    .unwrap_or(NeutralValue::Null),
            ),
            ..Default::default()
        }
    }
}
/// Ruby `map_processing_instruction "target", to: :member`: reads
/// document-level processing instructions with this target into the mapped
/// attribute (hash pseudo-attributes or a string collection) and expands the
/// attribute back into processing instructions before the root element.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct XmlProcessingInstruction {
    pub target: String,
    pub to: String,
}

/// Ruby `map_all to: :member`: captures the unclaimed inner XML of the mapped
/// element (or the whole inner XML when no element rules exist) and re-emits
/// the value as raw tail content.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct XmlRawMapping {
    pub to: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub render: Option<RenderPolicy>,
}

/// Mapping-level XML metadata the Ruby LML v2 exporter does not yet project:
/// processing-instruction target mappings, `map_all` raw remainder claims and
/// namespace-class metadata. Boxed on `XmlMapping` so bundles without them
/// keep their per-model footprint under the runtime ledger.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct XmlMappingMetadata {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub processing_instructions: Vec<XmlProcessingInstruction>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw: Option<XmlRawMapping>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace_metadata: Option<XmlNamespaceMetadata>,
}

impl XmlMappingMetadata {
    pub fn is_empty(&self) -> bool {
        self.processing_instructions.is_empty()
            && self.raw.is_none()
            && self.namespace_metadata.is_none()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct XmlMapping {
    pub root: Option<XmlRoot>,
    pub namespace: Namespace,
    pub rules: Vec<XmlRule>,
    pub sequence: Option<Vec<XmlRule>>,
    pub ordered: Option<bool>,
    pub mixed_content: Option<bool>,
    pub metadata: Option<Box<XmlMappingMetadata>>,
    pub root_mappings: Option<BTreeMap<String, NeutralValue>>,
    pub child_mappings: Option<BTreeMap<String, NeutralValue>>,
}

impl XmlMapping {
    pub fn processing_instructions(&self) -> &[XmlProcessingInstruction] {
        self.metadata
            .as_deref()
            .map_or(&[], |metadata| metadata.processing_instructions.as_slice())
    }

    pub fn raw_mapping(&self) -> Option<&XmlRawMapping> {
        self.metadata
            .as_deref()
            .and_then(|metadata| metadata.raw.as_ref())
    }

    pub fn namespace_metadata(&self) -> Option<&XmlNamespaceMetadata> {
        self.metadata
            .as_deref()
            .and_then(|metadata| metadata.namespace_metadata.as_ref())
    }
}

struct MappingNamespace<'a> {
    namespace: &'a Namespace,
    metadata: Option<&'a XmlNamespaceMetadata>,
}

impl Serialize for MappingNamespace<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        match self.namespace {
            Namespace::Inherit => {
                let mut map = serializer.serialize_map(Some(1))?;
                map.serialize_entry("mode", "inherit")?;
                map.end()
            }
            Namespace::Unqualified => {
                let mut map = serializer.serialize_map(Some(1))?;
                map.serialize_entry("mode", "unqualified")?;
                map.end()
            }
            Namespace::Uri { uri, prefix } => {
                let metadata = self.metadata;
                let mut len = 2 + usize::from(prefix.is_some());
                if let Some(metadata) = metadata {
                    len += usize::from(metadata.schema_location.is_some());
                    len += usize::from(metadata.element_form_default.is_some());
                    len += usize::from(metadata.attribute_form_default.is_some());
                }
                let mut map = serializer.serialize_map(Some(len))?;
                map.serialize_entry("mode", "uri")?;
                map.serialize_entry("uri", uri)?;
                if let Some(prefix) = prefix {
                    map.serialize_entry("prefix", prefix)?;
                }
                if let Some(metadata) = metadata {
                    if let Some(value) = &metadata.schema_location {
                        map.serialize_entry("schema_location", value)?;
                    }
                    if let Some(value) = &metadata.element_form_default {
                        map.serialize_entry("element_form_default", value)?;
                    }
                    if let Some(value) = &metadata.attribute_form_default {
                        map.serialize_entry("attribute_form_default", value)?;
                    }
                }
                map.end()
            }
        }
    }
}

impl Serialize for XmlMapping {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let metadata = self.metadata.as_deref();
        let mut len = 2;
        len += usize::from(self.root.is_some());
        len += usize::from(self.sequence.is_some());
        len += usize::from(self.ordered.is_some());
        len += usize::from(self.mixed_content.is_some());
        len += usize::from(self.root_mappings.is_some());
        len += usize::from(self.child_mappings.is_some());
        if let Some(metadata) = metadata {
            len += usize::from(!metadata.processing_instructions.is_empty());
            len += usize::from(metadata.raw.is_some());
        }
        let mut map = serializer.serialize_map(Some(len))?;
        if let Some(root) = &self.root {
            map.serialize_entry("root", root)?;
        }
        map.serialize_entry(
            "namespace",
            &MappingNamespace {
                namespace: &self.namespace,
                metadata: metadata.and_then(|metadata| metadata.namespace_metadata.as_ref()),
            },
        )?;
        map.serialize_entry("rules", &self.rules)?;
        if let Some(sequence) = &self.sequence {
            map.serialize_entry("sequence", sequence)?;
        }
        if let Some(ordered) = &self.ordered {
            map.serialize_entry("ordered", ordered)?;
        }
        if let Some(mixed_content) = &self.mixed_content {
            map.serialize_entry("mixed_content", mixed_content)?;
        }
        if let Some(metadata) = metadata {
            if !metadata.processing_instructions.is_empty() {
                map.serialize_entry("processing_instructions", &metadata.processing_instructions)?;
            }
            if let Some(raw) = &metadata.raw {
                map.serialize_entry("raw", raw)?;
            }
        }
        if let Some(root_mappings) = &self.root_mappings {
            map.serialize_entry("root_mappings", root_mappings)?;
        }
        if let Some(child_mappings) = &self.child_mappings {
            map.serialize_entry("child_mappings", child_mappings)?;
        }
        map.end()
    }
}

impl<'de> Deserialize<'de> for XmlMapping {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Sequence {
            Canonical(Vec<XmlRule>),
            Legacy(Compositor),
        }
        #[derive(Deserialize)]
        struct WireNamespace {
            mode: String,
            #[serde(default)]
            uri: Option<String>,
            #[serde(default)]
            prefix: Option<String>,
            #[serde(default)]
            schema_location: Option<String>,
            #[serde(default)]
            element_form_default: Option<XmlFormDefault>,
            #[serde(default)]
            attribute_form_default: Option<XmlFormDefault>,
        }
        impl WireNamespace {
            fn into_parts<E: serde::de::Error>(
                self,
            ) -> Result<(Namespace, Option<XmlNamespaceMetadata>), E> {
                let namespace = match self.mode.as_str() {
                    "inherit" => Namespace::Inherit,
                    "unqualified" => Namespace::Unqualified,
                    "uri" => Namespace::Uri {
                        uri: self.uri.ok_or_else(|| E::missing_field("uri"))?,
                        prefix: self.prefix,
                    },
                    other => {
                        return Err(E::unknown_variant(
                            other,
                            &["inherit", "unqualified", "uri"],
                        ))
                    }
                };
                let metadata = if matches!(namespace, Namespace::Uri { .. }) {
                    let metadata = XmlNamespaceMetadata {
                        schema_location: self.schema_location,
                        element_form_default: self.element_form_default,
                        attribute_form_default: self.attribute_form_default,
                    };
                    (metadata != XmlNamespaceMetadata::default()).then_some(metadata)
                } else {
                    None
                };
                Ok((namespace, metadata))
            }
        }
        #[derive(Deserialize, Default)]
        struct Wire {
            root: Option<XmlRoot>,
            #[serde(default)]
            namespace: Option<WireNamespace>,
            #[serde(default)]
            rules: Vec<XmlRule>,
            sequence: Option<Sequence>,
            choice: Option<Compositor>,
            ordered: Option<bool>,
            mixed_content: Option<bool>,
            #[serde(default)]
            processing_instructions: Vec<XmlProcessingInstruction>,
            raw: Option<XmlRawMapping>,
            root_mappings: Option<BTreeMap<String, NeutralValue>>,
            child_mappings: Option<BTreeMap<String, NeutralValue>>,
        }
        let w = Wire::deserialize(d)?;
        let (namespace, namespace_metadata) = match w.namespace {
            Some(namespace) => namespace.into_parts()?,
            None => (Namespace::default(), None),
        };
        let mut sequence = w.sequence.map(|s| match s {
            Sequence::Canonical(v) => v,
            Sequence::Legacy(v) => vec![v.into()],
        });
        if let Some(choice) = w.choice {
            sequence.get_or_insert_with(Vec::new).push(choice.into());
        }
        let metadata = XmlMappingMetadata {
            processing_instructions: w.processing_instructions,
            raw: w.raw,
            namespace_metadata,
        };
        Ok(Self {
            root: w.root,
            namespace,
            rules: w.rules,
            sequence,
            ordered: w.ordered,
            mixed_content: w.mixed_content,
            metadata: (!metadata.is_empty()).then(|| Box::new(metadata)),
            root_mappings: w.root_mappings,
            child_mappings: w.child_mappings,
        })
    }
}
pub type KeyRule = XmlRule;
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyMapping {
    #[serde(default)]
    pub rules: Vec<KeyRule>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root_mappings: Option<BTreeMap<String, NeutralValue>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub child_mappings: Option<BTreeMap<String, NeutralValue>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ordered: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mixed_content: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root: Option<NeutralValue>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace: Option<Namespace>,
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mappings {
    /// Boxed so bundles without XML mappings keep their per-model footprint
    /// under the runtime ledger.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub xml: Option<Box<XmlMapping>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub json: Option<KeyMapping>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub yaml: Option<KeyMapping>,
    /// Carried as data like yaml: no toml codec is generated, but a declaration the validator accepted is kept.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub toml: Option<KeyMapping>,
    /// Separate JSON Lines mapping (`mappings.jsonl`). Ruby's JSONL transform
    /// reads a class's `jsonl` mapping when declared and falls back to its
    /// json mapping; Ruby's LML v2 exporter refuses divergent derived
    /// mappings and drops identical ones, so this slot is a Rust-native
    /// extension (the Rust wire accepts, plans and generates it).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub jsonl: Option<Box<KeyMapping>>,
    /// Separate multi-document YAML mapping (`mappings.yamls`). Ruby's YAMLS
    /// transform reads a class's `yamls` mapping when declared and falls back
    /// to its yaml mapping; same Rust-native extension status as `jsonl`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub yamls: Option<Box<KeyMapping>>,
    /// Separate Hash mapping (`mappings.hash`, Ruby's `hsh do ... end`).
    /// Ruby's Hash transform reads the `hash` mapping when declared and falls
    /// back to its json mapping; same Rust-native extension status as `jsonl`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hash: Option<Box<KeyMapping>>,
    /// Portable RDF/linked-data mapping declaration (`mappings.rdf`). One
    /// declaration serves every RDF format (JSON-LD, YAML-LD and Turtle),
    /// mirroring Ruby's `rdf do ... end` DSL. Boxed so bundles without RDF
    /// mappings keep their per-model footprint under the runtime ledger.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rdf: Option<Box<RdfMappingDeclaration>>,
}

/// The portable RDF mapping wire version carried by `mappings.rdf`.
pub const RDF_MAPPING_VERSION: u32 = 1;

/// Portable RDF/linked-data mapping declaration (LML v2 `mappings.rdf`).
///
/// The declaration mirrors `Lutaml::Rdf::Mapping`: namespaces, a subject, RDF
/// types, predicate rules, member rules and optional explicit context term
/// transforms. Ruby Procs (subject blocks and dynamic member links) are host
/// code; the wire either carries the portable `{attribute}` subject template
/// or names a trusted host binding installed by the embedder.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RdfMappingDeclaration {
    pub version: u32,
    #[serde(default)]
    pub namespaces: Vec<RdfNamespaceDeclaration>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject: Option<RdfSubjectDeclaration>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub types: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub predicates: Vec<RdfPredicateDeclaration>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub members: Vec<RdfMemberDeclaration>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<RdfContextDeclaration>,
}
impl Default for RdfMappingDeclaration {
    fn default() -> Self {
        Self {
            version: RDF_MAPPING_VERSION,
            namespaces: Vec::new(),
            subject: None,
            types: Vec::new(),
            predicates: Vec::new(),
            members: Vec::new(),
            context: None,
        }
    }
}
/// One RDF namespace prefix declaration.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RdfNamespaceDeclaration {
    pub prefix: String,
    pub uri: String,
}
/// Portable subject declaration: a `{attribute}` template or a named trusted
/// host binding. Exactly one is present in a validated declaration.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RdfSubjectDeclaration {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub template: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
}
/// Linked-data predicate value representation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RdfPredicateKind {
    #[default]
    Plain,
    LangTagged,
    UriReference,
}
/// One RDF predicate rule.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RdfPredicateDeclaration {
    pub predicate: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace_uri: Option<String>,
    pub to: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<RdfPredicateKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lang_tagged: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uri_reference: Option<bool>,
}
/// A member linking predicate: a compact/full IRI string or a spec object.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum RdfMemberLinkDeclaration {
    Compact(String),
    Spec(RdfMemberLinkSpec),
}
/// A member link spec: a static predicate (`predicate` plus a declared
/// `namespace` prefix or a `namespace_uri`) or a named trusted host binding.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RdfMemberLinkSpec {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub predicate: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace_uri: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
}
/// One `members` rule. An absent link contributes member resources without a
/// linking triple.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RdfMemberDeclaration {
    pub attr: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<RdfMemberLinkDeclaration>,
}
/// Optional explicit JSON-LD context/term declaration carried beside the
/// derived mapping context.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RdfContextDeclaration {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vocab: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub terms: Vec<RdfTermDeclaration>,
}
/// One explicit term definition transform (Ruby `Lutaml::Rdf::TermDefinition`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RdfTermDeclaration {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default, rename = "type", skip_serializing_if = "Option::is_none")]
    pub term_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub container: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reverse: Option<bool>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelDocument {
    pub lml: u32,
    pub model: String,
    pub register: String,
    pub attributes: Vec<Attribute>,
    #[serde(default)]
    pub mappings: Mappings,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ordered_content: Option<OrderedContent>,
    /// The source model has a handwritten initializer. Only `true` is a valid
    /// wire value; absence means an ordinary data constructor. No body travels
    /// in the document: generators emit a stub the consumer implements.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub custom_initialize: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub choices: Option<ModelChoices>,
    /// Declarative wire-level evolution from a former model version
    /// (`evolution from:` in Ruby; the Ruby v2 exporter does not emit it).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evolution: Option<ModelEvolution>,
}

/// Declarative model evolution: wire-level migration steps from `from`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelEvolution {
    pub from: ModelId,
    #[serde(default)]
    pub steps: Vec<EvolutionStep>,
}

/// One wire-level evolution step.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[allow(clippy::enum_variant_names)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum EvolutionStep {
    WireRename { from: String, to: String },
    WireMove { from: String, to: WirePath },
    WireMerge { from: Vec<String>, to: String },
    WireDrop { keys: Vec<String> },
}

/// A `wire_move` target: a dot path or a segment array.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum WirePath {
    Path(String),
    Segments(Vec<String>),
}

impl WirePath {
    pub fn segments(&self) -> Vec<String> {
        match self {
            Self::Path(path) => path.split('.').map(str::to_owned).collect(),
            Self::Segments(segments) => segments.clone(),
        }
    }
}
/// Versioned class-level choice validation, deliberately deferred until validate().
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelChoices {
    pub version: u32,
    pub validation: String,
    pub groups: Vec<ModelChoiceGroup>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelChoiceGroup {
    pub min: u64,
    pub max: Option<u64>,
    pub format: Option<String>,
    pub members: Vec<ModelChoiceMember>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ModelChoiceMember {
    Attribute { attribute: String },
    Choice { choice: Box<ModelChoiceGroup> },
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bundle {
    pub lml_bundle: u32,
    pub roots: Vec<ModelId>,
    pub models: BTreeMap<ModelId, ModelDocument>,
    pub value_types: BTreeMap<ValueTypeId, ValueType>,
    pub capabilities: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provenance: Option<BTreeMap<String, NeutralValue>>,
}

impl Bundle {
    /// Resolve a Ruby class path (as carried in a rule's `polymorphic_map`
    /// values) to a declared model in `register`, falling back to a unique
    /// model name across registers.
    pub fn resolve_model_class(&self, class_path: &str, register: &str) -> Option<&ModelId> {
        self.models
            .iter()
            .find(|(_, model)| model.model == class_path && model.register == register)
            .map(|(id, _)| id)
            .or_else(|| {
                let mut matches = self
                    .models
                    .iter()
                    .filter(|(_, model)| model.model == class_path);
                let first = matches.next()?;
                matches.next().is_none().then_some(first.0)
            })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorReason {
    UnsupportedVersion,
    InvalidDocument,
    DuplicateId,
    DanglingReference,
    UnknownType,
    UnsupportedType,
    MissingTypeBinding,
    UnsupportedFormat,
    UnsupportedMapping,
    NonSerializableDefault,
    LambdaDefault,
    CustomInitialize,
    CustomSerialization,
    ImperativeElementOrder,
    InvalidOrderedContent,
    ReservedMember,
    NonterminatingRational,
    UnknownDiscriminator,
    RoundTripMismatch,
    ChecksumMismatch,
    CapabilityMissing,
    NotSerializable,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContractError {
    pub reason: ErrorReason,
    pub model_id: Option<ModelId>,
    pub attribute: Option<String>,
    pub format: Option<String>,
    pub rule: Option<String>,
    pub location: String,
    pub klass: Option<String>,
    pub detail: Option<String>,
}
impl fmt::Display for ContractError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?} at {}", self.reason, self.location)?;
        if let Some(detail) = &self.detail {
            write!(f, ": {detail}")?;
        }
        Ok(())
    }
}
impl std::error::Error for ContractError {}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Target {
    Ruby,
    Ts,
    Rust,
    Wasm,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CorpusPin {
    pub generation: String,
    pub sha256: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FilePin {
    pub path: String,
    pub sha256: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DependencyPin {
    pub name: String,
    pub revision: String,
    pub sha256: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    pub manifest: u32,
    pub lml_checksum: String,
    pub schema_version: u32,
    pub generator_version: String,
    pub target: Target,
    pub capabilities: Vec<String>,
    pub corpora: Vec<CorpusPin>,
    pub files: Vec<FilePin>,
    pub dependencies: Vec<DependencyPin>,
}
/// Trusted target bindings are supplied by the caller, never by schema code.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TypeBinding {
    pub rust_type: String,
    /// Optional trusted `xml:<Rust module path>` for XML lexical conversion.
    /// The module exports parse(&str) -> Result<Option<T>, E> and
    /// format(&T) -> Result<String, E>; E implements ToString.
    pub codec: Option<String>,
}
impl TypeBinding {
    pub fn xml_codec_module(&self) -> Option<&str> {
        let path = self.codec.as_deref()?.strip_prefix("xml:")?;
        path.strip_prefix("::")
            .unwrap_or(path)
            .split("::")
            .all(|segment| {
                let mut chars = segment.bytes();
                chars
                    .next()
                    .is_some_and(|c| c.is_ascii_alphabetic() || c == b'_')
                    && chars.all(|c| c.is_ascii_alphanumeric() || c == b'_')
            })
            .then_some(path)
    }
}
pub type TypeBindings = BTreeMap<ValueTypeId, TypeBinding>;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputFormat {
    Json,
    Yaml,
}
pub trait BundleLoader {
    fn load_bundle(&self, bytes: &[u8], format: InputFormat) -> ContractResult<Bundle>;
}
pub trait ModelEmitter {
    fn generate_models(
        &self,
        bundle: &Bundle,
        bindings: &TypeBindings,
    ) -> ContractResult<SourceMap>;
}
pub trait JsonCodecEmitter {
    fn generate_json_codecs(
        &self,
        bundle: &Bundle,
        bindings: &TypeBindings,
    ) -> ContractResult<SourceMap>;
}
pub trait XmlCodecEmitter {
    fn generate_xml_codecs(
        &self,
        bundle: &Bundle,
        bindings: &TypeBindings,
    ) -> ContractResult<SourceMap>;
}
/// Compile-time PARG lowering hook. Bind stable grammar rule/capture names to
/// LML class IDs and members before emitting Rust; this carries no runtime
/// grammar or executable behavior. Application/typed behavior stays external.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PargClassBinding {
    pub rule: String,
    pub model_id: ModelId,
    pub captures: BTreeMap<String, String>,
}
pub trait PargBindingEmitter {
    fn generate_parg_bindings(
        &self,
        bundle: &Bundle,
        bindings: &[PargClassBinding],
    ) -> ContractResult<SourceMap>;
}
