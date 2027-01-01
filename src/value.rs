//! Ordered neutral document values shared by the plan wire and executor.
//!
//! Unlike `serde_json::Value`, object keys keep their document order, JSON
//! numbers keep their exact lexical spelling (no binary float conversion),
//! and dropping a very deep tree is iterative so a 20,000-level recursive
//! document never overflows the call stack.

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// Ruby `JSON.parse` document-parsing options (json 3.x).
///
/// Ruby's json 3.x parser rejects a duplicate object key with
/// `JSON::ParserError` unless `allow_duplicate_key: true` is passed; the
/// allow form keeps the last value at the first key position. It rejects
/// the non-finite literals `NaN`, `Infinity` and `-Infinity` unless
/// `allow_nan: true` is passed, and bounds container nesting at
/// `max_nesting` (default 100; `None` and `Some(0)` disable the check).
/// LutaML's `StandardAdapter.parse` delegates to `JSON.parse(json)` and
/// therefore rejects duplicates by default.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JsonParserOptions {
    /// `JSON.parse(..., allow_duplicate_key: true)`: later duplicate keys
    /// replace the earlier value while keeping the key's first position.
    pub allow_duplicate_key: bool,
    /// `JSON.parse(..., allow_nan: true)`: accept the bare `NaN`,
    /// `Infinity` and `-Infinity` literals as numeric spellings.
    pub allow_nan: bool,
    /// Ruby `max_nesting`: `None` and `Some(0)` disable the check; `Some(n)`
    /// bounds container nesting at `n` (default `Some(100)`). Negative values
    /// fail with Ruby's `ArgumentError` message.
    pub max_nesting: Option<i64>,
}

impl Default for JsonParserOptions {
    fn default() -> Self {
        Self {
            allow_duplicate_key: false,
            allow_nan: false,
            max_nesting: Some(100),
        }
    }
}

use std::collections::BTreeMap;
use std::fmt;

/// An ordered JSON-like object: the first position of a key is kept when a
/// later duplicate assigns a new value.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ObjectMap {
    entries: Vec<(String, Value)>,
}

impl ObjectMap {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn from_pairs<I, K, V>(pairs: I) -> Self
    where
        I: IntoIterator<Item = (K, V)>,
        K: Into<String>,
        V: Into<Value>,
    {
        let mut map = Self::new();
        for (key, value) in pairs {
            map.insert(key, value);
        }
        map
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn get(&self, key: &str) -> Option<&Value> {
        self.entries
            .iter()
            .find(|(candidate, _)| candidate == key)
            .map(|(_, value)| value)
    }

    pub fn get_mut(&mut self, key: &str) -> Option<&mut Value> {
        self.entries
            .iter_mut()
            .find(|(candidate, _)| candidate == key)
            .map(|(_, value)| value)
    }

    pub fn contains_key(&self, key: &str) -> bool {
        self.entries.iter().any(|(candidate, _)| candidate == key)
    }

    /// Replace an existing key in place, or append a new one.
    pub fn insert(&mut self, key: impl Into<String>, value: impl Into<Value>) -> Option<Value> {
        let key = key.into();
        let value = value.into();
        if let Some(slot) = self
            .entries
            .iter_mut()
            .find(|(candidate, _)| candidate == &key)
        {
            return Some(std::mem::replace(&mut slot.1, value));
        }
        self.entries.push((key, value));
        None
    }

    pub fn insert_if_absent(&mut self, key: impl Into<String>, value: impl Into<Value>) {
        let key = key.into();
        if !self.contains_key(&key) {
            self.entries.push((key, value.into()));
        }
    }

    /// Remove a key and return its value, preserving the order of the rest.
    pub fn remove(&mut self, key: &str) -> Option<Value> {
        let index = self
            .entries
            .iter()
            .position(|(candidate, _)| candidate == key)?;
        Some(self.entries.remove(index).1)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &Value)> {
        self.entries
            .iter()
            .map(|(key, value)| (key.as_str(), value))
    }

    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.entries.iter().map(|(key, _)| key.as_str())
    }

