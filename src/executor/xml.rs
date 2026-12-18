//! XML plan execution over a neutral XML document tree.
//!
//! Hydration and emission consume the compiled XML row vocabulary (`XmlRow`)
//! and the same arena model (`HydratedDocument`) the key-value frame-stack
//! executor produces. Bytes cross the lane boundary through `crate::lanes`
//! (leptris-rs when the `leptris` feature is enabled); this module implements
//! the plan-row operations themselves so the executor supports XML plans even
//! in the default feature build (where callers pass the neutral XML tree).

use super::{
    ExecutionError, Executor, FieldValue, HydratedDocument, HydratedModel, HydratedValue, NodeId,
};
use crate::contracts::BuiltinType;
use crate::plan::{PlanGraph, Refusal, ScalarType, XmlNamespaceForm, XmlRow, XmlRowKind};
use crate::value::{ObjectMap, Value};
use std::collections::BTreeMap;

/// A qualified XML name.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct XmlName {
    pub local: String,
    pub namespace: Option<String>,
    pub prefix: Option<String>,
}

impl XmlName {
    pub fn plain(local: impl Into<String>) -> Self {
        Self {
            local: local.into(),
            namespace: None,
            prefix: None,
        }
    }

    pub fn qualified(
        local: impl Into<String>,
        namespace: Option<String>,
        prefix: Option<String>,
    ) -> Self {
        Self {
            local: local.into(),
            namespace,
            prefix,
        }
    }

    /// Parse a wire spelling (`local`, `p:local`, or `{uri}local`).
    pub fn parse(spelling: &str) -> Self {
        if let Some(rest) = spelling.strip_prefix('{') {
            if let Some((uri, local)) = rest.split_once('}') {
                return Self::qualified(local, Some(uri.to_owned()), None);
            }
        }
        if let Some((prefix, local)) = spelling.split_once(':') {
            return Self::qualified(local, None, Some(prefix.to_owned()));
        }
        Self::plain(spelling)
    }

    pub fn wire_name(&self) -> String {
        match &self.prefix {
            Some(prefix) if !prefix.is_empty() => format!("{prefix}:{}", self.local),
            _ => self.local.clone(),
        }
    }
}

/// One XML attribute.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct XmlAttribute {
    pub name: XmlName,
    pub value: String,
}

/// One namespace declaration on an element (`prefix = None` is the default
/// namespace).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct XmlNamespaceDecl {
    pub prefix: Option<String>,
    pub uri: String,
}

/// One child node of an XML element.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum XmlNode {
    Element(XmlElement),
    Text(String),
    CData(String),
    Comment(String),
    ProcessingInstruction { target: String, data: String },
}

/// One XML element.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct XmlElement {
    pub name: XmlName,
    pub namespaces: Vec<XmlNamespaceDecl>,
    pub attributes: Vec<XmlAttribute>,
    pub content: Vec<XmlNode>,
}

impl XmlElement {
    pub fn new(name: XmlName) -> Self {
        Self {
            name,
            namespaces: Vec::new(),
            attributes: Vec::new(),
            content: Vec::new(),
        }
    }

    /// Child elements in document order.
    pub fn child_elements(&self) -> impl Iterator<Item = &XmlElement> {
        self.content.iter().filter_map(|node| match node {
            XmlNode::Element(element) => Some(element),
            _ => None,
        })
    }

    /// Direct text runs (ordinary text nodes).
    pub fn text_runs(&self) -> Vec<&str> {
        self.content
            .iter()
            .filter_map(|node| match node {
                XmlNode::Text(text) => Some(text.as_str()),
                _ => None,
            })
            .collect()
    }

    /// Direct CDATA runs.
    pub fn cdata_runs(&self) -> Vec<&str> {
        self.content
            .iter()
            .filter_map(|node| match node {
                XmlNode::CData(text) => Some(text.as_str()),
                _ => None,
            })
            .collect()
    }

    /// The lexical value of a scalar element under a `cdata` rule flag.
    /// `None` means the source reads the element as nil (mixed text/CDATA or
    /// more than one text run split by comments/processing instructions).
    pub fn leaf_text(&self, cdata_rule: bool) -> Option<String> {
        if cdata_rule {
            let runs = self.cdata_runs();
            if runs.is_empty() {
                return Some(String::new());
            }
            return Some(runs.concat());
        }
        let texts = self.text_runs();
        let cdatas = self.cdata_runs();
        if !texts.is_empty() && !cdatas.is_empty() {
            return None;
        }
        if !cdatas.is_empty() {
            return Some(cdatas.concat());
        }
        // More than one text run separated by comments/PIs reads as nil for a
        // scalar element; adjacent text nodes are merged by parsers.
        if texts.len() > 1 {
            return None;
        }
        Some(texts.first().copied().unwrap_or("").to_owned())
    }

