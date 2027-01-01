//! Static Rust source emission. Schemas are data; only caller-supplied bindings
//! may name external Rust types. No grammar is interpreted at runtime.
pub(crate) mod model_choices;
pub(crate) mod named_values;
use crate::contracts::*;
use model_choices::{choice_attribute, compile_model_choices};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

#[derive(Default)]
pub struct RustEmitter;
fn error(reason: ErrorReason, id: &str, field: &str, detail: &str) -> Box<ContractError> {
    Box::new(ContractError {
        reason,
        model_id: Some(id.into()),
        attribute: (!field.is_empty()).then(|| field.into()),
        format: None,
        rule: None,
        location: format!(
            "/models/{}/attributes/{}",
            id.replace('~', "~0").replace('/', "~1"),
            field.replace('~', "~0").replace('/', "~1")
        ),
        klass: None,
        detail: Some(detail.into()),
    })
}
fn quote(s: &str) -> String {
    format!("{s:?}")
}
/// Deterministic Rust member identifier. Emitters must still reject collisions
/// among members of the same model after applying this normalization.
pub fn member_identifier(s: &str) -> String {
    let mut result = String::new();
    for c in s.chars() {
        if c.is_ascii_alphanumeric() {
            result.push(c);
        } else if !result.ends_with('_') {
            result.push('_');
        }
    }
    if result == "_" {
        result.push_str("Lml");
    }
    if result.is_empty() || result.starts_with(|c: char| c.is_ascii_digit()) {
        result.insert(0, '_');
    }
    if [
        "Self", "self", "super", "crate", "type", "mod", "fn", "pub", "struct", "enum", "match",
        "ref", "move", "use", "impl", "trait", "where", "loop", "in", "as", "const", "static",
        "let", "mut", "async", "await", "dyn", "default", "return", "break", "continue", "if",
        "else", "while", "for", "true", "false", "extern", "unsafe", "union", "abstract", "become",
        "box", "do", "final", "macro", "override", "priv", "typeof", "unsized", "virtual", "yield",
        "try",
    ]
    .contains(&result.as_str())
    {
        result.push('_');
    }
    result
}
/// Every name the generated crate imports, defines at module level, or uses
/// unqualified in a position a same-named model type would shadow. A model whose
/// Rust name is one of these is refused with `ReservedMember` instead of
/// producing a crate that does not compile. `tests/generator.rs` derives the
/// candidate set from the emitted sources, so a new runtime item cannot be added
/// without deciding here whether it is reserved.
pub const RESERVED_NAMES: &[&str] = &[
    // Defined by generator/runtime.rs.txt.
    "Presence",
    // Default provenance runtime (emitted when some member declares a default).
    "AppliedDefaults",
    "ProvenanceWire",
    "PROVENANCE_WIRE",
    "ValidationError",
    "ContentToken",
    "TextSource",
    "ContentTokenWire",
    "QName",
    "ExactInteger",
    "ExactDecimal",
    "PortableFloat",
    "Neutral",
    "NeutralHash",
    "NeutralNumber",
    "NeutralWire",
    // Builtin scalar lexical codecs (emitted when a model uses one).
    "LutamlToken",
    "LutamlUri",
    "LutamlUriReference",
    "LutamlEmail",
    "LutamlEmailAddress",
    "LutamlIp",
    "LutamlIpV4Address",
    "LutamlIpV6Address",
    "LutamlUuid",
    "LutamlBase64Binary",
    "LutamlHexBinary",
    "LutamlDate",
    "LutamlDateWithTimezone",
    "LutamlDateTime",
    "LutamlDateTimeWithTimezone",
    "LutamlTime",
    "LutamlTimeWithoutDate",
    "LutamlDuration",
    "LutamlDayTimeDuration",
    "LutamlYearMonthDuration",
    "LutamlGYear",
    "LutamlGYearMonth",
    "LutamlGMonth",
    "LutamlGMonthDay",
    "LutamlGDay",
    "LutamlIdRefs",
    "LutamlNmTokens",
    // Imported by the generated files.
    "Serialize",
    "Deserialize",
    "ContractError",
    "ContractResult",
    "ErrorReason",
    "Value",
    "Map",
    // Prelude and std names used unqualified by emitted code.
    "String",
    "Vec",
    "Box",
    "Result",
    "Option",
    "Default",
    "Eq",
    "PartialEq",
    "Ord",
    "PartialOrd",
    "Clone",
    "Copy",
    "Debug",
    "ToString",
    "Sized",
    "Send",
    "Sync",
    // Crate and module roots used in emitted paths.
    "serde",
    "serde_json",
    "std",
    "core",
    "alloc",
    "lutaml_rs",
    // Primitive types.
    "bool",
    "str",
    "char",
    "i8",
    "i16",
    "i32",
    "i64",
    "i128",
    "isize",
    "u8",
    "u16",
    "u32",
    "u64",
    "u128",
    "usize",
    "f32",
    "f64",
];
/// Stable model-ID to Rust type-name map. A model name shared by several
/// registers (`Foo@a`, `Foo@b`) is disambiguated deterministically: every model
/// in that group takes the suffix `_<register>`, independent of map order. Names
/// that are reserved, or that still collide, are refused.
pub fn model_names(bundle: &Bundle) -> ContractResult<BTreeMap<String, String>> {
    let mut groups: BTreeMap<String, usize> = BTreeMap::new();
    for m in bundle.models.values() {
        *groups.entry(member_identifier(&m.model)).or_default() += 1;
    }
    let mut used: BTreeSet<String> = BTreeSet::new();
    bundle
        .models
        .iter()
        .map(|(id, m)| {
            let base = member_identifier(&m.model);
            let name = if groups[&base] > 1 {
                format!("{base}_{}", member_identifier(&m.register))
            } else {
                base
            };
            if RESERVED_NAMES.contains(&name.as_str()) {
                return Err(error(
                    ErrorReason::ReservedMember,
                    id,
                    "",
                    &format!("Rust type name {name} is reserved by the generated runtime"),
                ));
            }
            if !used.insert(name.clone()) {
                return Err(error(
                    ErrorReason::ReservedMember,
                    id,
                    "",
                    &format!("Rust type name collision: {name}"),
                ));
            }
            Ok((id.clone(), name))
        })
        .collect()
}
/// Collect the discriminators declared by rules that target `member`, in every
/// format, recursing through XML groups and sequences.
fn rule_discriminators(
    rules: &[XmlRule],
    member: &str,
    from: &'static str,
    out: &mut Vec<(&'static str, Discriminator)>,
) {
    for rule in rules {
        if rule.to == member {
            if let Some(d) = &rule.discriminator {
                out.push((from, d.clone()));
            }
        }
        if let Some(members) = &rule.members {
            rule_discriminators(members, member, from, out);
        }
    }
}
/// The bundle with each polymorphic attribute's governing discriminator hoisted
/// to the attribute. Ruby exports key-value polymorphism on the mapping rule
/// (`mappings.json.rules[].discriminator`) and the case models declare the tag
/// attribute; the attribute-level and every rule-level source must agree, as in
/// the TypeScript generator's `effectiveDiscriminator`. Only plain model-typed
/// attributes are hoisted, so a rule-level discriminator elsewhere still
/// reaches the explicit refusal in `generate_models`.
/// Models some other model refers to. Each carries an `__lml_empty` mark so that a nested model read from an
/// explicit `{}` is still known to be present when it is written again.
pub fn nested_targets(bundle: &Bundle) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for a in bundle.models.values().flat_map(|m| &m.attributes) {
        if let Some(r) = &a.reference {
            out.insert(r.clone());
        }
        if let TypeRef::Model { id } = &a.value_type {
            out.insert(id.clone());
        }
        if let Some(d) = &a.discriminator {
            out.extend(d.cases.values().cloned());
        }
    }
    out
}
fn rules_target(rules: &[XmlRule], member: &str) -> bool {
    rules.iter().any(|rule| {
        rule.to == member
            || rule
                .members
                .as_ref()
                .is_some_and(|members| rules_target(members, member))
    })
}
pub fn effective_discriminators(bundle: &Bundle) -> ContractResult<Bundle> {
    // A key-value rule's `polymorphic_map` is a class-level discriminator for
    // the model that declares it: every member of that type resolves its
    // concrete class from the member document's discriminator key.
    let mut class_maps: BTreeMap<String, Discriminator> = BTreeMap::new();
    for (child_id, child) in &bundle.models {
        let mut candidate: Option<Discriminator> = None;
        for mapping in [
            child.mappings.json.as_ref(),
            child.mappings.yaml.as_ref(),
            child.mappings.toml.as_ref(),
            child.mappings.hash.as_deref(),
            child.mappings.jsonl.as_deref(),
            child.mappings.yamls.as_deref(),
        ]
        .into_iter()
        .flatten()
        {
            for rule in &mapping.rules {
                let Some(map) = rule.polymorphic_map.as_ref().filter(|map| !map.is_empty()) else {
                    continue;
                };
                let key = rule.key.first().cloned().unwrap_or_else(|| rule.to.clone());
                let mut cases = BTreeMap::new();
                for (value, class_path) in map {
                    let target = bundle
                        .resolve_model_class(class_path, &child.register)
                        .ok_or_else(|| {
                            error(
                                ErrorReason::DanglingReference,
                                child_id,
                                &key,
                                &format!("polymorphic_map class {class_path} is not in the bundle"),
                            )
                        })?;
                    cases.insert(value.clone(), target.clone());
                }
                let disc = Discriminator {
                    attribute: key,
                    cases,
                    strict: true,
                };
                if candidate.as_ref().is_some_and(|existing| existing != &disc) {
                    return Err(error(
                        ErrorReason::UnsupportedMapping,
                        child_id,
                        "",
                        "class-level polymorphic_map disagrees across rules or formats",
                    ));
                }
                candidate.get_or_insert(disc);
            }
        }
        if let Some(disc) = candidate {
            class_maps.insert(child_id.clone(), disc);
        }
    }
    let mut out = bundle.clone();
    for (id, m) in &mut out.models {
        let mut sources: Vec<(String, &'static str, Discriminator)> = Vec::new();
        for attribute in &m.attributes {
            let mut found = Vec::new();
            if let Some(xml) = &m.mappings.xml {
                rule_discriminators(&xml.rules, &attribute.name, "xml rule", &mut found);
                if let Some(sequence) = &xml.sequence {
                    rule_discriminators(sequence, &attribute.name, "xml rule", &mut found);
                }
            }
            for (mapping, from) in [
                (m.mappings.json.as_ref(), "json rule"),
                (m.mappings.yaml.as_ref(), "yaml rule"),
                (m.mappings.hash.as_deref(), "hash rule"),
                (m.mappings.jsonl.as_deref(), "jsonl rule"),
                (m.mappings.yamls.as_deref(), "yamls rule"),
            ] {
                if let Some(mapping) = mapping {
                    rule_discriminators(&mapping.rules, &attribute.name, from, &mut found);
                }
            }
            sources.extend(
                found
                    .into_iter()
                    .map(|(f, d)| (attribute.name.clone(), f, d)),
            );
            if let TypeRef::Model { id: target } = &attribute.value_type {
                if let Some(class_map) = class_maps.get(target) {
                    if let Some(xml) = &m.mappings.xml {
                        if rules_target(&xml.rules, &attribute.name)
                            || xml
                                .sequence
                                .as_ref()
                                .is_some_and(|sequence| rules_target(sequence, &attribute.name))
                        {
                            return Err(error(
                                ErrorReason::UnsupportedMapping,
                                id,
                                &attribute.name,
                                "class-level polymorphic_map has no XML form; declare an XML discriminator on the rule",
                            ));
                        }
                    }
                    sources.push((
                        attribute.name.clone(),
                        "class polymorphic_map",
                        class_map.clone(),
                    ));
                }
            }
        }
        for attribute in &mut m.attributes {
            let mut all: Vec<(&'static str, Discriminator)> = Vec::new();
            if let Some(d) = &attribute.discriminator {
                all.push(("attribute", d.clone()));
            }
            all.extend(
                sources
                    .iter()
                    .filter(|(to, _, _)| *to == attribute.name)
                    .map(|(_, from, d)| (*from, d.clone())),
            );
            let Some((first_from, first)) = all.first().cloned() else {
                continue;
            };
            if let Some((from, _)) = all.iter().find(|(_, d)| *d != first) {
                return Err(error(
                    ErrorReason::UnsupportedMapping,
                    id,
                    &attribute.name,
                    &format!("discriminator of the {first_from} disagrees with the {from}"),
                ));
            }
            if attribute.discriminator.is_none()
                && attribute.reference.is_none()
                && attribute.enumeration.is_none()
                && matches!(attribute.value_type, TypeRef::Model { .. })
            {
                attribute.discriminator = Some(first);
            }
        }
    }
    // The hoisted key-value rule keeps its ordinary wire mapping; only the
    // class-level dispatch metadata moved to the referencing attributes.
    for m in out.models.values_mut() {
        for mapping in [
            m.mappings.json.as_mut(),
            m.mappings.yaml.as_mut(),
            m.mappings.toml.as_mut(),
            m.mappings.hash.as_deref_mut(),
            m.mappings.jsonl.as_deref_mut(),
            m.mappings.yamls.as_deref_mut(),
        ]
        .into_iter()
        .flatten()
        {
            for rule in &mut mapping.rules {
                rule.polymorphic_map = None;
            }
        }
    }
    Ok(out)
}
fn lexical_scalar_type(t: &BuiltinType) -> Option<&'static str> {
    Some(match t {
        BuiltinType::Token => "LutamlToken",
        BuiltinType::Uri => "LutamlUri",
        BuiltinType::UriReference => "LutamlUriReference",
        BuiltinType::Email => "LutamlEmail",
        BuiltinType::EmailAddress => "LutamlEmailAddress",
        BuiltinType::Qname => "LutamlQname",
        BuiltinType::Ip => "LutamlIp",
        BuiltinType::IpV4Address => "LutamlIpV4Address",
        BuiltinType::IpV6Address => "LutamlIpV6Address",
        BuiltinType::Uuid => "LutamlUuid",
        BuiltinType::Base64Binary => "LutamlBase64Binary",
        BuiltinType::HexBinary => "LutamlHexBinary",
        BuiltinType::Date => "LutamlDate",
        BuiltinType::DateWithTimezone => "LutamlDateWithTimezone",
        BuiltinType::DateTime => "LutamlDateTime",
        BuiltinType::DateTimeWithTimezone => "LutamlDateTimeWithTimezone",
        BuiltinType::Time => "LutamlTime",
        BuiltinType::TimeWithoutDate => "LutamlTimeWithoutDate",
        BuiltinType::Duration => "LutamlDuration",
        BuiltinType::DayTimeDuration => "LutamlDayTimeDuration",
        BuiltinType::YearMonthDuration => "LutamlYearMonthDuration",
        BuiltinType::GYear => "LutamlGYear",
        BuiltinType::GYearMonth => "LutamlGYearMonth",
        BuiltinType::GMonth => "LutamlGMonth",
        BuiltinType::GMonthDay => "LutamlGMonthDay",
        BuiltinType::GDay => "LutamlGDay",
        BuiltinType::IdRefs => "LutamlIdRefs",
        BuiltinType::NmTokens => "LutamlNmTokens",
        _ => return None,
    })
}

fn lexical_validate_kind(t: &BuiltinType) -> Option<&'static str> {
    match t {
        // Ruby's NIST pattern-facet types validate through model `validate`.
        BuiltinType::Token => Some("token"),
        BuiltinType::UriReference => Some("uri_reference"),
        BuiltinType::EmailAddress => Some("email_address"),
        BuiltinType::IpV6Address => Some("ip_v6_address"),
        BuiltinType::Uuid => Some("uuid"),
        _ => None,
    }
}

