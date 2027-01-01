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
use crate::xml::engine::{self, EngineSerializeOptions, LeptrisSaxHandler, RawSaxParser};
use serde::{Deserialize, Serialize};
use std::any::Any;
use std::cell::RefCell;
use std::collections::{BTreeMap, VecDeque};
use std::ffi::CStr;
use std::io::{Read, Write};
use std::os::raw::{c_char, c_void};
use std::rc::Rc;
use std::time::Instant;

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
    pub fn from_plan(graph: &PlanGraph, plan_id: impl Into<String>) -> Result<Self, StreamError> {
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
            record_namespace: plan
                .namespace
                .as_ref()
                .map(|namespace| namespace.uri.clone()),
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

/// Per-run measurement hooks for a pull XML record stream.
///
/// Snapshot of the counters and timings accumulated so far: event and element
/// counts observed by the SAX handler, records hydrated through the record
/// plan versus records delivered to the consumer, input bytes, peak record
/// size, cumulative hydration time and wall time. Host bindings and profilers
/// can sample this between pulls or after the stream ends without changing
/// the streaming contract.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct XmlStreamMetrics {
    pub events: usize,
    pub elements: usize,
    pub records_hydrated: usize,
    pub records_delivered: usize,
    pub input_bytes: usize,
    pub peak_record_bytes: usize,
    pub hydrate_nanos: u64,
    pub elapsed_nanos: u64,
}

impl XmlStreamMetrics {
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).expect("xml stream metrics serialize")
    }
}

/// Per-run measurement hooks for an XML record writer.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct XmlWriteMetrics {
    pub records: usize,
    pub output_bytes: usize,
    pub emit_nanos: u64,
    pub serialize_nanos: u64,
    pub elapsed_nanos: u64,
}

impl XmlWriteMetrics {
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).expect("xml write metrics serialize")
    }
}

/// Document options for standalone record emission.
///
/// The defaults reproduce the batch plan lane's compact record bytes: no XML
/// declaration, short empty elements and no indentation. The engine serializer
/// owns escaping, namespace declarations and indentation; nothing is rendered
/// as XML strings in this crate.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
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

// ---- SAX event handler contract ------------------------------------------

/// Common event surface implemented by the record state machine and the
/// generic event stream state. The engine callbacks dispatch through these
/// methods under a panic guard.
trait SaxEventHandler {
    fn start_document(&mut self) {}
    fn end_document(&mut self) {}
    fn start_element(&mut self, name: &str, attrs: &[(String, String)]);
    fn end_element(&mut self, name: &str);
    fn characters(&mut self, text: &str);
    fn cdata(&mut self, text: &str);
    fn comment(&mut self, text: &str);
    fn processing_instruction(&mut self, target: &str, data: &str);
    fn start_prefix_mapping(&mut self, prefix: &str, uri: &str);
    fn sax_error(&mut self, message: String);
    fn take_error(&mut self) -> Option<StreamError>;
    fn take_sax_error(&mut self) -> Option<String>;
    fn take_panic(&mut self) -> Option<Box<dyn Any + Send>>;
    fn set_panic(&mut self, payload: Box<dyn Any + Send>);
    fn has_root(&self) -> bool;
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
    events: usize,
    elements: usize,
    hydrated_records: usize,
    hydrate_nanos: u64,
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
            events: 0,
            elements: 0,
            hydrated_records: 0,
            hydrate_nanos: 0,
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
        let hydrate_started = std::time::Instant::now();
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
        let hydrate_nanos = hydrate_started.elapsed().as_nanos().min(u64::MAX as u128) as u64;
        self.hydrate_nanos = self.hydrate_nanos.saturating_add(hydrate_nanos);
        self.hydrated_records += 1;
        if self.delivery.counts_on_hydrate() {
            self.run.record_delivered();
        } else {
            self.run.record_accepted();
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

impl<D: RecordDelivery> SaxEventHandler for RecordState<'_, D> {
    fn start_document(&mut self) {
        self.events += 1;
    }

    fn end_document(&mut self) {
        self.events += 1;
    }

    fn start_element(&mut self, name: &str, attrs: &[(String, String)]) {
        self.events += 1;
        self.elements += 1;
        self.on_start(name, attrs);
    }

    fn end_element(&mut self, name: &str) {
        self.events += 1;
        self.on_end(name);
    }

    fn characters(&mut self, text: &str) {
        self.events += 1;
        self.on_text(text, false);
    }

    fn cdata(&mut self, text: &str) {
        self.events += 1;
        self.on_text(text, true);
    }

    fn comment(&mut self, text: &str) {
        self.events += 1;
        self.on_comment(text);
    }

    fn processing_instruction(&mut self, target: &str, data: &str) {
        self.events += 1;
        self.on_pi(target, data);
    }

    fn start_prefix_mapping(&mut self, prefix: &str, uri: &str) {
        self.events += 1;
        self.on_start_prefix(prefix, uri);
    }

    fn sax_error(&mut self, message: String) {
        self.sax_error = Some(message);
    }

    fn take_error(&mut self) -> Option<StreamError> {
        self.error.take()
    }

    fn take_sax_error(&mut self) -> Option<String> {
        self.sax_error.take()
    }

    fn take_panic(&mut self) -> Option<Box<dyn Any + Send>> {
        self.panic.take()
    }

    fn set_panic(&mut self, payload: Box<dyn Any + Send>) {
        self.panic = Some(payload);
        self.stop = true;
        self.building.clear();
    }

    fn has_root(&self) -> bool {
        self.root_seen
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

/// Run a state callback under `catch_unwind`; a panic is stored in the state
/// and resumed by `SaxDriver::feed` after the engine returns, so no panic
/// unwinds across the C boundary.
fn run_callback<H: SaxEventHandler>(state: &RefCell<H>, callback: impl FnOnce(&mut H)) {
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        callback(&mut state.borrow_mut());
    }));
    if let Err(payload) = result {
        if let Ok(mut guard) = state.try_borrow_mut() {
            guard.set_panic(payload);
        }
    }
}

