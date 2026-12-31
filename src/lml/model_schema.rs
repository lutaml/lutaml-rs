//! Lowering of an external runtime-neutral `model_schema.json` into LML model
//! documents and executable codecs.
//!
//! The ceradoc multi-runtime schema (`schema/model_schema.json`, issue #106)
//! describes generated typed models per serialization layer:
//!
//! ```json
//! {
//!   "version": 1,
//!   "layers": [{
//!     "id": "core", "wire_key": "type", "discriminator_attr": "type",
//!     "prefix": "Core", "root": "DocumentElement",
//!     "classes": {
//!       "Abbreviation": [
//!         {"name": "id", "kind": "scalar", "scalar": "string",
//!          "model_wire": null, "collection": false, "render_nil": false}
//!       ]
//!     },
//!     "default_wire": {"Abbreviation": {"type": "Abbreviation"}}
//!   }]
//! }
//! ```
//!
//! [`ModelSchema::lower_layer`] lowers one layer into an [`LmlDocument`] and
//! an executable [`LmlRuntime`] with [`ModelCodec`] instances for every class.
//! The mapping is:
//!
//! * `scalar` attributes become LML builtin attributes (`string`, `integer`,
//!   `boolean`); `collection: true` becomes an unbounded cardinality;
//! * `model` attributes reference the `model_wire` class (nested models and
//!   collections);
//! * `passthrough` and `poly_scalar` attributes become the LML `hash` builtin,
//!   carrying arbitrary neutral JSON values exactly (a `poly_scalar` value is
//!   either a scalar string or a discriminated model object, and travels as
//!   raw JSON);
//! * `poly` attributes lower to a model attribute whose mapping rule carries
//!   `discriminator` + `polymorphic_map`; the executable KV plan dispatches
//!   each child object by the layer's `wire_key` (`type` / `model`) against
//!   every class in the layer;
//! * the layer `wire_key` becomes a synthetic discriminator attribute (when
//!   no schema attribute already uses that name) whose default is the class's
//!   discriminator value (`default_wire[class][wire_key]` or the class name),
//!   so emitted objects carry `"type": "<Class>"` / `"model": "<Class>"`;
//! * `default_wire` entries become declared defaults (`null`, scalars and
//!   empty collections), reproducing the default-constructed wire;
//! * `render_nil: true` becomes the LML `render_nil` attribute property;
//! * `wire_name` becomes an explicit `mapping key_value` rename.
//!
//! Validation uses the same lowered codecs: [`LoweredLayer::validate_json`]
//! and [`LoweredLayer::validate_value`] hydrate and validate an instance, and
//! [`LoweredLayer::to_graph_schema`] projects the same classes and attributes
//! into an [`InstanceGraph`](crate::graph::InstanceGraph) [`GraphSchema`].

use super::document::{
    LmlAttribute, LmlCardinality, LmlDocument, LmlLiteral, LmlMappingRule, LmlSerializationMapping,
    LmlUmlClass,
};
use super::error::{LmlError, LmlResult};
use super::executable::{ModelCodec, ModelInstance};
use super::runtime::LmlRuntime;
use crate::contracts::BuiltinType;
use crate::graph::{AttributeSpec, GraphSchema, ModelSpec};
use crate::value::Value;
use serde_json::Value as Json;
use std::collections::BTreeMap;

/// A parsed external `model_schema.json` document.
#[derive(Clone, Debug, PartialEq)]
pub struct ModelSchema {
    pub version: u64,
    pub layers: Vec<ModelSchemaLayer>,
}

/// One serialization layer of the external model schema.
#[derive(Clone, Debug, PartialEq)]
pub struct ModelSchemaLayer {
    pub id: String,
    pub wire_key: Option<String>,
    pub discriminator_attr: Option<String>,
    pub prefix: Option<String>,
    pub root: Option<String>,
    pub classes: Vec<ModelClassSchema>,
    pub default_wire: BTreeMap<String, Json>,
}

/// One model class declaration in a layer.
#[derive(Clone, Debug, PartialEq)]
pub struct ModelClassSchema {
    pub name: String,
    pub attributes: Vec<ModelAttributeSchema>,
}

/// One attribute declaration in a class.
#[derive(Clone, Debug, PartialEq)]
pub struct ModelAttributeSchema {
    pub name: String,
    pub kind: ModelAttributeKind,
    pub scalar: Option<String>,
    pub model_wire: Option<String>,
    pub collection: bool,
    pub render_nil: bool,
    pub wire_name: Option<String>,
}

