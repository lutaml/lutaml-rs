//! Bounded-memory XML record streaming over the libleptris chunk-feed SAX parser.
//!
//! # Supported shape
//!
//! A wrapper-rooted XML document whose direct children are the records:
//!
//! ```xml
//! <records>
//!   <record id="1"><title>first</title></record>
//!   <record id="2"><title>second</title></record>
//! </records>
//! ```
//!
//! Each `<record>` element is built into its own neutral XML tree
//! (`XmlDocument::new(record_element)`), hydrated through the record plan,
//! delivered to the consumer and dropped before the next record is built. The
//! record subtree's complement (unmodeled XML content inside the record) is
//! preserved by the record plan exactly as in the batch lane. Inherited
//! namespace prefixes resolve through the SAX scope stack and travel on the
//! resolved record element, so a record hydrates identically to the same
//! element inside a standalone document. Text, CDATA, comments and processing
//! instructions inside a record are preserved in the neutral tree and exercise
//! the record plan's normal XML rows.
//!
//! # Incremental reader
//!
//! [`xml_record_reader`] reads the document from any [`std::io::Read`] in
//! bounded chunks and feeds the engine's streaming SAX state machine. Tokens
//! that straddle a chunk boundary are carried inside the engine; retained
//! heap memory is bounded by the chunk size, the parser's token carry and the
//! current record subtree — never by the document length. The reader is
//! pull-based ([`RecordStream`]), so the consumer controls the pace and drops
//! each record before pulling the next. [`hydrate_xml_records`] is the
//! push-sink convenience over a caller-owned slice: it checks the total input
//! length up front and feeds the slice in chunks, stopping between chunks when
//! the sink asks to stop.
//!
//! # Engine limit, stated honestly
//!
//! The engine serializer emits one complete document tree at a time; there is
//! no incremental push writer in the engine yet (moxml-rs#129, leptris-rs#215).
//! The stream therefore emits one standalone record document per record and
//! refuses wrapper-framed emission with `stream.xml.wrapper-emit`.
//!
//! # Refused shapes (named clauses)
//!
//! - `stream.xml.unsupported-root-content`: root attributes, mixed root text
//!   and non-record root sibling elements (including container paths such as
//!   `<items><record/></items>`) have no per-record representation.
//! - `stream.xml.wrapper-emit`: wrapper-framed emission requires assembling
//!   one whole document tree, which the engine serializer does not stream
//!   incrementally. Records emit as standalone XML documents.

use super::{check_plan, Flow, RecordStream, RunState, StreamError, StreamOptions, StreamStats};
use crate::capability;
use crate::executor::xml::{
    XmlAttribute, XmlDocument, XmlElement, XmlName, XmlNamespaceDecl, XmlNode,
};
use crate::executor::{ExecutionError, Executor, HydratedDocument};
use crate::plan::{PlanFormat, PlanGraph};
use crate::xml::engine::{
    self, EngineSerializeOptions, LeptrisSaxHandler, RawSaxParser,
};
use std::any::Any;
use std::cell::RefCell;
use std::collections::{BTreeMap, VecDeque};
use std::ffi::CStr;
use std::io::{Read, Write};
use std::os::raw::{c_char, c_void};
use std::rc::Rc;

/// Bytes read and fed to the SAX state machine per step. Retained input
/// memory is one chunk plus the parser's token carry, independent of document
/// length.
const XML_CHUNK_BYTES: usize = 16 * 1024;

/// Declares which element is the stream record and which plan executes it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct XmlStreamSpec {
    /// Plan id hydrated or emitted for each record element.
    pub record_plan: String,
    /// Local name of the repeated record element (a direct child of the
    /// document root).
    pub record_element: String,
    /// Expected namespace URI of the record element (`None` = no namespace).
    pub record_namespace: Option<String>,
}

impl XmlStreamSpec {
    pub fn new(record_plan: impl Into<String>, record_element: impl Into<String>) -> Self {
        Self {
            record_plan: record_plan.into(),
            record_element: record_element.into(),
            record_namespace: None,
        }
    }

    pub fn with_namespace(mut self, uri: impl Into<String>) -> Self {
        self.record_namespace = Some(uri.into());
        self
    }

    /// Derive the record shape from an XML plan: the plan's root element name
    /// (explicit `root`, else the model name) and its declared root namespace.
    pub fn from_plan(
        graph: &PlanGraph,
        plan_id: impl Into<String>,
    ) -> Result<Self, StreamError> {
        let plan_id = plan_id.into();
        let plan = graph.plan(&plan_id).ok_or_else(|| {
            StreamError::Execution(ExecutionError::UnknownPlan {
                plan_id: plan_id.clone(),
            })
        })?;
        if plan.format != PlanFormat::Xml {
            return Err(StreamError::Config {
                detail: format!(
                    "plan {plan_id} has format {}, not xml; xml streaming needs an xml record plan",
                    plan.format
                ),
            });
        }
        Ok(Self {
            record_element: plan.root_element_name(),
            record_namespace: plan.namespace.as_ref().map(|namespace| namespace.uri.clone()),
            record_plan: plan_id,
        })
    }
}

