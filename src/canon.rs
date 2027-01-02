//! Rust-native canonical equivalence and canonical identities over `canon-rs`.
//!
//! This module is available with the optional `canon` feature. It is a thin
//! adapter over the [`canon_rs`] crate (the Rust port of the Ruby `canon`
//! contract) so lutaml-rs conformance and lens-law tests can use a Rust-native
//! oracle with no Ruby subprocess:
//!
//! * XML — inclusive Canonical XML 1.1, SHA-256 of the C14N form;
//! * JSON — RFC 8785 JSON Canonicalization Scheme (JCS) and its digest;
//! * YAML — Canon's deterministic key-sorted YAML form.
//!
//! lutaml-rs formats are mapped through [`Format`], and every failure is
//! reported as a [`CanonError`] carrying a lutaml-rs [`ErrorReason`] mapping
//! through [`CanonError::to_contract_error`].

use crate::contracts::{ContractError, ErrorReason};
use crate::plan::PlanFormat;
use std::fmt;
use std::str::FromStr;

pub use canon_rs::{
    CanonicalizeOptions, CompareOptions, ComparisonResult, DiffCode, DiffValue, Difference,
    Dimension, Profile,
};

/// Re-export of the underlying crate for callers that need its lower-level
/// value types (`JsonValue`, `YamlValue`, parsing helpers, and so on).
pub use canon_rs;

/// A format supported by the canonical-equivalence contract.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Format {
    /// XML — inclusive C14N 1.1.
    Xml,
    /// JSON — RFC 8785 JCS.
    Json,
    /// YAML — deterministic key-sorted YAML.
    Yaml,
    /// String — comparison-only plain-text format (no canonical form).
    String,
    /// HTML — HTML canonical form (attribute sort, whitespace
    /// normalization, block-element spacing; XHTML takes the XML branch).
    Html,
    /// HTML4 — HTML4 formatter/comparison flavour.
    Html4,
    /// HTML5 — HTML5 formatter/comparison flavour.
    Html5,
}

impl Format {
    /// Every canon-supported format in canonical order.
    pub const ALL: [Self; 7] = [
        Format::Xml,
        Format::Json,
        Format::Yaml,
        Format::String,
        Format::Html,
        Format::Html4,
        Format::Html5,
    ];

    /// Lowercase format name (`"xml"`, `"json"`, `"yaml"`, `"string"`,
    /// `"html"`, `"html4"`, `"html5"`).
    pub const fn as_str(self) -> &'static str {
        match self {
            Format::Xml => "xml",
            Format::Json => "json",
            Format::Yaml => "yaml",
            Format::String => "string",
            Format::Html => "html",
            Format::Html4 => "html4",
            Format::Html5 => "html5",
        }
    }

    /// Convert to the canon-rs format enum.
    pub const fn to_canon(self) -> canon_rs::Format {
        match self {
            Format::Xml => canon_rs::Format::Xml,
            Format::Json => canon_rs::Format::Json,
            Format::Yaml => canon_rs::Format::Yaml,
            Format::String => canon_rs::Format::String,
            Format::Html => canon_rs::Format::Html,
            Format::Html4 => canon_rs::Format::Html4,
            Format::Html5 => canon_rs::Format::Html5,
        }
    }

    /// Convert from the canon-rs format enum; `None` when canon-rs reports a
    /// format outside the lutaml-rs `Format` surface (TOML).
    pub const fn from_canon(format: canon_rs::Format) -> Option<Self> {
        match format {
            canon_rs::Format::Xml => Some(Format::Xml),
            canon_rs::Format::Json => Some(Format::Json),
            canon_rs::Format::Yaml => Some(Format::Yaml),
            canon_rs::Format::String => Some(Format::String),
            canon_rs::Format::Html => Some(Format::Html),
            canon_rs::Format::Html4 => Some(Format::Html4),
            canon_rs::Format::Html5 => Some(Format::Html5),
            canon_rs::Format::Toml => None,
        }
    }

    /// Parse a format name (`"xml"`, `"json"`, `"yaml"`/`"yml"`,
    /// `"string"`, `"html"`, `"html4"`, `"html5"`), ignoring case.
    pub fn from_name(name: &str) -> Result<Self, CanonError> {
        match name.to_ascii_lowercase().as_str() {
            "xml" => Ok(Format::Xml),
            "json" => Ok(Format::Json),
            "yaml" | "yml" => Ok(Format::Yaml),
            "string" => Ok(Format::String),
            "html" => Ok(Format::Html),
            "html4" => Ok(Format::Html4),
            "html5" => Ok(Format::Html5),
            other => Err(CanonError::new(
                CanonErrorKind::UnsupportedFormat,
                None,
                format!("unsupported canonical format: {other}"),
            )),
        }
    }

    /// Map a compiled-plan format to a `Format`. TOML and Hash are outside the
    /// canon `Format` surface.
    pub const fn from_plan_format(format: PlanFormat) -> Option<Self> {
        match format {
            PlanFormat::Xml => Some(Format::Xml),
            PlanFormat::Json => Some(Format::Json),
            PlanFormat::Yaml => Some(Format::Yaml),
            PlanFormat::Toml | PlanFormat::Hash | PlanFormat::Jsonl | PlanFormat::Yamls => None,
        }
    }

    /// Map an executable LML model format to a `Format`. TOML is outside the
    /// canon `Format` surface.
    #[cfg(feature = "generator")]
    pub const fn from_model_format(format: crate::lml::ModelFormat) -> Option<Self> {
        match format {
            crate::lml::ModelFormat::Xml => Some(Format::Xml),
            crate::lml::ModelFormat::Json => Some(Format::Json),
            crate::lml::ModelFormat::Yaml => Some(Format::Yaml),
            crate::lml::ModelFormat::Toml => None,
        }
    }
}

