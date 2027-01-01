//! ABI-pinned libleptris entry points the Rust binding does not wrap yet.
//!
//! The XML plan lane and the XML stream lane share one engine serializer:
//! emission builds the neutral tree into the engine's document model and lets
//! the engine serializer produce the bytes, so streaming record output is
//! byte-identical to the batch lane. The XML stream reader drives the engine's
//! chunk-feed SAX parser (`leptris_sax_parser_create` / `_feed` / `_free`),
//! which `leptris-rs` does not expose as of 1.10.22 (the same situation as
//! the yeptris stream iterator called from `stream::yamls`). The declarations
//! mirror the public engine headers `include/leptris/types.h` and
//! `include/leptris/sax/sax.h`; no XML syntax is parsed or emitted here.
//!
//! The engine library is linked through the vendored libleptris inside the
//! `moxml` dependency on native targets, and directly by the `leptris` feature
//! when enabled.
//!
//! # Temporary shim
//!
//! The `leptris_sax_parser_*` declarations are a temporary shim: as of
//! `leptris-rs` 1.10.22 the crate exposes only the one-shot `sax::parse`
//! entry point. The safe incremental chunk-feed SAX API is requested in
//! leptris/leptris-rs#218; once that lands and is released, this shim should
//! be removed in favor of the `leptris` crate API (the serializer FFI remains
//! until the streaming writer in moxml-rs#129 / leptris-rs#215).

#![allow(dead_code)]

use crate::executor::xml::{XmlDocument, XmlElement, XmlNode};
use crate::executor::ExecutionError;
use std::ffi::CString;
use std::os::raw::{c_char, c_int, c_void};

// ---- Engine builder and serializer FFI ---------------------------------

#[repr(C)]
struct RawDocument {
    _private: [u8; 0],
}
#[repr(C)]
struct RawElement {
    _private: [u8; 0],
}
#[repr(C)]
struct RawNode {
    _private: [u8; 0],
}

#[repr(C)]
struct SerializeOptions {
    indent: c_int,
    xml_declaration: c_int,
    encoding: *const c_char,
}

#[repr(C)]
struct SerializeExtOptions {
    indent_text: c_int,
    indent_unit: *const c_char,
    expand_empty: c_int,
    html_method: c_int,
    indent_html: c_int,
}

extern "C" {
    fn leptris_document_create() -> *mut RawDocument;
    fn leptris_document_free(doc: *mut RawDocument);
    fn leptris_document_set_root(doc: *mut RawDocument, elem: *mut RawElement) -> c_int;
    fn leptris_element_create(doc: *mut RawDocument, name: *const c_char) -> *mut RawElement;
    fn leptris_element_set_attribute(
        elem: *mut RawElement,
        name: *const c_char,
        value: *const c_char,
    ) -> c_int;
    fn leptris_element_add_namespace_definition(
        elem: *mut RawElement,
        prefix: *const c_char,
        href: *const c_char,
    ) -> c_int;
    fn leptris_element_add_child_addr_installed(
        parent_addr: usize,
        child_addr: usize,
        installed_addr: *mut usize,
    ) -> c_int;
    fn leptris_text_node_create(doc: *mut RawDocument, content: *const c_char) -> *mut RawNode;
    fn leptris_cdata_node_create(doc: *mut RawDocument, content: *const c_char) -> *mut RawNode;
    fn leptris_comment_node_create(doc: *mut RawDocument, content: *const c_char) -> *mut RawNode;
    fn leptris_pi_node_create(
        doc: *mut RawDocument,
        target: *const c_char,
        data: *const c_char,
    ) -> *mut RawNode;
    fn leptris_document_serialize_ext_sized(
        doc: *mut RawDocument,
        options: *const SerializeOptions,
        ext: *const SerializeExtOptions,
        ext_size: usize,
    ) -> *mut c_char;
    fn leptris_free_string(text: *mut c_char);
}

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

fn cstring(text: &str) -> Result<CString, ExecutionError> {
    CString::new(text).map_err(|_| ExecutionError::InvalidInput {
        detail: "xml text contains a NUL byte".into(),
    })
}

struct DocumentGuard(*mut RawDocument);
impl Drop for DocumentGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { leptris_document_free(self.0) };
        }
    }
}

