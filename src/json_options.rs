//! Ruby-compatible JSON generator and parser options (`JSON` 3.3.2
//! `JSON::State`/`JSON.parse` plus the LutaML `:pretty` option).
//!
//! The option set and byte behavior follow the json gem's C generator:
//! formatting strings (`indent`, `space`, `space_before`, `object_nl`,
//! `array_nl`), key ordering (`sort_keys`, `rfc8785`), escaping
//! (`ascii_only`, `script_safe` with the load-bearing `escape_slash` alias),
//! nesting bounds (`depth`, `max_nesting`) and the accepted no-op options
//! (`allow_duplicate_key`, `strict`, `buffer_initial_length`, `as_json`).
//! Ruby's executable `as_json` Proc and `sort_keys` Proc callbacks are not
//! portable; a truthy `as_json` refuses with the Ruby TypeError message.
//!
//! When the `yaml` feature links the yeptris engine, generation rides
//! `yeptris::json::GenerateOptions` and parsing rides
//! `yeptris::json::ParseOptions`; LutaML keeps only the Ruby-layer options
//! the engine does not carry (`sort_keys`, `depth`, derived `rfc8785`,
//! `as_json` refusal). The host writer in this file stays as the fallback
//! for builds without the engine and for values the engine's typed number
//! model cannot carry (integers wider than 64 bits).

use serde_json::{Map, Number, Value};

pub use crate::value::JsonParserOptions;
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

/// The resolved formatting strings after `pretty` defaults apply.
#[derive(Clone, Debug, PartialEq, Eq)]
struct EffectiveFormat {
    indent: String,
    space: String,
    space_before: String,
    object_nl: String,
    array_nl: String,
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
        self.validate()?;
        if !self.rfc8785 {
            #[cfg(feature = "yaml")]
            if let Some(result) = engine::generate(self, value) {
                return result;
            }
        }
        Generator::new(self)?.generate(value)
    }

    fn effective_format(&self) -> EffectiveFormat {
        let default = |configured: &Option<String>, pretty: &str| {
            configured.clone().unwrap_or_else(|| {
                if self.pretty {
                    pretty.to_owned()
                } else {
                    String::new()
                }
            })
        };
        EffectiveFormat {
            indent: default(&self.indent, "  "),
            space: default(&self.space, " "),
            space_before: self.space_before.clone().unwrap_or_default(),
            object_nl: default(&self.object_nl, "\n"),
            array_nl: default(&self.array_nl, "\n"),
        }
    }

    /// The option-state checks Ruby performs when constructing `JSON::State`,
    /// shared by the engine and host generators.
    fn validate(&self) -> Result<(), JsonGeneratorError> {
        if self.as_json {
            return Err(JsonGeneratorError::Configuration(
                "as_json must be a Proc".into(),
            ));
        }
        if let Some(max_nesting) = self.max_nesting {
            if max_nesting < 0 {
                return Err(JsonGeneratorError::Configuration(format!(
                    "max_nesting must be >= 0 (got {max_nesting})"
                )));
            }
        }
        if self.rfc8785 {
            let format = self.effective_format();
            for (name, configured) in [
                ("indent", !format.indent.is_empty()),
                ("space", !format.space.is_empty()),
                ("space_before", !format.space_before.is_empty()),
                ("object_nl", !format.object_nl.is_empty()),
                ("array_nl", !format.array_nl.is_empty()),
                ("ascii_only", self.ascii_only),
                ("script_safe", self.script_safe || self.escape_slash),
                ("allow_nan", self.allow_nan),
            ] {
                if configured {
                    return Err(JsonGeneratorError::Configuration(format!(
                        "{name} cannot be used with rfc8785"
                    )));
                }
            }
        }
        Ok(())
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
            ..Self::default()
        }
    }

    /// Ruby `JSON.parse(..., allow_nan: true)`.
    pub fn with_allow_nan(mut self, allow: bool) -> Self {
        self.allow_nan = allow;
        self
    }

    /// Ruby `JSON.parse(..., max_nesting: n)`; `None` and `Some(0)` disable
    /// the nesting check.
    pub fn with_max_nesting(mut self, max_nesting: Option<i64>) -> Self {
        self.max_nesting = max_nesting;
        self
    }

    /// Parses one JSON document with these options into a neutral value.
    pub fn parse(&self, input: &str) -> Result<Value, JsonParserError> {
        parse_serde_engine(input, self)
    }

    /// Parses one JSON document with these options into [`crate::value::Value`].
    pub fn parse_neutral(&self, input: &str) -> Result<crate::value::Value, JsonParserError> {
        parse_neutral_engine(input, self)
    }
}

