//! `wasm-bindgen` exports over the `wasm` feature: the browser/Node runtime
//! path for portable declarations, LML files, hydration/emission and
//! canonical identity.
//!
//! Exact values cross the JS boundary as JSON strings; no JavaScript number
//! conversion is involved. Initialization follows the shared [`crate::wasm::Session`]
//! gate used by the generated wasm wrappers: a failed (re)initialization closes
//! the gate.

use super::bindings::SerializationHooks;
use super::plan::{PortableRuntime, RuntimeDocument};
use super::{jcs_canonical_json, jcs_canonical_sha256, MaterializeOptions, PortableDeclaration};
use crate::contracts::*;
use std::cell::RefCell;
use std::collections::BTreeMap;
use wasm_bindgen::prelude::*;

pub const GENERATOR_VERSION: &str = "lutaml-rs-portable-wasm-v1";
/// The package version is the binary identity pin for this runtime surface.
pub const CHECKSUM_PIN: &str = env!("CARGO_PKG_VERSION");

fn error(reason: ErrorReason, location: &str, detail: impl Into<String>) -> Box<ContractError> {
    Box::new(ContractError {
        reason,
        model_id: None,
        attribute: None,
        format: Some("json".into()),
        rule: None,
        location: location.into(),
        klass: None,
        detail: Some(detail.into()),
    })
}

fn js_error(error: ContractError) -> JsValue {
    serde_wasm_bindgen::to_value(&error).unwrap_or_else(|_| JsValue::from_str("invalid_document"))
}

struct Registry {
    next_handle: u32,
    runtimes: BTreeMap<u32, PortableRuntime>,
}

impl Default for Registry {
    fn default() -> Self {
        Self {
            next_handle: 1,
            runtimes: BTreeMap::new(),
        }
    }
}

thread_local! {
    static SESSION: RefCell<crate::wasm::Session> = RefCell::new(crate::wasm::Session::default());
    static REGISTRY: RefCell<Registry> = RefCell::new(Registry::default());
}

fn require_initialized() -> ContractResult<()> {
    SESSION.with(|session| session.borrow().require_initialized())
}

#[wasm_bindgen]
pub fn portable_initialize(version: &str, checksum: &str) -> Result<(), JsValue> {
    SESSION
        .with(|session| {
            session
                .borrow_mut()
                .initialize(version, checksum, GENERATOR_VERSION, CHECKSUM_PIN)
        })
        .map_err(|error| js_error(*error))
}

#[wasm_bindgen]
pub fn portable_generator_version() -> String {
    GENERATOR_VERSION.to_owned()
}

#[wasm_bindgen]
pub fn portable_checksum_pin() -> String {
    CHECKSUM_PIN.to_owned()
}

fn parse_type_bindings(json: &str) -> ContractResult<TypeBindings> {
    if json.trim().is_empty() {
        return Ok(TypeBindings::new());
    }
    let wire: serde_json::Value = serde_json::from_str(json).map_err(|e| {
        error(
            ErrorReason::InvalidDocument,
            "/type_bindings",
            e.to_string(),
        )
    })?;
    let object = wire.as_object().ok_or_else(|| {
        error(
            ErrorReason::InvalidDocument,
            "/type_bindings",
            "type bindings must be an object of id => {rust_type, codec?}",
        )
    })?;
    let mut bindings = TypeBindings::new();
    for (id, value) in object {
        let rust_type = value
            .get("rust_type")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| {
                error(
                    ErrorReason::InvalidDocument,
                    "/type_bindings",
                    format!("type binding {id} requires rust_type"),
                )
            })?;
        let codec = value
            .get("codec")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned);
        bindings.insert(
            id.clone(),
            TypeBinding {
                rust_type: rust_type.to_owned(),
                codec,
            },
        );
    }
    Ok(bindings)
}

/// Load and validate a portable declaration (`portable-exact-json-v1` bundle
/// text, or a single v2 model document). Returns a JSON summary with the handle
/// and pinned checksum.
#[wasm_bindgen]
pub fn portable_load_declaration(input: &str) -> Result<String, JsValue> {
    portable_load_declaration_with_bindings(input, "")
}