unsafe extern "C" fn tr_start_document<H: SaxEventHandler>(data: *mut c_void) {
    let state = unsafe { &*(data as *const RefCell<H>) };
    run_callback(state, SaxEventHandler::start_document);
}

unsafe extern "C" fn tr_end_document<H: SaxEventHandler>(data: *mut c_void) {
    let state = unsafe { &*(data as *const RefCell<H>) };
    run_callback(state, SaxEventHandler::end_document);
}

unsafe extern "C" fn tr_start_element<H: SaxEventHandler>(
    data: *mut c_void,
    name: *const c_char,
    attrs: *const *const c_char,
) {
    // SAFETY: `data` is the Rc-backed RefCell pointer registered with the
    // parser, which outlives the parse call.
    let state = unsafe { &*(data as *const RefCell<H>) };
    let name = unsafe { cstr_to_string(name) };
    let attrs = unsafe { sax_attributes(attrs) };
    run_callback(state, |handler| handler.start_element(&name, &attrs));
}

unsafe extern "C" fn tr_end_element<H: SaxEventHandler>(data: *mut c_void, name: *const c_char) {
    let state = unsafe { &*(data as *const RefCell<H>) };
    let name = unsafe { cstr_to_string(name) };
    run_callback(state, |handler| handler.end_element(&name));
}

unsafe extern "C" fn tr_characters<H: SaxEventHandler>(
    data: *mut c_void,
    text: *const c_char,
    len: usize,
) {
    if text.is_null() || len == 0 {
        return;
    }
    let state = unsafe { &*(data as *const RefCell<H>) };
    // SAFETY: the engine provides `len` readable bytes for this callback.
    let bytes = unsafe { std::slice::from_raw_parts(text as *const u8, len) };
    let text = String::from_utf8_lossy(bytes).into_owned();
    run_callback(state, |handler| handler.characters(&text));
}

unsafe extern "C" fn tr_cdata<H: SaxEventHandler>(data: *mut c_void, text: *const c_char) {
    let state = unsafe { &*(data as *const RefCell<H>) };
    let text = unsafe { cstr_to_string(text) };
    run_callback(state, |handler| handler.cdata(&text));
}

unsafe extern "C" fn tr_comment<H: SaxEventHandler>(data: *mut c_void, text: *const c_char) {
    let state = unsafe { &*(data as *const RefCell<H>) };
    let text = unsafe { cstr_to_string(text) };
    run_callback(state, |handler| handler.comment(&text));
}

