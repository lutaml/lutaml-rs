//! Grammar-constrained generation over a verified PARG artifact.
//!
//! The constrained-generation descriptor is derived from the same sealed
//! PARG artifact the [`GrammarLens`](super::lens::GrammarLens) parses with
//! (and, when supplied, from the LML grammar-bindings declaration: the
//! `rule` class bindings and `put` templates). There is no second
//! hand-written grammar: the descriptor's terminals, bindings, root, and
//! pinned identity all come from the verified artifact envelope.
//!
//! A [`ConstrainedDecoder`] answers, for an input prefix:
//!
//! - the completion state (`complete` when the prefix parses through the
//!   artifact as a whole document, `alive` when it can be extended, `dead`
//!   when no continuation exists);
//! - the allowed next character transitions (`allowed_characters`) and the
//!   allowed next grammar terminals (`allowed_terminals`);
//! - the allowed tokens for a caller-supplied vocabulary
//!   ([`ConstrainedDecoder::allowed_tokens`]).
//!
//! The predicate is parsanol's own recovering-envelope oracle used by the
//! parser: a candidate extends a prefix iff the artifact's parse consumes at
//! least one byte past the prefix boundary (or parses outright). Completion
//! is the artifact's normal parse. Constrained output therefore parses
//! through the same grammar lens with zero syntax errors.
//!
//! Identity is pinned: [`ArtifactIdentity`] carries the verified
//! `source_hash`, `semantics_hash`, and optional `checksum`, and every
//! constructor that accepts an expected identity refuses a stale or
//! mismatched artifact (`ConstraintError::IdentityMismatch`). A serialized
//! descriptor carries a canonical `descriptor_sha256` digest and refuses
//! tampering.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::Path;
use std::sync::Arc;

use parsanol::constrain::{SessionOracle, Token};
use parsanol::portable::grammar::{Atom, Grammar};
use parsanol::portable::regex_cache;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::artifact::{ArtifactCache, ArtifactError, GrammarArtifact};
use super::lens::canonical_sha256;
use crate::lml::document::LmlGrammarDeclaration;
use crate::lml::{BoundError, LmlSecurityBounds};

/// The descriptor format tag written into every serialized descriptor.
pub const DESCRIPTOR_FORMAT: &str = "lutaml-constrained/v1";

/// The kind of a grammar terminal derived from the artifact atoms.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TerminalKind {
    /// A literal string atom (`Str`).
    Literal,
    /// A character-class / regular-expression atom (`Re`).
    Class,
}

impl TerminalKind {
    /// The wire spelling of the kind (`"literal"` or `"class"`).
    pub fn as_str(self) -> &'static str {
        match self {
            TerminalKind::Literal => "literal",
            TerminalKind::Class => "class",
        }
    }
}

/// One grammar terminal derived from the artifact's entry grammar.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ConstraintTerminal {
    /// Whether the terminal is a literal string or a character class.
    pub kind: TerminalKind,
    /// The literal text (`Str`) or the class pattern (`Re`).
    pub pattern: String,
}

impl ConstraintTerminal {
    /// Build a terminal descriptor.
    pub fn new(kind: TerminalKind, pattern: impl Into<String>) -> Self {
        Self {
            kind,
            pattern: pattern.into(),
        }
    }
}

/// A declared grammar rule to model class binding.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleBinding {
    /// The grammar rule name.
    pub rule: String,
    /// The model class the rule's capture materializes as.
    pub class: String,
}

/// A declared emission template (`put <attribute> "<template>"`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PutTemplate {
    /// The bound attribute the template renders.
    pub attribute: String,
    /// The template text.
    pub template: String,
}

/// The LML grammar-bindings declaration recorded in the descriptor.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GrammarDeclaration {
    /// The declaration's grammar name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The declared grammar source name (for example `ini.parg`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// The declared artifact entry root.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root: Option<String>,
    /// The `rule <rule> -> <Class>` class bindings, in declaration order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bindings: Vec<RuleBinding>,
    /// The `put <attribute> <template>` emission templates, in declaration
    /// order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub put_templates: Vec<PutTemplate>,
    /// The declared parsing/traversal security bounds (omitted while equal
    /// to the conservative defaults).
    #[serde(default, skip_serializing_if = "LmlSecurityBounds::is_default")]
    pub bounds: LmlSecurityBounds,
}

