//! Safe XML engine helpers over the leptris-rs crate.
//!
//! The XML plan lane and the XML stream lane share one engine serializer:
//! emission walks the neutral tree into the engine's streaming [`XmlWriter`]
//! (`leptris-rs` 1.10.41, engine v1.10.38+), which performs escaping,
//! namespace serialization, indentation and declaration rules and streams the
//! resulting bytes without an intermediate DOM or `String`. The same writer
//! backs the batch XML lane and the standalone record documents of the XML
//! stream writer.
//!
//! The incremental chunk-feed SAX parsing lives in `stream::xml` over the safe
//! [`leptris::sax::SaxParser`] API; no libleptris symbols are declared directly
//! in this crate.

use crate::executor::xml::{XmlDocument, XmlElement, XmlNode};
use crate::executor::ExecutionError;
use leptris::{SerializeOptions, XmlWriter, XmlWriterOptions};

/// Engine serializer options for a neutral XML document.
///
/// The defaults reproduce the batch plan lane's compact bytes (no XML
/// declaration, short empty elements, no indentation), which keeps streaming
/// record emission byte-identical to batch emission.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct EngineSerializeOptions {
    /// `0` = compact, `> 0` = pretty-print with N spaces per level.
    pub indent: i32,
    /// Include the `<?xml ...?>` declaration.
    pub xml_declaration: bool,
    /// Declaration encoding; `None` keeps the engine default (`UTF-8`).
    pub encoding: Option<String>,
    /// Per-level indent unit replacing `indent` spaces (requires `indent > 0`).
    pub indent_unit: Option<String>,
    /// Emit `<a></a>` instead of `<a/>` for empty elements.
    pub expand_empty: bool,
}

impl EngineSerializeOptions {
    pub(crate) fn to_writer_options(&self) -> XmlWriterOptions {
        XmlWriterOptions {
            options: SerializeOptions {
                indent: self.indent,
                xml_declaration: self.xml_declaration,
                expand_empty: self.expand_empty,
                ..SerializeOptions::default()
            },
            encoding: Some(self.encoding.clone().unwrap_or_else(|| "UTF-8".to_owned())),
            indent_unit: self.indent_unit.clone(),
            ..XmlWriterOptions::default()
        }
    }
}

fn writer_error(error: leptris::Error) -> ExecutionError {
    ExecutionError::InvalidInput {
        detail: format!("xml serialization failed: {error}"),
    }
}

/// Whether the DOM serializer would treat this element as mixed content.
///
/// The pretty printer keeps mixed elements on one line; the streaming writer
/// needs the same decision up front for mixed content that does not begin
/// with text. Any non-whitespace text or CDATA child marks the element mixed.
fn has_mixed_content(element: &XmlElement) -> bool {
    element.content.iter().any(|node| match node {
        XmlNode::Text(text) => !text.trim().is_empty(),
        XmlNode::CData(_) => true,
        _ => false,
    })
}

/// Stream one neutral element subtree into `writer` through the engine's
/// event-based [`XmlWriter`].
pub(crate) fn write_element<W: std::io::Write>(
    writer: &mut XmlWriter<W>,
    element: &XmlElement,
) -> Result<(), ExecutionError> {
    let mixed = u32::from(has_mixed_content(element));
    writer
        .start_element_flags(element.name.prefix.as_deref(), &element.name.local, mixed)
        .map_err(writer_error)?;
    for declaration in &element.namespaces {
        writer
            .ns_decl(declaration.prefix.as_deref(), &declaration.uri)
            .map_err(writer_error)?;
    }
    for attribute in &element.attributes {
        writer
            .attribute(&attribute.name.wire_name(), &attribute.value)
            .map_err(writer_error)?;
    }
    for node in &element.content {
        match node {
            XmlNode::Element(child) => write_element(writer, child)?,
            XmlNode::Text(text) => writer.text(text).map_err(writer_error)?,
            XmlNode::CData(text) => writer.cdata(text).map_err(writer_error)?,
            XmlNode::Comment(text) => writer.comment(text).map_err(writer_error)?,
            XmlNode::ProcessingInstruction { target, data } => {
                writer
                    .pi(target, (!data.is_empty()).then_some(data.as_str()))
                    .map_err(writer_error)?;
            }
        }
    }
    writer.end_element().map_err(writer_error)
}

/// Serialize a neutral XML document through the engine's streaming writer with
/// explicit document options.
pub(crate) fn serialize_document_with(
    document: &XmlDocument,
    options: &EngineSerializeOptions,
) -> Result<Vec<u8>, ExecutionError> {
    let writer_options = options.to_writer_options();
    let mut writer = XmlWriter::with_buffer(&writer_options).map_err(writer_error)?;
    writer.start_document().map_err(writer_error)?;
    write_element(&mut writer, &document.root)?;
    writer.into_bytes().map_err(writer_error)
}

/// Serialize a neutral XML document with the batch lane's compact defaults.
#[allow(dead_code)]
pub(crate) fn serialize_document(document: &XmlDocument) -> Result<Vec<u8>, ExecutionError> {
    serialize_document_with(document, &EngineSerializeOptions::default())
}