    pub fn text_content(&self) -> String {
        let mut out = String::new();
        for node in &self.content {
            match node {
                XmlNode::Text(text) | XmlNode::CData(text) => out.push_str(text),
                _ => {}
            }
        }
        out
    }

    pub fn attribute(
        &self,
        names: &[String],
        ns: Option<&XmlNamespaceForm>,
    ) -> Option<&XmlAttribute> {
        self.attributes
            .iter()
            .find(|attribute| name_matches(&attribute.name, names, ns))
    }
}

/// A complete XML document.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct XmlDocument {
    pub root: XmlElement,
}

impl XmlDocument {
    pub fn new(root: XmlElement) -> Self {
        Self { root }
    }

    /// Parse the neutral XML tree representation.
    ///
    /// Shape:
    /// ```json
    /// {
    ///   "name": "root", "prefix": "p", "namespace": "urn:x",
    ///   "namespaces": {"p": "urn:x"},
    ///   "attributes": [{"name": "id", "value": "1"}],
    ///   "content": ["text", {"name": "child", "namespace": "urn:x"}]
    /// }
    /// ```
    /// `name` also accepts `p:local` or `{uri}local`. An attribute map
    /// (`"attributes": {"id": "1"}`) is accepted as shorthand.
    pub fn from_value(value: &Value) -> Result<Self, ExecutionError> {
        let root_value = match value {
            Value::Object(map) if map.len() == 1 && map.contains_key("xml") => {
                map.get("xml").expect("checked key")
            }
            other => other,
        };
        let root = element_from_value(root_value, &BTreeMap::new())?;
        Ok(Self { root })
    }

    /// Render the neutral XML tree representation.
    pub fn to_value(&self) -> Value {
        element_to_value(&self.root)
    }
}

fn resolve_prefix(prefix: &str, scope: &BTreeMap<String, String>) -> Option<String> {
    if prefix == "xml" {
        return Some("http://www.w3.org/XML/1998/namespace".into());
    }
    scope.get(prefix).cloned()
}

fn qualify_from_parts(
    local: &str,
    prefix: Option<&str>,
    namespace: Option<&str>,
    scope: &BTreeMap<String, String>,
    is_attribute: bool,
) -> Result<XmlName, ExecutionError> {
    let uri = match namespace {
        Some("") => None,
        Some(uri) => Some(uri.to_owned()),
        None => match prefix {
            Some(prefix) if !prefix.is_empty() => resolve_prefix(prefix, scope),
            _ if !is_attribute => scope.get("").cloned(),
            _ => None,
        },
    };
    Ok(XmlName::qualified(
        local,
        uri,
        prefix.filter(|p| !p.is_empty()).map(str::to_owned),
    ))
}

