//! Fixture loading, checksums and structural self-checks.

use crate::ledger::{sha256_hex, FixtureRecord};
use lutaml_rs::value::Value;
use std::path::PathBuf;

pub const EXPRESSIR_KV: &str = "bench/fixtures/expressir_kv.json";
pub const EXPRESSIR_PLAN: &str = "bench/fixtures/expressir_plan.json";
#[cfg(feature = "xml")]
pub const EXPRESSIR_XML: &str = "bench/fixtures/expressir_kv.xml";
pub const PORTABLE_BUNDLE: &str = "bench/fixtures/portable_expressir_bundle.json";
pub const LML_MODELS: &str = "bench/fixtures/lml_models.lml";

pub const ROOT_PLAN: &str = "Expressir::Repository@default";
pub const ROOT_MODEL: &str = "Expressir::Repository";

pub const EXPECTED_EXPRESSIR_NODES: usize = 4657;
pub const EXPECTED_EXPRESSIR_SCHEMAS: usize = 16;
pub const EXPECTED_EXPRESSIR_ENTITIES: usize = 384;
pub const EXPECTED_EXPRESSIR_ATTRIBUTES: usize = 3072;
pub const EXPECTED_PLAN_GRAPH_PLANS: usize = 11;
pub const EXPECTED_LML_CLASSES: usize = 32;
pub const EXPECTED_LML_ENUMS: usize = 8;
pub const EXPECTED_LML_INSTANCES: usize = 96;

pub fn repo_path(relative: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(relative)
}

pub fn load_fixture_text(relative: &'static str) -> Result<(String, FixtureRecord), String> {
    let path = repo_path(relative);
    let bytes =
        std::fs::read(&path).map_err(|error| format!("cannot read fixture {relative}: {error}"))?;
    let record = FixtureRecord {
        path: relative.to_string(),
        bytes: bytes.len(),
        sha256: format!("sha256:{}", sha256_hex(&bytes)),
    };
    let text = String::from_utf8(bytes)
        .map_err(|error| format!("fixture {relative} is not UTF-8: {error}"))?;
    Ok((text, record))
}

#[cfg(feature = "xml")]
pub fn load_fixture_bytes(relative: &'static str) -> Result<(Vec<u8>, FixtureRecord), String> {
    let path = repo_path(relative);
    let bytes =
        std::fs::read(&path).map_err(|error| format!("cannot read fixture {relative}: {error}"))?;
    let record = FixtureRecord {
        path: relative.to_string(),
        bytes: bytes.len(),
        sha256: format!("sha256:{}", sha256_hex(&bytes)),
    };
    Ok((bytes, record))
}

fn field<'a>(value: &'a Value, key: &str, at: &str) -> Result<&'a Value, String> {
    value
        .get(key)
        .ok_or_else(|| format!("{at}.{key}: missing field"))
}

fn array<'a>(value: &'a Value, key: &str, at: &str) -> Result<&'a [Value], String> {
    field(value, key, at)?
        .as_array()
        .ok_or_else(|| format!("{at}.{key}: expected array"))
}

fn string<'a>(value: &'a Value, key: &str, at: &str) -> Result<&'a str, String> {
    field(value, key, at)?
        .as_str()
        .ok_or_else(|| format!("{at}.{key}: expected string"))
}

#[derive(Clone, Copy, Debug)]
pub struct ExpressirCounts {
    pub nodes: usize,
    pub schemas: usize,
    pub entities: usize,
    pub attributes: usize,
}

