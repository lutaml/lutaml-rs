//! Bounded-memory acceptance test: a multi-megabyte generated JSONL stream
//! is processed under a configured peak live-allocation cap with output equal
//! to the batch path. This file has its own counting global allocator and a
//! single test so no sibling test allocations pollute the measurement.

#[path = "../src/bin/perf-ledger/alloc.rs"]
mod alloc;

use lutaml_rs::contracts::BuiltinType;
use lutaml_rs::executor::Executor;
use lutaml_rs::plan::{
    AbsentAction, KvRow, Plan, PlanFormat, PlanGraph, RenderNil, ScalarType, UnmappedRow,
};
use lutaml_rs::stream::jsonl::{jsonl_reader, jsonl_writer};
use lutaml_rs::stream::StreamOptions;
use lutaml_rs::value::Value;
use std::collections::BTreeSet;
use std::io::{BufReader, Read, Write};
use std::time::{Duration, Instant};

#[global_allocator]
static GLOBAL_ALLOCATOR: alloc::CountingAllocator = alloc::CountingAllocator;

const PLAN_ID: &str = "record@default";
const RECORDS: usize = 8_192;
const RECORD_BYTES: usize = 256;
const MEMORY_CAP_BYTES: usize = 512 * 1024;
const FNV_OFFSET: u64 = 0xcbf29ce484222325;
const FNV_PRIME: u64 = 0x100000001b3;

