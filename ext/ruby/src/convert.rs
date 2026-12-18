//! Ruby <-> neutral value conversions used by the native binding.
//!
//! Ruby objects are converted to the crate's ordered, exact-number neutral
//! `Value` before any pure-Rust execution, and executor results are converted
//! back to Ruby Hash/Array/scalar values directly through magnus (no JSON
//! round trip).

#[cfg(feature = "grammar")]
use std::collections::BTreeMap;

use lutaml_rs::contracts::BuiltinType;
use lutaml_rs::value::{ObjectMap, Value as Neutral};
use magnus::{
    prelude::*, r_hash::ForEach, Error, Float, Integer, RArray, RHash, RString, Ruby, Symbol, Value,
};

use crate::errors::argument;

/// Convert a Ruby hash key to a Rust string; only Strings and Symbols are
/// accepted as object keys.
pub(crate) fn ruby_key_to_string(ruby: &Ruby, value: Value) -> Result<String, Error> {
    if let Some(text) = RString::from_value(value) {
        return text
            .to_string()
            .map_err(|_| argument(ruby, "hash key string is not valid UTF-8"));
    }
    if let Some(symbol) = Symbol::from_value(value) {
        return symbol
            .name()
            .map(|name| name.into_owned())
            .map_err(|_| argument(ruby, "hash key symbol is not valid UTF-8"));
    }
    Err(argument(ruby, "hash keys must be Strings or Symbols"))
}

/// Extract a Ruby String or Symbol argument as a Rust String.
pub(crate) fn ruby_string(ruby: &Ruby, value: Value, label: &str) -> Result<String, Error> {
    if let Some(text) = RString::from_value(value) {
        return text
            .to_string()
            .map_err(|_| argument(ruby, format!("{label} must be valid UTF-8")));
    }
    if let Some(symbol) = Symbol::from_value(value) {
        return symbol
            .name()
            .map(|name| name.into_owned())
            .map_err(|_| argument(ruby, format!("{label} is not valid UTF-8")));
    }
    Err(argument(
        ruby,
        format!("{label} must be a String or Symbol"),
    ))
}

fn ruby_hash_to_neutral(ruby: &Ruby, hash: RHash) -> Result<Neutral, Error> {
    let mut map = ObjectMap::new();
    hash.foreach(|key: Value, item: Value| -> Result<ForEach, Error> {
        let key = ruby_key_to_string(ruby, key)?;
        let item = ruby_to_neutral(ruby, item)?;
        map.insert(key, item);
        Ok(ForEach::Continue)
    })?;
    Ok(Neutral::Object(map))
}

/// Convert a Ruby value to the crate's neutral value.
///
/// Supports `nil`, booleans, Strings, Symbols (as text), Integers (exact
/// decimal spelling), finite Floats (canonical float wire spelling), Arrays,
/// Hashes (String or Symbol keys), and objects exposing `to_hash`.
pub(crate) fn ruby_to_neutral(ruby: &Ruby, value: Value) -> Result<Neutral, Error> {
    if value.is_nil() {
        return Ok(Neutral::Null);
    }
    if value.is_kind_of(ruby.class_true_class()) {
        return Ok(Neutral::Bool(true));
    }
    if value.is_kind_of(ruby.class_false_class()) {
        return Ok(Neutral::Bool(false));
    }
    if let Some(hash) = RHash::from_value(value) {
        return ruby_hash_to_neutral(ruby, hash);
    }
    if let Some(array) = RArray::from_value(value) {
        let mut items = Vec::with_capacity(array.len());
        for item in array {
            items.push(ruby_to_neutral(ruby, item)?);
        }
        return Ok(Neutral::Array(items));
    }
    if let Some(text) = RString::from_value(value) {
        let text = text
            .to_string()
            .map_err(|_| argument(ruby, "Ruby String value is not valid UTF-8"))?;
        return Ok(Neutral::String(text));
    }
    if Integer::from_value(value).is_some() {
        let text: String = value.funcall("to_s", ())?;
        return Ok(Neutral::Number(text));
    }
    if let Some(float) = Float::from_value(value) {
        let number = float.to_f64();
        if !number.is_finite() {
            return Err(argument(
                ruby,
                "non-finite Float cannot be represented as a neutral value",
            ));
        }
        return Ok(Neutral::Number(lutaml_rs::values::float_wire(number)));
    }
    if let Some(symbol) = Symbol::from_value(value) {
        let text = symbol
            .name()
            .map(|name| name.into_owned())
            .map_err(|_| argument(ruby, "Symbol name is not valid UTF-8"))?;
        return Ok(Neutral::String(text));
    }
    if let Some(result) = value.check_funcall::<_, _, Value>("to_hash", ()) {
        let hash_value = result?;
        if let Some(hash) = RHash::from_value(hash_value) {
            return ruby_hash_to_neutral(ruby, hash);
        }
        return Err(argument(ruby, "to_hash must return a Hash"));
    }
    let inspected: String = value
        .funcall("inspect", ())
        .unwrap_or_else(|_| "<value>".to_owned());
    Err(argument(
        ruby,
        format!("unsupported Ruby value for neutral conversion: {inspected}"),
    ))
}

fn is_integer_spelling(text: &str) -> bool {
    let unsigned = text.strip_prefix('-').unwrap_or(text);
    !unsigned.is_empty() && unsigned.bytes().all(|byte| byte.is_ascii_digit())
}

