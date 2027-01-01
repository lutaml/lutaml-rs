//! Compact, versioned plan wire, precompiled plan blobs and plan cache.
//!
//! The existing JSON plan wire (`PlanGraph::to_json` / `from_json`) stays the
//! reference shape and is untouched. This module adds two compact encodings of
//! the same graph, both wrapped in a self-describing, version-pinned envelope:
//!
//! * **compact tagged JSON** (`to_compact_json` / `from_compact_json`) — a
//!   JSON envelope with a deduplicated string table and tagged value arrays.
//!   It is always available, including builds without a native engine.
//! * **binary CBOR** (`to_binary` / `from_binary`) — the same envelope encoded
//!   through the yeptris CBOR face (`moxml::yeptris::cbor`, canonical RFC 8949
//!   encoding) behind the fixed [`PLAN_BINARY_MAGIC`] prefix. It is available
//!   on non-wasm targets whenever the `moxml` dependency is compiled in
//!   (`generator` or `runtime`), which includes the default build; wasm builds
//!   fall back to the compact tagged JSON wire.
//!
//! Both encodings serialize the plan graph through its existing serde model
//! (`PlanGraph`'s `Serialize` and `PlanGraph::from_value`), then apply a
//! generic value-tree compaction: repeated strings (object keys and string
//! values) are interned once in a deterministic first-appearance string table
//! and replaced by table indices; numbers keep their exact lexical spelling;
//! object member order is preserved. No plan field is re-declared in a
//! parallel wire model, so fields added to the plan graph stay in the compact
//! wire automatically.
//!
//! The envelope is a five-element array (v1):
//!
//! ```text
//! [ schema, wire_version, plan_version, strings, root ]
//! ```
//!
//! * `schema` — `"lutaml.plan.wire"` ([`PLAN_WIRE_SCHEMA`])
//! * `wire_version` — 1 ([`PLAN_WIRE_VERSION`]), the envelope/value encoding
//! * `plan_version` — 1 ([`PLAN_VERSION`]), the plan row vocabulary
//! * `strings` — `[String, ...]` deduplicated string table
//! * `root` — compact tagged value tree of the JSON plan graph
//!
//! The compact value tree encodes null as `null`, booleans as booleans,
//! strings and object keys as unsigned string-table indices, numbers as exact
//! decimal strings, lists as `[0, element, ...]` and objects as
//! `[1, key_index, value, ...]` (member order preserved, including through
//! canonical CBOR where map keys would be sorted).
//!
//! Decoding is a single pass: the envelope visitor validates the schema and
//! both versions before reading the root, then resolves string-table indices
//! directly into the JSON value tree handed to [`PlanGraph::from_value`]. The
//! bounds of every string-table reference, exact number tokens, duplicate
//! object keys, nesting depth and finally the graph structure itself
//! ([`PlanGraph::validate`]) are all checked; failures are reported as
//! [`PlanError`] with the failing value path or plan id.

use super::{PlanError, PlanGraph, PLAN_VERSION};
use serde::de::{self, DeserializeSeed, MapAccess, SeqAccess, Visitor};
use serde::ser::{SerializeSeq, Serializer};
use serde::{Deserialize, Deserializer, Serialize};
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::fmt::{self, Write as _};
use std::path::Path;
use std::sync::{Arc, Mutex};

/// The schema identifier carried by the compact plan wire envelope.
pub const PLAN_WIRE_SCHEMA: &str = "lutaml.plan.wire";

/// The compact plan wire envelope version implemented by this crate.
pub const PLAN_WIRE_VERSION: u32 = 1;

/// The schema identifier reported for the existing JSON plan graph wire.
pub const PLAN_GRAPH_WIRE_SCHEMA: &str = "lutaml.plan.graph";

/// The fixed prefix of a binary (CBOR) plan wire blob.
pub const PLAN_BINARY_MAGIC: [u8; 8] = *b"LTPLAN01";

/// Maximum nesting depth of a compact wire value tree.
pub const MAX_WIRE_VALUE_DEPTH: usize = 512;

/// Prefix of a structured fault embedded in a serde deserialization error.
const FAULT_PREFIX: &str = "lutaml-plan-wire:";

/// The key serde_json uses to present an arbitrary-precision number during
/// `deserialize_any`. Compact wire numbers are carried as exact decimal
/// strings, so this token only appears for malformed or hand-edited input.
const SERDE_JSON_NUMBER_TOKEN: &str = "$serde_json::private::Number";

/// The wire encodings a plan graph can be serialized to and loaded from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PlanWireFormat {
    /// The existing JSON plan graph wire (`{"plan_version":1,"plans":{...}}`).
    Json,
    /// The compact tagged JSON envelope with a string table.
    CompactJson,
    /// The binary CBOR envelope behind the [`PLAN_BINARY_MAGIC`] prefix.
    Binary,
}

impl PlanWireFormat {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Json => "json",
            Self::CompactJson => "compact-json",
            Self::Binary => "binary",
        }
    }

    /// Whether this build can encode and decode the format.
    pub const fn is_available(self) -> bool {
        match self {
            Self::Json | Self::CompactJson => true,
            Self::Binary => binary_available(),
        }
    }

    /// Parse a wire format name (`json`, `compact-json`, `compact`, `binary`,
    /// `cbor`).
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "json" => Some(Self::Json),
            "compact-json" | "compact" | "compact_json" => Some(Self::CompactJson),
            "binary" | "cbor" => Some(Self::Binary),
            _ => None,
        }
    }
}

impl fmt::Display for PlanWireFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl std::str::FromStr for PlanWireFormat {
    type Err = PlanError;

    fn from_str(input: &str) -> Result<Self, Self::Err> {
        Self::parse(input).ok_or_else(|| PlanError::InvalidWire {
            plan_id: None,
            detail: format!(
                "unknown plan wire format {input:?}; expected json, compact-json or binary"
            ),
        })
    }
}

/// Whether the native CBOR engine (`moxml::yeptris`) is compiled into this
/// build. The engine is available on non-wasm targets whenever `moxml` is
/// compiled in (`generator` or `runtime`); wasm builds fall back to the
/// compact tagged JSON wire.
pub const fn binary_available() -> bool {
    cfg!(all(
        any(feature = "generator", feature = "runtime"),
        not(target_arch = "wasm32")
    ))
}

