//! Ruby `Lutaml::Store::Query` parity: an immutable, chainable query plan over
//! neutral record maps with predicate filtering, multi-field ordering and
//! limit/offset pagination.

use super::predicate::{compare, values_equal, Predicate};
use crate::value::{ObjectMap, Value};
use std::cmp::Ordering;

/// Sort direction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortDirection {
    Asc,
    Desc,
}

impl SortDirection {
    fn flipped(self) -> Self {
        match self {
            Self::Asc => Self::Desc,
            Self::Desc => Self::Asc,
        }
    }
}

/// Sort specification value object (`Query::Order`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Order {
    pub field: String,
    pub direction: SortDirection,
}

impl Order {
    pub fn asc(field: impl Into<String>) -> Self {
        Self {
            field: field.into(),
            direction: SortDirection::Asc,
        }
    }

    pub fn desc(field: impl Into<String>) -> Self {
        Self {
            field: field.into(),
            direction: SortDirection::Desc,
        }
    }
}

/// A source that can enumerate the records of one model, implemented by the
/// in-memory store adapters.
pub trait QuerySource {
    fn records_for(&self, model: &str) -> Vec<Value>;
}

/// An immutable query plan. Every chainable method returns a new query.
#[derive(Clone, Debug, Default)]
pub struct Query {
    model: String,
    predicates: Vec<Predicate>,
    orders: Vec<Order>,
    limit_value: Option<usize>,
    offset_value: Option<usize>,
}

impl Query {
    pub fn new(model: impl Into<String>) -> Self {
        Self {
            model: model.into(),
            ..Default::default()
        }
    }

    pub fn model(&self) -> &str {
        &self.model
    }

    pub fn predicates(&self) -> &[Predicate] {
        &self.predicates
    }

    pub fn orders(&self) -> &[Order] {
        &self.orders
    }

    pub fn limit_value(&self) -> Option<usize> {
        self.limit_value
    }

    pub fn offset_value(&self) -> Option<usize> {
        self.offset_value
    }

    fn chain(
        &self,
        predicates: Vec<Predicate>,
        orders: Vec<Order>,
        limit_value: Option<usize>,
        offset_value: Option<usize>,
    ) -> Self {
        Self {
            model: self.model.clone(),
            predicates,
            orders,
            limit_value,
            offset_value,
        }
    }

    /// Append explicit predicates (Ruby `where(Predicate)`).
    pub fn where_predicate(&self, predicate: Predicate) -> Self {
        let mut predicates = self.predicates.clone();
        predicates.push(predicate);
        self.chain(
            predicates,
            self.orders.clone(),
            self.limit_value,
            self.offset_value,
        )
    }

    /// Append hash conditions: Array values become membership, scalars
    /// equality.
    pub fn where_conditions(&self, conditions: &ObjectMap) -> Self {
        let mut predicates = self.predicates.clone();
        predicates.extend(Predicate::build_from_hash(conditions));
        self.chain(
            predicates,
            self.orders.clone(),
            self.limit_value,
            self.offset_value,
        )
    }

    pub fn where_eq(&self, field: &str, value: Value) -> Self {
        self.where_predicate(Predicate::equal(field, value))
    }

    pub fn where_in(&self, field: &str, values: Vec<Value>) -> Self {
        self.where_predicate(Predicate::in_values(field, values))
    }

    pub fn where_between(&self, field: &str, min: Value, max: Value) -> Self {
        self.where_predicate(Predicate::between(field, min, max))
    }

    /// Append negated hash conditions (Ruby `Query#not`).
    pub fn not_conditions(&self, conditions: &ObjectMap) -> Self {
        let mut predicates = self.predicates.clone();
        predicates.extend(
            Predicate::build_from_hash(conditions)
                .into_iter()
                .map(|predicate| predicate.negate()),
        );
        self.chain(
            predicates,
            self.orders.clone(),
            self.limit_value,
            self.offset_value,
        )
    }

    pub fn not_predicate(&self, predicate: Predicate) -> Self {
        self.where_predicate(predicate.negate())
    }

    pub fn not_eq(&self, field: &str, value: Value) -> Self {
        self.where_predicate(Predicate::equal(field, value).negate())
    }