fn builtin(t: &BuiltinType, id: &str, field: &str) -> ContractResult<String> {
    if let Some(ty) = lexical_scalar_type(t) {
        return Ok(ty.into());
    }
    Ok(match t {
        BuiltinType::String | BuiltinType::Symbol | BuiltinType::Reference => "String",
        BuiltinType::Hostname => "String",
        BuiltinType::Boolean => "bool",
        t if t.is_integer() => "ExactInteger",
        BuiltinType::Decimal | BuiltinType::Rational => "ExactDecimal",
        BuiltinType::Float => "PortableFloat",
        // An ordered map of neutral JSON values (also the XML catch-all attribute target).
        BuiltinType::Hash => "NeutralHash",
        _ => {
            return Err(error(
                ErrorReason::UnsupportedType,
                id,
                field,
                "builtin requires an explicit lexical codec",
            ))
        }
    }
    .into())
}
// Caller bindings implement lexical builtins the generator cannot realize itself.
pub(crate) fn builtin_binding<'a>(
    name: &BuiltinType,
    bindings: &'a TypeBindings,
) -> Option<&'a TypeBinding> {
    let wire = serde_json::to_value(name).ok()?;
    bindings.get(&format!("builtin:{}", wire.as_str()?))
}

fn field_type(
    a: &Attribute,
    id: &str,
    names: &BTreeMap<String, String>,
    bundle: &Bundle,
    bindings: &TypeBindings,
    realized: &BTreeMap<String, named_values::RealizedValue>,
) -> ContractResult<String> {
    let target = a
        .reference
        .as_ref()
        .map(|id| TypeRef::Model { id: id.clone() })
        .unwrap_or_else(|| a.value_type.clone());
    match target {
        TypeRef::Builtin { name } => builtin_binding(&name, bindings)
            .map(|binding| Ok(binding.rust_type.clone()))
            .unwrap_or_else(|| builtin(&name, id, &a.name)),
        TypeRef::Model { id: target } => names
            .get(&target)
            .map(|n| format!("Box<{n}>"))
            .ok_or_else(|| {
                error(
                    ErrorReason::DanglingReference,
                    id,
                    &a.name,
                    "missing model target",
                )
            }),
        TypeRef::Value { id: target } => {
            if !bundle.value_types.contains_key(&target) {
                return Err(error(
                    ErrorReason::UnknownType,
                    id,
                    &a.name,
                    "missing value type",
                ));
            }
            if let Some(value) = named_values::attribute_realized(a, realized) {
                return Ok(value.type_name.clone());
            }
            bindings
                .get(&target)
                .map(|b| b.rust_type.clone())
                .ok_or_else(|| {
                    error(
                        ErrorReason::MissingTypeBinding,
                        id,
                        &a.name,
                        "named value type needs trusted binding",
                    )
                })
        }
        TypeRef::Union { .. } => Err(error(
            ErrorReason::UnsupportedType,
            id,
            &a.name,
            "union type must be planned by the union emitter",
        )),
    }
}
fn shape(a: &Attribute, ty: &str) -> String {
    match a.collection {
        Collection::Scalar(_) => ty.into(),
        Collection::Bounded { .. } => format!("Vec<{ty}>"),
    }
}
/// Everything the emitter needs, with every validation and decision already made.
struct Plan {
    needs_same_integer: bool,
    has_sort: bool,
    uses_lexical_scalars: bool,
    realized_values: Vec<named_values::RealizedValue>,
    models: Vec<ModelPlan>,
}
struct ModelPlan {
    id: String,
    name: String,
    ordered_content: bool,
    choice_checks: String,
    custom_initialize: bool,
    /// Some member has a declared default: the model records which defaults `apply_defaults` supplied.
    tracks_defaults: bool,
    /// Another model refers to this one: it records whether it was read from an explicit `{}`.
    marks_empty: bool,
    attrs: Vec<AttrPlan>,
}
struct AttrPlan {
    /// Wire name as declared.
    name: String,
    /// Rust member identifier.
    field: String,
    /// Final Rust type after collection shaping.
    shaped_ty: String,
    required: bool,
    bounded: bool,
    bounds: Option<(u64, Option<u64>)>,
    /// Some(true) requires a positive integer; Some(false) permits zero.
    integer_min: Option<bool>,
    hostname: bool,
    /// Lexical predicate this attribute's `validate`/`validate_shape` asks
    /// `__lml_valid_lexical` for, matching Ruby's pattern-facet validation.
    lexical_check: Option<&'static str>,
    named_value_check: bool,
    attribute_facets: Option<AttributeFacetPlan>,
    nested_validate: bool,
    /// Wire-form JSON of the default, when one is declared.
    default_wire: Option<String>,
    initialize_empty: bool,
    union: Option<UnionPlan>,
    type_union: Option<TypeUnionPlan>,
    enumeration: Option<EnumPlan>,
    sort: Option<SortPlan>,
}