/// Metadata returned by [`inspect_wire`] without the caller having to keep the
/// decoded graph: schema identity, pinned versions and the plan ids present.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlanWireInfo {
    pub format: PlanWireFormat,
    pub schema: String,
    pub wire_version: u32,
    pub plan_version: u32,
    pub wire_bytes: usize,
    pub string_count: usize,
    pub plan_ids: Vec<String>,
}

/// A precompiled plan graph blob: validated, deterministic wire bytes that can
/// be cached in memory or persisted across processes and decoded later.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlanBlob {
    format: PlanWireFormat,
    bytes: Vec<u8>,
}

impl PlanBlob {
    /// Compile a graph to the preferred blob encoding: binary CBOR when the
    /// native engine is available, compact tagged JSON otherwise.
    pub fn compile(graph: &PlanGraph) -> Result<Self, PlanError> {
        let format = if binary_available() {
            PlanWireFormat::Binary
        } else {
            PlanWireFormat::CompactJson
        };
        Self::with_format(graph, format)
    }

    /// Compile a graph to an explicit wire encoding.
    pub fn with_format(graph: &PlanGraph, format: PlanWireFormat) -> Result<Self, PlanError> {
        let bytes = graph.to_wire(format)?;
        Ok(Self { format, bytes })
    }

    /// Wrap existing wire bytes after validating them. The encoding is
    /// detected from the bytes (`LTPLAN01` magic selects the binary wire, a
    /// JSON array starting with `[` the compact tagged JSON envelope).
    pub fn from_bytes(bytes: impl Into<Vec<u8>>) -> Result<Self, PlanError> {
        let bytes = bytes.into();
        let format = detect_format(&bytes)?;
        let info = inspect_wire(&bytes)?;
        if info.format != format {
            return Err(PlanError::InvalidWire {
                plan_id: None,
                detail: format!(
                    "plan blob format mismatch: detected {format}, inspected {}",
                    info.format
                ),
            });
        }
        Ok(Self { format, bytes })
    }

    /// Decode the blob back into a validated plan graph.
    pub fn decode(&self) -> Result<PlanGraph, PlanError> {
        PlanGraph::from_wire(&self.bytes)
    }

    /// The pinned wire metadata of the blob.
    pub fn info(&self) -> Result<PlanWireInfo, PlanError> {
        inspect_wire(&self.bytes)
    }

    pub fn format(&self) -> PlanWireFormat {
        self.format
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }

    pub fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }

    /// Persist the blob bytes to a path (created/truncated).
    pub fn write_to(&self, path: impl AsRef<Path>) -> Result<(), PlanError> {
        let path = path.as_ref();
        std::fs::write(path, &self.bytes).map_err(|error| PlanError::Io {
            path: Some(path.display().to_string()),
            detail: error.to_string(),
        })
    }

    /// Read and validate a blob written by [`PlanBlob::write_to`].
    pub fn read_from(path: impl AsRef<Path>) -> Result<Self, PlanError> {
        let path = path.as_ref();
        let bytes = std::fs::read(path).map_err(|error| PlanError::Io {
            path: Some(path.display().to_string()),
            detail: error.to_string(),
        })?;
        let format = detect_format(&bytes)?;
        inspect_wire(&bytes)?;
        Ok(Self { format, bytes })
    }
}

impl Serialize for PlanBlob {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_bytes(&self.bytes)
    }
}

/// A thread-safe in-memory cache of validated plan graphs keyed by a
/// caller-supplied registration key (for hosts, typically the model/format/
/// register identity of the plan).
///
/// Precompiled [`PlanBlob`] bytes load through the same cache: a blob decoded
/// once is shared through an `Arc`, so a long-lived process or CLI pays the
/// wire decode cost once per key.
#[derive(Debug, Default)]
pub struct PlanCache {
    entries: Mutex<BTreeMap<String, Arc<PlanGraph>>>,
}

impl PlanCache {
    pub fn new() -> Self {
        Self::default()
    }

