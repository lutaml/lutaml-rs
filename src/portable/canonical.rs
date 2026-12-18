//! Canonical JSON spellings used by the portable declaration gates.
//!
//! Two distinct contracts live here:
//!
//! * `ruby_canonical_json` — the `Bundle#canonical_json` spelling: object keys
//!   sorted recursively as UTF-8 strings, compact JSON, `/` and non-ASCII not
//!   escaped. Used for bundle checksums and the `verify_materialization`
//!   re-derivation comparison.
//! * `jcs_canonical_json` / `jcs_canonical_sha256` — RFC 8785 (the JSON
//!   Canonicalization Scheme): object keys sorted by UTF-16 code unit, numbers
//!   in ECMAScript `Number.prototype.toString` spelling. This is the
//!   cross-runtime `canonical_sha256` identity (`parsanol`'s canonical gate)
//!   and is available without the optional `grammar` feature.

use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fmt::Write as _;

/// Recursively sort object keys (UTF-8 string order) and compact-serialize.
pub fn ruby_canonical_json(value: &Value) -> String {
    fn sorted(value: &Value) -> Value {
        match value {
            Value::Array(items) => Value::Array(items.iter().map(sorted).collect()),
            Value::Object(map) => {
                let mut entries: BTreeMap<&str, &Value> = BTreeMap::new();
                for (key, item) in map {
                    entries.insert(key.as_str(), item);
                }
                let mut out = serde_json::Map::new();
                for (key, item) in entries {
                    out.insert(key.to_owned(), sorted(item));
                }
                Value::Object(out)
            }
            other => other.clone(),
        }
    }
    serde_json::to_string(&sorted(value)).expect("sorted value serializes")
}

/// The `sha256:<hex>` semantic checksum of a bundle value, excluding
/// `provenance` exactly like Ruby `Bundle#checksum`.
pub fn bundle_checksum(value: &Value) -> String {
    let mut semantic = value.clone();
    if let Value::Object(map) = &mut semantic {
        map.remove("provenance");
    }
    format!(
        "sha256:{:x}",
        Sha256::digest(ruby_canonical_json(&semantic).as_bytes())
    )
}

fn write_canonical_string(text: &str, out: &mut String) {
    out.push('"');
    for character in text.chars() {
        match character {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            other if (other as u32) < 0x20 => {
                write!(out, "\\u{:04x}", other as u32).expect("writing to String cannot fail");
            }
            other => out.push(other),
        }
    }
    out.push('"');
}

/// ECMAScript `Number.prototype.toString` for a finite f64.
fn es6_number(value: f64) -> Option<String> {
    if !value.is_finite() {
        return None;
    }
    if value == 0.0 {
        return Some("0".to_owned());
    }
    let spelled = format!("{:e}", value.abs());
    let (digits, exponent) = spelled.split_once('e')?;
    let digits: String = digits.chars().filter(|c| *c != '.').collect();
    let width = digits.len() as i32;
    let exponent: i32 = exponent.parse().ok()?;
    let point = exponent + 1;
    let body = if width <= point && point <= 21 {
        format!("{digits}{}", "0".repeat((point - width) as usize))
    } else if point > 0 && point <= 21 {
        format!(
            "{}.{}",
            &digits[..point as usize],
            &digits[point as usize..]
        )
    } else if point > -6 && point <= 0 {
        format!("0.{}{digits}", "0".repeat((-point) as usize))
    } else {
        let exponent = point - 1;
        let sign = if exponent < 0 { '-' } else { '+' };
        let head = if width == 1 {
            digits.clone()
        } else {
            format!("{}.{}", &digits[..1], &digits[1..])
        };
        format!("{head}e{sign}{}", exponent.abs())
    };
    Some(if value < 0.0 {
        format!("-{body}")
    } else {
        body
    })
}

fn write_jcs(value: &Value, out: &mut String) -> Option<()> {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(true) => out.push_str("true"),
        Value::Bool(false) => out.push_str("false"),
        Value::Number(number) => {
            if number.to_string().contains(['.', 'e', 'E']) {
                let parsed: f64 = number.to_string().parse().ok()?;
                out.push_str(&es6_number(parsed)?);
            } else {
                out.push_str(&number.to_string());
            }
        }
        Value::String(text) => write_canonical_string(text, out),
        Value::Array(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_jcs(item, out)?;
            }
            out.push(']');
        }
        Value::Object(map) => {
            let mut keys: Vec<&str> = map.keys().map(String::as_str).collect();
            keys.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
            out.push('{');
            for (index, key) in keys.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_canonical_string(key, out);
                out.push(':');
                write_jcs(&map[*key], out)?;
            }
            out.push('}');
        }
    }
    Some(())
}

/// RFC 8785 canonical JSON. `None` when a number is non-finite.
pub fn jcs_canonical_json(value: &Value) -> Option<String> {
    let mut out = String::new();
    write_jcs(value, &mut out)?;
    Some(out)
}

/// Lowercase hex sha256 of the RFC 8785 canonical JSON.
pub fn jcs_canonical_sha256(value: &Value) -> Option<String> {
    jcs_canonical_json(value).map(|json| format!("{:x}", Sha256::digest(json.as_bytes())))
}
