//! Ruby `Lutaml::Store::Predicate` parity over neutral record maps.

use super::{StoreError, StoreResult};
use crate::value::{ObjectMap, Value};
use regex::Regex;
use std::cmp::Ordering;

/// A comparand value for ordering predicates: any neutral JSON scalar.
pub type Scalar = Value;

/// One query predicate (`Predicate::*`).
#[derive(Clone, Debug)]
pub enum Predicate {
    Equal {
        field: String,
        value: Value,
    },
    NotEqual {
        field: String,
        value: Value,
    },
    GreaterThan {
        field: String,
        value: Value,
    },
    LessThan {
        field: String,
        value: Value,
    },
    GreaterThanOrEqual {
        field: String,
        value: Value,
    },
    LessThanOrEqual {
        field: String,
        value: Value,
    },
    Between {
        field: String,
        min: Value,
        max: Value,
    },
    NotBetween {
        field: String,
        min: Value,
        max: Value,
    },
    In {
        field: String,
        values: Vec<Value>,
    },
    NotIn {
        field: String,
        values: Vec<Value>,
    },
    Matches {
        field: String,
        pattern: String,
    },
    NotMatches {
        field: String,
        pattern: String,
    },
    Nil {
        field: String,
    },
    NotNil {
        field: String,
    },
}

impl PartialEq for Predicate {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (
                Self::Equal {
                    field: a,
                    value: av,
                },
                Self::Equal {
                    field: b,
                    value: bv,
                },
            ) => a == b && values_equal(av, bv),
            (
                Self::NotEqual {
                    field: a,
                    value: av,
                },
                Self::NotEqual {
                    field: b,
                    value: bv,
                },
            ) => a == b && values_equal(av, bv),
            (
                Self::GreaterThan {
                    field: a,
                    value: av,
                },
                Self::GreaterThan {
                    field: b,
                    value: bv,
                },
            )
            | (
                Self::LessThan {
                    field: a,
                    value: av,
                },
                Self::LessThan {
                    field: b,
                    value: bv,
                },
            )
            | (
                Self::GreaterThanOrEqual {
                    field: a,
                    value: av,
                },
                Self::GreaterThanOrEqual {
                    field: b,
                    value: bv,
                },
            )
            | (
                Self::LessThanOrEqual {
                    field: a,
                    value: av,
                },
                Self::LessThanOrEqual {
                    field: b,
                    value: bv,
                },
            ) => a == b && values_equal(av, bv),
            (
                Self::Between {
                    field: a,
                    min: amin,
                    max: amax,
                },
                Self::Between {
                    field: b,
                    min: bmin,
                    max: bmax,
                },
            )
            | (
                Self::NotBetween {
                    field: a,
                    min: amin,
                    max: amax,
                },
                Self::NotBetween {
                    field: b,
                    min: bmin,
                    max: bmax,
                },
            ) => a == b && values_equal(amin, bmin) && values_equal(amax, bmax),
            (
                Self::In {
                    field: a,
                    values: av,
                },
                Self::In {
                    field: b,
                    values: bv,
                },
            )
            | (
                Self::NotIn {
                    field: a,
                    values: av,
                },
                Self::NotIn {
                    field: b,
                    values: bv,
                },
            ) => {
                a == b && av.len() == bv.len() && av.iter().zip(bv).all(|(x, y)| values_equal(x, y))
            }
            (
                Self::Matches {
                    field: a,
                    pattern: ap,
                },
                Self::Matches {
                    field: b,
                    pattern: bp,
                },
            )
            | (
                Self::NotMatches {
                    field: a,
                    pattern: ap,
                },
                Self::NotMatches {
                    field: b,
                    pattern: bp,
                },
            ) => a == b && ap == bp,
            (Self::Nil { field: a }, Self::Nil { field: b })
            | (Self::NotNil { field: a }, Self::NotNil { field: b }) => a == b,
            _ => false,
        }
    }
}

impl Eq for Predicate {}

impl Predicate {
    pub fn field(&self) -> &str {
        match self {
            Self::Equal { field, .. }
            | Self::NotEqual { field, .. }
            | Self::GreaterThan { field, .. }
            | Self::LessThan { field, .. }
            | Self::GreaterThanOrEqual { field, .. }
            | Self::LessThanOrEqual { field, .. }
            | Self::Between { field, .. }
            | Self::NotBetween { field, .. }
            | Self::In { field, .. }
            | Self::NotIn { field, .. }
            | Self::Matches { field, .. }
            | Self::NotMatches { field, .. }
            | Self::Nil { field }
            | Self::NotNil { field } => field,
        }
    }