/// How an XML record writer frames its records.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum XmlEmitFraming {
    /// Each record is written as a complete standalone XML document (no XML
    /// declaration unless [`XmlEmitOptions::declaration`] asks for one),
    /// separated by a single `\n`.
    Records,
    /// A wrapper root element surrounding all records (one XML document).
    /// Refused with `stream.xml.wrapper-emit`: the engine serializer emits one
    /// complete tree at a time and there is no incremental push writer yet
    /// (moxml-rs#129, leptris-rs#215).
    Wrapper(XmlWrapperSpec),
}

/// The wrapper root metadata of a refused [`XmlEmitFraming::Wrapper`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct XmlWrapperSpec {
    pub root_element: String,
    pub root_namespace: Option<String>,
}

/// Document options for standalone record emission.
///
/// The defaults reproduce the batch plan lane's compact record bytes: no XML
/// declaration, short empty elements and no indentation. The engine serializer
/// owns escaping, namespace declarations and indentation; nothing is rendered
/// as XML strings in this crate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct XmlEmitOptions {
    /// Include the `<?xml ...?>` declaration on each emitted record document.
    pub declaration: bool,
    /// Declaration encoding; `None` keeps the engine default (`UTF-8`).
    pub encoding: Option<String>,
    /// `None` or `Some(0)` = compact; `Some(n)` = pretty-print with `n`
    /// spaces per level.
    pub indent: Option<usize>,
    /// Per-level indent unit replacing `indent` spaces (requires indent > 0).
    pub indent_unit: Option<String>,
    /// Emit `<a></a>` instead of `<a/>` for empty elements.
    pub expand_empty: bool,
}

impl Default for XmlEmitOptions {
    fn default() -> Self {
        Self {
            declaration: false,
            encoding: None,
            indent: None,
            indent_unit: None,
            expand_empty: false,
        }
    }
}

impl XmlEmitOptions {
    pub fn with_declaration(mut self, declaration: bool) -> Self {
        self.declaration = declaration;
        self
    }

    pub fn with_encoding(mut self, encoding: impl Into<String>) -> Self {
        self.encoding = Some(encoding.into());
        self
    }

    pub fn with_indent(mut self, spaces: usize) -> Self {
        self.indent = Some(spaces);
        self
    }

    pub fn with_indent_unit(mut self, unit: impl Into<String>) -> Self {
        self.indent_unit = Some(unit.into());
        self
    }

    pub fn with_expand_empty(mut self, expand_empty: bool) -> Self {
        self.expand_empty = expand_empty;
        self
    }
}

fn validate_spec(
    executor: &Executor,
    graph: &PlanGraph,
    spec: &XmlStreamSpec,
    direction: crate::host::HostDirection,
) -> Result<(), StreamError> {
    check_plan(
        executor,
        graph,
        &spec.record_plan,
        PlanFormat::Xml,
        direction,
    )?;
    let plan = graph.plan(&spec.record_plan).ok_or_else(|| {
        StreamError::Execution(ExecutionError::UnknownPlan {
            plan_id: spec.record_plan.clone(),
        })
    })?;
    let root = plan.root_element_name();
    if root != spec.record_element {
        let record_plan = &spec.record_plan;
        let record_element = &spec.record_element;
        return Err(StreamError::Config {
            detail: format!(
                "record plan {record_plan} roots at element <{root}>, not record element <{record_element}>"
            ),
        });
    }
    let plan_namespace = plan
        .namespace
        .as_ref()
        .map(|namespace| namespace.uri.clone());
    if plan_namespace != spec.record_namespace {
        let record_plan = &spec.record_plan;
        let record_namespace = &spec.record_namespace;
        return Err(StreamError::Config {
            detail: format!(
                "record plan {record_plan} expects namespace {plan_namespace:?}, record element declares {record_namespace:?}"
            ),
        });
    }
    Ok(())
}