unsafe extern "C" fn tr_pi<H: SaxEventHandler>(
    data: *mut c_void,
    target: *const c_char,
    data_text: *const c_char,
) {
    let state = unsafe { &*(data as *const RefCell<H>) };
    let target = unsafe { cstr_to_string(target) };
    let data_text = unsafe { cstr_to_string(data_text) };
    run_callback(state, |handler| {
        handler.processing_instruction(&target, &data_text)
    });
}

unsafe extern "C" fn tr_start_prefix_mapping<H: SaxEventHandler>(
    data: *mut c_void,
    prefix: *const c_char,
    uri: *const c_char,
) {
    let state = unsafe { &*(data as *const RefCell<H>) };
    let prefix = unsafe { cstr_to_string(prefix) };
    let uri = unsafe { cstr_to_string(uri) };
    run_callback(state, |handler| handler.start_prefix_mapping(&prefix, &uri));
}

unsafe extern "C" fn tr_error<H: SaxEventHandler>(
    data: *mut c_void,
    message: *const c_char,
    line: std::os::raw::c_int,
    column: std::os::raw::c_int,
) {
    let state = unsafe { &*(data as *const RefCell<H>) };
    let message = unsafe { cstr_to_string(message) };
    let message = format!("{message} (line {line}, column {column})");
    run_callback(state, |handler| handler.sax_error(message));
}

// ---- SAX driver -----------------------------------------------------------

/// Owns the engine chunk-feed parser and its callback table for the lifetime
/// of the parse. Drop frees the parser before the handler table drops.
struct SaxDriver<H: SaxEventHandler> {
    state: Rc<RefCell<H>>,
    _handler: Box<LeptrisSaxHandler>,
    parser: *mut RawSaxParser,
}

impl<H: SaxEventHandler> SaxDriver<H> {
    fn new(state: Rc<RefCell<H>>) -> Result<Self, StreamError> {
        let mut handler = Box::new(LeptrisSaxHandler::empty());
        handler.start_document = Some(tr_start_document::<H>);
        handler.end_document = Some(tr_end_document::<H>);
        handler.start_element = Some(tr_start_element::<H>);
        handler.end_element = Some(tr_end_element::<H>);
        handler.characters = Some(tr_characters::<H>);
        handler.cdata = Some(tr_cdata::<H>);
        handler.comment = Some(tr_comment::<H>);
        handler.processing_instruction = Some(tr_pi::<H>);
        handler.start_prefix_mapping = Some(tr_start_prefix_mapping::<H>);
        handler.error = Some(tr_error::<H>);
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
            engine::leptris_sax_parser_feed(self.parser, pointer, chunk.len(), i32::from(is_final))
        };
        let mut state = self.state.borrow_mut();
        if let Some(payload) = state.take_panic() {
            drop(state);
            std::panic::resume_unwind(payload);
        }
        if let Some(error) = state.take_error() {
            return Err(error);
        }
        if status != 0 {
            let detail = state
                .take_sax_error()
                .unwrap_or_else(|| format!("leptris sax parser status {status}"));
            return Err(StreamError::InvalidInput {
                detail: format!("xml parse failed: {detail}"),
            });
        }
        if let Some(detail) = state.take_sax_error() {
            return Err(StreamError::InvalidInput {
                detail: format!("xml parse failed: {detail}"),
            });
        }
        Ok(())
    }

    /// Confirm the document had a root element once the final chunk is fed.
    fn finish_check(&self) -> Result<(), StreamError> {
        let state = self.state.borrow();
        if state.has_root() {
            Ok(())
        } else {
            Err(StreamError::InvalidInput {
                detail: "xml document has no root element".into(),
            })
        }
    }
}

impl<H: SaxEventHandler> Drop for SaxDriver<H> {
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
        if state.borrow().stop {
            break;
        }
        state.borrow().run.check_control()?;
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
    driver: SaxDriver<RecordState<'a, QueueDelivery>>,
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
        state.run.record_popped();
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