    pub fn order(&self, order: Order) -> Self {
        let mut orders = self.orders.clone();
        orders.push(order);
        self.chain(
            self.predicates.clone(),
            orders,
            self.limit_value,
            self.offset_value,
        )
    }

    pub fn limit(&self, count: usize) -> Self {
        self.chain(
            self.predicates.clone(),
            self.orders.clone(),
            Some(count),
            self.offset_value,
        )
    }

    pub fn offset(&self, count: usize) -> Self {
        self.chain(
            self.predicates.clone(),
            self.orders.clone(),
            self.limit_value,
            Some(count),
        )
    }

    pub fn reverse_order(&self) -> Self {
        let orders = self
            .orders
            .iter()
            .map(|order| Order {
                field: order.field.clone(),
                direction: order.direction.flipped(),
            })
            .collect();
        self.chain(
            self.predicates.clone(),
            orders,
            self.limit_value,
            self.offset_value,
        )
    }

    /// Filter, sort and paginate a slice of record maps.
    pub fn execute<'a>(&self, records: &'a [Value]) -> Vec<&'a Value> {
        let mut results: Vec<&Value> = records
            .iter()
            .filter(|record| {
                self.predicates
                    .iter()
                    .all(|predicate| predicate.matches(record))
            })
            .collect();
        if !self.orders.is_empty() {
            results.sort_by(|left, right| compare_records(left, right, &self.orders));
        }
        let start = self.offset_value.unwrap_or(0).min(results.len());
        results = results[start..].to_vec();
        if let Some(limit) = self.limit_value {
            results.truncate(limit);
        }
        results
    }

    /// Execute against a model-scoped source.
    pub fn to_a(&self, source: &dyn QuerySource) -> Vec<Value> {
        let records = source.records_for(&self.model);
        self.execute(&records).into_iter().cloned().collect()
    }

    pub fn first(&self, source: &dyn QuerySource) -> Option<Value> {
        let limited = self.chain(
            self.predicates.clone(),
            self.orders.clone(),
            Some(1),
            self.offset_value,
        );
        limited.to_a(source).into_iter().next()
    }

    pub fn last(&self, source: &dyn QuerySource) -> Option<Value> {
        let orders = self
            .orders
            .iter()
            .map(|order| Order {
                field: order.field.clone(),
                direction: order.direction.flipped(),
            })
            .collect();
        let limited = self.chain(self.predicates.clone(), orders, Some(1), self.offset_value);
        limited.to_a(source).into_iter().next()
    }

    pub fn find_by(&self, source: &dyn QuerySource, field: &str, value: Value) -> Option<Value> {
        self.where_eq(field, value).first(source)
    }

    pub fn count(&self, source: &dyn QuerySource) -> usize {
        if self.limit_value.is_some() || self.offset_value.is_some() {
            return self.to_a(source).len();
        }
        let records = source.records_for(&self.model);
        records
            .iter()
            .filter(|record| {
                self.predicates
                    .iter()
                    .all(|predicate| predicate.matches(record))
            })
            .count()
    }

    pub fn exists(&self, source: &dyn QuerySource) -> bool {
        let limited = Query::new(self.model.clone())
            .where_predicates(self.predicates.clone())
            .limit(1);
        !limited.to_a(source).is_empty()
    }

    pub fn is_empty(&self, source: &dyn QuerySource) -> bool {
        !self.exists(source)
    }

    pub fn one(&self, source: &dyn QuerySource) -> bool {
        let limited = Query::new(self.model.clone())
            .where_predicates(self.predicates.clone())
            .limit(2);
        limited.to_a(source).len() == 1
    }

    pub fn many(&self, source: &dyn QuerySource) -> bool {
        let limited = Query::new(self.model.clone())
            .where_predicates(self.predicates.clone())
            .limit(2);
        limited.to_a(source).len() > 1
    }

    fn where_predicates(&self, predicates: Vec<Predicate>) -> Self {
        self.chain(predicates, Vec::new(), None, None)
    }

    /// Values of one field across the results (`pluck(:field)`).
    pub fn pluck(&self, source: &dyn QuerySource, field: &str) -> Vec<Value> {
        self.to_a(source)
            .into_iter()
            .map(|record| field_value(&record, field).unwrap_or(Value::Null))
            .collect()
    }

    /// Values of several fields across the results.
    pub fn pluck_many(&self, source: &dyn QuerySource, fields: &[&str]) -> Vec<Vec<Value>> {
        self.to_a(source)
            .into_iter()
            .map(|record| {
                fields
                    .iter()
                    .map(|field| field_value(&record, field).unwrap_or(Value::Null))
                    .collect()
            })
            .collect()
    }

    /// Distinct values of a field, or distinct records when `field` is None.
    pub fn distinct(&self, source: &dyn QuerySource, field: Option<&str>) -> Vec<Value> {
        let results = self.to_a(source);
        let mut unique = Vec::new();
        for record in results {
            let candidate = match field {
                Some(field) => field_value(&record, field).unwrap_or(Value::Null),
                None => record,
            };
            if !unique.contains(&candidate) {
                unique.push(candidate);
            }
        }
        unique
    }

    pub fn sum(&self, source: &dyn QuerySource, field: &str) -> f64 {
        self.pluck(source, field)
            .iter()
            .filter_map(value_as_f64)
            .sum()
    }

    pub fn average(&self, source: &dyn QuerySource, field: &str) -> f64 {
        let values: Vec<f64> = self
            .pluck(source, field)
            .iter()
            .filter_map(value_as_f64)
            .collect();
        if values.is_empty() {
            return 0.0;
        }
        values.iter().sum::<f64>() / values.len() as f64
    }

    /// The record whose `field` is minimal (Ruby `Query#minimum`: returns the
    /// matching model, not the scalar field value).
    pub fn minimum(&self, source: &dyn QuerySource, field: &str) -> Option<Value> {
        self.to_a(source)
            .into_iter()
            .filter(|record| field_value(record, field).is_some_and(|value| !value.is_null()))
            .min_by(|a, b| {
                let left = field_value(a, field).unwrap_or(Value::Null);
                let right = field_value(b, field).unwrap_or(Value::Null);
                compare(&left, &right).unwrap_or(Ordering::Equal)
            })
    }

    /// The record whose `field` is maximal (Ruby `Query#maximum`: returns the
    /// matching model, not the scalar field value).
    pub fn maximum(&self, source: &dyn QuerySource, field: &str) -> Option<Value> {
        self.to_a(source)
            .into_iter()
            .filter(|record| field_value(record, field).is_some_and(|value| !value.is_null()))
            .max_by(|a, b| {
                let left = field_value(a, field).unwrap_or(Value::Null);
                let right = field_value(b, field).unwrap_or(Value::Null);
                compare(&left, &right).unwrap_or(Ordering::Equal)
            })
    }
}

