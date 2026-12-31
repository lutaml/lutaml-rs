//! Runtime helpers for named value types and their restriction facets.
//!
//! The declarations carry the same facet vocabulary Ruby's
//! `ValueDeclarations` / `RestrictionValidation` accept.  Generated models and
//! the format codecs call these helpers so the runtime rules live in one place:
//!
//! * `white_space` normalization is applied at cast time (before validation).
//! * `pattern`, `length`/`min_length`/`max_length`, digit facets, ordered
//!   bounds and enumeration are checked lazily by model validation, matching
//!   Ruby's `validate` phase.
//! * Exact decimal values cross the portable boundary as strings; Ruby-native
//!   JSON uses `BigDecimal#to_s` spelling (`0.12345e3`) and YAML uses the
//!   fixed `to_s("F")` spelling.  Both conversions here are exact string
//!   transformations with no binary floating-point bridge.

use crate::contracts::BuiltinType;
use crate::values::lexical;
use crate::values::{is_exact_decimal, is_exact_integer, render_decimal};
use num_bigint::BigInt;
use num_rational::BigRational;
use num_traits::{One, Zero};
use regex::Regex;
use std::cmp::Ordering;
use std::str::FromStr;
use std::sync::OnceLock;

/// Ruby `String#strip` whitespace set after the `tr("\t\n\r", " ")` pass.
fn ruby_strip_char(c: char) -> bool {
    matches!(c, '\0' | '\t' | '\n' | '\u{000b}' | '\u{000c}' | '\r' | ' ')
}

/// Cast-time xs:whiteSpace normalization matching Ruby `Type::String.cast`:
/// `replace` maps tab/newline/carriage-return to a space; `collapse` also
/// squeezes runs of spaces and strips the edges.  `preserve` is the identity.
pub fn normalize_white_space(text: &str, mode: &str) -> String {
    let replaced: String = match mode {
        "preserve" => return text.to_owned(),
        _ => text
            .chars()
            .map(|c| match c {
                '\t' | '\n' | '\r' => ' ',
                other => other,
            })
            .collect(),
    };
    if mode == "collapse" {
        let mut squeezed = String::with_capacity(replaced.len());
        let mut previous_space = false;
        for c in replaced.chars() {
            if c == ' ' {
                if !previous_space {
                    squeezed.push(c);
                }
                previous_space = true;
            } else {
                previous_space = false;
                squeezed.push(c);
            }
        }
        squeezed.trim_matches(ruby_strip_char).to_owned()
    } else {
        replaced
    }
}

/// Whether an anchored facet pattern compiles.
pub fn pattern_compiles(pattern: &str) -> bool {
    Regex::new(&format!("\\A(?:{pattern})\\z")).is_ok()
}

/// Full-match an anchored XSD/Ruby pattern against `text`.
///
/// Patterns are anchored like Ruby's `\A(?:pattern)\z` checks.  An invalid
/// pattern never matches.
pub fn pattern_matches(pattern: &str, text: &str) -> bool {
    static CACHE: OnceLock<std::sync::Mutex<std::collections::HashMap<String, Option<Regex>>>> =
        OnceLock::new();
    let anchored = format!("\\A(?:{pattern})\\z");
    let cache = CACHE.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()));
    let mut guard = cache
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let compiled = guard
        .entry(anchored.clone())
        .or_insert_with(|| Regex::new(&anchored).ok())
        .clone();
    compiled.is_some_and(|regex| regex.is_match(text))
}

/// Parse a Ruby `BigDecimal(...)` lexical value: an optional sign, digits with
/// an optional fraction, and an optional exponent (`e`/`E`, optional sign).
/// This is the extended numeric grammar used for Ruby-native conversion and
/// float bound comparisons; the portable-exact boundary keeps the narrower
/// plain-decimal rule in [`crate::values::is_exact_decimal`].
pub fn parse_decimal_extended(text: &str) -> Option<BigRational> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    let (negative, rest) = match text.as_bytes()[0] {
        b'-' => (true, &text[1..]),
        b'+' => (false, &text[1..]),
        _ => (false, text),
    };
    let (mantissa, exponent) = match rest.split_once(['e', 'E']) {
        Some((mantissa, exponent)) => {
            let (exp_negative, exp_digits) = match exponent.as_bytes().first() {
                Some(b'-') => (true, &exponent[1..]),
                Some(b'+') => (false, &exponent[1..]),
                _ => (false, exponent),
            };
            if exp_digits.is_empty() || !exp_digits.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            if exp_digits.len() > 6 {
                return None;
            }
            let value = exp_digits.parse::<i64>().ok()?;
            let signed = if exp_negative { -value } else { value };
            if signed.abs() > 100_000 {
                return None;
            }
            (mantissa, signed)
        }
        None => (rest, 0),
    };
    let (whole, fraction) = match mantissa.split_once('.') {
        Some((whole, fraction)) => (whole, fraction),
        None => (mantissa, ""),
    };
    if (whole.is_empty() && fraction.is_empty())
        || !whole.bytes().all(|b| b.is_ascii_digit())
        || !fraction.bytes().all(|b| b.is_ascii_digit())
        || (mantissa.contains('.') && whole.is_empty() && fraction.is_empty())
    {
        return None;
    }
    let digits = format!("{whole}{fraction}");
    let mut numerator = BigInt::from_str(&digits).ok()?;
    if negative {
        numerator = -numerator;
    }
    let scale = fraction.len() as i64 - exponent;
    let (numerator, denominator) = if scale >= 0 {
        (
            numerator,
            BigInt::from(10u8).pow(u32::try_from(scale).ok()?),
        )
    } else {
        (
            numerator * BigInt::from(10u8).pow(u32::try_from(-scale).ok()?),
            BigInt::one(),
        )
    };
    Some(BigRational::new(numerator, denominator))
}