/// The attribute kinds the external schema declares.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModelAttributeKind {
    Scalar,
    Model,
    Poly,
    PolyScalar,
    Passthrough,
}

impl ModelAttributeKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Scalar => "scalar",
            Self::Model => "model",
            Self::Poly => "poly",
            Self::PolyScalar => "poly_scalar",
            Self::Passthrough => "passthrough",
        }
    }
}

impl ModelSchema {
    /// Parse and validate an external `model_schema.json` text.
    pub fn parse_json(input: &str) -> LmlResult<Self> {
        let root = Value::parse_json(input)
            .map_err(|error| LmlError::invalid(format!("invalid model schema JSON: {error}")))?;
        Self::from_value(&root)
    }

    /// Parse from a neutral value.
    pub fn from_value(root: &Value) -> LmlResult<Self> {
        let object = root
            .as_object()
            .ok_or_else(|| LmlError::invalid("model schema must be a JSON object"))?;
        let version = match object.get("version") {
            Some(Value::Number(text)) => text.parse::<u64>().map_err(|_| {
                LmlError::invalid(format!("unsupported model schema version {text}"))
            })?,
            Some(other) => {
                return Err(LmlError::invalid(format!(
                    "unsupported model schema version {}",
                    other.to_json_string()
                )))
            }
            None => return Err(LmlError::invalid("model schema requires a version")),
        };
        if version != 1 {
            return Err(LmlError::invalid(format!(
                "unsupported model schema version {version}; expected 1"
            )));
        }
        let layers = object
            .get("layers")
            .and_then(Value::as_array)
            .ok_or_else(|| LmlError::invalid("model schema requires a layers array"))?;
        let mut parsed = Vec::with_capacity(layers.len());
        for layer in layers {
            parsed.push(parse_layer(layer)?);
        }
        let mut ids = std::collections::BTreeSet::new();
        for layer in &parsed {
            if !ids.insert(layer.id.clone()) {
                return Err(LmlError::invalid(format!(
                    "duplicate model schema layer id {:?}",
                    layer.id
                )));
            }
        }
        Ok(Self {
            version,
            layers: parsed,
        })
    }

    pub fn layer_ids(&self) -> Vec<&str> {
        self.layers.iter().map(|layer| layer.id.as_str()).collect()
    }

    pub fn layer(&self, id: &str) -> Option<&ModelSchemaLayer> {
        self.layers.iter().find(|layer| layer.id == id)
    }

    /// Lower a named layer into an executable LML runtime with unmodified
    /// schema class names.
    pub fn lower_layer(&self, id: &str) -> LmlResult<LoweredLayer> {
        self.lower_layer_with_prefix(id, None)
    }

    /// Lower a named layer prefixing every class name with the layer's
    /// schema `prefix` (for combining layers in one runtime).
    pub fn lower_layer_prefixed(&self, id: &str) -> LmlResult<LoweredLayer> {
        let layer = self
            .layer(id)
            .ok_or_else(|| LmlError::invalid(format!("unknown model schema layer {id:?}")))?;
        let prefix = layer.prefix.clone();
        self.lower_layer_with_prefix(id, prefix.as_deref())
    }

    /// Lower a named layer with an optional class-name prefix. Model-wire
    /// references and polymorphic cases follow the prefixed names; the wire
    /// discriminator values stay those of the schema.
    pub fn lower_layer_with_prefix(
        &self,
        id: &str,
        prefix: Option<&str>,
    ) -> LmlResult<LoweredLayer> {
        let layer = self
            .layer(id)
            .ok_or_else(|| LmlError::invalid(format!("unknown model schema layer {id:?}")))?;
        layer.lower(prefix)
    }
}