    pub fn entries(&self) -> &[(String, Value)] {
        &self.entries
    }

    pub fn into_entries(mut self) -> Vec<(String, Value)> {
        self.take_entries()
    }

    pub(crate) fn take_entries(&mut self) -> Vec<(String, Value)> {
        std::mem::take(&mut self.entries)
    }
}

impl FromIterator<(String, Value)> for ObjectMap {
    fn from_iter<T: IntoIterator<Item = (String, Value)>>(iter: T) -> Self {
        Self::from_pairs(iter)
    }
}

// Iterative drop: draining descendants onto a heap worklist prevents the
// recursive `drop_in_place` walk from consuming call-stack frames.
impl Drop for ObjectMap {
    fn drop(&mut self) {
        if self.entries.is_empty() {
            return;
        }
        let entries = std::mem::take(&mut self.entries);
        let mut stack: Vec<Value> = entries.into_iter().map(|(_, value)| value).collect();
        while let Some(mut value) = stack.pop() {
            match &mut value {
                Value::Array(items) => stack.append(items),
                Value::Object(map) => {
                    let children = map.take_entries();
                    stack.extend(children.into_iter().map(|(_, child)| child));
                }
                _ => {}
            }
        }
    }
}

/// A neutral document value with ordered objects and exact number spellings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Value {
    Null,
    Bool(bool),
    /// The exact JSON number spelling as it appeared in the document.
    Number(String),
    String(String),
    Array(Vec<Value>),
    Object(ObjectMap),
}

impl Value {
    pub fn null() -> Self {
        Self::Null
    }

    pub fn boolean(value: bool) -> Self {
        Self::Bool(value)
    }

    pub fn number(value: impl Into<String>) -> Self {
        Self::Number(value.into())
    }

    pub fn string(value: impl Into<String>) -> Self {
        Self::String(value.into())
    }

    pub fn array<I: IntoIterator<Item = Value>>(items: I) -> Self {
        Self::Array(items.into_iter().collect())
    }

    pub fn object<I, K, V>(pairs: I) -> Self
    where
        I: IntoIterator<Item = (K, V)>,
        K: Into<String>,
        V: Into<Value>,
    {
        Self::Object(ObjectMap::from_pairs(pairs))
    }