fn qualified(wire: &str, scope: &BTreeMap<String, String>, attribute: bool) -> XmlName {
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

fn is_namespace_decl(name: &str) -> bool {
    name == "xmlns" || name.starts_with("xmlns:")
}

fn matches_record(name: &XmlName, spec: &XmlStreamSpec) -> bool {
    name.local == spec.record_element && name.namespace == spec.record_namespace
}

fn build_element(
    scope: &BTreeMap<String, String>,
    name: &str,
    attrs: &[(String, String)],
    declarations: Vec<XmlNamespaceDecl>,
) -> XmlElement {
    let attributes = attrs
        .iter()
        .map(|(attr_name, value)| XmlAttribute {
            name: qualified(attr_name, scope, true),
            value: value.clone(),
        })
        .collect();
    XmlElement {
        name: qualified(name, scope, false),
        namespaces: declarations,
        attributes,
        content: Vec::new(),
    }
}

fn element_size(element: &XmlElement) -> usize {
    let mut size = element.name.local.len()
        + element.name.prefix.as_ref().map_or(0, String::len)
        + element.name.namespace.as_ref().map_or(0, String::len);
    for declaration in &element.namespaces {
        size += declaration.prefix.as_ref().map_or(0, String::len) + declaration.uri.len();
    }
    for attribute in &element.attributes {
        size += attribute.name.local.len() + attribute.value.len();
    }
    size
}

fn push_text(current: &mut XmlElement, text: &str, cdata: bool) {
    if cdata {
        if let Some(XmlNode::CData(existing)) = current.content.last_mut() {
            existing.push_str(text);
        } else {
            current.content.push(XmlNode::CData(text.to_owned()));
        }
    } else if let Some(XmlNode::Text(existing)) = current.content.last_mut() {
        existing.push_str(text);
    } else {
        current.content.push(XmlNode::Text(text.to_owned()));
    }
}

// ---- Record delivery ------------------------------------------------------

/// Where completed records go: a push sink (immediate) or the pull reader's
/// bounded queue.
trait RecordDelivery {
    fn deliver(&mut self, document: HydratedDocument) -> Result<Flow, StreamError>;

    /// Pop one queued record (pull mode only).
    fn pop_queued(&mut self) -> Option<HydratedDocument> {
        None
    }

    /// Whether any queued record is waiting (pull mode only).
    fn has_queued(&self) -> bool {
        false
    }

    /// Push sinks count a record when it is handed over; pull readers count
    /// when the consumer pulls it.
    fn counts_on_hydrate(&self) -> bool {
        true
    }
}

struct SinkDelivery<F>(F);

impl<F> RecordDelivery for SinkDelivery<F>
where
    F: FnMut(HydratedDocument) -> Result<Flow, StreamError>,
{
    fn deliver(&mut self, document: HydratedDocument) -> Result<Flow, StreamError> {
        (self.0)(document)
    }
}

struct QueueDelivery {
    queue: VecDeque<HydratedDocument>,
}

impl QueueDelivery {
    fn new() -> Self {
        Self {
            queue: VecDeque::new(),
        }
    }
}

impl RecordDelivery for QueueDelivery {
    fn deliver(&mut self, document: HydratedDocument) -> Result<Flow, StreamError> {
        self.queue.push_back(document);
        Ok(Flow::Continue)
    }

    fn pop_queued(&mut self) -> Option<HydratedDocument> {
        self.queue.pop_front()
    }

    fn has_queued(&self) -> bool {
        !self.queue.is_empty()
    }

    fn counts_on_hydrate(&self) -> bool {
        false
    }
}

// ---- SAX record state machine --------------------------------------------

struct RecordState<'a, D: RecordDelivery> {
    executor: &'a Executor,
    graph: &'a PlanGraph,
    spec: &'a XmlStreamSpec,
    run: RunState,
    delivery: D,
    scopes: Vec<BTreeMap<String, String>>,
    pending: Vec<XmlNamespaceDecl>,
    depth: usize,
    root_seen: bool,
    building: Vec<XmlElement>,
    record_bytes: usize,
    stop: bool,
    stopped_by_sink: bool,
    error: Option<StreamError>,
    sax_error: Option<String>,
    panic: Option<Box<dyn Any + Send>>,
}

impl<'a, D: RecordDelivery> RecordState<'a, D> {
    fn new(
        executor: &'a Executor,
        graph: &'a PlanGraph,
        spec: &'a XmlStreamSpec,
        run: RunState,
        delivery: D,
    ) -> Self {
        Self {
            executor,
            graph,
            spec,
            run,
            delivery,
            scopes: vec![BTreeMap::new()],
            pending: Vec::new(),
            depth: 0,
            root_seen: false,
            building: Vec::new(),
            record_bytes: 0,
            stop: false,
            stopped_by_sink: false,
            error: None,
            sax_error: None,
            panic: None,
        }
    }

    fn fail(&mut self, error: StreamError) {
        if self.error.is_none() {
            self.error = Some(error);
        }
        self.stop = true;
        self.building.clear();
    }

    fn root_content_refusal(&mut self, detail: impl Into<String>) {
        self.fail(StreamError::Refused {
            clause: &capability::STREAM_XML_UNSUPPORTED_ROOT_CONTENT,
            detail: detail.into(),
        });
    }

    fn on_start(&mut self, name: &str, attrs: &[(String, String)]) {
        let declarations = std::mem::take(&mut self.pending);
        let mut scope = self.scopes.last().cloned().unwrap_or_default();
        for declaration in &declarations {
            scope.insert(
                declaration.prefix.clone().unwrap_or_default(),
                declaration.uri.clone(),
            );
        }
        let depth = self.depth;
        self.scopes.push(scope.clone());
        self.depth += 1;
        if self.stop {
            return;
        }
        if !self.building.is_empty() {
            let element = build_element(&scope, name, attrs, declarations);
            let total = self.record_bytes + element_size(&element);
            if let Err(error) = self.run.check_record_bytes(total) {
                self.fail(error);
                return;
            }
            self.record_bytes = total;
            self.building.push(element);
            return;
        }
        match depth {
            0 => {
                self.root_seen = true;
                if attrs.iter().any(|(attr, _)| !is_namespace_decl(attr)) {
                    self.root_content_refusal(
                        "root element carries attributes; root attributes have no per-record representation",
                    );
                }
            }
            1 => {
                let element_name = qualified(name, &scope, false);
                if matches_record(&element_name, self.spec) {
                    if let Err(error) = self.run.check_record_start() {
                        self.fail(error);
                        return;
                    }
                    let element = build_element(&scope, name, attrs, declarations);
                    let size = element_size(&element);
                    if let Err(error) = self.run.check_record_bytes(size) {
                        self.fail(error);
                        return;
                    }
                    self.record_bytes = size;
                    self.building.push(element);
                } else {
                    let wire = element_name.wire_name();
                    let record_element = self.spec.record_element.clone();
                    self.root_content_refusal(format!(
                        "root child element <{wire}> is not the record element <{record_element}>; non-record root content and nested record paths require whole-tree resolution"
                    ));
                }
            }
            _ => {}
        }
    }

