//! Document-at-a-time YAML stream (`yamls`) streaming over the plan executor.
//!
//! The yeptris stream iterator frames each document engine-side (scanner
//! accurate: a quoted scalar spanning a marker-looking line never splits) and
//! exposes the framed document's byte slice. This module calls the engine's
//! own iterator, then re-parses exactly that slice with the crate's YAML 1.1
//! value route (`yaml11_document`) so streaming hydration matches the batch
//! `hydrate_stream_lane` YAMLS semantics (Psych-compatible typing, merge keys,
//! anchors) document for document.
//!
//! Engine limit, stated honestly: the yeptris stream iterator borrows a
//! contiguous input buffer (`&[u8]`), so the caller supplies the whole stream
//! bytes. Memory retained by this module is bounded by the largest document
//! (each document tree is dropped after hydration), not by the number of
//! documents; the caller-owned input buffer is the one whole-stream allocation.

use super::{check_plan, RecordStream, RunState, StreamError, StreamOptions, StreamStats};
use crate::executor::{Executor, HydratedDocument};
use crate::plan::{PlanFormat, PlanGraph};
use crate::value::Value;
use std::ffi::{c_char, c_int, c_void, CStr};
use std::io::Write;

// The yeptris crate links libyeptris and declares the stream-iterator
// functions privately; the public engine header (`yeptris/parse.h`) exposes
// the slice/buffer accessors this module needs to re-parse each framed
// document through the crate's YAML 1.1 value route. The declarations mirror
// the engine's ABI-pinned signatures.
type YeptrisStreamIter = *mut c_void;
type YeptrisDocument = *mut c_void;

const YEPTRIS_OK: c_int = 0;
const YEPTRIS_ERROR_PARSE: c_int = 1;
const YEPTRIS_ERROR_DEPTH: c_int = 3;

extern "C" {
    fn yeptris_stream_iter_new(
        buf: *const c_char,
        len: usize,
        opts: *const c_void,
    ) -> YeptrisStreamIter;
    fn yeptris_stream_iter_next(
        it: YeptrisStreamIter,
        out: *mut YeptrisDocument,
        index: *mut usize,
    ) -> c_int;
    fn yeptris_stream_iter_slice(it: *const c_void, off: *mut usize, len: *mut usize) -> c_int;
    fn yeptris_stream_iter_buffer(
        it: *const c_void,
        buf: *mut *const c_char,
        len: *mut usize,
    ) -> c_int;
    fn yeptris_stream_iter_free(it: YeptrisStreamIter);
    fn yeptris_document_free(doc: YeptrisDocument);
    fn yeptris_last_error(line: *mut u32, col: *mut u32) -> *const c_char;
}

fn engine_error_message() -> String {
    let mut line: u32 = 0;
    let mut col: u32 = 0;
    let pointer = unsafe { yeptris_last_error(&mut line, &mut col) };
    let message = if pointer.is_null() {
        String::new()
    } else {
        unsafe { CStr::from_ptr(pointer) }
            .to_string_lossy()
            .into_owned()
    };
    if message.is_empty() {
        format!("yaml stream document failed at line {line}, column {col}")
    } else if line > 0 {
        format!("{message} (line {line}, column {col})")
    } else {
        message
    }
}

/// Pull-based YAMLS reader: frames one document at a time through the
/// yeptris stream iterator and hydrates it with the YAML 1.1 value route.
pub struct YamlsReader<'a> {
    executor: &'a Executor,
    graph: &'a PlanGraph,
    plan_id: &'a str,
    /// The iterator borrows the input bytes until it is freed; this field
    /// keeps the borrow alive for the reader's lifetime.
    _input: &'a [u8],
    iter: YeptrisStreamIter,
    state: RunState,
    warn: Option<&'a mut dyn FnMut(&str)>,
    done: bool,
    last_error: Option<String>,
}

/// Open a bounded YAMLS stream over the caller-owned stream bytes.
pub fn yamls_reader<'a>(
    executor: &'a Executor,
    graph: &'a PlanGraph,
    plan_id: &'a str,
    input: &'a [u8],
    options: StreamOptions,
) -> Result<YamlsReader<'a>, StreamError> {
    let mut state = RunState::new(options);
    state.set_input_bytes(input.len())?;
    let iter = open_iterator(executor, graph, plan_id, input)?;
    Ok(YamlsReader {
        executor,
        graph,
        plan_id,
        _input: input,
        iter,
        state,
        warn: None,
        done: false,
        last_error: None,
    })
}

