//! SOTA 2027 declarative document registry (lutaml/lutaml#1701).
//!
//! A [`Registry`] binds declarative [`DocumentDeclaration`]s to file
//! extensions, media types, content probes, and model roots, and dispatches
//! parsing through the crate's existing parsers. Detection is fully
//! deterministic and never reads environment variables or files.
//!
//! # Precedence
//!
//! Evidence is considered in this order; the first tier with at least one
//! matching declaration decides:
//!
//! 1. **Explicit declaration** — `query.format` names a declaration id. An
//!    unknown explicit id is an `Unknown` error (no fallback).
//! 2. **Media type** — normalized (parameters stripped, lowercase) and
//!    matched against `media_types`.
//! 3. **Model root** — `query.model_root`, or the local name of the document's
//!    XML root element, matched against `model_roots`.
//! 4. **Extension** — `query.extension` (else the path's last extension),
//!    normalized (lowercase, leading dot removed), matched against
//!    `extensions`.
//! 5. **Content probe** — every declared [`ContentProbe`] matched against the
//!    raw bytes.
//!
//! Within a tier, the highest `priority` wins. If several distinct
//! declarations tie at the highest priority, detection returns
//! [`RegistryError::Ambiguous`] with the tied identifiers sorted. If no tier
//! matches, [`RegistryError::Unknown`] names the highest-precedence supplied
//! evidence (or [`RegistryError::NoEvidence`] for an empty query).
//!
//! # Parsing
//!
//! [`Registry::parse`] detects and parses in one call using the existing
//! parsers: the XML element tree (`xml::tree`), the exact JSON value parser,
//! the YAML tree parser, the TOML reader, the LML parser, and the built-in
//! INI parser. A declaration with [`FormatKind::Grammar`] parses through a
//! [`GrammarLens`](crate::grammar::GrammarLens) registered with the builder
//! when the `grammar` feature is compiled. Parser availability is a
//! compile-time fact; no environment variable switches parsers or lanes.
//!
//! [`FormatKind::plan_format`] maps the four plan formats to the existing
//! [`PlanFormat`] so a selected declaration can be handed to the compiled
//! plan executor and lane probes without a second format table.

pub mod declaration;
pub mod error;
mod ini;
pub mod parse;
pub mod wire;

#[cfg(feature = "wasm")]
pub mod wasm;

pub use declaration::{
    normalize_extension, normalize_media_type, ContentProbe, Detection, DocumentDeclaration,
    DocumentQuery, FormatKind,
};
pub use error::{LookupKind, RegistryError};
pub use parse::{ParsedBody, ParsedDocument};

use crate::plan::PlanFormat;
use serde::Serialize;
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

/// Portable custom adapter contract (lutaml-rs#153).
///
/// A caller compiles an adapter in Rust and binds it to one
/// [`FormatKind::Custom`] declaration with
/// [`RegistryBuilder::register_custom`]. The adapter receives the declaration
/// and raw bytes and returns the shared [`ParsedBody`] (neutral [`Value`] or
/// XML element tree); `emit` reverses the conversion. Ruby adapter classes
/// registered at runtime stay a Ruby-host boundary; this trait is the
/// portable equivalent for compiled consumers.
pub trait CustomAdapter: Send + Sync {
    /// Parse raw bytes according to the bound declaration.
    fn parse(&self, declaration: &DocumentDeclaration, input: &[u8]) -> Result<ParsedBody, String>;

    /// Emit a parsed body back to bytes for the bound declaration.
    fn emit(&self, declaration: &DocumentDeclaration, body: &ParsedBody)
        -> Result<Vec<u8>, String>;
}

/// Capability probe for one declaration's adapter binding.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AdapterCapabilityProbe {
    pub declaration: String,
    pub format: FormatKind,
    pub bound: bool,
    pub refusal_clause: Option<&'static str>,
}

#[derive(Clone)]
struct CustomAdapterRef(Arc<dyn CustomAdapter>);

impl std::fmt::Debug for CustomAdapterRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("CustomAdapter")
    }
}

