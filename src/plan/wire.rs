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
//!   whenever the `moxml` dependency is compiled in (`generator` or `runtime`),
//!   which includes the default build.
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
//! Envelope schema (wire version 1):
//!
//! ```text
//! schema        "lutaml.plan.wire" (fixed schema identifier)
//! wire_version  1 (this envelope/value encoding)
//! plan_version  1 (PLAN_VERSION, the plan row vocabulary)
//! strings       [String, ...] deduplicated string table
//! root          compact tagged value tree of the JSON plan graph
//! ```
//!
//! Every decode validates the schema identifier, the wire version, the plan
//! version, the value tree (string table bounds, duplicate decoded object
//! keys, exact number tokens, nesting depth) and finally the graph itself
//! through [`PlanGraph::validate`]. Errors are reported as [`PlanError`] with
//! the failing value path in the detail for value-level failures and the plan
//! id for graph-level failures.

use super::{PlanError, PlanGraph, PLAN_VERSION};
use serde::de::{self, MapAccess, SeqAccess, Visitor};
use serde::ser::{SerializeSeq, Serializer};
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::fmt;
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
/// build.
pub const fn binary_available() -> bool {
    cfg!(any(feature = "generator", feature = "runtime"))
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
    /// JSON object the compact tagged JSON envelope).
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

impl<'de> Deserialize<'de> for WireValue {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct WireValueVisitor;

        impl<'de> Visitor<'de> for WireValueVisitor {
            type Value = WireValue;

            fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
                formatter.write_str("a compact plan wire value")
            }

            fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(WireValue::Null)
            }

            fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(WireValue::Null)
            }

            fn visit_bool<E: de::Error>(self, value: bool) -> Result<Self::Value, E> {
                Ok(WireValue::Bool(value))
            }

            fn visit_u64<E: de::Error>(self, value: u64) -> Result<Self::Value, E> {
                u32::try_from(value).map(WireValue::StringRef).map_err(|_| {
                    E::custom(format!(
                        "string table index {value} exceeds the 32-bit wire index range"
                    ))
                })
            }

            fn visit_i64<E: de::Error>(self, value: i64) -> Result<Self::Value, E> {
                let index = u32::try_from(value).map_err(|_| {
                    E::custom(format!(
                        "compact plan wire index {value} must be a non-negative 32-bit integer"
                    ))
                })?;
                Ok(WireValue::StringRef(index))
            }

            fn visit_str<E: de::Error>(self, value: &str) -> Result<Self::Value, E> {
                Ok(WireValue::Number(value.to_owned()))
            }

            fn visit_string<E: de::Error>(self, value: String) -> Result<Self::Value, E> {
                Ok(WireValue::Number(value))
            }

            fn visit_borrowed_str<E: de::Error>(self, value: &'de str) -> Result<Self::Value, E> {
                Ok(WireValue::Number(value.to_owned()))
            }

            fn visit_f64<E: de::Error>(self, value: f64) -> Result<Self::Value, E> {
                Err(E::custom(format!(
                    "compact plan wire numbers are exact decimal strings; got floating value {value}"
                )))
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                let tag: u32 = seq
                    .next_element()?
                    .ok_or_else(|| de::Error::invalid_length(0, &self))?;
                match tag {
                    0 => {
                        let mut items = Vec::new();
                        while let Some(item) = seq.next_element()? {
                            items.push(item);
                        }
                        Ok(WireValue::List(items))
                    }
                    1 => {
                        let mut entries = Vec::new();
                        while let Some(key) = seq.next_element::<u32>()? {
                            let value = seq.next_element::<WireValue>()?.ok_or_else(|| {
                                de::Error::custom(
                                    "compact plan wire object has a key without a value",
                                )
                            })?;
                            entries.push((key, value));
                        }
                        Ok(WireValue::Object(entries))
                    }
                    other => Err(de::Error::custom(format!(
                        "unknown compact plan wire container tag {other}; expected 0 (list) or 1 (object)"
                    ))),
                }
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                // serde_json with arbitrary_precision presents some numbers
                // through `deserialize_any` as a single-entry map keyed by its
                // private number token.
                let Some(key) = map.next_key::<String>()? else {
                    return Err(de::Error::custom(
                        "unexpected empty object in compact plan wire value",
                    ));
                };
                if key != SERDE_JSON_NUMBER_TOKEN {
                    return Err(de::Error::custom(format!(
                        "unexpected object in compact plan wire value (key {key:?})"
                    )));
                }
                let text: String = map.next_value()?;
                if map.next_key::<String>()?.is_some() {
                    return Err(de::Error::custom(
                        "malformed compact plan wire number token",
                    ));
                }
                let index: u32 = text.parse().map_err(|_| {
                    de::Error::custom(format!(
                        "compact plan wire index {text:?} is not a 32-bit unsigned integer"
                    ))
                })?;
                Ok(WireValue::StringRef(index))
            }
        }

        deserializer.deserialize_any(WireValueVisitor)
    }
}

