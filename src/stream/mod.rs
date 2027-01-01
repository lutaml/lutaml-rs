//! Bounded-memory streaming over the plan executor.
//!
//! The batch stream lanes (`hydrate_stream_lane` / `emit_stream_lane`) hold
//! the whole input and every hydrated document in memory. This module exposes
//! record-at-a-time paths with explicit record/byte/time bounds, cooperative
//! cancellation, pull-based backpressure and named refusal clauses for shapes
//! that require whole-tree resolution.
//!
//! # Engine support envelope
//!
//! - **JSONL** streams byte-incrementally from any [`std::io::BufRead`]: one
//!   line is buffered, parsed, hydrated, delivered and dropped at a time, so
//!   retained memory is bounded by [`StreamOptions::max_record_bytes`] and not
//!   by the stream length.
//! - **YAMLS** streams document-at-a-time over the yeptris stream iterator
//!   (`yeptris_stream_iter_*`). The yeptris stream iterator is slice-based:
//!   the caller supplies the complete stream bytes and the engine frames each
//!   document in place; only the current document's tree is materialized and
//!   dropped. Retained heap memory is bounded by the largest document, not by
//!   the number of documents.
//! - **XML** streams repeated record elements through the safe leptris-rs
//!   chunk-feed SAX parser (`leptris::sax::SaxParser`, linked on native builds
//!   with `leptris` 1.10.41+; no separate `leptris` feature is required for
//!   streaming). The incremental reader pulls from any [`std::io::Read`] in
//!   bounded chunks, and each record subtree is built into the neutral XML
//!   tree one record at a time and dropped after hydration. Retained memory is
//!   bounded by the chunk plus the current record, never by the document
//!   length. Records emit as standalone XML documents through the safe
//!   `leptris::XmlWriter` streaming sink; wrapper-framed XML emission is
//!   refused with `stream.xml.wrapper-emit` (wrapper composition is not wired
//!   into the record writer).
//! - **Single-document JSON, YAML, TOML and Hash** plans have no record
//!   boundary and refuse with `stream.full-tree-required`.
//!
//! # Bounds and control
//!
//! [`StreamOptions`] carries `max_record_bytes`, `max_records`,
//! `max_total_bytes`, `max_duration` and an optional [`CancelToken`]. Bounds
//! are checked between records; a bound violation returns a [`StreamError`]
//! naming the limit and stops the stream. Backpressure is pull-based: readers
//! implement [`RecordStream`], so the consumer controls the pace, and push
//! sinks (the XML record callback and the stream writers) propagate sink
//! errors and stop requests back to the producer.

pub mod jsonl;
#[cfg(all(
    not(target_arch = "wasm32"),
    any(feature = "generator", feature = "runtime")
))]
pub mod xml;
#[cfg(feature = "yaml")]
pub mod yamls;

/// Whether the XML stream lane is compiled into this build.
///
/// The lane drives the libleptris chunk-feed SAX parser and engine serializer,
/// which native builds link through the `moxml` dependency (`generator` and
/// `runtime` features). WebAssembly builds do not link the engine and report
/// `stream.lane-unavailable` for XML streams.
pub const XML_STREAM_LANE_AVAILABLE: bool = cfg!(all(
    not(target_arch = "wasm32"),
    any(feature = "generator", feature = "runtime")
));

use crate::capability::{self, RefusalClause};
use crate::contracts::{ContractError, ErrorReason};
use crate::executor::{ExecutionError, Executor, HydratedDocument};
use crate::plan::{PlanFormat, PlanGraph};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// A cooperative cancellation token shared between a producer and its caller.
///
/// The stream checks the token between records and during bounded line reads.
/// Setting the flag from any thread stops the stream at the next check point
/// with [`StreamError::Cancelled`].
#[derive(Clone, Debug, Default)]
pub struct CancelToken {
    flag: Arc<AtomicBool>,
}

impl CancelToken {
    pub fn new() -> Self {
        Self::default()
    }

