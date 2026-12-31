//! Portable RDF vocabulary and linked-data transform (JSON-LD / YAML-LD).
//!
//! Ruby's RDF mapping DSL binds Ruby classes, namespace classes and subject
//! Procs. The portable Rust contract represents the same declarations as data:
//! namespaces, predicated rules, member rules and a `{attribute}` subject
//! template. The linked-data transform produces and consumes the same JSON
//! value shapes as `Lutaml::Rdf::LinkedDataTransform`.

use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::fmt;

/// The RDF type predicate IRI.
pub const RDF_TYPE: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#type";
/// The XML Schema integer datatype IRI.
pub const XSD_INTEGER: &str = "http://www.w3.org/2001/XMLSchema#integer";
/// The XML Schema double datatype IRI.
pub const XSD_DOUBLE: &str = "http://www.w3.org/2001/XMLSchema#double";
/// The XML Schema boolean datatype IRI.
pub const XSD_BOOLEAN: &str = "http://www.w3.org/2001/XMLSchema#boolean";

/// A named RDF namespace (Ruby `Rdf::Namespace` subclass metadata).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Namespace {
    pub uri: String,
    pub prefix: String,
}

impl Namespace {
    pub fn new(uri: impl Into<String>, prefix: impl Into<String>) -> Self {
        Self {
            uri: uri.into(),
            prefix: prefix.into(),
        }
    }

    /// Expands `prefix:local` through the supplied set, or returns the input.
    pub fn resolve_compact_iri(compact: &str, namespaces: &[Namespace]) -> String {
        let Some((prefix, local)) = compact.split_once(':') else {
            return compact.to_owned();
        };
        namespaces
            .iter()
            .find(|namespace| namespace.prefix == prefix)
            .map(|namespace| format!("{}{local}", namespace.uri))
            .unwrap_or_else(|| compact.to_owned())
    }
}

/// Prefix-indexed namespace table in insertion order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NamespaceSet {
    namespaces: Vec<Namespace>,
}

impl NamespaceSet {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn from_namespaces(
        namespaces: impl IntoIterator<Item = Namespace>,
    ) -> Result<Self, RdfError> {
        let mut set = Self::new();
        for namespace in namespaces {
            set.add(namespace)?;
        }
        Ok(set)
    }

    pub fn add(&mut self, namespace: Namespace) -> Result<(), RdfError> {
        if let Some(existing) = self
            .namespaces
            .iter()
            .find(|candidate| candidate.prefix == namespace.prefix)
        {
            if existing != &namespace {
                return Err(RdfError::Protocol(format!(
                    "Prefix '{}' conflicts: {} vs {}",
                    namespace.prefix, existing.uri, namespace.uri
                )));
            }
            return Ok(());
        }
        self.namespaces.push(namespace);
        Ok(())
    }

    pub fn get(&self, prefix: &str) -> Option<&Namespace> {
        self.namespaces
            .iter()
            .find(|namespace| namespace.prefix == prefix)
    }

    pub fn iter(&self) -> impl Iterator<Item = &Namespace> {
        self.namespaces.iter()
    }

    pub fn len(&self) -> usize {
        self.namespaces.len()
    }

    pub fn is_empty(&self) -> bool {
        self.namespaces.is_empty()
    }

    pub fn resolve_compact_iri(&self, compact: &str) -> String {
        Namespace::resolve_compact_iri(compact, &self.namespaces)
    }

    /// Compacts a full IRI to `prefix:local` using the first matching namespace.
    pub fn compact(&self, full_uri: &str) -> Option<String> {
        self.namespaces.iter().find_map(|namespace| {
            full_uri
                .strip_prefix(&namespace.uri)
                .map(|local| format!("{}:{local}", namespace.prefix))
        })
    }

    pub fn merge(&mut self, other: &NamespaceSet) -> Result<(), RdfError> {
        for namespace in &other.namespaces {
            self.add(namespace.clone())?;
        }
        Ok(())
    }
}

/// An RDF IRI value.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Iri(pub String);

impl Iri {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn expand(&self, namespaces: &NamespaceSet) -> String {
        namespaces.resolve_compact_iri(&self.0)
    }

    pub fn compact(&self, namespaces: &NamespaceSet) -> Option<String> {
        namespaces.compact(&self.0)
    }
}