    fn entries(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, Arc<PlanGraph>>> {
        self.entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Register an already-built graph under `key`, replacing any prior entry.
    pub fn register(&self, key: impl Into<String>, graph: PlanGraph) -> Arc<PlanGraph> {
        let graph = Arc::new(graph);
        self.entries().insert(key.into(), Arc::clone(&graph));
        graph
    }

    /// Register a graph that is already shared.
    pub fn register_shared(&self, key: impl Into<String>, graph: Arc<PlanGraph>) -> Arc<PlanGraph> {
        self.entries().insert(key.into(), Arc::clone(&graph));
        graph
    }

    /// Decode wire bytes (any [`PlanWireFormat`]) and register the graph.
    /// A decode failure leaves the cache untouched.
    pub fn register_wire(
        &self,
        key: impl Into<String>,
        bytes: &[u8],
    ) -> Result<Arc<PlanGraph>, PlanError> {
        let graph = PlanGraph::from_wire(bytes)?;
        Ok(self.register(key, graph))
    }

    /// Decode a precompiled blob and register the graph.
    pub fn register_blob(
        &self,
        key: impl Into<String>,
        blob: &PlanBlob,
    ) -> Result<Arc<PlanGraph>, PlanError> {
        let graph = blob.decode()?;
        Ok(self.register(key, graph))
    }

    /// Read, validate and register a persisted blob.
    pub fn load_file(
        &self,
        key: impl Into<String>,
        path: impl AsRef<Path>,
    ) -> Result<Arc<PlanGraph>, PlanError> {
        let blob = PlanBlob::read_from(path)?;
        self.register_blob(key, &blob)
    }

    pub fn get(&self, key: &str) -> Option<Arc<PlanGraph>> {
        self.entries().get(key).cloned()
    }

    pub fn remove(&self, key: &str) -> Option<Arc<PlanGraph>> {
        self.entries().remove(key)
    }

    pub fn clear(&self) {
        self.entries().clear();
    }

    pub fn len(&self) -> usize {
        self.entries().len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries().is_empty()
    }

    pub fn keys(&self) -> Vec<String> {
        self.entries().keys().cloned().collect()
    }
}

// ---- Structured faults -------------------------------------------------------

/// A failure raised while decoding an envelope, carried through serde's error
/// channel as a prefixed string so the typed [`PlanError`] survives the
/// engine's error type.
enum WireFault {
    UnsupportedWireVersion { found: u32, supported: u32 },
    UnsupportedVersion { found: u32, supported: u32 },
    InvalidWire(String),
}

impl WireFault {
    fn encode(&self) -> String {
        match self {
            Self::UnsupportedWireVersion { found, supported } => {
                format!("{FAULT_PREFIX}wire_version:{found}:{supported}")
            }
            Self::UnsupportedVersion { found, supported } => {
                format!("{FAULT_PREFIX}plan_version:{found}:{supported}")
            }
            Self::InvalidWire(detail) => format!("{FAULT_PREFIX}invalid:{detail}"),
        }
    }

    fn decode(message: &str) -> Option<PlanError> {
        let start = message.find(FAULT_PREFIX)?;
        let rest = &message[start + FAULT_PREFIX.len()..];
        let (kind, body) = rest.split_once(':')?;
        let tokens = || {
            body.split(|character: char| character == ':' || character.is_whitespace())
                .filter(|token| !token.is_empty())
        };
        match kind {
            "wire_version" => {
                let mut tokens = tokens();
                Some(PlanError::UnsupportedWireVersion {
                    found: tokens.next()?.parse().ok()?,
                    supported: tokens.next()?.parse().ok()?,
                })
            }
            "plan_version" => {
                let mut tokens = tokens();
                Some(PlanError::UnsupportedVersion {
                    plan_id: "<graph>".into(),
                    found: tokens.next()?.parse().ok()?,
                    supported: tokens.next()?.parse().ok()?,
                })
            }
            "invalid" => Some(PlanError::InvalidWire {
                plan_id: None,
                detail: body.to_owned(),
            }),
            _ => None,
        }
    }
}

fn fault_error<E: de::Error>(fault: WireFault) -> E {
    E::custom(fault.encode())
}

fn decode_engine_error(prefix: &str, error: impl fmt::Display) -> PlanError {
    let message = error.to_string();
    if let Some(error) = WireFault::decode(&message) {
        return error;
    }
    PlanError::InvalidWire {
        plan_id: None,
        detail: format!("{prefix}: {message}"),
    }
}

// ---- Compact value tree ------------------------------------------------------

/// One value of the compact wire value tree.
///
/// Encoding (both JSON and CBOR):
///
/// * null -> null
/// * bool -> bool
/// * string value / object key -> unsigned integer index into the string table
/// * number -> the exact JSON number token as a string
/// * list -> array `[0, element, ...]`
/// * object -> array `[1, key_index, value, ...]` preserving member order
///
/// The explicit list/object tag keeps member order intact through canonical
/// CBOR encoding (canonical CBOR sorts map keys, arrays keep their order).
#[derive(Clone, Debug, PartialEq, Eq)]
enum WireValue {
    Null,
    Bool(bool),
    StringRef(u32),
    Number(String),
    List(Vec<WireValue>),
    Object(Vec<(u32, WireValue)>),
}

impl Serialize for WireValue {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Null => serializer.serialize_unit(),
            Self::Bool(value) => serializer.serialize_bool(*value),
            Self::StringRef(index) => serializer.serialize_u32(*index),
            Self::Number(text) => serializer.serialize_str(text),
            Self::List(items) => {
                let mut seq = serializer.serialize_seq(Some(items.len() + 1))?;
                seq.serialize_element(&0u32)?;
                for item in items {
                    seq.serialize_element(item)?;
                }
                seq.end()
            }
            Self::Object(entries) => {
                let mut seq = serializer.serialize_seq(Some(entries.len() * 2 + 1))?;
                seq.serialize_element(&1u32)?;
                for (key, value) in entries {
                    seq.serialize_element(key)?;
                    seq.serialize_element(value)?;
                }
                seq.end()
            }
        }
    }
}

struct Interner {
    strings: Vec<String>,
    indices: HashMap<String, u32>,
}

impl Interner {
    fn new() -> Self {
        Self {
            strings: Vec::with_capacity(64),
            indices: HashMap::with_capacity(64),
        }
    }

    fn intern(&mut self, text: &str) -> u32 {
        if let Some(index) = self.indices.get(text) {
            return *index;
        }
        let index = self.strings.len() as u32;
        self.strings.push(text.to_owned());
        self.indices.insert(text.to_owned(), index);
        index
    }

    fn encode(&mut self, value: &serde_json::Value, depth: usize) -> Result<WireValue, PlanError> {
        match value {
            serde_json::Value::Null => Ok(WireValue::Null),
            serde_json::Value::Bool(flag) => Ok(WireValue::Bool(*flag)),
            serde_json::Value::Number(number) => Ok(WireValue::Number(number.to_string())),
            serde_json::Value::String(text) => Ok(WireValue::StringRef(self.intern(text))),
            serde_json::Value::Array(items) => {
                if depth >= MAX_WIRE_VALUE_DEPTH {
                    return Err(PlanError::InvalidWire {
                        plan_id: None,
                        detail: format!(
                            "compact plan wire value nesting exceeds {MAX_WIRE_VALUE_DEPTH} levels"
                        ),
                    });
                }
                let mut encoded = Vec::with_capacity(items.len());
                for item in items {
                    encoded.push(self.encode(item, depth + 1)?);
                }
                Ok(WireValue::List(encoded))
            }
            serde_json::Value::Object(map) => {
                if depth >= MAX_WIRE_VALUE_DEPTH {
                    return Err(PlanError::InvalidWire {
                        plan_id: None,
                        detail: format!(
                            "compact plan wire value nesting exceeds {MAX_WIRE_VALUE_DEPTH} levels"
                        ),
                    });
                }
                let mut entries = Vec::with_capacity(map.len());
                for (key, item) in map {
                    let encoded = self.encode(item, depth + 1)?;
                    entries.push((self.intern(key), encoded));
                }
                Ok(WireValue::Object(entries))
            }
        }
    }
}

