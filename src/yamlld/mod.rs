//! YAML-LD adapter over the RDF linked-data transform.
//!
//! Ruby's YAML-LD adapter uses YAML safe loading (disallowed class tags and
//! syntax errors raise) and YAML dump for generation. The Rust adapter uses
//! the LML YAML tree parser (single document, anchors and tags refused) and
//! the YAML serializer, so it is available in generator builds.

use crate::contracts::{ContractError, ErrorReason};
use crate::rdf::{self, RdfError, RdfHostBindings, RdfModel};
use serde_json::Value;
use std::fmt;

/// Named YAML-LD failures.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum YamlLdError {
    Parse(String),
    Generate(String),
    Transform(RdfError),
    /// Ruby's `to_yamlld(options)` forwards Psych dump/representation options
    /// (`indentation`, `line_width`, `canonical`, `header`). With the `yaml`
    /// feature the full option matrix re-emits through yeptris `EmitOptions`
    /// (`psych`, raw `line_width`, `canonical`, `header`); non-default options
    /// in generator-only builds and Psych's option validation errors refuse
    /// with the named `format.yamlld.representation-options` clause.
    RepresentationOption(String),
}

impl fmt::Display for YamlLdError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Parse(message) | Self::Generate(message) => f.write_str(message),
            Self::Transform(error) => error.fmt(f),
            Self::RepresentationOption(detail) => f.write_str(&crate::capability::clause_detail(
                &crate::capability::FORMAT_YAMLLD_REPRESENTATION_OPTIONS,
                detail,
            )),
        }
    }
}

impl std::error::Error for YamlLdError {}

impl YamlLdError {
    /// The named refusal clause carried by this error, if any.
    pub fn refusal_clause(&self) -> Option<&'static str> {
        match self {
            Self::RepresentationOption(_) => {
                Some(crate::capability::FORMAT_YAMLLD_REPRESENTATION_OPTIONS.id)
            }
            Self::Transform(error) => error.refusal_clause(),
            Self::Parse(_) | Self::Generate(_) => None,
        }
    }

    /// Converts this YAML-LD failure into the crate's structured contract error.
    pub fn to_contract_error(&self, model_id: &str, location: &str) -> Box<ContractError> {
        match self {
            Self::Transform(error) => error.to_contract_error("yamlld", model_id, location),
            Self::Parse(_) | Self::Generate(_) => Box::new(ContractError {
                reason: ErrorReason::InvalidDocument,
                model_id: Some(model_id.to_owned()),
                attribute: None,
                format: Some("yamlld".to_owned()),
                rule: None,
                location: location.to_owned(),
                klass: Some(model_id.to_owned()),
                detail: Some(self.to_string()),
            }),
            Self::RepresentationOption(_) => Box::new(ContractError {
                reason: ErrorReason::UnsupportedMapping,
                model_id: Some(model_id.to_owned()),
                attribute: None,
                format: Some("yamlld".to_owned()),
                rule: None,
                location: location.to_owned(),
                klass: Some(model_id.to_owned()),
                detail: Some(self.to_string()),
            }),
        }
    }
}

impl From<RdfError> for YamlLdError {
    fn from(error: RdfError) -> Self {
        Self::Transform(error)
    }
}

/// Ruby `YAML.dump` representation options accepted by `to_yamlld(options)`.
///
/// The same option set as [`crate::yaml_options::YamlSerializeOptions`]:
/// with the `yaml` feature `indentation`, `line_width`, `canonical` and
/// `header` re-emit the Psych-styled document through yeptris `EmitOptions`
/// with Psych's scalar styles and folded blocks (see
/// [`crate::yaml_options::YamlSerializeOptions::plan`]); generator-only
/// builds refuse non-default options with the named
/// `format.yamlld.representation-options` clause.
pub type YamlLdOptions = crate::yaml_options::YamlSerializeOptions;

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

#[cfg(not(feature = "yaml"))]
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