fn element_from_value(
    value: &Value,
    parent_scope: &BTreeMap<String, String>,
) -> Result<XmlElement, ExecutionError> {
    let map = value
        .as_object()
        .ok_or_else(|| ExecutionError::InvalidInput {
            detail: "xml element must be an object".into(),
        })?;
    let raw_name =
        map.get("name")
            .and_then(Value::as_str)
            .ok_or_else(|| ExecutionError::InvalidInput {
                detail: "xml element requires a string name".into(),
            })?;
    let declared_prefix = map.get("prefix").and_then(Value::as_str);
    let declared_ns = map.get("namespace").and_then(Value::as_str);

    let mut namespaces = Vec::new();
    if let Some(Value::Object(map)) = map.get("namespaces") {
        for (prefix, uri) in map.entries() {
            if let Some(uri) = uri.as_str() {
                namespaces.push(XmlNamespaceDecl {
                    prefix: (!prefix.is_empty()).then(|| prefix.clone()),
                    uri: uri.to_owned(),
                });
            }
        }
    } else if let Some(Value::Array(items)) = map.get("namespaces") {
        for item in items {
            if let (Some(prefix), Some(uri)) = (
                item.get("prefix").and_then(Value::as_str),
                item.get("uri").and_then(Value::as_str),
            ) {
                namespaces.push(XmlNamespaceDecl {
                    prefix: (!prefix.is_empty()).then(|| prefix.to_owned()),
                    uri: uri.to_owned(),
                });
            }
        }
    }

    let mut scope = parent_scope.clone();
    for decl in &namespaces {
        scope.insert(decl.prefix.clone().unwrap_or_default(), decl.uri.clone());
    }

    let parsed = XmlName::parse(raw_name);
    let local = parsed.local;
    let prefix = declared_prefix.map(str::to_owned).or(parsed.prefix.clone());
    let namespace = declared_ns.map(str::to_owned).or(parsed.namespace.clone());
    if let Some(prefix) = &prefix {
        if let Some(uri) = namespace.as_ref() {
            if !namespaces
                .iter()
                .any(|decl| decl.prefix.as_deref() == Some(prefix.as_str()) && decl.uri == *uri)
            {
                // Preserve the effective spelling declaration derived from
                // the source name/namespace fields.
                namespaces.push(XmlNamespaceDecl {
                    prefix: Some(prefix.clone()),
                    uri: uri.clone(),
                });
            }
            scope.insert(prefix.clone(), uri.clone());
        }
    } else if let Some(uri) = namespace.as_ref() {
        if !namespaces
            .iter()
            .any(|decl| decl.prefix.is_none() && decl.uri == *uri)
        {
            namespaces.push(XmlNamespaceDecl {
                prefix: None,
                uri: uri.clone(),
            });
        }
        scope.insert(String::new(), uri.clone());
    }
    let name = qualify_from_parts(
        &local,
        prefix.as_deref(),
        namespace.as_deref(),
        &scope,
        false,
    )?;

    let mut attributes = Vec::new();
    match map.get("attributes") {
        Some(Value::Object(attrs)) => {
            for (key, value) in attrs.entries() {
                let parsed = XmlName::parse(key);
                let attr_name = qualify_from_parts(
                    &parsed.local,
                    parsed.prefix.as_deref(),
                    parsed.namespace.as_deref(),
                    &scope,
                    true,
                )?;
                attributes.push(XmlAttribute {
                    name: attr_name,
                    value: scalar_text(value)?,
                });
            }
        }
        Some(Value::Array(items)) => {
            for item in items {
                let attr_map = item
                    .as_object()
                    .ok_or_else(|| ExecutionError::InvalidInput {
                        detail: "xml attribute must be an object".into(),
                    })?;
                let raw = attr_map
                    .get("name")
                    .and_then(Value::as_str)
                    .ok_or_else(|| ExecutionError::InvalidInput {
                        detail: "xml attribute requires a name".into(),
                    })?;
                let value = attr_map
                    .get("value")
                    .map(scalar_text)
                    .transpose()?
                    .unwrap_or_default();
                let parsed = XmlName::parse(raw);
                let prefix = attr_map
                    .get("prefix")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
                    .or(parsed.prefix.clone());
                let namespace = attr_map
                    .get("namespace")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
                    .or(parsed.namespace.clone());
                let name = qualify_from_parts(
                    &parsed.local,
                    prefix.as_deref(),
                    namespace.as_deref(),
                    &scope,
                    true,
                )?;
                attributes.push(XmlAttribute { name, value });
            }
        }
        Some(_) => {
            return Err(ExecutionError::InvalidInput {
                detail: "xml attributes must be an object or array".into(),
            });
        }
        None => {}
    }

    let mut content = Vec::new();
    if let Some(text) = map.get("text") {
        let text = scalar_text(text)?;
        if !text.is_empty() {
            content.push(XmlNode::Text(text));
        }
    }
    if let Some(children) = map.get("content").or_else(|| map.get("children")) {
        let items = children
            .as_array()
            .ok_or_else(|| ExecutionError::InvalidInput {
                detail: "xml content must be an array".into(),
            })?;
        for item in items {
            content.push(node_from_value(item, &scope)?);
        }
    }

    Ok(XmlElement {
        name,
        namespaces,
        attributes,
        content,
    })
}

fn node_from_value(
    value: &Value,
    scope: &BTreeMap<String, String>,
) -> Result<XmlNode, ExecutionError> {
    match value {
        Value::String(text) => Ok(XmlNode::Text(text.clone())),
        Value::Object(map) => {
            if let Some(text) = map.get("text").and_then(Value::as_str) {
                if map.len() == 1 {
                    return Ok(XmlNode::Text(text.to_owned()));
                }
            }
            if let Some(text) = map.get("cdata").and_then(Value::as_str) {
                return Ok(XmlNode::CData(text.to_owned()));
            }
            if let Some(text) = map.get("comment").and_then(Value::as_str) {
                return Ok(XmlNode::Comment(text.to_owned()));
            }
            if let (Some(target), data) = (
                map.get("target").and_then(Value::as_str),
                map.get("data").and_then(Value::as_str),
            ) {
                return Ok(XmlNode::ProcessingInstruction {
                    target: target.to_owned(),
                    data: data.unwrap_or("").to_owned(),
                });
            }
            match map.get("kind").and_then(Value::as_str) {
                Some("text") | Some("scalar") => Ok(XmlNode::Text(
                    map.get("value")
                        .map(scalar_text)
                        .transpose()?
                        .unwrap_or_default(),
                )),
                Some("cdata") => Ok(XmlNode::CData(
                    map.get("value")
                        .map(scalar_text)
                        .transpose()?
                        .unwrap_or_default(),
                )),
                Some("comment") => Ok(XmlNode::Comment(
                    map.get("value")
                        .map(scalar_text)
                        .transpose()?
                        .unwrap_or_default(),
                )),
                Some("element") => Ok(XmlNode::Element(element_from_value(
                    map.get("value").unwrap_or(value),
                    scope,
                )?)),
                _ => Ok(XmlNode::Element(element_from_value(value, scope)?)),
            }
        }
        _ => Err(ExecutionError::InvalidInput {
            detail: "xml content node must be a string or object".into(),
        }),
    }
}

