//! Closed, unbound string enumerations reuse the existing static enum emitter.
//! Other named semantics retain their explicit trusted-binding requirement.
use super::*;

pub(crate) fn realize_named_enums(
    bundle: &mut Bundle,
    bindings: &TypeBindings,
) -> ContractResult<()> {
    let definitions = &bundle.value_types;
    for (model_id, model) in &mut bundle.models {
        for attribute in &mut model.attributes {
            let TypeRef::Value { id } = &attribute.value_type else {
                continue;
            };
            if bindings.contains_key(id)
                || attribute.enumeration.is_some()
                || attribute.reference.is_some()
                || attribute.discriminator.is_some()
            {
                continue;
            }
            let Some(spec) = definitions.get(id) else {
                continue;
            };
            if spec.base != BuiltinType::String || spec.facets.len() != 1 {
                continue;
            }
            let Some(NeutralValue::Array(values)) = spec.facets.get("enumeration") else {
                continue;
            };
            if values.is_empty()
                || values
                    .iter()
                    .any(|value| !matches!(value, NeutralValue::String(_)))
            {
                return Err(error(
                    ErrorReason::InvalidDocument,
                    model_id,
                    &attribute.name,
                    "named string enumeration needs a nonempty string array",
                ));
            }
            attribute.value_type = TypeRef::Builtin {
                name: BuiltinType::String,
            };
            attribute.enumeration = Some(values.clone());
        }
    }
    Ok(())
}

/// Parsed facet set used by the generator (kept independent of the portable
/// importer so every generator consumer compiles the same source).
#[derive(Clone, Debug, Default)]
pub(crate) struct ValueFacets {
    pub length: Option<u64>,
    pub min_length: Option<u64>,
    pub max_length: Option<u64>,
    pub pattern: Option<String>,
    pub min_inclusive: Option<String>,
    pub max_inclusive: Option<String>,
    pub min_exclusive: Option<String>,
    pub max_exclusive: Option<String>,
    pub total_digits: Option<u64>,
    pub fraction_digits: Option<u64>,
    pub white_space: Option<&'static str>,
    pub enumeration: Option<Vec<NeutralValue>>,
}

const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;

fn facet_count(value: &NeutralValue) -> Option<u64> {
    match value {
        NeutralValue::Unsigned(n) if *n <= MAX_SAFE_INTEGER => Some(*n),
        NeutralValue::Signed(n) if *n >= 0 && (*n as u64) <= MAX_SAFE_INTEGER => Some(*n as u64),
        _ => None,
    }
}

fn facet_bound(value: &NeutralValue) -> Option<String> {
    match value {
        NeutralValue::String(text) if !text.is_empty() => Some(text.clone()),
        NeutralValue::Unsigned(n) if *n <= MAX_SAFE_INTEGER => Some(n.to_string()),
        NeutralValue::Signed(n) if n.unsigned_abs() <= MAX_SAFE_INTEGER => Some(n.to_string()),
        _ => None,
    }
}

impl ValueFacets {
    fn parse(raw: &BTreeMap<String, NeutralValue>) -> Option<Self> {
        let mut facets = ValueFacets::default();
        for (name, value) in raw {
            match name.as_str() {
                "length" | "min_length" | "max_length" | "total_digits" | "fraction_digits" => {
                    let count = facet_count(value)?;
                    if name == "total_digits" && count == 0 {
                        return None;
                    }
                    match name.as_str() {
                        "length" => facets.length = Some(count),
                        "min_length" => facets.min_length = Some(count),
                        "max_length" => facets.max_length = Some(count),
                        "total_digits" => facets.total_digits = Some(count),
                        _ => facets.fraction_digits = Some(count),
                    }
                }
                "pattern" => match value {
                    NeutralValue::String(text)
                        if !text.is_empty() && crate::values::facets::pattern_compiles(text) =>
                    {
                        facets.pattern = Some(text.clone())
                    }
                    _ => return None,
                },
                "white_space" => {
                    facets.white_space = Some(match value {
                        NeutralValue::String(text) if text == "preserve" => "preserve",
                        NeutralValue::String(text) if text == "replace" => "replace",
                        NeutralValue::String(text) if text == "collapse" => "collapse",
                        _ => return None,
                    })
                }
                "min_inclusive" | "max_inclusive" | "min_exclusive" | "max_exclusive" => {
                    let text = facet_bound(value)?;
                    match name.as_str() {
                        "min_inclusive" => facets.min_inclusive = Some(text),
                        "max_inclusive" => facets.max_inclusive = Some(text),
                        "min_exclusive" => facets.min_exclusive = Some(text),
                        _ => facets.max_exclusive = Some(text),
                    }
                }
                "enumeration" => match value {
                    NeutralValue::Array(items) => facets.enumeration = Some(items.clone()),
                    _ => return None,
                },
                "source_binding_v1" => {
                    if *value != NeutralValue::Boolean(true) {
                        return None;
                    }
                }
                _ => return None,
            }
        }
        Some(facets)
    }
}

