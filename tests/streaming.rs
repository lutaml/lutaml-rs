//! Bounded-memory streaming over the plan executor: JSONL incremental
//! readers/writers, YAMLS document streaming, XML record streaming, bounds,
//! cancellation, backpressure, complement preservation, refusals and
//! capability probes.

use lutaml_rs::capability;
use lutaml_rs::contracts::BuiltinType;
use lutaml_rs::executor::{ExecutionError, Executor, HydratedDocument};
use lutaml_rs::plan::{
    AbsentAction, KvRow, Plan, PlanFormat, PlanGraph, RenderNil, ScalarType, UnmappedRow,
};
use lutaml_rs::stream::jsonl::{
    jsonl_reader, jsonl_reader_with_warnings, jsonl_writer, pump_jsonl, write_jsonl, JsonlReader,
};
use lutaml_rs::stream::{
    capabilities, capability as stream_capability, pump, refusal_clauses, require_stream_format,
    CancelToken, Flow, StreamError, StreamFormat, StreamOptions,
};
use lutaml_rs::value::Value;
use std::collections::BTreeSet;
use std::io::{BufRead, Cursor, Write};
use std::time::Duration;

fn scalar_row(wire: &str, attribute: &str, builtin: BuiltinType, collection: bool) -> KvRow {
    KvRow::Scalar {
        wire: wire.into(),
        attribute: attribute.into(),
        scalar_type: ScalarType::Builtin(builtin),
        collection,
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
        scalar_row("id", "id", BuiltinType::String, false),
        scalar_row("code", "code", BuiltinType::String, false),
        scalar_row("title", "title", BuiltinType::String, false),
    ]
}

fn record_graph(format: PlanFormat, unmapped: bool) -> PlanGraph {
    let unmapped = unmapped.then(|| UnmappedRow {
        target: "extra".into(),
        claimed: BTreeSet::from(["id".into(), "code".into(), "title".into()]),
    });
    let mut graph = PlanGraph::new();
    graph.insert(
        "record@default",
        Plan::kv(
            format,
            "Record",
            Some("default".into()),
            record_rows(),
            unmapped,
        ),
    );
    graph.validate().unwrap();
    graph
}

fn jsonl_graph() -> PlanGraph {
    record_graph(PlanFormat::Jsonl, true)
}

const PLAN_ID: &str = "record@default";

/// Batch-equivalent JSONL hydration with the exact `hydrate_stream_lane`
/// JSONL semantics (split on `\n`, skip blanks, parse with `Value::parse_json`,
/// warn and skip malformed lines).
fn batch_jsonl_hydrate(
    executor: &Executor,
    graph: &PlanGraph,
    input: &str,
    warn: &mut dyn FnMut(&str),
) -> Vec<HydratedDocument> {
    let mut documents = Vec::new();
    for line in input.split('\n') {
        if line.trim().is_empty() {
            continue;
        }
        let value = match Value::parse_json(line) {
            Ok(value) => value,
            Err(error) => {
                warn(&format!("Skipping invalid line: {error}"));
                continue;
            }
        };
        documents.push(executor.hydrate(graph, PLAN_ID, &value).unwrap());
    }
    documents
}