/// Ruby `BigDecimal#to_s("F")` spelling: fixed notation with trailing fraction
/// zeros removed but always at least one fraction digit (`0` -> `"0.0"`,
/// `1.2300` -> `"1.23"`, `100.00` -> `"100.0"`, `-0.00` -> `"-0.0"`).
pub fn decimal_f_spelling(text: &str) -> Option<String> {
    let trimmed = text.trim();
    let negative = trimmed.starts_with('-');
    let value = parse_decimal_extended(trimmed)?;
    if value.is_zero() {
        return Some(if negative { "-0.0" } else { "0.0" }.to_owned());
    }
    let rendered = render_decimal(&value).ok()?;
    if rendered.contains('.') {
        Some(rendered)
    } else {
        Some(format!("{rendered}.0"))
    }
}

/// Ruby `BigDecimal#to_s` spelling used by Ruby-native JSON output:
/// `0.<significant digits>e<point>` where point is the number of digits before
/// the decimal point (`123.45` -> `"0.12345e3"`, `0.05` -> `"0.5e-1"`,
/// zero -> `"0.0"`/`"-0.0"`).
pub fn ruby_bigdecimal_to_s(text: &str) -> Option<String> {
    let trimmed = text.trim();
    let negative = trimmed.starts_with('-');
    let value = parse_decimal_extended(trimmed)?;
    if value.is_zero() {
        return Some(if negative { "-0.0" } else { "0.0" }.to_owned());
    }
    let fixed = decimal_f_spelling(trimmed)?;
    let unsigned = fixed.trim_start_matches('-');
    let (whole, fraction) = unsigned.split_once('.').unwrap_or((unsigned, ""));
    let fraction = fraction.trim_end_matches('0');
    let stripped_whole = whole.trim_start_matches('0');
    let sign = if negative { "-" } else { "" };
    if !stripped_whole.is_empty() {
        let mut digits = format!("{stripped_whole}{fraction}");
        while digits.ends_with('0') {
            digits.pop();
        }
        let point = stripped_whole.len();
        Some(format!("{sign}0.{digits}e{point}"))
    } else {
        let leading_zeros = fraction.bytes().take_while(|b| *b == b'0').count();
        let digits = fraction[leading_zeros..].trim_end_matches('0');
        if digits.is_empty() {
            return Some(if negative { "-0.0" } else { "0.0" }.to_owned());
        }
        let point = -(leading_zeros as i64);
        Some(format!("{sign}0.{digits}e{point}"))
    }
}

/// Ruby `Float#to_s` for a finite value: the shared shortest round-trip digits
/// with Ruby's signed, minimum two-digit exponent spelling (`1.0e+20`,
/// `1.0e-05`).
pub fn ruby_float_to_s(value: f64) -> String {
    if !value.is_finite() {
        return if value.is_nan() {
            "NaN".into()
        } else if value.is_sign_negative() {
            "-Infinity".into()
        } else {
            "Infinity".into()
        };
    }
    let wire = crate::values::float_wire(value);
    match wire.split_once('e') {
        Some((mantissa, exponent)) => {
            let parsed: i32 = exponent.parse().unwrap_or(0);
            format!("{mantissa}e{parsed:+03}")
        }
        None => wire,
    }
}

/// Ruby `String#to_f`: parse the leading numeric prefix, 0.0 when there is no
/// numeric prefix (`"abc".to_f == 0.0`, `" 1.5 ".to_f == 1.5`).
pub fn ruby_string_to_f(text: &str) -> f64 {
    let trimmed = text.trim_start();
    let bytes = trimmed.as_bytes();
    let mut index = 0usize;
    if index < bytes.len() && (bytes[index] == b'+' || bytes[index] == b'-') {
        index += 1;
    }
    let digits_start = index;
    while index < bytes.len() && bytes[index].is_ascii_digit() {
        index += 1;
    }
    if index < bytes.len() && bytes[index] == b'.' {
        index += 1;
        while index < bytes.len() && bytes[index].is_ascii_digit() {
            index += 1;
        }
    }
    if index == digits_start {
        return 0.0;
    }
    let mut end = index;
    if end < bytes.len() && (bytes[end] == b'e' || bytes[end] == b'E') {
        let mut exp_index = end + 1;
        if exp_index < bytes.len() && (bytes[exp_index] == b'+' || bytes[exp_index] == b'-') {
            exp_index += 1;
        }
        let exp_start = exp_index;
        while exp_index < bytes.len() && bytes[exp_index].is_ascii_digit() {
            exp_index += 1;
        }
        if exp_index > exp_start {
            end = exp_index;
        }
    }
    trimmed[..end].parse::<f64>().unwrap_or(0.0)
}

