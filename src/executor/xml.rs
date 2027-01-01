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
use crate::contracts::{BuiltinType, ContentToken, TextSource};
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

/// The value of the first attribute whose wire spelling is exactly `name`
/// (Ruby `element.find_attribute_value(name).to_s` keyed by namespaced_name).
fn xml_attribute_text<'a>(element: &'a XmlElement, name: &str) -> Option<&'a str> {
    element
        .attributes
        .iter()
        .find(|attribute| attribute.name.wire_name() == name)
        .map(|attribute| attribute.value.as_str())
}

/// Whether a parsed child satisfies every discriminator pair of a
/// `when_attribute` partition row.
fn row_matches_partition(row: &XmlRow, child: &XmlElement) -> bool {
    row.when_attribute()
        .iter()
        .all(|(name, expected)| xml_attribute_text(child, name) == Some(expected.as_str()))
}

/// Rows that take part in the `when_attribute` partition of an element name
/// (Ruby `when_attribute_partition` skips attribute, content, raw and CDATA
/// rows).
fn partition_participant(row: &XmlRow) -> bool {
    !row.is_attribute()
        && !row.kind.is_content()
        && row.kind != XmlRowKind::Spelling
        && row.cdata != Some(true)
}

/// The child plan for a wire discriminator tag; an uncovered tag is Ruby's
/// `UnknownDiscriminator` diagnostic.
fn discard_unknown_discriminator(
    target: Option<String>,
    tag: &str,
    plan_id: &str,
) -> Result<String, ExecutionError> {
    target.ok_or_else(|| ExecutionError::UnknownDiscriminator {
        plan_id: plan_id.to_owned(),
        detail: format!("unknown discriminator value {tag:?}"),
    })
}

/// Discriminator siblings of a row: partition rows that share one of the
/// row's wire names.
fn partition_siblings<'a>(rows: &[&'a XmlRow], names: &[String]) -> Vec<&'a XmlRow> {
    rows.iter()
        .copied()
        .filter(|candidate| {
            partition_participant(candidate)
                && candidate.is_partition()
                && candidate
                    .names()
                    .iter()
                    .any(|name| names.iter().any(|own| own == name))
        })
        .collect()
}

