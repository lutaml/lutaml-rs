//! Record-at-a-time XML streaming over the leptris SAX parser.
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
//! delivered to the sink and dropped before the next record is built. The
//! record subtree's complement (unmodeled XML content inside the record) is
//! preserved by the record plan exactly as in the batch lane. Inherited
//! namespace prefixes resolve through the SAX scope stack and travel on the
//! resolved record element, so a record hydrates identically to the same
//! element inside a standalone document.
//!
//! # Engine limit, stated honestly
//!
//! `leptris::sax::parse` takes a contiguous `&[u8]` (the C engine also has a
//! chunk-feed SAX parser, which the Rust binding does not wrap yet), so the
//! caller supplies the whole document bytes. The neutral XML tree and hydrated
//! models are record-bounded; the input slice is the one whole-document
//! allocation. The SAX parse cannot be aborted from a callback, so a bound or
//! cancellation stops building and delivering records (bounding memory) and
//! returns the error after the parse call unwinds; the parse itself runs to
//! completion.
//!
//! # Refused shapes (named clauses)
//!
//! - `stream.xml.unsupported-root-content`: root attributes, mixed root text
//!   and non-record root sibling elements (including container paths such as
//!   `<items><record/></items>`) have no per-record representation.
//! - `stream.xml.wrapper-emit`: wrapper-framed emission requires assembling
//!   one whole document tree, which the leptris serializer does not do
//!   incrementally. Records emit as standalone XML documents.

use super::{check_plan, Flow, RunState, StreamError, StreamOptions, StreamStats};
use crate::capability;
use crate::executor::xml::{
    XmlAttribute, XmlDocument, XmlElement, XmlName, XmlNamespaceDecl, XmlNode,
};
use crate::executor::{Executor, HydratedDocument};
use crate::plan::{PlanFormat, PlanGraph};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::io::Write;
use std::rc::Rc;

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
}

/// How an XML record writer frames its records.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum XmlEmitFraming {
    /// Each record is written as a complete standalone XML document (no XML
    /// declaration), separated by a single `\n`.
    Records,
    /// A wrapper root element surrounding all records (one XML document).
    /// Refused with `stream.xml.wrapper-emit`: the engine serializer emits one
    /// complete tree at a time and wrapper assembly would be whole-document
    /// concatenation.
    Wrapper(XmlWrapperSpec),
}

/// The wrapper root metadata of a refused [`XmlEmitFraming::Wrapper`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct XmlWrapperSpec {
    pub root_element: String,
    pub root_namespace: Option<String>,
}

fn validate_spec(
    executor: &Executor,
    graph: &PlanGraph,
    spec: &XmlStreamSpec,
) -> Result<(), StreamError> {
    check_plan(
        executor,
        graph,
        &spec.record_plan,
        PlanFormat::Xml,
        crate::host::HostDirection::Read,
    )?;
    let plan = graph.plan(&spec.record_plan).ok_or_else(|| {
        StreamError::Execution(crate::executor::ExecutionError::UnknownPlan {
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

struct RecordState<'a, F> {
    executor: &'a Executor,
    graph: &'a PlanGraph,
    spec: &'a XmlStreamSpec,
    run: RunState,
    sink: F,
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
}

impl<'a, F> RecordState<'a, F>
where
    F: FnMut(HydratedDocument) -> Result<Flow, StreamError>,
{
    fn new(
        executor: &'a Executor,
        graph: &'a PlanGraph,
        spec: &'a XmlStreamSpec,
        run: RunState,
        sink: F,
    ) -> Self {
        Self {
            executor,
            graph,
            spec,
            run,
            sink,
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
        self.run.record_delivered();
        match (self.sink)(hydrated) {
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

/// Hydrate every record element of a wrapper-rooted XML document, delivering
/// each record to `sink` as soon as its closing tag is parsed.
///
/// The sink is the backpressure point: returning [`Flow::Stop`] stops building
/// and delivering further records (`stats.stopped == true`), and returning an
/// error stops the stream with that error.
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
    validate_spec(executor, graph, spec)?;
    let mut run = RunState::new(options);
    run.set_input_bytes(input.len())?;
    let state = Rc::new(RefCell::new(RecordState::new(
        executor, graph, spec, run, sink,
    )));

    let mut handler = leptris::sax::Handler::default();

    let start_state = Rc::clone(&state);
    handler.start_element = Some(Box::new(move |name, attrs| {
        start_state.borrow_mut().on_start(name, attrs);
    }));

    let end_state = Rc::clone(&state);
    handler.end_element = Some(Box::new(move |name| {
        end_state.borrow_mut().on_end(name);
    }));

    let text_state = Rc::clone(&state);
    handler.characters = Some(Box::new(move |text| {
        text_state.borrow_mut().on_text(text, false);
    }));

    let cdata_state = Rc::clone(&state);
    handler.cdata = Some(Box::new(move |text| {
        cdata_state.borrow_mut().on_text(text, true);
    }));

    let comment_state = Rc::clone(&state);
    handler.comment = Some(Box::new(move |text| {
        comment_state.borrow_mut().on_comment(text);
    }));

    let pi_state = Rc::clone(&state);
    handler.processing_instruction = Some(Box::new(move |target, data| {
        pi_state.borrow_mut().on_pi(target, data);
    }));

    let ns_state = Rc::clone(&state);
    handler.start_prefix_mapping = Some(Box::new(move |prefix, uri| {
        ns_state.borrow_mut().on_start_prefix(prefix, uri);
    }));

    let error_state = Rc::clone(&state);
    handler.error = Some(Box::new(move |message, line, column| {
        error_state.borrow_mut().sax_error =
            Some(format!("{message} (line {line}, column {column})"));
    }));

    let parse_result = leptris::sax::parse(input, &mut handler);
    drop(handler);
    let mut state = state.borrow_mut();
    if let Some(error) = state.error.take() {
        return Err(error);
    }
    let mut stats = state.run.stats();
    stats.stopped = state.stopped_by_sink;
    match parse_result {
        Ok(()) => {
            if !state.root_seen {
                return Err(StreamError::InvalidInput {
                    detail: "xml document has no root element".into(),
                });
            }
            Ok(stats)
        }
        Err(error) => {
            let detail = state.sax_error.take().unwrap_or_else(|| error.to_string());
            Err(StreamError::InvalidInput {
                detail: format!("xml parse failed: {detail}"),
            })
        }
    }
}

/// Incremental XML record writer: emits one hydrated record at a time as a
/// standalone XML document through the leptris serializer.
pub struct XmlRecordWriter<'a, W: Write> {
    executor: &'a Executor,
    graph: &'a PlanGraph,
    spec: &'a XmlStreamSpec,
    writer: W,
    state: RunState,
    written: usize,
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
    validate_spec(executor, graph, spec)?;
    if let XmlEmitFraming::Wrapper(_) = framing {
        return Err(StreamError::Refused {
            clause: &capability::STREAM_XML_WRAPPER_EMIT,
            detail: "wrapper-framed xml emission requires whole-document assembly; the leptris serializer emits one complete tree at a time; emit records standalone or use the batch lane".into(),
        });
    }
    Ok(XmlRecordWriter {
        executor,
        graph,
        spec,
        writer,
        state: RunState::new(options),
        written: 0,
    })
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
        let bytes =
            crate::lanes::leptris_lane::serialize_document(&xml).map_err(StreamError::Execution)?;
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

fn write_error(error: std::io::Error) -> StreamError {
    StreamError::Io {
        detail: error.to_string(),
    }
}