/// A named value type the generator can realize directly from its declared
/// base and facets. Trusted `TypeBindings` always take precedence; a type with
/// only an enumeration on a string base keeps the existing enum realization.
#[derive(Clone, Debug)]
pub(crate) struct RealizedValue {
    pub type_name: String,
    pub base: BuiltinType,
    pub facets: ValueFacets,
    pub enumeration: Option<Vec<String>>,
}

fn is_string_family(base: &BuiltinType) -> bool {
    matches!(
        base,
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
    )
}

fn is_numeric_family(base: &BuiltinType) -> bool {
    base.is_integer()
        || matches!(
            base,
            BuiltinType::Decimal | BuiltinType::Rational | BuiltinType::Float
        )
}

fn is_temporal_family(base: &BuiltinType) -> bool {
    matches!(
        base,
        BuiltinType::Date
            | BuiltinType::DateWithTimezone
            | BuiltinType::DateTime
            | BuiltinType::DateTimeWithTimezone
            | BuiltinType::Time
    )
}

fn is_realizable_base(base: &BuiltinType) -> bool {
    is_string_family(base) || is_numeric_family(base) || is_temporal_family(base)
}

/// Convert one facet enumeration literal to the string compared by the
/// generated validator.  Composite literals cannot be realized.
fn enum_literal_text(value: &NeutralValue) -> Option<String> {
    match value {
        NeutralValue::String(text) => Some(text.clone()),
        NeutralValue::Signed(number) => Some(number.to_string()),
        NeutralValue::Unsigned(number) => Some(number.to_string()),
        NeutralValue::Boolean(flag) => Some(flag.to_string()),
        _ => None,
    }
}

/// Decide whether an unbound named value type can be realized as a generated
/// newtype with runtime facet validation.
pub(crate) fn realizable_value(
    id: &str,
    spec: &ValueType,
    bindings: &TypeBindings,
) -> Option<RealizedValue> {
    if bindings.contains_key(id) {
        return None;
    }
    if spec.facets.contains_key("source_binding_v1") || spec.facets.is_empty() {
        return None;
    }
    if !is_realizable_base(&spec.base) {
        return None;
    }
    let facets = ValueFacets::parse(&spec.facets)?;
    // The closed string enumeration path converts the attribute to a builtin
    // enum; keep that representation rather than wrapping it in a newtype.
    if facets.pattern.is_none()
        && facets.white_space.is_none()
        && facets.length.is_none()
        && facets.min_length.is_none()
        && facets.max_length.is_none()
        && facets.min_inclusive.is_none()
        && facets.max_inclusive.is_none()
        && facets.min_exclusive.is_none()
        && facets.max_exclusive.is_none()
        && facets.total_digits.is_none()
        && facets.fraction_digits.is_none()
        && facets.enumeration.is_some()
        && spec.base == BuiltinType::String
    {
        return None;
    }
    let string_allowed = is_string_family(&spec.base);
    if facets.pattern.is_some() && !string_allowed {
        return None;
    }
    if (facets.length.is_some() || facets.min_length.is_some() || facets.max_length.is_some())
        && !string_allowed
    {
        return None;
    }
    if facets.white_space.is_some() && !string_allowed {
        return None;
    }
    if (facets.total_digits.is_some() || facets.fraction_digits.is_some())
        && !(spec.base.is_integer()
            || matches!(spec.base, BuiltinType::Decimal | BuiltinType::Rational))
    {
        return None;
    }
    let ordered = facets.min_inclusive.is_some()
        || facets.max_inclusive.is_some()
        || facets.min_exclusive.is_some()
        || facets.max_exclusive.is_some();
    if ordered && !(is_numeric_family(&spec.base) || is_temporal_family(&spec.base)) {
        return None;
    }
    if spec.base == BuiltinType::Float
        && (facets.pattern.is_some()
            || facets.length.is_some()
            || facets.min_length.is_some()
            || facets.max_length.is_some()
            || facets.total_digits.is_some()
            || facets.fraction_digits.is_some())
    {
        return None;
    }
    if ordered {
        for bound in [
            facets.min_inclusive.as_deref(),
            facets.max_inclusive.as_deref(),
            facets.min_exclusive.as_deref(),
            facets.max_exclusive.as_deref(),
        ]
        .into_iter()
        .flatten()
        {
            let ok = if is_temporal_family(&spec.base) {
                crate::values::facets::temporal_parse_ok(bound)
            } else {
                crate::values::facets::parse_decimal_extended(bound).is_some()
            };
            if !ok {
                return None;
            }
        }
    }
    let enumeration = match &facets.enumeration {
        Some(values) => {
            let mut out = Vec::with_capacity(values.len());
            for value in values {
                out.push(enum_literal_text(value)?);
            }
            Some(out)
        }
        None => None,
    };
    Some(RealizedValue {
        type_name: format!("LutamlValueType_{}", member_identifier(id)),
        base: spec.base.clone(),
        facets,
        enumeration,
    })
}