/// Resolve a format name against the capability matrix. Supported formats
/// return their capability entry; refused and unknown formats return a
/// structured [`crate::capability::NamedRefusal`] instead of a silent fallback.
pub fn format_capability(
    format: &str,
) -> Result<&'static crate::capability::CapabilityEntry, crate::capability::NamedRefusal> {
    crate::capability::require_format(format)
}

/// The built-in declarations: XML, JSON, YAML, TOML, INI, and LML.
pub fn builtin_declarations() -> Vec<DocumentDeclaration> {
    vec![
        DocumentDeclaration::new("ini", FormatKind::Ini)
            .with_extensions(["ini"])
            .with_media_types(["text/ini", "application/x-ini"]),
        DocumentDeclaration::new("json", FormatKind::Json)
            .with_extensions(["json"])
            .with_media_types(["application/json"])
            .with_probes([ContentProbe::leading("{")]),
        DocumentDeclaration::new("lml", FormatKind::Lml)
            .with_extensions(["lml", "lutaml"])
            .with_media_types(["application/lml", "text/lml"])
            .with_probes([
                ContentProbe::leading("class "),
                ContentProbe::leading("model "),
                ContentProbe::leading("grammar "),
                ContentProbe::leading("enum "),
                ContentProbe::leading("mapping "),
                ContentProbe::leading("package "),
            ]),
        DocumentDeclaration::new("toml", FormatKind::Toml)
            .with_extensions(["toml"])
            .with_media_types(["application/toml"]),
        DocumentDeclaration::new("xml", FormatKind::Xml)
            .with_extensions(["xml"])
            .with_media_types(["application/xml", "text/xml"])
            .with_probes([ContentProbe::magic("<?xml"), ContentProbe::leading("<")]),
        DocumentDeclaration::new("yaml", FormatKind::Yaml)
            .with_extensions(["yaml", "yml"])
            .with_media_types([
                "application/yaml",
                "text/yaml",
                "application/x-yaml",
                "text/x-yaml",
            ])
            .with_probes([ContentProbe::magic("%YAML"), ContentProbe::leading("---")]),
    ]
}

/// Builder for a [`Registry`]. `new()` starts empty; `builtin()` preloads the
/// built-in declarations.
#[derive(Clone, Debug, Default)]
pub struct RegistryBuilder {
    declarations: BTreeMap<String, DocumentDeclaration>,
    #[cfg(feature = "grammar")]
    grammar_lenses: BTreeMap<String, crate::grammar::GrammarLens>,
    custom_adapters: BTreeMap<String, CustomAdapterRef>,
}

impl RegistryBuilder {
    /// An empty builder.
    pub fn new() -> Self {
        Self::default()
    }

    /// A builder preloaded with the built-in declarations.
    pub fn builtin() -> Self {
        let mut builder = Self::new();
        for declaration in builtin_declarations() {
            builder = builder
                .register(declaration)
                .expect("built-in declarations are well-formed");
        }
        builder
    }

    /// Register a declaration. Duplicate identifiers are refused.
    pub fn register(mut self, declaration: DocumentDeclaration) -> Result<Self, RegistryError> {
        let declaration = declaration.normalize()?;
        if self.declarations.contains_key(&declaration.id) {
            return Err(RegistryError::DuplicateDeclaration { id: declaration.id });
        }
        self.declarations
            .insert(declaration.id.clone(), declaration);
        Ok(self)
    }

    /// Insert or replace a declaration by identifier (and drop any grammar
    /// lens or custom adapter bound to the replaced identifier).
    pub fn replace(mut self, declaration: DocumentDeclaration) -> Result<Self, RegistryError> {
        let declaration = declaration.normalize()?;
        let id = declaration.id.clone();
        self.declarations.insert(id.clone(), declaration);
        #[cfg(feature = "grammar")]
        {
            self.grammar_lenses.remove(&id);
        }
        self.custom_adapters.remove(&id);
        Ok(self)
    }

