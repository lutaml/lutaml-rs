//! Bounded-memory streaming report and benchmark command (issue #197).
//!
//! Generates a deterministic multi-megabyte standards-style fixture on the
//! fly (no committed large fixture), runs the batch path and the streaming
//! path over the same bytes, checks byte parity and a configured peak
//! live-allocation ceiling, and emits a JSON or table report.
//!
//! ```text
//! stream-report [OPTIONS]
//!   --target-mb N          approximate fixture size in MiB (default 16)
//!   --records N            explicit record count (overrides --target-mb)
//!   --record-bytes N       payload size per record in bytes (default 256)
//!   --max-record-bytes N   stream record bound (default: record size + 64)
//!   --max-records N        stream record-count bound (default: fixture count)
//!   --max-total-bytes N    stream total-byte bound (default: fixture bytes)
//!   --memory-cap-bytes N   peak live-allocation ceiling for streaming runs
//!                          (default 4194304, 4 MiB)
//!   --rss-cap-bytes N      peak process RSS ceiling for `--streaming-only`
//!                          runs (default 67108864, 64 MiB)
//!   --streaming-only       run only the streaming workloads (no batch
//!                          materialization) and enforce the RSS ceiling
//!   --xml-file FILE        profile one XML document through the incremental
//!                          event stream (events, depth, bytes, memory, RSS)
//!   --format table|json    output format (default table)
//!   --out FILE             also write the JSON report to FILE
//!   --formats LIST         comma list of jsonl,yamls,xml (default: every
//!                          format whose streaming lane is compiled in)
//!   --list                 list workloads and exit
//!   -h, --help             print this help
//! ```
//!
//! JSONL and YAMLS parity is full-output: the streaming bytes must equal the
//! batch bytes. XML parity is per record: the streaming writer's bytes equal
//! the batch lane's emission of the same record hydrated from its standalone
//! document (or the standalone fixture record when the batch XML lane is not
//! compiled in). `--streaming-only` skips the batch materialization, computes
//! the reference digest one record at a time, and measures the process peak
//! RSS against `--rss-cap-bytes`.

#[path = "perf-ledger/alloc.rs"]
mod alloc;

#[path = "perf-ledger/rss.rs"]
mod rss;

use lutaml_rs::contracts::BuiltinType;
use lutaml_rs::executor::Executor;
use lutaml_rs::plan::{
    AbsentAction, KvRow, Plan, PlanFormat, PlanGraph, RenderNil, ScalarType, UnmappedRow,
};
use lutaml_rs::stream::{StreamOptions, StreamStats};
use lutaml_rs::value::Value;
use serde_json::json;
use std::collections::BTreeSet;
use std::io::{BufReader, Read, Write};
use std::time::Instant;

#[global_allocator]
static GLOBAL_ALLOCATOR: alloc::CountingAllocator = alloc::CountingAllocator;

const HELP: &str = "\
stream-report [OPTIONS]

Options:
  --target-mb N          approximate fixture size in MiB (default 16)
  --records N            explicit record count (overrides --target-mb)
  --record-bytes N       payload size per record in bytes (default 256)
  --max-record-bytes N   stream record bound (default: record size + 64)
  --max-records N        stream record-count bound (default: fixture count)
  --max-total-bytes N    stream total-byte bound (default: fixture bytes)
  --memory-cap-bytes N   peak live-allocation ceiling for streaming runs
                         (default 4194304 = 4 MiB)
  --rss-cap-bytes N      peak process RSS ceiling for --streaming-only runs
                         (default 67108864 = 64 MiB)
  --streaming-only       run only streaming workloads and enforce the RSS cap
  --xml-file FILE        profile one XML document through the event stream
  --format table|json    output format (default table)
  --out FILE             also write the JSON report to FILE
  --formats LIST         comma list of jsonl,yamls,xml (default: compiled lanes)
  --list                 list workloads and exit
  -h, --help             print this help

Exit status is nonzero on a parity mismatch, a memory-cap breach, an RSS-cap
breach, or a harness error.";

const FNV_OFFSET: u64 = 0xcbf29ce484222325;
const FNV_PRIME: u64 = 0x100000001b3;

/// Whether the XML stream lane is compiled into this build (same condition as
/// `lutaml_rs::stream::XML_STREAM_LANE_AVAILABLE`).
const XML_STREAM_AVAILABLE: bool = cfg!(all(
    not(target_arch = "wasm32"),
    any(feature = "generator", feature = "runtime")
));

#[derive(Clone, Copy, PartialEq, Eq)]
enum OutputFormat {
    Table,
    Json,
}

struct Options {
    target_mb: usize,
    records: Option<usize>,
    record_bytes: usize,
    max_record_bytes: Option<usize>,
    max_records: Option<usize>,
    max_total_bytes: Option<usize>,
    memory_cap_bytes: usize,
    rss_cap_bytes: usize,
    streaming_only: bool,
    xml_file: Option<String>,
    format: OutputFormat,
    out: Option<String>,
    formats: Option<Vec<String>>,
    list: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            target_mb: 16,
            records: None,
            record_bytes: 256,
            max_record_bytes: None,
            max_records: None,
            max_total_bytes: None,
            memory_cap_bytes: 4 * 1024 * 1024,
            rss_cap_bytes: 64 * 1024 * 1024,
            streaming_only: false,
            xml_file: None,
            format: OutputFormat::Table,
            out: None,
            formats: None,
            list: false,
        }
    }
}

