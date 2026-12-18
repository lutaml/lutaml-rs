//! Builtin scalar casts following the `portable-exact-json-v1` contracts.

use super::{ExecutionError, HydratedValue, ScalarValue};
use crate::contracts::BuiltinType;
use crate::value::Value;
use crate::values::{
    float_wire, integer_in_range, is_exact_decimal, is_exact_integer, parse_float_wire,
    render_decimal, valid_hostname, ExactDecimal,
};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::str::FromStr;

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
        BuiltinType::Token => {
            let text = text(builtin, value)?;
            if text.is_empty() {
                return Err(cast_error(builtin, value, "token must not be empty"));
            }
            ScalarValue::Text {
                builtin: builtin.clone(),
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
        BuiltinType::Date => {
            let source = text(builtin, value)?;
            validate_date(&source).map_err(|detail| cast_error(builtin, value, detail))?;
            ScalarValue::Text {
                builtin: builtin.clone(),
                value: source,
            }
        }
        BuiltinType::DateWithTimezone => {
            let source = text(builtin, value)?;
            let (date_part, zone) = split_timezone(&source)
                .ok_or_else(|| cast_error(builtin, value, "date requires a timezone"))?;
            validate_date(date_part).map_err(|detail| cast_error(builtin, value, detail))?;
            validate_timezone(zone).map_err(|detail| cast_error(builtin, value, detail))?;
            ScalarValue::Text {
                builtin: builtin.clone(),
                value: source,
            }
        }
        BuiltinType::DateTime | BuiltinType::DateTimeWithTimezone => {
            let source = text(builtin, value)?;
            let require_zone = matches!(builtin, BuiltinType::DateTimeWithTimezone);
            validate_datetime(&source, require_zone)
                .map_err(|detail| cast_error(builtin, value, detail))?;
            ScalarValue::Text {
                builtin: builtin.clone(),
                value: source,
            }
        }
        BuiltinType::Time => {
            let source = text(builtin, value)?;
            validate_time_or_datetime(&source, false)
                .map_err(|detail| cast_error(builtin, value, detail))?;
            ScalarValue::Text {
                builtin: builtin.clone(),
                value: source,
            }
        }
        BuiltinType::TimeWithoutDate => {
            let source = text(builtin, value)?;
            validate_time_part(&source).map_err(|detail| cast_error(builtin, value, detail))?;
            ScalarValue::Text {
                builtin: builtin.clone(),
                value: source,
            }
        }
        BuiltinType::Duration => {
            let source = text(builtin, value)?;
            validate_duration(&source).map_err(|detail| cast_error(builtin, value, detail))?;
            ScalarValue::Text {
                builtin: builtin.clone(),
                value: source,
            }
        }
        BuiltinType::DayTimeDuration => {
            let source = text(builtin, value)?;
            validate_day_time_duration(&source)
                .map_err(|detail| cast_error(builtin, value, detail))?;
            ScalarValue::Text {
                builtin: builtin.clone(),
                value: source,
            }
        }
        BuiltinType::YearMonthDuration => {
            let source = text(builtin, value)?;
            validate_year_month_duration(&source)
                .map_err(|detail| cast_error(builtin, value, detail))?;
            ScalarValue::Text {
                builtin: builtin.clone(),
                value: source,
            }
        }
        BuiltinType::Hostname => {
            let source = text(builtin, value)?;
            if !valid_hostname(&source) {
                return Err(cast_error(builtin, value, "invalid hostname"));
            }
            ScalarValue::Text {
                builtin: builtin.clone(),
                value: source,
            }
        }
        BuiltinType::Ip => {
            let source = text(builtin, value)?;
            IpAddr::from_str(&source)
                .map_err(|_| cast_error(builtin, value, "invalid IP address"))?;
            ScalarValue::Text {
                builtin: builtin.clone(),
                value: source,
            }
        }
        BuiltinType::IpV4Address => {
            let source = text(builtin, value)?;
            Ipv4Addr::from_str(&source)
                .map_err(|_| cast_error(builtin, value, "invalid IPv4 address"))?;
            ScalarValue::Text {
                builtin: builtin.clone(),
                value: source,
            }
        }
        BuiltinType::IpV6Address => {
            let source = text(builtin, value)?;
            Ipv6Addr::from_str(&source)
                .map_err(|_| cast_error(builtin, value, "invalid IPv6 address"))?;
            ScalarValue::Text {
                builtin: builtin.clone(),
                value: source,
            }
        }
        BuiltinType::Uuid => {
            let source = text(builtin, value)?;
            if !valid_uuid(&source) {
                return Err(cast_error(builtin, value, "invalid UUID"));
            }
            ScalarValue::Text {
                builtin: builtin.clone(),
                value: source,
            }
        }
        BuiltinType::Base64Binary => {
            let source = text(builtin, value)?;
            if !valid_base64(&source) {
                return Err(cast_error(builtin, value, "invalid base64 text"));
            }
            ScalarValue::Text {
                builtin: builtin.clone(),
                value: source,
            }
        }
        BuiltinType::HexBinary => {
            let source = text(builtin, value)?;
            if source.len() % 2 != 0 || !source.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(cast_error(builtin, value, "invalid hexadecimal text"));
            }
            ScalarValue::Text {
                builtin: builtin.clone(),
                value: source,
            }
        }
        BuiltinType::Qname => {
            let source = text(builtin, value)?;
            if !valid_qname(&source) {
                return Err(cast_error(builtin, value, "invalid QName"));
            }
            ScalarValue::Text {
                builtin: builtin.clone(),
                value: source,
            }
        }
        BuiltinType::Email | BuiltinType::EmailAddress => {
            let source = text(builtin, value)?;
            if !valid_email(&source) {
                return Err(cast_error(builtin, value, "invalid email address"));
            }
            ScalarValue::Text {
                builtin: builtin.clone(),
                value: source,
            }
        }
        BuiltinType::Uri | BuiltinType::UriReference | BuiltinType::Reference => {
            let source = text(builtin, value)?;
            if source.is_empty()
                || source
                    .chars()
                    .any(|ch| ch.is_control() || ch.is_whitespace())
            {
                return Err(cast_error(builtin, value, "invalid URI text"));
            }
            ScalarValue::Text {
                builtin: builtin.clone(),
                value: source,
            }
        }
        BuiltinType::Hash => unreachable!("hash is handled before the scalar match"),
    };
    match result {
        ScalarValue::Boolean(_) | ScalarValue::Text { .. } => {
            // Boolean is not a ScalarValue variant field problem; handled below.
            Ok(HydratedValue::Scalar(result))
        }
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

// ---- ISO 8601 lexical validation --------------------------------------------

fn validate_date(text: &str) -> Result<(), String> {
    let bytes = text.as_bytes();
    if bytes.len() < 10 {
        return Err("expected an ISO date YYYY-MM-DD".into());
    }
    if bytes[4] != b'-' || bytes[7] != b'-' {
        return Err("expected an ISO date YYYY-MM-DD".into());
    }
    let year = parse_digits(&text[0..4])?;
    let month = parse_digits(&text[5..7])?;
    let day = parse_digits(&text[8..10])?;
    if bytes.len() > 10 {
        return Err("unexpected trailing characters in date".into());
    }
    if !(1..=12).contains(&month) {
        return Err("month is out of range".into());
    }
    let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    let max_day = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => unreachable!(),
    };
    if !(1..=max_day).contains(&day) {
        return Err("day is out of range".into());
    }
    Ok(())
}

