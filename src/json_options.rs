//! Ruby-compatible JSON generator options (`JSON` 3.3 `JSON::State` plus the
//! LutaML `:pretty` option).
//!
//! The option set and byte behavior follow the json gem's C generator:
//! formatting strings (`indent`, `space`, `space_before`, `object_nl`,
//! `array_nl`), key ordering (`sort_keys`, `rfc8785`), escaping
//! (`ascii_only`, `script_safe` with the load-bearing `escape_slash` alias),
//! nesting bounds (`depth`, `max_nesting`) and the accepted no-op options
//! (`allow_nan`, `allow_duplicate_key`, `strict`, `buffer_initial_length`,
//! `as_json`). Ruby's executable `as_json` Proc and `sort_keys` Proc
//! callbacks are not portable; a truthy `as_json` refuses with the Ruby
//! TypeError message.

use serde_json::{Map, Number, Value};
use std::fmt;

/// A Ruby JSON generator option failure.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JsonGeneratorError {
    /// A Ruby `TypeError`/`ArgumentError` raised while constructing the state.
    Configuration(String),
    /// A Ruby `JSON::NestingError`.
    Nesting(String),
    /// A Ruby `JSON::GeneratorError`.
    Generator(String),
}

impl fmt::Display for JsonGeneratorError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Configuration(message) | Self::Nesting(message) | Self::Generator(message) => {
                f.write_str(message)
            }
        }
    }
}

impl std::error::Error for JsonGeneratorError {}

/// The JSON::State options accepted by the Ruby generator. `pretty`
/// selects `JSON.pretty_generate` defaults for whichever formatting
/// strings are not overridden.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JsonGeneratorOptions {
    pub pretty: bool,
    pub indent: Option<String>,
    pub space: Option<String>,
    pub space_before: Option<String>,
    pub object_nl: Option<String>,
    pub array_nl: Option<String>,
    pub sort_keys: bool,
    pub ascii_only: bool,
    /// JSON 3.2+ escapes unsafe HTML script tags and comments as `\u003c`.
    pub script_safe: bool,
    /// Pre-3.0 alias translated to `script_safe` by the LutaML option filter.
    pub escape_slash: bool,
    pub allow_nan: bool,
    pub allow_duplicate_key: bool,
    /// Ruby requires a Proc; `true` refuses as a non-Proc truthy value.
    pub as_json: bool,
    pub buffer_initial_length: Option<usize>,
    /// Initial nesting depth (Ruby `JSON::State#depth`).
    pub depth: usize,
    /// Ruby `max_nesting`: `None` and `Some(0)` disable the check; `Some(n)`
    /// bounds container nesting at `n` (default 100). Ruby accepts negative
    /// values, which fail on the first container.
    pub max_nesting: Option<i64>,
    pub strict: bool,
    /// RFC 8785 canonical JSON: sorted keys, ECMAScript numbers and no
    /// formatting or escaping options.
    pub rfc8785: bool,
}

impl Default for JsonGeneratorOptions {
    fn default() -> Self {
        Self {
            pretty: false,
            indent: None,
            space: None,
            space_before: None,
            object_nl: None,
            array_nl: None,
            sort_keys: false,
            ascii_only: false,
            script_safe: false,
            escape_slash: false,
            allow_nan: false,
            allow_duplicate_key: false,
            as_json: false,
            buffer_initial_length: None,
            depth: 0,
            max_nesting: Some(100),
            strict: false,
            rfc8785: false,
        }
    }
}

impl JsonGeneratorOptions {
    /// Options equivalent to `JSON.pretty_generate` (LutaML `pretty: true`).
    pub fn pretty() -> Self {
        Self {
            pretty: true,
            ..Self::default()
        }
    }

    /// Generates JSON text for `value`.
    pub fn generate(&self, value: &Value) -> Result<String, JsonGeneratorError> {
        Generator::new(self)?.generate(value)
    }
}