impl fmt::Display for Iri {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// An RDF literal with an optional datatype or language tag.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Literal {
    pub value: String,
    pub datatype: Option<String>,
    pub language: Option<String>,
}

impl Literal {
    pub fn new(value: impl Into<String>) -> Self {
        Self {
            value: value.into(),
            datatype: None,
            language: None,
        }
    }

    pub fn with_language(value: impl Into<String>, language: impl Into<String>) -> Self {
        Self {
            value: value.into(),
            datatype: None,
            language: Some(language.into()),
        }
    }

    pub fn with_datatype(value: impl Into<String>, datatype: impl Into<String>) -> Self {
        Self {
            value: value.into(),
            datatype: Some(datatype.into()),
            language: None,
        }
    }

    /// Turtle spelling with Ruby `Rdf::Literal#to_turtle` escaping.
    pub fn to_turtle(&self) -> String {
        let escaped = escape_turtle(&self.value);
        if let Some(language) = &self.language {
            format!("\"{escaped}\"@{language}")
        } else if let Some(datatype) = &self.datatype {
            format!("\"{escaped}\"^^<{datatype}>")
        } else {
            format!("\"{escaped}\"")
        }
    }

    /// JSON-LD term shape: plain value, or `@value` with `@language`/`@type`.
    pub fn to_jsonld_term(&self) -> Value {
        if let (Some(language), None) = (&self.language, &self.datatype) {
            let mut map = Map::new();
            map.insert("@value".into(), Value::String(self.value.clone()));
            map.insert("@language".into(), Value::String(language.clone()));
            Value::Object(map)
        } else if let Some(datatype) = &self.datatype {
            let mut map = Map::new();
            map.insert("@value".into(), Value::String(self.value.clone()));
            map.insert("@type".into(), Value::String(datatype.clone()));
            Value::Object(map)
        } else {
            Value::String(self.value.clone())
        }
    }
}

fn escape_turtle(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            other => out.push(other),
        }
    }
    out
}

/// How a predicate value is represented in linked data.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum PredicateKind {
    #[default]
    Plain,
    LangTagged,
    UriReference,
}

/// One `predicate` mapping rule.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PredicateRule {
    pub predicate_name: String,
    /// The namespace URI the predicate belongs to.
    pub namespace_uri: String,
    pub to: String,
    pub kind: PredicateKind,
}

impl PredicateRule {
    pub fn new(
        predicate_name: impl Into<String>,
        namespace_uri: impl Into<String>,
        to: impl Into<String>,
    ) -> Self {
        Self {
            predicate_name: predicate_name.into(),
            namespace_uri: namespace_uri.into(),
            to: to.into(),
            kind: PredicateKind::Plain,
        }
    }

    pub fn uri(&self) -> String {
        format!("{}{}", self.namespace_uri, self.predicate_name)
    }

    pub fn lang_tagged(mut self) -> Self {
        self.kind = PredicateKind::LangTagged;
        self
    }

    pub fn uri_reference(mut self) -> Self {
        self.kind = PredicateKind::UriReference;
        self
    }

    pub fn prefixed_name(&self, prefixes: &NamespaceSet) -> Option<String> {
        prefixes
            .iter()
            .find(|namespace| namespace.uri == self.namespace_uri)
            .map(|namespace| format!("{}:{}", namespace.prefix, self.predicate_name))
    }
}

/// One `members` rule linking nested model values.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemberRule {
    pub attr_name: String,
    pub predicate_name: Option<String>,
    pub namespace_uri: Option<String>,
    pub link: Option<String>,
}

impl MemberRule {
    pub fn new(attr_name: impl Into<String>) -> Self {
        Self {
            attr_name: attr_name.into(),
            predicate_name: None,
            namespace_uri: None,
            link: None,
        }
    }

    pub fn with_predicate(
        mut self,
        name: impl Into<String>,
        namespace_uri: impl Into<String>,
    ) -> Self {
        self.predicate_name = Some(name.into());
        self.namespace_uri = Some(namespace_uri.into());
        self
    }

    pub fn with_link(mut self, link: impl Into<String>) -> Self {
        self.link = Some(link.into());
        self
    }

    pub fn linked(&self) -> bool {
        self.predicate_name.is_some() || self.link.is_some()
    }