fn parse_args() -> Result<Option<Options>, String> {
    let mut options = Options::default();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or_else(|| format!("{arg} requires a value"));
        match arg.as_str() {
            "-h" | "--help" => {
                println!("{HELP}");
                return Ok(None);
            }
            "--list" => options.list = true,
            "--streaming-only" => options.streaming_only = true,
            "--xml-file" => options.xml_file = Some(value()?),
            "--target-mb" => {
                options.target_mb = value()?
                    .parse()
                    .map_err(|_| "--target-mb expects an integer".to_string())?
            }
            "--records" => {
                options.records = Some(
                    value()?
                        .parse()
                        .map_err(|_| "--records expects an integer".to_string())?,
                )
            }
            "--record-bytes" => {
                options.record_bytes = value()?
                    .parse()
                    .map_err(|_| "--record-bytes expects an integer".to_string())?
            }
            "--max-record-bytes" => {
                options.max_record_bytes = Some(
                    value()?
                        .parse()
                        .map_err(|_| "--max-record-bytes expects an integer".to_string())?,
                )
            }
            "--max-records" => {
                options.max_records = Some(
                    value()?
                        .parse()
                        .map_err(|_| "--max-records expects an integer".to_string())?,
                )
            }
            "--max-total-bytes" => {
                options.max_total_bytes = Some(
                    value()?
                        .parse()
                        .map_err(|_| "--max-total-bytes expects an integer".to_string())?,
                )
            }
            "--memory-cap-bytes" => {
                options.memory_cap_bytes = value()?
                    .parse()
                    .map_err(|_| "--memory-cap-bytes expects an integer".to_string())?
            }
            "--rss-cap-bytes" => {
                options.rss_cap_bytes = value()?
                    .parse()
                    .map_err(|_| "--rss-cap-bytes expects an integer".to_string())?
            }
            "--format" => {
                options.format = match value()?.as_str() {
                    "table" => OutputFormat::Table,
                    "json" => OutputFormat::Json,
                    other => return Err(format!("unknown --format {other:?} (table or json)")),
                }
            }
            "--out" => options.out = Some(value()?),
            "--formats" => {
                let list = value()?;
                options.formats =
                    Some(list.split(',').map(|item| item.trim().to_owned()).collect());
            }
            other => return Err(format!("unknown option: {other}")),
        }
    }
    Ok(Some(options))
}

// ---- Digest and counting helpers ------------------------------------------

#[derive(Clone, Copy, Debug, Default)]
struct Digest {
    hash: u64,
    len: usize,
}

impl Digest {
    fn new() -> Self {
        Self {
            hash: FNV_OFFSET,
            len: 0,
        }
    }

    fn update(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.hash ^= byte as u64;
            self.hash = self.hash.wrapping_mul(FNV_PRIME);
        }
        self.len += bytes.len();
    }

    fn label(&self) -> String {
        let hash = self.hash;
        let len = self.len;
        format!("fnv1a64:{hash:016x}:{len}")
    }
}

// ---- Plan graph ------------------------------------------------------------

const PLAN_ID: &str = "record@default";

fn scalar_row(wire: &str, attribute: &str, builtin: BuiltinType) -> KvRow {
    KvRow::Scalar {
        wire: wire.into(),
        attribute: attribute.into(),
        scalar_type: ScalarType::Builtin(builtin),
        collection: false,
        absent_action: AbsentAction::Set,
        default: None,
        empty_collection_default: false,
        render_nil: RenderNil::Omit,
        render_empty: RenderNil::Omit,
        custom: None,
        render_default: false,
        value_map: None,

        when_attribute: Default::default(),
        unmatched: Default::default(),
    }
}

fn record_rows() -> Vec<KvRow> {
    vec![
        scalar_row("id", "id", BuiltinType::String),
        scalar_row("code", "code", BuiltinType::String),
        scalar_row("title", "title", BuiltinType::String),
    ]
}

fn kv_graph(format: PlanFormat) -> PlanGraph {
    let mut graph = PlanGraph::new();
    graph.insert(
        PLAN_ID,
        Plan::kv(
            format,
            "Record",
            Some("default".into()),
            record_rows(),
            Some(UnmappedRow {
                target: "extra".into(),
                claimed: BTreeSet::from(["id".into(), "code".into(), "title".into()]),
            }),
        ),
    );
    graph.validate().unwrap();
    graph
}

// ---- Fixture formulas ------------------------------------------------------

fn record_fields(index: usize, record_bytes: usize) -> (String, String, String) {
    let id = format!("R{index:06}");
    let code = format!("STD-{index:06}");
    // The JSONL line is fixed-width; title padding fills the record budget.
    let overhead =
        format!("{{\"id\":\"{id}\",\"code\":\"{code}\",\"title\":\"\",\"note\":\"complement\"}}")
            .len();
    let pad = record_bytes.saturating_sub(overhead).max(1);
    (id, code, "x".repeat(pad))
}

fn jsonl_record(index: usize, record_bytes: usize) -> String {
    let (id, code, title) = record_fields(index, record_bytes);
    format!("{{\"id\":\"{id}\",\"code\":\"{code}\",\"title\":\"{title}\",\"note\":\"complement\"}}")
}

fn yaml_record(index: usize, record_bytes: usize) -> String {
    let (id, code, title) = record_fields(index, record_bytes);
    format!("---\nid: \"{id}\"\ncode: \"{code}\"\ntitle: \"{title}\"\nnote: \"complement\"\n")
}

fn xml_record(index: usize, record_bytes: usize) -> String {
    let (id, _code, title) = record_fields(index, record_bytes);
    format!("<record id=\"{id}\"><title>{title}</title></record>")
}

struct Fixture {
    records: usize,
    record_bytes: usize,
    jsonl_line_bytes: usize,
    jsonl_bytes: usize,
}

impl Fixture {
    fn new(options: &Options) -> Self {
        let sample = jsonl_record(0, options.record_bytes);
        let line_bytes = sample.len() + 1;
        let records = options
            .records
            .unwrap_or_else(|| ((options.target_mb * 1024 * 1024) / line_bytes).max(1));
        Self {
            records,
            record_bytes: options.record_bytes,
            jsonl_line_bytes: line_bytes,
            jsonl_bytes: records * line_bytes,
        }
    }

    fn yaml_bytes(&self) -> usize {
        self.records * (yaml_record(0, self.record_bytes).len())
    }