/// Ruby `JSON.parse` document-parsing options (json 3.x).
///
/// Ruby's json 3.x parser rejects a duplicate object key with
/// `JSON::ParserError` unless `allow_duplicate_key: true` is passed; the
/// allow form keeps the last value at the first key position. LutaML's
/// `StandardAdapter.parse` delegates to `JSON.parse(json)` and therefore
/// rejects duplicates by default.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JsonParserOptions {
    /// `JSON.parse(..., allow_duplicate_key: true)`: later duplicate keys
    /// replace the earlier value while keeping the key's first position.
    pub allow_duplicate_key: bool,
}

impl Default for JsonParserOptions {
    fn default() -> Self {
        Self {
            allow_duplicate_key: false,
        }
    }
}

impl JsonParserOptions {
    /// The Ruby default: duplicate object keys raise a parser error.
    pub fn strict() -> Self {
        Self::default()
    }

    /// Ruby `JSON.parse(..., allow_duplicate_key: true)`.
    pub fn allow_duplicate_keys() -> Self {
        Self {
            allow_duplicate_key: true,
        }
    }

    /// Parses one JSON document with these options into a neutral value.
    pub fn parse(&self, input: &str) -> Result<Value, JsonParserError> {
        crate::value::Value::parse_json_with_options(input, self)
            .map(|value| value.to_serde_json())
            .map_err(|error| JsonParserError::Parser(error.to_string()))
    }

    /// Parses one JSON document with these options into [`crate::value::Value`].
    pub fn parse_neutral(&self, input: &str) -> Result<crate::value::Value, JsonParserError> {
        crate::value::Value::parse_json_with_options(input, self)
            .map_err(|error| JsonParserError::Parser(error.to_string()))
    }
}

/// Ruby `JSON.parse` failures surfaced by [`JsonParserOptions::parse`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JsonParserError {
    /// A Ruby `JSON::ParserError` shape (malformed JSON, duplicate object
    /// key under the default option).
    Parser(String),
    /// A Ruby `TypeError`/`ArgumentError` raised while building the parser.
    Configuration(String),
}

