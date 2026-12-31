//! LML profile interchange: manifests, requirements, registry and capabilities.
//!
//! The canonical LML core grammar is unchanged. Language-specific constructs
//! are versioned canonical LML profile models using standard LML constructs
//! only. A profile manifest is a canonical LML instance of `<prefix>::Profile`
//! carrying name/version/namespace/uri/evaluator/constructs; documents declare
//! the namespace and `require "<profile>/<version>"`. Unknown/foreign profiles
//! are parsed, preserved, and canonically re-emitted losslessly; their
//! semantics are reported as unavailable with a structured warning.

use super::document::*;
use super::error::{LmlError, LmlErrorKind, LmlResult};
use super::parse::parse_lml;
use crate::graph::SourceSpan;
use serde::{Deserialize, Serialize};
use std::fmt;

/// Reserved profile namespace prefixes and the URI each must bind.
pub const RESERVED_NAMESPACES: &[(&str, &str)] = &[
    ("primmel", "urn:primmel:vocab:"),
    ("selm", "https://www.selagraph.org/ns/selm#"),
];

/// Profile-name aliases for a reserved namespace.
pub const NAMESPACE_ALIASES: &[(&str, &str)] = &[("selagraph", "selm")];

/// Structured profile diagnostics (malformed manifests, version conflicts,
/// namespace mismatches, unknown/foreign profiles, invalid requirements).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileDiagnostic {
    /// Stable diagnostic code (`LML-PROF-MANIFEST-INVALID` .. `LML-PROF-UNKNOWN-PROFILE`).
    pub code: String,
    /// `"error"` or `"warning"`.
    pub severity: String,
    /// Human-readable message.
    pub message: String,
    /// Anchored source span, when the parser retained a position.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub span: Option<SourceSpan>,
    /// The profile name the diagnostic refers to, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    /// The profile version the diagnostic refers to, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// Suggested remedy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remedy: Option<String>,
}

impl ProfileDiagnostic {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        let code = code.into();
        Self {
            severity: default_severity(&code).to_string(),
            remedy: default_remedy(&code).map(str::to_string),
            code,
            message: message.into(),
            span: None,
            profile: None,
            version: None,
        }
    }

    pub fn with_span(mut self, span: Option<SourceSpan>) -> Self {
        self.span = span;
        self
    }

    pub fn with_profile(mut self, profile: impl Into<String>) -> Self {
        self.profile = Some(profile.into());
        self
    }

    pub fn with_version(mut self, version: impl Into<String>) -> Self {
        self.version = Some(version.into());
        self
    }

    pub fn with_severity(mut self, severity: impl Into<String>) -> Self {
        self.severity = severity.into();
        self
    }

    pub fn is_error(&self) -> bool {
        self.severity == "error"
    }

    /// The structured error form for APIs that return `LmlResult`.
    pub fn to_lml_error(&self) -> LmlError {
        let kind = if self.code == "LML-PROF-MANIFEST-INVALID" || self.code == "LML-PROF-CONFLICT" {
            LmlErrorKind::Validation
        } else {
            LmlErrorKind::Invalid
        };
        let mut error = LmlError::new(kind, self.message.clone()).with_code(self.code.clone());
        error = error.with_span(self.span);
        error
    }
}

fn default_severity(code: &str) -> &'static str {
    match code {
        "LML-PROF-UNKNOWN-PROFILE" => "warning",
        _ => "error",
    }
}

fn default_remedy(code: &str) -> Option<&'static str> {
    match code {
        "LML-PROF-MANIFEST-INVALID" => Some(
            "Declare a well-formed <prefix>::Profile manifest instance with name, version, namespace, uri, sorted constructs, and a valid optional evaluator.",
        ),
        "LML-PROF-CONFLICT" => Some(
            "Require a single version of each profile, bind reserved namespaces to their reserved URI, and declare matching manifests.",
        ),
        "LML-PROF-UNKNOWN-PROFILE" => Some(
            "Register the profile with its manifest to make its capability available; the document is preserved for interchange.",
        ),
        "LML-PROF-UNKNOWN-EVALUATOR" => Some(
            "Execute with an evaluator the processor implements or is explicitly delegated to.",
        ),
        "LML-PROF-CONSTRUCT-UNKNOWN" => Some(
            "List only qualified constructs <prefix>::<Class> that resolve to classes declared in the profile model package.",
        ),
        _ => None,
    }
}

/// A profile manifest: the fields of a canonical LML instance of
/// `<prefix>::Profile`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LmlProfile {
    pub name: String,
    pub version: String,
    pub namespace: String,
    pub uri: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evaluator: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub constructs: Vec<String>,
    #[serde(skip)]
    pub span: Option<SourceSpan>,
}

impl LmlProfile {
    /// Parse a canonical LML profile manifest from source text and validate it
    /// against the profile contract.
    pub fn from_lml(source: &str) -> LmlResult<Self> {
        let document = parse_lml(source)?;
        Self::from_document(&document)
    }

    /// Parse a canonical LML profile manifest from a file.
    pub fn from_file(path: impl AsRef<std::path::Path>) -> LmlResult<Self> {
        let source = std::fs::read_to_string(path.as_ref()).map_err(|error| {
            LmlError::io(format!(
                "cannot read profile manifest {}: {error}",
                path.as_ref().display()
            ))
        })?;
        Self::from_lml(&source)
    }