/// Ruby `Integer` encoding of a stored exact integer string for a Ruby-native
/// JSON number.  Plain decimal digits stay arbitrary precision (the JSON
/// parser's Integer has no float round trip); leading-zero octal and
/// float/exponent spellings follow Ruby's cast grammar.
pub fn ruby_integer_encode_text(text: &str) -> Option<String> {
    let trimmed = text.trim();
    if let Ok(value) = BigInt::from_str(trimmed) {
        return Some(value.to_string());
    }
    ruby_integer_cast(trimmed)
}

/// Ruby's JSON writer resolves the serialized text of a wrapped `Type::Value`
/// subclass as JSON data when it is valid JSON (lutaml#1394); non-JSON text
/// stays a string.
pub fn ruby_json_text_value(text: &str) -> Option<serde_json::Value> {
    serde_json::from_str::<serde_json::Value>(text).ok()
}

/// Ruby `Array#to_h` / object normalization for the builtin `hash` value.
pub fn ruby_hash_value(value: &serde_json::Value) -> Option<serde_json::Value> {
    use serde_json::Value;
    match value {
        Value::Object(_) => Some(value.clone()),
        Value::Array(items) => {
            let mut map = serde_json::Map::new();
            for item in items {
                let Value::Array(pair) = item else {
                    return None;
                };
                if pair.len() != 2 {
                    return None;
                }
                let key = match &pair[0] {
                    Value::String(text) => text.clone(),
                    other => ruby_to_s(other),
                };
                map.insert(key, pair[1].clone());
            }
            Some(Value::Object(map))
        }
        _ => None,
    }
}

/// Ruby `Boolean.cast` for a scalar JSON value.  Values outside the
/// truthy/falsey lexical sets stay their original type in Ruby and cannot be
/// represented by a typed Rust `bool`, so they are reported as an error.
pub fn ruby_boolean_value(value: &serde_json::Value) -> Result<bool, &'static str> {
    use serde_json::Value;
    match value {
        Value::Bool(flag) => Ok(*flag),
        Value::String(text) => {
            let lowered = text.to_ascii_lowercase();
            match lowered.as_str() {
                "true" | "t" | "yes" | "y" | "1" => Ok(true),
                "false" | "f" | "no" | "n" | "0" => Ok(false),
                _ => Err("boolean lexical value is not representable in a typed Rust boolean"),
            }
        }
        Value::Number(number) => match number.to_string().as_str() {
            "1" => Ok(true),
            "0" => Ok(false),
            _ => Err("boolean numeric value is not representable in a typed Rust boolean"),
        },
        _ => Err("boolean cast requires a scalar value"),
    }
}

/// Unwrap a Ruby `:name:` symbol spelling to its bare name.  An empty symbol
/// string casts to nil, reported as `None`.
pub fn ruby_symbol_name(text: &str) -> Option<String> {
    let unwrapped = if text.len() >= 3 && text.starts_with(':') && text.ends_with(':') {
        &text[1..text.len() - 1]
    } else {
        text
    };
    if unwrapped.is_empty() {
        None
    } else {
        Some(unwrapped.to_owned())
    }
}

/// Ruby Symbol serialization spelling for JSON/TOML: `:name:`.
pub fn ruby_symbol_wire(name: &str) -> String {
    format!(":{name}:")
}

/// Ruby `Integer.cast` for a Ruby-native JSON value: booleans become 1/0,
/// numbers truncate, and strings follow the Ruby grammar (octal leading zero,
/// float/exponent spelling, whitespace, underscores).  Returns the canonical
/// decimal spelling or `None` when Ruby's cast returns nil.
pub fn ruby_integer_text(value: &serde_json::Value) -> Option<String> {
    use serde_json::Value;
    match value {
        Value::Bool(flag) => Some(if *flag { "1" } else { "0" }.into()),
        Value::Number(number) => {
            let text = number.to_string();
            if text.contains(['.', 'e', 'E']) {
                let parsed: f64 = text.parse().ok()?;
                if !parsed.is_finite() {
                    return None;
                }
                Some((parsed.trunc() as i128).to_string())
            } else {
                Some(canonical_integer_text(&text)?)
            }
        }
        Value::String(text) => ruby_integer_cast(text),
        _ => None,
    }
}

/// Ruby `Integer(value, 10)`-style cast for a string.  Returns the canonical
/// base-10 spelling or `None`.
pub fn ruby_integer_cast(text: &str) -> Option<String> {
    let is_octal = text.len() >= 2
        && text.starts_with('0')
        && text[1..].bytes().all(|b| (b'0'..=b'7').contains(&b));
    if is_octal {
        let mut value = BigInt::zero();
        for byte in text.bytes() {
            value = value * 8u8 + (byte - b'0');
        }
        return Some(value.to_string());
    }
    if ruby_float_lexeme(text) {
        let parsed: f64 = text.parse().ok()?;
        if !parsed.is_finite() {
            return None;
        }
        return Some((parsed.trunc() as i128).to_string());
    }
    canonical_integer_text(text)
}

