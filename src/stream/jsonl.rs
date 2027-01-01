//! Incremental JSON Lines streaming over the plan executor.
//!
//! Framing follows the JSON Lines contract: one JSON value per `\n`-terminated
//! line (blank lines are skipped), parsed with the same neutral
//! `Value::parse_json` parser and hydrated through the same executor as the
//! batch `hydrate_stream_lane` JSONL path, so streaming and batch outputs are
//! byte-identical. Malformed lines are skipped and reported through the
//! warning sink with the batch warning text.

use super::{check_plan, RecordStream, RunState, StreamError, StreamOptions, StreamStats};
use crate::executor::{Executor, HydratedDocument};
use crate::plan::{PlanFormat, PlanGraph};
use crate::value::Value;
use std::io::{BufRead, Write};

/// Pull-based JSONL reader: reads one bounded line at a time from any
/// [`BufRead`], hydrates it, and drops the intermediate value.
pub struct JsonlReader<'a, R: BufRead> {
    executor: &'a Executor,
    graph: &'a PlanGraph,
    plan_id: &'a str,
    reader: R,
    state: RunState,
    warn: Option<&'a mut dyn FnMut(&str)>,
    done: bool,
}

/// Open a bounded JSONL stream over `reader`. Malformed lines are skipped
/// silently; use [`jsonl_reader_with_warnings`] to receive the batch warning
/// text.
pub fn jsonl_reader<'a, R: BufRead>(
    executor: &'a Executor,
    graph: &'a PlanGraph,
    plan_id: &'a str,
    reader: R,
    options: StreamOptions,
) -> Result<JsonlReader<'a, R>, StreamError> {
    check_plan(
        executor,
        graph,
        plan_id,
        PlanFormat::Jsonl,
        crate::host::HostDirection::Read,
    )?;
    Ok(JsonlReader {
        executor,
        graph,
        plan_id,
        reader,
        state: RunState::new(options),
        warn: None,
        done: false,
    })
}

/// [`jsonl_reader`] with a warning sink matching the batch stream lane.
pub fn jsonl_reader_with_warnings<'a, R: BufRead>(
    executor: &'a Executor,
    graph: &'a PlanGraph,
    plan_id: &'a str,
    reader: R,
    options: StreamOptions,
    warn: &'a mut dyn FnMut(&str),
) -> Result<JsonlReader<'a, R>, StreamError> {
    check_plan(
        executor,
        graph,
        plan_id,
        PlanFormat::Jsonl,
        crate::host::HostDirection::Read,
    )?;
    Ok(JsonlReader {
        executor,
        graph,
        plan_id,
        reader,
        state: RunState::new(options),
        warn: Some(warn),
        done: false,
    })
}

impl<R: BufRead> JsonlReader<'_, R> {
    /// Read one `\n`-delimited line without ever growing the line buffer past
    /// `max_record_bytes`. Returns `None` at end of input.
    fn read_line(&mut self) -> Result<Option<Vec<u8>>, StreamError> {
        let mut line: Vec<u8> = Vec::new();
        loop {
            self.state.check_control()?;
            let available = self.reader.fill_buf().map_err(|error| StreamError::Io {
                detail: error.to_string(),
            })?;
            if available.is_empty() {
                return Ok((!line.is_empty()).then_some(line));
            }
            let newline = available.iter().position(|&byte| byte == b'\n');
            let chunk_len = newline.unwrap_or(available.len());
            let consumed = match newline {
                Some(_) => chunk_len + 1,
                None => chunk_len,
            };
            let new_len = line.len() + chunk_len;
            if let Some(limit) = self.state.options().max_record_bytes {
                if new_len > limit {
                    return Err(StreamError::RecordTooLarge {
                        limit,
                        observed: new_len,
                    });
                }
            }
            self.state.add_input_bytes(consumed)?;
            line.extend_from_slice(&available[..chunk_len]);
            self.reader.consume(consumed);
            if newline.is_some() {
                return Ok(Some(line));
            }
        }
    }

    fn advance(&mut self) -> Result<Option<HydratedDocument>, StreamError> {
        loop {
            let Some(line) = self.read_line()? else {
                return Ok(None);
            };
            let text = std::str::from_utf8(&line).map_err(|error| StreamError::InvalidInput {
                detail: format!("jsonl line is not valid UTF-8: {error}"),
            })?;
            if text.trim().is_empty() {
                continue;
            }
            self.state.check_record_bytes(line.len())?;
            let value = match Value::parse_json(text) {
                Ok(value) => value,
                Err(error) => {
                    self.state.note_skipped();
                    let message = format!("Skipping invalid line: {error}");
                    if let Some(warn) = self.warn.as_deref_mut() {
                        warn(&message);
                    }
                    continue;
                }
            };
            self.state.check_record_start()?;
            let document = self
                .executor
                .hydrate(self.graph, self.plan_id, &value)
                .map_err(StreamError::Execution)?;
            self.state.record_delivered();
            return Ok(Some(document));
        }
    }
}