fn parse_digits(text: &str) -> Result<u32, String> {
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return Err("expected digits".into());
    }
    text.parse::<u32>()
        .map_err(|_| "numeric component is out of range".into())
}

fn split_timezone(text: &str) -> Option<(&str, &str)> {
    if let Some(rest) = text.strip_suffix('Z').or_else(|| text.strip_suffix('z')) {
        return Some((rest, &text[rest.len()..]));
    }
    // Find a + or - after the date/time part (not the date hyphen).
    let bytes = text.as_bytes();
    let mut index = bytes.len();
    while index > 0 {
        let byte = bytes[index - 1];
        if byte == b'+' || byte == b'-' {
            // Treat the '-' at position 4/7 (date separators) as part of date.
            if byte == b'-' && (index == 5 || index == 8) {
                return None;
            }
            return Some((&text[..index - 1], &text[index - 1..]));
        }
        if byte == b'T' || byte == b't' {
            break;
        }
        index -= 1;
    }
    None
}

fn validate_timezone(text: &str) -> Result<(), String> {
    if text == "Z" || text == "z" {
        return Ok(());
    }
    let bytes = text.as_bytes();
    if bytes.len() != 6 || (bytes[0] != b'+' && bytes[0] != b'-') || bytes[3] != b':' {
        return Err("invalid timezone offset".into());
    }
    let hours = parse_digits(&text[1..3])?;
    let minutes = parse_digits(&text[4..6])?;
    if hours > 14 || minutes > 59 || (hours == 14 && minutes != 0) {
        return Err("timezone offset is out of range".into());
    }
    Ok(())
}

