//! Model metadata, attribute keying, and schema registration.

use super::error::{ErrorCode, GraphError};
use crate::contracts::BuiltinType;
use crate::plan::{KvRow, PlanGraph, ScalarType, XmlRowKind};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;

/// Stable node handle. Handles are allocated monotonically and remain valid
/// across mutations; snapshots carry the same ids.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct NodeId(pub u64);

impl NodeId {
    pub fn new(raw: u64) -> Self {
        Self(raw)
    }

    pub fn raw(self) -> u64 {
        self.0
    }
}

impl fmt::Display for NodeId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// A qualified name keyed by `(namespace URI, local name)`. An absent
/// namespace URI means the unqualified form.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct QualifiedName {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace_uri: Option<String>,
    pub local_name: String,
}

impl QualifiedName {
    pub fn new(namespace_uri: Option<String>, local_name: impl Into<String>) -> Self {
        Self {
            namespace_uri,
            local_name: local_name.into(),
        }
    }

    pub fn unqualified(local_name: impl Into<String>) -> Self {
        Self {
            namespace_uri: None,
            local_name: local_name.into(),
        }
    }

    pub fn qualified(namespace_uri: impl Into<String>, local_name: impl Into<String>) -> Self {
        Self {
            namespace_uri: Some(namespace_uri.into()),
            local_name: local_name.into(),
        }
    }
}

/// Attribute slot key `(model id, attribute id)`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct AttributeKey {
    pub model_id: String,
    pub attribute_id: String,
}

impl AttributeKey {
    pub fn new(model_id: impl Into<String>, attribute_id: impl Into<String>) -> Self {
        Self {
            model_id: model_id.into(),
            attribute_id: attribute_id.into(),
        }
    }
}

impl fmt::Display for AttributeKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}#{}", self.model_id, self.attribute_id)
    }
}

/// How operations address an attribute slot: by `(model id, attribute id)`,
/// by its `(namespace URI, local name)` wire name, or by the attribute id
/// resolved against the owning node's model.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "by", rename_all = "snake_case")]
pub enum AttributeSelector {
    Key {
        model_id: String,
        attribute_id: String,
    },
    Id {
        attribute_id: String,
    },
    Name {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        namespace_uri: Option<String>,
        local_name: String,
    },
}

impl AttributeSelector {
    pub fn key(model_id: impl Into<String>, attribute_id: impl Into<String>) -> Self {
        Self::Key {
            model_id: model_id.into(),
            attribute_id: attribute_id.into(),
        }
    }

    pub fn id(attribute_id: impl Into<String>) -> Self {
        Self::Id {
            attribute_id: attribute_id.into(),
        }
    }

    pub fn name(local_name: impl Into<String>) -> Self {
        Self::Name {
            namespace_uri: None,
            local_name: local_name.into(),
        }
    }

    pub fn qualified_name(namespace_uri: impl Into<String>, local_name: impl Into<String>) -> Self {
        Self::Name {
            namespace_uri: Some(namespace_uri.into()),
            local_name: local_name.into(),
        }
    }

    /// The explicit `(model id, attribute id)` key, when the selector names one.
    pub fn attribute_key(&self, node_model_id: &str) -> Option<AttributeKey> {
        match self {
            Self::Key {
                model_id,
                attribute_id,
            } => Some(AttributeKey::new(model_id.clone(), attribute_id.clone())),
            Self::Id { attribute_id } => Some(AttributeKey::new(
                node_model_id.to_owned(),
                attribute_id.clone(),
            )),
            Self::Name { .. } => None,
        }
    }

    pub fn qualified_name_key(&self) -> Option<QualifiedName> {
        match self {
            Self::Name {
                namespace_uri,
                local_name,
            } => Some(QualifiedName {
                namespace_uri: namespace_uri.clone(),
                local_name: local_name.clone(),
            }),
            _ => None,
        }
    }
}

/// The cast/validation family of an attribute.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AttributeType {
    Builtin { name: BuiltinType },
    Model { model_id: String },
    Any,
}

impl AttributeType {
    pub fn builtin(name: BuiltinType) -> Self {
        Self::Builtin { name }
    }

    pub fn model(model_id: impl Into<String>) -> Self {
        Self::Model {
            model_id: model_id.into(),
        }
    }

    pub fn any() -> Self {
        Self::Any
    }
}

/// One declared attribute of a model.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttributeSpec {
    pub model_id: String,
    pub attribute_id: String,
    pub name: QualifiedName,
    #[serde(rename = "type")]
    pub value_type: AttributeType,
    #[serde(default)]
    pub collection: bool,
    #[serde(default)]
    pub required: bool,
}

impl AttributeSpec {
    pub fn new(
        model_id: impl Into<String>,
        attribute_id: impl Into<String>,
        value_type: AttributeType,
    ) -> Self {
        let attribute_id = attribute_id.into();
        Self {
            model_id: model_id.into(),
            name: QualifiedName::unqualified(attribute_id.clone()),
            attribute_id,
            value_type,
            collection: false,
            required: false,
        }
    }