    fn xml_bytes(&self) -> usize {
        "<records>".len()
            + "</records>".len()
            + self.records * xml_record(0, self.record_bytes).len()
    }

    fn stream_options(&self, options: &Options, input_bytes: usize) -> StreamOptions {
        let mut stream = StreamOptions::default();
        if let Some(limit) = options.max_record_bytes {
            stream = stream.with_max_record_bytes(limit);
        } else {
            stream = stream.with_max_record_bytes(self.record_bytes * 2 + 128);
        }
        if let Some(limit) = options.max_records {
            stream = stream.with_max_records(limit);
        } else {
            stream = stream.with_max_records(self.records);
        }
        if let Some(limit) = options.max_total_bytes {
            stream = stream.with_max_total_bytes(limit);
        } else {
            stream = stream.with_max_total_bytes(input_bytes);
        }
        stream
    }
}

/// A lazy JSONL byte source: one record is rendered at a time, so the whole
/// fixture never exists in memory on the streaming path.
struct GeneratedJsonl {
    next: usize,
    records: usize,
    record_bytes: usize,
    line: String,
    position: usize,
}

impl GeneratedJsonl {
    fn new(records: usize, record_bytes: usize) -> Self {
        Self {
            next: 0,
            records,
            record_bytes,
            line: String::new(),
            position: 0,
        }
    }
}

impl Read for GeneratedJsonl {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let mut written = 0;
        while written < buf.len() {
            if self.position >= self.line.len() {
                if self.next >= self.records {
                    break;
                }
                let mut line = jsonl_record(self.next, self.record_bytes);
                line.push('\n');
                self.line = line;
                self.next += 1;
                self.position = 0;
            }
            let take = (self.line.len() - self.position).min(buf.len() - written);
            buf[written..written + take]
                .copy_from_slice(&self.line.as_bytes()[self.position..self.position + take]);
            self.position += take;
            written += take;
        }
        Ok(written)
    }
}

struct WorkloadRecord {
    name: &'static str,
    format: &'static str,
    records: usize,
    input_bytes: usize,
    output_bytes: usize,
    digest: String,
    wall_ms: u64,
    alloc_count: u64,
    alloc_bytes: u64,
    peak_live_bytes: u64,
    peak_record_bytes: Option<usize>,
    parity: Option<bool>,
    memory_cap_ok: Option<bool>,
}

impl WorkloadRecord {
    fn to_json(&self) -> serde_json::Value {
        let mut value = json!({
            "name": self.name,
            "format": self.format,
            "records": self.records,
            "input_bytes": self.input_bytes,
            "output_bytes": self.output_bytes,
            "output_digest": self.digest,
            "wall_ms": self.wall_ms,
            "alloc_count": self.alloc_count,
            "alloc_bytes": self.alloc_bytes,
            "peak_live_bytes": self.peak_live_bytes,
        });
        if let Some(peak) = self.peak_record_bytes {
            value["peak_record_bytes"] = json!(peak);
        }
        if let Some(parity) = self.parity {
            value["parity"] = json!(parity);
        }
        if let Some(cap_ok) = self.memory_cap_ok {
            value["memory_cap_ok"] = json!(cap_ok);
        }
        value
    }
}

fn fail<T>(message: String) -> Result<T, String> {
    Err(message)
}

// ---- JSONL workload --------------------------------------------------------

fn jsonl_batch(
    executor: &Executor,
    graph: &PlanGraph,
    fixture: &Fixture,
) -> Result<WorkloadRecord, String> {
    alloc::start();
    let started = Instant::now();
    let result = (|| -> Result<(Digest, usize), String> {
        let mut input = String::with_capacity(fixture.jsonl_bytes);
        for index in 0..fixture.records {
            input.push_str(&jsonl_record(index, fixture.record_bytes));
            input.push('\n');
        }
        let mut documents = Vec::with_capacity(fixture.records);
        for line in input.split('\n') {
            if line.trim().is_empty() {
                continue;
            }
            let value = Value::parse_json(line).map_err(|error| error.to_string())?;
            documents.push(
                executor
                    .hydrate(graph, PLAN_ID, &value)
                    .map_err(|error| error.to_string())?,
            );
        }
        let mut output = Digest::new();
        let mut first = true;
        for document in &documents {
            let value = executor
                .emit(graph, PLAN_ID, document)
                .map_err(|error| error.to_string())?;
            if !first {
                output.update(b"\n");
            }
            first = false;
            output.update(value.to_json_string().as_bytes());
        }
        Ok((output, documents.len()))
    })();
    let wall_ms = started.elapsed().as_millis() as u64;
    let stats = alloc::stop();
    let (digest, records) = result?;
    Ok(WorkloadRecord {
        name: "stream.jsonl.batch",
        format: "jsonl",
        records,
        input_bytes: fixture.jsonl_bytes,
        output_bytes: digest.len,
        digest: digest.label(),
        wall_ms,
        alloc_count: stats.alloc_count,
        alloc_bytes: stats.alloc_bytes,
        peak_live_bytes: stats.peak_live_bytes,
        peak_record_bytes: None,
        parity: None,
        memory_cap_ok: None,
    })
}

fn jsonl_reference_digest(
    executor: &Executor,
    graph: &PlanGraph,
    fixture: &Fixture,
) -> Result<String, String> {
    let mut digest = Digest::new();
    for index in 0..fixture.records {
        let line = jsonl_record(index, fixture.record_bytes);
        let value = Value::parse_json(&line).map_err(|error| error.to_string())?;
        let document = executor
            .hydrate(graph, PLAN_ID, &value)
            .map_err(|error| error.to_string())?;
        let emitted = executor
            .emit(graph, PLAN_ID, &document)
            .map_err(|error| error.to_string())?;
        if index > 0 {
            digest.update(b"\n");
        }
        digest.update(emitted.to_json_string().as_bytes());
    }
    Ok(digest.label())
}

