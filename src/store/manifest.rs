//! Ruby `Lutaml::Store::Manifest` parity: the enumeration document of a data
//! repository with key locations, sha256 digests and opaque shard metadata.

use super::{StoreError, StoreResult};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

/// The current manifest version.
pub const VERSION: u64 = 1;

/// One enumeration entry (`Manifest::Entry`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestEntry {
    pub key: String,
    pub location: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub digest: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shard: Option<i64>,
    #[serde(default)]
    pub metadata: BTreeMap<String, serde_json::Value>,
}

impl ManifestEntry {
    pub fn new(key: impl Into<String>, location: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            location: location.into(),
            digest: None,
            shard: None,
            metadata: BTreeMap::new(),
        }
    }

    /// `sha256:<hex>` over the entry body.
    pub fn digest_for(body: &[u8]) -> String {
        let mut hasher = Sha256::new();
        hasher.update(body);
        use std::fmt::Write;
        let digest = hasher.finalize();
        let mut hex = String::with_capacity(digest.len() * 2);
        for byte in digest {
            let _ = write!(hex, "{byte:02x}");
        }
        format!("sha256:{hex}")
    }

    /// Whether `body` matches the declared digest (a missing digest matches
    /// everything).
    pub fn matches(&self, body: &[u8]) -> bool {
        match &self.digest {
            None => true,
            Some(digest) => digest == &Self::digest_for(body),
        }
    }
}

/// The enumeration document (`Manifest`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    #[serde(default = "default_version")]
    pub version: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generated: Option<String>,
    #[serde(default)]
    pub count: u64,
    #[serde(default)]
    pub shards: u64,
    #[serde(default)]
    pub entries: Vec<ManifestEntry>,
}

fn default_version() -> u64 {
    VERSION
}

/// Supported manifest encodings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ManifestFormat {
    Json,
    Yaml,
}

impl Manifest {
    pub fn new() -> Self {
        Self {
            version: VERSION,
            generated: None,
            count: 0,
            shards: 0,
            entries: Vec::new(),
        }
    }

    /// Parse a manifest from JSON or YAML text with duplicate-key refusal
    /// through the shared neutral parser.
    pub fn parse(text: &str, format: ManifestFormat) -> StoreResult<Self> {
        let bytes = text.as_bytes();
        match format {
            ManifestFormat::Json => {
                let value = crate::value::Value::parse_json(text).map_err(|error| {
                    StoreError::Configuration(format!("invalid manifest JSON: {error}"))
                })?;
                Self::from_neutral(&value)
            }
            ManifestFormat::Yaml => {
                let value: serde_json::Value = serde_yaml::from_slice(bytes).map_err(|error| {
                    StoreError::Configuration(format!("invalid manifest YAML: {error}"))
                })?;
                Self::from_serde_value(&value)
            }
        }
    }

    pub fn from_json(text: &str) -> StoreResult<Self> {
        Self::parse(text, ManifestFormat::Json)
    }

    pub fn from_yaml(text: &str) -> StoreResult<Self> {
        Self::parse(text, ManifestFormat::Yaml)
    }

    fn from_neutral(value: &crate::value::Value) -> StoreResult<Self> {
        let json = value.to_serde_json();
        Self::from_serde_value(&json)
    }

    fn from_serde_value(value: &serde_json::Value) -> StoreResult<Self> {
        let mut manifest: Manifest = serde_json::from_value(value.clone())
            .map_err(|error| StoreError::Configuration(format!("invalid manifest: {error}")))?;
        if manifest.version != VERSION {
            return Err(StoreError::Configuration(format!(
                "unsupported manifest version {}",
                manifest.version
            )));
        }
        if manifest.count == 0 && !manifest.entries.is_empty() {
            manifest.count = manifest.entries.len() as u64;
        }
        Ok(manifest)
    }

    /// Build a manifest from entries (`Manifest.build`).
    pub fn build(entries: Vec<ManifestEntry>, generated: Option<String>, shards: u64) -> Self {
        Self {
            version: VERSION,
            generated: generated.or_else(now_iso8601),
            count: entries.len() as u64,
            shards,
            entries,
        }
    }

    pub fn to_json(&self) -> StoreResult<String> {
        serde_json::to_string(self).map_err(|error| {
            StoreError::Configuration(format!("cannot serialize manifest: {error}"))
        })
    }

    pub fn to_yaml(&self) -> StoreResult<String> {
        serde_yaml::to_string(self).map_err(|error| {
            StoreError::Configuration(format!("cannot serialize manifest: {error}"))
        })
    }

    pub fn keys(&self) -> Vec<&str> {
        self.entries
            .iter()
            .map(|entry| entry.key.as_str())
            .collect()
    }

    pub fn entry_for(&self, key: &str) -> Option<&ManifestEntry> {
        self.entries.iter().find(|entry| entry.key == key)
    }

    pub fn key(&self, key: &str) -> bool {
        self.entry_for(key).is_some()
    }

    pub fn shard_of_declared(&self) -> bool {
        self.shards > 0
    }
}

impl Default for Manifest {
    fn default() -> Self {
        Self::new()
    }
}

fn now_iso8601() -> Option<String> {
    let seconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_secs() as i64;
    let days = seconds.div_euclid(86_400);
    let secs = seconds.rem_euclid(86_400);
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    Some(format!(
        "{year:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        secs / 3600,
        (secs % 3600) / 60,
        secs % 60
    ))
}
