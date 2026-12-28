//! PARG artifact loading, verification, packing, and caching.
//!
//! A PARG artifact is the compiled, checksummed envelope produced from a
//! `.parg` grammar source. Three carrier shapes are accepted:
//!
//! - `.parg` source text, compiled in-process by `parsanol`'s frontend;
//! - the sealed JSON envelope (`.json`), verified by `parsanol`'s checksum
//!   tiers plus this module's `source_hash` and `semantics_hash` checks;
//! - the packed binary carrier (`PARGBIN1`, usually `.pargc`), whose
//!   sha256 over every byte after the header is verified by `parsanol`.
//!
//! `source_hash` pins the `.parg` source the artifact was compiled from.
//! `semantics_hash` is the canonical checksum of the envelope minus the
//! producer metadata (`checksum`, `byte_checksum`, `compiler_version`,
//! `unicode_tables`, `semantics_hash`, `validated`, `model_bindings`), so a
//! re-bake by a newer compiler keeps the same semantics hash. The
//! verification here recomputes both from the artifact and refuses any
//! mismatch; it never falls back to a mismatched artifact.
//!
//! [`ArtifactCache`] keys compiled artifacts by
//! `(source_hash, semantics_hash)` so repeated parses of the same grammar
//! do not pay the compile cost again.

use std::collections::HashMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use parsanol::parg::checksum_hex;
use parsanol::parg::frontend::envelope::compile_source;
use parsanol::PargArtifact;
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::lml::bounds::LmlSecurityBounds;

/// Producer metadata excluded from the semantics hash, matching the
/// parsanol compiler's `SEMANTICS_EXCLUDED` list exactly.
pub const SEMANTICS_EXCLUDED: [&str; 8] = [
    "checksum",
    "byte_checksum",
    "compiler_version",
    "unicode_tables",
    "semantics_hash",
    "validated",
    "model_bindings",
    "schema_version",
];

/// Errors raised while loading, compiling, packing, or extracting from a
/// grammar artifact.
#[derive(Debug)]
pub enum ArtifactError {
    /// Filesystem access failed.
    Io {
        /// Path that could not be read.
        path: PathBuf,
        /// Underlying error description.
        message: String,
    },
    /// The artifact text/bytes were not valid UTF-8.
    InvalidUtf8 {
        /// Path or source label.
        source: String,
        /// Underlying error description.
        message: String,
    },
    /// Parsanol rejected the envelope, checksum, carrier, or parse.
    Parsanol(parsanol::PargError),
    /// The `.parg` frontend rejected the grammar source.
    Compile(String),
    /// The stored `source_hash` does not match the artifact's source text.
    SourceHashMismatch {
        /// Hash recorded in the envelope.
        stored: String,
        /// Hash recomputed from the embedded/provided source text.
        computed: String,
    },
    /// The stored `semantics_hash` does not match the recomputed hash.
    SemanticsHashMismatch {
        /// Hash recorded in the envelope.
        stored: String,
        /// Hash recomputed over the envelope minus producer metadata.
        computed: String,
    },
    /// The envelope carries metadata the loader needs but cannot find.
    InvalidEnvelope(String),
}

impl fmt::Display for ArtifactError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ArtifactError::Io { path, message } => {
                write!(
                    f,
                    "could not read grammar artifact {}: {message}",
                    path.display()
                )
            }
            ArtifactError::InvalidUtf8 { source, message } => {
                write!(f, "grammar artifact {source} is not UTF-8: {message}")
            }
            ArtifactError::Parsanol(error) => write!(f, "{error}"),
            ArtifactError::Compile(message) => {
                write!(f, "grammar source failed to compile: {message}")
            }
            ArtifactError::SourceHashMismatch { stored, computed } => write!(
                f,
                "grammar artifact source_hash mismatch: stored {stored:?}, computed {computed:?}"
            ),
            ArtifactError::SemanticsHashMismatch { stored, computed } => write!(
                f,
                "grammar artifact semantics_hash mismatch: stored {stored:?}, computed {computed:?}"
            ),
            ArtifactError::InvalidEnvelope(detail) => {
                write!(f, "grammar artifact envelope is invalid: {detail}")
            }
        }
    }
}

impl std::error::Error for ArtifactError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            ArtifactError::Parsanol(error) => Some(error),
            _ => None,
        }
    }
}

impl From<parsanol::PargError> for ArtifactError {
    fn from(error: parsanol::PargError) -> Self {
        ArtifactError::Parsanol(error)
    }
}