#[derive(Default)]
struct Interner {
    strings: Vec<String>,
    indices: HashMap<String, u32>,
}

impl Interner {
    fn intern(&mut self, text: &str) -> u32 {
        if let Some(index) = self.indices.get(text) {
            return *index;
        }
        let index = self.strings.len() as u32;
        self.strings.push(text.to_owned());
        self.indices.insert(text.to_owned(), index);
        index
    }

    fn encode(
        &mut self,
        value: &serde_json::Value,
        path: &mut Vec<String>,
        depth: usize,
    ) -> Result<WireValue, PlanError> {
        match value {
            serde_json::Value::Null => Ok(WireValue::Null),
            serde_json::Value::Bool(flag) => Ok(WireValue::Bool(*flag)),
            serde_json::Value::Number(number) => Ok(WireValue::Number(number.to_string())),
            serde_json::Value::String(text) => Ok(WireValue::StringRef(self.intern(text))),
            serde_json::Value::Array(items) => {
                if depth >= MAX_WIRE_VALUE_DEPTH {
                    return Err(wire_error(
                        path,
                        format!("nesting exceeds {MAX_WIRE_VALUE_DEPTH} levels"),
                    ));
                }
                let mut encoded = Vec::with_capacity(items.len());
                for (index, item) in items.iter().enumerate() {
                    path.push(format!("[{index}]"));
                    encoded.push(self.encode(item, path, depth + 1)?);
                    path.pop();
                }
                Ok(WireValue::List(encoded))
            }
            serde_json::Value::Object(map) => {
                if depth >= MAX_WIRE_VALUE_DEPTH {
                    return Err(wire_error(
                        path,
                        format!("nesting exceeds {MAX_WIRE_VALUE_DEPTH} levels"),
                    ));
                }
                let mut entries = Vec::with_capacity(map.len());
                for (key, item) in map {
                    path.push(format!(".{key}"));
                    let encoded = self.encode(item, path, depth + 1)?;
                    path.pop();
                    entries.push((self.intern(key), encoded));
                }
                Ok(WireValue::Object(entries))
            }
        }
    }
}

fn wire_error(path: &[String], detail: impl Into<String>) -> PlanError {
    let location = if path.is_empty() {
        "root".to_owned()
    } else {
        format!("root{}", path.concat())
    };
    PlanError::InvalidWire {
        plan_id: None,
        detail: format!("at {location}: {}", detail.into()),
    }
}

fn string_ref<'a>(
    strings: &'a [String],
    index: u32,
    path: &[String],
    role: &str,
) -> Result<&'a str, PlanError> {
    strings
        .get(index as usize)
        .map(String::as_str)
        .ok_or_else(|| {
            wire_error(
                path,
                format!(
                    "{role} string table index {index} is out of range ({} entries)",
                    strings.len()
                ),
            )
        })
}