    /// Remove a declaration (and any grammar lens or custom adapter bound to it).
    pub fn unregister(&mut self, id: &str) -> Option<DocumentDeclaration> {
        #[cfg(feature = "grammar")]
        {
            self.grammar_lenses.remove(id);
        }
        self.custom_adapters.remove(id);
        self.declarations.remove(id)
    }

    /// Register a custom-format declaration together with its portable
    /// [`CustomAdapter`]. The declaration must use [`FormatKind::Custom`].
    pub fn register_custom(
        self,
        declaration: DocumentDeclaration,
        adapter: Arc<dyn CustomAdapter>,
    ) -> Result<Self, RegistryError> {
        if declaration.format != FormatKind::Custom {
            return Err(RegistryError::InvalidDeclaration {
                id: declaration.id,
                detail: "register_custom requires format custom".to_owned(),
            });
        }
        let id = declaration.id.clone();
        let mut builder = self.register(declaration)?;
        builder
            .custom_adapters
            .insert(id, CustomAdapterRef(adapter));
        Ok(builder)
    }

    /// Replace a custom-format declaration and bind its portable adapter.
    pub fn replace_custom(
        self,
        declaration: DocumentDeclaration,
        adapter: Arc<dyn CustomAdapter>,
    ) -> Result<Self, RegistryError> {
        if declaration.format != FormatKind::Custom {
            return Err(RegistryError::InvalidDeclaration {
                id: declaration.id,
                detail: "replace_custom requires format custom".to_owned(),
            });
        }
        let id = declaration.id.clone();
        let mut builder = self.replace(declaration)?;
        builder
            .custom_adapters
            .insert(id, CustomAdapterRef(adapter));
        Ok(builder)
    }

    /// Register a grammar-defined declaration together with its
    /// [`GrammarLens`](crate::grammar::GrammarLens).
    #[cfg(feature = "grammar")]
    pub fn register_grammar(
        self,
        declaration: DocumentDeclaration,
        lens: crate::grammar::GrammarLens,
    ) -> Result<Self, RegistryError> {
        if declaration.format != FormatKind::Grammar {
            return Err(RegistryError::InvalidDeclaration {
                id: declaration.id,
                detail: "register_grammar requires format grammar".to_owned(),
            });
        }
        let id = declaration.id.clone();
        let mut builder = self.register(declaration)?;
        builder.grammar_lenses.insert(id, lens);
        Ok(builder)
    }

    /// Replace a grammar-defined declaration and bind its lens.
    #[cfg(feature = "grammar")]
    pub fn replace_grammar(
        self,
        declaration: DocumentDeclaration,
        lens: crate::grammar::GrammarLens,
    ) -> Result<Self, RegistryError> {
        if declaration.format != FormatKind::Grammar {
            return Err(RegistryError::InvalidDeclaration {
                id: declaration.id,
                detail: "replace_grammar requires format grammar".to_owned(),
            });
        }
        let id = declaration.id.clone();
        let mut builder = self.replace(declaration)?;
        builder.grammar_lenses.insert(id, lens);
        Ok(builder)
    }

    /// Finish and return the registry.
    pub fn build(self) -> Registry {
        Registry {
            declarations: self.declarations,
            #[cfg(feature = "grammar")]
            grammar_lenses: self.grammar_lenses,
            custom_adapters: self.custom_adapters,
        }
    }
}

/// The declarative document registry.
#[derive(Clone, Debug)]
pub struct Registry {
    declarations: BTreeMap<String, DocumentDeclaration>,
    #[cfg(feature = "grammar")]
    grammar_lenses: BTreeMap<String, crate::grammar::GrammarLens>,
    custom_adapters: BTreeMap<String, CustomAdapterRef>,
}

impl Default for Registry {
    fn default() -> Self {
        Self::builtin()
    }
}

impl Registry {
    /// A registry with the six built-in declarations.
    pub fn builtin() -> Self {
        RegistryBuilder::builtin().build()
    }

    /// A registry with no declarations.
    pub fn empty() -> Self {
        RegistryBuilder::new().build()
    }

    /// A builder preloaded with the built-in declarations.
    pub fn builder() -> RegistryBuilder {
        RegistryBuilder::builtin()
    }