fn field_value(record: &Value, field: &str) -> Option<Value> {
    record
        .as_object()
        .and_then(|object| object.get(field))
        .cloned()
}

fn value_as_f64(value: &Value) -> Option<f64> {
    match value {
        Value::Number(text) => text.parse().ok(),
        Value::String(text) => text.parse().ok(),
        _ => None,
    }
}

fn compare_records(left: &Value, right: &Value, orders: &[Order]) -> Ordering {
    for order in orders {
        let left_value = field_value(left, &order.field);
        let right_value = field_value(right, &order.field);
        let comparison = compare_sort_values(left_value.as_ref(), right_value.as_ref());
        let comparison = match order.direction {
            SortDirection::Asc => comparison,
            SortDirection::Desc => comparison.reverse(),
        };
        if comparison != Ordering::Equal {
            return comparison;
        }
    }
    Ordering::Equal
}

/// Ruby `Memory#compare_values`: nil sorts after non-nil ascending.
fn compare_sort_values(left: Option<&Value>, right: Option<&Value>) -> Ordering {
    match (left, right) {
        (None | Some(Value::Null), None | Some(Value::Null)) => Ordering::Equal,
        (None | Some(Value::Null), _) => Ordering::Greater,
        (_, None | Some(Value::Null)) => Ordering::Less,
        (Some(a), Some(b)) => {
            if values_equal(a, b) {
                return Ordering::Equal;
            }
            compare(a, b).unwrap_or(Ordering::Equal)
        }
    }
}
