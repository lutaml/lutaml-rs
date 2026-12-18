//! XML plan execution over the compiled XML row vocabulary.
//!
//! The XML twin of the key-value executor: a plan graph of `PlanFormat::Xml`
//! plans rows of `XmlRow` kinds for element scalars, collections, nested
//! models and character content. Root metadata (element name, namespace,
//! attribute rows and `render_nil` attributes) lives on each class plan in
//! [`XmlPlanSet`]. Hydration produces the same arena-backed
//! [`HydratedDocument`] as the key-value lane; emission renders a compact,
//! deterministic XML document.

use super::{ExecutionError, FieldValue, HydratedDocument, HydratedModel, HydratedValue, NodeId};
use crate::contracts::BuiltinType;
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

/// Root metadata for one compiled XML model plan.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct XmlPlanClass {
    pub element: String,
    pub namespace: Option<XmlPlanNamespace>,
    pub attributes: Vec<XmlPlanAttribute>,
    /// Members whose absent or null value still emits an empty element.
    pub render_nil: BTreeSet<String>,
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
        let mut arena = Vec::new();
        let root_id = hydrate_element(plan, plan_id, &root, &mut arena)?;
        Ok(HydratedDocument {
            root: root_id,
            nodes: arena,
        })
    }

    pub fn emit(
        &self,
        plan: &XmlPlanSet,
        plan_id: &str,
        document: &HydratedDocument,
    ) -> Result<String, ExecutionError> {
        if !plan.classes.contains_key(plan_id) {
            return Err(ExecutionError::UnknownPlan {
                plan_id: plan_id.to_owned(),
            });
        }
        let root = emit_node(plan, plan_id, document.root, document, None, None)?;
        let mut out = String::new();
        write_element(&root, &mut out);
        Ok(out)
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
    super::cast_builtin(&builtin, &value)
}

fn set_field(node: &mut HydratedModel, attribute: &str, value: FieldValue) {
    node.set_field(attribute.to_owned(), value);
}

fn hydrate_element(
    plan: &XmlPlanSet,
    plan_id: &str,
    element: &XmlElement,
    arena: &mut Vec<HydratedModel>,
) -> Result<NodeId, ExecutionError> {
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
    let node_id = arena.len();
    arena.push(HydratedModel::new(
        plan_id.to_owned(),
        compiled.model.clone(),
    ));

    let mut fields: Vec<(String, FieldValue)> = Vec::new();
    for attribute in &class.attributes {
        if let Some(text) = element.attribute(&attribute.wire) {
            let value = cast_text(
                Some(&ScalarType::Builtin(attribute.value_type.clone())),
                text,
            )?;
            fields.push((attribute.attribute.clone(), FieldValue::Value(value)));
        }
    }

    for row in rows {
        let Some(attribute) = row.attribute.clone() else {
            continue;
        };
        match row.kind {
            XmlRowKind::Content | XmlRowKind::ContentDeferred => {
                let text = element.text.trim();
                if text.is_empty() {
                    fields.push((attribute, FieldValue::Null));
                } else {
                    let value = cast_text(row.value_type.as_ref(), text)?;
                    fields.push((attribute, FieldValue::Value(value)));
                }
            }
            XmlRowKind::Scalar => {
                let spellings = row_spellings(row, &attribute);
                if let Some(child) = element
                    .children
                    .iter()
                    .find(|child| matches_spelling(child, &spellings))
                {
                    let value = cast_text(row.value_type.as_ref(), &child.text)?;
                    fields.push((attribute, FieldValue::Value(value)));
                }
            }
            XmlRowKind::CollectionNative => {
                let spellings = row_spellings(row, &attribute);
                let matches: Vec<&XmlElement> = element
                    .children
                    .iter()
                    .filter(|child| matches_spelling(child, &spellings))
                    .collect();
                if let Some(child_plan) = &row.plan {
                    if matches.is_empty() {
                        continue;
                    }
                    let mut items = Vec::with_capacity(matches.len());
                    for child in matches {
                        let child_id = hydrate_element(plan, child_plan, child, arena)?;
                        items.push(HydratedValue::Model(child_id));
                    }
                    fields.push((attribute, FieldValue::Value(HydratedValue::Array(items))));
                } else if !matches.is_empty() {
                    let mut items = Vec::with_capacity(matches.len());
                    for child in matches {
                        items.push(cast_text(row.value_type.as_ref(), &child.text)?);
                    }
                    fields.push((attribute, FieldValue::Value(HydratedValue::Array(items))));
                }
            }
            XmlRowKind::Nested => {
                let spellings = row_spellings(row, &attribute);
                if let Some(child) = element
                    .children
                    .iter()
                    .find(|child| matches_spelling(child, &spellings))
                {
                    let child_plan =
                        row.plan
                            .as_deref()
                            .ok_or_else(|| ExecutionError::UnsupportedRow {
                                plan_id: plan_id.to_owned(),
                                detail: "nested row carries no child plan".into(),
                            })?;
                    let child_id = hydrate_element(plan, child_plan, child, arena)?;
                    fields.push((attribute, FieldValue::Value(HydratedValue::Model(child_id))));
                }
            }
            other => {
                return Err(ExecutionError::UnsupportedRow {
                    plan_id: plan_id.to_owned(),
                    detail: format!("xml row kind {} is not executable", other.wire_name()),
                })
            }
        }
    }

    let node = &mut arena[node_id];
    for (attribute, value) in fields {
        set_field(node, &attribute, value);
    }
    Ok(node_id)
}