impl fmt::Display for Format {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl From<Format> for canon_rs::Format {
    fn from(format: Format) -> Self {
        format.to_canon()
    }
}

impl TryFrom<canon_rs::Format> for Format {
    type Error = CanonError;

    fn try_from(format: canon_rs::Format) -> Result<Self, Self::Error> {
        Format::from_canon(format).ok_or_else(|| {
            CanonError::new(
                CanonErrorKind::UnsupportedFormat,
                None,
                format!(
                    "canon format {} has no lutaml canonical format",
                    format.as_str()
                ),
            )
        })
    }
}

impl FromStr for Format {
    type Err = CanonError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Format::from_name(value)
    }
}

impl TryFrom<PlanFormat> for Format {
    type Error = CanonError;

    fn try_from(format: PlanFormat) -> Result<Self, Self::Error> {
        Format::from_plan_format(format).ok_or_else(|| {
            CanonError::new(
                CanonErrorKind::UnsupportedFormat,
                None,
                format!("plan format {} has no canonical-equivalence format", format),
            )
        })
    }
}

/// Parse a canon match profile name (`"default"`, `"strict"`, `"rendered"`,
/// `"spec_friendly"`, `"content_only"`), accepting `-` in place of `_`.
pub fn parse_profile(name: &str) -> Result<Profile, CanonError> {
    match name.trim().to_ascii_lowercase().replace('-', "_").as_str() {
        "default" => Ok(Profile::Default),
        "strict" => Ok(Profile::Strict),
        "rendered" => Ok(Profile::Rendered),
        "spec_friendly" => Ok(Profile::SpecFriendly),
        "content_only" => Ok(Profile::ContentOnly),
        "html4" => Ok(Profile::Html4),
        "html5" => Ok(Profile::Html5),
        other => Err(CanonError::new(
            CanonErrorKind::UnsupportedProfile,
            None,
            format!("unsupported canonical profile: {other}"),
        )),
    }
}

/// Classification of a canonical-equivalence failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CanonErrorKind {
    /// The input could not be parsed in the selected format.
    Parse,
    /// The input parsed but canonicalization or comparison refused it.
    Refusal,
    /// The format has no canon-rs counterpart (for example TOML or Hash).
    UnsupportedFormat,
    /// The requested match profile does not apply to the format.
    UnsupportedProfile,
    /// The two compared documents declared incompatible formats.
    FormatMismatch,
}

/// A canonical-equivalence failure in lutaml-rs error shape.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CanonError {
    pub kind: CanonErrorKind,
    pub format: Option<Format>,
    pub detail: String,
}