fn element_to_value(element: &XmlElement) -> Value {
    let mut map = ObjectMap::new();
    map.insert("name", Value::String(element.name.local.clone()));
    if let Some(prefix) = &element.name.prefix {
        map.insert("prefix", Value::String(prefix.clone()));
    }
    if let Some(namespace) = &element.name.namespace {
        map.insert("namespace", Value::String(namespace.clone()));
    }
    if !element.namespaces.is_empty() {
        let mut decls = ObjectMap::new();
        for decl in &element.namespaces {
            decls.insert(
                decl.prefix.clone().unwrap_or_default(),
                Value::String(decl.uri.clone()),
            );
        }
        map.insert("namespaces", Value::Object(decls));
    }
    if !element.attributes.is_empty() {
        let attrs = element
            .attributes
            .iter()
            .map(|attribute| {
                let mut entry = ObjectMap::new();
                entry.insert("name", Value::String(attribute.name.local.clone()));
                if let Some(prefix) = &attribute.name.prefix {
                    entry.insert("prefix", Value::String(prefix.clone()));
                }
                if let Some(namespace) = &attribute.name.namespace {
                    entry.insert("namespace", Value::String(namespace.clone()));
                }
                entry.insert("value", Value::String(attribute.value.clone()));
                Value::Object(entry)
            })
            .collect();
        map.insert("attributes", Value::Array(attrs));
    }
    if !element.content.is_empty() {
        let content = element
            .content
            .iter()
            .map(|node| match node {
                XmlNode::Element(child) => element_to_value(child),
                XmlNode::Text(text) => Value::String(text.clone()),
                XmlNode::CData(text) => Value::object([("cdata", Value::String(text.clone()))]),
                XmlNode::Comment(text) => Value::object([("comment", Value::String(text.clone()))]),
                XmlNode::ProcessingInstruction { target, data } => Value::object([
                    ("target", Value::String(target.clone())),
                    ("data", Value::String(data.clone())),
                ]),
            })
            .collect();
        map.insert("content", Value::Array(content));
    }
    Value::Object(map)
}

fn scalar_text(value: &Value) -> Result<String, ExecutionError> {
    match value {
        Value::String(text) => Ok(text.clone()),
        Value::Number(number) => Ok(number.clone()),
        Value::Bool(flag) => Ok(flag.to_string()),
        _ => Err(ExecutionError::InvalidInput {
            detail: "xml content/value must be scalar".into(),
        }),
    }
}

fn parse_spelling(spelling: &str) -> (Option<String>, String, Option<String>) {
    if let Some(rest) = spelling.strip_prefix('{') {
        if let Some((uri, local)) = rest.split_once('}') {
            return (Some(uri.to_owned()), local.to_owned(), None);
        }
    }
    if let Some((prefix, local)) = spelling.split_once(':') {
        return (None, local.to_owned(), Some(prefix.to_owned()));
    }
    (None, spelling.to_owned(), None)
}

fn name_matches(name: &XmlName, spellings: &[String], ns: Option<&XmlNamespaceForm>) -> bool {
    if spellings.is_empty() {
        return false;
    }
    let matched_name = spellings.iter().any(|spelling| {
        let (spelling_uri, local, prefix) = parse_spelling(spelling);
        if local != name.local {
            return false;
        }
        if let Some(uri) = spelling_uri {
            return name.namespace.as_deref() == Some(uri.as_str());
        }
        if let Some(prefix) = prefix {
            return name.prefix.as_deref() == Some(prefix.as_str());
        }
        true
    });
    if !matched_name {
        return false;
    }
    match ns {
        None => true,
        Some(XmlNamespaceForm::Any) | Some(XmlNamespaceForm::Inherit) => true,
        Some(XmlNamespaceForm::Unqualified) => name.prefix.is_none(),
        Some(XmlNamespaceForm::None) | Some(XmlNamespaceForm::Blank) => {
            name.namespace.is_none() && name.prefix.is_none()
        }
        Some(XmlNamespaceForm::Exact { uri, .. }) => {
            name.namespace.as_deref() == Some(uri.as_str())
        }
    }
}

fn row_scalar_type(row: &XmlRow) -> ScalarType {
    row.value_type
        .clone()
        .unwrap_or(ScalarType::Builtin(BuiltinType::String))
}

fn cast_text(
    executor: &Executor,
    row: &XmlRow,
    text: &str,
) -> Result<HydratedValue, ExecutionError> {
    let scalar_type = row_scalar_type(row);
    if text.is_empty() {
        if let ScalarType::Builtin(BuiltinType::String) = &scalar_type {
            // Keep the empty string for string scalars.
        } else {
            return Ok(HydratedValue::Null);
        }
    }
    executor.cast_scalar_type(&scalar_type, &Value::String(text.to_owned()))
}

