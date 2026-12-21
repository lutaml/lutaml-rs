//! TOML value conversion used by generated static models.
use crate::contracts::*;
use serde_json::Value;
use teptris::{DatetimeKind, Table, Value as Toml};

#[doc(hidden)]
pub fn toml_error(mut error: Box<ContractError>) -> Box<ContractError> {
    error.format = Some("toml".into());
    if let Some(prefix) = error.location.strip_suffix("/mappings/json") {
        error.location = format!("{prefix}/mappings/toml");
    }
    error
}

fn invalid(id: &str, location: &str, detail: impl std::fmt::Display) -> Box<ContractError> {
    Box::new(ContractError {
        reason: ErrorReason::InvalidDocument,
        model_id: Some(id.into()),
        attribute: None,
        format: Some("toml".into()),
        rule: None,
        location: location.into(),
        klass: None,
        detail: Some(detail.to_string()),
    })
}

#[doc(hidden)]
pub fn parse(input: &str, id: &str) -> ContractResult<Value> {
    let value = teptris::loads(input.as_bytes()).map_err(|e| invalid(id, "/input", e))?;
    let lexical = if contains_datetime(&value) {
        Some(
            teptris::loads(quote_datetimes(input).as_bytes())
                .map_err(|e| invalid(id, "/input", e))?,
        )
    } else {
        None
    };
    from_toml(value, lexical.as_ref()).map_err(|e| invalid(id, "/input", e))
}

#[doc(hidden)]
pub fn dump(input: &str, id: &str) -> ContractResult<String> {
    let value = serde_json::from_str(input).map_err(|e| invalid(id, "/output", e))?;
    let table = to_toml(value).map_err(|e| invalid(id, "/output", e))?;
    let text = teptris::dump(&table).map_err(|e| invalid(id, "/output", e))?;
    Ok(ruby_toml_quotes(&text))
}

/// Ruby's TOML emitter writes ordinary string literals with basic double
/// quotes; teptris prefers literal single quotes when it can.
fn ruby_toml_quotes(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::new();
    let mut i = 0usize;
    while i < chars.len() {
        if chars[i] != '\'' {
            out.push(chars[i]);
            i += 1;
            continue;
        }
        if chars.get(i..i + 3).is_some_and(|s| s == ['\'', '\'', '\'']) {
            let start = i;
            i += 3;
            while i < chars.len() {
                if chars.get(i..i + 3).is_some_and(|s| s == ['\'', '\'', '\'']) {
                    i += 3;
                    break;
                }
                i += 1;
            }
            out.extend(chars[start..i].iter());
            continue;
        }
        let start = i;
        i += 1;
        while i < chars.len() && chars[i] != '\'' {
            i += 1;
        }
        let inner = &chars[start + 1..i];
        let convertible = inner
            .iter()
            .all(|c| !c.is_control() && *c != '\\' && *c != '\n' && *c != '\r');
        if i < chars.len() && convertible {
            out.push('"');
            for c in inner {
                if *c == '"' {
                    out.push('\\');
                }
                out.push(*c);
            }
            out.push('"');
            i += 1;
        } else {
            if i < chars.len() {
                i += 1;
            }
            out.extend(chars[start..i].iter());
        }
    }
    out
}

fn contains_datetime(value: &Toml) -> bool {
    match value {
        Toml::Datetime(_) => true,
        Toml::Array(items) => items.iter().any(contains_datetime),
        Toml::Table(table) => table.iter().any(|(_, value)| contains_datetime(value)),
        _ => false,
    }
}