fn jsonl_streaming_run(
    executor: &Executor,
    graph: &PlanGraph,
    fixture: &Fixture,
    options: &Options,
    expected_digest: &str,
) -> Result<WorkloadRecord, String> {
    let stream_options = fixture.stream_options(options, fixture.jsonl_bytes);
    let shared = std::rc::Rc::new(std::cell::RefCell::new(Digest::new()));
    struct SharedDigest(std::rc::Rc<std::cell::RefCell<Digest>>);
    impl Write for SharedDigest {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.borrow_mut().update(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    alloc::start();
    let started = Instant::now();
    let result = (|| -> Result<(StreamStats, StreamStats), String> {
        let reader = GeneratedJsonl::new(fixture.records, fixture.record_bytes);
        let mut source = lutaml_rs::stream::jsonl::jsonl_reader(
            executor,
            graph,
            PLAN_ID,
            BufReader::with_capacity(64 * 1024, reader),
            stream_options.clone(),
        )
        .map_err(|error| error.to_string())?;
        let mut writer = lutaml_rs::stream::jsonl::jsonl_writer(
            executor,
            graph,
            PLAN_ID,
            SharedDigest(std::rc::Rc::clone(&shared)),
            stream_options,
        )
        .map_err(|error| error.to_string())?;
        while let Some(record) = source.next_record() {
            let document = record.map_err(|error| error.to_string())?;
            writer
                .write_record(&document)
                .map_err(|error| error.to_string())?;
        }
        let reader_stats = source.stats();
        drop(source);
        let writer_stats = writer.finish().map_err(|error| error.to_string())?;
        Ok((reader_stats, writer_stats))
    })();
    let wall_ms = started.elapsed().as_millis() as u64;
    let alloc_stats = alloc::stop();
    let (reader_stats, writer_stats) = result?;
    let digest = *shared.borrow();
    let parity = digest.label() == expected_digest;
    let cap_ok = alloc_stats.peak_live_bytes <= options.memory_cap_bytes as u64;
    Ok(WorkloadRecord {
        name: "stream.jsonl.streaming",
        format: "jsonl",
        records: writer_stats.records,
        input_bytes: reader_stats.input_bytes,
        output_bytes: digest.len,
        digest: digest.label(),
        wall_ms,
        alloc_count: alloc_stats.alloc_count,
        alloc_bytes: alloc_stats.alloc_bytes,
        peak_live_bytes: alloc_stats.peak_live_bytes,
        peak_record_bytes: Some(
            reader_stats
                .peak_record_bytes
                .max(writer_stats.peak_record_bytes),
        ),
        parity: Some(parity),
        memory_cap_ok: Some(cap_ok),
    })
}

// ---- YAMLS workload --------------------------------------------------------

#[cfg(feature = "yaml")]
fn yamls_batch(
    executor: &Executor,
    graph: &PlanGraph,
    _fixture: &Fixture,
    input: &[u8],
) -> Result<WorkloadRecord, String> {
    alloc::start();
    let started = Instant::now();
    let result = (|| -> Result<(Digest, usize), String> {
        let documents = executor
            .hydrate_stream_lane(graph, PLAN_ID, input)
            .map_err(|error| error.to_string())?;
        let emitted = executor
            .emit_stream_lane(graph, PLAN_ID, &documents)
            .map_err(|error| error.to_string())?;
        let mut digest = Digest::new();
        digest.update(&emitted);
        Ok((digest, documents.len()))
    })();
    let wall_ms = started.elapsed().as_millis() as u64;
    let stats = alloc::stop();
    let (digest, records) = result?;
    Ok(WorkloadRecord {
        name: "stream.yamls.batch",
        format: "yamls",
        records,
        input_bytes: input.len(),
        output_bytes: digest.len,
        digest: digest.label(),
        wall_ms,
        alloc_count: stats.alloc_count,
        alloc_bytes: stats.alloc_bytes,
        peak_live_bytes: stats.peak_live_bytes,
        peak_record_bytes: None,
        parity: None,
        memory_cap_ok: None,
    })
}

#[cfg(feature = "yaml")]
fn yamls_reference_digest(
    executor: &Executor,
    graph: &PlanGraph,
    fixture: &Fixture,
) -> Result<String, String> {
    let mut digest = Digest::new();
    for index in 0..fixture.records {
        let document_bytes = yaml_record(index, fixture.record_bytes).into_bytes();
        let documents = executor
            .hydrate_stream_lane(graph, PLAN_ID, &document_bytes)
            .map_err(|error| error.to_string())?;
        let emitted = executor
            .emit_stream_lane(graph, PLAN_ID, &documents)
            .map_err(|error| error.to_string())?;
        if index > 0 {
            digest.update(b"\n");
        }
        digest.update(&emitted);
    }
    Ok(digest.label())
}

#[cfg(feature = "yaml")]
fn yamls_streaming(
    executor: &Executor,
    graph: &PlanGraph,
    fixture: &Fixture,
    input: &[u8],
    options: &Options,
    expected_digest: &str,
) -> Result<WorkloadRecord, String> {
    let shared = std::rc::Rc::new(std::cell::RefCell::new(Digest::new()));
    struct SharedDigest(std::rc::Rc<std::cell::RefCell<Digest>>);
    impl Write for SharedDigest {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.borrow_mut().update(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let stream_options = fixture.stream_options(options, input.len());
    alloc::start();
    let started = Instant::now();
    let result = (|| -> Result<(StreamStats, StreamStats), String> {
        let mut source = lutaml_rs::stream::yamls::yamls_reader(
            executor,
            graph,
            PLAN_ID,
            input,
            stream_options.clone(),
        )
        .map_err(|error| error.to_string())?;
        let mut writer = lutaml_rs::stream::yamls::yamls_writer(
            executor,
            graph,
            PLAN_ID,
            SharedDigest(std::rc::Rc::clone(&shared)),
            stream_options,
        )
        .map_err(|error| error.to_string())?;
        while let Some(record) = source.next_record() {
            let document = record.map_err(|error| error.to_string())?;
            writer
                .write_record(&document)
                .map_err(|error| error.to_string())?;
        }
        let reader_stats = source.stats();
        drop(source);
        let writer_stats = writer.finish().map_err(|error| error.to_string())?;
        Ok((reader_stats, writer_stats))
    })();
    let wall_ms = started.elapsed().as_millis() as u64;
    let alloc_stats = alloc::stop();
    let (reader_stats, writer_stats) = result?;
    let digest = *shared.borrow();
    Ok(WorkloadRecord {
        name: "stream.yamls.streaming",
        format: "yamls",
        records: writer_stats.records,
        input_bytes: input.len(),
        output_bytes: digest.len,
        digest: digest.label(),
        wall_ms,
        alloc_count: alloc_stats.alloc_count,
        alloc_bytes: alloc_stats.alloc_bytes,
        peak_live_bytes: alloc_stats.peak_live_bytes,
        peak_record_bytes: Some(
            reader_stats
                .peak_record_bytes
                .max(writer_stats.peak_record_bytes),
        ),
        parity: Some(digest.label() == expected_digest),
        memory_cap_ok: Some(alloc_stats.peak_live_bytes <= options.memory_cap_bytes as u64),
    })
}

// ---- XML workload ----------------------------------------------------------

#[cfg(all(
    not(target_arch = "wasm32"),
    any(feature = "generator", feature = "runtime")
))]
mod xml_workload {
    use super::*;
    use lutaml_rs::plan::{XmlRow, XmlRowKind};
    use lutaml_rs::stream::xml::{
        xml_record_reader, xml_record_writer, XmlEmitFraming, XmlStreamSpec,
    };

    const ROOT_PLAN_ID: &str = "root@default";

    pub fn xml_graph() -> PlanGraph {
        let record_rows = vec![
            XmlRow {
                kind: XmlRowKind::Attribute,
                attribute: Some("id".into()),
                spelling: vec!["id".into()],
                value_type: Some(ScalarType::Builtin(BuiltinType::String)),
                ..XmlRow::default()
            },
            XmlRow {
                kind: XmlRowKind::Scalar,
                attribute: Some("title".into()),
                spelling: vec!["title".into()],
                value_type: Some(ScalarType::Builtin(BuiltinType::String)),
                ..XmlRow::default()
            },
        ];
        let root_rows = vec![XmlRow {
            kind: XmlRowKind::Nested,
            attribute: Some("records".into()),
            spelling: vec!["record".into()],
            plan: Some(PLAN_ID.into()),
            collection: true,
            ..XmlRow::default()
        }];
        let mut graph = PlanGraph::new();
        graph.insert(
            PLAN_ID,
            Plan::xml("Record@default", Some("default".into()), record_rows, None)
                .with_root("record"),
        );
        graph.insert(
            ROOT_PLAN_ID,
            Plan::xml("Root@default", Some("default".into()), root_rows, None).with_root("records"),
        );
        graph.validate().unwrap();
        graph
    }

    /// A lazy XML byte source: the wrapper and one record at a time are
    /// rendered on demand, so the streaming path never materializes the whole
    /// fixture.
    struct GeneratedXml {
        next: usize,
        records: usize,
        record_bytes: usize,
        current: Vec<u8>,
        position: usize,
        phase: u8,
    }

    impl GeneratedXml {
        fn new(records: usize, record_bytes: usize) -> Self {
            Self {
                next: 0,
                records,
                record_bytes,
                current: Vec::new(),
                position: 0,
                phase: 0,
            }
        }
    }

    impl Read for GeneratedXml {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let mut written = 0;
            while written < buf.len() {
                if self.position >= self.current.len() {
                    self.current.clear();
                    self.position = 0;
                    match self.phase {
                        0 => {
                            self.current.extend_from_slice(b"<records>");
                            self.phase = 1;
                        }
                        1 => {
                            if self.next < self.records {
                                let record = xml_record(self.next, self.record_bytes);
                                self.current.extend_from_slice(record.as_bytes());
                                self.next += 1;
                            } else {
                                self.current.extend_from_slice(b"</records>");
                                self.phase = 2;
                            }
                        }
                        _ => break,
                    }
                }
                let take = (self.current.len() - self.position).min(buf.len() - written);
                buf[written..written + take]
                    .copy_from_slice(&self.current[self.position..self.position + take]);
                self.position += take;
                written += take;
            }
            Ok(written)
        }
    }

    pub fn xml_input(fixture: &Fixture) -> Vec<u8> {
        let mut input = String::with_capacity(fixture.xml_bytes());
        input.push_str("<records>");
        for index in 0..fixture.records {
            input.push_str(&xml_record(index, fixture.record_bytes));
        }
        input.push_str("</records>");
        input.into_bytes()
    }

    pub fn xml_batch(
        executor: &Executor,
        graph: &PlanGraph,
        fixture: &Fixture,
        input: &[u8],
    ) -> Result<WorkloadRecord, String> {
        alloc::start();
        let started = Instant::now();
        let result = (|| -> Result<Digest, String> {
            let document = executor
                .hydrate_lane(graph, ROOT_PLAN_ID, input)
                .map_err(|error| error.to_string())?;
            let emitted = executor
                .emit_lane(graph, ROOT_PLAN_ID, &document)
                .map_err(|error| error.to_string())?;
            let mut digest = Digest::new();
            digest.update(&emitted);
            Ok(digest)
        })();
        let wall_ms = started.elapsed().as_millis() as u64;
        let stats = alloc::stop();
        let digest = result?;
        Ok(WorkloadRecord {
            name: "stream.xml.batch",
            format: "xml",
            records: fixture.records,
            input_bytes: input.len(),
            output_bytes: digest.len,
            digest: digest.label(),
            wall_ms,
            alloc_count: stats.alloc_count,
            alloc_bytes: stats.alloc_bytes,
            peak_live_bytes: stats.peak_live_bytes,
            peak_record_bytes: None,
            parity: None,
            memory_cap_ok: None,
        })
    }

    /// Per-record reference digest matching the streaming writer's byte
    /// layout: the batch lane's emission of each standalone record when the
    /// `leptris` batch lane is compiled in, otherwise the canonical standalone
    /// record bytes the fixture generated (the record plan emits the same
    /// compact bytes).
    pub fn xml_reference_digest(
        executor: &Executor,
        graph: &PlanGraph,
        fixture: &Fixture,
    ) -> Result<String, String> {
        let mut digest = Digest::new();
        for index in 0..fixture.records {
            if index > 0 {
                digest.update(b"\n");
            }
            let standalone = xml_record(index, fixture.record_bytes);
            if cfg!(feature = "leptris") {
                let document = executor
                    .hydrate_lane(graph, PLAN_ID, standalone.as_bytes())
                    .map_err(|error| error.to_string())?;
                let bytes = executor
                    .emit_lane(graph, PLAN_ID, &document)
                    .map_err(|error| error.to_string())?;
                digest.update(&bytes);
            } else {
                digest.update(standalone.as_bytes());
            }
        }
        Ok(digest.label())
    }

    pub fn xml_streaming(
        executor: &Executor,
        graph: &PlanGraph,
        fixture: &Fixture,
        options: &Options,
        expected_digest: &str,
    ) -> Result<WorkloadRecord, String> {
        let spec = XmlStreamSpec::from_plan(graph, PLAN_ID).map_err(|error| error.to_string())?;
        let stream_options = fixture.stream_options(options, fixture.xml_bytes());
        let shared = std::rc::Rc::new(std::cell::RefCell::new(Digest::new()));
        struct SharedDigest(std::rc::Rc<std::cell::RefCell<Digest>>);
        impl Write for SharedDigest {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                self.0.borrow_mut().update(buf);
                Ok(buf.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        alloc::start();
        let started = Instant::now();
        let result = (|| -> Result<(StreamStats, StreamStats), String> {
            let source = GeneratedXml::new(fixture.records, fixture.record_bytes);
            let mut source =
                xml_record_reader(executor, graph, &spec, source, stream_options.clone())
                    .map_err(|error| error.to_string())?;
            let mut writer = xml_record_writer(
                executor,
                graph,
                &spec,
                XmlEmitFraming::Records,
                SharedDigest(std::rc::Rc::clone(&shared)),
                stream_options,
            )
            .map_err(|error| error.to_string())?;
            while let Some(record) = source.next_record() {
                let document = record.map_err(|error| error.to_string())?;
                writer
                    .write_record(&document)
                    .map_err(|error| error.to_string())?;
            }
            let reader_stats = source.stats();
            drop(source);
            let writer_stats = writer.finish().map_err(|error| error.to_string())?;
            Ok((reader_stats, writer_stats))
        })();
        let wall_ms = started.elapsed().as_millis() as u64;
        let alloc_stats = alloc::stop();
        let (reader_stats, writer_stats) = result?;
        let digest = *shared.borrow();
        let parity = digest.label() == expected_digest;
        Ok(WorkloadRecord {
            name: "stream.xml.streaming",
            format: "xml",
            records: writer_stats.records,
            input_bytes: reader_stats.input_bytes,
            output_bytes: digest.len,
            digest: digest.label(),
            wall_ms,
            alloc_count: alloc_stats.alloc_count,
            alloc_bytes: alloc_stats.alloc_bytes,
            peak_live_bytes: alloc_stats.peak_live_bytes,
            peak_record_bytes: Some(
                reader_stats
                    .peak_record_bytes
                    .max(writer_stats.peak_record_bytes),
            ),
            parity: Some(parity),
            memory_cap_ok: Some(alloc_stats.peak_live_bytes <= options.memory_cap_bytes as u64),
        })
    }
}

// ---- Report -----------------------------------------------------------------

fn compiled_formats() -> Vec<&'static str> {
    let mut formats = vec!["jsonl"];
    if cfg!(feature = "yaml") {
        formats.push("yamls");
    }
    if XML_STREAM_AVAILABLE {
        formats.push("xml");
    }
    formats
}

fn wanted_formats(options: &Options) -> Result<Vec<String>, String> {
    let formats = match &options.formats {
        Some(list) => list.clone(),
        None => compiled_formats().into_iter().map(str::to_owned).collect(),
    };
    for format in &formats {
        match format.as_str() {
            "jsonl" => {}
            "yamls" if !cfg!(feature = "yaml") => {
                return fail(
                    "format yamls requires the `yaml` feature (cargo run --release --bin stream-report --features yaml)".into(),
                )
            }
            "xml" if !XML_STREAM_AVAILABLE => {
                return fail(
                    "format xml requires a native build with the moxml-backed XML engine".into(),
                )
            }
            "yamls" | "xml" => {}
            other => return fail(format!("unknown format {other:?} (jsonl, yamls, xml)")),
        }
    }
    Ok(formats)
}

fn run_xml_file(options: &Options, path: &str) -> Result<(), String> {
    #[cfg(all(
        not(target_arch = "wasm32"),
        any(feature = "generator", feature = "runtime")
    ))]
    {
        let file = std::fs::File::open(path)
            .map_err(|error| format!("cannot open XML file {path}: {error}"))?;
        let mut stream = StreamOptions::default();
        if let Some(limit) = options.max_record_bytes {
            stream = stream.with_max_record_bytes(limit);
        }
        if let Some(limit) = options.max_records {
            stream = stream.with_max_records(limit);
        }
        if let Some(limit) = options.max_total_bytes {
            stream = stream.with_max_total_bytes(limit);
        }
        alloc::start();
        let started = Instant::now();
        let result = (|| -> Result<lutaml_rs::stream::xml::XmlEventStats, String> {
            let mut reader = lutaml_rs::stream::xml::xml_event_reader(
                BufReader::with_capacity(64 * 1024, file),
                stream,
            )
            .map_err(|error| error.to_string())?;
            while let Some(event) = reader.next_event() {
                event.map_err(|error| error.to_string())?;
            }
            Ok(reader.stats())
        })();
        let wall_ms = started.elapsed().as_millis() as u64;
        let alloc_stats = alloc::stop();
        let stats = result?;
        let peak_rss_bytes = rss::peak_rss_bytes();
        let memory_cap_ok = alloc_stats.peak_live_bytes <= options.memory_cap_bytes as u64;
        let rss_cap_ok = peak_rss_bytes
            .map(|bytes| bytes <= options.rss_cap_bytes as u64)
            .unwrap_or(true);
        let report = json!({
            "schema": "lutaml-rs-stream-report-v1",
            "mode": "xml-file-events",
            "xml_file": path,
            "event_stats": stats,
            "wall_ms": wall_ms,
            "alloc_count": alloc_stats.alloc_count,
            "alloc_bytes": alloc_stats.alloc_bytes,
            "peak_live_bytes": alloc_stats.peak_live_bytes,
            "memory_cap_bytes": options.memory_cap_bytes,
            "memory_cap_ok": memory_cap_ok,
            "rss_cap_bytes": options.rss_cap_bytes,
            "peak_rss_bytes": peak_rss_bytes,
            "rss_cap_ok": rss_cap_ok,
        });
        let pretty = serde_json::to_string_pretty(&report).map_err(|error| error.to_string())?;
        if let Some(out) = &options.out {
            std::fs::write(out, &pretty).map_err(|error| format!("cannot write {out}: {error}"))?;
        }
        match options.format {
            OutputFormat::Json => println!("{pretty}"),
            OutputFormat::Table => {
                println!("xml file: {path}");
                println!(
                    "events: {} (start_elements {}, end_elements {}, text {}, cdata {}, comments {}, pi {})",
                    stats.events,
                    stats.start_elements,
                    stats.end_elements,
                    stats.text_events,
                    stats.cdata_events,
                    stats.comment_events,
                    stats.processing_instruction_events
                );
                println!(
                    "input_bytes: {} chunks: {} max_depth: {} peak_event_bytes: {} wall_ms: {}",
                    stats.input_bytes,
                    stats.chunks,
                    stats.max_depth,
                    stats.peak_event_bytes,
                    wall_ms
                );
                println!(
                    "memory cap: {} bytes ({}) — rss cap: {} bytes ({}) — peak rss: {}",
                    options.memory_cap_bytes,
                    if memory_cap_ok { "ok" } else { "BREACHED" },
                    options.rss_cap_bytes,
                    if rss_cap_ok { "ok" } else { "BREACHED" },
                    peak_rss_bytes
                        .map(|bytes| bytes.to_string())
                        .unwrap_or_else(|| "unavailable".to_owned())
                );
            }
        }
        if !memory_cap_ok {
            return fail(format!(
                "streaming peak live bytes exceeded the memory cap of {} bytes",
                options.memory_cap_bytes
            ));
        }
        if !rss_cap_ok {
            return fail(format!(
                "process peak RSS {} exceeded the RSS cap of {} bytes",
                peak_rss_bytes.unwrap_or_default(),
                options.rss_cap_bytes
            ));
        }
        Ok(())
    }
    #[cfg(not(all(
        not(target_arch = "wasm32"),
        any(feature = "generator", feature = "runtime")
    )))]
    {
        let _ = (options, path);
        fail("--xml-file requires the native XML stream lane".into())
    }
}