    /// All declarations in identifier order.
    pub fn declarations(&self) -> Vec<&DocumentDeclaration> {
        self.declarations.values().collect()
    }

    /// Declaration identifiers in sorted order.
    pub fn declaration_ids(&self) -> Vec<&str> {
        self.declarations.keys().map(String::as_str).collect()
    }

    /// Look up a declaration by identifier.
    pub fn declaration(&self, id: &str) -> Option<&DocumentDeclaration> {
        self.declarations.get(id)
    }

    /// Look up a declaration by identifier, returning a structured error.
    pub fn require_declaration(&self, id: &str) -> Result<&DocumentDeclaration, RegistryError> {
        self.declaration(id).ok_or_else(|| RegistryError::Unknown {
            lookup: LookupKind::Declaration,
            value: Some(id.to_owned()),
        })
    }

    /// Look up the declaration owning an extension.
    pub fn by_extension(&self, extension: &str) -> Result<&DocumentDeclaration, RegistryError> {
        let normalized = normalize_extension(extension);
        if normalized.is_empty() {
            return Err(RegistryError::Unknown {
                lookup: LookupKind::Extension,
                value: Some(normalized),
            });
        }
        let matches: Vec<&DocumentDeclaration> = self
            .declarations
            .values()
            .filter(|declaration| declaration.extensions.contains(&normalized))
            .collect();
        if matches.is_empty() {
            return Err(RegistryError::Unknown {
                lookup: LookupKind::Extension,
                value: Some(normalized),
            });
        }
        choose(matches, LookupKind::Extension, Some(normalized))
    }

    /// Look up the declaration owning a media type (parameters stripped,
    /// lowercase).
    pub fn by_media_type(&self, media_type: &str) -> Result<&DocumentDeclaration, RegistryError> {
        let normalized = normalize_media_type(media_type);
        if normalized.is_empty() {
            return Err(RegistryError::Unknown {
                lookup: LookupKind::MediaType,
                value: Some(normalized),
            });
        }
        let matches: Vec<&DocumentDeclaration> = self
            .declarations
            .values()
            .filter(|declaration| declaration.media_types.contains(&normalized))
            .collect();
        if matches.is_empty() {
            return Err(RegistryError::Unknown {
                lookup: LookupKind::MediaType,
                value: Some(normalized),
            });
        }
        choose(matches, LookupKind::MediaType, Some(normalized))
    }

    /// Look up the declaration declaring a model root.
    pub fn by_model_root(&self, model_root: &str) -> Result<&DocumentDeclaration, RegistryError> {
        let root = model_root.trim().to_owned();
        if root.is_empty() {
            return Err(RegistryError::Unknown {
                lookup: LookupKind::ModelRoot,
                value: Some(root),
            });
        }
        let matches: Vec<&DocumentDeclaration> = self
            .declarations
            .values()
            .filter(|declaration| declaration.model_roots.contains(&root))
            .collect();
        if matches.is_empty() {
            return Err(RegistryError::Unknown {
                lookup: LookupKind::ModelRoot,
                value: Some(root),
            });
        }
        choose(matches, LookupKind::ModelRoot, Some(root))
    }

    /// Look up the declaration whose content probe matches the bytes.
    pub fn by_content(&self, content: &[u8]) -> Result<&DocumentDeclaration, RegistryError> {
        let matches: Vec<&DocumentDeclaration> = self
            .declarations
            .values()
            .filter(|declaration| {
                declaration
                    .probes
                    .iter()
                    .any(|probe| probe.matches(content))
            })
            .collect();
        if matches.is_empty() {
            return Err(RegistryError::Unknown {
                lookup: LookupKind::Content,
                value: None,
            });
        }
        choose(matches, LookupKind::Content, None)
    }

