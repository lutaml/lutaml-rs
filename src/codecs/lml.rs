//! Generated LML instance codecs over the shared key/value runtime.
use super::RustJsonEmitter;
use crate::contracts::*;
use std::{collections::BTreeMap, fmt::Write};

/// Generates `lml_codecs.rs`: `read_<Model>_lml` and `write_<Model>_lml` for
/// every model using Ruby's default LML instance mapping.
pub fn generate(bundle: &Bundle, bindings: &TypeBindings) -> ContractResult<SourceMap> {
    let mut projected = bundle.clone();
    for model in projected.models.values_mut() {
        let rules = model
            .attributes
            .iter()
            .map(|a| KeyRule {
                key: vec![a.name.clone()],
                to: a.name.clone(),
                render: Some(RenderPolicy {
                    nil: RenderAction::Omit,
                    empty: RenderAction::Boolean(true),
                    default: RenderAction::Boolean(false),
                }),
                ..Default::default()
            })
            .collect();
        model.mappings.json = Some(KeyMapping {
            rules,
            ..Default::default()
        });
    }
    let mut sources = RustJsonEmitter.generate_lml_codecs(&projected, bindings)?;
    let shared = sources
        .remove("json_codecs.rs")
        .expect("JSON key codec source")
        .replacen(
            "const RUBY_JSON_TEXT: bool = true;",
            "const RUBY_JSON_TEXT: bool = false;",
            1,
        );
    debug_assert!(shared.contains("const RUBY_JSON_TEXT: bool = false;"));
    let names = crate::generator::model_names(&projected)?;
    finish(&projected, &names, shared).map_err(lml_error)
}

fn lml_error(mut error: Box<ContractError>) -> Box<ContractError> {
    error.format = Some("lml".into());
    if let Some(path) = error.location.strip_suffix("/mappings/json") {
        error.location = format!("{path}/mappings/lml");
    }
    error
}