/// The cache key of a verified artifact: `(source_hash, semantics_hash)`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ArtifactKey {
    /// The sha256 of the `.parg` source (hex without a `sha256:` prefix).
    pub source_hash: String,
    /// The `sha256:...` semantics hash of the envelope.
    pub semantics_hash: String,
}

/// A verified PARG artifact, with its pinned identity.
#[derive(Debug, Clone)]
pub struct GrammarArtifact {
    artifact: Arc<PargArtifact>,
    source_hash: String,
    semantics_hash: String,
    checksum: Option<String>,
    packed: bool,
    path: Option<PathBuf>,
    bounds: Option<LmlSecurityBounds>,
}

impl GrammarArtifact {
    /// Compile a `.parg` grammar source and verify the resulting envelope.
    pub fn from_parg_source(source: &str) -> Result<Self, ArtifactError> {
        let envelope = compile_source(source).map_err(ArtifactError::Compile)?;
        let computed = source_sha256(source);
        if let Some(stored) = envelope
            .get("source_hash")
            .and_then(Value::as_str)
            .filter(|stored| *stored != computed)
        {
            return Err(ArtifactError::SourceHashMismatch {
                stored: stored.to_string(),
                computed,
            });
        }
        if let Some(embedded) = envelope.get("source").and_then(Value::as_str) {
            if embedded != source {
                return Err(ArtifactError::InvalidEnvelope(
                    "compiled envelope does not embed the provided source".to_string(),
                ));
            }
        }
        let json = serde_json::to_string(&envelope)
            .map_err(|error| ArtifactError::InvalidEnvelope(error.to_string()))?;
        Self::from_json(&json)
    }

    /// Load and verify a sealed JSON artifact envelope.
    pub fn from_json(text: &str) -> Result<Self, ArtifactError> {
        let artifact = PargArtifact::from_json(text)?;
        let (source_hash, semantics_hash) = Self::verify_identity(&artifact)?;
        let bounds = bounds_from_envelope(artifact.envelope_value())?;
        Ok(Self {
            checksum: artifact.checksum().map(str::to_string),
            packed: false,
            path: None,
            artifact: Arc::new(artifact),
            source_hash,
            semantics_hash,
            bounds,
        })
    }