// ---- Single-pass value decoding ----------------------------------------------

enum PathSegment<'a> {
    Key(&'a str),
    Index(usize),
}

fn describe_path(path: &RefCell<Vec<PathSegment<'_>>>) -> String {
    let mut out = String::from("root");
    for segment in path.borrow().iter() {
        match segment {
            PathSegment::Key(key) => {
                out.push('.');
                out.push_str(key);
            }
            PathSegment::Index(index) => {
                let _ = write!(out, "[{index}]");
            }
        }
    }
    out
}

fn path_error<E: de::Error>(path: &RefCell<Vec<PathSegment<'_>>>, message: impl AsRef<str>) -> E {
    fault_error(WireFault::InvalidWire(format!(
        "at {}: {}",
        describe_path(path),
        message.as_ref()
    )))
}

struct WireValueSeed<'a> {
    strings: &'a [String],
    path: &'a RefCell<Vec<PathSegment<'a>>>,
    depth: usize,
}

impl<'de> DeserializeSeed<'de> for WireValueSeed<'_> {
    type Value = serde_json::Value;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
        deserializer.deserialize_any(WireValueVisitor {
            strings: self.strings,
            path: self.path,
            depth: self.depth,
        })
    }
}

struct WireValueVisitor<'a> {
    strings: &'a [String],
    path: &'a RefCell<Vec<PathSegment<'a>>>,
    depth: usize,
}

impl WireValueVisitor<'_> {
    fn resolve_ref<E: de::Error>(&self, index: u32) -> Result<serde_json::Value, E> {
        match self.strings.get(index as usize) {
            Some(text) => Ok(serde_json::Value::String(text.clone())),
            None => Err(path_error(
                self.path,
                format!(
                    "value string table index {index} is out of range ({} entries)",
                    self.strings.len()
                ),
            )),
        }
    }

    fn exact_number<E: de::Error>(&self, text: &str) -> Result<serde_json::Value, E> {
        serde_json::from_str::<serde_json::Number>(text)
            .map(serde_json::Value::Number)
            .map_err(|error| {
                path_error(
                    self.path,
                    format!("invalid exact number token {text:?}: {error}"),
                )
            })
    }
}

impl<'de> Visitor<'de> for WireValueVisitor<'_> {
    type Value = serde_json::Value;

    fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        formatter.write_str("a compact plan wire value")
    }

    fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
        Ok(serde_json::Value::Null)
    }

    fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
        Ok(serde_json::Value::Null)
    }

    fn visit_bool<E: de::Error>(self, value: bool) -> Result<Self::Value, E> {
        Ok(serde_json::Value::Bool(value))
    }

    fn visit_u64<E: de::Error>(self, value: u64) -> Result<Self::Value, E> {
        let index = u32::try_from(value).map_err(|_| {
            path_error(
                self.path,
                format!("string table index {value} exceeds the 32-bit wire index range"),
            )
        })?;
        self.resolve_ref(index)
    }

    fn visit_i64<E: de::Error>(self, value: i64) -> Result<Self::Value, E> {
        let index = u32::try_from(value).map_err(|_| {
            path_error(
                self.path,
                format!("string table index {value} must be a non-negative 32-bit integer"),
            )
        })?;
        self.resolve_ref(index)
    }

    fn visit_str<E: de::Error>(self, value: &str) -> Result<Self::Value, E> {
        self.exact_number(value)
    }

    fn visit_string<E: de::Error>(self, value: String) -> Result<Self::Value, E> {
        self.exact_number(&value)
    }

    fn visit_borrowed_str<E: de::Error>(self, value: &'de str) -> Result<Self::Value, E> {
        self.exact_number(value)
    }

    fn visit_f64<E: de::Error>(self, value: f64) -> Result<Self::Value, E> {
        Err(path_error(
            self.path,
            format!(
                "compact plan wire numbers are exact decimal strings; got floating value {value}"
            ),
        ))
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
        let WireValueVisitor {
            strings,
            path,
            depth,
        } = self;
        let tag: u32 = seq
            .next_element()?
            .ok_or_else(|| path_error(path, "missing compact plan wire container tag"))?;
        if depth >= MAX_WIRE_VALUE_DEPTH {
            return Err(path_error(
                path,
                format!("nesting exceeds {MAX_WIRE_VALUE_DEPTH} levels"),
            ));
        }
        match tag {
            0 => {
                let mut items = Vec::new();
                loop {
                    let index = items.len();
                    path.borrow_mut().push(PathSegment::Index(index));
                    let item = seq.next_element_seed(WireValueSeed {
                        strings,
                        path,
                        depth: depth + 1,
                    });
                    path.borrow_mut().pop();
                    match item? {
                        Some(item) => items.push(item),
                        None => break,
                    }
                }
                Ok(serde_json::Value::Array(items))
            }
            1 => {
                let mut map = serde_json::Map::new();
                loop {
                    let Some(key_index) = seq.next_element::<u32>()? else {
                        break;
                    };
                    let key = strings.get(key_index as usize).map(String::as_str).ok_or_else(|| {
                        path_error(
                            path,
                            format!(
                                "object key string table index {key_index} is out of range ({} entries)",
                                strings.len()
                            ),
                        )
                    })?;
                    if map.contains_key(key) {
                        return Err(path_error(
                            path,
                            format!("duplicate object key {key:?}"),
                        ));
                    }
                    path.borrow_mut().push(PathSegment::Key(key));
                    let value = seq.next_element_seed(WireValueSeed {
                        strings,
                        path,
                        depth: depth + 1,
                    });
                    path.borrow_mut().pop();
                    let value = value?.ok_or_else(|| {
                        path_error(path, format!("object key {key:?} has no value"))
                    })?;
                    map.insert(key.to_owned(), value);
                }
                Ok(serde_json::Value::Object(map))
            }
            other => Err(path_error(
                path,
                format!(
                    "unknown compact plan wire container tag {other}; expected 0 (list) or 1 (object)"
                ),
            )),
        }
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        // serde_json with arbitrary_precision presents some numbers through
        // `deserialize_any` as a single-entry map keyed by its private token.
        let Some(key) = map.next_key::<String>()? else {
            return Err(path_error(
                self.path,
                "unexpected empty object in compact plan wire value",
            ));
        };
        if key != SERDE_JSON_NUMBER_TOKEN {
            return Err(path_error(
                self.path,
                format!("unexpected object in compact plan wire value (key {key:?})"),
            ));
        }
        let text: String = map.next_value()?;
        if map.next_key::<String>()?.is_some() {
            return Err(path_error(
                self.path,
                "malformed compact plan wire number token",
            ));
        }
        let index: u32 = text.parse().map_err(|_| {
            path_error(
                self.path,
                format!("compact plan wire index {text:?} is not a 32-bit unsigned integer"),
            )
        })?;
        self.resolve_ref(index)
    }
}