fn finish(
    bundle: &Bundle,
    names: &BTreeMap<String, String>,
    shared: String,
) -> ContractResult<SourceMap> {
    let mut out = format!(
        "// Generated model-specific LML instance codecs.\n#[allow(unused_imports)]\nuse super::{{contracts, models, values}};\n#[allow(dead_code)]\nmod mapping {{\n{shared}\n"
    );
    out.push_str(RUNTIME);
    let sort = crate::generator::has_collection_sort(bundle);
    let sort_read = if sort {
        "model.__lml_sort_collections();"
    } else {
        ""
    };
    let sort_write = if sort {
        "let mut sorted = model.clone(); sorted.__lml_sort_collections(); let model = &sorted;"
    } else {
        ""
    };
    for (id, name) in names {
        let id_q = format!("{id:?}");
        let model = &bundle.models[id];
        let exact: Vec<(&str, bool)> = model
            .attributes
            .iter()
            .filter_map(|a| match &a.value_type {
                TypeRef::Builtin {
                    name: BuiltinType::Decimal | BuiltinType::Rational,
                } => Some((
                    a.name.as_str(),
                    matches!(a.collection, Collection::Bounded { .. }),
                )),
                _ => None,
            })
            .collect();
        let time_fields: Vec<(&str, u8)> = model
            .attributes
            .iter()
            .filter_map(|a| match &a.value_type {
                TypeRef::Builtin {
                    name: BuiltinType::Time,
                } => Some((a.name.as_str(), 1u8)),
                TypeRef::Builtin {
                    name: BuiltinType::TimeWithoutDate,
                } => Some((a.name.as_str(), 2u8)),
                TypeRef::Builtin {
                    name:
                        BuiltinType::DateWithTimezone
                        | BuiltinType::DateTime
                        | BuiltinType::DateTimeWithTimezone,
                } => Some((a.name.as_str(), 3u8)),
                _ => None,
            })
            .collect();
        let mut normalize = String::new();
        if exact.is_empty() {
            normalize.push_str("value");
        } else {
            normalize.push_str("{\n  if let Value::Object(map) = &mut value {\n");
            for (field, collection) in exact {
                let key = format!("{field:?}");
                if collection {
                    writeln!(
                        normalize,
                        "    if let Some(Value::Array(items)) = map.get_mut({key}) {{ for item in items {{ lml_number_text(item); }} }}"
                    )
                    .unwrap();
                } else {
                    writeln!(
                        normalize,
                        "    if let Some(item) = map.get_mut({key}) {{ lml_number_text(item); }}"
                    )
                    .unwrap();
                }
            }
            normalize.push_str("  }\n  value\n}");
        }
        let mut lml_time_projection = String::new();
        if !time_fields.is_empty() {
            lml_time_projection.push_str("if let Some(map) = wire.as_object_mut() {\n");
            for (field, kind) in &time_fields {
                let key = format!("{field:?}");
                let helper = match kind {
                    1 => "ruby_time_lml_text",
                    2 => "ruby_time_without_date_lml_text",
                    _ => "ruby_second_resolution_datetime_text",
                };
                writeln!(
                    lml_time_projection,
                    "        if let Some(Value::String(text)) = map.get_mut({key}) {{ if let Some(projected) = lutaml_rs::values::lexical::{helper}(text) {{ *text = projected; }} }}"
                )
                .unwrap();
            }
            lml_time_projection.push_str("    }");
        }
        writeln!(
            out,
            r#"
#[allow(non_snake_case)]
fn lml_normalize_{name}(mut value: Value) -> Value {{
    {normalize}
}}
#[allow(non_snake_case)]
pub fn read_{name}_lml(input: &str) -> ContractResult<{name}> {{
    let wire = lml_parse_instance(input, {id_q})?;
    let wire = lml_normalize_{name}(wire);
    let data = decode_{name}(wire, true).map_err(lml_error)?;
    let mut model: {name} = serde_json::from_value(data).map_err(|e| lml_failure({id_q}, "/input", e))?;
    {sort_read}model.validate_shape().map_err(|e| lml_error(failure(ErrorReason::InvalidDocument, e.model_id, e.attribute, "/input", e.reason)))?;
    Ok(model)
}}
#[allow(non_snake_case)]
pub fn write_{name}_lml(model: &{name}) -> ContractResult<String> {{
    {sort_write}model.validate_shape().map_err(|e| lml_error(failure(ErrorReason::InvalidDocument, e.model_id, e.attribute, "/output", e.reason)))?;
    let data = serde_json::to_value(model).map_err(|e| lml_failure({id_q}, "/output", e))?;
    let mut wire = encode_{name}(data, true).map_err(lml_error)?;
    {lml_time_projection}
    let object = wire.as_object().ok_or_else(|| lml_failure({id_q}, "/output", "expected an object"))?;
    let body = lml_body(object, 1);
    Ok(format!("instance Data {{{{\n{{body}}\n}}}}"))
}}
"#
        )
        .unwrap();
    }
    out.push_str("}\n");
    for name in names.values() {
        writeln!(
            out,
            "pub use mapping::{{read_{name}_lml, write_{name}_lml}};"
        )
        .unwrap();
    }
    Ok(BTreeMap::from([("lml_codecs.rs".into(), out)]))
}

const RUNTIME: &str = r#"
fn lml_error(mut error: Box<ContractError>) -> Box<ContractError> {
    error.format = Some("lml".into());
    error
}
fn lml_failure(id: &str, path: &str, detail: impl ToString) -> Box<ContractError> {
    lml_error(failure(ErrorReason::InvalidDocument, id, "", path, detail))
}
fn lml_number_text(value: &mut Value) {
    if let Value::Number(number) = value {
        *value = Value::String(number.to_string());
    }
}