    /// Load and verify a packed `PARGBIN1` artifact carrier.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, ArtifactError> {
        let artifact = PargArtifact::from_bytes(bytes)?;
        let (source_hash, semantics_hash) = Self::verify_identity(&artifact)?;
        let bounds = bounds_from_envelope(artifact.envelope_value())?;
        Ok(Self {
            checksum: artifact.checksum().map(str::to_string),
            packed: true,
            path: None,
            artifact: Arc::new(artifact),
            source_hash,
            semantics_hash,
            bounds,
        })
    }

    /// Alias for [`Self::from_bytes`], named for the packing vocabulary.
    pub fn unpack(bytes: &[u8]) -> Result<Self, ArtifactError> {
        Self::from_bytes(bytes)
    }

    /// Load an artifact from a path: `.parg` source is compiled, packed
    /// bytes are verified as packed, and anything else is parsed as a
    /// sealed JSON envelope.
    pub fn load_path(path: impl AsRef<Path>) -> Result<Self, ArtifactError> {
        let path = path.as_ref();
        let is_parg = path.extension().and_then(|ext| ext.to_str()) == Some("parg");
        let chosen = if is_parg {
            path.to_path_buf()
        } else {
            packed_sibling(path).unwrap_or_else(|| path.to_path_buf())
        };
        let bytes = std::fs::read(&chosen).map_err(|error| ArtifactError::Io {
            path: chosen.clone(),
            message: error.to_string(),
        })?;
        let mut artifact = if is_parg {
            let source = String::from_utf8(bytes).map_err(|error| ArtifactError::InvalidUtf8 {
                source: chosen.display().to_string(),
                message: error.to_string(),
            })?;
            Self::from_parg_source(&source)?
        } else if parsanol::parg::packed::is_packed(&bytes) {
            Self::from_bytes(&bytes)?
        } else {
            let text = String::from_utf8(bytes).map_err(|error| ArtifactError::InvalidUtf8 {
                source: chosen.display().to_string(),
                message: error.to_string(),
            })?;
            Self::from_json(&text)?
        };
        artifact.path = Some(chosen);
        Ok(artifact)
    }

    /// Alias for [`Self::load_path`].
    pub fn from_path(path: impl AsRef<Path>) -> Result<Self, ArtifactError> {
        Self::load_path(path)
    }

    /// Verify the envelope's packed carrier digest without decoding the
    /// entry grammars. Equivalent to [`Self::from_bytes`] except that the
    /// returned artifact carries no metadata beyond validation; callers
    /// that need the artifact use `from_bytes` / `unpack`.
    pub fn verify_packed(bytes: &[u8]) -> Result<(), ArtifactError> {
        if !parsanol::parg::packed::is_packed(bytes) {
            return Err(ArtifactError::InvalidEnvelope(
                "bytes are not a packed artifact (missing PARGBIN1 magic)".to_string(),
            ));
        }
        let artifact = PargArtifact::from_bytes(bytes)?;
        Self::verify_identity(&artifact)?;
        Ok(())
    }

    /// Verify a JSON artifact (checksum, source hash, and semantics hash)
    /// and pack it into the binary carrier.
    pub fn pack_json(text: &str) -> Result<Vec<u8>, ArtifactError> {
        Ok(Self::from_json(text)?.to_packed())
    }

    /// Pack this verified artifact into the `PARGBIN1` carrier.
    pub fn to_packed(&self) -> Vec<u8> {
        self.artifact.to_binary()
    }

    /// Whether a byte slice opens as a packed artifact.
    pub fn bytes_are_packed(bytes: &[u8]) -> bool {
        parsanol::parg::packed::is_packed(bytes)
    }

    fn verify_identity(artifact: &PargArtifact) -> Result<(String, String), ArtifactError> {
        let envelope = artifact.envelope_value();

        // Source hash: verify whenever the artifact carries its source
        // text, and otherwise keep the recorded value.
        let source_hash = match (artifact.source(), artifact.source_hash()) {
            (Some(source), Some(stored)) => {
                let computed = source_sha256(source);
                if stored != computed {
                    return Err(ArtifactError::SourceHashMismatch {
                        stored: stored.to_string(),
                        computed,
                    });
                }
                stored.to_string()
            }
            (Some(source), None) => source_sha256(source),
            (None, Some(stored)) => stored.to_string(),
            (None, None) => artifact.checksum().map(str::to_string).ok_or_else(|| {
                ArtifactError::InvalidEnvelope("no source_hash or checksum".into())
            })?,
        };

        let computed_semantics = compute_semantics_hash(envelope)?;
        if let Some(stored) = artifact.semantics_hash() {
            if stored != computed_semantics {
                return Err(ArtifactError::SemanticsHashMismatch {
                    stored: stored.to_string(),
                    computed: computed_semantics,
                });
            }
        }
        Ok((source_hash, computed_semantics))
    }

    /// The verified envelope as JSON data.
    pub fn envelope(&self) -> &Value {
        self.artifact.envelope_value()
    }

    /// The underlying parsanol artifact.
    pub fn parsanol(&self) -> &PargArtifact {
        &self.artifact
    }

    /// The grammar name declared in the source header.
    pub fn grammar_name(&self) -> Option<&str> {
        self.artifact.grammar_name()
    }

    /// The grammar version declared in the source header.
    pub fn version(&self) -> Option<&str> {
        self.artifact.version()
    }

    /// Declared entry point names, sorted.
    pub fn entry_names(&self) -> Vec<&str> {
        self.artifact.entry_names()
    }

    /// The pinned sha256 of the `.parg` source text.
    pub fn source_hash(&self) -> &str {
        &self.source_hash
    }

    /// The verified `sha256:...` semantics hash.
    pub fn semantics_hash(&self) -> &str {
        &self.semantics_hash
    }

    /// The verified `sha256:...` artifact checksum, when present.
    pub fn checksum(&self) -> Option<&str> {
        self.checksum.as_deref()
    }

    /// Whether this artifact was loaded from the packed carrier.
    pub fn is_packed(&self) -> bool {
        self.packed
    }

    /// The path this artifact was loaded from, when known.
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// Security bounds carried by the sealed artifact envelope, when the
    /// envelope declares `bounds` (or `security_bounds`).
    pub fn bounds(&self) -> Option<&LmlSecurityBounds> {
        self.bounds.as_ref()
    }

    /// The effective security bounds of this artifact: the declared bounds
    /// when present, otherwise the documented conservative defaults.
    pub fn security_bounds(&self) -> LmlSecurityBounds {
        self.bounds.clone().unwrap_or_default()
    }

    /// The cache key `(source_hash, semantics_hash)` of this artifact.
    pub fn key(&self) -> ArtifactKey {
        ArtifactKey {
            source_hash: self.source_hash.clone(),
            semantics_hash: self.semantics_hash.clone(),
        }
    }

    /// Parse an entry and return the parsanol-shape tree as JSON.
    pub fn parse_shape(&self, entry: &str, input: &str) -> Result<Value, ArtifactError> {
        self.artifact
            .parse_shape(entry, input)
            .map_err(ArtifactError::from)
    }

    /// Parse and bind an entry in one step.
    pub fn parse_and_bind(&self, entry: &str, input: &str) -> Result<Value, ArtifactError> {
        self.artifact
            .parse_and_bind(entry, input)
            .map_err(ArtifactError::from)
    }

    /// Apply an entry's bindings to a parsed shape tree.
    pub fn apply_bindings(&self, entry: &str, shape: &Value) -> Result<Value, ArtifactError> {
        self.artifact
            .apply_bindings(entry, shape)
            .map_err(ArtifactError::from)
    }

    /// The binding list of an entry.
    pub fn bindings(&self, entry: &str) -> &[Value] {
        self.artifact.bindings(entry)
    }

    /// The portable grammar of an entry.
    pub fn grammar(&self, entry: &str) -> Result<parsanol::portable::Grammar, ArtifactError> {
        self.artifact.grammar(entry).map_err(ArtifactError::from)
    }

    /// Replay the grammar's embedded test suite; returns the failure list.
    pub fn run_tests(&self) -> Vec<String> {
        self.artifact.run_tests()
    }

    /// Evaluate a named derive spec against a bound map.
    pub fn derive(&self, name: &str, bound: &Value) -> Result<String, ArtifactError> {
        self.artifact
            .derive(name, bound)
            .map_err(ArtifactError::from)
    }

    /// Parse, bind, and evaluate a derive spec in one step.
    pub fn derive_string(
        &self,
        entry: &str,
        input: &str,
        name: &str,
    ) -> Result<String, ArtifactError> {
        self.artifact
            .derive_string(entry, input, name)
            .map_err(ArtifactError::from)
    }

    /// The artifact's render spec.
    pub fn render_spec(&self) -> &Value {
        self.artifact.render_spec()
    }

    /// Parse, bind, and render a named render variant in one step.
    pub fn render_string(
        &self,
        entry: &str,
        input: &str,
        variant: &str,
    ) -> Result<String, ArtifactError> {
        self.artifact
            .render_string(entry, input, variant)
            .map_err(ArtifactError::from)
    }
}