    /// Request cancellation.
    pub fn cancel(&self) {
        self.flag.store(true, Ordering::SeqCst);
    }

    /// Whether cancellation has been requested.
    pub fn is_cancelled(&self) -> bool {
        self.flag.load(Ordering::SeqCst)
    }
}

/// Explicit bounds and cancellation controls shared by every stream path.
///
/// All fields default to unlimited / no token. Every limit is opt-in so a
/// caller states the ceiling its workload needs.
#[derive(Clone, Debug, Default)]
pub struct StreamOptions {
    /// Maximum bytes retained for one record: the JSONL line bytes, the
    /// YAMLS document slice bytes, the XML record subtree size estimate, or
    /// the emitted record bytes of a writer.
    pub max_record_bytes: Option<usize>,
    /// Maximum records delivered or written in one run. Encountering one more
    /// record fails with [`StreamError::RecordLimit`].
    pub max_records: Option<usize>,
    /// Maximum cumulative input bytes: bytes read from a JSONL or XML record
    /// reader (enforced as chunks arrive), or the supplied input slice length
    /// for YAMLS and the slice-based XML push path.
    pub max_total_bytes: Option<usize>,
    /// Wall-clock bound checked between records.
    pub max_duration: Option<Duration>,
    /// Cooperative cancellation token checked between records.
    pub cancel: Option<CancelToken>,
}

impl StreamOptions {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_max_record_bytes(mut self, limit: usize) -> Self {
        self.max_record_bytes = Some(limit);
        self
    }

    pub fn with_max_records(mut self, limit: usize) -> Self {
        self.max_records = Some(limit);
        self
    }

    pub fn with_max_total_bytes(mut self, limit: usize) -> Self {
        self.max_total_bytes = Some(limit);
        self
    }

    pub fn with_max_duration(mut self, limit: Duration) -> Self {
        self.max_duration = Some(limit);
        self
    }

    pub fn with_cancel(mut self, token: CancelToken) -> Self {
        self.cancel = Some(token);
        self
    }

    /// Project to the JSON wire shape shared with host bindings.
    pub fn to_wire(&self) -> StreamOptionsWire {
        StreamOptionsWire {
            max_record_bytes: self.max_record_bytes,
            max_records: self.max_records,
            max_total_bytes: self.max_total_bytes,
            max_duration_ms: self
                .max_duration
                .map(|limit| u64::try_from(limit.as_millis()).unwrap_or(u64::MAX)),
        }
    }

    /// Parse the JSON wire shape host bindings pass across the boundary.
    /// An empty string selects the defaults (unbounded).
    pub fn from_json(input: &str) -> Result<Self, StreamError> {
        if input.trim().is_empty() {
            return Ok(Self::default());
        }
        let wire: StreamOptionsWire =
            serde_json::from_str(input).map_err(|error| StreamError::InvalidInput {
                detail: format!("invalid stream options: {error}"),
            })?;
        Ok(wire.into_options())
    }
}

/// The JSON wire shape of [`StreamOptions`] (cancellation is host-local and
/// does not cross the wire; a bound is used for cooperative stops there).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StreamOptionsWire {
    pub max_record_bytes: Option<usize>,
    pub max_records: Option<usize>,
    pub max_total_bytes: Option<usize>,
    pub max_duration_ms: Option<u64>,
}

impl StreamOptionsWire {
    pub fn into_options(self) -> StreamOptions {
        StreamOptions {
            max_record_bytes: self.max_record_bytes,
            max_records: self.max_records,
            max_total_bytes: self.max_total_bytes,
            max_duration: self.max_duration_ms.map(Duration::from_millis),
            cancel: None,
        }
    }
}

