//! Parsanol grammar pipeline (cards 02 and 06 of the Rust engine program).
//!
//! The modules here sit directly on the `parsanol` crate:
//!
//! - [`artifact`] loads and verifies PARG artifacts (`.parg` source, sealed
//!   JSON envelopes, packed `PARGBIN1` carriers), caches compiled artifacts
//!   by `(source_hash, semantics_hash)`, and packs/unpacks the packed
//!   carrier.
//! - [`lens`] executes grammar-defined lenses over the PARG bindings wire:
//!   Get (`parse_and_bind`), Put (`render_templates` parity), canonical
//!   identity (`sha256(JCS(value tree))`), render/derive hooks, and the
//!   trivia side channel.
//! - [`trivia`] holds the option-(c) trivia types and the capture
//!   extraction/re-anchoring wire.
//! - [`constrained`] derives a deterministic grammar-constrained generation
//!   descriptor from the verified artifact (and optional LML grammar
//!   bindings declaration) and reports allowed next terminals/transitions
//!   and completion state for an input prefix.

pub mod artifact;
pub mod constrained;
pub mod lens;
pub mod trivia;

pub use artifact::{ArtifactCache, ArtifactError, ArtifactKey, GrammarArtifact};
pub use constrained::{
    ArtifactIdentity, ConstrainedDecoder, ConstrainedState, ConstraintDescriptor, ConstraintError,
    ConstraintTerminal, GeneratedDocument, GenerationStatus, GrammarDeclaration, PutTemplate,
    RuleBinding, TerminalKind, DESCRIPTOR_FORMAT,
};
pub use lens::{canonical_json, canonical_sha256, GrammarLens, LensError, PutError};
pub use trivia::{SourceRange, TriviaAnchor, TriviaSpan};