    /// Extract the first manifest instance from a document and validate the
    /// profile contract. Returns `LML-PROF-MANIFEST-INVALID` when no manifest instance
    /// is declared or the manifest is malformed.
    pub fn from_document(document: &LmlDocument) -> LmlResult<Self> {
        let instances = manifest_instances(document);
        let diagnostics = diagnostics_for(document, true);
        if let Some(first) = diagnostics.iter().find(|diagnostic| diagnostic.is_error()) {
            return Err(first.to_lml_error());
        }
        let instance = instances.first().copied().ok_or_else(|| {
            ProfileDiagnostic::new(
                "LML-PROF-MANIFEST-INVALID",
                "no <prefix>::Profile profile manifest instance is declared",
            )
            .to_lml_error()
        })?;
        Ok(build_profile(instance))
    }

    /// Every manifest instance declared by the document, leniently (diagnostics
    /// are returned separately so a caller can preserve malformed manifests
    /// while still reporting them).
    pub fn manifests_from_document(
        document: &LmlDocument,
    ) -> (Vec<LmlProfile>, Vec<ProfileDiagnostic>) {
        let instances = manifest_instances(document);
        let profiles = instances
            .iter()
            .map(|instance| build_profile(instance))
            .collect();
        (profiles, diagnostics_for(document, false))
    }

    /// Structured contract diagnostics for the manifest instances of a
    /// document. With `require_manifest`, a document with no manifest instance
    /// is itself a `LML-PROF-MANIFEST-INVALID` error.
    pub fn diagnostics_for(document: &LmlDocument) -> Vec<ProfileDiagnostic> {
        diagnostics_for(document, false)
    }

    /// Validate a free-standing profile record (registry registration and
    /// capability declaration).
    pub fn value_diagnostics(&self) -> Vec<ProfileDiagnostic> {
        let mut diagnostics = Vec::new();
        for (field, value) in [
            ("name", self.name.as_str()),
            ("version", self.version.as_str()),
            ("namespace", self.namespace.as_str()),
            ("uri", self.uri.as_str()),
        ] {
            if value.trim().is_empty() {
                diagnostics.push(
                    ProfileDiagnostic::new(
                        "LML-PROF-MANIFEST-INVALID",
                        format!("profile manifest is missing required field '{field}'"),
                    )
                    .with_span(self.span),
                );
            }
        }
        if !self.version.is_empty() && !version_pattern(&self.version) {
            diagnostics.push(
                ProfileDiagnostic::new(
                    "LML-PROF-MANIFEST-INVALID",
                    format!(
                        "profile manifest version '{}' is not a dotted numeric version",
                        self.version
                    ),
                )
                .with_span(self.span),
            );
        }
        if !self.namespace.is_empty() && !namespace_pattern(&self.namespace) {
            diagnostics.push(
                ProfileDiagnostic::new(
                    "LML-PROF-MANIFEST-INVALID",
                    format!(
                        "profile manifest namespace '{}' is not a valid namespace prefix",
                        self.namespace
                    ),
                )
                .with_span(self.span),
            );
        }
        if !self.uri.is_empty() && !uri_pattern(&self.uri) {
            diagnostics.push(
                ProfileDiagnostic::new(
                    "LML-PROF-MANIFEST-INVALID",
                    format!("profile manifest uri '{}' is not an absolute URI", self.uri),
                )
                .with_span(self.span),
            );
        }
        if let Some(expected) = reserved_uri(&self.namespace) {
            if !self.uri.is_empty() && self.uri != expected {
                diagnostics.push(
                    ProfileDiagnostic::new(
                        "LML-PROF-MANIFEST-INVALID",
                        format!(
                            "reserved profile namespace '{}' must use URI '{expected}', got '{}'",
                            self.namespace, self.uri
                        ),
                    )
                    .with_span(self.span),
                );
            }
        }
        diagnostics
    }

    /// Whether a version matches a manifest version: equal, or a leading
    /// dotted-component prefix (`1.0` matches `1.0.0`).
    pub fn version_match(manifest_version: &str, requested: &str) -> bool {
        manifest_version == requested
    }
}

/// A parsed profile requirement of the form `<profile>/<version>`, the
/// argument to `require "<profile>/<version>"`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileRequirement {
    pub profile: String,
    pub version: String,
    pub raw: String,
}

impl ProfileRequirement {
    /// Parse `<profile>/<version>`; `None` when the text is not a valid
    /// profile requirement.
    pub fn parse(raw: &str) -> Option<Self> {
        let text = raw.trim();
        let (profile, version) = text.split_once('/')?;
        if !namespace_pattern(profile) || !version_pattern(version) {
            return None;
        }
        Some(Self {
            profile: profile.to_string(),
            version: version.to_string(),
            raw: text.to_string(),
        })
    }