    /// Detect the declaration for a query, returning both the declaration
    /// and its decision record.
    pub fn select(
        &self,
        query: &DocumentQuery,
    ) -> Result<(&DocumentDeclaration, Detection), RegistryError> {
        let explicit = query
            .format
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty());
        let media_type = query
            .media_type
            .as_deref()
            .map(normalize_media_type)
            .filter(|value| !value.is_empty());
        let query_root = query
            .model_root
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned);
        let derived_root = query.content.as_deref().and_then(xml_root_local_name);
        let candidate_root = query_root.clone().or(derived_root);
        let extension = query
            .extension
            .as_deref()
            .map(normalize_extension)
            .filter(|value| !value.is_empty())
            .or_else(|| {
                query
                    .path
                    .as_deref()
                    .and_then(path_extension)
                    .map(|extension| normalize_extension(&extension))
                    .filter(|value| !value.is_empty())
            });

        if let Some(format) = explicit {
            return match self.declarations.get(format) {
                Some(declaration) => {
                    let detection = make_detection(
                        declaration,
                        LookupKind::Declaration,
                        Some(format.to_owned()),
                        candidate_root.as_deref(),
                    );
                    Ok((declaration, detection))
                }
                None => Err(RegistryError::Unknown {
                    lookup: LookupKind::Declaration,
                    value: Some(format.to_owned()),
                }),
            };
        }

        if let Some(media_type) = media_type.as_ref() {
            let matches: Vec<&DocumentDeclaration> = self
                .declarations
                .values()
                .filter(|declaration| declaration.media_types.contains(media_type))
                .collect();
            if !matches.is_empty() {
                let declaration = choose(matches, LookupKind::MediaType, Some(media_type.clone()))?;
                let detection = make_detection(
                    declaration,
                    LookupKind::MediaType,
                    Some(media_type.clone()),
                    candidate_root.as_deref(),
                );
                return Ok((declaration, detection));
            }
        }

        if let Some(root) = candidate_root.as_deref() {
            let matches: Vec<&DocumentDeclaration> = self
                .declarations
                .values()
                .filter(|declaration| declaration.model_roots.iter().any(|bound| bound == root))
                .collect();
            if !matches.is_empty() {
                let declaration = choose(matches, LookupKind::ModelRoot, Some(root.to_owned()))?;
                let detection = make_detection(
                    declaration,
                    LookupKind::ModelRoot,
                    Some(root.to_owned()),
                    candidate_root.as_deref(),
                );
                return Ok((declaration, detection));
            }
        }

        if let Some(extension) = extension.as_ref() {
            let matches: Vec<&DocumentDeclaration> = self
                .declarations
                .values()
                .filter(|declaration| declaration.extensions.contains(extension))
                .collect();
            if !matches.is_empty() {
                let declaration = choose(matches, LookupKind::Extension, Some(extension.clone()))?;
                let detection = make_detection(
                    declaration,
                    LookupKind::Extension,
                    Some(extension.clone()),
                    candidate_root.as_deref(),
                );
                return Ok((declaration, detection));
            }
        }

        if let Some(content) = query.content.as_deref() {
            let matches: Vec<&DocumentDeclaration> = self
                .declarations
                .values()
                .filter(|declaration| {
                    declaration
                        .probes
                        .iter()
                        .any(|probe| probe.matches(content))
                })
                .collect();
            if !matches.is_empty() {
                let declaration = choose(matches, LookupKind::Content, None)?;
                let detection = make_detection(
                    declaration,
                    LookupKind::Content,
                    None,
                    candidate_root.as_deref(),
                );
                return Ok((declaration, detection));
            }
        }

        if let Some(media_type) = media_type {
            return Err(RegistryError::Unknown {
                lookup: LookupKind::MediaType,
                value: Some(media_type),
            });
        }
        if let Some(root) = candidate_root {
            return Err(RegistryError::Unknown {
                lookup: LookupKind::ModelRoot,
                value: Some(root),
            });
        }
        if let Some(extension) = extension {
            return Err(RegistryError::Unknown {
                lookup: LookupKind::Extension,
                value: Some(extension),
            });
        }
        if query.content.is_some() {
            return Err(RegistryError::Unknown {
                lookup: LookupKind::Content,
                value: None,
            });
        }
        Err(RegistryError::NoEvidence)
    }

    /// Detect the declaration for a query.
    pub fn detect(&self, query: &DocumentQuery) -> Result<Detection, RegistryError> {
        self.select(query).map(|(_, detection)| detection)
    }

    /// Detect and parse a document in one call.
    pub fn parse(&self, query: &DocumentQuery) -> Result<ParsedDocument, RegistryError> {
        let (declaration, detection) = self.select(query)?;
        let content = query
            .content
            .as_deref()
            .ok_or_else(|| RegistryError::MissingContent {
                declaration: declaration.id.clone(),
            })?;
        let body = self.parse_body(declaration, content)?;
        Ok(ParsedDocument { detection, body })
    }

    /// Parse raw bytes with a named declaration (no detection).
    pub fn parse_bytes(
        &self,
        declaration_id: &str,
        content: &[u8],
    ) -> Result<ParsedBody, RegistryError> {
        let declaration = self.require_declaration(declaration_id)?;
        self.parse_body(declaration, content)
    }

    fn parse_body(
        &self,
        declaration: &DocumentDeclaration,
        content: &[u8],
    ) -> Result<ParsedBody, RegistryError> {
        match declaration.format {
            FormatKind::Xml => {
                let text = utf8(declaration, content)?;
                let root = crate::xml::tree::parse(text)
                    .map_err(|error| parse_error(declaration, error.to_string()))?;
                Ok(ParsedBody::Xml(root))
            }
            FormatKind::Json => {
                let text = utf8(declaration, content)?;
                let value = crate::value::Value::parse_json(text)
                    .map_err(|error| parse_error(declaration, error.to_string()))?;
                Ok(ParsedBody::Value(value))
            }
            FormatKind::Ini => {
                let text = utf8(declaration, content)?;
                let value = ini::parse(text).map_err(|error| parse_error(declaration, error))?;
                Ok(ParsedBody::Value(value))
            }
            FormatKind::Yaml => parse_yaml(declaration, content),
            FormatKind::Toml => parse_toml(declaration, content),
            FormatKind::Lml => parse_lml(declaration, content),
            FormatKind::Grammar => self.parse_grammar(declaration, content),
            FormatKind::Custom => match self.custom_adapters.get(&declaration.id) {
                Some(adapter) => adapter
                    .0
                    .parse(declaration, content)
                    .map_err(|detail| parse_error(declaration, detail)),
                None => Err(parse_error(
                    declaration,
                    crate::capability::clause_detail(
                        &crate::capability::FORMAT_CUSTOM_ADAPTER,
                        "custom format declaration has no bound adapter; register a CustomAdapter or a grammar lens",
                    ),
                )),
            },
        }
    }

    /// Whether a custom declaration has a bound portable adapter.
    pub fn has_custom_adapter(&self, declaration_id: &str) -> bool {
        self.custom_adapters.contains_key(declaration_id)
    }

    /// Probes a declaration's adapter binding: whether this build can run it
    /// and the named refusal clause when an unbound custom declaration cannot.
    pub fn adapter_probe(
        &self,
        declaration_id: &str,
    ) -> Result<AdapterCapabilityProbe, RegistryError> {
        let declaration = self.require_declaration(declaration_id)?;
        let bound = match declaration.format {
            FormatKind::Custom => self.custom_adapters.contains_key(declaration_id),
            FormatKind::Grammar => {
                #[cfg(feature = "grammar")]
                {
                    self.grammar_lenses.contains_key(declaration_id)
                }
                #[cfg(not(feature = "grammar"))]
                {
                    false
                }
            }
            _ => true,
        };
        let refusal_clause = match declaration.format {
            FormatKind::Custom if !bound => Some(crate::capability::FORMAT_CUSTOM_ADAPTER.id),
            _ => None,
        };
        Ok(AdapterCapabilityProbe {
            declaration: declaration.id.clone(),
            format: declaration.format,
            bound,
            refusal_clause,
        })
    }

    /// Probes every declaration in identifier order.
    pub fn adapter_capabilities(&self) -> Vec<AdapterCapabilityProbe> {
        self.declarations
            .keys()
            .filter_map(|id| self.adapter_probe(id).ok())
            .collect()
    }

    /// Emit a parsed body through the portable adapter bound to a custom
    /// declaration. Built-in formats use their generated codecs and lanes, so
    /// they are refused here by name.
    pub fn emit(&self, declaration_id: &str, body: &ParsedBody) -> Result<Vec<u8>, RegistryError> {
        let declaration = self.require_declaration(declaration_id)?;
        match declaration.format {
            FormatKind::Custom => match self.custom_adapters.get(declaration_id) {
                Some(adapter) => adapter
                    .0
                    .emit(declaration, body)
                    .map_err(|detail| parse_error(declaration, detail)),
                None => Err(parse_error(
                    declaration,
                    crate::capability::clause_detail(
                        &crate::capability::FORMAT_CUSTOM_ADAPTER,
                        "custom format declaration has no bound adapter; register a CustomAdapter or a grammar lens",
                    ),
                )),
            },
            other => Err(RegistryError::InvalidRequest {
                detail: format!(
                    "portable emit is bound to custom declarations; format {other} uses the built-in codecs"
                ),
            }),
        }
    }

    #[cfg(feature = "grammar")]
    fn parse_grammar(
        &self,
        declaration: &DocumentDeclaration,
        content: &[u8],
    ) -> Result<ParsedBody, RegistryError> {
        let lens = self.grammar_lenses.get(&declaration.id).ok_or_else(|| {
            parse_error(
                declaration,
                "no grammar lens is registered for this declaration",
            )
        })?;
        let text = utf8(declaration, content)?;
        let bound = lens
            .values(text)
            .map_err(|error| parse_error(declaration, error.to_string()))?;
        Ok(ParsedBody::Value(crate::value::Value::from(bound)))
    }

    #[cfg(not(feature = "grammar"))]
    fn parse_grammar(
        &self,
        declaration: &DocumentDeclaration,
        _content: &[u8],
    ) -> Result<ParsedBody, RegistryError> {
        Err(parse_error(
            declaration,
            "grammar-defined formats require the grammar feature",
        ))
    }
}