fn decode_value(
    wire: &WireValue,
    strings: &[String],
    path: &mut Vec<String>,
    depth: usize,
) -> Result<serde_json::Value, PlanError> {
    if depth > MAX_WIRE_VALUE_DEPTH {
        return Err(wire_error(
            path,
            format!("nesting exceeds {MAX_WIRE_VALUE_DEPTH} levels"),
        ));
    }
    match wire {
        WireValue::Null => Ok(serde_json::Value::Null),
        WireValue::Bool(flag) => Ok(serde_json::Value::Bool(*flag)),
        WireValue::StringRef(index) => {
            let text = string_ref(strings, *index, path, "value")?;
            Ok(serde_json::Value::String(text.to_owned()))
        }
        WireValue::Number(text) => {
            let number: serde_json::Number = serde_json::from_str(text).map_err(|error| {
                wire_error(
                    path,
                    format!("invalid exact number token {text:?}: {error}"),
                )
            })?;
            Ok(serde_json::Value::Number(number))
        }
        WireValue::List(items) => {
            let mut decoded = Vec::with_capacity(items.len());
            for (index, item) in items.iter().enumerate() {
                path.push(format!("[{index}]"));
                decoded.push(decode_value(item, strings, path, depth + 1)?);
                path.pop();
            }
            Ok(serde_json::Value::Array(decoded))
        }
        WireValue::Object(entries) => {
            let mut map = serde_json::Map::new();
            for (key_index, value) in entries {
                let key = string_ref(strings, *key_index, path, "object key")?.to_owned();
                if map.contains_key(&key) {
                    return Err(wire_error(
                        path,
                        format!("duplicate object key {key:?} (string table index {key_index})"),
                    ));
                }
                path.push(format!(".{key}"));
                let decoded = decode_value(value, strings, path, depth + 1)?;
                path.pop();
                map.insert(key, decoded);
            }
            Ok(serde_json::Value::Object(map))
        }
    }
}

// ---- Envelope ----------------------------------------------------------------

#[derive(Serialize)]
struct EnvelopeOut<'a> {
    schema: &'static str,
    wire_version: u32,
    plan_version: u32,
    strings: &'a [String],
    root: &'a WireValue,
}

#[derive(Deserialize)]
struct EnvelopeIn {
    #[serde(default)]
    schema: Option<String>,
    #[serde(default)]
    wire_version: Option<u32>,
    #[serde(default)]
    plan_version: Option<u32>,
    #[serde(default)]
    strings: Vec<String>,
    #[serde(default)]
    root: Option<WireValue>,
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
        let mut interner = Interner::default();
        let mut path = Vec::new();
        let root = interner.encode(&value, &mut path, 0)?;
        Ok(Self {
            plan_version: graph.plan_version,
            strings: interner.strings,
            root,
        })
    }

    fn as_out(&self) -> EnvelopeOut<'_> {
        EnvelopeOut {
            schema: PLAN_WIRE_SCHEMA,
            wire_version: PLAN_WIRE_VERSION,
            plan_version: self.plan_version,
            strings: &self.strings,
            root: &self.root,
        }
    }
}

impl EnvelopeIn {
    fn finish(self) -> Result<ValidatedEnvelope, PlanError> {
        let wire_version = self.wire_version.ok_or_else(|| PlanError::InvalidWire {
            plan_id: None,
            detail: "compact plan wire envelope is missing wire_version".into(),
        })?;
        if wire_version != PLAN_WIRE_VERSION {
            return Err(PlanError::UnsupportedWireVersion {
                found: wire_version,
                supported: PLAN_WIRE_VERSION,
            });
        }
        let schema = self.schema.ok_or_else(|| PlanError::InvalidWire {
            plan_id: None,
            detail: "compact plan wire envelope is missing the schema identifier".into(),
        })?;
        if schema != PLAN_WIRE_SCHEMA {
            return Err(PlanError::InvalidWire {
                plan_id: None,
                detail: format!(
                    "unsupported plan wire schema {schema:?} (expected {PLAN_WIRE_SCHEMA:?})"
                ),
            });
        }
        let plan_version = self.plan_version.ok_or_else(|| PlanError::InvalidWire {
            plan_id: None,
            detail: "compact plan wire envelope is missing plan_version".into(),
        })?;
        if plan_version != PLAN_VERSION {
            return Err(PlanError::UnsupportedVersion {
                plan_id: "<graph>".into(),
                found: plan_version,
                supported: PLAN_VERSION,
            });
        }
        let root = self.root.ok_or_else(|| PlanError::InvalidWire {
            plan_id: None,
            detail: "compact plan wire envelope is missing the root value".into(),
        })?;
        Ok(ValidatedEnvelope {
            schema,
            wire_version,
            plan_version,
            strings: self.strings,
            root,
        })
    }
}

struct ValidatedEnvelope {
    schema: String,
    wire_version: u32,
    plan_version: u32,
    strings: Vec<String>,
    root: WireValue,
}

impl ValidatedEnvelope {
    fn decode_graph(&self) -> Result<PlanGraph, PlanError> {
        let mut path = Vec::new();
        let value = decode_value(&self.root, &self.strings, &mut path, 0)?;
        let graph = PlanGraph::from_value(value)?;
        if graph.plan_version != self.plan_version {
            return Err(PlanError::UnsupportedVersion {
                plan_id: "<graph>".into(),
                found: graph.plan_version,
                supported: self.plan_version,
            });
        }
        Ok(graph)
    }