impl GrammarDeclaration {
    /// Derive the descriptor declaration from a parsed LML
    /// [`LmlGrammarDeclaration`].
    pub fn from_lml(declaration: &LmlGrammarDeclaration) -> Self {
        Self {
            name: declaration.name.clone(),
            source: declaration.source.clone(),
            root: declaration.root.clone(),
            bindings: declaration
                .rule_bindings()
                .into_iter()
                .map(|(rule, class)| RuleBinding { rule, class })
                .collect(),
            put_templates: declaration
                .put_templates()
                .into_iter()
                .map(|(attribute, template)| PutTemplate {
                    attribute,
                    template,
                })
                .collect(),
            bounds: declaration.bounds.clone(),
        }
    }
}

/// The verified identity pin of an artifact or descriptor.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactIdentity {
    /// The pinned sha256 of the `.parg` source text.
    pub source_hash: String,
    /// The verified `sha256:...` semantics hash.
    pub semantics_hash: String,
    /// The verified `sha256:...` envelope checksum, when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checksum: Option<String>,
}

impl ArtifactIdentity {
    /// Capture the identity of a verified artifact.
    pub fn of(artifact: &GrammarArtifact) -> Self {
        Self {
            source_hash: artifact.source_hash().to_string(),
            semantics_hash: artifact.semantics_hash().to_string(),
            checksum: artifact.checksum().map(str::to_string),
        }
    }

    /// Whether `actual` satisfies this expected identity. The source and
    /// semantics hashes must match; the checksum is compared when this
    /// identity carries one.
    pub fn matches(&self, actual: &ArtifactIdentity) -> bool {
        self.source_hash == actual.source_hash
            && self.semantics_hash == actual.semantics_hash
            && match (&self.checksum, &actual.checksum) {
                (Some(expected), Some(actual)) => expected == actual,
                (Some(_), None) => false,
                (None, _) => true,
            }
    }

    /// Whether `actual` satisfies this expected identity (alias of
    /// [`Self::matches`]).
    pub fn matches_expected(&self, actual: &ArtifactIdentity) -> bool {
        self.matches(actual)
    }
}

/// Errors raised while deriving or running constrained generation.
#[derive(Debug)]
pub enum ConstraintError {
    /// Artifact loading/verification failed.
    Artifact(ArtifactError),
    /// The artifact does not define the requested entry.
    UnknownEntry {
        /// The requested entry name.
        entry: String,
        /// The entries the artifact does define (sorted).
        entries: Vec<String>,
    },
    /// The artifact or descriptor identity does not match the expected pin.
    IdentityMismatch {
        /// The expected identity pin.
        expected: Box<ArtifactIdentity>,
        /// The identity of the artifact or descriptor actually supplied.
        actual: Box<ArtifactIdentity>,
    },
    /// A serialized descriptor's digest does not match its contents.
    DescriptorDigestMismatch {
        /// The digest stored in the descriptor.
        stored: String,
        /// The digest recomputed over the descriptor payload.
        computed: String,
    },
    /// The descriptor JSON or contents are invalid.
    InvalidDescriptor(String),
    /// The declaration's root names neither the artifact entry nor its root
    /// rule.
    DeclarationRootMismatch {
        /// The root declared by the LML grammar declaration.
        declared: String,
        /// The artifact entry's root rule.
        artifact_root: String,
    },
    /// Parsanol refused a grammar lookup or oracle construction.
    Oracle(parsanol::PargError),
    /// An input or generated text exceeded the artifact's declared security
    /// bounds.
    Bounds(BoundError),
}