fn choose(
    matches: Vec<&DocumentDeclaration>,
    lookup: LookupKind,
    value: Option<String>,
) -> Result<&DocumentDeclaration, RegistryError> {
    let highest = matches
        .iter()
        .map(|declaration| declaration.priority)
        .max()
        .unwrap_or(i32::MIN);
    let mut tied: Vec<&DocumentDeclaration> = matches
        .into_iter()
        .filter(|declaration| declaration.priority == highest)
        .collect();
    tied.sort_by(|left, right| left.id.cmp(&right.id));
    tied.dedup_by(|left, right| left.id == right.id);
    if tied.len() == 1 {
        Ok(tied[0])
    } else {
        Err(RegistryError::Ambiguous {
            lookup,
            value,
            candidates: tied
                .into_iter()
                .map(|declaration| declaration.id.clone())
                .collect(),
        })
    }
}

fn make_detection(
    declaration: &DocumentDeclaration,
    matched_by: LookupKind,
    matched_value: Option<String>,
    candidate_root: Option<&str>,
) -> Detection {
    let model_root = candidate_root
        .filter(|root| declaration.model_roots.iter().any(|bound| bound == root))
        .map(str::to_owned);
    Detection {
        declaration: declaration.id.clone(),
        format: declaration.format,
        matched_by,
        matched_value,
        model_root,
    }
}

