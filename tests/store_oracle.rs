//! Ruby-generated differential oracle for the portable store subset
//! (`tests/fixtures/store_parity/generate.rb`): protocol digests, storage
//! keys, integrity checks/repair, predicates and chainable queries.

use lutaml_rs::store::adapter::MemoryAdapter;
use lutaml_rs::store::integrity;
use lutaml_rs::store::predicate::Predicate;
use lutaml_rs::store::protocol;
use lutaml_rs::store::query::{Order, Query};
use lutaml_rs::store::registry::StorageKey;
use lutaml_rs::value::Value;
use serde_json::{json, Value as Json};

const FIXTURE: &str = include_str!("fixtures/store_parity/cases.json");

fn fixture() -> Json {
    serde_json::from_str(FIXTURE).unwrap()
}

fn value(json: &Json) -> Value {
    Value::parse_json(&json.to_string()).unwrap()
}

#[test]
fn storage_keys_match_ruby_oracle() {
    let fixture = fixture();
    for case in fixture["storage_keys"].as_array().unwrap() {
        let input = case["input"].as_str().unwrap();
        let key = StorageKey::parse(input);
        assert_eq!(key.class_name, case["class_name"], "{input}: class");
        assert_eq!(key.key_value, case["key_value"], "{input}: key");
        assert_eq!(key.to_string(), case["to_s"], "{input}: string");
    }
}

#[test]
fn protocol_digests_match_ruby_oracle() {
    let fixture = fixture();
    for case in fixture["digests"].as_array().unwrap() {
        let input = value(&case["value"]);
        assert_eq!(
            protocol::digest(&input),
            case["digest"].as_str().unwrap(),
            "digest of {}",
            case["value"]
        );
        let canonical = String::from_utf8(protocol::canonical_bytes(&input)).unwrap();
        assert_eq!(
            canonical,
            case["canonical"].as_str().unwrap(),
            "canonical bytes of {}",
            case["value"]
        );
    }
}

#[test]
fn integrity_checksums_and_repair_match_ruby_oracle() {
    let fixture = fixture();
    let integrity_case = &fixture["integrity"];
    let data = integrity_case["data"].as_str().unwrap();
    for (algorithm, expected) in integrity_case["checksums"].as_object().unwrap() {
        assert_eq!(
            integrity::calculate_checksum(data.as_bytes(), algorithm).unwrap(),
            expected.as_str().unwrap(),
            "checksum {algorithm}"
        );
    }
    for case in integrity_case["repairs"].as_array().unwrap() {
        let corrupted = case["corrupted"].as_str().unwrap();
        let backup = case["backup"].as_str();
        assert_eq!(
            integrity::repair_data(corrupted, backup),
            case["result"].as_str().unwrap(),
            "repair {corrupted:?}"
        );
    }
    for case in integrity_case["validity"].as_array().unwrap() {
        let input = case["input"].as_str().unwrap();
        assert_eq!(
            integrity::valid_data(input),
            case["valid"].as_bool().unwrap(),
            "valid_data {input:?}"
        );
    }
}

fn predicate_from_spec(spec: &Json) -> Predicate {
    let field = spec["field"].as_str().unwrap();
    match spec["kind"].as_str().unwrap() {
        "equal" => Predicate::equal(field, value(&spec["value"])),
        "not_equal" => Predicate::not(field, value(&spec["value"])),
        "greater_than" => Predicate::gt(field, value(&spec["value"])),
        "less_than" => Predicate::lt(field, value(&spec["value"])),
        "greater_than_or_equal" => Predicate::gte(field, value(&spec["value"])),
        "less_than_or_equal" => Predicate::lte(field, value(&spec["value"])),
        "between" => Predicate::between(field, value(&spec["min"]), value(&spec["max"])),
        "not_between" => Predicate::NotBetween {
            field: field.to_owned(),
            min: value(&spec["min"]),
            max: value(&spec["max"]),
        },
        "in" => Predicate::in_values(
            field,
            spec["values"]
                .as_array()
                .unwrap()
                .iter()
                .map(value)
                .collect(),
        ),
        "not_in" => Predicate::NotIn {
            field: field.to_owned(),
            values: spec["values"]
                .as_array()
                .unwrap()
                .iter()
                .map(value)
                .collect(),
        },
        "matches" => Predicate::matches_pattern(field, spec["pattern"].as_str().unwrap()).unwrap(),
        "not_matches" => Predicate::NotMatches {
            field: field.to_owned(),
            pattern: spec["pattern"].as_str().unwrap().to_owned(),
        },
        "nil" => Predicate::nil(field),
        "not_nil" => Predicate::not_nil(field),
        other => panic!("unknown predicate kind {other}"),
    }
}

#[test]
fn predicates_match_ruby_oracle() {
    let fixture = fixture();
    let targets: Vec<Value> = fixture["predicate_targets"]
        .as_array()
        .unwrap()
        .iter()
        .map(value)
        .collect();
    for case in fixture["predicates"].as_array().unwrap() {
        let predicate = predicate_from_spec(&case["spec"]);
        let actual: Vec<bool> = targets
            .iter()
            .map(|target| predicate.matches(target))
            .collect();
        assert_eq!(json!(actual), case["matches"], "predicate {}", case["spec"]);
        let negated = predicate.negate();
        let actual: Vec<bool> = targets
            .iter()
            .map(|target| negated.matches(target))
            .collect();
        assert_eq!(
            json!(actual),
            case["negated_matches"],
            "negated predicate {}",
            case["spec"]
        );
    }
}