fn parse_layer(value: &Value) -> LmlResult<ModelSchemaLayer> {
    let object = value
        .as_object()
        .ok_or_else(|| LmlError::invalid("model schema layer must be an object"))?;
    let id = object
        .get("id")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .ok_or_else(|| LmlError::invalid("model schema layer requires an id"))?
        .to_string();
    let optional = |key: &str| -> LmlResult<Option<String>> {
        match object.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(text)) if text.is_empty() => Ok(None),
            Some(Value::String(text)) => Ok(Some(text.clone())),
            Some(_) => Err(LmlError::invalid(format!(
                "model schema layer {id}: {key} must be a string or null"
            ))),
        }
    };
    let wire_key = optional("wire_key")?;
    let discriminator_attr = optional("discriminator_attr")?;
    let prefix = optional("prefix")?;
    let root = optional("root")?;
    let classes_object = object
        .get("classes")
        .and_then(Value::as_object)
        .ok_or_else(|| {
            LmlError::invalid(format!(
                "model schema layer {id}: classes must be an object"
            ))
        })?;
    let mut classes = Vec::with_capacity(classes_object.len());
    for (name, attributes) in classes_object.iter() {
        let attributes = attributes.as_array().ok_or_else(|| {
            LmlError::invalid(format!(
                "model schema layer {id}: class {name} must declare an attribute array"
            ))
        })?;
        let mut parsed = Vec::with_capacity(attributes.len());
        for attribute in attributes {
            parsed.push(parse_attribute(&id, name, attribute)?);
        }
        classes.push(ModelClassSchema {
            name: name.to_string(),
            attributes: parsed,
        });
    }
    let mut default_wire = BTreeMap::new();
    if let Some(wires) = object.get("default_wire") {
        let wires = wires.as_object().ok_or_else(|| {
            LmlError::invalid(format!(
                "model schema layer {id}: default_wire must be an object"
            ))
        })?;
        for (class, wire) in wires.iter() {
            if wire.as_object().is_none() {
                return Err(LmlError::invalid(format!(
                    "model schema layer {id}: default_wire {class} must be an object"
                )));
            }
            default_wire.insert(class.to_string(), wire.to_serde_json());
        }
    }
    Ok(ModelSchemaLayer {
        id,
        wire_key,
        discriminator_attr,
        prefix,
        root,
        classes,
        default_wire,
    })
}

fn parse_attribute(layer: &str, class: &str, value: &Value) -> LmlResult<ModelAttributeSchema> {
    let object = value.as_object().ok_or_else(|| {
        LmlError::invalid(format!(
            "model schema layer {layer}: class {class} attribute must be an object"
        ))
    })?;
    let name = object
        .get("name")
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty())
        .ok_or_else(|| {
            LmlError::invalid(format!(
                "model schema layer {layer}: class {class} attribute requires a name"
            ))
        })?
        .to_string();
    let kind = match object.get("kind").and_then(Value::as_str) {
        Some("scalar") => ModelAttributeKind::Scalar,
        Some("model") => ModelAttributeKind::Model,
        Some("poly") => ModelAttributeKind::Poly,
        Some("poly_scalar") => ModelAttributeKind::PolyScalar,
        Some("passthrough") => ModelAttributeKind::Passthrough,
        Some(other) => {
            return Err(LmlError::invalid(format!(
                "model schema layer {layer}: class {class} attribute {name}: unknown kind {other:?}"
            )))
        }
        None => {
            return Err(LmlError::invalid(format!(
                "model schema layer {layer}: class {class} attribute {name}: missing kind"
            )))
        }
    };
    let scalar = match object.get("scalar") {
        None | Some(Value::Null) => None,
        Some(Value::String(text)) => Some(text.clone()),
        Some(_) => {
            return Err(LmlError::invalid(format!(
                "model schema layer {layer}: class {class} attribute {name}: scalar must be a string or null"
            )))
        }
    };
    let model_wire = match object.get("model_wire") {
        None | Some(Value::Null) => None,
        Some(Value::String(text)) => Some(text.clone()),
        Some(_) => {
            return Err(LmlError::invalid(format!(
                "model schema layer {layer}: class {class} attribute {name}: model_wire must be a string or null"
            )))
        }
    };
    let bool_of = |key: &str| -> LmlResult<bool> {
        match object.get(key) {
            None | Some(Value::Null) => Ok(false),
            Some(Value::Bool(flag)) => Ok(*flag),
            Some(_) => Err(LmlError::invalid(format!(
                "model schema layer {layer}: class {class} attribute {name}: {key} must be a boolean"
            ))),
        }
    };
    let wire_name = match object.get("wire_name") {
        None | Some(Value::Null) => None,
        Some(Value::String(text)) => Some(text.clone()),
        Some(_) => {
            return Err(LmlError::invalid(format!(
                "model schema layer {layer}: class {class} attribute {name}: wire_name must be a string or null"
            )))
        }
    };
    let collection = bool_of("collection")?;
    let render_nil = bool_of("render_nil")?;
    Ok(ModelAttributeSchema {
        name,
        kind,
        scalar,
        model_wire,
        collection,
        render_nil,
        wire_name,
    })
}