    fn info(&self, format: PlanWireFormat, wire_bytes: usize, plan_ids: Vec<String>) -> PlanWireInfo {
        PlanWireInfo {
            format,
            schema: self.schema.clone(),
            wire_version: self.wire_version,
            plan_version: self.plan_version,
            wire_bytes,
            string_count: self.strings.len(),
            plan_ids,
        }
    }
}

fn parse_compact_json(bytes: &[u8]) -> Result<ValidatedEnvelope, PlanError> {
    let envelope: EnvelopeIn =
        serde_json::from_slice(bytes).map_err(|error| PlanError::InvalidWire {
            plan_id: None,
            detail: format!("invalid compact plan wire JSON: {error}"),
        })?;
    envelope.finish()
}

fn parse_compact_value(value: serde_json::Value) -> Result<ValidatedEnvelope, PlanError> {
    let envelope: EnvelopeIn =
        serde_json::from_value(value).map_err(|error| PlanError::InvalidWire {
            plan_id: None,
            detail: format!("invalid compact plan wire envelope: {error}"),
        })?;
    envelope.finish()
}

#[cfg(any(feature = "generator", feature = "runtime"))]
fn encode_binary_body(envelope: EnvelopeOut<'_>) -> Result<Vec<u8>, PlanError> {
    let body = moxml::yeptris::cbor::to_vec(&envelope).map_err(|error| PlanError::InvalidWire {
        plan_id: None,
        detail: format!("binary plan wire CBOR encoding failed: {error}"),
    })?;
    let mut out = Vec::with_capacity(PLAN_BINARY_MAGIC.len() + body.len());
    out.extend_from_slice(&PLAN_BINARY_MAGIC);
    out.extend_from_slice(&body);
    Ok(out)
}

#[cfg(not(any(feature = "generator", feature = "runtime")))]
fn encode_binary_body(_envelope: EnvelopeOut<'_>) -> Result<Vec<u8>, PlanError> {
    Err(binary_unavailable())
}

#[cfg(not(any(feature = "generator", feature = "runtime")))]
fn binary_unavailable() -> PlanError {
    PlanError::InvalidWire {
        plan_id: None,
        detail: "binary plan wire support is not compiled into this build; enable the generator or runtime feature".into(),
    }
}

fn parse_binary(bytes: &[u8]) -> Result<ValidatedEnvelope, PlanError> {
    if bytes.is_empty() {
        return Err(PlanError::InvalidWire {
            plan_id: None,
            detail: "binary plan wire is empty".into(),
        });
    }
    if bytes.len() < PLAN_BINARY_MAGIC.len() || bytes[..PLAN_BINARY_MAGIC.len()] != PLAN_BINARY_MAGIC
    {
        return Err(PlanError::InvalidWire {
            plan_id: None,
            detail: format!(
                "binary plan wire magic mismatch: expected {:?}",
                String::from_utf8_lossy(&PLAN_BINARY_MAGIC)
            ),
        });
    }
    #[cfg(any(feature = "generator", feature = "runtime"))]
    {
        let body = &bytes[PLAN_BINARY_MAGIC.len()..];
        if body.is_empty() {
            return Err(PlanError::InvalidWire {
                plan_id: None,
                detail: "binary plan wire has no CBOR payload after the magic prefix".into(),
            });
        }
        let envelope: EnvelopeIn =
            moxml::yeptris::cbor::from_slice(body).map_err(|error| PlanError::InvalidWire {
                plan_id: None,
                detail: format!("malformed binary plan wire CBOR: {error}"),
            })?;
        envelope.finish()
    }
    #[cfg(not(any(feature = "generator", feature = "runtime")))]
    {
        Err(binary_unavailable())
    }
}

fn looks_like_compact_envelope(value: &serde_json::Value) -> bool {
    value.as_object().is_some_and(|map| {
        map.contains_key("schema") || (map.contains_key("wire_version") && map.contains_key("root"))
    })
}