/// Per-run stream counters. `elapsed_ms` is measured when [`stats`] is read.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StreamStats {
    /// Valid records hydrated or written.
    pub records: usize,
    /// Malformed records skipped with a warning (JSONL lines, YAMLS documents).
    pub skipped: usize,
    /// Input bytes consumed (reader bytes for JSONL, slice length otherwise).
    pub input_bytes: usize,
    /// Emitted bytes written by a stream writer.
    pub output_bytes: usize,
    /// Largest retained record size observed (input or emitted bytes).
    pub peak_record_bytes: usize,
    /// Wall-clock time spent so far.
    pub elapsed_ms: u64,
    /// True when the consumer stopped the stream early (`Flow::Stop`).
    pub stopped: bool,
}

impl StreamStats {
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).expect("stream stats serialize")
    }
}

/// Backpressure control returned by a push sink.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flow {
    /// Accept more records.
    Continue,
    /// Stop delivering records; the stream returns its stats with
    /// `stopped: true`.
    Stop,
}

/// A pull-based record stream.
pub trait RecordStream {
    /// Pull the next hydrated record. `None` marks a clean end of stream (or
    /// that a terminal error was already returned); after `Some(Err(_))` the
    /// stream is fused and returns `None`.
    fn next_record(&mut self) -> Option<Result<HydratedDocument, StreamError>>;

    /// Counters accumulated so far.
    fn stats(&self) -> StreamStats;
}

/// Drain a record stream into a push sink with backpressure.
///
/// The sink controls delivery: returning [`Flow::Stop`] ends the loop, and
/// returning an error stops the stream and propagates that error. Records are
/// dropped as soon as the sink returns, so retained memory stays bounded by
/// one record.
pub fn pump<S, F>(stream: &mut S, mut sink: F) -> Result<StreamStats, StreamError>
where
    S: RecordStream,
    F: FnMut(HydratedDocument) -> Result<Flow, StreamError>,
{
    let mut stopped = false;
    while let Some(record) = stream.next_record() {
        let document = record?;
        if sink(document)? == Flow::Stop {
            stopped = true;
            break;
        }
    }
    let mut stats = stream.stats();
    if stopped {
        stats.stopped = true;
    }
    Ok(stats)
}

/// A bounded-memory streaming failure.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StreamError {
    /// Plan execution failed for a record.
    Execution(ExecutionError),
    /// The requested shape has no streaming representation; the attached
    /// clause is a stable named refusal clause.
    Refused {
        clause: &'static RefusalClause,
        detail: String,
    },
    /// The format's native streaming lane is not compiled into this build.
    LaneUnavailable {
        format: PlanFormat,
        lane: &'static str,
    },
    /// The plan format is not the stream format the reader or writer expects.
    PlanFormat {
        plan_id: String,
        expected: PlanFormat,
        found: PlanFormat,
    },
    /// Invalid stream configuration (missing record element, plan root
    /// mismatch, ...).
    Config { detail: String },
    /// One record exceeded `max_record_bytes`.
    RecordTooLarge { limit: usize, observed: usize },
    /// The stream contains more records than `max_records`.
    RecordLimit { limit: usize },
    /// Cumulative input bytes exceeded `max_total_bytes`.
    ByteLimit { limit: usize, observed: usize },
    /// The wall-clock bound `max_duration` was exceeded.
    TimeLimit { limit_ms: u128 },
    /// The cancellation token was triggered.
    Cancelled,
    /// Malformed input that cannot be skipped (invalid UTF-8, XML parse
    /// failure, or a stream that yielded no valid document).
    InvalidInput { detail: String },
    /// The output sink failed.
    Io { detail: String },
}