// ---- Envelope ----------------------------------------------------------------

struct RawEnvelope {
    schema: String,
    wire_version: u32,
    plan_version: u32,
    string_count: usize,
    root: serde_json::Value,
}

impl RawEnvelope {
    fn decode_graph(self) -> Result<PlanGraph, PlanError> {
        let graph = PlanGraph::from_value(self.root)?;
        if graph.plan_version != self.plan_version {
            return Err(PlanError::UnsupportedVersion {
                plan_id: "<graph>".into(),
                found: graph.plan_version,
                supported: self.plan_version,
            });
        }
        Ok(graph)
    }
}

fn missing_element<E: de::Error>(element: &str) -> E {
    fault_error(WireFault::InvalidWire(format!(
        "compact plan wire envelope is missing the {element} element"
    )))
}

struct RawEnvelopeVisitor;

impl<'de> Visitor<'de> for RawEnvelopeVisitor {
    type Value = RawEnvelope;

    fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        formatter.write_str(
            "a compact plan wire envelope [schema, wire_version, plan_version, strings, root]",
        )
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<RawEnvelope, A::Error> {
        let schema: String = seq
            .next_element()?
            .ok_or_else(|| missing_element::<A::Error>("schema"))?;
        let wire_version: u32 = seq
            .next_element()?
            .ok_or_else(|| missing_element::<A::Error>("wire_version"))?;
        if wire_version != PLAN_WIRE_VERSION {
            return Err(fault_error(WireFault::UnsupportedWireVersion {
                found: wire_version,
                supported: PLAN_WIRE_VERSION,
            }));
        }
        if schema != PLAN_WIRE_SCHEMA {
            return Err(fault_error(WireFault::InvalidWire(format!(
                "unsupported plan wire schema {schema:?} (expected {PLAN_WIRE_SCHEMA:?})"
            ))));
        }
        let plan_version: u32 = seq
            .next_element()?
            .ok_or_else(|| missing_element::<A::Error>("plan_version"))?;
        if plan_version != PLAN_VERSION {
            return Err(fault_error(WireFault::UnsupportedVersion {
                found: plan_version,
                supported: PLAN_VERSION,
            }));
        }
        let strings: Vec<String> = seq
            .next_element()?
            .ok_or_else(|| missing_element::<A::Error>("strings"))?;
        let path = RefCell::new(Vec::new());
        let root = seq
            .next_element_seed(WireValueSeed {
                strings: &strings,
                path: &path,
                depth: 0,
            })?
            .ok_or_else(|| missing_element::<A::Error>("root"))?;
        if seq.next_element::<serde::de::IgnoredAny>()?.is_some() {
            return Err(fault_error(WireFault::InvalidWire(
                "compact plan wire envelope has unexpected trailing elements".into(),
            )));
        }
        Ok(RawEnvelope {
            schema,
            wire_version,
            plan_version,
            string_count: strings.len(),
            root,
        })
    }
}

impl<'de> Deserialize<'de> for RawEnvelope {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_seq(RawEnvelopeVisitor)
    }
}

struct BuiltEnvelope {
    plan_version: u32,
    strings: Vec<String>,
    root: WireValue,
}

impl BuiltEnvelope {
    fn from_graph(graph: &PlanGraph) -> Result<Self, PlanError> {
        let value = serde_json::to_value(graph).map_err(|error| PlanError::InvalidWire {
            plan_id: None,
            detail: format!("plan graph is not serializable: {error}"),
        })?;
        let mut interner = Interner::new();
        let root = interner.encode(&value, 0)?;
        Ok(Self {
            plan_version: graph.plan_version,
            strings: interner.strings,
            root,
        })
    }

    fn encode_json(&self) -> Result<String, PlanError> {
        let envelope = (
            PLAN_WIRE_SCHEMA,
            PLAN_WIRE_VERSION,
            self.plan_version,
            self.strings.as_slice(),
            &self.root,
        );
        serde_json::to_string(&envelope).map_err(|error| PlanError::InvalidWire {
            plan_id: None,
            detail: format!("compact plan wire JSON encoding failed: {error}"),
        })
    }

    fn encode_json_bytes(&self) -> Result<Vec<u8>, PlanError> {
        let envelope = (
            PLAN_WIRE_SCHEMA,
            PLAN_WIRE_VERSION,
            self.plan_version,
            self.strings.as_slice(),
            &self.root,
        );
        serde_json::to_vec(&envelope).map_err(|error| PlanError::InvalidWire {
            plan_id: None,
            detail: format!("compact plan wire JSON encoding failed: {error}"),
        })
    }

    fn encode_binary(&self) -> Result<Vec<u8>, PlanError> {
        let envelope = (
            PLAN_WIRE_SCHEMA,
            PLAN_WIRE_VERSION,
            self.plan_version,
            self.strings.as_slice(),
            &self.root,
        );
        #[cfg(all(
            any(feature = "generator", feature = "runtime"),
            not(target_arch = "wasm32")
        ))]
        {
            let body = moxml::yeptris::cbor::to_vec(&envelope).map_err(|error| {
                PlanError::InvalidWire {
                    plan_id: None,
                    detail: format!("binary plan wire CBOR encoding failed: {error}"),
                }
            })?;
            let mut out = Vec::with_capacity(PLAN_BINARY_MAGIC.len() + body.len());
            out.extend_from_slice(&PLAN_BINARY_MAGIC);
            out.extend_from_slice(&body);
            Ok(out)
        }
        #[cfg(not(all(
            any(feature = "generator", feature = "runtime"),
            not(target_arch = "wasm32")
        )))]
        {
            let _ = envelope;
            Err(binary_unavailable())
        }
    }
}