fn query_adapter(records: &Json) -> MemoryAdapter {
    let mut adapter = MemoryAdapter::new();
    for record in records.as_array().unwrap() {
        let id = record["id"].as_str().unwrap();
        adapter.set(&format!("Item:{id}"), value(record));
    }
    adapter
}

fn names(records: Vec<Value>) -> Json {
    json!(records
        .into_iter()
        .map(|record| record
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned())
        .collect::<Vec<_>>())
}

fn values_json(values: Vec<Value>) -> Json {
    Json::Array(values.iter().map(Value::to_serde_json).collect())
}

fn record_fields(record: Option<Value>, fields: &[&str]) -> Json {
    match record {
        Some(record) => {
            let mut object = serde_json::Map::new();
            for field in fields {
                object.insert(
                    (*field).to_owned(),
                    record
                        .get(field)
                        .map(Value::to_serde_json)
                        .unwrap_or(Json::Null),
                );
            }
            Json::Object(object)
        }
        None => Json::Null,
    }
}

#[test]
fn queries_match_ruby_oracle() {
    let fixture = fixture();
    let oracle = &fixture["queries"];
    let adapter = query_adapter(&oracle["records"]);
    for case in oracle["cases"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let query = Query::new("Item");
        let actual: Json = match name {
            "where_equal" => names(
                query
                    .where_eq("status", Value::string("published"))
                    .to_a(&adapter),
            ),
            "where_range" => names(
                query
                    .where_between("year", Value::number("2020"), Value::number("2023"))
                    .to_a(&adapter),
            ),
            "where_in" => names(
                query
                    .where_in(
                        "status",
                        vec![Value::string("draft"), Value::string("archived")],
                    )
                    .to_a(&adapter),
            ),
            "chained_where" => names(
                query
                    .where_eq("status", Value::string("published"))
                    .where_between("year", Value::number("2023"), Value::number("2024"))
                    .to_a(&adapter),
            ),
            "where_gt" => names(
                query
                    .where_predicate(Predicate::gt("year", Value::number("2021")))
                    .to_a(&adapter),
            ),
            "not_equal" => names(
                query
                    .not_eq("status", Value::string("published"))
                    .to_a(&adapter),
            ),
            "order_score_desc" => names(query.order(Order::desc("score")).to_a(&adapter)),
            "order_name_asc" => names(query.order(Order::asc("name")).to_a(&adapter)),
            "order_name_desc" => names(query.order(Order::desc("name")).to_a(&adapter)),
            "reverse_order" => names(
                query
                    .order(Order::asc("name"))
                    .reverse_order()
                    .to_a(&adapter),
            ),
            "limit_offset" => names(
                query
                    .order(Order::asc("name"))
                    .limit(2)
                    .offset(1)
                    .to_a(&adapter),
            ),
            "count" => json!(query
                .where_eq("status", Value::string("published"))
                .count(&adapter)),
            "exists" => json!(query
                .where_eq("status", Value::string("published"))
                .exists(&adapter)),
            "empty" => json!(query
                .where_eq("status", Value::string("nonexistent"))
                .is_empty(&adapter)),
            "one" => json!(query.where_eq("name", Value::string("Gamma")).one(&adapter)),
            "many" => json!(query
                .where_eq("status", Value::string("published"))
                .many(&adapter)),
            "first" => json!(query
                .order(Order::asc("name"))
                .first(&adapter)
                .and_then(|record| record.get("name").cloned())
                .map(|value| value.to_serde_json())),
            "last" => json!(query
                .order(Order::asc("name"))
                .last(&adapter)
                .and_then(|record| record.get("name").cloned())
                .map(|value| value.to_serde_json())),
            "find_by" => json!(query
                .find_by(&adapter, "name", Value::string("Beta"))
                .and_then(|record| record.get("name").cloned())
                .map(|value| value.to_serde_json())),
            "find_by_missing" => json!(query
                .find_by(&adapter, "name", Value::string("Missing"))
                .and_then(|record| record.get("name").cloned())
                .map(|value| value.to_serde_json())),
            "pluck" => values_json(query.order(Order::asc("name")).pluck(&adapter, "name")),
            "pluck_pair" => json!(query
                .order(Order::asc("id"))
                .pluck_many(&adapter, &["name", "year"])
                .into_iter()
                .map(|row| Json::Array(row.iter().map(Value::to_serde_json).collect()))
                .collect::<Vec<_>>()),
            "distinct" => values_json(query.distinct(&adapter, Some("status"))),
            "sum" => json!(query.sum(&adapter, "year")),
            "average" => json!(query.average(&adapter, "score")),
            "minimum" => record_fields(query.minimum(&adapter, "year"), &["name", "year"]),
            "maximum" => record_fields(query.maximum(&adapter, "year"), &["name", "year"]),
            other => panic!("unknown query case {other}"),
        };
        let expected = &case["result"];
        if name == "sum" || name == "average" {
            let actual = actual.as_f64().unwrap();
            let expected = expected.as_f64().unwrap();
            assert!(
                (actual - expected).abs() < 1e-9,
                "{name}: {actual} != {expected}"
            );
        } else {
            assert_eq!(&actual, expected, "{name}");
        }
    }
}