fn from_toml(value: Toml, lexical: Option<&Toml>) -> Result<Value, &'static str> {
    Ok(match value {
        Toml::String(s) => Value::String(s),
        Toml::Integer(n) => Value::Number(n.into()),
        Toml::Float(n) => Value::Number(
            serde_json::Number::from_f64(n).ok_or("non-finite TOML floats are unsupported")?,
        ),
        Toml::Boolean(b) => Value::Bool(b),
        Toml::Datetime(datetime) => {
            let raw = lexical
                .and_then(Toml::as_str)
                .ok_or("missing TOML datetime source text")?;
            let kind = match datetime.kind {
                DatetimeKind::Offset => "offset datetime",
                DatetimeKind::LocalDateTime => "local datetime",
                DatetimeKind::Date => "local date",
                DatetimeKind::Time => "local time",
            };
            // TOML has no null literal, so this marker cannot come from user data.
            serde_json::json!([null, kind, raw])
        }
        Toml::Array(items) => Value::Array(
            items
                .into_iter()
                .enumerate()
                .map(|(i, value)| {
                    from_toml(
                        value,
                        lexical.and_then(Toml::as_array).and_then(|a| a.get(i)),
                    )
                })
                .collect::<Result<_, _>>()?,
        ),
        Toml::Table(table) => Value::Object(
            table
                .into_entries()
                .into_iter()
                .map(|(key, value)| {
                    from_toml(value, lexical.and_then(|v| v.get(&key))).map(|value| (key, value))
                })
                .collect::<Result<_, _>>()?,
        ),
    })
}

fn to_toml(value: Value) -> Result<Toml, &'static str> {
    Ok(match value {
        Value::String(s) => Toml::String(s),
        Value::Number(n) => {
            if let Some(integer) = n.as_i64() {
                Toml::Integer(integer)
            } else if n.to_string().contains(['.', 'e', 'E']) {
                Toml::Float(
                    n.as_f64()
                        .ok_or("TOML float is outside the finite f64 range")?,
                )
            } else {
                return Err("TOML integer is outside the signed 64-bit range");
            }
        }
        Value::Bool(b) => Toml::Boolean(b),
        Value::Null => return Err("TOML does not represent null"),
        Value::Array(items) => {
            Toml::Array(items.into_iter().map(to_toml).collect::<Result<_, _>>()?)
        }
        Value::Object(table) => {
            let mut entries = table
                .into_iter()
                .map(|(key, value)| to_toml(value).map(|value| (key, value)))
                .collect::<Result<Vec<_>, _>>()?;
            entries.sort_unstable_by(|a, b| a.0.cmp(&b.0));
            Toml::Table(Table::from_entries(entries))
        }
    })
}

// teptris 0.3.35 exposes the parsed kind but discards source spelling. Quote
// candidate lexemes in a second parse and pair them by table key/array index
// with native datetime nodes from the first (authoritative) parse.
fn quote_datetimes(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut output = String::new();
    let (mut start, mut i) = (0, 0);
    while i < bytes.len() {
        match bytes[i] {
            b'#' => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            quote @ (b'\'' | b'"') => i = quoted_end(bytes, i, quote),
            b'0'..=b'9'
                if i == 0 || matches!(bytes[i - 1], b'=' | b'[' | b',' | b' ' | b'\t' | b'\n') =>
            {
                if let Some(end) = datetime_end(bytes, i) {
                    output.push_str(&input[start..i]);
                    output.push('"');
                    output.push_str(&input[i..end]);
                    output.push('"');
                    i = end;
                    start = end;
                } else {
                    i += 1;
                }
            }
            _ => i += 1,
        }
    }
    output.push_str(&input[start..]);
    output
}

fn quoted_end(bytes: &[u8], start: usize, quote: u8) -> usize {
    let multiline = bytes.get(start..start + 3) == Some(&[quote; 3]);
    let mut i = start + if multiline { 3 } else { 1 };
    while i < bytes.len() {
        if quote == b'"' && bytes[i] == b'\\' {
            i += 2;
        } else if bytes[i] == quote {
            let count = bytes[i..].iter().take_while(|&&b| b == quote).count();
            if !multiline {
                return i + 1;
            }
            if count >= 3 {
                return i + count;
            }
            i += count;
        } else {
            i += 1;
        }
    }
    bytes.len()
}