    fn on_end(&mut self, _name: &str) {
        if self.depth == 0 {
            return;
        }
        self.depth -= 1;
        self.scopes.pop();
        if self.building.is_empty() {
            return;
        }
        let Some(element) = self.building.pop() else {
            return;
        };
        if let Some(parent) = self.building.last_mut() {
            parent.content.push(XmlNode::Element(element));
            return;
        }
        self.record_bytes = 0;
        if let Err(error) = self.run.check_control() {
            self.fail(error);
            return;
        }
        let neutral = XmlDocument::new(element).to_value();
        let hydrated = match self
            .executor
            .hydrate(self.graph, &self.spec.record_plan, &neutral)
        {
            Ok(document) => document,
            Err(error) => {
                self.fail(StreamError::Execution(error));
                return;
            }
        };
        if self.delivery.counts_on_hydrate() {
            self.run.record_delivered();
        }
        match self.delivery.deliver(hydrated) {
            Ok(Flow::Continue) => {}
            Ok(Flow::Stop) => {
                self.stopped_by_sink = true;
                self.stop = true;
                self.building.clear();
            }
            Err(error) => self.fail(error),
        }
    }

    fn on_text(&mut self, text: &str, cdata: bool) {
        if self.stop {
            return;
        }
        if !self.building.is_empty() {
            let total = self.record_bytes + text.len();
            if let Err(error) = self.run.check_record_bytes(total) {
                self.fail(error);
                return;
            }
            self.record_bytes = total;
            if let Some(current) = self.building.last_mut() {
                push_text(current, text, cdata);
            }
        } else if self.depth == 1 && !text.trim().is_empty() {
            self.root_content_refusal(
                "root element carries mixed text content; root text has no per-record representation",
            );
        }
    }

    fn on_comment(&mut self, text: &str) {
        if self.stop {
            return;
        }
        if !self.building.is_empty() {
            let total = self.record_bytes + text.len();
            if let Err(error) = self.run.check_record_bytes(total) {
                self.fail(error);
                return;
            }
            self.record_bytes = total;
            if let Some(current) = self.building.last_mut() {
                current.content.push(XmlNode::Comment(text.to_owned()));
            }
        }
    }

    fn on_pi(&mut self, target: &str, data: &str) {
        if self.stop {
            return;
        }
        if !self.building.is_empty() {
            let total = self.record_bytes + target.len() + data.len();
            if let Err(error) = self.run.check_record_bytes(total) {
                self.fail(error);
                return;
            }
            self.record_bytes = total;
            if let Some(current) = self.building.last_mut() {
                current.content.push(XmlNode::ProcessingInstruction {
                    target: target.to_owned(),
                    data: data.to_owned(),
                });
            }
        }
    }

    fn on_start_prefix(&mut self, prefix: &str, uri: &str) {
        self.pending.push(XmlNamespaceDecl {
            prefix: (!prefix.is_empty()).then(|| prefix.to_owned()),
            uri: uri.to_owned(),
        });
    }
}

// ---- Engine SAX trampolines ----------------------------------------------

unsafe fn cstr_to_string(ptr: *const c_char) -> String {
    if ptr.is_null() {
        return String::new();
    }
    // SAFETY: the engine passes a NUL-terminated string for the duration of
    // the callback and the copy happens before the callback returns.
    unsafe { CStr::from_ptr(ptr) }
        .to_string_lossy()
        .into_owned()
}

unsafe fn sax_attributes(attrs: *const *const c_char) -> Vec<(String, String)> {
    let mut pairs = Vec::new();
    if attrs.is_null() {
        return pairs;
    }
    let mut cursor = attrs;
    // SAFETY: the engine passes a NULL-terminated array of alternating
    // name/value NUL-terminated strings for the duration of the callback.
    unsafe {
        while !(*cursor).is_null() {
            let name = cstr_to_string(*cursor);
            let value_ptr = *cursor.add(1);
            let value = if value_ptr.is_null() {
                String::new()
            } else {
                cstr_to_string(value_ptr)
            };
            pairs.push((name, value));
            cursor = cursor.add(2);
        }
    }
    pairs
}

fn store_panic<'a, D: RecordDelivery>(
    state: &RefCell<RecordState<'a, D>>,
    payload: Box<dyn Any + Send>,
) {
    if let Ok(mut guard) = state.try_borrow_mut() {
        guard.panic = Some(payload);
        guard.stop = true;
        guard.building.clear();
    }
}

unsafe extern "C" fn tr_start_element<'a, D: RecordDelivery>(
    data: *mut c_void,
    name: *const c_char,
    attrs: *const *const c_char,
) {
    // SAFETY: `data` is the Rc-backed RefCell pointer registered with the
    // parser, which outlives the parse call.
    let state = unsafe { &*(data as *const RefCell<RecordState<'a, D>>) };
    let name = unsafe { cstr_to_string(name) };
    let attrs = unsafe { sax_attributes(attrs) };
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        state.borrow_mut().on_start(&name, &attrs);
    }));
    if let Err(payload) = result {
        store_panic(state, payload);
    }
}