#[wasm_bindgen]
pub fn portable_load_declaration_with_bindings(
    input: &str,
    type_bindings_json: &str,
) -> Result<String, JsValue> {
    require_initialized().map_err(|e| js_error(*e))?;
    let declaration = PortableDeclaration::load_json(input).map_err(|e| js_error(*e))?;
    let type_bindings = parse_type_bindings(type_bindings_json).map_err(|e| js_error(*e))?;
    let checksum = declaration.checksum().to_owned();
    let models: Vec<String> = declaration.bundle().models.keys().cloned().collect();
    let roots = declaration.bundle().roots.clone();
    let capabilities = declaration.bundle().capabilities.clone();
    let runtime = PortableRuntime::new(declaration, MaterializeOptions { type_bindings })
        .map_err(|e| js_error(*e))?;
    let handle = REGISTRY.with(|registry| {
        let mut registry = registry.borrow_mut();
        let handle = registry.next_handle;
        registry.next_handle = registry.next_handle.wrapping_add(1).max(1);
        registry.runtimes.insert(handle, runtime);
        handle
    });
    let summary = serde_json::json!({
        "handle": handle,
        "checksum": checksum,
        "models": models,
        "roots": roots,
        "capabilities": capabilities,
    });
    serde_json::to_string(&summary)
        .map_err(|e| js_error(*error(ErrorReason::InvalidDocument, "", e.to_string())))
}

fn with_runtime<T>(
    handle: u32,
    f: impl FnOnce(&PortableRuntime) -> Result<T, JsValue>,
) -> Result<T, JsValue> {
    require_initialized().map_err(|e| js_error(*e))?;
    REGISTRY.with(|registry| {
        let registry = registry.borrow();
        let runtime = registry.runtimes.get(&handle).ok_or_else(|| {
            js_error(*error(
                ErrorReason::InvalidDocument,
                "/handle",
                format!("unknown declaration handle {handle}"),
            ))
        })?;
        f(runtime)
    })
}

#[wasm_bindgen]
pub fn portable_checksum(handle: u32) -> Result<String, JsValue> {
    with_runtime(handle, |runtime| {
        Ok(runtime.declaration().checksum().to_owned())
    })
}

#[wasm_bindgen]
pub fn portable_verify_materialization(handle: u32) -> Result<String, JsValue> {
    with_runtime(handle, |runtime| {
        runtime
            .verify_materialization()
            .map(|verified| verified.checksum)
            .map_err(|e| js_error(*e))
    })
}

/// Hydrate a model document on the declaration's plan graph. Returns the
/// hydrated document as a JSON string (`root` plus a flat node arena).
#[wasm_bindgen]
pub fn portable_hydrate_json(handle: u32, model_id: &str, input: &str) -> Result<String, JsValue> {
    with_runtime(handle, |runtime| {
        let document = runtime
            .hydrate_json(model_id, input)
            .map_err(|e| js_error(*e))?;
        RuntimeDocument::to_json(&document).map_err(|e| js_error(*e))
    })
}

/// Emit a hydrated document (as produced by `portable_hydrate_json`) back to
/// the model's JSON wire.
#[wasm_bindgen]
pub fn portable_emit_json(
    handle: u32,
    _model_id: &str,
    document_json: &str,
) -> Result<String, JsValue> {
    with_runtime(handle, |runtime| {
        let document = RuntimeDocument::from_json(document_json).map_err(|e| js_error(*e))?;
        runtime.emit_json(&document).map_err(|e| js_error(*e))
    })
}

/// Hydrate and emit one JSON document in a single call.
#[wasm_bindgen]
pub fn portable_round_trip_json(
    handle: u32,
    model_id: &str,
    input: &str,
) -> Result<String, JsValue> {
    with_runtime(handle, |runtime| {
        runtime
            .round_trip_json(model_id, input)
            .map_err(|e| js_error(*e))
    })
}

/// Delta put on the portable runtime: `previous_json` is the previous emitted
/// JSON document and `document_json` is a hydrated document from
/// `portable_hydrate_json`. Returns the delta JSON bytes equal to a full
/// emission, reusing unchanged subtrees.
#[wasm_bindgen]
pub fn portable_delta_put_json(
    handle: u32,
    model_id: &str,
    previous_json: &str,
    document_json: &str,
) -> Result<String, JsValue> {
    with_runtime(handle, |runtime| {
        runtime
            .delta_put_json(model_id, previous_json, document_json)
            .map_err(|e| js_error(*e))
    })
}