impl fmt::Display for ConstraintError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ConstraintError::Artifact(error) => write!(f, "{error}"),
            ConstraintError::UnknownEntry { entry, entries } => write!(
                f,
                "artifact does not define entry {entry:?}; entries: {entries:?}"
            ),
            ConstraintError::IdentityMismatch { expected, actual } => write!(
                f,
                "artifact identity mismatch: expected source_hash {:?} semantics_hash {:?} checksum {:?}, got source_hash {:?} semantics_hash {:?} checksum {:?}",
                expected.source_hash,
                expected.semantics_hash,
                expected.checksum,
                actual.source_hash,
                actual.semantics_hash,
                actual.checksum
            ),
            ConstraintError::DescriptorDigestMismatch { stored, computed } => write!(
                f,
                "constrained descriptor digest mismatch: stored {stored:?}, computed {computed:?}"
            ),
            ConstraintError::InvalidDescriptor(detail) => {
                write!(f, "invalid constrained descriptor: {detail}")
            }
            ConstraintError::DeclarationRootMismatch {
                declared,
                artifact_root,
            } => write!(
                f,
                "grammar declaration root {declared:?} does not match the artifact entry or root rule {artifact_root:?}"
            ),
            ConstraintError::Oracle(error) => write!(f, "{error}"),
            ConstraintError::Bounds(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for ConstraintError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            ConstraintError::Artifact(error) => Some(error),
            ConstraintError::Oracle(error) => Some(error),
            ConstraintError::Bounds(error) => Some(error),
            _ => None,
        }
    }
}

impl From<ArtifactError> for ConstraintError {
    fn from(error: ArtifactError) -> Self {
        ConstraintError::Artifact(error)
    }
}

impl From<parsanol::PargError> for ConstraintError {
    fn from(error: parsanol::PargError) -> Self {
        ConstraintError::Oracle(error)
    }
}

/// The completion state of a prefix under the constrained grammar.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GenerationStatus {
    /// The prefix parses as a complete document; generation may stop.
    Complete,
    /// The prefix does not parse yet but admits a continuation.
    Alive,
    /// The prefix cannot be extended to any accepted document.
    Dead,
}

impl GenerationStatus {
    /// The wire spelling of the status (`"complete"`, `"alive"`, `"dead"`).
    pub fn as_str(self) -> &'static str {
        match self {
            GenerationStatus::Complete => "complete",
            GenerationStatus::Alive => "alive",
            GenerationStatus::Dead => "dead",
        }
    }
}

/// The constrained-generation state reported for one input prefix.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConstrainedState {
    /// The prefix this state describes.
    pub prefix: String,
    /// The byte offset where generation continues (`prefix.len()`).
    pub position: usize,
    /// The completion state (`complete`, `alive`, or `dead`).
    pub status: GenerationStatus,
    /// Whether the prefix parses as a complete document.
    pub complete: bool,
    /// Whether the prefix is complete or admits a continuation.
    pub viable: bool,
    /// The allowed next single-character transitions, sorted by character.
    pub allowed_characters: Vec<String>,
    /// The allowed next grammar terminals, in descriptor order.
    pub allowed_terminals: Vec<ConstraintTerminal>,
}

/// The deterministic descriptor derived from one artifact entry.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ConstraintDescriptor {
    /// The descriptor format tag ([`DESCRIPTOR_FORMAT`]).
    pub format: String,
    /// The pinned `source_hash` of the artifact source.
    pub source_hash: String,
    /// The verified `semantics_hash` of the artifact envelope.
    pub semantics_hash: String,
    /// The verified envelope checksum, when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checksum: Option<String>,
    /// The declared grammar name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grammar: Option<String>,
    /// The declared grammar version.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// The artifact entry this descriptor constrains.
    pub entry: String,
    /// The entry's root rule name.
    pub root: String,
    /// The entry's grammar terminals, deduplicated and sorted.
    pub terminals: Vec<ConstraintTerminal>,
    /// The entry's bindings wire (the model-typing declarations).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bindings: Vec<Value>,
    /// The optional LML grammar-bindings declaration.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub declaration: Option<GrammarDeclaration>,
    /// The artifact's declared security bounds, when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bounds: Option<LmlSecurityBounds>,
    /// The canonical sha256 digest of this descriptor's payload.
    pub descriptor_sha256: String,
}

impl ConstraintDescriptor {
    /// Derive the descriptor from a verified artifact entry.
    pub fn from_artifact(artifact: &GrammarArtifact, entry: &str) -> Result<Self, ConstraintError> {
        Self::from_artifact_with_declaration(artifact, entry, None)
    }