fn ruby_float_lexeme(text: &str) -> bool {
    let bytes = text.as_bytes();
    let mut index = usize::from(bytes.first() == Some(&b'-'));
    let whole = index;
    while index < bytes.len() && bytes[index].is_ascii_digit() {
        index += 1;
    }
    if index == whole {
        return false;
    }
    if index < bytes.len() && bytes[index] == b'.' {
        index += 1;
        let frac = index;
        while index < bytes.len() && bytes[index].is_ascii_digit() {
            index += 1;
        }
        if index == frac {
            return false;
        }
    }
    if index < bytes.len() && (bytes[index] == b'e' || bytes[index] == b'E') {
        index += 1;
        if index < bytes.len() && bytes[index] == b'-' {
            index += 1;
        }
        let exp = index;
        while index < bytes.len() && bytes[index].is_ascii_digit() {
            index += 1;
        }
        if index == exp {
            return false;
        }
    }
    index == bytes.len()
}

/// Canonical signed base-10 integer spelling: `Integer(text, 10)` accepts
/// surrounding whitespace and underscores between digits; an optional sign is
/// kept.
pub fn canonical_integer_text(text: &str) -> Option<String> {
    let trimmed = text.trim();
    let stripped = trimmed.strip_prefix('+').unwrap_or(trimmed);
    let (negative, digits) = match stripped.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, stripped),
    };
    if digits.is_empty() {
        return None;
    }
    let mut cleaned = String::with_capacity(digits.len());
    let mut previous_underscore = false;
    for (index, c) in digits.chars().enumerate() {
        if c == '_' {
            if index == 0 || previous_underscore || index + 1 == digits.len() {
                return None;
            }
            previous_underscore = true;
        } else if c.is_ascii_digit() {
            previous_underscore = false;
            cleaned.push(c);
        } else {
            return None;
        }
    }
    let mut value = BigInt::from_str(&cleaned).ok()?;
    if negative {
        value = -value;
    }
    Some(value.to_string())
}

/// Ruby `Float.cast`-compatible conversion of a Ruby-native JSON value to the
/// canonical wire spelling.  Numbers keep their binary value; strings follow
/// `String#to_f` (including the `abc` -> `0.0` fallback).
pub fn ruby_float_wire_value(value: &serde_json::Value) -> Option<String> {
    use serde_json::Value;
    match value {
        Value::Number(number) => {
            let parsed: f64 = number.to_string().parse().ok()?;
            if parsed.is_finite() {
                Some(crate::values::float_wire(parsed))
            } else {
                None
            }
        }
        Value::String(text) => Some(crate::values::float_wire(ruby_string_to_f(text))),
        _ => None,
    }
}

/// Ruby `to_s` for a JSON value, matching Ruby 4.0's Array#inspect and
/// Hash#inspect spellings (`["a", 1]`, `{"a" => 1}`, `nil` nested).
pub fn ruby_to_s(value: &serde_json::Value) -> String {
    use serde_json::Value;
    fn inspect(value: &Value) -> String {
        match value {
            Value::Null => "nil".into(),
            Value::Bool(flag) => flag.to_string(),
            Value::Number(number) => ruby_number_to_s(&number.to_string()),
            Value::String(text) => format!("{text:?}"),
            Value::Array(items) => format!(
                "[{}]",
                items.iter().map(inspect).collect::<Vec<_>>().join(", ")
            ),
            Value::Object(map) => format!(
                "{{{}}}",
                map.iter()
                    .map(|(key, item)| format!("{:?} => {}", key, inspect(item)))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        }
    }
    match value {
        Value::Null => String::new(),
        Value::Bool(flag) => flag.to_string(),
        Value::Number(number) => ruby_number_to_s(&number.to_string()),
        Value::String(text) => text.clone(),
        other => inspect(other),
    }
}

fn ruby_number_to_s(spelling: &str) -> String {
    if spelling.contains(['.', 'e', 'E']) {
        spelling
            .parse::<f64>()
            .map(ruby_float_to_s)
            .unwrap_or_else(|_| spelling.to_owned())
    } else {
        spelling.to_owned()
    }
}

/// Canonical text for a named value's declared base, before facet validation.
/// String-like bases keep their text (whitespace was normalized by the caller);
/// lexical builtins use the shared Ruby-compatible codec; exact numeric bases
/// check their lexical grammar and preserve the authored spelling; float uses
/// the canonical wire spelling.
pub fn canonical_value_text(base: &str, text: &str) -> Result<String, &'static str> {
    match base {
        "string" | "symbol" | "reference" => Ok(text.to_owned()),
        "integer" | "positive_integer" | "non_negative_integer" => {
            if is_exact_integer(text) {
                Ok(text.to_owned())
            } else {
                Err("invalid integer")
            }
        }
        "decimal" | "rational" => {
            if is_exact_decimal(text) {
                Ok(text.to_owned())
            } else {
                Err("invalid decimal")
            }
        }
        "float" => {
            crate::values::parse_float_wire(text).map_err(|_| "invalid float")?;
            Ok(text.to_owned())
        }
        other => {
            let builtin: BuiltinType =
                serde_json::from_value(serde_json::Value::String(other.to_owned()))
                    .map_err(|_| "unknown named-value base")?;
            lexical::canonical_builtin_text(&builtin, text)
                .map_err(|_| "invalid value for the declared base")
        }
    }
}

