//! Import and materialization of `portable-exact-json-v1` declarations
//! (lutaml/lutaml#1033 realization, card 07).
//!
//! A portable declaration is the neutral `lml_bundle` graph the Ruby exporter
//! produces: v2 model documents keyed by `Model@register` IDs, builtin/value
//! types, facets, effective XML namespaces, customizable markers, serialization
//! hook names and bound polymorphic case tables. The importer validates the
//! wire with the shared LML gate, resolves it into a [`MaterializedDeclaration`]
//! and enforces the same refusal gates Ruby's `Importer`, `Materialization` and
//! `RoundTrip.verify_materialization` apply.

pub mod bindings;
pub mod canonical;
pub mod evolution;
pub mod host;
pub mod liquid;
pub mod plan;
pub mod profiles;
#[cfg(feature = "wasm")]
pub mod wasm;

pub use bindings::{
    DefaultBindings, HookDirection, PolymorphicBindings, SerializationHook, SerializationHooks,
    ABSENT_PREFIX,
};
pub use canonical::{
    bundle_checksum, jcs_canonical_json, jcs_canonical_sha256, ruby_canonical_json,
};
pub use host::{
    DetectVersionFn, EvolutionBindings, ExecutableDefaultBindings, HookCallbackFn, HookInvocation,
    SerializationHookBindings, WireMergeFn,
};
pub use liquid::{
    dispatch_liquid_index_access, liquid_drop, liquid_fetch, liquid_fetch_key, liquid_index_fetch,
    render_liquid_template, DropMappings, IndexedAccess, LiquidBindings, LiquidIndexAccess,
    LiquidIndexBindings, LiquidKey, LiquidTemplateRenderer,
};
pub use plan::{PortableRuntime, RuntimeDocument};

use crate::contracts::*;
use crate::lml::tree::parse as parse_tree;
use crate::lml::{self, Node, Snapshot};
use crate::plan::PlanFormat;
use std::collections::{BTreeMap, BTreeSet};

/// The wire profile this importer consumes.
pub const PORTABLE_PROFILE: &str = "portable-exact-json-v1";

pub(crate) fn failure(
    reason: ErrorReason,
    model_id: Option<&str>,
    attribute: Option<&str>,
    location: impl Into<String>,
    detail: impl Into<String>,
) -> Box<ContractError> {
    Box::new(ContractError {
        reason,
        model_id: model_id.map(str::to_owned),
        attribute: attribute.map(str::to_owned),
        format: None,
        rule: None,
        location: location.into(),
        klass: model_id.map(str::to_owned),
        detail: Some(detail.into()),
    })
}

fn node_value(node: &Node) -> ContractResult<serde_json::Value> {
    serde_json::to_value(node)
        .map_err(|e| failure(ErrorReason::InvalidDocument, None, None, "", e.to_string()))
}

/// Wrap a single v2 model document into the version-1 bundle envelope Ruby's
/// `export_bundle` produces (one root, derived capabilities).
fn wrap_document_value(document: serde_json::Value) -> ContractResult<serde_json::Value> {
    let object = document.as_object().ok_or_else(|| {
        failure(
            ErrorReason::InvalidDocument,
            None,
            None,
            "",
            "portable document must be an object",
        )
    })?;
    let model = object
        .get("model")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("");
    let register = object
        .get("register")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("default");
    let id = format!("{model}@{register}");
    let mut capabilities = BTreeSet::new();
    if let Some(mappings) = object
        .get("mappings")
        .and_then(serde_json::Value::as_object)
    {
        for key in mappings.keys() {
            capabilities.insert(key.clone());
        }
    }
    if object.contains_key("choices") {
        capabilities.insert("model.choices.v1".to_owned());
    }
    let mut models = serde_json::Map::new();
    models.insert(id.clone(), document);
    let mut bundle = serde_json::Map::new();
    bundle.insert("lml_bundle".into(), serde_json::json!(1));
    bundle.insert("roots".into(), serde_json::json!([id]));
    bundle.insert("models".into(), serde_json::Value::Object(models));
    bundle.insert("value_types".into(), serde_json::json!({}));
    bundle.insert(
        "capabilities".into(),
        serde_json::json!(capabilities.into_iter().collect::<Vec<_>>()),
    );
    Ok(serde_json::Value::Object(bundle))
}

/// A validated portable declaration: the immutable snapshot identity plus the
/// typed bundle.
#[derive(Clone, Debug)]
pub struct PortableDeclaration {
    snapshot: Snapshot,
    bundle: Bundle,
    source: serde_json::Value,
}

impl PortableDeclaration {
    pub fn load_json(input: &str) -> ContractResult<Self> {
        Self::load(input.as_bytes(), InputFormat::Json)
    }

    pub fn load(bytes: &[u8], format: InputFormat) -> ContractResult<Self> {
        let tree = parse_tree(bytes, format)?;
        if tree.get("lml_bundle").is_some() {
            let snapshot = lml::load(bytes, format)?;
            let source = node_value(&tree)?;
            return Self::from_parts(snapshot, source);
        }
        if tree.get("lml").and_then(Node::integer) == Some(2) {
            let wrapped = wrap_document_value(node_value(&tree)?)?;
            let bytes = serde_json::to_vec(&wrapped).map_err(|e| {
                failure(ErrorReason::InvalidDocument, None, None, "", e.to_string())
            })?;
            let snapshot = lml::load(&bytes, InputFormat::Json)?;
            return Self::from_parts(snapshot, wrapped);
        }
        // Anything else takes the ordinary loader path for its structured error.
        lml::load(bytes, format)?;
        Err(failure(
            ErrorReason::InvalidDocument,
            None,
            None,
            "",
            "portable declaration must be a bundle or v2 model document",
        ))
    }

    /// Load a declaration with explicit trusted binding tables applied to the
    /// declaration draft before validation. Refusals mirror the Ruby exporter:
    /// malformed/duplicated/unused `DefaultBindings` and `PolymorphicBindings`
    /// are refused by name, static class maps reject bindings, and unbound
    /// dynamic polymorphic maps refuse `unsupported_mapping`.
    pub fn load_with_bindings(
        bytes: &[u8],
        format: InputFormat,
        default_bindings: &DefaultBindings,
        polymorphic_bindings: &PolymorphicBindings,
    ) -> ContractResult<Self> {
        let tree = parse_tree(bytes, format)?;
        let mut bundle_tree = if tree.get("lml_bundle").is_some() {
            tree
        } else if tree.get("lml").and_then(Node::integer) == Some(2) {
            let wrapped = wrap_document_value(node_value(&tree)?)?;
            let wrapped_bytes = serde_json::to_vec(&wrapped).map_err(|e| {
                failure(ErrorReason::InvalidDocument, None, None, "", e.to_string())
            })?;
            parse_tree(&wrapped_bytes, InputFormat::Json)?
        } else {
            lml::load(bytes, format)?;
            return Err(failure(
                ErrorReason::InvalidDocument,
                None,
                None,
                "",
                "portable declaration must be a bundle or v2 model document",
            ));
        };
        let mut used = BTreeSet::new();
        default_bindings.apply_to_tree(&bundle_tree, &mut used)?;
        polymorphic_bindings.apply_to_tree(&mut bundle_tree)?;
        let bytes = serde_json::to_vec(&bundle_tree)
            .map_err(|e| failure(ErrorReason::InvalidDocument, None, None, "", e.to_string()))?;
        Self::load(&bytes, InputFormat::Json)
    }