impl StreamError {
    /// The stable named refusal clause carried by this error, if any.
    pub fn refusal_clause(&self) -> Option<&'static RefusalClause> {
        match self {
            Self::Refused { clause, .. } => Some(clause),
            Self::LaneUnavailable { .. } => Some(&capability::STREAM_LANE_UNAVAILABLE),
            _ => None,
        }
    }

    /// The stable refusal clause id carried by this error, if any.
    pub fn refusal_clause_id(&self) -> Option<&'static str> {
        self.refusal_clause().map(|clause| clause.id)
    }

    /// Project to the shared contract error shape host bindings consume. A
    /// refusal carries the structured `refused clause <id>: <detail>` marker
    /// in `detail` and the clause id in `rule`, so
    /// [`ContractError::refusal_clause`](crate::contracts::ContractError::refusal_clause)
    /// recovers it.
    pub fn to_contract_error(&self) -> Box<ContractError> {
        if let Self::Execution(error) = self {
            if let Some(contract) = execution_to_contract(error) {
                return contract;
            }
        }
        let (reason, format, rule, detail) = match self {
            Self::Execution(error) => (
                ErrorReason::UnsupportedMapping,
                None,
                None,
                error.to_string(),
            ),
            Self::Refused { clause, detail } => (
                ErrorReason::UnsupportedMapping,
                None,
                Some(clause.id.to_owned()),
                capability::clause_detail(clause, detail),
            ),
            Self::LaneUnavailable { format, lane } => (
                ErrorReason::CapabilityMissing,
                Some(format.as_str().to_owned()),
                Some(capability::STREAM_LANE_UNAVAILABLE.id.to_owned()),
                capability::clause_detail(
                    &capability::STREAM_LANE_UNAVAILABLE,
                    format!(
                        "format {format}: streaming lane {lane} is not compiled into this build"
                    ),
                ),
            ),
            Self::PlanFormat {
                plan_id,
                expected,
                found,
            } => (
                ErrorReason::UnsupportedFormat,
                Some(found.as_str().to_owned()),
                None,
                format!("plan {plan_id}: streaming lane expects format {expected}, found {found}"),
            ),
            Self::Config { detail } => (ErrorReason::InvalidDocument, None, None, detail.clone()),
            Self::RecordTooLarge { limit, observed } => (
                ErrorReason::InvalidDocument,
                None,
                Some("stream.max_record_bytes".to_owned()),
                format!(
                    "record of {observed} bytes exceeds max_record_bytes limit of {limit} bytes"
                ),
            ),
            Self::RecordLimit { limit } => (
                ErrorReason::InvalidDocument,
                None,
                Some("stream.max_records".to_owned()),
                format!("stream contains more than max_records limit of {limit} records"),
            ),
            Self::ByteLimit { limit, observed } => (
                ErrorReason::InvalidDocument,
                None,
                Some("stream.max_total_bytes".to_owned()),
                format!("input of {observed} bytes exceeds max_total_bytes limit of {limit} bytes"),
            ),
            Self::TimeLimit { limit_ms } => (
                ErrorReason::InvalidDocument,
                None,
                Some("stream.max_duration".to_owned()),
                format!("stream exceeded max_duration limit of {limit_ms} ms"),
            ),
            Self::Cancelled => (
                ErrorReason::InvalidDocument,
                None,
                Some("stream.cancelled".to_owned()),
                "stream cancelled".to_owned(),
            ),
            Self::InvalidInput { detail } => {
                (ErrorReason::InvalidDocument, None, None, detail.clone())
            }
            Self::Io { detail } => (ErrorReason::InvalidDocument, None, None, detail.clone()),
        };
        Box::new(ContractError {
            reason,
            model_id: None,
            attribute: None,
            format,
            rule,
            location: "/stream".to_owned(),
            klass: None,
            detail: Some(detail),
        })
    }
}

#[cfg(feature = "generator")]
fn execution_to_contract(error: &ExecutionError) -> Option<Box<ContractError>> {
    Some(crate::portable::plan::execution_error(error.clone()))
}

#[cfg(not(feature = "generator"))]
fn execution_to_contract(_error: &ExecutionError) -> Option<Box<ContractError>> {
    None
}