/// Domain check of the declared base, evaluated in validation (Ruby's
/// `PositiveInteger.valid?` / `NonNegativeInteger.valid?` are lazy).
pub fn base_domain_ok(base: &str, text: &str) -> bool {
    match base {
        "positive_integer" => crate::values::integer_in_range(text, true),
        "non_negative_integer" => crate::values::integer_in_range(text, false),
        _ => true,
    }
}

/// Facet set of a named value type, constructed by generated models.
#[derive(Clone, Debug, Default)]
pub struct FacetSpec<'a> {
    pub length: Option<u64>,
    pub min_length: Option<u64>,
    pub max_length: Option<u64>,
    pub pattern: Option<&'a str>,
    pub min_inclusive: Option<&'a str>,
    pub max_inclusive: Option<&'a str>,
    pub min_exclusive: Option<&'a str>,
    pub max_exclusive: Option<&'a str>,
    pub total_digits: Option<u64>,
    pub fraction_digits: Option<u64>,
    pub enumeration: Option<&'a [&'a str]>,
}

pub fn is_numeric_base(base: &str) -> bool {
    matches!(
        base,
        "integer" | "positive_integer" | "non_negative_integer" | "decimal" | "rational" | "float"
    )
}

pub fn is_integer_base(base: &str) -> bool {
    matches!(
        base,
        "integer" | "positive_integer" | "non_negative_integer"
    )
}

pub fn is_digit_base(base: &str) -> bool {
    matches!(
        base,
        "integer" | "positive_integer" | "non_negative_integer" | "decimal" | "rational"
    )
}

pub fn is_temporal_base(base: &str) -> bool {
    matches!(
        base,
        "date" | "date_with_timezone" | "date_time" | "date_time_with_timezone" | "time"
    )
}

fn digit_counts_for(base: &str, text: &str) -> Option<(usize, usize)> {
    let fixed = if is_integer_base(base) {
        let canonical = canonical_integer_text(text)?;
        format!("{canonical}.0")
    } else {
        decimal_f_spelling(text)?
    };
    let unsigned = fixed.trim_start_matches('-');
    let (whole, fraction) = unsigned.split_once('.').unwrap_or((unsigned, ""));
    let significant_fraction = fraction.trim_end_matches('0');
    let significand = format!("{whole}{significant_fraction}");
    let significand = significand.trim_start_matches('0');
    Some((significand.len(), significant_fraction.len()))
}

/// XSD digit counts on a value's canonical fixed spelling; `zero` is `(0, 0)`.
pub fn digit_counts(base: &str, text: &str) -> Option<(usize, usize)> {
    digit_counts_for(base, text)
}

/// Parse the canonical date/time forms emitted by the shared lexical codec
/// into exact seconds since the Unix epoch (proleptic Gregorian calendar).
fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let yoe = year - era * 400;
    let mp = if month > 2 { month - 3 } else { month + 9 } as i64;
    let doy = (153 * mp + 2) / 5 + day as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn parse_date_component(text: &str) -> Option<(i64, u32, u32)> {
    let (negative, rest) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text),
    };
    let separator = rest.find('-')?;
    let year_digits = &rest[..separator];
    if year_digits.len() < 4 || !year_digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let year = year_digits.parse::<i64>().ok()?;
    let year = if negative { -year } else { year };
    let after = &rest[separator + 1..];
    if after.len() != 5 || after.as_bytes()[2] != b'-' {
        return None;
    }
    let month = after[..2].parse::<u32>().ok()?;
    let day = after[3..].parse::<u32>().ok()?;
    if !(1..=12).contains(&month) {
        return None;
    }
    let leap = (year.rem_euclid(4) == 0 && year.rem_euclid(100) != 0) || year.rem_euclid(400) == 0;
    let max_day = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return None,
    };
    if day == 0 || day > max_day {
        return None;
    }
    Some((year, month, day))
}

fn parse_time_component(text: &str) -> Option<(u32, u32, u32, BigRational)> {
    let (clock, fraction) = match text.split_once('.') {
        Some((clock, fraction)) => {
            if fraction.is_empty() || !fraction.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            (clock, Some(fraction))
        }
        None => (text, None),
    };
    let fields: Vec<&str> = clock.split(':').collect();
    if fields.len() != 2 && fields.len() != 3 {
        return None;
    }
    let hour = fields[0].parse::<u32>().ok()?;
    let minute = fields[1].parse::<u32>().ok()?;
    let second = fields
        .get(2)
        .map_or(Some(0), |field| field.parse::<u32>().ok())?;
    if hour > 23 || minute > 59 || second > 60 {
        return None;
    }
    let fraction_value = match fraction {
        Some(fraction) => {
            let digits = BigInt::from_str(fraction).ok()?;
            BigRational::new(
                digits,
                BigInt::from(10u8).pow(u32::try_from(fraction.len()).ok()?),
            )
        }
        None => BigRational::zero(),
    };
    Some((hour, minute, second, fraction_value))
}