#[cfg(not(all(
    any(feature = "generator", feature = "runtime"),
    not(target_arch = "wasm32")
)))]
fn binary_unavailable() -> PlanError {
    PlanError::InvalidWire {
        plan_id: None,
        detail: "binary plan wire support is not compiled into this build; enable the generator or runtime feature".into(),
    }
}

fn parse_compact_json(bytes: &[u8]) -> Result<RawEnvelope, PlanError> {
    serde_json::from_slice::<RawEnvelope>(bytes)
        .map_err(|error| decode_engine_error("invalid compact plan wire JSON", error))
}

fn parse_binary(bytes: &[u8]) -> Result<RawEnvelope, PlanError> {
    if bytes.is_empty() {
        return Err(PlanError::InvalidWire {
            plan_id: None,
            detail: "binary plan wire is empty".into(),
        });
    }
    if bytes.len() < PLAN_BINARY_MAGIC.len()
        || bytes[..PLAN_BINARY_MAGIC.len()] != PLAN_BINARY_MAGIC
    {
        return Err(PlanError::InvalidWire {
            plan_id: None,
            detail: format!(
                "binary plan wire magic mismatch: expected {:?}",
                String::from_utf8_lossy(&PLAN_BINARY_MAGIC)
            ),
        });
    }
    #[cfg(all(
        any(feature = "generator", feature = "runtime"),
        not(target_arch = "wasm32")
    ))]
    {
        let body = &bytes[PLAN_BINARY_MAGIC.len()..];
        if body.is_empty() {
            return Err(PlanError::InvalidWire {
                plan_id: None,
                detail: "binary plan wire has no CBOR payload after the magic prefix".into(),
            });
        }
        moxml::yeptris::cbor::from_slice::<RawEnvelope>(body)
            .map_err(|error| decode_engine_error("malformed binary plan wire CBOR", error))
    }
    #[cfg(not(all(
        any(feature = "generator", feature = "runtime"),
        not(target_arch = "wasm32")
    )))]
    {
        let _ = bytes;
        Err(binary_unavailable())
    }
}

fn leading_non_whitespace(bytes: &[u8]) -> Option<u8> {
    bytes
        .iter()
        .copied()
        .find(|byte| !byte.is_ascii_whitespace())
}

fn empty_wire_error() -> PlanError {
    PlanError::InvalidWire {
        plan_id: None,
        detail: "plan wire input is empty".into(),
    }
}

fn unrecognized_wire_error(first: u8) -> PlanError {
    PlanError::InvalidWire {
        plan_id: None,
        detail: format!(
            "unrecognized plan wire: expected a JSON object (existing wire), a JSON array (compact wire) or the binary plan wire magic {:?}, found leading byte 0x{first:02x}",
            String::from_utf8_lossy(&PLAN_BINARY_MAGIC)
        ),
    }
}

fn detect_format(bytes: &[u8]) -> Result<PlanWireFormat, PlanError> {
    if bytes.starts_with(&PLAN_BINARY_MAGIC) {
        return Ok(PlanWireFormat::Binary);
    }
    let first = leading_non_whitespace(bytes).ok_or_else(empty_wire_error)?;
    match first {
        b'[' => Ok(PlanWireFormat::CompactJson),
        b'{' => Ok(PlanWireFormat::Json),
        other => Err(unrecognized_wire_error(other)),
    }
}

fn existing_json_info(graph: &PlanGraph, wire_bytes: usize) -> PlanWireInfo {
    PlanWireInfo {
        format: PlanWireFormat::Json,
        schema: PLAN_GRAPH_WIRE_SCHEMA.to_owned(),
        wire_version: PLAN_VERSION,
        plan_version: graph.plan_version,
        wire_bytes,
        string_count: 0,
        plan_ids: graph.plans.keys().cloned().collect(),
    }
}

fn envelope_info(
    envelope: RawEnvelope,
    format: PlanWireFormat,
    wire_bytes: usize,
) -> Result<PlanWireInfo, PlanError> {
    let schema = envelope.schema.clone();
    let wire_version = envelope.wire_version;
    let plan_version = envelope.plan_version;
    let string_count = envelope.string_count;
    let graph = envelope.decode_graph()?;
    Ok(PlanWireInfo {
        format,
        schema,
        wire_version,
        plan_version,
        wire_bytes,
        string_count,
        plan_ids: graph.plans.keys().cloned().collect(),
    })
}

/// Inspect wire bytes (any format) and return their pinned schema/version
/// metadata, without requiring the caller to keep the decoded graph.
pub fn inspect_wire(bytes: &[u8]) -> Result<PlanWireInfo, PlanError> {
    if bytes.starts_with(&PLAN_BINARY_MAGIC) {
        let envelope = parse_binary(bytes)?;
        return envelope_info(envelope, PlanWireFormat::Binary, bytes.len());
    }
    let first = leading_non_whitespace(bytes).ok_or_else(empty_wire_error)?;
    match first {
        b'[' => {
            let envelope = parse_compact_json(bytes)?;
            envelope_info(envelope, PlanWireFormat::CompactJson, bytes.len())
        }
        b'{' => {
            let value: serde_json::Value =
                serde_json::from_slice(bytes).map_err(|error| PlanError::InvalidWire {
                    plan_id: None,
                    detail: format!("invalid JSON plan wire: {error}"),
                })?;
            let graph = PlanGraph::from_value(value)?;
            Ok(existing_json_info(&graph, bytes.len()))
        }
        other => Err(unrecognized_wire_error(other)),
    }
}

// ---- PlanGraph wire API ------------------------------------------------------

impl PlanGraph {
    /// Serialize the graph in the requested wire encoding.
    pub fn to_wire(&self, format: PlanWireFormat) -> Result<Vec<u8>, PlanError> {
        match format {
            PlanWireFormat::Json => self.to_json().map(String::into_bytes),
            PlanWireFormat::CompactJson => self.to_compact_json_bytes(),
            PlanWireFormat::Binary => self.to_binary(),
        }
    }