/// Layer-1 attribute constraint plan: the Layer-1 `pattern` option (Ruby
/// `valid_pattern!`, checked before the facet set) and the merged effective
/// facet spec (Layer-1 attribute facets merged with any Layer-2 named value
/// facets).
struct AttributeFacetPlan {
    pattern: Option<String>,
    base: String,
    text: String,
    spec: Option<String>,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum TypeUnionKind {
    String,
    Integer,
    Float,
    Decimal,
    Boolean,
    Model,
}
struct TypeUnionMember {
    ty: String,
    inner: String,
    kind: TypeUnionKind,
}
struct TypeUnionPlan {
    ty: String,
    members: Vec<TypeUnionMember>,
}
struct SortPlan {
    key: String,
    integer: bool,
    descending: bool,
}

pub(crate) fn has_collection_sort(bundle: &Bundle) -> bool {
    bundle
        .models
        .values()
        .any(|m| m.attributes.iter().any(|a| a.collection.sort().is_some()))
}

fn plan_sort(bundle: &Bundle, id: &str, attr: &Attribute) -> ContractResult<Option<SortPlan>> {
    let Some(sort) = attr.collection.sort() else {
        return Ok(None);
    };
    let invalid = |detail| error(ErrorReason::InvalidDocument, id, &attr.name, detail);
    let TypeRef::Model { id: target } = &attr.value_type else {
        return Err(invalid("sort requires a model collection"));
    };
    if attr.discriminator.is_some()
        || attr.reference.is_some()
        || attr.enumeration.is_some()
        || !attr.scalar_members().is_empty()
    {
        return Err(invalid("sort requires a plain model collection"));
    }
    let key = bundle
        .models
        .get(target)
        .and_then(|model| model.attributes.iter().find(|key| key.name == sort.by))
        .filter(|key| {
            matches!(key.collection, Collection::Scalar(_))
                && key.enumeration.is_none()
                && key.reference.is_none()
                && key.discriminator.is_none()
        })
        .ok_or_else(|| invalid("sort key must name a scalar string, token, or integer member"))?;
    let integer = match &key.value_type {
        TypeRef::Builtin {
            name: BuiltinType::String | BuiltinType::Token,
        } => false,
        TypeRef::Builtin { name } if name.is_integer() => true,
        _ => {
            return Err(invalid(
                "sort key must name a scalar string, token, or integer member",
            ))
        }
    };
    Ok(Some(SortPlan {
        key: member_identifier(&key.name),
        integer,
        descending: sort.direction == SortDirection::Desc,
    }))
}

struct UnionPlan {
    ty: String,
    field: String,
    /// JSON member name the model data carries the discriminator under: the
    /// discriminator attribute's declared name on the case models (which may
    /// differ from the wire key), or the wire key when no case model maps an
    /// attribute for it. `None` for an untagged model case.
    tag_field: Option<String>,
    cases: Vec<UnionCase>,
    /// The single scalar member admitted alongside the model cases.
    scalar: Option<UnionScalar>,
    base_index: Option<usize>,
    strict: bool,
}
struct UnionCase {
    /// Wire discriminator value selecting this case; `None` for the untagged
    /// model case of a scalar-member row without a discriminator.
    tag: Option<String>,
    target_name: String,
    declared: Option<String>,
}
struct UnionScalar {
    ty: String,
}
struct EnumPlan {
    name: String,
    /// The underlying scalar type the literals are parsed as.
    ty: String,
    integer: bool,
    /// Wire-form JSON of each literal.
    literals: Vec<String>,
}
impl ModelEmitter for RustEmitter {
    fn generate_models(
        &self,
        bundle: &Bundle,
        bindings: &TypeBindings,
    ) -> ContractResult<SourceMap> {
        let plan = plan_models(bundle, bindings)?;
        Ok(BTreeMap::from([(
            "models.rs".into(),
            emit_models(&plan, false),
        )]))
    }
}
impl RustEmitter {
    /// XML consumers can opt in to the same serde model implementations via
    /// the "model-serde" feature. The native field and validation plan stays
    /// identical, so XML-only builds avoid expanding irrelevant derive macros.
    pub fn generate_xml_models(
        &self,
        bundle: &Bundle,
        bindings: &TypeBindings,
    ) -> ContractResult<SourceMap> {
        let plan = plan_models(bundle, bindings)?;
        for model in &plan.models {
            for attr in &model.attrs {
                if attr.union.is_some() || (attr.nested_validate && attr.default_wire.is_some()) {
                    return Err(error(
                        ErrorReason::UnsupportedType,
                        &model.id,
                        &attr.name,
                        "XML-only model generation requires no serde-dependent model defaults or unions",
                    ));
                }
            }
        }
        Ok(BTreeMap::from([(
            "models.rs".into(),
            emit_models(&plan, true),
        )]))
    }
}

/// Parse and validate Layer-1 attribute facets against the resolved scalar
/// base. Returns the base, the parsed facets (attribute `pattern` removed,
/// since Ruby validates it separately), and that pattern.
fn parse_attribute_facets(
    a: &Attribute,
    id: &str,
    bundle: &Bundle,
    bindings: &TypeBindings,
    realized: &BTreeMap<String, named_values::RealizedValue>,
) -> ContractResult<Option<(BuiltinType, named_values::ValueFacets, Option<String>)>> {
    let Some(raw) = &a.facets else {
        return Ok(None);
    };
    let invalid = |detail: String| error(ErrorReason::InvalidDocument, id, &a.name, &detail);
    if a.enumeration.is_some() {
        return Err(invalid(
            "attribute facets cannot be combined with attribute values; declare a named value type"
                .into(),
        ));
    }
    if a.reference.is_some() || a.discriminator.is_some() {
        return Err(invalid(
            "attribute facets require a plain scalar attribute".into(),
        ));
    }
    let base = match &a.value_type {
        TypeRef::Builtin { name } => {
            if builtin_binding(name, bindings).is_some() {
                return Err(invalid(format!(
                    "attribute facets on builtin `{}` cannot be applied through a trusted binding",
                    builtin_label(name)
                )));
            }
            name.clone()
        }
        TypeRef::Value { id: target } => {
            let definition = bundle.value_types.get(target).ok_or_else(|| {
                error(ErrorReason::UnknownType, id, &a.name, "missing value type")
            })?;
            if !realized.contains_key(target) {
                if bindings.contains_key(target) {
                    return Err(invalid(format!(
                        "attribute facets on trusted binding {target} have no portable lexical form"
                    )));
                }
                return Err(error(
                    ErrorReason::MissingTypeBinding,
                    id,
                    &a.name,
                    "named value type needs trusted binding",
                ));
            }
            definition.base.clone()
        }
        TypeRef::Model { .. } | TypeRef::Union { .. } => {
            return Err(invalid("attribute facets require a scalar type".into()))
        }
    };
    let (layer1, attribute_pattern) =
        named_values::ValueFacets::parse_attribute(raw, &base).map_err(invalid)?;
    named_values::ValueFacets::check_applicability(&base, &layer1).map_err(invalid)?;
    if attribute_pattern.is_some()
        && !matches!(
            a.value_type,
            TypeRef::Builtin {
                name: BuiltinType::String
            }
        )
    {
        return Err(invalid("`pattern` is only allowed for :string type".into()));
    }
    layer1.check_consistency(&base).map_err(invalid)?;
    Ok(Some((base, layer1, attribute_pattern)))
}

fn builtin_label(name: &BuiltinType) -> String {
    serde_json::to_value(name)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_default()
}

/// Expression reading the lexical text of a generated scalar field `v`.
fn attribute_facet_text_expr(
    a: &Attribute,
    id: &str,
    base: &BuiltinType,
    realized: &BTreeMap<String, named_values::RealizedValue>,
) -> ContractResult<String> {
    let invalid = |detail: String| error(ErrorReason::InvalidDocument, id, &a.name, &detail);
    match &a.value_type {
        TypeRef::Value { id } if realized.contains_key(id) => Ok("v.as_str()".into()),
        TypeRef::Builtin { name } => {
            if matches!(
                name,
                BuiltinType::String
                    | BuiltinType::Symbol
                    | BuiltinType::Reference
                    | BuiltinType::Hostname
            ) || lexical_scalar_type(name).is_some()
                || name.is_integer()
                || matches!(name, BuiltinType::Decimal | BuiltinType::Rational)
            {
                Ok("v.as_str()".into())
            } else if *name == BuiltinType::Float {
                Ok("(*v).to_wire().as_str()".into())
            } else {
                Err(invalid(format!(
                    "attribute facets are not applicable to builtin `{}`",
                    builtin_label(name)
                )))
            }
        }
        _ => {
            if *base == BuiltinType::Float {
                Ok("(*v).to_wire().as_str()".into())
            } else if crate::values::facets::is_string_base(&builtin_label(base))
                || crate::values::facets::is_orderable_base(&builtin_label(base))
                || crate::values::facets::is_digit_base(&builtin_label(base))
            {
                Ok("v.as_str()".into())
            } else {
                Err(invalid(format!(
                    "attribute facets are not applicable to `{}`",
                    builtin_label(base)
                )))
            }
        }
    }
}

/// Make every decision and validation for the bundle; emission is then pure.
fn plan_models(bundle: &Bundle, bindings: &TypeBindings) -> ContractResult<Plan> {
    let mut hoisted = effective_discriminators(bundle)?;
    named_values::realize_named_enums(&mut hoisted, bindings)?;
    let bundle = &hoisted;
    let names = model_names(bundle)?;
    let nested = nested_targets(bundle);
    let needs_same_integer = bundle.models.values().flat_map(|m| &m.attributes).any(|a| {
        a.enumeration.is_some()
            && matches!(&a.value_type, TypeRef::Builtin { name } if name.is_integer())
    });
    let mut type_names: BTreeSet<String> = names.values().cloned().collect();
    let realized_values = named_values::realize_named_values(bundle, bindings, &mut type_names)?;
    let mut models = Vec::new();
    let mut uses_lexical_scalars = false;
    for (id, m) in &bundle.models {
        validate_ordered_content(id, m)?;
        let name = &names[id];
        let mut fields = BTreeSet::new();
        let mut attrs = Vec::new();
        for a in &m.attributes {
            if a.name == "__lml_content" {
                return Err(error(
                    ErrorReason::ReservedMember,
                    id,
                    &a.name,
                    "reserved ordered-content member",
                ));
            }
            if a.name == "__lml_empty" {
                return Err(error(
                    ErrorReason::ReservedMember,
                    id,
                    &a.name,
                    "reserved empty-model marker member",
                ));
            }
            if a.name == "__lml_applied" {
                return Err(error(
                    ErrorReason::ReservedMember,
                    id,
                    &a.name,
                    "reserved default-provenance member",
                ));
            }
            if !fields.insert(member_identifier(&a.name)) {
                return Err(error(
                    ErrorReason::ReservedMember,
                    id,
                    &a.name,
                    "Rust field name collision",
                ));
            }
            if let Collection::Bounded {
                min,
                max,
                class_binding,
                ..
            } = &a.collection
            {
                if max.is_some_and(|max| max < *min) {
                    return Err(error(
                        ErrorReason::InvalidDocument,
                        id,
                        &a.name,
                        "invalid cardinality",
                    ));
                }
                if class_binding.is_some() {
                    return Err(error(
                        ErrorReason::MissingTypeBinding,
                        id,
                        &a.name,
                        "custom collection binding unsupported",
                    ));
                }
            }
            let (mut ty, type_union) = if let TypeRef::Union { members } = &a.value_type {
                if a.discriminator.is_some() || a.reference.is_some() || a.enumeration.is_some() {
                    return Err(error(
                        ErrorReason::InvalidDocument,
                        id,
                        &a.name,
                        "union attributes cannot combine discriminator, reference, or enum declarations",
                    ));
                }
                let union_ty = format!("{name}_{}_Union", member_identifier(&a.name));
                if !type_names.insert(union_ty.clone()) {
                    return Err(error(
                        ErrorReason::ReservedMember,
                        id,
                        &a.name,
                        "union type collision",
                    ));
                }
                let plan = plan_type_union(&union_ty, id, &a.name, members, &names)?;
                (union_ty, Some(plan))
            } else {
                let ty = field_type(a, id, &names, bundle, bindings, &realized_values)?;
                if let TypeRef::Builtin { name: builtin_name } = &a.value_type {
                    if lexical_scalar_type(builtin_name).is_some()
                        && builtin_binding(builtin_name, bindings).is_none()
                    {
                        uses_lexical_scalars = true;
                    }
                }
                (ty, None)
            };
            let mut union = None;
            if !a.scalar_members().is_empty()
                && (a.enumeration.is_some()
                    || a.reference.is_some()
                    || !matches!(a.value_type, TypeRef::Model { .. }))
            {
                return Err(error(
                    ErrorReason::UnsupportedMapping,
                    id,
                    &a.name,
                    "scalar members require a plain model attribute",
                ));
            }
            if a.scalar_members().len() > 1 {
                return Err(error(
                    ErrorReason::UnsupportedMapping,
                    id,
                    &a.name,
                    "multiple polymorphic scalar members have no generated model form",
                ));
            }
            if a.discriminator.is_some() || !a.scalar_members().is_empty() {
                if a.enumeration.is_some()
                    || a.reference.is_some()
                    || !matches!(a.value_type, TypeRef::Model { .. })
                    || a.discriminator.as_ref().is_some_and(|d| d.cases.is_empty())
                {
                    return Err(error(
                        ErrorReason::InvalidDocument,
                        id,
                        &a.name,
                        "invalid discriminator declaration",
                    ));
                }
                ty = format!("{name}_{}_Union", member_identifier(&a.name));
                if !type_names.insert(ty.clone()) {
                    return Err(error(
                        ErrorReason::ReservedMember,
                        id,
                        &a.name,
                        "union type collision",
                    ));
                }
                union = Some(plan_union(&ty, id, a, &names, bundle, bindings)?);
            }
            let mut enumeration = None;
            if let Some(values) = &a.enumeration {
                if values.is_empty()
                    || values.iter().enumerate().any(|(i, v)| {
                        values[..i]
                            .iter()
                            .any(|entry| same_enum_literal(a, entry, v))
                    })
                {
                    return Err(error(
                        ErrorReason::InvalidDocument,
                        id,
                        &a.name,
                        "empty or duplicate enum",
                    ));
                }
                // Validate each literal against the declared scalar before emitting.
                for value in values {
                    validate_literal(
                        a,
                        &enum_literal(a, value),
                        id,
                        bundle,
                        bindings,
                        &realized_values,
                    )?;
                }
                let en = format!("{name}_{}_Enum", member_identifier(&a.name));
                if !type_names.insert(en.clone()) {
                    return Err(error(
                        ErrorReason::ReservedMember,
                        id,
                        &a.name,
                        "enum type collision",
                    ));
                }
                enumeration = Some(EnumPlan {
                    name: en.clone(),
                    ty: ty.clone(),
                    integer: matches!(&a.value_type, TypeRef::Builtin { name } if name.is_integer()),
                    literals: values
                        .iter()
                        .map(|v| serde_json::to_string(&enum_literal(a, v)).unwrap())
                        .collect(),
                });
                ty = en;
            }
            let mut default_wire = None;
            if let DefaultValue::Present(v) = &a.default {
                validate_default(a, v, id, bundle, bindings, &realized_values)?;
                default_wire = Some(serde_json::to_string(&wire_default(a, v)).unwrap());
            }
            if a.initialize_empty && matches!(a.collection, Collection::Scalar(_)) {
                return Err(error(
                    ErrorReason::InvalidDocument,
                    id,
                    &a.name,
                    "initialize_empty requires collection",
                ));
            }
            let bounds = match a.collection {
                Collection::Bounded { min, max, .. } => Some((min, max)),
                Collection::Scalar(_) => None,
            };
            let parsed_attribute_facets =
                parse_attribute_facets(a, id, bundle, bindings, &realized_values)?;
            let mut named_value_check =
                named_values::attribute_realized(a, &realized_values).is_some();
            let attribute_facets = match parsed_attribute_facets {
                None => None,
                Some((base, layer1, attribute_pattern)) => {
                    let realized_value = match &a.value_type {
                        TypeRef::Value { id: target } => realized_values.get(target),
                        _ => None,
                    };
                    let merged = match realized_value {
                        Some(realized_value) => layer1
                            .merge_with(&realized_value.facets, &base)
                            .map_err(|detail| {
                                error(ErrorReason::InvalidDocument, id, &a.name, &detail)
                            })?,
                        None => layer1,
                    };
                    if realized_value.is_some() {
                        named_value_check = false;
                    }
                    let spec = if merged.is_empty() {
                        None
                    } else {
                        let enumeration: Option<Vec<String>> =
                            realized_value.and_then(|value| value.enumeration.clone());
                        Some(named_values::facet_spec_literal_for(
                            &merged,
                            enumeration.as_deref(),
                        ))
                    };
                    if spec.is_none() && attribute_pattern.is_none() {
                        None
                    } else {
                        let text = attribute_facet_text_expr(a, id, &base, &realized_values)?;
                        Some(AttributeFacetPlan {
                            pattern: attribute_pattern,
                            base: builtin_label(&base),
                            text,
                            spec,
                        })
                    }
                }
            };
            attrs.push(AttrPlan {
                name: a.name.clone(),
                field: member_identifier(&a.name),
                shaped_ty: shape(a, &ty),
                required: a.required,
                bounded: bounds.is_some(),
                integer_min: if a.enumeration.is_none() && a.reference.is_none() {
                    match a.value_type {
                        TypeRef::Builtin {
                            name: BuiltinType::PositiveInteger,
                        } => Some(true),
                        TypeRef::Builtin {
                            name: BuiltinType::NonNegativeInteger,
                        } => Some(false),
                        _ => None,
                    }
                } else {
                    None
                },
                hostname: a.enumeration.is_none()
                    && a.reference.is_none()
                    && matches!(
                        a.value_type,
                        TypeRef::Builtin {
                            name: BuiltinType::Hostname
                        }
                    )
                    && builtin_binding(&BuiltinType::Hostname, bindings).is_none(),
                lexical_check: if a.enumeration.is_none() && a.reference.is_none() {
                    match &a.value_type {
                        TypeRef::Builtin { name } if builtin_binding(name, bindings).is_none() => {
                            lexical_validate_kind(name)
                        }
                        _ => None,
                    }
                } else {
                    None
                },
                bounds: if choice_attribute(m, &a.name) {
                    None
                } else {
                    bounds
                },
                named_value_check,
                attribute_facets,
                nested_validate: a.enumeration.is_none()
                    && (a.discriminator.is_some()
                        || a.reference.is_some()
                        || matches!(a.value_type, TypeRef::Model { .. })
                        || matches!(a.value_type, TypeRef::Union { .. })),
                default_wire,
                initialize_empty: a.initialize_empty,
                union,
                type_union,
                enumeration,
                sort: plan_sort(bundle, id, a)?,
            });
        }
        models.push(ModelPlan {
            id: id.clone(),
            name: name.clone(),
            ordered_content: m.ordered_content.is_some(),
            choice_checks: compile_model_choices(m, id)?,
            custom_initialize: m.custom_initialize,
            tracks_defaults: attrs.iter().any(|a| a.default_wire.is_some()),
            marks_empty: nested.contains(id),
            attrs,
        });
    }
    Ok(Plan {
        needs_same_integer,
        has_sort: has_collection_sort(bundle),
        uses_lexical_scalars,
        realized_values: realized_values.into_values().collect(),
        models,
    })
}
fn validate_ordered_content(id: &str, m: &ModelDocument) -> ContractResult<()> {
    if let Some(ordered) = &m.ordered_content {
        if ordered.member != "__lml_content" || ordered.version != 1 {
            return Err(error(
                ErrorReason::InvalidOrderedContent,
                id,
                "__lml_content",
                "unsupported ordered-content declaration",
            ));
        }
    }
    let ordered = m.mappings.xml.as_ref().is_some_and(|v| {
        v.ordered == Some(true)
            || v.mixed_content == Some(true)
            || v.root.as_ref().is_some_and(|r| r.mixed == Some(true))
    }) || m
        .mappings
        .json
        .iter()
        .chain(m.mappings.yaml.iter())
        .chain(m.mappings.hash.as_deref())
        .chain(m.mappings.jsonl.as_deref())
        .chain(m.mappings.yamls.as_deref())
        .any(|v| v.ordered == Some(true) || v.mixed_content == Some(true));
    if ordered && m.ordered_content.is_none() {
        return Err(error(
            ErrorReason::InvalidOrderedContent,
            id,
            "__lml_content",
            "ordered/mixed declarations require portable instance tokens",
        ));
    }
    for rule in m
        .mappings
        .json
        .iter()
        .chain(m.mappings.yaml.iter())
        .chain(m.mappings.hash.as_deref())
        .chain(m.mappings.jsonl.as_deref())
        .chain(m.mappings.yamls.as_deref())
        .flat_map(|mapping| &mapping.rules)
    {
        if let Some(d) = &rule.discriminator {
            if m.attributes
                .iter()
                .find(|a| a.name == rule.to)
                .and_then(|a| a.discriminator.as_ref())
                != Some(d)
            {
                return Err(error(
                    ErrorReason::UnsupportedMapping,
                    id,
                    &rule.to,
                    "rule-level discriminator needs an identical typed attribute discriminator",
                ));
            }
        }
    }
    Ok(())
}
/// Default provenance: which defaulted members got their value from `apply_defaults` rather than from the
/// caller. Plain serde never sees it; the JSON codecs switch it on (`ProvenanceWire`) to learn which
/// default-equal values may be suppressed by a `render default: false` policy.
const PROVENANCE_RUNTIME: &str = r#"#[derive(Clone, Debug, Default)]
pub struct AppliedDefaults(Vec<String>);
impl PartialEq for AppliedDefaults { fn eq(&self, _other: &Self) -> bool { true } }
impl Eq for AppliedDefaults {}
impl AppliedDefaults {
 pub fn contains(&self, member: &str) -> bool { self.0.iter().any(|m| m == member) }
 pub fn mark(&mut self, member: &str) { if !self.contains(member) { self.0.push(member.into()); } }
 pub fn clear(&mut self, member: &str) { self.0.retain(|m| m != member); }
 pub fn members(&self) -> &[String] { &self.0 }
 fn hidden(&self) -> bool { self.0.is_empty() || !PROVENANCE_WIRE.with(|c| c.get()) }
}
impl Serialize for AppliedDefaults { fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> { self.0.serialize(s) } }
thread_local! { static PROVENANCE_WIRE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }
/// While alive, serializing a model also emits its `__lml_applied` list (used by the generated codecs only).
pub struct ProvenanceWire(bool);
impl ProvenanceWire { pub fn enter() -> Self { Self(PROVENANCE_WIRE.with(|c| c.replace(true))) } }
impl std::ops::Drop for ProvenanceWire { fn drop(&mut self) { PROVENANCE_WIRE.with(|c| c.set(self.0)); } }
/// Set when a model was read from an explicit empty object, so writing it again keeps `{}`.
/// Like the applied-default list, it is serialized only while a `ProvenanceWire` is alive.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EmptyMark(bool);
impl EmptyMark {
 pub fn is_set(&self) -> bool { self.0 }
 fn hidden(&self) -> bool { !self.0 || !PROVENANCE_WIRE.with(|c| c.get()) }
}
impl Serialize for EmptyMark { fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> { self.0.serialize(s) } }
impl<'de> Deserialize<'de> for EmptyMark { fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> { Ok(Self(bool::deserialize(d)?)) } }
"#;
/// Pure emission: a function of the plan only, with no decisions or errors.
fn emit_models(plan: &Plan, optional_serde: bool) -> String {
    let mut output = include_str!("runtime.rs.txt").to_owned();
    if plan.uses_lexical_scalars {
        output.push_str("#[allow(dead_code)]\nmod __lml_temporal {\n");
        output.push_str(include_str!("../values/temporal_codec.rs.txt"));
        output.push_str("\n}\n");
        output.push_str(include_str!("builtin_scalars.rs.txt"));
    }
    if plan
        .models
        .iter()
        .any(|m| m.tracks_defaults || m.marks_empty)
    {
        output.push_str(PROVENANCE_RUNTIME);
    }
    if plan.needs_same_integer {
        output.push_str("fn same_integer(a:&ExactInteger,b:&ExactInteger)->bool { fn parts(s:&str)->(bool,&str) { let negative=s.starts_with('-'); let digits=s.trim_start_matches(['-','+']).trim_start_matches('0'); (negative&&!digits.is_empty(),digits) } parts(a.as_str())==parts(b.as_str()) }\n");
    }
    if plan
        .models
        .iter()
        .flat_map(|m| &m.attrs)
        .any(|a| a.sort.as_ref().is_some_and(|sort| sort.integer))
    {
        output.push_str(INTEGER_SORT_RUNTIME);
    }
    if plan
        .models
        .iter()
        .flat_map(|m| &m.attrs)
        .any(|a| a.type_union.is_some())
    {
        output.push_str(TYPE_UNION_RUNTIME);
    }
    emit_named_value_types(&mut output, &plan.realized_values);
    for model in &plan.models {
        emit_model(&mut output, model, optional_serde, plan.has_sort);
    }
    output
}

fn emit_named_value_types(output: &mut String, values: &[named_values::RealizedValue]) {
    for value in values {
        let name = &value.type_name;
        let base = serde_json::to_value(&value.base)
            .ok()
            .and_then(|v| v.as_str().map(str::to_owned))
            .unwrap_or_else(|| "string".into());
        let white_space = value.facets.white_space;
        let spec = named_values::facet_spec_literal(value);
        let parse = match white_space {
            Some(mode) => format!(
                "let normalized = lutaml_rs::values::facets::normalize_white_space(text, {}); let canonical = lutaml_rs::values::facets::canonical_value_text({}, normalized.as_str())?; Ok(Self(canonical))",
                quote(mode),
                quote(&base)
            ),
            None => format!(
                "let canonical = lutaml_rs::values::facets::canonical_value_text({}, text)?; Ok(Self(canonical))",
                quote(&base)
            ),
        };
        writeln!(
            output,
            "#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]\npub struct {name}(String);\nimpl {name} {{\n pub fn parse(text: &str) -> Result<Self, &'static str> {{ {parse} }}\n pub fn as_str(&self) -> &str {{ &self.0 }}\n pub fn validate(&self) -> Result<(), &'static str> {{ let facets = {spec}; lutaml_rs::values::facets::validate_value_facets({}, self.0.as_str(), &facets) }}\n}}\nimpl Serialize for {name} {{ fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {{ s.serialize_str(&self.0) }} }}\nimpl<'de> Deserialize<'de> for {name} {{ fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {{ Self::parse(&String::deserialize(d)?).map_err(serde::de::Error::custom) }} }}",
            quote(&base)
        )
        .unwrap();
    }
}

const TYPE_UNION_RUNTIME: &str = r#"
fn __lml_type_union_bool(text: &str) -> Option<bool> {
    match text.to_ascii_lowercase().as_str() {
        "true" | "t" | "yes" | "y" | "1" => Some(true),
        "false" | "f" | "no" | "n" | "0" => Some(false),
        _ => None,
    }
}
fn __lml_type_union_integer(text: &str) -> Option<String> {
    let text = text.trim();
    let (negative, rest) = if let Some(rest) = text.strip_prefix('-') {
        (true, rest)
    } else if let Some(rest) = text.strip_prefix('+') {
        (false, rest)
    } else {
        (false, text)
    };
    if rest.is_empty() || !rest.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let digits = rest.trim_start_matches('0');
    let digits = if digits.is_empty() { "0" } else { digits };
    Some(if negative && digits != "0" {
        format!("-{digits}")
    } else {
        digits.to_owned()
    })
}
fn __lml_type_union_float(text: &str) -> Option<f64> {
    text.trim()
        .parse::<f64>()
        .ok()
        .filter(|value| value.is_finite())
}
"#;
fn emit_enum(output: &mut String, en: &EnumPlan) {
    let (name, ty) = (&en.name, &en.ty);
    writeln!(output,"#[allow(non_camel_case_types)]\n#[derive(Clone, Debug, PartialEq, Eq)]\npub enum {name} {{").unwrap();
    for index in 0..en.literals.len() {
        writeln!(output, "Case{index},").unwrap();
    }
    output.push_str("}\n");
    writeln!(output,"impl Serialize for {name} {{ fn serialize<S:serde::Serializer>(&self,s:S)->Result<S::Ok,S::Error>{{ match self {{").unwrap();
    for (index, literal) in en.literals.iter().enumerate() {
        writeln!(output,"Self::Case{index} => {{ let v:{ty}=serde_json::from_str({}).map_err(serde::ser::Error::custom)?; v.serialize(s) }},",quote(literal)).unwrap();
    }
    output.push_str("} } }\n");
    writeln!(output,"impl<'de> Deserialize<'de> for {name} {{ fn deserialize<D:serde::Deserializer<'de>>(d:D)->Result<Self,D::Error>{{ let v={ty}::deserialize(d)?;").unwrap();
    for (index, literal) in en.literals.iter().enumerate() {
        let literal = quote(literal);
        if en.integer {
            writeln!(output,"if same_integer(&v,&serde_json::from_str::<{ty}>({literal}).map_err(serde::de::Error::custom)?) {{ return Ok(Self::Case{index}); }}").unwrap();
        } else {
            writeln!(output,"if v == serde_json::from_str::<{ty}>({literal}).map_err(serde::de::Error::custom)? {{ return Ok(Self::Case{index}); }}").unwrap();
        }
    }
    output.push_str("Err(serde::de::Error::custom(\"invalid enum value\")) } }\n");
}
fn emit_collection_sorts(output: &mut String, model: &ModelPlan) {
    writeln!(output, "impl {} {{", model.name).unwrap();
    for attr in &model.attrs {
        let Some(sort) = &attr.sort else { continue };
        let (field, key) = (&attr.field, &sort.key);
        let compare = if sort.integer {
            "__lml_cmp_integer(a, b)"
        } else {
            "a.cmp(b)"
        };
        let direction = if sort.descending { ".reverse()" } else { "" };
        writeln!(output, "/// Sort by the declared key, preserving ties and placing missing keys last.\npub fn sort_{field}(&mut self) {{\n if let Presence::Value(items) = &mut self.{field} {{\n items.sort_by(|a,b| match (&a.{key}, &b.{key}) {{\n (Presence::Value(a), Presence::Value(b)) => {compare}{direction},\n (Presence::Value(_), _) => std::cmp::Ordering::Less,\n (_, Presence::Value(_)) => std::cmp::Ordering::Greater,\n _ => std::cmp::Ordering::Equal,\n }});\n }}\n}}").unwrap();
    }
    output.push_str("#[allow(dead_code)]\npub(crate) fn __lml_sort_collections(&mut self) {\n");
    for attr in &model.attrs {
        let field = &attr.field;
        if attr.nested_validate {
            if attr.bounded {
                writeln!(output, "if let Presence::Value(items) = &mut self.{field} {{ for item in items {{ item.__lml_sort_collections(); }} }}").unwrap();
            } else {
                writeln!(output, "if let Presence::Value(item) = &mut self.{field} {{ item.__lml_sort_collections(); }}").unwrap();
            }
        }
        if attr.sort.is_some() {
            writeln!(output, "self.sort_{field}();").unwrap();
        }
    }
    output.push_str("}\n}\n");
}

const INTEGER_SORT_RUNTIME: &str = r#"
fn __lml_cmp_integer(a: &ExactInteger, b: &ExactInteger) -> std::cmp::Ordering {
    fn parts(s: &str) -> (bool, &str) {
        let digits = s.trim_start_matches(['-', '+']).trim_start_matches('0');
        (s.starts_with('-') && !digits.is_empty(), digits)
    }
    let (an, a) = parts(a.as_str());
    let (bn, b) = parts(b.as_str());
    bn.cmp(&an).then_with(|| {
        let magnitude = a.len().cmp(&b.len()).then_with(|| a.cmp(b));
        if an { magnitude.reverse() } else { magnitude }
    })
}
"#;

fn emit_model(output: &mut String, model: &ModelPlan, optional_serde: bool, has_sort: bool) {
    let (id, name) = (&model.id, &model.name);
    for a in &model.attrs {
        if let Some(union) = &a.union {
            emit_union(output, union, id, has_sort);
        }
        if let Some(union) = &a.type_union {
            emit_type_union(output, union, id, &a.name, has_sort);
        }
        if let Some(en) = &a.enumeration {
            emit_enum(output, en);
        }
    }
    output.push_str("#[allow(non_camel_case_types, non_snake_case)]\n");
    if optional_serde {
        output.push_str("#[derive(Clone, Debug, PartialEq, Eq)]\n#[cfg_attr(feature = \"model-serde\", derive(Serialize, Deserialize))]\n");
    } else {
        output.push_str("#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]\n");
    }
    let serde_attribute = |attribute: &str, output: &mut String| {
        if optional_serde {
            writeln!(
                output,
                "#[cfg_attr(feature = \"model-serde\", serde({attribute}))]"
            )
            .unwrap();
        } else {
            writeln!(output, "#[serde({attribute})]").unwrap();
        }
    };
    serde_attribute("deny_unknown_fields", output);
    writeln!(output, "pub struct {name} {{").unwrap();
    for a in &model.attrs {
        serde_attribute(
            &format!(
                "rename = {}, default, skip_serializing_if = \"Presence::is_absent\"",
                quote(&a.name)
            ),
            output,
        );
        writeln!(output, "pub {}: Presence<{}>,", a.field, a.shaped_ty).unwrap();
    }
    if model.ordered_content {
        serde_attribute(
            "default, skip_serializing_if = \"Presence::is_absent\"",
            output,
        );
        output.push_str("pub __lml_content: Presence<Vec<ContentToken>>,\n");
    }
    if model.tracks_defaults {
        serde_attribute(
            "rename = \"__lml_applied\", skip_deserializing, skip_serializing_if = \"AppliedDefaults::hidden\"",
            output,
        );
        output.push_str("pub __lml_applied: AppliedDefaults,\n");
    }
    if model.marks_empty {
        serde_attribute(
            "rename = \"__lml_empty\", default, skip_serializing_if = \"EmptyMark::hidden\"",
            output,
        );
        output.push_str("pub __lml_empty: EmptyMark,\n");
    }
    output.push_str("}\n");
    writeln!(
        output,
        "impl Default for {name} {{ fn default()->Self {{ Self {{"
    )
    .unwrap();
    for a in &model.attrs {
        writeln!(output, "{}: Presence::Absent,", a.field).unwrap();
    }
    if model.ordered_content {
        output.push_str("__lml_content: Presence::Absent,\n");
    }
    if model.tracks_defaults {
        output.push_str("__lml_applied: AppliedDefaults::default(),\n");
    }
    if model.marks_empty {
        output.push_str("__lml_empty: EmptyMark::default(),\n");
    }
    output.push_str("} } }\n");
    if has_sort {
        emit_collection_sorts(output, model);
    }
    writeln!(
        output,
        "impl {name} {{\npub fn apply_defaults(&mut self)->Result<(),ValidationError>{{"
    )
    .unwrap();
    for a in &model.attrs {
        let field = &a.field;
        if let Some(wire) = &a.default_wire {
            writeln!(output,"if self.{field}.is_absent() {{ self.{field}=serde_json::from_str::<Presence<{}>>({}).map_err(|_|invalid({}, {}, \"non_serializable_default\"))?; self.__lml_applied.mark({}); }}",a.shaped_ty,quote(wire),quote(id),quote(&a.name),quote(&a.name)).unwrap();
        } else if a.initialize_empty {
            writeln!(
                output,
                "if self.{field}.is_absent() {{ self.{field}=Presence::Value(Vec::new()); }}"
            )
            .unwrap();
        }
    }
    // Defaults reach nested models, collections and unions that are present (never creating absent ones).
    for a in &model.attrs {
        if a.nested_validate {
            let field = &a.field;
            if a.bounded {
                writeln!(output,"if let Presence::Value(list)=&mut self.{field} {{ for v in list {{ v.apply_defaults()?; }} }}").unwrap();
            } else {
                writeln!(
                    output,
                    "if let Presence::Value(v)=&mut self.{field} {{ v.apply_defaults()?; }}"
                )
                .unwrap();
            }
        }
    }
    output.push_str("Ok(()) }\npub fn validate(&self)->Result<(),ValidationError>{self.validate_phase(true)}\npub fn validate_shape(&self)->Result<(),ValidationError>{self.validate_phase(false)}\n");
    // Each attribute's checks live in their own non-inlined helper, so the
    // recursive `validate_phase` frame stays small in unoptimised builds.
    let mut validation_helpers = String::new();
    let mut validation_entries = Vec::new();
    for (index, a) in model.attrs.iter().enumerate() {
        let mut output = String::new();
        let output = &mut output;
        let field = &a.field;
        let err = format!(
            "invalid({}, {}, \"invalid_document\")",
            quote(id),
            quote(&a.name)
        );
        if a.required {
            writeln!(output,"if matches!(self.{field},Presence::Absent|Presence::Null) {{ return Err({err}); }}").unwrap();
        }
        if let Some((min, max)) = a.bounds {
            let mut bounds = Vec::new();
            if min > 0 {
                bounds.push(format!("(v.len() as u64) < {min}u64"));
            }
            if let Some(max) = max {
                bounds.push(format!("(v.len() as u64) > {max}u64"));
            }
            if !bounds.is_empty() {
                writeln!(
                    output,
                    "if let Presence::Value(v)=&self.{field} {{ if {} {{ return Err({err}); }} }}",
                    bounds.join(" || ")
                )
                .unwrap();
            }
        }
        if a.nested_validate {
            if a.bounded {
                writeln!(output,"if let Presence::Value(values)=&self.{field} {{ for v in values {{ v.validate_phase(choices)?; }} }}").unwrap();
            } else {
                writeln!(
                    output,
                    "if let Presence::Value(v)=&self.{field} {{ v.validate_phase(choices)?; }}"
                )
                .unwrap();
            }
        }
        if let Some(positive) = a.integer_min {
            let condition = if positive {
                "text.starts_with('-') || zero"
            } else {
                "text.starts_with('-') && !zero"
            };
            let check = format!("let text=v.as_str(); let digits=text.trim_start_matches(['-','+']); let zero=digits.bytes().all(|d|d==b'0'); if {condition} {{ return Err({err}); }}");
            if a.bounded {
                writeln!(output, "if let Presence::Value(values)=&self.{field} {{ for v in values {{ {check} }} }}").unwrap();
            } else {
                writeln!(
                    output,
                    "if let Presence::Value(v)=&self.{field} {{ {check} }}"
                )
                .unwrap();
            }
        }
        if a.hostname {
            let check = format!(
                r"let whitespace = |byte| matches!(byte, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c);
                let bytes = v.as_bytes();
                if bytes.first().is_none_or(|byte| whitespace(*byte))
                    || bytes.last().is_none_or(|byte| whitespace(*byte))
                    || bytes.contains(&b'\n') {{ return Err({err}); }}"
            );
            if a.bounded {
                writeln!(output, "if let Presence::Value(values)=&self.{field} {{ for v in values {{ {check} }} }}").unwrap();
            } else {
                writeln!(
                    output,
                    "if let Presence::Value(v)=&self.{field} {{ {check} }}"
                )
                .unwrap();
            }
        }
        if let Some(kind) = a.lexical_check {
            let check =
                format!("if !__lml_valid_lexical({kind:?}, v.as_str()) {{ return Err({err}); }}");
            if a.bounded {
                writeln!(output, "if let Presence::Value(values)=&self.{field} {{ for v in values {{ {check} }} }}").unwrap();
            } else {
                writeln!(
                    output,
                    "if let Presence::Value(v)=&self.{field} {{ {check} }}"
                )
                .unwrap();
            }
        }
        if let Some(facets) = &a.attribute_facets {
            let mut checks = Vec::new();
            if let Some(pattern) = &facets.pattern {
                checks.push(format!(
                    "if !lutaml_rs::values::facets::pattern_matches({}, {}) {{ return Err({err}); }}",
                    quote(pattern),
                    facets.text
                ));
            }
            if let Some(spec) = &facets.spec {
                checks.push(format!(
                    "let facets = {spec}; if lutaml_rs::values::facets::validate_value_facets({}, {}, &facets).is_err() {{ return Err({err}); }}",
                    quote(&facets.base),
                    facets.text
                ));
            }
            if !checks.is_empty() {
                let body = checks.join(" ");
                if a.bounded {
                    writeln!(
                        output,
                        "if let Presence::Value(values)=&self.{field} {{ for v in values {{ {body} }} }}"
                    )
                    .unwrap();
                } else {
                    writeln!(
                        output,
                        "if let Presence::Value(v)=&self.{field} {{ {body} }}"
                    )
                    .unwrap();
                }
            }
        }
        if a.named_value_check {
            let check = format!("if v.validate().is_err() {{ return Err({err}); }}");
            if a.bounded {
                writeln!(output, "if let Presence::Value(values)=&self.{field} {{ for v in values {{ {check} }} }}").unwrap();
            } else {
                writeln!(
                    output,
                    "if let Presence::Value(v)=&self.{field} {{ {check} }}"
                )
                .unwrap();
            }
        }
        if !output.is_empty() {
            let helper = format!("__lml_validate_field_{index}");
            let parameter = if a.nested_validate {
                "choices"
            } else {
                "_choices"
            };
            writeln!(validation_helpers, "#[inline(never)]\nfn {helper}(&self, {parameter}:bool)->Result<(),ValidationError>{{\n{output}Ok(()) }}").unwrap();
            validation_entries.push(format!("{name}::{helper}"));
        }
    }
    let choice_parameter = if model.choice_checks.is_empty() && validation_entries.is_empty() {
        "_choices"
    } else {
        "choices"
    };
    writeln!(
        output,
        "fn validate_phase(&self, {choice_parameter}:bool)->Result<(),ValidationError>{{"
    )
    .unwrap();
    if !validation_entries.is_empty() {
        // Leading underscores keep these fn-local names out of the model
        // namespace; the alias keeps clippy's type_complexity quiet.
        writeln!(output, "type __LmlFieldCheck = fn(&{name}, bool)->Result<(),ValidationError>;\nconst __LML_FIELDS: &[__LmlFieldCheck] = &[{}];\nfor field in __LML_FIELDS {{ field(self, choices)?; }}", validation_entries.join(", ")).unwrap();
    }
    if model.ordered_content {
        let err = format!(
            "invalid({}, \"__lml_content\", \"invalid_ordered_content\")",
            quote(id)
        );
        writeln!(
            output,
            "if matches!(self.__lml_content,Presence::Null) {{ return Err({err}); }}"
        )
        .unwrap();
        output.push_str("if let Presence::Value(tokens)=&self.__lml_content { let mut seen=std::collections::BTreeSet::new(); for token in tokens { if let Some((member,index))=token.reference() { let count=match member {\n");
        for a in &model.attrs {
            let field = &a.field;
            let (pattern, count) = if a.bounded {
                ("v", "v.len() as u64")
            } else {
                ("_", "1")
            };
            writeln!(
                output,
                "{} => match &self.{field} {{ Presence::Value({pattern})=>{count}, _=>0 }},",
                quote(&a.name)
            )
            .unwrap();
        }
        writeln!(output,"_ => return Err({err}), }}; if index>=count || !seen.insert((member,index)) {{ return Err({err}); }} }} }} }}").unwrap();
    }
    if !model.choice_checks.is_empty() {
        writeln!(output, "if choices {{ {} }}", model.choice_checks).unwrap();
    }
    output.push_str("Ok(()) }\n");
    output.push_str(&validation_helpers);
    output.push_str("}\n");
    if model.custom_initialize {
        emit_custom_initialize(output, model);
    }
}
/// Handwritten-initializer integration point for a `custom_initialize` model.
/// Serde reconstruction above stays data-only; nothing here evaluates a body
/// from the document, and the default stub fails with the named error.
fn emit_custom_initialize(output: &mut String, model: &ModelPlan) {
    let (id, name) = (&model.id, &model.name);
    writeln!(
        output,
        "impl {name} {{\n/// The source model has a handwritten initializer; serde reconstruction takes declared data only.\npub const CUSTOM_INITIALIZE: bool = true;\n/// Default stub: fails with the `custom_initialize` error until a handwritten initializer is supplied.\npub fn initialize_stub<A>(_args: A) -> Result<{name}, ValidationError> {{ Err(invalid({}, \"\", \"custom_initialize\")) }}\n/// Application construction through the stub: always the named failure.\npub fn construct<A>(args: A) -> Result<{name}, ValidationError> {{ Self::construct_with(args, Self::initialize_stub) }}\n/// Application construction through a consumer-provided initializer; its result still passes defaults and validation.\npub fn construct_with<A, F: FnOnce(A) -> Result<{name}, ValidationError>>(args: A, initializer: F) -> Result<{name}, ValidationError> {{ let mut value = initializer(args)?; value.apply_defaults()?; value.validate()?; Ok(value) }}\n}}",
        quote(id)
    )
    .unwrap();
}
fn plan_type_union(
    ty: &str,
    id: &str,
    field: &str,
    members: &[TypeRef],
    names: &BTreeMap<String, String>,
) -> ContractResult<TypeUnionPlan> {
    if members.is_empty() {
        return Err(error(
            ErrorReason::InvalidDocument,
            id,
            field,
            "union type must be a non-empty array of types",
        ));
    }
    let mut planned = Vec::new();
    for (index, member) in members.iter().enumerate() {
        let (member_ty, inner, kind) = match member {
            TypeRef::Builtin { name } => match name {
                BuiltinType::String => {
                    if index + 1 != members.len() {
                        return Err(error(
                            ErrorReason::InvalidDocument,
                            id,
                            field,
                            "a universal catch-all type must be the last union member",
                        ));
                    }
                    (
                        "String".to_owned(),
                        "String".to_owned(),
                        TypeUnionKind::String,
                    )
                }
                BuiltinType::Integer => (
                    "ExactInteger".to_owned(),
                    "ExactInteger".to_owned(),
                    TypeUnionKind::Integer,
                ),
                BuiltinType::Float => (
                    "PortableFloat".to_owned(),
                    "PortableFloat".to_owned(),
                    TypeUnionKind::Float,
                ),
                BuiltinType::Decimal => (
                    "ExactDecimal".to_owned(),
                    "ExactDecimal".to_owned(),
                    TypeUnionKind::Decimal,
                ),
                BuiltinType::Boolean => {
                    ("bool".to_owned(), "bool".to_owned(), TypeUnionKind::Boolean)
                }
                _ => {
                    return Err(error(
                        ErrorReason::UnsupportedType,
                        id,
                        field,
                        "unsupported union member type",
                    ))
                }
            },
            TypeRef::Model { id: target } => {
                let target_name = names.get(target).ok_or_else(|| {
                    error(
                        ErrorReason::DanglingReference,
                        id,
                        field,
                        "missing union member model",
                    )
                })?;
                (
                    format!("Box<{target_name}>"),
                    target_name.clone(),
                    TypeUnionKind::Model,
                )
            }
            _ => {
                return Err(error(
                    ErrorReason::UnsupportedType,
                    id,
                    field,
                    "union members must be scalar builtins or models",
                ))
            }
        };
        planned.push(TypeUnionMember {
            ty: member_ty,
            inner,
            kind,
        });
    }
    Ok(TypeUnionPlan {
        ty: ty.to_owned(),
        members: planned,
    })
}

fn emit_type_union(
    output: &mut String,
    union: &TypeUnionPlan,
    id: &str,
    field: &str,
    has_sort: bool,
) {
    let ty = &union.ty;
    writeln!(
        output,
        "#[allow(non_camel_case_types)]\n#[derive(Clone, Debug, PartialEq, Eq)]\npub enum {ty} {{"
    )
    .unwrap();
    for (index, member) in union.members.iter().enumerate() {
        writeln!(output, "    Case{index}({}),", member.ty).unwrap();
    }
    output.push_str("}\n");
    writeln!(
        output,
        "impl Serialize for {ty} {{ fn serialize<S:serde::Serializer>(&self,s:S)->Result<S::Ok,S::Error>{{ match self {{"
    )
    .unwrap();
    for (index, member) in union.members.iter().enumerate() {
        match member.kind {
            TypeUnionKind::Integer => {
                writeln!(output, "Self::Case{index}(v)=>{{ let number:serde_json::Value=serde_json::from_str(v.as_str()).map_err(serde::ser::Error::custom)?; number.serialize(s) }},").unwrap();
            }
            TypeUnionKind::Float => {
                writeln!(output, "Self::Case{index}(v)=>{{ let number=serde_json::Number::from_f64(v.get()).ok_or_else(||serde::ser::Error::custom(\"non-finite float\"))?; serde_json::Value::Number(number).serialize(s) }},").unwrap();
            }
            _ => {
                writeln!(output, "Self::Case{index}(v)=>v.serialize(s),").unwrap();
            }
        }
    }
    output.push_str("} } }\n");
    writeln!(output, "impl<'de> Deserialize<'de> for {ty} {{ fn deserialize<D:serde::Deserializer<'de>>(d:D)->Result<Self,D::Error>{{ let value=serde_json::Value::deserialize(d)?;").unwrap();
    for (index, member) in union.members.iter().enumerate() {
        match member.kind {
            TypeUnionKind::String => {
                writeln!(output, "if let serde_json::Value::String(text)=&value {{ return Ok(Self::Case{index}(text.clone())); }}").unwrap();
            }
            TypeUnionKind::Boolean => {
                writeln!(output, "match &value {{ serde_json::Value::Bool(flag)=>return Ok(Self::Case{index}(*flag)), serde_json::Value::String(text)=>if let Some(flag)=__lml_type_union_bool(text) {{ return Ok(Self::Case{index}(flag)); }}, _=>{{}} }}").unwrap();
            }
            TypeUnionKind::Integer => {
                writeln!(output, "match &value {{ serde_json::Value::String(text)=>if let Some(s)=__lml_type_union_integer(text) {{ return Ok(Self::Case{index}(ExactInteger::parse(&s).map_err(serde::de::Error::custom)?)); }}, serde_json::Value::Number(number)=>{{ let s=number.to_string(); if let Some(s)=__lml_type_union_integer(&s) {{ return Ok(Self::Case{index}(ExactInteger::parse(&s).map_err(serde::de::Error::custom)?)); }} }}, _=>{{}} }}").unwrap();
            }
            TypeUnionKind::Float => {
                writeln!(output, "match &value {{ serde_json::Value::Number(number)=>if let Some(f)=__lml_type_union_float(&number.to_string()) {{ return Ok(Self::Case{index}(PortableFloat::new(f).map_err(serde::de::Error::custom)?)); }}, serde_json::Value::String(text)=>if let Some(f)=__lml_type_union_float(text) {{ return Ok(Self::Case{index}(PortableFloat::new(f).map_err(serde::de::Error::custom)?)); }}, _=>{{}} }}").unwrap();
            }
            TypeUnionKind::Decimal => {
                writeln!(output, "match &value {{ serde_json::Value::Number(number)=>{{ let text=number.to_string(); if let Ok(decimal)=ExactDecimal::parse(&text) {{ return Ok(Self::Case{index}(decimal)); }} if let Some(f)=__lml_type_union_float(&text) {{ if let Ok(decimal)=ExactDecimal::parse(&format!(\"{{f}}\")) {{ return Ok(Self::Case{index}(decimal)); }} }} }}, serde_json::Value::String(text)=>if let Some(f)=__lml_type_union_float(text) {{ let trimmed=text.trim(); if let Ok(decimal)=ExactDecimal::parse(trimmed) {{ return Ok(Self::Case{index}(decimal)); }} if let Ok(decimal)=ExactDecimal::parse(&format!(\"{{f}}\")) {{ return Ok(Self::Case{index}(decimal)); }} }}, _=>{{}} }}").unwrap();
            }
            TypeUnionKind::Model => {
                writeln!(output, "if matches!(&value, serde_json::Value::Object(_)) {{ if let Ok(member)=serde_json::from_value::<{}>(value.clone()) {{ return Ok(Self::Case{index}(Box::new(member))); }} }}", member.inner).unwrap();
            }
        }
    }
    output.push_str("Err(serde::de::Error::custom(\"no union member conforms\")) } }\n");
    writeln!(output, "impl {ty} {{ pub fn validate(&self)->Result<(),ValidationError>{{self.validate_phase(true)}} pub fn validate_shape(&self)->Result<(),ValidationError>{{self.validate_phase(false)}}").unwrap();
    writeln!(
        output,
        "#[allow(unused_variables)]\nfn validate_phase(&self, choices:bool)->Result<(),ValidationError>{{ match self {{"
    )
    .unwrap();
    for (index, member) in union.members.iter().enumerate() {
        if member.kind == TypeUnionKind::Model {
            writeln!(
                output,
                "Self::Case{index}(v)=>{{ v.validate_phase(choices)?; Ok(()) }},"
            )
            .unwrap();
        } else {
            writeln!(output, "Self::Case{index}(_)=>Ok(()),").unwrap();
        }
    }
    output.push_str("} }\n");
    writeln!(
        output,
        "pub fn apply_defaults(&mut self)->Result<(),ValidationError>{{ match self {{"
    )
    .unwrap();
    for (index, member) in union.members.iter().enumerate() {
        if member.kind == TypeUnionKind::Model {
            writeln!(output, "Self::Case{index}(v)=>v.apply_defaults(),").unwrap();
        } else {
            writeln!(output, "Self::Case{index}(_)=>Ok(()),").unwrap();
        }
    }
    output.push_str("} }\n");
    if has_sort {
        writeln!(
            output,
            "pub(crate) fn __lml_sort_collections(&mut self) {{ match self {{"
        )
        .unwrap();
        for (index, member) in union.members.iter().enumerate() {
            if member.kind == TypeUnionKind::Model {
                writeln!(output, "Self::Case{index}(v)=>v.__lml_sort_collections(),").unwrap();
            } else {
                writeln!(output, "Self::Case{index}(_)=>{{}},").unwrap();
            }
        }
        output.push_str("} }\n");
    }
    output.push_str("}\n");
    let _ = (id, field);
}

/// The declared attribute on `model_id` that carries discriminator `wire`:
/// the attribute name itself when it matches, else the target of a key-value
/// mapping rule whose key names the wire key.
pub(crate) fn discriminator_wire_member(
    bundle: &Bundle,
    model_id: &str,
    wire: &str,
) -> Option<String> {
    let model = bundle.models.get(model_id)?;
    if model.attributes.iter().any(|a| a.name == wire) {
        return Some(wire.to_owned());
    }
    for mapping in [
        model.mappings.json.as_ref(),
        model.mappings.yaml.as_ref(),
        model.mappings.toml.as_ref(),
    ]
    .into_iter()
    .flatten()
    {
        for rule in &mapping.rules {
            if rule.key.iter().any(|key| key == wire)
                && model.attributes.iter().any(|a| a.name == rule.to)
            {
                return Some(rule.to.clone());
            }
        }
    }
    None
}

/// The JSON member name generated models carry the discriminator under: the
/// declared attribute name on the case models (which may differ from the wire
/// key), or the wire key when no case model maps an attribute for it.
pub(crate) fn discriminator_tag_key(
    bundle: &Bundle,
    declared_model: Option<&str>,
    d: &Discriminator,
) -> String {
    let mut candidates: Vec<&str> = Vec::new();
    if let Some(id) = declared_model {
        candidates.push(id);
    }
    for target in d.cases.values() {
        candidates.push(target.as_str());
    }
    for id in candidates {
        if let Some(member) = discriminator_wire_member(bundle, id, &d.attribute) {
            return member;
        }
    }
    d.attribute.clone()
}

fn scalar_member_type(
    member: &TypeRef,
    id: &str,
    field: &str,
    bundle: &Bundle,
    bindings: &TypeBindings,
) -> ContractResult<String> {
    match member {
        TypeRef::Builtin { name } => match builtin_binding(name, bindings) {
            Some(binding) => Ok(binding.rust_type.clone()),
            None => builtin(name, id, field),
        },
        TypeRef::Value { id: target } => {
            if let Some(binding) = bindings.get(target) {
                return Ok(binding.rust_type.clone());
            }
            let base = bundle
                .value_types
                .get(target)
                .map(|spec| spec.base.clone())
                .ok_or_else(|| error(ErrorReason::UnknownType, id, field, "missing value type"))?;
            builtin(&base, id, field)
        }
        TypeRef::Model { .. } | TypeRef::Union { .. } => Err(error(
            ErrorReason::UnsupportedType,
            id,
            field,
            "polymorphic scalar members must be builtin or value types",
        )),
    }
}

/// Validate one polymorphic attribute's cases and capture what emission needs.
fn plan_union(
    ty: &str,
    id: &str,
    attr: &Attribute,
    names: &BTreeMap<String, String>,
    bundle: &Bundle,
    bindings: &TypeBindings,
) -> ContractResult<UnionPlan> {
    let field = &attr.name;
    let base_target = attr.reference.clone().or(match &attr.value_type {
        TypeRef::Model { id } => Some(id.clone()),
        _ => None,
    });
    let mut cases = Vec::new();
    let mut tag_field = None;
    let mut strict = false;
    if let Some(d) = &attr.discriminator {
        strict = d.strict;
        tag_field = Some(discriminator_tag_key(bundle, base_target.as_deref(), d));
        for (tag, target) in &d.cases {
            let target_name = names.get(target).ok_or_else(|| {
                error(
                    ErrorReason::DanglingReference,
                    id,
                    field,
                    "missing discriminator target",
                )
            })?;
            let declared_attribute = discriminator_wire_member(bundle, target, &d.attribute)
                .and_then(|member| {
                    bundle.models.get(target).and_then(|model| {
                        model
                            .attributes
                            .iter()
                            .find(|a| a.name == member)
                            .map(|a| (member, a))
                    })
                });
            if let Some((_, a)) = &declared_attribute {
                let plain = matches!(
                    a.value_type,
                    TypeRef::Builtin {
                        name: BuiltinType::String | BuiltinType::Token | BuiltinType::Symbol
                    }
                ) && matches!(a.collection, Collection::Scalar(_))
                    && a.enumeration.is_none()
                    && a.discriminator.is_none()
                    && a.reference.is_none();
                if !plain {
                    return Err(error(
                        ErrorReason::UnsupportedMapping,
                        id,
                        field,
                        "discriminator attribute on a case model must be a plain string member",
                    ));
                }
            }
            cases.push(UnionCase {
                tag: Some(tag.clone()),
                target_name: target_name.clone(),
                declared: declared_attribute.map(|(member, _)| member_identifier(&member)),
            });
        }
    } else if let Some(base) = &base_target {
        let target_name = names.get(base).ok_or_else(|| {
            error(
                ErrorReason::DanglingReference,
                id,
                field,
                "missing discriminator target",
            )
        })?;
        cases.push(UnionCase {
            tag: None,
            target_name: target_name.clone(),
            declared: None,
        });
    } else {
        return Err(error(
            ErrorReason::InvalidDocument,
            id,
            field,
            "polymorphic attribute has no model target",
        ));
    }
    let scalar = match attr.scalar_members().first() {
        Some(member) => Some(UnionScalar {
            ty: scalar_member_type(member, id, field, bundle, bindings)?,
        }),
        None => None,
    };
    // The field's declared model: the case an absent tag reads as.
    let base_name = base_target.as_ref().and_then(|base| names.get(base));
    let base_index =
        base_name.and_then(|name| cases.iter().position(|case| &case.target_name == name));
    Ok(UnionPlan {
        ty: ty.to_owned(),
        field: field.to_owned(),
        tag_field,
        cases,
        scalar,
        base_index,
        strict,
    })
}
/// Emit the closed union for one polymorphic attribute. The wire form is the
/// case model's object plus the discriminator member. A case model that
/// declares the discriminator attribute (Ruby's contract) keeps it as an
/// ordinary member whose value must equal the case's tag; a case model that
/// does not declare it has the tag added and removed around the payload.
fn emit_union(output: &mut String, union: &UnionPlan, id: &str, has_sort: bool) {
    let ty = &union.ty;
    let field = &union.field;
    let cases = &union.cases;
    let scalar = union.scalar.as_ref();
    let scalar_index = cases.len();
    let tag_key = union
        .tag_field
        .as_deref()
        .map(quote)
        .unwrap_or_else(|| "\"\"".to_owned());
    writeln!(
        output,
        "#[allow(non_camel_case_types)]\n#[derive(Clone, Debug, PartialEq, Eq)]\npub enum {ty} {{"
    )
    .unwrap();
    for (index, case) in cases.iter().enumerate() {
        writeln!(output, "Case{index}(Box<{}>),", case.target_name).unwrap();
    }
    if let Some(scalar) = scalar {
        writeln!(output, "Case{scalar_index}({}),", scalar.ty).unwrap();
    }
    output.push_str("}\n");
    writeln!(output, "impl Serialize for {ty} {{ fn serialize<S:serde::Serializer>(&self,s:S)->Result<S::Ok,S::Error>{{ let value:serde_json::Value = match self {{").unwrap();
    for (index, case) in cases.iter().enumerate() {
        match &case.tag {
            Some(tag) => {
                // A declared member carries its own value: an absent tag stays
                // absent (Ruby writes nil as no attribute). Only an undeclared
                // case gets the tag added.
                let tag_expr = if case.declared.is_some() {
                    "None::<&str>".to_string()
                } else {
                    format!("Some({})", quote(tag))
                };
                writeln!(
                    output,
                    "Self::Case{index}(v) => {{ let tag={tag_expr}; let payload=serde_json::to_value(v).map_err(serde::ser::Error::custom)?; let mut payload=match payload {{ serde_json::Value::Object(m)=>m, _=>return Err(serde::ser::Error::custom(\"discriminator payload must be an object\")) }}; if let Some(tag)=tag {{ payload.insert({tag_key}.into(),serde_json::Value::String(tag.into())); }} serde_json::Value::Object(payload) }},"
                )
                .unwrap();
            }
            None => {
                // An untagged model case serializes as its own object.
                writeln!(
                    output,
                    "Self::Case{index}(v) => {{ let payload=serde_json::to_value(v).map_err(serde::ser::Error::custom)?; match payload {{ serde_json::Value::Object(_)=>payload, _=>return Err(serde::ser::Error::custom(\"discriminator payload must be an object\")) }} }},"
                )
                .unwrap();
            }
        }
    }
    if scalar.is_some() {
        writeln!(
            output,
            "Self::Case{scalar_index}(v) => serde_json::to_value(v).map_err(serde::ser::Error::custom)?,"
        )
        .unwrap();
    }
    output.push_str("}; value.serialize(s) } }\n");
    writeln!(output, "impl<'de> Deserialize<'de> for {ty} {{ fn deserialize<D:serde::Deserializer<'de>>(d:D)->Result<Self,D::Error>{{ let raw=serde_json::Value::deserialize(d)?;").unwrap();
    if let Some(scalar) = scalar {
        writeln!(
            output,
            "if !matches!(raw, serde_json::Value::Object(_)) {{ let scalar: {} = serde_json::from_value(raw).map_err(serde::de::Error::custom)?; return Ok(Self::Case{scalar_index}(scalar)); }}",
            scalar.ty
        )
        .unwrap();
    }
    if union.tag_field.is_some() {
        let payload_binding = if cases
            .iter()
            .any(|case| case.tag.is_some() && case.declared.is_none())
        {
            "let mut payload"
        } else {
            "let payload"
        };
        output.push_str(&format!("{payload_binding}=match raw {{ serde_json::Value::Object(m)=>m, _=>return Err(serde::de::Error::custom(\"expected object\")) }};"));
        writeln!(output, " let tag=match payload.get({tag_key}) {{ Some(serde_json::Value::String(t))=>Some(t.clone()), None=>None, _=>return Err(serde::de::Error::custom(\"missing discriminator\")) }}; match tag.as_deref() {{").unwrap();
        for (index, case) in cases.iter().enumerate() {
            let tag = case.tag.as_deref().expect("tagged cases carry a tag");
            let strip = if case.declared.is_some() {
                ""
            } else {
                &format!("payload.remove({tag_key}); ")
            };
            writeln!(output, "Some({}) => {{ {strip}Ok(Self::Case{index}(Box::new(serde_json::from_value(serde_json::Value::Object(payload)).map_err(serde::de::Error::custom)?))) }},", quote(tag)).unwrap();
        }
        // An absent tag reads as the base case, matching the XML reader and
        // Ruby. A hoisted class-level polymorphic_map is strict: Ruby raises
        // for a missing map key, even when the map also names the declared
        // class.
        if union.strict {
            output.push_str("None => Err(serde::de::Error::custom(\"missing discriminator\")),\n");
        } else {
            match union.base_index {
                Some(index) => writeln!(output, "None => {{ Ok(Self::Case{index}(Box::new(serde_json::from_value(serde_json::Value::Object(payload)).map_err(serde::de::Error::custom)?))) }},").unwrap(),
                None => output.push_str("None => Err(serde::de::Error::custom(\"missing discriminator\")),\n"),
            }
        }
        output.push_str("_ => Err(serde::de::Error::custom(\"unknown discriminator\")), } } }\n");
    } else {
        // An untagged model case: the single declared model is the object case.
        output.push_str("let payload=match raw { serde_json::Value::Object(m)=>m, _=>return Err(serde::de::Error::custom(\"expected object\")) }; Ok(Self::Case0(Box::new(serde_json::from_value(serde_json::Value::Object(payload)).map_err(serde::de::Error::custom)?))) } }\n");
    }
    writeln!(
        output,
        "impl {ty} {{ pub fn validate(&self)->Result<(),ValidationError>{{self.validate_phase(true)}} pub fn validate_shape(&self)->Result<(),ValidationError>{{self.validate_phase(false)}} fn validate_phase(&self,choices:bool)->Result<(),ValidationError>{{ match self {{"
    )
    .unwrap();
    for (index, case) in cases.iter().enumerate() {
        write!(
            output,
            "Self::Case{index}(v) => {{ v.validate_phase(choices)?; "
        )
        .unwrap();
        if let (Some(member), Some(tag)) = (&case.declared, &case.tag) {
            write!(output, "if let Presence::Value(t)=&v.{member} {{ if t!={} {{ return Err(invalid({}, {}, \"unknown_discriminator\")); }} }} ", quote(tag), quote(id), quote(field)).unwrap();
        }
        output.push_str("Ok(()) },\n");
    }
    if scalar.is_some() {
        writeln!(output, "Self::Case{scalar_index}(_) => Ok(()),").unwrap();
    }
    output.push_str("} } }\n");
    writeln!(
        output,
        "impl {ty} {{ pub fn apply_defaults(&mut self)->Result<(),ValidationError>{{ match self {{"
    )
    .unwrap();
    for index in 0..cases.len() {
        writeln!(output, "Self::Case{index}(v) => v.apply_defaults(),").unwrap();
    }
    if scalar.is_some() {
        writeln!(output, "Self::Case{scalar_index}(_) => Ok(()),").unwrap();
    }
    output.push_str("} } }\n");
    if has_sort {
        writeln!(
            output,
            "impl {ty} {{ pub(crate) fn __lml_sort_collections(&mut self) {{ match self {{"
        )
        .unwrap();
        for index in 0..cases.len() {
            writeln!(
                output,
                "Self::Case{index}(v) => v.__lml_sort_collections(),"
            )
            .unwrap();
        }
        if scalar.is_some() {
            writeln!(output, "Self::Case{scalar_index}(_) => {{}},").unwrap();
        }
        output.push_str("} } }\n");
    }
}
fn same_enum_literal(a: &Attribute, left: &NeutralValue, right: &NeutralValue) -> bool {
    let left = enum_literal(a, left);
    let right = enum_literal(a, right);
    if matches!(&a.value_type, TypeRef::Builtin { name } if name.is_integer()) {
        if let (NeutralValue::String(left), NeutralValue::String(right)) = (&left, &right) {
            return matches!((left.parse::<num_bigint::BigInt>(),right.parse::<num_bigint::BigInt>()),(Ok(left),Ok(right))if left==right);
        }
    }
    left == right
}
/// Ruby exports an integer default as a JSON number, but the generated
/// instance wire form of an integer is an exact string, so the default is
/// rendered to that wire form (per element for collections).
pub(crate) fn wire_default(a: &Attribute, value: &NeutralValue) -> NeutralValue {
    match value {
        NeutralValue::Array(items) => {
            NeutralValue::Array(items.iter().map(|i| wire_default(a, i)).collect())
        }
        _ => enum_literal(a, value),
    }
}
fn enum_literal(a: &Attribute, value: &NeutralValue) -> NeutralValue {
    if matches!(&a.value_type, TypeRef::Builtin { name } if name.is_integer()) {
        match value {
            NeutralValue::Signed(v) => return NeutralValue::String(v.to_string()),
            NeutralValue::Unsigned(v) => return NeutralValue::String(v.to_string()),
            _ => {}
        }
    }
    value.clone()
}
// Direct emitter callers can construct NeutralValue without the loader's
// portable integer check. Hash defaults must also fit NeutralNumber at runtime.
fn neutral_hash_literal(value: &NeutralValue) -> bool {
    const MAX_INTEGER: u64 = 9_007_199_254_740_991;
    match value {
        NeutralValue::Signed(v) => v.unsigned_abs() <= MAX_INTEGER,
        NeutralValue::Unsigned(v) => *v <= MAX_INTEGER,
        NeutralValue::Array(values) => values.iter().all(neutral_hash_literal),
        NeutralValue::Object(values) => values.values().all(neutral_hash_literal),
        _ => true,
    }
}
fn validate_literal(
    a: &Attribute,
    v: &NeutralValue,
    id: &str,
    bundle: &Bundle,
    bindings: &TypeBindings,
    realized: &BTreeMap<String, named_values::RealizedValue>,
) -> ContractResult<()> {
    // A named value type's default is a literal of its base type (Ruby `xml:lang` defaults to "en").
    let original_value_type = a.value_type.clone();
    let resolved;
    let a = match &a.value_type {
        TypeRef::Value { id: target } => match bundle.value_types.get(target) {
            Some(spec) => {
                resolved = Attribute {
                    value_type: TypeRef::Builtin {
                        name: spec.base.clone(),
                    },
                    ..a.clone()
                };
                &resolved
            }
            None => a,
        },
        _ => a,
    };
    let valid = match (&a.value_type, v) {
        (
            TypeRef::Builtin {
                name: BuiltinType::Boolean,
            },
            NeutralValue::Boolean(_),
        ) => true,
        (
            TypeRef::Builtin {
                name: BuiltinType::Hash,
            },
            NeutralValue::Object(_),
        ) => neutral_hash_literal(v),
        (
            TypeRef::Builtin {
                name: BuiltinType::String | BuiltinType::Symbol,
            },
            NeutralValue::String(_),
        ) => true,
        (TypeRef::Builtin { name }, NeutralValue::String(s))
            if lexical_scalar_type(name).is_some() =>
        {
            builtin_binding(name, bindings).is_some()
                || crate::values::lexical::canonical_builtin_text(name, s).is_ok()
        }
        (
            TypeRef::Builtin {
                name: BuiltinType::Hostname,
            },
            NeutralValue::String(s),
        ) => {
            builtin_binding(&BuiltinType::Hostname, bindings).is_some()
                || crate::values::valid_hostname(s)
        }
        (TypeRef::Builtin { name }, NeutralValue::String(s)) if name.is_integer() => match name {
            BuiltinType::PositiveInteger => crate::values::integer_in_range(s, true),
            BuiltinType::NonNegativeInteger => crate::values::integer_in_range(s, false),
            _ => crate::values::is_exact_integer(s),
        },
        (TypeRef::Builtin { name }, NeutralValue::Signed(_) | NeutralValue::Unsigned(_))
            if name.is_integer() =>
        {
            let text = serde_json::to_string(v).unwrap();
            match name {
                BuiltinType::PositiveInteger => crate::values::integer_in_range(&text, true),
                BuiltinType::NonNegativeInteger => crate::values::integer_in_range(&text, false),
                _ => true,
            }
        }
        (
            TypeRef::Builtin {
                name: BuiltinType::Decimal | BuiltinType::Rational,
            },
            NeutralValue::String(s),
        ) => crate::values::is_exact_decimal(s),
        (
            TypeRef::Builtin {
                name: BuiltinType::Float,
            },
            NeutralValue::String(s),
        ) => crate::values::canonical_float(s),
        (TypeRef::Union { members }, value) => members.iter().any(|member| {
            let mut one = a.clone();
            one.value_type = member.clone();
            match &one.value_type {
                TypeRef::Model { .. } => matches!(value, NeutralValue::Object(_)),
                _ => validate_literal(&one, value, id, bundle, bindings, realized).is_ok(),
            }
        }),
        _ => false,
    };
    if valid {
        if let TypeRef::Value { id: target } = &original_value_type {
            if let Some(value) = realized.get(target) {
                if let Some(problem) = named_values::literal_facet_problem(value, v) {
                    return Err(error(
                        ErrorReason::NonSerializableDefault,
                        id,
                        &a.name,
                        &problem,
                    ));
                }
            }
        }
        Ok(())
    } else {
        Err(error(
            ErrorReason::NonSerializableDefault,
            id,
            &a.name,
            "literal does not match declared type",
        ))
    }
}
fn validate_default(
    a: &Attribute,
    v: &NeutralValue,
    id: &str,
    bundle: &Bundle,
    bindings: &TypeBindings,
    realized: &BTreeMap<String, named_values::RealizedValue>,
) -> ContractResult<()> {
    if matches!(v, NeutralValue::Null) {
        return if a.required {
            Err(error(
                ErrorReason::NonSerializableDefault,
                id,
                &a.name,
                "required default cannot be null",
            ))
        } else {
            Ok(())
        };
    }
    let values = match (&a.collection, v) {
        (Collection::Bounded { min, max, .. }, NeutralValue::Array(v)) => {
            if (v.len() as u64) < *min || max.is_some_and(|m| (v.len() as u64) > m) {
                return Err(error(
                    ErrorReason::NonSerializableDefault,
                    id,
                    &a.name,
                    "default cardinality",
                ));
            }
            v.as_slice()
        }
        (Collection::Bounded { .. }, _) => {
            return Err(error(
                ErrorReason::NonSerializableDefault,
                id,
                &a.name,
                "collection default must be array",
            ))
        }
        _ => std::slice::from_ref(v),
    };
    for v in values {
        validate_literal(a, v, id, bundle, bindings, realized)?;
        if let Some((base, layer1, attribute_pattern)) =
            parse_attribute_facets(a, id, bundle, bindings, realized)?
        {
            let mut default_facets = layer1;
            if let Some(pattern) = attribute_pattern {
                if default_facets.pattern.is_none() {
                    default_facets.pattern = Some(pattern.clone());
                }
                default_facets.patterns.push(pattern);
            }
            if !default_facets.is_empty() {
                if let Some(problem) =
                    named_values::facets_literal_problem(&base, &default_facets, None, v)
                {
                    return Err(error(
                        ErrorReason::NonSerializableDefault,
                        id,
                        &a.name,
                        &problem,
                    ));
                }
            }
        }
        if a.enumeration
            .as_ref()
            .is_some_and(|vs| !vs.iter().any(|entry| same_enum_literal(a, entry, v)))
        {
            return Err(error(
                ErrorReason::NonSerializableDefault,
                id,
                &a.name,
                "default outside enum",
            ));
        }
    }
    Ok(())
}

impl PargBindingEmitter for RustEmitter {
    fn generate_parg_bindings(
        &self,
        bundle: &Bundle,
        bindings: &[PargClassBinding],
    ) -> ContractResult<SourceMap> {
        let hoisted = effective_discriminators(bundle)?;
        let bundle = &hoisted;
        let names = model_names(bundle)?;
        let mut output=String::from("// Compile-time PARG capture constructors; parsing and application behavior are external.\nuse super::models::*;\n");
        let mut used = BTreeSet::new();
        for binding in bindings {
            let model = bundle.models.get(&binding.model_id).ok_or_else(|| {
                error(
                    ErrorReason::DanglingReference,
                    &binding.model_id,
                    "",
                    "unknown PARG class",
                )
            })?;
            let function = format!("bind_{}", member_identifier(&binding.rule));
            if !used.insert(function.clone()) {
                return Err(error(
                    ErrorReason::ReservedMember,
                    &binding.model_id,
                    "",
                    "duplicate grammar rule function",
                ));
            }
            let mut members = BTreeSet::new();
            let mut args = Vec::new();
            let mut assignments = Vec::new();
            for (index, (capture, member)) in binding.captures.iter().enumerate() {
                if capture.is_empty() || !members.insert(member) {
                    return Err(error(
                        ErrorReason::InvalidDocument,
                        &binding.model_id,
                        member,
                        "invalid or duplicate capture member",
                    ));
                }
                let a = model
                    .attributes
                    .iter()
                    .find(|a| &a.name == member)
                    .ok_or_else(|| {
                        error(
                            ErrorReason::InvalidDocument,
                            &binding.model_id,
                            member,
                            "unknown capture member",
                        )
                    })?;
                if a.discriminator.is_some()
                    || a.enumeration.is_some()
                    || matches!(a.value_type, TypeRef::Value { .. })
                {
                    return Err(error(
                        ErrorReason::MissingTypeBinding,
                        &binding.model_id,
                        member,
                        "capture requires explicit scalar/model type",
                    ));
                }
                let ty = shape(
                    a,
                    &field_type(
                        a,
                        &binding.model_id,
                        &names,
                        bundle,
                        &TypeBindings::new(),
                        &BTreeMap::new(),
                    )?,
                );
                args.push(format!("capture_{index}: {ty}"));
                assignments.push(format!(
                    "{}: Presence::Value(capture_{index})",
                    member_identifier(member)
                ));
                writeln!(
                    output,
                    "// capture {} -> member {}",
                    quote(capture),
                    quote(member)
                )
                .unwrap();
            }
            let model_name = &names[&binding.model_id];
            if assignments.len() < model.attributes.len()
                || model.ordered_content.is_some()
                || nested_targets(bundle).contains(&binding.model_id)
                || model
                    .attributes
                    .iter()
                    .any(|a| matches!(a.default, DefaultValue::Present(_)))
            {
                assignments.push("..Default::default()".into());
            }
            writeln!(output,"pub fn {function}({})->Result<{model_name},ValidationError>{{ let mut value={model_name}{{ {} }}; value.apply_defaults()?; value.validate_shape()?; Ok(value) }}",args.join(", "),assignments.join(", ")).unwrap();
        }
        Ok(BTreeMap::from([("parg_bindings.rs".into(), output)]))
    }
}

#[cfg(test)]
mod builtin_restriction_parity {
    use super::*;
    use serde_json::json;