    pub fn linked_predicate_uri(&self) -> Option<String> {
        self.predicate_name.as_ref().and_then(|name| {
            self.namespace_uri
                .as_ref()
                .map(|uri| format!("{uri}{name}"))
        })
    }

    /// Predicate URI for a link declaration resolved through the namespace set.
    pub fn link_predicate_uri(&self, namespaces: &NamespaceSet) -> Option<String> {
        if self.predicate_name.is_some() {
            return self.linked_predicate_uri();
        }
        self.link.as_ref().map(|link| {
            if link.contains(':') {
                namespaces.resolve_compact_iri(link)
            } else {
                link.clone()
            }
        })
    }

    /// The resource key used in JSON-LD for linked members.
    pub fn member_key(&self) -> String {
        if let Some(name) = &self.predicate_name {
            name.clone()
        } else if let Some(link) = &self.link {
            link.split(':').next_back().unwrap_or(link).to_owned()
        } else {
            self.attr_name.clone()
        }
    }
}

/// A portable RDF mapping declaration.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RdfMapping {
    pub namespaces: NamespaceSet,
    /// Portable `{attribute}` subject template; arbitrary Ruby Procs are host-only.
    pub subject: Option<String>,
    pub types: Vec<String>,
    pub predicates: Vec<PredicateRule>,
    pub members: Vec<MemberRule>,
}

impl RdfMapping {
    pub fn namespace(&mut self, namespace: Namespace) -> Result<(), RdfError> {
        self.namespaces.add(namespace)
    }

    pub fn subject(mut self, template: impl Into<String>) -> Self {
        self.subject = Some(template.into());
        self
    }

    pub fn types(mut self, types: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.types = types.into_iter().map(Into::into).collect();
        self
    }

    pub fn predicate(mut self, rule: PredicateRule) -> Self {
        self.predicates.push(rule);
        self
    }

    pub fn member(mut self, rule: MemberRule) -> Self {
        self.members.push(rule);
        self
    }

    pub fn has_types_or_predicates(&self) -> bool {
        !self.types.is_empty() || !self.predicates.is_empty()
    }

    /// Resolves the portable subject template against one model object.
    pub fn resolve_subject(&self, instance: &Value) -> Result<Option<String>, RdfError> {
        let Some(template) = &self.subject else {
            return Ok(None);
        };
        let mut out = String::new();
        let mut rest = template.as_str();
        while let Some(open) = rest.find('{') {
            out.push_str(&rest[..open]);
            let after = &rest[open + 1..];
            let Some(close) = after.find('}') else {
                return Err(RdfError::Protocol(format!(
                    "subject template {template:?} has an unclosed placeholder"
                )));
            };
            let attribute = &after[..close];
            let Some(value) = instance.get(attribute).and_then(Value::as_str) else {
                return Err(RdfError::Protocol(format!(
                    "subject template attribute {attribute:?} is not a string value"
                )));
            };
            out.push_str(value);
            rest = &after[close + 1..];
        }
        out.push_str(rest);
        Ok(Some(out))
    }
}

/// A model mapping with its member attribute mappings (Ruby class links).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RdfModel {
    pub mapping: RdfMapping,
    /// Nested model mappings keyed by the member attribute name.
    pub member_models: BTreeMap<String, RdfModel>,
    /// Attributes declared as collections (Ruby model attributes with
    /// `collection: true`); scalar transform values wrap into arrays.
    pub collections: Vec<String>,
}

impl RdfModel {
    pub fn new(mapping: RdfMapping) -> Self {
        Self {
            mapping,
            member_models: BTreeMap::new(),
            collections: Vec::new(),
        }
    }

    pub fn with_member(mut self, attr: impl Into<String>, model: RdfModel) -> Self {
        self.member_models.insert(attr.into(), model);
        self
    }

    /// Marks one attribute as a collection (scalar values become one-item
    /// arrays and have no effect on values already arrays).
    pub fn collection(mut self, attr: impl Into<String>) -> Self {
        let attr = attr.into();
        if !self.collections.contains(&attr) {
            self.collections.push(attr);
        }
        self
    }
}

/// Named RDF/linked-data failures.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RdfError {
    Protocol(String),
    Parse(String),
}

