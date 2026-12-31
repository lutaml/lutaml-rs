//! Ruby `Lutaml::Store::Protocol` parity: canonical digests, the NDJSON
//! journal wire, revision stamps, conditional operations, tombstones and
//! generation epochs.

use super::{StoreError, StoreResult};
use crate::value::{ObjectMap, Value};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};

/// The protocol wire version.
pub const WIRE_VERSION: u64 = 1;

/// Deep-sort object keys so equal values serialize to the same bytes whatever
/// order they were built in (Ruby `Protocol.canonicalize`).
pub fn canonicalize(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut entries: Vec<(String, Value)> = map
                .iter()
                .map(|(key, item)| (key.to_string(), canonicalize(item)))
                .collect();
            entries.sort_by(|(a, _), (b, _)| a.cmp(b));
            Value::Object(ObjectMap::from_pairs(entries))
        }
        Value::Array(items) => Value::Array(items.iter().map(canonicalize).collect()),
        other => other.clone(),
    }
}

/// The canonical serialization whose digest is the value's stamp
/// (Ruby `Protocol.canonical_bytes`): the bytes of a String, compact sorted
/// JSON for Objects/Arrays, `to_s` for scalars, and the empty byte string for
/// nil.
pub fn canonical_bytes(value: &Value) -> Vec<u8> {
    match value {
        Value::Null => Vec::new(),
        Value::String(text) => text.as_bytes().to_vec(),
        Value::Object(_) | Value::Array(_) => canonicalize(value).to_json_string().into_bytes(),
        Value::Bool(flag) => flag.to_string().into_bytes(),
        Value::Number(number) => number.as_bytes().to_vec(),
    }
}

/// The canonical digest token (`sha256:<hex>`).
pub fn digest(value: &Value) -> String {
    let bytes = canonical_bytes(value);
    let mut hasher = Sha256::new();
    hasher.update(&bytes);
    use std::fmt::Write;
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        let _ = write!(hex, "{byte:02x}");
    }
    format!("sha256:{hex}")
}

/// One ordered journal record. The wire form is a JSON object whose keys are
/// declared in wire order: `seq`, `key`, `digest`, `op`, `generation`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct JournalEntry {
    pub seq: u64,
    #[serde(default)]
    pub key: Option<String>,
    #[serde(default)]
    pub digest: Option<String>,
    pub op: String,
    #[serde(default)]
    pub generation: Option<u64>,
}

impl JournalEntry {
    pub fn put(seq: u64, key: &str, digest: &str, generation: u64) -> Self {
        Self {
            seq,
            key: Some(key.to_string()),
            digest: Some(digest.to_string()),
            op: "put".into(),
            generation: Some(generation),
        }
    }

    pub fn delete(seq: u64, key: &str, generation: u64) -> Self {
        Self {
            seq,
            key: Some(key.to_string()),
            digest: None,
            op: "delete".into(),
            generation: Some(generation),
        }
    }

    pub fn generation_marker(seq: u64, generation: u64) -> Self {
        Self {
            seq,
            key: None,
            digest: None,
            op: "generation".into(),
            generation: Some(generation),
        }
    }

    pub fn is_put(&self) -> bool {
        self.op == "put"
    }

    pub fn is_delete(&self) -> bool {
        self.op == "delete"
    }

    pub fn is_generation_marker(&self) -> bool {
        self.op == "generation"
    }

    /// The wire Hash object in declared key order.
    pub fn to_value(&self) -> Value {
        let mut map = ObjectMap::new();
        map.insert("seq", Value::number(self.seq.to_string()));
        map.insert(
            "key",
            self.key.clone().map(Value::String).unwrap_or(Value::Null),
        );
        map.insert(
            "digest",
            self.digest
                .clone()
                .map(Value::String)
                .unwrap_or(Value::Null),
        );
        map.insert("op", Value::String(self.op.clone()));
        map.insert(
            "generation",
            self.generation
                .map(|generation| Value::number(generation.to_string()))
                .unwrap_or(Value::Null),
        );
        Value::Object(map)
    }

