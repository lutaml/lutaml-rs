//! Declarative document declarations, content probes, and query/decision types.
//!
//! A [`DocumentDeclaration`] binds a format kind to file extensions, media
//! types, content probes, and model roots with an explicit `priority` used
//! only within one evidence tier. Detection is pure: it reads no environment
//! variables and no files.

use super::error::{LookupKind, RegistryError};
use crate::plan::PlanFormat;
use serde::{Deserialize, Serialize};
use std::fmt;

/// The format a declaration selects. Built-in kinds map to existing parsers
/// in this crate; [`FormatKind::Grammar`] delegates to a registered
/// `GrammarLens`; [`FormatKind::Custom`] is metadata-only for detection and
/// selection.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FormatKind {
    Xml,
    Json,
    Yaml,
    Toml,
    Ini,
    Lml,
    Grammar,
    Custom,
}

impl FormatKind {
    /// The six built-in declarative formats.
    pub const BUILTIN: [FormatKind; 6] = [
        FormatKind::Xml,
        FormatKind::Json,
        FormatKind::Yaml,
        FormatKind::Toml,
        FormatKind::Ini,
        FormatKind::Lml,
    ];

    /// The stable lowercase name used in decisions and wire errors.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Xml => "xml",
            Self::Json => "json",
            Self::Yaml => "yaml",
            Self::Toml => "toml",
            Self::Ini => "ini",
            Self::Lml => "lml",
            Self::Grammar => "grammar",
            Self::Custom => "custom",
        }
    }

    /// The existing compiled-plan format for the four plan formats, if any.
    /// This lets callers hand a selected declaration to the plan executor and
    /// lane probes without a second format table.
    pub fn plan_format(self) -> Option<PlanFormat> {
        match self {
            Self::Xml => Some(PlanFormat::Xml),
            Self::Json => Some(PlanFormat::Json),
            Self::Yaml => Some(PlanFormat::Yaml),
            Self::Toml => Some(PlanFormat::Toml),
            Self::Ini | Self::Lml | Self::Grammar | Self::Custom => None,
        }
    }

    /// Whether this kind has a built-in parser in the registry.
    pub fn is_builtin(self) -> bool {
        matches!(
            self,
            Self::Xml | Self::Json | Self::Yaml | Self::Toml | Self::Ini | Self::Lml
        )
    }
}

impl fmt::Display for FormatKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Declarative content probe matched against the raw document bytes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ContentProbe {
    /// Exact bytes at `offset` in the raw content.
    Magic {
        #[serde(default)]
        offset: usize,
        bytes: Vec<u8>,
    },
    /// After an optional UTF-8 BOM and leading Unicode whitespace, the text
    /// starts with `prefix`.
    Leading { prefix: String },
    /// The first non-blank line (after an optional UTF-8 BOM, leading
    /// whitespace trimmed) starts with `prefix`.
    LinePrefix { prefix: String },
}

impl ContentProbe {
    /// A magic-bytes probe at offset 0.
    pub fn magic(bytes: impl Into<Vec<u8>>) -> Self {
        Self::Magic {
            offset: 0,
            bytes: bytes.into(),
        }
    }

    /// A magic-bytes probe at an explicit offset.
    pub fn magic_at(offset: usize, bytes: impl Into<Vec<u8>>) -> Self {
        Self::Magic {
            offset,
            bytes: bytes.into(),
        }
    }

    /// A leading-text probe (optional BOM and leading whitespace skipped).
    pub fn leading(prefix: impl Into<String>) -> Self {
        Self::Leading {
            prefix: prefix.into(),
        }
    }

    /// A first-non-blank-line prefix probe.
    pub fn line_prefix(prefix: impl Into<String>) -> Self {
        Self::LinePrefix {
            prefix: prefix.into(),
        }
    }

    /// Whether this probe matches `content`.
    pub fn matches(&self, content: &[u8]) -> bool {
        match self {
            Self::Magic { offset, bytes } => {
                if bytes.is_empty() {
                    return false;
                }
                match offset.checked_add(bytes.len()) {
                    Some(end) => content.get(*offset..end) == Some(bytes.as_slice()),
                    None => false,
                }
            }
            Self::Leading { prefix } => {
                leading_text(content).is_some_and(|text| text.starts_with(prefix.as_str()))
            }
            Self::LinePrefix { prefix } => {
                first_non_blank_line(content).is_some_and(|line| line.starts_with(prefix.as_str()))
            }
        }
    }

