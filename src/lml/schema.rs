//! JSON Schema and YAML Schema generation for native LML documents.
//!
//! Mirrors the Ruby `Lutaml::Lml::LoadedModel#to_json_schema` /
//! `#to_yaml_schema` path (which compiles the LML document and delegates to
//! `Lutaml::Model::Schema::JsonSchema` / `YamlSchema` and the shared
//! `Generator` classes) for the declarative LML subset:
//!
//! - classes, data types and enums (including package members),
//! - attributes with primitive types, model references, collection
//!   cardinality, defaults and descriptions,
//! - anonymous enum definitions synthesized from `values { ... }` sets,
//! - recursive references through a shared `$defs` map.
//!
//! The schema dialect, root document shape (`$schema`, `$id`, `description`,
//! `$ref`, `$defs`), definition shape (`type`, `additionalProperties`,
//! `properties`), property shapes (nullable primitive type lists, array
//! `items`, `$ref` references, `default` / `enum` constraints) and root
//! inference match the Ruby generator, including its omission of a top-level
//! `required` list and its treatment of `title` (accepted, not emitted).
//!
//! Unsupported constructs are refused by name (see [`REFUSAL_ENUM_FROM_TABLE`]
//! and [`REFUSAL_DEFAULT_VALUE`]) rather than approximated.

#![allow(clippy::result_large_err)] // LmlError is the public structured error record.

use super::document::*;
use super::error::{LmlError, LmlResult};
use super::runtime::LmlRuntime;
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};

/// The `$schema` URI emitted by the Ruby JSON/YAML schema generators.
pub const JSON_SCHEMA_DIALECT: &str = "https://json-schema.org/draft/2020-12/schema";

/// Refusal: enum `from_table` expansion needs an artifact table.
pub const REFUSAL_ENUM_FROM_TABLE: &str = "schema/unsupported_enum_from_table";
/// Refusal: a declared default literal cannot be cast for the attribute type.
pub const REFUSAL_DEFAULT_VALUE: &str = "schema/unsupported_default_value";

/// Options accepted by schema generation, matching the Ruby generator
/// keywords (`id`, `title`, `description`, `pretty`). `title` is accepted for
/// signature parity and ignored, as the Ruby `BaseSchema` does not emit it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SchemaOptions {
    pub id: Option<String>,
    pub title: Option<String>,
    pub description: Option<String>,
    pub pretty: bool,
}

impl LmlRuntime {
    /// Generate the JSON Schema for the default root.
    pub fn to_json_schema(&self) -> LmlResult<String> {
        self.to_json_schema_with(None, &SchemaOptions::default())
    }

    /// Generate the JSON Schema for a named root.
    pub fn to_json_schema_for(&self, root: &str) -> LmlResult<String> {
        self.to_json_schema_with(Some(root), &SchemaOptions::default())
    }

    /// Generate the JSON Schema with an explicit root and options.
    pub fn to_json_schema_with(
        &self,
        root: Option<&str>,
        options: &SchemaOptions,
    ) -> LmlResult<String> {
        let value = self.schema_value(root, options)?;
        if options.pretty {
            serde_json::to_string_pretty(&value)
        } else {
            serde_json::to_string(&value)
        }
        .map_err(|error| LmlError::invalid(format!("cannot serialize JSON schema: {error}")))
    }

    /// Generate the YAML Schema for the default root.
    pub fn to_yaml_schema(&self) -> LmlResult<String> {
        self.to_yaml_schema_with(None, &SchemaOptions::default())
    }

    /// Generate the YAML Schema for a named root.
    pub fn to_yaml_schema_for(&self, root: &str) -> LmlResult<String> {
        self.to_yaml_schema_with(Some(root), &SchemaOptions::default())
    }

    /// Generate the YAML Schema with an explicit root and options.
    pub fn to_yaml_schema_with(
        &self,
        root: Option<&str>,
        options: &SchemaOptions,
    ) -> LmlResult<String> {
        let value = self.schema_value(root, options)?;
        let body = serde_yaml::to_string(&value)
            .map_err(|error| LmlError::invalid(format!("cannot serialize YAML schema: {error}")))?;
        let body = body.strip_prefix("---\n").unwrap_or(&body);
        let mut output = String::from("%YAML 1.1\n---\n");
        output.push_str(body);
        if !output.ends_with('\n') {
            output.push('\n');
        }
        Ok(output)
    }

