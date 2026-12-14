//! TOML value conversion used by generated static models.
use crate::contracts::*;
use serde_json::Value;
use teptris::{Table, Value as Toml};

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
    from_toml(value).map_err(|e| invalid(id, "/input", e))
}

#[doc(hidden)]
pub fn dump(input: &str, id: &str) -> ContractResult<String> {
    let value = serde_json::from_str(input).map_err(|e| invalid(id, "/output", e))?;
    let table = to_toml(value).map_err(|e| invalid(id, "/output", e))?;
    teptris::dump(&table).map_err(|e| invalid(id, "/output", e))
}

fn from_toml(value: Toml) -> Result<Value, &'static str> {
    Ok(match value {
        Toml::String(s) => Value::String(s),
        Toml::Integer(n) => Value::Number(n.into()),
        Toml::Float(n) => Value::Number(
            serde_json::Number::from_f64(n).ok_or("non-finite TOML floats are unsupported")?,
        ),
        Toml::Boolean(b) => Value::Bool(b),
        Toml::Datetime(_) => return Err("native TOML datetime values are unsupported"),
        Toml::Array(items) => {
            Value::Array(items.into_iter().map(from_toml).collect::<Result<_, _>>()?)
        }
        Toml::Table(table) => Value::Object(
            table
                .into_entries()
                .into_iter()
                .map(|(key, value)| from_toml(value).map(|value| (key, value)))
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