    /// Derive the descriptor from a verified artifact entry and attach the
    /// LML grammar-bindings declaration. The declaration's `root`, when
    /// stated, must match the artifact entry root.
    pub fn from_artifact_with_declaration(
        artifact: &GrammarArtifact,
        entry: &str,
        declaration: Option<&LmlGrammarDeclaration>,
    ) -> Result<Self, ConstraintError> {
        let entries = artifact
            .entry_names()
            .into_iter()
            .map(str::to_string)
            .collect::<Vec<_>>();
        if !entries.iter().any(|name| name == entry) {
            return Err(ConstraintError::UnknownEntry {
                entry: entry.to_string(),
                entries,
            });
        }
        let root = artifact.parsanol().entry_root(entry)?.to_string();
        let grammar = artifact.parsanol().grammar(entry)?;
        let terminals = collect_terminals(&grammar);
        let bindings = artifact.bindings(entry).to_vec();
        let declaration = match declaration {
            Some(declaration) => {
                let attached = GrammarDeclaration::from_lml(declaration);
                if let Some(declared) = attached.root.as_deref() {
                    if declared != root && declared != entry {
                        return Err(ConstraintError::DeclarationRootMismatch {
                            declared: declared.to_string(),
                            artifact_root: root,
                        });
                    }
                }
                Some(attached)
            }
            None => None,
        };
        let descriptor = Self {
            format: DESCRIPTOR_FORMAT.to_string(),
            source_hash: artifact.source_hash().to_string(),
            semantics_hash: artifact.semantics_hash().to_string(),
            checksum: artifact.checksum().map(str::to_string),
            grammar: artifact.grammar_name().map(str::to_string),
            version: artifact.version().map(str::to_string),
            entry: entry.to_string(),
            root,
            terminals,
            bindings,
            declaration,
            bounds: artifact.bounds().cloned(),
            descriptor_sha256: String::new(),
        };
        descriptor.seal()
    }

    /// Load and verify an artifact from a path and derive its descriptor.
    pub fn from_path(path: impl AsRef<Path>, entry: &str) -> Result<Self, ConstraintError> {
        let artifact = ArtifactCache::global().load_path(path)?;
        Self::from_artifact(&artifact, entry)
    }

    /// Deserialize a descriptor and verify its canonical digest and format.
    pub fn from_json(text: &str) -> Result<Self, ConstraintError> {
        let descriptor: Self = serde_json::from_str(text)
            .map_err(|error| ConstraintError::InvalidDescriptor(error.to_string()))?;
        descriptor.verify_digest()?;
        if descriptor.format != DESCRIPTOR_FORMAT {
            return Err(ConstraintError::InvalidDescriptor(format!(
                "unsupported descriptor format {:?} (expected {DESCRIPTOR_FORMAT:?})",
                descriptor.format
            )));
        }
        Ok(descriptor)
    }

    /// Deserialize a descriptor, verify its digest, and refuse a stale or
    /// mismatched identity pin.
    pub fn from_json_with_identity(
        text: &str,
        expected: &ArtifactIdentity,
    ) -> Result<Self, ConstraintError> {
        let descriptor = Self::from_json(text)?;
        descriptor.verify_identity(expected)?;
        Ok(descriptor)
    }

    /// The identity pin of the artifact this descriptor was derived from.
    pub fn identity(&self) -> ArtifactIdentity {
        ArtifactIdentity {
            source_hash: self.source_hash.clone(),
            semantics_hash: self.semantics_hash.clone(),
            checksum: self.checksum.clone(),
        }
    }

    /// Refuse a stale or mismatched identity pin.
    pub fn verify_identity(&self, expected: &ArtifactIdentity) -> Result<(), ConstraintError> {
        let actual = self.identity();
        if !expected.matches(&actual) {
            return Err(ConstraintError::IdentityMismatch {
                expected: Box::new(expected.clone()),
                actual: Box::new(actual),
            });
        }
        Ok(())
    }

    /// Whether an artifact satisfies this descriptor's identity pin.
    pub fn matches_artifact(&self, artifact: &GrammarArtifact) -> bool {
        self.identity().matches(&ArtifactIdentity::of(artifact))
    }

    /// Recompute the canonical descriptor digest over the payload (excluding
    /// `descriptor_sha256`).
    pub fn compute_digest(&self) -> Result<String, ConstraintError> {
        let mut payload = serde_json::to_value(self)
            .map_err(|error| ConstraintError::InvalidDescriptor(error.to_string()))?;
        if let Some(object) = payload.as_object_mut() {
            object.remove("descriptor_sha256");
        }
        canonical_sha256(&payload)
            .map_err(|error| ConstraintError::InvalidDescriptor(error.to_string()))
    }