    fn validate(&self) -> Result<(), String> {
        match self {
            Self::Magic { bytes, .. } if bytes.is_empty() => {
                Err("magic probe bytes must not be empty".to_owned())
            }
            Self::Leading { prefix } if prefix.is_empty() => {
                Err("leading probe prefix must not be empty".to_owned())
            }
            Self::LinePrefix { prefix } if prefix.is_empty() => {
                Err("line_prefix probe prefix must not be empty".to_owned())
            }
            _ => Ok(()),
        }
    }
}

fn leading_text(content: &[u8]) -> Option<&str> {
    let text = std::str::from_utf8(content).ok()?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    Some(text.trim_start_matches(char::is_whitespace))
}

fn first_non_blank_line(content: &[u8]) -> Option<&str> {
    let text = std::str::from_utf8(content).ok()?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    for line in text.lines() {
        let trimmed = line.trim_start_matches(char::is_whitespace);
        if !trimmed.is_empty() {
            return Some(trimmed);
        }
    }
    None
}

/// A declarative document declaration. Instances are normalized by the
/// registry builder (extensions and media types lowercase; extensions have no
/// leading dot; media type parameters stripped; lists sorted and deduplicated).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocumentDeclaration {
    /// Stable declaration identifier (also the format name returned by
    /// lookup and used by an explicit `format` query).
    pub id: String,
    /// The format kind selected by this declaration.
    pub format: FormatKind,
    /// File extensions without the leading dot, lowercase.
    #[serde(default)]
    pub extensions: Vec<String>,
    /// Media types, lowercase with parameters stripped.
    #[serde(default)]
    pub media_types: Vec<String>,
    /// Content probes matched against raw bytes.
    #[serde(default)]
    pub probes: Vec<ContentProbe>,
    /// Model roots bound to this declaration.
    #[serde(default)]
    pub model_roots: Vec<String>,
    /// Precedence within one evidence tier. Higher values win; equal values
    /// among distinct declarations are an ambiguity error.
    #[serde(default)]
    pub priority: i32,
}

impl DocumentDeclaration {
    /// Start a declaration with an identifier and format kind.
    pub fn new(id: impl Into<String>, format: FormatKind) -> Self {
        Self {
            id: id.into(),
            format,
            extensions: Vec::new(),
            media_types: Vec::new(),
            probes: Vec::new(),
            model_roots: Vec::new(),
            priority: 0,
        }
    }

    /// Set the file extensions.
    pub fn with_extensions<I, S>(mut self, extensions: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.extensions = extensions.into_iter().map(Into::into).collect();
        self
    }

    /// Set the media types.
    pub fn with_media_types<I, S>(mut self, media_types: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.media_types = media_types.into_iter().map(Into::into).collect();
        self
    }

    /// Set the content probes.
    pub fn with_probes<I>(mut self, probes: I) -> Self
    where
        I: IntoIterator<Item = ContentProbe>,
    {
        self.probes = probes.into_iter().collect();
        self
    }

    /// Set the bound model roots.
    pub fn with_model_roots<I, S>(mut self, model_roots: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.model_roots = model_roots.into_iter().map(Into::into).collect();
        self
    }

    /// Set the within-tier priority.
    pub fn with_priority(mut self, priority: i32) -> Self {
        self.priority = priority;
        self
    }

