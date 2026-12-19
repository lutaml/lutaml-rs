//! Lossless LML transfer syntaxes: JSON, YAML, and XML.
//!
//! JSON and YAML share the same document-graph semantics. XML uses the
//! `https://www.lutaml.org/ns/lml` transfer namespace ([`TRANSFER_XML_NAMESPACE`])
//! and mirrors the `TransferXmlNamespace` bindings of the Ruby implementation,
//! including data-encoded `model_versions`, empty string/comment/list entries,
//! and typed `literal_value` encoding.

use super::bounds::LmlSecurityBounds;
use super::document::*;
use super::error::{LmlError, LmlErrorKind, LmlResult};
use super::xml_transfer;

/// The LML transfer XML namespace URI.
pub const TRANSFER_XML_NAMESPACE: &str = "https://www.lutaml.org/ns/lml";
/// The preferred prefix for the LML transfer XML namespace.
pub const TRANSFER_XML_PREFIX: &str = "lml";

pub fn to_json(document: &LmlDocument) -> LmlResult<String> {
    serde_json::to_string(document).map_err(|error| {
        LmlError::transfer(format!("cannot serialize LML document as JSON: {error}"))
    })
}

pub fn from_json(input: &str) -> LmlResult<LmlDocument> {
    from_json_with_bounds(input, &LmlSecurityBounds::default())
}

/// Parse a JSON transfer document with explicit grammar security bounds
/// enforced on the input bytes and parsed value tree before document
/// materialization.
pub fn from_json_with_bounds(input: &str, bounds: &LmlSecurityBounds) -> LmlResult<LmlDocument> {
    bounds.check_input(input)?;
    let value: serde_json::Value = serde_json::from_str(input)
        .map_err(|error| LmlError::transfer(format!("invalid JSON transfer: {error}")))?;
    bounds.check_json_tree(&value)?;
    bounds.check_json_walker(&value)?;
    serde_json::from_value(value)
        .map_err(|error| LmlError::transfer(format!("invalid JSON transfer: {error}")))
}

pub fn to_yaml(document: &LmlDocument) -> LmlResult<String> {
    serde_yaml::to_string(document).map_err(|error| {
        LmlError::transfer(format!("cannot serialize LML document as YAML: {error}"))
    })
}

pub fn from_yaml(input: &str) -> LmlResult<LmlDocument> {
    from_yaml_with_bounds(input, &LmlSecurityBounds::default())
}

/// Parse a YAML transfer document with explicit grammar security bounds
/// enforced while parsing events and on the parsed value tree before document
/// materialization.
pub fn from_yaml_with_bounds(input: &str, bounds: &LmlSecurityBounds) -> LmlResult<LmlDocument> {
    bounds.check_input(input)?;
    // Use the raw libyaml event adapter so duplicate keys, aliases, anchors,
    // and tags are refused and arbitrary-size numbers stay lexical.
    let node = match super::yaml::parse_bounded(input.as_bytes(), bounds) {
        Ok(node) => node,
        Err(super::yaml::YamlError::Bounds(bound)) => return Err(LmlError::from(bound)),
        Err(super::yaml::YamlError::Contract(error)) => {
            return Err(LmlError::transfer(format!(
                "invalid YAML transfer: {}",
                error.detail.as_deref().unwrap_or("parse error")
            )))
        }
    };
    let value = node_to_json(&node)?;
    bounds.check_json_tree(&value)?;
    bounds.check_json_walker(&value)?;
    serde_json::from_value(value)
        .map_err(|error| LmlError::transfer(format!("invalid YAML transfer: {error}")))
}

fn node_to_json(node: &super::tree::Node) -> LmlResult<serde_json::Value> {
    use super::tree::Node;
    use serde_json::Value;
    Ok(match node {
        Node::Null => Value::Null,
        Node::Bool(value) => Value::Bool(*value),
        Node::String(value) => Value::String(value.clone()),
        Node::Number(number) => {
            let text = number.to_string();
            serde_json::from_str::<Value>(&text).map_err(|error| LmlError {
                kind: LmlErrorKind::Transfer,
                message: format!("invalid numeric value in YAML transfer: {error}"),
                code: None,
                line: None,
                column: None,
                span: None,
            })?
        }
        Node::Array(items) => {
            let mut values = Vec::with_capacity(items.len());
            for item in items {
                values.push(node_to_json(item)?);
            }
            Value::Array(values)
        }
        Node::Object(entries) => {
            let mut map = serde_json::Map::new();
            for (key, value) in entries {
                map.insert(key.clone(), node_to_json(value)?);
            }
            Value::Object(map)
        }
    })
}

pub fn to_xml(document: &LmlDocument) -> LmlResult<String> {
    Ok(xml_transfer::to_xml(document, Some(TRANSFER_XML_PREFIX)))
}

/// Serialize with an explicit prefix control: `Some(prefix)` writes a named
/// namespace prefix, `None` writes the default namespace (`xmlns=...`).
pub fn to_xml_with_prefix(document: &LmlDocument, prefix: Option<&str>) -> LmlResult<String> {
    Ok(xml_transfer::to_xml(document, prefix))
}

pub fn from_xml(input: &str) -> LmlResult<LmlDocument> {
    xml_transfer::from_xml(input)
}

/// Parse an XML transfer document with explicit grammar security bounds.
pub fn from_xml_with_bounds(input: &str, bounds: &LmlSecurityBounds) -> LmlResult<LmlDocument> {
    xml_transfer::from_xml_with_bounds(input, bounds)
}
