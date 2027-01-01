//! Declaration facet parsing and validation shared by the portable loader,
//! the LML declaration validator and generated validators. Living under
//! `values` keeps the LML module (inlined by the wasm example's build script)
//! independent of the full `portable` module.

use crate::contracts::{BuiltinType, ContractError, ContractResult, ErrorReason, NeutralValue};
use std::collections::BTreeMap;

fn failure(
    reason: ErrorReason,
    model_id: Option<&str>,
    attribute: Option<&str>,
    location: impl Into<String>,
    detail: impl Into<String>,
) -> Box<ContractError> {
    Box::new(ContractError {
        reason,
        model_id: model_id.map(str::to_owned),
        attribute: attribute.map(str::to_owned),
        format: None,
        rule: None,
        location: location.into(),
        klass: model_id.map(str::to_owned),
        detail: Some(detail.into()),
    })
}

// ---------------------------------------------------------------------------
// Facets
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WhiteSpace {
    Preserve,
    Replace,
    Collapse,
}

/// Apply the XSD `whiteSpace` normalization Ruby's string cast applies:
/// `replace` maps tab/newline/carriage-return to a space; `collapse` also
/// squeezes runs of spaces and strips the edges.
fn normalize_white_space(text: &str, mode: WhiteSpace) -> String {
    let replaced: String = match mode {
        WhiteSpace::Preserve => return text.to_owned(),
        _ => text
            .chars()
            .map(|c| match c {
                '\t' | '\n' | '\r' => ' ',
                other => other,
            })
            .collect(),
    };
    match mode {
        WhiteSpace::Replace => replaced,
        WhiteSpace::Collapse => replaced
            .split(' ')
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(" "),
        WhiteSpace::Preserve => text.to_owned(),
    }
}

/// Parsed and validated facets of a named value type. The raw facet map is
/// retained so projection is lossless.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PortableFacets {
    pub raw: BTreeMap<String, NeutralValue>,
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
    pub white_space: Option<WhiteSpace>,
    pub enumeration: Option<Vec<NeutralValue>>,
    /// Ruby Layer-1 `signed` option (`false` lowers to `min_inclusive: 0`).
    pub signed: Option<bool>,
}

const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;
const COUNT_FACETS: &[&str] = &[
    "length",
    "min_length",
    "max_length",
    "total_digits",
    "fraction_digits",
];

fn decimal_text(value: &NeutralValue, location: &str) -> ContractResult<String> {
    match value {
        NeutralValue::String(text)
            if !text.is_empty() && {
                let unsigned = text.strip_prefix('-').unwrap_or(text);
                let (whole, fraction) = unsigned.split_once('.').unwrap_or((unsigned, ""));
                !whole.is_empty()
                    && whole.bytes().all(|b| b.is_ascii_digit())
                    && fraction.bytes().all(|b| b.is_ascii_digit())
                    && (fraction.is_empty() || text.contains('.'))
            } =>
        {
            // Ruby ValueDeclarations::DECIMAL_TEXT = /\A-?\d+(?:\.\d+)?\z/.
            if text.contains('.') && text.split_once('.').is_some_and(|(_, f)| f.is_empty()) {
                return Err(failure(
                    ErrorReason::InvalidDocument,
                    None,
                    None,
                    location,
                    "facet bound must be an exact decimal string",
                ));
            }
            Ok(text.clone())
        }
        NeutralValue::Signed(n) if *n >= 0 && (*n as u64) <= MAX_SAFE_INTEGER => Ok(n.to_string()),
        NeutralValue::Unsigned(n) if *n <= MAX_SAFE_INTEGER => Ok(n.to_string()),
        NeutralValue::Signed(n) if n.unsigned_abs() <= MAX_SAFE_INTEGER => Ok(n.to_string()),
        _ => Err(failure(
            ErrorReason::InvalidDocument,
            None,
            None,
            location,
            "facet bound must be a decimal string or bounded integer",
        )),
    }
}