    /// Build the schema as a JSON value (shared by the JSON and YAML
    /// serializers and useful for structural comparisons).
    pub fn schema_value(&self, root: Option<&str>, options: &SchemaOptions) -> LmlResult<Value> {
        let registry = build_registry(self.document())?;
        let root_index = select_root(&registry, root)?;
        let root_type = &registry.types[root_index];
        let mut order = Vec::new();
        let mut seen = BTreeSet::new();
        collect_definitions(&registry, &root_type.name, &mut order, &mut seen);
        let mut definitions = Map::new();
        for name in &order {
            if let Some(ty) = registry.get(name) {
                definitions.insert(ty.def_name.clone(), definition_value(ty, &registry)?);
            }
        }
        let mut document = Map::new();
        document.insert("$schema".into(), Value::String(JSON_SCHEMA_DIALECT.into()));
        if let Some(id) = &options.id {
            document.insert("$id".into(), Value::String(id.clone()));
        }
        if let Some(description) = &options.description {
            document.insert("description".into(), Value::String(description.clone()));
        }
        document.insert(
            "$ref".into(),
            Value::String(format!("#/$defs/{}", root_type.def_name)),
        );
        document.insert("$defs".into(), Value::Object(definitions));
        Ok(Value::Object(document))
    }
}

#[derive(Clone, Debug)]
struct SchemaType {
    name: String,
    def_name: String,
    description: Option<String>,
    attributes: Vec<SchemaAttribute>,
}

#[derive(Clone, Debug)]
struct SchemaAttribute {
    name: String,
    description: Option<String>,
    target: String,
    collection: bool,
    default_present: bool,
    default: Option<LmlLiteral>,
    enum_values: Option<Vec<String>>,
}

struct TypeRegistry {
    types: Vec<SchemaType>,
    index: BTreeMap<String, usize>,
}

impl TypeRegistry {
    fn new() -> Self {
        Self {
            types: Vec::new(),
            index: BTreeMap::new(),
        }
    }

    fn contains(&self, name: &str) -> bool {
        self.index.contains_key(name)
    }

    fn get(&self, name: &str) -> Option<&SchemaType> {
        self.index.get(name).map(|&index| &self.types[index])
    }

    /// Insert or replace a type; replacing keeps the original position, the
    /// same order-preserving behavior as a Ruby Hash assignment.
    fn upsert(&mut self, ty: SchemaType) {
        if let Some(&index) = self.index.get(&ty.name) {
            self.types[index] = ty;
        } else {
            self.index.insert(ty.name.clone(), self.types.len());
            self.types.push(ty);
        }
    }
}

fn build_registry(document: &LmlDocument) -> LmlResult<TypeRegistry> {
    let mut registry = TypeRegistry::new();
    for class in &document.classes {
        add_class_like(
            &mut registry,
            class.name_str(),
            class.definition.clone(),
            &class.attributes,
        )?;
    }
    for enumeration in &document.enums {
        add_enum(&mut registry, enumeration)?;
    }
    for data_type in &document.data_types {
        add_class_like(
            &mut registry,
            data_type.name.as_deref().unwrap_or(""),
            data_type.definition.clone(),
            &data_type.attributes,
        )?;
    }
    for package in &document.packages {
        add_package(&mut registry, package)?;
    }
    Ok(registry)
}

fn add_package(registry: &mut TypeRegistry, package: &LmlPackage) -> LmlResult<()> {
    for class in &package.classes {
        add_class_like(
            registry,
            class.name_str(),
            class.definition.clone(),
            &class.attributes,
        )?;
    }
    for enumeration in &package.enums {
        add_enum(registry, enumeration)?;
    }
    for data_type in &package.data_types {
        add_class_like(
            registry,
            data_type.name.as_deref().unwrap_or(""),
            data_type.definition.clone(),
            &data_type.attributes,
        )?;
    }
    for nested in &package.packages {
        add_package(registry, nested)?;
    }
    Ok(())
}

fn add_class_like(
    registry: &mut TypeRegistry,
    name: &str,
    description: Option<String>,
    attributes: &[LmlAttribute],
) -> LmlResult<()> {
    let mut built = Vec::with_capacity(attributes.len());
    for attribute in attributes {
        let attribute_name = attribute.name_str().to_string();
        let target = if !attribute.value_set.is_empty() {
            let anonymous = anonymous_enum_name(name, &attribute_name);
            if !registry.contains(&anonymous) {
                add_enum_type(registry, &anonymous, None, &attribute.value_set, &[]);
            }
            anonymous
        } else {
            attribute.r#type.clone().unwrap_or_default()
        };
        let (collection, default_present, default) = attribute_defaults(attribute)?;
        built.push(SchemaAttribute {
            name: replace_colons(&attribute_name),
            description: attribute.definition.clone(),
            target,
            collection,
            default_present,
            default,
            enum_values: None,
        });
    }
    registry.upsert(SchemaType {
        name: name.to_string(),
        def_name: replace_colons(name),
        description,
        attributes: built,
    });
    Ok(())
}