fn validate_time_core(text: &str) -> Result<(), String> {
    let bytes = text.as_bytes();
    if bytes.len() < 8 || bytes[2] != b':' || bytes[5] != b':' {
        return Err("expected an ISO time HH:MM:SS".into());
    }
    let hour = parse_digits(&text[0..2])?;
    let minute = parse_digits(&text[3..5])?;
    let second = parse_digits(&text[6..8])?;
    if hour > 23 {
        return Err("hour is out of range".into());
    }
    if minute > 59 {
        return Err("minute is out of range".into());
    }
    if second > 60 {
        return Err("second is out of range".into());
    }
    if bytes.len() > 8 {
        let rest = &text[8..];
        if let Some(fraction) = rest.strip_prefix('.') {
            let digits = fraction.bytes().take_while(|b| b.is_ascii_digit()).count();
            if digits == 0 {
                return Err("fraction has no digits".into());
            }
            let tail = &fraction[digits..];
            if !tail.is_empty() {
                validate_timezone(tail)?;
            }
        } else if !rest.is_empty() {
            validate_timezone(rest)?;
        }
    }
    Ok(())
}

fn validate_time_part(text: &str) -> Result<(), String> {
    if let Some((core, zone)) = split_timezone(text) {
        validate_time_core(core)?;
        validate_timezone(zone)?;
        return Ok(());
    }
    validate_time_core(text)
}

fn validate_datetime(text: &str, require_zone: bool) -> Result<(), String> {
    let (body, zone) = match split_timezone(text) {
        Some((body, zone)) => (body, Some(zone)),
        None => (text, None),
    };
    if require_zone && zone.is_none() {
        return Err("date-time requires a timezone offset".into());
    }
    let Some(separator) = body.find(['T', 't']) else {
        return Err("expected 'T' between date and time".into());
    };
    let date = &body[..separator];
    let time = &body[separator + 1..];
    validate_date(date)?;
    validate_time_core(time)?;
    if let Some(zone) = zone {
        validate_timezone(zone)?;
    }
    Ok(())
}

fn validate_time_or_datetime(text: &str, require_zone: bool) -> Result<(), String> {
    if text.contains('T') || text.contains('t') || text.matches('-').count() >= 2 {
        validate_datetime(text, require_zone)
    } else {
        validate_time_part(text)
    }
}

fn validate_duration(text: &str) -> Result<(), String> {
    if !text.starts_with('P') {
        return Err("duration must start with P".into());
    }
    let rest = &text[1..];
    if rest.is_empty() {
        return Err("duration has no components".into());
    }
    let (date_part, time_part) = match rest.split_once('T') {
        Some((date, time)) => (date, Some(time)),
        None => (rest, None),
    };
    if date_part.is_empty() && time_part.is_none() {
        return Err("duration has no components".into());
    }
    let mut seen_date = false;
    let mut seen = [false; 3];
    parse_duration_components(date_part, &mut seen, "YMD", &mut seen_date)?;
    if let Some(time) = time_part {
        if time.is_empty() {
            return Err("duration T has no time components".into());
        }
        let mut seen_time = false;
        parse_time_duration_components(time, &mut seen_time)?;
        if !seen_time {
            return Err("duration T has no time components".into());
        }
    }
    if !seen_date && time_part.is_none() {
        return Err("duration has no components".into());
    }
    Ok(())
}

fn parse_duration_components(
    text: &str,
    seen: &mut [bool; 3],
    markers: &str,
    any: &mut bool,
) -> Result<(), String> {
    let bytes = text.as_bytes();
    let mut index = 0;
    let mut last_marker = 0usize;
    while index < bytes.len() {
        let start = index;
        while index < bytes.len() && bytes[index].is_ascii_digit() {
            index += 1;
        }
        if index == start || index >= bytes.len() {
            return Err("invalid duration component".into());
        }
        let marker = bytes[index] as char;
        let Some(position) = markers.find(marker) else {
            return Err("invalid duration component marker".into());
        };
        if position < last_marker || seen[position] {
            return Err("duration components out of order".into());
        }
        seen[position] = true;
        last_marker = position;
        *any = true;
        index += 1;
    }
    Ok(())
}

fn parse_time_duration_components(text: &str, any: &mut bool) -> Result<(), String> {
    let bytes = text.as_bytes();
    let mut index = 0;
    let mut stage = 0u8;
    while index < bytes.len() {
        let start = index;
        while index < bytes.len() && bytes[index].is_ascii_digit() {
            index += 1;
        }
        if index == start {
            return Err("invalid time duration component".into());
        }
        if index < bytes.len() && bytes[index] == b'.' {
            index += 1;
            let frac_start = index;
            while index < bytes.len() && bytes[index].is_ascii_digit() {
                index += 1;
            }
            if index == frac_start {
                return Err("invalid duration fraction".into());
            }
        }
        if index >= bytes.len() {
            return Err("missing duration unit".into());
        }
        let marker = bytes[index] as char;
        let next = match marker {
            'H' => 1,
            'M' => 2,
            'S' => 3,
            _ => return Err("invalid time duration unit".into()),
        };
        if next <= stage {
            return Err("time duration components out of order".into());
        }
        if marker != 'S' && index > start && bytes[start..index].contains(&b'.') {
            return Err("only seconds may carry a fraction".into());
        }
        stage = next;
        *any = true;
        index += 1;
    }
    Ok(())
}

