//! The vFormat document graph: parsed objects grouped by property and
//! component name, with source-byte preservation until an edit occurs.

use super::codec;
use crate::vobject::{parser as vobject_parser, Entry, Property, VObjectError};
use std::fmt;

/// A vFormat codec failure. Tokenizer failures keep the vObject message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VFormatError {
    Syntax(String),
    LiteralLineBreak,
    /// A mapping/transform contract failure (for example a missing root).
    Protocol(String),
}

impl fmt::Display for VFormatError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Syntax(message) => f.write_str(message),
            Self::LiteralLineBreak => {
                f.write_str("Content lines cannot contain literal line breaks")
            }
            Self::Protocol(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for VFormatError {}

impl From<VObjectError> for VFormatError {
    fn from(error: VObjectError) -> Self {
        Self::Syntax(error.to_string())
    }
}

/// One converted property entry with RFC 6868 parameters decoded.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct VformatProperty {
    /// Uppercased property name, including an optional `GROUP.` prefix.
    pub name: String,
    /// Raw value text as captured after the first colon.
    pub value: String,
    /// Lowercased parameter names with decoded values, in first-seen order.
    pub params: Vec<(String, Vec<String>)>,
}

/// One converted vFormat object: a component or a standalone property.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VformatObject {
    Component {
        /// Uppercased component name.
        name: String,
        /// Property groups keyed by lowercased property name, in first-seen order.
        properties: Vec<(String, Vec<VformatProperty>)>,
        /// Nested component groups keyed by lowercased name, in first-seen order.
        components: Vec<(String, Vec<VformatObject>)>,
    },
    Property(VformatProperty),
}

fn convert_property(property: Property) -> VformatProperty {
    let name = match &property.group {
        Some(group) => format!("{group}.{}", property.name).to_uppercase(),
        None => property.name.to_uppercase(),
    };
    VformatProperty {
        name,
        value: property.value,
        params: property
            .params
            .into_iter()
            .map(|(name, values)| {
                (
                    name.to_lowercase(),
                    values
                        .into_iter()
                        .map(|value| codec::decode_parameter(&value))
                        .collect(),
                )
            })
            .collect(),
    }
}

fn convert_component(component: crate::vobject::Component) -> VformatObject {
    let mut properties: Vec<(String, Vec<VformatProperty>)> = Vec::new();
    let mut components: Vec<(String, Vec<VformatObject>)> = Vec::new();
    for entry in component.entries {
        match entry {
            Entry::Property(property) => {
                let converted = convert_property(property);
                let key = converted.name.to_lowercase();
                push_group(&mut properties, key, converted);
            }
            Entry::Component(child) => {
                let key = child.name.to_lowercase();
                let converted = convert_component(child);
                push_group(&mut components, key, converted);
            }
        }
    }
    VformatObject::Component {
        name: component.name,
        properties,
        components,
    }
}

fn push_group<T>(groups: &mut Vec<(String, Vec<T>)>, key: String, value: T) {
    if let Some((_, entries)) = groups.iter_mut().find(|(name, _)| *name == key) {
        entries.push(value);
    } else {
        groups.push((key, vec![value]));
    }
}

fn starts_with_marker(line: &str, marker: &str) -> bool {
    line.get(..marker.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(marker))
}

fn strip_marker<'a>(line: &'a str, marker: &str) -> Option<&'a str> {
    let rest = line.get(marker.len()..)?;
    if !line
        .get(..marker.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(marker))
    {
        return None;
    }
    (!rest.is_empty()
        && rest
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '-'))
    .then_some(rest)
}