/// Ruby `JSON.parse` failures surfaced by [`JsonParserOptions::parse`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JsonParserError {
    /// A Ruby `JSON::ParserError` shape (malformed JSON, duplicate object
    /// key under the default option, nesting bound, non-finite literal
    /// without `allow_nan`).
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

/// Builds [`JsonParserOptions`] from a Ruby-style option map. Only the
/// `JSON.parse` options (`allow_duplicate_key`, `allow_nan`, `max_nesting`)
/// are interpreted; other keys (LutaML's `pretty`, `register`, generator
/// options and unknown keys) are ignored so a shared option hash can be
/// passed to either the parser or the generator.
///
/// Ruby's truthiness applies to `allow_duplicate_key` and `allow_nan`:
/// `nil`/`false` reject, every other value allows them. `max_nesting` keeps
/// `nil`/`false` (and `0`) as the disabled check and an integer as the cap.
pub fn filter_parser_options(options: &Map<String, Value>) -> JsonParserOptions {
    let truthy = |key: &str| {
        !matches!(
            options.get(key),
            None | Some(Value::Null) | Some(Value::Bool(false))
        )
    };
    let mut filtered = JsonParserOptions {
        allow_duplicate_key: truthy("allow_duplicate_key"),
        allow_nan: truthy("allow_nan"),
        ..JsonParserOptions::default()
    };
    if let Some(value) = options.get("max_nesting") {
        filtered.max_nesting = match value {
            Value::Null | Value::Bool(false) => None,
            Value::Number(number) => Some(
                number
                    .as_i64()
                    .or_else(|| number.as_f64().map(|value| value as i64))
                    .unwrap_or(0),
            ),
            _ => filtered.max_nesting,
        };
    }
    filtered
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

fn validate_parser_options(options: &JsonParserOptions) -> Result<(), JsonParserError> {
    if let Some(max_nesting) = options.max_nesting {
        if max_nesting < 0 {
            return Err(JsonParserError::Configuration(format!(
                "max_nesting must be >= 0 (got {max_nesting})"
            )));
        }
    }
    Ok(())
}

/// Parses one document with [`JsonParserOptions`] into a neutral value.
///
/// The neutral store keeps each JSON number's exact lexical spelling and its
/// arbitrary-precision text (the crate's portable-exact contract), which the
/// engine's typed `yeptris::Value` cannot carry; the exact host parser owns
/// this path in every feature build. [`JsonParserOptions::parse`] is the
/// Ruby `JSON.parse` + `JSON.generate` serde surface and rides the yeptris
/// tape parse when the `yaml` feature links it.
pub(crate) fn parse_neutral_engine(
    input: &str,
    options: &JsonParserOptions,
) -> Result<crate::value::Value, JsonParserError> {
    validate_parser_options(options)?;
    crate::value::Value::parse_json_with_options_fallback(input, options)
        .map_err(|error| JsonParserError::Parser(error.message))
}

/// Parses one document with [`JsonParserOptions`] into `serde_json::Value`.
/// Conversions normalize floats through Ruby's JSON generator spelling and
/// keep exact (wide) integers; non-finite values map to `null` because
/// serde_json has no non-finite number.
pub(crate) fn parse_serde_engine(
    input: &str,
    options: &JsonParserOptions,
) -> Result<Value, JsonParserError> {
    #[cfg(feature = "yaml")]
    {
        engine::parse_serde(input, options)
    }
    #[cfg(not(feature = "yaml"))]
    {
        parse_neutral_engine(input, options).map(neutral_to_ruby_serde)
    }
}

fn neutral_number_to_serde(text: &str) -> Value {
    let normalized = if text.contains(['.', 'e', 'E']) {
        match text.parse::<f64>() {
            Ok(value) if value.is_finite() => format_ruby_float(value),
            Ok(_) => return Value::Null,
            Err(_) => text.to_owned(),
        }
    } else {
        text.to_owned()
    };
    normalized
        .parse::<serde_json::Number>()
        .map(Value::Number)
        .unwrap_or(Value::Null)
}

fn neutral_to_ruby_serde(value: crate::value::Value) -> Value {
    use crate::value::Value as Neutral;
    match value {
        Neutral::Null => Value::Null,
        Neutral::Bool(flag) => Value::Bool(flag),
        Neutral::Number(text) => neutral_number_to_serde(&text),
        Neutral::String(text) => Value::String(text),
        Neutral::Array(items) => {
            Value::Array(items.into_iter().map(neutral_to_ruby_serde).collect())
        }
        Neutral::Object(map) => {
            let mut object = Map::with_capacity(map.len());
            for (key, item) in map.into_entries() {
                object.insert(key, neutral_to_ruby_serde(item));
            }
            Value::Object(object)
        }
    }
}

/// The engine-backed JSON option paths (yeptris 0.6.131 `ParseOptions` and
/// `GenerateOptions`).
#[cfg(feature = "yaml")]
mod engine {
    use super::{
        format_ruby_float, neutral_to_ruby_serde, offset_nesting_message, validate_parser_options,
        EffectiveFormat, JsonGeneratorError, JsonGeneratorOptions, JsonParserError,
        JsonParserOptions,
    };
    use serde_json::{Map, Value};
    use yeptris::json::{GenerateOptions, ParseOptions};
    use yeptris::ErrorKind;

    /// Generates JSON for `value` with yeptris `GenerateOptions`.
    ///
    /// Returns `None` when the serde value carries an integer outside the
    /// engine's i64/u64 number window (the host writer preserves the exact
    /// spelling), so the caller falls back to the host generator.
    pub(super) fn generate(
        options: &JsonGeneratorOptions,
        value: &Value,
    ) -> Option<Result<String, JsonGeneratorError>> {
        let format = options.effective_format();
        let depth = options.depth;
        let limit = options.max_nesting.unwrap_or(0);
        let limit_usize = usize::try_from(limit).unwrap_or(usize::MAX);
        if depth > 0 && limit > 0 && depth >= limit_usize && value_is_container(value) {
            return Some(Err(JsonGeneratorError::Nesting(format!(
                "nesting of {} is too deep. Did you try to serialize objects with circular references?",
                depth + 1
            ))));
        }
        let local_limit = if limit > 0 {
            limit_usize.saturating_sub(depth)
        } else {
            0
        };
        let mut engine_options = if options.pretty {
            GenerateOptions::pretty()
        } else {
            GenerateOptions::new()
        };
        if let Some(indent) = &options.indent {
            engine_options = engine_options.indent(indent.clone());
        }
        if let Some(space) = &options.space {
            engine_options = engine_options.space(space.clone());
        }
        if let Some(space_before) = &options.space_before {
            engine_options = engine_options.space_before(space_before.clone());
        }
        if let Some(object_nl) = &options.object_nl {
            engine_options = engine_options.object_nl(object_nl.clone());
        }
        if let Some(array_nl) = &options.array_nl {
            engine_options = engine_options.array_nl(array_nl.clone());
        }
        engine_options = engine_options
            .ascii_only(options.ascii_only)
            .script_safe(options.script_safe || options.escape_slash)
            .allow_nan(options.allow_nan)
            .max_nesting(local_limit);
        let engine_value = match convert_value(value, options.sort_keys) {
            Ok(value) => value,
            Err(ConvertError::WideInteger) => return None,
        };
        let result = match yeptris::json::generate_with(&engine_value, &engine_options) {
            Ok(text) => Ok(text),
            Err(error) => Err(map_generator_error(error, depth)),
        };
        Some(result.map(|text| {
            if depth > 0 {
                offset_indent(text, &format, depth)
            } else {
                text
            }
        }))
    }

    fn value_is_container(value: &Value) -> bool {
        matches!(value, Value::Array(_) | Value::Object(_))
    }

    enum ConvertError {
        /// An integer literal outside the engine's i64/u64 window.
        WideInteger,
    }

    fn convert_value(value: &Value, sort_keys: bool) -> Result<yeptris::Value, ConvertError> {
        use yeptris::Value as Y;
        Ok(match value {
            Value::Null => Y::Null,
            Value::Bool(flag) => Y::Bool(*flag),
            Value::Number(number) => {
                let raw = number.to_string();
                if raw.contains(['.', 'e', 'E']) {
                    let parsed: f64 = raw.parse().map_err(|_| ConvertError::WideInteger)?;
                    Y::Number(yeptris::Number::F64(parsed))
                } else if let Ok(parsed) = raw.parse::<i64>() {
                    Y::Number(yeptris::Number::I64(parsed))
                } else if let Ok(parsed) = raw.parse::<u64>() {
                    Y::Number(yeptris::Number::U64(parsed))
                } else {
                    return Err(ConvertError::WideInteger);
                }
            }
            Value::String(text) => Y::String(text.clone()),
            Value::Array(items) => Y::Sequence(
                items
                    .iter()
                    .map(|item| convert_value(item, sort_keys))
                    .collect::<Result<Vec<_>, _>>()?,
            ),
            Value::Object(map) => {
                let mut entries: Vec<(&String, &Value)> = map.iter().collect();
                if sort_keys {
                    entries.sort_by(|left, right| left.0.cmp(right.0));
                }
                let mut mapping = yeptris::Mapping::new();
                mapping.0.reserve(entries.len());
                for (key, item) in entries {
                    mapping
                        .0
                        .push((Y::String(key.clone()), convert_value(item, sort_keys)?));
                }
                Y::Mapping(mapping)
            }
        })
    }

    fn map_generator_error(error: yeptris::Error, depth: usize) -> JsonGeneratorError {
        let message = error
            .message()
            .map(str::to_owned)
            .unwrap_or_else(|| error.to_string());
        match error.kind() {
            ErrorKind::Depth => {
                JsonGeneratorError::Nesting(offset_nesting_message(&message, depth))
            }
            _ => JsonGeneratorError::Generator(message),
        }
    }

    /// Ruby's initial `depth` indents every line `depth` levels deeper than
    /// the engine's 0-based output; the newline tokens are outside strings,
    /// so scanning the emitted text inserts the extra unit after each one.
    fn offset_indent(text: String, format: &EffectiveFormat, depth: usize) -> String {
        let extra = format.indent.repeat(depth);
        let object_nl = format.object_nl.as_bytes();
        let array_nl = format.array_nl.as_bytes();
        if extra.is_empty() || (object_nl.is_empty() && array_nl.is_empty()) {
            return text;
        }
        let bytes = text.as_bytes();
        let mut out = String::with_capacity(text.len() + extra.len() * 8);
        let mut start = 0;
        let mut index = 0;
        let mut in_string = false;
        let mut escaped = false;
        while index < bytes.len() {
            let byte = bytes[index];
            if in_string {
                if escaped {
                    escaped = false;
                } else if byte == b'\\' {
                    escaped = true;
                } else if byte == b'"' {
                    in_string = false;
                }
                index += 1;
                continue;
            }
            if byte == b'"' {
                in_string = true;
                index += 1;
                continue;
            }
            let length = if !object_nl.is_empty() && bytes[index..].starts_with(object_nl) {
                object_nl.len()
            } else if !array_nl.is_empty() && bytes[index..].starts_with(array_nl) {
                array_nl.len()
            } else {
                index += 1;
                continue;
            };
            out.push_str(&text[start..index + length]);
            out.push_str(&extra);
            index += length;
            start = index;
        }
        out.push_str(&text[start..]);
        out
    }

    enum ParsedDocument {
        Engine(yeptris::Value),
        Host(crate::value::Value),
    }

    fn parse_document(
        input: &str,
        options: &JsonParserOptions,
    ) -> Result<ParsedDocument, JsonParserError> {
        validate_parser_options(options)?;
        if has_wide_integer(input) {
            return crate::value::Value::parse_json_with_options_fallback(input, options)
                .map(ParsedDocument::Host)
                .map_err(|error| JsonParserError::Parser(error.message));
        }
        let max_nesting = match options.max_nesting {
            None | Some(0) => 0,
            // Ruby's `max_nesting: 1` boundary is enforced by the post-parse
            // walk below; yeptris's 0 value disables the cap.
            Some(1) => 0,
            Some(limit) => usize::try_from(limit - 1).unwrap_or(usize::MAX),
        };
        let engine_options = ParseOptions::new()
            .allow_duplicate_key(options.allow_duplicate_key)
            .allow_nan(options.allow_nan)
            .max_nesting(max_nesting);
        let value = yeptris::json::parse_with(input, &engine_options).map_err(map_parser_error)?;
        if options.max_nesting == Some(1) && value_exceeds_depth(&value, 1) {
            return Err(JsonParserError::Parser("nesting of 2 is too deep".into()));
        }
        Ok(ParsedDocument::Engine(value))
    }

    fn map_parser_error(error: yeptris::Error) -> JsonParserError {
        JsonParserError::Parser(
            error
                .message()
                .map(str::to_owned)
                .unwrap_or_else(|| error.to_string()),
        )
    }

    /// Ruby's parse nesting boundary relative to yeptris's off-by-one cap:
    /// for `max_nesting: n` (n >= 2) yeptris `max_nesting(n - 1)` accepts n
    /// containers and fails the (n + 1)th with Ruby's message.
    fn value_exceeds_depth(value: &yeptris::Value, limit: usize) -> bool {
        let mut stack: Vec<(&yeptris::Value, usize)> = vec![(value, 0)];
        while let Some((current, depth)) = stack.pop() {
            match current {
                yeptris::Value::Sequence(items) => {
                    let next = depth + 1;
                    if next > limit {
                        return true;
                    }
                    for item in items {
                        stack.push((item, next));
                    }
                }
                yeptris::Value::Mapping(map) => {
                    let next = depth + 1;
                    if next > limit {
                        return true;
                    }
                    for (key, item) in &map.0 {
                        stack.push((key, next));
                        stack.push((item, next));
                    }
                }
                _ => {}
            }
        }
        false
    }

    /// Whether any unquoted number token is an integer outside yeptris's
    /// i64/u64 window. Those documents route to the host parser so the exact
    /// integer spelling (Ruby Bignum) survives instead of degrading to a
    /// string in the engine's `Value`.
    fn has_wide_integer(input: &str) -> bool {
        let bytes = input.as_bytes();
        let mut index = 0;
        let mut in_string = false;
        let mut escaped = false;
        while index < bytes.len() {
            let byte = bytes[index];
            if in_string {
                if escaped {
                    escaped = false;
                } else if byte == b'\\' {
                    escaped = true;
                } else if byte == b'"' {
                    in_string = false;
                }
                index += 1;
                continue;
            }
            if byte == b'"' {
                in_string = true;
                index += 1;
                continue;
            }
            if byte == b'-' || byte.is_ascii_digit() {
                let start = index;
                if byte == b'-' {
                    index += 1;
                }
                while index < bytes.len() && bytes[index].is_ascii_digit() {
                    index += 1;
                }
                let mut integer = true;
                if index < bytes.len() && bytes[index] == b'.' {
                    integer = false;
                    index += 1;
                    while index < bytes.len() && bytes[index].is_ascii_digit() {
                        index += 1;
                    }
                }
                if index < bytes.len() && (bytes[index] == b'e' || bytes[index] == b'E') {
                    integer = false;
                    index += 1;
                    if index < bytes.len() && (bytes[index] == b'+' || bytes[index] == b'-') {
                        index += 1;
                    }
                    while index < bytes.len() && bytes[index].is_ascii_digit() {
                        index += 1;
                    }
                }
                if integer {
                    let token = &input[start..index];
                    if token.parse::<i64>().is_err() && token.parse::<u64>().is_err() {
                        return true;
                    }
                }
                continue;
            }
            index += 1;
        }
        false
    }

    pub(super) fn parse_serde(
        input: &str,
        options: &JsonParserOptions,
    ) -> Result<Value, JsonParserError> {
        match parse_document(input, options)? {
            ParsedDocument::Engine(value) => Ok(engine_to_serde(value)),
            ParsedDocument::Host(value) => Ok(neutral_to_ruby_serde(value)),
        }
    }

    fn engine_number_text(number: yeptris::Number) -> String {
        match number {
            yeptris::Number::I64(value) => value.to_string(),
            yeptris::Number::U64(value) => value.to_string(),
            yeptris::Number::F64(value) => {
                if value.is_nan() {
                    "NaN".to_owned()
                } else if value.is_infinite() {
                    if value.is_sign_positive() {
                        "Infinity".to_owned()
                    } else {
                        "-Infinity".to_owned()
                    }
                } else {
                    format_ruby_float(value)
                }
            }
        }
    }

    fn engine_key_text(key: yeptris::Value) -> Result<String, yeptris::Value> {
        match key {
            yeptris::Value::String(text) => Ok(text),
            yeptris::Value::Number(number) => Ok(engine_number_text(number)),
            yeptris::Value::Bool(flag) => Ok(flag.to_string()),
            yeptris::Value::Null => Ok(String::new()),
            other => Err(other),
        }
    }

    fn engine_to_serde(value: yeptris::Value) -> Value {
        match value {
            yeptris::Value::Null => Value::Null,
            yeptris::Value::Bool(flag) => Value::Bool(flag),
            yeptris::Value::Number(yeptris::Number::I64(number)) => Value::Number(number.into()),
            yeptris::Value::Number(yeptris::Number::U64(number)) => Value::Number(number.into()),
            yeptris::Value::Number(yeptris::Number::F64(number)) => {
                if !number.is_finite() {
                    // serde_json has no non-finite number; the neutral parser
                    // keeps the Ruby spelling (`NaN`, `Infinity`, `-Infinity`).
                    Value::Null
                } else {
                    let text = format_ruby_float(number);
                    match text.parse::<serde_json::Number>() {
                        Ok(parsed) => Value::Number(parsed),
                        Err(_) => serde_json::Number::from_f64(number)
                            .map(Value::Number)
                            .unwrap_or(Value::Null),
                    }
                }
            }
            yeptris::Value::String(text) => Value::String(text),
            yeptris::Value::Sequence(items) => {
                Value::Array(items.into_iter().map(engine_to_serde).collect())
            }
            yeptris::Value::Mapping(mapping) => {
                let mut object = Map::with_capacity(mapping.0.len());
                for (key, item) in mapping.0 {
                    let key = match engine_key_text(key) {
                        Ok(text) => text,
                        Err(other) => engine_to_serde(other).to_string(),
                    };
                    object.insert(key, engine_to_serde(item));
                }
                Value::Object(object)
            }
            yeptris::Value::Tagged(tagged) => engine_to_serde(tagged.value),
        }
    }
}

/// Adds the initial `depth` offset to a `nesting of N is too deep` message.
#[cfg(feature = "yaml")]
fn offset_nesting_message(message: &str, depth: usize) -> String {
    if depth == 0 {
        return message.to_owned();
    }
    let Some(rest) = message.strip_prefix("nesting of ") else {
        return message.to_owned();
    };
    let Some((level, tail)) = rest.split_once(' ') else {
        return message.to_owned();
    };
    match level.parse::<usize>() {
        Ok(level) => format!("nesting of {} {tail}", level + depth),
        Err(_) => message.to_owned(),
    }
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
        options.validate()?;
        let format = options.effective_format();
        let state = State {
            indent: format.indent,
            space: format.space,
            space_before: format.space_before,
            object_nl: format.object_nl,
            array_nl: format.array_nl,
            sort_keys: options.sort_keys || options.rfc8785,
            ascii_only: options.ascii_only,
            script_safe: options.script_safe || options.escape_slash,
            allow_nan: options.allow_nan,
            depth: options.depth,
            max_nesting: options.max_nesting.unwrap_or(0),
            rfc8785: options.rfc8785,
        };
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
                    if !self.state.array_nl.is_empty() && !self.state.indent.is_empty() {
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
                        if !self.state.indent.is_empty() {
                            self.indent_into(out, level);
                        }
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

fn ruby_type_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "nil",
        Value::Bool(true) => "true",
        Value::Bool(false) => "false",
        Value::Number(number) => {
            if number.is_i64() || number.is_u64() {
                "Integer"
            } else {
                "Float"
            }
        }
        Value::String(_) => "String",
        Value::Array(_) => "Array",
        Value::Object(_) => "Hash",
    }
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
                    Value::Bool(true) => {
                        return Err(JsonGeneratorError::Configuration(
                            "no implicit conversion of true into Integer".into(),
                        ))
                    }
                    Value::Number(number) => Some(
                        number
                            .as_i64()
                            .or_else(|| number.as_f64().map(|value| value as i64))
                            .unwrap_or(0),
                    ),
                    other => {
                        return Err(JsonGeneratorError::Configuration(format!(
                            "no implicit conversion of {} into Integer",
                            ruby_type_name(other)
                        )))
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