impl CanonError {
    fn new(kind: CanonErrorKind, format: Option<Format>, detail: impl Into<String>) -> Self {
        Self {
            kind,
            format,
            detail: detail.into(),
        }
    }

    /// The `ErrorReason` this failure maps to in the shared contract error
    /// vocabulary.
    pub fn reason(&self) -> ErrorReason {
        match self.kind {
            CanonErrorKind::Parse | CanonErrorKind::Refusal => ErrorReason::InvalidDocument,
            CanonErrorKind::UnsupportedFormat
            | CanonErrorKind::UnsupportedProfile
            | CanonErrorKind::FormatMismatch => ErrorReason::UnsupportedFormat,
        }
    }

    /// Convert into the shared contract error.
    pub fn to_contract_error(&self) -> Box<ContractError> {
        Box::new(ContractError {
            reason: self.reason(),
            model_id: None,
            attribute: None,
            format: self.format.map(|format| format.as_str().to_owned()),
            rule: None,
            location: "/canon".into(),
            klass: None,
            detail: Some(self.detail.clone()),
        })
    }
}

impl From<canon_rs::Error> for CanonError {
    fn from(error: canon_rs::Error) -> Self {
        let kind = match &error {
            canon_rs::Error::XmlParse(_)
            | canon_rs::Error::HtmlParse(_)
            | canon_rs::Error::JsonParse(_)
            | canon_rs::Error::YamlParse(_)
            | canon_rs::Error::TomlParse(_)
            | canon_rs::Error::JsonlParse { .. }
            | canon_rs::Error::CborParse(_)
            | canon_rs::Error::NQuadsParse(_) => CanonErrorKind::Parse,
            canon_rs::Error::C14n(_)
            | canon_rs::Error::XmlRelativeNamespaceUri(_)
            | canon_rs::Error::JsonDuplicateKey(_)
            | canon_rs::Error::JsonNumberOutOfRange(_)
            | canon_rs::Error::JcsNonFiniteNumber
            | canon_rs::Error::JcsIntegerOutOfRange(_)
            | canon_rs::Error::JcsInvalidUtf16(_)
            | canon_rs::Error::YamlUnsupported(_)
            | canon_rs::Error::CborDuplicateKey(_)
            | canon_rs::Error::CborNotDeterministic(_)
            | canon_rs::Error::CborEncode(_)
            | canon_rs::Error::Rdfc(_)
            | canon_rs::Error::JsonLd(_)
            | canon_rs::Error::JsonLdRemoteContext(_)
            | canon_rs::Error::CborLd { .. }
            | canon_rs::Error::Cose { .. }
            | canon_rs::Error::DataIntegrity { .. }
            | canon_rs::Error::AgentPayloadSigning { .. }
            | canon_rs::Error::Io(_)
            | canon_rs::Error::PatchError { .. }
            | canon_rs::Error::PatchUnrepresentable(_)
            | canon_rs::Error::SizeLimitExceeded { .. } => CanonErrorKind::Refusal,
            canon_rs::Error::UnsupportedFormat(_)
            | canon_rs::Error::UnsupportedPatchFormat(_)
            | canon_rs::Error::UnsupportedMergeFormat(_) => CanonErrorKind::UnsupportedFormat,
            canon_rs::Error::UnsupportedProfile { .. } => CanonErrorKind::UnsupportedProfile,
            canon_rs::Error::CompareFormatMismatch { .. } => CanonErrorKind::FormatMismatch,
        };
        CanonError::new(kind, None, error.to_string())
    }
}

impl From<CanonError> for Box<ContractError> {
    fn from(error: CanonError) -> Self {
        error.to_contract_error()
    }
}

impl fmt::Display for CanonError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.format {
            Some(format) => write!(
                f,
                "canon {} ({format}): {}",
                kind_name(self.kind),
                self.detail
            ),
            None => write!(f, "canon {}: {}", kind_name(self.kind), self.detail),
        }
    }
}

impl std::error::Error for CanonError {}