    pub fn is_null(&self) -> bool {
        matches!(self, Self::Null)
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(value) => Some(*value),
            _ => None,
        }
    }

    pub fn as_number(&self) -> Option<&str> {
        match self {
            Self::Number(value) => Some(value),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(value) => Some(value),
            _ => None,
        }
    }

    pub fn as_array(&self) -> Option<&[Value]> {
        match self {
            Self::Array(items) => Some(items),
            _ => None,
        }
    }

    pub fn as_object(&self) -> Option<&ObjectMap> {
        match self {
            Self::Object(map) => Some(map),
            _ => None,
        }
    }

    pub fn as_object_mut(&mut self) -> Option<&mut ObjectMap> {
        match self {
            Self::Object(map) => Some(map),
            _ => None,
        }
    }

    pub fn get(&self, key: &str) -> Option<&Value> {
        self.as_object().and_then(|map| map.get(key))
    }

    /// Parse JSON with an explicit heap stack; depth is not bounded by the
    /// parser call stack. Duplicate object keys keep the first position and
    /// assign the later value (the neutral document representation).
    pub fn parse_json(input: &str) -> Result<Self, ValueError> {
        let parser = JsonParser::new(input, true);
        parser.parse()
    }

    /// Parse JSON with Ruby `JSON.parse` options into the exact neutral store.
    /// The default [`JsonParserOptions`] rejects duplicate object keys
    /// (`JSON::ParserError` shape); `allow_duplicate_key: true` keeps the last
    /// value at the first key position like Ruby. This path stays
    /// self-contained: the neutral store keeps lexical number spellings and
    /// arbitrary-precision integers that the engine's typed `yeptris::Value`
    /// cannot carry, so `json_options`' serde surface is the engine-backed
    /// parser while the neutral parser above is shared by the runtime, the
    /// stream lanes and the generated codecs.
    pub fn parse_json_with_options(
        input: &str,
        options: &JsonParserOptions,
    ) -> Result<Self, ValueError> {
        Self::parse_json_with_options_fallback(input, options)
    }

    /// The engine-free [`JsonParserOptions`] parse (also the wide-integer
    /// fallback on engine builds): explicit heap stack, lexical number
    /// spellings preserved, no nesting bound unless requested.
    pub(crate) fn parse_json_with_options_fallback(
        input: &str,
        options: &JsonParserOptions,
    ) -> Result<Self, ValueError> {
        if let Some(max_nesting) = options.max_nesting {
            if max_nesting < 0 {
                return Err(ValueError {
                    message: format!("max_nesting must be >= 0 (got {max_nesting})"),
                    offset: 0,
                });
            }
        }
        JsonParser::with_options(input, options).parse()
    }

    /// Alias for `parse_json`.
    pub fn from_json(input: &str) -> Result<Self, ValueError> {
        Self::parse_json(input)
    }

    /// Alias for `to_json_string`.
    pub fn to_json(&self) -> String {
        self.to_json_string()
    }

    /// Render this value as JSON with an explicit heap worklist.
    pub fn to_json_string(&self) -> String {
        let mut out = String::new();
        enum Task<'a> {
            Value(&'a Value),
            Literal(&'static str),
            EscapeKey(&'a str),
        }
        let mut tasks = vec![Task::Value(self)];
        while let Some(task) = tasks.pop() {
            match task {
                Task::Literal(text) => out.push_str(text),
                Task::EscapeKey(key) => {
                    write_json_string(&mut out, key);
                    out.push(':');
                }
                Task::Value(value) => match value {
                    Value::Null => out.push_str("null"),
                    Value::Bool(true) => out.push_str("true"),
                    Value::Bool(false) => out.push_str("false"),
                    Value::Number(number) => out.push_str(number),
                    Value::String(text) => write_json_string(&mut out, text),
                    Value::Array(items) => {
                        out.push('[');
                        tasks.push(Task::Literal("]"));
                        for (index, item) in items.iter().enumerate().rev() {
                            tasks.push(Task::Value(item));
                            if index > 0 {
                                tasks.push(Task::Literal(","));
                            }
                        }
                    }
                    Value::Object(map) => {
                        out.push('{');
                        tasks.push(Task::Literal("}"));
                        for (index, (key, item)) in map.entries().iter().enumerate().rev() {
                            tasks.push(Task::Value(item));
                            tasks.push(Task::EscapeKey(key));
                            if index > 0 {
                                tasks.push(Task::Literal(","));
                            }
                        }
                    }
                },
            }
        }
        out
    }

    /// Convert to `serde_json::Value` (recursive; for normal-depth data).
    pub fn to_serde_json(&self) -> serde_json::Value {
        match self {
            Value::Null => serde_json::Value::Null,
            Value::Bool(value) => serde_json::Value::Bool(*value),
            Value::Number(number) => number
                .parse::<serde_json::Number>()
                .map(serde_json::Value::Number)
                .unwrap_or(serde_json::Value::Null),
            Value::String(text) => serde_json::Value::String(text.clone()),
            Value::Array(items) => {
                serde_json::Value::Array(items.iter().map(Value::to_serde_json).collect())
            }
            Value::Object(map) => {
                let mut object = serde_json::Map::new();
                for (key, value) in map.entries() {
                    object.insert(key.clone(), value.to_serde_json());
                }
                serde_json::Value::Object(object)
            }
        }
    }
}

fn write_json_string(out: &mut String, text: &str) {
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_json_string())
    }
}