unsafe extern "C" fn tr_end_element<'a, D: RecordDelivery>(
    data: *mut c_void,
    name: *const c_char,
) {
    let state = unsafe { &*(data as *const RefCell<RecordState<'a, D>>) };
    let name = unsafe { cstr_to_string(name) };
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        state.borrow_mut().on_end(&name);
    }));
    if let Err(payload) = result {
        store_panic(state, payload);
    }
}

unsafe extern "C" fn tr_characters<'a, D: RecordDelivery>(
    data: *mut c_void,
    text: *const c_char,
    len: usize,
) {
    if text.is_null() || len == 0 {
        return;
    }
    let state = unsafe { &*(data as *const RefCell<RecordState<'a, D>>) };
    // SAFETY: the engine provides `len` readable bytes for this callback.
    let bytes = unsafe { std::slice::from_raw_parts(text as *const u8, len) };
    let text = String::from_utf8_lossy(bytes).into_owned();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        state.borrow_mut().on_text(&text, false);
    }));
    if let Err(payload) = result {
        store_panic(state, payload);
    }
}

unsafe extern "C" fn tr_cdata<'a, D: RecordDelivery>(
    data: *mut c_void,
    text: *const c_char,
) {
    let state = unsafe { &*(data as *const RefCell<RecordState<'a, D>>) };
    let text = unsafe { cstr_to_string(text) };
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        state.borrow_mut().on_text(&text, true);
    }));
    if let Err(payload) = result {
        store_panic(state, payload);
    }
}

unsafe extern "C" fn tr_comment<'a, D: RecordDelivery>(
    data: *mut c_void,
    text: *const c_char,
) {
    let state = unsafe { &*(data as *const RefCell<RecordState<'a, D>>) };
    let text = unsafe { cstr_to_string(text) };
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        state.borrow_mut().on_comment(&text);
    }));
    if let Err(payload) = result {
        store_panic(state, payload);
    }
}

unsafe extern "C" fn tr_pi<'a, D: RecordDelivery>(
    data: *mut c_void,
    target: *const c_char,
    data_text: *const c_char,
) {
    let state = unsafe { &*(data as *const RefCell<RecordState<'a, D>>) };
    let target = unsafe { cstr_to_string(target) };
    let data_text = unsafe { cstr_to_string(data_text) };
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        state.borrow_mut().on_pi(&target, &data_text);
    }));
    if let Err(payload) = result {
        store_panic(state, payload);
    }
}

unsafe extern "C" fn tr_start_prefix_mapping<'a, D: RecordDelivery>(
    data: *mut c_void,
    prefix: *const c_char,
    uri: *const c_char,
) {
    let state = unsafe { &*(data as *const RefCell<RecordState<'a, D>>) };
    let prefix = unsafe { cstr_to_string(prefix) };
    let uri = unsafe { cstr_to_string(uri) };
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        state.borrow_mut().on_start_prefix(&prefix, &uri);
    }));
    if let Err(payload) = result {
        store_panic(state, payload);
    }
}