fn add_enum(registry: &mut TypeRegistry, enumeration: &LmlEnum) -> LmlResult<()> {
    let name = enumeration.name.as_deref().unwrap_or("");
    if let Some(table) = enumeration.from_table_name.as_deref() {
        return Err(LmlError::validation(format!(
            "enum {name} uses from_table {table:?}; schema generation requires artifact table expansion, which is not supported"
        ))
        .with_code(REFUSAL_ENUM_FROM_TABLE));
    }
    let mut values: Vec<String> = enumeration
        .attributes
        .iter()
        .map(|attribute| attribute.name_str().to_string())
        .filter(|value| !value.is_empty())
        .collect();
    if values.is_empty() {
        for value in &enumeration.values {
            if let Some(item) = value.name.as_deref().filter(|item| !item.is_empty()) {
                if !values.iter().any(|known| known == item) {
                    values.push(item.to_string());
                }
            }
        }
    }
    let member_fields: Vec<String> = enumeration
        .member_fields
        .iter()
        .filter_map(|field| field.name.clone())
        .collect();
    add_enum_type(
        registry,
        name,
        enumeration.definition.clone(),
        &values,
        &member_fields,
    );
    Ok(())
}

fn add_enum_type(
    registry: &mut TypeRegistry,
    name: &str,
    description: Option<String>,
    values: &[String],
    member_fields: &[String],
) {
    let mut attributes = Vec::with_capacity(2 + member_fields.len());
    attributes.push(SchemaAttribute {
        name: "value".into(),
        description: None,
        target: "String".into(),
        collection: false,
        default_present: true,
        default: values.first().map(LmlLiteral::string),
        enum_values: Some(values.to_vec()),
    });
    attributes.push(SchemaAttribute {
        name: "description".into(),
        description: None,
        target: "String".into(),
        collection: false,
        default_present: false,
        default: None,
        enum_values: None,
    });
    for field in member_fields {
        if field.is_empty() {
            continue;
        }
        attributes.push(SchemaAttribute {
            name: replace_colons(field),
            description: None,
            target: "String".into(),
            collection: false,
            default_present: false,
            default: None,
            enum_values: None,
        });
    }
    registry.upsert(SchemaType {
        name: name.to_string(),
        def_name: replace_colons(name),
        description,
        attributes,
    });
}

#[derive(Clone, Copy, Debug)]
enum CardinalityBound {
    Integer(i64),
    Infinity,
}

fn cardinality_error(value: &str) -> LmlError {
    LmlError::validation(format!("Unrecognized cardinality token: {value:?}"))
        .with_code("contract/LML-C04")
}

fn parse_bound(value: Option<&str>) -> LmlResult<Option<CardinalityBound>> {
    let Some(value) = value else {
        return Ok(None);
    };
    if matches!(value, "*" | "n" | "N" | "unbounded") {
        return Ok(Some(CardinalityBound::Infinity));
    }
    if !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit()) {
        return value
            .parse::<i64>()
            .map(|number| Some(CardinalityBound::Integer(number)))
            .map_err(|_| cardinality_error(value));
    }
    Err(cardinality_error(value))
}

/// Compute the Ruby model-compiler attribute options relevant to schema
/// generation: collection flag and default presence/value.
fn attribute_defaults(attribute: &LmlAttribute) -> LmlResult<(bool, bool, Option<LmlLiteral>)> {
    let declared = attribute
        .properties
        .iter()
        .find(|property| property.name_str() == "default")
        .map(|property| property.value.clone().unwrap_or_else(LmlLiteral::null));
    match &attribute.cardinality {
        None => {
            // Ruby adds `default: nil` for attributes declared without a
            // cardinality, so the schema emits `"default": null`.
            Ok((false, true, declared))
        }
        Some(cardinality) => {
            let min = parse_bound(cardinality.min.as_deref())?;
            let max = parse_bound(cardinality.max.as_deref())?;
            let collection = match max {
                Some(CardinalityBound::Infinity) => true,
                Some(CardinalityBound::Integer(value)) => value > 1,
                None => matches!(min, Some(CardinalityBound::Integer(value)) if value > 1),
            };
            let mut default_present = false;
            if !collection && matches!(min, Some(CardinalityBound::Integer(0))) {
                default_present = true;
            }
            if declared.is_some() {
                default_present = true;
            }
            Ok((collection, default_present, declared))
        }
    }
}