/// Build a Ruby Integer from an arbitrary-size decimal spelling.
pub(crate) fn ruby_integer_from_decimal(ruby: &Ruby, text: &str) -> Result<Value, Error> {
    if let Ok(value) = text.parse::<i64>() {
        return Ok(ruby.integer_from_i64(value).as_value());
    }
    if let Ok(value) = text.parse::<u64>() {
        return Ok(ruby.integer_from_u64(value).as_value());
    }
    if let Ok(value) = text.parse::<i128>() {
        return Ok(ruby.integer_from_i128(value).as_value());
    }
    if let Ok(value) = text.parse::<u128>() {
        return Ok(ruby.integer_from_u128(value).as_value());
    }
    // Ruby's String#to_i parses arbitrary-precision decimal integers.
    let string = ruby.str_new(text);
    Ok(string.funcall("to_i", ())?)
}

/// Build a Ruby Integer or Float from a neutral number spelling.
pub(crate) fn ruby_number(ruby: &Ruby, text: &str) -> Result<Value, Error> {
    if is_integer_spelling(text) {
        return ruby_integer_from_decimal(ruby, text);
    }
    let value: f64 = text
        .parse()
        .map_err(|_| argument(ruby, format!("invalid number spelling {text:?}")))?;
    if !value.is_finite() {
        return Err(argument(
            ruby,
            format!("number spelling {text:?} is not finite"),
        ));
    }
    Ok(ruby.float_from_f64(value).as_value())
}

fn ruby_float_from_canonical(ruby: &Ruby, text: &str) -> Result<Value, Error> {
    let value: f64 = text
        .parse()
        .map_err(|_| argument(ruby, format!("invalid float spelling {text:?}")))?;
    if !value.is_finite() {
        return Err(argument(
            ruby,
            format!("float spelling {text:?} is not finite"),
        ));
    }
    Ok(ruby.float_from_f64(value).as_value())
}

/// Convert a cast scalar's textual value to a Ruby scalar by builtin type.
///
/// Integers become exact Ruby Integers (arbitrary precision), Floats become
/// Ruby Floats (signed zero preserved), Symbols become Ruby Symbols, and all
/// other builtins (including Decimal/Rational and temporal values) keep their
/// exact lexical spelling as a Ruby String so no BigDecimal dependency is
/// imposed on the binding.
pub(crate) fn scalar_text_to_ruby(
    ruby: &Ruby,
    builtin: &BuiltinType,
    text: &str,
) -> Result<Value, Error> {
    match builtin {
        BuiltinType::Integer | BuiltinType::PositiveInteger | BuiltinType::NonNegativeInteger => {
            ruby_integer_from_decimal(ruby, text)
        }
        BuiltinType::Float => ruby_float_from_canonical(ruby, text),
        BuiltinType::Symbol => Ok(ruby.to_symbol(text).as_value()),
        _ => Ok(ruby.str_new(text).as_value()),
    }
}

/// Convert a neutral value to Ruby Hash/Array/scalar values directly.
pub(crate) fn neutral_to_ruby(ruby: &Ruby, value: &Neutral) -> Result<Value, Error> {
    match value {
        Neutral::Null => Ok(ruby.qnil().as_value()),
        Neutral::Bool(true) => Ok(ruby.qtrue().as_value()),
        Neutral::Bool(false) => Ok(ruby.qfalse().as_value()),
        Neutral::Number(text) => ruby_number(ruby, text),
        Neutral::String(text) => Ok(ruby.str_new(text).as_value()),
        Neutral::Array(items) => {
            let array = ruby.ary_new_capa(items.len());
            for item in items {
                array.push(neutral_to_ruby(ruby, item)?)?;
            }
            Ok(array.as_value())
        }
        Neutral::Object(map) => {
            let hash = ruby.hash_new();
            for (key, item) in map.entries() {
                hash.aset(key.as_str(), neutral_to_ruby(ruby, item)?)?;
            }
            Ok(hash.as_value())
        }
    }
}

/// Convert a `serde_json::Value` to Ruby values directly.
#[cfg(feature = "grammar")]
pub(crate) fn json_to_ruby(ruby: &Ruby, value: &serde_json::Value) -> Result<Value, Error> {
    let neutral = Neutral::from(value.clone());
    neutral_to_ruby(ruby, &neutral)
}

/// Convert a Ruby value to a `serde_json::Value` (used by grammar lenses).
#[cfg(feature = "grammar")]
pub(crate) fn ruby_to_json(ruby: &Ruby, value: Value) -> Result<serde_json::Value, Error> {
    let neutral = ruby_to_neutral(ruby, value)?;
    Ok(neutral.to_serde_json())
}

/// Convert a Ruby Hash of String/Symbol keys to String values.
#[cfg(feature = "grammar")]
pub(crate) fn ruby_string_map(
    ruby: &Ruby,
    value: Value,
    label: &str,
) -> Result<BTreeMap<String, String>, Error> {
    let Some(hash) = RHash::from_value(value) else {
        return Err(argument(ruby, format!("{label} must be a Hash")));
    };
    let mut map = BTreeMap::new();
    hash.foreach(|key: Value, item: Value| -> Result<ForEach, Error> {
        let key = ruby_key_to_string(ruby, key)?;
        let Some(text) = RString::from_value(item) else {
            return Err(argument(
                ruby,
                format!("{label} values must be Strings (key {key:?})"),
            ));
        };
        let text = text.to_string().map_err(|_| {
            argument(
                ruby,
                format!("{label} value for {key:?} is not valid UTF-8"),
            )
        })?;
        map.insert(key, text);
        Ok(ForEach::Continue)
    })?;
    Ok(map)
}