impl fmt::Display for JsonParserError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Parser(message) | Self::Configuration(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for JsonParserError {}

/// Builds [`JsonParserOptions`] from a Ruby-style option map. Only
/// `allow_duplicate_key` is interpreted; other keys (LutaML's `pretty`,
/// `register`, generator options and unknown keys) are ignored so a shared
/// option hash can be passed to either the parser or the generator.
///
/// Ruby's truthiness applies to `allow_duplicate_key`: `nil`/`false` reject
/// duplicates (the default), every other value allows them.
pub fn filter_parser_options(options: &Map<String, Value>) -> JsonParserOptions {
    let allow_duplicate_key = match options.get("allow_duplicate_key") {
        None | Some(Value::Null) | Some(Value::Bool(false)) => false,
        Some(_) => true,
    };
    JsonParserOptions {
        allow_duplicate_key,
    }
}

/// Generates compact JSON text with the default Ruby generator options.
pub fn generate(value: &Value) -> Result<String, JsonGeneratorError> {
    JsonGeneratorOptions::default().generate(value)
}

/// Generates JSON text with explicit Ruby generator options.
pub fn generate_with_options(
    value: &Value,
    options: &JsonGeneratorOptions,
) -> Result<String, JsonGeneratorError> {
    options.generate(value)
}

struct State {
    indent: String,
    space: String,
    space_before: String,
    object_nl: String,
    array_nl: String,
    sort_keys: bool,
    ascii_only: bool,
    script_safe: bool,
    allow_nan: bool,
    depth: usize,
    max_nesting: i64,
    rfc8785: bool,
}

struct Generator {
    state: State,
}

impl Generator {
    fn new(options: &JsonGeneratorOptions) -> Result<Self, JsonGeneratorError> {
        if options.as_json {
            return Err(JsonGeneratorError::Configuration(
                "as_json must be a Proc".into(),
            ));
        }
        let default = |configured: &Option<String>, pretty: &str| {
            configured.clone().unwrap_or_else(|| {
                if options.pretty {
                    pretty.to_owned()
                } else {
                    String::new()
                }
            })
        };
        let state = State {
            indent: default(&options.indent, "  "),
            space: default(&options.space, " "),
            space_before: options.space_before.clone().unwrap_or_default(),
            object_nl: default(&options.object_nl, "\n"),
            array_nl: default(&options.array_nl, "\n"),
            sort_keys: options.sort_keys || options.rfc8785,
            ascii_only: options.ascii_only,
            script_safe: options.script_safe || options.escape_slash,
            allow_nan: options.allow_nan,
            depth: options.depth,
            max_nesting: options.max_nesting.unwrap_or(0),
            rfc8785: options.rfc8785,
        };
        if state.rfc8785 {
            for (name, configured) in [
                ("indent", !state.indent.is_empty()),
                ("space", !state.space.is_empty()),
                ("space_before", !state.space_before.is_empty()),
                ("object_nl", !state.object_nl.is_empty()),
                ("array_nl", !state.array_nl.is_empty()),
                ("ascii_only", state.ascii_only),
                ("script_safe", state.script_safe),
                ("allow_nan", state.allow_nan),
            ] {
                if configured {
                    return Err(JsonGeneratorError::Configuration(format!(
                        "{name} cannot be used with rfc8785"
                    )));
                }
            }
        }
        Ok(Self { state })
    }

    fn generate(mut self, value: &Value) -> Result<String, JsonGeneratorError> {
        let mut out = String::new();
        self.value(&mut out, value, self.state.depth)?;
        Ok(out)
    }

    fn increase_depth(&mut self) -> Result<usize, JsonGeneratorError> {
        if self.state.max_nesting != 0 && self.state.depth as i64 >= self.state.max_nesting {
            return Err(JsonGeneratorError::Nesting(format!(
                "nesting of {} is too deep. Did you try to serialize objects with circular references?",
                self.state.depth + 1
            )));
        }
        self.state.depth += 1;
        Ok(self.state.depth)
    }

    fn indent_into(&self, out: &mut String, level: usize) {
        for _ in 0..level {
            out.push_str(&self.state.indent);
        }
    }

    fn value(
        &mut self,
        out: &mut String,
        value: &Value,
        depth: usize,
    ) -> Result<(), JsonGeneratorError> {
        match value {
            Value::Null => out.push_str("null"),
            Value::Bool(true) => out.push_str("true"),
            Value::Bool(false) => out.push_str("false"),
            Value::Number(number) => self.number(out, number)?,
            Value::String(text) => self.string(out, text),
            Value::Array(items) => {
                let level = self.increase_depth()?;
                if items.is_empty() {
                    out.push_str("[]");
                    self.state.depth -= 1;
                    return Ok(());
                }
                out.push('[');
                if !self.state.array_nl.is_empty() {
                    out.push_str(&self.state.array_nl);
                }
                for (index, item) in items.iter().enumerate() {
                    if index > 0 {
                        out.push(',');
                        if !self.state.array_nl.is_empty() {
                            out.push_str(&self.state.array_nl);
                        }
                    }
                    if !self.state.indent.is_empty() {
                        self.indent_into(out, level);
                    }
                    self.value(out, item, level)?;
                }
                if !self.state.array_nl.is_empty() {
                    out.push_str(&self.state.array_nl);
                    if !self.state.indent.is_empty() {
                        self.indent_into(out, level - 1);
                    }
                }
                out.push(']');
                self.state.depth -= 1;
            }
            Value::Object(map) => {
                let level = self.increase_depth()?;
                if map.is_empty() {
                    out.push_str("{}");
                    self.state.depth -= 1;
                    return Ok(());
                }
                out.push('{');
                let entries: Vec<(&String, &Value)> = if self.state.rfc8785 {
                    let mut entries: Vec<(&String, &Value)> = map.iter().collect();
                    entries
                        .sort_by(|left, right| left.0.encode_utf16().cmp(right.0.encode_utf16()));
                    entries
                } else if self.state.sort_keys {
                    let mut entries: Vec<(&String, &Value)> = map.iter().collect();
                    entries.sort_by(|left, right| left.0.cmp(right.0));
                    entries
                } else {
                    map.iter().collect()
                };
                for (index, (key, item)) in entries.iter().enumerate() {
                    if index > 0 {
                        out.push(',');
                    }
                    if !self.state.object_nl.is_empty() {
                        out.push_str(&self.state.object_nl);
                    }
                    if !self.state.indent.is_empty() {
                        self.indent_into(out, level);
                    }
                    self.string(out, key);
                    if !self.state.space_before.is_empty() {
                        out.push_str(&self.state.space_before);
                    }
                    out.push(':');
                    if !self.state.space.is_empty() {
                        out.push_str(&self.state.space);
                    }
                    self.value(out, item, level)?;
                }
                if !self.state.object_nl.is_empty() {
                    out.push_str(&self.state.object_nl);
                    if !self.state.indent.is_empty() {
                        self.indent_into(out, level - 1);
                    }
                }
                out.push('}');
                self.state.depth -= 1;
            }
        }
        let _ = depth;
        Ok(())
    }

    fn number(&self, out: &mut String, number: &Number) -> Result<(), JsonGeneratorError> {
        let raw = number.to_string();
        let is_float = raw.contains(['.', 'e', 'E']);
        if self.state.rfc8785 {
            let value: f64 = raw.parse().map_err(|_| {
                JsonGeneratorError::Generator("Integer out of range for RFC 8785".into())
            })?;
            out.push_str(&format_rfc8785_float(value));
            return Ok(());
        }
        if !is_float {
            out.push_str(&raw);
            return Ok(());
        }
        let value: f64 = raw
            .parse()
            .map_err(|_| JsonGeneratorError::Generator(format!("{raw} not allowed in JSON")))?;
        if value.is_finite() {
            out.push_str(&format_ruby_float(value));
        } else if self.state.allow_nan {
            match number.to_string().as_str() {
                "NaN" => out.push_str("NaN"),
                "Infinity" | "inf" => out.push_str("Infinity"),
                "-Infinity" | "-inf" => out.push_str("-Infinity"),
                other => out.push_str(other),
            }
        } else {
            let text = if value.is_nan() {
                "NaN".to_owned()
            } else if value.is_sign_negative() {
                "-Infinity".to_owned()
            } else {
                "Infinity".to_owned()
            };
            return Err(JsonGeneratorError::Generator(format!(
                "{text} not allowed in JSON"
            )));
        }
        Ok(())
    }

    fn string(&self, out: &mut String, text: &str) {
        out.push('"');
        let chars: Vec<char> = text.chars().collect();
        let mut index = 0;
        while index < chars.len() {
            let ch = chars[index];
            if ch == '<' && self.state.script_safe && unsafe_html_tag(&chars[index..]) {
                out.push_str("\\u003c");
                index += 1;
                continue;
            }
            match ch {
                '"' => out.push_str("\\\""),
                '\\' => out.push_str("\\\\"),
                '\u{08}' => out.push_str("\\b"),
                '\u{0c}' => out.push_str("\\f"),
                '\n' => out.push_str("\\n"),
                '\r' => out.push_str("\\r"),
                '\t' => out.push_str("\\t"),
                ch if (ch as u32) < 0x20 => {
                    out.push_str(&format!("\\u{:04x}", ch as u32));
                }
                ch if self.state.ascii_only && (ch as u32) > 0x7f => {
                    let code = ch as u32;
                    if code <= 0xffff {
                        out.push_str(&format!("\\u{code:04x}"));
                    } else {
                        let value = code - 0x1_0000;
                        let high = 0xd800 + (value >> 10);
                        let low = 0xdc00 + (value & 0x3ff);
                        out.push_str(&format!("\\u{high:04x}\\u{low:04x}"));
                    }
                }
                ch => out.push(ch),
            }
            index += 1;
        }
        out.push('"');
    }
}

/// Ruby's `unsafe_html_tag_p`: `<!--`, `</script` (8 bytes) and `<script`
/// (7 bytes) are escaped when `script_safe` is enabled.
fn unsafe_html_tag(chars: &[char]) -> bool {
    let matches = |prefix: &str| {
        prefix
            .chars()
            .zip(chars.iter())
            .all(|(expected, actual)| actual.eq_ignore_ascii_case(&expected))
            && chars.len() >= prefix.chars().count()
    };
    matches("<!--") || matches("</script") || matches("<script")
}

/// Splits a finite non-negative float into shortest round-trip digits and
/// the decimal exponent (`digits * 10^exponent`).
fn shortest_digits(value: f64) -> (String, i32) {
    let scientific = format!("{value:e}");
    let (mantissa, exponent) = scientific.split_once('e').expect("scientific format has e");
    let exponent: i32 = exponent.parse().expect("valid exponent");
    let mut digits = mantissa.replace('.', "");
    while digits.len() > 1 && digits.ends_with('0') {
        digits.pop();
    }
    (digits, exponent)
}

/// Ruby's `fpconv_dtoa` short spelling used by the JSON generator (always
/// keeps `.0` for integral floats, fixed for decimal exponents -9..=14).
fn format_ruby_float(value: f64) -> String {
    if value == 0.0 {
        return if value.is_sign_negative() {
            "-0.0".into()
        } else {
            "0.0".into()
        };
    }
    let sign = if value.is_sign_negative() { "-" } else { "" };
    let (digits, exponent) = shortest_digits(value.abs());
    let n = exponent + 1;
    if !(-9 < n && n <= 15) {
        let mantissa = if digits.len() > 1 {
            format!("{}.{}", &digits[..1], &digits[1..])
        } else {
            digits.clone()
        };
        return format!(
            "{sign}{mantissa}e{}{}",
            if exponent >= 0 { "+" } else { "-" },
            exponent.abs()
        );
    }
    let fixed = if n >= digits.len() as i32 {
        format!(
            "{}{}",
            digits,
            "0".repeat((n - digits.len() as i32) as usize)
        )
    } else if n > 0 {
        format!("{}.{}", &digits[..n as usize], &digits[n as usize..])
    } else {
        format!("0.{}{}", "0".repeat((-n) as usize), digits)
    };
    if n >= digits.len() as i32 {
        format!("{sign}{fixed}.0")
    } else {
        format!("{sign}{fixed}")
    }
}

/// ECMAScript `Number::toString` used by RFC 8785 canonical JSON.
fn format_rfc8785_float(value: f64) -> String {
    if value == 0.0 {
        return "0".into();
    }
    let sign = if value.is_sign_negative() { "-" } else { "" };
    let (digits, exponent) = shortest_digits(value.abs());
    let n = exponent + 1;
    if n <= -6 || n > 21 {
        let mantissa = if digits.len() > 1 {
            format!("{}.{}", &digits[..1], &digits[1..])
        } else {
            digits.clone()
        };
        return format!(
            "{sign}{mantissa}e{}{}",
            if exponent >= 0 { "+" } else { "-" },
            exponent.abs()
        );
    }
    let fixed = if n >= digits.len() as i32 {
        format!(
            "{}{}",
            digits,
            "0".repeat((n - digits.len() as i32) as usize)
        )
    } else if n > 0 {
        format!("{}.{}", &digits[..n as usize], &digits[n as usize..])
    } else {
        format!("0.{}{}", "0".repeat((-n) as usize), digits)
    };
    format!("{sign}{fixed}")
}

/// The LutaML Ruby JSON option filter: maps `escape_slash` to
/// `script_safe` and strips LutaML-only/unknown keys. Exposed so callers
/// with a raw option map can build [`JsonGeneratorOptions`] without
/// passing unknown keys to the generator.
pub fn filter_options(
    options: &Map<String, Value>,
) -> Result<JsonGeneratorOptions, JsonGeneratorError> {
    let permitted: &[&str] = &[
        "allow_duplicate_key",
        "allow_nan",
        "array_nl",
        "as_json",
        "ascii_only",
        "buffer_initial_length",
        "depth",
        "indent",
        "max_nesting",
        "object_nl",
        "script_safe",
        "sort_keys",
        "space",
        "space_before",
        "strict",
        "rfc8785",
    ];
    let mut filtered = JsonGeneratorOptions {
        pretty: options
            .get("pretty")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        ..JsonGeneratorOptions::default()
    };
    for (key, value) in options {
        let key = if key == "escape_slash" {
            "script_safe"
        } else {
            key.as_str()
        };
        if !permitted.contains(&key) {
            continue;
        }
        let text = |value: &Value| -> Result<Option<String>, JsonGeneratorError> {
            match value {
                Value::Null => Ok(None),
                Value::String(text) => Ok(Some(text.clone())),
                other => Err(JsonGeneratorError::Configuration(format!(
                    "{key} must be a String (got {other})"
                ))),
            }
        };
        let bool_value = |value: &Value| -> Result<bool, JsonGeneratorError> {
            match value {
                Value::Bool(flag) => Ok(*flag),
                _ => Err(JsonGeneratorError::Configuration(format!(
                    "{key} must be true or false"
                ))),
            }
        };
        match key {
            "allow_duplicate_key" => filtered.allow_duplicate_key = bool_value(value)?,
            "allow_nan" => filtered.allow_nan = bool_value(value)?,
            "array_nl" => filtered.array_nl = text(value)?,
            "as_json" => {
                filtered.as_json = !matches!(value, Value::Null | Value::Bool(false));
            }
            "ascii_only" => filtered.ascii_only = bool_value(value)?,
            "buffer_initial_length" => {
                filtered.buffer_initial_length = match value {
                    Value::Null => None,
                    Value::Number(number) => Some(number.as_u64().unwrap_or(0) as usize),
                    _ => {
                        return Err(JsonGeneratorError::Configuration(
                            "buffer_initial_length must be an Integer".into(),
                        ))
                    }
                };
            }
            "depth" => {
                filtered.depth = match value {
                    Value::Number(number) => {
                        let raw = number.as_i64().unwrap_or(0);
                        if raw < 0 {
                            return Err(JsonGeneratorError::Configuration(format!(
                                "depth must be >= 0 (got {raw})"
                            )));
                        }
                        raw as usize
                    }
                    _ => {
                        return Err(JsonGeneratorError::Configuration(
                            "depth must be an Integer".into(),
                        ))
                    }
                };
            }
            "indent" => filtered.indent = text(value)?,
            "max_nesting" => {
                filtered.max_nesting = match value {
                    Value::Null | Value::Bool(false) => None,
                    Value::Bool(true) => Some(100),
                    Value::Number(number) => Some(number.as_i64().unwrap_or(0)),
                    _ => {
                        return Err(JsonGeneratorError::Configuration(
                            "max_nesting must be an Integer or false".into(),
                        ))
                    }
                };
            }
            "object_nl" => filtered.object_nl = text(value)?,
            "script_safe" => filtered.script_safe = bool_value(value)?,
            "sort_keys" => {
                filtered.sort_keys = match value {
                    Value::Bool(flag) => *flag,
                    Value::Null => false,
                    _ => {
                        return Err(JsonGeneratorError::Configuration(
                            "sort_keys must be true or false".into(),
                        ))
                    }
                };
            }
            "space" => filtered.space = text(value)?,
            "space_before" => filtered.space_before = text(value)?,
            "strict" => filtered.strict = bool_value(value)?,
            "rfc8785" => filtered.rfc8785 = bool_value(value)?,
            _ => {}
        }
    }
    Ok(filtered)
}