/// Realize every unbound named value type this generator can represent.
pub(crate) fn realize_named_values(
    bundle: &Bundle,
    bindings: &TypeBindings,
    used_names: &mut std::collections::BTreeSet<String>,
) -> ContractResult<std::collections::BTreeMap<String, RealizedValue>> {
    let mut realized = std::collections::BTreeMap::new();
    for (id, spec) in &bundle.value_types {
        let Some(value) = realizable_value(id, spec, bindings) else {
            continue;
        };
        if !used_names.insert(value.type_name.clone()) {
            return Err(error(
                ErrorReason::ReservedMember,
                id,
                "",
                "generated named value type name collision",
            ));
        }
        realized.insert(id.clone(), value);
    }
    Ok(realized)
}

/// Build the runtime facet specification call expression for generated code.
pub(crate) fn facet_spec_literal(value: &RealizedValue) -> String {
    let mut fields = Vec::new();
    if let Some(count) = value.facets.length {
        fields.push(format!("length: Some({count}u64)"));
    }
    if let Some(count) = value.facets.min_length {
        fields.push(format!("min_length: Some({count}u64)"));
    }
    if let Some(count) = value.facets.max_length {
        fields.push(format!("max_length: Some({count}u64)"));
    }
    if let Some(pattern) = &value.facets.pattern {
        fields.push(format!("pattern: Some({})", quote(pattern)));
    }
    if let Some(bound) = &value.facets.min_inclusive {
        fields.push(format!("min_inclusive: Some({})", quote(bound)));
    }
    if let Some(bound) = &value.facets.max_inclusive {
        fields.push(format!("max_inclusive: Some({})", quote(bound)));
    }
    if let Some(bound) = &value.facets.min_exclusive {
        fields.push(format!("min_exclusive: Some({})", quote(bound)));
    }
    if let Some(bound) = &value.facets.max_exclusive {
        fields.push(format!("max_exclusive: Some({})", quote(bound)));
    }
    if let Some(count) = value.facets.total_digits {
        fields.push(format!("total_digits: Some({count}u64)"));
    }
    if let Some(count) = value.facets.fraction_digits {
        fields.push(format!("fraction_digits: Some({count}u64)"));
    }
    if let Some(values) = &value.enumeration {
        let literals = values
            .iter()
            .map(|literal| quote(literal))
            .collect::<Vec<_>>()
            .join(", ");
        fields.push(format!("enumeration: Some(&[{literals}])"));
    }
    format!(
        "lutaml_rs::values::facets::FacetSpec {{ {}, ..Default::default() }}",
        fields.join(", ")
    )
}

/// Whether the declared value type is realized for an attribute with no
/// attribute-level enumeration/discriminator override.
pub(crate) fn attribute_realized<'a>(
    attribute: &Attribute,
    realized: &'a std::collections::BTreeMap<String, RealizedValue>,
) -> Option<&'a RealizedValue> {
    if attribute.enumeration.is_some()
        || attribute.reference.is_some()
        || attribute.discriminator.is_some()
    {
        return None;
    }
    match &attribute.value_type {
        TypeRef::Value { id } => realized.get(id),
        _ => None,
    }
}

/// Validate a default or enum literal against a realized value's facets.
pub(crate) fn literal_facet_problem(
    value: &RealizedValue,
    literal: &NeutralValue,
) -> Option<String> {
    let text = match literal {
        NeutralValue::String(text) => text.clone(),
        NeutralValue::Signed(number) => number.to_string(),
        NeutralValue::Unsigned(number) => number.to_string(),
        NeutralValue::Boolean(flag) => flag.to_string(),
        _ => return Some("literal has no scalar text form".into()),
    };
    let base = serde_json::to_value(&value.base)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))?;
    let mut facets = crate::values::facets::FacetSpec::default();
    let enumeration: Option<Vec<&str>> = value
        .enumeration
        .as_ref()
        .map(|values| values.iter().map(String::as_str).collect());
    facets.length = value.facets.length;
    facets.min_length = value.facets.min_length;
    facets.max_length = value.facets.max_length;
    facets.pattern = value.facets.pattern.as_deref();
    facets.min_inclusive = value.facets.min_inclusive.as_deref();
    facets.max_inclusive = value.facets.max_inclusive.as_deref();
    facets.min_exclusive = value.facets.min_exclusive.as_deref();
    facets.max_exclusive = value.facets.max_exclusive.as_deref();
    facets.total_digits = value.facets.total_digits;
    facets.fraction_digits = value.facets.fraction_digits;
    facets.enumeration = enumeration.as_deref();
    crate::values::facets::validate_literal_against_facets(&base, &text, &facets)
}