/// Batch-equivalent JSONL emission with the exact `emit_stream_lane` JSONL
/// framing (records joined by `\n`, no trailing newline). The fixture rows are
/// string scalars, so `ruby_stream_value` is the identity here.
fn batch_jsonl_emit(
    executor: &Executor,
    graph: &PlanGraph,
    documents: &[HydratedDocument],
) -> String {
    documents
        .iter()
        .map(|document| {
            executor
                .emit(graph, PLAN_ID, document)
                .unwrap()
                .to_json_string()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn stream_roundtrip(
    executor: &Executor,
    graph: &PlanGraph,
    input: &[u8],
    options: StreamOptions,
    warn: &mut dyn FnMut(&str),
) -> Result<(String, lutaml_rs::stream::StreamStats), StreamError> {
    let mut reader = jsonl_reader_with_warnings(
        executor,
        graph,
        PLAN_ID,
        Cursor::new(input),
        options.clone(),
        warn,
    )?;
    let mut out = Vec::new();
    let mut writer = jsonl_writer(executor, graph, PLAN_ID, &mut out, options)?;
    while let Some(record) = reader.next_record() {
        let document = record?;
        writer.write_record(&document)?;
    }
    let reader_stats = reader.stats();
    drop(reader);
    let mut writer_stats = writer.finish()?;
    writer_stats.records = reader_stats.records;
    writer_stats.skipped = reader_stats.skipped;
    writer_stats.input_bytes = reader_stats.input_bytes;
    writer_stats.peak_record_bytes = reader_stats
        .peak_record_bytes
        .max(writer_stats.peak_record_bytes);
    Ok((String::from_utf8(out).unwrap(), writer_stats))
}

// ---- JSONL -----------------------------------------------------------------

#[test]
fn jsonl_streaming_matches_batch_for_edge_case_fixtures() {
    let graph = jsonl_graph();
    let executor = Executor::new();
    let inputs = [
        "{\"id\":\"1\",\"code\":\"A\",\"title\":\"one\"}\n{\"id\":\"2\",\"code\":\"B\",\"title\":\"two\"}\n",
        "{\"id\":\"1\",\"code\":\"A\",\"title\":\"one\"}\n\n{\"id\":\"2\",\"code\":\"B\",\"title\":\"two\"}\n\n\n",
        "{\"id\":\"1\",\"code\":\"A\",\"title\":\"one\"}\r\n{\"id\":\"2\",\"code\":\"B\",\"title\":\"two\"}\r\n",
        "{\"id\":\"1\",\"code\":\"A\",\"title\":\"one\"}\nnot json\n{\"id\":\"2\",\"code\":\"B\",\"title\":\"two\"}\n",
        "{\"id\":\"1\",\"code\":\"A\",\"title\":\"one\"}",
        "",
        "\n\n\n",
    ];
    for (case, input) in inputs.iter().enumerate() {
        let mut batch_warnings = Vec::new();
        let batch_docs = batch_jsonl_hydrate(&executor, &graph, input, &mut |message| {
            batch_warnings.push(message.to_owned())
        });
        let batch_output = batch_jsonl_emit(&executor, &graph, &batch_docs);
        let mut stream_warnings = Vec::new();
        let (stream_output, stats) = stream_roundtrip(
            &executor,
            &graph,
            input.as_bytes(),
            StreamOptions::default(),
            &mut |message| stream_warnings.push(message.to_owned()),
        )
        .unwrap();
        assert_eq!(stream_output, batch_output, "case {case}");
        assert_eq!(stream_warnings, batch_warnings, "case {case}");
        assert_eq!(stats.records, batch_docs.len(), "case {case}");
        assert_eq!(stats.skipped, batch_warnings.len(), "case {case}");
        assert!(!stream_output.ends_with('\n'), "case {case}");
    }
}

#[test]
fn jsonl_streaming_preserves_unmapped_complement_like_batch() {
    let graph = jsonl_graph();
    let executor = Executor::new();
    let input = concat!(
        "{\"id\":\"1\",\"code\":\"A\",\"title\":\"one\",\"note\":\"kept\",\"nested\":{\"x\":1}}\n",
        "{\"id\":\"2\",\"code\":\"B\",\"title\":\"two\",\"extraFlag\":true}\n"
    );
    let batch_docs = batch_jsonl_hydrate(&executor, &graph, input, &mut |_| {});
    assert_eq!(batch_docs.len(), 2);
    let batch_output = batch_jsonl_emit(&executor, &graph, &batch_docs);
    let (stream_output, stats) = stream_roundtrip(
        &executor,
        &graph,
        input.as_bytes(),
        StreamOptions::default(),
        &mut |_| {},
    )
    .unwrap();
    assert_eq!(stream_output, batch_output);
    assert_eq!(stats.records, 2);
    assert!(stream_output.contains("\"note\":\"kept\""));
    assert!(stream_output.contains("\"nested\":{\"x\":1}"));
    assert!(stream_output.contains("\"extraFlag\":true"));
    // A plan without an unmapped row drops the extras in both paths.
    let plain = record_graph(PlanFormat::Jsonl, false);
    let plain_batch = batch_jsonl_hydrate(&executor, &plain, input, &mut |_| {});
    let plain_batch_output = batch_jsonl_emit(&executor, &plain, &plain_batch);
    let (plain_stream, _) = stream_roundtrip(
        &executor,
        &plain,
        input.as_bytes(),
        StreamOptions::default(),
        &mut |_| {},
    )
    .unwrap();
    assert_eq!(plain_stream, plain_batch_output);
    assert!(!plain_stream.contains("note"));
}

#[test]
fn jsonl_record_and_byte_bounds_are_enforced() {
    let graph = jsonl_graph();
    let executor = Executor::new();
    let input = concat!(
        "{\"id\":\"1\",\"code\":\"A\",\"title\":\"one\"}\n",
        "{\"id\":\"2\",\"code\":\"B\",\"title\":\"two\"}\n",
        "{\"id\":\"3\",\"code\":\"C\",\"title\":\"three\"}\n"
    );
    // max_record_bytes below the record size fails before hydration.
    let error = stream_roundtrip(
        &executor,
        &graph,
        input.as_bytes(),
        StreamOptions::default().with_max_record_bytes(20),
        &mut |_| {},
    )
    .unwrap_err();
    assert!(matches!(
        error,
        StreamError::RecordTooLarge { limit: 20, .. }
    ));
    assert_eq!(error.refusal_clause_id(), None);

    // A cap above the record size succeeds and records the peak.
    let (_, stats) = stream_roundtrip(
        &executor,
        &graph,
        input.as_bytes(),
        StreamOptions::default().with_max_record_bytes(64),
        &mut |_| {},
    )
    .unwrap();
    assert_eq!(stats.records, 3);
    assert!(stats.peak_record_bytes <= 64);

    // max_records stops the fourth record.
    let error = stream_roundtrip(
        &executor,
        &graph,
        input.as_bytes(),
        StreamOptions::default().with_max_records(2),
        &mut |_| {},
    )
    .unwrap_err();
    assert_eq!(error, StreamError::RecordLimit { limit: 2 });
    let (_, stats) = stream_roundtrip(
        &executor,
        &graph,
        input.as_bytes(),
        StreamOptions::default().with_max_records(3),
        &mut |_| {},
    )
    .unwrap();
    assert_eq!(stats.records, 3);

    // max_total_bytes covers reader bytes including separators.
    let error = stream_roundtrip(
        &executor,
        &graph,
        input.as_bytes(),
        StreamOptions::default().with_max_total_bytes(input.len() - 1),
        &mut |_| {},
    )
    .unwrap_err();
    assert!(matches!(error, StreamError::ByteLimit { .. }));
    let (_, stats) = stream_roundtrip(
        &executor,
        &graph,
        input.as_bytes(),
        StreamOptions::default().with_max_total_bytes(input.len()),
        &mut |_| {},
    )
    .unwrap();
    assert_eq!(stats.input_bytes, input.len());
}

#[test]
fn jsonl_writer_bounds_fail_before_writing() {
    let graph = jsonl_graph();
    let executor = Executor::new();
    let input = "{\"id\":\"1\",\"code\":\"A\",\"title\":\"one\"}\n";
    let docs = batch_jsonl_hydrate(&executor, &graph, input, &mut |_| {});
    let mut out = Vec::new();
    let mut writer = jsonl_writer(
        &executor,
        &graph,
        PLAN_ID,
        &mut out,
        StreamOptions::default().with_max_record_bytes(10),
    )
    .unwrap();
    let error = writer.write_record(&docs[0]).unwrap_err();
    assert!(matches!(
        error,
        StreamError::RecordTooLarge { limit: 10, .. }
    ));
    assert!(out.is_empty(), "nothing is written past the bound");

    let mut out = Vec::new();
    let mut writer = jsonl_writer(
        &executor,
        &graph,
        PLAN_ID,
        &mut out,
        StreamOptions::default().with_max_records(1),
    )
    .unwrap();
    writer.write_record(&docs[0]).unwrap();
    let error = writer.write_record(&docs[0]).unwrap_err();
    assert_eq!(error, StreamError::RecordLimit { limit: 1 });
    let stats = writer.finish().unwrap();
    assert_eq!(stats.records, 1);
    assert_eq!(stats.output_bytes, input.trim_end().len());
}

#[test]
fn jsonl_cancellation_timeout_and_backpressure() {
    let graph = jsonl_graph();
    let executor = Executor::new();
    let input = concat!(
        "{\"id\":\"1\",\"code\":\"A\",\"title\":\"one\"}\n",
        "{\"id\":\"2\",\"code\":\"B\",\"title\":\"two\"}\n",
        "{\"id\":\"3\",\"code\":\"C\",\"title\":\"three\"}\n"
    );
    // Pre-cancelled token.
    let token = CancelToken::new();
    token.cancel();
    let error = stream_roundtrip(
        &executor,
        &graph,
        input.as_bytes(),
        StreamOptions::default().with_cancel(token),
        &mut |_| {},
    )
    .unwrap_err();
    assert_eq!(error, StreamError::Cancelled);
    assert_eq!(error.to_string(), "stream cancelled");

    // Cancel from inside the sink: the next record observes it.
    let token = CancelToken::new();
    let mut reader = jsonl_reader(
        &executor,
        &graph,
        PLAN_ID,
        Cursor::new(input.as_bytes()),
        StreamOptions::default().with_cancel(token.clone()),
    )
    .unwrap();
    let error = pump(&mut reader, |_document| {
        token.cancel();
        Ok(Flow::Continue)
    })
    .unwrap_err();
    assert_eq!(error, StreamError::Cancelled);
    assert_eq!(reader.stats().records, 1);

    // Zero duration is an immediate wall-clock bound.
    let error = stream_roundtrip(
        &executor,
        &graph,
        input.as_bytes(),
        StreamOptions::default().with_max_duration(Duration::ZERO),
        &mut |_| {},
    )
    .unwrap_err();
    assert!(matches!(error, StreamError::TimeLimit { limit_ms: 0 }));

    // Flow::Stop is backpressure: the stream stops after the requested record.
    let mut reader = jsonl_reader(
        &executor,
        &graph,
        PLAN_ID,
        Cursor::new(input.as_bytes()),
        StreamOptions::default(),
    )
    .unwrap();
    let mut seen = 0;
    let stats = pump(&mut reader, |_document| {
        seen += 1;
        Ok(Flow::Stop)
    })
    .unwrap();
    assert_eq!(seen, 1);
    assert_eq!(stats.records, 1);
    assert!(stats.stopped);

    // A sink error propagates and stops the stream.
    let mut reader = jsonl_reader(
        &executor,
        &graph,
        PLAN_ID,
        Cursor::new(input.as_bytes()),
        StreamOptions::default(),
    )
    .unwrap();
    let error = pump(&mut reader, |_document| Err(StreamError::Cancelled)).unwrap_err();
    assert_eq!(error, StreamError::Cancelled);
}

struct FailingWriter {
    allowed: usize,
}

impl Write for FailingWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if buf.len() > self.allowed {
            return Err(std::io::Error::other("sink full"));
        }
        self.allowed -= buf.len();
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[test]
fn jsonl_writer_propagates_sink_errors_as_io() {
    let graph = jsonl_graph();
    let executor = Executor::new();
    let input = "{\"id\":\"1\",\"code\":\"A\",\"title\":\"one\"}\n";
    let docs = batch_jsonl_hydrate(&executor, &graph, input, &mut |_| {});
    let mut writer = jsonl_writer(
        &executor,
        &graph,
        PLAN_ID,
        FailingWriter { allowed: 4 },
        StreamOptions::default(),
    )
    .unwrap();
    let error = writer.write_record(&docs[0]).unwrap_err();
    assert!(matches!(error, StreamError::Io { .. }));
    assert!(error.to_string().contains("sink full"));
}

#[test]
fn jsonl_convenience_writers_and_cross_reader_plan_format_check() {
    let graph = jsonl_graph();
    let executor = Executor::new();
    let input = "{\"id\":\"1\",\"code\":\"A\",\"title\":\"one\"}\n{\"id\":\"2\",\"code\":\"B\",\"title\":\"two\"}\n";
    let docs = batch_jsonl_hydrate(&executor, &graph, input, &mut |_| {});
    let mut out = Vec::new();
    let stats = write_jsonl(
        &executor,
        &graph,
        PLAN_ID,
        &mut out,
        docs.clone(),
        StreamOptions::default(),
    )
    .unwrap();
    assert_eq!(stats.records, 2);
    assert_eq!(String::from_utf8(out.clone()).unwrap(), input.trim_end());

    let mut reader = jsonl_reader(
        &executor,
        &graph,
        PLAN_ID,
        Cursor::new(input.as_bytes()),
        StreamOptions::default(),
    )
    .unwrap();
    let mut piped = Vec::new();
    let stats = pump_jsonl(
        &executor,
        &graph,
        PLAN_ID,
        &mut piped,
        &mut reader,
        StreamOptions::default(),
    )
    .unwrap();
    assert_eq!(stats.records, 2);
    assert_eq!(piped, out);

    // A single-document plan refuses streaming with `stream.full-tree-required`.
    let json_graph = record_graph(PlanFormat::Json, false);
    let error = jsonl_reader(
        &executor,
        &json_graph,
        PLAN_ID,
        Cursor::new(input.as_bytes()),
        StreamOptions::default(),
    )
    .err()
    .unwrap();
    assert_eq!(error.refusal_clause_id(), Some("stream.full-tree-required"));
    let contract = error.to_contract_error();
    assert_eq!(
        contract.refusal_clause(),
        Some("stream.full-tree-required"),
        "contract detail carries the structured clause marker"
    );
    assert_eq!(contract.rule.as_deref(), Some("stream.full-tree-required"));

    // A plan id absent from the graph surfaces as an execution error.
    let error = jsonl_reader(
        &executor,
        &graph,
        "missing@default",
        Cursor::new(input.as_bytes()),
        StreamOptions::default(),
    )
    .err()
    .unwrap();
    assert!(matches!(
        error,
        StreamError::Execution(ExecutionError::UnknownPlan { .. })
    ));

    // A YAMLS plan given to the JSONL reader is a format mismatch, not a
    // whole-tree refusal.
    let yamls_graph = record_graph(PlanFormat::Yamls, false);
    let error = jsonl_reader(
        &executor,
        &yamls_graph,
        PLAN_ID,
        Cursor::new(input.as_bytes()),
        StreamOptions::default(),
    )
    .err()
    .unwrap();
    assert_eq!(
        error,
        StreamError::PlanFormat {
            plan_id: PLAN_ID.into(),
            expected: PlanFormat::Jsonl,
            found: PlanFormat::Yamls,
        }
    );
}

struct ChunkedReader {
    data: Vec<u8>,
    pos: usize,
    chunk: usize,
}

impl std::io::Read for ChunkedReader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let remaining = &self.data[self.pos..];
        let take = remaining.len().min(buf.len()).min(self.chunk);
        buf[..take].copy_from_slice(&remaining[..take]);
        self.pos += take;
        Ok(take)
    }
}

impl BufRead for ChunkedReader {
    fn fill_buf(&mut self) -> std::io::Result<&[u8]> {
        let end = (self.pos + self.chunk).min(self.data.len());
        Ok(&self.data[self.pos..end])
    }

    fn consume(&mut self, amount: usize) {
        self.pos += amount;
    }
}

#[test]
fn jsonl_reader_reads_lines_across_tiny_buffer_chunks() {
    let graph = jsonl_graph();
    let executor = Executor::new();
    let input = "{\"id\":\"1\",\"code\":\"A\",\"title\":\"one\"}\n{\"id\":\"2\",\"code\":\"B\",\"title\":\"two\"}";
    let reader = ChunkedReader {
        data: input.as_bytes().to_vec(),
        pos: 0,
        chunk: 3,
    };
    let mut stream =
        jsonl_reader(&executor, &graph, PLAN_ID, reader, StreamOptions::default()).unwrap();
    let mut documents = Vec::new();
    while let Some(record) = stream.next_record() {
        documents.push(record.unwrap());
    }
    assert_eq!(documents.len(), 2);
    assert_eq!(stream.stats().records, 2);
    let output = batch_jsonl_emit(&executor, &graph, &documents);
    assert_eq!(output, input);
}

// ---- Capability, refusal and wire helpers ----------------------------------

#[test]
fn stream_capability_probes_and_refusal_clauses_are_stable() {
    let caps = capabilities();
    assert_eq!(caps.len(), 7);
    let jsonl = stream_capability(PlanFormat::Jsonl);
    assert!(jsonl.available);
    assert_eq!(jsonl.lane, Some("host"));
    assert_eq!(jsonl.shape, "jsonl-record-stream");
    assert_eq!(jsonl.refused_clause, None);
    for format in [
        PlanFormat::Json,
        PlanFormat::Yaml,
        PlanFormat::Toml,
        PlanFormat::Hash,
    ] {
        let capability = stream_capability(format);
        assert!(!capability.available, "{format}");
        assert_eq!(capability.shape, "single-document");
        assert_eq!(
            capability.refused_clause,
            Some("stream.full-tree-required"),
            "{format}"
        );
        let error = require_stream_format(format).unwrap_err();
        assert_eq!(
            error.refusal_clause_id(),
            Some("stream.full-tree-required"),
            "{format}"
        );
    }
    assert_eq!(
        require_stream_format(PlanFormat::Jsonl),
        Ok(StreamFormat::Jsonl)
    );
    let yamls = stream_capability(PlanFormat::Yamls);
    assert_eq!(yamls.available, cfg!(feature = "yaml"));
    assert_eq!(yamls.lane, Some("yeptris"));
    let xml = stream_capability(PlanFormat::Xml);
    assert_eq!(xml.available, lutaml_rs::stream::XML_STREAM_LANE_AVAILABLE);
    assert_eq!(xml.lane, Some("leptris"));
    if !cfg!(feature = "yaml") {
        assert_eq!(yamls.refused_clause, Some("stream.lane-unavailable"));
        let error = require_stream_format(PlanFormat::Yamls).unwrap_err();
        assert_eq!(error.refusal_clause_id(), Some("stream.lane-unavailable"));
        assert!(matches!(
            error,
            StreamError::LaneUnavailable {
                format: PlanFormat::Yamls,
                lane: "yeptris"
            }
        ));
        let contract = error.to_contract_error();
        assert_eq!(contract.refusal_clause(), Some("stream.lane-unavailable"));
    }
    if lutaml_rs::stream::XML_STREAM_LANE_AVAILABLE {
        assert_eq!(xml.refused_clause, None);
        assert_eq!(
            require_stream_format(PlanFormat::Xml),
            Ok(StreamFormat::Xml)
        );
    } else {
        assert_eq!(xml.refused_clause, Some("stream.lane-unavailable"));
        let error = require_stream_format(PlanFormat::Xml).unwrap_err();
        assert_eq!(error.refusal_clause_id(), Some("stream.lane-unavailable"));
        assert!(matches!(
            error,
            StreamError::LaneUnavailable {
                format: PlanFormat::Xml,
                lane: "leptris"
            }
        ));
    }

    // Every streaming clause is in the shared capability catalogue and
    // resolves back from its structured detail line.
    let ids: Vec<&str> = refusal_clauses().iter().map(|clause| clause.id).collect();
    assert_eq!(
        ids,
        vec![
            "stream.full-tree-required",
            "stream.lane-unavailable",
            "stream.xml.unsupported-root-content",
            "stream.xml.wrapper-emit",
        ]
    );
    for clause in refusal_clauses() {
        assert!(
            capability::clause_by_id(clause.id).is_some(),
            "{}",
            clause.id
        );
        let detail = capability::clause_detail(clause, "probe");
        assert_eq!(capability::parse_refusal_clause(&detail), Some(clause.id));
        assert!(capability::lookup(clause.id).is_some(), "{}", clause.id);
        assert!(
            capability::refusal_clause(clause.id).is_some(),
            "{}",
            clause.id
        );
    }
    // The execution matrix advertises streaming as a partial capability.
    let entry = capability::lookup("execution.streaming").unwrap();
    assert_eq!(entry.status, capability::CapabilityStatus::Partial);
    assert!(!entry.is_supported());
}

#[test]
fn stream_options_wire_round_trips_and_rejects_bad_json() {
    let options = StreamOptions::default()
        .with_max_record_bytes(1024)
        .with_max_records(10)
        .with_max_total_bytes(65536)
        .with_max_duration(Duration::from_millis(250));
    let wire = serde_json::to_string(&options.to_wire()).unwrap();
    let parsed = StreamOptions::from_json(&wire).unwrap();
    assert_eq!(parsed.max_record_bytes, Some(1024));
    assert_eq!(parsed.max_records, Some(10));
    assert_eq!(parsed.max_total_bytes, Some(65536));
    assert_eq!(parsed.max_duration, Some(Duration::from_millis(250)));
    assert!(parsed.cancel.is_none());
    let defaults = StreamOptions::from_json("").unwrap();
    assert_eq!(defaults.max_record_bytes, None);
    assert_eq!(defaults.max_records, None);
    let error = StreamOptions::from_json("{").unwrap_err();
    assert!(matches!(error, StreamError::InvalidInput { .. }));
    let wire_output = parsed.to_wire();
    assert_eq!(wire_output.max_duration_ms, Some(250));
}

#[test]
fn stream_stats_and_errors_serialize_for_bindings() {
    let stats = lutaml_rs::stream::StreamStats {
        records: 3,
        skipped: 1,
        input_bytes: 120,
        output_bytes: 100,
        peak_record_bytes: 40,
        elapsed_ms: 2,
        stopped: false,
    };
    let json: serde_json::Value = serde_json::from_str(&stats.to_json()).unwrap();
    assert_eq!(json["records"], 3);
    assert_eq!(json["skipped"], 1);
    assert_eq!(json["peak_record_bytes"], 40);

    let refused = StreamError::Refused {
        clause: &capability::STREAM_XML_WRAPPER_EMIT,
        detail: "wrapper".into(),
    };
    let contract = refused.to_contract_error();
    assert_eq!(contract.refusal_clause(), Some("stream.xml.wrapper-emit"));
    assert!(refused
        .to_string()
        .starts_with("refused clause stream.xml.wrapper-emit: "));
    let io = StreamError::from(std::io::Error::other("boom"));
    assert_eq!(
        io,
        StreamError::Io {
            detail: "boom".into()
        }
    );
}

#[test]
fn jsonl_reader_accumulates_peak_record_bytes_and_reports_stats() {
    let graph = jsonl_graph();
    let executor = Executor::new();
    let input = "{\"id\":\"1\",\"code\":\"A\",\"title\":\"one\"}\n{\"id\":\"2\",\"code\":\"B\",\"title\":\"two-longer\"}\n";
    let mut reader: JsonlReader<'_, _> = jsonl_reader(
        &executor,
        &graph,
        PLAN_ID,
        Cursor::new(input.as_bytes()),
        StreamOptions::default(),
    )
    .unwrap();
    let first = reader.next_record().unwrap().unwrap();
    assert_eq!(reader.stats().records, 1);
    assert_eq!(
        first.root_node().value("id").and_then(|v| v.as_text()),
        Some("1")
    );
    let second = reader.next_record().unwrap().unwrap();
    assert_eq!(
        second.root_node().value("id").and_then(|v| v.as_text()),
        Some("2")
    );
    assert!(reader.next_record().is_none());
    assert!(reader.next_record().is_none(), "stream is fused at end");
    let stats = reader.stats();
    assert_eq!(stats.records, 2);
    assert_eq!(stats.input_bytes, input.len());
    let longest = input.split('\n').map(str::len).max().unwrap();
    assert_eq!(stats.peak_record_bytes, longest);
}