fn parse_offset(text: &str) -> Option<(&str, i64)> {
    if let Some(body) = text.strip_suffix('Z').or_else(|| text.strip_suffix('z')) {
        return Some((body, 0));
    }
    if text.len() >= 6 {
        let tail = &text[text.len() - 6..];
        let bytes = tail.as_bytes();
        if (bytes[0] == b'+' || bytes[0] == b'-')
            && bytes[3] == b':'
            && bytes[1..3].iter().all(|b| b.is_ascii_digit())
            && bytes[4..6].iter().all(|b| b.is_ascii_digit())
        {
            let hours = tail[1..3].parse::<i64>().ok()?;
            let minutes = tail[4..6].parse::<i64>().ok()?;
            if hours > 24 || minutes > 59 || (hours == 24 && minutes != 0) {
                return None;
            }
            let total = (hours * 60 + minutes) * 60;
            let signed = if bytes[0] == b'-' { -total } else { total };
            return Some((&text[..text.len() - 6], signed));
        }
    }
    Some((text, 0))
}

fn temporal_instant(text: &str) -> Option<BigRational> {
    let text = text.trim();
    let (body, offset) = parse_offset(text)?;
    let (date_part, time_part): (Option<&str>, Option<&str>) = match body.find(['T', 't', ' ']) {
        Some(index) => (Some(&body[..index]), Some(&body[index + 1..])),
        None => {
            if body.contains(':') {
                (None, Some(body))
            } else {
                (Some(body), None)
            }
        }
    };
    let (days, time) = match date_part {
        Some(date) => {
            let (year, month, day) = parse_date_component(date)?;
            (days_from_civil(year, month, day), time_part)
        }
        None => (0, time_part),
    };
    let (hour, minute, second, fraction) = match time {
        Some(time) => parse_time_component(time)?,
        None => (0, 0, 0, BigRational::zero()),
    };
    let whole_seconds: i64 =
        days * 86_400 + hour as i64 * 3_600 + minute as i64 * 60 + second as i64 - offset;
    Some(BigRational::new(BigInt::from(whole_seconds), BigInt::one()) + fraction)
}

fn temporal_order(a: &str, b: &str) -> Option<Ordering> {
    temporal_instant(a)?.partial_cmp(&temporal_instant(b)?)
}

/// Compare two date/time bound strings chronologically.
pub fn temporal_compare(a: &str, b: &str) -> Option<Ordering> {
    temporal_order(a, b)
}

/// Whether a date/time bound string parses as an instant.
pub fn temporal_parse_ok(text: &str) -> bool {
    temporal_instant(text).is_some()
}

fn value_matches_literal(base: &str, text: &str, literal: &str) -> bool {
    if is_numeric_base(base) {
        match (
            parse_decimal_extended(text),
            parse_decimal_extended(literal),
        ) {
            (Some(a), Some(b)) => a == b,
            _ => text == literal,
        }
    } else if is_temporal_base(base) {
        match (temporal_instant(text), temporal_instant(literal)) {
            (Some(a), Some(b)) => a == b,
            _ => text == literal,
        }
    } else {
        text == literal
    }
}

/// Validate a named value against its declared base domain and facets in the
/// same order Ruby's `RestrictionValidation#validate_element_facets!` applies
/// them: ordered bounds, string length/pattern, digit facets, enumeration.
pub fn validate_value_facets(
    base: &str,
    text: &str,
    facets: &FacetSpec<'_>,
) -> Result<(), &'static str> {
    if !base_domain_ok(base, text) {
        return Err("value is outside the declared base domain");
    }
    let ordered = facets.min_inclusive.is_some()
        || facets.max_inclusive.is_some()
        || facets.min_exclusive.is_some()
        || facets.max_exclusive.is_some();
    if ordered {
        let compare = |bound: &str| -> Result<Ordering, &'static str> {
            if is_numeric_base(base) {
                let value = parse_decimal_extended(text).ok_or("invalid numeric value")?;
                let edge = parse_decimal_extended(bound).ok_or("invalid facet bound")?;
                Ok(value.cmp(&edge))
            } else if is_temporal_base(base) {
                temporal_order(text, bound).ok_or("invalid temporal value")
            } else {
                Err("ordered facets require a numeric or temporal base")
            }
        };
        if let Some(bound) = facets.min_inclusive {
            if compare(bound)? == Ordering::Less {
                return Err("value is below min_inclusive");
            }
        }
        if let Some(bound) = facets.max_inclusive {
            if compare(bound)? == Ordering::Greater {
                return Err("value is above max_inclusive");
            }
        }
        if let Some(bound) = facets.min_exclusive {
            if compare(bound)? != Ordering::Greater {
                return Err("value is not above min_exclusive");
            }
        }
        if let Some(bound) = facets.max_exclusive {
            if compare(bound)? != Ordering::Less {
                return Err("value is not below max_exclusive");
            }
        }
    }
    if let Some(pattern) = facets.pattern {
        if !pattern_matches(pattern, text) {
            return Err("value does not match the pattern facet");
        }
    }
    if facets.length.is_some() || facets.min_length.is_some() || facets.max_length.is_some() {
        let length = text.chars().count() as u64;
        if let Some(exact) = facets.length {
            if length != exact {
                return Err("value length does not equal the length facet");
            }
        }
        if let Some(min) = facets.min_length {
            if length < min {
                return Err("value is below min_length");
            }
        }
        if let Some(max) = facets.max_length {
            if length > max {
                return Err("value exceeds max_length");
            }
        }
    }
    if facets.total_digits.is_some() || facets.fraction_digits.is_some() {
        let (total, fraction) =
            digit_counts_for(base, text).ok_or("digit facets require numeric text")?;
        if let Some(limit) = facets.total_digits {
            if total as u64 > limit {
                return Err("value exceeds total_digits");
            }
        }
        if let Some(limit) = facets.fraction_digits {
            if fraction as u64 > limit {
                return Err("value exceeds fraction_digits");
            }
        }
    }
    if let Some(allowed) = facets.enumeration {
        if !allowed
            .iter()
            .any(|literal| value_matches_literal(base, text, literal))
        {
            return Err("value is not in the declared enumeration");
        }
    }
    Ok(())
}