fn set_field(fields: &mut Vec<(String, FieldValue)>, attribute: &str, value: FieldValue) {
    if let Some((_, slot)) = fields.iter_mut().find(|(name, _)| name == attribute) {
        *slot = value;
    } else {
        fields.push((attribute.to_owned(), value));
    }
}

fn has_field(fields: &[(String, FieldValue)], attribute: &str) -> bool {
    fields.iter().any(|(name, _)| name == attribute)
}

/// Hydrate one neutral XML document through an XML plan graph.
pub(crate) fn hydrate_document(
    executor: &Executor,
    graph: &PlanGraph,
    plan_id: &str,
    input: &Value,
) -> Result<HydratedDocument, ExecutionError> {
    let plan = graph
        .plan(plan_id)
        .ok_or_else(|| ExecutionError::UnknownPlan {
            plan_id: plan_id.to_owned(),
        })?;
    if plan.format != crate::plan::PlanFormat::Xml {
        return Err(ExecutionError::UnsupportedFormat {
            plan_id: plan_id.to_owned(),
            format: plan.format,
        });
    }
    let document = XmlDocument::from_value(input)?;
    let mut arena = Vec::new();
    let root = hydrate_element(executor, graph, plan_id, &document.root, &mut arena)?;
    Ok(HydratedDocument { root, nodes: arena })
}