#[cfg(feature = "yaml")]
#[test]
fn jsonl_streaming_matches_batch_lane_bytes() {
    // The batch JSONL lane needs the yaml feature compiled in; compare the
    // streaming pipeline byte-for-byte against `hydrate_stream_lane` /
    // `emit_stream_lane` (including numeric scalar coercion and complements).
    let rows = vec![
        scalar_row("id", "id", BuiltinType::Integer, false),
        scalar_row("ratio", "ratio", BuiltinType::Float, false),
        scalar_row("title", "title", BuiltinType::String, false),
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
                claimed: BTreeSet::from(["id".into(), "ratio".into(), "title".into()]),
            }),
        ),
    );
    graph.validate().unwrap();
    let executor = Executor::new();
    let input = concat!(
        "{\"id\":1,\"ratio\":0.5,\"title\":\"one\",\"note\":\"x\"}\n",
        "bad line\n",
        "{\"id\":2,\"ratio\":1.25,\"title\":\"two\"}\n\n"
    );
    let batch_docs = executor
        .hydrate_stream_lane(&graph, PLAN_ID, input.as_bytes())
        .unwrap();
    let batch_output = executor
        .emit_stream_lane(&graph, PLAN_ID, &batch_docs)
        .unwrap();
    let (stream_output, stats) = stream_roundtrip(
        &executor,
        &graph,
        input.as_bytes(),
        StreamOptions::default(),
        &mut |_| {},
    )
    .unwrap();
    assert_eq!(stream_output.as_bytes(), batch_output.as_slice());
    assert_eq!(stats.records, batch_docs.len());
    assert!(stream_output.contains("\"id\":1"), "{stream_output}");
    assert!(stream_output.contains("\"note\":\"x\""), "{stream_output}");
}

// ---- YAMLS -----------------------------------------------------------------

#[cfg(feature = "yaml")]
mod yamls {
    use super::*;
    use lutaml_rs::stream::yamls::{yamls_reader, yamls_reader_with_warnings, yamls_writer};

    fn yamls_graph() -> PlanGraph {
        let rows = vec![
            scalar_row("text", "text", BuiltinType::String, false),
            scalar_row("flag", "flag", BuiltinType::Boolean, false),
            scalar_row("num", "num", BuiltinType::Integer, false),
        ];
        let mut graph = PlanGraph::new();
        graph.insert(
            PLAN_ID,
            Plan::kv(
                PlanFormat::Yamls,
                "Record",
                Some("default".into()),
                rows,
                None,
            )
            .with_root("record"),
        );
        graph.validate().unwrap();
        graph
    }

    fn yamls_roundtrip(
        executor: &Executor,
        graph: &PlanGraph,
        input: &[u8],
        options: StreamOptions,
        warn: &mut dyn FnMut(&str),
    ) -> Result<(String, lutaml_rs::stream::StreamStats), StreamError> {
        let mut reader =
            yamls_reader_with_warnings(executor, graph, PLAN_ID, input, options.clone(), warn)?;
        let mut out = Vec::new();
        let mut writer = yamls_writer(executor, graph, PLAN_ID, &mut out, options)?;
        while let Some(record) = reader.next_record() {
            let document = record?;
            writer.write_record(&document)?;
        }
        let stats = writer.finish()?;
        Ok((String::from_utf8(out).unwrap(), stats))
    }