/// [`yamls_reader`] with a warning sink matching the batch stream lane.
pub fn yamls_reader_with_warnings<'a>(
    executor: &'a Executor,
    graph: &'a PlanGraph,
    plan_id: &'a str,
    input: &'a [u8],
    options: StreamOptions,
    warn: &'a mut dyn FnMut(&str),
) -> Result<YamlsReader<'a>, StreamError> {
    let mut state = RunState::new(options);
    state.set_input_bytes(input.len())?;
    let iter = open_iterator(executor, graph, plan_id, input)?;
    Ok(YamlsReader {
        executor,
        graph,
        plan_id,
        _input: input,
        iter,
        state,
        warn: Some(warn),
        done: false,
        last_error: None,
    })
}

fn open_iterator(
    executor: &Executor,
    graph: &PlanGraph,
    plan_id: &str,
    input: &[u8],
) -> Result<YeptrisStreamIter, StreamError> {
    check_plan(
        executor,
        graph,
        plan_id,
        PlanFormat::Yamls,
        crate::host::HostDirection::Read,
    )?;
    let iter = unsafe {
        yeptris_stream_iter_new(
            input.as_ptr() as *const c_char,
            input.len(),
            std::ptr::null(),
        )
    };
    if iter.is_null() {
        return Err(StreamError::InvalidInput {
            detail: "yeptris could not allocate a stream iterator".into(),
        });
    }
    Ok(iter)
}

impl Drop for YamlsReader<'_> {
    fn drop(&mut self) {
        if !self.iter.is_null() {
            unsafe { yeptris_stream_iter_free(self.iter) };
            self.iter = std::ptr::null_mut();
        }
    }
}

impl YamlsReader<'_> {
    fn advance(&mut self) -> Result<Option<HydratedDocument>, StreamError> {
        loop {
            self.state.check_control()?;
            let mut document: YeptrisDocument = std::ptr::null_mut();
            let mut index: usize = 0;
            let status = unsafe { yeptris_stream_iter_next(self.iter, &mut document, &mut index) };
            if status == YEPTRIS_OK {
                if document.is_null() {
                    // Clean end of stream. Mirror the batch lane's verdict
                    // for a stream whose every document failed: an error,
                    // not an empty result.
                    if self.state.stats().records == 0 && self.state.stats().skipped > 0 {
                        return Err(StreamError::InvalidInput {
                            detail: self.last_error.clone().unwrap_or_else(|| {
                                "yaml stream contained no valid documents".into()
                            }),
                        });
                    }
                    return Ok(None);
                }
                unsafe { yeptris_document_free(document) };
                let mut offset: usize = 0;
                let mut length: usize = 0;
                let slice_status =
                    unsafe { yeptris_stream_iter_slice(self.iter, &mut offset, &mut length) };
                if slice_status != YEPTRIS_OK {
                    return Err(StreamError::InvalidInput {
                        detail: "yeptris stream iterator reported no slice for a document".into(),
                    });
                }
                let mut buffer: *const c_char = std::ptr::null();
                let mut buffer_len: usize = 0;
                let buffer_status =
                    unsafe { yeptris_stream_iter_buffer(self.iter, &mut buffer, &mut buffer_len) };
                if buffer_status != YEPTRIS_OK || buffer.is_null() {
                    return Err(StreamError::InvalidInput {
                        detail: "yeptris stream iterator reported no active buffer".into(),
                    });
                }
                if offset.saturating_add(length) > buffer_len {
                    return Err(StreamError::InvalidInput {
                        detail: "yeptris stream iterator slice is out of bounds".into(),
                    });
                }
                let bytes = unsafe { std::slice::from_raw_parts(buffer as *const u8, buffer_len) };
                let slice = &bytes[offset..offset + length];
                self.state.check_record_bytes(slice.len())?;
                match crate::lanes::yaml_runtime::yaml11_parse_document(slice) {
                    Ok(serde_json::Value::Null) => continue,
                    Ok(value) => {
                        self.state.check_record_start()?;
                        let neutral = Value::from(value);
                        let hydrated = self
                            .executor
                            .hydrate(self.graph, self.plan_id, &neutral)
                            .map_err(StreamError::Execution)?;
                        self.state.record_delivered();
                        return Ok(Some(hydrated));
                    }
                    Err(error) => {
                        self.state.note_skipped();
                        let message = format!("Skipping invalid yaml: {error}");
                        self.last_error = Some(error);
                        if let Some(warn) = self.warn.as_deref_mut() {
                            warn(&message);
                        }
                        continue;
                    }
                }
            }
            // Per-document failure: the iterator has already resynced to the
            // next line-start marker. Parse and depth failures are skipped
            // with a warning like the batch lane; stream-fatal classes end
            // the walk with an error.
            if status == YEPTRIS_ERROR_PARSE || status == YEPTRIS_ERROR_DEPTH {
                let message = engine_error_message();
                self.state.note_skipped();
                let warning = format!("Skipping invalid yaml: {message}");
                self.last_error = Some(message);
                if let Some(warn) = self.warn.as_deref_mut() {
                    warn(&warning);
                }
                continue;
            }
            return Err(StreamError::InvalidInput {
                detail: engine_error_message(),
            });
        }
    }
}