    /// Load a declaration after resolving executable (`proc`/`lambda`)
    /// defaults through the host's trusted bindings. Unbound executable
    /// defaults remain in the draft and refuse with `model.executable-default`.
    pub fn load_with_executable_defaults(
        bytes: &[u8],
        format: InputFormat,
        bindings: &crate::portable::host::ExecutableDefaultBindings,
    ) -> ContractResult<Self> {
        let tree = parse_tree(bytes, format)?;
        let mut bundle_tree = if tree.get("lml_bundle").is_some() {
            tree
        } else if tree.get("lml").and_then(Node::integer) == Some(2) {
            let wrapped = wrap_document_value(node_value(&tree)?)?;
            let wrapped_bytes = serde_json::to_vec(&wrapped).map_err(|e| {
                failure(ErrorReason::InvalidDocument, None, None, "", e.to_string())
            })?;
            parse_tree(&wrapped_bytes, InputFormat::Json)?
        } else {
            lml::load(bytes, format)?;
            return Err(failure(
                ErrorReason::InvalidDocument,
                None,
                None,
                "",
                "portable declaration must be a bundle or v2 model document",
            ));
        };
        let mut used = BTreeSet::new();
        bindings.apply_to_tree(&mut bundle_tree, &mut used)?;
        let bytes = serde_json::to_vec(&bundle_tree)
            .map_err(|e| failure(ErrorReason::InvalidDocument, None, None, "", e.to_string()))?;
        Self::load(&bytes, InputFormat::Json)
    }

    pub fn from_bundle(bundle: &Bundle) -> ContractResult<Self> {
        let value = serde_json::to_value(bundle)
            .map_err(|e| failure(ErrorReason::InvalidDocument, None, None, "", e.to_string()))?;
        let bytes = serde_json::to_vec(&value)
            .map_err(|e| failure(ErrorReason::InvalidDocument, None, None, "", e.to_string()))?;
        Self::load(&bytes, InputFormat::Json)
    }

    fn from_parts(snapshot: Snapshot, source: serde_json::Value) -> ContractResult<Self> {
        let bundle = snapshot.bundle()?;
        // Ruby Bundle#reject_duplicate_model_names!: one class per model name.
        let mut names: BTreeMap<&str, &str> = BTreeMap::new();
        for (id, doc) in &bundle.models {
            if let Some(previous) = names.insert(doc.model.as_str(), id.as_str()) {
                let mut err = failure(
                    ErrorReason::DuplicateId,
                    Some(&doc.model),
                    None,
                    "/models",
                    format!("{} is declared by more than one model", doc.model),
                );
                err.model_id = Some(previous.to_owned());
                return Err(err);
            }
        }
        Ok(Self {
            snapshot,
            bundle,
            source,
        })
    }

    pub fn bundle(&self) -> &Bundle {
        &self.bundle
    }

    pub fn snapshot(&self) -> &Snapshot {
        &self.snapshot
    }

    pub fn canonical_json(&self) -> &str {
        self.snapshot.canonical_json()
    }

    pub fn checksum(&self) -> &str {
        self.snapshot.checksum()
    }

    /// The original parsed (post-binding) declaration tree.
    pub fn source(&self) -> &serde_json::Value {
        &self.source
    }

    pub fn materialize(&self) -> ContractResult<MaterializedDeclaration> {
        self.materialize_with(&MaterializeOptions::default())
    }

    pub fn materialize_with(
        &self,
        options: &MaterializeOptions,
    ) -> ContractResult<MaterializedDeclaration> {
        MaterializedDeclaration::build(&self.bundle, options)
    }

    /// Re-derivation gate (`RoundTrip.verify_materialization`): materialize the
    /// declaration, project the materialized graph back into exporter form and
    /// require it to be the same bundle. Sparse declarations that are valid but
    /// not in exporter form fail with `round_trip_mismatch`.
    pub fn verify_materialization(
        &self,
        options: &MaterializeOptions,
    ) -> ContractResult<VerifiedMaterialization> {
        let materialized = self.materialize_with(options)?;
        let projected = materialized.project_value()?;
        let expected = ruby_canonical_json(&self.source);
        let actual = ruby_canonical_json(&projected);
        if expected != actual {
            let expected_sum = self.snapshot.checksum();
            let actual_sum = bundle_checksum(&projected);
            return Err(failure(
                ErrorReason::RoundTripMismatch,
                Some(&self.bundle.roots.join(", ")),
                None,
                "/",
                format!(
                    "the bundle does not re-derive from its materialization ({} vs {})",
                    &expected_sum[..expected_sum.len().min(20)],
                    &actual_sum[..actual_sum.len().min(20)]
                ),
            ));
        }
        let bundle: Bundle = serde_json::from_value(projected.clone()).map_err(|e| {
            failure(
                ErrorReason::RoundTripMismatch,
                None,
                None,
                "",
                format!("projected declaration is not a typed bundle: {e}"),
            )
        })?;
        Ok(VerifiedMaterialization {
            bundle,
            canonical_json: actual,
            checksum: self.snapshot.checksum().to_owned(),
        })
    }

    /// Build the executable key-value plan graph for one format (`json`,
    /// `yaml`, `toml`, `hash`). XML plans are not synthesized here; XML codecs
    /// continue to come from the compile-time emitter.
    pub fn plan_graph(&self, format: PlanFormat) -> ContractResult<crate::plan::PlanGraph> {
        plan::compile_plan_graph(&self.bundle, format)
    }

    /// Generate the Rust model types for this portable declaration through the
    /// shared model emitter (identical output to the LML bundle path).
    pub fn generate_models(&self, bindings: &TypeBindings) -> ContractResult<SourceMap> {
        crate::contracts::ModelEmitter::generate_models(
            &crate::generator::RustEmitter,
            &self.bundle,
            bindings,
        )
    }

    /// Generate the JSON codecs for this portable declaration (JSON wire first).
    pub fn generate_json_codecs(&self, bindings: &TypeBindings) -> ContractResult<SourceMap> {
        crate::contracts::JsonCodecEmitter::generate_json_codecs(
            &crate::codecs::RustJsonEmitter,
            &self.bundle,
            bindings,
        )
    }

    /// Generate the XML codecs when the `xml` feature is enabled.
    #[cfg(feature = "xml")]
    pub fn generate_xml_codecs(&self, bindings: &TypeBindings) -> ContractResult<SourceMap> {
        crate::contracts::XmlCodecEmitter::generate_xml_codecs(
            &crate::xml::RustXmlEmitter,
            &self.bundle,
            bindings,
        )
    }

    /// Generate the TOML codecs when the `toml` feature is enabled.
    #[cfg(feature = "toml")]
    pub fn generate_toml_codecs(&self, bindings: &TypeBindings) -> ContractResult<SourceMap> {
        crate::codecs::generate_toml_codecs(&self.bundle, bindings)
    }
}