fn temporal_bound_text(value: &NeutralValue, location: &str) -> ContractResult<String> {
    match value {
        NeutralValue::String(text)
            if !text.is_empty() && crate::values::facets::temporal_parse_ok(text) =>
        {
            Ok(text.clone())
        }
        _ => Err(failure(
            ErrorReason::InvalidDocument,
            None,
            None,
            location,
            "temporal facet bound must be a date/time string",
        )),
    }
}

fn is_temporal_builtin(base: &BuiltinType) -> bool {
    matches!(
        base,
        BuiltinType::Date
            | BuiltinType::DateWithTimezone
            | BuiltinType::DateTime
            | BuiltinType::DateTimeWithTimezone
            | BuiltinType::Time
    )
}

fn count_value(value: &NeutralValue, name: &str, location: &str) -> ContractResult<u64> {
    match value {
        NeutralValue::Unsigned(n) if *n <= MAX_SAFE_INTEGER => Ok(*n),
        NeutralValue::Signed(n) if *n >= 0 && (*n as u64) <= MAX_SAFE_INTEGER => Ok(*n as u64),
        _ => Err(failure(
            ErrorReason::InvalidDocument,
            None,
            None,
            location,
            format!("facet {name} must be a bounded nonnegative integer"),
        )),
    }
}

impl PortableFacets {
    pub fn parse(raw: &BTreeMap<String, NeutralValue>, at: &str) -> ContractResult<PortableFacets> {
        Self::parse_with_base(raw, at, None)
    }