/// The named serialization-hook slots of a model, or a `custom_serialization`
/// refusal for a hook name that is not declared.
#[wasm_bindgen]
pub fn portable_serialization_hooks(handle: u32, model_id: &str) -> Result<String, JsValue> {
    with_runtime(handle, |runtime| {
        let hooks: SerializationHooks = runtime.hooks(model_id).ok_or_else(|| {
            js_error(*error(
                ErrorReason::DanglingReference,
                "/models",
                format!("unknown model {model_id}"),
            ))
        })?;
        let entries: Vec<serde_json::Value> = hooks
            .slots()
            .iter()
            .map(|(name, direction)| {
                serde_json::json!({
                    "name": name,
                    "direction": match direction {
                        super::bindings::HookDirection::Read => "read",
                        super::bindings::HookDirection::Write => "write",
                    }
                })
            })
            .collect();
        serde_json::to_string(&entries)
            .map_err(|e| js_error(*error(ErrorReason::InvalidDocument, "", e.to_string())))
    })
}

/// Exercise the hook-slot seam: every declared-but-unimplemented hook returns
/// the explicit `custom_serialization` error naming the slot.
#[wasm_bindgen]
pub fn portable_custom_serialization(
    handle: u32,
    model_id: &str,
    name: &str,
) -> Result<(), JsValue> {
    with_runtime(handle, |runtime| {
        let hooks: SerializationHooks = runtime.hooks(model_id).ok_or_else(|| {
            js_error(*error(
                ErrorReason::DanglingReference,
                "/models",
                format!("unknown model {model_id}"),
            ))
        })?;
        hooks.custom_serialization(name).map_err(|e| js_error(*e))
    })
}

/// RFC 8785 canonical JSON of a JSON document string.
#[wasm_bindgen]
pub fn portable_canonical_json(input: &str) -> Result<String, JsValue> {
    require_initialized().map_err(|e| js_error(*e))?;
    let value: serde_json::Value = serde_json::from_str(input).map_err(|e| {
        js_error(*error(
            ErrorReason::InvalidDocument,
            "/input",
            e.to_string(),
        ))
    })?;
    jcs_canonical_json(&value).ok_or_else(|| {
        js_error(*error(
            ErrorReason::NonSerializableDefault,
            "/input",
            "a non-finite float has no canonical JSON spelling",
        ))
    })
}

/// `sha256(JCS(value))` lowercase hex of a JSON document string.
#[wasm_bindgen]
pub fn portable_canonical_sha256(input: &str) -> Result<String, JsValue> {
    require_initialized().map_err(|e| js_error(*e))?;
    let value: serde_json::Value = serde_json::from_str(input).map_err(|e| {
        js_error(*error(
            ErrorReason::InvalidDocument,
            "/input",
            e.to_string(),
        ))
    })?;
    jcs_canonical_sha256(&value).ok_or_else(|| {
        js_error(*error(
            ErrorReason::NonSerializableDefault,
            "/input",
            "a non-finite float has no canonical JSON spelling",
        ))
    })
}

// ---------------------------------------------------------------------------
// Rust-native canonical equivalence over canon-rs (optional `canon` feature)
// ---------------------------------------------------------------------------

#[cfg(feature = "canon")]
fn canon_error(error: crate::canon::CanonError) -> JsValue {
    js_error(*error.to_contract_error())
}

#[cfg(feature = "canon")]
fn canon_format(format: &str) -> Result<crate::canon::Format, JsValue> {
    crate::canon::Format::from_name(format).map_err(canon_error)
}

/// Canonical form of an XML (C14N 1.1), JSON (RFC 8785 JCS), or YAML
/// document. Matches the Rust `lutaml_rs::canon::canonical_form` identity.
#[cfg(feature = "canon")]
#[wasm_bindgen]
pub fn portable_canonical_form(format: &str, input: &str) -> Result<String, JsValue> {
    require_initialized().map_err(|e| js_error(*e))?;
    let format = canon_format(format)?;
    crate::canon::canonical_form(format, input).map_err(canon_error)
}

/// Canonical form bytes (a `Uint8Array` in JavaScript).
#[cfg(feature = "canon")]
#[wasm_bindgen]
pub fn portable_canonical_bytes(format: &str, input: &str) -> Result<Vec<u8>, JsValue> {
    require_initialized().map_err(|e| js_error(*e))?;
    let format = canon_format(format)?;
    crate::canon::canonical_bytes(format, input).map_err(canon_error)
}