unsafe extern "C" fn tr_error<'a, D: RecordDelivery>(
    data: *mut c_void,
    message: *const c_char,
    line: std::os::raw::c_int,
    column: std::os::raw::c_int,
) {
    let state = unsafe { &*(data as *const RefCell<RecordState<'a, D>>) };
    let message = unsafe { cstr_to_string(message) };
    if let Ok(mut guard) = state.try_borrow_mut() {
        guard.sax_error = Some(format!("{message} (line {line}, column {column})"));
    }
}

// ---- SAX driver -----------------------------------------------------------

/// Owns the engine chunk-feed parser and its callback table for the lifetime
/// of the parse. Drop frees the parser before the handler table drops.
struct SaxDriver<'a, D: RecordDelivery> {
    state: Rc<RefCell<RecordState<'a, D>>>,
    _handler: Box<LeptrisSaxHandler>,
    parser: *mut RawSaxParser,
}

impl<'a, D: RecordDelivery> SaxDriver<'a, D> {
    fn new(state: Rc<RefCell<RecordState<'a, D>>>) -> Result<Self, StreamError> {
        let mut handler = Box::new(LeptrisSaxHandler::empty());
        handler.start_element = Some(tr_start_element::<D>);
        handler.end_element = Some(tr_end_element::<D>);
        handler.characters = Some(tr_characters::<D>);
        handler.cdata = Some(tr_cdata::<D>);
        handler.comment = Some(tr_comment::<D>);
        handler.processing_instruction = Some(tr_pi::<D>);
        handler.start_prefix_mapping = Some(tr_start_prefix_mapping::<D>);
        handler.error = Some(tr_error::<D>);
        let user_data = Rc::as_ptr(&state) as *mut c_void;
        let parser = unsafe { engine::leptris_sax_parser_create(&mut *handler, user_data) };
        if parser.is_null() {
            return Err(StreamError::InvalidInput {
                detail: "leptris could not create an xml sax parser".into(),
            });
        }
        Ok(Self {
            state,
            _handler: handler,
            parser,
        })
    }

    /// Feed one chunk to the engine. Returns a bound/sink/parse error when one
    /// fired during this chunk; a consumer-requested stop (`Flow::Stop`) is
    /// not an error and is observed through the state.
    fn feed(&mut self, chunk: &[u8], is_final: bool) -> Result<(), StreamError> {
        let pointer = if chunk.is_empty() {
            b"".as_ptr() as *const c_char
        } else {
            chunk.as_ptr() as *const c_char
        };
        // SAFETY: the parser was created from the boxed handler table kept in
        // `self`, `pointer` is valid for `chunk.len()` bytes, and the engine
        // copies/consumes chunk bytes before returning.
        let status = unsafe {
            engine::leptris_sax_parser_feed(
                self.parser,
                pointer,
                chunk.len(),
                i32::from(is_final),
            )
        };
        let mut state = self.state.borrow_mut();
        if let Some(payload) = state.panic.take() {
            drop(state);
            std::panic::resume_unwind(payload);
        }
        if let Some(error) = state.error.take() {
            return Err(error);
        }
        if status != 0 || state.sax_error.is_some() {
            let detail = state
                .sax_error
                .take()
                .unwrap_or_else(|| format!("leptris sax parser status {status}"));
            return Err(StreamError::InvalidInput {
                detail: format!("xml parse failed: {detail}"),
            });
        }
        Ok(())
    }

    /// Confirm the document had a root element once the final chunk is fed.
    fn finish_check(&self) -> Result<(), StreamError> {
        let state = self.state.borrow();
        if state.root_seen {
            Ok(())
        } else {
            Err(StreamError::InvalidInput {
                detail: "xml document has no root element".into(),
            })
        }
    }
}

impl<D: RecordDelivery> Drop for SaxDriver<'_, D> {
    fn drop(&mut self) {
        if !self.parser.is_null() {
            // SAFETY: the parser was returned by `leptris_sax_parser_create`
            // and is freed exactly once here.
            unsafe { engine::leptris_sax_parser_free(self.parser) };
        }
    }
}

/// Hydrate every record element of a wrapper-rooted XML document, delivering
/// each record to `sink` as soon as its closing tag is parsed.
///
/// The sink is the backpressure point: returning [`Flow::Stop`] stops building
/// and delivering further records (`stats.stopped == true`), and returning an
/// error stops the stream with that error. The input slice is fed through the
/// engine's chunk-feed SAX parser in bounded chunks, so a stop or cancellation
/// stops the parser between chunks.
pub fn hydrate_xml_records<F>(
    executor: &Executor,
    graph: &PlanGraph,
    spec: &XmlStreamSpec,
    input: &[u8],
    options: StreamOptions,
    sink: F,
) -> Result<StreamStats, StreamError>
where
    F: FnMut(HydratedDocument) -> Result<Flow, StreamError>,
{
    validate_spec(executor, graph, spec, crate::host::HostDirection::Read)?;
    let mut run = RunState::new(options);
    run.set_input_bytes(input.len())?;
    let state = Rc::new(RefCell::new(RecordState::new(
        executor,
        graph,
        spec,
        run,
        SinkDelivery(sink),
    )));
    let mut driver = SaxDriver::new(Rc::clone(&state))?;
    let mut offset = 0usize;
    loop {
        if let Err(error) = state.borrow().run.check_control() {
            return Err(error);
        }
        if state.borrow().stop {
            break;
        }
        let end = (offset + XML_CHUNK_BYTES).min(input.len());
        let is_final = end >= input.len();
        driver.feed(&input[offset..end], is_final)?;
        offset = end;
        if is_final {
            break;
        }
    }
    let stopped_by_sink = state.borrow().stopped_by_sink;
    if !stopped_by_sink {
        driver.finish_check()?;
    }
    let state = state.borrow();
    let mut stats = state.run.stats();
    stats.stopped = stopped_by_sink;
    Ok(stats)
}

// ---- Pull reader ----------------------------------------------------------

/// Pull-based XML record reader over any [`Read`].
///
/// Chunks are read from the source on demand and fed to the engine's
/// chunk-feed SAX state machine; records completed within a chunk are queued
/// for delivery and dropped by the consumer one at a time. Retained memory is
/// bounded by the chunk size plus the current record subtree, never by the
/// document length. Bounds, cancellation, statistics and backpressure follow
/// the same contract as the JSONL and YAMLS readers.
pub struct XmlRecordReader<'a, R: Read> {
    state: Rc<RefCell<RecordState<'a, QueueDelivery>>>,
    driver: SaxDriver<'a, QueueDelivery>,
    reader: R,
    buffer: Vec<u8>,
    pending_error: Option<StreamError>,
    final_sent: bool,
    done: bool,
}

/// Open a bounded XML record stream over `reader`.
pub fn xml_record_reader<'a, R: Read>(
    executor: &'a Executor,
    graph: &'a PlanGraph,
    spec: &'a XmlStreamSpec,
    reader: R,
    options: StreamOptions,
) -> Result<XmlRecordReader<'a, R>, StreamError> {
    validate_spec(executor, graph, spec, crate::host::HostDirection::Read)?;
    let state = Rc::new(RefCell::new(RecordState::new(
        executor,
        graph,
        spec,
        RunState::new(options),
        QueueDelivery::new(),
    )));
    let driver = SaxDriver::new(Rc::clone(&state))?;
    Ok(XmlRecordReader {
        state,
        driver,
        reader,
        buffer: vec![0u8; XML_CHUNK_BYTES],
        pending_error: None,
        final_sent: false,
        done: false,
    })
}