fn append_child(parent: *mut RawElement, child: *mut c_void) -> Result<(), ExecutionError> {
    let status = unsafe {
        leptris_element_add_child_addr_installed(
            parent as usize,
            child as usize,
            std::ptr::null_mut(),
        )
    };
    if status == 0 {
        Ok(())
    } else {
        Err(ExecutionError::InvalidInput {
            detail: format!("leptris append child failed (status {status})"),
        })
    }
}

fn build_element(
    doc: *mut RawDocument,
    element: &XmlElement,
) -> Result<*mut RawElement, ExecutionError> {
    let wire_name = cstring(&element.name.wire_name())?;
    let built = unsafe { leptris_element_create(doc, wire_name.as_ptr()) };
    if built.is_null() {
        return Err(ExecutionError::InvalidInput {
            detail: "leptris could not create an element".into(),
        });
    }
    for decl in &element.namespaces {
        let uri = cstring(&decl.uri)?;
        let prefix = decl.prefix.as_deref().map(cstring).transpose()?;
        let status = unsafe {
            leptris_element_add_namespace_definition(
                built,
                prefix.as_ref().map_or(std::ptr::null(), |p| p.as_ptr()),
                uri.as_ptr(),
            )
        };
        if status != 0 {
            return Err(ExecutionError::InvalidInput {
                detail: format!("leptris namespace declaration failed (status {status})"),
            });
        }
    }
    for attribute in &element.attributes {
        let name = cstring(&attribute.name.wire_name())?;
        let value = cstring(&attribute.value)?;
        let status = unsafe { leptris_element_set_attribute(built, name.as_ptr(), value.as_ptr()) };
        if status != 0 {
            return Err(ExecutionError::InvalidInput {
                detail: format!("leptris set_attribute failed (status {status})"),
            });
        }
    }
    for node in &element.content {
        match node {
            XmlNode::Element(child) => {
                let child = build_element(doc, child)?;
                append_child(built, child as *mut c_void)?;
            }
            XmlNode::Text(text) => {
                let content = cstring(text)?;
                let node = unsafe { leptris_text_node_create(doc, content.as_ptr()) };
                if node.is_null() {
                    return Err(ExecutionError::InvalidInput {
                        detail: "leptris could not create a text node".into(),
                    });
                }
                append_child(built, node as *mut c_void)?;
            }
            XmlNode::CData(text) => {
                let content = cstring(text)?;
                let node = unsafe { leptris_cdata_node_create(doc, content.as_ptr()) };
                if node.is_null() {
                    return Err(ExecutionError::InvalidInput {
                        detail: "leptris could not create a CDATA node".into(),
                    });
                }
                append_child(built, node as *mut c_void)?;
            }
            XmlNode::Comment(text) => {
                let content = cstring(text)?;
                let node = unsafe { leptris_comment_node_create(doc, content.as_ptr()) };
                if node.is_null() {
                    return Err(ExecutionError::InvalidInput {
                        detail: "leptris could not create a comment node".into(),
                    });
                }
                append_child(built, node as *mut c_void)?;
            }
            XmlNode::ProcessingInstruction { target, data } => {
                let target = cstring(target)?;
                let data = cstring(data)?;
                let node = unsafe { leptris_pi_node_create(doc, target.as_ptr(), data.as_ptr()) };
                if node.is_null() {
                    return Err(ExecutionError::InvalidInput {
                        detail: "leptris could not create a processing instruction".into(),
                    });
                }
                append_child(built, node as *mut c_void)?;
            }
        }
    }
    Ok(built)
}

