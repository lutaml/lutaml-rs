//! XML transfer for the LML document graph.
//!
//! The shape matches `Lutaml::Lml::Document`'s XML mapping over the
//! `https://www.lutaml.org/ns/lml` namespace, including its preferred `lml`
//! prefix, the root `lml_version` attribute, repeated elements for collection
//! entries, and JSON-encoded `literal_value` payloads.

use super::bounds::{BoundKind, LmlSecurityBounds};
use super::document::*;
use super::error::{LmlError, LmlResult};
use super::transfer::{TRANSFER_XML_NAMESPACE, TRANSFER_XML_PREFIX};

#[derive(Clone, Debug, PartialEq)]
struct XmlNode {
    name: String,
    attrs: Vec<(String, String)>,
    children: Vec<XmlNode>,
    text: String,
    force_text: bool,
    position: Option<SourcePosition>,
}

impl XmlNode {
    fn element(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            attrs: Vec::new(),
            children: Vec::new(),
            text: String::new(),
            force_text: false,
            position: None,
        }
    }

    fn text(name: impl Into<String>, value: impl Into<String>) -> Self {
        let mut node = Self::element(name);
        node.text = value.into();
        node.force_text = true;
        node
    }

    fn attr(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.attrs.push((name.into(), value.into()));
        self
    }

    fn push(mut self, child: XmlNode) -> Self {
        self.children.push(child);
        self
    }

    fn child(&self, name: &str) -> Option<&XmlNode> {
        self.children.iter().find(|child| child.name == name)
    }

    fn children_named(&self, name: &str) -> Vec<&XmlNode> {
        self.children
            .iter()
            .filter(|child| child.name == name)
            .collect()
    }

    fn attr_value(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }
}

// ---------------------------------------------------------------------------
// Serialization
// ---------------------------------------------------------------------------

/// Serialize a graph to the LML XML transfer representation.
pub fn to_xml(document: &LmlDocument, prefix: Option<&str>) -> String {
    let root = document_element(document);
    let mut out = String::new();
    match prefix {
        Some(prefix) => write_element(
            &root,
            &mut out,
            0,
            Some(prefix),
            Some((format!("xmlns:{prefix}"), TRANSFER_XML_NAMESPACE.into())),
        ),
        None => write_element(
            &root,
            &mut out,
            0,
            None,
            Some(("xmlns".into(), TRANSFER_XML_NAMESPACE.into())),
        ),
    }
    out
}

fn write_element(
    node: &XmlNode,
    out: &mut String,
    level: usize,
    prefix: Option<&str>,
    declaration: Option<(String, String)>,
) {
    let indent = "  ".repeat(level);
    let qname = match prefix {
        Some(prefix) => format!("{prefix}:{}", node.name),
        None => node.name.clone(),
    };
    out.push_str(&indent);
    out.push('<');
    out.push_str(&qname);
    if let Some((name, value)) = declaration {
        out.push_str(&format!(" {}=\"{}\"", name, escape_attr(&value)));
    }
    for (name, value) in &node.attrs {
        out.push_str(&format!(" {}=\"{}\"", name, escape_attr(value)));
    }
    let has_children = !node.children.is_empty();
    let has_text = !node.text.is_empty() || node.force_text;
    if !has_children && !has_text {
        out.push_str("/>");
        return;
    }
    out.push('>');
    if !has_children {
        out.push_str(&escape_text(&node.text));
        out.push_str(&format!("</{qname}>"));
        return;
    }
    out.push('\n');
    for child in &node.children {
        write_element(child, out, level + 1, prefix, None);
        out.push('\n');
    }
    out.push_str(&indent);
    out.push_str(&format!("</{qname}>"));
}