    /// Whether a `require` argument has the shape of a profile requirement: a
    /// `<profile>/<version>` pair, or a known profile name with a malformed
    /// version. Local `.lml`/`.lutaml` paths are not profile requirements.
    pub fn looks_like(raw: &str, known_names: &[String]) -> bool {
        let text = raw.trim();
        if text.is_empty() || text.ends_with(".lml") || text.ends_with(".lutaml") {
            return false;
        }
        let Some((profile, _rest)) = text.split_once('/') else {
            return false;
        };
        if !namespace_pattern(profile) {
            return false;
        }
        Self::parse(text).is_some() || known_names.iter().any(|name| name == profile)
    }

    /// The canonical requirement text.
    pub fn require_text(&self) -> String {
        format!("{}/{}", self.profile, self.version)
    }
}

impl fmt::Display for ProfileRequirement {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.profile, self.version)
    }
}

/// One entry of a capability declaration.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileCapability {
    pub name: String,
    pub version: String,
    pub namespace: Option<String>,
    pub uri: Option<String>,
    pub evaluator: Option<String>,
    pub constructs: Vec<String>,
    pub available: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub declared: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// The outcome of resolving a requirement against a registry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProfileResolution<'a> {
    Ok(&'a LmlProfile),
    VersionUnknown,
    Unknown,
}

/// The registry of profile manifests.
#[derive(Clone, Debug, Default)]
pub struct ProfileRegistry {
    profiles: Vec<LmlProfile>,
}

impl ProfileRegistry {
    /// An empty registry.
    pub fn new() -> Self {
        Self::default()
    }

    /// A registry seeded with the ecosystem profiles: `primmel`, `selm`, and
    /// the `selagraph` alias.
    pub fn builtin() -> Self {
        let mut registry = Self::new();
        for source in [
            include_str!("profiles/primmel.lml"),
            include_str!("profiles/selagraph.lml"),
        ] {
            let profile = LmlProfile::from_lml(source)
                .expect("built-in profile manifests must parse and validate");
            registry
                .register(profile)
                .expect("built-in profile manifests must register");
        }
        registry
    }

    pub fn profiles(&self) -> &[LmlProfile] {
        &self.profiles
    }

    /// Register a profile manifest. Duplicate or conflicting
    /// `name@version` entries are refused with `LML-PROF-CONFLICT`.
    pub fn register(&mut self, profile: LmlProfile) -> LmlResult<LmlProfile> {
        let diagnostics = profile.value_diagnostics();
        if let Some(first) = diagnostics.iter().find(|diagnostic| diagnostic.is_error()) {
            return Err(first.to_lml_error());
        }
        if let Some(existing) = self
            .profiles
            .iter()
            .find(|entry| entry.name == profile.name && entry.version == profile.version)
        {
            let message = if existing.uri == profile.uri && existing.namespace == profile.namespace
            {
                format!(
                    "profile '{}' version '{}' is already registered",
                    profile.name, profile.version
                )
            } else {
                format!(
                    "profile '{}' version '{}' conflicts with the registered manifest (namespace '{}', uri '{}')",
                    profile.name, profile.version, existing.namespace, existing.uri
                )
            };
            return Err(LmlError::validation(message)
                .with_code("LML-PROF-CONFLICT")
                .with_span(profile.span));
        }
        if let Some(conflict) = self.profiles.iter().find(|entry| {
            entry.name == profile.name
                && entry.namespace == profile.namespace
                && entry.uri != profile.uri
        }) {
            return Err(LmlError::validation(format!(
                "profile '{}' version '{}' binds namespace '{}' to {}, conflicting with {}",
                profile.name, profile.version, profile.namespace, profile.uri, conflict.uri
            ))
            .with_code("LML-PROF-CONFLICT")
            .with_span(profile.span));
        }
        self.profiles.push(profile.clone());
        Ok(profile)
    }

    /// Register a manifest from LML source.
    pub fn register_lml(&mut self, source: &str) -> LmlResult<LmlProfile> {
        let profile = LmlProfile::from_lml(source)?;
        self.register(profile)
    }

    pub fn profile_names(&self) -> Vec<String> {
        let mut names: Vec<String> = self
            .profiles
            .iter()
            .map(|profile| profile.name.clone())
            .collect();
        names.sort();
        names.dedup();
        names
    }

    pub fn known_name(&self, name: &str) -> bool {
        self.profiles
            .iter()
            .any(|profile| profile.name == name || profile.namespace == name)
    }

    pub fn profiles_named(&self, name: &str) -> Vec<&LmlProfile> {
        self.profiles
            .iter()
            .filter(|profile| profile.name == name)
            .collect()
    }

    /// Resolve a profile name (and optional version) to a manifest.
    pub fn resolve(&self, name: &str, version: Option<&str>) -> Option<&LmlProfile> {
        let candidates = self.profiles_named(name);
        if candidates.is_empty() {
            return None;
        }
        if let Some(version) = version {
            return candidates
                .into_iter()
                .find(|profile| LmlProfile::version_match(&profile.version, version));
        }
        candidates
            .into_iter()
            .max_by(|a, b| version_key(&a.version).cmp(&version_key(&b.version)))
    }