fn detect_format(bytes: &[u8]) -> Result<PlanWireFormat, PlanError> {
    if bytes.starts_with(&PLAN_BINARY_MAGIC) {
        return Ok(PlanWireFormat::Binary);
    }
    let Some(first) = bytes.iter().find(|byte| !byte.is_ascii_whitespace()) else {
        return Err(PlanError::InvalidWire {
            plan_id: None,
            detail: "plan wire input is empty".into(),
        });
    };
    if *first == b'{' {
        let value: serde_json::Value =
            serde_json::from_slice(bytes).map_err(|error| PlanError::InvalidWire {
                plan_id: None,
                detail: format!("invalid JSON plan wire: {error}"),
            })?;
        if looks_like_compact_envelope(&value) {
            return Ok(PlanWireFormat::CompactJson);
        }
        return Ok(PlanWireFormat::Json);
    }
    Err(PlanError::InvalidWire {
        plan_id: None,
        detail: format!(
            "unrecognized plan wire: expected a JSON object or the binary plan wire magic {:?}, found leading byte 0x{first:02x}",
            String::from_utf8_lossy(&PLAN_BINARY_MAGIC)
        ),
    })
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

/// Inspect wire bytes (any format) and return their pinned schema/version
/// metadata, without requiring the caller to keep the decoded graph.
pub fn inspect_wire(bytes: &[u8]) -> Result<PlanWireInfo, PlanError> {
    if bytes.starts_with(&PLAN_BINARY_MAGIC) {
        let envelope = parse_binary(bytes)?;
        let graph = envelope.decode_graph()?;
        let plan_ids = graph.plans.keys().cloned().collect();
        return Ok(ValidatedEnvelope::info(
            &envelope,
            PlanWireFormat::Binary,
            bytes.len(),
            plan_ids,
        ));
    }
    let Some(first) = bytes.iter().find(|byte| !byte.is_ascii_whitespace()) else {
        return Err(PlanError::InvalidWire {
            plan_id: None,
            detail: "plan wire input is empty".into(),
        });
    };
    if *first == b'{' {
        let value: serde_json::Value =
            serde_json::from_slice(bytes).map_err(|error| PlanError::InvalidWire {
                plan_id: None,
                detail: format!("invalid JSON plan wire: {error}"),
            })?;
        if looks_like_compact_envelope(&value) {
            let envelope = parse_compact_value(value)?;
            let graph = envelope.decode_graph()?;
            let plan_ids = graph.plans.keys().cloned().collect();
            return Ok(ValidatedEnvelope::info(
                &envelope,
                PlanWireFormat::CompactJson,
                bytes.len(),
                plan_ids,
            ));
        }
        let graph = PlanGraph::from_value(value)?;
        return Ok(existing_json_info(&graph, bytes.len()));
    }
    Err(PlanError::InvalidWire {
        plan_id: None,
        detail: format!(
            "unrecognized plan wire: expected a JSON object or the binary plan wire magic {:?}, found leading byte 0x{first:02x}",
            String::from_utf8_lossy(&PLAN_BINARY_MAGIC)
        ),
    })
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
        let Some(first) = bytes.iter().find(|byte| !byte.is_ascii_whitespace()) else {
            return Err(PlanError::InvalidWire {
                plan_id: None,
                detail: "plan wire input is empty".into(),
            });
        };
        if *first != b'{' {
            return Err(PlanError::InvalidWire {
                plan_id: None,
                detail: format!(
                    "unrecognized plan wire: expected a JSON object or the binary plan wire magic {:?}, found leading byte 0x{first:02x}",
                    String::from_utf8_lossy(&PLAN_BINARY_MAGIC)
                ),
            });
        }
        let value: serde_json::Value =
            serde_json::from_slice(bytes).map_err(|error| PlanError::InvalidWire {
                plan_id: None,
                detail: format!("invalid JSON plan wire: {error}"),
            })?;
        if looks_like_compact_envelope(&value) {
            return parse_compact_value(value)?.decode_graph();
        }
        Self::from_value(value)
    }

    /// Serialize to the versioned compact tagged JSON envelope.
    pub fn to_compact_json(&self) -> Result<String, PlanError> {
        let built = BuiltEnvelope::from_graph(self)?;
        serde_json::to_string(&built.as_out()).map_err(|error| PlanError::InvalidWire {
            plan_id: None,
            detail: format!("compact plan wire JSON encoding failed: {error}"),
        })
    }

    /// Byte form of [`PlanGraph::to_compact_json`].
    pub fn to_compact_json_bytes(&self) -> Result<Vec<u8>, PlanError> {
        let built = BuiltEnvelope::from_graph(self)?;
        serde_json::to_vec(&built.as_out()).map_err(|error| PlanError::InvalidWire {
            plan_id: None,
            detail: format!("compact plan wire JSON encoding failed: {error}"),
        })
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
        let built = BuiltEnvelope::from_graph(self)?;
        encode_binary_body(built.as_out())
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
    use crate::plan::{KvRow, Plan, PlanFormat, ScalarType};
    use crate::contracts::BuiltinType;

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

    #[test]
    fn compact_and_binary_round_trip_and_determinism() {
        let graph = sample_graph();
        let compact = graph.to_compact_json().unwrap();
        assert_eq!(graph, PlanGraph::from_compact_json(&compact).unwrap());
        assert_eq!(compact, graph.to_compact_json().unwrap());
        #[cfg(any(feature = "generator", feature = "runtime"))]
        {
            let binary = graph.to_binary().unwrap();
            assert_eq!(graph, PlanGraph::from_binary(&binary).unwrap());
            assert_eq!(binary, graph.to_binary().unwrap());
            assert!(binary.starts_with(&PLAN_BINARY_MAGIC));
            assert!(binary.len() < compact.len());
            assert_eq!(graph, PlanGraph::from_wire(&binary).unwrap());
            // Trailing bytes after a valid CBOR payload must be refused.
            let mut with_trailing = binary.clone();
            with_trailing.extend_from_slice(b"trailing");
            assert!(PlanGraph::from_binary(&with_trailing).is_err());
        }
        assert_eq!(graph, PlanGraph::from_wire(compact.as_bytes()).unwrap());
    }

    #[test]
    fn version_and_schema_mismatches_are_named() {
        let graph = sample_graph();
        let built = BuiltEnvelope::from_graph(&graph).unwrap();
        let mut envelope = EnvelopeIn {
            schema: Some(PLAN_WIRE_SCHEMA.to_owned()),
            wire_version: Some(PLAN_WIRE_VERSION),
            plan_version: Some(PLAN_VERSION),
            strings: built.strings.clone(),
            root: Some(built.root.clone()),
        };
        envelope.wire_version = Some(PLAN_WIRE_VERSION + 1);
        assert!(matches!(
            envelope.finish(),
            Err(PlanError::UnsupportedWireVersion { found, supported })
                if found == PLAN_WIRE_VERSION + 1 && supported == PLAN_WIRE_VERSION
        ));
        let mut envelope = EnvelopeIn {
            schema: Some("other.schema".into()),
            wire_version: Some(PLAN_WIRE_VERSION),
            plan_version: Some(PLAN_VERSION),
            strings: built.strings.clone(),
            root: Some(built.root.clone()),
        };
        assert!(matches!(
            envelope.finish(),
            Err(PlanError::InvalidWire { detail, .. }) if detail.contains("unsupported plan wire schema")
        ));
        envelope = EnvelopeIn {
            schema: Some(PLAN_WIRE_SCHEMA.to_owned()),
            wire_version: Some(PLAN_WIRE_VERSION),
            plan_version: Some(PLAN_VERSION + 1),
            strings: built.strings.clone(),
            root: Some(built.root),
        };
        assert!(matches!(
            envelope.finish(),
            Err(PlanError::UnsupportedVersion { found, .. }) if found == PLAN_VERSION + 1
        ));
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
            Err(PlanError::InvalidWire { detail, .. }) if detail.contains("malformed binary plan wire CBOR")
        ));
        assert!(matches!(
            PlanGraph::from_compact_json("{"),
            Err(PlanError::InvalidWire { detail, .. }) if detail.contains("invalid compact plan wire JSON")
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
        let bad = r#"{"schema":"lutaml.plan.wire","wire_version":1,"plan_version":1,"strings":["plan_version","plans"],"root":[1,0,"1",1,[1,2,"x"]]}"#;
        assert!(matches!(
            PlanGraph::from_compact_json(bad),
            Err(PlanError::InvalidWire { detail, .. })
                if detail.contains("string table index 2 is out of range")
    ));
        // Unsupported schema/version envelopes are refused before the tree is
        // decoded.
        let future = r#"{"schema":"lutaml.plan.wire","wire_version":2,"plan_version":1,"strings":[],"root":null}"#;
        assert!(matches!(
            PlanGraph::from_compact_json(future),
            Err(PlanError::UnsupportedWireVersion { found: 2, .. })
        ));
    }
}