impl fmt::Display for RdfError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Protocol(message) | Self::Parse(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for RdfError {}

fn stringify_scalar(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Bool(flag) => flag.to_string(),
        Value::Number(number) => number.to_string(),
        other => other.to_string(),
    }
}

fn extract_language(value: &Value) -> Option<String> {
    value
        .as_object()
        .and_then(|map| map.get("@language"))
        .and_then(Value::as_str)
        .map(str::to_owned)
}

fn language_value(value: &Value) -> String {
    value
        .as_object()
        .and_then(|map| map.get("@value"))
        .and_then(Value::as_str)
        .map(str::to_owned)
        .unwrap_or_else(|| stringify_scalar(value))
}

fn serialize_rdf_value(value: &Value) -> Value {
    match value {
        Value::Array(items) => Value::Array(items.iter().map(serialize_rdf_value).collect()),
        Value::Number(_) | Value::Bool(_) => value.clone(),
        Value::String(text) => Value::String(text.clone()),
        Value::Null => Value::Null,
        other => Value::String(stringify_scalar(other)),
    }
}

fn serialize_predicate_value(value: &Value, rule: &PredicateRule) -> Value {
    match rule.kind {
        PredicateKind::UriReference => match value {
            Value::Array(items) => Value::Array(
                items
                    .iter()
                    .map(|item| {
                        let mut map = Map::new();
                        map.insert("@id".into(), Value::String(stringify_scalar(item)));
                        Value::Object(map)
                    })
                    .collect(),
            ),
            other => {
                let mut map = Map::new();
                map.insert("@id".into(), Value::String(stringify_scalar(other)));
                Value::Object(map)
            }
        },
        PredicateKind::LangTagged => match value {
            Value::Array(items) => {
                let mut map = Map::new();
                for item in items {
                    if let Some(language) = extract_language(item) {
                        map.insert(language, Value::String(language_value(item)));
                    }
                }
                if map.is_empty() {
                    Value::Null
                } else {
                    Value::Object(map)
                }
            }
            other => match extract_language(other) {
                Some(language) => {
                    let mut map = Map::new();
                    map.insert(language, Value::String(language_value(other)));
                    Value::Object(map)
                }
                None => Value::String(stringify_scalar(other)),
            },
        },
        PredicateKind::Plain => serialize_rdf_value(value),
    }
}

fn context_term_definition(rule: &PredicateRule) -> Value {
    match rule.kind {
        PredicateKind::Plain => Value::String(rule.uri()),
        PredicateKind::UriReference => {
            let mut map = Map::new();
            map.insert("@id".into(), Value::String(rule.uri()));
            map.insert("@type".into(), Value::String("@id".into()));
            Value::Object(map)
        }
        PredicateKind::LangTagged => {
            let mut map = Map::new();
            map.insert("@id".into(), Value::String(rule.uri()));
            map.insert("@container".into(), Value::String("@language".into()));
            Value::Object(map)
        }
    }
}

fn build_context_from_mapping(mapping: &RdfMapping) -> Map<String, Value> {
    let mut context = Map::new();
    for namespace in mapping.namespaces.iter() {
        context.insert(
            namespace.prefix.clone(),
            Value::String(namespace.uri.clone()),
        );
    }
    for rule in &mapping.predicates {
        context.insert(rule.predicate_name.clone(), context_term_definition(rule));
    }
    for member in &mapping.members {
        if let (Some(name), Some(uri)) = (&member.predicate_name, member.linked_predicate_uri()) {
            let mut map = Map::new();
            map.insert("@id".into(), Value::String(uri));
            map.insert("@type".into(), Value::String("@id".into()));
            context.insert(name.clone(), Value::Object(map));
        }
    }
    context
}

fn each_member<'a>(instance: &'a Value, attr: &str) -> Vec<&'a Value> {
    match instance.get(attr) {
        Some(Value::Array(items)) => items.iter().collect(),
        Some(Value::Null) | None => Vec::new(),
        Some(value) => vec![value],
    }
}