/// Options threaded through materialization. Trusted type bindings name the
/// Rust realizations of named value types and custom collection classes.
#[derive(Clone, Debug, Default)]
pub struct MaterializeOptions {
    pub type_bindings: TypeBindings,
}

/// The outcome of a passing `verify_materialization` gate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VerifiedMaterialization {
    pub bundle: Bundle,
    pub canonical_json: String,
    pub checksum: String,
}

// ---------------------------------------------------------------------------
// Facets
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WhiteSpace {
    Preserve,
    Replace,
    Collapse,
}

/// Apply the XSD `whiteSpace` normalization Ruby's string cast applies:
/// `replace` maps tab/newline/carriage-return to a space; `collapse` also
/// squeezes runs of spaces and strips the edges.
fn normalize_white_space(text: &str, mode: WhiteSpace) -> String {
    let replaced: String = match mode {
        WhiteSpace::Preserve => return text.to_owned(),
        _ => text
            .chars()
            .map(|c| match c {
                '\t' | '\n' | '\r' => ' ',
                other => other,
            })
            .collect(),
    };
    match mode {
        WhiteSpace::Replace => replaced,
        WhiteSpace::Collapse => replaced
            .split(' ')
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(" "),
        WhiteSpace::Preserve => text.to_owned(),
    }
}

/// Parsed and validated facets of a named value type. The raw facet map is
/// retained so projection is lossless.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PortableFacets {
    pub raw: BTreeMap<String, NeutralValue>,
    pub length: Option<u64>,
    pub min_length: Option<u64>,
    pub max_length: Option<u64>,
    pub pattern: Option<String>,
    pub min_inclusive: Option<String>,
    pub max_inclusive: Option<String>,
    pub min_exclusive: Option<String>,
    pub max_exclusive: Option<String>,
    pub total_digits: Option<u64>,
    pub fraction_digits: Option<u64>,
    pub white_space: Option<WhiteSpace>,
    pub enumeration: Option<Vec<NeutralValue>>,
}

const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;
const COUNT_FACETS: &[&str] = &[
    "length",
    "min_length",
    "max_length",
    "total_digits",
    "fraction_digits",
];

fn decimal_text(value: &NeutralValue, location: &str) -> ContractResult<String> {
    match value {
        NeutralValue::String(text)
            if !text.is_empty() && {
                let unsigned = text.strip_prefix('-').unwrap_or(text);
                let (whole, fraction) = unsigned.split_once('.').unwrap_or((unsigned, ""));
                !whole.is_empty()
                    && whole.bytes().all(|b| b.is_ascii_digit())
                    && fraction.bytes().all(|b| b.is_ascii_digit())
                    && (fraction.is_empty() || text.contains('.'))
            } =>
        {
            // Ruby ValueDeclarations::DECIMAL_TEXT = /\A-?\d+(?:\.\d+)?\z/.
            if text.contains('.') && text.split_once('.').is_some_and(|(_, f)| f.is_empty()) {
                return Err(failure(
                    ErrorReason::InvalidDocument,
                    None,
                    None,
                    location,
                    "facet bound must be an exact decimal string",
                ));
            }
            Ok(text.clone())
        }
        NeutralValue::Signed(n) if *n >= 0 && (*n as u64) <= MAX_SAFE_INTEGER => Ok(n.to_string()),
        NeutralValue::Unsigned(n) if *n <= MAX_SAFE_INTEGER => Ok(n.to_string()),
        NeutralValue::Signed(n) if n.unsigned_abs() <= MAX_SAFE_INTEGER => Ok(n.to_string()),
        _ => Err(failure(
            ErrorReason::InvalidDocument,
            None,
            None,
            location,
            "facet bound must be a decimal string or bounded integer",
        )),
    }
}

fn temporal_bound_text(value: &NeutralValue, location: &str) -> ContractResult<String> {
    match value {
        NeutralValue::String(text)
            if !text.is_empty() && crate::values::facets::temporal_parse_ok(text) =>
        {
            Ok(text.clone())
        }
        _ => Err(failure(
            ErrorReason::InvalidDocument,
            None,
            None,
            location,
            "temporal facet bound must be a date/time string",
        )),
    }
}

fn is_temporal_builtin(base: &BuiltinType) -> bool {
    matches!(
        base,
        BuiltinType::Date
            | BuiltinType::DateWithTimezone
            | BuiltinType::DateTime
            | BuiltinType::DateTimeWithTimezone
            | BuiltinType::Time
    )
}

fn count_value(value: &NeutralValue, name: &str, location: &str) -> ContractResult<u64> {
    match value {
        NeutralValue::Unsigned(n) if *n <= MAX_SAFE_INTEGER => Ok(*n),
        NeutralValue::Signed(n) if *n >= 0 && (*n as u64) <= MAX_SAFE_INTEGER => Ok(*n as u64),
        _ => Err(failure(
            ErrorReason::InvalidDocument,
            None,
            None,
            location,
            format!("facet {name} must be a bounded nonnegative integer"),
        )),
    }
}

impl PortableFacets {
    pub fn parse(raw: &BTreeMap<String, NeutralValue>, at: &str) -> ContractResult<PortableFacets> {
        Self::parse_with_base(raw, at, None)
    }

    pub fn parse_with_base(
        raw: &BTreeMap<String, NeutralValue>,
        at: &str,
        base: Option<&BuiltinType>,
    ) -> ContractResult<PortableFacets> {
        let mut facets = PortableFacets {
            raw: raw.clone(),
            length: None,
            min_length: None,
            max_length: None,
            pattern: None,
            min_inclusive: None,
            max_inclusive: None,
            min_exclusive: None,
            max_exclusive: None,
            total_digits: None,
            fraction_digits: None,
            white_space: None,
            enumeration: None,
        };
        for (name, value) in raw {
            let location = format!("{at}/facets/{name}");
            match name.as_str() {
                name if COUNT_FACETS.contains(&name) => {
                    let count = count_value(value, name, &location)?;
                    if name == "total_digits" && count == 0 {
                        return Err(failure(
                            ErrorReason::InvalidDocument,
                            None,
                            None,
                            location,
                            "total_digits must be positive",
                        ));
                    }
                    match name {
                        "length" => facets.length = Some(count),
                        "min_length" => facets.min_length = Some(count),
                        "max_length" => facets.max_length = Some(count),
                        "total_digits" => facets.total_digits = Some(count),
                        _ => facets.fraction_digits = Some(count),
                    }
                }
                "pattern" => match value {
                    NeutralValue::String(text) if !text.is_empty() => {
                        if regex::Regex::new(text).is_err() {
                            return Err(failure(
                                ErrorReason::InvalidDocument,
                                None,
                                None,
                                location,
                                "facet pattern does not compile",
                            ));
                        }
                        facets.pattern = Some(text.clone())
                    }
                    _ => {
                        return Err(failure(
                            ErrorReason::InvalidDocument,
                            None,
                            None,
                            location,
                            "facet pattern must be a non-empty string",
                        ))
                    }
                },
                "white_space" => {
                    facets.white_space = Some(match value {
                        NeutralValue::String(text) if text == "preserve" => WhiteSpace::Preserve,
                        NeutralValue::String(text) if text == "replace" => WhiteSpace::Replace,
                        NeutralValue::String(text) if text == "collapse" => WhiteSpace::Collapse,
                        _ => {
                            return Err(failure(
                                ErrorReason::InvalidDocument,
                                None,
                                None,
                                location,
                                "unknown white_space mode",
                            ))
                        }
                    })
                }
                "min_inclusive" | "max_inclusive" | "min_exclusive" | "max_exclusive" => {
                    let text = if base.is_some_and(is_temporal_builtin) {
                        temporal_bound_text(value, &location)?
                    } else {
                        decimal_text(value, &location)?
                    };
                    match name.as_str() {
                        "min_inclusive" => facets.min_inclusive = Some(text),
                        "max_inclusive" => facets.max_inclusive = Some(text),
                        "min_exclusive" => facets.min_exclusive = Some(text),
                        _ => facets.max_exclusive = Some(text),
                    }
                }
                "enumeration" => match value {
                    NeutralValue::Array(items) => facets.enumeration = Some(items.clone()),
                    _ => {
                        return Err(failure(
                            ErrorReason::InvalidDocument,
                            None,
                            None,
                            location,
                            "facet enumeration must be an array",
                        ))
                    }
                },
                "source_binding_v1" => {
                    if *value != NeutralValue::Boolean(true) {
                        return Err(failure(
                            ErrorReason::InvalidDocument,
                            None,
                            None,
                            location,
                            "source binding marker must be true",
                        ));
                    }
                }
                other => {
                    return Err(failure(
                        ErrorReason::UnsupportedType,
                        None,
                        None,
                        location,
                        format!("unknown facet {other}"),
                    ))
                }
            }
        }
        facets.check_consistency(at, base)?;
        Ok(facets)
    }