/// Child elements one row claims, with their position in the element's content.
/// Partition rows keep only their matching occurrences; a plain rule sharing a
/// partitioned name keeps the unclaimed complement.
fn partition_row_matches<'a>(
    row: &XmlRow,
    children: &[(usize, &'a XmlElement)],
    partition_rows: &[&XmlRow],
) -> Vec<(usize, &'a XmlElement)> {
    let names = row.names();
    let all: Vec<(usize, &'a XmlElement)> = children
        .iter()
        .filter(|(_, child)| name_matches(&child.name, &names, row.ns.as_ref()))
        .map(|(index, child)| (*index, *child))
        .collect();
    if row.is_partition() {
        return all
            .into_iter()
            .filter(|(_, child)| row_matches_partition(row, child))
            .collect();
    }
    let siblings = partition_siblings(partition_rows, &names);
    if siblings.is_empty() {
        return all;
    }
    all.into_iter()
        .filter(|(_, child)| {
            !siblings
                .iter()
                .any(|sibling| row_matches_partition(sibling, child))
        })
        .collect()
}

/// Ruby's `inspect` spelling of an XML attribute value in the unclaimed
/// element diagnostic.
fn ruby_inspect_text(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

/// The `unmatched: :raise` diagnostic Ruby raises as
/// `Lutaml::Model::UnknownDiscriminatorError` for XML elements.
fn xml_unmatched_detail(row_label: &str, child: &XmlElement, tested: &[String]) -> String {
    let values: Vec<String> = tested
        .iter()
        .filter_map(|name| {
            let value = xml_attribute_text(child, name)?;
            Some(format!("{name}={}", ruby_inspect_text(value)))
        })
        .collect();
    format!(
        "Element <{row_label}> ({}) is claimed by no rule: it matches no when_attribute discriminator and no plain rule shares the name. Cover the value, add a plain rule, or opt out with unmatched: :drop",
        values.join(", ")
    )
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
    Ok(HydratedDocument {
        root,
        nodes: arena,
        namespace_prefixes: std::collections::BTreeMap::new(),
    })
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
                clause: crate::plan::RefusalClause::XmlAttributeRowKind,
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

    // Spelling rows: every spelling of one attribute feeds that attribute's
    // value; matches follow spelling declaration order, each spelling's
    // matches in document order (Ruby plan_hydrator spelling grouping).
    let mut spelling_groups: Vec<(String, Vec<&XmlRow>)> = Vec::new();
    for row in rows.iter().filter(|row| {
        row.kind == XmlRowKind::Spelling && !row.is_attribute() && !row.kind.is_content()
    }) {
        let attribute = row.attribute.clone().unwrap_or_default();
        if let Some((_, group)) = spelling_groups
            .iter_mut()
            .find(|(name, _)| name == &attribute)
        {
            group.push(row);
        } else {
            spelling_groups.push((attribute, vec![row]));
        }
    }
    for (attribute, group) in spelling_groups {
        let collection = group.iter().any(|row| row.collection);
        let mut values: Vec<HydratedValue> = Vec::new();
        for row in &group {
            let cdata_rule = row.cdata == Some(true);
            for spelling in row.names() {
                let single = [spelling];
                let matched: Vec<&XmlElement> = element
                    .child_elements()
                    .filter(|child| name_matches(&child.name, &single, row.ns.as_ref()))
                    .collect();
                for child in matched {
                    match child.leaf_text(cdata_rule) {
                        Some(text) => values.push(cast_text(executor, row, &text)?),
                        None => values.push(HydratedValue::Null),
                    }
                }
            }
        }
        if values.is_empty() {
            if !has_field(&fields, &attribute) {
                set_field(&mut fields, &attribute, FieldValue::Absent);
            }
        } else {
            let value = if collection {
                HydratedValue::Array(values)
            } else {
                values.into_iter().next().expect("one value")
            };
            set_field(&mut fields, &attribute, FieldValue::Value(value));
        }
    }

    let partition_rows: Vec<&XmlRow> = rows
        .iter()
        .filter(|row| partition_participant(row))
        .collect();
    let children: Vec<(usize, &XmlElement)> = element
        .content
        .iter()
        .enumerate()
        .filter_map(|(index, node)| match node {
            XmlNode::Element(child) => Some((index, child)),
            _ => None,
        })
        .collect();
    for row in rows.iter().filter(|row| {
        !row.is_attribute() && !row.kind.is_content() && row.kind != XmlRowKind::Spelling
    }) {
        let attribute = row.attribute.clone().unwrap_or_default();
        let names = row.names();
        let all_matches: Vec<&XmlElement> = children
            .iter()
            .filter(|(_, child)| name_matches(&child.name, &names, row.ns.as_ref()))
            .map(|(_, child)| *child)
            .collect();
        let siblings = partition_siblings(&partition_rows, &names);
        if row.is_partition() && row.unmatched.is_raise() {
            let has_plain = partition_rows.iter().any(|candidate| {
                !candidate.is_partition()
                    && candidate
                        .names()
                        .iter()
                        .any(|name| names.iter().any(|own| own == name))
            });
            if !has_plain {
                let mut tested: Vec<String> = Vec::new();
                for sibling in &siblings {
                    for name in sibling.when_attribute().keys() {
                        if !tested.contains(name) {
                            tested.push(name.clone());
                        }
                    }
                }
                let label = names.first().cloned().unwrap_or_else(|| attribute.clone());
                for child in &all_matches {
                    if !siblings
                        .iter()
                        .any(|sibling| row_matches_partition(sibling, child))
                    {
                        return Err(ExecutionError::UnknownDiscriminator {
                            plan_id: plan_id.to_owned(),
                            detail: xml_unmatched_detail(&label, child, &tested),
                        });
                    }
                }
            }
        }
        let matches: Vec<&XmlElement> = partition_row_matches(row, &children, &partition_rows)
            .into_iter()
            .map(|(_, child)| child)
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
                    clause: crate::plan::RefusalClause::XmlAttributeRowMisplaced,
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
            XmlRowKind::Polymorphic => {
                if matches.is_empty() {
                    if !has_field(&fields, &attribute) {
                        set_field(&mut fields, &attribute, FieldValue::Absent);
                    }
                    continue;
                }
                let Some(discriminator) = row.discriminator.as_ref() else {
                    return Err(ExecutionError::UnsupportedRow {
                        plan_id: plan_id.to_owned(),
                        detail: format!(
                            "polymorphic row {attribute} carries no discriminator cases"
                        ),
                    });
                };
                let mut values = Vec::with_capacity(matches.len());
                for child in &matches {
                    let tag = xml_attribute_text(child, &discriminator.attribute);
                    let child_plan = match tag {
                        Some(tag) => discard_unknown_discriminator(
                            discriminator.cases.get(tag).cloned(),
                            tag,
                            plan_id,
                        )?,
                        None if discriminator.strict => {
                            return Err(ExecutionError::UnknownDiscriminator {
                                plan_id: plan_id.to_owned(),
                                detail: format!("unknown discriminator value {:?}", ""),
                            })
                        }
                        None => row
                            .plan
                            .clone()
                            .ok_or_else(|| ExecutionError::UnsupportedRow {
                                plan_id: plan_id.to_owned(),
                                detail: format!(
                                    "polymorphic row {attribute} has no base plan for an absent tag"
                                ),
                            })?,
                    };
                    let child_id = hydrate_element(executor, graph, &child_plan, child, arena)?;
                    values.push(HydratedValue::Model(child_id));
                }
                let value = if !row.collection && values.len() == 1 {
                    values.pop().expect("one value")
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
            XmlRowKind::Spelling => {}
            XmlRowKind::CollectionCb
            | XmlRowKind::ChildDeferred
            | XmlRowKind::CustomMethod
            | XmlRowKind::WildcardAny => {
                return Err(ExecutionError::Refusal(Refusal::UnsupportedShape {
                    plan: plan_id.to_owned(),
                    detail: format!(
                        "xml row kind {} is not executable natively",
                        row.kind.wire_name()
                    ),
                    clause: crate::plan::RefusalClause::for_xml_row_kind(row.kind)
                        .unwrap_or(crate::plan::RefusalClause::XmlUnsupportedRow),
                }));
            }
            XmlRowKind::Content | XmlRowKind::ContentDeferred => unreachable!(),
        }
    }

    let content_order = if plan.mixed_content == Some(true) || plan.ordered == Some(true) {
        instance_content_order(element, rows, plan.mixed_content == Some(true))
    } else {
        Vec::new()
    };
    let present_attributes = fields
        .iter()
        .filter(|(_, value)| !value.is_absent())
        .map(|(attribute, _)| attribute.clone())
        .collect();
    arena[node_id] = HydratedModel {
        plan_id: plan_id.to_owned(),
        model: plan.model.clone(),
        fields,
        present_attributes,
        content_order,
    };
    Ok(node_id)
}

/// Record the document order of an element's direct content for ordered and
/// mixed-content emission: child elements map to `(attribute, item index)`
/// (partition-aware, so same-name `when_attribute` rules keep their own item
/// indexes) and direct text runs map to the content attribute's run index when
/// a content rule exists.
fn instance_content_order(element: &XmlElement, rows: &[XmlRow], mixed: bool) -> Vec<ContentToken> {
    let mut assignments: Vec<Option<(String, u64)>> = vec![None; element.content.len()];
    let children: Vec<(usize, &XmlElement)> = element
        .content
        .iter()
        .enumerate()
        .filter_map(|(index, node)| match node {
            XmlNode::Element(child) => Some((index, child)),
            _ => None,
        })
        .collect();
    let partition_rows: Vec<&XmlRow> = rows
        .iter()
        .filter(|row| partition_participant(row))
        .collect();
    for row in rows.iter().filter(|row| {
        !row.is_attribute() && !row.kind.is_content() && row.kind != XmlRowKind::Spelling
    }) {
        let attribute = row.attribute.clone().unwrap_or_default();
        let matched = partition_row_matches(row, &children, &partition_rows);
        for (item_index, (content_index, _)) in matched.into_iter().enumerate() {
            if assignments[content_index].is_none() {
                assignments[content_index] = Some((attribute.clone(), item_index as u64));
            }
        }
    }
    let content_row = rows
        .iter()
        .find(|row| row.kind.is_content() && !row.is_attribute());
    let content_attribute = content_row.and_then(|row| row.attribute.clone());
    let content_collection = content_row.is_some_and(|row| row.collection);
    let text_nodes = element
        .content
        .iter()
        .filter(|node| matches!(node, XmlNode::Text(_)))
        .count();
    let mut tokens = Vec::new();
    let mut text_index = 0u64;
    for (index, node) in element.content.iter().enumerate() {
        match node {
            XmlNode::Element(_) => {
                if let Some(Some((attribute, item_index))) = assignments.get(index) {
                    tokens.push(ContentToken::Element {
                        attribute: attribute.clone(),
                        index: *item_index,
                    });
                }
            }
            XmlNode::Text(text) => {
                if !mixed && text.trim().is_empty() {
                    continue;
                }
                if let Some(attribute) = &content_attribute {
                    let mapped = content_collection || (text_nodes == 1 && text_index == 0);
                    let source = if mapped {
                        TextSource::Member {
                            attribute: attribute.clone(),
                            index: text_index,
                        }
                    } else {
                        TextSource::Literal {
                            literal: text.clone(),
                        }
                    };
                    tokens.push(ContentToken::Text { source });
                    text_index += 1;
                } else if mixed {
                    tokens.push(ContentToken::Text {
                        source: TextSource::Literal {
                            literal: text.clone(),
                        },
                    });
                }
            }
            XmlNode::CData(text) => {
                if content_attribute.is_some() || mixed {
                    tokens.push(ContentToken::Cdata {
                        source: TextSource::Literal {
                            literal: text.clone(),
                        },
                    });
                }
            }
            XmlNode::Comment(text) => {
                if mixed {
                    tokens.push(ContentToken::Comment {
                        literal: text.clone(),
                    });
                }
            }
            XmlNode::ProcessingInstruction { target, data } => {
                if mixed {
                    tokens.push(ContentToken::ProcessingInstruction {
                        target: target.clone(),
                        data: data.clone(),
                    });
                }
            }
        }
    }
    tokens
}

fn scalar_to_text(value: &HydratedValue) -> Option<String> {
    match value {
        HydratedValue::Null => None,
        HydratedValue::Scalar(super::ScalarValue::Boolean(flag)) => Some(flag.to_string()),
        HydratedValue::Scalar(super::ScalarValue::Text { builtin, value }) => Some(match builtin {
            BuiltinType::Date
            | BuiltinType::DateWithTimezone
            | BuiltinType::DateTime
            | BuiltinType::DateTimeWithTimezone => value
                .strip_suffix("+00:00")
                .map_or_else(|| value.clone(), |prefix| format!("{prefix}Z")),
            _ => value.clone(),
        }),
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

/// Re-emit a partition rule's discriminator attributes on the element created
/// for its value, keeping any attribute the value's own mapping already wrote
/// (Ruby `apply_when_attribute`).
fn apply_when_attribute_row(row: &XmlRow, element: &mut XmlElement) {
    for (name, expected) in row.when_attribute() {
        if element
            .attributes
            .iter()
            .any(|attribute| attribute.name.wire_name() == *name)
        {
            continue;
        }
        element.attributes.push(XmlAttribute {
            name: XmlName::parse(name),
            value: expected.clone(),
        });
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
    let name = match wrapper {
        Some(wrapper) => wrapper,
        None => {
            let mut parsed = XmlName::parse(&plan.root_element_name());
            if let Some(namespace) = &plan.namespace {
                parsed.namespace = Some(namespace.uri.clone());
                if let Some(prefix) = &namespace.prefix {
                    if !prefix.is_empty() {
                        parsed.prefix = Some(prefix.clone());
                    }
                }
            }
            parsed
        }
    };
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
    let mut items_by_attribute: BTreeMap<String, Vec<XmlNode>> = BTreeMap::new();

    // Spelling rows emit one element under the first declared spelling.
    let mut emitted_spellings: std::collections::BTreeSet<String> =
        std::collections::BTreeSet::new();
    for row in rows.iter().filter(|row| {
        row.kind == XmlRowKind::Spelling && !row.is_attribute() && !row.kind.is_content()
    }) {
        let attribute = row.attribute.clone().unwrap_or_default();
        if !emitted_spellings.insert(attribute.clone()) {
            continue;
        }
        let Some(value) = node.value(&attribute) else {
            continue;
        };
        let key = row
            .names()
            .into_iter()
            .next()
            .unwrap_or_else(|| attribute.clone());
        for text in value_texts(value) {
            let mut child = XmlElement::new(row_element_name(row));
            apply_when_attribute_row(row, &mut child);
            if let Some(decl) = namespace_decl_for(&child.name) {
                if !element.namespaces.iter().any(|existing| existing == &decl) {
                    element.namespaces.push(decl);
                }
            }
            if !text.is_empty() {
                if row.cdata == Some(true) {
                    child.content.push(XmlNode::CData(text));
                } else {
                    child.content.push(XmlNode::Text(text));
                }
            }
            push_emitted_node(
                &mut items,
                &mut items_by_attribute,
                key.clone(),
                &attribute,
                XmlNode::Element(child),
            );
        }
    }

    for row in rows.iter().filter(|row| {
        !row.is_attribute() && !row.kind.is_content() && row.kind != XmlRowKind::Spelling
    }) {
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
                    apply_when_attribute_row(row, &mut child);
                    if let Some(decl) = namespace_decl_for(&child.name) {
                        if !element.namespaces.iter().any(|existing| existing == &decl) {
                            element.namespaces.push(decl);
                        }
                    }
                    if !text.is_empty() {
                        if row.cdata == Some(true) {
                            child.content.push(XmlNode::CData(text));
                        } else {
                            child.content.push(XmlNode::Text(text));
                        }
                    }
                    push_emitted_node(
                        &mut items,
                        &mut items_by_attribute,
                        key.clone(),
                        &attribute,
                        XmlNode::Element(child),
                    );
                }
            }
            XmlRowKind::Nested | XmlRowKind::OrderedDeferred | XmlRowKind::Polymorphic => {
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
                    let mut child = emit_element(
                        graph,
                        child_id,
                        Some(row_element_name(row)),
                        document,
                        active,
                    )?;
                    apply_when_attribute_row(row, &mut child);
                    active.remove(&child_id);
                    push_emitted_node(
                        &mut items,
                        &mut items_by_attribute,
                        key.clone(),
                        &attribute,
                        XmlNode::Element(child),
                    );
                }
            }
            XmlRowKind::Raw => match value {
                HydratedValue::Raw(raw) => {
                    let mut doc = XmlDocument::from_value(raw)?;
                    apply_when_attribute_row(row, &mut doc.root);
                    push_emitted_node(
                        &mut items,
                        &mut items_by_attribute,
                        key.clone(),
                        &attribute,
                        XmlNode::Element(doc.root),
                    );
                }
                HydratedValue::Array(items_raw) => {
                    for raw in items_raw {
                        if let HydratedValue::Raw(raw) = raw {
                            let mut doc = XmlDocument::from_value(raw)?;
                            apply_when_attribute_row(row, &mut doc.root);
                            push_emitted_node(
                                &mut items,
                                &mut items_by_attribute,
                                key.clone(),
                                &attribute,
                                XmlNode::Element(doc.root),
                            );
                        }
                    }
                }
                _ => {}
            },
            XmlRowKind::Attribute => {
                return Err(ExecutionError::Refusal(Refusal::UnsupportedShape {
                    plan: node.plan_id.clone(),
                    detail: format!("attribute row {attribute} must bind an attribute"),
                    clause: crate::plan::RefusalClause::XmlAttributeRowMisplaced,
                }));
            }
            XmlRowKind::Spelling => {}
            XmlRowKind::CollectionCb
            | XmlRowKind::ChildDeferred
            | XmlRowKind::CustomMethod
            | XmlRowKind::WildcardAny => {
                return Err(ExecutionError::Refusal(Refusal::UnsupportedShape {
                    plan: node.plan_id.clone(),
                    detail: format!(
                        "xml row kind {} is not executable natively",
                        row.kind.wire_name()
                    ),
                    clause: crate::plan::RefusalClause::for_xml_row_kind(row.kind)
                        .unwrap_or(crate::plan::RefusalClause::XmlUnsupportedRow),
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
        let mut texts: Vec<String> = Vec::new();
        match row.kind {
            XmlRowKind::Content => {
                if let HydratedValue::Array(items_value) = value {
                    for item in items_value {
                        if let Some(text) = scalar_to_text(item) {
                            texts.push(text);
                        }
                    }
                } else if let Some(text) = scalar_to_text(value) {
                    texts.push(text);
                }
            }
            XmlRowKind::ContentDeferred => {
                if let Some(text) = scalar_to_text(value) {
                    texts.push(text);
                }
            }
            _ => unreachable!(),
        }
        for text in texts {
            let node = if row.cdata == Some(true) {
                XmlNode::CData(text)
            } else {
                XmlNode::Text(text)
            };
            push_emitted_node(
                &mut items,
                &mut items_by_attribute,
                key.clone(),
                &attribute,
                node,
            );
        }
    }

    let content_order = document.node(node_id).content_order.clone();
    if !content_order.is_empty() {
        let mut ordered = Vec::new();
        for token in &content_order {
            let literal = match token {
                ContentToken::Text {
                    source: TextSource::Literal { literal },
                } => Some(XmlNode::Text(literal.clone())),
                ContentToken::Cdata {
                    source: TextSource::Literal { literal },
                } => Some(XmlNode::CData(literal.clone())),
                ContentToken::Comment { literal } => Some(XmlNode::Comment(literal.clone())),
                ContentToken::ProcessingInstruction { target, data } => {
                    Some(XmlNode::ProcessingInstruction {
                        target: target.clone(),
                        data: data.clone(),
                    })
                }
                _ => None,
            };
            if let Some(node) = literal {
                ordered.push((None, node));
                continue;
            }
            let lookup = match token {
                ContentToken::Element { attribute, index } => {
                    Some((attribute.as_str(), *index as usize))
                }
                ContentToken::Text {
                    source: TextSource::Member { attribute, index },
                }
                | ContentToken::Cdata {
                    source: TextSource::Member { attribute, index },
                } => Some((attribute.as_str(), *index as usize)),
                _ => None,
            };
            if let Some((attribute, index)) = lookup {
                if let Some(node) = items_by_attribute
                    .get(attribute)
                    .and_then(|nodes| nodes.get(index))
                {
                    ordered.push((None, node.clone()));
                }
            }
        }
        items = ordered;
    } else if let Some(order) = &plan.element_order {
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

fn push_emitted_node(
    items: &mut Vec<(Option<String>, XmlNode)>,
    items_by_attribute: &mut BTreeMap<String, Vec<XmlNode>>,
    key: String,
    attribute: &str,
    node: XmlNode,
) {
    items_by_attribute
        .entry(attribute.to_owned())
        .or_default()
        .push(node.clone());
    items.push((Some(key), node));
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

mod lml_execution {
    //! XML plan execution over the compiled XML row vocabulary.
    //!
    //! The XML twin of the key-value executor: a plan graph of `PlanFormat::Xml`
    //! plans rows of `XmlRow` kinds for element scalars, collections, nested
    //! models and character content. Root metadata (element name, namespace,
    //! attribute rows and `render_nil` attributes) lives on each class plan in
    //! [`XmlPlanSet`]. Hydration produces the same arena-backed
    //! [`HydratedDocument`] as the key-value lane; emission renders a compact,
    //! deterministic XML document.

    use super::super::{
        ExecutionError, FieldValue, HydratedDocument, HydratedModel, HydratedValue, NodeId,
    };
    use crate::contracts::{BuiltinType, ContentToken, TextSource};
    use crate::plan::{PlanGraph, PlanId, ScalarType, XmlRow, XmlRowKind};
    use crate::value::Value;
    use crate::xml::tree::{self, XmlElement};
    use std::collections::{BTreeMap, BTreeSet};

    /// Root namespace metadata for one XML model plan.
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct XmlPlanNamespace {
        pub uri: String,
        pub prefix: Option<String>,
    }

    /// One XML attribute row bound to a model member.
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct XmlPlanAttribute {
        pub attribute: String,
        pub wire: String,
        pub value_type: BuiltinType,
    }

    /// Missing-value mapping for one XML content row (`value_map`): `from`
    /// maps source states (`nil`, `empty`, `omitted`) to model states, `to` maps
    /// model states to wire states.
    #[derive(Clone, Debug, Default, PartialEq, Eq)]
    pub struct XmlValueMap {
        pub from: BTreeMap<String, String>,
        pub to: BTreeMap<String, String>,
    }

    /// Root metadata for one compiled XML model plan.
    #[derive(Clone, Debug, Default, PartialEq, Eq)]
    pub struct XmlPlanClass {
        pub element: String,
        pub namespace: Option<XmlPlanNamespace>,
        pub attributes: Vec<XmlPlanAttribute>,
        /// Members whose absent or null value still emits an empty element.
        pub render_nil: BTreeSet<String>,
        /// Mixed content mode: direct text runs interleave with child elements
        /// and are replayed in document order on emission.
        pub mixed_content: bool,
        /// Per-attribute `value_map` declarations (missing-value mapping).
        pub value_maps: BTreeMap<String, XmlValueMap>,
    }

    /// A complete executable XML plan: the shared plan graph plus per-class root
    /// metadata.
    #[derive(Clone, Debug, Default, PartialEq, Eq)]
    pub struct XmlPlanSet {
        pub graph: PlanGraph,
        pub classes: BTreeMap<PlanId, XmlPlanClass>,
    }

    impl XmlPlanSet {
        pub fn new(graph: PlanGraph, classes: BTreeMap<PlanId, XmlPlanClass>) -> Self {
            Self { graph, classes }
        }
    }

    /// Executor for XML plans. Mirrors the frame-stack key-value executor API for
    /// the row subset LML mappings compile to.
    #[derive(Clone, Debug, Default)]
    pub struct XmlExecutor;

    impl XmlExecutor {
        pub fn new() -> Self {
            Self
        }

        /// Parse and hydrate an XML document. Traversal uses an explicit heap
        /// frame stack (matching the key-value executor's depth guarantee).
        pub fn hydrate(
            &self,
            plan: &XmlPlanSet,
            plan_id: &str,
            input: &str,
        ) -> Result<HydratedDocument, ExecutionError> {
            let root = tree::parse(input).map_err(|error| ExecutionError::InvalidInput {
                detail: format!("invalid XML: {error}"),
            })?;
            let class = plan
                .classes
                .get(plan_id)
                .ok_or_else(|| ExecutionError::UnknownPlan {
                    plan_id: plan_id.to_owned(),
                })?;
            let expected = local_name(&class.element);
            if root.local_name != expected {
                return Err(ExecutionError::InvalidInput {
                    detail: format!(
                        "expected root element <{expected}>, found <{}>",
                        root.local_name
                    ),
                });
            }
            let mut prefixes = BTreeMap::new();
            collect_prefixes(&root, &mut prefixes);
            hydrate_document(plan, plan_id, &root, prefixes)
        }

        pub fn emit(
            &self,
            plan: &XmlPlanSet,
            plan_id: &str,
            document: &HydratedDocument,
        ) -> Result<String, ExecutionError> {
            self.emit_with_prefixes(plan, plan_id, document, &BTreeMap::new())
        }

        /// Emit using the supplied namespace-prefix preferences (`uri` → prefix)
        /// to preserve prefixed spellings observed on the source document.
        pub fn emit_with_prefixes(
            &self,
            plan: &XmlPlanSet,
            plan_id: &str,
            document: &HydratedDocument,
            prefixes: &BTreeMap<String, String>,
        ) -> Result<String, ExecutionError> {
            if !plan.classes.contains_key(plan_id) {
                return Err(ExecutionError::UnknownPlan {
                    plan_id: plan_id.to_owned(),
                });
            }
            emit_document(plan, plan_id, document, prefixes)
        }
    }

    fn collect_prefixes(root: &tree::XmlElement, prefixes: &mut BTreeMap<String, String>) {
        let mut stack: Vec<&tree::XmlElement> = vec![root];
        while let Some(element) = stack.pop() {
            if let (Some(prefix), Some(uri)) = (&element.prefix, &element.namespace) {
                if !prefix.is_empty() {
                    prefixes
                        .entry(uri.clone())
                        .or_insert_with(|| prefix.clone());
                }
            }
            for attribute in &element.attributes {
                if let (Some(prefix), Some(uri)) = (&attribute.prefix, &attribute.namespace) {
                    if !prefix.is_empty() {
                        prefixes
                            .entry(uri.clone())
                            .or_insert_with(|| prefix.clone());
                    }
                }
            }
            for child in &element.children {
                stack.push(child);
            }
        }
    }

    /// Parse and hydrate an XML document through one plan.
    pub fn hydrate_xml(
        plan: &XmlPlanSet,
        plan_id: &str,
        input: &str,
    ) -> Result<HydratedDocument, ExecutionError> {
        XmlExecutor::new().hydrate(plan, plan_id, input)
    }

    /// Emit a hydrated document through one plan.
    pub fn emit_xml(
        plan: &XmlPlanSet,
        plan_id: &str,
        document: &HydratedDocument,
    ) -> Result<String, ExecutionError> {
        XmlExecutor::new().emit(plan, plan_id, document)
    }

    fn local_name(name: &str) -> &str {
        name.rsplit(':').next().unwrap_or(name)
    }

    fn row_spellings<'a>(row: &'a XmlRow, attribute: &'a str) -> Vec<&'a str> {
        if row.spelling.is_empty() {
            vec![attribute]
        } else {
            row.spelling.iter().map(String::as_str).collect()
        }
    }

    fn matches_spelling(element: &XmlElement, spellings: &[&str]) -> bool {
        spellings
            .iter()
            .any(|spelling| element.local_name == local_name(spelling))
    }

    fn cast_text(
        scalar_type: Option<&ScalarType>,
        text: &str,
    ) -> Result<HydratedValue, ExecutionError> {
        let builtin = match scalar_type {
            Some(ScalarType::Builtin(builtin)) => builtin.clone(),
            Some(ScalarType::Custom(type_id)) => {
                return Err(ExecutionError::CustomType {
                    type_id: type_id.clone(),
                    detail: "custom scalar types are not executable in the XML plan".into(),
                })
            }
            None => BuiltinType::String,
        };
        let value = Value::String(text.to_owned());
        // Reuse the key-value scalar cast contracts (exact dates, numbers, ...).
        super::super::cast_builtin(&builtin, &value)
    }

    fn row_child_indices(element: &tree::XmlElement, row: &XmlRow, attribute: &str) -> Vec<usize> {
        let spellings = row_spellings(row, attribute);
        element
            .children
            .iter()
            .enumerate()
            .filter(|(_, child)| matches_spelling(child, &spellings))
            .map(|(index, _)| index)
            .collect()
    }

    struct HydratePending<'a> {
        attribute: String,
        plan_id: String,
        items: Vec<&'a tree::XmlElement>,
        cursor: usize,
        built: Vec<HydratedValue>,
        collection: bool,
    }

    struct HydrateFrame<'a> {
        plan_id: String,
        plan_model: String,
        rows: &'a [XmlRow],
        class: &'a XmlPlanClass,
        element: &'a tree::XmlElement,
        row_index: usize,
        fields: Vec<(String, FieldValue)>,
        pending: Option<HydratePending<'a>>,
        content_order: Vec<ContentToken>,
        mixed_text_segments: Vec<String>,
        mixed_content_attr: Option<String>,
        processed_spellings: Vec<String>,
    }

    enum HydrateStep<'a> {
        NeedChild {
            plan_id: String,
            element: &'a tree::XmlElement,
        },
        Complete {
            plan_id: String,
            model: String,
            fields: Vec<(String, FieldValue)>,
            content_order: Vec<ContentToken>,
        },
    }

    impl<'a> HydrateFrame<'a> {
        fn new(
            plan: &'a XmlPlanSet,
            plan_id: &str,
            element: &'a tree::XmlElement,
        ) -> Result<Self, ExecutionError> {
            let compiled = plan
                .graph
                .plan(plan_id)
                .ok_or_else(|| ExecutionError::UnknownPlan {
                    plan_id: plan_id.to_owned(),
                })?;
            let rows = compiled
                .xml_rows()
                .ok_or_else(|| ExecutionError::UnsupportedRow {
                    plan_id: plan_id.to_owned(),
                    detail: "plan has no XML rows".into(),
                })?;
            let class = plan
                .classes
                .get(plan_id)
                .ok_or_else(|| ExecutionError::UnknownPlan {
                    plan_id: plan_id.to_owned(),
                })?;
            let mut frame = Self {
                plan_id: plan_id.to_owned(),
                plan_model: compiled.model.clone(),
                rows,
                class,
                element,
                row_index: 0,
                fields: Vec::new(),
                pending: None,
                content_order: Vec::new(),
                mixed_text_segments: Vec::new(),
                mixed_content_attr: None,
                processed_spellings: Vec::new(),
            };
            for attribute in &class.attributes {
                if let Some(text) = element.attribute(local_name(&attribute.wire)) {
                    let value = cast_text(
                        Some(&ScalarType::Builtin(attribute.value_type.clone())),
                        text,
                    )?;
                    frame.set_field(attribute.attribute.clone(), FieldValue::Value(value));
                }
            }
            if class.mixed_content {
                frame.prepare_mixed_content();
            }
            Ok(frame)
        }

        fn set_field(&mut self, attribute: String, value: FieldValue) {
            if let Some((_, slot)) = self.fields.iter_mut().find(|(name, _)| name == &attribute) {
                *slot = value;
            } else {
                self.fields.push((attribute, value));
            }
        }

        fn prepare_mixed_content(&mut self) {
            let mut assignments: Vec<Option<(String, usize)>> =
                vec![None; self.element.children.len()];
            for row in self.rows {
                let Some(attribute) = row.attribute.clone() else {
                    continue;
                };
                match row.kind {
                    XmlRowKind::Content | XmlRowKind::ContentDeferred => {
                        if self.mixed_content_attr.is_none() {
                            self.mixed_content_attr = Some(attribute);
                        }
                    }
                    XmlRowKind::Scalar | XmlRowKind::Nested => {
                        let indices = row_child_indices(self.element, row, &attribute);
                        if let Some(index) = indices.first() {
                            if assignments[*index].is_none() {
                                assignments[*index] = Some((attribute, 0));
                            }
                        }
                    }
                    XmlRowKind::CollectionNative => {
                        let indices = row_child_indices(self.element, row, &attribute);
                        for (item_index, index) in indices.into_iter().enumerate() {
                            if assignments[index].is_none() {
                                assignments[index] = Some((attribute.clone(), item_index));
                            }
                        }
                    }
                    _ => {}
                }
            }
            let mut text_index = 0u64;
            for content in &self.element.content {
                match content {
                    tree::TreeContent::Text(text) | tree::TreeContent::Cdata(text) => {
                        if let Some(attribute) = self.mixed_content_attr.clone() {
                            self.content_order.push(ContentToken::Text {
                                source: TextSource::Member {
                                    attribute,
                                    index: text_index,
                                },
                            });
                            self.mixed_text_segments.push(text.clone());
                            text_index += 1;
                        }
                    }
                    tree::TreeContent::Element(child_index) => {
                        if let Some(Some((attribute, item_index))) = assignments.get(*child_index) {
                            self.content_order.push(ContentToken::Element {
                                attribute: attribute.clone(),
                                index: *item_index as u64,
                            });
                        }
                    }
                }
            }
        }
    }

    fn hydrate_document(
        plan: &XmlPlanSet,
        plan_id: &str,
        root: &tree::XmlElement,
        prefixes: BTreeMap<String, String>,
    ) -> Result<HydratedDocument, ExecutionError> {
        let root_frame = HydrateFrame::new(plan, plan_id, root)?;
        let mut stack: Vec<HydrateFrame<'_>> = vec![root_frame];
        let mut arena: Vec<HydratedModel> = Vec::new();
        loop {
            let step = advance_hydrate_frame(stack.last_mut().expect("root frame"))?;
            match step {
                HydrateStep::NeedChild {
                    plan_id: child_id,
                    element,
                } => {
                    stack.push(HydrateFrame::new(plan, &child_id, element)?);
                }
                HydrateStep::Complete {
                    plan_id,
                    model,
                    fields,
                    content_order,
                } => {
                    let node_id = arena.len();
                    let mut hydrated = HydratedModel::new(plan_id, model);
                    hydrated.present_attributes = fields
                        .iter()
                        .filter(|(_, value)| !value.is_absent())
                        .map(|(name, _)| name.clone())
                        .collect();
                    hydrated.fields = fields;
                    hydrated.content_order = content_order;
                    arena.push(hydrated);
                    stack.pop();
                    if let Some(parent) = stack.last_mut() {
                        let pending = parent.pending.as_mut().ok_or_else(|| {
                            ExecutionError::UnsupportedRow {
                                plan_id: parent.plan_id.clone(),
                                detail: "child delivered with no pending row".into(),
                            }
                        })?;
                        pending.built.push(HydratedValue::Model(node_id));
                        pending.cursor += 1;
                    } else {
                        return Ok(HydratedDocument {
                            root: node_id,
                            nodes: arena,
                            namespace_prefixes: prefixes,
                        });
                    }
                }
            }
        }
    }

    fn advance_hydrate_frame<'a>(
        frame: &mut HydrateFrame<'a>,
    ) -> Result<HydrateStep<'a>, ExecutionError> {
        loop {
            if let Some(pending) = &mut frame.pending {
                if pending.cursor < pending.items.len() {
                    let cursor = pending.cursor;
                    return Ok(HydrateStep::NeedChild {
                        plan_id: pending.plan_id.clone(),
                        element: pending.items[cursor],
                    });
                }
                let pending = frame.pending.take().expect("pending checked");
                let value = if pending.collection {
                    HydratedValue::Array(pending.built)
                } else {
                    pending
                        .built
                        .into_iter()
                        .next()
                        .unwrap_or(HydratedValue::Null)
                };
                frame.set_field(pending.attribute, FieldValue::Value(value));
                continue;
            }
            if frame.row_index >= frame.rows.len() {
                let fields = std::mem::take(&mut frame.fields);
                let content_order = std::mem::take(&mut frame.content_order);
                return Ok(HydrateStep::Complete {
                    plan_id: frame.plan_id.clone(),
                    model: frame.plan_model.clone(),
                    fields,
                    content_order,
                });
            }
            let index = frame.row_index;
            frame.row_index += 1;
            let row = &frame.rows[index];
            let Some(attribute) = row.attribute.clone() else {
                continue;
            };
            match row.kind {
                XmlRowKind::Content | XmlRowKind::ContentDeferred => {
                    let value_map = frame.class.value_maps.get(&attribute);
                    if frame.class.mixed_content {
                        let segments = frame.mixed_text_segments.clone();
                        if segments.is_empty() {
                            let empty_mode = value_map
                                .and_then(|vm| vm.from.get("empty"))
                                .map(String::as_str);
                            match empty_mode {
                                Some("nil") => {
                                    frame.set_field(attribute, FieldValue::Null);
                                }
                                Some("empty") => {
                                    let value = content_value(row, "", true)?;
                                    frame.set_field(attribute, FieldValue::Value(value));
                                }
                                Some("omitted") => {
                                    frame.set_field(attribute, FieldValue::Absent);
                                }
                                _ => {
                                    frame.set_field(attribute, FieldValue::Null);
                                }
                            }
                        } else if row.collection {
                            let mut items = Vec::with_capacity(segments.len());
                            for segment in &segments {
                                items.push(cast_text(row.value_type.as_ref(), segment)?);
                            }
                            frame.set_field(
                                attribute,
                                FieldValue::Value(HydratedValue::Array(items)),
                            );
                        } else {
                            let joined = segments.concat();
                            let value = cast_text(row.value_type.as_ref(), &joined)?;
                            frame.set_field(attribute, FieldValue::Value(value));
                        }
                        continue;
                    }
                    let text = frame.element.text.trim();
                    if text.is_empty() {
                        let mode = value_map
                            .and_then(|vm| vm.from.get("empty"))
                            .map(String::as_str);
                        match mode {
                            Some("nil") => {
                                frame.set_field(attribute, FieldValue::Null);
                            }
                            Some("empty") => {
                                let value = content_value(row, "", false)?;
                                frame.set_field(attribute, FieldValue::Value(value));
                            }
                            Some("omitted") => {
                                frame.set_field(attribute, FieldValue::Absent);
                            }
                            _ => {
                                frame.set_field(attribute, FieldValue::Null);
                            }
                        }
                    } else {
                        let value = cast_text(row.value_type.as_ref(), text)?;
                        frame.set_field(attribute, FieldValue::Value(value));
                    }
                }
                XmlRowKind::Scalar => {
                    let indices = row_child_indices(frame.element, row, &attribute);
                    if let Some(index) = indices.first() {
                        let child = &frame.element.children[*index];
                        let value = cast_text(row.value_type.as_ref(), &child.text)?;
                        frame.set_field(attribute, FieldValue::Value(value));
                    }
                }
                XmlRowKind::Spelling => {
                    // Spelling rows group every declared spelling per attribute:
                    // hydration follows spelling declaration order, then document
                    // order inside each spelling (Ruby's spelling-group order).
                    if frame
                        .processed_spellings
                        .iter()
                        .any(|name| name == &attribute)
                    {
                        continue;
                    }
                    frame.processed_spellings.push(attribute.clone());
                    let group: Vec<XmlRow> = frame
                        .rows
                        .iter()
                        .filter(|candidate| {
                            candidate.kind == XmlRowKind::Spelling
                                && !candidate.is_attribute()
                                && !candidate.kind.is_content()
                                && candidate.attribute.as_deref() == Some(attribute.as_str())
                        })
                        .cloned()
                        .collect();
                    let collection = group.iter().any(|row| row.collection);
                    let mut values = Vec::new();
                    for group_row in &group {
                        let spellings: Vec<String> = row_spellings(group_row, &attribute)
                            .into_iter()
                            .map(str::to_owned)
                            .collect();
                        for spelling in spellings {
                            let local = local_name(&spelling);
                            for child in &frame.element.children {
                                if child.local_name != local {
                                    continue;
                                }
                                values.push(cast_text(group_row.value_type.as_ref(), &child.text)?);
                            }
                        }
                    }
                    if values.is_empty() {
                        if !frame.fields.iter().any(|(name, _)| name == &attribute) {
                            frame.set_field(attribute, FieldValue::Absent);
                        }
                    } else {
                        let value = if collection {
                            HydratedValue::Array(values)
                        } else {
                            values.into_iter().next().expect("one value")
                        };
                        frame.set_field(attribute, FieldValue::Value(value));
                    }
                }
                XmlRowKind::CollectionNative => {
                    let indices = row_child_indices(frame.element, row, &attribute);
                    if let Some(child_plan) = &row.plan {
                        if indices.is_empty() {
                            continue;
                        }
                        let items: Vec<&tree::XmlElement> = indices
                            .into_iter()
                            .map(|index| &frame.element.children[index])
                            .collect();
                        frame.pending = Some(HydratePending {
                            attribute,
                            plan_id: child_plan.clone(),
                            items,
                            cursor: 0,
                            built: Vec::new(),
                            collection: true,
                        });
                    } else if !indices.is_empty() {
                        let mut items = Vec::with_capacity(indices.len());
                        for index in indices {
                            let child = &frame.element.children[index];
                            items.push(cast_text(row.value_type.as_ref(), &child.text)?);
                        }
                        frame.set_field(attribute, FieldValue::Value(HydratedValue::Array(items)));
                    }
                }
                XmlRowKind::Nested => {
                    let indices = row_child_indices(frame.element, row, &attribute);
                    if let Some(index) = indices.first() {
                        let child_plan =
                            row.plan
                                .clone()
                                .ok_or_else(|| ExecutionError::UnsupportedRow {
                                    plan_id: frame.plan_id.clone(),
                                    detail: "nested row carries no child plan".into(),
                                })?;
                        let child = &frame.element.children[*index];
                        frame.pending = Some(HydratePending {
                            attribute,
                            plan_id: child_plan,
                            items: vec![child],
                            cursor: 0,
                            built: Vec::new(),
                            collection: false,
                        });
                    }
                }
                other => {
                    return Err(ExecutionError::UnsupportedRow {
                        plan_id: frame.plan_id.clone(),
                        detail: format!("xml row kind {} is not executable", other.wire_name()),
                    })
                }
            }
        }
    }

    fn content_value(
        row: &XmlRow,
        text: &str,
        mixed: bool,
    ) -> Result<HydratedValue, ExecutionError> {
        let cast = cast_text(row.value_type.as_ref(), text)?;
        if mixed && row.collection {
            Ok(HydratedValue::Array(vec![cast]))
        } else {
            Ok(cast)
        }
    }

    /// One emitted element in the flat output arena.
    struct OutElement {
        name: String,
        /// `(prefix, uri)`: prefix `None` is the default `xmlns="uri"` form.
        namespace: Option<(Option<String>, String)>,
        attributes: Vec<(String, String)>,
        content: Vec<OutItem>,
    }

    #[derive(Clone)]
    enum OutItem {
        Text(String),
        Element(usize),
    }

    fn escape_text(text: &str) -> String {
        text.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    }

    fn escape_attr(text: &str) -> String {
        escape_text(text).replace('"', "&quot;")
    }

    enum WriteStep {
        Open(usize),
        Close(usize),
        Text(usize, usize),
    }

    fn write_document(root: usize, arena: &[OutElement], out: &mut String) {
        let mut stack = vec![WriteStep::Open(root)];
        while let Some(step) = stack.pop() {
            match step {
                WriteStep::Open(index) => {
                    let element = &arena[index];
                    out.push('<');
                    out.push_str(&element.name);
                    if let Some((prefix, uri)) = &element.namespace {
                        out.push_str(" xmlns");
                        if let Some(prefix) = prefix {
                            out.push(':');
                            out.push_str(prefix);
                        }
                        out.push_str("=\"");
                        out.push_str(&escape_attr(uri));
                        out.push('"');
                    }
                    for (name, value) in &element.attributes {
                        out.push(' ');
                        out.push_str(name);
                        out.push_str("=\"");
                        out.push_str(&escape_attr(value));
                        out.push('"');
                    }
                    if element.content.is_empty() {
                        out.push_str("/>");
                    } else {
                        out.push('>');
                        stack.push(WriteStep::Close(index));
                        for item_index in (0..element.content.len()).rev() {
                            match &element.content[item_index] {
                                OutItem::Element(child) => stack.push(WriteStep::Open(*child)),
                                OutItem::Text(_) => stack.push(WriteStep::Text(index, item_index)),
                            }
                        }
                    }
                }
                WriteStep::Close(index) => {
                    out.push_str("</");
                    out.push_str(&arena[index].name);
                    out.push('>');
                }
                WriteStep::Text(element_index, item_index) => {
                    if let OutItem::Text(text) = &arena[element_index].content[item_index] {
                        out.push_str(&escape_text(text));
                    }
                }
            }
        }
    }

    fn value_text(value: &HydratedValue, plan_id: &str) -> Result<String, ExecutionError> {
        Ok(match value {
            HydratedValue::Null => String::new(),
            HydratedValue::Scalar(super::super::ScalarValue::Boolean(flag)) => {
                if *flag { "true" } else { "false" }.to_owned()
            }
            HydratedValue::Scalar(super::super::ScalarValue::Text { value, .. }) => value.clone(),
            HydratedValue::Raw(Value::Null) => String::new(),
            HydratedValue::Raw(Value::Bool(flag)) => {
                if *flag { "true" } else { "false" }.to_owned()
            }
            HydratedValue::Raw(Value::Number(number)) => number.clone(),
            HydratedValue::Raw(Value::String(text)) => text.clone(),
            HydratedValue::Raw(_) | HydratedValue::Array(_) | HydratedValue::Model(_) => {
                return Err(ExecutionError::UnsupportedRow {
                    plan_id: plan_id.to_owned(),
                    detail: "non-scalar value on an XML text row".into(),
                })
            }
        })
    }

    fn field_value<'a>(
        document: &'a HydratedDocument,
        node_id: NodeId,
        attribute: &str,
    ) -> Option<&'a FieldValue> {
        document.node(node_id).field(attribute)
    }

    #[derive(Clone)]
    struct NsCtx {
        uri: String,
        prefix: Option<String>,
    }

    struct EmitPending {
        attribute: String,
        child_plan: String,
        element_name: String,
        items: Vec<Option<NodeId>>,
        cursor: usize,
    }

    struct EmitFrame<'a> {
        rows: &'a [XmlRow],
        render_nil: &'a BTreeSet<String>,
        plan_id: String,
        node_id: NodeId,
        effective: Option<NsCtx>,
        row_index: usize,
        out: OutElement,
        items_by_attribute: BTreeMap<String, Vec<OutItem>>,
        default_children: Vec<OutItem>,
        default_text: Vec<OutItem>,
        pending: Option<EmitPending>,
        content_order: Vec<ContentToken>,
        emitted_spellings: std::collections::BTreeSet<String>,
    }

    enum EmitStep {
        NeedChild {
            node_id: NodeId,
            plan_id: String,
            element_name: String,
            inherited: Option<NsCtx>,
        },
        Complete,
    }

    impl<'a> EmitFrame<'a> {
        fn new(
            plan: &'a XmlPlanSet,
            plan_id: &str,
            node_id: NodeId,
            document: &HydratedDocument,
            element_override: Option<String>,
            inherited: Option<NsCtx>,
            prefixes: &BTreeMap<String, String>,
        ) -> Result<Self, ExecutionError> {
            let compiled = plan
                .graph
                .plan(plan_id)
                .ok_or_else(|| ExecutionError::UnknownPlan {
                    plan_id: plan_id.to_owned(),
                })?;
            let rows = compiled
                .xml_rows()
                .ok_or_else(|| ExecutionError::UnsupportedRow {
                    plan_id: plan_id.to_owned(),
                    detail: "plan has no XML rows".into(),
                })?;
            let class = plan
                .classes
                .get(plan_id)
                .ok_or_else(|| ExecutionError::UnknownPlan {
                    plan_id: plan_id.to_owned(),
                })?;
            let raw_name = element_override.unwrap_or_else(|| class.element.clone());
            let local = local_name(&raw_name).to_owned();
            let (declaration, effective) = match &class.namespace {
                Some(namespace) => {
                    let desired_prefix = prefixes.get(&namespace.uri).cloned();
                    if inherited
                        .as_ref()
                        .is_some_and(|ctx| ctx.uri == namespace.uri && ctx.prefix == desired_prefix)
                    {
                        (None, inherited)
                    } else {
                        let ctx = NsCtx {
                            uri: namespace.uri.clone(),
                            prefix: desired_prefix.clone(),
                        };
                        (Some((desired_prefix, namespace.uri.clone())), Some(ctx))
                    }
                }
                None => {
                    if inherited.as_ref().is_some_and(|ctx| ctx.prefix.is_none()) {
                        (Some((None, String::new())), None)
                    } else {
                        (None, None)
                    }
                }
            };
            let name = match effective.as_ref().and_then(|ctx| ctx.prefix.as_deref()) {
                Some(prefix) => format!("{prefix}:{local}"),
                None => local,
            };
            let mut out = OutElement {
                name,
                namespace: declaration,
                attributes: Vec::new(),
                content: Vec::new(),
            };
            for attribute in &class.attributes {
                let Some(field) = field_value(document, node_id, &attribute.attribute) else {
                    continue;
                };
                let FieldValue::Value(value) = field else {
                    continue;
                };
                if matches!(value, HydratedValue::Null) {
                    continue;
                }
                let text = value_text(value, plan_id)?;
                out.attributes.push((attribute.wire.clone(), text));
            }
            let content_order = document.node(node_id).content_order.clone();
            Ok(Self {
                rows,
                render_nil: &class.render_nil,
                plan_id: plan_id.to_owned(),
                node_id,
                effective,
                row_index: 0,
                out,
                items_by_attribute: BTreeMap::new(),
                default_children: Vec::new(),
                default_text: Vec::new(),
                pending: None,
                content_order,
                emitted_spellings: std::collections::BTreeSet::new(),
            })
        }

        fn push_child_item(&mut self, attribute: &str, item: OutItem) {
            self.items_by_attribute
                .entry(attribute.to_owned())
                .or_default()
                .push(item.clone());
            self.default_children.push(item);
        }
    }

    fn child_element_name(local: &str, effective: Option<&NsCtx>) -> String {
        match effective.and_then(|ctx| ctx.prefix.as_deref()) {
            Some(prefix) => format!("{prefix}:{local}"),
            None => local.to_owned(),
        }
    }

    fn push_empty_out(arena: &mut Vec<OutElement>, name: &str) -> usize {
        let index = arena.len();
        arena.push(OutElement {
            name: name.to_owned(),
            namespace: None,
            attributes: Vec::new(),
            content: Vec::new(),
        });
        index
    }

    fn push_scalar_out(arena: &mut Vec<OutElement>, name: &str, text: String) -> usize {
        let mut content = Vec::new();
        if !text.is_empty() {
            content.push(OutItem::Text(text));
        }
        let index = arena.len();
        arena.push(OutElement {
            name: name.to_owned(),
            namespace: None,
            attributes: Vec::new(),
            content,
        });
        index
    }

    fn emit_document(
        plan: &XmlPlanSet,
        plan_id: &str,
        document: &HydratedDocument,
        prefixes: &BTreeMap<String, String>,
    ) -> Result<String, ExecutionError> {
        let root = EmitFrame::new(plan, plan_id, document.root, document, None, None, prefixes)?;
        let mut stack: Vec<EmitFrame<'_>> = vec![root];
        let mut arena: Vec<OutElement> = Vec::new();
        loop {
            let step =
                advance_emit_frame(stack.last_mut().expect("root frame"), document, &mut arena)?;
            match step {
                EmitStep::NeedChild {
                    node_id,
                    plan_id: child_plan,
                    element_name,
                    inherited,
                } => {
                    stack.push(EmitFrame::new(
                        plan,
                        &child_plan,
                        node_id,
                        document,
                        Some(element_name),
                        inherited,
                        prefixes,
                    )?);
                }
                EmitStep::Complete => {
                    let frame = stack.pop().expect("frame stack non-empty");
                    let finished = finish_emit_frame(frame, &mut arena);
                    if let Some(parent) = stack.last_mut() {
                        let pending_attribute = {
                            let pending = parent.pending.as_mut().ok_or_else(|| {
                                ExecutionError::UnsupportedRow {
                                    plan_id: parent.plan_id.clone(),
                                    detail: "child emitted with no pending row".into(),
                                }
                            })?;
                            pending.attribute.clone()
                        };
                        parent.push_child_item(&pending_attribute, OutItem::Element(finished));
                    } else {
                        let mut out = String::new();
                        write_document(finished, &arena, &mut out);
                        return Ok(out);
                    }
                }
            }
        }
    }

    fn advance_emit_frame<'a>(
        frame: &mut EmitFrame<'a>,
        document: &HydratedDocument,
        arena: &mut Vec<OutElement>,
    ) -> Result<EmitStep, ExecutionError> {
        loop {
            if frame.pending.is_some() {
                let inherited = frame.effective.clone();
                let next = {
                    let pending = frame.pending.as_mut().expect("pending checked");
                    if pending.cursor < pending.items.len() {
                        let cursor = pending.cursor;
                        pending.cursor += 1;
                        Some((
                            pending.attribute.clone(),
                            pending.child_plan.clone(),
                            pending.element_name.clone(),
                            pending.items[cursor],
                        ))
                    } else {
                        None
                    }
                };
                match next {
                    Some((attribute, child_plan, element_name, item)) => match item {
                        None => {
                            let index = push_empty_out(arena, &element_name);
                            frame.push_child_item(&attribute, OutItem::Element(index));
                            continue;
                        }
                        Some(node_id) => {
                            return Ok(EmitStep::NeedChild {
                                node_id,
                                plan_id: child_plan,
                                element_name,
                                inherited,
                            });
                        }
                    },
                    None => {
                        frame.pending = None;
                    }
                }
            }
            if frame.row_index >= frame.rows.len() {
                return Ok(EmitStep::Complete);
            }
            let rows: &'a [XmlRow] = frame.rows;
            let index = frame.row_index;
            frame.row_index += 1;
            let row = &rows[index];
            let Some(attribute) = row.attribute.clone() else {
                continue;
            };
            let field = field_value(document, frame.node_id, &attribute);
            let render_nil = frame.render_nil.contains(&attribute);
            match row.kind {
                XmlRowKind::Content | XmlRowKind::ContentDeferred => {
                    if let Some(FieldValue::Value(value)) = field {
                        let texts: Vec<String> = match value {
                            HydratedValue::Array(items) => {
                                let mut texts = Vec::with_capacity(items.len());
                                for item in items {
                                    texts.push(value_text(item, &frame.plan_id)?);
                                }
                                texts
                            }
                            other => vec![value_text(other, &frame.plan_id)?],
                        };
                        for text in texts {
                            frame
                                .items_by_attribute
                                .entry(attribute.clone())
                                .or_default()
                                .push(OutItem::Text(text.clone()));
                            frame.default_text.push(OutItem::Text(text));
                        }
                    }
                }
                XmlRowKind::Scalar => {
                    let spellings = row_spellings(row, &attribute);
                    let element_name =
                        child_element_name(local_name(spellings[0]), frame.effective.as_ref());
                    match field.and_then(FieldValue::value) {
                        None | Some(HydratedValue::Null) => {
                            if render_nil {
                                let index = push_empty_out(arena, &element_name);
                                frame.push_child_item(&attribute, OutItem::Element(index));
                            }
                        }
                        Some(HydratedValue::Array(items)) => {
                            for item in items {
                                if matches!(item, HydratedValue::Null) {
                                    if render_nil {
                                        let index = push_empty_out(arena, &element_name);
                                        frame.push_child_item(&attribute, OutItem::Element(index));
                                    }
                                    continue;
                                }
                                let text = value_text(item, &frame.plan_id)?;
                                let index = push_scalar_out(arena, &element_name, text);
                                frame.push_child_item(&attribute, OutItem::Element(index));
                            }
                        }
                        Some(value) => {
                            let text = value_text(value, &frame.plan_id)?;
                            let index = push_scalar_out(arena, &element_name, text);
                            frame.push_child_item(&attribute, OutItem::Element(index));
                        }
                    }
                }
                XmlRowKind::Spelling => {
                    // Multi-spelling rows serialize under the first declared
                    // spelling (Ruby's interpretive serializer), once per attribute.
                    if !frame.emitted_spellings.insert(attribute.clone()) {
                        continue;
                    }
                    let spellings = row_spellings(row, &attribute);
                    let element_name =
                        child_element_name(local_name(spellings[0]), frame.effective.as_ref());
                    match field.and_then(FieldValue::value) {
                        None | Some(HydratedValue::Null) => {
                            if render_nil {
                                let index = push_empty_out(arena, &element_name);
                                frame.push_child_item(&attribute, OutItem::Element(index));
                            }
                        }
                        Some(HydratedValue::Array(items)) => {
                            for item in items {
                                if matches!(item, HydratedValue::Null) {
                                    if render_nil {
                                        let index = push_empty_out(arena, &element_name);
                                        frame.push_child_item(&attribute, OutItem::Element(index));
                                    }
                                    continue;
                                }
                                let text = value_text(item, &frame.plan_id)?;
                                let index = push_scalar_out(arena, &element_name, text);
                                frame.push_child_item(&attribute, OutItem::Element(index));
                            }
                        }
                        Some(value) => {
                            let text = value_text(value, &frame.plan_id)?;
                            let index = push_scalar_out(arena, &element_name, text);
                            frame.push_child_item(&attribute, OutItem::Element(index));
                        }
                    }
                }
                XmlRowKind::Nested => {
                    let spellings = row_spellings(row, &attribute);
                    let element_name =
                        child_element_name(local_name(spellings[0]), frame.effective.as_ref());
                    let child_plan =
                        row.plan
                            .clone()
                            .ok_or_else(|| ExecutionError::UnsupportedRow {
                                plan_id: frame.plan_id.clone(),
                                detail: "nested row carries no child plan".into(),
                            })?;
                    let mut items = Vec::new();
                    collect_nested_items(
                        field.and_then(FieldValue::value),
                        render_nil,
                        &frame.plan_id,
                        &mut items,
                    )?;
                    if !items.is_empty() {
                        frame.pending = Some(EmitPending {
                            attribute,
                            child_plan,
                            element_name,
                            items,
                            cursor: 0,
                        });
                    }
                }
                XmlRowKind::CollectionNative => {
                    let spellings = row_spellings(row, &attribute);
                    let element_name =
                        child_element_name(local_name(spellings[0]), frame.effective.as_ref());
                    if let Some(child_plan) = row.plan.clone() {
                        let mut items = Vec::new();
                        collect_nested_items(
                            field.and_then(FieldValue::value),
                            render_nil,
                            &frame.plan_id,
                            &mut items,
                        )?;
                        if !items.is_empty() {
                            frame.pending = Some(EmitPending {
                                attribute,
                                child_plan,
                                element_name,
                                items,
                                cursor: 0,
                            });
                        }
                    } else {
                        match field.and_then(FieldValue::value) {
                            None | Some(HydratedValue::Null) => {
                                if render_nil {
                                    let index = push_empty_out(arena, &element_name);
                                    frame.push_child_item(&attribute, OutItem::Element(index));
                                }
                            }
                            Some(HydratedValue::Array(items)) => {
                                for item in items {
                                    if matches!(item, HydratedValue::Null) {
                                        if render_nil {
                                            let index = push_empty_out(arena, &element_name);
                                            frame.push_child_item(
                                                &attribute,
                                                OutItem::Element(index),
                                            );
                                        }
                                        continue;
                                    }
                                    let text = value_text(item, &frame.plan_id)?;
                                    let index = push_scalar_out(arena, &element_name, text);
                                    frame.push_child_item(&attribute, OutItem::Element(index));
                                }
                            }
                            Some(value) => {
                                let text = value_text(value, &frame.plan_id)?;
                                let index = push_scalar_out(arena, &element_name, text);
                                frame.push_child_item(&attribute, OutItem::Element(index));
                            }
                        }
                    }
                }
                other => {
                    return Err(ExecutionError::UnsupportedRow {
                        plan_id: frame.plan_id.clone(),
                        detail: format!("xml row kind {} is not executable", other.wire_name()),
                    })
                }
            }
        }
    }

    fn collect_nested_items(
        value: Option<&HydratedValue>,
        render_nil: bool,
        plan_id: &str,
        items: &mut Vec<Option<NodeId>>,
    ) -> Result<(), ExecutionError> {
        match value {
            None | Some(HydratedValue::Null) => {
                if render_nil {
                    items.push(None);
                }
            }
            Some(HydratedValue::Model(node)) => items.push(Some(*node)),
            Some(HydratedValue::Array(entries)) => {
                for item in entries {
                    match item {
                        HydratedValue::Model(node) => items.push(Some(*node)),
                        HydratedValue::Null | HydratedValue::Raw(Value::Null) => {
                            if render_nil {
                                items.push(None);
                            }
                        }
                        _ => {
                            return Err(ExecutionError::UnsupportedRow {
                                plan_id: plan_id.to_owned(),
                                detail: "non-model item in a nested XML collection".into(),
                            })
                        }
                    }
                }
            }
            Some(_) => {
                return Err(ExecutionError::UnsupportedRow {
                    plan_id: plan_id.to_owned(),
                    detail: "non-model value on a nested XML row".into(),
                })
            }
        }
        Ok(())
    }

    fn finish_emit_frame(frame: EmitFrame<'_>, arena: &mut Vec<OutElement>) -> usize {
        let assembled = if !frame.content_order.is_empty() {
            let mut content = Vec::new();
            for token in &frame.content_order {
                let lookup = match token {
                    ContentToken::Element { attribute, index } => {
                        Some((attribute.as_str(), *index as usize))
                    }
                    ContentToken::Text {
                        source: TextSource::Member { attribute, index },
                    }
                    | ContentToken::Cdata {
                        source: TextSource::Member { attribute, index },
                    } => Some((attribute.as_str(), *index as usize)),
                    _ => None,
                };
                if let Some((attribute, index)) = lookup {
                    if let Some(item) = frame
                        .items_by_attribute
                        .get(attribute)
                        .and_then(|items| items.get(index))
                    {
                        content.push(item.clone());
                    }
                }
            }
            content
        } else {
            let mut content = frame.default_children.clone();
            content.extend(frame.default_text.clone());
            content
        };
        let content: Vec<OutItem> = assembled
            .into_iter()
            .filter(|item| !matches!(item, OutItem::Text(text) if text.is_empty()))
            .collect();
        let mut out = frame.out;
        out.content = content;
        let index = arena.len();
        arena.push(out);
        index
    }
}

pub use lml_execution::{
    emit_xml, hydrate_xml, XmlExecutor, XmlPlanAttribute, XmlPlanClass, XmlPlanNamespace,
    XmlPlanSet, XmlValueMap,
};
