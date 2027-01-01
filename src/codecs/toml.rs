//! TOML value conversion used by generated static models.
use crate::contracts::*;
use crate::values::facets::ruby_bigdecimal_lexeme;
use serde_json::Value;
use std::io::Write;
use teptris::{DatetimeKind, EmitOptions, Table, Value as Toml, Writer, WriterError};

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
    let bytes = dump_to(input, id, Vec::new())?;
    String::from_utf8(bytes).map_err(|e| invalid(id, "/output", e))
}

/// Emit the Ruby `toml_rb` TOML representation of the JSON wire document into
/// `sink`, streaming through the teptris `Writer` with the
/// `EmitOptions::toml_rb()` preset. Bytes are identical to [`dump`].
///
/// Documents whose Ruby output needs no implicit-parent table removal stream
/// straight to the sink; documents with implicit parents, keys over the
/// writer's 255-byte op-grammar cap, or mixed table-first arrays buffer
/// through the engine serializer for the text pass and then write once.
#[doc(hidden)]
pub fn dump_to<W: Write>(input: &str, id: &str, sink: W) -> ContractResult<W> {
    let value = serde_json::from_str(input).map_err(|e| invalid(id, "/output", e))?;
    let Toml::Table(table) = to_toml(value).map_err(|e| invalid(id, "/output", e))? else {
        return Err(invalid(id, "/output", "TOML root must be a table"));
    };
    dump_table_to(&table, id, sink)
}

fn dump_table_to<W: Write>(table: &Table, id: &str, mut sink: W) -> ContractResult<W> {
    let options = EmitOptions::toml_rb();
    if table_needs_builder(table) {
        let text = teptris::dump_with(&Toml::Table(table.clone()), &options)
            .map_err(|e| invalid(id, "/output", e))?;
        let text = strip_implicit_parent_tables(&text);
        sink.write_all(text.as_bytes())
            .map_err(|e| invalid(id, "/output", e))?;
        sink.flush().map_err(|e| invalid(id, "/output", e))?;
        return Ok(sink);
    }
    if table_has_implicit_parent(table) {
        let mut buffer = Vec::new();
        stream_table(table, &mut buffer, &options).map_err(|e| writer_error(id, e))?;
        let text = String::from_utf8(buffer).map_err(|e| invalid(id, "/output", e))?;
        let text = strip_implicit_parent_tables(&text);
        sink.write_all(text.as_bytes())
            .map_err(|e| invalid(id, "/output", e))?;
        sink.flush().map_err(|e| invalid(id, "/output", e))?;
        return Ok(sink);
    }
    stream_table(table, sink, &options).map_err(|e| writer_error(id, e))
}

fn stream_table<W: Write>(table: &Table, sink: W, options: &EmitOptions) -> Result<W, WriterError> {
    let mut writer = Writer::with_options(sink, options).map_err(WriterError::Engine)?;
    writer.write_table(table)?;
    writer.finish()
}

fn writer_error(id: &str, error: WriterError) -> Box<ContractError> {
    invalid(id, "/output", error)
}

/// The engine writer's op grammar caps each key at 255 bytes and refuses a
/// table-first array containing non-table elements; `dump_with` routes those
/// shapes to the DOM builder, so the streaming path buffers them too.
fn table_needs_builder(table: &Table) -> bool {
    table
        .iter()
        .any(|(key, value)| key.len() > 255 || value_needs_builder(value))
}

fn value_needs_builder(value: &Toml) -> bool {
    match value {
        Toml::Table(table) => table_needs_builder(table),
        Toml::Array(items) => {
            let table_first = matches!(items.first(), Some(Toml::Table(_)));
            (table_first && !items.iter().all(|item| matches!(item, Toml::Table(_))))
                || items.iter().any(value_needs_builder)
        }
        _ => false,
    }
}

/// Ruby's `toml_rb` omits a table's header when it has only nested tables or
/// arrays of tables (and is not empty); the teptris writer emits every
/// table's header, so the text pass drops the implicit ones.
fn table_has_implicit_parent(table: &Table) -> bool {
    table.iter().any(|(_, value)| match value {
        Toml::Table(child) => child_is_implicit_parent(child) || table_has_implicit_parent(child),
        Toml::Array(items) if is_table_array(items) => items.iter().any(|item| match item {
            Toml::Table(element) => table_has_implicit_parent(element),
            _ => false,
        }),
        _ => false,
    })
}

fn is_table_array(items: &[Toml]) -> bool {
    !items.is_empty() && items.iter().all(|item| matches!(item, Toml::Table(_)))
}

fn child_is_implicit_parent(table: &Table) -> bool {
    !table.is_empty()
        && !table.iter().any(|(_, value)| match value {
            Toml::Table(_) => false,
            Toml::Array(items) if is_table_array(items) => false,
            _ => true,
        })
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
        Toml::RawNumber(lexeme) => Value::Number(
            serde_json::from_str::<serde_json::Number>(&lexeme)
                .map_err(|_| "raw TOML number lexeme is not a JSON number")?,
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
            let lexeme = n.to_string();
            if let Some(integer) = n.as_i64() {
                Toml::Integer(integer)
            } else if let Some(bigdecimal) = ruby_bigdecimal_lexeme(&lexeme) {
                // Ruby toml_rb emits a finite BigDecimal#inspect lexeme
                // (0.15e1) verbatim; keep its exact digits and scale.
                Toml::RawNumber(bigdecimal)
            } else if lexeme.contains(['.', 'e', 'E']) {
                Toml::Float(
                    n.as_f64()
                        .ok_or("TOML float is outside the finite f64 range")?,
                )
            } else {
                // Exact arbitrary-precision integers stay verbatim; the
                // engine validates the lexeme as a TOML 1.0 number.
                Toml::RawNumber(lexeme)
            }
        }
        Value::Bool(b) => Toml::Boolean(b),
        Value::Null => return Err("TOML does not represent null"),
        Value::Array(items) => {
            Toml::Array(items.into_iter().map(to_toml).collect::<Result<_, _>>()?)
        }
        Value::Object(table) => {
            // Ruby toml_rb emits a table's simple pairs first, then its nested
            // tables, then its arrays of tables, each group sorted by key. The
            // engine writer keeps table insertion order in its scalar and
            // section passes, so group the entries the same way.
            let mut simple = Vec::new();
            let mut tables = Vec::new();
            let mut table_arrays = Vec::new();
            for (key, value) in table {
                let converted = to_toml(value)?;
                match &converted {
                    Toml::Table(_) => tables.push((key, converted)),
                    Toml::Array(items) if is_table_array(items) => {
                        table_arrays.push((key, converted))
                    }
                    _ => simple.push((key, converted)),
                }
            }
            let by_key = |a: &(String, Toml), b: &(String, Toml)| a.0.cmp(&b.0);
            simple.sort_unstable_by(by_key);
            tables.sort_unstable_by(by_key);
            table_arrays.sort_unstable_by(by_key);
            let mut entries = simple;
            entries.extend(tables);
            entries.extend(table_arrays);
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