fn replace_colons(name: &str) -> String {
    name.replace("::", "_")
}

fn anonymous_enum_name(class_name: &str, attribute_name: &str) -> String {
    let base = class_name.rsplit("::").next().unwrap_or(class_name);
    let attribute_part: String = attribute_name.split('_').map(ruby_capitalize).collect();
    format!("{base}{attribute_part}Values")
}

fn ruby_capitalize(segment: &str) -> String {
    let mut chars = segment.chars();
    match chars.next() {
        None => String::new(),
        Some(first) => {
            let mut out: String = first.to_uppercase().collect();
            out.extend(chars.flat_map(char::to_lowercase));
            out
        }
    }
}

fn select_root(registry: &TypeRegistry, requested: Option<&str>) -> LmlResult<usize> {
    let names: Vec<&str> = registry.types.iter().map(|ty| ty.name.as_str()).collect();
    if let Some(root) = requested {
        return registry.index.get(root).copied().ok_or_else(|| {
            LmlError::invalid(format!(
                "Unknown schema root {root:?}; candidates: {}",
                names.join(", ")
            ))
        });
    }
    let mut referenced: BTreeSet<&str> = BTreeSet::new();
    for ty in &registry.types {
        for attribute in &ty.attributes {
            if registry.contains(&attribute.target) && attribute.target != ty.name {
                referenced.insert(attribute.target.as_str());
            }
        }
    }
    let candidates: Vec<&str> = registry
        .types
        .iter()
        .filter(|ty| !referenced.contains(ty.name.as_str()))
        .map(|ty| ty.name.as_str())
        .collect();
    if candidates.len() == 1 {
        return Ok(registry.index[candidates[0]]);
    }
    if candidates.is_empty() {
        let available = if names.is_empty() {
            "(none)".to_string()
        } else {
            names.join(", ")
        };
        return Err(LmlError::invalid(format!(
            "Specify a schema root; no top-level classes (loaded classes: {available})"
        )));
    }
    Err(LmlError::invalid(format!(
        "Specify a schema root; candidates: {}",
        candidates.join(", ")
    )))
}

fn collect_definitions(
    registry: &TypeRegistry,
    name: &str,
    order: &mut Vec<String>,
    seen: &mut BTreeSet<String>,
) {
    if !seen.insert(name.to_string()) {
        return;
    }
    let Some(ty) = registry.get(name) else {
        return;
    };
    order.push(name.to_string());
    for attribute in &ty.attributes {
        if registry.contains(&attribute.target) {
            collect_definitions(registry, &attribute.target, order, seen);
        }
    }
}

fn definition_value(ty: &SchemaType, registry: &TypeRegistry) -> LmlResult<Value> {
    let mut properties = Map::new();
    for attribute in &ty.attributes {
        properties.insert(attribute.name.clone(), property_value(attribute, registry)?);
    }
    let mut map = Map::new();
    map.insert("type".into(), Value::String("object".into()));
    map.insert("additionalProperties".into(), Value::Bool(false));
    map.insert("properties".into(), Value::Object(properties));
    if let Some(description) = &ty.description {
        map.insert("description".into(), Value::String(description.clone()));
    }
    Ok(Value::Object(map))
}

/// Ruby `ModelCompiler::TYPE_MAP` keys. Those resolve to builtin types even
/// when a compiled class shares the name.
fn is_builtin_lml_type(name: &str) -> bool {
    matches!(
        name,
        "String"
            | "string"
            | "Integer"
            | "integer"
            | "Boolean"
            | "boolean"
            | "Float"
            | "float"
            | "Date"
            | "date_time"
            | "DateTime"
            | "Time"
            | "Uri"
    )
}

fn is_reference_type(name: &str) -> bool {
    name.starts_with("reference:(")
}

fn is_model_reference(name: &str, registry: &TypeRegistry) -> bool {
    !is_builtin_lml_type(name) && !is_reference_type(name) && registry.contains(name)
}

/// Ruby `Property#get_type` over the resolved LML type mapping: Integer,
/// Boolean and Float become JSON numbers/booleans; every other scalar
/// (including Date, Time, Uri and unknown names) becomes a string.
fn json_schema_type(name: &str) -> &'static str {
    match name {
        "Integer" | "integer" => "integer",
        "Boolean" | "boolean" => "boolean",
        "Float" | "float" => "number",
        _ => "string",
    }
}

