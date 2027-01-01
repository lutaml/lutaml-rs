//! Per-model XML reader generation, plus the shared mapping plan the writer
//! emitter consumes. The plan is built from the 09a projection, so rule
//! validation, aliases, namespaces and render policies are lowered once.
use super::contract::{Field, Operation};
use super::projection::compile_projection;
use super::writer_emitter::{cxa, cxp, gen};
use crate::contracts::*;
use crate::generator::member_identifier;
use std::collections::BTreeMap;
use std::fmt::Write;

pub(super) fn q(s: &str) -> String {
    format!("{s:?}")
}

pub(super) fn refuse(
    id: &str,
    reason: ErrorReason,
    member: &str,
    detail: &str,
) -> Box<ContractError> {
    Box::new(ContractError {
        reason,
        model_id: Some(id.into()),
        attribute: (!member.is_empty()).then(|| member.into()),
        format: Some("xml".into()),
        rule: None,
        location: format!(
            "/models/{}/mappings/xml",
            id.replace('~', "~0").replace('/', "~1")
        ),
        klass: None,
        detail: Some(detail.into()),
    })
}

/// `(uri, prefix)`; None is no namespace.
pub(super) type Ns = Option<(String, Option<String>)>;

fn ns_of(spec: &Namespace) -> Ns {
    match spec {
        Namespace::Uri { uri, prefix, .. } => Some((uri.clone(), prefix.clone())),
        _ => None,
    }
}

fn accept_list(uris: &[Option<&str>]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for u in uris {
        let u = u.unwrap_or("").to_string();
        if !out.contains(&u) {
            out.push(u);
        }
    }
    out
}

pub(super) fn str_list(items: &[String]) -> String {
    format!(
        "&[{}]",
        items.iter().map(|s| q(s)).collect::<Vec<_>>().join(", ")
    )
}

pub(super) fn ns_lit(ns: &Ns) -> String {
    match ns {
        None => "None".into(),
        Some((uri, prefix)) => format!(
            "Some(rt::NsOut {{ uri: {}, prefix: {} }})",
            q(uri),
            prefix
                .as_ref()
                .map_or("None".to_string(), |p| format!("Some({})", q(p)))
        ),
    }
}

#[derive(Clone, PartialEq, Eq)]
pub(super) enum Kind {
    Str,
    Symbol,
    Temporal,
    Clock,
    Bool,
    Int,
    Decimal,
    Float,
    Bound(String),
}

impl Kind {
    fn path(&self) -> String {
        let n = match self {
            Self::Str => "Str",
            Self::Symbol => "Symbol",
            Self::Temporal => "Temporal",
            Self::Clock => "Clock",
            Self::Bool => "Bool",
            Self::Int => "Int",
            Self::Decimal => "Decimal",
            Self::Float => "Float",
            Self::Bound(_) => unreachable!("bound scalars have separate calls"),
        };
        format!("rt::Kind::{n}")
    }

    fn decode(&self, ord: &str, text: &str) -> String {
        match self {
            Self::Bound(module) => format!("rt::decode_bound({text}, &at, {module}::parse)?"),
            _ => format!("rt::decode(doc, {ord}, {}, {text}, &at)?", self.path()),
        }
    }