fn validate_day_time_duration(text: &str) -> Result<(), String> {
    let rest = text.strip_prefix('-').unwrap_or(text);
    let Some(rest) = rest.strip_prefix('P') else {
        return Err("day-time duration must start with P".into());
    };
    if rest.is_empty() {
        return Err("day-time duration has no components".into());
    }
    let (date, time) = match rest.split_once('T') {
        Some((date, time)) => (date, Some(time)),
        None => (rest, None),
    };
    let mut days = false;
    if !date.is_empty() {
        let Some(number) = date.strip_suffix('D') else {
            return Err("day-time duration only allows D before T".into());
        };
        if number.is_empty() || !number.bytes().all(|b| b.is_ascii_digit()) {
            return Err("invalid day component".into());
        }
        days = true;
    }
    if let Some(time) = time {
        if time.is_empty() {
            return Err("T has no time components".into());
        }
        let mut seen = false;
        parse_time_duration_components(time, &mut seen)?;
        if !seen {
            return Err("T has no time components".into());
        }
    } else if !days {
        return Err("day-time duration has no components".into());
    }
    Ok(())
}

fn validate_year_month_duration(text: &str) -> Result<(), String> {
    let rest = text.strip_prefix('-').unwrap_or(text);
    let Some(rest) = rest.strip_prefix('P') else {
        return Err("year-month duration must start with P".into());
    };
    if rest.is_empty() {
        return Err("year-month duration has no components".into());
    }
    let bytes = rest.as_bytes();
    let mut index = 0;
    let mut stage = 0u8;
    while index < bytes.len() {
        let start = index;
        while index < bytes.len() && bytes[index].is_ascii_digit() {
            index += 1;
        }
        if index == start || index >= bytes.len() {
            return Err("invalid year-month component".into());
        }
        let marker = bytes[index] as char;
        let next = match marker {
            'Y' => 1u8,
            'M' => 2u8,
            _ => return Err("year-month duration allows only Y and M".into()),
        };
        if next <= stage {
            return Err("year-month components out of order".into());
        }
        stage = next;
        index += 1;
    }
    Ok(())
}

fn valid_uuid(text: &str) -> bool {
    let bytes = text.as_bytes();
    if bytes.len() != 36 {
        return false;
    }
    for (index, byte) in bytes.iter().enumerate() {
        match index {
            8 | 13 | 18 | 23 => {
                if *byte != b'-' {
                    return false;
                }
            }
            14 => {
                if !matches!(*byte, b'4' | b'5') {
                    return false;
                }
            }
            19 => {
                if !matches!(*byte, b'8' | b'9' | b'a' | b'b' | b'A' | b'B') {
                    return false;
                }
            }
            _ => {
                if !byte.is_ascii_hexdigit() {
                    return false;
                }
            }
        }
    }
    true
}

fn valid_base64(text: &str) -> bool {
    if text.is_empty() {
        return true;
    }
    let bytes = text.as_bytes();
    if bytes.len() % 4 != 0 {
        return false;
    }
    let first_padding = bytes.iter().position(|byte| *byte == b'=');
    let data = first_padding.unwrap_or(bytes.len());
    if bytes[..data]
        .iter()
        .any(|byte| !(byte.is_ascii_alphanumeric() || *byte == b'+' || *byte == b'/'))
    {
        return false;
    }
    if let Some(position) = first_padding {
        let padding = bytes.len() - position;
        if padding > 2 {
            return false;
        }
        if bytes[position..].iter().any(|byte| *byte != b'=') {
            return false;
        }
    }
    true
}

fn valid_qname(text: &str) -> bool {
    let mut parts = text.split(':');
    let first = parts.next().unwrap_or("");
    if !valid_ncname(first) {
        return false;
    }
    match parts.next() {
        None => true,
        Some(local) => parts.next().is_none() && valid_ncname(local),
    }
}

fn valid_ncname(text: &str) -> bool {
    let mut chars = text.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !(first.is_ascii_alphabetic() || first == '_') {
        return false;
    }
    chars.all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.'))
}

fn valid_email(text: &str) -> bool {
    let mut parts = text.split('@');
    let Some(local) = parts.next() else {
        return false;
    };
    let Some(domain) = parts.next() else {
        return false;
    };
    if parts.next().is_some() || local.is_empty() || domain.is_empty() {
        return false;
    }
    !local
        .chars()
        .chain(domain.chars())
        .any(|ch| ch.is_control() || ch.is_whitespace())
}
