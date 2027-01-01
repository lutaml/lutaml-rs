//! Executable model codecs compiled from the LML document graph.
//!
//! A [`LmlRuntime`] compiles its `CompiledModel` view into executable class
//! plans: inherited attributes are flattened, `mapping xml` and `mapping
//! key_value` declarations compile into wire plans, and named classes expose
//! JSON, YAML, TOML and XML codecs over a dynamic [`ModelInstance`] and
//! [`ModelValue`] representation.

pub(crate) mod toml;
pub(crate) mod xml;

use super::bounds::{scan_xml_shape, BoundError, LmlSecurityBounds};
use super::document::{LmlLiteral, LmlMapping, LmlNamespace, LmlSerializationMapping};
use super::error::{LmlError, LmlErrorKind, LmlResult};
use super::runtime::{CompiledAttribute, CompiledModel, CompiledTypeRef, LmlRuntime};
use crate::contracts::BuiltinType;
use crate::executor::xml::{XmlExecutor, XmlPlanSet};
use crate::executor::{
    cast_builtin, ExecutionError, Executor, FieldValue, HydratedDocument, HydratedModel,
    HydratedValue, ScalarValue,
};
use crate::plan::{
    AbsentAction, ChildMapPath, KvRow, Plan, PlanFormat, PlanGraph, PolymorphicMap, RenderNil,
    ScalarType,
};
use crate::value::{ObjectMap, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::Arc;

/// The wire formats exposed by the executable LML runtime.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ModelFormat {
    Json,
    Yaml,
    Toml,
    Xml,
}

impl ModelFormat {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Json => "json",
            Self::Yaml => "yaml",
            Self::Toml => "toml",
            Self::Xml => "xml",
        }
    }
}

impl fmt::Display for ModelFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A dynamic value in an executable model instance.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ModelValue {
    Null,
    Bool(bool),
    /// A typed scalar lexical value (`string`, `integer`, `date`, ...).
    Text {
        builtin: BuiltinType,
        value: String,
    },
    /// An exact neutral number spelling (unmapped/raw data).
    Number(String),
    List(Vec<ModelValue>),
    Map(BTreeMap<String, ModelValue>),
    Instance(ModelInstance),
}

impl ModelValue {
    pub fn string(value: impl Into<String>) -> Self {
        Self::Text {
            builtin: BuiltinType::String,
            value: value.into(),
        }
    }

    pub fn text(builtin: BuiltinType, value: impl Into<String>) -> Self {
        Self::Text {
            builtin,
            value: value.into(),
        }
    }

    pub fn boolean(value: bool) -> Self {
        Self::Bool(value)
    }

    pub fn integer(value: i64) -> Self {
        Self::Text {
            builtin: BuiltinType::Integer,
            value: value.to_string(),
        }
    }

    pub fn date(value: impl Into<String>) -> Self {
        Self::Text {
            builtin: BuiltinType::Date,
            value: value.into(),
        }
    }

    pub fn list(items: Vec<ModelValue>) -> Self {
        Self::List(items)
    }

    pub fn instance(instance: ModelInstance) -> Self {
        Self::Instance(instance)
    }

    pub fn is_null(&self) -> bool {
        matches!(self, Self::Null)
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::Text { value, .. } | Self::Number(value) => Some(value),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(value) => Some(*value),
            Self::Text {
                builtin: BuiltinType::Boolean,
                value,
            } => match value.to_ascii_lowercase().as_str() {
                "true" | "1" => Some(true),
                "false" | "0" => Some(false),
                _ => None,
            },
            _ => None,
        }
    }

    pub fn as_i64(&self) -> Option<i64> {
        self.as_str().and_then(|text| text.parse().ok())
    }

    pub fn as_f64(&self) -> Option<f64> {
        self.as_str().and_then(|text| text.parse().ok())
    }

    pub fn as_list(&self) -> Option<&[ModelValue]> {
        match self {
            Self::List(items) => Some(items),
            _ => None,
        }
    }

    pub fn as_instance(&self) -> Option<&ModelInstance> {
        match self {
            Self::Instance(instance) => Some(instance),
            _ => None,
        }
    }

    pub fn as_map(&self) -> Option<&BTreeMap<String, ModelValue>> {
        match self {
            Self::Map(map) => Some(map),
            _ => None,
        }
    }

    pub fn builtin(&self) -> Option<&BuiltinType> {
        match self {
            Self::Text { builtin, .. } => Some(builtin),
            _ => None,
        }
    }

    /// Convert to a neutral structural value using attribute names.
    pub fn to_neutral(&self) -> Value {
        match self {
            Self::Null => Value::Null,
            Self::Bool(flag) => Value::Bool(*flag),
            Self::Text { value, .. } => Value::String(value.clone()),
            Self::Number(number) => Value::Number(number.clone()),
            Self::List(items) => Value::Array(items.iter().map(Self::to_neutral).collect()),
            Self::Map(map) => Value::Object(ObjectMap::from_pairs(
                map.iter()
                    .map(|(key, value)| (key.clone(), value.to_neutral())),
            )),
            Self::Instance(instance) => Value::Object(ObjectMap::from_pairs(
                instance
                    .fields
                    .iter()
                    .map(|(key, value)| (key.clone(), value.to_neutral())),
            )),
        }
    }
}

impl From<&str> for ModelValue {
    fn from(value: &str) -> Self {
        Self::string(value)
    }
}

impl From<String> for ModelValue {
    fn from(value: String) -> Self {
        Self::string(value)
    }
}

impl From<bool> for ModelValue {
    fn from(value: bool) -> Self {
        Self::Bool(value)
    }
}

impl From<i64> for ModelValue {
    fn from(value: i64) -> Self {
        Self::integer(value)
    }
}

impl From<f64> for ModelValue {
    fn from(value: f64) -> Self {
        Self::Text {
            builtin: BuiltinType::Float,
            value: crate::values::float_wire(value),
        }
    }
}

impl From<Vec<ModelValue>> for ModelValue {
    fn from(value: Vec<ModelValue>) -> Self {
        Self::List(value)
    }
}

impl From<BTreeMap<String, ModelValue>> for ModelValue {
    fn from(value: BTreeMap<String, ModelValue>) -> Self {
        Self::Map(value)
    }
}

impl From<ModelInstance> for ModelValue {
    fn from(value: ModelInstance) -> Self {
        Self::Instance(value)
    }
}

/// A model instance: a class name and an attribute-name keyed value map.
pub struct ModelInstance {
    class_name: String,
    fields: BTreeMap<String, ModelValue>,
    codec: Option<ModelCodec>,
    content_order: Vec<crate::contracts::ContentToken>,
    namespace_prefixes: BTreeMap<String, String>,
}

impl ModelInstance {
    pub fn new(class_name: impl Into<String>) -> Self {
        Self {
            class_name: class_name.into(),
            fields: BTreeMap::new(),
            codec: None,
            content_order: Vec::new(),
            namespace_prefixes: BTreeMap::new(),
        }
    }

    pub fn from_map(class_name: impl Into<String>, fields: BTreeMap<String, ModelValue>) -> Self {
        Self {
            class_name: class_name.into(),
            fields,
            codec: None,
            content_order: Vec::new(),
            namespace_prefixes: BTreeMap::new(),
        }
    }

    /// Ordered-content tokens for mixed-content XML models.
    pub fn content_order(&self) -> &[crate::contracts::ContentToken] {
        &self.content_order
    }

    pub fn set_content_order(&mut self, order: Vec<crate::contracts::ContentToken>) {
        self.content_order = order;
    }

    pub fn with_content_order(mut self, order: Vec<crate::contracts::ContentToken>) -> Self {
        self.content_order = order;
        self
    }

    /// Namespace prefixes observed on the source XML document (`uri` → prefix).
    pub fn namespace_prefixes(&self) -> &BTreeMap<String, String> {
        &self.namespace_prefixes
    }

    pub fn set_namespace_prefixes(&mut self, prefixes: BTreeMap<String, String>) {
        self.namespace_prefixes = prefixes;
    }

    pub fn class_name(&self) -> &str {
        &self.class_name
    }

    pub fn fields(&self) -> &BTreeMap<String, ModelValue> {
        &self.fields
    }

    pub fn fields_mut(&mut self) -> &mut BTreeMap<String, ModelValue> {
        &mut self.fields
    }

    pub fn into_fields(mut self) -> BTreeMap<String, ModelValue> {
        std::mem::take(&mut self.fields)
    }

    pub fn get(&self, attribute: &str) -> Option<&ModelValue> {
        self.fields.get(attribute)
    }

    /// Alias for [`ModelInstance::get`].
    pub fn field(&self, attribute: &str) -> Option<&ModelValue> {
        self.fields.get(attribute)
    }

    pub fn get_mut(&mut self, attribute: &str) -> Option<&mut ModelValue> {
        self.fields.get_mut(attribute)
    }

    pub fn set(&mut self, attribute: impl Into<String>, value: impl Into<ModelValue>) {
        self.fields.insert(attribute.into(), value.into());
    }

    pub fn remove(&mut self, attribute: &str) -> Option<ModelValue> {
        self.fields.remove(attribute)
    }

    pub fn contains(&self, attribute: &str) -> bool {
        self.fields.contains_key(attribute)
    }

    /// The dynamic value map of this instance (attribute names to values).
    pub fn to_map(&self) -> BTreeMap<String, ModelValue> {
        self.fields.clone()
    }

    /// Alias for [`ModelInstance::to_map`].
    pub fn to_value_map(&self) -> BTreeMap<String, ModelValue> {
        self.fields.clone()
    }

    /// Alias for [`ModelInstance::to_map`].
    pub fn to_hash(&self) -> BTreeMap<String, ModelValue> {
        self.fields.clone()
    }

    /// Alias for [`ModelInstance::to_map`].
    pub fn as_map(&self) -> &BTreeMap<String, ModelValue> {
        &self.fields
    }

    pub fn to_neutral(&self) -> Value {
        Value::Object(ObjectMap::from_pairs(
            self.fields
                .iter()
                .map(|(key, value)| (key.clone(), value.to_neutral())),
        ))
    }

    pub fn codec(&self) -> Option<&ModelCodec> {
        self.codec.as_ref()
    }

    fn attached_codec(&self) -> LmlResult<&ModelCodec> {
        self.codec.as_ref().ok_or_else(|| {
            LmlError::invalid("model instance has no attached codec; use a ModelCodec method")
        })
    }

    pub fn validate(&self) -> LmlResult<()> {
        self.attached_codec()?.validate(self)
    }

    pub fn to_json(&self) -> LmlResult<String> {
        self.attached_codec()?.to_json(self)
    }

    pub fn to_yaml(&self) -> LmlResult<String> {
        self.attached_codec()?.to_yaml(self)
    }

    pub fn to_toml(&self) -> LmlResult<String> {
        self.attached_codec()?.to_toml(self)
    }

    pub fn to_xml(&self) -> LmlResult<String> {
        self.attached_codec()?.to_xml(self)
    }

    pub fn to_value(&self) -> LmlResult<Value> {
        self.attached_codec()?.to_value(self)
    }
}

impl fmt::Debug for ModelInstance {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ModelInstance")
            .field("class_name", &self.class_name)
            .field("fields", &self.fields)
            .finish()
    }
}

enum CloneTemplate {
    Plain(ModelValue),
    Child(usize),
    List(Vec<CloneTemplate>),
    Map(BTreeMap<String, CloneTemplate>),
}