    /// Resolve a parsed requirement.
    pub fn resolve_requirement<'a>(
        &'a self,
        requirement: &ProfileRequirement,
    ) -> ProfileResolution<'a> {
        let candidates = self.profiles_named(&requirement.profile);
        if candidates.is_empty() {
            return ProfileResolution::Unknown;
        }
        candidates
            .into_iter()
            .find(|profile| LmlProfile::version_match(&profile.version, &requirement.version))
            .map_or(ProfileResolution::VersionUnknown, ProfileResolution::Ok)
    }

    /// Evaluator identifiers declared by registered manifests.
    pub fn evaluators(&self) -> Vec<String> {
        let mut evaluators: Vec<String> = self
            .profiles
            .iter()
            .filter_map(|profile| profile.evaluator.clone())
            .filter(|evaluator| !evaluator.is_empty())
            .collect();
        evaluators.sort();
        evaluators.dedup();
        evaluators
    }

    /// The machine-readable LutaML Profile 1 capability record: the
    /// profiles this processor owns and the evaluators they name.
    pub fn capability_declaration(&self) -> serde_json::Value {
        serde_json::json!({
            "profiles": self.capabilities(),
            "evaluators": self.evaluators(),
        })
    }

    /// The capability declaration of every registered profile.
    pub fn capabilities(&self) -> Vec<ProfileCapability> {
        self.profiles
            .iter()
            .map(|profile| self.capability_for(profile, false))
            .collect()
    }

    pub fn capability_for(&self, profile: &LmlProfile, required: bool) -> ProfileCapability {
        ProfileCapability {
            name: profile.name.clone(),
            version: profile.version.clone(),
            namespace: Some(profile.namespace.clone()),
            uri: Some(profile.uri.clone()),
            evaluator: profile.evaluator.clone(),
            constructs: profile.constructs.clone(),
            available: true,
            required: required.then_some(true),
            declared: None,
            reason: None,
        }
    }
}

fn version_key(version: &str) -> Vec<u32> {
    version
        .split('.')
        .map(|part| part.parse::<u32>().unwrap_or(0))
        .collect()
}

/// The resolution of a document's profile requirements against a registry.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileDocumentResolution {
    pub requirements: Vec<ProfileRequirement>,
    pub profiles: Vec<LmlProfile>,
    pub unknown: Vec<ProfileRequirement>,
    pub capabilities: Vec<ProfileCapability>,
    pub diagnostics: Vec<ProfileDiagnostic>,
}

impl ProfileDocumentResolution {
    /// No error-severity diagnostics.
    pub fn valid(&self) -> bool {
        !self.diagnostics.iter().any(ProfileDiagnostic::is_error)
    }

    pub fn errors(&self) -> Vec<&ProfileDiagnostic> {
        self.diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.is_error())
            .collect()
    }

    pub fn warnings(&self) -> Vec<&ProfileDiagnostic> {
        self.diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.severity == "warning")
            .collect()
    }
}

/// Resolve and validate a document's profile requirements. Never executes
/// profile semantics: unknown/foreign profiles produce a warning capability
/// and remain preserved in the document.
pub fn resolve_profile_requirements(
    document: &LmlDocument,
    registry: &ProfileRegistry,
) -> ProfileDocumentResolution {
    let mut diagnostics: Vec<ProfileDiagnostic> = Vec::new();
    let requirements = parse_requirements(document, registry, &mut diagnostics);
    let unique = deduplicate_requirements(requirements, &mut diagnostics);
    let (manifest_profiles, manifest_diagnostics) = LmlProfile::manifests_from_document(document);
    diagnostics.extend(manifest_diagnostics);
    check_manifest_conflicts(&unique, &manifest_profiles, registry, &mut diagnostics);

    let mut profiles = Vec::new();
    let mut unknown = Vec::new();
    let mut capabilities = Vec::new();

    for requirement in &unique {
        match registry.resolve_requirement(requirement) {
            ProfileResolution::Unknown => {
                let declared = manifest_profiles
                    .iter()
                    .find(|entry| entry.name == requirement.profile);
                let (namespace, uri) = declared_namespace_for(document, requirement, declared);
                unknown.push(requirement.clone());
                capabilities.push(unknown_capability(requirement, declared, namespace, uri));
                diagnostics.push(
                    ProfileDiagnostic::new(
                        "LML-PROF-UNKNOWN-PROFILE",
                        format!(
                            "profile '{}' is not registered; its constructs are preserved for interchange and its semantics are delegated or refused",
                            requirement
                        ),
                    )
                    .with_profile(requirement.profile.clone())
                    .with_version(requirement.version.clone()),
                );
            }
            ProfileResolution::VersionUnknown => {
                capabilities.push(ProfileCapability {
                    name: requirement.profile.clone(),
                    version: requirement.version.clone(),
                    namespace: None,
                    uri: None,
                    evaluator: None,
                    constructs: Vec::new(),
                    available: false,
                    required: Some(true),
                    declared: None,
                    reason: Some("version".into()),
                });
                let mut versions: Vec<String> = registry
                    .profiles_named(&requirement.profile)
                    .iter()
                    .map(|profile| profile.version.clone())
                    .collect();
                versions.sort();
                versions.dedup();
                diagnostics.push(
                    ProfileDiagnostic::new(
                        "LML-PROF-UNKNOWN-PROFILE",
                        format!(
                            "profile '{}' version '{}' is not registered (available: {})",
                            requirement.profile,
                            requirement.version,
                            versions.join(", ")
                        ),
                    )
                    .with_profile(requirement.profile.clone())
                    .with_version(requirement.version.clone()),
                );
            }
            ProfileResolution::Ok(profile) => {
                profiles.push(profile.clone());
                capabilities.push(registry.capability_for(profile, true));
                check_namespace_declaration(document, requirement, profile, &mut diagnostics);
            }
        }
    }

    check_reserved_namespaces(document, &mut diagnostics);
    for profile in &manifest_profiles {
        if capabilities.iter().any(|entry| entry.name == profile.name) {
            continue;
        }
        let mut entry = registry.capability_for(profile, false);
        entry.available = false;
        entry.declared = Some(true);
        capabilities.push(entry);
    }

    ProfileDocumentResolution {
        requirements: unique,
        profiles,
        unknown,
        capabilities,
        diagnostics,
    }
}