    /// Check a declared default value against the facets (Ruby
    /// `v2_projector.rb` `check_facets!`): the materialization gate refuses
    /// defaults that violate their declared value type facets.
    pub fn default_violation(&self, value: &NeutralValue) -> Option<String> {
        self.default_violation_with_base(value, None)
    }

    pub fn default_violation_with_base(
        &self,
        value: &NeutralValue,
        base: Option<&BuiltinType>,
    ) -> Option<String> {
        if let Some(values) = &self.enumeration {
            if !values.contains(value) {
                return Some("is not one of the declared enumeration values".into());
            }
        }
        let text = match value {
            NeutralValue::String(text) => Some(text.clone()),
            NeutralValue::Signed(number) => Some(number.to_string()),
            NeutralValue::Unsigned(number) => Some(number.to_string()),
            _ => None,
        };
        if let Some(mode) = self.white_space {
            let Some(raw) = &text else {
                return Some("must be a string for white_space facets".into());
            };
            let normalized = normalize_white_space(raw, mode);
            if &normalized != raw {
                let mode_name = match mode {
                    WhiteSpace::Preserve => "preserve",
                    WhiteSpace::Replace => "replace",
                    WhiteSpace::Collapse => "collapse",
                };
                return Some(format!(
                    "{raw:?} is not normalized for white_space {mode_name}"
                ));
            }
        }
        if let Some(pattern) = &self.pattern {
            let Some(raw) = &text else {
                return Some("must be a string for pattern facets".into());
            };
            let anchored = format!("\\A(?:{pattern})\\z");
            let matches = regex::Regex::new(&anchored)
                .map(|regex| regex.is_match(raw))
                .unwrap_or(false);
            if !matches {
                return Some(format!("{raw:?} does not match pattern {pattern}"));
            }
        }
        if self.length.is_some() || self.min_length.is_some() || self.max_length.is_some() {
            let Some(text) = &text else {
                return Some("must be a string for length facets".into());
            };
            let length = text.chars().count() as u64;
            if let Some(exact) = self.length {
                if length != exact {
                    return Some(format!("length {length} does not equal {exact}"));
                }
            }
            if let Some(min) = self.min_length {
                if length < min {
                    return Some(format!("length {length} is below min_length {min}"));
                }
            }
            if let Some(max) = self.max_length {
                if length > max {
                    return Some(format!("length {length} exceeds max_length {max}"));
                }
            }
        }
        if self.total_digits.is_some() || self.fraction_digits.is_some() {
            let Some(text) = &text else {
                return Some("must be a number for digit facets".into());
            };
            let unsigned = text.strip_prefix('-').unwrap_or(text);
            let (whole, fraction) = unsigned.split_once('.').unwrap_or((unsigned, ""));
            if !whole.bytes().all(|b| b.is_ascii_digit())
                || !fraction.bytes().all(|b| b.is_ascii_digit())
            {
                return Some("must be a decimal number for digit facets".into());
            }
            let total = (whole.len() + fraction.len()) as u64;
            if let Some(limit) = self.total_digits {
                if total > limit {
                    return Some(format!("total digits {total} exceed {limit}"));
                }
            }
            if let Some(limit) = self.fraction_digits {
                if fraction.len() as u64 > limit {
                    return Some(format!("fraction digits {} exceed {limit}", fraction.len()));
                }
            }
        }
        let bounds_present = self.min_inclusive.is_some()
            || self.max_inclusive.is_some()
            || self.min_exclusive.is_some()
            || self.max_exclusive.is_some();
        if bounds_present {
            let Some(text) = &text else {
                return Some("must be a number or date/time for ordered bounds".into());
            };
            if base.is_some_and(is_temporal_builtin) {
                let check = |bound: &str| crate::values::facets::temporal_compare(text, bound);
                if let Some(bound) = self.min_inclusive.as_deref() {
                    match check(bound) {
                        Some(std::cmp::Ordering::Less) => {
                            return Some(format!("{text} is below min_inclusive {bound}"))
                        }
                        None => return Some(format!("{text:?} is not a date/time value")),
                        _ => {}
                    }
                }
                if let Some(bound) = self.max_inclusive.as_deref() {
                    match check(bound) {
                        Some(std::cmp::Ordering::Greater) => {
                            return Some(format!("{text} is above max_inclusive {bound}"))
                        }
                        None => return Some(format!("{text:?} is not a date/time value")),
                        _ => {}
                    }
                }
                if let Some(bound) = self.min_exclusive.as_deref() {
                    match check(bound) {
                        Some(std::cmp::Ordering::Equal) | Some(std::cmp::Ordering::Less) => {
                            return Some(format!("{text} is not above min_exclusive {bound}"))
                        }
                        None => return Some(format!("{text:?} is not a date/time value")),
                        _ => {}
                    }
                }
                if let Some(bound) = self.max_exclusive.as_deref() {
                    match check(bound) {
                        Some(std::cmp::Ordering::Equal) | Some(std::cmp::Ordering::Greater) => {
                            return Some(format!("{text} is not below max_exclusive {bound}"))
                        }
                        None => return Some(format!("{text:?} is not a date/time value")),
                        _ => {}
                    }
                }
            } else {
                let parsed = match crate::values::parse_decimal(text) {
                    Ok(parsed) => parsed,
                    Err(_) => return Some(format!("{text:?} is not a decimal number")),
                };
                let check = |bound: &str| crate::values::parse_decimal(bound).ok();
                if let Some(bound) = self.min_inclusive.as_deref().and_then(check) {
                    if parsed < bound {
                        return Some(format!("{text} is below min_inclusive {bound}"));
                    }
                }
                if let Some(bound) = self.max_inclusive.as_deref().and_then(check) {
                    if parsed > bound {
                        return Some(format!("{text} is above max_inclusive {bound}"));
                    }
                }
                if let Some(bound) = self.min_exclusive.as_deref().and_then(check) {
                    if parsed <= bound {
                        return Some(format!("{text} is not above min_exclusive {bound}"));
                    }
                }
                if let Some(bound) = self.max_exclusive.as_deref().and_then(check) {
                    if parsed >= bound {
                        return Some(format!("{text} is not below max_exclusive {bound}"));
                    }
                }
            }
        }
        None
    }

