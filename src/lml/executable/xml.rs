//! Compile LML XML mappings into executable XML plan rows.

use super::{AttrSchema, AttrType, ClassSchema};
use crate::contracts::BuiltinType;
use crate::executor::xml::{
    XmlPlanAttribute, XmlPlanClass, XmlPlanNamespace, XmlPlanSet, XmlValueMap,
};
use crate::lml::document::{LmlMappingRule, LmlNamespace, LmlSerializationMapping};
use crate::lml::error::{LmlError, LmlResult};
use crate::lml::runtime::CompiledModel;
use crate::plan::{Plan, PlanGraph, ScalarType, XmlRow, XmlRowKind};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) fn compile_xml_plan_set(
    model: &CompiledModel,
    classes: &BTreeMap<String, ClassSchema>,
) -> LmlResult<XmlPlanSet> {
    let mut graph = PlanGraph::new();
    let mut xml_classes = BTreeMap::new();
    for (name, schema) in classes {
        let (class_plan, rows) = compile_class(model, schema)?;
        xml_classes.insert(name.clone(), class_plan);
        graph.insert(name.clone(), Plan::xml(name.clone(), None, rows, None));
    }
    graph
        .validate()
        .map_err(|error| LmlError::invalid(error.to_string()))?;
    Ok(XmlPlanSet {
        graph,
        classes: xml_classes,
    })
}

fn find_xml_mapping(schema: &ClassSchema) -> Option<&LmlSerializationMapping> {
    schema
        .xml_mappings
        .iter()
        .find(|mapping| mapping.format.as_deref() == Some("xml"))
}

fn namespace_from(
    model: &CompiledModel,
    schema: &ClassSchema,
    mapping: Option<&LmlSerializationMapping>,
) -> LmlResult<Option<XmlPlanNamespace>> {
    if let Some(mapping) = mapping {
        if let Some(reference) = mapping.namespace_ref.as_deref() {
            let namespace = model.namespaces.get(reference).ok_or_else(|| {
                LmlError::validation(format!(
                    "mapping xml {}: unknown namespace {reference:?}",
                    schema.name
                ))
            })?;
            return namespace_plan(namespace, &schema.name);
        }
        if let Some(rule) = mapping
            .rules
            .iter()
            .find(|rule| rule.kind.as_deref() == Some("namespace"))
            .and_then(|rule| rule.field.as_deref())
        {
            let namespace = model.namespaces.get(rule).ok_or_else(|| {
                LmlError::validation(format!(
                    "mapping xml {}: unknown namespace {rule:?}",
                    schema.name
                ))
            })?;
            return namespace_plan(namespace, &schema.name);
        }
        if model.namespaces.len() >= 2 {
            return Err(LmlError::validation(format!(
                "mapping xml {}: ambiguous default namespace — {} namespaces in scope ({}); declare one with 'namespace <name>'",
                schema.name,
                model.namespaces.len(),
                model
                    .namespaces
                    .keys()
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", ")
            )));
        }
        if let Some(namespace) = &schema.xml_namespace {
            if namespace.uri.is_some() {
                return namespace_plan(namespace, &schema.name);
            }
        }
        return Ok(None);
    }
    match &schema.xml_namespace {
        Some(namespace) if namespace.uri.is_some() => namespace_plan(namespace, &schema.name),
        _ => Ok(None),
    }
}

fn namespace_plan(namespace: &LmlNamespace, class: &str) -> LmlResult<Option<XmlPlanNamespace>> {
    let Some(uri) = namespace.uri.clone() else {
        return Err(LmlError::validation(format!(
            "class {class}: namespace has no uri"
        )));
    };
    Ok(Some(XmlPlanNamespace {
        uri,
        prefix: namespace.prefix.clone(),
    }))
}