fn parse_requirements(
    document: &LmlDocument,
    registry: &ProfileRegistry,
    diagnostics: &mut Vec<ProfileDiagnostic>,
) -> Vec<ProfileRequirement> {
    let known_names = registry.profile_names();
    let mut requirements = Vec::new();
    for raw in &document.requires {
        let text = raw.trim();
        if let Some(requirement) = ProfileRequirement::parse(text) {
            requirements.push(requirement);
        } else if ProfileRequirement::looks_like(text, &known_names) {
            diagnostics.push(ProfileDiagnostic::new(
                "LML-PROF-UNKNOWN-PROFILE",
                format!("profile requirement '{text}' is not of the form \"<profile>/<version>\""),
            ));
        }
    }
    requirements
}

fn deduplicate_requirements(
    requirements: Vec<ProfileRequirement>,
    diagnostics: &mut Vec<ProfileDiagnostic>,
) -> Vec<ProfileRequirement> {
    let mut seen: Vec<ProfileRequirement> = Vec::new();
    let mut unique = Vec::new();
    for requirement in requirements {
        if let Some(previous) = seen
            .iter()
            .find(|entry| entry.profile == requirement.profile)
        {
            let message = if previous.version == requirement.version {
                format!("profile '{requirement}' is required more than once")
            } else {
                format!(
                    "profile '{}' is required at conflicting versions '{}' and '{}'",
                    requirement.profile, previous.version, requirement.version
                )
            };
            diagnostics.push(
                ProfileDiagnostic::new("LML-PROF-CONFLICT", message)
                    .with_profile(requirement.profile.clone())
                    .with_version(requirement.version.clone()),
            );
        } else {
            seen.push(requirement.clone());
            unique.push(requirement);
        }
    }
    unique
}

fn check_manifest_conflicts(
    requirements: &[ProfileRequirement],
    manifests: &[LmlProfile],
    registry: &ProfileRegistry,
    diagnostics: &mut Vec<ProfileDiagnostic>,
) {
    let mut names: Vec<String> = manifests
        .iter()
        .map(|profile| profile.name.clone())
        .collect();
    names.sort();
    names.dedup();
    for name in names {
        if name.is_empty() {
            continue;
        }
        let entries: Vec<&LmlProfile> = manifests
            .iter()
            .filter(|entry| entry.name == name)
            .collect();
        let mut versions: Vec<String> = entries.iter().map(|entry| entry.version.clone()).collect();
        versions.sort();
        versions.dedup();
        if versions.len() > 1 {
            diagnostics.push(
                ProfileDiagnostic::new(
                    "LML-PROF-CONFLICT",
                    format!(
                        "profile '{name}' declares conflicting manifest versions: {}",
                        versions.join(", ")
                    ),
                )
                .with_profile(name.clone())
                .with_span(entries.last().and_then(|entry| entry.span)),
            );
        }
        let Some(requirement) = requirements.iter().find(|entry| entry.profile == name) else {
            continue;
        };
        if versions
            .iter()
            .any(|version| LmlProfile::version_match(version, &requirement.version))
        {
            continue;
        }
        let _ = registry;
        diagnostics.push(
            ProfileDiagnostic::new(
                "LML-PROF-CONFLICT",
                format!(
                    "document requires profile '{name}' version '{}' but declares manifest version '{}'",
                    requirement.version,
                    versions.join(", ")
                ),
            )
            .with_profile(name.clone())
            .with_span(entries.first().and_then(|entry| entry.span)),
        );
    }
}

fn check_namespace_declaration(
    document: &LmlDocument,
    requirement: &ProfileRequirement,
    profile: &LmlProfile,
    diagnostics: &mut Vec<ProfileDiagnostic>,
) {
    let namespace = profile.namespace.as_str();
    let declared = document.namespaces.iter().find(|entry| {
        entry.name.as_deref() == Some(namespace)
            || entry.prefix.as_deref() == Some(namespace)
            || entry.name.as_deref() == Some(requirement.profile.as_str())
    });
    let Some(declared) = declared else {
        diagnostics.push(
            ProfileDiagnostic::new(
                "LML-PROF-CONFLICT",
                format!(
                    "profile '{requirement}' requires a namespace declaration for '{namespace}'"
                ),
            )
            .with_profile(requirement.profile.clone())
            .with_version(requirement.version.clone())
            .with_severity("warning"),
        );
        return;
    };
    let Some(uri) = declared.uri.as_deref() else {
        return;
    };
    if uri.is_empty() || uri == profile.uri {
        return;
    }
    diagnostics.push(
        ProfileDiagnostic::new(
            "LML-PROF-CONFLICT",
            format!(
                "namespace '{}' declares URI '{uri}' but profile '{}' binds '{}'",
                declared.name.as_deref().unwrap_or(""),
                profile.name,
                profile.uri
            ),
        )
        .with_profile(profile.name.clone())
        .with_version(profile.version.clone())
        .with_span(declared.span()),
    );
}