fn scalar_row(wire: &str, attribute: &str) -> KvRow {
    KvRow::Scalar {
        wire: wire.into(),
        attribute: attribute.into(),
        scalar_type: ScalarType::Builtin(BuiltinType::String),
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

fn graph() -> PlanGraph {
    let rows = vec![
        scalar_row("id", "id"),
        scalar_row("code", "code"),
        scalar_row("title", "title"),
    ];
    let mut graph = PlanGraph::new();
    graph.insert(
        PLAN_ID,
        Plan::kv(
            PlanFormat::Jsonl,
            "Record",
            Some("default".into()),
            rows,
            Some(UnmappedRow {
                target: "extra".into(),
                claimed: BTreeSet::from(["id".into(), "code".into(), "title".into()]),
            }),
        ),
    );
    graph.validate().unwrap();
    graph
}

fn record_line(index: usize) -> String {
    let id = format!("R{index:06}");
    let code = format!("STD-{index:06}");
    let overhead =
        format!("{{\"id\":\"{id}\",\"code\":\"{code}\",\"title\":\"\",\"note\":\"complement\"}}")
            .len();
    let title = "x".repeat(RECORD_BYTES.saturating_sub(overhead).max(1));
    format!("{{\"id\":\"{id}\",\"code\":\"{code}\",\"title\":\"{title}\",\"note\":\"complement\"}}")
}

fn digest_update(hash: &mut u64, bytes: &[u8]) {
    for &byte in bytes {
        *hash ^= byte as u64;
        *hash = hash.wrapping_mul(FNV_PRIME);
    }
}

/// The expected streaming output digest: every valid line emitted in plan row
/// order with the unmapped `note` complement appended, joined by `\n` with no
/// trailing newline (identical to the batch path).
fn expected_digest() -> (u64, usize) {
    let mut hash = FNV_OFFSET;
    let mut bytes = 0usize;
    for index in 0..RECORDS {
        if index > 0 {
            digest_update(&mut hash, b"\n");
            bytes += 1;
        }
        let line = record_line(index);
        digest_update(&mut hash, line.as_bytes());
        bytes += line.len();
    }
    (hash, bytes)
}

struct GeneratedJsonl {
    next: usize,
    line: String,
    position: usize,
}

impl GeneratedJsonl {
    fn new() -> Self {
        Self {
            next: 0,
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
                if self.next >= RECORDS {
                    break;
                }
                let mut line = record_line(self.next);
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

#[test]
fn large_jsonl_streams_under_a_configured_memory_cap_with_batch_parity() {
    let graph = graph();
    let executor = Executor::new();
    let input_bytes = RECORDS * (RECORD_BYTES + 1);
    let (expected_hash, expected_len) = expected_digest();

    // Streaming path, measured with the counting allocator: the lazy reader
    // never materializes the fixture, and each record is dropped before the
    // next is read.
    let options = StreamOptions::default()
        .with_max_record_bytes(RECORD_BYTES + 16)
        .with_max_records(RECORDS)
        .with_max_total_bytes(input_bytes)
        .with_max_duration(Duration::from_secs(120));
    let started = Instant::now();
    let captured = std::rc::Rc::new(std::cell::RefCell::new((FNV_OFFSET, 0usize)));
    struct Shared(std::rc::Rc<std::cell::RefCell<(u64, usize)>>);
    impl Write for Shared {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            let mut state = self.0.borrow_mut();
            digest_update(&mut state.0, buf);
            state.1 += buf.len();
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    alloc::start();
    let result = (|| -> Result<(usize, usize, usize, usize), String> {
        let source = GeneratedJsonl::new();
        let mut reader = jsonl_reader(
            &executor,
            &graph,
            PLAN_ID,
            BufReader::with_capacity(64 * 1024, source),
            options.clone(),
        )
        .map_err(|error| error.to_string())?;
        let mut writer = jsonl_writer(
            &executor,
            &graph,
            PLAN_ID,
            Shared(std::rc::Rc::clone(&captured)),
            options,
        )
        .map_err(|error| error.to_string())?;
        while let Some(record) = reader.next_record() {
            let document = record.map_err(|error| error.to_string())?;
            writer
                .write_record(&document)
                .map_err(|error| error.to_string())?;
        }
        let reader_stats = reader.stats();
        drop(reader);
        let stats = writer.finish().map_err(|error| error.to_string())?;
        Ok((
            stats.records,
            stats.output_bytes,
            reader_stats.peak_record_bytes.max(stats.peak_record_bytes),
            reader_stats.input_bytes,
        ))
    })();
    let stream_wall = started.elapsed();
    let stream_alloc = alloc::stop();
    let (records, output_bytes, peak_record_bytes, consumed_input) = result.unwrap();
    let (stream_hash, stream_len) = *captured.borrow();
    assert_eq!(records, RECORDS);
    assert_eq!(consumed_input, input_bytes);
    assert_eq!(output_bytes, expected_len);
    assert_eq!(stream_len, expected_len);
    assert_eq!(
        stream_hash, expected_hash,
        "streamed output equals the batch path"
    );
    assert!(peak_record_bytes <= RECORD_BYTES + 16);
    assert!(
        stream_alloc.peak_live_bytes <= MEMORY_CAP_BYTES as u64,
        "streaming peak live bytes {} exceeded the configured cap of {} bytes",
        stream_alloc.peak_live_bytes,
        MEMORY_CAP_BYTES
    );
    assert!(stream_alloc.alloc_count > 0);
    assert!(stream_alloc.alloc_bytes >= stream_alloc.peak_live_bytes);

    // Batch path for contrast: the same bytes materialized, hydrated and
    // emitted in memory peak far above the streaming ceiling.
    alloc::start();
    let batch_peak = (|| -> Result<u64, String> {
        let mut input = String::with_capacity(input_bytes);
        for index in 0..RECORDS {
            input.push_str(&record_line(index));
            input.push('\n');
        }
        let mut documents = Vec::with_capacity(RECORDS);
        for line in input.split('\n') {
            if line.trim().is_empty() {
                continue;
            }
            let value = Value::parse_json(line).map_err(|error| error.to_string())?;
            documents.push(
                executor
                    .hydrate(&graph, PLAN_ID, &value)
                    .map_err(|error| error.to_string())?,
            );
        }
        let mut hash = FNV_OFFSET;
        let mut len = 0usize;
        let mut first = true;
        for document in &documents {
            let emitted = executor
                .emit(&graph, PLAN_ID, document)
                .map_err(|error| error.to_string())?;
            if !first {
                digest_update(&mut hash, b"\n");
                len += 1;
            }
            first = false;
            let text = emitted.to_json_string();
            digest_update(&mut hash, text.as_bytes());
            len += text.len();
        }
        assert_eq!(hash, expected_hash, "batch output digest");
        assert_eq!(len, expected_len, "batch output length");
        Ok(alloc::stop().peak_live_bytes)
    })();
    let batch_peak = batch_peak.unwrap();
    assert!(
        batch_peak > stream_alloc.peak_live_bytes * 4,
        "batch peak {batch_peak} should exceed streaming peak {} by a wide margin",
        stream_alloc.peak_live_bytes
    );
    assert!(
        batch_peak > MEMORY_CAP_BYTES as u64,
        "batch peak {batch_peak} should exceed the streaming cap {MEMORY_CAP_BYTES}"
    );
    eprintln!(
        "streaming peak {} bytes ({} allocations, {} bytes total) vs batch peak {} bytes (cap {} bytes), stream wall {:?}",
        stream_alloc.peak_live_bytes,
        stream_alloc.alloc_count,
        stream_alloc.alloc_bytes,
        batch_peak,
        MEMORY_CAP_BYTES,
        stream_wall
    );
}