    #[test]
    fn yamls_streaming_matches_batch_lane_fixtures() {
        let graph = yamls_graph();
        let executor = Executor::new();
        let inputs = [
            "---\ntext: one\nnum: 1\n---\ntext: two\nnum: 2\n",
            "---\ntext: one\n---\n\n---\ntext: two\n---\n",
            "---\ntext: one\nflag: yes\n---\ntext: two\nflag: no\n",
            "---\ntext: &v shared\nmirror: *v\n---\ntext: normal\n",
            "---\ntext: one\nnum: 1\n---\ninvalid yaml: [\n---\ntext: three\nnum: 3\n",
            "text: no-marker\n---\ntext: two\n",
            "---\ntext: one\nnum: 012\n---\nflag: off\n",
        ];
        for (case, input) in inputs.iter().enumerate() {
            let batch_docs = match executor.hydrate_stream_lane(&graph, PLAN_ID, input.as_bytes()) {
                Ok(docs) => docs,
                Err(error) => panic!("case {case}: batch hydrate failed: {error}"),
            };
            let batch_output = executor
                .emit_stream_lane(&graph, PLAN_ID, &batch_docs)
                .unwrap();
            let mut batch_warnings = Vec::new();
            let _ = lutaml_rs::lanes::hydrate_stream_lane_with(
                &executor,
                &graph,
                PLAN_ID,
                input.as_bytes(),
                &mut |message| batch_warnings.push(message.to_owned()),
            );
            let mut stream_warnings = Vec::new();
            let (stream_output, stats) = yamls_roundtrip(
                &executor,
                &graph,
                input.as_bytes(),
                StreamOptions::default(),
                &mut |message| stream_warnings.push(message.to_owned()),
            )
            .unwrap_or_else(|error| panic!("case {case}: stream failed: {error}"));
            assert_eq!(
                stream_output.as_bytes(),
                batch_output.as_slice(),
                "case {case}"
            );
            assert_eq!(stats.records, batch_docs.len(), "case {case}");
            assert_eq!(stream_warnings.len(), batch_warnings.len(), "case {case}");
        }
    }

    #[test]
    fn yamls_bounds_cancellation_and_backpressure() {
        let graph = yamls_graph();
        let executor = Executor::new();
        let input = b"---\ntext: one\n---\ntext: two\n---\ntext: three\n";

        // max_record_bytes rejects a document slice past the cap.
        let error = yamls_roundtrip(
            &executor,
            &graph,
            input,
            StreamOptions::default().with_max_record_bytes(5),
            &mut |_| {},
        )
        .unwrap_err();
        assert!(matches!(
            error,
            StreamError::RecordTooLarge { limit: 5, .. }
        ));

        // max_total_bytes checks the whole input slice up front.
        let error = yamls_reader(
            &executor,
            &graph,
            PLAN_ID,
            input,
            StreamOptions::default().with_max_total_bytes(input.len() - 1),
        )
        .err()
        .unwrap();
        assert!(matches!(error, StreamError::ByteLimit { .. }));

        // max_records stops the second document.
        let error = yamls_roundtrip(
            &executor,
            &graph,
            input,
            StreamOptions::default().with_max_records(1),
            &mut |_| {},
        )
        .unwrap_err();
        assert_eq!(error, StreamError::RecordLimit { limit: 1 });

        // Cancellation and Flow::Stop act between documents.
        let token = CancelToken::new();
        token.cancel();
        let mut reader = yamls_reader(
            &executor,
            &graph,
            PLAN_ID,
            input,
            StreamOptions::default().with_cancel(token),
        )
        .unwrap();
        assert_eq!(
            reader.next_record().unwrap().unwrap_err(),
            StreamError::Cancelled
        );

        let mut reader =
            yamls_reader(&executor, &graph, PLAN_ID, input, StreamOptions::default()).unwrap();
        let stats = pump(&mut reader, |_| Ok(Flow::Stop)).unwrap();
        assert_eq!(stats.records, 1);
        assert!(stats.stopped);

        // Zero duration is an immediate wall-clock bound.
        let mut reader = yamls_reader(
            &executor,
            &graph,
            PLAN_ID,
            input,
            StreamOptions::default().with_max_duration(Duration::ZERO),
        )
        .unwrap();
        let error = reader.next_record().unwrap().unwrap_err();
        assert!(matches!(error, StreamError::TimeLimit { limit_ms: 0 }));
    }

    #[test]
    fn yamls_all_invalid_stream_errors_like_batch() {
        let graph = yamls_graph();
        let executor = Executor::new();
        let input = b"---\ninvalid yaml: [\n";
        assert!(executor
            .hydrate_stream_lane(&graph, PLAN_ID, input)
            .is_err());
        let mut reader =
            yamls_reader(&executor, &graph, PLAN_ID, input, StreamOptions::default()).unwrap();
        let error = pump(&mut reader, |_| Ok(Flow::Continue)).unwrap_err();
        assert!(matches!(error, StreamError::InvalidInput { .. }));
    }

    #[test]
    fn yamls_reader_warns_for_skipped_documents() {
        let graph = yamls_graph();
        let executor = Executor::new();
        let input = b"---\ntext: one\n---\ninvalid yaml: [\n---\ntext: three\n";
        let mut warnings = Vec::new();
        let mut warn = |message: &str| warnings.push(message.to_owned());
        let mut reader = yamls_reader_with_warnings(
            &executor,
            &graph,
            PLAN_ID,
            input,
            StreamOptions::default(),
            &mut warn,
        )
        .unwrap();
        let mut records = 0;
        while let Some(record) = reader.next_record() {
            record.unwrap();
            records += 1;
        }
        let skipped = reader.stats().skipped;
        drop(reader);
        drop(warn);
        assert_eq!(records, 2);
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].starts_with("Skipping invalid yaml: "));
        assert_eq!(skipped, 1);
    }
}

// ---- XML -------------------------------------------------------------------

#[cfg(all(
    not(target_arch = "wasm32"),
    any(feature = "generator", feature = "runtime")
))]
mod xml {
    use super::*;
    use lutaml_rs::executor::xml::{XmlAttribute, XmlDocument, XmlElement, XmlName, XmlNode};
    use lutaml_rs::plan::{XmlNamespaceForm, XmlRow, XmlRowKind};
    use lutaml_rs::stream::xml::{
        hydrate_xml_records, pump_xml, visit_xml_events, write_xml_records, xml_event_reader,
        xml_reader, xml_record_reader, xml_record_writer, xml_record_writer_with_options,
        XmlEmitFraming, XmlEmitOptions, XmlEvent, XmlRecordReader, XmlStreamSpec, XmlWrapperSpec,
    };
    use std::io::Read;