/// Lowercase SHA-256 digest of the canonical form for XML, JSON, or YAML.
#[cfg(feature = "canon")]
#[wasm_bindgen]
pub fn portable_canonical_digest(format: &str, input: &str) -> Result<String, JsValue> {
    require_initialized().map_err(|e| js_error(*e))?;
    let format = canon_format(format)?;
    crate::canon::canonical_digest(format, input).map_err(canon_error)
}

/// Canonical equivalence for XML, JSON, or YAML under the default profile.
#[cfg(feature = "canon")]
#[wasm_bindgen]
pub fn portable_equivalent(format: &str, first: &str, second: &str) -> Result<bool, JsValue> {
    require_initialized().map_err(|e| js_error(*e))?;
    let format = canon_format(format)?;
    crate::canon::equivalent(format, first, second).map_err(canon_error)
}

/// Canonical equivalence under a named canon profile (`default`, `strict`,
/// `rendered`, `spec_friendly`, `content_only`).
#[cfg(feature = "canon")]
#[wasm_bindgen]
pub fn portable_equivalent_with_profile(
    format: &str,
    first: &str,
    second: &str,
    profile: &str,
) -> Result<bool, JsValue> {
    require_initialized().map_err(|e| js_error(*e))?;
    let format = canon_format(format)?;
    let profile = crate::canon::parse_profile(profile).map_err(canon_error)?;
    crate::canon::equivalent_with_profile(format, first, second, profile).map_err(canon_error)
}

/// Structured canon diff as a JSON object: `{format, profile, equivalent,
/// differences: [{path, dimension, code, reason, normative}]}`. An empty
/// `profile` selects the format's default profile.
#[cfg(feature = "canon")]
#[wasm_bindgen]
pub fn portable_diff_json(
    format: &str,
    first: &str,
    second: &str,
    profile: &str,
) -> Result<String, JsValue> {
    require_initialized().map_err(|e| js_error(*e))?;
    let format = canon_format(format)?;
    let profile = if profile.trim().is_empty() {
        None
    } else {
        Some(crate::canon::parse_profile(profile).map_err(canon_error)?)
    };
    crate::canon::diff_json(format, first, second, profile).map_err(canon_error)
}

/// Grammar-declared security bound defaults as a JSON object.
#[wasm_bindgen]
pub fn portable_security_bounds_json() -> Result<String, JsValue> {
    require_initialized().map_err(|e| js_error(*e))?;
    let bounds = crate::lml::LmlSecurityBounds::default();
    let mut map = serde_json::Map::new();
    for (key, value) in bounds.all_entries() {
        map.insert(key.to_string(), serde_json::json!(value));
    }
    serde_json::to_string(&serde_json::Value::Object(map)).map_err(|e| {
        js_error(*error(
            ErrorReason::InvalidDocument,
            "/bounds",
            e.to_string(),
        ))
    })
}

fn lml_error(error: crate::lml::LmlError) -> JsValue {
    js_error(*error_with_location(
        ErrorReason::InvalidDocument,
        "/lml",
        error.to_string(),
    ))
}

fn error_with_location(reason: ErrorReason, location: &str, detail: String) -> Box<ContractError> {
    error(reason, location, detail)
}

/// Binding-neutral LML tooling dispatch (include manifest, JSON/YAML schema
/// generation, Ruby source generation) as JSON in / JSON out.
#[wasm_bindgen]
pub fn portable_lml_tooling_json(request_json: &str) -> Result<String, JsValue> {
    require_initialized().map_err(|e| js_error(*e))?;
    crate::lml::tooling::tooling_json(request_json).map_err(lml_error)
}

/// Parse LML text and return the document's JSON transfer.
#[wasm_bindgen]
pub fn portable_lml_to_json(input: &str) -> Result<String, JsValue> {
    require_initialized().map_err(|e| js_error(*e))?;
    let document = crate::lml::parse_lml(input).map_err(lml_error)?;
    crate::lml::to_json(&document).map_err(lml_error)
}

/// Parse LML text and return its canonical LML form.
#[wasm_bindgen]
pub fn portable_lml_canonical(input: &str) -> Result<String, JsValue> {
    require_initialized().map_err(|e| js_error(*e))?;
    let document = crate::lml::parse_lml(input).map_err(lml_error)?;
    Ok(crate::lml::format_canonical(&document))
}