impl std::fmt::Display for StreamError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Execution(error) => write!(f, "{error}"),
            Self::Refused { clause, detail } => {
                f.write_str(&capability::clause_detail(clause, detail))
            }
            Self::LaneUnavailable { format, lane } => write!(
                f,
                "format {format}: streaming lane {lane} is not enabled in this build"
            ),
            Self::PlanFormat {
                plan_id,
                expected,
                found,
            } => write!(
                f,
                "plan {plan_id}: streaming lane expects format {expected}, found {found}"
            ),
            Self::Config { detail } => write!(f, "invalid stream configuration: {detail}"),
            Self::RecordTooLarge { limit, observed } => write!(
                f,
                "record of {observed} bytes exceeds max_record_bytes limit of {limit} bytes"
            ),
            Self::RecordLimit { limit } => write!(
                f,
                "stream contains more than max_records limit of {limit} records"
            ),
            Self::ByteLimit { limit, observed } => write!(
                f,
                "input of {observed} bytes exceeds max_total_bytes limit of {limit} bytes"
            ),
            Self::TimeLimit { limit_ms } => {
                write!(f, "stream exceeded max_duration limit of {limit_ms} ms")
            }
            Self::Cancelled => f.write_str("stream cancelled"),
            Self::InvalidInput { detail } => write!(f, "invalid stream input: {detail}"),
            Self::Io { detail } => write!(f, "stream sink failed: {detail}"),
        }
    }
}

impl std::error::Error for StreamError {}

impl From<ExecutionError> for StreamError {
    fn from(error: ExecutionError) -> Self {
        Self::Execution(error)
    }
}

impl From<std::io::Error> for StreamError {
    fn from(error: std::io::Error) -> Self {
        Self::Io {
            detail: error.to_string(),
        }
    }
}

/// A streaming capability probe for one plan format.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StreamCapability {
    pub format: PlanFormat,
    /// Native streaming lane (`host`, `yeptris`, `leptris`), when the format
    /// has one.
    pub lane: Option<&'static str>,
    /// Whether the streaming lane is compiled into this build.
    pub available: bool,
    /// The streaming shape, or `single-document` for refused formats.
    pub shape: &'static str,
    /// Stable named refusal clause when the format cannot stream in this
    /// configuration.
    pub refused_clause: Option<&'static str>,
}

/// Probe every format's streaming capability in stable order.
pub fn capabilities() -> Vec<StreamCapability> {
    [
        PlanFormat::Jsonl,
        PlanFormat::Yamls,
        PlanFormat::Xml,
        PlanFormat::Json,
        PlanFormat::Yaml,
        PlanFormat::Toml,
        PlanFormat::Hash,
    ]
    .into_iter()
    .map(capability)
    .collect()
}

/// Probe one format's streaming capability.
pub fn capability(format: PlanFormat) -> StreamCapability {
    match format {
        PlanFormat::Jsonl => StreamCapability {
            format,
            lane: Some("host"),
            available: true,
            shape: "jsonl-record-stream",
            refused_clause: None,
        },
        PlanFormat::Yamls => StreamCapability {
            format,
            lane: Some("yeptris"),
            available: cfg!(feature = "yaml"),
            shape: "yaml-document-stream",
            refused_clause: (!cfg!(feature = "yaml"))
                .then_some(capability::STREAM_LANE_UNAVAILABLE.id),
        },
        PlanFormat::Xml => StreamCapability {
            format,
            lane: Some("leptris"),
            available: XML_STREAM_LANE_AVAILABLE,
            shape: "xml-record-element-stream",
            refused_clause: (!XML_STREAM_LANE_AVAILABLE)
                .then_some(capability::STREAM_LANE_UNAVAILABLE.id),
        },
        PlanFormat::Json | PlanFormat::Yaml | PlanFormat::Toml | PlanFormat::Hash => {
            StreamCapability {
                format,
                lane: None,
                available: false,
                shape: "single-document",
                refused_clause: Some(capability::STREAM_FULL_TREE_REQUIRED.id),
            }
        }
    }
}

