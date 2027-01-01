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
    /// Every accumulated pattern (Ruby facet patterns are conjunctive).
    pub patterns: Vec<String>,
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
    fn parse_result(raw: &BTreeMap<String, NeutralValue>) -> Result<Self, String> {
        let mut facets = ValueFacets::default();
        for (name, value) in raw {
            match name.as_str() {
                "length" | "min_length" | "max_length" | "total_digits" | "fraction_digits" => {
                    let count = facet_count(value)
                        .ok_or_else(|| format!("facet {name} must be a nonnegative integer"))?;
                    if name == "total_digits" && count == 0 {
                        return Err("total_digits must be positive".into());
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
                    NeutralValue::String(text) if !text.is_empty() => {
                        if let Some(refusal) = crate::values::facets::pattern_refusal(text) {
                            return Err(format!("facet pattern is not portable: {refusal}"));
                        }
                        facets.pattern = Some(text.clone());
                        facets.patterns.push(text.clone());
                    }
                    _ => return Err("facet pattern must be a non-empty string".into()),
                },
                "white_space" => {
                    facets.white_space = Some(match value {
                        NeutralValue::String(text) if text == "preserve" => "preserve",
                        NeutralValue::String(text) if text == "replace" => "replace",
                        NeutralValue::String(text) if text == "collapse" => "collapse",
                        _ => return Err("unknown white_space mode".into()),
                    })
                }
                "min_inclusive" | "max_inclusive" | "min_exclusive" | "max_exclusive" => {
                    let text = facet_bound(value).ok_or_else(|| {
                        format!("facet {name} bound must be an integer or string")
                    })?;
                    match name.as_str() {
                        "min_inclusive" => facets.min_inclusive = Some(text),
                        "max_inclusive" => facets.max_inclusive = Some(text),
                        "min_exclusive" => facets.min_exclusive = Some(text),
                        _ => facets.max_exclusive = Some(text),
                    }
                }
                "enumeration" => match value {
                    NeutralValue::Array(items) => facets.enumeration = Some(items.clone()),
                    _ => return Err("facet enumeration must be an array".into()),
                },
                "source_binding_v1" => {
                    if *value != NeutralValue::Boolean(true) {
                        return Err("source binding marker must be true".into());
                    }
                }
                other => return Err(format!("unknown facet {other}")),
            }
        }
        Ok(facets)
    }

    fn parse(raw: &BTreeMap<String, NeutralValue>) -> Option<Self> {
        Self::parse_result(raw).ok()
    }

    /// Parse Layer-1 attribute facets. Ruby's `signed: false` lowers to
    /// `min_inclusive: 0`; `signed` must be boolean and numeric bases only.
    /// The Layer-1 `pattern` option is returned separately because Ruby
    /// validates it before the restriction facet set.
    pub(crate) fn parse_attribute(
        raw: &BTreeMap<String, NeutralValue>,
        base: &BuiltinType,
    ) -> Result<(Self, Option<String>), String> {
        let mut normalized = raw.clone();
        for key in ["white_space", "enumeration", "source_binding_v1"] {
            if normalized.contains_key(key) {
                return Err(format!(
                    "{key} is a named value type facet, not an attribute facet"
                ));
            }
        }
        let signed = match normalized.remove("signed") {
            None => None,
            Some(NeutralValue::Boolean(flag)) => Some(flag),
            Some(_) => return Err("`signed` must be true or false".into()),
        };
        if let Some(flag) = signed {
            if !is_numeric_family(base) {
                return Err("`signed` is only allowed for numeric types".into());
            }
            if !flag {
                let lower_than_zero = match normalized.get("min_inclusive") {
                    None => true,
                    Some(NeutralValue::String(text)) => {
                        crate::values::facets::parse_decimal_extended(text)
                            .zip(crate::values::facets::parse_decimal_extended("0"))
                            .is_some_and(|(value, zero)| value < zero)
                    }
                    Some(NeutralValue::Signed(number)) => *number < 0,
                    Some(NeutralValue::Unsigned(_)) => false,
                    Some(_) => false,
                };
                if lower_than_zero {
                    normalized.insert("min_inclusive".into(), NeutralValue::String("0".into()));
                }
            }
        }
        let mut facets = Self::parse_result(&normalized)?;
        let attribute_pattern = facets.pattern.clone();
        facets.pattern = None;
        facets.patterns.clear();
        Ok((facets, attribute_pattern))
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.length.is_none()
            && self.min_length.is_none()
            && self.max_length.is_none()
            && self.pattern.is_none()
            && self.patterns.is_empty()
            && self.min_inclusive.is_none()
            && self.max_inclusive.is_none()
            && self.min_exclusive.is_none()
            && self.max_exclusive.is_none()
            && self.total_digits.is_none()
            && self.fraction_digits.is_none()
            && self.white_space.is_none()
            && self.enumeration.is_none()
    }

    /// Check facet applicability against the declared base (Ruby
    /// `RestrictionValidation#validate_restriction_configuration!`).
    pub(crate) fn check_applicability(base: &BuiltinType, facets: &Self) -> Result<(), String> {
        let ordered = facets.min_inclusive.is_some()
            || facets.max_inclusive.is_some()
            || facets.min_exclusive.is_some()
            || facets.max_exclusive.is_some();
        if ordered && !(is_numeric_family(base) || is_temporal_family(base)) {
            return Err(
                "`min`, `max`, `inclusive` and `exclusive` are only allowed for numeric types or temporal (date/time) types"
                    .into(),
            );
        }
        if (facets.length.is_some()
            || facets.min_length.is_some()
            || facets.max_length.is_some()
            || facets.pattern.is_some()
            || !facets.patterns.is_empty()
            || facets.white_space.is_some())
            && !is_string_family(base)
        {
            return Err(
                "length, pattern and white_space facets are only allowed for string types".into(),
            );
        }
        if (facets.total_digits.is_some() || facets.fraction_digits.is_some())
            && !(base.is_integer() || matches!(base, BuiltinType::Decimal | BuiltinType::Rational))
        {
            return Err(
                "`total_digits` and `fraction_digits` are only allowed for integer and decimal types"
                    .into(),
            );
        }
        Ok(())
    }

    /// Conjunctive merge of two facet layers (`self` = Layer-1 attribute
    /// facets, `other` = Layer-2 named value facets) using Ruby's
    /// `Type::Value.tighter_facet` rules.
    pub(crate) fn merge_with(&self, other: &Self, base: &BuiltinType) -> Result<Self, String> {
        let mut out = self.clone();
        if let (Some(a), Some(b)) = (self.length, other.length) {
            if a != b {
                return Err(format!("conflicting `length` facets: {a} and {b}"));
            }
        }
        out.length = self.length.or(other.length);
        out.min_length = merge_count(self.min_length, other.min_length, true);
        out.max_length = merge_count(self.max_length, other.max_length, false);
        out.total_digits = merge_count(self.total_digits, other.total_digits, false);
        out.fraction_digits = merge_count(self.fraction_digits, other.fraction_digits, false);
        out.white_space = match (self.white_space, other.white_space) {
            (Some(a), Some(b)) => Some(match (a, b) {
                ("preserve", _) => b,
                (_, "preserve") => a,
                ("replace", _) => b,
                (_, "replace") => a,
                _ => "collapse",
            }),
            (a, b) => a.or(b),
        };
        out.patterns = self
            .patterns
            .iter()
            .chain(other.patterns.iter())
            .cloned()
            .collect();
        if out.patterns.is_empty() {
            if let Some(pattern) = other.pattern.clone() {
                out.patterns.push(pattern);
            }
        }
        out.pattern = out.patterns.first().cloned();
        out.min_inclusive = tighter_bound(
            self.min_inclusive.as_deref(),
            other.min_inclusive.as_deref(),
            true,
            base,
        )?;
        out.min_exclusive = tighter_bound(
            self.min_exclusive.as_deref(),
            other.min_exclusive.as_deref(),
            true,
            base,
        )?;
        out.max_inclusive = tighter_bound(
            self.max_inclusive.as_deref(),
            other.max_inclusive.as_deref(),
            false,
            base,
        )?;
        out.max_exclusive = tighter_bound(
            self.max_exclusive.as_deref(),
            other.max_exclusive.as_deref(),
            false,
            base,
        )?;
        if let (Some(inclusive), Some(exclusive)) = (&out.min_inclusive, &out.min_exclusive) {
            if compare_bounds(base, inclusive, exclusive)? == std::cmp::Ordering::Greater {
                out.min_exclusive = None;
            } else {
                out.min_inclusive = None;
            }
        }
        if let (Some(inclusive), Some(exclusive)) = (&out.max_inclusive, &out.max_exclusive) {
            if compare_bounds(base, inclusive, exclusive)? == std::cmp::Ordering::Less {
                out.max_exclusive = None;
            } else {
                out.max_inclusive = None;
            }
        }
        out.enumeration = match (&self.enumeration, &other.enumeration) {
            (Some(a), Some(b)) => {
                let intersection: Vec<NeutralValue> =
                    a.iter().filter(|item| b.contains(item)).cloned().collect();
                if intersection.is_empty() {
                    return Err("enumeration allows no values".into());
                }
                Some(intersection)
            }
            (Some(a), None) => Some(a.clone()),
            (None, Some(b)) => Some(b.clone()),
            (None, None) => None,
        };
        out.check_consistency(base)?;
        Ok(out)
    }

    pub(crate) fn check_consistency(&self, base: &BuiltinType) -> Result<(), String> {
        if let (Some(min), Some(max)) = (self.min_length, self.max_length) {
            if min > max {
                return Err(format!("min_length ({min}) exceeds max_length ({max})"));
            }
        }
        if let (Some(fraction), Some(total)) = (self.fraction_digits, self.total_digits) {
            if fraction > total {
                return Err(format!(
                    "fraction_digits ({fraction}) exceeds total_digits ({total})"
                ));
            }
        }
        if let Some(length) = self.length {
            if self.min_length.is_some_and(|min| length < min)
                || self.max_length.is_some_and(|max| length > max)
            {
                return Err(format!(
                    "length ({length}) is outside [{:?}, {:?}]",
                    self.min_length, self.max_length
                ));
            }
        }
        for (lower, lower_exclusive) in [
            (self.min_inclusive.as_deref(), false),
            (self.min_exclusive.as_deref(), true),
        ] {
            for (upper, upper_exclusive) in [
                (self.max_inclusive.as_deref(), false),
                (self.max_exclusive.as_deref(), true),
            ] {
                if let (Some(lo), Some(hi)) = (lower, upper) {
                    let ordering = compare_bounds(base, lo, hi)?;
                    if ordering == std::cmp::Ordering::Greater
                        || (ordering == std::cmp::Ordering::Equal
                            && (lower_exclusive || upper_exclusive))
                    {
                        return Err("ordered bounds define an empty interval".into());
                    }
                }
            }
        }
        Ok(())
    }
}