/// Parse LML text and return the RFC 8785 sha256 of its JSON transfer tree.
#[wasm_bindgen]
pub fn portable_lml_canonical_sha256(input: &str) -> Result<String, JsValue> {
    require_initialized().map_err(|e| js_error(*e))?;
    let document = crate::lml::parse_lml(input).map_err(lml_error)?;
    let json = crate::lml::to_json(&document).map_err(lml_error)?;
    let value: serde_json::Value = serde_json::from_str(&json)
        .map_err(|e| js_error(*error(ErrorReason::InvalidDocument, "/lml", e.to_string())))?;
    jcs_canonical_sha256(&value).ok_or_else(|| {
        js_error(*error(
            ErrorReason::NonSerializableDefault,
            "/lml",
            "value has no canonical JSON spelling",
        ))
    })
}

/// Hydrate a named instance from LML text into a JSON description.
#[wasm_bindgen]
pub fn portable_lml_hydrate(input: &str, name: &str) -> Result<String, JsValue> {
    require_initialized().map_err(|e| js_error(*e))?;
    let runtime = crate::lml::runtime::LmlRuntime::from_lml(input).map_err(lml_error)?;
    let hydrated = runtime.hydrate(name).ok_or_else(|| {
        js_error(*error(
            ErrorReason::DanglingReference,
            "/instance",
            format!("no instance named {name}"),
        ))
    })?;
    let value = hydrated_instance_json(&hydrated);
    serde_json::to_string(&value).map_err(|e| {
        js_error(*error(
            ErrorReason::InvalidDocument,
            "/instance",
            e.to_string(),
        ))
    })
}

fn hydrated_instance_json(instance: &crate::lml::runtime::HydratedInstance) -> serde_json::Value {
    let mut attributes = serde_json::Map::new();
    for (name, attribute) in &instance.attributes {
        let mut entry = serde_json::Map::new();
        if let Some(value) = &attribute.value {
            entry.insert("value".into(), value.0.clone());
        }
        if let Some(reference) = &attribute.reference {
            entry.insert("reference".into(), serde_json::json!(reference));
        }
        if let Some(type_name) = &attribute.type_name {
            entry.insert("type".into(), serde_json::json!(type_name));
        }
        entry.insert("extended".into(), serde_json::json!(attribute.extended));
        if !attribute.instances.is_empty() {
            entry.insert(
                "instances".into(),
                serde_json::Value::Array(
                    attribute
                        .instances
                        .iter()
                        .map(hydrated_instance_json)
                        .collect(),
                ),
            );
        }
        attributes.insert(name.clone(), serde_json::Value::Object(entry));
    }
    let mut out = serde_json::Map::new();
    if let Some(name) = &instance.name {
        out.insert("name".into(), serde_json::json!(name));
    }
    if let Some(type_name) = &instance.type_name {
        out.insert("type".into(), serde_json::json!(type_name));
    }
    if let Some(isa) = &instance.isa {
        out.insert("isa".into(), serde_json::json!(isa));
    }
    if let Some(definition) = &instance.definition {
        out.insert("definition".into(), serde_json::json!(definition));
    }
    out.insert("attributes".into(), serde_json::Value::Object(attributes));
    if let Some(nested) = &instance.nested {
        out.insert("nested".into(), hydrated_instance_json(nested));
    }
    serde_json::Value::Object(out)
}

// ---------------------------------------------------------------------------
// Grammar lenses (optional `grammar` feature / parsanol)
// ---------------------------------------------------------------------------

#[cfg(feature = "grammar")]
fn grammar_lens(
    artifact_json: &str,
    format: &str,
    entry: &str,
) -> Result<crate::grammar::GrammarLens, JsValue> {
    let artifact = crate::grammar::GrammarArtifact::from_json(artifact_json).map_err(|e| {
        js_error(*error(
            ErrorReason::InvalidDocument,
            "/grammar",
            e.to_string(),
        ))
    })?;
    Ok(crate::grammar::GrammarLens::new(
        format,
        std::sync::Arc::new(artifact),
        entry,
        BTreeMap::new(),
    ))
}

