//! XML plan lane through the leptris-rs engine.
//!
//! Parsing uses the engine's SAX pull events (which carry namespace
//! declarations and qualified names); emission builds the document through
//! the engine's native DOM builder and lets the engine serializer produce
//! bytes. No XML parser or serializer is reimplemented in this crate.

use super::gate_lane;
use crate::executor::xml::{
    XmlAttribute, XmlDocument, XmlElement, XmlName, XmlNamespaceDecl, XmlNode,
};
use crate::executor::{EmissionLane, ExecutionError, Executor, HydratedDocument, HydrationLane};
use crate::plan::{PlanFormat, PlanGraph};
use crate::value::Value;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::ffi::CString;
use std::os::raw::{c_char, c_int};
use std::rc::Rc;

fn fallback(plan_id: &str, detail: impl Into<String>) -> ExecutionError {
    ExecutionError::Fallback {
        plan_id: plan_id.to_owned(),
        detail: detail.into(),
    }
}

struct SaxState {
    root: Option<XmlElement>,
    stack: Vec<XmlElement>,
    scopes: Vec<BTreeMap<String, String>>,
    pending_namespaces: Vec<XmlNamespaceDecl>,
    error: Option<String>,
}

impl SaxState {
    fn new() -> Self {
        Self {
            root: None,
            stack: Vec::new(),
            scopes: vec![BTreeMap::new()],
            pending_namespaces: Vec::new(),
            error: None,
        }
    }

    fn scope(&self) -> BTreeMap<String, String> {
        self.scopes.last().cloned().unwrap_or_default()
    }

    fn qualified(&self, wire: &str, scope: &BTreeMap<String, String>, attribute: bool) -> XmlName {
        let parsed = XmlName::parse(wire);
        let namespace = if parsed.namespace.is_some() {
            parsed.namespace
        } else if let Some(prefix) = &parsed.prefix {
            if prefix == "xml" {
                Some("http://www.w3.org/XML/1998/namespace".into())
            } else {
                scope.get(prefix).cloned()
            }
        } else if attribute {
            None
        } else {
            scope.get("").cloned().filter(|uri| !uri.is_empty())
        };
        XmlName::qualified(parsed.local, namespace, parsed.prefix)
    }

    fn push_text(&mut self, text: String, cdata: bool) {
        let Some(current) = self.stack.last_mut() else {
            return;
        };
        if cdata {
            if let Some(XmlNode::CData(existing)) = current.content.last_mut() {
                existing.push_str(&text);
            } else {
                current.content.push(XmlNode::CData(text));
            }
        } else if let Some(XmlNode::Text(existing)) = current.content.last_mut() {
            existing.push_str(&text);
        } else {
            current.content.push(XmlNode::Text(text));
        }
    }
}

fn parse_sax(input: &[u8]) -> Result<XmlDocument, ExecutionError> {
    let state = Rc::new(RefCell::new(SaxState::new()));
    let mut handler = leptris::sax::Handler::default();

    let start_state = Rc::clone(&state);
    handler.start_element = Some(Box::new(move |name, attrs| {
        let mut state = start_state.borrow_mut();
        let mut scope = state.scope();
        let declarations = std::mem::take(&mut state.pending_namespaces);
        for decl in &declarations {
            scope.insert(decl.prefix.clone().unwrap_or_default(), decl.uri.clone());
        }
        let element_name = state.qualified(name, &scope, false);
        let attributes = attrs
            .iter()
            .map(|(attr_name, value)| XmlAttribute {
                name: state.qualified(attr_name, &scope, true),
                value: value.clone(),
            })
            .collect();
        state.scopes.push(scope);
        state.stack.push(XmlElement {
            name: element_name,
            namespaces: declarations,
            attributes,
            content: Vec::new(),
        });
    }));

    let end_state = Rc::clone(&state);
    handler.end_element = Some(Box::new(move |_name| {
        let mut state = end_state.borrow_mut();
        state.scopes.pop();
        let Some(element) = state.stack.pop() else {
            return;
        };
        if let Some(parent) = state.stack.last_mut() {
            parent.content.push(XmlNode::Element(element));
        } else {
            state.root = Some(element);
        }
    }));

    let char_state = Rc::clone(&state);
    handler.characters = Some(Box::new(move |text| {
        char_state.borrow_mut().push_text(text.to_owned(), false);
    }));

    let cdata_state = Rc::clone(&state);
    handler.cdata = Some(Box::new(move |text| {
        cdata_state.borrow_mut().push_text(text.to_owned(), true);
    }));

    let comment_state = Rc::clone(&state);
    handler.comment = Some(Box::new(move |text| {
        if let Some(current) = comment_state.borrow_mut().stack.last_mut() {
            current.content.push(XmlNode::Comment(text.to_owned()));
        }
    }));

    let pi_state = Rc::clone(&state);
    handler.processing_instruction = Some(Box::new(move |target, data| {
        if let Some(current) = pi_state.borrow_mut().stack.last_mut() {
            current.content.push(XmlNode::ProcessingInstruction {
                target: target.to_owned(),
                data: data.to_owned(),
            });
        }
    }));

    let ns_state = Rc::clone(&state);
    handler.start_prefix_mapping = Some(Box::new(move |prefix, uri| {
        let prefix = (!prefix.is_empty()).then(|| prefix.to_owned());
        ns_state
            .borrow_mut()
            .pending_namespaces
            .push(XmlNamespaceDecl {
                prefix,
                uri: uri.to_owned(),
            });
    }));

    let end_ns_state = Rc::clone(&state);
    handler.end_prefix_mapping = Some(Box::new(move |_prefix| {
        let _ = end_ns_state;
    }));

    let error_state = Rc::clone(&state);
    handler.error = Some(Box::new(move |message, line, column| {
        error_state.borrow_mut().error = Some(format!("{message} (line {line}, column {column})"));
    }));

    leptris::sax::parse(input, &mut handler).map_err(|error| {
        let message = state
            .borrow()
            .error
            .clone()
            .unwrap_or_else(|| error.to_string());
        ExecutionError::InvalidInput { detail: message }
    })?;
    let mut state = state.borrow_mut();
    if let Some(message) = state.error.take() {
        return Err(ExecutionError::InvalidInput { detail: message });
    }
    let root = state
        .root
        .take()
        .ok_or_else(|| ExecutionError::InvalidInput {
            detail: "xml document has no root element".into(),
        })?;
    Ok(XmlDocument::new(root))
}