    pub(super) fn encode(&self, id: &str, member: &str) -> String {
        match self {
            Self::Bound(module) => {
                format!("rt::encode_bound(x, {id}, {member}, {module}::format)?")
            }
            _ => format!("rt::encode(x, {}, {id}, {member})?", self.path()),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Pol {
    Omit,
    AsNil,
    AsEmpty,
    AsBlank,
}

impl Pol {
    pub(super) fn path(self) -> &'static str {
        match self {
            Self::Omit => "rt::Policy::Omit",
            Self::AsNil => "rt::Policy::AsNil",
            Self::AsEmpty => "rt::Policy::AsEmpty",
            Self::AsBlank => "rt::Policy::AsBlank",
        }
    }
}

/// Handwritten hooks of one rule, and the default-suppression literal of its member.
#[derive(Clone, Default)]
pub(super) struct Hooks {
    pub read: Option<String>,
    pub write: Option<String>,
    /// The rule has `custom` but declares no attribute.
    pub only: bool,
    /// An element rule: its READ hook receives the parsed element, not flattened text.
    pub element: bool,
    /// Declared position among the mapping's rules (write order of hook output).
    pub pos: usize,
    /// JSON literal of the declared default when an applied default may be suppressed
    /// (`render default` is not true).
    pub suppress: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum UnionKind {
    String,
    Integer,
    Float,
    Decimal,
    Boolean,
    Model,
}

#[derive(Clone)]
pub(super) struct UnionMemberPlan {
    pub kind: UnionKind,
    /// Rust model type name and its XML element/attribute field names for a
    /// model member.
    pub model: Option<(String, Vec<String>)>,
}

#[derive(Clone)]
pub(super) struct UnionPlan {
    pub union: String,
    pub members: Vec<UnionMemberPlan>,
}

pub(super) enum Child {
    Scalar(Kind),
    Union(UnionPlan),
    /// Ruby `raw: :element | :content`: the member holds raw XML.
    Raw(XmlRawMode),
    /// A `hash` attribute mapped to an element: its child elements become
    /// key/value entries (Ruby's `map_element ... to: <hash>` shape).
    Hash,
    Model(String),
    Poly {
        base: String,
        /// The generated `<Model>_<member>_Union` holding the field.
        union: String,
        names: Vec<String>,
        accept: Vec<String>,
        attribute: String,
        /// Tag to case model type name.
        cases: Vec<(String, String)>,
    },
}

pub(super) struct AttrPlan {
    pub hooks: Hooks,
    pub member: String,
    pub ident: String,
    pub names: Vec<String>,
    pub accept: Vec<String>,
    pub out: Ns,
    pub kind: Kind,
    pub nil: Pol,
    pub empty: Pol,
}

pub(super) struct ElemPlan {
    pub hooks: Hooks,
    pub member: String,
    pub ident: String,
    pub names: Vec<String>,
    pub accept: Vec<String>,
    pub out: Ns,
    pub collection: bool,
    pub absent_list: bool,
    pub skip_empty_collection: bool,
    pub child: Child,
    /// Ruby `raw: :element`: matches by local name regardless of prefix.
    pub any_ns: bool,
    /// An unqualified rule's lenient unprefixed match namespace URIs.
    pub unprefixed_accept: Vec<String>,
    pub cdata: bool,
    pub nil: Pol,
    pub empty: Pol,
    /// `when_attribute` discriminator pairs of this partition rule.
    pub when: Vec<(String, String)>,
    /// `unmatched: :raise` on this partition rule.
    pub raise: bool,
}

pub(super) struct ContentPlan {
    pub hooks: Hooks,
    pub member: String,
    pub ident: String,
    pub collection: bool,
    pub cdata: bool,
    pub kind: Kind,
}

#[derive(Clone)]
pub(super) struct SeqMemberPlan {
    pub name: String,
    pub attribute: String,
    pub choice: Option<usize>,
    pub collection: bool,
    pub min: u64,
    pub max: Option<u64>,
    pub required: bool,
}

#[derive(Clone)]
pub(super) struct SeqChoicePlan {
    pub min: u64,
    pub max: Option<u64>,
    pub deferred: bool,
}

#[derive(Clone)]
pub(super) struct SeqGroupPlan {
    pub members: Vec<SeqMemberPlan>,
    pub choices: Vec<SeqChoicePlan>,
}

/// Ruby `map_processing_instruction "target", to: :member`.
pub(super) struct PiPlan {
    pub target: String,
    pub ident: String,
    /// A string collection; otherwise a hash of pseudo-attributes.
    pub collection: bool,
}

/// Ruby `map_all to: :member`.
pub(super) struct RawPlan {
    pub member: String,
    pub ident: String,
    /// Element rule names excluded from the raw remainder.
    pub claimed: Vec<String>,
}

pub(super) struct Plan {
    pub id: String,
    pub name: String,
    pub root: Option<String>,
    pub own: Ns,
    pub ordered: bool,
    pub mixed: bool,
    pub tokens: bool,
    pub sort: bool,
    pub simple_sequence: bool,
    pub initialize_missing_sequence_collections: bool,
    pub attrs: Vec<AttrPlan>,
    pub elems: Vec<ElemPlan>,
    pub content: Option<ContentPlan>,
    /// The bundle has XML hooks: every generated function threads a hook context.
    pub hooked: bool,
    /// The `any_attribute` target: `(member, ident)`.
    pub any: Option<(String, String)>,
    /// Root namespace-class `schema_location` value (`"<uri> <location>"`).
    pub schema_location: Option<String>,
    /// `map_processing_instruction` declarations in mapping order.
    pub pis: Vec<PiPlan>,
    /// `map_all` raw remainder mapping.
    pub raw: Option<RawPlan>,
    /// Reasons the writer refuses this mapping by name.
    pub writer_refusals: Vec<String>,
    /// XML sequence compositors in declaration order (empty when the model
    /// declares no sequence).
    pub sequence: Vec<SeqGroupPlan>,
}

pub(super) fn bundle_has_xml_hooks(bundle: &Bundle) -> bool {
    bundle.models.values().any(|m| {
        m.mappings
            .xml
            .as_ref()
            .is_some_and(|x| x.rules.iter().any(|r| r.custom.is_some()))
    })
}

fn scalar_kind(
    bundle: &Bundle,
    bindings: &TypeBindings,
    id: &str,
    attribute: &Attribute,
) -> ContractResult<Kind> {
    let base = |name: &BuiltinType| -> ContractResult<Kind> {
        Ok(match name {
            BuiltinType::String
            | BuiltinType::Token
            | BuiltinType::Uri
            | BuiltinType::Email
            | BuiltinType::Hostname
            | BuiltinType::Ip
            | BuiltinType::Duration
            | BuiltinType::EmailAddress
            | BuiltinType::IpV4Address
            | BuiltinType::IpV6Address
            | BuiltinType::Uuid
            | BuiltinType::Reference
            | BuiltinType::UriReference
            | BuiltinType::DayTimeDuration
            | BuiltinType::YearMonthDuration
            | BuiltinType::Base64Binary
            | BuiltinType::HexBinary
            | BuiltinType::GYear
            | BuiltinType::GYearMonth
            | BuiltinType::GMonth
            | BuiltinType::GMonthDay
            | BuiltinType::GDay
            | BuiltinType::IdRefs
            | BuiltinType::NmTokens
            | BuiltinType::Qname => Kind::Str,
            BuiltinType::Date
            | BuiltinType::DateWithTimezone
            | BuiltinType::DateTime
            | BuiltinType::DateTimeWithTimezone => Kind::Temporal,
            BuiltinType::Time | BuiltinType::TimeWithoutDate => Kind::Clock,
            BuiltinType::Boolean => Kind::Bool,
            BuiltinType::Symbol => Kind::Symbol,
            BuiltinType::Integer
            | BuiltinType::PositiveInteger
            | BuiltinType::NonNegativeInteger => Kind::Int,
            BuiltinType::Decimal | BuiltinType::Rational => Kind::Decimal,
            BuiltinType::Float => Kind::Float,
            BuiltinType::Hash => {
                return Err(refuse(
                    id,
                    ErrorReason::UnsupportedMapping,
                    &attribute.name,
                    "hash values have no XML text form",
                ))
            }
        })
    };
    match &attribute.value_type {
        TypeRef::Builtin { name } => {
            if let Some(codec) = crate::generator::builtin_binding(name, bindings)
                .and_then(TypeBinding::xml_codec_module)
            {
                return Ok(Kind::Bound(codec.into()));
            }
            base(name)
        }
        TypeRef::Value { id: vt } => {
            if let Some(codec) = bindings.get(vt).and_then(TypeBinding::xml_codec_module) {
                return Ok(Kind::Bound(codec.into()));
            }
            let spec = bundle
                .value_types
                .get(vt)
                .ok_or_else(|| refuse(id, ErrorReason::DanglingReference, &attribute.name, vt))?;
            base(&spec.base)
        }
        TypeRef::Model { .. } => Err(refuse(
            id,
            ErrorReason::UnsupportedMapping,
            &attribute.name,
            "a model-typed attribute cannot be an XML attribute or text",
        )),
        TypeRef::Union { .. } => Err(refuse(
            id,
            ErrorReason::UnsupportedType,
            &attribute.name,
            "union attributes are not implemented in the generated XML codec",
        )),
    }
}

fn render_policies(
    id: &str,
    member: &str,
    render: Option<&RenderPolicy>,
) -> ContractResult<(Pol, Pol)> {
    let default = RenderPolicy::default();
    let p = render.unwrap_or(&default);
    // Ruby's XML mapping validator refuses `:as_empty` for render_nil.
    if matches!(&p.nil, RenderAction::AsEmpty)
        || matches!(&p.nil, RenderAction::Other(name) if name == "as_empty" || name == "empty")
    {
        return Err(refuse(
            id,
            ErrorReason::UnsupportedMapping,
            &member,
            ":as_empty is not supported for XML mappings. Use :as_blank instead to create blank XML elements.",
        ));
    }
    if !matches!(p.default, RenderAction::Absent | RenderAction::Boolean(_)) {
        return Err(refuse(
            id,
            ErrorReason::UnsupportedMapping,
            member,
            "render default must be boolean",
        ));
    }
    let lower = |action: &RenderAction, affirmative: Pol| -> ContractResult<Pol> {
        Ok(match action {
            RenderAction::Absent | RenderAction::Boolean(false) | RenderAction::Omit => Pol::Omit,
            RenderAction::Boolean(true) => affirmative,
            RenderAction::Nil | RenderAction::AsNil => Pol::AsNil,
            RenderAction::Blank | RenderAction::AsBlank => Pol::AsBlank,
            RenderAction::AsEmpty => Pol::AsEmpty,
            RenderAction::Other(name) if name == "as_empty" => Pol::AsEmpty,
            RenderAction::Other(name) => {
                return Err(refuse(
                    id,
                    ErrorReason::UnsupportedMapping,
                    member,
                    &format!("render policy {name:?} is not an XML render policy"),
                ))
            }
        })
    };
    Ok((lower(&p.nil, Pol::AsNil)?, lower(&p.empty, Pol::AsBlank)?))
}

fn policy(id: &str, field: &Field) -> ContractResult<(Pol, Pol)> {
    render_policies(id, &field.member, field.render.as_ref())
}

/// Element rule names (every declared spelling) claimed by the mapping; the
/// `map_all` raw remainder excludes them.
fn collect_element_names(rules: &[XmlRule], out: &mut Vec<String>) {
    for rule in rules {
        if matches!(rule.kind, XmlRuleKind::Sequence | XmlRuleKind::Choice) {
            if let Some(members) = &rule.members {
                collect_element_names(members, out);
            }
            continue;
        }
        if rule.kind == XmlRuleKind::Element {
            for name in rule.name.iter().flatten() {
                if !out.contains(name) {
                    out.push(name.clone());
                }
            }
        }
    }
}

fn model_ns(bundle: &Bundle, id: &str, target: &str, member: &str) -> ContractResult<Ns> {
    bundle
        .models
        .get(target)
        .and_then(|m| m.mappings.xml.as_ref())
        .map(|m| ns_of(&m.namespace))
        .ok_or_else(|| {
            refuse(
                id,
                ErrorReason::UnsupportedMapping,
                member,
                &format!("referenced model {target} has no xml mapping"),
            )
        })
}

fn flat_sequence(mapping: &XmlMapping, ordered: bool, imported_fields: bool) -> bool {
    let Some([group]) = mapping.sequence.as_deref() else {
        return false;
    };
    if group.kind != XmlRuleKind::Sequence
        || group.min.is_some()
        || group.max.is_some()
        || mapping
            .rules
            .iter()
            .any(|r| matches!(r.kind, XmlRuleKind::Sequence | XmlRuleKind::Choice))
    {
        return false;
    }
    let Some(members) = &group.members else {
        return false;
    };
    if members.is_empty()
        || members
            .iter()
            .any(|member| member.kind != XmlRuleKind::Element || member.name.is_none())
    {
        return false;
    }
    let mut elements = mapping
        .rules
        .iter()
        .filter(|rule| rule.kind == XmlRuleKind::Element)
        .peekable();
    if !imported_fields {
        return ordered || elements.peek().is_none() || elements.eq(members);
    }
    // Imported field mappings can appear only in the expanded sequence.
    // Direct mappings must retain their relative order within that sequence.
    let mut remaining = members.iter();
    ordered || elements.all(|element| remaining.any(|member| member == element))
}

fn seq_number(value: &NeutralValue) -> Option<u64> {
    match value {
        NeutralValue::Unsigned(v) => Some(*v),
        NeutralValue::Signed(v) => u64::try_from(*v).ok(),
        _ => None,
    }
}

fn seq_choice_bounds(rule: &XmlRule, id: &str, member: &str) -> ContractResult<(u64, Option<u64>)> {
    let min = match &rule.min {
        None => 1,
        Some(value) => seq_number(value).ok_or_else(|| {
            refuse(
                id,
                ErrorReason::UnsupportedMapping,
                member,
                "sequence choice minimum is not a non-negative integer",
            )
        })?,
    };
    let max = match &rule.max {
        None => Some(1),
        Some(NeutralValue::Null) => None,
        Some(value) => Some(seq_number(value).ok_or_else(|| {
            refuse(
                id,
                ErrorReason::UnsupportedMapping,
                member,
                "sequence choice maximum is not a non-negative integer",
            )
        })?),
    };
    Ok((min, max))
}

fn seq_member(
    model: &ModelDocument,
    rule: &XmlRule,
    choice: Option<usize>,
) -> Option<SeqMemberPlan> {
    let name = rule
        .name
        .as_ref()
        .and_then(|names| names.first().cloned())
        .unwrap_or_else(|| rule.to.clone());
    if name.is_empty() {
        return None;
    }
    let attribute_name = model.attributes.iter().find(|a| a.name == rule.to);
    let (collection, min, max) = match attribute_name.map(|a| &a.collection) {
        Some(Collection::Bounded { min, max, .. }) => (true, *min, *max),
        _ => (false, 0, None),
    };
    let required = attribute_name.is_some_and(|a| a.required);
    let attribute = if rule.to.is_empty() {
        name.clone()
    } else {
        rule.to.clone()
    };
    Some(SeqMemberPlan {
        name,
        attribute,
        choice,
        collection,
        min,
        max,
        required,
    })
}

fn seq_choice_members(
    model: &ModelDocument,
    group: &XmlRule,
    choice: usize,
    out: &mut Vec<SeqMemberPlan>,
) {
    let Some(members) = &group.members else {
        return;
    };
    for member in members {
        if matches!(member.kind, XmlRuleKind::Sequence | XmlRuleKind::Choice) {
            // Nested choice members flatten into the enclosing choice's
            // appearance check (Ruby's flat_attributes sees them together).
            seq_choice_members(model, member, choice, out);
        } else if let Some(plan) = seq_member(model, member, Some(choice)) {
            out.push(plan);
        }
    }
}

/// Ruby's sequence validation routes attributes declared in a model-level
/// choice through the choice's leading-run consumption instead of the plain
/// element/collection checks. Bound enforcement stays with generated model
/// validation (Ruby codecs defer validation), so these choices are marked
/// deferred and only consume their members.
fn plan_model_choice(group: &ModelChoiceGroup, plan: &mut SeqGroupPlan) {
    let choice = plan.choices.len();
    plan.choices.push(SeqChoicePlan {
        min: group.min,
        max: group.max,
        deferred: true,
    });
    for member in &group.members {
        match member {
            ModelChoiceMember::Attribute { attribute } => {
                for entry in plan.members.iter_mut() {
                    if entry.choice.is_none() && entry.attribute == *attribute {
                        entry.choice = Some(choice);
                    }
                }
            }
            ModelChoiceMember::Choice { choice: nested } => {
                plan_model_choice(nested, plan);
            }
        }
    }
}

fn sequence_plan(model: &ModelDocument, id: &str) -> ContractResult<Vec<SeqGroupPlan>> {
    let Some(mapping) = model.mappings.xml.as_ref() else {
        return Ok(Vec::new());
    };
    let mut groups: Vec<&XmlRule> = Vec::new();
    if let Some(sequence) = &mapping.sequence {
        groups.extend(sequence.iter());
    }
    for rule in &mapping.rules {
        if matches!(rule.kind, XmlRuleKind::Sequence | XmlRuleKind::Choice) {
            groups.push(rule);
        }
    }
    let mut plans = Vec::new();
    for group in groups {
        let mut plan = SeqGroupPlan {
            members: Vec::new(),
            choices: Vec::new(),
        };
        match group.kind {
            XmlRuleKind::Sequence => {
                if let Some(members) = &group.members {
                    for member in members {
                        match member.kind {
                            XmlRuleKind::Choice => {
                                let choice = plan.choices.len();
                                let (min, max) = seq_choice_bounds(member, id, &member.to)?;
                                plan.choices.push(SeqChoicePlan {
                                    min,
                                    max,
                                    deferred: false,
                                });
                                seq_choice_members(model, member, choice, &mut plan.members);
                            }
                            XmlRuleKind::Sequence => {
                                // Nested sequence blocks flatten into the
                                // outer sequence in declared order.
                                if let Some(nested) = &member.members {
                                    for element in nested {
                                        if let Some(entry) = seq_member(model, element, None) {
                                            plan.members.push(entry);
                                        }
                                    }
                                }
                            }
                            _ => {
                                if let Some(entry) = seq_member(model, member, None) {
                                    plan.members.push(entry);
                                }
                            }
                        }
                    }
                }
            }
            XmlRuleKind::Choice => {
                let choice = 0;
                let (min, max) = seq_choice_bounds(group, id, &group.to)?;
                plan.choices.push(SeqChoicePlan {
                    min,
                    max,
                    deferred: false,
                });
                seq_choice_members(model, group, choice, &mut plan.members);
            }
            _ => continue,
        }
        if let Some(choices) = &model.choices {
            for group in &choices.groups {
                plan_model_choice(group, &mut plan);
            }
        }
        if !plan.members.is_empty() {
            plans.push(plan);
        }
    }
    Ok(plans)
}

fn xml_member_names(rules: &[XmlRule], out: &mut Vec<String>) {
    for rule in rules {
        if matches!(rule.kind, XmlRuleKind::Sequence | XmlRuleKind::Choice) {
            if let Some(members) = &rule.members {
                xml_member_names(members, out);
            }
            continue;
        }
        let names: Vec<String> = match &rule.name {
            Some(names) if !names.is_empty() => names.clone(),
            _ if !rule.to.is_empty() => vec![rule.to.clone()],
            _ => Vec::new(),
        };
        for name in names {
            if !out.contains(&name) {
                out.push(name);
            }
        }
    }
}

fn union_plan(
    bundle: &Bundle,
    names: &BTreeMap<String, String>,
    id: &str,
    member: &str,
    ident: &str,
    attribute: &Attribute,
) -> ContractResult<Child> {
    let TypeRef::Union { members } = &attribute.value_type else {
        unreachable!("caller checks TypeRef::Union");
    };
    let union = format!("{}_{}_Union", names[id], ident);
    let mut planned = Vec::new();
    for (index, member_type) in members.iter().enumerate() {
        let (kind, model) = match member_type {
            TypeRef::Builtin { name } => match name {
                BuiltinType::String => {
                    if index + 1 != members.len() {
                        return Err(refuse(
                            id,
                            ErrorReason::InvalidDocument,
                            member,
                            "a universal catch-all type must be the last union member",
                        ));
                    }
                    (UnionKind::String, None)
                }
                BuiltinType::Integer => (UnionKind::Integer, None),
                BuiltinType::Float => (UnionKind::Float, None),
                BuiltinType::Decimal => (UnionKind::Decimal, None),
                BuiltinType::Boolean => (UnionKind::Boolean, None),
                _ => {
                    return Err(refuse(
                        id,
                        ErrorReason::UnsupportedType,
                        member,
                        "unsupported union member type in the generated XML codec",
                    ))
                }
            },
            TypeRef::Model { id: target } => {
                let target_name = names
                    .get(target)
                    .cloned()
                    .ok_or_else(|| refuse(id, ErrorReason::DanglingReference, member, target))?;
                let mapping = bundle
                    .models
                    .get(target)
                    .and_then(|model| model.mappings.xml.as_ref())
                    .ok_or_else(|| {
                        refuse(
                            id,
                            ErrorReason::UnsupportedMapping,
                            member,
                            &format!("union model member {target} has no xml mapping"),
                        )
                    })?;
                let mut field_names = Vec::new();
                xml_member_names(&mapping.rules, &mut field_names);
                if let Some(sequence) = &mapping.sequence {
                    xml_member_names(sequence, &mut field_names);
                }
                (UnionKind::Model, Some((target_name, field_names)))
            }
            _ => {
                return Err(refuse(
                    id,
                    ErrorReason::UnsupportedType,
                    member,
                    "union members must be scalar builtins or models",
                ))
            }
        };
        planned.push(UnionMemberPlan { kind, model });
    }
    Ok(Child::Union(UnionPlan {
        union,
        members: planned,
    }))
}

pub(super) fn plan(
    bundle: &Bundle,
    names: &BTreeMap<String, String>,
    bindings: &TypeBindings,
    id: &str,
) -> ContractResult<Plan> {
    let model = &bundle.models[id];
    let mapping = model
        .mappings
        .xml
        .as_ref()
        .expect("caller checks the xml mapping");
    let projection = compile_projection(bundle, id)?;
    let own = ns_of(&mapping.namespace);
    let mut pis = Vec::new();
    for pi in &mapping.processing_instructions {
        let attribute = model
            .attributes
            .iter()
            .find(|attribute| attribute.name == pi.to)
            .ok_or_else(|| {
                refuse(
                    id,
                    ErrorReason::DanglingReference,
                    &pi.to,
                    "processing instruction target attribute is not declared",
                )
            })?;
        let collection = matches!(attribute.collection, Collection::Bounded { .. });
        let shape_ok = if collection {
            matches!(
                attribute.value_type,
                TypeRef::Builtin {
                    name: BuiltinType::String
                }
            )
        } else {
            matches!(
                attribute.value_type,
                TypeRef::Builtin {
                    name: BuiltinType::Hash
                }
            )
        };
        if !shape_ok {
            return Err(refuse(
                id,
                ErrorReason::UnsupportedMapping,
                &pi.to,
                "processing instruction target must be a hash attribute or a string collection",
            ));
        }
        pis.push(PiPlan {
            target: pi.target.clone(),
            ident: member_identifier(&pi.to),
            collection,
        });
    }
    let mut writer_refusals = Vec::new();
    let raw = match &mapping.raw {
        None => None,
        Some(raw_mapping) => {
            let attribute = model
                .attributes
                .iter()
                .find(|attribute| attribute.name == raw_mapping.to)
                .ok_or_else(|| {
                    refuse(
                        id,
                        ErrorReason::DanglingReference,
                        &raw_mapping.to,
                        "raw mapping target attribute is not declared",
                    )
                })?;
            let is_string = matches!(
                attribute.value_type,
                TypeRef::Builtin {
                    name: BuiltinType::String
                }
            ) && matches!(attribute.collection, Collection::Scalar(_));
            if !is_string {
                return Err(refuse(
                    id,
                    ErrorReason::UnsupportedMapping,
                    &raw_mapping.to,
                    "raw mapping target must be a scalar string attribute",
                ));
            }
            let (nil, empty) =
                render_policies(id, &raw_mapping.to, raw_mapping.render.as_ref())?;
            if nil != Pol::Omit || empty != Pol::Omit {
                writer_refusals.push(format!(
                    "raw mapping {}: render policies other than omit are not implemented",
                    raw_mapping.to
                ));
            }
            let mut claimed = Vec::new();
            collect_element_names(&mapping.rules, &mut claimed);
            if let Some(sequence) = &mapping.sequence {
                collect_element_names(sequence, &mut claimed);
            }
            Some(RawPlan {
                member: raw_mapping.to.clone(),
                ident: member_identifier(&raw_mapping.to),
                claimed,
            })
        }
    };
    let schema_location = match &mapping.namespace {
        Namespace::Uri {
            uri,
            schema_location: Some(location),
            ..
        } if !location.is_empty() => Some(format!("{uri} {location}")),
        _ => None,
    };
    let mut out = Plan {
        id: id.into(),
        name: names[id].clone(),
        root: mapping.root.as_ref().map(|r| r.element.clone()),
        own: own.clone(),
        ordered: mapping.ordered == Some(true),
        mixed: mapping.mixed_content == Some(true)
            || mapping.root.as_ref().is_some_and(|r| r.mixed == Some(true)),
        tokens: model.ordered_content.is_some(),
        sort: crate::generator::has_collection_sort(bundle),
        simple_sequence: flat_sequence(mapping, model.ordered_content.is_some(), true),
        initialize_missing_sequence_collections: flat_sequence(
            mapping,
            model.ordered_content.is_some(),
            false,
        ),
        attrs: Vec::new(),
        elems: Vec::new(),
        content: None,
        hooked: bundle_has_xml_hooks(bundle),
        any: None,
        schema_location,
        pis,
        raw,
        writer_refusals: Vec::new(),
        sequence: sequence_plan(model, id)?,
    };
    let mut pos = 0usize;
    for op in &projection.operations {
        match op {
            Operation::Sequence(_) if out.simple_sequence => {}
            Operation::Sequence(_) | Operation::Choice(_) => out
                .writer_refusals
                .push("the sequence compositor is not written by this emitter".into()),
            Operation::Field(field) => {
                field_plan(bundle, names, bindings, id, &own, (field, pos), &mut out)?;
                pos += 1;
            }
            _ => {}
        }
    }
    Ok(out)
}

fn field_plan(
    bundle: &Bundle,
    names: &BTreeMap<String, String>,
    bindings: &TypeBindings,
    id: &str,
    own: &Ns,
    (field, pos): (&Field, usize),
    out: &mut Plan,
) -> ContractResult<()> {
    let collection = matches!(field.attribute.collection, Collection::Bounded { .. });
    let only = field.member.is_empty() && field.custom.is_some();
    let ident = if only {
        String::new()
    } else {
        member_identifier(&field.member)
    };
    let first = field.aliases.first().cloned().unwrap_or_default();
    let (nil, empty) = policy(id, field)?;
    for hook in field.custom.iter().flat_map(|c| [&c.to, &c.from]).flatten() {
        if crate::codecs::RUST_KEYWORDS.contains(&hook.as_str()) {
            return Err(refuse(
                id,
                ErrorReason::UnsupportedMapping,
                &field.member,
                &format!("hook name {hook} is a Rust keyword"),
            ));
        }
    }
    let default_true = field
        .render
        .as_ref()
        .is_some_and(|r| matches!(r.default, RenderAction::Boolean(true)));
    let suppress = match (&field.attribute.default, default_true) {
        (DefaultValue::Present(v), false) if !collection => Some(
            serde_json::to_string(&crate::generator::wire_default(&field.attribute, v)).unwrap(),
        ),
        _ => None,
    };
    let hooks = Hooks {
        read: field.custom.as_ref().and_then(|c| c.from.clone()),
        write: field.custom.as_ref().and_then(|c| c.to.clone()),
        only,
        element: field.kind == XmlRuleKind::Element,
        pos,
        suppress,
    };
    match field.kind {
        XmlRuleKind::Content => {
            if out.content.is_some() {
                return Err(refuse(
                    id,
                    ErrorReason::UnsupportedMapping,
                    &field.member,
                    "several content rules",
                ));
            }
            out.content = Some(ContentPlan {
                hooks: hooks.clone(),
                member: field.member.clone(),
                ident,
                collection,
                cdata: field.cdata,
                kind: scalar_kind(bundle, bindings, id, &field.attribute)?,
            });
        }
        XmlRuleKind::AnyAttribute => {
            out.any = Some((field.member.clone(), ident));
        }
        XmlRuleKind::Attribute => {
            if collection {
                return Err(refuse(
                    id,
                    ErrorReason::UnsupportedMapping,
                    &field.member,
                    "a collection cannot be one XML attribute",
                ));
            }
            let kind = scalar_kind(bundle, bindings, id, &field.attribute)?;
            let (accept, outns) = match &field.namespace {
                Namespace::Uri { uri, prefix, .. } => (
                    accept_list(&[Some(uri)]),
                    Some((uri.clone(), field.prefix.clone().or(prefix.clone()))),
                ),
                _ => (accept_list(&[None]), None),
            };
            if let Some((uri, None)) = &outns {
                out.writer_refusals.push(format!(
                    "attribute {first} is in namespace {uri} but declares no prefix"
                ));
            }
            out.attrs.push(AttrPlan {
                hooks: hooks.clone(),
                member: field.member.clone(),
                ident,
                names: field.aliases.clone(),
                accept,
                out: outns,
                kind,
                nil,
                empty,
            });
        }
        XmlRuleKind::Element => {
            let attribute = &field.attribute;
            let target = attribute.reference.clone().or(match &attribute.value_type {
                TypeRef::Model { id } => Some(id.clone()),
                _ => None,
            });
            let hash_attribute = !collection
                && field.discriminator.is_none()
                && matches!(
                    attribute.value_type,
                    TypeRef::Builtin {
                        name: BuiltinType::Hash
                    }
                )
                && attribute.reference.is_none();
            if let Some(raw) = field.raw {
                let is_string = matches!(
                    attribute.value_type,
                    TypeRef::Builtin {
                        name: BuiltinType::String
                    }
                );
                if !is_string {
                    return Err(refuse(
                        id,
                        ErrorReason::UnsupportedMapping,
                        &field.member,
                        "raw rules require a string attribute",
                    ));
                }
                let _ = raw;
            }
            let (child, target_ns) = if let Some(raw) = field.raw {
                (Child::Raw(raw), own.clone())
            } else if hash_attribute {
                (Child::Hash, own.clone())
            } else {
                match &target {
                    Some(target) => {
                        let tns = model_ns(bundle, id, target, &field.member)?;
                        let base = names.get(target).cloned().ok_or_else(|| {
                            refuse(id, ErrorReason::DanglingReference, &field.member, target)
                        })?;
                        match &field.discriminator {
                            None => (Child::Model(base), tns),
                            Some(d) => {
                                let rule = bundle.models[target]
                                .mappings
                                .xml
                                .as_ref()
                                .and_then(|m| {
                                    m.rules.iter().find(|r| {
                                        r.kind == XmlRuleKind::Attribute && r.to == d.attribute
                                    })
                                })
                                .filter(|r| r.name.is_some())
                                .ok_or_else(|| {
                                    refuse(
                                        id,
                                        ErrorReason::UnsupportedMapping,
                                        &field.member,
                                        &format!(
                                            "discriminator attribute {} has no xml attribute rule on {target}",
                                            d.attribute
                                        ),
                                    )
                                })?;
                                let dns = ns_of(&rule.namespace);
                                let mut cases = Vec::new();
                                for (tag, case) in &d.cases {
                                    bundle.models[case].mappings.xml.as_ref().ok_or_else(|| {
                                        refuse(
                                            id,
                                            ErrorReason::UnsupportedMapping,
                                            &field.member,
                                            &format!(
                                                "discriminator case {case} has no xml mapping"
                                            ),
                                        )
                                    })?;
                                    cases.push((tag.clone(), names[case].clone()));
                                }
                                (
                                    Child::Poly {
                                        base,
                                        union: format!("{}_{ident}_Union", names[id]),
                                        names: rule.name.clone().unwrap_or_default(),
                                        accept: accept_list(&[dns.as_ref().map(|n| n.0.as_str())]),
                                        attribute: d.attribute.clone(),
                                        cases,
                                    },
                                    tns,
                                )
                            }
                        }
                    }
                    None if matches!(attribute.value_type, TypeRef::Union { .. })
                        && field.discriminator.is_none() =>
                    {
                        let union =
                            union_plan(bundle, names, id, &field.member, &ident, attribute)?;
                        (union, own.clone())
                    }
                    None => (
                        Child::Scalar(scalar_kind(bundle, bindings, id, attribute)?),
                        own.clone(),
                    ),
                }
            };
            let (accept, outns) = match &field.namespace {
                Namespace::Uri { uri, prefix, .. } => (
                    accept_list(&[Some(uri)]),
                    Some((uri.clone(), field.prefix.clone().or(prefix.clone()))),
                ),
                Namespace::Unqualified => (accept_list(&[None]), None),
                Namespace::Inherit => match &target_ns {
                    None => (accept_list(&[None]), None),
                    Some((uri, _)) => (accept_list(&[Some(uri), None]), target_ns.clone()),
                },
            };
            // Match native flat-sequence occurrence semantics for repeatable members.
            let repeated_sequence = out.initialize_missing_sequence_collections
                && collection
                && nil == Pol::Omit
                && empty == Pol::AsEmpty;
            out.elems.push(ElemPlan {
                hooks,
                member: field.member.clone(),
                ident,
                names: field.aliases.clone(),
                accept,
                out: outns,
                collection,
                absent_list: repeated_sequence
                    && matches!(field.attribute.default, DefaultValue::Absent),
                any_ns: field.raw == Some(XmlRawMode::Element)
                    && !matches!(field.namespace, Namespace::Uri { .. }),
                unprefixed_accept: if field.namespace == Namespace::Unqualified {
                    accept_list(&[own.as_ref().map(|(uri, _)| uri.as_str())])
                } else {
                    Vec::new()
                },
                child,
                cdata: field.cdata,
                nil,
                empty,
                skip_empty_collection: repeated_sequence,
                when: field
                    .when_attribute
                    .iter()
                    .map(|(name, value)| (name.clone(), value.clone()))
                    .collect(),
                raise: field.unmatched.is_raise(),
            });
        }
        _ => {}
    }
    Ok(())
}

fn nullable(child: &Child) -> bool {
    matches!(child, Child::Scalar(k) if *k != Kind::Str)
}

fn is_scalar_child(child: &Child) -> bool {
    matches!(child, Child::Scalar(_) | Child::Union(_))
}

fn present(expr: &str) -> String {
    format!("match {expr} {{ Some(v) => Presence::Value(v), None => Presence::Null }}")
}

fn push(ident: &str, value: &str) -> String {
    format!("match &mut m.{ident} {{ Presence::Value(list) => list.push({value}), other => *other = Presence::Value(vec![{value}]) }}")
}

/// The reader for one model: a `const` rule table and a typed element reader.
pub(super) fn emit_reader(out: &mut String, p: &Plan) {
    // Each element rule reads through its own non-inlined helper, so the
    // recursive `read_*_el` frame stays small in unoptimised builds.
    let mut field_helpers = String::new();
    let (id, name) = (q(&p.id), &p.name);
    let (g, cp, ca) = (gen(p.hooked), cxp(p.hooked), cxa(p.hooked));
    emit_hook_trait(out, p);
    let attrs: String = p
        .attrs
        .iter()
        .map(|a| {
            format!(
                "rt::AttrRule {{ to: {}, names: {}, ns: {} }}, ",
                q(&a.member),
                str_list(&a.names),
                str_list(&a.accept)
            )
        })
        .collect();
    let elems: String = p
        .elems
        .iter()
        .map(|e| {
            let when = e
                .when
                .iter()
                .map(|(name, value)| format!("({}, {})", q(name), q(value)))
                .collect::<Vec<_>>()
                .join(", ");
            format!(
                "rt::ElemRule {{ to: {}, names: {}, ns: {}, unprefixed_ns: {}, collection: {}, nullable: {}, scalar: {}, cdata: {}, any_ns: {}, when: &[{when}], raise: {} }}, ",
                q(&e.member),
                str_list(&e.names),
                str_list(&e.accept),
                str_list(&e.unprefixed_accept),
                e.collection || e.hooks.only,
                nullable(&e.child),
                is_scalar_child(&e.child),
                e.cdata,
                e.any_ns,
                e.raise
            )
        })
        .collect();
    let content = p.content.as_ref().map_or("None".into(), |c| {
        format!(
            "Some(rt::ContentRule {{ to: {}, collection: {}, cdata: {} }})",
            q(&c.member),
            c.collection,
            c.cdata
        )
    });
    let raw_rule = p.raw.as_ref().map_or("None".to_string(), |raw| {
        format!(
            "Some(rt::RawRule {{ to: {}, claimed: &[{}] }})",
            q(&raw.member),
            raw.claimed
                .iter()
                .map(|name| q(name))
                .collect::<Vec<_>>()
                .join(", ")
        )
    });
    writeln!(
        out,
        "const RS_{name}: rt::ModelSpec = rt::ModelSpec {{ id: {id}, ordered: {}, mixed: {}, tokens: {}, attrs: &[{attrs}], elems: &[{elems}], content: {content}, any: {}, sequence: {}, raw: {raw_rule} }};",
        p.ordered, p.mixed, p.tokens, p.any.is_some(), !p.sequence.is_empty()
    )
    .unwrap();
    if !p.sequence.is_empty() {
        let groups: Vec<String> = p
            .sequence
            .iter()
            .map(|group| {
                let members: Vec<String> = group
                    .members
                    .iter()
                    .map(|member| {
                        let choice = member
                            .choice
                            .map_or_else(|| "rt::NO_CHOICE".to_string(), |c| c.to_string());
                        let max = match member.max {
                            Some(max) => format!("Some({max})"),
                            None => "None".to_string(),
                        };
                        format!(
                            "rt::SeqMember {{ name: {}, attribute: {}, choice: {choice}, collection: {}, min: {}, max: {max}, required: {} }}",
                            q(&member.name),
                            q(&member.attribute),
                            member.collection,
                            member.min,
                            member.required
                        )
                    })
                    .collect();
                let choices: Vec<String> = group
                    .choices
                    .iter()
                    .map(|choice| {
                        let max = match choice.max {
                            Some(max) => format!("Some({max})"),
                            None => "None".to_string(),
                        };
                        format!(
                            "rt::SeqChoice {{ min: {}, max: {max}, deferred: {} }}",
                            choice.min, choice.deferred
                        )
                    })
                    .collect();
                format!(
                    "rt::SequenceSpec {{ members: &[{}], choices: &[{}] }}",
                    members.join(", "),
                    choices.join(", ")
                )
            })
            .collect();
        writeln!(
            out,
            "const SQ_{name}: &[rt::SequenceSpec] = &[{}];",
            groups.join(", ")
        )
        .unwrap();
    }
    writeln!(
        out,
        "fn read_{name}_el{g}(doc: &rt::Doc, ord: usize, loc: &str{cp}) -> ContractResult<Box<{name}>> {{\n let s = rt::scan(doc, ord, &RS_{name}, loc)?;\n let mut m = boxed_default::<{name}>();"
    )
    .unwrap();
    for (i, a) in p.attrs.iter().enumerate() {
        let first = q(&a.names[0]);
        if let Some(call) = read_hook(p, &a.hooks, "raw.as_str()", "&at_loc", &first) {
            writeln!(out,
                " if let Some(raw) = &s.attrs[{i}] {{ let at_loc = format!(\"{{loc}}/@{{}}\", {first}); {call} }}").unwrap();
            continue;
        }
        let value = present(&a.kind.decode("ord", "raw"));
        writeln!(out,
            " if let Some(raw) = &s.attrs[{i}] {{ let at_loc = format!(\"{{loc}}/@{{}}\", {first}); let at = rt::Where {{ id: {id}, attribute: {}, rule: {first}, loc: &at_loc }}; m.{} = {value}; }}",
            q(&a.member), a.ident).unwrap();
    }
    if !p.elems.is_empty() {
        let entries = (0..p.elems.len())
            .map(|index| format!("__lml_xml_read_{name}_{index}"))
            .collect::<Vec<_>>()
            .join(", ");
        if p.hooked {
            out.push_str(" for hit in &s.elems { match hit.rule {\n");
            for i in 0..p.elems.len() {
                writeln!(
                    out,
                    "{i} => __lml_xml_read_{name}_{i}(m.as_mut(), doc, hit, &s.counts{ca})?,"
                )
                .unwrap();
            }
            out.push_str("_ => {} } }\n");
        } else {
            writeln!(out, " const READ_FIELDS: &[fn(&mut {name}, &rt::Doc, &rt::ElemHit, &[usize]) -> ContractResult<()>] = &[{entries}];\n for hit in &s.elems {{ if let Some(read) = READ_FIELDS.get(hit.rule) {{ read(m.as_mut(), doc, hit, &s.counts)?; }} }}").unwrap();
        }
        for (i, e) in p.elems.iter().enumerate() {
            let first = q(&e.names[0]);
            let at = format!(
                "let at = rt::Where {{ id: {id}, attribute: {}, rule: {first}, loc: &hit.loc }};",
                q(&e.member)
            );
            let (prelude, value, optional) = match &e.child {
                Child::Scalar(k) => (at.clone(), k.decode("hit.ord", "&text"), true),
                Child::Union(_) => (
                    at.clone(),
                    format!("__lml_xml_read_{name}_{i}_union(doc, hit, &at{ca})?"),
                    true,
                ),
                Child::Raw(mode) => {
                    let call = match mode {
                        XmlRawMode::Element => format!("doc.raw_outer({id}, hit.ord)?"),
                        XmlRawMode::Content => format!("doc.raw_inner({id}, hit.ord)?"),
                    };
                    (at.clone(), call, false)
                }
                Child::Hash => (
                    at.clone(),
                    "xml_hash_node(doc.element_hash_node(hit.ord), &at)?".into(),
                    false,
                ),
                Child::Model(n) => (
                    String::new(),
                    format!("read_{n}_el(doc, hit.ord, &hit.loc{ca})?"),
                    false,
                ),
                Child::Poly {
                    base,
                    union,
                    names,
                    accept,
                    attribute,
                    cases,
                } => {
                    let mut arms = String::new();
                    for (index, (tag, case)) in cases.iter().enumerate() {
                        arms += &format!(
                            "Some({}) => {union}::Case{index}(read_{case}_el(doc, hit.ord, &hit.loc{ca})?), ",
                            q(tag)
                        );
                    }
                    // An absent tag reads as the base type, which the union can only
                    // hold through the case that maps to it.
                    if let Some(index) = cases.iter().position(|(_, case)| case == base) {
                        arms += &format!(
                            "None => {union}::Case{index}(read_{base}_el(doc, hit.ord, &hit.loc{ca})?), "
                        );
                    }
                    let dloc = format!(
                        "let dloc = format!(\"{{}}/@{{}}\", hit.loc, {});",
                        q(&names[0])
                    );
                    let _ = attribute;
                    (
                        format!("{at} {dloc}"),
                        format!(
                            "{{ let tag = rt::discriminator(doc, hit.ord, {}, {}); let v: {union} = match tag.as_deref() {{ {arms}other => return Err(rt::unknown_discriminator(&rt::Where {{ id: {id}, attribute: {}, rule: {first}, loc: &dloc }}, other.unwrap_or(\"\"))) }}; v }}",
                            str_list(names),
                            str_list(accept),
                            q(&e.member)
                        ),
                        false,
                    )
                }
            };
            if let Some(call) = read_hook(
                p,
                &e.hooks,
                "&rt::XmlElement::new(doc, hit.ord)",
                "&hit.loc",
                &first,
            ) {
                writeln!(field_helpers, "#[allow(unused_variables)]\n#[inline(never)]\nfn __lml_xml_read_{name}_{i}{g}(mut m: &mut {name}, doc: &rt::Doc, hit: &rt::ElemHit, _counts: &[usize]{cp}) -> ContractResult<()> {{ {call} Ok(()) }}").unwrap();
                continue;
            }
            let body = match (e.collection, optional) {
                (false, true) => format!("m.{} = {};", e.ident, present(&value)),
                (false, false) => format!("m.{} = Presence::Value({value});", e.ident),
                (true, true) => format!("if let Some(v) = {value} {{ {} }}", push(&e.ident, "v")),
                (true, false) => format!("let v = {value}; {}", push(&e.ident, "v")),
            };
            // A scalar leaf reads through the source's CDATA/ordinary-text rules; nil leaves the member unset.
            let body = if matches!(e.child, Child::Scalar(_)) {
                let nil = if e.collection {
                    "if _counts[HIT_RULE] > 1 { return Err(rt::nil_item(&at)); }"
                } else {
                    ""
                };
                format!(
                    "match doc.leaf_texts(hit.ord, {}, _counts[{i}] > 1) {{ Some(items) => {{ for text in items {{ {body} }} }} None => {{ {} }} }}",
                    e.cdata,
                    nil.replace("HIT_RULE", &i.to_string())
                )
            } else {
                body
            };
            writeln!(field_helpers, "#[allow(unused_variables)]\n#[inline(never)]\nfn __lml_xml_read_{name}_{i}{g}(m: &mut {name}, doc: &rt::Doc, hit: &rt::ElemHit, _counts: &[usize]{cp}) -> ContractResult<()> {{\n {prelude} {body}\n Ok(()) }}").unwrap();
            if let Child::Union(union) = &e.child {
                let mut arms = String::new();
                for (index, member) in union.members.iter().enumerate() {
                    let variant = format!("{}::Case{index}", union.union);
                    match member.kind {
                        UnionKind::String => {
                            arms += &format!("if matched.is_none() {{ matched = Some({variant}(text.clone())); }}\n");
                        }
                        UnionKind::Integer => {
                            arms += &format!("if matched.is_none() {{ if let Some(v)=rt::union_scalar_integer(&text) {{ matched = Some({variant}(ExactInteger::parse(&v).map_err(|e| rt::fail(ErrorReason::InvalidDocument, {id}, Some({}), Some({first}), &at.loc, e))?)); }} }}\n", q(&e.member));
                        }
                        UnionKind::Float => {
                            arms += &format!("if matched.is_none() {{ if let Some(f)=rt::union_scalar_float(&text) {{ matched = Some({variant}(PortableFloat::new(f).map_err(|e| rt::fail(ErrorReason::InvalidDocument, {id}, Some({}), Some({first}), &at.loc, e))?)); }} }}\n", q(&e.member));
                        }
                        UnionKind::Decimal => {
                            arms += &format!("if matched.is_none() {{ if let Some(f)=rt::union_scalar_float(&text) {{ let trimmed=text.trim(); if let Ok(v)=ExactDecimal::parse(trimmed) {{ matched=Some({variant}(v)); }} else if let Ok(v)=ExactDecimal::parse(&format!(\"{{f}}\")) {{ matched=Some({variant}(v)); }} }} }}\n");
                        }
                        UnionKind::Boolean => {
                            arms += &format!("if matched.is_none() {{ if let Some(b)=rt::union_scalar_bool(&text) {{ matched = Some({variant}(b)); }} }}\n");
                        }
                        UnionKind::Model => {
                            let (target, field_names) =
                                member.model.as_ref().expect("model member names");
                            let names_list = format!(
                                "&[{}]",
                                field_names
                                    .iter()
                                    .map(|n| q(n))
                                    .collect::<Vec<_>>()
                                    .join(", ")
                            );
                            arms += &format!("if matched.is_none() && rt::union_covers(&keys, {names_list}) {{ matched = Some({variant}(read_{target}_el(doc, hit.ord, &hit.loc{ca})?)); }}\n");
                        }
                    }
                }
                // Widest model member fallback (earliest declared wins ties).
                let mut widest = String::from("if matched.is_none() && !keys.is_empty() { let mut best: Option<(usize,u64)>=None;\n");
                for (index, member) in union.members.iter().enumerate() {
                    if member.kind == UnionKind::Model {
                        let (_, field_names) = member.model.as_ref().expect("model member names");
                        let names_list = format!(
                            "&[{}]",
                            field_names
                                .iter()
                                .map(|n| q(n))
                                .collect::<Vec<_>>()
                                .join(", ")
                        );
                        widest += &format!("{{ let count=rt::union_count(&keys, {names_list}); if count>0 && best.is_none_or(|(_, b)| count>b) {{ best=Some(({index},count)); }} }}\n");
                    }
                }
                widest += "matched = match best {";
                for (index, member) in union.members.iter().enumerate() {
                    if member.kind == UnionKind::Model {
                        let (target, _) = member.model.as_ref().expect("model member names");
                        widest += &format!("Some(({index},_)) => Some({}::Case{index}(read_{target}_el(doc, hit.ord, &hit.loc{ca})?)), ", union.union);
                    }
                }
                widest += "_ => None }; }\n";
                writeln!(field_helpers, "#[allow(unused_variables)]\n#[inline(never)]\nfn __lml_xml_read_{name}_{i}_union{g}(doc: &rt::Doc, hit: &rt::ElemHit, at: &rt::Where<'_>{cp}) -> ContractResult<Option<{}>> {{\n let keys=rt::union_keys(doc, hit.ord); let text=doc.text_of(hit.ord); let mut matched: Option<{}>=None;\n{arms}{widest} Ok(matched)\n}}", union.union, union.union).unwrap();
            }
        }
    }
    for e in p.elems.iter().filter(|e| e.absent_list) {
        let field = &e.ident;
        writeln!(out, " if matches!(m.{field}, Presence::Absent) {{ m.{field} = Presence::Value(Vec::new()); }}").unwrap();
    }
    if let Some(c) = p
        .content
        .as_ref()
        .filter(|c| read_hook(p, &c.hooks, "s.content_text.as_str()", "loc", "\"\"").is_some())
    {
        let call = read_hook(p, &c.hooks, "s.content_text.as_str()", "loc", "\"\"").unwrap();
        writeln!(out, " if !s.content_text.is_empty() {{ {call} }}").unwrap();
    } else if let Some(c) = &p.content {
        let at = format!(
            "let at = rt::Where {{ id: {id}, attribute: {}, rule: {}, loc }};",
            q(&c.member),
            q(&c.member)
        );
        if c.collection {
            let decode = c.kind.decode("ord", "t");
            writeln!(out, " if !s.content_list.is_empty() {{ {at} let mut list = Vec::new(); for t in &s.content_list {{ if let Some(v) = {decode} {{ list.push(v); }} }} m.{} = Presence::Value(list); }}", c.ident).unwrap();
        } else {
            let value = present(&c.kind.decode("ord", "&s.content_text"));
            writeln!(
                out,
                " if !s.content_unset {{ {at} m.{} = {value}; }}",
                c.ident
            )
            .unwrap();
        }
    }
    if let Some((_, ident)) = &p.any {
        writeln!(out, " if !s.any.is_empty() {{ m.{ident} = Presence::Value(NeutralHash::from_string_pairs(s.any)); }}").unwrap();
    }
    if let Some(raw) = &p.raw {
        let ident = &raw.ident;
        writeln!(
            out,
            " if let Some(raw) = s.raw {{ m.{ident} = Presence::Value(raw); }}"
        )
        .unwrap();
    }
    if p.tokens {
        writeln!(
            out,
            " m.__lml_content = Presence::Value(model_tokens(&s.tokens));"
        )
        .unwrap();
    }
    if !p.sequence.is_empty() {
        writeln!(
            out,
            " if !s.order.is_empty() {{ let at = rt::Where {{ id: {id}, attribute: \"\", rule: \"\", loc }}; rt::check_sequence(&s.order, SQ_{name}, &at)?; }}"
        )
        .unwrap();
    }
    out.push_str(" Ok(m)\n}\n");
    out.push_str(&field_helpers);
    let root = p
        .root
        .as_ref()
        .map_or("None".to_string(), |r| format!("Some({})", q(r)));
    // A namespaced model also accepts a root with no namespace, read as if it applied (Ruby does);
    // any other namespace is refused.
    let own = p.own.as_ref().map(|n| n.0.as_str());
    let accept = str_list(&accept_list(&if own.is_some() {
        vec![own, None]
    } else {
        vec![own]
    }));
    let (mutable, sort) = if p.sort {
        ("mut ", "m.__lml_sort_collections();")
    } else if p.pis.is_empty() {
        ("", "")
    } else {
        ("mut ", "")
    };
    let validate = "m.validate_shape().map_err(|e| rt::fail(ErrorReason::InvalidDocument, e.model_id, (!e.attribute.is_empty()).then_some(e.attribute), None, \"/input\", e.reason))?;";
    let pi_call = if p.pis.is_empty() {
        String::new()
    } else {
        format!(" __lml_xml_read_{name}_pis(&doc, m.as_mut())?;")
    };
    if !p.pis.is_empty() {
        writeln!(
            out,
            "fn __lml_xml_read_{name}_pis(doc: &rt::Doc, m: &mut {name}) -> ContractResult<()> {{\n let pis = doc.document_pis();"
        )
        .unwrap();
        for pi in &p.pis {
            let target = q(&pi.target);
            let ident = &pi.ident;
            if pi.collection {
                writeln!(
                    out,
                    " {{ let mut values = Vec::new(); for (target, data) in &pis {{ if target == {target} {{ values.push(data.clone()); }} }} if !values.is_empty() {{ m.{ident} = Presence::Value(values); }} }}"
                )
                .unwrap();
            } else {
                writeln!(
                    out,
                    " {{ let mut pairs: Vec<(String, String)> = Vec::new(); for (target, data) in &pis {{ if target == {target} {{ for (key, value) in rt::parse_pseudo_attributes(data) {{ match pairs.iter_mut().find(|(existing, _)| *existing == key) {{ Some(entry) => entry.1 = value, None => pairs.push((key, value)), }} }} }} }} if !pairs.is_empty() {{ m.{ident} = Presence::Value(NeutralHash::from_string_pairs(pairs)); }} }}"
                )
                .unwrap();
            }
        }
        out.push_str(" Ok(())\n}\n");
    }
    let schema_location_mapped = p.attrs.iter().any(|a| {
        a.names
            .iter()
            .any(|name| name == "schemaLocation" || name == "xsi:schemaLocation")
    });
    let clear_schema = if schema_location_mapped {
        " state.schema_location = None;"
    } else {
        ""
    };
    let state_mut = if schema_location_mapped { "mut " } else { "" };
    let entry = if p.hooked {
        format!(
            "pub fn read_{name}_xml(input: &[u8]) -> ContractResult<{name}> {{\n read_{name}_xml_with(input, &NoXmlHooks, &mut ())\n}}\npub fn read_{name}_xml_with<S, H: XmlHooks<S>>(input: &[u8], hooks: &H, state: &mut S) -> ContractResult<{name}> {{\n let mut cx = XmlCx {{ hooks, state }};\n let doc = rt::parse({id}, input)?;\n doc.check_root({id}, {root}, {accept})?;\n let loc = format!(\"/{{}}\", doc.root_local());\n let {mutable}m = read_{name}_el(&doc, 0, &loc, &mut cx)?;{pi_call}\n {sort}{validate}\n Ok(*m)\n}}\npub fn read_{name}_xml_with_document(input: &[u8]) -> ContractResult<({name}, rt::XmlDocumentState)> {{\n read_{name}_xml_with_document_using(input, &NoXmlHooks, &mut ())\n}}\npub fn read_{name}_xml_with_document_using<S, H: XmlHooks<S>>(input: &[u8], hooks: &H, state: &mut S) -> ContractResult<({name}, rt::XmlDocumentState)> {{\n let mut cx = XmlCx {{ hooks, state }};\n let doc = rt::parse({id}, input)?;\n doc.check_root({id}, {root}, {accept})?;\n let loc = format!(\"/{{}}\", doc.root_local());\n let {mutable}m = read_{name}_el(&doc, 0, &loc, &mut cx)?;{pi_call}\n {sort}{validate}\n let {state_mut}state = doc.document_state();{clear_schema}\n Ok((*m, state))\n}}"
        )
    } else {
        format!(
            "pub fn read_{name}_xml(input: &[u8]) -> ContractResult<{name}> {{\n let doc = rt::parse({id}, input)?;\n doc.check_root({id}, {root}, {accept})?;\n let loc = format!(\"/{{}}\", doc.root_local());\n let {mutable}m = read_{name}_el(&doc, 0, &loc)?;{pi_call}\n {sort}{validate}\n Ok(*m)\n}}\npub fn read_{name}_xml_with_document(input: &[u8]) -> ContractResult<({name}, rt::XmlDocumentState)> {{\n let doc = rt::parse({id}, input)?;\n doc.check_root({id}, {root}, {accept})?;\n let loc = format!(\"/{{}}\", doc.root_local());\n let {mutable}m = read_{name}_el(&doc, 0, &loc)?;{pi_call}\n {sort}{validate}\n let {state_mut}state = doc.document_state();{clear_schema}\n Ok((*m, state))\n}}"
        )
    };
    writeln!(out, "{entry}").unwrap();
}

/// The call that hands a scanned value to the rule's handwritten READ hook, or the named failure for a
/// hook-only rule with no read direction. None: an ordinary rule decoded by the generated code.
fn read_hook(p: &Plan, h: &Hooks, value: &str, loc: &str, rule: &str) -> Option<String> {
    let id = q(&p.id);
    match (&h.read, h.only) {
        (Some(hook), _) => Some(format!(
            "<H as {}XmlHooks<S>>::{hook}(cx.hooks, &mut m, {value}, cx.state)?;",
            p.name
        )),
        (None, true) => Some(format!(
            "return Err(rt::fail(ErrorReason::CustomSerialization, {id}, None, Some({rule}), {loc}, \"no read hook is declared for this rule\"));"
        )),
        (None, false) => None,
    }
}

/// The failing-stub trait of one model's XML hooks (READ `(model, value, state)`, WRITE
/// `(model, parent, state)`), declared once per hook name.
fn emit_hook_trait(out: &mut String, p: &Plan) {
    let hooks: Vec<&Hooks> = p
        .attrs
        .iter()
        .map(|a| &a.hooks)
        .chain(p.elems.iter().map(|e| &e.hooks))
        .chain(p.content.iter().map(|c| &c.hooks))
        .collect();
    let mut seen: Vec<&str> = Vec::new();
    let (id, name) = (q(&p.id), &p.name);
    let mut methods = String::new();
    for h in hooks {
        if let Some(hook) = &h.read {
            if !seen.contains(&hook.as_str()) {
                seen.push(hook);
                let value = if h.element {
                    "&rt::XmlElement<'_>"
                } else {
                    "&str"
                };
                writeln!(methods, "/// READ hook (model, parsed value, state): runs only when a read reaches its rule, before validation, with\n/// mutable declared data. An element rule receives the parsed element; attribute and content rules the text.\nfn {hook}(&self, _model: &mut {name}, _value: {value}, _state: &mut S) -> ContractResult<()> {{ Err(rt::fail(ErrorReason::CustomSerialization, {id}, None, Some({}), \"/\", \"the handwritten read hook {hook} is not implemented\")) }}", q(hook)).unwrap();
            }
        }
        if let Some(hook) = &h.write {
            if !seen.contains(&hook.as_str()) {
                seen.push(hook);
                writeln!(methods, "/// WRITE hook (model, parent element, state): writes the rule's whole output into `parent`.\nfn {hook}(&self, _model: &{name}, _parent: &mut rt::XmlParent, _state: &mut S) -> ContractResult<()> {{ Err(rt::fail(ErrorReason::CustomSerialization, {id}, None, Some({}), \"/\", \"the handwritten write hook {hook} is not implemented\")) }}", q(hook)).unwrap();
            }
        }
    }
    if !seen.is_empty() {
        writeln!(out, "pub trait {name}XmlHooks<S> {{\n{methods}}}").unwrap();
    }
}