/// Parse a grammar lens input with a sealed PARG artifact JSON envelope and
/// return the bound value map as JSON.
#[cfg(feature = "grammar")]
#[wasm_bindgen]
pub fn portable_grammar_values(
    artifact_json: &str,
    format: &str,
    entry: &str,
    input: &str,
) -> Result<String, JsValue> {
    require_initialized().map_err(|e| js_error(*e))?;
    let lens = grammar_lens(artifact_json, format, entry)?;
    let values = lens.values(input).map_err(|e| {
        js_error(*error(
            ErrorReason::InvalidDocument,
            "/input",
            e.to_string(),
        ))
    })?;
    serde_json::to_string(&values).map_err(|e| {
        js_error(*error(
            ErrorReason::InvalidDocument,
            "/output",
            e.to_string(),
        ))
    })
}

/// Parse a grammar lens input with explicit bounds JSON overriding the
/// grammar's effective bounds.
#[cfg(feature = "grammar")]
#[wasm_bindgen]
pub fn portable_grammar_values_with_bounds(
    artifact_json: &str,
    format: &str,
    entry: &str,
    input: &str,
    bounds_json: &str,
) -> Result<String, JsValue> {
    require_initialized().map_err(|e| js_error(*e))?;
    let bounds: crate::lml::LmlSecurityBounds = serde_json::from_str(bounds_json).map_err(|e| {
        js_error(*error(
            ErrorReason::InvalidDocument,
            "/bounds",
            format!("invalid security bounds: {e}"),
        ))
    })?;
    let lens = grammar_lens(artifact_json, format, entry)?.with_bounds(bounds);
    let values = lens.values(input).map_err(|e| {
        js_error(*error(
            ErrorReason::InvalidDocument,
            "/input",
            e.to_string(),
        ))
    })?;
    serde_json::to_string(&values).map_err(|e| {
        js_error(*error(
            ErrorReason::InvalidDocument,
            "/output",
            e.to_string(),
        ))
    })
}

/// Render a named artifact render variant from a grammar lens input.
#[cfg(feature = "grammar")]
#[wasm_bindgen]
pub fn portable_grammar_render(
    artifact_json: &str,
    format: &str,
    entry: &str,
    input: &str,
    variant: &str,
) -> Result<String, JsValue> {
    require_initialized().map_err(|e| js_error(*e))?;
    let lens = grammar_lens(artifact_json, format, entry)?;
    lens.render_string(input, variant).map_err(|e| {
        js_error(*error(
            ErrorReason::InvalidDocument,
            "/input",
            e.to_string(),
        ))
    })
}

/// `sha256(JCS(bound value tree))` of a grammar lens input.
#[cfg(feature = "grammar")]
#[wasm_bindgen]
pub fn portable_grammar_canonical_sha256(
    artifact_json: &str,
    format: &str,
    entry: &str,
    input: &str,
) -> Result<String, JsValue> {
    require_initialized().map_err(|e| js_error(*e))?;
    let lens = grammar_lens(artifact_json, format, entry)?;
    let values = lens.values(input).map_err(|e| {
        js_error(*error(
            ErrorReason::InvalidDocument,
            "/input",
            e.to_string(),
        ))
    })?;
    lens.canonical_sha256(&values).map_err(|e| {
        js_error(*error(
            ErrorReason::InvalidDocument,
            "/input",
            e.to_string(),
        ))
    })
}

#[cfg(feature = "grammar")]
fn constrained_decoder(
    artifact_json: &str,
    entry: &str,
    expected_json: &str,
) -> Result<crate::grammar::ConstrainedDecoder, JsValue> {
    let artifact = crate::grammar::GrammarArtifact::from_json(artifact_json).map_err(|e| {
        js_error(*error(
            ErrorReason::InvalidDocument,
            "/grammar",
            e.to_string(),
        ))
    })?;
    let expected = if expected_json.trim().is_empty() {
        None
    } else {
        Some(
            serde_json::from_str::<crate::grammar::ArtifactIdentity>(expected_json).map_err(
                |e| {
                    js_error(*error(
                        ErrorReason::InvalidDocument,
                        "/expected_identity",
                        e.to_string(),
                    ))
                },
            )?,
        )
    };
    let decoder = match expected {
        Some(expected) => {
            crate::grammar::ConstrainedDecoder::with_identity(artifact, entry, &expected)
        }
        None => crate::grammar::ConstrainedDecoder::new(artifact, entry),
    }
    .map_err(|e| {
        js_error(*error(
            ErrorReason::InvalidDocument,
            "/grammar",
            e.to_string(),
        ))
    })?;
    Ok(decoder)
}