/// Parses vFormat content lines into top-level objects. Standalone
/// properties outside a component are allowed (vCard/iCalendar property
/// mappings).
pub fn parse_objects(data: &str) -> Result<Vec<VformatObject>, VFormatError> {
    let mut document: Vec<VformatObject> = Vec::new();
    let mut stack: Vec<crate::vobject::Component> = Vec::new();
    for line in vobject_parser::content_lines(data) {
        if line.is_empty() {
            continue;
        }
        if let Some(rest) = strip_marker(&line, "BEGIN:") {
            stack.push(crate::vobject::Component {
                name: rest.to_uppercase(),
                entries: Vec::new(),
            });
        } else if let Some(rest) = strip_marker(&line, "END:") {
            let Some(open) = stack.pop() else {
                return Err(VObjectError::UnexpectedEnd(rest.to_owned()).into());
            };
            if !open.name.eq_ignore_ascii_case(rest) {
                return Err(VObjectError::UnexpectedEnd(rest.to_owned()).into());
            }
            if let Some(parent) = stack.last_mut() {
                parent.entries.push(Entry::Component(open));
            } else {
                document.push(convert_component(open));
            }
        } else if stack.is_empty()
            && !starts_with_marker(&line, "BEGIN:")
            && !starts_with_marker(&line, "END:")
        {
            document.push(VformatObject::Property(convert_property(
                vobject_parser::parse_property_line(&line)?,
            )));
        } else {
            let property = vobject_parser::parse_property_line(&line)?;
            let Some(parent) = stack.last_mut() else {
                return Err(VObjectError::PropertyOutsideComponent.into());
            };
            parent.entries.push(Entry::Property(property));
        }
    }
    if let Some(open) = stack.last() {
        return Err(VObjectError::MissingEnd(open.name.clone()).into());
    }
    Ok(document)
}

fn lines_for(object: &VformatObject, lines: &mut Vec<String>) {
    match object {
        VformatObject::Property(property) => lines.push(property_line_for(property)),
        VformatObject::Component {
            name,
            properties,
            components,
        } => {
            lines.push(format!("BEGIN:{name}"));
            for (_, entries) in properties {
                for property in entries {
                    lines.push(property_line_for(property));
                }
            }
            for (_, entries) in components {
                for child in entries {
                    lines_for(child, lines);
                }
            }
            lines.push(format!("END:{name}"));
        }
    }
}

fn property_line_for(property: &VformatProperty) -> String {
    let mut line = property.name.clone();
    for (name, values) in &property.params {
        let encoded = values
            .iter()
            .map(|value| codec::encode_parameter(value))
            .collect::<Vec<_>>()
            .join(",");
        line.push(';');
        line.push_str(&name.to_uppercase());
        line.push('=');
        line.push_str(&encoded);
    }
    line.push(':');
    line.push_str(&property.value);
    line
}

/// Serializes vFormat objects, folding each content line at 75 octets.
pub fn serialize_objects(objects: &[VformatObject]) -> Result<String, VFormatError> {
    let mut lines = Vec::new();
    for object in objects {
        lines_for(object, &mut lines);
    }
    let mut output = String::new();
    for line in lines {
        output.push_str(&codec::fold(&line)?);
        output.push_str("\r\n");
    }
    Ok(output)
}

/// A parsed vFormat document that keeps its source bytes until edited.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VFormatDocument {
    pub objects: Vec<VformatObject>,
    source: Option<String>,
    original_objects: Vec<VformatObject>,
}

impl VFormatDocument {
    /// Parses content lines, remembering the original source bytes.
    pub fn parse(data: &str) -> Result<Self, VFormatError> {
        let objects = parse_objects(data)?;
        Ok(Self {
            original_objects: objects.clone(),
            objects,
            source: Some(data.to_owned()),
        })
    }

    /// Builds a document from objects with no source bytes to preserve.
    pub fn new(objects: Vec<VformatObject>) -> Self {
        Self {
            original_objects: Vec::new(),
            objects,
            source: None,
        }
    }

    /// The original bytes while the document is unchanged, else the folded
    /// serialization.
    pub fn to_vformat(&self) -> Result<String, VFormatError> {
        if let Some(source) = &self.source {
            if self.objects == self.original_objects {
                return Ok(source.clone());
            }
        }
        serialize_objects(&self.objects)
    }
}