fn hydrate_element(
    executor: &Executor,
    graph: &PlanGraph,
    plan_id: &str,
    element: &XmlElement,
    arena: &mut Vec<HydratedModel>,
) -> Result<NodeId, ExecutionError> {
    let plan = graph
        .plan(plan_id)
        .ok_or_else(|| ExecutionError::UnknownPlan {
            plan_id: plan_id.to_owned(),
        })?;
    let rows = plan
        .xml_rows()
        .ok_or_else(|| ExecutionError::UnsupportedRow {
            plan_id: plan_id.to_owned(),
            detail: "plan has no xml rows".into(),
        })?;
    let node_id = arena.len();
    arena.push(HydratedModel::new(plan_id, plan.model.clone()));
    let mut fields: Vec<(String, FieldValue)> = Vec::new();

    // Attribute rows bind attributes on the current element.
    for row in rows.iter().filter(|row| row.is_attribute()) {
        let attribute = row.attribute.clone().unwrap_or_default();
        if row.kind == XmlRowKind::CollectionCb || row.kind == XmlRowKind::CustomMethod {
            return Err(ExecutionError::Refusal(Refusal::UnsupportedShape {
                plan: plan_id.to_owned(),
                detail: format!("xml attribute row kind {}", row.kind.wire_name()),
            }));
        }
        let names = row.names();
        match element.attribute(&names, row.ns.as_ref()) {
            Some(found) => {
                let value = cast_text(executor, row, &found.value)?;
                set_field(&mut fields, &attribute, FieldValue::Value(value));
            }
            None => {
                if !has_field(&fields, &attribute) {
                    set_field(&mut fields, &attribute, FieldValue::Absent);
                }
            }
        }
    }

    // Content rows consume the element's direct text/CDATA runs.
    for row in rows
        .iter()
        .filter(|row| row.kind.is_content() && !row.is_attribute())
    {
        let attribute = row.attribute.clone().unwrap_or_default();
        if row.kind == XmlRowKind::Content {
            let mut values = Vec::new();
            let runs: Vec<String> = if row.cdata == Some(true) {
                element
                    .cdata_runs()
                    .into_iter()
                    .map(str::to_owned)
                    .collect()
            } else {
                element.text_runs().into_iter().map(str::to_owned).collect()
            };
            for run in &runs {
                values.push(cast_text(executor, row, run)?);
            }
            set_field(
                &mut fields,
                &attribute,
                FieldValue::Value(HydratedValue::Array(values)),
            );
        } else {
            let text = element
                .leaf_text(row.cdata == Some(true))
                .unwrap_or_default();
            let value = cast_text(executor, row, &text)?;
            set_field(&mut fields, &attribute, FieldValue::Value(value));
        }
    }

    for row in rows
        .iter()
        .filter(|row| !row.is_attribute() && !row.kind.is_content())
    {
        let attribute = row.attribute.clone().unwrap_or_default();
        let names = row.names();
        let matches: Vec<&XmlElement> = element
            .child_elements()
            .filter(|child| name_matches(&child.name, &names, row.ns.as_ref()))
            .collect();
        match row.kind {
            XmlRowKind::Scalar => {
                if matches.is_empty() {
                    if !has_field(&fields, &attribute) {
                        set_field(&mut fields, &attribute, FieldValue::Absent);
                    }
                    continue;
                }
                let mut values = Vec::with_capacity(matches.len());
                for child in &matches {
                    match child.leaf_text(row.cdata == Some(true)) {
                        Some(text) => values.push(cast_text(executor, row, &text)?),
                        None => values.push(HydratedValue::Null),
                    }
                }
                let value = if values.len() == 1 {
                    values.into_iter().next().expect("one value")
                } else {
                    HydratedValue::Array(values)
                };
                set_field(&mut fields, &attribute, FieldValue::Value(value));
            }
            XmlRowKind::Attribute => {
                // Attribute rows already processed; a mis-marked attribute
                // row is refused rather than treated as an element.
                return Err(ExecutionError::Refusal(Refusal::UnsupportedShape {
                    plan: plan_id.to_owned(),
                    detail: format!("attribute row {attribute} must bind an attribute"),
                }));
            }
            XmlRowKind::CollectionNative => {
                if matches.is_empty() {
                    if !has_field(&fields, &attribute) {
                        set_field(&mut fields, &attribute, FieldValue::Absent);
                    }
                    continue;
                }
                let mut values = Vec::with_capacity(matches.len());
                let mut texts = Vec::with_capacity(matches.len());
                for child in &matches {
                    texts.push(child.leaf_text(row.cdata == Some(true)));
                }
                if matches.len() == 1 && texts.first().and_then(|text| text.as_deref()) == Some("")
                {
                    set_field(
                        &mut fields,
                        &attribute,
                        FieldValue::Value(HydratedValue::Array(Vec::new())),
                    );
                    continue;
                }
                for text in texts {
                    match text {
                        Some(text) => values.push(cast_text(executor, row, &text)?),
                        None => values.push(HydratedValue::Null),
                    }
                }
                set_field(
                    &mut fields,
                    &attribute,
                    FieldValue::Value(HydratedValue::Array(values)),
                );
            }
            XmlRowKind::Nested | XmlRowKind::OrderedDeferred => {
                if matches.is_empty() {
                    if !has_field(&fields, &attribute) {
                        set_field(&mut fields, &attribute, FieldValue::Absent);
                    }
                    continue;
                }
                let child_plan =
                    row.plan
                        .clone()
                        .ok_or_else(|| ExecutionError::UnsupportedRow {
                            plan_id: plan_id.to_owned(),
                            detail: format!("nested row {attribute} carries no child plan"),
                        })?;
                let child_plan_record =
                    graph
                        .plan(&child_plan)
                        .ok_or_else(|| ExecutionError::UnknownPlan {
                            plan_id: child_plan.clone(),
                        })?;
                if child_plan_record.format != crate::plan::PlanFormat::Xml {
                    return Err(ExecutionError::UnsupportedFormat {
                        plan_id: child_plan,
                        format: child_plan_record.format,
                    });
                }
                let mut values = Vec::with_capacity(matches.len());
                for child in &matches {
                    let child_id = hydrate_element(executor, graph, &child_plan, child, arena)?;
                    values.push(HydratedValue::Model(child_id));
                }
                let value = if !row.collection && values.len() == 1 {
                    values.into_iter().next().expect("one value")
                } else {
                    HydratedValue::Array(values)
                };
                set_field(&mut fields, &attribute, FieldValue::Value(value));
            }
            XmlRowKind::Raw => {
                if matches.is_empty() {
                    if !has_field(&fields, &attribute) {
                        set_field(&mut fields, &attribute, FieldValue::Absent);
                    }
                    continue;
                }
                let mut values: Vec<HydratedValue> = matches
                    .iter()
                    .map(|child| HydratedValue::Raw(element_to_value(child)))
                    .collect();
                let value = if values.len() == 1 && !row.collection {
                    values.pop().expect("one value")
                } else {
                    HydratedValue::Array(values)
                };
                set_field(&mut fields, &attribute, FieldValue::Value(value));
            }
            XmlRowKind::CollectionCb
            | XmlRowKind::Spelling
            | XmlRowKind::ChildDeferred
            | XmlRowKind::CustomMethod
            | XmlRowKind::Polymorphic
            | XmlRowKind::WildcardAny => {
                return Err(ExecutionError::Refusal(Refusal::UnsupportedShape {
                    plan: plan_id.to_owned(),
                    detail: format!(
                        "xml row kind {} is not executable natively",
                        row.kind.wire_name()
                    ),
                }));
            }
            XmlRowKind::Content | XmlRowKind::ContentDeferred => unreachable!(),
        }
    }

    arena[node_id] = HydratedModel {
        plan_id: plan_id.to_owned(),
        model: plan.model.clone(),
        fields,
    };
    Ok(node_id)
}

fn scalar_to_text(value: &HydratedValue) -> Option<String> {
    match value {
        HydratedValue::Null => None,
        HydratedValue::Scalar(super::ScalarValue::Boolean(flag)) => Some(flag.to_string()),
        HydratedValue::Scalar(super::ScalarValue::Text { value, .. }) => Some(value.clone()),
        HydratedValue::Raw(value @ Value::String(_))
        | HydratedValue::Raw(value @ Value::Number(_)) => scalar_text(value).ok(),
        HydratedValue::Raw(value @ Value::Bool(_)) => scalar_text(value).ok(),
        _ => None,
    }
}