struct LmlRead<'a> {
    input: &'a str,
    pos: usize,
}
impl<'a> LmlRead<'a> {
    fn new(input: &'a str) -> Self {
        Self { input, pos: 0 }
    }
    fn rest(&self) -> &'a str {
        &self.input[self.pos..]
    }
    fn peek(&self) -> Option<char> {
        self.rest().chars().next()
    }
    fn bump(&mut self) -> Option<char> {
        let ch = self.peek()?;
        self.pos += ch.len_utf8();
        Some(ch)
    }
    fn skip_space(&mut self) {
        loop {
            while self.peek().is_some_and(char::is_whitespace) {
                self.bump();
            }
            if self.rest().starts_with("**") || self.rest().starts_with('#') {
                while let Some(ch) = self.bump() {
                    if ch == '\n' {
                        break;
                    }
                }
                continue;
            }
            break;
        }
    }
    fn starts_with_keyword(&self, keyword: &str) -> bool {
        let rest = self.rest();
        if !rest.starts_with(keyword) {
            return false;
        }
        rest[keyword.len()..]
            .chars()
            .next()
            .is_none_or(|ch| !(ch.is_ascii_alphanumeric() || ch == '_'))
    }
    fn skip_keyword(&mut self, keyword: &str) -> Result<(), String> {
        if !self.starts_with_keyword(keyword) {
            return Err(format!("expected {keyword}"));
        }
        self.pos += keyword.len();
        Ok(())
    }
    fn expect(&mut self, expected: char) -> Result<(), String> {
        self.skip_space();
        match self.bump() {
            Some(ch) if ch == expected => Ok(()),
            Some(ch) => Err(format!("expected {expected}, found {ch}")),
            None => Err(format!("expected {expected}, found end of input")),
        }
    }
    fn read_quoted(&mut self) -> Result<String, String> {
        let quote = self.bump().ok_or("expected a quoted string")?;
        let mut out = String::new();
        loop {
            let Some(ch) = self.bump() else {
                return Err("unterminated string".into());
            };
            if ch == quote {
                return Ok(out);
            }
            if ch == '\\' {
                let escaped = self.bump().ok_or("unterminated escape")?;
                match escaped {
                    'n' => out.push('\n'),
                    'r' => out.push('\r'),
                    't' => out.push('\t'),
                    other => out.push(other),
                }
            } else {
                out.push(ch);
            }
        }
    }
    fn read_token(&mut self) -> Result<String, String> {
        let start = self.pos;
        while let Some(ch) = self.peek() {
            if ch.is_whitespace() || matches!(ch, '{' | '}' | '[' | ']' | ',' | '=' | '"' | '\'') {
                break;
            }
            self.bump();
        }
        if self.pos == start {
            return Err("expected a value".into());
        }
        Ok(self.input[start..self.pos].to_owned())
    }
    fn read_key(&mut self) -> Result<String, String> {
        self.skip_space();
        match self.peek() {
            Some('"' | '\'') => self.read_quoted(),
            Some(_) => self.read_token(),
            None => Err("expected an attribute name".into()),
        }
    }
    fn skip_instance_header(&mut self) -> Result<(), String> {
        loop {
            self.skip_space();
            match self.peek() {
                Some('{') => return Ok(()),
                Some('"' | '\'') => {
                    self.read_quoted()?;
                }
                Some(_) => {
                    self.read_token()?;
                }
                None => return Err("expected '{' in instance header".into()),
            }
        }
    }
    fn parse_assignments(&mut self, end: char) -> Result<Value, String> {
        let mut map = Map::new();
        loop {
            self.skip_space();
            match self.peek() {
                Some(ch) if ch == end => {
                    self.bump();
                    break;
                }
                Some(',') => {
                    self.bump();
                    continue;
                }
                None => return Err(format!("expected '{end}'")),
                Some(_) => {}
            }
            let key = self.read_key()?;
            self.expect('=')?;
            self.skip_space();
            let value = self.parse_value()?;
            map.insert(key, value);
        }
        Ok(Value::Object(map))
    }
    fn parse_nested_instance(&mut self) -> Result<Value, String> {
        self.skip_instance_header()?;
        self.expect('{')?;
        self.parse_assignments('}')
    }
    fn parse_array(&mut self) -> Result<Value, String> {
        let mut items = Vec::new();
        loop {
            self.skip_space();
            match self.peek() {
                Some(']') => {
                    self.bump();
                    break;
                }
                Some(',') => {
                    self.bump();
                    continue;
                }
                None => return Err("expected ']'".into()),
                Some(_) => {}
            }
            let start = self.pos;
            items.push(self.parse_value()?);
            if self.pos == start {
                return Err("expected an array item".into());
            }
        }
        Ok(Value::Array(items))
    }
    fn parse_value(&mut self) -> Result<Value, String> {
        self.skip_space();
        match self.peek() {
            Some('[') => {
                self.bump();
                self.parse_array()
            }
            Some('{') => {
                self.bump();
                self.parse_assignments('}')
            }
            Some('"' | '\'') => self.read_quoted().map(Value::String),
            None => Err("expected a value".into()),
            Some(_) => {
                if self.starts_with_keyword("instance") {
                    self.skip_keyword("instance")?;
                    return self.parse_nested_instance();
                }
                let token = self.read_token()?;
                match token.as_str() {
                    "null" => Ok(Value::Null),
                    "true" => Ok(Value::Bool(true)),
                    "false" => Ok(Value::Bool(false)),
                    _ => {
                        let numeric = token
                            .strip_prefix('+')
                            .map_or_else(|| token.clone(), str::to_owned);
                        let looks_number = numeric
                            .bytes()
                            .next()
                            .is_some_and(|b| b.is_ascii_digit() || b == b'-')
                            && numeric
                                .chars()
                                .all(|ch| ch.is_ascii_digit() || matches!(ch, '-' | '+' | '.' | 'e' | 'E'));
                        if looks_number {
                            if let Ok(value) = serde_json::from_str::<Value>(&numeric) {
                                return Ok(value);
                            }
                        }
                        if let Some(path) = token.strip_prefix("ref:(") {
                            if let Some(path) = path.strip_suffix(')') {
                                return Ok(serde_json::json!({"reference": path}));
                            }
                        }
                        Ok(Value::String(token))
                    }
                }
            }
        }
    }
}
fn lml_parse_instance(input: &str, id: &str) -> ContractResult<Value> {
    let mut read = LmlRead::new(input);
    read.skip_space();
    if read.starts_with_keyword("instance") {
        read.skip_keyword("instance")
            .map_err(|e| lml_failure(id, "/input", e))?;
    }
    read.skip_instance_header()
        .map_err(|e| lml_failure(id, "/input", e))?;
    read.expect('{')
        .map_err(|e| lml_failure(id, "/input", e))?;
    let value = read
        .parse_assignments('}')
        .map_err(|e| lml_failure(id, "/input", e))?;
    read.skip_space();
    if !read.rest().is_empty() {
        return Err(lml_failure(id, "/input", "unexpected trailing input"));
    }
    Ok(value)
}