fn kind_name(kind: CanonErrorKind) -> &'static str {
    match kind {
        CanonErrorKind::Parse => "parse",
        CanonErrorKind::Refusal => "refusal",
        CanonErrorKind::UnsupportedFormat => "unsupported format",
        CanonErrorKind::UnsupportedProfile => "unsupported profile",
        CanonErrorKind::FormatMismatch => "format mismatch",
    }
}

fn mapped(format: Format, error: canon_rs::Error) -> CanonError {
    let mut mapped = CanonError::from(error);
    if mapped.format.is_none() {
        mapped.format = Some(format);
    }
    mapped
}

/// Result alias for canonical-equivalence operations.
pub type CanonResult<T> = Result<T, CanonError>;

/// Returns the canonical form of `input` in `format`.
pub fn canonical_form(format: Format, input: &str) -> CanonResult<String> {
    canon_rs::canonical_form(format.to_canon(), input).map_err(|error| mapped(format, error))
}

/// Returns the canonical form of `input` with explicit options (for XML,
/// `with_comments` retains comment nodes).
pub fn canonical_form_with(
    format: Format,
    input: &str,
    options: &CanonicalizeOptions,
) -> CanonResult<String> {
    canon_rs::canonical_form_with(format.to_canon(), input, options)
        .map_err(|error| mapped(format, error))
}

/// Returns the canonical form as UTF-8 bytes.
pub fn canonical_bytes(format: Format, input: &str) -> CanonResult<Vec<u8>> {
    canon_rs::canonical_bytes(format.to_canon(), input).map_err(|error| mapped(format, error))
}

/// Lowercase SHA-256 hex digest of the canonical form.
///
/// For JSON this is the digest of the RFC 8785 JCS form; see
/// [`ruby_canonical_digest`] for Ruby `Canon.digest` parity (XML and YAML
/// agree between the two).
pub fn canonical_digest(format: Format, input: &str) -> CanonResult<String> {
    canon_rs::canonical_digest(format.to_canon(), input).map_err(|error| mapped(format, error))
}

/// Ruby `Canon.format(content, format)` parity for `format`.
pub fn ruby_canonical_form(format: Format, input: &str) -> CanonResult<String> {
    canon_rs::ruby_canonical_form(format.to_canon(), input).map_err(|error| mapped(format, error))
}

/// Ruby `Canon.digest(content, format)` parity for `format`.
pub fn ruby_canonical_digest(format: Format, input: &str) -> CanonResult<String> {
    canon_rs::ruby_canonical_digest(format.to_canon(), input).map_err(|error| mapped(format, error))
}

/// True when `first` and `second` are canonically equivalent under the
/// format's default profile.
pub fn equivalent(format: Format, first: &str, second: &str) -> CanonResult<bool> {
    canon_rs::equivalent(format.to_canon(), first, second).map_err(|error| mapped(format, error))
}

/// True when `first` and `second` are canonically equivalent under `profile`.
pub fn equivalent_with_profile(
    format: Format,
    first: &str,
    second: &str,
    profile: Profile,
) -> CanonResult<bool> {
    canon_rs::equivalent_with_profile(format.to_canon(), first, second, profile)
        .map_err(|error| mapped(format, error))
}

/// True when `first` and `second` are canonically equivalent under `options`.
pub fn equivalent_with_options(
    format: Format,
    first: &str,
    second: &str,
    options: &CompareOptions,
) -> CanonResult<bool> {
    canon_rs::equivalent_with_options(format.to_canon(), first, second, options)
        .map_err(|error| mapped(format, error))
}

/// Structured comparison under the format's default profile.
pub fn diff(format: Format, first: &str, second: &str) -> CanonResult<ComparisonResult> {
    canon_rs::diff(format.to_canon(), first, second).map_err(|error| mapped(format, error))
}

/// Structured comparison under `profile`.
pub fn diff_with_profile(
    format: Format,
    first: &str,
    second: &str,
    profile: Profile,
) -> CanonResult<ComparisonResult> {
    canon_rs::diff_with_profile(format.to_canon(), first, second, profile)
        .map_err(|error| mapped(format, error))
}

/// Structured comparison under `options`.
pub fn diff_with_options(
    format: Format,
    first: &str,
    second: &str,
    options: &CompareOptions,
) -> CanonResult<ComparisonResult> {
    canon_rs::diff_with_options(format.to_canon(), first, second, options)
        .map_err(|error| mapped(format, error))
}