    /// Parse one NDJSON line.
    pub fn from_json(line: &str) -> StoreResult<Self> {
        let value = Value::parse_json(line)
            .map_err(|error| StoreError::Io(format!("invalid journal line: {error}")))?;
        Self::from_value(&value)
    }

    pub fn from_value(value: &Value) -> StoreResult<Self> {
        let object = value
            .as_object()
            .ok_or_else(|| StoreError::Io("journal entry must be an object".into()))?;
        let number = |key: &str| -> StoreResult<u64> {
            object
                .get(key)
                .ok_or_else(|| StoreError::Io(format!("journal entry missing {key}")))?
                .as_number()
                .and_then(|text| text.parse::<u64>().ok())
                .ok_or_else(|| StoreError::Io(format!("journal entry {key} must be an integer")))
        };
        let optional_u64 = |key: &str| -> StoreResult<Option<u64>> {
            match object.get(key) {
                None | Some(Value::Null) => Ok(None),
                Some(value) => value
                    .as_number()
                    .and_then(|text| text.parse::<u64>().ok())
                    .map(Some)
                    .ok_or_else(|| {
                        StoreError::Io(format!("journal entry {key} must be an integer"))
                    }),
            }
        };
        let optional_string = |key: &str| -> StoreResult<Option<String>> {
            match object.get(key) {
                None | Some(Value::Null) => Ok(None),
                Some(Value::String(text)) => Ok(Some(text.clone())),
                Some(_) => Err(StoreError::Io(format!(
                    "journal entry {key} must be a string"
                ))),
            }
        };
        let op = object
            .get("op")
            .and_then(Value::as_str)
            .ok_or_else(|| StoreError::Io("journal entry op must be a string".into()))?;
        if !matches!(op, "put" | "delete" | "generation") {
            return Err(StoreError::Io(format!("unknown journal operation {op:?}")));
        }
        Ok(Self {
            seq: number("seq")?,
            key: optional_string("key")?,
            digest: optional_string("digest")?,
            op: op.to_string(),
            generation: optional_u64("generation")?,
        })
    }
}

/// The ordered journal: one JSON line per record, `seq` strictly increasing
/// from 1. Backed by a file (NDJSON, appended one line at a time) when a path
/// is given and by memory otherwise.
#[derive(Clone, Debug, Default)]
pub struct Journal {
    path: Option<PathBuf>,
    entries: Vec<JournalEntry>,
}

impl Journal {
    pub fn new() -> Self {
        Self {
            path: None,
            entries: Vec::new(),
        }
    }

    pub fn with_path(path: impl Into<PathBuf>) -> Self {
        Self {
            path: Some(path.into()),
            entries: Vec::new(),
        }
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    fn read_entries(&self) -> StoreResult<Vec<JournalEntry>> {
        let Some(path) = &self.path else {
            return Ok(self.entries.clone());
        };
        if !path.exists() {
            return Ok(Vec::new());
        }
        let text = std::fs::read_to_string(path).map_err(|error| {
            StoreError::Io(format!("cannot read journal {}: {error}", path.display()))
        })?;
        let mut entries = Vec::new();
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            entries.push(JournalEntry::from_json(line)?);
        }
        Ok(entries)
    }

    /// Every record after `since` (exclusive), in seq order.
    pub fn entries(&self, since: u64) -> StoreResult<Vec<JournalEntry>> {
        Ok(self
            .read_entries()?
            .into_iter()
            .filter(|entry| entry.seq > since)
            .collect())
    }

    pub fn last_seq(&self) -> StoreResult<u64> {
        Ok(self
            .read_entries()?
            .last()
            .map(|entry| entry.seq)
            .unwrap_or(0))
    }

    pub fn size(&self) -> StoreResult<u64> {
        self.last_seq()
    }

    /// The journal's current generation: the last generation marker's
    /// generation, or the latest record's generation, or 1.
    pub fn generation(&self) -> StoreResult<u64> {
        generation_of(&self.read_entries()?)
    }