    /// Whether every record evaluated against this predicate is a hash-like
    /// map carrying the field (the Rust analogue of Ruby
    /// `hash_evaluable?`).
    pub fn hash_evaluable(&self, record: &Value) -> bool {
        record
            .as_object()
            .is_some_and(|object| object.contains_key(self.field()))
    }

    pub fn matches(&self, record: &Value) -> bool {
        let actual = extract(record, self.field());
        match self {
            Self::Equal { value, .. } => actual
                .as_ref()
                .is_some_and(|actual| values_equal(actual, value)),
            Self::NotEqual { value, .. } => actual
                .as_ref()
                .is_none_or(|actual| !values_equal(actual, value)),
            Self::GreaterThan { value, .. } => actual
                .as_ref()
                .and_then(|actual| compare(actual, value))
                .is_some_and(|ordering| ordering == Ordering::Greater),
            Self::LessThan { value, .. } => actual
                .as_ref()
                .and_then(|actual| compare(actual, value))
                .is_some_and(|ordering| ordering == Ordering::Less),
            Self::GreaterThanOrEqual { value, .. } => actual
                .as_ref()
                .and_then(|actual| compare(actual, value))
                .is_some_and(|ordering| ordering != Ordering::Less),
            Self::LessThanOrEqual { value, .. } => actual
                .as_ref()
                .and_then(|actual| compare(actual, value))
                .is_some_and(|ordering| ordering != Ordering::Greater),
            Self::Between { min, max, .. } => actual
                .as_ref()
                .and_then(|actual| compare(actual, min).zip(compare(actual, max)))
                .is_some_and(|(low, high)| low != Ordering::Less && high != Ordering::Greater),
            Self::NotBetween { min, max, .. } => actual
                .as_ref()
                .and_then(|actual| compare(actual, min).zip(compare(actual, max)))
                .is_some_and(|(low, high)| !(low != Ordering::Less && high != Ordering::Greater)),
            Self::In { values, .. } => actual
                .as_ref()
                .is_some_and(|actual| values.iter().any(|value| values_equal(actual, value))),
            Self::NotIn { values, .. } => actual
                .as_ref()
                .is_some_and(|actual| !values.iter().any(|value| values_equal(actual, value))),
            Self::Matches { pattern, .. } => actual.as_ref().is_some_and(|actual| {
                Regex::new(pattern)
                    .map(|regex| regex.is_match(&value_to_string(actual)))
                    .unwrap_or(false)
            }),
            Self::NotMatches { pattern, .. } => match actual.as_ref() {
                None | Some(Value::Null) => true,
                Some(actual) => Regex::new(pattern)
                    .map(|regex| !regex.is_match(&value_to_string(actual)))
                    .unwrap_or(true),
            },
            Self::Nil { .. } => actual.is_none(),
            Self::NotNil { .. } => actual.is_some(),
        }
    }

    /// The negated predicate (`Predicate::Base#negate`).
    pub fn negate(&self) -> Predicate {
        match self {
            Self::Equal { field, value } => Self::NotEqual {
                field: field.clone(),
                value: value.clone(),
            },
            Self::NotEqual { field, value } => Self::Equal {
                field: field.clone(),
                value: value.clone(),
            },
            Self::GreaterThan { field, value } => Self::LessThanOrEqual {
                field: field.clone(),
                value: value.clone(),
            },
            Self::LessThan { field, value } => Self::GreaterThanOrEqual {
                field: field.clone(),
                value: value.clone(),
            },
            Self::GreaterThanOrEqual { field, value } => Self::LessThan {
                field: field.clone(),
                value: value.clone(),
            },
            Self::LessThanOrEqual { field, value } => Self::GreaterThan {
                field: field.clone(),
                value: value.clone(),
            },
            Self::Between { field, min, max } => Self::NotBetween {
                field: field.clone(),
                min: min.clone(),
                max: max.clone(),
            },
            Self::NotBetween { field, min, max } => Self::Between {
                field: field.clone(),
                min: min.clone(),
                max: max.clone(),
            },
            Self::In { field, values } => Self::NotIn {
                field: field.clone(),
                values: values.clone(),
            },
            Self::NotIn { field, values } => Self::In {
                field: field.clone(),
                values: values.clone(),
            },
            Self::Matches { field, pattern } => Self::NotMatches {
                field: field.clone(),
                pattern: pattern.clone(),
            },
            Self::NotMatches { field, pattern } => Self::Matches {
                field: field.clone(),
                pattern: pattern.clone(),
            },
            Self::Nil { field } => Self::NotNil {
                field: field.clone(),
            },
            Self::NotNil { field } => Self::Nil {
                field: field.clone(),
            },
        }
    }