/// Structured comparison of two documents with explicit formats; mismatched
/// formats fail with [`CanonErrorKind::FormatMismatch`].
pub fn compare(
    format_a: Format,
    first: &str,
    format_b: Format,
    second: &str,
    options: &CompareOptions,
) -> CanonResult<ComparisonResult> {
    canon_rs::compare(
        format_a.to_canon(),
        first,
        format_b.to_canon(),
        second,
        options,
    )
    .map_err(|error| {
        let mut mapped = CanonError::from(error);
        mapped.format = Some(format_a);
        mapped
    })
}

/// Render a comparison result as the shared binding JSON object:
/// `{format, profile, equivalent, differences: [{path, dimension, code,
/// reason, normative}]}`.
pub fn comparison_json(result: &ComparisonResult) -> CanonResult<String> {
    let differences: Vec<serde_json::Value> = result
        .differences
        .iter()
        .map(|difference| {
            serde_json::json!({
                "path": difference.path.clone(),
                "dimension": difference.dimension.as_str(),
                "code": difference.code.as_str(),
                "reason": difference.reason.clone(),
                "normative": difference.normative,
            })
        })
        .collect();
    serde_json::to_string(&serde_json::json!({
        "format": result.format.as_str(),
        "profile": result.profile.as_str(),
        "equivalent": result.equivalent,
        "differences": differences,
    }))
    .map_err(|error| CanonError::new(CanonErrorKind::Refusal, None, error.to_string()))
}

/// Structured diff rendered as the shared binding JSON object. `None` selects
/// the format's default profile.
pub fn diff_json(
    format: Format,
    first: &str,
    second: &str,
    profile: Option<Profile>,
) -> CanonResult<String> {
    let result = match profile {
        Some(profile) => diff_with_profile(format, first, second, profile)?,
        None => diff(format, first, second)?,
    };
    comparison_json(&result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_and_profile_mapping_round_trips() {
        for format in Format::ALL {
            assert_eq!(Format::from_name(format.as_str()).unwrap(), format);
            assert_eq!(Format::from_canon(format.to_canon()), Some(format));
            assert_eq!(
                Format::try_from(format.to_canon()).unwrap(),
                format,
                "{format}"
            );
            let canon: canon_rs::Format = format.into();
            assert_eq!(canon.as_str(), format.as_str());
        }
        assert_eq!(Format::from_name("yml").unwrap(), Format::Yaml);
        assert_eq!(
            Format::from_name("toml").unwrap_err().kind,
            CanonErrorKind::UnsupportedFormat
        );
        assert_eq!(Format::from_plan_format(PlanFormat::Xml), Some(Format::Xml));
        assert_eq!(Format::from_plan_format(PlanFormat::Toml), None);
        assert_eq!(
            parse_profile("spec-friendly").unwrap(),
            Profile::SpecFriendly
        );
        assert_eq!(parse_profile("CONTENT_ONLY").unwrap(), Profile::ContentOnly);
        assert_eq!(
            parse_profile("nope").unwrap_err().kind,
            CanonErrorKind::UnsupportedProfile
        );
    }

    #[test]
    fn error_mapping_carries_reason_and_format() {
        let error = canonical_form(Format::Json, "{").unwrap_err();
        assert_eq!(error.kind, CanonErrorKind::Parse);
        assert_eq!(error.format, Some(Format::Json));
        assert_eq!(error.reason(), ErrorReason::InvalidDocument);
        let contract = error.to_contract_error();
        assert_eq!(contract.reason, ErrorReason::InvalidDocument);
        assert_eq!(contract.format.as_deref(), Some("json"));
        assert_eq!(contract.location, "/canon");

        let unsupported =
            diff_with_profile(Format::Json, r#"{"a":1}"#, r#"{"a":2}"#, Profile::Rendered)
                .unwrap_err();
        assert_eq!(unsupported.kind, CanonErrorKind::UnsupportedProfile);
        assert_eq!(unsupported.reason(), ErrorReason::UnsupportedFormat);
    }
}