fn lml_bare_word(text: &str) -> bool {
    !text.is_empty()
        && text
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
}
fn lml_quote_always(text: &str) -> String {
    format!(
        "\"{}\"",
        text.replace('\\', "\\\\").replace('"', "\\\"")
    )
}
fn lml_quote_scalar(text: &str) -> String {
    if lml_bare_word(text) {
        text.to_owned()
    } else {
        lml_quote_always(text)
    }
}
fn lml_number_scalar(text: &str, is_float: bool) -> String {
    if !is_float {
        return text.to_owned();
    }
    // Ruby's LML formatter expands Float#to_s exponent forms into plain
    // decimals, but a BigDecimal#to_s spelling (always `0.<digits>e<point>`)
    // is emitted verbatim because BigDecimal is Numeric and not Float.
    // serde_json's arbitrary-precision scanner normalises an unsigned exponent
    // to `e+N`; BigDecimal#to_s writes `eN` without the plus sign.
    let unsigned = text.strip_prefix('-').unwrap_or(text);
    if unsigned.starts_with("0.") {
        if let Some((mantissa, exponent)) = text.split_once(['e', 'E']) {
            return format!("{mantissa}e{}", exponent.strip_prefix('+').unwrap_or(exponent));
        }
    }
    let Some((mantissa, exponent)) = text.split_once(['e', 'E']) else {
        return text.to_owned();
    };
    let Ok(exponent) = exponent.parse::<i32>() else {
        return text.to_owned();
    };
    let (sign, mantissa) = match mantissa.strip_prefix('-') {
        Some(rest) => ("-", rest),
        None => ("", mantissa),
    };
    let (integer, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let digits = format!("{integer}{fraction}");
    let point = integer.len() as i32 + exponent;
    let plain = if point <= 0 {
        format!("0.{}{}", "0".repeat((-point) as usize), digits)
    } else if point as usize >= digits.len() {
        format!(
            "{}{}.0",
            digits,
            "0".repeat(point as usize - digits.len())
        )
    } else {
        let split = point as usize;
        format!("{}.{}", &digits[..split], &digits[split..])
    };
    format!("{sign}{plain}")
}
fn lml_number_is_float(number: &serde_json::Number) -> bool {
    let text = number.to_string();
    number.is_f64() || text.contains(['.', 'e', 'E'])
}
fn lml_quote_value(value: &Value) -> String {
    match value {
        Value::Null => "\"\"".into(),
        Value::Bool(flag) => flag.to_string(),
        Value::Number(number) => {
            let text = number.to_string();
            lml_number_scalar(&text, lml_number_is_float(number))
        }
        Value::String(text) => {
            if lml_bare_word(text)
                && !matches!(text.as_str(), "true" | "false" | "null")
                && !text.starts_with(|ch: char| ch.is_ascii_digit())
            {
                text.clone()
            } else {
                lml_quote_always(text)
            }
        }
        other => lml_quote_always(&other.to_string()),
    }
}
fn lml_list_item_scalar(value: &Value) -> String {
    match value {
        Value::Number(number) => {
            let text = number.to_string();
            lml_number_scalar(&text, lml_number_is_float(number))
        }
        Value::Bool(flag) => flag.to_string(),
        Value::String(text) => lml_quote_always(text),
        other => lml_quote_always(&other.to_string()),
    }
}
fn lml_body(object: &Map<String, Value>, indent: usize) -> String {
    let prefix = "  ".repeat(indent);
    object
        .iter()
        .filter(|(key, _)| key.as_str() != "__type__")
        .map(|(key, value)| lml_format_value(&prefix, key, value, indent))
        .collect::<Vec<_>>()
        .join("\n")
}
fn lml_format_value(prefix: &str, key: &str, value: &Value, indent: usize) -> String {
    let key = lml_quote_scalar(key);
    match value {
        Value::Array(items) => {
            let elements = items
                .iter()
                .map(|item| match item {
                    Value::Object(map) => lml_nested_instance(map, indent + 1),
                    _ => format!("  {}", lml_list_item_scalar(item)),
                })
                .collect::<Vec<_>>()
                .join(",\n");
            format!("{prefix}{key} = [\n{elements}\n{prefix}]")
        }
        Value::Object(map) => lml_nested_field(prefix, &key, map, indent),
        _ => format!("{prefix}{key} = {}", lml_quote_value(value)),
    }
}
fn lml_nested_field(prefix: &str, key: &str, map: &Map<String, Value>, indent: usize) -> String {
    let type_name = map
        .get("__type__")
        .and_then(Value::as_str)
        .unwrap_or("");
    let inner = lml_body(map, indent + 1);
    let type_clause = if type_name.is_empty() {
        String::new()
    } else {
        format!(" {type_name}")
    };
    format!("{prefix}{key} = instance{type_clause} {{\n{inner}\n{prefix}}}")
}
fn lml_nested_instance(map: &Map<String, Value>, indent: usize) -> String {
    let prefix = "  ".repeat(indent);
    let type_name = map
        .get("__type__")
        .and_then(Value::as_str)
        .unwrap_or("");
    let inner = lml_body(map, indent + 1);
    let type_clause = if type_name.is_empty() {
        String::new()
    } else {
        format!(" {type_name}")
    };
    format!("{prefix}instance{type_clause} {{\n{inner}\n{prefix}}}")
}
"#;