fn escape_text(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn escape_attr(text: &str) -> String {
    escape_text(text).replace('"', "&quot;")
}

fn bool_text(value: bool) -> String {
    if value {
        "true".into()
    } else {
        "false".into()
    }
}

fn text_element(name: &str, value: &str) -> XmlNode {
    if value.is_empty() {
        XmlNode::element(name)
    } else {
        XmlNode::text(name, value)
    }
}

fn opt_text_element(name: &str, value: &Option<String>) -> Option<XmlNode> {
    value.as_ref().map(|value| text_element(name, value))
}

fn list_elements(name: &str, values: &[String]) -> Vec<XmlNode> {
    values
        .iter()
        .map(|value| text_element(name, value))
        .collect()
}

fn document_element(document: &LmlDocument) -> XmlNode {
    let mut root = XmlNode::element("document");
    if let Some(version) = &document.lml_version {
        root = root.attr("lml_version", version.clone());
    }
    let mut children = Vec::new();
    children.extend(opt_text_element("name", &document.name));
    children.extend(opt_text_element("title", &document.title));
    children.extend(opt_text_element("caption", &document.caption));
    children.extend(document.groups.iter().map(group_element));
    children.extend(document.fidelity.as_ref().map(fidelity_element));
    children.extend(opt_text_element("fontname", &document.fontname));
    children.extend(list_elements("comment", &document.comments));
    children.extend(document.classes.iter().map(class_element));
    children.extend(document.data_types.iter().map(data_type_element));
    children.extend(document.enums.iter().map(enum_element));
    children.extend(document.packages.iter().map(package_element));
    children.extend(document.namespaces.iter().map(namespace_element));
    if !document.model_versions.is_empty() {
        let mut container = XmlNode::element("model_versions");
        for (name, version) in &document.model_versions {
            // Always carry a text node so an empty version serializes as an
            // open/close pair, matching the Ruby transfer writer.
            container = container
                .push(XmlNode::text("version", version.clone()).attr("name", name.clone()));
        }
        children.push(container);
    }
    children.extend(
        document
            .serialization_mappings
            .iter()
            .map(serialization_mapping_element),
    );
    children.extend(document.primitives.iter().map(primitive_element));
    children.extend(document.associations.iter().map(association_element));
    children.extend(document.diagrams.iter().map(diagram_element));
    children.extend(document.instance.iter().map(|i| instance_element(i)));
    children.extend(list_elements("require", &document.requires));
    children.extend(list_elements("include", &document.include_paths));
    children.extend(document.instances.as_ref().map(instance_collection_element));
    children.extend(document.grammars.iter().map(grammar_element));
    children.extend(document.view_imports.iter().map(view_import_element));
    children.extend(
        document
            .show_filter
            .as_ref()
            .map(|filter| filter_element("show_filter", filter)),
    );
    children.extend(
        document
            .hide_filter
            .as_ref()
            .map(|filter| filter_element("hide_filter", filter)),
    );
    root.children = children;
    root
}

fn group_element(group: &LmlGroup) -> XmlNode {
    let mut node = XmlNode::element("group");
    node.children.extend(opt_text_element("id", &group.id));
    node.children.extend(list_elements("value", &group.values));
    node.children.extend(group.groups.iter().map(group_element));
    node
}

fn fidelity_element(fidelity: &LmlFidelity) -> XmlNode {
    let mut node = XmlNode::element("fidelity");
    if let Some(value) = fidelity.hide_members {
        node.children
            .push(XmlNode::text("hideMembers", bool_text(value)));
    }
    if let Some(value) = fidelity.hide_other_classes {
        node.children
            .push(XmlNode::text("hideOtherClasses", bool_text(value)));
    }
    node
}

fn namespace_element(namespace: &LmlNamespace) -> XmlNode {
    let mut node = XmlNode::element("namespace");
    node.children
        .extend(opt_text_element("name", &namespace.name));
    node.children
        .extend(opt_text_element("uri", &namespace.uri));
    node.children
        .extend(opt_text_element("prefix", &namespace.prefix));
    node
}

fn class_element(class: &LmlUmlClass) -> XmlNode {
    let mut node = XmlNode::element("class");
    node.children.extend(opt_text_element("name", &class.name));
    node.children
        .extend(opt_text_element("definition", &class.definition));
    node.children
        .extend(list_elements("stereotype", &class.stereotype));
    if !class.visibility.is_empty() && class.visibility != "public" {
        node.children
            .push(text_element("visibility", &class.visibility));
    }
    node.children
        .extend(list_elements("comment", &class.comments));
    if class.is_abstract {
        node.children.push(XmlNode::text("is_abstract", "true"));
    }
    node.children
        .extend(list_elements("nested_classifier", &class.nested_classifier));
    node.children
        .extend(opt_text_element("type", &class.r#type));
    node.children
        .extend(class.attributes.iter().map(attribute_element));
    node.children
        .extend(opt_text_element("modifier", &class.modifier));
    node.children
        .extend(class.constraints.iter().map(constraint_element));
    node.children
        .extend(class.operations.iter().map(operation_element));
    node.children
        .extend(class.data_types.iter().map(data_type_element));
    node.children
        .extend(class.associations.iter().map(association_element));
    node.children
        .extend(class.wire_mappings.iter().map(mapping_element));
    node.children
        .extend(class.string_formats.iter().map(string_format_element));
    node.children
        .extend(class.derived_fields.iter().map(derived_field_element));
    node.children.extend(
        class
            .serialization_mappings
            .iter()
            .map(serialization_mapping_element),
    );
    node.children.extend(class.xml_namespace.as_ref().map(|ns| {
        let mut element = namespace_element(ns);
        element.name = "xml_namespace".into();
        element
    }));
    node.children
        .extend(opt_text_element("parent_class", &class.parent_class));
    node
}

fn attribute_element(attribute: &LmlAttribute) -> XmlNode {
    attribute_element_named(attribute, "attribute")
}

fn attribute_element_named(attribute: &LmlAttribute, name: &str) -> XmlNode {
    let mut node = XmlNode::element(name);
    node.children
        .extend(opt_text_element("name", &attribute.name));
    if !attribute.visibility.is_empty() && attribute.visibility != "public" {
        node.children
            .push(text_element("visibility", &attribute.visibility));
    }
    node.children
        .extend(opt_text_element("type", &attribute.r#type));
    node.children.extend(opt_text_element("id", &attribute.id));
    node.children
        .extend(opt_text_element("contain", &attribute.contain));
    node.children
        .extend(opt_text_element("static", &attribute.static_));
    node.children
        .extend(attribute.cardinality.as_ref().map(|c| {
            let mut element = cardinality_element(c);
            element.name = "cardinality".into();
            element
        }));
    if attribute.literal {
        node.children.push(XmlNode::text("literal", "true"));
    }
    if attribute.is_derived {
        node.children.push(XmlNode::text("is_derived", "true"));
    }
    if attribute.is_static {
        node.children.push(XmlNode::text("is_static", "true"));
    }
    if attribute.is_read_only {
        node.children.push(XmlNode::text("is_read_only", "true"));
    }
    node.children
        .extend(list_elements("stereotype", &attribute.stereotype));
    node.children
        .extend(opt_text_element("definition", &attribute.definition));
    node.children
        .extend(opt_text_element("association", &attribute.association));
    node.children
        .extend(opt_text_element("default", &attribute.default));
    node.children
        .extend(list_elements("allowed_value", &attribute.value_set));
    node.children
        .extend(opt_text_element("pattern", &attribute.pattern));
    node.children
        .extend(opt_text_element("xml_role", &attribute.xml_role));
    node.children.extend(
        attribute
            .properties
            .iter()
            .map(|property| attribute_element_named(property, "property")),
    );
    if let Some(value) = &attribute.value {
        let json = serde_json::to_string(value.as_value()).unwrap_or_else(|_| "null".into());
        node.children.push(XmlNode::text("literal_value", json));
    }
    node.children
        .extend(attribute.attributes.iter().map(attribute_element));
    if let Some(extended) = attribute.extended {
        node.children
            .push(XmlNode::text("extended", bool_text(extended)));
    }
    node.children
        .extend(attribute.instances.iter().map(instance_element));
    node
}

fn cardinality_element(cardinality: &LmlCardinality) -> XmlNode {
    let mut node = XmlNode::element("cardinality");
    node.children
        .extend(opt_text_element("min", &cardinality.min));
    node.children
        .extend(opt_text_element("max", &cardinality.max));
    node
}

fn instance_element(instance: &LmlInstance) -> XmlNode {
    let mut node = XmlNode::element("instance");
    node.children
        .extend(opt_text_element("name", &instance.name));
    node.children
        .extend(opt_text_element("type", &instance.r#type));
    node.children.extend(opt_text_element("isa", &instance.isa));
    node.children
        .extend(instance.attributes.iter().map(attribute_element));
    node.children.extend(
        instance
            .instance
            .as_ref()
            .map(|nested| instance_element(nested)),
    );
    node.children.extend(
        instance
            .template
            .iter()
            .map(|entry| attribute_element_named(entry, "template")),
    );
    node.children
        .extend(opt_text_element("parent", &instance.parent));
    node
}

fn enum_element(enumeration: &LmlEnum) -> XmlNode {
    let mut node = XmlNode::element("enum");
    node.children
        .extend(opt_text_element("name", &enumeration.name));
    node.children
        .extend(opt_text_element("definition", &enumeration.definition));
    if !enumeration.keyword.is_empty() && enumeration.keyword != "enumeration" {
        node.children
            .push(text_element("keyword", &enumeration.keyword));
    }
    node.children
        .extend(list_elements("stereotype", &enumeration.stereotype));
    if !enumeration.visibility.is_empty() && enumeration.visibility != "public" {
        node.children
            .push(text_element("visibility", &enumeration.visibility));
    }
    if enumeration.is_abstract {
        node.children.push(XmlNode::text("is_abstract", "true"));
    }
    node.children
        .extend(enumeration.attributes.iter().map(attribute_element));
    node.children
        .extend(opt_text_element("modifier", &enumeration.modifier));
    node.children.extend(opt_text_element(
        "from_table_name",
        &enumeration.from_table_name,
    ));
    node.children.extend(opt_text_element(
        "from_table_artifact",
        &enumeration.from_table_artifact,
    ));
    node.children
        .extend(enumeration.operations.iter().map(operation_element));
    node.children
        .extend(enumeration.values.iter().map(value_element));
    node.children
        .extend(enumeration.member_fields.iter().map(member_field_element));
    node
}

fn member_field_element(field: &LmlMemberField) -> XmlNode {
    let mut node = XmlNode::element("member_field");
    node.children.extend(opt_text_element("name", &field.name));
    node.children
        .extend(opt_text_element("type", &field.r#type));
    node
}

fn value_element(value: &LmlValue) -> XmlNode {
    let mut node = XmlNode::element("value");
    node.children.extend(opt_text_element("name", &value.name));
    node.children.extend(opt_text_element("id", &value.id));
    node.children
        .extend(opt_text_element("type", &value.r#type));
    node.children
        .extend(opt_text_element("definition", &value.definition));
    node
}

fn data_type_element(data_type: &LmlDataType) -> XmlNode {
    let mut node = XmlNode::element("data_type");
    node.children
        .extend(opt_text_element("name", &data_type.name));
    node.children
        .extend(opt_text_element("definition", &data_type.definition));
    if !data_type.keyword.is_empty() && data_type.keyword != "dataType" {
        node.children
            .push(text_element("keyword", &data_type.keyword));
    }
    node.children
        .extend(list_elements("stereotype", &data_type.stereotype));
    if !data_type.visibility.is_empty() && data_type.visibility != "public" {
        node.children
            .push(text_element("visibility", &data_type.visibility));
    }
    if data_type.is_abstract {
        node.children.push(XmlNode::text("is_abstract", "true"));
    }
    node.children.extend(list_elements(
        "nested_classifier",
        &data_type.nested_classifier,
    ));
    node.children
        .extend(opt_text_element("type", &data_type.r#type));
    node.children
        .extend(data_type.attributes.iter().map(attribute_element));
    node.children
        .extend(opt_text_element("modifier", &data_type.modifier));
    node.children
        .extend(data_type.constraints.iter().map(constraint_element));
    node.children
        .extend(data_type.operations.iter().map(operation_element));
    node.children
        .extend(data_type.data_types.iter().map(data_type_element));
    node.children
        .extend(data_type.associations.iter().map(association_element));
    node.children
        .extend(data_type.wire_mappings.iter().map(mapping_element));
    node.children
        .extend(data_type.derived_fields.iter().map(derived_field_element));
    node.children.extend(
        data_type
            .serialization_mappings
            .iter()
            .map(serialization_mapping_element),
    );
    node
}

fn primitive_element(primitive: &LmlPrimitiveType) -> XmlNode {
    let mut node = XmlNode::element("primitive");
    node.children
        .extend(opt_text_element("name", &primitive.name));
    if !primitive.keyword.is_empty() && primitive.keyword != "primitive" {
        node.children
            .push(text_element("keyword", &primitive.keyword));
    }
    node.children
        .extend(opt_text_element("definition", &primitive.definition));
    node.children
        .extend(list_elements("stereotype", &primitive.stereotype));
    if !primitive.visibility.is_empty() && primitive.visibility != "public" {
        node.children
            .push(text_element("visibility", &primitive.visibility));
    }
    if primitive.is_abstract {
        node.children.push(XmlNode::text("is_abstract", "true"));
    }
    node.children
        .extend(primitive.attributes.iter().map(attribute_element));
    node.children
        .extend(primitive.operations.iter().map(operation_element));
    node.children
        .extend(primitive.associations.iter().map(association_element));
    node
}

fn package_element(package: &LmlPackage) -> XmlNode {
    let mut node = XmlNode::element("package");
    node.children
        .extend(opt_text_element("name", &package.name));
    node.children
        .extend(opt_text_element("definition", &package.definition));
    node.children
        .extend(opt_text_element("keyword", &package.keyword));
    node.children
        .extend(list_elements("stereotype", &package.stereotype));
    if !package.visibility.is_empty() && package.visibility != "public" {
        node.children
            .push(text_element("visibility", &package.visibility));
    }
    node.children
        .extend(list_elements("contents", &package.contents));
    node.children
        .extend(package.classes.iter().map(class_element));
    node.children.extend(package.enums.iter().map(enum_element));
    node.children
        .extend(package.data_types.iter().map(data_type_element));
    node.children
        .extend(package.packages.iter().map(package_element));
    node.children
        .extend(package.diagrams.iter().map(diagram_element));
    node.children
        .extend(package.default_string_formats.iter().map(|format| {
            let mut element = string_format_element(format);
            element.name = "default_string_format".into();
            element
        }));
    node
}

fn constraint_element(constraint: &LmlConstraint) -> XmlNode {
    let mut node = XmlNode::element("constraint");
    node.children
        .extend(opt_text_element("name", &constraint.name));
    node.children
        .extend(opt_text_element("definition", &constraint.definition));
    node.children
        .extend(opt_text_element("keyword", &constraint.keyword));
    node.children
        .extend(list_elements("stereotype", &constraint.stereotype));
    if !constraint.visibility.is_empty() && constraint.visibility != "public" {
        node.children
            .push(text_element("visibility", &constraint.visibility));
    }
    node.children
        .extend(opt_text_element("body", &constraint.body));
    node.children
        .extend(opt_text_element("type", &constraint.r#type));
    node.children
        .extend(opt_text_element("weight", &constraint.weight));
    node.children
        .extend(opt_text_element("status", &constraint.status));
    node
}

fn operation_element(operation: &LmlOperation) -> XmlNode {
    let mut node = XmlNode::element("operation");
    node.children
        .extend(opt_text_element("name", &operation.name));
    node.children
        .extend(opt_text_element("definition", &operation.definition));
    node.children
        .extend(opt_text_element("keyword", &operation.keyword));
    node.children
        .extend(list_elements("stereotype", &operation.stereotype));
    if !operation.visibility.is_empty() && operation.visibility != "public" {
        node.children
            .push(text_element("visibility", &operation.visibility));
    }
    node.children.extend(opt_text_element("id", &operation.id));
    node.children
        .extend(opt_text_element("return_type", &operation.return_type))
        .extend(operation.return_cardinality.as_ref().map(|cardinality| {
            let mut element = cardinality_element(cardinality);
            element.name = "return_cardinality".into();
            element
        }));
    node.children.extend(opt_text_element(
        "parameter_type",
        &operation.parameter_type,
    ));
    if operation.is_static {
        node.children.push(XmlNode::text("is_static", "true"));
    }
    if operation.is_abstract {
        node.children.push(XmlNode::text("is_abstract", "true"));
    }
    node.children
        .extend(operation.owned_parameter.iter().map(parameter_element));
    node
}

fn parameter_element(parameter: &LmlOperationParameter) -> XmlNode {
    let mut node = XmlNode::element("parameter");
    node.children
        .extend(opt_text_element("name", &parameter.name));
    node.children
        .extend(opt_text_element("type", &parameter.r#type));
    if !parameter.direction.is_empty() && parameter.direction != "in" {
        node.children
            .push(text_element("direction", &parameter.direction));
    }
    node.children
        .extend(opt_text_element("default", &parameter.default));
    node
}

fn association_element(association: &LmlAssociation) -> XmlNode {
    let mut node = XmlNode::element("association");
    node.children
        .extend(opt_text_element("name", &association.name));
    node.children
        .extend(opt_text_element("definition", &association.definition));
    node.children
        .extend(opt_text_element("keyword", &association.keyword));
    node.children
        .extend(list_elements("stereotype", &association.stereotype));
    if !association.visibility.is_empty() && association.visibility != "public" {
        node.children
            .push(text_element("visibility", &association.visibility));
    }
    node.children
        .extend(opt_text_element("owner_end", &association.owner_end));
    node.children.extend(opt_text_element(
        "owner_end_attribute_name",
        &association.owner_end_attribute_name,
    ));
    node.children.extend(
        association
            .owner_end_cardinality
            .as_ref()
            .map(|cardinality| {
                let mut element = cardinality_element(cardinality);
                element.name = "owner_end_cardinality".into();
                element
            }),
    );
    node.children.extend(opt_text_element(
        "owner_end_type",
        &association.owner_end_type,
    ));
    node.children
        .extend(opt_text_element("member_end", &association.member_end));
    node.children.extend(opt_text_element(
        "member_end_attribute_name",
        &association.member_end_attribute_name,
    ));
    node.children.extend(
        association
            .member_end_cardinality
            .as_ref()
            .map(|cardinality| {
                let mut element = cardinality_element(cardinality);
                element.name = "member_end_cardinality".into();
                element
            }),
    );
    node.children.extend(opt_text_element(
        "member_end_type",
        &association.member_end_type,
    ));
    node.children
        .extend(opt_text_element("static", &association.static_));
    node.children
        .extend(association.action.as_ref().map(|action| {
            let mut element = XmlNode::element("action");
            element
                .children
                .extend(opt_text_element("verb", &action.verb));
            element
                .children
                .extend(opt_text_element("direction", &action.direction));
            element
        }));
    node
}

fn diagram_element(diagram: &LmlDiagram) -> XmlNode {
    let mut node = XmlNode::element("diagram");
    node.children
        .extend(opt_text_element("name", &diagram.name));
    node.children
        .extend(opt_text_element("definition", &diagram.definition));
    node.children
        .extend(opt_text_element("keyword", &diagram.keyword));
    node.children
        .extend(list_elements("stereotype", &diagram.stereotype));
    if !diagram.visibility.is_empty() && diagram.visibility != "public" {
        node.children
            .push(text_element("visibility", &diagram.visibility));
    }
    node.children
        .extend(opt_text_element("package_id", &diagram.package_id));
    node.children
        .extend(opt_text_element("package_name", &diagram.package_name));
    node.children
        .extend(opt_text_element("diagram_type", &diagram.diagram_type));
    node
}

fn mapping_element(mapping: &LmlMapping) -> XmlNode {
    let mut node = XmlNode::element("wire_mapping");
    node.children
        .extend(opt_text_element("format", &mapping.format));
    node.children
        .extend(opt_text_element("wire", &mapping.wire));
    node.children.extend(opt_text_element("to", &mapping.to));
    node
}

fn serialization_mapping_element(mapping: &LmlSerializationMapping) -> XmlNode {
    let mut node = XmlNode::element("serialization_mapping");
    node.children
        .extend(opt_text_element("format", &mapping.format));
    node.children
        .extend(opt_text_element("target", &mapping.target));
    node.children
        .extend(opt_text_element("element_name", &mapping.element_name));
    node.children
        .extend(opt_text_element("namespace_ref", &mapping.namespace_ref));
    if mapping.mixed_content {
        node.children.push(XmlNode::text("mixed_content", "true"));
    }
    for rule in &mapping.rules {
        let mut element = XmlNode::element("rule");
        element
            .children
            .extend(opt_text_element("kind", &rule.kind));
        element
            .children
            .extend(opt_text_element("wire", &rule.wire));
        element
            .children
            .extend(opt_text_element("field", &rule.field));
        element
            .children
            .extend(opt_text_element("mode", &rule.mode));
        element
            .children
            .extend(opt_text_element("discriminator", &rule.discriminator));
        if let Some(value_map) = &rule.value_map {
            element.children.push(value_map_element(value_map));
        }
        if !rule.polymorphic_map.is_empty() {
            let mut map = XmlNode::element("polymorphic_map");
            for (class, wire) in &rule.polymorphic_map {
                map.children.push(
                    XmlNode::element("entry")
                        .attr("class", class.clone())
                        .attr("wire", wire.clone()),
                );
            }
            element.children.push(map);
        }
        node.children.push(element);
    }
    node
}

fn value_map_element(value_map: &LmlValueMap) -> XmlNode {
    let mut node = XmlNode::element("value_map");
    for (direction, entries) in [("from", &value_map.from), ("to", &value_map.to)] {
        if entries.is_empty() {
            continue;
        }
        let mut dir = XmlNode::element(direction.to_string());
        for (key, value) in entries {
            dir.children.push(
                XmlNode::element("entry")
                    .attr("key", key.clone())
                    .attr("value", value.clone()),
            );
        }
        node.children.push(dir);
    }
    node
}

fn value_map_from(node: &XmlNode) -> Option<LmlValueMap> {
    let vm = node.child("value_map")?;
    let entries = |direction: &str| -> std::collections::BTreeMap<String, String> {
        vm.child(direction)
            .map_or_else(std::collections::BTreeMap::new, |dir| {
                dir.children_named("entry")
                    .into_iter()
                    .filter_map(|entry| {
                        Some((
                            entry.attr_value("key")?.to_owned(),
                            entry.attr_value("value")?.to_owned(),
                        ))
                    })
                    .collect()
            })
    };
    Some(LmlValueMap {
        from: entries("from"),
        to: entries("to"),
    })
}

fn string_format_element(format: &LmlStringFormat) -> XmlNode {
    let mut node = XmlNode::element("string_format");
    node.children
        .extend(opt_text_element("format", &format.format));
    node.children
        .extend(opt_text_element("artifact", &format.artifact));
    node.children.extend(opt_text_element("root", &format.root));
    node
}

fn derived_field_element(field: &LmlDerivedField) -> XmlNode {
    let mut node = XmlNode::element("derived_field");
    node.children.extend(opt_text_element("name", &field.name));
    node.children
        .extend(opt_text_element("type", &field.r#type));
    node
}

fn instance_collection_element(collection: &LmlInstanceCollection) -> XmlNode {
    let mut node = XmlNode::element("instances");
    node.children
        .extend(opt_text_element("name", &collection.name));
    node.children
        .extend(collection.instances.iter().map(instance_element));
    node.children
        .extend(collection.imports.iter().map(import_element));
    node.children
        .extend(collection.exports.iter().map(export_element));
    node.children
        .extend(collection.collections.iter().map(collection_element));
    node
}

fn import_element(import: &LmlInstancesImport) -> XmlNode {
    let mut node = XmlNode::element("import");
    node.children
        .extend(opt_text_element("format_type", &import.format_type));
    node.children.extend(opt_text_element("file", &import.file));
    node.children
        .extend(import.attributes.iter().map(attribute_element));
    node
}

fn export_element(export: &LmlInstancesExport) -> XmlNode {
    let mut node = XmlNode::element("export");
    node.children
        .extend(opt_text_element("format_type", &export.format_type));
    node.children
        .extend(export.attributes.iter().map(attribute_element));
    node
}

fn collection_element(collection: &LmlCollection) -> XmlNode {
    let mut node = XmlNode::element("collection");
    node.children
        .extend(opt_text_element("name", &collection.name));
    node.children
        .extend(list_elements("include", &collection.includes));
    node.children
        .extend(list_elements("validation", &collection.validations));
    node
}

fn grammar_element(grammar: &LmlGrammarDeclaration) -> XmlNode {
    let mut node = XmlNode::element("grammar");
    node.children
        .extend(opt_text_element("name", &grammar.name));
    node.children
        .extend(opt_text_element("source", &grammar.source));
    node.children
        .extend(opt_text_element("root", &grammar.root));
    node.children.extend(list_elements("rule", &grammar.rule));
    node.children.extend(list_elements("put", &grammar.put));
    if !grammar.bounds.is_default() {
        let mut bounds = XmlNode::element("bounds");
        for (key, value) in grammar.bounds.grammar_entries() {
            bounds.children.push(XmlNode::text(key, value.to_string()));
        }
        node.children.push(bounds);
    }
    node
}

fn view_import_element(import: &LmlViewImport) -> XmlNode {
    let mut node = XmlNode::element("view_import");
    node.children.extend(opt_text_element("path", &import.path));
    node
}

fn filter_element(name: &str, filter: &LmlViewFilter) -> XmlNode {
    let mut node = XmlNode::element(name);
    node.children
        .extend(list_elements("entity_name", &filter.entity_names));
    node
}

// ---------------------------------------------------------------------------
// Deserialization
// ---------------------------------------------------------------------------

/// Parse a document from the LML XML transfer representation under the
/// documented default security bounds.
pub fn from_xml(input: &str) -> LmlResult<LmlDocument> {
    from_xml_with_bounds(input, &LmlSecurityBounds::default())
}

/// Parse a document from the LML XML transfer representation with explicit
/// grammar security bounds enforced while parsing (before the document graph
/// is materialized).
pub fn from_xml_with_bounds(input: &str, bounds: &LmlSecurityBounds) -> LmlResult<LmlDocument> {
    bounds.check_input(input)?;
    let mut parser = XmlParser::with_bounds(input, bounds.clone());
    let root = parser.parse_document()?;
    if root.name != "document" {
        return Err(LmlError::transfer(format!(
            "invalid XML transfer: expected document root, found {}",
            root.name
        )));
    }
    let document = document_from_element(&root);
    bounds.validate_document(&document)?;
    Ok(document)
}

struct XmlParser<'a> {
    src: &'a str,
    pos: usize,
    bounds: LmlSecurityBounds,
    depth: usize,
    nodes: usize,
}

impl<'a> XmlParser<'a> {
    fn with_bounds(src: &'a str, bounds: LmlSecurityBounds) -> Self {
        Self {
            src,
            pos: 0,
            bounds,
            depth: 0,
            nodes: 0,
        }
    }

    fn rest(&self) -> &'a str {
        &self.src[self.pos..]
    }

    fn bump_char(&mut self) -> Option<char> {
        let ch = self.rest().chars().next()?;
        self.pos += ch.len_utf8();
        Some(ch)
    }

    fn skip_whitespace(&mut self) {
        while self.rest().chars().next().is_some_and(char::is_whitespace) {
            self.bump_char();
        }
    }

    fn skip_misc(&mut self) -> LmlResult<()> {
        loop {
            self.skip_whitespace();
            if self.rest().starts_with("<?") {
                let end = self
                    .rest()
                    .find("?>")
                    .ok_or_else(|| LmlError::transfer("unterminated XML declaration"))?;
                self.pos += end + 2;
            } else if self.rest().starts_with("<!--") {
                let end = self
                    .rest()
                    .find("-->")
                    .ok_or_else(|| LmlError::transfer("unterminated XML comment"))?;
                self.pos += end + 3;
            } else if self.rest().starts_with("<!DOCTYPE") {
                let end = self
                    .rest()
                    .find('>')
                    .ok_or_else(|| LmlError::transfer("unterminated XML doctype"))?;
                self.pos += end + 1;
            } else {
                return Ok(());
            }
        }
    }

    fn position_at(&self, start: usize, end: usize) -> SourcePosition {
        let mut start = start.min(self.src.len());
        while start > 0 && !self.src.is_char_boundary(start) {
            start -= 1;
        }
        let mut end = end.min(self.src.len());
        while end > 0 && !self.src.is_char_boundary(end) {
            end -= 1;
        }
        let line_column = |offset: usize| {
            let before = &self.src[..offset];
            (
                before.matches('\n').count() + 1,
                before.rsplit('\n').next().unwrap_or("").chars().count() + 1,
            )
        };
        let (line, column) = line_column(start);
        let (end_line, end_column) = line_column(end);
        SourcePosition {
            file: None,
            line: Some(line),
            column: Some(column),
            length: Some(end.saturating_sub(start)),
            offset: Some(start),
            end_offset: Some(end),
            end_line: Some(end_line),
            end_column: Some(end_column),
        }
    }

    fn parse_document(&mut self) -> LmlResult<XmlNode> {
        self.skip_misc()?;
        if !self.rest().starts_with('<') {
            return Err(LmlError::transfer("invalid XML transfer: no root element"));
        }
        let root = self.parse_element()?;
        self.skip_misc()?;
        if !self.rest().is_empty() {
            return Err(LmlError::transfer(
                "invalid XML transfer: trailing content after root element",
            ));
        }
        Ok(root)
    }

    fn parse_name(&mut self) -> LmlResult<String> {
        let start = self.pos;
        while let Some(ch) = self.rest().chars().next() {
            if ch.is_whitespace() || matches!(ch, '>' | '/' | '=' | '<' | '"' | '\'') {
                break;
            }
            self.pos += ch.len_utf8();
        }
        if self.pos == start {
            return Err(LmlError::transfer("invalid XML transfer: expected a name"));
        }
        Ok(self.src[start..self.pos].to_string())
    }

    fn parse_element(&mut self) -> LmlResult<XmlNode> {
        let next_depth = self.depth.saturating_add(1);
        self.bounds.check_tree_depth(next_depth)?;
        self.bounds.check_recursion_depth(next_depth)?;
        let next_nodes = self.nodes.saturating_add(1);
        self.bounds.check_node_count(next_nodes)?;
        self.depth = next_depth;
        self.nodes = next_nodes;
        let result = self.parse_element_inner();
        self.depth = self.depth.saturating_sub(1);
        result
    }

    fn parse_element_inner(&mut self) -> LmlResult<XmlNode> {
        let start = self.pos;
        if self.bump_char() != Some('<') {
            return Err(LmlError::transfer("invalid XML transfer: expected '<'"));
        }
        let raw_name = self.parse_name()?;
        let mut node = XmlNode::element(local_name(&raw_name));
        loop {
            self.skip_whitespace();
            if self.rest().starts_with("/>") {
                self.pos += 2;
                node.position = Some(self.position_at(start, self.pos));
                return Ok(node);
            }
            if self.rest().starts_with('>') {
                self.pos += 1;
                break;
            }
            let attr_name = self.parse_name()?;
            self.skip_whitespace();
            if self.bump_char() != Some('=') {
                return Err(LmlError::transfer(format!(
                    "invalid XML transfer: expected '=' after attribute {attr_name}"
                )));
            }
            self.skip_whitespace();
            let quote = self.bump_char().ok_or_else(|| {
                LmlError::transfer("invalid XML transfer: missing attribute value")
            })?;
            if quote != '"' && quote != '\'' {
                return Err(LmlError::transfer(
                    "invalid XML transfer: attribute value must be quoted",
                ));
            }
            let start = self.pos;
            while let Some(ch) = self.rest().chars().next() {
                if ch == quote {
                    break;
                }
                self.pos += ch.len_utf8();
            }
            let raw = &self.src[start..self.pos];
            if self.bump_char() != Some(quote) {
                return Err(LmlError::transfer(
                    "invalid XML transfer: unterminated attribute value",
                ));
            }
            if attr_name == "xmlns" || attr_name.starts_with("xmlns:") {
                continue;
            }
            self.bounds
                .check_collection_length(node.attrs.len().saturating_add(1))?;
            node.attrs
                .push((local_name(&attr_name), decode_entities(raw)?));
        }
        loop {
            if self.rest().is_empty() {
                return Err(LmlError::transfer(format!(
                    "invalid XML transfer: unclosed element {}",
                    node.name
                )));
            }
            if self.rest().starts_with("</") {
                self.pos += 2;
                let close = self.parse_name()?;
                self.skip_whitespace();
                if self.bump_char() != Some('>') {
                    return Err(LmlError::transfer(
                        "invalid XML transfer: expected '>' in closing tag",
                    ));
                }
                if local_name(&close) != node.name {
                    return Err(LmlError::transfer(format!(
                        "invalid XML transfer: mismatched closing tag {} for {}",
                        local_name(&close),
                        node.name
                    )));
                }
                break;
            }
            if self.rest().starts_with("<!--") {
                let end = self
                    .rest()
                    .find("-->")
                    .ok_or_else(|| LmlError::transfer("unterminated XML comment"))?;
                self.pos += end + 3;
                continue;
            }
            if self.rest().starts_with("<![CDATA[") {
                let end = self
                    .rest()
                    .find("]]>")
                    .ok_or_else(|| LmlError::transfer("unterminated CDATA section"))?;
                node.text.push_str(&self.rest()[9..end]);
                self.pos += end + 3;
                continue;
            }
            if self.rest().starts_with('<') {
                self.bounds
                    .check_collection_length(node.children.len().saturating_add(1))?;
                node.children.push(self.parse_element()?);
                continue;
            }
            let start = self.pos;
            while let Some(ch) = self.rest().chars().next() {
                if ch == '<' {
                    break;
                }
                self.pos += ch.len_utf8();
            }
            let raw = &self.src[start..self.pos];
            node.text.push_str(&decode_entities(raw)?);
        }
        if !node.children.is_empty() {
            // Indentation whitespace between child elements is formatting,
            // not element text.
            if node.text.trim().is_empty() {
                node.text.clear();
            }
        }
        node.position = Some(self.position_at(start, self.pos));
        Ok(node)
    }
}

fn local_name(name: &str) -> String {
    name.rsplit(':').next().unwrap_or(name).to_string()
}

fn decode_entities(text: &str) -> LmlResult<String> {
    if !text.contains('&') {
        return Ok(text.to_string());
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(index) = rest.find('&') {
        out.push_str(&rest[..index]);
        let tail = &rest[index..];
        let Some(end) = tail.find(';') else {
            out.push_str(tail);
            return Ok(out);
        };
        let entity = &tail[1..end];
        let decoded = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            other if other.starts_with("#x") || other.starts_with("#X") => {
                u32::from_str_radix(&other[2..], 16)
                    .ok()
                    .and_then(char::from_u32)
            }
            other if other.starts_with('#') => {
                other[1..].parse::<u32>().ok().and_then(char::from_u32)
            }
            _ => None,
        };
        match decoded {
            Some(ch) => {
                out.push(ch);
                rest = &tail[end + 1..];
            }
            None => {
                out.push('&');
                rest = &tail[1..];
            }
        }
    }
    out.push_str(rest);
    Ok(out)
}

fn opt_text(node: &XmlNode, name: &str) -> Option<String> {
    node.child(name).map(|child| child.text.clone())
}

fn list_text(node: &XmlNode, name: &str) -> Vec<String> {
    node.children_named(name)
        .into_iter()
        .map(|child| child.text.clone())
        .collect()
}

fn opt_bool(node: &XmlNode, name: &str) -> Option<bool> {
    node.child(name).map(|child| parse_bool(&child.text))
}

fn parse_bool(text: &str) -> bool {
    matches!(text.trim(), "true" | "1")
}

fn present_bool(node: &XmlNode, name: &str) -> bool {
    opt_bool(node, name).unwrap_or(false)
}

fn visibility_or_default(node: &XmlNode) -> String {
    opt_text(node, "visibility").unwrap_or_else(|| "public".into())
}

fn cardinality_from(node: &XmlNode, name: &str) -> Option<LmlCardinality> {
    node.child(name).map(|child| LmlCardinality {
        min: opt_text(child, "min"),
        max: opt_text(child, "max"),
    })
}

fn document_from_element(root: &XmlNode) -> LmlDocument {
    let model_versions = root
        .child("model_versions")
        .map(|container| {
            container
                .children_named("version")
                .into_iter()
                .map(|entry| {
                    (
                        entry.attr_value("name").unwrap_or("").to_string(),
                        entry.text.clone(),
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    LmlDocument {
        name: opt_text(root, "name"),
        lml_version: root.attr_value("lml_version").map(str::to_string),
        title: opt_text(root, "title"),
        caption: opt_text(root, "caption"),
        groups: root
            .children_named("group")
            .into_iter()
            .map(group_from)
            .collect(),
        fidelity: root.child("fidelity").map(fidelity_from),
        fontname: opt_text(root, "fontname"),
        comments: list_text(root, "comment"),
        classes: root
            .children_named("class")
            .into_iter()
            .map(class_from)
            .collect(),
        data_types: root
            .children_named("data_type")
            .into_iter()
            .map(data_type_from)
            .collect(),
        enums: root
            .children_named("enum")
            .into_iter()
            .map(enum_from)
            .collect(),
        packages: root
            .children_named("package")
            .into_iter()
            .map(package_from)
            .collect(),
        namespaces: root
            .children_named("namespace")
            .into_iter()
            .map(namespace_from)
            .collect(),
        model_versions,
        serialization_mappings: root
            .children_named("serialization_mapping")
            .into_iter()
            .map(serialization_mapping_from)
            .collect(),
        primitives: root
            .children_named("primitive")
            .into_iter()
            .map(primitive_from)
            .collect(),
        associations: root
            .children_named("association")
            .into_iter()
            .map(association_from)
            .collect(),
        diagrams: root
            .children_named("diagram")
            .into_iter()
            .map(diagram_from)
            .collect(),
        instance: root
            .child("instance")
            .map(|node| Box::new(instance_from(node))),
        requires: list_text(root, "require"),
        include_paths: list_text(root, "include"),
        instances: root.child("instances").map(instance_collection_from),
        grammars: root
            .children_named("grammar")
            .into_iter()
            .map(grammar_from)
            .collect(),
        view_imports: root
            .children_named("view_import")
            .into_iter()
            .map(|node| LmlViewImport {
                path: opt_text(node, "path"),
            })
            .collect(),
        show_filter: root.child("show_filter").map(view_filter_from),
        hide_filter: root.child("hide_filter").map(view_filter_from),
        position: root.position.clone(),
    }
}

fn group_from(node: &XmlNode) -> LmlGroup {
    LmlGroup {
        id: opt_text(node, "id"),
        values: list_text(node, "value"),
        groups: node
            .children_named("group")
            .into_iter()
            .map(group_from)
            .collect(),
    }
}

fn fidelity_from(node: &XmlNode) -> LmlFidelity {
    LmlFidelity {
        hide_members: opt_bool(node, "hideMembers"),
        hide_other_classes: opt_bool(node, "hideOtherClasses"),
    }
}

fn namespace_from(node: &XmlNode) -> LmlNamespace {
    LmlNamespace {
        name: opt_text(node, "name"),
        uri: opt_text(node, "uri"),
        prefix: opt_text(node, "prefix"),
        position: node.position.clone(),
    }
}

fn class_from(node: &XmlNode) -> LmlUmlClass {
    LmlUmlClass {
        name: opt_text(node, "name"),
        definition: opt_text(node, "definition"),
        stereotype: list_text(node, "stereotype"),
        visibility: visibility_or_default(node),
        comments: list_text(node, "comment"),
        is_abstract: present_bool(node, "is_abstract"),
        nested_classifier: list_text(node, "nested_classifier"),
        r#type: opt_text(node, "type"),
        attributes: node
            .children_named("attribute")
            .into_iter()
            .map(attribute_from)
            .collect(),
        modifier: opt_text(node, "modifier"),
        constraints: node
            .children_named("constraint")
            .into_iter()
            .map(constraint_from)
            .collect(),
        operations: node
            .children_named("operation")
            .into_iter()
            .map(operation_from)
            .collect(),
        data_types: node
            .children_named("data_type")
            .into_iter()
            .map(data_type_from)
            .collect(),
        associations: node
            .children_named("association")
            .into_iter()
            .map(association_from)
            .collect(),
        wire_mappings: node
            .children_named("wire_mapping")
            .into_iter()
            .map(mapping_from)
            .collect(),
        string_formats: node
            .children_named("string_format")
            .into_iter()
            .map(string_format_from)
            .collect(),
        derived_fields: node
            .children_named("derived_field")
            .into_iter()
            .map(derived_field_from)
            .collect(),
        serialization_mappings: node
            .children_named("serialization_mapping")
            .into_iter()
            .map(serialization_mapping_from)
            .collect(),
        xml_namespace: node.child("xml_namespace").map(namespace_from),
        parent_class: opt_text(node, "parent_class"),
        position: node.position.clone(),
    }
}

fn attribute_from(node: &XmlNode) -> LmlAttribute {
    LmlAttribute {
        name: opt_text(node, "name"),
        visibility: visibility_or_default(node),
        r#type: opt_text(node, "type"),
        id: opt_text(node, "id"),
        contain: opt_text(node, "contain"),
        static_: opt_text(node, "static"),
        cardinality: cardinality_from(node, "cardinality"),
        literal: present_bool(node, "literal"),
        is_derived: present_bool(node, "is_derived"),
        is_static: present_bool(node, "is_static"),
        is_read_only: present_bool(node, "is_read_only"),
        stereotype: list_text(node, "stereotype"),
        definition: opt_text(node, "definition"),
        association: opt_text(node, "association"),
        default: opt_text(node, "default"),
        value_set: list_text(node, "allowed_value"),
        pattern: opt_text(node, "pattern"),
        xml_role: opt_text(node, "xml_role"),
        properties: node
            .children_named("property")
            .into_iter()
            .map(attribute_from)
            .collect(),
        value: opt_text(node, "literal_value").map(|text| {
            serde_json::from_str::<serde_json::Value>(&text)
                .map(LmlLiteral)
                .unwrap_or_else(|_| LmlLiteral::string(text))
        }),
        attributes: node
            .children_named("attribute")
            .into_iter()
            .map(attribute_from)
            .collect(),
        extended: opt_bool(node, "extended"),
        instances: node
            .children_named("instance")
            .into_iter()
            .map(instance_from)
            .collect(),
        position: node.position.clone(),
        value_position: None,
        statement_position: None,
    }
}

fn instance_from(node: &XmlNode) -> LmlInstance {
    LmlInstance {
        name: opt_text(node, "name"),
        r#type: opt_text(node, "type"),
        isa: opt_text(node, "isa"),
        attributes: node
            .children_named("attribute")
            .into_iter()
            .map(attribute_from)
            .collect(),
        instance: node
            .child("instance")
            .map(|child| Box::new(instance_from(child))),
        template: node
            .children_named("template")
            .into_iter()
            .map(attribute_from)
            .collect(),
        parent: opt_text(node, "parent"),
        position: node.position.clone(),
    }
}

fn enum_from(node: &XmlNode) -> LmlEnum {
    LmlEnum {
        name: opt_text(node, "name"),
        definition: opt_text(node, "definition"),
        keyword: opt_text(node, "keyword").unwrap_or_else(|| "enumeration".into()),
        stereotype: list_text(node, "stereotype"),
        visibility: visibility_or_default(node),
        is_abstract: present_bool(node, "is_abstract"),
        attributes: node
            .children_named("attribute")
            .into_iter()
            .map(attribute_from)
            .collect(),
        modifier: opt_text(node, "modifier"),
        member_fields: node
            .children_named("member_field")
            .into_iter()
            .map(member_field_from)
            .collect(),
        from_table_name: opt_text(node, "from_table_name"),
        from_table_artifact: opt_text(node, "from_table_artifact"),
        operations: node
            .children_named("operation")
            .into_iter()
            .map(operation_from)
            .collect(),
        values: node
            .children_named("value")
            .into_iter()
            .map(value_from)
            .collect(),
        position: node.position.clone(),
    }
}

fn member_field_from(node: &XmlNode) -> LmlMemberField {
    LmlMemberField {
        name: opt_text(node, "name"),
        r#type: opt_text(node, "type"),
        position: node.position.clone(),
    }
}

fn value_from(node: &XmlNode) -> LmlValue {
    LmlValue {
        name: opt_text(node, "name"),
        id: opt_text(node, "id"),
        r#type: opt_text(node, "type"),
        definition: opt_text(node, "definition"),
        position: node.position.clone(),
    }
}

fn data_type_from(node: &XmlNode) -> LmlDataType {
    LmlDataType {
        name: opt_text(node, "name"),
        wire_mappings: node
            .children_named("wire_mapping")
            .into_iter()
            .map(mapping_from)
            .collect(),
        derived_fields: node
            .children_named("derived_field")
            .into_iter()
            .map(derived_field_from)
            .collect(),
        serialization_mappings: node
            .children_named("serialization_mapping")
            .into_iter()
            .map(serialization_mapping_from)
            .collect(),
        definition: opt_text(node, "definition"),
        keyword: opt_text(node, "keyword").unwrap_or_else(|| "dataType".into()),
        stereotype: list_text(node, "stereotype"),
        visibility: visibility_or_default(node),
        is_abstract: present_bool(node, "is_abstract"),
        nested_classifier: list_text(node, "nested_classifier"),
        r#type: opt_text(node, "type"),
        attributes: node
            .children_named("attribute")
            .into_iter()
            .map(attribute_from)
            .collect(),
        modifier: opt_text(node, "modifier"),
        constraints: node
            .children_named("constraint")
            .into_iter()
            .map(constraint_from)
            .collect(),
        operations: node
            .children_named("operation")
            .into_iter()
            .map(operation_from)
            .collect(),
        data_types: node
            .children_named("data_type")
            .into_iter()
            .map(data_type_from)
            .collect(),
        associations: node
            .children_named("association")
            .into_iter()
            .map(association_from)
            .collect(),
        position: node.position.clone(),
    }
}

fn primitive_from(node: &XmlNode) -> LmlPrimitiveType {
    LmlPrimitiveType {
        name: opt_text(node, "name"),
        keyword: opt_text(node, "keyword").unwrap_or_else(|| "primitive".into()),
        definition: opt_text(node, "definition"),
        stereotype: list_text(node, "stereotype"),
        visibility: visibility_or_default(node),
        is_abstract: present_bool(node, "is_abstract"),
        attributes: node
            .children_named("attribute")
            .into_iter()
            .map(attribute_from)
            .collect(),
        operations: node
            .children_named("operation")
            .into_iter()
            .map(operation_from)
            .collect(),
        associations: node
            .children_named("association")
            .into_iter()
            .map(association_from)
            .collect(),
        position: node.position.clone(),
    }
}

fn package_from(node: &XmlNode) -> LmlPackage {
    LmlPackage {
        name: opt_text(node, "name"),
        definition: opt_text(node, "definition"),
        keyword: opt_text(node, "keyword"),
        stereotype: list_text(node, "stereotype"),
        visibility: visibility_or_default(node),
        contents: list_text(node, "contents"),
        classes: node
            .children_named("class")
            .into_iter()
            .map(class_from)
            .collect(),
        enums: node
            .children_named("enum")
            .into_iter()
            .map(enum_from)
            .collect(),
        data_types: node
            .children_named("data_type")
            .into_iter()
            .map(data_type_from)
            .collect(),
        packages: node
            .children_named("package")
            .into_iter()
            .map(package_from)
            .collect(),
        diagrams: node
            .children_named("diagram")
            .into_iter()
            .map(diagram_from)
            .collect(),
        default_string_formats: node
            .children_named("default_string_format")
            .into_iter()
            .map(string_format_from)
            .collect(),
        position: node.position.clone(),
    }
}

fn constraint_from(node: &XmlNode) -> LmlConstraint {
    LmlConstraint {
        name: opt_text(node, "name"),
        definition: opt_text(node, "definition"),
        keyword: opt_text(node, "keyword"),
        stereotype: list_text(node, "stereotype"),
        visibility: visibility_or_default(node),
        body: opt_text(node, "body"),
        r#type: opt_text(node, "type"),
        weight: opt_text(node, "weight"),
        status: opt_text(node, "status"),
        position: node.position.clone(),
    }
}

fn operation_from(node: &XmlNode) -> LmlOperation {
    LmlOperation {
        name: opt_text(node, "name"),
        definition: opt_text(node, "definition"),
        keyword: opt_text(node, "keyword"),
        stereotype: list_text(node, "stereotype"),
        visibility: visibility_or_default(node),
        id: opt_text(node, "id"),
        return_type: opt_text(node, "return_type"),
        return_cardinality: cardinality_from(node, "return_cardinality"),
        parameter_type: opt_text(node, "parameter_type"),
        is_static: present_bool(node, "is_static"),
        is_abstract: present_bool(node, "is_abstract"),
        owned_parameter: node
            .children_named("parameter")
            .into_iter()
            .map(parameter_from)
            .collect(),
        position: node.position.clone(),
    }
}

fn parameter_from(node: &XmlNode) -> LmlOperationParameter {
    LmlOperationParameter {
        name: opt_text(node, "name"),
        r#type: opt_text(node, "type"),
        direction: opt_text(node, "direction").unwrap_or_else(|| "in".into()),
        default: opt_text(node, "default"),
    }
}

fn association_from(node: &XmlNode) -> LmlAssociation {
    LmlAssociation {
        name: opt_text(node, "name"),
        definition: opt_text(node, "definition"),
        keyword: opt_text(node, "keyword"),
        stereotype: list_text(node, "stereotype"),
        visibility: visibility_or_default(node),
        owner_end: opt_text(node, "owner_end"),
        owner_end_attribute_name: opt_text(node, "owner_end_attribute_name"),
        owner_end_cardinality: cardinality_from(node, "owner_end_cardinality"),
        owner_end_type: opt_text(node, "owner_end_type"),
        member_end: opt_text(node, "member_end"),
        member_end_attribute_name: opt_text(node, "member_end_attribute_name"),
        member_end_cardinality: cardinality_from(node, "member_end_cardinality"),
        member_end_type: opt_text(node, "member_end_type"),
        static_: opt_text(node, "static"),
        action: node.child("action").map(|child| LmlAction {
            verb: opt_text(child, "verb"),
            direction: opt_text(child, "direction"),
        }),
        position: node.position.clone(),
    }
}

fn diagram_from(node: &XmlNode) -> LmlDiagram {
    LmlDiagram {
        name: opt_text(node, "name"),
        definition: opt_text(node, "definition"),
        keyword: opt_text(node, "keyword"),
        stereotype: list_text(node, "stereotype"),
        visibility: visibility_or_default(node),
        package_id: opt_text(node, "package_id"),
        package_name: opt_text(node, "package_name"),
        diagram_type: opt_text(node, "diagram_type"),
        position: node.position.clone(),
    }
}

fn mapping_from(node: &XmlNode) -> LmlMapping {
    LmlMapping {
        format: opt_text(node, "format"),
        wire: opt_text(node, "wire"),
        to: opt_text(node, "to"),
    }
}

fn serialization_mapping_from(node: &XmlNode) -> LmlSerializationMapping {
    LmlSerializationMapping {
        format: opt_text(node, "format"),
        target: opt_text(node, "target"),
        element_name: opt_text(node, "element_name"),
        namespace_ref: opt_text(node, "namespace_ref"),
        mixed_content: present_bool(node, "mixed_content"),
        rules: node
            .children_named("rule")
            .into_iter()
            .map(|rule| LmlMappingRule {
                kind: opt_text(rule, "kind"),
                wire: opt_text(rule, "wire"),
                field: opt_text(rule, "field"),
                mode: opt_text(rule, "mode"),
                value_map: value_map_from(rule),
                discriminator: opt_text(rule, "discriminator"),
                polymorphic_map: polymorphic_map_from(rule),
            })
            .collect(),
        position: node.position.clone(),
    }
}

fn polymorphic_map_from(node: &XmlNode) -> std::collections::BTreeMap<String, String> {
    let mut out = std::collections::BTreeMap::new();
    if let Some(map) = node.child("polymorphic_map") {
        for entry in map.children_named("entry") {
            if let (Some(class), Some(wire)) = (entry.attr_value("class"), entry.attr_value("wire"))
            {
                out.insert(class.to_string(), wire.to_string());
            }
        }
    }
    out
}

fn string_format_from(node: &XmlNode) -> LmlStringFormat {
    LmlStringFormat {
        format: opt_text(node, "format"),
        artifact: opt_text(node, "artifact"),
        root: opt_text(node, "root"),
    }
}

fn derived_field_from(node: &XmlNode) -> LmlDerivedField {
    LmlDerivedField {
        name: opt_text(node, "name"),
        r#type: opt_text(node, "type"),
    }
}

fn instance_collection_from(node: &XmlNode) -> LmlInstanceCollection {
    LmlInstanceCollection {
        name: opt_text(node, "name"),
        instances: node
            .children_named("instance")
            .into_iter()
            .map(instance_from)
            .collect(),
        imports: node
            .children_named("import")
            .into_iter()
            .map(import_from)
            .collect(),
        exports: node
            .children_named("export")
            .into_iter()
            .map(export_from)
            .collect(),
        collections: node
            .children_named("collection")
            .into_iter()
            .map(|collection| LmlCollection {
                name: opt_text(collection, "name"),
                includes: list_text(collection, "include"),
                validations: list_text(collection, "validation"),
            })
            .collect(),
        position: node.position.clone(),
    }
}

fn import_from(node: &XmlNode) -> LmlInstancesImport {
    LmlInstancesImport {
        format_type: opt_text(node, "format_type"),
        file: opt_text(node, "file"),
        attributes: node
            .children_named("attribute")
            .into_iter()
            .map(attribute_from)
            .collect(),
    }
}

fn export_from(node: &XmlNode) -> LmlInstancesExport {
    LmlInstancesExport {
        format_type: opt_text(node, "format_type"),
        attributes: node
            .children_named("attribute")
            .into_iter()
            .map(attribute_from)
            .collect(),
    }
}

fn grammar_from(node: &XmlNode) -> LmlGrammarDeclaration {
    let mut bounds = LmlSecurityBounds::default();
    if let Some(container) = node.child("bounds") {
        for kind in BoundKind::ALL {
            if let Some(child) = container.child(kind.key()) {
                if let Ok(value) = child.text.trim().parse::<usize>() {
                    bounds.set(kind, value);
                }
            }
        }
    }
    for kind in BoundKind::ALL {
        if let Some(child) = node.child(kind.key()) {
            if let Ok(value) = child.text.trim().parse::<usize>() {
                bounds.set(kind, value);
            }
        }
    }
    LmlGrammarDeclaration {
        name: opt_text(node, "name"),
        source: opt_text(node, "source"),
        root: opt_text(node, "root"),
        rule: list_text(node, "rule"),
        put: list_text(node, "put"),
        bounds,
        position: node.position.clone(),
    }
}

fn view_filter_from(node: &XmlNode) -> LmlViewFilter {
    LmlViewFilter {
        entity_names: list_text(node, "entity_name"),
    }
}

// Keep the preferred prefix constant referenced to document the contract.
const _: &str = TRANSFER_XML_PREFIX;