    /// Verify the stored `descriptor_sha256` against the recomputed digest.
    pub fn verify_digest(&self) -> Result<(), ConstraintError> {
        let computed = self.compute_digest()?;
        if self.descriptor_sha256 != computed {
            return Err(ConstraintError::DescriptorDigestMismatch {
                stored: self.descriptor_sha256.clone(),
                computed,
            });
        }
        Ok(())
    }

    /// Serialize the descriptor to compact JSON.
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).expect("constrained descriptor serializes")
    }

    /// Serialize the descriptor to a JSON value.
    pub fn to_value(&self) -> Value {
        serde_json::to_value(self).expect("constrained descriptor serializes")
    }

    fn seal(mut self) -> Result<Self, ConstraintError> {
        self.descriptor_sha256.clear();
        self.descriptor_sha256 = self.compute_digest()?;
        Ok(self)
    }
}

impl GrammarDeclaration {
    /// Convert back to an LML grammar declaration (used by callers that
    /// carry the descriptor across the document graph).
    pub fn to_lml(&self) -> LmlGrammarDeclaration {
        LmlGrammarDeclaration {
            name: self.name.clone(),
            source: self.source.clone(),
            root: self.root.clone(),
            rule: self
                .bindings
                .iter()
                .map(|binding| format!("{} -> {}", binding.rule, binding.class))
                .collect(),
            put: self
                .put_templates
                .iter()
                .map(|template| format!("{} {}", template.attribute, template.template))
                .collect(),
            bounds: self.bounds.clone(),
            position: None,
        }
    }
}

fn collect_terminals(grammar: &Grammar) -> Vec<ConstraintTerminal> {
    let mut terminals = BTreeSet::new();
    for atom in &grammar.atoms {
        match atom {
            Atom::Str { pattern } => {
                terminals.insert(ConstraintTerminal::new(TerminalKind::Literal, pattern));
            }
            Atom::Re { pattern } => {
                terminals.insert(ConstraintTerminal::new(TerminalKind::Class, pattern));
            }
            _ => {}
        }
    }
    terminals.into_iter().collect()
}

/// One vocab entry of a generated document.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GeneratedDocument {
    /// The accumulated text (starting from the requested prefix).
    pub text: String,
    /// The tokens picked after the prefix, in order.
    pub tokens: Vec<String>,
    /// Whether the accumulated text parses as a complete document.
    pub complete: bool,
}

/// A constrained generator over one verified artifact entry.
#[derive(Clone)]
pub struct ConstrainedDecoder {
    artifact: Arc<GrammarArtifact>,
    descriptor: ConstraintDescriptor,
    entry: String,
    probe_vocab: Vec<String>,
    probe_chars: Vec<String>,
    probe_ids: BTreeMap<String, usize>,
    terminal_probes: Vec<Vec<String>>,
}

impl fmt::Debug for ConstrainedDecoder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ConstrainedDecoder")
            .field("entry", &self.entry)
            .field("descriptor_sha256", &self.descriptor.descriptor_sha256)
            .finish_non_exhaustive()
    }
}

impl ConstrainedDecoder {
    /// Build a decoder over a verified artifact entry.
    pub fn new(
        artifact: impl Into<Arc<GrammarArtifact>>,
        entry: &str,
    ) -> Result<Self, ConstraintError> {
        let artifact = artifact.into();
        let descriptor = ConstraintDescriptor::from_artifact(&artifact, entry)?;
        Self::from_parts(artifact, descriptor)
    }

    /// Build a decoder over a verified artifact entry, refusing a stale or
    /// mismatched identity pin.
    pub fn with_identity(
        artifact: impl Into<Arc<GrammarArtifact>>,
        entry: &str,
        expected: &ArtifactIdentity,
    ) -> Result<Self, ConstraintError> {
        let artifact = artifact.into();
        let actual = ArtifactIdentity::of(&artifact);
        if !expected.matches(&actual) {
            return Err(ConstraintError::IdentityMismatch {
                expected: Box::new(expected.clone()),
                actual: Box::new(actual),
            });
        }
        Self::new(artifact, entry)
    }

    /// Load a verified artifact from a path and build a decoder.
    pub fn from_path(path: impl AsRef<Path>, entry: &str) -> Result<Self, ConstraintError> {
        let artifact = ArtifactCache::global().load_path(path)?;
        Self::new(artifact, entry)
    }