#[cfg(feature = "grammar")]
fn constrained_vocabulary(vocabulary_json: &str) -> Result<Vec<String>, JsValue> {
    serde_json::from_str(vocabulary_json).map_err(|e| {
        js_error(*error(
            ErrorReason::InvalidDocument,
            "/vocabulary",
            e.to_string(),
        ))
    })
}

/// The constrained-generation descriptor derived from a sealed PARG artifact
/// JSON envelope; `expected_identity_json` is an optional JSON identity pin
/// (`{"source_hash": ..., "semantics_hash": ..., "checksum": ...}`).
#[cfg(feature = "grammar")]
#[wasm_bindgen]
pub fn portable_grammar_constrained_descriptor(
    artifact_json: &str,
    entry: &str,
    expected_identity_json: &str,
) -> Result<String, JsValue> {
    require_initialized().map_err(|e| js_error(*e))?;
    let decoder = constrained_decoder(artifact_json, entry, expected_identity_json)?;
    serde_json::to_string(&decoder.descriptor().to_value()).map_err(|e| {
        js_error(*error(
            ErrorReason::InvalidDocument,
            "/output",
            e.to_string(),
        ))
    })
}

/// The constrained state (`complete`/`alive`/`dead`, allowed characters and
/// allowed terminals) of `prefix` under the artifact entry.
#[cfg(feature = "grammar")]
#[wasm_bindgen]
pub fn portable_grammar_constrained_state(
    artifact_json: &str,
    entry: &str,
    prefix: &str,
) -> Result<String, JsValue> {
    require_initialized().map_err(|e| js_error(*e))?;
    let decoder = constrained_decoder(artifact_json, entry, "")?;
    let state = decoder.state(prefix).map_err(|e| {
        js_error(*error(
            ErrorReason::InvalidDocument,
            "/input",
            e.to_string(),
        ))
    })?;
    serde_json::to_string(&state).map_err(|e| {
        js_error(*error(
            ErrorReason::InvalidDocument,
            "/output",
            e.to_string(),
        ))
    })
}

/// The allowed token texts (JSON string array) from `vocabulary_json` at
/// `prefix`.
#[cfg(feature = "grammar")]
#[wasm_bindgen]
pub fn portable_grammar_constrained_allowed_tokens(
    artifact_json: &str,
    entry: &str,
    prefix: &str,
    vocabulary_json: &str,
) -> Result<String, JsValue> {
    require_initialized().map_err(|e| js_error(*e))?;
    let decoder = constrained_decoder(artifact_json, entry, "")?;
    let vocabulary = constrained_vocabulary(vocabulary_json)?;
    let allowed = decoder.allowed_tokens(prefix, &vocabulary).map_err(|e| {
        js_error(*error(
            ErrorReason::InvalidDocument,
            "/input",
            e.to_string(),
        ))
    })?;
    serde_json::to_string(&allowed).map_err(|e| {
        js_error(*error(
            ErrorReason::InvalidDocument,
            "/output",
            e.to_string(),
        ))
    })
}

/// Deterministically generate from `prefix` with `vocabulary_json` (JSON
/// string array), stopping at the first complete parse or after `cap` tokens.
/// Returns the generated document JSON
/// (`{"text": ..., "tokens": [...], "complete": ...}`).
#[cfg(feature = "grammar")]
#[wasm_bindgen]
pub fn portable_grammar_constrained_generate(
    artifact_json: &str,
    entry: &str,
    prefix: &str,
    vocabulary_json: &str,
    cap: u32,
) -> Result<String, JsValue> {
    require_initialized().map_err(|e| js_error(*e))?;
    let decoder = constrained_decoder(artifact_json, entry, "")?;
    let vocabulary = constrained_vocabulary(vocabulary_json)?;
    let generated = decoder
        .generate_from(prefix, &vocabulary, cap as usize)
        .map_err(|e| {
            js_error(*error(
                ErrorReason::InvalidDocument,
                "/input",
                e.to_string(),
            ))
        })?;
    serde_json::to_string(&generated).map_err(|e| {
        js_error(*error(
            ErrorReason::InvalidDocument,
            "/output",
            e.to_string(),
        ))
    })
}