    /// Load a plan graph from any wire encoding: the existing JSON wire, the
    /// compact tagged JSON envelope, or the binary CBOR blob. The format is
    /// detected from the bytes, so a host binding can hand registration bytes
    /// straight through.
    pub fn from_wire(bytes: &[u8]) -> Result<Self, PlanError> {
        if bytes.starts_with(&PLAN_BINARY_MAGIC) {
            return Self::from_binary(bytes);
        }
        let first = leading_non_whitespace(bytes).ok_or_else(empty_wire_error)?;
        match first {
            b'[' => Self::from_compact_json_bytes(bytes),
            b'{' => {
                let value: serde_json::Value =
                    serde_json::from_slice(bytes).map_err(|error| PlanError::InvalidWire {
                        plan_id: None,
                        detail: format!("invalid JSON plan wire: {error}"),
                    })?;
                Self::from_value(value)
            }
            other => Err(unrecognized_wire_error(other)),
        }
    }

    /// Serialize to the versioned compact tagged JSON envelope.
    pub fn to_compact_json(&self) -> Result<String, PlanError> {
        BuiltEnvelope::from_graph(self)?.encode_json()
    }

    /// Byte form of [`PlanGraph::to_compact_json`].
    pub fn to_compact_json_bytes(&self) -> Result<Vec<u8>, PlanError> {
        BuiltEnvelope::from_graph(self)?.encode_json_bytes()
    }

    /// Parse the versioned compact tagged JSON envelope.
    pub fn from_compact_json(input: &str) -> Result<Self, PlanError> {
        Self::from_compact_json_bytes(input.as_bytes())
    }

    pub fn from_compact_json_bytes(bytes: &[u8]) -> Result<Self, PlanError> {
        parse_compact_json(bytes)?.decode_graph()
    }

    /// Serialize to the binary CBOR wire: [`PLAN_BINARY_MAGIC`] followed by
    /// the canonical CBOR envelope.
    pub fn to_binary(&self) -> Result<Vec<u8>, PlanError> {
        BuiltEnvelope::from_graph(self)?.encode_binary()
    }

    /// Parse the binary CBOR wire.
    pub fn from_binary(bytes: &[u8]) -> Result<Self, PlanError> {
        parse_binary(bytes)?.decode_graph()
    }
}