/// Validate a declared default/enumeration literal against a named value's
/// facets, returning the Ruby-style violation description for declarations.
pub fn validate_literal_against_facets(
    base: &str,
    text: &str,
    facets: &FacetSpec<'_>,
) -> Option<String> {
    if let Err(reason) = validate_value_facets(base, text, facets) {
        Some(reason.to_owned())
    } else {
        None
    }
}

/// Compare two exact decimal/rational spellings numerically.
pub fn decimal_compare(a: &str, b: &str) -> Option<Ordering> {
    parse_decimal_extended(a)?.partial_cmp(&parse_decimal_extended(b)?)
}

/// Exact numeric equality for Ruby-native comparison of serialized values.
pub fn decimal_equal(a: &str, b: &str) -> bool {
    matches!(
        (parse_decimal_extended(a), parse_decimal_extended(b)),
        (Some(a), Some(b)) if a == b
    )
}

/// Plain decimal value of a Ruby-native BigDecimal spelling, used by the
/// generated JSON/YAML decode paths.
pub fn ruby_decimal_plain(text: &str) -> Option<String> {
    decimal_f_spelling(text)
}

/// Exact rational for a plain/exponent decimal string (for bound comparisons
/// in tests).
pub fn decimal_rational(text: &str) -> Option<BigRational> {
    parse_decimal_extended(text)
}

/// Parse a Ruby `BigDecimal`-style value from a Ruby-native JSON value: numbers
/// use their JSON spelling; strings are parsed directly.  Returns the
/// `BigDecimal#to_s("F")` spelling or `None` when the cast yields nil.
pub fn ruby_decimal_value(value: &serde_json::Value) -> Option<String> {
    use serde_json::Value;
    match value {
        Value::Number(number) => ruby_decimal_plain(&number.to_string()),
        Value::String(text) => ruby_decimal_plain(text),
        _ => None,
    }
}

/// Parse a Ruby `String#to_f` value for the Ruby-native float path,
/// returning the canonical wire spelling.
pub fn ruby_float_string_wire(text: &str) -> String {
    crate::values::float_wire(ruby_string_to_f(text))
}

