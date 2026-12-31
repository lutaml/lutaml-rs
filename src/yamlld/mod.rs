//! YAML-LD adapter over the RDF linked-data transform.
//!
//! Ruby's YAML-LD adapter uses YAML safe loading (disallowed class tags and
//! syntax errors raise) and YAML dump for generation. The Rust adapter uses
//! the LML YAML tree parser (single document, anchors and tags refused) and
//! the YAML serializer, so it is available in generator builds.

use crate::rdf::{self, RdfError, RdfModel};
use serde_json::Value;
use std::fmt;

/// Named YAML-LD failures.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum YamlLdError {
    Parse(String),
    Generate(String),
    Transform(RdfError),
}

impl fmt::Display for YamlLdError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Parse(message) | Self::Generate(message) => f.write_str(message),
            Self::Transform(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for YamlLdError {}

impl From<RdfError> for YamlLdError {
    fn from(error: RdfError) -> Self {
        Self::Transform(error)
    }
}

fn node_to_value(node: &crate::lml::Node) -> Value {
    match node {
        crate::lml::Node::Null => Value::Null,
        crate::lml::Node::Bool(flag) => Value::Bool(*flag),
        crate::lml::Node::Number(number) => Value::Number(number.clone()),
        crate::lml::Node::String(text) => Value::String(text.clone()),
        crate::lml::Node::Array(items) => Value::Array(items.iter().map(node_to_value).collect()),
        crate::lml::Node::Object(entries) => Value::Object(
            entries
                .iter()
                .map(|(key, value)| (key.clone(), node_to_value(value)))
                .collect(),
        ),
    }
}

fn value_to_yaml(value: &Value) -> Result<serde_yaml::Value, YamlLdError> {
    Ok(match value {
        Value::Null => serde_yaml::Value::Null,
        Value::Bool(flag) => serde_yaml::Value::Bool(*flag),
        Value::Number(number) => serde_yaml::from_str(&number.to_string())
            .map_err(|error| YamlLdError::Generate(error.to_string()))?,
        Value::String(text) => serde_yaml::Value::String(text.clone()),
        Value::Array(items) => {
            serde_yaml::Value::Sequence(items.iter().map(value_to_yaml).collect::<Result<_, _>>()?)
        }
        Value::Object(map) => {
            let mut mapping = serde_yaml::Mapping::new();
            for (key, item) in map {
                mapping.insert(serde_yaml::Value::String(key.clone()), value_to_yaml(item)?);
            }
            serde_yaml::Value::Mapping(mapping)
        }
    })
}

/// Parses one YAML-LD document through strict YAML safe loading.
pub fn parse(input: &str) -> Result<Value, YamlLdError> {
    let node = crate::lml::tree::parse(input.as_bytes(), crate::contracts::InputFormat::Yaml)
        .map_err(|error| YamlLdError::Parse(error.to_string()))?;
    Ok(node_to_value(&node))
}

/// Generates a YAML-LD document (Psych-style `---` document start).
pub fn generate(value: &Value) -> Result<String, YamlLdError> {
    let yaml = value_to_yaml(value)?;
    let mut text =
        serde_yaml::to_string(&yaml).map_err(|error| YamlLdError::Generate(error.to_string()))?;
    if !text.starts_with("---") {
        text.insert_str(0, "---\n");
    }
    Ok(text)
}

/// Builds the YAML-LD document value for one model.
pub fn model_to_data(instance: &Value, model: &RdfModel) -> Result<Value, YamlLdError> {
    Ok(rdf::model_to_data(instance, model)?)
}

/// Extracts the model attributes from a YAML-LD resource or graph.
pub fn data_to_model(data: &Value, model: &RdfModel) -> Value {
    rdf::data_to_model(data, model)
}

/// Parses YAML-LD text and extracts the mapped model attributes.
pub fn from_yamlld(input: &str, model: &RdfModel) -> Result<Value, YamlLdError> {
    Ok(data_to_model(&parse(input)?, model))
}

/// Serializes one model as YAML-LD.
pub fn to_yamlld(instance: &Value, model: &RdfModel) -> Result<String, YamlLdError> {
    generate(&model_to_data(instance, model)?)
}

/// The YAML-LD adapter shape, mirroring `Lutaml::YamlLd::Adapter`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Adapter {
    pub attributes: Value,
}

impl Adapter {
    pub fn new(attributes: Value) -> Self {
        Self { attributes }
    }

    pub fn parse(input: &str) -> Result<Self, YamlLdError> {
        Ok(Self::new(parse(input)?))
    }

    pub fn to_yamlld(&self) -> Result<String, YamlLdError> {
        generate(&self.attributes)
    }
}