    pub fn builtin(
        model_id: impl Into<String>,
        attribute_id: impl Into<String>,
        builtin: BuiltinType,
    ) -> Self {
        Self::new(model_id, attribute_id, AttributeType::builtin(builtin))
    }

    pub fn model(
        model_id: impl Into<String>,
        attribute_id: impl Into<String>,
        target_model: impl Into<String>,
    ) -> Self {
        Self::new(model_id, attribute_id, AttributeType::model(target_model))
    }

    pub fn any(model_id: impl Into<String>, attribute_id: impl Into<String>) -> Self {
        Self::new(model_id, attribute_id, AttributeType::Any)
    }

    pub fn with_name(mut self, name: QualifiedName) -> Self {
        self.name = name;
        self
    }

    pub fn collection(mut self) -> Self {
        self.collection = true;
        self
    }

    pub fn required(mut self) -> Self {
        self.required = true;
        self
    }
}

/// A registered model/class: id, optional class name, namespace/local name
/// defaults, and declared attributes in declaration order.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelSpec {
    pub model_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub class_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace_uri: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_name: Option<String>,
    #[serde(default)]
    pub attributes: Vec<AttributeSpec>,
}

impl ModelSpec {
    pub fn new(model_id: impl Into<String>) -> Self {
        Self {
            model_id: model_id.into(),
            class_name: None,
            namespace_uri: None,
            local_name: None,
            attributes: Vec::new(),
        }
    }

    pub fn class_name(mut self, class_name: impl Into<String>) -> Self {
        self.class_name = Some(class_name.into());
        self
    }

    pub fn namespace_uri(mut self, namespace_uri: impl Into<String>) -> Self {
        self.namespace_uri = Some(namespace_uri.into());
        self
    }

    pub fn local_name(mut self, local_name: impl Into<String>) -> Self {
        self.local_name = Some(local_name.into());
        self
    }

    pub fn attribute(mut self, attribute: AttributeSpec) -> Self {
        self.attributes.push(attribute);
        self
    }

    pub fn attribute_by_id(&self, attribute_id: &str) -> Option<&AttributeSpec> {
        self.attributes
            .iter()
            .find(|attribute| attribute.attribute_id == attribute_id)
    }

    pub fn attribute_by_name(&self, name: &QualifiedName) -> Option<&AttributeSpec> {
        self.attributes
            .iter()
            .find(|attribute| &attribute.name == name)
    }

    /// Declared attributes whose local name matches, regardless of namespace.
    pub fn attributes_by_local_name<'a>(
        &'a self,
        local_name: &'a str,
    ) -> impl Iterator<Item = &'a AttributeSpec> + 'a {
        self.attributes
            .iter()
            .filter(move |attribute| attribute.name.local_name == local_name)
    }

    /// The default qualified name for an instance of this model.
    pub fn default_name(&self) -> QualifiedName {
        QualifiedName {
            namespace_uri: self.namespace_uri.clone(),
            local_name: self
                .local_name
                .clone()
                .unwrap_or_else(|| self.model_id.clone()),
        }
    }
}

/// The registered model table shared by graph instances and bindings.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GraphSchema {
    #[serde(default)]
    models: BTreeMap<String, ModelSpec>,
}

impl GraphSchema {
    pub fn new() -> Self {
        Self::default()
    }

    /// Parse a schema document (`{"models": {...}}`) from JSON text.
    pub fn from_json(input: &str) -> Result<Self, GraphError> {
        serde_json::from_str(input)
            .map_err(|error| GraphError::new(ErrorCode::InvalidWire, error.to_string()))
    }

    /// Render the schema as a JSON document.
    pub fn to_json(&self) -> Result<String, GraphError> {
        serde_json::to_string(self)
            .map_err(|error| GraphError::new(ErrorCode::InvalidWire, error.to_string()))
    }

    pub fn with_model(mut self, model: ModelSpec) -> Self {
        self.register(model);
        self
    }

    pub fn register(&mut self, model: ModelSpec) {
        self.models.insert(model.model_id.clone(), model);
    }

    pub fn model(&self, model_id: &str) -> Option<&ModelSpec> {
        self.models.get(model_id)
    }

    pub fn models(&self) -> &BTreeMap<String, ModelSpec> {
        &self.models
    }

    pub fn is_empty(&self) -> bool {
        self.models.is_empty()
    }