fn bounds_from_envelope(envelope: &Value) -> Result<Option<LmlSecurityBounds>, ArtifactError> {
    let value = envelope
        .get("bounds")
        .or_else(|| envelope.get("security_bounds"));
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(value) => serde_json::from_value::<LmlSecurityBounds>(value.clone())
            .map(Some)
            .map_err(|error| ArtifactError::InvalidEnvelope(format!("invalid bounds: {error}"))),
    }
}

/// The sha256 of a `.parg` source string as lowercase hex (no prefix),
/// matching parsanol's `source_hash` field.
pub fn source_sha256(source: &str) -> String {
    let digest = Sha256::digest(source.as_bytes());
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        hex.push_str(&format!("{byte:02x}"));
    }
    hex
}

/// Recompute the semantics hash of an envelope: canonical checksum of the
/// payload minus producer metadata.
pub fn compute_semantics_hash(envelope: &Value) -> Result<String, ArtifactError> {
    let mut payload = envelope.clone();
    let object = payload
        .as_object_mut()
        .ok_or_else(|| ArtifactError::InvalidEnvelope("top-level value is not an object".into()))?;
    for key in SEMANTICS_EXCLUDED {
        object.remove(key);
    }
    checksum_hex(&payload).map_err(ArtifactError::from)
}

#[derive(Default)]
struct CacheInner {
    entries: HashMap<ArtifactKey, Arc<GrammarArtifact>>,
    by_source: HashMap<String, Vec<ArtifactKey>>,
}

impl CacheInner {
    fn insert(&mut self, artifact: GrammarArtifact) -> Arc<GrammarArtifact> {
        let key = artifact.key();
        if let Some(existing) = self.entries.get(&key) {
            return existing.clone();
        }
        let artifact = Arc::new(artifact);
        self.by_source
            .entry(key.source_hash.clone())
            .or_default()
            .push(key.clone());
        self.entries.insert(key, artifact.clone());
        artifact
    }
}

/// A thread-safe cache of verified grammar artifacts keyed by
/// `(source_hash, semantics_hash)`.
#[derive(Default)]
pub struct ArtifactCache {
    inner: Mutex<CacheInner>,
}

impl ArtifactCache {
    /// Create an empty cache.
    pub fn new() -> Self {
        Self::default()
    }