    pub fn parse_with_base(
        raw: &BTreeMap<String, NeutralValue>,
        at: &str,
        base: Option<&BuiltinType>,
    ) -> ContractResult<PortableFacets> {
        let mut facets = PortableFacets {
            raw: raw.clone(),
            length: None,
            min_length: None,
            max_length: None,
            pattern: None,
            patterns: Vec::new(),
            min_inclusive: None,
            max_inclusive: None,
            min_exclusive: None,
            max_exclusive: None,
            total_digits: None,
            fraction_digits: None,
            white_space: None,
            enumeration: None,
            signed: None,
        };
        for (name, value) in raw {
            let location = format!("{at}/facets/{name}");
            match name.as_str() {
                name if COUNT_FACETS.contains(&name) => {
                    let count = count_value(value, name, &location)?;
                    if name == "total_digits" && count == 0 {
                        return Err(failure(
                            ErrorReason::InvalidDocument,
                            None,
                            None,
                            location,
                            "total_digits must be positive",
                        ));
                    }
                    match name {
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
                            return Err(failure(
                                ErrorReason::InvalidDocument,
                                None,
                                None,
                                location,
                                format!("facet pattern does not compile in the Ruby subset (not portable): {refusal}"),
                            ));
                        }
                        facets.pattern = Some(text.clone());
                        facets.patterns.push(text.clone());
                    }
                    _ => {
                        return Err(failure(
                            ErrorReason::InvalidDocument,
                            None,
                            None,
                            location,
                            "facet pattern must be a non-empty string",
                        ))
                    }
                },
                "white_space" => {
                    facets.white_space = Some(match value {
                        NeutralValue::String(text) if text == "preserve" => WhiteSpace::Preserve,
                        NeutralValue::String(text) if text == "replace" => WhiteSpace::Replace,
                        NeutralValue::String(text) if text == "collapse" => WhiteSpace::Collapse,
                        _ => {
                            return Err(failure(
                                ErrorReason::InvalidDocument,
                                None,
                                None,
                                location,
                                "unknown white_space mode",
                            ))
                        }
                    })
                }
                "min_inclusive" | "max_inclusive" | "min_exclusive" | "max_exclusive" => {
                    let text = if base.is_some_and(is_temporal_builtin) {
                        temporal_bound_text(value, &location)?
                    } else {
                        decimal_text(value, &location)?
                    };
                    match name.as_str() {
                        "min_inclusive" => facets.min_inclusive = Some(text),
                        "max_inclusive" => facets.max_inclusive = Some(text),
                        "min_exclusive" => facets.min_exclusive = Some(text),
                        _ => facets.max_exclusive = Some(text),
                    }
                }
                "enumeration" => match value {
                    NeutralValue::Array(items) => facets.enumeration = Some(items.clone()),
                    _ => {
                        return Err(failure(
                            ErrorReason::InvalidDocument,
                            None,
                            None,
                            location,
                            "facet enumeration must be an array",
                        ))
                    }
                },
                "source_binding_v1" => {
                    if *value != NeutralValue::Boolean(true) {
                        return Err(failure(
                            ErrorReason::InvalidDocument,
                            None,
                            None,
                            location,
                            "source binding marker must be true",
                        ));
                    }
                }
                other => {
                    return Err(failure(
                        ErrorReason::UnsupportedType,
                        None,
                        None,
                        location,
                        format!("unknown facet {other}"),
                    ))
                }
            }
        }
        facets.check_consistency(at, base)?;
        if let Some(base) = base {
            let name = serde_json::to_value(base)
                .ok()
                .and_then(|value| value.as_str().map(str::to_owned))
                .unwrap_or_default();
            let ordered = facets.min_inclusive.is_some()
                || facets.max_inclusive.is_some()
                || facets.min_exclusive.is_some()
                || facets.max_exclusive.is_some();
            if ordered && !crate::values::facets::is_orderable_base(&name) {
                return Err(failure(
                    ErrorReason::InvalidDocument,
                    None,
                    None,
                    format!("{at}/facets"),
                    "ordered facets require a numeric or temporal base",
                ));
            }
            let string_facet = facets.length.is_some()
                || facets.min_length.is_some()
                || facets.max_length.is_some()
                || facets.pattern.is_some()
                || facets.white_space.is_some();
            if string_facet && !crate::values::facets::is_string_base(&name) {
                return Err(failure(
                    ErrorReason::InvalidDocument,
                    None,
                    None,
                    format!("{at}/facets"),
                    "length and pattern facets require a string base",
                ));
            }
            if (facets.total_digits.is_some() || facets.fraction_digits.is_some())
                && !crate::values::facets::is_digit_base(&name)
            {
                return Err(failure(
                    ErrorReason::InvalidDocument,
                    None,
                    None,
                    format!("{at}/facets"),
                    "digit facets require an integer or decimal base",
                ));
            }
        }
        Ok(facets)
    }

    /// Check a declared default value against the facets (Ruby
    /// `v2_projector.rb` `check_facets!`): the materialization gate refuses
    /// defaults that violate their declared value type facets.
    pub fn default_violation(&self, value: &NeutralValue) -> Option<String> {
        self.default_violation_with_base(value, None)
    }

    pub fn default_violation_with_base(
        &self,
        value: &NeutralValue,
        base: Option<&BuiltinType>,
    ) -> Option<String> {
        if let Some(values) = &self.enumeration {
            if !values.contains(value) {
                return Some("is not one of the declared enumeration values".into());
            }
        }
        let text = match value {
            NeutralValue::String(text) => Some(text.clone()),
            NeutralValue::Signed(number) => Some(number.to_string()),
            NeutralValue::Unsigned(number) => Some(number.to_string()),
            _ => None,
        };
        if let Some(mode) = self.white_space {
            let Some(raw) = &text else {
                return Some("must be a string for white_space facets".into());
            };
            let normalized = normalize_white_space(raw, mode);
            if &normalized != raw {
                let mode_name = match mode {
                    WhiteSpace::Preserve => "preserve",
                    WhiteSpace::Replace => "replace",
                    WhiteSpace::Collapse => "collapse",
                };
                return Some(format!(
                    "{raw:?} is not normalized for white_space {mode_name}"
                ));
            }
        }
        for pattern in self.pattern.iter().chain(self.patterns.iter()) {
            let Some(raw) = &text else {
                return Some("must be a string for pattern facets".into());
            };
            if !crate::values::facets::pattern_full_matches(pattern, raw) {
                return Some(format!("{raw:?} does not match pattern {pattern}"));
            }
        }
        if self.length.is_some() || self.min_length.is_some() || self.max_length.is_some() {
            let Some(text) = &text else {
                return Some("must be a string for length facets".into());
            };
            let length = text.chars().count() as u64;
            if let Some(exact) = self.length {
                if length != exact {
                    return Some(format!("length {length} does not equal {exact}"));
                }
            }
            if let Some(min) = self.min_length {
                if length < min {
                    return Some(format!("length {length} is below min_length {min}"));
                }
            }
            if let Some(max) = self.max_length {
                if length > max {
                    return Some(format!("length {length} exceeds max_length {max}"));
                }
            }
        }
        if self.total_digits.is_some() || self.fraction_digits.is_some() {
            let Some(text) = &text else {
                return Some("must be a number for digit facets".into());
            };
            // Ruby ValueDeclarations#digit_problem: drop the sign and
            // trailing fraction zeros; leading zeros are not significant;
            // zero counts as one total digit.
            let unsigned = text.strip_prefix('-').unwrap_or(text);
            let (whole, fraction) = unsigned.split_once('.').unwrap_or((unsigned, ""));
            if !whole.bytes().all(|b| b.is_ascii_digit())
                || !fraction.bytes().all(|b| b.is_ascii_digit())
            {
                return Some("must be a decimal number for digit facets".into());
            }
            let fraction = fraction.trim_end_matches('0');
            let significand = format!("{whole}{fraction}");
            let total = significand.trim_start_matches('0').len().max(1) as u64;
            if let Some(limit) = self.total_digits {
                if total > limit {
                    return Some(format!("total digits {total} exceed {limit}"));
                }
            }
            if let Some(limit) = self.fraction_digits {
                if fraction.len() as u64 > limit {
                    return Some(format!("fraction digits {} exceed {limit}", fraction.len()));
                }
            }
        }
        let bounds_present = self.min_inclusive.is_some()
            || self.max_inclusive.is_some()
            || self.min_exclusive.is_some()
            || self.max_exclusive.is_some();
        if bounds_present {
            let Some(text) = &text else {
                return Some("must be a number or date/time for ordered bounds".into());
            };
            if base.is_some_and(is_temporal_builtin) {
                let check = |bound: &str| crate::values::facets::temporal_compare(text, bound);
                if let Some(bound) = self.min_inclusive.as_deref() {
                    match check(bound) {
                        Some(std::cmp::Ordering::Less) => {
                            return Some(format!("{text} is below min_inclusive {bound}"))
                        }
                        None => return Some(format!("{text:?} is not a date/time value")),
                        _ => {}
                    }
                }
                if let Some(bound) = self.max_inclusive.as_deref() {
                    match check(bound) {
                        Some(std::cmp::Ordering::Greater) => {
                            return Some(format!("{text} is above max_inclusive {bound}"))
                        }
                        None => return Some(format!("{text:?} is not a date/time value")),
                        _ => {}
                    }
                }
                if let Some(bound) = self.min_exclusive.as_deref() {
                    match check(bound) {
                        Some(std::cmp::Ordering::Equal) | Some(std::cmp::Ordering::Less) => {
                            return Some(format!("{text} is not above min_exclusive {bound}"))
                        }
                        None => return Some(format!("{text:?} is not a date/time value")),
                        _ => {}
                    }
                }
                if let Some(bound) = self.max_exclusive.as_deref() {
                    match check(bound) {
                        Some(std::cmp::Ordering::Equal) | Some(std::cmp::Ordering::Greater) => {
                            return Some(format!("{text} is not below max_exclusive {bound}"))
                        }
                        None => return Some(format!("{text:?} is not a date/time value")),
                        _ => {}
                    }
                }
            } else {
                // Float defaults are canonical wire strings; Ruby's
                // ValueDeclarations compares them as BigDecimal text, which
                // accepts exponent spellings such as `1.0e+20`. Exact
                // numeric bases keep the plain-decimal rule.
                let parse = |value: &str| -> Option<num_rational::BigRational> {
                    if base == Some(&crate::contracts::BuiltinType::Float) {
                        crate::values::facets::parse_decimal_extended(value)
                    } else {
                        crate::values::parse_decimal(value).ok()
                    }
                };
                let parsed = match parse(text) {
                    Some(parsed) => parsed,
                    None => return Some(format!("{text:?} is not a decimal number")),
                };
                if let Some(bound) = self.min_inclusive.as_deref().and_then(parse) {
                    if parsed < bound {
                        return Some(format!("{text} is below min_inclusive {bound}"));
                    }
                }
                if let Some(bound) = self.max_inclusive.as_deref().and_then(parse) {
                    if parsed > bound {
                        return Some(format!("{text} is above max_inclusive {bound}"));
                    }
                }
                if let Some(bound) = self.min_exclusive.as_deref().and_then(parse) {
                    if parsed <= bound {
                        return Some(format!("{text} is not above min_exclusive {bound}"));
                    }
                }
                if let Some(bound) = self.max_exclusive.as_deref().and_then(parse) {
                    if parsed >= bound {
                        return Some(format!("{text} is not below max_exclusive {bound}"));
                    }
                }
            }
        }
        None
    }

    fn check_consistency(&self, at: &str, base: Option<&BuiltinType>) -> ContractResult<()> {
        if let (Some(min), Some(max)) = (self.min_length, self.max_length) {
            if min > max {
                return Err(failure(
                    ErrorReason::InvalidDocument,
                    None,
                    None,
                    format!("{at}/facets"),
                    "inconsistent facet bounds",
                ));
            }
        }
        if let (Some(fraction), Some(total)) = (self.fraction_digits, self.total_digits) {
            if fraction > total {
                return Err(failure(
                    ErrorReason::InvalidDocument,
                    None,
                    None,
                    format!("{at}/facets"),
                    "inconsistent facet bounds",
                ));
            }
        }
        if let Some(length) = self.length {
            if self.min_length.is_some_and(|min| length < min)
                || self.max_length.is_some_and(|max| length > max)
            {
                return Err(failure(
                    ErrorReason::InvalidDocument,
                    None,
                    None,
                    format!("{at}/facets"),
                    format!("length ({length}) is outside min/max_length"),
                ));
            }
        }
        for (lower, lower_exclusive) in [
            (self.min_inclusive.as_ref(), false),
            (self.min_exclusive.as_ref(), true),
        ] {
            for (upper, upper_exclusive) in [
                (self.max_inclusive.as_ref(), false),
                (self.max_exclusive.as_ref(), true),
            ] {
                if let (Some(lo), Some(hi)) = (lower, upper) {
                    if base.is_some_and(is_temporal_builtin) {
                        let ordering =
                            crate::values::facets::temporal_compare(lo, hi).ok_or_else(|| {
                                failure(
                                    ErrorReason::InvalidDocument,
                                    None,
                                    None,
                                    format!("{at}/facets"),
                                    "temporal facet bound requires a date/time string",
                                )
                            })?;
                        if ordering == std::cmp::Ordering::Greater
                            || (ordering == std::cmp::Ordering::Equal
                                && (lower_exclusive || upper_exclusive))
                        {
                            return Err(failure(
                                ErrorReason::InvalidDocument,
                                None,
                                None,
                                format!("{at}/facets"),
                                "ordered bounds define an empty interval",
                            ));
                        }
                    } else {
                        let lo = crate::values::parse_decimal(lo).map_err(|mut e| {
                            e.location = format!("{at}/facets");
                            e
                        })?;
                        let hi = crate::values::parse_decimal(hi).map_err(|mut e| {
                            e.location = format!("{at}/facets");
                            e
                        })?;
                        if lo > hi || (lo == hi && (lower_exclusive || upper_exclusive)) {
                            return Err(failure(
                                ErrorReason::InvalidDocument,
                                None,
                                None,
                                format!("{at}/facets"),
                                "ordered bounds define an empty interval",
                            ));
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// Parse the Layer-1 attribute `facets` map. `signed: false` lowers to
    /// `min_inclusive: 0` (Ruby `RestrictionValidation#option_facets`);
    /// `signed` must be boolean and is only allowed for numeric types.
    /// `white_space`, `enumeration` and `source_binding_v1` are named value
    /// type facets and are refused on an attribute.
    pub fn for_attribute(
        raw: &BTreeMap<String, NeutralValue>,
        at: &str,
        base: Option<&BuiltinType>,
    ) -> ContractResult<PortableFacets> {
        let mut normalized = raw.clone();
        for key in ["white_space", "enumeration", "source_binding_v1"] {
            if normalized.contains_key(key) {
                return Err(failure(
                    ErrorReason::InvalidDocument,
                    None,
                    None,
                    format!("{at}/facets/{key}"),
                    format!("{key} is a named value type facet, not an attribute facet"),
                ));
            }
        }
        let signed = match normalized.remove("signed") {
            None => None,
            Some(NeutralValue::Boolean(flag)) => Some(flag),
            Some(_) => {
                return Err(failure(
                    ErrorReason::InvalidDocument,
                    None,
                    None,
                    format!("{at}/facets/signed"),
                    "`signed` must be true or false",
                ))
            }
        };
        if normalized.contains_key("pattern")
            && base.is_some_and(|base| *base != BuiltinType::String)
        {
            return Err(failure(
                ErrorReason::InvalidDocument,
                None,
                None,
                format!("{at}/facets/pattern"),
                "the Layer-1 `pattern` option is only allowed for :string type",
            ));
        }
        if let Some(base) = base {
            let name = base_name(base);
            if signed.is_some() && !crate::values::facets::is_numeric_base(&name) {
                return Err(failure(
                    ErrorReason::InvalidDocument,
                    None,
                    None,
                    format!("{at}/facets/signed"),
                    "`signed` is only allowed for numeric types",
                ));
            }
        }
        if signed == Some(false) {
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
        let mut facets = Self::parse_with_base(&normalized, at, base)?;
        facets.raw = raw.clone();
        facets.signed = signed;
        Ok(facets)
    }

    /// Conjunctive merge of Layer-1 attribute facets (`self`) with Layer-2
    /// named value facets (`other`), matching Ruby
    /// `Type::Value.tighter_facet` and `RestrictionValidation#effective_facets`:
    /// tightest bound/count wins, patterns accumulate, enumerations intersect,
    /// same-side inclusive+exclusive pairs consolidate to the tighter bound.
    pub fn merged(
        &self,
        other: &PortableFacets,
        base: Option<&BuiltinType>,
        at: &str,
    ) -> ContractResult<PortableFacets> {
        let mut out = self.clone();
        if let (Some(a), Some(b)) = (self.length, other.length) {
            if a != b {
                return Err(failure(
                    ErrorReason::InvalidDocument,
                    None,
                    None,
                    format!("{at}/facets/length"),
                    format!("conflicting `length` facets: {a} and {b}"),
                ));
            }
        }
        out.length = self.length.or(other.length);
        out.min_length = match (self.min_length, other.min_length) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (a, b) => a.or(b),
        };
        out.max_length = match (self.max_length, other.max_length) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        out.total_digits = match (self.total_digits, other.total_digits) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        out.fraction_digits = match (self.fraction_digits, other.fraction_digits) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        out.white_space = match (self.white_space, other.white_space) {
            (Some(a), Some(b)) => Some(match (a, b) {
                (WhiteSpace::Preserve, _) => b,
                (_, WhiteSpace::Preserve) => a,
                (WhiteSpace::Replace, _) => b,
                (_, WhiteSpace::Replace) => a,
                _ => WhiteSpace::Collapse,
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
        let compare = |a: &str, b: &str| compare_facet_bound(base, a, b, at);
        out.min_inclusive = tighter_bound(
            self.min_inclusive.as_deref(),
            other.min_inclusive.as_deref(),
            true,
            &compare,
        )?;
        out.min_exclusive = tighter_bound(
            self.min_exclusive.as_deref(),
            other.min_exclusive.as_deref(),
            true,
            &compare,
        )?;
        out.max_inclusive = tighter_bound(
            self.max_inclusive.as_deref(),
            other.max_inclusive.as_deref(),
            false,
            &compare,
        )?;
        out.max_exclusive = tighter_bound(
            self.max_exclusive.as_deref(),
            other.max_exclusive.as_deref(),
            false,
            &compare,
        )?;
        if let (Some(inclusive), Some(exclusive)) = (&out.min_inclusive, &out.min_exclusive) {
            if compare(inclusive, exclusive)? == std::cmp::Ordering::Greater {
                out.min_exclusive = None;
            } else {
                out.min_inclusive = None;
            }
        }
        if let (Some(inclusive), Some(exclusive)) = (&out.max_inclusive, &out.max_exclusive) {
            if compare(inclusive, exclusive)? == std::cmp::Ordering::Less {
                out.max_exclusive = None;
            } else {
                out.max_inclusive = None;
            }
        }
        out.raw = self.raw.clone();
        out.raw.extend(other.raw.clone());
        out.enumeration = match (&self.enumeration, &other.enumeration) {
            (Some(a), Some(b)) => Some(a.iter().filter(|item| b.contains(item)).cloned().collect()),
            (Some(a), None) => Some(a.clone()),
            (None, Some(b)) => Some(b.clone()),
            (None, None) => None,
        };
        out.signed = self.signed.or(other.signed);
        out.check_consistency(at, base)?;
        Ok(out)
    }
}

fn base_name(base: &BuiltinType) -> String {
    serde_json::to_value(base)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_default()
}

fn compare_facet_bound(
    base: Option<&BuiltinType>,
    a: &str,
    b: &str,
    at: &str,
) -> ContractResult<std::cmp::Ordering> {
    match base {
        Some(base) if is_temporal_builtin(base) => crate::values::facets::temporal_compare(a, b)
            .ok_or_else(|| {
                failure(
                    ErrorReason::InvalidDocument,
                    None,
                    None,
                    format!("{at}/facets"),
                    "temporal facet bound requires a date/time string",
                )
            }),
        Some(base) if *base == BuiltinType::Float => {
            let left = crate::values::facets::ruby_string_to_f(a);
            let right = crate::values::facets::ruby_string_to_f(b);
            Ok(left
                .partial_cmp(&right)
                .unwrap_or(std::cmp::Ordering::Equal))
        }
        _ => {
            let left = crate::values::parse_decimal(a).map_err(|mut error| {
                error.location = format!("{at}/facets");
                error
            })?;
            let right = crate::values::parse_decimal(b).map_err(|mut error| {
                error.location = format!("{at}/facets");
                error
            })?;
            Ok(left.cmp(&right))
        }
    }
}

fn tighter_bound(
    left: Option<&str>,
    right: Option<&str>,
    minimum: bool,
    compare: &impl Fn(&str, &str) -> ContractResult<std::cmp::Ordering>,
) -> ContractResult<Option<String>> {
    match (left, right) {
        (None, None) => Ok(None),
        (Some(value), None) | (None, Some(value)) => Ok(Some(value.to_owned())),
        (Some(a), Some(b)) => {
            let ordering = compare(a, b)?;
            let choose_left = if minimum {
                ordering != std::cmp::Ordering::Less
            } else {
                ordering != std::cmp::Ordering::Greater
            };
            Ok(Some(if choose_left { a } else { b }.to_owned()))
        }
    }
}