/// The named refusal clauses owned by the streaming surface, in stable order.
pub fn refusal_clauses() -> Vec<&'static RefusalClause> {
    vec![
        &capability::STREAM_FULL_TREE_REQUIRED,
        &capability::STREAM_LANE_UNAVAILABLE,
        &capability::STREAM_XML_UNSUPPORTED_ROOT_CONTENT,
        &capability::STREAM_XML_WRAPPER_EMIT,
    ]
}

/// The streaming shape a plan format resolves to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StreamFormat {
    Jsonl,
    Yamls,
    Xml,
}

/// Resolve a plan format to its streaming shape, refusing formats that have
/// no record boundary (`stream.full-tree-required`) or whose lane is not
/// compiled in (`stream.lane-unavailable`).
pub fn require_stream_format(format: PlanFormat) -> Result<StreamFormat, StreamError> {
    match format {
        PlanFormat::Jsonl => Ok(StreamFormat::Jsonl),
        PlanFormat::Yamls => {
            if cfg!(feature = "yaml") {
                Ok(StreamFormat::Yamls)
            } else {
                Err(lane_unavailable(format, "yeptris"))
            }
        }
        PlanFormat::Xml => {
            if XML_STREAM_LANE_AVAILABLE {
                Ok(StreamFormat::Xml)
            } else {
                Err(lane_unavailable(format, "leptris"))
            }
        }
        other => Err(full_tree_refusal(format!(
            "format {other} is single-document and has no streaming record boundary; use the batch lane"
        ))),
    }
}

pub(crate) fn lane_unavailable(format: PlanFormat, lane: &'static str) -> StreamError {
    StreamError::LaneUnavailable { format, lane }
}

pub(crate) fn full_tree_refusal(detail: impl Into<String>) -> StreamError {
    StreamError::Refused {
        clause: &capability::STREAM_FULL_TREE_REQUIRED,
        detail: detail.into(),
    }
}

/// Validate the plan graph and confirm the plan executes in `expected`
/// format, mapping single-document formats to the whole-tree refusal.
pub(crate) fn check_plan(
    executor: &Executor,
    graph: &PlanGraph,
    plan_id: &str,
    expected: PlanFormat,
    phase: crate::host::HostDirection,
) -> Result<(), StreamError> {
    crate::lanes::gate_lane(executor, graph, plan_id, phase).map_err(StreamError::Execution)?;
    let plan = graph.plan(plan_id).ok_or_else(|| {
        StreamError::Execution(ExecutionError::UnknownPlan {
            plan_id: plan_id.to_owned(),
        })
    })?;
    if plan.format == expected {
        return Ok(());
    }
    if !matches!(plan.format, PlanFormat::Jsonl | PlanFormat::Yamls) {
        let found = plan.format;
        return Err(full_tree_refusal(format!(
            "plan {plan_id} has single-document format {found}; the {expected} streaming lane requires a {expected} plan"
        )));
    }
    Err(StreamError::PlanFormat {
        plan_id: plan_id.to_owned(),
        expected,
        found: plan.format,
    })
}

/// Shared bound/statistics bookkeeping for every stream path.
pub(crate) struct RunState {
    options: StreamOptions,
    started: Instant,
    stats: StreamStats,
    /// Records accepted for delivery so far. Pull readers count a record when
    /// it is hydrated into their bounded queue, so `max_records` bounds the
    /// producer even when several records complete within one input chunk;
    /// `stats.records` still counts records handed to the consumer.
    accepted_records: usize,
}

impl RunState {
    pub(crate) fn new(options: StreamOptions) -> Self {
        Self {
            options,
            started: Instant::now(),
            stats: StreamStats::default(),
            accepted_records: 0,
        }
    }

    pub(crate) fn options(&self) -> &StreamOptions {
        &self.options
    }

    pub(crate) fn stats(&self) -> StreamStats {
        let mut stats = self.stats.clone();
        stats.elapsed_ms = self.started.elapsed().as_millis() as u64;
        stats
    }