    /// The process-wide cache used by convenience loaders.
    pub fn global() -> &'static ArtifactCache {
        static GLOBAL: OnceLock<ArtifactCache> = OnceLock::new();
        GLOBAL.get_or_init(ArtifactCache::new)
    }

    /// Look up a verified artifact by its `(source_hash, semantics_hash)`
    /// pair.
    pub fn get(&self, source_hash: &str, semantics_hash: &str) -> Option<Arc<GrammarArtifact>> {
        let key = ArtifactKey {
            source_hash: source_hash.to_string(),
            semantics_hash: semantics_hash.to_string(),
        };
        self.inner.lock().unwrap().entries.get(&key).cloned()
    }

    /// Insert a verified artifact, returning the cached handle (an
    /// existing entry for the same key wins).
    pub fn insert(&self, artifact: GrammarArtifact) -> Arc<GrammarArtifact> {
        self.inner.lock().unwrap().insert(artifact)
    }

    /// Number of cached artifacts.
    pub fn len(&self) -> usize {
        self.inner.lock().unwrap().entries.len()
    }

    /// Whether the cache is empty.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Drop every cached artifact.
    pub fn clear(&self) {
        let mut inner = self.inner.lock().unwrap();
        inner.entries.clear();
        inner.by_source.clear();
    }

    /// Compile a `.parg` source, reusing a cached artifact for the same
    /// source hash when one exists (the compile step is the expensive
    /// part).
    pub fn load_parg_source(&self, source: &str) -> Result<Arc<GrammarArtifact>, ArtifactError> {
        let source_hash = source_sha256(source);
        {
            let inner = self.inner.lock().unwrap();
            if let Some(keys) = inner.by_source.get(&source_hash) {
                if let Some(key) = keys.first() {
                    if let Some(cached) = inner.entries.get(key) {
                        return Ok(cached.clone());
                    }
                }
            }
        }
        let artifact = GrammarArtifact::from_parg_source(source)?;
        Ok(self.insert(artifact))
    }

    /// Load and verify a sealed JSON artifact, sharing the cached handle
    /// for the same identity.
    pub fn load_json(&self, text: &str) -> Result<Arc<GrammarArtifact>, ArtifactError> {
        let artifact = GrammarArtifact::from_json(text)?;
        Ok(self.insert(artifact))
    }

    /// Load and verify a packed artifact carrier.
    pub fn load_packed(&self, bytes: &[u8]) -> Result<Arc<GrammarArtifact>, ArtifactError> {
        let artifact = GrammarArtifact::from_bytes(bytes)?;
        Ok(self.insert(artifact))
    }

    /// Load an artifact from bytes: packed magic selects the packed
    /// loader, otherwise the bytes decode as a sealed JSON envelope.
    pub fn load_bytes(&self, bytes: &[u8]) -> Result<Arc<GrammarArtifact>, ArtifactError> {
        if parsanol::parg::packed::is_packed(bytes) {
            self.load_packed(bytes)
        } else {
            let text = std::str::from_utf8(bytes).map_err(|error| ArtifactError::InvalidUtf8 {
                source: "<bytes>".to_string(),
                message: error.to_string(),
            })?;
            self.load_json(text)
        }
    }

    /// Load an artifact from a path. A `.parg` file is compiled as
    /// source; a non-`.parg` artifact path prefers a packed `.pargc`
    /// sibling when one exists (the Ruby loader's convention), then the
    /// path itself.
    pub fn load_path(&self, path: impl AsRef<Path>) -> Result<Arc<GrammarArtifact>, ArtifactError> {
        let path = path.as_ref();
        if path.extension().and_then(|ext| ext.to_str()) == Some("parg") {
            let source = std::fs::read_to_string(path).map_err(|error| ArtifactError::Io {
                path: path.to_path_buf(),
                message: error.to_string(),
            })?;
            return self.load_parg_source(&source);
        }
        let chosen = packed_sibling(path).unwrap_or_else(|| path.to_path_buf());
        let bytes = std::fs::read(&chosen).map_err(|error| ArtifactError::Io {
            path: chosen.clone(),
            message: error.to_string(),
        })?;
        let mut artifact = self.load_bytes(&bytes)?;
        // Attach the path to a fresh handle when the cache had no entry.
        if artifact.path().is_none() {
            let mut owned = (*artifact).clone();
            owned.path = Some(chosen);
            artifact = Arc::new(owned);
        }
        Ok(artifact)
    }
}

/// The packed sibling of an artifact path (`x.json` -> `x.pargc`), when
/// it exists on disk.
fn packed_sibling(path: &Path) -> Option<PathBuf> {
    if path.extension().and_then(|ext| ext.to_str()) == Some("pargc") {
        return None;
    }
    let sibling = path.with_extension("pargc");
    sibling.exists().then_some(sibling)
}