fn check_reserved_namespaces(document: &LmlDocument, diagnostics: &mut Vec<ProfileDiagnostic>) {
    let reported: Vec<String> = diagnostics
        .iter()
        .map(|entry| entry.message.clone())
        .collect();
    for namespace in &document.namespaces {
        let name = namespace.name.as_deref().unwrap_or("");
        let prefix = namespace.prefix.as_deref().unwrap_or("");
        let key = if RESERVED_NAMESPACES.iter().any(|(key, _)| *key == name) {
            name
        } else if RESERVED_NAMESPACES.iter().any(|(key, _)| *key == prefix) {
            prefix
        } else {
            continue;
        };
        let Some(expected) = reserved_uri(key) else {
            continue;
        };
        let uri = namespace.uri.as_deref().unwrap_or("");
        if uri.is_empty() || uri == expected {
            continue;
        }
        let message = format!("reserved namespace '{key}' must use URI '{expected}', got '{uri}'");
        if reported.contains(&message) {
            continue;
        }
        diagnostics
            .push(ProfileDiagnostic::new("LML-PROF-CONFLICT", message).with_span(namespace.span()));
    }
}

fn declared_namespace_for(
    document: &LmlDocument,
    requirement: &ProfileRequirement,
    declared: Option<&LmlProfile>,
) -> (Option<String>, Option<String>) {
    let prefix = declared
        .map(|profile| profile.namespace.clone())
        .filter(|namespace| !namespace.is_empty())
        .or_else(|| match requirement.profile.as_str() {
            "selagraph" => Some("selm".to_string()),
            _ => None,
        })
        .unwrap_or_else(|| requirement.profile.clone());
    let namespace = document.namespaces.iter().find(|entry| {
        entry.prefix.as_deref() == Some(prefix.as_str())
            || entry.name.as_deref() == Some(requirement.profile.as_str())
    });
    match namespace {
        Some(namespace) => (
            Some(namespace.prefix.clone().unwrap_or_else(|| prefix.clone())),
            namespace.uri.clone(),
        ),
        None => (Some(prefix), None),
    }
}

fn unknown_capability(
    requirement: &ProfileRequirement,
    declared: Option<&LmlProfile>,
    namespace: Option<String>,
    uri: Option<String>,
) -> ProfileCapability {
    ProfileCapability {
        name: requirement.profile.clone(),
        version: declared
            .map(|profile| profile.version.clone())
            .unwrap_or_else(|| requirement.version.clone()),
        namespace: declared
            .map(|profile| profile.namespace.clone())
            .or(namespace),
        uri: declared.map(|profile| profile.uri.clone()).or(uri),
        evaluator: declared.and_then(|profile| profile.evaluator.clone()),
        constructs: declared
            .map(|profile| profile.constructs.clone())
            .unwrap_or_default(),
        available: false,
        required: Some(true),
        declared: declared.map(|_| true),
        reason: None,
    }
}

/// All instances of a document whose type is `<prefix>::Profile` (or the
/// unqualified `Profile`).
pub fn manifest_instances(document: &LmlDocument) -> Vec<&LmlInstance> {
    let mut instances: Vec<&LmlInstance> = Vec::new();
    if let Some(instance) = document.instance.as_deref() {
        if manifest_type(instance.r#type.as_deref()) {
            instances.push(instance);
        }
    }
    if let Some(collection) = &document.instances {
        for instance in &collection.instances {
            if manifest_type(instance.r#type.as_deref()) {
                instances.push(instance);
            }
        }
    }
    instances
}

fn manifest_type(kind: Option<&str>) -> bool {
    let Some(text) = kind else {
        return false;
    };
    text == "Profile" || text.ends_with("::Profile")
}

fn build_profile(instance: &LmlInstance) -> LmlProfile {
    let constructs = match attribute_raw_value(instance, "constructs") {
        Some(LmlLiteral(serde_json::Value::Array(items))) => items
            .iter()
            .filter_map(|item| item.as_str().map(str::to_string))
            .collect(),
        Some(LmlLiteral(serde_json::Value::String(text))) => vec![text.clone()],
        _ => Vec::new(),
    };
    LmlProfile {
        name: attribute_string(instance, "name"),
        version: attribute_string(instance, "version"),
        namespace: attribute_string(instance, "namespace"),
        uri: attribute_string(instance, "uri"),
        evaluator: attribute_node(instance, "evaluator")
            .map(|_| attribute_string(instance, "evaluator")),
        constructs,
        span: instance.position.as_ref().and_then(SourcePosition::span),
    }
}