/// Alias for [`xml_record_reader`], matching the `jsonl_reader` /
/// `yamls_reader` naming.
pub fn xml_reader<'a, R: Read>(
    executor: &'a Executor,
    graph: &'a PlanGraph,
    spec: &'a XmlStreamSpec,
    reader: R,
    options: StreamOptions,
) -> Result<XmlRecordReader<'a, R>, StreamError> {
    xml_record_reader(executor, graph, spec, reader, options)
}

impl<R: Read> XmlRecordReader<'_, R> {
    fn has_queued(&self) -> bool {
        self.state.borrow().delivery.has_queued()
    }

    fn pop_queued(&self) -> Option<HydratedDocument> {
        let mut state = self.state.borrow_mut();
        let document = state.delivery.pop_queued()?;
        state.run.record_delivered();
        Some(document)
    }

    fn advance(&mut self) -> Result<Option<HydratedDocument>, StreamError> {
        loop {
            if let Err(error) = self.state.borrow().run.check_control() {
                self.final_sent = true;
                return Err(error);
            }
            if let Some(document) = self.pop_queued() {
                return Ok(Some(document));
            }
            if let Some(error) = self.pending_error.take() {
                self.final_sent = true;
                return Err(error);
            }
            if self.final_sent {
                return Ok(None);
            }
            let mut buffer = std::mem::take(&mut self.buffer);
            let read = self.reader.read(&mut buffer);
            let count = match read {
                Ok(count) => count,
                Err(error) => {
                    self.buffer = buffer;
                    self.final_sent = true;
                    return Err(StreamError::Io {
                        detail: error.to_string(),
                    });
                }
            };
            if let Err(error) = self.state.borrow_mut().run.add_input_bytes(count) {
                self.buffer = buffer;
                self.final_sent = true;
                return Err(error);
            }
            let is_final = count == 0;
            let fed = self.driver.feed(&buffer[..count], is_final);
            self.buffer = buffer;
            if is_final {
                self.final_sent = true;
            }
            if let Err(error) = fed {
                self.final_sent = true;
                if self.has_queued() {
                    self.pending_error = Some(error);
                } else {
                    return Err(error);
                }
            } else if is_final {
                if let Err(error) = self.driver.finish_check() {
                    self.final_sent = true;
                    if self.has_queued() {
                        self.pending_error = Some(error);
                    } else {
                        return Err(error);
                    }
                }
            }
        }
    }

    /// Pull the next hydrated record; see [`RecordStream::next_record`].
    pub fn next_record(&mut self) -> Option<Result<HydratedDocument, StreamError>> {
        if self.done {
            return None;
        }
        match self.advance() {
            Ok(Some(document)) => Some(Ok(document)),
            Ok(None) => {
                self.done = true;
                None
            }
            Err(error) => {
                self.done = true;
                Some(Err(error))
            }
        }
    }

    /// Counters accumulated so far; see [`RecordStream::stats`].
    pub fn stats(&self) -> StreamStats {
        self.state.borrow().run.stats()
    }
}

impl<R: Read> RecordStream for XmlRecordReader<'_, R> {
    fn next_record(&mut self) -> Option<Result<HydratedDocument, StreamError>> {
        XmlRecordReader::next_record(self)
    }

    fn stats(&self) -> StreamStats {
        XmlRecordReader::stats(self)
    }
}

impl<R: Read> Iterator for XmlRecordReader<'_, R> {
    type Item = Result<HydratedDocument, StreamError>;

    fn next(&mut self) -> Option<Self::Item> {
        self.next_record()
    }
}

// ---- Writer ---------------------------------------------------------------

fn engine_emit_options(options: &XmlEmitOptions) -> Result<EngineSerializeOptions, StreamError> {
    let indent = match options.indent {
        None | Some(0) => 0,
        Some(spaces) => i32::try_from(spaces).map_err(|_| StreamError::Config {
            detail: format!("xml emit indent {spaces} exceeds the serializer range"),
        })?,
    };
    if options.indent_unit.is_some() && indent == 0 {
        return Err(StreamError::Config {
            detail: "xml emit indent_unit requires a positive indent".into(),
        });
    }
    Ok(EngineSerializeOptions {
        indent,
        xml_declaration: options.declaration,
        encoding: options.encoding.clone(),
        indent_unit: options.indent_unit.clone(),
        expand_empty: options.expand_empty,
    })
}

/// Incremental XML record writer: emits one hydrated record at a time as a
/// standalone XML document through the engine serializer.
pub struct XmlRecordWriter<'a, W: Write> {
    executor: &'a Executor,
    graph: &'a PlanGraph,
    spec: &'a XmlStreamSpec,
    writer: W,
    state: RunState,
    emit_options: EngineSerializeOptions,
    written: usize,
}

