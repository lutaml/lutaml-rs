//! Parsed document bodies produced by the registry's built-in parsers.

use super::declaration::{Detection, FormatKind};
use crate::value::Value;
use crate::xml::tree::XmlElement;

/// The parsed representation of a selected document. Non-XML formats return
/// the crate's ordered neutral [`Value`]; XML returns the namespace-aware
/// [`XmlElement`] tree from the existing XML parser.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ParsedBody {
    Xml(XmlElement),
    Value(Value),
}

impl ParsedBody {
    /// The XML tree, when the selected format is XML.
    pub fn as_xml(&self) -> Option<&XmlElement> {
        match self {
            Self::Xml(element) => Some(element),
            Self::Value(_) => None,
        }
    }

    /// The neutral value, when the selected format is not XML.
    pub fn as_value(&self) -> Option<&Value> {
        match self {
            Self::Value(value) => Some(value),
            Self::Xml(_) => None,
        }
    }

    /// Consume the body and return the XML tree, if any.
    pub fn into_xml(self) -> Option<XmlElement> {
        match self {
            Self::Xml(element) => Some(element),
            Self::Value(_) => None,
        }
    }

    /// Consume the body and return the neutral value, if any.
    pub fn into_value(self) -> Option<Value> {
        match self {
            Self::Value(value) => Some(value),
            Self::Xml(_) => None,
        }
    }
}

/// A detection decision together with the parsed document body.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedDocument {
    /// The detection result that selected the declaration.
    pub detection: Detection,
    /// The parsed body.
    pub body: ParsedBody,
}

impl ParsedDocument {
    /// The selected declaration identifier.
    pub fn declaration(&self) -> &str {
        &self.detection.declaration
    }

    /// The selected format kind.
    pub fn format(&self) -> FormatKind {
        self.detection.format
    }

    /// The bound model root, when detection selected one.
    pub fn model_root(&self) -> Option<&str> {
        self.detection.model_root.as_deref()
    }

    /// The XML tree, when the selected format is XML.
    pub fn as_xml(&self) -> Option<&XmlElement> {
        self.body.as_xml()
    }

    /// The neutral value, when the selected format is not XML.
    pub fn as_value(&self) -> Option<&Value> {
        self.body.as_value()
    }
}