    /// Elapsed wall time in nanoseconds since the run was constructed.
    #[allow(dead_code)]
    pub(crate) fn elapsed_nanos(&self) -> u64 {
        self.started.elapsed().as_nanos().min(u64::MAX as u128) as u64
    }

    pub(crate) fn note_skipped(&mut self) {
        self.stats.skipped += 1;
    }

    pub(crate) fn record_delivered(&mut self) {
        self.accepted_records += 1;
        self.stats.records += 1;
    }

    /// Count a record hydrated into a pull reader's queue (`stats.records` is
    /// incremented when the consumer pulls it).
    #[allow(dead_code)]
    pub(crate) fn record_accepted(&mut self) {
        self.accepted_records += 1;
    }

    /// Count a queued record handed to the pull consumer.
    #[allow(dead_code)]
    pub(crate) fn record_popped(&mut self) {
        self.stats.records += 1;
    }

    /// Check cancellation and the wall-clock bound.
    pub(crate) fn check_control(&self) -> Result<(), StreamError> {
        if self
            .options
            .cancel
            .as_ref()
            .is_some_and(CancelToken::is_cancelled)
        {
            return Err(StreamError::Cancelled);
        }
        if let Some(limit) = self.options.max_duration {
            if self.started.elapsed() >= limit {
                return Err(StreamError::TimeLimit {
                    limit_ms: limit.as_millis(),
                });
            }
        }
        Ok(())
    }

    /// Check control plus the record-count bound before starting a record.
    pub(crate) fn check_record_start(&self) -> Result<(), StreamError> {
        self.check_control()?;
        if let Some(limit) = self.options.max_records {
            if self.accepted_records >= limit {
                return Err(StreamError::RecordLimit { limit });
            }
        }
        Ok(())
    }

    /// Enforce `max_record_bytes` for one record and update the peak.
    pub(crate) fn check_record_bytes(&mut self, observed: usize) -> Result<(), StreamError> {
        if let Some(limit) = self.options.max_record_bytes {
            if observed > limit {
                return Err(StreamError::RecordTooLarge { limit, observed });
            }
        }
        if observed > self.stats.peak_record_bytes {
            self.stats.peak_record_bytes = observed;
        }
        Ok(())
    }

    /// Add consumed input bytes and enforce `max_total_bytes`.
    pub(crate) fn add_input_bytes(&mut self, bytes: usize) -> Result<(), StreamError> {
        let total = self.stats.input_bytes.saturating_add(bytes);
        if let Some(limit) = self.options.max_total_bytes {
            if total > limit {
                return Err(StreamError::ByteLimit {
                    limit,
                    observed: total,
                });
            }
        }
        self.stats.input_bytes = total;
        Ok(())
    }

    /// Record a whole-buffer input (YAMLS, whole-slice XML push streams) and
    /// enforce `max_total_bytes`.
    #[allow(dead_code)]
    pub(crate) fn set_input_bytes(&mut self, bytes: usize) -> Result<(), StreamError> {
        if let Some(limit) = self.options.max_total_bytes {
            if bytes > limit {
                return Err(StreamError::ByteLimit {
                    limit,
                    observed: bytes,
                });
            }
        }
        self.stats.input_bytes = bytes;
        Ok(())
    }

    /// Add written output bytes and enforce `max_record_bytes` on the record.
    pub(crate) fn note_output(&mut self, bytes: usize) -> Result<(), StreamError> {
        if let Some(limit) = self.options.max_record_bytes {
            if bytes > limit {
                return Err(StreamError::RecordTooLarge {
                    limit,
                    observed: bytes,
                });
            }
        }
        if bytes > self.stats.peak_record_bytes {
            self.stats.peak_record_bytes = bytes;
        }
        self.stats.output_bytes = self.stats.output_bytes.saturating_add(bytes);
        Ok(())
    }

    /// Count separator bytes written between records.
    pub(crate) fn note_separator(&mut self, bytes: usize) {
        self.stats.output_bytes = self.stats.output_bytes.saturating_add(bytes);
    }
}
