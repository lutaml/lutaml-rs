//! Rust counterpart for the portable subset of Ruby `Lutaml::Store`.
//!
//! The `lutaml` gem merged `lutaml-store` in 0.12.23+. This module provides the
//! runtime-neutral portions of that surface:
//!
//! * [`protocol`] — revision stamps, conditional operations, tombstones,
//!   generation epochs, the NDJSON journal wire format, and canonical digests
//!   (`Lutaml::Store::Protocol`, `Protocol::Journal`, `Protocol::Revision`);
//! * [`integrity`] — checksums, integrity metadata and corruption repair
//!   (`Lutaml::Store::Integrity`);
//! * [`manifest`] — the enumeration document with key locations, digests and
//!   shard metadata (`Lutaml::Store::Manifest`);
//! * [`registry`] — model registrations, storage keys and key extraction
//!   (`Lutaml::Store::ModelRegistry`, `ModelRegistration`, `StorageKey`);
//! * [`predicate`] and [`query`] — lazy chainable queries over neutral record
//!   maps (`Lutaml::Store::Predicate`, `Lutaml::Store::Query`);
//! * [`adapter`], [`basic_store`], [`cache`] — the in-memory key-value
//!   adapter, the low-level store facade and the LRU cache
//!   (`Adapter::Memory`, `BasicStore`, `Cache`).
//!
//! Boundaries deliberately left to the Ruby host vocabulary are listed in
//! [`capabilities`] and documented in `docs/parity/store.adoc`: class-based
//! model materialization, the SQLite/HTTP/database/package transports, and the
//! format serializer registry. The portable subset never silently accepts one
//! of those shapes — [`StoreError::Unsupported`] names the boundary.

pub mod adapter;
pub mod basic_store;
pub mod cache;
pub mod integrity;
pub mod manifest;
pub mod predicate;
pub mod protocol;
pub mod query;
pub mod registry;

use std::fmt;

/// Stable names of the store surfaces implemented by this crate.
pub const SUPPORTED_CAPABILITIES: &[&str] = &[
    "store.protocol.digest",
    "store.protocol.journal",
    "store.protocol.revision",
    "store.protocol.store",
    "store.integrity",
    "store.manifest",
    "store.storage_key",
    "store.model_registry",
    "store.predicate",
    "store.query",
    "store.adapter.memory",
    "store.cache",
    "store.basic_store",
];

/// Named boundaries classified as Ruby-host-only or out of the portable
/// subset, with the reason recorded in `docs/parity/store.adoc`.
pub const REFUSED_SURFACES: &[(&str, &str)] = &[
    (
        "store.adapter.filesystem",
        "filesystem adapter uses host flock/locking and percent-encoded host paths",
    ),
    (
        "store.adapter.sqlite",
        "SQLite adapter binds the host sqlite3 driver",
    ),
    (
        "store.database_store",
        "DatabaseStore materializes Ruby Serializable classes and polymorphic constants",
    ),
    (
        "store.package_store",
        "PackageStore/package transport uses rubyzip and archive host IO",
    ),
    (
        "store.http_cache",
        "HttpCache is an HTTP client integration around the Ruby Net/HTTP stack",
    ),
    (
        "store.source.repository",
        "Source/Repository/Mirror read host HTTP, directory and zip transports",
    ),
    (
        "store.format_serializers",
        "format serializers dispatch over Ruby Marshal/YAML/XML model adapters",
    ),
    (
        "store.compression",
        "compression binds host zlib/gzip stream helpers",
    ),
];

/// A deterministic store failure. Messages follow the Ruby error messages so
/// callers can compare them directly.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StoreError {
    Conflict(String),
    ChecksumMismatch(String),
    Corruption(String),
    Configuration(String),
    InvalidKey(String),
    ModelNotRegistered(String),
    UnsupportedAlgorithm(String),
    Unsupported(String),
    Io(String),
}

impl StoreError {
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Conflict(_) => "conflict",
            Self::ChecksumMismatch(_) => "checksum_mismatch",
            Self::Corruption(_) => "corruption",
            Self::Configuration(_) => "configuration",
            Self::InvalidKey(_) => "invalid_key",
            Self::ModelNotRegistered(_) => "model_not_registered",
            Self::UnsupportedAlgorithm(_) => "unsupported_algorithm",
            Self::Unsupported(_) => "unsupported",
            Self::Io(_) => "io",
        }
    }
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Conflict(message)
            | Self::ChecksumMismatch(message)
            | Self::Corruption(message)
            | Self::Configuration(message)
            | Self::InvalidKey(message)
            | Self::ModelNotRegistered(message)
            | Self::UnsupportedAlgorithm(message)
            | Self::Unsupported(message)
            | Self::Io(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for StoreError {}

pub type StoreResult<T> = Result<T, StoreError>;

/// Whether a named store surface is implemented by this portable subset.
pub fn capability(name: &str) -> bool {
    SUPPORTED_CAPABILITIES.contains(&name)
}

/// The named refusal boundary for an unsupported store surface.
pub fn refusal(surface: &str) -> Option<&'static str> {
    REFUSED_SURFACES
        .iter()
        .find(|(name, _)| *name == surface)
        .map(|(_, reason)| *reason)
}

/// The registered capability refusal clause for an unsupported store surface.
///
/// Every entry in [`REFUSED_SURFACES`] has a matching [`RefusalClause`] in
/// `crate::capability`; the clause id is the surface name, so callers can
/// build structured `refused clause <id>: <detail>` details or look the entry
/// up with `capability::lookup(surface)`.
pub fn refusal_clause(surface: &str) -> Option<&'static crate::capability::RefusalClause> {
    refusal(surface)?;
    crate::capability::clause_by_id(surface)
}
