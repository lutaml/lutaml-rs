//! Conversions between the crate's neutral document value and lane-native
//! data models. Conversion is structural only — parsing and serialization
//! remain in the lane crates.

#[cfg(any(feature = "yaml", feature = "toml"))]
use crate::value::{ObjectMap, Value};

#[cfg(feature = "toml")]
fn is_toml_integer_lexeme(text: &str) -> bool {
    let digits = text.strip_prefix('-').unwrap_or(text);
    !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit())
}

#[cfg(any(feature = "yaml", feature = "toml"))]
pub type ConvertResult<T> = Result<T, String>;

#[cfg(any(feature = "yaml", feature = "toml"))]
fn float_text(value: f64) -> ConvertResult<String> {
    if !value.is_finite() {
        return Err("non-finite float is not representable in the neutral value".into());
    }
    if value == 0.0 && value.is_sign_negative() {
        return Ok("-0.0".into());
    }
    let text = format!("{value:?}");
    Ok(text)
}

#[cfg(feature = "yaml")]
pub fn from_yeptris(value: &yeptris::Value) -> ConvertResult<Value> {
    use yeptris::Value as Y;
    Ok(match value {
        Y::Null => Value::Null,
        Y::Bool(flag) => Value::Bool(*flag),
        Y::Number(number) => match number {
            yeptris::Number::I64(number) => Value::Number(number.to_string()),
            yeptris::Number::U64(number) => Value::Number(number.to_string()),
            yeptris::Number::F64(number) => Value::Number(float_text(*number)?),
        },
        Y::String(text) => Value::String(text.clone()),
        Y::Sequence(items) => Value::Array(
            items
                .iter()
                .map(from_yeptris)
                .collect::<ConvertResult<Vec<_>>>()?,
        ),
        Y::Mapping(mapping) => {
            let mut object = ObjectMap::new();
            for (key, value) in &mapping.0 {
                let key = match key {
                    Y::String(text) => text.clone(),
                    Y::Number(yeptris::Number::I64(number)) => number.to_string(),
                    Y::Number(yeptris::Number::U64(number)) => number.to_string(),
                    Y::Bool(flag) => flag.to_string(),
                    Y::Null => String::new(),
                    _ => {
                        return Err("yaml mapping key must be a scalar".into());
                    }
                };
                object.insert(key, from_yeptris(value)?);
            }
            Value::Object(object)
        }
        Y::Tagged(tagged) => from_yeptris(&tagged.value)?,
    })
}

#[cfg(feature = "yaml")]
pub fn to_yeptris(value: &Value) -> ConvertResult<yeptris::Value> {
    use yeptris::Value as Y;
    Ok(match value {
        Value::Null => Y::Null,
        Value::Bool(flag) => Y::Bool(*flag),
        Value::Number(number) => {
            if let Ok(parsed) = number.parse::<i64>() {
                Y::Number(yeptris::Number::I64(parsed))
            } else if let Ok(parsed) = number.parse::<u64>() {
                Y::Number(yeptris::Number::U64(parsed))
            } else {
                let parsed: f64 = number
                    .parse()
                    .map_err(|_| format!("number {number} is not representable in yaml"))?;
                if !parsed.is_finite() {
                    return Err(format!("number {number} is not finite"));
                }
                Y::Number(yeptris::Number::F64(parsed))
            }
        }
        Value::String(text) => Y::String(text.clone()),
        Value::Array(items) => Y::Sequence(
            items
                .iter()
                .map(to_yeptris)
                .collect::<ConvertResult<Vec<_>>>()?,
        ),
        Value::Object(object) => {
            let mut mapping = yeptris::Mapping::new();
            for (key, value) in object.entries() {
                mapping.insert(Y::String(key.clone()), to_yeptris(value)?);
            }
            Y::Mapping(mapping)
        }
    })
}

#[cfg(feature = "toml")]
pub fn from_teptris(value: &teptris::Value) -> ConvertResult<Value> {
    use teptris::Value as T;
    Ok(match value {
        T::String(text) => Value::String(text.clone()),
        T::Integer(number) => Value::Number(number.to_string()),
        T::Float(number) => Value::Number(float_text(*number)?),
        T::RawNumber(lexeme) => Value::Number(lexeme.clone()),
        T::Boolean(flag) => Value::Bool(*flag),
        T::Datetime(datetime) => Value::String(datetime.to_string()),
        T::Array(items) => Value::Array(
            items
                .iter()
                .map(from_teptris)
                .collect::<ConvertResult<Vec<_>>>()?,
        ),
        T::Table(table) => {
            let mut object = ObjectMap::new();
            for (key, value) in table.iter() {
                object.insert(key.to_owned(), from_teptris(value)?);
            }
            Value::Object(object)
        }
    })
}

#[cfg(feature = "toml")]
pub fn to_teptris(value: &Value) -> ConvertResult<teptris::Value> {
    use teptris::Value as T;
    Ok(match value {
        Value::Null => return Err("toml does not represent null".into()),
        Value::Bool(flag) => T::Boolean(*flag),
        Value::Number(number) => {
            if let Ok(parsed) = number.parse::<i64>() {
                T::Integer(parsed)
            } else if let Some(bigdecimal) = crate::values::facets::ruby_bigdecimal_lexeme(number) {
                T::RawNumber(bigdecimal)
            } else if number.contains(['.', 'e', 'E']) {
                let parsed: f64 = number
                    .parse()
                    .map_err(|_| format!("toml float {number} is not representable"))?;
                if !parsed.is_finite() {
                    return Err(format!("toml float {number} must be finite"));
                }
                T::Float(parsed)
            } else if is_toml_integer_lexeme(number) {
                T::RawNumber(number.clone())
            } else {
                return Err(format!(
                    "toml integer {number} is outside the signed 64-bit range"
                ));
            }
        }
        Value::String(text) => T::String(text.clone()),
        Value::Array(items) => T::Array(
            items
                .iter()
                .map(to_teptris)
                .collect::<ConvertResult<Vec<_>>>()?,
        ),
        Value::Object(object) => {
            let mut entries = Vec::with_capacity(object.len());
            for (key, value) in object.entries() {
                entries.push((key.clone(), to_teptris(value)?));
            }
            T::Table(teptris::Table::from_entries(entries))
        }
    })
}

#[cfg(feature = "yaml")]
pub fn yeptris_to_neutral(value: &yeptris::Value) -> ConvertResult<Value> {
    from_yeptris(value)
}

#[cfg(feature = "toml")]
pub fn teptris_to_neutral(value: &teptris::Value) -> ConvertResult<Value> {
    from_teptris(value)
}

#[cfg(not(any(feature = "yaml", feature = "toml")))]
#[allow(dead_code)]
fn _convert_module_anchor() {}
