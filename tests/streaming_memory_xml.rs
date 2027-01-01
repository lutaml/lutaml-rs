//! Bounded-memory acceptance test for the incremental XML record lane: a
//! multi-megabyte generated XML stream is read in chunks, hydrated, emitted
//! and hashed under a configured peak live-allocation cap, with output equal
//! to the standalone record bytes. This file has its own counting global
//! allocator and a single test so no sibling test allocations pollute the
//! measurement.

#[path = "../src/bin/perf-ledger/alloc.rs"]
mod alloc;

use lutaml_rs::contracts::BuiltinType;
use lutaml_rs::executor::Executor;
use lutaml_rs::plan::{Plan, PlanGraph, ScalarType, XmlRow, XmlRowKind};
use lutaml_rs::stream::xml::{
    hydrate_xml_records, xml_record_reader, xml_record_writer, XmlEmitFraming, XmlStreamSpec,
};
use lutaml_rs::stream::{Flow, StreamOptions};
use std::io::{BufReader, Read, Write};

#[global_allocator]
static GLOBAL_ALLOCATOR: alloc::CountingAllocator = alloc::CountingAllocator;

const PLAN_ID: &str = "record@default";
const RECORDS: usize = 8_192;
const RECORD_BYTES: usize = 256;
const MEMORY_CAP_BYTES: usize = 512 * 1024;
const FNV_OFFSET: u64 = 0xcbf29ce484222325;
const FNV_PRIME: u64 = 0x100000001b3;

fn graph() -> PlanGraph {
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
    let mut graph = PlanGraph::new();
    graph.insert(
        PLAN_ID,
        Plan::xml("Record@default", Some("default".into()), record_rows, None).with_root("record"),
    );
    graph.validate().unwrap();
    graph
}

fn xml_record(index: usize, record_bytes: usize) -> String {
    let id = format!("R{index:06}");
    let title = "x".repeat(record_bytes);
    format!("<record id=\"{id}\"><title>{title}</title></record>")
}

fn xml_input_bytes() -> usize {
    "<records>".len() + "</records>".len() + RECORDS * xml_record(0, RECORD_BYTES).len()
}

fn digest_update(hash: &mut u64, bytes: &[u8]) {
    for &byte in bytes {
        *hash ^= byte as u64;
        *hash = hash.wrapping_mul(FNV_PRIME);
    }
}

/// The expected streaming output digest: every record emitted in plan row
/// order as a standalone compact document, joined by `\n` with no trailing
/// newline.
fn expected_digest() -> (u64, usize) {
    let mut hash = FNV_OFFSET;
    let mut bytes = 0usize;
    for index in 0..RECORDS {
        if index > 0 {
            digest_update(&mut hash, b"\n");
            bytes += 1;
        }
        let record = xml_record(index, RECORD_BYTES);
        digest_update(&mut hash, record.as_bytes());
        bytes += record.len();
    }
    (hash, bytes)
}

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

#[test]
fn large_xml_streams_under_a_configured_memory_cap_with_batch_parity() {
    let graph = graph();
    let executor = Executor::new();
    let spec = XmlStreamSpec::new(PLAN_ID, "record");
    let input_bytes = xml_input_bytes();
    let (expected_hash, expected_len) = expected_digest();
    let max_record_bytes = RECORD_BYTES + 128;
    let options = StreamOptions::default()
        .with_max_record_bytes(max_record_bytes)
        .with_max_records(RECORDS)
        .with_max_total_bytes(input_bytes);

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

    // Streaming path: the source generates one record at a time and the
    // reader never holds the document.
    alloc::start();
    let result = (|| -> Result<(usize, usize, usize, usize), String> {
        let source = GeneratedXml::new(RECORDS, RECORD_BYTES);
        let mut reader = xml_record_reader(
            &executor,
            &graph,
            &spec,
            BufReader::with_capacity(64 * 1024, source),
            options.clone(),
        )
        .map_err(|error| error.to_string())?;
        let mut writer = xml_record_writer(
            &executor,
            &graph,
            &spec,
            XmlEmitFraming::Records,
            Shared(std::rc::Rc::clone(&captured)),
            options.clone(),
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
    let stream_alloc = alloc::stop();
    let (records, output_bytes, peak_record_bytes, consumed_input) = result.unwrap();
    let (stream_hash, stream_len) = *captured.borrow();
    assert_eq!(records, RECORDS);
    assert_eq!(consumed_input, input_bytes);
    assert_eq!(output_bytes, expected_len);
    assert_eq!(stream_len, expected_len);
    assert_eq!(
        stream_hash, expected_hash,
        "streamed output equals the standalone record bytes"
    );
    assert!(peak_record_bytes <= max_record_bytes);
    assert!(
        stream_alloc.peak_live_bytes <= MEMORY_CAP_BYTES as u64,
        "streaming peak live bytes {} exceeded the configured cap of {} bytes",
        stream_alloc.peak_live_bytes,
        MEMORY_CAP_BYTES
    );
    assert!(stream_alloc.alloc_count > 0);

    // Materialized path for contrast: the whole document and every hydrated
    // record are held at once.
    alloc::start();
    let materialized_peak = (|| -> Result<u64, String> {
        let mut input = String::with_capacity(input_bytes);
        input.push_str("<records>");
        for index in 0..RECORDS {
            input.push_str(&xml_record(index, RECORD_BYTES));
        }
        input.push_str("</records>");
        let mut documents = Vec::with_capacity(RECORDS);
        hydrate_xml_records(
            &executor,
            &graph,
            &spec,
            input.as_bytes(),
            options,
            |document| {
                documents.push(document);
                Ok(Flow::Continue)
            },
        )
        .map_err(|error| error.to_string())?;
        let mut hash = FNV_OFFSET;
        let mut len = 0usize;
        let mut first = true;
        for document in &documents {
            let id = document
                .root_node()
                .value("id")
                .and_then(|value| value.as_text())
                .unwrap_or_default();
            let title = document
                .root_node()
                .value("title")
                .and_then(|value| value.as_text())
                .unwrap_or_default();
            if !first {
                digest_update(&mut hash, b"\n");
                len += 1;
            }
            first = false;
            let record = format!("<record id=\"{id}\"><title>{title}</title></record>");
            digest_update(&mut hash, record.as_bytes());
            len += record.len();
        }
        assert_eq!(hash, expected_hash, "materialized output digest");
        assert_eq!(len, expected_len, "materialized output length");
        Ok(alloc::stop().peak_live_bytes)
    })();
    let materialized_peak = materialized_peak.unwrap();
    assert!(
        materialized_peak > stream_alloc.peak_live_bytes * 4,
        "materialized peak {materialized_peak} should exceed streaming peak {} by a wide margin",
        stream_alloc.peak_live_bytes
    );
    assert!(
        materialized_peak > MEMORY_CAP_BYTES as u64,
        "materialized peak {materialized_peak} should exceed the streaming cap {MEMORY_CAP_BYTES}"
    );
    eprintln!(
        "xml streaming peak {} bytes ({} allocations, {} bytes total) vs materialized peak {} bytes (cap {} bytes)",
        stream_alloc.peak_live_bytes,
        stream_alloc.alloc_count,
        stream_alloc.alloc_bytes,
        materialized_peak,
        MEMORY_CAP_BYTES
    );
}