/// Count the model instances an expressir-shaped repository document must
/// hydrate to, using only the fixture's JSON shape.
pub fn expressir_counts(doc: &Value) -> Result<ExpressirCounts, String> {
    let schemas = array(doc, "schemas", "repository")?;
    let mut counts = ExpressirCounts {
        nodes: 1,
        schemas: schemas.len(),
        entities: 0,
        attributes: 0,
    };
    for (schema_index, schema) in schemas.iter().enumerate() {
        let at = format!("repository.schemas[{schema_index}]");
        string(schema, "name", &at)?;
        counts.nodes += 1;
        for (entity_index, entity) in array(schema, "entities", &at)?.iter().enumerate() {
            let entity_at = format!("{at}.entities[{entity_index}]");
            string(entity, "name", &entity_at)?;
            counts.nodes += 1;
            counts.entities += 1;
            let attributes = array(entity, "attributes", &entity_at)?;
            for attribute in attributes {
                string(attribute, "name", &entity_at)?;
            }
            counts.nodes += attributes.len();
            counts.attributes += attributes.len();
            let where_rules = array(entity, "whereRules", &entity_at)?;
            for rule in where_rules {
                string(rule, "label", &entity_at)?;
            }
            counts.nodes += where_rules.len();
        }
        for (type_index, type_decl) in array(schema, "types", &at)?.iter().enumerate() {
            let type_at = format!("{at}.types[{type_index}]");
            string(type_decl, "name", &type_at)?;
            counts.nodes += 1;
            let where_rules = array(type_decl, "whereRules", &type_at)?;
            for rule in where_rules {
                string(rule, "label", &type_at)?;
            }
            counts.nodes += where_rules.len();
        }
        for function in array(schema, "functions", &at)? {
            string(function, "name", &at)?;
            if function.get("parameters").is_some() {
                let parameters = array(function, "parameters", &at)?;
                if parameters.iter().any(|value| value.as_str().is_none()) {
                    return Err(format!("{at}.functions: parameters must be strings"));
                }
            }
            counts.nodes += 1;
        }
        for procedure in array(schema, "procedures", &at)? {
            string(procedure, "name", &at)?;
            if procedure.get("parameters").is_some() {
                let parameters = array(procedure, "parameters", &at)?;
                if parameters.iter().any(|value| value.as_str().is_none()) {
                    return Err(format!("{at}.procedures: parameters must be strings"));
                }
            }
            counts.nodes += 1;
        }
        for (rule_index, rule) in array(schema, "rules", &at)?.iter().enumerate() {
            let rule_at = format!("{at}.rules[{rule_index}]");
            string(rule, "name", &rule_at)?;
            counts.nodes += 1;
            let where_rules = array(rule, "whereRules", &rule_at)?;
            for where_rule in where_rules {
                string(where_rule, "label", &rule_at)?;
            }
            counts.nodes += where_rules.len();
        }
        for constraint in array(schema, "subtypeConstraints", &at)? {
            string(constraint, "name", &at)?;
            counts.nodes += 1;
        }
        for constant in array(schema, "constants", &at)? {
            string(constant, "name", &at)?;
            counts.nodes += 1;
        }
    }
    Ok(counts)
}

/// Self-check the committed expressir fixture matches the generator's shape.
pub fn validate_expressir_fixture(doc: &Value) -> Result<ExpressirCounts, String> {
    let counts = expressir_counts(doc)?;
    if counts.nodes != EXPECTED_EXPRESSIR_NODES
        || counts.schemas != EXPECTED_EXPRESSIR_SCHEMAS
        || counts.entities != EXPECTED_EXPRESSIR_ENTITIES
        || counts.attributes != EXPECTED_EXPRESSIR_ATTRIBUTES
    {
        return Err(format!(
            "expressir fixture shape drift: nodes={} schemas={} entities={} attributes={}",
            counts.nodes, counts.schemas, counts.entities, counts.attributes
        ));
    }
    let first_schema = &array(doc, "schemas", "repository")?[0];
    if string(first_schema, "name", "schemas[0]")? != "Schema_00" {
        return Err("expressir fixture: first schema name changed".into());
    }
    let first_entity = &array(first_schema, "entities", "schemas[0]")?[0];
    if string(first_entity, "name", "schemas[0].entities[0]")? != "Entity_00_00" {
        return Err("expressir fixture: first entity name changed".into());
    }
    let first_attribute = &array(first_entity, "attributes", "schemas[0].entities[0]")?[0];
    if string(
        first_attribute,
        "name",
        "schemas[0].entities[0].attributes[0]",
    )? != "attr_00_0"
    {
        return Err("expressir fixture: first attribute name changed".into());
    }
    Ok(counts)
}