    /// Load a verified artifact from a path, refusing a stale identity.
    pub fn from_path_with_identity(
        path: impl AsRef<Path>,
        entry: &str,
        expected: &ArtifactIdentity,
    ) -> Result<Self, ConstraintError> {
        let artifact = ArtifactCache::global().load_path(path)?;
        Self::with_identity(artifact, entry, expected)
    }

    /// Build a decoder from an existing descriptor, verifying its digest,
    /// format, and identity pin against the supplied artifact.
    pub fn from_descriptor(
        artifact: impl Into<Arc<GrammarArtifact>>,
        descriptor: &ConstraintDescriptor,
    ) -> Result<Self, ConstraintError> {
        let artifact = artifact.into();
        descriptor.verify_digest()?;
        if descriptor.format != DESCRIPTOR_FORMAT {
            return Err(ConstraintError::InvalidDescriptor(format!(
                "unsupported descriptor format {:?} (expected {DESCRIPTOR_FORMAT:?})",
                descriptor.format
            )));
        }
        let expected = descriptor.identity();
        let actual = ArtifactIdentity::of(&artifact);
        if !expected.matches(&actual) {
            return Err(ConstraintError::IdentityMismatch {
                expected: Box::new(expected),
                actual: Box::new(actual),
            });
        }
        let entries = artifact
            .entry_names()
            .into_iter()
            .map(str::to_string)
            .collect::<Vec<_>>();
        if !entries.iter().any(|name| name == &descriptor.entry) {
            return Err(ConstraintError::UnknownEntry {
                entry: descriptor.entry.clone(),
                entries,
            });
        }
        let root = artifact
            .parsanol()
            .entry_root(&descriptor.entry)?
            .to_string();
        if root != descriptor.root {
            return Err(ConstraintError::InvalidDescriptor(format!(
                "descriptor root {:?} does not match artifact root {root:?}",
                descriptor.root
            )));
        }
        Self::from_parts(artifact, descriptor.clone())
    }

    fn from_parts(
        artifact: Arc<GrammarArtifact>,
        descriptor: ConstraintDescriptor,
    ) -> Result<Self, ConstraintError> {
        let entry = descriptor.entry.clone();
        let probes = build_probes(&descriptor);
        Ok(Self {
            artifact,
            descriptor,
            entry,
            probe_vocab: probes.vocab,
            probe_chars: probes.chars,
            probe_ids: probes.ids,
            terminal_probes: probes.terminal_probes,
        })
    }

    /// The verified artifact backing this decoder.
    pub fn artifact(&self) -> &Arc<GrammarArtifact> {
        &self.artifact
    }

    /// The descriptor this decoder was built from.
    pub fn descriptor(&self) -> &ConstraintDescriptor {
        &self.descriptor
    }

    /// The artifact entry this decoder constrains.
    pub fn entry(&self) -> &str {
        &self.entry
    }

    /// The identity pin of the backing artifact.
    pub fn identity(&self) -> ArtifactIdentity {
        self.descriptor.identity()
    }

    fn oracle(&self, tokens: Vec<Token>) -> Result<SessionOracle, ConstraintError> {
        SessionOracle::new(self.artifact.parsanol().clone(), &self.entry, tokens)
            .map_err(ConstraintError::Oracle)
    }

    fn probe_tokens(&self) -> Vec<Token> {
        self.probe_vocab
            .iter()
            .enumerate()
            .map(|(id, text)| Token {
                id: id as u64,
                text: text.clone(),
            })
            .collect()
    }

    fn parse_complete(&self, prefix: &str) -> bool {
        self.artifact
            .parsanol()
            .parse_shape(&self.entry, prefix)
            .is_ok()
    }

    fn check_input(&self, text: &str) -> Result<(), ConstraintError> {
        self.artifact
            .security_bounds()
            .check_input(text)
            .map_err(ConstraintError::Bounds)
    }

    fn vocab_tokens(vocabulary: &[String]) -> Vec<Token> {
        vocabulary
            .iter()
            .enumerate()
            .map(|(id, text)| Token {
                id: id as u64,
                text: text.clone(),
            })
            .collect()
    }