    fn xml_graph(namespace: Option<&str>) -> PlanGraph {
        let ns_form = namespace.map(|uri| XmlNamespaceForm::Exact {
            uri: uri.into(),
            prefix: None,
        });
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
                ns: ns_form.clone(),
                value_type: Some(ScalarType::Builtin(BuiltinType::String)),
                ..XmlRow::default()
            },
        ];
        let root_rows = vec![XmlRow {
            kind: XmlRowKind::Nested,
            attribute: Some("records".into()),
            spelling: vec!["record".into()],
            plan: Some("record@default".into()),
            ns: ns_form,
            collection: true,
            ..XmlRow::default()
        }];
        let mut record_plan =
            Plan::xml("Record@default", Some("default".into()), record_rows, None)
                .with_root("record");
        let mut root_plan =
            Plan::xml("Root@default", Some("default".into()), root_rows, None).with_root("records");
        if let Some(uri) = namespace {
            record_plan = record_plan.with_namespace(uri, None);
            root_plan = root_plan.with_namespace(uri, None);
        }
        let mut graph = PlanGraph::new();
        graph.insert("record@default", record_plan);
        graph.insert("root@default", root_plan);
        graph.validate().unwrap();
        graph
    }

    fn spec() -> XmlStreamSpec {
        XmlStreamSpec::new("record@default", "record")
    }

    fn record_neutral(id: &str, title: &str, namespace: Option<&str>) -> Value {
        let name = |local: &str| XmlName::qualified(local, namespace.map(str::to_owned), None);
        let root = XmlElement {
            name: name("record"),
            namespaces: Vec::new(),
            attributes: vec![XmlAttribute {
                name: XmlName::plain("id"),
                value: id.to_owned(),
            }],
            content: vec![XmlNode::Element(XmlElement {
                name: name("title"),
                namespaces: Vec::new(),
                attributes: Vec::new(),
                content: vec![XmlNode::Text(title.to_owned())],
            })],
        };
        XmlDocument::new(root).to_value()
    }

    #[test]
    fn xml_record_streaming_matches_batch_lane_records() {
        let graph = xml_graph(None);
        let executor = Executor::new();
        let wrapper = concat!(
            "<records>\n",
            "  <record id=\"1\"><title>one</title></record>\n",
            "  <record id=\"2\"><title>two</title></record>\n",
            "  <record id=\"3\"><title>three</title></record>\n",
            "</records>\n"
        );
        let expected_records = [("1", "one"), ("2", "two"), ("3", "three")];
        let mut records = Vec::new();
        let stats = hydrate_xml_records(
            &executor,
            &graph,
            &spec(),
            wrapper.as_bytes(),
            StreamOptions::default(),
            |document| {
                records.push(document);
                Ok(Flow::Continue)
            },
        )
        .unwrap();
        assert_eq!(stats.records, 3);
        assert_eq!(stats.input_bytes, wrapper.len());
        assert_eq!(records.len(), 3);
        for (index, document) in records.iter().enumerate() {
            let (id, title) = expected_records[index];
            let expected_input = record_neutral(id, title, None);
            let batch = executor
                .hydrate(&graph, "record@default", &expected_input)
                .unwrap();
            let stream_emitted = executor.emit(&graph, "record@default", document).unwrap();
            let batch_emitted = executor.emit(&graph, "record@default", &batch).unwrap();
            assert_eq!(stream_emitted, batch_emitted, "record {index}");
            assert_eq!(
                document.root_node().value("id").and_then(|v| v.as_text()),
                Some(id),
                "record {index}"
            );
        }

        // Batch lane over the whole wrapper agrees on the record set size.
        #[cfg(feature = "leptris")]
        {
            let whole = executor
                .hydrate_lane(&graph, "root@default", wrapper.as_bytes())
                .unwrap();
            let records_field = whole.root_node().value("records").unwrap();
            assert_eq!(records_field.as_array().map(|items| items.len()), Some(3));
        }
    }

    #[test]
    fn xml_record_streaming_emission_matches_batch_lane_bytes() {
        let graph = xml_graph(None);
        let executor = Executor::new();
        let wrapper = "<records><record id=\"1\"><title>one</title></record><record id=\"2\"><title>two</title></record></records>";
        let mut records = Vec::new();
        hydrate_xml_records(
            &executor,
            &graph,
            &spec(),
            wrapper.as_bytes(),
            StreamOptions::default(),
            |document| {
                records.push(document);
                Ok(Flow::Continue)
            },
        )
        .unwrap();
        let mut out = Vec::new();
        let stats = write_xml_records(
            &executor,
            &graph,
            &spec(),
            &mut out,
            records.clone(),
            StreamOptions::default(),
        )
        .unwrap();
        assert_eq!(stats.records, 2);
        let emitted = String::from_utf8(out).unwrap();
        let lines: Vec<&str> = emitted.split('\n').collect();
        assert_eq!(lines.len(), 2);
        let expected = [
            "<record id=\"1\"><title>one</title></record>",
            "<record id=\"2\"><title>two</title></record>",
        ];
        for (index, line) in lines.iter().enumerate() {
            assert_eq!(*line, expected[index], "record {index}");
            #[cfg(feature = "leptris")]
            {
                let batch = executor
                    .emit_lane(&graph, "record@default", &records[index])
                    .unwrap();
                assert_eq!(line.as_bytes(), batch.as_slice(), "record {index}");
            }
        }

        // Wrapper-framed emission is refused with its named clause.
        let error = xml_record_writer(
            &executor,
            &graph,
            &spec(),
            XmlEmitFraming::Wrapper(XmlWrapperSpec {
                root_element: "records".into(),
                root_namespace: None,
            }),
            Vec::<u8>::new(),
            StreamOptions::default(),
        )
        .err()
        .unwrap();
        assert_eq!(error.refusal_clause_id(), Some("stream.xml.wrapper-emit"));
        assert!(matches!(error, StreamError::Refused { .. }));
    }

    #[test]
    fn xml_record_streaming_resolves_inherited_namespaces() {
        let graph = xml_graph(Some("urn:test"));
        let executor = Executor::new();
        let wrapper = concat!(
            "<records xmlns=\"urn:test\">",
            "<record id=\"1\"><title>one</title></record>",
            "<record id=\"2\"><title>two</title></record>",
            "</records>"
        );
        let ns_spec = spec().with_namespace("urn:test");
        let mut records = Vec::new();
        let stats = hydrate_xml_records(
            &executor,
            &graph,
            &ns_spec,
            wrapper.as_bytes(),
            StreamOptions::default(),
            |document| {
                records.push(document);
                Ok(Flow::Continue)
            },
        )
        .unwrap();
        assert_eq!(stats.records, 2);
        assert_eq!(records.len(), 2);
        for (index, document) in records.iter().enumerate() {
            let id = (index + 1).to_string();
            let title = ["one", "two"][index];
            let expected = record_neutral(&id, title, Some("urn:test"));
            let batch = executor
                .hydrate(&graph, "record@default", &expected)
                .unwrap();
            assert_eq!(
                executor.emit(&graph, "record@default", document).unwrap(),
                executor.emit(&graph, "record@default", &batch).unwrap(),
                "record {index}"
            );
            let emitted = emit_records(
                &executor,
                &graph,
                &ns_spec,
                std::slice::from_ref(document),
                XmlEmitOptions::default(),
            )
            .unwrap();
            let expected_bytes = format!(
                "<record xmlns=\"urn:test\" id=\"{id}\"><title xmlns=\"urn:test\">{title}</title></record>"
            );
            assert_eq!(
                String::from_utf8(emitted).unwrap(),
                expected_bytes,
                "record {index} bytes"
            );
            #[cfg(feature = "leptris")]
            {
                let batch_bytes = executor
                    .emit_lane(&graph, "record@default", document)
                    .unwrap();
                assert_eq!(
                    batch_bytes,
                    expected_bytes.as_bytes(),
                    "record {index} batch bytes"
                );
            }
        }

        // The same document with a non-matching namespace spec refuses the
        // non-record root child.
        let wrong = spec().with_namespace("urn:other");
        let error = hydrate_xml_records(
            &executor,
            &graph,
            &wrong,
            wrapper.as_bytes(),
            StreamOptions::default(),
            |_| Ok(Flow::Continue),
        )
        .err()
        .unwrap();
        assert!(
            matches!(error, StreamError::Config { .. })
                || matches!(error, StreamError::Refused { .. })
        );
    }

    #[test]
    fn xml_root_content_shapes_refuse_with_named_clause() {
        let graph = xml_graph(None);
        let executor = Executor::new();
        let cases = [
            (
                "<records version=\"1\"><record id=\"1\"><title>one</title></record></records>",
                "root attributes",
            ),
            (
                "<records>stray text<record id=\"1\"><title>one</title></record></records>",
                "mixed root text",
            ),
            (
                "<records><metadata/><record id=\"1\"><title>one</title></record></records>",
                "non-record root child",
            ),
            (
                "<records><items><record id=\"1\"><title>one</title></record></items></records>",
                "nested record path",
            ),
        ];
        for (input, label) in cases {
            let error = hydrate_xml_records(
                &executor,
                &graph,
                &spec(),
                input.as_bytes(),
                StreamOptions::default(),
                |_| Ok(Flow::Continue),
            )
            .err()
            .unwrap_or_else(|| panic!("{label}: expected refusal"));
            assert_eq!(
                error.refusal_clause_id(),
                Some("stream.xml.unsupported-root-content"),
                "{label}: {error}"
            );
        }
    }

    #[test]
    fn xml_bounds_cancellation_and_sink_control() {
        let graph = xml_graph(None);
        let executor = Executor::new();
        let wrapper = "<records><record id=\"1\"><title>one</title></record><record id=\"2\"><title>two</title></record></records>";

        // max_record_bytes bounds the record subtree.
        let error = hydrate_xml_records(
            &executor,
            &graph,
            &spec(),
            wrapper.as_bytes(),
            StreamOptions::default().with_max_record_bytes(10),
            |_| Ok(Flow::Continue),
        )
        .err()
        .unwrap();
        assert!(matches!(
            error,
            StreamError::RecordTooLarge { limit: 10, .. }
        ));

        // max_records stops the second record.
        let error = hydrate_xml_records(
            &executor,
            &graph,
            &spec(),
            wrapper.as_bytes(),
            StreamOptions::default().with_max_records(1),
            |_| Ok(Flow::Continue),
        )
        .err()
        .unwrap();
        assert_eq!(error, StreamError::RecordLimit { limit: 1 });

        // Cancellation between records.
        let token = CancelToken::new();
        let token_for_sink = token.clone();
        let error = hydrate_xml_records(
            &executor,
            &graph,
            &spec(),
            wrapper.as_bytes(),
            StreamOptions::default().with_cancel(token),
            |_| {
                token_for_sink.cancel();
                Ok(Flow::Continue)
            },
        )
        .err()
        .unwrap();
        assert_eq!(error, StreamError::Cancelled);

        // Zero duration is an immediate wall-clock bound.
        let error = hydrate_xml_records(
            &executor,
            &graph,
            &spec(),
            wrapper.as_bytes(),
            StreamOptions::default().with_max_duration(Duration::ZERO),
            |_| Ok(Flow::Continue),
        )
        .err()
        .unwrap();
        assert!(matches!(error, StreamError::TimeLimit { limit_ms: 0 }));

        // Sink Flow::Stop records the stop and bounds delivery.
        let mut seen = 0usize;
        let stats = hydrate_xml_records(
            &executor,
            &graph,
            &spec(),
            wrapper.as_bytes(),
            StreamOptions::default(),
            |_| {
                seen += 1;
                Ok(Flow::Stop)
            },
        )
        .unwrap();
        assert_eq!(seen, 1);
        assert_eq!(stats.records, 1);
        assert!(stats.stopped);

        // Sink error propagates.
        let error = hydrate_xml_records(
            &executor,
            &graph,
            &spec(),
            wrapper.as_bytes(),
            StreamOptions::default(),
            |_| Err(StreamError::Cancelled),
        )
        .err()
        .unwrap();
        assert_eq!(error, StreamError::Cancelled);

        // Malformed XML surfaces the parse failure.
        let error = hydrate_xml_records(
            &executor,
            &graph,
            &spec(),
            b"<records><record id=\"1\">",
            StreamOptions::default(),
            |_| Ok(Flow::Continue),
        )
        .err()
        .unwrap();
        assert!(matches!(error, StreamError::InvalidInput { .. }));

        // Wrong record element for the plan root is a configuration error.
        let bad_spec = XmlStreamSpec::new("record@default", "item");
        let error = hydrate_xml_records(
            &executor,
            &graph,
            &bad_spec,
            wrapper.as_bytes(),
            StreamOptions::default(),
            |_| Ok(Flow::Continue),
        )
        .err()
        .unwrap();
        assert!(matches!(error, StreamError::Config { .. }));
    }

    struct ChunkedRead {
        data: Vec<u8>,
        position: usize,
        chunk: usize,
    }

    impl ChunkedRead {
        fn new(data: impl Into<Vec<u8>>, chunk: usize) -> Self {
            Self {
                data: data.into(),
                position: 0,
                chunk,
            }
        }
    }

    impl Read for ChunkedRead {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let remaining = &self.data[self.position..];
            let take = remaining.len().min(buf.len()).min(self.chunk);
            buf[..take].copy_from_slice(&remaining[..take]);
            self.position += take;
            Ok(take)
        }
    }

    struct FailingRead {
        data: Vec<u8>,
        delivered: bool,
    }

    impl Read for FailingRead {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            if self.delivered {
                return Err(std::io::Error::other("source failed"));
            }
            self.delivered = true;
            let take = self.data.len().min(buf.len());
            buf[..take].copy_from_slice(&self.data[..take]);
            Ok(take)
        }
    }

    fn multi_wrapper() -> &'static str {
        concat!(
            "<records>\n",
            "  <record id=\"1\"><title>one</title></record>\n",
            "  <record id=\"2\"><title>two</title></record>\n",
            "  <record id=\"3\"><title>three</title></record>\n",
            "</records>\n"
        )
    }

    fn rich_graph() -> PlanGraph {
        let record_rows = vec![
            XmlRow {
                kind: XmlRowKind::Attribute,
                attribute: Some("id".into()),
                spelling: vec!["id".into()],
                value_type: Some(ScalarType::Builtin(BuiltinType::String)),
                ..XmlRow::default()
            },
            XmlRow {
                kind: XmlRowKind::Attribute,
                attribute: Some("note".into()),
                spelling: vec!["note".into()],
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
            XmlRow {
                kind: XmlRowKind::Raw,
                attribute: Some("payload".into()),
                spelling: vec!["payload".into()],
                ..XmlRow::default()
            },
            XmlRow {
                kind: XmlRowKind::Raw,
                attribute: Some("empty".into()),
                spelling: vec!["empty".into()],
                ..XmlRow::default()
            },
        ];
        let mut graph = PlanGraph::new();
        graph.insert(
            "record@default",
            Plan::xml("Record@default", Some("default".into()), record_rows, None)
                .with_root("record"),
        );
        graph.validate().unwrap();
        graph
    }

    const RICH_WRAPPER: &str = concat!(
        "<records>",
        "<record id=\"1\" note=\"a&amp;b&quot;c\">",
        "<title>a &amp; b &lt;c&gt;</title>",
        "<payload>text<![CDATA[x<y]]><!-- c --><?pi data?><inner>v</inner></payload>",
        "<empty/>",
        "</record>",
        "</records>"
    );

    const RICH_RECORD: &str = concat!(
        "<record id=\"1\" note=\"a&amp;b&quot;c\">",
        "<title>a &amp; b &lt;c&gt;</title>",
        "<payload>text<![CDATA[x<y]]><!-- c --><?pi data?><inner>v</inner></payload>",
        "<empty/>",
        "</record>"
    );

    fn emit_records(
        executor: &Executor,
        graph: &PlanGraph,
        spec: &XmlStreamSpec,
        documents: &[HydratedDocument],
        emit_options: XmlEmitOptions,
    ) -> Result<Vec<u8>, StreamError> {
        let mut out = Vec::new();
        let mut writer = xml_record_writer_with_options(
            executor,
            graph,
            spec,
            XmlEmitFraming::Records,
            &mut out,
            StreamOptions::default(),
            emit_options,
        )?;
        for document in documents {
            writer.write_record(document)?;
        }
        writer.finish()?;
        Ok(out)
    }

    #[test]
    fn xml_incremental_reader_feeds_tiny_chunks_and_implements_record_stream() {
        let graph = xml_graph(None);
        let executor = Executor::new();
        let wrapper = multi_wrapper();
        let spec = spec();

        let mut reader: XmlRecordReader<'_, _> = xml_record_reader(
            &executor,
            &graph,
            &spec,
            ChunkedRead::new(wrapper.as_bytes().to_vec(), 3),
            StreamOptions::default(),
        )
        .unwrap();
        let mut records = Vec::new();
        while let Some(record) = reader.next_record() {
            records.push(record.unwrap());
        }
        let stats = reader.stats();
        assert_eq!(stats.records, 3);
        assert_eq!(stats.input_bytes, wrapper.len());
        assert!(stats.peak_record_bytes > 0);
        assert!(!stats.stopped);
        let expected = [("1", "one"), ("2", "two"), ("3", "three")];
        for (index, document) in records.iter().enumerate() {
            let (id, title) = expected[index];
            let expected_doc = executor
                .hydrate(&graph, "record@default", &record_neutral(id, title, None))
                .unwrap();
            assert_eq!(
                executor.emit(&graph, "record@default", document).unwrap(),
                executor
                    .emit(&graph, "record@default", &expected_doc)
                    .unwrap(),
                "record {index}"
            );
        }

        // The alias and Iterator impl follow the JSONL/YAMLS reader contract.
        let collected: Result<Vec<_>, _> = xml_reader(
            &executor,
            &graph,
            &spec,
            ChunkedRead::new(wrapper.as_bytes().to_vec(), 7),
            StreamOptions::default(),
        )
        .unwrap()
        .collect();
        assert_eq!(collected.unwrap().len(), 3);

        // Backpressure: the pump stops after the first pulled record and the
        // queued remainder is not counted as delivered.
        let mut reader = xml_record_reader(
            &executor,
            &graph,
            &spec,
            std::io::Cursor::new(wrapper.as_bytes()),
            StreamOptions::default(),
        )
        .unwrap();
        let mut seen = 0usize;
        let stats = pump(&mut reader, |_| {
            seen += 1;
            Ok(Flow::Stop)
        })
        .unwrap();
        assert_eq!(seen, 1);
        assert_eq!(stats.records, 1);
        assert!(stats.stopped);

        // pump_xml pipes a pull reader into a writer one record at a time.
        let mut reader = xml_record_reader(
            &executor,
            &graph,
            &spec,
            ChunkedRead::new(wrapper.as_bytes().to_vec(), 5),
            StreamOptions::default(),
        )
        .unwrap();
        let mut out = Vec::new();
        let stats = pump_xml(
            &executor,
            &graph,
            &spec,
            &mut out,
            &mut reader,
            StreamOptions::default(),
        )
        .unwrap();
        assert_eq!(stats.records, 3);
        assert_eq!(
            String::from_utf8(out).unwrap(),
            [
                "<record id=\"1\"><title>one</title></record>",
                "<record id=\"2\"><title>two</title></record>",
                "<record id=\"3\"><title>three</title></record>",
            ]
            .join("\n")
        );
    }

    #[test]
    fn xml_stream_spec_derives_from_the_record_plan() {
        let namespaced = xml_graph(Some("urn:test"));
        let derived = XmlStreamSpec::from_plan(&namespaced, "record@default").unwrap();
        assert_eq!(derived.record_element, "record");
        assert_eq!(derived.record_namespace.as_deref(), Some("urn:test"));
        assert_eq!(derived.record_plan, "record@default");

        let plain = XmlStreamSpec::from_plan(&xml_graph(None), "record@default").unwrap();
        assert_eq!(plain.record_element, "record");
        assert_eq!(plain.record_namespace, None);

        let kv = record_graph(PlanFormat::Jsonl, false);
        assert!(matches!(
            XmlStreamSpec::from_plan(&kv, PLAN_ID),
            Err(StreamError::Config { .. })
        ));
        assert!(matches!(
            XmlStreamSpec::from_plan(&namespaced, "missing@default"),
            Err(StreamError::Execution(ExecutionError::UnknownPlan { .. }))
        ));
    }

    #[test]
    fn xml_incremental_reader_enforces_bounds_cancellation_and_errors() {
        let graph = xml_graph(None);
        let executor = Executor::new();
        let wrapper = multi_wrapper();
        let spec = spec();

        // Record subtree bound: the first record fails before delivery.
        let mut reader = xml_record_reader(
            &executor,
            &graph,
            &spec,
            std::io::Cursor::new(wrapper.as_bytes()),
            StreamOptions::default().with_max_record_bytes(10),
        )
        .unwrap();
        let error = reader.next_record().unwrap().unwrap_err();
        assert!(matches!(
            error,
            StreamError::RecordTooLarge { limit: 10, .. }
        ));
        assert!(reader.next_record().is_none());

        // Record count bound: the first record is delivered, the second
        // start trips the limit even when both arrived in the same chunk.
        let mut reader = xml_record_reader(
            &executor,
            &graph,
            &spec,
            std::io::Cursor::new(wrapper.as_bytes()),
            StreamOptions::default().with_max_records(1),
        )
        .unwrap();
        assert!(reader.next_record().unwrap().is_ok());
        let error = reader.next_record().unwrap().unwrap_err();
        assert_eq!(error, StreamError::RecordLimit { limit: 1 });
        assert!(reader.next_record().is_none());

        // Total byte bound is enforced while reading chunks.
        let mut reader = xml_record_reader(
            &executor,
            &graph,
            &spec,
            std::io::Cursor::new(wrapper.as_bytes()),
            StreamOptions::default().with_max_total_bytes(10),
        )
        .unwrap();
        let error = reader.next_record().unwrap().unwrap_err();
        assert!(matches!(
            error,
            StreamError::ByteLimit { limit: 10, observed } if observed >= 10
        ));

        // Pre-cancelled token stops before the first read.
        let token = CancelToken::new();
        token.cancel();
        let mut reader = xml_record_reader(
            &executor,
            &graph,
            &spec,
            std::io::Cursor::new(wrapper.as_bytes()),
            StreamOptions::default().with_cancel(token),
        )
        .unwrap();
        assert_eq!(
            reader.next_record().unwrap().unwrap_err(),
            StreamError::Cancelled
        );

        // Cancellation between records wins over already-queued records.
        let token = CancelToken::new();
        let mut reader = xml_record_reader(
            &executor,
            &graph,
            &spec,
            std::io::Cursor::new(wrapper.as_bytes()),
            StreamOptions::default().with_cancel(token.clone()),
        )
        .unwrap();
        assert!(reader.next_record().unwrap().is_ok());
        token.cancel();
        assert_eq!(
            reader.next_record().unwrap().unwrap_err(),
            StreamError::Cancelled
        );

        // Zero duration expires immediately.
        let mut reader = xml_record_reader(
            &executor,
            &graph,
            &spec,
            std::io::Cursor::new(wrapper.as_bytes()),
            StreamOptions::default().with_max_duration(Duration::ZERO),
        )
        .unwrap();
        assert!(matches!(
            reader.next_record().unwrap().unwrap_err(),
            StreamError::TimeLimit { limit_ms: 0 }
        ));

        // Source IO failure after a chunk carrying records: the queued
        // records are delivered first, then the IO error.
        let mut reader = xml_record_reader(
            &executor,
            &graph,
            &spec,
            FailingRead {
                data: wrapper.as_bytes().to_vec(),
                delivered: false,
            },
            StreamOptions::default(),
        )
        .unwrap();
        assert!(reader.next_record().unwrap().is_ok());
        assert!(reader.next_record().unwrap().is_ok());
        assert!(reader.next_record().unwrap().is_ok());
        let error = reader.next_record().unwrap().unwrap_err();
        assert!(matches!(error, StreamError::Io { .. }), "{error}");
        assert!(reader.next_record().is_none());

        // Malformed XML is fatal and structured.
        let mut reader = xml_record_reader(
            &executor,
            &graph,
            &spec,
            std::io::Cursor::new(b"<records><record id=\"1\">".as_slice()),
            StreamOptions::default(),
        )
        .unwrap();
        assert!(matches!(
            reader.next_record().unwrap().unwrap_err(),
            StreamError::InvalidInput { .. }
        ));

        // Empty and rootless inputs are rejected.
        for input in [b"".as_slice(), b"<!-- comment only -->".as_slice()] {
            let mut reader = xml_record_reader(
                &executor,
                &graph,
                &spec,
                std::io::Cursor::new(input),
                StreamOptions::default(),
            )
            .unwrap();
            let error = reader.next_record().unwrap().unwrap_err();
            assert!(
                matches!(&error, StreamError::InvalidInput { detail } if detail.contains("root")),
                "{error}"
            );
        }

        // A record element that does not match the plan root is a config
        // error at construction time.
        let bad_spec = XmlStreamSpec::new("record@default", "item");
        let error = xml_record_reader(
            &executor,
            &graph,
            &bad_spec,
            std::io::Cursor::new(wrapper.as_bytes()),
            StreamOptions::default(),
        )
        .err()
        .unwrap();
        assert!(matches!(error, StreamError::Config { .. }));

        // A non-XML plan is a plan-format error.
        let kv = record_graph(PlanFormat::Jsonl, false);
        let error = xml_record_reader(
            &executor,
            &kv,
            &XmlStreamSpec::new(PLAN_ID, "record"),
            std::io::Cursor::new(wrapper.as_bytes()),
            StreamOptions::default(),
        )
        .err()
        .unwrap();
        assert!(matches!(
            error,
            StreamError::PlanFormat {
                expected: PlanFormat::Xml,
                found: PlanFormat::Jsonl,
                ..
            }
        ));
    }

    #[test]
    fn xml_reader_and_writer_preserve_text_cdata_comment_pi_and_namespaces() {
        let graph = rich_graph();
        let executor = Executor::new();
        let spec = XmlStreamSpec::new("record@default", "record");
        let mut reader = xml_record_reader(
            &executor,
            &graph,
            &spec,
            ChunkedRead::new(RICH_WRAPPER.as_bytes().to_vec(), 5),
            StreamOptions::default(),
        )
        .unwrap();
        let document = reader.next_record().unwrap().unwrap();
        assert!(reader.next_record().is_none());
        assert_eq!(
            document
                .root_node()
                .value("id")
                .and_then(|value| value.as_text()),
            Some("1")
        );
        assert_eq!(
            document
                .root_node()
                .value("note")
                .and_then(|value| value.as_text()),
            Some("a&b\"c")
        );
        assert_eq!(
            document
                .root_node()
                .value("title")
                .and_then(|value| value.as_text()),
            Some("a & b <c>")
        );

        let bytes = emit_records(
            &executor,
            &graph,
            &spec,
            std::slice::from_ref(&document),
            XmlEmitOptions::default(),
        )
        .unwrap();
        let emitted = String::from_utf8(bytes).unwrap();
        assert_eq!(emitted, RICH_RECORD);
        let text = emitted.find("<title>").unwrap();
        let cdata = emitted.find("<![CDATA[x<y]]>").unwrap();
        let comment = emitted.find("<!-- c -->").unwrap();
        let pi = emitted.find("<?pi data?>").unwrap();
        let inner = emitted.find("<inner>v</inner>").unwrap();
        assert!(text < cdata && cdata < comment && comment < pi && pi < inner);

        // The emitted record hydrates back to the same bytes.
        let wrapper = format!("<records>{emitted}</records>");
        let mut records = Vec::new();
        hydrate_xml_records(
            &executor,
            &graph,
            &spec,
            wrapper.as_bytes(),
            StreamOptions::default(),
            |document| {
                records.push(document);
                Ok(Flow::Continue)
            },
        )
        .unwrap();
        assert_eq!(records.len(), 1);
        let round_trip = emit_records(
            &executor,
            &graph,
            &spec,
            &records,
            XmlEmitOptions::default(),
        )
        .unwrap();
        assert_eq!(String::from_utf8(round_trip).unwrap(), RICH_RECORD);
    }

    #[test]
    fn xml_writer_emit_options_cover_declaration_indent_and_empty_form() {
        let graph = rich_graph();
        let executor = Executor::new();
        let spec = XmlStreamSpec::new("record@default", "record");
        let mut reader = xml_record_reader(
            &executor,
            &graph,
            &spec,
            std::io::Cursor::new(RICH_WRAPPER.as_bytes()),
            StreamOptions::default(),
        )
        .unwrap();
        let document = reader.next_record().unwrap().unwrap();
        let documents = [document];

        let default = String::from_utf8(
            emit_records(
                &executor,
                &graph,
                &spec,
                &documents,
                XmlEmitOptions::default(),
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(default, RICH_RECORD);

        let expanded = String::from_utf8(
            emit_records(
                &executor,
                &graph,
                &spec,
                &documents,
                XmlEmitOptions::default().with_expand_empty(true),
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(expanded, RICH_RECORD.replace("<empty/>", "<empty></empty>"));

        let declared = String::from_utf8(
            emit_records(
                &executor,
                &graph,
                &spec,
                &documents,
                XmlEmitOptions::default()
                    .with_declaration(true)
                    .with_encoding("UTF-8"),
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(
            declared,
            format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?>{RICH_RECORD}")
        );

        let indented = String::from_utf8(
            emit_records(
                &executor,
                &graph,
                &spec,
                &documents,
                XmlEmitOptions::default()
                    .with_declaration(true)
                    .with_indent(2),
            )
            .unwrap(),
        )
        .unwrap();
        assert!(
            indented.starts_with("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<record"),
            "{indented}"
        );
        assert!(
            indented.contains("\n  <title>a &amp; b &lt;c&gt;</title>"),
            "{indented}"
        );
        assert!(indented.contains("\n  <payload>"), "{indented}");
        assert!(indented.ends_with("\n</record>"), "{indented}");

        let tabbed = String::from_utf8(
            emit_records(
                &executor,
                &graph,
                &spec,
                &documents,
                XmlEmitOptions::default()
                    .with_indent(1)
                    .with_indent_unit("\t"),
            )
            .unwrap(),
        )
        .unwrap();
        assert!(tabbed.contains("\n\t<title>"), "{tabbed}");

        // indent_unit without an indent is rejected.
        let error = xml_record_writer_with_options(
            &executor,
            &graph,
            &spec,
            XmlEmitFraming::Records,
            Vec::<u8>::new(),
            StreamOptions::default(),
            XmlEmitOptions::default().with_indent_unit("\t"),
        )
        .err()
        .unwrap();
        assert!(matches!(error, StreamError::Config { .. }));

        // Wrapper framing is still refused when emit options are supplied.
        let error = xml_record_writer_with_options(
            &executor,
            &graph,
            &spec,
            XmlEmitFraming::Wrapper(XmlWrapperSpec {
                root_element: "records".into(),
                root_namespace: None,
            }),
            Vec::<u8>::new(),
            StreamOptions::default(),
            XmlEmitOptions::default().with_declaration(true),
        )
        .err()
        .unwrap();
        assert_eq!(error.refusal_clause_id(), Some("stream.xml.wrapper-emit"));

        // Writer bounds fail before writing any byte.
        let mut out: Vec<u8> = Vec::new();
        {
            let mut writer = xml_record_writer(
                &executor,
                &graph,
                &spec,
                XmlEmitFraming::Records,
                &mut out,
                StreamOptions::default().with_max_record_bytes(5),
            )
            .unwrap();
            let error = writer.write_record(&documents[0]).unwrap_err();
            assert!(matches!(
                error,
                StreamError::RecordTooLarge { limit: 5, .. }
            ));
        }
        assert!(out.is_empty());
    }

    #[test]
    fn xml_event_reader_and_visitor_yield_document_order_events() {
        let xml = concat!(
            "<records xmlns=\"urn:test\" version=\"1\">",
            "<record id=\"1\">a &amp; b<![CDATA[x<y]]><!-- c --><?pi data?></record>",
            "</records>"
        );
        let events: Vec<XmlEvent> = xml_event_reader(
            std::io::Cursor::new(xml.as_bytes()),
            StreamOptions::default(),
        )
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
        assert_eq!(events.first(), Some(&XmlEvent::StartDocument));
        assert_eq!(events.last(), Some(&XmlEvent::EndDocument));

        let start_records = events
            .iter()
            .find_map(|event| match event {
                XmlEvent::StartElement {
                    name,
                    attributes,
                    namespaces,
                } if name == "records" => Some((attributes, namespaces)),
                _ => None,
            })
            .expect("records start element");
        assert_eq!(
            start_records.0,
            &vec![("version".to_owned(), "1".to_owned())]
        );
        assert_eq!(
            start_records
                .1
                .iter()
                .map(|decl| (decl.prefix.clone(), decl.uri.as_str()))
                .collect::<Vec<_>>(),
            vec![(None, "urn:test")]
        );
        let record_position = events
            .iter()
            .position(|event| {
                matches!(
                    event,
                    XmlEvent::StartElement { name, attributes, .. }
                        if name == "record"
                            && attributes == &vec![("id".to_owned(), "1".to_owned())]
                )
            })
            .expect("record start element");
        let end_record = events
            .iter()
            .position(|event| matches!(event, XmlEvent::EndElement { name } if name == "record"))
            .expect("record end element");
        assert!(record_position < end_record);
        let inner = &events[record_position + 1..end_record];
        let text: String = inner
            .iter()
            .filter_map(|event| match event {
                XmlEvent::Text(text) => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(text, "a & b");
        assert!(inner
            .iter()
            .any(|event| matches!(event, XmlEvent::CData(value) if value == "x<y")));
        assert!(inner
            .iter()
            .any(|event| matches!(event, XmlEvent::Comment(value) if value.trim() == "c")));
        assert!(inner.iter().any(|event| matches!(
            event,
            XmlEvent::ProcessingInstruction { target, data }
                if target == "pi" && data == "data"
        )));
        let order: Vec<usize> = [
            inner
                .iter()
                .position(|event| matches!(event, XmlEvent::Text(_))),
            inner
                .iter()
                .position(|event| matches!(event, XmlEvent::CData(_))),
            inner
                .iter()
                .position(|event| matches!(event, XmlEvent::Comment(_))),
            inner
                .iter()
                .position(|event| matches!(event, XmlEvent::ProcessingInstruction { .. })),
        ]
        .into_iter()
        .map(|position| position.expect("content event"))
        .collect();
        assert!(order.windows(2).all(|pair| pair[0] < pair[1]), "{order:?}");

        let mut reader = xml_event_reader(
            ChunkedRead::new(xml.as_bytes().to_vec(), 5),
            StreamOptions::default(),
        )
        .unwrap();
        let mut events = Vec::new();
        while let Some(event) = reader.next_event() {
            events.push(event.unwrap());
        }
        let stats = reader.stats();
        assert_eq!(stats.start_elements, 2);
        assert_eq!(stats.end_elements, 2);
        let streamed_text: String = events
            .iter()
            .filter_map(|event| match event {
                XmlEvent::Text(text) => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(streamed_text, "a & b");
        assert_eq!(
            stats.text_events,
            events
                .iter()
                .filter(|event| matches!(event, XmlEvent::Text(_)))
                .count()
        );
        assert_eq!(stats.cdata_events, 1);
        assert_eq!(stats.comment_events, 1);
        assert_eq!(stats.processing_instruction_events, 1);
        assert_eq!(stats.events, events.len());
        assert_eq!(stats.input_bytes, xml.len());
        assert_eq!(stats.max_depth, 2);
        assert!(stats.chunks > 1);
        assert!(stats.peak_event_bytes >= "urn:test".len());
        assert!(!stats.stopped);
        // Event counts match the JSON wire shape used by host bindings.
        let json: serde_json::Value = serde_json::from_str(&stats.to_json()).unwrap();
        assert_eq!(json["start_elements"], 2);
        assert_eq!(json["max_depth"], 2);

        // Push visitor hook: the sink sees events and can stop early.
        let mut seen = Vec::new();
        let stats = visit_xml_events(
            std::io::Cursor::new(xml.as_bytes()),
            StreamOptions::default(),
            |event| {
                seen.push(event);
                Ok(Flow::Continue)
            },
        )
        .unwrap();
        assert_eq!(stats.events, seen.len());
        assert_eq!(stats.start_elements, 2);

        let mut stopped_events = 0usize;
        let stats = visit_xml_events(
            std::io::Cursor::new(xml.as_bytes()),
            StreamOptions::default(),
            |event| {
                stopped_events += 1;
                if matches!(event, XmlEvent::StartElement { name, .. } if name == "record") {
                    Ok(Flow::Stop)
                } else {
                    Ok(Flow::Continue)
                }
            },
        )
        .unwrap();
        assert!(stats.stopped);
        assert_eq!(stats.events, stopped_events);
        assert_eq!(stats.start_elements, 2);
    }

    #[test]
    fn xml_event_stream_bounds_cancellation_and_errors() {
        let xml = RICH_WRAPPER;

        // max_records bounds delivered events on the event lane.
        let mut reader = xml_event_reader(
            std::io::Cursor::new(xml.as_bytes()),
            StreamOptions::default().with_max_records(2),
        )
        .unwrap();
        assert!(reader.next_event().unwrap().is_ok());
        assert!(reader.next_event().unwrap().is_ok());
        let error = reader.next_event().unwrap().unwrap_err();
        assert_eq!(error, StreamError::RecordLimit { limit: 2 });
        assert!(reader.next_event().is_none());

        // max_record_bytes bounds one event payload.
        let error = visit_xml_events(
            std::io::Cursor::new(xml.as_bytes()),
            StreamOptions::default().with_max_record_bytes(5),
            |_| Ok(Flow::Continue),
        )
        .err()
        .unwrap();
        assert!(matches!(
            error,
            StreamError::RecordTooLarge { limit: 5, .. }
        ));

        // Pre-cancelled token stops before reading.
        let token = CancelToken::new();
        token.cancel();
        let error = visit_xml_events(
            std::io::Cursor::new(xml.as_bytes()),
            StreamOptions::default().with_cancel(token),
            |_| Ok(Flow::Continue),
        )
        .err()
        .unwrap();
        assert_eq!(error, StreamError::Cancelled);

        // Zero duration expires immediately.
        let error = visit_xml_events(
            std::io::Cursor::new(xml.as_bytes()),
            StreamOptions::default().with_max_duration(Duration::ZERO),
            |_| Ok(Flow::Continue),
        )
        .err()
        .unwrap();
        assert!(matches!(error, StreamError::TimeLimit { limit_ms: 0 }));

        // Sink errors propagate unchanged.
        let error = visit_xml_events(
            std::io::Cursor::new(xml.as_bytes()),
            StreamOptions::default(),
            |_| Err(StreamError::Cancelled),
        )
        .err()
        .unwrap();
        assert_eq!(error, StreamError::Cancelled);

        // Malformed and rootless documents are structured input errors.
        for input in [
            b"<records><record id=\"1\">".as_slice(),
            b"".as_slice(),
            b"<!-- comment only -->".as_slice(),
        ] {
            let mut reader =
                xml_event_reader(std::io::Cursor::new(input), StreamOptions::default()).unwrap();
            let error = loop {
                match reader.next_event() {
                    Some(Ok(_)) => continue,
                    Some(Err(error)) => break error,
                    None => panic!("expected an input error"),
                }
            };
            assert!(matches!(error, StreamError::InvalidInput { .. }), "{error}");
        }

        // Source IO errors surface as Io after queued events drain.
        let mut reader = xml_event_reader(
            FailingRead {
                data: xml.as_bytes().to_vec(),
                delivered: false,
            },
            StreamOptions::default(),
        )
        .unwrap();
        let error = loop {
            match reader.next_event() {
                Some(Ok(_)) => continue,
                Some(Err(error)) => break error,
                None => panic!("expected an IO error"),
            }
        };
        assert!(matches!(error, StreamError::Io { .. }), "{error}");
    }

    #[test]
    fn xml_record_and_writer_metrics_expose_profile_hooks() {
        let graph = rich_graph();
        let executor = Executor::new();
        let spec = XmlStreamSpec::new("record@default", "record");
        let mut reader = xml_record_reader(
            &executor,
            &graph,
            &spec,
            std::io::Cursor::new(RICH_WRAPPER.as_bytes()),
            StreamOptions::default(),
        )
        .unwrap();
        let document = reader.next_record().unwrap().unwrap();
        assert!(reader.next_record().is_none());
        let metrics = reader.metrics();
        assert!(metrics.events > 0);
        assert!(metrics.elements >= 2);
        assert_eq!(metrics.records_hydrated, 1);
        assert_eq!(metrics.records_delivered, 1);
        assert_eq!(metrics.input_bytes, RICH_WRAPPER.len());
        assert!(metrics.peak_record_bytes > 0);
        assert!(metrics.hydrate_nanos <= metrics.elapsed_nanos);
        let json: serde_json::Value = serde_json::from_str(&metrics.to_json()).unwrap();
        assert_eq!(json["records_hydrated"], 1);
        assert!(json["hydrate_nanos"].as_u64().is_some());

        let mut out = Vec::new();
        let mut writer = xml_record_writer(
            &executor,
            &graph,
            &spec,
            XmlEmitFraming::Records,
            &mut out,
            StreamOptions::default(),
        )
        .unwrap();
        writer.write_record(&document).unwrap();
        let metrics = writer.metrics();
        assert_eq!(metrics.records, 1);
        assert_eq!(metrics.output_bytes, RICH_RECORD.len());
        assert!(metrics.emit_nanos <= metrics.elapsed_nanos);
        assert!(metrics.serialize_nanos <= metrics.elapsed_nanos);
        let json: serde_json::Value = serde_json::from_str(&metrics.to_json()).unwrap();
        assert_eq!(json["records"], 1);
        writer.finish().unwrap();
    }

    #[test]
    fn xml_reader_reassembles_split_utf8_and_contains_callback_panics() {
        let graph = xml_graph(None);
        let executor = Executor::new();
        let spec = spec();
        let title = "café — 日本語 😀";
        let wrapper =
            format!("<records><record id=\"1\"><title>{title}</title></record></records>");
        // One byte per read splits every multi-byte UTF-8 sequence across chunks.
        let mut reader = xml_record_reader(
            &executor,
            &graph,
            &spec,
            ChunkedRead::new(wrapper.as_bytes().to_vec(), 1),
            StreamOptions::default(),
        )
        .unwrap();
        let document = reader.next_record().unwrap().unwrap();
        assert!(reader.next_record().is_none());
        assert_eq!(
            document
                .root_node()
                .value("title")
                .and_then(|value| value.as_text()),
            Some(title)
        );
        let emitted = emit_records(
            &executor,
            &graph,
            &spec,
            std::slice::from_ref(&document),
            XmlEmitOptions::default(),
        )
        .unwrap();
        assert!(String::from_utf8(emitted).unwrap().contains(title));

        // The event lane reassembles the same split UTF-8 text.
        let mut events = Vec::new();
        let mut reader = xml_event_reader(
            ChunkedRead::new(wrapper.as_bytes().to_vec(), 1),
            StreamOptions::default(),
        )
        .unwrap();
        while let Some(event) = reader.next_event() {
            events.push(event.unwrap());
        }
        let streamed: String = events
            .iter()
            .filter_map(|event| match event {
                XmlEvent::Text(text) => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(streamed, title);
        assert_eq!(reader.stats().input_bytes, wrapper.len());

        // A panic in a push sink is caught by the parser wrapper and resumed
        // in the caller rather than crossing the engine boundary.
        let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            hydrate_xml_records(
                &executor,
                &graph,
                &spec,
                wrapper.as_bytes(),
                StreamOptions::default(),
                |_| -> Result<Flow, StreamError> { panic!("record sink panic") },
            )
        }));
        assert!(panicked.is_err());
        let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            visit_xml_events(
                std::io::Cursor::new(wrapper.as_bytes()),
                StreamOptions::default(),
                |_| -> Result<Flow, StreamError> { panic!("event sink panic") },
            )
        }));
        assert!(panicked.is_err());
    }
}

#[cfg(feature = "yaml")]
#[test]
fn jsonl_stream_round_trips_polymorphic_scalar_members() {
    let scalar_member_row = |wire: &str, plan: &str, member: ScalarType| KvRow::Model {
        wire: wire.into(),
        attribute: wire.into(),
        plan: plan.into(),
        child_register: None,
        polymorphic_map: None,
        scalar_members: Some(Box::new(vec![member])),
        collection: true,
        absent_action: AbsentAction::Set,
        default: None,
        empty_collection_default: false,
        render_nil: RenderNil::Omit,
        render_empty: RenderNil::Omit,
        render_default: false,
        custom: None,
        value_map: None,
        when_attribute: Default::default(),
        unmatched: Default::default(),
    };
    let mut graph = PlanGraph::new();
    graph.insert(
        "element",
        Plan::kv(
            PlanFormat::Jsonl,
            "Element",
            None,
            vec![scalar_row("text", "text", BuiltinType::String, false)],
            None,
        ),
    );
    graph.insert(
        "doc",
        Plan::kv(
            PlanFormat::Jsonl,
            "Doc",
            None,
            vec![
                scalar_row("id", "id", BuiltinType::String, false),
                scalar_member_row(
                    "content",
                    "element",
                    ScalarType::Builtin(BuiltinType::String),
                ),
                scalar_member_row("nums", "element", ScalarType::Builtin(BuiltinType::Integer)),
            ],
            None,
        ),
    );
    graph.validate().unwrap();
    let input = concat!(
        r#"{"id":"p1","content":["a",{"text":"b"},"c"],"nums":["7",{"text":"x"}]}"#,
        "\n",
        r#"{"id":"p2","content":["d"],"nums":[]}"#,
        "\n"
    );
    let executor = Executor::new();
    let documents = executor
        .hydrate_stream_lane(&graph, "doc", input.as_bytes())
        .unwrap();
    assert_eq!(documents.len(), 2);
    let emitted = executor
        .emit_stream_lane(&graph, "doc", &documents)
        .unwrap();
    let lines: Vec<Value> = std::str::from_utf8(&emitted)
        .unwrap()
        .lines()
        .map(|line| Value::parse_json(line).unwrap())
        .collect();
    assert_eq!(
        lines,
        vec![
            Value::parse_json(
                r#"{"id":"p1","content":["a",{"text":"b"},"c"],"nums":[7,{"text":"x"}]}"#
            )
            .unwrap(),
            Value::parse_json(r#"{"id":"p2","content":["d"]}"#).unwrap(),
        ]
    );
}