impl From<serde_json::Value> for Value {
    fn from(value: serde_json::Value) -> Self {
        match value {
            serde_json::Value::Null => Value::Null,
            serde_json::Value::Bool(value) => Value::Bool(value),
            serde_json::Value::Number(number) => Value::Number(number.to_string()),
            serde_json::Value::String(text) => Value::String(text),
            serde_json::Value::Array(items) => {
                Value::Array(items.into_iter().map(Value::from).collect())
            }
            serde_json::Value::Object(map) => Value::Object(ObjectMap::from_pairs(
                map.into_iter()
                    .map(|(key, value)| (key, Value::from(value))),
            )),
        }
    }
}

impl From<Value> for serde_json::Value {
    fn from(value: Value) -> Self {
        value.to_serde_json()
    }
}

impl From<&serde_json::Value> for Value {
    fn from(value: &serde_json::Value) -> Self {
        Value::from(value.clone())
    }
}

impl From<String> for Value {
    fn from(value: String) -> Self {
        Value::String(value)
    }
}

impl From<&str> for Value {
    fn from(value: &str) -> Self {
        Value::String(value.to_owned())
    }
}

impl From<bool> for Value {
    fn from(value: bool) -> Self {
        Value::Bool(value)
    }
}

impl From<BTreeMap<String, Value>> for Value {
    fn from(value: BTreeMap<String, Value>) -> Self {
        Value::Object(ObjectMap::from_pairs(value))
    }
}

impl Serialize for Value {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Value::Null => serializer.serialize_unit(),
            Value::Bool(value) => serializer.serialize_bool(*value),
            Value::Number(number) => {
                let parsed = number
                    .parse::<serde_json::Number>()
                    .map_err(serde::ser::Error::custom)?;
                parsed.serialize(serializer)
            }
            Value::String(text) => serializer.serialize_str(text),
            Value::Array(items) => {
                use serde::ser::SerializeSeq;
                let mut seq = serializer.serialize_seq(Some(items.len()))?;
                for item in items {
                    seq.serialize_element(item)?;
                }
                seq.end()
            }
            Value::Object(map) => {
                use serde::ser::SerializeMap;
                let mut object = serializer.serialize_map(Some(map.len()))?;
                for (key, value) in map.entries() {
                    object.serialize_entry(key, value)?;
                }
                object.end()
            }
        }
    }
}

impl<'de> Deserialize<'de> for Value {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = serde_json::Value::deserialize(deserializer)?;
        Ok(Value::from(value))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ValueError {
    pub message: String,
    pub offset: usize,
}

impl fmt::Display for ValueError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} at byte {}", self.message, self.offset)
    }
}

impl std::error::Error for ValueError {}

struct JsonParser<'a> {
    bytes: &'a [u8],
    input: &'a str,
    position: usize,
    allow_duplicate_key: bool,
    allow_nan: bool,
    max_nesting: usize,
}

enum ParseFrame {
    Array { items: Vec<Value> },
    Object { map: ObjectMap, key: Option<String> },
}

impl<'a> JsonParser<'a> {
    fn new(input: &'a str, allow_duplicate_key: bool) -> Self {
        Self {
            bytes: input.as_bytes(),
            input,
            position: 0,
            allow_duplicate_key,
            allow_nan: false,
            max_nesting: 0,
        }
    }

    fn with_options(input: &'a str, options: &JsonParserOptions) -> Self {
        Self {
            bytes: input.as_bytes(),
            input,
            position: 0,
            allow_duplicate_key: options.allow_duplicate_key,
            allow_nan: options.allow_nan,
            max_nesting: options.max_nesting.unwrap_or(0).max(0) as usize,
        }
    }

    fn error<T>(&self, message: impl Into<String>) -> Result<T, ValueError> {
        Err(ValueError {
            message: message.into(),
            offset: self.position,
        })
    }

    /// Ruby's parser nesting cap: `max_nesting` bounds container nesting;
    /// `0` disables the check and a negative bound was rejected before the
    /// parse. Opening the `max_nesting + 1`th container fails with Ruby's
    /// message.
    fn check_nesting(&self, stack: &[ParseFrame]) -> Result<(), ValueError> {
        if self.max_nesting != 0 && stack.len() >= self.max_nesting {
            return self.error(format!("nesting of {} is too deep", stack.len() + 1));
        }
        Ok(())
    }