    /// The constrained state of `prefix`: completion, allowed next
    /// characters, and allowed next grammar terminals.
    pub fn state(&self, prefix: &str) -> Result<ConstrainedState, ConstraintError> {
        self.check_input(prefix)?;
        let mut oracle = self.oracle(self.probe_tokens())?;
        let mask = oracle.mask_for(prefix);
        let allowed_id = |text: &str| -> bool {
            self.probe_ids
                .get(text)
                .is_some_and(|id| mask.is_allowed(*id as u64))
        };
        let allowed_characters: Vec<String> = self
            .probe_chars
            .iter()
            .filter(|text| allowed_id(text))
            .cloned()
            .collect();
        let allowed_terminals: Vec<ConstraintTerminal> = self
            .descriptor
            .terminals
            .iter()
            .zip(self.terminal_probes.iter())
            .filter(|(_, probes)| probes.iter().any(|text| allowed_id(text)))
            .map(|(terminal, _)| terminal.clone())
            .collect();
        let complete = self.parse_complete(prefix);
        let viable = complete || !allowed_characters.is_empty() || !allowed_terminals.is_empty();
        let status = if complete {
            GenerationStatus::Complete
        } else if viable {
            GenerationStatus::Alive
        } else {
            GenerationStatus::Dead
        };
        Ok(ConstrainedState {
            prefix: prefix.to_string(),
            position: prefix.len(),
            status,
            complete,
            viable,
            allowed_characters,
            allowed_terminals,
        })
    }

    /// Advance an explicit state by one token text, returning the next
    /// state. This is equivalent to [`Self::state`] on the concatenated
    /// prefix.
    pub fn advance(
        &self,
        state: &ConstrainedState,
        token: &str,
    ) -> Result<ConstrainedState, ConstraintError> {
        let mut prefix = String::with_capacity(state.prefix.len() + token.len());
        prefix.push_str(&state.prefix);
        prefix.push_str(token);
        self.state(&prefix)
    }

    /// The completion status after appending `token` to `prefix`.
    pub fn step(&self, prefix: &str, token: &str) -> Result<GenerationStatus, ConstraintError> {
        let mut extended = String::with_capacity(prefix.len() + token.len());
        extended.push_str(prefix);
        extended.push_str(token);
        Ok(self.state(&extended)?.status)
    }

    /// The allowed tokens from a caller-supplied vocabulary at `prefix`, in
    /// vocabulary order. Uses the same oracle semantics as [`Self::state`].
    pub fn allowed_tokens(
        &self,
        prefix: &str,
        vocabulary: &[String],
    ) -> Result<Vec<String>, ConstraintError> {
        self.check_input(prefix)?;
        if vocabulary.is_empty() {
            return Ok(Vec::new());
        }
        let mut oracle = self.oracle(Self::vocab_tokens(vocabulary))?;
        let mask = oracle.mask_for(prefix);
        Ok(vocabulary
            .iter()
            .enumerate()
            .filter(|(id, _)| mask.is_allowed(*id as u64))
            .map(|(_, text)| text.clone())
            .collect())
    }

    /// Deterministically generate a document from the empty prefix. Each
    /// step appends the first allowed token in vocabulary order; generation
    /// stops at the first complete parse or after `cap` tokens.
    pub fn generate(
        &self,
        vocabulary: &[String],
        cap: usize,
    ) -> Result<GeneratedDocument, ConstraintError> {
        self.generate_from("", vocabulary, cap)
    }

    /// Deterministically generate from `prefix` (see [`Self::generate`]).
    pub fn generate_from(
        &self,
        prefix: &str,
        vocabulary: &[String],
        cap: usize,
    ) -> Result<GeneratedDocument, ConstraintError> {
        self.check_input(prefix)?;
        let mut text = prefix.to_string();
        let mut picked = Vec::new();
        if self.parse_complete(&text) {
            return Ok(GeneratedDocument {
                text,
                tokens: picked,
                complete: true,
            });
        }
        if vocabulary.is_empty() {
            return Ok(GeneratedDocument {
                text,
                tokens: picked,
                complete: false,
            });
        }
        let mut oracle = self.oracle(Self::vocab_tokens(vocabulary))?;
        let bounds = self.artifact.security_bounds();
        for _ in 0..cap {
            let mask = oracle.mask_for(&text);
            let next = vocabulary
                .iter()
                .enumerate()
                .find(|(id, token)| !token.is_empty() && mask.is_allowed(*id as u64))
                .map(|(id, _)| id);
            let Some(index) = next else {
                break;
            };
            bounds
                .check_input_bytes(text.len() + vocabulary[index].len())
                .map_err(ConstraintError::Bounds)?;
            text.push_str(&vocabulary[index]);
            picked.push(vocabulary[index].clone());
            if self.parse_complete(&text) {
                return Ok(GeneratedDocument {
                    text,
                    tokens: picked,
                    complete: true,
                });
            }
        }
        let complete = self.parse_complete(&text);
        Ok(GeneratedDocument {
            text,
            tokens: picked,
            complete,
        })
    }
}