    fn write_entry(&mut self, entry: &JournalEntry) -> StoreResult<()> {
        match &self.path {
            Some(path) => {
                if let Some(parent) = path.parent() {
                    if !parent.as_os_str().is_empty() {
                        std::fs::create_dir_all(parent).map_err(|error| {
                            StoreError::Io(format!(
                                "cannot create journal directory {}: {error}",
                                parent.display()
                            ))
                        })?;
                    }
                }
                let mut file = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(path)
                    .map_err(|error| {
                        StoreError::Io(format!("cannot open journal {}: {error}", path.display()))
                    })?;
                writeln!(file, "{}", entry.to_value().to_json_string()).map_err(|error| {
                    StoreError::Io(format!("cannot write journal {}: {error}", path.display()))
                })?;
                Ok(())
            }
            None => {
                self.entries.push(entry.clone());
                Ok(())
            }
        }
    }

    /// Append one record; `seq` is assigned here. The generation defaults to
    /// the journal's current generation.
    pub fn append(
        &mut self,
        operation: &str,
        key: Option<String>,
        digest: Option<String>,
        generation: Option<u64>,
    ) -> StoreResult<JournalEntry> {
        let list = self.read_entries()?;
        let entry = JournalEntry {
            seq: list.last().map(|entry| entry.seq).unwrap_or(0) + 1,
            key,
            digest,
            op: operation.to_string(),
            generation: Some(generation.unwrap_or(generation_of(&list)?)),
        };
        self.write_entry(&entry)?;
        Ok(entry)
    }

    /// Append a generation marker and return it.
    pub fn bump_generation(&mut self, generation: Option<u64>) -> StoreResult<JournalEntry> {
        let list = self.read_entries()?;
        let next = generation.unwrap_or(generation_of(&list)? + 1);
        let entry = JournalEntry::generation_marker(
            list.last().map(|entry| entry.seq).unwrap_or(0) + 1,
            next,
        );
        self.write_entry(&entry)?;
        Ok(entry)
    }
}

fn generation_of(entries: &[JournalEntry]) -> StoreResult<u64> {
    if let Some(marker) = entries
        .iter()
        .rev()
        .find(|entry| entry.is_generation_marker())
    {
        return marker
            .generation
            .ok_or_else(|| StoreError::Io("generation marker has no generation".into()));
    }
    Ok(entries
        .iter()
        .rev()
        .find_map(|entry| entry.generation)
        .unwrap_or(1))
}

/// The stamp a put records: the value's canonical digest and the key's
/// revision number (1-based, incremented on every put or delete for that key).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Revision {
    pub digest: Option<String>,
    pub revision: u64,
}

impl Revision {
    pub fn new(digest: Option<String>, revision: u64) -> Self {
        Self { digest, revision }
    }
}

impl std::fmt::Display for Revision {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{}@{}",
            self.digest.as_deref().unwrap_or(""),
            self.revision
        )
    }
}

/// The key-value adapter contract the protocol store operates over.
pub trait StoreAdapter {
    fn get(&self, key: &str) -> Option<Value>;
    fn set(&mut self, key: &str, value: Value);
    fn delete(&mut self, key: &str) -> bool;
    fn exists(&self, key: &str) -> bool;
    fn keys(&self) -> Vec<String>;
}

/// The store protocol over a key-value adapter (`Protocol::Store`).
pub struct ProtocolStore<A: StoreAdapter> {
    adapter: A,
    journal: Journal,
    state: BTreeMap<String, Revision>,
    generation: u64,
}

impl<A: StoreAdapter> ProtocolStore<A> {
    pub fn new(adapter: A, journal: Journal) -> StoreResult<Self> {
        let mut store = Self {
            adapter,
            journal,
            state: BTreeMap::new(),
            generation: 1,
        };
        store.replay()?;
        Ok(store)
    }

