//! Builtin scalar casts following the `portable-exact-json-v1` contracts.

use super::{ExecutionError, HydratedValue, ScalarValue};
use crate::contracts::BuiltinType;
use crate::value::Value;
use crate::values::lexical;
use crate::values::{
    float_wire, integer_in_range, is_exact_decimal, is_exact_integer, parse_float_wire,
    render_decimal, ExactDecimal,
};

fn cast_error(builtin: &BuiltinType, value: &Value, detail: impl Into<String>) -> ExecutionError {
    ExecutionError::Cast {
        builtin: builtin_name(builtin),
        value: value.to_json_string(),
        detail: detail.into(),
    }
}

fn builtin_name(builtin: &BuiltinType) -> String {
    serde_json::to_value(builtin)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_else(|| format!("{builtin:?}"))
}

fn text(builtin: &BuiltinType, value: &Value) -> Result<String, ExecutionError> {
    match value {
        Value::String(text) => Ok(text.clone()),
        Value::Number(number) => Ok(number.clone()),
        Value::Bool(flag) => Ok(if *flag { "true" } else { "false" }.into()),
        _ => Err(cast_error(
            builtin,
            value,
            "expected a scalar text or number value",
        )),
    }
}

fn string_value(builtin: &BuiltinType, value: &Value) -> Result<String, ExecutionError> {
    match value {
        Value::String(text) => Ok(text.clone()),
        Value::Number(number) => Ok(number.clone()),
        Value::Bool(flag) => Ok(if *flag { "true" } else { "false" }.into()),
        _ => Err(cast_error(builtin, value, "expected a scalar value")),
    }
}