fn path_extension(path: &str) -> Option<String> {
    Path::new(path)
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_owned)
}

fn xml_root_local_name(content: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(content).ok()?;
    let trimmed = text
        .strip_prefix('\u{feff}')
        .unwrap_or(text)
        .trim_start_matches(char::is_whitespace);
    if !trimmed.starts_with('<') {
        return None;
    }
    crate::xml::tree::parse(trimmed)
        .ok()
        .map(|root| root.local_name.clone())
}

fn parse_error(declaration: &DocumentDeclaration, detail: impl Into<String>) -> RegistryError {
    RegistryError::Parse {
        declaration: declaration.id.clone(),
        format: declaration.format,
        detail: detail.into(),
    }
}

fn utf8<'a>(
    declaration: &DocumentDeclaration,
    content: &'a [u8],
) -> Result<&'a str, RegistryError> {
    std::str::from_utf8(content)
        .map_err(|error| parse_error(declaration, format!("input is not valid UTF-8: {error}")))
}

#[cfg(all(feature = "generator", not(feature = "toml")))]
fn parse_toml(
    declaration: &DocumentDeclaration,
    content: &[u8],
) -> Result<ParsedBody, RegistryError> {
    let text = utf8(declaration, content)?;
    let value = crate::lml::executable::toml::parse(text)
        .map_err(|error| parse_error(declaration, error))?;
    Ok(ParsedBody::Value(value))
}