    pub fn adapter(&self) -> &A {
        &self.adapter
    }

    pub fn journal(&self) -> &Journal {
        &self.journal
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn keys(&self) -> Vec<String> {
        self.adapter.keys()
    }

    pub fn exist(&self, key: &str) -> bool {
        self.adapter.exists(key)
    }

    /// Read a key's value. With `if_changed` (the digest the caller already
    /// holds), answers `None` when the stored digest equals it.
    pub fn get(&self, key: &str) -> Option<Value> {
        self.adapter.get(key)
    }

    pub fn get_if_changed(&self, key: &str, if_changed: &str) -> Option<Value> {
        if self.current_digest(key).as_deref() == Some(if_changed) {
            return None;
        }
        self.adapter.get(key)
    }

    /// Store a value; records its digest and the key's next revision; journals
    /// the put.
    pub fn put(&mut self, key: &str, value: Value) -> StoreResult<Revision> {
        let digest = digest(&value);
        self.adapter.set(key, value);
        self.journal.append(
            "put",
            Some(key.to_string()),
            Some(digest.clone()),
            Some(self.generation),
        )?;
        Ok(self.record(key, Some(digest)))
    }

    /// Store a value only while the stored digest is `digest` (`None` means
    /// the key must not exist). Refuses with [`StoreError::Conflict`]
    /// otherwise.
    pub fn put_if_unchanged(
        &mut self,
        key: &str,
        value: Value,
        digest: Option<&str>,
    ) -> StoreResult<Revision> {
        let stored = self.current_digest(key);
        if stored.as_deref() != digest {
            return Err(StoreError::Conflict(format!(
                "digest conflict for {:?}: expected {:?}, stored {:?}",
                key, digest, stored
            )));
        }
        self.put(key, value)
    }

    /// Delete a key; journals a tombstone (`op` delete) and advances the
    /// key's revision.
    pub fn delete(&mut self, key: &str) -> StoreResult<Revision> {
        self.adapter.delete(key);
        self.journal
            .append("delete", Some(key.to_string()), None, Some(self.generation))?;
        Ok(self.record(key, None))
    }

    /// The key's current revision stamp, or `None` when never written.
    pub fn revision(&self, key: &str) -> Option<&Revision> {
        self.state.get(key)
    }

    /// The key's current digest, or `None`.
    pub fn digest(&self, key: &str) -> Option<String> {
        self.current_digest(key)
    }

    /// Every journal record after `since` (exclusive), in seq order.
    pub fn journal_entries(&self, since: u64) -> StoreResult<Vec<JournalEntry>> {
        self.journal.entries(since)
    }

    /// A generation bump: the epoch moves to the next generation and the
    /// journal carries the marker.
    pub fn bump_generation(&mut self) -> StoreResult<JournalEntry> {
        self.generation += 1;
        self.journal.bump_generation(Some(self.generation))
    }

    fn replay(&mut self) -> StoreResult<()> {
        let mut revisions: BTreeMap<String, u64> = BTreeMap::new();
        for entry in self.journal.entries(0)? {
            if entry.is_generation_marker() {
                if let Some(generation) = entry.generation {
                    self.generation = generation;
                }
                continue;
            }
            let Some(key) = entry.key.clone() else {
                continue;
            };
            let count = revisions.entry(key.clone()).or_insert(0);
            *count += 1;
            let digest = if entry.is_put() {
                entry.digest.clone()
            } else {
                None
            };
            self.state.insert(key, Revision::new(digest, *count));
        }
        Ok(())
    }

    fn record(&mut self, key: &str, digest: Option<String>) -> Revision {
        let revision = self
            .state
            .get(key)
            .map(|revision| revision.revision)
            .unwrap_or(0)
            + 1;
        let revision = Revision::new(digest, revision);
        self.state.insert(key.to_string(), revision.clone());
        revision
    }

    fn current_digest(&self, key: &str) -> Option<String> {
        self.state
            .get(key)
            .and_then(|revision| revision.digest.clone())
    }
}