    /// Measurement snapshot for this record stream: SAX event/element counts,
    /// records hydrated versus delivered, hydration time and elapsed time.
    pub fn metrics(&self) -> XmlStreamMetrics {
        let state = self.state.borrow();
        let stats = state.run.stats();
        XmlStreamMetrics {
            events: state.events,
            elements: state.elements,
            records_hydrated: state.hydrated_records,
            records_delivered: stats.records,
            input_bytes: stats.input_bytes,
            peak_record_bytes: stats.peak_record_bytes,
            hydrate_nanos: state.hydrate_nanos,
            elapsed_nanos: state.run.elapsed_nanos(),
        }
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
    emit_nanos: u64,
    serialize_nanos: u64,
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
        emit_nanos: 0,
        serialize_nanos: 0,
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
        let emit_started = Instant::now();
        let neutral = self
            .executor
            .emit(self.graph, &self.spec.record_plan, document)
            .map_err(StreamError::Execution)?;
        let xml = XmlDocument::from_value(&neutral).map_err(StreamError::Execution)?;
        self.emit_nanos = self.emit_nanos.saturating_add(nanos_since(emit_started));
        let serialize_started = Instant::now();
        let bytes = engine::serialize_document_with(&xml, &self.emit_options)
            .map_err(StreamError::Execution)?;
        self.serialize_nanos = self
            .serialize_nanos
            .saturating_add(nanos_since(serialize_started));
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

    /// Measurement snapshot for this writer: records, output bytes, model
    /// emission time, engine serialization time and elapsed time.
    pub fn metrics(&self) -> XmlWriteMetrics {
        let stats = self.state.stats();
        XmlWriteMetrics {
            records: self.written,
            output_bytes: stats.output_bytes,
            emit_nanos: self.emit_nanos,
            serialize_nanos: self.serialize_nanos,
            elapsed_nanos: self.state.elapsed_nanos(),
        }
    }
}

fn nanos_since(started: Instant) -> u64 {
    started.elapsed().as_nanos().min(u64::MAX as u128) as u64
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

// ---- Generic XML event stream --------------------------------------------

/// One SAX event in document order.
///
/// `StartElement` carries the wire element name, non-namespace attributes as
/// `(qualified name, value)` pairs and the namespace declarations in scope on
/// that element; text, CDATA, comments and processing instructions map to
/// their own variants. Events are owned values so each can be dropped as soon
/// as the consumer has handled it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum XmlEvent {
    StartDocument,
    EndDocument,
    StartElement {
        name: String,
        attributes: Vec<(String, String)>,
        namespaces: Vec<XmlNamespaceDecl>,
    },
    EndElement {
        name: String,
    },
    Text(String),
    CData(String),
    Comment(String),
    ProcessingInstruction {
        target: String,
        data: String,
    },
}

/// Counters and timings for an XML event stream, serializable for host
/// bindings and profiling reports.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct XmlEventStats {
    /// Events handed to the consumer.
    pub events: usize,
    pub start_elements: usize,
    pub end_elements: usize,
    pub text_events: usize,
    pub cdata_events: usize,
    pub comment_events: usize,
    pub processing_instruction_events: usize,
    pub input_bytes: usize,
    pub chunks: usize,
    pub max_depth: usize,
    /// Largest single event payload observed (bytes of names, attributes,
    /// namespace declarations, text or PI content).
    pub peak_event_bytes: usize,
    pub elapsed_ms: u64,
    pub stopped: bool,
}

impl XmlEventStats {
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).expect("xml event stats serialize")
    }
}

trait EventDelivery {
    fn deliver(&mut self, event: XmlEvent) -> Result<Flow, StreamError>;
    fn pop_queued(&mut self) -> Option<XmlEvent> {
        None
    }
    fn has_queued(&self) -> bool {
        false
    }
    fn counts_on_emit(&self) -> bool {
        true
    }
}

struct EventSink<F>(F);

impl<F> EventDelivery for EventSink<F>
where
    F: FnMut(XmlEvent) -> Result<Flow, StreamError>,
{
    fn deliver(&mut self, event: XmlEvent) -> Result<Flow, StreamError> {
        (self.0)(event)
    }
}

struct EventQueue {
    queue: VecDeque<XmlEvent>,
}

impl EventQueue {
    fn new() -> Self {
        Self {
            queue: VecDeque::new(),
        }
    }
}

impl EventDelivery for EventQueue {
    fn deliver(&mut self, event: XmlEvent) -> Result<Flow, StreamError> {
        self.queue.push_back(event);
        Ok(Flow::Continue)
    }