/// A lowered layer: the LML document graph plus its executable runtime.
#[derive(Clone, Debug)]
pub struct LoweredLayer {
    layer_id: String,
    wire_key: Option<String>,
    discriminator_attr: Option<String>,
    root: Option<String>,
    class_names: Vec<String>,
    poly_attributes: BTreeMap<String, std::collections::BTreeSet<String>>,
    runtime: LmlRuntime,
}

impl LoweredLayer {
    pub fn layer_id(&self) -> &str {
        &self.layer_id
    }

    pub fn wire_key(&self) -> Option<&str> {
        self.wire_key.as_deref()
    }

    pub fn discriminator_attr(&self) -> Option<&str> {
        self.discriminator_attr.as_deref()
    }

    /// The lowered schema root class name (prefixed when a prefix was used).
    pub fn root(&self) -> Option<&str> {
        self.root.as_deref()
    }

    pub fn class_names(&self) -> &[String] {
        &self.class_names
    }

    pub fn runtime(&self) -> &LmlRuntime {
        &self.runtime
    }

    pub fn document(&self) -> &LmlDocument {
        self.runtime.document()
    }

    pub fn codec(&self, class_name: &str) -> LmlResult<ModelCodec> {
        self.runtime.codec(class_name)
    }

    /// Hydrate and validate a JSON instance against a lowered class.
    pub fn validate_json(&self, class_name: &str, input: &str) -> LmlResult<ModelInstance> {
        let codec = self.codec(class_name)?;
        let instance = codec.from_json(input)?;
        codec.validate(&instance)?;
        Ok(instance)
    }

    /// Hydrate and validate a neutral value against a lowered class.
    pub fn validate_value(&self, class_name: &str, value: &Value) -> LmlResult<ModelInstance> {
        let codec = self.codec(class_name)?;
        let instance = codec.from_value(value)?;
        codec.validate(&instance)?;
        Ok(instance)
    }

    /// Project the same lowered classes and attributes into an instance-graph
    /// schema: scalars keep their builtin type, model attributes keep their
    /// child model, and polymorphic / passthrough attributes become `any`.
    pub fn to_graph_schema(&self) -> GraphSchema {
        let mut schema = GraphSchema::new();
        for class_name in &self.class_names {
            let Some(class) = self.runtime.class(class_name) else {
                continue;
            };
            let mut spec = ModelSpec::new(class_name.clone())
                .class_name(class_name.clone())
                .local_name(class_name.clone());
            let poly = self.poly_attributes.get(class_name);
            for attribute in &class.attributes {
                let is_poly = poly.is_some_and(|names| names.contains(&attribute.name));
                let attribute_spec = if is_poly {
                    AttributeSpec::any(class_name.as_str(), attribute.name.as_str())
                } else {
                    match &attribute.resolved_type {
                        super::runtime::CompiledTypeRef::Builtin(name) if name == "hash" => {
                            AttributeSpec::any(class_name.as_str(), attribute.name.as_str())
                        }
                        super::runtime::CompiledTypeRef::Builtin(name) => {
                            let builtin = match name.as_str() {
                                "integer" => BuiltinType::Integer,
                                "boolean" => BuiltinType::Boolean,
                                "float" => BuiltinType::Float,
                                _ => BuiltinType::String,
                            };
                            AttributeSpec::builtin(
                                class_name.as_str(),
                                attribute.name.as_str(),
                                builtin,
                            )
                        }
                        super::runtime::CompiledTypeRef::Model(child) => AttributeSpec::model(
                            class_name.as_str(),
                            attribute.name.as_str(),
                            child.clone(),
                        ),
                        super::runtime::CompiledTypeRef::Collection(inner) => {
                            match inner.as_ref() {
                                super::runtime::CompiledTypeRef::Model(child) => {
                                    AttributeSpec::model(
                                        class_name.as_str(),
                                        attribute.name.as_str(),
                                        child.clone(),
                                    )
                                }
                                super::runtime::CompiledTypeRef::Builtin(name) => {
                                    let builtin = match name.as_str() {
                                        "integer" => BuiltinType::Integer,
                                        "boolean" => BuiltinType::Boolean,
                                        "float" => BuiltinType::Float,
                                        _ => BuiltinType::String,
                                    };
                                    AttributeSpec::builtin(
                                        class_name.as_str(),
                                        attribute.name.as_str(),
                                        builtin,
                                    )
                                }
                                _ => {
                                    AttributeSpec::any(class_name.as_str(), attribute.name.as_str())
                                }
                            }
                        }
                        super::runtime::CompiledTypeRef::Unknown(_) => {
                            AttributeSpec::any(class_name.as_str(), attribute.name.as_str())
                        }
                    }
                };
                let attribute_spec = if attribute.collection {
                    attribute_spec.collection()
                } else {
                    attribute_spec
                };
                spec = spec.attribute(attribute_spec);
            }
            schema = schema.with_model(spec);
        }
        schema
    }
}