struct OutElement {
    name: String,
    namespace: Option<String>,
    attributes: Vec<(String, String)>,
    children: Vec<OutElement>,
    text: String,
}

fn escape_text(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn escape_attr(text: &str) -> String {
    escape_text(text).replace('"', "&quot;")
}

fn write_element(element: &OutElement, out: &mut String) {
    out.push('<');
    out.push_str(&element.name);
    if let Some(namespace) = &element.namespace {
        out.push_str(" xmlns=\"");
        out.push_str(&escape_attr(namespace));
        out.push('"');
    }
    for (name, value) in &element.attributes {
        out.push(' ');
        out.push_str(name);
        out.push_str("=\"");
        out.push_str(&escape_attr(value));
        out.push('"');
    }
    if element.children.is_empty() && element.text.is_empty() {
        out.push_str("/>");
        return;
    }
    out.push('>');
    for child in &element.children {
        write_element(child, out);
    }
    if !element.text.is_empty() {
        out.push_str(&escape_text(&element.text));
    }
    out.push_str("</");
    out.push_str(&element.name);
    out.push('>');
}

fn value_text(value: &HydratedValue, plan_id: &str) -> Result<String, ExecutionError> {
    Ok(match value {
        HydratedValue::Null => String::new(),
        HydratedValue::Scalar(super::ScalarValue::Boolean(flag)) => {
            if *flag { "true" } else { "false" }.to_owned()
        }
        HydratedValue::Scalar(super::ScalarValue::Text { value, .. }) => value.clone(),
        HydratedValue::Raw(Value::Null) => String::new(),
        HydratedValue::Raw(Value::Bool(flag)) => if *flag { "true" } else { "false" }.to_owned(),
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

fn emit_node(
    plan: &XmlPlanSet,
    plan_id: &str,
    node_id: NodeId,
    document: &HydratedDocument,
    element_override: Option<&str>,
    inherited_ns: Option<&str>,
) -> Result<OutElement, ExecutionError> {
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
    let name = element_override
        .map(str::to_owned)
        .unwrap_or_else(|| class.element.clone());
    let (namespace, effective_ns) = match &class.namespace {
        Some(namespace) => {
            if inherited_ns == Some(namespace.uri.as_str()) {
                (None, Some(namespace.uri.clone()))
            } else {
                (Some(namespace.uri.clone()), Some(namespace.uri.clone()))
            }
        }
        None => {
            if inherited_ns.is_some() {
                (Some(String::new()), None)
            } else {
                (None, None)
            }
        }
    };
    let mut out = OutElement {
        name,
        namespace,
        attributes: Vec::new(),
        children: Vec::new(),
        text: String::new(),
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

    for row in rows {
        let Some(attribute) = row.attribute.as_deref() else {
            continue;
        };
        let field = field_value(document, node_id, attribute);
        let render_nil = class.render_nil.contains(attribute);
        match row.kind {
            XmlRowKind::Content | XmlRowKind::ContentDeferred => {
                if let Some(FieldValue::Value(value)) = field {
                    let text = match value {
                        HydratedValue::Array(items) => {
                            let mut joined = String::new();
                            for item in items {
                                joined.push_str(&value_text(item, plan_id)?);
                            }
                            joined
                        }
                        other => value_text(other, plan_id)?,
                    };
                    out.text.push_str(&text);
                }
            }
            XmlRowKind::Scalar => {
                let spellings = row_spellings(row, attribute);
                let element_name = local_name(spellings[0]).to_owned();
                match field.and_then(FieldValue::value) {
                    None | Some(HydratedValue::Null) => {
                        if render_nil {
                            out.children.push(OutElement {
                                name: element_name,
                                namespace: None,
                                attributes: Vec::new(),
                                children: Vec::new(),
                                text: String::new(),
                            });
                        }
                    }
                    Some(HydratedValue::Array(items)) => {
                        for item in items {
                            if matches!(item, HydratedValue::Null) {
                                if render_nil {
                                    out.children.push(OutElement {
                                        name: element_name.clone(),
                                        namespace: None,
                                        attributes: Vec::new(),
                                        children: Vec::new(),
                                        text: String::new(),
                                    });
                                }
                                continue;
                            }
                            out.children.push(OutElement {
                                name: element_name.clone(),
                                namespace: None,
                                attributes: Vec::new(),
                                children: Vec::new(),
                                text: value_text(item, plan_id)?,
                            });
                        }
                    }
                    Some(value) => out.children.push(OutElement {
                        name: element_name,
                        namespace: None,
                        attributes: Vec::new(),
                        children: Vec::new(),
                        text: value_text(value, plan_id)?,
                    }),
                }
            }
            XmlRowKind::Nested => {
                let spellings = row_spellings(row, attribute);
                emit_nested(
                    plan,
                    plan_id,
                    document,
                    row,
                    &spellings,
                    field,
                    render_nil,
                    effective_ns.as_deref(),
                    &mut out.children,
                )?;
            }
            XmlRowKind::CollectionNative => {
                let spellings = row_spellings(row, attribute);
                if row.plan.is_some() {
                    emit_nested(
                        plan,
                        plan_id,
                        document,
                        row,
                        &spellings,
                        field,
                        render_nil,
                        effective_ns.as_deref(),
                        &mut out.children,
                    )?;
                } else {
                    let element_name = local_name(spellings[0]).to_owned();
                    match field.and_then(FieldValue::value) {
                        None | Some(HydratedValue::Null) => {
                            if render_nil {
                                out.children.push(OutElement {
                                    name: element_name,
                                    namespace: None,
                                    attributes: Vec::new(),
                                    children: Vec::new(),
                                    text: String::new(),
                                });
                            }
                        }
                        Some(HydratedValue::Array(items)) => {
                            for item in items {
                                if matches!(item, HydratedValue::Null) {
                                    if render_nil {
                                        out.children.push(OutElement {
                                            name: element_name.clone(),
                                            namespace: None,
                                            attributes: Vec::new(),
                                            children: Vec::new(),
                                            text: String::new(),
                                        });
                                    }
                                    continue;
                                }
                                out.children.push(OutElement {
                                    name: element_name.clone(),
                                    namespace: None,
                                    attributes: Vec::new(),
                                    children: Vec::new(),
                                    text: value_text(item, plan_id)?,
                                });
                            }
                        }
                        Some(value) => out.children.push(OutElement {
                            name: element_name,
                            namespace: None,
                            attributes: Vec::new(),
                            children: Vec::new(),
                            text: value_text(value, plan_id)?,
                        }),
                    }
                }
            }
            other => {
                return Err(ExecutionError::UnsupportedRow {
                    plan_id: plan_id.to_owned(),
                    detail: format!("xml row kind {} is not executable", other.wire_name()),
                })
            }
        }
    }
    Ok(out)
}

#[allow(clippy::too_many_arguments)]
fn emit_nested(
    plan: &XmlPlanSet,
    plan_id: &str,
    document: &HydratedDocument,
    row: &XmlRow,
    spellings: &[&str],
    field: Option<&FieldValue>,
    render_nil: bool,
    inherited_ns: Option<&str>,
    children: &mut Vec<OutElement>,
) -> Result<(), ExecutionError> {
    let element_name = local_name(spellings[0]);
    let emit_one = |node: NodeId, children: &mut Vec<OutElement>| -> Result<(), ExecutionError> {
        let child_plan = row
            .plan
            .as_deref()
            .ok_or_else(|| ExecutionError::UnsupportedRow {
                plan_id: plan_id.to_owned(),
                detail: "nested row carries no child plan".into(),
            })?;
        children.push(emit_node(
            plan,
            child_plan,
            node,
            document,
            Some(element_name),
            inherited_ns,
        )?);
        Ok(())
    };
    let empty = |children: &mut Vec<OutElement>| {
        children.push(OutElement {
            name: element_name.to_owned(),
            namespace: None,
            attributes: Vec::new(),
            children: Vec::new(),
            text: String::new(),
        });
    };
    match field.and_then(FieldValue::value) {
        None | Some(HydratedValue::Null) => {
            if render_nil {
                empty(children);
            }
        }
        Some(HydratedValue::Model(node)) => emit_one(*node, children)?,
        Some(HydratedValue::Array(items)) => {
            for item in items {
                match item {
                    HydratedValue::Model(node) => emit_one(*node, children)?,
                    HydratedValue::Null => {
                        if render_nil {
                            empty(children);
                        }
                    }
                    HydratedValue::Raw(Value::Null) => {
                        if render_nil {
                            empty(children);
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