    fn bundle(name: &str) -> Bundle {
        serde_json::from_value(json!({"lml_bundle":1,"roots":["Numbers@default"],"models":{
            "Numbers@default":{"lml":2,"model":"Numbers","register":"default","attributes":[
                {"name":"number","type":{"kind":"builtin","name":name}},
                {"name":"items","type":{"kind":"builtin","name":name},"collection":{"min":0,"max":null}}
            ]}
        },"value_types":{},"capabilities":[]})).unwrap()
    }

    #[test]
    fn exact_literals_share_the_runtime_lexical_rules() {
        for (name, good, bad) in [
            ("integer", vec!["+1", "-0", "001"], vec!["1.", ".5", "1e2"]),
            (
                "decimal",
                vec!["+1", "-.5", ".5", "5.", "+01.20"],
                vec![".", "1e2", " 1"],
            ),
            ("positive_integer", vec!["+1", "001"], vec!["0", "-0", "-1"]),
            (
                "non_negative_integer",
                vec!["0", "-0", "+001"],
                vec!["-1", "1.", "1e2"],
            ),
        ] {
            for (inputs, accepted) in [(good, true), (bad, false)] {
                for input in inputs {
                    let mut b = bundle(name);
                    b.models.get_mut("Numbers@default").unwrap().attributes[0].default =
                        DefaultValue::Present(NeutralValue::String(input.into()));
                    let result = RustEmitter.generate_models(&b, &TypeBindings::new());
                    assert_eq!(result.is_ok(), accepted, "{name}: {input}");
                    if let Err(error) = result {
                        assert_eq!(error.reason, ErrorReason::NonSerializableDefault);
                    }
                }
            }
        }
        for name in ["positive_integer", "non_negative_integer"] {
            let mut b = bundle(name);
            b.models.get_mut("Numbers@default").unwrap().attributes[0].enumeration =
                Some(vec![NeutralValue::Signed(-1)]);
            assert_eq!(
                RustEmitter
                    .generate_models(&b, &TypeBindings::new())
                    .unwrap_err()
                    .reason,
                ErrorReason::NonSerializableDefault
            );
        }
    }