fn build_resource_data(instance: &Value, model: &RdfModel) -> Result<Map<String, Value>, RdfError> {
    let mapping = &model.mapping;
    let mut result = Map::new();
    if !mapping.types.is_empty() {
        let types: Vec<Value> = mapping
            .types
            .iter()
            .map(|value| Value::String(value.clone()))
            .collect();
        result.insert(
            "@type".into(),
            if types.len() == 1 {
                types.into_iter().next().expect("one type")
            } else {
                Value::Array(types)
            },
        );
    }
    if let Some(subject) = mapping.resolve_subject(instance)? {
        result.insert("@id".into(), Value::String(subject));
    }
    for rule in &mapping.predicates {
        let Some(value) = instance.get(&rule.to) else {
            continue;
        };
        if value.is_null() || value.as_str() == Some("") {
            continue;
        }
        result.insert(
            rule.predicate_name.clone(),
            serialize_predicate_value(value, rule),
        );
    }
    for member in &mapping.members {
        if !member.linked() {
            continue;
        }
        let Some(child) = model.member_models.get(&member.attr_name) else {
            continue;
        };
        let mut refs = Vec::new();
        for value in each_member(instance, &member.attr_name) {
            if let Some(uri) = child.mapping.resolve_subject(value)? {
                let mut reference = Map::new();
                reference.insert("@id".into(), Value::String(uri));
                refs.push(Value::Object(reference));
            }
        }
        if !refs.is_empty() {
            result.insert(member.member_key(), Value::Array(refs));
        }
    }
    Ok(result)
}

fn collect_resources(
    instance: &Value,
    model: &RdfModel,
    graph: &mut Vec<Value>,
) -> Result<(), RdfError> {
    let resource = build_resource_data(instance, model)?;
    if !resource.is_empty() {
        graph.push(Value::Object(resource));
    }
    for member in &model.mapping.members {
        let Some(child) = model.member_models.get(&member.attr_name) else {
            continue;
        };
        for value in each_member(instance, &member.attr_name) {
            collect_resources(value, child, graph)?;
        }
    }
    Ok(())
}

fn merge_context_from_model(instance: &Value, model: &RdfModel, context: &mut Map<String, Value>) {
    for (key, value) in build_context_from_mapping(&model.mapping) {
        context.insert(key, value);
    }
    for member in &model.mapping.members {
        let Some(child) = model.member_models.get(&member.attr_name) else {
            continue;
        };
        for value in each_member(instance, &member.attr_name) {
            merge_context_from_model(value, child, context);
        }
    }
}

/// Ruby `LinkedDataTransform#model_to_data`.
pub fn model_to_data(instance: &Value, model: &RdfModel) -> Result<Value, RdfError> {
    let mapping = &model.mapping;
    let mut context = Map::new();
    merge_context_from_model(instance, model, &mut context);
    if !mapping.members.is_empty() {
        let mut graph = Vec::new();
        collect_resources(instance, model, &mut graph)?;
        let mut document = Map::new();
        document.insert("@context".into(), Value::Object(context));
        document.insert("@graph".into(), Value::Array(graph));
        return Ok(Value::Object(document));
    }
    let data = build_resource_data(instance, model)?;
    let mut document = Map::new();
    document.insert("@context".into(), Value::Object(context));
    for (key, value) in data {
        document.insert(key, value);
    }
    Ok(Value::Object(document))
}

/// Ruby `LinkedDataTransform#data_to_model`.
pub fn data_to_model(data: &Value, model: &RdfModel) -> Value {
    let mapping = &model.mapping;
    let mut hash = data.as_object().cloned().unwrap_or_default();
    if let Some(first) = hash
        .get("@graph")
        .and_then(Value::as_array)
        .and_then(|graph| graph.first())
    {
        hash = first.as_object().cloned().unwrap_or_default();
    }
    let mut attrs = Map::new();
    for rule in &mapping.predicates {
        let Some(value) = hash.get(&rule.predicate_name) else {
            continue;
        };
        if value.is_null() {
            continue;
        }
        let converted = if rule.kind == PredicateKind::LangTagged {
            match value.as_object() {
                Some(map) => Value::Array(map.values().cloned().collect()),
                None => value.clone(),
            }
        } else {
            value.clone()
        };
        let converted = if model.collections.contains(&rule.to) && !converted.is_array() {
            Value::Array(vec![converted])
        } else {
            converted
        };
        attrs.insert(rule.to.clone(), converted);
    }
    Value::Object(attrs)
}