impl<R: BufRead> JsonlReader<'_, R> {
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
        self.state.stats()
    }
}

impl<R: BufRead> RecordStream for JsonlReader<'_, R> {
    fn next_record(&mut self) -> Option<Result<HydratedDocument, StreamError>> {
        JsonlReader::next_record(self)
    }

    fn stats(&self) -> StreamStats {
        JsonlReader::stats(self)
    }
}

impl<R: BufRead> Iterator for JsonlReader<'_, R> {
    type Item = Result<HydratedDocument, StreamError>;

    fn next(&mut self) -> Option<Self::Item> {
        self.next_record()
    }
}

/// Incremental JSONL writer: emits one record at a time into any
/// [`std::io::Write`], separated by a single `\n` with no trailing newline
/// (byte-identical to `emit_stream_lane`'s JSONL output).
pub struct JsonlWriter<'a, W: Write> {
    executor: &'a Executor,
    graph: &'a PlanGraph,
    plan_id: &'a str,
    writer: W,
    state: RunState,
    written: usize,
}

/// Open a bounded JSONL writer over `writer`.
pub fn jsonl_writer<'a, W: Write>(
    executor: &'a Executor,
    graph: &'a PlanGraph,
    plan_id: &'a str,
    writer: W,
    options: StreamOptions,
) -> Result<JsonlWriter<'a, W>, StreamError> {
    check_plan(
        executor,
        graph,
        plan_id,
        PlanFormat::Jsonl,
        crate::host::HostDirection::Write,
    )?;
    Ok(JsonlWriter {
        executor,
        graph,
        plan_id,
        writer,
        state: RunState::new(options),
        written: 0,
    })
}

impl<W: Write> JsonlWriter<'_, W> {
    /// Emit one record. The serialized record is checked against
    /// `max_record_bytes` before any byte is written.
    pub fn write_record(&mut self, document: &HydratedDocument) -> Result<(), StreamError> {
        self.state.check_record_start()?;
        let value = self
            .executor
            .emit(self.graph, self.plan_id, document)
            .map_err(StreamError::Execution)?;
        let value = crate::lanes::ruby_stream_value(self.graph, self.plan_id, value);
        let text = value.to_json_string();
        if let Some(limit) = self.state.options().max_record_bytes {
            if text.len() > limit {
                return Err(StreamError::RecordTooLarge {
                    limit,
                    observed: text.len(),
                });
            }
        }
        if self.written > 0 {
            self.writer.write_all(b"\n").map_err(write_error)?;
            self.state.note_separator(1);
        }
        self.writer
            .write_all(text.as_bytes())
            .map_err(write_error)?;
        self.state.note_output(text.len())?;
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

/// Write a slice of hydrated documents as JSONL.
pub fn write_jsonl<'a, W, I>(
    executor: &'a Executor,
    graph: &'a PlanGraph,
    plan_id: &'a str,
    writer: W,
    documents: I,
    options: StreamOptions,
) -> Result<StreamStats, StreamError>
where
    W: Write,
    I: IntoIterator<Item = HydratedDocument>,
{
    let mut out = jsonl_writer(executor, graph, plan_id, writer, options)?;
    for document in documents {
        out.write_record(&document)?;
    }
    out.finish()
}

/// Pipe a JSONL record stream into a JSONL writer one record at a time.
pub fn pump_jsonl<'a, W, S>(
    executor: &'a Executor,
    graph: &'a PlanGraph,
    plan_id: &'a str,
    writer: W,
    stream: &mut S,
    options: StreamOptions,
) -> Result<StreamStats, StreamError>
where
    W: Write,
    S: RecordStream,
{
    let mut out = jsonl_writer(executor, graph, plan_id, writer, options)?;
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