    fn skip_whitespace(&mut self) {
        while self.position < self.bytes.len()
            && matches!(self.bytes[self.position], b' ' | b'\t' | b'\n' | b'\r')
        {
            self.position += 1;
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.position).copied()
    }

    fn parse(mut self) -> Result<Value, ValueError> {
        enum Expect {
            Value,
            ArrayValueOrEnd,
            ObjectKeyOrEnd,
            ObjectKey,
            Colon,
            AfterValue,
            Done,
        }
        let mut stack: Vec<ParseFrame> = Vec::new();
        let mut expect = Expect::Value;
        let mut root: Option<Value> = None;

        fn attach(stack: &mut [ParseFrame], value: Value, root: &mut Option<Value>) -> Expect {
            match stack.last_mut() {
                None => {
                    *root = Some(value);
                    Expect::Done
                }
                Some(ParseFrame::Array { items }) => {
                    items.push(value);
                    Expect::AfterValue
                }
                Some(ParseFrame::Object { map, key }) => {
                    let pending = key.take().expect("object value needs a key");
                    map.insert(pending, value);
                    Expect::AfterValue
                }
            }
        }

        fn finish(stack: &mut [ParseFrame], value: Value, root: &mut Option<Value>) -> Expect {
            if stack.is_empty() {
                *root = Some(value);
                Expect::Done
            } else {
                attach(stack, value, root)
            }
        }

        loop {
            match expect {
                Expect::Done => {
                    self.skip_whitespace();
                    if self.position != self.bytes.len() {
                        return self.error("trailing content after JSON value");
                    }
                    return Ok(root.take().expect("root value"));
                }
                Expect::Value => {
                    self.skip_whitespace();
                    match self.peek() {
                        Some(b'{') => {
                            self.check_nesting(&stack)?;
                            self.position += 1;
                            stack.push(ParseFrame::Object {
                                map: ObjectMap::new(),
                                key: None,
                            });
                            expect = Expect::ObjectKeyOrEnd;
                        }
                        Some(b'[') => {
                            self.check_nesting(&stack)?;
                            self.position += 1;
                            stack.push(ParseFrame::Array { items: Vec::new() });
                            expect = Expect::ArrayValueOrEnd;
                        }
                        Some(b'"') => {
                            let value = Value::String(self.parse_string()?);
                            expect = attach(&mut stack, value, &mut root);
                        }
                        Some(b't') => {
                            self.expect_word("true")?;
                            expect = attach(&mut stack, Value::Bool(true), &mut root);
                        }
                        Some(b'f') => {
                            self.expect_word("false")?;
                            expect = attach(&mut stack, Value::Bool(false), &mut root);
                        }
                        Some(b'n') => {
                            self.expect_word("null")?;
                            expect = attach(&mut stack, Value::Null, &mut root);
                        }
                        Some(b'N')
                            if self.allow_nan && self.input[self.position..].starts_with("NaN") =>
                        {
                            self.position += 3;
                            expect = attach(&mut stack, Value::Number("NaN".into()), &mut root);
                        }
                        Some(b'I')
                            if self.allow_nan
                                && self.input[self.position..].starts_with("Infinity") =>
                        {
                            self.position += 8;
                            expect =
                                attach(&mut stack, Value::Number("Infinity".into()), &mut root);
                        }
                        Some(b'-') | Some(b'0'..=b'9') => {
                            if self.allow_nan
                                && self.input[self.position..].starts_with("-Infinity")
                            {
                                self.position += 9;
                                expect = attach(
                                    &mut stack,
                                    Value::Number("-Infinity".into()),
                                    &mut root,
                                );
                            } else {
                                let value = Value::Number(self.parse_number()?);
                                expect = attach(&mut stack, value, &mut root);
                            }
                        }
                        Some(_) => return self.error("unexpected character in JSON input"),
                        None => return self.error("unexpected end of JSON input"),
                    }
                }
                Expect::ArrayValueOrEnd => {
                    self.skip_whitespace();
                    if self.peek() == Some(b']') {
                        self.position += 1;
                        let frame = stack.pop().expect("array frame");
                        let value = match frame {
                            ParseFrame::Array { items } => Value::Array(items),
                            _ => unreachable!(),
                        };
                        expect = finish(&mut stack, value, &mut root);
                    } else {
                        expect = Expect::Value;
                    }
                }
                Expect::ObjectKeyOrEnd => {
                    self.skip_whitespace();
                    if self.peek() == Some(b'}') {
                        self.position += 1;
                        let frame = stack.pop().expect("object frame");
                        let value = match frame {
                            ParseFrame::Object { map, .. } => Value::Object(map),
                            _ => unreachable!(),
                        };
                        expect = finish(&mut stack, value, &mut root);
                    } else {
                        expect = Expect::ObjectKey;
                    }
                }
                Expect::ObjectKey => {
                    self.skip_whitespace();
                    if self.peek() != Some(b'"') {
                        return self.error("expected object key string");
                    }
                    let key = self.parse_string()?;
                    let allow_duplicate_key = self.allow_duplicate_key;
                    let duplicate = match stack.last_mut() {
                        Some(ParseFrame::Object { map, key: slot }) => {
                            if !allow_duplicate_key && map.contains_key(&key) {
                                Some(key)
                            } else {
                                *slot = Some(key);
                                None
                            }
                        }
                        _ => None,
                    };
                    if let Some(key) = duplicate {
                        return self.error(format!("duplicate key {key:?}"));
                    }
                    expect = Expect::Colon;
                }
                Expect::Colon => {
                    self.skip_whitespace();
                    if self.peek() != Some(b':') {
                        return self.error("expected ':' after object key");
                    }
                    self.position += 1;
                    expect = Expect::Value;
                }
                Expect::AfterValue => {
                    self.skip_whitespace();
                    match stack.last() {
                        Some(ParseFrame::Array { .. }) => match self.peek() {
                            Some(b',') => {
                                self.position += 1;
                                expect = Expect::ArrayValueOrEnd;
                            }
                            Some(b']') => {
                                self.position += 1;
                                let frame = stack.pop().expect("array frame");
                                let value = match frame {
                                    ParseFrame::Array { items } => Value::Array(items),
                                    _ => unreachable!(),
                                };
                                expect = finish(&mut stack, value, &mut root);
                            }
                            Some(_) => return self.error("expected ',' or ']' in JSON array"),
                            None => return self.error("unexpected end of JSON input"),
                        },
                        Some(ParseFrame::Object { .. }) => match self.peek() {
                            Some(b',') => {
                                self.position += 1;
                                expect = Expect::ObjectKey;
                            }
                            Some(b'}') => {
                                self.position += 1;
                                let frame = stack.pop().expect("object frame");
                                let value = match frame {
                                    ParseFrame::Object { map, .. } => Value::Object(map),
                                    _ => unreachable!(),
                                };
                                expect = finish(&mut stack, value, &mut root);
                            }
                            Some(_) => return self.error("expected ',' or '}' in JSON object"),
                            None => return self.error("unexpected end of JSON input"),
                        },
                        None => return self.error("unexpected value state"),
                    }
                }
            }
        }
    }