fn build_writer<'a, W: Write>(
    executor: &'a Executor,
    graph: &'a PlanGraph,
    spec: &'a XmlStreamSpec,
    framing: XmlEmitFraming,
    writer: W,
    options: StreamOptions,
    emit_options: XmlEmitOptions,
) -> Result<XmlRecordWriter<'a, W>, StreamError> {
    validate_spec(executor, graph, spec, crate::host::HostDirection::Write)?;
    if let XmlEmitFraming::Wrapper(_) = framing {
        return Err(StreamError::Refused {
            clause: &capability::STREAM_XML_WRAPPER_EMIT,
            detail: "wrapper-framed xml emission requires whole-document assembly; the engine serializer emits one complete tree at a time (moxml-rs#129, leptris-rs#215); emit records standalone or use the batch lane".into(),
        });
    }
    let emit_options = engine_emit_options(&emit_options)?;
    Ok(XmlRecordWriter {
        executor,
        graph,
        spec,
        writer,
        state: RunState::new(options),
        emit_options,
        written: 0,
    })
}

/// Open a bounded XML record writer. `framing` must be
/// [`XmlEmitFraming::Records`]; [`XmlEmitFraming::Wrapper`] is refused with
/// `stream.xml.wrapper-emit`.
pub fn xml_record_writer<'a, W: Write>(
    executor: &'a Executor,
    graph: &'a PlanGraph,
    spec: &'a XmlStreamSpec,
    framing: XmlEmitFraming,
    writer: W,
    options: StreamOptions,
) -> Result<XmlRecordWriter<'a, W>, StreamError> {
    build_writer(
        executor,
        graph,
        spec,
        framing,
        writer,
        options,
        XmlEmitOptions::default(),
    )
}

/// Open a bounded XML record writer with explicit document emit options
/// (declaration, encoding, indentation, empty-element form).
pub fn xml_record_writer_with_options<'a, W: Write>(
    executor: &'a Executor,
    graph: &'a PlanGraph,
    spec: &'a XmlStreamSpec,
    framing: XmlEmitFraming,
    writer: W,
    options: StreamOptions,
    emit_options: XmlEmitOptions,
) -> Result<XmlRecordWriter<'a, W>, StreamError> {
    build_writer(
        executor,
        graph,
        spec,
        framing,
        writer,
        options,
        emit_options,
    )
}

impl<W: Write> XmlRecordWriter<'_, W> {
    /// Emit one record as a standalone XML document. The serialized record is
    /// checked against `max_record_bytes` before any byte is written.
    pub fn write_record(&mut self, document: &HydratedDocument) -> Result<(), StreamError> {
        self.state.check_record_start()?;
        let neutral = self
            .executor
            .emit(self.graph, &self.spec.record_plan, document)
            .map_err(StreamError::Execution)?;
        let xml = XmlDocument::from_value(&neutral).map_err(StreamError::Execution)?;
        let bytes = engine::serialize_document_with(&xml, &self.emit_options)
            .map_err(StreamError::Execution)?;
        if let Some(limit) = self.state.options().max_record_bytes {
            if bytes.len() > limit {
                return Err(StreamError::RecordTooLarge {
                    limit,
                    observed: bytes.len(),
                });
            }
        }
        if self.written > 0 {
            self.writer.write_all(b"\n").map_err(write_error)?;
            self.state.note_separator(1);
        }
        self.writer.write_all(&bytes).map_err(write_error)?;
        self.state.note_output(bytes.len())?;
        self.written += 1;
        self.state.record_delivered();
        Ok(())
    }

    /// Flush the sink and return the accumulated statistics.
    pub fn finish(mut self) -> Result<StreamStats, StreamError> {
        self.writer.flush().map_err(write_error)?;
        Ok(self.state.stats())
    }

    /// Statistics accumulated so far.
    pub fn stats(&self) -> StreamStats {
        self.state.stats()
    }
}

/// Write a slice of hydrated records as standalone XML record documents.
pub fn write_xml_records<'a, W, I>(
    executor: &'a Executor,
    graph: &'a PlanGraph,
    spec: &'a XmlStreamSpec,
    writer: W,
    documents: I,
    options: StreamOptions,
) -> Result<StreamStats, StreamError>
where
    W: Write,
    I: IntoIterator<Item = HydratedDocument>,
{
    let mut out = xml_record_writer(
        executor,
        graph,
        spec,
        XmlEmitFraming::Records,
        writer,
        options,
    )?;
    for document in documents {
        out.write_record(&document)?;
    }
    out.finish()
}

/// Pipe an XML record stream into an XML record writer one record at a time.
pub fn pump_xml<'a, W, S>(
    executor: &'a Executor,
    graph: &'a PlanGraph,
    spec: &'a XmlStreamSpec,
    writer: W,
    stream: &mut S,
    options: StreamOptions,
) -> Result<StreamStats, StreamError>
where
    W: Write,
    S: RecordStream,
{
    let mut out = xml_record_writer(
        executor,
        graph,
        spec,
        XmlEmitFraming::Records,
        writer,
        options,
    )?;
    while let Some(record) = stream.next_record() {
        let document = record?;
        out.write_record(&document)?;
    }
    out.finish()
}

fn write_error(error: std::io::Error) -> StreamError {
    StreamError::Io {
        detail: error.to_string(),
    }
}