    /// Structural schema validation: model ids match their keys, attribute
    /// ids and qualified names are unique per model, and every child model
    /// reference resolves.
    pub fn validate(&self) -> Result<(), GraphError> {
        for (id, model) in &self.models {
            if &model.model_id != id {
                return Err(GraphError::new(
                    ErrorCode::UnknownModel,
                    format!(
                        "model registered as {id} declares model_id {}",
                        model.model_id
                    ),
                ));
            }
            let mut ids = std::collections::BTreeSet::new();
            let mut names = std::collections::BTreeSet::new();
            for attribute in &model.attributes {
                if attribute.model_id != model.model_id {
                    return Err(GraphError::new(
                        ErrorCode::UnknownAttribute,
                        format!(
                            "attribute {} on model {} declares model_id {}",
                            attribute.attribute_id, id, attribute.model_id
                        ),
                    ));
                }
                if !ids.insert(attribute.attribute_id.as_str()) {
                    return Err(GraphError::new(
                        ErrorCode::DuplicateAttribute,
                        format!(
                            "duplicate attribute id {} on model {id}",
                            attribute.attribute_id
                        ),
                    )
                    .with_attribute(attribute.attribute_id.clone()));
                }
                if !names.insert(attribute.name.clone()) {
                    return Err(GraphError::new(
                        ErrorCode::DuplicateAttribute,
                        format!(
                            "duplicate attribute name ({:?}, {}) on model {id}",
                            attribute.name.namespace_uri, attribute.name.local_name
                        ),
                    )
                    .with_attribute(attribute.attribute_id.clone()));
                }
                let missing_model = match &attribute.value_type {
                    AttributeType::Model { model_id } if !self.models.contains_key(model_id) => {
                        Some(model_id)
                    }
                    _ => None,
                };
                if let Some(model_id) = missing_model {
                    return Err(GraphError::new(
                        ErrorCode::UnknownModel,
                        format!(
                            "attribute {} on model {id} targets unknown model {model_id}",
                            attribute.attribute_id
                        ),
                    )
                    .with_attribute(attribute.attribute_id.clone()));
                }
            }
        }
        Ok(())
    }

    /// Project a compiled plan graph into a graph schema. Key-value plans map
    /// rows to scalar/model attributes (custom scalar types become `Any`);
    /// XML plans map declared rows best-effort.
    pub fn from_plan_graph(graph: &PlanGraph) -> Result<Self, GraphError> {
        let mut schema = Self::new();
        for (id, plan) in &graph.plans {
            let mut model = ModelSpec::new(id.clone()).class_name(plan.model.clone());
            if let Some(rows) = plan.kv_rows() {
                for row in rows {
                    let attribute = match row {
                        KvRow::Scalar {
                            wire,
                            attribute,
                            scalar_type,
                            collection,
                            ..
                        } if !attribute.is_empty() => {
                            let value_type = match scalar_type {
                                ScalarType::Builtin(builtin) => {
                                    AttributeType::builtin(builtin.clone())
                                }
                                ScalarType::Custom(_) => AttributeType::Any,
                            };
                            let local = if wire.is_empty() { attribute } else { wire };
                            let mut spec =
                                AttributeSpec::new(id.clone(), attribute.clone(), value_type)
                                    .with_name(QualifiedName::unqualified(local.clone()));
                            spec.collection = *collection;
                            spec
                        }
                        KvRow::Model {
                            wire,
                            attribute,
                            plan: child,
                            collection,
                            scalar_members,
                            ..
                        } if !attribute.is_empty() => {
                            let local = if wire.is_empty() { attribute } else { wire };
                            let mut spec = if scalar_members
                                .as_ref()
                                .is_none_or(|members| members.is_empty())
                            {
                                AttributeSpec::model(id.clone(), attribute.clone(), child.clone())
                            } else {
                                AttributeSpec::any(id.clone(), attribute.clone())
                            }
                            .with_name(QualifiedName::unqualified(local.clone()));
                            spec.collection = *collection;
                            spec
                        }
                        KvRow::ChildMap {
                            wire,
                            attribute,
                            collection,
                            ..
                        } if !attribute.is_empty() => {
                            let local = if wire.is_empty() { attribute } else { wire };
                            let mut spec = AttributeSpec::any(id.clone(), attribute.clone())
                                .with_name(QualifiedName::unqualified(local.clone()));
                            spec.collection = *collection;
                            spec
                        }
                        _ => continue,
                    };
                    model.attributes.push(attribute);
                }
            } else if let Some(rows) = plan.xml_rows() {
                for row in rows {
                    let Some(attribute) = row.attribute.as_ref().filter(|name| !name.is_empty())
                    else {
                        continue;
                    };
                    let local = row
                        .spelling
                        .first()
                        .cloned()
                        .unwrap_or_else(|| attribute.clone());
                    let value_type = match &row.plan {
                        Some(child) => AttributeType::model(child.clone()),
                        None => match &row.value_type {
                            Some(ScalarType::Builtin(builtin)) => {
                                AttributeType::builtin(builtin.clone())
                            }
                            _ => AttributeType::Any,
                        },
                    };
                    let mut spec = AttributeSpec::new(id.clone(), attribute.clone(), value_type)
                        .with_name(QualifiedName::unqualified(local));
                    spec.collection = matches!(
                        row.kind,
                        XmlRowKind::CollectionNative | XmlRowKind::CollectionCb
                    );
                    model.attributes.push(spec);
                }
            }
            schema.register(model);
        }
        // Best-effort projection: XML plans may reference rows whose plans are
        // absent from partial plan graphs; check only declared targets when
        // validating a complete graph. Here we simply ensure key uniqueness.
        Ok(schema)
    }
}