struct ModelCloneTemplate {
    class_name: String,
    codec: Option<ModelCodec>,
    content_order: Vec<crate::contracts::ContentToken>,
    namespace_prefixes: BTreeMap<String, String>,
    fields: BTreeMap<String, CloneTemplate>,
}

fn clone_template<'a>(
    value: &'a ModelValue,
    sources: &mut Vec<&'a ModelInstance>,
) -> CloneTemplate {
    match value {
        ModelValue::Instance(child) => {
            let index = sources.len();
            sources.push(child);
            CloneTemplate::Child(index)
        }
        ModelValue::List(items) => CloneTemplate::List(
            items
                .iter()
                .map(|item| clone_template(item, sources))
                .collect(),
        ),
        ModelValue::Map(map) => CloneTemplate::Map(
            map.iter()
                .map(|(key, value)| (key.clone(), clone_template(value, sources)))
                .collect(),
        ),
        other => CloneTemplate::Plain(other.clone()),
    }
}

fn resolve_clone_template(
    template: CloneTemplate,
    built: &mut [Option<ModelInstance>],
) -> ModelValue {
    match template {
        CloneTemplate::Plain(value) => value,
        CloneTemplate::Child(index) => ModelValue::Instance(
            built[index]
                .take()
                .expect("post-order clone builds children before parents"),
        ),
        CloneTemplate::List(items) => ModelValue::List(
            items
                .into_iter()
                .map(|item| resolve_clone_template(item, built))
                .collect(),
        ),
        CloneTemplate::Map(map) => ModelValue::Map(
            map.into_iter()
                .map(|(key, value)| (key, resolve_clone_template(value, built)))
                .collect(),
        ),
    }
}

// Iterative deep clone: a deeply nested model chain must not consume one
// call-stack frame per level.
impl Clone for ModelInstance {
    fn clone(&self) -> Self {
        let mut sources: Vec<&ModelInstance> = vec![self];
        let mut templates: Vec<ModelCloneTemplate> = Vec::new();
        let mut index = 0;
        while index < sources.len() {
            let source = sources[index];
            let mut fields = BTreeMap::new();
            for (name, value) in &source.fields {
                fields.insert(name.clone(), clone_template(value, &mut sources));
            }
            templates.push(ModelCloneTemplate {
                class_name: source.class_name.clone(),
                codec: source.codec.clone(),
                content_order: source.content_order.clone(),
                namespace_prefixes: source.namespace_prefixes.clone(),
                fields,
            });
            index += 1;
        }
        let mut built: Vec<Option<ModelInstance>> = (0..templates.len()).map(|_| None).collect();
        for (slot, template) in templates.into_iter().enumerate().rev() {
            let fields = template
                .fields
                .into_iter()
                .map(|(name, value)| (name, resolve_clone_template(value, &mut built)))
                .collect();
            built[slot] = Some(ModelInstance {
                class_name: template.class_name,
                fields,
                codec: template.codec,
                content_order: template.content_order,
                namespace_prefixes: template.namespace_prefixes,
            });
        }
        built[0].take().expect("root clone built")
    }
}

// Iterative drop: nested model values are drained onto a heap worklist so a
// deep model chain releases without consuming call-stack frames.
impl Drop for ModelInstance {
    fn drop(&mut self) {
        if self.fields.is_empty() {
            return;
        }
        let fields = std::mem::take(&mut self.fields);
        let mut work: Vec<ModelValue> = fields.into_values().collect();
        while let Some(mut value) = work.pop() {
            match &mut value {
                ModelValue::Instance(instance) => {
                    let inner = std::mem::take(&mut instance.fields);
                    work.extend(inner.into_values());
                }
                ModelValue::List(items) => work.append(items),
                ModelValue::Map(map) => {
                    for (_, child) in std::mem::take(map) {
                        work.push(child);
                    }
                }
                _ => {}
            }
        }
    }
}

impl PartialEq for ModelInstance {
    fn eq(&self, other: &Self) -> bool {
        self.class_name == other.class_name && self.fields == other.fields
    }
}

impl Eq for ModelInstance {}

/// A short public description of one compiled model attribute.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelAttribute {
    pub name: String,
    pub type_name: String,
    pub collection: bool,
    pub required: bool,
    pub values: Vec<String>,
    pub pattern: Option<String>,
    pub render_nil: bool,
}

/// An executable codec for one named LML model class.
#[derive(Clone)]
pub struct ModelCodec {
    set: Arc<ExecutableSet>,
    class: String,
    bounds: LmlSecurityBounds,
}

impl fmt::Debug for ModelCodec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ModelCodec")
            .field("class", &self.class)
            .finish()
    }
}

impl ModelCodec {
    pub fn class_name(&self) -> &str {
        &self.class
    }

    /// The effective grammar security bounds enforced by this codec.
    pub fn bounds(&self) -> &LmlSecurityBounds {
        &self.bounds
    }

    /// Override the grammar security bounds for this codec.
    pub fn with_bounds(mut self, bounds: LmlSecurityBounds) -> Self {
        self.bounds = bounds;
        self
    }

    /// The compiled XML root element name for this class (the explicit
    /// `mapping xml` element or the class name default).
    pub fn xml_root_name(&self) -> Option<String> {
        self.set
            .xml
            .classes
            .get(&self.class)
            .map(|class| class.element.clone())
    }