/// Cast a neutral input value through a builtin scalar contract.
pub fn cast_builtin(builtin: &BuiltinType, value: &Value) -> Result<HydratedValue, ExecutionError> {
    if value.is_null() {
        return Ok(HydratedValue::Null);
    }
    if matches!(builtin, BuiltinType::Hash) {
        // A builtin hash value is any neutral JSON value the portable
        // boundary can carry exactly.
        return Ok(HydratedValue::Raw(value.clone()));
    }
    let result = match builtin {
        BuiltinType::String => {
            let text = string_value(builtin, value)?;
            ScalarValue::Text {
                builtin: BuiltinType::String,
                value: text,
            }
        }
        BuiltinType::Symbol => {
            let mut text = text(builtin, value)?;
            // Ruby's symbol cast unwraps only the wrapped `:name:` form.
            if text.len() >= 3 && text.starts_with(':') && text.ends_with(':') {
                text = text[1..text.len() - 1].to_owned();
            }
            if text.is_empty() {
                return Err(cast_error(builtin, value, "symbol must not be empty"));
            }
            ScalarValue::Text {
                builtin: builtin.clone(),
                value: text,
            }
        }
        BuiltinType::Boolean => {
            let flag = match value {
                Value::Bool(flag) => *flag,
                Value::String(text) => parse_boolean_text(text).ok_or_else(|| {
                    cast_error(builtin, value, "expected a boolean lexical value")
                })?,
                Value::Number(number) => match number.as_str() {
                    "1" => true,
                    "0" => false,
                    _ => {
                        return Err(cast_error(
                            builtin,
                            value,
                            "expected a boolean lexical value",
                        ))
                    }
                },
                _ => return Err(cast_error(builtin, value, "expected a boolean value")),
            };
            ScalarValue::Boolean(flag)
        }
        BuiltinType::Integer => {
            let source = numeric_text(builtin, value)?;
            if !is_exact_integer(&source) {
                return Err(cast_error(
                    builtin,
                    value,
                    "expected an exact integer decimal string",
                ));
            }
            let integer = crate::values::ExactInteger::parse(&source)
                .map_err(|error| cast_error(builtin, value, error.to_string()))?;
            ScalarValue::Text {
                builtin: builtin.clone(),
                value: integer.as_bigint().to_string(),
            }
        }
        BuiltinType::PositiveInteger | BuiltinType::NonNegativeInteger => {
            let source = numeric_text(builtin, value)?;
            let positive = matches!(builtin, BuiltinType::PositiveInteger);
            if !integer_in_range(&source, positive) {
                return Err(cast_error(
                    builtin,
                    value,
                    "value is outside the restricted integer domain",
                ));
            }
            let integer = crate::values::ExactInteger::parse(&source)
                .map_err(|error| cast_error(builtin, value, error.to_string()))?;
            ScalarValue::Text {
                builtin: builtin.clone(),
                value: integer.as_bigint().to_string(),
            }
        }
        BuiltinType::Decimal | BuiltinType::Rational => {
            let source = numeric_text(builtin, value)?;
            if !is_exact_decimal(&source) {
                return Err(cast_error(
                    builtin,
                    value,
                    "expected a plain exact decimal string",
                ));
            }
            let decimal = ExactDecimal::parse(&source)
                .map_err(|error| cast_error(builtin, value, error.to_string()))?;
            let canonical = render_decimal(decimal.rational())
                .map_err(|error| cast_error(builtin, value, error.to_string()))?;
            ScalarValue::Text {
                builtin: builtin.clone(),
                value: canonical,
            }
        }
        BuiltinType::Float => match value {
            Value::Number(number) => {
                let parsed: f64 = number
                    .parse()
                    .map_err(|_| cast_error(builtin, value, "invalid float number"))?;
                if !parsed.is_finite() {
                    return Err(cast_error(builtin, value, "float must be finite"));
                }
                ScalarValue::Text {
                    builtin: builtin.clone(),
                    value: float_wire(parsed),
                }
            }
            Value::String(source) => {
                parse_float_wire(source)
                    .map_err(|error| cast_error(builtin, value, error.to_string()))?;
                ScalarValue::Text {
                    builtin: builtin.clone(),
                    value: source.clone(),
                }
            }
            _ => {
                return Err(cast_error(
                    builtin,
                    value,
                    "expected a canonical float string or number",
                ))
            }
        },
        BuiltinType::Reference => {
            let source = text(builtin, value)?;
            if source.is_empty()
                || source
                    .chars()
                    .any(|ch| ch.is_control() || ch.is_whitespace())
            {
                return Err(cast_error(builtin, value, "invalid reference text"));
            }
            ScalarValue::Text {
                builtin: builtin.clone(),
                value: source,
            }
        }
        BuiltinType::Token
        | BuiltinType::Uri
        | BuiltinType::Email
        | BuiltinType::Hostname
        | BuiltinType::Ip
        | BuiltinType::Date
        | BuiltinType::Time
        | BuiltinType::DateTime
        | BuiltinType::TimeWithoutDate
        | BuiltinType::Duration
        | BuiltinType::Qname
        | BuiltinType::Base64Binary
        | BuiltinType::HexBinary
        | BuiltinType::EmailAddress
        | BuiltinType::IpV4Address
        | BuiltinType::IpV6Address
        | BuiltinType::Uuid
        | BuiltinType::UriReference
        | BuiltinType::DateWithTimezone
        | BuiltinType::DateTimeWithTimezone
        | BuiltinType::DayTimeDuration
        | BuiltinType::YearMonthDuration
        | BuiltinType::GYear
        | BuiltinType::GYearMonth
        | BuiltinType::GMonth
        | BuiltinType::GMonthDay
        | BuiltinType::GDay
        | BuiltinType::IdRefs
        | BuiltinType::NmTokens => {
            let source = text(builtin, value)?;
            let canonical = lexical::canonical_builtin_text(builtin, &source)
                .map_err(|detail| cast_error(builtin, value, detail))?;
            ScalarValue::Text {
                builtin: builtin.clone(),
                value: canonical,
            }
        }
        BuiltinType::Hash => unreachable!("hash is handled before the scalar match"),
    };
    match result {
        ScalarValue::Boolean(_) | ScalarValue::Text { .. } => Ok(HydratedValue::Scalar(result)),
    }
}

fn numeric_text(builtin: &BuiltinType, value: &Value) -> Result<String, ExecutionError> {
    match value {
        Value::String(text) => Ok(text.clone()),
        Value::Number(number) => Ok(number.clone()),
        _ => Err(cast_error(
            builtin,
            value,
            "expected an exact numeric string",
        )),
    }
}

fn parse_boolean_text(text: &str) -> Option<bool> {
    let lowered = text.to_ascii_lowercase();
    match lowered.as_str() {
        "true" | "t" | "yes" | "y" | "1" => Some(true),
        "false" | "f" | "no" | "n" | "0" => Some(false),
        _ => None,
    }
}