// ---- Engine builder FFI ------------------------------------------------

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

fn append_child(
    parent: *mut RawElement,
    child: *mut std::ffi::c_void,
) -> Result<(), ExecutionError> {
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
                append_child(built, child as *mut std::ffi::c_void)?;
            }
            XmlNode::Text(text) => {
                let content = cstring(text)?;
                let node = unsafe { leptris_text_node_create(doc, content.as_ptr()) };
                if node.is_null() {
                    return Err(ExecutionError::InvalidInput {
                        detail: "leptris could not create a text node".into(),
                    });
                }
                append_child(built, node as *mut std::ffi::c_void)?;
            }
            XmlNode::CData(text) => {
                let content = cstring(text)?;
                let node = unsafe { leptris_cdata_node_create(doc, content.as_ptr()) };
                if node.is_null() {
                    return Err(ExecutionError::InvalidInput {
                        detail: "leptris could not create a CDATA node".into(),
                    });
                }
                append_child(built, node as *mut std::ffi::c_void)?;
            }
            XmlNode::Comment(text) => {
                let content = cstring(text)?;
                let node = unsafe { leptris_comment_node_create(doc, content.as_ptr()) };
                if node.is_null() {
                    return Err(ExecutionError::InvalidInput {
                        detail: "leptris could not create a comment node".into(),
                    });
                }
                append_child(built, node as *mut std::ffi::c_void)?;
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
                append_child(built, node as *mut std::ffi::c_void)?;
            }
        }
    }
    Ok(built)
}

pub(crate) fn serialize_document(document: &XmlDocument) -> Result<Vec<u8>, ExecutionError> {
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
    let encoding = b"UTF-8\0";
    let options = SerializeOptions {
        indent: 0,
        xml_declaration: 0,
        encoding: encoding.as_ptr() as *const c_char,
    };
    let ext = SerializeExtOptions {
        indent_text: 0,
        indent_unit: std::ptr::null(),
        expand_empty: 0,
        html_method: 0,
        indent_html: 0,
    };
    let raw = unsafe {
        leptris_document_serialize_ext_sized(
            guard.0,
            &options,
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

/// The XML lane (leptris-rs engine).
#[derive(Clone, Copy, Debug, Default)]
pub struct LeptrisLane;

impl HydrationLane for LeptrisLane {
    fn format(&self) -> PlanFormat {
        PlanFormat::Xml
    }

    fn family(&self) -> &'static str {
        "leptris"
    }

    fn hydrate_bytes(
        &self,
        executor: &Executor,
        graph: &PlanGraph,
        plan_id: &str,
        input: &[u8],
    ) -> Result<HydratedDocument, ExecutionError> {
        gate_lane(executor, graph, plan_id, crate::host::HostDirection::Read)?;
        let document = parse_sax(input).map_err(|error| match error {
            ExecutionError::InvalidInput { detail } => {
                fallback(plan_id, format!("xml parse failed: {detail}"))
            }
            other => other,
        })?;
        let neutral: Value = document.to_value();
        executor.hydrate(graph, plan_id, &neutral)
    }
}

impl EmissionLane for LeptrisLane {
    fn format(&self) -> PlanFormat {
        PlanFormat::Xml
    }

    fn family(&self) -> &'static str {
        "leptris"
    }

    fn emit_bytes(
        &self,
        executor: &Executor,
        graph: &PlanGraph,
        plan_id: &str,
        document: &HydratedDocument,
    ) -> Result<Vec<u8>, ExecutionError> {
        gate_lane(executor, graph, plan_id, crate::host::HostDirection::Write)?;
        let neutral = executor.emit(graph, plan_id, document)?;
        let xml_document = XmlDocument::from_value(&neutral)?;
        serialize_document(&xml_document)
    }
}