// ---- Tests -------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contracts::BuiltinType;
    use crate::plan::{KvRow, Plan, PlanFormat, ScalarType};

    fn sample_graph() -> PlanGraph {
        let rows = vec![
            KvRow::Scalar {
                wire: "name".into(),
                attribute: "name".into(),
                scalar_type: ScalarType::Builtin(BuiltinType::String),
                collection: false,
                absent_action: super::super::AbsentAction::Set,
                default: None,
                empty_collection_default: false,
                render_nil: super::super::RenderNil::Omit,
                render_empty: super::super::RenderNil::Omit,
                render_default: false,
                custom: None,
                value_map: None,
                when_attribute: None,
                unmatched: Default::default(),
            },
            KvRow::Model {
                wire: "child".into(),
                attribute: "child".into(),
                plan: "Node@default".into(),
                child_register: None,
                polymorphic_map: None,
                scalar_members: None,
                collection: false,
                absent_action: super::super::AbsentAction::Set,
                default: None,
                empty_collection_default: false,
                render_nil: super::super::RenderNil::Omit,
                render_empty: super::super::RenderNil::Omit,
                render_default: false,
                custom: None,
                value_map: None,
                when_attribute: None,
                unmatched: Default::default(),
            },
        ];
        let mut graph = PlanGraph::new();
        graph.insert(
            "Node@default",
            Plan::kv(PlanFormat::Json, "Node", Some("default".into()), rows, None),
        );
        graph
    }

    fn compact_with(
        graph: &PlanGraph,
        schema: &str,
        wire_version: u32,
        plan_version: u32,
    ) -> String {
        let built = BuiltEnvelope::from_graph(graph).unwrap();
        let envelope = (
            schema,
            wire_version,
            plan_version,
            built.strings.as_slice(),
            &built.root,
        );
        serde_json::to_string(&envelope).unwrap()
    }

    #[test]
    fn version_and_schema_mismatches_are_named() {
        let graph = sample_graph();
        let future_wire = compact_with(
            &graph,
            PLAN_WIRE_SCHEMA,
            PLAN_WIRE_VERSION + 1,
            PLAN_VERSION,
        );
        assert!(matches!(
            PlanGraph::from_compact_json(&future_wire),
            Err(PlanError::UnsupportedWireVersion { found, supported })
                if found == PLAN_WIRE_VERSION + 1 && supported == PLAN_WIRE_VERSION
        ));
        let other_schema = compact_with(&graph, "other.plan.wire", PLAN_WIRE_VERSION, PLAN_VERSION);
        assert!(matches!(
            PlanGraph::from_compact_json(&other_schema),
            Err(PlanError::InvalidWire { detail, .. })
                if detail.contains("unsupported plan wire schema")
        ));
        let future_plan = compact_with(
            &graph,
            PLAN_WIRE_SCHEMA,
            PLAN_WIRE_VERSION,
            PLAN_VERSION + 1,
        );
        assert!(matches!(
            PlanGraph::from_compact_json(&future_plan),
            Err(PlanError::UnsupportedVersion { found, .. }) if found == PLAN_VERSION + 1
        ));
        // The version is checked before the root value is decoded.
        assert!(matches!(
            PlanGraph::from_compact_json(r#"["lutaml.plan.wire",2,1,[],null]"#),
            Err(PlanError::UnsupportedWireVersion { found: 2, .. })
        ));
    }

    #[cfg(all(
        any(feature = "generator", feature = "runtime"),
        not(target_arch = "wasm32")
    ))]
    #[test]
    fn binary_envelope_versions_and_schema_are_pinned() {
        let graph = sample_graph();
        let built = BuiltEnvelope::from_graph(&graph).unwrap();
        let encode = |schema: &'static str, wire_version: u32, plan_version: u32| {
            let envelope = (
                schema,
                wire_version,
                plan_version,
                built.strings.as_slice(),
                &built.root,
            );
            let mut bytes = PLAN_BINARY_MAGIC.to_vec();
            bytes.extend(moxml::yeptris::cbor::to_vec(&envelope).unwrap());
            bytes
        };
        let future_wire = encode(PLAN_WIRE_SCHEMA, PLAN_WIRE_VERSION + 1, PLAN_VERSION);
        assert!(matches!(
            PlanGraph::from_binary(&future_wire),
            Err(PlanError::UnsupportedWireVersion { found, supported })
                if found == PLAN_WIRE_VERSION + 1 && supported == PLAN_WIRE_VERSION
        ));
        let other_schema = encode("other.plan.wire", PLAN_WIRE_VERSION, PLAN_VERSION);
        assert!(matches!(
            PlanGraph::from_binary(&other_schema),
            Err(PlanError::InvalidWire { detail, .. })
                if detail.contains("unsupported plan wire schema")
        ));
        let future_plan = encode(PLAN_WIRE_SCHEMA, PLAN_WIRE_VERSION, PLAN_VERSION + 1);
        assert!(matches!(
            PlanGraph::from_binary(&future_plan),
            Err(PlanError::UnsupportedVersion { found, .. }) if found == PLAN_VERSION + 1
        ));
    }

    #[test]
    fn compact_and_binary_round_trip_and_determinism() {
        let graph = sample_graph();
        let compact = graph.to_compact_json().unwrap();
        assert!(compact.starts_with(r#"["lutaml.plan.wire",1,1,["#));
        assert_eq!(compact, graph.to_compact_json().unwrap());
        assert_eq!(graph, PlanGraph::from_compact_json(&compact).unwrap());
        assert_eq!(graph, PlanGraph::from_wire(compact.as_bytes()).unwrap());
        #[cfg(all(
            any(feature = "generator", feature = "runtime"),
            not(target_arch = "wasm32")
        ))]
        {
            let binary = graph.to_binary().unwrap();
            assert!(binary.starts_with(&PLAN_BINARY_MAGIC));
            assert_eq!(binary, graph.to_binary().unwrap());
            assert_eq!(graph, PlanGraph::from_binary(&binary).unwrap());
            assert_eq!(graph, PlanGraph::from_wire(&binary).unwrap());
            assert!(binary.len() < compact.len());
            // Trailing bytes after a valid CBOR payload must be refused.
            let mut with_trailing = binary.clone();
            with_trailing.extend_from_slice(b"trailing");
            assert!(PlanGraph::from_binary(&with_trailing).is_err());
        }
    }

    #[test]
    fn malformed_binary_and_json_are_diagnosed() {
        assert!(matches!(
            PlanGraph::from_binary(b""),
            Err(PlanError::InvalidWire { detail, .. }) if detail.contains("empty")
        ));
        assert!(matches!(
            PlanGraph::from_binary(b"not-a-plan"),
            Err(PlanError::InvalidWire { detail, .. }) if detail.contains("magic mismatch")
        ));
        assert!(matches!(
            PlanGraph::from_binary(b"LTPLAN01"),
            Err(PlanError::InvalidWire { detail, .. }) if detail.contains("no CBOR payload")
        ));
        assert!(matches!(
            PlanGraph::from_binary(b"LTPLAN01\xff\xff"),
            Err(PlanError::InvalidWire { detail, .. })
                if detail.contains("malformed binary plan wire CBOR")
        ));
        assert!(matches!(
            PlanGraph::from_compact_json("["),
            Err(PlanError::InvalidWire { detail, .. })
                if detail.contains("invalid compact plan wire JSON")
        ));
        assert!(matches!(
            PlanGraph::from_compact_json(r#"["lutaml.plan.wire"]"#),
            Err(PlanError::InvalidWire { detail, .. })
                if detail.contains("missing the wire_version element")
        ));
        assert!(matches!(
            PlanGraph::from_wire(b"  "),
            Err(PlanError::InvalidWire { detail, .. }) if detail.contains("empty")
        ));
        assert!(matches!(
            PlanGraph::from_wire(b"xyz"),
            Err(PlanError::InvalidWire { detail, .. }) if detail.contains("unrecognized plan wire")
        ));
        // A compact envelope pointing outside the string table is refused with
        // the failing value path.
        let bad = r#"["lutaml.plan.wire",1,1,["plan_version","plans"],[1,0,"1",1,[1,2,"x"]]]"#;
        assert!(matches!(
            PlanGraph::from_compact_json(bad),
            Err(PlanError::InvalidWire { detail, .. })
                if detail.contains("root.plans") && detail.contains("string table index 2 is out of range")
        ));
        // Exact number tokens are validated with their path.
        let bad_number =
            r#"["lutaml.plan.wire",1,1,["plan_version","plans"],[1,0,"not-a-number",1,[1]]]"#;
        assert!(matches!(
            PlanGraph::from_compact_json(bad_number),
            Err(PlanError::InvalidWire { detail, .. })
                if detail.contains("root.plan_version") && detail.contains("invalid exact number token")
        ));
        // Duplicate decoded object keys are rejected.
        let duplicate = r#"["lutaml.plan.wire",1,1,["plan_version"],[1,0,"1",0,"2"]]"#;
        assert!(matches!(
            PlanGraph::from_compact_json(duplicate),
            Err(PlanError::InvalidWire { detail, .. }) if detail.contains("duplicate object key")
        ));
        // Trailing envelope elements are rejected.
        let graph = sample_graph();
        let built = BuiltEnvelope::from_graph(&graph).unwrap();
        let trailing = serde_json::to_string(&(
            PLAN_WIRE_SCHEMA,
            PLAN_WIRE_VERSION,
            PLAN_VERSION,
            built.strings.as_slice(),
            &built.root,
            0u32,
        ))
        .unwrap();
        assert!(matches!(
            PlanGraph::from_compact_json(&trailing),
            Err(PlanError::InvalidWire { detail, .. })
                if detail.contains("unexpected trailing elements")
        ));
    }
}