/// Split a space-separated list value into its members exactly as Ruby's
/// `IdRefs`/`NmTokens` patterns tokenize: internal ASCII whitespace separates
/// members, leading/trailing whitespace is rejected.
pub fn split_list(text: &str, token: impl Fn(&str) -> bool) -> Option<Vec<&str>> {
    let bytes = text.as_bytes();
    let is_space = |byte: u8| matches!(byte, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c);
    if bytes.is_empty() || is_space(bytes[0]) || is_space(bytes[bytes.len() - 1]) {
        return None;
    }
    let mut members = Vec::new();
    let mut start = 0usize;
    let mut index = 0usize;
    while index <= bytes.len() {
        if index == bytes.len() || is_space(bytes[index]) {
            let member = &text[start..index];
            if !token(member) {
                return None;
            }
            members.push(member);
            while index < bytes.len() && is_space(bytes[index]) {
                index += 1;
            }
            start = index;
        }
        index += 1;
    }
    Some(members)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn white_space_matches_ruby_string_cast() {
        assert_eq!(
            normalize_white_space("  a\t b\n\n c  ", "collapse"),
            "a b c"
        );
        assert_eq!(normalize_white_space("a\tb\nc\rd", "replace"), "a b c d");
        assert_eq!(normalize_white_space("  a b  ", "replace"), "  a b  ");
        assert_eq!(normalize_white_space("  a\t b  ", "preserve"), "  a\t b  ");
        assert_eq!(
            normalize_white_space("  hello   world  ", "collapse"),
            "hello world"
        );
    }

    #[test]
    fn patterns_are_anchored_like_ruby() {
        assert!(pattern_matches("[a-z]+", "abc"));
        assert!(!pattern_matches("[a-z]+", "ABC"));
        assert!(!pattern_matches("[a-z]+", "abc\n"));
        assert!(pattern_matches("\\A[A-Z]{3}\\z", "ABC"));
    }

    #[test]
    fn decimal_spellings_match_ruby_bigdecimal() {
        for (input, fixed, scientific) in [
            ("123.45", "123.45", "0.12345e3"),
            ("0.15e1", "1.5", "0.15e1"),
            ("1.2300", "1.23", "0.123e1"),
            ("0", "0.0", "0.0"),
            ("-0.00", "-0.0", "-0.0"),
            ("100.00", "100.0", "0.1e3"),
            ("0.05", "0.05", "0.5e-1"),
            ("1e-5", "0.00001", "0.1e-4"),
            ("9.50", "9.5", "0.95e1"),
            ("100", "100.0", "0.1e3"),
        ] {
            assert_eq!(decimal_f_spelling(input).as_deref(), Some(fixed), "{input}");
            assert_eq!(
                ruby_bigdecimal_to_s(input).as_deref(),
                Some(scientific),
                "{input}"
            );
        }
    }

    #[test]
    fn ruby_integer_and_float_casts_match_ruby() {
        assert_eq!(ruby_integer_cast("0123").as_deref(), Some("83"));
        assert_eq!(ruby_integer_cast(" 123 ").as_deref(), Some("123"));
        assert_eq!(ruby_integer_cast("123.45").as_deref(), Some("123"));
        assert_eq!(ruby_integer_cast("1.23e2").as_deref(), Some("123"));
        assert_eq!(ruby_integer_cast("1_0").as_deref(), Some("10"));
        assert_eq!(ruby_integer_cast("not an integer"), None);
        assert_eq!(ruby_float_to_s(1e-5), "1.0e-05");
        assert_eq!(ruby_float_to_s(1e20), "1.0e+20");
        assert_eq!(ruby_float_to_s(1.5), "1.5");
        assert_eq!(ruby_string_to_f("abc"), 0.0);
        assert_eq!(ruby_string_to_f(" 1.5 "), 1.5);
    }

    #[test]
    fn digit_counts_match_ruby_semantics() {
        for (base, input, expected) in [
            ("decimal", "123.45", (5, 2)),
            ("decimal", "100", (3, 0)),
            ("decimal", "0.1", (1, 1)),
            ("decimal", "0.100", (1, 1)),
            ("decimal", "100.00", (3, 0)),
            ("decimal", "-123.45", (5, 2)),
            ("decimal", "12.340", (4, 2)),
            ("decimal", "0.05", (1, 2)),
            ("decimal", "0.001", (1, 3)),
            ("decimal", "0.5", (1, 1)),
            ("integer", "12345", (5, 0)),
            ("integer", "0", (0, 0)),
            ("decimal", "0", (0, 0)),
        ] {
            assert_eq!(digit_counts(base, input), Some(expected), "{base} {input}");
        }
    }

    #[test]
    fn ordered_and_digit_facets_match_ruby_error_results() {
        let value = "90071992547409931234567890.0001";
        for (facet, ok) in [
            (
                FacetSpec {
                    min_inclusive: Some(value),
                    ..Default::default()
                },
                true,
            ),
            (
                FacetSpec {
                    max_inclusive: Some(value),
                    ..Default::default()
                },
                true,
            ),
            (
                FacetSpec {
                    min_exclusive: Some(value),
                    ..Default::default()
                },
                false,
            ),
            (
                FacetSpec {
                    max_exclusive: Some(value),
                    ..Default::default()
                },
                false,
            ),
        ] {
            assert_eq!(validate_value_facets("decimal", value, &facet).is_ok(), ok);
        }
        let too_many = FacetSpec {
            total_digits: Some(5),
            ..Default::default()
        };
        assert!(validate_value_facets("decimal", "123.456", &too_many).is_err());
        let fraction_zero = FacetSpec {
            fraction_digits: Some(0),
            ..Default::default()
        };
        assert!(validate_value_facets("decimal", "0.0", &fraction_zero).is_ok());
    }

    #[test]
    fn temporal_bounds_compare_instants_across_offsets() {
        let facets = FacetSpec {
            min_inclusive: Some("2020-01-01T00:00:00+00:00"),
            ..Default::default()
        };
        assert!(validate_value_facets("date_time", "2020-01-01T01:00:00+01:00", &facets).is_ok());
        assert!(validate_value_facets("date_time", "2019-12-31T23:00:00+00:00", &facets).is_err());
    }

    #[test]
    fn list_tokenization_matches_ruby_whitespace_rules() {
        let idref = |t: &str| {
            let mut bytes = t.bytes();
            bytes
                .next()
                .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
                && bytes.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
        };
        assert_eq!(
            split_list("a1  b2\tc3\nd4", idref),
            Some(vec!["a1", "b2", "c3", "d4"])
        );
        assert_eq!(split_list(" a1", idref), None);
        assert_eq!(split_list("a1 ", idref), None);
        assert_eq!(split_list("a1\u{00a0}b2", idref), None);
        assert_eq!(split_list("1a b2", idref), None);
    }

    #[test]
    fn ruby_to_s_matches_ruby_inspect() {
        use serde_json::json;
        assert_eq!(ruby_to_s(&json!(null)), "");
        assert_eq!(ruby_to_s(&json!(true)), "true");
        assert_eq!(ruby_to_s(&json!(123)), "123");
        assert_eq!(ruby_to_s(&json!(1e-5)), "1.0e-05");
        assert_eq!(ruby_to_s(&json!(["a", 1])), "[\"a\", 1]");
        assert_eq!(
            ruby_to_s(&json!({"a": 1, "b": [true, null]})),
            "{\"a\" => 1, \"b\" => [true, nil]}"
        );
    }
}