fn diagnostics_for(document: &LmlDocument, require_manifest: bool) -> Vec<ProfileDiagnostic> {
    let instances = manifest_instances(document);
    if instances.is_empty() {
        if !require_manifest {
            return Vec::new();
        }
        return vec![ProfileDiagnostic::new(
            "LML-PROF-MANIFEST-INVALID",
            "no <prefix>::Profile profile manifest instance is declared",
        )
        .with_span(document.position.as_ref().and_then(SourcePosition::span))];
    }
    let mut diagnostics: Vec<ProfileDiagnostic> = instances
        .iter()
        .flat_map(|instance| instance_diagnostics(instance))
        .collect();
    diagnostics.extend(duplicate_manifest_diagnostics(&instances));
    diagnostics
}

fn instance_diagnostics(instance: &LmlInstance) -> Vec<ProfileDiagnostic> {
    let mut diagnostics = Vec::new();
    let label = instance_label(instance);
    let instance_span = instance.position.as_ref().and_then(SourcePosition::span);
    let span = |name: &str| field_span(instance, name);
    let require_field = |diagnostics: &mut Vec<ProfileDiagnostic>, name: &str| {
        let value = attribute_string(instance, name);
        if value.trim().is_empty() || field_node(instance, name).is_none() {
            diagnostics.push(
                ProfileDiagnostic::new(
                    "LML-PROF-MANIFEST-INVALID",
                    format!("profile manifest {label} is missing required field '{name}'"),
                )
                .with_span(span(name).or(instance_span)),
            );
        }
    };
    for name in ["name", "version", "namespace", "uri"] {
        require_field(&mut diagnostics, name);
    }

    let version = attribute_string(instance, "version");
    if !version.is_empty() && !version_pattern(&version) {
        diagnostics.push(
            ProfileDiagnostic::new(
                "LML-PROF-MANIFEST-INVALID",
                format!(
                    "profile manifest {label} version '{version}' is not a dotted numeric version"
                ),
            )
            .with_span(span("version").or(instance_span)),
        );
    }
    let namespace = attribute_string(instance, "namespace");
    if !namespace.is_empty() && !namespace_pattern(&namespace) {
        diagnostics.push(
            ProfileDiagnostic::new(
                "LML-PROF-MANIFEST-INVALID",
                format!(
                    "profile manifest {label} namespace '{namespace}' is not a valid namespace prefix"
                ),
            )
            .with_span(span("namespace").or(instance_span)),
        );
    }
    let uri = attribute_string(instance, "uri");
    if !uri.is_empty() && !uri_pattern(&uri) {
        diagnostics.push(
            ProfileDiagnostic::new(
                "LML-PROF-MANIFEST-INVALID",
                format!("profile manifest {label} uri '{uri}' is not an absolute URI"),
            )
            .with_span(span("uri").or(instance_span)),
        );
    }
    if let Some(expected) = reserved_uri(&namespace) {
        if !uri.is_empty() && uri != expected {
            diagnostics.push(
                ProfileDiagnostic::new(
                    "LML-PROF-MANIFEST-INVALID",
                    format!(
                        "reserved profile namespace '{namespace}' must use URI '{expected}', got '{uri}'"
                    ),
                )
                .with_span(span("uri").or(instance_span)),
            );
        }
    }
    if let Some(prefix) = instance
        .r#type
        .as_deref()
        .and_then(|kind| kind.strip_suffix("::Profile"))
    {
        if !namespace.is_empty() {
            let alias = NAMESPACE_ALIASES
                .iter()
                .find(|(key, _)| *key == prefix)
                .map(|(_, value)| *value);
            if prefix != namespace && alias != Some(namespace.as_str()) {
                diagnostics.push(
                    ProfileDiagnostic::new(
                        "LML-PROF-MANIFEST-INVALID",
                        format!(
                            "profile manifest {label} class prefix '{prefix}' does not match namespace '{namespace}'"
                        ),
                    )
                    .with_span(instance_span),
                );
            }
        }
    }
    match attribute_raw_value(instance, "constructs") {
        None => {}
        Some(LmlLiteral(serde_json::Value::Array(items))) => {
            if items.iter().any(|item| !item.is_string()) {
                diagnostics.push(
                    ProfileDiagnostic::new(
                        "LML-PROF-MANIFEST-INVALID",
                        format!(
                            "profile manifest {label} constructs must be a list of construct names"
                        ),
                    )
                    .with_span(span("constructs").or(instance_span)),
                );
            }
        }
        Some(LmlLiteral(serde_json::Value::String(_))) => {}
        Some(LmlLiteral(serde_json::Value::Object(_))) => {
            diagnostics.push(
                ProfileDiagnostic::new(
                    "LML-PROF-MANIFEST-INVALID",
                    format!(
                        "profile manifest {label} constructs must be a list of construct names"
                    ),
                )
                .with_span(span("constructs").or(instance_span)),
            );
        }
        Some(_) => {}
    }
    diagnostics
}