fn row_element_name(row: &XmlRow) -> XmlName {
    let spelling = row
        .names()
        .into_iter()
        .next()
        .unwrap_or_else(|| row.attribute.clone().unwrap_or_default());
    let parsed = XmlName::parse(&spelling);
    match &row.ns {
        Some(XmlNamespaceForm::Exact { uri, prefix }) => XmlName {
            local: parsed.local,
            namespace: Some(uri.clone()),
            prefix: prefix.clone().or(parsed.prefix),
        },
        Some(XmlNamespaceForm::None) | Some(XmlNamespaceForm::Blank) => XmlName {
            local: parsed.local,
            namespace: None,
            prefix: None,
        },
        _ => parsed,
    }
}

fn namespace_decl_for(name: &XmlName) -> Option<XmlNamespaceDecl> {
    let namespace = name.namespace.as_ref()?;
    Some(XmlNamespaceDecl {
        prefix: name.prefix.clone(),
        uri: namespace.clone(),
    })
}

fn value_texts(value: &HydratedValue) -> Vec<String> {
    match value {
        HydratedValue::Array(items) => items.iter().filter_map(scalar_to_text).collect(),
        other => scalar_to_text(other).into_iter().collect(),
    }
}

/// Emit one hydrated document through an XML plan graph.
pub(crate) fn emit_document(
    executor: &Executor,
    graph: &PlanGraph,
    plan_id: &str,
    document: &HydratedDocument,
) -> Result<Value, ExecutionError> {
    let plan = graph
        .plan(plan_id)
        .ok_or_else(|| ExecutionError::UnknownPlan {
            plan_id: plan_id.to_owned(),
        })?;
    if plan.format != crate::plan::PlanFormat::Xml {
        return Err(ExecutionError::UnsupportedFormat {
            plan_id: plan_id.to_owned(),
            format: plan.format,
        });
    }
    let _ = executor;
    let mut active = std::collections::BTreeSet::new();
    active.insert(document.root);
    let element = emit_element(graph, document.root, None, document, &mut active)?;
    Ok(XmlDocument::new(element).to_value())
}