fn datetime_end(bytes: &[u8], start: usize) -> Option<usize> {
    fn matches_shape(bytes: &[u8], start: usize, shape: &[u8]) -> bool {
        bytes.get(start..start + shape.len()).is_some_and(|text| {
            text.iter().zip(shape).all(|(&byte, &shape)| {
                if shape == b'0' {
                    byte.is_ascii_digit()
                } else {
                    byte == shape
                }
            })
        })
    }
    let mut end = start;
    let date = matches_shape(bytes, start, b"0000-00-00");
    if date {
        end += 10;
        if matches!(bytes.get(end), Some(b'T' | b't' | b' '))
            && matches_shape(bytes, end + 1, b"00:00")
        {
            end += 1;
        }
    }
    if matches_shape(bytes, end, b"00:00") {
        end += if matches_shape(bytes, end, b"00:00:00") {
            8
        } else {
            5
        };
        if bytes.get(end) == Some(&b'.') {
            end += 1;
            while bytes.get(end).is_some_and(u8::is_ascii_digit) {
                end += 1;
            }
        }
        match bytes.get(end) {
            Some(b'Z' | b'z') => end += 1,
            Some(b'+' | b'-') if matches_shape(bytes, end + 1, b"00:00") => end += 6,
            _ => {}
        }
    }
    (end > start
        && matches!(
            bytes.get(end),
            None | Some(b' ' | b'\t' | b'\r' | b'\n' | b',' | b']' | b'}' | b'#' | b'=')
        ))
    .then_some(end)
}

fn native_datetime(value: &Value) -> Option<(&str, &str)> {
    match value.as_array()?.as_slice() {
        [Value::Null, Value::String(kind), Value::String(raw)] => Some((kind, raw)),
        _ => None,
    }
}

fn datetime_kind(value: &Value) -> Option<&str> {
    native_datetime(value)
        .map(|(kind, _)| kind)
        .or_else(|| match value {
            Value::Array(values) => values.iter().find_map(datetime_kind),
            Value::Object(values) => values.values().find_map(datetime_kind),
            _ => None,
        })
}

#[doc(hidden)]
pub fn reject_datetime(
    value: &Value,
    id: &str,
    field: &str,
    declared: &str,
    nested: bool,
) -> ContractResult<()> {
    let kind = if nested {
        datetime_kind(value)
    } else {
        native_datetime(value).map(|(kind, _)| kind)
    };
    match kind {
        Some(kind) => Err(datetime_error(
            id,
            field,
            format!("{kind} does not match {declared}"),
        )),
        None => Ok(()),
    }
}

fn datetime_error(id: &str, field: &str, detail: impl std::fmt::Display) -> Box<ContractError> {
    let mut error = invalid(id, "/input", detail);
    error.attribute = Some(field.into());
    error
}

#[doc(hidden)]
pub fn bind_datetime<T: serde::Serialize, E: std::fmt::Display>(
    value: &mut Value,
    id: &str,
    field: &str,
    declared: &str,
    expected: &str,
    parse: impl FnOnce(&str) -> Result<Option<T>, E>,
) -> ContractResult<()> {
    if let Some((kind, raw)) = native_datetime(value) {
        if kind != expected {
            return Err(datetime_error(
                id,
                field,
                format!("{kind} does not match {declared}"),
            ));
        }
        *value = serde_json::to_value(parse(raw).map_err(|e| datetime_error(id, field, e))?)
            .map_err(|e| datetime_error(id, field, e))?;
    } else {
        reject_datetime(value, id, field, declared, true)?;
    }
    Ok(())
}

#[doc(hidden)]
pub fn require_datetime_binding(
    value: &Value,
    id: &str,
    field: &str,
    declared: &str,
    expected: &str,
) -> ContractResult<()> {
    if native_datetime(value).is_some_and(|(kind, _)| kind == expected) {
        let mut error = datetime_error(id, field, "builtin requires an explicit lexical codec");
        error.reason = ErrorReason::UnsupportedType;
        return Err(error);
    }
    reject_datetime(value, id, field, declared, true)
}

/// Keyed collections project only mapped paths into the generated child.
#[doc(hidden)]
pub fn reject_unmapped_datetime(
    value: &Value,
    mapped: &[&[&str]],
    id: &str,
    field: &str,
) -> ContractResult<()> {
    if mapped.iter().any(|path| path.is_empty()) {
        return Ok(());
    }
    if let Some(table) = value.as_object() {
        for (key, value) in table {
            let child_paths: Vec<_> = mapped
                .iter()
                .filter(|path| path.first() == Some(&key.as_str()))
                .map(|path| &path[1..])
                .collect();
            reject_unmapped_datetime(value, &child_paths, id, key)?;
        }
        Ok(())
    } else {
        reject_datetime(value, id, field, "untyped", true)
    }
}