    fn pop_queued(&mut self) -> Option<XmlEvent> {
        self.queue.pop_front()
    }

    fn has_queued(&self) -> bool {
        !self.queue.is_empty()
    }

    fn counts_on_emit(&self) -> bool {
        false
    }
}

struct EventState<D: EventDelivery> {
    run: RunState,
    delivery: D,
    pending: Vec<XmlNamespaceDecl>,
    depth: usize,
    max_depth: usize,
    root_seen: bool,
    events_accepted: usize,
    stats: XmlEventStats,
    stop: bool,
    stopped_by_sink: bool,
    error: Option<StreamError>,
    sax_error: Option<String>,
    panic: Option<Box<dyn Any + Send>>,
}

impl<D: EventDelivery> EventState<D> {
    fn new(run: RunState, delivery: D) -> Self {
        Self {
            run,
            delivery,
            pending: Vec::new(),
            depth: 0,
            max_depth: 0,
            root_seen: false,
            events_accepted: 0,
            stats: XmlEventStats::default(),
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
    }

    fn note_chunk(&mut self) {
        self.stats.chunks += 1;
    }

    fn count_delivered_event(&mut self, event: &XmlEvent) {
        self.stats.events += 1;
        match event {
            XmlEvent::StartDocument | XmlEvent::EndDocument => {}
            XmlEvent::StartElement { .. } => self.stats.start_elements += 1,
            XmlEvent::EndElement { .. } => self.stats.end_elements += 1,
            XmlEvent::Text(_) => self.stats.text_events += 1,
            XmlEvent::CData(_) => self.stats.cdata_events += 1,
            XmlEvent::Comment(_) => self.stats.comment_events += 1,
            XmlEvent::ProcessingInstruction { .. } => self.stats.processing_instruction_events += 1,
        }
    }

    fn emit(&mut self, event: XmlEvent, event_bytes: usize) {
        if self.stop {
            return;
        }
        if let Err(error) = self.run.check_control() {
            self.fail(error);
            return;
        }
        if let Some(limit) = self.run.options().max_records {
            if self.events_accepted >= limit {
                self.fail(StreamError::RecordLimit { limit });
                return;
            }
        }
        if let Some(limit) = self.run.options().max_record_bytes {
            if event_bytes > limit {
                self.fail(StreamError::RecordTooLarge {
                    limit,
                    observed: event_bytes,
                });
                return;
            }
        }
        if event_bytes > self.stats.peak_event_bytes {
            self.stats.peak_event_bytes = event_bytes;
        }
        self.events_accepted += 1;
        if self.delivery.counts_on_emit() {
            self.count_delivered_event(&event);
        }
        match self.delivery.deliver(event) {
            Ok(Flow::Continue) => {}
            Ok(Flow::Stop) => {
                self.stopped_by_sink = true;
                self.stop = true;
            }
            Err(error) => self.fail(error),
        }
    }

    fn state_stats(&self) -> XmlEventStats {
        let mut stats = self.stats.clone();
        let run = self.run.stats();
        stats.input_bytes = run.input_bytes;
        stats.elapsed_ms = run.elapsed_ms;
        stats.max_depth = self.max_depth;
        stats.stopped = self.stopped_by_sink;
        stats
    }

    fn on_start_document(&mut self) {
        self.emit(XmlEvent::StartDocument, 0);
    }

    fn on_end_document(&mut self) {
        self.emit(XmlEvent::EndDocument, 0);
    }

    fn on_start_element(&mut self, name: &str, attrs: &[(String, String)]) {
        if self.stop {
            return;
        }
        let mut namespaces = std::mem::take(&mut self.pending);
        let mut attributes = Vec::with_capacity(attrs.len());
        for (attr_name, value) in attrs {
            if attr_name == "xmlns" {
                if !namespaces.iter().any(|decl| decl.prefix.is_none()) {
                    namespaces.push(XmlNamespaceDecl {
                        prefix: None,
                        uri: value.clone(),
                    });
                }
            } else if let Some(prefix) = attr_name.strip_prefix("xmlns:") {
                if !namespaces
                    .iter()
                    .any(|decl| decl.prefix.as_deref() == Some(prefix))
                {
                    namespaces.push(XmlNamespaceDecl {
                        prefix: Some(prefix.to_owned()),
                        uri: value.clone(),
                    });
                }
            } else {
                attributes.push((attr_name.clone(), value.clone()));
            }
        }
        self.depth += 1;
        if self.depth > self.max_depth {
            self.max_depth = self.depth;
        }
        self.root_seen = true;
        let event_bytes = name.len()
            + attributes
                .iter()
                .map(|(key, value)| key.len() + value.len())
                .sum::<usize>()
            + namespaces
                .iter()
                .map(|decl| decl.prefix.as_ref().map_or(0, String::len) + decl.uri.len())
                .sum::<usize>();
        self.emit(
            XmlEvent::StartElement {
                name: name.to_owned(),
                attributes,
                namespaces,
            },
            event_bytes,
        );
    }

    fn on_end_element(&mut self, name: &str) {
        if self.stop {
            return;
        }
        self.depth = self.depth.saturating_sub(1);
        self.emit(
            XmlEvent::EndElement {
                name: name.to_owned(),
            },
            name.len(),
        );
    }

    fn on_characters(&mut self, text: &str) {
        self.emit(XmlEvent::Text(text.to_owned()), text.len());
    }

    fn on_cdata(&mut self, text: &str) {
        self.emit(XmlEvent::CData(text.to_owned()), text.len());
    }

    fn on_comment(&mut self, text: &str) {
        self.emit(XmlEvent::Comment(text.to_owned()), text.len());
    }

    fn on_processing_instruction(&mut self, target: &str, data: &str) {
        self.emit(
            XmlEvent::ProcessingInstruction {
                target: target.to_owned(),
                data: data.to_owned(),
            },
            target.len() + data.len(),
        );
    }

    fn on_start_prefix_mapping(&mut self, prefix: &str, uri: &str) {
        if self.stop {
            return;
        }
        self.pending.push(XmlNamespaceDecl {
            prefix: (!prefix.is_empty()).then(|| prefix.to_owned()),
            uri: uri.to_owned(),
        });
    }
}

impl<D: EventDelivery> SaxEventHandler for EventState<D> {
    fn start_document(&mut self) {
        self.on_start_document();
    }