fn emit_element(
    graph: &PlanGraph,
    node_id: NodeId,
    wrapper: Option<XmlName>,
    document: &HydratedDocument,
    active: &mut std::collections::BTreeSet<NodeId>,
) -> Result<XmlElement, ExecutionError> {
    let node = document.node(node_id);
    let plan = graph
        .plan(&node.plan_id)
        .ok_or_else(|| ExecutionError::UnknownPlan {
            plan_id: node.plan_id.clone(),
        })?;
    if plan.format != crate::plan::PlanFormat::Xml {
        return Err(ExecutionError::UnsupportedFormat {
            plan_id: node.plan_id.clone(),
            format: plan.format,
        });
    }
    let rows = plan
        .xml_rows()
        .ok_or_else(|| ExecutionError::UnsupportedRow {
            plan_id: node.plan_id.clone(),
            detail: "plan has no xml rows".into(),
        })?;
    let name = wrapper.unwrap_or_else(|| XmlName::parse(&plan.root_element_name()));
    let mut element = XmlElement::new(name);
    if let Some(decl) = namespace_decl_for(&element.name) {
        element.namespaces.push(decl);
    }

    for row in rows.iter().filter(|row| row.is_attribute()) {
        let attribute = row.attribute.clone().unwrap_or_default();
        let Some(value) = node.value(&attribute) else {
            continue;
        };
        let Some(text) = scalar_to_text(value) else {
            continue;
        };
        let name = row_element_name(row);
        if let Some(decl) = namespace_decl_for(&name) {
            if !element.namespaces.iter().any(|existing| existing == &decl) {
                element.namespaces.push(decl);
            }
        }
        element.attributes.push(XmlAttribute { name, value: text });
    }

    let mut items: Vec<(Option<String>, XmlNode)> = Vec::new();
    for row in rows
        .iter()
        .filter(|row| !row.is_attribute() && !row.kind.is_content())
    {
        let attribute = row.attribute.clone().unwrap_or_default();
        let key = row
            .names()
            .into_iter()
            .next()
            .unwrap_or_else(|| attribute.clone());
        let Some(value) = node.value(&attribute) else {
            continue;
        };
        match row.kind {
            XmlRowKind::Scalar | XmlRowKind::CollectionNative => {
                let texts = value_texts(value);
                for text in texts {
                    let mut child = XmlElement::new(row_element_name(row));
                    if let Some(decl) = namespace_decl_for(&child.name) {
                        child.namespaces.push(decl);
                    }
                    if !text.is_empty() {
                        child.content.push(XmlNode::Text(text));
                    }
                    items.push((Some(key.clone()), XmlNode::Element(child)));
                }
            }
            XmlRowKind::Nested | XmlRowKind::OrderedDeferred => {
                let child_ids: Vec<NodeId> = match value {
                    HydratedValue::Model(id) => vec![*id],
                    HydratedValue::Array(items) => items
                        .iter()
                        .filter_map(|item| match item {
                            HydratedValue::Model(id) => Some(*id),
                            _ => None,
                        })
                        .collect(),
                    HydratedValue::Null => Vec::new(),
                    _ => {
                        return Err(ExecutionError::UnsupportedRow {
                            plan_id: node.plan_id.clone(),
                            detail: format!("non-model value on xml nested row {attribute}"),
                        })
                    }
                };
                for child_id in child_ids {
                    if active.contains(&child_id) {
                        let child = document.node(child_id);
                        return Err(ExecutionError::CyclicModel {
                            plan_id: child.plan_id.clone(),
                            model: child.model.clone(),
                        });
                    }
                    active.insert(child_id);
                    let child = emit_element(
                        graph,
                        child_id,
                        Some(row_element_name(row)),
                        document,
                        active,
                    )?;
                    active.remove(&child_id);
                    items.push((Some(key.clone()), XmlNode::Element(child)));
                }
            }
            XmlRowKind::Raw => match value {
                HydratedValue::Raw(raw) => {
                    let doc = XmlDocument::from_value(raw)?;
                    items.push((Some(key.clone()), XmlNode::Element(doc.root)));
                }
                HydratedValue::Array(items_raw) => {
                    for raw in items_raw {
                        if let HydratedValue::Raw(raw) = raw {
                            let doc = XmlDocument::from_value(raw)?;
                            items.push((Some(key.clone()), XmlNode::Element(doc.root)));
                        }
                    }
                }
                _ => {}
            },
            XmlRowKind::Attribute => {
                return Err(ExecutionError::Refusal(Refusal::UnsupportedShape {
                    plan: node.plan_id.clone(),
                    detail: format!("attribute row {attribute} must bind an attribute"),
                }));
            }
            XmlRowKind::CollectionCb
            | XmlRowKind::Spelling
            | XmlRowKind::ChildDeferred
            | XmlRowKind::CustomMethod
            | XmlRowKind::Polymorphic
            | XmlRowKind::WildcardAny => {
                return Err(ExecutionError::Refusal(Refusal::UnsupportedShape {
                    plan: node.plan_id.clone(),
                    detail: format!(
                        "xml row kind {} is not executable natively",
                        row.kind.wire_name()
                    ),
                }));
            }
            XmlRowKind::Content | XmlRowKind::ContentDeferred => unreachable!(),
        }
    }

    // Content rows append text runs (at their row position when unordered).
    for row in rows
        .iter()
        .filter(|row| row.kind.is_content() && !row.is_attribute())
    {
        let attribute = row.attribute.clone().unwrap_or_default();
        let key = row
            .names()
            .into_iter()
            .next()
            .unwrap_or_else(|| attribute.clone());
        let Some(value) = node.value(&attribute) else {
            continue;
        };
        match row.kind {
            XmlRowKind::Content => {
                if let HydratedValue::Array(items_value) = value {
                    for item in items_value {
                        if let Some(text) = scalar_to_text(item) {
                            items.push((Some(key.clone()), XmlNode::Text(text)));
                        }
                    }
                } else if let Some(text) = scalar_to_text(value) {
                    items.push((Some(key.clone()), XmlNode::Text(text)));
                }
            }
            XmlRowKind::ContentDeferred => {
                if let Some(text) = scalar_to_text(value) {
                    items.push((Some(key.clone()), XmlNode::Text(text)));
                }
            }
            _ => unreachable!(),
        }
    }

    if let Some(order) = &plan.element_order {
        let mut ordered = Vec::with_capacity(items.len());
        let mut remaining: Vec<Option<(Option<String>, XmlNode)>> =
            items.into_iter().map(Some).collect();
        for entry in order {
            if let Some(index) = remaining.iter().position(|slot| {
                slot.as_ref()
                    .is_some_and(|(key, _)| key.as_deref() == Some(entry.as_str()))
            }) {
                if let Some(item) = remaining[index].take() {
                    ordered.push(item);
                }
            }
        }
        for slot in remaining.into_iter().flatten() {
            ordered.push(slot);
        }
        items = ordered;
    }

    for (_, node) in items {
        element.content.push(node);
    }
    Ok(element)
}

/// Convenience: parse an XML document value (neutral representation).
pub fn xml_document_from_value(value: &Value) -> Result<XmlDocument, ExecutionError> {
    XmlDocument::from_value(value)
}

/// Convenience: render an XML document to the neutral representation.
pub fn xml_document_to_value(document: &XmlDocument) -> Value {
    document.to_value()
}

/// Attribute lookup helper for tests and callers.
pub fn element_attribute<'a>(
    element: &'a XmlElement,
    spelling: &str,
    form: Option<&XmlNamespaceForm>,
) -> Option<&'a str> {
    element
        .attributes
        .iter()
        .find(|attribute| name_matches(&attribute.name, &[spelling.to_owned()], form))
        .map(|attribute| attribute.value.as_str())
}