    fn check_consistency(&self, at: &str, base: Option<&BuiltinType>) -> ContractResult<()> {
        if let (Some(min), Some(max)) = (self.min_length, self.max_length) {
            if min > max {
                return Err(failure(
                    ErrorReason::InvalidDocument,
                    None,
                    None,
                    format!("{at}/facets"),
                    "inconsistent facet bounds",
                ));
            }
        }
        if let (Some(fraction), Some(total)) = (self.fraction_digits, self.total_digits) {
            if fraction > total {
                return Err(failure(
                    ErrorReason::InvalidDocument,
                    None,
                    None,
                    format!("{at}/facets"),
                    "inconsistent facet bounds",
                ));
            }
        }
        if let Some(length) = self.length {
            if self.min_length.is_some_and(|min| length < min)
                || self.max_length.is_some_and(|max| length > max)
            {
                return Err(failure(
                    ErrorReason::InvalidDocument,
                    None,
                    None,
                    format!("{at}/facets"),
                    "length is outside min/max_length",
                ));
            }
        }
        for (lower, lower_exclusive) in [
            (self.min_inclusive.as_ref(), false),
            (self.min_exclusive.as_ref(), true),
        ] {
            for (upper, upper_exclusive) in [
                (self.max_inclusive.as_ref(), false),
                (self.max_exclusive.as_ref(), true),
            ] {
                if let (Some(lo), Some(hi)) = (lower, upper) {
                    if base.is_some_and(is_temporal_builtin) {
                        let ordering =
                            crate::values::facets::temporal_compare(lo, hi).ok_or_else(|| {
                                failure(
                                    ErrorReason::InvalidDocument,
                                    None,
                                    None,
                                    format!("{at}/facets"),
                                    "temporal facet bound requires a date/time string",
                                )
                            })?;
                        if ordering == std::cmp::Ordering::Greater
                            || (ordering == std::cmp::Ordering::Equal
                                && (lower_exclusive || upper_exclusive))
                        {
                            return Err(failure(
                                ErrorReason::InvalidDocument,
                                None,
                                None,
                                format!("{at}/facets"),
                                "ordered bounds define an empty interval",
                            ));
                        }
                    } else {
                        let lo = crate::values::parse_decimal(lo).map_err(|mut e| {
                            e.location = format!("{at}/facets");
                            e
                        })?;
                        let hi = crate::values::parse_decimal(hi).map_err(|mut e| {
                            e.location = format!("{at}/facets");
                            e
                        })?;
                        if lo > hi || (lo == hi && (lower_exclusive || upper_exclusive)) {
                            return Err(failure(
                                ErrorReason::InvalidDocument,
                                None,
                                None,
                                format!("{at}/facets"),
                                "ordered bounds define an empty interval",
                            ));
                        }
                    }
                }
            }
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Resolved model graph
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ResolvedType {
    Builtin(BuiltinType),
    Model(ModelId),
    Value {
        id: ValueTypeId,
        base: BuiltinType,
        facets: Box<PortableFacets>,
    },
}

impl ResolvedType {
    pub fn facets(&self) -> Option<&PortableFacets> {
        match self {
            Self::Value { facets, .. } => Some(facets.as_ref()),
            _ => None,
        }
    }

    pub fn base(&self) -> BuiltinType {
        match self {
            Self::Builtin(name) => name.clone(),
            Self::Value { base, .. } => base.clone(),
            Self::Model(_) => BuiltinType::String,
        }
    }

    pub fn is_model(&self) -> bool {
        matches!(self, Self::Model(_))
    }
}

/// The namespace a rule really serializes in, resolved from its declared mode
/// and the owning mapping's namespace (Ruby `claimed(rule, owner_uri)`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EffectiveXmlNamespace {
    pub declared: Namespace,
    pub uri: Option<String>,
    pub prefix: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MaterializedValueType {
    pub id: ValueTypeId,
    pub base: BuiltinType,
    pub facets: PortableFacets,
    pub raw: ValueType,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MaterializedAttribute {
    pub name: String,
    pub resolved_type: ResolvedType,
    pub required: bool,
    pub collection: Collection,
    pub default: DefaultValue,
    /// The declared default as a neutral document value ready for plan rows.
    pub default_value: Option<crate::value::Value>,
    pub initialize_empty: bool,
    pub enumeration: Option<Vec<NeutralValue>>,
    pub discriminator: Option<Discriminator>,
    pub reference: Option<ModelId>,
    pub facets: Option<PortableFacets>,
    pub document: Attribute,
}

impl MaterializedAttribute {
    pub fn is_collection(&self) -> bool {
        !matches!(self.collection, Collection::Scalar(_))
    }

    /// Scalar member types of an attribute-level polymorphic list, in
    /// declaration order (empty for ordinary attributes).
    pub fn scalar_members(&self) -> &[TypeRef] {
        self.document.scalar_members()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MaterializedModel {
    pub id: ModelId,
    pub name: String,
    pub register: String,
    pub custom_initialize: bool,
    pub attributes: Vec<MaterializedAttribute>,
    pub mappings: Mappings,
    pub ordered_content: Option<OrderedContent>,
    pub choices: Option<ModelChoices>,
    pub hooks: Vec<SerializationHook>,
    /// Every declared discriminator, keyed by `(format, rule key)`.
    pub discriminators: Vec<(String, String, Discriminator)>,
    pub document: ModelDocument,
}

impl MaterializedModel {
    pub fn attribute(&self, name: &str) -> Option<&MaterializedAttribute> {
        self.attributes.iter().find(|a| a.name == name)
    }

    pub fn hooks_registry(&self) -> SerializationHooks {
        SerializationHooks::from_hooks(self.hooks.iter())
    }

    /// Resolve the effective XML namespace of one declared rule.
    pub fn effective_xml_namespace(&self, rule: &XmlRule) -> Option<EffectiveXmlNamespace> {
        let mapping = self.mappings.xml.as_ref()?;
        let (owner_uri, owner_prefix) = match &mapping.namespace {
            Namespace::Uri { uri, prefix } => (Some(uri.clone()), prefix.clone()),
            _ => (None, None),
        };
        let declared = rule.namespace.clone();
        let (uri, prefix) = match &declared {
            Namespace::Uri { uri, prefix } => (Some(uri.clone()), prefix.clone()),
            Namespace::Unqualified => (None, None),
            Namespace::Inherit => {
                if rule.kind == XmlRuleKind::Attribute {
                    (None, None)
                } else {
                    (owner_uri, owner_prefix)
                }
            }
        };
        Some(EffectiveXmlNamespace {
            declared,
            uri,
            prefix,
        })
    }

    /// Resolve all XML rules in declaration order (including sequence/choice
    /// members) to their effective namespace.
    pub fn effective_xml_namespaces(&self) -> Vec<(String, Option<usize>, EffectiveXmlNamespace)> {
        let Some(mapping) = self.mappings.xml.as_ref() else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for (index, rule) in mapping.rules.iter().enumerate() {
            if let Some(resolved) = self.effective_xml_namespace(rule) {
                out.push((rule_name(rule), Some(index), resolved));
            }
        }
        if let Some(sequence) = &mapping.sequence {
            collect_namespaces(self, sequence, None, &mut out);
        }
        out
    }
}

fn rule_name(rule: &XmlRule) -> String {
    rule.name
        .as_ref()
        .and_then(|names| names.first().cloned())
        .unwrap_or_else(|| rule.to.clone())
}

fn collect_namespaces(
    model: &MaterializedModel,
    rules: &[XmlRule],
    parent: Option<usize>,
    out: &mut Vec<(String, Option<usize>, EffectiveXmlNamespace)>,
) {
    for rule in rules {
        if let Some(resolved) = model.effective_xml_namespace(rule) {
            out.push((rule_name(rule), parent, resolved));
        }
        if let Some(members) = &rule.members {
            collect_namespaces(model, members, parent, out);
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MaterializedDeclaration {
    pub roots: Vec<ModelId>,
    pub capabilities: Vec<String>,
    pub provenance: Option<BTreeMap<String, NeutralValue>>,
    pub models: BTreeMap<ModelId, MaterializedModel>,
    pub value_types: BTreeMap<ValueTypeId, MaterializedValueType>,
}

impl MaterializedDeclaration {
    fn build(bundle: &Bundle, options: &MaterializeOptions) -> ContractResult<Self> {
        let mut value_types = BTreeMap::new();
        for (id, definition) in &bundle.value_types {
            let at = format!("/value_types/{id}");
            let facets =
                PortableFacets::parse_with_base(&definition.facets, &at, Some(&definition.base))?;
            value_types.insert(
                id.clone(),
                MaterializedValueType {
                    id: id.clone(),
                    base: definition.base.clone(),
                    facets,
                    raw: definition.clone(),
                },
            );
        }
        let mut models = BTreeMap::new();
        for (id, document) in &bundle.models {
            let model =
                Self::materialize_model(id, document, &bundle.models, &value_types, options)?;
            models.insert(id.clone(), model);
        }
        Ok(Self {
            roots: bundle.roots.clone(),
            capabilities: bundle.capabilities.clone(),
            provenance: bundle.provenance.clone(),
            models,
            value_types,
        })
    }

    fn materialize_model(
        id: &str,
        document: &ModelDocument,
        all_models: &BTreeMap<ModelId, ModelDocument>,
        value_types: &BTreeMap<ValueTypeId, MaterializedValueType>,
        options: &MaterializeOptions,
    ) -> ContractResult<MaterializedModel> {
        let mut seen = BTreeSet::new();
        let mut attributes = Vec::with_capacity(document.attributes.len());
        for attribute in &document.attributes {
            if !seen.insert(attribute.name.clone()) {
                return Err(failure(
                    ErrorReason::DuplicateId,
                    Some(id),
                    Some(&attribute.name),
                    format!("/models/{id}/attributes"),
                    format!("attribute {} declared twice", attribute.name),
                ));
            }
            attributes.push(Self::materialize_attribute(
                id,
                attribute,
                all_models,
                value_types,
                options,
            )?);
        }
        let mut hooks = BTreeSet::new();
        let mut discriminators = Vec::new();
        collect_mapping_metadata(&document.mappings, &mut hooks, &mut discriminators, "xml");
        for (format, mapping) in [
            ("json", document.mappings.json.as_ref()),
            ("yaml", document.mappings.yaml.as_ref()),
            ("toml", document.mappings.toml.as_ref()),
            ("hash", document.mappings.hash.as_deref()),
            ("jsonl", document.mappings.jsonl.as_deref()),
            ("yamls", document.mappings.yamls.as_deref()),
        ] {
            if let Some(mapping) = mapping {
                collect_key_value_metadata(format, mapping, &mut hooks, &mut discriminators);
            }
        }
        Ok(MaterializedModel {
            id: id.to_owned(),
            name: document.model.clone(),
            register: document.register.clone(),
            custom_initialize: document.custom_initialize,
            attributes,
            mappings: document.mappings.clone(),
            ordered_content: document.ordered_content.clone(),
            choices: document.choices.clone(),
            hooks: hooks.into_iter().collect(),
            discriminators,
            document: document.clone(),
        })
    }

    fn materialize_attribute(
        id: &str,
        attribute: &Attribute,
        all_models: &BTreeMap<ModelId, ModelDocument>,
        value_types: &BTreeMap<ValueTypeId, MaterializedValueType>,
        options: &MaterializeOptions,
    ) -> ContractResult<MaterializedAttribute> {
        let at = format!("/models/{id}/attributes/{}", attribute.name);
        // Ruby Materialization::ATTRIBUTE_KEYS does not carry attribute-level
        // discriminator or reference fields: they have no declarative form.
        if attribute.discriminator.is_some() || attribute.reference.is_some() {
            let mut extra = Vec::new();
            if attribute.discriminator.is_some() {
                extra.push("discriminator");
            }
            if attribute.reference.is_some() {
                extra.push("reference");
            }
            return Err(failure(
                ErrorReason::InvalidDocument,
                Some(id),
                Some(&attribute.name),
                &at,
                format!(
                    "attribute {}: unhandled key(s) {}",
                    attribute.name,
                    extra.join(", ")
                ),
            ));
        }
        let resolved_type = match &attribute.value_type {
            TypeRef::Builtin { name } => ResolvedType::Builtin(name.clone()),
            TypeRef::Model { id: target } => {
                if !all_models.contains_key(target) {
                    return Err(failure(
                        ErrorReason::DanglingReference,
                        Some(id),
                        Some(&attribute.name),
                        &at,
                        format!("attribute {} -> {target}", attribute.name),
                    ));
                }
                ResolvedType::Model(target.clone())
            }
            TypeRef::Value { id: type_id } => {
                let definition = value_types.get(type_id).ok_or_else(|| {
                    failure(
                        ErrorReason::DanglingReference,
                        Some(id),
                        Some(&attribute.name),
                        &at,
                        format!("value type {type_id} is not in the bundle"),
                    )
                })?;
                if !options.type_bindings.contains_key(type_id) {
                    return Err(failure(
                        ErrorReason::MissingTypeBinding,
                        Some(id),
                        Some(&attribute.name),
                        &at,
                        format!("no trusted binding for {type_id}"),
                    ));
                }
                ResolvedType::Value {
                    id: type_id.clone(),
                    base: definition.base.clone(),
                    facets: Box::new(definition.facets.clone()),
                }
            }
            TypeRef::Union { .. } => {
                return Err(failure(
                    ErrorReason::UnsupportedType,
                    Some(id),
                    Some(&attribute.name),
                    &at,
                    "union attributes have no portable materialization type",
                ))
            }
        };
        if !attribute.scalar_members().is_empty() {
            if !matches!(attribute.value_type, TypeRef::Model { .. }) {
                return Err(failure(
                    ErrorReason::UnsupportedType,
                    Some(id),
                    Some(&attribute.name),
                    &at,
                    "polymorphic scalar members require a model attribute",
                ));
            }
            for member in attribute.scalar_members() {
                if !matches!(member, TypeRef::Builtin { .. } | TypeRef::Value { .. }) {
                    return Err(failure(
                        ErrorReason::UnsupportedType,
                        Some(id),
                        Some(&attribute.name),
                        &at,
                        "polymorphic scalar members must be builtin or value types",
                    ));
                }
            }
        }
        if let Collection::Bounded {
            min,
            max,
            class_binding: Some(class_name),
            ..
        } = &attribute.collection
        {
            if *min != 0 || max.is_some() {
                return Err(failure(
                    ErrorReason::UnsupportedMapping,
                    Some(id),
                    Some(&attribute.name),
                    &at,
                    "a custom collection class cannot carry a min/max range",
                ));
            }
            if !options.type_bindings.contains_key(class_name) {
                return Err(failure(
                    ErrorReason::MissingTypeBinding,
                    Some(id),
                    Some(&attribute.name),
                    &at,
                    format!("no trusted binding for {class_name}"),
                ));
            }
        }
        if let (ResolvedType::Value { facets, .. }, DefaultValue::Present(neutral)) =
            (&resolved_type, &attribute.default)
        {
            let single = matches!(attribute.collection, Collection::Scalar(_));
            let items: Vec<&NeutralValue> = if single {
                vec![neutral]
            } else {
                match neutral {
                    NeutralValue::Array(items) => items.iter().collect(),
                    other => vec![other],
                }
            };
            let base = resolved_type.base();
            for item in items {
                if let Some(problem) = facets.default_violation_with_base(item, Some(&base)) {
                    return Err(failure(
                        ErrorReason::NonSerializableDefault,
                        Some(id),
                        Some(&attribute.name),
                        format!("{at}/default"),
                        format!("attribute {}: default {problem}", attribute.name),
                    ));
                }
            }
        }
        let default_value = match &attribute.default {
            DefaultValue::Absent => None,
            DefaultValue::Present(neutral) => Some(neutral_to_value(neutral)),
        };
        Ok(MaterializedAttribute {
            name: attribute.name.clone(),
            facets: resolved_type.facets().cloned(),
            resolved_type,
            required: attribute.required,
            collection: attribute.collection.clone(),
            default: attribute.default.clone(),
            default_value,
            initialize_empty: attribute.initialize_empty,
            enumeration: attribute.enumeration.clone(),
            discriminator: attribute.discriminator.clone(),
            reference: attribute.reference.clone(),
            document: attribute.clone(),
        })
    }

    pub fn model(&self, id: &str) -> Option<&MaterializedModel> {
        self.models.get(id)
    }

    pub fn model_ids(&self) -> impl Iterator<Item = &str> {
        self.models.keys().map(String::as_str)
    }

    pub fn hooks(&self, model_id: &str) -> Option<SerializationHooks> {
        self.models
            .get(model_id)
            .map(MaterializedModel::hooks_registry)
    }

    pub fn all_hooks(&self) -> Vec<(String, SerializationHook)> {
        let mut hooks = Vec::new();
        for (id, model) in &self.models {
            for hook in &model.hooks {
                hooks.push((id.clone(), hook.clone()));
            }
        }
        hooks
    }

    /// Project the materialized graph back into the exporter's declaration
    /// form (`V2Projector` output): explicit defaults for every optional
    /// attribute declaration, resolved render policies on every rule, and the
    /// effective `kind`-appropriate namespace surface.
    pub fn project_value(&self) -> ContractResult<serde_json::Value> {
        let mut models = serde_json::Map::new();
        for (id, model) in &self.models {
            let mut document = model.document.clone();
            for attribute in &mut document.attributes {
                if attribute
                    .enumeration
                    .as_ref()
                    .is_some_and(|values| values.is_empty())
                {
                    attribute.enumeration = None;
                }
            }
            let value = serde_json::to_value(&document).map_err(|e| {
                failure(
                    ErrorReason::InvalidDocument,
                    Some(id),
                    None,
                    "",
                    e.to_string(),
                )
            })?;
            models.insert(id.clone(), normalize_model_value(value));
        }
        let mut value_types = serde_json::Map::new();
        for (id, definition) in &self.value_types {
            value_types.insert(
                id.clone(),
                serde_json::to_value(&definition.raw).map_err(|e| {
                    failure(
                        ErrorReason::InvalidDocument,
                        Some(id),
                        None,
                        "",
                        e.to_string(),
                    )
                })?,
            );
        }
        let mut bundle = serde_json::Map::new();
        bundle.insert("lml_bundle".into(), serde_json::json!(1));
        bundle.insert("roots".into(), serde_json::json!(self.roots));
        bundle.insert("models".into(), serde_json::Value::Object(models));
        bundle.insert("value_types".into(), serde_json::Value::Object(value_types));
        bundle.insert("capabilities".into(), serde_json::json!(self.capabilities));
        if let Some(provenance) = &self.provenance {
            bundle.insert(
                "provenance".into(),
                serde_json::to_value(provenance).map_err(|e| {
                    failure(ErrorReason::InvalidDocument, None, None, "", e.to_string())
                })?,
            );
        }
        Ok(serde_json::Value::Object(bundle))
    }

    pub fn project_bundle(&self) -> ContractResult<Bundle> {
        let value = self.project_value()?;
        serde_json::from_value(value).map_err(|e| {
            failure(
                ErrorReason::InvalidDocument,
                None,
                None,
                "",
                format!("projected declaration is not a typed bundle: {e}"),
            )
        })
    }
}

fn neutral_to_value(value: &NeutralValue) -> crate::value::Value {
    use crate::value::Value as DocValue;
    match value {
        NeutralValue::Null => DocValue::Null,
        NeutralValue::Boolean(flag) => DocValue::Bool(*flag),
        NeutralValue::Signed(number) => DocValue::Number(number.to_string()),
        NeutralValue::Unsigned(number) => DocValue::Number(number.to_string()),
        NeutralValue::String(text) => DocValue::String(text.clone()),
        NeutralValue::Array(items) => DocValue::Array(items.iter().map(neutral_to_value).collect()),
        NeutralValue::Object(map) => DocValue::Object(crate::value::ObjectMap::from_pairs(
            map.iter()
                .map(|(key, value)| (key.clone(), neutral_to_value(value)))
                .collect::<Vec<_>>(),
        )),
    }
}

fn collect_mapping_metadata(
    mappings: &Mappings,
    hooks: &mut BTreeSet<SerializationHook>,
    discriminators: &mut Vec<(String, String, Discriminator)>,
    format: &str,
) {
    let Some(xml) = &mappings.xml else {
        return;
    };
    let mut visit = |rules: &[XmlRule]| {
        for rule in rules {
            let key = rule
                .key
                .first()
                .cloned()
                .or_else(|| rule.name.as_ref().and_then(|names| names.first().cloned()))
                .unwrap_or_else(|| rule.to.clone());
            if let Some(discriminator) = &rule.discriminator {
                discriminators.push((format.to_owned(), key.clone(), discriminator.clone()));
            }
            if let Some(custom) = &rule.custom {
                if let Some(name) = &custom.to {
                    hooks.insert(SerializationHook {
                        name: name.clone(),
                        direction: HookDirection::Write,
                    });
                }
                if let Some(name) = &custom.from {
                    hooks.insert(SerializationHook {
                        name: name.clone(),
                        direction: HookDirection::Read,
                    });
                }
            }
            if let Some(members) = &rule.members {
                for member in members {
                    let member_key = member
                        .key
                        .first()
                        .cloned()
                        .or_else(|| {
                            member
                                .name
                                .as_ref()
                                .and_then(|names| names.first().cloned())
                        })
                        .unwrap_or_else(|| member.to.clone());
                    if let Some(discriminator) = &member.discriminator {
                        discriminators.push((format.to_owned(), member_key, discriminator.clone()));
                    }
                }
            }
        }
    };
    visit(&xml.rules);
    if let Some(sequence) = &xml.sequence {
        visit(sequence);
    }
}

fn collect_key_value_metadata(
    format: &str,
    mapping: &KeyMapping,
    hooks: &mut BTreeSet<SerializationHook>,
    discriminators: &mut Vec<(String, String, Discriminator)>,
) {
    for rule in &mapping.rules {
        let key = rule
            .key
            .first()
            .cloned()
            .or_else(|| rule.name.as_ref().and_then(|names| names.first().cloned()))
            .unwrap_or_else(|| rule.to.clone());
        if let Some(discriminator) = &rule.discriminator {
            discriminators.push((format.to_owned(), key, discriminator.clone()));
        }
        if let Some(custom) = &rule.custom {
            if let Some(name) = &custom.to {
                hooks.insert(SerializationHook {
                    name: name.clone(),
                    direction: HookDirection::Write,
                });
            }
            if let Some(name) = &custom.from {
                hooks.insert(SerializationHook {
                    name: name.clone(),
                    direction: HookDirection::Read,
                });
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Exporter-form normalization for the re-derivation gate
// ---------------------------------------------------------------------------

fn exporter_render(value: &serde_json::Value) -> serde_json::Value {
    let object = value.as_object();
    let nil = object
        .and_then(|map| map.get("nil"))
        .map(normalize_render_policy)
        .unwrap_or_else(|| "omit".into());
    let empty = object
        .and_then(|map| map.get("empty"))
        .map(normalize_render_empty)
        .unwrap_or_else(|| "omit".into());
    let default = object
        .and_then(|map| map.get("default"))
        .map(|value| match value {
            serde_json::Value::Bool(flag) => *flag,
            serde_json::Value::String(text) => !text.is_empty(),
            serde_json::Value::Null => false,
            _ => true,
        })
        .unwrap_or(false);
    serde_json::json!({"nil": nil, "empty": empty, "default": default})
}

fn normalize_render_policy(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::Bool(true) => "as_nil".into(),
        serde_json::Value::Bool(false) => "omit".into(),
        serde_json::Value::String(text) => match text.as_str() {
            "as_nil" | "nil" => "as_nil".into(),
            "as_empty" | "empty" => "as_empty".into(),
            "as_blank" | "blank" => "as_blank".into(),
            "omit" | "omitted" => "omit".into(),
            other => other.to_owned(),
        },
        _ => "omit".into(),
    }
}

fn normalize_render_empty(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::Bool(true) => "as_empty".into(),
        serde_json::Value::Bool(false) => "omit".into(),
        serde_json::Value::String(text) => match text.as_str() {
            "as_empty" | "empty" => "as_empty".into(),
            "as_nil" | "nil" => "as_nil".into(),
            "as_blank" | "blank" => "as_blank".into(),
            "omit" | "omitted" => "omit".into(),
            other => other.to_owned(),
        },
        _ => "omit".into(),
    }
}

fn normalize_rule(mut rule: serde_json::Value, xml: bool) -> serde_json::Value {
    let kind = rule
        .get("kind")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("")
        .to_owned();
    let content_like = xml && matches!(kind.as_str(), "content" | "any_attribute");
    let compositor = xml && matches!(kind.as_str(), "sequence" | "choice");
    if let Some(object) = rule.as_object_mut() {
        if !xml {
            // Ruby's key-value rules carry no namespace member.
            object.remove("namespace");
            object.remove("prefix");
        }
        if content_like || compositor {
            object.remove("namespace");
            object.remove("render");
        } else {
            let render = object
                .remove("render")
                .map(|value| exporter_render(&value))
                .unwrap_or_else(|| exporter_render(&serde_json::Value::Null));
            object.insert("render".into(), render);
            if xml && object.get("namespace").is_none() {
                object.insert("namespace".into(), serde_json::json!({"mode": "inherit"}));
            }
        }
        if compositor {
            if kind == "sequence" {
                object.remove("min");
                object.remove("max");
            }
            if let Some(serde_json::Value::Array(members)) = object.get_mut("members") {
                for member in members {
                    let normalized = normalize_rule(member.clone(), xml);
                    *member = normalized;
                }
            }
        }
        // Keys the exporter never emits for XML rules.
        if xml {
            object.remove("key");
        }
    }
    rule
}

fn normalize_mapping(mut mapping: serde_json::Value, xml: bool) -> serde_json::Value {
    if let Some(object) = mapping.as_object_mut() {
        if let Some(serde_json::Value::Array(rules)) = object.get_mut("rules") {
            for rule in rules {
                let normalized = normalize_rule(rule.clone(), xml);
                *rule = normalized;
            }
        }
        if let Some(serde_json::Value::Array(sequence)) = object.get_mut("sequence") {
            for group in sequence {
                let normalized = normalize_rule(group.clone(), xml);
                *group = normalized;
            }
        }
        if xml {
            object.remove("child_mappings");
            object.remove("root_mappings");
        }
    }
    mapping
}

fn normalize_model_value(mut document: serde_json::Value) -> serde_json::Value {
    if let Some(object) = document.as_object_mut() {
        if let Some(serde_json::Value::Array(attributes)) = object.get_mut("attributes") {
            for attribute in attributes {
                if let Some(attr) = attribute.as_object_mut() {
                    if attr
                        .get("values")
                        .and_then(serde_json::Value::as_array)
                        .is_some_and(|values| values.is_empty())
                    {
                        attr.remove("values");
                    }
                }
            }
        }
        if let Some(serde_json::Value::Object(mappings)) = object.get_mut("mappings") {
            for (format, mapping) in mappings.iter_mut() {
                let xml = format == "xml";
                let normalized = normalize_mapping(mapping.clone(), xml);
                *mapping = normalized;
            }
        }
    }
    document
}