    fn end_document(&mut self) {
        self.on_end_document();
    }

    fn start_element(&mut self, name: &str, attrs: &[(String, String)]) {
        self.on_start_element(name, attrs);
    }

    fn end_element(&mut self, name: &str) {
        self.on_end_element(name);
    }

    fn characters(&mut self, text: &str) {
        self.on_characters(text);
    }

    fn cdata(&mut self, text: &str) {
        self.on_cdata(text);
    }

    fn comment(&mut self, text: &str) {
        self.on_comment(text);
    }

    fn processing_instruction(&mut self, target: &str, data: &str) {
        self.on_processing_instruction(target, data);
    }

    fn start_prefix_mapping(&mut self, prefix: &str, uri: &str) {
        self.on_start_prefix_mapping(prefix, uri);
    }

    fn sax_error(&mut self, message: String) {
        self.sax_error = Some(message);
    }

    fn take_error(&mut self) -> Option<StreamError> {
        self.error.take()
    }

    fn take_sax_error(&mut self) -> Option<String> {
        self.sax_error.take()
    }

    fn take_panic(&mut self) -> Option<Box<dyn Any + Send>> {
        self.panic.take()
    }

    fn set_panic(&mut self, payload: Box<dyn Any + Send>) {
        self.panic = Some(payload);
        self.stop = true;
    }

