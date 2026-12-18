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

pub mod artifact;
pub mod lens;
pub mod trivia;

pub use artifact::{ArtifactCache, ArtifactError, ArtifactKey, GrammarArtifact};
pub use lens::{canonical_json, canonical_sha256, GrammarLens, LensError, PutError};
pub use trivia::{SourceRange, TriviaAnchor, TriviaSpan};