fn property_value(attribute: &SchemaAttribute, registry: &TypeRegistry) -> LmlResult<Value> {
    let mut value = if is_model_reference(&attribute.target, registry) {
        let definition = registry
            .get(&attribute.target)
            .expect("checked by is_model_reference");
        let reference = Value::Object(Map::from_iter([(
            "$ref".to_string(),
            Value::String(format!("#/$defs/{}", definition.def_name)),
        )]));
        if attribute.collection {
            let mut array = Map::new();
            array.insert("type".into(), Value::String("array".into()));
            array.insert("items".into(), reference);
            Value::Object(array)
        } else {
            reference
        }
    } else {
        let json_type = json_schema_type(&attribute.target);
        if attribute.collection {
            let items = primitive_schema(attribute, json_type, false)?;
            let mut array = Map::new();
            array.insert("type".into(), Value::String("array".into()));
            array.insert("items".into(), items);
            Value::Object(array)
        } else {
            primitive_schema(attribute, json_type, true)?
        }
    };
    if let Some(description) = &attribute.description {
        if let Value::Object(map) = &mut value {
            map.insert("description".into(), Value::String(description.clone()));
        }
    }
    Ok(value)
}

fn primitive_schema(
    attribute: &SchemaAttribute,
    json_type: &str,
    include_null: bool,
) -> LmlResult<Value> {
    let ty = if include_null {
        Value::Array(vec![
            Value::String(json_type.to_string()),
            Value::String("null".into()),
        ])
    } else {
        Value::String(json_type.to_string())
    };
    let mut map = Map::new();
    map.insert("type".into(), ty);
    if attribute.default_present {
        map.insert(
            "default".into(),
            cast_default(attribute.default.as_ref(), json_type, &attribute.name)?,
        );
    }
    if let Some(values) = &attribute.enum_values {
        map.insert(
            "enum".into(),
            Value::Array(values.iter().cloned().map(Value::String).collect()),
        );
    }
    Ok(Value::Object(map))
}

fn default_refusal(attribute: &str, value: &Value) -> LmlError {
    let kind = match value {
        Value::Array(_) => "list",
        Value::Object(_) => "map",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Null => "null",
    };
    LmlError::validation(format!(
        "default {kind} value for attribute {attribute:?} cannot be cast for schema generation"
    ))
    .with_code(REFUSAL_DEFAULT_VALUE)
}

fn cast_default(
    literal: Option<&LmlLiteral>,
    json_type: &str,
    attribute: &str,
) -> LmlResult<Value> {
    let Some(literal) = literal else {
        return Ok(Value::Null);
    };
    let raw = literal.as_value();
    match json_type {
        "string" => match raw {
            Value::String(text) => Ok(Value::String(text.clone())),
            Value::Null => Ok(Value::Null),
            Value::Number(number) => Ok(Value::String(number.to_string())),
            Value::Bool(flag) => Ok(Value::String(if *flag { "true" } else { "false" }.into())),
            _ => Err(default_refusal(attribute, raw)),
        },
        "integer" => match raw {
            Value::Number(number) => {
                if let Some(value) = number.as_i64() {
                    Ok(Value::Number(value.into()))
                } else if let Some(value) = number.as_u64() {
                    Ok(Value::Number(value.into()))
                } else if let Some(value) = number.as_f64() {
                    Ok(Value::Number((value.trunc() as i64).into()))
                } else {
                    Err(default_refusal(attribute, raw))
                }
            }
            Value::String(text) => text
                .trim()
                .parse::<i64>()
                .map(|value| Value::Number(value.into()))
                .map_err(|_| default_refusal(attribute, raw)),
            Value::Null => Ok(Value::Null),
            _ => Err(default_refusal(attribute, raw)),
        },
        "number" => match raw {
            Value::Number(number) => number
                .as_f64()
                .and_then(serde_json::Number::from_f64)
                .map(Value::Number)
                .ok_or_else(|| default_refusal(attribute, raw)),
            Value::String(text) => text
                .trim()
                .parse::<f64>()
                .ok()
                .and_then(serde_json::Number::from_f64)
                .map(Value::Number)
                .ok_or_else(|| default_refusal(attribute, raw)),
            Value::Null => Ok(Value::Null),
            _ => Err(default_refusal(attribute, raw)),
        },
        "boolean" => match raw {
            Value::Bool(flag) => Ok(Value::Bool(*flag)),
            Value::String(text) => match text.trim() {
                "true" => Ok(Value::Bool(true)),
                "false" => Ok(Value::Bool(false)),
                _ => Err(default_refusal(attribute, raw)),
            },
            Value::Null => Ok(Value::Null),
            _ => Err(default_refusal(attribute, raw)),
        },
        _ => Ok(Value::String(raw.to_string())),
    }
}
