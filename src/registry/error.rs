//! Structured registry errors shared by the Rust API and the wire protocol.

use super::declaration::FormatKind;
use serde::{Deserialize, Serialize};
use std::fmt;

/// The evidence tier or lookup that produced a registry decision or error.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LookupKind {
    /// An explicit declaration identifier supplied in the query (`format`).
    Declaration,
    /// A media type (normalized: lowercase, parameters removed).
    MediaType,
    /// A declared model root, from the query or the XML root element.
    ModelRoot,
    /// A file extension (normalized: lowercase, without the leading dot).
    Extension,
    /// A declared content probe over the document bytes.
    Content,
}

impl LookupKind {
    /// The stable snake_case name used on the wire.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Declaration => "declaration",
            Self::MediaType => "media_type",
            Self::ModelRoot => "model_root",
            Self::Extension => "extension",
            Self::Content => "content",
        }
    }
}

impl fmt::Display for LookupKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A structured registry failure. Every ambiguous or unknown lookup names the
/// evidence tier that failed; ambiguous lookups also carry the tied
/// declaration identifiers in sorted order.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RegistryError {
    /// No declaration matched the highest-precedence supplied evidence tier.
    Unknown {
        lookup: LookupKind,
        value: Option<String>,
    },
    /// Multiple declarations tied within one evidence tier (same priority).
    Ambiguous {
        lookup: LookupKind,
        value: Option<String>,
        candidates: Vec<String>,
    },
    /// The query supplied no declaration, media type, model root, extension,
    /// path, or content to detect from.
    NoEvidence,
    /// Two declarations were registered under the same identifier.
    DuplicateDeclaration { id: String },
    /// A declaration was malformed (empty identifier, invalid extension,
    /// media type, or probe).
    InvalidDeclaration { id: String, detail: String },
    /// Detection succeeded, but `parse` requires document content.
    MissingContent { declaration: String },
    /// The selected declaration's parser refused the content, or its parser
    /// is unavailable in this build.
    Parse {
        declaration: String,
        format: FormatKind,
        detail: String,
    },
    /// A wire request was malformed.
    InvalidRequest { detail: String },
}

impl fmt::Display for RegistryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RegistryError::Unknown { lookup, value } => match value {
                Some(value) => write!(f, "no declaration matches {lookup} {value:?}"),
                None => write!(f, "no declaration matches {lookup}"),
            },
            RegistryError::Ambiguous {
                lookup,
                value,
                candidates,
            } => {
                if let Some(value) = value {
                    write!(
                        f,
                        "ambiguous {lookup} {value:?}: tied declarations {}",
                        candidates.join(", ")
                    )
                } else {
                    write!(
                        f,
                        "ambiguous {lookup}: tied declarations {}",
                        candidates.join(", ")
                    )
                }
            }
            RegistryError::NoEvidence => {
                write!(f, "no document evidence was supplied to detect")
            }
            RegistryError::DuplicateDeclaration { id } => {
                write!(f, "duplicate document declaration {id:?}")
            }
            RegistryError::InvalidDeclaration { id, detail } => {
                write!(f, "invalid document declaration {id:?}: {detail}")
            }
            RegistryError::MissingContent { declaration } => {
                write!(
                    f,
                    "declaration {declaration:?} was selected but no document content was supplied"
                )
            }
            RegistryError::Parse {
                declaration,
                format,
                detail,
            } => write!(
                f,
                "declaration {declaration:?} ({format}) failed to parse: {detail}"
            ),
            RegistryError::InvalidRequest { detail } => {
                write!(f, "invalid registry request: {detail}")
            }
        }
    }
}

impl std::error::Error for RegistryError {}