    pub(crate) fn normalize(mut self) -> Result<Self, RegistryError> {
        let id = self.id.trim().to_owned();
        if id.is_empty() {
            return Err(RegistryError::InvalidDeclaration {
                id: String::new(),
                detail: "declaration id must not be empty".to_owned(),
            });
        }
        let mut extensions = Vec::with_capacity(self.extensions.len());
        for extension in &self.extensions {
            let normalized = normalize_extension(extension);
            if normalized.is_empty()
                || normalized
                    .chars()
                    .any(|ch| ch.is_whitespace() || ch == '/' || ch == '\\')
            {
                return Err(RegistryError::InvalidDeclaration {
                    id: id.clone(),
                    detail: format!("invalid extension {extension:?}"),
                });
            }
            extensions.push(normalized);
        }
        extensions.sort();
        extensions.dedup();

        let mut media_types = Vec::with_capacity(self.media_types.len());
        for media_type in &self.media_types {
            let normalized = normalize_media_type(media_type);
            let valid = match normalized.split_once('/') {
                Some((kind, subtype)) => {
                    !kind.is_empty()
                        && !subtype.is_empty()
                        && !normalized.chars().any(char::is_whitespace)
                }
                None => false,
            };
            if !valid {
                return Err(RegistryError::InvalidDeclaration {
                    id: id.clone(),
                    detail: format!("invalid media type {media_type:?}"),
                });
            }
            media_types.push(normalized);
        }
        media_types.sort();
        media_types.dedup();

        for probe in &self.probes {
            probe
                .validate()
                .map_err(|detail| RegistryError::InvalidDeclaration {
                    id: id.clone(),
                    detail,
                })?;
        }

        let mut model_roots = Vec::with_capacity(self.model_roots.len());
        for root in &self.model_roots {
            let trimmed = root.trim();
            if trimmed.is_empty() {
                return Err(RegistryError::InvalidDeclaration {
                    id: id.clone(),
                    detail: "model roots must not be empty".to_owned(),
                });
            }
            model_roots.push(trimmed.to_owned());
        }
        model_roots.sort();
        model_roots.dedup();

        self.id = id;
        self.extensions = extensions;
        self.media_types = media_types;
        self.model_roots = model_roots;
        Ok(self)
    }
}

/// A detection or parse query. Evidence is considered in the documented
/// precedence order: explicit declaration, media type, model root, extension,
/// content probe.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DocumentQuery {
    /// Explicit declaration identifier (highest precedence).
    pub format: Option<String>,
    /// A file path whose last extension supplies extension evidence.
    pub path: Option<String>,
    /// An explicit extension (takes precedence over the path extension).
    pub extension: Option<String>,
    /// A media type; parameters are stripped and case is normalized.
    pub media_type: Option<String>,
    /// A model root, explicit or derived from the XML root element.
    pub model_root: Option<String>,
    /// Raw document bytes for content-probe detection and parsing.
    pub content: Option<Vec<u8>>,
}

impl DocumentQuery {
    /// An empty query.
    pub fn new() -> Self {
        Self::default()
    }

    /// A query carrying a path.
    pub fn from_path(path: impl Into<String>) -> Self {
        Self::new().with_path(path)
    }

    /// Set the explicit declaration identifier.
    pub fn with_format(mut self, format: impl Into<String>) -> Self {
        self.format = Some(format.into());
        self
    }

    /// Set the path.
    pub fn with_path(mut self, path: impl Into<String>) -> Self {
        self.path = Some(path.into());
        self
    }

    /// Set an explicit extension.
    pub fn with_extension(mut self, extension: impl Into<String>) -> Self {
        self.extension = Some(extension.into());
        self
    }

    /// Set the media type.
    pub fn with_media_type(mut self, media_type: impl Into<String>) -> Self {
        self.media_type = Some(media_type.into());
        self
    }

    /// Set the model root.
    pub fn with_model_root(mut self, model_root: impl Into<String>) -> Self {
        self.model_root = Some(model_root.into());
        self
    }

    /// Set the raw content bytes.
    pub fn with_content(mut self, content: impl Into<Vec<u8>>) -> Self {
        self.content = Some(content.into());
        self
    }
}

/// The deterministic result of detection.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Detection {
    /// Selected declaration identifier.
    pub declaration: String,
    /// Format kind of the selected declaration.
    pub format: FormatKind,
    /// The evidence tier that decided the selection.
    pub matched_by: LookupKind,
    /// The normalized evidence value, or `None` for a content probe.
    pub matched_value: Option<String>,
    /// The bound model root selected from the declaration, or `None`.
    pub model_root: Option<String>,
}

/// Normalize a file extension: trim, strip leading dots, lowercase.
pub fn normalize_extension(extension: &str) -> String {
    extension
        .trim()
        .trim_start_matches('.')
        .to_ascii_lowercase()
}

/// Normalize a media type: strip parameters, trim, lowercase.
pub fn normalize_media_type(media_type: &str) -> String {
    media_type
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase()
}
