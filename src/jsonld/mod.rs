//! JSON-LD adapter over the RDF linked-data transform.
//!
//! Ruby's JSON-LD adapter routes parsing and generation through the configured
//! JSON adapter. The Rust contract keeps the same JSON value shapes and uses
//! [`crate::json_options`] for generation options.

use crate::contracts::{ContractError, ErrorReason};
use crate::json_options::JsonGeneratorOptions;
use crate::rdf::{self, RdfError, RdfHostBindings, RdfModel};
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

impl JsonLdError {
    /// The named refusal clause carried by this error, if any.
    pub fn refusal_clause(&self) -> Option<&'static str> {
        match self {
            Self::Transform(error) => error.refusal_clause(),
            Self::Parse(_) | Self::Generate(_) => None,
        }
    }

    /// Converts this JSON-LD failure into the crate's structured contract error.
    pub fn to_contract_error(&self, model_id: &str, location: &str) -> Box<ContractError> {
        match self {
            Self::Transform(error) => error.to_contract_error("jsonld", model_id, location),
            Self::Parse(_) | Self::Generate(_) => Box::new(ContractError {
                reason: ErrorReason::InvalidDocument,
                model_id: Some(model_id.to_owned()),
                attribute: None,
                format: Some("jsonld".to_owned()),
                rule: None,
                location: location.to_owned(),
                klass: Some(model_id.to_owned()),
                detail: Some(self.to_string()),
            }),
        }
    }
}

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

/// Builds the JSON-LD document with trusted host bindings installed.
pub fn model_to_data_with_bindings(
    instance: &Value,
    model: &RdfModel,
    bindings: &RdfHostBindings,
) -> Result<Value, JsonLdError> {
    Ok(rdf::model_to_data_with_bindings(instance, model, bindings)?)
}

/// Extracts the model attributes from a JSON-LD resource or graph.
pub fn data_to_model(data: &Value, model: &RdfModel) -> Value {
    rdf::data_to_model(data, model)
}

/// Parses JSON-LD text and extracts the mapped model attributes.
pub fn from_jsonld(input: &str, model: &RdfModel) -> Result<Value, JsonLdError> {
    Ok(data_to_model(&parse(input)?, model))
}

/// Parses JSON-LD text and extracts the mapped model attributes; `bindings`
/// is accepted for symmetry with the emitter (reading never resolves
/// subjects or member links).
pub fn from_jsonld_with_bindings(
    input: &str,
    model: &RdfModel,
    _bindings: &RdfHostBindings,
) -> Result<Value, JsonLdError> {
    from_jsonld(input, model)
}

/// Serializes one model as JSON-LD.
pub fn to_jsonld(
    instance: &Value,
    model: &RdfModel,
    options: &JsonGeneratorOptions,
) -> Result<String, JsonLdError> {
    generate_with_options(&model_to_data(instance, model)?, options)
}

/// Serializes one model as JSON-LD with trusted host bindings installed.
pub fn to_jsonld_with_bindings(
    instance: &Value,
    model: &RdfModel,
    bindings: &RdfHostBindings,
    options: &JsonGeneratorOptions,
) -> Result<String, JsonLdError> {
    generate_with_options(
        &model_to_data_with_bindings(instance, model, bindings)?,
        options,
    )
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