fn compile_class(
    model: &CompiledModel,
    schema: &ClassSchema,
) -> LmlResult<(XmlPlanClass, Vec<XmlRow>)> {
    let mapping = find_xml_mapping(schema);
    let mut rows = Vec::new();
    let mut attributes = Vec::new();
    let mut render_nil = BTreeSet::new();
    let mut mixed_content = false;
    let mut value_maps: BTreeMap<String, XmlValueMap> = BTreeMap::new();
    let element;
    let namespace = namespace_from(model, schema, mapping)?;
    if let Some(mapping) = mapping {
        mixed_content = mapping.mixed_content;
        element = mapping
            .element_name
            .clone()
            .unwrap_or_else(|| schema.name.clone());
        let mut element_rules: Vec<&LmlMappingRule> = Vec::new();
        for rule in &mapping.rules {
            match rule.kind.as_deref().unwrap_or("") {
                "attribute" => {
                    let field = rule.field.as_deref().ok_or_else(|| {
                        LmlError::validation(format!(
                            "mapping xml {}: attribute rule has no field",
                            schema.name
                        ))
                    })?;
                    let attribute = schema.attribute(field).ok_or_else(|| {
                        LmlError::validation(format!(
                            "mapping xml {}: unknown attribute {field:?}",
                            schema.name
                        ))
                    })?;
                    let wire = rule.wire.clone().unwrap_or_else(|| attribute.name.clone());
                    attributes.push(XmlPlanAttribute {
                        attribute: attribute.name.clone(),
                        wire,
                        value_type: attribute.scalar_builtin(),
                    });
                }
                "content" => {
                    let field = rule.field.as_deref().ok_or_else(|| {
                        LmlError::validation(format!(
                            "mapping xml {}: content rule has no field",
                            schema.name
                        ))
                    })?;
                    let attribute = schema.attribute(field).ok_or_else(|| {
                        LmlError::validation(format!(
                            "mapping xml {}: unknown attribute {field:?}",
                            schema.name
                        ))
                    })?;
                    if mapping.mixed_content && !attribute.collection {
                        return Err(LmlError::validation(format!(
                            "mapping xml {}: mixed_content requires map_content attribute {field:?} to be a collection",
                            schema.name
                        )));
                    }
                    if let Some(value_map) = &rule.value_map {
                        value_maps.insert(
                            attribute.name.clone(),
                            XmlValueMap {
                                from: value_map.from.clone(),
                                to: value_map.to.clone(),
                            },
                        );
                    }
                    rows.push(content_row(attribute));
                    if attribute.render_nil {
                        render_nil.insert(attribute.name.clone());
                    }
                }
                "element" | "map" => element_rules.push(rule),
                "namespace" | "value" => {}
                other => {
                    return Err(LmlError::validation(format!(
                        "mapping xml {}: unsupported rule kind {other:?}",
                        schema.name
                    )))
                }
            }
        }
        for rule in element_rules {
            let field = rule.field.as_deref().ok_or_else(|| {
                LmlError::validation(format!(
                    "mapping xml {}: element rule has no field",
                    schema.name
                ))
            })?;
            let attribute = schema.attribute(field).ok_or_else(|| {
                LmlError::validation(format!(
                    "mapping xml {}: unknown attribute {field:?}",
                    schema.name
                ))
            })?;
            let wire = rule.wire.clone().unwrap_or_else(|| attribute.name.clone());
            rows.push(element_row(attribute, &wire));
            if attribute.render_nil {
                render_nil.insert(attribute.name.clone());
            }
        }
    } else {
        element = schema.name.clone();
        for attribute in &schema.attributes {
            if attribute.xml_role.as_deref() == Some("attribute") {
                attributes.push(XmlPlanAttribute {
                    attribute: attribute.name.clone(),
                    wire: attribute.name.clone(),
                    value_type: attribute.scalar_builtin(),
                });
            } else {
                rows.push(element_row(attribute, &attribute.name));
                if attribute.render_nil {
                    render_nil.insert(attribute.name.clone());
                }
            }
        }
    }
    Ok((
        XmlPlanClass {
            element,
            namespace,
            attributes,
            render_nil,
            mixed_content,
            value_maps,
        },
        rows,
    ))
}

fn element_row(attribute: &AttrSchema, wire: &str) -> XmlRow {
    match &attribute.ty {
        AttrType::Model(child) => {
            let kind = if attribute.collection {
                XmlRowKind::CollectionNative
            } else {
                XmlRowKind::Nested
            };
            XmlRow {
                kind,
                attribute: Some(attribute.name.clone()),
                spelling: vec![wire.to_owned()],
                delegate: None,
                value_type: None,
                plan: Some(child.clone()),
                instance_dependent: false,
                custom: None,
                cdata: None,
                ns: None,
                collection: attribute.collection,
                attribute_row: false,
                when_attribute: Default::default(),
                discriminator: None,
                unmatched: Default::default(),
            }
        }
        AttrType::Scalar(builtin) => {
            let kind = if attribute.collection {
                XmlRowKind::CollectionNative
            } else {
                XmlRowKind::Scalar
            };
            XmlRow {
                kind,
                attribute: Some(attribute.name.clone()),
                spelling: vec![wire.to_owned()],
                delegate: None,
                value_type: Some(ScalarType::Builtin(builtin.clone())),
                plan: None,
                instance_dependent: false,
                custom: None,
                cdata: None,
                ns: None,
                collection: attribute.collection,
                attribute_row: false,
                when_attribute: Default::default(),
                discriminator: None,
                unmatched: Default::default(),
            }
        }
    }
}

fn content_row(attribute: &AttrSchema) -> XmlRow {
    let builtin = match &attribute.ty {
        AttrType::Scalar(builtin) => builtin.clone(),
        AttrType::Model(_) => BuiltinType::String,
    };
    XmlRow {
        kind: XmlRowKind::Content,
        attribute: Some(attribute.name.clone()),
        spelling: Vec::new(),
        delegate: None,
        value_type: Some(ScalarType::Builtin(builtin)),
        plan: None,
        instance_dependent: false,
        custom: None,
        cdata: None,
        ns: None,
        collection: attribute.collection,
        attribute_row: false,
        when_attribute: Default::default(),
        discriminator: None,
        unmatched: Default::default(),
    }
}