/// Serialize a neutral XML document through the engine serializer with
/// explicit document options.
pub(crate) fn serialize_document_with(
    document: &XmlDocument,
    options: &EngineSerializeOptions,
) -> Result<Vec<u8>, ExecutionError> {
    let doc = unsafe { leptris_document_create() };
    if doc.is_null() {
        return Err(ExecutionError::InvalidInput {
            detail: "leptris could not create a document".into(),
        });
    }
    let guard = DocumentGuard(doc);
    let root = build_element(doc, &document.root)?;
    let status = unsafe { leptris_document_set_root(doc, root) };
    if status != 0 {
        return Err(ExecutionError::InvalidInput {
            detail: format!("leptris set_root failed (status {status})"),
        });
    }
    let encoding = match options.encoding.as_deref() {
        Some(text) => Some(cstring(text)?),
        None => None,
    };
    let encoding_ptr = match &encoding {
        Some(text) => text.as_ptr(),
        None => c"UTF-8".as_ptr(),
    };
    let indent_unit = options.indent_unit.as_deref().map(cstring).transpose()?;
    let raw_options = SerializeOptions {
        indent: options.indent,
        xml_declaration: c_int::from(options.xml_declaration),
        encoding: encoding_ptr,
    };
    let ext = SerializeExtOptions {
        indent_text: 0,
        indent_unit: indent_unit
            .as_ref()
            .map_or(std::ptr::null(), |unit| unit.as_ptr()),
        expand_empty: c_int::from(options.expand_empty),
        html_method: 0,
        indent_html: 0,
    };
    let raw = unsafe {
        leptris_document_serialize_ext_sized(
            guard.0,
            &raw_options,
            &ext,
            std::mem::size_of::<SerializeExtOptions>(),
        )
    };
    if raw.is_null() {
        return Err(ExecutionError::InvalidInput {
            detail: "leptris could not serialize the document".into(),
        });
    }
    let text = unsafe {
        let text = std::ffi::CStr::from_ptr(raw).to_string_lossy().into_owned();
        leptris_free_string(raw);
        text
    };
    Ok(text.into_bytes())
}

/// Serialize a neutral XML document with the batch lane's compact defaults.
pub(crate) fn serialize_document(document: &XmlDocument) -> Result<Vec<u8>, ExecutionError> {
    serialize_document_with(document, &EngineSerializeOptions::default())
}

// ---- Chunk-feed SAX parser FFI -----------------------------------------

#[repr(C)]
pub(crate) struct RawSaxParser {
    _private: [u8; 0],
}

/// Field order must match `struct LeptrisSAXHandler` in
/// `include/leptris/sax/sax.h` exactly.
#[repr(C)]
pub(crate) struct LeptrisSaxHandler {
    pub start_document: Option<unsafe extern "C" fn(user_data: *mut c_void)>,
    pub end_document: Option<unsafe extern "C" fn(user_data: *mut c_void)>,
    pub start_element: Option<
        unsafe extern "C" fn(
            user_data: *mut c_void,
            name: *const c_char,
            attrs: *const *const c_char,
        ),
    >,
    pub end_element: Option<unsafe extern "C" fn(user_data: *mut c_void, name: *const c_char)>,
    pub characters:
        Option<unsafe extern "C" fn(user_data: *mut c_void, text: *const c_char, len: usize)>,
    pub comment: Option<unsafe extern "C" fn(user_data: *mut c_void, comment: *const c_char)>,
    pub cdata: Option<unsafe extern "C" fn(user_data: *mut c_void, cdata: *const c_char)>,
    pub processing_instruction: Option<
        unsafe extern "C" fn(user_data: *mut c_void, target: *const c_char, data: *const c_char),
    >,
    pub start_prefix_mapping: Option<
        unsafe extern "C" fn(user_data: *mut c_void, prefix: *const c_char, uri: *const c_char),
    >,
    pub end_prefix_mapping:
        Option<unsafe extern "C" fn(user_data: *mut c_void, prefix: *const c_char)>,
    pub error: Option<
        unsafe extern "C" fn(
            user_data: *mut c_void,
            message: *const c_char,
            line: c_int,
            column: c_int,
        ),
    >,
}

impl LeptrisSaxHandler {
    pub(crate) fn empty() -> Self {
        Self {
            start_document: None,
            end_document: None,
            start_element: None,
            end_element: None,
            characters: None,
            comment: None,
            cdata: None,
            processing_instruction: None,
            start_prefix_mapping: None,
            end_prefix_mapping: None,
            error: None,
        }
    }
}

// Temporary shim (leptris/leptris-rs#218): use the safe leptris-rs
// incremental SAX API once it is released.
extern "C" {
    pub(crate) fn leptris_sax_parser_create(
        handler: *mut LeptrisSaxHandler,
        user_data: *mut c_void,
    ) -> *mut RawSaxParser;
    pub(crate) fn leptris_sax_parser_feed(
        parser: *mut RawSaxParser,
        xml: *const c_char,
        len: usize,
        is_final: c_int,
    ) -> c_int;
    pub(crate) fn leptris_sax_parser_free(parser: *mut RawSaxParser);
}