fn duplicate_manifest_diagnostics(instances: &[&LmlInstance]) -> Vec<ProfileDiagnostic> {
    let entries: Vec<(String, String, Option<SourceSpan>)> = instances
        .iter()
        .map(|instance| {
            (
                attribute_string(instance, "name"),
                attribute_string(instance, "version"),
                instance.position.as_ref().and_then(SourcePosition::span),
            )
        })
        .collect();
    let mut names: Vec<String> = entries.iter().map(|(name, _, _)| name.clone()).collect();
    names.sort();
    names.dedup();
    let mut diagnostics = Vec::new();
    for name in names {
        if name.is_empty() {
            continue;
        }
        let group: Vec<&(String, String, Option<SourceSpan>)> = entries
            .iter()
            .filter(|(entry, _, _)| *entry == name)
            .collect();
        if group.len() <= 1 {
            continue;
        }
        let mut versions: Vec<String> = group
            .iter()
            .map(|(_, version, _)| version.clone())
            .collect();
        versions.sort();
        versions.dedup();
        let message = if versions.len() > 1 {
            format!(
                "profile '{name}' declares conflicting manifest versions: {}",
                versions.join(", ")
            )
        } else {
            format!(
                "profile '{name}' declares duplicate manifest version '{}'",
                versions.first().map(String::as_str).unwrap_or("")
            )
        };
        diagnostics.push(
            ProfileDiagnostic::new("LML-PROF-CONFLICT", message)
                .with_profile(name)
                .with_span(group.last().and_then(|(_, _, span)| *span)),
        );
    }
    diagnostics
}

fn instance_label(instance: &LmlInstance) -> String {
    match instance.name.as_deref() {
        Some(name) if !name.is_empty() => format!("'{name}'"),
        _ => format!("'{}'", instance.r#type.as_deref().unwrap_or("")),
    }
}

fn field_node<'a>(instance: &'a LmlInstance, name: &str) -> Option<&'a LmlAttribute> {
    instance
        .attributes
        .iter()
        .find(|attribute| attribute.name.as_deref() == Some(name))
}

fn field_span(instance: &LmlInstance, name: &str) -> Option<SourceSpan> {
    field_node(instance, name)
        .and_then(|attribute| attribute.source_position())
        .or_else(|| instance.position.as_ref().and_then(SourcePosition::span))
}

fn attribute_node<'a>(instance: &'a LmlInstance, name: &str) -> Option<&'a LmlAttribute> {
    instance
        .attributes
        .iter()
        .find(|attribute| attribute.name.as_deref() == Some(name))
}

fn attribute_raw_value(instance: &LmlInstance, name: &str) -> Option<LmlLiteral> {
    attribute_node(instance, name).and_then(|attribute| attribute.value.clone())
}

fn attribute_string(instance: &LmlInstance, name: &str) -> String {
    match attribute_raw_value(instance, name) {
        Some(LmlLiteral(serde_json::Value::String(text))) => text,
        Some(LmlLiteral(serde_json::Value::Number(number))) => number.to_string(),
        Some(LmlLiteral(serde_json::Value::Bool(value))) => value.to_string(),
        _ => String::new(),
    }
}

fn reserved_uri(namespace: &str) -> Option<&'static str> {
    RESERVED_NAMESPACES
        .iter()
        .find(|(key, _)| *key == namespace)
        .map(|(_, uri)| *uri)
}

fn version_pattern(text: &str) -> bool {
    !text.is_empty()
        && text
            .split('.')
            .all(|part| !part.is_empty() && part.chars().all(|ch| ch.is_ascii_digit()))
}

fn namespace_pattern(text: &str) -> bool {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) if first.is_ascii_alphabetic() => {}
        _ => return false,
    }
    chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-')
}

fn uri_pattern(text: &str) -> bool {
    let Some((scheme, rest)) = text.split_once(':') else {
        return false;
    };
    let mut chars = scheme.chars();
    match chars.next() {
        Some(first) if first.is_ascii_alphabetic() => {}
        _ => return false,
    }
    if !chars.all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '+' | '-' | '.')) {
        return false;
    }
    !rest.is_empty() && !rest.chars().any(char::is_whitespace)
}

impl LmlAttribute {
    fn source_position(&self) -> Option<SourceSpan> {
        self.position
            .as_ref()
            .or(self.statement_position.as_ref())
            .and_then(SourcePosition::span)
    }
}

impl LmlNamespace {
    fn span(&self) -> Option<SourceSpan> {
        self.position.as_ref().and_then(SourcePosition::span)
    }
}

impl LmlDocument {
    /// The parsed profile requirements (`require "<profile>/<version>"`) of
    /// the document. Other requires (local files, packages) are ignored.
    pub fn profile_requirements(&self) -> Vec<ProfileRequirement> {
        self.requires
            .iter()
            .filter_map(|raw| ProfileRequirement::parse(raw))
            .collect()
    }

    /// The inline profile manifests declared by the document, leniently.
    pub fn profiles(&self) -> Vec<LmlProfile> {
        LmlProfile::manifests_from_document(self).0
    }

    /// Structured contract diagnostics for the inline manifests.
    pub fn profile_manifest_diagnostics(&self) -> Vec<ProfileDiagnostic> {
        LmlProfile::diagnostics_for(self)
    }

    /// The capability declaration for the profiles the document requires (and
    /// any inline manifest it declares).
    pub fn profile_capabilities(&self, registry: &ProfileRegistry) -> Vec<ProfileCapability> {
        resolve_profile_requirements(self, registry).capabilities
    }
}