fn run(options: &Options) -> Result<(), String> {
    if let Some(path) = &options.xml_file {
        return run_xml_file(options, path);
    }
    let formats = wanted_formats(options)?;
    if options.list {
        println!("stream.jsonl.batch \tjsonl\tbatch executor hydrate/emit over the whole fixture");
        println!("stream.jsonl.streaming\tjsonl\tGeneratedJsonl reader -> JsonlReader -> JsonlWriter -> digest");
        if cfg!(feature = "yaml") {
            println!("stream.yamls.batch \tyamls\tbatch hydrate_stream_lane/emit_stream_lane");
            println!("stream.yamls.streaming\tyamls\tYamlsReader -> YamlsWriter -> digest");
        }
        if cfg!(feature = "leptris") {
            println!(
                "stream.xml.batch \txml\tbatch hydrate_lane/emit_lane over the wrapper document"
            );
        }
        if XML_STREAM_AVAILABLE {
            println!(
                "stream.xml.streaming\txml\tGeneratedXml -> XmlRecordReader -> XmlRecordWriter -> digest"
            );
        }
        return Ok(());
    }
    let fixture = Fixture::new(options);
    let executor = Executor::new();
    let mut workloads = Vec::new();
    let mut parity = true;
    let mut memory_cap_ok = true;

    for format in &formats {
        match format.as_str() {
            "jsonl" => {
                let graph = kv_graph(PlanFormat::Jsonl);
                let expected = if options.streaming_only {
                    jsonl_reference_digest(&executor, &graph, &fixture)?
                } else {
                    let batch = jsonl_batch(&executor, &graph, &fixture)?;
                    let digest = batch.digest.clone();
                    workloads.push(batch);
                    digest
                };
                let streaming =
                    jsonl_streaming_run(&executor, &graph, &fixture, options, &expected)?;
                parity &= streaming.parity.unwrap_or(false);
                memory_cap_ok &= streaming.memory_cap_ok.unwrap_or(false);
                workloads.push(streaming);
            }
            #[cfg(feature = "yaml")]
            "yamls" => {
                let graph = kv_graph(PlanFormat::Yamls);
                let mut input = Vec::with_capacity(fixture.yaml_bytes());
                for index in 0..fixture.records {
                    input.extend_from_slice(yaml_record(index, fixture.record_bytes).as_bytes());
                }
                let expected = if options.streaming_only {
                    yamls_reference_digest(&executor, &graph, &fixture)?
                } else {
                    let batch = yamls_batch(&executor, &graph, &fixture, &input)?;
                    let digest = batch.digest.clone();
                    workloads.push(batch);
                    digest
                };
                let streaming =
                    yamls_streaming(&executor, &graph, &fixture, &input, options, &expected)?;
                parity &= streaming.parity.unwrap_or(false);
                memory_cap_ok &= streaming.memory_cap_ok.unwrap_or(false);
                workloads.push(streaming);
            }
            #[cfg(all(
                not(target_arch = "wasm32"),
                any(feature = "generator", feature = "runtime")
            ))]
            "xml" => {
                let graph = xml_workload::xml_graph();
                let expected = xml_workload::xml_reference_digest(&executor, &graph, &fixture)?;
                if !options.streaming_only && cfg!(feature = "leptris") {
                    let input = xml_workload::xml_input(&fixture);
                    let batch = xml_workload::xml_batch(&executor, &graph, &fixture, &input)?;
                    workloads.push(batch);
                }
                let streaming =
                    xml_workload::xml_streaming(&executor, &graph, &fixture, options, &expected)?;
                parity &= streaming.parity.unwrap_or(false);
                memory_cap_ok &= streaming.memory_cap_ok.unwrap_or(false);
                workloads.push(streaming);
            }
            other => return fail(format!("format {other} is not available in this build")),
        }
    }

    let peak_rss_bytes = rss::peak_rss_bytes();
    let rss_cap_ok = options.streaming_only.then(|| {
        peak_rss_bytes
            .map(|bytes| bytes <= options.rss_cap_bytes as u64)
            .unwrap_or(true)
    });
    let report = json!({
        "schema": "lutaml-rs-stream-report-v1",
        "fixture": {
            "records": fixture.records,
            "record_bytes": fixture.record_bytes,
            "jsonl_line_bytes": fixture.jsonl_line_bytes,
            "jsonl_bytes": fixture.jsonl_bytes,
            "yaml_bytes": fixture.yaml_bytes(),
            "xml_bytes": fixture.xml_bytes(),
        },
        "memory_cap_bytes": options.memory_cap_bytes,
        "rss_cap_bytes": options.rss_cap_bytes,
        "peak_rss_bytes": peak_rss_bytes,
        "rss_cap_ok": rss_cap_ok,
        "streaming_only": options.streaming_only,
        "parity_scope": {
            "jsonl": "full-output",
            "yamls": "full-output",
            "xml": if cfg!(feature = "leptris") { "per-record-batch-lane" } else { "per-record-standalone-record" },
        },
        "workloads": workloads.iter().map(WorkloadRecord::to_json).collect::<Vec<_>>(),
        "parity": parity,
        "memory_cap_ok": memory_cap_ok,
    });
    let pretty = serde_json::to_string_pretty(&report).map_err(|error| error.to_string())?;
    if let Some(out) = &options.out {
        std::fs::write(out, &pretty).map_err(|error| format!("cannot write {out}: {error}"))?;
    }
    match options.format {
        OutputFormat::Json => println!("{pretty}"),
        OutputFormat::Table => {
            println!(
                "fixture: {} records x {} bytes (jsonl {} bytes, yamls {} bytes, xml {} bytes)",
                fixture.records,
                fixture.record_bytes,
                fixture.jsonl_bytes,
                fixture.yaml_bytes(),
                fixture.xml_bytes()
            );
            println!(
                "{:<26} {:>9} {:>11} {:>10} {:>9} {:>8} {:<12} output_bytes",
                "workload", "records", "wall_ms", "peak_live", "parity", "cap_ok", "digest"
            );
            for workload in &workloads {
                println!(
                    "{:<26} {:>9} {:>11} {:>10} {:>9} {:>8} {:<12} {}",
                    workload.name,
                    workload.records,
                    workload.wall_ms,
                    workload.peak_live_bytes,
                    workload
                        .parity
                        .map(|value| value.to_string())
                        .unwrap_or_else(|| "-".to_owned()),
                    workload
                        .memory_cap_ok
                        .map(|value| value.to_string())
                        .unwrap_or_else(|| "-".to_owned()),
                    workload.digest,
                    workload.output_bytes,
                );
            }
            println!(
                "memory cap: {} bytes ({}) — parity: {}",
                options.memory_cap_bytes,
                if memory_cap_ok { "ok" } else { "BREACHED" },
                if parity { "ok" } else { "MISMATCH" }
            );
            if options.streaming_only {
                println!(
                    "peak rss: {} bytes (cap {}, {})",
                    peak_rss_bytes
                        .map(|bytes| bytes.to_string())
                        .unwrap_or_else(|| "unavailable".to_owned()),
                    options.rss_cap_bytes,
                    if rss_cap_ok.unwrap_or(false) {
                        "ok"
                    } else {
                        "BREACHED"
                    }
                );
            }
        }
    }
    if !parity {
        return fail("streaming output does not match the batch path".into());
    }
    if !memory_cap_ok {
        let cap = options.memory_cap_bytes;
        return fail(format!(
            "streaming peak live bytes exceeded the memory cap of {cap} bytes"
        ));
    }
    if options.streaming_only && rss_cap_ok == Some(false) {
        return fail(format!(
            "process peak RSS {} exceeded the RSS cap of {} bytes",
            peak_rss_bytes.unwrap_or_default(),
            options.rss_cap_bytes
        ));
    }
    Ok(())
}

fn main() -> std::process::ExitCode {
    let options = match parse_args() {
        Ok(Some(options)) => options,
        Ok(None) => return std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("stream-report: {error}");
            return std::process::ExitCode::FAILURE;
        }
    };
    match run(&options) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("stream-report: {error}");
            std::process::ExitCode::FAILURE
        }
    }
}