    pub fn attribute_names(&self) -> Vec<String> {
        self.schema()
            .map(|schema| {
                schema
                    .attributes
                    .iter()
                    .map(|attribute| attribute.name.clone())
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn attribute(&self, name: &str) -> Option<ModelAttribute> {
        let schema = self.schema().ok()?;
        let attribute = schema.attribute(name)?;
        Some(ModelAttribute {
            name: attribute.name.clone(),
            type_name: attribute.type_name(),
            collection: attribute.collection,
            required: attribute.required,
            values: attribute.values.clone(),
            pattern: attribute.pattern.clone(),
            render_nil: attribute.render_nil,
        })
    }

    pub fn new_instance(&self) -> ModelInstance {
        let mut instance = ModelInstance::new(self.class.clone());
        instance.codec = Some(self.clone());
        instance
    }

    fn schema(&self) -> LmlResult<&ClassSchema> {
        self.set
            .classes
            .get(&self.class)
            .ok_or_else(|| LmlError::invalid(format!("unknown model class {}", self.class)))
    }

    /// Construct an instance from a dynamic value map.
    pub fn from_map(&self, map: &BTreeMap<String, ModelValue>) -> LmlResult<ModelInstance> {
        let mut instance = ModelInstance::from_map(self.class.clone(), map.clone());
        instance.codec = Some(self.clone());
        self.normalize(&instance)
    }

    /// Alias for [`ModelCodec::from_map`].
    pub fn from_value_map(&self, map: &BTreeMap<String, ModelValue>) -> LmlResult<ModelInstance> {
        self.from_map(map)
    }

    /// Alias for [`ModelCodec::from_map`] (dynamic value map).
    pub fn from_hash(&self, map: &BTreeMap<String, ModelValue>) -> LmlResult<ModelInstance> {
        self.from_map(map)
    }

    /// The emitted attribute-name keyed dynamic map (after normalization).
    pub fn to_hash(&self, instance: &ModelInstance) -> LmlResult<BTreeMap<String, ModelValue>> {
        Ok(self.normalize(instance)?.into_fields())
    }

    /// Hydrate from a neutral JSON-shaped value using the JSON wire mapping.
    pub fn from_value(&self, value: &Value) -> LmlResult<ModelInstance> {
        check_value_tree(&self.bounds, value)?;
        check_value_walker(&self.bounds, value)?;
        let instance = self.set.hydrate_value(KvFormat::Json, &self.class, value)?;
        self.normalize_instance(instance)
    }

    /// Emit the JSON-shaped neutral value using the JSON wire mapping.
    pub fn to_value(&self, instance: &ModelInstance) -> LmlResult<Value> {
        self.value_for(KvFormat::Json, instance)
    }

    fn value_for(&self, format: KvFormat, instance: &ModelInstance) -> LmlResult<Value> {
        let normalized = self.normalize(instance)?;
        self.set.emit_kv_value(format, &self.class, &normalized)
    }

    pub fn from_json(&self, input: &str) -> LmlResult<ModelInstance> {
        self.bounds.check_input(input)?;
        let value = Value::parse_json(input).map_err(|error| {
            LmlError::new(
                LmlErrorKind::Invalid,
                format!("invalid JSON input: {error}"),
            )
        })?;
        self.from_value(&value)
    }

    pub fn to_json(&self, instance: &ModelInstance) -> LmlResult<String> {
        Ok(self.to_value(instance)?.to_json_string())
    }

    pub fn from_yaml(&self, input: &str) -> LmlResult<ModelInstance> {
        self.bounds.check_input(input)?;
        let node = match crate::lml::yaml::parse_bounded(input.as_bytes(), &self.bounds) {
            Ok(node) => node,
            Err(crate::lml::yaml::YamlError::Bounds(bound)) => return Err(bound.into()),
            Err(crate::lml::yaml::YamlError::Contract(error)) => {
                return Err(LmlError::invalid(format!(
                    "invalid YAML input: {}",
                    error.detail.as_deref().unwrap_or("parse error")
                )))
            }
        };
        let value = node_to_value(&node)?;
        check_value_tree(&self.bounds, &value)?;
        check_value_walker(&self.bounds, &value)?;
        let instance = self
            .set
            .hydrate_value(KvFormat::Yaml, &self.class, &value)?;
        self.normalize_instance(instance)
    }

    pub fn to_yaml(&self, instance: &ModelInstance) -> LmlResult<String> {
        let value = self.value_for(KvFormat::Yaml, instance)?;
        let yaml_value = value_to_yaml(&value);
        serde_yaml::to_string(&yaml_value)
            .map_err(|error| LmlError::invalid(format!("cannot encode YAML: {error}")))
    }

    pub fn from_toml(&self, input: &str) -> LmlResult<ModelInstance> {
        self.bounds.check_input(input)?;
        let value = toml::parse(input)
            .map_err(|error| LmlError::invalid(format!("invalid TOML input: {error}")))?;
        check_value_tree(&self.bounds, &value)?;
        check_value_walker(&self.bounds, &value)?;
        let instance = self
            .set
            .hydrate_value(KvFormat::Toml, &self.class, &value)?;
        self.normalize_instance(instance)
    }

    pub fn to_toml(&self, instance: &ModelInstance) -> LmlResult<String> {
        let value = self.value_for(KvFormat::Toml, instance)?;
        toml::emit(&value)
            .map_err(|error| LmlError::invalid(format!("cannot encode TOML: {error}")))
    }

    pub fn from_xml(&self, input: &str) -> LmlResult<ModelInstance> {
        self.bounds.check_input(input)?;
        // Structural bounds are checked on the XML text before the heap-bounded
        // executor materializes the document tree. The iterative executor does
        // not consume call-stack frames, so `max_tree_depth` (not the recursive
        // walker bound) governs its nesting.
        let shape = scan_xml_shape(input);
        self.bounds.check_tree_depth(shape.max_depth)?;
        self.bounds.check_collection_length(shape.max_children)?;
        self.bounds.check_node_count(shape.nodes)?;
        let document = XmlExecutor::new()
            .hydrate(&self.set.xml, &self.class, input)
            .map_err(|error| execution_error_at(error, Some(&self.class)))?;
        let instance = self.set.document_to_instance(&document, document.root)?;
        self.normalize_instance(instance)
    }

    pub fn to_xml(&self, instance: &ModelInstance) -> LmlResult<String> {
        let normalized = self.normalize(instance)?;
        let document = self.set.instance_to_document(&self.class, &normalized)?;
        XmlExecutor::new()
            .emit_with_prefixes(
                &self.set.xml,
                &self.class,
                &document,
                normalized.namespace_prefixes(),
            )
            .map_err(|error| execution_error_at(error, Some(&self.class)))
    }

    /// Dispatch by format.
    pub fn from_format(&self, format: ModelFormat, input: &str) -> LmlResult<ModelInstance> {
        match format {
            ModelFormat::Json => self.from_json(input),
            ModelFormat::Yaml => self.from_yaml(input),
            ModelFormat::Toml => self.from_toml(input),
            ModelFormat::Xml => self.from_xml(input),
        }
    }

    /// Dispatch by format.
    pub fn to_format(&self, format: ModelFormat, instance: &ModelInstance) -> LmlResult<String> {
        match format {
            ModelFormat::Json => self.to_json(instance),
            ModelFormat::Yaml => self.to_yaml(instance),
            ModelFormat::Toml => self.to_toml(instance),
            ModelFormat::Xml => self.to_xml(instance),
        }
    }

    /// Validate an instance against the compiled class schema.
    pub fn validate(&self, instance: &ModelInstance) -> LmlResult<()> {
        let normalized = self.normalize(instance)?;
        let _ = normalized;
        Ok(())
    }

    /// Apply declared defaults to missing attributes (recursively).
    pub fn apply_defaults(&self, instance: &mut ModelInstance) -> LmlResult<()> {
        if instance.class_name.is_empty() {
            instance.class_name = self.class.clone();
        }
        if instance.class_name != self.class {
            return Err(LmlError::validation(format!(
                "instance class {} does not match codec class {}",
                instance.class_name, self.class
            )));
        }
        instance.codec = Some(self.clone());
        self.set
            .coerce_instance_with(&self.set, &self.class, instance)?;
        self.set
            .apply_defaults_with_set(&self.set, &self.class, instance)
    }

    fn normalize(&self, instance: &ModelInstance) -> LmlResult<ModelInstance> {
        let mut cloned = instance.clone();
        self.normalize_ref(&mut cloned)?;
        Ok(cloned)
    }

    fn normalize_instance(&self, mut instance: ModelInstance) -> LmlResult<ModelInstance> {
        self.normalize_ref(&mut instance)?;
        Ok(instance)
    }

    fn normalize_ref(&self, instance: &mut ModelInstance) -> LmlResult<()> {
        if instance.class_name.is_empty() {
            instance.class_name = self.class.clone();
        }
        if instance.class_name != self.class {
            return Err(LmlError::validation(format!(
                "instance class {} does not match codec class {}",
                instance.class_name, self.class
            )));
        }
        instance.codec = Some(self.clone());
        self.set
            .coerce_instance_with(&self.set, &self.class, instance)?;
        self.set
            .apply_defaults_with_set(&self.set, &self.class, instance)?;
        self.set.validate_instance(&self.class, instance)
    }
}

impl LmlRuntime {
    /// Compile executable codecs for the runtime's model classes.
    fn executable_set(&self) -> LmlResult<ExecutableSet> {
        ExecutableSet::compile(self.model())
    }

    /// Return the executable codec for one named model class.
    pub fn codec(&self, class_name: &str) -> LmlResult<ModelCodec> {
        let set = Arc::new(self.executable_set()?);
        codec_from_set(set, class_name)
    }

    /// Return the executable codec for one named model class with explicit
    /// grammar security bounds enforced on input parsing.
    pub fn codec_with_bounds(
        &self,
        class_name: &str,
        bounds: LmlSecurityBounds,
    ) -> LmlResult<ModelCodec> {
        self.codec(class_name)
            .map(|codec| codec.with_bounds(bounds))
    }

    /// Compile executable codecs for every model class in one pass.
    pub fn codecs(&self) -> LmlResult<BTreeMap<String, ModelCodec>> {
        let set = Arc::new(self.executable_set()?);
        let mut codecs = BTreeMap::new();
        for name in set.classes.keys() {
            codecs.insert(name.clone(), codec_from_set(set.clone(), name)?);
        }
        Ok(codecs)
    }

    /// Alias for [`LmlRuntime::codec`].
    pub fn model_codec(&self, class_name: &str) -> LmlResult<ModelCodec> {
        self.codec(class_name)
    }

    /// Alias for [`LmlRuntime::codec`].
    pub fn executable_class(&self, class_name: &str) -> LmlResult<ModelCodec> {
        self.codec(class_name)
    }

    /// The names of all executable model classes.
    pub fn model_class_names(&self) -> Vec<String> {
        let mut names: Vec<String> = self.model().classes.keys().cloned().collect();
        names.extend(
            self.model()
                .data_types
                .keys()
                .filter(|name| !self.model().classes.contains_key(*name))
                .cloned(),
        );
        names.sort();
        names
    }

    /// Convert a neutral value into a named model instance (JSON wire).
    pub fn from_value_instance(&self, class_name: &str, value: &Value) -> LmlResult<ModelInstance> {
        self.codec(class_name)?.from_value(value)
    }

    /// Instance-level conversion for a named model class.
    pub fn to_json_instance(
        &self,
        class_name: &str,
        instance: &ModelInstance,
    ) -> LmlResult<String> {
        self.codec(class_name)?.to_json(instance)
    }
}

fn codec_from_set(set: Arc<ExecutableSet>, class_name: &str) -> LmlResult<ModelCodec> {
    if !set.classes.contains_key(class_name) {
        return Err(LmlError::invalid(format!(
            "unknown model class {class_name}"
        )));
    }
    Ok(ModelCodec {
        set,
        class: class_name.to_owned(),
        bounds: LmlSecurityBounds::default(),
    })
}

// ---------------------------------------------------------------------------
// Internal compiled schema
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum KvFormat {
    Json,
    Yaml,
    Toml,
}

impl KvFormat {
    fn plan_format(self) -> PlanFormat {
        match self {
            Self::Json => PlanFormat::Json,
            Self::Yaml => PlanFormat::Yaml,
            Self::Toml => PlanFormat::Toml,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Json => "json",
            Self::Yaml => "yaml",
            Self::Toml => "toml",
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) enum AttrType {
    Scalar(BuiltinType),
    Model(String),
}

#[derive(Clone, Debug)]
pub(crate) struct AttrSchema {
    pub name: String,
    pub ty: AttrType,
    pub collection: bool,
    pub required: bool,
    pub min: u64,
    pub max: Option<u64>,
    pub default: Option<LmlLiteral>,
    pub values: Vec<String>,
    pub pattern: Option<String>,
    pub render_nil: bool,
    pub xml_role: Option<String>,
}

impl AttrSchema {
    pub(crate) fn type_name(&self) -> String {
        match &self.ty {
            AttrType::Scalar(builtin) => serde_json::to_value(builtin)
                .ok()
                .and_then(|value| value.as_str().map(str::to_owned))
                .unwrap_or_else(|| format!("{builtin:?}"))
                .to_ascii_lowercase(),
            AttrType::Model(name) => name.clone(),
        }
    }

    pub(crate) fn scalar_builtin(&self) -> BuiltinType {
        match &self.ty {
            AttrType::Scalar(builtin) => builtin.clone(),
            AttrType::Model(_) => BuiltinType::String,
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct ClassSchema {
    pub name: String,
    pub attributes: Vec<AttrSchema>,
    pub attribute_index: BTreeMap<String, usize>,
    pub xml_mappings: Vec<LmlSerializationMapping>,
    pub wire_mappings: Vec<LmlMapping>,
    pub xml_namespace: Option<LmlNamespace>,
}

impl ClassSchema {
    pub(crate) fn attribute(&self, name: &str) -> Option<&AttrSchema> {
        self.attribute_index
            .get(name)
            .and_then(|index| self.attributes.get(*index))
    }

    /// The polymorphic case class names declared for a model attribute by a
    /// mapping rule (`polymorphic_map` keys), when the attribute dispatches by
    /// discriminator.
    pub(crate) fn polymorphic_cases(&self, attribute: &str) -> Option<Vec<String>> {
        for mapping in &self.xml_mappings {
            for rule in &mapping.rules {
                if rule.kind.as_deref().unwrap_or("map") == "map"
                    && rule.field.as_deref() == Some(attribute)
                    && !rule.polymorphic_map.is_empty()
                {
                    return Some(rule.polymorphic_map.keys().cloned().collect());
                }
            }
        }
        None
    }
}

#[derive(Clone, Debug)]
pub(crate) struct ExecutableSet {
    pub(crate) classes: BTreeMap<String, ClassSchema>,
    pub(crate) kv: BTreeMap<KvFormat, PlanGraph>,
    pub(crate) xml: XmlPlanSet,
}

impl ExecutableSet {
    pub(crate) fn compile(model: &CompiledModel) -> LmlResult<Self> {
        let mut classes: BTreeMap<String, ClassSchema> = BTreeMap::new();
        let mut available: BTreeSet<String> = BTreeSet::new();
        for name in model.classes.keys() {
            available.insert(name.clone());
        }
        for name in model.data_types.keys() {
            available.insert(name.clone());
        }
        let enum_names: BTreeSet<String> = model.enums.keys().cloned().collect();
        for (name, class) in &model.classes {
            let schema = compile_class(
                name,
                &class.attributes,
                &class.xml_mappings,
                &class.key_value_mappings,
                &class.xml_namespace,
                model,
                &available,
                &enum_names,
            );
            classes.insert(name.clone(), schema);
        }
        for (name, data_type) in &model.data_types {
            if classes.contains_key(name) {
                continue;
            }
            let schema = compile_class(
                name,
                &data_type.attributes,
                &data_type.xml_mappings,
                &data_type.key_value_mappings,
                &data_type.xml_namespace,
                model,
                &available,
                &enum_names,
            );
            classes.insert(name.clone(), schema);
        }
        let mut kv = BTreeMap::new();
        for format in [KvFormat::Json, KvFormat::Yaml, KvFormat::Toml] {
            kv.insert(format, compile_kv_graph(&classes, format)?);
        }
        let xml = xml::compile_xml_plan_set(model, &classes)?;
        Ok(Self { classes, kv, xml })
    }

    fn hydrate_value(
        &self,
        format: KvFormat,
        class_name: &str,
        value: &Value,
    ) -> LmlResult<ModelInstance> {
        let graph = self.graph(format)?;
        let document = Executor::new()
            .hydrate(graph, class_name, value)
            .map_err(|error| execution_error_at(error, Some(class_name)))?;
        self.document_to_instance(&document, document.root)
    }

    fn graph(&self, format: KvFormat) -> LmlResult<&PlanGraph> {
        self.kv.get(&format).ok_or_else(|| {
            LmlError::invalid(format!("format {} is not executable", format.as_str()))
        })
    }

    fn document_to_instance(
        &self,
        document: &HydratedDocument,
        node_id: usize,
    ) -> LmlResult<ModelInstance> {
        if node_id >= document.nodes.len() {
            return Err(LmlError::validation(format!(
                "hydrated document has no node {node_id}"
            )));
        }
        let mut state = vec![0u8; document.nodes.len()];
        let mut order = Vec::new();
        let mut stack: Vec<(usize, bool)> = vec![(node_id, false)];
        while let Some((id, expanded)) = stack.pop() {
            if expanded {
                state[id] = 2;
                order.push(id);
                continue;
            }
            match state[id] {
                2 => continue,
                1 => {
                    return Err(LmlError::validation(format!(
                        "cycle in hydrated document at node {id}"
                    )))
                }
                _ => {}
            }
            state[id] = 1;
            stack.push((id, true));
            let mut children = Vec::new();
            for (_, field) in &document.node(id).fields {
                if let FieldValue::Value(value) = field {
                    collect_hydrated_models(value, &mut children);
                }
            }
            for child in children.into_iter().rev() {
                if child >= document.nodes.len() {
                    return Err(LmlError::validation(format!(
                        "hydrated document references dangling node {child}"
                    )));
                }
                stack.push((child, false));
            }
        }
        let mut built: Vec<Option<ModelInstance>> =
            (0..document.nodes.len()).map(|_| None).collect();
        for id in order {
            let node = document.node(id);
            let mut fields = BTreeMap::new();
            for (name, field) in &node.fields {
                match field {
                    FieldValue::Absent => {}
                    FieldValue::Null => {
                        fields.insert(name.clone(), ModelValue::Null);
                    }
                    FieldValue::Value(value) => {
                        fields.insert(
                            name.clone(),
                            hydrated_value_to_model_value(value, &mut built)?,
                        );
                    }
                }
            }
            let mut instance = ModelInstance::from_map(node.plan_id.clone(), fields);
            instance.set_content_order(node.content_order.clone());
            built[id] = Some(instance);
        }
        let mut root = built[node_id]
            .take()
            .ok_or_else(|| LmlError::validation("hydrated root node was not built"))?;
        root.set_namespace_prefixes(document.namespace_prefixes.clone());
        Ok(root)
    }

    fn instance_to_document<'a>(
        &self,
        class_name: &str,
        instance: &'a ModelInstance,
    ) -> LmlResult<HydratedDocument> {
        if !self.classes.contains_key(class_name) {
            return Err(LmlError::invalid(format!(
                "unknown model class {class_name}"
            )));
        }
        let mut arena: Vec<HydratedModel> = Vec::new();
        let mut root_node = HydratedModel::new(class_name.to_owned(), class_name.to_owned());
        root_node.content_order = instance.content_order.clone();
        arena.push(root_node);
        let mut work: Vec<(usize, String, &'a ModelInstance)> =
            vec![(0, class_name.to_owned(), instance)];
        while let Some((node_id, current_class, current)) = work.pop() {
            let mut fields = Vec::new();
            for (name, value) in &current.fields {
                let field = match value {
                    ModelValue::Null => FieldValue::Null,
                    other => FieldValue::Value(
                        self.model_value_to_hydrated(other, &mut arena, &mut work)?,
                    ),
                };
                fields.push((name.clone(), field));
            }
            let target = &mut arena[node_id];
            target.plan_id = current_class.clone();
            target.model = current_class;
            target.content_order = current.content_order.clone();
            for (name, field) in fields {
                target.set_field(name, field);
            }
        }
        Ok(HydratedDocument {
            root: 0,
            nodes: arena,
            namespace_prefixes: instance.namespace_prefixes.clone(),
        })
    }

    fn model_value_to_hydrated<'a>(
        &self,
        value: &'a ModelValue,
        arena: &mut Vec<HydratedModel>,
        work: &mut Vec<(usize, String, &'a ModelInstance)>,
    ) -> LmlResult<HydratedValue> {
        Ok(match value {
            ModelValue::Null => HydratedValue::Null,
            ModelValue::Bool(flag) => HydratedValue::Scalar(ScalarValue::Boolean(*flag)),
            ModelValue::Text { builtin, value } => HydratedValue::Scalar(ScalarValue::Text {
                builtin: builtin.clone(),
                value: value.clone(),
            }),
            ModelValue::Number(number) => HydratedValue::Raw(Value::Number(number.clone())),
            ModelValue::List(items) => {
                let mut converted = Vec::with_capacity(items.len());
                for item in items {
                    converted.push(self.model_value_to_hydrated(item, arena, work)?);
                }
                HydratedValue::Array(converted)
            }
            ModelValue::Map(map) => HydratedValue::Raw(Value::Object(ObjectMap::from_pairs(
                map.iter()
                    .map(|(key, value)| (key.clone(), value.to_neutral())),
            ))),
            ModelValue::Instance(child) => {
                let child_class = if child.class_name.is_empty() {
                    return Err(LmlError::validation(
                        "nested model instance has no class name",
                    ));
                } else {
                    child.class_name.clone()
                };
                if !self.classes.contains_key(&child_class) {
                    return Err(LmlError::invalid(format!(
                        "unknown model class {child_class}"
                    )));
                }
                let child_id = arena.len();
                let mut node = HydratedModel::new(child_class.clone(), child_class.clone());
                node.content_order = child.content_order.clone();
                arena.push(node);
                work.push((child_id, child_class, child));
                HydratedValue::Model(child_id)
            }
        })
    }

    fn emit_kv_value(
        &self,
        format: KvFormat,
        class_name: &str,
        instance: &ModelInstance,
    ) -> LmlResult<Value> {
        let graph = self.graph(format)?;
        let plan = graph
            .plan(class_name)
            .ok_or_else(|| LmlError::invalid(format!("unknown model class {class_name}")))?;
        let rows = plan
            .kv_rows()
            .ok_or_else(|| LmlError::invalid(format!("plan {class_name} has no key-value rows")))?;
        let mut output = ObjectMap::new();
        for row in rows {
            match row {
                KvRow::Scalar {
                    wire,
                    attribute,
                    scalar_type,
                    collection,
                    render_nil,
                    ..
                } => match instance.fields.get(attribute) {
                    None | Some(ModelValue::Null) => {
                        if let Some(value) = render_nil_value(*render_nil, *collection) {
                            output.insert(wire.clone(), value);
                        }
                    }
                    Some(ModelValue::List(items)) if *collection => {
                        let mut values = Vec::with_capacity(items.len());
                        for item in items {
                            values.push(model_value_to_neutral_scalar(
                                item,
                                scalar_type,
                                attribute,
                            )?);
                        }
                        output.insert(wire.clone(), Value::Array(values));
                    }
                    Some(value) => {
                        let converted =
                            model_value_to_neutral_scalar(value, scalar_type, attribute)?;
                        if *collection {
                            output.insert(wire.clone(), Value::Array(vec![converted]));
                        } else {
                            output.insert(wire.clone(), converted);
                        }
                    }
                },
                KvRow::Model {
                    wire,
                    attribute,
                    plan,
                    collection,
                    render_nil,
                    ..
                } => match instance.fields.get(attribute) {
                    None | Some(ModelValue::Null) => {
                        if let Some(value) = render_nil_value(*render_nil, *collection) {
                            output.insert(wire.clone(), value);
                        }
                    }
                    Some(ModelValue::List(items)) if *collection => {
                        let mut values = Vec::with_capacity(items.len());
                        for item in items {
                            values.push(self.emit_nested_model(format, plan, item, attribute)?);
                        }
                        output.insert(wire.clone(), Value::Array(values));
                    }
                    Some(value) => {
                        let converted = self.emit_nested_model(format, plan, value, attribute)?;
                        if *collection {
                            output.insert(wire.clone(), Value::Array(vec![converted]));
                        } else {
                            output.insert(wire.clone(), converted);
                        }
                    }
                },
                KvRow::ChildMap {
                    wire,
                    attribute,
                    child_mappings,
                    wire_names,
                    attr_type,
                    plan,
                    collection,
                    render_nil,
                    ..
                } => match instance.fields.get(attribute) {
                    None | Some(ModelValue::Null) => {
                        if let Some(value) =
                            render_nil_value(render_nil.unwrap_or_default(), *collection)
                        {
                            output.insert(wire.clone(), value);
                        }
                    }
                    Some(value) => {
                        let items: Vec<&ModelValue> = match value {
                            ModelValue::List(items) => items.iter().collect(),
                            ModelValue::Instance(_) | ModelValue::Map(_) => vec![value],
                            _ => {
                                return Err(LmlError::validation(format!(
                                    "attribute {attribute}: expected keyed model instances"
                                )))
                            }
                        };
                        let child_plan = plan.as_deref().unwrap_or(attr_type.as_str());
                        let key_attribute = child_mappings.iter().find_map(|(name, path)| {
                            matches!(path, ChildMapPath::Key).then_some(name.as_str())
                        });
                        let value_attribute = child_mappings.iter().find_map(|(name, path)| {
                            matches!(path, ChildMapPath::Value).then_some(name.as_str())
                        });
                        let mut child_map = ObjectMap::new();
                        for item in items {
                            if matches!(item, ModelValue::Null) {
                                continue;
                            }
                            let ModelValue::Instance(child) = item else {
                                return Err(LmlError::validation(format!(
                                    "attribute {attribute}: expected keyed model instances"
                                )));
                            };
                            let child_class = if child.class_name().is_empty() {
                                child_plan
                            } else {
                                child.class_name()
                            };
                            let key = key_attribute
                                .and_then(|key_attr| child.fields.get(key_attr))
                                .and_then(model_value_to_key);
                            let Some(key) = key else {
                                continue;
                            };
                            let emitted = if let Some(value_attr) = value_attribute {
                                self.emit_attribute_value(format, child_class, value_attr, child)?
                            } else {
                                let mut object = self.emit_kv_value(format, child_class, child)?;
                                if let Some(key_attr) = key_attribute {
                                    let key_wire = wire_names
                                        .get(key_attr)
                                        .cloned()
                                        .unwrap_or_else(|| key_attr.to_owned());
                                    if let Value::Object(map) = object {
                                        let filtered = ObjectMap::from_pairs(
                                            map.entries()
                                                .iter()
                                                .filter(|(name, _)| name != &key_wire)
                                                .map(|(name, value)| (name.clone(), value.clone())),
                                        );
                                        object = Value::Object(filtered);
                                    }
                                }
                                object
                            };
                            child_map.insert(key, emitted);
                        }
                        output.insert(wire.clone(), Value::Object(child_map));
                    }
                },
                KvRow::Unmapped { .. } => {}
            }
        }
        Ok(Value::Object(output))
    }

    /// Emit one attribute of a nested model through its own key-value row.
    fn emit_attribute_value(
        &self,
        format: KvFormat,
        class_name: &str,
        attribute: &str,
        instance: &ModelInstance,
    ) -> LmlResult<Value> {
        let graph = self.graph(format)?;
        let plan = graph
            .plan(class_name)
            .ok_or_else(|| LmlError::invalid(format!("unknown model class {class_name}")))?;
        let rows = plan
            .kv_rows()
            .ok_or_else(|| LmlError::invalid(format!("plan {class_name} has no key-value rows")))?;
        let row = rows
            .iter()
            .find(|row| row.attribute() == Some(attribute))
            .ok_or_else(|| {
                LmlError::validation(format!(
                    "attribute {attribute}: not mapped in key-value plan for {class_name}"
                ))
            })?;
        match instance.fields.get(attribute) {
            None | Some(ModelValue::Null) => Ok(Value::Null),
            Some(value) => match row {
                KvRow::Scalar {
                    scalar_type,
                    collection,
                    ..
                } => {
                    if let ModelValue::List(items) = value {
                        if *collection {
                            let mut values = Vec::with_capacity(items.len());
                            for item in items {
                                values.push(model_value_to_neutral_scalar(
                                    item,
                                    scalar_type,
                                    attribute,
                                )?);
                            }
                            return Ok(Value::Array(values));
                        }
                    }
                    let converted = model_value_to_neutral_scalar(value, scalar_type, attribute)?;
                    if *collection {
                        Ok(Value::Array(vec![converted]))
                    } else {
                        Ok(converted)
                    }
                }
                KvRow::Model {
                    plan: child_plan,
                    collection,
                    ..
                } => {
                    if let ModelValue::List(items) = value {
                        if *collection {
                            let mut values = Vec::with_capacity(items.len());
                            for item in items {
                                values.push(
                                    self.emit_nested_model(format, child_plan, item, attribute)?,
                                );
                            }
                            return Ok(Value::Array(values));
                        }
                    }
                    let converted = self.emit_nested_model(format, child_plan, value, attribute)?;
                    if *collection {
                        Ok(Value::Array(vec![converted]))
                    } else {
                        Ok(converted)
                    }
                }
                KvRow::ChildMap { .. } => Err(LmlError::validation(format!(
                    "attribute {attribute}: nested keyed key_value mappings are not executable"
                ))),
                KvRow::Unmapped { .. } => Ok(Value::Null),
            },
        }
    }

    fn emit_nested_model(
        &self,
        format: KvFormat,
        plan: &str,
        value: &ModelValue,
        attribute: &str,
    ) -> LmlResult<Value> {
        let ModelValue::Instance(instance) = value else {
            if matches!(value, ModelValue::Map(_)) {
                return Err(LmlError::validation(format!(
                    "attribute {attribute}: nested model must be an instance"
                )));
            }
            return Err(LmlError::validation(format!(
                "attribute {attribute}: expected a nested model instance"
            )));
        };
        let class = if instance.class_name().is_empty() {
            plan
        } else {
            instance.class_name()
        };
        if class != plan && !self.classes.contains_key(class) {
            return Err(LmlError::validation(format!(
                "attribute {attribute}: unknown nested class {class}"
            )));
        }
        self.emit_kv_value(format, class, instance)
    }

    fn coerce_instance_with<'a>(
        &self,
        set: &Arc<ExecutableSet>,
        class_name: &str,
        instance: &'a mut ModelInstance,
    ) -> LmlResult<()> {
        let mut work: Vec<(String, &'a mut ModelInstance)> =
            vec![(class_name.to_owned(), instance)];
        while let Some((current_class, current)) = work.pop() {
            let schema = self
                .classes
                .get(&current_class)
                .ok_or_else(|| LmlError::invalid(format!("unknown model class {current_class}")))?
                .clone();
            if current.class_name.is_empty() {
                current.class_name = current_class.clone();
            }
            current.codec = Some(ModelCodec {
                set: set.clone(),
                class: current_class.clone(),
                bounds: LmlSecurityBounds::default(),
            });
            let children = coerce_children(current, &schema, set)?;
            work.extend(children);
        }
        Ok(())
    }

    fn apply_defaults_with_set(
        &self,
        set: &Arc<ExecutableSet>,
        class_name: &str,
        instance: &mut ModelInstance,
    ) -> LmlResult<()> {
        let mut stack = BTreeSet::new();
        self.apply_defaults_with_stack(set, class_name, instance, &mut stack)
    }

    fn apply_defaults_with_stack<'a>(
        &self,
        set: &Arc<ExecutableSet>,
        class_name: &str,
        instance: &'a mut ModelInstance,
        stack: &mut BTreeSet<String>,
    ) -> LmlResult<()> {
        let mut work: Vec<(String, &'a mut ModelInstance)> =
            vec![(class_name.to_owned(), instance)];
        while let Some((current_class, current)) = work.pop() {
            let schema = self
                .classes
                .get(&current_class)
                .ok_or_else(|| LmlError::invalid(format!("unknown model class {current_class}")))?
                .clone();
            let mut inserts: Vec<(String, ModelValue)> = Vec::new();
            for attribute in &schema.attributes {
                if current.fields.contains_key(&attribute.name) {
                    continue;
                }
                if let Some(literal) = &attribute.default {
                    let value = self.default_value(set, attribute, literal, stack)?;
                    inserts.push((attribute.name.clone(), value));
                }
            }
            for (name, value) in inserts {
                current.fields.insert(name, value);
            }
            let children = model_child_refs(current, &schema)?;
            work.extend(children);
        }
        Ok(())
    }

    fn default_value(
        &self,
        set: &Arc<ExecutableSet>,
        attribute: &AttrSchema,
        literal: &LmlLiteral,
        stack: &mut BTreeSet<String>,
    ) -> LmlResult<ModelValue> {
        let neutral = literal_to_neutral(literal);
        self.materialize_default(
            set,
            &attribute.name,
            &attribute.ty,
            attribute.collection,
            &neutral,
            stack,
        )
    }

    /// Materialize one literal default against a declared attribute type.
    /// Model-typed defaults are built as nested model instances (recursively
    /// applying the child's own defaults), so scalar fields inside a model
    /// default are cast through their declared builtin types.
    fn materialize_default(
        &self,
        set: &Arc<ExecutableSet>,
        attribute: &str,
        ty: &AttrType,
        collection: bool,
        neutral: &Value,
        stack: &mut BTreeSet<String>,
    ) -> LmlResult<ModelValue> {
        match ty {
            AttrType::Model(child_class) => {
                if neutral.is_null() {
                    return Ok(ModelValue::Null);
                }
                if collection {
                    let items = match neutral {
                        Value::Array(items) => items.iter().collect::<Vec<_>>(),
                        other => vec![other],
                    };
                    let mut values = Vec::with_capacity(items.len());
                    for item in items {
                        values.push(self.materialize_model_default(
                            set,
                            attribute,
                            child_class,
                            item,
                            stack,
                        )?);
                    }
                    Ok(ModelValue::List(values))
                } else {
                    if matches!(neutral, Value::Array(_)) {
                        return Err(LmlError::validation(format!(
                            "attribute {attribute}: expected an object literal for the {child_class} default"
                        )));
                    }
                    self.materialize_model_default(set, attribute, child_class, neutral, stack)
                }
            }
            AttrType::Scalar(builtin) => {
                let cast_one = |neutral: &Value| -> LmlResult<ModelValue> {
                    let cast = cast_builtin(builtin, neutral)
                        .map_err(|error| execution_error_at(error, Some(attribute)))?;
                    Ok(hydrated_scalar_to_model(&cast))
                };
                if collection {
                    let items = match neutral {
                        Value::Array(items) => items.clone(),
                        other => vec![other.clone()],
                    };
                    let mut values = Vec::with_capacity(items.len());
                    for item in &items {
                        values.push(cast_one(item)?);
                    }
                    Ok(ModelValue::List(values))
                } else {
                    cast_one(neutral)
                }
            }
        }
    }

    fn materialize_model_default(
        &self,
        set: &Arc<ExecutableSet>,
        attribute: &str,
        child_class: &str,
        neutral: &Value,
        stack: &mut BTreeSet<String>,
    ) -> LmlResult<ModelValue> {
        let object = neutral.as_object().ok_or_else(|| {
            LmlError::validation(format!(
                "attribute {attribute}: expected an object literal for the {child_class} default"
            ))
        })?;
        if !stack.insert(child_class.to_owned()) {
            return Err(LmlError::validation(format!(
                "attribute {attribute}: recursive model default for class {child_class}"
            )));
        }
        let result = (|| -> LmlResult<ModelValue> {
            let schema = self
                .classes
                .get(child_class)
                .ok_or_else(|| LmlError::invalid(format!("unknown model class {child_class}")))?
                .clone();
            let mut fields = BTreeMap::new();
            for (key, value) in object.entries() {
                let attr = schema.attribute(key).or_else(|| {
                    schema
                        .xml_mappings
                        .iter()
                        .flat_map(|mapping| mapping.rules.iter())
                        .find(|rule| {
                            rule.kind.as_deref().unwrap_or("map") == "map"
                                && rule.wire.as_deref() == Some(&key[..])
                        })
                        .and_then(|rule| rule.field.as_deref())
                        .and_then(|field| schema.attribute(field))
                });
                let attr = attr.ok_or_else(|| {
                    LmlError::validation(format!(
                        "{child_class}.{key}: attribute is not declared in the {child_class} default"
                    ))
                })?;
                let materialized = self.materialize_default(
                    set,
                    &attr.name,
                    &attr.ty,
                    attr.collection,
                    value,
                    stack,
                )?;
                fields.insert(attr.name.clone(), materialized);
            }
            let codec = ModelCodec {
                set: set.clone(),
                class: child_class.to_owned(),
                bounds: LmlSecurityBounds::default(),
            };
            let mut child = ModelInstance::from_map(child_class.to_owned(), fields);
            child.codec = Some(codec);
            self.coerce_instance_with(set, child_class, &mut child)?;
            self.apply_defaults_with_stack(set, child_class, &mut child, stack)?;
            Ok(ModelValue::Instance(child))
        })();
        stack.remove(child_class);
        result
    }

    fn validate_instance<'a>(
        &self,
        class_name: &str,
        instance: &'a ModelInstance,
    ) -> LmlResult<()> {
        let mut work: Vec<(String, &'a ModelInstance)> = vec![(class_name.to_owned(), instance)];
        while let Some((expected_class, current)) = work.pop() {
            let schema = self.classes.get(&expected_class).ok_or_else(|| {
                LmlError::invalid(format!("unknown model class {expected_class}"))
            })?;
            if current.class_name != expected_class {
                return Err(LmlError::validation(format!(
                    "instance class {} does not match expected {expected_class}",
                    current.class_name
                )));
            }
            for name in current.fields.keys() {
                if !schema.attribute_index.contains_key(name) {
                    return Err(LmlError::validation(format!(
                        "{expected_class}.{name}: attribute is not declared"
                    )));
                }
            }
            for attribute in &schema.attributes {
                let value = current.fields.get(&attribute.name);
                let present = value.is_some_and(|value| !matches!(value, ModelValue::Null));
                if attribute.required && !present {
                    return Err(LmlError::validation(format!(
                        "{expected_class}.{}: required attribute is missing",
                        attribute.name
                    )));
                }
                let Some(value) = value else {
                    continue;
                };
                if matches!(value, ModelValue::Null) {
                    continue;
                }
                let values: Vec<&'a ModelValue> = if attribute.collection {
                    let Some(items) = value.as_list() else {
                        return Err(LmlError::validation(format!(
                            "{expected_class}.{}: expected a collection value",
                            attribute.name
                        )));
                    };
                    let count = items.len() as u64;
                    if count < attribute.min {
                        return Err(LmlError::validation(format!(
                            "{expected_class}.{}: expected at least {} value(s), found {count}",
                            attribute.name, attribute.min
                        )));
                    }
                    if let Some(max) = attribute.max {
                        if count > max {
                            return Err(LmlError::validation(format!(
                                "{expected_class}.{}: expected at most {max} value(s), found {count}",
                                attribute.name
                            )));
                        }
                    }
                    items.iter().collect()
                } else {
                    if value.as_list().is_some() {
                        return Err(LmlError::validation(format!(
                            "{expected_class}.{}: expected a scalar value",
                            attribute.name
                        )));
                    }
                    vec![value]
                };
                for item in values {
                    match &attribute.ty {
                        AttrType::Model(child_class) => {
                            let ModelValue::Instance(child) = item else {
                                return Err(LmlError::validation(format!(
                                    "{expected_class}.{}: expected an instance of {child_class}",
                                    attribute.name
                                )));
                            };
                            let child_name = if child.class_name.is_empty() {
                                child_class.clone()
                            } else {
                                child.class_name.clone()
                            };
                            let polymorphic = schema
                                .polymorphic_cases(&attribute.name)
                                .is_some_and(|cases| cases.iter().any(|case| case == &child_name));
                            if &child_name != child_class && !polymorphic {
                                return Err(LmlError::validation(format!(
                                    "{expected_class}.{}: expected {child_class}, found {child_name}",
                                    attribute.name
                                )));
                            }
                            if !self.classes.contains_key(&child_name) {
                                return Err(LmlError::validation(format!(
                                    "{expected_class}.{}: unknown nested class {child_name}",
                                    attribute.name
                                )));
                            }
                            work.push((child_name, child));
                        }
                        AttrType::Scalar(builtin) => {
                            self.validate_scalar_value(&expected_class, attribute, builtin, item)?;
                        }
                    }
                }
            }
        }
        Ok(())
    }

    fn validate_scalar_value(
        &self,
        class_name: &str,
        attribute: &AttrSchema,
        builtin: &BuiltinType,
        value: &ModelValue,
    ) -> LmlResult<()> {
        if matches!(value, ModelValue::Null) {
            return Ok(());
        }
        if matches!(builtin, BuiltinType::Hash) {
            return model_value_to_neutral_raw(value)
                .map(|_| ())
                .ok_or_else(|| {
                    LmlError::validation(format!(
                        "{class_name}.{}: expected a JSON passthrough value",
                        attribute.name
                    ))
                });
        }
        let neutral = scalar_to_neutral(value).ok_or_else(|| {
            LmlError::validation(format!(
                "{class_name}.{}: expected a scalar value",
                attribute.name
            ))
        })?;
        cast_builtin(builtin, &neutral).map_err(|error| {
            execution_error_at(error, Some(&format!("{class_name}.{}", attribute.name)))
        })?;
        let lexical = lexical_text(&neutral);
        if !attribute.values.is_empty() && !attribute.values.contains(&lexical) {
            return Err(LmlError::validation(format!(
                "{class_name}.{}: value {lexical:?} is not one of [{}]",
                attribute.name,
                attribute.values.join(", ")
            )));
        }
        if let Some(pattern) = &attribute.pattern {
            let regex = regex::Regex::new(pattern).map_err(|error| {
                LmlError::validation(format!(
                    "{class_name}.{}: invalid pattern {pattern:?}: {error}",
                    attribute.name
                ))
            })?;
            if !regex.is_match(&lexical) {
                return Err(LmlError::validation(format!(
                    "{class_name}.{}: value {lexical:?} does not match pattern {pattern:?}",
                    attribute.name
                )));
            }
        }
        Ok(())
    }
}

fn coerce_children<'a>(
    instance: &'a mut ModelInstance,
    schema: &ClassSchema,
    set: &Arc<ExecutableSet>,
) -> LmlResult<Vec<(String, &'a mut ModelInstance)>> {
    let model_attrs: BTreeMap<String, (String, bool)> = schema
        .attributes
        .iter()
        .filter_map(|attribute| match &attribute.ty {
            AttrType::Model(child) => Some((
                attribute.name.clone(),
                (child.clone(), attribute.collection),
            )),
            AttrType::Scalar(_) => None,
        })
        .collect();
    let mut children = Vec::new();
    for (name, value) in instance.fields.iter_mut() {
        let Some((child_class, collection)) = model_attrs.get(name) else {
            continue;
        };
        let child_class = child_class.clone();
        let collection = *collection;
        let polymorphic = schema.polymorphic_cases(name);
        if collection {
            if let ModelValue::List(items) = value {
                for item in items {
                    coerce_nested_item(
                        item,
                        &child_class,
                        polymorphic.as_deref(),
                        set,
                        &mut children,
                    )?;
                }
            }
        } else {
            coerce_nested_item(
                value,
                &child_class,
                polymorphic.as_deref(),
                set,
                &mut children,
            )?;
        }
    }
    Ok(children)
}

fn coerce_nested_item<'a>(
    value: &'a mut ModelValue,
    child_class: &str,
    polymorphic: Option<&[String]>,
    set: &Arc<ExecutableSet>,
    children: &mut Vec<(String, &'a mut ModelInstance)>,
) -> LmlResult<()> {
    match value {
        ModelValue::Map(_) => {
            let taken = std::mem::replace(value, ModelValue::Null);
            let ModelValue::Map(map) = taken else {
                unreachable!("matched map");
            };
            let mut child = ModelInstance::from_map(child_class.to_owned(), map);
            child.codec = Some(ModelCodec {
                set: set.clone(),
                class: child_class.to_owned(),
                bounds: LmlSecurityBounds::default(),
            });
            *value = ModelValue::Instance(child);
            match value {
                ModelValue::Instance(child) => {
                    children.push((child_class.to_owned(), child));
                    Ok(())
                }
                _ => unreachable!("assigned instance"),
            }
        }
        ModelValue::Instance(child) => {
            if child.class_name.is_empty() {
                child.class_name = child_class.to_owned();
            }
            let actual = if child.class_name == child_class
                || polymorphic
                    .is_some_and(|cases| cases.iter().any(|case| case == &child.class_name))
            {
                child.class_name.clone()
            } else {
                child_class.to_owned()
            };
            child.codec = Some(ModelCodec {
                set: set.clone(),
                class: actual.clone(),
                bounds: LmlSecurityBounds::default(),
            });
            children.push((actual, child));
            Ok(())
        }
        ModelValue::Null => Ok(()),
        _ => Err(LmlError::validation(format!(
            "expected a nested {child_class} value"
        ))),
    }
}

/// Mutable references to the nested model instances of one instance (for
/// iterative default application).
fn model_child_refs<'a>(
    instance: &'a mut ModelInstance,
    schema: &ClassSchema,
) -> LmlResult<Vec<(String, &'a mut ModelInstance)>> {
    let model_attrs: BTreeMap<String, (String, bool)> = schema
        .attributes
        .iter()
        .filter_map(|attribute| match &attribute.ty {
            AttrType::Model(child) => Some((
                attribute.name.clone(),
                (child.clone(), attribute.collection),
            )),
            AttrType::Scalar(_) => None,
        })
        .collect();
    let mut children = Vec::new();
    for (name, value) in instance.fields.iter_mut() {
        let Some((child_class, collection)) = model_attrs.get(name) else {
            continue;
        };
        let polymorphic = schema.polymorphic_cases(name);
        let accepts = |child: &ModelInstance| -> bool {
            let name = if child.class_name.is_empty() {
                child_class.as_str()
            } else {
                child.class_name.as_str()
            };
            name == child_class
                || polymorphic
                    .as_ref()
                    .is_some_and(|cases| cases.iter().any(|case| case == name))
        };
        if *collection {
            if let ModelValue::List(items) = value {
                for item in items {
                    if let ModelValue::Instance(child) = item {
                        if child.class_name.is_empty() {
                            child.class_name = child_class.clone();
                        }
                        if accepts(child) {
                            children.push((child.class_name.clone(), child));
                        }
                    }
                }
            }
        } else if let ModelValue::Instance(child) = value {
            if child.class_name.is_empty() {
                child.class_name = child_class.clone();
            }
            if accepts(child) {
                children.push((child.class_name.clone(), child));
            }
        }
    }
    Ok(children)
}

#[allow(clippy::too_many_arguments)]
fn compile_class(
    name: &str,
    attributes: &[CompiledAttribute],
    xml_mappings: &[LmlSerializationMapping],
    wire_mappings: &[LmlMapping],
    xml_namespace: &Option<LmlNamespace>,
    model: &CompiledModel,
    available: &BTreeSet<String>,
    enum_names: &BTreeSet<String>,
) -> ClassSchema {
    let mut compiled_attributes = Vec::with_capacity(attributes.len());
    let mut index = BTreeMap::new();
    for attribute in attributes {
        let schema = compile_attr_schema(attribute, model, available, enum_names);
        index.insert(schema.name.clone(), compiled_attributes.len());
        compiled_attributes.push(schema);
    }
    ClassSchema {
        name: name.to_owned(),
        attributes: compiled_attributes,
        attribute_index: index,
        xml_mappings: xml_mappings.to_vec(),
        wire_mappings: wire_mappings.to_vec(),
        xml_namespace: xml_namespace.clone(),
    }
}

fn compile_attr_schema(
    attribute: &CompiledAttribute,
    model: &CompiledModel,
    available: &BTreeSet<String>,
    enum_names: &BTreeSet<String>,
) -> AttrSchema {
    let (ty, collection) = match &attribute.resolved_type {
        CompiledTypeRef::Builtin(name) => (
            AttrType::Scalar(builtin_by_name(name)),
            attribute.collection,
        ),
        CompiledTypeRef::Collection(inner) => {
            let inner_ty = match inner.as_ref() {
                CompiledTypeRef::Builtin(name) => AttrType::Scalar(builtin_by_name(name)),
                CompiledTypeRef::Model(name) => resolve_model_type(name, available, enum_names),
                CompiledTypeRef::Unknown(_) | CompiledTypeRef::Collection(_) => {
                    AttrType::Scalar(BuiltinType::String)
                }
            };
            (inner_ty, true)
        }
        CompiledTypeRef::Model(name) => (
            resolve_model_type(name, available, enum_names),
            attribute.collection,
        ),
        CompiledTypeRef::Unknown(_) => {
            (AttrType::Scalar(BuiltinType::String), attribute.collection)
        }
    };
    let min = parse_min(attribute.cardinality.as_ref(), attribute.required);
    let max = parse_max(attribute.cardinality.as_ref(), collection);
    let required = attribute.required || min >= 1;
    let values = if !attribute.values.is_empty() {
        attribute.values.clone()
    } else if let CompiledTypeRef::Model(name) = &attribute.resolved_type {
        model
            .enums
            .get(name)
            .map(|enumeration| enumeration.values.clone())
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    AttrSchema {
        name: attribute.name.clone(),
        ty,
        collection,
        required,
        min,
        max,
        default: attribute.default.clone(),
        values,
        pattern: attribute.pattern.clone(),
        render_nil: attribute.render_nil,
        xml_role: attribute.xml_role.clone(),
    }
}

fn resolve_model_type(
    name: &str,
    available: &BTreeSet<String>,
    enum_names: &BTreeSet<String>,
) -> AttrType {
    if enum_names.contains(name) {
        AttrType::Scalar(BuiltinType::String)
    } else if available.contains(name) {
        AttrType::Model(name.to_owned())
    } else {
        AttrType::Scalar(BuiltinType::String)
    }
}

fn builtin_by_name(name: &str) -> BuiltinType {
    serde_json::from_value::<BuiltinType>(serde_json::Value::String(name.to_owned()))
        .unwrap_or(BuiltinType::String)
}

fn parse_min(cardinality: Option<&super::document::LmlCardinality>, required: bool) -> u64 {
    let Some(cardinality) = cardinality else {
        return u64::from(required);
    };
    let Some(min) = cardinality.min.as_deref() else {
        return 0;
    };
    min.trim()
        .parse::<u64>()
        .unwrap_or_else(|_| u64::from(required))
}

fn parse_max(
    cardinality: Option<&super::document::LmlCardinality>,
    collection: bool,
) -> Option<u64> {
    let Some(cardinality) = cardinality else {
        return if collection { None } else { Some(1) };
    };
    match cardinality.max.as_deref() {
        None => {
            if collection {
                None
            } else {
                Some(1)
            }
        }
        Some(token) => {
            let lowered = token.trim().to_ascii_lowercase();
            if matches!(lowered.as_str(), "n" | "*" | "unbounded") {
                None
            } else {
                lowered.parse::<u64>().ok()
            }
        }
    }
}

fn mapping_matches(mapping: &LmlSerializationMapping, format: KvFormat, exact: bool) -> bool {
    match mapping.format.as_deref() {
        Some(value) if value == format.as_str() => true,
        Some("key_value") | Some("hash") if !exact => true,
        _ => false,
    }
}

fn find_kv_mapping(schema: &ClassSchema, format: KvFormat) -> Option<&LmlSerializationMapping> {
    schema
        .xml_mappings
        .iter()
        .find(|mapping| mapping_matches(mapping, format, true))
        .or_else(|| {
            schema
                .xml_mappings
                .iter()
                .find(|mapping| mapping_matches(mapping, format, false))
        })
}

struct KvRuleSet {
    rules: Vec<(String, String)>,
    key: Option<String>,
    value: Option<String>,
}

fn kv_rules(schema: &ClassSchema, format: KvFormat) -> LmlResult<KvRuleSet> {
    if let Some(mapping) = find_kv_mapping(schema, format) {
        let mut rules = Vec::new();
        let mut key = None;
        let mut value = None;
        for rule in &mapping.rules {
            match rule.kind.as_deref().unwrap_or("map") {
                "map" => {
                    let Some(field) = rule.field.clone() else {
                        continue;
                    };
                    let wire = rule.wire.clone().unwrap_or_else(|| field.clone());
                    rules.push((wire, field));
                }
                "key" => {
                    let field = rule.field.clone().ok_or_else(|| {
                        LmlError::validation(format!(
                            "class {}: map_key rule has no field",
                            schema.name
                        ))
                    })?;
                    if let Some(existing) = &key {
                        if existing != &field {
                            return Err(LmlError::validation(format!(
                                "class {}: multiple map_key rules ({existing:?}, {field:?})",
                                schema.name
                            )));
                        }
                    }
                    key = Some(field);
                }
                "value" => {
                    let field = rule.field.clone().ok_or_else(|| {
                        LmlError::validation(format!(
                            "class {}: map_value rule has no field",
                            schema.name
                        ))
                    })?;
                    if let Some(existing) = &value {
                        if existing != &field {
                            return Err(LmlError::validation(format!(
                                "class {}: multiple map_value rules ({existing:?}, {field:?})",
                                schema.name
                            )));
                        }
                    }
                    value = Some(field);
                }
                _ => {}
            }
        }
        return Ok(KvRuleSet { rules, key, value });
    }
    let wire_rules: Vec<(String, String)> = schema
        .wire_mappings
        .iter()
        .filter(|entry| {
            entry.format.as_deref().is_some_and(|value| {
                value == format.as_str() || value == "key_value" || value == "hash"
            })
        })
        .filter_map(|entry| {
            let field = entry.to.clone()?;
            let wire = entry.wire.clone().unwrap_or_else(|| field.clone());
            Some((wire, field))
        })
        .collect();
    let rules = if !wire_rules.is_empty() {
        wire_rules
    } else {
        schema
            .attributes
            .iter()
            .map(|attribute| (attribute.name.clone(), attribute.name.clone()))
            .collect()
    };
    Ok(KvRuleSet {
        rules,
        key: None,
        value: None,
    })
}

/// The compiled key-value wire name of one class attribute.
fn kv_wire_for_attribute(schema: &ClassSchema, format: KvFormat, attribute: &str) -> String {
    if let Some(mapping) = find_kv_mapping(schema, format) {
        if let Some(rule) = mapping.rules.iter().find(|rule| {
            rule.kind.as_deref().unwrap_or("map") == "map"
                && rule.field.as_deref() == Some(attribute)
        }) {
            return rule.wire.clone().unwrap_or_else(|| attribute.to_owned());
        }
    }
    if let Some(entry) = schema.wire_mappings.iter().find(|entry| {
        entry.format.as_deref().is_some_and(|value| {
            value == format.as_str() || value == "key_value" || value == "hash"
        }) && entry.to.as_deref() == Some(attribute)
    }) {
        return entry.wire.clone().unwrap_or_else(|| attribute.to_owned());
    }
    attribute.to_owned()
}

/// Build the plan-level polymorphic dispatch map from a lowered mapping
/// rule: `polymorphic_map` maps class id to discriminator wire value, and
/// `discriminator` names the wire key. Plan cases invert that to wire value
/// -> plan id.
fn rule_polymorphic_map(
    schema: &ClassSchema,
    format: KvFormat,
    attribute: &str,
) -> Option<PolymorphicMap> {
    let mapping = find_kv_mapping(schema, format)?;
    let rule = mapping.rules.iter().find(|rule| {
        rule.kind.as_deref().unwrap_or("map") == "map" && rule.field.as_deref() == Some(attribute)
    })?;
    if rule.polymorphic_map.is_empty() {
        return None;
    }
    let cases = rule
        .polymorphic_map
        .iter()
        .map(|(class, wire)| (wire.clone(), class.clone()))
        .collect();
    Some(PolymorphicMap {
        discriminator: rule
            .discriminator
            .clone()
            .unwrap_or_else(|| "type".to_owned()),
        cases,
        fallthrough: None,
    })
}

fn compile_kv_graph(
    classes: &BTreeMap<String, ClassSchema>,
    format: KvFormat,
) -> LmlResult<PlanGraph> {
    let mut graph = PlanGraph::new();
    for (name, schema) in classes {
        let ruleset = kv_rules(schema, format)?;
        let keyed = ruleset.key.is_some() || ruleset.value.is_some();
        if ruleset.value.is_some() && ruleset.key.is_none() {
            return Err(LmlError::validation(format!(
                "class {name}: map_value requires a map_key rule"
            )));
        }
        if let (Some(key), Some(value)) = (&ruleset.key, &ruleset.value) {
            if key == value {
                return Err(LmlError::validation(format!(
                    "class {name}: map_key and map_value must target different attributes ({key:?})"
                )));
            }
        }
        let keyed_target: Option<usize> = if keyed {
            let targets: Vec<usize> = ruleset
                .rules
                .iter()
                .enumerate()
                .filter_map(|(index, (_, field))| {
                    let attribute = schema.attribute(field)?;
                    (matches!(attribute.ty, AttrType::Model(_)) && attribute.collection)
                        .then_some(index)
                })
                .collect();
            match targets.as_slice() {
                [single] => Some(*single),
                [] => {
                    return Err(LmlError::validation(format!(
                        "class {name}: map_key/map_value need a map rule for a model collection attribute"
                    )))
                }
                many => {
                    let names: Vec<String> = many
                        .iter()
                        .map(|index| ruleset.rules[*index].1.clone())
                        .collect();
                    return Err(LmlError::validation(format!(
                        "class {name}: map_key/map_value target multiple model collection attributes ({}); declare one",
                        names.join(", ")
                    )));
                }
            }
        } else {
            None
        };
        let mut rows = Vec::with_capacity(ruleset.rules.len());
        for (index, (wire, field)) in ruleset.rules.iter().enumerate() {
            let wire = wire.clone();
            let field = field.clone();
            let attribute = schema.attribute(&field).ok_or_else(|| {
                LmlError::validation(format!(
                    "class {name}: mapping wire {wire:?} targets unknown attribute {field:?}"
                ))
            })?;
            let collection = attribute.collection;
            let render_nil = if attribute.render_nil {
                RenderNil::AsNil
            } else {
                RenderNil::Omit
            };
            let mut absent_action = AbsentAction::Skip;
            let mut default = None;
            if let Some(literal) = &attribute.default {
                let model_typed = matches!(attribute.ty, AttrType::Model(_));
                if model_typed && !literal.is_null() {
                    // Non-null model defaults are materialized by the
                    // executable codec's default pass; the plan row itself
                    // stays absent so the plan executor never has to synthesize
                    // a child node from a literal.
                } else {
                    absent_action = AbsentAction::Set;
                    default = Some(Box::new(literal_to_neutral(literal)));
                }
            }
            if Some(index) == keyed_target {
                let AttrType::Model(child) = &attribute.ty else {
                    unreachable!("keyed targets are model collections");
                };
                let child_schema = classes.get(child).ok_or_else(|| {
                    LmlError::validation(format!(
                        "class {name}.{field}: unknown model class {child:?}"
                    ))
                })?;
                let mut child_mappings = BTreeMap::new();
                if let Some(key) = &ruleset.key {
                    if child_schema.attribute(key).is_none() {
                        return Err(LmlError::validation(format!(
                            "class {name}.{field}: map_key targets unknown {child} attribute {key:?}"
                        )));
                    }
                    child_mappings.insert(key.clone(), ChildMapPath::Key);
                }
                if let Some(value) = &ruleset.value {
                    if child_schema.attribute(value).is_none() {
                        return Err(LmlError::validation(format!(
                            "class {name}.{field}: map_value targets unknown {child} attribute {value:?}"
                        )));
                    }
                    child_mappings.insert(value.clone(), ChildMapPath::Value);
                }
                let wire_names: BTreeMap<String, String> = child_mappings
                    .keys()
                    .map(|child_attribute| {
                        (
                            child_attribute.clone(),
                            kv_wire_for_attribute(child_schema, format, child_attribute),
                        )
                    })
                    .collect();
                let paths = child_mappings.clone();
                rows.push(KvRow::ChildMap {
                    wire,
                    attribute: field,
                    child_mappings,
                    wire_names,
                    paths,
                    keys_only: ruleset.value.is_none(),
                    attr_type: child.clone(),
                    plan: Some(child.clone()),
                    collection,
                    absent_action,
                    default,
                    render_nil: attribute.render_nil.then_some(RenderNil::AsNil),
                    render_empty: RenderNil::AsEmpty,
                    root: false,
                    custom: None,
                    value_map: None,
                    when_attribute: Default::default(),
                    unmatched: Default::default(),
                });
                continue;
            }
            match &attribute.ty {
                AttrType::Model(child) => rows.push(KvRow::Model {
                    wire,
                    attribute: field.clone(),
                    plan: child.clone(),
                    child_register: None,
                    polymorphic_map: rule_polymorphic_map(schema, format, &field),
                    scalar_members: None,
                    collection,
                    absent_action,
                    default,
                    empty_collection_default: false,
                    render_nil,
                    render_empty: RenderNil::AsEmpty,
                    render_default: false,
                    custom: None,
                    value_map: None,

                    when_attribute: Default::default(),
                    unmatched: Default::default(),
                }),
                AttrType::Scalar(builtin) => rows.push(KvRow::Scalar {
                    wire,
                    attribute: field,
                    scalar_type: ScalarType::Builtin(builtin.clone()),
                    collection,
                    absent_action,
                    default,
                    empty_collection_default: false,
                    render_nil,
                    render_empty: RenderNil::AsEmpty,
                    render_default: false,
                    custom: None,
                    value_map: None,

                    when_attribute: Default::default(),
                    unmatched: Default::default(),
                }),
            }
        }
        graph.insert(
            name.clone(),
            Plan::kv(format.plan_format(), name.clone(), None, rows, None),
        );
    }
    graph.validate().map_err(|error| match error {
        crate::plan::PlanError::Refused(refusal) => LmlError::validation(refusal.to_string()),
        other => LmlError::invalid(other.to_string()),
    })?;
    Ok(graph)
}

// ---------------------------------------------------------------------------
// Value conversions
// ---------------------------------------------------------------------------

fn literal_to_neutral(literal: &LmlLiteral) -> Value {
    Value::from(literal.as_value().clone())
}

fn node_to_value(node: &crate::lml::tree::Node) -> LmlResult<Value> {
    use crate::lml::tree::Node;
    Ok(match node {
        Node::Null => Value::Null,
        Node::Bool(flag) => Value::Bool(*flag),
        Node::Number(number) => Value::Number(number.to_string()),
        Node::String(text) => Value::String(text.clone()),
        Node::Array(items) => {
            let mut values = Vec::with_capacity(items.len());
            for item in items {
                values.push(node_to_value(item)?);
            }
            Value::Array(values)
        }
        Node::Object(entries) => {
            let mut map = ObjectMap::new();
            for (key, value) in entries {
                map.insert(key.clone(), node_to_value(value)?);
            }
            Value::Object(map)
        }
    })
}

fn collect_hydrated_models(value: &HydratedValue, out: &mut Vec<usize>) {
    match value {
        HydratedValue::Model(node_id) => out.push(*node_id),
        HydratedValue::Array(items) => {
            for item in items {
                collect_hydrated_models(item, out);
            }
        }
        _ => {}
    }
}

fn hydrated_value_to_model_value(
    value: &HydratedValue,
    built: &mut [Option<ModelInstance>],
) -> LmlResult<ModelValue> {
    Ok(match value {
        HydratedValue::Null => ModelValue::Null,
        HydratedValue::Scalar(ScalarValue::Boolean(flag)) => ModelValue::Bool(*flag),
        HydratedValue::Scalar(ScalarValue::Text { builtin, value }) => ModelValue::Text {
            builtin: builtin.clone(),
            value: value.clone(),
        },
        HydratedValue::Array(items) => {
            let mut converted = Vec::with_capacity(items.len());
            for item in items {
                converted.push(hydrated_value_to_model_value(item, built)?);
            }
            ModelValue::List(converted)
        }
        HydratedValue::Model(node_id) => {
            let instance = built
                .get_mut(*node_id)
                .and_then(|slot| slot.take())
                .ok_or_else(|| {
                    LmlError::validation(format!(
                        "hydrated document references model node {node_id} more than once"
                    ))
                })?;
            ModelValue::Instance(instance)
        }
        HydratedValue::Raw(value) => neutral_to_model_value(value),
    })
}

fn neutral_to_model_value(value: &Value) -> ModelValue {
    match value {
        Value::Null => ModelValue::Null,
        Value::Bool(flag) => ModelValue::Bool(*flag),
        Value::Number(number) => ModelValue::Number(number.clone()),
        Value::String(text) => ModelValue::string(text.clone()),
        Value::Array(items) => ModelValue::List(items.iter().map(neutral_to_model_value).collect()),
        Value::Object(map) => ModelValue::Map(
            map.entries()
                .iter()
                .map(|(key, value)| (key.clone(), neutral_to_model_value(value)))
                .collect(),
        ),
    }
}

fn hydrated_scalar_to_model(value: &HydratedValue) -> ModelValue {
    match value {
        HydratedValue::Null => ModelValue::Null,
        HydratedValue::Scalar(ScalarValue::Boolean(flag)) => ModelValue::Bool(*flag),
        HydratedValue::Scalar(ScalarValue::Text { builtin, value }) => ModelValue::Text {
            builtin: builtin.clone(),
            value: value.clone(),
        },
        HydratedValue::Array(items) => {
            ModelValue::List(items.iter().map(hydrated_scalar_to_model).collect())
        }
        HydratedValue::Raw(value) => neutral_to_model_value(value),
        HydratedValue::Model(_) => ModelValue::Null,
    }
}

fn scalar_to_neutral(value: &ModelValue) -> Option<Value> {
    match value {
        ModelValue::Bool(flag) => Some(Value::Bool(*flag)),
        ModelValue::Text { value, .. } => Some(Value::String(value.clone())),
        ModelValue::Number(number) => Some(Value::Number(number.clone())),
        _ => None,
    }
}

fn lexical_text(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::Bool(flag) => flag.to_string(),
        Value::Number(number) => number.clone(),
        Value::String(text) => text.clone(),
        _ => value.to_json_string(),
    }
}

fn model_value_to_key(value: &ModelValue) -> Option<String> {
    match value {
        ModelValue::Text { value, .. } | ModelValue::Number(value) => Some(value.clone()),
        ModelValue::Bool(flag) => Some(flag.to_string()),
        _ => None,
    }
}

fn model_value_to_neutral_scalar(
    value: &ModelValue,
    scalar_type: &ScalarType,
    attribute: &str,
) -> LmlResult<Value> {
    let builtin = match scalar_type {
        ScalarType::Builtin(builtin) => builtin,
        ScalarType::Custom(type_id) => {
            return Err(LmlError::validation(format!(
                "attribute {attribute}: custom scalar type {type_id} is not executable"
            )))
        }
    };
    if matches!(builtin, BuiltinType::Hash) {
        // The `hash` builtin carries arbitrary neutral JSON values verbatim
        // (passthrough attributes); maps and lists are valid values.
        return model_value_to_neutral_raw(value).ok_or_else(|| {
            LmlError::validation(format!(
                "attribute {attribute}: expected a JSON passthrough value"
            ))
        });
    }
    let neutral = scalar_to_neutral(value).ok_or_else(|| {
        LmlError::validation(format!("attribute {attribute}: expected a scalar value"))
    })?;
    let cast = cast_builtin(builtin, &neutral)
        .map_err(|error| execution_error_at(error, Some(attribute)))?;
    let text = match cast {
        HydratedValue::Scalar(ScalarValue::Boolean(flag)) => return Ok(Value::Bool(flag)),
        HydratedValue::Scalar(ScalarValue::Text { value, .. }) => value,
        HydratedValue::Null => return Ok(Value::Null),
        HydratedValue::Raw(value) => return Ok(value),
        HydratedValue::Array(_) | HydratedValue::Model(_) => {
            return Err(LmlError::validation(format!(
                "attribute {attribute}: scalar cast produced a non-scalar value"
            )))
        }
    };
    Ok(match builtin {
        BuiltinType::Integer
        | BuiltinType::PositiveInteger
        | BuiltinType::NonNegativeInteger
        | BuiltinType::Float => Value::Number(text),
        BuiltinType::Decimal | BuiltinType::Rational => {
            if text.parse::<serde_json::Number>().is_ok() {
                Value::Number(text)
            } else {
                Value::String(text)
            }
        }
        _ => Value::String(text),
    })
}

/// Convert a dynamic model value into its exact neutral JSON shape for the
/// `hash` (passthrough) builtin. Nested model instances have no raw
/// passthrough form and return `None`.
fn model_value_to_neutral_raw(value: &ModelValue) -> Option<Value> {
    match value {
        ModelValue::Null => Some(Value::Null),
        ModelValue::Bool(flag) => Some(Value::Bool(*flag)),
        ModelValue::Text { value, .. } => Some(Value::String(value.clone())),
        ModelValue::Number(number) => Some(Value::Number(number.clone())),
        ModelValue::List(items) => {
            let mut values = Vec::with_capacity(items.len());
            for item in items {
                values.push(model_value_to_neutral_raw(item)?);
            }
            Some(Value::Array(values))
        }
        ModelValue::Map(map) => {
            let mut object = ObjectMap::new();
            for (key, item) in map {
                object.insert(key.clone(), model_value_to_neutral_raw(item)?);
            }
            Some(Value::Object(object))
        }
        ModelValue::Instance(_) => None,
    }
}

fn render_nil_value(policy: RenderNil, collection: bool) -> Option<Value> {
    match policy {
        RenderNil::Omit => None,
        RenderNil::AsNil => Some(Value::Null),
        RenderNil::AsEmpty | RenderNil::AsBlank => Some(if collection {
            Value::Array(Vec::new())
        } else {
            Value::String(String::new())
        }),
    }
}

fn value_to_yaml(value: &Value) -> serde_yaml::Value {
    use serde_yaml::Value as Yaml;
    match value {
        Value::Null => Yaml::Null,
        Value::Bool(flag) => Yaml::Bool(*flag),
        Value::Number(number) => {
            if let Ok(integer) = number.parse::<i64>() {
                Yaml::Number(integer.into())
            } else if let Ok(integer) = number.parse::<u64>() {
                Yaml::Number(integer.into())
            } else if let Ok(float) = number.parse::<f64>() {
                if float.is_finite() {
                    Yaml::Number(serde_yaml::Number::from(float))
                } else {
                    Yaml::String(number.clone())
                }
            } else {
                Yaml::String(number.clone())
            }
        }
        Value::String(text) => Yaml::String(text.clone()),
        Value::Array(items) => Yaml::Sequence(items.iter().map(value_to_yaml).collect()),
        Value::Object(map) => {
            let mut mapping = serde_yaml::Mapping::new();
            for (key, value) in map.entries() {
                mapping.insert(Yaml::String(key.clone()), value_to_yaml(value));
            }
            Yaml::Mapping(mapping)
        }
    }
}

fn check_value_tree(bounds: &LmlSecurityBounds, value: &Value) -> Result<(), BoundError> {
    let mut stack = vec![(value, 0usize)];
    let mut nodes = 0usize;
    while let Some((node, depth)) = stack.pop() {
        nodes += 1;
        bounds.check_node_count(nodes)?;
        match node {
            Value::Array(items) => {
                let depth = depth + 1;
                bounds.check_tree_depth(depth)?;
                bounds.check_collection_length(items.len())?;
                for item in items.iter().rev() {
                    stack.push((item, depth));
                }
            }
            Value::Object(map) => {
                let depth = depth + 1;
                bounds.check_tree_depth(depth)?;
                for (_, item) in map.entries() {
                    stack.push((item, depth));
                }
            }
            _ => {}
        }
    }
    Ok(())
}

fn check_value_walker(bounds: &LmlSecurityBounds, value: &Value) -> Result<(), BoundError> {
    let mut stack = vec![(value, 0usize)];
    while let Some((node, depth)) = stack.pop() {
        match node {
            Value::Array(items) => {
                let depth = depth + 1;
                bounds.check_recursion_depth(depth)?;
                for item in items {
                    stack.push((item, depth));
                }
            }
            Value::Object(map) => {
                let depth = depth + 1;
                bounds.check_recursion_depth(depth)?;
                for (_, item) in map.entries() {
                    stack.push((item, depth));
                }
            }
            _ => {}
        }
    }
    Ok(())
}

fn execution_error_at(error: ExecutionError, context: Option<&str>) -> LmlError {
    let kinned = match &error {
        ExecutionError::Cast { .. } => LmlErrorKind::Cast,
        _ => LmlErrorKind::Invalid,
    };
    let message = match context {
        Some(context) => format!("{context}: {error}"),
        None => error.to_string(),
    };
    LmlError::new(kinned, message)
}