    // Factory methods mirroring Ruby `Predicate.*`.
    pub fn gt(field: impl Into<String>, value: Value) -> Self {
        Self::GreaterThan {
            field: field.into(),
            value,
        }
    }

    pub fn lt(field: impl Into<String>, value: Value) -> Self {
        Self::LessThan {
            field: field.into(),
            value,
        }
    }

    pub fn gte(field: impl Into<String>, value: Value) -> Self {
        Self::GreaterThanOrEqual {
            field: field.into(),
            value,
        }
    }

    pub fn lte(field: impl Into<String>, value: Value) -> Self {
        Self::LessThanOrEqual {
            field: field.into(),
            value,
        }
    }

    pub fn not(field: impl Into<String>, value: Value) -> Self {
        Self::NotEqual {
            field: field.into(),
            value,
        }
    }

    pub fn matches_pattern(field: impl Into<String>, pattern: &str) -> StoreResult<Self> {
        Regex::new(pattern).map_err(|error| {
            StoreError::Configuration(format!("invalid predicate pattern {pattern:?}: {error}"))
        })?;
        Ok(Self::Matches {
            field: field.into(),
            pattern: pattern.to_string(),
        })
    }

    pub fn nil(field: impl Into<String>) -> Self {
        Self::Nil {
            field: field.into(),
        }
    }

    pub fn not_nil(field: impl Into<String>) -> Self {
        Self::NotNil {
            field: field.into(),
        }
    }

    pub fn equal(field: impl Into<String>, value: Value) -> Self {
        Self::Equal {
            field: field.into(),
            value,
        }
    }

    pub fn between(field: impl Into<String>, min: Value, max: Value) -> Self {
        Self::Between {
            field: field.into(),
            min,
            max,
        }
    }

    pub fn in_values(field: impl Into<String>, values: Vec<Value>) -> Self {
        Self::In {
            field: field.into(),
            values,
        }
    }

    /// Build predicates from a condition map: Array values become membership,
    /// everything else equality (Ruby `build_from_hash`; Ruby `Range`
    /// conditions have no JSON spelling and use [`Predicate::between`]).
    pub fn build_from_hash(conditions: &ObjectMap) -> Vec<Predicate> {
        let mut predicates = Vec::new();
        for (field, value) in conditions.iter() {
            match value {
                Value::Array(items) => predicates.push(Self::In {
                    field: field.to_string(),
                    values: items.clone(),
                }),
                other => predicates.push(Self::Equal {
                    field: field.to_string(),
                    value: other.clone(),
                }),
            }
        }
        predicates
    }
}

fn extract(record: &Value, field: &str) -> Option<Value> {
    let object = record.as_object()?;
    match object.get(field) {
        None | Some(Value::Null) => None,
        Some(value) => Some(value.clone()),
    }
}

pub(crate) fn values_equal(left: &Value, right: &Value) -> bool {
    match (left, right) {
        (Value::Number(a), Value::Number(b)) => {
            if a == b {
                return true;
            }
            match (a.parse::<f64>(), b.parse::<f64>()) {
                (Ok(a), Ok(b)) => a == b,
                _ => false,
            }
        }
        _ => left == right,
    }
}

fn value_to_string(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::Bool(flag) => flag.to_string(),
        Value::Number(text) => text.clone(),
        Value::String(text) => text.clone(),
        other => other.to_json_string(),
    }
}

/// Ruby-style comparison for ordering predicates and query sorting:
/// numbers compare numerically, strings lexicographically, booleans false <
/// true; incomparable pairs return `None`.
pub(crate) fn compare(left: &Value, right: &Value) -> Option<Ordering> {
    match (left, right) {
        (Value::Number(a), Value::Number(b)) => match (a.parse::<f64>(), b.parse::<f64>()) {
            (Ok(a), Ok(b)) => a.partial_cmp(&b),
            _ => Some(a.cmp(b)),
        },
        (Value::String(a), Value::String(b)) => Some(a.cmp(b)),
        (Value::Bool(a), Value::Bool(b)) => Some(a.cmp(b)),
        _ => None,
    }
}