impl ModelSchemaLayer {
    /// Lower this layer into an executable LML runtime.
    pub fn lower(&self, prefix: Option<&str>) -> LmlResult<LoweredLayer> {
        let renamed = |name: &str| match prefix {
            Some(prefix) if !prefix.is_empty() => format!("{prefix}{name}"),
            _ => name.to_string(),
        };
        let class_names: Vec<String> = self.classes.iter().map(|c| renamed(&c.name)).collect();
        let known: std::collections::BTreeSet<&str> = self
            .classes
            .iter()
            .map(|class| class.name.as_str())
            .collect();
        let discriminator_value = |class: &ModelClassSchema| -> String {
            self.default_wire
                .get(&class.name)
                .and_then(Json::as_object)
                .and_then(|wire| self.wire_key.as_deref().and_then(|key| wire.get(key)))
                .and_then(Json::as_str)
                .filter(|value| !value.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| class.name.clone())
        };
        // Polymorphic dispatch cases span every class in the layer, keyed by
        // lowered class name and valued by discriminator wire value.
        let mut polymorphic_cases = BTreeMap::new();
        if self.wire_key.is_some() {
            for class in &self.classes {
                polymorphic_cases.insert(renamed(&class.name), discriminator_value(class));
            }
        }
        let fallback_class = class_names.first().cloned();
        let mut poly_attributes: BTreeMap<String, std::collections::BTreeSet<String>> =
            BTreeMap::new();
        let mut classes = Vec::with_capacity(self.classes.len());
        for class in &self.classes {
            let class_name = renamed(&class.name);
            let wire = self.default_wire.get(&class.name).and_then(Json::as_object);
            let mut attributes = Vec::with_capacity(class.attributes.len() + 1);
            let mut rules = Vec::with_capacity(class.attributes.len() + 1);
            let mut has_discriminator_attribute = false;
            let mut poly_names = std::collections::BTreeSet::new();
            for attribute in &class.attributes {
                let type_name = match attribute.kind {
                    ModelAttributeKind::Scalar => {
                        let scalar = attribute
                            .scalar
                            .as_deref()
                            .unwrap_or("string")
                            .to_ascii_lowercase();
                        match scalar.as_str() {
                            "string" | "str" | "integer" | "int" | "boolean" | "bool"
                            | "float" | "date" | "date_time" | "time" => {
                                if scalar == "bool" {
                                    "boolean".to_string()
                                } else if scalar == "int" {
                                    "integer".to_string()
                                } else {
                                    scalar
                                }
                            }
                            other => {
                                return Err(LmlError::invalid(format!(
                                    "model schema layer {}: class {} attribute {}: unsupported scalar type {other:?}",
                                    self.id, class.name, attribute.name
                                )))
                            }
                        }
                    }
                    ModelAttributeKind::Model => {
                        let wire = attribute.model_wire.as_deref().ok_or_else(|| {
                            LmlError::invalid(format!(
                                "model schema layer {}: class {} attribute {}: model attribute requires model_wire",
                                self.id, class.name, attribute.name
                            ))
                        })?;
                        if !known.contains(wire) {
                            return Err(LmlError::invalid(format!(
                                "model schema layer {}: class {} attribute {}: unknown model_wire {wire:?}",
                                self.id, class.name, attribute.name
                            )));
                        }
                        renamed(wire)
                    }
                    ModelAttributeKind::Poly => {
                        if self.wire_key.is_none() {
                            return Err(LmlError::invalid(format!(
                                "model schema layer {}: class {} attribute {}: poly attribute requires a layer wire_key",
                                self.id, class.name, attribute.name
                            )));
                        }
                        fallback_class.clone().ok_or_else(|| {
                            LmlError::invalid(format!(
                                "model schema layer {}: poly attribute {} has no candidate classes",
                                self.id, attribute.name
                            ))
                        })?
                    }
                    ModelAttributeKind::PolyScalar | ModelAttributeKind::Passthrough => {
                        "hash".to_string()
                    }
                };
                let mut lml_attribute = LmlAttribute {
                    name: Some(attribute.name.clone()),
                    visibility: "public".into(),
                    r#type: Some(type_name.clone()),
                    ..Default::default()
                };
                if attribute.collection {
                    lml_attribute.cardinality = Some(LmlCardinality {
                        min: Some("0".into()),
                        max: Some("n".into()),
                    });
                }
                if attribute.render_nil {
                    lml_attribute.properties.push(LmlAttribute {
                        name: Some("render_nil".into()),
                        visibility: "public".into(),
                        r#type: Some("Boolean".into()),
                        value: Some(LmlLiteral(Json::Bool(true))),
                        ..Default::default()
                    });
                }
                if let Some(default) = wire.and_then(|wire| wire.get(&attribute.name)) {
                    let literal = LmlLiteral(default.clone());
                    let inferred = literal.inferred_type();
                    lml_attribute.properties.push(LmlAttribute {
                        name: Some("default".into()),
                        visibility: "public".into(),
                        r#type: Some(inferred),
                        value: Some(literal),
                        ..Default::default()
                    });
                }
                attributes.push(lml_attribute);
                let wire_name = attribute
                    .wire_name
                    .clone()
                    .unwrap_or_else(|| attribute.name.clone());
                let mut rule = LmlMappingRule {
                    kind: Some("map".into()),
                    wire: Some(wire_name),
                    field: Some(attribute.name.clone()),
                    ..Default::default()
                };
                if attribute.kind == ModelAttributeKind::Poly {
                    rule.discriminator = self.wire_key.clone();
                    rule.polymorphic_map = polymorphic_cases.clone();
                    poly_names.insert(attribute.name.clone());
                }
                rules.push(rule);
                if self.wire_key.as_deref() == Some(attribute.name.as_str()) {
                    has_discriminator_attribute = true;
                }
            }
            // Synthetic discriminator attribute: structured wire JSON carries
            // the class name under the layer's wire key (`type` / `model`).
            if let (Some(wire_key), false) = (self.wire_key.as_deref(), has_discriminator_attribute)
            {
                let value = discriminator_value(class);
                let discriminator_attribute = LmlAttribute {
                    name: Some(wire_key.to_string()),
                    visibility: "public".into(),
                    r#type: Some("string".into()),
                    properties: vec![LmlAttribute {
                        name: Some("default".into()),
                        visibility: "public".into(),
                        r#type: Some("String".into()),
                        value: Some(LmlLiteral(Json::String(value))),
                        ..Default::default()
                    }],
                    ..Default::default()
                };
                attributes.insert(0, discriminator_attribute);
                rules.insert(
                    0,
                    LmlMappingRule {
                        kind: Some("map".into()),
                        wire: Some(wire_key.to_string()),
                        field: Some(wire_key.to_string()),
                        ..Default::default()
                    },
                );
            }
            let mapping = LmlSerializationMapping {
                format: Some("key_value".into()),
                target: Some(class_name.clone()),
                rules,
                ..Default::default()
            };
            if !poly_names.is_empty() {
                poly_attributes.insert(class_name.clone(), poly_names);
            }
            classes.push(LmlUmlClass {
                name: Some(class_name),
                visibility: "public".into(),
                attributes,
                serialization_mappings: vec![mapping],
                ..Default::default()
            });
        }
        let document = LmlDocument {
            name: Some(self.id.clone()),
            classes,
            ..Default::default()
        };
        let runtime = LmlRuntime::from_document(document);
        Ok(LoweredLayer {
            layer_id: self.id.clone(),
            wire_key: self.wire_key.clone(),
            discriminator_attr: self.discriminator_attr.clone(),
            root: self.root.as_deref().map(renamed),
            class_names,
            poly_attributes,
            runtime,
        })
    }
}