    fn has_root(&self) -> bool {
        self.root_seen
    }
}

/// Visit a generic XML document from any [`Read`] as a stream of
/// [`XmlEvent`]s in document order without a plan or record shape.
///
/// This is the event-level hook for host layers such as Metanorma::Document
/// and MXG: the consumer receives start/end elements (with attributes and
/// namespace declarations), text, CDATA, comments, processing instructions and
/// document boundaries, and controls the pace through [`Flow::Stop`] or an
/// error. The same `StreamOptions` bounds, cancellation token and
/// [`XmlEventStats`] counters (events, elements, text/CDATA/comment/PI counts,
/// input bytes, chunks, maximum depth, peak event bytes, elapsed time) apply.
/// `max_records` bounds delivered events and `max_record_bytes` bounds a single
/// event payload. Memory stays bounded by the 16 KiB input chunk and the
/// current event.
pub fn visit_xml_events<R: Read, F>(
    mut source: R,
    options: StreamOptions,
    sink: F,
) -> Result<XmlEventStats, StreamError>
where
    F: FnMut(XmlEvent) -> Result<Flow, StreamError>,
{
    let state = Rc::new(RefCell::new(EventState::new(
        RunState::new(options),
        EventSink(sink),
    )));
    let mut driver = SaxDriver::new(Rc::clone(&state))?;
    let mut buffer = vec![0u8; XML_CHUNK_BYTES];
    loop {
        if state.borrow().stop {
            break;
        }
        state.borrow().run.check_control()?;
        let read = source.read(&mut buffer).map_err(|error| StreamError::Io {
            detail: error.to_string(),
        })?;
        {
            let mut guard = state.borrow_mut();
            guard.run.add_input_bytes(read)?;
            if read > 0 {
                guard.note_chunk();
            }
        }
        let is_final = read == 0;
        driver.feed(&buffer[..read], is_final)?;
        if is_final {
            break;
        }
    }
    let stopped_by_sink = state.borrow().stopped_by_sink;
    if !stopped_by_sink {
        driver.finish_check()?;
    }
    let stats = state.borrow().state_stats();
    Ok(stats)
}

/// Pull-based XML event reader over any [`Read`].
///
/// Yields [`XmlEvent`]s in document order one at a time with the same bounded
/// chunk memory envelope as [`XmlRecordReader`], without requiring a plan.
/// `next_event` returns `None` after a clean end (or after a terminal error was
/// returned); `stats()` reports the [`XmlEventStats`] counters accumulated so
/// far.
pub struct XmlEventReader<R: Read> {
    state: Rc<RefCell<EventState<EventQueue>>>,
    driver: SaxDriver<EventState<EventQueue>>,
    reader: R,
    buffer: Vec<u8>,
    pending_error: Option<StreamError>,
    final_sent: bool,
    done: bool,
}

/// Open a bounded XML event stream over `reader`.
pub fn xml_event_reader<R: Read>(
    reader: R,
    options: StreamOptions,
) -> Result<XmlEventReader<R>, StreamError> {
    let state = Rc::new(RefCell::new(EventState::new(
        RunState::new(options),
        EventQueue::new(),
    )));
    let driver = SaxDriver::new(Rc::clone(&state))?;
    Ok(XmlEventReader {
        state,
        driver,
        reader,
        buffer: vec![0u8; XML_CHUNK_BYTES],
        pending_error: None,
        final_sent: false,
        done: false,
    })
}

impl<R: Read> XmlEventReader<R> {
    fn has_queued(&self) -> bool {
        self.state.borrow().delivery.has_queued()
    }

    fn pop_queued(&self) -> Option<XmlEvent> {
        let mut state = self.state.borrow_mut();
        let event = state.delivery.pop_queued()?;
        state.count_delivered_event(&event);
        Some(event)
    }

    fn advance(&mut self) -> Result<Option<XmlEvent>, StreamError> {
        loop {
            if let Err(error) = self.state.borrow().run.check_control() {
                self.final_sent = true;
                return Err(error);
            }
            if let Some(event) = self.pop_queued() {
                return Ok(Some(event));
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
            {
                let mut state = self.state.borrow_mut();
                if let Err(error) = state.run.add_input_bytes(count) {
                    self.buffer = buffer;
                    self.final_sent = true;
                    return Err(error);
                }
                if count > 0 {
                    state.note_chunk();
                }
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

    /// Pull the next event in document order.
    pub fn next_event(&mut self) -> Option<Result<XmlEvent, StreamError>> {
        if self.done {
            return None;
        }
        match self.advance() {
            Ok(Some(event)) => Some(Ok(event)),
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

    /// Counters accumulated so far.
    pub fn stats(&self) -> XmlEventStats {
        self.state.borrow().state_stats()
    }
}

impl<R: Read> Iterator for XmlEventReader<R> {
    type Item = Result<XmlEvent, StreamError>;

    fn next(&mut self) -> Option<Self::Item> {
        self.next_event()
    }
}