#[cfg(feature = "toml")]
fn parse_toml(
    declaration: &DocumentDeclaration,
    content: &[u8],
) -> Result<ParsedBody, RegistryError> {
    let text = utf8(declaration, content)?;
    let value = crate::toml_rt::parse(text, &declaration.id)
        .map_err(|error| parse_error(declaration, error.to_string()))?;
    Ok(ParsedBody::Value(crate::value::Value::from(value)))
}

#[cfg(not(any(feature = "generator", feature = "toml")))]
fn parse_toml(
    declaration: &DocumentDeclaration,
    _content: &[u8],
) -> Result<ParsedBody, RegistryError> {
    Err(parse_error(
        declaration,
        "TOML parsing requires the generator or toml feature",
    ))
}

#[cfg(feature = "generator")]
fn parse_yaml(
    declaration: &DocumentDeclaration,
    content: &[u8],
) -> Result<ParsedBody, RegistryError> {
    let node = crate::lml::tree::parse(content, crate::contracts::InputFormat::Yaml)
        .map_err(|error| parse_error(declaration, error.to_string()))?;
    Ok(ParsedBody::Value(node_to_value(&node)))
}

#[cfg(not(feature = "generator"))]
fn parse_yaml(
    declaration: &DocumentDeclaration,
    _content: &[u8],
) -> Result<ParsedBody, RegistryError> {
    Err(parse_error(
        declaration,
        "YAML parsing requires the generator feature",
    ))
}

#[cfg(feature = "generator")]
fn parse_lml(
    declaration: &DocumentDeclaration,
    content: &[u8],
) -> Result<ParsedBody, RegistryError> {
    let text = utf8(declaration, content)?;
    let document =
        crate::lml::parse_lml(text).map_err(|error| parse_error(declaration, error.to_string()))?;
    let value = serde_json::to_value(&document)
        .map_err(|error| parse_error(declaration, error.to_string()))?;
    Ok(ParsedBody::Value(crate::value::Value::from(value)))
}

#[cfg(not(feature = "generator"))]
fn parse_lml(
    declaration: &DocumentDeclaration,
    _content: &[u8],
) -> Result<ParsedBody, RegistryError> {
    Err(parse_error(
        declaration,
        "LML parsing requires the generator feature",
    ))
}

#[cfg(feature = "generator")]
fn node_to_value(node: &crate::lml::Node) -> crate::value::Value {
    use crate::lml::Node;
    use crate::value::{ObjectMap, Value};
    match node {
        Node::Null => Value::Null,
        Node::Bool(value) => Value::Bool(*value),
        Node::Number(number) => Value::Number(number.to_string()),
        Node::String(text) => Value::String(text.clone()),
        Node::Array(items) => Value::Array(items.iter().map(node_to_value).collect()),
        Node::Object(entries) => Value::Object(ObjectMap::from_pairs(
            entries
                .iter()
                .map(|(key, value)| (key.clone(), node_to_value(value))),
        )),
    }
}

/// Map a built-in declaration kind to the existing compiled-plan format.
///
/// This is a convenience over [`FormatKind::plan_format`].
pub fn plan_format_for(kind: FormatKind) -> Option<PlanFormat> {
    kind.plan_format()
}