struct ProbeSet {
    vocab: Vec<String>,
    chars: Vec<String>,
    ids: BTreeMap<String, usize>,
    terminal_probes: Vec<Vec<String>>,
}

/// Build the deterministic probe vocabulary and per-terminal probe texts
/// from the descriptor terminals.
fn build_probes(descriptor: &ConstraintDescriptor) -> ProbeSet {
    let mut probe_strings: BTreeSet<String> = BTreeSet::new();
    let mut probe_chars: BTreeSet<String> = BTreeSet::new();
    let mut terminal_probes: Vec<Vec<String>> = Vec::with_capacity(descriptor.terminals.len());
    for terminal in &descriptor.terminals {
        match terminal.kind {
            TerminalKind::Literal => {
                if terminal.pattern.is_empty() {
                    terminal_probes.push(Vec::new());
                    continue;
                }
                probe_strings.insert(terminal.pattern.clone());
                for ch in terminal.pattern.chars() {
                    probe_chars.insert(ch.to_string());
                }
                terminal_probes.push(vec![terminal.pattern.clone()]);
            }
            TerminalKind::Class => {
                let members = class_probe_chars(&terminal.pattern);
                for member in &members {
                    probe_chars.insert(member.clone());
                }
                terminal_probes.push(members);
            }
        }
    }
    let mut probe_vocab: BTreeSet<String> = probe_chars.clone();
    probe_vocab.extend(probe_strings);
    let probe_vocab: Vec<String> = probe_vocab.into_iter().collect();
    let probe_ids: BTreeMap<String, usize> = probe_vocab
        .iter()
        .enumerate()
        .map(|(id, text)| (text.clone(), id))
        .collect();
    let probe_chars: Vec<String> = probe_chars.into_iter().collect();
    ProbeSet {
        vocab: probe_vocab,
        chars: probe_chars,
        ids: probe_ids,
        terminal_probes,
    }
}

/// Deterministic single-character representatives of a class terminal.
///
/// Pure character classes decode through parsanol's HIR-backed
/// [`CharRanges`](parsanol::portable::char_class::CharRanges) (all ASCII
/// members plus the first scalar of each non-ASCII range); anything else
/// falls back to an anchored `regex` match over a fixed alphabet.
fn class_probe_chars(pattern: &str) -> Vec<String> {
    if let Some(class) = regex_cache::get_or_decode_class(pattern) {
        let mut chars = BTreeSet::new();
        for (lo, hi) in class.codepoint_ranges() {
            let ascii_end = hi.min(0x7f);
            if lo <= ascii_end {
                for code in lo..=ascii_end {
                    if let Some(ch) = char::from_u32(code) {
                        chars.insert(ch.to_string());
                    }
                }
            }
            if hi > 0x7f {
                let mut code = lo.max(0x80);
                while code <= hi {
                    if let Some(ch) = char::from_u32(code) {
                        chars.insert(ch.to_string());
                        break;
                    }
                    code += 1;
                }
            }
        }
        return chars.into_iter().collect();
    }
    let mut chars = BTreeSet::new();
    if let Ok(regex) = regex::Regex::new(&format!("^(?:{pattern})")) {
        for ch in fallback_probe_chars() {
            let text = ch.to_string();
            if regex.is_match(&text) {
                chars.insert(text);
            }
        }
    }
    chars.into_iter().collect()
}

fn fallback_probe_chars() -> Vec<char> {
    let mut chars: Vec<char> = (0u32..=0x7f).filter_map(char::from_u32).collect();
    chars.extend(['\u{00a0}', 'é', '—', '中', '☃', '😀']);
    chars
}