fn merge_count(left: Option<u64>, right: Option<u64>, minimum: bool) -> Option<u64> {
    match (left, right) {
        (Some(a), Some(b)) => Some(if minimum { a.max(b) } else { a.min(b) }),
        (a, b) => a.or(b),
    }
}

fn compare_bounds(
    base: &BuiltinType,
    left: &str,
    right: &str,
) -> Result<std::cmp::Ordering, String> {
    if is_temporal_family(base) {
        crate::values::facets::temporal_compare(left, right)
            .ok_or_else(|| "temporal facet bound requires a date/time string".to_owned())
    } else if *base == BuiltinType::Float {
        let left = crate::values::facets::ruby_string_to_f(left);
        let right = crate::values::facets::ruby_string_to_f(right);
        Ok(left
            .partial_cmp(&right)
            .unwrap_or(std::cmp::Ordering::Equal))
    } else {
        let left = crate::values::facets::parse_decimal_extended(left)
            .ok_or_else(|| format!("facet bound {left:?} is not a decimal number"))?;
        let right = crate::values::facets::parse_decimal_extended(right)
            .ok_or_else(|| format!("facet bound {right:?} is not a decimal number"))?;
        Ok(left.cmp(&right))
    }
}

fn tighter_bound(
    left: Option<&str>,
    right: Option<&str>,
    minimum: bool,
    base: &BuiltinType,
) -> Result<Option<String>, String> {
    match (left, right) {
        (None, None) => Ok(None),
        (Some(value), None) | (None, Some(value)) => Ok(Some(value.to_owned())),
        (Some(a), Some(b)) => {
            let ordering = compare_bounds(base, a, b)?;
            let choose_left = if minimum {
                ordering != std::cmp::Ordering::Less
            } else {
                ordering != std::cmp::Ordering::Greater
            };
            Ok(Some(if choose_left { a } else { b }.to_owned()))
        }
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
    facet_spec_literal_for(&value.facets, value.enumeration.as_deref())
}

/// Build a `FacetSpec` literal from a facet set and optional enumeration
/// literals. Additional patterns are emitted in the `patterns` slice.
pub(crate) fn facet_spec_literal_for(
    facets: &ValueFacets,
    enumeration: Option<&[String]>,
) -> String {
    let mut fields = Vec::new();
    if let Some(count) = facets.length {
        fields.push(format!("length: Some({count}u64)"));
    }
    if let Some(count) = facets.min_length {
        fields.push(format!("min_length: Some({count}u64)"));
    }
    if let Some(count) = facets.max_length {
        fields.push(format!("max_length: Some({count}u64)"));
    }
    let patterns: &[String] = if facets.patterns.is_empty() {
        match &facets.pattern {
            Some(pattern) => std::slice::from_ref(pattern),
            None => &[],
        }
    } else {
        &facets.patterns
    };
    if let Some((first, rest)) = patterns.split_first() {
        fields.push(format!("pattern: Some({})", quote(first)));
        if !rest.is_empty() {
            let literals = rest
                .iter()
                .map(|pattern| quote(pattern))
                .collect::<Vec<_>>()
                .join(", ");
            fields.push(format!("patterns: &[{literals}]"));
        }
    }
    if let Some(bound) = &facets.min_inclusive {
        fields.push(format!("min_inclusive: Some({})", quote(bound)));
    }
    if let Some(bound) = &facets.max_inclusive {
        fields.push(format!("max_inclusive: Some({})", quote(bound)));
    }
    if let Some(bound) = &facets.min_exclusive {
        fields.push(format!("min_exclusive: Some({})", quote(bound)));
    }
    if let Some(bound) = &facets.max_exclusive {
        fields.push(format!("max_exclusive: Some({})", quote(bound)));
    }
    if let Some(count) = facets.total_digits {
        fields.push(format!("total_digits: Some({count}u64)"));
    }
    if let Some(count) = facets.fraction_digits {
        fields.push(format!("fraction_digits: Some({count}u64)"));
    }
    if let Some(values) = enumeration {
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

/// Validate a declared default against a facet set using Ruby's declaration
/// checks (anchored full-match patterns, exact digit counts).
pub(crate) fn facets_literal_problem(
    base: &BuiltinType,
    facets: &ValueFacets,
    enumeration: Option<&[String]>,
    literal: &NeutralValue,
) -> Option<String> {
    let text = match literal {
        NeutralValue::String(text) => text.clone(),
        NeutralValue::Signed(number) => number.to_string(),
        NeutralValue::Unsigned(number) => number.to_string(),
        NeutralValue::Boolean(flag) => flag.to_string(),
        _ => return Some("literal has no scalar text form".into()),
    };
    let base_name = serde_json::to_value(base)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))?;
    let mut spec = crate::values::facets::FacetSpec::default();
    // For declaration checks Ruby wraps each pattern with `\A(?:...)\z`; the
    // runtime matcher is unanchored, so the default check uses the anchored
    // helper through validate_literal_against_facets.
    let patterns: Vec<&str> = if facets.patterns.is_empty() {
        facets.pattern.as_deref().into_iter().collect()
    } else {
        facets.patterns.iter().map(String::as_str).collect()
    };
    spec.length = facets.length;
    spec.min_length = facets.min_length;
    spec.max_length = facets.max_length;
    if let Some((first, rest)) = patterns.split_first() {
        spec.pattern = Some(first);
        spec.patterns = rest;
    }
    spec.min_inclusive = facets.min_inclusive.as_deref();
    spec.max_inclusive = facets.max_inclusive.as_deref();
    spec.min_exclusive = facets.min_exclusive.as_deref();
    spec.max_exclusive = facets.max_exclusive.as_deref();
    spec.total_digits = facets.total_digits;
    spec.fraction_digits = facets.fraction_digits;
    let enumeration: Option<Vec<&str>> =
        enumeration.map(|values| values.iter().map(String::as_str).collect());
    spec.enumeration = enumeration.as_deref();
    crate::values::facets::validate_literal_against_facets(&base_name, &text, &spec)
}

/// Validate a default or enum literal against a realized value's facets.
pub(crate) fn literal_facet_problem(
    value: &RealizedValue,
    literal: &NeutralValue,
) -> Option<String> {
    facets_literal_problem(
        &value.base,
        &value.facets,
        value.enumeration.as_deref(),
        literal,
    )
}