    #[test]
    fn hostname_literals_validate_and_explicit_bindings_keep_precedence() {
        let mut model = bundle("hostname");
        model.models.get_mut("Numbers@default").unwrap().attributes[0].default =
            DefaultValue::Present(NeutralValue::String(" host".into()));
        assert_eq!(
            RustEmitter
                .generate_models(&model, &TypeBindings::new())
                .unwrap_err()
                .reason,
            ErrorReason::NonSerializableDefault
        );
        let bindings = TypeBindings::from([(
            "builtin:hostname".into(),
            TypeBinding {
                rust_type: "CustomHostname".into(),
                codec: Some("hostname_codec".into()),
            },
        )]);
        let source = RustEmitter.generate_models(&model, &bindings).unwrap();
        assert!(source["models.rs"].contains("Presence<CustomHostname>"));
        assert!(!source["models.rs"].contains("let whitespace"));
    }

    #[test]
    fn generated_builtin_checks_run_for_scalars_and_collections() {
        // Compile the emitted source in an independent consumer: source-string
        // assertions alone cannot prove that the runtime checks work.
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let dir = root
            .join("target")
            .join(format!("integer-domain-consumer-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("src")).unwrap();
        let mut source = String::new();
        for (module, builtin) in [
            ("positive", "positive_integer"),
            ("nonnegative", "non_negative_integer"),
            ("hostname", "hostname"),
        ] {
            let generated = RustEmitter
                .generate_models(&bundle(builtin), &TypeBindings::new())
                .unwrap();
            source.push_str(&format!("mod {module} {{ {} }}\n", generated["models.rs"]));
        }
        let scalar_types = [
            ("token", "token"),
            ("uri", "uri"),
            ("uri_reference", "uri_reference"),
            ("email", "email"),
            ("email_address", "email_address"),
            ("ip", "ip"),
            ("ip_v4_address", "ip_v4_address"),
            ("ip_v6_address", "ip_v6_address"),
            ("uuid", "uuid"),
            ("base64_binary", "base64_binary"),
            ("hex_binary", "hex_binary"),
            ("date", "date"),
            ("date_with_timezone", "date_with_timezone"),
            ("date_time", "date_time"),
            ("date_time_with_timezone", "date_time_with_timezone"),
            ("time", "time"),
            ("time_without_date", "time_without_date"),
            ("duration", "duration"),
            ("day_time_duration", "day_time_duration"),
            ("year_month_duration", "year_month_duration"),
            ("g_year", "g_year"),
            ("g_year_month", "g_year_month"),
            ("g_month", "g_month"),
            ("g_month_day", "g_month_day"),
            ("g_day", "g_day"),
            ("idrefs", "idrefs"),
            ("nmtokens", "nmtokens"),
        ];
        let attributes: Vec<serde_json::Value> = scalar_types
            .iter()
            .map(|(field, name)| json!({"name": field, "type": {"kind": "builtin", "name": name}}))
            .collect();
        let scalar_bundle: Bundle = serde_json::from_value(json!({
            "lml_bundle": 1,
            "roots": ["Scalars@default"],
            "models": {"Scalars@default": {
                "lml": 2, "model": "Scalars", "register": "default",
                "attributes": attributes
            }},
            "value_types": {},
            "capabilities": []
        }))
        .unwrap();
        let scalars = RustEmitter
            .generate_models(&scalar_bundle, &TypeBindings::new())
            .unwrap();
        source.push_str(&format!("mod scalars {{ {} }}\n", scalars["models.rs"]));
        let union_bundle: Bundle = serde_json::from_value(json!({
            "lml_bundle": 1,
            "roots": ["Choice@default"],
            "models": {"Choice@default": {
                "lml": 2, "model": "Choice", "register": "default",
                "attributes": [
                    {"name": "value", "type": {"kind": "union", "members": [
                        {"kind": "builtin", "name": "integer"},
                        {"kind": "builtin", "name": "float"},
                        {"kind": "builtin", "name": "boolean"},
                        {"kind": "builtin", "name": "decimal"},
                        {"kind": "builtin", "name": "string"}
                    ]}},
                    {"name": "values", "type": {"kind": "union", "members": [
                        {"kind": "builtin", "name": "integer"},
                        {"kind": "builtin", "name": "string"}
                    ]}, "collection": {"min": 0, "max": null}}
                ]
            }},
            "value_types": {},
            "capabilities": []
        }))
        .unwrap();
        let union_models = RustEmitter
            .generate_models(&union_bundle, &TypeBindings::new())
            .unwrap();
        source.push_str(&format!("mod unions {{ {} }}\n", union_models["models.rs"]));
        source.push_str(r##"
#[test]
fn domains() {
    for text in ["1", "+001", "900719925474099312345678901234567890"] {
        let wire = serde_json::json!({"number":text,"items":[text]});
        let p: positive::Numbers = serde_json::from_value(wire.clone()).unwrap();
        p.validate().unwrap(); p.validate_shape().unwrap();
        let n: nonnegative::Numbers = serde_json::from_value(wire).unwrap();
        n.validate().unwrap();
    }
    for text in ["0", "-000", "-1", "-90071992547409931234567890"] {
        for field in ["number", "items"] {
            let value = if field == "items" { serde_json::json!(["1",text]) } else { serde_json::json!(text) };
            let wire = serde_json::json!({field:value});
            let p: positive::Numbers = serde_json::from_value(wire.clone()).unwrap();
            let err = p.validate().unwrap_err();
            assert_eq!(err.reason, "invalid_document");
            assert_eq!(err.model_id, "Numbers@default");
            assert_eq!(err.attribute, field);
            assert!(p.validate_shape().is_err());
            let n: nonnegative::Numbers = serde_json::from_value(wire).unwrap();
            assert_eq!(n.validate().is_ok(), text == "0" || text == "-000");
        }
    }
    positive::Numbers::default().validate().unwrap();
    let null: positive::Numbers = serde_json::from_str(r#"{"number":null,"items":[]}"#).unwrap();
    null.validate().unwrap();
}
#[test]
fn hostnames() {
    for text in ["x", "例.example", "two words", "a\rb", "\u{00a0}"] {
        let wire = serde_json::json!({"number":text,"items":[text]});
        let model: hostname::Numbers = serde_json::from_value(wire).unwrap();
        model.validate_shape().unwrap();
    }
    for text in ["", " leading", "trailing\t", "a\nb", "\u{000b}host"] {
        for field in ["number", "items"] {
            let value = if field == "items" { serde_json::json!(["ok",text]) } else { serde_json::json!(text) };
            let model: hostname::Numbers = serde_json::from_value(serde_json::json!({field:value})).unwrap();
            let error = model.validate_shape().unwrap_err();
            assert_eq!(error.reason, "invalid_document");
            assert_eq!(error.attribute, field);
        }
    }
}
#[test]
fn scalar_codecs() {
    let wire = serde_json::json!({
        "token":"token_1","uri":"https://example.com/a","uri_reference":"relative/path",
        "email":"a@b.example","email_address":"a@b@c","ip":"192.0.2.1",
        "ip_v4_address":"192.0.2.1","ip_v6_address":"fe80::1%eth0",
        "uuid":"123e4567-e89b-42d3-a456-426614174000",
        "base64_binary":"SGVsbG8=","hex_binary":"0aFF",
        "date":"2019-12-02+08:00","date_with_timezone":"2024-01-01Z",
        "date_time":"2018-04-15T10:30:00.500Z",
        "date_time_with_timezone":"2024-01-01T12:00:00Z",
        "time":"2024-01-01T12:00:00Z","time_without_date":"12:34:56.789",
        "duration":"P1Y2M3DT4H5M6S","day_time_duration":"P1DT2H",
        "year_month_duration":"-P9M",
        "g_year":"2026Z","g_year_month":"0942-01Z","g_month":"--11",
        "g_month_day":"--11-24","g_day":"---24Z",
        "idrefs":"a1 b2","nmtokens":"en-US de-DE"
    });
    let model: scalars::Scalars = serde_json::from_value(wire.clone()).unwrap();
    let back = serde_json::to_value(&model).unwrap();
    assert_eq!(back["date"], "2019-12-02T00:00:00+08:00");
    assert_eq!(back["date_with_timezone"], "2024-01-01T00:00:00+00:00");
    assert_eq!(back["date_time"], "2018-04-15T10:30:00.500+00:00");
    assert_eq!(back["date_time_with_timezone"], "2024-01-01T12:00:00+00:00");
    assert_eq!(back["time"], "2024-01-01T12:00:00Z");
    assert_eq!(back["time_without_date"], "12:34:56");
    assert_eq!(back["token"], "token_1");
    for (field, bad) in [("date", "2023-02-29")] {
        let mut bad_wire = wire.clone();
        bad_wire[field] = serde_json::json!(bad);
        assert!(
            serde_json::from_value::<scalars::Scalars>(bad_wire).is_err(),
            "{field} {bad}"
        );
    }
    // Ruby's string-backed builtins cast verbatim; pattern-facet types report
    // invalid forms from validate/validate_shape.
    for (field, bad) in [
        ("token", "a b"),
        ("email_address", "missing-at"),
        ("uri_reference", " bad "),
        ("ip_v6_address", "xyz"),
        ("uuid", "123e4567-e89b-12d3-a456-426614174000"),
    ] {
        let mut bad_wire = wire.clone();
        bad_wire[field] = serde_json::json!(bad);
        let model: scalars::Scalars = serde_json::from_value(bad_wire)
            .unwrap_or_else(|error| panic!("{field} {bad}: {error}"));
        assert_eq!(serde_json::to_value(&model).unwrap()[field], bad);
        assert!(model.validate_shape().is_err(), "{field} {bad}");
    }
    // Ruby's IdRefs/NmTokens have no pattern facet: invalid members cast
    // verbatim and model validate reports nothing; valid_* predicates carry
    // the lexical verdict.
    for (field, bad) in [
        ("g_month", "--13"),
        ("base64_binary", "abc"),
        ("idrefs", "1a"),
        ("nmtokens", "a,b"),
    ] {
        let mut bad_wire = wire.clone();
        bad_wire[field] = serde_json::json!(bad);
        let model: scalars::Scalars = serde_json::from_value(bad_wire).unwrap();
        assert_eq!(serde_json::to_value(&model).unwrap()[field], bad);
        model.validate_shape().unwrap();
    }
}

#[test]
fn unions() {
    let wire = serde_json::json!({"value": 42, "values": [7, "seven"]});
    let model: unions::Choice = serde_json::from_value(wire).unwrap();
    match &model.value {
        unions::Presence::Value(unions::Choice_value_Union::Case0(v)) => assert_eq!(v.as_str(), "42"),
        other => panic!("unexpected value variant: {other:?}"),
    }
    match &model.values {
        unions::Presence::Value(items) => {
            assert!(matches!(items[0], unions::Choice_values_Union::Case0(_)));
            assert!(matches!(items[1], unions::Choice_values_Union::Case1(_)));
        }
        other => panic!("unexpected values: {other:?}"),
    }
    let back = serde_json::to_value(&model).unwrap();
    assert_eq!(back["value"], 42);
    assert_eq!(back["values"], serde_json::json!([7, "seven"]));
    let text: unions::Choice =
        serde_json::from_value(serde_json::json!({"value": "hello"})).unwrap();
    assert!(matches!(
        text.value,
        unions::Presence::Value(unions::Choice_value_Union::Case4(_))
    ));
    let flag: unions::Choice =
        serde_json::from_value(serde_json::json!({"value": "true"})).unwrap();
    assert!(matches!(
        flag.value,
        unions::Presence::Value(unions::Choice_value_Union::Case2(true))
    ));
    assert!(serde_json::from_value::<unions::Choice>(
        serde_json::json!({"values": ["ok", true]})
    )
    .is_err());
}

"##);
        std::fs::write(dir.join("src/lib.rs"), source).unwrap();
        std::fs::write(dir.join("Cargo.toml"), format!("[package]\nname=\"integer-domain-consumer\"\nversion=\"0.0.0\"\nedition=\"2021\"\n[dependencies]\nlutaml-rs={{path={:?},default-features=false,features=[\"runtime\"]}}\nserde={{version=\"1.0\",features=[\"derive\"]}}\nserde_json={{version=\"1.0\",features=[\"arbitrary_precision\",\"preserve_order\"]}}\nmoxml=\"=0.1.19\"\nleptris=\"=1.10.41\"\nteptris=\"=0.4.13\"\nyeptris=\"=0.6.132\"\n", std::path::Path::new(env!("CARGO_MANIFEST_DIR")).to_str().unwrap())).unwrap();
        let result = std::process::Command::new(env!("CARGO"))
            .args(["test", "--offline", "--manifest-path"])
            .arg(dir.join("Cargo.toml"))
            .env(
                "CARGO_TARGET_DIR",
                root.join("target/integer-domain-consumer-build"),
            )
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
    }
}