    fn parse_string(&mut self) -> Result<String, ValueError> {
        // Assumes current byte is '"'
        self.position += 1;
        let mut out = String::new();
        let mut chunk_start = self.position;
        while self.position < self.bytes.len() {
            let byte = self.bytes[self.position];
            match byte {
                b'"' => {
                    out.push_str(&self.input[chunk_start..self.position]);
                    self.position += 1;
                    return Ok(out);
                }
                b'\\' => {
                    out.push_str(&self.input[chunk_start..self.position]);
                    self.position += 1;
                    if self.position >= self.bytes.len() {
                        return self.error("unterminated escape sequence");
                    }
                    let escape = self.bytes[self.position];
                    self.position += 1;
                    match escape {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'b' => out.push('\u{08}'),
                        b'f' => out.push('\u{0c}'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => {
                            let code = self.parse_hex4()?;
                            if (0xD800..=0xDBFF).contains(&code) {
                                if self.position + 1 >= self.bytes.len()
                                    || self.bytes[self.position] != b'\\'
                                    || self.bytes[self.position + 1] != b'u'
                                {
                                    return self.error("unpaired UTF-16 high surrogate");
                                }
                                self.position += 2;
                                let low = self.parse_hex4()?;
                                if !(0xDC00..=0xDFFF).contains(&low) {
                                    return self.error("invalid UTF-16 low surrogate");
                                }
                                let combined = 0x10000
                                    + (((code as u32 - 0xD800) << 10) | (low as u32 - 0xDC00));
                                match char::from_u32(combined) {
                                    Some(ch) => out.push(ch),
                                    None => return self.error("invalid Unicode escape"),
                                }
                            } else {
                                match char::from_u32(code as u32) {
                                    Some(ch) => out.push(ch),
                                    None => return self.error("invalid Unicode escape"),
                                }
                            }
                        }
                        _ => return self.error("invalid escape sequence"),
                    }
                    chunk_start = self.position;
                }
                0x00..=0x1F => return self.error("control character in string"),
                _ => self.position += 1,
            }
        }
        self.error("unterminated string")
    }

    fn parse_hex4(&mut self) -> Result<u16, ValueError> {
        if self.position + 4 > self.bytes.len() {
            return self.error("incomplete Unicode escape");
        }
        let mut value = 0u16;
        for _ in 0..4 {
            let byte = self.bytes[self.position];
            let digit = match byte {
                b'0'..=b'9' => byte - b'0',
                b'a'..=b'f' => byte - b'a' + 10,
                b'A'..=b'F' => byte - b'A' + 10,
                _ => return self.error("invalid Unicode escape"),
            };
            value = (value << 4) | digit as u16;
            self.position += 1;
        }
        Ok(value)
    }

    fn expect_word(&mut self, word: &str) -> Result<(), ValueError> {
        if self.input[self.position..].starts_with(word) {
            self.position += word.len();
            Ok(())
        } else {
            self.error(format!("expected {word}"))
        }
    }

    fn parse_number(&mut self) -> Result<String, ValueError> {
        let start = self.position;
        if self.position < self.bytes.len() && self.bytes[self.position] == b'-' {
            self.position += 1;
        }
        if self.position >= self.bytes.len() {
            return self.error("invalid number");
        }
        match self.bytes[self.position] {
            b'0' => self.position += 1,
            b'1'..=b'9' => {
                while self.position < self.bytes.len() && self.bytes[self.position].is_ascii_digit()
                {
                    self.position += 1;
                }
            }
            _ => return self.error("invalid number"),
        }
        if self.position < self.bytes.len() && self.bytes[self.position] == b'.' {
            self.position += 1;
            let fraction_start = self.position;
            while self.position < self.bytes.len() && self.bytes[self.position].is_ascii_digit() {
                self.position += 1;
            }
            if self.position == fraction_start {
                return self.error("invalid number fraction");
            }
        }
        if self.position < self.bytes.len() && matches!(self.bytes[self.position], b'e' | b'E') {
            self.position += 1;
            if self.position < self.bytes.len() && matches!(self.bytes[self.position], b'+' | b'-')
            {
                self.position += 1;
            }
            let exponent_start = self.position;
            while self.position < self.bytes.len() && self.bytes[self.position].is_ascii_digit() {
                self.position += 1;
            }
            if self.position == exponent_start {
                return self.error("invalid number exponent");
            }
        }
        Ok(self.input[start..self.position].to_owned())
    }
}
