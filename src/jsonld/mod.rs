//! JSON-LD adapter over the RDF linked-data transform.
//!
//! Ruby's JSON-LD adapter routes parsing and generation through the configured
//! JSON adapter. The Rust contract keeps the same JSON value shapes and uses
//! [`crate::json_options`] for generation options.

use crate::json_options::JsonGeneratorOptions;
use crate::rdf::{self, RdfError, RdfModel};
use serde_json::Value;
use std::fmt;

/// Named JSON-LD failures.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JsonLdError {
    Parse(String),
    Generate(String),
    Transform(RdfError),
}

impl fmt::Display for JsonLdError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Parse(message) | Self::Generate(message) => f.write_str(message),
            Self::Transform(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for JsonLdError {}

impl From<RdfError> for JsonLdError {
    fn from(error: RdfError) -> Self {
        Self::Transform(error)
    }
}

/// Parses a JSON-LD document through the JSON parser.
pub fn parse(input: &str) -> Result<Value, JsonLdError> {
    serde_json::from_str(input).map_err(|error| JsonLdError::Parse(error.to_string()))
}

/// Generates compact JSON-LD bytes with the default generator options.
pub fn generate(value: &Value) -> Result<String, JsonLdError> {
    generate_with_options(value, &JsonGeneratorOptions::default())
}

/// Generates JSON-LD bytes with Ruby-compatible JSON generator options
/// (`pretty: true` selects `JSON.pretty_generate` defaults).
pub fn generate_with_options(
    value: &Value,
    options: &JsonGeneratorOptions,
) -> Result<String, JsonLdError> {
    options
        .generate(value)
        .map_err(|error| JsonLdError::Generate(error.to_string()))
}

/// Builds the JSON-LD resource or `@graph` document for one model.
pub fn model_to_data(instance: &Value, model: &RdfModel) -> Result<Value, JsonLdError> {
    Ok(rdf::model_to_data(instance, model)?)
}

/// Extracts the model attributes from a JSON-LD resource or graph.
pub fn data_to_model(data: &Value, model: &RdfModel) -> Value {
    rdf::data_to_model(data, model)
}

/// Parses JSON-LD text and extracts the mapped model attributes.
pub fn from_jsonld(input: &str, model: &RdfModel) -> Result<Value, JsonLdError> {
    Ok(data_to_model(&parse(input)?, model))
}

/// Serializes one model as JSON-LD.
pub fn to_jsonld(
    instance: &Value,
    model: &RdfModel,
    options: &JsonGeneratorOptions,
) -> Result<String, JsonLdError> {
    generate_with_options(&model_to_data(instance, model)?, options)
}

/// The JSON-LD adapter shape: a parsed JSON-LD payload ready for generation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Adapter {
    pub attributes: Value,
}

impl Adapter {
    pub fn new(attributes: Value) -> Self {
        Self { attributes }
    }

    pub fn parse(input: &str) -> Result<Self, JsonLdError> {
        Ok(Self::new(parse(input)?))
    }

    pub fn to_jsonld(&self, options: &JsonGeneratorOptions) -> Result<String, JsonLdError> {
        generate_with_options(&self.attributes, options)
    }
}