/// Generates a YAML-LD document with the default Psych representation layout.
pub fn generate(value: &Value) -> Result<String, YamlLdError> {
    generate_with_options(value, &YamlLdOptions::default())
}

/// Generates a YAML-LD document. Ruby's `to_yamlld(options)` forwards Psych
/// dump/representation options; with the `yaml` feature the full option
/// matrix (indentation, line_width, canonical, header) re-emits through
/// yeptris `EmitOptions`, while generator-only builds refuse non-default
/// options with the named `format.yamlld.representation-options` clause.
pub fn generate_with_options(
    value: &Value,
    options: &YamlLdOptions,
) -> Result<String, YamlLdError> {
    let plan = options
        .plan(value)
        .map_err(|error| YamlLdError::RepresentationOption(error.detail))?;
    #[cfg(feature = "yaml")]
    {
        crate::lanes::yaml_runtime::yaml_psych_dump_with_options(
            value,
            plan.indent,
            plan.line_width,
            plan.canonical,
            plan.header,
            plan.default_layout,
        )
        .map_err(YamlLdError::Generate)
    }
    #[cfg(not(feature = "yaml"))]
    {
        if !plan.default_layout {
            return Err(YamlLdError::RepresentationOption(
                "non-default YAML representation options require the `yaml` feature (yeptris)"
                    .to_owned(),
            ));
        }
        let yaml = value_to_yaml(value)?;
        let mut text = serde_yaml::to_string(&yaml)
            .map_err(|error| YamlLdError::Generate(error.to_string()))?;
        if !text.starts_with("---") {
            text.insert_str(0, "---\n");
        }
        if plan.header {
            text.insert_str(0, "%YAML 1.1\n");
        }
        Ok(text)
    }
}

/// Builds the YAML-LD document value for one model.
pub fn model_to_data(instance: &Value, model: &RdfModel) -> Result<Value, YamlLdError> {
    Ok(rdf::model_to_data(instance, model)?)
}

/// Builds the YAML-LD document value with trusted host bindings installed.
pub fn model_to_data_with_bindings(
    instance: &Value,
    model: &RdfModel,
    bindings: &RdfHostBindings,
) -> Result<Value, YamlLdError> {
    Ok(rdf::model_to_data_with_bindings(instance, model, bindings)?)
}

/// Extracts the model attributes from a YAML-LD resource or graph.
pub fn data_to_model(data: &Value, model: &RdfModel) -> Value {
    rdf::data_to_model(data, model)
}

/// Parses YAML-LD text and extracts the mapped model attributes.
pub fn from_yamlld(input: &str, model: &RdfModel) -> Result<Value, YamlLdError> {
    Ok(data_to_model(&parse(input)?, model))
}

/// Parses YAML-LD text and extracts the mapped model attributes; `bindings`
/// is accepted for symmetry with the emitter (reading never resolves subjects
/// or member links).
pub fn from_yamlld_with_bindings(
    input: &str,
    model: &RdfModel,
    _bindings: &RdfHostBindings,
) -> Result<Value, YamlLdError> {
    from_yamlld(input, model)
}

/// Serializes one model as YAML-LD.
pub fn to_yamlld(instance: &Value, model: &RdfModel) -> Result<String, YamlLdError> {
    generate(&model_to_data(instance, model)?)
}

/// Serializes one model as YAML-LD with trusted host bindings installed.
pub fn to_yamlld_with_bindings(
    instance: &Value,
    model: &RdfModel,
    bindings: &RdfHostBindings,
) -> Result<String, YamlLdError> {
    generate(&model_to_data_with_bindings(instance, model, bindings)?)
}

/// Serializes one model as YAML-LD with explicit representation options.
pub fn to_yamlld_with_options(
    instance: &Value,
    model: &RdfModel,
    options: &YamlLdOptions,
) -> Result<String, YamlLdError> {
    generate_with_options(&model_to_data(instance, model)?, options)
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

    pub fn to_yamlld_with_options(&self, options: &YamlLdOptions) -> Result<String, YamlLdError> {
        generate_with_options(&self.attributes, options)
    }
}
