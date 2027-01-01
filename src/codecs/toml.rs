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
    Ok(strip_implicit_parent_tables(&ruby_toml_quotes(&text)))
}

/// Ruby's TOML emitter writes ordinary string literals with basic double
/// quotes; teptris prefers literal single quotes when it can, and emits
/// implicit parent tables for nested tables that Ruby omits.
fn ruby_toml_quotes(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::new();
    let mut i = 0usize;
    while i < chars.len() {
        match chars[i] {
            '"' => {
                if chars.get(i..i + 3).is_some_and(|s| s == ['"', '"', '"']) {
                    let (content, end) = toml_multiline_basic(&chars, i);
                    out.push('"');
                    for c in content.chars() {
                        toml_escape_basic(&mut out, c);
                    }
                    out.push('"');
                    i = end;
                } else {
                    let start = i;
                    i += 1;
                    while i < chars.len() {
                        if chars[i] == '\\' {
                            i += 2;
                        } else if chars[i] == '"' {
                            i += 1;
                            break;
                        } else {
                            i += 1;
                        }
                    }
                    out.extend(chars[start..i.min(chars.len())].iter());
                }
            }
            '\'' => {
                if chars.get(i..i + 3).is_some_and(|s| s == ['\'', '\'', '\'']) {
                    let mut j = i + 3;
                    if chars.get(j) == Some(&'\n') {
                        j += 1;
                    }
                    let start = j;
                    while j < chars.len() {
                        if chars.get(j..j + 3).is_some_and(|s| s == ['\'', '\'', '\'']) {
                            break;
                        }
                        j += 1;
                    }
                    let end = if j < chars.len() { j + 3 } else { j };
                    out.push('"');
                    for c in &chars[start..j] {
                        toml_escape_basic(&mut out, *c);
                    }
                    out.push('"');
                    i = end;
                } else {
                    let start = i;
                    let mut j = i + 1;
                    while j < chars.len() && chars[j] != '\'' {
                        j += 1;
                    }
                    if j < chars.len() {
                        out.push('"');
                        for c in &chars[start + 1..j] {
                            toml_escape_basic(&mut out, *c);
                        }
                        out.push('"');
                        i = j + 1;
                    } else {
                        out.extend(chars[start..].iter());
                        i = chars.len();
                    }
                }
            }
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    out
}

fn toml_escape_basic(out: &mut String, c: char) {
    match c {
        '"' => out.push_str("\\\""),
        '\\' => out.push_str("\\\\"),
        '\n' => out.push_str("\\n"),
        '\r' => out.push_str("\\r"),
        '\t' => out.push_str("\\t"),
        '\u{8}' => out.push_str("\\b"),
        '\u{c}' => out.push_str("\\f"),
        c if (c as u32) < 0x20 || c as u32 == 0x7f => out.push_str(&format!("\\u{:04X}", c as u32)),
        c => out.push(c),
    }
}

/// Decodes a triple-quoted basic string starting at `start` (which points at
/// the opening `"""`) into its semantic text, returning it with the index
/// after the closing delimiter.
fn toml_multiline_basic(chars: &[char], start: usize) -> (String, usize) {
    let mut i = start + 3;
    if chars.get(i) == Some(&'\n') {
        i += 1;
    }
    let mut out = String::new();
    while i < chars.len() {
        if chars.get(i..i + 3).is_some_and(|s| s == ['"', '"', '"']) {
            return (out, i + 3);
        }
        if chars[i] == '\\' && i + 1 < chars.len() {
            let escaped = chars[i + 1];
            match escaped {
                'b' => out.push('\u{8}'),
                't' => out.push('\t'),
                'n' => out.push('\n'),
                'f' => out.push('\u{c}'),
                'r' => out.push('\r'),
                '"' => out.push('"'),
                '\\' => out.push('\\'),
                'u' if i + 6 <= chars.len() => {
                    let hex: String = chars[i + 2..i + 6].iter().collect();
                    if let Ok(code) = u32::from_str_radix(&hex, 16) {
                        if let Some(c) = char::from_u32(code) {
                            out.push(c);
                            i += 6;
                            continue;
                        }
                    }
                    out.push('u');
                }
                '\n' | ' ' | '\t' | '\r' => {
                    while i + 1 < chars.len() && matches!(chars[i + 1], '\n' | ' ' | '\t' | '\r') {
                        i += 1;
                    }
                }
                other => out.push(other),
            }
            i += 2;
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    (out, chars.len())
}

/// Ruby's toml_rb omits implicit parent table headers (`[a]` before
/// `[a.b]`) when the parent has no direct keys; teptris emits them.
fn strip_implicit_parent_tables(text: &str) -> String {
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let header = |line: &str| -> Option<(String, bool)> {
        let trimmed = line.trim();
        if trimmed.starts_with("[[") && trimmed.ends_with("]]") {
            Some((trimmed[2..trimmed.len() - 2].trim().to_owned(), true))
        } else if trimmed.starts_with('[') && trimmed.ends_with(']') {
            Some((trimmed[1..trimmed.len() - 1].trim().to_owned(), false))
        } else {
            None
        }
    };
    let headers: Vec<(usize, String, bool)> = lines
        .iter()
        .enumerate()
        .filter_map(|(index, line)| header(line).map(|(name, array)| (index, name, array)))
        .collect();
    let mut drop = vec![false; lines.len()];
    for (position, (line_index, name, array)) in headers.iter().enumerate() {
        if *array {
            continue;
        }
        let body_end = headers
            .get(position + 1)
            .map(|(index, _, _)| *index)
            .unwrap_or(lines.len());
        let body_has_content = lines[line_index + 1..body_end].iter().any(|line| {
            let trimmed = line.trim();
            !trimmed.is_empty() && !trimmed.starts_with('#')
        });
        if body_has_content {
            continue;
        }
        let prefix = format!("{name}.");
        let has_child = headers[position + 1..]
            .iter()
            .any(|(_, other, _)| other.starts_with(&prefix));
        if has_child {
            drop[*line_index] = true;
        }
    }
    lines
        .iter()
        .enumerate()
        .filter(|(index, _)| !drop[*index])
        .map(|(_, line)| *line)
        .collect()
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
        Toml::Float(n) => Value::Number(serde_json::Number::from_f64(n).ok_or(
            "refused clause type.float.non-finite: non-finite TOML float has no portable wire form",
        )?),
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
                return Err("refused clause type.integer.toml-bignum: TOML integer is outside the signed 64-bit range");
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