impl YamlsReader<'_> {
    /// Pull the next hydrated document; see [`RecordStream::next_record`].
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

impl RecordStream for YamlsReader<'_> {
    fn next_record(&mut self) -> Option<Result<HydratedDocument, StreamError>> {
        YamlsReader::next_record(self)
    }

    fn stats(&self) -> StreamStats {
        YamlsReader::stats(self)
    }
}

impl Iterator for YamlsReader<'_> {
    type Item = Result<HydratedDocument, StreamError>;

    fn next(&mut self) -> Option<Self::Item> {
        self.next_record()
    }
}

/// Incremental YAMLS writer: emits one record at a time through the Psych
/// block emitter, separated by a single `\n` with no trailing newline
/// (byte-identical to `emit_stream_lane`'s YAMLS output).
pub struct YamlsWriter<'a, W: Write> {
    executor: &'a Executor,
    graph: &'a PlanGraph,
    plan_id: &'a str,
    writer: W,
    state: RunState,
    written: usize,
}

/// Open a bounded YAMLS writer over `writer`.
pub fn yamls_writer<'a, W: Write>(
    executor: &'a Executor,
    graph: &'a PlanGraph,
    plan_id: &'a str,
    writer: W,
    options: StreamOptions,
) -> Result<YamlsWriter<'a, W>, StreamError> {
    check_plan(
        executor,
        graph,
        plan_id,
        PlanFormat::Yamls,
        crate::host::HostDirection::Write,
    )?;
    Ok(YamlsWriter {
        executor,
        graph,
        plan_id,
        writer,
        state: RunState::new(options),
        written: 0,
    })
}

impl<W: Write> YamlsWriter<'_, W> {
    /// Emit one record. The serialized document is checked against
    /// `max_record_bytes` before any byte is written.
    pub fn write_record(&mut self, document: &HydratedDocument) -> Result<(), StreamError> {
        self.state.check_record_start()?;
        let value = self
            .executor
            .emit(self.graph, self.plan_id, document)
            .map_err(StreamError::Execution)?;
        let value = crate::lanes::ruby_stream_value(self.graph, self.plan_id, value);
        let json: serde_json::Value = value.into();
        let mut text = crate::lanes::yaml_runtime::yaml_psych_dump(&json)
            .map_err(|detail| StreamError::InvalidInput { detail })?;
        if text.ends_with('\n') {
            text.pop();
        }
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

/// Write a slice of hydrated documents as a YAML stream.
pub fn write_yamls<'a, W, I>(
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
    let mut out = yamls_writer(executor, graph, plan_id, writer, options)?;
    for document in documents {
        out.write_record(&document)?;
    }
    out.finish()
}

/// Pipe a YAMLS record stream into a YAMLS writer one document at a time.
pub fn pump_yamls<'a, W, S>(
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
    let mut out = yamls_writer(executor, graph, plan_id, writer, options)?;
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
